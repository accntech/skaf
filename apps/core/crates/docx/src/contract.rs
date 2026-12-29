use super::{DocxError, chart_xml, from_shared_model, to_shared_model};
use document as edit;
use document_reader as source;
use std::sync::Arc;

fn paragraph_document(objects: Vec<source::InlineObject>) -> source::Document {
    let mut doc = source::Document::new();
    doc.body = vec![source::para_block(source::Paragraph { objects, ..source::Paragraph::default() })];
    doc
}

fn plot(chart: source::chart::ChartSpec) -> source::InlineObject {
    let graphic = Arc::new(source::graphic::Graphic { chart: Some(Arc::new(chart)), ..Default::default() });
    source::InlineObject::Graphic { graphic, alt: String::new(), float: Default::default(), w: 100., h: 60. }
}

#[test]
fn shared_transfer_preserves_legacy_list_spacing_for_docx_export() {
    use edit::numbering::{AbstractNum, LegacyLevel, Level, Num};

    let mut document = edit::Document::from_text("Numbered paragraph");
    let metrics = LegacyLevel { active: true, space: Some(24), indent: Some(283) };
    let numbering = Arc::make_mut(&mut document.numbering);
    numbering.abstracts.push(AbstractNum { id: 2, levels: vec![Level { legacy: Some(metrics), ..Level::default() }], ..Default::default() });
    numbering.nums.push(Num { id: 3, abstract_id: 2, ..Default::default() });
    let shared = to_shared_model(&document).unwrap();
    let preserved = shared.numbering.level(3, 0).unwrap().legacy.unwrap();
    assert_eq!((preserved.active, preserved.space, preserved.indent), (true, Some(24), Some(283)));
    let restored = from_shared_model(shared).unwrap();
    assert_eq!(restored.numbering.level(3, 0).unwrap().legacy, Some(metrics));
    let saved = super::write(&restored).unwrap();
    let reopened = super::read(&saved).unwrap();
    assert_eq!(reopened.numbering.level(3, 0).unwrap().legacy, Some(metrics));
}

#[test]
fn importing_a_frame_preserves_its_geometry_and_shape_information() {
    let item = source::InlineObject::Shape {
        kind: source::para::ShapeKind::Frame,
        w: 40.,
        h: 30.,
        fill: None,
        stroke: None,
        stroke_width: 1.,
        story: None,
        freeform: None,
        float: Default::default(),
        effects: Default::default(),
        extra: source::connector::ShapeExtra { corner: Some(2604), ..Default::default() },
    };
    let doc = from_shared_model(paragraph_document(vec![item])).unwrap();
    let objects = &doc.body[0].as_para().unwrap().objects;
    let [edit::InlineObject::Shape { kind, w, h, stroke_width, extra, .. }] = objects.as_slice() else {
        panic!("expected exactly one frame");
    };
    assert_eq!((*kind, *w, *h, *stroke_width, extra.corner), (edit::para::ShapeKind::Frame, 40., 30., 1., Some(2604)));
}

#[test]
fn formatted_data_series_axes_and_plot_types_survive_both_transfers() {
    use source::chart::{ChartSpec, ChartType};
    let mut line = ChartSpec::sample(ChartType::Line);
    let first = &mut line.series[0];
    first.fill = Some(source::Rgb(18, 52, 86));
    first.line_w = Some(2.5);
    let second = &mut line.series[1];
    second.smooth = true;
    second.markers = Some(true);
    let third = &mut line.series[2];
    third.labels = Some(true);
    third.fmt = Some("0.0".into());
    line.val_axis.title = Some("Sales".into());
    line.val_axis.min = Some(0.);
    line.cat_axis.gridlines = true;

    let scatter = ChartSpec::sample(ChartType::Scatter);
    let mut connected = scatter.clone();
    connected.series[0].no_line = false;
    let want = [line, scatter, ChartSpec::sample(ChartType::Pie), connected];
    let original = paragraph_document(want.iter().cloned().map(plot).collect());
    let local = from_shared_model(original).unwrap();
    let paragraph = local.body[0].as_para().unwrap();
    assert_eq!(paragraph.objects.len(), want.len());
    assert!(paragraph.objects.iter().all(|item| matches!(item, edit::InlineObject::Graphic { graphic, .. } if graphic.chart.is_some())));

    let saved = to_shared_model(&local).unwrap();
    let received: Vec<&ChartSpec> = saved.body[0]
        .as_para()
        .unwrap()
        .objects
        .iter()
        .filter_map(|item| match item {
            source::InlineObject::Graphic { graphic, .. } => graphic.chart.as_deref(),
            _ => None,
        })
        .collect();
    assert_eq!(received, want.iter().collect::<Vec<_>>());
}

#[test]
fn scatter_output_contains_all_markers_and_point_values() {
    let local = edit::chart::ChartSpec::sample(edit::chart::ChartType::Scatter);
    assert!(!local.series.is_empty());
    assert!(local.series.iter().all(|series| series.no_line));
    let tree = xml_tree::Options::local().strict().parse(&chart_xml(&local)).unwrap();
    let scatter = tree.descendants().find(|e| e.name == "scatterChart").unwrap();
    assert_eq!(scatter.children("ser").count(), local.series.len());
    for (series, expected) in scatter.children("ser").zip(&local.series) {
        assert!(series.child("marker").is_some());
        assert!(series.child("xVal").is_some());
        let values = series.child("yVal").unwrap();
        let mut found = vec![None; expected.values.len()];
        for point in values.descendants().filter(|el| el.name == "pt") {
            let index = point.attr("idx").unwrap().parse::<usize>().unwrap();
            found[index] = Some(point.child_text("v").unwrap().parse().unwrap());
        }
        assert_eq!(found, expected.values);
    }
    for choice in edit::chart::ChartType::ALL {
        let preview = edit::chart::ChartSpec::sample(choice);
        let doc = from_shared_model(paragraph_document(vec![plot(preview.clone())])).unwrap();
        let exported = to_shared_model(&doc).unwrap();
        let [source::InlineObject::Graphic { graphic, .. }] = exported.body[0].as_para().unwrap().objects.as_slice() else {
            panic!("expected chart");
        };
        assert_eq!(graphic.chart.as_deref(), Some(&preview), "{choice:?}");
    }
}

fn group(children: impl IntoIterator<Item = source::para::GroupChild>) -> source::InlineObject {
    source::InlineObject::Group {
        children: children.into_iter().collect(),
        w: 32.,
        h: 24.,
        ch_w: 64.,
        ch_h: 48.,
        canvas: None,
        float: Default::default(),
    }
}

fn member(obj: source::InlineObject, x: f32, y: f32) -> source::para::GroupChild {
    source::para::GroupChild { obj, x, y, link: None }
}

#[test]
fn nested_body_and_part_stories_share_the_same_media_buffer_through_both_transfers() {
    let long = "x".repeat(64 * 1024);
    let page = source::InlineObject::Field { instr: "PAGE".into(), result: "7".into(), locked: true, dirty: false, code: false, form: String::new() };
    let mut p = source::Paragraph::with_text(&long, source::CharProps::default());
    p.objects.push(group([member(page, 4., 6.)]));
    let mut doc = source::Document::new();
    let cell = source::Cell::with_text("nested cell");
    let row = source::Row { cells: vec![cell], ..source::Row::default() };
    let table = source::Table { rows: vec![row], ..source::Table::default() };
    doc.body = vec![source::para_block(p), Arc::new(source::Block::Grid(table))];
    doc.parts.insert(
        12,
        source::Part::new(
            source::PartKind::TextBox,
            vec![source::para_block(source::Paragraph::with_text("part story", Default::default()))],
            Default::default(),
        ),
    );
    let bytes = Arc::new(vec![0x5a; 64 * 1024]);
    doc.media.insert("image1.png".into(), Arc::clone(&bytes));
    doc.settings.compat_mode = Some(11);

    let edit = from_shared_model(doc).unwrap();
    assert_eq!(edit.body.len(), 2);
    assert_eq!(edit.body[0].as_para().unwrap().text, long);
    assert!(Arc::ptr_eq(edit.media.get("image1.png").unwrap(), &bytes));
    let saved = to_shared_model(&edit).unwrap();
    assert_eq!(saved.body.len(), 2);
    assert_eq!(saved.body[0].as_para().unwrap().text, long);
    assert!(Arc::ptr_eq(saved.media.get("image1.png").unwrap(), &bytes));
    assert_eq!(saved.settings.compat_mode, Some(11));
    assert_eq!(saved.parts[&12].blocks[0].as_para().unwrap().text, "part story");
    let source::Block::Grid(table) = saved.body[1].as_ref() else { panic!("missing body table") };
    assert_eq!(table.rows[0].cells[0].blocks[0].as_para().unwrap().text, "nested cell");
}

#[test]
fn importing_the_same_chart_twice_preserves_graphic_identity() {
    let chart = plot(source::chart::ChartSpec::sample(source::chart::ChartType::Line));
    let mut input = paragraph_document(vec![chart.clone()]);
    input.body.push(source::para_block(source::Paragraph { objects: vec![chart], ..Default::default() }));
    let local = from_shared_model(input).unwrap();
    let received: Vec<_> = local
        .body
        .iter()
        .map(|block| {
            let [edit::InlineObject::Graphic { graphic, .. }] = block.as_para().unwrap().objects.as_slice() else {
                panic!("expected one drawing per paragraph");
            };
            graphic
        })
        .collect();
    assert!(Arc::ptr_eq(received[0], received[1]));
    assert_eq!(Arc::strong_count(received[0]), 2);
}

#[test]
fn a_uniquely_owned_paragraph_transfers_both_buffers_without_disturbing_a_shared_paragraph() {
    let single = source::Paragraph::with_text(&"a".repeat(128 * 1024), source::CharProps::default());
    let expected_text = single.text.as_ptr();
    let expected_runs = single.runs.as_ptr();
    assert!(!single.runs.is_empty());
    let shared = source::para_block(source::Paragraph::with_text("unchanged", source::CharProps::default()));
    let mut input = source::Document::new();
    input.body = vec![source::para_block(single), Arc::clone(&shared)];
    let received = from_shared_model(input).unwrap();
    let owned = received.body[0].as_para().unwrap();
    assert_eq!((owned.text.as_ptr(), owned.runs.as_ptr()), (expected_text, expected_runs));
    for text in [shared.as_para().unwrap().text.as_str(), received.body[1].as_para().unwrap().text.as_str()] {
        assert_eq!(text, "unchanged");
    }
}

#[test]
fn graphic_limits_are_checked_before_flattening_hostile_group_shapes() {
    let chart = plot(source::chart::ChartSpec::sample(source::chart::ChartType::Pie));
    let wide = group((0..=edit::para::MAX_GROUP_CHILDREN).map(|_| member(chart.clone(), 0., 0.)));
    let deep = (0..35).fold(chart, |child, _| group([member(child, 0., 0.)]));
    for invalid in [wide, deep] {
        assert!(matches!(from_shared_model(paragraph_document(vec![invalid])), Err(DocxError::Limit(_))));
    }
}

#[test]
fn a_shared_hyperlink_tooltip_keeps_its_arc_in_both_directions() {
    let tooltip: Arc<str> = Arc::from("Details about the link destination");
    let props = source::CharProps { link: Some("https://example.test/guide".into()), link_tooltip: Some(Arc::clone(&tooltip)), ..Default::default() };
    let mut doc = source::Document::new();
    doc.body = ["First", "Second"].map(|label| source::para_block(source::Paragraph::with_text(label, props.clone()))).to_vec();
    let local = from_shared_model(doc).unwrap();
    let saved = to_shared_model(&local).unwrap();
    let incoming = local.body.iter().map(|block| &block.as_para().unwrap().runs[0].props);
    let outgoing = saved.body.iter().map(|block| &block.as_para().unwrap().runs[0].props);
    for received in incoming.chain(outgoing) {
        assert_eq!(received.link.as_deref(), props.link.as_deref());
        assert!(Arc::ptr_eq(received.link_tooltip.as_ref().unwrap(), &tooltip));
    }
}

#[test]
fn explicit_kashida_none_cancels_an_inherited_style_without_erasing_the_style_itself() {
    use edit::props::Kashida;
    let mut doc = source::Document::from_text("Inherited\nOverride");
    let mut style = source::Style { id: "Kashida".into(), kind: source::StyleKind::Paragraph, ..Default::default() };
    style.para.kashida = Some(Kashida::Long);
    Arc::make_mut(&mut doc.styles).styles.push(style);
    for (index, setting) in [None, Some(Kashida::None)].into_iter().enumerate() {
        let p = doc.para_mut(source::StoryRef::Body, &source::Path::top(index)).unwrap();
        p.props.style = Some("Kashida".into());
        p.props.kashida = setting;
    }
    let local = from_shared_model(doc).unwrap();
    let ordinary = local.body[0].as_para().unwrap();
    let cancelled = local.body[1].as_para().unwrap();
    assert_eq!(local.styles.resolve_para(&ordinary.props).kashida, Kashida::Long);
    assert_eq!(local.styles.resolve_para(&cancelled.props).kashida, Kashida::None);
    let saved = to_shared_model(&local).unwrap();
    assert_eq!(saved.styles.get("Kashida").unwrap().para.kashida, Some(Kashida::Long));
    assert_eq!(saved.body[0].as_para().unwrap().props.kashida, None);
    assert_eq!(saved.body[1].as_para().unwrap().props.kashida, Some(Kashida::None));
}

#[test]
fn sparse_numbering_levels_keep_their_indices_through_import_and_export() {
    let mut doc = source::Document::from_text("Numbered");
    let numbering = Arc::make_mut(&mut doc.numbering);
    numbering.add_list(source::ListKind::Numbered);
    let mask = [true, false, false, true, false, false, false, false, true];
    let abstract_num = numbering.abstracts.last_mut().unwrap();
    abstract_num.explicit_levels = Some(mask);
    let id = abstract_num.id;

    let local = from_shared_model(doc).unwrap();
    let saved = to_shared_model(&local).unwrap();
    let local_def = local.numbering.abstracts.iter().find(|definition| definition.id == id).unwrap();
    let saved_def = saved.numbering.abstracts.iter().find(|definition| definition.id == id).unwrap();
    assert_eq!(local_def.explicit_levels, Some(mask));
    assert_eq!(saved_def.explicit_levels, Some(mask));
    assert_eq!(saved_def.levels, local_def.levels);
}

#[test]
fn invalid_measurements_do_not_reach_the_editor() {
    let style = source::CharProps { size: Some(f32::INFINITY), spacing: Some(1.), ..Default::default() };
    let mut paragraph = source::Paragraph::with_text("sample", style);
    paragraph.mark.scale = Some(f32::NAN);
    paragraph.props.indent_first = Some(f32::NEG_INFINITY);
    paragraph.props.line_spacing = Some(source::props::LineSpacing::fixed(f32::NAN));
    let mut input = source::Document::new();
    input.body = vec![source::para_block(paragraph)];
    let document = from_shared_model(input).unwrap();
    let output = document.body[0].as_para().unwrap();
    assert_eq!(output.runs[0].props.size, None);
    assert_eq!(output.runs[0].props.spacing, Some(1.));
    assert_eq!(output.mark.scale, None);
    assert_eq!(output.props.indent_first, None);
    assert_eq!(output.props.line_spacing, Some(edit::props::LineSpacing::fixed(0.)));
}
