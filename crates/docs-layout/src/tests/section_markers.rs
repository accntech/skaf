use super::*;
use skaf_docs_model::{
    ListKind, SectionProps,
    props::{LineSpacing, NumRef},
    section::{NotePos, NoteProps},
};

#[test]
fn a_section_closer_on_a_full_page_does_not_consume_a_page() {
    crate::test_fonts();
    let numbered_rows = (1..=200).map(|index| format!("Ledger {index}")).collect::<Vec<_>>();
    let full = lay(&Document::from_text(&numbered_rows.join("\n")));
    let limit = full.pages[0].items.iter().filter(|item| matches!(item, Placed::Lines { .. })).count();
    let source = format!("{}\n\nAppendix", numbered_rows[..limit].join("\n"));
    for (section, expected_pages) in [(true, 2), (false, 3)] {
        let mut doc = Document::from_text(&source);
        if section {
            doc.para_mut(StoryRef::Body, &Path::top(limit)).unwrap().section = Some(Box::new(SectionProps::default()));
        } else {
            para_props(&mut doc, limit + 1).page_break_before = Some(true);
        }
        assert_eq!(lay(&doc).pages.len(), expected_pages, "{section}");
    }
}

struct FilledPage {
    doc: Document,
    note: u32,
    closer: usize,
}

fn filled_page(spacer: f32, list: bool, section: bool, beneath: bool) -> FilledPage {
    let mut source = String::from("Opening\nSpacer\nFreight");
    if list {
        source.push_str("\nDispatch");
    }
    let closer = if list { 4 } else { 3 };
    if section {
        source.push('\n');
    }
    source.push_str("\nAnnex");
    let mut doc = Document::from_text(&source);
    doc.last_section.page_w = 595.3;
    doc.last_section.page_h = 841.9;
    doc.last_section.margin_left = 56.7;
    doc.last_section.margin_right = 56.7;
    doc.last_section.margin_top = 56.7;
    doc.last_section.margin_bottom = 56.7;
    if beneath {
        doc.settings.footnote_pr = NoteProps { pos: Some(NotePos::BeneathText), ..Default::default() };
    }

    let styles = Arc::make_mut(&mut doc.styles);
    styles.default_chr.font = Some("Arial".into());
    styles.default_chr.size = Some(11.);
    styles.default_para.line_spacing = Some(LineSpacing::Multiple(259.0 / 240.0));
    styles.default_para.space_after = Some(8.);
    let stretch = para_props(&mut doc, 1);
    stretch.space_before = Some(spacer);
    stretch.space_after = Some(0.);
    if list {
        let list = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
        for row in 2..closer {
            para_props(&mut doc, row).numbering = Some(NumRef::new(list, 0));
        }
    }
    if section {
        let settings = doc.last_section.clone();
        doc.para_mut(StoryRef::Body, &Path::top(closer)).unwrap().section = Some(Box::new(settings));
    } else {
        para_props(&mut doc, closer).page_break_before = Some(true);
    }
    let note = footnote(&mut doc, &Pos::body(0, "Opening".len()), "Source");
    let props = &mut doc.para_mut(StoryRef::part(note), &Path::top(0)).unwrap().props;
    props.space_after = Some(0.);
    props.line_spacing = Some(LineSpacing::Multiple(1.));
    FilledPage { doc, note, closer }
}

fn closing_space(layout: &DocLayout, fixture: &FilledPage) -> Option<f32> {
    let (closer, _) = para_pieces(layout, fixture.closer);
    let note = note_pieces(layout, fixture.note);
    match (closer.first(), note.first()) {
        (Some(&(0, _, _, end)), Some(&(0, _, _, start))) => Some(start - NOTE_SEP - end),
        _ => None,
    }
}

#[test]
fn a_closing_section_mark_does_not_move_notes_at_the_page_bottom_or_beneath_text() {
    crate::test_fonts();
    for list in [false, true] {
        let mut cramped = 0;
        for points in 400..=700 {
            let spacer = points as f32;
            let marked = filled_page(spacer, list, true, false);
            let visible = lay(&marked.doc);
            let regular = filled_page(spacer, list, false, false);
            assert_eq!(note_pieces(&visible, marked.note), note_pieces(&lay(&regular.doc), regular.note), "{list} {points}");
            let page_edge = marked.doc.last_section.page_h - marked.doc.last_section.margin_bottom;
            let bottom = visible
                .pages
                .iter()
                .flat_map(|page| &page.items)
                .filter_map(|piece| match piece {
                    Placed::Lines { story: StoryRef(Some(id)), .. } if *id == marked.note => Some(piece.vertical_span().1),
                    _ => None,
                })
                .fold(0.0, f32::max);
            assert!(bottom <= page_edge + 0.01, "{bottom} past margin {page_edge}");

            if closing_space(&visible, &marked).is_some_and(|gap| gap < -0.01) {
                cramped += 1;
                assert_eq!(visible.pages.len(), 2, "{list} {points}");
                if !list {
                    let close = filled_page(spacer, false, true, true);
                    let plain = filled_page(spacer, false, false, true);
                    assert_eq!(note_pieces(&lay(&close.doc), close.note), note_pieces(&lay(&plain.doc), plain.note), "{points}");
                }
            }
        }
        assert!(cramped > 0, "coverage must include a mark in the note area");
    }
}

#[test]
fn an_authored_list_label_on_the_closing_mark_keeps_the_note_below_it() {
    crate::test_fonts();
    let mut on_the_same_page = 0;
    for height in 400..=700 {
        let mut fixture = filled_page(height as f32, true, true, true);
        let previous = para_props(&mut fixture.doc, fixture.closer - 1).numbering.unwrap();
        let closing = para_props(&mut fixture.doc, fixture.closer);
        closing.numbering = Some(previous);
        closing.space_after = Some(200.);
        let view = lay(&fixture.doc);
        if let Some(gap) = closing_space(&view, &fixture) {
            on_the_same_page += 1;
            assert!(gap >= -0.01, "{height}: note overlaps the closing label by {}", -gap);
        }
    }
    assert!(on_the_same_page > 0);
}

#[test]
fn page_breaks_do_not_duplicate_a_following_page_or_consume_a_bookmark_line() {
    crate::test_fonts();
    let offset_on_last = |marker| {
        let mut doc = Document::from_text("Dispatch\u{c}\nArrival");
        if marker {
            doc.insert_object(&Pos::body(0, "Dispatch\u{c}".len()), InlineObject::BookmarkStart { name: "summary".into() }, &Default::default())
                .unwrap();
        }
        let view = lay(&doc);
        let page = view.pages.last().unwrap();
        let offset = page.items.iter().find_map(|item| match item {
            Placed::Lines { path, y, .. } if path.0 == [1] => Some(y - page.body.y),
            _ => None,
        });
        (view.pages.len(), offset)
    };
    assert_eq!(offset_on_last(false), offset_on_last(true));

    for section in [false, true] {
        let mut doc = Document::from_text("Cargo\n\u{c}\nAppendix");
        if section {
            doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().section = Some(Box::new(SectionProps::default()));
        } else {
            para_props(&mut doc, 2).page_break_before = Some(true);
        }
        assert_eq!(lay(&doc).pages.len(), 2, "{section}");
    }

    let mut zero = Document::from_text("Front\u{c}Schedule");
    zero.last_section.page_num_start = Some(0);
    let result = lay(&zero);
    assert_eq!(result.pages.iter().map(|page| page.number).collect::<Vec<_>>(), [0, 1]);
}
