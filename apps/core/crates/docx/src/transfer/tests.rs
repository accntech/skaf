use super::*;
use document_reader as codec;

#[test]
fn shared_records_survive_in_both_directions() {
    let mut input = codec::Document::new();
    let objects = vec![
        codec::InlineObject::Field { instr: "PAGE".into(), result: "∞".into(), form: "<w:FFData/>".into(), code: true, dirty: true, locked: true },
        codec::InlineObject::FieldEnd,
        codec::InlineObject::ControlEnd,
        codec::InlineObject::BookmarkStart { name: "a name".into() },
        codec::InlineObject::BookmarkEnd { name: "a name".into() },
        codec::InlineObject::CommentStart { id: 2 },
        codec::InlineObject::CommentEnd { id: 2 },
        codec::InlineObject::PermStart { id: 3, editor: "Name".into(), group: "everyone".into() },
        codec::InlineObject::PermEnd { id: 3 },
        codec::InlineObject::Opaque { format: "docx".into(), text: "Visible 🌱".into(), xml: "<tag val=\"a &amp; b\"/>\r\n".repeat(2048) },
    ];
    input.body = vec![codec::para_block(codec::Paragraph { objects, ..Default::default() })];
    input.parts.insert(12, codec::Part::for_kind(codec::PartKind::Endnote));
    input.core = codec::CoreProps {
        content_status: "draft".into(),
        language: "es-ES".into(),
        last_printed: "2026-12-28".into(),
        title: "Title".into(),
        subject: "Subject".into(),
        creator: "Creator".into(),
        keywords: "Keys".into(),
        description: "Description".into(),
        category: "Category".into(),
        last_modified_by: "Editor".into(),
        created: "Creation date".into(),
        modified: "Modification date".into(),
        revision: 5,
    };
    input.custom_props.push(codec::CustomProp {
        name: "Property".into(),
        kind: "raw".into(),
        value: "<raw val=\"&lt;\"/>".into(),
        link_target: Some("a name".into()),
        odf_user_field: true,
    });
    for kind in [codec::RevisionKind::Insert, codec::RevisionKind::Delete, codec::RevisionKind::Format] {
        let mut revision = codec::Revision::made_at(kind, "Reviewer", "local", "utc");
        revision.move_name = Some("Move".into());
        input.revisions.push(revision);
    }
    for reason in [
        codec::MissingPictureReason::MissingPart,
        codec::MissingPictureReason::ExternalTarget,
        codec::MissingPictureReason::LinkOnly,
        codec::MissingPictureReason::Undecodable,
        codec::MissingPictureReason::UnsupportedFormat,
    ] {
        input.missing_pictures.push(codec::MissingPicture::new("part.xml".into(), "story".into(), reason));
    }

    let original = input.body[0].as_para().unwrap();
    let editor = from_shared_model(input.clone()).unwrap();
    let imported = editor.body[0].as_para().unwrap();
    assert_eq!(imported.objects, original.objects);
    assert_eq!(editor.core, input.core);
    assert_eq!(editor.custom_props, input.custom_props);
    assert_eq!(editor.revisions, input.revisions);
    assert_eq!(editor.parts[&12].kind, input.parts[&12].kind);
    assert_eq!(editor.missing_pictures.list, input.missing_pictures.list);

    let result = to_shared_model(&editor).unwrap();
    assert_eq!(result.body[0].as_para().unwrap().objects, original.objects);
    assert_eq!(result.core, input.core);
    assert_eq!(result.custom_props, input.custom_props);
    assert_eq!(result.revisions, input.revisions);
    assert_eq!(result.parts[&12].kind, input.parts[&12].kind);
    assert_eq!(result.missing_pictures.list, input.missing_pictures.list);
}

#[test]
fn one_model_preserves_reader_and_editor_details_and_shares_drawings() {
    use document::{
        Comment, Source, TextBody, TextRelief,
        chart::{ChartSpec, ChartType},
        graphic::{Graphic, GraphicItem},
        para::ShapeKind,
        props::TextVert,
    };

    let mut chart = ChartSpec::sample(ChartType::Bar);
    chart.three_d = true;
    let graphic = Arc::new(Graphic {
        chart: Some(Arc::new(chart)),
        items: vec![GraphicItem::Shape {
            alpha: 0.45,
            rect: [0., 0., 40., 30.],
            kind: ShapeKind::Rectangle,
            fill: Some(document::Rgb(0, 100, 200)),
            stroke: None,
            stroke_width: 0.,
        }],
        ..Default::default()
    });
    let chart = InlineObject::Graphic { w: 40., h: 30., graphic: Arc::clone(&graphic), alt: "Revenue".into(), float: Default::default() };
    let form = InlineObject::FieldStart { instr: "FORMTEXT".into(), dirty: false, locked: false, form: "<w:ffData/>".into() };
    let group = InlineObject::Group {
        w: 40.,
        h: 30.,
        ch_w: 40.,
        ch_h: 30.,
        children: vec![
            GroupChild { x: 0., y: 0., obj: chart, link: Some("https://example.test/chart".into()) },
            GroupChild { x: 0., y: 0., obj: form, link: None },
        ],
        float: Default::default(),
        canvas: None,
    };
    let mut source: codec::Document = Document::new();
    source.body = vec![document::para_block(Paragraph { objects: vec![group], ..Default::default() })];
    source.comments.insert(1, Comment { extensions: Some("thread metadata".into()), ..Default::default() });
    source.sources.push(Source { translator: "Translator name".into(), ..Default::default() });
    source.parts.insert(
        1,
        document::Part::new(
            document::PartKind::TextBox,
            Vec::new(),
            TextBody {
                relief: Some(TextRelief { rotation: 0, extrusion: 12700, contour: 0, bevel: [0; 2], accent: 1, shade: 0 }),
                vert: TextVert::VertLeftToRight,
                ..Default::default()
            },
        ),
    );
    let model: Document = from_shared_model(source.clone()).unwrap();
    let output: codec::Document = to_shared_model(&model).unwrap();
    assert_eq!(output, source);
    assert!(Arc::ptr_eq(&output.body[0], &source.body[0]));
    assert_eq!(serde_json::from_slice::<Document>(&serde_json::to_vec(&output).unwrap()).unwrap(), output);
    let [InlineObject::Group { children, .. }] = output.body[0].as_para().unwrap().objects.as_slice() else { panic!("missing group") };
    let InlineObject::Graphic { graphic: saved, .. } = &children[0].obj else { panic!("missing chart") };
    assert!(Arc::ptr_eq(saved, &graphic));
}

#[test]
fn flattening_nested_drawing_members_preserves_links() {
    let member = GroupChild {
        x: 10.,
        y: 20.,
        obj: InlineObject::Image {
            w: 50.,
            h: 60.,
            media: "image.png".into(),
            ole: None,
            float: Default::default(),
            fx: document::picfx::PicFx::default().with_soft_edge_emu(12700),
            crop: [0.; 4],
            alt: String::new(),
        },
        link: None,
    };
    let group = |children| InlineObject::Group { w: 100., h: 100., ch_w: 50., ch_h: 50., children, float: Default::default(), canvas: None };
    let nested = GroupChild { x: 4., y: 8., obj: group(vec![member]), link: Some("https://example.test/image".into()) };
    let mut model = Document::new();
    model.body = vec![document::para_block(Paragraph { objects: vec![group(vec![nested])], ..Default::default() })];

    let imported = from_shared_model(model).unwrap();
    let paragraph = imported.body[0].as_para().unwrap();
    let [InlineObject::Group { children, .. }] = paragraph.objects.as_slice() else { panic!("missing group") };
    let [GroupChild { x, y, obj: InlineObject::Image { w, h, fx, .. }, link }] = children.as_slice() else { panic!("missing flattened image") };
    assert_eq!((*x, *y, *w, *h), (24., 48., 100., 120.));
    assert_eq!(link.as_deref(), Some("https://example.test/image"));
    assert_eq!(fx.soft_edge_emu, Some(12700));
}
