use super::*;
use serde_json::Value;
use skaf_docs_model::chart::{ChartAxis, ChartSpec, ChartType, LegendPos, value_axis};
use skaf_docs_model::graphic::{Embedded, Graphic, GraphicKind};
use skaf_docs_model::para::OBJ;
use skaf_docs_model::{Document, InlineObject, Path, Rgb};

fn graphic(alt: &str, spec: Graphic) -> InlineObject {
    InlineObject::Graphic { w: 202., h: 102., alt: alt.to_owned(), float: Default::default(), graphic: Arc::new(spec) }
}
fn find(doc: &Document) -> Option<ChartSpec> {
    doc.para_at(&Pos::body(0, 0))?.objects.iter().find_map(|item| match item {
        InlineObject::Graphic { graphic, .. } => graphic.chart.as_deref().cloned(),
        _ => None,
    })
}
fn chart(edit: &Session) -> ChartSpec {
    find(&edit.doc).unwrap()
}
fn adjust(edit: &mut Session, mut f: impl FnMut(&mut ChartSpec)) {
    let element = edit.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().objects.first_mut().unwrap();
    let InlineObject::Graphic { graphic, .. } = element else {
        panic!("Expected chart");
    };
    let spec = Arc::make_mut(graphic).chart.as_mut().unwrap();
    f(Arc::make_mut(spec));
}
fn kind(edit: &mut Session, name: &str) {
    run(edit, "chart.type", json!({"type":name}));
}
fn insert(edit: &mut Session, kind: &str) -> Value {
    run(edit, "insert.chart", json!({"type":kind}))
}
fn editable_docx(doc: &Document) -> Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(doc).unwrap()).unwrap()
}
fn selected_graphic(edit: &mut Session, offset: usize) {
    select(edit, (0, offset), (0, offset + OBJ.len_utf8()));
}

#[test]
fn graphics_without_editable_chart_data_support_selection_and_deletion() {
    let mut edit = Session::new(Document::from_text("Values "));
    let offset = "Values ".len();
    edit.doc.insert_object(&Pos::body(0, offset), graphic("", Graphic::default()), &Default::default()).unwrap();
    selected_graphic(&mut edit, offset);
    assert!(crate::cmd::objects::object_selection(&edit).is_some());
    for (cmd, args) in [
        ("arrange.bounds", json!({"width":60})),
        ("picture.size", json!({"width":60})),
        ("arrange.wrap", json!({"wrap":"square"})),
        ("arrange.wrapText", json!({"side":"left"})),
        ("arrange.position", json!({"preset":"topLeft"})),
        ("arrange.align", json!({"value":"left"})),
        ("arrange.bringForward", json!({})),
        ("chart.type", json!({"type":"pie"})),
    ] {
        assert!(edit.run(cmd, &args).is_err(), "{cmd}");
    }
    run(&mut edit, "text.delete", json!({}));
    assert!(edit.doc.para_at(&Pos::body(0, 0)).unwrap().objects.is_empty());
}

#[test]
fn inserting_a_chart_saves_editable_data_and_can_load_examples_or_open_the_picker() {
    let mut edit = s();
    let response = run(
        &mut edit,
        "insert.chart",
        json!({"type":"line","title":"Storage","legend":"right",
            "data":{"categories":["April","May","June"],"series":[{"name":"Free","values":[9.5,null,31]},{"name":"Used","values":[11,23,28]}]}
        }),
    );
    assert_eq!(response["chart"]["type"], "line");
    let original = chart(&edit);
    assert_eq!(original.series[0].values, [Some(9.5), None, Some(31.)]);
    assert!(crate::cmd::chart::selected_chart(&edit).is_some());
    let bytes = skaf_docs_docx::write(&edit.doc).unwrap();
    let mut zip = skaf_docs_archive::Archive::open(&bytes, skaf_docs_archive::Limits::new(512, 8 << 20)).unwrap();
    assert!(zip.read("word/charts/chart1.xml", 1 << 20).unwrap().is_some());
    assert_eq!(find(&skaf_docs_docx::read(&bytes).unwrap()), Some(original));

    let mut edit = s();
    run(&mut edit, "insert.chart", json!({}));
    assert!(edit.ui_requests.iter().any(|r| r["open"] == "insertChart"));
    assert!(find(&edit.doc).is_none());
    insert(&mut edit, "pie");
    let example = chart(&edit);
    assert_eq!(example.kind, ChartType::Pie);
    assert!(!example.series.is_empty());
}

#[test]
fn editable_chart_and_regular_picture_keep_their_appearance_and_order_in_rich_text_exports() {
    let mut edit = s();
    run(
        &mut edit,
        "insert.chart",
        json!({"type":"column","title":"Shipments","width":213,"height":141,"legend":"none",
            "data":{"categories":["Q1","Q2","Q3"],"series":[{"name":"Parts","values":[3,8,5]}]}
        }),
    );
    let mut source = Document::from_text("Context\n\nConclusion\nPicture control");
    let mut drawing = edit.doc.para_at(&Pos::body(0, 0)).unwrap().objects[0].clone();
    let InlineObject::Graphic { alt, .. } = &mut drawing else {
        panic!("Expected a chart");
    };
    *alt = "Shipment chart".into();
    source.insert_object(&Pos::body(1, 0), drawing, &Default::default()).unwrap();
    let png = tiny_png();
    let media = source.add_media(png.clone(), "png");
    let control = InlineObject::Image {
        media,
        w: 51.,
        h: 30.,
        alt: "Control image".into(),
        float: Default::default(),
        crop: [0.; 4],
        fx: Default::default(),
        ole: None,
    };
    source.insert_object(&Pos::body(3, "Picture control".len()), control, &Default::default()).unwrap();
    let opened = crate::io::open_bytes("source.docx", &skaf_docs_docx::write(&source).unwrap()).unwrap();
    for suffix in ["html", "xhtml", "rtf"] {
        let name = format!("export.{suffix}");
        let copy = crate::io::save_bytes(&name, &opened).unwrap();
        if suffix != "rtf" {
            assert!(String::from_utf8_lossy(&copy).contains(r#"alt="Shipment chart""#));
        }
        let decoded = crate::io::open_bytes(&name, &copy).unwrap();
        let rows: Vec<_> = decoded.body.iter().filter_map(|b| b.as_para()).collect();
        let row = |text: &str| rows.iter().position(|p| p.plain_text() == text).unwrap();
        let items: Vec<_> = rows
            .iter()
            .enumerate()
            .flat_map(|(i, p)| {
                p.objects.iter().filter_map(move |o| match o {
                    InlineObject::Image { media, w, h, .. } => Some((i, media, *w, *h)),
                    _ => None,
                })
            })
            .collect();
        let [(chart_i, chart_data, w, h), (image_i, image_data, iw, ih)] = items.as_slice() else {
            panic!("{suffix}: {items:?}");
        };
        assert!(row("Context") < *chart_i && *chart_i < row("Conclusion") && row("Conclusion") < *image_i);
        assert_eq!((*w, *h, *iw, *ih), (213., 141., 51., 30.));
        let pixels = |data: &[u8]| image::load_from_memory(data).unwrap().to_rgba8();
        assert!(pixels(&decoded.media[*chart_data]).pixels().any(|p| p[3] > 0 && p[0].abs_diff(p[2]) > 25));
        assert_eq!(pixels(&decoded.media[*image_data]), pixels(&png));
    }
    let file = crate::io::save_bytes("resaved.docx", &opened).unwrap();
    let saved = skaf_docs_docx::read(&file).unwrap();
    assert!(matches!(&saved.body[1].as_para().unwrap().objects[0],InlineObject::Graphic{graphic,..} if graphic.chart.is_some()));
}

#[test]
fn chart_redraw_retains_the_original_embedded_payload() {
    let initial = Arc::new(Embedded::new(format!("{} mime=\"example\" ole=\"false\"/>", Embedded::ODF_OBJECT), vec![]));
    let mut item = graphic(
        "",
        Graphic {
            kind: GraphicKind::Chart,
            chart: Some(Arc::new(ChartSpec::sample(ChartType::Column))),
            source: Some(initial.clone()),
            ..Default::default()
        },
    );
    crate::cmd::chart::redraw(&mut item, &[]);
    let InlineObject::Graphic { graphic, .. } = item else {
        panic!("Expected a chart");
    };
    assert!(!graphic.items.is_empty());
    assert_eq!(graphic.source.as_deref(), Some(initial.as_ref()));
}

#[test]
fn editable_chart_operations_have_separate_undo_steps_and_redraw_after_resize() {
    let mut edit = s();
    insert(&mut edit, "column");
    let mut states = vec![chart(&edit)];
    for (cmd, args) in [
        ("chart.editData", json!({"data":{"categories":["A","B"],"series":[{"name":"Actual","values":[3,9]}]}})),
        ("chart.type", json!({"type":"barStacked"})),
        ("chart.title", json!({"text":"Performance"})),
        ("chart.legend", json!({"pos":"none"})),
        ("chart.dataLabels", json!({"on":true})),
    ] {
        run(&mut edit, cmd, args);
        states.push(chart(&edit));
    }
    let series = &states[5];
    assert_eq!((series.kind, series.title.as_deref(), series.legend, series.data_labels), (ChartType::BarStacked, Some("Performance"), None, true));
    assert_eq!((series.categories.len(), series.series.len()), (2, 1));
    assert_eq!(states[3].legend, Some(LegendPos::Bottom));
    assert!(states[2].title.is_none());
    assert_eq!((states[1].kind, states[1].series.len()), (ChartType::Column, 1));
    for spec in states[..5].iter().rev() {
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(&chart(&edit), spec);
    }
    run(&mut edit, "edit.redo", json!({}));
    run(&mut edit, "picture.size", json!({"width":310,"height":155,"lockAspect":false}));
    let InlineObject::Graphic { w, graphic, .. } = &edit.doc.para_at(&Pos::body(0, 0)).unwrap().objects[0] else {
        panic!("Expected editable graphic");
    };
    assert_eq!((*w, graphic.w, graphic.h), (310., 310., 155.));
}

#[test]
fn scatter_series_transitions_preserve_explicit_visual_attributes_and_defaults() {
    let mut edit = s();
    run(&mut edit, "insert.chart", json!({"type":"scatter","data":{"categories":[1,2],"series":[{"name":"X","values":[2,3]}]}}));
    let no_lines = |edit: &Session| chart(edit).series.iter().map(|x| x.no_line).collect::<Vec<_>>();
    assert_eq!(no_lines(&edit), [true]);
    for (kind_name, expected) in [("line", false), ("scatter", true)] {
        kind(&mut edit, kind_name);
        assert_eq!(no_lines(&edit), [expected]);
    }
    let color = Rgb(25, 47, 69);
    adjust(&mut edit, |chart| chart.series[0].fill = Some(color));
    run(&mut edit, "chart.editData", json!({"data":{"series":[{"name":"Measured","values":[3,6]},{"name":"Predicted","values":[4,7]}]}}));
    let updated = chart(&edit);
    assert_eq!((updated.series[0].name.as_str(), updated.series[1].name.as_str()), ("Measured", "Predicted"));
    assert_eq!(updated.series[0].fill, Some(color));
    assert_eq!(no_lines(&edit), [true, true]);
    adjust(&mut edit, |chart| chart.series[0].markers = Some(false));
    kind(&mut edit, "line");
    kind(&mut edit, "scatter");
    assert_eq!(chart(&edit).series[0].markers, None);
    adjust(&mut edit, |chart| chart.series[1].labels = Some(true));
    run(&mut edit, "chart.dataLabels", json!({"on":false}));
    let chart = chart(&edit);
    assert!(!chart.data_labels && chart.series.iter().all(|series| series.labels.is_none()));
}

#[test]
fn axis_transitions_restore_particular_axis_settings_after_round_chart_modes() {
    let mut edit = s();
    insert(&mut edit, "pie");
    assert_eq!(chart(&edit).val_axis, ChartAxis::default());
    for (name, axis) in [("column", value_axis()), ("doughnut", ChartAxis::default())] {
        kind(&mut edit, name);
        assert_eq!(chart(&edit).val_axis, axis);
    }
    let mut edit = s();
    insert(&mut edit, "column");
    adjust(&mut edit, |chart| chart.val_axis.max = Some(55.));
    kind(&mut edit, "pie");
    kind(&mut edit, "bar");
    assert_eq!(chart(&edit).val_axis, ChartAxis { max: Some(55.), ..value_axis() });
}

#[test]
fn chart_data_limits_cap_text_points_and_total_cell_count() {
    use skaf_docs_model::chart::{MAX_CELLS, MAX_POINTS, MAX_SERIES, MAX_TEXT};
    let mut edit = s();
    let points: Vec<_> = (0..5200).map(|i| if i % 2 == 0 { json!("NaN") } else { json!(9e306) }).collect();
    let rows: Vec<_> = (0..320).map(|i| json!({"name":"r".repeat(11000),"values":points,"x":i})).collect();
    let categories: Vec<_> = (0..6200).collect();
    run(
        &mut edit,
        "insert.chart",
        json!({"type":"scatter","width":2e30,"title":"\0".repeat(10001),
        "data":{"categories":categories,"series":rows}}),
    );
    let result = chart(&edit);
    let columns = result.points();
    assert!(result.series.len() <= MAX_SERIES && columns <= MAX_POINTS && result.series.len() * columns <= MAX_CELLS);
    assert!(result.series.iter().all(|x| x.name.chars().count() <= MAX_TEXT && x.values.len() == columns));
    assert!(result.series[0].values.iter().all(|v| v.is_none_or(f64::is_finite)));
    let _ = edit.layout();
    assert_eq!(find(&editable_docx(&edit.doc)), Some(result));
    for invalid in [json!({"type":"radar"}), json!({"data":{"series":6}}), json!({"data":{"series":[]}})] {
        assert!(edit.run("insert.chart", &invalid).is_err());
    }
}

#[test]
fn accessibility_findings_refresh_after_fixes_new_documents_and_chart_imports() {
    let mut edit = Session::new(Document::from_text("Illustrations"));
    let add_shape = |edit: &mut Session| run(edit, "insert.shape", json!({"kind":"ellipse"}));
    let alt = |edit: &mut Session| edit.accessibility_findings().iter().find(|issue| issue["rule"] == "altText").cloned();
    add_shape(&mut edit);
    assert!(alt(&mut edit).is_some());
    let finding = alt(&mut edit).unwrap();
    let (doc, rev) = (edit.document_id(), edit.rev());
    run(&mut edit, "select.range", finding["select"].clone());
    run(&mut edit, finding["action"]["command"].as_str().unwrap(), finding["action"]["params"].clone());
    assert_eq!(edit.document_id(), doc);
    assert_ne!(edit.rev(), rev);
    assert!(alt(&mut edit).is_none());
    add_shape(&mut edit);
    assert!(alt(&mut edit).is_some());
    run(&mut edit, "file.new", json!({}));
    assert_ne!(edit.document_id(), doc);
    let expected = crate::cmd::accessibility::check(&edit.doc);
    assert_eq!(edit.accessibility_findings(), expected.as_slice());
    assert!(alt(&mut edit).is_none());
    edit.doc.insert_object(&Pos::body(0, 0), graphic("  ", Graphic::default()), &Default::default()).unwrap();
    let status = run(&mut edit, "file.accessibility", json!({}));
    assert!(status["issues"].as_array().unwrap().iter().any(|entry| entry["issue"] == "Add alternative text to explain this graphic."));
}
