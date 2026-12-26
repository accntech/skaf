//! OOXML field boundaries, nested page references and cached TOC content.
use skaf_docs_docx::{Flavor, read, write};
use skaf_docs_model::{Document, InlineObject, Paragraph, Path, StoryRef, para::OBJ};
use skaf_docs_opc::{PackageOut, RelsOut};
use skaf_docs_xml::Writer;

fn open(body: &str) -> Document {
    const DOC: &str = "word/document.xml";
    let mut package = PackageOut::default();
    let mut root = RelsOut::default();
    root.add("officeDocument", DOC, false);
    package.rels("", &root);
    package.xml_part(
        DOC,
        Flavor::Document.main_content_type(),
        format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#)
            .into_bytes(),
    );
    read(&package.finish().unwrap()).unwrap()
}

fn marker(kind: &str) -> String {
    format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#)
}

fn field_start(code: &str) -> String {
    let mut xml = Writer::new();
    xml.open("w:r", &[]);
    xml.empty("w:fldChar", &[("w:fldCharType", "begin"), ("w:fldLock", "1")]);
    xml.close();
    xml.open("w:r", &[]);
    xml.tag("w:instrText").attr("xml:space", "preserve").text(code);
    xml.close();
    xml.raw(&marker("separate"));
    xml.finish()
}

fn field(code: &str, visible: &str) -> String {
    field_start(code) + visible + &marker("end")
}

fn simple_field(code: &str, visible: &str) -> String {
    let mut xml = Writer::new();
    xml.open("w:fldSimple", &[("w:instr", code), ("w:fldLock", "1")]);
    xml.raw(visible);
    xml.close();
    xml.finish()
}

fn run(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

fn paragraph(contents: &str, style: &str, section: bool) -> String {
    let props = if style.is_empty() && !section {
        String::new()
    } else {
        let named = if style.is_empty() { String::new() } else { format!(r#"<w:pStyle w:val="{style}"/>"#) };
        format!("<w:pPr>{named}{}</w:pPr>", if section { "<w:sectPr/>" } else { "" })
    };
    format!("<w:p>{props}{contents}</w:p>")
}

fn entry() -> String {
    let number = simple_field("PAGEREF Heading", &run("13"));
    format!(r#"<w:hyperlink w:anchor="Heading"><w:r><w:rPr><w:b/><w:i/></w:rPr><w:t>Terms</w:t></w:r><w:r><w:tab/></w:r>{number}</w:hyperlink>"#,)
}

fn reopened(doc: &Document) -> Document {
    read(&write(doc).unwrap()).unwrap()
}

fn check_page_ref(p: &Paragraph, code: &str, value: &str) {
    assert!(p.objects.iter().any(|object| matches!(object, InlineObject::Field { instr, result, .. } if instr == code && result == value)));
}

#[test]
fn unstyled_toc_keeps_range_nested_field_and_formatting_through_two_edited_saves() {
    let code = r#"TOC \o "1-2" \h"#;
    for split in [false, true] {
        let toc = if split {
            paragraph(&(field_start(code) + &entry()), "", false) + &paragraph(&(run("Schedule") + &marker("end")), "", false)
        } else {
            paragraph(&field(code, &entry()), "", false)
        };
        let mut doc = open(&(paragraph(&run("Preamble"), "", false) + &toc + &paragraph(&run("Appendix"), "", false)));
        for cycle in 0..3 {
            let fields = doc.field_ranges(StoryRef::Body);
            assert_eq!(fields.len(), 1);
            let toc = &fields[0];
            assert_eq!((toc.instr.as_str(), toc.locked, toc.start.off), (code, true, 0));
            assert_eq!(toc.start.path, Path::top(1));
            assert_eq!(toc.end.path, Path::top(1 + usize::from(split)));
            let p = doc.body[1].as_para().unwrap();
            assert_eq!(p.plain_text(), "Terms\t13");
            let chr = p.props_of_char(OBJ.len_utf8());
            assert_eq!((chr.bold, chr.italic, chr.link.as_deref()), (Some(true), Some(true), Some("#Heading")));
            check_page_ref(p, "PAGEREF Heading", "13");
            assert_eq!(doc.body.last().unwrap().as_para().unwrap().plain_text(), "Appendix");
            if cycle < 2 {
                let first = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
                first.insert_text(0, "Amended ", &Default::default()).unwrap();
                doc = reopened(&doc);
            }
        }
    }
}

#[test]
fn styled_heading_does_not_expand_partial_custom_or_short_ranges() {
    let header = paragraph(&run("Index"), "TOCHeading", false);
    let outside = paragraph(&run("Other item"), "TOC1", false);
    for (style, before, after, extra) in
        [("TOC1", "Label. ", "", ""), ("TOC1", "", " after.", ""), ("TOC1", "", "", outside.as_str()), ("HouseContents", "", "", "")]
    {
        let row = run(before) + &field("TOC", &run("Terms")) + &run(after);
        let body = format!("{header}{}{extra}{}", paragraph(&row, style, false), paragraph(&run("Document"), "", false));
        let mut doc = open(&body);
        let text = doc.plain_text(StoryRef::Body);
        for cycle in 0..3 {
            let fields = doc.field_ranges(StoryRef::Body);
            assert_eq!(fields.len(), 1);
            let range = &fields[0];
            assert_eq!((&range.start.path, &range.end.path), (&Path::top(1), &Path::top(1)));
            assert_eq!(range.start.off, before.len());
            assert_eq!(range.end.off, before.len() + OBJ.len_utf8() + "Terms".len());
            assert_eq!(doc.plain_text(StoryRef::Body), text);
            if cycle < 2 {
                doc = reopened(&doc);
            }
        }
    }
}

#[test]
fn simple_lowercase_toc_and_multiple_tocs_keep_their_own_ranges() {
    let contents = simple_field("toc \\h", &entry()) + &run("Between") + &field(r#"TOC \o "1-1""#, &run("Summary")) + &run("Closing");
    let mut doc = open(&paragraph(&contents, "", false));
    for cycle in 0..3 {
        let ranges = doc.field_ranges(StoryRef::Body);
        assert_eq!(ranges.iter().map(|r| (r.instr.as_str(), r.locked)).collect::<Vec<_>>(), [("toc \\h", true), (r#"TOC \o "1-1""#, true)]);
        assert!(ranges[0].end.off < ranges[1].start.off);
        assert_eq!(doc.plain_text(StoryRef::Body), "Terms\t13BetweenSummaryClosing");
        if cycle < 2 {
            doc = reopened(&doc);
        }
    }
}

#[test]
fn toc_in_table_cell_does_not_capture_the_next_cell() {
    let inside = paragraph(&field("TOC", &entry()), "", false);
    let outside = paragraph(&run("Adjacent cell"), "", false);
    let mut doc = open(&format!("<w:tbl><w:tr><w:tc>{inside}</w:tc><w:tc>{outside}</w:tc></w:tr></w:tbl>"));
    for cycle in 0..3 {
        let range = doc.field_ranges(StoryRef::Body);
        assert_eq!(range.len(), 1);
        assert_eq!(range[0].start.path, Path(vec![0, 0, 0, 0]));
        assert_eq!(range[0].end.path, range[0].start.path);
        let other = doc.para(StoryRef::Body, &Path(vec![0, 0, 1, 0])).unwrap();
        assert_eq!(other.plain_text(), "Adjacent cell");
        if cycle < 2 {
            doc = reopened(&doc);
        }
    }
}

#[test]
fn missing_end_and_excessive_nesting_stay_bounded_and_save_balanced() {
    for (opens, closes) in [(1, 0), (40, 40)] {
        let inside = field_start("TOC").repeat(opens) + &run("Retained content") + &marker("end").repeat(closes);
        let doc = reopened(&open(&paragraph(&inside, "", false)));
        assert!(!doc.has_unbalanced_field_ranges());
        assert_eq!(doc.plain_text(StoryRef::Body), "Retained content");
        assert!(doc.field_ranges(StoryRef::Body).len() <= 32);
    }
}

#[test]
fn section_break_keeps_an_explicit_range_and_toc_prefix_is_not_a_toc() {
    let body = paragraph(&run("Index"), "TOCHeading", false)
        + &paragraph(&field("TOC", &run("Terms")), "TOC1", true)
        + &paragraph(&field("TOC_OTHER", &run("Different field")), "", false);
    let doc = open(&body);
    for current in [&doc, &reopened(&doc)] {
        let ranges = current.field_ranges(StoryRef::Body);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].start.path, Path::top(1));
        assert!(current.body[1].as_para().unwrap().section.is_some());
        check_page_ref(current.body[2].as_para().unwrap(), "TOC_OTHER", "Different field");
    }
}

fn text_with_links(p: &Paragraph) -> impl Iterator<Item = (char, Option<&str>)> {
    p.text.char_indices().filter(|(_, ch)| *ch != OBJ).map(|(i, ch)| (ch, p.props_of_char(i).link.as_deref()))
}

#[test]
fn hyperlink_field_entries_read_as_linked_text_with_their_page_field() {
    let entry = |name: &str, label: &str, page: &str| {
        let display = run(label) + "<w:r><w:tab/></w:r>" + &field(&format!(r#"PAGEREF {name} \h"#), &run(page));
        field(&format!(r#"HYPERLINK  \l "{name}""#), &display)
    };
    let row = |contents: &str| {
        format!(r#"<w:p><w:pPr><w:pStyle w:val="TOC1"/><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="9400"/></w:tabs></w:pPr>{contents}</w:p>"#)
    };
    let body = row(&(field_start(r#"TOC \o \z \u \h"#) + &entry("Topic", "Terms", "4")))
        + &row(&(entry("Schedule", "Time plan", "8") + &marker("end")))
        + &paragraph(&run("After"), "", false);
    let doc = open(&body);
    for current in [&doc, &reopened(&doc)] {
        for (index, anchor, text, page) in [(0, "Topic", "Terms", "4"), (1, "Schedule", "Time plan", "8")] {
            let p = current.body[index].as_para().unwrap();
            let link = format!("#{anchor}");
            assert_eq!(p.plain_text(), format!("{text}\t{page}"));
            let expected = format!("{text}\t").chars().map(|ch| (ch, Some(link.as_str()))).collect::<Vec<_>>();
            assert_eq!(text_with_links(p).collect::<Vec<_>>(), expected);
            assert!(p.objects.iter().all(|object| !matches!(object, InlineObject::Field { instr, .. } if instr.starts_with("HYPERLINK"))));
            check_page_ref(p, &format!(r#"PAGEREF {anchor} \h"#), page);
        }
        assert_eq!(current.field_ranges(StoryRef::Body).len(), 1);
        assert_eq!(current.body[2].as_para().unwrap().plain_text(), "After");
    }
}

#[test]
fn hyperlink_field_targets_follow_the_field_code() {
    let examples = [
        (false, r#"HYPERLINK "https://example.org/a" \l "section""#, Some("https://example.org/a#section")),
        (false, r#"hyperlink \o "Hint here" \t "_blank" "https://example.org/""#, Some("https://example.org/")),
        (false, r#"HYPERLINK "x \* Upper""#, Some("x * Upper")),
        (false, r#"HYPERLINK "C:\\Work\\Sample file.docx""#, Some(r"C:\Work\Sample file.docx")),
        (true, r#"HYPERLINK \l "Target" \m"#, Some("#Target")),
        (true, "HYPERLINK https://example.org/b", Some("https://example.org/b")),
        (false, "HYPERLINK", None),
        (false, r#"HYPERLINKS "https://example.org/""#, None),
    ];
    for (simple, code, target) in examples {
        let visible = run("Open");
        let contents = if simple { simple_field(code, &visible) } else { field(code, &visible) };
        let doc = open(&paragraph(&contents, "", false));
        let p = doc.body[0].as_para().unwrap();
        assert_eq!(p.plain_text(), "Open");
        if let Some(link) = target {
            assert_eq!(text_with_links(p).collect::<Vec<_>>(), "Open".chars().map(|ch| (ch, Some(link))).collect::<Vec<_>>());
        } else {
            assert!(matches!(p.objects.as_slice(), [InlineObject::Field { result, .. }] if result == "Open"));
        }
    }
}
