use std::collections::HashSet;

use super::*;

const COLS: usize = 63;
const ROWS: usize = 32_768;

#[derive(Default)]
struct Format {
    end: Option<i32>,
    props: document_reader::props::CellProps,
    join: bool,
}

#[derive(Default)]
struct Record {
    indent: i32,
    row: Row,
    ends: Vec<i32>,
    borders: Option<document_reader::props::Borders>,
    rtl: bool,
}

#[derive(Default)]
pub(super) struct Grid {
    pub(super) neutral: bool,
    assembly: RowAssembly,
    records: Vec<Record>,
}

enum RowAssembly {
    Waiting(RowDraft),
    Open(RowDraft),
}

impl Default for RowAssembly {
    fn default() -> Self {
        Self::Waiting(RowDraft::default())
    }
}

impl RowAssembly {
    fn into_draft(self) -> RowDraft {
        match self {
            Self::Waiting(draft) | Self::Open(draft) => draft,
        }
    }

    fn draft(&mut self) -> &mut RowDraft {
        match self {
            Self::Waiting(draft) | Self::Open(draft) => draft,
        }
    }
}

#[derive(Default)]
struct RowDraft {
    cell: Blocks,
    rtl: bool,
    indent: i32,
    format: Format,
    formats: Vec<Format>,
    row: Row,
    ends: Vec<i32>,
    cells: Vec<Blocks>,
    border_target: Option<BorderTarget>,
    row_borders: Option<document_reader::props::Borders>,
}

#[derive(Clone, Copy)]
enum BorderTarget {
    Cell(Edge),
    Row(Edge),
}

impl Grid {
    pub(super) fn is_open(&self) -> bool {
        matches!(self.assembly, RowAssembly::Open(_))
    }

    pub(super) fn cell_content(&mut self) -> &mut Blocks {
        &mut self.assembly.draft().cell
    }

    pub(super) fn open(&mut self) {
        if !self.is_open() {
            self.assembly = RowAssembly::Open(std::mem::take(&mut self.assembly).into_draft());
        }
    }

    pub(super) fn begin(&mut self) {
        // Row definitions can be repeated after nested content and before the row mark.
        let draft = self.assembly.draft();
        draft.indent = 0;
        draft.rtl = false;
        draft.format = Format::default();
        draft.formats.clear();
        draft.row.props = Default::default();
        draft.border_target = None;
        draft.row_borders = None;
        self.open();
    }

    pub(super) fn end_properties(&mut self) {
        self.assembly.draft().border_target = None;
    }

    pub(super) fn border(&mut self, name: &str, arg: i32, color: Option<Rgb>) -> bool {
        let RowAssembly::Open(draft) = &mut self.assembly else { return false };
        match name {
            command if command.starts_with("clbrdr") => draft.border_target = Edge::parse(command).map(BorderTarget::Cell),
            command if command.starts_with("trbrdr") => draft.border_target = Edge::parse(command).map(BorderTarget::Row),
            _ if name.starts_with("brdr") || name == "brsp" => {
                let target = match draft.border_target {
                    Some(BorderTarget::Cell(edge)) => edge.get(draft.format.props.borders.get_or_insert_with(Default::default)),
                    Some(BorderTarget::Row(edge)) => edge.get(draft.row_borders.get_or_insert_with(Default::default)),
                    None => return false,
                };
                if name == "brdrtbl" {
                    *target = None;
                    return true;
                }
                let mut border = target.unwrap_or_else(|| document_reader::props::Border::single(0.5));
                if !borders::patch(name, arg, color, &mut border) {
                    return false;
                }
                *target = Some(border);
                return true;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn word(&mut self, name: &str, arg: i32, color: Option<Rgb>) {
        let RowAssembly::Open(draft) = &mut self.assembly else { return };
        use document_reader::props::{HeightRule, VAlign, VMerge};
        match name {
            "taprtl" | "rtlrow" => draft.rtl = true,
            "tapltr" | "ltrrow" => draft.rtl = false,
            "trhdr" => draft.row.props.header = true,
            "trleft" => draft.indent = arg.clamp(-31680, 31680),
            "trkeep" => draft.row.props.cant_split = true,
            "trrh" if arg != 0 => {
                draft.row.props.height = Some(points(arg.saturating_abs()));
                draft.row.props.height_rule = if arg < 0 { HeightRule::Exact } else { HeightRule::AtLeast };
            }
            "clvertalt" => draft.format.props.valign = Some(VAlign::Top),
            "clvertalc" => draft.format.props.valign = Some(VAlign::Center),
            "clvertalb" => draft.format.props.valign = Some(VAlign::Bottom),
            "clvmgf" => draft.format.props.vmerge = VMerge::Restart,
            "clvmrg" => draft.format.props.vmerge = VMerge::Continue,
            "clcbpat" => draft.format.props.shading = color,
            "clmrg" => draft.format.join = true,
            "cellx" if draft.formats.len() < COLS => {
                draft.format.end = Some(arg.clamp(-31680, 31680));
                draft.formats.push(std::mem::take(&mut draft.format));
                draft.border_target = None;
            }
            _ => {}
        }
    }

    pub(super) fn finish_cell(&mut self) {
        self.assembly.draft().finish_cell();
    }

    /// Word places nested row definitions after their cells. Apply the definitions to
    /// the recorded cell contents in order, using the same merge and width logic as a top-level row.
    pub(super) fn finish_defined_row(&mut self, definition: Self) {
        let definition = definition.assembly.into_draft();
        let draft = self.assembly.draft();
        draft.indent = definition.indent;
        draft.rtl = definition.rtl;
        draft.row.props = definition.row.props;
        draft.formats = definition.formats;
        draft.row_borders = definition.row_borders;
        self.finish_row();
    }

    pub(super) fn finish_row(&mut self) {
        let mut draft = std::mem::take(&mut self.assembly).into_draft();
        if !draft.cell.is_empty() {
            draft.finish_cell();
        }
        draft.cells.resize_with(draft.cells.len().max(draft.formats.len()), Vec::new);
        for (index, blocks) in std::mem::take(&mut draft.cells).into_iter().enumerate() {
            draft.build_cell(index, blocks, self.neutral);
        }
        let row = std::mem::take(&mut draft.row);
        let ends = std::mem::take(&mut draft.ends);
        if self.records.len() < ROWS && !row.cells.is_empty() {
            self.records.push(Record { indent: draft.indent, row, ends, borders: draft.row_borders.take(), rtl: draft.rtl });
        }
        self.assembly = RowAssembly::Waiting(draft);
    }

    pub(super) fn flush(&mut self, body: &mut Blocks) {
        if self.is_open() {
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
            props: document_reader::props::TableProps { borders, bidi_visual, indent, ..Default::default() },
            ..Default::default()
        })));
    }
}

impl RowDraft {
    fn finish_cell(&mut self) {
        let mut blocks = std::mem::take(&mut self.cell);
        if self.cells.len() == COLS {
            if let Some(last) = self.cells.last_mut() {
                last.append(&mut blocks);
            }
        } else {
            self.cells.push(blocks);
        }
    }

    fn build_cell(&mut self, index: usize, mut blocks: Blocks, neutral: bool) {
        if blocks.is_empty() {
            blocks.push(para_block(Paragraph::new()));
        }
        let mut format = self.formats.get_mut(index).map(std::mem::take).unwrap_or_default();
        let prior = self.ends.last().copied().unwrap_or(0);
        let left = if neutral { 0 } else { self.indent };
        let end_pos = format.end.map(|end| end - left).filter(|&end| end > prior).unwrap_or_else(|| prior.saturating_add(1440));
        if neutral {
            format.props.width = format.end.map(|end| end as f32 / 20.0);
        }
        if format.join
            && let (Some(end), Some(cell)) = (self.ends.last_mut(), self.row.cells.last_mut())
        {
            *end = end_pos;
            if neutral {
                cell.props.width = format.props.width;
            }
            cell.blocks.extend(blocks.into_iter().filter(|block| !block.as_para().is_some_and(Paragraph::is_empty)));
            return;
        }
        self.ends.push(end_pos);
        self.row.cells.push(document_reader::Cell { props: format.props, blocks, ..Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_and_cell_borders_follow_the_latest_selected_edge() {
        let mut grid = Grid::default();
        assert!(!grid.border("trbrdrt", 0, None));
        grid.begin();
        assert!(grid.border("clbrdrt", 0, None));
        assert!(grid.border("brdrw", 60, None));
        assert!(grid.border("trbrdrb", 0, None));
        assert!(grid.border("brdrw", 80, None));
        assert!(grid.border("clbrdrunknown", 0, None));
        assert!(!grid.border("brdrw", 100, None));

        assert!(grid.border("clbrdrt", 0, None));
        grid.word("cellx", 2000, None);
        assert!(!grid.border("brdrw", 120, None));
        grid.finish_row();

        let record = &grid.records[0];
        assert_eq!(record.borders.unwrap().outer[2].unwrap().metrics.width, 4.);
        assert_eq!(record.row.cells[0].props.borders.unwrap().outer[0].unwrap().metrics.width, 3.);
    }
}
