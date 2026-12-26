use skaf_docs_archive::{Archive, Compression, Limits, Writer};
use skaf_docs_engine::io;
use skaf_docs_model::{Document, InlineObject};

// Construct small ODF parts directly; no Office installation is needed for these tests.
pub(super) fn xml(root: &str, children: &str) -> String {
    let mut out = format!("<office:{root} office:version='1.3' xmlns:xlink='http://www.w3.org/1999/xlink'");
    for (prefix, uri) in [
        ("text", "text"),
        ("office", "office"),
        ("draw", "drawing"),
        ("svg", "svg-compatible"),
        ("table", "table"),
        ("chart", "chart"),
        ("form", "form"),
        ("style", "style"),
        ("fo", "xsl-fo-compatible"),
    ] {
        out.push_str(&format!(" xmlns:{prefix}='urn:oasis:names:tc:opendocument:xmlns:{uri}:1.0'"));
    }
    format!("{out}>{children}</office:{root}>")
}
pub(super) fn fixture(body: &str, auto: &str, parts: &[(&str, &[u8])]) -> Vec<u8> {
    let body = xml("document-content", &format!("{auto}<office:body><office:text>{body}</office:text></office:body>"));
    let mut package = Writer::new();
    package.add("mimetype", b"application/vnd.oasis.opendocument.text", Compression::Stored).expect("mime");
    package.add("content.xml", body.as_bytes(), Compression::Deflated).expect("body");
    for &(path, bytes) in parts {
        package.add(path, bytes, Compression::Deflated).expect("embedded part");
    }
    package.finish().expect("ODT fixture")
}
pub(super) fn part(file: &[u8], name: &str) -> String {
    let mut archive = Archive::open(file, Limits::new(1024, 16 << 20)).expect("read archive");
    String::from_utf8(archive.read(name, 4 << 20).expect("read part").expect("part exists")).expect("UTF-8 text")
}
pub(super) fn roundtrip(file: &str, doc: &Document) -> Document {
    io::open_bytes(file, &io::save_bytes(file, doc).expect("write")).expect("reopen")
}

#[test]
fn spreadsheet_survives_odf_export_but_docx_displays_its_preview() {
    let content = xml("document-content", "<office:body><office:spreadsheet><table:table table:name='Supplies'/></office:spreadsheet></office:body>");
    let body = "<text:p>Inventory <draw:frame svg:height='28mm' svg:width='84mm'><draw:object xlink:href='./Stock'/><draw:image xlink:href='./ObjectReplacements/Stock'/></draw:frame></text:p>";
    let file = fixture(body, "", &[("Stock/content.xml", content.as_bytes()), ("ObjectReplacements/Stock", b"VCLMTF test preview")]);
    let doc = io::open_bytes("stock.odt", &file).expect("embedded sheet");
    let images = |doc: &Document| {
        doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).filter(|o| matches!(o, InlineObject::Image { .. })).count()
    };
    assert_eq!(images(&doc), 1);
    let saved = io::save_bytes("stock.odt", &doc).expect("ODT");
    let main = part(&saved, "content.xml");
    let target = main
        .split("xlink:href=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .map(|s| s.trim_start_matches("./"))
        .find(|s| s.starts_with("Object ") && !s.contains('/'))
        .expect("embedded object reference");
    assert!(part(&saved, &format!("{target}/content.xml")).contains("office:spreadsheet"));
    let saved = io::save_bytes("stock.docx", &doc).expect("DOCX");
    let main = part(&saved, "word/document.xml");
    assert!(main.contains("<w:drawing>") && !main.contains("odf-object"));
    assert_eq!(images(&io::open_bytes("stock.docx", &saved).expect("drawing")), 1);
}
