//! Small packages for exercising the WordprocessingML reader and inspecting emitted XML.

use std::sync::Arc;

use skaf_docs_model::fill::Fill;
use skaf_docs_model::para::{Anchor, FloatAlign, NoteKind, ShapeKind, Wrap};
use skaf_docs_model::props::{Align, Border, BorderStyle, Rgb, TextColor, Underline, VMerge};
use skaf_docs_model::{Block, Document, InlineObject, Paragraph, RevisionKind};

fn main_relationships() -> &'static str {
    static ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| rels(&[("document", "officeDocument", MAIN_PART)]))
}

fn word_declarations() -> &'static str {
    use std::fmt::Write;
    static DECLARATIONS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DECLARATIONS.get_or_init(|| {
        let mut xml = String::new();
        for (prefix, namespace) in [
            ("w", super::border_lines::WORD),
            ("r", OFFICE_REL_NS),
            ("o", "urn:schemas-microsoft-com:office:office"),
            ("v", "urn:schemas-microsoft-com:vml"),
            ("mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
        ] {
            write!(&mut xml, r#" xmlns:{prefix}="{namespace}""#).unwrap();
        }
        for (prefix, element) in [("a", "main"), ("pic", "picture"), ("wp", "wordprocessingDrawing")] {
            write!(&mut xml, r#" xmlns:{prefix}="http://schemas.openxmlformats.org/drawingml/2006/{element}""#).unwrap();
        }
        for (prefix, element) in [("wpg", "Group"), ("wps", "Shape")] {
            write!(&mut xml, r#" xmlns:{prefix}="http://schemas.microsoft.com/office/word/2010/wordprocessing{element}""#).unwrap();
        }
        xml
    })
}

const PACKAGE_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN_PART: &str = "word/document.xml";
const MAIN_RELS: &str = "word/_rels/document.xml.rels";

fn package<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Vec<u8> {
    use skaf_docs_archive::{Compression, Writer};

    let mut archive = Writer::new();
    for (path, contents) in entries {
        archive.add(path, contents, Compression::Deflated).unwrap_or_else(|e| panic!("add {path} to fixture: {e}"));
    }
    archive.finish().expect("finish fixture package")
}

pub fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    package(entries.iter().copied())
}

fn rels(entries: &[(&str, &str, &str)]) -> String {
    use std::fmt::Write as _;

    let mut envelope = format!(r#"<Relationships xmlns="{PACKAGE_NS}">"#);
    for &(id, role, destination) in entries {
        let relation = if role.contains("://") { std::borrow::Cow::Borrowed(role) } else { format!("{OFFICE_REL_NS}/{role}").into() };
        write!(envelope, r#"<Relationship Id="{id}" Type="{relation}" Target="{destination}""#).unwrap();
        if destination.starts_with("http") {
            envelope.push_str(r#" TargetMode="External""#);
        }
        envelope.push_str("/>");
    }
    envelope.push_str("</Relationships>");
    envelope
}

fn word_part(tag: &str, contents: &str) -> String {
    format!("<w:{tag}{}>{contents}</w:{tag}>", word_declarations())
}

fn docx(body: &str, links: &[(&str, &str, &str)], parts: &[(&str, &str)]) -> Vec<u8> {
    let main = word_part("document", &format!("<w:body>{body}</w:body>"));
    let relationships = rels(links);
    let standard = [("_rels/.rels", main_relationships()), (MAIN_PART, &main), (MAIN_RELS, &relationships)];
    package(standard.into_iter().chain(parts.iter().copied()).map(|(path, xml)| (path, xml.as_bytes())))
}

fn open_fixture(data: &[u8]) -> Document {
    skaf_docs_docx::read(data).expect("open fixture package")
}

fn read_body(body: &str) -> Document {
    let package = docx(body, &[], &[]);
    skaf_docs_docx::read(&package).unwrap_or_else(|error| panic!("failed to open {}-byte fixture body: {error:?}", body.len()))
}

fn with_styles(body: &str, definitions: &str) -> Document {
    let styles = word_part("styles", definitions);
    open_fixture(&docx(body, &[("styleDefinitions", "styles", "styles.xml")], &[("word/styles.xml", &styles)]))
}

fn save(doc: &Document) -> Vec<u8> {
    skaf_docs_docx::write(doc).expect("save fixture document")
}

/// Check the imported model first, then reopen and check each successive saved copy.
fn each_generation(mut doc: Document, saves: usize, mut check: impl FnMut(usize, &Document)) {
    check(0, &doc);
    for generation in 1..=saves {
        doc = open_fixture(&save(&doc));
        check(generation, &doc);
    }
}

fn paragraph(content: &str) -> String {
    format!("<w:p>{content}</w:p>")
}

fn run(content: &str) -> String {
    format!("<w:r>{content}</w:r>")
}

fn words(content: &str) -> String {
    run(&format!("<w:t>{content}</w:t>"))
}

fn basic_paragraph(content: &str) -> String {
    paragraph(&words(content))
}

fn alternate(requires: &str, yes: &str, no: &str) -> String {
    format!(r#"<mc:AlternateContent><mc:Choice Requires="{requires}">{yes}</mc:Choice><mc:Fallback>{no}</mc:Fallback></mc:AlternateContent>"#)
}

#[test]
fn table_alternate_content_keeps_selected_rows_and_cells() {
    let cell = |label: &str| format!("<w:tc>{}</w:tc>", basic_paragraph(label));
    let row = |label: &str| format!("<w:tr>{}</w:tr>", cell(label));

    for (namespaces, selected) in [("wps", "Choice"), ("alias", "Choice"), ("unknown", "Fallback"), ("wps unknown", "Fallback")] {
        for at_cell in [true, false] {
            let node = if at_cell { &cell as &dyn Fn(&str) -> String } else { &row };
            let before = node("North");
            let after = node("South");
            let table = |middle: &str| {
                let members = format!("{before}{middle}{after}");
                let (grid, rows) = if at_cell { (3, format!("<w:tr>{members}</w:tr>")) } else { (1, members) };
                format!("<w:tbl><w:tblGrid>{}</w:tblGrid>{rows}</w:tbl>", r#"<w:gridCol w:w="2200"/>"#.repeat(grid))
            };
            let spread = alternate(namespaces, &node("Choice"), &node("Fallback"));
            let expected = read_body(&table(&node(selected))).body;
            let input = format!(
                r#"<w:customXml xmlns:alias="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:unknown="urn:skaf:future">{}</w:customXml>"#,
                table(&spread)
            );
            each_generation(read_body(&input), 2, |generation, actual| {
                assert_eq!(actual.body, expected, "namespaces {namespaces}, cell {at_cell}, save {generation}");
            });
        }
    }
}

#[test]
fn table_alternate_content_keeps_nested_row_and_cell_controls() {
    let controlled =
        |tag: &str, fragment: &str| format!(r#"<w:sdt><w:sdtPr><w:tag w:val="{tag}"/></w:sdtPr><w:sdtContent>{fragment}</w:sdtContent></w:sdt>"#);
    let choose = |fragment: &str| alternate("wps", fragment, "");
    let cell = format!("<w:tc>{}</w:tc>", basic_paragraph("Annex"));
    let render_row = |entry| format!("<w:tr>{entry}</w:tr>");
    let plain_row = controlled("row", &render_row(controlled("cell", &cell)));
    let nested_cells = choose(&controlled("cell", &choose(&cell)));
    let nested_rows = choose(&controlled("row", &choose(&render_row(nested_cells))));
    let expected = read_body(&format!("<w:tbl>{plain_row}</w:tbl>")).body;
    let actual = read_body(&format!("<w:tbl>{nested_rows}</w:tbl>"));
    each_generation(actual, 2, |generation, current| {
        assert_eq!(current.body, expected, "after {generation} saves");
        let row = &current.body.iter().find_map(|item| item.as_table()).unwrap().rows[0];
        for (controls, name) in [(&row.boundary.markers(), "row"), (&row.cells[0].boundary.markers(), "cell")] {
            assert_eq!(controls.open[0].tag, name);
            assert_eq!(controls.end_markers.raw(), 1);
        }
    });
}

#[test]
fn repeated_style_ids_use_last() {
    let defs = r#"
        <w:style w:styleId="Repeated" w:type="paragraph">
            <w:name w:val="Draft"/>
            <w:pPr><w:spacing w:after="240"/></w:pPr>
            <w:rPr><w:b/><w:smallCaps/><w:sz w:val="28"/></w:rPr>
        </w:style>
        <w:style w:styleId="Repeated" w:type="paragraph">
            <w:name w:val="Final"/>
            <w:pPr><w:spacing w:before="120"/></w:pPr>
            <w:rPr><w:i/><w:caps/><w:sz w:val="20"/></w:rPr>
        </w:style>"#;
    let applied = paragraph(&format!(r#"<w:pPr><w:pStyle w:val="Repeated"/></w:pPr>{}"#, words("Appendix entry")));
    each_generation(with_styles(&applied, defs), 2, |_, doc| {
        let entries: Vec<_> = doc.styles.styles.iter().filter(|entry| entry.id == "Repeated").collect();
        let [entry] = entries.as_slice() else { panic!("expected one style named Repeated") };
        assert_eq!(entry.name, "Final");
        let para = &entry.para;
        assert_eq!((para.space_before, para.space_after), (Some(6.0), None));
        let chr = &entry.chr;
        assert_eq!((chr.size, chr.italic, chr.bold, chr.caps, chr.small_caps), (Some(10.0), Some(true), None, Some(true), None));
    });
}

#[test]
fn paragraph_default_presence_survives_repeated_saves() {
    let samples = [
        (None, None, false),
        (Some(""), None, false),
        (Some(r#"<w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault>"#), None, false),
        (Some("<w:pPrDefault/>"), None, true),
        (Some("<w:pPrDefault><w:pPr/></w:pPrDefault>"), None, true),
        (Some(r#"<w:pPrDefault><w:pPr><w:spacing w:after="160"/></w:pPr></w:pPrDefault>"#), Some(8.0), true),
    ];
    let body = ["Lead", "Follow-up"].into_iter().map(basic_paragraph).collect::<String>();
    for (content, spacing, has_defaults) in samples {
        let defaults = content.map(|x| format!("<w:docDefaults>{x}</w:docDefaults>")).unwrap_or_default();
        let mut doc = with_styles(
            &body,
            &format!(r#"{defaults}<w:style w:type="paragraph" w:styleId="Normal" w:default="1"><w:name w:val="Normal"/></w:style>"#),
        );
        for generation in 1..=2 {
            let output = save(&doc);
            let xml = super::border_lines::part(&output, "word/styles.xml");
            assert_eq!(xml.contains("<w:pPrDefault>"), has_defaults, "source {content:?}, save {generation}");
            doc = open_fixture(&output);
            assert_eq!(doc.styles.default_para.space_after, spacing);
            let paragraphs = paras(&doc);
            assert_eq!(paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["Lead", "Follow-up"]);
        }
    }
}

fn paragraph_with(properties: &str, label: &str) -> String {
    paragraph(&format!("<w:pPr>{properties}</w:pPr>{}", words(label)))
}

#[test]
fn zero_frame_keeps_normal_flow() {
    let reset = r#"<w:framePr w:w="0" w:h="0" w:xAlign="left" w:y="0" w:hRule="exact" w:vAnchor="margin"/>"#;
    let floating = r#"<w:framePr w:w="2160" w:h="1080" w:x="720" w:y="1440" w:hAnchor="page" w:vAnchor="page" w:hRule="exact"/>"#;
    let style = r#"<w:pStyle w:val="Aside"/>"#;
    let mut body = [
        basic_paragraph("Introduction"),
        paragraph_with(floating, "Absolute aside"),
        paragraph_with(style, "Styled aside"),
        paragraph_with(&format!("{style}{reset}"), "Inline again"),
    ]
    .concat();
    body.push_str(r#"<w:sectPr><w:headerReference w:type="default" r:id="top"/><w:footerReference w:type="default" r:id="bottom"/></w:sectPr>"#);
    let header = word_part("hdr", &(basic_paragraph("Title") + &basic_paragraph("Edition")));
    let footer = word_part("ftr", &basic_paragraph("Page"));
    for default in [floating, reset] {
        let styles = word_part(
            "styles",
            &format!(
                r#"<w:docDefaults><w:pPrDefault><w:pPr>{default}<w:spacing w:after="160"/></w:pPr></w:pPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:styleId="Aside"><w:name w:val="Aside"/><w:pPr>{floating}</w:pPr></w:style>"#
            ),
        );
        let package = docx(
            &body,
            &[("top", "header", "header1.xml"), ("bottom", "footer", "footer1.xml"), ("defs", "styles", "styles.xml")],
            &[("word/header1.xml", &header), ("word/footer1.xml", &footer), ("word/styles.xml", &styles)],
        );
        each_generation(open_fixture(&package), 2, |generation, doc| {
            let [intro, _direct, _styled, cleared] = paras(doc).try_into().expect("four body paragraphs");
            let resolve = |p: &Paragraph| doc.styles.resolve_para(&p.props);
            let placed: Vec<_> = paras(doc).into_iter().map(|p| resolve(p).frame.is_some()).collect();
            assert_eq!(placed, [false, true, true, false], "generation {generation}");
            assert_eq!(resolve(intro).space_after, 8.0);
            assert_eq!(doc.styles.default_para.frame, None);
            assert_eq!(cleared.props.frame.as_ref().map(|f| (f.extent.w, f.extent.h)), Some((Some(0.0), Some(0.0))));
            let stories = [doc.last_section.headers.default, doc.last_section.footers.default];
            for story in stories.map(|id| &doc.parts[&id.expect("header and footer are linked")]) {
                assert!(story.blocks.iter().all(|block| resolve(block.as_para().unwrap()).frame.is_none()));
            }
        });
    }
}

#[test]
fn frame_zero_side_is_automatic() {
    for (attrs, dimensions) in
        [(r#"w:w="0" w:h="1000""#, (None, Some(50.0))), (r#"w:w="1800" w:h="0" w:hRule="exact""#, (Some(90.0), None)), ("", (None, None))]
    {
        let doc = read_body(&paragraph_with(&format!("<w:framePr {attrs}/>"), "Marginal note"));
        let value = doc.styles.resolve_para(&doc.body[0].as_para().unwrap().props);
        let frame = value.frame.expect("automatic frame");
        assert_eq!((frame.extent.w, frame.extent.h), dimensions, "{attrs}");
    }
}

#[test]
fn locked_frame_anchor_survives_two_saves() {
    for (wire, locked) in [(None, None), (Some("0"), Some(false)), (Some("1"), Some(true))] {
        let attr = wire.map(|val| format!(r#" w:anchorLock="{val}""#)).unwrap_or_default();
        let mut doc = read_body(&paragraph_with(&format!(r#"<w:framePr{attr} w:w="1440" w:h="720"/>"#), "Margin label"));
        let Block::Text(p) = Arc::make_mut(&mut doc.body[0]) else { panic!("expected a paragraph") };
        let imported = p.props.frame.as_mut().unwrap();
        assert_eq!(imported.anchor_lock, locked);
        let modified = locked == Some(true);
        if modified {
            (imported.horizontal.offset, imported.vertical.offset, imported.extent.w) = (48.0, 96.0, Some(90.0));
        }

        let snapshot = serde_json::to_vec(&doc).unwrap();
        doc = serde_json::from_slice(&snapshot).unwrap();
        let verify = |doc: &Document| {
            let frame = doc.body[0].as_para().unwrap().props.frame.as_ref().unwrap();
            assert_eq!(frame.anchor_lock, locked);
            if modified {
                assert_eq!((frame.horizontal.offset, frame.vertical.offset, frame.extent.w), (48.0, 96.0, Some(90.0)));
            }
        };
        verify(&doc);
        for _ in 0..2 {
            let package = save(&doc);
            let xml = super::border_lines::part(&package, MAIN_PART);
            let written = attr_values(&xml, "w:framePr", "w:anchorLock");
            assert_eq!(written, wire.into_iter().collect::<Vec<_>>());
            doc = open_fixture(&package);
            verify(&doc);
        }
    }
}

#[test]
fn omitted_paragraph_defaults_can_be_edited() {
    let normal = r#"<w:style w:styleId="Normal" w:type="paragraph" w:default="1"><w:name w:val="Normal"/></w:style>"#;
    let mut imported = with_styles("<w:p/>", normal);
    assert!(!imported.styles.default_para_present);

    let whitespace = 14.0;
    Arc::make_mut(&mut imported.styles).default_para.space_after = Some(whitespace);
    let copy = open_fixture(&save(&imported));
    assert_eq!((copy.styles.default_para_present, copy.styles.default_para.space_after), (true, Some(whitespace)));

    let empty_doc = Document::new();
    assert_eq!(open_fixture(&save(&empty_doc)).styles.default_para, empty_doc.styles.default_para);
}

fn paras(doc: &Document) -> Vec<&Paragraph> {
    doc.body.iter().map(AsRef::as_ref).filter_map(Block::as_para).collect()
}

fn field_marker(kind: &str, flags: &str) -> String {
    run(&format!(r#"<w:fldChar w:fldCharType="{kind}"{flags}/>"#))
}

fn instruction(text: &str) -> String {
    run(&format!(r#"<w:instrText xml:space="preserve">{text}</w:instrText>"#))
}

fn simple_field(code: &str, flags: &str, content: &str) -> String {
    format!(r#"<w:fldSimple w:instr="{code}"{flags}>{content}</w:fldSimple>"#)
}

fn formatted_run(properties: &str, text: &str) -> String {
    run(&format!(r#"<w:rPr>{properties}</w:rPr><w:t xml:space="preserve">{text}</w:t>"#))
}

fn field_result(code: &str, result: &str, locked: bool) -> InlineObject {
    InlineObject::Field { instr: code.into(), result: result.into(), locked, dirty: false, code: false, form: String::new() }
}

fn local_link(name: &str, result: &str) -> String {
    format!(r#"<w:hyperlink w:anchor="{name}">{result}</w:hyperlink>"#)
}

fn styled_paragraph(style: &str, runs: &str) -> String {
    paragraph(&format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>{runs}"#))
}

fn bookmark(name: &str, text: &str) -> String {
    paragraph(&format!(r#"<w:bookmarkStart w:id="7" w:name="{name}"/>{}<w:bookmarkEnd w:id="7"/>"#, words(text)))
}

#[test]
fn ref_links_keep_cached_results() {
    let simple = paragraph(&simple_field(r"REF destination \h", r#" w:fldLock="1""#, &formatted_run("<w:b/>", "Saved heading")));
    let split = paragraph(
        &[
            field_marker("begin", ""),
            instruction("REF destination "),
            instruction(r"\w \h"),
            field_marker("separate", ""),
            words("Saved number"),
            field_marker("end", ""),
        ]
        .concat(),
    );
    let target = bookmark("destination", "Revised heading");
    let records = [(r"REF destination \h", "Saved heading", true), (r"REF destination \w \h", "Saved number", false)];
    each_generation(read_body(&format!("{simple}{split}{target}")), 1, |_, doc| {
        for (index, (code, cached, should_lock)) in records.into_iter().enumerate() {
            let p = doc.body[index].as_para().unwrap();
            let InlineObject::Field { instr, result, locked, .. } = &p.objects[0] else { panic!("missing reference at paragraph {index}") };
            assert_eq!((instr.as_str(), result.as_str(), *locked), (code, cached, should_lock));
        }
        assert_eq!(doc.body[0].as_para().unwrap().props_of_char(0).bold, Some(true));
        assert!(doc.bookmarks().iter().any(|(name, _)| name == "destination"));
    });
}

#[test]
fn single_entry_toc_keeps_formatted_result_and_nested_page_field() {
    let title = styled_paragraph("TOCHeading", &words("Index"));
    let page = simple_field(r" PAGEREF _Toc8 \h ", "", &words("9"));
    let reference = local_link("_Toc8", &(formatted_run("<w:b/>", "Preface") + &run("<w:tab/>") + &page));
    let toc = [
        field_marker("begin", r#" w:fldLock="true""#),
        instruction(r#" TOC \o "1-1" \h "#),
        field_marker("separate", ""),
        reference,
        field_marker("end", ""),
    ]
    .concat();
    let doc = read_body(&(title + &styled_paragraph("TOC1", &toc)));
    let paragraphs = paras(&doc);
    let expectations = [("Index", field_result(r#"TOC \o "1-1" \h"#, "", true)), ("Preface\t9", field_result(r"PAGEREF _Toc8 \h", "9", false))];
    for (p, (label, expected)) in paragraphs.iter().zip(expectations) {
        assert_eq!(p.plain_text(), label);
        assert_eq!(p.objects, [expected]);
    }
    assert_eq!(paragraphs.len(), 2);
    let preface = paragraphs[1].props_of_char(0);
    assert_eq!((preface.bold, preface.link.as_deref()), (Some(true), Some("#_Toc8")));
}

#[test]
fn toc_complex_field_spanning_paragraphs() {
    let code = r#"TOC \o "1-3" \h \z \u"#;
    let pageref = r"PAGEREF _ChapterA \h";
    let nested =
        [field_marker("begin", ""), instruction(&format!(" {pageref} ")), field_marker("separate", ""), words("4"), field_marker("end", "")].concat();
    let a = local_link("_ChapterA", &(words("Intro") + &run("<w:tab/>") + &nested));
    let b = local_link("_ChapterB", &(words("Specifications") + &run("<w:tab/>") + &words("6")));
    let main = [field_marker("begin", ""), instruction(&format!(" {code} ")), field_marker("separate", ""), a].concat();
    let page = simple_field(" PAGE ", "", &words("8"));
    let contents = [
        styled_paragraph("TOC1", &main),
        paragraph(&b),
        paragraph(&field_marker("end", "")),
        bookmark("_ChapterA", "Intro"),
        paragraph(&format!(r#"<w:r><w:t xml:space="preserve">Sheet </w:t></w:r>{page}"#)),
    ]
    .concat();
    let doc = read_body(&contents);
    let [first, next, end, target, footer] = paras(&doc).try_into().expect("five fixture paragraphs");
    assert_eq!(first.text, "\u{FFFC}Intro\t\u{FFFC}");
    assert_eq!(first.objects, [InlineObject::FieldStart { instr: code.into(), locked: false, dirty: false }, field_result(pageref, "4", false)],);
    assert_eq!(first.props_of_char(3).link.as_deref(), Some("#_ChapterA"));
    assert_eq!(first.props.style.as_deref(), Some("TOC1"));
    assert_eq!(next.text, "Specifications\t6");
    assert_eq!(next.props_of_char(0).link.as_deref(), Some("#_ChapterB"));
    assert_eq!(end.objects, [InlineObject::FieldEnd]);
    assert_eq!(target.objects, [InlineObject::BookmarkStart { name: "_ChapterA".into() }, InlineObject::BookmarkEnd { name: "_ChapterA".into() },],);
    assert_eq!(footer.plain_text(), "Sheet 8");
    assert_eq!(footer.objects[0], field_result("PAGE", "8", false));
    assert_eq!(open_fixture(&save(&doc)).body, doc.body);
}

#[test]
fn hyperlink_runs_and_wrappers() {
    let site = "https://example.org/";
    let linked = |attrs: &str, content: &str| format!(r#"<w:hyperlink r:id="web"{attrs}>{content}</w:hyperlink>"#);
    let body = paragraph(
        &[
            linked(r#" w:history="1""#, &formatted_run(r#"<w:rStyle w:val="Hyperlink"/>"#, "web")),
            linked(r#" w:anchor="notes""#, &words("X")),
            format!("<w:smartTag>{}</w:smartTag><w:customXml>{}</w:customXml>", words("D"), words("E")),
            format!("<w:sdt><w:sdtPr/><w:sdtContent>{}</w:sdtContent></w:sdt>", words("F")),
            run(
                r#"<w:sym w:font="Wingdings" w:char="F04A"/><w:noBreakHyphen/><w:softHyphen/><w:cr/><w:br w:type="page"/><w:br w:type="column"/><w:t xml:space="preserve"> &amp;Q</w:t>"#,
            ),
            format!(
                r#"<w:proofErr w:type="spellStart"/>{}"#,
                formatted_run(r#"<w:b w:val="false"/><w:i w:val="0"/><w:caps w:val="off"/><w:strike w:val="true"/><w:color w:val="auto"/>"#, "Z"),
            ),
        ]
        .concat(),
    ) + &format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>", basic_paragraph("Editable paragraph"));
    let doc = open_fixture(&docx(&body, &[("web", "hyperlink", site)], &[]));
    let [first, control] = paras(&doc).try_into().expect("two paragraphs from body and block control");
    assert_eq!(control.plain_text(), "Editable paragraph");
    assert_eq!(first.plain_text(), "webXDEF\u{F04A}\u{2011}\u{AD}\n\u{C}\u{E} &QZ");
    assert!(matches!(first.objects.first(), Some(InlineObject::ControlStart { .. })));
    let head = first.props_of_char(0);
    assert_eq!((head.link.as_deref(), head.style.as_deref()), (Some(site), Some("Hyperlink")));
    assert_eq!(first.props_of_char(3).link.as_deref(), Some("https://example.org/#notes"));
    let symbol_at = first.text.find('\u{F04A}').expect("stored symbol byte offset");
    assert_eq!(first.props_of_char(symbol_at).sym_font.as_deref(), Some("Wingdings"));
    let ending = first.props_of_char(first.text.len() - 1);
    assert_eq!(
        (ending.color, ending.strike, ending.bold, ending.italic, ending.caps),
        (Some(TextColor::Auto), Some(true), Some(false), Some(false), Some(false))
    );
}

fn symbol(font: &str, hex: &str) -> String {
    format!(r#"<w:sym w:font="{font}" w:char="{hex}"/>"#)
}

fn symbol_run(entries: &[(&str, &str)]) -> String {
    run(&entries.iter().map(|&(font, hex)| symbol(font, hex)).collect::<String>())
}

fn sym_elements(bytes: &[u8]) -> Vec<String> {
    let body = super::border_lines::part(bytes, MAIN_PART);
    super::border_lines::tags(&body, "w:sym").map(|tag| format!("<{tag}>")).collect()
}

#[test]
fn symbol_font_text_reads_as_unicode_and_round_trips_unchanged() {
    use skaf_docs_model::StoryRef;

    let fragments = [
        formatted_run("", "Status "),
        symbol_run(&[("Wingdings", "F0FC")]),
        formatted_run(r#"<w:rFonts w:ascii="Wingdings" w:hAnsi="Wingdings"/>"#, "J"),
        symbol_run(&[("Symbol", "F061"), ("Webdings", "F061")]),
    ];
    let expected = "Status ✓☺α✔";
    each_generation(read_body(&paragraph(&fragments.concat())), 1, |_, doc| {
        let item = doc.body[0].as_para().unwrap();
        assert_eq!(item.plain_text(), "Status \u{F0FC}J\u{F061}\u{F061}");
        assert_eq!(item.shown_text(), expected);
        assert_eq!(doc.shown_text(StoryRef::Body), expected);
    });
}

fn format_first_paragraph(doc: &mut Document, update: impl Fn(&mut skaf_docs_model::props::CharProps)) {
    use skaf_docs_model::Pos;
    let len = doc.body[0].as_para().unwrap().text.len();
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, len), &update).expect("format first paragraph");
}

#[test]
fn a_sym_character_keeps_its_symbol_font_when_the_text_font_changes() {
    let mark = symbol_run(&[("Wingdings", "F0FC")]);
    let mut doc = read_body(&paragraph(&(words("[") + &mark + &words("]"))));
    format_first_paragraph(&mut doc, |props| props.font = Some("Times New Roman".into()));
    let verify = |d: &Document| {
        let p = d.body[0].as_para().unwrap();
        assert_eq!((p.plain_text(), p.shown_text()), ("[\u{F0FC}]".into(), "[✓]".into()));
        assert_eq!(p.props_of_char(1).font.as_deref(), Some("Times New Roman"));
    };
    verify(&doc);
    assert_eq!(doc.shown_text(skaf_docs_model::StoryRef::Body), "[✓]");
    let saved = save(&doc);
    assert_eq!(sym_elements(&saved), [symbol("Wingdings", "F0FC")]);
    verify(&open_fixture(&saved));
}

#[test]
fn a_sym_character_round_trips_as_w_sym() {
    let pairs = [("Wingdings", "F0FC"), ("Symbol", "F061")];
    let contents = formatted_run("", "Approved ") + &symbol_run(&pairs);
    let model = read_body(&paragraph(&contents));
    let before = save(&model);
    let after = open_fixture(&before);
    assert_eq!(after.body[0].as_para().unwrap().shown_text(), "Approved ✓α");
    let expected = pairs.map(|(font, code)| symbol(font, code));
    for data in [before, save(&after)] {
        assert_eq!(sym_elements(&data), expected);
    }
}

#[test]
fn hostile_sym_fonts_never_panic() {
    let long_identifier = "W".repeat(100_000);
    let candidates = ["", " ", "\u{1}", &long_identifier, "Wingdings\u{FFFF}", "<&\"'>"];
    for font in candidates {
        let mut model = Document::from_text("R\u{F0FC}\u{1}\u{1F600}S");
        format_first_paragraph(&mut model, |style| style.sym_font = Some(font.into()));
        model.shown_text(skaf_docs_model::StoryRef::Body);
        open_fixture(&save(&model));
    }
}

#[test]
fn only_printable_characters_are_written_as_w_sym() {
    let mut doc = Document::from_text("z\u{7}");
    format_first_paragraph(&mut doc, |x| x.sym_font = Some("Wingdings".into()));
    let actual = sym_elements(&save(&doc));
    assert_eq!(actual, [symbol("Wingdings", "007A")]);
}

#[test]
fn pcl6_symbol_roundtrip() {
    let family = "Symbol (PCL6)";
    let doc = read_body(&paragraph(&symbol_run(&[(family, "F0B3")])));
    each_generation(doc, 1, |_, copy| {
        let p = copy.body[0].as_para().unwrap();
        assert_eq!(p.text, "\u{F0B3}");
        assert_eq!(p.shown_text(), "≥");
        assert_eq!(p.props_of_char(0).sym_font.as_deref(), Some(family));
    });
}

#[test]
fn sym_hex_prefixes_and_break_type_casing() {
    let encoded = symbol_run(&[("Wingdings", "0xF0FC"), ("Symbol", "U+F061"), ("Webdings", "#xF061")]);
    let breaks = ["Page", "Column", "textWrapping"].map(|kind| format!(r#"<w:br w:type="{kind}"/>"#)).concat();
    let doc = read_body(&paragraph(&(encoded + &run(&breaks))));
    assert_eq!(doc.body[0].as_para().unwrap().plain_text(), "\u{F0FC}\u{F061}\u{F061}\u{C}\u{E}\n");
}

#[test]
fn alternate_content_choice_and_fallback() {
    let placement = r#"<wp:positionH relativeFrom="page"><wp:posOffset>152400</wp:posOffset></wp:positionH>
        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent"#;
    let shape = format!(
        r#"<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:prstGeom prst="rect"/></wps:spPr>
        <wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp>"#,
        basic_paragraph("Native caption")
    );
    let drawing = inline_drawing("Callout", 3, (914400, 457200), "http://schemas.microsoft.com/office/word/2010/wordprocessingShape", &shape, None)
        .replace("<wp:inline", "<wp:anchor")
        .replace("</wp:inline>", "</wp:anchor>")
        .replace(r#"distL="0""#, r#"distL="25400""#)
        .replace("<wp:extent", placement)
        .replace("<wp:docPr", r#"<wp:wrapSquare wrapText="bothSides"/><wp:docPr"#);
    let retro = format!(r#"<w:pict><v:shape style="width:72pt;height:36pt">{}</v:shape></w:pict>"#, vml_textbox(&basic_paragraph("Legacy caption")));
    let body =
        paragraph(&run(&alternate("wps", &drawing, &retro))) + &paragraph(&alternate("www99", &words("Unavailable"), &words("Fallback branch")));
    let doc = read_body(&body);
    let p = paras(&doc);
    let InlineObject::Shape { kind, w, h, float, story, .. } = &p[0].objects[0] else { panic!("native text box missing") };
    assert_eq!((*kind, *w, *h), (ShapeKind::TextBox, 72.0, 36.0));
    assert_eq!((float.wrap, float.x, float.dist), (Wrap::Square, 12.0, 2.0));
    assert_eq!(doc.parts[&story.unwrap()].blocks[0].as_para().unwrap().text, "Native caption");
    assert_eq!(p[1].text, "Fallback branch");
}

#[test]
fn table_look_bitmask_and_legacy_merges() {
    let cell = |properties, text: &str| format!("<w:tc><w:tcPr>{properties}</w:tcPr>{text}</w:tc>");
    let banded = [
        cell(r#"<w:hMerge w:val="restart"/>"#, &basic_paragraph("Wide heading")),
        cell("<w:hMerge/>", "<w:p/>"),
        cell(r#"<w:shd w:fill="448822" w:val="clear"/><w:vMerge w:val="restart"/>"#, "<w:p/>"),
    ]
    .concat();
    let continued =
        cell(r#"<w:gridSpan w:val="2"/>"#, "<w:p/>") + &format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>", cell("<w:vMerge/>", "<w:p/>"));
    let columns = r#"<w:gridCol w:w="2160"/>"#.repeat(3);
    let mask = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:type="pct" w:w="5000"/>
        <w:jc w:val="center"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid>{columns}</w:tblGrid><w:tr>{banded}</w:tr>
        <w:tr><w:trPr><w:trHeight w:val="460"/></w:trPr>{continued}</w:tr></w:tbl>"#
    );
    let attrs = r#"<w:tbl><w:tblPr><w:tblLook w:noVBand="0" w:noHBand="1" w:lastColumn="0" w:firstColumn="1" w:lastRow="1" w:firstRow="0"/>
        </w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/>"#;
    let doc = read_body(&(mask + attrs));
    let first = doc.body[0].as_table().unwrap();
    assert_eq!((first.props.width_pct, first.props.align), (Some(100.0), Some(Align::Center)));
    assert_eq!(first.grid, [108.0; 3]);
    assert_eq!(first.rows[0].cells.len(), 2);
    assert_eq!(first.rows[0].cells[0].span(), 2);
    assert_eq!(first.rows[1].props.height, Some(23.0));
    assert_eq!([first.rows[0].cells[1].props.vmerge, first.rows[1].cells[1].props.vmerge], [VMerge::Restart, VMerge::Continue]);
    let second = doc.body[1].as_table().unwrap();
    for (model, expected) in [(first, [true, false, true, false, true, false]), (second, [false, true, true, false, false, true])] {
        let flag = model.props.look;
        let observed = skaf_docs_model::props::TableLookOption::WORD_ATTRIBUTES.map(|(condition, _, _)| flag.includes(condition));
        assert_eq!(observed, expected);
    }
}

#[test]
fn styles_numbering_settings_notes_comments_from_parts() {
    use skaf_docs_model::{
        numbering::LevelSuffix,
        props::NumRef,
        section::{NoteRestart, NumFormat},
    };

    let heading_id = "12";
    let accent = Rgb(68, 98, 152);
    let defaults = r#"<w:docDefaults>
        <w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault>
        <w:pPrDefault><w:pPr><w:spacing w:lineRule="auto" w:line="259" w:after="160"/></w:pPr></w:pPrDefault>
        </w:docDefaults>"#;
    let styles = word_part(
        "styles",
        &[
            defaults.into(),
            style_definition("paragraph", "base", "Normal", r#" w:default="1""#, "<w:qFormat/>"),
            style_definition(
                "paragraph",
                heading_id,
                "heading 1",
                "",
                r#"<w:basedOn w:val="base"/><w:next w:val="base"/>
            <w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:outlineLvl w:val="0"/></w:pPr>
            <w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:b/><w:sz w:val="32"/></w:rPr>"#,
            ),
            style_definition("paragraph", "Ring", "Ring", r#" w:customStyle="1""#, r#"<w:basedOn w:val="Ring"/>"#),
            table_style(
                "Report",
                r#"<w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4"/></w:tblBorders></w:tblPr>
            <w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:fill="446298"/></w:tcPr></w:tblStylePr>"#,
            ),
        ]
        .concat(),
    );
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Book">
        <a:themeElements><a:clrScheme name="Book"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
        <a:accent1><a:srgbClr val="446298"/></a:accent1></a:clrScheme><a:fontScheme name="House">
        <a:majorFont><a:latin typeface="Chapter Face"/></a:majorFont><a:minorFont><a:latin typeface="Book Face"/></a:minorFont>
        </a:fontScheme></a:themeElements></a:theme>"#;
    let numbering = word_part(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="8"><w:name w:val="Appendix"/>
        <w:lvl w:ilvl="0"><w:start w:val="4"/><w:numFmt w:val="upperLetter"/><w:lvlText w:val="(%1)"/><w:lvlJc w:val="right"/>
        <w:pPr><w:ind w:left="680" w:hanging="340"/></w:pPr></w:lvl>
        <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:suff w:val="space"/><w:lvlText w:val="o"/>
        <w:rPr><w:rFonts w:ascii="Courier New"/></w:rPr></w:lvl></w:abstractNum>
        <w:num w:numId="3"><w:abstractNumId w:val="8"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="6"/></w:lvlOverride></w:num>"#,
    );
    let settings = word_part(
        "settings",
        r#"<w:trackRevisions/><w:defaultTabStop w:val="720"/><w:evenAndOddHeaders w:val="1"/>
        <w:footnotePr><w:pos w:val="sideways"/><w:numFmt w:val="lowerRoman"/><w:numStart w:val="-29999999999"/><w:numRestart w:val="eachPage"/></w:footnotePr>"#,
    );
    let notes = word_part(
        "footnotes",
        &[
            note_fragment("footnote", -1, r#" w:type="separator""#, &paragraph(&run("<w:separator/>"))),
            numbered_note("footnote", "Footnote", 4, "Source note"),
        ]
        .concat(),
    );
    let comment = paragraph(&(run("<w:annotationRef/>") + &words("Check figure")));
    let comments = word_part(
        "comments",
        &format!(r#"<w:comment w:id="8" w:author="Rita May" w:initials="RM" w:date="2024-06-12T00:00:00Z">{comment}</w:comment>"#),
    );
    let header = word_part("hdr", &basic_paragraph("Running head"));
    let core = r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
        <dc:title>Annual Review</dc:title><cp:revision>4</cp:revision></cp:coreProperties>"#;
    let page = r#"<w:sectPr><w:headerReference w:type="default" r:id="runningHead"/><w:pgSz w:orient="landscape" w:w="18000" w:h="12000"/>
        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/>
        <w:cols w:space="708"/><w:titlePg w:val="0"/></w:sectPr>"#;
    let before = format!(r#"<w:pPr><w:pStyle w:val="{heading_id}"/>{}</w:pPr><w:commentRangeStart w:id="8"/>"#, numbering_selection(1, Some(3)));
    let first = paragraph(
        &(before
            + &formatted_run(r#"<w:rFonts w:asciiTheme="majorHAnsi"/>"#, "Heading")
            + &run(r#"<w:footnoteReference w:id="4"/>"#)
            + &run(r#"<w:commentReference w:id="8"/>"#)),
    );
    let reviewed = styled_paragraph(
        "base",
        r#"<w:ins w:id="10" w:author="Inez" w:date="2024-06-12T00:00:00Z"><w:r><w:t>fresh</w:t></w:r></w:ins>
        <w:del w:id="11" w:author="Inez"><w:r><w:delText>stale</w:delText></w:r></w:del>"#,
    );
    let main = word_part("document", &format!("<w:body>{first}{reviewed}{page}</w:body>"));
    let root = rels(&[
        ("main", "officeDocument", MAIN_PART),
        ("core", "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties", "docProps/core.xml"),
    ]);
    let references = rels(&[
        ("styles", "styles", "styles.xml"),
        ("theme", "theme", "theme/book.xml"),
        ("numbering", "numbering", "numbering.xml"),
        ("settings", "settings", "/word/settings.xml"),
        ("notes", "footnotes", "footnotes.xml"),
        ("comments", "comments", "comments.xml"),
        ("runningHead", "header", "header1.xml"),
    ]);
    let parts = [
        ("_rels/.rels", root.as_str()),
        (MAIN_PART, &main),
        (MAIN_RELS, &references),
        ("word/styles.xml", &styles),
        ("word/theme/book.xml", theme),
        ("word/numbering.xml", &numbering),
        (SETTINGS_PART, &settings),
        ("word/footnotes.xml", &notes),
        ("word/comments.xml", &comments),
        ("word/header1.xml", &header),
        ("docProps/core.xml", core),
    ];
    let doc = open_fixture(&package(parts.map(|(path, contents)| (path, contents.as_bytes()))));

    let outline = doc.styles.get(heading_id).unwrap();
    assert_eq!(
        (outline.name.as_str(), outline.based_on.as_deref(), outline.chr.font.as_deref()),
        ("Heading 1", Some("Normal"), Some("Chapter Face"))
    );
    assert!(outline.builtin && outline.quick);
    assert!(doc.styles.get("Normal").is_some());
    let cycle = doc.styles.get("Ring").unwrap();
    assert_eq!((cycle.based_on.as_deref(), cycle.builtin), (None, false));
    let defaults = &doc.styles.default_chr;
    assert_eq!((defaults.font.as_deref(), defaults.size), (Some("Book Face"), Some(11.0)));
    let table = doc.styles.get("Report").unwrap().table.as_ref().unwrap();
    assert_eq!((table.header_fill, table.header_chr.bold), (Some(accent), Some(true)));
    assert_eq!((doc.settings.theme_colors[4], doc.settings.major_font.as_str()), (accent, "Chapter Face"));

    let base = doc.numbering.level(3, 0).unwrap();
    let bullet = doc.numbering.level(3, 1).unwrap();
    assert_eq!((base.start, base.text.as_str(), base.indent, base.hanging, base.align), (4, "(%1)", 34.0, 17.0, Align::Right));
    assert_eq!((bullet.chr.font.as_deref(), bullet.suffix), (Some("Courier New"), LevelSuffix::Space));
    assert_eq!(doc.numbering.num(3).unwrap().start_overrides, [(0, 6)]);
    assert!(doc.settings.track_changes && doc.settings.even_odd_headers);
    assert_eq!((doc.settings.default_tab, doc.settings.footnote_format), (36.0, NumFormat::LowerRoman));
    let note_defaults = doc.settings.footnote_pr;
    assert_eq!((note_defaults.pos, note_defaults.num_start, note_defaults.num_restart), (None, Some(1), Some(NoteRestart::EachPage)));

    let p = paras(&doc);
    assert_eq!((p[0].props.style.as_deref(), p[0].props.numbering), (Some(heading_id), Some(NumRef::new(3, 1))));
    assert_eq!(p[0].props_of_char(4).font.as_deref(), Some("Chapter Face"));
    let [InlineObject::CommentStart { id: 8 }, InlineObject::NoteRef { kind, id, .. }, InlineObject::CommentEnd { id: 8 }] = p[0].objects.as_slice()
    else {
        panic!("expected comment range containing footnote")
    };
    assert_eq!(*kind, NoteKind::Footnote);
    let referenced = doc.parts[id].blocks[0].as_para().unwrap();
    assert_eq!(referenced.text, format!("{} Source note", skaf_docs_model::para::OBJ));
    assert_eq!(referenced.objects, [InlineObject::NoteRef { kind: *kind, id: *id, custom: String::new() }]);
    let remark = &doc.comments[&8];
    assert_eq!((remark.author.as_str(), remark.initials.as_str()), ("Rita May", "RM"));
    assert_eq!(doc.parts[&remark.part].blocks[0].as_para().unwrap().text, "Check figure");
    assert_eq!((p[1].props.style.as_deref(), p[1].text.as_str()), (Some("Normal"), "freshstale"));
    assert_eq!(doc.revisions.len(), 2);
    assert_eq!((p[1].props_of_char(0).ins, p[1].props_of_char(5).del), (Some(0), Some(1)));
    let section = &doc.last_section;
    assert_eq!((section.page_w, section.page_h, section.landscape, section.title_page), (900.0, 600.0, true, false));
    assert_eq!(default_header(&doc)[0].as_para().unwrap().text, "Running head");
    assert_eq!((doc.core.title.as_str(), doc.core.revision), ("Annual Review", 4));
}

fn style_definition(family: &str, id: &str, name: &str, flags: &str, properties: &str) -> String {
    format!(r#"<w:style w:styleId="{id}" w:type="{family}"{flags}><w:name w:val="{name}"/>{properties}</w:style>"#)
}

fn regular_style(properties: &str) -> String {
    style_definition("paragraph", "Normal", "Normal", r#" w:default="1""#, properties)
}

fn table_style(id: &str, properties: &str) -> String {
    style_definition("table", id, id, "", properties)
}

#[test]
fn table_style_whole_table_shading_and_margins() {
    let base = table_style(
        "Template",
        r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
        <w:tblPr><w:shd w:color="auto" w:fill="EEEEEE" w:val="clear"/>
        <w:tblCellMar><w:top w:w="40" w:type="dxa"/><w:left w:w="260" w:type="dxa"/>
        <w:bottom w:w="0" w:type="dxa"/><w:right w:w="260" w:type="dxa"/></w:tblCellMar></w:tblPr>"#,
    );
    let override_all = table_style(
        "Centered",
        r#"<w:basedOn w:val="Template"/><w:rPr><w:b/></w:rPr>
        <w:tblStylePr w:type="wholeTable"><w:pPr><w:jc w:val="center"/></w:pPr>
        <w:rPr><w:color w:val="224477"/></w:rPr>
        <w:tcPr><w:shd w:color="auto" w:fill="CCEEFF" w:val="clear"/></w:tcPr></w:tblStylePr>
        <w:tblStylePr w:type="unsupported"/><w:tblStylePr/>"#,
    );
    let doc = with_styles("<w:p/>", &(base + &override_all));
    let base = doc.styles.get("Template").unwrap().table.as_ref().unwrap();
    let padding = [2.0, 13.0, 0.0, 13.0];
    assert_eq!((base.fill, base.cell_margins), (Some(Rgb(238, 238, 238)), Some(padding)));

    let derived = doc.styles.get("Centered").unwrap();
    let table = derived.table.as_ref().unwrap();
    let expected_fill = Some(Rgb(204, 238, 255));
    assert_eq!((table.fill, table.cell_margins), (expected_fill, None));
    assert_eq!((derived.para.align, derived.chr.bold), (Some(Align::Center), Some(true)));
    assert_eq!(rgb_value(derived.chr.color), Some(Rgb(34, 68, 119)));

    let resolved = doc.styles.table_style("Centered").unwrap();
    assert_eq!((resolved.text.paragraph.space_after, resolved.text.paragraph.align), (Some(0.0), Some(Align::Center)));
    assert_eq!((resolved.parts.fill, resolved.parts.cell_margins), (expected_fill, Some(padding)));
}

#[test]
fn builtin_heading_change_old_snapshot_keeps_its_outline_level() {
    let changed = r#"<w:basedOn w:val="Normal"/><w:pPr><w:pPrChange w:id="18" w:author="I. Reyes" w:date="2025-10-12T16:12:00Z">
        <w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr>"#;
    let definitions = regular_style("") + &style_definition("paragraph", "Heading1", "heading 1", "", changed);
    let doc = with_styles("<w:p/>", &definitions);
    let heading = doc.styles.get("Heading1").unwrap();
    let original = heading.para_change.as_deref().expect("tracked paragraph properties");
    assert_eq!((heading.para.outline_level, original.edit.previous.outline_level), (Some(0), Some(0)));
}

fn gallery_ids(definitions: &str) -> std::collections::BTreeSet<String> {
    with_styles("<w:p/>", definitions).styles.gallery().into_iter().map(|entry| entry.id.clone()).collect()
}

#[test]
fn styles_without_qformat_get_the_default_gallery() {
    let based_on = r#"<w:basedOn w:val="Normal"/>"#;
    let definitions = [
        regular_style(""),
        style_definition("paragraph", "Heading1", "heading 1", "", based_on),
        style_definition("paragraph", "Heading2", "heading 2", "", based_on),
        style_definition("character", "Emphasis", "Emphasis", "", ""),
    ]
    .concat();
    let actual = gallery_ids(&definitions);
    let expected = ["Normal", "NoSpacing", "Heading1", "Heading2", "Title", "Subtitle"].map(str::to_owned).into_iter().collect();
    assert!(actual.is_superset(&expected), "{actual:?}");
}

#[test]
fn custom_style_named_like_a_quick_builtin_is_not_quick() {
    let definitions = regular_style("") + &style_definition("paragraph", "ReportTitle", "Title", r#" w:customStyle="1""#, "");
    let actual = gallery_ids(&definitions);
    assert!(actual.contains("Normal"));
    for id in ["ReportTitle", "Title"] {
        assert!(!actual.contains(id), "gallery contains {id}: {actual:?}");
    }
}

#[test]
fn styles_with_qformat_keep_their_gallery() {
    let definitions = regular_style("<w:qFormat/>") + &style_definition("paragraph", "Heading1", "heading 1", "", r#"<w:basedOn w:val="Normal"/>"#);
    assert_eq!(gallery_ids(&definitions), ["Normal".into()].into_iter().collect());
}

fn note_fragment(tag: &str, id: i32, attrs: &str, contents: &str) -> String {
    format!(r#"<w:{tag} w:id="{id}"{attrs}>{contents}</w:{tag}>"#)
}

fn numbered_note(tag: &str, style: &str, id: i32, text: &str) -> String {
    let lead = run(&format!(r#"<w:rPr><w:rStyle w:val="{style}Reference"/></w:rPr><w:{tag}Ref/>"#));
    let words = run(&format!(r#"<w:t xml:space="preserve"> {text}</w:t>"#));
    note_fragment(tag, id, "", &styled_paragraph(&format!("{style}Text"), &(lead + &words)))
}

fn note_dividers(tag: &str) -> String {
    [(-1, "separator"), (0, "continuationSeparator")]
        .map(|(id, kind)| note_fragment(tag, id, &format!(r#" w:type="{kind}""#), &paragraph(&run(&format!("<w:{kind}/>")))))
        .concat()
}

#[test]
fn note_marks_reference_their_own_note() {
    let footnotes = word_part(
        "footnotes",
        &[
            note_dividers("footnote"),
            numbered_note("footnote", "Footnote", 4, "Cited first."),
            note_fragment("footnote", 8, "", &paragraph(&run("<w:endnoteRef/><w:t>Wrong type</w:t>"))),
            numbered_note("footnote", "Footnote", 13, "Cited third."),
        ]
        .concat(),
    );
    let endnotes = word_part("endnotes", &(note_dividers("endnote") + &numbered_note("endnote", "Endnote", 4, "Cited at end.")));
    let mut references = run("<w:footnoteRef/><w:t>Citations</w:t>");
    for (label, id) in [("footnote", 4), ("footnote", 8), ("footnote", 13), ("endnote", 4)] {
        references += &run(&format!(r#"<w:{label}Reference w:id="{id}"/>"#));
    }
    let doc = open_fixture(&docx(
        &paragraph(&references),
        &[("foot", "footnotes", "footnotes.xml"), ("end", "endnotes", "endnotes.xml")],
        &[("word/footnotes.xml", &footnotes), ("word/endnotes.xml", &endnotes)],
    ));
    let p = doc.body[0].as_para().unwrap();
    let marker = skaf_docs_model::para::OBJ;
    assert_eq!(p.text.matches(marker).count(), 4);
    let cases = [
        (NoteKind::Footnote, Some("FootnoteReference"), " Cited first."),
        (NoteKind::Footnote, None, "Wrong type"),
        (NoteKind::Footnote, Some("FootnoteReference"), " Cited third."),
        (NoteKind::Endnote, Some("EndnoteReference"), " Cited at end."),
    ];
    assert_eq!(p.objects.len(), cases.len());
    for (reference, (expected, style, label)) in p.objects.iter().zip(cases) {
        let InlineObject::NoteRef { kind, id, .. } = *reference else { panic!("expected note reference") };
        assert_eq!(kind, expected);
        let note = doc.parts[&id].blocks[0].as_para().unwrap();
        assert_eq!(note.plain_text(), label);
        if style.is_some() {
            assert_eq!(note.objects, [InlineObject::NoteRef { kind, id, custom: String::new() }]);
            assert!(note.text.starts_with(marker));
            assert_eq!(note.props_of_char(0).style.as_deref(), style);
        } else {
            assert!(note.objects.is_empty());
            assert_eq!(note.text, label);
        }
    }
}

#[test]
fn empty_tbl_borders_elements_leave_sides_unset() {
    let edges = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .map(|edge| format!(r#"<w:{edge} w:color="151515" w:sz="2" w:val="single"/>"#))
        .concat();
    let style = table_style("Ruled", &format!("<w:tblPr><w:tblBorders>{edges}</w:tblBorders></w:tblPr>"));
    let cell = "<w:tc><w:tcPr><w:tcBorders></w:tcBorders></w:tcPr><w:p/></w:tc>";
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="Ruled"/><w:tblBorders></w:tblBorders></w:tblPr>
        <w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid><w:tr>{cell}{cell}</w:tr></w:tbl>"#
    );
    let doc = with_styles(&table, &style);
    let t = doc.body[0].as_table().unwrap();
    let empty = Some(skaf_docs_model::props::Borders::default());
    assert_eq!((t.props.borders, t.rows[0].cells[0].props.borders), (empty, empty));
    let inherited = doc.styles.get("Ruled").unwrap().table.as_ref().unwrap().borders.unwrap();
    for edge in [inherited.outer[0], inherited.seams[0], inherited.seams[1]] {
        assert!(edge.is_some());
    }
}

#[test]
fn duplicate_paragraph_definitions_replace_instead_of_merging() {
    let legacy = r#"<w:pPr><w:jc w:val="center"/></w:pPr><w:rPr><w:i/><w:color w:val="AA0000"/><w:sz w:val="40"/></w:rPr>"#;
    let revision = r#"<w:rPr><w:b/><w:color w:val="123456"/><w:sz w:val="24"/></w:rPr>"#;
    for (id, label) in [("Heading1", "heading 1"), ("NoteLabel", "Note label")] {
        let definitions = [legacy, legacy, revision].into_iter().map(|style| style_definition("paragraph", id, label, "", style)).collect::<String>();
        let doc = with_styles(&styled_paragraph(id, &words("Label")), &definitions);
        assert_eq!(doc.styles.styles.iter().filter(|s| s.id == id).count(), 1);
        let entry = doc.styles.get(id).unwrap();
        assert_eq!(entry.para.align, None);
        assert_eq!(entry.chr.italic, None);
        assert_eq!(entry.chr.size, Some(12.0));
        assert_eq!(entry.chr.bold, Some(true));
        assert_eq!(rgb_value(entry.chr.color), Some(Rgb(18, 52, 86)));
    }
}

#[test]
fn localized_toc_style_ids_take_the_engine_ids() {
    let contents = [
        ("InhoudKop", "TOC Heading", r#"<w:next w:val="Normal"/>"#),
        ("Inhoud1", "toc 1", r#"<w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:spacing w:after="140"/></w:pPr>"#),
        ("Inhoud2", "toc 2", r#"<w:basedOn w:val="Inhoud1"/><w:pPr><w:ind w:left="280"/></w:pPr>"#),
        ("TOC3", "toc 3", ""),
        ("Inhoud3", "toc 3", ""),
    ];
    let defs = regular_style("") + &contents.map(|(id, name, properties)| style_definition("paragraph", id, name, "", properties)).concat();
    let body = ["InhoudKop", "Inhoud1", "Inhoud2", "Inhoud3"].map(|id| styled_paragraph(id, &words(id))).concat();
    let doc = with_styles(&body, &defs);
    let styles: Vec<_> = paras(&doc).into_iter().map(|p| p.props.style.as_deref()).collect();
    assert_eq!(styles, [Some("TOCHeading"), Some("TOC1"), Some("TOC2"), Some("Inhoud3")]);
    let nested = doc.styles.get("TOC2").unwrap();
    assert_eq!((nested.name.as_str(), nested.based_on.as_deref(), nested.para.indent_left), ("TOC 2", Some("TOC1"), Some(14.0)));
    assert_eq!(doc.styles.get("TOC1").unwrap().para.space_after, Some(7.0));
    assert!(doc.styles.get("Inhoud1").is_none());
    assert!(doc.styles.get("TOC3").is_some() && doc.styles.get("Inhoud3").is_some());
}

#[test]
fn vml_image_and_inline_drawing() {
    let png = b"\x89PNG\r\n\x1a\nopaque preview";
    let older = vml_run(r#"<v:shape alt="Legacy preview" style="width:1in;height:36pt"><v:imagedata r:id="preview" o:title="Thumb"/></v:shape>"#);
    let picture = r#"<pic:pic><pic:blipFill><a:blip r:embed="preview"/><a:srcRect l="15000"/></pic:blipFill></pic:pic>"#;
    let modern = inline_drawing("Cover", 16, (1270000, 635000), PICTURE_NS, picture, None)
        .replace(r#"name="Cover""#, r#"name="Cover" descr="Modern preview""#);
    let invalid = inline_drawing("Missing", 17, (1, 1), PICTURE_NS, &picture.replace(r#"r:embed="preview""#, r#"r:embed="missing""#), None);
    let body = paragraph(&(older + &run(&modern) + &run(&invalid)));
    let main = word_part("document", &format!("<w:body>{body}</w:body>"));
    let links = rels(&[("preview", "image", "media/cover.png"), ("missing", "image", "media/not-present.png")]);
    let input = zip(&[
        ("_rels/.rels", main_relationships().as_bytes()),
        (MAIN_PART, main.as_bytes()),
        (MAIN_RELS, links.as_bytes()),
        ("word/media/cover.png", png),
    ]);
    let doc = open_fixture(&input);
    let p = doc.body[0].as_para().unwrap();
    let expected = [("Legacy preview", (72.0, 36.0), 0.0), ("Modern preview", (100.0, 50.0), 0.15)];
    assert_eq!(p.objects.len(), expected.len());
    for (object, (label, size, left)) in p.objects.iter().zip(expected) {
        let InlineObject::Image { media, alt, w, h, crop, .. } = object else { panic!("expected image") };
        assert_eq!((media.as_str(), alt.as_str(), (*w, *h), crop[0]), ("cover.png", label, size, left));
    }
    assert_eq!(doc.media["cover.png"].as_slice(), png);
}

#[test]
fn chart_and_diagram_drawings_are_graphic_objects() {
    use skaf_docs_model::graphic::GraphicKind;
    let shape = |id, uri, payload| {
        let xml = inline_drawing("Preview", id, (2743200, 1828800), uri, payload, None)
            .replace(r#"name="Preview""#, r#"name="Preview" descr="Quarterly figures""#);
        run(&xml)
    };
    let chart = shape(1, CHART_NS, "");
    let diagram = shape(2, "http://schemas.openxmlformats.org/drawingml/2006/diagram", r#"<a:blip r:embed="imageRef"/>"#);
    let doc = read_body(&paragraph(&(chart + &diagram)));
    let items = &doc.body[0].as_para().unwrap().objects;
    assert_eq!(items.len(), 2);
    for (index, kind) in [GraphicKind::Chart, GraphicKind::Diagram].into_iter().enumerate() {
        let InlineObject::Graphic { graphic, alt, w, h, .. } = &items[index] else { panic!("expected graphic") };
        assert_eq!((graphic.kind, alt.as_str(), *w, *h), (kind, "Quarterly figures", 216.0, 144.0));
        assert!(graphic.items.is_empty());
    }
}

#[test]
fn a_text_box_s_style_font_colour_is_read() {
    let style = r#"<wps:style><a:lnRef idx="2"><a:srgbClr val="000000"/></a:lnRef><a:fillRef idx="1"><a:srgbClr val="406080"/></a:fillRef>
        <a:effectRef idx="0"><a:srgbClr val="000000"/></a:effectRef><a:fontRef idx="minor"><a:srgbClr val="CCDDFF"/></a:fontRef></wps:style>"#;
    let caption = format!("<wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx>", basic_paragraph("Box contents"));
    let variants = [(style, Some(Rgb(204, 221, 255))), ("", None)];
    let shapes = variants.map(|(s, _)| anchored_wsp("Caption", 1270000, 635000, r#"<a:prstGeom prst="rect"/>"#, s, &caption)).concat();
    let doc = read_body(&paragraph(&shapes));
    let objects = &doc.body[0].as_para().unwrap().objects;
    assert_eq!(objects.len(), 2);
    for (actual, (_, expected)) in objects.iter().zip(variants) {
        let InlineObject::Shape { story: Some(id), .. } = actual else { panic!("missing textbox story") };
        assert_eq!(doc.parts[id].body.auto_color, expected);
    }
}

#[test]
fn a_chart_part_is_built_once_and_only_through_a_chart_relationship() {
    let drawing = ["chart", "chart", "wrongType"]
        .into_iter()
        .enumerate()
        .map(|(index, rid)| {
            run(&inline_drawing(
                "Attachment",
                index as u32 + 5,
                (2743200, 1828800),
                CHART_NS,
                &format!(r#"<c:chart xmlns:c="{CHART_NS}" r:id="{rid}"/>"#),
                None,
            ))
        })
        .collect::<String>();
    let input = docx(
        &paragraph(&drawing),
        &[("chart", "chart", "charts/plot.xml"), ("wrongType", "image", "charts/plot.xml")],
        &[("word/charts/plot.xml", CHART_XML)],
    );
    let doc = open_fixture(&input);
    let objects = graphics(&doc);
    let [InlineObject::Graphic { graphic: a, .. }, InlineObject::Graphic { graphic: b, .. }, InlineObject::Graphic { graphic: other, .. }] =
        objects.as_slice()
    else {
        panic!("expected three chart placements")
    };
    assert!(!a.items.is_empty());
    assert!(Arc::ptr_eq(a, b));
    assert!(other.items.is_empty());
}

#[test]
fn strict_namespace_and_bad_numbers() {
    let props = r#"<w:jc w:val="end"/><w:ind w:start="1in" w:hanging="invalid"/>
        <w:spacing w:before="-90" w:line="98765432101234567890" w:lineRule="exact"/>
        <w:outlineLvl w:val="700"/><w:numPr><w:numId w:val="-8"/></w:numPr>"#;
    let run_props = r#"<w:sz w:val="NaN"/><w:w w:val="999999"/><w:position w:val="-3e32"/>
        <w:color w:val="PPQQRR"/><w:highlight w:val="mauve"/><w:u w:val="squiggle"/>"#;
    let line = paragraph(&(format!("<w:pPr>{props}</w:pPr>") + &formatted_run(run_props, "Bounded values")));
    let table = r#"<w:tbl><w:tblGrid><w:gridCol w:w="-7"/></w:tblGrid>
        <w:tr><w:tc><w:tcPr><w:gridSpan w:val="80000"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#;
    let page = r#"<w:sectPr><w:pgSz w:w="0" w:h="invalid"/><w:cols w:num="-7"/><w:pgNumType w:start="-5" w:fmt="unknownFormat"/></w:sectPr>"#;
    let main = format!(r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:body>{line}{table}{page}</w:body></w:document>"#);
    let doc = open_fixture(&zip(&[("_rels/.rels", main_relationships().as_bytes()), (MAIN_PART, main.as_bytes())]));
    let p = doc.body[0].as_para().unwrap();
    assert_eq!(p.text, "Bounded values");
    assert_eq!(
        (p.props.align, p.props.indent_left, p.props.space_before, p.props.outline_level),
        (Some(Align::Right), Some(72.0), Some(0.0), Some(9))
    );
    let run = p.props_of_char(0);
    assert_eq!((run.size, run.scale, run.color), (None, Some(600.0), None));
    assert_eq!(doc.body[1].as_table().unwrap().rows[0].cells[0].span(), 63);
    assert_eq!((doc.last_section.page_w, doc.last_section.columns.count), (612.0, 1));
    save(&doc);
}

#[test]
fn unbalanced_fields_and_markers() {
    let extras = r#"<w:bookmarkEnd w:id="119"/><w:commentRangeEnd w:id="70"/>"#;
    let dangling = paragraph(&(field_marker("end", "") + &field_marker("separate", "") + &words("A") + extras));
    let no_end = paragraph(
        &(field_marker("begin", "")
            + &instruction("IF ")
            + &field_marker("begin", "")
            + &instruction("MERGEFIELD code")
            + &field_marker("separate", "")
            + &words("C")
            + &field_marker("end", "")
            + &instruction(r#" = "C""#)),
    );
    let around = format!(r#"<w:bookmarkStart w:id="9" w:name="Section"/>{}<w:bookmarkEnd w:id="9"/>"#, basic_paragraph("Next section"),);
    let doc = read_body(&(dangling + &no_end + &around));
    let [first, partial, target] = paras(&doc).try_into().expect("three paragraphs");
    assert_eq!(first.text, "A");
    assert_eq!(partial.objects, [field_result(r#"IF C = "C""#, "", false)]);
    assert_eq!(target.objects, [InlineObject::BookmarkStart { name: "Section".into() }, InlineObject::BookmarkEnd { name: "Section".into() }],);
    assert_eq!(target.plain_text(), "Next section");
}

fn field_lines(doc: &Document, hidden: [Option<bool>; 4]) -> [&Paragraph; 4] {
    let lines: [&Paragraph; 4] = paras(doc).try_into().expect("four paragraphs");
    assert_eq!(lines.map(|line| line.mark.hidden), hidden);
    for (line, visibility) in lines.into_iter().zip(hidden) {
        if visibility == Some(true) {
            assert!(line.plain_text().is_empty());
        }
    }
    lines
}

#[test]
fn field_code_spans_paragraphs() {
    let source = [
        paragraph(&(field_marker("begin", "") + &instruction("IF"))),
        paragraph(&run(r#"<w:instrText> MERGEFIELD code</w:instrText><w:br/><w:instrText> = "Y"</w:instrText>"#)),
        paragraph(&(field_marker("separate", "") + &field_marker("end", ""))),
        basic_paragraph("Displayed"),
    ]
    .concat();
    let doc = read_body(&source);
    let [_, _, _, visible] = field_lines(&doc, [Some(true), Some(true), None, None]);
    assert_eq!(visible.plain_text(), "Displayed");
}

#[test]
fn empty_field_results_keep_line() {
    let flag = |marker: &str| format!(r#"<w:fldChar w:fldCharType="{marker}"/>"#);
    let first = run(&(flag("begin") + "<w:instrText>PAGE</w:instrText>" + &flag("separate") + &flag("end")));
    let second = run(&(flag("begin") + "<w:instrText>IF</w:instrText>"));
    let fourth = run(&("<w:instrText> choice = yes</w:instrText>".to_owned() + &flag("separate") + "<w:t>Selected</w:t>" + &flag("end")));
    let body = [first, second, String::new(), fourth].map(|r| paragraph(&r)).concat();
    let doc = read_body(&body);
    let paragraphs = field_lines(&doc, [None, Some(true), Some(true), None]);
    assert!(matches!(&paragraphs[0].objects[0], InlineObject::Field { instr, .. } if instr == "PAGE"));
    assert_eq!(paragraphs[3].plain_text(), "Selected");
}

#[test]
fn header_self_reference_and_escaping_targets() {
    let header_ref = |kind, id| format!(r#"<w:headerReference w:type="{kind}" r:id="{id}"/>"#);
    let inner_section = format!("<w:sectPr>{}</w:sectPr>", header_ref("default", "headerLoop"));
    let header = word_part("hdr", &paragraph_with(&inner_section, "Recursive header"));
    let header_links = rels(&[("headerLoop", "header", "header2.xml")]);

    let picture = r#"<w:drawing><wp:inline><a:graphic><a:graphicData><pic:pic>
        <pic:blipFill><a:blip r:embed="outside"/></pic:blipFill>
        </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#;
    let section = format!(
        r#"<w:sectPr>{}{}<w:footerReference w:type="first" r:id="missingFooter"/></w:sectPr>"#,
        header_ref("default", "reused"),
        header_ref("even", "reused"),
    );
    let input = docx(
        &(paragraph(&run(picture)) + &section),
        &[("reused", "header", "header2.xml"), ("outside", "image", "../../../outside-test.png"), ("missingFooter", "footer", "footer2.xml")],
        &[("word/header2.xml", &header), ("word/_rels/header2.xml.rels", &header_links)],
    );
    let imported = open_fixture(&input);
    let headers = &imported.last_section.headers;
    assert_eq!(headers.default, headers.even);
    assert!(imported.media.is_empty());
    open_fixture(&save(&imported));
}

const WORD_COMPAT_URI: &str = "http://schemas.microsoft.com/office/word";
const SETTINGS_PART: &str = "word/settings.xml";

/// Omitted settings leave the package without a settings part.
fn with_settings(settings: Option<&str>) -> Document {
    let sample = basic_paragraph("Chapter");
    let Some(properties) = settings else { return read_body(&sample) };
    let part = word_part("settings", properties);
    open_fixture(&docx(&sample, &[("preferences", "settings", "settings.xml")], &[(SETTINGS_PART, &part)]))
}

#[test]
fn table_contextual_spacing_compatibility_flag_is_read() {
    let flag = "allowSpaceOfSameStyleInTable";
    let is_enabled = |doc: Document| doc.settings.allow_space_of_same_style_in_table;
    assert!(!is_enabled(with_settings(None)));
    assert!(!is_enabled(with_settings(Some("<w:compat/>"))));
    for (value, enabled) in [(None, true), (Some("0"), false), (Some("1"), true)] {
        let option = value.map(|v| format!(r#" w:val="{v}""#)).unwrap_or_default();
        let settings = format!("<w:compat><w:{flag}{option}/></w:compat>");
        assert_eq!(is_enabled(with_settings(Some(&settings))), enabled, "setting {value:?}");
    }
}

fn compatibility_settings(value: &str) -> String {
    compatibility_markup(WORD_COMPAT_URI, value)
}

fn compatibility_markup(vendor: &str, value: &str) -> String {
    format!(r#"<w:compat><w:compatSetting w:val="{value}" w:uri="{vendor}" w:name="compatibilityMode"/></w:compat>"#)
}

#[test]
fn compatibility_mode_is_read_and_defaults_to_word_2007() {
    let default = skaf_docs_model::LEGACY_COMPAT_MODE;
    for (input, expected) in [("15", 15), ("14", 14), ("-3", 11), ("99999", 99), ("abc", default)] {
        let doc = with_settings(Some(&compatibility_settings(input)));
        assert_eq!(doc.settings.effective_compat_mode(), expected, "{input}");
        if input == "99999" {
            assert_eq!(skaf_docs_docx::to_shared_model(&doc).unwrap().settings.compat_mode, Some(expected));
        }
    }
    let unrelated = compatibility_markup("urn:skaf:test:third-party", "15");
    for input in [None, Some("<w:compat/>"), Some(&unrelated)] {
        assert_eq!(with_settings(input).settings.effective_compat_mode(), default, "{input:?}");
    }
}

#[test]
fn compatibility_mode_preserves_omission_and_explicit_values_on_save() {
    use skaf_docs_model::{COMPAT_MODE_CURRENT, LEGACY_COMPAT_MODE, StoryRef};

    fn verify(doc: &Document, stored: Option<u32>, rendered: u32, body: &str) {
        assert_eq!(doc.settings.effective_compat_mode(), rendered);
        let output = save(doc);
        let xml = super::border_lines::part(&output, SETTINGS_PART);
        let xml = skaf_docs_xml::parse(xml.as_bytes()).expect("settings XML");
        let modes: Vec<_> = xml
            .descendants()
            .filter_map(|node| {
                let is_word_mode =
                    node.is("w:compatSetting") && node.attr("w:name") == Some("compatibilityMode") && node.attr("w:uri") == Some(WORD_COMPAT_URI);
                is_word_mode.then(|| node.attr_u32("w:val").expect("numeric compatibility setting"))
            })
            .collect();
        assert_eq!(modes, stored.into_iter().collect::<Vec<_>>());
        let restored = open_fixture(&output);
        assert_eq!((restored.settings.compat_mode, restored.settings.effective_compat_mode()), (stored, rendered));
        assert_eq!(restored.body[0].as_para().unwrap().plain_text(), body);
    }

    for omission in [None, Some("<w:compat/>")] {
        let source = with_settings(omission);
        verify(&source, None, LEGACY_COMPAT_MODE, "Chapter");
        let snapshot = serde_json::to_value(source).unwrap();
        let mut edited: Document = serde_json::from_value(snapshot).unwrap();
        edited.insert_text(&edited.start_of(StoryRef::Body), "Revised ", &Default::default()).unwrap();
        verify(&edited, None, LEGACY_COMPAT_MODE, "Revised Chapter");
        edited.settings.compat_mode = Some(LEGACY_COMPAT_MODE);
        verify(&edited, Some(LEGACY_COMPAT_MODE), LEGACY_COMPAT_MODE, "Revised Chapter");
    }

    for version in 11..=15 {
        let input = compatibility_settings(&version.to_string());
        verify(&with_settings(Some(&input)), Some(version), version, "Chapter");
    }
    verify(&Document::new(), Some(COMPAT_MODE_CURRENT), COMPAT_MODE_CURRENT, "");
}

#[test]
fn compatibility_mode_defaults_for_snapshots_without_the_key() {
    for (snapshot, expected) in [(r#"{"compatMode":12}"#, 12), ("{}", skaf_docs_model::COMPAT_MODE_CURRENT)] {
        let settings = serde_json::from_str::<skaf_docs_model::Settings>(snapshot).unwrap();
        assert_eq!(settings.compat_mode, Some(expected), "{snapshot}");
    }
}

#[test]
fn line_rule_is_read_case_insensitively() {
    use skaf_docs_model::props::LineSpacing;

    let cases = [("atleast", 340, LineSpacing::minimum(17.0)), ("EXACT", 360, LineSpacing::fixed(18.0))];
    let body = cases.map(|(rule, amount, _)| paragraph_with(&format!(r#"<w:spacing w:lineRule="{rule}" w:line="{amount}"/>"#), rule)).concat();
    let doc = read_body(&body);
    for (index, (_, _, expected)) in cases.into_iter().enumerate() {
        assert_eq!(doc.body[index].as_para().unwrap().props.line_spacing, Some(expected));
    }
}

/// Unit-bearing auto spacing passes through the strict points-to-twips conversion.
#[test]
fn strict_line_heights_with_a_unit_are_read_as_point_multiples() {
    use skaf_docs_model::props::LineSpacing;

    let body = paragraph_with(r#"<w:spacing w:lineRule="auto" w:line="13.90pt" w:after="8pt"/>"#, "Multiple")
        + &paragraph_with(r#"<w:spacing w:lineRule="exact" w:line="13.90pt"/>"#, "Exact");
    each_generation(read_body(&body), 1, |generation, doc| {
        let [relative, fixed] = paras(doc).try_into().expect("relative and fixed samples");
        let Some(LineSpacing::Multiple(multiple)) = relative.props.line_spacing else { panic!("expected auto spacing after {generation} saves") };
        assert!((multiple - 278.0 / 240.0).abs() < 1e-5, "{multiple}");
        assert_eq!(relative.props.space_after, Some(8.0));
        assert_eq!(fixed.props.line_spacing, Some(LineSpacing::fixed(13.9)));
    });
}

#[test]
fn char_border_reads_and_nil_resolves_off() {
    let first = formatted_run(r#"<w:bdr w:color="C02132" w:space="2" w:sz="12" w:val="single"/>"#, "X");
    let second = formatted_run(r#"<w:bdr w:val="nil"/>"#, "Y");
    let doc = read_body(&paragraph(&(first + &second)));
    let p = doc.body[0].as_para().unwrap();
    let painted = Border { style: BorderStyle::Single, color: Some(Rgb(192, 33, 50)), metrics: From::from((1.5, 2.0)) };
    assert_eq!(p.props_of_char(0).border, Some(painted));
    let explicit_clear = p.props_of_char(1);
    assert_eq!(explicit_clear.border.map(|b| b.style), Some(BorderStyle::None));
    assert!(doc.styles.resolve_char(None, explicit_clear).border.is_none());
}

fn positioned_shape(preset: &str, location: &str, positioning: &str, wrap: &str, id: u32) -> String {
    let data = format!(
        r#"<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
        <wps:wsp><wps:spPr><a:prstGeom prst="{preset}"/></wps:spPr></wps:wsp>
        </a:graphicData></a:graphic>"#
    );
    run(&format!(
        r#"<w:drawing><wp:anchor {location} behindDoc="0">{positioning}<wp:extent cy="127000" cx="254000"/>
        {wrap}<wp:docPr name="Drawing {id}" id="{id}"/>{data}</wp:anchor></w:drawing>"#
    ))
}

fn floating_shapes(doc: &Document) -> impl Iterator<Item = &skaf_docs_model::para::Float> {
    doc.body[0].as_para().unwrap().objects.iter().filter_map(|object| match object {
        InlineObject::Shape { float, .. } => Some(float),
        _ => None,
    })
}

#[test]
fn anchor_alignment_reference_areas_and_distances() {
    let widgets = [
        positioned_shape(
            "ellipse",
            r#"distT="38100" distB="63500" distL="0" distR="88900""#,
            r#"<wp:positionH relativeFrom="margin"><wp:align>center</wp:align></wp:positionH><wp:positionV relativeFrom="topMargin"><wp:posOffset>-25400</wp:posOffset></wp:positionV>"#,
            "<wp:wrapTopAndBottom/>",
            7,
        ),
        positioned_shape(
            "ellipse",
            "",
            r#"<wp:positionH relativeFrom="leftMargin"><wp:posOffset>76200</wp:posOffset></wp:positionH><wp:positionV relativeFrom="line"><wp:align>bottom</wp:align></wp:positionV>"#,
            "<wp:wrapTopAndBottom/>",
            8,
        ),
    ];
    let doc = read_body(&paragraph(&widgets.concat()));
    let [top, lower] = floating_shapes(&doc).collect::<Vec<_>>().try_into().expect("two imported shapes");
    assert_eq!((top.h_rel, top.h_align), (Anchor::Margin, Some(FloatAlign::Center)));
    assert_eq!((top.v_rel, top.v_align, top.y), (Anchor::TopMargin, None, -2.0));
    assert_eq!((top.dist, top.dist_top, top.dist_bottom), (7.0, 3.0, 5.0));
    assert_eq!((lower.h_rel, lower.h_align, lower.x), (Anchor::LeftMargin, None, 6.0));
    assert_eq!((lower.v_rel, lower.v_align), (Anchor::Line, Some(FloatAlign::End)));
    assert_eq!((lower.dist, lower.dist_top, lower.dist_bottom), (0.0, 0.0, 0.0));
}

#[test]
fn anchor_stacking_order_is_read_and_kept() {
    let positioning = r#"<wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#;
    let stack = [Some(251_660_288_u32), Some(251_657_214), None];
    let body = stack
        .into_iter()
        .enumerate()
        .map(|(n, z)| {
            let attrs = z.map(|value| format!(r#"relativeHeight="{value}""#)).unwrap_or_default();
            positioned_shape("rect", &attrs, positioning, "<wp:wrapNone/>", n as u32 + 10)
        })
        .collect::<String>();
    each_generation(read_body(&paragraph(&body)), 1, |n, doc| {
        let actual: Vec<_> = floating_shapes(doc).map(|frame| frame.z).collect();
        assert_eq!(actual.len(), stack.len());
        // Internally 0 represents no order, so the two explicit Word values are offset by one.
        assert_eq!(actual[..2], stack[..2].iter().map(|z| z.unwrap() + 1).collect::<Vec<_>>());
        if n == 0 {
            assert_eq!(actual[2], 0);
        } else {
            assert!(actual[2] > 0, "save assigns an order");
        }
    });
}

#[test]
fn documents_without_a_compatibility_mode_are_laid_out_as_word_2007() {
    let doc = read_body(&basic_paragraph("Legacy layout"));
    assert_eq!(doc.settings.effective_compat_mode(), skaf_docs_model::LEGACY_COMPAT_MODE);
}

#[test]
fn style_rfonts_without_ascii_inherits_doc_defaults_font() {
    let definitions = r#"
        <w:docDefaults>
            <w:rPrDefault><w:rPr><w:rFonts w:cs="Calibri" w:eastAsia="Calibri" w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:rPrDefault>
            <w:pPrDefault/>
        </w:docDefaults>
        <w:style w:styleId="Normal" w:type="paragraph" w:default="1">
            <w:name w:val="Normal"/><w:qFormat/><w:rPr><w:rFonts w:cs="Times New Roman" w:eastAsia="Times New Roman"/></w:rPr>
        </w:style>"#;
    let explicit = formatted_run(r#"<w:rFonts w:eastAsia="SimSun" w:hint="eastAsia"/>"#, "文字");
    let doc = with_styles(&(basic_paragraph("Plain text") + &paragraph(&explicit)), definitions);
    assert_eq!(doc.styles.get("Normal").unwrap().chr.font, None);
    for (index, east_asian) in [(0, None), (1, Some("SimSun"))] {
        let p = doc.body[index].as_para().unwrap();
        let resolved = doc.styles.resolve_char(p.props.style.as_deref(), &p.runs[0].props);
        assert_eq!(resolved.font, "Calibri");
        if let Some(expected) = east_asian {
            assert_eq!(resolved.font_ea.as_deref(), Some(expected));
        }
    }
}

#[test]
fn hinted_east_asian_or_cs_font_does_not_replace_the_latin_font() {
    let definitions = r#"<w:style w:styleId="Heading2" w:type="paragraph"><w:name w:val="heading 2"/>
        <w:rPr><w:rFonts w:eastAsiaTheme="majorEastAsia" w:cs="Times New Roman" w:hAnsi="Times New Roman" w:ascii="Times New Roman"/>
        <w:b/></w:rPr></w:style>"#;
    let content = formatted_run(r#"<w:rFonts w:hint="eastAsia" w:eastAsia="宋体"/>"#, "Dimension")
        + &formatted_run(r#"<w:rFonts w:hint="cs" w:cs="Arial"/>"#, "Measurement");
    let doc = with_styles(&styled_paragraph("Heading2", &content), definitions);
    let p = doc.body[0].as_para().unwrap();
    let resolved: Vec<_> = p.runs.iter().map(|r| doc.styles.resolve_char(p.props.style.as_deref(), &r.props)).collect();
    let [ea, cs] = resolved.as_slice() else { panic!("expected two distinctly formatted runs") };
    assert_eq!((ea.font.as_str(), cs.font.as_str()), ("Times New Roman", "Times New Roman"));
    assert_eq!(ea.font_ea.as_deref(), Some("宋体"));
    assert_eq!(ea.font_ea_theme, None);
    assert_eq!(cs.font_cs, "Arial");
    assert_eq!(cs.font_ea_theme, Some(skaf_docs_model::props::ThemeFont::MajorEastAsia));
}

#[test]
fn bare_break_directly_in_paragraph() {
    let mixed = [words("Header"), "<w:br/>".into(), words("Second line"), r#"<w:cr/><w:br w:type="page"/>"#.into(), words("Another page")].concat();
    each_generation(read_body(&paragraph(&mixed)), 1, |_, doc| {
        assert_eq!(doc.body[0].as_para().unwrap().text, "Header\nSecond line\n\u{C}Another page");
    });
}

fn header_document(body: &str, contents: &str, extra: &[(&str, &str)]) -> Document {
    let header = word_part("hdr", contents);
    let section = r#"<w:sectPr><w:headerReference w:type="default" r:id="headerFixture"/></w:sectPr>"#;
    let mut parts = vec![("word/header1.xml", header.as_str())];
    parts.extend_from_slice(extra);
    open_fixture(&docx(&(body.to_owned() + section), &[("headerFixture", "header", "header1.xml")], &parts))
}

fn default_header(doc: &Document) -> &[Arc<Block>] {
    let id = doc.last_section.headers.default.expect("attached default header");
    &doc.parts[&id].blocks
}

fn vml_run(contents: &str) -> String {
    run(&format!("<w:pict>{contents}</w:pict>"))
}

fn vml_textbox(content: &str) -> String {
    format!("<v:textbox><w:txbxContent>{content}</w:txbxContent></v:textbox>")
}

fn word_watermark(mark: u32, text: &str) -> String {
    format!(
        r##"<v:shape id="PowerPlusWaterMarkObject{mark}" type="#_x0000_t136" o:spid="_x0000_s1025"
        style="position:absolute;width:420pt;height:245pt;margin-left:0;margin-top:0;rotation:315;z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
        fillcolor="silver" stroked="f" o:allowincell="f"><v:fill opacity=".5"/>
        <v:textpath style="font-family:&quot;Calibri Light&quot;;font-size:1pt" string="{text}"/></v:shape>"##
    )
}

fn watermark_logo() -> &'static str {
    r##"<v:shape type="#_x0000_t136" style="position:absolute;margin-left:0;margin-top:0;width:160pt;height:38pt;mso-position-horizontal:left;mso-position-horizontal-relative:margin"
        fillcolor="navy"><v:textpath string="Library"/></v:shape>"##
}

#[test]
fn vml_textpath_in_header_is_the_watermark() {
    let title = "Library bulletin";
    let probe = |shape: &str| {
        let flow = paragraph(&(words(title) + &vml_run(shape)));
        header_document(&basic_paragraph("Body page"), &flow, &[])
    };
    let stamp = word_watermark(4, "RESTRICTED");
    let paper = r##"<v:shape id="LibraryWaterMark" type="#_x0000_t136"
        style="position:absolute;width:460pt;height:100pt;margin-top:0;margin-left:0;mso-position-horizontal:center;mso-position-horizontal-relative:page;mso-position-vertical:center;mso-position-vertical-relative:page;rotation:-40"
        fillcolor="gray" strokecolor="gray"><v:textpath style="font-family:Arial" string="DRAFT COPY"/></v:shape>"##;
    let flat = r##"<v:shape type="#_x0000_t136" style="position:absolute;width:270pt;height:45pt;mso-position-horizontal:center;mso-position-vertical:center" fillcolor="#446688">
        <v:fill opacity="32768f"/><v:textpath string="REVIEW"/></v:shape>"##;
    let doc = probe(&stamp);
    let value = doc.settings.watermark.as_ref().unwrap();
    assert_eq!(
        (value.typography.text.as_str(), value.typography.font.as_str(), value.ink.color, value.placement.diagonal, value.ink.semitransparent),
        ("RESTRICTED", "Calibri Light", Rgb(192, 192, 192), true, true)
    );
    let header = default_header(&doc);
    assert_eq!(header[0].as_para().unwrap().text, title);
    assert!(header.iter().all(|b| b.as_para().unwrap().objects.is_empty()));

    let gray = probe(paper).settings.watermark.unwrap();
    assert_eq!(
        (gray.typography.text.as_str(), gray.typography.font.as_str(), gray.ink.color, gray.placement.diagonal, gray.ink.semitransparent),
        ("DRAFT COPY", "Arial", Rgb(128, 128, 128), true, false)
    );
    let horizontal = probe(flat).settings.watermark.unwrap();
    assert_eq!((horizontal.ink.color, horizontal.placement.diagonal, horizontal.ink.semitransparent), (Rgb(68, 102, 136), false, true));

    let textbox = format!(r##"<v:shape type="#_x0000_t202" style="width:200pt;height:100pt">{}</v:shape>"##, vml_textbox(&vml_paragraph(&stamp)));
    let disabled = stamp.replace("<v:textpath ", r#"<v:textpath on="f" "#);
    for shape in [watermark_logo(), &disabled, &textbox] {
        assert_eq!(probe(shape).settings.watermark, None);
    }
    let body_only = header_document(&vml_paragraph(paper), "<w:p/>", &[]);
    assert_eq!(body_only.settings.watermark, None);

    let header_xml = word_part("hdr", &vml_paragraph(&stamp));
    let footer_xml = word_part("ftr", &vml_paragraph(paper));
    let footer = r#"<w:footerReference w:type="default" r:id="last"/>"#;
    let header = r#"<w:headerReference w:type="default" r:id="first"/>"#;
    for (head, selected) in [("", "DRAFT COPY"), (header, "RESTRICTED")] {
        let sections = format!("<w:p/><w:sectPr>{head}{footer}</w:sectPr>");
        let input = docx(
            &sections,
            &[("first", "header", "header1.xml"), ("last", "footer", "footer1.xml")],
            &[("word/header1.xml", &header_xml), ("word/footer1.xml", &footer_xml)],
        );
        assert_eq!(open_fixture(&input).settings.watermark.unwrap().typography.text, selected);
    }

    let oversized = "M".repeat(10_000);
    let invalid = format!(
        r##"<v:shape id="PowerPlusWaterMarkObject72" style="rotation:NaNfd;width:-1e40pt" fillcolor="#xx">
        <v:fill opacity="1e99f"/><v:textpath style="font-family:;" string="{oversized}"/></v:shape>"##
    );
    let limited = probe(&invalid).settings.watermark.unwrap();
    assert_eq!(limited.typography.text.chars().count(), 200);
    assert!(!limited.typography.font.is_empty());
    assert_eq!(probe(&word_watermark(5, "  ")).settings.watermark, None);
}

#[test]
fn vml_textpath_in_body_is_shown() {
    let art = |preset, visible, text| {
        vml_paragraph(&format!(
            r##"<v:shape type="#_x0000_t{preset}" style="position:absolute;width:250pt;height:74pt" fillcolor="#224488" stroked="f">
            <v:textpath {visible} style="font-family:&quot;Impact&quot;;font-size:1pt" string="{text}"/></v:shape>"##
        ))
    };
    let doc = read_body(&art(136, "", "Exhibit"));
    let shapes = &doc.body[0].as_para().unwrap().objects;
    let [InlineObject::Shape { story: Some(id), w, h, .. }] = shapes.as_slice() else { panic!("expected one WordArt story") };
    assert_eq!((*w, *h), (250.0, 74.0));
    let p = doc.parts[id].blocks[0].as_para().unwrap();
    assert_eq!(p.text, "Exhibit");
    assert_eq!(p.runs[0].props.font.as_deref(), Some("Impact"));
    assert_eq!(rgb_value(p.runs[0].props.color), Some(Rgb(34, 68, 136)));
    for (preset, warp) in [(136, "textPlain"), (144, "textArchUp"), (175, "textCanDown")] {
        let imported = read_body(&art(preset, "", "Exhibit"));
        let [InlineObject::Shape { extra, .. }] = imported.body[0].as_para().unwrap().objects.as_slice() else { panic!("missing art shape") };
        assert_eq!(extra.warp.as_ref().unwrap().preset, warp);
    }
    for markup in [art(136, r#"on="f""#, "Exhibit"), art(136, "", " ")] {
        assert!(read_body(&markup).body[0].as_para().unwrap().objects.is_empty());
    }
}

#[test]
fn word_watermark_survives_save() {
    let setup = |shapes: [&str; 2]| {
        let headers = shapes.map(|shape| word_part("hdr", &(paragraph(&(vml_run(shape) + &words("Edition"))) + &basic_paragraph("Vol. 2"))));
        let body = basic_paragraph("Report text")
            + r#"<w:sectPr><w:headerReference w:type="default" r:id="regular"/>
            <w:headerReference w:type="first" r:id="cover"/><w:titlePg/></w:sectPr>"#;
        open_fixture(&docx(
            &body,
            &[("regular", "header", "header1.xml"), ("cover", "header", "header2.xml")],
            &[("word/header1.xml", &headers[0]), ("word/header2.xml", &headers[1])],
        ))
    };
    let definition = r#"<v:shapetype id="_x0000_t136" coordsize="21600,21600" o:spt="136" path="m0,0l21600,0m0,21600l21600,21600e"><v:textpath on="t" fitshape="t"/></v:shapetype>"#;
    let regular = definition.to_owned() + &word_watermark(7, "OFFICIAL");
    let cover = definition.to_owned() + &word_watermark(8, "OFFICIAL");
    let doc = setup([&regular, &cover]);
    let wanted = doc.settings.watermark.clone().unwrap();
    let output = save(&doc);
    let saved = open_fixture(&output);
    assert_eq!(saved.settings.watermark, Some(wanted));
    assert_eq!(saved.parts.len(), doc.parts.len());
    for (i, input) in [&doc, &saved].into_iter().enumerate() {
        for id in [input.last_section.headers.default, input.last_section.headers.first] {
            let blocks = &input.parts[&id.unwrap()].blocks;
            let labels: Vec<_> = blocks.iter().filter_map(|b| b.as_para()).map(|p| p.text.as_str()).collect();
            assert_eq!(labels, ["Edition", "Vol. 2"], "generation {i}");
        }
    }
    for name in ["word/header1.xml", "word/header2.xml"] {
        let xml = super::border_lines::part(&output, name);
        assert_eq!(xml.matches("<v:shape ").count(), 1, "{name}");
    }
    each_generation(setup([watermark_logo(), ""]), 1, |_, imported| assert_eq!(imported.settings.watermark, None));
}

fn table_row(cells: &[String]) -> String {
    let columns = r#"<w:gridCol w:w="4680"/>"#.repeat(cells.len());
    let contents = cells.iter().map(|p| format!("<w:tc>{p}</w:tc>")).collect::<String>();
    format!("<w:tbl><w:tblGrid>{columns}</w:tblGrid><w:tr>{contents}</w:tr></w:tbl><w:p/>")
}

fn centered_vml_image(extra: &str, corrections: &str) -> String {
    vml_run(&format!(
        r##"<v:shape type="#_x0000_t75" {extra}
        style="position:absolute;margin-left:0;margin-top:0;width:240pt;height:150pt;z-index:-16;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin">
        <v:imagedata r:id="headerImage" {corrections}/></v:shape>"##
    ))
}

#[test]
fn header_cell_picture_placed_on_the_page() {
    let mut entries: Vec<_> = ["", r#"o:allowincell="f""#, r#"o:allowincell="false""#, r#"o:allowincell="t""#]
        .map(|flag| (centered_vml_image(flag, r#"gain="19661f" blacklevel="22938f""#), true))
        .into();
    for (flag, outside) in [("0", true), ("false", true), ("1", false)] {
        let picture = r#"<pic:pic><pic:nvPicPr><pic:cNvPr id="13" name="Stamp"/><pic:cNvPicPr/></pic:nvPicPr>
            <pic:blipFill><a:blip r:embed="headerImage"/></pic:blipFill>
            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="3810000" cy="2540000"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic>"#;
        let placement = r#"<wp:positionH relativeFrom="margin"><wp:align>center</wp:align></wp:positionH>
            <wp:positionV relativeFrom="margin"><wp:align>center</wp:align></wp:positionV><wp:extent"#;
        let drawing = inline_drawing("Header background", 13, (3810000, 2540000), PICTURE_NS, picture, None)
            .replace("<wp:inline", &format!(r#"<wp:anchor behindDoc="1" layoutInCell="{flag}""#))
            .replace("</wp:inline>", "</wp:anchor>")
            .replace("<wp:extent", placement)
            .replace("<wp:docPr", "<wp:wrapNone/><wp:docPr");
        entries.push((run(&drawing), outside));
    }
    let picture = ("word/media/swatch.png", COVER_BYTES);
    let hrels = rels(&[("headerImage", "image", "media/swatch.png")]);
    for (r, expected) in entries {
        let contents = table_row(&[basic_paragraph("First"), paragraph(&(r + &words("Last")))]);
        let doc = header_document(&basic_paragraph("Body"), &contents, &[("word/_rels/header1.xml.rels", &hrels), picture]);
        each_generation(doc, 1, |_, value| {
            let table = default_header(value).iter().find_map(|b| b.as_table()).unwrap();
            let frames: Vec<_> = table.rows[0]
                .cells
                .iter()
                .flat_map(|cell| &cell.blocks)
                .filter_map(|b| b.as_para())
                .flat_map(|p| &p.objects)
                .filter_map(|o| o.frame())
                .map(|(_, _, frame)| (frame.outside_cell, frame.wrap))
                .collect();
            assert_eq!(frames, [(expected, Wrap::BehindText)]);
        });
    }
}

#[test]
fn body_cell_vml_picture_stays_in_its_cell() {
    let table = table_row(&[paragraph(&centered_vml_image("", ""))]);
    let output = open_fixture(&docx(&table, &[("headerImage", "image", "media/swatch.png")], &[("word/media/swatch.png", COVER_BYTES)]));
    let first = &output.body[0].as_table().unwrap().rows[0].cells[0];
    let frames: Vec<_> = first
        .blocks
        .iter()
        .filter_map(|block| block.as_para())
        .flat_map(|p| &p.objects)
        .filter_map(|o| o.frame())
        .map(|(_, _, float)| float.outside_cell)
        .collect();
    assert_eq!(frames, [false]);
}

#[test]
fn absolute_vml_text_box_in_header_floats() {
    let square = "position:absolute;margin-left:14pt;margin-top:-5pt;width:1in;height:36pt;z-index:3;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical-relative:top-margin-area;mso-wrap-distance-left:7pt;mso-wrap-distance-bottom:5pt";
    let background = "position:absolute;left:0;margin-left:0pt;margin-top:75pt;width:400pt;height:490.4pt;z-index:-1;mso-position-horizontal-relative:page;mso-position-vertical-relative:page";
    let foreground = "position:absolute;margin-left:1in;margin-top:3pt;width:72pt;height:20pt;z-index:5";
    let make = |tag, attrs, geometry, text, wrap: Option<&str>| {
        let wrapping = wrap.map(|kind| format!(r#"<w10:wrap xmlns:w10="urn:schemas-microsoft-com:office:word" type="{kind}"/>"#)).unwrap_or_default();
        vml_run(&format!(r#"<v:{tag} {attrs} style="{geometry}">{}{wrapping}</v:{tag}>"#, vml_textbox(&basic_paragraph(text))))
    };
    let flow = [
        basic_paragraph("Running title"),
        paragraph(&make("shape", r##"type="#_x0000_t202""##, background, "DEPOSIT COPY", Some("none"))),
        paragraph(
            &(make("rect", "", square, "Floating inset", Some("square"))
                + &make("shape", "", foreground, "Overlay", None)
                + &make("shape", "", "width:70pt;height:23pt", "Flowed text", None)),
        ),
    ]
    .concat();
    let doc = header_document(&basic_paragraph("Body"), &flow, &[]);
    each_generation(doc, 1, |_, current| {
        let objects: Vec<_> = default_header(current).iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).collect();
        let [behind, inset, overlaid, inline] = objects.as_slice() else { panic!("expected four header shapes") };
        let InlineObject::Shape { kind, story, .. } = behind else { panic!("expected header textbox") };
        assert_eq!(*kind, ShapeKind::TextBox);
        let (w, h, a) = behind.frame().unwrap();
        let (iw, ih, b) = inset.frame().unwrap();
        let (_, _, c) = overlaid.frame().unwrap();
        let (_, _, d) = inline.frame().unwrap();
        assert!((w - 400.0).abs() < 0.01 && (h - 490.4).abs() < 0.01);
        assert_eq!((a.wrap, a.h_rel, a.v_rel, a.h_align, a.v_align), (Wrap::BehindText, Anchor::Page, Anchor::Page, None, None));
        assert!(a.x.abs() < 0.01 && (a.y - 75.0).abs() < 0.01);
        assert_eq!(current.parts[&story.unwrap()].blocks[0].as_para().unwrap().text, "DEPOSIT COPY");
        assert_eq!((iw, ih), (72.0, 36.0));
        assert_eq!(
            (b.wrap, b.h_rel, b.h_align, b.v_rel, b.v_align),
            (Wrap::Square, Anchor::Margin, Some(FloatAlign::Center), Anchor::TopMargin, None)
        );
        assert!((b.y + 5.0).abs() < 0.01 && (b.dist - 7.0).abs() < 0.01 && (b.dist_bottom - 5.0).abs() < 0.01);
        assert_eq!((c.wrap, c.h_rel, c.v_rel), (Wrap::InFrontOfText, Anchor::Column, Anchor::Paragraph));
        assert!((c.x - 72.0).abs() < 0.01 && (c.y - 3.0).abs() < 0.01);
        assert_eq!(d.wrap, Wrap::Inline);
    });
}

#[test]
fn hostile_vml_style_values_stay_finite() {
    let pieces = [
        "height:1e31in",
        "position:ABSOLUTE",
        "left:-1e40pt",
        "margin-left:1e40pt",
        "top:",
        "margin-top:NaNpt",
        "width:-8pt",
        "z-index:12121212121212121212121212",
        "mso-position-horizontal:bogus",
        "mso-wrap-distance-left:-4pt",
        "mso-wrap-distance-top:7e9pt",
        ";:;position",
    ]
    .join(";");
    let specimen = format!(r#"<v:shape style="{pieces}">{}</v:shape>"#, vml_textbox("<w:p/>"));
    let doc = read_body(&vml_paragraph(&specimen));
    let InlineObject::Shape { w, h, float, .. } = &doc.body[0].as_para().unwrap().objects[0] else { panic!("missing shape") };
    assert_eq!(float.wrap, Wrap::InFrontOfText);
    assert!([*w, *h, float.x, float.y, float.dist, float.dist_top].into_iter().all(f32::is_finite));
    assert_eq!((float.h_align, float.dist, float.dist_top), (None, 0.0, 1584.0));
}

// Check exported chart parts and embedded object relationships.

const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const PICTURE_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const CHART_XML: &str = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
    <c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numLit><c:ptCount val="2"/>
    <c:pt idx="0"><c:v>8</c:v></c:pt><c:pt idx="1"><c:v>13</c:v></c:pt>
    </c:numLit></c:val></c:ser></c:barChart></c:plotArea></c:chart>
    <c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#;
const WORKBOOK: &str = "PK\u{3}\u{4} workbook stub for preservation testing";
const COLORS_XML: &str = r#"<cs:colorStyle xmlns:cs="http://schemas.microsoft.com/office/drawing/2012/chartStyle" id="15" meth="cycle"/>"#;
const CT_CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const CT_XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
pub(super) const MAIN_CONTENT_TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

pub(super) fn content_types(defaults: &[(&str, &str)], parts: &[(&str, &str)]) -> String {
    let mut xml = String::from(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#);
    for &(extension, mime) in defaults {
        xml += &format!(r#"<Default Extension="{extension}" ContentType="{mime}"/>"#);
    }
    for &(path, mime) in parts {
        xml += &format!(r#"<Override PartName="/{path}" ContentType="{mime}"/>"#);
    }
    xml + "</Types>"
}

fn inline_drawing(name: &str, id: u32, (width, height): (u32, u32), drawing_ns: &str, payload: &str, link: Option<&str>) -> String {
    let click = link.map(|rid| format!(r#"<a:hlinkClick r:id="{rid}"/>"#)).unwrap_or_default();
    format!(
        r#"<w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
        <wp:extent cx="{width}" cy="{height}"/><wp:docPr id="{id}" name="{name}">{click}</wp:docPr>
        <wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="{drawing_ns}">{payload}</a:graphicData></a:graphic>
        </wp:inline></w:drawing>"#
    )
}

fn chart_package(body: &str, links: &[(&str, &str, &str)], leaf: &str, source: &str, mime: &str, pictures: &[(&str, &str)]) -> Vec<u8> {
    let chart_path = format!("word/charts/{leaf}");
    let chart_rels = format!("word/charts/_rels/{leaf}.rels");
    let dependencies = rels(&[
        ("rId2", "http://schemas.microsoft.com/office/2011/relationships/chartColorStyle", "swatches.xml"),
        ("rId1", "package", "../embeddings/ChartData.xlsx"),
    ]);
    let color_path = "word/charts/swatches.xml";
    let types = content_types(
        &[("xml", "application/xml"), ("rels", "application/vnd.openxmlformats-package.relationships+xml"), ("xlsx", CT_XLSX), ("png", "image/png")],
        &[(MAIN_PART, MAIN_CONTENT_TYPE), (&chart_path, mime), (color_path, "application/vnd.ms-office.chartcolorstyle+xml")],
    );
    let mut parts = vec![
        ("[Content_Types].xml", types.as_str()),
        (chart_path.as_str(), source),
        (chart_rels.as_str(), dependencies.as_str()),
        ("word/embeddings/ChartData.xlsx", WORKBOOK),
        (color_path, COLORS_XML),
    ];
    parts.extend_from_slice(pictures);
    docx(body, links, &parts)
}

fn chart_docx() -> Vec<u8> {
    let chart = format!(r#"<c:chart xmlns:c="{CHART_NS}" r:id="plot"/>"#);
    let display = inline_drawing("Quarterly summary", 11, (2743200, 1371600), CHART_NS, &chart, None);
    let body = paragraph(&(words("Forecast") + &run(&display)));
    chart_package(&body, &[("plot", "chart", "charts/chart1.xml")], "chart1.xml", CHART_XML, CT_CHART, &[])
}

type PackageParts = std::collections::BTreeMap<String, Vec<u8>>;

fn unzip(bytes: &[u8]) -> PackageParts {
    use skaf_docs_archive::{Archive, Limits};

    let bounds = Limits::new(10_000, 64 << 20);
    let mut archive = Archive::open(bytes, bounds).expect("open saved package");
    let paths: Vec<_> = archive.names().map(|name| name.into_owned()).collect();
    paths
        .into_iter()
        .map(|path| {
            let data = archive.read(&path, 16 << 20).unwrap_or_else(|e| panic!("read {path}: {e}")).expect("listed part exists");
            (path, data)
        })
        .collect()
}

fn text(files: &PackageParts, name: &str) -> String {
    let bytes = files.get(name).unwrap_or_else(|| panic!("{name} missing. Existing parts: {:?}", files.keys()));
    std::str::from_utf8(bytes).unwrap_or_else(|e| panic!("{name} is not UTF-8: {e}")).to_owned()
}

/// The XML may start at the middle of a document when a test inspects a particular drawing.
fn attr_values(xml: &str, name: &str, key: &str) -> Vec<String> {
    super::border_lines::tags(xml, name)
        .filter_map(|tag| {
            let leaf = format!("<{}/>", tag.trim_end().trim_end_matches('/'));
            let element = skaf_docs_xml::parse(leaf.as_bytes()).unwrap_or_else(|e| panic!("parse saved start tag {tag}: {e}"));
            element.attr(key).map(str::to_owned)
        })
        .collect()
}

fn rel(xml: &str, id: &str) -> (String, String) {
    let relationships = skaf_docs_xml::parse(xml.as_bytes()).expect("parse package relationships");
    let relationship = relationships
        .elements()
        .find(|element| element.name == "Relationship" && element.attr("Id") == Some(id))
        .unwrap_or_else(|| panic!("missing relationship {id}"));
    (relationship.attr("Type").expect("relationship type").into(), relationship.attr("Target").expect("relationship target").into())
}

fn part_at(from_dir: &str, target: &str) -> String {
    use std::path::{Component, Path};

    let mut result = Vec::new();
    let path = Path::new(from_dir).join(target);
    for component in path.components() {
        match component {
            Component::Normal(name) => result.push(name.to_str().expect("fixture paths are UTF-8")),
            Component::ParentDir => {
                result.pop();
            }
            Component::RootDir | Component::CurDir => {}
            Component::Prefix(_) => panic!("an OPC part cannot have a drive prefix"),
        }
    }
    result.join("/")
}

fn check_chart(files: &PackageParts, rid: &str) -> String {
    let relationship_xml = text(files, MAIN_RELS);
    let (chart_type, chart_target) = rel(&relationship_xml, rid);
    assert!(chart_type.ends_with("/chart"), "{chart_type}");
    let name = part_at("word", &chart_target);
    assert_eq!(text(files, &name), CHART_XML);
    let (chart_dir, leaf) = name.rsplit_once('/').expect("chart part's parent folder");
    let dependencies = text(files, &format!("{chart_dir}/_rels/{leaf}.rels"));

    let mut workbook_path = String::new();
    for (rid, role, data) in [("rId1", "/package", WORKBOOK), ("rId2", "/chartColorStyle", COLORS_XML)] {
        let (kind, target) = rel(&dependencies, rid);
        assert!(kind.ends_with(role), "{kind}");
        let path = part_at(chart_dir, &target);
        assert_eq!(files.get(&path).map(Vec::as_slice), Some(data.as_bytes()), "{path}");
        if role == "/package" {
            workbook_path = path;
        }
    }

    let manifest = text(files, "[Content_Types].xml");
    for (path, mime) in [(&name, CT_CHART), (&workbook_path, CT_XLSX)] {
        assert!(manifest.contains(&format!(r#"PartName="/{path}" ContentType="{mime}""#)), "{manifest}");
    }
    name
}

fn graphics(doc: &Document) -> Vec<InlineObject> {
    doc.body
        .iter()
        .filter_map(|block| block.as_para())
        .flat_map(|p| p.objects.iter())
        .filter_map(|obj| match obj {
            InlineObject::Graphic { .. } => Some(obj.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn chart_package_survives_repeated_edit_sessions() {
    let mut doc = open_fixture(&chart_docx());
    for generation in 1..=3 {
        let output = save(&doc);
        let archive = unzip(&output);
        let xml = text(&archive, MAIN_PART);
        let links = attr_values(&xml, "c:chart", "r:id");
        assert_eq!(links.len(), 1, "generation {generation}");
        assert_eq!(check_chart(&archive, &links[0]), "word/charts/chart1.xml");
        assert_eq!(attr_values(&xml, "wp:extent", "cx"), ["2743200"]);
        doc = open_fixture(&output);
        match graphics(&doc).as_slice() {
            [InlineObject::Graphic { w, graphic, .. }] => {
                assert!(graphic.source.is_some() && !graphic.items.is_empty());
                assert_eq!(*w, 216.);
            }
            _ => panic!("chart missing or duplicated on save {generation}"),
        }
    }
}

const CHARTEX_NS: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
const BOX_WHISKER_NS: &str = "http://schemas.microsoft.com/office/drawing/2015/9/8/chartex";
const CHARTEX_XML: &str = r#"<cx:chartSpace xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex">
    <cx:chartData><cx:externalData cx:autoUpdate="0" r:id="rId1"/></cx:chartData>
    <cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="boxWhisker"/></cx:plotAreaRegion></cx:plotArea></cx:chart></cx:chartSpace>"#;
const CT_CHARTEX: &str = "application/vnd.ms-office.chartex+xml";
const CHART_URL: &str = "https://example.com/boxplot-data";
const FALLBACK_PIXELS: &str = "opaque fallback image bytes";

fn chartex_docx(prefix: &str, namespace: &str, clickable: bool) -> Vec<u8> {
    let size = (2743200, 1371600);
    let click = clickable.then_some("chartLink");
    let chart = format!(r#"<cx:chart r:id="advanced" xmlns:cx="{CHARTEX_NS}"/>"#);
    let active = inline_drawing("Chart Quarterly", 21, size, CHARTEX_NS, &chart, click);
    let preview = r#"<pic:pic><pic:nvPicPr><pic:cNvPr name="Chart Preview" id="22"/><pic:cNvPicPr/></pic:nvPicPr>
        <pic:blipFill><a:blip r:embed="preview"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
        <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2743200" cy="1371600"/></a:xfrm>
        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>"#;
    let old = inline_drawing("Chart Preview", 22, size, PICTURE_NS, preview, click);
    let incompatible = if clickable {
        let ns = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
        let rect = r#"<wps:wsp><wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:bodyPr/></wps:wsp>"#;
        let discarded = inline_drawing("Future drawing", 23, (254000, 254000), ns, rect, Some("other"));
        format!(r#"<mc:Choice xmlns:future="urn:skaf:test:future" Requires="future">{discarded}</mc:Choice>"#)
    } else {
        String::new()
    };
    let choices = format!(
        r#"<mc:AlternateContent>{incompatible}
        <mc:Choice xmlns:{prefix}="{namespace}" Requires="{prefix}">{active}</mc:Choice>
        <mc:Fallback>{old}</mc:Fallback></mc:AlternateContent>"#
    );
    let mut links = vec![
        ("advanced", "http://schemas.microsoft.com/office/2014/relationships/chartEx", "charts/chartEx1.xml"),
        ("preview", "image", "media/image1.png"),
    ];
    if clickable {
        links.push(("chartLink", "hyperlink", CHART_URL));
        links.push(("other", "hyperlink", "https://example.com/future"));
    }
    chart_package(
        &paragraph(&(words("Quartiles") + &run(&choices))),
        &links,
        "chartEx1.xml",
        CHARTEX_XML,
        CT_CHARTEX,
        &[("word/media/image1.png", FALLBACK_PIXELS)],
    )
}

#[test]
fn office_2016_chart_keeps_its_chart_part_and_fallback_through_saves() {
    for (prefix, ns) in [("cx1", BOX_WHISKER_NS), ("cx", CHARTEX_NS)] {
        let mut doc = open_fixture(&chartex_docx(prefix, ns, false));
        for _ in 0..2 {
            let drawings = graphics(&doc);
            let [InlineObject::Graphic { w, graphic, .. }] = drawings.as_slice() else { panic!("{prefix} chart missing") };
            assert_eq!(*w, 216.0);
            assert!(
                graphic
                    .items
                    .iter()
                    .any(|item| { matches!(item, skaf_docs_model::graphic::GraphicItem::Image { media, .. } if doc.media.contains_key(media)) })
            );

            let data = save(&doc);
            let files = unzip(&data);
            let content = text(&files, MAIN_PART);
            assert_eq!(attr_values(&content, "mc:Choice", "Requires"), [prefix]);
            assert!(content.contains(&format!(r#"xmlns:{prefix}="{ns}""#)));
            let links = text(&files, MAIN_RELS);
            let [chart] = attr_values(&content, "cx:chart", "r:id").try_into().expect("chart reference");
            let (role, target) = rel(&links, &chart);
            assert!(role.ends_with("/chartEx"));
            let chart = part_at("word", &target);
            let manifest = text(&files, "[Content_Types].xml");
            assert!(manifest.contains(&format!(r#"PartName="/{chart}" ContentType="{CT_CHARTEX}""#)));
            assert_eq!(text(&files, &chart), CHARTEX_XML);
            let (parent, leaf) = chart.rsplit_once('/').expect("chart folder");
            let deps = text(&files, &format!("{parent}/_rels/{leaf}.rels"));
            let (_, book) = rel(&deps, "rId1");
            assert_eq!(text(&files, &part_at(parent, &book)), WORKBOOK);

            let (_, fallback) = content.split_once("<mc:Fallback>").expect("preview branch");
            let [preview] = attr_values(fallback, "a:blip", "r:embed").try_into().expect("preview image");
            let (_, preview_target) = rel(&links, &preview);
            assert_eq!(text(&files, &part_at("word", &preview_target)), FALLBACK_PIXELS);
            assert!(attr_values(&content, "wp:docPr", "name").into_iter().all(|n| n.starts_with("Chart ")));
            doc = open_fixture(&data);
        }
    }
}

#[test]
fn a_link_on_an_office_2016_charts_drawing_is_kept() {
    let mut doc = open_fixture(&chartex_docx("cx1", BOX_WHISKER_NS, true));
    for _ in 0..2 {
        let p = doc.body[0].as_para().unwrap();
        let chart_offset = p
            .object_offsets()
            .into_iter()
            .find(|&offset| matches!(p.object_at(offset), Some(InlineObject::Graphic { .. })))
            .expect("selected chart offset");
        assert_eq!(p.props_of_char(chart_offset).link.as_deref(), Some(CHART_URL));

        let data = save(&doc);
        let files = unzip(&data);
        let content = text(&files, MAIN_PART);
        let [first, preview] = attr_values(&content, "a:hlinkClick", "r:id").try_into().expect("link on chart and preview");
        let links = text(&files, MAIN_RELS);
        for reference in [first, preview] {
            assert_eq!(rel(&links, &reference).1, CHART_URL);
        }
        doc = open_fixture(&data);
    }
}

#[test]
fn resized_office_2016_chart_resizes_its_fallback_too() {
    let mut chart = open_fixture(&chartex_docx("cx1", BOX_WHISKER_NS, false));
    let Block::Text(p) = Arc::make_mut(&mut chart.body[0]) else { panic!("missing chart paragraph") };
    let InlineObject::Graphic { w, h, .. } = &mut p.objects[0] else { panic!("missing chart object") };
    (*w, *h) = (288.0, 144.0);
    let content = super::border_lines::part(&save(&chart), MAIN_PART);
    assert_eq!(attr_values(&content, "wp:extent", "cx"), ["3657600", "3657600"]);
}

#[test]
fn moved_and_copied_chart_keeps_its_parts() {
    let mut doc = open_fixture(&chart_docx());
    let mut objs = graphics(&doc);
    assert_eq!(objs.len(), 1);
    let mut shape = objs.pop().unwrap();
    let InlineObject::Graphic { w, h, float, .. } = &mut shape else { panic!() };
    (*w, *h) = (288.0, 144.0);
    float.wrap = Wrap::Square;
    (float.h_rel, float.v_rel, float.x, float.y) = (Anchor::Page, Anchor::Page, 36.0, 18.0);
    let mut layer = Paragraph::new();
    for object in [shape.clone(), shape] {
        layer.insert_object(layer.len(), object, &Default::default()).unwrap();
    }
    doc.body = vec![skaf_docs_model::para_block(layer)];

    let output = save(&doc);
    let files = unzip(&output);
    let content = text(&files, MAIN_PART);
    assert_eq!(attr_values(&content, "wp:extent", "cx"), ["3657600"; 2]);
    assert_eq!(content.matches("<wp:posOffset>457200</wp:posOffset>").count(), 2);
    let [left, right] = attr_values(&content, "c:chart", "r:id").try_into().expect("two chart references");
    assert_ne!(check_chart(&files, &left), check_chart(&files, &right));

    let copy = open_fixture(&output);
    let objects = graphics(&copy);
    assert_eq!(objects.len(), 2);
    for drawing in objects {
        let InlineObject::Graphic { w, float, graphic, .. } = drawing else { panic!() };
        assert_eq!((w, float.wrap, float.x), (288.0, Wrap::Square, 36.0));
        assert!(graphic.source.is_some() && !graphic.items.is_empty());
    }
}

const OLE_MIME: &str = "application/vnd.openxmlformats-officedocument.oleObject";
const OLE_BYTES: &str = "\u{d0}\u{cf} opaque workbook storage";
const COVER_BYTES: &str = "\u{89}PNG rendering placeholder";

fn ole_fixture(contents: &str, keep_storage: bool) -> Document {
    let types = content_types(&[("png", "image/png"), ("bin", OLE_MIME)], &[]);
    let mut entries = vec![("word/media/cover.png", COVER_BYTES), ("[Content_Types].xml", types.as_str())];
    let mut rels = vec![("cover", "image", "media/cover.png")];
    if keep_storage {
        entries.push(("word/embeddings/data.bin", OLE_BYTES));
        rels.push(("linkedObject", "oleObject", "embeddings/data.bin"));
    }
    open_fixture(&docx(&paragraph(contents), &rels, &entries))
}

fn embedded_content(preview: &str, shape: Option<&str>) -> String {
    let by_shape = shape.map(|id| format!(r#" ShapeID="{id}""#)).unwrap_or_default();
    run(&format!(
        r#"<w:object w:dyaOrig="720" w:dxaOrig="1440">{preview}
        <o:OLEObject Type="Embed" ProgID="Package" DrawAspect="Content" ObjectID="_1000000059"{by_shape} r:id="linkedObject"/>
        </w:object>"#
    ))
}

fn vml_ole(preview_key: &str, transform: &str) -> Document {
    let shape_id = "_x0000_i1043";
    let preview = format!(
        r##"<v:shape id="{shape_id}" type="#_x0000_t75" o:ole="" style="width:72pt;height:36pt{transform}">
        <v:imagedata {preview_key}="cover" o:title=""/>
        </v:shape>"##
    );
    ole_fixture(&embedded_content(&preview, Some(shape_id)), true)
}

fn resize_image(doc: &mut Document, width: f32, height: f32) {
    let InlineObject::Image { w, h, .. } = first_object(doc) else { panic!("expected image preview") };
    (*w, *h) = (width, height);
}

fn verify_ole_part(files: &PackageParts, tag: &str, key: &str, kind: &str, expected: &str) -> String {
    let content = text(files, MAIN_PART);
    let [rid] = attr_values(&content, tag, key).try_into().unwrap_or_else(|_| panic!("missing {tag} {key}"));
    let (relation, destination) = rel(&text(files, MAIN_RELS), &rid);
    assert!(relation.ends_with(kind), "{relation}");
    let path = part_at("word", &destination);
    assert_eq!(files.get(&path).map(Vec::as_slice), Some(expected.as_bytes()));
    path
}

#[test]
fn ole_object_round_trips() {
    let mut doc = vml_ole("r:id", "");
    assert!(matches!(first_object(&mut doc), InlineObject::Image { w: 72.0, ole: Some(_), .. }));
    resize_image(&mut doc, 144.0, 72.0);
    let out = save(&doc);
    let archive = unzip(&out);
    let body = text(&archive, MAIN_PART);
    assert_eq!(attr_values(&body, "v:shape", "style"), ["width:144pt;height:72pt"]);
    let part = verify_ole_part(&archive, "o:OLEObject", "r:id", "/oleObject", OLE_BYTES);
    let manifest = text(&archive, "[Content_Types].xml");
    assert!(manifest.contains(&format!(r#"PartName="/{part}" ContentType="{OLE_MIME}""#)));
    verify_ole_part(&archive, "v:imagedata", "r:id", "/image", COVER_BYTES);
    assert!(!body.contains("<w:drawing>"));
    assert!(matches!(first_object(&mut open_fixture(&out)), InlineObject::Image { w: 144.0, ole: Some(_), .. }));
}

#[test]
fn an_unqualified_relationship_attribute_round_trips() {
    let mut doc = vml_ole("id", "");
    assert!(matches!(first_object(&mut doc), InlineObject::Image { ole: Some(_), .. }));
    let parts = unzip(&save(&doc));
    for (tag, key, kind, data) in [("v:imagedata", "id", "/image", COVER_BYTES), ("o:OLEObject", "r:id", "/oleObject", OLE_BYTES)] {
        verify_ole_part(&parts, tag, key, kind, data);
    }
}

#[test]
fn signature_line_round_trips() {
    let signer = "P. Rivera";
    let role = "Editor";
    let form = format!(
        r##"<v:shapetype id="_x0000_t75" o:spt="75" coordsize="21600,21600" o:preferrelative="t"
        filled="f" stroked="f" path="m@4@5l@4@11@9@11@9@5xe"><v:path o:extrusionok="f" gradientshapeok="t" o:connecttype="rect"/>
        <o:lock v:ext="edit" aspectratio="t"/></v:shapetype>
        <v:shape id="_x0000_i1035" type="#_x0000_t75" alt="Approval line" style="width:192pt;height:96pt">
        <v:imagedata r:id="cover" o:title=""/><o:lock v:ext="edit" ungrouping="t" rotation="t" cropping="t" verticies="t" text="t" grouping="t"/>
        <o:signatureline v:ext="edit" id="{{00000000-0000-0000-0000-000000000015}}" provid="{{00000000-0000-0000-0000-000000000000}}"
        o:suggestedsigner="{signer}" o:suggestedsigner2="{role}" showsigndate="f" issignatureline="t"/>
        </v:shape>"##
    );
    let preview = r#"<v:shape style="width:72pt;height:36pt" alt="Preview"><v:imagedata r:id="cover" o:title=""/></v:shape>"#;
    let as_vml = |content: &str| run(&format!("<w:pict>{content}</w:pict>"));
    let mut doc = ole_fixture(&(as_vml(&form) + &as_vml(preview)), false);
    let objects = &doc.body[0].as_para().unwrap().objects;
    let [InlineObject::Image { w, alt, ole: Some(_), .. }, InlineObject::Image { ole: None, .. }] = objects.as_slice() else {
        panic!("expected one signature line and one picture");
    };
    assert_eq!((*w, alt.as_str()), (192.0, "Approval line"));
    resize_image(&mut doc, 144.0, 72.0);
    let bytes = save(&doc);
    let parts = unzip(&bytes);
    let xml = text(&parts, MAIN_PART);
    for (tag, attr, value) in [
        ("o:signatureline", "o:suggestedsigner", signer),
        ("o:signatureline", "o:suggestedsigner2", role),
        ("v:shape", "style", "width:144pt;height:72pt"),
        ("v:shapetype", "id", "_x0000_t75"),
    ] {
        assert_eq!(attr_values(&xml, tag, attr), [value]);
    }
    verify_ole_part(&parts, "v:imagedata", "r:id", "/image", COVER_BYTES);
    assert_eq!(xml.matches("<w:drawing>").count(), 1);
    assert!(matches!(first_object(&mut open_fixture(&bytes)), InlineObject::Image { w: 144.0, ole: Some(_), .. }));
}

#[test]
fn hostile_embedded_relationships_stay_bounded() {
    let dependencies = rels(&[
        ("rId1", "package", "chart1.xml"),
        ("rId2", "document", "../document.xml"),
        ("rId3", "relationships", "../_rels/document.xml.rels"),
        ("rId4", "package", "unavailable.bin"),
        ("rId4", "chart", "chart1.xml"),
    ]);
    let references = ["present", "unbound"].map(|rid| {
        run(&inline_drawing("Expense chart", 17, (2743200, 1371600), CHART_NS, &format!(r#"<c:chart xmlns:c="{CHART_NS}" r:id="{rid}"/>"#), None))
    });
    let bytes = docx(
        &paragraph(&references.concat()),
        &[("present", "chart", "charts/chart1.xml")],
        &[("word/charts/chart1.xml", CHART_XML), ("word/charts/_rels/chart1.xml.rels", &dependencies)],
    );
    let doc = open_fixture(&bytes);
    let sources: Vec<_> = graphics(&doc).iter().map(|o| matches!(o, InlineObject::Graphic { graphic, .. } if graphic.source.is_some())).collect();
    assert_eq!(sources, [true, false]);
    let parts = unzip(&save(&doc));
    let [chart] = attr_values(&text(&parts, MAIN_PART), "c:chart", "r:id").try_into().expect("one chart reference");
    let path = part_at("word", &rel(&text(&parts, MAIN_RELS), &chart).1);
    assert_eq!(text(&parts, &path), CHART_XML);
    let edges = text(&parts, "word/charts/_rels/chart1.xml.rels");
    assert_eq!(rel(&edges, "rId1").1, "chart1.xml");
    assert!(edges.matches(r#"Id="rId4""#).count() <= 1);
    assert!(!edges.contains("document.xml") && !edges.contains("unavailable.bin"));
    assert_eq!(parts.keys().filter(|key| key.starts_with("word/charts/") && !key.contains("_rels")).count(), 1);
}

#[test]
fn word_group_with_nested_group() {
    fn frame((x, y, w, h): (u32, u32, u32, u32), relative: Option<(u32, u32, u32, u32)>) -> String {
        let child = relative.map(|(x, y, w, h)| format!(r#"<a:chOff x="{x}" y="{y}"/><a:chExt cx="{w}" cy="{h}"/>"#)).unwrap_or_default();
        format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/>{child}</a:xfrm>"#)
    }
    let shape = |id, preset, frame| {
        format!(
            r#"<wps:wsp><wps:cNvPr id="{id}" name="{preset}"/><wps:cNvSpPr/>
        <wps:spPr>{frame}<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom></wps:spPr><wps:bodyPr/></wps:wsp>"#
        )
    };
    let width = 2540000;
    let height = 1270000;
    let outer = frame((0, 0, width, height), Some((127000, 127000, width, height)));
    let inner = frame((1397000, 762000, 1270000, 635000), Some((0, 0, width, height)));
    let rect = shape(31, "rect", frame((127000, 127000, 1270000, 635000), None));
    let oval = shape(32, "ellipse", frame((254000, 254000, 508000, 254000), None));
    let content = format!(
        "<wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr>{outer}</wpg:grpSpPr>{rect}<wpg:grpSp><wpg:cNvGrpSpPr/><wpg:grpSpPr>{inner}</wpg:grpSpPr>{oval}</wpg:grpSp></wpg:wgp>",
    );
    let docpr = r#"<wp:wrapSquare wrapText="bothSides"/><wp:docPr"#;
    let drawing =
        inline_drawing("Nested panel", 30, (width, height), GROUP_URI, &content, None).replace("wp:inline", "wp:anchor").replace("<wp:docPr", docpr);
    let doc = read_body(&paragraph(&run(&alternate("wpg", &drawing, "<w:pict/>"))));
    let InlineObject::Group { w, h, ch_w, ch_h, children, float, .. } = &doc.body[0].as_para().unwrap().objects[0] else { panic!("expected group") };
    assert_eq!((*w, *h, *ch_w, *ch_h, float.wrap), (200.0, 100.0, 200.0, 100.0, Wrap::Square));
    let mapped: Vec<_> = children
        .iter()
        .map(|child| {
            let InlineObject::Shape { kind, w, h, .. } = child.obj else { panic!("expected flattened shapes") };
            (child.x, child.y, kind, w, h)
        })
        .collect();
    assert_eq!(mapped, [(0.0, 0.0, ShapeKind::Rectangle, 100.0, 50.0), (110.0, 60.0, ShapeKind::Ellipse, 20.0, 10.0)]);
}

fn first_object(doc: &mut Document) -> &mut InlineObject {
    let Block::Text(line) = Arc::make_mut(&mut doc.body[0]) else { panic!("fixture opens with a paragraph") };
    &mut line.objects[0]
}

#[test]
fn rotated_ole_objects_round_trip() {
    use skaf_docs_geom::Spin;
    let spin = |obj: &InlineObject| obj.frame().unwrap().2.spin();
    let mut legacy = vml_ole("r:id", ";rotation:30;flip:x");
    assert_eq!(spin(first_object(&mut legacy)), Spin::new(30.0, true, false));
    let rotated = Spin::new(45.0, false, true);
    first_object(&mut legacy).float_mut().unwrap().set_spin(rotated);
    let saved = save(&legacy);
    let xml = super::border_lines::part(&saved, MAIN_PART);
    assert_eq!(attr_values(&xml, "v:shape", "style"), ["width:72pt;height:36pt;rotation:45;flip:y"]);
    let mut reopened = open_fixture(&saved);
    let source = first_object(&mut reopened);
    assert!(matches!(source, InlineObject::Image { ole: Some(_), .. }));
    assert_eq!(spin(source), rotated);

    let picture = r#"<pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="Preview"/><pic:cNvPicPr/></pic:nvPicPr>
        <pic:blipFill><a:blip r:embed="cover"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
        <pic:spPr><a:xfrm flipH="1"><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>"#;
    let modern = inline_drawing("Embedded preview", 16, (914400, 457200), PICTURE_NS, picture, None);
    let mut doc = ole_fixture(&embedded_content(&modern, None), true);
    assert_eq!(spin(first_object(&mut doc)), Spin::new(0.0, true, false));
    let expected = Spin::new(90.0, true, false);
    first_object(&mut doc).float_mut().unwrap().set_spin(expected);
    let saved = save(&doc);
    let xml = super::border_lines::part(&saved, MAIN_PART);
    for (tag, key, value) in [("a:xfrm", "rot", "5400000"), ("a:xfrm", "flipH", "1"), ("wp:effectExtent", "l", "0"), ("wp:effectExtent", "t", "0")] {
        assert_eq!(attr_values(&xml, tag, key), [value]);
    }
    let mut reopened = open_fixture(&saved);
    let picture = first_object(&mut reopened);
    assert!(matches!(picture, InlineObject::Image { ole: Some(_), .. }));
    assert_eq!(spin(picture), expected);
    assert_eq!(picture.frame().unwrap().2.effect, [0.0; 4]);
}

fn tracked_properties(kind: &str, id: &str, author: &str, date: Option<&str>, former: &str) -> String {
    let stamp = date.map(|value| format!(r#" w:date="{value}""#)).unwrap_or_default();
    format!(r#"<w:{kind}Change w:id="{id}" w:author="{author}"{stamp}><w:{kind}>{former}</w:{kind}></w:{kind}Change>"#)
}

#[test]
fn formatting_revisions_round_trip() {
    let date = "2025-03-21T12:00:00Z";
    let save_state = |kind, id, name, value| tracked_properties(kind, id, name, Some(date), value);
    let head = run(r#"<w:t xml:space="preserve">Before </w:t>"#);
    let heavy = formatted_run(&("<w:b/>".to_owned() + &save_state("rPr", "25", "Mara", "")), "strong");
    let nested = "<w:i/><w:sz w:val=\"24\"/>".to_owned() + &tracked_properties("rPr", "72", "Nested", None, "");
    let tail = formatted_run(&(r#"<w:sz w:val="32"/>"#.to_owned() + &tracked_properties("rPr", "99999999991", "Joel", None, &nested)), " after");
    let first = paragraph(&(head + &heavy + &tail));
    let numbering = format!(
        r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="6"/>
        <w:numberingChange w:id="26" w:author="Mara" w:date="{date}" w:original="A."/></w:numPr>"#
    );
    let mark = format!("<w:rPr><w:i/>{}</w:rPr>", save_state("rPr", "27", "Mara", ""));
    let prior = save_state("pPr", "28", "Mara", r#"<w:ind w:left="840"/>"#);
    let second = paragraph_with(&format!(r#"{numbering}<w:jc w:val="center"/>{mark}{prior}"#), "Centred");
    let width = r#"<w:tblW w:w="0" w:type="auto"/>"#;
    let table_change = tracked_properties("tblPr", "29", "Joel", None, width);
    let row_change = tracked_properties("trPr", "30", "Joel", None, "");
    let cell_width = r#"<w:tcW w:type="dxa" w:w="2300"/>"#;
    let cell_change = tracked_properties("tcPr", "31", "Joel", None, cell_width);
    let table = format!(
        r#"<w:tbl><w:tblPr>{width}<w:jc w:val="center"/>{table_change}</w:tblPr><w:tblGrid><w:gridCol w:w="2300"/></w:tblGrid>
        <w:tr><w:trPr><w:cantSplit/>{row_change}</w:trPr><w:tc><w:tcPr>{cell_width}<w:shd w:val="clear" w:color="auto" w:fill="EEDD99"/>{cell_change}</w:tcPr>
        {}</w:tc></w:tr></w:tbl>"#,
        basic_paragraph("Notes")
    );
    let page_change = tracked_properties("sectPr", "32", "Eli", Some("2025-03-22T12:00:00Z"), r#"<w:pgSz w:w="12240" w:h="15840"/>"#);
    let page = format!(r#"<w:p/><w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/>{page_change}</w:sectPr>"#);
    let doc = read_body(&(first + &second + &table + &page));

    let p = paras(&doc);
    let runs: Vec<_> = p[0].run_ranges().map(|(_, formatting)| formatting).collect();
    let [plain, bold, end] = runs.as_slice() else { panic!("expected three runs") };
    assert!(plain.fmt_change.is_none());
    let heavy = bold.fmt_change.as_deref().unwrap();
    let author = &doc.revisions[heavy.edit.revision as usize];
    assert_eq!((author.kind, author.author.as_str(), author.timing.local.as_str()), (RevisionKind::Format, "Mara", date));
    assert_eq!((bold.bold, heavy.edit.previous.bold), (Some(true), None));
    let original = &end.fmt_change.as_deref().unwrap().edit.previous;
    assert_eq!((original.italic, original.size, original.fmt_change.is_none()), (Some(true), Some(12.0), true));

    let layout = &p[1].props;
    let old = &layout.fmt_change.as_deref().unwrap().edit.previous;
    assert_eq!((layout.align, old.align, old.indent_left), (Some(Align::Center), None, Some(42.0)));
    assert_eq!(layout.num_change.as_deref().unwrap().edit.previous, "A.");
    assert!(p[1].mark.fmt_change.is_some());
    let table = doc.body[2].as_table().unwrap();
    let first_row = &table.rows[0];
    assert_eq!(table.props.fmt_change.as_deref().map(|format| format.edit.previous.align), Some(None));
    assert_eq!(first_row.props.fmt_change.as_deref().map(|format| format.edit.previous.cant_split), Some(false));
    assert_eq!(first_row.cells[0].props.fmt_change.as_deref().map(|format| format.edit.previous.shading), Some(None));
    let sect = &doc.last_section;
    let prior = sect.fmt_change.as_deref().unwrap();
    assert_eq!((sect.landscape, prior.edit.previous.landscape), (true, false));
    assert_eq!(doc.revisions[prior.edit.revision as usize].author, "Eli");

    let bytes = save(&doc);
    let xml = super::border_lines::part(&bytes, MAIN_PART);
    let root = skaf_docs_xml::parse(xml.as_bytes()).expect("saved XML");
    for loc in ["rPr", "pPr", "tblPr", "trPr", "tcPr", "sectPr"] {
        let parent = format!("w:{loc}");
        let change = format!("w:{loc}Change");
        let nodes: Vec<_> = root.descendants().filter(|el| el.is(&parent) && el.child(&change).is_some()).collect();
        assert!(!nodes.is_empty(), "expected revision under {parent}");
        for n in nodes {
            let last = n.elements().last().unwrap();
            assert_eq!(last.name, change);
            assert!(last.attr("w:id").is_some());
        }
    }
    let numbered = root.descendants().find(|e| e.is("w:numPr") && e.child("w:numberingChange").is_some()).unwrap();
    assert_eq!(numbered.elements().last().unwrap().attr("w:original"), Some("A."));
    let heavy = root.descendants().find(|e| e.is("w:rPr") && e.child("w:b").is_some()).unwrap();
    assert_eq!(heavy.elements().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["w:b", "w:rPrChange"]);
    assert!(!xml.contains("<w:bCs"));
    let back = open_fixture(&bytes);
    assert_eq!(back.body, doc.body);
    assert_eq!(back.last_section, doc.last_section);
    assert_eq!(back.revisions, doc.revisions);
}

fn themed_docx(body: &str, styles: &str, settings: Option<&str>) -> Document {
    let palette = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "44546A"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("accent3", "A5A5A5"),
        ("accent4", "FFC000"),
        ("accent5", "5B9BD5"),
        ("accent6", "70AD47"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ];
    let scheme = palette
        .map(|(name, color)| {
            let pigment = match name {
                "dk1" => format!(r#"<a:sysClr val="windowText" lastClr="{color}"/>"#),
                "lt1" => format!(r#"<a:sysClr val="window" lastClr="{color}"/>"#),
                _ => format!(r#"<a:srgbClr val="{color}"/>"#),
            };
            format!("<a:{name}>{pigment}</a:{name}>")
        })
        .concat();
    let theme = format!(
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Fixture">
        <a:themeElements><a:clrScheme name="Swatches">{scheme}</a:clrScheme>
        <a:fontScheme name="Families"><a:majorFont><a:latin typeface="Major Face"/></a:majorFont>
        <a:minorFont><a:latin typeface="Minor Face"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#
    );
    let normal = r#"<w:style w:styleId="Normal" w:type="paragraph" w:default="1"><w:name w:val="Normal"/></w:style>"#;
    let style_part = word_part("styles", &format!("{normal}{styles}"));
    let mut links = vec![("theme", "theme", "theme/fixture.xml"), ("styles", "styles", "styles.xml")];
    let mut entries = vec![("word/theme/fixture.xml", theme.as_str()), ("word/styles.xml", style_part.as_str())];
    let settings = settings.map(|inner| word_part("settings", inner));
    if let Some(src) = &settings {
        links.push(("settings", "settings", "settings.xml"));
        entries.push((SETTINGS_PART, src));
    }
    open_fixture(&docx(body, &links, &entries))
}

fn assert_rgb_near(actual: Option<Rgb>, expected: Rgb) {
    let Rgb(r, g, b) = actual.expect("expected RGB color");
    let differences = [r.abs_diff(expected.0), g.abs_diff(expected.1), b.abs_diff(expected.2)];
    assert!(differences.into_iter().all(|d| d <= 1), "actual {actual:?}, expected {expected:?}");
}

fn rgb_value(color: Option<TextColor>) -> Option<Rgb> {
    if let Some(TextColor(Some(rgb))) = color { Some(rgb) } else { None }
}

#[test]
fn theme_colour_wins_over_the_fixed_colour() {
    let title = r#"<w:style w:styleId="Heading1" w:type="paragraph"><w:name w:val="heading 1"/>
        <w:rPr><w:color w:themeShade="BF" w:themeColor="accent1" w:val="882200"/>
        <w:u w:themeColor="accent2" w:color="112233" w:val="single"/></w:rPr></w:style>"#;
    let adjustments = [
        ("accent1", "themeTint", "99", Rgb(0x8E, 0xAA, 0xDB)),
        ("accent2", "themeShade", "BF", Rgb(0xC4, 0x59, 0x11)),
        ("accent1", "themeTint", "33", Rgb(0xD9, 0xE2, 0xF3)),
        ("accent1", "themeShade", "7F", Rgb(0x1F, 0x37, 0x63)),
        ("accent1", "themeTint", "66", Rgb(0xB4, 0xC6, 0xE7)),
    ];
    let mut samples = adjustments
        .iter()
        .enumerate()
        .map(|(i, &(theme, attr, strength, _))| {
            formatted_run(&format!(r#"<w:color w:themeColor="{theme}" w:{attr}="{strength}" w:val="111111"/>"#), &i.to_string())
        })
        .collect::<String>();
    samples += &formatted_run(r#"<w:color w:themeColor="text2" w:val="000000"/>"#, "X");
    samples += &formatted_run(r#"<w:color w:themeColor="hyperlink" w:val="auto"/>"#, "Y");
    samples += &formatted_run(r#"<w:shd w:val="clear" w:color="auto" w:themeFill="accent2" w:themeFillTint="33" w:fill="000000"/>"#, "Z");
    let doc = themed_docx(&(styled_paragraph("Heading1", &words("Legend")) + &paragraph(&samples)), title, None);
    let style = &doc.styles.get("Heading1").unwrap().chr;
    let p = doc.body[1].as_para().unwrap();
    assert_eq!(style.color, Some(TextColor::explicit(Rgb(0x2F, 0x54, 0x96))));
    assert_eq!(style.underline_color, Some(Rgb(0xED, 0x7D, 0x31)));
    for (i, (_, _, _, expected)) in adjustments.into_iter().enumerate() {
        assert_rgb_near(rgb_value(p.props_of_char(i).color), expected);
    }
    assert_eq!(rgb_value(p.props_of_char(5).color), Some(Rgb(0x44, 0x54, 0x6A)));
    assert_eq!(rgb_value(p.props_of_char(6).color), Some(Rgb(0x05, 0x63, 0xC1)));
    assert_rgb_near(p.props_of_char(7).shading, Rgb(0xFB, 0xE4, 0xD5));
}

#[test]
fn nil_shading_paints_no_fill() {
    let cell = |kind| format!(r#"<w:tc><w:tcPr><w:shd w:color="auto" w:fill="B01020" w:val="{kind}"/></w:tcPr><w:p/></w:tc>"#);
    let table = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="500"/><w:gridCol w:w="1800"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>"#,
        cell("nil"),
        cell("clear")
    );
    let line = paragraph(
        &(r#"<w:pPr><w:shd w:themeFill="accent2" w:fill="B01020" w:val="nil"/></w:pPr>"#.to_owned()
            + &formatted_run(r#"<w:shd w:color="B01020" w:fill="B01020" w:val="nil"/>"#, "Transparent")),
    );
    let doc = read_body(&(table + &line));
    let cells = &doc.body[0].as_table().unwrap().rows[0].cells;
    let fills: Vec<_> = cells.iter().map(|c| c.props.shading).collect();
    assert_eq!(fills, [None, Some(Rgb(0xB0, 0x10, 0x20))]);
    let p = doc.body[1].as_para().unwrap();
    assert_eq!((p.props.shading, p.props_of_char(0).shading), (None, None));
}

fn themed_edge(name: &str, fixed: &str, attrs: &str) -> String {
    format!(r#"<w:{name} {attrs} w:color="{fixed}" w:val="single" w:sz="4"/>"#)
}

#[test]
fn border_theme_colour_wins_over_the_fixed_colour() {
    let top = |theme: &str| themed_edge("top", "111111", &format!(r#"w:themeColor="{theme}""#));
    let left = themed_edge("left", "BB5522", "");
    let run_border = themed_edge("bdr", "auto", r#"w:themeColor="accent2""#);
    let p = paragraph(&(format!("<w:pPr><w:pBdr>{}{left}</w:pBdr></w:pPr>", top("background1")) + &formatted_run(&run_border, "Example")));
    let green = themed_edge("left", "782200", r#"w:themeColor="accent6" w:themeShade="BF""#);
    let grid = format!(
        r#"<w:tbl><w:tblPr><w:tblBorders>{}</w:tblBorders></w:tblPr>
        <w:tblGrid><w:gridCol w:w="1960"/></w:tblGrid>
        <w:tr><w:tc><w:tcPr><w:tcBorders>{green}</w:tcBorders></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#,
        top("accent1")
    );
    let section = format!("<w:p/><w:sectPr><w:pgBorders>{}</w:pgBorders></w:sectPr>", top("text2"));
    let style_edge = themed_edge("bottom", "000000", r#"w:themeColor="accent3""#);
    let definition = format!(
        r#"<w:style w:styleId="ReportGrid" w:type="table"><w:name w:val="ReportGrid"/>
        <w:tblPr><w:tblBorders>{style_edge}</w:tblBorders></w:tblPr></w:style>"#
    );
    let doc = themed_docx(&(p + &grid + &section), &definition, None);

    let paragraph = doc.body[0].as_para().unwrap();
    let table = doc.body[1].as_table().unwrap();
    let edges = paragraph.props.borders.unwrap();
    let style = doc.styles.get("ReportGrid").unwrap().table.as_ref().unwrap();
    let sources = [
        (edges.outer[0], Rgb(255, 255, 255)),
        (edges.outer[3], Rgb(187, 85, 34)),
        (paragraph.props_of_char(0).border, Rgb(237, 125, 49)),
        (table.props.borders.unwrap().outer[0], Rgb(68, 114, 196)),
        (doc.last_section.page_borders.unwrap().outer[0], Rgb(68, 84, 106)),
        (style.borders.unwrap().outer[2], Rgb(165, 165, 165)),
    ];
    for (edge, rgb) in sources {
        assert_eq!(edge.and_then(|b| b.color), Some(rgb));
    }
    let paint = table.rows[0].cells[0].props.borders.unwrap().outer[3].unwrap().color;
    assert_rgb_near(paint, Rgb(83, 129, 53));
}

#[test]
fn theme_tint_wins_over_theme_shade() {
    let transforms = r#"w:themeShade="7F" w:themeTint="99" w:themeColor="accent1""#;
    let top = themed_edge("top", "900000", transforms);
    let border = themed_edge("bdr", "900000", transforms);
    let color = format!(r#"<w:color {transforms} w:val="900000"/>"#);
    let shade = r#"<w:shd w:themeFill="accent1" w:themeFillShade="7F" w:themeFillTint="99" w:val="clear" w:color="auto" w:fill="900000"/>"#;
    let styled = formatted_run(&(border + &color + shade), "Tint sample");
    let body = paragraph(&(format!("<w:pPr><w:pBdr>{top}</w:pBdr></w:pPr>") + &styled));
    let doc = themed_docx(&body, "", None);
    let p = doc.body[0].as_para().unwrap();
    let formatting = p.props_of_char(0);
    for paint in [
        rgb_value(formatting.color),
        formatting.border.and_then(|edge| edge.color),
        p.props.borders.unwrap().outer[0].and_then(|edge| edge.color),
        formatting.shading,
    ] {
        assert_rgb_near(paint, Rgb(142, 170, 219));
    }
}

#[test]
fn theme_colours_follow_the_colour_scheme_mapping() {
    let definition = r#"<w:style w:styleId="MapProbe" w:type="character"><w:name w:val="MapProbe"/>
        <w:rPr><w:color w:val="FFFFFF" w:themeColor="text1"/></w:rPr></w:style>"#;
    let body = paragraph(
        &[
            formatted_run(r#"<w:rStyle w:val="MapProbe"/>"#, "S"),
            formatted_run(r#"<w:color w:val="FFFFFF" w:themeColor="background1"/>"#, "B"),
            formatted_run(r#"<w:color w:val="FFFFFF" w:themeColor="dark1"/>"#, "D"),
        ]
        .concat(),
    );
    let mapping = r#"<w:clrSchemeMapping w:t1="accent2" w:bg1="dark1" w:bg2="light2" w:t2="dark2" w:accent1="accent1" w:accent2="accent2" w:accent3="accent3" w:accent4="accent4" w:accent5="accent5" w:accent6="accent6" w:hyperlink="hyperlink" w:followedHyperlink="followedHyperlink"/>"#;
    let doc = themed_docx(&body, definition, Some(mapping));
    let p = doc.body[0].as_para().unwrap();
    assert_eq!(rgb_value(doc.styles.get("MapProbe").unwrap().chr.color), Some(Rgb(237, 125, 49)));
    assert_eq!([1, 2].map(|i| rgb_value(p.props_of_char(i).color)), [Some(Rgb(0, 0, 0)); 2], "background mapping and direct palette name",);
}

#[test]
fn theme_colour_without_a_theme_keeps_the_fixed_colour() {
    let body = paragraph(&formatted_run(r#"<w:color w:themeShade="BF" w:themeColor="accent1" w:val="009933"/>"#, "Unresolved theme reference"));
    let doc = read_body(&body);
    let color = doc.body[0].as_para().unwrap().props_of_char(0).color;
    assert_eq!(rgb_value(color), Some(Rgb(0, 153, 51)));
}

#[test]
fn underline_without_a_val_draws_no_underline() {
    let runs = [formatted_run(r#"<w:u w:val="single"/>"#, "X"), formatted_run(r#"<w:u w:color="DD3366"/>"#, "Y"), words("Z")].concat();
    each_generation(read_body(&paragraph(&runs)), 1, |_, doc| {
        let p = doc.body[0].as_para().unwrap();
        let values = [0, 1, 2].map(|i| p.props_of_char(i).underline);
        assert_eq!(values, [Some(Underline::Single), None, None]);
        assert_eq!(p.props_of_char(1).underline_color, Some(Rgb(221, 51, 102)));
    });
}

#[test]
fn theme_font_wins_over_the_fixed_font() {
    let header = r#"<w:style w:styleId="Heading1" w:type="paragraph"><w:name w:val="heading 1"/>
        <w:rPr><w:rFonts w:asciiTheme="majorHAnsi" w:hAnsiTheme="majorHAnsi" w:ascii="Cambria" w:hAnsi="Cambria"/></w:rPr></w:style>"#;
    let variants = [
        (r#"w:hAnsi="Verdana" w:hAnsiTheme="minorHAnsi""#, "Minor Face"),
        (r#"w:ascii="Verdana" w:asciiTheme="minorHAnsi""#, "Minor Face"),
        (r#"w:ascii="Verdana" w:hAnsiTheme="majorHAnsi""#, "Verdana"),
    ];
    let fragments = variants.map(|(attr, _)| formatted_run(&format!("<w:rFonts {attr}/>"), "X")).concat();
    let doc = themed_docx(&(styled_paragraph("Heading1", &words("Title")) + &paragraph(&fragments)), header, None);
    assert_eq!(doc.styles.get("Heading1").unwrap().chr.font.as_deref(), Some("Major Face"));
    for (index, (_, expected)) in variants.into_iter().enumerate() {
        assert_eq!(doc.body[1].as_para().unwrap().props_of_char(index).font.as_deref(), Some(expected));
    }
}

#[test]
fn move_revisions_round_trip() {
    let stamp = r#"w:author="Etta" w:date="2025-03-24T00:00:00Z""#;
    let action = |tag, id, contents: &str, person| format!(r#"<w:{tag} w:id="{id}" {person}>{contents}</w:{tag}>"#);
    let start = |tag, id, name, person| format!(r#"<w:{tag}RangeStart w:id="{id}" w:name="{name}" {person}/>"#);
    let finish = |tag, id| format!(r#"<w:{tag}RangeEnd w:id="{id}"/>"#);
    let label = "Relocated paragraph";
    let mark = format!(r#"<w:pPr><w:rPr><w:moveTo w:id="11" {stamp}/></w:rPr></w:pPr>"#);
    let inserted =
        paragraph(&(mark + &start("moveTo", 12, "layoutMove", stamp) + &action("moveTo", 13, &words(label), stamp))) + &finish("moveTo", 12);
    let cut = paragraph(
        &(run(r#"<w:t xml:space="preserve">Unchanged. </w:t>"#)
            + &start("moveFrom", 14, "layoutMove", stamp)
            + &action("moveFrom", 15, &words(label), stamp)
            + &finish("moveFrom", 14)),
    );
    let wrong = r#"w:author="Cal""#;
    let unmatched = paragraph(
        &[
            start("moveFrom", 16, "noArrival", wrong),
            action("moveFrom", 17, &words("No recipient"), wrong),
            finish("moveFrom", 16),
            start("moveTo", 18, "startsOnly", wrong),
            action("moveTo", 19, &words("No terminator"), wrong),
            action("moveTo", 20, &words("Missing opening"), r#"w:author="Eli""#),
            finish("moveFrom", 888),
        ]
        .concat(),
    );
    let doc = read_body(&(inserted + &cut + &unmatched));
    let bytes = save(&doc);
    let xml = super::border_lines::part(&bytes, MAIN_PART);
    for direction in ["moveFrom", "moveTo"] {
        let start = format!("w:{direction}RangeStart");
        let end = format!("w:{direction}RangeEnd");
        assert_eq!(attr_values(&xml, &start, "w:name"), ["layoutMove"]);
        assert_eq!(attr_values(&xml, &start, "w:id"), attr_values(&xml, &end, "w:id"));
    }
    assert_eq!(attr_values(&xml, "w:moveToRangeStart", "w:author"), ["Etta"]);
    assert!(xml.contains("<w:moveFrom "));
    assert!(!xml.contains(r#"<w:delText xml:space="preserve">Relocated"#));
    let (_, moved) = xml.split_once("<w:moveToRangeStart").unwrap();
    assert!(moved.split_once("<w:moveToRangeEnd").unwrap().0.contains("</w:p>"));

    for copy in [doc, open_fixture(&bytes)] {
        let p = paras(&copy);
        assert_eq!(copy.move_name(p[0].mark.ins), Some("layoutMove"));
        let moving_in = p[0].runs[0].props.ins;
        let moving_out = p[1].run_ranges().find_map(|(_, style)| style.del);
        for (id, expected) in [(moving_in, RevisionKind::Insert), (moving_out, RevisionKind::Delete)] {
            assert_eq!(copy.move_name(id), Some("layoutMove"));
            assert_eq!(copy.revisions[id.unwrap() as usize].kind, expected);
        }
        assert_eq!(copy.revisions[moving_out.unwrap() as usize].author, "Etta");
        for (span, run) in p[2].run_ranges() {
            let id = run.ins.or(run.del);
            assert!(id.is_some(), "keep revision for {span:?}");
            assert_eq!(copy.move_name(id), None, "{span:?}");
        }
    }
}

fn footnote_fixture(body: &str, notes: &str) -> Document {
    let part = word_part("footnotes", notes);
    open_fixture(&docx(body, &[("footnotes", "footnotes", "footnotes.xml")], &[("word/footnotes.xml", &part)]))
}

#[test]
fn note_separators_and_continuation_notice_round_trip() {
    let visible = [("separator", -1), ("continuationSeparator", 0), ("continuationNotice", 1)];
    let note_runs = [
        paragraph(r#"<w:pPr><w:spacing w:after="0"/></w:pPr><w:r><w:separator/></w:r>"#),
        paragraph(&(run(r#"<w:t xml:space="preserve">Next page: </w:t>"#) + &run("<w:continuationSeparator/>"))),
        paragraph_with(r#"<w:jc w:val="right"/>"#, "Continued below"),
    ];
    let mut notes = visible
        .into_iter()
        .zip(note_runs)
        .map(|((kind, id), p)| note_fragment("footnote", id, &format!(r#" w:type="{kind}""#), &p))
        .collect::<String>();
    notes += &numbered_note("footnote", "Footnote", 2, "Additional detail.");
    let body = paragraph(&(words("Reference text") + &run(r#"<w:footnoteReference w:id="2"/>"#)));
    let doc = footnote_fixture(&body, &notes);
    let output = save(&doc);
    let files = unzip(&output);
    let xml = text(&files, "word/footnotes.xml");
    assert_eq!(attr_values(&xml, "w:footnote", "w:id"), ["-1", "0", "1", "2"]);
    assert_eq!(attr_values(&xml, "w:footnote", "w:type"), visible.map(|(kind, _)| kind));
    assert_eq!(attr_values(&text(&files, MAIN_PART), "w:footnoteReference", "w:id"), ["2"]);
    assert_eq!(attr_values(&text(&files, SETTINGS_PART), "w:footnote", "w:id"), ["-1", "0", "1"]);
    for copy in [doc, open_fixture(&output)] {
        let separators = &copy.footnote_separators;
        let paragraph = |blocks: &Option<skaf_docs_model::Blocks>| blocks.as_ref().unwrap()[0].as_para().unwrap().clone();
        let rule = paragraph(&separators.separator);
        let continued = paragraph(&separators.continuation_separator);
        let notice = paragraph(&separators.continuation_notice);
        for (p, expected) in [(rule, false), (continued.clone(), true)] {
            assert_eq!(p.objects.iter().map(InlineObject::as_note_separator).collect::<Vec<_>>(), [Some(expected)]);
            if !expected {
                assert_eq!(p.props.space_after, Some(0.0));
            }
        }
        assert_eq!(continued.plain_text(), "Next page: ");
        assert_eq!(notice.plain_text(), "Continued below");
        assert_eq!(notice.props.align, Some(Align::Right));
        assert!(copy.endnote_separators.is_empty());
        let InlineObject::NoteRef { id, .. } = copy.body[0].as_para().unwrap().objects[0] else { panic!("ordinary footnote") };
        assert_eq!(copy.parts[&id].blocks[0].as_para().unwrap().plain_text(), " Additional detail.");
        assert_eq!(copy.parts.len(), 1);
    }
}

#[test]
fn linked_nested_group_in_a_note_separator_is_flattened() {
    let size = (635000, 635000);
    let frame = format!(
        r#"<wps:wsp><wps:cNvPr id="55" name="Frame"/><wps:cNvSpPr/><wps:spPr>{}<a:prstGeom prst="frame"/></wps:spPr><wps:bodyPr/></wps:wsp>"#,
        member_transform("a", 0, size)
    );
    let inner_style = group_layout((635000, size.0, size.1), size);
    let inner = format!(r#"<wpg:grpSp><wpg:cNvPr id="54" name="Inner"><a:hlinkClick r:id="url"/></wpg:cNvPr>{inner_style}{frame}</wpg:grpSp>"#);
    let outer_size = (1270000, 635000);
    let outer_style = group_layout((0, outer_size.0, outer_size.1), outer_size);
    let outer = format!("<wpg:wgp>{outer_style}{inner}</wpg:wgp>");
    let group = run(&inline_drawing("Outer", 53, outer_size, GROUP_URI, &outer, None));
    let flow = paragraph(&(group.clone() + &run("<w:separator/>")));
    let notes = ["footnote", "endnote"].map(|group| word_part(&format!("{group}s"), &note_fragment(group, -1, r#" w:type="separator""#, &flow)));
    let url = "https://example.org/footnote";
    let links = rels(&[("url", "hyperlink", url)]);
    let bytes = docx(
        &paragraph(&group),
        &[("foot", "footnotes", "footnotes.xml"), ("end", "endnotes", "endnotes.xml"), ("url", "hyperlink", url)],
        &[
            ("word/footnotes.xml", &notes[0]),
            ("word/endnotes.xml", &notes[1]),
            ("word/_rels/footnotes.xml.rels", &links),
            ("word/_rels/endnotes.xml.rels", &links),
        ],
    );
    let doc = open_fixture(&bytes);
    let foot = &doc.footnote_separators.separator.as_ref().unwrap()[0];
    let end = &doc.endnote_separators.separator.as_ref().unwrap()[0];
    for block in [&doc.body[0], foot, end] {
        let p = block.as_para().unwrap();
        let InlineObject::Group { children, .. } = &p.objects[0] else { panic!("expected the mapped group") };
        let [child] = children.as_slice() else { panic!("expected one flattened child") };
        let InlineObject::Shape { kind, w, .. } = child.obj else { panic!("expected shape") };
        assert_eq!((child.x, child.y, kind, w), (50.0, 0.0, ShapeKind::Frame, 50.0));
    }
}

fn framed_list(levels: &str, paragraphs: &str) -> Document {
    let definitions = word_part(
        "numbering",
        &format!(
            r#"<w:abstractNum w:abstractNumId="8">{levels}</w:abstractNum>
        <w:num w:numId="6"><w:abstractNumId w:val="8"/></w:num>"#
        ),
    );
    open_fixture(&docx(paragraphs, &[("list", "numbering", "numbering.xml")], &[("word/numbering.xml", &definitions)]))
}

fn list_level(level: usize, kind: &str, text: &str, extra: &str) -> String {
    format!(r#"<w:lvl w:ilvl="{level}"><w:start w:val="1"/><w:numFmt w:val="{kind}"/><w:lvlText w:val="{text}"/>{extra}</w:lvl>"#)
}

#[test]
fn east_asian_number_formats_read_label_and_round_trip() {
    use skaf_docs_model::{numbering::Counters, section::NumFormat};

    let cases = [
        ("chineseCounting", "%1、", NumFormat::ChineseCounting),
        ("chineseCountingThousand", "第%2卷", NumFormat::ChineseCountingThousand),
        ("japaneseLegal", "（%3）", NumFormat::JapaneseLegal),
        ("decimalEnclosedCircle", "%4", NumFormat::DecimalEnclosedCircle),
        ("hebrew1", "%5:", NumFormat::Hebrew1),
        ("undefinedNumberStyle", "%6)", NumFormat::Decimal),
    ];
    let sequence = [0, 0, 0, 1, 2, 3, 4, 5];
    let levels =
        cases.iter().enumerate().map(|(at, (wire, pattern, _))| list_level(at, wire, pattern, r#"<w:suff w:val="nothing"/>"#)).collect::<String>();
    let body = sequence.map(|n| paragraph_with(&numbering_selection(n, Some(6)), "Entry")).concat();
    each_generation(framed_list(&levels, &body), 1, |pass, doc| {
        for (index, (_, _, expected)) in cases.into_iter().enumerate() {
            assert_eq!(doc.numbering.level(6, index as u8).map(|style| style.format), Some(expected));
        }
        if pass == 0 {
            let first = doc.numbering.level(6, 0).unwrap();
            assert_eq!((first.indent, first.hanging), (0.0, 0.0));
        }
        // ST_NumberFormat defines hebrew1 as Hebrew numerals. Only the
        // unknown format should take the decimal fallback after saving.
        {
            let mut counters = Counters::default();
            let actual: Vec<_> = paras(doc)
                .into_iter()
                .map(|p| {
                    let reference = p.props.numbering.unwrap();
                    counters.next_label(&doc.numbering, reference.num(), reference.level()).unwrap().0
                })
                .collect();
            assert_eq!(actual, ["一、", "二、", "三、", "第一卷", "（壱）", "①", "א:", "1)"]);
        }
    });
}

#[test]
fn a_none_level_s_literal_text_is_its_label() {
    use skaf_docs_model::{numbering::Counters, section::NumFormat};
    let expected = "AUTHOR:";
    let level = list_level(0, "none", expected, r#"<w:pPr><w:ind w:left="1400" w:hanging="1400"/></w:pPr>"#);
    let body = paragraph_with(&numbering_selection(0, Some(6)), "Signature");
    each_generation(framed_list(&level, &body), 1, |_, doc| {
        let n = doc.body[0].as_para().unwrap().props.numbering.unwrap();
        let (label, _) = Counters::default().next_label(&doc.numbering, n.num(), n.level()).unwrap();
        assert_eq!(label, expected);
        let value = doc.numbering.level(6, 0).unwrap();
        assert_eq!((value.format, value.text.as_str(), value.indent, value.hanging), (NumFormat::None, expected, 70.0, 70.0));
    });
}

#[test]
fn bookmark_around_final_table_keeps_its_end() {
    let name = "DocumentTable";
    let inner = table_row(&[basic_paragraph("Only cell")]);
    let grid = inner.strip_suffix("<w:p/>").unwrap();
    let body = format!(r#"<w:bookmarkStart w:id="24" w:name="{name}"/>{grid}<w:bookmarkEnd w:id="24"/><w:sectPr/>"#);
    each_generation(read_body(&body), 1, |_, value| {
        let end = &value.body[0].as_table().unwrap().rows[0].cells[0].blocks[0];
        assert_eq!(
            end.as_para().unwrap().objects,
            [InlineObject::BookmarkStart { name: name.into() }, InlineObject::BookmarkEnd { name: name.into() }]
        );
        assert_eq!(value.bookmarks().len(), 1);
    });
}

#[test]
fn includepicture_keeps_its_embedded_picture() {
    let raster = b"\x89PNG\r\n\x1a\nfixture record";
    let pic = run(&picture_effect_drawing("raster", ""));
    let instruction = r#"INCLUDEPICTURE "cached-cover.png""#;
    let escaped = instruction.replace('"', "&quot;");
    let forms = [
        (simple_field(&escaped, "", &pic), false),
        (simple_field(&escaped, r#" w:fldLock="1""#, &pic), true),
        (complex_field_open(&format!(" {instruction} "), &pic) + &field_marker("end", ""), false),
    ];
    for (field, locked) in forms {
        let xml = word_part("document", &format!("<w:body>{}<w:sectPr/></w:body>", paragraph(&field)));
        let links = rels(&[("raster", "image", "media/cached-cover.png")]);
        let input = zip(&[
            ("_rels/.rels", main_relationships().as_bytes()),
            (MAIN_PART, xml.as_bytes()),
            (MAIN_RELS, links.as_bytes()),
            ("word/media/cached-cover.png", raster),
        ]);
        each_generation(open_fixture(&input), 1, |_, doc| {
            let objects = &doc.body[0].as_para().unwrap().objects;
            let [start, InlineObject::Image { media, .. }, end] = objects.as_slice() else { panic!("expected field with one embedded picture") };
            assert_eq!(*start, InlineObject::FieldStart { instr: instruction.into(), locked, dirty: false });
            assert_eq!(doc.media[media].as_slice(), raster);
            assert_eq!(*end, InlineObject::FieldEnd);
        });
    }
}

fn anchored_wsp(name: &str, w: u32, h: u32, properties: &str, style: &str, content: &str) -> String {
    let placement = r#"<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>12700</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>25400</wp:posOffset></wp:positionV><wp:extent"#;
    let wp = r#"<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr"#;
    let payload = format!("<wps:wsp>{content}<wps:spPr>{}{properties}</wps:spPr>{style}<wps:bodyPr/></wps:wsp>", member_transform("a", 0, (w, h)),);
    let drawing = inline_drawing(name, 1, (w, h), "http://schemas.microsoft.com/office/word/2010/wordprocessingShape", &payload, None)
        .replace(r#"distL="0" distR="0""#, r#"distL="114300" distR="114300""#)
        .replace("<wp:inline", r#"<wp:anchor simplePos="0" behindDoc="0" relativeHeight="1" locked="0" layoutInCell="1" allowOverlap="1""#)
        .replace("</wp:inline>", "</wp:anchor>")
        .replace("<wp:extent", placement)
        .replace("<wp:docPr", wp);
    run(&alternate("wps", &drawing, r#"<w:pict><v:line from="0,0" to="1pt,2pt"/></w:pict>"#))
}

fn preset_geometry(preset: &str, adjustments: &str) -> String {
    format!(r#"<a:prstGeom prst="{preset}"><a:avLst>{adjustments}</a:avLst></a:prstGeom>"#)
}

#[test]
fn theme_styled_connectors_and_callout_boxes_keep_their_paint() {
    let reference = |line: u8, fill: u8, color: &str| {
        format!(
            r#"<wps:style>
        <a:lnRef idx="{line}"><a:schemeClr val="{color}"/></a:lnRef><a:fillRef idx="{fill}"><a:schemeClr val="{color}"/></a:fillRef>
        <a:effectRef idx="0"><a:schemeClr val="{color}"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="tx1"/></a:fontRef></wps:style>"#
        )
    };
    let north = preset_geometry("straightConnector1", "") + r#"<a:ln><a:tailEnd type="triangle"/></a:ln>"#;
    let box_fill = preset_geometry("rect", "")
        + r#"<a:solidFill><a:schemeClr val="lt1"/></a:solidFill>
        <a:ln w="6350"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln>"#;
    let text = format!(r#"<wps:cNvSpPr txBox="1"/><wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx>"#, basic_paragraph("North entrance"));
    let objects = [
        anchored_wsp("Connector A", 673100, 889000, &north, &reference(1, 0, "accent4"), "<wps:cNvCnPr/>"),
        anchored_wsp("Info panel", 3073400, 673100, &box_fill, "", &text),
        anchored_wsp("Legend", 292100, 647700, &preset_geometry("rect", ""), &reference(2, 1, "accent1"), "<wps:cNvSpPr/>"),
        anchored_wsp("Pipe", 1270000, 635000, &preset_geometry("bentConnector3", ""), &reference(1, 0, "accent2"), "<wps:cNvCnPr/>"),
        anchored_wsp("Speaker note", 1270000, 635000, &preset_geometry("wedgeRoundRectCallout", ""), &reference(2, 1, "accent1"), "<wps:cNvSpPr/>"),
    ]
    .concat();
    let doc = read_body(&paragraph(&objects));
    let theme = &doc.settings.theme_colors;
    let first = doc.body[0].as_para().unwrap();
    let expect = [
        (ShapeKind::StraightConnector, None, Some(theme[7]), 0.5, true, false),
        (ShapeKind::TextBox, Some(theme[1]), Some(Rgb::BLACK), 0.5, false, true),
        (ShapeKind::Rectangle, Some(theme[4]), Some(theme[4]), 1.0, false, false),
        (ShapeKind::ElbowConnector, None, Some(theme[5]), 0.5, false, false),
    ];
    assert_eq!(first.objects.len(), 5);
    for (obj, wanted) in first.objects.iter().zip(expect) {
        let InlineObject::Shape { kind, fill, stroke, stroke_width, extra, story, .. } = obj else { panic!("missing shape") };
        assert_eq!((*kind, fill.as_ref().map(Fill::main_color), *stroke, *stroke_width, extra.arrow_end, story.is_some()), wanted);
    }
    assert!(matches!(first.objects[4], InlineObject::Shape { kind: ShapeKind::RoundedRectangle, .. }));
    let result = open_fixture(&save(&doc));
    let obj = &result.body[0].as_para().unwrap().objects[0];
    assert!(matches!(obj, InlineObject::Shape { stroke, extra, .. } if *stroke == Some(theme[7]) && extra.arrow_end));
}

#[test]
fn rounded_rectangle_corners_are_read_and_saved() {
    let knobs = [
        ("roundRect", "adj", "val 4800", Some(4800)),
        ("roundRect", "", "", None),
        ("roundRect", "adj", "val 87500", Some(50_000)),
        ("roundRect", "adj", "val -350", Some(0)),
        ("roundRect", "adj", "*/ 1 2 3", None),
        ("roundRect", "adj1", "val 100", None),
        ("wedgeRoundRectCallout", "adj", "val 4800", None),
    ];
    let drawings = knobs
        .map(|(kind, name, value, _)| {
            let knob = if name.is_empty() { String::new() } else { format!(r#"<a:gd name="{name}" fmla="{value}"/>"#) };
            let properties = preset_geometry(kind, &knob) + r#"<a:solidFill><a:srgbClr val="E1E7ED"/></a:solidFill>"#;
            anchored_wsp("Rounded panel", 2540000, 1270000, &properties, "", "<wps:cNvSpPr/>")
        })
        .concat();
    let doc = read_body(&paragraph(&drawings));
    let bytes = save(&doc);
    let xml = super::border_lines::part(&bytes, MAIN_PART);
    assert!(xml.contains(&preset_geometry("roundRect", r#"<a:gd name="adj" fmla="val 4800"/>"#)));
    for snapshot in [doc, open_fixture(&bytes)] {
        let shapes = &snapshot.body[0].as_para().unwrap().objects;
        assert_eq!(shapes.len(), knobs.len());
        for (shape, (_, _, _, corner)) in shapes.iter().zip(knobs) {
            let InlineObject::Shape { kind, extra, .. } = shape else { panic!("expected corner-bearing shape") };
            assert_eq!((*kind, extra.corner), (ShapeKind::RoundedRectangle, corner));
        }
    }
}

#[test]
fn vml_lines_and_rectangles() {
    let line = vml_run(
        r##"<v:line from="14pt,16pt" to="52pt,59pt" strokecolor="#2369aa [3204]" strokeweight=".75pt"
        style="position:absolute;flip:y;z-index:1"><v:stroke endarrow="block"/></v:line>"##,
    );
    let rect = vml_run(
        r##"<v:rect fillcolor="#ee3322" stroked="f"
        style="position:absolute;margin-left:9pt;margin-top:6pt;width:36pt;height:24pt"/>"##,
    );
    let doc = read_body(&paragraph(&(line + &rect)));
    let p = doc.body[0].as_para().unwrap();
    let [
        InlineObject::Shape { kind: ShapeKind::Line, w, h, float, extra, stroke, stroke_width, .. },
        InlineObject::Shape {
            kind: ShapeKind::Rectangle,
            w: rect_w,
            h: rect_h,
            fill: Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color, .. })),
            stroke: None,
            ..
        },
    ] = p.objects.as_slice()
    else {
        panic!("expected VML line and rectangle")
    };
    assert_eq!((*w, *h, *stroke, *stroke_width), (38.0, 43.0, Some(Rgb(35, 105, 170)), 0.75));
    assert_eq!((float.x, float.y, float.flip_h, float.flip_v), (14.0, 16.0, false, true));
    assert_eq!((extra.arrow_start, extra.arrow_end), (false, true));
    assert_eq!((*rect_w, *rect_h, *color), (36.0, 24.0, Rgb(238, 51, 34)));
}

#[test]
fn arrowheads_keep_their_kind_and_size() {
    use skaf_docs_model::connector::{
        ArrowKind::{Diamond, Oval, Stealth},
        ArrowSize::{Large, Small},
        ArrowStyle,
    };

    let a = ArrowStyle::new;
    let start = r#"<a:headEnd type="stealth" w="sm" len="lg"/>"#;
    let end = r#"<a:tailEnd type="diamond" w="lg" len="sm"/>"#;
    let create = |tips: &str| {
        let outline = format!(r#"<a:ln w="12700"><a:solidFill><a:srgbClr val="000000"/></a:solidFill>{tips}</a:ln>"#);
        anchored_wsp("Line joint", 1270000, 0, &(preset_geometry("line", "") + &outline), "", "<wps:cNvCnPr/>")
    };
    let legacy = vml_run(
        r#"<v:line style="position:absolute" from="14pt,21pt" to="52pt,21pt">
        <v:stroke startarrow="classic" startarrowwidth="narrow" startarrowlength="long" endarrow="oval" endarrowwidth="wide" endarrowlength="short"/></v:line>"#,
    );
    let doc = read_body(&paragraph(&(create(&format!("{start}{end}")) + &create(r#"<a:tailEnd type="triangle"/>"#) + &legacy)));
    let bytes = save(&doc);
    let wire = super::border_lines::part(&bytes, MAIN_PART);
    assert!(wire.contains(start) && wire.contains(end));
    let stealth = a(Stealth, Small, Large);
    let expected = [
        (true, stealth, true, a(Diamond, Large, Small)),
        (false, ArrowStyle::default(), true, ArrowStyle::default()),
        (true, stealth, true, a(Oval, Large, Small)),
    ];
    for generation in [doc, open_fixture(&bytes)] {
        let items = &generation.body[0].as_para().unwrap().objects;
        assert_eq!(items.len(), expected.len());
        for (item, shape) in items.iter().zip(expected) {
            let InlineObject::Shape { extra, .. } = item else { panic!("expected line") };
            assert_eq!((extra.arrow_start, extra.start_style, extra.arrow_end, extra.end_style), shape);
        }
    }
}

const VML_RIGHT_ARROW_TYPE: &str = r#"<v:shapetype id="_x0000_t13" coordsize="21600,21600" o:spt="13" adj="16200,5400"
    path="m@0,l@0@1,0@1,0@2@0@2@0,21600,21600,10800xe"><v:stroke joinstyle="miter"/>
    <v:formulas><v:f eqn="val #0"/><v:f eqn="val #1"/></v:formulas><v:path o:connecttype="custom"/></v:shapetype>"#;

fn legacy_preset(id: u16, (width, height): (u32, u32), placement: &str, attrs: &str, content: &str) -> String {
    format!(r##"<v:shape type="#_x0000_t{id}" style="width:{width}pt;height:{height}pt;{placement}" {attrs}>{content}</v:shape>"##)
}

#[test]
fn vml_preset_shapes_are_drawn() {
    use ShapeKind::*;

    let inline_text = vml_textbox(&basic_paragraph("Details"));
    let ink_blue = Rgb(0, 0, 255);
    let ink_red = Rgb(255, 0, 0);
    let orange = Rgb(255, 165, 0);
    let plain = |id, size, attrs| legacy_preset(id, size, "", attrs, "");
    let positioned =
        |id, size, attrs, contents: &str| legacy_preset(id, size, "position:absolute;margin-left:12pt;margin-top:7pt;z-index:2", attrs, contents);
    let complex_cases = [
        (VML_RIGHT_ARROW_TYPE.to_owned() + &plain(13, (125, 42), r#"fillcolor="orange""#), Arrow, (125.0, 42.0), Some(orange), Some(Rgb::BLACK), 0.75, true, false),
        (positioned(13, (62, 22), r##"fillcolor="#00ff00" strokecolor="#0000ff" strokeweight="2pt""##, ""), Arrow, (62.0, 22.0), Some(Rgb(0, 255, 0)), Some(ink_blue), 2.0, false, false),
        (r#"<v:shape o:spt="74" style="width:32pt;height:32pt" fillcolor="red" stroked="f"/>"#.into(), Heart, (32.0, 32.0), Some(ink_red), None, 0.75, true, false),
        (r##"<v:shapetype id="triangle" o:spt="5" coordsize="21600,21600"/><v:shape type="#triangle" style="width:24pt;height:12pt" filled="f"/>"##.into(), Triangle, (24.0, 12.0), None, Some(Rgb::BLACK), 0.75, true, false),
        (legacy_preset(4, (55, 55), "", r##"fillcolor="#ffff00""##, &inline_text), Diamond, (55.0, 55.0), Some(Rgb(255, 255, 0)), Some(Rgb::BLACK), 0.75, true, true),
        (plain(6, (28, 28), r#"fillcolor="red""#), RightTriangle, (28.0, 28.0), Some(ink_red), Some(Rgb::BLACK), 0.75, true, false),
        (plain(20, (48, 12), ""), Line, (48.0, 12.0), None, Some(Rgb::BLACK), 0.75, true, false),
        (r#"<v:shapetype id="_x0000_t32" coordsize="21600,21600" o:spt="32" o:oned="t" path="m,l21600,21600e" filled="f"/>"#.to_owned()
            + &positioned(32, (34, 17), r#"strokecolor="red""#, r#"<v:stroke endarrow="block"/>"#), Line, (34.0, 17.0), None, Some(ink_red), 0.75, false, false),
        (plain(202, (36, 18), ""), TextBox, (36.0, 18.0), Some(Rgb::WHITE), Some(Rgb::BLACK), 0.75, true, false),
        (legacy_preset(3, (46, 46), "", r#"filled="f" stroked="f""#, &inline_text), Ellipse, (46.0, 46.0), None, None, 0.75, true, true),
        (r#"<v:shapetype id="_x0000_t1" o:spt="1" fillcolor="blue" stroked="f"/>"#.to_owned() + &plain(1, (10, 10), ""), Rectangle, (10.0, 10.0), Some(ink_blue), None, 0.75, true, false),
        (plain(66, (64, 21), r#"fillcolor="orange""#), ArrowLeft, (64.0, 21.0), Some(orange), Some(Rgb::BLACK), 0.75, true, false),
    ];
    let mut body = complex_cases.iter().map(|case| vml_paragraph(&case.0)).collect::<String>();
    let kinds = [
        (plain(13, (21, 21), r#"path="m,l21600,21600e""#), Some((Freeform, false))),
        (format!(r#"<v:shape o:spt="0" style="width:41pt;height:51pt">{inline_text}</v:shape>"#), Some((TextBox, true))),
        (format!(r#"<v:oval style="width:41pt;height:51pt">{inline_text}</v:oval>"#), Some((Ellipse, true))),
        (plain(109, (10, 10), ""), Some((Rectangle, false))),
        (plain(110, (10, 10), ""), Some((Diamond, false))),
        (plain(120, (10, 10), ""), Some((Ellipse, false))),
        (plain(61, (10, 10), ""), Some((Rectangle, false))),
        (plain(187, (10, 10), ""), Some((Star, false))),
        (plain(136, (10, 10), r#"fillcolor="silver""#), None),
        (plain(75, (10, 10), ""), None),
    ];
    body += &kinds.iter().map(|(wire, _)| vml_paragraph(wire)).collect::<String>();
    body += &paragraph(&(vml_run(&plain(2, (10, 10), "")) + &vml_run(&plain(12, (10, 10), ""))));
    let doc = read_body(&body);
    let p = paras(&doc);
    for (i, (_, k, size, color, border, width, inline, has_story)) in complex_cases.into_iter().enumerate() {
        let InlineObject::Shape { kind, w, h, fill, stroke, stroke_width, float, story, extra, .. } = &p[i].objects[0] else {
            panic!("missing shape {i}")
        };
        assert_eq!(
            (*kind, (*w, *h), fill.as_ref().map(Fill::main_color), *stroke, *stroke_width, float.wrap == Wrap::Inline, story.is_some()),
            (k, size, color, border, width, inline, has_story),
            "fixture {i}"
        );
        if i == 7 {
            assert!(extra.arrow_end && !extra.arrow_start);
        }
    }
    for (index, (_, expected)) in kinds.iter().enumerate() {
        let actual = p[index + 12]
            .objects
            .first()
            .and_then(|o| if let InlineObject::Shape { kind, story, .. } = o { Some((*kind, story.is_some())) } else { None });
        assert_eq!(actual, *expected, "fixture {index}");
    }
    let pair: Vec<_> =
        p.last().unwrap().objects.iter().filter_map(|obj| if let InlineObject::Shape { kind, .. } = obj { Some(*kind) } else { None }).collect();
    assert_eq!(pair, [RoundedRectangle, Star]);
}

#[test]
fn vml_preset_hostile_types_never_panic() {
    let invalid = [
        r#"o:spt="99999999999999999999999""#,
        r#"o:spt="-17""#,
        r##"o:spt="" type="#_x0000_t""##,
        r##"type="#_x0000_t13zzz""##,
        r##"type="#""##,
        r##"type="#_x0000_tteñido""##,
        r##"type="#bad""##,
    ];
    let mut body = invalid
        .map(|attrs| vml_paragraph(&format!(r#"<v:shapetype id="bad" o:spt="nope"/><v:shape {attrs} style="width:7pt;height:8pt"/>"#)))
        .concat();
    body += &vml_paragraph(r##"<v:shape type="#_x0000_t13" style="width:-1e40pt;height:NaNpt" fillcolor="#nnn" strokeweight="1e28pt"/>"##);
    let doc = read_body(&body);
    for line in paras(&doc).iter().take(invalid.len()) {
        assert!(line.objects.is_empty(), "{:?}", line.objects);
    }
    let last = doc.body.last().unwrap().as_para().unwrap();
    let [InlineObject::Shape { kind: ShapeKind::Arrow, w, h, stroke_width, .. }] = last.objects.as_slice() else { panic!("expected finite arrow") };
    assert!(w.is_finite() && h.is_finite() && *w >= 0.0 && *h >= 0.0 && *stroke_width <= 100.0);
}

fn saved_arrow(id: u16, kind: ShapeKind, preset: &str, size: (u32, u32), include_definition: bool) -> InlineObject {
    let geometry = legacy_preset(id, size, "", r##"fillcolor="#ee9922""##, "");
    let input = if include_definition { VML_RIGHT_ARROW_TYPE.to_owned() + &geometry } else { geometry };
    let doc = read_body(&vml_paragraph(&input));
    let wire = save(&doc);
    let xml = super::border_lines::part(&wire, MAIN_PART);
    assert_eq!(attr_values(&xml, "a:prstGeom", "prst"), [preset]);
    let back = open_fixture(&wire);
    let [object] = back.body[0].as_para().unwrap().objects.as_slice() else { panic!("missing one arrow") };
    let InlineObject::Shape { kind: shape, w, h, fill: Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color, .. })), .. } = object else {
        panic!("missing arrow shape")
    };
    assert_eq!((*shape, *w, *h, *color), (kind, size.0 as f32, size.1 as f32, Rgb(238, 153, 34)));
    object.clone()
}

#[test]
fn vml_preset_shape_survives_saving() {
    let arrow = saved_arrow(13, ShapeKind::Arrow, "rightArrow", (118, 44), true);
    assert!(matches!(arrow, InlineObject::Shape { stroke: Some(Rgb::BLACK), .. }));
}

#[test]
fn vml_nearest_preset_shape_survives_saving() {
    saved_arrow(66, ShapeKind::ArrowLeft, "leftArrow", (62, 24), false);
}

fn accent_shape_style(shade: u32) -> String {
    format!(
        r#"<wps:style>
        <a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="{shade}"/></a:schemeClr></a:lnRef>
        <a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef>
        <a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef>
        <a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef>
        </wps:style>"#
    )
}

fn textbox_markup(content: &str) -> String {
    format!(r#"<wps:cNvSpPr txBox="1"/><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx>"#)
}

fn custom_path(segments: &str) -> String {
    format!(r#"<a:path w="100" h="100">{segments}</a:path>"#)
}

fn custom_geometry(paths: &str) -> String {
    format!(r#"<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="0" t="0" r="r" b="b"/><a:pathLst>{paths}</a:pathLst></a:custGeom>"#)
}

fn path_point(verb: &str, x: u32, y: u32) -> String {
    format!(r#"<a:{verb}><a:pt x="{x}" y="{y}"/></a:{verb}>"#)
}

#[test]
fn cover_page_group_fills_freeforms_and_text_box_margins() {
    let style = accent_shape_style(50000);
    let part = |label, (x, y, w, h), props: &str, head: &str, tail: &str| {
        format!(
            r#"<wps:wsp><wps:cNvPr id="{x}" name="{label}"/>{head}
        <wps:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm>{props}</wps:spPr>{style}{tail}</wps:wsp>"#,
        )
    };
    let no_outline = "<a:ln><a:noFill/></a:ln>";
    let rectangle = preset_geometry("rect", "");
    let triangle = [path_point("moveTo", 0, 100), path_point("lnTo", 90, 0), path_point("lnTo", 100, 100), "<a:close/>".into()].concat();
    let wedge = custom_geometry(&custom_path(&triangle)) + r#"<a:solidFill><a:schemeClr val="bg1"/></a:solidFill>"# + no_outline;
    let fill_style = rectangle.clone() + no_outline;
    let transparent = rectangle + "<a:noFill/>" + no_outline;
    let inset_text = format!(
        r#"<wps:txbx><w:txbxContent>{}</w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t"><a:noAutofit/></wps:bodyPr>"#,
        basic_paragraph("Annual Report"),
    );
    let scale = (5486400, 5486400);
    let members = [
        part("Background", (0, 0, scale.0, scale.1), &fill_style, "<wps:cNvSpPr/>", "<wps:bodyPr/>"),
        part("Fold", (914400, 4572000, 4572000, 914400), &wedge, "<wps:cNvSpPr/>", "<wps:bodyPr/>"),
        part("Title", (457200, 457200, 4572000, 1828800), &transparent, r#"<wps:cNvSpPr txBox="1"/>"#, &inset_text),
    ]
    .concat();
    let group_props = group_layout((0, scale.0, scale.1), scale);
    let payload = format!("<wpg:wgp>{group_props}{members}</wpg:wgp>");
    let placement = r#"<wp:positionH relativeFrom="margin"><wp:align>center</wp:align></wp:positionH>
        <wp:positionV relativeFrom="margin"><wp:align>top</wp:align></wp:positionV><wp:extent"#;
    let drawn = inline_drawing("Cover group", 44, scale, GROUP_URI, &payload, None)
        .replace("<wp:inline", r#"<wp:anchor behindDoc="1" layoutInCell="1""#)
        .replace("</wp:inline>", "</wp:anchor>")
        .replace("<wp:extent", placement)
        .replace("<wp:docPr", "<wp:wrapNone/><wp:docPr");
    let group = run(&alternate("wpg", &drawn, r##"<w:pict><v:rect style="width:10pt;height:10pt" fillcolor="#328047" stroked="f"/></w:pict>"##));
    let bio = textbox_markup(&(basic_paragraph("Edition") + &basic_paragraph("Department")));
    let caption = anchored_wsp("Credits", 5753100, 420000, &transparent, "", &bio)
        .replace("<wps:bodyPr/>", r#"<wps:bodyPr lIns="0" tIns="12700" rIns="0" bIns="0"><a:spAutoFit/></wps:bodyPr>"#);
    let doc = read_body(&paragraph(&(group + &caption)));
    each_generation(doc, 1, |_, copy| {
        let objects = &copy.body[0].as_para().unwrap().objects;
        let [InlineObject::Group { children, .. }, InlineObject::Shape { story: Some(caption), .. }] = objects.as_slice() else {
            panic!("expected a group and a textbox")
        };
        assert_eq!(children.len(), 3);
        let palette = &copy.settings.theme_colors;
        for (child, (kind, shade, path)) in
            children.iter().take(2).zip([(ShapeKind::Rectangle, palette[4], false), (ShapeKind::Freeform, palette[1], true)])
        {
            let InlineObject::Shape { kind: actual, fill, freeform, .. } = &child.obj else { panic!("group member shape") };
            assert_eq!((*actual, fill.as_ref().map(Fill::main_color), freeform.is_some()), (kind, Some(shade), path));
        }
        let InlineObject::Shape { kind: ShapeKind::TextBox, story: Some(title), .. } = &children[2].obj else { panic!("expected title box") };
        for (story, insets, fitting) in [(title, [0; 4], false), (caption, [0, 12700, 0, 0], true)] {
            let rect = copy.parts[story].body;
            assert_eq!((rect.inset, rect.auto_fit), (Some(insets), fitting));
        }
    });
}

#[test]
fn drawingml_shapes_survive_saving() {
    let style = accent_shape_style(15000);
    let sample = [
        ("rect", ShapeKind::Rectangle),
        ("ellipse", ShapeKind::Ellipse),
        ("triangle", ShapeKind::Triangle),
        ("rightArrow", ShapeKind::Arrow),
        ("star5", ShapeKind::Star),
    ];
    let mut xml = sample.map(|(wire, _)| anchored_wsp(wire, 2009775, 819150, &preset_geometry(wire, ""), &style, "<wps:cNvSpPr/>")).concat();
    xml += &anchored_wsp(
        "Arrow",
        2362200,
        390525,
        &(preset_geometry("straightConnector1", "") + r#"<a:ln><a:tailEnd type="triangle"/></a:ln>"#),
        &style,
        "<wps:cNvCnPr/>",
    );
    let caption = preset_geometry("rect", "")
        + r#"<a:solidFill><a:schemeClr val="lt1"/></a:solidFill>
        <a:ln w="9525"><a:solidFill><a:srgbClr val="797979"/></a:solidFill></a:ln>"#;
    xml += &anchored_wsp("Floating address", 2324100, 571500, &caption, "", &textbox_markup(&basic_paragraph("Shipping address")));
    let doc = read_body(&paragraph(&xml));
    let shapes = |d: &Document| {
        d.body[0]
            .as_para()
            .unwrap()
            .objects
            .iter()
            .map(|obj| {
                let InlineObject::Shape { kind, w, h, fill, stroke, stroke_width, float, extra, .. } = obj else { panic!("expected shape") };
                ((*kind, *w, *h), (fill.clone(), *stroke, *stroke_width), (float.x, float.y, float.wrap), extra.arrow_end)
            })
            .collect::<Vec<_>>()
    };
    let expected_kinds = sample.map(|(_, kind)| kind).into_iter().chain([ShapeKind::StraightConnector, ShapeKind::TextBox]).collect::<Vec<_>>();
    let expected = shapes(&doc);
    assert_eq!(expected.iter().map(|s| s.0.0).collect::<Vec<_>>(), expected_kinds);
    for (_, paint, placed, _) in &expected[..5] {
        assert_eq!(paint.0, Some(Fill::solid(doc.settings.theme_colors[4])));
        assert!(paint.1.is_some() && paint.2 > 0.0);
        assert_eq!(*placed, (1.0, 2.0, Wrap::InFrontOfText));
    }
    assert!(expected[5].3);
    let bytes = save(&doc);
    let saved = open_fixture(&bytes);
    assert_eq!(shapes(&saved), expected);
    let InlineObject::Shape { story: Some(id), .. } = saved.body[0].as_para().unwrap().objects[6] else { panic!("expected textbox") };
    assert_eq!(saved.parts[&id].blocks[0].as_para().unwrap().text, "Shipping address");
    let main = super::border_lines::part(&bytes, MAIN_PART);
    assert_eq!(main.matches("<wps:wsp>").count(), 7);
    let written = attr_values(&main, "a:prstGeom", "prst");
    for expected in sample.map(|(wire, _)| wire).into_iter().chain(["straightConnector1"]) {
        assert!(written.iter().any(|value| value == expected), "missing {expected}");
    }
}

#[test]
fn cover_page_relative_position_and_freeform_drawn_back_to_its_start() {
    let closed = [
        path_point("moveTo", 0, 0),
        path_point("lnTo", 0, 82),
        r#"<a:cubicBezTo><a:pt x="25" y="100"/><a:pt x="75" y="100"/><a:pt x="100" y="82"/></a:cubicBezTo>"#.into(),
        path_point("lnTo", 100, 0),
        path_point("lnTo", 0, 0),
    ]
    .concat();
    let open = path_point("moveTo", 0, 43) + &path_point("lnTo", 100, 43);
    let geom = custom_geometry(&(custom_path(&closed) + &custom_path(&open))) + r#"<a:solidFill><a:srgbClr val="1C3051"/></a:solidFill>"#;
    let scaled = r#"<wp:positionV relativeFrom="page"><wp14:pctPosVOffset>9500</wp14:pctPosVOffset></wp:positionV>"#;
    let absolute = r#"<wp:positionV relativeFrom="page"><wp:posOffset>508000</wp:posOffset></wp:positionV>"#;
    let fallback = alternate("wp14", scaled, absolute);
    let drawing = anchored_wsp("Curved frame", 5486400, 5334000, &geom, "", "<wps:cNvSpPr/>")
        .replace(r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>25400</wp:posOffset></wp:positionV>"#, &fallback);
    each_generation(read_body(&paragraph(&drawing)), 1, |_, doc| {
        let obj = &doc.body[0].as_para().unwrap().objects[0];
        let InlineObject::Shape { kind, float, freeform: Some(f), .. } = obj else { panic!("missing freeform cover") };
        assert_eq!((*kind, float.v_rel, float.v_align, float.y), (ShapeKind::Freeform, Anchor::Page, None, 40.0));
        assert_eq!(f.paths.iter().map(|p| p.closed).collect::<Vec<_>>(), [true, false]);
    });
}

#[test]
fn embedded_fonts_survive_a_round_trip() {
    let font = word_part("fonts", r#"<w:font w:name="Report Face"><w:embedRegular r:id="regular"/><w:embedBold r:id="bold"/></w:font>"#);
    let regular = "original regular font image";
    let bold = "original bold font image";
    let filenames = ["fonts/report-regular.ttf", "fonts/report-bold.ttf"];
    let references = rels(&[("regular", "font", filenames[0]), ("bold", "font", filenames[1])]);
    let parts = [
        ("word/fontTable.xml", font.as_str()),
        ("word/_rels/fontTable.xml.rels", references.as_str()),
        ("word/fonts/report-regular.ttf", regular),
        ("word/fonts/report-bold.ttf", bold),
    ];
    let doc = open_fixture(&docx(&basic_paragraph("Font sample"), &[("fontTable", "fontTable", "fontTable.xml")], &parts));
    let bytes = save(&doc);
    let archive = unzip(&bytes);
    assert_eq!(text(&archive, "word/fontTable.xml"), font);
    for (location, content) in [(filenames[0], regular), (filenames[1], bold)] {
        assert_eq!(text(&archive, &part_at("word", location)), content);
    }
    let refs = text(&archive, "word/_rels/fontTable.xml.rels");
    assert_eq!(rel(&refs, "regular").1, filenames[0]);
    assert!(text(&archive, MAIN_RELS).contains("fontTable.xml"));
    let second = unzip(&save(&open_fixture(&bytes)));
    assert_eq!(text(&second, "word/fonts/report-bold.ttf"), bold);
}

// Native ink is a drawing with a byte-preserved InkML part and an optional separate preview.

const INK_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingInk";
const GROUP_URI: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
const CANVAS_URI: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const INK_PART: &str = "word/ink/sample.xml";
const INK_MIME: &str = "application/inkml+xml";
const PREVIEW_PART: &str = "word/media/annotation.png";
const PREVIEW_DATA: &str = "opaque image preview";
const INK_XML: &str = r##"<ink xmlns="http://www.w3.org/2003/InkML">
    <definitions>
      <context xml:id="page"><inkSource xml:id="stylus"><traceFormat>
        <channel name="X" type="integer" units="cm"/><channel name="Y" type="integer" units="cm"/>
      </traceFormat></inkSource></context>
      <brush xml:id="red"><brushProperty name="color" value="#AD2030"/><brushProperty name="width" value="0.12" units="cm"/></brush>
    </definitions>
    <trace brushRef="#red" contextRef="#page">0 0, 1 2, 2 1, 3 3</trace>
    </ink>"##;

const CONTAINER_TEXT: &str = "Original";
const REVISED_TEXT: &str = "Revised";
const INK_GROUP_MEMBER: &str = "Margin annotation";

fn ink_envelope(body: &str, preview: bool, store: Option<&str>) -> Vec<u8> {
    let mut entries = vec![(INK_PART, INK_XML)];
    let mut links = vec![("ink", "customXml", "ink/sample.xml")];
    let mut overrides = vec![(INK_PART, INK_MIME)];
    if preview {
        entries.push((PREVIEW_PART, PREVIEW_DATA));
        links.push(("sketch", "image", "media/annotation.png"));
    }
    if let Some(content) = store {
        let name = "customXml/item1.xml";
        entries.push((name, content));
        links.push(("data", "customXml", "../customXml/item1.xml"));
        overrides.push((name, "application/xml"));
    }
    let manifest = content_types(&[("png", "image/png")], &overrides);
    entries.push(("[Content_Types].xml", &manifest));
    docx(body, &links, &entries)
}

fn keep_compatible(prefix: &str, uri: &str, object: &str, preview: &str) -> String {
    format!(
        r#"<mc:AlternateContent xmlns:{prefix}="{uri}"><mc:Choice Requires="{prefix}">{object}</mc:Choice><mc:Fallback>{preview}</mc:Fallback></mc:AlternateContent>"#,
    )
}

fn pen_part(meta: &str, transform: &str) -> String {
    format!(r#"<w14:contentPart xmlns:w14="{W14_NS}" r:id="ink"{meta}>{transform}</w14:contentPart>"#)
}

fn ink_docx(preview_prefix: Option<&str>, rotate: bool, over_limit: bool) -> Vec<u8> {
    let inner = if rotate {
        r#"<w14:xfrm rot="2700000"><a:off x="127000" y="254000"/><a:ext cx="914400" cy="457200"/></w14:xfrm>"#
    } else {
        r#"<w14:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></w14:xfrm>"#
    };
    let size = (1828800, 914400);
    let mut drawing = inline_drawing("Handwritten note", 4, size, INK_NS, &pen_part("", inner), None);
    if rotate {
        drawing = drawing.replace("<wp:docPr", r#"<wp:effectExtent l="512668" t="55468" r="512668" b="55468"/><wp:docPr"#);
    }
    if over_limit {
        let oversized = "x".repeat(1024 * 1024 + 1);
        drawing = drawing.replace("<a:graphicData ", &format!(r#"<a:graphicData padding="{oversized}" "#));
    }
    let preview = r#"<w:pict><v:shape id="fallback" style="width:144pt;height:72pt"><v:imagedata r:id="sketch"/></v:shape></w:pict>"#;
    let selected = preview_prefix.map(|prefix| keep_compatible(prefix, INK_NS, &drawing, preview)).unwrap_or(drawing);
    ink_envelope(&(basic_paragraph(CONTAINER_TEXT) + &paragraph(&run(&selected))), preview_prefix.is_some(), None)
}

fn read_parts(parts: &PackageParts) -> Document {
    open_fixture(&package(parts.iter().map(|(name, bytes)| (name.as_str(), bytes.as_slice()))))
}

fn patch_part(files: &mut PackageParts, name: &str, patch: impl FnOnce(&str) -> String) {
    let bytes = files.get_mut(name).expect("replace existing fixture part");
    let changed = patch(std::str::from_utf8(bytes).expect("XML text"));
    *bytes = changed.into_bytes();
}

fn expect_ink_payload(files: &PackageParts, tag: &str) {
    let xml = text(files, MAIN_PART);
    let [ink] = attr_values(&xml, tag, "r:id").try_into().unwrap_or_else(|_| panic!("expected one ink reference: {xml}"));
    let (role, location) = rel(&text(files, MAIN_RELS), &ink);
    assert!(role.ends_with("/customXml"), "{role}");
    let name = part_at("word", &location);
    assert_eq!(text(files, &name), INK_XML);
    let manifest = text(files, "[Content_Types].xml");
    assert!(manifest.contains(&format!(r#"PartName="/{name}" ContentType="{INK_MIME}""#)));
}

fn expect_preview(files: &PackageParts, tag: &str, attr: &str) {
    let content = text(files, MAIN_PART);
    let [rid] = attr_values(&content, tag, attr).try_into().expect("preview relationship");
    let (role, location) = rel(&text(files, MAIN_RELS), &rid);
    assert!(role.ends_with("/image"), "{role}");
    assert_eq!(text(files, &part_at("word", &location)), PREVIEW_DATA);
}

fn check_ink_saved(doc: &Document, tag: &str) -> (Vec<u8>, PackageParts) {
    let output = save(doc);
    let files = unzip(&output);
    expect_ink_payload(&files, tag);
    (output, files)
}

fn edit_ink_neighbor(doc: &mut Document, bytes: usize) {
    let Block::Text(p) = Arc::make_mut(&mut doc.body[0]) else { panic!("expected text before drawing") };
    p.delete(0, bytes).unwrap();
    p.insert_text(0, REVISED_TEXT, &Default::default()).unwrap();
}

fn ink_is_visible(doc: &Document, graphic: &skaf_docs_model::graphic::Graphic) -> bool {
    graphic.items.iter().any(|item| matches!(item, skaf_docs_model::graphic::GraphicItem::Image { media, .. } if doc.media.contains_key(media)))
}

#[test]
fn native_ink_survives_unrelated_edit_and_two_saves() {
    let mut doc = open_fixture(&ink_docx(None, false, false));
    let items = graphics(&doc);
    let [InlineObject::Graphic { graphic, .. }] = items.as_slice() else { panic!("expected one editable ink drawing") };
    assert_eq!(graphic.kind.noun(), "ink");
    assert!(graphic.source.is_some());
    assert!(!graphic.items.is_empty());

    edit_ink_neighbor(&mut doc, CONTAINER_TEXT.len());
    for _ in 0..2 {
        let (data, files) = check_ink_saved(&doc, "w14:contentPart");
        assert!(text(&files, MAIN_PART).contains(REVISED_TEXT));
        doc = open_fixture(&data);
        assert_eq!(graphics(&doc).len(), 1);
    }
}

#[test]
fn direct_native_ink_content_part_survives_unrelated_edit_and_two_saves() {
    let body = paragraph(&(words(CONTAINER_TEXT) + &run(r#"<w:contentPart r:id="ink"/>"#)));
    let mut doc = open_fixture(&ink_envelope(&body, false, None));
    assert_eq!(graphics(&doc).len(), 1);
    edit_ink_neighbor(&mut doc, CONTAINER_TEXT.len());
    for _ in 0..2 {
        let (data, files) = check_ink_saved(&doc, "w:contentPart");
        assert!(text(&files, MAIN_PART).contains(REVISED_TEXT));
        doc = open_fixture(&data);
        assert_eq!(graphics(&doc).len(), 1);
    }
}

#[test]
fn native_ink_keeps_alternate_content_and_preview_with_renamed_prefixes() {
    for prefix in ["wpi", "stylus"] {
        let mut doc = open_fixture(&ink_docx(Some(prefix), false, false));
        let items = graphics(&doc);
        let [InlineObject::Graphic { graphic, .. }] = items.as_slice() else { panic!("one selected ink drawing") };
        assert!(ink_is_visible(&doc, graphic));
        for _ in 0..2 {
            let (bytes, files) = check_ink_saved(&doc, "w14:contentPart");
            let xml = text(&files, MAIN_PART);
            assert!(xml.contains("<mc:AlternateContent>") && xml.contains("<mc:Fallback>"));
            expect_preview(&files, "v:imagedata", "r:id");
            doc = open_fixture(&bytes);
            assert_eq!(graphics(&doc).len(), 1);
        }
    }
}

fn assert_picture_chosen(doc: &Document) {
    assert!(graphics(doc).is_empty());
    assert!(paras(doc).into_iter().flat_map(|p| &p.objects).any(|obj| matches!(obj, InlineObject::Image { .. })));
}

#[test]
fn native_ink_missing_part_uses_available_fallback() {
    let mut parts = unzip(&ink_docx(Some("stylus"), false, false));
    assert!(parts.remove(INK_PART).is_some());
    let doc = read_parts(&parts);
    assert_picture_chosen(&doc);
    let output = unzip(&save(&doc));
    assert!(!text(&output, MAIN_PART).contains("w14:contentPart"));
    assert!(output.values().any(|bytes| bytes == PREVIEW_DATA.as_bytes()));
}

#[test]
fn native_ink_missing_optional_preview_keeps_native_part() {
    let mut parts = unzip(&ink_docx(Some("wpi"), false, false));
    assert!(parts.remove(PREVIEW_PART).is_some());
    let doc = read_parts(&parts);
    assert_eq!(graphics(&doc).len(), 1);
    let (_, output) = check_ink_saved(&doc, "w14:contentPart");
    assert!(!text(&output, MAIN_PART).contains("<mc:Fallback>"));
}

#[test]
fn native_ink_requires_the_bound_namespace_and_ink_content_type() {
    let input = ink_docx(Some("wpi"), false, false);
    let cases = [(MAIN_PART, INK_NS, "urn:skaf:test:unsupported-ink"), ("[Content_Types].xml", INK_MIME, "application/xml")];
    for (name, wanted, wrong) in cases {
        let mut parts = unzip(&input);
        patch_part(&mut parts, name, |xml| {
            if name == MAIN_PART {
                xml.replace(&format!(r#"xmlns:wpi="{wanted}""#), &format!(r#"xmlns:wpi="{wrong}""#))
            } else {
                xml.replace(wanted, wrong)
            }
        });
        assert_picture_chosen(&read_parts(&parts));
    }
}

#[test]
fn native_ink_copies_have_independent_parts_and_current_frames() {
    let mut doc = open_fixture(&ink_docx(Some("wpi"), false, false));
    let [mut item] = graphics(&doc).try_into().expect("one editable ink drawing");
    let InlineObject::Graphic { w, h, float, .. } = &mut item else { panic!() };
    let size = (288.0, 144.0);
    let position = (72.0, 36.0);
    (*w, *h) = size;
    (float.h_rel, float.v_rel, float.wrap, float.x, float.y) = (Anchor::Page, Anchor::Page, Wrap::Square, position.0, position.1);
    let mut line = Paragraph::new();
    for object in [item.clone(), item] {
        line.insert_object(line.len(), object, &Default::default()).unwrap();
    }
    doc.body = vec![skaf_docs_model::para_block(line)];
    let bytes = save(&doc);
    let files = unzip(&bytes);
    let main = text(&files, MAIN_PART);
    let links = text(&files, MAIN_RELS);
    let ids: [String; 2] = attr_values(&main, "w14:contentPart", "r:id").try_into().expect("two copies");
    let parts = ids.map(|id| part_at("word", &rel(&links, &id).1));
    assert_ne!(parts[0], parts[1]);
    for name in parts {
        assert_eq!(text(&files, &name), INK_XML);
    }
    for tag in ["wp:extent", "a:ext"] {
        assert_eq!(attr_values(&main, tag, "cx"), ["3657600"; 2], "{tag}");
    }
    assert_eq!(attr_values(&main, "v:shape", "style"), ["width:288pt;height:144pt"; 2]);
    assert_eq!(main.matches("<wp:posOffset>914400</wp:posOffset>").count(), 2);
    let current = graphics(&open_fixture(&bytes));
    assert_eq!(current.len(), 2);
    for object in current {
        let (w, h, fr) = object.frame().expect("saved drawing frame");
        assert_eq!(((w, h), (fr.x, fr.y)), (size, position));
    }
}

#[test]
fn native_ink_markup_limit_does_not_write_a_dangling_reference() {
    let doc = open_fixture(&ink_docx(None, false, true));
    let xml = super::border_lines::part(&save(&doc), MAIN_PART);
    assert!(!xml.contains("w14:contentPart"));
}

#[test]
fn native_ink_preserves_inner_transform_and_rotation_padding_on_unrelated_saves() {
    let mut doc = open_fixture(&ink_docx(None, true, false));
    for _ in 0..2 {
        let [item] = graphics(&doc).try_into().expect("rotated ink drawing");
        let (_, _, frame) = item.frame().unwrap();
        assert_eq!(frame.spin().deg, 45.0);
        assert!(frame.effect.iter().all(|v| v.abs() < 0.001), "{:?}", frame.effect);
        let (bytes, files) = check_ink_saved(&doc, "w14:contentPart");
        let xml = text(&files, MAIN_PART);
        for (tag, key, value) in [("a:off", "x", "127000"), ("a:ext", "cx", "914400"), ("w14:xfrm", "rot", "2700000")] {
            assert_eq!(attr_values(&xml, tag, key), [value]);
        }
        doc = open_fixture(&bytes);
    }
}

fn member_transform(prefix: &str, x: u32, (w, h): (u32, u32)) -> String {
    format!(r#"<{prefix}:xfrm><a:off x="{x}" y="0"/><a:ext cx="{w}" cy="{h}"/></{prefix}:xfrm>"#)
}

fn rect_member(name: &str, x: u32) -> String {
    let xfrm = member_transform("a", x, (914400, 914400));
    format!(
        r#"<wps:wsp><wps:cNvPr id="{x}" name="{name}"/><wps:cNvSpPr/>
        <wps:spPr>{xfrm}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr><wps:bodyPr/></wps:wsp>"#
    )
}

fn ink_member(x: u32, fallback: bool) -> String {
    let meta = format!(r#"<w14:nvContentPartPr><w14:cNvPr id="9" name="{INK_GROUP_MEMBER}"/><w14:cNvContentPartPr/></w14:nvContentPartPr>"#);
    let content = meta + &member_transform("w14", x, (914400, 457200));
    let original = pen_part(r#" bwMode="auto""#, &content);
    if !fallback {
        return original;
    }
    let xfrm = member_transform("a", x, (914400, 457200));
    let picture = format!(
        r#"<pic:pic><pic:nvPicPr><pic:cNvPr id="9" name="{INK_GROUP_MEMBER}"/><pic:cNvPicPr/></pic:nvPicPr>
        <pic:blipFill><a:blip r:embed="sketch"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
        <pic:spPr>{xfrm}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>"#
    );
    keep_compatible("wpi", INK_NS, &original, &picture)
}

fn group_layout(bounds: (u32, u32, u32), scale: (u32, u32)) -> String {
    let (x, w, h) = bounds;
    let (cx, cy) = scale;
    format!(
        r#"<wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="{x}" y="0"/><a:ext cx="{w}" cy="{h}"/>
        <a:chOff x="0" y="0"/><a:chExt cx="{cx}" cy="{cy}"/></a:xfrm></wpg:grpSpPr>"#
    )
}

fn nested_ink_docx(canvas: bool, ink: &str, fallback: bool, store: Option<&str>) -> Vec<u8> {
    let members = rect_member("West tile", 0) + ink + &rect_member("East tile", 1828800);
    let (uri, markup) = if canvas {
        (CANVAS_URI, format!(r#"<wpc:wpc xmlns:wpc="{CANVAS_URI}"><wpc:bg/><wpc:whole/>{members}</wpc:wpc>"#))
    } else {
        let style = group_layout((0, 2743200, 914400), (2743200, 914400));
        (GROUP_URI, format!("<wpg:wgp>{style}{members}</wpg:wgp>"))
    };
    let drawing = inline_drawing("Annotation panel", 12, (2743200, 914400), uri, &markup, None);
    let body = basic_paragraph(CONTAINER_TEXT) + &paragraph(&run(&drawing));
    ink_envelope(&body, fallback, store)
}

fn group_children(doc: &Document) -> &[skaf_docs_model::para::GroupChild] {
    let groups: Vec<_> = paras(doc)
        .into_iter()
        .flat_map(|p| &p.objects)
        .filter_map(|obj| if let InlineObject::Group { children, .. } = obj { Some(children.as_slice()) } else { None })
        .collect();
    let [group] = groups.as_slice() else { panic!("expected exactly one group") };
    group
}

fn assert_ink_between_rects(doc: &Document) {
    let [left, middle, right] = group_children(doc) else { panic!("expected three group members") };
    for box_shape in [&left.obj, &right.obj] {
        assert!(matches!(box_shape, InlineObject::Shape { .. }));
    }
    let InlineObject::Graphic { w, h, graphic, .. } = &middle.obj else { panic!("ink should be in the middle") };
    assert_eq!(graphic.kind.noun(), "ink");
    assert_eq!((middle.x, middle.y, *w, *h), (72.0, 0.0, 72.0, 36.0));
}

fn ink_transform(xml: &str) -> &str {
    let (_, member) = xml.split_once("<w14:contentPart").expect("ink content part");
    let (_, transform) = member.split_once("<w14:xfrm").expect("ink transform");
    transform
}

#[test]
fn native_ink_in_a_group_or_canvas_survives_unrelated_edit_and_two_saves() {
    for (canvas, fallback) in [(false, true), (true, false), (false, false), (true, true)] {
        let mut doc = open_fixture(&nested_ink_docx(canvas, &ink_member(914400, fallback), fallback, None));
        assert_ink_between_rects(&doc);
        edit_ink_neighbor(&mut doc, CONTAINER_TEXT.len());
        for _ in 0..2 {
            let (data, files) = check_ink_saved(&doc, "w14:contentPart");
            let main = text(&files, MAIN_PART);
            assert!(main.contains(REVISED_TEXT));
            let (before, after) = main.split_once("<w14:contentPart").unwrap();
            assert!(before.contains("<wps:wsp") && after.contains("<wps:wsp"));
            assert!(after.contains("<w14:nvContentPartPr>") && after.contains(&format!(r#"name="{INK_GROUP_MEMBER}""#)));
            let coords = ink_transform(&main);
            assert_eq!(attr_values(coords, "a:off", "x").first().map(String::as_str), Some("914400"));
            assert_eq!(attr_values(coords, "a:ext", "cx").first().map(String::as_str), Some("914400"));
            if fallback {
                assert!(main.contains("<mc:Fallback>"));
                expect_preview(&files, "a:blip", "r:embed");
            }
            doc = open_fixture(&data);
            assert_ink_between_rects(&doc);
        }
    }
}

#[test]
fn native_ink_in_a_group_shows_its_fallback_picture() {
    let doc = open_fixture(&nested_ink_docx(false, &ink_member(914400, true), true, None));
    let member = &group_children(&doc)[1].obj;
    let InlineObject::Graphic { graphic, .. } = member else { panic!("expected ink in the middle") };
    assert!(ink_is_visible(&doc, graphic));
}

#[test]
fn native_ink_in_a_nested_group_is_written_at_its_place_in_the_outer_group() {
    let style = group_layout((914400, 1828800, 1828800), (914400, 914400));
    let inner = format!("<wpg:grpSp>{style}{}</wpg:grpSp>", ink_member(0, false));
    let doc = open_fixture(&nested_ink_docx(false, &inner, false, None));
    let member = group_children(&doc).iter().find(|child| matches!(child.obj, InlineObject::Graphic { .. })).expect("flattened ink child");
    let (w, h, _) = member.obj.frame().unwrap();
    assert_eq!((member.x, member.y, w, h), (72.0, 0.0, 144.0, 72.0));

    let (_, files) = check_ink_saved(&doc, "w14:contentPart");
    let xml = text(&files, MAIN_PART);
    let coords = ink_transform(&xml);
    for (tag, property, value) in [("a:off", "x", "914400"), ("a:ext", "cx", "1828800"), ("a:ext", "cy", "914400")] {
        assert_eq!(attr_values(coords, tag, property).first().map(String::as_str), Some(value));
    }
}

fn assert_no_ink_entries(parts: &PackageParts, other_custom_xml: usize) {
    assert!(!parts.values().any(|data| data == INK_XML.as_bytes()));
    assert!(!text(parts, "[Content_Types].xml").contains(INK_MIME));
    assert_eq!(text(parts, MAIN_RELS).matches(r#"/customXml""#).count(), other_custom_xml);
}

#[test]
fn custom_xml_store_beside_native_ink_is_kept_and_ink_leaves_no_orphan() {
    let store = r#"<?xml version="1.0" encoding="UTF-8"?><metadata xmlns="urn:skaf:test:case"><title>Office draft</title></metadata>"#;
    let mixed_content = nested_ink_docx(false, &ink_member(914400, false), false, Some(store));
    let mut doc = open_fixture(&mixed_content);
    let (_, before) = check_ink_saved(&doc, "w14:contentPart");
    assert!(before.values().any(|bytes| bytes == store.as_bytes()));
    assert_eq!(before.values().filter(|bytes| *bytes == INK_XML.as_bytes()).count(), 1);

    doc.body.truncate(1);
    let after = unzip(&save(&doc));
    assert!(after.values().any(|bytes| bytes == store.as_bytes()));
    assert_no_ink_entries(&after, 1);
}

#[test]
fn deleting_drawing_level_native_ink_writes_no_orphan_ink_part() {
    for preview in [None, Some("wpi")] {
        let mut doc = open_fixture(&ink_docx(preview, false, false));
        assert_eq!(graphics(&doc).len(), 1);
        doc.body.truncate(1);
        assert_no_ink_entries(&unzip(&save(&doc)), 0);
    }
}

#[test]
fn group_member_ink_on_its_own_is_left_out_without_orphans() {
    for fallback in [true, false] {
        let mut doc = open_fixture(&nested_ink_docx(false, &ink_member(914400, fallback), fallback, None));
        let group = group_children(&doc);
        let detached = group.iter().find(|c| matches!(c.obj, InlineObject::Graphic { .. })).expect("ink group member").obj.clone();
        let mut paragraph = Paragraph::new();
        paragraph.insert_object(0, detached, &Default::default()).unwrap();
        doc.body[1] = skaf_docs_model::para_block(paragraph);
        let output = unzip(&save(&doc));
        assert!(!text(&output, MAIN_PART).contains("contentPart"), "fallback {fallback}");
        assert_no_ink_entries(&output, 0);
    }
}

#[test]
fn deleting_a_group_with_native_ink_writes_no_orphan_ink_part() {
    let mut doc = open_fixture(&nested_ink_docx(false, &ink_member(914400, true), true, None));
    assert_ink_between_rects(&doc);
    doc.body.pop();
    let parts = unzip(&save(&doc));
    assert!(!text(&parts, MAIN_PART).contains("contentPart"));
    assert_no_ink_entries(&parts, 0);
}

#[test]
fn hostile_native_ink_in_a_group_never_panics() {
    for fallback in [false, true] {
        let fixture = nested_ink_docx(false, &ink_member(914400, fallback), fallback, None);
        let clean = unzip(&fixture);
        let mut absent = clean.clone();
        absent.remove(INK_PART);
        let mut unresolved = clean.clone();
        patch_part(&mut unresolved, MAIN_PART, |markup| markup.replace(r#"r:id="ink""#, r#"r:id="none""#));
        let mut unknown_type = clean;
        patch_part(&mut unknown_type, "[Content_Types].xml", |xml| xml.replace(INK_MIME, "application/xml"));

        for (case, input) in [("missing part", absent), ("missing relationship", unresolved), ("wrong content type", unknown_type)] {
            let doc = read_parts(&input);
            let c = group_children(&doc);
            assert_eq!(c.len(), 2 + usize::from(fallback), "{case}");
            let counts = c.iter().fold((0, 0), |(ink, previews), child| match child.obj {
                InlineObject::Graphic { .. } => (ink + 1, previews),
                InlineObject::Image { .. } => (ink, previews + 1),
                _ => (ink, previews),
            });
            assert_eq!(counts, (0, usize::from(fallback)), "{case}");
            assert!(!super::border_lines::part(&save(&doc), MAIN_PART).contains("contentPart"), "{case}");
        }
    }

    let mut canvas = unzip(&nested_ink_docx(true, &ink_member(914400, false), false, None));
    let invalid = vec![0xfa, 0, b'<', 0xff];
    canvas.insert(INK_PART.into(), invalid.clone());
    let saved = unzip(&save(&read_parts(&canvas)));
    assert!(saved.values().any(|bytes| *bytes == invalid));
}

/// A TOC link should retain its destination and inherit the entry's appearance, as in Word for
/// Windows. Test ordinary fields and runs outside links separately so that a TOC fix cannot strip
/// their Hyperlink formatting.
fn complex_field_open(code: &str, content: &str) -> String {
    field_marker("begin", "") + &instruction(code) + &field_marker("separate", "") + content
}

fn hyperlink_style(id: &str) -> String {
    regular_style("") + &style_definition("character", id, "Hyperlink", "", r#"<w:rPr><w:color w:val="226699"/><w:u w:val="single"/></w:rPr>"#)
}

fn properties_at_text<'a>(doc: &'a Document, needle: &str) -> &'a skaf_docs_model::props::CharProps {
    doc.body
        .iter()
        .filter_map(|b| b.as_para())
        .find_map(|p| p.text.find(needle).map(|offset| p.props_of_char(offset)))
        .unwrap_or_else(|| panic!("No paragraph contains {needle:?}"))
}

#[test]
fn toc_entry_links_lose_the_hyperlink_style() {
    let target = "_ChapterAnchor";
    let formatted = |label| formatted_run(r#"<w:rStyle w:val="Hyperlink"/>"#, label);
    let link = |label| local_link(target, &formatted(label));
    let field = |code, content: String| paragraph(&complex_field_open(code, &content)) + &paragraph(&field_marker("end", ""));
    let body = [
        field(r#" TOC \o "1-3" \h \z \u "#, link("Listed")),
        field(" TOC ", formatted("Styled without link")),
        field(" QUOTE X ", link("Quotation")),
        paragraph(&link("Direct link")),
        bookmark(target, "Destination heading"),
    ]
    .concat();
    let doc = with_styles(&body, &hyperlink_style("Hyperlink"));
    assert_eq!(properties_at_text(&doc, "Listed").link.as_deref(), Some("#_ChapterAnchor"));
    for (text, style) in
        [("Listed", None), ("Styled without link", Some("Hyperlink")), ("Quotation", Some("Hyperlink")), ("Direct link", Some("Hyperlink"))]
    {
        assert_eq!(properties_at_text(&doc, text).style.as_deref(), style, "{text}");
    }
}

#[test]
fn toc_entry_links_lose_a_localized_hyperlink_style() {
    for id in ["Hipervnculo", "Hyperlnk"] {
        let target = "_ChapterAnchor";
        let link = |text| {
            let name = formatted_run(&format!(r#"<w:rStyle w:val="{id}"/>"#), text);
            let page = complex_field_open(r" PAGEREF _ChapterAnchor \h ", &words("3")) + &field_marker("end", "");
            local_link(target, &(name + &page))
        };
        let paragraphs =
            styled_paragraph("TOC1", &complex_field_open(r#" TOC \o "1-3" \h \z \u "#, &link("Chapter list"))) + &paragraph(&field_marker("end", ""));
        let body = format!(
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/>
            </w:docPartObj></w:sdtPr><w:sdtContent>{paragraphs}</w:sdtContent></w:sdt>{}{}"#,
            paragraph(&link("Direct link")),
            bookmark(target, "Destination heading")
        );
        let doc = with_styles(&body, &hyperlink_style(id));
        let entry = properties_at_text(&doc, "Chapter list");
        assert_eq!((entry.style.as_deref(), entry.link.as_deref()), (None, Some("#_ChapterAnchor")), "{id}");
        assert_eq!(properties_at_text(&doc, "Direct link").style.as_deref(), Some(id));
    }
}

fn numbering_selection(level: u32, id: Option<u32>) -> String {
    let id = id.map(|value| format!(r#"<w:numId w:val="{value}"/>"#)).unwrap_or_default();
    format!(r#"<w:numPr><w:ilvl w:val="{level}"/>{id}</w:numPr>"#)
}

#[test]
fn a_list_level_without_a_list_takes_the_style_s_list() {
    let definitions = [
        ("Heading2", "heading 2", "Normal", 1, Some(15)),
        ("Heading3", "heading 3", "Heading2", 2, None),
        ("Heading4", "heading 4", "Heading3", 3, None),
        ("Detached", "Detached", "Normal", 4, None),
    ]
    .map(|(name, label, parent, level, id)| {
        style_definition("paragraph", name, label, "", &format!(r#"<w:basedOn w:val="{parent}"/><w:pPr>{}</w:pPr>"#, numbering_selection(level, id)))
    })
    .concat();
    let body = [
        styled_paragraph("Heading3", &words("Third level")),
        paragraph_with(&(r#"<w:pStyle w:val="Heading2"/>"#.to_owned() + &numbering_selection(2, None)), "Local level"),
        paragraph_with(&numbering_selection(1, None), "Detached paragraph"),
    ]
    .concat();
    let doc = with_styles(&body, &(regular_style("") + &definitions));
    let definition = |doc: &Document, id| doc.styles.get(id).and_then(|s| s.para.numbering).map(|n| (n.num(), n.level()));
    for (heading, wanted) in [("Heading3", Some((15, 2))), ("Heading4", Some((15, 3))), ("Detached", None)] {
        assert_eq!(definition(&doc, heading), wanted, "{heading}");
    }
    let p = paras(&doc);
    let actual = doc.styles.resolve_para(&p[0].props).numbering;
    assert_eq!(actual.map(|n| (n.num(), n.level())), Some((15, 2)));
    assert_eq!(p[1].props.numbering.map(|n| (n.num(), n.level())), Some((15, 2)));
    assert_eq!(p[2].props.numbering, None);
    assert_eq!(definition(&open_fixture(&save(&doc)), "Heading3"), Some((15, 2)));
}

#[test]
fn cell_hide_mark_reads_and_round_trips() {
    let used = [true, false]
        .map(|hide| {
            let tag = if hide { "<w:hideMark/>" } else { "" };
            format!(r#"<w:tc><w:tcPr><w:tcW w:w="1900" w:type="dxa"/>{tag}</w:tcPr><w:p/></w:tc>"#)
        })
        .concat();
    let cols = r#"<w:gridCol w:w="1900"/>"#.repeat(2);
    let table = format!("<w:tbl><w:tblGrid>{cols}</w:tblGrid><w:tr>{used}</w:tr></w:tbl><w:p/>");
    each_generation(read_body(&table), 1, |_, doc| {
        let cells = &doc.body[0].as_table().unwrap().rows[0].cells;
        let flags: Vec<_> = cells.iter().map(|cell| cell.props.hide_mark).collect();
        assert_eq!(flags, [true, false]);
    });
}

#[test]
fn text_frames_read_and_round_trip() {
    let fixtures = [
        (r#"w:vAnchor="text" w:hAnchor="margin" w:xAlign="center" w:y="2" w:wrap="around""#, "Footer field"),
        (
            r#"w:w="3000" w:h="900" w:hRule="exact" w:hSpace="120" w:wrap="notBeside" w:hAnchor="page" w:vAnchor="page" w:x="1000" w:y="2000""#,
            "Panel",
        ),
        (r#"w:wrap="badWrap" w:hAnchor="badAnchor" w:w="-6" w:x="NaN""#, "Fallback example"),
        (r#"w:dropCap="drop" w:lines="2" w:wrap="around" w:vAnchor="text" w:hAnchor="text""#, "I"),
    ];
    let mut body = fixtures.map(|(attrs, text)| paragraph_with(&format!("<w:framePr {attrs}/>"), text)).concat();
    body += &basic_paragraph("ntroduction");
    let source = read_body(&body);
    let paragraphs = paras(&source);
    let horizontal = |p: &Paragraph| p.props.frame.as_ref().expect("positioned paragraph").clone();
    let first = horizontal(paragraphs[0]);
    assert_eq!(
        (
            first.wrap.as_str(),
            first.vertical.anchor.as_str(),
            first.horizontal.anchor.as_str(),
            first.horizontal.alignment.as_deref(),
            first.vertical.offset
        ),
        ("around", "text", "margin", Some("center"), 0.1)
    );
    let second = horizontal(paragraphs[1]);
    assert_eq!(
        (
            second.extent.w,
            second.extent.h,
            second.extent.h_exact,
            second.horizontal.padding,
            second.wrap.as_str(),
            second.horizontal.offset,
            second.vertical.offset
        ),
        (Some(150.0), Some(45.0), true, 6.0, "notBeside", 50.0, 100.0)
    );
    let fallback = horizontal(paragraphs.iter().find(|p| p.text.contains("Fallback")).unwrap());
    assert_eq!(
        (fallback.wrap.as_str(), fallback.horizontal.anchor.as_str(), fallback.extent.w, fallback.horizontal.offset),
        ("auto", "page", None, 0.0)
    );
    let cap_is_inline = |doc: &Document| paras(doc).iter().any(|p| p.props.drop_cap == Some(2) && p.props.frame.is_none());
    assert!(cap_is_inline(&source));
    let imported = open_fixture(&save(&source));
    assert!(cap_is_inline(&imported));
    assert_eq!(horizontal(imported.body[0].as_para().unwrap()), first);
    assert_eq!(horizontal(imported.body[1].as_para().unwrap()), second);
}

#[test]
fn a_frame_in_the_paragraph_defaults_frames_nothing() {
    let defaults = r#"<w:docDefaults><w:pPrDefault><w:pPr>
        <w:framePr w:anchorLock="0" w:w="0" w:h="0" w:vSpace="0" w:hSpace="0" w:xAlign="left" w:y="0" w:hRule="exact" w:vAnchor="margin"/>
        <w:spacing w:after="140"/></w:pPr></w:pPrDefault></w:docDefaults>"#;
    let sidebar = style_definition(
        "paragraph",
        "Sidebar",
        "Sidebar",
        "",
        r#"<w:pPr>
        <w:framePr w:wrap="around" w:hAnchor="margin" w:vAnchor="text" w:xAlign="right" w:y="2"/></w:pPr>"#,
    );
    let definitions = word_part("styles", &(defaults.to_owned() + &regular_style("") + &sidebar));
    let header = word_part("hdr", &basic_paragraph("Report title"));
    let section = r#"<w:sectPr><w:headerReference w:type="default" r:id="heading"/></w:sectPr>"#;
    let body = basic_paragraph("Summary") + &styled_paragraph("Sidebar", &words("Callout")) + section;
    let doc = open_fixture(&docx(
        &body,
        &[("definitions", "styles", "styles.xml"), ("heading", "header", "header1.xml")],
        &[("word/styles.xml", &definitions), ("word/header1.xml", &header)],
    ));
    let xml = saved_styles(&doc);
    assert!(!xml.child("w:docDefaults").unwrap().descendants().any(|el| el.is("w:framePr")));
    each_generation(doc, 1, |_, imported| {
        let base = &imported.styles.default_para;
        assert_eq!((base.frame.is_none(), base.space_after), (true, Some(7.0)));
        let resolve = |p: &Paragraph| imported.styles.resolve_para(&p.props).frame;
        let head_id = imported.last_section.headers.default.expect("attached header");
        let head = imported.parts[&head_id].blocks[0].as_para().unwrap();
        let main = imported.body[0].as_para().unwrap();
        for (story, label) in [(head, "Report title"), (main, "Summary")] {
            assert_eq!(story.text, label);
            assert!(resolve(story).is_none());
        }
        let side = resolve(imported.body[1].as_para().unwrap()).expect("right sidebar");
        assert_eq!((side.horizontal.anchor.as_str(), side.horizontal.alignment.as_deref()), ("margin", Some("right")));
    });
}

#[test]
fn vml_freeform_rule_in_header() {
    let rule = r##"<v:shape coordsize="1000,1000" path="m,500l1000,500xe"
        style="position:absolute;margin-left:0;margin-top:28pt;width:350pt;height:14pt;z-index:2;mso-position-horizontal-relative:margin;mso-position-vertical-relative:margin"
        fillcolor="this" stroked="t" strokecolor="#2255bb" strokeweight="1.25pt">
        <v:fill opacity="0"/><w10:wrap xmlns:w10="urn:schemas-microsoft-com:office:word" anchorx="margin"/></v:shape>"##;
    let triangle = r#"<v:shape style="width:24pt;height:14pt" coordorigin="100,100" coordsize="200,100"
        path="t100,100r100,0,0,100nfx e" strokecolor="red"><v:stroke opacity="32768f"/></v:shape>"#;
    let header = basic_paragraph("Brochure") + &paragraph(&(vml_run(rule) + &vml_run(triangle)));
    let source = header_document(&basic_paragraph("Page"), &header, &[]);
    each_generation(source, 1, |_, doc| {
        let drawings = &default_header(doc)[1].as_para().unwrap().objects;
        let [rule, triangle] = drawings.as_slice() else { panic!("expected two drawn paths") };
        let reference = [
            (rule, (350.0, 14.0), Rgb(34, 85, 187), [[0.0, 7.0], [350.0, 7.0]].as_slice()),
            (triangle, (24.0, 14.0), Rgb(255, 0, 0), [[0.0, 0.0], [12.0, 0.0], [12.0, 14.0]].as_slice()),
        ];
        let close = |a: f32, b: f32| (a - b).abs() < 0.05;
        for (obj, (width, height), color, vertices) in reference {
            let InlineObject::Shape { kind, w, h, fill, stroke, stroke_width, float, freeform: Some(path), .. } = obj else {
                panic!("missing VML freeform");
            };
            assert_eq!((*kind, *stroke, fill.as_ref().map(Fill::main_color)), (ShapeKind::Freeform, Some(color), None));
            assert!(close(*w, width) && close(*h, height), "{w} {h}");
            let placed = path.placed(0.0, 0.0, *w, *h);
            let [(got, true)] = placed.as_slice() else { panic!("expected one closed path") };
            assert!(path.paths[0].closed);
            assert_eq!(got.len(), vertices.len());
            assert!(got.iter().zip(vertices).all(|(a, b)| close(a[0], b[0]) && close(a[1], b[1])));
            if color == Rgb(34, 85, 187) {
                assert!(close(*stroke_width, 1.25) && close(float.y, 28.0));
                assert_eq!((float.h_rel, float.v_rel, float.wrap), (Anchor::Margin, Anchor::Margin, Wrap::InFrontOfText));
            } else {
                assert!(close(path.alpha, 0.5));
            }
        }
    });
}

#[test]
fn hostile_vml_paths_stay_finite() {
    let candidates = [
        "m,",
        "l",
        "mxe",
        "m888888888888888888888888888,0l-88888888888888888888,1e",
        "mNaN,infl-inf,nan",
        "m@3,@4l@5,@6nfnse",
        "wa3",
        "c3",
        "m١٣,٤l٥,٦",
        "m2,3c",
        "m3,2v4,5,6",
        "ar0,0,8,8,0,0,8,8at",
        "m0,0r2,3,2,3,2,3,2,3,2,3x x x l",
        "--..,,@@ ,,, xm3.7.1,4..5l+-+,-e",
        "🗺m2,2l3,3",
        "qbqxqyaeal2,4,6,8,10,12",
    ];
    let units = [("0,0", "0,0"), ("-8,-8", "q,z"), ("2e39,x", "-99999999999999999999,99999999999999999999"), ("", ""), ("2,2", "1e308,1e308")];
    for (digits, origin) in units {
        for path in candidates {
            let shape = format!(
                r#"<v:shape coordsize="{digits}" coordorigin="{origin}" path="{path}" style="width:3e30pt;height:-7pt" strokecolor="black"/>"#
            );
            let doc = read_body(&vml_paragraph(&shape));
            for item in &doc.body[0].as_para().unwrap().objects {
                if let InlineObject::Shape { w, h, freeform: Some(curve), .. } = item {
                    assert!(!path.contains('@'), "formula coordinates are unsupported");
                    assert!([*w, *h, curve.alpha].into_iter().all(f32::is_finite), "{path}");
                    let finite = |xy: &[f32; 2]| xy.iter().all(|value| value.is_finite());
                    assert!(curve.paths.iter().flat_map(|layer| &layer.pts).all(finite), "{path}: {digits}, {origin}");
                    assert!(curve.placed(0.0, 0.0, *w, *h).iter().flat_map(|(points, _)| points).all(finite));
                }
            }
            save(&doc);
        }
    }
}

#[test]
fn bidi_theme_slots_follow_the_theme_font_language() {
    let book = "Times New Roman";
    let font_face = |tag, latin, cs, hebrew, arabic: Option<&str>| {
        let arabic = arabic.map(|face| format!(r#"<a:font script="Arab" typeface="{face}"/>"#)).unwrap_or_default();
        format!(
            r#"<a:{tag}><a:latin typeface="{latin}"/><a:ea typeface=""/><a:cs typeface="{cs}"/>
            {arabic}<a:font script="Hebr" typeface="{hebrew}"/></a:{tag}>"#
        )
    };
    let tests = [
        ("", "", true, "", [book, book]),
        ("", "Arial", true, "ar-SA", [book, book]),
        (r#"w:val="en-US""#, "Arial", true, "", [book, book]),
        (r#"w:bidi="ar-SA""#, "", true, "he-IL", ["Georgia", "Trebuchet MS"]),
        (r#"w:bidi="ar-SA""#, "Arial", true, "", ["Georgia", "Trebuchet MS"]),
        (r#"w:bidi="he-IL""#, "", true, "", ["Courier New", "Comic Sans MS"]),
        (r#"w:bidi="ur-PK""#, "Arial", true, "", ["Georgia", "Trebuchet MS"]),
        (r#"w:bidi="pa-PK""#, "Arial", true, "", ["Georgia", "Trebuchet MS"]),
        (r#"w:bidi="pa-IN""#, "Arial", true, "", ["Arial", "Arial"]),
        (r#"w:bidi="fr-FR""#, "Arial", true, "", ["Verdana", "Impact"]),
        (r#"w:bidi="th-TH""#, "Arial", true, "", ["Arial", "Arial"]),
        (r#"w:bidi="th-TH""#, "", true, "", [book, book]),
        (r#"w:bidi="ar-SA""#, "Arial", false, "", ["Arial", "Arial"]),
    ];
    for (lang, cs, scripts, override_lang, expected) in tests {
        let major = font_face("majorFont", "Verdana", cs, "Courier New", scripts.then_some("Georgia"));
        let minor = font_face("minorFont", "Impact", cs, "Comic Sans MS", scripts.then_some("Trebuchet MS"));
        let theme = format!(
            r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Languages"><a:themeElements>
            <a:fontScheme name="Publishing">{major}{minor}</a:fontScheme></a:themeElements></a:theme>"#
        );
        let lang_tag = if lang.is_empty() { String::new() } else { format!("<w:themeFontLang {lang}/>") };
        let settings = word_part("settings", &lang_tag);
        let inherited = word_part(
            "styles",
            r#"<w:docDefaults><w:rPrDefault><w:rPr>
            <w:rFonts w:ascii="Andale Mono" w:hAnsi="Andale Mono" w:cs="Andale Mono"/><w:lang w:val="en-US" w:bidi="ar-SA"/>
            </w:rPr></w:rPrDefault></w:docDefaults>"#,
        );
        let override_run = if override_lang.is_empty() { String::new() } else { format!(r#"<w:lang w:bidi="{override_lang}"/>"#) };
        let content = ["majorBidi", "minorBidi", "majorHAnsi"]
            .map(|slot| paragraph(&formatted_run(&format!(r#"<w:rFonts w:hAnsiTheme="{slot}" w:asciiTheme="{slot}"/>{override_run}"#), "Sample")))
            .concat();
        let doc = open_fixture(&docx(
            &content,
            &[("settings", "settings", "settings.xml"), ("styles", "styles", "styles.xml"), ("theme", "theme", "theme/languages.xml")],
            &[("word/styles.xml", &inherited), (SETTINGS_PART, &settings), ("word/theme/languages.xml", &theme)],
        ));
        let actual: Vec<_> = paras(&doc).into_iter().map(|p| p.runs[0].props.font.as_deref()).collect();
        assert_eq!(actual, [Some(expected[0]), Some(expected[1]), Some("Verdana")], "{lang}, {cs}, {scripts}, {override_lang}");
    }
}

#[test]
fn east_asian_theme_script_is_populated_from_theme_font_lang() {
    let variants = [
        (Some("zh-CN"), Some("Hans")),
        (Some("zh-TW"), Some("Hant")),
        (Some("zh-Hant-CN"), Some("Hant")),
        (Some("ja-JP"), Some("Jpan")),
        (Some("ko-KR"), Some("Hang")),
        (Some("en-US"), None),
        (None, None),
    ];
    for (locale, script) in variants {
        let preferences = locale.map(|code| format!(r#"<w:themeFontLang w:eastAsia="{code}"/>"#)).unwrap_or_default();
        let doc = with_settings(Some(&preferences));
        assert_eq!(doc.settings.theme_ea_script.as_deref(), script, "{locale:?}");
    }
}

fn fallback_sample(names: &str) -> Document {
    let fonts = format!(r#"<w:rFonts w:hAnsi="{names}" w:ascii="{names}"/>"#);
    read_body(&paragraph(&formatted_run(&fonts, "Family selection")))
}

#[test]
fn a_hostile_fallback_list_keeps_its_leading_families() {
    let mut names: Vec<_> = (0..500).map(|n| format!("LongFallbackCandidate{n:03}")).collect();
    names.push("Source Serif 4".into());
    let doc = fallback_sample(&names.join(";"));
    let p = doc.body[0].as_para().unwrap();
    let kept = p.runs[0].props.font.as_deref().expect("keep first family");
    assert!(kept.len() <= 256, "{} bytes in {kept}", kept.len());
    let retained: Vec<_> = kept.split(';').collect();
    assert!(!retained[0].is_empty());
    assert_eq!(retained, names[..retained.len()]);
}

#[test]
fn fallback_fonts_preserve_order_and_spacing() {
    for list in ["Liberation Sans;Arial", "Atkinson Hyperlegible;Noto Sans;Arial", "Book One; Book Two"] {
        let doc = fallback_sample(list);
        let p = paras(&doc)[0];
        assert!(!p.runs.is_empty());
        assert!(p.runs.iter().all(|run| run.props.font.as_deref() == Some(list)), "{list}");
    }
}

fn read_font_table(entries: &[(&str, &str)]) -> Document {
    let body =
        entries.iter().map(|&(family, category)| format!(r#"<w:font w:name="{family}"><w:family w:val="{category}"/></w:font>"#)).collect::<String>();
    let xml = word_part("fonts", &body);
    let bytes = docx("<w:p/>", &[("fontIndex", "fontTable", "fontTable.xml")], &[("word/fontTable.xml", &xml)]);
    open_fixture(&bytes)
}

#[test]
fn roman_fonts_are_read_from_the_font_table() {
    let doc = read_font_table(&[("Edition Text", "roman"), ("Edition Display", "swiss")]);
    assert_eq!(doc.settings.roman_fonts, ["Edition Text"]);
}

#[test]
fn roman_fonts_split_fallback_lists() {
    let doc = read_font_table(&[("Baskerville;Georgia", "roman")]);
    assert_eq!(doc.settings.roman_fonts, ["Baskerville", "Georgia"]);
}

#[test]
fn html_auto_spacing_off_is_read_and_kept() {
    for (flag, wanted) in [("<w:doNotUseHTMLParagraphAutoSpacing/>", true), ("", false)] {
        let tag = format!("<w:compat>{flag}</w:compat>");
        each_generation(with_settings(Some(&tag)), 1, |_, doc| {
            assert_eq!(doc.settings.sum_paragraph_spacing, wanted, "{flag}");
        });
    }
}

#[test]
fn do_not_expand_shift_return_is_read_and_kept() {
    for state in [None, Some(false), Some(true)] {
        let option = match state {
            Some(true) => "<w:doNotExpandShiftReturn/>",
            Some(false) => r#"<w:doNotExpandShiftReturn w:val="0"/>"#,
            None => "",
        };
        let xml = format!("<w:compat>{option}</w:compat>");
        each_generation(with_settings(Some(&xml)), 1, |_, actual| {
            assert_eq!(actual.settings.do_not_expand_shift_return, state == Some(true), "{state:?}");
        });
    }
}

#[test]
fn a_right_triangle_keeps_its_right_angle() {
    let xml = anchored_wsp("Cutout", 1397000, 711200, r#"<a:prstGeom prst="rtTriangle"><a:avLst/></a:prstGeom>"#, "", "<wps:cNvSpPr/>");
    each_generation(read_body(&paragraph(&xml)), 1, |n, doc| {
        let p = doc.body[0].as_para().unwrap();
        assert!(matches!(p.objects[0], InlineObject::Shape { kind: ShapeKind::RightTriangle, .. }), "triangle preset changed after {n} saves",);
    });
}

#[test]
fn hyperlink_with_empty_target_is_no_link() {
    let link_run = |rid, label| {
        let with_style = formatted_run(r#"<w:rStyle w:val="Hyperlink"/>"#, label);
        format!(r#"<w:hyperlink r:id="{rid}">{with_style}</w:hyperlink>"#)
    };
    let main = word_part(
        "document",
        &format!(
            "<w:body>{}</w:body>",
            paragraph(&(link_run("blank", "Title") + &link_run("mail", "Email") + &local_link("index", &words("Index"))))
        ),
    );
    let email = "mailto:docs@example.com";
    let links = format!(
        r#"<Relationships xmlns="{PACKAGE_NS}">
        <Relationship Id="blank" Type="{OFFICE_REL_NS}/hyperlink" Target="" TargetMode="External"/>
        <Relationship Id="mail" Type="{OFFICE_REL_NS}/hyperlink" Target="{email}" TargetMode="External"/>
        </Relationships>"#
    );
    let initial = [("_rels/.rels", main_relationships()), (MAIN_PART, &main), (MAIN_RELS, &links)];
    let doc = open_fixture(&package(initial.map(|(name, xml)| (name, xml.as_bytes()))));
    let p = doc.body[0].as_para().unwrap();
    assert_eq!(p.plain_text(), "TitleEmailIndex");
    assert_eq!(p.props_of_char(0).link, None);
    assert_eq!(p.props_of_char(0).style.as_deref(), Some("Hyperlink"));
    assert_eq!(p.props_of_char(5).link.as_deref(), Some(email));
    assert_eq!(p.props_of_char(10).link.as_deref(), Some("#index"));
    let restored = open_fixture(&save(&doc));
    let p = restored.body[0].as_para().unwrap();
    assert_eq!(p.props_of_char(0).link, None);
    assert_eq!(p.props_of_char(5).link.as_deref(), Some(email));
}

fn picture_effect_drawing(rid: &str, dml: &str) -> String {
    let content = format!(r#"<pic:pic><pic:blipFill><a:blip r:embed="{rid}">{dml}</a:blip></pic:blipFill></pic:pic>"#);
    inline_drawing("Correction preview", 22, (1270000, 635000), PICTURE_NS, &content, None)
}

fn fx_in_image(o: &InlineObject) -> Option<(skaf_docs_model::picfx::PicFx, Wrap)> {
    if let InlineObject::Image { fx, float, .. } = o { Some((*fx, float.wrap)) } else { None }
}

fn header_picture_fx(doc: &Document) -> (skaf_docs_model::picfx::PicFx, Wrap) {
    default_header(doc).iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).find_map(fx_in_image).expect("header picture")
}

fn washout(fx: skaf_docs_model::picfx::PicFx) {
    assert!(fx.bright.abs_diff(70_000) <= 2 && fx.contrast.abs_diff(-70_000) <= 2, "{fx:?}");
}

#[test]
fn picture_brightness_contrast_transparency() {
    use skaf_docs_model::picfx::PicFx;

    let gain = r#"gain="19661f" blacklevel="22938f""#;
    let legacy = [
        (gain, Some(PicFx::new(70_000, -70_000, 0))),
        (r#"gain="0.5" blacklevel="0.25""#, Some(PicFx::new(50_000, -50_000, 0))),
        (r#"gain="131072f""#, Some(PicFx::new(0, 50_000, 0))),
        ("", Some(PicFx::default())),
        (r#"gain="NaNf" blacklevel="infinity""#, None),
        (r#"gain="-99999999f" blacklevel="99999999999f""#, None),
        (r#"gain="1e308" blacklevel="-1e308""#, None),
        (r#"gain="f" blacklevel="--3""#, None),
    ];
    let modern = [
        (r#"<a:lum bright="80000" contrast="-80000"/>"#, Some(PicFx::new(80_000, -80_000, 0))),
        (r#"<a:alphaModFix amt="40000"/><a:lum bright="-20000"/>"#, Some(PicFx::new(-20_000, 0, 60_000))),
        ("", Some(PicFx::default())),
        (r#"<a:lum bright="999999999" contrast="-99999999999999999999"/><a:alphaModFix amt="-5"/>"#, Some(PicFx::new(100_000, -100_000, 100_000))),
        (r#"<a:alphaModFix amt="250000"/><a:lum bright="x" contrast=""/>"#, Some(PicFx::default())),
    ];
    let legacy_body =
        legacy.map(|(attrs, _)| vml_paragraph(&format!(r#"<v:shape style="width:1in;height:36pt"><v:imagedata {attrs} r:id="photo"/></v:shape>"#)));
    let main = legacy_body.concat() + &modern.map(|(effect, _)| paragraph(&run(&picture_effect_drawing("photo", effect)))).concat();
    let xml = word_part("document", &format!("<w:body>{main}</w:body>"));
    let links = rels(&[("photo", "image", "media/swatches.png")]);
    let bytes = zip(&[
        ("_rels/.rels", main_relationships().as_bytes()),
        (MAIN_PART, xml.as_bytes()),
        (MAIN_RELS, links.as_bytes()),
        ("word/media/swatches.png", b"\x89PNG\r\n\x1a\nopaque test bytes"),
    ]);
    let doc = open_fixture(&bytes);
    let effects = |d: &Document| paras(d).into_iter().map(|p| fx_in_image(&p.objects[0]).expect("expected picture").0).collect::<Vec<_>>();
    let captured = effects(&doc);
    let all = legacy.into_iter().chain(modern);
    assert_eq!(captured.len(), legacy.len() + modern.len());
    for ((kind, expected), actual) in all.zip(&captured) {
        assert_eq!(actual, &actual.clamped());
        if let Some(wanted) = expected {
            assert!(actual.bright.abs_diff(wanted.bright) <= 2 && actual.contrast.abs_diff(wanted.contrast) <= 2, "{kind}: {actual:?}");
            assert_eq!(actual.transparency, wanted.transparency);
        }
    }
    assert_eq!(effects(&open_fixture(&save(&doc))), captured);
}

#[test]
fn washout_picture_watermark_in_header() {
    let picture = centered_vml_image(r#"id="WordPictureWatermark8""#, r#"o:title="washout" gain="19661f" blacklevel="22938f""#);
    let watermarks = format!(
        r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Watermarks"/><w:docPartUnique/></w:docPartObj></w:sdtPr>
        <w:sdtContent>{}</w:sdtContent></w:sdt>"#,
        paragraph(&picture)
    );
    let relationships = rels(&[("headerImage", "image", "media/wash.png")]);
    let doc = header_document(
        &basic_paragraph("Main"),
        &watermarks,
        &[("word/_rels/header1.xml.rels", &relationships), ("word/media/wash.png", COVER_BYTES)],
    );
    washout(header_picture_fx(&doc).0);
}

#[test]
fn faded_picture_behind_text_in_header() {
    use skaf_docs_model::picfx::PicFx;
    let style = r#"<wp:positionH relativeFrom="margin"><wp:align>center</wp:align></wp:positionH>
        <wp:positionV relativeFrom="margin"><wp:align>center</wp:align></wp:positionV><wp:extent"#;
    let drawing = picture_effect_drawing("headerImage", r#"<a:alphaModFix amt="17500"/>"#)
        .replace("<wp:inline", r#"<wp:anchor behindDoc="1" layoutInCell="1""#)
        .replace("</wp:inline>", "</wp:anchor>")
        .replace("<wp:extent", style)
        .replace("<wp:docPr", "<wp:wrapNone/><wp:docPr");
    let relationships = rels(&[("headerImage", "image", "media/wash.png")]);
    let doc = header_document(
        &basic_paragraph("Main"),
        &paragraph(&run(&drawing)),
        &[("word/_rels/header1.xml.rels", &relationships), ("word/media/wash.png", COVER_BYTES)],
    );
    each_generation(doc, 1, |_, imported| {
        assert_eq!(header_picture_fx(imported), (PicFx::new(0, 0, 82_500), Wrap::BehindText));
    });
}

#[test]
fn ole_preview_keeps_its_corrections() {
    let preview = r##"<v:shape id="_x0000_i1027" type="#_x0000_t75" style="width:72pt;height:36pt" o:ole="">
        <v:imagedata r:id="cover" gain="19661f" blacklevel="22938f"/>
        </v:shape>"##;
    let xml = run(&format!(r#"<w:object w:dyaOrig="720" w:dxaOrig="1440">{preview}</w:object>"#));
    let doc = ole_fixture(&xml, false);
    let p = doc.body[0].as_para().unwrap();
    washout(p.objects.iter().find_map(fx_in_image).expect("imported preview").0);
}

#[test]
fn row_table_borders_round_trip() {
    let edges = [("top", 8), ("insideV", 4)].map(|(tag, size)| format!(r#"<w:{tag} w:sz="{size}" w:val="single"/>"#)).concat();
    let cells = "<w:tc><w:p/></w:tc>".repeat(2);
    let adjusted_row = format!(
        r#"<w:tr><w:tblPrEx><w:tblBorders>{edges}</w:tblBorders></w:tblPrEx>
        <w:trPr><w:trHeight w:val="420"/></w:trPr>{cells}</w:tr>"#
    );
    let grid = r#"<w:tblGrid><w:gridCol w:w="1900"/><w:gridCol w:w="2100"/></w:tblGrid>"#;
    let doc = read_body(&format!("<w:tbl><w:tblPr/>{grid}{adjusted_row}<w:tr>{cells}</w:tr></w:tbl><w:p/>"));
    let bytes = save(&doc);
    let xml = super::border_lines::part(&bytes, MAIN_PART);
    assert_eq!(xml.matches("<w:tblPrEx>").count(), 1);
    assert_eq!(attr_values(&xml, "w:insideV", "w:sz"), ["4"]);
    assert_eq!(open_fixture(&bytes).body, doc.body);
}

#[test]
fn field_result_keeps_run_props() {
    let defs = regular_style(r#"<w:rPr><w:sz w:val="8"/></w:rPr>"#)
        + &style_definition("character", "CounterStyle", "Counter Style", "", r#"<w:rPr><w:sz w:val="18"/><w:b/></w:rPr>"#);
    let forms =
        [(r#"<w:sz w:val="18"/><w:b/>"#, Some(9.0), None), (r#"<w:rStyle w:val="CounterStyle"/>"#, None, Some("CounterStyle")), ("", None, None)];
    let label = "Page count ";
    for (style, expected_size, expected_style) in forms {
        let displayed = formatted_run(style, "8");
        let flags = r#" w:fldLock="1" w:dirty="1""#;
        let short = simple_field("PAGE", flags, &displayed);
        let many = [
            run(&format!(r#"<w:rPr><w:sz w:val="6"/><w:i/></w:rPr><w:fldChar w:fldCharType="begin"{flags}/>"#)),
            instruction("PAGE"),
            field_marker("separate", ""),
            formatted_run(r#"<w:sz w:val="40"/>"#, ""),
            displayed,
            run(r#"<w:rPr><w:sz w:val="50"/></w:rPr><w:fldChar w:fldCharType="end"/>"#),
        ]
        .concat();
        for fixture in [short, many] {
            let body = paragraph(&(formatted_run(r#"<w:sz w:val="18"/>"#, label) + &fixture));
            each_generation(with_styles(&body, &defs), 1, |_, doc| {
                let p = doc.body[0].as_para().unwrap();
                assert_eq!(p.props_at(0).size, Some(9.0));
                let actual = p.props_of_char(label.len());
                assert_eq!((actual.size, actual.style.as_deref(), actual.italic), (expected_size, expected_style, None));
                let InlineObject::Field { instr, result, locked, dirty, .. } = &p.objects[0] else { panic!("expected PAGE") };
                assert_eq!((instr.as_str(), result.as_str(), *locked, *dirty), ("PAGE", "8", true, true));
            });
        }
    }
}

#[test]
fn empty_field_keeps_begin_props() {
    let sequence = [
        run(r#"<w:rPr><w:sz w:val="14"/><w:i/></w:rPr><w:fldChar w:fldCharType="begin"/>"#),
        instruction("PAGE"),
        field_marker("separate", ""),
        formatted_run(r#"<w:sz w:val="40"/>"#, ""),
        field_marker("end", ""),
    ]
    .concat();
    let doc = read_body(&paragraph(&sequence));
    let p = doc.body[0].as_para().unwrap();
    let begin = p.props_at(0);
    assert_eq!((begin.size, begin.italic), (Some(7.0), Some(true)));
    assert!(matches!(&p.objects[0], InlineObject::Field { result, .. } if result.is_empty()));
}

fn single_shape_body(preset: &str, dimensions: (u32, u32), stroke: &str) -> String {
    let properties = format!(r#"<a:prstGeom prst="{preset}"/><a:noFill/>{stroke}"#);
    paragraph(&anchored_wsp("Proof outline", dimensions.0, dimensions.1, &properties, "", "<wps:cNvSpPr/>"))
}

#[test]
fn shape_dashes_import_and_save() {
    use skaf_docs_model::line_dash::LineDash;
    let preset = |value| format!(r#"<a:prstDash val="{value}"/>"#);
    let custom = |pieces: &[(&str, &str)]| {
        format!("<a:custDash>{}</a:custDash>", pieces.iter().map(|(d, sp)| format!(r#"<a:ds d="{d}" sp="{sp}"/>"#)).collect::<String>(),)
    };
    let candidates = [
        (preset("dash"), LineDash::Dash),
        (preset("sysDashDot"), LineDash::SystemDashDot),
        (custom(&[("500000", "200000"), ("120000", "330000")]), LineDash::Custom(vec![(500_000, 200_000), (120_000, 330_000)])),
        (custom(&[("500%", "220%")]), LineDash::Custom(vec![(500_000, 220_000)])),
        (custom(&[("NaN%", "-1")]), LineDash::Solid),
        (preset("solid"), LineDash::Solid),
        (String::new(), LineDash::Solid),
    ];
    for (dash, expected) in candidates {
        let outline = format!(r#"<a:ln w="25400"><a:solidFill><a:srgbClr val="B22244"/></a:solidFill>{dash}</a:ln>"#);
        let doc = read_body(&single_shape_body("rect", (762000, 381000), &outline));
        each_generation(doc, 1, |_, current| {
            let obj = &current.body[0].as_para().unwrap().objects[0];
            let InlineObject::Shape { w, h, stroke, stroke_width, extra, .. } = obj else { panic!("shape missing") };
            assert_eq!(extra.dash, expected, "{dash}");
            assert_eq!((*w, *h, *stroke, *stroke_width), (60.0, 30.0, Some(Rgb(178, 34, 68)), 2.0));
        });
    }
}

fn verify_cap(doc: Document, expected: skaf_docs_model::connector::LineCap) {
    each_generation(doc, 1, |_, copy| {
        let p = copy.body[0].as_para().unwrap();
        let InlineObject::Shape { extra, .. } = &p.objects[0] else { panic!("outline shape missing") };
        assert_eq!(extra.cap, expected);
    });
}

#[test]
fn shape_caps_import_and_round_trip() {
    use skaf_docs_model::connector::LineCap::{Flat, Round, Square};
    for (value, expected) in [(Some("flat"), Flat), (Some("sq"), Square), (Some("rnd"), Round), (Some("unknown"), Flat), (None, Flat)] {
        let attr = value.map(|v| format!(r#" cap="{v}""#)).unwrap_or_default();
        for paint in [r#"<a:solidFill><a:srgbClr val="B04010"/></a:solidFill>"#, "<a:noFill/>"] {
            let outline = format!(r#"<a:ln{attr} w="15240">{paint}</a:ln>"#);
            verify_cap(read_body(&single_shape_body("line", (762000, 0), &outline)), expected);
        }
    }
}

#[test]
fn vml_line_caps_import_and_round_trip() {
    use skaf_docs_model::connector::LineCap::{Flat, Round, Square};
    for (value, expected) in [(Some("flat"), Flat), (Some("square"), Square), (Some("round"), Round), (None, Flat)] {
        let attr = value.map(|v| format!(r#" endcap="{v}""#)).unwrap_or_default();
        let end = format!("<v:stroke{attr}/>");
        for (definition, override_stroke) in [(end.as_str(), ""), ("", end.as_str())] {
            let markup = format!(
                r##"<v:shapetype o:spt="32" id="DiagramLine">{definition}</v:shapetype>
                <v:shape style="width:62pt;height:1pt" strokecolor="#0099bb" type="#DiagramLine">{override_stroke}</v:shape>"##
            );
            verify_cap(read_body(&vml_paragraph(&markup)), expected);
        }
    }
}

#[test]
fn bookmark_end_name_and_id_trim() {
    let start = r#"<w:bookmarkStart w:name="first_target" w:id=" 19 "/>"#;
    let ends = r#"<w:bookmarkEnd w:id="19"/><w:bookmarkEnd w:name="uncoupled_target" w:id="801"/>"#;
    let doc = read_body(&paragraph(&(start.to_owned() + &words("Summary") + ends)));
    let matches = doc.body[0]
        .as_para()
        .unwrap()
        .objects
        .iter()
        .filter_map(|o| match o {
            InlineObject::BookmarkStart { name } => Some((true, name.as_str())),
            InlineObject::BookmarkEnd { name } => Some((false, name.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(matches, [(true, "first_target"), (false, "first_target"), (false, "uncoupled_target")]);
}

fn rotated_picture(rotation: u32, effects: Option<[u32; 4]>, inline: bool) -> Document {
    let size = (1524000, 762000);
    let (width, height) = size;
    let angle = rotation * 60_000;
    let payload = format!(
        r#"<pic:pic><pic:blipFill><a:blip r:embed="image"/></pic:blipFill>
        <pic:spPr><a:xfrm rot="{angle}"><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/></a:xfrm></pic:spPr></pic:pic>"#
    );
    let mut drawing = inline_drawing("Rotation sample", 4, size, PICTURE_NS, &payload, None);
    if let Some([l, t, r, b]) = effects {
        drawing = drawing.replace("<wp:docPr", &format!(r#"<wp:effectExtent l="{l}" t="{t}" r="{r}" b="{b}"/><wp:docPr"#));
    }
    if !inline {
        drawing = drawing.replace("wp:inline", "wp:anchor");
    }
    let bytes = docx(&paragraph(&run(&drawing)), &[("image", "image", "media/tile.png")], &[("word/media/tile.png", "Opaque image fixture")]);
    open_fixture(&bytes)
}

#[test]
fn zero_effects_stay_zero_rotated() {
    for angle in [0, 90, 180, 270] {
        for effects in [None, Some([0; 4])] {
            let doc = rotated_picture(angle, effects, true);
            let (w, h, props) = doc.body[0].as_para().unwrap().objects[0].frame().unwrap();
            assert_eq!((props.rot, props.effect), (angle as f32, [0.0; 4]));
            let (dx, dy) = props.spin_pad(w, h);
            let expected = if angle % 180 == 0 { [w, h] } else { [h, w] };
            let padded = [w + 2.0 * dx, h + 2.0 * dy];
            for (found, target) in padded.into_iter().zip(expected) {
                assert!((found - target).abs() < 0.001, "rotation {angle}, got {padded:?}");
            }
        }
    }
}

#[test]
fn bare_turns_are_kept_through_a_save() {
    let is_bare = |doc: &Document| doc.body[0].as_para().unwrap().objects[0].frame().unwrap().2.bare_turn;
    let top_effect = |data: &[u8]| attr_values(&super::border_lines::part(data, MAIN_PART), "wp:effectExtent", "t");
    for marker in [None, Some([0; 4])] {
        let doc = rotated_picture(45, marker, true);
        assert!(is_bare(&doc));
        let serialized = save(&doc);
        assert_eq!(top_effect(&serialized), ["0"]);
        assert!(is_bare(&open_fixture(&serialized)));
    }
    let room = Some([46210, 427210, 46210, 427210]);
    for imported in [rotated_picture(45, room, true), rotated_picture(45, None, false)] {
        assert!(!is_bare(&imported));
    }

    let mut changed = rotated_picture(45, None, true);
    let edit = first_object(&mut changed).float_mut().unwrap();
    edit.set_spin(skaf_docs_geom::Spin::new(30.0, false, false));
    assert!(!edit.bare_turn);

    for floating in [false, true] {
        let mut changed = rotated_picture(45, None, true);
        let effect = first_object(&mut changed).float_mut().unwrap();
        if floating {
            effect.wrap = Wrap::Square;
        } else {
            effect.effect = [2.0; 4];
        }
        assert!(!effect.is_bare_turn());
        let serialized = save(&changed);
        assert_ne!(top_effect(&serialized), ["0"]);
        if floating {
            assert!(!is_bare(&open_fixture(&serialized)));
        }
    }
}

const M_NS: &str = r#"xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math""#;

fn math_block(linear: &str, display: bool) -> String {
    let declaration = if display { "" } else { M_NS };
    let equation = format!("<m:oMath {declaration}><m:r><m:t>{linear}</m:t></m:r></m:oMath>");
    if display { format!("<m:oMathPara {M_NS}>{equation}</m:oMathPara>") } else { equation }
}

fn equation_values(p: &Paragraph) -> Vec<(&str, bool)> {
    p.objects
        .iter()
        .filter_map(|o| if let InlineObject::Equation { linear, display, .. } = o { Some((linear.as_str(), *display)) } else { None })
        .collect()
}

#[test]
fn body_level_equation_is_kept() {
    let source = [basic_paragraph("Derivation"), math_block("x=y", true), math_block("z", false), basic_paragraph("Results")].concat();
    let doc = read_body(&source);
    let equations = paras(&doc);
    assert_eq!(equations.len(), 4);
    assert_eq!(equation_values(equations[1]), [("x=y", true)]);
    assert_eq!(equation_values(equations[2]), [("z", false)]);
}

#[test]
fn equation_in_alternate_content_is_read() {
    let choice = format!(
        r#"<mc:AlternateContent {M_NS}><mc:Choice Requires="m">{}</mc:Choice>
        <mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#,
        math_block("t+2", false),
        words("[preview]")
    );
    let doc = read_body(&paragraph(&choice));
    let p = doc.body[0].as_para().unwrap();
    assert_eq!(equation_values(p), [("t+2", false)]);
    assert!(!p.plain_text().contains("[preview]"));
}

#[test]
fn a_shape_fill_keeps_its_transparency() {
    let opacity = 42_025u32;
    let paint = format!(
        r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="EEFFFF"><a:alpha val="{opacity}"/></a:srgbClr></a:solidFill>"#,
    );
    let sample = anchored_wsp("Overlay", 1270000, 635000, &paint, "", "<wps:cNvSpPr/>");
    let doc = read_body(&paragraph(&sample));
    let expected = Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity {
        color: Rgb(238, 255, 255),
        transparency: 100.0 - (opacity as f32 / 100_000.0) * 100.0,
    }));
    let check = |doc: &Document| {
        let InlineObject::Shape { fill, .. } = &doc.body[0].as_para().unwrap().objects[0] else { panic!("expected shape") };
        assert_eq!(*fill, expected);
    };
    check(&doc);
    let serialized = save(&doc);
    let body = super::border_lines::part(&serialized, MAIN_PART);
    assert_eq!(attr_values(&body, "a:alpha", "val"), [opacity.to_string()]);
    check(&open_fixture(&serialized));
}

fn gradient_paint(flags: &str, stops: &str, geometry: &str) -> String {
    format!("<a:gradFill {flags}><a:gsLst>{stops}</a:gsLst>{geometry}</a:gradFill>")
}

fn gradient_stop(offset: u32, pigment: &str) -> String {
    format!(r#"<a:gs pos="{offset}">{pigment}</a:gs>"#)
}

fn explicit_color(value: &str, alpha: Option<u32>) -> String {
    let opacity = alpha.map(|amount| format!(r#"<a:alpha val="{amount}"/>"#)).unwrap_or_default();
    format!(r#"<a:srgbClr val="{value}">{opacity}</a:srgbClr>"#)
}

fn gradient_linear(angle: u32, scaled: bool) -> String {
    format!(r#"<a:lin ang="{angle}" scaled="{}"/>"#, u8::from(scaled))
}

fn accent_gradient_reference(number: u32) -> String {
    let tint = explicit_color("4080C0", None);
    format!(
        r#"<wps:style><a:lnRef idx="0">{tint}</a:lnRef><a:fillRef idx="{number}">{tint}</a:fillRef>
        <a:effectRef idx="0">{tint}</a:effectRef><a:fontRef idx="minor"/></wps:style>"#
    )
}

#[test]
fn shape_gradients_and_transparency_are_read_and_survive_saving() {
    use skaf_docs_model::fill::{Gradient, GradientFlip, GradientKind, PathShape};
    use skaf_docs_model::wordart::GradStop;

    let simple = |stops: &[(u32, &str, Option<u32>)]| {
        stops.iter().map(|&(at, color, alpha)| gradient_stop(at, &explicit_color(color, alpha))).collect::<String>()
    };
    let gray = simple(&[(0, "FFFFFF", None), (100_000, "000000", None)]);
    let spectrum = simple(&[(0, "FF0000", None), (50_000, "00FF00", None), (100_000, "0000FF", None)]);
    let fading = simple(&[(0, "FF0000", None), (100_000, "0000FF", Some(40_000))]);
    let radial = r#"<a:path path="circle"><a:fillToRect l="50000" t="50000" r="50000" b="50000"/></a:path>"#;
    let patterned =
        r#"<a:path path="rect"><a:fillToRect l="100000" t="100000" r="0" b="0"/></a:path><a:tileRect l="-100000" t="-100000" r="0" b="0"/>"#;
    let rotated = r#"rotWithShape="1""#;
    let body = [
        (format!("<a:solidFill>{}</a:solidFill>", explicit_color("FFFFFF", Some(30_000))), String::new()),
        (gradient_paint(rotated, &fading, &gradient_linear(5_400_000, true)), String::new()),
        (gradient_paint("", &spectrum, &gradient_linear(2_700_000, false)), String::new()),
        (gradient_paint(rotated, &gray, radial), String::new()),
        (gradient_paint(r#"flip="xy" rotWithShape="0""#, &gray, patterned), String::new()),
        (String::new(), accent_gradient_reference(3)),
        (String::new(), accent_gradient_reference(1003)),
        (format!(r#"<a:noFill/><a:ln w="12700">{}</a:ln>"#, gradient_paint("", &spectrum, &gradient_linear(0, false))), String::new()),
    ]
    .into_iter()
    .enumerate()
    .map(|(id, (paint, style))| {
        anchored_wsp(&format!("Gradient swatch {id}"), 914400, 914400, &(preset_geometry("rect", "") + &paint), &style, "<wps:cNvSpPr/>")
    })
    .collect::<String>();
    let normal = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#.repeat(2);
    let placeholder = gradient_stop(0, r#"<a:schemeClr val="phClr"/>"#);
    let darkened = gradient_stop(100_000, r#"<a:schemeClr val="phClr"><a:shade val="50000"/></a:schemeClr>"#);
    let black = gradient_stop(100_000, &explicit_color("000000", None));
    let foreground = gradient_paint(rotated, &(placeholder.clone() + &darkened), &gradient_linear(5_400_000, false));
    let background = gradient_paint(rotated, &(placeholder + &black), radial);
    let theme = format!(
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Paint swatches">
        <a:themeElements><a:fmtScheme name="Gradients"><a:fillStyleLst>{normal}{foreground}</a:fillStyleLst>
        <a:bgFillStyleLst>{normal}{background}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#
    );

    let tile = |id, source| {
        format!(
            r#"<wps:wsp><wps:cNvPr id="{id}" name="Child {id}"/><wps:cNvSpPr/>
        <wps:spPr>{}{}{source}</wps:spPr><wps:bodyPr/></wps:wsp>"#,
            member_transform("a", 0, (914400, 914400)),
            preset_geometry("rect", "")
        )
    };
    let group_stops = simple(&[(0, "223344", None), (100_000, "556677", None)]);
    let group_fill = gradient_paint("", &group_stops, &gradient_linear(0, false));
    let layout = group_layout((0, 914400, 914400), (914400, 914400));
    let linked = tile(10, "<a:grpFill/>");
    let local = tile(11, r#"<a:solidFill><a:srgbClr val="00FF00"/></a:solidFill>"#);
    let nested = tile(12, "<a:grpFill/>");
    let styled = layout.replace("</wpg:grpSpPr>", &format!("{group_fill}</wpg:grpSpPr>"));
    let group = format!("<wpg:wgp>{styled}{linked}{local}<wpg:grpSp>{layout}{nested}</wpg:grpSp></wpg:wgp>");
    let drawing = run(&inline_drawing("Grouped swatches", 8, (914400, 914400), GROUP_URI, &group, None));
    let vml = vml_run(
        r##"<v:rect style="width:75pt;height:75pt" stroked="f" fillcolor="#ff0000"><v:fill type="gradient" color2="#0000ff" opacity="0.5"/></v:rect>"##,
    );
    let packages =
        docx(&paragraph(&(body + &drawing + &vml)), &[("colorTheme", "theme", "theme/swatches.xml")], &[("word/theme/swatches.xml", &theme)]);

    let rgb = (Rgb(255, 0, 0), Rgb(0, 255, 0), Rgb(0, 0, 255));
    let (white, black) = (Rgb::WHITE, Rgb::BLACK);
    let paint = |stops: &[(f32, Rgb, f32)], kind, rotation| {
        Fill::Gradient(Arc::new(Gradient {
            stops: stops.iter().map(|&(pos, color, transparency)| GradStop { pos, ink: From::from((color, transparency)) }).collect(),
            kind,
            tile: None,
            rot_with_shape: rotation,
            flip: GradientFlip::None,
        }))
    };
    let linear = |angle, scaled| GradientKind::Linear { angle, scaled };
    let circle = GradientKind::Path { shape: PathShape::Circle, focus: [50.0; 4] };
    let rgb_stops = [(0.0, rgb.0, 0.0), (50.0, rgb.1, 0.0), (100.0, rgb.2, 0.0)];
    let gray_stops = [(0.0, white, 0.0), (100.0, black, 0.0)];
    let ph = Rgb(64, 128, 192);
    let corner = Fill::Gradient(Arc::new(Gradient {
        stops: [GradStop { pos: 0.0, ink: From::from((white, 0.0)) }, GradStop { pos: 100.0, ink: From::from((black, 0.0)) }].into(),
        kind: GradientKind::Path { shape: PathShape::Rect, focus: [100.0, 100.0, 0.0, 0.0] },
        tile: Some([-100.0, -100.0, 0.0, 0.0]),
        rot_with_shape: false,
        flip: GradientFlip::Xy,
    }));
    let expected = [
        Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: white, transparency: 70.0 })),
        Some(paint(&[(0.0, rgb.0, 0.0), (100.0, rgb.2, 60.0)], linear(90.0, true), true)),
        Some(paint(&rgb_stops, linear(45.0, false), false)),
        Some(paint(&gray_stops, circle, true)),
        Some(corner),
        Some(paint(&[(0.0, ph, 0.0), (100.0, Rgb(44, 92, 140), 0.0)], linear(90.0, false), true)),
        Some(paint(&[(0.0, ph, 0.0), (100.0, black, 0.0)], circle, true)),
        None,
    ];
    let outline_expected = paint(&rgb_stops, linear(0.0, false), false);
    let group_expected = paint(&[(0.0, Rgb(34, 51, 68), 0.0), (100.0, Rgb(85, 102, 119), 0.0)], linear(0.0, false), false);
    let legacy_expected = paint(&[(0.0, rgb.0, 50.0), (100.0, rgb.2, 0.0)], linear(90.0, false), true);

    each_generation(open_fixture(&packages), 1, |_, doc| {
        let objects = &doc.body[0].as_para().unwrap().objects;
        assert_eq!(objects.len(), 10);
        for (i, (object, fill)) in objects.iter().zip(&expected).enumerate() {
            let InlineObject::Shape { fill: actual, .. } = object else { panic!("expected swatch {i}") };
            assert_eq!(actual, fill, "swatch {i}");
        }
        let InlineObject::Shape { extra, stroke, .. } = &objects[7] else { panic!("gradient outline") };
        assert_eq!((*stroke, extra.outline_fill.as_ref()), (Some(rgb.1), Some(&outline_expected)));
        let InlineObject::Group { children, .. } = &objects[8] else { panic!("group of swatches") };
        let actual: Vec<_> = children
            .iter()
            .map(|child| match &child.obj {
                InlineObject::Shape { fill, .. } => fill.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(actual, [Some(group_expected.clone()), Some(Fill::solid(rgb.1)), Some(group_expected.clone())]);
        let InlineObject::Shape { fill, .. } = &objects[9] else { panic!("legacy swatch") };
        assert_eq!(fill.as_ref(), Some(&legacy_expected));
    });
}

fn saved_styles(doc: &Document) -> skaf_docs_xml::El {
    let xml = super::border_lines::part(&save(doc), "word/styles.xml");
    skaf_docs_xml::parse(xml.as_bytes()).expect("valid styles XML")
}

fn saved_style<'a>(styles: &'a skaf_docs_xml::El, name: &str) -> &'a skaf_docs_xml::El {
    styles.children("w:style").find(|entry| entry.attr("w:styleId") == Some(name)).unwrap_or_else(|| panic!("{name} style is missing"))
}

fn written_band_sizes(style: &skaf_docs_xml::El) -> Vec<(&str, u32)> {
    style
        .children("w:tblPr")
        .flat_map(|props| props.elements())
        .filter_map(|el| {
            matches!(el.name.as_str(), "w:tblStyleRowBandSize" | "w:tblStyleColBandSize")
                .then(|| (el.name.as_str(), el.attr_u32("w:val").expect("band size")))
        })
        .collect()
}

#[test]
fn table_style_band_sizes_read_as_word_reads_them() {
    let default_base = style_definition("table", "TableNormal", "Normal Table", r#" w:default="1""#, "");
    let shading = r#"<w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:fill="D2F1CD" w:color="auto" w:val="clear"/></w:tcPr></w:tblStylePr>"#;
    let row = "w:tblStyleRowBandSize";
    let column = "w:tblStyleColBandSize";
    let rules = [
        ("Unstated", "TableNormal", vec![], (None, None)),
        ("Alternating", "TableNormal", vec![(row, 1), (column, 1)], (Some(1), Some(1))),
        ("NoRows", "Alternating", vec![(row, 0)], (Some(0), Some(1))),
        ("Inherited", "Alternating", vec![], (Some(1), Some(1))),
    ];
    let declarations = rules
        .iter()
        .map(|(name, base, widths, _)| {
            let properties = if widths.is_empty() {
                String::new()
            } else {
                let band_size = widths.iter().map(|(wire, size)| format!(r#"<{wire} w:val="{size}"/>"#)).collect::<String>();
                format!("<w:tblPr>{band_size}</w:tblPr>")
            };
            table_style(name, &format!(r#"<w:basedOn w:val="{base}"/>{properties}{shading}"#))
        })
        .collect::<String>();
    let doc = with_styles("<w:p/>", &(default_base + &declarations));
    let xml = saved_styles(&doc);
    for (name, _, original, resolved) in rules {
        let table = doc.styles.table_style(name).expect("resolved table style");
        assert_eq!((table.parts.band_size, table.parts.col_band_size), resolved, "{name}");
        assert_eq!(written_band_sizes(saved_style(&xml, name)), original, "{name}");
    }
}

#[test]
fn our_banded_table_styles_write_their_band_sizes() {
    let style = "GridTable4AccentBlue";
    let new = Document::new();
    let xml = saved_styles(&new);
    let written = saved_style(&xml, style);
    assert_eq!(written_band_sizes(written), [("w:tblStyleRowBandSize", 1), ("w:tblStyleColBandSize", 1)]);
    let reopened = open_fixture(&save(&new));
    assert_eq!(reopened.styles.table_style(style).unwrap().parts.band_size, Some(1));
}

#[test]
fn builtin_styles_write_bcs_and_ics_with_b_and_i() {
    let xml = saved_styles(&Document::new());
    let styled = saved_style(&xml, "GridTable4AccentBlue");
    for (kind, color) in [("firstRow", Some("FFFFFF")), ("firstCol", None)] {
        let group = styled.children("w:tblStylePr").find(|entry| entry.attr("w:type") == Some(kind)).expect("conditional table style");
        let letters = group.child("w:rPr").expect("run properties");
        assert!(letters.child("w:b").is_some() && letters.child("w:bCs").is_some(), "{kind}");
        assert_eq!(letters.child("w:color").and_then(|node| node.attr("w:val")), color);
    }
    for props in xml.descendants().filter(|node| node.is("w:rPr")) {
        for (base, script) in [("w:b", "w:bCs"), ("w:i", "w:iCs")] {
            let enabled = |name| props.child(name).is_some_and(|flag| flag.flag("w:val", true));
            assert_eq!(enabled(base), enabled(script), "{props:?}");
        }
    }
}

fn vml_paragraph(markup: &str) -> String {
    paragraph(&run(&format!("<w:pict>{markup}</w:pict>")))
}

#[test]
fn vml_shape_wrap_side_and_anchor_case_insensitivity() {
    let rect = r#"<v:rect stroked="t" filled="False"
        style="position:absolute;width:84pt;height:42pt;mso-position-horizontal-relative:Page;mso-position-vertical-relative:Margin">
        <legacy:wrap xmlns:legacy="urn:schemas-microsoft-com:office:word" type="Square" side="left"/>
        </v:rect>"#;
    let doc = read_body(&vml_paragraph(rect));
    let InlineObject::Shape { fill, float, .. } = &doc.body[0].as_para().unwrap().objects[0] else { panic!("expected shape") };
    assert_eq!(*fill, None);
    assert_eq!((float.wrap, float.wrap_text), (Wrap::Square, skaf_docs_model::para::WrapText::Left));
    assert_eq!((float.h_rel, float.v_rel), (Anchor::Page, Anchor::Margin));
}

#[test]
fn vml_textbox_style_anchor_and_fit() {
    let text = basic_paragraph("Margin label");
    let rect = format!(
        r#"<v:rect style="width:180pt;height:72pt">
        <v:textbox style="v-text-anchor:Middle;mso-fit-shape-to-text:True"><w:txbxContent>{text}</w:txbxContent></v:textbox>
        </v:rect>"#
    );
    let doc = read_body(&vml_paragraph(&rect));
    let InlineObject::Shape { story: Some(id), .. } = doc.body[0].as_para().unwrap().objects[0] else { panic!("textbox story missing") };
    let frame = &doc.parts[&id].body;
    assert_eq!((frame.anchor, frame.auto_fit), (skaf_docs_model::props::VAlign::Center, true));
}

#[test]
fn drop_cap_frame_keeps_other_fonts() {
    let signal = r#"<w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>"#;
    let face = |name, text| formatted_run(&format!(r#"<w:rFonts w:hAnsi="{name}" w:ascii="{name}"/>"#), text);
    let cap = paragraph(&(signal.to_owned() + &face("Liberation Mono", "A") + &face("Liberation Sans", "n")));
    let doc = read_body(&(cap + &paragraph(&face("Liberation Serif", " excerpt"))));
    let paragraphs = paras(&doc);
    let [p] = paragraphs.as_slice() else { panic!("drop cap must merge into normal text") };
    assert_eq!(p.props.drop_cap_font.as_deref(), Some("Liberation Mono"));
    let first_two = [0, 1].map(|byte| p.props_of_char(byte).font.as_deref());
    assert_eq!(first_two, [Some("Liberation Serif"), Some("Liberation Sans")]);
}

#[test]
fn vml_horizontal_rules_are_read_and_kept() {
    use skaf_docs_model::connector::HorizontalRule;
    let hr = |props: &str, style: &str, content: &str| vml_paragraph(&format!(r#"<v:rect {props} style="{style}">{content}</v:rect>"#));
    let extract = |doc: &Document| {
        doc.body
            .iter()
            .filter_map(|block| block.as_para())
            .filter_map(|p| match p.objects.first() {
                Some(InlineObject::Shape { extra, w, .. }) => Some((extra.hr, *w)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let pattern = [
        (
            r#"o:hr="t" o:hrstd="t" o:hralign="center""#,
            "width:0;height:1pt",
            (Some(HorizontalRule { pct: 100.0, align: Align::Center, standard: true }), 0.0),
        ),
        (
            r#"o:hr="t" o:hralign="right" o:hrpct="630""#,
            "width:0;height:2pt",
            (Some(HorizontalRule { pct: 63.0, align: Align::Right, standard: false }), 0.0),
        ),
        (
            r#"o:hr="t" o:hralign="center" o:hrpct="0""#,
            "width:90pt;height:3pt",
            (Some(HorizontalRule { pct: 0.0, align: Align::Center, standard: false }), 90.0),
        ),
        ("", "width:80pt;height:4pt", (None, 80.0)),
    ];
    let sequence = pattern.map(|(props, style, _)| hr(props, style, "")).concat();
    let expected = pattern.map(|(_, _, shape)| shape);
    each_generation(read_body(&sequence), 1, |generation, doc| {
        let imported = extract(doc);
        if generation == 0 {
            assert_eq!(imported, expected);
        } else {
            assert_eq!(imported[..3], expected[..3]);
        }
    });

    let spun = hr(r#"o:hr="t" o:hrpct="560""#, "width:0;height:2pt;rotation:35;flip:x y", "");
    each_generation(read_body(&spun), 1, |_, doc| {
        let (_, _, frame) = doc.body[0].as_para().unwrap().objects[0].frame().expect("rule frame");
        assert_eq!(frame.spin(), skaf_docs_geom::Spin::new(35.0, true, true));
    });

    let wash = hr(r##"o:hr="t" fillcolor="#114488""##, "width:0;height:2pt", r#"<v:fill opacity="0.25"/>"#);
    each_generation(read_body(&wash), 1, |_, doc| {
        let obj = &doc.body[0].as_para().unwrap().objects[0];
        let InlineObject::Shape { fill: Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency })), .. } = obj else {
            panic!("rule fill: {obj:?}")
        };
        assert_eq!(*color, Rgb(17, 68, 136));
        assert!((transparency - 75.0).abs() < 0.01, "{transparency}");
    });

    let styled = ["position:absolute;margin-left:10pt;margin-top:20pt;width:90pt;height:2pt", "visibility:hidden;width:0;height:2pt"]
        .map(|style| hr(r#"o:hr="t" o:hralign="center""#, style, ""))
        .concat();
    let overrides: Vec<_> = extract(&read_body(&styled)).into_iter().map(|(rule, _)| rule).collect();
    assert_eq!(overrides, [None, None]);
}

#[test]
fn hide_spelling_and_grammar_errors_survive_a_save() {
    let tags = ["w:hideSpellingErrors", "w:hideGrammaticalErrors"];
    let input = tags.map(|tag| format!("<{tag}/>")).concat();
    for (source, present) in [("", false), (input.as_str(), true)] {
        let opened = with_settings(Some(source));
        let mut bytes = save(&opened);
        for _ in 0..2 {
            let xml = super::border_lines::part(&bytes, SETTINGS_PART);
            let root = skaf_docs_xml::parse(xml.as_bytes()).expect("settings part");
            for tag in tags {
                assert_eq!(root.child(tag).is_some(), present, "{tag}");
            }
            bytes = save(&open_fixture(&bytes));
        }
    }
}
