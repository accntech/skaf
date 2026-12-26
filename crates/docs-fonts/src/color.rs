//! Decode a color glyph into bounded vector instructions or a positioned strike.
//! Vector coordinates use the font's upward Y axis. Bitmaps use the page's downward Y axis.

use crate::FontFace;
use kurbo::{Affine, BezPath, Point, Rect, Shape};
pub use skrifa::color::{CompositeMode, Extend};
use skrifa::{
    GlyphId, Tag,
    bitmap::{BitmapData, BitmapGlyph, BitmapStrikes, Origin},
    color::{Brush, ColorGlyphCollection, ColorPainter, ColorPalettes, ColorStop, Transform},
    instance::Size,
    raw::types::BoundingBox,
};
use std::mem::size_of_val;

pub const MAX_BITMAP_SIDE: u32 = 2048;
const MAX_ENCODED_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PAYLOAD: usize = 65536;
pub const MAX_OPS: usize = 20_000;

#[derive(Debug, PartialEq, Clone)]
pub enum ColorGlyph<P = Vec<ColorOp>, B = ColorBitmap> {
    /// An explicitly blank COLR glyph suppresses fallback to its monochrome outline.
    Blank,
    Layers(P),
    Bitmap(B),
}

impl<P: Default, B> ColorGlyph<P, B> {
    /// Consume either glyph representation through the matching decoder.
    pub fn decode<T>(self, vector: impl FnOnce(P) -> T, bitmap: impl FnOnce(B) -> T) -> T {
        match self {
            Self::Blank => vector(P::default()),
            Self::Layers(commands) => vector(commands),
            Self::Bitmap(strike) => bitmap(strike),
        }
    }
}

impl FontFace {
    pub fn has_color_glyphs(&self) -> bool {
        *self.color_tables.get_or_init(|| {
            let Some(font) = self.skrifa() else { return false };
            for tag in [b"COLR", b"sbix", b"CBDT"] {
                if font.table_data(Tag::new(tag)).is_some() {
                    return true;
                }
            }
            false
        })
    }

    fn vector_layers(&self, id: GlyphId) -> Option<Vec<ColorOp>> {
        let face = self.skrifa()?;
        let source = ColorGlyphCollection::new(&face).get(id)?;
        // Keep CPAL borrowed. Even a single character may come from a font with
        // thousands of palette slots, most of which this glyph never touches.
        let palettes = ColorPalettes::new(&face);
        let entries = palettes.get(0);
        let lookup = |slot: u16| {
            let c = entries.as_ref()?.colors().get(usize::from(slot))?;
            Some([c.red, c.green, c.blue, c.alpha])
        };
        let mut sink = Recorder::start(Palette::Font(&lookup), |glyph: GlyphId, limit| {
            let mut path = self.glyph_outline_capped(glyph.to_u32(), limit)?;
            path.apply_affine(Affine::FLIP_Y);
            Some(path)
        });
        source.paint(self.location(), &mut sink).ok()?;
        sink.finish()
    }

    pub fn color_glyph(&self, gid: u32, ppem: f32) -> Option<ColorGlyph> {
        Some(self.color_glyph_ref(gid, ppem)?.decode(
            |ops| if ops.is_empty() { ColorGlyph::Blank } else { ColorGlyph::Layers(ops) },
            |strike| ColorGlyph::Bitmap(strike.map_bytes(<[u8]>::to_vec)),
        ))
    }

    /// Keep a bitmap strike borrowed until its consumer decodes it.
    pub fn color_glyph_ref(&self, gid: u32, ppem: f32) -> Option<ColorGlyph<Vec<ColorOp>, ColorBitmap<&[u8]>>> {
        let id = GlyphId::new(gid);
        if let Some(ops) = self.vector_layers(id) {
            return Some(if ops.is_empty() { ColorGlyph::Blank } else { ColorGlyph::Layers(ops) });
        }
        let face = self.skrifa()?;
        let strike_size = match ppem {
            px if px > 0. && px.is_finite() => px.min(4096.),
            _ => 64.,
        };
        let strikes = BitmapStrikes::new(&face);
        let candidate = strikes.glyph_for_size(Size::new(strike_size), id)?;
        bitmap_ref(&candidate, self.units_per_em()).map(ColorGlyph::Bitmap)
    }
}

#[derive(Debug, PartialEq, Clone)]
pub struct ColorBitmap<T = Vec<u8>> {
    pub data: BitmapBytes<T>,
    pub pixels: [u32; 2],
    pub rect: Rect,
    pub ppem: f32,
}

#[derive(Debug, PartialEq, Clone)]
pub struct BitmapBytes<T = Vec<u8>> {
    encoding: Encoding,
    payload: T,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Encoding {
    Png,
    PremultipliedBgra,
}

impl<T> BitmapBytes<T> {
    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> BitmapBytes<U> {
        BitmapBytes { encoding: self.encoding, payload: convert(self.payload) }
    }

    pub fn decode<U>(self, decode: impl FnOnce(T, bool) -> U) -> U {
        decode(self.payload, self.encoding == Encoding::Png)
    }
}

impl<T> ColorBitmap<T> {
    fn map_bytes<U>(self, convert: impl FnOnce(T) -> U) -> ColorBitmap<U> {
        ColorBitmap { data: self.data.map(convert), pixels: self.pixels, rect: self.rect, ppem: self.ppem }
    }
}

pub fn bitmap_placement(image: &BitmapGlyph<'_>, upem: f64) -> Option<ColorBitmap> {
    bitmap_ref(image, upem).map(|bitmap| bitmap.map_bytes(<[u8]>::to_vec))
}

fn bitmap_ref<'a>(image: &BitmapGlyph<'a>, upem: f64) -> Option<ColorBitmap<&'a [u8]>> {
    let BitmapGlyph { width, height, ppem_x, ppem_y, .. } = *image;
    if width.min(height) == 0 || width.max(height) > MAX_BITMAP_SIDE || !upem.is_finite() || upem <= 0. {
        return None;
    }
    let densities = [ppem_x, ppem_y];
    if densities.iter().any(|density| !density.is_finite() || *density <= 0.) {
        return None;
    }
    let [dx, dy] = densities.map(|density| upem / f64::from(density));
    let left = f64::from(image.inner_bearing_x).mul_add(dx, f64::from(image.bearing_x));
    let baseline_offset = -f64::from(image.inner_bearing_y).mul_add(dy, f64::from(image.bearing_y));
    let extent = f64::from(height) * dy;
    let (top, bottom) = match image.placement_origin {
        Origin::TopLeft => (baseline_offset, baseline_offset + extent),
        Origin::BottomLeft => (baseline_offset - extent, baseline_offset),
    };
    let rect = Rect::new(left, top, f64::from(width).mul_add(dx, left), bottom);
    if !rect.is_finite() {
        return None;
    }
    let data = match image.data {
        BitmapData::Png(buf) if buf.len() <= MAX_ENCODED_BYTES => BitmapBytes { encoding: Encoding::Png, payload: buf },
        BitmapData::Bgra(buf) => {
            // Both dimensions are already bounded to 2048, including on wasm32.
            let required = (4 * width * height) as usize;
            BitmapBytes { encoding: Encoding::PremultipliedBgra, payload: buf.get(..required)? }
        }
        _ => return None,
    };
    Some(ColorBitmap { data, pixels: [width, height], rect, ppem: ppem_y })
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum GlyphColor<Ink = [u8; 4]> {
    Literal(Ink),
    Current,
    Tint(f32),
}

impl<I> GlyphColor<I> {
    pub const fn literal(ink: I) -> Self {
        Self::Literal(ink)
    }
    pub fn text(opacity: f32) -> Self {
        let level = Self::opacity(opacity);
        if level == 1.0 { Self::Current } else { Self::Tint(level) }
    }

    fn opacity(value: f32) -> f32 {
        if value.is_finite() { value.clamp(0.0, 1.0) } else { 1.0 }
    }

    pub fn map_ink<T>(self, convert: impl FnOnce(I) -> T) -> GlyphColor<T> {
        match self {
            Self::Literal(value) => GlyphColor::Literal(convert(value)),
            Self::Current => GlyphColor::Current,
            Self::Tint(value) => GlyphColor::text(value),
        }
    }

    pub fn resolve(self, foreground: impl FnOnce(f32) -> I) -> I {
        match self {
            Self::Literal(value) => value,
            Self::Current => foreground(1.),
            Self::Tint(alpha) => foreground(Self::opacity(alpha)),
        }
    }
}

enum Palette<'a> {
    Values(&'a [[u8; 4]]),
    Font(&'a dyn Fn(u16) -> Option<[u8; 4]>),
}

impl Palette<'_> {
    fn resolve(&self, key: u16, alpha: f32) -> GlyphColor {
        let factor = GlyphColor::<[u8; 4]>::opacity(alpha);
        let literal = match (key, self) {
            (u16::MAX, _) => return GlyphColor::text(factor),
            (slot, Self::Values(table)) => table.get(usize::from(slot)).copied(),
            (slot, Self::Font(fetch)) => fetch(slot),
        };
        let mut rgba = literal.unwrap_or([0; 4]);
        rgba[3] = (factor * f32::from(rgba[3])).round() as u8;
        GlyphColor::literal(rgba)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Stop<C = GlyphColor>(f32, pub C);

impl<C> Stop<C> {
    /// Validate each coordinate once, before sorting or allocating a backend brush.
    pub fn new(position: f32, ink: C) -> Option<Self> {
        position.is_finite().then_some(Self(position, ink))
    }
    pub fn position(&self) -> f32 {
        self.0
    }
    pub fn converted<T>(self, convert: impl FnOnce(C) -> T) -> Stop<T> {
        Stop(self.0, convert(self.1))
    }
}

impl Stop {
    fn from_font(item: &ColorStop, palette: &Palette<'_>) -> Option<Self> {
        Stop::new(item.offset, item.palette_index).map(|value| value.converted(|slot| palette.resolve(slot, item.alpha)))
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum ColorPaint {
    Solid(GlyphColor),
    /// The ramp runs from the first point to the second.
    Linear {
        p0: Point,
        p1: Point,
        extend: Extend,
        stops: Vec<Stop>,
    },
    /// Two circles define the range of the gradient. The centers may differ.
    Radial {
        c0: Point,
        c1: Point,
        r0: f32,
        r1: f32,
        extend: Extend,
        stops: Vec<Stop>,
    },
    /// Angular range in degrees around the origin of the sweep.
    Sweep {
        c0: Point,
        start_angle: f32,
        end_angle: f32,
        extend: Extend,
        stops: Vec<Stop>,
    },
}

impl ColorPaint {
    /// Filtering invalid stops may leave spare capacity in the vector.
    /// Account for that memory when deciding what fits in a glyph cache.
    fn heap_bytes(&self) -> usize {
        match self {
            Self::Solid(_) => 0,
            Self::Linear { stops, .. } | Self::Radial { stops, .. } | Self::Sweep { stops, .. } => {
                stops.capacity().saturating_mul(std::mem::size_of::<Stop>())
            }
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Scope {
    Matrix,
    Mask,
    Group,
}

#[derive(Debug, PartialEq, Clone)]
pub enum ColorOp<Path = BezPath, Paint = ColorPaint> {
    PushTransform(Affine),
    End(Scope),
    PushClip(Path),
    PushLayer(CompositeMode),
    Fill(Paint),
}

impl<P, F> ColorOp<P, F> {
    /// Replay clips and brushes without cloning the source program.
    pub fn borrowed(&self) -> ColorOp<&P, &F> {
        match self {
            Self::PushTransform(transform) => ColorOp::PushTransform(*transform),
            Self::End(scope) => ColorOp::End(*scope),
            Self::PushClip(path) => ColorOp::PushClip(path),
            Self::PushLayer(blend) => ColorOp::PushLayer(*blend),
            Self::Fill(paint) => ColorOp::Fill(paint),
        }
    }
}

impl ColorOp {
    fn clip_elements(&self) -> usize {
        match self {
            Self::PushClip(path) => path.elements().len(),
            _ => 0,
        }
    }

    fn retained_bytes(&self) -> usize {
        match self.borrowed() {
            ColorOp::Fill(brush) => brush.heap_bytes(),
            ColorOp::PushClip(path) => size_of_val(path.elements()),
            _ => 0,
        }
    }
}

/// Include path elements and heap-backed color stops in the cache charge.
pub fn ops_bytes(ops: &[ColorOp]) -> usize {
    ops.iter().fold(size_of_val(ops), |sum, op| sum.saturating_add(op.retained_bytes()))
}

mod record;
pub use record::Recorder;

#[cfg(test)]
mod tests;
