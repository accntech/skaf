use super::*;
use skaf_docs_model::{
    numbering::{AbstractNum, Level, Num},
    props::{CellPicture, LineSpacing, NumRef, PictureRepeat},
};

#[test]
fn a_break_on_the_leading_cell_reserves_a_new_page_only_after_body_content() {
    let mut doc = Document::from_text("Introduction");
    let mut table = Table::new(1, 1, 431.);
    let mut cell = Paragraph::with_text("Introductory cell", Default::default());
    cell.props.page_break_before = Some(true);
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(cell)];
    doc.body.push(Arc::new(Block::Grid(table)));
    assert_eq!(lay(&doc).pages.len(), 2);
    doc.body.remove(0);
    assert_eq!(lay(&doc).pages.len(), 1);
}

#[test]
fn background_images_are_clipped_and_excessive_tiling_uses_one_stretched_image() {
    let mut doc = Document::new();
    let key = doc.add_media(vec![7u8; 13], "png");
    for (width, size, repeat, stretch) in
        [(214., [33., 7.], PictureRepeat::None, false), (221., [31., 7.], PictureRepeat::Tile, false), (401., [2., 1.], PictureRepeat::Tile, true)]
    {
        let mut table = Table::new(1, 1, width);
        table.rows[0].cells[0].props.picture = Some(Box::new(CellPicture { media: key.clone(), size, repeat, align: [0.; 2] }));
        doc.body = vec![Arc::new(Block::Grid(table)), skaf_docs_model::para_block(Paragraph::new())];
        let plan = lay(&doc);
        let clips: Vec<_> = plan.pages[0]
            .items
            .iter()
            .filter_map(|item| if let Placed::Clip { rect, items, .. } = item { Some((rect, items)) } else { None })
            .collect();
        let [(bounds, items)] = clips.as_slice() else { panic!("expected the cell's only clip") };
        let copies: Vec<_> = items.iter().filter_map(|part| if let Placed::Image { rect, .. } = part { Some(rect) } else { None }).collect();
        let count = (bounds.w / size[0]).ceil() * (bounds.h / size[1]).ceil();
        if stretch {
            assert!(count > 400.);
            assert_eq!(copies.as_slice(), [*bounds]);
        } else {
            let expected = if repeat == PictureRepeat::Tile { count as usize } else { 1 };
            assert_eq!(copies.len(), expected);
            let first = copies[0];
            assert!((first.x - bounds.x).abs() < 0.01 && (first.y - bounds.y).abs() < 0.01 && (first.w - size[0]).abs() < 0.01);
        }
    }
}

#[test]
fn default_tab_positions_use_the_configured_odf_reference() {
    for (relative, left, first, want) in [(true, 19., 0., 59.), (false, 19., 0., 40.), (true, 91., -91., 91.)] {
        let mut doc = Document::from_text("Q\tR");
        doc.settings.default_tab = 40.;
        doc.settings.odf = Some(skaf_docs_model::OdfLayout { tabs_from_indent: relative });
        let props = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
        props.indent_left = Some(left);
        props.indent_first = Some(first);
        let after = lay(&doc).caret(&Pos::body(0, 2)).unwrap();
        assert!((after.x - doc.last_section.margin_left - want).abs() < 0.5);
    }
}

#[test]
fn a_numbering_font_is_reported_only_when_its_label_is_painted() {
    let mut doc = Document::from_text("First\n\nLast");
    let list = Arc::make_mut(&mut doc.numbering).add_list(skaf_docs_model::ListKind::Numbered);
    let name = "Unavailable Survey Numeral Typeface";
    for hidden in [false, true] {
        for (row, block) in doc.body.iter_mut().enumerate() {
            let Block::Text(p) = Arc::make_mut(block) else { unreachable!() };
            p.props.numbering = Some(NumRef::new(list, 0));
            if row == 1 {
                p.mark.font = Some(name.into());
                p.mark.hidden = Some(hidden);
            }
        }
        assert_eq!(lay(&doc).substituted_fonts().iter().any(|(font, _)| font == name), !hidden);
    }
}

fn absent(id: usize) -> CharProps {
    CharProps { font: Some(format!("Unavailable Survey Typeface {id:04}")), ..Default::default() }
}

fn notice_fonts(pages: &[Page]) -> Vec<&'static str> {
    DocLayout::metric_font_notices_on(pages).into_iter().map(|(name, _)| name).collect()
}

#[test]
fn notices_for_metric_fonts_are_independent_of_general_substitution_limits() {
    let mut mixed = Paragraph::new();
    for n in 0..68 {
        mixed.push_text("Q ", &absent(n));
    }
    mixed
        .push_text("After the ordinary font limit", &CharProps { font: Some("Cambria;Unavailable Survey Alternative".into()), ..Default::default() });
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(mixed.clone())];
    let paragraph = lay(&doc);
    assert_eq!(paragraph.substituted_fonts().len(), 64);
    assert_eq!(notice_fonts(&paragraph.pages), ["Cambria"]);

    let cap = crate::MAX_SUBSTITUTED;
    doc.body = (0..=cap)
        .map(|index| skaf_docs_model::para_block(Paragraph::with_text("Marker", absent(index + 100))))
        .chain([skaf_docs_model::para_block(mixed)])
        .collect();
    let plan = lay(&doc);
    let general = plan.substituted_fonts();
    assert_eq!(general.len(), cap);
    assert!(general.iter().all(|(name, _)| !name.starts_with("Cambria")));
    assert_eq!(notice_fonts(&plan.pages), ["Cambria"]);
}

#[test]
fn font_reports_only_measure_the_lines_placed_on_each_page() {
    let base = CharProps { font: Some("Source Sans 3".into()), ..Default::default() };
    for missing in [false, true] {
        let prefix = "Catalog entry\n".repeat(17);
        let mut paragraph = Paragraph::with_text(&prefix, base.clone());
        let absent_name = "Unavailable Cartographic Serif";
        if missing {
            paragraph.push_text("Substitute these labels", &CharProps { font: Some(absent_name.into()), ..Default::default() });
            paragraph.push_text(" 町", &CharProps { font_ea: Some("Cambria".into()), ..base.clone() });
        } else {
            paragraph.push_text("Metric substitution at the end", &CharProps { font: Some("Cambria".into()), ..Default::default() });
        }
        paragraph.props.line_spacing = Some(LineSpacing::fixed(15.));
        let mut doc = Document::new();
        doc.last_section.page_h = 233.;
        doc.last_section.margin_top = 26.;
        doc.last_section.margin_bottom = 26.;
        doc.body = vec![skaf_docs_model::para_block(paragraph)];
        let plan = lay(&doc);
        assert_eq!(plan.pages.len(), 2);
        let get = |page: &Page| {
            page.items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { para, l0, l1, story: StoryRef::Body, .. } => Some((Arc::clone(para), *l0, *l1)),
                    _ => None,
                })
                .unwrap()
        };
        let first = get(&plan.pages[0]);
        let final_page = get(&plan.pages[1]);
        assert!(Arc::ptr_eq(&first.0, &final_page.0));
        assert_eq!((first.1, first.2), (0, final_page.1));
        assert!(first.0.lines[first.2 - 1].stop <= prefix.len());
        assert!(final_page.0.lines[final_page.2 - 1].stop > prefix.len());
        assert!(notice_fonts(&plan.pages[..1]).is_empty());
        assert!(DocLayout::substituted_fonts_on(&plan.pages[..1]).is_empty());
        assert_eq!(notice_fonts(&plan.pages[1..]), ["Cambria"]);
        assert_eq!(notice_fonts(&plan.pages), ["Cambria"]);
        if missing {
            for pages in [&plan.pages[1..], &plan.pages[..]] {
                let names: Vec<_> = DocLayout::substituted_fonts_on(pages).into_iter().map(|(name, _)| name).collect();
                assert_eq!(names, [absent_name, "Cambria"]);
            }
        }
    }
}

#[test]
fn reading_mode_keeps_indented_table_starts_inside_ltr_and_rtl_columns() {
    crate::test_fonts();
    for (width, rtl, alignment) in
        [(291., false, None), (291., true, None), (413., false, None), (413., true, None), (291., false, Some(Align::Center))]
    {
        let mut doc = Document::from_text("Preview");
        let mut table = Table::new(2, 4, width);
        table.props.indent = Some(-41.);
        table.props.bidi_visual = rtl;
        table.props.align = alignment;
        doc.body.push(Arc::new(Block::Grid(table)));
        let plan =
            layout(&doc, &mut LayoutCache::new(), &LayoutOptions { view: ViewMode::Read, web_width: 366., read_height: 617., ..Default::default() });
        let page = &plan.pages[0];
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        for part in &page.items {
            if let Placed::Cell { rect, .. } = part {
                left = left.min(rect.x);
                right = right.max(rect.right());
            }
        }
        assert!(right > left);
        if !rtl || width <= 291. {
            assert!(left >= page.body.x - 0.5);
        }
        if rtl || width <= 291. {
            assert!(right <= page.body.right() + 0.5);
        }
    }
}

#[test]
fn a_large_numbering_index_resolves_the_last_definition_without_skipping_any_label() {
    const DEFINITIONS: u32 = 12_503;
    const BODY_LINES: usize = 537;
    let mut doc = Document::new();
    let definitions = Arc::make_mut(&mut doc.numbering);
    for index in 0..DEFINITIONS {
        definitions.abstracts.push(AbstractNum { id: index, levels: vec![Level::default()], ..Default::default() });
        definitions.nums.push(Num { id: index + 1, abstract_id: index, ..Default::default() });
    }
    doc.body = (0..BODY_LINES)
        .map(|id| {
            let mut p = Paragraph::with_text(&format!("Survey page {id}"), Default::default());
            p.props.numbering = Some(NumRef::new(DEFINITIONS, 0));
            p.props.space_before = Some(0.);
            p.props.space_after = Some(0.);
            skaf_docs_model::para_block(p)
        })
        .collect();
    let plan = lay(&doc);
    let labels: Vec<_> = plan
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Lines { para, story: StoryRef::Body, .. } => para.label.as_ref().map(|label| label.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(labels.len(), BODY_LINES);
    assert!(labels.iter().enumerate().all(|(n, text)| *text == format!("{}.", n + 1)));
}
