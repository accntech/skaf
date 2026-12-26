use std::borrow::Cow;
use std::sync::Arc;

use skaf_docs_model::{Block, Cell, PARA_WALK_DEPTH, Row, para::OBJ, props::Rgb};

use super::layout::touch_table;
use super::{CmdError, CmdResult, Document, Paragraph, Path, Pos, Session, StoryRef, Table, sel_result};

struct Location<'a> {
    table: &'a [u32],
    row: usize,
    cell: usize,
}

impl<'a> Location<'a> {
    fn from_path(path: &'a Path) -> Option<Self> {
        let [table @ .., row, cell] = path.parent() else { return None };
        if table.len() % 3 != 1 {
            return None;
        }
        Some(Self { table, row: *row as usize, cell: *cell as usize })
    }

    fn coordinates(&self) -> (usize, usize) {
        (self.row, self.cell)
    }
}

pub(super) fn cell(session: &Session) -> Result<(Path, usize, usize), CmdError> {
    let Some(location) = Location::from_path(&session.sel.drag.end.path) else {
        return Err(CmdError::Disabled("Place the cursor in a table.".into()));
    };
    Ok((Path(location.table.to_vec()), location.row, location.cell))
}

/// Run a table mutation and publish the revision changes needed by layout.
pub(super) fn with_table(session: &mut Session, edit: impl FnOnce(&mut Table)) -> CmdResult {
    let caret = &session.sel.drag.end;
    let Some(location) = Location::from_path(&caret.path) else { return Err(CmdError::Disabled("Place the cursor in a table.".into())) };
    let address = Path(location.table.to_vec());
    let table = session.doc.table_mut(caret.story, &address)?;
    edit(table);
    touch_table(table, location.table.len().div_ceil(3));
    sel_result(session)
}

fn whole_cells<'a>(session: &'a Session, focus: &Location<'_>) -> Option<&'a crate::CellRange> {
    let range = session.cell_range()?;
    (range.story == session.sel.drag.end.story && range.table.0 == focus.table).then_some(range)
}

/// Cell indices covered by a selection, in row-major order.
pub fn selected_cells(session: &Session) -> Vec<(usize, usize)> {
    let selection = &session.sel;
    let Some(focus) = Location::from_path(&selection.drag.end.path) else { return Vec::new() };
    if let Some(range) = whole_cells(session, &focus)
        && let Some(table) = session.doc.table(range.story, &range.table)
    {
        return range.cells(table);
    }
    let Some(anchor) = Location::from_path(&selection.drag.start.path) else { return Vec::new() };
    if anchor.table != focus.table {
        let last = if selection.drag.end < selection.drag.start { anchor } else { focus };
        return vec![last.coordinates()];
    }
    if selection.drag.end.story != selection.drag.start.story {
        return vec![focus.coordinates()];
    }

    // The rectangle keeps cell indices, which are different from grid columns.
    // Check its corners before expanding it so malformed paths cannot request huge ranges.
    let path = Path(focus.table.to_vec());
    let Some(table) = session.doc.table(selection.drag.end.story, &path) else { return Vec::new() };
    let contains = |loc: &Location<'_>| table.rows.get(loc.row).is_some_and(|row| loc.cell < row.cells.len());
    if !contains(&anchor) || !contains(&focus) {
        return Vec::new();
    }
    let first_row = anchor.row.min(focus.row);
    let last_row = anchor.row.max(focus.row);
    let first_column = anchor.cell.min(focus.cell);
    let after_column = anchor.cell.max(focus.cell).saturating_add(1);
    table.rows[first_row..=last_row]
        .iter()
        .enumerate()
        .flat_map(|(offset, row)| (first_column..after_column.min(row.cells.len())).map(move |column| (first_row + offset, column)))
        .collect()
}

pub(in crate::cmd) fn set_cell_paint(session: &mut Session, shading: Option<Rgb>) -> CmdResult {
    with_cells(session, |cell| {
        cell.props.shading = shading;
    })
}

pub(super) fn with_cells(session: &mut Session, edit: impl Fn(&mut Cell)) -> CmdResult {
    let targets = selected_cells(session);
    with_table(session, |table| {
        for &(row, index) in &targets {
            if let Some(cell) = table.rows.get_mut(row).and_then(|row| row.cells.get_mut(index)) {
                edit(cell);
            }
        }
    })
}

/// Whole-cell selections belong to the caret's table even when one corner is inside a nested table.
pub(in crate::cmd) fn in_one_table(session: &Session) -> bool {
    let Some(focus) = Location::from_path(&session.sel.drag.end.path) else { return false };
    if whole_cells(session, &focus).is_some() {
        return true;
    }
    session.sel.drag.start.story == session.sel.drag.end.story
        && Location::from_path(&session.sel.drag.start.path).is_some_and(|anchor| anchor.table == focus.table)
}

fn paragraph_text(paragraph: &Paragraph) -> Cow<'_, str> {
    if paragraph.objects.is_empty() && !paragraph.text.contains(OBJ) { Cow::Borrowed(&paragraph.text) } else { Cow::Owned(paragraph.plain_text()) }
}

pub(crate) fn cell_text(cell: &Cell) -> String {
    let mut paragraphs = cell.blocks.iter().filter_map(|block| block.as_para());
    let Some(first) = paragraphs.next() else { return String::new() };
    let mut result = paragraph_text(first).into_owned();
    for paragraph in paragraphs {
        result.push('\n');
        result.push_str(&paragraph_text(paragraph));
    }
    result
}

pub(super) fn cell_lang(doc: &Document, cell: &Cell) -> Option<String> {
    for block in &cell.blocks {
        let Some(line) = block.as_para() else { continue };
        if !paragraph_text(line).trim().is_empty() {
            return crate::cmd::para_lang(doc, line);
        }
    }
    None
}

/// Inclusive grid-column interval occupied by the indicated cell.
pub(in crate::cmd) fn grid_cols(table: &Table, row: usize, index: usize) -> (usize, usize) {
    let Some(line) = table.rows.get(row) else { return (0, 0) };
    let mut column = line.first_grid();
    for (n, item) in line.cells.iter().enumerate() {
        if n == index {
            return (column, column.saturating_add(item.span() - 1));
        }
        column = column.saturating_add(item.span());
    }
    (column, column)
}

pub(super) fn cell_at(path: &[u32], block: usize) -> Option<(Path, usize, usize)> {
    let [_, row, cell, _, ..] = path.get(block..)? else { return None };
    Some((Path(path[..=block].to_vec()), *row as usize, *cell as usize))
}

#[derive(Clone, Copy)]
enum Boundary {
    Start,
    End,
}

impl Boundary {
    fn scan<T>(self, entries: &[T]) -> impl Iterator<Item = (usize, &T)> {
        (0..entries.len()).map(move |offset| {
            let index = match self {
                Self::Start => offset,
                Self::End => entries.len() - 1 - offset,
            };
            (index, &entries[index])
        })
    }

    fn paragraph(self, blocks: &[Arc<Block>], address: &mut Vec<u32>, depth: usize) -> Option<usize> {
        for (block_index, block) in self.scan(blocks) {
            let mark = address.len();
            address.push(block_index as u32);
            match block.as_ref() {
                Block::Text(para) => {
                    return Some(match self {
                        Self::Start => 0,
                        Self::End => para.len(),
                    });
                }
                Block::Grid(table) if depth < PARA_WALK_DEPTH => {
                    for (row_index, row) in self.scan(&table.rows) {
                        address.push(row_index as u32);
                        if let Some(off) = self.row(row, address, depth + 1) {
                            return Some(off);
                        }
                        address.pop();
                    }
                }
                Block::Grid(_) => {}
            }
            address.truncate(mark);
        }
        None
    }

    fn row(self, row: &Row, address: &mut Vec<u32>, depth: usize) -> Option<usize> {
        for (cell_index, cell) in self.scan(&row.cells) {
            address.push(cell_index as u32);
            if let Some(off) = self.paragraph(&cell.blocks, address, depth) {
                return Some(off);
            }
            address.pop();
        }
        None
    }
}

/// Find the first and last paragraph positions in one row, including nested tables.
/// Each search starts at its own edge and stops on the first paragraph it reaches.
pub(crate) fn row_ends(doc: &Document, story: StoryRef, path: &Path, index: usize) -> Option<(Pos, Pos)> {
    let depth = path.depth() + 1;
    if path.0.is_empty() || depth > PARA_WALK_DEPTH {
        return None;
    }
    let row = doc.table(story, path)?.rows.get(index)?;
    let row_index = u32::try_from(index).ok()?;
    let locate = |boundary: Boundary| {
        let mut address = Vec::with_capacity(path.0.len() + 3);
        address.extend_from_slice(&path.0);
        address.push(row_index);
        let offset = boundary.row(row, &mut address, depth)?;
        Some(Pos::new(story, Path(address), offset))
    };
    Some((locate(Boundary::Start)?, locate(Boundary::End)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{PartKind, para_block};

    fn table_block(table: Table) -> Arc<Block> {
        Arc::new(Block::Grid(table))
    }

    #[test]
    fn row_boundaries_stay_in_the_request_and_follow_nested_cell_order() {
        let mut first = Table::new(2, 1, 72.0);
        first.rows[0].cells[0].blocks.clear();
        first.rows[1].cells[0] = Cell::with_text("First inner paragraph");

        let mut last = Table::new(1, 2, 72.0);
        last.rows[0].cells[0] = Cell::with_text("last café 字");
        last.rows[0].cells[1].blocks.clear();

        let mut outer = Table::new(2, 4, 300.0);
        let row = &mut outer.rows[1];
        row.cells[0].blocks.clear();
        row.cells[1].blocks = vec![table_block(first)];
        row.cells[2].blocks = vec![para_block(Paragraph::new()), table_block(last)];
        row.cells[3].blocks.clear();

        let mut doc = Document::from_text("Body unrelated\nOther row");
        let header = doc.add_part(PartKind::Header, vec![table_block(outer)]);
        let story = StoryRef::part(header);
        let path = Path::top(0);
        let (start, end) = row_ends(&doc, story, &path, 1).expect("nested row bounds");
        assert_eq!(start, Pos::new(story, Path(vec![0, 1, 1, 0, 1, 0, 0]), 0));
        assert_eq!(end, Pos::new(story, Path(vec![0, 1, 2, 1, 0, 0, 0]), "last café 字".len()));

        let nested = Path(vec![0, 1, 2, 1]);
        let (first_nested, last_nested) = row_ends(&doc, story, &nested, 0).expect("nested table");
        assert_eq!(first_nested.path, end.path);
        assert_eq!(last_nested, end);
        assert!(row_ends(&doc, StoryRef::Body, &path, 1).is_none());
        assert!(row_ends(&doc, story, &path, usize::MAX).is_none());
    }

    #[test]
    fn deep_cells_are_skipped_without_losing_the_next_shallow_paragraph() {
        let mut entry = para_block(Paragraph::with_text("Outside the traversal limit", Default::default()));
        for _ in 0..PARA_WALK_DEPTH {
            let mut nested = Table::new(1, 1, 60.0);
            nested.rows[0].cells[0].blocks = vec![entry];
            entry = table_block(nested);
        }
        let mut outer = Table::new(1, 1, 60.0);
        outer.rows[0].cells[0].blocks = vec![entry, para_block(Paragraph::with_text("Visible", Default::default()))];
        let mut doc = Document::new();
        doc.body = vec![table_block(outer)];
        let address = Path(vec![0, 0, 0, 1]);
        let wanted = (Pos::new(StoryRef::Body, address.clone(), 0), Pos::new(StoryRef::Body, address, 7));
        assert_eq!(row_ends(&doc, StoryRef::Body, &Path::top(0), 0), Some(wanted));
    }

    #[test]
    fn malformed_cell_coordinates_do_not_expand_to_a_rectangle() {
        let mut doc = Document::new();
        doc.body = vec![table_block(Table::new(2, 2, 120.0))];
        let mut session = Session::new(doc);
        session.sel.drag.start = Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0]), 0);
        session.sel.drag.end = Pos::new(StoryRef::Body, Path(vec![0, u32::MAX, u32::MAX, 0]), 0);
        assert!(selected_cells(&session).is_empty());

        session.sel.drag.end = Pos::new(StoryRef::Body, Path(vec![0, 1, 1, 0]), 0);
        assert_eq!(selected_cells(&session), [(0, 0), (0, 1), (1, 0), (1, 1)]);
    }

    #[test]
    fn stream_selection_skips_missing_cells_in_ragged_rows() {
        let mut table = Table::new(4, 4, 180.0);
        table.rows[1].cells.truncate(1);
        table.rows[2].cells.truncate(2);
        let mut doc = Document::new();
        doc.body = vec![table_block(table)];
        let mut session = Session::new(doc);
        session.sel.drag.start = Pos::new(StoryRef::Body, Path(vec![0, 3, 1, 0]), 0);
        session.sel.drag.end = Pos::new(StoryRef::Body, Path(vec![0, 0, 3, 0]), 0);
        assert_eq!(selected_cells(&session), [(0, 1), (0, 2), (0, 3), (2, 1), (3, 1), (3, 2), (3, 3)]);
    }
}
