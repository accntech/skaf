use super::*;
use skaf_docs_model::{
    CharProps, Paragraph, Path,
    para::OBJ,
    props::{Border, Underline},
};

fn draft(value: &str) -> Session {
    let mut page = s();
    run(&mut page, "document.setText", json!({"text":value}));
    page
}

fn type_text(edit: &mut Session, input: &str) {
    run(edit, "text.insert", json!({"text":input,"raw":true}));
}

fn cd(edit: &mut Session, path: Vec<u32>, off: usize) {
    run(edit, "caret.set", json!({"pos":Pos::new(StoryRef::Body, Path(path), off)}));
}

fn line(edit: &Session, index: usize) -> &Paragraph {
    edit.doc.para_at(&Pos::body(index, 0)).unwrap()
}

fn command(edit: &mut Session, name: &str) {
    run(edit, name, json!({}));
}

#[test]
fn deleting_text_and_paragraph_boundaries_updates_the_document() {
    let mut page = s();
    type_text(&mut page, "def");
    command(&mut page, "text.backspace");
    assert_eq!(text(&page), "de");
    command(&mut page, "text.newParagraph");
    type_text(&mut page, "fg");
    command(&mut page, "caret.home");
    command(&mut page, "text.backspace");
    assert_eq!(text(&page), "Defg");
    command(&mut page, "caret.docStart");
    command(&mut page, "text.delete");
    assert_eq!(text(&page), "efg");
    command(&mut page, "caret.docEnd");
    command(&mut page, "text.deleteWordBack");
    assert!(text(&page).is_empty());
}

#[test]
fn backspace_walks_into_the_last_cell_of_a_nested_table() {
    let mut page = s();
    run(&mut page, "table.quick", json!({"kind":"matrix"}));
    let parent = vec![1, 1, 1];
    cd(&mut page, [parent.as_slice(), &[0]].concat(), 0);
    run(&mut page, "insert.table", json!({"rows":2,"cols":3}));
    let container = &page.doc.body[1].as_table().unwrap().rows[1].cells[1].blocks;
    let at = container.iter().position(|block| block.as_table().is_some()).unwrap() as u32;
    assert!(container.get(at as usize + 1).is_some_and(|b| b.as_para().is_some()));
    cd(&mut page, [parent.as_slice(), &[at + 1]].concat(), 0);
    command(&mut page, "text.backspace");
    assert_eq!(page.sel.drag.end.path.0, [parent.as_slice(), &[at, 1, 2, 0]].concat());
}

#[test]
fn character_formatting_can_be_selected_or_armed_for_the_next_character() {
    let mut page = draft("add soft edge");
    run(&mut page, "select.text", json!({"text":"soft"}));
    for value in [true, false] {
        command(&mut page, "format.bold");
        let props = line(&page, 0);
        assert_eq!(props.props_of_char(5).bold, Some(value));
        assert_eq!(props.props_of_char(0).bold, None);
    }
    cd(&mut page, vec![0], 11);
    command(&mut page, "format.italic");
    for (at, on) in [(8, None), (9, Some(true)), (12, Some(true))] {
        assert_eq!(line(&page, 0).props_of_char(at).italic, on);
    }

    let mut page = s();
    type_text(&mut page, "x ");
    command(&mut page, "format.bold");
    type_text(&mut page, "y");
    assert_eq!(line(&page, 0).props_of_char(0).bold, None);
    assert_eq!(line(&page, 0).props_of_char(2).bold, Some(true));
}

#[test]
fn mixed_run_toggles_use_the_first_character_in_document_order() {
    let is_on: [(&str, fn(&CharProps) -> bool); 3] = [
        ("format.bold", |p| p.bold == Some(true)),
        ("format.italic", |p| p.italic == Some(true)),
        ("format.underline", |p| p.underline.is_some_and(|u| u != Underline::None)),
    ];
    for (name, test) in is_on {
        for (formatted, start, end, set, expected) in [
            (0..3, 2, 5, None, 0b0000011),
            (0..3, 0, 7, None, 0),
            (0..3, 1, 7, None, 1),
            (0..3, 5, 2, None, 0b0000011),
            (0..3, 7, 0, None, 0),
            (4..7, 0, 7, None, 0b1111111),
            (0..3, 0, 7, Some(true), 0b1111111),
            (4..7, 0, 7, Some(false), 0),
        ] {
            let mut page = draft("Fox den");
            select(&mut page, (0, formatted.start), (0, formatted.end));
            run(&mut page, name, json!({"value":true}));
            select(&mut page, (0, start), (0, end));
            let args = match set {
                Some(value) => json!({"value":value}),
                None => json!({}),
            };
            run(&mut page, name, args);
            let row = line(&page, 0);
            let actual = (0..7).fold(0, |mask, i| mask | usize::from(test(row.props_of_char(i))) << i);
            assert_eq!(actual, expected, "{name}, {start}..{end}, {set:?}");
        }
    }
}

#[test]
fn empty_marks_do_not_choose_the_toggle_state() {
    for first_bold in [false, true] {
        let mut page = draft("\nzen");
        page.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.bold = Some(!first_bold);
        select(&mut page, (1, 0), (1, 3));
        run(&mut page, "format.bold", json!({"value":first_bold}));
        select(&mut page, (0, 0), (1, 3));
        command(&mut page, "format.bold");
        assert_eq!(line(&page, 1).props_of_char(0).bold, Some(!first_bold));
    }
}

#[test]
fn the_same_toggle_rule_applies_to_text_boxes_columns_and_caret_words() {
    for (first_bold, leading_empty) in [(true, false), (false, false), (false, true)] {
        let mut page = s();
        let id = run(&mut page, "insert.textBox", json!({}))["story"].as_u64().unwrap() as u32;
        let story = StoryRef::part(id);
        if leading_empty {
            page.doc.para_mut(story, &Path::top(0)).unwrap().mark.bold = Some(true);
            command(&mut page, "text.newParagraph");
        }
        type_text(&mut page, "uv");
        let key = Path::top(usize::from(leading_empty));
        let at = |off| Pos::new(story, key.clone(), off);
        for (i, value) in [(0, first_bold), (1, !first_bold)] {
            run(&mut page, "select.range", json!({"anchor":at(i),"focus":at(i+1)}));
            run(&mut page, "format.bold", json!({"value":value}));
        }
        let stop = page.doc.text_box_anchor(id).unwrap();
        let start = Pos { off: stop.off - OBJ.len_utf8(), ..stop.clone() };
        run(&mut page, "select.range", json!({"anchor":start,"focus":stop}));
        command(&mut page, "format.bold");
        let row = page.doc.para(story, &key).unwrap();
        for byte in 0..2 {
            assert_eq!(row.props_of_char(byte).bold == Some(true), !first_bold);
        }
    }

    for bold_row in [0, 1] {
        for backwards in [false, true] {
            let mut page = column_doc();
            select(&mut page, (bold_row, 2), (bold_row, 4));
            run(&mut page, "format.bold", json!({"value":true}));
            let mut ends = [Pos::body(0, 2), Pos::body(2, 4)];
            if backwards {
                ends.reverse();
            }
            run(&mut page, "select.column", json!({"anchor":ends[0],"focus":ends[1]}));
            command(&mut page, "format.bold");
            assert!((0..3).all(|i| (line(&page, i).props_of_char(2).bold == Some(true)) == (bold_row != 0)));
        }
    }

    for column in [false, true] {
        let mut page = draft("Oar");
        select(&mut page, (0, 0), (0, 1));
        run(&mut page, "format.bold", json!({"value":true}));
        cd(&mut page, vec![0], 1);
        if column {
            command(&mut page, "select.column");
        }
        command(&mut page, "format.bold");
        assert!((0..3).all(|i| line(&page, 0).props_of_char(i).bold == Some(true)));
    }
}

#[test]
fn apostrophes_belong_to_word_selection_and_thesaurus_preserves_quotes() {
    for (source, byte, expected) in [("can’t wait", 1, "can’t"), ("the cats’ mat", 5, "cats’"), ("’twas late", 4, "’twas")] {
        let mut page = draft(source);
        cd(&mut page, vec![0], byte);
        command(&mut page, "format.bold");
        let paragraph = line(&page, 0);
        let bold: String = paragraph.text.char_indices().filter(|&(at, _)| paragraph.props_of_char(at).bold == Some(true)).map(|(_, c)| c).collect();
        assert_eq!(bold, expected);
    }
    let mut page = draft("can’t wait");
    cd(&mut page, vec![0], 1);
    command(&mut page, "select.word");
    let (start, end) = page.sel.ordered();
    assert_eq!((start.off, end.off), (0, "can’t ".len()));
    let mut page = draft("one ‘good’ thing");
    cd(&mut page, vec![0], 9);
    let lookup = run(&mut page, "review.thesaurus", json!({}));
    assert_eq!(lookup["word"], "good");
    assert!(lookup["synonyms"].as_array().is_some_and(|v| !v.is_empty()));
    for (source, at, expected) in [
        ("one ‘good’ thing", 9, "one ‘fine’ thing"),
        ("one 'good' thing", 7, "one 'fine' thing"),
        ("one good thing", 6, "one fine thing"),
        ("can’t wait", 1, "fine wait"),
    ] {
        let mut page = draft(source);
        cd(&mut page, vec![0], at);
        let (anchor, focus) = crate::cmd::review::thesaurus_word(&page).unwrap();
        page.set_selection(crate::Selection::new(anchor, focus));
        type_text(&mut page, "fine");
        assert_eq!(text(&page), expected);
    }
}

#[test]
fn border_toggle_and_explicit_state_survive_docx_round_trip() {
    let mut page = draft("ink some text");
    run(&mut page, "select.text", json!({"text":"some"}));
    for (args, border) in [
        (json!({}), Some(Border::single(0.5))),
        (json!({}), None),
        (json!({"value":true}), Some(Border::single(0.5))),
        (json!({"value":true}), Some(Border::single(0.5))),
        (json!({"value":false}), None),
    ] {
        run(&mut page, "format.border", args);
        let row = line(&page, 0);
        assert_eq!(row.props_of_char(5).border, border);
        assert_eq!(row.props_of_char(0).border, None);
        let rebuilt = skaf_docs_docx::read(&skaf_docs_docx::write(&page.doc).unwrap()).unwrap();
        assert_eq!(rebuilt.para_at(&Pos::body(0, 0)).unwrap().props_of_char(5).border.is_some(), border.is_some());
    }
}

#[test]
fn heading_followers_and_list_exit_obey_paragraph_boundaries() {
    let mut page = s();
    type_text(&mut page, "Chapter");
    command(&mut page, "para.heading1");
    command(&mut page, "text.newParagraph");
    assert_eq!(para_style(&page, 1).as_deref(), Some("Normal"));
    command(&mut page, "para.bullets");
    for item in ["spruce", "cedar"] {
        type_text(&mut page, item);
        command(&mut page, "text.newParagraph");
    }
    let list_id = |edit: &Session, index| line(edit, index).props.numbering.map(|n| n.num()).unwrap_or_default();
    assert_ne!(list_id(&page, 1), 0);
    assert_eq!(list_id(&page, 1), list_id(&page, 2));
    command(&mut page, "text.newParagraph");
    assert_eq!(list_id(&page, 3), 0);
    for input in ["1.", " "] {
        run(&mut page, "text.insert", json!({"text":input}));
    }
    assert_ne!(list_id(&page, 3), 0);
    for style in ["para.heading1", "para.heading2", "para.normal"] {
        let mut page = draft("list text");
        command(&mut page, "para.bullets");
        assert_ne!(list_id(&page, 0), 0);
        command(&mut page, style);
        assert_eq!(list_id(&page, 0), 0);
    }
}

const SAMPLE: &str = "read this map, then walk down the road";
const EMPHASIS: (Option<f32>, bool, Option<bool>) = (Some(23.), true, Some(true));
const PLAIN: (Option<f32>, bool, Option<bool>) = (None, false, None);

fn appearance(style: &CharProps) -> (Option<f32>, bool, Option<bool>) {
    (style.size, style.color.is_some(), style.bold)
}

fn render_format(page: &mut Session, block: usize, end: usize) {
    select(page, (block, 0), (block, end));
    for (name, args) in [("format.size", json!({"size":23})), ("format.color", json!({"color":"1155AA"})), ("format.bold", json!({"value":true}))] {
        run(page, name, args);
    }
}

fn format_at(page: &Session, block: usize, at: usize) -> (Option<f32>, bool, Option<bool>) {
    appearance(line(page, block).props_of_char(at))
}

#[test]
fn heading_reset_counts_characters_and_includes_the_paragraph_mark() {
    for all in [true, false] {
        let mut page = draft(SAMPLE);
        render_format(&mut page, 0, 4);
        if all {
            select(&mut page, (0, 0), (0, SAMPLE.len()));
        } else {
            cd(&mut page, vec![0], SAMPLE.len() - 1);
        }
        command(&mut page, "para.heading1");
        assert_eq!(para_style(&page, 0).as_deref(), Some("Heading1"));
        assert_eq!(format_at(&page, 0, 0), EMPHASIS);
        let bytes = crate::io::save_bytes("format.docx", &page.doc).unwrap();
        let reopened = crate::io::open_bytes("format.docx", &bytes).unwrap();
        let source = reopened.para_at(&Pos::body(0, 0)).unwrap().props_of_char(0);
        assert_eq!((source.size, source.bold), (Some(23.), Some(true)));
    }
    for (input, extent, mark_size, after) in [
        ("ññññññ northbound", 12, false, EMPHASIS),
        ("cccc dddd eeee fffff.", 11, false, PLAIN),
        ("cccc dddd eeee ffff.", 10, false, EMPHASIS),
        ("cccc dddd eeee ffff.", 10, true, (None, true, Some(true))),
    ] {
        let mut page = draft(input);
        render_format(&mut page, 0, extent);
        if mark_size {
            page.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.size = Some(23.);
        }
        cd(&mut page, vec![0], input.len() - 1);
        command(&mut page, "para.heading1");
        assert_eq!(format_at(&page, 0, 0), after, "{input}, {mark_size}");
    }

    let mut page = draft(SAMPLE);
    render_format(&mut page, 0, 29);
    run(&mut page, "format.highlight", json!({"color":"yellow"}));
    select(&mut page, (0, 0), (0, 4));
    run(&mut page, "format.italic", json!({"value":true}));
    cd(&mut page, vec![0], 35);
    command(&mut page, "para.heading1");
    for i in [0, 9, 28] {
        assert_eq!(format_at(&page, 0, i), PLAIN);
    }
    assert_eq!(line(&page, 0).props_of_char(0).italic, Some(true));
    assert!(line(&page, 0).props_of_char(9).highlight.is_some());
}

#[test]
fn heading_reset_respects_a_partial_selection_and_multiline_first_paragraph() {
    for (end, start, stop, expected) in
        [(4, 5, 9, [EMPHASIS, PLAIN, PLAIN]), (29, 30, 33, [EMPHASIS, EMPHASIS, EMPHASIS]), (29, 5, 9, [EMPHASIS, PLAIN, EMPHASIS])]
    {
        let mut page = draft(SAMPLE);
        render_format(&mut page, 0, end);
        select(&mut page, (0, start), (0, stop));
        command(&mut page, "para.heading1");
        assert_eq!(para_style(&page, 0).as_deref(), Some("Heading1"));
        assert_eq!([0, 6, 25].map(|i| format_at(&page, 0, i)), expected);
    }
    for (first, second, from, places, expected) in [
        (4, 29, 0, [(0, 0), (1, 0), (1, 11)], [EMPHASIS; 3]),
        (29, 4, 0, [(0, 0), (0, 11), (1, 0)], [PLAIN; 3]),
        (29, 29, 34, [(0, 0), (1, 0), (1, 11)], [EMPHASIS; 3]),
    ] {
        let mut page = draft(&format!("{SAMPLE}\n{SAMPLE}"));
        render_format(&mut page, 0, first);
        render_format(&mut page, 1, second);
        let before = page.doc.body.clone();
        select(&mut page, (0, from), (1, 2));
        command(&mut page, "para.heading1");
        for row in [0, 1] {
            assert_eq!(para_style(&page, row).as_deref(), Some("Heading1"));
        }
        assert_eq!(places.map(|(block, off)| format_at(&page, block, off)), expected);
        let after = page.doc.body.clone();
        command(&mut page, "edit.undo");
        assert_eq!(page.doc.body, before);
        command(&mut page, "edit.redo");
        assert_eq!(page.doc.body, after);
    }
}

#[test]
fn a_new_style_moves_direct_formatting_into_its_definition() {
    let mut page = draft(SAMPLE);
    render_format(&mut page, 0, SAMPLE.len());
    cd(&mut page, vec![0], 7);
    let report = run(&mut page, "styles.create", json!({"name":"Map heading"}));
    let name = report["id"].as_str().unwrap();
    assert_eq!(appearance(&page.doc.styles.get(name).unwrap().chr), EMPHASIS);
    assert_eq!(para_style(&page, 0).as_deref(), Some(name));
    assert_eq!(format_at(&page, 0, 7), PLAIN);
}
