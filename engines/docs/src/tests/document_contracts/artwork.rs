use super::*;
use cmd::smart_art::selected_smart_art as diagram;
use skaf_docs_model::{
    InlineObject,
    smart_art::{MAX_ITEMS, MAX_LEVEL, MAX_TEXT, SmartArtLayout},
};

pub(super) fn png(w: u32, h: u32) -> Vec<u8> {
    let data = image::RgbaImage::from_pixel(w, h, image::Rgba([32, 130, 91, 255]));
    skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(data), image::ImageFormat::Png).unwrap()
}

fn reopen(data: &[u8]) -> Session {
    let mut e = Session::new(skaf_docs_docx::read(data).unwrap());
    for (i, b) in e.doc.body.iter().enumerate() {
        let Some(line) = b.as_para() else { continue };
        for start in line.object_offsets() {
            if matches!(line.object_at(start), Some(InlineObject::Graphic { .. })) {
                e.sel = crate::Selection::new(Pos::body(i, start), Pos::body(i, start + '\u{fffc}'.len_utf8()));
                return e;
            }
        }
    }
    panic!("missing graphic")
}

#[test]
fn editable_diagrams_use_a_complete_package_and_decline_foreign_graphics() {
    use skaf_docs_archive::{Archive, Compression, Limits, Writer};
    let mut e = s();
    run(&mut e, "insert.smartArt", json!({"layout":"hierarchy","items":["Team","\tDesign",{"level":1,"text":"Research"}],"colors":"colorful"}));
    let snapshot = diagram(&e).unwrap();
    assert_eq!(snapshot.design.layout, SmartArtLayout::Hierarchy);
    let mut copy = reopen(&skaf_docs_docx::write(&e.doc).unwrap());
    assert_eq!(diagram(&copy).unwrap(), snapshot);
    run(&mut copy, "smartArt.layout", json!({"layout":"venn"}));
    let updated = skaf_docs_docx::write(&copy.doc).unwrap();
    assert_eq!(diagram(&reopen(&updated)).unwrap().design.layout, SmartArtLayout::Venn);
    let mut source = Archive::open(&updated, Limits::new(1024, 64 << 20)).unwrap();
    for part in ["quickStyle", "colors", "layout", "drawing", "data"] {
        assert!(source.contains(&format!("word/diagrams/{part}1.xml")));
    }
    let mut out = Writer::new();
    for name in source.names().map(|n| n.into_owned()).collect::<Vec<_>>() {
        let mut bytes = source.read(&name, 16 << 20).unwrap().unwrap();
        match name.as_str() {
            "[Content_Types].xml" => {
                let types = std::str::from_utf8(&bytes).unwrap();
                for mime in ["diagramData+xml", "diagramDrawing+xml"] {
                    assert!(types.contains(mime));
                }
            }
            "word/diagrams/data1.xml" => bytes = String::from_utf8(bytes).unwrap().replace("<dgm:bg/>", "<dgm:bg><a:noFill/></dgm:bg>").into_bytes(),
            _ => (),
        }
        out.add(&name, &bytes, Compression::Deflated).unwrap();
    }
    let mut changed = reopen(&out.finish().unwrap());
    assert!(diagram(&changed).is_none());
    assert!(changed.run("smartArt.layout", &json!({"layout":"cycle"})).is_err());
}

#[test]
fn diagram_edits_keep_item_colors_and_undo_individually() {
    let mut e = s();
    run(&mut e, "insert.smartArt", json!({"layout":"process"}));
    let original = diagram(&e).unwrap();
    assert!(!original.has_custom_colors());
    let steps = [
        ("smartArt.items", json!({"items":["Set",{"text":"Pair","color":"#31bdac"},"\tSubset"]})),
        ("smartArt.demote", json!({"index":1})),
        ("smartArt.promote", json!({"index":1})),
        ("smartArt.addShape", json!({"after":0,"text":"Extra"})),
        ("smartArt.layout", json!({"layout":"cycle"})),
        ("smartArt.itemColor", json!({"index":2})),
        ("smartArt.itemColor", json!({"index":0,"color":"123456"})),
        ("smartArt.colors", json!({"variant":"accent4"})),
    ];
    let mut history = Vec::new();
    for (i, (id, args)) in steps.into_iter().enumerate() {
        history.push(diagram(&e).unwrap());
        run(&mut e, id, args);
        let view = diagram(&e).unwrap();
        match i {
            1 => assert_eq!((view.items[1].level, view.items[2].level), (1, 2)),
            3 | 4 => {
                assert_eq!(view.items[1].text, "Extra");
                assert_eq!(view.items[2].color.unwrap().hex(), "31BDAC");
            }
            5 | 7 => assert!(!view.has_custom_colors()),
            _ => assert!(view.has_custom_colors()),
        }
    }
    for previous in history.iter().rev() {
        action(&mut e, "edit.undo");
        assert_eq!(diagram(&e).as_deref(), Some(&**previous));
    }
    assert!(e.run("smartArt.promote", &json!({"index":0})).is_err());
    run(&mut e, "picture.size", json!({"width":140,"height":100,"lockAspect":false}));
}

#[test]
fn invalid_diagram_properties_never_replace_the_selection_or_expand_limits() {
    let mut e = s();
    run(&mut e, "insert.smartArt", json!({"items":[{"text":"Tint","color":"001234"}]}));
    let snapshot = diagram(&e).unwrap();
    for command in ["insert.smartArt", "smartArt.items"] {
        for invalid in [json!([]), json!({}), json!(false), json!(7), json!("purple")] {
            assert!(e.run(command, &json!({"items":[{"text":"Bad","color":invalid}]})).is_err());
            assert_eq!(diagram(&e).unwrap(), snapshot);
        }
        run(&mut e, command, json!({"items":[{"text":"One","color":null},{"text":"Two"}]}));
        assert!(!diagram(&e).unwrap().has_custom_colors());
        action(&mut e, "edit.undo");
        assert_eq!(diagram(&e).unwrap(), snapshot);
    }
    for rejected in [json!({"items":[]}), json!({"items":"flat"}), json!({"items":[2]}), json!({"layout":2}), json!({"layout":"undefined"})] {
        assert!(e.run("insert.smartArt", &rejected).is_err());
    }
    let many = vec![json!({"level":50000,"text":"λ".repeat(MAX_TEXT+200)}); MAX_ITEMS * 3];
    run(&mut e, "insert.smartArt", json!({"width":1e30,"height":-10,"layout":"hierarchy","items":many}));
    let art = diagram(&e).unwrap();
    assert_eq!(art.items.len(), MAX_ITEMS);
    assert!(art.items.iter().all(|v| v.level <= MAX_LEVEL && v.text.chars().count() <= MAX_TEXT));
    let _ = e.run("smartArt.addShape", &json!({}));
    assert_eq!(diagram(&e).unwrap().items.len(), MAX_ITEMS);
    let registry = cmd::registry();
    for spec in registry.all().iter().filter(|spec| spec.id.starts_with("smartArt.")) {
        for args in [Value::Null, json!({}), json!({"index":-1,"after":1e300,"items":[{"level":[]}],"variant":false,"layout":{}})] {
            assert!(!crate::tests::caught_panic(&registry, &e.run(spec.id, &args)));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn imported_html_and_markdown_fit_only_oversize_images() {
    let uri = |w, h| format!("data:image/png;base64,{}", cmd::insert::base64_encode(&png(w, h)));
    let banner = uri(1024, 256);
    let src = format!("![cover]({banner})\n\n![badge]({})", uri(48, 24));
    let imported = crate::io::open_bytes("photos.md", src.as_bytes()).unwrap();
    let mut pasted = s();
    run(&mut pasted, "edit.pasteSpecial", json!({"as":"html","html":format!("<p><img src='{banner}'></p>")}));
    for (doc, count) in [(&imported, 2), (&pasted.doc, 1)] {
        let mut sizes = Vec::new();
        doc.objects_in_reading_order(&mut |o| {
            if let InlineObject::Image { w, h, .. } = o {
                sizes.push((*w, *h))
            }
        });
        assert_eq!(sizes.len(), count);
        let (w, h) = sizes[0];
        assert!((w - crate::io::text_width(doc)).abs() < 0.01 && (w / 4. - h).abs() < 0.01);
        if count == 2 {
            assert_eq!(sizes[1], (36., 18.));
        }
    }
}

#[test]
fn mixed_script_font_families_can_be_changed_separately() {
    let mut e = draft("Draft 中文");
    action(&mut e, "select.all");
    let fonts = |e: &Session| {
        let attrs = e.doc.body[0].as_para().unwrap().props_of_char(0).clone();
        (attrs.font, attrs.font_ea)
    };
    let initial = fonts(&e);
    run(&mut e, "format.font", json!({"name":"Georgia","eastAsia":"SimSun"}));
    let pair = fonts(&e);
    assert_eq!(action(&mut e, "format.state")["fontEastAsia"], "SimSun");
    run(&mut e, "format.font", json!({"eastAsia":"SimHei"}));
    assert_eq!(fonts(&e), (Some("Georgia".into()), Some("SimHei".into())));
    for expected in [pair, initial] {
        action(&mut e, "edit.undo");
        assert_eq!(fonts(&e), expected);
    }
    for args in [json!({}), json!({"eastAsia":"  "})] {
        assert!(e.run("format.font", &args).is_err());
    }
}
