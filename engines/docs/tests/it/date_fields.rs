//! Date field updates must work on producer-supplied XML and binary files.
//! Generate fixtures without using the editor's export pipeline.
use skaf_docs_engine::{
    cmd::{insert::format_date_in, references::refresh_date_fields},
    io::open_bytes,
};
use skaf_docs_model::{Document, InlineObject, StoryRef};
use std::io::{Cursor, Write};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn runs(code: &str, saved: &str, locked: bool) -> String {
    let lock = u8::from(locked);
    format!(
        r#"<w:r><w:fldChar w:fldCharType="begin" w:fldLock="{lock}"/></w:r>
        <w:r><w:instrText xml:space="preserve"> {code} </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
        <w:r><w:t>{saved}</w:t></w:r>
        <w:r><w:fldChar w:fldCharType="end"/></w:r>"#
    )
}

fn package(content: &str, locale: Option<&str>, header: Option<&str>) -> Document {
    let mut archive = skaf_docs_archive::Writer::new();
    let mut part = |path: &str, source: String| archive.add(path, source.as_bytes(), skaf_docs_archive::Compression::Deflated).unwrap();
    let relation = |kind: &str, file: &str| format!(r#"<Relationship Id="{kind}" Target="{file}" Type="{R}/{kind}"/>"#);
    let links = |items: &str| format!(r#"<Relationships xmlns="{REL}">{items}</Relationships>"#);
    part("_rels/.rels", links(&relation("officeDocument", "word/document.xml")));
    let mut related = String::new();
    if let Some(lang) = locale {
        related.push_str(&relation("styles", "styles.xml"));
        part(
            "word/styles.xml",
            format!(
                r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="{lang}"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#
            ),
        );
    }
    let section = if let Some(text) = header {
        related.push_str(&relation("header", "header2.xml"));
        part("word/header2.xml", format!(r#"<w:hdr xmlns:w="{W}"><w:p>{text}</w:p></w:hdr>"#));
        r#"<w:sectPr><w:headerReference r:id="header" w:type="default"/></w:sectPr>"#
    } else {
        ""
    };
    if !related.is_empty() {
        part("word/_rels/document.xml.rels", links(&related));
    }
    part("word/document.xml", format!(r#"<w:document xmlns:r="{R}" xmlns:w="{W}"><w:body><w:p>{content}</w:p>{section}</w:body></w:document>"#));
    open_bytes("calendar.docx", &archive.finish().unwrap()).unwrap()
}

fn values(doc: &Document, story: StoryRef) -> Vec<(&str, &str)> {
    let mut found = Vec::new();
    for path in doc.para_paths(story) {
        for obj in &doc.para(story, &path).unwrap().objects {
            if let InlineObject::Field { instr, result, .. } = obj {
                found.push((instr.as_str(), result.as_str()));
            }
        }
    }
    found
}

// Sampling on both sides of the import keeps the test valid across a
// clock tick or a date change.
fn check(lang: Option<&str>, cases: &[(&str, &str)]) {
    let now = || cases.iter().map(|(_, pattern)| format_date_in(pattern, lang)).collect::<Vec<_>>();
    let body = cases.iter().map(|(code, _)| runs(code, "expired", false)).collect::<Vec<_>>().join("</w:p><w:p>");
    let early = now();
    let imported = package(&body, lang, None);
    let bytes = skaf_docs_docx::write(&imported).unwrap();
    let mut restored = open_bytes("saved.docx", &bytes).unwrap();
    refresh_date_fields(&mut restored);
    let late = now();
    for doc in [&imported, &restored] {
        let results = values(doc, StoryRef::Body);
        assert_eq!(results.len(), cases.len());
        for (n, (code, value)) in results.into_iter().enumerate() {
            assert_eq!(code, cases[n].0);
            assert!(value == early[n] || value == late[n], "{lang:?} {code} returned {value}");
            if lang == Some("pt-BR") {
                assert_eq!(value.matches(" de ").count(), 2);
                assert!(!value.contains(['\'', '"']) && !value.contains("October"));
            }
        }
    }
}

#[test]
fn current_date_and_time_use_the_requested_patterns() {
    check(None, &[(r#"DATE \@ "yyyy-MM-dd""#, "yyyy-MM-dd"), (r#"TIME \@ "dddd, d MMMM yyyy""#, "dddd, d MMMM yyyy")]);
}

#[test]
fn omitted_patterns_use_the_default_clock_and_calendar() {
    check(None, &[("TIME", "h:mm am/pm"), ("DATE", "M/d/yyyy")]);
}

#[test]
fn protected_results_stay_fixed() {
    let code = r#"DATE \@ "yyyy-MM-dd""#;
    let input = package(&runs(code, "1998-04-07", true), None, None);
    assert_eq!(values(&input, StoryRef::Body), [(code, "1998-04-07")]);
}

#[test]
fn file_history_and_metadata_are_not_live_clocks() {
    let codes = [(r#"CREATEDATE \@ "yyyy""#, "1997"), (r#"SAVEDATE \@ "yyyy""#, "1998"), (r#"PRINTDATE \@ "yyyy""#, "1999"), ("AUTHOR", "Robin")];
    let body = codes.iter().map(|(code, result)| runs(code, result, false)).collect::<String>();
    assert_eq!(values(&package(&body, None, None), StoryRef::Body), codes);
}

#[test]
fn updates_include_the_header_story() {
    let code = r#"DATE \@ "yyyy-MM-dd""#;
    let first = format_date_in("yyyy-MM-dd", None);
    let doc = package("", None, Some(&runs(code, "stale", false)));
    let part = doc.last_section.headers.default.unwrap();
    let result = values(&doc, StoryRef::part(part));
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].0, code);
    assert!([first, format_date_in("yyyy-MM-dd", None)].iter().any(|s| s == result[0].1));
}

#[test]
fn regional_german_default_and_custom_date_patterns() {
    for locale in ["de-AT", "de-CH", "de-DE"] {
        check(Some(locale), &[("DATE", "dd.MM.yyyy"), (r#"DATE \@ "dddd, d. MMMM yyyy""#, "dddd, d. MMMM yyyy")]);
    }
}

#[test]
fn time_with_german_weekday_and_month() {
    check(Some("de-DE"), &[(r#"TIME \@ "dddd, d. MMMM yyyy 'um' HH:mm""#, "dddd, d. MMMM yyyy 'um' HH:mm")]);
}

#[test]
fn portuguese_literals_in_repeated_time_fields() {
    check(Some("pt-BR"), &[(r#"TIME \@ "d' de 'MMMM' de 'yyyy""#, "d' de 'MMMM' de 'yyyy"); 2]);
}

fn word97(wide: bool) -> Vec<u8> {
    let text = b"\x13DATE \\@ \"yyyy\"\x14 1996\x15\r";
    let mut main = vec![0u8; 2048];
    let mut offset = main.len() as u32;
    if wide {
        main.extend(text.iter().flat_map(|&byte| u16::from(byte).to_le_bytes()));
    } else {
        main.extend_from_slice(text);
        offset = (offset * 2) | (1 << 30);
    }
    let size = text.len() as u32;
    let mut clx = vec![2];
    // One piece spans the whole story.
    clx.extend([16u32, 0, size].into_iter().flat_map(u32::to_le_bytes));
    clx.extend([0, 0]);
    clx.extend(offset.to_le_bytes());
    clx.extend([0, 0]);
    for (at, value) in [(0, 0xa5ecu16), (2, 193), (10, 4096), (12, 191), (32, 14), (62, 22), (152, 93)] {
        main[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let mut table = vec![0; 32];
    let pair = 154 + 8 * 33;
    for (at, value) in [(64, main.len() as u32), (76, size), (pair, table.len() as u32), (pair + 4, clx.len() as u32)] {
        main[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    table.extend(clx);
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::<u8>::new())).unwrap();
    for (name, data) in [("0Table", table), ("WordDocument", main)] {
        file.create_stream(name).unwrap().write_all(&data).unwrap();
    }
    file.into_inner().into_inner()
}

#[test]
fn binary_field_refresh_is_independent_of_extension_and_piece_encoding() {
    for wide in [true, false] {
        let source = word97(wide);
        let year = format_date_in("yyyy", None);
        for name in ["form.dot", "memo.doc", "wrong.docx"] {
            let file = open_bytes(name, &source).unwrap();
            let actual = values(&file, StoryRef::Body);
            assert_eq!(actual.len(), 1);
            assert!(actual[0].1 == year || actual[0].1 == format_date_in("yyyy", None), "{name}: {actual:?}");
        }
    }
}
