use super::*;
use skaf_docs_reader_model::props::{Border, BorderStyle, VAlign};

fn cell_paragraph(t: &FTable, row: usize, col: usize) -> &Para {
    paragraph(&t.rows[row][col].blocks[0])
}

fn editor_table(doc: &Document) -> &skaf_docs_model::table::Table {
    doc.body
        .iter()
        .find_map(|b| match b.as_ref() {
            Block::Grid(t) => Some(t),
            _ => None,
        })
        .expect("editor table")
}

#[test]
fn grid_visibility_survives_save_and_reopen() {
    for (css, table, cell, visible) in [
        ("", "", "", false),
        ("", "style='border:none'", "style='border:0'", false),
        ("", "border=0", "style='border:0px none'", false),
        ("", "border=1", "", true),
        ("", "style='border:2px solid black'", "", true),
        ("", "", "style='border:1px solid silver'", true),
        ("table{border:2px solid}", "", "", true),
        ("table{border:2px solid}", "style='border:none'", "", false),
    ] {
        let html = format!("<style>{css}</style><table {table}><tr><td {cell}>west<td>east</table>");
        let doc = import(&html).expect("table import");
        let out = export(&doc).expect("table export");
        assert_eq!(out.contains("border:1px"), visible, "{html}: {out}");
        for name in ["west", "east"] {
            assert!(out.contains(&format!(">{name}</td>")));
        }
        for check in [&doc, &import(&out).expect("reopen table")] {
            assert_eq!(editor_table(check).props.style.as_deref().unwrap_or(""), if visible { "TableGrid" } else { "" });
        }
    }
}

#[test]
fn headings_and_alignment_follow_table_ancestry() {
    let f = parse(
        "<table border=1 style='text-align:center;width:100%;border-collapse:collapse'><thead><tr style='background-color:#dedede'><th>Region<th>Units<th style='font-weight:normal'>Month<th><span style='font-weight:400'>Year</span></thead><tbody style='text-align:justify'><tr style='text-align:right'><td>west<td style='text-align:right'>12<td><p style='text-align:center'>May<td align=right>2026<tr><td>totals</tbody><tr><td>end</table>",
    );
    let t = grid(&f.blocks);
    for (row, col, weight) in [(0, 0, true), (0, 1, true), (0, 2, false), (0, 3, false), (1, 0, false)] {
        let p = cell_paragraph(t, row, col);
        assert!(!p.inlines.is_empty());
        assert!(p.inlines.iter().all(|i| matches!(i, Inline::Text(_, f) if f.bold==weight)));
    }
    for (row, col, align) in
        [(1, 0, Align::Right), (1, 1, Align::Right), (1, 2, Align::Center), (1, 3, Align::Right), (2, 0, Align::Justify), (3, 0, Align::Center)]
    {
        assert_eq!(cell_paragraph(t, row, col).align, Some(align));
    }
    let f = parse("<table align=center><tr><td>first<td style='text-align:right'>second");
    assert_eq!(cell_paragraph(grid(&f.blocks), 0, 0).align, None);
    assert_eq!(cell_paragraph(grid(&f.blocks), 0, 1).align, Some(Align::Right));
}

#[test]
fn edge_and_vertical_styles_reach_the_editor_and_markup() {
    let html = "<style>.edge {border-right:0px solid; border-bottom:double 3pt #345678; border-top:solid windowtext 1px; border-left:none; vertical-align:bottom}</style><table><tr><td valign=top>N<td valign=center>M<td class=edge>S</table>";
    let flow = parse(html);
    let row = &grid(&flow.blocks).rows[0];
    assert_eq!(row.iter().map(|c| c.valign).collect::<Vec<_>>(), [Some(VAlign::Top), Some(VAlign::Center), Some(VAlign::Bottom)]);
    assert!(row[0].borders.is_none());
    let edges = row[2].borders.expect("cell borders");
    assert_eq!(edges.outer[0], Some(Border::single(0.75)));
    assert_eq!(edges.outer[2], Some(Border { style: BorderStyle::Double, metrics: (3.0, 0.0).into(), color: Some(Rgb(0x34, 0x56, 0x78)) }));
    for edge in [edges.outer[3], edges.outer[1]] {
        assert_eq!(edge.map(|b| b.style), Some(BorderStyle::None));
    }
    let doc = import(html).expect("editor import");
    use skaf_docs_model::props::VAlign as EditorAlign;
    let cells = &editor_table(&doc).rows[0].cells;
    assert_eq!(
        cells.iter().map(|c| c.props.valign).collect::<Vec<_>>(),
        [Some(EditorAlign::Top), Some(EditorAlign::Center), Some(EditorAlign::Bottom)]
    );
    let out = export(&doc).expect("export aligned cells");
    for position in ["top", "middle", "bottom"] {
        assert!(out.contains(&format!("vertical-align:{position}")));
    }
}

#[test]
fn column_widths_require_a_measurement_for_every_column() {
    let cases = [
        (
            "<style>.measured{width:24px}</style><table><tr><td colspan=3>heading<tr><td class=measured>A<td width=120>B<td style='width:1.5in'>C",
            vec![18.0, 90.0, 108.0],
        ),
        ("<table><tr><td width=50>A<td>B", vec![]),
        ("<table><tr><td rowspan=2>A<td width=120>B<tr><td width=240>C<tr><td width=80>D<td>E", vec![60.0, 90.0]),
    ];
    for (html, widths) in cases {
        assert_eq!(grid(&parse(html).blocks).widths, widths);
    }
}

fn verify_span(markup: &str, row_count: usize) {
    let flow = parse(markup);
    let t = grid(&flow.blocks);
    assert_eq!(t.rows.len(), row_count, "{markup}");
    assert_eq!(t.rows[0][0].rowspan, 2);
    assert_eq!(t.rows[1].len(), 2);
    assert!(t.rows[1][0].covered);
    assert_eq!(t.rows[1][1].text(), "detail");
    if row_count == 3 {
        assert_eq!(t.rows[2].len(), 2);
        assert!(!t.rows[2][0].covered);
        assert_eq!(t.rows[2][0].text(), "next");
    }
}

#[test]
fn grow_down_cells_end_at_each_kind_of_group_boundary() {
    for group in ["", "tbody", "thead", "tfoot"] {
        let (start, end) = if group.is_empty() { (String::new(), String::new()) } else { (format!("<{group}>"), format!("</{group}>")) };
        for tag in ["td", "th"] {
            verify_span(&format!("<table>{start}<tr><{tag} rowspan=0>label<td>first<tr><td>detail{end}</table>"), 2);
        }
    }
    for (opening, boundary) in [
        ("<thead>", "<tbody>"),
        ("<tbody>", "<tbody>"),
        ("<tbody>", "</tbody><tfoot>"),
        ("", "<tbody>"),
        ("<tbody>", "</tbody>"),
        ("", "</tbody>"),
        ("", "<caption>Group break</caption>"),
    ] {
        verify_span(&format!("<table>{opening}<tr><td rowspan=0>label<td>first<tr><td>detail{boundary}<tr><td>next<td>end</table>"), 3);
    }
}

#[test]
fn nested_spans_and_explicit_extents_are_independent() {
    let inner = "<table><tbody><tr><td rowspan=0>key<td>a<tr><td>inner detail</tbody></table>";
    let flow =
        parse(&format!("<table><tbody><tr><td rowspan=0>label<td>{inner}<tr><td>outer detail</tbody><tfoot><tr><td colspan=2>total</tfoot></table>"));
    let outer = grid(&flow.blocks);
    for (t, text) in [(outer, "outer detail"), (grid(&outer.rows[0][1].blocks), "inner detail")] {
        assert_eq!(t.rows[0][0].rowspan, 2);
        assert!(t.rows[1][0].covered);
        assert_eq!(t.rows[1][1].text(), text);
    }
    assert_eq!(outer.rows[2][0].colspan, 2);
    for (attribute, extent) in [("2", 2), ("1", 1), ("-1", 1), ("no", 1)] {
        let flow = parse(&format!("<table><tr><td rowspan='{attribute}'>L<td>X<tr><td>Y"));
        let t = grid(&flow.blocks);
        assert_eq!((t.rows[0][0].rowspan, t.rows[1][0].covered), (extent, extent == 2));
    }
}

#[test]
fn table_limits_keep_data_in_its_parent_cell() {
    let mut payload = String::from("core");
    for depth in 1..=crate::model::MAX_DEPTH + 2 {
        if depth >= crate::model::MAX_DEPTH - 1 {
            for span in ["0", "2"] {
                let f = parse(&format!(
                    "<table><tbody><tr><td rowspan={span}>id<td>{payload}<p>footer</p></td></tr><tr><td>detail</td></tr></tbody></table>"
                ));
                assert_eq!(f.blocks.len(), 1);
                let t = grid(&f.blocks);
                assert_eq!((t.rows.len(), t.rows[0][0].rowspan), (2, 2));
                assert!(t.rows[0][1].text().ends_with("footer") && t.rows[1][0].covered);
                assert_eq!(t.rows[1][1].text(), "detail");
            }
        }
        payload = format!("<table><tbody><tr><td>level<td>{payload}</td></tr></tbody></table>");
    }
    let f = parse(&format!("<table><tbody><tr><td rowspan=0>key<td>first{}</tbody></table>", "<tr><td>item".repeat(1002)));
    let t = grid(&f.blocks);
    assert_eq!((t.rows.len(), t.rows[0][0].rowspan), (1003, 1000));
    for (index, row) in t.rows.iter().enumerate() {
        assert!(row.len() <= 2);
        assert_eq!(row[0].covered, (1..1000).contains(&index));
    }
}

#[test]
fn explicit_merge_can_extend_across_another_row() {
    let flow = parse(concat!(
        "<table><colgroup width=96 span=2></colgroup>",
        "<tr><td style='mso-yfti-vmerge:restart'>Start<td>One",
        "<tr><td style='mso-yfti-vmerge:continue' rowspan=2>Kept<td>Two",
        "<tr><td>Three</table>"
    ));
    let table = grid(&flow.blocks);
    assert_eq!(table.widths, [72., 72.]);
    assert!(table.rows[0][0].vmerge_restart);
    assert!(table.rows[1][0].covered);
    assert!(table.rows[2][0].synthetic_covered);
    assert_eq!(paragraph(&table.rows[2][1].blocks[0]).text(), "Three");
}

#[test]
fn crossing_spans_stop_at_the_first_occupied_column() {
    let flow = parse("<table><tr><td>1<td rowspan=3>2<td>3<tr><td colspan=8>4<td>5<tr><td>6<td>7</table>");
    let table = grid(&flow.blocks);
    assert_eq!(table.rows[1][0].colspan, 1);
    assert!(table.rows.iter().all(|row| row.len() == 3));
    assert_eq!(table.rows[0][1].rowspan, 3);
}
