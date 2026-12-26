//! Measure layout work with counted operations so timing and machine load cannot hide a scaling regression.

use std::{hint::black_box, sync::Arc};

use super::SCALE;
use crate::{
    Block, CharProps, DocLayout, Document, HeightRule, InlineObject, LayoutCache, LayoutOptions, Page, ParaLayout, Paragraph, Path, Placed,
    SectionProps, SectionStart, StoryRef, display, layout, para, work,
};
use display::{DisplayOptions, Draw};
use skaf_docs_model::para::{Anchor, Float, NoteKind, Run, ShapeKind, Wrap};
use skaf_docs_model::props::{Rgb, TabAlign, TabStop, TextDirection, VAlign, VMerge};
use skaf_docs_model::section::HeaderSet;
use skaf_docs_model::{Comment, PartKind, Pos, Revision, RevisionKind, Table, para_block};

pub(crate) fn assert_linear_steps<T>(what: &str, n: usize, make: impl Fn(usize) -> T, f: impl Fn(&T)) {
    let steps = [n, SCALE * n].map(|size| {
        let fixture = make(size);
        work::count(|| f(&fixture))
    });
    let [baseline, scaled] = steps;
    assert!(baseline > 0, "{what} must report work");
    let maximum = (baseline * SCALE as u64 * 3) / 2;
    assert!(scaled <= maximum, "{what}, size increased {SCALE}x: work {baseline} -> {scaled}, maximum {maximum}");
}

fn render(doc: &Document, opts: &LayoutOptions) -> DocLayout {
    layout(doc, &mut LayoutCache::new(), opts)
}

fn layout_steps(name: &str, n: usize, make: impl Fn(usize) -> Document, opts: &LayoutOptions) {
    assert_linear_steps(name, n, make, |doc| {
        black_box(render(doc, opts));
    });
}

fn first_para(output: &DocLayout) -> &ParaLayout {
    let fragments = &output.index[&(StoryRef::Body, Path::top(0))];
    let &(page, item) = fragments.first().expect("fixture starts with a rendered paragraph");
    if let Placed::Lines { para, .. } = &output.pages[page].items[item] {
        para
    } else {
        panic!("the layout index must point at its paragraph fragment")
    }
}

#[test]
fn proofing_visits_each_deleted_or_visible_run_in_one_walk() {
    let chunks = |size| {
        let mut paragraph = Paragraph::with_text(&"a".repeat(size), CharProps::default());
        paragraph.runs = (0..size).map(|index| Run::new(1, CharProps { del: (index % 2 != 0).then_some(0), ..CharProps::default() })).collect();
        paragraph
    };
    assert_eq!(para::proof_text(&chunks(5)), "a\u{1}a\u{1}a");
    assert_linear_steps("proofing with alternate deleted runs", 50_000, chunks, |paragraph| {
        black_box(para::proof_text(paragraph));
    });
}

fn rtl_doc(text: &str) -> Document {
    let mut doc = Document::from_text(text);
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.bidi = Some(true);
    doc
}

fn hidden_rtl(size: usize) -> Document {
    let start = "سلام ";
    let text = format!("{start}{} world", "x".repeat(size));
    let mut doc = rtl_doc(&text);
    doc.format_range(&Pos::body(0, start.len()), &Pos::body(0, start.len() + size), &|props| props.hidden = Some(true)).unwrap();
    doc
}

#[test]
fn bidirectional_hit_testing_and_navigation_scale_with_the_number_of_stops() {
    let options = LayoutOptions { show_hidden: false, ..LayoutOptions::default() };
    let laid = |n| render(&hidden_rtl(n), &options);
    assert_eq!(first_para(&laid(SCALE * 5000)).lines.len(), 1);
    assert_linear_steps("hidden-text bidi caret positions", 5000, laid, |output| {
        let para = first_para(output);
        black_box(para.off_at_x(0, 1.0));
        black_box(output.visual_step(&Pos::body(0, 0), true, 0));
    });
}

#[test]
fn line_caret_iterator_matches_individual_position_lookups() {
    for doc in [
        hidden_rtl(20),
        Document::from_text(&"A thin trail connects the inlets along the coast. ".repeat(6)),
        rtl_doc("سلام world 123 دنیا (مرحبا) end"),
    ] {
        for show_hidden in [true, false] {
            let result = render(&doc, &LayoutOptions { show_hidden, ..LayoutOptions::default() });
            let para = first_para(&result);
            for index in 0..para.lines.len() {
                let offsets = para.line_offsets(index);
                assert!(!offsets.is_empty());
                let expected: Vec<_> = offsets.into_iter().map(|offset| (offset, para.x_of(index, offset))).collect();
                assert_eq!(para.line_carets(index), expected, "line {index}, visible hidden text {show_hidden}");
            }
        }
    }
}

fn table_doc(table: Table, index: usize) -> Document {
    let mut doc = Document::from_text("before");
    doc.insert_block(StoryRef::Body, &Path::top(index), Block::Grid(table)).unwrap();
    doc
}

fn spaced_rows(rows: usize) -> Document {
    let mut table = Table::new(rows, 1, 468.0);
    for row in &mut table.rows[1..] {
        row.cells = vec![];
        row.props.grid_before = 1;
        row.props.grid_after = 1;
        row.props.w_before = Some(10.0);
        row.props.w_after = Some(10.0);
    }
    table_doc(table, 0)
}

fn merged_rows(rows: usize, alignment: VAlign, direction: TextDirection) -> Document {
    let mut table = Table::new(rows, 2, 468.0);
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.props.height = Some(40.0);
        row.props.height_rule = HeightRule::Exact;
        let first = &mut row.cells[0];
        first.props.vmerge = VMerge::Continue;
        if index.is_multiple_of(5) {
            first.props.vmerge = VMerge::Restart;
            first.props.valign = Some(alignment);
            first.props.text_direction = direction;
            first.blocks = vec![block("Group", CharProps::default())];
        }
        row.cells[1].blocks = vec![block("item", CharProps::default())];
    }
    table_doc(table, 1)
}

#[test]
fn row_spans_and_paginated_merges_scale_with_the_number_of_rows() {
    let options = LayoutOptions::default();
    layout_steps("grid spans before and after rows", 2000, spaced_rows, &options);
    assert!(render(&merged_rows(SCALE * 80, VAlign::Center, TextDirection::Horizontal), &options).pages.len() > 30);
    for (alignment, direction) in
        [(VAlign::Top, TextDirection::Horizontal), (VAlign::Center, TextDirection::Horizontal), (VAlign::Bottom, TextDirection::Up)]
    {
        layout_steps(&format!("row merge {alignment:?} {direction:?}"), 80, |size| merged_rows(size, alignment, direction), &options);
    }
}

fn block(text: &str, style: CharProps) -> Arc<Block> {
    para_block(Paragraph::with_text(text, style))
}

fn header_part(doc: &mut Document, kind: PartKind, text: &str) -> u32 {
    doc.add_part(kind, vec![block(text, CharProps::default())])
}

fn all_header_variants(doc: &mut Document, kind: PartKind) -> HeaderSet {
    let [default, first, even] = std::array::from_fn(|_| Some(header_part(doc, kind, "Head")));
    HeaderSet { default, first, even }
}

fn sections(count: usize, inherit: bool) -> Document {
    let mut doc = Document::from_text(&"\n".repeat(count.saturating_sub(1)));
    let mut named = SectionProps {
        start: SectionStart::Continuous,
        title_page: true,
        headers: all_header_variants(&mut doc, PartKind::Header),
        footers: all_header_variants(&mut doc, PartKind::Footer),
        ..Default::default()
    };
    let linked = SectionProps { headers: HeaderSet::default(), footers: HeaderSet::default(), ..named.clone() };
    for index in 0..count.saturating_sub(1) {
        let section = if index == 0 || !inherit { &named } else { &linked };
        doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().section = Some(Box::new(section.clone()));
    }
    if inherit {
        named = linked;
    }
    doc.last_section = named;
    doc
}

#[test]
fn inherited_header_and_footer_lookup_does_not_rescan_earlier_sections() {
    let options = LayoutOptions::default();
    let result = render(&sections(200, true), &options);
    assert!(result.pages.iter().all(|page| !page.header.is_empty() && !page.footer.is_empty()));
    layout_steps("inherited headers and footers", 1000, |count| sections(count, true), &options);

    let [named, linked] = [false, true].map(|inherit| {
        work::count(|| {
            black_box(render(&sections(1000, inherit), &options));
        })
    });
    assert!(linked <= 2 * named, "{named} named, {linked} inherited");
}

struct PartSelection {
    doc: Document,
    layout: DocLayout,
    start: Pos,
    end: Pos,
}

impl PartSelection {
    fn new(doc: Document, id: u32, end: usize) -> Self {
        let layout = render(&doc, &LayoutOptions::default());
        let story = StoryRef::part(id);
        Self { doc, layout, start: Pos::new(story, Path::top(0), 0), end: Pos::new(story, Path::top(end), 2) }
    }

    fn size(&self) -> usize {
        self.layout.selection_rects(&self.doc, &self.start, &self.end, 0).len()
    }
}

fn oversized() -> CharProps {
    CharProps { size: Some(400.0), ..CharProps::default() }
}

fn part_selection(count: usize, part: PartKind) -> PartSelection {
    let mut doc = Document::from_text("Body");
    let blocks = (0..count)
        .map(|index| if part == PartKind::Header { block(&format!("h{index}"), CharProps::default()) } else { block("n", oversized()) })
        .collect();
    let id = doc.add_part(part, blocks);
    if part == PartKind::Header {
        doc.last_section.headers.default = Some(id);
    } else {
        let note = InlineObject::NoteRef { kind: NoteKind::Endnote, id, custom: String::new() };
        doc.insert_object(&Pos::body(0, 4), note, &Default::default()).unwrap();
    }
    PartSelection::new(doc, id, count - 1)
}

#[test]
fn multi_paragraph_header_and_endnote_selection_cost_scales_with_story_size() {
    for (base_size, kind) in [(300, PartKind::Header), (20, PartKind::Endnote)] {
        let fixture = |size| part_selection(size, kind);
        let big = fixture(SCALE * base_size);
        if kind == PartKind::Endnote {
            assert!(big.layout.pages.len() >= SCALE * base_size / 2);
        }
        assert!(big.size() >= SCALE * base_size);
        assert_linear_steps(&format!("{kind:?} rectangle selection"), base_size, fixture, |selection| {
            black_box(selection.size());
        });
    }
}

#[test]
fn selection_with_page_hint_does_not_rescan_all_the_pages() {
    let [few, many] = [20, 160].map(|count| {
        let mut doc = Document::from_text("n");
        doc.body = (0..count).map(|_| block("n", oversized())).collect();
        let id = header_part(&mut doc, PartKind::Header, "head");
        doc.last_section.headers.default = Some(id);
        let selection = PartSelection::new(doc, id, 0);
        assert!(selection.layout.pages.len() >= count);
        work::count(|| {
            black_box(selection.size());
        })
    });
    assert!(few > 0 && many <= few + 8, "{few} operations on a short document, {many} on a long one");
}

fn many_lines(count: usize) -> Document {
    let lines = "x\n".repeat(count);
    let mut doc = Document::new();
    doc.body = vec![block(&lines, CharProps::default())];
    doc
}

fn tabbed(text: &str) -> Document {
    let mut doc = Document::from_text(&format!("\t{text}"));
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.tabs = Some(vec![TabStop::new(200.0, TabAlign::Decimal, Default::default())]);
    doc
}

#[test]
fn paragraph_slices_and_decimal_tabs_scale_with_the_content() {
    let options = LayoutOptions::default();
    let long = render(&many_lines(SCALE * 400), &options);
    assert!(long.pages.len() > 40);
    layout_steps("paginated paragraph slices", 400, many_lines, &options);

    let tab = render(&tabbed("12.5"), &options);
    let start = tab.caret(&Pos::body(0, 0)).unwrap();
    let end = tab.caret(&Pos::body(0, 5)).unwrap();
    assert!((end.x - start.x - 200.0).abs() < 1.0);
    layout_steps("decimal tab with invisible soft hyphens", 2000, |n| tabbed(&format!("1{}", "\u{AD}".repeat(n))), &options);
}

fn clipped_table(rows: usize, columns: usize, width: f32) -> Table {
    let mut table = Table::new(rows, columns, width);
    for row in &mut table.rows {
        row.props.height = Some(0.5);
        row.props.height_rule = HeightRule::Exact;
    }
    table
}

struct DrawFixture {
    doc: Document,
    layout: DocLayout,
}

impl DrawFixture {
    fn new(doc: Document) -> Self {
        let layout = render(&doc, &LayoutOptions::default());
        Self { doc, layout }
    }

    fn draws(&self, options: &DisplayOptions) -> Vec<Draw> {
        display::page_display(&self.doc, &self.layout.pages[0], options)
    }

    fn draw_individual_items(&self, options: &DisplayOptions) {
        let page = &self.layout.pages[0];
        let display = display::ItemDisplay::new(&self.doc, page);
        for item in page_items(page) {
            black_box(display.draws(item, options));
        }
    }
}

fn page_items(page: &Page) -> impl Iterator<Item = &Placed> {
    page.header.iter().chain(&page.footer).chain(&page.items)
}

#[test]
fn drawing_all_clipped_cells_or_one_at_a_time_scales_with_the_number_of_cells() {
    let fixture = |rows| DrawFixture::new(table_doc(clipped_table(rows, 60, 468.0), 0));
    let options = DisplayOptions::default();
    let full = fixture(SCALE * 16);
    assert_eq!(full.draws(&options).iter().filter(|draw| matches!(draw, Draw::Clip { .. })).count(), SCALE * 16 * 60);
    assert_linear_steps("draw page with clipped cells", 16, fixture, |input| {
        black_box(input.draws(&options));
    });
    assert_linear_steps("draw each clipped cell", 16, fixture, |input| input.draw_individual_items(&options));
}

fn revisions(count: usize) -> Vec<Revision> {
    (0..count).map(|index| Revision::new(RevisionKind::Insert, format!("Author {index}"), "")).collect()
}

fn tiny_props(author: Option<u32>) -> CharProps {
    CharProps { ins: author, size: Some(1.0), ..CharProps::default() }
}

fn tight_paragraph(text: &str, props: CharProps) -> Paragraph {
    let mut p = Paragraph::with_text(text, props);
    p.mark.size = Some(1.0);
    p.props.space_after = Some(0.0);
    p.props.space_before = Some(0.0);
    p
}

fn many_authors(count: usize, paragraphs: bool) -> Document {
    let mut doc = Document::from_text("x");
    doc.revisions = revisions(count);
    if paragraphs {
        doc.body = (0..count)
            .map(|index| {
                let mut para = tight_paragraph("w", CharProps::default());
                para.runs = vec![Run::new(1, tiny_props(u32::try_from(index).ok()))];
                para_block(para)
            })
            .collect();
    } else {
        let mut para = Paragraph::with_text(&"word ".repeat(count), CharProps::default());
        para.runs = (0..count).map(|index| Run::new(5, tiny_props(u32::try_from(index).ok()))).collect();
        doc.body = vec![para_block(para)];
    }
    doc
}

#[test]
fn rendering_tracked_authors_scales_for_a_page_and_for_individual_draws() {
    let options = DisplayOptions { markup: true, ..DisplayOptions::default() };
    for (count, paragraphs) in [(1000, false), (40, true)] {
        let fixture = |size| DrawFixture::new(many_authors(size, paragraphs));
        assert_eq!(fixture(SCALE * count).layout.pages.len(), 1);
        assert_linear_steps("tracked changes with many distinct authors", count, fixture, |input| {
            if paragraphs {
                input.draw_individual_items(&options);
            } else {
                black_box(input.draws(&options));
            }
        });
    }
}

#[test]
fn revision_colours_follow_the_order_authors_first_appear() {
    let mut doc = many_authors(3, false);
    for (revision, name) in doc.revisions.iter_mut().zip(["Ana", "Ben", "Ana"]) {
        revision.author = name.into();
    }
    let options = DisplayOptions { markup: true, ..DisplayOptions::default() };
    let actual: Vec<_> = DrawFixture::new(doc)
        .draws(&options)
        .into_iter()
        .filter_map(|draw| match draw {
            Draw::Glyphs { color, .. } => Some(color),
            _ => None,
        })
        .collect();
    let expected = [0, 1, 0].map(display::revision_color);
    assert_ne!(expected[0], expected[1]);
    assert_eq!(actual, expected);
}

fn add_comment(doc: &mut Document, index: usize, author: &str, range: std::ops::Range<usize>) {
    let part = header_part(doc, PartKind::Comment, "c");
    let id = u32::try_from(index).unwrap();
    doc.comments.insert(id, Comment { author: author.into(), part, ..Comment::default() });
    doc.insert_object(&Pos::body(0, range.end), InlineObject::CommentEnd { id }, &CharProps::default()).unwrap();
    doc.insert_object(&Pos::body(0, range.start), InlineObject::CommentStart { id }, &CharProps::default()).unwrap();
}

#[test]
fn comment_balloons_scale_and_keep_consistent_author_colours() {
    let options = LayoutOptions { comment_balloons: true, ..LayoutOptions::default() };
    let comments = |count| {
        let mut doc = Document::from_text(&"word ".repeat(count));
        for index in (0..count).rev() {
            add_comment(&mut doc, index, &format!("Author {index}"), index * 5..index * 5 + 4);
        }
        doc
    };
    layout_steps("comment author lookup", 120, comments, &options);

    let mut preview = Document::from_text("one two three");
    for (index, author) in ["Ana", "Ben", "Ana"].into_iter().enumerate() {
        add_comment(&mut preview, index, author, 0..0);
    }
    let result = render(&preview, &options);
    let mut stripes: Vec<_> = result.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Fill { rect, color } if rect.w == 3.0 => Some((rect.y, *color)),
            _ => None,
        })
        .collect();
    stripes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let colors = [0, 1, 0].map(display::revision_color);
    assert_ne!(colors[0], colors[1]);
    assert!(stripes.iter().map(|&(_, color)| color).eq(colors));
}

#[test]
fn individual_warped_text_draws_share_the_page_index() {
    let fixture = |count| {
        let mut doc = Document::from_text("Under the box.");
        let story = doc.add_part(PartKind::TextBox, (0..count).map(|_| para_block(tight_paragraph("w", tiny_props(None)))).collect());
        let box_shape = InlineObject::Shape {
            kind: ShapeKind::TextBox,
            w: 200.0,
            h: 600.0,
            fill: None,
            stroke: None,
            stroke_width: 0.0,
            float: Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Float::default() },
            story: Some(story),
            effects: Default::default(),
            freeform: None,
            extra: skaf_docs_model::connector::ShapeExtra { warp: skaf_docs_model::wordart::TextWarp::new("textChevron"), ..Default::default() },
        };
        doc.insert_object(&Pos::body(0, 0), box_shape, &CharProps::default()).unwrap();
        DrawFixture::new(doc)
    };
    let big = fixture(SCALE * 30);
    let shown = big.layout.pages[0].items.iter().filter(|item| matches!(item, Placed::Lines { story: StoryRef(Some(_)), .. })).count();
    assert!(shown >= SCALE * 30);
    assert_linear_steps("individual warped text draws", 30, fixture, |input| input.draw_individual_items(&DisplayOptions::default()));
}

fn mixed_page() -> DrawFixture {
    let mut doc = many_authors(6, true);
    let header = Paragraph::with_text("head", CharProps { ins: Some(2), ..CharProps::default() });
    doc.last_section.headers.default = Some(doc.add_part(PartKind::Header, vec![para_block(header)]));
    let mut outer = clipped_table(2, 2, 200.0);
    let child = clipped_table(2, 2, 200.0);
    outer.rows[0].cells[0].blocks.push(Arc::new(Block::Grid(child)));
    for (index, table) in [(1, outer), (0, clipped_table(2, 3, 200.0))] {
        doc.insert_block(StoryRef::Body, &Path::top(index), Block::Grid(table)).unwrap();
    }
    DrawFixture::new(doc)
}

fn draw_isolated(doc: &Document, source: &Page, only: &Placed, options: &DisplayOptions) -> Vec<Draw> {
    let support = page_items(source).filter(|item| matches!(item, Placed::Cell { clip: true, .. }));
    let items = if matches!(only, Placed::Lines { .. }) { std::iter::once(only).chain(support).cloned().collect() } else { vec![only.clone()] };
    let page = Page { w: source.w, h: source.h, section: source.section, number: source.number, body: source.body, items, ..Page::default() };
    display::page_display(doc, &page, options)
}

#[test]
fn drawing_with_the_page_index_preserves_clips_and_markup() {
    let fixture = mixed_page();
    let page = &fixture.layout.pages[0];
    assert!(page.items.iter().filter(|item| matches!(item, Placed::Cell { clip: true, .. })).count() >= 8);
    assert!(!page.header.is_empty());
    let display = display::ItemDisplay::new(&fixture.doc, page);
    for markup in [true, false] {
        let options = DisplayOptions { markup, ..DisplayOptions::default() };
        let mut saw_clip = false;
        let mut saw_author_color = false;
        for item in page_items(page) {
            let actual = display.draws(item, &options);
            let expected = draw_isolated(&fixture.doc, page, item, &options);
            assert_eq!(format!("{actual:?}"), format!("{expected:?}"), "markup {markup}: {item:?}");
            saw_clip |= actual.iter().any(|draw| matches!(draw, Draw::Clip { .. }));
            saw_author_color |= actual.iter().any(|draw| matches!(draw, Draw::Glyphs { color, .. } if *color != Rgb(0, 0, 0)));
        }
        assert!(saw_clip);
        assert!(!markup || saw_author_color);
    }
}
