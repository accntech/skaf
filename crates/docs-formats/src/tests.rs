//! Exercise format conversion with valid documents, broken inputs and generated cases.

use std::sync::Arc;

use skaf_docs_model::para::InlineObject;
use skaf_docs_model::{Align, Block, CharProps, Document, Paragraph, Table, para_block};

use crate::model::{self, FBlock, Kind};
use crate::{export, import};

#[test]
fn exported_generators_identify_skaf_docs_and_leave_authored_text_alone() {
    let doc = Document::from_text("Written by the author");
    let rtf = crate::rtf::export(&doc).unwrap();
    assert!(rtf.contains(r"{\*\generator Skaf Docs;}"));
    let tex = crate::latex::export(&doc).unwrap();
    assert_eq!(tex.lines().next(), Some("% Written by Skaf Docs"));
    assert!(tex.contains("Written by the author"));
    for ext in ["odt", "ott", "fodt"] {
        let data = export(ext, &doc).unwrap().unwrap();
        let metadata = if ext == "fodt" {
            String::from_utf8(data.clone()).unwrap()
        } else {
            let mime = if ext == "odt" { crate::odt::TEXT_MIME } else { crate::odt::TEMPLATE_MIME };
            assert_eq!(skaf_docs_archive::stored_mimetype(&data), Some(mime.as_bytes()));
            let mut zip = skaf_docs_archive::Archive::open(&data, skaf_docs_archive::Limits::new(1000, 1 << 20)).unwrap();
            String::from_utf8(zip.read("meta.xml", 1 << 20).unwrap().unwrap()).unwrap()
        };
        assert!(metadata.contains("<meta:generator>Skaf Docs</meta:generator>"), "{ext}");
        let back = import(ext, &data).unwrap().unwrap();
        assert!(back.plain_text(skaf_docs_model::StoryRef::Body).contains("Written by the author"));
    }
}

mod annotations;
mod conversions;
mod limits;

use skaf_docs_model::{ListKind, props::NumRef};

fn png() -> Vec<u8> {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    let pixels = image::RgbaImage::from_fn(8, 4, |x, y| image::Rgba([(x * 31) as u8, (y * 60) as u8, 210, 255]));
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded).write_image(pixels.as_raw(), pixels.width(), pixels.height(), ExtendedColorType::Rgba8).unwrap();
    encoded
}

fn words(s: &str) -> Paragraph {
    Paragraph::with_text(s, CharProps::default())
}

fn item(label: &str, num: u32, level: u8) -> Arc<Block> {
    let mut p = words(label).styled("ListParagraph");
    p.props.numbering = Some(NumRef::new(num, level));
    para_block(p)
}

fn bullets_then_numbers() -> Document {
    let mut doc = Document::new();
    let styles = Arc::make_mut(&mut doc.numbering);
    let dots = styles.add_list(ListKind::Bullet);
    let sequence = styles.add_list(ListKind::Numbered);
    doc.body = [("dot", dots), ("num", sequence)]
        .into_iter()
        .flat_map(|(prefix, list)| ["one", "two"].map(|suffix| item(&format!("{prefix} {suffix}"), list, 0)))
        .collect();
    doc
}

const TARGET: &str = "https://example.com/x";
const SENTENCE: &str = "Plain bold and italic then a link.";
fn mixed_run() -> Arc<Block> {
    let mut p = Paragraph::new();
    let bold = CharProps { bold: Some(true), ..CharProps::default() };
    let italic = CharProps { italic: Some(true), ..CharProps::default() };
    let link = CharProps { link: Some(TARGET.into()), ..CharProps::default() };
    let plain = CharProps::default();
    for (part, format) in
        [("Plain ", &plain), ("bold", &bold), (" and ", &plain), ("italic", &italic), (" then ", &plain), ("a link", &link), (".", &plain)]
    {
        p.insert_text(p.len(), part, format).unwrap();
    }
    assert_eq!(p.text.as_str(), SENTENCE);
    para_block(p)
}

fn sample() -> Document {
    let mut sample = Document::new();
    sample.core.title = String::from("Sample Title");
    sample.core.creator = String::from("Ada Writer");
    let lists = Arc::make_mut(&mut sample.numbering);
    let dots = lists.add_list(ListKind::Bullet);
    let steps = lists.add_list(ListKind::Numbered);

    let mut grid = Table::new(2, 2, 400.);
    for (row, labels) in grid.rows.iter_mut().zip([["Name", "Value"], ["alpha", "42"]]) {
        for (cell, value) in row.cells.iter_mut().zip(labels) {
            cell.blocks = vec![para_block(words(value))];
        }
    }
    let mut middle = words("Centered text");
    middle.props.align = Some(Align::Center);
    let mut caption = words("Picture: ");
    let thumbnail = InlineObject::Image {
        alt: String::from("tiny"),
        media: sample.add_media(png(), "png"),
        w: 60.,
        h: 30.,
        fx: Default::default(),
        ole: None,
        float: Default::default(),
        crop: Default::default(),
    };
    caption.insert_object(caption.len(), thumbnail, &CharProps::default()).unwrap();
    sample.body = vec![
        para_block(words("Main Heading").styled("Heading1")),
        mixed_run(),
        para_block(words("Second Level").styled("Heading2")),
        item("first bullet", dots, 0),
        item("second bullet", dots, 0),
        item("nested bullet", dots, 1),
        para_block(words("Between lists")),
        item("step one", steps, 0),
        item("step two", steps, 0),
        Arc::new(Block::Grid(grid)),
        para_block(words("A wise quote").styled("Quote")),
        para_block(middle),
        para_block(caption),
        para_block(words("The end")),
    ];
    sample
}

fn flat(doc: &Document) -> Vec<FBlock> {
    let shared = skaf_docs_docx::to_shared_model(doc).expect("fixture has a shared representation");
    model::from_doc(&shared).blocks
}

fn paragraphs(blocks: &[FBlock]) -> impl Iterator<Item = &model::Para> {
    blocks.iter().filter_map(|block| match block {
        FBlock::Grid(_) => None,
        FBlock::Paragraph(p) => Some(p.as_ref()),
    })
}

fn texts(blocks: &[FBlock]) -> Vec<String> {
    let mut pending: Vec<_> = blocks.iter().rev().collect();
    let mut lines = Vec::new();
    while let Some(block) = pending.pop() {
        match block {
            FBlock::Grid(table) => pending.extend(table.rows.iter().flatten().flat_map(|cell| &cell.blocks).rev()),
            FBlock::Paragraph(p) => {
                let value = p.text();
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    lines.push(if trimmed.len() == value.len() { value } else { trimmed.to_owned() });
                }
            }
        }
    }
    lines
}

fn para_texts(doc: &Document) -> Vec<String> {
    texts(&flat(doc))
}

fn find_para<'a>(blocks: &'a [FBlock], needle: &str) -> Option<&'a model::Para> {
    paragraphs(blocks).find(|p| p.text().trim() == needle)
}

fn roundtrip(ext: &str, doc: &Document) -> (Vec<u8>, Document) {
    let encoded = export(ext, doc).expect("supported writer").unwrap_or_else(|e| panic!("writing {ext} failed: {e}"));
    let decoded = import(ext, &encoded).expect("supported reader").unwrap_or_else(|e| panic!("reading {ext} failed: {e}"));
    (encoded, decoded)
}

fn check_round_trip(ext: &str, rich: bool) {
    let source = sample();
    let (_, copy) = roundtrip(ext, &source);
    let blocks = flat(&copy);
    let lines = texts(&blocks);
    let original = para_texts(&source);
    for expected in original.iter().filter(|s| !s.starts_with("Picture:")) {
        let found = lines.iter().any(|line| if rich { line.ends_with(expected) } else { line.contains(expected) });
        assert!(found, "{ext} lost {expected:?}, read {lines:?}");
    }
    assert!(lines.iter().any(|line| line.contains(SENTENCE)));
    if !rich {
        return;
    }
    let lookup = |label: &str| find_para(&blocks, label).unwrap_or_else(|| panic!("{ext} missing {label}"));
    for (name, style) in [("A wise quote", Kind::Quote), ("Main Heading", Kind::Heading(1)), ("Second Level", Kind::Heading(2))] {
        assert_eq!(lookup(name).kind, style, "{ext} {name}");
    }
    if ext != "md" {
        assert_eq!(lookup("Centered text").align, Some(skaf_docs_reader_model::Align::Center));
    }
    for (name, depth, ordered) in [("first bullet", 0, false), ("nested bullet", 1, false), ("step one", 0, true)] {
        let list = lookup(name).list.expect("paragraph belongs to list");
        assert_eq!((list.level, list.ordered), (depth, ordered), "{ext} {name}");
    }
    assert!(lookup("Between lists").list.is_none());
    let runs = &lookup(SENTENCE).inlines;
    let fmt = |word: &str| {
        runs.iter()
            .find_map(|run| match run {
                model::Inline::Text(text, props) if text == word => Some(props),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {word} run in {ext}"))
    };
    assert_eq!((fmt("bold").bold, fmt("bold").italic), (true, false));
    assert_eq!((fmt("italic").bold, fmt("italic").italic), (false, true));
    assert_eq!(fmt("a link").link.as_deref(), Some(TARGET));
    let matrix: Vec<Vec<_>> = blocks
        .iter()
        .find_map(|block| match block {
            FBlock::Grid(grid) => Some(grid.rows.iter().map(|row| row.iter().map(model::Cell::text).collect()).collect()),
            _ => None,
        })
        .expect("a table");
    assert_eq!(matrix, [["Name", "Value"], ["alpha", "42"]], "{ext}");
}

#[test]
fn ordered_items_restart_after_an_unordered_list() {
    let source = bullets_then_numbers();
    for extension in ["rtf", "odt"] {
        let (_, read) = roundtrip(extension, &source);
        let flags: Vec<bool> = paragraphs(&flat(&read)).filter_map(|p| p.list.map(|list| list.ordered)).collect();
        assert_eq!(flags, [false, false, true, true], "{extension}");
    }
    let (md, _) = roundtrip("md", &source);
    let markdown = String::from_utf8(md).unwrap();
    for numbered in ["1. num one", "2. num two"] {
        assert!(markdown.contains(numbered));
    }
}

#[test]
fn list_text_cannot_open_a_markdown_block() {
    let mut doc = Document::new();
    let list = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Bullet);
    for raw in ["# Agenda", "1. Intro", "--", "---", "ordinary item", "## Read me"] {
        doc.body = vec![item(raw, list, 0)];
        let (_, read) = roundtrip("md", &doc);
        let blocks = flat(&read);
        let [FBlock::Paragraph(only)] = blocks.as_slice() else { panic!("split item {raw}") };
        assert_eq!(only.kind, Kind::Normal);
        assert_eq!(only.text(), raw);
        let expected = model::ListInfo { ordered: false, start: 1, level: 0, ..model::ListInfo::default() };
        assert_eq!(only.list, Some(expected));
    }
}

#[test]
fn markdown_preserves_run_and_block_semantics() {
    check_round_trip("md", true);
}

#[test]
fn code_fences_leave_a_margin_for_literal_delimiters() {
    for count in [3, 4, 19, 100] {
        let payload = "\u{60}".repeat(count);
        let source = format!("    {payload}\n");
        let indented = import("md", source.as_bytes()).unwrap().unwrap();
        let (wire, result) = roundtrip("md", &indented);
        let fence = "\u{60}".repeat(count + 1);
        assert!(String::from_utf8(wire).unwrap().contains(&fence));
        for document in [indented, result] {
            assert_eq!(document.plain_text(skaf_docs_model::StoryRef::Body).trim(), payload);
        }
    }
}

#[test]
fn html_embeds_the_sample_picture_and_title() {
    check_round_trip("html", true);
    let (markup, result) = roundtrip("html", &sample());
    assert!(String::from_utf8(markup).unwrap().contains("data:image/png;base64,"));
    assert_eq!(result.core.title, "Sample Title");
    assert_eq!(result.media.len(), 1);
}

fn phonetics(before: &str, base: &str, after: &str, props: CharProps) -> Document {
    let mut line = words(before);
    let guide = InlineObject::Ruby {
        base: base.to_string(),
        ruby: String::from("かんじ"),
        lang: Default::default(),
        base_size: 20.,
        size: 10.,
        raise: 20.,
        props: Box::default(),
        align: Default::default(),
    };
    line.insert_object(line.len(), guide, &props).unwrap();
    if !after.is_empty() {
        line.insert_text(line.len(), after, &CharProps::default()).unwrap();
    }
    let mut doc = Document::new();
    doc.body = vec![para_block(line)];
    doc
}

#[test]
fn phonetic_guides_are_objects_with_visible_base_text() {
    let doc = phonetics("Read ", "漢字", " aloud.", CharProps::default());
    let (data, result) = roundtrip("html", &doc);
    assert!(String::from_utf8(data).unwrap().contains("<ruby>漢字<rt>かんじ</rt></ruby>"));
    assert_eq!(result.plain_text(Default::default()), "Read 漢字 aloud.");
    let objects = &result.body[0].as_para().unwrap().objects;
    assert_eq!(objects.len(), 1);
    assert!(matches!(&objects[0],InlineObject::Ruby{base,ruby,..} if base=="漢字" && ruby=="かんじ"));
}

#[test]
fn a_bold_guide_keeps_its_initial_space() {
    let doc = phonetics("", " 漢字", "", CharProps { bold: Some(true), ..CharProps::default() });
    let (markup, _) = roundtrip("html", &doc);
    let html = String::from_utf8(markup).unwrap();
    assert!(html.contains("<strong><ruby>&nbsp;漢字<rt>かんじ</rt></ruby></strong>"));
}

#[test]
fn rtf_keeps_the_author_and_picture() {
    check_round_trip("rtf", true);
    let original = sample();
    let (_, read) = roundtrip("rtf", &original);
    assert_eq!(read.media.len(), 1);
    assert_eq!((read.core.creator, read.core.title), (original.core.creator, original.core.title));
}
