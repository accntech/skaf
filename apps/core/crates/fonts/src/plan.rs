//! Allocate bounded Type 3 subsets for words outside WinAnsi. Layout
//! records each word's encoding in its original position, including gaps.
use crate::{EmbeddedFace, GlyphOutline, craft_glyph, face_has, fits_win_ansi, win_ansi_char};
use craft_pdf::cos::ObjRef;
use std::collections::HashMap;

pub const MAX_TYPE3_GLYPHS: usize = 240;
pub const MAX_PLAN_GLYPHS: usize = 2400;
type Code = (usize, u8);
pub struct PlannedType3 {
    pub family: &'static str,
    pub glyphs: Vec<(char, GlyphOutline)>,
    pub name: String,
    pub object: Option<ObjRef>,
}
#[derive(Default)]
pub struct TextPlan {
    pub fonts: Vec<PlannedType3>,
    words: Vec<Vec<Code>>,
    missing: usize,
}
fn document_faces() -> Vec<&'static EmbeddedFace> {
    let mut choices: Vec<_> = crate::CRAFT_FONTS.iter().collect();
    if let Some(preferred) = crate::document_japanese_font()
        && let Some(pos) = choices.iter().position(|f| std::ptr::eq(*f, preferred))
    {
        choices[..=pos].rotate_right(1);
    }
    choices
}
#[derive(Default)]
struct Coverage {
    cache: HashMap<(usize, char), bool>,
    #[cfg(test)]
    lookups: usize,
}
impl Coverage {
    fn has(&mut self, index: usize, face: &EmbeddedFace, ch: char) -> bool {
        let key = (index, ch);
        if let Some(&yes) = self.cache.get(&key) {
            return yes;
        }
        #[cfg(test)]
        {
            self.lookups += 1;
        }
        let covered = face_has(face.bytes, ch);
        if self.cache.len() < MAX_PLAN_GLYPHS * 32 {
            self.cache.insert(key, covered);
        }
        covered
    }
}
fn choose_face<'a>(faces: &[&'a EmbeddedFace], s: &str, coverage: &mut Coverage) -> Option<&'a EmbeddedFace> {
    let mut best = None;
    let mut score = 0;
    let n = s.chars().count();
    for (i, &face) in faces.iter().enumerate() {
        let hits = s.chars().filter(|&c| coverage.has(i, face, c)).count();
        if hits > score {
            best = Some(face);
            score = hits;
        }
        if hits == n {
            break;
        }
    }
    best
}
#[derive(Default)]
struct Subsets {
    codes: HashMap<(&'static str, char), Code>,
    current: HashMap<&'static str, usize>,
}
impl Subsets {
    fn encode(&mut self, fonts: &mut Vec<PlannedType3>, face: &EmbeddedFace, c: char) -> Option<Code> {
        let key = (face.family, c);
        if let Some(&code) = self.codes.get(&key) {
            return Some(code);
        }
        if self.codes.len() >= MAX_PLAN_GLYPHS {
            return None;
        }
        let outline = craft_glyph(face, c).ok()?;
        let slot = match self.current.get(&face.family) {
            Some(&slot) if fonts[slot].glyphs.len() < MAX_TYPE3_GLYPHS => slot,
            _ => {
                let slot = fonts.len();
                fonts.push(PlannedType3 { family: face.family, glyphs: Vec::new(), name: String::new(), object: None });
                self.current.insert(face.family, slot);
                slot
            }
        };
        let glyphs = &mut fonts[slot].glyphs;
        glyphs.push((c, outline));
        let code = (slot, glyphs.len() as u8);
        self.codes.insert(key, code);
        Some(code)
    }
}
impl TextPlan {
    pub fn for_words<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        let mut plan = Self::default();
        let faces = document_faces();
        let mut masks = Coverage::default();
        let mut pool = Subsets::default();
        for s in words {
            let mut codes = Vec::new();
            if !fits_win_ansi(s) {
                let lost = || s.chars().filter(|&c| win_ansi_char(c).is_none()).count();
                if let Some(face) = choose_face(&faces, s, &mut masks) {
                    let mut missing = 0;
                    for ch in s.chars() {
                        let exact = pool.encode(&mut plan.fonts, face, ch);
                        let code = exact.or_else(|| {
                            missing += 1;
                            pool.encode(&mut plan.fonts, face, '?')
                        });
                        if let Some(value) = code {
                            codes.push(value)
                        } else {
                            codes.clear();
                            missing = lost();
                            break;
                        }
                    }
                    plan.missing += missing;
                } else {
                    plan.missing += lost();
                }
            }
            plan.words.push(codes);
        }
        plan
    }
    pub fn encoding(&self, word: usize) -> &[Code] {
        self.words.get(word).map_or(&[], Vec::as_slice)
    }
    pub fn missing(&self) -> usize {
        self.missing
    }
    pub fn advance(&self, font: usize, code: u8) -> f64 {
        let Some(index) = code.checked_sub(1) else { return 0. };
        let Some(f) = self.fonts.get(font) else { return 0. };
        f.glyphs.get(usize::from(index)).map_or(0., |item| item.1.width)
    }
    pub fn advance_of(&self, codes: &[Code]) -> f64 {
        codes.iter().fold(0., |n, &(f, c)| n + self.advance(f, c))
    }
    pub fn registered(&self, codes: &[Code]) -> bool {
        codes.iter().all(|&(i, c)| self.fonts.get(i).is_some_and(|f| !f.name.is_empty() && (1..=f.glyphs.len()).contains(&usize::from(c))))
    }
    #[cfg(test)]
    fn planned_glyphs(&self) -> usize {
        self.fonts.iter().map(|f| f.glyphs.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Face coverage is asked once per (face, character): repeating words cost no new font
    /// lookups.
    #[test]
    fn face_coverage_is_remembered_per_face_and_character() {
        let faces = document_faces();
        let Some(face) = faces.first() else {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            return;
        };
        let mut coverage = Coverage::default();
        let first = (0..50).map(|_| choose_face(&faces, "日本語", &mut coverage)).last().flatten();
        assert!(first.is_some());
        assert!(coverage.lookups <= faces.len() * 3, "{} lookups for 3 characters", coverage.lookups);
        assert_eq!(coverage.has(0, face, '日'), face_has(face.bytes, '日'));
    }

    /// A page's vocabulary: German umlauts are WinAnsi, and a character no bundled face has
    /// (here an emoji) is counted wherever it appears.
    #[test]
    fn win_ansi_words_get_no_encoding_and_count_only_real_losses() {
        let plan = TextPlan::for_words(["Zürcher", "café", "size"]);
        assert!(plan.words.iter().all(Vec::is_empty), "all WinAnsi: no Type3 fonts needed");
        assert!(plan.fonts.is_empty());
        assert_eq!(plan.missing(), 0);
        let none = TextPlan::for_words(["plain text"]);
        assert_eq!(none.missing(), 0);
        // U+1F600 has no WinAnsi code and no glyph in any bundled face (with craft-fonts the
        // JIS faces even cover the snowman): counted, shown as '?'.
        let emoji = TextPlan::for_words(["\u{1f600}!"]);
        assert_eq!(emoji.missing(), 1);
    }

    #[test]
    fn without_craft_fonts_every_non_win_ansi_character_is_reported() {
        if !crate::CRAFT_FONTS.is_empty() {
            eprintln!("built with craft-fonts: the planning tests with faces cover this instead");
            return;
        }
        let plan = TextPlan::for_words(["Привет", "日本", "abc"]);
        assert!(plan.words.iter().all(Vec::is_empty));
        assert!(plan.fonts.is_empty());
        assert_eq!(plan.missing(), 8, "six Cyrillic + two CJK characters, each reported");
    }

    #[test]
    fn encodings_are_aligned_and_total_the_advances() {
        if crate::CRAFT_FONTS.is_empty() {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            assert!(TextPlan::for_words(["日本"]).fonts.is_empty());
            return;
        }
        let plan = TextPlan::for_words(["日本語", "語"]);
        assert_eq!(plan.encoding(0).len(), 3);
        assert_eq!(plan.encoding(1).len(), 1);
        // 語 planned once keeps its code (and font) in both words.
        let (f, c) = plan.encoding(1)[0];
        assert_eq!(plan.encoding(0)[2], (f, c), "the repeated character keeps its code");
        assert!(plan.advance(f, c) > 0.0);
        assert_eq!(plan.advance(f, 0), 0.0, "codes start at 1");
        assert_eq!(plan.encoding(7), &[], "out of range degrades to the WinAnsi path");
        assert!(plan.advance_of(plan.encoding(0)) > plan.advance_of(plan.encoding(1)));
    }

    #[test]
    fn hostile_input_stays_bounded() {
        // Thousands of DISTINCT characters: the covered ones fill fonts up to the caps, the
        // rest are reported substitutions.
        let word: String = (0..4000u32).filter_map(|i| char::from_u32(0x4e00 + i)).collect();
        let plan = TextPlan::for_words([word.as_str()]);
        assert!(plan.planned_glyphs() <= MAX_PLAN_GLYPHS);
        assert!(plan.fonts.iter().all(|f| f.glyphs.len() <= MAX_TYPE3_GLYPHS));
        assert!(plan.missing() > 0, "characters beyond the caps are reported, never silently dropped");
    }

    #[test]
    fn substitution_and_unknown_scripts_come_out_counted() {
        if crate::CRAFT_FONTS.is_empty() {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            return;
        }
        let plan = TextPlan::for_words(["日本\u{1f4a9}語"]);
        // The emoji has no glyph in any bundled face; the kana/kanji do.
        assert_eq!(plan.missing(), 1);
        assert_eq!(plan.encoding(0).len(), 4, "the emoji still has an encoding: the font's ?");
    }
}
