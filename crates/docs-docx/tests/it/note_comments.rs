use super::border_lines::{WORD, fixture, run};
use skaf_docs_model::{
    InlineObject,
    para::{NoteKind, OBJ},
};

#[test]
fn footnote_and_endnote_comment_anchors_keep_their_own_stories() {
    let variants = [("footnote", NoteKind::Footnote, "Mina", " Foot text", 34, 87), ("endnote", NoteKind::Endnote, "Serge", " End text", 34, 91)];
    let mut body = String::from("<w:p>");
    body.push_str(&run("", "References"));
    let mut comments = format!(r#"<w:comments xmlns:w="{WORD}">"#);
    let mut notes = Vec::new();
    for (tag, _, author, content, id, comment) in variants {
        body.push_str(&format!(r#"<w:r><w:{tag}Reference w:id="{id}"/></w:r>"#));
        comments
            .push_str(&format!(r#"<w:comment w:id="{comment}" w:initials="X" w:author="{author}"><w:p>{}</w:p></w:comment>"#, run("", "Annotation")));
        notes.push(format!(
            r#"<w:{tag}s xmlns:w="{WORD}"><w:{tag} w:id="{id}"><w:p><w:r><w:{tag}Ref/></w:r><w:commentRangeStart w:id="{comment}"/><w:r><w:t xml:space="preserve">{content}</w:t></w:r><w:commentRangeEnd w:id="{comment}"/><w:r><w:commentReference w:id="{comment}"/></w:r></w:p></w:{tag}></w:{tag}s>"#
        ));
    }
    body.push_str("</w:p>");
    comments.push_str("</w:comments>");
    let mut doc = fixture(
        &body,
        None,
        &[("comments", "word/comments.xml", &comments), ("endnotes", "word/endnotes.xml", &notes[1]), ("footnotes", "word/footnotes.xml", &notes[0])],
    );
    for _ in 0..2 {
        let objects = &doc.body[0].as_para().unwrap().objects;
        assert_eq!(objects.len(), 2);
        for (object, (_, kind, author, content, ..)) in objects.iter().zip(variants) {
            let InlineObject::NoteRef { kind: found, id, .. } = object else { panic!("{object:?}") };
            assert_eq!(*found, kind);
            let paragraph = doc.parts[id].blocks[0].as_para().unwrap();
            let [InlineObject::NoteRef { kind: found, id: own, .. }, InlineObject::CommentStart { id: start }, InlineObject::CommentEnd { id: end }] =
                paragraph.objects.as_slice()
            else {
                panic!("{:?}", paragraph.objects)
            };
            assert_eq!((found, own, start), (&kind, id, end));
            assert_eq!(paragraph.text.matches(OBJ).count(), 3);
            assert_eq!(paragraph.plain_text(), content);
            assert_eq!(doc.comments[start].author, author);
        }
        doc = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    }
}
