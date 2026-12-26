//! Exercise add-in fields with a synthetic citation, two reference paragraphs,
//! fragmented preferences and opaque user-defined metadata.
use super::border_lines::{WORD, part};
use skaf_docs_docx::{Flavor, read, write};
use skaf_docs_model::{Document, InlineObject, Path, StoryRef};
use skaf_docs_opc::{PackageOut, RelsOut};
use skaf_docs_xml::Writer;

const MAIN: &str = "word/document.xml";
const CUSTOM: &str = "docProps/custom.xml";
const CITE: &str = r#"ADDIN ZOTERO_ITEM CSL_CITATION {"citationID":"case-a","citationItems":[{"id":4,"uris":["https://example.org/refs/4"]}],"properties":{"formattedCitation":"(Lin, 2023)"}}"#;
const LIST: &str = r#"ADDIN ZOTERO_BIBL {"uncited":[],"omitted":[],"custom":[]} CSL_BIBLIOGRAPHY"#;
const OPEN: &str = "<w:r><w:fldChar w:fldCharType='begin'/></w:r>";
const RESULT: &str = "<w:r><w:fldChar w:fldCharType='separate'/></w:r>";
const CLOSE: &str = "<w:r><w:fldChar w:fldCharType='end'/></w:r>";

fn load(content: &str, properties: &[(&str, &str, Option<&str>)]) -> Document {
    let mut pkg = PackageOut::default();
    let mut links = RelsOut::default();
    links.add("officeDocument", MAIN, false);
    links.add("custom-properties", CUSTOM, false);
    pkg.rels("", &links);
    let body = format!("<w:document xmlns:w='{WORD}'><w:body>{content}</w:body></w:document>");
    pkg.xml_part(MAIN, Flavor::Document.main_content_type(), body.into_bytes());
    let mut xml = Writer::document();
    xml.open(
        "c:Properties",
        &[
            ("xmlns:c", "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"),
            ("xmlns:v", "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"),
        ],
    );
    for (i, (name, value, target)) in properties.iter().enumerate() {
        xml.tag("c:property")
            .attr("name", name)
            .attr("pid", i + 2)
            .attr("fmtid", "{D5CDD505-2E9C-101B-9397-08002B2CF9AE}")
            .attr_opt("linkTarget", *target)
            .open();
        xml.raw(value);
        xml.close();
    }
    xml.close();
    pkg.xml_part(CUSTOM, "application/vnd.openxmlformats-officedocument.custom-properties+xml", xml.into_bytes());
    read(&pkg.finish().unwrap()).unwrap()
}
fn code(text: &str) -> String {
    let mut w = Writer::new();
    w.open("w:r", &[]);
    w.tag("w:instrText").attr("xml:space", "preserve").text(text);
    w.close();
    String::from_utf8(w.into_bytes()).unwrap()
}
fn sample() -> Document {
    let split = CITE.find("citationItems").unwrap();
    let (prefix, suffix) = CITE.split_at(split);
    let content = format!(
        "<w:p><w:r><w:t>See </w:t></w:r>{OPEN}{}{}{RESULT}
      <w:r><w:t>(Lin, </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>2023</w:t></w:r><w:r><w:t>)</w:t></w:r>{CLOSE}
      <w:r><w:t>. Page </w:t></w:r>{OPEN}{}{RESULT}<w:r><w:t>1</w:t></w:r>{CLOSE}</w:p>
      <w:p>{OPEN}{}{RESULT}<w:r><w:t>Lin (2023). </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>Example</w:t></w:r></w:p>
      <w:p><w:r><w:t>Diaz (2022). Another source.</w:t></w:r>{CLOSE}</w:p>
      <w:p><w:r><w:t>Next section</w:t></w:r></w:p>",
        code(&format!(" {prefix}")),
        code(&format!("{suffix} ")),
        code(" PAGE "),
        code(LIST)
    );
    load(
        &content,
        &[
            ("ZOTERO_PREF_1", "<v:lpwstr>&lt;data&gt;&lt;session id='AB'/&gt;</v:lpwstr>", None),
            ("ZOTERO_PREF_2", "<v:lpwstr>&lt;style id='APA'/&gt;&lt;/data&gt;</v:lpwstr>", None),
            ("Pages", "<v:i4>12</v:i4>", None),
            ("Tags", "<v:vector size='2' baseType='lpwstr'><v:lpwstr>a</v:lpwstr><v:lpwstr>b &amp; c</v:lpwstr></v:vector>", None),
        ],
    )
}

fn check(doc: &Document) {
    let expected = ["See (Lin, 2023). Page 1", "Lin (2023). Example", "Diaz (2022). Another source.", "Next section"];
    for (i, text) in expected.iter().enumerate() {
        let p = doc.para(StoryRef::Body, &Path::top(i)).unwrap();
        assert_eq!(&p.plain_text(), text);
    }
    for (i, needle, italic) in [(0, "2023", true), (0, "Lin", false), (1, "Example", true)] {
        let line = doc.body[i].as_para().unwrap();
        assert_eq!(line.props_of_char(line.text.find(needle).unwrap()).italic == Some(true), italic);
    }
    let ranges = doc.field_ranges(StoryRef::Body);
    assert!(!doc.has_unbalanced_field_ranges());
    assert_eq!(ranges.len(), 2);
    assert_eq!(ranges[0].instr, CITE);
    assert_eq!(ranges[0].start.path, Path::top(0));
    assert_eq!(ranges[0].end.path, Path::top(0));
    assert_eq!(ranges[1].instr, LIST);
    assert_eq!((&ranges[1].start.path, ranges[1].start.off), (&Path::top(1), 0));
    assert_eq!(ranges[1].end.path, Path::top(2));
    assert!(doc.body[0].as_para().unwrap().objects.iter().any(|obj| matches!(obj,InlineObject::Field{instr,..} if instr=="PAGE")));
    let keys = doc.custom_props.iter().map(|value| value.name.as_str()).collect::<Vec<_>>();
    assert_eq!(keys, ["ZOTERO_PREF_1", "ZOTERO_PREF_2", "Pages", "Tags"]);
    assert_eq!(doc.custom_prop("ZOTERO_PREF_1"), Some("<data><session id='AB'/>"));
    assert_eq!(doc.custom_prop("zotero_pref_2"), Some("<style id='APA'/></data>"));
    assert_eq!(doc.custom_prop("Pages"), Some("12"));
    assert_eq!(doc.custom_props[2].kind, "i4");
    assert_eq!(doc.custom_props[3].kind, "raw");
    assert!(doc.custom_props[3].value.contains("b &amp; c"));
}

fn markers(data: &[u8], kind: &str) -> usize {
    part(data, MAIN).matches(&format!("w:fldCharType=\"{kind}\"")).count()
}

#[test]
fn zotero_fields_and_prefs_are_read() {
    check(&sample());
}

#[test]
fn zotero_fields_and_prefs_round_trip() {
    let mut doc = sample();
    let expected = doc.custom_props.clone();
    for _ in 0..2 {
        let data = write(&doc).unwrap();
        for kind in ["begin", "separate", "end"] {
            assert_eq!(markers(&data, kind), 3)
        }
        doc = read(&data).unwrap();
        check(&doc);
        assert_eq!(doc.custom_props, expected);
    }
}

#[test]
fn custom_property_bookmark_links_survive_saves_and_value_edits() {
    let body = [("Name", "Ada"), ("Letter", "Ω")]
        .into_iter()
        .enumerate()
        .map(|(i, (name, value))| {
            format!("<w:p><w:bookmarkStart w:name='{name}' w:id='{i}'/><w:r><w:t>{value}</w:t></w:r><w:bookmarkEnd w:id='{i}'/></w:p>")
        })
        .collect::<String>();
    let mut doc = load(
        &body,
        &[
            ("Linked", "<v:lpwstr>Ada</v:lpwstr>", Some("Name")),
            ("Raw", "<v:vector baseType='lpwstr' size='1'><v:lpwstr>Ω</v:lpwstr></v:vector>", Some("Letter")),
            ("Unlinked", "<v:i4>17</v:i4>", None),
        ],
    );
    for text in ["Ada", "Revised"] {
        doc.set_custom_prop("linked", text);
        let snapshot = doc.custom_props.clone();
        for _ in 0..2 {
            let data = write(&doc).unwrap();
            let xml = part(&data, CUSTOM);
            assert_eq!(xml.matches("linkTarget=").count(), 2);
            for target in ["Name", "Letter"] {
                assert!(xml.contains(&format!("linkTarget=\"{target}\"")))
            }
            doc = read(&data).unwrap();
            assert_eq!(doc.custom_props, snapshot);
            assert_eq!(doc.custom_prop("Linked"), Some(text));
        }
    }
}

#[test]
fn unterminated_and_resultless_addin_fields() {
    let xml = format!(
        "<w:p>{OPEN}{}{CLOSE}<w:r><w:t>x</w:t></w:r></w:p><w:p>{OPEN}{}{RESULT}<w:r><w:t>partial</w:t></w:r></w:p>",
        code(" ADDIN EMPTY "),
        code(LIST)
    );
    let doc = load(&xml, &[]);
    assert!(doc.has_unbalanced_field_ranges());
    let ranges = doc.field_ranges(StoryRef::Body);
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].instr, "ADDIN EMPTY");
    assert_eq!(doc.body[0].as_para().unwrap().plain_text(), "x");
    let data = write(&doc).unwrap();
    assert_eq!(markers(&data, "begin"), markers(&data, "end"));
    let again = read(&data).unwrap();
    assert!(!again.has_unbalanced_field_ranges());
    assert_eq!(again.body[1].as_para().unwrap().plain_text(), "partial");
}

fn insert(doc: &mut Document, line: usize, offset: usize, item: InlineObject) {
    doc.para_mut(StoryRef::Body, &Path::top(line)).unwrap().insert_object(offset, item, &Default::default()).unwrap();
}
fn begin(locked: bool) -> InlineObject {
    InlineObject::FieldStart { instr: "ADDIN ZOTERO_ITEM {}".into(), locked, dirty: false }
}

#[test]
fn orphan_markers_from_editing_are_dropped_on_save() {
    let mut doc = Document::from_text("First\nSecond");
    insert(&mut doc, 0, 0, InlineObject::FieldEnd);
    insert(&mut doc, 1, 1, begin(true));
    let data = write(&doc).unwrap();
    for kind in ["begin", "end"] {
        assert_eq!(markers(&data, kind), 0)
    }
    assert!(doc.has_unbalanced_field_ranges());
}

#[test]
fn programmatic_range_field_writes_as_word_field() {
    let mut doc = Document::from_text("ab");
    insert(&mut doc, 0, 2, InlineObject::FieldEnd);
    insert(&mut doc, 0, 1, begin(false));
    doc.set_custom_prop("ZOTERO_PREF_1", "<data/>");
    let reopened = read(&write(&doc).unwrap()).unwrap();
    let fields = reopened.field_ranges(StoryRef::Body);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].instr, "ADDIN ZOTERO_ITEM {}");
    assert_eq!(reopened.body[0].as_para().unwrap().plain_text(), "ab");
    assert_eq!(reopened.custom_prop("ZOTERO_PREF_1"), Some("<data/>"));
}
