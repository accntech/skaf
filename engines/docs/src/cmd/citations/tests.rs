//! Citation entries, generated lists, and field connections through the editor.
use super::*;
use crate::Session;
use skaf_docs_model::Document;

mod figures;
mod sources;

fn editor(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

fn command(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|error| panic!("{id} {params} failed {error:?}"))
}

fn action(s: &mut Session, id: &str) -> Value {
    command(s, id, json!({}))
}

fn pick(s: &mut Session, text: &str) {
    command(s, "select.text", json!({"text":text}));
}

fn typing(s: &mut Session, text: &str) {
    command(s, "text.insert", json!({"text":text}));
}

fn tail(s: &mut Session, new_paragraph: bool) {
    action(s, "caret.docEnd");
    if new_paragraph {
        action(s, "text.newParagraph");
    }
}

use crate::tests::text;

enum ImportedField<'a> {
    NoResult,
    Saved(&'a str),
    NeedsRefresh(&'a str),
}

fn append_imported_field(paragraph: &mut Paragraph, instruction: impl Into<String>, cache: ImportedField<'_>) {
    let (result, dirty) = match cache {
        ImportedField::NoResult => (String::new(), false),
        ImportedField::Saved(value) => (value.to_owned(), false),
        ImportedField::NeedsRefresh(value) => (value.to_owned(), true),
    };
    let object = InlineObject::Field { instr: instruction.into(), result, dirty, locked: false, code: false, form: String::new() };
    paragraph.push_object(object, &CharProps::default());
}

fn fields(s: &Session) -> Vec<(&str, &str)> {
    s.doc
        .body
        .iter()
        .filter_map(|block| block.as_para())
        .flat_map(|para| para.objects.iter())
        .filter_map(|item| match item {
            InlineObject::Field { instr, result, .. } => Some((instr.as_str(), result.as_str())),
            _ => None,
        })
        .collect()
}

fn reopen(s: &Session) -> Session {
    let bytes = skaf_docs_docx::write(&s.doc).unwrap();
    Session::new(skaf_docs_docx::read(&bytes).unwrap())
}
