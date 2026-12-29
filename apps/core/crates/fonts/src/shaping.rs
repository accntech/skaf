//! Shape a directional run using Skaf's bundled fallback faces.

use std::sync::OnceLock;

use harfrust::{Buffer, ClusterLevel, Direction, Font, Script, ShapeOptions, ShaperFont};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    raw::TableProvider,
};

use crate::{GlyphError, GlyphOutline};

#[derive(Clone, Debug, PartialEq)]
pub struct ShapedCluster {
    pub script: ShapedScript,
    pub glyphs: Vec<(u32, [f64; 2])>,
    pub advance: f64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShapedScript {
    Arabic,
    Hebrew,
    Thai,
    Latin,
}

struct Face {
    font: FontRef<'static>,
    shaping: Font,
}

impl ShapedScript {
    pub fn font(self) -> Option<&'static crate::EmbeddedFace> {
        match self {
            Self::Arabic => crate::document_arabic_font(),
            Self::Hebrew => crate::document_hebrew_font(false),
            Self::Thai => crate::document_thai_font(),
            Self::Latin => crate::document_latin_fonts(false).into_iter().next(),
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Arabic => 0,
            Self::Hebrew => 1,
            Self::Thai => 2,
            Self::Latin => 3,
        }
    }

    fn parsed(self) -> Option<&'static Face> {
        static CACHE: [OnceLock<Option<Face>>; 4] = [const { OnceLock::new() }; 4];
        CACHE[self.index()]
            .get_or_init(|| {
                let selected = self.font()?;
                let font = FontRef::from_index(selected.bytes, selected.index).ok()?;
                let shaping = Font::new(selected.bytes, selected.index)?;
                Some(Face { font, shaping })
            })
            .as_ref()
    }

    fn covers(self, character: char) -> bool {
        self.parsed().and_then(|face| face.font.charmap().map(character)).is_some_and(|glyph| glyph.to_u32() != 0)
    }
}

pub fn arabic_has(c: char) -> bool {
    ShapedScript::Arabic.covers(c)
}

pub fn hebrew_has(c: char) -> bool {
    ShapedScript::Hebrew.covers(c)
}

pub fn thai_has(c: char) -> bool {
    ShapedScript::Thai.covers(c)
}

pub fn latin_has(c: char) -> bool {
    ShapedScript::Latin.covers(c)
}

pub fn shape_arabic(text: &str, rtl: bool) -> Result<Vec<ShapedCluster>, GlyphError> {
    shape(ShapedScript::Arabic, text, rtl)
}

pub fn shape_hebrew(text: &str, rtl: bool) -> Result<Vec<ShapedCluster>, GlyphError> {
    shape(ShapedScript::Hebrew, text, rtl)
}

pub fn shape_thai(text: &str) -> Result<Vec<ShapedCluster>, GlyphError> {
    shape(ShapedScript::Thai, text, false)
}

pub fn shape_latin(text: &str) -> Result<Vec<ShapedCluster>, GlyphError> {
    shape(ShapedScript::Latin, text, false)
}

fn inter_script(text: &str) -> Script {
    for code in text.chars().map(u32::from) {
        match code {
            0x0370..=0x03ff | 0x1f00..=0x1fff => return Script::GREEK,
            0x0400..=0x052f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => return Script::CYRILLIC,
            _ => {}
        }
    }
    Script::LATIN
}

pub(crate) const MAX_ROW_BYTES: usize = 262_144;
pub(crate) const MAX_ROW_GLYPHS: usize = 65_534;

/// Map HarfRust byte clusters to the next logical boundary. The output can be
/// reordered for RTL and may repeat a cluster for a ligature or stacked marks.
pub(crate) struct ClusterEnds(Vec<u32>);

impl ClusterEnds {
    pub(crate) fn new(len: usize, starts: impl Iterator<Item = u32>) -> Self {
        let mut offsets = vec![0; len + 1];
        for start in starts {
            if let Some(slot) = offsets.get_mut(start as usize) {
                *slot = 1;
            }
        }
        let mut end = len as u32;
        for (start, boundary) in offsets.iter_mut().enumerate().rev() {
            if *boundary == 1 {
                *boundary = end;
                end = start as u32;
            }
        }
        Self(offsets)
    }

    pub(crate) fn text<'a>(&self, input: &'a str, cluster: u32) -> &'a str {
        self.0.get(cluster as usize).and_then(|&end| input.get(cluster as usize..end as usize)).unwrap_or_default()
    }
}

fn shape(kind: ShapedScript, input: &str, rtl: bool) -> Result<Vec<ShapedCluster>, GlyphError> {
    let face = kind.parsed().ok_or(GlyphError::NoFont)?;
    if input.len() > MAX_ROW_BYTES {
        return Err(GlyphError::TooComplex);
    }
    let shaper = ShaperFont::new(&face.shaping);
    let mut text = Buffer::new();
    text.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
    text.set_script(Some(match kind {
        ShapedScript::Arabic => Script::ARABIC,
        ShapedScript::Hebrew => Script::HEBREW,
        ShapedScript::Thai => Script::THAI,
        ShapedScript::Latin => inter_script(input),
    }));
    text.set_cluster_level(if kind == ShapedScript::Arabic { ClusterLevel::Characters } else { ClusterLevel::MonotoneGraphemes });
    text.push_str(input);

    harfrust::shape(&shaper, &mut text, ShapeOptions::new()).map_err(|_| GlyphError::Missing)?;
    let info = text.glyph_infos();
    if info.len() > MAX_ROW_GLYPHS {
        return Err(GlyphError::TooComplex);
    }
    let geometry = text.glyph_positions();
    let unit = 1.0 / f64::from(face.shaping.units_per_em().max(1));
    let ends = ClusterEnds::new(input.len(), info.iter().map(|glyph| glyph.cluster));
    let mut groups = Vec::new();
    let mut used = 0;
    for group in info.chunk_by(|a, b| a.cluster == b.cluster) {
        let mut advance = 0.0;
        let mut glyphs = Vec::with_capacity(group.len());
        for (glyph, offset) in group.iter().zip(&geometry[used..used + group.len()]) {
            if glyph.glyph_id == 0 {
                return Err(GlyphError::Missing);
            }
            glyphs.push((glyph.glyph_id, [advance + f64::from(offset.x_offset) * unit, f64::from(offset.y_offset) * unit]));
            advance += f64::from(offset.x_advance) * unit;
        }
        let value = ends.text(input, group[0].cluster).to_owned();
        groups.push(ShapedCluster { script: kind, glyphs, advance, text: value });
        used += group.len();
    }
    Ok(groups)
}

pub fn arabic_glyph(id: u32) -> Result<GlyphOutline, GlyphError> {
    shaped_glyph(ShapedScript::Arabic, id)
}

pub fn shaped_glyph(script: ShapedScript, id: u32) -> Result<GlyphOutline, GlyphError> {
    glyph_outline(&script.parsed().ok_or(GlyphError::NoFont)?.font, id)
}

pub fn face_glyph(bytes: &[u8], id: u32) -> Result<GlyphOutline, GlyphError> {
    glyph_outline(&FontRef::new(bytes).map_err(|_| GlyphError::NoFont)?, id)
}

fn glyph_outline(font: &FontRef, id: u32) -> Result<GlyphOutline, GlyphError> {
    if font.maxp().map_or(true, |table| u32::from(table.num_glyphs()) <= id) {
        return Err(GlyphError::Missing);
    }
    let glyph = GlyphId::new(id);
    let loc = LocationRef::default();
    let size = Size::unscaled();
    let unit = 1.0 / f64::from(font.metrics(size, loc).units_per_em.max(1));
    let width = f64::from(font.glyph_metrics(size, loc).advance_width(glyph).unwrap_or_default()) * unit;
    if !(0.0..=8.0).contains(&width) {
        return Err(GlyphError::Missing);
    }
    if font.outline_glyphs().get(glyph).is_some() {
        super::script::bounded_outline(font, glyph, width)
    } else {
        Ok(GlyphOutline { contours: Vec::new(), width, bbox: [0.0, 0.0, width, 0.0] })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_clusters_follow_logical_boundaries_after_reordering() {
        let input = "éกa";
        let ends = ClusterEnds::new(input.len(), [5, 0, 2, 2].into_iter());
        assert_eq!(ends.text(input, 5), "a");
        assert_eq!(ends.text(input, 0), "é");
        assert_eq!(ends.text(input, 2), "ก");
        assert_eq!(ends.text(input, 1), "");
    }

    fn face_or_skip() -> bool {
        if crate::document_arabic_font().is_none() {
            eprintln!("skipping the Arabic shaping checks: built without a craft-fonts Arab face (set CRAFT_FONTS_DIR)");
            assert_eq!(shape_arabic("ب", true), Err(GlyphError::NoFont));
            assert_eq!(arabic_glyph(1).map(|_| ()), Err(GlyphError::NoFont));
            assert!(!arabic_has('ب'));
            return false;
        }
        true
    }

    #[test]
    fn letters_take_their_joining_forms() {
        if !face_or_skip() {
            return;
        }
        let ids =
            |s: &str| shape_arabic(s, true).unwrap().iter().flat_map(|c| c.glyphs.iter().map(|g| g.0)).collect::<std::collections::BTreeSet<_>>();
        let (isolated, joined) = (ids("ب"), ids("ببب"));
        // Initial, medial and final forms are glyphs the isolated letter doesn't use.
        assert!(joined.difference(&isolated).count() >= 2, "{isolated:?} {joined:?}");
        // One cluster per letter, however many glyphs the face draws it with (Noto Sans Arabic:
        // body and dots).
        let c = shape_arabic("ببب", true).unwrap();
        assert!(c.len() == 3 && c.iter().all(|c| c.text == "ب" && c.advance > 0.0 && !c.glyphs.is_empty()), "{c:?}");
    }

    #[test]
    fn right_to_left_runs_are_drawn_from_their_last_letter() {
        if !face_or_skip() {
            return;
        }
        let g = shape_arabic("سلام", true).unwrap();
        let drawn: String = g.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(drawn.chars().rev().collect::<String>(), "سلام");
        assert!(shape_arabic("سلام", false).unwrap().iter().map(|g| g.text.as_str()).collect::<String>() == "سلام");
    }

    #[test]
    fn marks_keep_their_own_text_and_no_advance() {
        if !face_or_skip() {
            return;
        }
        let c = shape_arabic("بَ", true).unwrap();
        assert_eq!(c.len(), 2, "{c:?}");
        let mark = c.iter().find(|c| c.text == "\u{064E}").unwrap();
        assert_eq!(mark.advance, 0.0);
        let outline = arabic_glyph(mark.glyphs[0].0).unwrap();
        assert!(!outline.contours.is_empty() && outline.bbox[1] > 0.0, "the fatha sits above the baseline");
    }

    #[test]
    fn spaces_and_missing_characters() {
        if !face_or_skip() {
            return;
        }
        let space = shape_arabic(" ", true).unwrap();
        assert!(space[0].advance > 0.0);
        assert!(arabic_glyph(space[0].glyphs[0].0).unwrap().contours.is_empty());
        assert!(arabic_has('ب') && !arabic_has('日'));
        assert_eq!(shape_arabic("日", true), Err(GlyphError::Missing));
        assert_eq!(arabic_glyph(u32::MAX).map(|_| ()), Err(GlyphError::Missing));
        assert!(shape_arabic("", true).unwrap().is_empty());
    }
}

#[cfg(test)]
mod thai_tests {
    use super::*;

    #[test]
    fn thai_clusters_preserve_sara_am_and_stacked_marks() {
        if crate::document_thai_font().is_none() {
            assert_eq!(shape_thai("น้ำ"), Err(GlyphError::NoFont));
            assert!(!thai_has('ก'));
            return;
        }
        for text in ["น้ำ", "กิ่", "ผู้ใช้", "ปู่", "เก้า", "สวัสดีภาษาไทย", "๑๒๓", ""]
        {
            let clusters = shape_thai(text).unwrap();
            assert_eq!(clusters.iter().map(|c| c.text.as_str()).collect::<String>(), text);
            for c in clusters {
                assert_eq!(c.script, ShapedScript::Thai);
                assert!(c.advance.is_finite() && c.advance >= 0.0);
                for (id, pos) in c.glyphs {
                    assert!(pos.iter().all(|v| v.is_finite()));
                    shaped_glyph(c.script, id).unwrap();
                }
            }
        }
        let stacked = shape_thai("กิ่").unwrap();
        assert_eq!(stacked.len(), 1, "base, vowel and tone must wrap together");
        assert!(stacked[0].glyphs.len() >= 3);
        assert!(stacked[0].glyphs.iter().any(|(_, p)| p[0] != 0.0 || p[1] != 0.0));
        assert_eq!(shape_thai("日"), Err(GlyphError::Missing));
        assert_eq!(shaped_glyph(ShapedScript::Thai, u32::MAX).map(|_| ()), Err(GlyphError::Missing));
    }
}

#[cfg(test)]
mod hebrew_tests {
    use super::*;

    #[test]
    fn hebrew_runs_are_drawn_from_their_last_letter_with_points_on_their_letter() {
        if crate::document_hebrew_font(false).is_none() {
            eprintln!("skipping the Hebrew shaping checks: built without a craft-fonts Hebr face (set CRAFT_FONTS_DIR)");
            assert_eq!(shape_hebrew("ש", true), Err(GlyphError::NoFont));
            assert!(!hebrew_has('ש'));
            return;
        }
        let g = shape_hebrew("שלום", true).unwrap();
        assert!(g.iter().all(|c| c.script == ShapedScript::Hebrew && c.advance > 0.0 && !c.glyphs.is_empty()), "{g:?}");
        let drawn: String = g.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(drawn.chars().rev().collect::<String>(), "שלום");
        // A point (qamats) is one cluster with its letter, so copy and search get it once.
        let pointed = shape_hebrew("שָׁ", true).unwrap();
        assert_eq!(pointed.len(), 1, "{pointed:?}");
        assert_eq!(pointed[0].text, "שָׁ");
        assert!(pointed[0].glyphs.len() >= 2);
        for c in shape_hebrew("שָׁלוֹם 123", true).unwrap() {
            for (id, pos) in c.glyphs {
                assert!(pos.iter().all(|v| v.is_finite()));
                shaped_glyph(c.script, id).unwrap();
            }
        }
        assert!(hebrew_has('א') && hebrew_has('\u{05B8}') && !hebrew_has('日'));
        assert_eq!(shape_hebrew("日", true), Err(GlyphError::Missing));
        assert!(shape_hebrew("", true).unwrap().is_empty());
    }
}
