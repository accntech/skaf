//! Rectangular text selection and its interaction with whole-cell selection.

use crate::{CmdError, CmdResult, ColumnBlock, CommandSpec, Selection, Session, p};
use document::{Block, Document, Paragraph, Pos, edit::Fragment};
use layout::hit::ColumnSelection;
use serde_json::{Value, json};

const LINE_LIMIT: usize = 100_000;

pub fn specs() -> Vec<CommandSpec> {
    let select = CommandSpec::new("select.column", "Select text column", "Editing › Selection", select_column)
        .key("Mod+Shift+F8")
        .params(
            r#"{"anchor": Pos, "focus": Pos} | {"from": {"page": n, "x": pt, "y": pt}, "to": {"page": n, "x": pt, "y": pt}, "story"?: StoryRef} | {"on"?: bool} (without coordinates, toggle block selection and use arrow keys to extend it)"#,
        )
        .pure();
    vec![select]
}

struct PagePoint {
    page: usize,
    x: f32,
    y: f32,
}

impl PagePoint {
    fn read(value: &Value, key: &str) -> Result<Self, CmdError> {
        let make =
            || Some(Self { page: usize::try_from(p::u64(value, "page")?).unwrap_or(usize::MAX), x: p::f32(value, "x")?, y: p::f32(value, "y")? });
        make().ok_or_else(|| CmdError::Params(format!("`{key}` needs `page`, `x` and `y`")))
    }
}

fn read_position(value: &Value, key: &str) -> Result<Pos, CmdError> {
    super::parse_pos(value).ok_or_else(|| CmdError::Params(format!("bad `{key}`")))
}

fn select_column(session: &mut Session, params: &Value) -> CmdResult {
    match (params.get("anchor").zip(params.get("focus")), params.get("from").zip(params.get("to"))) {
        (Some((anchor, focus)), _) => {
            let ends = Selection::new(session.doc.clamp(&read_position(anchor, "anchor")?), session.doc.clamp(&read_position(focus, "focus")?));
            if ends.drag.start.story != ends.drag.end.story {
                return Err(CmdError::Params("Place both `anchor` and `focus` in a single story.".into()));
            }
            let layout = session.layout();
            let caret_x = |pos: &Pos, key: &str| {
                layout.caret_on(pos, session.page_hint).map(|caret| caret.x).ok_or_else(|| CmdError::Failed(format!("`{key}` isn't laid out")))
            };
            let corners = (caret_x(&ends.drag.start, "anchor")?, caret_x(&ends.drag.end, "focus")?);
            install(session, ends, corners);
        }
        (_, Some((start, finish))) => {
            let from = PagePoint::read(start, "from")?;
            let to = PagePoint::read(finish, "to")?;
            let story = super::story_param(session, params);
            let layout = session.layout();
            let hit = |point: &PagePoint, key: &str| {
                layout.hit(point.page, point.x, point.y, story).ok_or_else(|| CmdError::Params(format!("no text at `{key}`")))
            };
            let ends = Selection::new(hit(&from, "from")?, hit(&to, "to")?);
            session.page_hint = to.page;
            install(session, ends, (from.x, to.x));
        }
        _ => {
            let extending = p::bool(params, "on").unwrap_or(!session.column_mode());
            session.column_selection.set_extending(extending);
            if extending {
                let pos = session.sel.drag.end.clone();
                let x = session.layout().caret_on(&pos, session.page_hint).map_or(0., |caret| caret.x);
                install(session, Selection::caret(pos), (x, x));
                session.status = "Extend the column selection with the arrow keys. Press Esc to finish.".into();
            } else {
                session.status.clear();
            }
        }
    }
    Ok(selection_json(session))
}

fn install(session: &mut Session, ends: Selection, (anchor_x, focus_x): (f32, f32)) {
    let finite = |x: f32| if x.is_finite() { x } else { 0. };
    let (anchor_x, focus_x) = (finite(anchor_x), finite(focus_x));
    let selection = ColumnSelection::new([&ends.drag.start, &ends.drag.end], [anchor_x, focus_x], session.page_hint, LINE_LIMIT);
    let segments = session.layout().column_segments(&session.doc, selection);
    session.sel = ends.clone();
    session.column_selection.replace_block(Some(ColumnBlock { sel: ends, axes: Some(crate::doc_state::ColumnAxes(anchor_x, focus_x)), segments, cells: None }));
    session.clear_pending_formatting();
}

fn same_paragraph(a: &Pos, b: &Pos) -> bool {
    a.story == b.story && a.path == b.path
}

fn selection_json(session: &Session) -> Value {
    let mut result = json!({
        "anchor": super::pos_json(&session.sel.drag.start),
        "focus": super::pos_json(&session.sel.drag.end),
        "columnMode": session.column_mode(),
    });
    let rows = session.column_segments().unwrap_or_default().iter().map(|(a, b)| {
        let start = session.doc.clamp(a);
        let end = session.doc.clamp(b);
        let range = start.off.min(end.off)..start.off.max(end.off);
        let text = same_paragraph(&start, &end)
            .then(|| session.doc.para_at(&start).and_then(|paragraph| paragraph.text.get(range)))
            .flatten()
            .unwrap_or_default();
        Value::from(text)
    });
    result["rows"] = Value::Array(rows.collect());
    result
}

enum BlockAction {
    Pass,
    Copy,
    Cut,
    Delete,
    FormatRows,
    Replace { paste: bool },
    Collapse,
}

enum Navigation {
    ExtendRectangle,
    ExtendStream,
    Ordinary,
}

impl Navigation {
    fn for_command(session: &Session, id: &str, params: &Value) -> Self {
        if !id.starts_with("caret.") {
            return Self::Ordinary;
        }
        if session.column_mode() && id != "caret.set" {
            Self::ExtendRectangle
        } else if p::bool(params, "extend") == Some(true) {
            Self::ExtendStream
        } else {
            Self::Ordinary
        }
    }
}

impl BlockAction {
    fn for_command(id: &str, mutates: bool, cells: bool) -> Self {
        if cells && (id.starts_with("table.") || matches!(id, "text.tab" | "text.backTab" | "edit.copy" | "edit.cut" | "edit.paste")) {
            return Self::Pass;
        }
        match id {
            "edit.copy" => Self::Copy,
            "edit.cut" => Self::Cut,
            "format.changeCase" | "format.clear" | "format.resetChar" => Self::FormatRows,
            "select.column" => Self::Pass,
            _ if is_deletion(id) => Self::Delete,
            _ if is_formatting(id) || !mutates => Self::Pass,
            _ if id.starts_with("text.") => Self::Replace { paste: false },
            _ if id.starts_with("edit.paste") && id != "edit.pasteFormat" => Self::Replace { paste: true },
            _ => Self::Collapse,
        }
    }
}

fn is_deletion(id: &str) -> bool {
    matches!(id, "text.delete" | "text.backspace" | "text.deleteWordBack" | "text.deleteWordForward")
}

fn is_formatting(id: &str) -> bool {
    id.starts_with("format.") || id.starts_with("para.")
}

/// Route commands that act on a rectangle. Stream selections keep their usual handlers.
pub(crate) fn dispatch(
    session: &mut Session,
    id: &str,
    mutates: bool,
    mut run: impl FnMut(&mut Session, &Value) -> CmdResult,
    params: &Value,
) -> CmdResult {
    if session.column_selection.block().is_some_and(|block| block.sel != session.sel) {
        session.clear_rectangular_selection();
    }
    let places_caret = matches!(id, "caret.set" | "select.collapse");
    if places_caret || (session.has_style_selection() && id.starts_with("select.") && id != "select.style") {
        session.clear_column_block();
    }
    let navigation = Navigation::for_command(session, id, params);
    if matches!(navigation, Navigation::ExtendRectangle) {
        let mut arguments = params.clone();
        if let Some(map) = arguments.as_object_mut() {
            map.insert("extend".into(), Value::Bool(true));
        } else {
            arguments = json!({"extend": true});
        }
        run(session, &arguments)?;
        extend_rectangle(session);
        return Ok(selection_json(session));
    }
    if places_caret || mutates && !is_formatting(id) {
        session.column_selection.set_extending(false);
    }
    if matches!(navigation, Navigation::ExtendStream) {
        return extend_stream(session, id, run, params);
    }
    if id == "text.backspace"
        && let Some(result) = super::table::backspace_cells(session)
    {
        return result;
    }
    if is_deletion(id)
        && let Some(result) = super::table::clear_cells(session)
    {
        return result;
    }
    let Some(rows) = session.column_segments() else { return run(session, params) };
    match BlockAction::for_command(id, mutates, session.cell_range().is_some()) {
        BlockAction::Pass => run(session, params),
        BlockAction::Copy | BlockAction::Cut => {
            let fragment = clipboard_fragment(&session.doc, rows);
            let text = fragment.clipboard_text();
            let copied = super::edit::copy_result(session, fragment, text)?;
            if id == "edit.cut" {
                erase_block(session)?;
            }
            Ok(copied)
        }
        BlockAction::Delete => {
            let anchor_state = super::anchored_text_boxes_before_delete(session);
            erase_block(session)?;
            if let Some(previous) = anchor_state {
                super::repair_deleted_text_boxes(session, &previous);
            }
            super::sel_result(session)
        }
        BlockAction::FormatRows => format_rows(session, run, params),
        BlockAction::Replace { paste } => {
            let word_replacement = paste && super::paste::block_starts_with_word(session, rows);
            erase_block(session)?;
            let adjusts = session.prefs.paste_adjusts_spacing;
            session.prefs.paste_adjusts_spacing = adjusts && !word_replacement;
            let edited = run(session, params);
            session.prefs.paste_adjusts_spacing = adjusts;
            edited
        }
        BlockAction::Collapse => {
            session.sel = Selection::caret(first_corner(session, rows));
            session.clear_column_block();
            run(session, params)
        }
    }
}

fn extend_rectangle(session: &mut Session) {
    let Some(block) = session.column_selection.block() else { return };
    let focus = session.sel.drag.end.clone();
    let ends = Selection::new(block.sel.drag.start.clone(), focus);
    let Some(crate::doc_state::ColumnAxes(anchor_x, fallback_x)) = block.axes else { return };
    let focus_x = session.goal_x.unwrap_or_else(|| session.layout().caret_on(&ends.drag.end, session.page_hint).map_or(fallback_x, |caret| caret.x));
    install(session, ends, (anchor_x, focus_x));
}

fn extend_stream(session: &mut Session, id: &str, mut run: impl FnMut(&mut Session, &Value) -> CmdResult, params: &Value) -> CmdResult {
    let cells = session.cell_range().cloned();
    let ends = session.sel_ends().clone();
    let recorded = std::mem::replace(&mut session.sel, ends.clone());
    if let Err(error) = run(session, params) {
        session.sel = recorded;
        return Err(error);
    }
    let focus = session.sel.drag.end.clone();
    let lateral = matches!(id, "caret.left" | "caret.right");
    if !lateral || !super::table::select_cell_first(session, &ends, &focus, cells.as_ref()) {
        super::table::extend_selection(session, focus);
    }
    super::sel_result(session)
}

fn first_corner(session: &Session, rows: &[(Pos, Pos)]) -> Pos {
    rows.first().map_or_else(|| session.sel.drag.end.clone(), |(first, _)| session.doc.clamp(first))
}

fn clipboard_fragment(doc: &Document, rows: &[(Pos, Pos)]) -> Fragment {
    let mut paragraphs = Vec::with_capacity(rows.len());
    let mut parts = std::collections::BTreeMap::new();
    for (a, b) in rows {
        let (start, end) = (doc.clamp(a), doc.clamp(b));
        let mut row = if same_paragraph(&start, &end) && start != end {
            let selection = doc.copy_range(&start, &end);
            parts.extend(selection.parts);
            selection
                .blocks
                .into_iter()
                .find_map(|block| match block {
                    Block::Text(paragraph) => Some(paragraph),
                    Block::Grid(_) => None,
                })
                .unwrap_or_default()
        } else {
            Paragraph::new()
        };
        row.section = None;
        paragraphs.push(Block::Text(row));
    }
    let media = doc.media_of_blocks(&paragraphs);
    doc.with_link_marks(Fragment::new(paragraphs, parts, media))
}

pub(super) fn delete_cell_segments(session: &mut Session) -> Result<(), CmdError> {
    if session.cell_range().is_some() && session.column_segments().is_some() {
        erase_block(session)?;
    }
    Ok(())
}

/// Consume the row vector while editing. Re-clamp after each deletion since offsets change.
fn erase_block(session: &mut Session) -> Result<(), CmdError> {
    let Some(block) = session.column_selection.replace_block(None) else { return Ok(()) };
    for (a, b) in block.segments.iter().rev() {
        let (start, end) = (session.doc.clamp(a), session.doc.clamp(b));
        if start == end || !same_paragraph(&start, &end) {
            continue;
        }
        let removed = if session.doc.settings.track_changes {
            super::track_delete(session, &start, &end).map(|_| ())
        } else {
            session.doc.delete_range(&start, &end).map(|_| ()).map_err(Into::into)
        };
        if let Err(error) = removed {
            session.column_selection.replace_block(Some(block));
            return Err(error);
        }
    }
    session.sel = Selection::caret(first_corner(session, &block.segments));
    session.column_selection.set_extending(false);
    session.goal_x = None;
    session.clear_pending_formatting();
    Ok(())
}

fn format_rows(session: &mut Session, mut run: impl FnMut(&mut Session, &Value) -> CmdResult, params: &Value) -> CmdResult {
    if let Some(block) = session.column_selection.replace_block(None) {
        let mut outcome = Ok(());
        for (a, b) in block.segments.iter().rev() {
            let (anchor, focus) = (session.doc.clamp(a), session.doc.clamp(b));
            if anchor != focus && same_paragraph(&anchor, &focus) {
                session.sel = Selection::new(anchor, focus);
                if let Err(error) = run(session, params) {
                    outcome = Err(error);
                    break;
                }
            }
        }
        session.sel = block.sel.clone();
        session.column_selection.replace_block(Some(block));
        outcome?;
    }
    Ok(selection_json(session))
}
