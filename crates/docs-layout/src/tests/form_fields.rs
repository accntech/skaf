use super::*;
use skaf_docs_model::para::{OBJ, ShapeKind};

fn render(instruction: &str, xml: String) -> (f32, Vec<display::Draw>) {
    let object = InlineObject::Field { instr: instruction.into(), result: String::new(), locked: false, dirty: false, code: false, form: xml };
    let mut doc = Document::from_text("XY");
    let offset = 1;
    doc.insert_object(&Pos::body(0, offset), object, &Default::default()).unwrap();
    let view = lay(&doc);
    let start = view.caret(&Pos::body(0, offset)).unwrap().x;
    let finish = view.caret(&Pos::body(0, offset + OBJ.len_utf8())).unwrap().x;
    (finish - start, display::page_display(&doc, &view.pages[0], &Default::default()))
}

fn checkbox(size: Option<u32>, preset: bool, checked: Option<bool>) -> (f32, Vec<display::Draw>) {
    let sizing = size.map_or_else(|| "<w:sizeAuto/>".to_owned(), |size| format!("<w:size w:val=\"{size}\"/>"));
    let state = checked.map_or_else(String::new, |checked| format!("<w:checked w:val=\"{}\"/>", u32::from(checked)));
    let xml =
        format!("<w:ffData><w:name w:val=\"Tick\"/><w:checkBox>{sizing}<w:default w:val=\"{}\"/>{state}</w:checkBox></w:ffData>", u32::from(preset));
    render("FORMCHECKBOX", xml)
}

fn checkbox_shape(draws: &[display::Draw]) -> Rect {
    let boxes: Vec<_> = draws
        .iter()
        .filter_map(|draw| match draw {
            display::Draw::Shape { rect, kind: ShapeKind::Rectangle, stroke: Some(_), .. } => Some(*rect),
            _ => None,
        })
        .collect();
    let [rect] = boxes[..] else {
        panic!("expected one box, got {boxes:?}");
    };
    rect
}

#[test]
fn legacy_checkboxes_derive_size_from_the_field_and_explicit_state_overrides_the_default() {
    crate::test_fonts();
    let (advance, draws) = checkbox(None, false, None);
    let square = checkbox_shape(&draws);
    assert!((square.w - square.h).abs() < 0.01 && (advance - square.w - 2.0 * display::CHECK_BOX_INSET).abs() < 0.01);
    assert!((8.0..14.0).contains(&square.w) && square.w > 8.0);
    for (preset, checked, expected) in [(false, None, 0), (true, None, 2), (true, Some(false), 0)] {
        let (_, draws) = checkbox(None, preset, checked);
        let diagonal =
            draws.iter().filter(|draw| matches!(draw,display::Draw::Line { x0,y0,x1,y1,.. } if (x1-x0).abs()>1.0 && (y1-y0).abs()>1.0)).count();
        assert_eq!(diagonal, expected);
    }
    assert!(checkbox_shape(&checkbox(Some(40), false, None).1).w > square.w * 1.6);
}

#[test]
fn legacy_dropdowns_display_the_selected_choice() {
    crate::test_fonts();
    let xml = "<w:ffData><w:name w:val=\"Option\"/><w:ddList><w:result w:val=\"1\"/><w:listEntry w:val=\"First\"/><w:listEntry w:val=\"Second\"/></w:ddList></w:ffData>";
    let (_, draws) = render("FORMDROPDOWN", xml.into());
    let display: String = draws
        .into_iter()
        .filter_map(|draw| match draw {
            display::Draw::Glyphs { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert!(display.contains("Second") && !display.contains("First"));
}
