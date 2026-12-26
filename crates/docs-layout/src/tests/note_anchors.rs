use super::*;
use skaf_docs_model::PartKind;
use skaf_docs_model::para::{NoteKind, OBJ};

fn add_note(doc: &mut Document, position: Pos, kind: NoteKind) -> u32 {
    let (part, style) = match kind {
        NoteKind::Footnote => (PartKind::Footnote, "FootnoteText"),
        NoteKind::Endnote => (PartKind::Endnote, "Normal"),
    };
    let mut paragraph = Paragraph::with_text("A note.", Default::default()).styled(style);
    paragraph.props.space_after = Some(0.0);
    let content = skaf_docs_model::para_block(paragraph);
    let id = doc.add_part(part, vec![content]);
    doc.insert_object(&position, InlineObject::NoteRef { kind, id, custom: String::new() }, &Default::default()).unwrap();
    id
}

#[test]
fn a_footnote_sits_below_body_text_and_an_endnote_is_reachable() {
    crate::test_fonts();
    let mut doc = Document::from_text(&"Body text line.\n".repeat(30));
    let foot = add_note(&mut doc, Pos::body(3, 4), NoteKind::Footnote);
    let end = add_note(&mut doc, Pos::body(5, 2), NoteKind::Endnote);
    let view = lay(&doc);
    let caret = |id| view.caret_on(&Pos::new(StoryRef::part(id), Path::top(0), 0), 0);
    let foot = caret(foot).unwrap();
    assert_eq!(foot.page, 0);
    assert!(foot.top > 650.0 && foot.top < 720.0);
    assert!(
        view.pages[0]
            .items
            .iter()
            .filter(|item| matches!(item, Placed::Lines { story: StoryRef::Body, .. }))
            .all(|item| item.vertical_span().1 < foot.top)
    );
    assert!(caret(end).is_some());
}

fn visible_anchors(view: &DocLayout) -> HashMap<u32, Vec<u32>> {
    let mut marks = HashMap::new();
    for item in view.pages.iter().flat_map(|page| &page.items) {
        if let Placed::Lines { story: StoryRef::Body, para, .. } = item {
            for &(position, id) in &para.notes {
                let cluster = &para.clusters[position];
                let glyphs = para.glyphs[cluster.g0 as usize..cluster.g1 as usize].iter().map(|glyph| glyph.gid).collect();
                marks.insert(id, glyphs);
            }
        }
    }
    marks
}

#[test]
fn hidden_anchors_retain_numbers_and_revised_deletions_renumber_surviving_notes() {
    crate::test_fonts();
    for deleted in [false, true] {
        let mut doc = Document::from_text("First Other Third");
        let end = add_note(&mut doc, Pos::body(0, "First Other Third".len()), NoteKind::Endnote);
        let second = add_note(&mut doc, Pos::body(0, "First Other".len()), NoteKind::Footnote);
        let first = add_note(&mut doc, Pos::body(0, "First".len()), NoteKind::Footnote);
        let len = doc.para_at(&Pos::body(0, 0)).unwrap().len();
        for start in ["First".len(), len - OBJ.len_utf8()] {
            doc.format_range(&Pos::body(0, start), &Pos::body(0, start + OBJ.len_utf8()), &|style| {
                if deleted {
                    style.del = Some(0);
                } else {
                    style.hidden = Some(true);
                }
            })
            .unwrap();
        }
        let included = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { show_hidden: true, ..Default::default() });
        let suppressed = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { hide_deleted: deleted, ..Default::default() });
        let marks = visible_anchors(&included);
        assert_ne!(marks[&first], marks[&second]);
        let retained = if deleted { first } else { second };
        assert_eq!(visible_anchors(&suppressed).get(&second), marks.get(&retained));
        let printed = |view: &DocLayout, id| {
            view.pages
                .iter()
                .flat_map(|page| &page.items)
                .any(|item| matches!(item, Placed::Lines { story: StoryRef(Some(part)), .. } if *part == id))
        };
        assert!(printed(&included, end));
        assert_eq!(printed(&suppressed, end), !deleted);
        if !deleted {
            for id in [first, second] {
                assert!(printed(&included, id) && printed(&suppressed, id));
            }
        }
    }
}
