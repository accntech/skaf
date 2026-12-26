use super::*;
use serde_json::Value;
use skaf_docs_model::effects::{MAX_BLUR, MAX_DISTANCE, Shadow};
use skaf_docs_model::{
    Document, InlineObject, Rgb,
    props::{TabAlign, TabLeader},
};

fn body(content: &str) -> Session {
    Session::new(Document::from_text(content))
}
fn command(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}

#[test]
fn paragraph_tab_commands_merge_and_clear_inherited_stops_with_undo() {
    let mut edit = body("Unit\tPrice");
    run(&mut edit, "para.style", json!({"style":"Header"}));
    let stops = |edit: &Session| {
        let p = &edit.doc.para_at(&edit.sel.drag.end).unwrap().props;
        edit.doc.styles.resolve_para(p).tabs.iter().map(|t| (t.pos, t.appearance.align, t.appearance.leader)).collect::<Vec<_>>()
    };
    assert_eq!(stops(&edit).len(), 2);
    run(&mut edit, "para.tabs", json!({"set":[{"pos":105.,"align":"decimal","leader":"dot"},{"pos":307.}],"clear":[234.],"default":20.}));
    assert_eq!(
        stops(&edit),
        [(105., TabAlign::Decimal, TabLeader::Dot), (307., TabAlign::Left, TabLeader::None), (468., TabAlign::Right, TabLeader::None)]
    );
    assert_eq!(edit.doc.settings.default_tab, 20.);
    run(&mut edit, "para.tabs", json!({"set":[{"pos":307.,"align":"bar"}]}));
    assert!(stops(&edit).contains(&(307., TabAlign::Bar, TabLeader::None)));
    run(&mut edit, "para.tabs", json!({"clearAll":true}));
    assert!(stops(&edit).is_empty());
    command(&mut edit, "edit.undo");
    assert_eq!(stops(&edit).len(), 3);
    for _ in 0..2 {
        command(&mut edit, "edit.undo");
    }
    assert_eq!(stops(&edit).len(), 2);
    assert_eq!(edit.doc.settings.default_tab, 36.);
    for invalid in [json!({"set":[{"pos":f64::MAX}]}), json!({"clear":"invalid"})] {
        assert!(edit.run("para.tabs", &invalid).is_err());
    }

    let old = edit.doc.settings.default_tab;
    run(&mut edit, "para.tabs", json!({"default":70.}));
    assert_eq!(edit.doc.settings.default_tab, 70.);
    command(&mut edit, "edit.undo");
    assert_eq!(edit.doc.settings.default_tab, old);
    assert_eq!(text(&edit), "Unit\tPrice");
    command(&mut edit, "edit.redo");
    assert_eq!(edit.doc.settings.default_tab, 70.);
}

#[test]
fn paragraph_and_page_border_side_maps_define_only_the_specified_edges() {
    let mut edit = body("Credit");
    let side = json!({"style":"double","width":1.25,"color":"BE1506"});
    let edges = ["top", "bottom", "left", "right"].into_iter().map(|name| (name.to_owned(), side.clone())).collect::<serde_json::Map<_, _>>();
    run(&mut edit, "para.borders", json!({"sides":edges}));
    let read = |edit: &Session| edit.doc.para_at(&edit.sel.drag.end).unwrap().props.borders.unwrap();
    let borders = read(&edit);
    for side in [borders.outer[0], borders.outer[2], borders.outer[3], borders.outer[1]] {
        let side = side.unwrap();
        assert_eq!((side.style, side.metrics.width, side.color), (BorderStyle::Double, 1.25, Some(Rgb(190, 21, 6))));
    }
    assert!(borders.seams[0].is_none());
    run(&mut edit, "para.borders", json!({"sides":{}}));
    assert!(!read(&edit).any_visible());
    run(&mut edit, "design.pageBorders", json!({"sides":{"top":{"style":"dashed","width":3.5}},"applyTo":"document"}));
    let page = edit.doc.last_section.page_borders.unwrap();
    assert_eq!(page.outer[0].map(|side| (side.style, side.metrics.width)), Some((BorderStyle::Dashed, 3.5)));
    assert!(page.outer[3].is_none());
    run(&mut edit, "design.pageBorders", json!({"kind":"box","style":"thick"}));
    assert_eq!(edit.doc.last_section.page_borders.unwrap().outer[3].unwrap().style, BorderStyle::Thick);
    run(&mut edit, "design.pageBorders", json!({"sides":{}}));
    assert!(edit.doc.last_section.page_borders.is_none());
}

#[test]
fn replacing_an_imported_shape_clears_its_previous_geometry_and_effects_are_undoable() {
    let mut edit = s();
    run(&mut edit, "insert.shape", json!({"kind":"rectangle"}));
    let (pos, _) = cmd::objects::selected(&edit).unwrap();
    let sh = edit.doc.para_mut(pos.story, &pos.path).unwrap().object_at_mut(pos.off).unwrap();
    let InlineObject::Shape { extra, .. } = sh else { panic!("Expected a shape") };
    extra.odf_geometry = Some(Arc::new(r#"<draw:enhanced-geometry draw:type="star5"/>"#.to_owned()));
    let selected = |edit: &Session| cmd::objects::selected(edit).unwrap().1;
    assert!(matches!(selected(&edit),InlineObject::Shape{extra,..} if extra.odf_geometry.is_some()));
    run(&mut edit, "shape.change", json!({"kind":"ellipse"}));
    assert!(matches!(selected(&edit),InlineObject::Shape{extra,..} if extra.odf_geometry.is_none()));
    let effect = |edit: &Session| match selected(edit) {
        InlineObject::Shape { effects, float, .. } => (effects, float.effect),
        _ => panic!("Expected a shape"),
    };
    assert!(effect(&edit).0.is_empty());
    run(&mut edit, "shape.effects", json!({"shadow":"offsetBottomRight","glow":{"color":"F6143B","size":9},"softEdge":6}));
    let (props, extent) = effect(&edit);
    assert_eq!(props.shadow, Shadow::preset("offsetBottomRight"));
    assert_eq!(props.glow.map(|g| (g.color, g.falloff.radius)), Some((Rgb(246, 20, 59), 9.)));
    assert_eq!(props.soft_edge, Some(6.));
    assert!(extent.iter().all(|v| *v >= 9.));
    run(&mut edit, "shape.effects", json!({"glow":null}));
    let (props, _) = effect(&edit);
    assert!(props.glow.is_none() && props.shadow.is_some() && props.soft_edge == Some(6.));
    command(&mut edit, "edit.undo");
    assert_eq!(effect(&edit).0.glow.unwrap().falloff.radius, 9.);
    run(&mut edit, "shape.effects", json!({"shadow":{"blur":2e30,"distance":-4,"angle":2e20,"transparency":420},"softEdge":-2}));
    let (props, _) = effect(&edit);
    let shadow = props.shadow.unwrap();
    assert_eq!((shadow.blur, shadow.distance, shadow.transparency), (MAX_BLUR, 0., 100.));
    assert!((0. ..360.).contains(&shadow.angle));
    assert!(props.soft_edge.is_none());
    run(&mut edit, "shape.effects", json!({"shadow":{"distance":2e9}}));
    assert_eq!(effect(&edit).0.shadow.unwrap().distance, MAX_DISTANCE);
    assert!(edit.run("shape.effects", &json!({"shadow":"perspective"})).is_err());
    run(&mut edit, "select.collapse", json!({"end":true}));
    run(&mut edit, "text.insert", json!({"text":"Exit"}));
    assert!(edit.run("shape.effects", &json!({"shadow":null})).is_err());
}

#[test]
fn asian_typography_applies_to_selected_paragraphs_and_can_report_or_undo() {
    let mut edit = body("甲\n乙\n丙");
    command(&mut edit, "select.all");
    let applied = run(&mut edit, "para.asianTypography", json!({"kinsoku":false,"wordWrap":false,"topLinePunct":true}));
    assert_eq!(applied["asianTypography"]["kinsoku"], false);
    assert_eq!(applied["asianTypography"]["autoSpaceDE"], true);
    let prior = |edit: &Session| {
        edit.doc
            .body
            .iter()
            .filter_map(|b| b.as_para())
            .map(|p| (p.props.kinsoku, p.props.word_wrap, p.props.top_line_punct, p.props.overflow_punct))
            .collect::<Vec<_>>()
    };
    assert_eq!(prior(&edit), [(Some(false), Some(false), Some(true), None); 3]);
    command(&mut edit, "edit.undo");
    assert_eq!(prior(&edit), [(None, None, None, None); 3]);
    assert_eq!(command(&mut edit, "para.asianTypography")["asianTypography"]["kinsoku"], true);
}

#[test]
fn a_selection_ending_at_a_paragraph_boundary_formats_only_paragraphs_it_contains() {
    let mut edit = body("Records\nArchive");
    let align = |edit: &Session| [0, 1].map(|row| edit.doc.para_at(&Pos::body(row, 0)).unwrap().props.align);
    run(&mut edit, "caret.set", json!({"pos":Pos::body(0,3)}));
    command(&mut edit, "select.paragraph");
    assert_eq!(edit.selected_text(), "Records\n");
    command(&mut edit, "para.alignCenter");
    assert_eq!(align(&edit), [Some(skaf_docs_model::Align::Center), None]);
    for (start, end, want) in [
        ((1, 0), (0, 0), [Some(skaf_docs_model::Align::Center), None]),
        ((0, 0), (1, 1), [Some(skaf_docs_model::Align::Center), Some(skaf_docs_model::Align::Center)]),
        ((1, 0), (1, 0), [None, Some(skaf_docs_model::Align::Center)]),
    ] {
        let mut edit = body("Records\nArchive");
        select(&mut edit, start, end);
        run(&mut edit, "para.align", json!({"value":"center"}));
        assert_eq!(align(&edit), want);
    }
}

#[test]
fn unicode_case_mapping_preserves_selection_and_attributes_across_byte_count_changes() {
    for (original, selected, operation, converted, range) in
        [("LİqZ", "İq", "lower", "Li\u{307}qZ", "i\u{307}q"), ("ıqZ", "ıq", "upper", "IQZ", "IQ")]
    {
        let mut edit = body(original);
        run(&mut edit, "select.text", json!({"text":selected}));
        run(&mut edit, "format.changeCase", json!({"mode":operation}));
        assert_eq!(text(&edit), converted);
        assert_eq!(edit.selected_text(), range);
    }
    let mut edit = body("İq");
    select(&mut edit, (0, "İ".len()), (0, "İq".len()));
    run(&mut edit, "format.bold", json!({"value":true}));
    command(&mut edit, "select.all");
    run(&mut edit, "format.changeCase", json!({"mode":"lower"}));
    let result = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
    assert_eq!(result.text, "i\u{307}q");
    for byte in [0, 1] {
        assert_ne!(result.props_of_char(byte).bold, Some(true));
    }
    assert_eq!(result.props_of_char("i\u{307}".len()).bold, Some(true));
    run(&mut edit, "text.insert", json!({"text":"X","raw":true}));
    assert_eq!(text(&edit), "X");
    let mut edit = body("first place 3.25 kilograms and then add 1.2 more.");
    command(&mut edit, "select.all");
    run(&mut edit, "format.changeCase", json!({"mode":"sentence"}));
    assert_eq!(text(&edit), "First place 3.25 kilograms and then add 1.2 more.");
}

#[test]
fn document_grid_reports_geometry_enforces_bounds_and_records_undo() {
    let mut edit = body("文書の設定");
    let prior = edit.undo_depth();
    let result = run(&mut edit, "layout.documentGrid", json!({"type":"linesAndChars","linesPerPage":36,"charsPerLine":32}));
    assert_eq!(result["type"], "linesAndChars");
    assert_eq!((result["linesPerPage"].as_u64(), result["charsPerLine"].as_u64()), (Some(36), Some(32)));
    let grid = crate::cmd::page::sect(&edit).doc_grid.unwrap();
    assert!((grid.line_pitch - 18.).abs() < 1e-3);
    assert_eq!(edit.undo_depth(), prior + 1);
    let bounded = run(&mut edit, "layout.documentGrid", json!({"linePitch":-7,"charSpace":1e16}));
    assert_eq!(bounded["linePitch"], 1.);
    assert!(bounded["charPitch"].as_f64().unwrap() <= 1584.);
    assert!(edit.run("layout.documentGrid", &json!({"type":"diagonal"})).is_err());
    for _ in 0..2 {
        command(&mut edit, "edit.undo");
    }
    assert!(crate::cmd::page::sect(&edit).doc_grid.is_none());
}

#[test]
fn icons_insert_as_transparent_images_and_recolor_without_changing_their_alpha() {
    let mut edit = s();
    assert_eq!(run(&mut edit, "insert.icon", json!({"query":"envelope"}))["icons"][0]["id"], "mail");
    assert_eq!(edit.ui_requests.last(), Some(&json!({"open":"icons"})));
    assert!(command(&mut edit, "insert.icon")["icons"].as_array().unwrap().len() >= 40);
    for bad in [json!({"id":"invalid"}), json!({"id":"heart","color":"coral"})] {
        assert!(edit.run("insert.icon", &bad).is_err());
    }
    let response = run(&mut edit, "insert.icon", json!({"id":"heart","size":48,"color":"BB240F"}));
    assert_eq!(response["icon"], "heart");
    assert_eq!((response["width"].as_f64(), response["height"].as_f64()), (Some(48.), Some(48.)));
    let picture = |edit: &Session| {
        let (_, image) = cmd::objects::selected(edit).unwrap();
        let InlineObject::Image { media, w, h, alt, .. } = image else { panic!("Expected icon") };
        assert_eq!((w, h, alt.as_str()), (48., 48., "Heart"));
        skaf_docs_geom::picture::decode_memory(&edit.doc.media[&media]).unwrap().to_rgba8()
    };
    let original = picture(&edit);
    assert_eq!(original.dimensions(), (200, 200));
    assert!(original.pixels().any(|p| p[3] == 255));
    assert!(original.pixels().filter(|p| p[3] == 255).all(|p| p.0[..3] == [187, 36, 15]));
    assert_eq!(original.get_pixel(0, 0)[3], 0);
    assert_eq!(skaf_docs_docx::read(&skaf_docs_docx::write(&edit.doc).unwrap()).unwrap().media.len(), 1);
    run(&mut edit, "picture.iconColor", json!({"color":"296387"}));
    let recolor = picture(&edit);
    assert!(recolor.pixels().zip(original.pixels()).all(|(v, old)| v[3] == old[3] && (v[3] == 0 || v.0[..3] == [41, 99, 135])));
    assert!(edit.run("picture.iconColor", &json!({})).is_err());
}
