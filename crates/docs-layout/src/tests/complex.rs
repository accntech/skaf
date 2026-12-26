//! Script boundaries and substitution for text with combining and reordered glyphs.

use skaf_docs_fonts::{FaceRef, FontDb};
use skaf_docs_model::{
    CharProps, Document, Paragraph, Pos, StoryRef,
    cluster::{is_cluster_boundary, myanmar_breaks},
    para_block,
    props::{Align, Ligatures},
};

use super::{DocLayout, ParaLayout, Placed, lay};

const BURMESE: &str = "မြန်မာစာ";
const THAI: &str = "[D] น้ำ ค่ำ ปั้น ฝั่ง ปู่ ๑๒๓๔๕๖๗๘๙๐ ฿1,250.50";
const LATIN_ALT: &str = "Source Sans 3";
const THAI_FACE: &str = "TH Sarabun New";
const MIXED_THAI: &str = "Hello สวัสดี";

fn paragraph_layout(document: &DocLayout) -> &ParaLayout {
    document
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, path, .. } if path.0 == [0] => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

fn document(paragraph: Paragraph) -> Document {
    let mut document = Document::new();
    document.body = vec![para_block(paragraph)];
    document
}

fn cluster_face(para: &ParaLayout, index: usize) -> &FaceRef {
    &para.styles[para.clusters[index].style as usize].face
}

fn face(name: &str) -> FaceRef {
    skaf_docs_fonts::word::resolve(name, false, false).face
}

#[test]
fn justification_spreads_extra_space_only_between_whole_aksara_stacks() {
    crate::test_fonts();
    for stack in ["\u{1b13}\u{1b44}\u{1b13}", "\u{a98f}\u{a9c0}\u{a98f}", "\u{11f12}\u{11f42}\u{11f12}"] {
        let pair = stack.repeat(2);
        for separation in ["", " "] {
            let line_text = format!("{pair}{separation}{pair}");
            let mut block = Paragraph::with_text(&format!("{line_text}\n{pair}"), Default::default());
            block.format(0, stack.len() / 3, &|properties| properties.bold = Some(true)).unwrap();
            block.props.align = Some(Align::Justify);
            let view = lay(&document(block));
            let layout = paragraph_layout(&view);
            let first = &layout.lines[0];
            assert!((layout.x_of(0, line_text.len()).unwrap() - first.right).abs() < 0.05);
            let mut widths = Vec::new();
            for (index, cluster) in layout.clusters.iter().enumerate().take(first.c1).skip(first.c0) {
                let gain = first.cl_right(index).unwrap() - first.cl_left(index).unwrap() - cluster.adv;
                if gain > 0.05 {
                    assert!(is_cluster_boundary(&line_text, cluster.end), "split cluster at {}", cluster.end);
                    widths.push(gain);
                }
            }
            assert!(widths.len() >= 3);
            assert!(widths.iter().all(|width| (width - widths[0]).abs() < 0.05));
            assert!(*layout.lines[1].xs.last().unwrap() < first.right);
        }
    }
}

#[test]
fn an_early_space_does_not_prevent_long_aksara_text_from_filling_the_line() {
    crate::test_fonts();
    for chunk in ["\u{1b13}\u{1b36}", "\u{a98f}\u{a9b6}", "\u{11f12}\u{11f36}"] {
        let prefix = chunk.len() + 1;
        let text = format!("{chunk} {}", chunk.repeat(200));
        let mut paragraph = Paragraph::with_text(&text, Default::default());
        paragraph.props.align = Some(Align::Justify);
        let layout = lay(&document(paragraph));
        let lines = &paragraph_layout(&layout).lines;
        assert!(lines.len() > 1 && lines[0].stop > prefix);
        assert!(lines[1..].iter().all(|line| (line.start - prefix).is_multiple_of(chunk.len())));
    }
}

#[test]
fn myanmar_vowels_and_khmer_subscripts_do_not_create_extra_caret_positions() {
    crate::test_fonts();
    for (sample, starts) in
        [(BURMESE, [0, 6, 12, 18]), ("\u{1019}\u{1039}\u{1018}\u{102c} \u{1781}\u{17d2}\u{1798}\u{17c2}\u{179a}", [0, 12, 13, 25])]
    {
        let laid = lay(&Document::from_text(sample));
        let line = paragraph_layout(&laid);
        assert!(line.clusters.iter().map(|cluster| cluster.start).eq(starts));
        if sample == BURMESE {
            let carets = line.line_offsets(0);
            assert!(!carets.contains(&15) && !carets.contains(&21));
        }
    }
}

#[test]
fn a_long_myanmar_paragraph_wraps_only_on_allowed_syllable_boundaries() {
    crate::test_fonts();
    let sample = BURMESE.repeat(80);
    let permitted = myanmar_breaks(&sample);
    let laid = lay(&Document::from_text(&sample));
    let layout = paragraph_layout(&laid);
    assert!(layout.lines.len() > 1);
    assert!(layout.lines[0].c1 - layout.lines[0].c0 > 10);
    for cluster in &layout.clusters {
        assert_eq!(cluster.break_after, permitted.contains(&cluster.end), "boundary {}", cluster.end);
    }
    assert!(layout.clusters.iter().any(|cluster| cluster.end == 12 && cluster.break_after));
    assert!(!layout.clusters.iter().any(|cluster| cluster.end == 6 && cluster.break_after));
    for line in &layout.lines[1..] {
        assert!(permitted.contains(&layout.clusters[line.c0].start));
    }
}

fn installed_myanmar() -> Option<FaceRef> {
    crate::test_fonts();
    let reference = FontDb::global().fallback_for('က', 0)?;
    let font = FaceRef::of(&reference);
    font.has_layout_tables().then_some(font)
}

#[test]
fn open_type_reorders_the_myanmar_pre_vowel_without_splitting_its_cluster() {
    let Some(font) = installed_myanmar() else { return };
    let verse = "ကေ";
    let shaped = |text| skaf_docs_fonts::shape(&font, text, &[], |ch| ch);
    let glyphs = shaped(verse);
    assert_eq!(glyphs.len(), 2);
    assert_eq!(glyphs[1].gid, font.glyph_for('က'));
    assert!(glyphs.iter().all(|glyph| glyph.cluster == 0));
    if font.covers('H') {
        let mixed = shaped("Hi ကေ");
        assert!(mixed.iter().filter(|glyph| glyph.cluster >= 3).map(|glyph| glyph.gid).eq(glyphs.iter().map(|glyph| glyph.gid)));
    }
}

#[test]
fn a_myanmar_word_in_a_latin_document_uses_one_regular_script_font() {
    if installed_myanmar().is_none() {
        return;
    }
    let laid = lay(&Document::from_text(BURMESE));
    let line = paragraph_layout(&laid);
    let family = cluster_face(line, 0);
    assert!(family.has_layout_tables() && !family.italic && (family.weight - 400.).abs() <= 100.);
    assert!(line.clusters.iter().enumerate().all(|(i, _)| cluster_face(line, i).id() == family.id()));
    assert!(line.glyphs.iter().all(|glyph| glyph.gid != 0));
    assert!(laid.caret(&Pos::body(0, 6)).unwrap().x > laid.caret(&Pos::body(0, 0)).unwrap().x);
}

fn thai_available() -> bool {
    crate::test_fonts();
    FontDb::global().fallback_for('น', 0).is_some()
}

fn mixed_face_available() -> bool {
    crate::test_fonts();
    let candidate = face(THAI_FACE);
    THAI.chars().filter(|c| !c.is_whitespace()).all(|c| candidate.covers(c))
}

fn styled(text: &str, build: impl FnOnce(&mut Document, &mut CharProps)) -> Document {
    let mut document = Document::new();
    let mut ink = CharProps { size: Some(16.), ..Default::default() };
    build(&mut document, &mut ink);
    document.body = vec![para_block(Paragraph::with_text(text, ink))];
    document
}

fn family_runs(doc: &Document) -> Vec<(usize, FaceRef)> {
    let laid = lay(doc);
    let para = paragraph_layout(&laid);
    para.clusters.iter().enumerate().map(|(i, cluster)| (cluster.start, cluster_face(para, i).clone())).collect()
}

fn use_one_thai_font(doc: &Document) {
    let values = family_runs(doc);
    let first = &values.first().unwrap().1;
    assert!(values.iter().all(|(_, face)| face.id() == first.id()), "{values:?}");
    for ch in ['น', 'D', '1', '฿'] {
        assert!(first.covers(ch), "{} missing {ch}", first.family);
    }
}

#[test]
fn a_missing_thai_family_can_move_the_whole_run_to_a_mixed_script_substitute() {
    if !mixed_face_available() {
        return;
    }
    for requested in [THAI_FACE, "Angsana New", "TH Niramit AS"] {
        if !FontDb::global().has_family(requested) {
            use_one_thai_font(&styled(THAI, |_, ink| ink.font = Some(requested.into())));
        }
    }
}

#[test]
fn font_alternates_do_not_make_a_substituted_thai_run_split_into_two_fonts() {
    if !thai_available() {
        return;
    }
    let fallback = face(LATIN_ALT);
    assert!(!fallback.covers('น'));
    let with_alternate = |text, name: &str| {
        styled(text, |d, ink| {
            d.settings.font_alt_names.push((name.into(), LATIN_ALT.into()));
            ink.font = Some(name.into());
        })
    };
    if mixed_face_available() {
        for name in [THAI_FACE, "Angsana New"] {
            if !FontDb::global().has_family(name) {
                use_one_thai_font(&with_alternate(THAI, name));
                assert!(family_runs(&with_alternate("Lanterns 1,250", name)).iter().all(|(_, font)| font.id() == fallback.id()));
            }
        }
    }
    let runs = family_runs(&with_alternate(MIXED_THAI, "Unlisted Latin Family 2702"));
    assert!(runs.iter().filter(|(at, _)| *at < 5).all(|(_, font)| font.id() == fallback.id()));
    assert!(runs.iter().any(|(at, font)| *at >= 6 && font.id() != fallback.id()));
}

#[test]
fn choosing_an_entire_run_fallback_requires_a_substituted_thai_family() {
    if !mixed_face_available() {
        return;
    }
    let latin = face(LATIN_ALT);
    let substitute =
        |name, changed, primary, run| crate::para::thai_run_face_in(skaf_docs_fonts::FontDb::global(), name, changed, &primary, run, false, false);
    let all = substitute(THAI_FACE, true, latin.clone(), THAI).unwrap();
    assert_ne!(all.id(), latin.id());
    assert!(THAI.chars().filter(|c| !c.is_whitespace()).all(|c| all.covers(c)));
    assert!(substitute("Calibri", true, latin.clone(), THAI).is_none());
    assert!(substitute(THAI_FACE, false, latin.clone(), THAI).is_none());
    assert!(substitute(THAI_FACE, true, all, THAI).is_none());
    assert!(substitute(THAI_FACE, true, latin, "abc ☃").is_none());
}

#[test]
fn a_latin_family_keeps_its_latin_glyphs_beside_southeast_asian_text() {
    if !thai_available() {
        return;
    }
    for family in [Some("Unlisted Latin Family 1549"), Some("Aptos"), None] {
        let expected = face(family.unwrap_or(skaf_docs_model::styles::BODY_FONT));
        let variants = [MIXED_THAI, "Hello မြန်မာ"];
        for sample in variants {
            if sample.ends_with("မြန်မာ") && installed_myanmar().is_none() {
                continue;
            }
            let runs = family_runs(&styled(sample, |_, ink| ink.font = family.map(str::to_owned)));
            let leading: Vec<_> = runs.iter().filter(|(offset, _)| *offset < 5).collect();
            assert_eq!(leading.len(), 5);
            assert!(leading.iter().all(|(_, family)| family.id() == expected.id()));
            assert!(runs.iter().any(|(at, family)| *at >= 6 && family.id() != expected.id()));
        }
    }
    let family = face(LATIN_ALT);
    let installed = family_runs(&styled(THAI, |_, ink| ink.font = Some(LATIN_ALT.into())));
    assert_eq!(installed[0].1.id(), family.id());
    assert!(installed.iter().any(|(_, font)| font.id() != family.id() && font.covers('น')));
}

#[test]
fn an_explicit_complex_font_and_a_roman_classification_choose_the_expected_faces() {
    if thai_available() {
        let latin = "Unlisted Latin Family 1549";
        let doc = styled(THAI, |_, props| {
            props.font = Some(latin.into());
            props.font_cs = Some(THAI_FACE.into());
            props.size = None;
        });
        let families = family_runs(&doc);
        assert_eq!(families[0].1.id(), face(latin).id());
        assert!(families.iter().any(|(_, font)| font.id() == face(THAI_FACE).id()));
    }
    if !FontDb::global().has_family(THAI_FACE) {
        let observe = |roman| {
            let d = styled("น้ำ Thai", |doc, props| {
                props.font = Some(THAI_FACE.into());
                props.size = None;
                if roman {
                    doc.settings.roman_fonts.push(THAI_FACE.into());
                }
            });
            family_runs(&d).last().unwrap().1.id()
        };
        assert_ne!(observe(true), face("Cambria").id());
        assert_eq!(observe(true), observe(false));
    }
}

#[test]
fn khmer_shaping_is_independent_of_optional_ligatures() {
    let sample = "ស៊ើបអង្កេត ផ្តន្ទាទោស";
    let result = |ligatures| {
        let given = styled(sample, |_, props| {
            props.font = Some("Khmer OS Siemreap".into());
            props.size = Some(12.);
            props.ligatures = ligatures;
        });
        let laid = lay(&given);
        paragraph_layout(&laid).glyphs.iter().map(|glyph| glyph.gid).collect::<Vec<_>>()
    };
    let enable = Ligatures { historical: true, discretional: true, ..Default::default() };
    let base = result(None);
    assert_eq!(result(Some(enable)), base);
    assert_eq!(result(Ligatures::from_ooxml("none")), base);
}

#[test]
fn complex_script_uses_the_named_script_fallback_and_not_a_latin_alias() {
    crate::test_fonts();
    let requested = "Courier Foo 7064";
    let d = styled("Hello", |_, props| {
        props.size = None;
        props.cs = Some(true);
        props.font_cs = Some(requested.into());
    });
    let expected = skaf_docs_fonts::word::resolve(requested, false, false).face;
    let latin = skaf_docs_fonts::word::resolve("Courier New", false, false).face;
    assert!(expected.covers('H') && expected.id() != latin.id());
    assert!(family_runs(&d).iter().all(|(_, chosen)| chosen.id() == expected.id()));
}
