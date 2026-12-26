use skaf_docs_model::{
    Path, Pos, StoryRef,
    control::{ControlKind, ControlRange},
    props::CharProps,
};

use super::{CANT_DELETE, CANT_EDIT, MARKER, denied, formatting};
use crate::{CmdError, Selection, Session};

pub fn prepare_edit(editor: &mut Session) -> Result<Option<CharProps>, CmdError> {
    if editor.sel.is_collapsed() {
        let point = editor.doc.typing_pos(&editor.sel.drag.end);
        let point = crate::cmd::protect::typing_pos(editor, &point);
        if point != editor.sel.drag.end {
            editor.sel = Selection::caret(point);
        }
        escape_control_boundary(editor);
    }

    let (begin, end) = editor.sel.ordered();
    let Some(range) = editor.doc.control_at(&begin) else { return Ok(None) };
    let control = &range.control;
    if !control.lock.can_edit() {
        return Err(denied(editor, CANT_EDIT));
    }
    if !control.kind.takes_typing() {
        let hint = match control.kind {
            ControlKind::CheckBox { .. } => "Select the box or use Toggle Check Box to switch it on or off.",
            ControlKind::DropDown { .. } => "Select one of the available list entries.",
            _ => "The control contains an image.",
        };
        return Err(denied(editor, hint));
    }
    if !control.showing_placeholder || !range.contains(&end) {
        return Ok(None);
    }

    let props = formatting::replacement(&editor.doc, &range);
    editor.sel = Selection::new(range.content_start(), range.markers.end);
    if let Some(control) = editor.doc.control_mut(&range.markers.start) {
        control.showing_placeholder = false;
    }
    Ok(Some(props))
}

fn escape_control_boundary(editor: &mut Session) {
    for _ in 0..16 {
        let at = &editor.sel.drag.end;
        let Some(range) = editor.doc.control_at(at) else { break };
        if range.control.lock.can_edit() && range.control.kind.takes_typing() {
            break;
        }
        let outside = if *at == range.end {
            Pos { off: range.end.off.saturating_add(MARKER), ..range.markers.end }
        } else if *at == range.content_start() {
            range.markers.start
        } else {
            break;
        };
        editor.sel = Selection::caret(outside);
    }
}

pub fn refuses_paragraph(editor: &Session) -> bool {
    let (begin, _) = editor.sel.ordered();
    editor.doc.control_at(&begin).is_some_and(|range| {
        matches!(range.control.kind, ControlKind::Text { multi_line: false } | ControlKind::CheckBox { .. } | ControlKind::DropDown { .. })
    })
}

type Boundary<'a> = (&'a Path, usize);

fn boundary(pos: &Pos) -> Boundary<'_> {
    (&pos.path, pos.off)
}

fn content_boundary(range: &ControlRange) -> Boundary<'_> {
    (&range.start.path, range.start.off.saturating_add(MARKER))
}

fn edit_intersects(range: &ControlRange, begin: Boundary<'_>, end: Boundary<'_>) -> bool {
    begin < boundary(&range.end) && end > content_boundary(range)
}

pub fn check_delete(editor: &mut Session, begin: &Pos, end: &Pos) -> Result<(), CmdError> {
    check_deletions(editor, begin.story, [(begin, end)])
}

pub fn check_deletions<'a>(editor: &mut Session, story: StoryRef, deletions: impl IntoIterator<Item = (&'a Pos, &'a Pos)>) -> Result<(), CmdError> {
    let mut restricted: Vec<_> = editor
        .doc
        .control_ranges(story)
        .into_iter()
        .enumerate()
        .filter(|(_, range)| !(range.control.lock.can_edit() && range.control.lock.can_delete()))
        .collect();
    if restricted.is_empty() {
        return Ok(());
    }

    // Ordered openings and prefix maxima avoid scanning unrelated controls for every
    // replacement. The encounter index preserves which lock takes precedence on overlaps.
    restricted.sort_unstable_by(|(_, lhs), (_, rhs)| lhs.start.cmp(&rhs.start));
    let mut latest_end = 0;
    let end_limits: Vec<_> = restricted
        .iter()
        .enumerate()
        .map(|(index, (_, range))| {
            if range.end > restricted[latest_end].1.end {
                latest_end = index;
            }
            latest_end
        })
        .collect();

    for (start, stop) in deletions {
        if start.story != story || stop.story != story {
            continue;
        }
        let (begin, end) = (boundary(start), boundary(stop));
        let right = restricted.partition_point(|(_, range)| boundary(&range.start) < end);
        let mut rejected = None::<(usize, &str)>;
        for index in (0..right).rev() {
            if boundary(&restricted[end_limits[index]].1.end) < begin {
                break;
            }
            let (order, range) = &restricted[index];
            if rejected.is_some_and(|(prior, _)| prior <= *order) {
                continue;
            }
            let whole = begin <= boundary(&range.start) && (&range.end.path, range.end.off.saturating_add(MARKER)) <= end;
            let lock = range.control.lock;
            if whole && !lock.can_delete() {
                rejected = Some((*order, CANT_DELETE));
            } else if !whole && !lock.can_edit() && edit_intersects(range, begin, end) {
                rejected = Some((*order, CANT_EDIT));
            }
        }
        if let Some((_, message)) = rejected {
            return Err(denied(editor, message));
        }
    }
    Ok(())
}

pub fn check_edit(editor: &mut Session, begin: &Pos, end: &Pos) -> Result<(), CmdError> {
    if begin.story == end.story
        && editor
            .doc
            .control_ranges(begin.story)
            .iter()
            .any(|range| !range.control.lock.can_edit() && edit_intersects(range, boundary(begin), boundary(end)))
    {
        return Err(denied(editor, CANT_EDIT));
    }
    Ok(())
}

pub fn restore_placeholder(editor: &mut Session) -> Result<(), CmdError> {
    let Some(range) = editor.doc.control_at(&editor.sel.drag.end) else { return Ok(()) };
    let text = range.control.placeholder_shown();
    if text.is_empty() || range.control.showing_placeholder || !range.is_empty() {
        return Ok(());
    }

    let start = range.content_start();
    let base = formatting::initial(&editor.doc, &range);
    let props = formatting::hint(&mut editor.doc, base);
    editor.doc.insert_text(&start, text, &props)?;
    if let Some(marker) = editor.doc.control_mut(&range.start) {
        marker.showing_placeholder = true;
    }
    editor.sel = Selection::caret(start);
    Ok(())
}
