//! Direct table formatting and the page-space border painter.

pub(crate) mod draw;
pub(crate) mod erase;

use crate::{
    Session,
    doc::{
        Block, Path, StoryRef,
        props::{Align, Border, BorderStyle, Borders, Rgb},
    },
    layout::{DocLayout, Page, Placed},
};
use serde_json::Value;
use skaf_docs_engine::{CmdError, CmdResult, CommandSpec, cmd::table_style::set_edges};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn commands() -> [CommandSpec; 4] {
    [
        CommandSpec::new(
            "table.applyBorders",
            "Apply table borders",
            "Table Design › Borders",
            apply_borders,
        )
        .params(r#"{"kind": "all|outside|inside|none|top|bottom|left|right", "style"?: string, "width"?: pt, "color"?: "RRGGBB"}"#)
        .when(|session| {
            formatting_restricted(session).or_else(|| {
                session
                    .sel.drag.end
                    .path
                    .cell()
                    .is_none()
                    .then_some("Select a table.")
            })
        }),
        CommandSpec::new(
            "table.paintBorder",
            "Paint table border",
            "Table Design › Borders",
            paint_border,
        )
        .params(r#"{"page": n, "x": pt, "y": pt, "style"?: string, "width"?: pt, "color"?: "RRGGBB"} or {"points": [[page, x, y, horizontal?], ...], "style"?: string, "width"?: pt, "color"?: "RRGGBB"}"#)
        .when(formatting_restricted),
        CommandSpec::new(
            "table.horizontalAlign",
            "Align cell text",
            "Table Layout › Alignment",
            horizontal_align,
        )
        .params(r#"{"value":"left|center|right"}"#)
        .when(cell_formatting_restricted),
        CommandSpec::new(
            "table.cellMargin",
            "Set active cell margin",
            "Table Layout › Alignment",
            set_cell_margin,
        )
        .params(r#"{"left": pt} or {"right": pt}"#)
        .when(cell_formatting_restricted),
    ]
}

fn cell_formatting_restricted(session: &Session) -> Option<&'static str> {
    formatting_restricted(session).or_else(|| {
        session
            .sel
            .drag
            .end
            .path
            .cell()
            .is_none()
            .then_some("Select a table cell.")
    })
}

// table.cellAlign also overwrites each cell's vertical alignment. Apply only
// the horizontal component to every direct paragraph, including outside the caret.
fn horizontal_align(session: &mut Session, params: &Value) -> CmdResult {
    let align = match params["value"].as_str() {
        Some("left") => Align::Left,
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        _ => return Err(CmdError::Params("Expected left, center or right.".into())),
    };
    let focus = &session.sel.drag.end;
    let story = focus.story;
    let (path, _, _) = focus
        .path
        .cell()
        .ok_or_else(|| CmdError::Disabled("Select a table cell.".into()))?;
    let cells = crate::selected_cells(session);
    let table = session.doc.table_mut(story, &path)?;
    for (row, column) in cells {
        let Some(cell) = table
            .rows
            .get_mut(row)
            .and_then(|row| row.cells.get_mut(column))
        else {
            continue;
        };
        for block in &mut cell.blocks {
            if let Block::Text(para) = std::sync::Arc::make_mut(block) {
                para.props.align = Some(align);
            }
        }
    }
    touch_table(session, story, &path)
}

fn formatting_restricted(session: &Session) -> Option<&'static str> {
    session
        .doc
        .settings
        .protect_formatting
        .then_some("Formatting is limited to the document's styles.")
}

fn border(params: &Value) -> Border {
    let style = params["style"]
        .as_str()
        .map_or(BorderStyle::Single, BorderStyle::from_ooxml);
    if style == BorderStyle::None {
        return Border::default();
    }
    Border {
        style,
        color: params["color"].as_str().and_then(Rgb::parse),
        metrics: From::from((
            params["width"].as_f64().unwrap_or(0.5).clamp(0.25, 6.) as f32,
            0.,
        )),
    }
}

fn touch_table(session: &mut Session, story: StoryRef, path: &Path) -> CmdResult {
    for para in session.doc.para_paths(story) {
        if para.0.len() > path.0.len() && para.0.starts_with(&path.0) {
            session.doc.para_mut(story, &para)?.touch();
        }
    }
    session.touch();
    Ok(Value::Null)
}

fn set_cell_margin(session: &mut Session, params: &Value) -> CmdResult {
    let (side, length) = match (params.get("left"), params.get("right")) {
        (Some(value), None) => (1, value.as_f64()),
        (None, Some(value)) => (3, value.as_f64()),
        _ => (0, None),
    };
    let length = length
        .filter(|value| value.is_finite())
        .ok_or_else(|| CmdError::Params("A left or right margin is required.".into()))?
        .clamp(0., 144.) as f32;
    let focus = &session.sel.drag.end;
    let story = focus.story;
    let (path, row, cell) = focus
        .path
        .cell()
        .ok_or_else(|| CmdError::Disabled("Select a table cell.".into()))?;
    let props = &mut session
        .doc
        .table_mut(story, &path)?
        .rows
        .get_mut(row)
        .and_then(|row| row.cells.get_mut(cell))
        .ok_or_else(|| CmdError::Failed("The selected cell does not exist.".into()))?
        .props;
    if let Some(margins) = &mut props.margins {
        margins[side] = length;
    } else {
        props.partial_margins.get_or_insert_default()[side] = Some(length);
    }
    touch_table(session, story, &path)
}

fn apply_borders(session: &mut Session, params: &Value) -> CmdResult {
    let kind = params["kind"].as_str().unwrap_or("all");
    if !matches!(
        kind,
        "all" | "outside" | "inside" | "none" | "top" | "bottom" | "left" | "right"
    ) {
        return Err(CmdError::Params(format!(
            "Unknown border placement {kind:?}."
        )));
    }
    if session.cell_range().is_some() {
        // Paragraph Borders also handles explicit cell blocks, including merged cells.
        // Use its handler inside this command's existing undo checkpoint.
        let run = session
            .registry
            .get("para.borders")
            .ok_or_else(|| CmdError::Unknown("para.borders".into()))?
            .run;
        return run(session, params);
    }
    let (path, _, _) = session
        .sel
        .drag
        .end
        .path
        .cell()
        .ok_or_else(|| CmdError::Disabled("Select a table.".into()))?;
    let story = session.sel.drag.end.story;
    let table = session.doc.table_mut(story, &path)?;
    let mut borders = table.props.borders.unwrap_or_default();
    if matches!(kind, "inside" | "outside") {
        borders = Borders::all(Border::default());
    }
    set_edges(&mut borders, kind, border(params))?;
    table.props.borders = Some(borders);

    let last_row = table.rows.len().saturating_sub(1);
    for (r, row) in table.rows.iter_mut().enumerate() {
        let last_cell = row.cells.len().saturating_sub(1);
        for (c, cell) in row.cells.iter_mut().enumerate() {
            let Some(borders) = &mut cell.props.borders else {
                continue;
            };
            match kind {
                "top" if r == 0 => borders.outer[0] = None,
                "bottom" if r == last_row => borders.outer[2] = None,
                "left" if c == 0 => borders.outer[3] = None,
                "right" if c == last_cell => borders.outer[1] = None,
                "all" | "none" | "inside" | "outside" => cell.props.borders = None,
                _ => {}
            }
        }
    }
    touch_table(session, story, &path)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Top,
    Left,
    Bottom,
    Right,
}

impl Side {
    fn horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Left => Self::Right,
            Self::Bottom => Self::Top,
            Self::Right => Self::Left,
        }
    }

    fn set(self, borders: &mut Borders, line: Border) {
        *match self {
            Self::Top => &mut borders.outer[0],
            Self::Left => &mut borders.outer[3],
            Self::Bottom => &mut borders.outer[2],
            Self::Right => &mut borders.outer[1],
        } = Some(line);
    }
}

struct CellEdge<'a> {
    story: StoryRef,
    table: &'a Path,
    row: usize,
    cell: usize,
    side: Side,
    axis: f32,
    span: (f32, f32),
}

fn page_edges(page: &Page) -> impl Iterator<Item = CellEdge<'_>> {
    page.items
        .iter()
        .chain(&page.header)
        .chain(&page.footer)
        .filter_map(|item| match item {
            Placed::Cell {
                rect,
                story,
                table,
                row,
                cell,
                covered: false,
                ..
            } => Some(
                [
                    (Side::Top, rect.y, (rect.x, rect.right())),
                    (Side::Left, rect.x, (rect.y, rect.bottom())),
                    (Side::Bottom, rect.bottom(), (rect.x, rect.right())),
                    (Side::Right, rect.right(), (rect.y, rect.bottom())),
                ]
                .map(|(side, axis, span)| CellEdge {
                    story: *story,
                    table,
                    row: *row,
                    cell: *cell,
                    side,
                    axis,
                    span,
                }),
            ),
            _ => None,
        })
        .flatten()
}

fn nearest_edge(page: &Page, x: f32, y: f32, horizontal: Option<bool>) -> Option<CellEdge<'_>> {
    page_edges(page)
        .filter(|edge| horizontal.is_none_or(|axis| edge.side.horizontal() == axis))
        .filter_map(|edge| {
            let (along, across) = if edge.side.horizontal() {
                (x, y)
            } else {
                (y, x)
            };
            let distance = (edge.axis - across).abs();
            (distance <= 4. && along >= edge.span.0 && along <= edge.span.1)
                .then_some((edge, distance))
        })
        .min_by(|(a, da), (b, db)| {
            da.total_cmp(db)
                .then_with(|| b.table.0.len().cmp(&a.table.0.len()))
        })
        .map(|(edge, _)| edge)
}

/// The painter's target, in page points, for the hover preview.
pub fn border_segment(layout: &DocLayout, page: usize, x: f32, y: f32) -> Option<[(f32, f32); 2]> {
    border_segment_on_axis(layout, page, x, y, None)
}

pub fn border_segment_on_axis(
    layout: &DocLayout,
    page: usize,
    x: f32,
    y: f32,
    horizontal: Option<bool>,
) -> Option<[(f32, f32); 2]> {
    let edge = nearest_edge(layout.pages.get(page)?, x, y, horizontal)?;
    Some([edge.span.0, edge.span.1].map(|p| {
        if edge.side.horizontal() {
            (p, edge.axis)
        } else {
            (edge.axis, p)
        }
    }))
}

type BorderPoint = (usize, f32, f32, Option<bool>);

fn border_points(params: &Value) -> Result<Vec<BorderPoint>, CmdError> {
    let read_point = |page: &Value, x: &Value, y: &Value| {
        let page = usize::try_from(page.as_u64()?).ok()?;
        Some((page, x.as_f64()? as f32, y.as_f64()? as f32))
    };
    let bad_point = || CmdError::Params("A page and position are required for each border.".into());
    if let Some(points) = params.get("points") {
        points
            .as_array()
            .ok_or_else(bad_point)?
            .iter()
            .map(|p| {
                let (page, x, y) = read_point(&p[0], &p[1], &p[2]).ok_or_else(bad_point)?;
                Ok((page, x, y, p[3].as_bool()))
            })
            .collect()
    } else {
        let (page, x, y) =
            read_point(&params["page"], &params["x"], &params["y"]).ok_or_else(bad_point)?;
        Ok(vec![(page, x, y, None)])
    }
}

fn paint_border(session: &mut Session, params: &Value) -> CmdResult {
    let points = border_points(params)?;

    // Resolve the entire stroke against the same layout before any table changes.
    let layout = session.layout();
    let mut updates = BTreeMap::<_, BTreeSet<_>>::new();
    for (page, x, y, horizontal) in points {
        let Some(page) = layout.pages.get(page) else {
            continue;
        };
        let Some(edge) = nearest_edge(page, x, y, horizontal) else {
            continue;
        };
        // A neighbor's explicit border can win when the layout resolves a shared edge.
        let facing = page_edges(page).filter(|other| {
            other.story == edge.story
                && other.table == edge.table
                && other.side == edge.side.opposite()
                && (other.axis - edge.axis).abs() < 0.25
                && other.span.0 < edge.span.1
                && other.span.1 > edge.span.0
        });
        let sides = updates.entry((edge.story, edge.table)).or_default();
        sides.insert((edge.row, edge.cell, edge.side));
        sides.extend(facing.map(|e| (e.row, e.cell, e.side)));
    }

    let line = border(params);
    for ((story, path), sides) in updates {
        let table = session.doc.table_mut(story, path)?;
        let rtl = table.props.bidi_visual;
        for (row, col, side) in sides {
            if let Some(cell) = table
                .rows
                .get_mut(row)
                .and_then(|row| row.cells.get_mut(col))
            {
                let side = if rtl && !side.horizontal() {
                    side.opposite()
                } else {
                    side
                };
                side.set(cell.props.borders.get_or_insert_default(), line);
            }
        }
        touch_table(session, story, path)?;
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        doc::{Document, Table},
        editor_session,
    };
    use serde_json::json;

    fn session() -> Session {
        let mut session = editor_session(Document::new());
        session
            .run("insert.table", &json!({"cols":2,"rows":2}))
            .unwrap();
        session
    }

    fn table(session: &Session) -> &Table {
        let focus = &session.sel.drag.end;
        let (path, _, _) = focus.path.cell().unwrap();
        session.doc.table(focus.story, &path).unwrap()
    }

    #[test]
    fn cell_alignment_preserves_the_other_axis_across_a_selection() -> anyhow::Result<()> {
        use crate::doc::props::VAlign;
        let mut s = session();
        s.run("table.cellAlign", &json!({"value":"bottomLeft"}))?;
        s.run("table.selectRow", &json!({}))?;
        let original = table(&s).clone();
        s.run("table.horizontalAlign", &json!({"value":"right"}))?;
        let row = &table(&s).rows[0];
        assert_eq!(row.cells[0].props.valign, Some(VAlign::Bottom));
        assert_eq!(
            row.cells[1].props.valign,
            original.rows[0].cells[1].props.valign
        );
        for cell in &row.cells {
            assert_eq!(
                cell.blocks[0].as_para().unwrap().props.align,
                Some(Align::Right)
            );
        }
        assert_eq!(table(&s).rows[1], original.rows[1]);
        s.run("edit.undo", &json!({}))?;
        assert_eq!(*table(&s), original);
        s.doc.settings.protect_formatting = true;
        assert!(
            s.run("table.horizontalAlign", &json!({"value":"center"}))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn active_cell_margin_preserves_other_sides_and_round_trips() -> anyhow::Result<()> {
        let mut session = session();
        session.run("table.cellMargins", &json!({"left":6.,"right":8.,"top":3.}))?;
        session.run("table.cellMargin", &json!({"right":14.}))?;
        let previous = table(&session).clone();
        let selection = session.sel.clone();
        session.run("table.cellMargin", &json!({"left":20.}))?;
        assert_eq!(session.sel, selection);

        let dir = tempfile::tempdir()?;
        let file = dir.path().join("cell-margin.docx");
        crate::Storage::default().save(&file, &session.doc, true)?;
        let (_, doc) = crate::Storage::open(&file, std::fs::read(&file)?)?;
        let saved = doc.body.iter().find_map(|block| block.as_table()).unwrap();
        assert_eq!(saved.props.cell_margins, previous.props.cell_margins);
        assert_eq!(
            crate::layout::cell_margins(&doc, saved, 0, 0),
            [3., 20., 0., 14.]
        );
        assert_eq!(
            crate::layout::cell_margins(&doc, saved, 0, 1),
            [3., 6., 0., 8.]
        );
        assert_eq!(
            saved.rows[0].cells[0].props.partial_margins,
            Some([None, Some(20.), None, Some(14.)])
        );

        session.run("edit.undo", &json!({}))?;
        assert_eq!(*table(&session), previous);
        Ok(())
    }

    #[test]
    fn styled_borders_target_table_or_selected_cell_block() {
        let mut session = session();
        let outside = json!({"kind":"outside","style":"dotted","width":2.,"color":"821048"});
        session.run("table.applyBorders", &outside).unwrap();
        let borders = table(&session).props.borders.unwrap();
        assert_eq!(borders.outer[3], Some(border(&outside)));
        assert_eq!(borders.seams[1], Some(Border::default()));

        session.run("table.selectRow", &json!({})).unwrap();
        let all = json!({"kind":"all","style":"double"});
        session.run("table.applyBorders", &all).unwrap();
        assert_eq!(table(&session).props.borders, Some(borders));
        assert_eq!(
            table(&session).rows[0].cells[0]
                .props
                .borders
                .unwrap()
                .outer[0],
            Some(border(&all))
        );
        assert_eq!(
            table(&session).rows[1].cells[0]
                .props
                .borders
                .unwrap()
                .outer[3],
            None
        );
        session.run("edit.undo", &json!({})).unwrap();
        assert!(table(&session).rows[0].cells[0].props.borders.is_none());
    }

    #[test]
    fn moved_table_retains_dimensions_and_border_style_in_docx() -> anyhow::Result<()> {
        let mut session = session();
        session.run("table.columnWidth", &json!({"width":100.}))?;
        session.run("table.rowHeight", &json!({"height":36.}))?;
        let pen = json!({"kind":"all","style":"dashed","width":1.5,"color":"336699"});
        session.run("table.applyBorders", &pen)?;
        let (path, ..) = session.sel.drag.end.path.cell().unwrap();
        let (handle, _) = crate::table_mouse::caret_handles(
            &session.layout(),
            &session.doc,
            StoryRef::Body,
            &path,
            0,
        );
        let handle = handle.unwrap();
        let (x, y) = (handle.x + handle.w / 2., handle.y + handle.h / 2.);
        session.run(
            "table.moveDrag",
            &json!({"page":0,"x":x,"y":y,"toX":x+12.,"toY":y+25.}),
        )?;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("table.docx");
        crate::Storage::default().save(&file, &session.doc, true)?;
        let (_, doc) = crate::Storage::open(&file, std::fs::read(&file)?)?;
        let table = doc.body.iter().find_map(|block| block.as_table()).unwrap();
        assert!(table.props.float.is_some());
        assert_eq!(table.grid[0], 100.);
        assert_eq!(table.rows[0].props.height, Some(36.));
        assert_eq!(table.props.borders.unwrap().outer[0], Some(border(&pen)));
        Ok(())
    }

    #[test]
    fn painting_a_shared_border_updates_both_cells_and_undoes_once() {
        let mut session = session();
        let layout = session.layout();
        let page = &layout.pages[0];
        let rect = page
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell {
                    rect,
                    row: 0,
                    cell: 0,
                    ..
                } => Some(rect),
                _ => None,
            })
            .unwrap();
        let (x, y) = (rect.right(), rect.y + rect.h / 2.);
        assert_eq!(
            border_segment(&layout, 0, x, y),
            Some([(x, rect.y), (x, rect.bottom())])
        );

        let pen = json!({"page":0,"x":x,"y":y,"style":"dashed","width":1.5,"color":"336699"});
        let selection = session.sel.clone();
        let old = table(&session).rows[0].cells[1].props.borders;
        session.run("table.paintBorder", &pen).unwrap();
        assert_eq!(session.sel, selection);
        let cells = &table(&session).rows[0].cells;
        assert_eq!(cells[0].props.borders.unwrap().outer[1], Some(border(&pen)));
        assert_eq!(cells[1].props.borders.unwrap().outer[3], Some(border(&pen)));
        session.run("edit.undo", &json!({})).unwrap();
        assert_eq!(table(&session).rows[0].cells[1].props.borders, old);
    }
}
