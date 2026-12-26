//! Bounds and recovery behavior for malformed Word documents.
use proptest::{prelude::*, sample::Index};
use skaf_docs_archive::{Compression, Writer};
use skaf_docs_docx::{DocxError, read, write};
use skaf_docs_model::{Block, Document, StoryRef, Table};
use std::{
    fmt::Write as _,
    sync::Arc,
    time::{Duration, Instant},
};

const MAIN: &str = "word/document.xml";
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn wrap(body: &str) -> String {
    format!(r#"<w:document xmlns:w="{W}" xmlns:r="{RELS}"><w:body>{body}</w:body></w:document>"#)
}
fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}
fn rels(items: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut xml = skaf_docs_xml::Writer::new();
    xml.open("Relationships", &[("xmlns", "http://schemas.openxmlformats.org/package/2006/relationships")]);
    for &(id, role, path) in items {
        xml.tag("Relationship").attr("Type", format_args!("{RELS}/{role}")).attr("Id", id).attr("Target", path).empty();
    }
    xml.close();
    xml.into_bytes()
}
fn archive(files: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<[u8]>)>) -> Vec<u8> {
    let mut result = Writer::new();
    for (name, data) in files {
        result.add(name.as_ref(), data.as_ref(), Compression::Deflated).unwrap();
    }
    result.finish().unwrap()
}
fn body_package(xml: &[u8]) -> Vec<u8> {
    archive([(MAIN, xml), ("_rels/.rels", rels(&[("main", "officeDocument", MAIN)]).as_slice())])
}
fn text(document: &Document) -> String {
    document.plain_text(StoryRef::Body)
}
fn good_table() -> Vec<u8> {
    let mut document = Document::from_text("Start of inventory\nStock list\nClosing remarks");
    document.body.insert(2, Arc::new(Block::Grid(Table::new(3, 2, 140.))));
    write(&document).expect("control package")
}

#[test]
fn random_bytes_and_empty_input() {
    assert!(matches!(read(b""), Err(DocxError::Zip(_))));
    for bytes in [b"PK\x03\x04no-entries".as_slice(), &[0; 4096]] {
        assert!(read(bytes).is_err());
    }
    let mut seed = 0x6d09_31e5_a7b5_c9d1_u64;
    let random: Vec<u8> = (0..10_000)
        .map(|_| {
            seed = seed.rotate_left(27).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            (seed >> 41) as u8
        })
        .collect();
    assert!(read(&random).is_err());
}

#[test]
fn incomplete_and_changed_packages_terminate_without_panics() {
    let mut package = good_table();
    let baseline = text(&read(&package).unwrap());
    // Also include the entire end-of-central-directory record byte by byte.
    for len in (0..package.len()).step_by(31).chain(package.len().saturating_sub(22)..package.len()) {
        drop(read(&package[..len]));
    }
    // Invert one byte at a time in the same buffer. Restore it before the next probe.
    for index in (0..package.len()).step_by(47) {
        package[index] ^= u8::MAX;
        drop(read(&package));
        package[index] ^= u8::MAX;
    }
    assert_eq!(text(&read(&package).unwrap()), baseline);
}

#[test]
fn missing_or_wrong_main_part() {
    let index = rels(&[("main", "officeDocument", MAIN)]);
    let absent = archive([("_rels/.rels", index.as_slice()), ("word/notes.xml", b"<n/>")]);
    assert!(matches!(read(&absent), Err(DocxError::MissingPart(_))));
    assert!(matches!(read(&body_package(b"<unrelated/>")), Err(DocxError::NotWord(_))));
    let _ = read(&body_package(br#"<w:document xmlns:w="http://example.invalid"><unfinished"#));
    assert!(read(&body_package(b"\xff\xfe<\0w\0:\0")).is_err());
    let no_index = archive([(MAIN, wrap(&paragraph("Recovered without an index")))]);
    assert_eq!(text(&read(&no_index).unwrap()), "Recovered without an index");
}

#[test]
fn a_malformed_main_part_is_an_error_not_a_truncated_document() {
    for invalid in [
        paragraph("First") + &paragraph("Minutes < reviewed") + &paragraph("Later"),
        paragraph("Item A") + "<w:p><w:r><w:t>Item B</w:t></w:r>" + &paragraph("Item C"),
        "<w:p><w:r><w:t>Front</w:t></w:p></w:r>".to_owned() + &paragraph("Tail"),
    ] {
        assert!(matches!(read(&body_package(wrap(&invalid).as_bytes())), Err(DocxError::Xml(_))), "{invalid}");
    }
    let complete = wrap(&(paragraph("Minutes &lt; reviewed") + &paragraph("Later")));
    assert_eq!(text(&read(&body_package(complete.as_bytes())).unwrap()), "Minutes < reviewed\nLater");
}

#[test]
fn deep_nesting_is_rejected() {
    let too_deep = wrap(&"<w:sdt><w:sdtContent>".repeat(5_300));
    assert!(matches!(read(&body_package(too_deep.as_bytes())), Err(DocxError::Limit(_))));
    let cell_text = "Innermost record";
    let nested = wrap(&("<w:tbl><w:tr><w:tc>".repeat(61) + &paragraph(cell_text) + &"</w:tc></w:tr></w:tbl>".repeat(61)));
    let parsed = read(&body_package(nested.as_bytes())).unwrap();
    let again = read(&write(&parsed).unwrap()).unwrap();
    for doc in [&parsed, &again] {
        let mut pending: Vec<_> = doc.body.iter().collect();
        let mut found = false;
        while let Some(block) = pending.pop() {
            match block.as_ref() {
                Block::Text(p) => found |= p.plain_text() == cell_text,
                Block::Grid(t) => pending.extend(t.rows.iter().flat_map(|r| &r.cells).flat_map(|c| &c.blocks)),
            }
        }
        assert!(found);
    }
}

#[test]
fn broken_secondary_parts_are_ignored() {
    let linked = [("look", "styles", "styles.xml"), ("lists", "numbering", "numbering.xml"), ("review", "comments", "comments.xml")];
    let main = wrap(&paragraph("Read the primary story"));
    let index = rels(&[("main", "officeDocument", MAIN)]);
    let sidecars = rels(&linked);
    let invalid = r#"<w:numbering><w:num w:numId="8"><w:abstractNumId w:val="9999"/></w:num></w:numbering>"#;
    let input = archive([
        (MAIN, main.as_bytes()),
        ("word/_rels/document.xml.rels", &sidecars),
        ("word/styles.xml", b"\xff\xfe"),
        ("word/numbering.xml", invalid.as_bytes()),
        ("word/comments.xml", b"<><><"),
        ("_rels/.rels", &index),
    ]);
    let parsed = read(&input).unwrap();
    assert_eq!(text(&parsed), "Read the primary story");
    assert_eq!(text(&read(&write(&parsed).unwrap()).unwrap()), text(&parsed));
}

fn boundary(kind: &str) -> String {
    format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#)
}

#[test]
fn many_fields_and_huge_attribute_values() {
    let mut line = String::from("<w:p>") + &boundary("begin").repeat(241);
    write!(line, r#"<w:r><w:rPr><w:rFonts w:ascii="{}"/></w:rPr><w:t>Q</w:t></w:r></w:p>"#, "UnusualFamily".repeat(8_793)).unwrap();
    line.push_str(&paragraph("The following paragraph survives"));
    assert!(text(&read(&body_package(wrap(&line).as_bytes())).unwrap()).contains("The following paragraph survives"));
}

#[test]
#[cfg_attr(coverage, ignore = "coverage changes decoder timing")]
fn millions_of_attributes_on_one_paragraph_are_capped() {
    let mut dense = String::with_capacity(30_000_000);
    dense.push_str("<w:p");
    for field in 0..2_000_000 {
        write!(dense, " x{field}=''").unwrap();
    }
    dense.push_str("><w:r><w:t>surviving text</w:t></w:r></w:p>");
    let bytes = body_package(wrap(&dense).as_bytes());
    let timer = Instant::now();
    match read(&bytes) {
        Err(DocxError::Limit(_)) => {}
        Ok(doc) => assert_eq!(text(&doc), "surviving text"),
        Err(other) => panic!("expected bounded import or an explicit limit, got {other}"),
    }
    assert!(timer.elapsed() < Duration::from_secs(10));
}

fn bibliography(data: &[u8]) -> Vec<u8> {
    let index = rels(&[("main", "officeDocument", MAIN), ("bib", "customXml", "customXml/item1.xml")]);
    let main = wrap(&paragraph("Sources"));
    archive([("_rels/.rels", index.as_slice()), (MAIN, main.as_bytes()), ("customXml/item1.xml", data)])
}
fn bibliography_xml(items: &str) -> String {
    format!(r#"<b:Sources xmlns:b="http://schemas.openxmlformats.org/officeDocument/2006/bibliography" StyleName="Chicago">{items}</b:Sources>"#)
}

#[test]
fn malformed_or_hostile_bibliography_never_panics() {
    let fragments = [
        "",
        "<incomplete",
        "<b:Source/>",
        "<b:Source><b:Author><b:NameList><b:Person/></b:NameList></b:Author></b:Source>",
        "<b:Source><b:Tag/><b:SourceType/><b:Author><b:NameList><b:Person><b:Last>;;;,,,</b:Last><b:First/></b:Person></b:NameList></b:Author></b:Source>",
        concat!(
            "<b:Source><b:Author><b:Editor><b:NameList><b:Person><b:Last>Larsen</b:Last></b:Person></b:NameList></b:Editor></b:Author>",
            "<b:Edition>3rd</b:Edition><b:Issue>79</b:Issue><b:Month>13</b:Month><b:Day>42</b:Day>",
            "<b:YearAccessed>2024</b:YearAccessed><b:MonthAccessed>02</b:MonthAccessed><b:DayAccessed>31</b:DayAccessed>",
            "<b:StandardNumber>DOI:10.17/x</b:StandardNumber></b:Source>"
        ),
        "<b:Source><b:Tag>tag-77</b:Tag><b:Editor><b:Source/></b:Editor><b:Accessed>////??</b:Accessed></b:Source>",
    ];
    let mut cases: Vec<_> = fragments.into_iter().map(|s| bibliography_xml(s).into_bytes()).collect();
    cases.extend([b"<other/>".to_vec(), b"\xff\xfe<\0b\0:\0".to_vec()]);
    for xml in cases {
        if let Ok(document) = read(&bibliography(&xml)) {
            assert_eq!(text(&document), "Sources");
            let _ = write(&document);
        }
    }
}

#[test]
#[cfg_attr(coverage, ignore = "coverage changes decoder timing")]
fn hostile_bibliography_source_count_is_capped() {
    let mut items = String::with_capacity(7_000_000);
    for entry in 0..60_400 {
        write!(items, "<b:Source><b:Tag>entry-{entry}</b:Tag><b:Title>Record {entry}</b:Title></b:Source>").unwrap();
        items.push_str("<b:Source><b:Title>Reference with no tag</b:Title></b:Source>");
    }
    let bytes = bibliography(bibliography_xml(&items).as_bytes());
    let timer = Instant::now();
    let document = read(&bytes).unwrap();
    assert_eq!(document.sources.len(), 10_000);
    assert_eq!(document.sources.iter().filter(|s| s.tag.is_empty()).count(), 1);
    assert_eq!(document.settings.bib_style.as_deref(), Some("Chicago"));
    assert_eq!(text(&document), "Sources");
    assert!(timer.elapsed() < Duration::from_secs(30));
}

fn mutation_seed() -> Vec<u8> {
    let linked = r#"<w:hyperlink w:anchor="heading"><w:r><w:t>Follow heading</w:t></w:r></w:hyperlink>"#;
    let field =
        boundary("begin") + "<w:r><w:instrText>NUMPAGES</w:instrText></w:r>" + &boundary("separate") + "<w:r><w:t>4</w:t></w:r>" + &boundary("end");
    let line = format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:bookmarkStart w:id="8" w:name="heading"/><w:r><w:rPr><w:b/><w:sz w:val="22"/></w:rPr><w:t>Chapter</w:t></w:r>{linked}{field}<w:bookmarkEnd w:id="8"/></w:p>"#
    );
    let table = r#"<w:tbl><w:tblPr><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid><w:gridCol w:w="600"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#;
    let section = r#"<w:sectPr><w:pgSz w:h="15000" w:w="11000"/><w:cols w:num="3"/></w:sectPr>"#;
    wrap(&(line + table + section)).into_bytes()
}

const INSERTIONS: &[&str] = &[
    "<w:p>",
    "</w:p>",
    "<w:tr>",
    "<w:tbl>",
    "</w:tc>",
    "<w:tc>",
    "<w:sectPr/>",
    "<w:r><w:fldChar w:fldCharType='separate'/></w:r>",
    "<w:r><w:fldChar w:fldCharType='begin'/></w:r>",
    "<w:r><w:fldChar w:fldCharType='end'/></w:r>",
    "<w:r><w:fldChar w:fldCharType='begin'/><w:instrText>ADDIN ZOTERO_ITEM []</w:instrText><w:fldChar w:fldCharType='separate'/></w:r>",
    "<w:br w:type='page'/>",
    "<w:sz w:val='-12345678901'/>",
    "<w:gridSpan w:val='0'/>",
    "&lt;",
    "&#x0000;",
    "&#65535;",
    "<![CDATA[custom text]]>",
    "\u{fffc}",
    "<w:footnoteReference w:id='7'/>",
    "<w:drawing><wp:inline/></w:drawing>",
    "<mc:AlternateContent><mc:Choice Requires='not-known'/></mc:AlternateContent>",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn mutated_document_xml_never_panics(changes in proptest::collection::vec((any::<Index>(), 0usize..4, any::<u8>(), any::<Index>()), 0..12)) {
        let mut draft = mutation_seed();
        for (place, change, byte, item) in changes {
            let position = place.index(draft.len() + 1);
            match change {
                0 if position < draft.len() => draft[position] = byte,
                1 => draft.truncate(position),
                2 => {
                    let fragment = INSERTIONS[item.index(INSERTIONS.len())].bytes();
                    draft.splice(position..position, fragment);
                }
                3 if position < draft.len() => { draft.remove(position); }
                _ => {}
            }
        }
        if let Ok(document) = read(&body_package(&draft)) {
            let package = write(&document).expect("accepted result writes");
            read(&package).expect("accepted result reopens");
        }
    }

    #[test]
    fn random_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = read(&data);
        let _ = read(&[b"PK\x03\x04".as_slice(), &data].concat());
    }
}

fn standard_parts() -> [Vec<u8>; 2] {
    use std::io::{Cursor, Read};
    let archive = skaf_docs_docx::encrypt_standard_for_tests(&good_table(), "fixture only", 128).unwrap();
    let mut file = cfb::CompoundFile::open(Cursor::new(archive)).unwrap();
    ["/EncryptionInfo", "/EncryptedPackage"].map(|path| {
        let mut result = Vec::new();
        file.open_stream(path).unwrap().read_to_end(&mut result).unwrap();
        result
    })
}

fn envelope(parts: &[Vec<u8>; 2]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    for (path, data) in ["/EncryptionInfo", "/EncryptedPackage"].into_iter().zip(parts) {
        let mut stream = file.create_stream(path).unwrap();
        stream.write_all(data).unwrap();
    }
    file.flush().unwrap();
    file.into_inner().into_inner()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn mutated_standard_encryption_never_panics(edits in proptest::collection::vec((any::<bool>(), any::<Index>(), any::<u8>(), 0usize..3), 1..8)) {
        let mut files = standard_parts();
        for (in_payload, location, byte, operation) in edits {
            let part = &mut files[usize::from(in_payload)];
            let point = location.index(part.len() + 1);
            match operation {
                0 if point < part.len() => part[point] = byte,
                1 => part.truncate(point),
                2 => { part.splice(point..point, std::iter::repeat_n(byte, usize::from(byte % 9))); }
                _ => {}
            }
        }
        let package = envelope(&files);
        let _ = skaf_docs_docx::decrypt(&package, Some("fixture only"));
        let _ = skaf_docs_docx::read_with_password(&package, Some("fixture only"));
        prop_assert!(read(&package).is_err());
    }
}

#[test]
fn long_header_reference_chain_is_cut_off() {
    const LINK: &str = r#"<w:sectPr><w:headerReference r:id="continue" w:type="default"/></w:sectPr>"#;
    let main = wrap(&(paragraph("Main body") + LINK));
    let mut parts = vec![
        ("_rels/.rels".to_owned(), rels(&[("main", "officeDocument", MAIN)])),
        (MAIN.to_owned(), main.into_bytes()),
        ("word/_rels/document.xml.rels".to_owned(), rels(&[("continue", "header", "header0.xml")])),
    ];
    for index in 0..63 {
        let next = format!("header{}.xml", index + 1);
        let body = format!(r#"<w:hdr xmlns:w="{W}" xmlns:r="{RELS}"><w:p><w:pPr>{LINK}</w:pPr><w:r><w:t>header-{index}</w:t></w:r></w:p></w:hdr>"#);
        parts.push((format!("word/header{index}.xml"), body.into_bytes()));
        parts.push((format!("word/_rels/header{index}.xml.rels"), rels(&[("continue", "header", &next)])));
    }
    let output = read(&archive(parts)).unwrap();
    assert!((1..=8).contains(&output.parts.len()));
    assert_eq!(text(&output), "Main body");
    let id = output.last_section.headers.default.unwrap();
    assert_eq!(output.parts[&id].blocks[0].as_para().unwrap().plain_text(), "header-0");
}

#[test]
fn a_repeating_difat_is_refused_before_cfb_opens_it() {
    let original = skaf_docs_model::cfb_guard::repeating_difat_sample();
    let detected = skaf_docs_docx::is_encrypted(&original);
    let trouble = skaf_docs_docx::decrypt(&original, None).unwrap_err();
    assert!(!detected);
    assert!(trouble.to_string().contains("FAT sectors in a file of"));
}

#[test]
fn comments_with_non_numeric_ids_open_in_linear_time() {
    let mut comments = format!(r#"<w:comments xmlns:w="{W}">"#);
    const TOTAL: usize = 49_000;
    for number in 0..TOTAL {
        write!(comments, r#"<w:comment w:id="note-{number}" w:author="Archivist"><w:p/></w:comment>"#).unwrap();
    }
    comments.push_str("</w:comments>");
    let index = rels(&[("main", "officeDocument", MAIN)]);
    let side = rels(&[("review", "comments", "comments.xml")]);
    let main = wrap(&paragraph("Archive"));
    let file = archive([
        (MAIN, main.as_bytes()),
        ("word/comments.xml", comments.as_bytes()),
        ("word/_rels/document.xml.rels", side.as_slice()),
        ("_rels/.rels", index.as_slice()),
    ]);
    let parsed = read(&file).unwrap();
    let ids: std::collections::HashSet<_> = parsed.comments.keys().collect();
    assert_eq!((parsed.comments.len(), ids.len()), (TOTAL, TOTAL));
    assert!(parsed.comments.values().all(|comment| comment.author == "Archivist"));
}
