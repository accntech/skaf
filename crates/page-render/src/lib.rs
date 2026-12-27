//! Paint a Skaf Docs display list into premultiplied RGBA pixels.
#![allow(clippy::type_complexity, reason = "Raster commands carry font, point and color tuples.")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::{
    cell::Cell,
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
};

use document::{
    Document, Watermark,
    connector::{self, LineCap},
    effects::{self, ShapeEffects},
    para::ShapeKind,
    props::{Rgb, Shading},
};
use font_store::{FaceRef, FontDb, FontFace};
use layout::{
    Page,
    display::{DisplayOptions, Draw, Paint, Stroke, page_layers},
};
use units::{self as geom, MAX_RASTER_PIXELS, Point as DocPoint, Rect as DocRect};
use vello_cpu::{
    Pixmap, RenderContext, RenderSettings, Resources,
    kurbo::{self, Affine, BezPath, Line, PathEl, Point, Rect, Shape, Vec2},
    peniko::{self, ImageQuality, ImageSampler},
};

mod color_glyph;
mod context_pool;
pub mod icon_lib;
mod media;

pub use media::{decode_pixmap, decode_pixmap_fx, image_size, metafile_size};

#[cfg(test)]
use media::{CACHE_BYTES, MediaCache, OVERSIZED_GLYPHS_NOTED, cacheable, decode_pixmap_within, note_oversized_glyphs, shrink};
use media::{draw_page_picture, draw_vector, lock, pixmap_for, placed_for, premul_pixmap, vector_for, vectors};
#[cfg(test)]
use metafile::{Item, Picture, PlacedItem, Seg};

const WHITE: Rgb = Rgb(255, 255, 255);
const BLACK: Rgb = Rgb(0, 0, 0);
const LABEL_FONT: &str = "Source Sans 3";
const PIXEL_SIZE: usize = 4;

pub const DARK_PAPER: u8 = 51;
pub const SEPIA_PAPER: Rgb = Rgb(226, 217, 208);
pub const MAX_SIDE: u32 = 16_000;

pub fn default_threads() -> u16 {
    if cfg!(target_arch = "wasm32") {
        return 0;
    }
    static WORKERS: OnceLock<u16> = OnceLock::new();
    *WORKERS.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(3, usize::from);
        cores.saturating_sub(1).clamp(1, 8) as u16
    })
}

/// Row-major, premultiplied RGBA8 pixels.
#[derive(Clone, Default)]
pub struct Rendered<P = Vec<u8>> {
    pub size: [u32; 2],
    pub pixels: P,
}

impl<P> Rendered<P> {
    pub const fn with_pixels(size: [u32; 2], pixels: P) -> Self {
        Self { size, pixels }
    }

    pub const fn width(&self) -> u32 {
        self.size[0]
    }
    pub const fn height(&self) -> u32 {
        self.size[1]
    }
}

impl Rendered {
    pub fn into_straight(mut self) -> Vec<u8> {
        unpremultiply(&mut self.pixels);
        self.pixels
    }

    /// PNG export consumes the raster allocation and converts it in place.
    pub fn into_png(self) -> Vec<u8> {
        image_bytes("PNG", self.consume_png())
    }

    fn consume_png(mut self) -> Result<Vec<u8>, String> {
        let (width, height) = (self.width(), self.height());
        if self.encoding_size().is_none() {
            return Err(format!("{width}×{height} cannot contain {} RGBA bytes", self.pixels.len()));
        }
        unpremultiply(&mut self.pixels);
        let image = image::RgbaImage::from_raw(width, height, self.pixels).ok_or_else(|| "invalid PNG image dimensions".to_owned())?;
        geom::picture::encode_png(&image.into())
    }
}

fn unpremultiply(pixels: &mut [u8]) {
    for [r, g, b, a] in pixels.as_chunks_mut::<PIXEL_SIZE>().0 {
        let opacity = *a;
        *r = straight(*r, opacity);
        *g = straight(*g, opacity);
        *b = straight(*b, opacity);
    }
}

fn straight(value: u8, alpha: u8) -> u8 {
    match alpha {
        0 | 255 => value,
        alpha => {
            let a = u16::from(alpha);
            ((u16::from(value) * 255 + a / 2) / a).min(255) as u8
        }
    }
}

impl<P: AsRef<[u8]>> Rendered<P> {
    pub fn as_view(&self) -> Rendered<&[u8]> {
        Rendered::with_pixels(self.size, self.pixels.as_ref())
    }

    pub fn to_straight(&self) -> Vec<u8> {
        let mut out = self.pixels.as_ref().to_vec();
        unpremultiply(&mut out);
        out
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width() || y >= self.height() {
            return [0; 4];
        }
        // The fields are public and may contain sizes larger than a wasm
        // address, so do the index math before narrowing to usize.
        let position = u64::from(y) * u64::from(self.width()) + u64::from(x);
        let Ok(position) = usize::try_from(position) else { return [0; 4] };
        match self.pixels.as_ref().as_chunks::<PIXEL_SIZE>().0.get(position) {
            Some(&[r, g, b, a]) if a > 0 => [straight(r, a), straight(g, a), straight(b, a), a],
            _ => [0; 4],
        }
    }

    fn encoding_size(&self) -> Option<usize> {
        let required = geom::rgba_bytes(self.width(), self.height())?;
        let length = self.pixels.as_ref().len();
        (geom::rgba_fits(self.width(), self.height(), MAX_RASTER_PIXELS * PIXEL_SIZE as u64) && required == length as u64)
            .then_some(length / PIXEL_SIZE)
    }

    pub fn to_png(&self) -> Vec<u8> {
        self.encode("PNG", |image, _| {
            let pixels = image::RgbaImage::from_raw(image.width(), image.height(), image.to_straight())
                .ok_or_else(|| "invalid PNG image dimensions".to_owned())?;
            geom::picture::encode_png(&pixels.into())
        })
    }

    /// Composite onto white before storing as RGB JPEG.
    pub fn to_jpeg(&self, quality: u8) -> Vec<u8> {
        self.encode("JPEG", |frame, count| {
            let mut rgb = Vec::with_capacity(count * 3);
            for &[r, g, b, a] in frame.pixels.as_ref().as_chunks::<PIXEL_SIZE>().0 {
                let white = u16::from(255 - a);
                // Match straight-RGBA composition while avoiding a temporary
                // straight image with four bytes per pixel.
                rgb.extend([r, g, b].map(|c| (u16::from(straight(c, a)) * u16::from(a) / 255 + white) as u8));
            }
            geom::picture::encode_jpeg(&rgb, frame.width(), frame.height(), quality)
        })
    }

    fn encode(&self, format: &str, write: impl FnOnce(&Self, usize) -> Result<Vec<u8>, String>) -> Vec<u8> {
        let result = self
            .encoding_size()
            .ok_or_else(|| format!("{}×{} cannot contain {} RGBA bytes", self.width(), self.height(), self.pixels.as_ref().len()))
            .and_then(|count| write(self, count));
        image_bytes(format, result)
    }
}

fn image_bytes(format: &str, result: Result<Vec<u8>, String>) -> Vec<u8> {
    result.unwrap_or_else(|error| {
        log::error!("{format} raster export failed: {error}");
        Vec::new()
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LcdOrder {
    Rgb,
    Bgr,
}

/// Settings for painting paper, text, and optional editing marks.
#[derive(Clone, Debug, Default)]
pub struct RenderOptions {
    pub display: DisplayOptions,
    pub appearance: PaperAppearance,
    pub glyphs: ScreenGlyphs,
}

/// Palette selection and editor-mark contrast.
#[derive(Clone, Copy, Debug)]
pub struct PaperAppearance {
    pub paper: Rgb,
    pub mark_color: Rgb,
    pub dark: bool,
    pub dark_paper: u8,
    /// Override document paper and suppress the page background image.
    pub read_paper: Option<Rgb>,
}

impl Default for PaperAppearance {
    fn default() -> Self {
        Self { paper: WHITE, mark_color: Rgb(43, 87, 154), dark: false, dark_paper: DARK_PAPER, read_paper: None }
    }
}

/// Screen-only raster settings. Image export uses the defaults.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScreenGlyphs {
    pub text_darkening: f32,
    pub baseline_snap: bool,
    pub hinting: bool,
    pub lcd: Option<LcdOrder>,
}

#[derive(Clone, Copy)]
struct GlyphRaster {
    hint: bool,
    snap_baseline: bool,
    widen: f64,
}

#[derive(Clone, Copy)]
enum PagePalette {
    Document,
    Dark { base: u16 },
}

impl PagePalette {
    fn foreground(self, original: Rgb) -> Rgb {
        match self {
            Self::Document => original,
            Self::Dark { base } => {
                let Rgb(r, g, b) = invert_lightness(original);
                let lift = |component: u8| (base + (255 - base) * u16::from(component) / 255) as u8;
                Rgb(lift(r), lift(g), lift(b))
            }
        }
    }

    fn background(self, original: Rgb) -> Rgb {
        match self {
            Self::Document => original,
            Self::Dark { .. } => {
                let Rgb(r, g, b) = original;
                let dim = |component: u8| 16 + (u16::from(component) * 58 / 255) as u8;
                Rgb(dim(r), dim(g), dim(b))
            }
        }
    }

    fn text(self, ink: Rgb, behind: Option<Rgb>) -> Rgb {
        let projected = self.foreground(ink);
        let (Self::Dark { .. }, Some(behind)) = (self, behind) else { return projected };
        let bright = if ink.luma() > projected.luma() { ink } else { projected };
        if contrast(bright, self.background(behind)) >= 4.5 { bright } else { WHITE }
    }
}

impl RenderOptions {
    fn raster_for(&self, upright: bool, color_font: bool, opacity: f32, px: f64) -> GlyphRaster {
        let widen = if opacity >= 1. && self.glyphs.text_darkening.is_finite() {
            stem_darkening(px) * f64::from(self.glyphs.text_darkening.clamp(0., 2.))
        } else {
            0.
        };
        GlyphRaster { hint: upright && self.glyphs.hinting && !color_font, snap_baseline: upright && self.glyphs.baseline_snap, widen }
    }

    pub fn paper_of(&self, doc: &Document) -> Rgb {
        self.resolve_paper(doc.settings.page_color)
    }

    pub fn blank_paper(&self) -> Rgb {
        self.resolve_paper(None)
    }

    fn resolve_paper(&self, document: Option<Rgb>) -> Rgb {
        let selected = self.appearance.read_paper.or(document).unwrap_or(self.appearance.paper);
        self.ink(selected)
    }

    fn palette(&self) -> PagePalette {
        if self.appearance.dark { PagePalette::Dark { base: u16::from(self.appearance.dark_paper) } } else { PagePalette::Document }
    }

    pub fn ink(&self, original: Rgb) -> Rgb {
        self.palette().foreground(original)
    }

    pub fn ink_bg(&self, original: Rgb) -> Rgb {
        self.palette().background(original)
    }

    pub fn ink_text(&self, original: Rgb, behind: Option<Rgb>) -> Rgb {
        self.palette().text(original, behind)
    }
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    static LINEAR: OnceLock<[f32; 256]> = OnceLock::new();
    let ramp = LINEAR.get_or_init(|| {
        std::array::from_fn(|i| {
            let value = i as f32 / 255.;
            if value > 0.04045 { ((value + 0.055) / 1.055).powf(2.4) } else { value / 12.92 }
        })
    });
    let luma = |Rgb(r, g, b)| 0.05 + 0.2126 * ramp[usize::from(r)] + 0.7152 * ramp[usize::from(g)] + 0.0722 * ramp[usize::from(b)];
    let (a, b) = (luma(a), luma(b));
    a.max(b) / a.min(b)
}

pub fn invert_lightness(Rgb(r, g, b): Rgb) -> Rgb {
    let channels = [r, g, b];
    let maximum = r.max(g).max(b);
    let minimum = r.min(g).min(b);
    let [r, g, b] = channels.map(|c| u8::MAX - maximum + (c - minimum));
    Rgb(r, g, b)
}

fn opacity(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0., 1.) } else { 1. }
}

fn color(Rgb(r, g, b): Rgb, alpha: f32) -> peniko::Color {
    peniko::Color::from_rgba8(r, g, b, (alpha.clamp(0., 1.) * 255.) as u8)
}

fn color_ramp(stops: &[(f32, Rgb, f32)], ink: &impl Fn(Rgb) -> Rgb) -> Vec<peniko::ColorStop> {
    stops
        .iter()
        .filter(|stop| stop.0.is_finite())
        .map(|&(position, rgb, opacity)| peniko::ColorStop::from((position.clamp(0., 1.), color(ink(rgb), opacity))))
        .collect()
}

fn brush(context: &mut RenderContext, paint: &Paint, ink: impl Fn(Rgb) -> Rgb) {
    let gradient = match paint {
        Paint::Solid(rgb, alpha) => {
            context.set_paint(color(ink(*rgb), *alpha));
            return;
        }
        Paint::Linear { p0: (x, y), p1: (u, v), stops } => {
            let start = Point::new(f64::from(*x), f64::from(*y));
            let end = Point::new(f64::from(*u), f64::from(*v));
            (peniko::Gradient::new_linear(start, end), stops)
        }
        Paint::Radial { c: (x, y), r: radius, stops } => (peniko::Gradient::new_radial((f64::from(*x), f64::from(*y)), *radius), stops),
    };
    let ramp = color_ramp(gradient.1, &ink);
    if ramp.is_empty() {
        context.set_paint(color(BLACK, 0.));
    } else {
        context.set_paint(gradient.0.with_stops(ramp.as_slice()));
    }
}

#[derive(Clone, Copy)]
struct Canvas {
    dimensions: (u16, u16),
    view: Affine,
}

impl Canvas {
    fn sized(wanted: (u32, u32), placement: Affine, cap: u64) -> Self {
        let (width, height) = (wanted.0.clamp(1, MAX_SIDE), wanted.1.clamp(1, MAX_SIDE));
        let (w, h) = geom::fit_pixels(width, height, cap);
        let view = if placement.is_finite() {
            Affine::scale_non_uniform(f64::from(w) / f64::from(width), f64::from(h) / f64::from(height)) * placement
        } else {
            Affine::IDENTITY
        };
        Self { dimensions: (w as u16, h as u16), view }
    }

    fn device(self) -> Rect {
        let (width, height) = self.dimensions;
        Rect::new(0., 0., f64::from(width), f64::from(height))
    }

    fn subject(self) -> Rect {
        self.view.inverse().transform_rect_bbox(self.device()).inflate(40., 40.)
    }

    fn read(self, context: &mut RenderContext) -> Rendered {
        let (w, h) = self.dimensions;
        let mut pixels = vec![0; usize::from(w) * usize::from(h) * PIXEL_SIZE];
        if let Some(target) = vello_cpu::PixmapMut::new(w, h, &mut pixels) {
            context.flush();
            context.render(target, &mut Resources::new());
        }
        Rendered::with_pixels([w.into(), h.into()], pixels)
    }
}

fn valid_scale(scale: f32) -> f64 {
    if scale > 0. && scale.is_finite() { f64::from(scale) } else { 1. }
}

fn dimensions(area: (f32, f32), scale: f64) -> (u32, u32) {
    let pixels = |points: f32| (points * scale as f32).ceil() as u32;
    (pixels(area.0), pixels(area.1))
}

fn area_map(rect: DocRect, zoom: f64) -> Affine {
    let origin = if rect.x.is_finite() && rect.y.is_finite() { (f64::from(rect.x), f64::from(rect.y)) } else { (0., 0.) };
    Affine::scale(zoom) * Affine::translate((-origin.0, -origin.1))
}

pub fn render_page(doc: &Document, page: &Page, scale: f32, options: &RenderOptions) -> Rendered {
    let zoom = valid_scale(scale);
    let (width, height) = dimensions((page.w, page.h.min(1.0e6)), zoom);
    render_region(doc, page, width, height, Affine::scale(zoom), options)
}

pub fn render_region(doc: &Document, page: &Page, w: u32, h: u32, view: Affine, opts: &RenderOptions) -> Rendered {
    let target = Canvas::sized((w, h), view, MAX_RASTER_PIXELS);
    paint_canvas(doc, page, opts, target)
}

#[cfg(test)]
fn render_region_capped(doc: &Document, page: &Page, w: u32, h: u32, view: Affine, opts: &RenderOptions, max_pixels: u64) -> Rendered {
    paint_canvas(doc, page, opts, Canvas::sized((w, h), view, max_pixels))
}
fn paint_canvas(doc: &Document, page: &Page, opts: &RenderOptions, canvas: Canvas) -> Rendered {
    let inked_text = Cell::new(false);
    let layers = page_layers(doc, page, &opts.display);
    let visible = canvas.subject();
    let _lease = media::prefetch(doc, &layers, canvas.view, &visible);
    let render = |shift| {
        let mut context = context_pool::CONTEXTS.take(canvas.dimensions.0, canvas.dimensions.1);
        context.set_transform(Affine::IDENTITY);
        context.set_paint(color(opts.paper_of(doc), 1.));
        context.fill_rect(&canvas.device());

        if visible.is_finite() {
            if opts.appearance.read_paper.is_none() {
                draw_page_picture(&mut context, doc, page, canvas.view);
            }
            if let Some(mark) = &doc.settings.watermark {
                draw_watermark(&mut context, canvas.view, page, mark, opts);
            }

            let paint = Painter { doc, options: opts, text_drawn: &inked_text, stripe_shift: shift };
            for (alpha, commands) in &layers {
                let alpha = opacity(*alpha);
                if alpha == 0. || commands.is_empty() {
                    continue;
                }
                if alpha < 1. {
                    context.push_opacity_layer(alpha);
                }
                paint.draw(&mut context, commands, Placement { view: canvas.view, visible });
                if alpha < 1. {
                    context.pop_layer();
                }
            }
        }
        let image = canvas.read(&mut context);
        context_pool::CONTEXTS.give_back(context);
        image
    };

    let mut base = render(0.);
    if let Some(order) = opts.glyphs.lcd
        && inked_text.get()
    {
        // Reuse the display list and prepared images for the side stripes.
        // Blend one side immediately so only two pixel buffers coexist.
        let direction = if order == LcdOrder::Rgb { 1. / 3. } else { -1. / 3. };
        for (channel, shift) in [(0, direction), (2, -direction)] {
            let stripe = render(shift);
            mix_channel(&mut base.pixels, &stripe.pixels, channel);
        }
    }
    base
}

fn mix_channel(pixels: &mut [u8], stripe: &[u8], index: usize) {
    let surface = pixels.as_chunks_mut::<PIXEL_SIZE>().0;
    let source = stripe.as_chunks::<PIXEL_SIZE>().0;
    for (dst, sample) in surface.iter_mut().zip(source) {
        dst[index] = sample[index].min(dst[3]);
    }
}

#[cfg(test)]
fn take_lcd_channels(pixels: &mut [u8], red: &[u8], blue: &[u8]) {
    let count = pixels.len().min(red.len()).min(blue.len());
    let area = &mut pixels[..count];
    mix_channel(area, red, 0);
    mix_channel(area, blue, 2);
}

pub fn render_area(doc: &Document, page: &Page, area: DocRect, scale: f32, opts: &RenderOptions) -> Rendered {
    let zoom = valid_scale(scale);
    let (width, height) = dimensions((area.w, area.h), zoom);
    render_region(doc, page, width, height, area_map(area, zoom), opts)
}

pub fn render_area_to(doc: &Document, page: &Page, area: DocRect, w: u32, h: u32, opts: &RenderOptions) -> Rendered {
    let (w, h) = (w.clamp(1, MAX_SIDE), h.clamp(1, MAX_SIDE));
    let (sx, sy) = (f64::from(w) / f64::from(area.w), f64::from(h) / f64::from(area.h));
    let map = if sx.is_finite() && sy.is_finite() && sx > 0. && sy > 0. && area.x.is_finite() && area.y.is_finite() {
        Affine::scale_non_uniform(sx, sy) * area_map(area, 1.)
    } else {
        area_map(area, 1.)
    };
    render_region(doc, page, w, h, map, opts)
}

/// Paint a transparent object preview using grayscale antialiasing.
pub fn render_items(doc: &Document, items: &[Draw], area: DocRect, scale: f32, opts: &RenderOptions) -> Rendered {
    let zoom = valid_scale(scale);
    let frame = Canvas::sized(dimensions((area.w, area.h), zoom), area_map(area, zoom), MAX_RASTER_PIXELS);
    let mut context = serial_surface(frame);
    let visible = frame.subject();
    if visible.is_finite() {
        let paint = Painter { doc, options: opts, text_drawn: &Cell::new(false), stripe_shift: 0. };
        paint.draw(&mut context, items, Placement { view: frame.view, visible });
    }
    frame.read(&mut context)
}

fn serial_surface(frame: Canvas) -> RenderContext {
    RenderContext::new_with(frame.dimensions.0, frame.dimensions.1, RenderSettings { num_threads: 0, ..Default::default() })
}

pub fn background_at(doc: &Document, page: &Page, opts: &RenderOptions, x: f32, y: f32) -> Rgb {
    let Rgb(r, g, b) = opts.paper_of(doc);
    let mut current = [r, g, b].map(f32::from);
    if x.is_finite() && y.is_finite() {
        for (alpha, commands) in page_layers(doc, page, &opts.display) {
            let mut layer = current;
            blend_backgrounds(&commands, DocPoint::new(x, y), opts, &mut layer, 0);
            over(&mut current, layer, opacity(alpha));
        }
    }
    let [r, g, b] = current.map(|v| v.round().clamp(0., 255.) as u8);
    Rgb(r, g, b)
}

fn over(dest: &mut [f32; 3], ink: [f32; 3], alpha: f32) {
    for (original, color) in dest.iter_mut().zip(ink) {
        *original += (color - *original) * alpha;
    }
}

fn blend_backgrounds(items: &[Draw], point: DocPoint, opts: &RenderOptions, bg: &mut [f32; 3], depth: u32) {
    // Caret queries only consider paint in the page's orientation. Nested
    // figures and clip groups are only traversed while the point is visible.
    let mut levels = vec![(items.iter(), depth)];
    while let Some((list, depth)) = levels.last_mut() {
        let Some(item) = list.next() else {
            levels.pop();
            continue;
        };
        let next = *depth + 1;
        match item {
            Draw::Figure { draws, .. } if next <= 16 => levels.push((draws.iter(), next)),
            Draw::Clip { rect, items } if next <= 16 && rect.contains(point) => levels.push((items.iter(), next)),
            _ => {
                if let Some((Rgb(r, g, b), alpha)) = sample_ink(item, point, opts) {
                    over(bg, [r, g, b].map(f32::from), opacity(alpha));
                }
            }
        }
    }
}

fn sample_ink(item: &Draw, point: DocPoint, opts: &RenderOptions) -> Option<(Rgb, f32)> {
    match item {
        Draw::Fill { rect, color: rgb, text_bg, alpha } if rect.contains(point) => {
            let color = if *text_bg { opts.ink_bg(*rgb) } else { opts.ink(*rgb) };
            Some((color, *alpha))
        }
        Draw::Path { segs, fill: Some(fill), stroke: None, .. }
            if layout::display::seg_path(segs).contains(Point::new(point.x.into(), point.y.into())) =>
        {
            let (rgb, alpha) = fill.at(point.x, point.y);
            Some((opts.ink(rgb), alpha))
        }
        Draw::TextShade { rect, shading, alpha } if rect.contains(point) => {
            let sample = |axis: f32| (axis / Shading::SAMPLE_SIZE).floor().rem_euclid(Shading::TILE_SIZE as f32) as usize;
            shading.color_at(sample(point.x), sample(point.y)).map(|c| (opts.ink_bg(c), *alpha))
        }
        Draw::Shape { rect, kind, fill: Some(fill), corner, effects, .. } if *kind != ShapeKind::Line && rect.contains(point) => {
            let frame = kurbo_rect(rect);
            let point_2d = Point::new(point.x.into(), point.y.into());
            if !shape_path(*kind, frame, *corner).contains(point_2d) {
                return None;
            }
            let (rgb, flat_alpha) = fill.at(point.x, point.y);
            let alpha = effects.sanitized().soft_edge.map_or(flat_alpha, |radius| {
                let radius = softness(*rect, radius);
                fill.soft_bands(radius)
                    .into_iter()
                    .filter_map(|(grow, paint)| {
                        let frame = frame.inflate(f64::from(grow), f64::from(grow));
                        (frame.width() > 0. && frame.height() > 0. && shape_path(*kind, frame, *corner).contains(point_2d))
                            .then(|| paint.at(point.x, point.y).1)
                    })
                    .fold(0., |alpha, band| alpha + (1. - alpha) * band)
            });
            Some((opts.ink(rgb), alpha))
        }
        _ => None,
    }
}

fn font_view(face: &FontFace) -> f64 {
    if face.upem.is_finite() && face.upem > 0. { face.upem } else { 1000. }
}

pub fn render_text_line(face: &FontFace, text: &str, size: f32, w: f32, h: f32, margin: f32, scale: f32) -> Rendered {
    let nonnegative = |number: f32, fallback: f32| if number.is_finite() && number >= 0. { number } else { fallback };
    let w = nonnegative(w, 1.);
    let h = nonnegative(h, 1.);
    let zoom = valid_scale(scale).min(16.);
    let frame = Canvas::sized(dimensions((w, h), zoom), Affine::scale(zoom), MAX_RASTER_PIXELS);
    let mut context = serial_surface(frame);
    context.set_paint(color(WHITE, 1.));
    context.fill_rect(&frame.device());
    context.set_paint(color(BLACK, 1.));

    let native = font_view(face);
    let point_size = f64::from(nonnegative(size, 12.)).min(1000.);
    let scale = point_size / native;
    let cap = if face.cap_height.is_finite() { face.cap_height.clamp(native * 0.3, native) } else { native * 0.7 };
    let baseline = (f64::from(h) + cap * scale) * 0.5;
    let mut pen = f64::from(nonnegative(margin, 0.).min(1000.));
    let color_font = face.has_color_glyphs();
    for glyph in font_store::shape(face, text, &[], |character| character) {
        let x = pen + f64::from(glyph.offset[0]) * scale;
        let y = baseline - f64::from(glyph.offset[1]) * scale;
        let place = frame.view * Affine::translate((x, y)) * Affine::scale(scale);
        if color_font && let Some(bitmap) = color_glyph::drawable(face, glyph.gid, point_size * zoom, false) {
            color_glyph::draw(&mut context, &bitmap, place, native, color(BLACK, 1.), 1.);
            context.set_paint(color(BLACK, 1.));
        } else {
            let outline = face.glyph_outline(glyph.gid);
            paint_outline(&mut context, &outline, place, None);
        }
        pen += f64::from(glyph.x_advance) * scale;
        if pen > f64::from(w) {
            break;
        }
    }
    frame.read(&mut context)
}

fn draw_watermark(context: &mut RenderContext, view: Affine, page: &Page, watermark: &Watermark, options: &RenderOptions) {
    let Some((face, _, glyphs)) = layout::watermark_run(watermark, usize::MAX) else { return };
    let units = face.upem.max(1.);
    let advance = glyphs.iter().map(|g| f64::from(g.x_advance)).sum::<f64>();
    let width = (page.w - page.markup.max(0.)).max(1.);
    let [box_w, box_h] = watermark.frame(width, page.h).map(f64::from);
    let scale = box_h.min(2000.) / units;
    if advance <= 0. || scale <= 0. {
        return;
    }
    let center = if page.body.w > 0. && page.body.h > 0. {
        (f64::from(page.body.x + page.body.w * 0.5), f64::from(page.body.y + page.body.h * 0.5))
    } else {
        (f64::from(width * 0.5), f64::from(page.h.min(2000.) * 0.5))
    };
    let rotation = if watermark.placement.diagonal { -std::f64::consts::FRAC_PI_4 } else { 0. };
    let descent = (font_store::word::line_metrics(&face).1 / units).clamp(0., 1.);
    let origin = Affine::translate((-box_w * 0.5, box_h * (0.5 - descent)));
    let matrix = view * Affine::translate(center) * Affine::rotate(rotation) * origin * Affine::scale_non_uniform(box_w / advance, scale);
    context.set_paint(color(options.ink(watermark.ink.color), if watermark.ink.semitransparent { 0.35 } else { 0.8 }));
    let mut pen = 0.;
    for glyph in glyphs.iter() {
        let outline = FontDb::global().outline(&face, glyph.gid);
        paint_outline(context, &outline, matrix * Affine::translate((pen, 0.)), None);
        pen += f64::from(glyph.x_advance);
    }
}

#[derive(Clone, Copy)]
struct Placement {
    view: Affine,
    visible: Rect,
}

impl Placement {
    fn transformed(self, change: Affine) -> Option<Self> {
        let visible = change.inverse().transform_rect_bbox(self.visible);
        visible.is_finite().then_some(Self { view: self.view * change, visible })
    }

    fn clipped(self, clip: Rect) -> Option<Self> {
        (clip.is_finite() && self.visible.overlaps(clip)).then_some(Self { visible: self.visible.intersect(clip), ..self })
    }
}

struct Painter<'a> {
    doc: &'a Document,
    options: &'a RenderOptions,
    text_drawn: &'a Cell<bool>,
    stripe_shift: f64,
}

struct Branch<'a> {
    instructions: std::slice::Iter<'a, Draw>,
    place: Placement,
    clip_depth: usize,
    ends_clip: bool,
}

impl Painter<'_> {
    fn draw(&self, context: &mut RenderContext, items: &[Draw], root: Placement) {
        let mut stack = vec![Branch { instructions: items.iter(), place: root, clip_depth: 0, ends_clip: false }];
        while let Some(group) = stack.last_mut() {
            let place = group.place;
            let depth = group.clip_depth;
            let Some(command) = group.instructions.next() else {
                if group.ends_clip {
                    context.pop_layer();
                }
                stack.pop();
                continue;
            };
            let child = match command {
                Draw::Figure { draws, .. } => Some((draws.as_slice(), place, false)),
                Draw::Clip { rect, items } => {
                    let clip = kurbo_rect(rect);
                    // The display list can be passed directly to render_items.
                    // Bound active canvas layers even for deeply nested input.
                    if let Some(place) = place.clipped(clip)
                        && depth < 128
                        && !items.is_empty()
                    {
                        context.set_transform(place.view);
                        context.set_fill_rule(peniko::Fill::NonZero);
                        context.push_clip_layer(&clip.to_path(0.1));
                        Some((items.as_slice(), place, true))
                    } else {
                        None
                    }
                }
                Draw::Rotated { cx, cy, spin, items } => {
                    let matrix = Affine::new(spin.matrix(*cx, *cy).map(f64::from));
                    place.transformed(matrix).map(|at| (items.as_slice(), at, false))
                }
                Draw::Turned { x, y, turn, items } => {
                    let matrix = Affine::new(Draw::turn_matrix(*turn, *x, *y).map(f64::from));
                    place.transformed(matrix).map(|at| (items.as_slice(), at, false))
                }
                _ => {
                    self.paint(context, place, command);
                    None
                }
            };
            if let Some((instructions, place, clip)) = child {
                stack.push(Branch { instructions: instructions.iter(), place, clip_depth: depth + usize::from(clip), ends_clip: clip });
            }
        }
    }

    fn paint(&self, context: &mut RenderContext, at: Placement, command: &Draw) {
        let opts = self.options;
        match command {
            Draw::Fill { rect, color: rgb, alpha, text_bg } => {
                let frame = kurbo_rect(rect);
                if at.clipped(frame).is_some() {
                    let rgb = if *text_bg { opts.ink_bg(*rgb) } else { opts.ink(*rgb) };
                    context.set_transform(at.view);
                    context.set_paint(color(rgb, *alpha));
                    context.fill_rect(&frame);
                }
            }
            Draw::TextShade { rect, shading, alpha } => paint_shading(context, at, opts, kurbo_rect(rect), *shading, *alpha),
            Draw::Line { x0, x1, y0, y1, width, color: rgb, stroke, alpha, text_bg } => {
                let ends = (f64::from(*x0), f64::from(*y0), f64::from(*x1), f64::from(*y1));
                let width = f64::from(*width);
                context.set_paint(color(opts.ink_text(*rgb, *text_bg), *alpha));
                paint_rule(context, at.view, ends, width, *stroke);
            }
            Draw::Glyphs { .. } => self.glyphs(context, at, command),
            Draw::Mark { .. } | Draw::MarkText { .. } => self.marks(context, at, command),
            Draw::Image { .. } => self.image(context, at, command),
            Draw::Path { segs, fill, stroke, stroke_width, dash, cap } => {
                let outline = layout::display::seg_path(segs);
                let value = f64::from(units::connector_width(*stroke_width));
                if outline.elements().is_empty() || !path_extent_ok(at.view, &outline) {
                    return;
                }
                context.set_transform(at.view);
                if let Some(fill) = fill {
                    brush(context, fill, |rgb| opts.ink(rgb));
                    context.fill_path(&outline);
                }
                if let Some(ink) = stroke {
                    outline_stroke(context, opts, &outline, *ink, value, *cap, dash);
                }
            }
            Draw::Art { path, fx, color: rgb, alpha, text_bg } => {
                if let Some(bounds) = layout::wordart::path_box(path)
                    && bounds.inflate(200., 200.).overlaps(at.visible)
                {
                    context.set_transform(at.view);
                    for layer in layout::wordart::art_layers(path, fx, *rgb, *alpha) {
                        if !path_extent_ok(at.view, &layer.path) {
                            continue;
                        }
                        brush(context, &layer.paint, |rgb| if layer.letters { opts.ink_text(rgb, *text_bg) } else { opts.ink(rgb) });
                        if let Some(width) = layer.stroke {
                            context.set_stroke(kurbo::Stroke::new(f64::from(width.clamp(0.1, 400.))).with_join(kurbo::Join::Round));
                            context.stroke_path(&layer.path);
                        } else {
                            context.fill_path(&layer.path);
                        }
                    }
                }
            }
            Draw::Ink { pts, color: rgb, width, alpha } => {
                let width = if width.is_finite() { bounded_width(*width) } else { 1. };
                if let Some(path) = pen_trace(pts)
                    && path.bounding_box().inflate(width, width).overlaps(at.visible)
                    && path_extent_ok(at.view, &path)
                {
                    context.set_transform(at.view);
                    context.set_paint(color(opts.ink(*rgb), *alpha));
                    context.set_stroke(kurbo::Stroke::new(width).with_caps(kurbo::Cap::Round).with_join(kurbo::Join::Round));
                    context.stroke_path(&path);
                }
            }
            Draw::Shape { .. } => self.shape(context, at, command),
            _ => {}
        }
    }

    fn image(&self, context: &mut RenderContext, at: Placement, command: &Draw) {
        let Draw::Image { rect, media, crop, fx, alpha, .. } = command else { return };
        let frame = kurbo_rect(rect);
        if at.clipped(frame).is_none() {
            return;
        }
        let opacity = opacity(*alpha);
        if opacity == 0. {
            return;
        }
        let vectors = vectors();
        if let Some(metafile) = vector_for(vectors, self.doc, media) {
            let list = placed_for(vectors, self.doc, media, &metafile, &frame, crop);
            draw_vector(context, &metafile, &frame, &list, opacity, at.view);
            return;
        }
        context.set_transform(at.view);
        let desired = media::picture_need(&frame, *crop, at.view);
        match pixmap_for(self.doc, media, *fx, desired) {
            Err(error) => {
                context.set_paint(color(self.options.ink(Rgb(208, 208, 208)), 1.));
                context.fill_rect(&frame);
                if let geom::picture::Refusal::TooLarge { width, height } = error {
                    draw_warning(context, self.options, at.view, frame, &refusal_label(width, height));
                }
            }
            Ok(bitmap) => {
                let (image_w, image_h) = bitmap.extent();
                let [x, y, w, h] = layout::crop_window(*crop);
                let scale = Affine::scale_non_uniform(frame.width() / (image_w * w), frame.height() / (image_h * h));
                let map = Affine::translate(frame.origin().to_vec2()) * scale * Affine::translate((-x * image_w, -y * image_h));
                if opacity < 1. {
                    context.push_opacity_layer(opacity);
                }
                context.set_paint(sampled(Arc::clone(&bitmap.pixmap), ImageSampler::default().with_quality(ImageQuality::Medium)));
                context.set_paint_transform(map);
                context.fill_rect(&frame);
                context.reset_paint_transform();
                if opacity < 1. {
                    context.pop_layer();
                }
            }
        }
    }

    fn marks(&self, context: &mut RenderContext, at: Placement, command: &Draw) {
        let regular = font_store::word::resolve(LABEL_FONT, false, false).face;
        let fonts = FontDb::global();
        match command {
            Draw::Mark { x, baseline, size, ch, color: ink, font } => {
                let own = font.as_ref().filter(|resolved| resolved.face.glyph_for(*ch) != 0);
                let preferred = own.map_or(&regular, |font| &font.face);
                let (face, glyph) = choose_face(preferred, *ch);
                let scale = f64::from(*size) / face.upem.max(1.);
                let italic = shear(own.is_some_and(|font| font.simulated_italic()));
                let bounds = at.view * Affine::translate((f64::from(*x), f64::from(*baseline))) * italic * Affine::scale(scale);
                let bold = own.filter(|font| font.simulated_bold()).map(|_| face.upem * 0.03);
                context.set_paint(color(self.options.ink(ink.unwrap_or(self.options.appearance.mark_color)), 0.9));
                if glyph != 0 {
                    paint_outline(context, &fonts.outline(&face, glyph), bounds, bold);
                }
            }
            Draw::MarkText { x, baseline, size, text } => {
                let mut pen = f64::from(*x);
                context.set_paint(color(self.options.ink(self.options.appearance.mark_color), 0.9));
                for character in text.chars() {
                    let (face, glyph) = choose_face(&regular, character);
                    let scale = f64::from(*size) / face.upem.max(1.);
                    let matrix = at.view * Affine::translate((pen, f64::from(*baseline))) * Affine::scale(scale);
                    paint_outline(context, &fonts.outline(&face, glyph), matrix, None);
                    pen += face.advance(glyph) * scale;
                }
            }
            _ => {}
        }
    }

    fn glyphs(&self, context: &mut RenderContext, at: Placement, command: &Draw) {
        let Draw::Glyphs { face, size, glyphs, color: rgb, alpha, synth_bold, synth_italic, x_scale, text_bg, .. } = command else { return };
        if !size.is_finite() || *size <= 0. || *alpha <= 0. {
            return;
        }
        let options = self.options;
        let native = f64::from(*size) / face.upem.max(1.);
        let resolution = at.view.determinant().abs().sqrt();
        let pixels = resolution * f64::from(*size);
        let stretch = if x_scale.is_finite() && *x_scale > 0. { f64::from(*x_scale) } else { 1. };
        let transform = Affine::scale_non_uniform(stretch, 1.) * shear(*synth_italic);
        let screen_shift = Affine::translate((self.stripe_shift, 0.));
        let tint = color(options.ink_text(*rgb, *text_bg), *alpha);
        let solid_tint = color(options.ink(*rgb), 1.);
        let ordinary_tint = color(options.ink(*rgb), *alpha);
        let color_font = face.has_color_glyphs();
        let raster = options.raster_for(is_upright(at.view), color_font, *alpha, pixels);
        let fonts = FontDb::global();
        let nearby = Rect::new(at.visible.x0 - 100., at.visible.y0, at.visible.x1, at.visible.y1 + 200.);
        let mut previous_bold = None;

        context.set_paint(tint);
        for &(index, x, y) in glyphs {
            let mark = Point::new(x.into(), y.into());
            if !nearby.contains(mark) {
                continue;
            }
            let placement = at.view * Affine::translate(mark.to_vec2()) * transform * Affine::scale(native);
            if color_font && let Some(special) = color_glyph::drawable(face, index, pixels, true) {
                if placement.is_finite() {
                    color_glyph::draw(context, &special, placement, face.upem, solid_tint, *alpha);
                    context.set_paint(ordinary_tint);
                    previous_bold = None;
                }
                continue;
            }

            let origin = at.view * mark;
            let hinted_outline = if raster.hint { fonts.hinted_outline(face, index, pixels as f32) } else { None };
            let hinted = hinted_outline.is_some();
            let (outline, frame) = if let Some(path) = hinted_outline {
                (path, Affine::translate((origin.x, origin.y.round())) * transform)
            } else {
                let lift = if raster.snap_baseline { origin.y.round() - origin.y } else { 0. };
                (fonts.outline(face, index), Affine::translate((0., lift)) * placement)
            };
            if outline.elements().is_empty() {
                continue;
            }
            let outline_unit = widen_unit(hinted, native * resolution, stretch);
            let widened = (raster.widen > 0. && outline_unit > 0.).then(|| widened(&outline, raster.widen / outline_unit));
            let edge = widened.as_ref().unwrap_or(&outline);
            let matrix = screen_shift * frame;
            if !path_extent_ok(matrix, edge) {
                continue;
            }
            self.text_drawn.set(true);
            context.set_transform(matrix);
            context.fill_path(edge);
            if *synth_bold {
                let width = face.upem * 0.03 * if hinted { native * resolution } else { 1. };
                if previous_bold != Some(width) {
                    context.set_stroke(kurbo::Stroke::new(width).with_join(kurbo::Join::Miter));
                    previous_bold = Some(width);
                }
                context.stroke_path(edge);
            }
        }
    }

    fn shape(&self, context: &mut RenderContext, at: Placement, command: &Draw) {
        let Draw::Shape { rect, kind, fill, stroke, stroke_width, effects, corner, dash, cap } = command else { return };
        let artwork = Silhouette { bounds: kurbo_rect(rect), kind: *kind, corner: *corner };
        if !artwork.bounds.is_finite() {
            return;
        }
        let border = bounded_width(*stroke_width);
        let closed = fill.is_some() && *kind != ShapeKind::Line;
        let effects = effects.sanitized();
        let outline = artwork.path();
        let opts = self.options;
        if !path_extent_ok(at.view, &outline) {
            return;
        }
        context.set_transform(at.view);
        if (closed || stroke.is_some()) && !effects.is_empty() {
            paint_effects(context, opts, artwork, (closed, stroke.map(|_| border)), &effects);
        }
        if let Some(fill) = fill {
            if closed && let Some(radius) = effects.soft_edge {
                for (grow, paint) in fill.soft_bands(softness(*rect, radius)) {
                    if let Some(edge) = artwork.expanded(f64::from(grow), Vec2::ZERO) {
                        brush(context, &paint, |rgb| opts.ink(rgb));
                        context.fill_path(&edge.path());
                    }
                }
                return;
            }
            brush(context, fill, |rgb| opts.ink(rgb));
            context.fill_path(&outline);
        }
        if let Some(ink) = stroke {
            outline_stroke(context, opts, &outline, *ink, border, *cap, dash);
        }
    }
}

fn pen_trace(points: &[(f32, f32)]) -> Option<BezPath> {
    let mut filtered = points.iter().filter(|&&(x, y)| x.abs() < 1.0e6 && y.abs() < 1.0e6).map(|&(x, y)| Point::new(f64::from(x), f64::from(y)));
    let first = filtered.next()?;
    let mut line = BezPath::new();
    line.move_to(first);
    line.line_to(filtered.next().unwrap_or(first));
    for p in filtered {
        line.line_to(p);
    }
    Some(line)
}

fn choose_face(base: &FaceRef, character: char) -> (FaceRef, u32) {
    let direct = base.glyph_for(character);
    if direct == 0
        && let Some(other) = FontDb::global().fallback_for(character, base.id())
    {
        let other = FaceRef::of(&other);
        let glyph = other.glyph_for(character);
        return (other, glyph);
    }
    (base.clone(), direct)
}

fn shear(italic: bool) -> Affine {
    Affine::new([1., 0., if italic { -0.21 } else { 0. }, 1., 0., 0.])
}

fn paint_outline(context: &mut RenderContext, outline: &BezPath, view: Affine, stroke: Option<f64>) {
    if !path_extent_ok(view, outline) {
        return;
    }
    context.set_transform(view);
    context.fill_path(outline);
    if let Some(width) = stroke {
        context.set_stroke(kurbo::Stroke::new(width).with_join(kurbo::Join::Miter));
        context.stroke_path(outline);
    }
}

fn sampled(pixmap: Arc<Pixmap>, sampler: ImageSampler) -> vello_cpu::Image {
    vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pixmap), sampler }
}

fn paint_shading(context: &mut RenderContext, at: Placement, options: &RenderOptions, frame: Rect, shade: Shading, alpha: f32) {
    if !alpha.is_finite() || alpha <= 0. || at.clipped(frame).is_none() {
        return;
    }
    let a = (alpha.min(1.) * 255.).round() as u8;
    let n = Shading::TILE_SIZE;
    let texels: [[u8; 4]; Shading::TILE_SIZE * Shading::TILE_SIZE] = std::array::from_fn(|i| match shade.color_at(i % n, i / n) {
        Some(ink) => {
            let Rgb(r, g, b) = options.ink_bg(ink);
            [r, g, b, a]
        }
        None => [0; 4],
    });
    let Some(tile) = premul_pixmap(n as u32, n as u32, texels.as_flattened()) else { return };
    let sampler = ImageSampler::default().with_extend(peniko::Extend::Repeat).with_quality(ImageQuality::Low);
    context.set_transform(at.view);
    context.set_paint(sampled(Arc::new(tile), sampler));
    context.set_paint_transform(Affine::scale(f64::from(Shading::SAMPLE_SIZE)));
    context.fill_rect(&frame);
    context.reset_paint_transform();
}

fn kurbo_rect(rect: &DocRect) -> Rect {
    Rect::new(rect.x.into(), rect.y.into(), rect.right().into(), rect.bottom().into())
}

fn bounded_width(width: f32) -> f64 {
    f64::from(units::stroke_width(width))
}

const MAX_PATH_PIXELS: f64 = 1_048_576.;

fn path_extent_ok(view: Affine, path: &BezPath) -> bool {
    if !path.is_finite() || !view.is_finite() {
        return false;
    }
    let box_on_screen = view.transform_rect_bbox(path.bounding_box());
    [box_on_screen.x0, box_on_screen.y0, box_on_screen.x1, box_on_screen.y1].into_iter().all(|v| v.abs() <= MAX_PATH_PIXELS)
}

fn outline_stroke(context: &mut RenderContext, options: &RenderOptions, path: &BezPath, rgb: Rgb, width: f64, cap: LineCap, pattern: &[f32]) {
    let cap = match cap {
        LineCap::Round => kurbo::Cap::Round,
        LineCap::Flat => kurbo::Cap::Butt,
        LineCap::Square => kurbo::Cap::Square,
    };
    let mut stroke = kurbo::Stroke::new(width).with_caps(cap);
    if !pattern.is_empty() {
        stroke = stroke.with_dashes(0., safe_dashes(pattern.iter().copied().map(f64::from), path_len_bound(path)));
    }
    context.set_paint(color(options.ink(rgb), 1.));
    context.set_stroke(stroke);
    context.stroke_path(path);
}

const MAX_DASHES: usize = 100_000;

fn safe_dashes(dashes: impl IntoIterator<Item = f64>, upper_length: f64) -> Vec<f64> {
    let mut pattern = Vec::new();
    let mut cycle = 0.;
    if !upper_length.is_finite() {
        return pattern;
    }
    for length in dashes.into_iter().take(MAX_DASHES + 1) {
        if !length.is_finite() || length < 0. {
            return Vec::new();
        }
        cycle += length;
        pattern.push(length);
    }
    if cycle > 0. && cycle.is_finite() && (upper_length / cycle + 2.) * pattern.len() as f64 <= MAX_DASHES as f64 { pattern } else { Vec::new() }
}

fn path_len_bound(path: &BezPath) -> f64 {
    let controls = |element| match element {
        PathEl::MoveTo(_) | PathEl::ClosePath => [None; 3],
        PathEl::LineTo(to) => [Some(to), None, None],
        PathEl::QuadTo(c, to) => [Some(c), Some(to), None],
        PathEl::CurveTo(c, d, to) => [Some(c), Some(d), Some(to)],
    };
    let (mut cursor, mut start, mut length) = (Point::ZERO, Point::ZERO, 0.);
    for &element in path.elements() {
        match element {
            PathEl::MoveTo(to) => {
                start = to;
                cursor = to;
            }
            PathEl::ClosePath => {
                length += cursor.distance(start);
                cursor = start;
            }
            segment => {
                for to in controls(segment).into_iter().flatten() {
                    length += cursor.distance(to);
                    cursor = to;
                }
            }
        }
    }
    length
}

fn wave_path(x0: f64, y0: f64, x1: f64, y1: f64, amplitude: f64) -> BezPath {
    let mut output = BezPath::new();
    let segment = Vec2::new(x1 - x0, y1 - y0);
    let length = segment.hypot();
    if length < 0.001 || !length.is_finite() || amplitude <= 0. || !amplitude.is_finite() {
        return output;
    }
    let unit = segment / length;
    let start = Point::new(x0, y0);
    let interval = 2. * amplitude;
    output.move_to(start);
    if start + unit * interval == start {
        return output;
    }
    let mut offset = Vec2::new(unit.y, -unit.x) * amplitude;
    let count = ((length.min(20_000.) / interval).ceil() as usize).min(20_000);
    for i in 0..count {
        let from = i as f64 * interval;
        let to = ((i + 1) as f64 * interval).min(length);
        if from >= to {
            break;
        }
        output.quad_to(start + unit * ((from + to) * 0.5) + offset, start + unit * to);
        offset = -offset;
    }
    output
}

fn paint_rule(context: &mut RenderContext, view: Affine, ends: (f64, f64, f64, f64), width: f64, kind: Stroke) {
    let (x, y, u, v) = ends;
    let line = Line::new((x, y), (u, v));
    if !line.p0.is_finite() || !line.p1.is_finite() || !width.is_finite() || width < 0. {
        return;
    }
    let path = line.to_path(0.1);
    if !path_extent_ok(view, &path) {
        return;
    }
    context.set_transform(view);
    let offset = line.p1 - line.p0;
    let length = offset.hypot();
    match kind {
        Stroke::Wave => {
            let path = wave_path(x, y, u, v, (width * 1.2).max(0.8));
            context.set_stroke(kurbo::Stroke::new(width * 0.8));
            context.stroke_path(&path);
        }
        Stroke::Double | Stroke::Triple => {
            let d = Vec2::new(-offset.y, offset.x) * (width / length.max(0.001));
            let rails: &[f64] = if kind == Stroke::Double { &[-0.9, 0.9] } else { &[-1.8, 0., 1.8] };
            context.set_stroke(kurbo::Stroke::new(width * 0.6).with_caps(kurbo::Cap::Butt));
            for &rail in rails {
                let slide = d * rail;
                context.stroke_path(&Line::new(line.p0 + slide, line.p1 + slide).to_path(0.1));
            }
        }
        _ => {
            let mut stroke = kurbo::Stroke::new(width).with_caps(kurbo::Cap::Butt);
            if let Some(dash) = kind.dash_lengths(width as f32, length as f32) {
                stroke = stroke.with_dashes(0., safe_dashes(dash.into_iter().map(f64::from), length));
            }
            let mut shift = Vec2::ZERO;
            if let Some((px, (sx, sy))) = snap_rule(view, ends, width) {
                stroke.width = px / rule_scale(view, y == v);
                shift = Vec2::new(sx, sy);
            }
            context.set_stroke(stroke);
            context.stroke_path(&Line::new(line.p0 + shift, line.p1 + shift).to_path(0.1));
        }
    }
}

fn is_upright(view: Affine) -> bool {
    let [forward, skew_y, skew_x, down, ..] = view.as_coeffs();
    view.is_finite() && skew_x == 0. && skew_y == 0. && forward > 0. && (forward - down).abs() <= 0.002 * forward
}

fn rule_scale(view: Affine, horizontal: bool) -> f64 {
    view.as_coeffs()[if horizontal { 3 } else { 0 }]
}

fn snap_rule(transform: Affine, (x, y, u, v): (f64, f64, f64, f64), width: f64) -> Option<(f64, (f64, f64))> {
    if !is_upright(transform) {
        return None;
    }
    let [across, _, _, down, left, top] = transform.as_coeffs();
    let horizontal = y == v && x != u;
    let (position, scale, start) = if horizontal {
        (y, down, top)
    } else if x == u && y != v {
        (x, across, left)
    } else {
        return None;
    };
    let snapped_width = (width * scale).round().max(1.);
    let center = position * scale + start;
    let nearest = (center - snapped_width * 0.5).round() + snapped_width * 0.5;
    let offset = (nearest - center) / scale;
    Some((snapped_width, if horizontal { (0., offset) } else { (offset, 0.) }))
}

pub fn stem_darkening(ppem: f64) -> f64 {
    if ppem > 0. && ppem <= 72. { (ppem * 0.0121).min(0.3) } else { 0. }
}

fn widen_unit(hinted: bool, font_px: f64, stretch: f64) -> f64 {
    stretch * if hinted { 1. } else { font_px }
}

fn widened(path: &BezPath, distance: f64) -> BezPath {
    if distance <= 0. || !distance.is_finite() || !path.is_finite() {
        return path.clone();
    }
    fn count(element: PathEl) -> usize {
        match element {
            PathEl::ClosePath => 0,
            PathEl::QuadTo(..) => 2,
            PathEl::CurveTo(..) => 3,
            _ => 1,
        }
    }
    let mut coordinates = Vec::new();
    let mut boundaries = vec![0];
    for &item in path.elements() {
        match item {
            PathEl::MoveTo(point) => {
                if !coordinates.is_empty() {
                    boundaries.push(coordinates.len());
                }
                coordinates.push(point);
            }
            PathEl::LineTo(point) => coordinates.push(point),
            PathEl::QuadTo(a, end) => coordinates.extend([a, end]),
            PathEl::CurveTo(a, b, end) => coordinates.extend([a, b, end]),
            PathEl::ClosePath => {}
        }
    }
    boundaries.push(coordinates.len());
    let pieces = boundaries.windows(2);
    let area = pieces
        .clone()
        .map(|window| {
            let vertices = &coordinates[window[0]..window[1]];
            vertices.iter().zip(vertices.iter().cycle().skip(1)).map(|(p, q)| p.to_vec2().cross(q.to_vec2())).sum::<f64>()
        })
        .sum::<f64>();
    if area == 0. || !area.is_finite() {
        return path.clone();
    }
    let sign = area.signum();
    let normal_side = |vector: Vec2| {
        if vector.y.abs() <= (vector.x.abs() + vector.y.abs()) * 0.000001 {
            0.
        } else if vector.y.is_sign_positive() {
            sign
        } else {
            -sign
        }
    };
    let points = pieces.flat_map(|bounds| {
        let ring = &coordinates[bounds[0]..bounds[1]];
        ring.iter().enumerate().map(move |(i, &p)| {
            let n = ring.len();
            let near =
                |walk_back| (1..n.min(8)).map(|step| ring[(if walk_back { i + n - step } else { i + step }) % n]).find(|&different| different != p);
            let (Some(prev), Some(next)) = (near(true), near(false)) else { return p };
            let direction = (normal_side(p - prev) + normal_side(next - p)).clamp(-1., 1.);
            Point::new(p.x + direction * distance, p.y)
        })
    });
    let mut finished = BezPath::with_capacity(path.elements().len());
    let mut points = points;
    for &old in path.elements() {
        let mut coordinates = [Point::ZERO; 3];
        for point in &mut coordinates[..count(old)] {
            if let Some(next) = points.next() {
                *point = next;
            }
        }
        let [a, b, c] = coordinates;
        finished.push(match old {
            PathEl::MoveTo(_) => PathEl::MoveTo(a),
            PathEl::LineTo(_) => PathEl::LineTo(a),
            PathEl::QuadTo(..) => PathEl::QuadTo(a, b),
            PathEl::CurveTo(..) => PathEl::CurveTo(a, b, c),
            PathEl::ClosePath => PathEl::ClosePath,
        });
    }
    finished
}

type Label = Vec<(Vec<(FaceRef, u32, f64)>, f64)>;
type Labels = Mutex<VecDeque<((u32, u32), Arc<Label>)>>;

fn refusal_label(width: u32, height: u32) -> Arc<Label> {
    static LABELS: OnceLock<Labels> = OnceLock::new();
    let cache = LABELS.get_or_init(Labels::default);
    {
        let cached = lock(cache);
        if let Some((_, label)) = cached.iter().find(|(size, _)| *size == (width, height)) {
            return Arc::clone(label);
        }
    }
    let dimensions = format!("{width} × {height} pixels");
    let ui = font_store::word::resolve(LABEL_FONT, false, false).face;
    let label: Arc<Label> = Arc::new(
        ["Image exceeds display limits", &dimensions, "Resize it to show it"]
            .into_iter()
            .map(|line| {
                let mut x = 0.;
                let letters = line
                    .chars()
                    .map(|character| {
                        let (face, glyph) = choose_face(&ui, character);
                        let position = x;
                        x += face.advance(glyph) / face.upem.max(1.);
                        (face, glyph, position)
                    })
                    .collect();
                (letters, x)
            })
            .collect(),
    );
    let mut cached = lock(cache);
    if let Some((_, previous)) = cached.iter().find(|(size, _)| *size == (width, height)) {
        return Arc::clone(previous);
    }
    if cached.len() >= 64 {
        cached.pop_front();
    }
    cached.push_back(((width, height), Arc::clone(&label)));
    label
}

fn draw_warning(context: &mut RenderContext, opts: &RenderOptions, matrix: Affine, frame: Rect, label: &Label) {
    let width = label.iter().map(|(_, width)| *width).fold(0., f64::max);
    let rows = label.len() as f64;
    let size = 10.0_f64.min((frame.width() - 8.) / width.max(1.0e-9)).min((frame.height() - 8.) / (rows * 1.2).max(1.0e-9));
    if size < 3. || !size.is_finite() {
        return;
    }
    let center = frame.center();
    let top = center.y - size * rows * 0.6;
    context.set_paint(color(opts.ink(Rgb(80, 80, 80)), 1.));
    for (index, (letters, width)) in label.iter().enumerate() {
        let y = top + (index as f64 + 0.8) * 1.2 * size;
        let left = center.x - width * size * 0.5;
        for (face, glyph, position) in letters {
            let transform = matrix * Affine::translate((left + position * size, y)) * Affine::scale(size / face.upem.max(1.));
            paint_outline(context, &FontDb::global().outline(face, *glyph), transform, None);
        }
    }
    context.set_transform(matrix);
}

#[derive(Clone, Copy)]
struct Silhouette {
    bounds: Rect,
    kind: ShapeKind,
    corner: Option<u32>,
}

impl Silhouette {
    fn path(self) -> BezPath {
        shape_path(self.kind, self.bounds, self.corner)
    }

    fn expanded(self, spread: f64, offset: Vec2) -> Option<Self> {
        let frame = self.bounds.inflate(spread, spread) + offset;
        (frame.width() > 0. && frame.height() > 0.).then_some(Self { bounds: frame, ..self })
    }
}

fn softness(frame: DocRect, radius: f32) -> f32 {
    radius.min(frame.w.min(frame.h) * 0.5).max(0.)
}

fn paint_effects(
    context: &mut RenderContext,
    options: &RenderOptions,
    outline: Silhouette,
    (fill, stroke): (bool, Option<f64>),
    effects: &ShapeEffects,
) {
    let band = |context: &mut RenderContext, spread: f64, translation: Vec2| {
        if fill {
            if let Some(shape) = outline.expanded(spread + stroke.unwrap_or(0.) * 0.5, translation) {
                context.fill_path(&shape.path());
            }
        } else if let Some(width) = stroke
            && width + 2. * spread > 0.05
        {
            let position = Silhouette { bounds: outline.bounds + translation, ..outline };
            context.set_stroke(kurbo::Stroke::new(width + 2. * spread));
            context.stroke_path(&position.path());
        }
    };
    if let Some(shadow) = effects.shadow {
        let (x, y) = shadow.offset();
        for (grow, alpha) in effects::bands(-shadow.blur * 0.5, shadow.blur * 0.5, shadow.opacity()) {
            context.set_paint(color(options.ink(shadow.color), alpha));
            band(context, f64::from(grow), Vec2::new(x.into(), y.into()));
        }
    }
    if let Some(glow) = effects.glow {
        for (grow, alpha) in effects::bands(0., glow.falloff.radius, glow.opacity()) {
            context.set_paint(color(options.ink(glow.color), alpha));
            band(context, f64::from(grow), Vec2::ZERO);
        }
    }
}

fn polygon(points: impl IntoIterator<Item = Point>) -> BezPath {
    let mut trace = points.into_iter();
    let mut output = BezPath::new();
    if let Some(start) = trace.next() {
        output.move_to(start);
        for point in trace {
            output.line_to(point);
        }
        output.close_path();
    }
    output
}

pub fn shape_path(kind: ShapeKind, frame: Rect, corner: Option<u32>) -> BezPath {
    use ShapeKind::*;
    let to_point = |(x, y): (f64, f64)| Point::new(frame.x0 + x * frame.width(), frame.y0 + y * frame.height());
    let poly = |coords: &[(f64, f64)]| polygon(coords.iter().copied().map(to_point));
    let width = frame.width() as f32;
    let height = frame.height() as f32;
    match kind {
        Rectangle | TextBox | Freeform => frame.to_path(0.1),
        RoundedRectangle => kurbo::RoundedRect::from_rect(frame, f64::from(connector::corner_radius(corner, width, height))).to_path(0.1),
        Ellipse | FlowchartOr => {
            let mut outline = kurbo::Ellipse::from_rect(frame).to_path(0.1);
            if kind == FlowchartOr {
                for (from, to) in [((0., 0.5), (1., 0.5)), ((0.5, 0.), (0.5, 1.))] {
                    outline.move_to(to_point(from));
                    outline.line_to(to_point(to));
                }
            }
            outline
        }
        Triangle => poly(&[(0.5, 0.), (1., 1.), (0., 1.)]),
        RightTriangle => poly(&[(0., 0.), (1., 1.), (0., 1.)]),
        Diamond => poly(&[(0.5, 0.), (1., 0.5), (0.5, 1.), (0., 0.5)]),
        Line | StraightConnector | ElbowConnector | CurvedConnector => kurbo::Line::new(frame.origin(), Point::new(frame.x1, frame.y1)).to_path(0.1),
        Arrow | ArrowLeft | ArrowUp | ArrowDown => {
            polygon(document::wrap::arrow_outline(kind, width, height).iter().map(|&(x, y)| to_point((x.into(), y.into()))))
        }
        Star => polygon((0..10).map(|i| {
            let degrees = -90. + 36. * f64::from(i);
            let (sin, cos) = degrees.to_radians().sin_cos();
            let radius = if i % 2 == 0 { 0.5 } else { 0.2 };
            to_point((0.5 + radius * cos, 0.5 + radius * sin))
        })),
        Heart => {
            let mut line = BezPath::with_capacity(6);
            line.move_to(to_point((0.5, 0.3)));
            for (a, b, c) in [
                ((0.5, 0.), (0., 0.), (0., 0.3)),
                ((0., 0.6), (0.4, 0.75), (0.5, 1.)),
                ((0.6, 0.75), (1., 0.6), (1., 0.3)),
                ((1., 0.), (0.5, 0.), (0.5, 0.3)),
            ] {
                line.curve_to(to_point(a), to_point(b), to_point(c));
            }
            line.close_path();
            line
        }
        Frame => {
            let thickness = f64::from(connector::frame_width(corner, width, height));
            let mut outline = frame.to_path(0.1);
            let hole = frame.inflate(-thickness, -thickness);
            if hole.width() > 0. && hole.height() > 0. {
                let inner =
                    polygon([Point::new(hole.x0, hole.y0), Point::new(hole.x0, hole.y1), Point::new(hole.x1, hole.y1), Point::new(hole.x1, hole.y0)]);
                outline.extend(inner.elements().iter().copied());
            }
            outline
        }
    }
}

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod fill_alpha_tests;
#[cfg(test)]
mod tests;
