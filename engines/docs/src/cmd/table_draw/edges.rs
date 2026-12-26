use super::{
    CmdError, CmdResult, ERASER_REACH, Path, Session, Slot, StoryRef, Table, VMerge, Value, boundary, continuation, fail, finish, p, page, tiles,
};
use skaf_docs_layout::DocLayout;
use skaf_docs_model::{
    Paragraph, para_block,
    props::{Border, BorderStyle},
    table::MAX_COLS,
};
use std::collections::HashMap;

#[derive(Debug, PartialEq, Clone)]
pub struct EraseTarget {
    pub from: (f32, f32),
    pub to: (f32, f32),
    table: Path,
    story: StoryRef,
    first: Slot,
    second: Slot,
    across: bool,
}

// Index only neighbors close to the pointer. On large pages the old
// per-candidate full display-list search dominated pointer motion.
pub fn erase_target(view: &DocLayout, n: usize, x: f32, y: f32) -> Option<EraseTarget> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let mut right = HashMap::new();
    let mut below = HashMap::new();
    let mut candidates = Vec::new();
    const SLOP: f32 = 1.5;
    for t in tiles(view, n) {
        let r = t.bounds;
        let dx = (x - r.right()).abs();
        let dy = (y - r.bottom()).abs();
        let in_y = (r.y..=r.bottom()).contains(&y);
        let in_x = (r.x..=r.right()).contains(&x);
        if dx <= ERASER_REACH && in_y {
            candidates.push((t, true, dx));
        }
        if dy <= ERASER_REACH && in_x {
            candidates.push((t, false, dy));
        }
        if (r.x - x).abs() <= ERASER_REACH + SLOP {
            right.entry((t.story, t.owner, t.at)).or_insert(t);
        }
        if in_x && (r.y - y).abs() <= ERASER_REACH + SLOP {
            below.entry((t.story, t.owner, t.at.0)).or_insert_with(Vec::new).push(t);
        }
    }
    let mut chosen: Option<(f32, usize, EraseTarget)> = None;
    for (tile, across, distance) in candidates {
        let depth = tile.owner.0.len();
        if chosen.as_ref().is_some_and(|(best, level, _)| distance >= *best - 0.01 && (distance > *best + 0.01 || depth <= *level)) {
            continue;
        }
        let a = tile.bounds;
        let (row, col) = tile.at;
        let pair = if across {
            right.get(&(tile.story, tile.owner, (row, col.saturating_add(1)))).filter(|adj| (adj.bounds.x - a.right()).abs() <= SLOP)
        } else {
            below
                .get(&(tile.story, tile.owner, row.saturating_add(1)))
                .and_then(|items| items.iter().find(|adj| (adj.bounds.y - a.bottom()).abs() <= SLOP))
        };
        let Some(adj) = pair else { continue };
        let b = adj.bounds;
        let (from, to) = if across {
            ((a.right(), a.y.max(b.y)), (a.right(), a.bottom().min(b.bottom())))
        } else {
            ((a.x.max(b.x), a.bottom()), (a.right().min(b.right()), a.bottom()))
        };
        let edge = EraseTarget { from, to, story: tile.story, table: tile.owner.clone(), first: tile.at, second: adj.at, across };
        chosen = Some((distance, depth, edge));
    }
    chosen.map(|(_, _, target)| target)
}

struct Area {
    first: usize,
    last: usize,
    start: usize,
    end: usize,
}
impl Area {
    fn cell(t: &Table, (row, col): Slot) -> Result<Self, CmdError> {
        let item = t.rows.get(row).and_then(|r| r.cells.get(col)).ok_or_else(|| fail("The cells under the line have been removed."))?;
        let start = t.grid_col(row, col);
        let mut first = row;
        let mut last = row;
        if item.props.vmerge != VMerge::None {
            while first > 0 && continuation(t, first, start).is_some() {
                first -= 1;
            }
            while continuation(t, last + 1, start).is_some() {
                last += 1;
            }
        }
        Ok(Self { first, last, start, end: start.saturating_add(item.span()) })
    }
    fn rectangular(&self, t: &Table, other: &Self) -> bool {
        self.first == other.first
            && self.last == other.last
            && self.end == other.start
            && (self.first..=self.last).all(|r| {
                let Some(k) = boundary(t, r, self.start) else { return false };
                let row = &t.rows[r].cells;
                let Some(right) = row.get(k + 1) else { return false };
                row[k].span() == self.end - self.start && right.span() == other.end - other.start && row[k].props.vmerge == right.props.vmerge
            })
    }

    fn hide(&self, t: &mut Table, other: &Self, across: bool) {
        let none = Some(Border { style: BorderStyle::None, color: None, metrics: From::from((0., 0.)) });
        if across {
            for r in self.first.min(other.first)..=self.last.max(other.last) {
                let edge = self.end;
                if let Some(col) = edge.checked_sub(1).and_then(|g| t.cell_at_grid(r, g))
                    && t.grid_col(r, col) + t.rows[r].cells[col].span() == edge
                {
                    t.rows[r].cells[col].props.borders.get_or_insert_default().outer[1] = none;
                }
                if let Some(col) = boundary(t, r, edge) {
                    t.rows[r].cells[col].props.borders.get_or_insert_default().outer[3] = none;
                }
            }
        } else {
            let upper = self.last;
            for g in self.start.min(other.start)..self.end.max(other.end).min(MAX_COLS) {
                let next = t.cell_at_grid(upper + 1, g);
                if next.is_some_and(|k| t.rows[upper + 1].cells[k].props.vmerge == VMerge::Continue) {
                    continue;
                }
                if let Some(k) = next {
                    t.rows[upper + 1].cells[k].props.borders.get_or_insert_default().outer[0] = none;
                }
                if let Some(k) = t.cell_at_grid(upper, g) {
                    t.rows[upper].cells[k].props.borders.get_or_insert_default().outer[2] = none;
                }
            }
        }
    }
}

fn merge(t: &mut Table, edge: &EraseTarget) -> Result<Slot, CmdError> {
    let a = Area::cell(t, edge.first)?;
    let b = Area::cell(t, edge.second)?;
    let root = t.cell_at_grid(a.first, a.start).ok_or_else(|| fail("The cells under the line have been removed."))?;
    if edge.across {
        if a.rectangular(t, &b) {
            for r in a.first..=a.last {
                if let Some(start) = boundary(t, r, a.start) {
                    t.merge_right(r, start, start + 1);
                }
            }
            super::super::table::sync_cell_widths(t);
        } else {
            a.hide(t, &b, true);
        }
    } else if (a.start, a.end) != (b.start, b.end) {
        a.hide(t, &b, false);
    } else {
        let (r, k) = edge.first;
        let (next, lower) = edge.second;
        if t.rows[next].cells[lower].props.vmerge == VMerge::Continue {
            return Err(fail("The selected cells form one merged cell already."));
        }
        let mode = &mut t.rows[r].cells[k].props.vmerge;
        if *mode == VMerge::None {
            *mode = VMerge::Restart;
        }
        let source = &mut t.rows[next].cells[lower];
        source.props.vmerge = VMerge::Continue;
        let mut blocks = std::mem::replace(&mut source.blocks, vec![para_block(Paragraph::new())]);
        blocks.retain(|item| !item.as_para().is_some_and(Paragraph::is_empty));
        if !blocks.is_empty() {
            let dest = &mut t.rows[a.first].cells[root].blocks;
            if dest.len() == 1 && dest[0].as_para().is_some_and(Paragraph::is_empty) {
                dest.clear();
            }
            dest.append(&mut blocks);
        }
    }
    Ok((a.first, root))
}

pub(super) fn erase(editor: &mut Session, args: &Value) -> CmdResult {
    let index = page(args)?;
    let x = p::req_f32(args, "x")?;
    let y = p::req_f32(args, "y")?;
    let pages = editor.layout();
    if index >= pages.pages.len() {
        return Err(CmdError::Params(format!("no page {index}")));
    }
    let target = erase_target(&pages, index, x, y).ok_or_else(|| fail("Draw over the border between two cells to remove it."))?;
    let focus = merge(editor.doc.table_mut(target.story, &target.table)?, &target)?;
    finish(editor, target.story, &target.table, focus)
}
