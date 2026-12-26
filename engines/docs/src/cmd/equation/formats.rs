use serde_json::{Value, json};
use skaf_docs_model::{
    StoryRef,
    math::{Arg, MNode, MRun, Math, MathJc, has_number_mark, parse_linear, to_linear},
    math_edit::{self as me, MathPos},
    math_latex::{parse_latex, to_latex},
};

use super::{
    active, change_position, locate, require, result, root_end,
    storage::{self, Effect, plain},
};
use crate::{CmdError, CmdResult, Session, p};

pub(super) fn requested_nodes(input: &Value) -> Option<Arg> {
    use crate::math_gallery::{BUILT_INS, template};
    if let Some(id) = p::str(input, "id") {
        return template(id).map(|structure| structure.nodes());
    }
    if let Some(id) = p::str(input, "builtin") {
        return BUILT_INS.iter().find_map(|&(name, _, linear)| (name == id).then(|| parse_linear(linear)));
    }
    p::str(input, "latex").map(parse_latex).or_else(|| p::str(input, "linear").map(parse_linear))
}

pub(super) fn input_format(editor: &mut Session, request: &Value) -> CmdResult {
    if let Some(format) = p::str(request, "format") {
        editor.math_latex = format.eq_ignore_ascii_case("latex");
    }
    Ok(json!({"format": if editor.math_latex { "latex" } else { "unicode" }}))
}

pub(super) fn normal_text(editor: &mut Session, request: &Value) -> CmdResult {
    editor.math_normal_text = p::bool(request, "value").unwrap_or(!editor.math_normal_text);
    Ok(json!({"normalText":editor.math_normal_text}))
}

fn representation(math: &mut Math, show_linear: bool, latex: bool) {
    if math.linear == show_linear {
        return;
    }
    if show_linear {
        let text = if latex { to_latex(&math.nodes) } else { to_linear(&math.nodes) };
        math.nodes = vec![MNode::Run(MRun { text, lit: true, ..MRun::default() })];
    } else {
        let string = plain(&math.nodes);
        let decode = if latex { parse_latex } else { parse_linear };
        math.nodes = decode(&string);
    }
    math.linear = show_linear;
}

pub(super) fn convert(editor: &mut Session, request: &Value) -> CmdResult {
    let linear = p::str(request, "to").is_some_and(|form| form.eq_ignore_ascii_case("linear"));
    let latex = editor.math_latex;
    let convert = |editor: &mut Session, position: &skaf_docs_model::Pos| {
        storage::edit(editor, position, |math, _| {
            representation(math, linear, latex);
            Ok(root_end(&math.nodes))
        })
    };
    if p::bool(request, "all") == Some(true) {
        let mut count = 0;
        let mut combined = Effect::default();
        let stories = std::iter::once(StoryRef::Body).chain(editor.doc.parts.keys().copied().map(StoryRef::part)).collect::<Vec<_>>();
        for story in stories {
            for position in storage::positions(editor, story, None, None) {
                let (_, effect) = convert(editor, &position)?;
                combined.include(effect);
                count += 1;
            }
        }
        change_position(editor, MathPos::default());
        editor.clamp_selection();
        combined.record(editor, false);
        return Ok(json!({"converted":count}));
    }
    let location = locate(editor)?;
    let (position, effect) = convert(editor, &location)?;
    change_position(editor, position);
    effect.record(editor, false);
    result(editor)
}

pub(super) fn display(editor: &mut Session, request: &Value) -> CmdResult {
    let here = locate(editor)?;
    let display = p::bool(request, "value");
    let (_, effect) = storage::edit(editor, &here, |_, shown| {
        *shown = display.unwrap_or(!*shown);
        Ok(())
    })?;
    effect.record(editor, false);
    result(editor)
}

pub(super) fn justify(editor: &mut Session, request: &Value) -> CmdResult {
    let here = locate(editor)?;
    let align = match p::str(request, "jc") {
        Some("left") => MathJc::Left,
        Some("right") => MathJc::Right,
        Some("center") => MathJc::Center,
        _ => MathJc::CenterGroup,
    };
    let (_, effect) = storage::edit(editor, &here, |math, display| {
        math.jc = align;
        *display = true;
        Ok(())
    })?;
    effect.record(editor, false);
    result(editor)
}

fn clear_number(row: &mut Arg) {
    let Some((at, byte)) = row.iter().enumerate().find_map(|(at, node)| match node {
        MNode::Run(run) if !run.lit => run.text.find('#').map(|byte| (at, byte)),
        _ => None,
    }) else {
        return;
    };
    if byte == 0 {
        row.truncate(at);
    } else {
        row.truncate(at + 1);
        if let MNode::Run(run) = &mut row[at] {
            run.text.truncate(byte);
        }
    }
}

pub(super) fn number(editor: &mut Session, request: &Value) -> CmdResult {
    let here = locate(editor)?;
    let (reset, effect) = storage::edit(editor, &here, |math, display| {
        let numbered = matches!(&math.nodes[..], [MNode::EqArr { rows }] if rows.iter().any(|row| has_number_mark(row)));
        let desired = p::bool(request, "value").unwrap_or(!numbered);
        if desired == numbered {
            return Ok(false);
        }
        if desired {
            let mut row = std::mem::take(&mut math.nodes);
            row.push(MNode::Run(MRun::new("#")));
            math.nodes.push(MNode::EqArr { rows: vec![row] });
            *display = true;
        } else if let [MNode::EqArr { rows }] = &mut math.nodes[..] {
            rows.iter_mut().for_each(clear_number);
            if rows.len() == 1 {
                math.nodes = rows.pop().unwrap_or_default();
            }
        }
        Ok(true)
    })?;
    if reset {
        change_position(editor, MathPos::default());
    }
    editor.clamp_selection();
    effect.record(editor, false);
    result(editor)
}

pub(super) fn replace(editor: &mut Session, request: &Value) -> CmdResult {
    let here = locate(editor)?;
    let nodes = requested_nodes(request).ok_or_else(|| CmdError::Params("Supply an equation using linear or latex.".into()))?;
    let target = root_end(&nodes);
    let (_, effect) = storage::edit(editor, &here, |math, _| {
        math.nodes = nodes;
        math.linear = false;
        Ok(())
    })?;
    change_position(editor, target);
    effect.record(editor, false);
    result(editor)
}

pub(super) fn get(editor: &mut Session, _: &Value) -> CmdResult {
    let here = locate(editor)?;
    let content = require(editor, &here)?;
    Ok(json!({
        "linear": content.linear,
        "display": content.display,
        "latex": to_latex(&content.nodes()),
        "linearForm": content.math.linear,
        "editing": editor.math.is_some(),
        "pos": editor.math.as_ref().map(|editing| &editing.pos),
        "at": crate::cmd::pos_json(&here),
    }))
}

pub(super) fn actions(editor: &mut Session, _: &Value) -> CmdResult {
    let active = active(editor)?;
    let content = require(editor, &active.at)?;
    let items: Vec<_> = me::structure_actions(&content.nodes(), &active.pos)
        .into_iter()
        .map(|(level, action, label)| json!({"level": level, "action": action, "label": label}))
        .collect();
    Ok(json!({"actions": items}))
}

pub(super) fn change_structure(editor: &mut Session, request: &Value) -> CmdResult {
    let active = active(editor)?;
    let action = p::req_str(request, "action")?;
    let unavailable = || CmdError::Params(format!("{action} doesn't apply here"));
    let explicit = p::u64(request, "level").map(usize::try_from).transpose().map_err(|_| unavailable())?;
    let (pos, effect) = storage::edit(editor, &active.at, |math, _| {
        let level = explicit
            .or_else(|| me::structure_actions(&math.nodes, &active.pos).into_iter().find_map(|(level, id, _)| (id == action).then_some(level)))
            .ok_or_else(unavailable)?;
        me::apply_structure(&mut math.nodes, &active.pos, level, action).ok_or_else(unavailable)
    })?;
    change_position(editor, pos);
    effect.record(editor, false);
    result(editor)
}

pub(super) fn gallery(_: &mut Session, _: &Value) -> CmdResult {
    use crate::math_gallery::{BUILT_INS, STRUCTURES, SYMBOL_SETS};
    let structures: Vec<_> = STRUCTURES
        .iter()
        .map(|structure| {
            let sections: Vec<_> = structure
                .groups
                .iter()
                .map(|section| {
                    let (name, items) = (section.title, section.items);
                    let templates: Vec<_> =
                        items.iter().map(|preset| json!({"id":preset.id,"label":preset.label,"linear":preset.recipe.linear})).collect();
                    json!({"name": name, "templates": templates})
                })
                .collect();
            json!({"id": structure.id, "label": structure.label.replace('\n', " "), "sections": sections})
        })
        .collect();
    let symbols: Vec<_> = SYMBOL_SETS.iter().map(|&(name, chars)| json!({"name":name,"chars":chars})).collect();
    let builtins: Vec<_> = BUILT_INS.iter().map(|&(id, label, linear)| json!({"id":id,"label":label,"linear":linear})).collect();
    Ok(json!({"structures":structures,"symbols":symbols,"builtins":builtins}))
}
