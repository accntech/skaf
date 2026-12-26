//! Observable revision ranges, table deletion, and protected content editing.
use crate::{Selection, Session};
use serde_json::{Value, json};
use skaf_docs_model::{
    Blocks, CharProps, Document, InlineObject, Paragraph, Path, Pos, Revision, RevisionKind, StoryRef, Table, para::OBJ, para_block,
    props::PropChange,
};

fn synthetic(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

fn execute(file: &mut Session, command: &str, parameters: Value) -> Value {
    file.run(command, &parameters).unwrap_or_else(|error| panic!("{command} failed: {error}"))
}

fn invoke(file: &mut Session, command: &str) {
    execute(file, command, json!({}));
}

fn tracking(file: &mut Session) {
    execute(file, "review.trackChanges", json!({"value":true}));
}

fn write(file: &mut Session, text: &str) {
    execute(file, "text.insert", json!({"text":text}));
}

fn selection(file: &mut Session, left: Pos, right: Pos) {
    file.sel = Selection::new(left, right);
}

fn paragraph(file: &Session) -> &Paragraph {
    file.doc.para_at(&Pos::body(0, 0)).unwrap()
}

fn shown(file: &Session) -> String {
    let p = paragraph(file);
    p.run_ranges().filter_map(|(range, props)| props.del.is_none().then_some(&p.text[range])).collect::<String>().replace(OBJ, "")
}

fn inspect(file: &mut Session) -> Value {
    let p = paragraph(file);
    let expected = json!({"paragraph":p,"resolved":file.doc.styles.resolve_para(&p.props)});
    let mut actual = execute(file, "document.paragraph", json!({"path":[0]}));
    let spans = actual.as_object_mut().unwrap().remove("revisionSpans");
    assert_eq!(actual, expected);
    if let Some(spans) = spans {
        actual["revisionSpans"] = spans;
    }
    actual
}

fn roundtrip(doc: &Document) -> Document {
    let compressed = skaf_docs_docx::write(doc).unwrap();
    skaf_docs_docx::read(&compressed).unwrap()
}

#[test]
fn joining_a_revised_break_leaves_the_next_paragraph_marks_revision_intact() {
    for (added, resolve) in [(true, "review.reject"), (false, "review.accept")] {
        for also_formatted in [false, true] {
            let mut file = synthetic("");
            let mut preceding = Paragraph::with_text("red", CharProps::default());
            let rev = crate::cmd::new_revision(&mut file, if added { RevisionKind::Insert } else { RevisionKind::Delete });
            if added {
                preceding.mark.ins = Some(rev);
            } else {
                preceding.mark.del = Some(rev);
            }
            if also_formatted {
                preceding.mark.bold = Some(true);
                preceding.mark.fmt_change = PropChange::boxed(crate::cmd::new_revision(&mut file, RevisionKind::Format), CharProps::default());
            }
            file.author = "Jules".into();
            let retained = crate::cmd::new_revision(&mut file, RevisionKind::Format);
            let following = if also_formatted { "blue" } else { "" };
            let mut next = Paragraph::with_text(following, CharProps::default());
            next.mark.italic = Some(true);
            next.mark.fmt_change = PropChange::boxed(retained, CharProps { italic: Some(false), ..Default::default() });
            file.doc.body = vec![para_block(preceding), para_block(next)];
            selection(&mut file, Pos::body(0, 3), Pos::body(1, 0));
            invoke(&mut file, resolve);
            let reopened = roundtrip(&file.doc);
            for doc in [&file.doc, &reopened] {
                assert_eq!(doc.body.len(), 1);
                let p = doc.body[0].as_para().unwrap();
                assert_eq!(p.text, format!("red{following}"));
                assert_eq!((p.mark.ins, p.mark.del, p.mark.italic), (None, None, Some(true)));
                assert_ne!(p.mark.bold, Some(true));
                let change = p.mark.fmt_change.as_ref().unwrap();
                assert_eq!(doc.revisions[change.edit.revision as usize].author, "Jules");
                assert_eq!(change.edit.previous.italic, Some(false));
            }
            for (command, italic) in [("review.acceptAll", true), ("review.rejectAll", false)] {
                let mut opened = Session::new(reopened.clone());
                invoke(&mut opened, command);
                assert_eq!(paragraph(&opened).mark.italic, Some(italic));
                assert!(paragraph(&opened).mark.fmt_change.is_none());
            }
        }
    }
}

#[test]
fn revision_spans_use_stored_utf8_offsets_across_fields_and_reopened_documents() {
    let (prefix, title, middle, old, new) = ("Édition ", "Quarterly report", " signed by ", "René", "Míra");
    let mut file = synthetic(&format!("{prefix}{middle}{old}."));
    file.doc.core.title = title.into();
    let field = InlineObject::Field { instr: "TITLE".into(), result: title.into(), locked: false, dirty: false, code: false, form: String::new() };
    file.doc.insert_object(&Pos::body(0, prefix.len()), field, &CharProps::default()).unwrap();
    assert!(inspect(&mut file).get("revisionSpans").is_none());
    tracking(&mut file);
    execute(&mut file, "select.text", json!({"text":old}));
    write(&mut file, new);
    let reopened = roundtrip(&file.doc);
    let start = prefix.len() + OBJ.len_utf8() + middle.len();
    let between = start + new.len();
    let end = between + old.len();
    for mut editor in [file, Session::new(reopened.clone())] {
        let state = inspect(&mut editor);
        assert_eq!(state["paragraph"]["text"], format!("{prefix}{OBJ}{middle}{new}{old}."));
        let raw = state["paragraph"]["text"].as_str().unwrap();
        assert_eq!((&raw[start..between], &raw[between..end]), (new, old));
        let p = paragraph(&editor);
        let insert = p.runs.iter().find_map(|run| run.props.ins).unwrap();
        let delete = p.runs.iter().find_map(|run| run.props.del).unwrap();
        assert_eq!(
            state["revisionSpans"],
            json!([
                {"start":start,"end":between,"ins":insert},
                {"start":between,"end":end,"del":delete},
            ])
        );
        assert_eq!(execute(&mut editor, "document.text", json!({}))["text"], format!("{prefix}{title}{middle}{new}."));
    }
    for (action, author) in [("review.acceptAll", new), ("review.rejectAll", old)] {
        let mut editor = Session::new(reopened.clone());
        invoke(&mut editor, action);
        let state = inspect(&mut editor);
        assert!(state.get("revisionSpans").is_none());
        assert_eq!(state["paragraph"]["text"], format!("{prefix}{OBJ}{middle}{author}."));
        assert_eq!(execute(&mut editor, "document.text", json!({}))["text"], format!("{prefix}{title}{middle}{author}."));
    }
}

#[test]
fn paragraph_serialization_lists_both_revision_ids_and_keeps_mark_separate() {
    let mut file = synthetic("");
    file.doc.revisions =
        [(RevisionKind::Insert, "Hana"), (RevisionKind::Delete, "Drew")].into_iter().map(|(kind, author)| Revision::new(kind, author, "")).collect();
    let mut p = Paragraph::with_text("珊", CharProps { ins: Some(0), del: Some(1), ..Default::default() });
    p.mark.del = Some(1);
    file.doc.body = vec![para_block(p)];
    let info = inspect(&mut file);
    assert_eq!(info["revisionSpans"], json!([{"start":0,"end":3,"ins":0,"del":1}]));
    assert_eq!(info["paragraph"]["mark"]["del"], 1);
}

const GRID: [&str; 4] = ["R1", "R2", "R3", "R4"];
const OPERATIONS: [(&str, [bool; 4]); 4] = [
    ("table.deleteTable", [true, true, true, true]),
    ("table.deleteRow", [true, true, false, false]),
    ("table.deleteColumn", [true, false, true, false]),
    ("table.deleteCells", [true, false, false, false]),
];

fn cell(row: u32, column: u32, offset: usize) -> Pos {
    Pos::new(StoryRef::Body, Path(vec![0, row, column, 0]), offset)
}

fn grid(file: &Session) -> Option<&Table> {
    file.doc.body.iter().find_map(|block| block.as_table())
}

fn setup_grid() -> Session {
    let mut file = synthetic("");
    execute(&mut file, "insert.table", json!({"rows":2,"cols":2}));
    for (index, text) in GRID.into_iter().enumerate() {
        file.sel = Selection::caret(cell((index / 2) as u32, (index % 2) as u32, 0));
        write(&mut file, text);
    }
    file.sel = Selection::caret(cell(0, 0, 0));
    file
}

fn grid_text(file: &Session) -> Vec<String> {
    grid(file)
        .unwrap()
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .map(|cell| cell.blocks.iter().filter_map(|block| block.as_para()).map(Paragraph::plain_text).collect::<String>())
        .collect()
}

fn marked(file: &Session) -> Vec<bool> {
    grid(file)
        .unwrap()
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .map(|cell| cell.blocks.iter().filter_map(|block| block.as_para()).all(|p| p.runs.iter().all(|run| run.props.del.is_some())))
        .collect()
}

fn wrap(file: &mut Session, begin: Pos, end: Pos, lock: Option<&str>) {
    selection(file, begin, end);
    execute(file, "developer.richText", json!({"tag":"record"}));
    if let Some(lock) = lock {
        execute(file, "developer.properties", json!({"control":"record",lock:true}));
    }
}

#[test]
fn tracked_grid_deletion_marks_the_correct_cells_and_refuses_a_repeated_delete() {
    for (command, expected) in OPERATIONS {
        let mut file = setup_grid();
        tracking(&mut file);
        invoke(&mut file, command);
        assert_eq!(grid_text(&file), GRID);
        assert_eq!(marked(&file), expected);
        file.sel = Selection::caret(cell(0, 0, 0));
        let snapshot = file.doc.clone();
        assert!(file.run(command, &json!({})).is_err());
        assert!(file.status.contains("already marked deleted"));
        assert_eq!(file.doc, snapshot);
        invoke(&mut file, "review.rejectAll");
        assert_eq!(grid_text(&file), GRID);
        assert_eq!(marked(&file), [false; 4]);
        assert!(file.doc.revisions.is_empty());
    }
}

#[test]
fn controls_locked_against_deletion_are_preserved_by_all_table_delete_commands() {
    for (op, _) in OPERATIONS {
        let mut file = setup_grid();
        wrap(&mut file, cell(0, 0, 0), cell(0, 0, 1), Some("lockDelete"));
        file.sel = Selection::caret(cell(0, 0, 0));
        let before = file.doc.clone();
        assert!(file.run(op, &json!({})).is_err());
        assert_eq!(file.doc, before);
        assert!(file.status.contains("can't be deleted"));
    }
}

#[test]
fn reject_all_restores_table_text_after_edits_by_multiple_authors() {
    for command in ["table.deleteTable", "table.deleteRow", "table.deleteColumn"] {
        let mut file = setup_grid();
        tracking(&mut file);
        let editor = file.author.clone();
        for (r, c, text) in [(0, 0, "x"), (0, 1, "y"), (1, 0, "z"), (1, 1, "q")] {
            file.sel = Selection::caret(cell(r, c, 2));
            write(&mut file, text);
            file.author = "Other editor".into();
        }
        selection(&mut file, cell(0, 0, 0), cell(0, 0, 1));
        invoke(&mut file, "text.delete");
        file.author = editor;
        file.sel = Selection::caret(cell(0, 0, 0));
        invoke(&mut file, command);
        assert!(grid(&file).is_some());
        invoke(&mut file, "review.rejectAll");
        assert_eq!(grid_text(&file), GRID);
        assert!(file.doc.revisions.is_empty());
    }
}

#[test]
fn deleting_an_empty_table_removes_its_structure_without_a_new_revision() {
    for after_resolution in [false, true] {
        let mut file = if after_resolution { setup_grid() } else { synthetic("") };
        tracking(&mut file);
        if after_resolution {
            invoke(&mut file, "table.deleteTable");
            invoke(&mut file, "review.acceptAll");
            assert!(grid(&file).is_some());
            file.sel = Selection::caret(cell(0, 0, 0));
        } else {
            execute(&mut file, "insert.table", json!({"rows":2,"cols":2}));
        }
        let count = file.doc.revisions.len();
        invoke(&mut file, "table.deleteTable");
        assert!(grid(&file).is_none());
        assert_eq!(file.doc.revisions.len(), count);
    }
}

#[test]
fn deleting_one_column_preserves_a_cell_that_also_spans_the_surviving_column() {
    for tracked in [true, false] {
        let mut file = synthetic("");
        execute(&mut file, "insert.table", json!({"rows":2,"cols":2}));
        selection(&mut file, cell(0, 0, 0), cell(0, 1, 0));
        invoke(&mut file, "table.merge");
        for (r, c, label) in [(0, 0, "Caption"), (1, 0, "Left"), (1, 1, "Right")] {
            file.sel = Selection::caret(cell(r, c, 0));
            write(&mut file, label);
        }
        if tracked {
            tracking(&mut file);
        } else {
            wrap(&mut file, cell(0, 0, 0), cell(0, 0, 2), Some("lockDelete"));
        }
        file.sel = Selection::caret(cell(1, 0, 0));
        invoke(&mut file, "table.deleteColumn");
        if tracked {
            assert_eq!(marked(&file), [false, true, false]);
        } else {
            assert_eq!(grid(&file).unwrap().grid.len(), 1);
            assert_eq!(file.doc.control_ranges(StoryRef::Body).len(), 1);
        }
        assert!(grid_text(&file)[0].contains("Caption"));
    }
}

#[test]
fn change_case_obeys_edit_locks_and_keeps_deletion_locked_controls() {
    for locked in [true, false] {
        let mut file = synthetic("sample note");
        wrap(&mut file, Pos::body(0, 0), Pos::body(0, 6), Some(if locked { "lockEdit" } else { "lockDelete" }));
        for inside in [true, false] {
            let close = if inside { OBJ.len_utf8() + 6 } else { paragraph(&file).len() };
            let open = if inside { OBJ.len_utf8() } else { 0 };
            selection(&mut file, Pos::body(0, open), Pos::body(0, close));
            let snapshot = file.doc.clone();
            let converted = file.run("format.changeCase", &json!({"mode":"upper"}));
            if locked {
                assert!(converted.is_err());
                assert_eq!(file.doc, snapshot);
            } else {
                assert!(converted.is_ok());
                assert_eq!(shown(&file), if inside { "SAMPLE note" } else { "SAMPLE NOTE" });
                assert_eq!(file.doc.control_ranges(StoryRef::Body).len(), 1);
            }
        }
    }
}

fn capitalized() -> Session {
    let mut file = synthetic("tender Notice");
    tracking(&mut file);
    invoke(&mut file, "select.all");
    execute(&mut file, "format.changeCase", json!({"mode":"upper"}));
    assert_eq!(shown(&file), "TENDER NOTICE");
    assert_eq!(file.sel.ordered().0.off, 0);
    assert_eq!(file.sel.ordered().1.off, paragraph(&file).len());
    file
}

#[test]
fn repeated_case_conversion_reads_live_revisions_and_allows_accept_or_reject() {
    let mut converted = capitalized();
    execute(&mut converted, "format.changeCase", json!({"mode":"title"}));
    assert_eq!(shown(&converted), "Tender Notice");
    for resolution in ["review.acceptAll", "review.rejectAll"] {
        let mut fresh = Session::new(converted.doc.clone());
        invoke(&mut fresh, resolution);
        assert_eq!(paragraph(&fresh).plain_text(), if resolution == "review.acceptAll" { "Tender Notice" } else { "tender Notice" });
        assert!(fresh.doc.revisions.is_empty());
    }
    let mut plain = synthetic("TENDER NOTICE");
    invoke(&mut plain, "select.all");
    invoke(&mut plain, "format.changeCase");
    let mut tracked = capitalized();
    invoke(&mut tracked, "format.changeCase");
    assert_eq!(shown(&tracked), paragraph(&plain).plain_text());
    invoke(&mut tracked, "review.rejectAll");
    assert_eq!(paragraph(&tracked).plain_text(), "tender Notice");
}

#[test]
fn converting_a_fresh_insert_retains_only_an_insertion_and_unicode_case_keeps_style() {
    let mut insertion = synthetic("Stay ");
    invoke(&mut insertion, "caret.docEnd");
    tracking(&mut insertion);
    write(&mut insertion, "extra");
    selection(&mut insertion, Pos::body(0, 5), Pos::body(0, 10));
    execute(&mut insertion, "format.changeCase", json!({"mode":"upper"}));
    assert_eq!(paragraph(&insertion).plain_text(), "Stay EXTRA");
    invoke(&mut insertion, "review.rejectAll");
    assert_eq!(paragraph(&insertion).plain_text(), "Stay ");

    let mut unicode = synthetic("straße test");
    selection(&mut unicode, Pos::body(0, 0), Pos::body(0, 3));
    invoke(&mut unicode, "format.bold");
    tracking(&mut unicode);
    invoke(&mut unicode, "select.all");
    execute(&mut unicode, "format.changeCase", json!({"mode":"upper"}));
    assert_eq!(shown(&unicode), "STRASSE TEST");
    let p = paragraph(&unicode);
    let bold: String = p.run_ranges().filter(|(_, c)| c.del.is_none() && c.bold == Some(true)).map(|(r, _)| &p.text[r]).collect();
    assert_eq!(bold, "STR");
    invoke(&mut unicode, "review.rejectAll");
    assert_eq!(paragraph(&unicode).plain_text(), "straße test");
}

fn author_field() -> Session {
    let mut file = synthetic("");
    file.doc.core.creator = "Lee".into();
    write(&mut file, "Sent by ");
    execute(&mut file, "insert.field", json!({"instr":"AUTHOR","result":"Lee"}));
    write(&mut file, " today");
    file
}

fn field_caret(file: &mut Session) {
    let off =
        paragraph(file).objects_with_offsets().find_map(|(offset, object)| matches!(object, InlineObject::Field { .. }).then_some(offset)).unwrap();
    file.sel = Selection::caret(Pos::body(0, off));
}

#[test]
fn unlink_respects_edit_permissions_and_commits_the_literal_field_result() {
    for editable in [false, true] {
        let mut file = author_field();
        wrap(&mut file, Pos::body(0, 5), Pos::body(0, OBJ.len_utf8() + 13), Some(if editable { "lockDelete" } else { "lockEdit" }));
        field_caret(&mut file);
        let original = file.doc.clone();
        let result = file.run("fields.unlink", &json!({}));
        if editable {
            assert!(result.is_ok());
            assert!(paragraph(&file).plain_text().contains("by Lee today"));
        } else {
            assert!(result.is_err());
            assert_eq!(file.doc, original);
        }
    }
    let mut tracked = author_field();
    tracking(&mut tracked);
    field_caret(&mut tracked);
    invoke(&mut tracked, "fields.unlink");
    assert!(paragraph(&tracked).objects.is_empty());
    assert_eq!(shown(&tracked), "Sent by Lee today");
    invoke(&mut tracked, "review.rejectAll");
    assert_eq!(paragraph(&tracked).plain_text(), "Sent by Lee today");
}

fn separator(doc: &mut Document, notes: usize, kind: usize) -> &mut Option<Blocks> {
    let note = if notes == 0 { &mut doc.footnote_separators } else { &mut doc.endnote_separators };
    match kind {
        0 => &mut note.separator,
        1 => &mut note.continuation_separator,
        _ => &mut note.continuation_notice,
    }
}

#[test]
fn resolving_note_separators_reclaims_revision_ids_without_aliasing_fresh_changes() {
    for note in [0, 1] {
        for slot in 0..3 {
            for accept in [false, true] {
                let mut file = synthetic("");
                file.doc.revisions.push(Revision::new(RevisionKind::Insert, "Pat", ""));
                let props = CharProps { ins: Some(0), ..Default::default() };
                *separator(&mut file.doc, note, slot) = Some(vec![para_block(Paragraph::with_text("Boundary", props))]);
                invoke(&mut file, if accept { "review.acceptAll" } else { "review.rejectAll" });
                if accept {
                    file.author = "Robin".into();
                    tracking(&mut file);
                    write(&mut file, "Another change");
                }
                let p = separator(&mut file.doc, note, slot).as_ref().unwrap()[0].as_para().unwrap();
                assert_eq!(p.plain_text(), if accept { "Boundary" } else { "" });
                assert!(p.runs.iter().all(|r| r.props.ins.is_none() && r.props.del.is_none()));
            }
        }
    }
}
