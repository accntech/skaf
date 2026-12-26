use super::*;

use skaf_docs_model::NoteSeparators;
use skaf_docs_model::section::{NotePos, NoteProps, SectionProps, SectionStart};

fn closes_section(doc: &mut Document, block: usize, section: SectionProps) {
    doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().section = Some(Box::new(section));
}

fn numbered_pages(first: Option<u32>, start: SectionStart, restart: Option<u32>, duplex: bool) -> Vec<(usize, u32, bool)> {
    let mut doc = Document::from_text("Opening\nContents");
    closes_section(&mut doc, 0, SectionProps { page_num_start: first, ..Default::default() });
    doc.last_section.start = start;
    doc.last_section.page_num_start = restart;
    doc.settings.even_odd_headers = duplex;
    lay(&doc).pages.iter().map(|page| (page.section, page.number, page.items.is_empty())).collect()
}

#[test]
fn section_restart_page_numbers_follow_the_requested_side_and_header_mode() {
    crate::test_fonts();
    let odd_filler = &[(0, 1, false), (0, 2, true), (1, 3, false)];
    let right = &[(0, 1, false), (1, 1, false)];
    let left = &[(0, 1, false), (1, 2, false)];
    let right_after_filler = &[(0, 1, false), (0, 2, true), (1, 1, false)];
    let odd = &[(0, 1, false), (1, 3, false)];
    let combinations: [(SectionStart, Option<u32>, bool, &[(usize, u32, bool)]); 9] = [
        (SectionStart::OddPage, None, false, odd_filler),
        (SectionStart::EvenPage, None, false, left),
        (SectionStart::OddPage, Some(1), false, right),
        (SectionStart::OddPage, Some(2), false, odd),
        (SectionStart::OddPage, Some(1), true, right_after_filler),
        (SectionStart::NextPage, Some(1), true, right_after_filler),
        (SectionStart::NextPage, Some(2), true, left),
        (SectionStart::NextPage, Some(1), false, right),
        (SectionStart::NextPage, None, true, left),
    ];
    for (start, restart, duplex, expected) in combinations {
        assert_eq!(numbered_pages(None, start, restart, duplex), expected, "{start:?}/{restart:?}/{duplex}");
    }
}

#[test]
fn parity_of_a_restart_uses_the_preceding_displayed_page_number() {
    crate::test_fonts();
    let combinations: [(u32, u32, SectionStart, bool, &[(usize, u32, bool)]); 8] = [
        (0, 1, SectionStart::NextPage, true, &[(0, 0, false), (1, 1, false)]),
        (0, 3, SectionStart::NextPage, true, &[(0, 0, false), (1, 3, false)]),
        (0, 2, SectionStart::NextPage, true, &[(0, 0, false), (0, 1, true), (1, 2, false)]),
        (0, 2, SectionStart::NextPage, false, &[(0, 0, false), (1, 2, false)]),
        (1, 3, SectionStart::NextPage, true, &[(0, 1, false), (0, 2, true), (1, 3, false)]),
        (1, 3, SectionStart::NextPage, false, &[(0, 1, false), (1, 3, false)]),
        (0, 2, SectionStart::OddPage, true, &[(0, 0, false), (1, 3, false)]),
        (0, 1, SectionStart::EvenPage, true, &[(0, 0, false), (0, 1, true), (1, 2, false)]),
    ];
    for (first, restart, start, duplex, expected) in combinations {
        assert_eq!(numbered_pages(Some(first), start, Some(restart), duplex), expected, "{first}/{restart}/{start:?}/{duplex}");
    }
}

fn new_margin(doc: &mut Document, start: SectionStart) {
    doc.last_section.start = start;
    doc.last_section.margin_left = 144.0;
    doc.last_section.margin_right = 36.0;
}

fn note_items(page: &Page, id: u32) -> impl Iterator<Item = &Placed> {
    page.items.iter().filter(move |item| matches!(item, Placed::Lines { story: StoryRef(Some(part)), .. } if *part == id))
}

#[test]
fn an_outgoing_footnote_uses_its_section_margin_at_every_hard_section_break() {
    for start in [SectionStart::NextPage, SectionStart::EvenPage, SectionStart::OddPage] {
        let mut doc = Document::from_text("Opening reference\nContinuation");
        let id = footnote(&mut doc, &Pos::body(0, 5), "The note text.");
        closes_section(&mut doc, 0, SectionProps::default());
        new_margin(&mut doc, start);
        let view = lay(&doc);
        assert!(view.pages.len() >= 2, "{start:?}");
        let item = view.pages.iter().find_map(|page| note_items(page, id).next()).unwrap();
        let Placed::Lines { x, .. } = item else { unreachable!() };
        assert!((x - 72.0).abs() < 0.01, "{start:?}: {x}");
    }
}

const LONG_NOTE: &str = "Recorded by the harbour survey team. ";

fn separator(continuation: bool) -> skaf_docs_model::Blocks {
    let mut paragraph = Paragraph::new();
    paragraph.props.space_after = Some(0.0);
    paragraph.insert_object(0, InlineObject::note_separator(continuation), &Default::default()).unwrap();
    vec![skaf_docs_model::para_block(paragraph)]
}

fn horizontal_rules(page: &Page) -> Vec<(f32, f32)> {
    page.items
        .iter()
        .filter_map(|item| match item {
            Placed::Rule { x0, x1, y0, y1, .. } if y0 == y1 => Some((*x0, x1 - x0)),
            _ => None,
        })
        .collect()
}

#[test]
fn continuation_on_a_filler_page_keeps_the_outgoing_margin_and_separator() {
    for start in [SectionStart::OddPage, SectionStart::EvenPage] {
        for custom in [false, true] {
            let prefix = usize::from(start == SectionStart::EvenPage);
            let mut doc = Document::from_text(if prefix == 0 { "Opening reference\nContinuation" } else { "Intro\nOpening reference\nContinuation" });
            if prefix == 1 {
                doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(true);
            }
            closes_section(&mut doc, prefix, SectionProps::default());
            new_margin(&mut doc, start);
            let outgoing = footnote(&mut doc, &Pos::body(prefix, 5), &LONG_NOTE.repeat(200));
            let following = custom.then(|| {
                doc.footnote_separators =
                    NoteSeparators { separator: Some(separator(false)), continuation_separator: Some(separator(true)), continuation_notice: None };
                footnote(&mut doc, &Pos::body(prefix + 1, 0), &"For the second survey we used a different vessel. ".repeat(200))
            });
            let view = lay(&doc);
            let filler = prefix + 1;
            let next = filler + 1;
            let page = &view.pages[filler];
            assert_eq!(page.section, 0);
            assert_eq!((view.pages[next].section, view.pages[next].body.x), (1, 144.0));
            if let Some(id) = following {
                let pieces = note_pieces(&view, id);
                assert_eq!(pieces[0].0, next);
                let continued = pieces.iter().find(|piece| piece.0 > next).unwrap().0;
                assert!(horizontal_rules(&view.pages[continued]).iter().any(|(_, width)| (width - 432.0).abs() < 0.01));
            }
            let mut fragments = 0;
            for item in note_items(page, outgoing) {
                let Placed::Lines { x, para, l0, l1, .. } = item else { unreachable!() };
                fragments += 1;
                assert!((x - 72.0).abs() < 0.01);
                for line in &para.lines[*l0..*l1] {
                    assert!((line.c0..line.c1).filter_map(|index| line.cl_right(index)).all(|edge| x + edge <= 540.01));
                }
            }
            assert!(fragments > 0, "{start:?}/{custom}");
            let rules = horizontal_rules(page);
            assert!(matches!(rules.as_slice(), [(x,w)] if (x - 72.0).abs() < 0.01 && (w - 468.0).abs() < 0.01), "{rules:?}");
        }
    }
}

#[test]
fn filler_notes_keep_the_outgoing_placement_rule_and_later_notes_resume_the_new_rule() {
    let mut doc = Document::from_text("Opening reference\nContinuation");
    let outgoing = footnote(&mut doc, &Pos::body(0, 5), &LONG_NOTE.repeat(100));
    let new_note = footnote(&mut doc, &Pos::body(1, 0), "Short note.");
    closes_section(
        &mut doc,
        0,
        SectionProps { footnote_pr: NoteProps { pos: Some(NotePos::BeneathText), ..Default::default() }, ..Default::default() },
    );
    new_margin(&mut doc, SectionStart::OddPage);
    let view = lay(&doc);
    let original = note_pieces(&view, outgoing);
    assert_eq!(original.len(), 2);
    assert_eq!(original[1].0, 1);
    assert!(original[1].3 < 200.0);
    let following = note_pieces(&view, new_note);
    assert_eq!(following.len(), 1);
    assert_eq!(following[0].0, 2);
    assert!(following[0].3 > 400.0);
}

fn field(instruction: &str) -> InlineObject {
    InlineObject::Field { instr: instruction.into(), result: String::new(), locked: false, dirty: false, code: false, form: String::new() }
}

#[test]
fn fields_in_a_filler_page_separator_report_the_outgoing_sections_number_and_page_count() {
    let mut doc = Document::from_text(&format!("Opening reference\n{}", "The new survey covers the gulf. ".repeat(450)));
    footnote(&mut doc, &Pos::body(0, 5), &LONG_NOTE.repeat(100));
    closes_section(&mut doc, 0, SectionProps::default());
    doc.last_section.start = SectionStart::OddPage;
    let mut separator = Paragraph::new();
    separator.props.space_after = Some(0.0);
    for instruction in ["SECTIONPAGES", "SECTION"] {
        separator.insert_object(0, field(instruction), &Default::default()).unwrap();
    }
    doc.footnote_separators = NoteSeparators { continuation_separator: Some(vec![skaf_docs_model::para_block(separator)]), ..Default::default() };
    let view = lay(&doc);
    let page = &view.pages[1];
    assert_eq!(page.section, 0);
    let sequence: String = flat(display::page_display(&doc, page, &Default::default()))
        .into_iter()
        .filter_map(|draw| match draw {
            display::Draw::Glyphs { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(sequence.starts_with("12"), "{sequence:?}");
}

#[test]
fn a_paragraph_mark_clears_glyphs_that_run_opposite_the_paragraph_direction() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start שלום\nשלום end");
    let position = Pos::body(1, 0);
    doc.format_paragraphs(&position, &position, &|props| props.bidi = Some(true)).unwrap();
    let view = lay(&doc);
    let page = &view.pages[0];
    let ends: Vec<_> = page
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { x, para, .. } => {
                let line = &para.lines[0];
                let edge = (line.c0..line.c1).filter_map(|i| Some((line.cl_left(i)? + x, line.cl_right(i)? + x)));
                Some(edge.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), (left, right)| (lo.min(left), hi.max(right))))
            }
            _ => None,
        })
        .collect();
    let marks: Vec<_> = display::page_display(&doc, page, &display::DisplayOptions { marks: true, ..Default::default() })
        .into_iter()
        .filter_map(|draw| match draw {
            display::Draw::Mark { ch: '¶', x, size, .. } => Some((x, size)),
            _ => None,
        })
        .collect();
    assert_eq!((ends.len(), marks.len()), (2, 2));
    assert!(marks[0].0 >= ends[0].1);
    assert!(marks[1].0 + marks[1].1 * 0.5 <= ends[1].0);
}

fn page_break_filler(lines: usize, spacing: skaf_docs_model::props::LineSpacing, tail: &[&str], calibrated: bool) -> Document {
    let chars = if calibrated {
        skaf_docs_model::CharProps { font: Some("Source Sans 3".into()), size: Some(12.0), ..Default::default() }
    } else {
        Default::default()
    };
    let mut doc = Document::new();
    doc.body.clear();
    let lines = (0..lines).map(|index| format!("Line {index}")).chain(tail.iter().map(|text| (*text).to_owned()));
    for line in lines {
        let mut para = Paragraph::with_text(&line, chars.clone());
        if calibrated {
            para.mark = chars.clone();
        }
        para.props.line_spacing = Some(spacing);
        para.props.space_before = Some(0.0);
        para.props.space_after = Some(0.0);
        doc.body.push(skaf_docs_model::para_block(para));
    }
    doc
}

#[test]
fn a_full_page_ends_at_a_page_break_that_prefixes_text_on_the_next_page() {
    crate::test_fonts();
    let doc = page_break_filler(27, skaf_docs_model::props::LineSpacing::fixed(24.0), &["\u{000c}Next page"], false);
    let view = lay(&doc);
    assert_eq!(view.pages.len(), 2);
    assert!(view.pages[1].items.iter().any(|piece| matches!(piece,Placed::Lines { path,.. } if path.0==[27])));
}

#[test]
fn a_break_only_paragraph_requires_room_for_its_mark_even_with_extra_leading() {
    use skaf_docs_model::props::LineSpacing::Multiple;
    let pitch = |doc: &Document| {
        let view = lay(doc);
        view.caret(&Pos::body(1, 0)).unwrap().top - view.caret(&Pos::body(0, 0)).unwrap().top
    };
    let single = pitch(&page_break_filler(20, Multiple(1.0), &[], true));
    let only = ["\u{000c}", "After"];
    let before = ["\u{000c}After"];
    for (spacing, room, suffix, expected) in [
        (skaf_docs_model::props::LineSpacing::fixed(24.0), 10.0, only.as_slice(), 3),
        (skaf_docs_model::props::LineSpacing::fixed(24.0), 10.0, before.as_slice(), 2),
        (Multiple(2.0), single - 0.2, only.as_slice(), 3),
        (Multiple(2.0), single + 0.2, only.as_slice(), 2),
        (Multiple(2.0), 2.0 * single + 0.2, only.as_slice(), 2),
        (Multiple(2.0), single - 0.2, before.as_slice(), 2),
    ] {
        let mut doc = page_break_filler(20, spacing, suffix, true);
        let step = pitch(&doc);
        doc.last_section.margin_bottom = doc.last_section.page_h - doc.last_section.margin_top - 20.0 * step - room;
        assert_eq!(lay(&doc).pages.len(), expected, "{spacing:?}/{room}/{suffix:?}");
    }
}
