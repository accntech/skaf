use serde_json::{Value, json};
use skaf_docs_engine::{
    CmdError, CmdResult, CommandSpec, Selection, Session,
    doc::{Pos, resolve::MAX_DROP_CAP_DISTANCE},
};

pub fn move_command() -> CommandSpec {
    CommandSpec::new(
        "dropCap.move",
        "Move Drop Cap",
        "Home › Paragraph",
        move_drop_cap,
    )
    .params(r#"{"to": Pos, "position"?: "dropped"|"margin", "distance"?: pt}"#)
}

fn move_drop_cap(session: &mut Session, args: &Value) -> CmdResult {
    let target: Pos = serde_json::from_value(args["to"].clone())
        .map_err(|_| CmdError::Params("Choose a paragraph for the drop cap.".into()))?;
    if target.path.cell().is_some() {
        return Err(CmdError::Failed(
            "Add the drop cap to a paragraph outside a table.".into(),
        ));
    }
    let source = session.sel.drag.end.clone();
    let Some(src_para) = session.doc.para(source.story, &source.path) else {
        return Err(CmdError::Failed("No paragraph is selected.".into()));
    };
    let Some(lines) = src_para.props.drop_cap else {
        return Err(CmdError::Failed(
            "The selected paragraph has no drop cap.".into(),
        ));
    };
    let margin = match args.get("position").and_then(Value::as_str) {
        Some("margin") => Some(true),
        Some("dropped") => None,
        _ => src_para.props.drop_cap_margin,
    };
    let distance = args
        .get("distance")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|n| (n as f32).clamp(0., MAX_DROP_CAP_DISTANCE))
        .filter(|n| *n > 0.)
        .or(src_para.props.drop_cap_distance);
    let font = src_para.props.drop_cap_font.clone();

    let Some(dst_para) = session.doc.para(target.story, &target.path) else {
        return Err(CmdError::Failed(
            "Choose a paragraph for the drop cap.".into(),
        ));
    };
    match dst_para.text.chars().next() {
        None => {
            return Err(CmdError::Failed("the paragraph is empty".into()));
        }
        Some(ch) if ch.is_whitespace() => {
            return Err(CmdError::Failed(
                "Remove the initial space before adding a drop cap.".into(),
            ));
        }
        _ => {}
    }

    if source.story != target.story || source.path != target.path {
        let src = session
            .doc
            .para_mut(source.story, &source.path)
            .map_err(|_| CmdError::Failed("Source paragraph is unavailable.".into()))?;
        src.props.drop_cap = None;
        src.props.drop_cap_margin = None;
        src.props.drop_cap_distance = None;
        src.props.drop_cap_font = None;
        src.touch();
    }

    let dst = session
        .doc
        .para_mut(target.story, &target.path)
        .map_err(|_| CmdError::Failed("Target paragraph is unavailable.".into()))?;
    dst.props.drop_cap = Some(lines);
    dst.props.drop_cap_margin = margin;
    dst.props.drop_cap_distance = distance;
    dst.props.drop_cap_font = font;
    dst.touch();

    let caret = Pos::new(target.story, target.path.clone(), 0);
    session.set_selection(Selection::caret(caret));
    Ok(json!({"moved": true}))
}
