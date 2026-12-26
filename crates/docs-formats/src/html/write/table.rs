//! Table cells and vertical merges.

use std::fmt::Write;

use skaf_docs_reader_model::props::VAlign;

use crate::model::{Cell, FBlock, FTable, Kind, Para};

use super::{ParagraphStyle, Style, blocks, inline};

pub(super) fn append(html: &mut String, table: &FTable, depth: usize) {
    html.push_str("<table style=\"border-collapse:collapse\">\n");
    if !table.widths.is_empty() {
        html.push_str("<colgroup>\n");
        for width in &table.widths {
            let _ = writeln!(html, "<col style=\"width:{width:.2}pt\">");
        }
        html.push_str("</colgroup>\n");
    }
    let has_merges = table.rows.iter().flatten().any(|cell| cell.covered && !cell.vmerge_restart);
    let row_spans = has_merges.then(|| row_spans(table));
    let mut spans = row_spans.into_iter().flatten();
    for row in &table.rows {
        html.push_str("<tr>");
        for cell in row {
            let span = spans.next().unwrap_or_else(|| cell.rowspan.clamp(1, 1_000));
            if span != 0 {
                write_cell(html, cell, span, table.borderless, depth);
            }
        }
        html.push_str("</tr>\n");
    }
    html.push_str("</table>\n");
}

#[derive(Clone, Copy)]
struct Merge {
    start_column: usize,
    width: usize,
    first: usize,
    height: u32,
}

/// Match against the previous row in column order. Keep the anchor for every
/// continuing merge so each cell and each covered placeholder is visited once.
fn row_spans(table: &FTable) -> Vec<u32> {
    let mut spans: Vec<u32> = Vec::with_capacity(table.rows.iter().map(Vec::len).sum());
    let mut above: Vec<Merge> = Vec::new();
    let mut current = Vec::new();
    for row in &table.rows {
        let mut column = 0usize;
        let mut previous = above.iter().peekable();
        for cell in row {
            let width = cell.colspan.clamp(1, 63) as usize;
            while previous.peek().is_some_and(|entry| entry.start_column < column) {
                previous.next();
            }
            let anchor = if cell.covered && !cell.vmerge_restart {
                previous.peek().copied().filter(|entry| entry.start_column == column && entry.width == width)
            } else {
                None
            };
            if let Some(&anchor) = anchor {
                let height = anchor.height.saturating_add(1);
                spans[anchor.first] = spans[anchor.first].max(height);
                spans.push(0);
                current.push(Merge { height, ..anchor });
            } else {
                current.push(Merge { start_column: column, width, first: spans.len(), height: 1 });
                spans.push(cell.rowspan.clamp(1, 1_000));
            }
            column = column.saturating_add(width);
        }
        std::mem::swap(&mut above, &mut current);
        current.clear();
    }
    spans
}

fn write_cell(html: &mut String, cell: &Cell, span: u32, borderless: bool, depth: usize) {
    let tag = if cell.header { "th" } else { "td" };
    html.push('<');
    html.push_str(tag);
    if cell.colspan > 1 {
        let _ = write!(html, " colspan=\"{}\"", cell.colspan);
    }
    if span > 1 {
        let _ = write!(html, " rowspan=\"{span}\"");
    }
    let valign = match cell.valign {
        Some(VAlign::Center) => "middle",
        Some(VAlign::Bottom) => "bottom",
        _ => "top",
    };
    let mut style = Style::new(html);
    if !borderless {
        style.set("border", "1px solid #999");
    }
    style.set("padding", "4px 6px");
    style.set("vertical-align", valign);
    if let Some(width) = cell.width {
        style.point("width", width, true);
    }
    if let Some(shading) = cell.shading {
        style.color("background-color", shading);
    }
    let simple = single_paragraph(&cell.blocks);
    if let Some((_, traits)) = &simple
        && let Some(align) = traits.align
    {
        style.set("text-align", align);
    }
    style.finish();
    html.push('>');
    if let Some((para, _)) = simple {
        inline::append(html, &para.inlines, false);
    } else {
        html.push('\n');
        blocks(html, &cell.blocks, depth, false);
    }
    let _ = write!(html, "</{tag}>");
}

fn single_paragraph(source: &[FBlock]) -> Option<(&Para, ParagraphStyle)> {
    let [FBlock::Paragraph(para)] = source else { return None };
    let traits = ParagraphStyle::new(para);
    (para.kind == Kind::Normal && para.list.is_none() && !traits.breaks_page && traits.background.is_none()).then_some((para, traits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_tracks_its_origin_until_the_grid_changes() {
        let origin = Cell { colspan: 2, ..Default::default() };
        let covered = Cell { covered: true, ..origin.clone() };
        let restart = Cell { vmerge_restart: true, ..covered.clone() };
        let narrower = Cell { colspan: 1, ..covered.clone() };
        let table = FTable {
            rows: vec![
                vec![origin, Cell::default()],
                vec![covered.clone(), Cell::default()],
                vec![covered.clone(), Cell::default()],
                vec![restart, Cell::default()],
                vec![covered, Cell::default()],
                vec![narrower, Cell::default()],
            ],
            ..Default::default()
        };
        assert_eq!(row_spans(&table), [3, 1, 0, 1, 0, 1, 2, 1, 0, 1, 1, 1]);
    }
}
