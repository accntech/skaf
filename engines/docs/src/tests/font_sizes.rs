//! Relative changes compose with styles and keep the current editing target.

use std::sync::Arc;

use serde_json::{Value, json};
use skaf_docs_model::styles::{Style, StyleKind};
use skaf_docs_model::{CharProps, Document, Paragraph, Path, Pos, StoryRef};

use crate::Session;

fn command(session: &mut Session, id: &str, parameters: Value) -> Value {
    session.run(id, &parameters).unwrap_or_else(|error| panic!("{id}: {error}"))
}

fn key(session: &mut Session, id: &str) {
    command(session, id, json!({}));
}

fn range(session: &mut Session, anchor: Pos, focus: Pos) {
    command(session, "select.range", json!({"anchor": anchor, "focus": focus}));
}

fn run_size(doc: &mut Document, start: Pos, end: Pos, value: f32) {
    doc.format_range(&start, &end, &|format| format.size = Some(value)).unwrap();
}

fn paragraph(doc: &Document, row: usize) -> &Paragraph {
    doc.para_at(&Pos::body(row, 0)).unwrap()
}

fn two_blocks(points: [f32; 2]) -> Session {
    let mut doc = Document::from_text("Title\nBody text");
    for (row, points) in points.into_iter().enumerate() {
        let start = Pos::body(row, 0);
        let end = Pos::body(row, paragraph(&doc, row).len());
        doc.format_range(&start, &end, &|format| {
            format.size = Some(points);
            format.size_cs = Some(points);
        })
        .unwrap();
    }
    let mut session = Session::new(doc);
    key(&mut session, "select.all");
    session
}

fn expected_sizes(doc: &Document, points: [f32; 2]) {
    for (row, expected) in points.into_iter().enumerate() {
        let paragraph = paragraph(doc, row);
        for (_, format) in paragraph.run_ranges() {
            assert_eq!(doc.styles.resolve_char(paragraph.props.style.as_deref(), format).size, expected, "paragraph {row}");
        }
    }
}

#[test]
fn each_relative_command_steps_each_run_and_records_one_edit() {
    for (op, points) in [("growFont", [22.0, 10.5]), ("shrinkFont", [18.0, 9.0]), ("growFont1", [21.0, 11.0]), ("shrinkFont1", [19.0, 9.0])] {
        let mut current = two_blocks([20.0, 10.0]);
        let before = current.doc.clone();
        let selection = current.sel.clone();
        let history = current.undo_depth();
        key(&mut current, &format!("format.{op}"));
        expected_sizes(&current.doc, points);
        assert_eq!(current.sel, selection);
        assert_eq!(current.undo_depth(), history + 1);
        let grown = current.doc.clone();
        key(&mut current, "edit.undo");
        assert_eq!(current.doc, before);
        key(&mut current, "edit.redo");
        assert_eq!(current.doc, grown);
    }
}

#[test]
fn changes_resolve_paragraph_and_character_styles_for_both_scripts() {
    let mut session = Session::new(Document::from_text("Wide\nNarrow"));
    let style_set = Arc::make_mut(&mut session.doc.styles);
    style_set.default_chr.size_cs = Some(30.0);
    for (id, kind, chr) in [
        ("DisplayFixture", StyleKind::Paragraph, CharProps { size: Some(20.0), bold: Some(true), ..Default::default() }),
        ("DetailFixture", StyleKind::Character, CharProps { size: Some(10.0), italic: Some(true), ..Default::default() }),
    ] {
        style_set.upsert(Style { id: id.into(), name: id.into(), kind, chr, based_on: None, ..Default::default() });
    }
    let heading = session.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    heading.props.style = Some("DisplayFixture".into());
    let detail = session.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
    detail.mark.style = Some("DetailFixture".into());
    detail.runs.iter_mut().for_each(|run| run.props.style = Some("DetailFixture".into()));
    key(&mut session, "select.all");
    key(&mut session, "format.growFont");
    expected_sizes(&session.doc, [22.0, 10.5]);
    for (row, size) in [22.0, 10.5].into_iter().enumerate() {
        let para = paragraph(&session.doc, row);
        assert_eq!(para.mark.size, Some(size));
        for (_, format) in para.run_ranges() {
            assert_eq!((format.size, format.size_cs), (Some(size), Some(size)));
            let computed = session.doc.styles.resolve_char(para.props.style.as_deref(), format);
            assert!(if row == 0 { computed.bold } else { computed.italic });
        }
    }
}

#[test]
fn unicode_range_changes_only_selected_byte_intervals() {
    let words = "éA中Bz";
    let mut session = Session::new(Document::from_text(words));
    let [a, b, c] = ["A", "中", "B"].map(|s| words.find(s).unwrap());
    for (start, end, size) in [(a, b, 20.0), (b, c, 10.0)] {
        run_size(&mut session.doc, Pos::body(0, start), Pos::body(0, end), size);
    }
    let original = paragraph(&session.doc, 0).clone();
    range(&mut session, Pos::body(0, a), Pos::body(0, c));
    key(&mut session, "format.growFont1");
    let result = paragraph(&session.doc, 0);
    assert_eq!(result.text, words);
    assert_eq!(result.mark, original.mark);
    for (byte, _) in words.char_indices() {
        let old = original.props_of_char(byte);
        let mut expected = old.clone();
        if (a..c).contains(&byte) {
            let size = if byte == a { 21.0 } else { 11.0 };
            expected.size = Some(size);
            expected.size_cs = Some(size);
        }
        assert_eq!(*result.props_of_char(byte), expected, "{byte}");
    }
}

#[test]
fn caret_edits_the_pending_size_and_enlarges_the_entire_current_word() {
    let mut session = Session::new(Document::new());
    command(&mut session, "format.size", json!({"size": 10}));
    for expected in [11.0, 12.0] {
        key(&mut session, "format.growFont1");
        assert_eq!(session.pending.as_ref().and_then(|format| format.size), Some(expected));
        assert_eq!(paragraph(&session.doc, 0).mark.size, Some(expected));
    }
    command(&mut session, "text.insert", json!({"text": "wide gap"}));
    for (start, end, size) in [(0, 2, 20.0), (2, 4, 10.0)] {
        run_size(&mut session.doc, Pos::body(0, start), Pos::body(0, end), size);
    }
    command(&mut session, "caret.set", json!({"pos":Pos::body(0, 2)}));
    let cursor = session.sel.clone();
    key(&mut session, "format.growFont1");
    assert_eq!(session.sel, cursor);
    let para = paragraph(&session.doc, 0);
    let points: Vec<_> = (0..8).map(|offset| para.props_of_char(offset).size.unwrap()).collect();
    assert_eq!(points, [21.0, 21.0, 11.0, 11.0, 12.0, 12.0, 12.0, 12.0]);
}

#[test]
fn rectangular_selection_changes_the_selected_columns_only() {
    let mut session = super::column_doc();
    super::block(&mut session);
    for (row, points) in [20.0, 10.0, 14.0].into_iter().enumerate() {
        run_size(&mut session.doc, Pos::body(row, 0), Pos::body(row, 6), points);
    }
    key(&mut session, "format.growFont1");
    assert!(session.column_segments().is_some());
    for (row, size) in [20.0, 10.0, 14.0].into_iter().enumerate() {
        let para = paragraph(&session.doc, row);
        assert_eq!(para.mark.size, Some(size));
        for (offset, adjustment) in [(1, 0.0), (2, 1.0), (4, 0.0)] {
            assert_eq!(para.props_of_char(offset).size, Some(size + adjustment));
        }
    }
}

#[test]
fn selection_of_empty_table_cells_scales_each_paragraph_mark() {
    let mut session = Session::new(Document::new());
    command(&mut session, "insert.table", json!({"rows": 1, "cols": 2}));
    let cells = [(Path(vec![0, 0, 0, 0]), 20.0), (Path(vec![0, 0, 1, 0]), 10.0)];
    for (cell, size) in &cells {
        session.doc.para_mut(StoryRef::Body, cell).unwrap().mark.size = Some(*size);
    }
    key(&mut session, "table.selectTable");
    let _ = session.layout();
    key(&mut session, "format.growFont1");
    for (cell, size) in cells {
        let para = session.doc.para(StoryRef::Body, &cell).unwrap();
        assert!(para.text.is_empty());
        assert_eq!(para.mark.size, Some(size + 1.0));
    }
}

#[test]
fn selected_text_box_changes_its_own_runs_and_leaves_its_anchor_intact() {
    let mut session = Session::new(Document::from_text("Main story"));
    let result = command(&mut session, "insert.textBox", json!({"text":"AB"}));
    let story = StoryRef::part(u32::try_from(result["story"].as_u64().unwrap()).unwrap());
    let path = Path::top(0);
    for (offset, points) in [20.0, 10.0].into_iter().enumerate() {
        run_size(&mut session.doc, Pos::new(story, path.clone(), offset), Pos::new(story, path.clone(), offset + 1), points);
    }
    let body = paragraph(&session.doc, 0).clone();
    let anchor = body.text.find('\u{fffc}').unwrap();
    range(&mut session, Pos::body(0, anchor), Pos::body(0, anchor + '\u{fffc}'.len_utf8()));
    key(&mut session, "format.growFont1");
    assert_eq!(*paragraph(&session.doc, 0), body);
    let inner = session.doc.para(story, &path).unwrap();
    assert_eq!(inner.text, "AB");
    for (offset, size) in [21.0, 11.0].into_iter().enumerate() {
        assert_eq!(inner.props_of_char(offset).size, Some(size));
    }
}

#[test]
fn size_limits_round_trip_and_protected_documents_reject_changes() {
    let trials = [
        ("growFont", [72.0, 1638.0], [80.0, 1638.0]),
        ("shrinkFont", [1.0, 8.0], [1.0, 1.0]),
        ("growFont1", [1.0, 1638.0], [2.0, 1638.0]),
        ("shrinkFont1", [1.0, 1638.0], [1.0, 1637.0]),
    ];
    for (step, original, edited) in trials {
        let id = format!("format.{step}");
        let mut session = two_blocks(original);
        key(&mut session, &id);
        expected_sizes(&session.doc, edited);
        let bytes = crate::io::save_bytes("size.docx", &session.doc).unwrap();
        expected_sizes(&crate::io::open_bytes("size.docx", &bytes).unwrap(), edited);
        command(&mut session, "review.restrict", json!({"mode":"readOnly"}));
        let doc = session.doc.clone();
        let selection = session.sel.clone();
        let depth = session.undo_depth();
        assert!(session.run(&id, &json!({})).is_err());
        assert_eq!((&session.doc, &session.sel), (&doc, &selection));
        assert_eq!(session.undo_depth(), depth);
    }
}

#[test]
fn paragraph_marks_drop_links_and_builtin_hyperlink_style() {
    let mut session = two_blocks([20.0, 10.0]);
    let target = "https://example.test/run";
    let styles = ["Hyperlink", "FixtureLink"];
    for (row, style) in styles.into_iter().enumerate() {
        let para = session.doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap();
        para.mark.link = Some("https://example.test/mark".into());
        para.mark.style = Some(style.into());
        for run in &mut para.runs {
            run.props.link = Some(target.into());
            run.props.style = Some("Hyperlink".into());
        }
    }
    key(&mut session, "format.growFont");
    expected_sizes(&session.doc, [22.0, 10.5]);
    for (row, keep) in [None, Some(styles[1])].into_iter().enumerate() {
        let para = paragraph(&session.doc, row);
        assert_eq!((para.mark.link.as_deref(), para.mark.style.as_deref()), (None, keep));
        for (_, props) in para.run_ranges() {
            assert_eq!((props.link.as_deref(), props.style.as_deref()), (Some(target), Some("Hyperlink")));
        }
    }
}
