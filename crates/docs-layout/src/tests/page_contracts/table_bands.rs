use super::*;
use skaf_docs_model::PartKind;
use skaf_docs_model::para::{Anchor, PAGE_BREAK};
use skaf_docs_model::props::{HeightRule, LineSpacing, TableFloat, VMerge};

fn plain() -> ParaProps {
    ParaProps { space_before: Some(0.0), space_after: Some(0.0), ..Default::default() }
}

fn text(value: &str, pitch: f32) -> Arc<Block> {
    let mut para = Paragraph::with_text(value, Default::default());
    para.props = ParaProps { line_spacing: Some(LineSpacing::fixed(pitch)), ..plain() };
    skaf_docs_model::para_block(para)
}

fn table(rows: usize, cols: usize, width: f32, height: f32, rule: HeightRule) -> Table {
    let mut table = Table::new(rows, cols, width);
    table.props.cell_margins = Some([0.0; 4]);
    table.props.style = None;
    table.props.borders = Some(Borders::default());
    for row in &mut table.rows {
        row.props.height = Some(height);
        row.props.height_rule = rule;
    }
    table
}

fn floating(table: &mut Table, x: f32, y: f32, overlap: bool) {
    table.props.float = Some(TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Page, x, y, overlap, ..Default::default() });
}

fn append_part(doc: &mut Document, kind: PartKind, blocks: Vec<Arc<Block>>) {
    let part = doc.add_part(kind, blocks);
    if kind == PartKind::Header {
        doc.last_section.headers.default = Some(part);
    } else {
        doc.last_section.footers.default = Some(part);
    }
}

fn cell_top(items: &[Placed]) -> f32 {
    items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { rect, .. } => Some(rect.y),
            _ => None,
        })
        .reduce(f32::min)
        .unwrap()
}

fn para_top(items: &[Placed], block: usize) -> f32 {
    items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { y, path, .. } if *path == Path::top(block) => Some(*y),
            _ => None,
        })
        .unwrap()
}

#[test]
fn an_absolute_footer_table_leaves_the_footer_text_anchor_fixed() {
    let footer_label = text("Registry", 16.0);
    let mut reference = Document::from_text("Record");
    append_part(&mut reference, PartKind::Footer, vec![footer_label.clone(), text("", 12.0)]);
    let label_y = para_top(&lay(&reference).pages[0].footer, 0);
    for title in ["", "Registry detail"] {
        for height in [24.0, 55.0, 90.0] {
            let mut doc = Document::from_text("Record");
            let mut box_table = table(1, 1, 452.0, height, HeightRule::AtLeast);
            floating(&mut box_table, 15.0, 632.0, true);
            box_table.rows[0].cells[0].blocks = vec![text(title, 12.0)];
            append_part(&mut doc, PartKind::Footer, vec![footer_label.clone(), Arc::new(Block::Grid(box_table)), text("", 12.0)]);
            let layout = lay(&doc);
            let footer = &layout.pages[0].footer;
            assert!((para_top(footer, 0) - label_y).abs() < 0.01);
            assert!((cell_top(footer) - 632.0).abs() < 0.01);
        }
    }
}

#[test]
fn body_text_wraps_around_the_full_width_of_footer_table_rows() {
    for (height, notched, name) in [(20.0, false, ""), (54.0, false, "Entry"), (94.0, false, ""), (38.0, true, "")] {
        let mut doc = Document::new();
        doc.body = (0..16).map(|ix| text(&format!("Ledger line {ix:02} with additional entries."), 24.0)).collect();
        let mut obstacle = if notched { table(2, 2, 458.0, height, HeightRule::AtLeast) } else { table(1, 1, 458.0, height, HeightRule::AtLeast) };
        obstacle.rows[0].cells[0].blocks = vec![text(name, 12.0)];
        if notched {
            obstacle.rows[1].cells.truncate(1);
            obstacle.rows[1].props.grid_after = 1;
            doc.body[1] = text(&"Ledger entry ".repeat(62), 24.0);
        }
        floating(&mut obstacle, 0.0, 104.0, true);
        append_part(&mut doc, PartKind::Footer, vec![Arc::new(Block::Grid(obstacle))]);
        let layout = lay(&doc);
        let body_left = doc.last_section.margin_left;
        if !notched {
            assert_eq!(layout.pages.len(), 1);
        }
        let mut around_notch = 0;
        let last_y = 104.0 + if notched { 2.0 * height } else { height };
        for i in 0..16 {
            let boxes = line_boxes(&layout, 0, i, body_left);
            if !notched {
                assert!(!boxes.is_empty(), "{i}");
            }
            for (x, y, _, end) in boxes {
                if end > 104.01 && y < last_y - 0.01 {
                    assert!(x >= 457.99, "body line {i} begins at {x}, {y}");
                    around_notch += usize::from(y >= 104.0 + height);
                }
            }
        }
        if notched {
            assert!(around_notch > 0);
        } else {
            let cursor = layout.caret(&Pos::body(15, 0)).unwrap();
            assert!((cursor.x - body_left).abs() < 0.01);
            assert!(cursor.top > last_y);
        }
    }
}

#[test]
fn body_table_collision_checks_floating_header_tables() {
    let mut doc = Document::new();
    doc.settings.compat_mode = Some(15);
    let mut header = table(1, 2, 290.0, 78.0, HeightRule::Exact);
    floating(&mut header, 70.0, 61.0, false);
    append_part(&mut doc, PartKind::Header, vec![Arc::new(Block::Grid(header))]);
    for overlap in [true, false] {
        let mut body = table(1, 2, 290.0, 43.0, HeightRule::Exact);
        floating(&mut body, 73.0, 102.0, overlap);
        doc.body = vec![Arc::new(Block::Grid(body))];
        let layout = lay(&doc);
        let [page] = layout.pages.as_slice() else {
            panic!("expected one page");
        };
        let expected = if overlap { 102.0 } else { 139.0 };
        assert!((cell_top(&page.header) - 61.0).abs() < 0.01);
        assert!((cell_top(&page.items) - expected).abs() < 0.01);
    }
}

fn ruled_rows(top: Option<Border>, rule: HeightRule) -> Table {
    let mut result = table(4, 1, 208.0, 20.0, rule);
    for (index, row) in result.rows.iter_mut().enumerate() {
        let edge = Border::single(2.0);
        row.props.cant_split = true;
        row.cells[0].props.borders =
            Some(Borders { outer: [if index == 0 { Some(edge) } else { top }, None, Some(edge), None], ..Default::default() });
        row.cells[0].blocks = vec![text("Band text", 10.0)];
    }
    result
}

fn one_table(table: Table) -> DocLayout {
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(table))];
    lay(&doc)
}

fn cell_metrics(layout: &DocLayout) -> Vec<(usize, f32, bool)> {
    layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { row, rect, covered, .. } => Some((*row as usize, rect.h, *covered)),
            _ => None,
        })
        .collect()
}

#[test]
fn row_bands_count_shared_edges_once_and_preserve_fixed_heights() {
    for top in [None, Some(Border { style: BorderStyle::None, ..Default::default() }), Some(Border::single(2.0))] {
        let layout = one_table(ruled_rows(top, HeightRule::AtLeast));
        assert_eq!(cell_metrics(&layout), [(0, 22.0, false), (1, 22.0, false), (2, 22.0, false), (3, 24.0, false)]);
    }
    for (rule, edges) in [(HeightRule::Exact, true), (HeightRule::AtLeast, false)] {
        let mut fixture = ruled_rows(None, rule);
        if !edges {
            for row in &mut fixture.rows {
                row.cells[0].props.borders = Some(Borders::default());
            }
        }
        let layout = one_table(fixture);
        assert!(cell_metrics(&layout).iter().all(|(_, h, _)| *h == 20.0));
        assert_eq!(layout.pages[0].items.iter().any(|item| matches!(item, Placed::Rule { .. })), edges);
    }
}

#[test]
fn edges_resolve_where_vertical_merges_and_horizontal_spans_end() {
    let mut fixture = ruled_rows(None, HeightRule::AtLeast);
    fixture.rows[0].cells[0].props.vmerge = VMerge::Restart;
    fixture.rows[1].cells[0].props.vmerge = VMerge::Continue;
    assert_eq!(cell_metrics(&one_table(fixture)), [(0, 42.0, false), (1, 20.0, true), (2, 22.0, false), (3, 24.0, false)]);

    let mut grid = ruled_rows(None, HeightRule::AtLeast);
    grid.rows.truncate(2);
    grid.props.width = Some(288.0);
    grid.props.fixed = true;
    grid.grid = vec![96.0; 3];
    for (index, row) in grid.rows.iter_mut().enumerate() {
        row.cells[0].props.width = Some(96.0);
        if index == 1 {
            row.cells[0].props.borders.as_mut().unwrap().outer[2] = Some(Border::single(1.0));
        }
        row.cells = vec![row.cells[0].clone(); 3];
    }
    grid.rows[0].cells[1].props.borders.as_mut().unwrap().outer[2] = Some(Border::single(6.0));
    grid.merge_right(0, 1, 1);
    grid.merge_right(1, 0, 1);
    assert!(cell_metrics(&one_table(grid)).iter().any(|&(row, h, _)| row == 1 && h == 27.0));
}

#[test]
fn shared_row_edges_enter_the_room_check_before_a_heading() {
    let mut heading = Paragraph::with_text("Summary", Default::default());
    heading.props = plain();
    heading.props.keep_next = Some(true);
    heading.props.line_spacing = Some(LineSpacing::fixed(10.0));
    for (height, expected_page) in [(150.0, 1), (156.0, 0)] {
        let mut doc = Document::new();
        doc.last_section.page_h = height;
        doc.last_section.margin_top = 20.0;
        doc.last_section.margin_bottom = 20.0;
        doc.body = vec![
            Arc::new(Block::Grid(ruled_rows(None, HeightRule::AtLeast))),
            text("", 5.0),
            skaf_docs_model::para_block(heading.clone()),
            text("", 8.0),
            Arc::new(Block::Grid(table(1, 1, 208.0, 58.0, HeightRule::Exact))),
        ];
        let layout = lay(&doc);
        assert_eq!(layout.pages.len(), 2);
        assert_eq!(layout.caret(&Pos::body(2, 0)).unwrap().page, expected_page);
        assert!(layout.pages[1].items.iter().any(|item| matches!(item, Placed::Cell { table, .. } if *table == Path::top(4))));
    }
}

#[test]
fn the_caret_tracks_font_metrics_with_all_line_spacing_modes() {
    let mut doc = Document::from_text("Cursor");
    let para = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    *para = Paragraph::with_text("Cursor", skaf_docs_model::CharProps { font: Some("Source Sans 3".into()), size: Some(13.0), ..Default::default() });
    let mut heights = Vec::new();
    for mode in [LineSpacing::Multiple(1.0), LineSpacing::Multiple(2.0), LineSpacing::fixed(42.0), LineSpacing::minimum(42.0)] {
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.line_spacing = Some(mode);
        heights.push(lay(&doc).caret(&Pos::body(0, 2)).unwrap().height);
    }
    assert!(heights.iter().all(|height| (*height - heights[0]).abs() < 0.01), "{heights:?}");
}

fn ruled_para(value: &str, space: f32) -> Paragraph {
    let mut para = Paragraph::with_text(value, skaf_docs_model::CharProps { size: Some(10.0), ..Default::default() });
    para.props = plain();
    para.props.borders = Some(Borders {
        outer: [None, None, Some(Border { style: BorderStyle::Single, color: None, metrics: From::from((0.75, space)) }), None],
        ..Default::default()
    });
    para
}

#[test]
fn paragraph_edge_spacing_pushes_followers_in_body_header_and_footer() {
    for kind in [None, Some(PartKind::Header), Some(PartKind::Footer)] {
        let measure = |show: bool| {
            let mut doc = Document::from_text("Body");
            let mut first = ruled_para("Prefix", 3.0);
            if !show {
                first.props.borders = None;
            }
            let blocks = vec![skaf_docs_model::para_block(first), text("Continuation", 14.0)];
            if let Some(part) = kind {
                append_part(&mut doc, part, blocks);
            } else {
                doc.body = blocks;
            }
            let layout = lay(&doc);
            let page = &layout.pages[0];
            let items = match kind {
                Some(PartKind::Header) => &page.header,
                Some(PartKind::Footer) => &page.footer,
                _ => &page.items,
            };
            para_top(items, 1) - para_top(items, 0)
        };
        assert!((measure(true) - measure(false) - 3.75).abs() < 0.01);
    }
}

#[test]
fn a_border_in_a_keep_chain_counts_unless_it_follows_a_terminal_page_break() {
    for bordered in [1, 2] {
        for drawn in [true, false] {
            let mut doc = Document::new();
            doc.last_section.page_h = doc.last_section.margin_top + doc.last_section.margin_bottom + 49.0;
            doc.body = ["Ahead", "Lead", "Reference", "Content"]
                .into_iter()
                .enumerate()
                .map(|(i, label)| {
                    let mut paragraph = ruled_para(label, 3.0);
                    paragraph.props.line_spacing = Some(LineSpacing::fixed(12.0));
                    paragraph.props.keep_next = Some(i == 1 || i == 2);
                    if !drawn || i != bordered {
                        paragraph.props.borders = None;
                    }
                    skaf_docs_model::para_block(paragraph)
                })
                .collect();
            assert_eq!(lay(&doc).caret(&Pos::body(1, 0)).unwrap().page, usize::from(drawn));
        }
    }

    let one_line = format!("Reading{PAGE_BREAK}");
    let two_lines = format!("Reading\nList{PAGE_BREAK}");
    let build = |value| {
        let mut para = ruled_para(value, 17.0);
        para.props.line_spacing = Some(LineSpacing::fixed(11.0));
        para.props.keep_lines = Some(true);
        skaf_docs_model::para_block(para)
    };
    let mut doc = Document::new();
    doc.body = vec![build(&one_line)];
    let fitting_height = lay(&doc).pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(para.height),
            _ => None,
        })
        .unwrap();
    doc.last_section.page_h = 200.0;
    doc.last_section.margin_top = 20.0;
    doc.last_section.margin_bottom = 20.0;
    for (value, page_number) in [(&*one_line, 0), (&*two_lines, 1), ("Reading", 1)] {
        doc.body = vec![text("Filler", 160.0 - fitting_height), build(value), text("Tail", 11.0)];
        let layout = lay(&doc);
        assert_eq!(layout.caret(&Pos::body(1, 0)).unwrap().page, page_number);
        for (i, page) in layout.pages.iter().enumerate() {
            let has_text = page.items.iter().any(|item| matches!(item, Placed::Lines { path, .. } if *path == Path::top(1)));
            assert_eq!(has_text, i == page_number);
        }
    }
}
