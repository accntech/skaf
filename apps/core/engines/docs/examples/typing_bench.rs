//! Time pagination after each key inserted near the middle of an opened document.
//!
//! cargo run --release -p skaf-docs-engine --example typing_bench -- doc.docx [keys]

use serde_json::json;
use skaf_docs_engine::{Session, doc::Document};

fn insertion_block(document: &Document) -> usize {
    let middle = document.body.len() / 2;
    let (earlier, later) = document.body.split_at(middle);
    if let Some(offset) = later.iter().position(|block| block.as_para().is_some()) {
        middle + offset
    } else {
        earlier.iter().rposition(|block| block.as_para().is_some()).unwrap_or(middle)
    }
}

fn main() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let file = arguments.next().ok_or("usage: typing_bench doc.docx [keys]")?;
    let count = arguments.next().and_then(|value| value.parse::<usize>().ok()).unwrap_or(40);
    let mut session = Session::new(Document::new());
    session.run("file.open", &json!({ "path": file })).map_err(|error| error.to_string())?;
    let initial = session.layout().ms;
    let target = insertion_block(&session.doc);
    let selection = json!({ "pos": { "story": "body", "path": [target], "off": 0 } });
    session.run("caret.set", &selection).map_err(|error| error.to_string())?;

    let insert = json!({ "text": "a" });
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        session.run("text.insert", &insert).map_err(|error| error.to_string())?;
        samples.push(session.layout().ms);
    }
    samples.sort_by(f64::total_cmp);
    let median = samples.get(count / 2).copied().unwrap_or_default();
    let minimum = samples.first().copied().unwrap_or_default();
    println!("blocks {}, first layout {initial:.1} ms, per key: median {median:.1} ms, min {minimum:.1} ms", session.doc.body.len());
    Ok(())
}
