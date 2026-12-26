//! Display numeral policy changes glyph selection and retains model offsets.

use std::ops::Range;
use std::time::{Duration, Instant};

use skaf_docs_model::{Document, Path, StoryRef};

use super::{DocLayout, LayoutCache, LayoutOptions, NumeralMode, Placed, layout};
const ARABIC: NumeralMode = NumeralMode::Arabic;
const CONTEXT: NumeralMode = NumeralMode::Context;
const HINDI: NumeralMode = NumeralMode::Hindi;
const SYSTEM: NumeralMode = NumeralMode::System;

fn page(text: &str, reverse: bool, mode: NumeralMode) -> DocLayout {
    let mut document = Document::from_text(text);
    document.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.bidi = reverse.then_some(true);
    let opts = LayoutOptions { numeral: mode, ..Default::default() };
    layout(&document, &mut LayoutCache::new(), &opts)
}

#[derive(Debug)]
struct Cluster {
    bytes: Range<usize>,
    face: u32,
    glyphs: Vec<u32>,
}

fn observe(text: &str, reverse: bool, mode: NumeralMode) -> Vec<Cluster> {
    let rendered = page(text, reverse, mode);
    let mut placed = rendered.pages.iter().flat_map(|page| &page.items);
    let body = placed
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, .. } => Some(para),
            _ => None,
        })
        .unwrap();
    let first = &body.lines[0];
    body.clusters[first.c0..first.c1]
        .iter()
        .map(|cluster| {
            let bytes = cluster.start..cluster.end;
            assert!(text.get(bytes.clone()).is_some(), "invalid model byte range {bytes:?}");
            let glyphs = body.glyphs[cluster.g0 as usize..cluster.g1 as usize].iter().map(|glyph| glyph.gid).collect();
            Cluster { bytes, face: body.styles[cluster.style as usize].face.id(), glyphs }
        })
        .collect()
}

fn compare(text: &str, rtl: bool, before: NumeralMode, after: NumeralMode) -> (Vec<Cluster>, Vec<Cluster>) {
    // Other tests may add faces to the shared database while this pair is
    // shaping. Retry if the two outputs used different fallback faces.
    for _ in 0..5 {
        let baseline = observe(text, rtl, before);
        let result = observe(text, rtl, after);
        if baseline.iter().map(|cluster| cluster.face).eq(result.iter().map(|cluster| cluster.face)) {
            return (baseline, result);
        }
    }
    panic!("font choices kept changing for {text:?}, {before:?}, {after:?}");
}

fn same_glyphs(text: &str, rtl: bool, before: NumeralMode, after: NumeralMode) {
    let (a, b) = compare(text, rtl, before, after);
    assert!(a.iter().map(|cluster| &cluster.glyphs).eq(b.iter().map(|cluster| &cluster.glyphs)), "{text:?}: {before:?} vs {after:?}");
}

#[test]
fn numeral_preference_names_accept_case_but_reject_extra_characters() {
    for (label, mode) in [("arabic", ARABIC), ("hindi", HINDI), ("context", CONTEXT), ("system", SYSTEM)] {
        assert_eq!(NumeralMode::parse(label), Some(mode));
        assert_eq!(NumeralMode::parse(&label.to_uppercase()), Some(mode));
        assert_eq!(NumeralMode::parse(&format!("{label} ")), None);
    }
    assert_eq!(NumeralMode::parse("Hindi"), Some(HINDI));
    assert_eq!(NumeralMode::parse("western"), None);
    assert_eq!(NumeralMode::parse(""), None);
}

#[test]
fn only_western_digits_are_candidates_for_localization() {
    for (western, local) in ('0'..='9').zip('٠'..='٩') {
        for rtl in [false, true] {
            assert_eq!(HINDI.map(western, rtl), local);
            assert_eq!(ARABIC.map(western, rtl), western);
            assert_eq!(CONTEXT.map(western, rtl), if rtl { local } else { western });
            for mode in [ARABIC, HINDI, CONTEXT] {
                assert_eq!(mode.map(local, rtl), local);
            }
        }
    }
    for character in ['A', 'ب', '.', ' ', '(', '۰', '۹'] {
        for mode in [ARABIC, HINDI, CONTEXT] {
            assert_eq!([mode.map(character, false), mode.map(character, true)], [character; 2]);
        }
    }
}

#[test]
fn system_numerals_come_from_the_explicit_locale() {
    for (expected, locales) in
        [(HINDI, &["ar", "ar-EG", "fa_IR.UTF-8", "ur-PK", "ckb-IQ", "AR-sa"][..]), (ARABIC, &["en-US", "C", "", "tr_TR", "ary"][..])]
    {
        for &tag in locales {
            assert_eq!(SYSTEM.resolve(Some(tag)), expected, "{tag}");
        }
    }
    assert_eq!(SYSTEM.resolve(None), ARABIC);
    for explicit in [ARABIC, HINDI, CONTEXT] {
        assert_eq!(explicit.resolve(Some("ar-EG")), explicit);
    }
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn a_continuous_series_of_numerals_does_not_rescan_its_prefixes() {
    crate::test_fonts();
    let text = "سنة ".to_owned() + &"1 ".repeat(100_000);
    let start = Instant::now();
    assert!(!page(&text, false, CONTEXT).pages.is_empty());
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
    same_glyphs("سنة 1 2 3", false, CONTEXT, HINDI);
}

#[test]
fn glyph_changes_from_hindi_mode_preserve_text_positions() {
    crate::test_fonts();
    let text = "Year 2024!";
    let (before, after) = (observe(text, false, ARABIC), observe(text, false, HINDI));
    assert_eq!(before.len(), after.len());
    assert!(!before.is_empty());
    for (a, b) in before.into_iter().zip(after) {
        assert_eq!(a.bytes, b.bytes);
        let logical = &text[a.bytes];
        if logical.bytes().all(|b| b.is_ascii_digit()) {
            assert_ne!(a.glyphs, b.glyphs);
            assert!(!b.glyphs.is_empty());
        } else {
            assert_eq!(a.glyphs, b.glyphs);
        }
    }
}

#[test]
fn contextual_numerals_follow_the_neighboring_text_direction() {
    crate::test_fonts();
    for (text, rtl, expected) in [("سنة 2024", true, HINDI), ("Year 2024", false, ARABIC), ("Year سنة 2024", false, HINDI), ("عام ٢٠٢٤", true, HINDI)]
    {
        same_glyphs(text, rtl, CONTEXT, expected);
    }
    same_glyphs("عام ٢٠٢٤", true, HINDI, ARABIC);
}

#[test]
fn remapping_display_digits_uses_the_original_utf8_indices() {
    use crate::para::remap_range;

    let input = "a5ب";
    let mapped = "a٥ب";
    let visual: Vec<_> = mapped.char_indices().map(|(index, _)| index).collect();
    let original: Vec<_> = input.char_indices().map(|(index, _)| index).chain([input.len()]).collect();
    for ((a, b), expected) in [((0, 1), (0, 1)), ((1, 3), (1, 2)), ((3, 5), (2, 4)), ((0, 5), (0, 4)), ((99, 200), (4, 4)), ((3, 1), (1, 2))] {
        assert_eq!(remap_range(&visual, &original, input.len(), a, b), expected);
    }
    assert_eq!(remap_range(&[], &[], 0, 0, 0), (0, 0));
}

#[test]
fn the_end_of_ayah_marker_receives_typed_arabic_indic_digits() {
    crate::test_fonts();
    for (ascii, arabic_indic) in ('0'..='9').zip('٠'..='٩') {
        for mode in [NumeralMode::default(), ARABIC, SYSTEM] {
            assert_eq!(mode.map(arabic_indic, false), arabic_indic);
            assert_eq!(mode.map(arabic_indic, true), arabic_indic);
        }
        let typed = format!("\u{06dd}{arabic_indic}");
        let western = format!("\u{06dd}{ascii}");
        let (displayed, hindi) = compare(&typed, true, NumeralMode::default(), HINDI);
        assert!(displayed.iter().map(|cluster| &cluster.glyphs).eq(hindi.iter().map(|cluster| &cluster.glyphs)));
        let control = observe(&western, true, NumeralMode::default());
        assert_ne!(
            displayed.iter().map(|cluster| &cluster.glyphs).collect::<Vec<_>>(),
            control.iter().map(|cluster| &cluster.glyphs).collect::<Vec<_>>()
        );
    }
}
