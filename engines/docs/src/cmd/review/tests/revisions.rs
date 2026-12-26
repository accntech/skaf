use super::*;
use skaf_docs_model::{
    Block, CharProps, Revision, RevisionKind, Rgb, Table,
    props::{Align, CellMergeChange, CellProps, MergeMark, PropChange, TableProps, VMerge},
};
use std::sync::Arc;

fn listing(s: &mut Session) -> Vec<Value> {
    call(s, "review.changes").as_array().unwrap().clone()
}

fn kinds(s: &mut Session) -> Vec<String> {
    listing(s).iter().map(|event| event["kind"].as_str().unwrap().to_owned()).collect()
}

fn assert_selected_bytes(s: &Session, expected: (usize, usize)) {
    let (start, end) = (&s.sel.drag.start, &s.sel.drag.end);
    assert_eq!(
        (start.min(end), start.max(end)),
        (&Pos::body(0, expected.0), &Pos::body(0, expected.1)),
        "review selected the wrong story, paragraph or byte range"
    );
}

#[test]
fn decisions_at_a_caret_extend_across_comment_anchors() {
    for command in ["review.accept", "review.reject"] {
        let mut s = editor("");
        track(&mut s, true);
        type_text(&mut s, "Blue sky cleared");
        select(&mut s, StoryRef::Body, 3, 9);
        run(&mut s, "review.newComment", json!({"text":"blue"}));
        assert!(para(&s, StoryRef::Body).runs.len() > 3);
        caret(&mut s, Pos::body(0, 1));
        call(&mut s, command);
        assert!(para(&s, StoryRef::Body).runs.iter().all(|run| run.props.ins.is_none()));
        assert_eq!(body(&s), if command == "review.accept" { "Blue sky cleared" } else { "" });
    }
}

fn with_edits() -> Session {
    let mut s = editor("A green kite.");
    track(&mut s, true);
    caret(&mut s, Pos::body(0, 0));
    type_text(&mut s, "Look ");
    find(&mut s, "green ");
    call(&mut s, "text.delete");
    call(&mut s, "caret.docEnd");
    type_text(&mut s, " Again");
    s
}

#[test]
fn navigation_wraps_and_accept_next_advances_to_the_remaining_change() {
    for (cmd, args, expected_select, keep_first) in [
        ("review.accept", json!({}), false, true),
        ("review.reject", json!({}), false, false),
        ("review.accept", json!({"next":true}), true, true),
        ("review.reject", json!({"next":true}), true, false),
        ("review.acceptAndNext", Value::Null, true, true),
        ("review.rejectAndNext", Value::Null, true, false),
    ] {
        let mut s = with_edits();
        assert_eq!(kinds(&mut s), ["insert", "delete", "insert"]);
        call(&mut s, "caret.docStart");
        run(&mut s, cmd, args);
        let list = listing(&mut s);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["kind"], "delete");
        assert_eq!(body(&s).starts_with("Look "), keep_first);
        let expect = if expected_select {
            (list[0]["start"]["off"].as_u64().unwrap() as usize, list[0]["end"]["off"].as_u64().unwrap() as usize)
        } else {
            (0, 0)
        };
        assert_selected_bytes(&s, expect);
    }

    let mut s = with_edits();
    caret(&mut s, Pos::body(0, 6));
    let before = listing(&mut s);
    run(&mut s, "review.accept", json!({"next":true}));
    assert_eq!(listing(&mut s), before);
    assert_selected_bytes(&s, (7, 13));
    call(&mut s, "caret.docEnd");
    call(&mut s, "review.nextChange");
    assert_selected_bytes(&s, (0, 5));
    call(&mut s, "review.previousChange");
    assert_eq!(s.sel.drag.end.off, before[2]["end"]["off"].as_u64().unwrap() as usize);
}

#[test]
fn next_can_target_formatting_at_the_vacated_insertion_point() {
    let mut s = editor("Lead\n\nTail");
    track(&mut s, true);
    caret(&mut s, Pos::body(1, 0));
    run(&mut s, "para.align", json!({"value":"center"}));
    type_text(&mut s, "x");
    call(&mut s, "caret.docEnd");
    type_text(&mut s, "!");
    assert_eq!(kinds(&mut s), ["format", "insert", "insert"]);
    caret(&mut s, Pos::body(1, 1));
    run(&mut s, "review.reject", json!({"next":true}));
    assert_eq!(kinds(&mut s), ["format", "insert"]);
    assert_eq!(s.sel, Selection::caret(Pos::body(1, 0)));
}

#[test]
fn resolve_all_toggles_tracking_only_when_requested_and_undo_restores_both() {
    for op in ["review.acceptAll", "review.rejectAll"] {
        for stop in [true, false] {
            let mut s = with_edits();
            let original = s.doc.clone();
            run(&mut s, op, json!({"stopTracking":stop}));
            assert!(listing(&mut s).is_empty());
            assert_eq!(s.doc.settings.track_changes, !stop);
            call(&mut s, "edit.undo");
            assert_eq!(s.doc, original);
        }
    }
}

#[test]
fn doubly_marked_text_uses_insertion_semantics_only_for_selection_accept() {
    let mut s = editor("North\nTest\nSouth");
    s.doc.revisions.extend([Revision::new(RevisionKind::Insert, "Jo", ""), Revision::new(RevisionKind::Delete, "Kim", "")]);
    let para = s.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
    para.runs[0].props.ins = Some(0);
    para.runs[0].props.del = Some(1);
    para.mark.ins = Some(0);
    para.mark.del = Some(1);
    let doc = s.doc.clone();
    for remaining in [1, 0] {
        assert_eq!(listing(&mut s)[0]["kind"], "insert");
        call(&mut s, "review.nextChange");
        call(&mut s, "review.accept");
        assert_eq!(body(&s), "North\nTest\nSouth");
        assert_eq!(listing(&mut s).len(), remaining);
    }
    for command in ["review.acceptAll", "review.rejectAll"] {
        let mut s = Session::new(doc.clone());
        call(&mut s, command);
        assert_eq!(body(&s), "North\nSouth");
    }
}

fn format_fixture() -> Session {
    let mut s = editor("Signs need paint");
    find(&mut s, "paint");
    call(&mut s, "format.italic");
    assert!(kinds(&mut s).is_empty());
    track(&mut s, true);
    find(&mut s, "need");
    call(&mut s, "format.bold");
    run(&mut s, "format.size", json!({"size":14}));
    call(&mut s, "para.alignCenter");
    s
}

#[test]
fn formatting_records_the_original_and_can_resolve_text_separately() {
    let mut s = format_fixture();
    let prop = para(&s, StoryRef::Body).props_of_char(6);
    let old = prop.fmt_change.as_ref().unwrap();
    assert_eq!((old.edit.previous.bold, old.edit.previous.size), (None, None));
    let record = &s.doc.revisions[old.edit.revision as usize];
    assert_eq!((record.kind, record.author.as_str()), (RevisionKind::Format, "Jo"));
    let p = para(&s, StoryRef::Body);
    assert!(p.props_of_char(0).fmt_change.is_none() && p.props_of_char(12).fmt_change.is_none());
    assert_eq!(p.props.fmt_change.as_ref().unwrap().edit.previous.align, None);
    assert_eq!(
        listing(&mut s).iter().map(|c| c["description"].as_str().unwrap()).collect::<Vec<_>>(),
        ["Formatted: Align: center", "Formatted: Bold, Bold cs, Size: 14, Size cs: 14"]
    );

    call(&mut s, "review.rejectAll");
    let p = para(&s, StoryRef::Body);
    assert_eq!(p.props.align, None);
    assert_eq!(p.props_of_char(6).size, None);
    assert_eq!(p.props_of_char(12).italic, Some(true));
    assert!(listing(&mut s).is_empty());
    call(&mut s, "edit.undo");
    caret(&mut s, Pos::body(0, 8));
    call(&mut s, "review.accept");
    let p = para(&s, StoryRef::Body);
    assert_eq!(p.props_of_char(6).bold, Some(true));
    assert!(p.props_of_char(6).fmt_change.is_none());
    assert_eq!(kinds(&mut s), ["format"]);
    call(&mut s, "review.acceptAll");
    assert_eq!(para(&s, StoryRef::Body).props.align, Some(Align::Center));
    assert!(kinds(&mut s).is_empty());
}

#[test]
fn explicit_defaults_and_inspector_clear_do_not_erase_revision_history() {
    let mut s = format_fixture();
    run(&mut s, "format.set", json!({"props":{"bold":false}}));
    run(&mut s, "format.size", json!({"size":11}));
    assert!(para(&s, StoryRef::Body).props_of_char(6).fmt_change.is_some());
    for (level, character) in [("paragraphFormatting", false), ("characterFormatting", true)] {
        let mut s = format_fixture();
        track(&mut s, false);
        run(&mut s, "styles.inspectorClear", json!({"level":level}));
        let p = para(&s, StoryRef::Body);
        assert!(if character { p.props_of_char(6).fmt_change.is_some() } else { p.props.fmt_change.is_some() });
    }
}

struct Clock;
impl Drop for Clock {
    fn drop(&mut self) {
        crate::cmd::TEST_NOW.with(|clock| clock.set(None));
        crate::cmd::TEST_ZONE.with(|zone| zone.set(None));
    }
}

fn round_trip(doc: &Document, name: &str) -> Document {
    let output = crate::io::save_bytes(name, doc).unwrap();
    crate::io::open_bytes(name, &output).unwrap()
}

#[test]
fn utc_distinguishes_edits_during_the_repeated_local_hour() {
    let _clock = Clock;
    crate::cmd::TEST_ZONE.with(|zone| zone.set(Some(crate::io_ext::tests::new_york)));
    let mut s = editor("Log.");
    track(&mut s, true);
    call(&mut s, "caret.docEnd");
    for (when, word) in [(1_793_511_000, " Alpha"), (1_793_514_600, " Beta")] {
        crate::cmd::TEST_NOW.with(|clock| clock.set(Some(when)));
        type_text(&mut s, word);
    }
    let expected = ["2026-11-01T05:30:00Z", "2026-11-01T06:30:00Z"];
    let original = s.doc.clone();
    let commands = listing(&mut s);
    assert_eq!(commands.iter().map(|entry| entry["date"].as_str().unwrap()).collect::<Vec<_>>(), expected);
    assert_eq!(commands.iter().map(|entry| entry["start"]["off"].as_u64().unwrap()).collect::<Vec<_>>(), [4, 10]);
    for filename in ["log.docx", "log.xml"] {
        let doc = round_trip(&s.doc, filename);
        for saved in [&doc, &round_trip(&doc, filename)] {
            assert_eq!(saved.revisions.iter().map(|r| r.timing.local.as_str()).collect::<Vec<_>>(), ["2026-11-01T01:30:00Z"; 2]);
            assert_eq!(saved.revisions.iter().map(Revision::instant).collect::<Vec<_>>(), expected);
        }
        let mut opened = Session::new(doc);
        assert_eq!(listing(&mut opened), commands);
        caret(&mut opened, Pos::body(0, 12));
        call(&mut opened, "review.reject");
        assert_eq!(body(&opened), "Log. Alpha");
        assert_eq!(listing(&mut opened).len(), 1);
    }
    assert_eq!(s.doc, original);
    caret(&mut s, Pos::body(0, 12));
    call(&mut s, "review.reject");
    assert_eq!(body(&s), "Log. Alpha");
}

#[test]
fn serialized_date_preserves_utc_and_legacy_local_data_across_formats() {
    let _clock = Clock;
    crate::cmd::TEST_ZONE.with(|z| z.set(Some(|_| 28_800)));
    crate::cmd::TEST_NOW.with(|t| t.set(Some(1_794_818_004)));
    let mut s = editor("Entry.");
    track(&mut s, true);
    call(&mut s, "caret.docEnd");
    type_text(&mut s, " Pending");
    let instant = "2026-11-16T08:33:24Z";
    for (file, expected) in
        [("entry.odt", instant), ("entry.fodt", instant), ("entry.docx", "2026-11-16T16:33:24Z"), ("entry.xml", "2026-11-16T16:33:24Z")]
    {
        let reopened = round_trip(&s.doc, file);
        let [record] = reopened.revisions.as_slice() else { panic!("expected one revision") };
        assert_eq!((record.timing.local.as_str(), record.instant()), (expected, instant));
    }
    for known in [true, false] {
        let mut doc = Document::from_text("Imported");
        doc.revisions.push({
            let (value_date_utc, mut revision) = (known.then(|| instant.into()), Revision::new(RevisionKind::Insert, "Jo", instant));
            revision.timing.utc = value_date_utc;
            revision
        });
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.ins = Some(0);
        for file in ["preserve.docx", "preserve.xml"] {
            let once = round_trip(&doc, file);
            let twice = round_trip(&once, file);
            assert_eq!(once.revisions, doc.revisions);
            assert_eq!(twice.revisions, doc.revisions);
        }
    }
}

#[test]
fn rtf_decisions_round_trip_over_doubly_marked_text() {
    let source = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\revtbl{Unknown;}{Jo;}{Kim;}}
\pard Plan: {\revised\revauth1 insert }remain{\deleted\revauthdel2{} removed}{\revised\revauth1\deleted\revauthdel2{} both}.\par}";
    let first = skaf_docs_formats::rtf::import(source).unwrap();
    let second = round_trip(&first, "memos.rtf");
    for doc in [first, second] {
        for (command, output) in [("review.acceptAll", "Plan: insert remain."), ("review.rejectAll", "Plan: remain removed.")] {
            let mut s = Session::new(doc.clone());
            assert!(!listing(&mut s).is_empty());
            call(&mut s, command);
            assert_eq!(body(&s).trim_end(), output);
            assert!(listing(&mut s).is_empty());
        }
    }
}

fn with_table(mut doc: Document, grid: Table) -> Session {
    doc.body.insert(1, Arc::new(Block::Grid(grid)));
    Session::new(doc)
}

fn grid(s: &Session) -> &Table {
    s.doc.body.iter().find_map(|block| block.as_table()).unwrap()
}

fn changed_merge(after: Option<MergeMark>, id: u32) -> Option<CellMergeChange> {
    Some(CellMergeChange::new(id, after, Some(MergeMark::Continue)))
}

#[test]
fn listing_merge_and_split_records_and_resolving_them_preserves_geometry() {
    for accept in [true, false] {
        let mut doc = Document::from_text("Open\nClose");
        doc.revisions.extend([Revision::new(RevisionKind::Insert, "Ty", ""), Revision::new(RevisionKind::Format, "Jo", "2020-03-01T12:00:00Z")]);
        doc.format_range(&Pos::body(0, 0), &Pos::body(0, 4), &|p| p.ins = Some(0)).unwrap();
        let mut table = Table::new(2, 2, 260.);
        table.rows[0].cells[1].props.vmerge = VMerge::Restart;
        table.rows[1].cells[1].props.vmerge = VMerge::Continue;
        table.rows[1].cells[0].props.merge_change = changed_merge(Some(MergeMark::Continue), 1);
        table.rows[1].cells[1].props.merge_change = changed_merge(None, 1);
        let mut s = with_table(doc, table);
        let edits = listing(&mut s);
        let list: Vec<_> = edits
            .iter()
            .filter(|item| item["kind"].as_str().is_some_and(|kind| kind.starts_with("cell")))
            .map(|j| (j["kind"].as_str().unwrap(), j["description"].as_str().unwrap(), j["author"].as_str().unwrap()))
            .collect();
        assert_eq!(list, [("cellMerge", "Merged cells", "Jo"), ("cellSplit", "Split cells", "Jo")]);
        let one = if accept { "review.accept" } else { "review.reject" };
        choose(&mut s, Pos::body(0, 0), Pos::body(0, 4));
        call(&mut s, one);
        for cell in &grid(&s).rows[1].cells {
            let index = cell.props.merge_change.unwrap().rev;
            assert_eq!(s.doc.revisions[index as usize].author, "Jo");
        }
        caret(&mut s, Pos::new(StoryRef::Body, Path(vec![1, 1, 1, 0]), 0));
        call(&mut s, one);
        assert!(grid(&s).rows[1].cells[1].props.merge_change.is_none());
        assert!(grid(&s).rows[1].cells[0].props.merge_change.is_some());
        call(&mut s, if accept { "review.acceptAll" } else { "review.rejectAll" });
        assert!(listing(&mut s).is_empty() && s.doc.revisions.is_empty());
        let merger: Vec<_> = grid(&s).rows.iter().flat_map(|row| row.cells.iter().map(|cell| cell.props.vmerge)).collect();
        assert_eq!(merger, [VMerge::None, VMerge::Restart, VMerge::None, VMerge::Continue]);
    }
}

fn concurrent_cell_edits() -> Session {
    let mut doc = Document::from_text("Before\nAfter");
    for (kind, who) in [(RevisionKind::Insert, "Ty"), (RevisionKind::Format, "Jo"), (RevisionKind::Format, "Kim")] {
        doc.revisions.push(Revision::new(kind, who, ""));
    }
    let mut table = Table::new(1, 2, 180.);
    let cell = &mut table.rows[0].cells[0];
    cell.props.fmt_change = PropChange::boxed(2, CellProps::default());
    cell.props.merge_change = changed_merge(None, 1);
    cell.blocks[0] = Arc::new(Block::Text(Paragraph::with_text("New", CharProps { ins: Some(0), ..Default::default() })));
    let cell = &mut table.rows[0].cells[1];
    cell.props.merge_change = changed_merge(Some(MergeMark::Continue), 1);
    cell.blocks.insert(0, Arc::new(Block::Grid(Table::new(1, 1, 50.))));
    with_table(doc, table)
}

#[test]
fn navigation_preserves_identity_of_coincident_changes_until_caret_moves() {
    for moved in [false, true] {
        let mut s = concurrent_cell_edits();
        let anchor = Pos::new(StoryRef::Body, Path(vec![1, 0, 0, 0]), 0);
        assert_eq!(kinds(&mut s), ["format", "cellSplit", "insert", "insert", "cellMerge"]);
        for expected in [super::super::changes::Scope::Cell, super::super::changes::Scope::Merge] {
            call(&mut s, "review.nextChange");
            assert_eq!(s.sel.drag.start, anchor);
            assert_eq!(s.review_target.as_ref().and_then(|t| t.scope), Some(expected));
        }
        if moved {
            s.set_selection(Selection::caret(Pos::body(0, 2)));
            s.set_selection(Selection::caret(anchor));
        }
        call(&mut s, "review.reject");
        let cell = &grid(&s).rows[0].cells[0];
        assert_eq!(cell.props.merge_change.is_some(), moved);
        assert!(cell.props.fmt_change.is_some());
        assert_eq!(cell.blocks[0].as_para().unwrap().text, if moved { "" } else { "New" });
        caret(&mut s, Pos::new(StoryRef::Body, Path(vec![1, 0, 1, 1]), 0));
        call(&mut s, "review.accept");
        assert!(grid(&s).rows[0].cells[1].props.merge_change.is_none());
    }

    let mut s = concurrent_cell_edits();
    find(&mut s, "Before");
    call(&mut s, "review.newComment");
    caret(&mut s, Pos::body(0, 0));
    call(&mut s, "review.nextChange");
    assert!(s.review_target.is_some());
    call(&mut s, "review.nextComment");
    assert!(s.review_target.is_none());
}

#[test]
fn table_and_cell_formatting_have_distinct_navigation_entries() {
    use super::super::changes::Scope;
    let mut doc = Document::from_text("Before\nNew");
    doc.revisions.extend([Revision::new(RevisionKind::Format, "Jo", ""), Revision::new(RevisionKind::Insert, "Kim", "")]);
    doc.format_range(&Pos::body(1, 0), &Pos::body(1, 3), &|props| props.ins = Some(1)).unwrap();
    let mut table = Table::new(1, 1, 100.);
    table.props.fmt_change = PropChange::boxed(0, TableProps::default());
    let cell = &mut table.rows[0].cells[0];
    cell.props.fmt_change = PropChange::boxed(0, CellProps::default());
    cell.props.shading = Some(Rgb(29, 38, 42));
    let mut s = with_table(doc, table);
    for (path, scope) in [(Path(vec![1, 0, 0, 0]), Some(Scope::Table)), (Path(vec![1, 0, 0, 0]), Some(Scope::Cell)), (Path::top(2), None)] {
        call(&mut s, "review.nextChange");
        assert_eq!(s.sel.drag.start.path, path);
        assert_eq!(s.review_target.as_ref().and_then(|selection| selection.scope), scope);
    }
    s.doc.table_mut(StoryRef::Body, &Path::top(1)).unwrap().props.fmt_change = None;
    let cell = s.doc.para_mut(StoryRef::Body, &Path(vec![1, 0, 0, 0])).unwrap();
    cell.insert_text(
        0,
        "Paint",
        &CharProps { shading: Some(Rgb(29, 38, 42)), fmt_change: PropChange::boxed(0, CharProps::default()), ..Default::default() },
    )
    .unwrap();
    let changes = kinds(&mut s);
    assert_eq!(changes.iter().filter(|kind| *kind == "format").count(), 2);
    assert!(changes.iter().any(|kind| kind == "insert"));
}

#[test]
fn a_navigated_final_section_can_be_accepted_or_rejected_alone() {
    use skaf_docs_model::SectionProps;
    for accept in [true, false] {
        let mut s = editor("Page contents");
        s.doc.revisions.push(Revision::new(RevisionKind::Format, "Jo", ""));
        let narrow = SectionProps::default();
        s.doc.last_section = narrow.clone();
        s.doc.last_section.page_w += 150.0;
        let wider = s.doc.last_section.page_w;
        s.doc.last_section.fmt_change = PropChange::boxed(0, narrow.clone());
        assert_eq!(kinds(&mut s), ["format"]);
        call(&mut s, "review.nextChange");
        assert_eq!(s.sel, Selection::caret(s.doc.end_of(StoryRef::Body)));
        call(&mut s, if accept { "review.accept" } else { "review.reject" });
        assert!(kinds(&mut s).is_empty());
        assert_eq!(s.doc.last_section.page_w, if accept { wider } else { narrow.page_w });
    }
}
