//! Strict export reports characters whose shaped glyph is absent.

use std::sync::Arc;

use skaf_docs_fonts::{FontDb, word};
use skaf_docs_metafile::{Font, HAlign, Text, VAlign};
use skaf_docs_model::{
    Block, Document, Paragraph, PartKind, Path, Pos, Rgb, StoryRef, Table,
    graphic::{Graphic, GraphicItem, GraphicKind, TextAlign},
    math::{Math, parse_linear},
    para::InlineObject,
    para_block,
};

use super::{footnote, lay, page_float, text_box_at};
use crate::{
    MAX_MISSING_GLYPHS, MissingGlyphs,
    display::{DisplayOptions, Draw, page_display},
};

fn unavailable(count: usize) -> Vec<char> {
    crate::test_fonts();
    let fonts = FontDb::global();
    let default = word::resolve(&Document::default().settings.minor_font, false, false).face;
    let mut result = Vec::with_capacity(count);
    for scalar in 0x40000u32..0x4fff0 {
        let Some(ch) = char::from_u32(scalar) else { continue };
        if default.covers(ch) || fonts.fallback_styled(ch, default.id(), false, false).is_some() || fonts.fallback_for(ch, default.id()).is_some() {
            continue;
        }
        result.push(ch);
        if result.len() == count {
            return result;
        }
    }
    panic!("the installed fonts left only {} uncovered characters", result.len());
}

fn report(doc: &Document) -> MissingGlyphs {
    lay(doc).missing_glyphs(doc, &DisplayOptions::default(), None)
}

fn insert_chart(doc: &mut Document, label: &str) {
    let label = GraphicItem::Text {
        text: label.into(),
        align: TextAlign::Center,
        color: Rgb::BLACK,
        rect: [0., 100., 216., 20.],
        size: 10.,
        font: None,
        angle: 0.,
        bold: false,
    };
    let drawing = Graphic { kind: GraphicKind::Chart, items: vec![label], ..Default::default() };
    doc.insert_object(
        &Pos::body(0, 0),
        InlineObject::Graphic { graphic: Arc::new(drawing), w: 216., h: 144., alt: String::new(), float: Default::default() },
        &Default::default(),
    )
    .unwrap();
}

fn insert_math(doc: &mut Document, typed: &str) {
    let para = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    let math = Math { nodes: parse_linear(typed), ..Default::default() };
    para.push_object(InlineObject::Equation { math, display: false, linear: typed.into() }, &Default::default());
}

#[test]
fn ordinary_text_reports_no_missing_glyphs_but_counts_real_occurrences() {
    assert!(report(&Document::from_text("Ordinary text and punctuation.")).is_empty());
    let ch = unavailable(1)[0];
    let typed = Document::from_text(&format!("{ch} a {ch}{ch}"));
    assert_eq!(report(&typed), MissingGlyphs::from_listed(vec![(ch, 3)]));
}

#[test]
fn missing_characters_in_auxiliary_stories_are_included() -> Result<(), &'static str> {
    let cases = [PartKind::Header, PartKind::Footer, PartKind::Footnote, PartKind::TextBox];
    let ch = unavailable(1)[0];
    for (kind, samples) in cases.into_iter().zip([2, 1, 1, 3]) {
        let mut doc = Document::from_text("Body text.");
        let body = format!("Mark {}", ch.to_string().repeat(samples));
        match kind {
            PartKind::Header | PartKind::Footer => {
                let id = doc.add_part(kind, vec![para_block(Paragraph::with_text(&body, Default::default()))]);
                if kind == PartKind::Header {
                    doc.last_section.headers.default = Some(id);
                } else {
                    doc.last_section.footers.default = Some(id);
                }
            }
            PartKind::Footnote => {
                footnote(&mut doc, &Pos::body(0, 4), &body);
            }
            PartKind::TextBox => {
                text_box_at(&mut doc, &Pos::body(0, 0), &body, 120., 40., page_float(300., 300.));
            }
            _ => return Err("unsupported story in missing character fixture"),
        }
        assert_eq!(report(&doc).chars, [(ch, samples as u64)], "{kind:?}");
    }
    Ok(())
}

#[test]
fn glyphs_are_checked_in_table_cells_charts_and_math() {
    let ch = unavailable(1)[0];
    let mut table_doc = Document::from_text("Table");
    let mut table = Table::new(1, 2, 300.);
    table.rows[0].cells[1].blocks = vec![para_block(Paragraph::with_text(&format!("Cell {ch}"), Default::default()))];
    table_doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();

    let mut chart_doc = Document::from_text("Chart");
    insert_chart(&mut chart_doc, &format!("A{ch}B{ch}"));
    let mut equation = Document::from_text("Formula ");
    insert_math(&mut equation, &format!("x+{ch}"));
    for (sample, occurrences) in [(table_doc, 1), (chart_doc, 2), (equation, 1)] {
        assert_eq!(report(&sample).chars, [(ch, occurrences)]);
    }
}

fn glyph_runs(doc: &Document) -> Vec<(String, usize, usize)> {
    let laid = lay(doc);
    let commands = page_display(doc, &laid.pages[0], &DisplayOptions::default());
    let mut pending: Vec<_> = commands.iter().collect();
    let mut observed = Vec::new();
    while let Some(command) = pending.pop() {
        match command {
            Draw::Glyphs { text, ranges, glyphs, .. } if !text.is_empty() => {
                for range in ranges {
                    assert!(text.get(range.clone()).is_some(), "{text:?}, {range:?}");
                }
                observed.push((text.clone(), glyphs.len(), ranges.len()));
            }
            Draw::Figure { draws, .. } | Draw::Clip { items: draws, .. } | Draw::Rotated { items: draws, .. } => pending.extend(draws.iter()),
            _ => {}
        }
    }
    observed
}

#[test]
fn chart_and_equation_runs_map_their_glyphs_back_to_unicode_characters() {
    let mut chart = Document::from_text("Chart");
    insert_chart(&mut chart, "Revenue");
    assert!(glyph_runs(&chart).iter().any(|(text, glyphs, ranges)| text == "Revenue" && glyphs == ranges));
    let mut expression = Document::from_text("Formula: ");
    insert_math(&mut expression, "x+ab");
    let items = glyph_runs(&expression);
    assert!(items.iter().any(|(text, glyphs, _)| (text.contains('\u{1d44e}') || text == "ab") && *glyphs == 2));
    assert!(items.iter().all(|(_, glyphs, ranges)| glyphs == ranges));
}

#[test]
fn joiners_variation_selectors_and_other_nonprinting_controls_are_filtered() {
    let controls = "a\u{200d}b\u{200c}c\u{fe0f}d\u{fe0e}e\u{ad}f\u{200e}g\u{2028}h\ti";
    assert!(report(&Document::from_text(controls)).is_empty());
    let emoji = report(&Document::from_text("👩‍💻 ❤️ 👍🏽"));
    assert!(emoji.chars.iter().all(|(c, _)| !matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{fe0e}')));
    let ch = unavailable(1)[0];
    assert_eq!(report(&Document::from_text(&format!("{ch}\u{fe0f}"))).chars, [(ch, 1)]);
}

#[test]
fn a_sorted_summary_reports_its_cap_without_losing_the_total() {
    let inputs = unavailable(MAX_MISSING_GLYPHS + 44);
    for extra in [0, 44] {
        let limit = MAX_MISSING_GLYPHS + extra;
        let typed: String = inputs[..limit].iter().rev().collect();
        let failures = report(&Document::from_text(&typed));
        assert_eq!(failures.truncated, extra != 0);
        assert_eq!(failures.total, limit);
        assert_eq!(failures.chars.len(), MAX_MISSING_GLYPHS);
        assert!(failures.chars.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }
}

#[test]
fn a_page_range_restricts_which_missing_glyphs_are_reported() {
    let chars = unavailable(2);
    let (first, last) = (chars[0], chars[1]);
    let doc = Document::from_text(&format!("first {first}\n{}last {last}", "page content\n".repeat(150)));
    let layout = lay(&doc);
    let end = layout.pages.len() - 1;
    assert_ne!(end, 0);
    let select = |range| layout.missing_glyphs(&doc, &DisplayOptions::default(), range);
    assert_eq!(select(None).chars, [(first, 1), (last, 1)]);
    assert_eq!(select(Some(0..=0)).chars, [(first, 1)]);
    assert_eq!(select(Some(end..=end)).chars, [(last, 1)]);
    let reverse = std::ops::RangeInclusive::new(1, 0);
    assert!(select(Some(reverse)).is_empty());
    assert!(select(Some(end + 1..=end + 9)).is_empty());
}

fn metafile_run(height: f32, advances: Vec<f32>) -> Text {
    Text {
        dx: advances,
        transform: [1., 0., 0., 1., 0., 0.],
        text: "ab".into(),
        h_align: HAlign::Left,
        v_align: VAlign::Baseline,
        font: Font { family: "Arial".into(), metrics: [height, 0.], ..Default::default() },
        background: Some([255; 4]),
        color: [0, 0, 0, 255],
        clip: None,
        clips: Vec::new(),
        region: None,
    }
}

const METAFILE_GLYPHS: [(usize, f64, f64, f64); 2] = [(0, 500., 0., 0.), (1, 500., 0., 0.)];

#[test]
fn metafile_font_height_can_specify_the_default_cell_an_em_or_an_explicit_cell() {
    for (height, expected) in [(0., 16. / 1.2), (-10., 10.), (24., 20.)] {
        let glyphs = crate::layout_metafile_text(&metafile_run(height, Vec::new()), 1000., 900., 300., &METAFILE_GLYPHS).unwrap();
        assert!((glyphs.vertical.em - expected).abs() < 1e-9);
    }
}

#[test]
fn metafile_dashes_are_converted_to_output_pixels_and_stay_bounded() {
    let pixel = 0.5;
    let dashes = |length: &[f32], cosmetic, path| crate::metafile_dashes(length, cosmetic, pixel, path);
    assert_eq!(dashes(&[0.75, 0.25], true, 100.), Some(vec![1.5, 0.5]));
    assert_eq!(dashes(&[3., 1.], false, 100.), Some(vec![3., 1.]));
    for (length, path) in [([0.2, 0.2], 100.), ([1., 1.], 1e6), ([1., -1.], 100.), ([0., 0.], 100.)] {
        assert_eq!(dashes(&length, false, path), None);
    }
}

#[test]
fn metafile_background_extents_follow_backtracking_pen_positions() {
    let text = metafile_run(-10., vec![50., -40.]);
    let layout = crate::layout_metafile_text(&text, 1000., 800., 200., &METAFILE_GLYPHS).unwrap();
    assert_eq!(layout.cell, [0., -8., 50., 2.]);
}

#[test]
fn invalid_negative_crop_sides_do_not_extend_the_visible_picture() {
    assert_eq!(crate::crop_sides([-0.5, 0.25, f32::NAN, 1.5]), [0., 0.25, 0., 1.5]);
    assert_eq!(crate::crop_window([-0.5, 0., 0., 0.]), [0., 0., 1., 1.]);
}
