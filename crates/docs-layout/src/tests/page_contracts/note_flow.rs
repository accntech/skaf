use super::*;
use skaf_docs_model::para::NoteKind;
use skaf_docs_model::section::{NotePos, PageVAlign};
use skaf_docs_model::{CharProps, PartKind};

pub(in crate::tests) fn note_pieces(layout: &DocLayout, id: u32) -> Vec<(usize, usize, usize, f32)> {
    layout
        .pages
        .iter()
        .enumerate()
        .flat_map(|(index, page)| {
            page.items.iter().filter_map(move |item| {
                let Placed::Lines { story: StoryRef(Some(part)), l0, l1, y, .. } = item else { return None };
                (*part == id).then_some((index, *l0, *l1, *y))
            })
        })
        .collect()
}

fn bottom_of(page: &Page, wanted: StoryRef) -> f32 {
    page.items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { story, para, l0, l1, y, .. } if *story == wanted => item_bottom(*y, para, *l0, *l1),
            _ => None,
        })
        .reduce(f32::max)
        .unwrap_or(0.0)
}

fn boundaries(layout: &DocLayout, part: u32) -> (usize, usize) {
    let pieces = note_pieces(layout, part);
    assert!(!pieces.is_empty());
    assert_eq!(pieces[0].1, 0);
    assert!(pieces.windows(2).all(|p| p[0].2 == p[1].1 && p[1].0 == p[0].0 + 1));
    let line_count = layout.pages[pieces[0].0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef(Some(id)), para, .. } if *id == part => Some(para.lines.len()),
            _ => None,
        })
        .unwrap();
    assert_eq!(pieces.iter().map(|p| p.2 - p.1).sum::<usize>(), line_count);
    (pieces[0].0, pieces.last().unwrap().0)
}

#[test]
fn continuing_notes_follow_body_lines_and_precede_new_notes_on_the_next_page() {
    let mut doc = Document::from_text(&"Text in the specimen.\n".repeat(16));
    let first = footnote(&mut doc, &Pos::body(4, 4), &"Additional information that belongs to the first entry. ".repeat(68));
    let next = footnote(&mut doc, &Pos::body(14, 4), "A short explanation for the next entry.");
    let result = lay(&doc);
    let (starts, ends) = boundaries(&result, first);
    assert_eq!(starts, 0);
    assert!(ends >= 1);
    let reference = result.caret(&Pos::body(4, 4)).unwrap();
    assert_eq!(reference.page, 0);
    let second_ref = result.caret(&Pos::body(14, 4)).unwrap().page;
    let second = result.caret(&doc.start_of(StoryRef::part(next))).unwrap();
    assert_eq!((second_ref, second.page), (1, 1));
    for (index, width) in [(0, 144.0), (1, 468.0)] {
        let page = &result.pages[index];
        let foot = note_pieces(&result, first)[index].3;
        let body = bottom_of(page, StoryRef::Body);
        assert!(body <= foot);
        let spans: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Rule { x0, x1, y0, y1, .. } if *y0 > body && y0 == y1 => Some(x1 - x0),
                _ => None,
            })
            .collect();
        assert_eq!(spans, [width]);
        if index == 1 {
            assert!(second.top > foot);
        }
    }
}

fn note_fixture(body_count: usize, repeats: usize, keep_ends: bool, no_space: bool) -> (Document, u32, Pos) {
    let mut doc = Document::from_text(&"Body content.\n".repeat(body_count));
    in_wrap_test_font(&mut doc);
    if no_space {
        for block in &mut doc.body {
            let Block::Text(p) = Arc::make_mut(block) else { unreachable!() };
            p.props.space_after = Some(0.0);
        }
    }
    let mut p = Paragraph::with_text(&"The reference has a long note. ".repeat(repeats), Default::default());
    p.props.widow_control = Some(keep_ends);
    p.props.space_after = Some(0.0);
    let note = doc.add_part(PartKind::Footnote, vec![skaf_docs_model::para_block(p)]);
    let at = Pos::body(body_count - 1, 4);
    let object = InlineObject::NoteRef { kind: NoteKind::Footnote, id: note, custom: String::new() };
    doc.insert_object(&at, object, &Default::default()).unwrap();
    (doc, note, at)
}

#[test]
fn a_split_footnote_respects_both_beneath_text_and_bottom_placement() {
    for below_text in [false, true] {
        for (body, keep_ends) in (11..24).flat_map(|body| [(body, false), (body, true)]) {
            let (mut doc, part, _) = note_fixture(body, 63, keep_ends, false);
            if below_text {
                doc.settings.footnote_pr.pos = Some(NotePos::BeneathText);
            }
            let layout = lay(&doc);
            let (first, last) = boundaries(&layout, part);
            assert_eq!(first, 0);
            assert!(last > first);
            let page = &layout.pages[0];
            if below_text {
                let gap = note_pieces(&layout, part)[0].3 - bottom_of(page, StoryRef::Body);
                assert!((gap - crate::notes::NOTE_SEP).abs() < 0.05, "{body} {gap}");
            } else {
                let bottom = bottom_of(page, StoryRef::part(part));
                assert!((bottom - page.body.bottom()).abs() < 0.05, "{body} {keep_ends} {bottom}");
            }
        }
    }
}

#[test]
fn multi_page_notes_end_above_the_bottom_margin_with_vertical_alignment() {
    for alignment in [PageVAlign::Top, PageVAlign::Center, PageVAlign::Bottom] {
        let (mut doc, note, _) = note_fixture(3, 410, false, false);
        doc.last_section.valign = alignment;
        let result = lay(&doc);
        let (first, end) = boundaries(&result, note);
        assert!(end >= 2);
        for page in &result.pages[first..=end] {
            let absolute_bottom = page.h - doc.last_section.margin_bottom;
            assert!(bottom_of(page, StoryRef::part(note)) <= absolute_bottom + 0.05);
        }
    }
    let mut doc = Document::from_text("Opening");
    let part = footnote(&mut doc, &Pos::body(0, 4), &"This extra information spans several pages. ".repeat(1260));
    let result = lay(&doc);
    let (first, end) = boundaries(&result, part);
    assert_eq!((first, end), (0, result.pages.len() - 1));
    assert!(end >= 2);
}

#[test]
fn footnote_widow_and_orphan_control_keep_two_lines_together() {
    for (test_orphans, lengths) in [(false, 7..33), (true, 20..64)] {
        let mut cases = 0;
        for body in lengths {
            let (doc, id, at) = note_fixture(body, 58, false, test_orphans);
            let untreated = lay(&doc);
            let pieces = note_pieces(&untreated, id);
            if pieces.len() != 2 {
                continue;
            }
            let single = if test_orphans { pieces[0] } else { pieces[1] };
            if single.2 - single.1 != 1 {
                continue;
            }
            cases += 1;
            let (doc, id, _) = note_fixture(body, 58, true, test_orphans);
            let treated = lay(&doc);
            let pieces = note_pieces(&treated, id);
            if test_orphans {
                assert_eq!(pieces[0].0, treated.caret(&at).unwrap().page);
                assert!(pieces[0].2 - pieces[0].1 >= 2);
            } else {
                assert_eq!(pieces[1].2 - pieces[1].1, 2);
            }
        }
        assert!(cases > 0, "the sweep must reach a one-line fragment");
    }
}

#[test]
fn a_short_note_remains_whole_on_its_reference_page() {
    let mut doc = Document::from_text(&"Body entry.\n".repeat(63));
    let at = Pos::body(11, 4);
    let key = footnote(&mut doc, &at, &"Small note with supporting details. ".repeat(3));
    let result = lay(&doc);
    let pieces = note_pieces(&result, key);
    assert_eq!(pieces.len(), 1);
    assert_eq!(pieces[0].0, result.caret(&at).unwrap().page);
}

fn add_comment(doc: &mut Document, story: &str, writer: &str, anchor: Option<(usize, std::ops::Range<usize>)>, parent: Option<u32>) -> u32 {
    let body = skaf_docs_model::para_block(Paragraph::with_text(story, CharProps::default()));
    let part = doc.add_part(PartKind::Comment, vec![body]);
    let id = doc.comments.last_key_value().map_or(0, |(last, _)| last + 1);
    doc.comments.insert(id, skaf_docs_model::Comment { part, author: writer.into(), parent, ..Default::default() });
    if let Some((block, range)) = anchor {
        doc.insert_object(&Pos::body(block, range.end), InlineObject::CommentEnd { id }, &Default::default()).unwrap();
        doc.insert_object(&Pos::body(block, range.start), InlineObject::CommentStart { id }, &Default::default()).unwrap();
    }
    id
}

fn cards(doc: &Document, view: ViewMode) -> DocLayout {
    layout(doc, &mut LayoutCache::new(), &LayoutOptions { view, web_width: 530.0, comment_balloons: true, ..Default::default() })
}

fn card_positions(page: &Page) -> impl Iterator<Item = (f32, f32)> + '_ {
    page.items.iter().filter_map(|item| match item {
        Placed::Lines { story: StoryRef(Some(_)), x, y, .. } => Some((*x, *y)),
        _ => None,
    })
}

#[test]
fn comment_cards_grow_print_width_only_when_the_document_has_anchors() {
    let mut doc = Document::from_text("Preface\nRevenue grew gradually.\nSummary");
    let plain = lay(&doc);
    let none = cards(&doc, ViewMode::Print);
    assert_eq!(none.pages[0].w, plain.pages[0].w);
    assert_eq!(none.pages[0].markup, 0.0);
    let root = add_comment(&mut doc, "Review the totals", "Nora", Some((1, 0..7)), None);
    add_comment(&mut doc, "Totals checked", "Casey", None, Some(root));
    assert_eq!(cards(&doc, ViewMode::Web).pages[0].markup, 0.0);
    let actual = cards(&doc, ViewMode::Print);
    assert_eq!(actual.pages.len(), plain.pages.len());
    let page = &actual.pages[0];
    let width = plain.pages[0].w;
    assert_eq!(page.markup, balloons::MARKUP_AREA);
    assert!((page.w - width - page.markup).abs() < 0.01);
    let entries = card_positions(page).collect::<Vec<_>>();
    assert_eq!(entries.len(), 4);
    assert!(entries.iter().all(|(x, _)| *x > width && *x < page.w));
    assert!(entries.windows(2).all(|p| p[0].1 < p[1].1));
    assert_eq!(lines_of(&plain), lines_of(&actual) - 4);
    let anchor = actual.caret(&Pos::body(1, 1)).unwrap();
    assert!((anchor.top - entries[0].1).abs() < 30.0);
    assert!(page.items.iter().any(|item| matches!(item, Placed::Rule { x0, x1, .. } if (*x0 - anchor.x).abs() < 0.5 && (*x1 - width).abs() < 0.5)));
}

#[test]
fn comment_cards_are_bounded_even_when_reply_links_and_parts_are_invalid() {
    let mut doc = Document::from_text(&"Content under review. ".repeat(22));
    let targets = (0..124)
        .map(|i| {
            add_comment(&mut doc, &"The reviewer points out something in this entry. ".repeat(4), &format!("Reviewer {i}"), Some((0, 0..9)), None)
        })
        .collect::<Vec<_>>();
    let a = add_comment(&mut doc, "Reply A", "A", None, Some(targets[0]));
    let b = add_comment(&mut doc, "Reply B", "B", None, Some(a));
    doc.comments.get_mut(&a).unwrap().parent = Some(b);
    doc.comments.get_mut(&targets[1]).unwrap().parent = Some(targets[1]);
    doc.comments.get_mut(&targets[2]).unwrap().part = 10_000_000;
    let layout = cards(&doc, ViewMode::Print);
    let page = &layout.pages[0];
    assert!(card_positions(page).all(|(_, y)| (0.0..=page.h).contains(&y)));
    assert!(page.items.iter().all(|item| match item {
        Placed::Fill { rect, .. } => rect.y >= 0.0 && rect.bottom() <= page.h + 0.5,
        _ => true,
    }));
}

#[test]
fn custom_separator_and_notice_text_obey_placement_and_do_not_accept_carets() {
    let mut doc = Document::from_text(&"Body entry.\n".repeat(16));
    let note = footnote(&mut doc, &Pos::body(4, 4), &"Details are provided in the report's extended notes. ".repeat(65));
    let separator = |later| {
        let mut p = Paragraph::new();
        p.props.space_after = Some(0.0);
        p.push_object(InlineObject::note_separator(later), &Default::default());
        Some(vec![skaf_docs_model::para_block(p)])
    };
    let mut notice = Paragraph::with_text("More on the next page", Default::default());
    notice.props.space_after = Some(0.0);
    doc.footnote_separators = skaf_docs_model::NoteSeparators {
        separator: separator(false),
        continuation_separator: separator(true),
        continuation_notice: Some(vec![skaf_docs_model::para_block(notice)]),
    };
    let result = lay(&doc);
    let (first, last) = boundaries(&result, note);
    assert_eq!(first, 0);
    assert!(last >= 1);
    for (idx, qty, width) in [(0, 2, 144.0), (1, 1, 468.0)] {
        let page = &result.pages[idx];
        let mut decor = Vec::new();
        let mut rule = Vec::new();
        for item in &page.items {
            match item {
                Placed::Lines { story, y, para, l0, l1, .. } if *story == DECOR_STORY => decor.push((*y, item_bottom(*y, para, *l0, *l1).unwrap())),
                Placed::Rule { x0, x1, y0, y1, .. } if *y0 > 0.0 && y0 == y1 => rule.push(x1 - x0),
                _ => {}
            }
        }
        assert_eq!((decor.len(), rule), (qty, vec![width]));
        if idx == 0 {
            let (top, end) = decor[1];
            assert!((top - bottom_of(page, StoryRef::part(note))).abs() < 0.01);
            assert!(end <= page.body.bottom() + 0.01);
            assert_ne!(result.story_at(0, 80.0, top + 2.0), Some(DECOR_STORY));
        }
    }
}
