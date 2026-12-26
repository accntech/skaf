//! Content controls remain correctly placed when the writer handles many markers.
use skaf_docs_docx::{read, write};
use skaf_docs_model::{CharProps, ContentControl, ControlKind, Document, InlineObject, Paragraph, StoryRef, para_block};
use std::time::{Duration, Instant};

fn open(paragraph: &mut Paragraph, kind: ControlKind) {
    paragraph.push_object(InlineObject::ControlStart { control: Box::new(ContentControl::new(kind)) }, &CharProps::default());
}

fn close(paragraph: &mut Paragraph) {
    paragraph.push_object(InlineObject::ControlEnd, &CharProps::default());
}

fn repeated_forms(count: usize, multiline: bool) -> Document {
    let mut document = Document::new();
    document.body.clear();
    for _ in 0..count {
        let mut start = Paragraph::new();
        if !multiline {
            start.push_text("value: ", &CharProps::default());
        }
        open(&mut start, ControlKind::RichText);
        if multiline {
            document.body.push(para_block(std::mem::take(&mut start)));
            start.push_text("value", &CharProps::default());
        }
        close(&mut start);
        document.body.push(para_block(start));
    }
    document
}

fn sample(document: &Document, repeat: usize) -> Duration {
    let start = Instant::now();
    for _ in 0..repeat {
        std::hint::black_box(write(document).expect("save controls"));
    }
    start.elapsed()
}

fn expect_linear(multiline: bool) {
    const SCALE: usize = 4;
    let small = repeated_forms(8_000, multiline);
    let large = repeated_forms(8_000 * SCALE, multiline);
    sample(&small, 1);
    sample(&large, 1);
    let (mut fastest_small, mut fastest_large) = (Duration::MAX, Duration::MAX);
    for trial in 0..5 {
        if trial % 2 == 0 {
            fastest_small = fastest_small.min(sample(&small, SCALE));
            fastest_large = fastest_large.min(sample(&large, 1));
        } else {
            fastest_large = fastest_large.min(sample(&large, 1));
            fastest_small = fastest_small.min(sample(&small, SCALE));
        }
    }
    let per_document = fastest_small.as_secs_f64() / SCALE as f64;
    let ratio = fastest_large.as_secs_f64() / per_document.max(f64::EPSILON);
    eprintln!("{per_document:.4}s for the smaller document and {fastest_large:?} for the larger one ({ratio:.2}x)");
    assert!(ratio < 8., "four times the controls increased the time by {ratio:.2}x");
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews timing")]
fn a_document_with_many_inline_content_controls_saves_in_linear_time() {
    expect_linear(false);
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews timing")]
fn a_document_with_many_block_content_controls_saves_in_linear_time() {
    expect_linear(true);
}

#[test]
fn the_controls_are_written_where_they_were() {
    for block in [false, true] {
        let reopened = read(&write(&repeated_forms(50, block)).unwrap()).unwrap();
        let list = reopened.control_ranges(StoryRef::Body);
        assert_eq!(list.len(), 50);
        assert!(list.iter().all(|range| (range.start.path != range.end.path, range.control.block) == (block, block)));
    }
}

fn pinned_document() -> Document {
    let mut document = repeated_forms(1, true);
    let mut line = Paragraph::new();
    let fmt = CharProps::default();
    for (outside, inside, kind) in
        [("before ", "inside a", ControlKind::Text { multi_line: false }), (" between ", "inside b", ControlKind::RichText)]
    {
        line.push_text(outside, &fmt);
        open(&mut line, kind);
        line.push_text(inside, &fmt);
        close(&mut line);
    }
    line.push_text(" after", &fmt);
    let mut last = Paragraph::with_text("in the block", fmt);
    close(&mut last);
    document.body[1] = para_block(last);
    document.body.insert(0, para_block(line));
    document
}

fn run(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn control(properties: &str, text: &str) -> String {
    format!("<w:sdt><w:sdtPr>{properties}</w:sdtPr><w:sdtContent>{text}</w:sdtContent></w:sdt>")
}

#[test]
fn the_document_body_is_written_as_it_was() {
    let bytes = write(&pinned_document()).unwrap();
    let xml = super::border_lines::part(&bytes, "word/document.xml");
    let expected = format!(
        "<w:p>{}{}{}{}{}</w:p>{}{}",
        run("before "),
        control("<w:text/>", &run("inside a")),
        run(" between "),
        control("", &run("inside b")),
        run(" after"),
        control("", &format!("<w:p></w:p><w:p>{}</w:p>", run("in the block"))),
        concat!(
            "<w:sectPr>",
            r#"<w:type w:val="nextPage"/><w:pgSz w:w="12240" w:h="15840"/>"#,
            r#"<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>"#,
            r#"<w:cols w:space="720" w:num="1"/></w:sectPr>"#
        ),
    );
    assert_eq!(xml.split_once("<w:body>").unwrap().1.split_once("</w:body>").unwrap().0, expected);
    let archive = skaf_docs_archive::Archive::open(&bytes, skaf_docs_archive::Limits::new(128, 16 << 20)).unwrap();
    let members: Vec<_> = archive.names().collect();
    let expected_members = [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/_rels/document.xml.rels",
        "word/styles.xml",
        "word/settings.xml",
        "word/theme/theme1.xml",
        "word/fontTable.xml",
        "docProps/core.xml",
        "docProps/app.xml",
    ];
    assert_eq!(members, expected_members);
}
