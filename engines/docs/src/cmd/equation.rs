//! Equation objects, cursor handling and the public editing commands.

mod cursor;
mod formats;
mod input;
mod storage;

use serde::Deserialize;
use serde_json::{Value, json};
use skaf_docs_model::{
    InlineObject,
    math::{Arg, Math, parse_linear, to_linear},
    math_edit::{self as me, MathPos, TypeStyle},
};

use super::{delete_selection, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, MathEdit, Selection, Session, p};
use storage::{Effect, at, locate, nearby, require, root_end, validate_depth};

fn needs_editor(editor: &Session) -> Option<&'static str> {
    editor.math.is_none().then_some("not editing an equation")
}

fn needs_equation(editor: &Session) -> Option<&'static str> {
    (editor.math.is_none() && nearby(editor).is_none()).then_some("Move the caret into an equation.")
}

pub fn specs() -> Vec<CommandSpec> {
    const EDIT: &str = "Equation";
    const STRUCTURE: &str = "Equation › Structures";
    const FORMAT: &str = "Equation › Conversions";
    let command = |id, label, menu, action| CommandSpec::new(id, label, menu, action);
    let props = |id, label, action| command(id, label, EDIT, action).when(needs_equation);
    let cursor = |id, label, action| command(id, label, EDIT, action).when(needs_editor);
    [
        command("insert.equation", "Add equation", "Insert › Symbols", insert).key("Alt+=").params(
            r#"{"linear"?: string, "latex"?: string, "builtin"?: "pythagoras|area|quadratic|binomial|expansion|euler|derivative|taylor|gaussian|fourier|trig1|trig2|normal|bayes", "display"?: bool, "edit"?: bool (enabled by default)}"#,
        ),
        props("equation.edit", "Edit Equation", begin).pure().params(r#"To enter at a particular "pos", give its "path" as a list of [node, child] pairs and "off" as a numeric offset."#),
        cursor("equation.exit", "Leave Equation", cursor::leave).pure().params(r#"{"before"?: bool}"#),
        cursor("equation.type", "Type in Equation", input::text).params(r#"{"text": string}"#),
        command("equation.insertStructure", "Insert Structure", STRUCTURE, input::structure).params(r#"{"id"?: string (browse choices with equation.gallery), "linear"?: string, "latex"?: string}"#),
        command("equation.insertSymbol", "Insert Symbol", "Equation › Symbols", input::symbol).params(r#"{"char": string}"#),
        cursor("equation.move", "Move in Equation", cursor::move_caret).pure().params(r#"Set "dir" to left, right, up or down for movement, home or end for a boundary, or next or prev to move between slots."#),
        cursor("equation.backspace", "Delete Back in Equation", cursor::backspace),
        cursor("equation.delete", "Delete in Equation", cursor::delete),
        cursor("equation.deleteSurrounding", "Delete Adjacent Equation Content", cursor::delete_surrounding).params(r#"Specify the deletion counts on each side of the equation caret with "before" and "after"."#),
        cursor("equation.enter", "Enter in Equation", input::enter),
        command("equation.convert", "Convert math format", FORMAT, formats::convert).params(r#"Choose professional or linear for "to". Set "all" to true to convert every equation."#),
        command("equation.inputFormat", "Input Format", FORMAT, formats::input_format).pure().params(r#"Choose unicode or latex for the equation input "format"."#),
        command("equation.normalText", "Use regular text in math", "Equation › Tools", formats::normal_text).pure().params(r#"{"value"?: bool}"#),
        props("equation.display", "Change to Display", formats::display).params(r#"{"value"?: bool}"#),
        props("equation.justify", "Align equation", formats::justify).params(r#"Set the equation alignment "jc" to left, center, centerGroup or right."#),
        props("equation.number", "Equation Number", formats::number).params(r#"{"value"?: bool}"#),
        props("equation.set", "Set Equation", formats::replace).params(r#"Optionally provide equation source as a "linear" string or a "latex" string."#),
        props("equation.get", "Equation Info", formats::get).pure(),
        command("equation.gallery", "Equation Gallery", STRUCTURE, formats::gallery).pure(),
        cursor("equation.structureActions", "Structure Actions", formats::actions).pure(),
        cursor("equation.structure", "Change Structure", formats::change_structure).params(r#"{"action": string (list operations with equation.structureActions), "level"?: n}"#),
    ].into()
}

fn session_id() -> Result<u64, CmdError> {
    crate::next_math_session().ok_or_else(|| CmdError::Failed("Begin editing an equation first.".into()))
}

fn insert(editor: &mut Session, input: &Value) -> CmdResult {
    let nodes = match formats::requested_nodes(input) {
        Some(nodes) => nodes,
        None if p::str(input, "id").is_some() || p::str(input, "builtin").is_some() => {
            return Err(CmdError::Params("No equation matches that identifier.".into()));
        }
        None if editor.sel.is_collapsed() => Vec::new(),
        None => parse_linear(editor.selected_text().trim()),
    };
    insert_formula(editor, nodes, p::bool(input, "edit").unwrap_or(true), p::bool(input, "display"))
}

fn insert_formula(editor: &mut Session, nodes: Arg, interactive: bool, display: Option<bool>) -> CmdResult {
    let session = interactive.then(session_id).transpose()?;
    editor.math = None;
    let format = editor.typing_props();
    let origin = delete_selection(editor)?;
    validate_depth(&[], &nodes, &origin)?;
    let display = display.unwrap_or_else(|| editor.doc.para_at(&origin).is_none_or(|paragraph| paragraph.text.trim().is_empty()));
    let position = session.map(|_| me::next_placeholder(&nodes, &MathPos::default(), false).unwrap_or_else(|| root_end(&nodes)));
    let equation = InlineObject::Equation { linear: to_linear(&nodes), display, math: Math { nodes, ..Math::default() } };
    let end = editor.doc.insert_object(&origin, equation, &format)?;
    if let Some((session, pos)) = session.zip(position) {
        editor.sel = Selection::caret(origin.clone());
        editor.math = Some(MathEdit { at: origin, pos, session, bold: None });
    } else {
        editor.sel = Selection::caret(end);
    }
    Effect::CONTENT.record(editor, false);
    result(editor)
}

fn begin(editor: &mut Session, input: &Value) -> CmdResult {
    let requested = input.get("pos").and_then(|position| MathPos::deserialize(position).ok());
    edit_at(editor, requested)
}

pub(super) fn edit_at(editor: &mut Session, request: Option<MathPos>) -> CmdResult {
    let at = locate(editor)?;
    let source = require(editor, &at)?;
    let nodes = source.nodes();
    let pos = me::clamp(&nodes, &request.unwrap_or_else(|| root_end(&nodes)));
    let session = session_id()?;
    editor.sel = Selection::caret(at.clone());
    editor.math = Some(MathEdit { at, pos, session, bold: None });
    result(editor)
}

fn active(editor: &Session) -> Result<MathEdit, CmdError> {
    editor.math.clone().ok_or_else(|| CmdError::Disabled("Open an equation for editing.".into()))
}

fn change_position(editor: &mut Session, next: MathPos) {
    if let Some(active) = &mut editor.math {
        active.pos = next;
    }
}

fn result(editor: &Session) -> CmdResult {
    let Some(active) = &editor.math else { return sel_result(editor) };
    let (linear, display) = at(editor, &active.at).map_or(("", false), |value| (value.linear, value.display));
    Ok(json!({"editing": true, "linear": linear, "display": display, "pos": active.pos}))
}

pub fn at_caret(editor: &Session) -> Option<(bool, &str)> {
    let value = at(editor, &nearby(editor)?)?;
    Some((value.display, value.linear))
}

pub(super) fn bold_at_caret(editor: &mut Session, input: &Value) -> CmdResult {
    let state = active(editor)?;
    let on = p::bool(input, "value").unwrap_or_else(|| !bold_shown(editor, &state));
    if let Some(active) = &mut editor.math {
        active.bold = Some(on);
    }
    result(editor)
}

pub(crate) fn bold_shown(editor: &Session, editing: &MathEdit) -> bool {
    let Some(formula) = at(editor, &editing.at) else { return editing.bold.unwrap_or(false) };
    me::typing_bold(&formula.nodes(), &editing.pos, TypeStyle::new(editor.math_normal_text, editing.bold))
}

pub(super) fn bold_selected_equations(editor: &mut Session, on: bool) -> Result<(), CmdError> {
    let (first, last) = editor.sel.ordered();
    if first != last {
        for at in storage::positions(editor, first.story, Some(&first), Some(&last)) {
            let (_, update) = storage::plan(require(editor, &at)?, &at, true, |math, _| {
                me::set_bold_all(&mut math.nodes, on);
                Ok(())
            })?;
            update.commit(editor, &at)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
