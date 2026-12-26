//! Comparison contracts for plain replacements and formatted revisions.
use super::*;
use skaf_docs_model::{Path as BlockPath, para::Run};

const LINK: &str = "https://example.org/docs";

fn sample(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

fn first(editor: &Session) -> &Paragraph {
    editor.doc.body[0].as_para().expect("paragraph")
}

fn edit_first(editor: &mut Session) -> &mut Paragraph {
    editor.doc.para_mut(StoryRef::Body, &BlockPath::top(0)).unwrap()
}

fn attributes<'a>(editor: &'a Session, word: &str) -> &'a CharProps {
    let para = first(editor);
    let start = para.text.find(word).unwrap_or_else(|| panic!("missing {word:?} in {:?}", para.text));
    para.run_ranges()
        .find_map(|(span, props)| (span.contains(&start) && span.end >= start + word.len()).then_some(props))
        .unwrap_or_else(|| panic!("missing run for {word:?}"))
}

fn apply(editor: &mut Session, word: &str, action: &str) {
    editor.run("select.text", &json!({"text":word})).unwrap();
    let args = if action == "insert.link" { json!({"url":LINK}) } else { json!({}) };
    editor.run(action, &args).unwrap();
}

fn compare(editor: &mut Session, text: &str, level: &str) {
    editor.run("review.compare", &json!({"level":level,"text":text})).unwrap();
    assert_eq!(first(editor).final_text(), text);
}

fn compare_file(editor: &mut Session, updated: &Session, level: &str) {
    let workspace = tempfile::tempdir().unwrap();
    let docx = workspace.path().join("updated.docx");
    crate::io::save_path(&docx, &updated.doc).unwrap();
    editor.run("review.compare", &json!({"level":level,"path":docx})).unwrap();
}

#[test]
fn difference_boundaries_follow_selected_unit() {
    for (before, after, words, characters) in [
        ("The dog sat.", "The cat sat.", "=The |-dog |+cat |=sat.", "=The |-dog|+cat|= sat."),
        ("a cat ran", "a dog ran", "=a |-cat |+dog |=ran", "=a |-cat|+dog|= ran"),
        ("colour", "color", "-colour|+color", "=colo|-u|=r"),
        (
            "zawarta w dniu 01.09.2026 pomiędzy:",
            "zawarta w dniu 19.10.2026 pomiędzy:",
            "=zawarta w dniu |-01.09.2026 |+19.10.2026 |=pomiędzy:",
            "=zawarta w dniu |-01.09|+19.10|=.2026 pomiędzy:",
        ),
    ] {
        for (unit, expected) in [("character", characters), ("word", words)] {
            let mut editor = sample(before);
            compare(&mut editor, after, unit);
            let para = first(&editor);
            let actual = para
                .run_ranges()
                .map(|(span, props)| {
                    let marker = match (props.del.is_some(), props.ins.is_some()) {
                        (true, false) => '-',
                        (false, true) => '+',
                        (false, false) => '=',
                        _ => panic!("conflicting revision markers"),
                    };
                    format!("{marker}{}", &para.text[span])
                })
                .collect::<Vec<_>>()
                .join("|");
            assert_eq!(actual, expected, "{unit} comparison of {before:?}");
            editor.run("review.rejectAll", &json!({})).unwrap();
            assert_eq!(first(&editor).plain_text(), before);
        }
    }
}

#[test]
fn unformatted_revision_keeps_surrounding_styles_and_paragraph_metadata() {
    let mut editor = sample("blue green yellow");
    editor.run("para.style", &json!({"style":"Heading1"})).unwrap();
    editor.run("para.alignCenter", &json!({})).unwrap();
    apply(&mut editor, "blue", "format.bold");
    apply(&mut editor, "yellow", "format.italic");
    edit_first(&mut editor).mark.bold = Some(true);
    compare(&mut editor, "blue red yellow", "word");
    let result = first(&editor);
    assert_eq!(result.plain_text(), "blue green red yellow");
    assert_eq!(result.props.style.as_deref(), Some("Heading1"));
    assert!(result.props.align.is_some());
    assert_eq!(result.mark.bold, Some(true));
    assert_eq!(attributes(&editor, "blue").bold, Some(true));
    assert_eq!(attributes(&editor, "yellow").italic, Some(true));
    for word in ["green", "red"] {
        let style = attributes(&editor, word);
        assert_ne!(style.bold, Some(true));
        assert_ne!(style.italic, Some(true));
        assert_eq!(style.del.is_some(), word == "green");
        assert_eq!(style.ins.is_some(), word == "red");
    }
}

#[test]
fn removed_text_uses_its_own_style_even_at_an_empty_run_or_utf8_boundary() {
    for (before, after, leading, removed, level) in
        [("éä", "éö", "é", "ä", "character"), ("blue green yellow", "blue red yellow", "blue", "green", "word")]
    {
        for empty in [false, true] {
            let mut editor = sample(before);
            apply(&mut editor, leading, "format.bold");
            apply(&mut editor, removed, "format.italic");
            if empty {
                let para = edit_first(&mut editor);
                let at = para.text.find(removed).unwrap();
                let index = para.run_ranges().position(|(span, _)| span.start == at).unwrap();
                para.runs.insert(index, Run::new(0, CharProps { bold: Some(true), ..Default::default() }));
            }
            compare(&mut editor, after, level);
            let previous = attributes(&editor, removed);
            assert!(previous.del.is_some());
            assert_eq!(previous.italic, Some(true));
            assert_ne!(previous.bold, Some(true));
            editor.run("review.rejectAll", &json!({})).unwrap();
            assert_eq!(first(&editor).plain_text(), before);
            assert_eq!(attributes(&editor, leading).bold, Some(true));
            assert_eq!(attributes(&editor, removed).italic, Some(true));
        }
    }
}

#[test]
fn hyperlink_does_not_spread_to_adjacent_or_replacement_words() {
    for (before, after, replaced) in [("open guide now", "open notes now", true), ("guide for everyone", "guide notes for everyone", false)] {
        let mut editor = sample(before);
        apply(&mut editor, "guide", "insert.link");
        compare(&mut editor, after, "word");
        let anchor = attributes(&editor, "guide");
        assert_eq!(anchor.link.as_deref(), Some(LINK));
        assert_eq!(anchor.del.is_some(), replaced);
        let added = attributes(&editor, "notes");
        assert!(added.ins.is_some() && added.link.is_none());
        editor.run("review.rejectAll", &json!({})).unwrap();
        assert_eq!(attributes(&editor, "guide").link.as_deref(), Some(LINK));
    }
}

#[test]
fn inline_media_stays_addressable_until_the_deletion_is_accepted() {
    for (decision, count) in [("review.rejectAll", 1), ("review.acceptAll", 0)] {
        let mut editor = sample("begin image end");
        editor.run("caret.set", &json!({"pos":Pos::body(0,"begin image ".len())})).unwrap();
        let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        editor.run("insert.picture", &json!({"data":pixel})).unwrap();
        assert_eq!(first(&editor).objects.len(), 1);
        compare(&mut editor, "begin caption end", "word");
        let paragraph = first(&editor);
        assert_eq!(paragraph.objects.len(), 1);
        let positions = paragraph.object_offsets();
        assert_eq!(positions.len(), 1);
        assert!(paragraph.props_of_char(positions[0]).del.is_some());
        editor.run(decision, &json!({})).unwrap();
        assert_eq!(first(&editor).objects.len(), count);
        assert_eq!(first(&editor).object_offsets().len(), count);
    }
}

#[test]
fn formatted_revision_controls_the_style_of_matched_runs() {
    for (old, new) in [(Some("format.bold"), None), (None, Some("format.bold")), (Some("insert.link"), None), (None, Some("insert.link"))] {
        let mut editor = sample("Check the map today.");
        let mut revision = sample("Check the map tomorrow.");
        if let Some(action) = old {
            apply(&mut editor, "map", action);
        }
        if let Some(action) = new {
            apply(&mut revision, "map", action);
        }
        compare_file(&mut editor, &revision, "word");
        assert!(attributes(&editor, "today.").del.is_some());
        assert!(attributes(&editor, "tomorrow.").ins.is_some());
        for accept in [false, true] {
            if accept {
                editor.run("review.acceptAll", &json!({})).unwrap();
                assert_eq!(first(&editor).plain_text(), "Check the map tomorrow.");
            }
            let style = attributes(&editor, "map");
            assert_eq!(style.bold == Some(true), new == Some("format.bold"));
            assert_eq!(style.link.as_deref(), (new == Some("insert.link")).then_some(LINK));
        }
    }
}

#[test]
fn dropping_a_heading_does_not_turn_an_append_into_a_wholesale_replacement() {
    let mut editor = sample("Chapter");
    editor.run("para.style", &json!({"style":"Heading1"})).unwrap();
    compare_file(&mut editor, &sample("Chapter one"), "character");
    assert_ne!(first(&editor).props.style.as_deref(), Some("Heading1"));
    let base = attributes(&editor, "Chapter");
    assert!(base.ins.is_none() && base.del.is_none());
    assert!(attributes(&editor, " one").ins.is_some());
}

#[test]
fn import_keeps_numbering_when_the_revised_file_reuses_a_list_id_for_bullets() {
    fn list(editor: &mut Session, start: usize, end: usize, style: &str) {
        let length = editor.doc.body[end].as_para().unwrap().len();
        editor.run("select.range", &json!({"anchor":Pos::body(start,0),"focus":Pos::body(end,length)})).unwrap();
        editor.run(style, &json!({})).unwrap();
    }
    let mut editor = sample("Plan\nBuy supplies\nPaint wall");
    let mut revision = sample("Materials\nPlan\nBuy supplies\nPaint wall twice");
    list(&mut editor, 1, 2, "para.numbering");
    list(&mut revision, 0, 0, "para.bullets");
    list(&mut revision, 2, 3, "para.numbering");
    let id = editor.doc.body[1].as_para().unwrap().props.numbering.unwrap().num();
    compare_file(&mut editor, &revision, "word");
    for text in ["Buy supplies", "twice"] {
        let para = editor.doc.body.iter().filter_map(|item| item.as_para()).find(|para| para.final_text().contains(text)).unwrap();
        assert_eq!(para.props.numbering.unwrap().num(), id);
    }
    let definition = editor.doc.numbering.num(id).unwrap().abstract_id;
    let levels = &editor.doc.numbering.abstracts.iter().find(|entry| entry.id == definition).unwrap().levels;
    assert_ne!(levels[0].text, "•");
}
