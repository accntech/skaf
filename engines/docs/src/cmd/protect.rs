//! Editing protection combines a command policy with a transaction check of
//! content access. Password handling belongs to the DOCX codec.
mod policy;
mod regions;
mod snapshot;

use crate::{CmdError, CmdResult, CommandSpec, Session, p};
use serde_json::{Value, json};
use skaf_docs_docx::PasswordCheck;
use skaf_docs_model::Document;
use std::{collections::HashSet, sync::Arc};

pub(crate) use policy::{Facts, check_before, check_user_name, check_version_restore, greyed_out};
pub use regions::next_region;
pub(crate) use regions::{editable_ranges, typing_pos};
pub(crate) use snapshot::outside_unchanged;

const COMMAND: &str = "review.restrict";
pub const UNSUPPORTED_PASSWORD: &str = "The password format is unsupported.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Formatting,
    ReadOnly,
    Comments,
    Tracking,
    Forms,
}

impl Mode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::Formatting),
            "readOnly" => Some(Self::ReadOnly),
            "comments" => Some(Self::Comments),
            "trackedChanges" => Some(Self::Tracking),
            "forms" => Some(Self::Forms),
            _ => None,
        }
    }

    fn from_document(doc: &Document) -> Option<Self> {
        doc.settings.protection.as_deref().and_then(Self::parse)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Formatting => "none",
            Self::ReadOnly => "readOnly",
            Self::Comments => "comments",
            Self::Tracking => "trackedChanges",
            Self::Forms => "forms",
        }
    }
}

pub fn specs() -> Vec<CommandSpec> {
    let params = r#"{"mode"?: "none|readOnly|comments|trackedChanges|forms" (for a formatting restriction alone, set mode to none and formatting to true), "formatting"?: bool (allow only styles marked as unlocked), "lockedStyles"?: [style id or name] (lock the listed styles and make all others available), "password"?: string (set a password when enabling protection. Supply it again to remove password protection), "stop"?: bool (disable protection when true), "exception"?: "add" (allow anyone to edit the current selection) | "remove" (remove exceptions that intersect the selection) | "removeAll"} → state"#;
    Vec::from([CommandSpec::new(COMMAND, "Set editing limits", "Review › Protect", restrict).params(params)])
}

pub fn enforced(doc: &Document) -> bool {
    doc.settings.protection.is_some()
}

pub fn editing_restricted(doc: &Document) -> bool {
    enforced(doc) && Mode::from_document(doc) != Some(Mode::Formatting)
}

pub fn state(editor: &Session) -> Value {
    let doc = &editor.doc;
    let allowed: Vec<_> = regions::permitted(editor).map(|range| json!({ "start": range.start, "end": range.end })).collect();
    let locked: Vec<_> = doc.styles.styles.iter().filter(|style| style.locked).map(|style| style.id.as_str()).collect();
    json!({
        "exceptions": allowed.len(),
        "regions": allowed,
        "formFields": doc.fillable_controls(),
        "lockedStyles": locked,
        "protection": doc.settings.protection,
        "formatting": doc.settings.protect_formatting,
        "password": !doc.settings.protect_hash.is_empty()
    })
}

enum Request<'a> {
    Status,
    Stop(&'a str),
    Set { mode: Mode, formatting: bool, password: &'a str },
}

fn request<'a>(editor: &Session, args: &'a Value) -> Result<Request<'a>, CmdError> {
    let mode = p::str(args, "mode")
        .map(|value| {
            Mode::parse(value).ok_or_else(|| CmdError::Params(format!("unknown `mode` {value:?}: none, readOnly, comments, trackedChanges or forms")))
        })
        .transpose()?;
    let formatting = p::bool(args, "formatting");
    let password = p::str(args, "password").unwrap_or_default();
    if p::bool(args, "stop") == Some(true) {
        return Ok(Request::Stop(password));
    }
    let protected = enforced(&editor.doc);
    if mode == Some(Mode::Formatting) && formatting != Some(true) {
        return if protected {
            Err(CmdError::Disabled("First stop protection by setting `stop` to true.".into()))
        } else {
            Ok(Request::Stop(password))
        };
    }
    if mode.is_none() && formatting.is_none() {
        return Ok(Request::Status);
    }
    let has_password = !editor.doc.settings.protect_hash.is_empty();
    if editing_restricted(&editor.doc) || has_password {
        let message = if has_password {
            "Enter the password and stop protection before continuing."
        } else {
            "The document is protected. Stop protection first."
        };
        return Err(CmdError::Disabled(message.into()));
    }
    let chosen = mode.unwrap_or(Mode::Formatting);
    let lock_styles = formatting.unwrap_or_default();
    if chosen == Mode::Formatting && !lock_styles {
        Ok(Request::Stop(""))
    } else {
        Ok(Request::Set { mode: chosen, formatting: lock_styles, password })
    }
}

fn restrict(editor: &mut Session, args: &Value) -> CmdResult {
    if let Some(exception) = p::str(args, "exception") {
        regions::update(editor, exception)?;
        return Ok(state(editor));
    }
    let style_names = locked_styles(args, &editor.doc)?;
    match request(editor, args)? {
        Request::Status => {}
        Request::Stop(password) => remove_password(editor, password)?,
        Request::Set { mode, formatting, password } => {
            let hash = if password.is_empty() {
                Vec::new()
            } else {
                skaf_docs_docx::protection_hash(password, skaf_docs_docx::DEFAULT_SPIN_COUNT).map_err(|error| CmdError::Params(error.to_string()))?
            };
            let settings = &mut editor.doc.settings;
            settings.protect_hash = hash;
            settings.protection = Some(mode.name().into());
            settings.protect_formatting = formatting;
            settings.track_changes |= mode == Mode::Tracking;
        }
    }
    if let Some(names) = style_names {
        let exact: HashSet<_> = names.iter().copied().collect();
        let insensitive: HashSet<_> = names.into_iter().map(str::to_ascii_lowercase).collect();
        for style in &mut Arc::make_mut(&mut editor.doc.styles).styles {
            style.locked = exact.contains(style.id.as_str()) || insensitive.contains(&style.name.to_ascii_lowercase());
        }
    }
    Ok(state(editor))
}

fn locked_styles<'a>(args: &'a Value, doc: &Document) -> Result<Option<Vec<&'a str>>, CmdError> {
    let Some(list) = args.get("lockedStyles") else {
        return Ok(None);
    };
    let names = list.as_array().ok_or_else(|| CmdError::Params("Supply style names or identifiers in `lockedStyles`.".into()))?;
    if enforced(doc) {
        return Err(CmdError::Disabled("To change formatting restrictions, first stop protection.".into()));
    }
    Ok(Some(names.iter().filter_map(Value::as_str).take(10_000).collect()))
}

fn remove_password(editor: &mut Session, password: &str) -> Result<(), CmdError> {
    let settings = &mut editor.doc.settings;
    if settings.protection.is_some() {
        let outcome = skaf_docs_docx::check_protection_password(&settings.protect_hash, password);
        let refusal = match outcome {
            PasswordCheck::NoPassword | PasswordCheck::Correct => None,
            PasswordCheck::Incorrect if password.is_empty() => {
                Some(CmdError::Params("Enter the password to stop protection for this document.".into()))
            }
            PasswordCheck::Incorrect => Some(CmdError::Params("The password did not match.".into())),
            PasswordCheck::Unsupported => Some(CmdError::Disabled(UNSUPPORTED_PASSWORD.into())),
        };
        if let Some(error) = refusal {
            return Err(error);
        }
    }
    settings.protection = None;
    settings.protect_formatting = false;
    settings.protect_hash.clear();
    Ok(())
}

pub(crate) fn protection_lifted(before: &Document, after: &Document) -> bool {
    let original = &before.settings;
    let current = &after.settings;
    enforced(before)
        && (&original.protection, original.protect_formatting, &original.protect_hash)
            != (&current.protection, current.protect_formatting, &current.protect_hash)
}

#[cfg(test)]
mod tests;
