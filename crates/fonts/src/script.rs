//! Build bounded glyph geometry for PDF appearances and typed signatures.

use std::sync::OnceLock;

use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};

static SIGNATURE_FACE: &[u8] = include_bytes!("../../../assets/fonts/DancingScript.ttf");
pub static INTER_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
pub const MAX_SIGNATURE_CHARS: usize = 256;

type Point = [f64; 2];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptOutline {
    pub contours: Vec<Vec<Point>>,
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
}

impl ScriptOutline {
    pub fn bounds(&self) -> [f64; 4] {
        enclosing(self.contours.iter().flatten(), [0.0, self.descent, self.width, self.ascent])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphOutline {
    pub contours: Vec<Vec<Point>>,
    pub width: f64,
    pub bbox: [f64; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphError {
    NoFont,
    Missing,
    TooComplex,
}

fn expand(bounds: &mut [f64; 4], &[x, y]: &Point) {
    bounds[0] = bounds[0].min(x);
    bounds[1] = bounds[1].min(y);
    bounds[2] = bounds[2].max(x);
    bounds[3] = bounds[3].max(y);
}

fn enclosing<'a>(points: impl IntoIterator<Item = &'a Point>, mut bounds: [f64; 4]) -> [f64; 4] {
    for point in points {
        expand(&mut bounds, point);
    }
    bounds
}

#[derive(Clone, Copy)]
struct Transform {
    scale: f64,
    shear: f64,
    offset: f64,
}

impl Transform {
    fn apply(self, x: f32, y: f32) -> Point {
        let (x, y) = (f64::from(x) * self.scale, f64::from(y) * self.scale);
        [self.offset + x + self.shear * y, y]
    }
}

struct Pen {
    path: Vec<Point>,
    contours: Vec<Vec<Point>>,
    points_left: usize,
    max_contours: usize,
    status: Result<(), GlyphError>,
    transform: Transform,
}

impl Pen {
    fn new(em: f64, points: usize, max_contours: usize) -> Self {
        Self {
            path: Vec::new(),
            contours: Vec::new(),
            points_left: points,
            max_contours,
            status: Ok(()),
            transform: Transform { scale: em, shear: 0.0, offset: 0.0 },
        }
    }

    fn add(&mut self, point: Point) {
        if self.status.is_err() {
            return;
        }
        if self.points_left == 0 {
            self.status = Err(GlyphError::TooComplex);
        } else if point.iter().all(|value| value.is_finite()) {
            self.points_left -= 1;
            self.path.push(point);
        } else {
            self.status = Err(GlyphError::Missing);
        }
    }

    fn end_contour(&mut self) {
        if self.path.len() < 3 {
            self.path.clear();
        } else if self.contours.len() < self.max_contours && self.status.is_ok() {
            self.contours.push(std::mem::take(&mut self.path));
        } else if self.status.is_ok() {
            self.status = Err(GlyphError::TooComplex);
        }
    }

    fn curve<const N: usize>(&mut self, points: [Point; N], weights: &[[f64; N]; 8]) {
        if self.status.is_err() {
            return;
        }
        for weight in weights {
            let mut x = 0.0;
            let mut y = 0.0;
            for ([px, py], amount) in points.into_iter().zip(weight) {
                x += px * amount;
                y += py * amount;
            }
            self.add([x, y]);
        }
    }

    fn current(&self) -> Point {
        self.path.last().copied().unwrap_or([self.transform.offset, 0.0])
    }
}

const QUADRATIC: [[f64; 3]; 8] = {
    let mut samples = [[0.0; 3]; 8];
    let mut i = 0;
    while i < 8 {
        let t = (i + 1) as f64 / 8.0;
        let u = 1.0 - t;
        samples[i] = [u * u, 2.0 * u * t, t * t];
        i += 1;
    }
    samples
};

const CUBIC: [[f64; 4]; 8] = {
    let mut samples = [[0.0; 4]; 8];
    let mut i = 0;
    while i < 8 {
        let t = (i + 1) as f64 / 8.0;
        let u = 1.0 - t;
        samples[i] = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        i += 1;
    }
    samples
};

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.end_contour();
        self.line_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.add(self.transform.apply(x, y));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let point = self.transform;
        self.curve([self.current(), point.apply(cx, cy), point.apply(x, y)], &QUADRATIC);
    }

    fn curve_to(&mut self, first_x: f32, first_y: f32, second_x: f32, second_y: f32, x: f32, y: f32) {
        let point = self.transform;
        self.curve([self.current(), point.apply(first_x, first_y), point.apply(second_x, second_y), point.apply(x, y)], &CUBIC);
    }

    fn close(&mut self) {
        self.end_contour();
    }
}

pub fn face_has(bytes: &[u8], character: char) -> bool {
    FontRef::new(bytes).is_ok_and(|font| font.charmap().map(character).is_some())
}

pub fn craft_glyph(face: &crate::EmbeddedFace, ch: char) -> Result<GlyphOutline, GlyphError> {
    let face = FontRef::new(face.bytes).map_err(|_| GlyphError::Missing)?;
    let id = face.charmap().map(ch).ok_or(GlyphError::Missing)?;
    let width = f64::from(face.glyph_metrics(Size::unscaled(), LocationRef::default()).advance_width(id).unwrap_or_default()) * em(&face);
    if width <= 0.0 || width > 2.0 || !width.is_finite() {
        return Err(GlyphError::Missing);
    }
    bounded_outline(&face, id, width)
}

pub fn japanese_glyph(ch: char) -> Result<GlyphOutline, GlyphError> {
    let face = crate::document_japanese_font().ok_or(GlyphError::NoFont)?;
    craft_glyph(face, ch)
}

pub fn japanese_glyph_from(face: &crate::EmbeddedFace, ch: char) -> Result<GlyphOutline, GlyphError> {
    craft_glyph(face, ch)
}

fn em(font: &FontRef) -> f64 {
    1.0 / f64::from(font.metrics(Size::unscaled(), LocationRef::default()).units_per_em.max(1))
}

pub(crate) fn bounded_outline(font: &FontRef, id: GlyphId, width: f64) -> Result<GlyphOutline, GlyphError> {
    let outline = font.outline_glyphs().get(id).ok_or(GlyphError::Missing)?;
    let mut pen = Pen::new(em(font), 4096, 256);
    let result = outline.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen);
    pen.end_contour();
    pen.status?;
    result.map_err(|_| GlyphError::Missing)?;
    let mut points = pen.contours.iter().flatten();
    let bbox = points.next().map_or([0.0, 0.0, width, 0.0], |&[x, y]| enclosing(points, [x, y, x, y]));
    Ok(GlyphOutline { contours: pen.contours, width, bbox })
}

fn bundled() -> [Option<&'static FontRef<'static>>; 2] {
    static SIGNATURE: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
    static INTER: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
    [SIGNATURE.get_or_init(|| FontRef::new(SIGNATURE_FACE).ok()).as_ref(), INTER.get_or_init(|| FontRef::new(INTER_REGULAR).ok()).as_ref()]
}

pub fn script_missing(text: &str) -> Option<char> {
    let faces = bundled();
    let maps: Vec<_> = faces.into_iter().flatten().map(MetadataProvider::charmap).collect();
    text.chars().find(|&character| !character.is_whitespace() && !maps.iter().any(|map| map.map(character).is_some()))
}

pub fn script_outline(text: &str) -> ScriptOutline {
    if text.chars().take(MAX_SIGNATURE_CHARS + 1).count() > MAX_SIGNATURE_CHARS {
        return ScriptOutline::default();
    }
    let [Some(signature), fallback] = bundled() else { return ScriptOutline::default() };
    let loc = LocationRef::default();
    let font_metrics = signature.metrics(Size::unscaled(), loc);
    let em = em(signature);
    let cap = f64::from(font_metrics.cap_height.unwrap_or_default()) * em;
    let main_map = signature.charmap();
    let main_glyphs = signature.outline_glyphs();
    let main_widths = signature.glyph_metrics(Size::unscaled(), loc);
    let secondary = fallback.map(|face| {
        let metrics = face.metrics(Size::unscaled(), loc);
        let unit = 1.0 / f64::from(metrics.units_per_em.max(1));
        let height = f64::from(metrics.cap_height.unwrap_or_default()) * unit;
        let ratio = if cap > 0.0 && height > 0.0 && (cap / height).is_finite() { (cap / height).clamp(0.5, 2.0) } else { 1.0 };
        (face.charmap(), face.outline_glyphs(), face.glyph_metrics(Size::unscaled(), loc), unit * ratio)
    });

    let mut pen = Pen::new(em, 262_144, 262_144 / 3);
    let mut width = 0.0;
    for ch in text.chars() {
        let (id, glyphs, widths, scale, shear) = if let Some(id) = main_map.map(ch) {
            (id, &main_glyphs, &main_widths, em, 0.0)
        } else if let Some((map, glyphs, widths, scale)) = &secondary
            && let Some(id) = map.map(ch)
        {
            (id, glyphs, widths, *scale, 0.21)
        } else {
            continue;
        };
        pen.transform = Transform { offset: width, shear, scale };
        if let Some(outline) = glyphs.get(id) {
            if outline.draw(DrawSettings::unhinted(Size::unscaled(), loc), &mut pen).is_err() {
                return ScriptOutline::default();
            }
            pen.end_contour();
            if pen.status.is_err() {
                return ScriptOutline::default();
            }
        }
        width += f64::from(widths.advance_width(id).unwrap_or_default()) * scale;
    }
    ScriptOutline { contours: pen.contours, width, ascent: f64::from(font_metrics.ascent) * em, descent: f64::from(font_metrics.descent) * em }
}
#[cfg(test)]
mod tests {
    #[test]
    fn long_names_keep_every_glyph_with_bounded_outline_work() {
        let text = "Alexandria Catherine Elizabeth Montgomery-Wellington";
        let o = super::script_outline(text);
        let expected: usize = text.chars().map(|c| super::script_outline(&c.to_string()).contours.len()).sum();
        assert_eq!(o.contours.len(), expected, "the entire name must be drawn");
        let max_x = o.contours.iter().flatten().map(|p| p[0]).fold(0.0, f64::max);
        assert!(max_x > o.width - 0.5, "ink reaches the last letter: {max_x} / {}", o.width);
        assert!(!super::script_outline(&"W".repeat(super::MAX_SIGNATURE_CHARS)).contours.is_empty());
        assert!(super::script_outline(&"W".repeat(super::MAX_SIGNATURE_CHARS + 1)).contours.is_empty());
    }

    /// Issue #846: Cyrillic (and Greek) names come out of the fallback face instead of vanishing.
    #[test]
    fn cyrillic_and_greek_names_are_drawn_from_the_fallback_face() {
        for name in ["Саша Дермановић", "Љубица Ђорђевић", "Ђурђа Џаковић", "Νίκος"] {
            let o = super::script_outline(name);
            let letters = name.chars().filter(|c| !c.is_whitespace()).count();
            assert!(o.contours.len() >= letters, "{name}: {} contours for {letters} letters", o.contours.len());
            for ch in name.chars().filter(|c| !c.is_whitespace()) {
                let one = super::script_outline(&ch.to_string());
                assert!(!one.contours.is_empty() && one.width > 0.0, "{name}: {ch} has no outline");
            }
            let [_, bottom, right, top] = o.bounds();
            assert!(right <= o.width + 0.5 && top <= o.ascent + 0.2 && bottom >= o.descent - 0.2, "{name}: {:?}", o.bounds());
        }
        // Capitals from the fallback are about as tall as the script's.
        let cap = |c: &str| super::script_outline(c).contours.iter().flatten().map(|p| p[1]).fold(0.0, f64::max);
        let (latin, cyrillic) = (cap("H"), cap("Н"));
        assert!((cyrillic / latin - 1.0).abs() < 0.2, "Н {cyrillic} vs H {latin}");
        // Mixed names keep every letter, in order: the Cyrillic follows the Latin.
        let mixed = super::script_outline("Ana Ана");
        let latin_only = super::script_outline("Ana ");
        assert!(mixed.width > latin_only.width + 0.5, "{} vs {}", mixed.width, latin_only.width);
    }

    #[test]
    fn missing_script_glyphs_are_named() {
        assert_eq!(super::script_missing("Ada Lovelace-King"), None);
        assert_eq!(super::script_missing("Zoë Ñúñez"), None);
        assert_eq!(super::script_missing("Ada 张三"), Some('张'));
        // Cyrillic and Greek come from the Inter fallback (#963), so they aren't missing.
        assert_eq!(super::script_missing("Саша Дермановић Νίκος"), None);
        assert_eq!(super::script_missing("Саша 张"), Some('张'));
        assert_eq!(super::script_missing(" \t"), None);
    }

    #[test]
    fn a_name_becomes_outlines() {
        let o = super::script_outline("Ada L.");
        assert!(o.contours.len() >= 5, "{}", o.contours.len());
        assert!(o.width > 1.0 && o.width < 6.0, "{}", o.width);
        assert!(o.ascent > 0.5 && o.descent < 0.0);
        let max_x = o.contours.iter().flatten().map(|p| p[0]).fold(0.0, f64::max);
        assert!(max_x <= o.width + 0.2);
        assert!(super::script_outline("").contours.is_empty());
    }

    #[test]
    fn japanese_glyphs_come_from_craft_fonts() {
        if crate::document_japanese_font().is_none() {
            eprintln!("skipping the glyph checks: built without craft-fonts (set CRAFT_FONTS_DIR)");
            assert_eq!(super::japanese_glyph('こ'), Err(super::GlyphError::NoFont));
            return;
        }
        for ch in "日本語の文字こ".chars() {
            let g = super::japanese_glyph(ch).expect("craft-fonts face has the Japanese glyph");
            assert!(g.width > 0.2 && g.width < 2.0);
            assert!(!g.contours.is_empty());
        }
        assert_eq!(super::japanese_glyph('\u{1f4a9}'), Err(super::GlyphError::Missing));
    }
}
