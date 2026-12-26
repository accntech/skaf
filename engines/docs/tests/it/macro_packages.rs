//! Packaging checks for the four Word OOXML extensions and opaque VBA data.
use std::collections::BTreeMap;

use skaf_docs_archive::{Archive, Compression, Limits, Writer};
use skaf_docs_engine::io::{open_bytes, save_bytes};
use skaf_docs_model::{Document, StoryRef};

const TYPES: &str = "[Content_Types].xml";
const MAIN: &str = "word/document.xml";
const MAIN_RELS: &str = "word/_rels/document.xml.rels";
const PROJECT: &str = "word/vbaProject.bin";
const PROJECT_RELS: &str = "word/_rels/vbaProject.bin.rels";
const DATA: &str = "word/vbaData.xml";
const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>"#;
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const DOTX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml";
const DOCM: &str = "application/vnd.ms-word.document.macroEnabled.main+xml";
const DOTM: &str = "application/vnd.ms-word.template.macroEnabledTemplate.main+xml";
const PROJECT_TYPE: &str = "application/vnd.ms-office.vbaProject";
const DATA_TYPE: &str = "application/vnd.ms-word.vbaData+xml";
const PROJECT_REL: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
const DATA_REL: &str = "http://schemas.microsoft.com/office/2006/relationships/wordVbaData";
const MAIN_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const CONTENT_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const SOURCE_TEXT: &str = "Quarterly report";
const DATA_XML: &str = r#"<wne:vbaSuppData xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml"><wne:mcds/></wne:vbaSuppData>"#;

#[derive(Clone)]
struct Package(BTreeMap<String, Vec<u8>>);

impl Package {
    fn unpack(bytes: &[u8]) -> Self {
        let mut archive = Archive::open(bytes, Limits::new(2048, 32 << 20)).unwrap();
        let keys: Vec<_> = archive.names().map(|name| name.into_owned()).collect();
        Self(
            keys.into_iter()
                .map(|key| {
                    let bytes = archive.read(&key, 8 << 20).unwrap().unwrap();
                    (key, bytes)
                })
                .collect(),
        )
    }

    fn pack(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        for (name, bytes) in &self.0 {
            writer.add(name, bytes, Compression::Deflated).unwrap();
        }
        writer.finish().unwrap()
    }

    fn write(&mut self, name: &str, content: impl Into<Vec<u8>>) {
        self.0.insert(name.into(), content.into());
    }

    fn get(&self, name: &str) -> &[u8] {
        self.0[name].as_slice()
    }

    fn text(&self, name: &str) -> &str {
        std::str::from_utf8(self.get(name)).unwrap()
    }

    fn add_xml(&mut self, name: &str, end: &str, elements: &str) {
        let source = self.text(name);
        let body = source.strip_suffix(end).unwrap();
        self.write(name, format!("{body}{elements}{end}"));
    }

    fn content_type(&self, name: &str) -> Option<&str> {
        let xml = self.text(TYPES);
        let path = format!("/{name}");
        for element in tags(xml, "Override") {
            if attr(element, "PartName") == Some(&path) {
                return attr(element, "ContentType");
            }
        }
        let extension = name.rsplit_once('.')?.1;
        tags(xml, "Default").find(|element| attr(element, "Extension") == Some(extension)).and_then(|element| attr(element, "ContentType"))
    }

    fn has_link(&self, part: &str, kind: &str, target: &str) -> bool {
        tags(self.text(part), "Relationship").any(|element| attr(element, "Type") == Some(kind) && attr(element, "Target") == Some(target))
    }

    fn open(&self, extension: &str) -> Document {
        open_bytes(extension, &self.pack()).unwrap()
    }

    fn check_links(&self) {
        for (name, _) in self.0.iter().filter(|(name, _)| name.ends_with(".rels")) {
            let base = name.rsplit_once("_rels/").unwrap().0;
            for element in tags(self.text(name), "Relationship") {
                if attr(element, "TargetMode") == Some("External") {
                    continue;
                }
                let target = attr(element, "Target").unwrap();
                assert!(!target.split('/').next().unwrap().contains(':'), "{name}: {target} must be a package reference");
                let mut components = Vec::new();
                if !target.starts_with('/') {
                    components.extend(base.split('/').filter(|segment| !segment.is_empty()));
                }
                for segment in target.split('/') {
                    match segment {
                        ".." => assert!(components.pop().is_some(), "invalid relative target in {name}"),
                        "" | "." => {}
                        value => components.push(value),
                    }
                }
                assert!(self.0.contains_key(&components.join("/")), "{name} refers to absent part {target}");
            }
        }
        for name in self.0.keys().filter(|name| !name.ends_with(".rels") && name.as_str() != TYPES) {
            assert!(self.content_type(name).is_some(), "{name} lacks a content type");
        }
    }
}

fn tags<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    xml.split('<').skip(1).filter_map(move |fragment| {
        let attrs = fragment.strip_prefix(name)?;
        attrs.starts_with(char::is_whitespace).then(|| attrs.split('>').next().unwrap())
    })
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let (_, value) = tag.split_once(&format!(" {name}=\""))?;
    Some(value.split_once('"')?.0)
}

fn relationship(id: &str, kind: &str, target: &str) -> String {
    format!(r#"<Relationship Target="{target}" Id="{id}" Type="{kind}"/>"#)
}

fn relationships(elements: &str) -> String {
    format!(r#"{XML}<Relationships xmlns="{RELS_NS}">{elements}</Relationships>"#)
}

fn entry_type(part: &str, kind: &str) -> String {
    format!(r#"<Override ContentType="{kind}" PartName="/{part}"/>"#)
}

fn export(file: &str, document: &Document) -> Package {
    Package::unpack(&save_bytes(file, document).unwrap())
}

fn project_bytes() -> Vec<u8> {
    let mut data = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    data.extend((0..4096u16).map(|index| (index ^ (index >> 5)) as u8));
    data
}

fn macro_fixture(kind: &str) -> Package {
    let mut file = Package(BTreeMap::new());
    let overrides = [(MAIN, kind), (DATA, DATA_TYPE)].map(|(part, kind)| entry_type(part, kind)).concat();
    file.write(TYPES, format!(
        r#"{XML}<Types xmlns="{CONTENT_NS}"><Default Extension="bin" ContentType="{PROJECT_TYPE}"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{overrides}</Types>"#
    ));
    file.write("_rels/.rels", relationships(&relationship("root", MAIN_REL, MAIN)));
    file.write(
        MAIN,
        format!(r#"{XML}<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:r><w:t>{SOURCE_TEXT}</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#),
    );
    file.write(MAIN_RELS, relationships(&relationship("macros", PROJECT_REL, "vbaProject.bin")));
    file.write(PROJECT, project_bytes());
    file.write(PROJECT_RELS, relationships(&relationship("support", DATA_REL, "vbaData.xml")));
    file.write(DATA, format!("{XML}{DATA_XML}"));
    file
}

fn check_payload(file: &Package, expected: &[u8]) {
    assert_eq!(file.get(PROJECT), project_bytes());
    assert_eq!(file.get(DATA), expected);
    assert_eq!(file.content_type(PROJECT), Some(PROJECT_TYPE));
    assert_eq!(file.content_type(DATA), Some(DATA_TYPE));
    assert!(file.has_link(MAIN_RELS, PROJECT_REL, "vbaProject.bin"));
    assert!(file.has_link(PROJECT_RELS, DATA_REL, "vbaData.xml"));
}

fn check_no_macros(file: &Package) {
    assert!(file.0.keys().all(|part| !part.to_ascii_lowercase().contains("vba")));
    assert!(!file.text(TYPES).contains("vba"));
    assert!(!file.text(MAIN_RELS).contains("vbaProject"));
    file.check_links();
}

#[test]
fn file_extensions_select_the_ooxml_main_content_type() {
    let document = Document::from_text("Blank format comparison");
    for (name, expected) in [("paper.docx", DOCX), ("blank.dotm", DOTM), ("report.DOCM", DOCM), ("blank.dotx", DOTX), ("report.docm", DOCM)] {
        let output = export(name, &document);
        assert_eq!(output.content_type(MAIN), Some(expected));
        check_no_macros(&output);
    }
}

#[test]
fn each_macro_format_keeps_project_and_support_bytes_on_repeated_saves() {
    for (name, kind) in [("edition.dotm", DOTM), ("edition.docm", DOCM)] {
        let mut file = macro_fixture(kind);
        let support = file.get(DATA).to_vec();
        for _ in 0..2 {
            let document = file.open(name);
            assert_eq!(document.plain_text(StoryRef::Body), SOURCE_TEXT);
            file = export(name, &document);
            assert_eq!(file.content_type(MAIN), Some(kind));
            check_payload(&file, &support);
            file.check_links();
        }
    }
}

#[test]
fn macro_free_saves_clear_metadata_without_modifying_the_open_project() {
    let fixture = macro_fixture(DOCM);
    let document = fixture.open("input.docm");
    for (name, kind) in [("result.dotx", DOTX), ("result.docx", DOCX)] {
        let output = export(name, &document);
        assert_eq!(output.content_type(MAIN), Some(kind));
        check_no_macros(&output);
    }
    let macro_save = export("kept.docm", &document);
    check_payload(&macro_save, fixture.get(DATA));
}

#[test]
fn invalid_or_missing_macro_parts_leave_the_main_document_readable() {
    let fixture = macro_fixture(DOCM);
    let mut cases = Vec::new();
    for (part, replacement) in [(PROJECT, None), (PROJECT, Some(&[][..])), (DATA, None), (DATA, Some(&b"<unfinished"[..]))] {
        let mut file = fixture.clone();
        if let Some(bytes) = replacement {
            file.write(part, bytes);
        } else {
            file.0.remove(part);
        }
        cases.push(file);
    }
    let targets = ["../../outside-package.bin", "document.xml", "_rels/document.xml.rels"];
    for target in targets {
        let mut file = fixture.clone();
        file.write(MAIN_RELS, relationships(&relationship("odd", PROJECT_REL, target)));
        cases.push(file);
    }
    let mut external = fixture.clone();
    external.write(
        MAIN_RELS,
        relationships(&format!(
            r#"<Relationship Type="{PROJECT_REL}" Id="remote" TargetMode="External" Target="https://example.invalid/opaque.bin"/>"#
        )),
    );
    cases.push(external);
    let mut duplicate = fixture.clone();
    duplicate.add_xml(MAIN_RELS, "</Relationships>", &relationship("copy", PROJECT_REL, "vbaProject.bin"));
    duplicate.write(PROJECT_RELS, relationships(&relationship("cycle", DATA_REL, "vbaProject.bin")));
    cases.push(duplicate);

    for (case, input) in cases.iter().enumerate() {
        let source = input.open("input.docm");
        assert_eq!(source.plain_text(StoryRef::Body), SOURCE_TEXT, "case {case}");
        for name in ["fixed.docx", "fixed.docm", "fixed.dotm"] {
            let saved = export(name, &source);
            saved.check_links();
            assert_eq!(saved.open(name).plain_text(StoryRef::Body), SOURCE_TEXT);
            if name.ends_with(".docx") {
                check_no_macros(&saved);
            } else if let Some(binary) = saved.0.get(PROJECT) {
                assert!(!binary.is_empty(), "case {case}");
            }
        }
    }
}

fn as_utf16(xml: &str, big_endian: bool) -> Vec<u8> {
    let byte_order_mark = if big_endian { 0xfeff_u16.to_be_bytes() } else { 0xfeff_u16.to_le_bytes() };
    let declared = xml.replacen("UTF-8", "UTF-16", 1);
    let mut bytes = Vec::from(byte_order_mark);
    for unit in declared.encode_utf16() {
        bytes.extend(if big_endian { unit.to_be_bytes() } else { unit.to_le_bytes() });
    }
    bytes
}

#[test]
fn support_data_survives_as_bytes_even_when_it_is_not_parseable_xml() {
    let fixture = macro_fixture(DOCM);
    let variants = [as_utf16(fixture.text(DATA), false), b"<unfinished>".to_vec(), b"<one><two></one></two>".to_vec(), vec![0, 251, 19, 0]];
    for bytes in variants {
        let mut source = fixture.clone();
        source.write(DATA, bytes.clone());
        let output = export("fixed.docm", &source.open("input.docm"));
        check_payload(&output, &bytes);
        output.check_links();
    }
}

#[test]
fn the_project_is_saved_even_when_support_is_missing_or_relationships_are_unreadable() {
    let fixture = macro_fixture(DOCM);
    let mut no_data = fixture.clone();
    no_data.0.remove(DATA);
    let output = export("fixed.docm", &no_data.open("input.docm"));
    assert_eq!(output.get(PROJECT), project_bytes());
    assert!(!output.0.contains_key(DATA));
    assert!(!output.0.contains_key(PROJECT_RELS));
    output.check_links();

    for bytes in [b"<Relationships +++ \0".to_vec(), vec![0xff, 0xfe, 0, 0xd8, b'/'], Vec::new()] {
        let mut source = fixture.clone();
        source.write(PROJECT_RELS, bytes);
        let output = export("fixed.docm", &source.open("input.docm"));
        assert_eq!(output.get(PROJECT), project_bytes());
        output.check_links();
    }
}

#[test]
fn both_utf16_byte_orders_resolve_project_relationships() {
    let fixture = macro_fixture(DOCM);
    for big_endian in [false, true] {
        let mut source = fixture.clone();
        source.write(PROJECT_RELS, as_utf16(fixture.text(PROJECT_RELS), big_endian));
        let output = export("fixed.docm", &source.open("input.docm"));
        check_payload(&output, fixture.get(DATA));
        output.check_links();
    }
}

fn signature_links() -> impl Iterator<Item = (String, String, String)> {
    ["2006", "2014", "2020/07"].into_iter().zip(["", "Agile", "V3"]).map(|(scope, variant)| {
        let label = format!("vbaProjectSignature{variant}");
        (
            format!("http://schemas.microsoft.com/office/{scope}/relationships/{label}"),
            format!("{label}.bin"),
            format!("application/vnd.ms-office.{label}"),
        )
    })
}

fn signed_fixture(kind: &str) -> Package {
    let mut fixture = macro_fixture(kind);
    for (index, (kind, name, content_type)) in signature_links().enumerate() {
        let part = format!("word/{name}");
        fixture.write(&part, vec![10, 31, 12, index as u8, 255]);
        fixture.add_xml(TYPES, "</Types>", &entry_type(&part, &content_type));
        fixture.add_xml(PROJECT_RELS, "</Relationships>", &relationship(&format!("signature{index}"), &kind, &name));
    }
    fixture
}

#[test]
fn signature_parts_follow_the_project_across_formats_and_two_generations() {
    for (name, kind) in [("signed.docm", DOCM), ("signed.dotm", DOTM)] {
        let original = signed_fixture(kind);
        let mut previous = original.clone();
        for _ in 0..2 {
            previous = export(name, &previous.open(name));
            check_payload(&previous, original.get(DATA));
            assert_eq!(previous.content_type(MAIN), Some(kind));
            for (relation, leaf_name, content_type) in signature_links() {
                let part = format!("word/{leaf_name}");
                assert_eq!(previous.get(&part), original.get(&part));
                assert_eq!(previous.content_type(&part), Some(content_type.as_str()));
                assert!(previous.has_link(PROJECT_RELS, &relation, &leaf_name));
            }
            previous.check_links();
        }

        let document = original.open(name);
        for target in ["cleared.docx", "cleared.dotx"] {
            check_no_macros(&export(target, &document));
        }
    }
}

#[test]
fn related_part_limits_and_reserved_names_protect_the_generated_package() {
    let name = "crowded.docm";
    let fixture = macro_fixture(DOCM);
    let control = export(name, &fixture.open(name));
    let mut input = fixture;
    let reserved = ["styles.xml", "document.xml", "_rels/document.xml.rels", "../docProps/core.xml"];
    let mut links = relationship("aliases", "urn:fixture:alias", "vbaData.xml");
    for (index, target) in reserved.iter().enumerate() {
        links.push_str(&relationship(&format!("reserved_{index}"), "urn:fixture:reserved", target));
    }
    for index in 0..300 {
        let leaf = format!("addition{index}.bin");
        input.write(&format!("word/{leaf}"), vec![index as u8; 3]);
        links.push_str(&relationship(&format!("addition_{index}"), "urn:fixture:related", &leaf));
    }
    input.add_xml(PROJECT_RELS, "</Relationships>", &links);
    let result = export(name, &input.open(name));
    result.check_links();
    for target in reserved {
        let relationships = tags(result.text(PROJECT_RELS), "Relationship");
        assert!(relationships.into_iter().all(|node| attr(node, "Target") != Some(target)));
    }
    assert_eq!(result.get("word/styles.xml"), control.get("word/styles.xml"));
    assert!(result.has_link(PROJECT_RELS, DATA_REL, "vbaData.xml"));
    assert!(result.has_link(PROJECT_RELS, "urn:fixture:alias", "vbaData.xml"));
    assert_eq!(result.0.keys().filter(|name| name.as_str() == DATA).count(), 1);
    assert!((1..=64).contains(&result.0.keys().filter(|name| name.starts_with("word/addition")).count()));
}

#[test]
fn package_targets_match_stored_part_names_ignoring_case() {
    for (name, kind) in [("parts.dotm", DOTM), ("parts.docm", DOCM)] {
        let mut fixture = signed_fixture(kind);
        let (sig_link, leaf, sig_type) = signature_links().next().unwrap();
        let elements = relationship("data", DATA_REL, "/WORD/vbaData.xml") + &relationship("signature", &sig_link, &format!("../WORD/{leaf}"));
        fixture.write(PROJECT_RELS, relationships(&elements));
        let result = export(name, &fixture.open(name));
        check_payload(&result, fixture.get(DATA));
        let signature_part = format!("word/{leaf}");
        assert_eq!(result.get(&signature_part), fixture.get(&signature_part));
        assert_eq!(result.content_type(&signature_part), Some(sig_type.as_str()));
        assert!(result.has_link(PROJECT_RELS, &sig_link, &leaf));
        result.check_links();
    }
}

#[test]
fn a_colon_in_a_signature_filename_is_written_as_a_relative_reference() {
    let (sig_link, leaf, sig_type) = signature_links().next().unwrap();
    let mut fixture = signed_fixture(DOCM);
    let signature = fixture.0.remove(&format!("word/{leaf}")).unwrap();
    let with_colon = "word/approval:legacy.bin";
    fixture.write(with_colon, signature.clone());
    fixture.add_xml(TYPES, "</Types>", &entry_type(with_colon, &sig_type));
    let elements = relationship("data", DATA_REL, "vbaData.xml") + &relationship("signature", &sig_link, &format!("/{with_colon}"));
    fixture.write(PROJECT_RELS, relationships(&elements));
    for _ in 0..2 {
        fixture = export("signed.docm", &fixture.open("signed.docm"));
        assert_eq!(fixture.get(with_colon), signature);
        assert!(fixture.has_link(PROJECT_RELS, &sig_link, "./approval:legacy.bin"));
        assert!(fixture.has_link(PROJECT_RELS, DATA_REL, "vbaData.xml"));
        fixture.check_links();
    }
}
