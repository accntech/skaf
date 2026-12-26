//! Render font-provided artwork. [`FontFace::color_glyph`] supplies COLR layers or an sbix or CBDT
//! strike. Cache decoded bitmaps by size and glyph before painting with Vello. A dark page preserves
//! the font palette. Only foreground entries use the surrounding text paint.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};

use skaf_docs_fonts::FontFace;
use skaf_docs_fonts::color::{ColorOp, ColorPaint, CompositeMode, Extend, GlyphColor, Scope, Stop};
use vello_cpu::kurbo::{self, Affine, Point, Rect, Shape};
use vello_cpu::peniko;
use vello_cpu::{Pixmap, RenderContext};

/// Glyph payloads use font coordinates. The strike rectangle is relative to the pen.
pub(crate) enum Drawable {
    Layers(Box<[ColorOp]>),
    Bitmap { pixmap: Arc<Pixmap>, rect: Rect },
}

impl Drawable {
    fn cache_charge(&self) -> usize {
        let payload = match self {
            Self::Bitmap { pixmap, .. } => (pixmap.width() as usize).saturating_mul(pixmap.height() as usize).saturating_mul(4),
            Self::Layers(commands) => skaf_docs_fonts::color::ops_bytes(commands),
        };
        payload.saturating_add(CACHE_OVERHEAD)
    }
}

// Negative results consume space too, even without a paint list.
const CACHE_OVERHEAD: usize = 64;
const CACHE_ENTRIES: usize = 4096;
const CACHE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    face: u32,
    glyph: u32,
    strike: u32,
}

struct CachedGlyph {
    payload: Option<Arc<Drawable>>,
    charged: usize,
    // Give recently used glyphs a second chance without modifying the
    // queue on every hit. This also avoids allocating a queue node per hit.
    referenced: bool,
}

#[derive(Default)]
struct Cache {
    glyphs: HashMap<Key, CachedGlyph>,
    queue: VecDeque<Key>,
    bytes: usize,
}

static DRAWABLES: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));

fn ppem_bucket(ppem: f64) -> u32 {
    if !ppem.is_finite() {
        return 64;
    }
    if ppem <= 1.0 {
        return 1;
    }
    if ppem >= 4096.0 {
        return 4096;
    }
    let requested = ppem.ceil() as u32;
    requested.next_power_of_two()
}

pub(crate) fn drawable(face: &FontFace, gid: u32, ppem: f64, cached: bool) -> Option<Arc<Drawable>> {
    let size = ppem_bucket(ppem);
    if !cached {
        return build(face, gid, size).map(Arc::new);
    }
    let key = Key { face: face.id(), glyph: gid, strike: size };
    if let Some(hit) = crate::lock(&DRAWABLES).get(key) {
        return hit;
    }

    let candidate = build(face, gid, size).map(Arc::new);
    let cost = candidate.as_deref().map_or(CACHE_OVERHEAD, Drawable::cache_charge);
    let removed = {
        let mut cache = crate::lock(&DRAWABLES);
        if let Some(hit) = cache.get(key) {
            return hit;
        }
        cache.insert(key, candidate.clone(), cost)
    };
    // Releasing large paint lists must not keep another render from using its cache hit.
    drop(removed);
    candidate
}

impl Cache {
    fn get(&mut self, key: Key) -> Option<Option<Arc<Drawable>>> {
        let entry = self.glyphs.get_mut(&key)?;
        // A failed glyph costs little, but repainting it must not protect
        // it at the expense of decoded textures and vector layers.
        entry.referenced = entry.payload.is_some();
        Some(entry.payload.clone())
    }

    fn evict(&mut self) -> Option<CachedGlyph> {
        while let Some(key) = self.queue.pop_front() {
            let Some(entry) = self.glyphs.get_mut(&key) else { continue };
            if std::mem::take(&mut entry.referenced) {
                self.queue.push_back(key);
            } else if let Some(entry) = self.glyphs.remove(&key) {
                self.bytes -= entry.charged;
                return Some(entry);
            }
        }
        None
    }

    fn insert(&mut self, key: Key, value: Option<Arc<Drawable>>, bytes: usize) -> Vec<Arc<Drawable>> {
        let mut removed = Vec::new();
        if bytes > CACHE_BYTES || self.glyphs.contains_key(&key) {
            return removed;
        }
        while self.glyphs.len() >= CACHE_ENTRIES || bytes > CACHE_BYTES - self.bytes {
            let Some(entry) = self.evict() else { return removed };
            removed.extend(entry.payload);
        }
        self.glyphs.insert(key, CachedGlyph { payload: value, charged: bytes, referenced: false });
        self.queue.push_back(key);
        self.bytes += bytes;
        removed
    }
}

fn build(face: &FontFace, gid: u32, ppem: u32) -> Option<Drawable> {
    face.color_glyph_ref(gid, ppem as f32)?.decode(
        |paints| Some(Drawable::Layers(paints.into_boxed_slice())),
        |strike| {
            let [width, height] = strike.pixels;
            let image =
                strike.data.decode(|data, encoded| if encoded { decode_png(data, width, height) } else { bgra_pixmap(data, width, height) })?;
            Some(Drawable::Bitmap { pixmap: Arc::new(image), rect: strike.rect })
        },
    )
}

fn bitmap_pixels(w: u32, h: u32) -> Option<usize> {
    let limit = skaf_docs_fonts::color::MAX_BITMAP_SIDE;
    if !(1..=limit).contains(&w) || !(1..=limit).contains(&h) {
        return None;
    }
    (w as usize).checked_mul(h as usize)
}

/// Check actual headers against the strike's claimed dimensions before any image decode.
fn decode_png(png: &[u8], width: u32, height: u32) -> Option<Pixmap> {
    let pixels = bitmap_pixels(width, height)?;
    let fits = |w, h| w <= width && h <= height && bitmap_pixels(w, h).is_some();
    let probe = skaf_docs_geom::picture::probe(png).ok()?;
    if probe.format != image::ImageFormat::Png || !fits(probe.width, probe.height) {
        return None;
    }
    let allowance = (pixels as u64) * 8 + 64 * 1024;
    let decoded = probe.decode(allowance).ok()?.into_rgba8();
    let (w, h) = decoded.dimensions();
    if !fits(w, h) {
        return None;
    }
    crate::premul_pixmap(w, h, decoded.as_raw())
}

fn bgra_pixmap(bgra: &[u8], width: u32, height: u32) -> Option<Pixmap> {
    let pixels = bitmap_pixels(width, height)?;
    let bytes = bgra.get(..pixels * 4)?;
    let rgba = bytes.as_chunks::<4>().0.iter().map(|&[b, g, r, a]| vello_cpu::color::PremulRgba8 { r: r.min(a), g: g.min(a), b: b.min(a), a });
    Some(Pixmap::from_parts(rgba.collect(), u16::try_from(width).ok()?, u16::try_from(height).ok()?))
}

fn paint_strike(ctx: &mut RenderContext, pixels: &Arc<Pixmap>, area: &Rect, at: Affine) {
    let dx = area.width() / f64::from(pixels.width());
    let dy = area.height() / f64::from(pixels.height());
    let mapping = Affine::new([dx, 0., 0., dy, area.x0, area.y0]);
    if dx <= 0. || dy <= 0. || !mapping.as_coeffs().iter().all(|v| v.is_finite()) {
        return;
    }
    let image = vello_cpu::ImageSource::Pixmap(Arc::clone(pixels));
    let sampler = peniko::ImageSampler::default().with_quality(peniko::ImageQuality::Medium);
    ctx.set_transform(at);
    ctx.set_paint(vello_cpu::Image { image, sampler });
    ctx.set_paint_transform(mapping);
    ctx.fill_rect(area);
    ctx.reset_paint_transform();
}

pub(crate) fn draw(ctx: &mut RenderContext, drawable: &Drawable, at: Affine, upem: f64, foreground: peniko::Color, alpha: f32) {
    if !usable(at) {
        return;
    }
    let paint = |surface: &mut RenderContext| match drawable {
        Drawable::Layers(commands) => draw_ops(surface, commands, at * Affine::FLIP_Y, upem, foreground),
        Drawable::Bitmap { pixmap, rect } => paint_strike(surface, pixmap, rect, at),
    };
    if !alpha.is_finite() || alpha >= 1. {
        paint(ctx);
    } else if alpha > 0. {
        ctx.push_opacity_layer(alpha);
        paint(ctx);
        ctx.pop_layer();
    }
}

struct Playback {
    root: Affine,
    current: Affine,
    root_inverse: Affine,
    parents: Vec<Affine>,
    layers: usize,
    area: kurbo::BezPath,
    foreground: peniko::Color,
}

fn draw_ops(ctx: &mut RenderContext, ops: &[ColorOp], root: Affine, upem: f64, foreground: peniko::Color) {
    let em = if upem.is_finite() && upem > 0.0 { upem } else { 1000.0 };
    let mut scene = Playback {
        root,
        current: root,
        root_inverse: root.inverse(),
        parents: Vec::new(),
        layers: 0,
        area: Rect::new(-em, -em, em * 2.0, em * 2.0).to_path(0.1),
        foreground,
    };
    for op in ops {
        match op.borrowed() {
            ColorOp::PushTransform(transform) => {
                scene.parents.push(scene.current);
                scene.current *= transform;
            }
            ColorOp::End(Scope::Matrix) => {
                if let Some(parent) = scene.parents.pop() {
                    scene.current = parent;
                }
            }
            ColorOp::PushClip(path) => {
                if usable(scene.current) {
                    ctx.set_transform(scene.current);
                    ctx.push_clip_layer(path);
                } else {
                    ctx.set_transform(root);
                    ctx.push_clip_layer(&kurbo::BezPath::new());
                }
                scene.layers += 1;
            }
            ColorOp::PushLayer(mode) => {
                ctx.push_blend_layer(blend_mode(mode));
                scene.layers += 1;
            }
            ColorOp::End(Scope::Mask) | ColorOp::End(Scope::Group) if scene.layers != 0 => {
                ctx.pop_layer();
                scene.layers -= 1;
            }
            ColorOp::Fill(paint) if usable(scene.current) => scene.fill(ctx, paint),
            _ => {}
        }
    }
    for _ in 0..scene.layers {
        ctx.pop_layer();
    }
}

impl Playback {
    // A COLR fill covers the same area before and after a transform.
    // Keep its footprint in glyph coordinates and move only the brush.
    fn lay_color(&self, ctx: &mut RenderContext, ink: GlyphColor) {
        ctx.set_transform(self.root);
        ctx.set_paint(resolve(ink, self.foreground));
        ctx.fill_path(&self.area);
    }

    fn lay_ramp(
        &self,
        ctx: &mut RenderContext,
        stops: &[Stop],
        extend: Extend,
        brush_axes: Affine,
        make_gradient: impl FnOnce() -> peniko::Gradient,
    ) {
        match stops {
            [] => return,
            [only] => return self.lay_color(ctx, only.1),
            _ => {}
        }

        let previous = *ctx.paint_transform();
        let axes = self.root_inverse * brush_axes * previous;
        if !axes.is_finite() {
            return;
        }
        let mut gradient = make_gradient();
        gradient.extend = match extend {
            Extend::Repeat => peniko::Extend::Repeat,
            Extend::Reflect => peniko::Extend::Reflect,
            _ => peniko::Extend::Pad,
        };
        gradient.stops.extend(stops.iter().map(|stop| {
            let offset = stop.position().clamp(-1e6, 1e6);
            peniko::ColorStop::from((offset, resolve(stop.1, self.foreground)))
        }));
        ctx.set_transform(self.root);
        ctx.set_paint_transform(axes);
        ctx.set_paint(gradient);
        ctx.fill_path(&self.area);
        ctx.set_paint_transform(previous);
    }

    fn fill(&self, ctx: &mut RenderContext, paint: &ColorPaint) {
        match paint {
            ColorPaint::Solid(ink) => self.lay_color(ctx, *ink),
            ColorPaint::Linear { p0, p1, stops, extend } => {
                if bounded_point(*p0) && bounded_point(*p1) {
                    self.lay_ramp(ctx, stops, *extend, self.current, || peniko::Gradient::new_linear(*p0, *p1));
                }
            }
            ColorPaint::Radial { c0, c1, r0, r1, stops, extend } => {
                let valid_centers = bounded_point(*c0) && bounded_point(*c1);
                let valid_radii = *r1 > 0.0 && finite(&[f64::from(*r0), f64::from(*r1)]);
                if valid_centers && valid_radii {
                    self.lay_ramp(ctx, stops, *extend, self.current, || peniko::Gradient::new_two_point_radial(*c0, r0.max(0.0), *c1, *r1));
                } else if let Some(last) = stops.last() {
                    self.lay_color(ctx, last.1);
                }
            }
            ColorPaint::Sweep { c0, start_angle, end_angle, stops, extend } => {
                let mut angles = [*start_angle, *end_angle];
                if !bounded_point(*c0) || !finite(&angles.map(f64::from)) {
                    return;
                }
                if angles[0] == angles[1] {
                    if *extend != Extend::Pad {
                        return;
                    }
                    angles[1] += 0.01;
                }
                let [begin, end] = angles.map(f32::to_radians);
                let center = Point::new(c0.x, -c0.y);
                let mirror = self.current * Affine::FLIP_Y;
                self.lay_ramp(ctx, stops, *extend, mirror, || peniko::Gradient::new_sweep(center, begin, end));
            }
        }
    }
}

fn bounded_point(point: Point) -> bool {
    finite(&[point.x, point.y])
}

fn usable(transform: Affine) -> bool {
    let determinant = transform.determinant();
    determinant.is_finite() && determinant.abs() >= 1e-12 && transform.as_coeffs().into_iter().all(f64::is_finite)
}

fn finite(values: &[f64]) -> bool {
    const LIMIT: f64 = 10_000_000.;
    values.iter().all(|&value| value > -LIMIT && value < LIMIT)
}

fn resolve(color: GlyphColor, foreground: peniko::Color) -> peniko::Color {
    color.map_ink(|[r, g, b, a]| peniko::Color::from_rgba8(r, g, b, a)).resolve(|alpha| foreground.multiply_alpha(alpha))
}

/// COLR artistic blend modes use source-over alpha. The Porter-Duff
/// operations control alpha directly and leave the source color unmixed.
fn blend_mode(mode: CompositeMode) -> peniko::BlendMode {
    use CompositeMode as Colr;
    use peniko::{Compose, Mix};

    let over = |mix| peniko::BlendMode::new(mix, Compose::SrcOver);
    let compose = |op| peniko::BlendMode::new(Mix::Normal, op);
    match mode {
        Colr::SrcOver | Colr::Unknown => over(Mix::Normal),
        Colr::Multiply => over(Mix::Multiply),
        Colr::Screen => over(Mix::Screen),
        Colr::Overlay => over(Mix::Overlay),
        Colr::Darken => over(Mix::Darken),
        Colr::Lighten => over(Mix::Lighten),
        Colr::ColorDodge => over(Mix::ColorDodge),
        Colr::ColorBurn => over(Mix::ColorBurn),
        Colr::HardLight => over(Mix::HardLight),
        Colr::SoftLight => over(Mix::SoftLight),
        Colr::Difference => over(Mix::Difference),
        Colr::Exclusion => over(Mix::Exclusion),
        Colr::HslHue => over(Mix::Hue),
        Colr::HslSaturation => over(Mix::Saturation),
        Colr::HslColor => over(Mix::Color),
        Colr::HslLuminosity => over(Mix::Luminosity),
        Colr::Clear => compose(Compose::Clear),
        Colr::Src => compose(Compose::Copy),
        Colr::Dest => compose(Compose::Dest),
        Colr::DestOver => compose(Compose::DestOver),
        Colr::SrcIn => compose(Compose::SrcIn),
        Colr::DestIn => compose(Compose::DestIn),
        Colr::SrcOut => compose(Compose::SrcOut),
        Colr::DestOut => compose(Compose::DestOut),
        Colr::SrcAtop => compose(Compose::SrcAtop),
        Colr::DestAtop => compose(Compose::DestAtop),
        Colr::Xor => compose(Compose::Xor),
        Colr::Plus => compose(Compose::Plus),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vello_cpu::{PixmapMut, Resources};

    #[test]
    fn stroke_sizes_use_a_bounded_strike_even_for_invalid_scales() {
        for (requested, expected) in
            [(f64::NAN, 64), (f64::NEG_INFINITY, 64), (f64::INFINITY, 64), (-1., 1), (0., 1), (1.001, 2), (256., 256), (256.1, 512), (4097., 4096)]
        {
            assert_eq!(ppem_bucket(requested), expected, "strike for {requested}");
        }
        assert!(finite(&[-9_999_999., 0., 9_999_999.]));
        for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 10_000_000., -10_000_000.] {
            assert!(!finite(&[1., bad, 2.]));
        }
    }
    const WHITE: [u8; 4] = [255; 4];
    const CYAN: GlyphColor = GlyphColor::literal([0, 175, 220, 255]);
    const RUN: [u8; 4] = [170, 45, 80, 255];

    fn image(program: Vec<ColorOp>) -> crate::Rendered {
        let mut raster = RenderContext::new(36, 32);
        raster.set_paint(peniko::Color::WHITE);
        raster.fill_rect(&Rect::new(0.0, 0.0, 36.0, 32.0));
        let transform = Affine::translate((7.0, 24.0)) * Affine::scale(0.02);
        let [r, g, b, a] = RUN;
        draw(&mut raster, &Drawable::Layers(program.into_boxed_slice()), transform, 800.0, peniko::Color::from_rgba8(r, g, b, a), 1.0);
        raster.flush();
        let mut pixels = vec![0; 36 * 32 * 4];
        raster.render(PixmapMut::new(36, 32, &mut pixels).expect("pixmap"), &mut Resources::new());
        crate::Rendered::with_pixels([36, 32], pixels)
    }

    fn clip() -> ColorOp {
        ColorOp::PushClip(Rect::new(100.0, 100.0, 800.0, 800.0).to_path(0.1))
    }

    #[test]
    fn palette_colors_and_text_colors_are_clipped_to_the_glyph() {
        for (ink, expected) in [(CYAN, [0, 175, 220, 255]), (GlyphColor::text(1.0), RUN)] {
            let raster = image(vec![clip(), ColorOp::Fill(ColorPaint::Solid(ink)), ColorOp::End(Scope::Mask)]);
            assert_eq!(raster.pixel(15, 15), expected);
            for (x, y) in [(8, 15), (15, 25), (15, 6), (26, 15)] {
                assert_eq!(raster.pixel(x, y), WHITE, "outside clip at ({x}, {y})");
            }
        }
    }

    fn stops() -> Vec<Stop> {
        vec![Stop::new(0.0, CYAN).unwrap(), Stop::new(1.0, GlyphColor::literal([240, 18, 0, 255])).unwrap()]
    }

    #[test]
    fn linear_stops_interpolate_from_first_color_to_last() {
        let paint = ColorPaint::Linear { p0: Point::new(100.0, 0.0), p1: Point::new(800.0, 0.0), stops: stops(), extend: Extend::Pad };
        let result = image(vec![clip(), ColorOp::Fill(paint), ColorOp::End(Scope::Mask)]);
        let [r0, _, b0, _] = result.pixel(9, 15);
        let [r1, _, b1, _] = result.pixel(22, 15);
        assert!(r0 < 25 && b0 >= 190);
        assert!(r1 > 210 && b1 < 25);
    }

    #[test]
    fn translated_ramp_moves_under_a_stationary_clip() {
        let paint = || ColorPaint::Linear { p0: Point::new(100.0, 0.0), p1: Point::new(800.0, 0.0), stops: stops(), extend: Extend::Pad };
        let normal = image(vec![clip(), ColorOp::Fill(paint()), ColorOp::End(Scope::Mask)]);
        let shifted = image(vec![
            clip(),
            ColorOp::PushTransform(Affine::translate((250.0, 0.0))),
            ColorOp::Fill(paint()),
            ColorOp::End(Scope::Matrix),
            ColorOp::End(Scope::Mask),
        ]);
        assert!(normal.pixel(15, 15)[0] > shifted.pixel(15, 15)[0] + 50);
        assert_eq!(shifted.pixel(10, 15), [0, 175, 220, 255]);
        assert_eq!(shifted.pixel(26, 15), WHITE);
    }

    #[test]
    fn unusable_radii_fall_back_to_the_last_palette_color() {
        let center = Point::new(380.0, 420.0);
        let paint = ColorPaint::Radial { c0: center, c1: center, r0: 4.0, r1: 0.0, stops: stops(), extend: Extend::Reflect };
        assert_eq!(image(vec![clip(), ColorOp::Fill(paint), ColorOp::End(Scope::Mask)]).pixel(15, 15), [240, 18, 0, 255]);
    }

    #[test]
    fn malformed_color_graph_leaves_later_draws_usable() {
        let center = Point::new(400.0, 400.0);
        let radial = ColorPaint::Radial { c0: center, c1: center, r0: -3.0, r1: f32::INFINITY, stops: stops(), extend: Extend::Pad };
        let sweep = |extend| ColorPaint::Sweep { c0: center, start_angle: 0.0, end_angle: 0.0, stops: stops(), extend };
        let mut program = vec![ColorOp::End(Scope::Mask), ColorOp::End(Scope::Matrix)];
        for invalid in [Affine::scale(0.0), Affine::new([f64::NAN; 6])] {
            program.extend([
                ColorOp::PushTransform(invalid),
                clip(),
                ColorOp::Fill(ColorPaint::Solid(GlyphColor::text(f32::NAN))),
                ColorOp::Fill(radial.clone()),
                ColorOp::End(Scope::Mask),
                ColorOp::End(Scope::Matrix),
            ]);
        }
        program.extend([
            ColorOp::PushLayer(CompositeMode::Multiply),
            ColorOp::Fill(sweep(Extend::Repeat)),
            ColorOp::Fill(sweep(Extend::Pad)),
            ColorOp::Fill(ColorPaint::Linear { p0: center, p1: center, stops: Vec::new(), extend: Extend::Pad }),
            ColorOp::End(Scope::Group),
            clip(),
            ColorOp::Fill(ColorPaint::Solid(CYAN)),
        ]);
        assert_eq!(image(program).pixel(15, 15), [0, 175, 220, 255]);
    }

    fn png(dimensions: (u32, u32)) -> Vec<u8> {
        let pixels = image::RgbaImage::from_pixel(dimensions.0, dimensions.1, image::Rgba([0, 175, 220, 255]));
        skaf_docs_geom::picture::encode_png(&pixels.into()).expect("fixture PNG")
    }

    #[test]
    fn strike_decoders_enforce_dimensions_and_premultiplication() {
        let pixmap = bgra_pixmap(&[34, 12, 29, 13, 1, 0, 0, 0], 2, 1).expect("two pixels");
        let samples = pixmap.data();
        let first = samples[0];
        assert_eq!([first.r, first.g, first.b, first.a], [13, 12, 13, 13]);
        assert_eq!([samples[1].b, samples[1].a], [0, 0]);
        assert!(bgra_pixmap(&[1, 2, 3], 1, 1).is_none());
        assert!(decode_png(b"garbage", 2, 2).is_none());

        for (dimensions, fits) in [((5, 5), true), ((2, 3), true), ((6, 5), false), ((5, 6), false), ((6, 6), false)] {
            let decoded = decode_png(&png(dimensions), 5, 5);
            assert_eq!(decoded.map(|p| (u32::from(p.width()), u32::from(p.height()))), fits.then_some(dimensions));
        }
        let limit = skaf_docs_fonts::color::MAX_BITMAP_SIDE;
        assert!(decode_png(&png((1, 1)), 1, limit + 1).is_none());
        assert!(decode_png(&png((1, 1)), 1, 1).is_some());
    }

    #[test]
    fn a_recently_painted_glyph_outlives_an_unused_payload() {
        let key = |glyph| Key { face: 11, glyph, strike: 64 };
        let payload = || Some(Arc::new(Drawable::Layers(Box::new([]))));
        let mut cache = Cache::default();
        let charge = CACHE_BYTES / 2;
        cache.insert(key(1), payload(), charge);
        cache.insert(key(2), payload(), charge);
        assert!(cache.get(key(1)).flatten().is_some());
        assert_eq!(cache.insert(key(3), payload(), charge).len(), 1);
        assert!(cache.get(key(1)).flatten().is_some());
        assert!(cache.get(key(2)).is_none());
        assert!(cache.get(key(3)).flatten().is_some());
        assert_eq!(cache.bytes, CACHE_BYTES);
    }

    #[test]
    fn cached_glyphs_release_old_payloads_before_keeping_new_ones() {
        let key = |glyph| Key { face: 99, glyph, strike: 32 };
        let mut cache = Cache::default();
        let charge = CACHE_BYTES * 2 / 3;
        let old = Arc::new(Drawable::Layers(Box::new([])));
        let old_handle = Arc::downgrade(&old);
        cache.insert(key(8), Some(old), charge);
        let evicted = cache.insert(key(9), None, charge);
        assert!(cache.get(key(8)).is_none());
        assert!(matches!(cache.get(key(9)), Some(None)));
        assert_eq!(cache.bytes, charge);
        drop(evicted);
        assert!(old_handle.upgrade().is_none());
    }
}
