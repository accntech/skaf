use super::redlines::extract;
use super::*;
use skaf_docs_model::{
    CharProps, InlineObject, Paragraph, PartKind,
    fill::{Fill, GradientKind, PathShape},
    para_block,
    section::PageVAlign,
};

const TABLE: &str = r#"<html><body><table style="width:100%">
<tr><th>Inventory</th><th>Amount</th></tr>
<tr><td>Folders</td><td style="text-align:right">3478</td></tr>
<tr><td>Notebooks</td><td align="right">172</td></tr>
</table></body></html>"#;

fn upload(e: &mut Session, name: &str, bytes: &[u8]) {
    run(e, "file.open", json!({"path":name,"data":cmd::insert::base64_encode(bytes)}));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn imported_text_uses_regional_paper_but_existing_sections_win() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("inventory.html");
    std::fs::write(&file, TABLE).unwrap();
    for (locale, size) in [("it-IT", (595.28, 841.89)), ("en-US", (612., 792.))] {
        let mut e = s();
        e.system_region = skaf_docs_geom::Region::from_tag(locale);
        run(&mut e, "file.open", json!({"path":file}));
        let paper = |e: &Session| (e.doc.last_section.page_w, e.doc.last_section.page_h);
        assert_eq!(paper(&e), size);
        assert!(e.doc.body.iter().find_map(|b| b.as_table()).unwrap().total_width() <= e.doc.last_section.text_width() + 0.5);
        for (path, value) in [("draft.md", "# Title\n\n| A | B |\n|---|---|\n| 3 | 6 |"), ("d.txt", "Draft"), ("index.html", TABLE)] {
            upload(&mut e, path, value.as_bytes());
            assert_eq!(paper(&e), size);
        }
        for (w, h) in [(530., 720.), (612., 792.)] {
            let mut d = Document::from_text("Custom sheet");
            d.last_section.page_w = w;
            d.last_section.page_h = h;
            for name in ["draft.rtf", "draft.odt", "draft.docx"] {
                upload(&mut e, name, &crate::io::save_bytes(name, &d).unwrap());
                let (x, y) = paper(&e);
                assert_eq!((x.round(), y.round()), (w, h));
            }
        }
    }
}

#[test]
fn html_header_and_numeric_alignment_stay_local_to_the_cell() {
    let mut e = s();
    upload(&mut e, "input.html", TABLE.as_bytes());
    let xml = extract(&skaf_docs_docx::write(&e.doc).unwrap(), "word/document.xml");
    for (fragment, bold, right) in
        [("Inventory", true, false), ("Amount", true, false), ("3478", false, true), ("172", false, true), ("Folders", false, false)]
    {
        let cell = xml.split("<w:tc>").find(|part| part.contains(fragment)).unwrap().split("</w:tc>").next().unwrap();
        assert_eq!(cell.contains("<w:b/>"), bold, "{fragment}");
        assert_eq!(cell.contains(r#"w:val="right""#), right, "{fragment}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_checks_path_before_writing_and_preserves_header_contrast() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = draft("Page text");
    let heading = Paragraph::with_text("REPORT", CharProps { size: Some(30.), ..Default::default() });
    let key = e.doc.add_part(PartKind::Header, vec![para_block(heading)]);
    e.doc.last_section.headers.default = Some(key);
    for name in ["draft.rtf", "notes.txt", "noextension", "image.png.docx", "page.png", "second.PNG"] {
        let path = dir.path().join(name);
        std::fs::write(&path, b"original").unwrap();
        let result = e.run("file.exportPng", &json!({"path":path,"scale":1.}));
        let data = std::fs::read(path).unwrap();
        if name.to_lowercase().ends_with(".png") {
            result.unwrap();
            assert!(data.starts_with(b"\x89PNG"));
            let pixels = image::load_from_memory(&data).unwrap().to_luma8();
            assert!(pixels.rows().take(pixels.height() as usize / 10).flatten().any(|pixel| pixel.0[0] < 60));
        } else {
            assert!(matches!(result, Err(crate::CmdError::Params(_))));
            assert_eq!(data, b"original");
        }
    }
}

#[test]
fn page_alignment_commands_accept_aliases_and_serialize_canonical_names() {
    use PageVAlign::*;
    let mut e = s();
    let id = "layout.verticalAlign";
    assert!(e.registry.get(id).unwrap().params.contains("justify"));
    for (value, expected) in
        [("justify", Justify), ("both", Justify), ("center", Center), ("justified", Justify), ("bottom", Bottom), ("top", Top), ("unknown", Top)]
    {
        run(&mut e, id, json!({"value":value}));
        assert_eq!(cmd::page::sect(&e).valign, expected);
    }
    run(&mut e, id, json!({"value":"justify"}));
    action(&mut e, "edit.undo");
    let mut input = serde_json::to_value(cmd::page::sect(&e)).unwrap();
    assert_eq!(input["valign"], "top");
    for canonical in ["center", "justify", "bottom", "top"] {
        input["valign"] = json!(canonical);
        run(&mut e, "layout.pageSetup", json!({"section":input}));
        assert_eq!(serde_json::to_value(cmd::page::sect(&e)).unwrap()["valign"], canonical);
    }
}

#[test]
fn web_layout_width_is_temporary() {
    let mut e = draft(&"Words across the available width. ".repeat(120));
    action(&mut e, "view.draft");
    assert_eq!(e.layout().pages[0].w, 800.);
    e.view.web_width = 1440.;
    for (id, width) in [("view.webLayout", 1440.), ("view.draft", 800.), ("view.outline", 800.)] {
        action(&mut e, id);
        assert_eq!(e.layout().pages[0].w, width);
    }
    let prefs = serde_json::to_value(&e.view).unwrap();
    assert!(prefs.get("webWidth").is_none());
    assert_eq!(serde_json::from_value::<crate::ViewState>(prefs).unwrap().web_width, 800.);
}

fn paints(e: &Session) -> Vec<Option<Fill>> {
    cmd::objects::all_objects(e)
        .into_iter()
        .filter_map(|(_, obj)| match obj {
            InlineObject::Shape { fill, .. } => Some(fill),
            _ => None,
        })
        .collect()
}

#[test]
fn fills_apply_to_all_selected_shapes_and_slider_edits_merge() {
    let mut e = s();
    run(&mut e, "insert.shape", json!({"kind":"rectangle"}));
    run(&mut e, "select.collapse", json!({"end":true}));
    run(&mut e, "insert.shape", json!({"kind":"ellipse"}));
    run(&mut e, "select.objects", json!({"index":0}));
    run(&mut e, "select.addObject", json!({"index":1}));
    let fill = "shape.fill";
    let before = paints(&e);
    assert_eq!(before.len(), 2);
    let mark = e.undo_mark();
    for alpha in [15, 25, 35] {
        run(&mut e, fill, json!({"color":"DDAA00","transparency":alpha}));
    }
    e.merge_undo_since(mark);
    assert_eq!(e.undo_mark(), mark + 1);
    run(&mut e, fill, json!({"color":"223344"}));
    assert_eq!(
        paints(&e),
        vec![Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: skaf_docs_model::Rgb(34, 51, 68), transparency: 35. })); 2]
    );
    run(
        &mut e,
        fill,
        json!({"gradient":{"type":"rectangular","focus":[50,50,50,50],"stops":[{"color":"FFFFFF","pos":100,"transparency":25},{"color":"000000","pos":0}]}}),
    );
    let path = paints(&e);
    let Some(Fill::Gradient(g)) = &path[0] else { panic!() };
    assert_eq!(g.kind, GradientKind::Path { shape: PathShape::Rect, focus: [50.; 4] });
    assert!(g.rot_with_shape && g.stops[1].ink.transparency == 25. && g.stops[0].pos == 0.);
    run(
        &mut e,
        fill,
        json!({"gradient":{"type":"linear","angle":-90,"stops":[{"color":"990000","pos":-1,"transparency":1234},{"color":"00FF00","pos":1e30}]}}),
    );
    let linear = paints(&e);
    let Some(Fill::Gradient(g)) = &linear[1] else { panic!() };
    assert_eq!(g.kind, GradientKind::Linear { angle: 270., scaled: false });
    assert_eq!((g.stops[0].ink.transparency, g.stops[0].pos, g.stops[1].pos), (100., 0., 100.));
    action(&mut e, "edit.undo");
    assert_eq!(paints(&e), path);
    for _ in 0..3 {
        action(&mut e, "edit.undo");
    }
    e.merge_undo_since(mark + 10);
    assert_eq!(e.undo_mark(), mark);
    assert_eq!(paints(&e), before);
    run(&mut e, fill, json!({"color":null}));
    assert_eq!(paints(&e), [None, None]);
    for invalid in [json!(true), json!({"stops":[]}), json!({"type":"spiral","stops":[{"pos":0,"color":"FF0000"},{"pos":100,"color":"000000"}]})] {
        assert!(e.run(fill, &json!({"gradient":invalid})).is_err());
    }
}
