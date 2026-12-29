//! Editable picture appearance stored with the flattened picture in DOCX.
use crate::{
    Selection, Session,
    doc::{Document, Pos, para::InlineObject},
    object_selection,
    render::image_size,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skaf_docs_engine::{
    CmdError, CmdResult, CommandSpec, Registry,
    cmd::objects::{
        crop_frame_offset, cropped_original_size, each_picture, edit_obj, selected,
        size_with_original,
    },
};
use std::sync::{Arc, LazyLock};

pub(crate) mod bitmap;

const EFFECT: &str = "picture.effects";
const RESET: &str = "picture.reset";
const CROP: &str = "picture.crop";
pub const REMOVE_BORDER: &str = "picture.removeBorder";
const VERSION: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Corner {
    #[default]
    Round,
    Squircle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shadow {
    pub enabled: bool,
    pub color: [u8; 3],
    pub opacity: u8,
    pub x: i16,
    pub y: i16,
    pub blur: u16,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            enabled: false,
            color: [0; 3],
            opacity: 45,
            x: 0,
            y: 8,
            blur: 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub border_color: [u8; 3],
    pub border_width: u16,
    pub corner: Corner,
    pub radius: u16,
    pub inner: Shadow,
    pub outer: Shadow,
}

impl Appearance {
    fn valid(self) -> bool {
        self.border_width <= 256
            && self.radius <= 256
            && [self.inner, self.outer].into_iter().all(|s| {
                s.opacity <= 100
                    && s.blur <= 256
                    && s.x.unsigned_abs() <= 256
                    && s.y.unsigned_abs() <= 256
            })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    version: u8,
    appearance: Appearance,
    effect: Option<String>,
    // Old documents can still carry a preset in the embedded PNG metadata.
    #[serde(rename = "preset", skip_serializing_if = "Option::is_none")]
    legacy_preset: Option<String>,
    padding: [u32; 4],
    // The chunk holds the working bitmap, followed by the original if they differ.
    source_size: Option<usize>,
}

impl Default for Stored {
    fn default() -> Self {
        Self {
            version: VERSION,
            appearance: Appearance::default(),
            effect: None,
            legacy_preset: None,
            padding: [0; 4],
            source_size: None,
        }
    }
}

fn stored(bytes: &[u8]) -> Option<(Stored, &[u8], &[u8])> {
    let (metadata, bitmaps) = bitmap::embedded(bytes)?;
    let state = decode_state(metadata)?;
    let (source, original) = match state.source_size {
        Some(size) if size > 0 && size < bitmaps.len() => bitmaps.split_at(size),
        Some(_) => return None,
        None => (bitmaps, bitmaps),
    };
    Some((state, source, original))
}

fn decode_state(metadata: &[u8]) -> Option<Stored> {
    let state: Stored = serde_json::from_slice(metadata).ok()?;
    (matches!(state.version, 1 | VERSION)
        && state.appearance.valid()
        && state.padding.into_iter().all(|pad| pad <= u16::MAX.into()))
    .then_some(state)
}

fn selected_media(session: &Session) -> Option<(Pos, &str, &Arc<Vec<u8>>)> {
    let (pos, InlineObject::Image { media, .. }) = selected(session)? else {
        return None;
    };
    let (media, bytes) = session.doc.media.get_key_value(&media)?;
    Some((pos, media, bytes))
}

/// Settings that can be edited before the full-resolution bitmap is ready.
#[derive(Clone, Default, PartialEq)]
pub struct Look {
    appearance: Appearance,
    legacy_preset: Option<String>,
    effect: Option<String>,
}

impl Look {
    fn from_state(state: &Stored) -> Self {
        Self {
            appearance: state.appearance,
            legacy_preset: state.legacy_preset.clone(),
            effect: state.effect.clone(),
        }
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    fn framed_preset(&self) -> bool {
        // The renderer uses a frame for presets other than these three treatments.
        self.legacy_preset
            .as_deref()
            .is_some_and(|style| !matches!(style, "rounded" | "softEdge" | "shadow"))
    }

    pub fn has_border(&self) -> bool {
        self.appearance.border_width != 0 || self.framed_preset()
    }

    pub fn edit(&mut self, id: &str, params: &Value) -> Result<(), CmdError> {
        match id {
            "picture.appearance" => {
                let appearance: Appearance = serde_json::from_value(params.clone())
                    .map_err(|error| CmdError::Params(error.to_string()))?;
                if !appearance.valid() {
                    return Err(CmdError::Params(
                        "The picture appearance values are out of range.".into(),
                    ));
                }
                self.legacy_preset = None;
                self.appearance = appearance;
            }
            "picture.border" => {
                self.legacy_preset = None;
                let color = params["color"]
                    .as_str()
                    .and_then(crate::doc::Rgb::parse)
                    .unwrap_or(crate::doc::Rgb::BLACK);
                self.appearance.border_color = [color.0, color.1, color.2];
                self.appearance.border_width = skaf_docs_engine::p::u64(params, "width")
                    .unwrap_or(4)
                    .clamp(1, 200) as u16;
            }
            REMOVE_BORDER => {
                self.appearance.border_width = 0;
                if self.framed_preset() {
                    self.legacy_preset = None;
                }
            }
            EFFECT => {
                let effect = params["effect"].as_str().unwrap_or("blur");
                self.effect = (effect != "none").then(|| effect.to_owned());
            }
            _ => return Err(CmdError::Unknown(id.to_owned())),
        }
        Ok(())
    }

    fn apply(self, picture: &mut Picture) {
        picture.state.appearance = self.appearance;
        picture.state.legacy_preset = self.legacy_preset;
        picture.state.effect = self.effect;
    }
}

pub fn look(session: &Session) -> Option<Look> {
    let (_, _, bytes) = selected_media(session)?;
    Some(bitmap_look(bytes))
}

fn bitmap_look(bytes: &[u8]) -> Look {
    bitmap::metadata(bytes)
        .and_then(decode_state)
        .map_or_else(Look::default, |state| Look::from_state(&state))
}

pub(crate) fn match_looks<'a>(
    session: &mut Session,
    key: &Pos,
    peers: impl Iterator<Item = &'a Pos>,
) -> Result<(), CmdError> {
    fn image_at<'s>(session: &'s Session, pos: &Pos) -> Result<(&'s str, [f32; 4]), CmdError> {
        if let Some(InlineObject::Image { media, crop, .. }) =
            session.doc.para_at(pos).and_then(|p| p.object_at(pos.off))
        {
            return Ok((media, *crop));
        }
        Err(fail("The selected picture changed."))
    }
    let (media, _) = image_at(session, key)?;
    let look = bitmap_look(
        session
            .doc
            .media
            .get(media)
            .ok_or_else(|| fail("The key picture could not be read."))?,
    );
    for pos in peers {
        let (media, crop) = image_at(session, pos)?;
        let bytes = session
            .doc
            .media
            .get(media)
            .ok_or_else(|| fail("The selected picture could not be read."))?;
        if bitmap_look(bytes) != look {
            let mut picture = Picture::from_media(session, pos.clone(), media, crop)?;
            look.clone().apply(&mut picture);
            picture.redraw(session)?;
        }
    }
    Ok(())
}

pub fn settings(session: &Session) -> Option<Appearance> {
    Some(look(session)?.appearance())
}

/// An isolated document snapshot. Rasterizing and indexing the new media do not
/// touch the live session. The editor checks its revision before committing.
pub struct LookJob {
    doc: Document,
    selection: Selection,
    originals: std::collections::HashMap<String, String>,
    picture_looks: std::collections::HashMap<String, skaf_docs_engine::cmd::objects::PictureLook>,
    look: Look,
}

impl LookJob {
    pub fn new(session: &Session, look: Look) -> Self {
        Self {
            doc: session.doc.clone(),
            selection: session.sel.clone(),
            originals: session.originals.clone(),
            picture_looks: session.picture_looks.clone(),
            look,
        }
    }

    pub fn render(self) -> Result<(Document, Value), CmdError> {
        let mut session = Session::new(self.doc);
        session.set_selection(self.selection);
        session.originals = self.originals;
        session.picture_looks = self.picture_looks;
        let mut picture = Picture::selected(&session)?;
        self.look.apply(&mut picture);
        let result = picture.redraw(&mut session)?;
        Ok((session.doc, result))
    }
}

pub fn saved_settings(bytes: &[u8]) -> Option<(Appearance, Option<String>)> {
    let state = decode_state(bitmap::metadata(bytes)?)?;
    Some((state.appearance, state.effect))
}

pub fn source_bitmap(bytes: &[u8]) -> Option<&[u8]> {
    stored(bytes).map(|(_, source, _)| source)
}

/// Run Word's bitmap effects against an isolated picture for thumbnails.
pub fn sample_effects<const N: usize>(
    bytes: Vec<u8>,
    (width, height): (u32, u32),
    modes: [&str; N],
) -> Option<[Option<Arc<Vec<u8>>>; N]> {
    let mut sample = sample_picture(bytes, (width, height)).ok()?;
    Some(modes.map(|mode| {
        native(&mut sample, EFFECT, &json!({"effect": mode})).ok()?;
        Some(selected_media(&sample)?.2.clone())
    }))
}

fn sample_edit(
    bytes: Vec<u8>,
    size: (u32, u32),
    id: &str,
    params: &Value,
) -> Result<Arc<Vec<u8>>, CmdError> {
    let mut sample = sample_picture(bytes, size)?;
    native(&mut sample, id, params)?;
    selected_media(&sample)
        .map(|(_, _, bytes)| bytes.clone())
        .ok_or_else(|| fail("The edited picture could not be read."))
}

fn sample_picture(bytes: Vec<u8>, (width, height): (u32, u32)) -> Result<Session, CmdError> {
    let mut doc = Document::new();
    let object = InlineObject::Image {
        media: doc.add_media(bytes, "png"),
        w: width as f32,
        h: height as f32,
        alt: String::new(),
        float: Default::default(),
        crop: [0.; 4],
        fx: Default::default(),
        ole: None,
    };
    let start = Pos::body(0, 0);
    let end = doc.insert_object(&start, object, &Default::default())?;
    let mut sample = Session::new(doc);
    sample.set_selection(Selection::new(start, end));
    Ok(sample)
}

fn single_picture(session: &Session) -> Option<&'static str> {
    (!matches!(
        object_selection(session),
        Some((_, InlineObject::Image { .. }))
    ) || !session.also_selected.is_empty())
    .then_some("Select a single picture.")
}

pub(super) fn install(commands: &mut Vec<CommandSpec>) {
    commands.retain(|command| command.id != "picture.style");
    for command in commands.iter_mut() {
        command.run = match command.id {
            EFFECT => |s, v| each_picture(s, |s| update(s, EFFECT, v)),
            RESET => |s, v| each_picture(s, |s| reset(s, v)),
            CROP => crop,
            "picture.size" => |s, v| size_with_original(s, v, original_size),
            "picture.border" => |s, v| each_picture(s, |s| update(s, "picture.border", v)),
            "picture.color" => |s, v| bitmap_edit(s, v, "picture.color"),
            "picture.compress" => |s, v| bitmap_edit(s, v, "picture.compress"),
            "picture.removeBackground" => |s, v| bitmap_edit(s, v, "picture.removeBackground"),
            "picture.corrections" => |s, v| bitmap_edit(s, v, "picture.corrections"),
            "picture.transparency" => |s, v| bitmap_edit(s, v, "picture.transparency"),
            "picture.iconColor" => |s, v| bitmap_edit(s, v, "picture.iconColor"),
            _ => continue,
        };
    }
    commands.push(CommandSpec::new("picture.appearance", "Picture appearance", "Picture Format › Appearance", |s, v| update(s, "picture.appearance", v))
        .params(r#"{"borderColor":[r,g,b],"borderWidth":px,"corner":"round|squircle","radius":px,"inner":shadow,"outer":shadow}"#)
        .when(single_picture));
    commands.push(
        CommandSpec::new(
            REMOVE_BORDER,
            "Remove border",
            "Picture Format › Appearance",
            |s, v| update(s, REMOVE_BORDER, v),
        )
        .when(single_picture),
    );
}

fn native(session: &mut Session, id: &str, params: &Value) -> CmdResult {
    static REGISTRY: LazyLock<Registry> = LazyLock::new(skaf_docs_engine::cmd::registry);
    let command = REGISTRY
        .get(id)
        .ok_or_else(|| fail("Picture command is unavailable."))?;
    (command.run)(session, params)
}

fn fail(message: &str) -> CmdError {
    CmdError::Failed(message.into())
}

fn bitmap_edit(session: &mut Session, params: &Value, id: &str) -> CmdResult {
    each_picture(session, |session| {
        let mut picture = Picture::selected(session)?;
        let absolute = matches!(
            id,
            "picture.color" | "picture.corrections" | "picture.transparency"
        );
        let base = if absolute {
            &picture.original
        } else {
            &picture.source
        };
        let size =
            image_size(base).ok_or_else(|| fail("The selected picture could not be read."))?;
        picture.source = sample_edit(base.to_vec(), size, id, params)?;
        let pos = picture.pos.clone();
        let result = picture.redraw(session)?;
        let clear_lum =
            id == "picture.corrections" || (id == "picture.color" && params["mode"] == "washout");
        let clear_alpha = id == "picture.transparency";
        if !clear_lum && !clear_alpha {
            return Ok(result);
        }
        let object = edit_obj(session, &pos, |object| {
            if let InlineObject::Image { fx, .. } = object {
                if clear_lum {
                    fx.bright = 0;
                    fx.contrast = 0;
                }
                if clear_alpha {
                    fx.transparency = 0;
                }
            }
        })?;
        Ok(json!({"object": object}))
    })
}

fn update(session: &mut Session, id: &str, params: &Value) -> CmdResult {
    if id == REMOVE_BORDER && look(session).is_some_and(|look| !look.has_border()) {
        return Ok(Value::Null);
    }
    let mut picture = Picture::selected(session)?;
    let mut look = Look::from_state(&picture.state);
    look.edit(id, params)?;
    look.apply(&mut picture);
    picture.redraw(session)
}

fn reset(session: &mut Session, params: &Value) -> CmdResult {
    let Ok(mut picture) = Picture::selected(session) else {
        return native(session, RESET, params);
    };
    picture.crop = [0.; 4];
    let original = picture.original.clone();
    let key = session
        .doc
        .add_media(original.as_ref().clone(), source_extension(&original));
    let size =
        image_size(&original).ok_or_else(|| fail("The original picture could not be read."))?;
    picture.replace(session, key, size, [0; 4], true)
}

fn source_extension(source: &[u8]) -> &'static str {
    image::guess_format(source)
        .ok()
        .and_then(|format| format.extensions_str().first().copied())
        .unwrap_or("png")
}

fn original_size(session: &Session, object: &InlineObject) -> Option<(f32, f32)> {
    let embedded_size = || {
        let InlineObject::Image { media, crop, .. } = object else {
            return None;
        };
        let rendered = session.doc.media.get(media)?;
        let (state, _, original) = stored(rendered)?;
        let (width, height) = image_size(original)?;
        let (_, [w, h]) = source_geometry(*crop, image_size(rendered)?, &state);
        Some((width as f32 * w * 0.75, height as f32 * h * 0.75))
    };
    embedded_size().or_else(|| cropped_original_size(session, object))
}

/// The source crop and the rendered frame's fraction of the full source, excluding style margins.
pub fn crop_geometry(session: &Session) -> Option<([f32; 4], [f32; 2])> {
    let (_, InlineObject::Image { crop, media, .. }) = object_selection(session)? else {
        return None;
    };
    let bytes = session.doc.media.get(media)?;
    let state = decode_state(bitmap::metadata(bytes)?)?;
    let size = image_size(bytes)?;
    let (frame, fraction) = source_geometry(*crop, size, &state);
    Some((frame, fraction))
}

pub fn preview_crop_source(
    session: &mut Session,
) -> Option<(Document, Selection, Arc<crate::layout::DocLayout>)> {
    session.preview_layout_with(crop_source)
}

fn crop_source(session: &mut Session) -> CmdResult {
    let mut picture = Picture::selected(session)?;
    picture.crop = [0.; 4];
    let source = picture.effected()?;
    let size =
        image_size(&source).ok_or_else(|| fail("The selected picture could not be read."))?;
    let key = session
        .doc
        .add_generated_media(source.as_ref().clone(), source_extension(&source));
    picture.replace(session, key, size, [0; 4], false)
}

fn crop(session: &mut Session, params: &Value) -> CmdResult {
    let (_, _, bytes) =
        selected_media(session).ok_or_else(|| CmdError::Disabled("Select a picture.".into()))?;
    if saved_settings(bytes).is_none() {
        return native(session, CROP, params);
    }
    let mut picture = Picture::selected(session)?;
    // Give the native crop command the source-space frame for its positioning and sizing.
    let source_size = image_size(&picture.source)
        .ok_or_else(|| fail("The selected picture could not be read."))?;
    let key = session.doc.add_generated_media(
        picture.source.as_ref().clone(),
        source_extension(&picture.source),
    );
    picture.replace(session, key, source_size, [0; 4], false)?;
    native(session, CROP, params)?;
    let (_, InlineObject::Image { crop, .. }) =
        selected(session).ok_or_else(|| fail("The selected picture changed."))?
    else {
        return Err(fail("The selected picture changed."));
    };
    picture.crop = crop;
    picture.old_crop = crop;
    picture.old_size = source_size;
    picture.old_padding = [0; 4];
    picture.redraw(session)
}

struct Picture {
    pos: Pos,
    source: Arc<Vec<u8>>,
    original: Arc<Vec<u8>>,
    state: Stored,
    crop: [f32; 4],
    old_crop: [f32; 4],
    old_size: (u32, u32),
    old_padding: [u32; 4],
}

impl Picture {
    fn selected(session: &Session) -> Result<Self, CmdError> {
        let Some((pos, InlineObject::Image { media, crop, .. })) = selected(session) else {
            return Err(CmdError::Disabled("Select a picture.".into()));
        };
        Self::from_media(session, pos, &media, crop)
    }

    fn from_media(
        session: &Session,
        pos: Pos,
        media: &str,
        crop: [f32; 4],
    ) -> Result<Self, CmdError> {
        let current = session
            .doc
            .media
            .get(media)
            .ok_or_else(|| fail("The selected picture could not be read."))?;
        let old_size =
            image_size(current).ok_or_else(|| fail("The selected picture could not be read."))?;
        let backup = session
            .originals
            .get(media)
            .and_then(|key| session.doc.media.get(key));
        let (state, source, original) = if let Some((state, source, original)) = stored(current) {
            let original = if state.version == 1 {
                backup.map_or(original, |bytes| bytes.as_slice())
            } else {
                original
            };
            let source = Arc::new(source.to_vec());
            let original = if original == source.as_slice() {
                source.clone()
            } else {
                Arc::new(original.to_vec())
            };
            (state, source, original)
        } else {
            (
                Stored::default(),
                current.clone(),
                backup.unwrap_or(current).clone(),
            )
        };
        let old_padding = state.padding;
        Ok(Self {
            pos,
            source,
            original,
            crop: source_geometry(crop, old_size, &state).0,
            old_crop: crop,
            old_size,
            old_padding,
            state,
        })
    }

    fn effected(&self) -> Result<Arc<Vec<u8>>, CmdError> {
        if let Some(mode) = &self.state.effect {
            let size = image_size(&self.source)
                .ok_or_else(|| fail("The selected picture could not be read."))?;
            return sample_edit(self.source.to_vec(), size, EFFECT, &json!({"effect": mode}));
        }
        Ok(self.source.clone())
    }

    fn redraw(mut self, session: &mut Session) -> CmdResult {
        let source = self.effected()?;
        let (png, padding, appearance) = bitmap::render(&source, &self.state, self.crop)
            .map_err(|error| CmdError::Failed(error.to_string()))?;
        self.state.appearance = appearance;
        self.state.version = VERSION;
        self.state.padding = padding;
        self.state.source_size = (self.source != self.original).then_some(self.source.len());
        let metadata =
            serde_json::to_vec(&self.state).map_err(|e| CmdError::Failed(e.to_string()))?;
        let original = self
            .state
            .source_size
            .map_or(&[][..], |_| self.original.as_slice());
        let output = bitmap::embed(png, &metadata, &self.source, original)
            .map_err(|error| CmdError::Failed(error.to_string()))?;
        let size = image_size(&self.source)
            .ok_or_else(|| fail("The selected picture could not be read."))?;
        let key = session.doc.add_generated_media(output, "png");
        self.replace(session, key, size, padding, false)
    }

    fn replace(
        &self,
        session: &mut Session,
        key: String,
        size: (u32, u32),
        padding: [u32; 4],
        reset: bool,
    ) -> CmdResult {
        let previous = std::cell::Cell::new(None);
        let locked = crate::drawing::is_locked(session, &self.pos);
        let object = edit_obj(session, &self.pos, |object| {
            let InlineObject::Image {
                media,
                w,
                h,
                float,
                crop,
                fx,
                ..
            } = object
            else {
                return;
            };
            if *media != key {
                previous.set(Some(std::mem::replace(media, key.clone())));
            }
            let axis = |i: usize, extent: &mut f32, old: u32, core: u32, flipped: bool| {
                let before = old as f32;
                let before_core =
                    (before - self.old_padding[i] as f32 - self.old_padding[i + 2] as f32).max(1.);
                let after = (core + padding[i] + padding[i + 2]) as f32;
                let scale =
                    *extent / (before * (1. - self.old_crop[i] - self.old_crop[i + 2]).max(0.05));
                let new_scale = scale * before_core / core as f32;
                let a = self.crop[i] * core as f32 / after;
                let b = self.crop[i + 2] * core as f32 / after;
                *extent = after * (1. - a - b).max(0.05) * new_scale;
                let edge = i + 2 * usize::from(flipped);
                let shift = (self.old_padding[edge] as f32 - self.old_crop[edge] * before) * scale
                    - (padding[edge] as f32 - self.crop[edge] * core as f32) * new_scale;
                (a, b, shift)
            };
            let original_size = [*w, *h];
            let (left, right, x) = axis(0, w, self.old_size.0, size.0, float.flip_h);
            let (top, bottom, y) = axis(1, h, self.old_size.1, size.1, float.flip_v);
            *crop = [left, top, right, bottom];
            if locked {
                // Padding and reset can change the bitmap, but the locked frame stays put.
                [*w, *h] = original_size;
            } else {
                crop_frame_offset(
                    float,
                    [x, y],
                    [*w - original_size[0], *h - original_size[1]],
                );
            }
            if reset {
                *fx = Default::default();
            }
        })?;
        if let Some(previous) = previous.into_inner()
            && !session.originals.values().any(|source| source == &previous)
            && !session.picture_looks.contains_key(&previous)
            && !session
                .picture_looks
                .values()
                .any(|look| look.base == previous)
        {
            session.doc.discard_unused_generated_media(&previous);
        }
        Ok(json!({"object": object}))
    }
}

fn source_geometry(crop: [f32; 4], size: (u32, u32), state: &Stored) -> ([f32; 4], [f32; 2]) {
    let size = [size.0 as f32, size.1 as f32];
    let axis = |i: usize| {
        let padding = [state.padding[i] as f32, state.padding[i + 2] as f32];
        let core = (size[i] - padding[0] - padding[1]).max(1.);
        let old_crop = [crop[i], crop[i + 2]];
        let source_crop = std::array::from_fn::<_, 2, _>(|edge| {
            let offset = if state.version == 1 {
                padding[edge]
            } else {
                0.
            };
            ((old_crop[edge] * size[i] - offset) / core).clamp(0., 0.95)
        });
        let fraction = size[i] * (1. - old_crop[0] - old_crop[1]).max(0.05) / core;
        (source_crop, fraction)
    };
    let ([l, r], width) = axis(0);
    let ([t, b], height) = axis(1);
    (crate::layout::crop_sides([l, t, r, b]), [width, height])
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};

    #[test]
    fn match_style_reuses_each_pictures_source_and_undoes_the_batch() -> anyhow::Result<()> {
        use crate::{doc::para::OBJ, drawing::MATCH_STYLE};

        let mut doc = Document::new();
        let mut sources = Vec::new();
        let mut picks = Vec::new();
        for (index, color) in [[255, 20, 30, 255], [20, 120, 190, 255], [40, 220, 90, 255]]
            .into_iter()
            .enumerate()
        {
            let pixels = image::RgbaImage::from_pixel(64, 48, image::Rgba(color));
            let mut png = Vec::new();
            PngEncoder::new(&mut png).write_image(
                pixels.as_raw(),
                64,
                48,
                ExtendedColorType::Rgba8,
            )?;
            let pos = Pos::body(0, index * OBJ.len_utf8());
            let object = InlineObject::Image {
                media: doc.add_media(png.clone(), "png"),
                w: 64.,
                h: 48.,
                alt: format!("Picture {}", index + 1),
                float: Default::default(),
                crop: [0.1, 0., 0., 0.],
                fx: Default::default(),
                ole: None,
            };
            doc.insert_object(&pos, object, &Default::default())?;
            sources.push(png);
            picks.push(pos);
        }
        let mut session = crate::editor_session(doc);
        session.run("select.addObject", &json!({"pos":picks[0]}))?;
        session.run(
            "picture.appearance",
            &json!(Appearance {
                border_width: 3,
                border_color: [60, 80, 155],
                outer: Shadow {
                    enabled: true,
                    ..Default::default()
                },
                ..Default::default()
            }),
        )?;
        session.run("picture.effects", &json!({"effect":"blur"}))?;
        let key_look = look(&session).unwrap();
        let before = session.doc.clone();
        let steps = session.undo_history().len();
        let params = json!({"key":picks[0]});
        session.also_selected = picks[1..].to_vec();
        session.run(MATCH_STYLE, &params)?;
        for (index, pos) in picks.iter().enumerate() {
            let drawing = session
                .doc
                .para_at(pos)
                .unwrap()
                .object_at(pos.off)
                .unwrap();
            let InlineObject::Image {
                media, alt, crop, ..
            } = drawing
            else {
                panic!("Expected an inline picture")
            };
            let bytes = &session.doc.media[media];
            assert!(bitmap_look(bytes) == key_look);
            assert_eq!(source_bitmap(bytes), Some(sources[index].as_slice()));
            assert_eq!(alt, &format!("Picture {}", index + 1));
            let original = Picture::from_media(&session, pos.clone(), media, *crop)?;
            assert!((original.crop[0] - 0.1).abs() < 0.001);
        }
        assert_eq!(session.undo_history().len(), steps + 1);
        let styled = session.doc.clone();
        session.also_selected = picks[1..].to_vec();
        session.run(MATCH_STYLE, &params)?;
        assert_eq!(session.undo_history().len(), steps + 1);
        assert!(session.undo());
        assert_eq!(session.doc, before);
        assert!(session.redo());
        assert_eq!(session.doc, styled);
        Ok(())
    }

    #[test]
    fn replaced_picture_media_is_kept_only_for_undo() -> anyhow::Result<()> {
        let pixels = image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 80, 180, 255]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(pixels.as_raw(), 8, 8, ExtendedColorType::Rgba8)?;
        let sample = sample_picture(png, (8, 8))?;
        let selection = sample.sel;
        let mut session = crate::editor_session(sample.doc);
        session.set_selection(selection);
        let mut appearance = Appearance {
            border_width: 2,
            ..Default::default()
        };
        session.run("picture.appearance", &json!(appearance))?;
        let (_, previous_key, previous) = selected_media(&session).unwrap();
        let previous_key = previous_key.to_owned();
        let previous = Arc::downgrade(previous);

        appearance.border_color = [30, 120, 180];
        session.run("picture.appearance", &json!(appearance))?;
        assert!(!session.doc.media.contains_key(&previous_key));
        assert!(session.undo());
        let (_, key, bytes) = selected_media(&session).unwrap();
        assert_eq!(key, previous_key);
        assert!(previous.ptr_eq(&Arc::downgrade(bytes)));
        assert!(session.redo());
        assert!(!session.doc.media.contains_key(&previous_key));
        let current = session.doc.clone();
        drop(session);
        assert!(
            previous.upgrade().is_none(),
            "the current document still owns old pixels"
        );
        assert_eq!(current.media.len(), 2);
        Ok(())
    }

    #[test]
    fn picture_lock_preserves_frame_through_styling_reset_and_reopen() -> anyhow::Result<()> {
        use crate::{Storage, drawing, editor_session};
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes).write_image(
            &vec![255; 96 * 72 * 4],
            96,
            72,
            ExtendedColorType::Rgba8,
        )?;
        let sample = sample_picture(bytes, (96, 72))?;
        let mut s = editor_session(sample.doc);
        s.set_selection(sample.sel);
        s.run(
            "arrange.bounds",
            &json!({"x":120,"y":175,"width":192,"height":144}),
        )?;
        s.run(drawing::LOCK_POSITION, &json!({"locked":true}))?;
        let frame = |s: &mut Session| {
            let (pos, _) = object_selection(s).unwrap();
            assert!(drawing::is_locked(s, &pos));
            let r = s.layout().object(&pos, 0).unwrap().rect;
            [r.x, r.y, r.w, r.h]
        };
        let expected = [120., 175., 192., 144.];
        assert_eq!(frame(&mut s), expected);
        s.run(
            "picture.appearance",
            &json!(Appearance {
                outer: Shadow {
                    enabled: true,
                    x: -8,
                    ..Shadow::default()
                },
                ..Appearance::default()
            }),
        )?;
        assert_eq!(frame(&mut s), expected);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("positioned-picture.docx");
        Storage::default().save(&path, &s.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut s = editor_session(doc);
        s.run("select.objects", &json!({"index":0}))?;
        assert_eq!(frame(&mut s), expected);
        for command in ["arrange.bounds", "picture.size", "picture.change", CROP] {
            assert!(
                (s.registry.get(command).unwrap().enabled)(&s).is_some(),
                "{command}"
            );
        }
        s.run(RESET, &json!({}))?;
        assert_eq!(frame(&mut s), expected);
        s.run(drawing::LOCK_POSITION, &json!({"locked":false}))?;
        s.run("picture.size", &json!({"width":96, "lockAspect":true}))?;
        let (w, h, _) = object_selection(&s).unwrap().1.frame().unwrap();
        assert_eq!((w, h), (96., 72.));
        Ok(())
    }

    #[test]
    fn appearance_and_effect_remain_editable_after_docx_save() -> anyhow::Result<()> {
        let mut bytes = Vec::new();
        let pixels =
            image::RgbaImage::from_fn(96, 72, |x, y| image::Rgba([x as u8, y as u8, 120, 255]));
        PngEncoder::new(&mut bytes).write_image(
            pixels.as_raw(),
            96,
            72,
            ExtendedColorType::Rgba8,
        )?;
        let mut doc = Document::new();
        let object = InlineObject::Image {
            media: doc.add_media(bytes.clone(), "png"),
            w: 96.,
            h: 72.,
            alt: String::new(),
            float: Default::default(),
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        };
        let start = Pos::body(0, 0);
        let end = doc.insert_object(&start, object, &Default::default())?;
        let selection = Selection::new(start, end);
        let mut session = crate::editor_session(doc);
        session.set_selection(selection.clone());
        let appearance = Appearance {
            border_color: [34, 75, 143],
            border_width: 3,
            corner: Corner::Squircle,
            radius: 24,
            inner: Shadow {
                enabled: true,
                color: [25, 30, 45],
                ..Shadow::default()
            },
            outer: Shadow {
                enabled: true,
                color: [90, 45, 31],
                x: -8,
                ..Shadow::default()
            },
        };
        session.run("picture.appearance", &serde_json::to_value(appearance)?)?;
        session.run(EFFECT, &json!({"effect": "invert"}))?;
        let (_, _, output) = selected_media(&session).unwrap();
        assert_eq!(saved_settings(output).unwrap().1.as_deref(), Some("invert"));
        assert_eq!(source_bitmap(output), Some(bytes.as_slice()));
        assert!(image_size(output).unwrap().0 > 96);

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Appearance.docx");
        crate::Storage::default().save(&path, &session.doc, true)?;
        let (_, doc) = crate::Storage::open(&path, std::fs::read(&path)?)?;
        let mut reopened = crate::editor_session(doc);
        reopened.set_selection(selection);
        assert_eq!(settings(&reopened), Some(appearance));

        let narrower = Appearance {
            border_width: 1,
            ..appearance
        };
        reopened.run("picture.appearance", &serde_json::to_value(narrower)?)?;
        let (_, _, output) = selected_media(&reopened).unwrap();
        assert_eq!(settings(&reopened), Some(narrower));
        assert_eq!(saved_settings(output).unwrap().1.as_deref(), Some("invert"));
        assert_eq!(source_bitmap(output), Some(bytes.as_slice()));
        reopened.run("edit.undo", &json!({}))?;
        assert_eq!(settings(&reopened), Some(appearance));
        reopened.run(RESET, &json!({}))?;
        assert_eq!(settings(&reopened), Some(Appearance::default()));
        let (_, _, output) = selected_media(&reopened).unwrap();
        assert_eq!(output.as_slice(), bytes);
        assert!(source_bitmap(output).is_none());
        Ok(())
    }

    #[test]
    fn prepared_picture_edit_preserves_shared_media() -> anyhow::Result<()> {
        let pixels = image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 80, 180, 255]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(pixels.as_raw(), 8, 8, ExtendedColorType::Rgba8)?;
        let sample = sample_picture(png, (8, 8))?;
        let selection = sample.sel;
        let mut session = crate::editor_session(sample.doc);
        session.set_selection(selection.clone());
        let first = Appearance {
            border_width: 2,
            ..Default::default()
        };
        session.run("picture.appearance", &json!(first))?;
        let (_, shared_key, shared) = selected_media(&session).unwrap();
        let shared_key = shared_key.to_owned();
        let shared = shared.clone();
        let (_, object) = selected(&session).unwrap();
        session
            .doc
            .insert_object(&selection.drag.end, object, &Default::default())?;
        session.set_selection(selection);

        let mut next = look(&session).unwrap();
        next.edit(
            "picture.appearance",
            &json!(Appearance {
                border_color: [30, 120, 180],
                ..first
            }),
        )?;
        let (doc, _) = LookJob::new(&session, next).render()?;
        assert!(Arc::ptr_eq(&doc.media[&shared_key], &shared));
        assert_eq!(doc.media.len(), 3);
        Ok(())
    }

    #[test]
    fn reset_restores_source_and_frame_after_mixed_edits() -> anyhow::Result<()> {
        let pixels = image::RgbImage::from_fn(160, 120, |x, y| image::Rgb([x as u8, y as u8, 180]));
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes).encode_image(&pixels)?;
        let mut doc = Document::new();
        let media = doc.add_media(bytes.clone(), "jpg");
        let object = InlineObject::Image {
            media,
            w: 160.,
            h: 120.,
            alt: String::new(),
            float: Default::default(),
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        };
        let start = Pos::body(0, 0);
        let end = doc.insert_object(&start, object.clone(), &Default::default())?;
        let selection = Selection::new(start, end);
        let crop =
            json!({"left":0.25,"top":0.125,"right":0.375,"bottom":0.25,"width":60,"height":75});
        let appearance = json!(Appearance {
            radius: 12,
            outer: Shadow {
                enabled: true,
                x: -8,
                y: 5,
                ..Shadow::default()
            },
            ..Appearance::default()
        });
        let rounded = json!(Appearance {
            radius: 12,
            ..Appearance::default()
        });
        let color = json!({"mode":"sepia"});
        let compress = json!({"maxPixels":80});
        for edits in [
            vec![],
            vec![
                ("picture.color", &color),
                ("picture.appearance", &appearance),
            ],
            vec![
                ("picture.appearance", &appearance),
                ("picture.compress", &compress),
            ],
            vec![("picture.appearance", &rounded), ("picture.color", &color)],
        ] {
            let mut session = crate::editor_session(doc.clone());
            session.set_selection(selection.clone());
            for (id, params) in edits {
                session.run(id, params)?;
            }
            session.run(CROP, &crop)?;
            let edited = selected_media(&session).unwrap().2.clone();
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("Reset.docx");
            crate::Storage::default().save(&path, &session.doc, true)?;
            let (_, doc) = crate::Storage::open(&path, std::fs::read(&path)?)?;
            let mut reopened = crate::editor_session(doc);
            reopened.set_selection(selection.clone());
            let (_, object) = object_selection(&reopened).unwrap();
            let source_fraction =
                crop_geometry(&reopened).map_or([0.375, 0.625], |(_, fraction)| fraction);
            let (ow, oh) = original_size(&reopened, object).unwrap();
            assert!((ow - 120. * source_fraction[0]).abs() < 0.01);
            assert!((oh - 90. * source_fraction[1]).abs() < 0.01);
            reopened.run("picture.size", &json!({"original":true}))?;
            let (_, InlineObject::Image { w, h, .. }) = object_selection(&reopened).unwrap() else {
                panic!("missing picture");
            };
            assert_eq!((*w, *h), (ow, oh));
            assert!(reopened.undo());

            reopened.run(RESET, &json!({}))?;
            assert_eq!(selected_media(&reopened).unwrap().2.as_slice(), bytes);
            let (_, InlineObject::Image { w, h, crop, fx, .. }) =
                object_selection(&reopened).unwrap()
            else {
                panic!("missing picture");
            };
            assert!(
                (*w - 160.).abs() < 0.01 && (*h - 120.).abs() < 0.01,
                "{w} × {h}"
            );
            assert_eq!(*crop, [0.; 4]);
            assert_eq!(*fx, Default::default());
            assert!(reopened.undo());
            assert_eq!(
                selected_media(&reopened).unwrap().2.as_slice(),
                edited.as_slice()
            );
            reopened.run(RESET, &json!({}))?;
            reopened.run(RESET, &json!({}))?;
            assert_eq!(selected_media(&reopened).unwrap().2.as_slice(), bytes);
        }
        Ok(())
    }

    #[test]
    fn remove_border_preserves_crop_and_appearance() -> anyhow::Result<()> {
        let pixels = image::RgbaImage::from_pixel(160, 120, image::Rgba([20, 80, 180, 255]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(
            pixels.as_raw(),
            160,
            120,
            ExtendedColorType::Rgba8,
        )?;
        let mut doc = Document::new();
        let object = InlineObject::Image {
            media: doc.add_media(png.clone(), "png"),
            w: 160.,
            h: 120.,
            alt: String::new(),
            float: Default::default(),
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        };
        let start = Pos::body(0, 0);
        let end = doc.insert_object(&start, object, &Default::default())?;
        let selection = Selection::new(start, end);
        for style in ["simpleFrame", "thickFrame", "rounded", "custom"] {
            let mut session = crate::editor_session(doc.clone());
            session.set_selection(selection.clone());
            session.run(
                CROP,
                &json!({"left":0.25,"top":0.125,"right":0.375,"bottom":0.25}),
            )?;
            if style == "custom" {
                session.run(
                    "picture.appearance",
                    &json!(Appearance {
                        border_width: 4,
                        border_color: [255; 3],
                        corner: Corner::Squircle,
                        radius: 12,
                        outer: Shadow {
                            enabled: true,
                            ..Shadow::default()
                        },
                        ..Appearance::default()
                    }),
                )?;
            } else {
                let mut legacy = Picture::selected(&session)?;
                legacy.state.legacy_preset = Some(style.into());
                if style == "rounded" {
                    legacy.state.appearance.border_width = 4;
                    legacy.state.appearance.border_color = [255; 3];
                }
                legacy.redraw(&mut session)?;
            }
            session.run(EFFECT, &json!({"effect":"invert"}))?;
            let before = look(&session).unwrap();
            assert!(before.has_border());
            let history = session.undo_history().len();
            let (crop, _) = crop_geometry(&session).unwrap();
            session.run(REMOVE_BORDER, &json!({}))?;
            let after = look(&session).unwrap();
            assert!(!after.has_border());
            assert_eq!(
                after.legacy_preset.as_deref(),
                (style == "rounded").then_some("rounded")
            );
            assert_eq!(
                after.appearance(),
                Appearance {
                    border_width: 0,
                    ..before.appearance()
                }
            );
            assert_eq!(after.effect, before.effect);
            let (removed_crop, _) = crop_geometry(&session).unwrap();
            for (old, new) in crop.into_iter().zip(removed_crop) {
                assert!((old - new).abs() < 0.0001);
            }
            let (_, _, output) = selected_media(&session).unwrap();
            assert_eq!(source_bitmap(output), Some(png.as_slice()));
            if matches!(style, "simpleFrame" | "thickFrame") {
                assert_eq!(image_size(output), Some((160, 120)));
            }
            assert_eq!(session.undo_history().len(), history + 1);
            assert!(session.undo());
            assert!(look(&session).unwrap() == before);
        }
        Ok(())
    }

    #[test]
    fn border_settings_replace_a_saved_preset() -> anyhow::Result<()> {
        let pixels = image::RgbaImage::from_pixel(24, 24, image::Rgba([20, 80, 180, 255]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(pixels.as_raw(), 24, 24, ExtendedColorType::Rgba8)?;
        let sample = sample_picture(png, (24, 24))?;
        let mut session = crate::editor_session(sample.doc);
        session.set_selection(sample.sel);
        assert!(session.registry.get("picture.style").is_none());

        let mut legacy = Picture::selected(&session)?;
        legacy.state.legacy_preset = Some("thickFrame".into());
        legacy.redraw(&mut session)?;
        let before = selected_media(&session).unwrap().2.clone();
        assert!(image_size(&before).unwrap().0 > 24);

        let appearance = Appearance {
            border_width: 2,
            border_color: [175, 60, 23],
            ..Appearance::default()
        };
        session.run("picture.appearance", &json!(appearance))?;
        let (_, _, after) = selected_media(&session).unwrap();
        let image = image::load_from_memory(after)?.into_rgba8();
        assert_eq!(image.dimensions(), (24, 24));
        assert_eq!(image.get_pixel(0, 0).0, [175, 60, 23, 255]);
        assert_eq!(image.get_pixel(2, 2).0, [20, 80, 180, 255]);
        assert!(look(&session).unwrap().legacy_preset.is_none());
        assert!(session.undo());
        assert_eq!(selected_media(&session).unwrap().2, &before);
        Ok(())
    }

    #[test]
    fn rounded_crop_keeps_its_source_scale_and_a_rounded_border() -> anyhow::Result<()> {
        let pixels =
            image::RgbaImage::from_fn(160, 120, |x, y| image::Rgba([x as u8, y as u8, 180, 255]));
        let mut png = Vec::new();
        PngEncoder::new(&mut png).write_image(
            pixels.as_raw(),
            160,
            120,
            ExtendedColorType::Rgba8,
        )?;
        let (png, pad, _) = bitmap::render(
            &png,
            &Stored {
                appearance: Appearance {
                    border_width: 3,
                    border_color: [255, 0, 0],
                    radius: 7,
                    ..Appearance::default()
                },
                ..Stored::default()
            },
            [0.25, 0.125, 0.375, 0.25],
        )?;
        assert_eq!(pad, [0; 4]);
        let rounded = image::load_from_memory(&png)?.into_rgba8();
        for (x, y) in [(40, 15), (99, 15), (40, 89), (99, 89)] {
            assert_eq!(rounded.get_pixel(x, y).0[3], 0);
        }
        assert_eq!(rounded.get_pixel(69, 15).0, [255, 0, 0, 255]);
        assert_eq!(rounded.get_pixel(69, 52).0, pixels.get_pixel(69, 52).0);
        Ok(())
    }

    #[test]
    fn crop_preview_and_apply_use_the_unpadded_picture() -> anyhow::Result<()> {
        let pixels =
            image::RgbaImage::from_fn(120, 100, |x, y| image::Rgba([x as u8, y as u8, 180, 255]));
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes).write_image(
            pixels.as_raw(),
            120,
            100,
            ExtendedColorType::Rgba8,
        )?;
        let mut doc = Document::new();
        let pos = Pos::body(0, 0);
        let object = InlineObject::Image {
            media: doc.add_media(bytes.clone(), "png"),
            w: 120.,
            h: 100.,
            alt: String::new(),
            float: crate::doc::para::Float {
                wrap: crate::doc::para::Wrap::InFrontOfText,
                x: 100.,
                y: 120.,
                rot: 90.,
                ..Default::default()
            },
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        };
        let end = doc.insert_object(&pos, object.clone(), &Default::default())?;
        let mut session = crate::editor_session(doc);
        session.set_selection(Selection::new(pos.clone(), end));
        session.run(
            "picture.appearance",
            &json!(Appearance {
                radius: 12,
                outer: Shadow {
                    enabled: true,
                    x: -20,
                    y: 0,
                    blur: 0,
                    ..Shadow::default()
                },
                ..Appearance::default()
            }),
        )?;
        let before = session.undo_history().len();
        session.run(
            CROP,
            &json!({"left": 1. / 6., "width": 100., "height": 100.}),
        )?;
        assert_eq!(session.undo_history().len(), before + 1);
        let (source_crop, fraction) = crop_geometry(&session).unwrap();
        assert!((source_crop[0] - 1. / 6.).abs() < 0.0001);
        assert!((fraction[0] - 1.).abs() < 0.0001);
        assert!((fraction[1] - 1.).abs() < 0.0001);

        let report = |doc: &Document| {
            let InlineObject::Image {
                w, h, float, media, ..
            } = doc.para_at(&pos).unwrap().object_at(0).unwrap()
            else {
                panic!("missing picture");
            };
            ((*w, *h), (float.x, float.y), doc.media[media].clone())
        };
        let (frame, _, adjusted) = report(&session.doc);
        assert!((frame.0 - 120.).abs() < 0.001 && (frame.1 - 100.).abs() < 0.001);
        let adjusted = image::load_from_memory(&adjusted)?.into_rgba8();
        assert_eq!(adjusted.get_pixel(72, 50).0, pixels.get_pixel(52, 50).0);

        let (preview, _, _) = preview_crop_source(&mut session).unwrap();
        let (frame, position, original) = report(&preview);
        assert!((frame.0 - 120.).abs() < 0.001 && (frame.1 - 100.).abs() < 0.001);
        assert!((position.0 - 100.).abs() < 0.001 && (position.1 - 120.).abs() < 0.001);
        assert_eq!(original.as_slice(), bytes);
        assert_eq!(session.undo_history().len(), before + 1);
        Ok(())
    }
}
