//! Build a rectangular grid from row events. Track only outstanding spans,
//! including a zero rowspan whose end depends on the surrounding section.
use super::{
    css::{Style, css_len_pt},
    lex::Tag,
};
use crate::model::{self, Cell, FBlock, FTable, TableExtra};
use document_reader::{
    props::VAlign,
    table::{MAX_COLS, MAX_ROWS},
};

#[derive(Clone, Copy)]
struct Span {
    source: usize,
    index: usize,
    end: SpanEnd,
}

#[derive(Clone, Copy)]
enum SpanEnd {
    Row(usize),
    Group { limit: usize },
}

impl SpanEnd {
    fn includes(self, row: usize) -> bool {
        match self {
            Self::Row(end) | Self::Group { limit: end } => row < end,
        }
    }
}

#[derive(Default)]
struct OpenRow {
    cells: Vec<Cell>,
    pending: Option<Cell>,
    column: usize,
    height: Option<f32>,
}

enum ColumnGroup {
    AwaitingColumns { count: usize, width: f32 },
    WithColumns { width: f32 },
}

impl ColumnGroup {
    fn width(&self) -> f32 {
        match self {
            Self::AwaitingColumns { width, .. } | Self::WithColumns { width } => *width,
        }
    }
}

pub(super) struct Grid {
    table: FTable,
    row: Option<OpenRow>,
    spans: [Option<Span>; MAX_COLS],
    widths: [Option<f32>; MAX_COLS],
    explicit: Vec<f32>,
    columns: usize,
    group: Option<ColumnGroup>,
}

pub(super) fn length(tag: &Tag<'_>, style: &Style, key: &str) -> Option<f32> {
    style
        .get(key)
        .or_else(|| tag.get(key))
        .and_then(|s| css_len_pt(s).or_else(|| s.trim().parse::<f32>().ok().map(|px| px * 0.75)))
        .filter(|n| n.is_finite() && *n > 0.)
}

fn extent(tag: &Tag<'_>, key: &str) -> u32 {
    tag.get(key).and_then(|s| s.trim().parse().ok()).unwrap_or(1)
}
impl Grid {
    pub fn new(tag: &Tag<'_>, style: &Style) -> Self {
        let border = style.has_grid().unwrap_or_else(|| tag.get("border").is_some_and(|v| v.is_empty() || v.parse::<u32>().is_ok_and(|n| n > 0)));
        Self {
            table: FTable { rows: vec![], widths: vec![], borderless: !border, extra: None, kept: None, wrap: None },
            row: None,
            spans: [None; MAX_COLS],
            widths: [None; MAX_COLS],
            explicit: Vec::new(),
            columns: 0,
            group: None,
        }
    }
    pub fn start_columns(&mut self, tag: &Tag<'_>, style: &Style) {
        self.end_columns();
        let count = extent(tag, "span").max(1) as usize;
        self.group = Some(ColumnGroup::AwaitingColumns { count, width: length(tag, style, "width").unwrap_or_default() });
    }
    pub fn end_columns(&mut self) {
        if let Some(ColumnGroup::AwaitingColumns { count, width }) = self.group.take() {
            self.explicit.resize((self.explicit.len().saturating_add(count)).min(MAX_COLS), width);
        }
    }
    pub fn column(&mut self, tag: &Tag<'_>, style: &Style) {
        let n = (extent(tag, "span").max(1) as usize).min(MAX_COLS - self.explicit.len());
        let width = length(tag, style, "width").unwrap_or_else(|| self.group.as_ref().map_or(0., ColumnGroup::width));
        self.explicit.extend(std::iter::repeat_n(width, n));
        if n > 0
            && let Some(group @ ColumnGroup::AwaitingColumns { .. }) = &mut self.group
        {
            *group = ColumnGroup::WithColumns { width: group.width() };
        }
    }
    pub fn push(&mut self, block: FBlock) {
        if let Some(cell) = self.row.as_mut().and_then(|row| row.pending.as_mut()) {
            cell.blocks.push(block);
        }
    }
    pub fn start_row(&mut self, cells: &mut usize, height: Option<f32>) {
        self.end_row(cells);
        self.row = (self.table.rows.len() < MAX_ROWS).then(|| OpenRow { height, ..Default::default() });
    }
    fn covered(&mut self, cells: &mut usize, continuation: bool) -> Option<u32> {
        let row = self.row.as_mut()?;
        let y = self.table.rows.len();
        while row.column < MAX_COLS && *cells < model::MAX_TABLE_CELLS {
            let Some(span) = self.spans[row.column] else {
                break;
            };
            if !span.end.includes(y) || span.source == y {
                break;
            }
            let parent = self.table.rows.get_mut(span.source)?.get_mut(span.index)?;
            parent.rowspan = (y - span.source + 1) as u32;
            // Malformed markup can start a cell inside an existing span.
            let width = parent.colspan.min((MAX_COLS - row.column) as u32);
            if continuation && parent.vmerge_restart {
                return Some(width);
            }
            row.cells.push(Cell { covered: true, synthetic_covered: true, colspan: width, rowspan: 1, ..Default::default() });
            row.column += width as usize;
            *cells += 1;
        }
        None
    }
    pub fn start_cell(&mut self, tag: &Tag<'_>, style: &Style, cells: &mut usize) {
        self.end_cell();
        if self.row.is_none() {
            self.start_row(cells, None);
        }
        let merge = style.get("mso-yfti-vmerge").unwrap_or_default();
        let covered = merge.eq_ignore_ascii_case("continue");
        let vmerge_restart = merge.eq_ignore_ascii_case("restart");
        let inherited_width = self.covered(cells, covered);
        let Some(row) = self.row.as_mut() else { return };
        if row.column >= MAX_COLS || *cells >= model::MAX_TABLE_CELLS {
            return;
        }
        *cells += 1;
        let width = length(tag, style, "width");
        // Do not let a malformed span overwrite a merge from the preceding row.
        let vacant = self.spans[row.column..].iter().take_while(|slot| !slot.is_some_and(|span| span.end.includes(self.table.rows.len()))).count();
        let colspan = inherited_width.unwrap_or_else(|| extent(tag, "colspan").clamp(1, vacant.max(1) as u32));
        if colspan == 1 && self.widths[row.column].is_none() {
            self.widths[row.column] = width;
        }
        let rows = extent(tag, "rowspan").min(1000);
        if rows != 1 {
            let y = self.table.rows.len();
            let end = if rows == 0 { SpanEnd::Group { limit: y + 1000 } } else { SpanEnd::Row(y + rows as usize) };
            let active = Span { source: y, index: row.cells.len(), end };
            self.spans[row.column..row.column + colspan as usize].fill(Some(active));
        }
        let valign = style.vertical_align().or_else(|| match tag.get("valign")?.to_ascii_lowercase().as_str() {
            "top" => Some(VAlign::Top),
            "middle" | "center" => Some(VAlign::Center),
            "bottom" => Some(VAlign::Bottom),
            _ => None,
        });
        let shading = style.cell_shading();
        if style.has_grid() == Some(true) {
            self.table.borderless = false;
        }
        row.pending = Some(Cell {
            colspan,
            rowspan: 1,
            width,
            covered,
            vmerge_restart,
            valign,
            header: tag.name == "th",
            shading,
            borders: style.cell_borders(),
            ..Cell::default()
        });
    }
    pub fn end_cell(&mut self) {
        if let Some(row) = self.row.as_mut()
            && let Some(cell) = row.pending.take()
        {
            row.column += cell.colspan as usize;
            row.cells.push(cell);
        }
    }
    pub fn end_row(&mut self, cells: &mut usize) {
        self.end_cell();
        self.covered(cells, false);
        if let Some(row) = self.row.take()
            && !row.cells.is_empty()
        {
            if row.height.is_some() || self.table.extra.is_some() {
                let extra = self.table.extra.get_or_insert_with(|| Box::new(TableExtra {
                    heights: vec![None; self.table.rows.len()],
                    ..Default::default()
                }));
                extra.heights.push(row.height.map(|height| (height, false)));
            }
            self.table.rows.push(row.cells);
            self.columns = self.columns.max(row.column);
        }
    }
    pub fn group_break(&mut self, cells: &mut usize) {
        self.end_row(cells);
        for slot in &mut self.spans {
            if slot.is_some_and(|span| matches!(span.end, SpanEnd::Group { .. })) {
                *slot = None;
            }
        }
    }
    pub fn finish(mut self, cells: &mut usize) -> Option<FTable> {
        self.end_row(cells);
        if self.table.rows.is_empty() {
            return None;
        }
        self.end_columns();
        let given = self.explicit.iter().take(self.columns).copied().filter(|v| *v > 0.);
        let count = given.clone().count();
        if count > 0 {
            let average = (given.map(f64::from).sum::<f64>() / count as f64) as f32;
            self.explicit.resize(self.columns, 0.);
            for w in &mut self.explicit {
                if *w <= 0. {
                    *w = average;
                }
            }
            self.table.widths = self.explicit;
            return Some(self.table);
        }
        for i in 0..self.columns {
            let width = self.widths[i];
            let Some(width) = width else {
                self.table.widths.clear();
                break;
            };
            self.table.widths.push(width);
        }
        Some(self.table)
    }
}
