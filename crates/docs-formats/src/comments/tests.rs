use super::{Note, notes};
use skaf_docs_model::para::{InlineObject, OBJ};
use skaf_docs_model::{Block, Comment, Document, Paragraph, PartKind, Table, para_block};

fn annotated(text: &str, objects: impl IntoIterator<Item = InlineObject>) -> std::sync::Arc<Block> {
    // Preserve marker characters verbatim, including intentional mismatches.
    let mut p = Paragraph::new();
    p.text.push_str(text);
    p.runs = vec![skaf_docs_model::Run::new(text.len(), Default::default())];
    p.objects.extend(objects);
    para_block(p)
}

fn thread_entry(document: &mut Document, id: u32, parent: Option<u32>, author: &str, value: &str) {
    let part = document.add_part(PartKind::Comment, vec![annotated(value, [])]);
    document.comments.insert(id, Comment { part, parent, author: author.to_owned(), ..Default::default() });
}

#[test]
fn overlapping_ranges_replies_cell_anchors_and_unattached_notes() {
    use InlineObject::{CommentEnd as Close, CommentStart as Open};
    let mut source = Document::new();
    for (id, parent, author, content) in [
        (20, None, "  Kira", "First"),
        (21, Some(20), " ", "Acknowledged"),
        (4, None, "", "Second"),
        (8, None, "Pat", "Detached"),
        (12, None, "Ravi", "In a table"),
    ] {
        thread_entry(&mut source, id, parent, author, content);
    }
    let mut grid = Table::new(1, 1, 120.0);
    grid.rows[0].cells[0].blocks = vec![annotated(&format!("{OBJ}sum{OBJ}"), [Open { id: 12 }, Close { id: 12 }])];
    source.body = vec![
        annotated(
            &format!("文{OBJ}λ {OBJ}x{OBJ} π{OBJ}{OBJ}"),
            [Open { id: 20 }, Open { id: 4 }, Close { id: 20 }, Close { id: 4 }, InlineObject::BookmarkEnd { name: "noise".into() }, Open { id: 8 }],
        ),
        annotated(&format!("{OBJ}{OBJ}outside"), []),
        Block::Grid(grid).into(),
    ];
    let before = source.clone();
    let actual = notes(&source);
    let summaries: Vec<_> = actual.iter().map(|note| (note.author.as_str(), note.text.as_str(), note.quote.as_str())).collect();
    assert_eq!(summaries, [("Kira", "First", "λ x"), ("Author", "Second", "x π"), ("Ravi", "In a table", "sum"), ("Pat", "Detached", ""),]);
    assert_eq!(actual[0].replies, [("Author".to_string(), "Acknowledged".to_string())]);
    assert!(actual[1..].iter().all(|note| note.replies.is_empty()));
    assert_eq!(source, before);
}

#[test]
fn bookmark_density_has_linear_cost() {
    fn cost(pairs: usize) -> usize {
        let mut source = Document::new();
        thread_entry(&mut source, 1, None, "M", "Keep");
        let mut marks = Vec::with_capacity(2 * pairs + 2);
        for n in 0..pairs {
            let name = n.to_string();
            marks.extend([InlineObject::BookmarkStart { name: name.clone() }, InlineObject::BookmarkEnd { name }]);
        }
        marks.extend([InlineObject::CommentStart { id: 1 }, InlineObject::CommentEnd { id: 1 }]);
        let mut text: String = std::iter::repeat_n(OBJ, pairs * 2 + 1).collect();
        text.push_str("unit µ");
        text.push(OBJ);
        source.body = vec![annotated(&text, marks)];
        skaf_docs_model::work::count(|| {
            let result = notes(&source);
            assert_eq!(result.len(), 1);
            let Note { quote, author, text, replies, .. } = &result[0];
            assert_eq!((quote.as_str(), author.as_str(), text.as_str()), ("unit µ", "M", "Keep"));
            assert!(replies.is_empty());
        }) as usize
    }
    let baseline = cost(2048);
    assert!(baseline > 0);
    assert!(cost(16384) <= baseline * 12);
}
