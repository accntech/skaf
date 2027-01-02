//! A self-contained table for pasting a worksheet selection into other apps.
use std::fmt::Write as _;

use formats::html::esc;

use super::{CellKind, CellMerge, CellStyle, FormattedCell, WorkbookSession};
use crate::{BorderEdge, BorderStyle, HorizontalAlign, VerticalAlign};

const MAX_CELLS: u64 = 16_384;
const MAX_BYTES: usize = 8 << 20;

#[derive(Clone, Copy)]
struct Span {
    source: (u32, u32),
    first: (usize, usize),
    end: (usize, usize),
}

impl WorkbookSession {
    /// Format the visible cells as an HTML table. A single merged cell carries
    /// its whole layout, even when the selection was made at just its anchor.
    /// An unsupported or oversized selection can still be copied as plain text.
    pub fn clipboard_html(
        &self,
        sheet: usize,
        mut range: CellMerge,
        override_width: impl Fn(u32) -> Option<f64>,
    ) -> Option<String> {
        let layout = self.sheet_layout(sheet)?;
        if range.first_row == range.last_row
            && range.first_col == range.last_col
            && let Some(merge) = layout
                .merges
                .iter()
                .find(|merge| merge.contains(range.first_row, range.first_col))
        {
            range = *merge;
        }
        let height = u64::from(range.last_row.checked_sub(range.first_row)?) + 1;
        let width = u64::from(range.last_col.checked_sub(range.first_col)?) + 1;
        if height.saturating_mul(width) > MAX_CELLS
            || range.last_row >= super::grid::MAX_ROWS
            || range.last_col >= super::grid::MAX_COLUMNS
        {
            return None;
        }
        let rows: Vec<_> = (range.first_row..=range.last_row)
            .filter(|row| layout.row_height_px(*row) > 0.)
            .collect();
        let columns: Vec<_> = (range.first_col..=range.last_col)
            .filter(|col| layout.col_width_px(*col) > 0.)
            .collect();
        if rows.is_empty() || columns.is_empty() {
            return None;
        }
        let widths: Vec<_> = columns
            .iter()
            .map(|&col| {
                let px = override_width(col)
                    .filter(|width| width.is_finite() && *width > 0.)
                    .unwrap_or_else(|| layout.col_width_px(col));
                px * 0.75
            })
            .collect();
        let spans = visible_spans(&rows, &columns, &layout.merges)?;
        let width = widths.iter().sum::<f64>();
        let mut html = format!(
            "<table cellspacing=\"0\" style=\"border-collapse:collapse;table-layout:fixed;width:{width:.2}pt\"><colgroup>"
        );
        for width in &widths {
            let _ = write!(html, "<col style=\"width:{width:.2}pt\">");
        }
        html.push_str("</colgroup><tbody>");

        let default = CellStyle::default();
        for (y, &row) in rows.iter().enumerate() {
            let height = layout.row_height_px(row) * 0.75;
            let _ = write!(html, "<tr style=\"height:{height:.2}pt\">");
            for (x, &col) in columns.iter().enumerate() {
                let (source, end) = match spans[y * columns.len() + x] {
                    Some(span) if span.first == (y, x) => (span.source, span.end),
                    Some(_) => continue,
                    None => ((row, col), (y + 1, x + 1)),
                };
                let value = self.formatted_cell(sheet, source.0, source.1).ok()?;
                let style = self
                    .resolved_cell_style(sheet, source.0, source.1)
                    .unwrap_or(&default);
                let width = widths[x..end.1].iter().sum();
                if value
                    .as_ref()
                    .is_some_and(|cell| cell.text.len() > MAX_BYTES.saturating_sub(html.len()))
                {
                    return None;
                }
                write_cell(
                    &mut html,
                    value.as_ref(),
                    style,
                    width,
                    end.0 - y,
                    end.1 - x,
                );
                if html.len() > MAX_BYTES - "</tr></tbody></table>".len() {
                    return None;
                }
            }
            html.push_str("</tr>");
        }
        html.push_str("</tbody></table>");
        (html.len() <= MAX_BYTES).then_some(html)
    }
}

fn visible_spans(rows: &[u32], columns: &[u32], merges: &[CellMerge]) -> Option<Vec<Option<Span>>> {
    let mut spans = vec![None; rows.len() * columns.len()];
    for merge in merges {
        let top = rows.partition_point(|&row| row < merge.first_row);
        let bottom = rows.partition_point(|&row| row <= merge.last_row);
        let left = columns.partition_point(|&col| col < merge.first_col);
        let right = columns.partition_point(|&col| col <= merge.last_col);
        if top >= bottom || left >= right {
            continue;
        }
        let span = Span {
            // A partial selection must never copy text from outside the selection.
            source: (
                merge.first_row.max(rows[0]),
                merge.first_col.max(columns[0]),
            ),
            first: (top, left),
            end: (bottom, right),
        };
        for row in top..bottom {
            let cells = &mut spans[row * columns.len() + left..row * columns.len() + right];
            if cells.iter().any(Option::is_some) {
                return None;
            }
            cells.fill(Some(span));
        }
    }
    Some(spans)
}

fn write_cell(
    html: &mut String,
    value: Option<&FormattedCell>,
    style: &CellStyle,
    width: f64,
    rows: usize,
    columns: usize,
) {
    html.push_str("<td");
    if rows > 1 {
        let _ = write!(html, " rowspan=\"{rows}\"");
    }
    if columns > 1 {
        let _ = write!(html, " colspan=\"{columns}\"");
    }
    let horizontal = match style.alignment.horizontal {
        HorizontalAlign::Center | HorizontalAlign::CenterContinuous => "center",
        HorizontalAlign::Right => "right",
        HorizontalAlign::Justify | HorizontalAlign::Distributed => "justify",
        HorizontalAlign::General if value.is_some_and(|cell| cell.kind == CellKind::Number) => {
            "right"
        }
        HorizontalAlign::General if value.is_some_and(|cell| cell.kind == CellKind::Boolean) => {
            "center"
        }
        _ => "left",
    };
    let vertical = match style.alignment.vertical {
        VerticalAlign::Top | VerticalAlign::Justify | VerticalAlign::Distributed => "top",
        VerticalAlign::Center => "middle",
        VerticalAlign::Bottom => "bottom",
    };
    let _ = write!(
        html,
        " style=\"width:{width:.2}pt;padding:0 2pt;text-align:{horizontal};vertical-align:{vertical};"
    );
    if let Some(color) = style.fill {
        let _ = write!(html, "background-color:#{:06x};", color & 0xff_ffff);
    }
    for (side, edge) in [
        ("top", style.borders.top),
        ("right", style.borders.right),
        ("bottom", style.borders.bottom),
        ("left", style.borders.left),
    ] {
        if let Some(edge) = edge {
            write_border(html, side, edge);
        }
    }
    html.push_str("\"><span style=\"white-space:pre-wrap;");
    write_font(html, style, value.and_then(|cell| cell.format_color));
    html.push_str("\">");
    if let Some(value) = value.filter(|cell| !cell.text.is_empty()) {
        let text = value.text.replace("\r\n", "\n").replace('\r', "\n");
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                html.push_str("<br>");
            }
            html.push_str(&esc(line));
        }
    } else {
        html.push_str("&nbsp;");
    }
    html.push_str("</span></td>");
}

fn write_border(html: &mut String, side: &str, edge: BorderEdge) {
    let (width, line) = match edge.style {
        BorderStyle::Hair => (0.25, "solid"),
        BorderStyle::Thin => (0.75, "solid"),
        BorderStyle::Medium => (1.5, "solid"),
        BorderStyle::Thick => (2.25, "solid"),
        BorderStyle::Double => (2.25, "double"),
        BorderStyle::Dotted => (0.75, "dotted"),
        BorderStyle::MediumDashed | BorderStyle::MediumDashDot | BorderStyle::MediumDashDotDot => {
            (1.5, "dashed")
        }
        _ => (0.75, "dashed"),
    };
    let color = edge.color.unwrap_or(0) & 0xff_ffff;
    let _ = write!(html, "border-{side}:{width}pt {line} #{color:06x};");
}

fn write_font(html: &mut String, style: &CellStyle, value_color: Option<u32>) {
    let font = &style.font;
    if let Some(family) = &font.family {
        // Quote the family in CSS and escape characters that can end the string.
        let mut quoted = String::from("'");
        for ch in family.chars() {
            if ch == '\'' || ch == '\\' || ch.is_control() {
                let _ = write!(quoted, "\\{:x} ", ch as u32);
            } else {
                quoted.push(ch);
            }
        }
        quoted.push('\'');
        let _ = write!(html, "font-family:{};", esc(&quoted));
    }
    if let Some(size) = font.size_pt.filter(|size| size.is_finite() && *size > 0.) {
        let _ = write!(html, "font-size:{size}pt;");
    }
    if let Some(color) = value_color.or(font.color) {
        let _ = write!(html, "color:#{:06x};", color & 0xff_ffff);
    }
    if font.bold {
        html.push_str("font-weight:bold;");
    }
    if font.italic {
        html.push_str("font-style:italic;");
    }
    match (font.underline, font.strike) {
        (true, true) => html.push_str("text-decoration:underline line-through;"),
        (true, false) => html.push_str("text-decoration:underline;"),
        (false, true) => html.push_str("text-decoration:line-through;"),
        (false, false) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, DimensionChange, Error, MergeMode, WorksheetAxis};

    #[test]
    fn clipboard_html_keeps_worksheet_layout_and_displayed_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let title = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 0,
            last_col: 2,
        };
        book.set_cell(0, 0, 0, CellValue::Text("Sales & <returns>"))?;
        book.merge_and_center(0, title)?;
        book.set_cell(0, 1, 0, CellValue::Text("Retail\nOrders"))?;
        book.merge_cells(
            0,
            CellMerge {
                first_row: 1,
                first_col: 0,
                last_row: 2,
                last_col: 0,
            },
            MergeMode::Cells,
        )?;
        book.set_cell(0, 1, 1, CellValue::Number(1234.5))?;
        book.set_cell(0, 2, 1, CellValue::Formula("B2/10"))?;
        book.set_cell(0, 1, 2, CellValue::Text("Paid"))?;
        book.set_cell(0, 2, 2, CellValue::Text("Due"))?;
        book.set_cell(0, 3, 1, CellValue::Text("Hidden"))?;
        book.change_dimensions(
            &[0],
            WorksheetAxis::Column,
            0..=0,
            DimensionChange::Resize(160.),
        )?;
        book.change_dimensions(
            &[0],
            WorksheetAxis::Column,
            1..=1,
            DimensionChange::Resize(128.),
        )?;
        book.change_dimensions(
            &[0],
            WorksheetAxis::Row,
            0..=0,
            DimensionChange::Resize(40.),
        )?;
        book.change_dimensions(&[0], WorksheetAxis::Row, 3..=3, DimensionChange::Hide)?;

        book.format_cells(0, (0, 0), (0, 0), |style| {
            style.fill = Some(0xdbeafe);
            style.font.family = Some("Arial".into());
            style.font.size_pt = Some(16.);
            style.font.bold = true;
            style.borders.bottom = Some(BorderEdge {
                style: BorderStyle::Thin,
                color: Some(0x234567),
            });
        })?;
        book.format_cells(0, (1, 1), (2, 1), |style| {
            style.set_number_format("$#,##0.00");
            style.fill = Some(0xfef3c7);
        })?;

        let html = book
            .clipboard_html(
                0,
                CellMerge {
                    last_row: 3,
                    ..title
                },
                |_| None,
            )
            .ok_or(Error::Edit("Missing worksheet HTML"))?;
        for expected in [
            "width:264.00pt",
            "<col style=\"width:120.00pt\">",
            "<col style=\"width:96.00pt\">",
            "<tr style=\"height:30.00pt\">",
            "colspan=\"3\"",
            "rowspan=\"2\"",
            "text-align:center",
            "text-align:right",
            "background-color:#dbeafe",
            "border-bottom:0.75pt solid #234567",
            "font-family:'Arial';font-size:16pt;font-weight:bold;",
            "Sales &amp; &lt;returns&gt;",
            "Retail<br>Orders",
            "$1,234.50",
            "$123.45",
        ] {
            assert!(html.contains(expected), "missing {expected}: {html}");
        }
        assert!(!html.contains("Hidden"));
        assert_eq!(html.matches("<tr ").count(), 3);

        let single = CellMerge {
            last_col: 0,
            ..title
        };
        assert!(
            book.clipboard_html(0, single, |_| None)
                .is_some_and(|markup| markup.contains("colspan=\"3\""))
        );
        let clipped = CellMerge {
            first_col: 1,
            ..title
        };
        assert!(
            book.clipboard_html(0, clipped, |_| None)
                .is_some_and(|markup| !markup.contains("Sales"))
        );

        if let Some(path) = std::env::var_os("SKAF_CLIPBOARD_HTML_PROOF") {
            let path = std::path::PathBuf::from(path);
            std::fs::write(path.with_extension("html"), html)?;
            std::fs::write(path.with_extension("xlsx"), book.save_bytes()?)?;
        }
        Ok(())
    }
}
