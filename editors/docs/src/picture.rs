//! Wordcraft draws a paragraph's floating objects in relativeHeight order,
//! separately in front of and behind the text. Inline objects remain in text order.
use crate::{
    Session,
    doc::para::{InlineObject, Wrap},
    object_selection,
};
use serde_json::{Value, json};
use wordcraft_engine::{CmdError, CmdResult, CommandSpec};

fn order(session: &Session) -> Option<(usize, Vec<usize>)> {
    let (pos, object) = object_selection(session)?;
    let (_, _, selected) = object.frame()?;
    if selected.wrap == Wrap::Inline || !session.also_selected.is_empty() {
        return None;
    }
    let mut highest = 0;
    let mut stack = Vec::new();
    for (off, object) in session.doc.para_at(&pos)?.objects_with_offsets() {
        let Some((_, _, f)) = object.frame() else {
            continue;
        };
        if f.wrap == Wrap::Inline || f.hidden {
            continue;
        }
        highest = highest.max(f.z);
        if (f.wrap == Wrap::BehindText) == (selected.wrap == Wrap::BehindText) {
            // A missing order inherits the highest preceding order, preserving ties.
            stack.push((if f.z == 0 { highest } else { f.z }, off));
        }
    }
    stack.sort_unstable();
    let index = stack.iter().position(|&(_, off)| off == pos.off)?;
    Some((index, stack.into_iter().map(|(_, off)| off).collect()))
}

fn reorder(session: &mut Session, params: &Value) -> CmdResult {
    let Some((index, mut stack)) = order(session) else {
        return Err(CmdError::Disabled(
            "Select a single floating picture.".into(),
        ));
    };
    let target = match params["direction"].as_str() {
        Some("forward") => (index + 1).min(stack.len() - 1),
        Some("backward") => index.saturating_sub(1),
        Some("front") => stack.len() - 1,
        Some("back") => 0,
        _ => return Err(CmdError::Params("Unknown layer direction".into())),
    };
    if target != index {
        let off = stack.remove(index);
        stack.insert(target, off);
        let at = &session.sel.focus;
        let paragraph = session.doc.para_mut(at.story, &at.path)?;
        for (i, off) in stack.into_iter().enumerate() {
            let f = paragraph
                .object_at_mut(off)
                .and_then(|object| object.float_mut())
                .ok_or_else(|| CmdError::Failed("The selected layer changed.".into()))?;
            f.z = i as u32 + 1;
        }
        paragraph.touch();
    }
    Ok(json!({"index":target}))
}

pub(super) fn order_command() -> CommandSpec {
    CommandSpec::new(
        "picture.order",
        "Layer order",
        "Picture Format › Layers",
        reorder,
    )
    .when(|s| {
        order(s).is_none_or(|(_, stack)| stack.len() < 2).then_some(
            "Layer order needs two floating objects on the same side of the text in one paragraph.",
        )
    })
}

// Write the DrawingML corrections directly. Re-encoding the bitmap would flatten
// the other adjustments and discard the original values when the file is saved.
pub(super) fn correction_command() -> CommandSpec {
    CommandSpec::new(
        "picture.adjust",
        "Picture adjustment",
        "Picture Format › Adjustments",
        |session, params| {
            let (pos, _) = object_selection(session)
                .ok_or_else(|| CmdError::Disabled("Select a picture.".into()))?;
            let field = params["field"].as_str();
            let percent = params["percent"]
                .as_f64()
                .filter(|v| (-100.0..=100.0).contains(v))
                .ok_or_else(|| CmdError::Params("Invalid percentage.".into()))?;
            let value = (percent * 1000.).round() as i32;
            let paragraph = session.doc.para_mut(pos.story, &pos.path)?;
            let Some(InlineObject::Image { fx, .. }) = paragraph.object_at_mut(pos.off) else {
                return Err(CmdError::Disabled("Select a picture.".into()));
            };
            match field {
                Some("brightness") => fx.bright = value,
                Some("contrast") => fx.contrast = value,
                Some("transparency") if value >= 0 => fx.transparency = value,
                _ => return Err(CmdError::Params("Invalid picture adjustment.".into())),
            }
            paragraph.touch();
            Ok(Value::Null)
        },
    )
    .when(|s| {
        (!s.also_selected.is_empty()
            || !matches!(object_selection(s), Some((_, InlineObject::Image { .. }))))
        .then_some("Select a single picture.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Storage, doc::Document, editor_session};

    #[test]
    fn picture_order_survives_undo_and_docx() -> anyhow::Result<()> {
        let mut s = editor_session(Document::new());
        for _ in 0..2 {
            let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
            s.run("insert.picture", &json!({"width":60,"data":png}))?;
            s.run("arrange.wrap", &json!({"wrap":"inFrontOfText"}))?;
        }
        s.run("select.objects", &json!({"index":0}))?;
        assert_eq!(order(&s).unwrap().0, 0);
        s.run("picture.order", &json!({"direction":"forward"}))?;
        assert_eq!(order(&s).unwrap().0, 1);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("ordered.docx");
        Storage::default().save(&path, &s.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut reopened = editor_session(doc);
        reopened.run("select.objects", &json!({"index":0}))?;
        assert_eq!(order(&reopened).unwrap().0, 1);
        s.run("edit.undo", &json!({}))?;
        assert_eq!(order(&s).unwrap().0, 0);
        Ok(())
    }
}
