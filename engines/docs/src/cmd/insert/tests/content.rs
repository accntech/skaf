use super::*;

fn markers(s: &Session) -> Vec<(Vec<u32>, String, bool)> {
    let mut found = Vec::new();
    s.doc.visit_paragraphs(StoryRef::Body, |route, para| {
        for object in &para.objects {
            let (label, opens) = match object {
                InlineObject::BookmarkStart { name } => (name, true),
                InlineObject::BookmarkEnd { name } => (name, false),
                _ => continue,
            };
            found.push((route.to_vec(), label.clone(), opens));
        }
    });
    found
}

#[test]
fn bookmark_roundtrip_navigation_moves_redefinition_and_undo() {
    for relocate in [false, true] {
        let mut s = state("Lake shore\nriver road");
        s.sel = Selection::new(Pos::body(0, 5), Pos::body(1, 5));
        invoke(&mut s, "insert.bookmark", json!({"name":"Course"}));
        let points = |start: u32| [(vec![start], "Course".into(), true), (vec![1], "Course".into(), false)];
        assert_eq!(markers(&s), points(0));
        invoke(&mut s, "edit.goto", json!({"bookmark":"Course"}));
        let selected = s.selected_text();
        assert!(selected.starts_with("shore") && selected.ends_with("river"));
        pick(&mut s, "road");
        if relocate {
            invoke(&mut s, "insert.bookmark", json!({"name":"Course"}));
            assert_eq!(markers(&s), points(1));
            assert_eq!(crate::cmd::references::bookmark_text(&s.doc, "Course").as_deref(), Some("road"));
            pick(&mut s, "road");
        }
        invoke(&mut s, "insert.deleteBookmark", json!({"name":"Course"}));
        assert!(markers(&s).is_empty());
        assert_eq!(s.selected_text(), "road");
        assert_eq!(s.doc.plain_text(StoryRef::Body), "Lake shore\nriver road");
        assert!(s.run("insert.deleteBookmark", &json!({"name":"Course"})).is_err());
        call(&mut s, "edit.undo");
        assert_eq!(markers(&s), points(u32::from(relocate)));
    }
}

#[test]
fn deleting_duplicate_bookmarks_preserves_multibyte_offsets_and_other_objects() {
    let mut s = state("á猫BC");
    let para = s.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    for (offset, kind, name) in [(7, false, "Many"), (6, false, "Many"), (5, true, "Keep"), (2, true, "Many"), (0, true, "Many")] {
        let marker = if kind { InlineObject::BookmarkStart { name: name.into() } } else { InlineObject::BookmarkEnd { name: name.into() } };
        para.insert_object(offset, marker, &CharProps::default()).unwrap();
    }
    s.sel = Selection::caret(Pos::body(0, para.len()));
    invoke(&mut s, "insert.deleteBookmark", json!({"name":"Many"}));
    assert_eq!(markers(&s), [(vec![0], "Keep".into(), true)]);
    assert_eq!(paragraph(&s, 0).plain_text(), "á猫BC");
    assert_eq!(s.sel.drag.end.off, paragraph(&s, 0).len());
}

#[test]
fn bookmark_names_count_unicode_scalars_and_limit_punctuation() {
    for valid in ["R", "Rate42", "Rate_Draft_1", "_Internal", "верхняя_строка", &"z".repeat(40), &"ъ".repeat(40)] {
        assert!(bookmark_name_ok(valid), "{valid}");
        let mut s = state("Memo");
        invoke(&mut s, "insert.bookmark", json!({"name":valid}));
    }
    for invalid in ["", "3Rate", "a&b", "a!b", "a-b", "a.b", "a b", &"z".repeat(41), &"ъ".repeat(41)] {
        assert!(!bookmark_name_ok(invalid), "{invalid}");
        let mut s = state("Memo");
        assert!(s.run("insert.bookmark", &json!({"name":invalid})).is_err());
    }
}

#[test]
fn cover_precedes_the_first_table_and_retains_document_order() {
    let mut d = Document::from_text("Back matter");
    d.body.insert(0, Arc::new(Block::Grid(Table::new(1, 1, 160.))));
    let mut s = Session::new(d);
    invoke(&mut s, "insert.coverPage", json!({"title":"Field Notes"}));
    assert!(s.doc.body[0].as_para().is_some());
    let title = s.doc.body.iter().position(|block| block.as_para().is_some_and(|p| p.text == "Field Notes")).unwrap();
    let table = s.doc.body.iter().position(|block| block.as_table().is_some()).unwrap();
    assert_eq!((title, table), (8, 26));
    assert_eq!(s.doc.body[table + 1].as_para().unwrap().text, "Back matter");
}

#[test]
fn private_use_symbols_use_symbol_font_while_other_scalars_use_text_font() {
    for (input, family, parts) in [
        ("\u{f042}Q", "Custom family", vec![(1, Some("Custom family")), (4, None)]),
        ("😀", "Wingdings", vec![(1, None)]),
        ("♥", "DejaVu Sans", vec![(1, None)]),
    ] {
        let mut s = state("X");
        call(&mut s, "caret.docEnd");
        invoke(&mut s, "insert.symbol", json!({"char":input,"font":family}));
        type_text(&mut s, "Y");
        let p = paragraph(&s, 0);
        assert_eq!(p.text, format!("X{input}Y"));
        for (offset, symbol_family) in parts {
            let props = p.props_of_char(offset);
            assert_eq!(props.sym_font.as_deref(), symbol_family);
            if symbol_family.is_none() {
                assert_eq!(props.font.as_deref(), Some(family));
            }
        }
        assert_eq!(p.props_of_char(1 + input.len()).font, None);
        assert!(s.run("insert.symbol", &json!({"char":""})).is_err());
    }
}

fn bitmap(w: u32, h: u32, kind: image::ImageFormat) -> Vec<u8> {
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([25, 68, 201])));
    skaf_docs_geom::picture::encode_format(&img, kind).unwrap()
}

#[test]
fn an_extreme_picture_width_reduces_to_a_finite_proportional_size() {
    let data = bitmap(3, 333, image::ImageFormat::Png);
    let mut s = state("");
    let added = invoke(&mut s, "insert.picture", json!({"data":objects::base64_encode(&data),"width":3e38}));
    let width = added["width"].as_f64().unwrap();
    let height = added["height"].as_f64().unwrap();
    assert!(width.is_finite() && height.is_finite());
    assert!((height / width - 111.).abs() < 0.01);
    let native = crate::io::save_bytes("picture.json", &s.doc).unwrap();
    assert!(crate::io::open_bytes("picture.json", &native).is_ok());
}

#[test]
fn tiff_jpeg_compression_is_rejected_without_mutating_media() {
    let tiff = bitmap(6, 3, image::ImageFormat::Tiff);
    let mut tagged = tiff.clone();
    assert_eq!(&tagged[..4], b"II*\0");
    let directory = u32::from_le_bytes(tagged[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(tagged[directory..directory + 2].try_into().unwrap()) as usize;
    let fields = &mut tagged[directory + 2..directory + 2 + 12 * count];
    let compress = fields.chunks_exact_mut(12).find(|item| item[..2] == 259u16.to_le_bytes()).unwrap();
    compress[8..10].copy_from_slice(&7u16.to_le_bytes());
    assert_eq!(skaf_docs_render::image_size(&tagged), Some((6, 3)));
    let mut s = state("");
    for command in ["insert.picture", "picture.change"] {
        let before = s.doc.media.clone();
        let error = s.run(command, &json!({"data":objects::base64_encode(&tagged)})).unwrap_err();
        assert!(error.to_string().contains("TIFF"));
        assert_eq!(s.doc.media, before);
        if before.is_empty() {
            invoke(&mut s, "insert.picture", json!({"data":objects::base64_encode(&tiff)}));
            assert_eq!(s.doc.media.len(), 1);
        }
    }
}

#[test]
fn base64_accepts_padded_standard_and_url_safe_data() {
    for (text, expected) in [("", ""), ("b", "Yg=="), ("be", "YmU="), ("bed", "YmVk"), ("cable", "Y2FibGU=")] {
        assert_eq!(objects::base64_encode(text.as_bytes()), expected);
        assert_eq!(objects::base64_decode(expected).as_deref(), Some(text.as_bytes()));
    }
    let input: Vec<u8> = (0..=255u8).rev().cycle().take(515).collect();
    for length in 0..=input.len() {
        let transfer = objects::base64_encode(&input[..length]);
        assert_eq!(transfer.len(), 4 * length.div_ceil(3));
        assert!(!transfer.contains(['\r', '\n']));
        assert_eq!(objects::base64_decode(&transfer).as_deref(), Some(&input[..length]));
    }
    assert_eq!(objects::base64_encode(&[251, 255, 255]), "+///");
    assert_eq!(objects::base64_decode("-___"), Some(vec![251, 255, 255]));
    assert_eq!(objects::base64_decode("Y g\n"), Some(b"b".to_vec()));
    for invalid in ["!!!", "!!!!"] {
        assert!(objects::base64_decode(invalid).is_none());
    }
}
