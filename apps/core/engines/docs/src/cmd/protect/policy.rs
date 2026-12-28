use super::{COMMAND, Mode, enforced, regions};
use crate::{CmdError, Session, p};
use serde_json::Value;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Facts {
    NoException,
    EditableRegion,
    FillableForm,
}

impl Facts {
    pub(crate) fn of(editor: &Session) -> Self {
        match Mode::from_document(&editor.doc) {
            Some(Mode::ReadOnly | Mode::Comments) if regions::has_permission(editor) => Self::EditableRegion,
            Some(Mode::Forms) if editor.doc.fillable_controls() > 0 => Self::FillableForm,
            _ => Self::NoException,
        }
    }
}

#[derive(Clone, Copy)]
enum FormDesign {
    Insert,
    Remove,
    Properties,
}

impl FormDesign {
    const fn reason(self) -> &'static str {
        match self {
            Self::Insert => "To insert a content control, stop protection first.",
            Self::Remove => "To remove this control, stop protection first.",
            Self::Properties => "To change the control's properties, stop protection first.",
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Unrestricted,
    Identity,
    Settings(&'static str),
    InspectRemoval,
    Comment,
    Tracking,
    FormDesign(FormDesign),
    Content,
}

impl Action {
    fn classify(command: &str, params: &Value) -> Self {
        match command {
            COMMAND | "edit.undo" | "edit.redo" => Self::Unrestricted,
            "file.setAuthor" => Self::Identity,
            "file.properties" => Self::Settings("the document's properties"),
            "file.privacyOptions" => Self::Settings("the privacy options"),
            "file.inspect" if params.get("remove").and_then(Value::as_array).is_some_and(|items| !items.is_empty()) => Self::InspectRemoval,
            command if command.starts_with("file.") => Self::Unrestricted,
            "developer.removeControl" => Self::FormDesign(FormDesign::Remove),
            "developer.properties" => Self::FormDesign(FormDesign::Properties),
            command if crate::cmd::controls::insertion_ids().any(|id| id == command) => Self::FormDesign(FormDesign::Insert),
            "review.accept"
            | "review.reject"
            | "review.acceptAndNext"
            | "review.rejectAndNext"
            | "review.acceptAll"
            | "review.rejectAll"
            | "review.trackChanges" => Self::Tracking,
            command if command.starts_with("review.") && (command.contains("Comment") || command == "review.reply") => Self::Comment,
            _ => Self::Content,
        }
    }

    fn disabled(self, mode: Mode, facts: impl FnOnce() -> Facts) -> Option<&'static str> {
        if matches!(self, Self::Unrestricted) {
            return None;
        }
        match mode {
            Mode::ReadOnly => (!matches!(facts(), Facts::EditableRegion)).then_some("This protected document is read only."),
            Mode::Comments => (!matches!(self, Self::Comment) && !matches!(facts(), Facts::EditableRegion))
                .then_some("Protection limits changes in this document to comments."),
            Mode::Tracking if matches!(self, Self::Tracking) => Some("This document records edits as revisions."),
            Mode::Forms => match self {
                Self::FormDesign(edit) => Some(edit.reason()),
                _ => (!matches!(facts(), Facts::FillableForm)).then_some("This protected document is read only."),
            },
            _ => None,
        }
    }

    fn postcheck(self, mode: Option<Mode>) -> bool {
        match mode {
            Some(Mode::ReadOnly | Mode::Forms) => true,
            Some(Mode::Comments) => !matches!(self, Self::Comment),
            _ => false,
        }
    }
}

pub(crate) fn greyed_out(editor: &Session, command: &str, facts: impl FnOnce() -> Facts) -> Option<&'static str> {
    Action::classify(command, &Value::Null).disabled(Mode::from_document(&editor.doc)?, facts)
}

pub(crate) fn check_user_name(editor: &Session) -> Result<(), CmdError> {
    require_unprotected(editor, "To change the user name with file.setAuthor, stop protection first.")
}

pub(crate) fn check_version_restore(editor: &Session) -> Result<(), CmdError> {
    require_unprotected(editor, "To restore a version with file.versions, stop protection first.")
}

fn require_unprotected(editor: &Session, reason: &'static str) -> Result<(), CmdError> {
    if enforced(&editor.doc) { Err(CmdError::Disabled(reason.into())) } else { Ok(()) }
}

pub(crate) fn check_before(editor: &Session, command: &str, params: &Value) -> Result<bool, CmdError> {
    if !enforced(&editor.doc) {
        return Ok(false);
    }
    let action = Action::classify(command, params);
    match action {
        Action::Unrestricted => return Ok(false),
        Action::Identity => check_user_name(editor)?,
        Action::InspectRemoval => {
            return Err(CmdError::Disabled(format!("{command}: stop protection before removing content with the inspector")));
        }
        Action::Settings(subject) => return Err(CmdError::Disabled(format!("{command}: stop protection before changing {subject}"))),
        Action::FormDesign(FormDesign::Properties) if params.get("lockEdit").is_some() || params.get("lockDelete").is_some() => {
            return Err(CmdError::Disabled(format!("{command}: stop protection before changing a content control's locks")));
        }
        _ => {}
    }
    let mode = Mode::from_document(&editor.doc);
    if let Some(message) = mode.and_then(|mode| action.disabled(mode, || Facts::of(editor))) {
        return Err(CmdError::Disabled(format!("{command}: {message}")));
    }
    if editor.doc.settings.protect_formatting {
        style_only(editor, command, params)?;
    }
    Ok(action.postcheck(mode))
}

fn style_only(editor: &Session, command: &str, params: &Value) -> Result<(), CmdError> {
    match command {
        "para.sort" | "para.dialog" | "format.changeCase" | "format.state" | "format.fontDialog" => return Ok(()),
        "tools.attachTemplate" if p::bool(params, "update") != Some(true) => return Ok(()),
        _ => {}
    }
    let style = match command {
        "para.normal" => Some("Normal"),
        "para.heading1" => Some("Heading1"),
        "para.heading2" => Some("Heading2"),
        "para.heading3" => Some("Heading3"),
        "para.style" | "table.style" | "format.charStyle" => p::str(params, "style"),
        _ => None,
    };
    if let Some(name) = style {
        let is_locked =
            editor.doc.styles.styles.iter().filter(|style| style.locked).any(|style| name == style.id || name.eq_ignore_ascii_case(&style.name));
        if is_locked {
            return Err(CmdError::Disabled(format!("{command}: the style {name:?} is locked in this document")));
        }
        return Ok(());
    }
    let explicitly_blocked = match command.split_once('.') {
        Some(("table", edit)) => matches!(
            edit,
            "borderPainter"
                | "borders"
                | "shading"
                | "cellAlign"
                | "textDirection"
                | "cellMargins"
                | "rowHeight"
                | "properties"
                | "newStyle"
                | "deleteStyle"
                | "modifyStyle"
        ),
        Some(("tools", "attachTemplate" | "updateStyles") | ("layout", "fitOnePage") | ("edit", "pasteFormat") | ("styles", "copyFrom")) => true,
        _ => false,
    };
    let direct_group = ["format.", "para.", "styles.create", "styles.modify", "styles.update", "styles.delete"];
    if explicitly_blocked || direct_group.iter().any(|prefix| command.starts_with(prefix)) {
        return Err(CmdError::Disabled(format!("{command}: formatting is limited to the document's styles")));
    }
    Ok(())
}
