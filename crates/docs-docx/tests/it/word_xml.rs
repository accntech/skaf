use std::fmt::Write;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use skaf_docs_docx::{DocxError, XmlKind, read_xml, sniff_xml};
use skaf_docs_model::{Document, InlineObject, Paragraph, props::Align, section::NumFormat};

const PACKAGE: &str = "http://schemas.microsoft.com/office/2006/xmlPackage";
const LEGACY: &str = "http://schemas.microsoft.com/office/word/2003/wordml";
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const LINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const VML: &str = "urn:schemas-microsoft-com:vml";

pub(super) fn png() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(2, 3, image::Rgb([30, 60, 90]));
    skaf_docs_geom::picture::encode_format(&img.into(), image::ImageFormat::Png).expect("encode test picture")
}

fn wrapped_base64() -> String {
    let payload = STANDARD.encode(png());
    payload.as_bytes().chunks(24).map(|piece| std::str::from_utf8(piece).unwrap()).collect::<Vec<_>>().join("\n")
}

fn text_of_part(doc: &Document, part: u32) -> String {
    doc.parts[&part].blocks.iter().filter_map(|block| block.as_para()).map(Paragraph::plain_text).collect::<Vec<_>>().join("\n")
}

fn image_in(doc: &Document) -> &InlineObject {
    doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).find(|object| matches!(object, InlineObject::Image { .. })).unwrap()
}

fn begin_package() -> String {
    format!(r#"<?xml version="1.0"?><?mso-application progid="Word.Document"?><doc:package xmlns:doc="{PACKAGE}" xmlns:w="{WORD}">"#)
}

fn part(out: &mut String, name: &str, content_type: &str, element: &str, payload: &str) {
    write!(out, r#"<doc:part doc:name="/{name}" doc:contentType="{content_type}"><doc:{element}>{payload}</doc:{element}></doc:part>"#).unwrap();
}

fn flat_package(body: &str) -> String {
    let mut out = begin_package();
    let rels_type = "application/vnd.openxmlformats-package.relationships+xml";
    let root = format!(
        r#"<Relationships xmlns="{RELATIONSHIPS}"><Relationship Id="doc" Type="{LINK}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    part(&mut out, "_rels/.rels", rels_type, "xmlData", &root);
    let links = format!(
        r#"<Relationships xmlns="{RELATIONSHIPS}">
<Relationship Id="url" Type="{LINK}/hyperlink" Target="https://example.org/flat" TargetMode="External"/>
<Relationship Id="picture" Type="{LINK}/image" Target="media/test.png"/>
</Relationships>"#
    );
    part(&mut out, "word/_rels/document.xml.rels", rels_type, "xmlData", &links);
    let document = format!(
        r#"<w:document xmlns:r="{LINK}" xmlns:v="{VML}"><w:body>
<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Paper &amp; ink</w:t></w:r></w:p>
<w:p><w:hyperlink r:id="url"><w:r><w:t>Read more</w:t></w:r></w:hyperlink></w:p>
<w:p><w:r><w:pict><v:shape style="width:28pt;height:14pt"><v:imagedata r:id="picture"/></v:shape></w:pict></w:r></w:p>
</w:body></w:document>"#
    );
    part(&mut out, "word/document.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml", "xmlData", &document);
    part(&mut out, "word/media/test.png", "image/png", "binaryData", body);
    part(&mut out, "word/empty.xml", "application/xml", "xmlData", "");
    out
}

#[test]
fn reads_a_hand_written_flat_opc_package() {
    let xml = flat_package(&wrapped_base64()) + "</doc:package>";
    assert_eq!(sniff_xml(xml.as_bytes()), XmlKind::FlatOpc);
    let doc = read_xml(xml.as_bytes()).unwrap();
    let first = doc.body[0].as_para().unwrap();
    assert_eq!((first.plain_text().as_str(), first.props_of_char(0).bold), ("Paper & ink", Some(true)));
    assert_eq!(doc.body[1].as_para().unwrap().props_of_char(0).link.as_deref(), Some("https://example.org/flat"));
    let InlineObject::Image { w, h, media, .. } = image_in(&doc) else { panic!("expected picture") };
    assert_eq!((*w, *h, doc.media.len()), (28.0, 14.0, 1));
    assert_eq!(doc.media[media].as_slice(), png());
}

fn legacy_sample() -> String {
    let picture = wrapped_base64();
    format!(
        r##"<?xml version="1.0"?>
<?mso-application progid="Word.Document"?>
<old:wordDocument xmlns:old="{LEGACY}" xmlns:x="http://schemas.microsoft.com/office/word/2003/auxHint"
 xmlns:d="{VML}" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:a="http://schemas.microsoft.com/aml/2001/core">
<o:DocumentProperties><o:Title>Field journal</o:Title><o:Author>Morgan Reed</o:Author><o:Keywords>quartz</o:Keywords></o:DocumentProperties>
<old:fonts><old:defaultFonts old:ascii="Georgia" old:fareast="Georgia" old:h-ansi="Georgia" old:cs="Georgia"/></old:fonts>
<old:lists>
<old:listDef old:listDefId="8"><old:plt old:val="HybridMultilevel"/><old:lvl old:ilvl="0">
<old:start old:val="1"/><old:nfc old:val="4"/><old:lvlText old:val="%1."/><old:lvlJc old:val="left"/>
<old:pPr><old:ind old:left="480" old:hanging="240"/></old:pPr>
</old:lvl></old:listDef>
<old:list old:ilfo="4"><old:ilst old:val="8"/></old:list>
</old:lists>
<old:styles>
<old:versionOfBuiltInStyleNames old:val="4"/>
<old:style old:type="paragraph" old:styleId="Normal" old:default="on"><old:name old:val="Normal"/>
<old:rPr><x:font x:val="Georgia"/><old:sz old:val="24"/><old:sz-cs old:val="24"/></old:rPr></old:style>
<old:style old:type="paragraph" old:styleId="Heading1"><old:name old:val="heading 1"/><x:uiName x:val="Heading 1"/>
<old:basedOn old:val="Normal"/><old:next old:val="Normal"/><old:pPr><old:keepNext/><old:spacing old:after="80"/><old:outlineLvl old:val="0"/></old:pPr>
<old:rPr><old:b/><old:sz old:val="34"/></old:rPr></old:style>
</old:styles>
<old:docPr><old:view old:val="print"/><old:zoom old:percent="100"/>
<old:footnotePr><old:footnote old:type="separator"><old:p><old:r><old:separator/></old:r></old:p></old:footnote></old:footnotePr>
</old:docPr>
<old:body><x:sect>
<old:p><old:pPr><old:pStyle old:val="Heading1"/></old:pPr>
<a:annotation a:id="2" old:type="Word.Bookmark.Start" old:name="ridge"/>
<a:annotation a:id="10" old:type="Word.Comment.Start"/><old:r><old:t>Site</old:t></old:r><a:annotation a:id="10" old:type="Word.Comment.End"/>
<old:r><a:annotation a:id="10" a:author="Nia" old:initials="N" old:type="Word.Comment">
<a:content><old:p><old:r><old:t>Check the map.</old:t></old:r></old:p></a:content></a:annotation></old:r>
<a:annotation a:id="2" old:type="Word.Bookmark.End"/></old:p>
<old:p><old:pPr><old:jc old:val="center"/><old:ind old:first-line="280"/><old:spacing old:line="360" old:line-rule="auto"/></old:pPr>
<old:r><old:t>Climb </old:t></old:r>
<old:r><old:rPr><old:rFonts old:ascii="Consolas" old:h-ansi="Consolas"/><old:b/><old:i/><old:u old:val="single"/>
<old:sz old:val="30"/><old:color old:val="2233AA"/></old:rPr><old:t>north</old:t></old:r>
<old:r><old:tab/><old:t>toward</old:t><old:br/><old:t>the ridge</old:t></old:r>
<old:r><old:footnote><old:p><old:r><old:footnoteRef/></old:r><old:r><old:t>Take water.</old:t></old:r></old:p></old:footnote></old:r></old:p>
<old:p><old:hlink old:dest="https://example.org/map" old:screenTip="Map"><old:r><old:rPr><old:rStyle old:val="Hyperlink"/></old:rPr>
<old:t>Map</old:t></old:r></old:hlink></old:p>
<old:p><old:pPr><old:listPr><old:ilvl old:val="0"/><old:ilfo old:val="4"/><x:t x:val="a."/></old:listPr></old:pPr>
<old:r><old:t>Pack a coat</old:t></old:r>
<a:annotation a:id="17" a:author="Morgan" a:createdate="2005-03-12T07:00:00Z" old:type="Word.Insertion">
<a:content><old:r><old:t> today</old:t></old:r></a:content></a:annotation></old:p>
<old:tbl><old:tblPr><old:tblW old:w="0" old:type="auto"/></old:tblPr><old:tblGrid><old:gridCol old:w="1800"/><old:gridCol old:w="2200"/></old:tblGrid>
<old:tr><old:tc><old:tcPr><old:tcW old:w="1800" old:type="dxa"/><old:vmerge old:val="restart"/></old:tcPr><old:p><old:r><old:t>Slope</old:t></old:r></old:p></old:tc>
<old:tc><old:tcPr><old:tcW old:w="2200" old:type="dxa"/></old:tcPr><old:p><old:r><old:t>East</old:t></old:r></old:p></old:tc></old:tr>
<old:tr><old:tc><old:tcPr><old:tcW old:w="1800" old:type="dxa"/><old:vmerge/></old:tcPr><old:p/></old:tc>
<old:tc><old:tcPr><old:tcW old:w="2200" old:type="dxa"/></old:tcPr><old:p><old:r><old:t>West</old:t></old:r></old:p></old:tc></old:tr></old:tbl>
<old:p><old:r><old:pict><old:binData old:name="wordml://rock.png">{picture}</old:binData>
<d:shape id="_x0000_i1025" type="#_x0000_t75" style="width:40pt;height:22pt">
<d:imagedata src="wordml://rock.png" o:title="rock" gain="19661f" blacklevel="22938f"/></d:shape></old:pict></old:r></old:p>
<old:sectPr><old:hdr old:type="odd"><old:p><old:r><old:t>Expedition</old:t></old:r></old:p></old:hdr>
<old:pgSz old:w="12000" old:h="15840"/><old:pgMar old:top="1200" old:right="1400" old:bottom="1200" old:left="1400" old:header="700" old:footer="700" old:gutter="0"/>
</old:sectPr></x:sect></old:body></old:wordDocument>"##
    )
}

#[test]
fn imports_word_2003_xml() {
    let source = legacy_sample();
    assert_eq!(sniff_xml(source.as_bytes()), XmlKind::WordMl2003);
    let doc = read_xml(source.as_bytes()).unwrap();
    assert_eq!((doc.core.title.as_str(), doc.core.creator.as_str()), ("Field journal", "Morgan Reed"));
    let heading = doc.styles.get("Heading1").unwrap();
    assert_eq!((heading.chr.bold, heading.chr.size), (Some(true), Some(17.0)));
    let title = doc.body[0].as_para().unwrap();
    assert_eq!((title.plain_text().as_str(), title.props.style.as_deref()), ("Site", Some("Heading1")));
    assert!(title.objects.iter().any(|item| matches!(item, InlineObject::BookmarkStart { name, .. } if name == "ridge")));
    let instructions = doc.body[1].as_para().unwrap();
    assert_eq!((instructions.props.align, instructions.props.indent_first), (Some(Align::Center), Some(14.0)));
    assert!(instructions.plain_text().contains("Climb north\ttoward"));
    let compass = instructions.props_of_char(instructions.text.find("north").unwrap());
    assert_eq!((compass.bold, compass.italic, compass.size), (Some(true), Some(true), Some(15.0)));
    assert_eq!(compass.font.as_deref(), Some("Consolas"));
    assert!(compass.underline.is_some() && compass.color.is_some());
    let note = instructions.objects.iter().find_map(|n| if let InlineObject::NoteRef { id, .. } = n { Some(*id) } else { None }).unwrap();
    assert_eq!(text_of_part(&doc, note), "Take water.");
    let link = doc.body[2].as_para().unwrap();
    assert_eq!(link.props_of_char(0).link.as_deref(), Some("https://example.org/map"));
    let entry = doc.body[3].as_para().unwrap();
    let id = entry.props.numbering.unwrap();
    let level = doc.numbering.level(id.num(), id.level()).unwrap();
    assert_eq!((level.format, level.indent, level.text.as_str()), (NumFormat::LowerLetter, 24.0, "%1."));
    let revision = entry.props_of_char(entry.text.find("today").unwrap()).ins.unwrap();
    assert_eq!(doc.revisions[revision as usize].author, "Morgan");
    let comment = doc.comments.values().next().unwrap();
    assert_eq!((comment.author.as_str(), text_of_part(&doc, comment.part).as_str()), ("Nia", "Check the map."));
    let grid = doc.body[4].as_table().unwrap();
    assert_eq!(grid.rows.len(), 2);
    assert_eq!(grid.rows[0].cells[1].blocks[0].as_para().unwrap().plain_text(), "East");
    assert!(matches!(image_in(&doc), InlineObject::Image { w: 40.0, h: 22.0, .. }));
    assert_eq!(doc.media.len(), 1);
    let sheet = &doc.last_section;
    assert_eq!((sheet.page_w, sheet.margin_left), (600.0, 70.0));
    assert_eq!(text_of_part(&doc, sheet.headers.default.unwrap()), "Expedition");
}

#[test]
fn word_2003_xml_picture_keeps_washout() {
    let doc = read_xml(legacy_sample().as_bytes()).unwrap();
    let InlineObject::Image { fx, .. } = image_in(&doc) else { panic!("missing picture") };
    assert!((fx.bright - 70_000).abs() <= 2);
    assert!((fx.contrast + 70_000).abs() <= 2);
}

#[test]
fn hostile_word_xml_is_an_error_not_a_panic() {
    for other in ["", "not a document", "<package/>", "<html><p>Hello</p></html>"] {
        assert!(matches!(read_xml(other.as_bytes()), Err(DocxError::NotWordXml)));
    }
    let flat = begin_package();
    for tail in [
        "",
        "</doc:package>",
        r#"<doc:part doc:name="/word/document.xml"><doc:binaryData>%%%&amp;</doc:binaryData></doc:part></doc:package>"#,
        r#"<doc:part doc:name="/word/document.xml"><doc:xmlData><w:document></doc:xmlData></doc:part></doc:package>"#,
    ] {
        assert!(read_xml(format!("{flat}{tail}").as_bytes()).is_err());
    }
    let _ = read_xml(format!(r#"{flat}<doc:part/><doc:part doc:name=""><doc:xmlData/></doc:part><skip/></doc:package>"#).as_bytes());
    let start = format!(r#"<w:wordDocument xmlns:w="{LEGACY}" xmlns:v="{VML}" xmlns:a="http://schemas.microsoft.com/aml/2001/core">"#);
    let end = "</w:wordDocument>";
    for xml in [
        format!(
            r#"{start}<w:body><w:p><w:r><w:footnote w:type="separator"/><w:pict><w:binData w:name="bad">$$</w:binData><v:imagedata src="bad"/></w:pict></w:r></w:p></w:body>{end}"#
        ),
        format!(
            r#"{start}<w:lists><w:listDef/><w:list/></w:lists><w:body><a:annotation a:id="invalid" w:type="Word.Comment"/><w:sectPr><w:hdr/><w:ftr w:type="first"/></w:sectPr></w:body>{end}"#
        ),
        start + &"<w:p>".repeat(5_001),
    ] {
        let _ = read_xml(xml.as_bytes());
    }
    let mut too_many = flat;
    for i in 0..20_001 {
        part(&mut too_many, &format!("entry-{i}"), "application/octet-stream", "binaryData", "AQ==");
    }
    too_many.push_str("</doc:package>");
    assert!(matches!(read_xml(too_many.as_bytes()), Err(DocxError::Limit(_))));
}

#[test]
fn flat_opc_binary_data_reads_the_same_in_cdata_and_character_references() {
    let encoded = wrapped_base64();
    let middle = encoded.len() / 3;
    let sample = |value: &str| read_xml((flat_package(value) + "</doc:package>").as_bytes()).map(|d| d.media);
    let plain = sample(&encoded).unwrap();
    assert_eq!(plain.len(), 1);
    let initial = encoded.bytes().next().unwrap();
    for variant in [
        format!("<![CDATA[{encoded}]]>"),
        format!("{}<![CDATA[{}]]>", &encoded[..middle], &encoded[middle..]),
        format!("&#x{initial:X};{}", &encoded[1..]).replace('\n', "&#10;"),
    ] {
        assert_eq!(sample(&variant).unwrap(), plain);
    }
    assert!(sample(&format!("&amp;{encoded}")).is_err());
    assert!(sample(&format!("{encoded}<ignored/>")).is_err());
}

#[test]
fn flat_opc_limits_count_what_is_not_kept() {
    let original = flat_package(&wrapped_base64());
    let read_more = |extra: &str| read_xml(format!("{original}{extra}</doc:package>").as_bytes());
    assert!(read_more("<spare/>").is_ok());
    let nested = "<unused>".repeat(1_000) + &"</unused>".repeat(1_000);
    let duplicated = r#"<doc:part doc:name="/word/media/test.png"><doc:binaryData>AQ==</doc:binaryData></doc:part>"#.repeat(20_000);
    let many_ignored = "<spare/>".repeat(20_000);
    let many_members =
        format!(r#"<doc:part doc:name="/unused.xml"><doc:xmlData><spare>{}</spare></doc:xmlData></doc:part>"#, "<r/>".repeat(8_000_000));
    for extra in [&nested, &duplicated, &many_ignored, &many_members] {
        assert!(matches!(read_more(extra), Err(DocxError::Limit(_))));
    }
}

#[test]
fn word_2003_xml_with_windows_line_ends_reads_one_space_per_line_break() {
    let source = format!(
        "<?xml version=\"1.0\"?>\r\n<w:wordDocument xmlns:w=\"{LEGACY}\">\r\n<w:body><w:p><w:r><w:t>east\r\nwest</w:t></w:r></w:p></w:body>\r\n</w:wordDocument>\r\n"
    );
    let doc = read_xml(source.as_bytes()).unwrap();
    assert_eq!(doc.body[0].as_para().unwrap().plain_text(), "east west");
}
