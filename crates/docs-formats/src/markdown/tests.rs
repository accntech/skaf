#![allow(clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn source_lines_use_ast_positions_for_duplicate_and_escaped_headings() {
    let source = "# Same\n\n\\# Same\n\n# Same\n";
    let (doc, lines) = import_on_with_lines(source, &SectionProps::default()).unwrap();
    assert_eq!(doc.body.len(), 3);
    assert_eq!(lines, [0, 2, 4]);
}

#[test]
fn trailing_paragraph_after_a_table_points_to_the_end() -> Result<(), String> {
    let source = "| Col1 | Col2 |\n|---|---|\n| Val1 | Val2 |\n";
    let (document, lines) = import_on_with_lines(source, &SectionProps::default())?;
    assert_eq!(document.body.len(), 2);
    assert_eq!(lines, [0, source.lines().count()]);
    Ok(())
}

#[test]
fn excessive_unmatched_delimiters_keep_their_text_and_later_links() {
    let first = format!("User text \u{e000}md0\u{e002} {}", "![".repeat(4000));
    let source = format!("{first}\n\n[Docs](https://example.com)");
    let (flow, lines) = super::reader::read(&source, true);
    let [crate::model::FBlock::Paragraph(literal), crate::model::FBlock::Paragraph(link)] = flow.blocks.as_slice() else {
        panic!("expected two paragraphs");
    };
    assert_eq!(literal.text(), first);
    assert_eq!(lines, [0, 2]);
    assert!(matches!(&link.inlines[0], crate::model::Inline::Text(_, fmt) if fmt.link.as_deref() == Some("https://example.com")));
}

#[test]
fn an_empty_inline_anchor_survives_a_save() {
    use crate::model::{FBlock, Inline};
    let doc = import("Before <A class=test id='part&amp;details'></a> after.").unwrap();
    let saved = export(&doc).unwrap();
    let flow = parse(&saved);
    let FBlock::Paragraph(para) = &flow.blocks[0] else {
        panic!("expected paragraph");
    };
    assert_eq!(para.text(), "Before  after.");
    assert!(para.inlines.iter().any(|item| matches!(item, Inline::Anchor(name) if name == "part&details")));
}

#[test]
fn adjacent_emphasis_and_inline_code_keep_their_boundaries() {
    use crate::model::{FBlock, Flow, Fmt, Inline, Para};
    let mut para = Para::default();
    para.push_text("term.", &Fmt { bold: true, ..Fmt::default() });
    para.push_text("next", &Fmt { italic: true, ..Fmt::default() });
    para.push_text(" ", &Fmt::default());
    para.push_text("a\r\n# b", &Fmt { code: true, ..Fmt::default() });
    let markdown = super::writer::write(&Flow { blocks: vec![FBlock::paragraph(para)], ..Flow::default() });
    let flow = parse(&markdown);
    let [FBlock::Paragraph(para)] = flow.blocks.as_slice() else {
        panic!("expected paragraph");
    };
    assert_eq!(para.text(), "term.next a # b");
    assert!(matches!(&para.inlines[0], Inline::Text(text, fmt) if text == "term." && fmt.bold && !fmt.italic));
    assert!(matches!(&para.inlines[1], Inline::Text(text, fmt) if text == "next" && fmt.italic && !fmt.bold));
    assert!(matches!(&para.inlines[3], Inline::Text(text, fmt) if text == "a # b" && fmt.code));
}
