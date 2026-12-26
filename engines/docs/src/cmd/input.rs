//! Share character insertion across typing and paste without conflating their
//! paragraph-break, spacing, symbol-font or carried-format rules.
use super::{CmdError, Session, controls, new_revision, para, paste, text};
use skaf_docs_model::{CharProps, Paragraph, Pos, RevisionKind, StoryRef, props::NumRef};
use std::borrow::Cow;

#[derive(Default, Clone, Copy, Debug)]
pub(crate) enum InsertEffect {
    #[default]
    Unchanged,
    ControlUpdated,
    DocumentEdited,
}

impl InsertEffect {
    pub(crate) fn receipt(self) -> (bool, bool) {
        match self {
            Self::Unchanged => (false, false),
            Self::ControlUpdated => (false, true),
            Self::DocumentEdited => (true, true),
        }
    }
}

enum Source<'a> {
    Keyboard(Option<&'a str>),
    Clipboard { space: bool, revision: Option<u32> },
}

pub fn type_text(editor: &mut Session, input: &str) -> Result<(), CmdError> {
    type_text_with_lang(editor, input, None)
}

pub fn type_page_break(editor: &mut Session) -> Result<(), CmdError> {
    let (start, _) = editor.sel.ordered();
    let own_line = start.story == StoryRef::Body && start.path.depth() == 0 && !controls::refuses_paragraph(editor);
    let key = match (own_line, start.off) {
        (false, _) => "\x0c",
        (true, 0) => "\x0c\r",
        _ => "\r\x0c\r",
    };
    type_text(editor, key)
}

pub fn type_text_with_lang(editor: &mut Session, value: &str, locale: Option<&str>) -> Result<(), CmdError> {
    write(editor, value, Source::Keyboard(locale)).map(drop)
}

pub(crate) fn type_text_effect(editor: &mut Session, input: &str) -> Result<InsertEffect, CmdError> {
    write(editor, input, Source::Keyboard(None))
}
pub fn paste_text(editor: &mut Session, input: &str) -> Result<(), CmdError> {
    paste_text_in(editor, input, None)
}
pub(crate) fn paste_text_in(editor: &mut Session, input: &str, revision: Option<u32>) -> Result<(), CmdError> {
    write(editor, input, Source::Clipboard { space: false, revision }).map(drop)
}
pub(crate) fn paste_text_spaced(editor: &mut Session, input: &str) -> Result<(), CmdError> {
    write(editor, input, Source::Clipboard { space: true, revision: None }).map(drop)
}

fn payload(chunk: &str, space: bool) -> Cow<'_, str> {
    if !space && !chunk.as_bytes().contains(&11) {
        return Cow::Borrowed(chunk);
    }
    let mut text = String::with_capacity(chunk.len() + usize::from(space));
    if space {
        text.push(' ');
    }
    let mut lines = chunk.split('\x0b');
    text.push_str(lines.next().unwrap_or_default());
    for rest in lines {
        text.push('\n');
        text.push_str(rest);
    }
    Cow::Owned(text)
}

fn auto_direction(editor: &Session, point: &Pos) -> bool {
    let doc = &editor.doc;
    let Some(line) = doc.para_at(point) else { return false };
    if line.props.bidi.is_some() || doc.styles.default_para.bidi.is_some() || line.text.chars().any(char::is_alphabetic) {
        return false;
    }
    let style = line.props.style.as_deref().unwrap_or("Normal");
    doc.styles.chain(style).iter().all(|def| def.para.bidi.is_none())
}

fn write(editor: &mut Session, input: &str, source: Source<'_>) -> Result<InsertEffect, CmdError> {
    let typing = matches!(source, Source::Keyboard(_));
    if typing {
        editor.drop_stale_carried();
    } else {
        editor.forget_carried();
    }
    let mut face = editor.typing_props();
    if editor.sel.is_collapsed() {
        let point = editor.doc.past_field_ends(&editor.sel.drag.end);
        editor.sel = crate::Selection::caret(point);
    }
    let placeholder = controls::prepare_edit(editor)?;
    let changed_control = placeholder.is_some();
    if let Some(style) = placeholder {
        face = style;
    }
    let (pad, prior) = match source {
        Source::Keyboard(language) => {
            if let Some(tag) = language {
                face.lang = Some(tag.to_owned());
            }
            (false, None)
        }
        Source::Clipboard { space, revision } => {
            face = face.without_symbol();
            (space && paste::wants_space(editor, input.chars().next()), revision)
        }
    };
    let removed = text::delete_text_selection_effect(editor)?;
    face.del = None;
    face.fmt_change = None;
    face.ins = (editor.doc.settings.track_changes && !input.is_empty()).then(|| prior.unwrap_or_else(|| new_revision(editor, RevisionKind::Insert)));
    face.rtl = None;
    if !input.is_empty() && input.chars().all(skaf_docs_model::bidi::attaches_to_previous) {
        face.rtl = editor.caret_props().rtl;
    }
    let permit_split = !typing || !controls::refuses_paragraph(editor);
    let mut cursor = editor.sel.drag.end.clone();
    let mut content_changed = removed.changed();
    for (i, chunk) in input.split(['\u{2029}', '\r']).enumerate() {
        if i != 0 && permit_split {
            cursor = break_at(editor, &cursor, typing)?;
            content_changed = true;
        }
        let buffer = payload(chunk, i == 0 && pad);
        if buffer.is_empty() {
            continue;
        }
        let detect = auto_direction(editor, &cursor);
        cursor = editor.doc.insert_text(&cursor, &buffer, &face)?;
        if detect && editor.doc.para_at(&cursor).is_some_and(|line| skaf_docs_model::bidi::first_strong_is_rtl(&line.text)) {
            let line = editor.doc.para_mut(cursor.story, &cursor.path)?;
            line.props.bidi = Some(true);
            line.touch();
        }
        content_changed = true;
    }
    if let Some(point) = editor.pending_at.as_mut() {
        point.clone_from(&cursor);
    }
    editor.sel = crate::Selection::caret(cursor);
    editor.goal_x = None;
    Ok(match (content_changed, changed_control) {
        (true, _) => InsertEffect::DocumentEdited,
        (false, true) => InsertEffect::ControlUpdated,
        (false, false) => InsertEffect::Unchanged,
    })
}

pub fn leave_list(line: &mut Paragraph) {
    let style = &mut line.props;
    style.numbering = if style.style.as_deref() == Some("ListParagraph") {
        style.style = None;
        None
    } else {
        Some(NumRef::new(0, 0))
    };
    (style.indent_left, style.indent_first) = (None, None);
    (style.indent_first_chars, style.indent_left_chars) = (None, None);
    line.touch();
}

pub fn split_para(editor: &mut Session, point: &Pos) -> Result<Pos, CmdError> {
    break_at(editor, point, true)
}

fn break_at(editor: &mut Session, point: &Pos, typing: bool) -> Result<Pos, CmdError> {
    let doc = &mut editor.doc;
    let Some(line) = doc.para_at(point) else {
        return Err(CmdError::Failed("Move the caret into a paragraph.".into()));
    };
    if typing
        && line.is_empty()
        && let Some(list) = line.props.numbering.or_else(|| doc.styles.resolve_para(&line.props).numbering).filter(|n| n.num() != 0)
    {
        let current = doc.para_mut(point.story, &point.path)?;
        match list.level().checked_sub(1) {
            None => leave_list(current),
            Some(level) => {
                current.props.numbering = Some(NumRef::new(list.num(), level));
                para::drop_direct_indents(&mut current.props);
                current.touch();
            }
        }
        return Ok(point.clone());
    }
    let carried = (line.mark.ins, line.mark.del);
    let next_style = line
        .props
        .style
        .as_ref()
        .filter(|_| point.off >= line.len())
        .and_then(|id| doc.styles.get(id)?.next.as_ref().filter(|next| *next != id).cloned());
    let after = doc.split_paragraph(point)?;
    if let Some(style) = next_style {
        let new = doc.para_mut(after.story, &after.path)?;
        new.props.style = Some(style);
        new.props.numbering = None;
        new.mark = CharProps::default();
    }
    if doc.settings.track_changes {
        let revision = new_revision(editor, RevisionKind::Insert);
        let old = &mut editor.doc.para_mut(point.story, &point.path)?.mark;
        old.ins = Some(revision);
        old.del = None;
        let new = &mut editor.doc.para_mut(after.story, &after.path)?.mark;
        (new.ins, new.del) = carried;
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_chunks_borrow_unless_they_need_a_transformation() {
        assert!(matches!(payload("aé😊", false), Cow::Borrowed(_)));
        for (before, after) in [("", " "), ("\x0b", " \n"), ("a\x0bb\x0b", " a\nb\n")] {
            assert_eq!(payload(before, true), after);
        }
    }
}
