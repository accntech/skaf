//! Exercise namespace resolution with a hand-built document. Changing the
//! vocabulary must leave both the geometry and the text stories unchanged.
use super::{MAIN, Package};
use skaf_docs_model::{Document, InlineObject, PartKind};

const DRAW: &str = "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing";
const SHAPE: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const GROUP: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const CANVAS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
const LABEL: &str = "A box in the drawing";

#[derive(Clone, Copy)]
enum Vocabulary {
    Standard,
    WordStrict,
    SchemaStrict,
}

fn transform(left: u32, width: u32, group: bool) -> String {
    let grid = if group { format!(r#"<a:chOff x="0" y="0"/><a:chExt cx="{width}" cy="457200"/>"#) } else { String::new() };
    format!(r#"<a:xfrm><a:off x="{left}" y="0"/><a:ext cx="{width}" cy="457200"/>{grid}</a:xfrm>"#)
}

fn drawing(preset: &str, x: u32, width: u32, paint: &str, caption: bool) -> String {
    let matrix = transform(x, width, false);
    let (identity, style) = match preset {
        "straightConnector1" => (
            "<s:cNvCnPr/>",
            String::from(r#"<a:ln w="25400"><a:solidFill><a:srgbClr val="14385C"/></a:solidFill><a:tailEnd type="triangle"/></a:ln>"#),
        ),
        _ => {
            (if caption { r#"<s:cNvSpPr txBox="1"/>"# } else { "<s:cNvSpPr/>" }, format!(r#"<a:solidFill><a:srgbClr val="{paint}"/></a:solidFill>"#))
        }
    };
    let story = if caption { format!("<s:txbx><TXT><w:p><w:r><w:t>{LABEL}</w:t></w:r></w:p></TXT></s:txbx>") } else { String::new() };
    format!(r#"<s:wsp>{identity}<s:spPr>{matrix}<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{style}</s:spPr>{story}<s:bodyPr/></s:wsp>"#)
}

fn cluster(tag: &str, x: u32, width: u32, children: String) -> String {
    let matrix = transform(x, width, true);
    format!(r#"<g:{tag}><g:cNvGrpSpPr/><g:grpSpPr>{matrix}<a:solidFill><a:srgbClr val="E39007"/></a:solidFill></g:grpSpPr>{children}</g:{tag}>"#)
}

fn import(vocab: Vocabulary) -> Document {
    let pair = drawing("ellipse", 0, 457200, "217949", false) + &cluster("grpSp", 457200, 457200, drawing("triangle", 0, 457200, "A05CB5", false));
    let board = format!(
        r#"<b:wpc><b:bg><a:solidFill><a:srgbClr val="FFFBE4"/></a:solidFill></b:bg>
        <b:whole><a:ln w="12700"><a:solidFill><a:srgbClr val="953606"/></a:solidFill></a:ln></b:whole>{}{}</b:wpc>"#,
        drawing("roundRect", 0, 457200, "129C7F", false),
        cluster("wgp", 457200, 457200, drawing("diamond", 0, 457200, "4169BF", false))
    );
    let fixtures = [
        (SHAPE, drawing("rect", 0, 914400, "BA1143", false)),
        (SHAPE, drawing("rect", 0, 914400, "E0F0FE", true)),
        (SHAPE, drawing("straightConnector1", 0, 914400, "", false)),
        (GROUP, cluster("wgp", 0, 914400, pair)),
        (CANVAS, board),
    ];
    let strict = !matches!(vocab, Vocabulary::Standard);
    let content = match vocab {
        Vocabulary::Standard => "w:txbxContent",
        Vocabulary::SchemaStrict => "wp:txbxContent",
        Vocabulary::WordStrict => "word:txbxContent",
    };
    let mut body = String::new();
    for (i, (uri, inner)) in fixtures.into_iter().enumerate() {
        let id = i + 1;
        let x = 914400 + i * 1371600;
        let mut inner = inner.replace("TXT", content);
        if strict {
            for prefix in ["s", "g", "b"] {
                for open in ["<", "</"] {
                    inner = inner.replace(&format!("{open}{prefix}:"), &format!("{open}wp:"));
                }
            }
        }
        body.push_str(&format!(
            r#"<w:r><w:drawing><wp:anchor relativeHeight="{id}" behindDoc="0" simplePos="0" allowOverlap="1">
          <wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{x}</wp:posOffset></wp:positionH>
          <wp:positionV relativeFrom="page"><wp:posOffset>914400</wp:posOffset></wp:positionV><wp:extent cx="914400" cy="457200"/>
          <wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="{id}" name="Object {id}"/><wp:cNvGraphicFramePr/>
          <a:graphic><a:graphicData uri="{uri}">{inner}</a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
        ));
    }
    let (word, a, wp, rel, flags) = if strict {
        (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/drawingml/main",
            DRAW,
            "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument",
            r#"w:conformance="strict""#,
        )
    } else {
        (
            super::WORD,
            "http://schemas.openxmlformats.org/drawingml/2006/main",
            "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
            "officeDocument",
            "",
        )
    };
    let mut pkg = Package::new("");
    pkg.relations("_rels/.rels", &[("document", rel, MAIN)]);
    pkg.put(MAIN,format!(r#"<w:document xmlns:w="{word}" xmlns:a="{a}" xmlns:wp="{wp}" xmlns:word="http://schemas.microsoft.com/office/word/2006/wordml"
        xmlns:s="{SHAPE}" xmlns:g="{GROUP}" xmlns:b="{CANVAS}" {flags}><w:body><w:p>{body}</w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#));
    pkg.open()
}

fn scene(doc: &Document) -> &[InlineObject] {
    let objects = &doc.body[0].as_para().unwrap().objects;
    assert_eq!(objects.len(), 5);
    assert!(matches!(objects[0], InlineObject::Shape { story: None, freeform: None, .. }));
    assert!(matches!(objects[1], InlineObject::Shape { story: Some(_), .. }));
    for (index, is_canvas) in [(3, false), (4, true)] {
        let InlineObject::Group { canvas, children, .. } = &objects[index] else { panic!("group at {index}") };
        assert_eq!(children.len(), 2);
        assert_eq!(canvas.is_some(), is_canvas);
        if let Some(style) = canvas {
            assert!(style.fill.is_some() && style.stroke.is_some());
        }
    }
    let stories: Vec<_> = doc
        .parts
        .values()
        .filter(|p| p.kind == PartKind::TextBox)
        .flat_map(|p| p.blocks.iter())
        .filter_map(|b| b.as_para().map(|p| p.plain_text()))
        .collect();
    assert_eq!(stories, [LABEL]);
    objects
}
#[test]
fn strict_shapes_read_like_their_transitional_twins() {
    let expected = import(Vocabulary::Standard);
    for dialect in [Vocabulary::WordStrict, Vocabulary::SchemaStrict] {
        assert_eq!(scene(&import(dialect)), scene(&expected));
    }
}
#[test]
fn strict_shapes_are_saved_and_reopened() {
    for dialect in [Vocabulary::SchemaStrict, Vocabulary::WordStrict] {
        let doc = import(dialect);
        let package = Package::save(&doc);
        let xml = package.xml(MAIN);
        for element in ["wps:wsp", "wpg:wgp", "wpc:wpc", "wpc:bg", "w:txbxContent", "wps:cNvCnPr"] {
            assert!(xml.find(element).is_some(), "missing {element}");
        }
        assert_eq!(scene(&package.open()), scene(&doc));
    }
}
