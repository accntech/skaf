//! Exercise paragraph direction, visual movement and complex-script formatting through editor commands.

use crate::{Selection, Session};
use serde_json::{Value, json};
use skaf_docs_model::{Document, Paragraph, Path, Pos, StoryRef, props::Align};
use std::sync::Arc;

fn edit(editor: &mut Session, action: &str, options: Value) -> Value {
    let result = editor.run(action, &options);
    assert!(result.is_ok(), "{action}: {result:?}");
    result.unwrap_or_default()
}

fn press(editor: &mut Session, key: &str) {
    edit(editor, key, json!({}));
}

fn editor(text: &str, right_to_left: bool) -> Session {
    let mut editor = Session::new(Document::new());
    edit(&mut editor, "document.setText", json!({"text":text}));
    if right_to_left {
        for action in ["select.all", "para.rtl", "caret.docStart"] {
            press(&mut editor, action);
        }
    }
    editor
}

fn paragraph(doc: &Document, index: usize) -> &Paragraph {
    doc.para(StoryRef::Body, &Path::top(index)).unwrap()
}

fn cursor(editor: &mut Session) -> f32 {
    editor.layout().caret(&editor.sel.drag.end).unwrap().x
}

fn margins(editor: &Session) -> (f32, f32) {
    let page = &editor.doc.last_section;
    (page.margin_left, page.page_w - page.margin_right)
}

fn move_cursor(editor: &mut Session, offset: usize) {
    editor.sel = Selection::caret(Pos::body(0, offset));
}

fn reopen(editor: &Session) -> Document {
    let data = crate::io::save_bytes("sample.docx", &editor.doc).unwrap();
    crate::io::open_bytes("sample.docx", &data).unwrap()
}

#[test]
fn reading_direction_commands_preserve_existing_alignment() {
    let mut doc = editor("کتاب تازه\nAppendix", false);
    press(&mut doc, "para.alignCenter");
    for (action, option, direction) in [("para.rtl", json!({}), true), ("para.ltr", json!({}), false), ("para.ltr", json!({"value":false}), true)] {
        edit(&mut doc, action, option);
        let props = &paragraph(&doc.doc, 0).props;
        assert_eq!((props.bidi, props.align), (Some(direction), Some(Align::Center)));
    }
    let mut fresh = editor("نوشته", true);
    let (_, right) = margins(&fresh);
    let caret = cursor(&mut fresh);
    assert!((caret - right).abs() < 0.5, "{caret} vs {right}");
}

#[test]
fn physical_alignment_buttons_and_logical_values_resolve_in_paragraph_coordinates() {
    let text = "کتاب فارسی";
    let mut doc = editor(text, true);
    for (action, value, expected) in [
        ("para.alignLeft", json!({}), Align::Right),
        ("para.alignRight", json!({}), Align::Left),
        ("para.alignRight", json!({}), Align::Left),
        ("para.align", json!({"value":"end"}), Align::Right),
        ("para.align", json!({"value":"right"}), Align::Left),
    ] {
        edit(&mut doc, action, value);
        assert_eq!(paragraph(&doc.doc, 0).props.align, Some(expected));
        if action == "para.alignLeft" {
            let (left, _) = margins(&doc);
            let end = doc.layout().caret(&Pos::body(0, text.len())).unwrap().x;
            assert!((end - left).abs() < 0.5, "{end} vs {left}");
        }
    }
}

#[test]
fn mixed_direction_dialog_applies_physical_indents_per_paragraph_in_one_edit() {
    let mut doc = editor("عنوان\nDetails", false);
    for action in ["caret.docStart", "para.rtl", "select.all"] {
        press(&mut doc, action);
    }
    let depth = doc.undo_depth();
    edit(&mut doc, "para.set", json!({"props":{"spaceAfter":8},"onPage":{"align":"left","left":42}}));
    assert_eq!(doc.undo_depth(), depth + 1);
    for (index, direction) in [(0, true), (1, false)] {
        let style = &paragraph(&doc.doc, index).props;
        let (physical_left, physical_right) =
            if direction { (style.indent_right, style.indent_left) } else { (style.indent_left, style.indent_right) };
        assert_eq!((physical_left, physical_right, style.space_after), (Some(42.), None, Some(8.)));
        assert_eq!(style.align.map(|a| a.visual(direction)), Some(Align::Left));
    }
    edit(&mut doc, "para.set", json!({"props":{"bidi":true},"onPage":{"right":16}}));
    let later = &paragraph(&doc.doc, 1).props;
    assert_eq!((later.bidi, later.indent_left, later.indent_right), (Some(true), Some(16.), None));
    assert!(doc.run("para.set", &json!({"props":{},"onPage":{"align":"middle"}})).is_err());
    for _ in 0..2 {
        press(&mut doc, "edit.undo");
    }
    assert_eq!(doc.undo_depth(), depth);
    assert_eq!(
        (paragraph(&doc.doc, 0).props.align, paragraph(&doc.doc, 0).props.indent_right, paragraph(&doc.doc, 1).props.indent_left),
        (None, None, None)
    );
}

#[test]
fn persian_characters_preserve_complex_script_font_size_and_bold_through_docx() {
    let mut doc = editor("دوست خوب", true);
    press(&mut doc, "select.all");
    press(&mut doc, "format.bold");
    edit(&mut doc, "format.size", json!({"size":19}));
    edit(&mut doc, "format.font", json!({"name":"Vazirmatn"}));
    let round_tripped = reopen(&doc);
    for model in [&doc.doc, &round_tripped] {
        let text = paragraph(model, 0);
        let resolved = model.styles.resolve_char(None, text.props_of_char(0)).complex();
        assert_eq!((resolved.font.as_str(), resolved.size, resolved.bold), ("Vazirmatn", 19., true));
        assert_eq!(text.props.bidi, Some(true));
    }
}

#[test]
fn font_size_and_boolean_commands_override_complex_script_inheritance() {
    let mut doc = editor("בוקר ABC", true);
    let text = &mut Arc::make_mut(&mut doc.doc.styles).default_chr;
    text.size_cs = Some(32.);
    text.bold_cs = Some(true);
    text.italic_cs = Some(true);
    press(&mut doc, "select.all");
    for property in ["format.bold", "format.italic"] {
        edit(&mut doc, property, json!({"value":false}));
    }
    for (action, argument, size) in [
        ("format.size", json!({"size":18}), 18.),
        ("format.growFont", json!({}), 20.),
        ("format.shrinkFont", json!({}), 18.),
        ("format.growFont1", json!({}), 19.),
        ("format.shrinkFont1", json!({}), 18.),
    ] {
        edit(&mut doc, action, argument);
        let direct = paragraph(&doc.doc, 0).props_of_char(0);
        assert_eq!((direct.size_cs, direct.bold_cs, direct.italic_cs), (Some(size), Some(false), Some(false)));
        let saved = reopen(&doc);
        let resolved = saved.styles.resolve_char(None, paragraph(&saved, 0).props_of_char(0)).complex();
        assert_eq!((resolved.size, resolved.bold, resolved.italic), (size, false, false));
    }
    for (data, expected) in [
        (json!({"size":10,"bold":true,"italic":true}), (10., 10., true, true)),
        (json!({"size":12,"sizeCs":18,"bold":true,"boldCs":false,"italic":true,"italicCs":false}), (12., 18., false, false)),
    ] {
        edit(&mut doc, "format.set", json!({"props":data}));
        let c = paragraph(&doc.doc, 0).props_of_char(0);
        assert_eq!((c.size, c.size_cs, c.bold_cs, c.italic_cs), (Some(expected.0), Some(expected.1), Some(expected.2), Some(expected.3)));
    }
}

#[test]
fn font_buttons_toggle_the_emphasis_shown_in_tagged_thai_and_hebrew_runs() {
    for (sample, rtl) in [("ข้อความ", false), ("בוקר", true)] {
        let mut doc = editor(sample, rtl);
        let text = doc.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        for run in &mut text.runs {
            let style = &mut run.props;
            style.bold = Some(true);
            style.italic = Some(true);
            if rtl {
                style.rtl = Some(true);
                style.bold_cs = Some(false);
                style.italic_cs = Some(false);
            } else {
                style.cs = Some(true);
            }
        }
        press(&mut doc, "select.all");
        let state = edit(&mut doc, "format.state", json!({}));
        for property in ["bold", "italic"] {
            assert_eq!(state[property].as_bool(), Some(false), "{sample} {property}");
            press(&mut doc, &format!("format.{property}"));
        }
        let style = paragraph(&doc.doc, 0).props_of_char(0);
        assert_eq!((style.bold_cs, style.italic_cs), (Some(true), Some(true)));
        if rtl {
            assert_eq!((style.bold, style.italic), (Some(true), Some(true)));
        }
        let state = edit(&mut doc, "format.state", json!({}));
        assert_eq!((state["bold"].as_bool(), state["italic"].as_bool()), (Some(true), Some(true)));
    }
}

#[test]
fn visual_rtl_arrow_keys_cross_lines_and_collapse_extended_selection() {
    let first = "سلام دنیا";
    let mut doc = editor(first, true);
    let rightmost = cursor(&mut doc);
    press(&mut doc, "caret.left");
    assert!(doc.sel.drag.end.off > 0 && cursor(&mut doc) < rightmost);
    for _ in 0..2 {
        press(&mut doc, "caret.right");
        assert_eq!(doc.sel.drag.end.off, 0);
    }

    let mut doc = editor(&format!("{first}\nپایان"), true);
    let mut moves = 0;
    while doc.sel.drag.end.path.last() == 0 && moves < 40 {
        press(&mut doc, "caret.left");
        moves += 1;
    }
    assert!(moves <= first.chars().count() + 1, "{moves} moves");
    assert_eq!((doc.sel.drag.end.path.last(), doc.sel.drag.end.off), (1, 0));
    press(&mut doc, "caret.docStart");
    edit(&mut doc, "caret.left", json!({"extend":true}));
    let (left, right) = doc.sel.ordered();
    assert_eq!(left.off, 0);
    let logical_end = right.off;
    assert!(logical_end > 0);
    press(&mut doc, "caret.left");
    assert_eq!(doc.sel.drag.end.off, logical_end);
}

fn with_hidden_deletion(text: &str, removed: &str) -> Session {
    let mut doc = editor(text, true);
    edit(&mut doc, "review.trackChanges", json!({"value":true}));
    edit(&mut doc, "select.text", json!({"text":removed}));
    press(&mut doc, "text.delete");
    edit(&mut doc, "review.markup", json!({"value":"noMarkup"}));
    doc
}

#[test]
fn visual_rtl_arrow_motion_uses_only_visible_stops_after_hiding_a_deletion() {
    let source = "אבגדה";
    let mut doc = with_hidden_deletion(source, "בגד");
    let first_stop = "א".len();
    let last_stop = "אבגד".len();
    for (key, anchor, destination, movement) in [("caret.left", 0, source.len(), -1.), ("caret.right", source.len(), 0, 1.)] {
        move_cursor(&mut doc, anchor);
        let before = cursor(&mut doc);
        press(&mut doc, key);
        let middle = cursor(&mut doc);
        assert!((middle - before) * movement > 0.01);
        assert!(doc.sel.drag.end.off <= first_stop || doc.sel.drag.end.off >= last_stop);
        press(&mut doc, key);
        assert!((cursor(&mut doc) - middle) * movement > 0.01);
        assert_eq!(doc.sel.drag.end.off, destination);
    }
}

#[test]
fn mixed_direction_arrow_right_walks_the_page_to_the_last_logical_offset() {
    let content = "xy سلام pq";
    let mut doc = editor(content, false);
    let mut previous = cursor(&mut doc);
    for _ in 0..30 {
        let pos = doc.sel.drag.end.clone();
        press(&mut doc, "caret.right");
        if doc.sel.drag.end == pos {
            break;
        }
        let current = cursor(&mut doc);
        assert!(current > previous, "{previous} -> {current}");
        previous = current;
    }
    assert_eq!(doc.sel.drag.end.off, content.len());
}

#[test]
fn control_arrow_movement_follows_rtl_word_order() {
    let mut doc = editor("یک دو سه", true);
    press(&mut doc, "caret.wordLeft");
    assert!(doc.sel.drag.end.off > 0);
    press(&mut doc, "caret.wordRight");
    assert_eq!(doc.sel.drag.end.off, 0);
}

#[test]
fn control_arrows_skip_a_deleted_word_in_both_directions() {
    let mut doc = with_hidden_deletion("אב גדה וז", "גדה ");
    let after = "אב גדה ".len();
    move_cursor(&mut doc, 0);
    for (action, offset) in [("caret.wordLeft", after), ("caret.wordRight", 0)] {
        press(&mut doc, action);
        assert_eq!(doc.sel.drag.end.off, offset);
    }
}

#[test]
fn inserting_persian_english_and_digits_keeps_logical_text_and_page_caret() {
    let mut doc = editor("", true);
    let chunks = ["درود", " ", "Studio North", " ", "۱۴۰۲"];
    for chunk in chunks {
        edit(&mut doc, "text.insert", json!({"text":chunk}));
    }
    assert_eq!(doc.doc.plain_text(StoryRef::Body), chunks.concat());
    let (left, right) = margins(&doc);
    assert!((left..right).contains(&cursor(&mut doc)));
    edit(&mut doc, "select.text", json!({"text":chunks[0]}));
    assert_eq!(doc.selected_text(), chunks[0]);
}

#[test]
fn repeated_explicit_alignment_commands_are_idempotent_in_both_directions() {
    for rtl in [false, true] {
        let mut doc = editor("نوشته", rtl);
        for (value, expected) in [("center", Align::Center), ("right", Align::Right), ("left", Align::Left)] {
            for _ in 0..2 {
                edit(&mut doc, "para.align", json!({"value":value}));
                assert_eq!(paragraph(&doc.doc, 0).props.align.unwrap_or_default().visual(rtl), expected);
            }
        }
    }
}

#[test]
fn sorani_typing_autodetects_rtl_and_keeps_the_caret_toward_the_right_margin() {
    let mut doc = Session::new(Document::new());
    let mut positions = Vec::new();
    for scalar in "من ناوم هێڤاره".chars() {
        edit(&mut doc, "text.insert", json!({"text":scalar.to_string()}));
        let x = cursor(&mut doc);
        assert!(x > 400., "{scalar}: x={x}");
        positions.push(x);
    }
    assert!(positions.last().unwrap() < positions.first().unwrap());
    assert_eq!(paragraph(&doc.doc, 0).props.bidi, Some(true));
}

fn saved_run_directions(doc: &Session) -> Vec<(bool, String)> {
    let bytes = crate::io::save_bytes("sample.docx", &doc.doc).unwrap();
    let limits = skaf_docs_archive::Limits::new(1000, 16 << 20);
    let raw = skaf_docs_archive::Archive::open(&bytes, limits).unwrap().read("word/document.xml", 4 << 20).unwrap().unwrap();
    let xml = std::str::from_utf8(&raw).unwrap();
    let body = xml.split_once("<w:body>").unwrap().1;
    let first = body.split_once("</w:p>").unwrap().0;
    first
        .match_indices("<w:r>")
        .map(|(open, token)| {
            let run = first[open + token.len()..].split_once("</w:r>").unwrap().0;
            let directional = run.contains("<w:rtl/>");
            let text = run
                .match_indices("<w:t")
                .filter_map(|(start, token)| {
                    let suffix = &run[start + token.len()..];
                    if !suffix.starts_with([' ', '>']) {
                        return None;
                    }
                    let inside = suffix.split_once('>')?.1;
                    Some(inside.split_once("</w:t>")?.0)
                })
                .collect();
            (directional, text)
        })
        .collect()
}

fn reopened_hebrew(left: &str, right: &str) -> Session {
    let mut doc = Session::new(reopen(&editor(&format!("{left} {right}"), true)));
    assert!(paragraph(&doc.doc, 0).runs.iter().all(|r| r.props.rtl == Some(true)));
    move_cursor(&mut doc, left.len() + 1);
    doc
}

fn assert_latin_run(runs: &[(bool, String)], expected: &str) {
    assert!(runs.iter().any(|(rtl, text)| !rtl && text == expected), "{runs:?}");
    assert!(runs.iter().all(|(rtl, text)| !rtl || !text.chars().any(|char| char.is_ascii_alphanumeric())), "{runs:?}");
}

#[test]
fn latin_typing_in_reopened_hebrew_writes_its_own_ltr_run_and_text_order() {
    let mut doc = reopened_hebrew("ימין", "שמאל");
    edit(&mut doc, "text.insert", json!({"text":"North Lab 2027 "}));
    let runs = saved_run_directions(&doc);
    assert_latin_run(&runs, "North Lab 2027");
    assert_eq!(runs.iter().map(|(_, text)| text.as_str()).collect::<String>(), "ימין North Lab 2027 שמאל");
}

#[test]
fn latin_link_runs_preserve_direction_while_the_adjacent_hebrew_caret_keeps_its_language() {
    let mut doc = reopened_hebrew("ימין", "שמאל");
    edit(&mut doc, "insert.link", json!({"url":"https://manual.example.invalid","text":"Studio guide"}));
    assert_latin_run(&saved_run_directions(&doc), "Studio guide");
    move_cursor(&mut doc, "ימ".len());
    doc.pending = None;
    assert_eq!(doc.caret_props().rtl, Some(true));
    let typing = doc.typing_props();
    assert_eq!((typing.rtl, typing.lang_bidi.as_deref()), (None, Some("he-IL")));
}

#[test]
fn rtl_table_style_and_style_editor_keep_complex_script_emphasis_rules() {
    let mut doc = Session::new(Document::new());
    edit(&mut doc, "insert.table", json!({"rows":2,"cols":2,"style":"Grid Table 4 – Blue"}));
    edit(&mut doc, "para.rtl", json!({"value":true}));
    edit(&mut doc, "text.insert", json!({"text":"القائمة"}));
    let reopened = reopen(&doc);
    let selected = reopened.styles.table_style("GridTable4AccentBlue").unwrap();
    for props in [&selected.parts.header_chr, &selected.parts.first_col_chr] {
        assert_eq!((props.bold, props.bold_cs), (Some(true), Some(true)));
    }
    let modify = |doc: &mut Session, style, chr| {
        edit(doc, "styles.modify", json!({"style":style,"chr":chr}));
    };
    for (change, expected) in [
        (json!({"bold":true,"italic":true}), [true, true, true, true]),
        (json!({"bold":true,"boldCs":false,"italic":false}), [true, false, false, false]),
        (json!({"bold":true}), [true, false, false, false]),
    ] {
        modify(&mut doc, "Heading 1", change);
        let c = &doc.doc.styles.get("Heading1").unwrap().chr;
        assert_eq!([c.bold, c.bold_cs, c.italic, c.italic_cs], expected.map(Some));
    }
    modify(&mut doc, "TOC Heading", json!({"font":"Georgia","bold":true}));
    assert_eq!(doc.doc.styles.get("TOCHeading").unwrap().chr.bold_cs, None);
    let defaults = &mut Arc::make_mut(&mut doc.doc.styles).default_chr;
    (defaults.italic, defaults.italic_cs) = (Some(true), Some(false));
    modify(&mut doc, "Normal", json!({"italic":true}));
    assert_eq!(doc.doc.styles.get("Normal").unwrap().chr.italic_cs, None);
}
