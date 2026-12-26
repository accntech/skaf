//! Combining marks use the base character's shaping run whenever it can render them.

use std::sync::Arc;

use skaf_docs_fonts::{FaceRef, FontDb};
use skaf_docs_model::{CharProps, Document, Paragraph, para_block};

use super::{lay, linear::assert_linear_steps};
use crate::{ParaLayout, Placed, display::DisplayOptions};

const FAMILY: &str = "Source Serif 4";

fn regular() -> FaceRef {
    crate::test_fonts();
    let face = skaf_docs_fonts::word::resolve(FAMILY, false, false).face;
    assert_eq!(face.family, FAMILY);
    face
}

fn specimen(text: &str, complex: bool, small_caps: bool) -> Document {
    let ink = CharProps {
        size: Some(12.),
        font: Some(FAMILY.to_owned()),
        font_cs: Some(FAMILY.to_owned()),
        cs: complex.then_some(true),
        small_caps: small_caps.then_some(true),
        ..Default::default()
    };
    let mut sample = Document::new();
    sample.body = vec![para_block(Paragraph::with_text(text, ink))];
    sample
}

struct Shaped {
    paragraph: Arc<ParaLayout>,
    missing: Vec<char>,
}

impl Shaped {
    fn new(text: &str, complex: bool, small_caps: bool) -> Self {
        let doc = specimen(text, complex, small_caps);
        let layout = lay(&doc);
        let paragraph = layout.pages[0]
            .items
            .iter()
            .find_map(|placed| match placed {
                Placed::Lines { para, .. } => Some(Arc::clone(para)),
                _ => None,
            })
            .unwrap();
        let missing = layout.missing_glyphs(&doc, &DisplayOptions::default(), None).chars.iter().map(|(ch, _)| *ch).collect();
        Self { paragraph, missing }
    }

    fn shape_at(&self, at: usize) -> (u32, &FaceRef, f32) {
        let cluster = self.paragraph.clusters.iter().find(|c| (c.start..c.end).contains(&at)).unwrap();
        let style = &self.paragraph.styles[cluster.style as usize];
        (cluster.style, &style.face, style.size)
    }
}

#[test]
fn fallback_uses_a_face_that_supports_a_complete_cluster() {
    let original = regular();
    let sequence = "x ∞\u{338} y";
    assert!(original.covers('∞') && !original.covers('\u{338}'));
    let got = Shaped::new(sequence, false, false);
    assert!(got.missing.is_empty());
    let main = got.shape_at(2).1;
    assert!(main.covers('∞') && main.covers('\u{338}'));
    assert_eq!(got.shape_at(2 + '∞'.len_utf8()).1.id(), main.id());
    assert_eq!(got.shape_at(0).1.id(), original.id());
    assert_eq!(got.shape_at(sequence.len() - 1).1.id(), original.id());
}

#[test]
fn small_capitals_keep_the_marks_in_the_same_shaping_run() {
    let default = regular();
    let accents = ['\u{301}', '\u{336}'];
    assert!(default.covers('x') && default.covers(accents[0]) && !default.covers(accents[1]));
    let fallback = Shaped::new("x\u{301}\u{336}", false, true);
    let first = fallback.shape_at(0);
    assert!(first.1.covers(accents[1]) && fallback.missing.is_empty());
    for offset in [1, 3] {
        assert_eq!(fallback.shape_at(offset).0, first.0);
        assert_eq!(fallback.shape_at(offset).1.id(), first.1.id());
    }

    let local = Shaped::new("e\u{301} E\u{301}", false, true);
    assert!(default.covers('e') && default.covers('E') && default.covers(accents[0]) && local.missing.is_empty());
    for (base, mark) in [(0, 1), (4, 5)] {
        assert_eq!(local.shape_at(base).0, local.shape_at(mark).0);
        assert_eq!(local.shape_at(mark).1.id(), default.id());
    }
    assert!(local.shape_at(1).2 < local.shape_at(5).2);
}

#[test]
fn a_supported_composition_needs_no_font_fallback() {
    let default = regular();
    assert!(!default.covers('\u{338}') && default.covers('≠'));
    let text = "k =\u{338} z";
    let sample = Shaped::new(text, false, false);
    assert!(sample.missing.is_empty());
    for (offset, _) in text.char_indices() {
        assert_eq!(sample.shape_at(offset).1.id(), default.id());
    }
}

#[test]
fn when_no_face_has_both_characters_only_normal_text_splits_the_cluster() {
    let default = regular();
    let base = 'ǹ';
    let mark = '\u{336}';
    let db = FontDb::global();
    assert!(default.covers(base) && !default.covers(mark));
    assert!(db.fallback_for_run(&[base, mark], default.id(), false, false).is_none());
    assert!(db.fallback_for(mark, default.id()).is_some());
    let text = "ǹ\u{336}";
    for complex in [false, true] {
        let sample = Shaped::new(text, complex, false);
        assert_eq!(sample.shape_at(0).1.id(), default.id());
        let combining = sample.shape_at(base.len_utf8()).1;
        if complex {
            assert_eq!(combining.id(), default.id());
        } else {
            assert!(combining.covers(mark) && sample.missing.is_empty());
        }
    }
}

#[test]
fn one_cluster_with_many_marks_does_not_require_repeated_font_searches() {
    let default = regular();
    assert!(FontDb::global().fallback_for_run(&['ǹ', '\u{336}'], default.id(), false, false).is_none());
    assert_linear_steps(
        "long combining cluster",
        200,
        |size| specimen(&format!("ǹ{}", "\u{336}".repeat(size)), true, false),
        |doc| drop(std::hint::black_box(lay(doc))),
    );
}
