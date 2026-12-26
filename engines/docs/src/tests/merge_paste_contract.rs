//! Behavioral coverage for the conversion from incoming style and revision data
//! to destination runs. Exercise both the fragment helper and command entry points.
use super::*;
use serde_json::Value;
use skaf_docs_model::{
    CharProps, Document, InlineObject, Paragraph, PartKind, Path, Revision, RevisionKind,
    edit::Fragment,
    para::OBJ,
    props::Underline,
    resolve::ResolvedChar,
    styles::{Style, StyleKind},
};

const OUT: &str = "Receiver: ";

fn editor(source: &str) -> Session {
    let mut edit = Session::new(Document::from_text(source));
    click(&mut edit, "caret.docEnd");
    edit
}

fn click(edit: &mut Session, command: &str) {
    run(edit, command, json!({}));
}

fn row(edit: &Session, index: usize) -> &Paragraph {
    edit.doc.para(StoryRef::Body, &Path::top(index)).unwrap()
}

fn style(edit: &Session, index: usize, offset: usize) -> &CharProps {
    row(edit, index).props_of_char(offset)
}

#[test]
fn rtf_revision_indices_are_imported_and_deletions_remain_deleted() {
    use RevisionKind::{Delete, Insert};
    let mut edit = editor("y");
    edit.doc.revisions.push(Revision::new(Delete, "Earlier", ""));
    let input = r"{\rtf1{\*\revtbl {Unknown;}{Taylor;}}{\revised\revauth1 next}\par}";
    run(&mut edit, "edit.pasteSpecial", json!({"as":"rtf","rtf":input}));
    let imported = edit.doc.revisions.get(style(&edit, 0, 2).ins.unwrap() as usize).unwrap();
    assert_eq!((imported.kind, imported.author.as_str()), (Insert, "Taylor"));

    let input = r"{\rtf1{\*\revtbl {Unknown;}{Morgan;}}live{\deleted\revauthdel1 past}\par}";
    for (track, command) in [(true, "edit.pasteSpecial"), (false, "edit.pasteMerge")] {
        let mut edit = editor("y");
        if track {
            run(&mut edit, "review.trackChanges", json!({"value":true}));
        }
        run(&mut edit, command, json!({"as":"rtf","rtf":input}));
        for (at, removed) in [(1, false), (5, true)] {
            let props = style(&edit, 0, at);
            let kind = |id: Option<u32>| id.map(|i| edit.doc.revisions[i as usize].kind);
            assert_eq!((kind(props.ins), kind(props.del)), (track.then_some(Insert), removed.then_some(Delete)));
        }
        click(&mut edit, "review.acceptAll");
        assert_eq!(text(&edit), "ylive");
    }
}

#[test]
fn emphasis_is_promoted_to_complex_script_when_the_target_run_requires_it() {
    let mut edit = editor("ภาษา");
    click(&mut edit, "select.all");
    run(&mut edit, "format.set", json!({"props":{"cs":true}}));
    click(&mut edit, "caret.docEnd");
    run(&mut edit, "edit.pasteMerge", json!({"rtf":r"{\rtf1{\b heavy}{\i lean}\par}"}));
    let (bold, italic) = ("heavy", "lean");
    let paragraph = row(&edit, 0);
    let at = |word: &str| paragraph.props_of_char(paragraph.text.find(word).unwrap() + 1);
    let b = at(bold);
    let i = at(italic);
    assert_eq!([b.cs, b.bold, b.bold_cs], [Some(true); 3]);
    assert_eq!([i.cs, i.italic, i.italic_cs], [Some(true); 3]);
    assert_ne!(b.italic, Some(true));
    assert!(edit.doc.styles.resolve_char(None, b).bold_cs);
}

fn merge_fragment(dest: &Session, text: &str, paragraph_style: Option<&str>, props: &CharProps) -> Vec<ResolvedChar> {
    let mut piece = Fragment::from_text(text);
    for block in &mut piece.blocks {
        crate::cmd::paste::each_para(block, 0, &mut |p| {
            p.props.style = paragraph_style.map(str::to_owned);
            p.runs.iter_mut().for_each(|r| r.props.clone_from(props));
        });
    }
    crate::cmd::paste::merge_formatting(dest, &mut piece);
    let mut result = Vec::new();
    for block in &mut piece.blocks {
        crate::cmd::paste::each_para(block, 0, &mut |p| {
            result.extend(p.runs.iter().map(|r| dest.doc.styles.resolve_char(p.props.style.as_deref(), &r.props)));
        });
    }
    assert!(!result.is_empty());
    result
}

fn add_style(edit: &mut Session, key: &str, kind: StyleKind, props: CharProps) {
    Arc::make_mut(&mut edit.doc.styles).upsert(Style { id: key.into(), name: key.into(), kind, chr: props, ..Default::default() });
}

#[test]
fn merge_paste_keeps_displayed_character_emphasis_instead_of_paragraph_emphasis() {
    let mut dest = editor("anchor");
    let latin = CharProps { bold: Some(true), italic: Some(true), ..Default::default() };
    for (props, expected) in [
        (CharProps { cs: Some(true), ..latin.clone() }, [false; 4]),
        (CharProps { cs: Some(true), bold_cs: Some(true), ..latin.clone() }, [true, true, false, false]),
        (CharProps { bold: Some(true), ..Default::default() }, [true, true, false, false]),
    ] {
        for run in merge_fragment(&dest, "ภาษา", None, &props) {
            assert_eq!([run.bold, run.bold_cs, run.italic, run.italic_cs], expected);
        }
    }
    let all = CharProps { italic_cs: Some(true), bold_cs: Some(true), strike: Some(true), underline: Some(Underline::Single), ..latin };
    add_style(&mut dest, "Letters", StyleKind::Character, all.clone());
    add_style(&mut dest, "Lines", StyleKind::Paragraph, all);
    for cs in [None, Some(true)] {
        for styled_letters in [true, false] {
            let props = CharProps { cs, style: styled_letters.then(|| "Letters".into()), ..Default::default() };
            for run in merge_fragment(&dest, "คำ words", (!styled_letters).then_some("Lines"), &props) {
                assert_eq!([run.bold, run.bold_cs, run.italic, run.italic_cs, run.strike], [styled_letters; 5]);
                assert_eq!(run.underline, if styled_letters { Underline::Single } else { Underline::None });
            }
        }
    }
}

fn props(bold: bool, italic: bool, bold_cs: Option<bool>, italic_cs: Option<bool>) -> CharProps {
    CharProps { bold: Some(bold), italic: Some(italic), bold_cs, italic_cs, ..Default::default() }
}

fn emphasis(value: &CharProps) -> [(bool, bool); 2] {
    [(value.bold == Some(true), value.italic == Some(true)), (value.bold_cs == Some(true), value.italic_cs == Some(true))]
}

fn copy_then_merge(edit: &mut Session, start: usize, end: usize) {
    select(edit, (0, start), (0, end));
    click(edit, "edit.copy");
    click(edit, "caret.docEnd");
    click(edit, "edit.pasteMerge");
}

#[test]
fn effective_source_script_controls_which_emphasis_is_carried_over() {
    let latin = props(true, true, None, None);
    let split = props(true, true, Some(false), Some(false));
    let complex = props(false, false, Some(true), Some(true));
    let inherited = props(true, true, Some(true), Some(true));
    let default = CharProps::default;
    for (input, base, direct, active) in [
        ("masked Latin", CharProps { cs: Some(true), ..default() }, latin.clone(), false),
        ("right aligned", CharProps { rtl: Some(true), ..default() }, split.clone(), false),
        ("สวน ", default(), split.clone(), false),
        ("สวน Garden", default(), split, true),
        ("Latin only", default(), complex.clone(), false),
        ("หนึ่ง", default(), complex, true),
        ("override script", CharProps { cs: Some(true), ..default() }, CharProps { cs: Some(false), ..latin.clone() }, true),
        ("paragraph style only", inherited.clone(), default(), false),
        ("สอง", inherited.clone(), latin, false),
        ("override emphasis", inherited, props(false, false, None, None), false),
    ] {
        let mut edit = editor(&format!("{input}\n{OUT}"));
        add_style(&mut edit, "Before", StyleKind::Paragraph, base);
        add_style(&mut edit, "After", StyleKind::Paragraph, default());
        let first = edit.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        first.props.style = Some("Before".into());
        first.runs[0].props = direct;
        edit.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.style = Some("After".into());
        let before = edit.doc.body.clone();
        let steps = edit.undo_depth();
        copy_then_merge(&mut edit, 0, input.len());
        assert_eq!(row(&edit, 1).text, format!("{OUT}{input}"));
        assert_eq!(row(&edit, 1).props.style.as_deref(), Some("After"));
        assert_eq!(emphasis(style(&edit, 1, OUT.len())), [(active, active); 2], "{input}");
        assert_eq!(edit.undo_depth(), steps + 1);
        click(&mut edit, "edit.undo");
        assert_eq!(edit.doc.body, before);
    }
}

fn field(instr: &str, result: &str, locked: bool) -> InlineObject {
    InlineObject::Field { instr: instr.into(), result: result.into(), locked, dirty: false, code: false, form: String::new() }
}

fn apply_source_style_and_paste(edit: &mut Session, start: usize, stop: usize, props: Value) {
    select(edit, (0, start), (0, stop));
    run(edit, "format.set", json!({"props":props}));
    copy_then_merge(edit, start, stop);
}

#[test]
fn fields_and_plain_runs_retain_the_emphasis_they_display() {
    let both = || json!({"bold":true,"italic":true});
    for (text, changes, expected) in [
        ("", both(), (true, true)),
        ("", json!({"cs":true,"bold":true,"boldCs":false,"italic":false,"italicCs":true}), (false, true)),
        ("Words here", both(), (true, true)),
        ("   ", both(), (false, false)),
    ] {
        let start = "From ".len();
        let mut edit = editor(&format!("From {text}\n{OUT}"));
        let copied = if text.is_empty() {
            edit.set_selection(crate::Selection::caret(Pos::body(0, start)));
            run(&mut edit, "insert.field", json!({"instr":r#"DATE \@ "yyyy-MM-dd""#,"result":"2012-11-08"}));
            assert!(matches!(&row(&edit,0).objects[0],InlineObject::Field{result,..} if result.chars().any(skaf_docs_layout::para::draws_something)));
            OBJ.to_string()
        } else {
            text.to_owned()
        };
        select(&mut edit, (0, start), (0, start + copied.len()));
        run(&mut edit, "format.set", json!({"props":changes}));
        let field = row(&edit, 0).objects.first().cloned();
        let body = edit.doc.body.clone();
        let steps = edit.undo_depth();
        copy_then_merge(&mut edit, start, start + copied.len());
        let after = row(&edit, 1);
        assert_eq!(after.text, format!("{OUT}{copied}"));
        assert_eq!(after.objects.first(), field.as_ref());
        assert_eq!(emphasis(after.props_of_char(OUT.len())), [expected; 2]);
        assert_eq!(edit.undo_depth(), steps + 1);
        click(&mut edit, "edit.undo");
        assert_eq!(edit.doc.body, body);
    }
}

fn generated_result_is_bold(edit: &Session) -> (bool, bool) {
    let paragraph = row(edit, 1);
    assert_eq!(paragraph.text, format!("{OUT}{OBJ}"));
    emphasis(paragraph.props_of_char(OUT.len()))[0]
}

#[test]
fn generated_fields_and_note_marks_count_as_visible_only_when_they_draw_something() {
    let both = || json!({"bold":true,"italic":true});
    let start = "From ".len();
    for (id, args, visible) in [
        ("references.footnote", json!({"text":"Reference"}), true),
        ("references.endnote", json!({"text":"Reference"}), true),
        ("insert.field", json!({"instr":"PAGE"}), true),
        ("insert.field", json!({"instr":"NUMPAGES"}), true),
        ("insert.field", json!({"instr":r"EQ \f(3,5)"}), true),
        ("insert.field", json!({"instr":r#"ASK Person "Name?""#,"result":"Ellis"}), false),
        ("insert.field", json!({"instr":r#"SET Tag "A""#,"result":"A"}), false),
    ] {
        let mut edit = editor(&format!("From \n{OUT}"));
        edit.set_selection(crate::Selection::caret(Pos::body(0, start)));
        run(&mut edit, id, args);
        apply_source_style_and_paste(&mut edit, start, start + OBJ.len_utf8(), both());
        assert_eq!(generated_result_is_bold(&edit), (visible, visible));
    }

    let complex = || json!({"bold":true,"boldCs":false,"italic":false,"italicCs":true});
    for (instr, value, title, author, locked, format, want) in [
        (r#"STYLEREF "Heading 1""#, "", "", "", false, both(), (true, true)),
        (r#"STYLEREF "Heading 1""#, "Chapter", "", "", false, json!({"bold":true,"italic":false}), (true, false)),
        (r#"STYLEREF "Heading 1""#, "القسم", "", "", false, complex(), (false, true)),
        ("FILENAME", "", "", "", true, both(), (true, true)),
        ("TITLE", "", "Summary", "", true, both(), (true, true)),
        ("AUTHOR", "", "", "Ellis", true, both(), (true, true)),
        ("TITLE", "", "", "", true, both(), (false, false)),
        ("TITLE", "", "القسم", "", true, complex(), (false, true)),
    ] {
        let mut edit = editor(&format!("From \n{OUT}"));
        edit.doc.core.title = title.into();
        edit.doc.core.creator = author.into();
        edit.doc.insert_object(&Pos::body(0, start), field(instr, value, locked), &CharProps::default()).unwrap();
        apply_source_style_and_paste(&mut edit, start, start + OBJ.len_utf8(), format);
        assert_eq!(generated_result_is_bold(&edit), want, "{instr}, {value}, {title}");
    }
}

#[test]
fn merge_uses_the_style_from_the_document_that_produced_the_fragment() {
    let mut edit = editor("Payload");
    let key = "SharedName";
    add_style(&mut edit, key, StyleKind::Paragraph, CharProps { cs: Some(true), ..Default::default() });
    let first = edit.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    first.props.style = Some(key.into());
    first.runs[0].props.bold = Some(true);
    click(&mut edit, "select.all");
    click(&mut edit, "edit.copy");
    let mut destination = editor(OUT);
    add_style(&mut destination, key, StyleKind::Paragraph, CharProps::default());
    edit.add_document(destination.doc);
    click(&mut edit, "caret.docEnd");
    click(&mut edit, "edit.pasteMerge");
    assert_eq!(row(&edit, 0).text, format!("{OUT}Payload"));
    assert_eq!(emphasis(style(&edit, 0, OUT.len())), [(false, false); 2]);
}

#[test]
fn section_break_import_keeps_landscape_and_discards_foreign_header_ids() {
    const SECTIONS: &str = r"{\rtf1\ansi\sectd\lndscpsxn\titlepg{\header Top A\par}{\footer Bottom\par}{\headerf Lead\par} First\par\sect\sectd{\header Top B\par} Second\par}";
    let temp = tempfile::tempdir().unwrap();
    let rtf_path = temp.path().join("leaf.rtf");
    let docx_path = temp.path().join("leaf.docx");
    std::fs::write(&rtf_path, SECTIONS).unwrap();
    let source = crate::io::open_bytes("leaf.rtf", SECTIONS.as_bytes()).unwrap();
    std::fs::write(&docx_path, crate::io::save_bytes("leaf.docx", &source).unwrap()).unwrap();
    for input in [None, Some(&rtf_path), Some(&docx_path)] {
        let mut edit = editor("y");
        let note = edit.doc.add_part(PartKind::Footnote, Vec::new());
        if let Some(path) = input {
            run(&mut edit, "insert.textFromFile", json!({"path":path}));
        } else {
            edit.doc.add_part(PartKind::Comment, Vec::new());
            run(&mut edit, "edit.pasteSpecial", json!({"as":"rtf","rtf":SECTIONS}));
        }
        let sections = edit.doc.sections();
        if input.is_none() {
            assert_eq!(sections.len(), 2);
        }
        assert!(sections.len() >= 2 && sections[0].1.landscape);
        assert_eq!(edit.doc.parts[&note].kind, PartKind::Footnote);
        for (index, props) in sections {
            assert_eq!((props.headers, props.footers, props.title_page), Default::default(), "{index}");
        }
    }
}

#[test]
fn paste_special_exports_the_payload_choice_and_keeps_bold_in_html_and_rtf() {
    let mut edit = editor("x");
    let html = "<p>low <b>high</b></p>";
    let plain = "low high";
    let choices = run(&mut edit, "edit.pasteSpecial", json!({"html":html,"text":plain}));
    let available: Vec<_> = choices["formats"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert_eq!(available, ["html", "text"]);
    run(&mut edit, "edit.pasteSpecial", json!({"as":"html","html":html}));
    assert_eq!(text(&edit), "xlow high");
    assert!(!bold_at(&edit, 0, 2) && bold_at(&edit, 0, 6));

    for (args, expected, unbold) in [
        (json!({"as":"html","text":"<b>up</b> down</p>"}), "up down", Some(4)),
        (json!({"as":"rtf","rtf":r"{\rtf1\ansi {\b strong}\b0  after}"}), "strong", None),
    ] {
        let mut page = s();
        run(&mut page, "edit.pasteSpecial", args);
        if let Some(at) = unbold {
            assert_eq!(text(&page), expected);
            assert!(!bold_at(&page, 0, at));
        } else {
            assert!(text(&page).starts_with(expected));
        }
        assert!(bold_at(&page, 0, 0));
    }
    for format in ["rtf", "invalid"] {
        assert!(edit.run("edit.pasteSpecial", &json!({"as":format,"text":"plain"})).is_err());
    }
    assert!(edit.run("edit.pasteSpecial", &json!({"as":"text","text":"a".repeat(crate::cmd::paste::MAX_PASTE_BYTES + 1)})).is_err());
}

#[test]
fn tracked_html_paste_keeps_the_list_definition() {
    let mut edit = s();
    run(&mut edit, "review.trackChanges", json!({"value":true}));
    run(&mut edit, "edit.pasteSpecial", json!({"as":"html","html":"<ul><li>oak</li><li>pine</li></ul>"}));
    assert!(text(&edit).starts_with("oak\npine"));
    assert!(!run(&mut edit, "review.changes", json!({})).as_array().unwrap().is_empty());
    let list = row(&edit, 0).props.numbering.unwrap();
    assert!(edit.doc.numbering.nums.iter().any(|n| n.id == list.num()));
    click(&mut edit, "review.acceptAll");
    assert!(text(&edit).starts_with("oak\npine"));
}
