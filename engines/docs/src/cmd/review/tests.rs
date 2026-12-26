//! Review behavior through editor commands and round-trip fixtures.
use crate::{Selection, Session};
use serde_json::{Value, json};
use skaf_docs_model::{Document, Paragraph, Path, Pos, StoryRef};

mod comments;
mod rendering;
mod retention;
mod revisions;

fn editor(text: &str) -> Session {
    let mut session = Session::new(Document::from_text(text));
    session.view.proofing = false;
    session.author = "Jo".into();
    session
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|error| panic!("{id} failed with {error:?}"))
}

fn call(s: &mut Session, id: &str) -> Value {
    run(s, id, json!({}))
}

fn place(story: StoryRef, off: usize) -> Pos {
    Pos::new(story, Path::top(0), off)
}

fn choose(s: &mut Session, first: Pos, last: Pos) {
    run(s, "select.range", json!({"anchor":first,"focus":last}));
}

fn select(s: &mut Session, story: StoryRef, start: usize, end: usize) {
    choose(s, place(story, start), place(story, end));
}

fn caret(s: &mut Session, at: Pos) {
    run(s, "caret.set", json!({"pos":at}));
}

fn find(s: &mut Session, word: &str) {
    run(s, "select.text", json!({"text":word}));
}

fn type_text(s: &mut Session, text: &str) {
    run(s, "text.insert", json!({"text":text}));
}

fn track(s: &mut Session, value: bool) {
    run(s, "review.trackChanges", json!({"value":value}));
}

fn prefs(s: &mut Session, args: Value) -> Value {
    run(s, "review.trackingOptions", args)
}

use crate::tests::text as body;

fn para(s: &Session, story: StoryRef) -> &Paragraph {
    s.doc.para(story, &Path::top(0)).expect("first paragraph")
}

fn story(s: &mut Session, cmd: &str, text: &str) -> StoryRef {
    let row = run(s, cmd, json!({"text":text}));
    let id = row.get("story").or_else(|| row.get("id")).and_then(Value::as_u64).expect("story identifier");
    StoryRef::part(u32::try_from(id).unwrap())
}

fn pane(s: &mut Session, value: bool) {
    run(s, "view.commentsPane", json!({"value":value}));
}
