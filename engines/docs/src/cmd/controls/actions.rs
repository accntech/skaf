use serde_json::{Value, json};
use skaf_docs_model::{
    Pos,
    control::{ContentControl, ControlKind, ControlLock, ControlRange, ListItem},
};

use super::{CANT_DELETE, CANT_EDIT, MARKER, calendar::Date, choices, denied, field, formatting, label, p, replace, selection::target, symbol};
use crate::{
    CmdError, CmdResult, Selection, Session,
    cmd::{pos_json, sel_result},
};

pub fn describe(editor: &Session, range: &ControlRange) -> Value {
    let control = &range.control;
    let mut result = json!({
        "type": control.kind.name(),
        "title": control.title,
        "tag": control.tag,
        "id": control.id,
        "lockDelete": !control.lock.can_delete(),
        "lockEdit": !control.lock.can_edit(),
        "temporary": control.temporary,
        "block": control.block,
        "showingPlaceholder": control.showing_placeholder,
        "placeholder": control.placeholder_shown(),
        "text": if control.showing_placeholder { String::new() } else { editor.doc.control_text(range) },
        "start": pos_json(&range.start),
        "end": pos_json(&range.end),
    });
    match &control.kind {
        ControlKind::Text { multi_line } => result["multiLine"] = json!(multi_line),
        ControlKind::CheckBox { checked, checked_char, unchecked_char, .. } => {
            result["checkedSymbol"] = json!(checked_char);
            result["uncheckedSymbol"] = json!(unchecked_char);
            result["checked"] = json!(checked);
        }
        ControlKind::ComboBox { items, last_value } | ControlKind::DropDown { items, last_value } => {
            result["items"] = items.iter().map(|item| json!({"display": item.display(), "value": item.value()})).collect();
            result["value"] = json!(last_value);
        }
        ControlKind::Date { full_date, format, .. } => {
            result["format"] = json!(format);
            result["date"] = json!(full_date.get(..10).unwrap_or_default());
        }
        _ => {}
    }
    result
}

pub(super) fn info(editor: &mut Session, request: &Value) -> CmdResult {
    let range = target(editor, request)?;
    Ok(describe(editor, &range))
}

fn edit_properties(source: &mut ContentControl, request: &Value) -> Option<String> {
    for (key, slot) in [("title", &mut source.title), ("tag", &mut source.tag)] {
        if let Some(next) = field(request, key) {
            *slot = next;
        }
    }
    source.temporary = p::bool(request, "temporary").unwrap_or(source.temporary);
    source.lock = ControlLock::from_flags(
        p::bool(request, "lockDelete").unwrap_or(!source.lock.can_delete()),
        p::bool(request, "lockEdit").unwrap_or(!source.lock.can_edit()),
    );

    let mut rendered = None;
    if let Some(placeholder) = label(request, "placeholder") {
        if source.showing_placeholder && placeholder != source.placeholder_shown() {
            rendered = Some(placeholder.clone());
        }
        source.placeholder_text = placeholder;
    }
    match &mut source.kind {
        ControlKind::Text { multi_line } => *multi_line = p::bool(request, "multiLine").unwrap_or(*multi_line),
        ControlKind::ComboBox { items, .. } | ControlKind::DropDown { items, .. } => {
            if let Some(choices) = choices(request) {
                *items = choices;
            }
        }
        ControlKind::Date { format, full_date, .. } => {
            if let Some(picture) = label(request, "format") {
                *format = picture;
                if !source.showing_placeholder {
                    rendered = Date::parse(full_date).map(|date| date.picture(format));
                }
            }
        }
        ControlKind::CheckBox { checked, checked_char, unchecked_char, .. } => {
            *checked_char = symbol(request, "checkedSymbol").unwrap_or(*checked_char);
            *unchecked_char = symbol(request, "uncheckedSymbol").unwrap_or(*unchecked_char);
            rendered = Some((if *checked { *checked_char } else { *unchecked_char }).to_string());
        }
        _ => {}
    }
    rendered
}

pub(super) fn properties(editor: &mut Session, request: &Value) -> CmdResult {
    let mut range = target(editor, request)?;
    let base = formatting::initial(&editor.doc, &range);
    if let Some(text) = edit_properties(&mut range.control, request) {
        let format = if range.control.showing_placeholder { formatting::hint(&mut editor.doc, base) } else { base };
        range.markers.end = replace(editor, &range, &text, &format)?;
    }
    let first = range.content_start();
    if let Some(marker) = editor.doc.control_mut(&range.start) {
        *marker = range.control;
    }
    if let Some(updated) = editor.doc.control_at(&first) { Ok(describe(editor, &updated)) } else { sel_result(editor) }
}

fn require_edit(editor: &mut Session, range: &ControlRange) -> Result<(), CmdError> {
    if range.control.lock.can_edit() { Ok(()) } else { Err(denied(editor, CANT_EDIT)) }
}

fn move_after_value(editor: &mut Session, mut end: Pos) {
    end.off += MARKER;
    editor.sel = Selection::caret(end);
}

pub(super) fn toggle(editor: &mut Session, request: &Value) -> CmdResult {
    let current = target(editor, request)?;
    let ControlKind::CheckBox { checked, .. } = current.control.kind else {
        return Err(CmdError::Disabled("Select a check box control.".into()));
    };
    require_edit(editor, &current)?;
    let input = p::bool(request, "value");
    if let Some(group) = current.control.radio_state() {
        if input == Some(false) {
            return Err(CmdError::Params("Change the group by selecting another radio choice.".into()));
        }
        let mut updates: Vec<_> = editor
            .doc
            .control_ranges(current.start.story)
            .into_iter()
            .filter(|candidate| {
                candidate.start != current.start
                    && matches!(candidate.control.kind, ControlKind::CheckBox { checked: true, .. })
                    && candidate.control.radio_state().is_some_and(|peer| peer.group == group.group)
            })
            .map(|range| (range, false))
            .collect();
        if !checked {
            updates.push((current, true));
        }
        updates.sort_unstable_by(|(left, _), (right, _)| right.start.cmp(&left.start));
        if updates.iter().any(|(range, _)| range.start.path != range.end.path)
            || updates.windows(2).any(|neighbors| neighbors[0].0.start < neighbors[1].0.end)
        {
            return Err(CmdError::Disabled("Place the radio choices within one paragraph without overlapping them.".into()));
        }
        for (range, _) in &updates {
            require_edit(editor, range)?;
        }
        for (range, value) in updates {
            write_checkbox(editor, &range, value)?;
        }
        return Ok(json!({"checked": true}));
    }

    let value = input.unwrap_or(!checked);
    write_checkbox(editor, &current, value)?;
    Ok(json!({"checked": value}))
}

fn write_checkbox(editor: &mut Session, range: &ControlRange, selected: bool) -> Result<(), CmdError> {
    let ControlKind::CheckBox { checked_char, checked_font, unchecked_char, unchecked_font, .. } = &range.control.kind else {
        return Err(CmdError::Disabled("Select a check box control.".into()));
    };
    let (mark, font) = if selected { (*checked_char, checked_font) } else { (*unchecked_char, unchecked_font) };
    let mut format = formatting::replacement(&editor.doc, range);
    if !font.is_empty() {
        format.font = Some(font.clone());
    }
    let mut utf8 = [0; 4];
    let new_end = replace(editor, range, mark.encode_utf8(&mut utf8), &format)?;
    let first = range.content_start();
    if range.start.path == range.end.path {
        for point in [&mut editor.sel.drag.start, &mut editor.sel.drag.end] {
            if point.story == first.story && point.path == first.path && point.off > first.off {
                point.off = new_end.off + point.off.saturating_sub(range.end.off);
            }
        }
    }
    if let Some(control) = editor.doc.control_mut(&range.start) {
        control.showing_placeholder = false;
        if let ControlKind::CheckBox { checked, .. } = &mut control.kind {
            *checked = selected;
        }
    }
    Ok(())
}

fn pick<'a>(items: &'a [ListItem], request: &Value) -> Result<&'a ListItem, CmdError> {
    let found = if let Some(index) = p::u64(request, "index") {
        usize::try_from(index).ok().and_then(|index| items.get(index))
    } else if let Some(value) = p::str(request, "value") {
        items.iter().find(|item| item.value() == value)
    } else if let Some(text) = p::str(request, "text") {
        items.iter().find(|item| item.display() == text)
    } else {
        return Err(CmdError::Params("Identify the entry by index, value or text.".into()));
    };
    found.ok_or_else(|| CmdError::Params("The requested entry was not found.".into()))
}

pub(super) fn choose(editor: &mut Session, request: &Value) -> CmdResult {
    let range = target(editor, request)?;
    let items = range.control.kind.items().ok_or_else(|| CmdError::Disabled("Select a combo box or a drop-down list.".into()))?;
    require_edit(editor, &range)?;
    let item = pick(items, request)?;
    let format = formatting::replacement(&editor.doc, &range);
    let end = replace(editor, &range, item.display(), &format)?;
    let value = item.value();
    if let Some(control) = editor.doc.control_mut(&range.start) {
        control.showing_placeholder = false;
        if let ControlKind::ComboBox { last_value, .. } | ControlKind::DropDown { last_value, .. } = &mut control.kind {
            last_value.clear();
            last_value.push_str(value);
        }
    }
    move_after_value(editor, end);
    Ok(json!({"display": item.display(), "value": value}))
}

pub(super) fn date(editor: &mut Session, request: &Value) -> CmdResult {
    let range = target(editor, request)?;
    let ControlKind::Date { format, .. } = &range.control.kind else {
        return Err(CmdError::Disabled("Select a date picker control.".into()));
    };
    require_edit(editor, &range)?;
    let picked = p::str(request, "date").and_then(Date::parse).ok_or_else(|| CmdError::Params("Give the date as YYYY-MM-DD.".into()))?;
    let display = picked.picture(format);
    let formatting = formatting::replacement(&editor.doc, &range);
    let end = replace(editor, &range, &display, &formatting)?;
    if let Some(control) = editor.doc.control_mut(&range.start) {
        control.showing_placeholder = false;
        if let ControlKind::Date { full_date, .. } = &mut control.kind {
            *full_date = picked.midnight();
        }
    }
    move_after_value(editor, end);
    Ok(json!({"date": picked.iso(), "text": display}))
}

pub(super) fn remove(editor: &mut Session, request: &Value) -> CmdResult {
    let range = target(editor, request)?;
    if !range.control.lock.can_delete() {
        return Err(denied(editor, CANT_DELETE));
    }
    let first = range.content_start();
    if range.control.showing_placeholder {
        editor.doc.delete_range(&first, &range.end)?;
    }
    let closing = editor.doc.control_at(&first).map_or(range.markers.end, |remaining| remaining.markers.end);
    editor.doc.para_mut(closing.story, &closing.path)?.delete(closing.off, closing.off + MARKER)?;
    editor.doc.para_mut(range.markers.start.story, &range.markers.start.path)?.delete(range.markers.start.off, range.markers.start.off + MARKER)?;
    editor.sel = Selection::caret(editor.doc.clamp(&range.markers.start));
    sel_result(editor)
}
