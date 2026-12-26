//! Insert commands through the editor and codec boundaries.
use super::{
    CharProps, CmdError, InlineObject, PartKind, Path, Pos, Selection, Session, StoryRef, Table, bookmark_name_ok, format_date, format_date_at,
    format_date_parts, objects,
};
use serde_json::{Value, json};
use skaf_docs_model::{Block, Document, Paragraph};
use std::sync::Arc;

mod content;
mod dates;
mod headers;
mod table_width;

fn state(text: &str) -> Session {
    let mut s = Session::new(Document::from_text(text));
    s.view.proofing = false;
    s
}

fn invoke(s: &mut Session, id: &str, args: Value) -> Value {
    s.run(id, &args).unwrap_or_else(|error| panic!("{id} returned {error:?}"))
}

fn call(s: &mut Session, id: &str) -> Value {
    invoke(s, id, json!({}))
}

fn type_text(s: &mut Session, text: &str) {
    invoke(s, "text.insert", json!({"text":text}));
}

fn pick(s: &mut Session, text: &str) {
    invoke(s, "select.text", json!({"text":text}));
}

fn paragraph(s: &Session, index: usize) -> &Paragraph {
    s.doc.para(StoryRef::Body, &Path::top(index)).unwrap()
}
