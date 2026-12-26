//! Regression scenarios for the public session and file interfaces.
use super::{Session, cmd, json, run, s, text};
use serde_json::Value;
use skaf_docs_model::{Document, Pos, StoryRef};
use std::sync::Arc;

fn draft(contents: &str) -> Session {
    let mut session = s();
    run(&mut session, "text.insert", json!({"text":contents}));
    session
}

fn action(session: &mut Session, id: &str) -> Value {
    run(session, id, json!({}))
}

fn point(session: &mut Session, block: usize, offset: usize) {
    run(session, "caret.set", json!({"pos":Pos::body(block,offset)}));
}

fn select(session: &mut Session, value: &str) {
    run(session, "select.text", json!({"text":value}));
}

fn roundtrip(doc: &Document) -> Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(doc).unwrap()).unwrap()
}
mod artwork;
mod calculations;
mod choices;
mod clipboard;
mod contents;
mod embedded_files;
mod grids;
mod identity;
mod inputs;
mod inspect_fields;
mod inspection;
mod languages;
mod media;
mod notes;
mod open;
mod opendocument;
mod outline;
mod paper;
mod persistence;
mod preferences;
mod presentation;
mod redlines;
mod travel;
mod typography;
mod units;
