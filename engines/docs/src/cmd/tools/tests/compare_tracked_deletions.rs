use super::*;
use skaf_docs_model::para::{NoteKind, ShapeKind};
use skaf_docs_model::props::{Align, NumChange, PropChange, Rgb};
use skaf_docs_model::table::{Cell, Row, Table};
use skaf_docs_model::{PartKind, Path, Revision};

mod combine;
mod formatting;
mod normalized;

const BODY: StoryRef = StoryRef::Body;
const EDITOR: &str = "Earlier editor";
const COMPARER: &str = "Comparison editor";

fn revision(doc: &mut Document, kind: RevisionKind, author: &str) -> u32 {
    let id = u32::try_from(doc.revisions.len()).unwrap();
    doc.revisions.push(Revision::new(kind, author, "2026-03-04T05:06:07Z"));
    id
}

fn fixture_line(text: &str, amend: impl FnOnce(&mut Paragraph)) -> Paragraph {
    let mut line = Paragraph::with_text(text, CharProps::default());
    amend(&mut line);
    line
}

fn text_block(text: &str) -> Arc<Block> {
    para_block(Paragraph::with_text(text, CharProps::default()))
}

fn table(rows: Vec<Vec<Cell>>) -> Arc<Block> {
    let columns = rows.iter().map(Vec::len).max().unwrap();
    let rows = rows.into_iter().map(|cells| Row { cells, ..Default::default() }).collect();
    Arc::new(Block::Grid(Table { grid: vec![150.0; columns], rows, ..Default::default() }))
}

fn cell(blocks: Vec<Arc<Block>>) -> Cell {
    Cell { blocks, ..Cell::empty() }
}

fn boxed(blocks: Vec<Arc<Block>>) -> Arc<Block> {
    table(vec![vec![cell(blocks)]])
}

fn run_command(base: &Document, incoming: &Document, command: &str, args: Value, native: bool, direct: bool) -> (Session, Value) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(if native { "incoming.json" } else { "incoming.docx" });
    crate::io::save_path(&file, incoming).unwrap();
    let mut params = json!({"path": file, "author": COMPARER, "showIn": "new"});
    params.as_object_mut().unwrap().extend(args.as_object().unwrap().clone());
    let mut session = Session::new(base.clone());
    let result = if direct { super::super::compare::compare(&mut session, &params) } else { session.run(command, &params) };
    (session, result.unwrap())
}

fn compare(base: &Document, incoming: &Document) -> (Session, Value) {
    run_command(base, incoming, "review.compare", json!({}), false, false)
}

fn compare_native(base: &Document, incoming: &Document, direct: bool) -> (Session, Value) {
    run_command(base, incoming, "review.compare", json!({}), true, direct)
}

fn compare_both(left: &Document, right: &Document) -> [Session; 2] {
    [(left, right), (right, left)].map(|(a, b)| {
        let (session, response) = compare_native(a, b, false);
        assert_eq!(response["changes"], 0, "{response}");
        session
    })
}

fn resolve(doc: &Document, accept: bool) -> Document {
    let mut session = Session::new(doc.clone());
    let command = if accept { "review.acceptAll" } else { "review.rejectAll" };
    session.run(command, &json!({})).unwrap();
    session.doc
}

fn endpoints(doc: &Document, story: StoryRef, accepted: &str, rejected: &str) {
    for (accept, expected) in [(true, accepted), (false, rejected)] {
        assert_eq!(resolve(doc, accept).plain_text(story), expected);
    }
}

fn pending_range(text: &str, path: (usize, usize), end: (usize, usize)) -> Document {
    let mut editor = Session::new(Document::from_text(text));
    editor.author = EDITOR.into();
    editor.run("review.trackChanges", &json!({"value": true})).unwrap();
    editor.sel = Selection::new(Pos::body(path.0, path.1), Pos::body(end.0, end.1));
    editor.run("text.delete", &json!({})).unwrap();
    editor.doc
}

fn pending_word(text: &str, fragment: &str) -> Document {
    let first = text.find(fragment).unwrap();
    pending_range(text, (0, first), (0, first + fragment.len()))
}

fn add_text(paragraph: &mut Paragraph, text: &str, props: &CharProps) {
    paragraph.insert_text(paragraph.len(), text, props).unwrap();
}

fn object(paragraph: &mut Paragraph, object: InlineObject, deleted: Option<u32>) {
    paragraph.insert_object(paragraph.len(), object, &CharProps { del: deleted, ..Default::default() }).unwrap();
}

fn note(id: u32, kind: NoteKind) -> InlineObject {
    InlineObject::NoteRef { kind, id, custom: String::new() }
}

fn box_anchor(id: u32) -> InlineObject {
    crate::cmd::tests::fixture_shape(ShapeKind::TextBox, [90.0, 28.0], Default::default(), Some(id), Default::default())
}

fn body_para(doc: &mut Document) -> &mut Paragraph {
    doc.para_mut(BODY, &Path::top(0)).unwrap()
}

fn assert_refs_in_range(doc: &Document) {
    let encoding = serde_json::to_value(doc).unwrap();
    let mut values = vec![&encoding];
    while let Some(value) = values.pop() {
        match value {
            Value::Array(children) => values.extend(children),
            Value::Object(fields) => {
                for key in ["ins", "del", "rev"] {
                    if let Some(raw) = fields.get(key).and_then(Value::as_u64) {
                        assert!(raw < doc.revisions.len() as u64, "unmapped {key}={raw} in {value}");
                    }
                }
                values.extend(fields.values());
            }
            _ => {}
        }
    }
}
