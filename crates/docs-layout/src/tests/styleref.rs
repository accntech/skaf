//! STYLEREF layout contract, including lookup, numbering, caching, and glyph order.

use crate::para::Glyph;
use crate::*;
use skaf_docs_model::numbering::Level;
use skaf_docs_model::para::InlineObject;
use skaf_docs_model::props::{CharProps, NumRef};
use skaf_docs_model::section::NumFormat;
use skaf_docs_model::{ListKind, PartKind, Pos, para_block};

const CHAPTER: &str = r#"STYLEREF "Heading 1""#;
const FIRST_LEVEL: &str = "Heading1";
const SECOND_LEVEL: &str = "Heading2";
const BODY: &str = "Normal";
type ParaSpec<'a> = (&'a str, &'a str);
type PageSpec<'a> = &'a [ParaSpec<'a>];

const BOOK: &[PageSpec<'static>] = &[
    &[(FIRST_LEVEL, "Beginnings"), (BODY, "Text of one.")],
    &[(FIRST_LEVEL, "Middles"), (BODY, "Text of two.")],
    &[(BODY, "More of two.")],
    &[(FIRST_LEVEL, "Endings"), (SECOND_LEVEL, "A section")],
];

fn test_document(pages: &[PageSpec<'_>], instructions: &[&str]) -> Document {
    crate::test_fonts();
    let mut para = pages.iter().flat_map(|page| page.iter().map(|(_, text)| *text));
    let mut text = para.next().unwrap_or_default().to_owned();
    for remaining in para {
        text.push('\n');
        text.push_str(remaining);
    }

    let mut document = Document::from_text(&text);
    let mut index = 0;
    for (page_number, page) in pages.iter().enumerate() {
        for (on_page, (style, _)) in page.iter().enumerate() {
            let props = &mut document.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props;
            props.style = Some((*style).to_owned());
            props.page_break_before = Some(page_number > 0 && on_page == 0);
            index += 1;
        }
    }

    let header = instructions
        .iter()
        .map(|instruction| {
            let mut paragraph = Paragraph::new();
            let field = InlineObject::Field {
                instr: (*instruction).to_owned(),
                result: "A cached field value".to_owned(),
                locked: false,
                dirty: false,
                code: false,
                form: String::new(),
            };
            paragraph.insert_object(0, field, &CharProps::default()).unwrap();
            para_block(paragraph)
        })
        .collect();
    document.last_section.headers.default = Some(document.add_part(PartKind::Header, header));
    document
}

fn visible(parts: &[Placed]) -> impl Iterator<Item = &str> {
    placed_paragraphs(parts).flat_map(|paragraph| paragraph.shown.iter().map(|(_, text, _)| text.as_str()))
}

fn placed_paragraphs(parts: &[Placed]) -> impl Iterator<Item = &ParaLayout> {
    parts.iter().filter_map(|part| match part {
        Placed::Lines { para, .. } => Some(para.as_ref()),
        _ => None,
    })
}

fn assert_header(layout: &DocLayout, page: usize, expected: &[&str]) {
    let fields: Vec<_> = visible(&layout.pages[page].header).collect();
    assert_eq!(fields, expected, "header on page {}", page + 1);
}

fn render(document: &Document) -> DocLayout {
    layout(document, &mut LayoutCache::new(), &LayoutOptions::default())
}

#[test]
fn lookup_follows_page_boundaries_and_switches() {
    type LookupCase<'a> = (&'a [PageSpec<'a>], &'a [&'a str], &'a [&'a [&'a str]]);
    let cases: &[LookupCase<'_>] = &[
        (
            BOOK,
            &[r#"STYLEREF "Heading 1" \* MERGEFORMAT"#, "STYLEREF 1", r"STYLEREF heading1 \l"],
            &[&["Beginnings"; 3], &["Middles"; 3], &["Middles"; 3], &["Endings"; 3]],
        ),
        (
            &[&[(SECOND_LEVEL, "First"), (SECOND_LEVEL, "Second"), (BODY, "Body")], &[(SECOND_LEVEL, "Third")]],
            &[r#"STYLEREF "Heading 2""#, r#"STYLEREF "Heading 2" \l"#],
            &[&["First", "Second"], &["Third", "Third"]],
        ),
        (
            &[&[(BODY, "Preface")], &[(FIRST_LEVEL, "Chapter")]],
            &[CHAPTER, r#"STYLEREF "Heading 1" \p"#],
            &[&["Chapter", "below"], &["Chapter", "below"]],
        ),
    ];
    for (pages, fields, expected) in cases {
        let actual = render(&test_document(pages, fields));
        assert_eq!(actual.pages.len(), expected.len(), "{fields:?}");
        for (index, values) in expected.iter().enumerate() {
            assert_header(&actual, index, values);
        }
    }
}

#[test]
fn unknown_or_unused_style_reports_an_error() {
    let doc = test_document(BOOK, &[r#"STYLEREF "No Such Style""#, r#"STYLEREF "Heading 3""#, "STYLEREF 12"]);
    assert_eq!(styleref::NO_TEXT, "Error: no paragraph in this style.");
    assert_header(&render(&doc), 0, &[styleref::NO_TEXT; 3]);
}

fn number_headings(doc: &mut Document, positions: &[(usize, u8)], overrides: Vec<(u8, Level)>, starts: Vec<(u8, u32)>) {
    let numbering = Arc::make_mut(&mut doc.numbering);
    let list = numbering.add_list(ListKind::Numbered);
    let instance = numbering.nums.iter_mut().find(|definition| definition.id == list).unwrap();
    instance.level_overrides = overrides;
    instance.start_overrides = starts;
    for &(index, level) in positions {
        doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.numbering = Some(NumRef::new(list, level));
    }
}

const BOOK_HEADINGS: &[(usize, u8)] = &[(0, 0), (2, 0), (5, 0), (6, 1)];

#[test]
fn resolves_character_style_and_numbered_headings() {
    let mut doc = test_document(BOOK, &["STYLEREF Strong", r#"STYLEREF "Heading 1" \n"#, r#"STYLEREF "Heading 2" \w"#, r#"STYLEREF "Heading 1" \s"#]);
    doc.format_range(&Pos::body(3, 8), &Pos::body(3, 11), &|props: &mut CharProps| props.style = Some("Strong".to_owned())).unwrap();
    number_headings(&mut doc, BOOK_HEADINGS, vec![], vec![]);
    let actual = render(&doc);
    assert_header(&actual, 1, &["two", "2", "3.a", "2"]);
    assert_header(&actual, 3, &["two", "3", "3.a", "3"]);
}

#[test]
fn field_numbering_keeps_zero_and_zero_padding() {
    let mut doc = test_document(
        &[&[(FIRST_LEVEL, "Chapter"), (SECOND_LEVEL, "Section")]],
        &[r#"STYLEREF "Heading 1" \n \t"#, r#"STYLEREF "Heading 2" \n \t"#, r#"STYLEREF "Heading 2" \w"#, r#"STYLEREF "Heading 2" \r"#],
    );
    number_headings(
        &mut doc,
        &[(0, 0), (1, 1)],
        vec![
            (0, Level { text: "Chapter%1.".to_owned(), ..Level::default() }),
            (1, Level { format: NumFormat::DecimalZero, text: "%2.".to_owned(), ..Level::default() }),
        ],
        vec![(0, 0)],
    );
    let actual = render(&doc);
    let labels: Vec<_> = placed_paragraphs(&actual.pages[0].items).filter_map(|p| p.label.as_ref().map(|label| label.text.as_str())).collect();
    assert_eq!(labels, ["Chapter0.", "01."]);
    assert_header(&actual, 0, &["0", "01", "0.01", "0.01"]);
}

#[test]
fn a_numberless_level_can_display_its_parent_number() {
    const FULL: &str = r#"STYLEREF "Heading 2" \w"#;
    const REL: &str = r#"STYLEREF "Heading 2" \r"#;
    const NUM: &str = r#"STYLEREF "Heading 2" \n \t"#;
    const CHAPT: &str = r#"STYLEREF "Heading 2" \s"#;
    for (label, instructions, expected) in [
        ("Note", &[FULL, REL][..], &["3.Note", "3.Note"][..]),
        ("Note", &[NUM][..], &[][..]),
        ("Note", &[CHAPT][..], &["1"][..]),
        ("%1", &[CHAPT][..], &["3"][..]),
        ("%1 Response", &[CHAPT, NUM][..], &["3", "3"][..]),
        ("Section%1", &[NUM][..], &["3"][..]),
        ("", &[FULL, REL][..], &["3", "3"][..]),
    ] {
        let mut doc = test_document(BOOK, instructions);
        number_headings(&mut doc, BOOK_HEADINGS, vec![(1, Level { format: NumFormat::None, text: label.into(), ..Level::default() })], vec![]);
        assert_header(&render(&doc), 3, expected);
    }
}

fn prefix(doc: &mut Document, index: usize, value: &str) {
    doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().insert_text(0, value, &CharProps::default()).unwrap();
}

#[test]
fn cached_headers_only_change_when_their_values_change() {
    let mut doc = test_document(BOOK, &[CHAPTER, r#"STYLEREF "Heading 1" \p"#]);
    let mut cache = LayoutCache::new();
    let options = LayoutOptions::default();
    let initial = layout(&doc, &mut cache, &options);
    assert_header(&initial, 1, &["Middles", "below"]);

    prefix(&mut doc, 1, "More ");
    let old_misses = cache.misses;
    let with_body_edit = layout(&doc, &mut cache, &options);
    assert_eq!(cache.misses - old_misses, 1, "the edited body paragraph");
    assert_header(&with_body_edit, 1, &["Middles", "below"]);

    prefix(&mut doc, 2, "The ");
    let with_heading_edit = layout(&doc, &mut cache, &options);
    for (page, expected) in [(0, ["Beginnings", "below"]), (1, ["The Middles", "below"]), (2, ["The Middles", "above"])] {
        assert_header(&with_heading_edit, page, &expected);
    }

    let mut plain = test_document(BOOK, &[CHAPTER]);
    let mut cache = LayoutCache::new();
    assert_header(&layout(&plain, &mut cache, &options), 1, &["Middles"]);
    prefix(&mut plain, 2, "The ");
    let result = layout(&plain, &mut cache, &options);
    assert_header(&result, 1, &["The Middles"]);
    assert_header(&result, 0, &["Beginnings"]);
}

#[test]
fn style_index_is_rebuilt_for_body_and_stylesheet_edits() {
    let mut doc = test_document(BOOK, &[CHAPTER]);
    let mut cache = LayoutCache::new();
    let options = LayoutOptions::default();
    let extract_headers =
        |result: DocLayout| result.pages.iter().map(|page| visible(&page.header).map(str::to_owned).collect::<Vec<_>>()).collect::<Vec<_>>();
    let first = extract_headers(layout(&doc, &mut cache, &options));
    let old_index = Arc::clone(&cache.styleref.as_ref().unwrap().2);
    let repeated = extract_headers(layout(&doc, &mut cache, &options));
    assert_eq!(repeated, first);
    assert!(Arc::ptr_eq(&old_index, &cache.styleref.as_ref().unwrap().2));

    let paragraph = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    paragraph.text = "Openings".to_owned();
    paragraph.runs = vec![skaf_docs_model::para::Run::new(paragraph.text.len(), CharProps::default())];
    let edited = layout(&doc, &mut cache, &options);
    assert_header(&edited, 0, &["Openings"]);
    let edited_index = Arc::clone(&cache.styleref.as_ref().unwrap().2);
    assert!(!Arc::ptr_eq(&old_index, &edited_index));

    let style = Arc::make_mut(&mut doc.styles).styles.iter_mut().find(|style| style.id == FIRST_LEVEL).unwrap();
    style.name = "Chapter Title".into();
    layout(&doc, &mut cache, &options);
    assert!(!Arc::ptr_eq(&edited_index, &cache.styleref.as_ref().unwrap().2));
}

#[test]
fn aliases_resolve_a_localized_heading_style() {
    for (id, fields, first, last) in [
        ("berschrift1", &["STYLEREF 1"][..], &["Beginnings"][..], &["Endings"][..]),
        ("Ttulo1", &[r#"STYLEREF "Título 1""#, CHAPTER][..], &["Beginnings"; 2][..], &["Endings"; 2][..]),
    ] {
        let pages: Vec<Vec<ParaSpec<'_>>> =
            BOOK.iter().map(|page| page.iter().map(|&(style, text)| (if style == FIRST_LEVEL { id } else { style }, text)).collect()).collect();
        let refs: Vec<_> = pages.iter().map(Vec::as_slice).collect();
        let mut doc = test_document(&refs, fields);
        let style = Arc::make_mut(&mut doc.styles).styles.iter_mut().find(|style| style.id == FIRST_LEVEL).unwrap();
        style.id = id.into();
        style.name = "heading 1".into();
        let actual = render(&doc);
        assert_header(&actual, 0, first);
        assert_header(&actual, 3, last);
    }
}

fn bidi_document(text: &str, field: &str, right_to_left: bool) -> Document {
    let mut doc = test_document(&[&[(FIRST_LEVEL, text)]], &[field]);
    let part = doc.last_section.headers.default.unwrap();
    doc.para_mut(StoryRef::part(part), &Path::top(0)).unwrap().props.bidi = Some(right_to_left);
    doc
}

fn field_glyphs(para: &ParaLayout, cluster_index: usize) -> &[Glyph] {
    let cluster = &para.clusters[cluster_index];
    &para.glyphs[cluster.g0 as usize..cluster.g1 as usize]
}

#[test]
fn header_field_follows_the_direction_of_its_text() {
    for (text, rtl_paragraph, rtl_text) in [("פרק א", false, true), ("Part one", true, false)] {
        let pages = if rtl_text { vec![(FIRST_LEVEL, text), (BODY, "Text.")] } else { vec![(FIRST_LEVEL, text)] };
        let mut doc = test_document(&[&pages], &[CHAPTER]);
        let header = doc.last_section.headers.default.unwrap();
        doc.para_mut(StoryRef::part(header), &Path::top(0)).unwrap().props.bidi = Some(rtl_paragraph);
        let output = render(&doc);
        let paragraph = placed_paragraphs(&output.pages[0].header).next().unwrap();
        let (cluster, value, spans) = &paragraph.shown[0];
        assert_eq!(value, text);
        let x_by_byte: std::collections::BTreeMap<_, _> =
            spans.iter().zip(field_glyphs(paragraph, *cluster)).rev().map(|(span, glyph)| (span.start, glyph.offset[0])).collect();
        let positions: Vec<_> = text.char_indices().map(|(start, _)| x_by_byte[&start]).collect();
        assert!(positions.iter().all(|x| x.is_finite()), "{text} {positions:?}");
        for pair in positions.windows(2) {
            assert!(if rtl_text { pair[0] > pair[1] } else { pair[0] < pair[1] }, "{text} {positions:?}");
        }
    }
}

fn paired_bracket(c: char) -> Option<char> {
    "(){}[]".find(c).and_then(|index| "(){}[]".as_bytes().get(index ^ 1)).copied().map(char::from)
}

fn drawn_field(output: &DocLayout) -> String {
    let paragraph = placed_paragraphs(&output.pages[0].header).next().unwrap();
    let (cluster, value, spans) = &paragraph.shown[0];
    let mut ordered: Vec<_> = field_glyphs(paragraph, *cluster).iter().zip(spans).collect();
    ordered.sort_by(|(left, _), (right, _)| left.offset[0].total_cmp(&right.offset[0]));
    ordered
        .into_iter()
        .map(|(glyph, span)| {
            let character = value[span.start..].chars().next().unwrap();
            let Some(opposite) = paired_bracket(character) else {
                return character;
            };
            let shown_as = |character: char| {
                let mut buffer = [0; 4];
                let text = character.encode_utf8(&mut buffer);
                paragraph
                    .styles
                    .iter()
                    .any(|style| skaf_docs_fonts::shape_run(&style.face, text, &[], |c| c, false).first().is_some_and(|g| g.gid == glyph.gid))
            };
            if shown_as(opposite) && !shown_as(character) { opposite } else { character }
        })
        .collect()
}

#[test]
fn brackets_mirror_with_their_own_bidirectional_run() {
    for (text, instruction, rtl, code_view, expected) in [
        ("Text.", "PAGE", true, true, "{ PAGE }"),
        ("(Chapter 1)", CHAPTER, true, false, "(Chapter 1)"),
        ("12", CHAPTER, true, false, "12"),
        ("Part 1 (פרק)", CHAPTER, false, false, "Part 1 (קרפ)"),
        ("פרק א", CHAPTER, false, false, "א קרפ"),
    ] {
        let doc = bidi_document(text, instruction, rtl);
        let result = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { field_codes: code_view, ..LayoutOptions::default() });
        assert_eq!(drawn_field(&result), expected, "{text}");
    }
}
