//! Continuous section balancing keeps short paragraph fragments together
//! when the selected Word compatibility mode allows it.
use std::sync::Arc;

use skaf_docs_model::{
    Block, CharProps, Document, Paragraph, PartKind, Pos, StoryRef,
    para::{Anchor, Float, InlineObject, LINE_BREAK, NoteKind, ShapeKind, Wrap},
    para_block,
    props::LineSpacing,
    section::{SectionProps, SectionStart},
};

use crate::{DocLayout, LayoutCache, LayoutOptions, Placed, layout};

const LINE_HEIGHT: f32 = 14.;

#[derive(Clone, Copy, Debug, Default)]
enum Keep {
    #[default]
    Neither,
    Lines,
    Next,
}

#[derive(Clone, Copy, Debug)]
enum Lead {
    /// Lines before the subject, relative to the capacity of a full page.
    PageEnd(i32),
    /// Start a fresh multicolumn section below these single-column lines.
    SamePage { above: usize, inside: usize },
}

#[derive(Clone, Copy, Debug)]
struct Scenario {
    columns: u32,
    preceding: Lead,
    lines: usize,
    keep: Keep,
    compatibility: u32,
    closing_break: bool,
    next: bool,
    wrap: Option<Wrap>,
    footnote: bool,
    height_in_lines: Option<u32>,
}

impl Scenario {
    fn at(columns: u32, preceding: Lead, lines: usize) -> Self {
        Self {
            columns,
            preceding,
            lines,
            keep: Keep::Neither,
            compatibility: 15,
            closing_break: true,
            next: false,
            wrap: None,
            footnote: false,
            height_in_lines: None,
        }
    }

    fn paged(columns: u32, offset: i32, lines: usize) -> Self {
        Self::at(columns, Lead::PageEnd(offset), lines)
    }
}

fn paragraph(text: &str, rule: Keep) -> Paragraph {
    let face = CharProps { font: Some("Source Sans 3".into()), size: Some(12.), ..CharProps::default() };
    let mut p = Paragraph::with_text(text, face);
    p.props.line_spacing = Some(LineSpacing::fixed(LINE_HEIGHT));
    p.props.space_before = Some(0.);
    p.props.space_after = Some(0.);
    match rule {
        Keep::Neither => {}
        Keep::Lines => p.props.keep_lines = Some(true),
        Keep::Next => p.props.keep_next = Some(true),
    }
    p
}

fn narrative(text: &str) -> Arc<Block> {
    para_block(paragraph(text, Keep::Neither))
}

fn close_section(properties: SectionProps) -> Arc<Block> {
    let mut mark = paragraph("", Keep::Neither);
    mark.section = Some(Box::new(properties));
    para_block(mark)
}

struct Fixture {
    doc: Document,
    subject: usize,
    following: Option<usize>,
    offsets: Vec<usize>,
    column_starts: Vec<f32>,
}

fn fixture(input: Scenario) -> Fixture {
    crate::test_fonts();
    let mut doc = Document::new();
    doc.settings.compat_mode = Some(input.compatibility);
    let mut geometry = SectionProps { start: SectionStart::Continuous, ..SectionProps::default() };
    geometry.columns.count = input.columns;
    if let Some(height) = input.height_in_lines {
        geometry.page_h = geometry.margin_top + geometry.margin_bottom + LINE_HEIGHT * height as f32 + 0.5;
        doc.last_section.page_h = geometry.page_h;
    }

    let mut body = Vec::new();
    let training = match input.preceding {
        Lead::PageEnd(offset) => {
            let room = geometry.page_h - geometry.margin_top - geometry.margin_bottom;
            let per_column = (room / LINE_HEIGHT).floor() as i32;
            (per_column * input.columns as i32 + offset).max(0) as usize
        }
        Lead::SamePage { above, inside } => {
            body.extend((0..above).map(|i| narrative(&format!("Intro {i}"))));
            body.push(close_section(SectionProps { start: SectionStart::Continuous, ..SectionProps::default() }));
            inside
        }
    };
    body.extend((0..training).map(|i| narrative(&format!("Filler {i}"))));
    let mut subject_text = String::new();
    let mut offsets = Vec::new();
    for n in 0..input.lines {
        if n != 0 {
            subject_text.push(LINE_BREAK);
        }
        offsets.push(subject_text.len());
        subject_text.push_str(&format!("P{}", n + 1));
    }
    let subject = body.len();
    body.push(para_block(paragraph(&subject_text, input.keep)));
    let following = (input.next || input.wrap.is_some()).then(|| {
        body.push(narrative("Q1"));
        body.len() - 1
    });
    let column_starts = geometry.column_boxes().iter().map(|&(x, _)| geometry.margin_left + geometry.gutter + x).collect();
    if input.closing_break {
        body.push(close_section(geometry));
        body.push(narrative("After"));
        doc.last_section.start = SectionStart::Continuous;
    } else {
        doc.last_section.columns.count = input.columns;
    }
    doc.body = body;
    if let Some((wrap, next)) = input.wrap.zip(following) {
        let box_width = if wrap == Wrap::TopAndBottom { 100. } else { 60. };
        let shape = InlineObject::Shape {
            kind: ShapeKind::Rectangle,
            w: box_width,
            h: 28.,
            story: None,
            fill: None,
            stroke: None,
            stroke_width: 1.,
            float: Float { wrap, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Float::default() },
            effects: Default::default(),
            extra: Default::default(),
            freeform: None,
        };
        doc.insert_object(&Pos::body(next, 0), shape, &CharProps::default()).unwrap();
    }
    if input.footnote {
        let id = doc.add_part(PartKind::Footnote, vec![narrative("Note")]);
        let reference = InlineObject::NoteRef { kind: NoteKind::Footnote, id, custom: String::new() };
        doc.insert_object(&Pos::body(subject, subject_text.len()), reference, &CharProps::default()).unwrap();
    }
    Fixture { doc, subject, following, offsets, column_starts }
}

fn place(fixture: &Fixture) -> DocLayout {
    layout(&fixture.doc, &mut LayoutCache::new(), &LayoutOptions::default())
}

fn assert_columns(input: Scenario, dropped: usize, expected: &[usize], next: Option<usize>, pages: Option<usize>) {
    let target = fixture(input);
    let plan = place(&target);
    let col = |block, offset| {
        let caret = plan.caret(&Pos::body(block, offset)).unwrap_or_else(|| panic!("missing caret {block}:{offset} for {input:?}"));
        target.column_starts.partition_point(|&left| left <= caret.x + 1.).checked_sub(1).expect("caret reaches the first column")
    };
    let got = target.offsets[dropped..].iter().map(|&off| col(target.subject, off)).collect::<Vec<_>>();
    assert_eq!(got, expected, "{input:?}");
    if let Some(wanted) = next {
        assert_eq!(target.following.map(|block| col(block, 0)), Some(wanted), "{input:?}");
    }
    if let Some(count) = pages {
        assert_eq!(plan.pages.len(), count, "{input:?}");
    }
}

#[test]
fn column_assignment_of_continued_paragraphs() {
    // Each subject starts with three lines on the first sheet. The assignment
    // describes only the tail on the following sheet.
    let tails: &[(usize, &[usize], Option<usize>)] =
        &[(5, &[0, 0], Some(2)), (6, &[0, 0, 0], None), (7, &[0, 0, 1, 1], None), (8, &[0, 0, 0, 1, 1], None)];
    for columns in [2, 3] {
        for &(lines, assignment, sheets) in tails {
            assert_columns(Scenario::paged(columns, -3, lines), 3, assignment, None, sheets);
        }
        let with_next = Scenario { next: true, ..Scenario::paged(columns, -3, 5) };
        assert_columns(with_next, 3, &[0, 0], Some(1), None);
    }
    assert_columns(Scenario::paged(3, -3, 9), 3, &[0, 0, 1, 1, 2, 2], None, None);
}

#[test]
fn a_short_paragraph_stays_together_when_balancing_would_leave_one_line() {
    let cases: &[(i32, &[usize], Option<usize>)] = &[(0, &[0, 0], None), (0, &[0, 0, 0], None), (0, &[0, 0, 1, 1], None), (1, &[1, 1, 1], Some(2))];
    for columns in [2, 3] {
        for &(preceding, assignment, sheets) in cases {
            assert_columns(Scenario::paged(columns, preceding, assignment.len()), 0, assignment, None, sheets);
        }
    }
}

#[test]
fn footnotes_and_following_floats_preserve_short_balanced_groups() {
    for columns in [2, 3] {
        let cases = [(-3, 5, 3), (-3, 6, 3), (0, 2, 0), (0, 3, 0)];
        for (preceding, lines, skipped) in cases {
            let input = Scenario::paged(columns, preceding, lines);
            let whole_tail = &[0; 3][..lines - skipped];
            assert_columns(Scenario { footnote: true, ..input }, skipped, whole_tail, None, None);
            if matches!((preceding, lines), (-3, 5) | (0, 3)) {
                for mode in [Wrap::Square, Wrap::TopAndBottom] {
                    let wrapped = Scenario { wrap: Some(mode), ..input };
                    assert_columns(wrapped, skipped, whole_tail, Some(1), None);
                }
            }
        }
    }
}

#[test]
fn continuous_sections_fill_only_the_columns_their_lines_need() {
    // These sections follow two lines outside the multicolumn area. The first
    // paragraph in that area may also use a line before the subject starts.
    let cases: &[(u32, usize, &[usize])] = &[
        (3, 0, &[0, 0]),
        (3, 0, &[0, 0, 0]),
        (3, 0, &[0, 0, 1, 1]),
        (3, 0, &[0, 0, 0, 1, 1]),
        (3, 0, &[0, 0, 1, 1, 2, 2]),
        (2, 0, &[0, 0, 0]),
        (2, 0, &[0, 0, 0, 1, 1]),
        (2, 0, &[0, 0, 0, 1, 1, 1]),
        (3, 1, &[1, 1, 1]),
        (3, 1, &[1, 1, 2, 2]),
        (3, 1, &[0, 0, 1, 1, 1]),
        (2, 1, &[0, 0, 1, 1]),
        (2, 1, &[0, 0, 0, 1, 1, 1]),
    ];
    for &(columns, inside, assignment) in cases {
        let lead = Lead::SamePage { above: 2, inside };
        assert_columns(Scenario::at(columns, lead, assignment.len()), 0, assignment, None, None);
    }
}

#[test]
fn keep_flags_apply_to_balancing_as_well_as_page_breaks() {
    for columns in [2, 3] {
        for (preceding, lines) in [(0, 3), (-3, 5), (-3, 6)] {
            let keep = Scenario { keep: Keep::Lines, ..Scenario::paged(columns, preceding, lines) };
            assert_columns(keep, 0, &[0; 6][..lines], None, None);
        }
        let linked = Scenario { keep: Keep::Next, next: true, ..Scenario::paged(columns, 0, 3) };
        assert_columns(linked, 0, &[0, 0, 0], Some(0), None);
    }
}

#[test]
fn compatibility_and_explicit_section_boundaries_control_when_to_balance() {
    for columns in [2, 3] {
        let input = Scenario::paged(columns, -3, 5);
        let no_balance = Scenario { closing_break: false, ..input };
        let older_mode = Scenario { compatibility: 14, ..input };
        assert_columns(no_balance, 3, &[0, 0], None, None);
        assert_columns(older_mode, 3, &[0, 1], None, None);
    }
}

#[test]
fn a_page_too_short_for_the_strict_rules_is_laid_out_as_in_mode_14() {
    let dims = |compatibility| {
        let small = Scenario { height_in_lines: Some(2), compatibility, ..Scenario::paged(2, 0, 3) };
        let result = place(&fixture(small));
        let count = result
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                Placed::Lines { story: StoryRef::Body, l0, l1, .. } => Some(l1 - l0),
                _ => None,
            })
            .sum::<usize>();
        (result.pages.len(), count)
    };
    let legacy = dims(14);
    assert!(legacy.1 >= 4);
    assert_eq!(dims(15), legacy);
}
