//! Hand-built Word packages with interleaved point and range comments.
use serde_json::{Value, json};
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{InlineObject, Path, Pos, StoryRef};

enum Annotation {
    Point,
    Range,
}
use Annotation::{Point, Range};

fn fixture(order: &[(u32, Annotation)]) -> Session {
    use skaf_docs_archive::{Compression, Writer};
    use std::fmt::Write;
    let ns = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let relationships = |kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="item1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let mut body = String::new();
    let mut notes = String::new();
    for (id, shape) in order {
        write!(notes, r#"<w:comment w:id="{id}" w:author="Kai"><w:p><w:r><w:t>Note {id}</w:t></w:r></w:p></w:comment>"#).unwrap();
        body.push_str("<w:r><w:t>Résumé 漢字</w:t></w:r>");
        if matches!(shape, Range) {
            write!(body, r#"<w:commentRangeStart w:id="{id}"/><w:r><w:t>revision</w:t></w:r><w:commentRangeEnd w:id="{id}"/>"#).unwrap();
        }
        write!(body, r#"<w:r><w:commentReference w:id="{id}"/></w:r>"#).unwrap();
    }
    let mut package = Writer::new();
    let mut put = |part: &str, xml: String| package.add(part, xml.as_bytes(), Compression::Deflated).unwrap();
    put("_rels/.rels", relationships("officeDocument", "word/document.xml"));
    put("word/_rels/document.xml.rels", relationships("comments", "comments.xml"));
    put("word/document.xml", format!(r#"<w:document xmlns:w="{ns}"><w:body><w:p>{body}</w:p></w:body></w:document>"#));
    put("word/comments.xml", format!(r#"<w:comments xmlns:w="{ns}">{notes}</w:comments>"#));
    Session::new(io::open_bytes("annotations.docx", &package.finish().unwrap()).unwrap())
}

fn command(s: &mut Session, name: &str) -> Value {
    s.run(name, &json!({})).unwrap()
}

fn navigate(s: &mut Session, expected: &[(u32, Annotation)]) {
    let path = Path::top(0);
    let story = StoryRef::Body;
    let para = s.doc.para(story, &path).unwrap();
    let locations: Vec<Pos> = expected
        .iter()
        .map(|(want, kind)| {
            let (off, _) = para
                .objects_with_offsets()
                .find(|(_, object)| match (kind, object) {
                    (Point, InlineObject::CommentEnd { id }) | (Range, InlineObject::CommentStart { id }) => id == want,
                    _ => false,
                })
                .unwrap();
            Pos::new(story, path.clone(), off)
        })
        .collect();
    let table = command(s, "review.comments");
    assert_eq!(table.as_array().unwrap().len(), expected.len());
    command(s, "caret.docStart");
    for (idx, ((id, _), at)) in expected.iter().zip(&locations).enumerate() {
        let row = &table[idx];
        assert_eq!(row["id"], *id);
        assert_eq!(row["text"], format!("Note {id}"));
        assert_eq!(row["anchor"], json!(at));
        command(s, "review.nextComment");
        assert_eq!(s.sel.drag.end, *at);
    }
}

#[test]
fn a_comment_anchored_by_its_reference_mark_alone_is_listed_and_reached_at_it() {
    let cases = [(0, Point)];
    navigate(&mut fixture(&cases), &cases);
}

#[test]
fn a_comment_anchored_by_its_reference_mark_alone_keeps_its_reading_order() {
    let cases = [(0, Point), (1, Range)];
    let mut s = fixture(&cases);
    navigate(&mut s, &cases);
    let last = s.sel.drag.end.clone();
    command(&mut s, "review.nextComment");
    assert_ne!(s.sel.drag.end, last);
    command(&mut s, "review.previousComment");
    assert_eq!(s.sel.drag.end, last);
}

fn target_second(first: Annotation) -> Session {
    let cases = [(1, first), (0, Point)];
    let mut s = fixture(&cases);
    navigate(&mut s, &cases);
    s
}

#[test]
fn delete_after_next_comment_removes_the_lone_comment_it_landed_on() {
    let mut s = target_second(Range);
    assert_eq!(command(&mut s, "review.deleteComment")["deleted"], json!([0]));
    assert_eq!(s.doc.comments.keys().copied().collect::<Vec<_>>(), [1]);
    command(&mut s, "edit.undo");
    assert_eq!(s.doc.comments.len(), 2);
}

#[test]
fn resolve_after_next_comment_resolves_the_lone_comment_it_landed_on() {
    let mut s = target_second(Range);
    command(&mut s, "review.resolveComment");
    assert_eq!([s.doc.comments[&1].resolved, s.doc.comments[&0].resolved], [false, true]);
}

#[test]
fn the_lone_mark_at_the_caret_wins_over_an_earlier_one() {
    let cases = [(0, Point), (1, Point)];
    let mut s = fixture(&cases);
    navigate(&mut s, &cases);
    assert_eq!(command(&mut s, "review.deleteComment")["deleted"], json!([1]));
    assert_eq!(s.doc.comments.keys().copied().collect::<Vec<_>>(), [0]);
}
