use super::*;
use skaf_docs_model::{BuildingBlock, PartKind, StoryRef, Table};

fn run(app: &mut Session, cmd: &str, values: Value) -> Value {
    app.run(cmd, &values).unwrap_or_else(|err| panic!("{cmd}: {err}"))
}
fn editor(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

#[test]
fn recording_replay_and_repeat_are_separate_actions() {
    let mut s = editor("");
    run(&mut s, "tools.recordMacro", json!({"name":"stamp"}));
    run(&mut s, "text.insert", json!({"text":"Code "}));
    run(&mut s, "format.bold", json!({}));
    run(&mut s, "tools.recordMacro", json!({}));
    run(&mut s, "tools.macros", json!({"run":"stamp"}));
    assert_eq!(s.doc.plain_text(StoryRef::Body), "Code Code ");
    run(&mut s, "edit.repeat", json!({}));
}
#[test]
fn boundary_triggers_replacements() {
    let mut s = editor("");
    for key in ["teh", "Teh", "(c)"] {
        for fragment in [key, " "] {
            run(&mut s, "text.insert", json!({"text":fragment}));
        }
    }
    assert_eq!(s.doc.plain_text(StoryRef::Body), "The The © ");
}
#[test]
fn editing_requires_stopping_protection() {
    let mut s = editor("Contract");
    run(&mut s, "review.restrict", json!({"mode":"readOnly"}));
    let attempt = |s: &mut Session| s.run("text.insert", &json!({"text":"?"}));
    assert!(attempt(&mut s).is_err());
    assert!(s.run("review.restrict", &json!({"mode":"none"})).is_err());
    assert!(attempt(&mut s).is_err());
    assert_eq!(s.doc.plain_text(StoryRef::Body), "Contract");
    run(&mut s, "review.restrict", json!({"stop":true}));
    attempt(&mut s).unwrap();
}
#[test]
fn sample_accessibility_and_reusable_content() {
    let mut s = Session::new(crate::sample::sample_document());
    assert!(run(&mut s, "file.accessibility", json!({}))["issues"].is_array());
    run(&mut s, "select.text", json!({"text":"Membership"}));
    run(&mut s, "insert.quickParts", json!({"save":"label"}));
    run(&mut s, "caret.docEnd", json!({}));
    run(&mut s, "insert.quickParts", json!({"insert":"label"}));
    assert!(s.doc.plain_text(StoryRef::Body).ends_with("Membership"));
}

const SHEET: &str = "insert.spreadsheet";
#[test]
fn spreadsheet_keeps_typed_cells_and_the_header() {
    let mut s = editor("");
    run(&mut s, SHEET, json!({"values":[["Label","Count"],["First",21],["Second",null],["Flag",false]],"header":true,"style":"TableGrid"}));
    let grid = s.doc.body.iter().find_map(|item| if let Block::Grid(t) = &**item { Some(t) } else { None }).unwrap();
    assert_eq!(grid.props.style.as_deref(), Some("TableGrid"));
    assert_eq!(grid.rows.len(), 4);
    for (row, sample) in grid.rows.iter().zip(["Count", "21", "", "false"]) {
        assert_eq!(row.cells.len(), 2);
        assert_eq!(row.props.header, sample == "Count");
        assert_eq!(row.cells[1].blocks[0].as_para().unwrap().text, sample);
    }
}
#[test]
fn invalid_cell_grids_and_oversized_csv_fail_before_edits() {
    use crate::cmd::insert::MAX_TABLE_ROWS;
    use skaf_docs_model::table::MAX_COLS;
    let mut s = editor("intact");
    let initial = s.doc.clone();
    let depth = s.undo_depth();
    let mut bad = vec![json!({"csv":"x,y","values":null})];
    for value in [
        Value::Null,
        json!(false),
        json!(2),
        json!("x"),
        json!([]),
        json!([[]]),
        json!([1]),
        json!([[1], [1, 2]]),
        json!([vec![1; MAX_COLS + 1]]),
        json!(vec![[1]; MAX_TABLE_ROWS + 1]),
    ] {
        bad.push(json!({"values":value}));
    }
    for args in bad {
        assert!(s.run(SHEET, &args).is_err());
        assert_eq!(s.doc, initial);
        assert_eq!(s.undo_depth(), depth);
    }
    for cell in [json!([2]), json!({"value":"bad"})] {
        let err = s.run(SHEET, &json!({"values":[[1],[cell]]})).unwrap_err();
        assert!(matches!(err,CmdError::Params(ref message) if message=="`values` row 2 holds a cell that is not text, a number, a boolean or null"));
        assert_eq!(s.doc, initial);
    }
    let row = |n| std::iter::repeat_n("x", n).collect::<Vec<_>>().join(",");
    for (csv, limit) in [(row(MAX_COLS + 1), format!("{MAX_COLS} columns")), ("a\n".repeat(MAX_TABLE_ROWS + 1), format!("{MAX_TABLE_ROWS} rows"))] {
        assert!(s.run(SHEET, &json!({"csv":csv})).unwrap_err().to_string().contains(&limit));
        assert_eq!(s.doc, initial);
    }
    for csv in [row(MAX_COLS), "b\n".repeat(MAX_TABLE_ROWS)] {
        run(&mut editor(""), SHEET, json!({"csv":csv}));
    }
}
#[test]
fn inspection_never_erases_audited_text() {
    for tracking in [true, false] {
        let mut s = editor("Title\nPrivate label");
        run(&mut s, "select.text", json!({"text":"Private"}));
        run(&mut s, "format.hidden", json!({"value":true}));
        if tracking {
            run(&mut s, "review.trackChanges", json!({"value":true}));
        }
        assert_eq!(run(&mut s, "file.inspect", json!({}))["found"]["hiddenText"], true);
        let previous = s.doc.clone();
        let result = s.run("file.inspect", &json!({"remove":["hidden"]}));
        if tracking {
            assert!(matches!(result, Err(CmdError::Disabled(_))));
            assert_eq!(s.doc, previous);
        } else {
            assert_eq!(result.unwrap()["residual"], json!([]));
            let output = s.doc.plain_text(StoryRef::Body);
            assert!(!output.contains("Private") && output.contains("Title"));
        }
    }
}

const PROOF: &str = "review.language";
fn language_sample() -> Session {
    let paragraph = |value: &str| Arc::new(Block::Text(Paragraph::with_text(value, CharProps { lang: Some("de-DE".into()), ..Default::default() })));
    let mut table = Table::new(1, 2, 160.);
    table.rows[0].cells[1].blocks = vec![paragraph("Buch")];
    let mut doc = Document::new();
    doc.body = vec![paragraph("Hallo Welt"), Arc::new(Block::Grid(table)), paragraph("Ende")];
    for kind in [PartKind::Header, PartKind::Footer, PartKind::TextBox, PartKind::Footnote, PartKind::Endnote, PartKind::Comment] {
        doc.add_part(kind, vec![paragraph("Wort")]);
    }
    doc.glossary.push(BuildingBlock { name: "item".into(), blocks: vec![paragraph("Titel")], ..Default::default() });
    Session::new(doc)
}
fn verify_all(s: &Session, mut check: impl FnMut(&CharProps)) {
    for part in std::iter::once(StoryRef::Body).chain(s.doc.parts.keys().copied().map(StoryRef::part)) {
        let paths = s.doc.para_paths(part);
        assert!(!paths.is_empty());
        for path in paths {
            let p = s.doc.para(part, &path).unwrap();
            check(&p.mark);
            for r in &p.runs {
                check(&r.props);
            }
        }
    }
}
#[test]
fn scope_preserves_selection_and_undo_covers_nested_stories() {
    let mut s = language_sample();
    run(&mut s, "select.text", json!({"text":"Hallo"}));
    let prior = s.doc.clone();
    let range = s.sel.clone();
    let reply = run(&mut s, PROOF, json!({"scope":"document","lang":"it-IT"}));
    assert_eq!(reply["scope"], "document");
    assert_eq!(reply["anchor"], crate::cmd::pos_json(&range.drag.start));
    assert_eq!(reply["focus"], crate::cmd::pos_json(&range.drag.end));
    assert_eq!(range, s.sel);
    assert!(s.doc.plain_text(StoryRef::Body).contains("Buch"));
    verify_all(&s, |ch| assert_eq!(ch.lang.as_deref(), Some("it-IT")));
    let template = s.doc.glossary[0].blocks[0].as_para().unwrap();
    for item in [&template.mark, &template.runs[0].props] {
        assert_eq!(item.lang.as_deref(), Some("it-IT"));
    }
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.doc, s.sel), (prior, range));
}
#[test]
fn pending_styles_proofing_and_glossary_track_document_changes() {
    let mut s = language_sample();
    run(&mut s, PROOF, json!({"noProof":true,"scope":"document"}));
    verify_all(&s, |ch| assert_eq!(ch.no_proof, Some(true)));
    run(&mut s, "format.bold", json!({}));
    run(&mut s, PROOF, json!({"scope":"document","lang":"es-ES"}));
    assert_eq!(s.pending.as_ref().unwrap().lang.as_deref(), Some("es-ES"));
    for track in [false, true] {
        let mut s = language_sample();
        run(&mut s, "review.trackChanges", json!({"value":true}));
        run(&mut s, "review.trackingOptions", json!({"trackFormatting":track}));
        let result = run(&mut s, PROOF, json!({"scope":"document","lang":"it-IT"}));
        assert_eq!(result.get("glossarySkipped"), track.then_some(&Value::Bool(true)));
        let p = s.doc.glossary[0].blocks[0].as_para().unwrap();
        for style in [&p.mark, &p.runs[0].props] {
            assert_eq!(style.lang.as_deref(), Some(if track { "de-DE" } else { "it-IT" }));
        }
        verify_all(&s, |c| assert_eq!(c.lang.as_deref(), Some("it-IT")));
        if track {
            assert!(s.doc.revisions.iter().any(|r| matches!(r.kind, RevisionKind::Format)));
        }
    }
}
#[test]
fn selection_default_and_invalid_scope_do_not_rewrite_other_stories() {
    let mut a = language_sample();
    let mut b = Session::new(a.doc.clone());
    for s in [&mut a, &mut b] {
        run(s, "select.text", json!({"text":"Hallo"}));
    }
    run(&mut a, PROOF, json!({"lang":"fr-FR","noProof":true,"detect":false}));
    run(&mut b, PROOF, json!({"lang":"fr-FR","scope":"selection","noProof":true,"detect":false}));
    assert_eq!(a.doc, b.doc);
    let props = a.doc.body[0].as_para().unwrap().props_at(1);
    assert_eq!((props.lang.as_deref(), props.no_proof), (Some("fr-FR"), Some(true)));
    assert!(!a.prefs.detect_language);
    run(&mut a, PROOF, json!({"default":true,"lang":"nl-NL"}));
    assert_eq!(a.doc.styles.default_chr.lang.as_deref(), Some("nl-NL"));
    assert!(a.run(PROOF, &json!({"lang":"<invalid>"})).is_err());
    let mut s = language_sample();
    for scope in [json!(1), json!("everything"), json!(["document"]), json!(false)] {
        let old = s.doc.clone();
        assert!(matches!(s.run(PROOF, &json!({"scope":scope,"detect":false,"lang":"fr-FR"})), Err(CmdError::Params(_))));
        assert_eq!(old, s.doc);
        assert!(s.prefs.detect_language);
    }
    for protection in ["forms", "comments", "readOnly"] {
        s.doc.settings.protection = Some(protection.into());
        let old = s.doc.clone();
        assert!(matches!(s.run(PROOF, &json!({"scope":"document","detect":false,"lang":"fr-FR"})), Err(CmdError::Disabled(_))));
        assert_eq!(old, s.doc);
        assert!(s.prefs.detect_language);
    }
}

#[test]
fn moved_paragraphs_are_optional_paired_revisions_that_round_trip() {
    let old = "Terms and conditions.\nCost details.\nShipping estimate.\nSignatures.";
    let new = "Cost details.\nShipping estimate.\nTerms and conditions.\nSignatures.";
    for enabled in [true, false] {
        let mut editor = editor(old);
        let result = run(&mut editor, "review.compare", json!({"text":new,"moves":enabled}));
        assert_eq!(result["notHonoured"], json!([]));
        let linked = |doc: &Document| {
            let mut names = Vec::new();
            for block in &doc.body {
                let p = block.as_para().unwrap();
                for id in [p.mark.ins, p.mark.del].into_iter().flatten() {
                    if let Some(name) = doc.move_name(Some(id)) {
                        names.push(name.to_owned())
                    }
                }
            }
            names
        };
        let names = linked(&editor.doc);
        assert_eq!(names.len(), if enabled { 2 } else { 0 });
        if enabled {
            assert_eq!(names[0], names[1]);
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("moved.docx");
        crate::io::save_path(&path, &editor.doc).unwrap();
        let read = crate::io::open_path(&path).unwrap();
        assert_eq!(crate::cmd::moves::has_moves(&read), enabled);
        for (cmd, expected) in [("review.acceptAll", new), ("review.rejectAll", old)] {
            let mut resolved = Session::new(read.clone());
            run(&mut resolved, cmd, json!({}));
            assert_eq!(resolved.doc.plain_text(StoryRef::Body), expected);
        }
    }
}

#[test]
fn duplicate_labels_remain_independent_edits() {
    let mut editor = editor("Repeat.\nOne.\nTwo.\nRepeat.\nEnd.");
    let result = run(&mut editor, "review.compare", json!({"text":"One.\nTwo.\nRepeat.\nRepeat.\nEnd.","moves":true}));
    assert_eq!(result["notHonoured"], json!([]));
    assert!(!crate::cmd::moves::has_moves(&editor.doc));
}

#[test]
fn compare_can_track_comment_text_without_replacing_its_anchor() {
    let mut original = editor("Review date.");
    run(&mut original, "select.all", json!({}));
    let id = run(&mut original, "review.newComment", json!({"text":"Meet Friday"}))["id"].as_u64().unwrap() as u32;
    let mut revised = Session::new(original.doc.clone());
    run(&mut revised, "review.editComment", json!({"id":id,"text":"Meet Saturday"}));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("annotated.docx");
    crate::io::save_path(&file, &revised.doc).unwrap();
    for (enabled, cmd, expected) in
        [(true, "review.acceptAll", "Meet Saturday"), (true, "review.rejectAll", "Meet Friday"), (false, "review.acceptAll", "Meet Friday")]
    {
        let mut app = Session::new(original.doc.clone());
        let result = run(&mut app, "review.compare", json!({"path":file,"comments":enabled}));
        assert_eq!(result["notHonoured"], json!([]));
        assert_eq!(result["changes"], usize::from(enabled));
        run(&mut app, cmd, json!({}));
        assert_eq!(app.doc.comments.len(), 1);
        let story = StoryRef::part(app.doc.comments[&id].part);
        assert_eq!(app.doc.plain_text(story), expected);
        assert_eq!(app.doc.plain_text(StoryRef::Body), "Review date.");
        assert_eq!(app.doc.body[0].as_para().unwrap().objects, original.doc.body[0].as_para().unwrap().objects);
    }
    let mut blank = editor("Review date.");
    let result = run(&mut blank, "review.compare", json!({"path":file,"comments":true}));
    assert_eq!(result["notHonoured"], json!(["comments"]));
    assert!(blank.doc.body[0].as_para().unwrap().objects.is_empty());
    assert_eq!(result["changes"], 0);
    assert_eq!(blank.doc.plain_text(StoryRef::Body), "Review date.");
}
