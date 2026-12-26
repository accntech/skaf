use serde_json::Value;
use skaf_docs_model::{
    InlineObject, Pos,
    control::{ContentControl, ControlKind},
    props::{CharProps, NumRef},
    section::NumFormat,
};

use super::{CANT_EDIT, MARKER, calendar::Date, choices, denied, field, formatting, label, p, selection::allocate_id};
use crate::{
    CmdError, CmdResult, Selection, Session,
    cmd::{delete_selection, sel_result},
};

#[derive(Clone, Copy)]
pub(super) enum Preset {
    Rich,
    Plain,
    Picture,
    Gallery,
    CheckBox,
    ComboBox,
    DropDown,
    Date,
    Repeating,
}

impl Preset {
    fn build(self, data: &Value) -> ContentControl {
        let kind = match self {
            Self::Rich => ControlKind::RichText,
            Self::Plain => ControlKind::Text { multi_line: false },
            Self::Picture => ControlKind::Picture,
            Self::Gallery => ControlKind::Gallery { list: true, gallery: "Quick Parts".into(), category: "General".into(), unique: false },
            Self::CheckBox => {
                let mut check = ControlKind::check_box();
                if let ControlKind::CheckBox { checked, .. } = &mut check {
                    *checked = p::bool(data, "checked").unwrap_or_default();
                }
                check
            }
            Self::ComboBox | Self::DropDown => {
                let items = choices(data).unwrap_or_default();
                let last_value = String::new();
                match self {
                    Self::DropDown => ControlKind::DropDown { items, last_value },
                    _ => ControlKind::ComboBox { items, last_value },
                }
            }
            Self::Date => ControlKind::Date {
                full_date: String::new(),
                format: label(data, "format").unwrap_or_else(|| "M/d/yyyy".to_owned()),
                lid: "en-US".into(),
                calendar: "gregorian".into(),
                store_as: "dateTime".into(),
            },
            Self::Repeating => ControlKind::RepeatingSection { title: String::new(), no_insert_delete: false },
        };
        let mut control = ContentControl::new(kind);
        control.title = field(data, "title").unwrap_or_default();
        control.tag = field(data, "tag").unwrap_or_default();
        control
    }
}

fn start_marker(control: ContentControl) -> InlineObject {
    InlineObject::ControlStart { control: Box::new(control) }
}

pub(super) fn run(editor: &mut Session, data: &Value, preset: Preset) -> CmdResult {
    let (begin, finish) = editor.sel.ordered();
    let Some(para) = editor.doc.para_at(&begin) else { return Err(missing_paragraph()) };
    if begin.story != finish.story || editor.doc.para_at(&finish).is_none() {
        return Err(missing_paragraph());
    }

    let one = begin.path == finish.path;
    let complete = one && begin.off == 0 && !para.is_empty() && finish.off == para.len();
    let use_block = matches!(preset, Preset::Repeating | Preset::Gallery) || (matches!(preset, Preset::Rich) && (!one || complete));
    let checklist = matches!(preset, Preset::CheckBox) && p::bool(data, "checklist") == Some(true);
    let mut control = preset.build(data);
    let needs_pair = matches!(preset, Preset::Repeating);
    control.id = Some(allocate_id(&editor.doc, if needs_pair { 2 } else { 1 }));

    if checklist {
        return place_checklist(editor, &begin, &finish, control);
    }
    if editor.doc.control_at(&begin).is_some_and(|range| !range.control.lock.can_edit()) {
        return Err(denied(editor, CANT_EDIT));
    }
    if use_block {
        let start = place_block(editor, &begin, &finish, control, needs_pair)?;
        editor.sel = Selection::caret(start);
        editor.goal_x = None;
        return sel_result(editor);
    }
    let wraps = one && begin != finish && matches!(preset, Preset::Rich | Preset::Plain | Preset::Picture);
    let format = formatting::real_text(&editor.doc, para.props_of_char(begin.off));
    if wraps {
        editor.doc.insert_object(&finish, InlineObject::ControlEnd, &format)?;
        let inner = editor.doc.insert_object(&begin, start_marker(control), &format)?;
        editor.sel = Selection::new(inner, Pos { off: finish.off + MARKER, ..finish });
        return sel_result(editor);
    }

    let installed_date = match (&mut control.kind, p::str(data, "date")) {
        (ControlKind::Date { full_date, format, .. }, Some(date)) => {
            let date = Date::parse(date).ok_or_else(|| CmdError::Params("Give the date as YYYY-MM-DD.".into()))?;
            *full_date = date.midnight();
            Some(date.picture(format))
        }
        _ => None,
    };
    let point = delete_selection(editor)?;
    let point = editor.doc.typing_pos(&point);
    let existing_value = installed_date.or_else(|| checkbox_mark(&control.kind).map(|mark| mark.to_string()));
    let inner_props = if existing_value.is_none() {
        control.showing_placeholder = true;
        formatting::hint(&mut editor.doc, format.clone())
    } else {
        format.clone()
    };
    let initial = existing_value.unwrap_or_else(|| control.placeholder_shown().to_owned());
    let inside = editor.doc.insert_object(&point, start_marker(control), &format)?;
    let end = editor.doc.insert_text(&inside, &initial, &inner_props)?;
    editor.doc.insert_object(&end, InlineObject::ControlEnd, &format)?;
    editor.sel = Selection::caret(inside);
    editor.goal_x = None;
    sel_result(editor)
}

fn missing_paragraph() -> CmdError {
    CmdError::Failed("Make the selection inside a paragraph.".into())
}

fn checkbox_mark(kind: &ControlKind) -> Option<char> {
    match kind {
        ControlKind::CheckBox { checked, checked_char, unchecked_char, .. } => Some(if *checked { *checked_char } else { *unchecked_char }),
        _ => None,
    }
}

fn is_ordinary_bullet(editor: &Session, numbering: NumRef) -> bool {
    if numbering.num() == 0 || editor.doc.settings.protect_formatting {
        return false;
    }
    let defs = &editor.doc.numbering;
    defs.level(numbering.num(), numbering.level()).is_some_and(|level| level.format == NumFormat::Bullet)
        && (0..9).all(|index| defs.level(numbering.num(), index).is_none_or(|level| level.format == NumFormat::Bullet))
}

fn place_checklist(editor: &mut Session, begin: &Pos, end: &Pos, control: ContentControl) -> CmdResult {
    let para = editor.doc.para_at(begin).ok_or_else(missing_paragraph)?;
    let bullet = begin.path == end.path
        && editor.doc.styles.resolve_para(&para.props).numbering.is_some_and(|numbering| is_ordinary_bullet(editor, numbering));
    let origin = Pos { off: if bullet { 0 } else { begin.off }, ..begin.clone() };
    let origin = editor.doc.typing_pos(&origin);
    if editor.doc.control_at(&origin).is_some_and(|range| !range.control.lock.can_edit() || checkbox_mark(&range.control.kind).is_some()) {
        return Err(denied(editor, CANT_EDIT));
    }

    let para = editor.doc.para_at(&origin).ok_or_else(missing_paragraph)?;
    let format = formatting::real_text(&editor.doc, para.props_of_char(origin.off));
    let spacing = (bullet || begin != end) && origin.off < para.len();
    let mut buffer = [0u8; 4];
    let text = checkbox_mark(&control.kind).unwrap_or_default().encode_utf8(&mut buffer);
    let point = editor.doc.insert_object(&origin, start_marker(control), &format)?;
    let mark_end = editor.doc.insert_text(&point, text, &format)?;
    let mut next = editor.doc.insert_object(&mark_end, InlineObject::ControlEnd, &format)?;
    if spacing {
        next = editor.doc.insert_text(&next, " ", &format)?;
    }
    if bullet {
        editor.doc.para_mut(origin.story, &origin.path)?.props.numbering = Some(NumRef::new(0, 0));
    }

    if begin == end && !bullet {
        editor.sel = Selection::caret(next);
    } else {
        let added = next.off - origin.off;
        for pos in [&mut editor.sel.drag.start, &mut editor.sel.drag.end] {
            if pos.story == origin.story && pos.path == origin.path && pos.off >= origin.off {
                pos.off = pos.off.saturating_add(added);
            }
        }
    }
    editor.goal_x = None;
    sel_result(editor)
}

fn place_block(editor: &mut Session, begin: &Pos, end: &Pos, mut control: ContentControl, repeating: bool) -> Result<Pos, CmdError> {
    let end = if begin.path.parent() == end.path.parent() { end } else { begin };
    let start = Pos { off: 0, ..begin.clone() };
    let mut last = Pos { off: 0, ..end.clone() };
    let head = editor.doc.para_at(&start).ok_or_else(missing_paragraph)?;
    let format = formatting::real_text(&editor.doc, head.props_of_char(0));
    control.block = true;
    let text = control.placeholder_shown();
    if begin.path == end.path && head.is_empty() && !text.is_empty() {
        let hints = formatting::hint(&mut editor.doc, format.clone());
        editor.doc.insert_text(&start, text, &hints)?;
        control.showing_placeholder = true;
    }

    let tail = editor.doc.para_at(&last).ok_or_else(missing_paragraph)?;
    last.off = tail.len();
    let close_props: CharProps = tail.props_at(last.off).clone();
    if repeating {
        last = editor.doc.insert_object(&last, InlineObject::ControlEnd, &close_props)?;
    }
    editor.doc.insert_object(&last, InlineObject::ControlEnd, &close_props)?;
    let item =
        repeating.then(|| ContentControl { block: true, id: control.id.map(|id| id + 1), ..ContentControl::new(ControlKind::RepeatingSectionItem) });
    let at = editor.doc.insert_object(&start, start_marker(control), &format)?;
    match item {
        Some(item) => Ok(editor.doc.insert_object(&at, start_marker(item), &format)?),
        None => Ok(at),
    }
}
