use super::*;
use skaf_docs_model::{
    Block, BuildingBlock, CharProps, Comment, ContentControl, ControlKind, InlineObject, ParaProps, PartKind, Revision, RevisionKind, Table,
    para::{NoteKind, RubyAlign, Run, ShapeKind},
    para_block,
    props::{CellMergeChange, CellProps, MergeMark, PropChange},
    styles::{Style, StyleKind, TablePart, TableStyleParts},
};
use std::sync::Arc;

fn ruby(props: CharProps) -> InlineObject {
    InlineObject::Ruby {
        base: "東京".into(),
        ruby: "とうきょう".into(),
        align: RubyAlign::Center,
        size: 6.,
        raise: 10.,
        base_size: 12.,
        lang: "ja-JP".into(),
        props: Box::new(props),
    }
}

fn history(rev: u32, before: CharProps) -> CharProps {
    CharProps { fmt_change: PropChange::boxed(rev, before), bold: Some(true), ..Default::default() }
}

fn annotation_part(doc: &mut Document, kind: PartKind, objects: impl IntoIterator<Item = InlineObject>) -> u32 {
    let mut p = Paragraph::new();
    for object in objects {
        p.insert_object(p.len(), object, &CharProps::default()).unwrap();
    }
    doc.add_part(kind, vec![para_block(p)])
}

fn part_ruby(doc: &Document, part: u32, index: usize) -> &CharProps {
    match &doc.parts[&part].blocks[0].as_para().unwrap().objects[index] {
        InlineObject::Ruby { props, .. } => props,
        other => panic!("expected a ruby object, got {other:?}"),
    }
}

fn revision(doc: &mut Document, kind: RevisionKind, author: &str) -> u32 {
    let index = u32::try_from(doc.revisions.len()).unwrap();
    doc.revisions.push(Revision::new(kind, author, "2026-12-05T12:00:00Z"));
    index
}

fn redline(doc: &mut Document) {
    let insertion = revision(doc, RevisionKind::Insert, "Editor");
    let deletion = revision(doc, RevisionKind::Delete, "Editor");
    let main = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    main.insert_text(main.len(), "revised", &CharProps { ins: Some(insertion), ..Default::default() }).unwrap();
    main.insert_text(main.len(), "previous", &CharProps { del: Some(deletion), ..Default::default() }).unwrap();
}

#[test]
fn a_header_ruby_keeps_its_revision_when_compare_is_resolved() {
    let mut doc = Document::from_text("Morning announcement.");
    for _ in 0..4 {
        revision(&mut doc, RevisionKind::Delete, "Unused");
    }
    let ruby_id = revision(&mut doc, RevisionKind::Format, "Header reviewer");
    let header = annotation_part(&mut doc, PartKind::Header, [ruby(history(ruby_id, CharProps::default()))]);
    doc.last_section.headers.default = Some(header);
    let mut compare = Session::new(doc);
    run(&mut compare, "review.compare", json!({"text":"Afternoon announcement.","author":"Jo"}));
    for (op, expected) in [("review.acceptAll", "Afternoon announcement."), ("review.rejectAll", "Morning announcement.")] {
        let mut s = Session::new(compare.doc.clone());
        call(&mut s, op);
        assert_eq!(body(&s), expected);
        assert_eq!(s.doc.revisions.len(), 1);
        let author = &s.doc.revisions[part_ruby(&s.doc, header, 0).fmt_change.as_ref().unwrap().edit.revision as usize];
        assert_eq!(
            (author.kind, author.author.as_str(), author.timing.local.as_str()),
            (RevisionKind::Format, "Header reviewer", "2026-12-05T12:00:00Z")
        );
    }
}

#[test]
fn shared_references_in_footnote_control_header_footer_text_box_and_comment_are_compacted() {
    let mut d = Document::from_text("");
    revision(&mut d, RevisionKind::Format, "Unused before");
    let object = revision(&mut d, RevisionKind::Format, "Object editor");
    revision(&mut d, RevisionKind::Insert, "Unused middle");
    let control = revision(&mut d, RevisionKind::Format, "Control editor");
    redline(&mut d);
    let annotation = || ruby(history(object, CharProps::default()));
    let footer = annotation_part(&mut d, PartKind::Footer, [annotation()]);
    d.last_section.footers.default = Some(footer);
    let mut wrapper = ContentControl::new(ControlKind::RichText);
    wrapper.run_props = Some(history(control, CharProps::default()));
    let note = annotation_part(&mut d, PartKind::Footnote, [InlineObject::ControlStart { control: Box::new(wrapper) }, InlineObject::ControlEnd]);
    let box_id = annotation_part(&mut d, PartKind::TextBox, [annotation()]);
    let comment = annotation_part(&mut d, PartKind::Comment, [ruby(history(control, CharProps::default()))]);
    d.comments.insert(3, Comment { author: "Jo".into(), part: comment, ..Default::default() });
    let main = d.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    for item in [
        InlineObject::NoteRef { kind: NoteKind::Footnote, id: note, custom: String::new() },
        InlineObject::Shape {
            kind: ShapeKind::Rectangle,
            w: 60.,
            h: 40.,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            float: Default::default(),
            story: Some(box_id),
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        },
        InlineObject::CommentStart { id: 3 },
        InlineObject::CommentEnd { id: 3 },
    ] {
        main.insert_object(main.len(), item, &CharProps::default()).unwrap();
    }

    for (op, expected) in [("review.acceptAll", "revised"), ("review.rejectAll", "previous")] {
        let mut s = Session::new(d.clone());
        call(&mut s, op);
        assert_eq!(body(&s), expected);
        let InlineObject::ControlStart { control } = &s.doc.parts[&note].blocks[0].as_para().unwrap().objects[0] else { panic!("control") };
        let index = control.run_props.as_ref().unwrap().fmt_change.as_ref().unwrap().edit.revision;
        assert_eq!(index, part_ruby(&s.doc, comment, 0).fmt_change.as_ref().unwrap().edit.revision);
        assert_eq!(s.doc.revisions[index as usize].author, "Control editor");
        let formatting = part_ruby(&s.doc, footer, 0).fmt_change.as_ref().unwrap().edit.revision;
        assert_eq!(formatting, part_ruby(&s.doc, box_id, 0).fmt_change.as_ref().unwrap().edit.revision);
        assert_eq!(s.doc.revisions[formatting as usize].author, "Object editor");
        assert_eq!(s.doc.revisions.len(), 2);
        let once = s.doc.clone();
        call(&mut s, op);
        assert_eq!(s.doc, once);
    }
}

#[test]
fn no_remaining_references_clears_the_table_and_shares_unchanged_blocks() {
    let mut doc = Document::from_text("Original \nStable");
    redline(&mut doc);
    let format = revision(&mut doc, RevisionKind::Insert, "Header");
    let properties = CharProps { ins: Some(format), ..Default::default() };
    let header = doc.add_part(PartKind::Header, vec![para_block(Paragraph::with_text("Heading", properties))]);
    doc.last_section.headers.default = Some(header);
    let stable = doc.body[1].clone();
    for (op, expected, head) in [("review.acceptAll", "Original revised\nStable", "Heading"), ("review.rejectAll", "Original previous\nStable", "")] {
        let mut s = Session::new(doc.clone());
        call(&mut s, op);
        assert_eq!(body(&s), expected);
        assert_eq!(s.doc.plain_text(StoryRef::part(header)), head);
        assert!(s.doc.revisions.is_empty());
        assert!(Arc::ptr_eq(&s.doc.body[1], &stable));
    }
}

#[test]
fn invalid_history_links_discard_buried_references_to_a_fixed_point() {
    for keep_valid in [false, true] {
        let mut doc = Document::from_text("");
        let buried = revision(&mut doc, RevisionKind::Format, "Buried record");
        let outer = revision(&mut doc, RevisionKind::Format, "First retained");
        let footer = revision(&mut doc, RevisionKind::Format, "Second retained");
        let invalid = history(u32::MAX, history(buried, CharProps::default()));
        let header =
            annotation_part(&mut doc, PartKind::Header, [ruby(invalid.clone()), ruby(if keep_valid { history(outer, invalid) } else { invalid })]);
        doc.last_section.headers.default = Some(header);
        if keep_valid {
            let id = annotation_part(&mut doc, PartKind::Footer, [ruby(history(footer, CharProps::default()))]);
            doc.last_section.footers.default = Some(id);
        }
        redline(&mut doc);
        for command in ["review.acceptAll", "review.rejectAll"] {
            let mut s = Session::new(doc.clone());
            call(&mut s, command);
            assert!(part_ruby(&s.doc, header, 0).fmt_change.is_none());
            if keep_valid {
                let retained = part_ruby(&s.doc, header, 1).fmt_change.as_ref().unwrap();
                assert_eq!(retained.edit.revision, 0);
                assert!(retained.edit.previous.fmt_change.is_none());
                let authors: Vec<_> = s.doc.revisions.iter().map(|r| r.author.as_str()).collect();
                assert_eq!(authors, ["First retained", "Second retained"]);
            } else {
                assert!(s.doc.revisions.is_empty());
                assert!(part_ruby(&s.doc, header, 1).fmt_change.is_none());
            }
            let once = s.doc.clone();
            call(&mut s, command);
            assert_eq!(s.doc, once);
        }
    }
}

#[test]
fn table_adoption_remaps_merge_history_and_rejects_invalid_indices() {
    let mut recipient = Document::from_text("Local");
    revision(&mut recipient, RevisionKind::Delete, "Here");
    let mut source = Document::from_text("Origin");
    let valid = revision(&mut source, RevisionKind::Format, "Remote");
    let mut grid = Table::new(2, 1, 155.);
    for (row, index) in [(0, 572), (1, valid)] {
        grid.rows[row].cells[0].props.merge_change = Some(CellMergeChange::new(index, None, Some(MergeMark::Continue)));
    }
    source.insert_block(StoryRef::Body, &Path::top(0), Block::Grid(grid)).unwrap();
    let frag = recipient.adopt(source);
    let Some(Block::Grid(grid)) = frag.blocks.first() else { panic!("adopted table") };
    assert!(grid.rows[0].cells[0].props.merge_change.is_none());
    let merge = grid.rows[1].cells[0].props.merge_change.unwrap();
    assert_eq!(merge.previous(), Some(MergeMark::Continue));
    assert_eq!(recipient.revisions[merge.rev as usize].author, "Remote");
}

#[test]
fn deep_table_history_survives_even_when_structure_resolution_has_reached_its_depth_limit() {
    let mut doc = Document::from_text("Primary\nTail");
    revision(&mut doc, RevisionKind::Insert, "Unused");
    let change = revision(&mut doc, RevisionKind::Format, "Active");
    let previous = revision(&mut doc, RevisionKind::Format, "Previous");
    let merge = |rev| Some(CellMergeChange::new(rev, None, Some(MergeMark::Continue)));
    let mut grid = Table::new(1, 1, 90.);
    let core = &mut grid.rows[0].cells[0];
    core.props.merge_change = merge(change);
    core.props.fmt_change = PropChange::boxed(change, CellProps { merge_change: merge(previous), ..Default::default() });
    for _ in 0..20 {
        let mut outer = Table::new(1, 1, 90.);
        outer.rows[0].cells[0].blocks.insert(0, Arc::new(Block::Grid(grid)));
        grid = outer;
    }
    doc.body.insert(1, Arc::new(Block::Grid(grid)));
    let mut s = Session::new(doc);
    call(&mut s, "review.acceptAll");
    let mut grid = s.doc.body[1].as_table().unwrap();
    while let Some(child) = grid.rows[0].cells[0].blocks[0].as_table() {
        grid = child;
    }
    let props = &grid.rows[0].cells[0].props;
    for (index, author) in
        [(props.merge_change.unwrap().rev, "Active"), (props.fmt_change.as_ref().unwrap().edit.previous.merge_change.unwrap().rev, "Previous")]
    {
        assert_eq!(s.doc.revisions[index as usize].author, author);
    }
}

#[test]
fn emptying_tracked_cell_content_preserves_the_table_and_its_paragraphs() {
    for delete in [true, false] {
        let mut d = Document::new();
        let mut grid = Table::new(1, 2, 170.);
        let kind = if delete { RevisionKind::Delete } else { RevisionKind::Insert };
        let record = revision(&mut d, kind, "Jo");
        for (i, text) in ["Letters", ""].into_iter().enumerate() {
            let mut props = CharProps::default();
            if delete {
                props.del = Some(record)
            } else {
                props.ins = Some(record)
            }
            grid.rows[0].cells[i].blocks = vec![para_block(Paragraph::with_text(text, props))];
        }
        d.body.insert(0, Arc::new(Block::Grid(grid)));
        let saved = crate::io::save_bytes("grid.docx", &d).unwrap();
        let opened = crate::io::open_bytes("grid.docx", &saved).unwrap();
        for (doc, range) in [(&d, "all"), (&d, "body"), (&d, "cells"), (&opened, "all")] {
            let mut s = Session::new(doc.clone());
            if range == "body" {
                call(&mut s, "select.all");
            }
            if range == "cells" {
                let point = |n| Pos::new(StoryRef::Body, Path(vec![0, 0, n, 0]), 0);
                choose(&mut s, point(0), point(1));
            }
            call(
                &mut s,
                match (delete, range) {
                    (true, "all") => "review.acceptAll",
                    (false, "all") => "review.rejectAll",
                    (true, _) => "review.accept",
                    (false, _) => "review.reject",
                },
            );
            let table = s.doc.body[0].as_table().unwrap();
            assert_eq!(table.rows.len(), 1);
            assert_eq!(table.rows[0].cells.len(), 2);
            assert!(table.rows[0].cells.iter().all(|cell| cell.blocks.len() == 1 && cell.blocks[0].as_para().is_some_and(Paragraph::is_empty)));
            if range == "all" {
                assert_eq!(call(&mut s, "review.changes"), json!([]));
            }
        }
    }
}

#[test]
fn document_history_includes_table_style_paragraphs_and_glossary_runs() {
    let mut doc = Document::from_text("Main");
    revision(&mut doc, RevisionKind::Insert, "Removed");
    let style_rev = revision(&mut doc, RevisionKind::Format, "Table style");
    let building_rev = revision(&mut doc, RevisionKind::Delete, "Quick part");
    let mut parts = TableStyleParts::default();
    parts
        .region_paragraphs
        .insert(TablePart::FirstRow, ParaProps { fmt_change: PropChange::boxed(style_rev, ParaProps::default()), ..Default::default() });
    Arc::make_mut(&mut doc.styles).styles.push(Style {
        id: "CustomTable".into(),
        name: "Custom table".into(),
        kind: StyleKind::Table,
        table: Some(parts),
        ..Default::default()
    });
    let mut piece = Paragraph::with_text("Snippet", CharProps::default());
    piece.runs[0].props.del = Some(building_rev);
    doc.glossary.push(BuildingBlock { blocks: vec![para_block(piece)], ..Default::default() });
    let mut s = Session::new(doc);
    call(&mut s, "review.acceptAll");
    assert_eq!(s.doc.revisions.iter().map(|r| r.author.as_str()).collect::<Vec<_>>(), ["Table style", "Quick part"]);
    let regional = &s.doc.styles.get("CustomTable").unwrap().table.as_ref().unwrap().region_paragraphs[&TablePart::FirstRow];
    assert_eq!(regional.fmt_change.as_ref().unwrap().edit.revision, 0);
    assert_eq!(s.doc.glossary[0].blocks[0].as_para().unwrap().runs[0].props.del, Some(1));
}

#[test]
fn alternating_unicode_revisions_remove_ranges_and_keep_inline_objects_aligned() {
    let mut doc = Document::from_text("Start ");
    let deletion = revision(&mut doc, RevisionKind::Delete, "Editor");
    let paragraph = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    for i in 0..4096 {
        paragraph.text.push(if i % 2 == 0 { 'é' } else { '猫' });
        paragraph.runs.push(Run::new(if i % 2 == 0 { 2 } else { 3 }, CharProps { del: (i % 2 == 0).then_some(deletion), ..Default::default() }));
    }
    let last = paragraph.len();
    paragraph.insert_object(last, InlineObject::CommentEnd { id: 42 }, &CharProps::default()).unwrap();
    let mut s = Session::new(doc);
    caret(&mut s, Pos::body(0, last));
    call(&mut s, "review.acceptAll");
    let output = para(&s, StoryRef::Body);
    assert_eq!(output.plain_text(), format!("Start {}", "猫".repeat(2048)));
    assert_eq!(s.sel.drag.end.off, last - 4096);
    assert!(matches!(output.object_at(last - 4096), Some(InlineObject::CommentEnd { id: 42 })));
    assert!(s.doc.revisions.is_empty());
}
