use super::*;
use serde_json::Value;
use skaf_docs_model::{
    Document, Paragraph, Rgb, Style, StyleKind, TextColor,
    props::{Align, ParaProps},
};

fn editor(input: &str) -> Session {
    let mut edit = Session::new(Document::from_text(input));
    act(&mut edit, "caret.docEnd");
    edit
}
fn act(edit: &mut Session, command: &str) -> Value {
    run(edit, command, json!({}))
}
fn paragraph(edit: &Session, index: usize) -> &Paragraph {
    edit.doc.body[index].as_para().unwrap()
}
fn paste(edit: &mut Session, command: &str, fallback: &str, html: &str) {
    run(edit, command, json!({"text":fallback,"html":html}));
}
fn html_clipboard(page: &str, whole: bool) -> String {
    let header = |html_start, html_end, start, end| {
        format!("Version:1.0\r\nStartHTML:{html_start:010}\r\nEndHTML:{html_end:010}\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n")
    };
    let length = header(0, 0, 0, 0).len();
    let (start, end) = if whole {
        (page.find("<body>").unwrap() + 6, page.find("</body>").unwrap())
    } else {
        let begin = page.find("<!--StartFragment-->").unwrap() + "<!--StartFragment-->".len();
        (begin, page.find("<!--EndFragment-->").unwrap())
    };
    format!("{}{}", header(length, length + page.len(), length + start, length + end), page)
}

#[test]
fn clipboard_modes_select_source_formatting_destination_formatting_or_plain_text() {
    let html = r#"<p><span style="font-family:'Courier New';color:#135594">blue <strong>ink</strong></span></p>"#;
    let mut edit = editor("x");
    for (mode, rich, weight) in [("edit.paste", true, true), ("edit.pasteMerge", false, true), ("edit.pasteText", false, false)] {
        paste(&mut edit, mode, "blue ink", html);
        assert_eq!(text(&edit), "xblue ink");
        let first = paragraph(&edit, 0).props_of_char(1);
        assert_eq!(first.font.as_deref(), rich.then_some("Courier New"));
        assert_eq!(first.color.is_some(), rich);
        assert!(!bold_at(&edit, 0, 1));
        assert_eq!(bold_at(&edit, 0, 6), weight);
        act(&mut edit, "edit.undo");
        assert_eq!(text(&edit), "x");
    }

    let mut edit = editor("Home");
    act(&mut edit, "select.all");
    act(&mut edit, "format.italic");
    act(&mut edit, "edit.copy");
    act(&mut edit, "caret.docEnd");
    run(&mut edit, "edit.paste", json!({"text":"Home"}));
    assert_eq!(text(&edit), "HomeHome");
    assert_eq!(paragraph(&edit, 0).props_of_char(5).italic, Some(true));
}

#[test]
fn transport_header_and_fallbacks_are_resolved_before_import() {
    let page = "<html><body><!--StartFragment--><b>écho</b><!--EndFragment--></body></html>";
    let mut edit = editor("");
    paste(&mut edit, "edit.paste", "écho", &html_clipboard(page, false));
    assert_eq!(text(&edit), "écho");
    assert!(bold_at(&edit, 0, 0));
    let bad = "Version:1\r\nStartFragment:87654\r\nEndFragment:5\r\n<i>y</i>";
    assert_eq!(crate::cmd::paste::html_fragment(bad), "<i>y</i>");

    let mut edit = editor("");
    run(&mut edit, "edit.paste", json!({"text":"rich then","rtf":r"{\rtf1\ansi{\b rich}\b0  then}"}));
    assert!(text(&edit).starts_with("rich") && bold_at(&edit, 0, 0));

    let mut edit = editor("");
    paste(&mut edit, "edit.paste", "alternate", "<img src='https://example.com/pixel.png'>");
    assert_eq!(text(&edit), "alternate");
    let oversized = format!("<b>{}</b>", "x".repeat(crate::cmd::paste::MAX_PASTE_BYTES));
    paste(&mut edit, "edit.paste", "+", &oversized);
    assert_eq!(text(&edit), "alternate+");
    for (command, args) in [("edit.paste", json!({"html":"<p> </p>"})), ("edit.pasteMerge", json!({"rtf":"not rtf"})), ("edit.pasteText", json!({}))]
    {
        assert!(edit.run(command, &args).is_err());
    }
}

const SHADE: Rgb = Rgb(0x20, 0x30, 0x40);
const CODE_HTML: &str = concat!(
    r#"<div style="color:#bbccee;background-color:#203040;font-family:Consolas,'Courier New',monospace;font-size:14px;line-height:19px;white-space:pre">"#,
    r#"<div><span style="color:#57ae48">let</span><span style="color:#bbccee"> a = 3;</span></div>"#,
    r#"<div><span style="color:#57ae48">let</span><span style="color:#bbccee"> b = 4;</span></div></div>"#
);
const CODE_TEXT: &str = "let a = 3;\nlet b = 4;";

#[test]
fn code_container_background_is_paragraph_shading_and_can_be_cleared() {
    for clear in [None, Some("para.shading"), Some("format.clear"), Some("edit.pasteMerge")] {
        let mut edit = editor("");
        let mode = if clear == Some("edit.pasteMerge") { "edit.pasteMerge" } else { "edit.paste" };
        paste(&mut edit, mode, CODE_TEXT, CODE_HTML);
        assert_eq!(text(&edit), CODE_TEXT);
        assert_eq!(edit.doc.body.len(), 2);
        if mode == "edit.paste" {
            for b in &edit.doc.body {
                let p = b.as_para().unwrap();
                assert_eq!(p.props.shading, Some(SHADE));
                assert!(p.runs.iter().all(|r| r.props.shading.is_none()));
                assert_eq!(p.props_of_char(0).color, Some(TextColor::explicit(Rgb(0x57, 0xae, 0x48))));
            }
        }
        if let Some(clear) = clear {
            if mode == "edit.paste" {
                act(&mut edit, "select.all");
                run(&mut edit, clear, if clear == "para.shading" { json!({"color":null}) } else { json!({}) });
            }
            for p in edit.doc.body.iter().map(|b| b.as_para().unwrap()) {
                assert_eq!(p.props.shading, None);
                assert!(p.runs.iter().all(|r| r.props.shading.is_none()));
                if clear != "para.shading" {
                    assert!(p.runs.iter().all(|r| r.props.color.is_none()));
                }
            }
        }
    }

    let mut edit = editor("");
    run(&mut edit, "para.align", json!({"value":"center"}));
    paste(&mut edit, "edit.paste", "near\nfar", r#"<div style="background-color:#203040"><p>near</p><p>far</p></div>"#);
    assert_eq!(text(&edit), "near\nfar");
    assert_eq!(paragraph(&edit, 0).props.shading, Some(SHADE));
}

#[test]
fn clipboard_html_includes_shading_from_styles_and_preserves_destination_styles() {
    let mut edit = editor("");
    Arc::make_mut(&mut edit.doc.styles).upsert(Style {
        id: "Panel".into(),
        name: "Panel".into(),
        kind: StyleKind::Paragraph,
        based_on: Some("Normal".into()),
        para: ParaProps { shading: Some(Rgb(0x44, 0x99, 0x66)), ..Default::default() },
        ..Default::default()
    });
    run(&mut edit, "para.style", json!({"style":"Panel"}));
    paste(&mut edit, "edit.paste", "color", r#"<div style="background-color:#203040"><span>color</span></div>"#);
    let p = paragraph(&edit, 0);
    assert_eq!(p.props.shading, None);
    assert_eq!(edit.doc.styles.resolve_para(&p.props).shading, Some(Rgb(0x44, 0x99, 0x66)));
    act(&mut edit, "select.all");
    let copied = act(&mut edit, "edit.copy");
    let html = copied["html"].as_str().unwrap();
    assert!(html.contains("background-color:#449966"), "{html}");
    let mut destination = editor("");
    run(&mut destination, "edit.paste", json!({"text":"color","html":html,"privateClipboard":false}));
    assert_eq!(paragraph(&destination, 0).props.shading, Some(Rgb(0x44, 0x99, 0x66)));
}

#[test]
fn inline_highlighting_is_local_and_a_one_line_container_cannot_shade_the_paragraph() {
    let wrapped = r#"<div style="color:#bbffee;background-color:#203040;font-family:Consolas,'Courier New',monospace;font-size:14px;white-space:pre"><span style="color:#57ae48">code</span></div>"#;
    for (html, shading) in [
        (r#"<span style="background-color:yellow">code</span>"#, Some(Rgb(255, 255, 0))),
        ("<mark>code</mark>", Some(Rgb(255, 255, 0))),
        (r#"<code style="background-color:#ddeeff">code</code>"#, Some(Rgb(0xdd, 0xee, 0xff))),
        (wrapped, None),
    ] {
        let mut edit = editor("Print  today.");
        select(&mut edit, (0, 6), (0, 6));
        paste(&mut edit, "edit.paste", "code", html);
        assert_eq!(text(&edit), "Print code today.");
        let p = paragraph(&edit, 0);
        assert_eq!(p.props.shading, None);
        assert_eq!([0, 6, 12].map(|at| p.props_of_char(at).shading), [None, shading, None]);
    }
    for original in ["Print  today.", ""] {
        let mut edit = editor(original);
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        let place = if original.is_empty() { 0 } else { 6 };
        select(&mut edit, (0, place), (0, place));
        paste(&mut edit, "edit.paste", "code", wrapped);
        assert_eq!(text(&edit), if original.is_empty() { "code" } else { "Print code today." });
        assert_eq!(paragraph(&edit, 0).props.shading, original.is_empty().then_some(SHADE));
        act(&mut edit, "review.rejectAll");
        assert_eq!(text(&edit), original);
        assert_eq!(paragraph(&edit, 0).props.shading, None);
    }
}

#[test]
fn pasted_blockquotes_keep_their_indents_and_opened_html_keeps_quote_style() {
    let html = concat!(
        r#"<!DOCTYPE html><html><head><meta name="generator" content="LibreOffice"/><style>"#,
        "blockquote { margin-left: 3cm; margin-right: 1cm; background: transparent }",
        "p { line-height: 115%; margin-bottom: .25cm }</style></head>",
        r#"<body><p>Before</p><blockquote lang="en-US"><b>Indented</b></blockquote><p>After</p></body></html>"#
    );
    for mode in ["edit.paste", "edit.pasteSpecial"] {
        let mut edit = editor("");
        run(&mut edit, mode, json!({"as":"html","text":"Before\nIndented\nAfter","html":html_clipboard(html,true)}));
        assert!(text(&edit).starts_with("Before\nIndented\nAfter"));
        let q = paragraph(&edit, 1);
        assert_ne!(q.props.style.as_deref(), Some("Quote"));
        let style = edit.doc.styles.resolve_para(&q.props);
        assert_ne!(style.align, Align::Center);
        for (actual, expect) in [(style.indent_left, 216. / 2.54), (style.indent_right, 72. / 2.54)] {
            assert!((actual - expect).abs() < 0.1);
        }
        let chr = edit.doc.styles.resolve_char(q.props.style.as_deref(), q.props_of_char(0));
        assert!(chr.bold && !chr.italic);
    }
    let simple = "<p>Before</p><blockquote>Inset</blockquote>";
    let mut edit = editor("");
    paste(&mut edit, "edit.paste", "Before\nInset", simple);
    let q = paragraph(&edit, 1);
    assert_ne!(q.props.style.as_deref(), Some("Quote"));
    assert_eq!((q.props.indent_left, q.props.indent_right), (Some(36.), Some(36.)));
    let opened = crate::io::open_bytes("quote.html", simple.as_bytes()).unwrap();
    assert_eq!(opened.body[1].as_para().unwrap().props.style.as_deref(), Some("Quote"));
}

#[test]
fn paste_special_accepts_images_and_rejects_missing_or_invalid_image_data() {
    let mut edit = editor("");
    let image = crate::cmd::insert::base64_encode(&tiny_png());
    let list = run(&mut edit, "edit.pasteSpecial", json!({"picture":image,"html":"<img src='image.png'>"}));
    let ids = list["formats"].as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(ids, ["html", "picture"]);
    run(&mut edit, "edit.pasteSpecial", json!({"as":"picture","picture":image}));
    assert_eq!(edit.doc.media.len(), 1);
    for payload in [json!({"as":"picture"}), json!({"as":"picture","picture":"%%%"})] {
        assert!(edit.run("edit.pasteSpecial", &payload).is_err());
    }
}
