use super::*;
use skaf_docs_model::para::{Anchor, Float, Wrap};
use skaf_docs_model::props::{NumRef, TableFloat};
use skaf_docs_model::section::SectionProps;
use skaf_docs_model::{ListKind, PartKind};

fn text(s: &str) -> Arc<Block> {
    skaf_docs_model::para_block(Paragraph::with_text(s, Default::default()))
}

fn with_table(table: Table) -> Document {
    let mut doc = Document::from_text("After grid");
    doc.body.insert(0, Arc::new(Block::Grid(table)));
    doc
}

fn nested_grid(rows: usize, width: f32, dist_top: f32, y: f32) -> Table {
    let mut inner = Table::new(rows, 1, width);
    inner.props.float =
        Some(TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, y, dist: [9.0, dist_top, 9.0, 0.0], ..Default::default() });
    for (i, row) in inner.rows.iter_mut().enumerate() {
        row.cells[0].blocks = vec![text(&format!("Inner {i}"))];
    }
    inner
}

#[test]
fn a_nested_float_leaves_beside_text_at_the_same_height_and_reserves_room_below() {
    let mut outer = Table::new(1, 1, 468.0);
    outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(nested_grid(3, 202.0, 0.0, 0.0))), text("Beside")];
    let result = lay(&with_table(outer));
    let (inner_x, inner_y, _) = para_at(&result, &[0, 0, 0, 0, 0, 0, 0])[0];
    let (text_x, text_y, _) = para_at(&result, &[0, 0, 0, 1])[0];
    let last_row = para_at(&result, &[0, 0, 0, 0, 2, 0, 0])[0].1;
    assert!((text_y - inner_y).abs() < 2.0 && text_x > inner_x + 202.0);
    assert!(para_at(&result, &[1])[0].1 - last_row > 10.0);
}

#[test]
fn the_cell_end_after_a_floating_table_only_reserves_a_line_when_it_needs_one() {
    const TINT: Rgb = Rgb(195, 213, 230);
    let fixtures = [
        (0.0, false, "plain", 0.0, 0.0, false),
        (0.0, true, "plain", 0.0, 0.0, false),
        (0.0, true, "plain", 0.0, 6.0, false),
        (0.0, false, "bookmark", 0.0, 0.0, false),
        (-2.0, false, "plain", 0.0, 0.0, false),
        (-2.0, true, "plain", 0.0, 0.0, true),
        (0.0, false, "plain", 60.0, 0.0, true),
        (0.0, false, "list", 0.0, 0.0, true),
        (0.0, false, "shade", 0.0, 0.0, true),
        (0.0, false, "edge", 0.0, 0.0, true),
    ];
    for (offset, lead, form, gap, table_gap, needs_line) in fixtures {
        let mut doc = Document::from_text("After grid");
        let mut mark = Paragraph::new();
        mark.props.space_before = Some(gap);
        match form {
            "list" => {
                let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
                mark.props.numbering = Some(NumRef::new(num, 0));
            }
            "bookmark" => {
                mark.push_object(InlineObject::BookmarkStart { name: "target".into() }, &Default::default());
            }
            "shade" => mark.props.shading = Some(TINT),
            "edge" => mark.props.borders = Some(Borders::box_(Border::single(1.0))),
            _ => {}
        }
        let mut outer = Table::new(1, 1, 468.0);
        let blocks = &mut outer.rows[0].cells[0].blocks;
        blocks.clear();
        if lead {
            blocks.push(text(""));
        }
        blocks.push(Arc::new(Block::Grid(nested_grid(1, 468.0, table_gap, offset))));
        blocks.push(skaf_docs_model::para_block(mark));
        doc.body.insert(0, Arc::new(Block::Grid(outer)));
        let layout = lay(&doc);
        let inside = u32::from(lead);
        let inner_y = para_at(&layout, &[0, 0, 0, inside, 0, 0, 0])[0].1;
        let (x, y, _) = para_at(&layout, &[1])[0];
        let line = layout.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, para, .. } if path.0.as_slice() == [1] => Some(para.lines[0].height),
                _ => None,
            })
            .unwrap();
        let text_gap = y - inner_y;
        assert_eq!(text_gap > line * 1.5, needs_line, "{text_gap} {lead} {form} {offset} {gap}");
        if gap > 0.0 {
            assert!(text_gap > gap + line * 0.5);
        }
        if !lead && gap == 0.0 && offset == 0.0 && form == "plain" {
            assert_eq!(layout.hit(0, x + 1.0, y + line / 2.0, StoryRef::Body).unwrap().path, Path::top(1));
            assert!(y - para_at(&layout, &[0, 0, 0, inside + 1])[0].1 > line * 0.5);
        }
        for item in &layout.pages[0].items {
            if let Placed::Fill { color, rect } = item
                && *color == TINT
            {
                assert!(rect.bottom() <= y + 0.01);
            }
        }
    }
}

#[test]
fn a_wrapping_picture_in_a_table_sets_row_height_including_its_rotation() {
    for (wrap, rotate, width, height, min, max) in [
        (Wrap::Square, 0.0, 100.0, 300.0, 289.0, 340.0),
        (Wrap::Square, 90.0, 390.0, 42.0, 150.0, 285.0),
        (Wrap::BehindText, 0.0, 100.0, 300.0, 0.0, 60.0),
        (Wrap::InFrontOfText, 0.0, 100.0, 300.0, 0.0, 60.0),
    ] {
        let mut table = Table::new(1, 1, 468.0);
        let mut caption = Paragraph::with_text("Reference", Default::default());
        let anchor = Float { wrap, rot: rotate, h_rel: Anchor::Margin, v_rel: Anchor::Margin, ..Default::default() };
        caption.insert_object(0, rect_shape(width, height, anchor), &Default::default()).unwrap();
        table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(caption)];
        let layout = lay(&with_table(table));
        let gap = para_at(&layout, &[1])[0].1 - para_at(&layout, &[0, 0, 0, 0])[0].1;
        assert!((min..max).contains(&gap), "{wrap:?}, {rotate}: {gap}");
    }
}

fn automatic(rows: usize, columns: usize) -> Table {
    let mut table = Table::new(rows, columns, 468.0);
    table.props.width = None;
    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.props.width = None;
    }
    table
}

#[test]
fn autofit_uses_content_and_grid_constraints_for_short_long_empty_and_spanning_cells() {
    let mut grid = automatic(1, 2);
    grid.rows[0].cells[0].blocks = vec![text("ID")];
    grid.rows[0].cells[1].blocks = vec![text(&"Notes about the subject take up the rest of the column. ".repeat(10))];
    let layout = lay(&with_table(grid));
    let left = para_at(&layout, &[0, 0, 0, 0])[0].0;
    let right = para_at(&layout, &[0, 0, 1, 0])[0].0;
    assert!(right - left < 80.0);

    let mut grid = automatic(1, 3);
    grid.rows[0].cells[1].blocks = vec![text("InteroperabilityAndCompatibility")];
    assert_eq!(para_at(&lay(&with_table(grid)), &[0, 0, 1, 0])[0].2, 1);

    let mut spanned = automatic(2, 2);
    spanned.rows[0].cells.truncate(1);
    spanned.rows[0].cells[0].props.span = 2;
    spanned.rows[0].cells[0].blocks = vec![text("Report title spanning both columns")];
    spanned.rows[1].cells[0].blocks = vec![text("Key")];
    spanned.rows[1].cells[1].blocks = vec![text("Value")];
    assert_eq!(para_at(&lay(&with_table(spanned)), &[0, 0, 0, 0])[0].2, 1);

    let mut oversized = automatic(1, 2);
    oversized.rows[0].cells[0].blocks = vec![text(&"w".repeat(90))];
    oversized.rows[0].cells[1].blocks = vec![text("Continuation")];
    assert!(para_at(&lay(&with_table(oversized)), &[0, 0, 1, 0])[0].0 < 540.0);
    for fixed_split in [false, true] {
        let mut grid = automatic(1, 2);
        if fixed_split {
            grid.rows[0].cells[0].props.width_pct = Some(50.0);
            grid.rows[0].cells[1].props.width_pct = Some(50.0);
        }
        assert!(para_at(&lay(&with_table(grid)), &[0, 0, 1, 0])[0].0 > 272.0);
    }
}

#[test]
fn an_inherited_percentage_footer_uses_the_width_from_its_own_section() {
    for explicitly_defined in [false, true] {
        let mut doc = Document::from_text("Portrait\nLandscape");
        let mut table = Table::new(1, 2, 130.0);
        table.props.width_pct = Some(100.0);
        let id = doc.add_part(PartKind::Footer, vec![Arc::new(Block::Grid(table))]);
        let mut first = SectionProps::default();
        first.footers.default = Some(id);
        let mut last = first.clone();
        (last.page_w, last.page_h) = (first.page_h, first.page_w);
        if !explicitly_defined {
            last.footers.default = None;
        }
        let expected = if explicitly_defined { last.text_width() } else { first.text_width() };
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(first));
        doc.last_section = last;
        let layout = lay(&doc);
        let cells = layout.pages[1]
            .footer
            .iter()
            .filter_map(|item| match item {
                Placed::Cell { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(cells.len(), 2);
        assert!((cells.iter().map(|r| r.w).sum::<f32>() - expected).abs() < 1.0);
    }
}

fn percentage(pct: f32, left: f32, right: f32, overrides: [Option<(f32, f32)>; 2]) -> Table {
    let mut table = Table::new(2, 2, 220.0);
    table.props.width_pct = Some(pct);
    table.props.cell_margins = Some([0.0, left, 0.0, right]);
    for (r, row) in table.rows.iter_mut().enumerate() {
        for cell in &mut row.cells {
            cell.blocks = vec![text("X")];
        }
        if let Some((own_left, own_right)) = overrides[r] {
            row.cells[0].props.margins = Some([0.0, own_left, 0.0, right]);
            row.cells[1].props.margins = Some([0.0, left, 0.0, own_right]);
        }
    }
    table
}

fn delta(layout: &DocLayout, a: &[u32], b: &[u32]) -> f32 {
    para_at(layout, b)[0].0 - para_at(layout, a)[0].0
}

#[test]
fn percentage_tables_include_outer_margins_only_in_legacy_body_layout() {
    for (mode, pct, left, right, overrides) in [
        (14, 50.0, 3.75, 3.75, [None; 2]),
        (14, 50.0, 10.0, 10.0, [None; 2]),
        (15, 50.0, 10.0, 10.0, [None; 2]),
        (skaf_docs_model::LEGACY_COMPAT_MODE, 100.0, 3.75, 3.75, [None; 2]),
        (16, 100.0, 10.0, 10.0, [None; 2]),
        (14, 100.0, 2.5, 10.0, [None; 2]),
        (14, 100.0, 3.75, 3.75, [Some((15.0, 15.0)), None]),
        (15, 100.0, 3.75, 3.75, [Some((15.0, 15.0)), None]),
        (14, 100.0, 3.75, 3.75, [None, Some((3.75, 15.0))]),
        (14, 100.0, 3.75, 3.75, [Some((3.75, 15.0)), Some((3.75, 30.0))]),
    ] {
        let mut doc = with_table(percentage(pct, left, right, overrides));
        doc.settings.compat_mode = Some(mode);
        let first = overrides[0].unwrap_or((left, right));
        let container = doc.last_section.text_width() + if mode < 15 { first.0 + first.1 } else { 0.0 };
        let expected = container * pct / 200.0 + left - first.0;
        let actual = delta(&lay(&doc), &[0, 0, 0, 0], &[0, 0, 1, 0]);
        assert!((actual - expected).abs() < 0.3, "{mode} {pct} {overrides:?} {actual} expected {expected}");
    }
    for mode in [14, 15] {
        let mut inner = percentage(100.0, 3.75, 3.75, [None; 2]);
        inner.rows.truncate(1);
        let mut outer = Table::new(1, 2, 400.0);
        outer.props.fixed = true;
        outer.props.cell_margins = Some([0.0, 3.75, 0.0, 3.75]);
        outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(inner)), text("")];
        let mut doc = with_table(outer);
        doc.settings.compat_mode = Some(mode);
        assert!((delta(&lay(&doc), &[0, 0, 0, 0, 0, 0, 0], &[0, 0, 0, 0, 0, 1, 0]) - 96.25).abs() < 0.3);
    }
    let mut wide = percentage(131.28, 4.0, 4.0, [None; 2]);
    wide.props.indent = Some(-72.0);
    let doc = with_table(wide);
    assert!(para_at(&lay(&doc), &[0, 0, 1, 0])[0].0 > 307.0);
}

#[test]
fn absolute_footer_tables_retain_more_room_than_in_flow_footer_tables() {
    let positions = [true, false].map(|floating| {
        let mut doc = Document::from_text("Body");
        let table = if floating { nested_grid(1, 105.0, 0.0, 712.0) } else { Table::new(1, 1, 105.0) };
        let mut table = table;
        if let Some(anchor) = &mut table.props.float {
            anchor.h_rel = Anchor::Page;
            anchor.v_rel = Anchor::Page;
        }
        table.rows[0].cells[0].blocks = vec![text("Registry")];
        let id = doc.add_part(PartKind::Footer, vec![text("Footer label"), Arc::new(Block::Grid(table))]);
        doc.last_section.footers.default = Some(id);
        let layout = lay(&doc);
        layout.pages[0]
            .footer
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, y, .. } if path.0.as_slice() == [0] => Some(*y),
                _ => None,
            })
            .unwrap()
    });
    assert!(positions[0] >= positions[1] - 0.01);
}
