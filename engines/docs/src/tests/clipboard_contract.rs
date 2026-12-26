use super::*;
use serde_json::Value;
use skaf_docs_model::{Document, InlineObject, section::NumFormat};

fn editor(source: &str) -> Session {
    let mut edit = s();
    run(&mut edit, "document.setText", json!({"text":source}));
    edit
}

fn click(edit: &mut Session, command: &str) -> Value {
    run(edit, command, json!({}))
}

fn copy_all(edit: &mut Session) -> Value {
    click(edit, "select.all");
    click(edit, "edit.copy")
}

#[test]
fn copy_and_cut_across_paragraphs_preserve_the_selected_text() {
    let mut edit = editor("Mild rain\nclouds");
    select(&mut edit, (0, 5), (1, 3));
    click(&mut edit, "edit.copy");
    assert_eq!(edit.clipboard_text, "rain\nclo");
    click(&mut edit, "caret.docEnd");
    click(&mut edit, "edit.paste");
    assert_eq!(text(&edit), "Mild rain\ncloudsrain\nclo");
    click(&mut edit, "select.all");
    click(&mut edit, "edit.cut");
    assert!(text(&edit).is_empty());
    run(&mut edit, "edit.paste", json!({"text":"new\ntext"}));
    assert_eq!(text(&edit), "new\ntext");
}

fn paste_offer(result: &Value) -> Vec<&str> {
    result["formats"].as_array().unwrap().iter().map(|fmt| fmt["id"].as_str().unwrap()).collect()
}

#[test]
fn clipboard_ownership_controls_the_internal_fragment() {
    let mut edit = editor("Blue");
    click(&mut edit, "select.all");
    click(&mut edit, "format.bold");
    click(&mut edit, "edit.copy");
    assert_eq!(edit.clipboard_text, "Blue");
    let offered = run(&mut edit, "edit.pasteSpecial", json!({"text":"Blue","privateClipboard":false}));
    assert_eq!(paste_offer(&offered), ["text"]);
    assert_eq!(edit.ui_requests.last().unwrap()["privateClipboard"], false);
    assert!(edit.run("edit.pasteSpecial", &json!({"as":"formatted","text":"Blue","privateClipboard":false})).is_err());

    run(&mut edit, "document.setText", json!({"text":"Sky "}));
    click(&mut edit, "caret.docEnd");
    run(&mut edit, "edit.paste", json!({"text":"Blue","privateClipboard":false}));
    assert_eq!(text(&edit), "Sky Blue");
    assert!((0..8).all(|off| !bold_at(&edit, 0, off)));
    click(&mut edit, "caret.docEnd");
    run(&mut edit, "edit.paste", json!({"text":"Blue"}));
    assert_eq!(text(&edit), "Sky BlueBlue");
    assert!((8..12).all(|off| bold_at(&edit, 0, off)));
}

fn equations(edit: &Session) -> Vec<&str> {
    edit.doc
        .body
        .iter()
        .filter_map(|b| b.as_para())
        .flat_map(|p| &p.objects)
        .filter_map(|item| if let InlineObject::Equation { linear, .. } = item { Some(linear.as_str()) } else { None })
        .collect()
}

fn place_equation(edit: &mut Session, source: &str) {
    run(edit, "insert.equation", json!({"linear":source,"edit":false}));
}

#[test]
fn inline_equations_use_html_and_keep_the_surrounding_text() {
    let mut edit = editor("Power ");
    click(&mut edit, "caret.docEnd");
    place_equation(&mut edit, "z=4k_j");
    let payload = copy_all(&mut edit);
    let html = payload["html"].as_str().unwrap();
    assert!(html.contains(r#"<math xmlns="http://www.w3.org/1998/Math/MathML">"#));
    assert!(html.contains("<msub><mrow><mi>k</mi></mrow><mrow><mi>j</mi></mrow></msub>"));
    assert!(html.contains("Power"));
    assert!(payload["text"].as_str().unwrap().contains("z=4k_j"));
    assert!(payload.get("mathml").is_none());
    assert_eq!(edit.clipboard_html, html);

    let mut fresh = s();
    let options = json!({"text":payload["text"],"html":html});
    run(&mut fresh, "edit.paste", options.clone());
    assert_eq!(equations(&fresh), ["z=4k_j"]);
    assert!(text(&fresh).starts_with("Power"));
    click(&mut edit, "caret.docEnd");
    run(&mut edit, "edit.paste", options);
    assert_eq!(equations(&edit), ["z=4k_j", "z=4k_j"]);

    select(&mut edit, (0, 0), (0, 5));
    let letters = click(&mut edit, "edit.copy");
    let html = letters["html"].as_str().unwrap();
    assert!(html.contains("Power") && !html.contains("<math"));
    assert!(letters.get("mathml").is_none());

    select(&mut edit, (0, 6), (0, 6 + skaf_docs_model::para::OBJ.len_utf8()));
    let cut = click(&mut edit, "edit.cut");
    assert!(cut["mathml"].as_str().is_some_and(|m| m.contains("<msub>") && !m.contains("display=")));
}

/// Validate the generated XML contains one complete nested element.
fn one_element(xml: &str) -> bool {
    let mut elements = Vec::new();
    let mut roots = 0;
    let mut remaining = xml;
    while let Some((between, tag_and_rest)) = remaining.split_once('<') {
        if elements.is_empty() && !between.trim().is_empty() {
            return false;
        }
        let Some((tag, rest)) = tag_and_rest.split_once('>') else {
            return false;
        };
        remaining = rest;
        if let Some(tag) = tag.strip_prefix('/') {
            if elements.pop() != Some(tag.trim()) {
                return false;
            }
        } else {
            roots += usize::from(elements.is_empty());
            if !tag.ends_with('/') {
                elements.push(tag.split_whitespace().next().unwrap_or_default());
            }
        }
    }
    roots == 1 && elements.is_empty() && remaining.trim().is_empty()
}

#[test]
fn standalone_mathml_is_complete_and_usable_without_annotations() {
    for (source, primitive) in [
        ("r=(p+q)/(s-t)", "<mfrac>"),
        ("v_j^3+e^(-x)", "<msubsup>"),
        ("√(p^2+9)+∛27", "<msqrt>"),
        ("∑_(i=2)^m i^3", "<munderover>"),
        ("∫_0^2 g(x)dx", "∫"),
        ("■(2&1@1&2)", "<mtable>"),
    ] {
        let mut edit = s();
        place_equation(&mut edit, source);
        let clipboard = copy_all(&mut edit);
        let ml = clipboard["mathml"].as_str().unwrap();
        assert!(ml.starts_with(r#"<math xmlns="http://www.w3.org/1998/Math/MathML""#) && !ml.contains("<?xml"));
        assert!(ml.contains(primitive) && ml.contains(r#"display="block""#), "{source}: {ml}");
        assert!(one_element(ml), "{source}: {ml}");
        let bare = match ml.find("<annotation").zip(ml.find("</annotation>")) {
            Some((a, b)) => format!("{}{}", &ml[..a], &ml[b + "</annotation>".len()..]),
            None => ml.to_owned(),
        };
        for (content, with_formula) in [(ml, true), (bare.as_str(), false)] {
            let mut pasted = s();
            run(&mut pasted, "edit.paste", json!({"text":"","html":content}));
            if with_formula {
                assert_eq!(equations(&pasted), equations(&edit));
            } else {
                assert_eq!(equations(&pasted).len(), 1, "{source}: {content}");
            }
        }
    }
}

fn weight(doc: &Document, row: usize, byte: usize) -> (bool, bool) {
    let props = doc.para_at(&Pos::body(row, byte)).unwrap().props_of_char(byte);
    (props.bold == Some(true), props.italic == Some(true))
}

#[test]
fn copy_exports_html_and_rtf_and_cut_uses_the_same_rtf_format() {
    let mut edit = editor("low strong\nsome leaning");
    edit.doc.format_range(&Pos::body(0, 4), &Pos::body(0, 10), &|c| c.bold = Some(true)).unwrap();
    edit.doc.format_range(&Pos::body(1, 5), &Pos::body(1, 12), &|c| c.italic = Some(true)).unwrap();
    let clip = copy_all(&mut edit);
    let html = clip["html"].as_str().unwrap();
    assert!(html.contains("<strong>strong</strong>"));
    assert_eq!(edit.clipboard_html, html);
    let rtf = clip["rtf"].as_str().unwrap();
    assert!(rtf.starts_with(r"{\rtf1"));
    assert_eq!(edit.clipboard_rtf, rtf);
    let opened = skaf_docs_formats::rtf::import(rtf.as_bytes()).unwrap();
    assert_eq!(opened.body[0].as_para().unwrap().text, "low strong");
    assert_eq!(opened.body[1].as_para().unwrap().text, "some leaning");
    let mut pasted = s();
    run(&mut pasted, "edit.paste", json!({"rtf":rtf}));
    assert!(text(&pasted).starts_with("low strong\nsome leaning"));
    for doc in [&opened, &pasted.doc] {
        assert_eq!(weight(doc, 0, 1), (false, false));
        assert_eq!(weight(doc, 0, 5), (true, false));
        assert_eq!(weight(doc, 1, 7), (false, true));
    }

    select(&mut edit, (0, 4), (0, 10));
    let cut = click(&mut edit, "edit.cut");
    assert!(cut["rtf"].as_str().is_some_and(|rtf| rtf.starts_with(r"{\rtf1") && rtf.contains("strong")));
    assert_eq!(text(&edit).lines().next(), Some("low "));
    click(&mut edit, "caret.docEnd");
    assert!(edit.run("edit.copy", &json!({})).is_err());
}

fn numbering(doc: &Document) -> Vec<Option<(bool, u8)>> {
    doc.body
        .iter()
        .filter_map(|block| block.as_para())
        .filter(|p| !p.is_empty())
        .map(|p| p.props.numbering.and_then(|n| doc.numbering.level(n.num(), n.level()).map(|level| (level.format == NumFormat::Bullet, n.level()))))
        .collect()
}

#[test]
fn html_and_rtf_export_numbering_and_nested_list_levels() {
    let mut edit = editor("route\ntrail\nridge\nmark");
    for (first, last, end, command) in [(0, 2, 5, "para.numbering"), (3, 3, 4, "para.bullets")] {
        select(&mut edit, (first, 0), (last, end));
        click(&mut edit, command);
    }
    select(&mut edit, (1, 0), (1, 5));
    run(&mut edit, "para.listLevel", json!({"level":1}));
    let expected = [Some((false, 0)), Some((false, 1)), Some((false, 0)), Some((true, 0))];
    assert_eq!(numbering(&edit.doc), expected);
    let payload = copy_all(&mut edit);
    let html = payload["html"].as_str().unwrap();
    let (before, _) = html.split_once("trail").unwrap();
    let (_, nested) = before.split_once("<ol").unwrap();
    assert!(nested.contains("<ol") || nested.contains("<ul"));
    let (_, after) = html.split_once("ridge").unwrap();
    assert!(after.contains("<ul"));
    let rtf = payload["rtf"].as_str().unwrap();
    for doc in [skaf_docs_formats::html::import(html).unwrap(), skaf_docs_formats::rtf::import(rtf.as_bytes()).unwrap()] {
        assert_eq!(numbering(&doc), expected);
    }
}

#[test]
fn each_clipboard_entry_point_handles_invalid_rtf_without_panicking() {
    let deeper = format!("{{\\rtf1 {}z{}", "{\\i ".repeat(5000), "}".repeat(5000));
    for broken in
        [r"{\rtf1", r"{\rtf1 {\i text", r"{\rtf1\ansi\u-99999999999? \bin999999999 z}", r"{\rtf1 \'zz\fonttbl{", "{\\rtf\u{0}\u{FFFF}}", &deeper]
    {
        for command in ["edit.paste", "edit.pasteMerge", "edit.pasteSpecial"] {
            for options in [json!({"as":"rtf","rtf":broken}), json!({"text":"plain","rtf":broken})] {
                let mut edit = s();
                if let Err(e) = edit.run(command, &options) {
                    assert!(!e.to_string().contains("panicked"), "{command} {e}");
                }
                let _ = edit.layout();
            }
        }
    }
}

#[test]
fn copied_symbol_font_text_uses_unicode_and_private_paste_uses_source_codes() {
    let mut edit = editor("note J\u{f0fc}");
    edit.doc.format_range(&Pos::body(0, 5), &Pos::body(0, 9), &|c| c.font = Some("Wingdings".into())).unwrap();
    copy_all(&mut edit);
    assert_eq!(edit.clipboard_text, "note ☺✓");
    click(&mut edit, "caret.docEnd");
    let content = edit.clipboard_text.clone();
    run(&mut edit, "edit.paste", json!({"text":content}));
    assert_eq!(text(&edit), "note J\u{f0fc}note J\u{f0fc}");
}

fn painted(edit: &mut Session) -> String {
    let pages = edit.layout();
    skaf_docs_layout::display::page_display(&edit.doc, &pages.pages[0], &Default::default())
        .into_iter()
        .filter_map(|item| match item {
            skaf_docs_layout::display::Draw::Glyphs { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn symbol_document(prefix: &str) -> Session {
    let mut edit = editor(prefix);
    click(&mut edit, "caret.docEnd");
    run(&mut edit, "insert.symbol", json!({"char":"\u{f0fc}","font":"Wingdings"}));
    edit
}

#[test]
fn symbol_glyph_survives_font_changes_but_does_not_inherit_into_text_or_styles() {
    let mut edit = symbol_document("xy");
    run(&mut edit, "text.insert", json!({"text":"z"}));
    click(&mut edit, "select.all");
    run(&mut edit, "format.font", json!({"name":"Times New Roman"}));
    assert_eq!(text(&edit), "xy\u{f0fc}z");
    assert_eq!(painted(&mut edit), "xy✓z");
    click(&mut edit, "edit.copy");
    assert_eq!(edit.clipboard_text, "xy✓z");
    click(&mut edit, "caret.docEnd");
    run(&mut edit, "text.insert", json!({"text":"J"}));
    assert_eq!(painted(&mut edit), "xy✓zJ");
    click(&mut edit, "select.all");
    click(&mut edit, "format.clear");
    assert_eq!(painted(&mut edit), "xy✓zJ");

    let mut edit = symbol_document("ok ");
    run(&mut edit, "text.insert", json!({"text":" J"}));
    run(&mut edit, "select.text", json!({"text":"\u{f0fc}"}));
    click(&mut edit, "edit.formatPainter");
    run(&mut edit, "select.text", json!({"text":"J"}));
    click(&mut edit, "edit.pasteFormat");
    assert!(painted(&mut edit).ends_with('J'));

    for create in [true, false] {
        let mut edit = symbol_document("xy");
        let id = if create {
            run(&mut edit, "styles.create", json!({"name":"Notes"}))["id"].as_str().unwrap().to_owned()
        } else {
            run(&mut edit, "select.text", json!({"text":"\u{f0fc}"}));
            click(&mut edit, "styles.updateToMatch");
            "Normal".to_owned()
        };
        assert!(edit.doc.styles.get(&id).unwrap().chr.sym_font.is_none());
        assert_eq!(painted(&mut edit), "xy✓");
    }
    let mut edit = symbol_document("xy");
    run(&mut edit, "edit.replaceAll", json!({"text":"\u{f0fc}","with":"yes"}));
    assert_eq!(text(&edit), "xyyes");
    assert!(edit.doc.para_at(&Pos::body(0, 2)).unwrap().props_of_char(2).sym_font.is_none());
    assert_eq!(painted(&mut edit), "xyyes");
}

#[test]
fn paste_special_offers_internal_and_plain_formats_and_respects_selection() {
    let mut edit = editor("Mark text");
    run(&mut edit, "select.text", json!({"text":"Mark"}));
    click(&mut edit, "format.bold");
    click(&mut edit, "edit.copy");
    assert_eq!(paste_offer(&click(&mut edit, "edit.pasteSpecial")), ["formatted", "text"]);
    assert_eq!(edit.ui_requests.last().unwrap()["open"], "pasteSpecial");
    click(&mut edit, "caret.docEnd");
    assert_eq!(run(&mut edit, "edit.pasteSpecial", json!({"as":"text"}))["pastedAs"], "text");
    assert_eq!(text(&edit), "Mark textMark");
    assert!(bold_at(&edit, 0, 0));
    assert!(!bold_at(&edit, 0, 10));
    run(&mut edit, "edit.pasteSpecial", json!({"as":"formatted"}));
    assert_eq!(text(&edit), "Mark textMarkMark");
    assert!(bold_at(&edit, 0, 15));
    assert_eq!(paste_offer(&run(&mut edit, "edit.pasteSpecial", json!({"text":"new owner"}))), ["text"]);
    assert!(edit.run("edit.pasteSpecial", &json!({"as":"formatted","text":"new owner"})).is_err());
}
