use serde_json::Value;
use std::sync::Arc;
use wordcraft_engine::doc::{Style, StyleKind, props::ParaProps};
use wordcraft_engine::{CmdError, CmdResult, Session, cmd::para, doc::props::NumRef};

/// Continue the chosen numbering instance, including its start overrides and
/// marker formatting. Defining it again would change every list sharing it.
pub(super) fn use_list(session: &mut Session, params: &Value) -> CmdResult {
    let numbering = session.doc.numbering.clone();
    let num = params["num"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n != 0 && numbering.level(n, 0).is_some())
        .ok_or_else(|| CmdError::Params("Unknown document list".into()))?;
    let chosen = params
        .get("level")
        .map(|v| {
            v.as_u64()
                .and_then(|i| u8::try_from(i).ok())
                .filter(|&i| i < 9 && numbering.level(num, i).is_some())
                .ok_or_else(|| CmdError::Params("Unknown list level".into()))
        })
        .transpose()?;
    let styles = session.doc.styles.clone();
    para::fmt(session, &|props| {
        let level = styles
            .resolve_para(props)
            .numbering
            .filter(|n| n.num != 0 && numbering.level(num, n.level).is_some())
            .map_or(0, |n| n.level);
        props.numbering = Some(NumRef {
            num,
            level: chosen.unwrap_or(level),
        });
        props.indent_left = None;
        props.indent_first = None;
        props.indent_left_chars = None;
        props.indent_first_chars = None;
        if matches!(props.style.as_deref(), None | Some("Normal")) {
            props.style = Some("ListParagraph".into());
        }
    })
}

/// Create both the numbering and its named style under a single undo checkpoint.
pub(super) fn define_style(session: &mut Session, params: &Value) -> CmdResult {
    let name = params["name"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().count() <= 64)
        .ok_or_else(|| CmdError::Params("Enter a style name of 1–64 characters.".into()))?;
    let id = session.doc.styles.new_id(name);
    if session.doc.styles.find(name).is_some() || session.doc.styles.get(&id).is_some() {
        return Err(CmdError::Params(
            "A style with this name already exists.".into(),
        ));
    }
    let define = session
        .registry
        .get("list.define")
        .ok_or_else(|| CmdError::Failed("List definitions are unavailable.".into()))?
        .run;
    let result = define(
        session,
        &serde_json::json!({"name":name, "levels":params["levels"]}),
    )?;
    let num = result["num"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| CmdError::Failed("Missing list number.".into()))?;
    Arc::make_mut(&mut session.doc.styles).upsert(Style {
        id,
        name: name.into(),
        kind: StyleKind::Numbering,
        para: ParaProps {
            numbering: Some(NumRef { num, level: 0 }),
            ..Default::default()
        },
        ..Default::default()
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use crate::{Storage, doc::Document, editor_session};
    use serde_json::json;

    #[test]
    fn continue_document_list_preserves_levels_and_round_trips() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("One\nTwo\nThree"));
        s.run("caret.docStart", &json!({}))?;
        let num = s.run(
            "list.defineStyle",
            &json!({"name":"Clauses","levels":[
                {"text":"(%1)", "format":"lowerLetter", "start":3},
                {"text":"%1.%2.", "format":"decimal"}
            ]}),
        )?["num"]
            .as_u64()
            .unwrap() as u32;
        s.run("caret.docEnd", &json!({}))?;
        s.run("para.bullets", &json!({}))?;
        s.run("para.indent", &json!({}))?;
        s.run("select.all", &json!({}))?;
        let refs =
            |doc: &Document| [0, 1, 2].map(|i| doc.body[i].as_para().unwrap().props.numbering);
        let before = refs(&s.doc);
        assert!(s.run("list.use", &json!({"num":0})).is_err());
        s.run("list.use", &json!({"num":num}))?;
        let after = refs(&s.doc);
        assert_eq!(
            after.map(|n| (n.unwrap().num, n.unwrap().level)),
            [(num, 0), (num, 0), (num, 1)]
        );
        s.run("edit.undo", &json!({}))?;
        assert_eq!(refs(&s.doc), before);
        s.run("edit.redo", &json!({}))?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lists.docx");
        Storage::default().save(&path, &s.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        assert_eq!(refs(&doc), after);
        assert_eq!(
            doc.numbering.abstract_of(num).unwrap().name.as_deref(),
            Some("Clauses")
        );
        let style = doc.styles.find("Clauses").unwrap();
        assert_eq!(style.kind, crate::doc::StyleKind::Numbering);
        assert_eq!(style.para.numbering, after[0]);
        assert_eq!(doc.numbering.level(num, 0).unwrap().start, 3);
        assert_eq!(doc.numbering.level(num, 1).unwrap().text, "%1.%2.");
        Ok(())
    }
}
