use serde_json::{Value, json};
use skaf_docs_model::{
    Pos,
    math::Math,
    math_edit::{self as me, MathPos},
};

use super::{
    active, change_position, result, sel_result,
    storage::{self, Effect, MARKER, deletable_size, require},
};
use crate::{CmdError, CmdResult, Selection, Session, p};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Next,
    Previous,
}

impl Motion {
    fn parse(value: &str) -> Result<Self, CmdError> {
        match value {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "up" => Ok(Self::Up),
            "down" => Ok(Self::Down),
            "home" => Ok(Self::Home),
            "end" => Ok(Self::End),
            "next" => Ok(Self::Next),
            "prev" => Ok(Self::Previous),
            name => Err(CmdError::Params(format!("unknown direction {name}"))),
        }
    }

    fn destination(self, nodes: &skaf_docs_model::math::Arg, position: &MathPos) -> Option<MathPos> {
        match self {
            Self::Left => me::move_left(nodes, position),
            Self::Right => me::move_right(nodes, position),
            Self::Up | Self::Down => me::move_vertical(nodes, position, self == Self::Up).or_else(|| Some(position.clone())),
            Self::Home | Self::End => Some(me::home_end(nodes, position, self == Self::End)),
            Self::Next | Self::Previous => me::next_placeholder(nodes, position, self == Self::Previous).or_else(|| Some(position.clone())),
        }
    }
}

pub(super) fn leave(editor: &mut Session, request: &Value) -> CmdResult {
    exit_at_edge(editor, p::bool(request, "before") == Some(true))
}

fn exit_at_edge(editor: &mut Session, earlier: bool) -> CmdResult {
    if let Some(mut editing) = editor.math.take() {
        if !earlier {
            editing.at.off += MARKER;
        }
        editor.sel = Selection::caret(editing.at);
    }
    sel_result(editor)
}

pub(super) fn move_caret(editor: &mut Session, request: &Value) -> CmdResult {
    let editing = active(editor)?;
    let motion = Motion::parse(p::str(request, "dir").unwrap_or("right"))?;
    let current = require(editor, &editing.at)?;
    let previous = current.nodes();
    let mut position = editing.pos;
    let mut plan = None;
    let next = if editor.math_normal_text || current.math.linear {
        motion.destination(&previous, &position)
    } else {
        let mut trial = previous.as_ref().to_vec();
        let (corrected, built) = super::input::finish(&mut trial, &mut position, editor.math_latex);
        let next = motion.destination(&trial, &position);
        if (corrected || built) && trial.as_slice() != previous.as_slice() {
            let candidate = Math { nodes: trial, jc: current.math.jc, linear: false, omml: String::new() };
            let display = current.display;
            plan = Some(storage::prepare(current, &editing.at, &previous, false, candidate, display)?);
        }
        next
    };

    let changed = plan.is_some();
    if let Some(plan) = plan {
        editor.checkpoint("Build Up");
        let effect = plan.commit(editor, &editing.at)?;
        effect.record(editor, true);
        editor.touch();
    }
    let Some(next) = next else { return exit_at_edge(editor, motion == Motion::Left) };
    if let Some(current) = &mut editor.math {
        if changed || next != position {
            current.bold = None;
        }
        current.pos = next;
    }
    result(editor)
}

pub(super) fn backspace(editor: &mut Session, _: &Value) -> CmdResult {
    delete_one(editor, me::delete_back)
}

pub(super) fn delete(editor: &mut Session, _: &Value) -> CmdResult {
    delete_one(editor, me::delete_forward)
}

type Erase = fn(&mut skaf_docs_model::math::Arg, &MathPos) -> MathPos;

fn delete_one(editor: &mut Session, erase: Erase) -> CmdResult {
    let editing = active(editor)?;
    if require(editor, &editing.at)?.nodes().is_empty() {
        editor.math = None;
        editor.sel = Selection::new(editing.at.clone(), Pos { off: editing.at.off + MARKER, ..editing.at });
        let at = super::delete_selection(editor)?;
        editor.sel = Selection::caret(at);
        Effect::CONTENT.record(editor, false);
        return sel_result(editor);
    }
    let (next, effect) = storage::edit(editor, &editing.at, |math, _| Ok(erase(&mut math.nodes, &editing.pos)))?;
    change_position(editor, next);
    effect.record(editor, false);
    result(editor)
}

pub(super) fn delete_surrounding(editor: &mut Session, request: &Value) -> CmdResult {
    let editing = active(editor)?;
    let cap = crate::MAX_EQUATION_DELETE_UNITS;
    let count = |key| p::u64(request, key).and_then(|n| usize::try_from(n).ok()).filter(|&n| n <= cap);
    let (Some(before), Some(after)) = (count("before"), count("after")) else {
        return Err(CmdError::Params(format!("at most {cap} units on each side")));
    };
    if before == 0 && after == 0 {
        return Err(CmdError::Params("The command found no content to delete.".into()));
    }

    let (end, effect) = storage::edit(editor, &editing.at, |math, _| {
        let mut pos = editing.pos;
        let mut weight = deletable_size(&math.nodes);
        for (steps, erase) in [(before, me::delete_back as Erase), (after, me::delete_forward as Erase)] {
            for _ in 0..steps {
                let next = erase(&mut math.nodes, &pos);
                let remaining = deletable_size(&math.nodes);
                if remaining >= weight {
                    let reason = if next == pos {
                        "This equation cannot delete the requested number of units."
                    } else {
                        "The caret made no progress while deleting equation units."
                    };
                    return Err(CmdError::Failed(reason.into()));
                }
                weight = remaining;
                pos = next;
            }
        }
        Ok(pos)
    })?;
    change_position(editor, end);
    effect.record(editor, false);
    Ok(json!({"before":before,"after":after,"changed":true}))
}
