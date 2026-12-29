//! Word stores a gradient separately from the ordinary run color. Change both
//! in one formatting transaction, including for mixed runs and pending typing.
use crate::Session;
use serde_json::Value;
use skaf_docs_engine::{
    CmdError, CmdResult,
    cmd::format,
    doc::{props::TextColor, wordart::TextFill},
};

pub(super) fn font_color(session: &mut Session, params: &Value) -> CmdResult {
    let color: TextColor = serde_json::from_value(params["color"].clone())
        .map_err(|e| CmdError::Params(e.to_string()))?;
    let fill: Option<TextFill> = serde_json::from_value(params["fill"].clone())
        .map_err(|e| CmdError::Params(e.to_string()))?;
    let fill = fill.and_then(|fill| fill.sanitized());
    format::apply(session, &|props| {
        props.color = Some(color);
        if fill.is_some() || props.text_effects.is_some() {
            let effects = props.text_effects.get_or_insert_default();
            effects.fill.clone_from(&fill);
            if effects.is_empty() {
                props.text_effects = None;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Storage,
        doc::{Document, props::Rgb},
        editor_session,
    };
    use serde_json::json;

    #[test]
    fn font_color_survives_typing_docx_and_undo() -> anyhow::Result<()> {
        let mut session = editor_session(Document::new());
        session.run("format.fontColor", &json!({"color":"182F50"}))?;
        session.run("text.insert", &json!({"text":"One two"}))?;
        session.run("select.text", &json!({"text":"two"}))?;
        session.run("format.textEffects", &json!({"outline":{"color":"112233"}}))?;
        session.run(
            "format.fontColor",
            &json!({
                "color":"990000",
                "fill":{"type":"gradient","angle":90.,"stops":[
                    {"color":"990000","pos":0.},{"color":"FFCC00","pos":100.}
                ]}
            }),
        )?;
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("Colors.docx");
        Storage::default().save(&path, &session.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let runs = &doc.body[0].as_para().unwrap().runs;
        assert_eq!(
            runs[0].props.color,
            Some(TextColor::explicit(Rgb(0x18, 0x2f, 0x50)))
        );
        let effects = runs.last().unwrap().props.text_effects.as_deref().unwrap();
        assert!(matches!(&effects.fill,Some(TextFill::Gradient{stops,..}) if stops.len()==2));
        assert!(effects.outline.is_some());

        session.run("select.all", &json!({}))?;
        session.run("format.fontColor", &json!({"color":"auto"}))?;
        let runs = &session.doc.body[0].as_para().unwrap().runs;
        assert!(runs.iter().all(|r| r.props.color == Some(TextColor::Auto)));
        let effects = runs.last().unwrap().props.text_effects.as_deref().unwrap();
        assert!(effects.fill.is_none() && effects.outline.is_some());
        session.run("edit.undo", &json!({}))?;
        let runs = &session.doc.body[0].as_para().unwrap().runs;
        assert_eq!(
            runs[0].props.color,
            Some(TextColor::explicit(Rgb(0x18, 0x2f, 0x50)))
        );
        assert!(
            runs.last()
                .unwrap()
                .props
                .text_effects
                .as_ref()
                .unwrap()
                .fill
                .is_some()
        );
        Ok(())
    }
}
