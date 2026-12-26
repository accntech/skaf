use super::*;

use skaf_docs_model::{
    ListKind, Pos, SectionProps, StoryRef,
    props::{NumRef, VMerge},
};

fn open(extension: &str, bytes: &[u8]) -> Document {
    import(extension, bytes).unwrap_or_else(|| panic!("missing reader for {extension}")).unwrap()
}

fn saved(extension: &str, document: &Document) -> Vec<u8> {
    export(extension, document).unwrap_or_else(|| panic!("missing writer for {extension}")).unwrap()
}

fn round_trip(extension: &str, document: &Document) -> Document {
    open(extension, &saved(extension, document))
}

fn details<T>(result: Result<T, String>, expected: &str, path: &str) {
    match result {
        Err(error) => assert!(error.contains(expected), "{path}: {error}"),
        Ok(_) => panic!("{path} returned success"),
    }
}

#[test]
fn corrupt_rtf_reports_its_format_on_failure() {
    details(import("rtf", b"<unrelated>input</unrelated>").expect("registered RTF reader"), "RTF", "malformed RTF");
}

#[test]
fn all_shared_conversion_entry_points_report_injected_failures() {
    const PAGE: &str = "<p>Sample content</p>";
    const TEXT: &str = "Sample content";
    const RTF: &[u8] = br"{\rtf1 Sample content}";
    const MHT: &[u8] = b"MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=example\r\n\r\n--example\r\nContent-Type: text/html\r\n\r\n<p>Sample content</p>\r\n--example--\r\n";
    const FAILURE: &str = "test conversion could not build the common model";

    let doc = sample();
    let section = SectionProps::default();
    let options = crate::ExportOptions { comments: true };
    crate::with_shared_conversion_error(FAILURE, || {
        use crate::{html, latex, markdown, mht, rtf};
        let no_image = |_: &str| None;
        details(html::import(PAGE), FAILURE, "HTML");
        details(html::import_page(PAGE, &no_image), FAILURE, "HTML page");
        details(html::import_with(PAGE, &no_image), FAILURE, "HTML with loader");
        details(html::import_on(PAGE, &no_image, &section), FAILURE, "HTML with section");
        details(html::export(&doc), FAILURE, "HTML output");
        details(html::export_fragment(&doc), FAILURE, "HTML fragment");
        details(markdown::import(TEXT), FAILURE, "Markdown");
        details(markdown::import_on(TEXT, &section), FAILURE, "Markdown with section");
        details(markdown::import_on_with_lines(TEXT, &section), FAILURE, "Markdown with source lines");
        details(markdown::export(&doc), FAILURE, "Markdown output");
        details(latex::import(TEXT.as_bytes()), FAILURE, "LaTeX");
        details(latex::import_on(TEXT.as_bytes(), &section), FAILURE, "LaTeX with section");
        details(latex::export(&doc), FAILURE, "LaTeX output");
        details(rtf::import(RTF), FAILURE, "RTF");
        details(rtf::export(&doc), FAILURE, "RTF output");
        details(mht::import(MHT), FAILURE, "MHT");
        details(mht::import_on(MHT, &section), FAILURE, "MHT with section");

        for (ext, bytes) in [("mht", MHT), ("tex", TEXT.as_bytes()), ("rtf", RTF), ("md", TEXT.as_bytes()), ("html", PAGE.as_bytes())] {
            details(import(ext, bytes).unwrap(), FAILURE, ext);
            details(crate::import_on(ext, bytes, &section).unwrap(), FAILURE, ext);
        }
        for ext in ["rtf", "tex", "md", "html"] {
            details(export(ext, &doc).unwrap(), FAILURE, ext);
            details(crate::export_with(ext, &doc, &options).unwrap(), FAILURE, ext);
        }
    });

    // Inject after the section conversion to exercise each reader's second conversion.
    let after_section = |label, result| details(result, FAILURE, label);
    after_section("HTML payload", crate::with_shared_conversion_error_after(1, FAILURE, || crate::html::import_on(PAGE, &|_| None, &section)));
    after_section("Markdown payload", crate::with_shared_conversion_error_after(1, FAILURE, || crate::markdown::import_on(TEXT, &section)));
    after_section(
        "Markdown line-mapped payload",
        crate::with_shared_conversion_error_after(1, FAILURE, || crate::markdown::import_on_with_lines(TEXT, &section).map(|(doc, _)| doc)),
    );
    after_section("MHT payload", crate::with_shared_conversion_error_after(1, FAILURE, || crate::mht::import_on(MHT, &section)));
}

#[test]
fn odt_starts_with_the_mimetype_and_round_trips_rich_content() {
    check_round_trip("odt", true);
    let bundle = saved("odt", &sample());
    assert!(bundle.starts_with(b"PK"));
    assert_eq!(&bundle[30..38], b"mimetype");
    assert_eq!(skaf_docs_archive::stored_mimetype(&bundle), Some(crate::odt::TEXT_MIME.as_bytes()));

    let restored = open("odt", &bundle);
    assert_eq!(restored.media.len(), 1);
    assert_eq!((restored.core.title.as_str(), restored.core.creator.as_str()), ("Sample Title", "Ada Writer"));
}

const OFFICE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";

fn text_odf(root: &str, mime: Option<&str>, text: &str) -> String {
    let mime = mime.map(|m| format!(" office:mimetype=\"{m}\"")).unwrap_or_default();
    format!(
        r#"<office:{root} xmlns:office="{OFFICE_NS}" xmlns:text="{TEXT_NS}" office:version="1.3"{mime}><office:body><office:text><text:p>{text}</text:p></office:text></office:body></office:{root}>"#
    )
}

fn package_odf(content: &str, mime: &str) -> Vec<u8> {
    use skaf_docs_archive::Compression::Stored;
    let mut writer = skaf_docs_archive::Writer::new();
    writer.add("mimetype", mime.as_bytes(), Stored).unwrap();
    writer.add("content.xml", content.as_bytes(), Stored).unwrap();
    writer.finish().unwrap()
}

#[test]
fn three_opendocument_readers_use_fallback_page_and_forward_conversion_errors() {
    let text = "Page-size fallback";
    let content = text_odf("document-content", None, text);
    let cases = [
        ("odt", package_odf(&content, crate::odt::TEXT_MIME)),
        ("ott", package_odf(&content, crate::odt::TEMPLATE_MIME)),
        ("fodt", text_odf("document", Some(crate::odt::TEXT_MIME), text).into_bytes()),
    ];
    let section = SectionProps { page_w: 537.0, page_h: 703.0, ..SectionProps::default() };
    const FAILURE: &str = "could not resolve section for this test";
    for (extension, bytes) in cases {
        let read = || crate::import_on(extension, &bytes, &section).unwrap();
        let doc = read().unwrap();
        assert_eq!(doc.plain_text(StoryRef::Body), text, "{extension}");
        assert_eq!([doc.last_section.page_w, doc.last_section.page_h], [section.page_w, section.page_h], "{extension}");
        assert_eq!(crate::with_shared_conversion_error(FAILURE, read).unwrap_err(), FAILURE, "{extension}");
    }
}

fn odf_with_bands(header: &str, footer: &str) -> String {
    let styles_ns = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
    let fo_ns = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
    format!(
        r#"<office:document xmlns:office="{OFFICE_NS}" xmlns:text="{TEXT_NS}" xmlns:style="{styles_ns}" xmlns:fo="{fo_ns}" office:mimetype="application/vnd.oasis.opendocument.text" office:version="1.3">
  <office:automatic-styles>
    <style:page-layout style:name="Main">
      <style:page-layout-properties fo:page-height="29.7cm" fo:page-width="21cm" fo:margin-right="2cm" fo:margin-left="2cm" fo:margin-top="2cm" fo:margin-bottom="1.5cm"/>
      <style:header-style><style:header-footer-properties fo:margin-bottom="0.25cm" fo:min-height="{header}"/></style:header-style>
      <style:footer-style><style:header-footer-properties fo:margin-top="0.5cm" fo:min-height="{footer}"/></style:footer-style>
    </style:page-layout>
  </office:automatic-styles>
  <office:master-styles>
    <style:master-page style:name="Standard" style:page-layout-name="Main">
      <style:header><text:p>Header</text:p></style:header>
      <style:footer><text:p>Footer</text:p></style:footer>
    </style:master-page>
  </office:master-styles>
  <office:body><office:text><text:p>One</text:p><text:p>Two</text:p></office:text></office:body>
</office:document>"#
    )
}

#[test]
fn odf_header_footer_bands_leave_half_an_inch_for_body_content() {
    let in_points = |cm: f32| cm * 72.0 / 2.54;
    let close = |actual: f32, expected: f32| assert!((actual - expected).abs() < 0.05, "{actual} vs {expected}");

    for (header, footer, tall_header, tall_footer) in
        [("29.7cm", "1cm", true, false), ("0.5cm", "29.7cm", false, true), ("29.7cm", "29.7cm", true, true), ("0.5cm", "1cm", false, false)]
    {
        let input = odf_with_bands(header, footer);
        let doc = open("fodt", input.as_bytes());
        assert_eq!(doc.plain_text(StoryRef::Body), "One\nTwo");
        let section = &doc.last_section;
        let body_height = section.page_h - section.margin_top - section.margin_bottom;
        assert!(body_height >= 35.95, "{header} / {footer}: {section:?}");
        if !tall_header {
            close(section.margin_top, in_points(2.75));
        }
        if !tall_footer {
            close(section.margin_bottom, in_points(3.0));
            if tall_header {
                close(section.header, in_points(2.0));
                close(section.margin_top, section.page_h - in_points(3.0) - 36.0);
            }
        }
    }
}

#[test]
fn latex_writer_emits_expected_markup_and_registered_aliases() {
    check_round_trip("tex", true);
    let bytes = saved("tex", &sample());
    let document = std::str::from_utf8(&bytes).unwrap();
    assert_eq!(document.lines().next(), Some("% Written by Skaf Docs"));
    let structural = [
        r"\documentclass{article}",
        r"\section*{Main Heading}",
        r"\subsection*{Second Level}",
        r"\textbf{bold}",
        r"\textit{italic}",
        r"\href{https://example.com/x}{a link}",
        r"\begin{itemize}",
        r"\begin{enumerate}",
        r"\begin{quote}",
        r"\begin{tabular}",
        r"\begin{center}",
        r"\textit{[Picture: tiny]}",
        "pdftitle={Sample Title}",
        "pdfauthor={Ada Writer}",
    ];
    for tag in structural {
        assert!(document.contains(tag), "missing {tag} in {document}");
    }
    assert!(document.trim_end().ends_with(r"\end{document}"));
    assert!(open("tex", &bytes).core.title.is_empty(), "PDF metadata does not define a LaTeX title");
    for alias in ["latex", "tex", "ltx", ".TEX"] {
        assert!(import(alias, b"example").is_some(), "{alias}");
        assert!(export(alias, &Document::new()).is_some(), "{alias}");
    }
}

#[test]
fn form_feed_breaks_one_paragraph_into_two_pages() {
    let mut doc = Document::new();
    doc.body = vec![para_block(Paragraph::with_text("First sheet\u{c}Next sheet", CharProps::default()))];
    let blocks = flat(&doc);
    let [FBlock::Paragraph(first), FBlock::Paragraph(next)] = blocks.as_slice() else { panic!("{blocks:?}") };
    assert_eq!((first.text().as_str(), first.page_break), ("First sheet", false));
    assert_eq!((next.text().as_str(), next.page_break), ("Next sheet", true));
    let plain = String::from_utf8(saved("txt", &doc)).unwrap();
    assert!(!plain.contains("sheetNext"), "{plain:?}");
    let next = round_trip("odt", &doc);
    assert!(flat(&next).into_iter().any(|block| matches!(block, FBlock::Paragraph(p) if p.page_break && p.text().trim() == "Next sheet")));
}

#[test]
fn plain_text_normalizes_line_endings_and_common_encodings() {
    check_round_trip("txt", false);
    let mut little = vec![0xff, 0xfe];
    little.extend("héritage".encode_utf16().flat_map(u16::to_le_bytes));
    let big = "Plain example".encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for (bytes, expected) in [
        (&b"first\r\nsecond\nthird"[..], "first\nsecond\nthird"),
        (&little, "héritage"),
        (&big, "Plain example"),
        (&[b'c', b'a', b'f', 0xe9, 0x80], "café€"),
    ] {
        assert_eq!(open("txt", bytes).plain_text(StoryRef::Body), expected);
    }
}

#[test]
fn plain_text_export_maps_wingdings_to_unicode_scalars() {
    let prefix = "Status ";
    let wingdings = "J\u{f0fc}";
    let mut doc = Document::from_text(&format!("{prefix}{wingdings}"));
    let body = |off| Pos::body(0, off);
    doc.format_range(&body(prefix.len()), &body(prefix.len() + wingdings.len()), &|props| {
        props.font = Some("Wingdings".to_owned());
    })
    .unwrap();
    assert_eq!(String::from_utf8(saved("txt", &doc)).unwrap(), format!("{prefix}☺✓"));
}

#[test]
fn plain_text_export_includes_bullet_labels_on_the_list_items() {
    let mut doc = Document::from_text("List entry\nBody entry");
    let id = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Bullet);
    let Block::Text(first) = Arc::make_mut(&mut doc.body[0]) else { panic!("expected a paragraph") };
    first.props.numbering = Some(NumRef::new(id, 0));

    let output = String::from_utf8(saved("txt", &doc)).unwrap();
    let (item, body) = output.split_once("\r\n").unwrap();
    assert!(item.ends_with("List entry"));
    assert!(!item.starts_with("List entry"));
    assert_eq!(body.lines().next(), Some("Body entry"));
}

#[test]
fn text_detection_distinguishes_playlists_boms_and_binary_signatures() {
    use crate::txt::is_text;
    let playlist = "#EXTM3U\n#EXTINF:-1,Инструментальная — étude\nhttps://example.org/music.mp3\n";
    let wide: Vec<_> = "#EXTM3U\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
    for payload in
        [&b""[..], b"#EXTM3U\r\n#EXTINF:55,Recording\r\nD:\\Audio\\take.mp3\r\n", playlist.as_bytes(), b"#EXT\xe9\r\n\x1a", b"\xef\xbb\xbfX", &wide]
    {
        assert!(is_text(payload), "{payload:?}");
    }
    for payload in [
        &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
        &b"PK\x03\x04\x14\0\x06\0"[..],
        &b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"[..],
        &b"\x7fELF\x02\x01\x01\x03\x04\x05\x06\x07\x08"[..],
        &[1, 0, 2, 0, 3],
    ] {
        assert!(!is_text(payload), "{payload:?}");
    }
}

#[test]
fn dispatch_normalizes_extension_but_leaves_unhandled_formats_to_caller() {
    assert!(import("unregistered", b"").is_none());
    assert!(export("docx", &Document::new()).is_none());
    assert!(import(".MD", b"# Example").is_some());
}

#[test]
fn interchange_writers_preserve_vertical_merges_and_row_count() {
    let mut doc = Document::new();
    let mut table = Table::new(3, 2, 290.0);
    for (index, merge) in [VMerge::Restart, VMerge::Continue].into_iter().enumerate() {
        table.rows[index].cells[0].props.vmerge = merge;
    }
    table.rows[0].cells[0].blocks = vec![para_block(Paragraph::with_text("Two rows tall", CharProps::default()))];
    doc.body = vec![Arc::new(Block::Grid(table))];
    doc.ensure_nonempty();

    for extension in ["html", "rtf", "odt"] {
        let reopened = round_trip(extension, &doc);
        let table = reopened.body.first().and_then(|block| block.as_table()).unwrap_or_else(|| panic!("{extension}: missing table"));
        assert_eq!(table.rows.len(), 3, "{extension}");
        assert_eq!(table.rows[0].cells[0].props.vmerge, VMerge::Restart, "{extension}");
        assert_eq!(table.rows[1].cells[0].props.vmerge, VMerge::Continue, "{extension}");
    }
}

#[test]
fn markdown_output_contains_the_expected_block_and_inline_markers() {
    let bytes = saved("md", &sample());
    let text = std::str::from_utf8(&bytes).unwrap();
    for syntax in [
        "# Main Heading",
        "**bold**",
        "*italic*",
        "[a link](https://example.com/x)",
        "- first bullet",
        "    - nested bullet",
        "1. step one",
        "| Name | Value |",
        "> A wise quote",
        "![tiny](",
    ] {
        assert!(text.contains(syntax), "missing {syntax} in {text}");
    }
}

#[test]
fn fenced_code_keeps_leading_spaces_and_a_separate_rule() {
    let document = open("md", b"```\nconst COUNT = 2;\n  indented\n```\n\n***\n\nLast paragraph.");
    let blocks = flat(&document);
    let [FBlock::Paragraph(first), FBlock::Paragraph(second), FBlock::Paragraph(rule), ..] = blocks.as_slice() else { panic!("{blocks:?}") };
    assert_eq!((first.kind, first.text().as_str()), (Kind::Code, "const COUNT = 2;"));
    assert_eq!((second.kind, second.text().as_str()), (Kind::Code, "  indented"));
    assert_eq!(rule.kind, Kind::Rule);
    for extension in ["md", "html", "rtf", "odt", "tex"] {
        let blocks = flat(&round_trip(extension, &document));
        let code = blocks.iter().any(|block| matches!(block, FBlock::Paragraph(p) if p.kind == Kind::Code && p.text() == "  indented"));
        let rule = blocks.iter().any(|block| matches!(block, FBlock::Paragraph(p) if p.kind == Kind::Rule));
        assert!(code && rule, "{extension}: {blocks:?}");
    }
}
