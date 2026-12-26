use serde_json::Value;
use skaf_docs_model::{
    Pos,
    math::{Arg, MClass, math_class, parse_linear},
    math_edit::{self as me, MathPos, TypeStyle},
};

use super::{
    active, change_position,
    formats::requested_nodes,
    insert_formula, result, sel_result,
    storage::{self, Effect, MARKER, literal, root_end},
};
use crate::{CmdError, CmdResult, Selection, Session, p};

pub(super) fn finish(nodes: &mut Arg, position: &mut MathPos, latex: bool) -> (bool, bool) {
    let corrected = me::autocorrect(nodes, position);
    let fixed = corrected.is_some();
    if let Some(next) = corrected {
        *position = next;
    }
    let built = me::build_up(nodes, position, latex);
    let changed = built.is_some();
    if let Some(next) = built {
        *position = next;
    }
    (fixed, changed)
}

pub(super) fn text(editor: &mut Session, request: &Value) -> CmdResult {
    let input = p::req_str(request, "text")?;
    let editing = active(editor)?;
    if input.is_empty() {
        Effect::default().record(editor, false);
        return result(editor);
    }
    let input = input.char_indices().nth(crate::MAX_EQUATION_TYPE_CHARS).map_or(input, |(at, _)| &input[..at]);
    let style = TypeStyle::new(editor.math_normal_text, editing.bold);
    let latex = editor.math_latex;
    let ((next, converted), effect) = storage::edit(editor, &editing.at, |math, _| {
        let mut at = editing.pos;
        if math.linear {
            let style = style.linear_input();
            at = me::insert_text(&mut math.nodes, &at, input, style);
            literal(&mut math.nodes);
            return Ok((at, false));
        }
        if style.normal_text() || input.chars().all(char::is_alphanumeric) {
            return Ok((me::insert_text(&mut math.nodes, &at, input, style), false));
        }

        let mut transformed = false;
        for ch in input.chars() {
            let boundary = matches!(ch, ' ' | '\t') || math_class(ch) == MClass::Rel;
            if boundary || (!latex && !ch.is_alphanumeric()) {
                let correction = me::autocorrect(&mut math.nodes, &at);
                let mut changed = correction.is_some();
                if let Some(next) = correction {
                    at = next;
                }
                if boundary && !(changed && ch == ' ') {
                    let standalone = me::nary_node_before(&math.nodes, &at);
                    if let Some(next) = me::build_up(&mut math.nodes, &at, latex) {
                        at = if standalone { next } else { me::into_empty_operand(&math.nodes, &next) };
                        changed = true;
                    }
                }
                transformed |= changed;
                if ch == ' ' && changed {
                    continue;
                }
            }
            let mut bytes = [0; 4];
            at = me::insert_text(&mut math.nodes, &at, ch.encode_utf8(&mut bytes), style);
        }
        Ok((at, transformed))
    })?;
    change_position(editor, next);
    effect.record(editor, converted);
    result(editor)
}

pub(super) fn structure(editor: &mut Session, request: &Value) -> CmdResult {
    let nodes = requested_nodes(request).ok_or_else(|| CmdError::Params("Supply the equation using id, linear or latex.".into()))?;
    let Some(editing) = editor.math.clone() else { return insert_formula(editor, nodes, true, None) };
    let (next, effect) = storage::edit(editor, &editing.at, |math, _| {
        if !math.linear {
            return Ok(me::insert_nodes(&mut math.nodes, &editing.pos, nodes));
        }
        let linear = skaf_docs_model::math::to_linear(&nodes);
        let next = me::insert_text(&mut math.nodes, &editing.pos, &linear, TypeStyle::default());
        literal(&mut math.nodes);
        Ok(next)
    })?;
    change_position(editor, next);
    effect.record(editor, false);
    result(editor)
}

pub(super) fn symbol(editor: &mut Session, request: &Value) -> CmdResult {
    let symbol = p::req_str(request, "char")?;
    if symbol.is_empty() {
        return Err(CmdError::Params("Supply a character.".into()));
    }
    let Some(editing) = editor.math.clone() else { return insert_formula(editor, parse_linear(symbol), true, None) };
    let style = TypeStyle::new(editor.math_normal_text, editing.bold);
    let (next, effect) = storage::edit(editor, &editing.at, |math, _| {
        let next = me::insert_text(&mut math.nodes, &editing.pos, symbol, style);
        if math.linear {
            literal(&mut math.nodes);
        }
        Ok(next)
    })?;
    change_position(editor, next);
    effect.record(editor, false);
    result(editor)
}

pub(super) fn enter(editor: &mut Session, _: &Value) -> CmdResult {
    let editing = active(editor)?;
    let latex = editor.math_latex;
    let ((position, transformed), effect) = storage::edit(editor, &editing.at, |math, _| {
        let mut position = editing.pos;
        if math.linear {
            return Ok((position, false));
        }
        let (fixed, built) = finish(&mut math.nodes, &mut position, latex);
        let numbered = me::number_equation(&mut math.nodes);
        if numbered {
            position = root_end(&math.nodes);
        }
        Ok((position, fixed || built || numbered))
    })?;
    if transformed {
        change_position(editor, position);
        effect.record(editor, true);
        return result(editor);
    }
    editor.math = None;
    let after = Pos { off: editing.at.off + MARKER, ..editing.at };
    let fresh = crate::cmd::split_para(editor, &after)?;
    editor.sel = Selection::caret(fresh);
    Effect::CONTENT.record(editor, false);
    sel_result(editor)
}
