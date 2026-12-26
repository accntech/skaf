//! Content-control commands and the guarded editing operations shared by text commands.

mod actions;
mod calendar;
mod formatting;
mod insert;
mod permissions;
mod selection;

use serde_json::{Value, json};
use skaf_docs_model::{
    Pos,
    control::{ControlRange, ListItem, MAX_CONTROL_TEXT, MAX_LIST_ITEMS},
    para::OBJ,
    props::CharProps,
};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};
use insert::Preset;

pub use actions::describe;
pub use calendar::{days_from_civil, days_in_month, format_date_value, parse_date};
pub use permissions::{check_delete, check_deletions, check_edit, prepare_edit, refuses_paragraph, restore_placeholder};

const MARKER: usize = OBJ.len_utf8();
const MENU: &str = "Developer › Controls";
pub const PLACEHOLDER_STYLE: &str = "PlaceholderText";

// Form protection and the command registry share these insertion definitions.
const INSERT_COMMANDS: &[CommandSpec] = {
    const BASIC: &str = r#"Optionally give the control a display "title" and a "tag" for lookups."#;
    const CHOICES: &str = r#"Optional "items" accepts strings or objects with a "display" label and optional stored "value". Supply "title" and "tag" to identify the list."#;
    macro_rules! command {
        ($suffix:literal, $label:literal, $preset:ident, $params:expr) => {
            CommandSpec::new(concat!("developer.", $suffix), $label, MENU, |editor, input| insert::run(editor, input, Preset::$preset))
                .params($params)
        };
    }
    &[
        command!("richText", "Add formatted text field", Rich, BASIC),
        command!("plainText", "Add plain text field", Plain, BASIC),
        command!("picture", "Add image field", Picture, BASIC),
        command!("buildingBlock", "Add reusable content field", Gallery, BASIC),
        command!("checkBox", "Add checkbox", CheckBox, r#"{"title"?: string, "tag"?: string, "checked"?: bool, "checklist"?: bool}"#),
        command!("comboBox", "Add editable list", ComboBox, CHOICES),
        command!("dropDown", "Add list field", DropDown, CHOICES),
        command!(
            "datePicker",
            "Add date field",
            Date,
            r#"For a date control, optionally set "title", "tag", the ISO "date" (YYYY-MM-DD) and its display "format" (for example M/d/yyyy)."#
        ),
        command!("repeatingSection", "Add repeatable section", Repeating, BASIC),
    ]
};

pub(crate) fn insertion_ids() -> impl Iterator<Item = &'static str> + Clone {
    INSERT_COMMANDS.iter().map(|spec| spec.id)
}

pub fn specs() -> Vec<CommandSpec> {
    const TARGET: &str = r#"To target a particular field, give its "control" tag or title, or a document position in "at"."#;
    let mut commands = Vec::with_capacity(INSERT_COMMANDS.len() + 7);
    commands.extend(INSERT_COMMANDS.iter().cloned());

    commands.push(CommandSpec::new("developer.designMode", "Design form", MENU, design_mode).params(r#"{"value"?: bool}"#).pure());
    commands.push(CommandSpec::new("developer.properties", "Configure field", MENU, actions::properties).params(
        r#"Identify "control" by tag or title. Optional text settings include "title", "tag", "placeholder" and date "format" (M/d/yyyy). Set "lockDelete", "lockEdit", "temporary" or "multiLine" with booleans. Use single characters for "checkedSymbol" and "uncheckedSymbol". List "items" accept text or objects with "display" and "value"."#,
    ));
    commands.push(CommandSpec::new("developer.control", "Find the Selected Content Control", MENU, actions::info).params(TARGET).pure());
    commands.push(CommandSpec::new("developer.toggleCheckBox", "Toggle Check Box", MENU, actions::toggle).params(
        r#"Optionally identify the box by "control" (tag or title) or "at" (position). Supply "value" as true or false to set the state directly."#,
    ));
    commands.push(
        CommandSpec::new("developer.chooseItem", "Choose List Item", MENU, actions::choose)
            .params(r#"Find the list by "control" (tag or title) or "at" (position). Select by numeric "index", stored "value" or display "text"."#),
    );
    commands.push(
        CommandSpec::new("developer.setDate", "Set Date", MENU, actions::date)
            .params(r#"Set "date" in YYYY-MM-DD form. Optional "control" identifies the field by tag or title and "at" specifies a position."#),
    );
    commands.push(CommandSpec::new("developer.removeControl", "Remove Content Control", MENU, actions::remove).params(TARGET));
    commands
}

fn design_mode(editor: &mut Session, input: &Value) -> CmdResult {
    let current = &mut editor.view.design_mode;
    *current = p::bool(input, "value").unwrap_or(!*current);
    Ok(json!({"designMode": *current}))
}

const CANT_DELETE: &str = "This control is locked and can't be deleted.";
const CANT_EDIT: &str = "This control is locked and its contents can't be edited.";

fn denied(editor: &mut Session, message: &str) -> CmdError {
    editor.status.clear();
    editor.status.push_str(message);
    CmdError::Failed(message.to_owned())
}

fn valid_char(symbol: char) -> bool {
    symbol != OBJ && !symbol.is_control()
}

fn clean(input: &str) -> String {
    input.chars().filter(|&symbol| valid_char(symbol)).take(MAX_CONTROL_TEXT).collect()
}

fn field(data: &Value, name: &str) -> Option<String> {
    p::str(data, name).map(clean)
}

fn label(data: &Value, name: &str) -> Option<String> {
    field(data, name).filter(|label| !label.trim().is_empty())
}

fn symbol(data: &Value, name: &str) -> Option<char> {
    let mut characters = p::str(data, name)?.chars();
    let (first, second) = (characters.next()?, characters.next());
    (second.is_none() && valid_char(first)).then_some(first)
}

fn choices(data: &Value) -> Option<Vec<ListItem>> {
    let raw = data.get("items")?.as_array()?;
    Some(
        raw.iter()
            .take(MAX_LIST_ITEMS)
            .filter_map(|row| {
                let name = row.as_str().or_else(|| p::str(row, "display"))?;
                let display = clean(name);
                if display.is_empty() {
                    return None;
                }
                let value = field(row, "value").unwrap_or_else(|| display.clone());
                Some(ListItem::new(display, value))
            })
            .collect(),
    )
}

fn replace(editor: &mut Session, range: &ControlRange, text: &str, props: &CharProps) -> Result<Pos, CmdError> {
    let start = range.content_start();
    editor.doc.delete_range(&start, &range.end)?;
    Ok(editor.doc.insert_text(&start, text, props)?)
}

#[cfg(test)]
mod tests;
