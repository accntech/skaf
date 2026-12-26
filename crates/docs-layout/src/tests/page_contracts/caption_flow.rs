use super::*;
use skaf_docs_model::props::{HeightRule, LineSpacing};
use skaf_docs_model::{COMPAT_MODE_CURRENT, CharProps, LEGACY_COMPAT_MODE};

fn p(text: &str, pitch: Option<LineSpacing>) -> Paragraph {
    let mut paragraph = Paragraph::with_text(text, Default::default());
    paragraph.props.line_spacing = pitch;
    paragraph.props.space_after = Some(0.0);
    paragraph.props.space_before = Some(0.0);
    paragraph
}

fn entry(text: &str) -> Arc<Block> {
    skaf_docs_model::para_block(Paragraph::with_text(text, Default::default()))
}

fn repeating_grid() -> Table {
    let mut grid = Table::new(2, 1, 462.0);
    grid.rows[0].props.header = true;
    grid.rows[0].cells[0].blocks = vec![entry("Column title")];
    grid.rows[1].cells[0].blocks = vec![entry(&"The report lists items in this line. ".repeat(49))];
    grid
}

fn prep(filler: usize, before: f32, after: f32, grid: Table) -> Document {
    let mut doc = Document::from_text(&format!("{}Table details", "Previous entry\n".repeat(filler)));
    let caption = doc.para_mut(StoryRef::Body, &Path::top(filler)).unwrap();
    caption.props.keep_next = Some(true);
    caption.props.space_before = Some(before);
    caption.props.space_after = Some(after);
    doc.body.push(Arc::new(Block::Grid(grid)));
    doc
}

fn page_of(layout: &DocLayout, query: impl Fn(&Placed) -> bool) -> usize {
    layout.pages.iter().position(|page| page.items.iter().any(&query)).unwrap()
}

fn caption_page(layout: &DocLayout, block: usize) -> usize {
    page_of(layout, |item| matches!(item, Placed::Lines { path, story: StoryRef::Body, .. } if path.0.as_slice() == [block as u32]))
}

fn first_row_page(layout: &DocLayout) -> usize {
    page_of(layout, |item| matches!(item, Placed::Cell { row: 0, .. }))
}

fn data_lines(page: &Page) -> usize {
    page.items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { path, l0, l1, .. } if matches!(path.0.as_slice(), [_, 1, 0, 0]) => Some(l1 - l0),
            _ => None,
        })
        .sum()
}

#[test]
fn a_modern_kept_caption_can_share_a_page_with_the_first_part_of_a_split_row() {
    let mut saw_split = false;
    for (prefix, after, loosen_margin) in (20..40).map(|n| (n, 0.0, 0.0)).chain((0..40).map(|n| (22, 12.0, n as f32))) {
        let mut doc = prep(prefix, 0.0, after, repeating_grid());
        doc.last_section.margin_bottom -= loosen_margin;
        let layout = lay(&doc);
        let page = caption_page(&layout, prefix);
        assert!(data_lines(&layout.pages[page]) >= 2, "{prefix}, {after}, {loosen_margin}");
        saw_split |= layout.pages.get(page + 1).is_some_and(|page| data_lines(page) > 0);
    }
    assert!(saw_split);
}

#[test]
fn heading_lookahead_does_not_increment_list_items_inside_a_table() {
    use skaf_docs_model::props::NumRef;
    let mut doc = prep(0, 0.0, 0.0, Table::new(1, 1, 440.0));
    let id = Arc::make_mut(&mut doc.numbering).add_list(skaf_docs_model::ListKind::Numbered);
    let table = doc.table_mut(StoryRef::Body, &Path::top(1)).unwrap();
    table.rows[0].cells[0].blocks = ["Assignment", "Deadline", "Review"]
        .into_iter()
        .map(|value| {
            let mut item = p(value, None);
            item.props.numbering = Some(NumRef::new(id, 0));
            skaf_docs_model::para_block(item)
        })
        .collect();
    let layout = lay(&doc);
    let numbers = layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Lines { para, .. } => para.label.as_ref().map(|label| label.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(numbers, ["1.", "2.", "3."]);
}

fn unsplittable_grid() -> Table {
    let mut table = Table::new(3, 1, 460.0);
    table.props.style = None;
    table.props.borders = Some(Borders::all(Border::single(5.0)));
    table.rows[0].props.cant_split = true;
    for row in &mut table.rows {
        row.cells[0].blocks = vec![entry("Entry")];
    }
    table
}

#[test]
fn a_caption_accounts_for_the_entire_unsplittable_row_plus_its_border() {
    let checked = |prefix, before| {
        let layout = lay(&prep(prefix, before, 0.0, unsplittable_grid()));
        let row = first_row_page(&layout);
        assert_eq!(caption_page(&layout, prefix), row, "{prefix} {before}");
        row
    };
    for prefix in 21..35 {
        for before in (0..25).step_by(2) {
            checked(prefix, before as f32);
        }
    }
    for prefix in [11, 17, 22] {
        let (mut fits, mut overflows) = (0.0, 560.0);
        assert_eq!(checked(prefix, fits), 0);
        assert!(checked(prefix, overflows) > 0);
        for _ in 0..23 {
            let next = f32::midpoint(fits, overflows);
            if checked(prefix, next) > 0 {
                overflows = next;
            } else {
                fits = next;
            }
        }
        for step in 0..16 {
            assert!(checked(prefix, overflows + step as f32 * 0.001) > 0);
        }
    }
}

#[test]
fn an_exact_height_row_and_caption_can_fill_an_entire_new_page() {
    let mut doc = Document::new();
    doc.last_section.margin_top = 34.0;
    doc.last_section.margin_bottom = 34.0;
    doc.last_section.page_h = 196.0;
    let mut table = Table::new(1, 1, 290.0);
    table.props.style = None;
    table.props.borders = Some(Borders::all(Border { style: BorderStyle::None, metrics: From::from((0.0, 0.)), ..Default::default() }));
    table.props.cell_margins = Some([0.0; 4]);
    table.rows[0].props.height_rule = HeightRule::Exact;
    table.rows[0].props.height = Some(106.0);
    let block = |label| p(label, Some(LineSpacing::fixed(22.0)));
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(block("Entry"))];
    let mut caption = block("Report description");
    caption.props.keep_next = Some(true);
    doc.body = vec![skaf_docs_model::para_block(block("Prior content")), skaf_docs_model::para_block(caption), Arc::new(Block::Grid(table))];
    let layout = lay(&doc);
    assert_eq!(caption_page(&layout, 1), 1);
    assert_eq!(first_row_page(&layout), 1);
}

#[test]
fn a_kept_caption_moves_with_the_next_table_even_if_its_text_alone_fits() {
    let prefix = 52;
    for (space, keep) in [0.0, 4.0, 8.0].into_iter().flat_map(|space| [(space, false), (space, true)]) {
        let mut doc = prep(prefix, space, 0.0, unsplittable_grid());
        for (i, item) in doc.body[..=prefix].iter_mut().enumerate() {
            let text = if i == prefix { "Table notes" } else { "Previous" };
            let chars = CharProps { font: Some(WRAP_TEST_FONT.into()), size: Some(12.0), ..Default::default() };
            let mut para = Paragraph::with_text(text, chars);
            let pitch = if i == prefix { LineSpacing::Multiple(2.0) } else { LineSpacing::fixed(12.0) };
            para.props = p("", Some(pitch)).props;
            if i == prefix {
                para.props.space_before = Some(space);
                para.props.keep_next = Some(keep);
            }
            *item = skaf_docs_model::para_block(para);
        }
        let layout = lay(&doc);
        assert_eq!(caption_page(&layout, prefix), usize::from(keep));
        if keep {
            assert_eq!(first_row_page(&layout), 1);
        }
    }
}

#[test]
fn a_table_top_margin_affects_the_caption_when_the_table_can_share_its_page() {
    let cases = [
        (None, false, 28.0, (0, 0)),
        (Some(4.0), false, 28.0, (0, 0)),
        (Some(8.0), false, 28.0, (1, 1)),
        (Some(f32::INFINITY), false, 28.0, (0, 0)),
        (Some(8.0), true, 28.0, (0, 1)),
        (None, true, 60.0, (0, 1)),
    ];
    for (margin, page_break, row_height, expected) in cases {
        let mut grid = Table::new(1, 1, 452.0);
        grid.props.space_before = margin;
        grid.rows[0].props.height = Some(row_height);
        grid.rows[0].props.height_rule = HeightRule::Exact;
        let mut cell = p("Row data", None);
        cell.props.page_break_before = Some(page_break);
        grid.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(cell)];
        let mut doc = prep(5, 0.0, 4.0, grid);
        doc.last_section.page_h = doc.last_section.margin_top + doc.last_section.margin_bottom + 146.0;
        for i in 0..=5 {
            let para = doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap();
            para.props.line_spacing = Some(LineSpacing::fixed(18.0));
            if i < 5 {
                para.props.space_before = Some(0.0);
                para.props.space_after = Some(0.0);
            }
        }
        let layout = lay(&doc);
        assert_eq!((caption_page(&layout, 5), first_row_page(&layout)), expected, "{margin:?} {page_break} {row_height}");
    }
}

#[test]
fn legacy_layout_lets_a_repeated_header_follow_a_caption_below_the_last_body_line() {
    let mut limits = [false; 2];
    let prefix = 44;
    for push in 0..120 {
        let mut doc = prep(prefix, push as f32, 0.0, repeating_grid());
        doc.settings.compat_mode = Some(LEGACY_COMPAT_MODE);
        for item in &mut doc.body[..prefix] {
            *item = skaf_docs_model::para_block(p("Entry", Some(LineSpacing::fixed(12.0))));
        }
        let layout = lay(&doc);
        let page_ix = caption_page(&layout, prefix);
        assert_eq!(page_ix, first_row_page(&layout));
        let lines = data_lines(&layout.pages[page_ix]);
        if lines < 2 {
            limits[lines] = true;
        }
    }
    assert_eq!(limits, [true, true]);
}

#[test]
fn table_widow_defaults_follow_compatibility_with_or_without_style_when_cache_is_reused() {
    for styled in [true, false] {
        let mut table = Table::new(1, 1, 451.0);
        if !styled {
            table.props.style = None;
        }
        table.rows[0].cells[0].blocks = vec![entry("Content")];
        let mut doc = Document::from_text("Earlier");
        doc.body.push(Arc::new(Block::Grid(table)));
        let mut cache = LayoutCache::new();
        for mode in [LEGACY_COMPAT_MODE, COMPAT_MODE_CURRENT, LEGACY_COMPAT_MODE] {
            doc.settings.compat_mode = Some(mode);
            let layout = layout(&doc, &mut cache, &LayoutOptions::default());
            assert_eq!(cell_para(&layout, 0, 0).rp.widow_control, mode == COMPAT_MODE_CURRENT);
        }
    }
}
