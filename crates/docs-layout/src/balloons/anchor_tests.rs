use super::*;
use skaf_docs_model::{Block, Comment, PartKind, Path, Table, para::OBJ, para_block};
use std::sync::Arc;

fn marked(label: &str, objects: impl IntoIterator<Item = InlineObject>) -> Paragraph {
    let objects: Vec<_> = objects.into_iter().collect();
    let mut text = String::from(label);
    text.extend(std::iter::repeat_n(OBJ, objects.len()));
    let mut p = Paragraph::new();
    if !text.is_empty() {
        p.runs.push(skaf_docs_model::Run::new(text.len(), CharProps::default()));
    }
    p.text = text;
    p.objects = objects;
    p
}

fn start(id: u32) -> InlineObject {
    InlineObject::CommentStart { id }
}

fn cell(block: Arc<Block>) -> Arc<Block> {
    let mut grid = Table::new(1, 1, 180.);
    grid.rows[0].cells[0].blocks = vec![block];
    Arc::new(Block::Grid(grid))
}

#[test]
fn first_body_start_anchors_each_root_at_its_byte_offset() {
    let mut doc = Document::new();
    let label = "🌲é";
    let pitch = OBJ.len_utf8();
    let markers = [
        InlineObject::BookmarkStart { name: "index".into() },
        start(7),
        start(60),
        InlineObject::CommentEnd { id: 5 },
        start(90),
        start(90),
        start(5),
    ];
    doc.comments.extend([90, 5, 16, 77, 60].map(|id| (id, Comment::default())));
    doc.comments.get_mut(&60).expect("reply").parent = Some(90);
    doc.body = vec![para_block(marked(label, markers)), cell(cell(para_block(marked("図", [start(90), start(16)]))))];
    doc.add_part(PartKind::Footnote, vec![para_block(marked("note", [start(77)]))]);
    assert_eq!(
        anchors(&doc),
        [
            (90, Pos::body(0, label.len() + 4 * pitch)),
            (5, Pos::body(0, label.len() + 6 * pitch)),
            (16, Pos::new(StoryRef::Body, Path(vec![1, 0, 0, 0, 0, 0, 0]), "図".len() + pitch))
        ]
    );
}

fn measured(make: impl Fn(usize) -> (Document, Vec<(u32, Pos)>), units: usize) {
    let counts = [units, units * crate::tests::SCALE].map(|n| {
        let (doc, expected) = make(n);
        let mut model = 0;
        let layout = crate::work::count(|| model = skaf_docs_model::work::count(|| assert_eq!(anchors(&doc), expected)));
        assert!(model > 0 && layout > 0, "missing measured work");
        model + layout
    });
    assert!(2 * counts[1] <= 3 * crate::tests::SCALE as u64 * counts[0], "work measurements {counts:?}");
}

#[test]
fn skip_unrelated_objects_in_one_scan() {
    measured(
        |n| {
            let mut doc = Document::new();
            doc.comments.insert(27, Comment::default());
            let p = marked("β", std::iter::repeat_n(InlineObject::BookmarkEnd { name: "skip".into() }, n).chain([start(27)]));
            doc.body = vec![para_block(p)];
            (doc, vec![(27, Pos::body(0, "β".len() + n * OBJ.len_utf8()))])
        },
        2_000,
    );
}

#[test]
fn mixed_table_and_body_threads_require_linear_work() {
    measured(
        |n| {
            let mut doc = Document::new();
            doc.body.clear();
            let mut positions = Vec::new();
            for j in 0..n {
                let root = 3 * (n - j) as u32;
                doc.comments.insert(root, Comment::default());
                doc.comments.insert(root + 1, Comment { parent: Some(root), ..Default::default() });
                let p = para_block(marked(
                    "π",
                    [InlineObject::BookmarkEnd { name: "index".into() }, start(root + 1), start(root), start(root), start(u32::MAX)],
                ));
                let (b, path) = if j % 2 == 0 { (cell(p), Path(vec![j as u32, 0, 0, 0])) } else { (p, Path::top(j)) };
                doc.body.push(b);
                positions.push((root, Pos::new(StoryRef::Body, path, "π".len() + 2 * OBJ.len_utf8())));
            }
            (doc, positions)
        },
        500,
    );
}

#[test]
fn truncation_uses_encounter_order_across_the_entire_prefix() {
    let n = MAX_BALLOONS + 2;
    let mut doc = Document::new();
    let ids = (1..=n as u32).rev();
    doc.comments = ids.clone().map(|id| (id, Comment::default())).collect();
    doc.body = vec![para_block(marked("", ids.clone().map(start)))];
    let expected: Vec<_> = ids.take(MAX_BALLOONS).enumerate().map(|(i, id)| (id, Pos::body(0, i * OBJ.len_utf8()))).collect();
    assert_eq!(anchors(&doc), expected);
}

#[test]
fn cached_reply_paths_respect_the_limit_and_malformed_parent_links() {
    let mut doc = Document::new();
    let total = (MAX_LINKS * 2) as u32;
    for id in 0..total {
        let parent = id.checked_sub(1);
        doc.comments.insert(id, Comment { parent, ..Comment::default() });
    }
    doc.comments.insert(total, Comment { parent: Some(total + 1), ..Comment::default() });
    doc.comments.insert(total + 1, Comment { parent: Some(total), ..Comment::default() });
    doc.comments.insert(total + 2, Comment { parent: Some(u32::MAX), ..Comment::default() });
    let mut cached = HashMap::new();
    for id in (0..=total + 2).chain((0..=total + 2).rev()) {
        assert_eq!(cached_thread_root(&doc, id, &mut cached), start_of_thread(&doc, id), "comment {id}");
    }
}
