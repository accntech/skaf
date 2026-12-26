//! Automatic East Asian spacing uses properties and metrics at each script boundary.

use std::sync::Arc;

use skaf_docs_model::{
    CharProps, Document, Paragraph, Path, StoryRef,
    interop::THEME_FONTS,
    para::InlineObject,
    props::{Align, ThemeFont},
    section::{DocGrid, DocGridType},
};

use super::{DocLayout, LayoutCache, LayoutOptions, ParaLayout, Placed, lay, layout};
use crate::para::ClKind;

const MIXED: &str = "法院94年A字";
const NO_CJK: &str = "Source Serif 4";

fn first_layout(result: &DocLayout) -> Arc<ParaLayout> {
    result.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(Arc::clone(para)),
            _ => None,
        })
        .unwrap()
}

fn edit(doc: &mut Document) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap()
}

fn change_run(doc: &mut Document, callback: impl Fn(&mut CharProps)) {
    let p = edit(doc);
    p.format(0, p.text.len(), &callback).unwrap();
}

fn hundredths(value: f32) -> f32 {
    (value * 100.).round() / 100.
}

struct Metrics {
    layout: Arc<ParaLayout>,
    gaps: Vec<f32>,
}

impl Metrics {
    fn observe(doc: &Document) -> Self {
        crate::test_fonts();
        let mut without = doc.clone();
        let props = &mut edit(&mut without).props;
        props.auto_space_dn = Some(false);
        props.auto_space_de = Some(false);
        for _ in 0..5 {
            let layout = first_layout(&lay(doc));
            let regular = first_layout(&lay(&without));
            let faces_match = layout
                .clusters
                .iter()
                .map(|cluster| layout.styles[cluster.style as usize].face.id())
                .eq(regular.clusters.iter().map(|cluster| regular.styles[cluster.style as usize].face.id()));
            if faces_match {
                let gaps = layout.clusters.iter().zip(&regular.clusters).map(|(extra, base)| hundredths(extra.adv - base.adv)).collect();
                return Self { layout, gaps };
            }
        }
        panic!("fonts changed during all spacing comparisons");
    }

    fn quarter(&self) -> f32 {
        let style = &self.layout.styles[self.layout.clusters[0].style as usize];
        hundredths(style.size * 0.25)
    }

    fn half_character_at(&self, byte: usize) -> f32 {
        let index = self.layout.clusters.iter().find(|cluster| cluster.start == byte).unwrap().style as usize;
        let style = &self.layout.styles[index];
        hundredths(style.size * (style.face.avg_char_width / style.face.upem) as f32 * 0.5)
    }

    fn mixed(&self) -> [f32; 7] {
        let before = self.quarter();
        [0., before, 0., self.half_character_at(7), before, self.half_character_at(11), 0.]
    }

    fn inline_digits(&self) -> [f32; 5] {
        [0., self.quarter(), 0., self.half_character_at(7), 0.]
    }

    fn has_space(&self) -> bool {
        self.gaps.iter().any(|width| *width > 0.)
    }
}

#[test]
fn the_number_and_latin_switches_affect_only_their_respective_boundaries() {
    let mut document = Document::from_text(MIXED);
    let sample = Metrics::observe(&document);
    let measured = sample.mixed();
    assert!(measured[1] > 0. && measured[3] > 0. && measured[5] > 0.);
    assert_ne!(measured[1], measured[3]);
    assert_eq!(sample.gaps, measured);
    for (numbers, latin, expected) in
        [(Some(false), None, [0., 0., 0., 0., measured[4], measured[5], 0.]), (None, Some(false), [0., measured[1], 0., measured[3], 0., 0., 0.])]
    {
        let format = &mut edit(&mut document).props;
        format.auto_space_dn = numbers;
        format.auto_space_de = latin;
        assert_eq!(Metrics::observe(&document).gaps, expected);
    }
}

#[test]
fn neighboring_runs_use_the_preceding_characters_size_and_face() {
    let mut document = Document::from_text("漢A漢");
    for (span, size) in [(0..3, 20.), (3..4, 12.), (4..7, 20.)] {
        edit(&mut document).format(span.start, span.end, &|chr| chr.size = Some(size)).unwrap();
    }
    let mixed = Metrics::observe(&document);
    let after = mixed.half_character_at(3);
    assert!(after > 0. && after < 5.);
    assert_eq!(mixed.gaps, [5., after, 0.]);
    let widths = ["Source Sans 3", "JetBrains Mono"].map(|family| {
        let mut sample = Document::from_text("漢9漢");
        edit(&mut sample).format(3, 4, &|chr| chr.font = Some(family.into())).unwrap();
        let view = Metrics::observe(&sample);
        let width = view.half_character_at(3);
        assert_eq!(view.gaps, [view.quarter(), width, 0.], "{family}");
        width
    });
    assert_ne!(widths[0], widths[1]);
}

#[test]
fn punctuation_spaces_and_hangul_do_not_gain_automatic_spacing() {
    for text in ["例 a", "5 例", "5、", "、8", "abc 123", "漢한", "한A", "漢%", "（A）"] {
        let sample = Metrics::observe(&Document::from_text(text));
        assert!(sample.gaps.iter().all(|gap| *gap == 0.), "{text}: {:?}", sample.gaps);
    }
}

#[test]
fn an_installed_east_asian_face_without_ideographs_disables_spacing() {
    for (latin, asian) in [(None, NO_CJK), (Some(NO_CJK), NO_CJK), (None, "Uninstalled East Asian Typeface 6591")] {
        let mut document = Document::from_text(MIXED);
        change_run(&mut document, |chr| {
            chr.font = latin.map(str::to_owned);
            chr.font_ea = Some(asian.into());
        });
        let view = Metrics::observe(&document);
        if asian == NO_CJK {
            assert!(view.gaps.iter().all(|gap| *gap == 0.));
        } else {
            assert_eq!(view.gaps, view.mixed());
        }
    }
}

fn theme(doc: &mut Document, record: String) {
    doc.passthrough.insert(THEME_FONTS.into(), Arc::new(record.into_bytes()));
}

#[test]
fn the_east_asian_selection_uses_the_most_specific_style_or_theme_slot() {
    let mut document = Document::from_text(MIXED);
    Arc::make_mut(&mut document.styles).default_chr.font_ea = Some(NO_CJK.into());
    change_run(&mut document, |chr| chr.font_ea_theme = Some(ThemeFont::MinorEastAsia));
    let view = Metrics::observe(&document);
    assert_eq!(view.gaps, view.mixed());
    let mut named_theme = document.clone();
    theme(&mut named_theme, format!("minor\tface\tea\t{NO_CJK}\n"));
    assert!(!Metrics::observe(&named_theme).has_space());
    let mut ansi = document.clone();
    ansi.settings.minor_font = NO_CJK.to_owned();
    change_run(&mut ansi, |chr| chr.font_ea_theme = Some(ThemeFont::MinorHAnsi));
    assert!(!Metrics::observe(&ansi).has_space());
    let mut direct = Document::from_text(MIXED);
    Arc::make_mut(&mut direct.styles).default_chr.font_ea_theme = Some(ThemeFont::MinorEastAsia);
    change_run(&mut direct, |chr| chr.font_ea = Some(NO_CJK.into()));
    assert!(!Metrics::observe(&direct).has_space());
}

fn script_doc(slot: ThemeFont, script: &str) -> Document {
    let mut document = Document::from_text("漢A漢");
    Arc::make_mut(&mut document.styles).default_chr.font_ea = Some("宋体".into());
    document.settings.theme_ea_script = Some(script.into());
    change_run(&mut document, |chr| chr.font_ea_theme = Some(slot));
    document
}

#[test]
fn a_theme_face_has_priority_and_the_script_table_fills_an_empty_face() {
    for script in ["Hans", "Hant", "Jpan", "Hang"] {
        for (scheme, slot) in [("major", ThemeFont::MajorEastAsia), ("minor", ThemeFont::MinorEastAsia)] {
            let mut document = script_doc(slot, script);
            let entry = format!("{scheme}\tscript\t{script}\t{NO_CJK}\n");
            let face = |name: &str| format!("{scheme}\tface\tea\t{name}\n");
            theme(&mut document, face(NO_CJK));
            let baseline = Metrics::observe(&document);
            assert!(!baseline.has_space());
            theme(&mut document, face("") + &entry);
            assert_eq!(Metrics::observe(&document).gaps, baseline.gaps);
            theme(&mut document, entry + &face("Unlisted CJK Family 8749"));
            assert!(Metrics::observe(&document).has_space());
        }
    }
}

#[test]
fn changing_the_theme_language_recomputes_cached_glyph_metrics() {
    let mut document = script_doc(ThemeFont::MinorEastAsia, "Jpan");
    theme(&mut document, format!("minor\tface\tea\t\nminor\tscript\tJpan\t{NO_CJK}\n"));
    let mut cache = LayoutCache::new();
    let preferences = LayoutOptions::default();
    let japan = first_layout(&layout(&document, &mut cache, &preferences));
    document.settings.theme_ea_script = Some("Hans".into());
    let china = first_layout(&layout(&document, &mut cache, &preferences));
    let fresh = first_layout(&lay(&document));
    assert!(!Arc::ptr_eq(&japan, &china));
    assert!(china.clusters.iter().map(|c| hundredths(c.adv)).eq(fresh.clusters.iter().map(|c| hundredths(c.adv))));
    assert!(china.clusters.iter().map(|c| c.adv).sum::<f32>() > japan.clusters.iter().map(|c| c.adv).sum::<f32>());
}

#[test]
fn a_numeric_field_is_spaced_like_the_result_it_displays() {
    let mut document = Document::from_text("漢漢");
    let value =
        InlineObject::Field { instr: "MERGEFIELD value".into(), result: "12".into(), code: false, locked: false, dirty: false, form: String::new() };
    edit(&mut document).insert_object(3, value, &Default::default()).unwrap();
    let rendered = Metrics::observe(&document);
    let index = rendered.layout.clusters.iter().position(|cluster| cluster.start == 3).unwrap();
    assert_eq!(rendered.layout.clusters[index].kind, ClKind::Text);
    assert!(rendered.layout.shown.iter().any(|(cluster, visible, _)| *cluster == index && visible == "12"));
    assert_eq!(rendered.gaps, [rendered.quarter(), rendered.half_character_at(3), 0.]);
}

#[test]
fn exact_character_grid_suppresses_spacing_only_for_a_snapped_paragraph() {
    for kind in [DocGridType::Lines, DocGridType::LinesAndChars, DocGridType::SnapToChars] {
        for snapping in [false, true] {
            let mut document = Document::from_text("法院94年");
            document.last_section.doc_grid = Some(DocGrid { kind, line_pitch: 18., char_space: 0 });
            edit(&mut document).props.snap_to_grid = Some(snapping);
            let view = Metrics::observe(&document);
            if kind == DocGridType::SnapToChars && snapping {
                assert!(!view.has_space());
            } else {
                assert_eq!(view.gaps, view.inline_digits());
            }
        }
    }
}

#[test]
fn automatic_spacing_does_not_fill_the_justified_lines_end_before_a_wrap() {
    let text = "abcdef 1漢漢漢";
    let mut document = Document::from_text(text);
    let view = Metrics::observe(&document);
    let number = view.layout.clusters.iter().position(|cluster| cluster.start == text.find('1').unwrap()).unwrap();
    let line = &view.layout.lines[0];
    assert!(view.gaps[number] > 0.);
    let base = view.layout.clusters[number].adv - view.gaps[number];
    let new_edge = line.xs[number - line.c0] + base + view.gaps[number] * 0.25;
    let format = &mut edit(&mut document).props;
    format.indent_right = Some(line.right - new_edge);
    format.align = Some(Align::Justify);
    let short = first_layout(&lay(&document));
    assert!(short.lines.len() > 1);
    let first = &short.lines[0];
    assert_eq!(first.c1 - 1, number);
    assert!((first.xs[number - first.c0] + base - first.right).abs() < 0.01);
}
