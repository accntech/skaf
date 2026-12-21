//! Erase a stroke as one command while keeping each target attached to the table grid.
use super::*;
use crate::table_draw::{self, EraseTarget};
use serde_json::json;
use std::cmp::Reverse;

pub(crate) fn install(commands: &mut [CommandSpec]) {
    let erase = commands
        .iter_mut()
        .find(|spec| spec.id == "table.eraser")
        .unwrap();
    erase.run = erase_stroke;
    erase.params = r#"{"page": n, "x": pt, "y": pt} or {"points": [[page, x, y], ...]} (erase shared borders and merge adjacent cells where possible)"#;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct GridEdge {
    row: usize,
    col: usize,
    vertical: bool,
}

fn erase_stroke(session: &mut Session, params: &Value) -> CmdResult {
    let run = table_draw::specs()
        .into_iter()
        .find(|spec| spec.id == "table.eraser")
        .unwrap()
        .run;
    if params.get("points").is_none() {
        return run(session, params);
    }

    let points = border_points(params)?;
    if let [(page, x, y, _)] = points.as_slice() {
        return run(session, &json!({"page": page, "x": x, "y": y}));
    }

    let layout = session.layout();
    let mut seen = BTreeSet::new();
    let mut targets = Vec::new();
    for (page, x, y, _) in points {
        let Some(hit) = table_draw::erase_target(&layout, page, x, y) else {
            continue;
        };
        if let Some((story, path, edge)) = grid_target(session, &layout.pages[page], &hit)
            && seen.insert((story, path, edge))
        {
            targets.push((story, path, edge, page));
        }
    }
    // Erasing a parent border can move a nested table to a different cell path.
    targets.sort_by_key(|(_, path, _, _)| Reverse(path.depth()));
    for (story, path, edge, original_page) in targets {
        let Some(table) = session.doc.table(story, path) else {
            continue;
        };
        let Some(first) = table.cell_at_grid(edge.row, edge.col - usize::from(edge.vertical))
        else {
            continue;
        };
        let next_row = edge.row + usize::from(!edge.vertical);
        let Some(second) = table.cell_at_grid(next_row, edge.col) else {
            continue;
        };
        if edge.vertical && first == second {
            continue;
        }
        if !edge.vertical
            && table.rows[next_row].cells[second].props.vmerge
                == crate::doc::props::VMerge::Continue
            && table.grid_col(edge.row, first) == table.grid_col(next_row, second)
            && table.rows[edge.row].cells[first].span() == table.rows[next_row].cells[second].span()
        {
            continue;
        }
        let layout = session.layout();
        // Prefer the page the pointer visited when a repeating row is on several pages.
        let pages = std::iter::once(original_page)
            .chain((0..layout.pages.len()).filter(|&p| p != original_page));
        for page in pages {
            let Some(p) = layout.pages.get(page) else {
                continue;
            };
            let cell = |row, col| {
                p.items.iter().find_map(|item| match item {
                    Placed::Cell {
                        rect,
                        story: s,
                        table: t,
                        row: r,
                        cell: c,
                        ..
                    } if *s == story && t == path && *r == row && *c == col => Some(*rect),
                    _ => None,
                })
            };
            let (Some(a), Some(b)) = (cell(edge.row, first), cell(next_row, second)) else {
                continue;
            };
            let (from, to) = if edge.vertical {
                (
                    (a.right(), a.y.max(b.y)),
                    (a.right(), a.bottom().min(b.bottom())),
                )
            } else {
                (
                    (a.x.max(b.x), a.bottom()),
                    (a.right().min(b.right()), a.bottom()),
                )
            };
            let (x, y) = ((from.0 + to.0) / 2., (from.1 + to.1) / 2.);
            if let Some(hit) = table_draw::erase_target(&layout, page, x, y)
                && (hit.from, hit.to) == (from, to)
                && let Some((s, t, current)) = grid_target(session, p, &hit)
                && s == story
                && t == path
                && current.row == edge.row
            {
                run(session, &json!({"page": page, "x": x, "y": y}))?;
                break;
            }
        }
    }
    wordcraft_engine::cmd::sel_result(session)
}

fn grid_target<'a>(
    session: &Session,
    page: &'a Page,
    hit: &EraseTarget,
) -> Option<(StoryRef, &'a Path, GridEdge)> {
    let vertical = hit.from.0 == hit.to.0;
    let (from, to) = (hit.from, hit.to);
    page.items
        .iter()
        .filter_map(|item| {
            let Placed::Cell {
                rect: a,
                story,
                table,
                row,
                cell,
                ..
            } = item
            else {
                return None;
            };
            if vertical {
                if a.right() != from.0 || a.y > from.1 || a.bottom() < to.1 {
                    return None;
                }
            } else if a.bottom() != from.1 || a.x > from.0 || a.right() < to.0 {
                return None;
            }
            let doc_table = session.doc.table(*story, table)?;
            let col = page.items.iter().find_map(|item| {
                let Placed::Cell {
                    rect: b,
                    story: s,
                    table: t,
                    row: r,
                    cell: c,
                    ..
                } = item
                else {
                    return None;
                };
                if s != story || t != table {
                    return None;
                }
                if vertical {
                    (*r == *row
                        && *c == *cell + 1
                        && (b.x - a.right()).abs() <= 1.5
                        && (a.y.max(b.y), a.bottom().min(b.bottom())) == (from.1, to.1))
                        .then(|| doc_table.grid_col(*r, *c))
                } else {
                    (*r == *row + 1
                        && (b.y - a.bottom()).abs() <= 1.5
                        && (a.x.max(b.x), a.right().min(b.right())) == (from.0, to.0))
                        .then(|| {
                            doc_table
                                .grid_col(*row, *cell)
                                .max(doc_table.grid_col(*r, *c))
                        })
                }
            })?;
            Some((
                *story,
                table,
                GridEdge {
                    row: *row,
                    col,
                    vertical,
                },
            ))
        })
        .min_by_key(|(_, path, _)| Reverse(path.depth()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Selection,
        doc::{Document, Pos},
        editor_session,
    };

    #[test]
    fn eraser_stroke_can_merge_across_a_row_boundary() -> anyhow::Result<()> {
        use crate::doc::props::VMerge;
        let mut session = editor_session(Document::new());
        session.run("insert.table", &json!({"cols": 3, "rows": 2}))?;
        let (path, ..) = session.sel.focus.path.cell().unwrap();
        let points: Vec<_> = session.layout().pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Cell {
                    table,
                    row: 0,
                    rect,
                    ..
                } if table == &path => Some((0, rect.x + rect.w * 0.5, rect.bottom())),
                _ => None,
            })
            .collect();
        assert_eq!(points.len(), 3);
        session.run("table.eraser", &json!({"points": points}))?;
        let table = session.doc.table(StoryRef::Body, &path).unwrap();
        for (row, expected) in table.rows.iter().zip([VMerge::Restart, VMerge::Continue]) {
            assert!(row.cells.iter().all(|cell| cell.props.vmerge == expected));
        }
        Ok(())
    }

    #[test]
    fn eraser_stroke_follows_later_rows_after_a_merge_reflows_the_table() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        session.run("insert.table", &json!({"cols": 2, "rows": 3}))?;
        let (path, ..) = session.sel.focus.path.cell().unwrap();
        for col in 0..2 {
            let mut cell = path.0.clone();
            cell.extend([0, col, 0]);
            session.set_selection(Selection::caret(Pos {
                story: StoryRef::Body,
                path: Path(cell),
                off: 0,
            }));
            session.run("text.insert", &json!({"text": "A paragraph in each cell"}))?;
        }
        let layout = session.layout();
        let points: Vec<_> = layout.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Cell {
                    table,
                    cell: 0,
                    rect,
                    ..
                } if table == &path => Some((0, rect.right(), rect.y + rect.h * 0.5)),
                _ => None,
            })
            .collect();
        assert_eq!(points.len(), 3);
        let original = session.doc.table(StoryRef::Body, &path).unwrap().clone();
        session.run("table.eraser", &json!({"points": points}))?;
        let erased = session.doc.table(StoryRef::Body, &path).unwrap();
        assert!(erased.rows.iter().all(|row| row.cells.len() == 1));
        assert_eq!(erased.rows[0].cells[0].blocks.len(), 2);
        session.run("edit.undo", &json!({}))?;
        assert_eq!(session.doc.table(StoryRef::Body, &path), Some(&original));
        Ok(())
    }
}
