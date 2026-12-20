use serde_json::Value;
use wordcraft_engine::{CmdError, CmdResult, Session, cmd::para};

/// The first line offset is negative for hanging indents. Preserve each
/// paragraph's outer edge, including when a selection spans several levels.
pub(super) fn special_indent(session: &mut Session, params: &Value) -> CmdResult {
    let next = params["firstLine"]
        .as_f64()
        .filter(|v| (-1584.0..=1584.0).contains(v))
        .ok_or_else(|| CmdError::Params("Invalid first-line indent".into()))? as f32;
    let styles = session.doc.styles.clone();
    para::fmt(session, &|props| {
        let current = styles.resolve_para(props);
        let delta = current.indent_first.min(0.) - next.min(0.);
        if delta != 0. {
            props.indent_left = Some((current.indent_left + delta).clamp(-1584., 1584.));
        }
        props.indent_first = Some(next);
        props.cancel_char_indents(delta != 0., false, true);
    })
}

#[cfg(test)]
mod tests {
    use crate::{doc::Document, editor_session};
    use serde_json::json;

    #[test]
    fn hanging_indent_keeps_each_margin_and_undo_restores_the_selection() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        session.run("text.insert", &json!({"text":"One\nTwo","paragraphs":true}))?;
        session.run("caret.docEnd", &json!({}))?;
        session.run("para.indents", &json!({"left":72.}))?;
        session.run("select.all", &json!({}))?;
        let offsets = |session: &crate::Session| {
            [0, 1].map(|i| {
                let doc = &session.doc;
                let p = doc
                    .styles
                    .resolve_para(&doc.body[i].as_para().unwrap().props);
                (p.indent_left, p.indent_first)
            })
        };
        let before = offsets(&session);
        assert_eq!(before, [(0., 0.), (72., 0.)]);
        session.run("para.specialIndent", &json!({"firstLine":-36.}))?;
        assert_eq!(offsets(&session), [(36., -36.), (108., -36.)]);
        session.run("edit.undo", &json!({}))?;
        assert_eq!(offsets(&session), before);
        Ok(())
    }
}
