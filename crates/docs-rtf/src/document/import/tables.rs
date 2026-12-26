use std::collections::HashSet;

use super::*;

const COLS: usize = 63;
const ROWS: usize = 32_768;

#[derive(Default)]
struct Format {
    end: Option<i32>,
    props: skaf_docs_reader_model::props::CellProps,
    join: bool,
}

#[derive(Default)]
struct Record {
    indent: i32,
    row: Row,
    ends: Vec<i32>,
    borders: Option<skaf_docs_reader_model::props::Borders>,
    rtl: bool,
}

#[derive(Default)]
pub(super) struct Grid {
    pub(super) cell: Blocks,
    pub(super) neutral: bool,
    rtl: bool,
    pub(super) row_open: bool,
    indent: i32,
    format: Format,
    formats: Vec<Format>,
    row: Row,
    ends: Vec<i32>,
    records: Vec<Record>,
    cells: Vec<Blocks>,
    cell_border: Option<Edge>,
    row_border: Option<Edge>,
    row_borders: Option<skaf_docs_reader_model::props::Borders>,
}

impl Grid {
    pub(super) fn begin(&mut self) {
        // Row definitions can be repeated after nested content and before the row mark.
        self.indent = 0;
        self.rtl = false;
        self.format = Format::default();
        self.formats.clear();
        self.row.props = Default::default();
        self.end_properties();
        self.row_borders = None;
        self.row_open = true;
    }

    pub(super) fn end_properties(&mut self) {
        self.cell_border = None;
        self.row_border = None;
    }

    pub(super) fn border(&mut self, name: &str, arg: i32, color: Option<Rgb>) -> bool {
        if !self.row_open {
            return false;
        }
        match name {
            command if command.starts_with("clbrdr") => {
                self.cell_border = Edge::parse(command);
                self.row_border = None;
            }
            command if command.starts_with("trbrdr") => {
                self.row_border = Edge::parse(command);
                self.cell_border = None;
            }
            _ if name.starts_with("brdr") || name == "brsp" => {
                let target = if let Some(edge) = self.cell_border {
                    edge.get(self.format.props.borders.get_or_insert_with(Default::default))
                } else if let Some(edge) = self.row_border {
                    edge.get(self.row_borders.get_or_insert_with(Default::default))
                } else {
                    return false;
                };
                return borders::patch(name, arg, color, target.get_or_insert_with(|| skaf_docs_reader_model::props::Border::single(0.5)));
            }
            _ => return false,
        }
        true
    }

    pub(super) fn word(&mut self, name: &str, arg: i32, color: Option<Rgb>) {
        if !self.row_open {
            return;
        }
        use skaf_docs_reader_model::props::{HeightRule, VAlign, VMerge};
        match name {
            "taprtl" | "rtlrow" => self.rtl = true,
            "tapltr" | "ltrrow" => self.rtl = false,
            "trhdr" => self.row.props.header = true,
            "trleft" => self.indent = arg.clamp(-31680, 31680),
            "trkeep" => self.row.props.cant_split = true,
            "trrh" if arg != 0 => {
                self.row.props.height = Some(points(arg.saturating_abs()));
                self.row.props.height_rule = if arg < 0 { HeightRule::Exact } else { HeightRule::AtLeast };
            }
            "clvertalt" => self.format.props.valign = Some(VAlign::Top),
            "clvertalc" => self.format.props.valign = Some(VAlign::Center),
            "clvertalb" => self.format.props.valign = Some(VAlign::Bottom),
            "clvmgf" => self.format.props.vmerge = VMerge::Restart,
            "clvmrg" => self.format.props.vmerge = VMerge::Continue,
            "clcbpat" => self.format.props.shading = color,
            "clmrg" => self.format.join = true,
            "cellx" if self.formats.len() < COLS => {
                self.format.end = Some(arg.clamp(-31680, 31680));
                self.formats.push(std::mem::take(&mut self.format));
                self.end_properties();
            }
            _ => {}
        }
    }

    pub(super) fn finish_cell(&mut self) {
        let mut blocks = std::mem::take(&mut self.cell);
        if self.cells.len() == COLS {
            if let Some(last) = self.cells.last_mut() {
                last.append(&mut blocks);
            }
        } else {
            self.cells.push(blocks);
        }
    }

    fn build_cell(&mut self, index: usize, mut blocks: Blocks) {
        if blocks.is_empty() {
            blocks.push(para_block(Paragraph::new()));
        }
        let mut format = self.formats.get_mut(index).map(std::mem::take).unwrap_or_default();
        let prior = self.ends.last().copied().unwrap_or(0);
        let end_pos = format.end.filter(|&end| end > prior).unwrap_or_else(|| prior.saturating_add(1440));
        if self.neutral {
            format.props.width = format.end.map(|end| end as f32 / 20.0);
        }
        if format.join
            && let (Some(end), Some(cell)) = (self.ends.last_mut(), self.row.cells.last_mut())
        {
            *end = end_pos;
            if self.neutral {
                cell.props.width = format.props.width;
            }
            cell.blocks.extend(blocks.into_iter().filter(|block| !block.as_para().is_some_and(Paragraph::is_empty)));
            return;
        }
        self.ends.push(end_pos);
        self.row.cells.push(skaf_docs_reader_model::Cell { props: format.props, blocks, ..Default::default() });
    }

    /// Word places nested row definitions after their cells. Apply the definitions to
    /// the recorded cell contents in order, using the same merge and width logic as a top-level row.
    pub(super) fn finish_defined_row(&mut self, definition: Self) {
        self.indent = definition.indent;
        self.rtl = definition.rtl;
        self.row.props = definition.row.props;
        self.formats = definition.formats;
        self.row_borders = definition.row_borders;
        self.finish_row();
    }

    pub(super) fn finish_row(&mut self) {
        if !self.cell.is_empty() {
            self.finish_cell();
        }
        self.cells.resize_with(self.cells.len().max(self.formats.len()), Vec::new);
        for (index, blocks) in std::mem::take(&mut self.cells).into_iter().enumerate() {
            self.build_cell(index, blocks);
        }
        let row = std::mem::take(&mut self.row);
        let ends = std::mem::take(&mut self.ends);
        if self.records.len() < ROWS && !row.cells.is_empty() {
            self.records.push(Record { indent: self.indent, row, ends, borders: self.row_borders.take(), rtl: self.rtl });
        }
        self.row_open = false;
    }

    pub(super) fn flush(&mut self, body: &mut Blocks) {
        if self.row_open {
            self.finish_row();
        }
        if self.records.is_empty() {
            return;
        }
        let source = std::mem::take(&mut self.records);
        let borders = source.first().and_then(|row| row.borders);
        let bidi_visual = source.first().is_some_and(|row| row.rtl);
        let indent = source.first().map(|row| row.indent).filter(|indent| *indent != 0).map(points);
        let mut edges = Vec::new();
        if !self.neutral {
            let mut distinct = HashSet::new();
            for row in &source {
                edges.extend(row.ends.iter().copied());
                for pair in row.ends.windows(2).filter(|pair| pair[1] == pair[0] + 1) {
                    distinct.insert(pair[0]);
                }
            }
            edges.sort_unstable();
            // Adjacent rows can encode the same edge one twip apart. Keep both edges if
            // they occur together in a row, which means they bound a real cell.
            edges.dedup_by(|right, left| *right == *left || (*right == *left + 1 && !distinct.contains(left)));
        }
        if edges.len() > COLS {
            let end = edges.last().copied().unwrap_or_default();
            edges.truncate(COLS);
            edges[COLS - 1] = end;
        }
        let grid: Vec<_> =
            std::iter::once(0).chain(edges.iter().copied()).zip(&edges).map(|(start, &end)| (end - start).max(1) as f32 / 20.0).collect();
        let rows = source
            .into_iter()
            .map(|mut record| {
                let mut cursor: usize = 0;
                if self.neutral {
                    return record.row;
                }
                for (cell, end) in record.row.cells.iter_mut().zip(record.ends) {
                    let index = match edges.binary_search(&end) {
                        Ok(index) => index,
                        Err(index) if index > 0 && edges[index - 1] == end - 1 => index - 1,
                        Err(index) => index,
                    };
                    let hit = index.saturating_add(1).min(edges.len());
                    let count = hit.saturating_sub(cursor).max(1);
                    cell.props.span = count as u32;
                    let stop = cursor.saturating_add(count).min(grid.len());
                    cell.props.width = grid.get(cursor..stop).map(|span| span.iter().sum());
                    cursor = stop;
                }
                record.row
            })
            .collect();
        body.push(Arc::new(Block::Grid(Table {
            grid,
            rows,
            props: skaf_docs_reader_model::props::TableProps { borders, bidi_visual, indent, ..Default::default() },
            ..Default::default()
        })));
    }
}
