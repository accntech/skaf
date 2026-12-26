use super::*;
use skaf_docs_model::props::PropChange;
use skaf_docs_model::{Path, Revision};

const BODY: StoryRef = StoryRef::Body;

fn document_with_field(code: &str, value: &str) -> Document {
    let mut doc = Document::from_text("Check:  before filing.");
    let anchor = doc.para_mut(BODY, &Path::top(0)).unwrap();
    let field = InlineObject::Field { instr: code.into(), result: value.into(), locked: false, dirty: false, code: false, form: String::new() };
    anchor.insert_object("Check: ".len(), field, &CharProps::default()).unwrap();
    doc
}

fn fields(doc: &Document) -> Vec<(&str, &str)> {
    doc.para_paths(BODY)
        .into_iter()
        .flat_map(|path| &doc.para(BODY, &path).unwrap().objects)
        .filter_map(|object| match object {
            InlineObject::Field { instr, result, .. } => Some((instr.trim(), result.as_str())),
            _ => None,
        })
        .collect()
}

fn input_paragraph(doc: &Document) -> &Paragraph {
    doc.para(BODY, &Path::top(0)).unwrap()
}

fn compared(original: Document, updated: &Document) -> (Session, Value) {
    let staging = tempfile::tempdir().unwrap();
    let source = staging.path().join("changed.docx");
    crate::io::save_path(&source, updated).unwrap();
    let mut editor = Session::new(original);
    let report = editor.run("review.compare", &json!({"path": source})).unwrap();
    (editor, report)
}

fn round_trip(doc: &Document) -> Document {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("roundtrip.docx");
    crate::io::save_path(&file, doc).unwrap();
    crate::io::open_path(&file).unwrap()
}

fn resolve_changes(doc: &Document, accept: bool) -> Document {
    let mut editor = Session::new(doc.clone());
    editor.run(if accept { "review.acceptAll" } else { "review.rejectAll" }, &json!({})).unwrap();
    editor.doc
}

#[test]
fn a_same_result_conditional_field_adopts_the_new_expression_without_importing_revisions() {
    let former = r#"IF 4 > 2 "Approved" "Draft""#;
    let present = r#"IF 7 > 3 "Approved" "Draft""#;
    for with_history in [false, true] {
        let original = document_with_field(former, "Approved");
        let mut revised = document_with_field(present, "Approved");
        if with_history {
            for kind in [RevisionKind::Insert, RevisionKind::Format] {
                revised.revisions.push(Revision::new(kind, "External editor", "2026-03-05T06:07:08Z"));
            }
            let p = revised.para_mut(BODY, &Path::top(0)).unwrap();
            p.format(0, "Check: ".len(), &|style| style.ins = Some(0)).unwrap();
            p.format(p.len() - " before filing.".len(), p.len(), &|style| {
                style.fmt_change = PropChange::boxed(1, CharProps { italic: Some(true), ..Default::default() });
            })
            .unwrap();
            let round_trip = round_trip(&revised);
            let loaded = input_paragraph(&round_trip);
            assert!(loaded.props_of_char(0).ins.is_some());
            assert!(loaded.props_of_char(loaded.len() - 1).fmt_change.is_some());
        }

        let (editor, summary) = compared(original, &revised);
        assert_eq!(summary["changes"], 0);
        let p = input_paragraph(&editor.doc);
        let untouched = |style: &CharProps| style.ins.is_none() && style.del.is_none() && style.fmt_change.is_none();
        assert!(untouched(&p.mark));
        assert!(p.runs.iter().all(|r| untouched(&r.props)));
        assert!(p.props.fmt_change.is_none());
        assert!(p.props.num_change.is_none());

        let results = [editor.doc.clone(), round_trip(&editor.doc), resolve_changes(&editor.doc, true), resolve_changes(&editor.doc, false)];
        for result in results {
            assert_eq!(fields(&result), [(present, "Approved")]);
            assert_eq!(result.plain_text(BODY), "Check: Approved before filing.");
        }
    }
}

#[test]
fn the_instruction_of_an_invisible_index_field_is_a_trackable_edit() {
    let former = r#"XE "Africa:North""#;
    let present = r#"XE "Africa:South""#;
    let original = document_with_field(former, "");
    let revised = document_with_field(present, "");
    let (editor, report) = compared(original, &revised);
    assert!(report["changes"].as_u64().unwrap() > 0);
    let p = input_paragraph(&editor.doc);
    assert!(p.runs.iter().any(|run| run.props.ins.is_some()));
    assert!(p.runs.iter().any(|run| run.props.del.is_some()));

    for (accept, expected) in [(true, present), (false, former)] {
        let resolved = resolve_changes(&editor.doc, accept);
        assert_eq!(fields(&resolved), [(expected, "")]);
        assert_eq!(resolved.plain_text(BODY), "Check:  before filing.");
    }
}

fn with_options(original: Document, incoming: &Document, enabled: bool, level: &str) -> (Session, Value) {
    let scratch = tempfile::tempdir().unwrap();
    let file = scratch.path().join("field-edits.json");
    crate::io::save_path(&file, incoming).unwrap();
    let mut editor = Session::new(original);
    let response = editor.run("review.compare", &json!({"path": file, "fields": enabled, "level": level})).unwrap();
    (editor, response)
}

#[test]
fn disabled_field_comparison_keeps_the_original_inline_code_and_result() {
    let base = document_with_field("QUOTE outset", "outset");
    let incoming = document_with_field("QUOTE revised", "revised");
    let (editor, report) = with_options(base.clone(), &incoming, false, "word");
    assert_eq!(report["changes"], 0);
    assert_eq!(report["notHonoured"], json!([]));
    assert_eq!(fields(&editor.doc), [("QUOTE outset", "outset")]);

    let mut changed_context = incoming;
    let p = changed_context.para_mut(BODY, &Path::top(0)).unwrap();
    p.insert_text(p.len(), " Look again.", &CharProps::default()).unwrap();
    for level in ["word", "character"] {
        let (out, report) = with_options(base.clone(), &changed_context, false, level);
        assert!(report["changes"].as_u64().unwrap() > 0);
        assert_eq!(report["notHonoured"], json!([]));
        for (accept, eventual) in [(true, "Check: outset before filing. Look again."), (false, "Check: outset before filing.")] {
            let resolved = resolve_changes(&out.doc, accept);
            assert_eq!(fields(&resolved), [("QUOTE outset", "outset")]);
            assert_eq!(resolved.plain_text(BODY), eventual);
        }
    }
}

#[test]
fn enabled_field_comparison_tracks_code_only_edits_and_preserves_the_field_objects() {
    let original = r#"IF 3 < 7 "Yes" "No""#;
    let changed = r#"IF 4 < 8 "Yes" "No""#;
    for (incoming_value, level) in [("Yes", "word"), ("Yes", "character"), ("Updated", "word")] {
        let base = document_with_field(original, "Yes");
        let incoming = document_with_field(changed, incoming_value);
        let (editor, report) = with_options(base, &incoming, true, level);
        assert!(report["changes"].as_u64().unwrap() > 0);
        assert_eq!(report["notHonoured"], json!([]));
        assert_eq!(fields(&editor.doc).len(), 2);
        for (accept, retained) in [(true, (changed, incoming_value)), (false, (original, "Yes"))] {
            let result = resolve_changes(&editor.doc, accept);
            assert_eq!(fields(&result), [retained]);
            assert_eq!(result.plain_text(BODY), format!("Check: {} before filing.", retained.1));
        }
    }
}

#[test]
fn wrapped_fields_report_the_scope_limit_and_preserve_default_behavior() {
    let mut containing = Document::from_text("Page 4");
    let p = containing.para_mut(BODY, &Path::top(0)).unwrap();
    let field = InlineObject::FieldStart { instr: "PAGE".into(), dirty: false, locked: false };
    p.insert_object("Page ".len(), field, &CharProps::default()).unwrap();
    p.insert_object(p.len(), InlineObject::FieldEnd, &CharProps::default()).unwrap();
    for enabled in [true, false] {
        let (editor, report) = with_options(containing.clone(), &containing, enabled, "word");
        assert_eq!(report["notHonoured"], json!(["fields"]));
        assert_eq!(editor.doc.plain_text(BODY), "Page 4");
        assert!(matches!(input_paragraph(&editor.doc).objects.as_slice(), [InlineObject::FieldStart { .. }, InlineObject::FieldEnd]));
    }
}

#[test]
fn an_ignored_field_in_a_matched_cell_does_not_mark_the_table_changed() {
    use skaf_docs_model::table::{Cell, Row, Table};

    let table_document = |code, value| {
        let mut doc = document_with_field(code, value);
        let cell = Cell { blocks: std::mem::take(&mut doc.body), ..Cell::empty() };
        let row = Row { cells: vec![cell], ..Default::default() };
        doc.body = vec![Arc::new(Block::Grid(Table { grid: vec![160.0], rows: vec![row], ..Default::default() })), para_block(Paragraph::new())];
        doc
    };
    let original = table_document("QUOTE old", "old");
    let incoming = table_document("QUOTE new", "new");
    for switch in [false, true] {
        let (out, report) = with_options(original.clone(), &incoming, switch, "word");
        assert_eq!(report["changes"] == 0, !switch, "{report}");
        assert_eq!(report["notHonoured"], json!([]));
        for accept in [false, true] {
            let resolved = resolve_changes(&out.doc, accept);
            let expected = if accept && switch { ("QUOTE new", "new") } else { ("QUOTE old", "old") };
            assert_eq!(fields(&resolved), [expected]);
        }
    }
}
