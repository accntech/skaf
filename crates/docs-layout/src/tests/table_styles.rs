use super::*;
use skaf_docs_model::props::{HeightRule, LineSpacing};
use skaf_docs_model::styles::TableStyleParts;
use skaf_docs_model::{CharProps, Rgb, Style, StyleKind, TextColor};

fn fixture(style: Option<&str>, rows: usize) -> Document {
    let mut doc = Document::from_text("Start\nFinish");
    let mut table = Table::new(rows, 2, 468.0);
    table.props.style = style.map(str::to_owned);
    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Entry", Default::default()))];
    }
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
    doc
}

fn position(row: u32, column: u32, offset: usize) -> Pos {
    Pos::new(StoryRef::Body, Path(vec![1, row, column, 0]), offset)
}

pub(super) fn cell_para(view: &DocLayout, row: u32, column: u32) -> Arc<ParaLayout> {
    let path = position(row, column, 0).paragraph.path;
    for item in &view.pages[0].items {
        if let Placed::Lines { path: target, para, .. } = item
            && *target == path
        {
            return Arc::clone(para);
        }
    }
    panic!("missing paragraph at {path:?}");
}

#[test]
fn an_exact_table_row_can_be_shorter_than_four_points() {
    crate::test_fonts();
    let mut doc = Document::new();
    let row_height = 2.85;
    let row_count = 40;
    let mut table = Table::new(row_count, 1, 200.0);
    table.props.cell_margins = Some([0.0; 4]);
    for row in &mut table.rows {
        row.props.height = Some(row_height);
        row.props.height_rule = HeightRule::Exact;
    }
    doc.body = vec![Arc::new(Block::Grid(table))];
    let view = lay(&doc);
    let measured: f32 = view
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Cell { rect, table, .. } if table.0 == [0] => Some(rect.h),
            _ => None,
        })
        .sum();
    assert!((measured - row_height * row_count as f32).abs() < 0.1);
}

#[test]
fn table_paragraph_values_sit_between_defaults_and_explicit_paragraph_formatting() {
    crate::test_fonts();
    let mut doc = fixture(Some("TableGrid"), 3);
    let styled = lay(&doc);
    let plain = lay(&fixture(None, 3));
    let row = |view: &DocLayout| {
        view.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell { rect, row: 1, .. } => Some(rect.h),
                _ => None,
            })
            .unwrap()
    };
    for (view, expected) in [(&styled, (0.0, LineSpacing::Multiple(1.0))), (&plain, (8.0, LineSpacing::Multiple(1.15)))] {
        let cell = cell_para(view, 1, 0);
        assert_eq!((cell.rp.space_after, cell.rp.line_spacing), expected);
    }
    let grid_height = row(&styled);
    assert!(grid_height + 8.0 < row(&plain) && grid_height < 18.0);

    Arc::make_mut(&mut doc.styles).upsert(Style {
        id: "SpacedCell".into(),
        name: "Spaced Cell".into(),
        based_on: Some("Normal".into()),
        para: ParaProps { space_after: Some(12.0), ..Default::default() },
        ..Default::default()
    });
    let style = position(0, 0, 0);
    doc.format_paragraphs(&style, &style, &|paragraph| paragraph.style = Some("SpacedCell".into())).unwrap();
    let direct = position(1, 0, 0);
    doc.format_paragraphs(&direct, &direct, &|paragraph| paragraph.space_after = Some(3.0)).unwrap();
    let view = lay(&doc);
    for (index, expected) in [12.0, 3.0, 0.0].into_iter().enumerate() {
        let paragraph = cell_para(&view, index as u32, 0);
        assert_eq!(paragraph.rp.space_after, expected);
    }
    assert_eq!(cell_para(&view, 0, 0).rp.line_spacing, LineSpacing::Multiple(1.0));
    Arc::make_mut(&mut doc.styles).get_mut("Normal").unwrap().para.space_after = Some(10.0);
    assert_eq!(cell_para(&lay(&doc), 2, 0).rp.space_after, 10.0);
}

#[test]
fn table_band_shading_uses_the_size_declared_in_the_style() {
    let name = "GridTable4AccentBlue";
    let mut doc = fixture(Some(name), 5);
    for (size, expected) in [(Some(1), [1, 3].as_slice()), (None, [].as_slice()), (Some(2), [1, 2].as_slice())] {
        Arc::make_mut(&mut doc.styles).get_mut(name).unwrap().table.as_mut().unwrap().band_size = size;
        let view = lay(&doc);
        let page = &view.pages[0];
        let mut rows: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| {
                let Placed::Fill { rect, color: Rgb(193, 228, 245) } = item else { return None };
                let y = rect.y + rect.h * 0.5;
                page.items.iter().find_map(|candidate| match candidate {
                    Placed::Cell { rect, row, .. } if (rect.y..=rect.bottom()).contains(&y) => Some(*row),
                    _ => None,
                })
            })
            .collect();
        rows.dedup();
        assert_eq!(rows, expected, "{size:?}");
    }
}

#[test]
fn derived_table_styles_inherit_border_paragraph_and_conditional_run_formatting() {
    crate::test_fonts();
    let id = "CustomGrid";
    let mut doc = fixture(Some(id), 3);
    let color = TextColor::explicit(Rgb(192, 0, 0));
    Arc::make_mut(&mut doc.styles).upsert(Style {
        id: id.into(),
        name: "Custom grid".into(),
        kind: StyleKind::Table,
        based_on: Some("TableGrid".into()),
        chr: CharProps { bold: Some(true), color: Some(color), ..Default::default() },
        table: Some(TableStyleParts { header_chr: CharProps { italic: Some(true), ..Default::default() }, ..Default::default() }),
        ..Default::default()
    });
    let view = lay(&doc);
    assert!(view.pages[0].items.iter().filter(|item| matches!(item, Placed::Rule { .. })).count() >= 18);
    let body = cell_para(&view, 1, 1);
    assert_eq!(body.rp.space_after, 0.0);
    assert!(!body.styles[0].rc.italic && body.styles[0].rc.bold);
    assert_eq!(body.styles[0].rc.color, color);
    let header = cell_para(&view, 0, 0);
    assert!(header.styles[0].rc.italic && header.styles[0].rc.bold);

    doc.format_range(&position(2, 0, 0), &position(2, 0, 5), &|style| style.bold = Some(false)).unwrap();
    assert!(!cell_para(&lay(&doc), 2, 0).styles[0].rc.bold);
}

fn line_tops(view: &DocLayout) -> Vec<f32> {
    view.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, y, .. } => Some(*y),
            _ => None,
        })
        .collect()
}

fn set_rows(table: &mut Table, margin: [f32; 4], height: f32, rule: HeightRule) {
    table.props.cell_margins = Some(margin);
    for row in &mut table.rows {
        row.props.height = Some(height);
        row.props.height_rule = rule;
        row.cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Entry", Default::default()))];
    }
}

#[test]
fn exact_and_minimum_row_heights_count_the_correct_border_and_margin_bands() {
    crate::test_fonts();
    for (height, margin, rule, length) in [(30.0, 5.0, HeightRule::AtLeast, 40.5), (35.0, 4.0, HeightRule::Exact, 39.0)] {
        let mut table = Table::new(2, 1, 200.0);
        set_rows(&mut table, [margin, 5.4, margin, 5.4], height, rule);
        if rule == HeightRule::AtLeast {
            let edge = Some(Border::single(0.5));
            table.props.borders = Some(Borders { outer: [edge, edge, edge, edge], seams: [edge, edge] });
        }
        let mut doc = Document::new();
        doc.body = vec![Arc::new(Block::Grid(table))];
        let tops = line_tops(&lay(&doc));
        assert!((tops[1] - tops[0] - length).abs() < 0.01);
        assert!((tops[0] - 72.5 - margin).abs() < 0.01);
    }
}

#[test]
fn cells_share_their_rows_largest_vertical_margins() {
    crate::test_fonts();
    let mut table = Table::new(3, 2, 300.0);
    table.props.cell_margins = Some([0.0, 5.4, 0.0, 5.4]);
    for (column, (top, bottom)) in [(6.0, 3.0), (2.0, 7.0)].into_iter().enumerate() {
        table.rows[0].cells[column].props.margins = Some([top, 5.4, bottom, 5.4]);
    }
    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
        cell.blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Entry", Default::default()))];
    }
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(table))];
    let tops = line_tops(&lay(&doc));
    assert_eq!(tops.len(), 6);
    assert!((tops[0] - tops[1]).abs() < 0.01);
    assert!((tops[0] - 78.5).abs() < 0.01);
    let line_height = tops[4] - tops[2];
    assert!((tops[2] - tops[0] - line_height - 7.0).abs() < 0.01);
}

#[test]
fn an_exact_row_with_large_inline_objects_moves_whole_only_if_required() {
    crate::test_fonts();
    let height = 63.6;
    let mut table = Table::new(1, 1, 400.0);
    table.rows[0].props.height = Some(height);
    table.rows[0].props.height_rule = HeightRule::Exact;
    for image in [40.0, 50.0] {
        let mut paragraph = Paragraph::new();
        paragraph.insert_object(0, picture(30.0, image, Default::default()), &Default::default()).unwrap();
        table.rows[0].cells[0].blocks.push(skaf_docs_model::para_block(paragraph));
    }
    for (room, index) in [(50.0, 1), (90.0, 0)] {
        assert_eq!(room < height, index == 1);
        let mut doc = pagination_filler_leaving(room);
        doc.insert_block(StoryRef::Body, &Path::top(doc.body.len()), Block::Grid(table.clone())).unwrap();
        let view = lay(&doc);
        assert_pagination_fixture_font(&view);
        let placements: Vec<_> = view
            .pages
            .iter()
            .enumerate()
            .flat_map(|(index, page)| page.items.iter().filter(|item| matches!(item, Placed::Cell { row: 0, .. })).map(move |_| index))
            .collect();
        assert_eq!(placements, [index], "room {room}, row {height}{}", pagination_fixture_diagnostics("exact row boundary", Some(&doc), &view));
    }
}

#[test]
fn a_cell_starts_its_text_at_the_resolved_left_margin() {
    crate::test_fonts();
    let mut doc = Document::new();
    let mut table = Table::new(1, 2, 300.0);
    let defaults = [0.0, 9.0, 0.0, 3.0];
    let override_second = [0.0, 20.0, 0.0, 4.0];
    table.props.cell_margins = Some(defaults);
    table.rows[0].cells[1].props.margins = Some(override_second);
    for cell in &mut table.rows[0].cells {
        cell.blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Entry", Default::default()))];
    }
    assert_eq!(cell_margins(&doc, &table, 5, 9), defaults);
    assert_eq!(cell_margins(&doc, &Table::new(1, 1, 100.0), 0, 0), [0.0, 5.4, 0.0, 5.4]);
    doc.body = vec![Arc::new(Block::Grid(table.clone()))];
    let view = lay(&doc);
    let page = &view.pages[0];
    for (column, expected) in [defaults, override_second].into_iter().enumerate() {
        assert_eq!(cell_margins(&doc, &table, 0, column), expected);
        let frame = page
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell { rect, cell, .. } if *cell == column => Some(*rect),
                _ => None,
            })
            .unwrap();
        let x = page
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, x, .. } if path.0 == [0, 0, column as u32, 0] => Some(*x),
                _ => None,
            })
            .unwrap();
        assert!((x - frame.x - expected[1]).abs() < 0.01);
    }
}
