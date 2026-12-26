use super::availability::{has_picture, is_shape_or_canvas};
use super::select::{edit_obj, first_selected, obj_size, select_object, target_objects, with_obj};
use super::{CmdError, CmdResult, InlineObject, Pos, Rgb, Session, Value, Wrap, json, p};
use skaf_docs_model::para::Float;
use skaf_docs_model::picfx::PicFx;
use std::ops::Range;

/// Change crop and display dimensions in a single editor transaction.
pub(super) fn crop(editor: &mut Session, args: &Value) -> CmdResult {
    let [left, top, right, bottom] = ["left", "top", "right", "bottom"].map(|key| p::f32(args, key).unwrap_or(0.).clamp(0., 0.95));
    let crop = [left, top, right.min(0.95 - left), bottom.min(0.95 - top)];
    let requested = ["width", "height"].map(|key| p::f32(args, key).map(|value| value.clamp(1., 4000.)));
    let look = match first_selected(editor) {
        Some((_, InlineObject::Image { media, crop: prior, .. })) if *prior != crop => {
            active_look(editor, media).filter(|look| look.style.is_some() || look.border.is_some()).cloned()
        }
        _ => None,
    };
    let result = with_obj(editor, |item| {
        if let InlineObject::Image { crop: prior, w, h, float, .. } = item {
            let before = [*w, *h];
            let size_after = std::array::from_fn::<_, 2, _>(|axis| requested[axis].unwrap_or(before[axis]));
            let mirrored = [float.flip_h, float.flip_v];
            let displacement = std::array::from_fn(|axis| {
                requested[axis].map_or(0., |length| {
                    let source_edge = axis + 2 * usize::from(mirrored[axis]);
                    let retained = (1. - crop[axis] - crop[axis + 2]).max(0.05);
                    (crop[source_edge] - prior[source_edge]) * (length / retained)
                })
            });
            crop_frame_offset(float, displacement, [size_after[0] - before[0], size_after[1] - before[1]]);
            [*w, *h] = size_after;
            *prior = crop;
        }
    })?;
    match look {
        Some(look) => draw_look(editor, look, crop),
        None => Ok(result),
    }
}

/// Keep the visible source at the same place when the frame changes. Rotation
/// is about the frame's centre, and aligned axes keep their alignment.
pub fn crop_frame_offset(position: &mut Float, displacement: [f32; 2], change: [f32; 2]) {
    if position.wrap == Wrap::Inline {
        return;
    }
    let [x, y] = if position.rot == 0. {
        displacement
    } else {
        let [half_w, half_h] = change.map(|delta| delta / 2.);
        let [x, y] = displacement;
        let (sine, cosine) = position.rot.to_radians().sin_cos();
        let from_centre = (x + half_w, y + half_h);
        [from_centre.0 * cosine - from_centre.1 * sine - half_w, from_centre.0 * sine + from_centre.1 * cosine - half_h]
    };
    if position.h_align.is_none() {
        position.x += x;
    }
    if position.v_align.is_none() {
        position.y += y;
    }
}

/// Uncropped media bounds in points, calculated at 96 dpi for raster sources.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OriginalSize {
    pub extent: skaf_docs_geom::Point,
    /// Physical samples are known for bitmap sources only.
    pub pixels: Option<(u32, u32)>,
}

impl OriginalSize {
    pub fn dimensions(&self) -> (f32, f32) {
        (self.extent.x, self.extent.y)
    }
}

/// Use the underlying source dimensions even after a preview is resampled.
pub fn original_size(editor: &Session, media: &str) -> Option<OriginalSize> {
    const POINTS_PER_PIXEL: f32 = 72. / 96.;
    let assets = &editor.doc.media;
    let source = editor.originals.get(media).and_then(|base| assets.get(base)).or_else(|| assets.get(media))?;
    match skaf_docs_render::image_size(source) {
        Some((w, h)) => {
            let extent = skaf_docs_geom::Point::new(w as f32 * POINTS_PER_PIXEL, h as f32 * POINTS_PER_PIXEL);
            Some(OriginalSize { extent, pixels: Some((w, h)) })
        }
        None => skaf_docs_render::metafile_size(source).map(|(w, h, _)| OriginalSize { extent: skaf_docs_geom::Point::new(w, h), pixels: None }),
    }
}

/// Dimensions of the source region visible inside the picture frame.
pub fn cropped_original_size(editor: &Session, object: &InlineObject) -> Option<(f32, f32)> {
    let InlineObject::Image { media, crop: [left, top, right, bottom], .. } = object else { return None };
    let (w, h) = original_size(editor, media)?.dimensions();
    Some((w * (1. - left - right).max(0.05), h * (1. - top - bottom).max(0.05)))
}

pub fn drawn_frame_size(editor: &mut Session, marker: &Pos, (width, height, float): (f32, f32, &Float)) -> (f32, f32) {
    if float.rel_w.is_none() && float.rel_h.is_none() {
        return (width, height);
    }
    let page = editor.page_hint;
    match editor.layout().object(marker, page) {
        Some(placement) => (placement.rect.w, placement.rect.h),
        None => (width, height),
    }
}

struct SizeRequest {
    width: Option<f32>,
    height: Option<f32>,
    scale: Option<f32>,
    original: bool,
    lock_aspect: bool,
}

impl SizeRequest {
    fn read(args: &Value) -> Self {
        Self {
            width: p::f32(args, "width"),
            height: p::f32(args, "height"),
            scale: p::f32(args, "scale"),
            original: p::bool(args, "original").unwrap_or(false),
            lock_aspect: p::bool(args, "lockAspect").unwrap_or(true),
        }
    }

    fn changes(&self) -> (bool, bool) {
        let width = self.width.is_some();
        let height = self.height.is_some();
        if self.original || self.scale.is_some() || self.lock_aspect && (width || height) { (true, true) } else { (width, height) }
    }

    fn resolve(
        &self,
        editor: &mut Session,
        marker: &Pos,
        object: &InlineObject,
        original_size: &impl Fn(&Session, &InlineObject) -> Option<(f32, f32)>,
    ) -> Result<(f32, f32), CmdError> {
        let frame = object.frame();
        let current = match frame {
            Some(frame) => drawn_frame_size(editor, marker, frame),
            None => obj_size(object),
        };
        let (original_width, original_height) = if self.original {
            original_size(editor, object).ok_or_else(|| CmdError::Disabled("The original dimensions require readable picture data.".into()))?
        } else {
            current
        };
        let factor = self.scale.unwrap_or(100.) / 100.;
        let (width, height) = if self.original || self.scale.is_some() {
            (original_width * factor, original_height * factor)
        } else {
            (original_width, original_height)
        };
        let (desired, uniform) = match (self.width, self.height) {
            (Some(w), Some(h)) => ((w, h), false),
            (Some(w), None) if self.lock_aspect && width > 0. => ((w, height * (w / width)), true),
            (None, Some(h)) if self.lock_aspect && height > 0. => ((width * (h / height), h), true),
            (Some(w), None) => ((w, height), self.lock_aspect),
            (None, Some(h)) => ((width, h), self.lock_aspect),
            (None, None) => ((width, height), true),
        };
        if uniform && (self.original || (current.0 > 0. && current.1 > 0. && desired != current)) {
            return Ok(fit_size(desired.0, desired.1, true));
        }

        let (set_width, set_height) = self.changes();
        let (fitted_w, fitted_h) = fit_size(desired.0, desired.1, false);
        let mut output = (
            if !self.original && desired.0 == current.0 { current.0 } else { fitted_w },
            if !self.original && desired.1 == current.1 { current.1 } else { fitted_h },
        );
        if let Some((stored_w, stored_h, position)) = frame {
            // A relative side untouched by the command remains measured in
            // its stored frame, even when its drawn dimension is larger.
            if !set_width && position.rel_w.is_some() {
                output.0 = stored_w;
            }
            if !set_height && position.rel_h.is_some() {
                output.1 = stored_h;
            }
        }
        Ok(output)
    }
}

#[derive(Clone, Copy)]
pub(super) enum FrameSelection {
    Drawings,
    Shapes,
}

impl FrameSelection {
    fn accepts(self, item: &InlineObject) -> bool {
        match self {
            Self::Shapes => is_shape_or_canvas(item),
            Self::Drawings => match item {
                InlineObject::Graphic { graphic, .. } => graphic.smart_art.is_some() || graphic.chart.is_some(),
                _ => item.is_drawing(),
            },
        }
    }

    pub(super) fn resize(
        self,
        editor: &mut Session,
        args: &Value,
        original_size: impl Fn(&Session, &InlineObject) -> Option<(f32, f32)>,
    ) -> CmdResult {
        let objects = target_objects(editor, |item| self.accepts(item));
        if objects.is_empty() {
            let message = match self {
                Self::Drawings => "no object",
                Self::Shapes => "no shape selected",
            };
            return Err(CmdError::Disabled(message.into()));
        }
        let request = SizeRequest::read(args);
        let (set_width, set_height) = request.changes();
        let mut plans = Vec::with_capacity(objects.len());
        for (marker, object) in objects {
            let size = request.resolve(editor, &marker, &object, &original_size)?;
            plans.push((marker, size));
        }

        let count = plans.len();
        let theme = editor.doc.settings.theme_colors.clone();
        let mut last = None;
        for (marker, (width, height)) in plans {
            last = Some(edit_obj(editor, &marker, |object| {
                let previous = object.frame().map(|(_, _, frame)| (frame.rel_w, frame.rel_h)).unwrap_or_default();
                object.set_size(width, height);
                if let Some(frame) = object.float_mut() {
                    frame.rel_w = if set_width { None } else { previous.0 };
                    frame.rel_h = if set_height { None } else { previous.1 };
                }
                crate::cmd::chart::redraw(object, &theme);
                crate::cmd::smart_art::redraw(object, &theme);
            })?);
        }
        let serialized = last.and_then(|object| serde_json::to_value(object).ok()).unwrap_or(Value::Null);
        Ok(json!({"object": serialized, "count": count}))
    }
}

/// Use the drawn dimensions as the base for `scale`. The Size dialog resets to
/// the crop's natural dimensions with `original`, which also changes the base
/// for scaling. Apply explicit dimensions after scaling. One explicit axis
/// preserves the proportions when `lockAspect` is enabled.
pub(super) fn size(s: &mut Session, v: &Value) -> CmdResult {
    size_with_original(s, v, cropped_original_size)
}

/// Allow an editor to resolve the original size of pictures whose source it stores separately.
pub fn size_with_original(s: &mut Session, v: &Value, original_size: impl Fn(&Session, &InlineObject) -> Option<(f32, f32)>) -> CmdResult {
    FrameSelection::Drawings.resize(s, v, original_size)
}

/// Limit both axes to the editable range, using a common scale when feasible.
pub fn fit_size(w: f32, h: f32, keep: bool) -> (f32, f32) {
    const MIN: f32 = 1.;
    const MAX: f32 = 4000.;
    let axis = |value: f32| if value.is_nan() { MIN } else { value.clamp(MIN, MAX) };
    let (largest, smallest) = (w.max(h), w.min(h));
    if !keep || !w.is_finite() || !h.is_finite() || smallest <= 0. {
        return (axis(w), axis(h));
    }
    let lower = MIN / smallest;
    let upper = MAX / largest;
    if lower > upper {
        return (axis(w), axis(h));
    }
    let ratio = 1_f32.clamp(lower, upper);
    (axis(w * ratio), axis(h * ratio))
}

/// Apply a picture command to each target and give back the original selection.
pub fn each_picture(editor: &mut Session, operation: impl Fn(&mut Session) -> CmdResult) -> CmdResult {
    let mut positions = Vec::new();
    super::select::visit_targets(
        editor,
        |item| matches!(item, InlineObject::Image { .. }),
        |pos, _| {
            positions.push(pos);
            false
        },
    );
    match positions.len() {
        0 => return operation(editor),
        1 if has_picture(editor).is_none() => return operation(editor),
        _ => {}
    }
    let saved = (editor.sel.clone(), std::mem::take(&mut editor.also_selected));
    let caches = (editor.originals.clone(), editor.picture_looks.clone());
    let result = positions.into_iter().try_fold(Value::Null, |_, pos| {
        select_object(editor, &pos);
        editor.also_selected.clear();
        operation(editor)
    });
    (editor.sel, editor.also_selected) = saved;
    if result.is_err() {
        (editor.originals, editor.picture_looks) = caches;
    }
    result
}

/// Run a pixel adjustment on the image currently displayed by the selection.
pub(super) fn adjust(editor: &mut Session, operation: impl Fn(image::DynamicImage) -> Result<image::DynamicImage, CmdError>) -> CmdResult {
    let current = selected_media(editor)?.to_owned();
    adjust_media(editor, &current, |_| {}, operation)
}

fn selected_media(editor: &Session) -> Result<&str, CmdError> {
    let (_, object) = first_selected(editor).ok_or_else(|| CmdError::Disabled("Choose a picture first.".into()))?;
    match object {
        InlineObject::Image { media, .. } => Ok(media),
        _ => Err(CmdError::Disabled("This item cannot be edited as a picture.".into())),
    }
}

/// Resolve the source before any pixel edits, including multiple derived versions.
pub(super) fn original_media(editor: &Session) -> Result<String, CmdError> {
    let current = selected_media(editor)?;
    Ok(editor.originals.get(current).map_or(current, String::as_str).to_owned())
}

/// Remove brightness and contrast already applied to the new pixel buffer.
pub(super) fn clear_lum(effects: &mut PicFx) {
    (effects.bright, effects.contrast) = (0, 0);
}

pub(super) fn adjust_media(
    editor: &mut Session,
    source: &str,
    update_effects: impl Fn(&mut PicFx),
    operation: impl Fn(image::DynamicImage) -> Result<image::DynamicImage, CmdError>,
) -> CmdResult {
    // End the lifetime of both pixel buffers before mutating the media collection.
    let encoded = {
        use skaf_docs_geom::{MAX_DECODED_BYTES, picture};
        let Some(bytes) = editor.doc.media.get(source) else { return Err(CmdError::Failed("The picture has no image data.".into())) };
        let pixels = match picture::decode(bytes, MAX_DECODED_BYTES) {
            Ok(image) => image,
            Err(picture::Refusal::TooLarge { .. }) => return Err(CanvasLimit.into()),
            Err(reason) => return Err(CmdError::Failed(format!("can't decode the picture: {reason}"))),
        };
        picture::encode_png(&operation(pixels)?).map_err(CmdError::Failed)?
    };
    let asset = editor.doc.add_media(encoded, "png");
    remember_source(editor, source, &asset);
    with_obj(editor, |object| {
        if let InlineObject::Image { media, fx, .. } = object {
            media.clone_from(&asset);
            update_effects(fx);
        }
    })
}

fn remember_source(editor: &mut Session, source: &str, result: &str) {
    if editor.originals.contains_key(result) {
        return;
    }
    let original = match editor.originals.get(source) {
        Some(path) => path.as_str(),
        None => match selected_media(editor) {
            Ok(displayed) => editor.originals.get(displayed).map_or(displayed, String::as_str),
            Err(_) => result,
        },
    };
    let value = original.to_owned();
    editor.originals.insert(result.into(), value);
}

struct CanvasLimit;

impl From<CanvasLimit> for CmdError {
    fn from(_: CanvasLimit) -> Self {
        Self::Failed("The picture exceeds the editing size limit.".into())
    }
}

/// Budget room for the original picture while allocating the new canvas.
fn canvas(width: u32, height: u32, fill: [u8; 4]) -> Result<image::RgbaImage, CmdError> {
    use skaf_docs_geom::{MAX_DECODED_BYTES, rgba_bytes};
    let length = rgba_bytes(width, height)
        .filter(|bytes| (1..=MAX_DECODED_BYTES / 2).contains(bytes))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or(CanvasLimit)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| CanvasLimit)?;
    if fill.iter().all(|&b| b == fill[0]) {
        bytes.resize(length, fill[0]);
    } else {
        bytes.extend_from_slice(&fill);
        while bytes.len() < length {
            let count = bytes.len().min(length - bytes.len());
            bytes.extend_from_within(..count);
        }
    }
    image::RgbaImage::from_raw(width, height, bytes).ok_or_else(|| CanvasLimit.into())
}

pub(super) fn grown(width: u32, height: u32, pad: u32) -> Option<(u32, u32)> {
    let expand = |size: u32| u32::try_from(u64::from(size) + 2 * u64::from(pad)).ok();
    Some((expand(width)?, expand(height)?))
}

fn padded_canvas(source: &image::DynamicImage, margin: u32, fill: [u8; 4]) -> Result<image::RgbaImage, CmdError> {
    let (width, height) = grown(source.width(), source.height(), margin).ok_or(CanvasLimit)?;
    canvas(width, height, fill)
}

/// Source and current settings for reapplying a frame or effect. Undo history
/// owns eligible bitmaps. A discarded edit should leave no image data here.
#[derive(Default, Clone, Debug)]
pub struct PictureLook {
    pub base: String,
    pub border: Option<(Rgb, u32)>,
    pub effect: Option<String>,
    pub style: Option<String>,
    drawn: std::sync::Weak<Vec<u8>>,
}

impl PictureLook {
    /// Test whether the current bitmap is the one produced by these settings.
    /// The weak reference keeps its allocation identity until this entry drops.
    pub fn describes(&self, bytes: &std::sync::Arc<Vec<u8>>) -> bool {
        std::ptr::eq(self.drawn.as_ptr(), std::sync::Arc::as_ptr(bytes))
    }
}
fn active_look<'a>(editor: &'a Session, key: &str) -> Option<&'a PictureLook> {
    let candidate = editor.picture_looks.get(key)?;
    let data = &editor.doc.media;
    if candidate.describes(data.get(key)?) && data.contains_key(&candidate.base) { Some(candidate) } else { None }
}

/// Apply the new look to the picture's source before effects and frames.
pub(super) fn relook(editor: &mut Session, change: impl FnOnce(&mut PictureLook)) -> CmdResult {
    let (_, item) = first_selected(editor).ok_or_else(|| CmdError::Disabled("Choose a picture first.".into()))?;
    let InlineObject::Image { media, crop, .. } = item else { return Err(CmdError::Disabled("This item cannot be edited as a picture.".into())) };
    let area = *crop;
    let mut look = active_look(editor, media).cloned().unwrap_or_else(|| PictureLook { base: media.clone(), ..Default::default() });
    change(&mut look);
    draw_look(editor, look, area)
}

fn draw_look(editor: &mut Session, look: PictureLook, crop: [f32; 4]) -> CmdResult {
    if look.effect.is_none() && look.style.is_none() && look.border.is_none() {
        return with_obj(editor, |item| {
            if let InlineObject::Image { media, .. } = item {
                media.clone_from(&look.base);
            }
        });
    }
    let border = look.border.map(|(rgb, width)| ([rgb.0, rgb.1, rgb.2, 255], width));
    let result = adjust_media(
        editor,
        &look.base,
        |_| {},
        |source| {
            let image = match &look.effect {
                Some(effect) => artistic_effect(source, effect),
                None => source,
            };
            if border.is_none() && look.style.is_none() {
                return Ok(image);
            }
            let apply_style = |source| {
                let styled = match &look.style {
                    Some(style) => picture_style(source, style, border.map(|(color, _)| color))?,
                    None => source,
                };
                match border {
                    Some((color, width)) => frame(styled, width, color),
                    None => Ok(styled),
                }
            };
            if skaf_docs_layout::crop_sides(crop) == [0.; 4] { apply_style(image) } else { style_crop(image, crop, apply_style) }
        },
    )?;
    let result_key =
        selected_media(editor).ok().and_then(|name| editor.doc.media.get(name).map(|data| (name.to_owned(), std::sync::Arc::downgrade(data))));
    if let Some((name, drawn)) = result_key {
        if editor.picture_looks.len() >= 64 && editor.picture_looks.len().is_multiple_of(64) {
            editor.picture_looks.retain(|_, prior| prior.drawn.strong_count() != 0);
        }
        editor.picture_looks.insert(name, PictureLook { drawn, ..look });
    }
    Ok(result)
}

/// Update the crop window in the underlying image. Keeping the crop in the
/// model also keeps the edited view stable on export.
fn style_crop(
    source: image::DynamicImage,
    crop: [f32; 4],
    paint: impl FnOnce(image::DynamicImage) -> Result<image::DynamicImage, CmdError>,
) -> Result<image::DynamicImage, CmdError> {
    use image::imageops::{FilterType, replace};

    if source.width() == 0 || source.height() == 0 {
        return Err(CmdError::Failed("picture has no pixels".into()));
    }
    let fractions = skaf_docs_layout::crop_window(crop);
    let [left, top, horizontal, vertical] = fractions;
    let window = |full: u32, low: f64, extent: f64| {
        let start = (f64::from(full) * low).floor() as u32;
        let first = start.min(full - 1);
        let past_last = (f64::from(full) * (low + extent)).ceil() as u32;
        first..past_last.clamp(first + 1, full)
    };
    let bounds = |size: (u32, u32)| (window(size.0, left, horizontal), window(size.1, top, vertical));
    let dims = (source.width(), source.height());
    let (x, y) = bounds(dims);
    let painted = paint(source.crop_imm(x.start, y.start, x.end - x.start, y.end - y.start))?;
    let expanded =
        (dims.0.max((f64::from(painted.width()) / horizontal).ceil() as u32), dims.1.max((f64::from(painted.height()) / vertical).ceil() as u32));
    let output_size = if skaf_docs_geom::decode_fits(expanded.0, expanded.1, skaf_docs_geom::MAX_DECODED_BYTES) { expanded } else { dims };
    let mut output =
        if output_size == dims { source.into_rgba8() } else { source.resize_exact(output_size.0, output_size.1, FilterType::Triangle).into_rgba8() };
    let (x, y) = bounds(output_size);
    let target = (x.end - x.start, y.end - y.start);
    let patch = if target == (painted.width(), painted.height()) {
        painted.into_rgba8()
    } else {
        painted.resize_exact(target.0, target.1, FilterType::Triangle).into_rgba8()
    };
    replace(&mut output, &patch, i64::from(x.start), i64::from(y.start));
    Ok(image::DynamicImage::ImageRgba8(output))
}

fn artistic_effect(mut image: image::DynamicImage, effect: &str) -> image::DynamicImage {
    match effect {
        "blur" => image.blur(3.),
        "sharpen" => image.unsharpen(2., 2),
        "invert" => {
            image.invert();
            image
        }
        "posterize" => {
            let mut pixels = image.into_rgba8();
            for pixel in pixels.pixels_mut() {
                let [r, g, b, alpha] = pixel.0;
                let band = |channel: u8| (channel >> 6) * 85u8;
                pixel.0 = [band(r), band(g), band(b), alpha];
            }
            image::DynamicImage::ImageRgba8(pixels)
        }
        "pixelate" => {
            use image::imageops::FilterType::Nearest;
            let size = [image.width().max(1), image.height().max(1)];
            let [width, height] = size.map(|axis| (axis / 12).max(1));
            image.resize_exact(width, height, Nearest).resize_exact(size[0], size[1], Nearest)
        }
        _ => image,
    }
}

pub(super) fn reset(editor: &mut Session, _: &Value) -> CmdResult {
    let original = original_media(editor)?;
    with_obj(editor, |item| {
        if let InlineObject::Image { media, crop, fx, .. } = item {
            media.clone_from(&original);
            *crop = [0.; 4];
            *fx = PicFx::default();
        }
    })
}

enum ColorFilter {
    Gray,
    Sepia,
    Washout,
    Threshold,
    Tint,
    Saturation(f32),
}

impl ColorFilter {
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let [red, green, blue] = rgb;
        let luma = 0.299 * red + 0.587 * green + 0.114 * blue;
        match self {
            Self::Gray => [luma; 3],
            Self::Sepia => {
                [0.393 * red + 0.769 * green + 0.189 * blue, 0.349 * red + 0.686 * green + 0.168 * blue, 0.272 * red + 0.534 * green + 0.131 * blue]
            }
            Self::Washout => rgb.map(|channel| channel * 0.35 + 255. * 0.65),
            Self::Threshold => [if luma > 127. { 255. } else { 0. }; 3],
            Self::Tint => [luma * 0.6 + 0.4 * 59., luma * 0.6 + 0.4 * 91., luma * 0.6 + 0.4 * 219.],
            Self::Saturation(factor) => rgb.map(|channel| luma + (channel - luma) * factor),
        }
    }
}

pub(super) fn recolor(image: image::DynamicImage, mode: &str, saturation: f32) -> image::DynamicImage {
    let filter = match mode {
        "grayscale" => ColorFilter::Gray,
        "sepia" => ColorFilter::Sepia,
        "washout" => ColorFilter::Washout,
        "blackAndWhite" => ColorFilter::Threshold,
        "tint" => ColorFilter::Tint,
        _ => ColorFilter::Saturation(saturation / 100.),
    };
    let mut rgba = image.into_rgba8();
    for pixel in rgba.pixels_mut() {
        let [red, green, blue, _] = pixel.0;
        let updated = filter.apply([red, green, blue].map(f32::from)).map(|channel| channel.clamp(0., 255.) as u8);
        pixel.0[..3].copy_from_slice(&updated);
    }
    image::DynamicImage::ImageRgba8(rgba)
}

/// Make border-connected pixels close to the corner color transparent.
struct Background<'a> {
    pixels: &'a mut [[u8; 4]],
    visited: Vec<u64>,
    width: usize,
    rgb: [u8; 3],
    tolerance: f32,
}

impl Background<'_> {
    fn matches(&self, index: usize) -> bool {
        self.visited[index / 64] & (1 << (index % 64)) == 0
            && self.pixels[index][..3].iter().zip(self.rgb).all(|(&channel, corner)| f32::from(channel.abs_diff(corner)) <= self.tolerance)
    }

    /// Claim a complete run before putting it on the stack. Adjacent runs
    /// can encounter it again without adding duplicate work.
    fn claim(&mut self, row: usize, x: usize) -> Option<Range<usize>> {
        let base = row * self.width;
        if !self.matches(base + x) {
            return None;
        }
        let mut start = x;
        while start > 0 && self.matches(base + start - 1) {
            start -= 1;
        }
        let mut end = x + 1;
        while end < self.width && self.matches(base + end) {
            end += 1;
        }
        for index in base + start..base + end {
            self.visited[index / 64] |= 1 << (index % 64);
            self.pixels[index][3] = 0;
        }
        Some(start..end)
    }
}

/// Scan from the four edges. Returns the greatest number of pending spans.
pub(super) fn clear_background(rgba: &mut image::RgbaImage, tolerance: f32) -> usize {
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    let Some(bytes) = width.checked_mul(height).and_then(|size| size.checked_mul(4)) else { return 0 };
    let Some(buffer) = rgba.as_mut().get_mut(..bytes) else { return 0 };
    let (pixels, []) = buffer.as_chunks_mut::<4>() else { return 0 };
    let Some(&[red, green, blue, _]) = pixels.first() else { return 0 };
    let mut image = Background { visited: vec![0; pixels.len().div_ceil(64)], pixels, rgb: [red, green, blue], width, tolerance };
    let border = (0..width)
        .map(|x| (0, x))
        .chain((0..width).map(|x| (height - 1, x)))
        .chain((0..height).map(|row| (row, 0)))
        .chain((0..height).map(|row| (row, width - 1)));
    let mut pending = Vec::new();
    let mut peak = 0;
    for (row, x) in border {
        let Some(span) = image.claim(row, x) else { continue };
        pending.push((row, span));
        peak = peak.max(pending.len());
        while let Some((row, span)) = pending.pop() {
            for neighbor in [row.checked_sub(1), (row + 1 < height).then_some(row + 1)].into_iter().flatten() {
                let mut x = span.start;
                while x < span.end {
                    if let Some(next) = image.claim(neighbor, x) {
                        x = next.end;
                        pending.push((neighbor, next));
                    } else {
                        x += 1;
                    }
                }
            }
            peak = peak.max(pending.len());
        }
    }
    peak
}

pub fn frame(img: image::DynamicImage, border: u32, color: [u8; 4]) -> Result<image::DynamicImage, CmdError> {
    let mut out = padded_canvas(&img, border, color)?;
    // Replace every interior pixel, including transparent ones, so the padding
    // color appears only outside the source rectangle.
    image::imageops::replace(&mut out, &img.into_rgba8(), border as i64, border as i64);
    Ok(image::DynamicImage::ImageRgba8(out))
}

/// Add color to coverage introduced by the frame, retaining the source
/// pixel's contribution wherever the source already had coverage.
fn fill_gap(pixel: &mut image::Rgba<u8>, kept: f32, additional: f32, color: [u8; 4]) {
    if additional <= 0. {
        return;
    }
    let total = kept + additional;
    for (channel, background) in pixel.0[..3].iter_mut().zip(color) {
        *channel = ((f32::from(*channel) * kept + f32::from(background) * additional) / total).round() as u8;
    }
    pixel.0[3] = total.round() as u8;
}

fn double_frame(image: image::DynamicImage, white: u32, dark: u32) -> Result<image::DynamicImage, CmdError> {
    let padding = white.checked_add(dark).ok_or(CanvasLimit)?;
    let original_height = image.height() as usize;
    let mut frame = padded_canvas(&image, padding, [40, 40, 40, 255])?;
    let (width, height) = frame.dimensions();
    let (outer, inner) = (dark as usize * 4, white as usize * 4);
    for (index, row) in frame.as_mut().chunks_exact_mut(width as usize * 4).enumerate().skip(dark as usize).take((height - dark * 2) as usize) {
        let end = row.len() - outer;
        let band = &mut row[outer..end];
        if (padding as usize..padding as usize + original_height).contains(&index) {
            let end = band.len();
            band[..inner].fill(255);
            band[end - inner..].fill(255);
        } else {
            band.fill(255);
        }
    }
    image::imageops::replace(&mut frame, &image.into_rgba8(), i64::from(padding), i64::from(padding));
    Ok(image::DynamicImage::ImageRgba8(frame))
}

fn feather_style(image: image::DynamicImage, rounded: bool, border: Option<[u8; 4]>) -> image::DynamicImage {
    let mut output = image.into_rgba8();
    let (width, height) = (output.width() as f32, output.height() as f32);
    let short_side = width.min(height);
    let (radius, fade) = if rounded { (short_side * 0.12, 1.5) } else { (0., (short_side * 0.08).max(2.)) };
    for (x, y, pixel) in output.enumerate_pixels_mut() {
        let margins = [(x as f32 + 0.5).min(width - x as f32 - 0.5), (y as f32 + 0.5).min(height - y as f32 - 0.5)];
        let distance_to_edge = if radius > margins[0] && radius > margins[1] {
            let [dx, dy] = margins.map(|margin| radius - margin);
            radius - (dx * dx + dy * dy).sqrt()
        } else {
            margins[0].min(margins[1])
        };
        let fraction = (distance_to_edge / fade).clamp(0., 1.);
        let original_alpha = f32::from(pixel.0[3]);
        let visible = original_alpha * fraction;
        pixel.0[3] = visible as u8;
        if let Some(color) = border {
            fill_gap(pixel, visible, original_alpha * (1. - fraction), color);
        }
    }
    image::DynamicImage::ImageRgba8(output)
}

fn cast_shadow(image: image::DynamicImage, margin: u32, border: Option<[u8; 4]>) -> Result<image::DynamicImage, CmdError> {
    let (width, height) = (image.width(), image.height());
    let mut output = padded_canvas(&image, margin, [0; 4])?;
    let (expanded_width, expanded_height) = output.dimensions();
    let start = margin + margin / 2;
    let sigma = margin as f32 / 2.;
    let horizontal = blurred_span(expanded_width, start, width, sigma);
    let vertical = blurred_span(expanded_height, start, height, sigma);
    for (x, y, pixel) in output.enumerate_pixels_mut() {
        pixel.0[3] = (90. * (horizontal[x as usize] * vertical[y as usize])).round() as u8;
    }
    image::imageops::overlay(&mut output, &image.into_rgba8(), 0, 0);
    if let Some(color) = border {
        for (x, y, pixel) in output.enumerate_pixels_mut() {
            if x >= width || y >= height {
                let shade = f32::from(pixel.0[3]);
                fill_gap(pixel, shade, 255. - shade, color);
            }
        }
    }
    Ok(image::DynamicImage::ImageRgba8(output))
}

pub fn picture_style(image: image::DynamicImage, style: &str, border: Option<[u8; 4]>) -> Result<image::DynamicImage, CmdError> {
    let margin = (image.width().max(image.height()) / 40).max(4);
    match style {
        "thickFrame" => double_frame(image, margin * 2, margin / 2),
        "rounded" => Ok(feather_style(image, true, border)),
        "softEdge" => Ok(feather_style(image, false, border)),
        "shadow" => cast_shadow(image, margin, border),
        _ => frame(image, margin, [255; 4]),
    }
}

/// The kernel integrated over the covered interval can be evaluated for
/// each position using two reads, independent of the shadow radius.
fn blurred_span(count: u32, offset: u32, extent: u32, sigma: f32) -> Vec<f32> {
    let samples = ((((sigma - 0.8) / 0.3 + 1.) * 2. + 1.).max(3.) as usize) | 1;
    let radius = (samples / 2) as i64;
    let mut cumulative = Vec::with_capacity(samples + 1);
    cumulative.push(0.);
    let mut area = 0.;
    for sample in 0..samples {
        let distance = (sample as i64 - radius) as f32 / sigma;
        area += (-0.5 * distance.powi(2)).exp();
        cumulative.push(area);
    }
    let offset = i64::from(offset) + radius;
    let extent = i64::from(extent);
    let sum = |index: i64| cumulative[index.clamp(0, samples as i64) as usize];
    (0..i64::from(count))
        .map(|position| {
            let lower = offset - position;
            (sum(lower + extent) - sum(lower)) / area
        })
        .collect()
}

pub(super) fn corrections(editor: &mut Session, args: &Value) -> CmdResult {
    let brightness = p::f32(args, "brightness").unwrap_or(0.).clamp(-100., 100.);
    let contrast = p::f32(args, "contrast").unwrap_or(0.).clamp(-100., 100.);
    let sharpness = p::f32(args, "sharpen").unwrap_or(0.).clamp(-100., 100.);
    each_picture(editor, |editor| {
        let base = original_media(editor)?;
        adjust_media(editor, &base, clear_lum, |mut source| {
            if brightness != 0. || contrast != 0. {
                let mut pixels = source.into_rgba8();
                if brightness != 0. {
                    image::imageops::colorops::brighten_in_place(&mut pixels, (brightness * 2.55) as i32);
                }
                if contrast != 0. {
                    image::imageops::colorops::contrast_in_place(&mut pixels, contrast);
                }
                source = image::DynamicImage::ImageRgba8(pixels);
            }
            Ok(if sharpness > 0. {
                source.unsharpen(1. + sharpness / 50., 2)
            } else if sharpness < 0. && (-sharpness / 25.).is_normal() {
                source.blur(-sharpness / 25.)
            } else {
                source
            })
        })
    })
}

pub(super) fn color(editor: &mut Session, args: &Value) -> CmdResult {
    let mode = p::str(args, "mode").unwrap_or("grayscale");
    let saturation = p::f32(args, "saturation").unwrap_or(100.);
    each_picture(editor, |editor| {
        let base = original_media(editor)?;
        adjust_media(
            editor,
            &base,
            |fx| {
                if mode == "washout" {
                    clear_lum(fx);
                }
            },
            |img| Ok(recolor(img, mode, saturation)),
        )
    })
}

pub(super) fn icon_color(editor: &mut Session, args: &Value) -> CmdResult {
    let rgb = p::str(args, "color").and_then(Rgb::parse).ok_or_else(|| CmdError::Params("Provide an RRGGBB value for `color`.".into()))?;
    each_picture(editor, |editor| {
        adjust(editor, |source| {
            let mut pixels = source.into_rgba8();
            for pixel in pixels.pixels_mut() {
                pixel.0[..3].copy_from_slice(&[rgb.0, rgb.1, rgb.2]);
            }
            Ok(image::DynamicImage::ImageRgba8(pixels))
        })
    })
}

pub(super) fn effects(editor: &mut Session, args: &Value) -> CmdResult {
    let effect = p::str(args, "effect").unwrap_or("blur");
    each_picture(editor, |editor| relook(editor, |look| look.effect = (effect != "none").then(|| effect.to_owned())))
}

pub(super) fn transparency(editor: &mut Session, args: &Value) -> CmdResult {
    let opacity = 1. - p::f32(args, "percent").unwrap_or(50.).clamp(0., 100.) / 100.;
    each_picture(editor, |editor| {
        let base = original_media(editor)?;
        adjust_media(
            editor,
            &base,
            |fx| fx.transparency = 0,
            |source| {
                let mut pixels = source.into_rgba8();
                for pixel in pixels.pixels_mut() {
                    pixel.0[3] = (f32::from(pixel.0[3]) * opacity) as u8;
                }
                Ok(image::DynamicImage::ImageRgba8(pixels))
            },
        )
    })
}

pub(super) fn remove_background_command(editor: &mut Session, args: &Value) -> CmdResult {
    let tolerance = p::f32(args, "tolerance").unwrap_or(30.).clamp(0., 255.);
    each_picture(editor, |editor| {
        adjust(editor, |source| {
            let mut pixels = source.into_rgba8();
            clear_background(&mut pixels, tolerance);
            Ok(pixels.into())
        })
    })
}

pub(super) fn compress(editor: &mut Session, args: &Value) -> CmdResult {
    let max = p::u64(args, "maxPixels").unwrap_or(1600).clamp(32, 20_000) as u32;
    each_picture(editor, |editor| {
        adjust(editor, |source| {
            if source.width().max(source.height()) <= max {
                return Ok(source);
            }
            Ok(source.resize(max, max, image::imageops::FilterType::Lanczos3))
        })
    })
}

pub(super) fn change_picture(editor: &mut Session, args: &Value) -> CmdResult {
    let data = match (p::str(args, "data"), p::str(args, "path")) {
        (Some(encoded), _) => {
            crate::cmd::insert::base64_decode(encoded).ok_or_else(|| CmdError::Params("The base64 value could not be decoded.".into()))?
        }
        (None, Some(path)) => crate::io::read_file(path).map_err(CmdError::Failed)?,
        (None, None) => return Err(CmdError::Params("Supply the file via `path` or `data`.".into())),
    };
    let (pixels_wide, pixels_high) = skaf_docs_geom::picture::probe(&data).map(|probe| (probe.width, probe.height)).map_err(|error| match error {
        skaf_docs_geom::picture::Refusal::Unsupported(reason) => CmdError::Failed(reason.into()),
        _ => CmdError::Failed("Choose an image in a supported format.".into()),
    })?;
    let extension = crate::cmd::insert::image_ext(&data);
    let replacement = editor.doc.add_media(data, extension);
    with_obj(editor, |object| {
        if let InlineObject::Image { media, w, h, crop, .. } = object {
            media.clone_from(&replacement);
            if pixels_wide > 0 && pixels_high > 0 && w.is_finite() && *w > 0. {
                let height = *w * pixels_high as f32 / pixels_wide as f32;
                if height.is_finite() && height > 0. {
                    *h = height;
                }
            }
            *crop = [0.; 4];
        }
    })
}

pub(super) fn style_picture(editor: &mut Session, args: &Value) -> CmdResult {
    let style = p::str(args, "style").unwrap_or("simpleFrame");
    each_picture(editor, |editor| {
        relook(editor, |look| {
            look.style = Some(style.to_owned());
            look.border = None;
        })
    })
}

pub(super) fn border_picture(editor: &mut Session, args: &Value) -> CmdResult {
    let color = p::str(args, "color").and_then(Rgb::parse).unwrap_or(Rgb::BLACK);
    let width = p::u64(args, "width").unwrap_or(4).clamp(1, 200) as u32;
    each_picture(editor, |editor| relook(editor, |look| look.border = Some((color, width))))
}

#[cfg(test)]
mod bitmap_lifetime {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn effect_history_does_not_retain_image_payloads_or_match_reused_names() {
        let pixels = Arc::new(vec![255; 4096]);
        let entry = PictureLook { drawn: Arc::downgrade(&pixels), ..Default::default() };
        let backup = entry.clone();
        assert!(backup.describes(&pixels));
        assert!(!entry.describes(&Arc::new(pixels.as_ref().clone())));
        drop(pixels);
        assert!(backup.drawn.upgrade().is_none());
    }
    #[test]
    fn canvas_preserves_fill_and_checks_both_extents() {
        for rgba in [[44; 4], [15, 0, 255, 128]] {
            let drawn = canvas(13, 2, rgba).unwrap();
            assert_eq!(drawn.into_raw(), rgba.repeat(26));
        }
        assert!(canvas(u32::MAX, u32::MAX, [0; 4]).is_err());
        assert_eq!(grown(1, 2, u32::MAX), None);
        assert_eq!(grown(200, 80, 3), Some((206, 86)));
    }
}
