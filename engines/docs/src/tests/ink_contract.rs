use super::*;
use serde_json::Value;
use skaf_docs_model::para::OBJ;
use skaf_docs_model::props::{Align, NumRef, TextColor};
use skaf_docs_model::{Block, Document, ListKind, Paragraph, Path, Rgb, Table, para_block};

fn command(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
fn page(value: &str) -> Session {
    Session::new(Document::from_text(value))
}
fn state(edit: &mut Session, property: &str) -> Value {
    command(edit, "format.state")[property].clone()
}
fn caret(edit: &mut Session, row: usize) {
    run(edit, "caret.set", json!({"pos":Pos::body(row,0)}));
}

#[test]
fn format_state_reports_uniform_off_and_mixed_kerning_values() {
    let mut edit = page("Sample metrics");
    command(&mut edit, "select.all");
    for minimum in [15, 0] {
        run(&mut edit, "format.set", json!({"props":{"kern":minimum}}));
        assert_eq!(state(&mut edit, "kern"), json!(f64::from(minimum)));
    }
    run(&mut edit, "select.text", json!({"text":"Sample"}));
    run(&mut edit, "format.set", json!({"props":{"kern":13}}));
    command(&mut edit, "select.all");
    assert_eq!(state(&mut edit, "kern"), Value::Null);
}

#[test]
fn font_color_normalizes_custom_hex_and_rejects_invalid_values_atomically() {
    let mut edit = page("Color sample");
    command(&mut edit, "select.all");
    for (input, expected) in [("4F54BD", "4F54BD"), ("#226e17", "226E17"), ("  cc5914 ", "CC5914")] {
        run(&mut edit, "format.color", json!({"color":input}));
        assert_eq!(state(&mut edit, "color"), expected);
    }
    let before = edit.doc.clone();
    for invalid in [json!("#34"), json!("ivory"), json!("GG0000"), json!(6), Value::Null, json!("óóó")] {
        assert!(edit.run("format.color", &json!({"color":invalid})).is_err());
        assert_eq!(edit.doc, before);
    }
    run(&mut edit, "format.color", json!({"color":"auto"}));
    assert_eq!(state(&mut edit, "color"), "auto");
    run(&mut edit, "para.shading", json!({"color":"#AAD2C5"}));
    assert_eq!(edit.doc.para_at(&edit.sel.drag.end).unwrap().props.shading, Rgb::parse("AAD2C5"));
    run(&mut edit, "design.pageColor", json!({"color":"196AFE"}));
    assert_eq!(edit.doc.settings.page_color, Rgb::parse("196AFE"));
}

#[test]
fn underline_color_is_undoable_and_independent_of_underline_style() {
    let mut edit = page("Selected text");
    command(&mut edit, "select.all");
    run(&mut edit, "format.underline", json!({"style":"wave"}));
    assert_eq!(state(&mut edit, "underlineColor"), "auto");
    let underline = |edit: &Session| edit.doc.para_at(&Pos::body(0, 0)).unwrap().runs[0].props.underline;
    let wave = underline(&edit);
    for (color, display) in [("B31043", "B31043"), ("#257032", "257032")] {
        run(&mut edit, "format.underlineColor", json!({"color":color}));
        assert_eq!(state(&mut edit, "underlineColor"), display);
        assert_eq!(underline(&edit), wave);
    }
    let saved = skaf_docs_docx::read(&skaf_docs_docx::write(&edit.doc).unwrap()).unwrap();
    assert_eq!(saved.para_at(&Pos::body(0, 0)).unwrap().runs[0].props.underline_color, Rgb::parse("257032"));
    command(&mut edit, "edit.undo");
    assert_eq!(state(&mut edit, "underlineColor"), "B31043");
    run(&mut edit, "format.underlineColor", json!({"color":"auto"}));
    assert_eq!(state(&mut edit, "underlineColor"), "auto");
    assert_eq!(underline(&edit), wave);
    let same = edit.doc.clone();
    for invalid in [json!({}), json!({"color":"indigo"}), json!({"color":4}), json!({"color":null}), json!({"color":"#34"})] {
        assert!(edit.run("format.underlineColor", &invalid).is_err());
        assert_eq!(edit.doc, same);
    }
}

#[test]
fn defining_bullets_reuses_selected_levels_and_creates_an_independent_list() {
    let mut edit = page("Alpha\nBeta\nGamma");
    let font = "Segoe UI Symbol";
    let numbering = |edit: &Session, row: usize| edit.doc.para_at(&Pos::body(row, 0)).unwrap().props.numbering.unwrap();
    caret(&mut edit, 2);
    run(&mut edit, "para.bullets", json!({"kind":"♦"}));
    let previous = numbering(&edit, 2).num();
    let untouched = edit.doc.numbering.level(previous, 0).unwrap().clone();
    caret(&mut edit, 1);
    command(&mut edit, "para.bullets");
    run(&mut edit, "para.listLevel", json!({"level":1}));
    select(&mut edit, (0, 0), (1, 4));
    run(&mut edit, "para.defineBullet", json!({"char":"♦","font":font,"align":"center"}));
    let (first, next) = (numbering(&edit, 0), numbering(&edit, 1));
    assert_eq!(first.num(), next.num());
    assert_ne!(first.num(), previous);
    assert_eq!((first.level(), next.level()), (0, 1));
    for level in [first, next] {
        let bullet = edit.doc.numbering.level(level.num(), level.level()).unwrap();
        assert_eq!((bullet.text.as_str(), bullet.chr.font.as_deref(), bullet.align), ("♦", Some(font), Align::Center));
    }
    assert_eq!(edit.doc.numbering.level(previous, 0), Some(&untouched));
    run(&mut edit, "para.defineBullet", json!({"char":"♦"}));
    assert_eq!(edit.doc.numbering.level(numbering(&edit, 0).num(), 0).unwrap().text, "♦");
    run(&mut edit, "para.defineBullet", json!({"char":"✓","font":font,"align":"right","size":15,"bold":true,"color":"B33419"}));
    let doc = skaf_docs_docx::read(&skaf_docs_docx::write(&edit.doc).unwrap()).unwrap();
    let reopened = Session::new(doc);
    let level = reopened.doc.numbering.level(numbering(&reopened, 0).num(), 0).unwrap();
    assert_eq!((level.text.as_str(), level.chr.font.as_deref(), level.align), ("✓", Some(font), Align::Right));
    assert_eq!((level.chr.size, level.chr.bold, level.chr.color), (Some(15.), Some(true), TextColor::parse("B33419")));

    let mut by_style = page("By style");
    let list = Arc::make_mut(&mut by_style.doc.numbering).try_add_list(ListKind::Bullet).unwrap();
    Arc::make_mut(&mut by_style.doc.styles).get_mut("ListParagraph").unwrap().para.numbering = Some(NumRef::new(list, 1));
    let props = &mut by_style.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
    props.style = Some("ListParagraph".into());
    assert!(props.numbering.is_none());
    run(&mut by_style, "para.defineBullet", json!({"char":"♦"}));
    let chosen = numbering(&by_style, 0);
    assert_eq!(chosen.level(), 1);
    assert_eq!(by_style.doc.numbering.level(chosen.num(), 1).unwrap().text, "♦");

    caret(&mut edit, 2);
    command(&mut edit, "para.defineBullet");
    assert_eq!(edit.doc.numbering.level(numbering(&edit, 2).num(), 0).unwrap().text, "★");
    let retained = edit.doc.clone();
    for invalid in [
        json!({"char":""}),
        json!({"char":"AB"}),
        json!({"char":6}),
        json!({"char":"\u{7}"}),
        json!({"char":"•","align":"upper"}),
        json!({"char":"•","align":3}),
        json!({"char":"•","font":7}),
        json!({"char":"•","font":"x".repeat(220)}),
        json!({"char":"•","size":0}),
        json!({"char":"•","size":"medium"}),
        json!({"char":"•","bold":"true"}),
        json!({"char":"•","color":"teal"}),
    ] {
        assert!(edit.run("para.defineBullet", &invalid).is_err());
        assert_eq!(edit.doc, retained);
    }
}

const INK: &str = "EDA01D";
fn shade(edit: &mut Session, paragraph: bool) {
    let args = if paragraph { json!({"color":INK,"paragraph":true}) } else { json!({"color":INK}) };
    run(edit, "para.shading", args);
}
fn clear(edit: &mut Session) {
    run(edit, "para.shading", json!({"color":null}));
}
fn body_ink(edit: &Session, at: &Pos) -> (Option<Rgb>, Option<Rgb>) {
    let p = edit.doc.para_at(at).unwrap();
    (p.props.shading, p.props_of_char(at.off).shading)
}
fn cell_ink(edit: &Session, at: &Pos) -> Option<Rgb> {
    let (table, row, col) = at.path.cell().unwrap();
    edit.doc.table(at.story, &table).unwrap().rows[row].cells[col].props.shading
}

#[test]
fn paragraph_shading_resolves_text_selections_whole_paragraphs_and_carets() {
    let fill = Rgb::parse(INK);
    let mut edit = page("Heading text");
    run(&mut edit, "select.text", json!({"text":"Heading"}));
    shade(&mut edit, false);
    assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (None, fill));
    assert_eq!(body_ink(&edit, &Pos::body(0, 8)), (None, None));
    run(&mut edit, "format.highlight", json!({"color":"none"}));
    assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (None, fill));
    clear(&mut edit);
    assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (None, None));

    for all in [false, true] {
        let mut edit = page("Heading text");
        if all {
            command(&mut edit, "select.all");
        }
        shade(&mut edit, false);
        assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (fill, None));
    }
    let mut edit = page("First\nNext");
    run(&mut edit, "select.text", json!({"text":"First"}));
    shade(&mut edit, false);
    assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (None, fill));
}

#[test]
fn paragraph_shading_routes_objects_to_the_anchor_and_visible_fields_to_text() {
    let fill = Rgb::parse(INK);
    let mut edit = page("Body ");
    command(&mut edit, "caret.docEnd");
    let id = run(&mut edit, "insert.textBox", json!({"text":"Annotation"}))["story"].as_u64().unwrap() as u32;
    let end = edit.doc.text_box_anchor(id).unwrap().off;
    select(&mut edit, (0, end - OBJ.len_utf8()), (0, end));
    shade(&mut edit, false);
    assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (fill, None));
    let box_pos = Pos::new(StoryRef::part(id), Path::top(0), 0);
    assert_eq!(body_ink(&edit, &box_pos), (None, None));

    let mut edit = page("Page ");
    command(&mut edit, "caret.docEnd");
    run(&mut edit, "insert.pageNumber", json!({"position":"current"}));
    let end = edit.sel.drag.end.off;
    let begin = end - OBJ.len_utf8();
    select(&mut edit, (0, begin), (0, end));
    shade(&mut edit, false);
    assert_eq!(body_ink(&edit, &Pos::body(0, begin)), (None, fill));
    clear(&mut edit);
    assert_eq!(body_ink(&edit, &Pos::body(0, begin)), (None, None));
    run(&mut edit, "select.text", json!({"text":"Page"}));
    shade(&mut edit, true);
    assert_eq!(body_ink(&edit, &Pos::body(0, 0)), (fill, None));
}

#[test]
fn cell_shading_resolves_partial_text_whole_selection_and_explicit_paragraph_fill() {
    let fill = Rgb::parse(INK);
    for (end, expected) in [(8, (fill, None, None)), (4, (None, None, fill))] {
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":1,"cols":1}));
        run(&mut edit, "text.insert", json!({"text":"Position"}));
        let first = Pos { off: 0, ..edit.sel.drag.end.clone() };
        let last = Pos { off: end, ..first.clone() };
        run(&mut edit, "select.range", json!({"anchor":first,"focus":last}));
        shade(&mut edit, false);
        let (para, text) = body_ink(&edit, &first);
        assert_eq!((cell_ink(&edit, &first), para, text), expected);
    }
    let mut edit = s();
    run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
    run(&mut edit, "text.insert", json!({"text":"Selection"}));
    let first = Pos { off: 0, ..edit.sel.drag.end.clone() };
    shade(&mut edit, false);
    assert_eq!(cell_ink(&edit, &first), fill);
    assert_eq!(body_ink(&edit, &first), (None, None));
    let (path, _, _) = first.path.cell().unwrap();
    assert!(edit.doc.table(StoryRef::Body, &path).unwrap().rows[1].cells[0].props.shading.is_none());
    shade(&mut edit, true);
    assert_eq!(cell_ink(&edit, &first), fill);
    assert_eq!(body_ink(&edit, &first), (fill, None));
    clear(&mut edit);
    assert_eq!(cell_ink(&edit, &first), None);
    assert_eq!(body_ink(&edit, &first), (None, None));
}

#[test]
fn a_selected_cell_with_a_nested_table_gets_the_outer_cell_shading() {
    let leaf = para_block(Paragraph::with_text("Foot", Default::default()));
    let mut outer = Table::new(1, 2, 205.);
    outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(Table::new(1, 1, 82.))), leaf];
    let mut model = Document::new();
    model.body.insert(0, Arc::new(Block::Grid(outer)));
    let mut edit = Session::new(model);
    let tail = Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 1]), 0);
    run(&mut edit, "caret.set", json!({"pos":tail}));
    command(&mut edit, "table.selectCell");
    let owner = |pos: &Pos| pos.path.cell().map(|cell| cell.0);
    assert_ne!(owner(&edit.sel.drag.start), owner(&edit.sel.drag.end));
    shade(&mut edit, false);
    let nested = Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0, 0, 0, 0]), 0);
    assert_eq!(cell_ink(&edit, &tail), Rgb::parse(INK));
    assert_eq!(cell_ink(&edit, &nested), None);
    assert_eq!(body_ink(&edit, &tail), (None, None));
}
