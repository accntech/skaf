//! Editable drawing payloads read from model records and synthetic OOXML packages.
use document::{
    Document, InlineObject, Paragraph, PartKind, Rgb, TextBody,
    fill::Fill,
    para::{Anchor, CanvasStyle, Float, GroupChild, ShapeKind, Wrap},
    para_block,
};
use opc::{PackageOut, RelsOut};

const MAIN: &str = "word/document.xml";
const IMG: &str = "word/media/tile.png";
const DML: &str = "http://schemas.openxmlformats.org/drawingml/2006/";
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const SHAPE: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const OUTER: (f32, f32) = (144., 66.);
const INNER: (f32, f32) = (21., 12.);
const POSITION: (f32, f32) = (36., 54.);
const BORDER: Rgb = Rgb(0x34, 0x36, 0x7B);
const PAPER: Rgb = Rgb(0xFC, 0xE7, 0xAC);

fn pixels() -> Vec<u8> {
    let tile = image::RgbImage::from_fn(7, 4, |x, y| image::Rgb([23 * x as u8, 31 * y as u8, 151]));
    units::picture::encode_format(&image::DynamicImage::ImageRgb8(tile), image::ImageFormat::Png).unwrap()
}

fn plane(media: String) -> InlineObject {
    InlineObject::Image {
        media,
        w: INNER.0,
        h: INNER.1,
        alt: "Grid swatch".into(),
        float: Float::default(),
        crop: [0.; 4],
        fx: Default::default(),
        ole: None,
    }
}

fn one(document: &Document) -> &InlineObject {
    let [object] = document.body[0].as_para().unwrap().objects.as_slice() else { panic!("expected one drawing") };
    object
}

fn add(document: &mut Document, object: InlineObject) {
    let mut p = Paragraph::new();
    p.push_object(object, &Default::default());
    document.body = vec![para_block(p)];
}

fn cycle(document: &Document) -> Document {
    let saved = docx::write(document).expect("save drawings");
    docx::read(&saved).expect("read saved drawings")
}

#[test]
fn a_picture_soft_edge_survives_docx_roundtrip() {
    let mut document = Document::new();
    let key = document.add_media(pixels(), "png");
    let mut image = plane(key);
    let InlineObject::Image { fx, .. } = &mut image else { panic!("expected picture") };
    *fx = fx.with_soft_edge_emu(25400);
    add(&mut document, image);

    let reopened = cycle(&document);
    let InlineObject::Image { fx, .. } = one(&reopened) else { panic!("expected picture") };
    assert_eq!(fx.soft_edge_emu, Some(25400));
}

#[test]
fn compound_line_round_trips_as_an_editable_drawing() {
    use document::connector::{LineCompound, ShapeExtra};

    for compound in [LineCompound::Double, LineCompound::ThickThin, LineCompound::ThinThick, LineCompound::Triple] {
        let mut doc = Document::new();
        add(
            &mut doc,
            InlineObject::Shape {
                kind: ShapeKind::Line,
                w: 40.,
                h: 8.,
                float: Default::default(),
                fill: None,
                stroke: Some(BORDER),
                stroke_width: 5.,
                story: None,
                freeform: None,
                effects: Default::default(),
                extra: ShapeExtra { compound, ..Default::default() },
            },
        );
        let reopened = cycle(&doc);
        assert!(matches!(one(&reopened), InlineObject::Shape { kind: ShapeKind::Line, extra, .. } if extra.compound == compound));
    }
}

#[test]
fn custom_drawing_preserves_cubic_controls_and_subpaths() {
    use document::{freeform::Freeform, graphic::PathSeg};
    use std::sync::Arc;

    let mut doc = Document::new();
    let segments = [
        PathSeg::Move(0., 0.),
        PathSeg::Cubic(0., 30., 40., 30., 40., 0.),
        PathSeg::Close,
        PathSeg::Move(10., 10.),
        PathSeg::Line(30., 10.),
        PathSeg::Line(20., 20.),
        PathSeg::Close,
    ];
    let exact = Freeform::curve(40., 30., segments.to_vec()).unwrap();
    add(
        &mut doc,
        InlineObject::Shape {
            kind: ShapeKind::Freeform,
            w: 40.,
            h: 30.,
            float: Default::default(),
            fill: Some(Fill::solid(PAPER)),
            stroke: None,
            stroke_width: 1.,
            story: None,
            freeform: Some(Arc::new(exact)),
            effects: Default::default(),
            extra: Default::default(),
        },
    );
    let copy = cycle(&doc);
    let InlineObject::Shape { kind: ShapeKind::Freeform, freeform: Some(form), .. } = one(&copy) else { panic!("editable curve expected") };
    assert_eq!(form.curves.as_deref().unwrap().as_slice(), segments);
}

#[test]
fn word_header_connector_round_trips_as_an_editable_line() {
    use super::Package;
    use document::connector::LineCompound;

    let mut package = Package::new(r#"<w:p/><w:sectPr><w:headerReference w:type="default" r:id="header"/></w:sectPr>"#);
    package.relations(super::LINKS, &[("header", "header", "header1.xml")]);
    package.put(
        "word/header1.xml",
        format!(
            r#"<w:hdr xmlns:w="{WORD}" xmlns:a="{DML}main" xmlns:wp="{DML}wordprocessingDrawing"
                      xmlns:wps="{SHAPE}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
                      xmlns:v="urn:schemas-microsoft-com:vml">
                <w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>
                    <wp:anchor distT="4294967295" distB="4294967295" distL="114300">
                        <wp:extent cx="508000" cy="0"/><wp:wrapNone/><wp:docPr id="1" name="Header line"/>
                        <a:graphic><a:graphicData uri="{SHAPE}"><wps:wsp>
                            <wps:cNvCnPr><a:cxnSpLocks/></wps:cNvCnPr>
                            <wps:spPr><a:prstGeom prst="line"><a:avLst/></a:prstGeom><a:noFill/>
                                <a:ln w="38100" cap="flat" cmpd="dbl" algn="ctr">
                                    <a:solidFill><a:sysClr val="windowText" lastClr="804040">
                                        <a:satMod val="105000"/>
                                    </a:sysClr></a:solidFill>
                                </a:ln>
                            </wps:spPr>
                            <wps:bodyPr/>
                        </wps:wsp></a:graphicData></a:graphic>
                    </wp:anchor>
                </w:drawing></mc:Choice><mc:Fallback><w:pict><v:line/></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>
            </w:hdr>"#,
        ),
    );

    let opened = package.open();
    for document in [&opened, &cycle(&opened)] {
        let header = document.parts.values().find(|part| part.kind == PartKind::Header).unwrap();
        let [InlineObject::Shape { kind, w, h, stroke, stroke_width, float, extra, .. }] = header.blocks[0].as_para().unwrap().objects.as_slice()
        else {
            panic!("expected an editable header line");
        };
        assert_eq!((*kind, *w, *h), (ShapeKind::Line, 40., 0.));
        assert_eq!((*stroke, *stroke_width, extra.compound), (Some(Rgb(130, 62, 62)), 3., LineCompound::Double));
        assert_eq!((float.dist, float.dist_top, float.dist_bottom), (9., 0., 0.));
    }
}

fn drawing_line(width: &str, height: &str, preset: &str) -> String {
    format!(
        r#"<w:drawing xmlns:a="{DML}main" xmlns:wp="{DML}wordprocessingDrawing" xmlns:wps="{SHAPE}">
            <wp:inline><wp:extent cx="{width}" cy="{height}"/><wp:docPr id="1" name="Line"/>
                <a:graphic><a:graphicData uri="{SHAPE}"><wps:wsp>
                    <wps:cNvSpPr/><wps:spPr><a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>
                        <a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>
                    </wps:spPr><wps:bodyPr/>
                </wps:wsp></a:graphicData></a:graphic>
            </wp:inline>
        </w:drawing>"#,
    )
}

#[test]
fn repairing_lines_keeps_surrounding_text_and_valid_horizontal_and_vertical_lines() {
    use super::Package;

    let horizontal = drawing_line("508000", "-0", "line");
    let vertical = drawing_line("0", "508000", "line");
    let invalid = drawing_line("-1", "0", "line");
    let invalid_transform = horizontal.replace("<wps:spPr>", r#"<wps:spPr><a:xfrm><a:ext cx="508000" cy="-1"/></a:xfrm>"#);
    let mut package = Package::new(&format!(
        r#"<w:p><w:r><w:t>Before</w:t>{horizontal}{invalid}{vertical}<w:t>After</w:t></w:r></w:p>
           <w:sectPr><w:headerReference w:type="default" r:id="header"/></w:sectPr>"#,
    ));
    package.relations(super::LINKS, &[("header", "header", "header1.xml")]);
    package.put(
        "word/header1.xml",
        format!(
            r#"<w:hdr xmlns:w="{WORD}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
                xmlns:wps="{SHAPE}" xmlns:v="urn:schemas-microsoft-com:vml">
                <w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps">{invalid_transform}</mc:Choice>
                    <mc:Fallback><w:pict><v:line/></w:pict></mc:Fallback></mc:AlternateContent>
                    <w:pict><v:line stroked="invalid"/></w:pict><w:t>Header</w:t></w:r></w:p>
            </w:hdr>"#,
        ),
    );
    let bytes = opc::zip_entries(&package.0.into_iter().collect::<Vec<_>>()).unwrap();
    assert!(docx::read(&bytes).is_err());
    assert!(docx::read_copy_preview(&bytes, &Default::default()).is_none());
    let (repaired, removed) = docx::read_repairing_lines(&bytes, &Default::default()).unwrap();
    assert_eq!(removed, 3);
    let reopened = cycle(&repaired);
    for doc in [&repaired, &reopened] {
        let paragraph = doc.body[0].as_para().unwrap();
        assert_eq!(paragraph.text, "Before\u{fffc}\u{fffc}After");
        assert!(matches!(
            paragraph.objects.as_slice(),
            [InlineObject::Shape { kind: ShapeKind::Line, w: 40., h: 0., .. }, InlineObject::Shape { kind: ShapeKind::Line, w: 0., h: 40., .. }]
        ));
        let header = doc.parts.values().find(|part| part.kind == PartKind::Header).unwrap();
        assert_eq!(header.blocks[0].as_para().unwrap().text, "Header");
    }
}

#[test]
fn repairing_lines_does_not_skip_other_drawings_or_offer_repairs_for_valid_lines() {
    use super::Package;

    let invalid = drawing_line("-1", "0", "line");
    let valid = drawing_line("508000", "0", "line");
    let rectangle = drawing_line("-1", "0", "rect");
    let rel_content = invalid.replace("<wps:bodyPr/>", r#"<wps:txbx><w:txbxContent><w:p/></w:txbxContent></wps:txbx><wps:bodyPr/>"#);
    let alternate = format!(
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
            xmlns:wps="{SHAPE}" xmlns:v="urn:schemas-microsoft-com:vml">
            <mc:Choice Requires="wps">{invalid}</mc:Choice>
            <mc:Fallback><w:pict><v:rect/></w:pict></mc:Fallback>
        </mc:AlternateContent>"#,
    );
    for drawing in [valid, format!("{invalid}{rectangle}"), rel_content, alternate] {
        let package = Package::new(&format!("<w:p><w:r>{drawing}</w:r></w:p>"));
        let bytes = opc::zip_entries(&package.0.into_iter().collect::<Vec<_>>()).unwrap();
        assert!(docx::read_repairing_lines(&bytes, &Default::default()).is_none());
    }
}

#[derive(Clone, Copy)]
enum Payload {
    NestedPicture,
    ShapeFill,
    Frame,
}

impl Payload {
    fn contents(self, picture_id: &str) -> String {
        match self {
            Self::NestedPicture => format!(
                r#"<wps:txbx><w:txbxContent><w:p><w:r><w:drawing><wp:inline><wp:extent cx="266700" cy="152400"/><wp:docPr id="7" name="Tile"/><a:graphic><a:graphicData uri="{DML}picture"><pic:pic><pic:blipFill><a:blip r:embed="{picture_id}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r><w:r><w:t>Legend</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr tIns="0" rIns="0" bIns="0" lIns="0"><a:spAutoFit/></wps:bodyPr>"#
            ),
            _ => "<wps:bodyPr/>".to_owned(),
        }
    }

    fn format(self, picture_id: &str) -> String {
        match self {
            Self::ShapeFill => format!(r#"<a:blipFill><a:blip r:embed="{picture_id}"/><a:stretch><a:fillRect/></a:stretch></a:blipFill>"#),
            _ => format!(
                r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill><a:ln w="25400"><a:solidFill><a:srgbClr val="{}"/></a:solidFill></a:ln>"#,
                PAPER.hex(),
                BORDER.hex()
            ),
        }
    }

    fn xml(self, picture_id: &str) -> String {
        let (kind, guide) = if matches!(self, Self::Frame) { ("frame", r#"<a:gd name="adj1" fmla="val 15000"/>"#) } else { ("rect", "") };
        let mark = if matches!(self, Self::NestedPicture) { r#" txBox="1""# } else { "" };
        format!(
            concat!(
                r#"<w:document xmlns:w="{word}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
                r#"xmlns:a="{dml}main" xmlns:wp="{dml}wordprocessingDrawing" xmlns:pic="{dml}picture" xmlns:wps="{shape}">"#,
                r#"<w:body><w:p><w:r><w:t>Diagram caption</w:t></w:r><w:r><w:drawing><wp:anchor behindDoc="0" distL="0">"#,
                r#"<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>457200</wp:posOffset></wp:positionH>"#,
                r#"<wp:positionV relativeFrom="page"><wp:posOffset>685800</wp:posOffset></wp:positionV>"#,
                r#"<wp:extent cx="1828800" cy="838200"/><wp:wrapNone/><wp:docPr id="1" name="Caption box"/>"#,
                r#"<a:graphic><a:graphicData uri="{shape}"><wps:wsp><wps:cNvSpPr{mark}/><wps:spPr>"#,
                r#"<a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="838200"/></a:xfrm>"#,
                r#"<a:prstGeom prst="{kind}"><a:avLst>{guide}</a:avLst></a:prstGeom>{properties}</wps:spPr>"#,
                r#"{contents}</wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p></w:body></w:document>"#,
            ),
            word = WORD,
            dml = DML,
            shape = SHAPE,
            properties = self.format(picture_id),
            contents = self.contents(picture_id),
            kind = kind,
            guide = guide,
            mark = mark,
        )
    }
}

fn packaged(document_xml: impl FnOnce(&str) -> String, image: &[u8]) -> Document {
    let mut parts = PackageOut::default();
    let mut relationships = RelsOut::default();
    let picture = relationships.add("image", "media/tile.png", false);
    parts.rels(MAIN, &relationships);
    let mut roots = RelsOut::default();
    roots.add("officeDocument", MAIN, false);
    parts.rels("", &roots);
    parts.xml_part(MAIN, "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml", document_xml(&picture).into_bytes());
    parts.binary(IMG, "image/png", image.to_vec());
    docx::read(&parts.finish().unwrap()).expect("load hand-built document")
}

fn attached_picture(document: &Document, drawing: &InlineObject, size: (f32, f32), bytes: &[u8]) {
    let InlineObject::Image { media, w, h, crop, .. } = drawing else { panic!("expected picture, found {drawing:?}") };
    assert_eq!((*w, *h), size);
    assert_eq!(*crop, [0.; 4]);
    assert_eq!(document.media[media].as_slice(), bytes);
}

fn inside_box(document: &Document, bytes: &[u8]) {
    let InlineObject::Shape { kind, w, h, stroke, stroke_width, fill, float, story: Some(id), .. } = one(document) else {
        panic!("the shape discarded its text story");
    };
    assert_eq!((*kind, (*w, *h), *stroke, *stroke_width), (ShapeKind::TextBox, OUTER, Some(BORDER), 2.));
    assert_eq!(*fill, Some(Fill::solid(PAPER)));
    assert_eq!(float.wrap, Wrap::InFrontOfText);
    assert_eq!((float.h_rel, float.v_rel), (Anchor::Page, Anchor::Page));
    assert_eq!((float.x, float.y), POSITION);
    assert_eq!(document.parts.len(), 1);
    assert_eq!(document.media.len(), 1);
    let content = &document.parts[id];
    assert_eq!((content.kind, content.body.auto_fit, content.body.inset), (PartKind::TextBox, true, Some([0; 4])));
    let p = content.blocks[0].as_para().unwrap();
    assert_eq!(p.text, "\u{fffc}Legend");
    let [tile] = p.objects.as_slice() else { panic!("inner picture disappeared") };
    attached_picture(document, tile, INNER, bytes);
    assert_eq!(tile.frame().unwrap().2.wrap, Wrap::Inline);
}

#[test]
fn model_nested_picture_roundtrip() {
    let mut document = Document::new();
    let bytes = pixels();
    let tile = plane(document.add_media(bytes.clone(), "png"));
    let mut legend = Paragraph::new();
    legend.push_object(tile, &Default::default());
    legend.push_text("Legend", &Default::default());
    let part = document.add_part(PartKind::TextBox, vec![para_block(legend)]);
    document.parts.get_mut(&part).unwrap().body = TextBody { auto_fit: true, inset: Some([0; 4]), ..Default::default() };
    let drawing = InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: OUTER.0,
        h: OUTER.1,
        fill: Some(Fill::solid(PAPER)),
        stroke: Some(BORDER),
        stroke_width: 2.,
        float: Float { x: POSITION.0, y: POSITION.1, h_rel: Anchor::Page, v_rel: Anchor::Page, wrap: Wrap::InFrontOfText, ..Default::default() },
        story: Some(part),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    };
    add(&mut document, drawing);
    for _ in 0..2 {
        inside_box(&document, &bytes);
        document = cycle(&document);
    }
    inside_box(&document, &bytes);
}

#[test]
fn original_inline_xml_keeps_box() {
    let bytes = pixels();
    let input = packaged(|id| Payload::NestedPicture.xml(id), &bytes);
    for document in [&input, &cycle(&input)] {
        assert!(document.body[0].as_para().unwrap().plain_text().contains("Diagram caption"));
        inside_box(document, &bytes);
    }
}

#[test]
fn word_inline_picture_with_resize_preference_and_empty_outline_keeps_its_crop() {
    let bytes = pixels();
    let input = packaged(
        |id| {
            format!(
                concat!(
                    r#"<w:document xmlns:w="{word}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
                    r#"xmlns:wp="{dml}wordprocessingDrawing" xmlns:a="{dml}main" xmlns:pic="{dml}picture">"#,
                    r#"<w:body><w:p><w:r><w:drawing><wp:inline distT="0"><wp:extent cx="266700" cy="152400"/>"#,
                    r#"<wp:effectExtent l="0" t="0" r="0" b="6350"/><wp:docPr id="1" name="Tile" descr="Grid swatch"/>"#,
                    r#"<a:graphic><a:graphicData uri="{dml}picture"><pic:pic><pic:nvPicPr>"#,
                    r#"<pic:cNvPr id="0" name="Tile"/><pic:cNvPicPr preferRelativeResize="0"/></pic:nvPicPr>"#,
                    r#"<pic:blipFill><a:blip r:embed="{id}"/><a:srcRect t="35000" b="25000"/></pic:blipFill>"#,
                    r#"<pic:spPr><a:prstGeom prst="rect"/><a:ln/></pic:spPr></pic:pic>"#,
                    r#"</a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>"#,
                ),
                word = WORD,
                dml = DML,
                id = id,
            )
        },
        &bytes,
    );
    for document in [&input, &cycle(&input)] {
        let InlineObject::Image { media, w, h, alt, float, crop, .. } = one(document) else { panic!("expected an editable image") };
        assert_eq!((*w, *h, float.wrap), (INNER.0, INNER.1, Wrap::Inline));
        assert_eq!(float.effect_extent(), [0., 0., 0., 0.5]);
        assert_eq!(alt, "Grid swatch");
        assert_eq!(*crop, [0., 0.35, 0., 0.25]);
        assert_eq!(document.media[media].as_slice(), bytes);
    }
}

#[test]
fn picture_group_canvas_keep_kind() {
    for containers in [None, Some(false), Some(true)] {
        let mut original = Document::new();
        let bytes = pixels();
        let picture = plane(original.add_media(bytes.clone(), "png"));
        let drawing = if let Some(canvas) = containers {
            InlineObject::Group {
                w: 64.,
                h: 30.,
                ch_w: 64.,
                ch_h: 30.,
                float: Default::default(),
                children: vec![GroupChild { link: None, x: 8., y: 2., obj: picture }],
                canvas: canvas.then(CanvasStyle::default),
            }
        } else {
            picture
        };
        add(&mut original, drawing);
        let document = cycle(&original);
        let payload = match (containers, one(&document)) {
            (Some(expected), InlineObject::Group { canvas, children, w, h, .. }) => {
                assert_eq!((*w, *h, canvas.is_some()), (64., 30., expected));
                let [member] = children.as_slice() else { panic!("one group member") };
                assert_eq!((member.x, member.y), (8., 2.));
                &member.obj
            }
            (None, payload @ InlineObject::Image { .. }) => payload,
            (expected, actual) => panic!("container {expected:?} reopened as {actual:?}"),
        };
        attached_picture(&document, payload, INNER, &bytes);
        assert!(document.parts.is_empty());
    }
}

#[test]
fn own_picture_fill_keeps_image() {
    let bytes = pixels();
    let document = packaged(|id| Payload::ShapeFill.xml(id), &bytes);
    for current in [&document, &cycle(&document)] {
        assert!(current.parts.is_empty());
        let frame = one(current);
        attached_picture(current, frame, OUTER, &bytes);
        let (_, _, anchor) = frame.frame().unwrap();
        assert_eq!((anchor.wrap, anchor.x, anchor.y), (Wrap::InFrontOfText, POSITION.0, POSITION.1));
    }
}

#[test]
fn frame_preset_opens_and_saves_as_a_frame() {
    let document = packaged(|id| Payload::Frame.xml(id), &pixels());
    for current in [&document, &cycle(&document)] {
        let InlineObject::Shape { kind, w, h, extra, story, .. } = one(current) else { panic!("frame became another kind of drawing") };
        assert_eq!((*kind, (*w, *h), extra.corner), (ShapeKind::Frame, OUTER, Some(15_000)));
        assert!(story.is_none());
    }
}
