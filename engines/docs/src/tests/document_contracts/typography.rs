use super::*;
use skaf_docs_model::{
    CharProps, Style, StyleKind,
    props::EmphasisMark,
    styles::{TablePart, TableStyleParts},
};

#[test]
fn drop_cap_constraints_and_invalid_paragraphs() {
    let id = "insert.dropCap";
    for content in ["", " leading text", "Title\r\rLast", "First\r space"] {
        let mut e = if content.is_empty() { s() } else { draft(content) };
        action(&mut e, "select.all");
        let before = e.doc.clone();
        assert!(e.run(id, &json!({"position":"margin"})).is_err());
        assert!(e.why_disabled(id).is_some());
        assert_eq!(e.doc, before);
    }
    let mut cell = s();
    run(&mut cell, "insert.table", json!({"cols":1,"rows":1}));
    run(&mut cell, "text.insert", json!({"text":"Title"}));
    assert!(cell.run(id, &json!({})).is_err());
    let mut e = draft("Opening");
    let selection = e.sel.clone();
    let cap = |editor: &Session| editor.doc.body[0].as_para().unwrap().props.clone();
    run(&mut e, id, json!({"position":"margin"}));
    assert_eq!(e.sel, selection);
    let initial = cap(&e);
    assert_eq!((initial.drop_cap, initial.drop_cap_margin), (Some(3), Some(true)));
    run(&mut e, id, json!({"position":"dropped","lines":6,"distance":8,"font":"Georgia"}));
    let given = cap(&e);
    assert_eq!((given.drop_cap, given.drop_cap_distance, given.drop_cap_font.as_deref()), (Some(6), Some(8.), Some("Georgia")));
    action(&mut e, "edit.undo");
    assert_eq!(cap(&e), initial);
    run(&mut e, id, json!({"lines":90,"distance":1e28,"font":" "}));
    assert_eq!(cap(&e).drop_cap, Some(10));
    assert_eq!(cap(&e).drop_cap_distance, Some(skaf_docs_model::resolve::MAX_DROP_CAP_DISTANCE));
    run(&mut e, id, json!({"position":"bad","distance":-5,"lines":-10}));
    assert_eq!(cap(&e).drop_cap, Some(1));
    assert!(cap(&e).drop_cap_distance.is_none());
    for cancel in [json!({"position":"none"}), json!({"lines":0})] {
        run(&mut e, id, json!({"font":"Georgia","distance":5,"lines":4}));
        run(&mut e, id, cancel);
        assert!(cap(&e).is_empty());
    }
    let mut mixed = draft("Top\r\rBottom");
    run(&mut mixed, id, json!({"position":"dropped"}));
    action(&mut mixed, "select.all");
    assert_eq!(mixed.why_disabled(id), None);
    assert!(mixed.run(id, &json!({"position":"margin"})).is_err());
    run(&mut mixed, id, json!({"position":"none"}));
    assert!(mixed.doc.body.iter().all(|b| b.as_para().unwrap().props.drop_cap.is_none()));
}

#[test]
fn preserving_options_operates_independently_per_paragraph() {
    let mut e = draft("North\rSouth\rWest");
    let id = "insert.dropCap";
    point(&mut e, 0, 0);
    run(&mut e, id, json!({"lines":6,"font":"Georgia","distance":9}));
    point(&mut e, 1, 0);
    run(&mut e, id, json!({"lines":2,"distance":5}));
    action(&mut e, "select.all");
    let previous = e.doc.clone();
    run(&mut e, id, json!({"position":"margin","keep":true}));
    for (block, (n, distance)) in e.doc.body.iter().zip([(6, Some(9.)), (2, Some(5.)), (3, None)]) {
        let props = &block.as_para().unwrap().props;
        assert_eq!((props.drop_cap, props.drop_cap_margin, props.drop_cap_distance), (Some(n), Some(true), distance));
    }
    action(&mut e, "edit.undo");
    assert_eq!(e.doc, previous);
    run(&mut e, id, json!({"position":"dropped","lines":4,"keep":true}));
    assert!(e.doc.body.iter().all(|b| b.as_para().unwrap().props.drop_cap == Some(4)));
    run(&mut e, id, json!({"keep":true,"font":" "}));
    assert!(e.doc.body[0].as_para().unwrap().props.drop_cap_font.is_none());
    run(&mut e, id, json!({"keep":"yes","position":"margin"}));
    assert!(e.doc.body.iter().all(|b| b.as_para().unwrap().props.drop_cap == Some(3)));
    run(&mut e, id, json!({"position":"none","keep":true}));
    assert!(e.doc.body.iter().all(|b| b.as_para().unwrap().props.drop_cap.is_none()));
}

#[test]
fn applying_style_sets_preserves_document_specific_definitions() {
    let mut e = s();
    let styles = Arc::make_mut(&mut e.doc.styles);
    let mut custom = styles.get("Normal").unwrap().clone();
    custom.builtin = true;
    custom.name = "Body Text".into();
    custom.id = "BodyText".into();
    custom.based_on = Some("Normal".into());
    custom.chr.size = Some(19.);
    let table = Style { kind: StyleKind::Table, name: "Grid Table 4".into(), id: "GridTable4".into(), builtin: true, ..Default::default() };
    styles.styles.extend([custom.clone(), table.clone()]);
    styles.latent_styles = Some("<w:latentStyles/>".into());
    styles.default_chr.lang = Some("de-DE".into());
    styles.default_chr.size = Some(11.);
    let complex = CharProps { cs: Some(true), ..Default::default() };
    for name in ["lines", "basic", "casual", "shaded", "minimalist", "centered", "title"] {
        run(&mut e, "design.styleSet", json!({"name":name}));
        let result = &e.doc.styles;
        assert_eq!(result.get(&custom.id), Some(&custom));
        assert_eq!(result.get(&table.id), Some(&table));
        assert_eq!(result.default_chr.lang.as_deref(), Some("de-DE"));
        assert_eq!(result.default_chr.size, Some(11.));
        assert_eq!(result.latent_styles.as_deref(), Some("<w:latentStyles/>"));
        assert_eq!(result.styles.iter().filter(|style| style.id == "Heading1").count(), 1);
        assert!(roundtrip(&e.doc).styles.get(&custom.id).is_some());
        match name {
            "basic" => assert!(result.resolve_char(Some("Heading1"), &complex).bold_cs),
            "casual" => assert!(result.resolve_char(Some("Heading2"), &complex).italic_cs),
            "title" => assert_eq!(result.get("Title").unwrap().chr.size, Some(36.)),
            _ => (),
        }
    }
}

#[test]
fn scaling_changes_style_sizes_and_limits_without_touching_text_runs() {
    let mut e = Session::new(crate::sample::sample_document());
    let id = "design.scaleFontSizes";
    let sizes = |e: &Session| {
        e.doc.styles.styles.iter().map(|style| e.doc.styles.resolve_char(Some(&style.id), &CharProps::default()).size).collect::<Vec<_>>()
    };
    let original = sizes(&e);
    let body = e.doc.body.clone();
    let default = e.doc.styles.resolve_char(None, &CharProps::default()).size;
    run(&mut e, id, json!({"delta":3}));
    assert_eq!(sizes(&e), original.iter().map(|v| v + 3.).collect::<Vec<_>>());
    assert_eq!(e.doc.styles.resolve_char(None, &CharProps::default()).size, default + 3.);
    assert_eq!(e.doc.body, body);
    action(&mut e, "edit.undo");
    assert_eq!(sizes(&e), original);
    let normal = |e: &Session| e.doc.styles.resolve_char(Some("Normal"), &CharProps::default()).size;
    let n = normal(&e);
    run(&mut e, id, json!({"percent":10}));
    assert_eq!(normal(&e), (n * 1.1 * 2.).round() / 2.);
    run(&mut e, id, json!({"delta":-500}));
    assert_eq!(normal(&e), 1.);
    for params in [
        json!({}),
        json!({"delta":1e10}),
        json!({"percent":-100}),
        json!({"percent":1e9}),
        json!({"delta":"large"}),
        json!({"percent":0}),
        json!({"delta":0}),
        json!({"percent":4,"delta":2}),
        json!({"delta":2,"percent":"x"}),
        json!({"delta":null,"percent":5}),
    ] {
        assert!(e.run(id, &params).is_err(), "{params}");
    }
}

#[test]
fn scaling_materializes_defaults_and_visits_style_regions_and_complex_script() {
    let mut e = s();
    let styles = Arc::make_mut(&mut e.doc.styles);
    styles.default_chr.size = None;
    styles.default_chr.size_cs = Some(9.);
    let mut conditional = TableStyleParts::default();
    conditional.header_chr.size = Some(15.);
    conditional.regions.entry(TablePart::Band2Horz).or_default().chr.size = Some(7.);
    styles.styles.push(Style { kind: StyleKind::Table, id: "Band".into(), name: "Band".into(), table: Some(conditional), ..Default::default() });
    let chr = CharProps { size: Some(17.), size_cs: Some(18.), ..Default::default() };
    styles.styles.push(Style { kind: StyleKind::Character, id: "Em".into(), name: "Em".into(), chr, ..Default::default() });
    run(&mut e, "design.scaleFontSizes", json!({"delta":2}));
    let st = &e.doc.styles;
    assert_eq!((st.default_chr.size, st.default_chr.size_cs), (Some(13.), Some(11.)));
    let resolved = st.resolve_char(None, &CharProps { style: Some("Em".into()), ..Default::default() });
    assert_eq!((resolved.size, resolved.size_cs), (19., 20.));
    let bands = st.get("Band").unwrap().table.as_ref().unwrap();
    assert_eq!(bands.header_chr.size, Some(17.));
    assert_eq!(bands.regions[&TablePart::Band2Horz].chr.size, Some(9.));
}

#[test]
fn emphasis_can_be_rendered_and_cleared() {
    use skaf_docs_layout::display::{Draw, page_display};
    let mut e = draft("文章強調");
    action(&mut e, "select.all");
    let id = "format.emphasisMark";
    run(&mut e, id, json!({"mark":"circle"}));
    assert_eq!(action(&mut e, "format.state")["emphasisMark"], "circle");
    let layout = e.layout();
    let marks = page_display(&e.doc, &layout.pages[0], &Default::default());
    let count = marks.iter().filter(|d| matches!(d, Draw::Shape { fill: None, kind: skaf_docs_model::para::ShapeKind::Ellipse, .. })).count();
    assert_eq!(count, 4);
    run(&mut e, id, json!({"mark":"none"}));
    assert_eq!(e.doc.body[0].as_para().unwrap().props_of_char(0).emphasis, Some(EmphasisMark::None));
    assert!(e.run(id, &json!({"mark":"invalid"})).is_err());
}
