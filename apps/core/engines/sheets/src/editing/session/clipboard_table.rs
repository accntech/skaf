//! Import the grid and cell formatting of a rich clipboard table.
use std::collections::BTreeMap;

use document_reader::{
    Align, Rgb,
    props::{Border, BorderStyle as DocumentBorder, VAlign},
};
use formats::model::{Cell, FBlock, Flow, FlowOpts, Fmt, Inline};

use super::{CellEdit, CellMerge, CellValue, DimensionChange, MergeMode, WorkbookSession, grid};
use crate::{
    BorderEdge, BorderStyle, CellBorders, CellStyle, Error, FontStyle, HorizontalAlign,
    VerticalAlign,
};

mod number;

const MAX_CELLS: usize = 16_384;
const MAX_BYTES: usize = 8 << 20;

#[derive(Clone)]
pub struct ClipboardTable {
    cells: Vec<(TableValue, CellStyle)>,
    columns: u32,
    widths: Vec<(u32, f64)>,
    heights: Vec<(u32, f64)>,
    merges: Vec<CellMerge>,
}

#[derive(Clone)]
enum TableValue {
    Blank,
    Number(f64),
    Text(String),
}

impl ClipboardTable {
    /// Recognize one table, allowing the empty paragraphs Word adds around it.
    /// RTF takes priority because Word preserves table geometry in that format.
    pub fn read(html: Option<&str>, rtf: Option<&[u8]>) -> Option<Self> {
        rtf.filter(|bytes| bytes.len() <= MAX_BYTES)
            .and_then(|bytes| {
                formats::rtf::parse_with_options(
                    bytes,
                    FlowOpts {
                        chars: true,
                        paras: true,
                        ..Default::default()
                    },
                )
                .ok()
            })
            .and_then(Self::from_flow)
            .or_else(|| {
                let html = html.filter(|html| html.len() <= MAX_BYTES)?;
                Self::from_flow(formats::html::parse(html))
            })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.cells.len() as u32 / self.columns, self.columns)
    }

    fn from_flow(flow: Flow) -> Option<Self> {
        let mut blocks = flow.blocks.into_iter().filter(|block| match block {
            FBlock::Paragraph(para) => !para.text().trim().is_empty(),
            FBlock::Grid(_) => true,
        });
        let FBlock::Grid(table) = blocks.next()? else {
            return None;
        };
        if blocks.next().is_some() {
            return None;
        }
        let columns = table
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.colspan.max(1) as usize)
                    .sum::<usize>()
            })
            .max()?;
        let rows = table.rows.len();
        if columns == 0 || rows.saturating_mul(columns) > MAX_CELLS {
            return None;
        }

        let widths = table
            .widths
            .iter()
            .take(columns)
            .enumerate()
            .filter_map(|(col, &width)| dimension_px(width, 1785.).map(|px| (col as u32, px)))
            .collect();
        let heights = table
            .extra
            .iter()
            .flat_map(|extra| extra.heights.iter().take(rows))
            .enumerate()
            .filter_map(|(row, height)| {
                dimension_px(height.as_ref()?.0, 1200.).map(|px| (row as u32, px))
            })
            .collect();

        let mut cells = vec![(TableValue::Blank, CellStyle::default()); rows * columns];
        let mut merges = Vec::new();
        let mut covered = vec![false; cells.len()];
        let mut size = 0usize;
        for (row, source) in table.rows.into_iter().enumerate() {
            let mut col = 0;
            for cell in source {
                let span = cell.colspan.max(1) as usize;
                let end_col = col + span;
                if cell.covered {
                    if !covered[row * columns + col..row * columns + end_col]
                        .iter()
                        .all(|&value| value)
                    {
                        return None;
                    }
                    col = end_col;
                    continue;
                }
                let end_row = (row + cell.rowspan.max(1) as usize).min(rows);
                let text = cell.text();
                size = size.saturating_add(text.len());
                if size > MAX_BYTES || text.encode_utf16().count() > formats::sheet::MAX_CELL_CHARS
                {
                    return None;
                }
                let mut style = cell_style(&cell, &text);
                let value = if text.is_empty() {
                    TableValue::Blank
                } else if let Some(number) = number::read(&text, &mut style) {
                    TableValue::Number(number)
                } else {
                    TableValue::Text(text)
                };
                cells[row * columns + col] = (value, style);
                for y in row..end_row {
                    let slice = &mut covered[y * columns + col..y * columns + end_col];
                    if slice.iter().any(|&value| value) {
                        return None;
                    }
                    slice.fill(true);
                }
                if span > 1 || end_row > row + 1 {
                    let merge = CellMerge {
                        first_row: row as u32,
                        first_col: col as u32,
                        last_row: end_row as u32 - 1,
                        last_col: end_col as u32 - 1,
                    };
                    if merge.area() > CellMerge::MAX_INDEXED_CELLS {
                        return None;
                    }
                    merges.push(merge);
                }
                col = end_col;
            }
        }
        Some(Self {
            cells,
            columns: columns as u32,
            widths,
            heights,
            merges,
        })
    }
}

impl WorkbookSession {
    /// Replace a rectangle on each target sheet as one edit. A protected or
    /// partially overlapping destination leaves the entire workbook intact.
    pub fn paste_clipboard_table(
        &mut self,
        sheets: &[usize],
        start: (u32, u32),
        table: &ClipboardTable,
    ) -> Result<(), Error> {
        let (rows, columns) = table.dimensions();
        grid::coordinate(start.0, start.1)?;
        if rows > grid::MAX_ROWS - start.0
            || columns > grid::MAX_COLUMNS - start.1
            || table.cells.len().saturating_mul(sheets.len()) > MAX_CELLS
        {
            return Err(Error::Edit(
                "The pasted table is too large for the selected sheets.",
            ));
        }
        let target = CellMerge {
            first_row: start.0,
            first_col: start.1,
            last_row: start.0 + rows - 1,
            last_col: start.1 + columns - 1,
        };
        let widths = table
            .widths
            .iter()
            .map(|&(col, px)| (start.1 + col, px))
            .collect::<Vec<_>>();
        let heights = table
            .heights
            .iter()
            .map(|&(row, px)| (start.0 + row, DimensionChange::Resize(px)))
            .collect::<BTreeMap<_, _>>();
        let mut next = self.clone();
        for &sheet in sheets {
            let layout = next.sheet_layout(sheet).ok_or(Error::UnsupportedEdit)?;
            let mut overlapping = layout
                .merges
                .iter()
                .filter(|merge| merge.overlaps(target))
                .peekable();
            if overlapping.peek().is_some() {
                if overlapping.any(|merge| {
                    !target.contains(merge.first_row, merge.first_col)
                        || !target.contains(merge.last_row, merge.last_col)
                }) {
                    return Err(Error::Edit(
                        "The pasted table would split an existing merged cell.",
                    ));
                }
                next.unmerge_selection(sheet, target)?;
            }

            let mut edits = Vec::with_capacity(table.cells.len());
            let mut styles = Vec::with_capacity(table.cells.len());
            for (index, (value, style)) in table.cells.iter().enumerate() {
                let row = start.0 + index as u32 / columns;
                let col = start.1 + index as u32 % columns;
                let value = match value {
                    TableValue::Blank => CellValue::Blank,
                    TableValue::Number(number) => CellValue::Number(*number),
                    TableValue::Text(text) => CellValue::Text(text),
                };
                edits.push(CellEdit {
                    sheet,
                    row,
                    column: col,
                    value,
                });
                styles.push((row, col, style.clone()));
            }
            next.edit_cells(&edits)?;
            next.set_cell_styles(sheet, styles)?;
            for merge in &table.merges {
                next.merge_cells(
                    sheet,
                    CellMerge {
                        first_row: start.0 + merge.first_row,
                        first_col: start.1 + merge.first_col,
                        last_row: start.0 + merge.last_row,
                        last_col: start.1 + merge.last_col,
                    },
                    MergeMode::Cells,
                )?;
            }
            next.paste_column_widths(sheet, &widths)?;
        }
        next.paste_row_heights(sheets, &heights)?;
        *self = next;
        Ok(())
    }
}

fn dimension_px(points: f32, limit: f64) -> Option<f64> {
    (points.is_finite() && points > 0.).then(|| (f64::from(points) * 4. / 3.).clamp(4., limit))
}

fn rgb(Rgb(red, green, blue): Rgb) -> u32 {
    u32::from_be_bytes([0, red, green, blue])
}

fn cell_style(cell: &Cell, text: &str) -> CellStyle {
    let mut style = CellStyle {
        fill: cell.shading.map(rgb),
        ..Default::default()
    };
    style.alignment.wrap_text = text.contains('\n');
    style.alignment.vertical = match cell.valign {
        Some(VAlign::Top) => VerticalAlign::Top,
        Some(VAlign::Center) => VerticalAlign::Center,
        _ => VerticalAlign::Bottom,
    };
    if let Some(borders) = &cell.borders {
        let [top, right, bottom, left] = borders.outer.map(sheet_border);
        style.borders = CellBorders {
            top,
            left,
            bottom,
            right,
        };
    }
    if let Some(para) = cell.blocks.iter().find_map(|block| match block {
        FBlock::Paragraph(para) if !para.textless() => Some(para),
        _ => None,
    }) {
        style.alignment.horizontal = match para.align.map(|align| align.visual(para.rtl)) {
            Some(Align::Center) => HorizontalAlign::Center,
            Some(Align::Right) => HorizontalAlign::Right,
            Some(Align::Justify) => HorizontalAlign::Justify,
            Some(Align::Distribute) => HorizontalAlign::Distributed,
            _ => HorizontalAlign::Left,
        };
        if let Some(format) = para.inlines.iter().find_map(|run| match run {
            Inline::Text(text, fmt)
            | Inline::Control { text, fmt, .. }
            | Inline::Field {
                result: text, fmt, ..
            } if !text.trim().is_empty() => Some(fmt),
            _ => None,
        }) {
            style.font = sheet_font(format);
        }
    }
    style
}

fn sheet_font(format: &Fmt) -> FontStyle {
    FontStyle {
        family: format.font.as_deref().map(str::to_owned),
        size_pt: format.size,
        bold: format.bold,
        italic: format.italic,
        underline: format.underline,
        strike: format.strike,
        color: format.color.map(rgb),
    }
}

fn sheet_border(border: Option<Border>) -> Option<BorderEdge> {
    let border = border.filter(|border| border.is_visible())?;
    let style = match border.style {
        DocumentBorder::Double | DocumentBorder::Triple => BorderStyle::Double,
        DocumentBorder::Dotted => BorderStyle::Dotted,
        DocumentBorder::Dashed | DocumentBorder::DashSmallGap => BorderStyle::Dashed,
        DocumentBorder::DotDash | DocumentBorder::DashDotStroked => BorderStyle::DashDot,
        DocumentBorder::DotDotDash => BorderStyle::DashDotDot,
        _ if border.metrics.width >= 2. => BorderStyle::Thick,
        _ if border.metrics.width >= 1. => BorderStyle::Medium,
        _ if border.metrics.width < 0.5 => BorderStyle::Hair,
        _ => BorderStyle::Thin,
    };
    Some(BorderEdge {
        style,
        color: border.color.map(rgb),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pastes_clipboard_table_layout_atomically() -> Result<(), Box<dyn std::error::Error>> {
        let html = r#"<table><colgroup><col width="160"><col width="80"></colgroup>
          <tr style="height:30pt"><td colspan="2" style="text-align:center;background-color:#dbeafe;border-bottom:1pt solid #234567"><b>Sales</b></td></tr>
          <tr><td rowspan="2">Retail<br>Orders</td><td style="text-align:right;border-right:1pt solid #345678">=1+1</td></tr>
          <tr height="32"><td>Due</td></tr></table>"#;
        let table =
            ClipboardTable::read(Some(html), None).ok_or(Error::Edit("Missing HTML table"))?;
        let bytes = crate::new_workbook()?;
        let mut book = WorkbookSession::open(bytes.into())?;
        book.set_cell(0, 3, 1, CellValue::Text("Replaced"))?;
        book.set_cell(0, 4, 1, CellValue::Text("Cleared by the vertical merge"))?;
        book.paste_clipboard_table(&[0], (2, 1), &table)?;

        let saved = book.save_bytes()?;
        let mut book = WorkbookSession::open(saved.into())?;
        let layout = book.sheet_layout(0).ok_or(Error::UnsupportedEdit)?;
        assert!((layout.col_width_px(1) - 160.).abs() < 1.);
        assert!((layout.col_width_px(2) - 80.).abs() < 1.);
        assert_eq!(layout.row_height_px(2), 40.);
        assert_eq!(layout.row_height_px(4), 32.);
        assert_eq!(layout.merge_at(2, 2).map(|merge| merge.first_col), Some(1));
        assert_eq!(layout.merge_at(4, 1).map(|merge| merge.first_row), Some(3));
        let title = book.cell_style(0, 2, 1).ok_or(Error::UnsupportedEdit)?;
        assert_eq!(title.fill, Some(0xdbeafe));
        assert_eq!(
            title.borders.bottom.and_then(|edge| edge.color),
            Some(0x234567)
        );
        assert_eq!(title.alignment.horizontal, HorizontalAlign::Center);
        assert!(title.font.bold);
        assert_eq!(
            book.grid_cell(0, 3, 1)?.map(|cell| cell.text),
            Some("Retail\nOrders".into())
        );
        let literal = book.cell(0, 3, 2)?;
        assert_eq!(
            book.grid_cell(0, 3, 2)?.map(|cell| cell.text),
            Some("=1+1".into())
        );
        assert!(literal.formula.is_none());
        let literal_style = book.cell_style(0, 3, 2).ok_or(Error::UnsupportedEdit)?;
        assert_eq!(
            literal_style.borders.right.and_then(|edge| edge.color),
            Some(0x345678)
        );
        assert!(literal_style.borders.left.is_none());
        assert!(book.grid_cell(0, 4, 1)?.is_none());

        let before = book.save_bytes()?;
        assert!(book.paste_clipboard_table(&[0], (4, 1), &table).is_err());
        assert_eq!(book.save_bytes()?, before);
        Ok(())
    }

    #[test]
    fn reads_rtf_table_layout() -> Result<(), Box<dyn std::error::Error>> {
        let rtf = br"{\rtf1\ansi\trowd\trrh600\cellx2400\cellx3600\intbl North\cell 42\cell\row}";
        let table =
            ClipboardTable::read(None, Some(rtf)).ok_or(Error::Edit("Missing RTF table"))?;
        assert_eq!(table.dimensions(), (1, 2));
        assert_eq!(table.heights, [(0, 40.)]);
        assert_eq!(table.widths, [(0, 160.), (1, 80.)]);
        Ok(())
    }

    #[test]
    fn saves_pasted_word_amounts_as_numbers_with_their_display_format() -> Result<(), Error> {
        use crate::CellKind;

        let examples = [
            ("$1,234.50", Some(1234.5)),
            ("(₱ 25.50)", Some(-25.5)),
            ("42", Some(42.)),
            ("12.50%", Some(0.125)),
            ("10.500", Some(10.5)),
            ("1,234.50", Some(1234.5)),
            ("001234", None),
            ("1234567890123456", None),
            ("1,23", None),
            ("=1+1", None),
        ];
        let rows: String = examples
            .iter()
            .map(|(text, _)| format!("<tr><td>{text}</td></tr>"))
            .collect();
        let html = format!("<table>{rows}</table>");
        let table =
            ClipboardTable::read(Some(&html), None).ok_or(Error::Edit("Missing HTML table"))?;
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.paste_clipboard_table(&[0], (0, 0), &table)?;
        book.edit_cell(0, 0, 1, CellValue::Formula("SUM(A1:A10)"))?;
        let book = WorkbookSession::open(book.save_bytes()?.into())?;
        for (row, (text, value)) in examples.into_iter().enumerate() {
            let row = row as u32;
            let cell = book
                .grid_cell(0, row, 0)?
                .ok_or(Error::Edit("Missing pasted value"))?;
            let formatted = book
                .formatted_cell(0, row, 0)?
                .ok_or(Error::Edit("Missing pasted display value"))?;
            assert_eq!(formatted.text, text);
            if let Some(number) = value {
                assert_eq!(cell.kind, CellKind::Number);
                assert_eq!(cell.text.parse::<f64>().ok(), Some(number));
            } else {
                assert_eq!(cell.kind, CellKind::Text);
                assert!(book.cell(0, row, 0)?.formula.is_none());
            }
        }
        let total = book
            .grid_cell(0, 0, 1)?
            .ok_or(Error::Edit("Missing SUM result"))?;
        assert_eq!(total.kind, CellKind::Number);
        assert_eq!(total.text, "2496.125");
        Ok(())
    }
}
