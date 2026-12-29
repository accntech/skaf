//! Keep the native Draw Table operation and its border changes in one undo step.
use super::*;
use crate::table_draw::{self, CutDirection, Stroke};
use skaf_docs_engine::p;

pub(crate) fn install(commands: &mut [CommandSpec]) {
    if let Some(draw) = commands.iter_mut().find(|spec| spec.id == "table.draw") {
        draw.run = draw_with_pen;
        draw.params = r#"{"page": n, "x0": pt, "y0": pt, "x1": pt, "y1": pt, "story"?: StoryRef, "style"?: string, "width"?: pt, "color"?: "RRGGBB"}"#;
    }
}

// Skaf Docs classifies the gesture before checking for a split target. Mirror
// its snap distance and half-cell threshold for the preview and the pen.
fn crossed(page: &Page, stroke: Stroke) -> impl Iterator<Item = (StoryRef, &Path, usize, usize)> {
    const SNAP: f32 = 3.;
    page.items.iter().filter_map(move |item| {
        let Placed::Cell {
            rect: r,
            story,
            table,
            row,
            cell,
            ..
        } = item
        else {
            return None;
        };
        let hit = match stroke {
            Stroke::Cut(CutDirection::Vertical, x, [y0, y1]) => {
                x > r.x + SNAP
                    && x < r.right() - SNAP
                    && y1.min(r.bottom()) - y0.max(r.y) >= r.h * 0.5
            }
            Stroke::Cut(CutDirection::Horizontal, y, [x0, x1]) => {
                y > r.y + SNAP
                    && y < r.bottom() - SNAP
                    && x1.min(r.right()) - x0.max(r.x) >= r.w * 0.5
            }
            Stroke::Rect(_) => false,
        };
        hit.then_some((*story, table, *row, *cell))
    })
}

pub fn preview(
    layout: &DocLayout,
    page: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
) -> Option<Stroke> {
    let stroke = table_draw::stroke(layout, page, x0, y0, x1, y1)?;
    if matches!(stroke, Stroke::Rect(_)) {
        return Some(stroke);
    }
    let page = layout.pages.get(page)?;
    // Prefer the innermost table at the midpoint. Outside all tables any hit suffices.
    let (x, y) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let target = page
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell {
                rect: r,
                story,
                table,
                ..
            } if x >= r.x && x <= r.right() && y >= r.y && y <= r.bottom() => Some((*story, table)),
            _ => None,
        })
        .max_by_key(|(_, table)| table.0.len());
    crossed(page, stroke)
        .any(|(story, table, ..)| target.is_none_or(|key| key == (story, table)))
        .then_some(stroke)
}

fn draw_with_pen(session: &mut Session, params: &Value) -> CmdResult {
    let draw = table_draw::specs()
        .into_iter()
        .find(|spec| spec.id == "table.draw")
        .ok_or_else(|| CmdError::Unknown("table.draw".into()))?;
    if formatting_restricted(session).is_some()
        || ["style", "width", "color"]
            .iter()
            .all(|key| params.get(key).is_none())
    {
        return (draw.run)(session, params);
    }

    let layout = session.layout();
    let page = p::u64(params, "page")
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| CmdError::Params("A page is required.".into()))?;
    let stroke = table_draw::stroke(
        &layout,
        page,
        p::req_f32(params, "x0")?,
        p::req_f32(params, "y0")?,
        p::req_f32(params, "x1")?,
        p::req_f32(params, "y1")?,
    );
    // A vertical split may reuse a grid line inside a spanning cell. Only
    // rows that gain a cell actually acquire a new border.
    let mut splits = Vec::new();
    if let (Some(stroke), Some(page)) = (stroke, layout.pages.get(page)) {
        for (story, path, r, c) in crossed(page, stroke) {
            if let Some(row) = session.doc.table(story, path).and_then(|t| t.rows.get(r)) {
                splits.push((story, path, r, c, row.cells.len()));
            }
        }
    }

    let result = (draw.run)(session, params)?;
    let focus = &session.sel.drag.end;
    let (path, ..) = focus
        .path
        .cell()
        .ok_or_else(|| CmdError::Failed("Missing drawn table.".into()))?;
    let table = session.doc.table_mut(focus.story, &path)?;
    let line = border(params);
    if matches!(stroke, Some(Stroke::Rect(_))) {
        set_edges(table.props.borders.get_or_insert_default(), "outside", line)?;
    }
    for (story, target, r, c, count) in splits {
        if story != focus.story || target != &path {
            continue;
        }
        match stroke {
            Some(Stroke::Cut(CutDirection::Vertical, _, _))
                if table.rows[r].cells.len() > count =>
            {
                let cells = &mut table.rows[r].cells;
                cells[c].props.borders.get_or_insert_default().outer[1] = Some(line);
                cells[c + 1].props.borders.get_or_insert_default().outer[3] = Some(line);
            }
            Some(Stroke::Cut(CutDirection::Horizontal, _, _)) => {
                table.rows[r].cells[c]
                    .props
                    .borders
                    .get_or_insert_default()
                    .outer[2] = Some(line);
                table.rows[r + 1].cells[c]
                    .props
                    .borders
                    .get_or_insert_default()
                    .outer[0] = Some(line);
            }
            _ => {}
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        doc::{Document, Table},
        editor_session,
    };
    use serde_json::json;

    fn table(session: &Session) -> &Table {
        let focus = &session.sel.drag.end;
        session
            .doc
            .table(focus.story, &focus.path.cell().unwrap().0)
            .unwrap()
    }

    fn cell(session: &mut Session, row: usize, col: usize) -> [f32; 4] {
        session.layout().pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell {
                    row: r,
                    cell: c,
                    rect,
                    ..
                } if (*r, *c) == (row, col) => Some([rect.x, rect.y, rect.right(), rect.bottom()]),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn drawn_outline_and_dividers_keep_independent_pens() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        let outline = json!({"page":0,"x0":85,"y0":85,"x1":285,"y1":185,
            "style":"dashed","width":1.5,"color":"336699"});
        session.run("table.draw", &outline)?;
        let outer = table(&session).props.borders.unwrap();
        for side in [
            outer.outer[0],
            outer.outer[2],
            outer.outer[3],
            outer.outer[1],
        ] {
            assert_eq!(side, Some(border(&outline)));
        }

        let [x0, y0, x1, y1] = cell(&mut session, 0, 0);
        let y = (y0 + y1) / 2.;
        let across = json!({"page":0,"x0":x1,"y0":y,"x1":x0,"y1":y,
            "style":"double","width":2.25,"color":"B92E2E"});
        session.run("table.draw", &across)?;
        let rows = &table(&session).rows;
        assert_eq!(
            rows[0].cells[0].props.borders.unwrap().outer[2],
            Some(border(&across))
        );
        assert_eq!(
            rows[1].cells[0].props.borders.unwrap().outer[0],
            Some(border(&across))
        );
        let before = table(&session).clone();

        let [x0, y0, x1, _] = cell(&mut session, 0, 0);
        let [_, _, _, y1] = cell(&mut session, 1, 0);
        let x = (x0 + x1) / 2.;
        let down = json!({"page":0,"x0":x,"y0":y0,"x1":x,"y1":y1,
            "style":"dotted","width":3.,"color":"237D4C"});
        session.run("table.draw", &down)?;
        let drawn = table(&session);
        assert_eq!(drawn.props.borders, Some(outer));
        for row in &drawn.rows {
            assert_eq!(
                row.cells[0].props.borders.unwrap().outer[1],
                Some(border(&down))
            );
            assert_eq!(
                row.cells[1].props.borders.unwrap().outer[3],
                Some(border(&down))
            );
        }
        assert_eq!(
            drawn.rows[0].cells[1].props.borders.unwrap().outer[2],
            Some(border(&across))
        );
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("drawn.docx");
        crate::Storage::default().save(&file, &session.doc, true)?;
        let (_, doc) = crate::Storage::open(&file, std::fs::read(&file)?)?;
        let saved = doc.body.iter().find_map(|block| block.as_table()).unwrap();
        let first = saved.rows[0].cells[0].props.borders.unwrap();
        assert_eq!(
            saved.props.borders.unwrap().outer[0],
            Some(border(&outline))
        );
        assert_eq!(first.outer[2], Some(border(&across)));
        assert_eq!(first.outer[1], Some(border(&down)));

        session.run("edit.undo", &json!({}))?;
        assert_eq!(table(&session), &before);
        Ok(())
    }

    #[test]
    fn splitting_a_span_reuses_the_grid_without_repainting_other_rows() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        session.run("insert.table", &json!({"cols":1,"rows":2}))?;
        for (row, style) in [(0, "double"), (1, "dotted")] {
            let [x0, y0, x1, y1] = cell(&mut session, row, 0);
            let x = (x0 + x1) / 2.;
            let params = json!({"page":0,"x0":x,"y0":y0,"x1":x,"y1":y1,"style":style,"width":2.});
            session.run("table.draw", &params)?;
            let t = table(&session);
            assert_eq!(t.grid.len(), 2);
            let cells = &t.rows[row].cells;
            assert_eq!(
                cells[0].props.borders.unwrap().outer[1],
                Some(border(&params))
            );
            assert_eq!(
                cells[1].props.borders.unwrap().outer[3],
                Some(border(&params))
            );
            assert_eq!(
                t.rows[0].cells[0].props.borders.unwrap().outer[1]
                    .unwrap()
                    .style,
                BorderStyle::Double
            );
            if row == 0 {
                assert!(t.rows[1].cells[0].props.borders.is_none());
            }
        }
        Ok(())
    }
}
