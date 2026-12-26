use skaf_docs_model::{
    CharProps, Document, InlineObject, Paragraph, PartKind, TextBody,
    para::ShapeKind,
    para_block,
    props::{TextVert, VAlign},
};
use skaf_docs_opc::{LazyPackage, Limits, PackageOut, RelsOut};
use skaf_docs_xml::{El, Options};

const MAIN: &str = "word/document.xml";
const SHAPE: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const GROUP: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

fn read_body(markup: &str, link: Option<&str>) -> Document {
    let mut package = PackageOut::default();
    let mut top = RelsOut::default();
    top.add("officeDocument", MAIN, false);
    package.rels("", &top);
    if let Some(url) = link {
        let mut story = RelsOut::default();
        assert_eq!(story.add("hyperlink", url, true), "rId1");
        package.rels(MAIN, &story);
    }
    let xml = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
 xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"
 xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
 xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="{SHAPE}" xmlns:wpg="{GROUP}"><w:body>{markup}</w:body></w:document>"#
    );
    package.xml_part(MAIN, "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml", xml.into_bytes());
    skaf_docs_docx::read(&package.finish().unwrap()).unwrap()
}

fn xml(bytes: &[u8]) -> Vec<u8> {
    let bounds = Limits::new(128, 16 << 20, 32 << 20);
    LazyPackage::open(bytes, &bounds).unwrap().read_limited(MAIN, 16 << 20).unwrap().unwrap()
}

fn xml_tree(bytes: &[u8]) -> El {
    Options::default().strict().parse(&xml(bytes)).unwrap()
}

fn boxes(d: &Document) -> Vec<u32> {
    let mut stories = Vec::new();
    d.objects_in_reading_order(&mut |drawing| {
        for id in drawing.text_boxes() {
            let Some(part) = d.parts.get(&id) else { continue };
            if part.kind == PartKind::TextBox {
                stories.push(id)
            }
        }
    });
    stories
}

fn box_for(d: &mut Document, text: &str, body: TextBody) -> InlineObject {
    let part = d.add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text(text, CharProps::default()))]);
    d.parts.get_mut(&part).unwrap().body = body;
    InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: 132.0,
        h: 62.0,
        fill: None,
        stroke: None,
        stroke_width: 0.75,
        float: Default::default(),
        story: Some(part),
        effects: Default::default(),
        freeform: None,
        extra: Default::default(),
    }
}

fn in_run(xml: &str) -> String {
    format!("<w:p><w:r>{xml}</w:r></w:p>")
}

fn content(text: &str) -> String {
    format!("<w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent>")
}

fn drawing(id: u32, hidden: bool, namespace: &str, data: &str) -> String {
    let flag = if hidden { r#" hidden="1""# } else { "" };
    in_run(&format!(
        r#"<w:drawing><wp:inline><wp:extent cx="1143000" cy="635000"/><wp:docPr id="{id}" name="Frame {id}"{flag}/><a:graphic><a:graphicData uri="{namespace}">{data}</a:graphicData></a:graphic></wp:inline></w:drawing>"#
    ))
}

fn shape(markup: &str) -> String {
    format!(r#"<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:prstGeom prst="rect"/></wps:spPr>{markup}</wps:wsp>"#)
}

#[test]
fn direction_alignment_and_links_round_trip() {
    let mut document = Document::new();
    let settings = [
        TextBody { vert: TextVert::Vert, anchor: VAlign::Center, ..Default::default() },
        TextBody::default(),
        TextBody { vert: TextVert::Stacked, anchor: VAlign::Bottom, ..Default::default() },
    ];
    let mut ids = Vec::new();
    let mut body = Vec::new();
    for (i, settings) in settings.into_iter().enumerate() {
        let frame = box_for(&mut document, if i == 0 { "Continued" } else { "" }, settings);
        ids.push(frame.text_box().unwrap());
        let mut p = Paragraph::with_text("Caption", CharProps::default());
        p.push_object(frame, &CharProps::default());
        body.push(para_block(p));
    }
    document.body = body;
    for pair in ids.windows(2) {
        document.parts.get_mut(&pair[0]).unwrap().body.next = Some(pair[1]);
    }
    let bytes = skaf_docs_docx::write(&document).unwrap();
    let tree = xml_tree(&bytes);
    assert!(tree.descendants().any(|el| el.is("wps:txbx") && el.attr("id") == Some("1")));
    let followers: Vec<_> = tree.descendants().filter(|el| el.is("wps:linkedTxbx")).map(|el| (el.attr("id"), el.attr("seq"))).collect();
    assert_eq!(followers, [(Some("1"), Some("1")), (Some("1"), Some("2"))]);
    for (vert, anchor) in [("vert", "ctr"), ("wordArtVert", "b")] {
        assert!(tree.descendants().any(|el| el.is("wps:bodyPr") && el.attr("vert") == Some(vert) && el.attr("anchor") == Some(anchor)));
    }
    let opened = skaf_docs_docx::read(&bytes).unwrap();
    let ids = boxes(&opened);
    assert_eq!(opened.text_box_chains(), [ids.clone()]);
    assert_eq!(opened.plain_text(skaf_docs_model::StoryRef::part(ids[0])), "Continued");
    for (id, expected) in ids.into_iter().zip(settings) {
        let actual = opened.parts[&id].body;
        assert_eq!((actual.vert, actual.anchor), (expected.vert, expected.anchor));
    }
}

#[test]
fn hostile_links_read_without_chains_running_wild() {
    let initial = format!(r#"<wps:txbx id="12">{}</wps:txbx><wps:bodyPr vert="eaVert" anchor="dist"/>"#, content("Start"));
    let mut body = drawing(1, false, SHAPE, &shape(&initial));
    for (i, chain, sequence) in [(2, 12, 1), (3, 12, 1), (4, 41, 1), (5, 12, -3)] {
        let leaf = format!(r#"<wps:linkedTxbx id="{chain}" seq="{sequence}"/><wps:bodyPr/>"#);
        body.push_str(&drawing(i, false, SHAPE, &shape(&leaf)));
    }
    let opened = read_body(&body, None);
    let ids = boxes(&opened);
    assert_eq!(ids.len(), 4);
    assert_eq!(opened.text_box_chains(), [ids[..2].to_vec()]);
    let lead = opened.parts[&ids[0]].body;
    assert_eq!((lead.vert, lead.anchor), (TextVert::Vert, VAlign::Center));
}

#[test]
fn vml_text_boxes_keep_their_inset_fit_and_anchor() {
    let label = content("Legend");
    let specimen = |shape: &str, textbox: &str| {
        in_run(&format!(r#"<w:pict><v:shape style="width:110pt;height:47pt;{shape}"><v:textbox {textbox}>{label}</v:textbox></v:shape></w:pict>"#))
    };
    let mut body = [
        specimen("", r#"inset="0,0,0,0""#),
        specimen("v-text-anchor:middle", r#"inset="2mm,,3pt" style="mso-fit-shape-to-text:T""#),
        specimen("", ""),
        specimen("v-text-anchor:bottom-baseline", r#"inset="25400,broken,-2pt,80in""#),
        specimen("", r#"inset="0,0,0,0" o:insetmode="auto""#),
        in_run(&format!(r#"<w:pict><v:group style="width:110pt;height:47pt"><v:shape><v:textbox inset="8pt,8pt,8pt,8pt"/></v:shape><v:shape><v:textbox inset="0,0,0,0">{label}</v:textbox></v:shape></v:group></w:pict>"#)),
    ].concat();
    for css in [
        "layout-flow:vertical",
        "layout-flow:vertical;mso-layout-flow-alt:bottom-to-top;mso-next-textbox:#Frame 8",
        "layout-flow:vertical-ideographic",
        "mso-layout-flow-alt:bottom-to-top",
        "layout-flow:horizontal;mso-layout-flow-alt:bottom-to-top",
        "layout-flow:horizontal-ideographic",
    ] {
        body.push_str(&specimen("", &format!(r#"style="{css}""#)));
    }
    let opened = read_body(&body, None);
    let bodies = |d: &Document| boxes(d).into_iter().map(|id| d.parts[&id].body).collect::<Vec<_>>();
    let before = bodies(&opened);
    assert_eq!(before.len(), 12);
    assert_eq!(before[0].inset, Some([0; 4]));
    assert_eq!((before[1].inset, before[1].anchor, before[1].auto_fit), (Some([72_000, 45_720, 38_100, 45_720]), VAlign::Center, true));
    assert_eq!(before[2], TextBody::default());
    assert_eq!((before[3].inset, before[3].anchor), (Some([25_400, 45_720, 0, skaf_docs_model::MAX_TEXT_BOX_INSET]), VAlign::Bottom));
    assert_eq!(before[4].inset, None);
    assert_eq!(before[5].inset, Some([0; 4]));
    assert_eq!(
        before[6..].iter().map(|box_style| box_style.vert).collect::<Vec<_>>(),
        [TextVert::Vert, TextVert::Vert270, TextVert::Vert, TextVert::Vert270, TextVert::Vert270, TextVert::Horz]
    );
    let rebuilt = skaf_docs_docx::read(&skaf_docs_docx::write(&opened).unwrap()).unwrap();
    assert_eq!(bodies(&rebuilt), before);
}

fn extent() -> &'static str {
    r#"<a:off x="0" y="0"/><a:ext cx="571500" cy="571500"/>"#
}

fn group_props() -> String {
    format!(r#"<wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm>{}<a:chOff x="0" y="0"/><a:chExt cx="571500" cy="571500"/></a:xfrm></wpg:grpSpPr>"#, extent())
}

fn member(id: u32, hidden: bool, text: Option<&str>) -> String {
    let visibility = if hidden { r#" hidden="1""# } else { "" };
    let textbox = text.map_or_else(String::new, |text| format!("<wps:txbx>{}</wps:txbx>", content(text)));
    format!(
        r#"<wps:wsp><wps:cNvPr id="{id}" name="Item{id}"{visibility}/><wps:cNvSpPr/><wps:spPr><a:xfrm>{}</a:xfrm><a:prstGeom prst="rect"/></wps:spPr>{textbox}<wps:bodyPr/></wps:wsp>"#,
        extent()
    )
}

#[test]
fn hidden_drawings_stay_hidden() {
    let mut body = String::new();
    for visibility in ["hidden", "visible"] {
        body.push_str(&in_run(&format!(r#"<w:pict><v:shape style="position:absolute;width:40pt;height:40pt;visibility:{visibility}"><v:textbox>{}</v:textbox></v:shape></w:pict>"#, content("Band"))));
    }
    body.push_str(&in_run(r#"<w:pict><v:rect style="width:18pt;height:19pt;visibility:hidden"/></w:pict>"#));
    body.push_str(&drawing(5, true, SHAPE, &shape(&format!("<wps:txbx>{}</wps:txbx><wps:bodyPr/>", content("Box")))));
    let group = format!("<wpg:wgp>{}{}{}</wpg:wgp>", group_props(), member(8, true, None), member(9, false, None));
    body.push_str(&drawing(7, false, GROUP, &group));
    let hidden = |doc: &Document| {
        let mut flags = Vec::new();
        doc.objects_in_reading_order(&mut |object| {
            flags.extend(object.frame().map(|(_, _, float)| float.hidden));
            if let InlineObject::Group { children, .. } = object {
                flags.extend(children.iter().filter_map(|child| child.obj.frame()).map(|(_, _, float)| float.hidden));
            }
        });
        flags
    };
    let expected = [true, false, true, true, false, true, false];
    let doc = read_body(&body, None);
    assert_eq!(hidden(&doc), expected);
    let bytes = skaf_docs_docx::write(&doc).unwrap();
    let tree = xml_tree(&bytes);
    for (tag, count) in [("wp:docPr", 3), ("wps:cNvPr", 1)] {
        assert_eq!(tree.descendants().filter(|el| el.is(tag) && el.attr("hidden") == Some("1")).count(), count);
    }
    assert_eq!(hidden(&skaf_docs_docx::read(&bytes).unwrap()), expected);
}

#[test]
fn picture_in_box_keeps_its_frame() {
    let mut doc = Document::new();
    let settings = TextBody { anchor: VAlign::Center, inset: Some([0; 4]), ..Default::default() };
    let frame = box_for(&mut doc, "Sample", settings);
    let story_id = frame.text_box().unwrap();
    let media = doc.add_media(super::word_xml::png(), "png");
    let mut image = Paragraph::new();
    image.push_object(
        InlineObject::Image {
            media,
            w: 42.0,
            h: 63.0,
            alt: "Color swatch".to_owned(),
            float: Default::default(),
            crop: [0.0; 4],
            fx: Default::default(),
            ole: None,
        },
        &CharProps::default(),
    );
    doc.parts.get_mut(&story_id).unwrap().blocks.push(para_block(image));
    let mut outer = Paragraph::with_text("Frame", CharProps::default());
    outer.push_object(frame, &CharProps::default());
    doc.body = vec![para_block(outer)];
    let opened = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    let ids = boxes(&opened);
    assert_eq!(ids.len(), 1);
    let story = &opened.parts[&ids[0]];
    assert_eq!(story.body, settings);
    assert_eq!(story.blocks[0].as_para().unwrap().plain_text(), "Sample");
    assert!(matches!(&story.blocks[1].as_para().unwrap().objects[..], [InlineObject::Image { w: 42.0, h: 63.0, alt, .. }] if alt == "Color swatch"));
    let main = opened.body[0].as_para().unwrap();
    assert!(matches!(&main.objects[..], [InlineObject::Shape { w: 132.0, h: 62.0, .. }]));
}

#[test]
fn story_shared_by_many_shapes_is_written_once() {
    let mut doc = Document::new();
    let long = "0123456789".repeat(5_000);
    let frame = box_for(&mut doc, &long, TextBody::default());
    let mut p = Paragraph::new();
    for _ in 0..500 {
        p.push_object(frame.clone(), &CharProps::default());
    }
    doc.body = vec![para_block(p)];
    let member = xml(&skaf_docs_docx::write(&doc).unwrap());
    assert!(member.len() < 2_000_000);
    // The content appears in the main drawing and its VML fallback.
    assert_eq!(std::str::from_utf8(&member).unwrap().matches(&long).count(), 2);
}

#[test]
fn text_box_in_a_linked_nested_group_survives_pruning() {
    let nested = format!(
        r#"<wpg:grpSp><wpg:cNvPr id="2" name="Inner"><a:hlinkClick r:id="rId1"/></wpg:cNvPr>{}{}</wpg:grpSp>"#,
        group_props(),
        member(3, false, Some("Nested detail"))
    );
    let group = format!("<wpg:wgp>{}{nested}</wpg:wgp>", group_props());
    let mut doc = read_body(&drawing(1, false, GROUP, &group), Some("https://example.org/detail"));
    assert_eq!(boxes(&doc).len(), 1);
    doc.prune_text_boxes();
    assert_eq!(boxes(&doc).len(), 1);
    let xml = xml(&skaf_docs_docx::write(&doc).unwrap());
    assert!(std::str::from_utf8(&xml).unwrap().contains("Nested detail"));
}
