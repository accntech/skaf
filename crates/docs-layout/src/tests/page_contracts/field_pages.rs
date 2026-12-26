use super::*;
use skaf_docs_model::{
    PartKind,
    math::{Math, parse_linear},
    para::{NoteKind, OBJ, PAGE_BREAK},
};
use std::{collections::BTreeMap, ops::Range};

fn page_field() -> InlineObject {
    InlineObject::Field { instr: "PAGE".into(), result: String::new(), locked: false, dirty: false, code: false, form: String::new() }
}

fn numbered_pages(before: usize, operands: impl IntoIterator<Item = impl AsRef<str>>) -> Document {
    let mut doc = Document::new();
    let mut blocks = Vec::new();
    for index in 0..before {
        let mut opening = Paragraph::with_text(&format!("Archive page {}", index + 1), Default::default());
        opening.props.page_break_before = Some(index > 0);
        blocks.push(skaf_docs_model::para_block(opening));
    }
    let mut main = Paragraph::new();
    for operand in operands {
        main.push_text(operand.as_ref(), &Default::default());
        main.push_object(page_field(), &Default::default());
    }
    main.props.page_break_before = Some(before > 0);
    blocks.push(skaf_docs_model::para_block(main));
    doc.body = blocks;
    doc
}

fn section_on_page(items: &[Placed], story: StoryRef, block: u32) -> impl Iterator<Item = (&ParaLayout, &[crate::para::Line])> {
    items.iter().filter_map(move |item| {
        let Placed::Lines { story: kind, path, para, l0, l1, .. } = item else { return None };
        if *kind != story || path.0 != [block] {
            return None;
        }
        let slice = para.lines.get(*l0..*l1)?;
        (!slice.is_empty()).then_some((para.as_ref(), slice))
    })
}

fn placed_values<'a>(p: &'a ParaLayout, drawn: &[crate::para::Line]) -> impl Iterator<Item = &'a str> {
    let clusters = drawn[0].c0..drawn[drawn.len() - 1].c1;
    p.shown.iter().filter(move |(position, _, _)| clusters.contains(position)).map(|(_, shown, _)| shown.as_str())
}

pub(in crate::tests) fn shown_and_ranges(view: &DocLayout, block: u32) -> (Vec<Vec<String>>, Vec<Range<usize>>) {
    let mut ranges = Vec::new();
    let results = view
        .pages
        .iter()
        .map(|page| {
            section_on_page(&page.items, StoryRef::Body, block)
                .flat_map(|(layout, lines)| {
                    ranges.push(lines[0].start..lines[lines.len() - 1].stop);
                    placed_values(layout, lines).map(str::to_owned)
                })
                .collect()
        })
        .collect();
    (results, ranges)
}

pub(in crate::tests) fn assert_contiguous(spans: &[Range<usize>], text_len: usize) {
    assert_eq!(spans.first().map(|span| span.start), Some(0));
    for [a, b] in spans.array_windows() {
        assert_eq!(a.end, b.start, "gap or double placement {a:?} and {b:?}");
    }
    assert_eq!(spans.last().map(|span| span.end), Some(text_len));
}

#[test]
fn fields_match_the_page_after_explicit_and_natural_paragraph_splits() {
    crate::test_fonts();
    for manual in [true, false] {
        let trail = if manual { format!("{PAGE_BREAK} Continued: ") } else { "Map coordinates and surface elevations. ".repeat(280) };
        let doc = numbered_pages(0, ["Survey reference: ", &trail]);
        let placed = lay(&doc);
        let (values, byte_ranges) = shown_and_ranges(&placed, 0);
        if manual {
            assert_eq!(placed.pages.len(), 2);
            assert_eq!(values, [vec!["1".to_owned()], vec!["2".to_owned()]]);
        } else {
            assert!(placed.pages.len() >= 2);
            assert_eq!(values[0], ["1"]);
            assert_eq!(values.last().unwrap(), &[placed.pages.len().to_string()]);
            assert_contiguous(&byte_ranges, doc.body[0].as_para().unwrap().len());
        }
    }
}

#[test]
fn wider_page_ten_results_do_not_duplicate_fields_or_overflow_lines() {
    crate::test_fonts();
    let doc = numbered_pages(8, (1..=925).map(|item| format!(" parcel{item} ")));
    let placed = lay(&doc);
    assert!(placed.pages.len() >= 10);
    let (values, byte_ranges) = shown_and_ranges(&placed, 8);
    assert_contiguous(&byte_ranges, doc.body[8].as_para().unwrap().len());
    for page in 8..values.len() {
        let entry = &values[page];
        let name = (page + 1).to_string();
        assert!(!entry.is_empty());
        assert!(entry.iter().all(|shown| *shown == name));
        for (_, lines) in section_on_page(&placed.pages[page].items, StoryRef::Body, 8) {
            assert!(
                lines.iter().all(|line| {
                    let penultimate = line.xs.len().checked_sub(2).and_then(|i| line.xs.get(i)).copied().unwrap_or(0.);
                    penultimate <= line.right + 0.5
                }),
                "overflow on page {name}"
            );
        }
    }
    assert_eq!(values.iter().map(Vec::len).sum::<usize>(), 925);
}

#[test]
fn body_and_footnote_fields_each_follow_their_own_placed_fragments() {
    crate::test_fonts();
    let mut doc = numbered_pages(0, ["Start ", &"Field notes and mapped points. ".repeat(160), " Finish"]);
    let mut note = Paragraph::with_text("See note on page ", Default::default());
    note.push_object(page_field(), &Default::default());
    let id = doc.add_part(PartKind::Footnote, vec![skaf_docs_model::para_block(note)]);
    doc.insert_object(&doc.end_of(StoryRef::Body), InlineObject::NoteRef { kind: NoteKind::Footnote, id, custom: "*".into() }, &Default::default())
        .unwrap();
    let layout = lay(&doc);
    assert_eq!(layout.pages.len(), 2);
    let (values, _) = shown_and_ranges(&layout, 0);
    assert_eq!(values[0].first().map(String::as_str), Some("1"));
    assert!(!values[1].is_empty());
    assert!(
        values
            .iter()
            .enumerate()
            .all(|(page, results)| results.iter().filter(|text| text.as_str() != "*").all(|text| *text == (page + 1).to_string()))
    );
    let in_note: Vec<_> = layout
        .pages
        .iter()
        .enumerate()
        .flat_map(|(page, content)| {
            section_on_page(&content.items, StoryRef::part(id), 0)
                .chain(section_on_page(&content.footer, StoryRef::part(id), 0))
                .flat_map(move |(para, lines)| placed_values(para, lines).filter(|shown| *shown != "*").map(move |shown| (page, shown)))
        })
        .collect();
    assert_eq!(in_note, [(1, "2")]);
}

pub(in crate::tests) fn equation_numbers(view: &DocLayout) -> Vec<String> {
    let mut final_layouts = BTreeMap::new();
    for item in view.pages.iter().flat_map(|page| &page.items) {
        if let Placed::Lines { story: StoryRef::Body, path, para, .. } = item
            && let [key] = path.0.as_slice()
        {
            final_layouts.insert(*key, para.as_ref());
        }
    }
    final_layouts
        .values()
        .flat_map(|para| {
            para.maths.iter().filter_map(|(_, math)| {
                let runs: String = math
                    .items
                    .iter()
                    .filter_map(|part| if let crate::math::MItem::Glyphs { text, .. } = part { Some(text.as_str()) } else { None })
                    .collect();
                let (_, number) = runs.rsplit_once('(')?;
                Some(format!("({number}"))
            })
        })
        .collect()
}

fn equation(source: &str, display: bool) -> InlineObject {
    InlineObject::Equation { linear: source.into(), math: Math { nodes: parse_linear(source), ..Default::default() }, display }
}

#[test]
fn inline_equation_selection_spans_its_formula_and_the_placed_line() {
    let prefix = "Offset ";
    let mut doc = Document::from_text(&format!("{prefix} and following text."));
    let left = prefix.len();
    doc.insert_object(&Pos::body(0, left), equation("t=(p+q)/r", false), &Default::default()).unwrap();
    let plan = lay(&doc);
    let before = plan.caret(&Pos::body(0, left - 1)).unwrap();
    let after = plan.caret(&Pos::body(0, left + OBJ.len_utf8())).unwrap();
    let bounds = plan.equation_box(&Pos::body(0, left), 0).unwrap();
    assert!((before.x - bounds.x).abs() > 0.1);
    assert!((bounds.x + bounds.math.width - after.x).abs() < 0.5);
    assert!(bounds.top <= bounds.base - bounds.math.ascent && bounds.bottom >= bounds.base + bounds.math.descent);
    assert!((bounds.top - after.top).abs() < 0.5 && bounds.bottom >= after.top + after.height);
    assert!(plan.equation_box(&Pos::body(0, left - 1), 0).is_none());
}

#[test]
fn rebreaking_page_number_fields_does_not_consume_another_equation_number() {
    crate::test_fonts();
    let mut doc = Document::from_text("Beginning\n\n\n");
    doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(true);
    let long = "Footpath markers and water levels. ".repeat(380);
    let middle = doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap();
    middle.push_text(&long, &Default::default());
    middle.push_object(page_field(), &Default::default());
    for (row, formula) in [(1, "p=q#"), (2, "v=w#"), (3, "s=t#")] {
        doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().push_object(equation(formula, true), &Default::default());
    }
    let placed = lay(&doc);
    assert!(placed.pages.len() >= 3);
    assert_eq!(equation_numbers(&placed), ["(1)", "(2)", "(3)"]);
}
