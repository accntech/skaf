use super::*;
use skaf_docs_model::{Paragraph, PartKind, para::LINE_BREAK, para_block};

#[test]
fn repeating_footer_fields_and_a_tall_first_page_header_keep_their_page_placement() {
    crate::test_fonts();
    for first_page_title in [false, true] {
        let mut doc = Document::from_text(&"Route summary\n".repeat(120));
        if first_page_title {
            let title = (0..12).map(|_| para_block(Paragraph::new())).collect();
            doc.last_section.headers.first = Some(doc.add_part(PartKind::Header, title));
            doc.last_section.title_page = true;
            let view = lay(&doc);
            let first = view.caret(&Pos::body(0, 0)).unwrap();
            assert!(first.top > doc.last_section.margin_top + 50.);
            let page_two = (0..120).filter_map(|index| view.caret(&Pos::body(index, 0))).find(|caret| caret.page == 1).unwrap();
            assert!(page_two.top < first.top);
        } else {
            let mut number = Paragraph::new();
            let code =
                InlineObject::Field { instr: "PAGE".into(), result: String::new(), locked: false, dirty: false, code: false, form: String::new() };
            number.insert_object(0, code, &Default::default()).unwrap();
            let footer = doc.add_part(PartKind::Footer, vec![para_block(number)]);
            doc.last_section.footers.default = Some(footer);
            let view = lay(&doc);
            assert!(view.pages.len() >= 2);
            for page in &view.pages {
                assert_eq!(page.footer_story, Some(footer));
                assert!(page.footer.iter().any(|piece| matches!(piece, Placed::Lines { .. })));
            }
            let on_second = view.caret_on(&Pos::new(StoryRef::part(footer), Path::top(0), 0), 1).unwrap();
            assert_eq!(on_second.page, 1);
            assert!(on_second.top > 700.);
        }
    }
}

fn space_run() -> String {
    format!("c{}", " ".repeat(200))
}

fn hanging_docs() -> Vec<(Document, usize)> {
    let prefix = space_run();
    [("end", ""), ("wrap", "d"), ("mark", ""), ("break", "d")]
        .into_iter()
        .map(|(kind, tail)| {
            let mut para = Paragraph::with_text(
                &format!("{prefix}{}{tail}", if kind == "break" { LINE_BREAK.to_string() } else { String::new() }),
                Default::default(),
            );
            if kind == "mark" {
                para.insert_object(prefix.len(), InlineObject::BookmarkStart { name: "close".into() }, &Default::default()).unwrap();
            }
            let length = para.text.len();
            let mut doc = Document::new();
            doc.body = vec![para_block(para)];
            (doc, length)
        })
        .collect()
}

#[test]
fn carets_stop_at_the_margin_before_a_new_character_wraps_even_in_a_header() {
    crate::test_fonts();
    let prefix = space_run();
    for in_header in [false, true] {
        for suffix in ["", "d"] {
            let text = format!("{prefix}{suffix}");
            let mut doc = Document::from_text(&text);
            let story = if in_header {
                let paragraphs = std::mem::replace(&mut doc.body, vec![para_block(Paragraph::new())]);
                let head = doc.add_part(PartKind::Header, paragraphs);
                doc.last_section.headers.default = Some(head);
                StoryRef::part(head)
            } else {
                StoryRef::Body
            };
            let view = lay(&doc);
            let page = &view.pages[0];
            let group = if in_header { &page.header } else { &page.items };
            let count = group
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { para, .. } => Some(para.lines.len()),
                    _ => None,
                })
                .unwrap();
            let caret = view.caret(&Pos::new(story, Path::top(0), text.len())).unwrap();
            let edge = page.w - doc.last_section.margin_right;
            assert_eq!(count, if suffix.is_empty() { 1 } else { 2 });
            assert!(caret.x <= edge + 0.5);
            if suffix.is_empty() {
                assert!(caret.x >= edge - 0.5);
            }
        }
    }
}

#[test]
fn selection_and_proofing_finish_at_the_margin_for_every_hanging_space_suffix() {
    crate::test_fonts();
    for (mut doc, length) in hanging_docs() {
        let edge = doc.last_section.page_w - doc.last_section.margin_right;
        let mut proofed_cache = LayoutCache::new();
        let opts = LayoutOptions { proofing: true, ..Default::default() };
        let view = layout(&doc, &mut proofed_cache, &opts);
        let issues = view.pages[0]
            .items
            .iter()
            .find_map(|piece| match piece {
                Placed::Lines { para, .. } => Some(&para.issues),
                _ => None,
            })
            .unwrap();
        assert!(issues.contains(&(1, space_run().len(), true)));
        let draw = display::page_display(&doc, &view.pages[0], &display::DisplayOptions::default());
        let mut dimensions = draw
            .iter()
            .filter_map(|item| match item {
                display::Draw::Line { x1, stroke: display::Stroke::Double, .. } => Some(*x1),
                _ => None,
            })
            .peekable();
        assert!(dimensions.peek().is_some());
        let largest = dimensions.reduce(f32::max).unwrap();
        assert!((edge - 0.5..=edge + 0.5).contains(&largest));

        doc.body.push(para_block(Paragraph::new()));
        let selected = lay(&doc);
        let caret = selected.caret(&Pos::body(0, space_run().len())).unwrap();
        assert!(caret.x <= edge + 0.5);
        for (end, bound) in [(Pos::body(0, length), edge), (Pos::body(1, 0), edge + crate::para::PARA_MARK_WIDTH)] {
            let boxes = selected.selection_rects(&doc, &Pos::body(0, 0), &end, 0);
            assert!(boxes.iter().any(|(_, rect)| rect.right() >= edge - 0.5));
            assert!(boxes.iter().all(|(_, rect)| rect.right() <= bound + 0.5));
        }
    }
}

#[test]
fn layout_cache_invalidates_only_the_changed_paragraph_even_in_documents_with_tables() {
    crate::test_fonts();
    for with_grid in [false, true] {
        let mut doc = if with_grid { Document::from_text("Freight\nTotal") } else { Document::from_text(&"Routes confirmed\n".repeat(50)) };
        if with_grid {
            let mut grid = Table::new(4, 3, 468.0);
            for (row, band) in grid.rows.iter_mut().enumerate() {
                for (column, cell) in band.cells.iter_mut().enumerate() {
                    let text = format!("Load {row} position {column}");
                    cell.blocks = vec![para_block(Paragraph::with_text(&text, Default::default()))];
                }
            }
            assert!(!grid.props.fixed);
            doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(grid)).unwrap();
        }
        let mut cache = LayoutCache::new();
        let opts = LayoutOptions::default();
        layout(&doc, &mut cache, &opts);
        if with_grid {
            assert_eq!(cache.len(), 14);
        }
        let misses = cache.misses;
        let row = if with_grid { 0 } else { 10 };
        let mut updated = doc.clone();
        updated.insert_text(&Pos::body(row, 0), "Z", &Default::default()).unwrap();
        layout(&updated, &mut cache, &opts);
        assert_eq!(cache.misses, misses + 1, "{with_grid}");
    }
}

#[test]
fn keep_with_next_uses_cached_placement_and_preserves_geometry_with_proofing() {
    crate::test_fonts();
    let mut doc = Document::new();
    doc.body.clear();
    for index in 0..40 {
        let mut title = Paragraph::with_text(&format!("Route {index}"), Default::default());
        title.props.keep_next = Some(true);
        let description =
            format!("Route {index} includes a loading stop, standard timing, and a detailed description of all roads to the harbor. ").repeat(3);
        doc.body.extend([para_block(title), para_block(Paragraph::with_text(&description, Default::default()))]);
    }
    let geometry = |result: &DocLayout| {
        (0..doc.body.len()).map(|index| result.caret(&Pos::body(index, 0)).map(|caret| (caret.page, caret.top.to_bits()))).collect::<Vec<_>>()
    };
    let mut baseline = None;
    for proofing in [false, true] {
        let mut cache = LayoutCache::new();
        let result = layout(&doc, &mut cache, &LayoutOptions { proofing, ..Default::default() });
        assert!(result.pages.len() > 2);
        assert_eq!(cache.len(), doc.body.len());
        assert_eq!(cache.misses, doc.body.len() as u64);
        let expected_hits = 40_u64.saturating_sub(result.pages.len() as u64).max(1);
        if proofing {
            assert!(cache.hits >= expected_hits);
            assert_eq!(baseline.take().unwrap(), geometry(&result));
        } else {
            baseline = Some(geometry(&result));
        }
    }
}

#[test]
fn text_and_rectangle_selections_include_only_covered_ranges() {
    crate::test_fonts();
    let sentence = Document::from_text("Cargo vessel\nToward harbor");
    let view = lay(&sentence);
    let boxes = view.selection_rects(&sentence, &Pos::body(0, 6), &Pos::body(1, 6), 0);
    assert_eq!(boxes.len(), 2);
    assert!(boxes[0].1.w > 20.);

    let columns = Document::from_text("mnopqr\nmnopqr\nmn");
    let view = lay(&columns);
    let from = Pos::body(2, 2);
    let to = Pos::body(0, 2);
    let left = view.caret(&Pos::body(0, 2)).unwrap().x;
    let right = view.caret(&Pos::body(0, 4)).unwrap().x;
    let select = |left, right, max_lines| view.column_segments(&columns, hit::ColumnSelection::new([&from, &to], [left, right], 0, max_lines));
    let actual = select(right, left, 100).into_iter().map(|(a, b)| (a.path.0[0], a.off, b.off)).collect::<Vec<_>>();
    assert_eq!(actual, [(0, 2, 4), (1, 2, 4), (2, 2, 2)]);
    assert_eq!(select(left, right, 2).len(), 2);
    assert!(select(f32::NAN, right, 100).is_empty());
}
