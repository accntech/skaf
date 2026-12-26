use super::*;
use skaf_docs_model::props::{LineSpacing, Rgb};

fn paragraphs(page: &Page) -> impl Iterator<Item = (u32, f32, f32)> + '_ {
    page.items.iter().filter_map(|item| match item {
        Placed::Lines { path, .. } => {
            let (top, bottom) = item.vertical_span();
            Some((path.0[0], top, bottom))
        }
        _ => None,
    })
}

fn fills(page: &Page) -> Vec<Rect> {
    page.items
        .iter()
        .filter_map(|item| match item {
            Placed::Fill { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect()
}

fn near(value: f32, expected: f32, tolerance: f32) {
    assert!((value - expected).abs() < tolerance, "{value} vs {expected}");
}

fn body_para(doc: &mut Document, index: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap()
}

#[test]
fn a_top_border_can_move_a_kept_paragraph_to_the_next_page() {
    let mut doc = Document::from_text(&format!("Opening\n{}", "word ".repeat(200)));
    for index in 0..2 {
        let props = &mut body_para(&mut doc, index).props;
        props.space_before = Some(0.0);
        props.space_after = Some(0.0);
        props.line_spacing = Some(LineSpacing::fixed(12.0));
    }
    let props = &mut body_para(&mut doc, 1).props;
    props.keep_lines = Some(true);
    props.borders = Some(Borders { outer: [Some(Border::single(4.0).with_spacing(20.0)), None, None, None], ..Default::default() });
    let first = lay(&doc);
    let Some(Placed::Lines { para, .. }) = first.pages[0].items.iter().find(|item| matches!(item, Placed::Lines { path, .. } if path.0 == [1]))
    else {
        panic!("missing initial paragraph")
    };
    assert!(para.lines.len() >= 3);
    body_para(&mut doc, 0).props.line_spacing = Some(LineSpacing::fixed(648.0 - para.height - 10.0));
    let next = lay(&doc);
    let pages: Vec<_> =
        next.pages.iter().enumerate().flat_map(|(index, page)| paragraphs(page).filter(|(block, _, _)| *block == 1).map(move |_| index)).collect();
    assert_eq!(pages, [1]);
}

#[test]
fn closing_page_breaks_and_outline_paragraphs_reserve_border_space_where_they_end() {
    let mut print = Document::from_text(&format!("Opening{}\nContinuation", skaf_docs_model::para::PAGE_BREAK));
    let before = lay(&print).caret(&Pos::body(1, 0)).unwrap();
    body_para(&mut print, 0).props.borders =
        Some(Borders { outer: [None, None, Some(Border::single(4.0).with_spacing(10.0)), None], ..Default::default() });
    let after = lay(&print).caret(&Pos::body(1, 0)).unwrap();
    assert_eq!((before.page, after.page), (1, 1));
    near(after.top, before.top, 0.05);

    let mut outline = Document::from_text("Opening\nContinuation");
    let positions = |doc: &Document| {
        let view = layout(doc, &mut LayoutCache::new(), &LayoutOptions { view: ViewMode::Outline, ..Default::default() });
        paragraphs(&view.pages[0]).map(|(_, start, _)| start).collect::<Vec<_>>()
    };
    let before = positions(&outline);
    let border = Some(Border::single(2.0).with_spacing(4.0));
    body_para(&mut outline, 0).props.borders = Some(Borders { outer: [border, None, border, None], ..Default::default() });
    for ((new, old), offset) in positions(&outline).into_iter().zip(before).zip([6.0, 12.0]) {
        near(new - old, offset, 0.05);
    }
}

#[test]
fn equal_paragraph_borders_join_below_a_separately_bordered_title() {
    let mut doc = Document::from_text("Start\nTitle\nExample\nDetails\nFinish");
    let color = Rgb(0xff, 0xf2, 0xcc);
    let left = Some(Border::single(2.5).with_spacing(8.0));
    let title = Some({
        let (value_color, value_space, mut stroke) = (Some(color), 6.0, Border::single(0.25));
        stroke.color = value_color;
        stroke.metrics.space = value_space;
        stroke
    });
    for block in 1..=3 {
        let props = &mut body_para(&mut doc, block).props;
        props.borders = Some({
            let mut edges = Borders::default();
            edges.outer[3] = left;
            edges.outer[0] = if block == 1 { title } else { None };
            edges
        });
        props.shading = Some(color);
        props.space_before = Some(6.0);
        props.space_after = Some(6.0);
    }
    let view = lay(&doc);
    let page = &view.pages[0];
    let geometry: Vec<_> = paragraphs(page).collect();
    let bands = fills(page);
    let bars: Vec<_> = page
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Rule { x0, x1, y0, y1, .. } if x0 == x1 => Some((*y0, *y1)),
            _ => None,
        })
        .collect();
    assert_eq!(bands.len(), 2);
    near(geometry[1].1 - bands[0].y, 6.25, 0.01);
    near(bars[0].0, bands[0].y, 0.01);
    assert!(bands[1].y - bands[0].bottom() > 5.9);
    assert!(bands[1].y <= geometry[2].1 && bands[1].bottom() > geometry[3].1);
    near(bars[2].0, bars[1].1, 0.01);
}

#[test]
fn equal_paragraph_shades_form_a_band_until_the_color_changes() {
    let dark = Rgb(0, 0, 0);
    let mut doc = Document::from_text("Start\nFirst shaded\nSecond shaded\nThird shaded\nFinish");
    for i in 1..=3 {
        let props = &mut body_para(&mut doc, i).props;
        props.shading = Some(dark);
        props.space_before = Some(0.0);
        props.space_after = Some(0.0);
    }
    let view = lay(&doc);
    let page = &view.pages[0];
    let geom: Vec<_> = paragraphs(page).collect();
    let band = fills(page);
    assert_eq!(band.len(), 1);
    assert!(band[0].y <= geom[1].1 + 0.01 && band[0].bottom() >= geom[3].2 - 0.01);
    assert!(band[0].y >= geom[0].2 - 0.01 && band[0].bottom() <= geom[4].1 + 0.01);
    body_para(&mut doc, 2).props.shading = Some(Rgb(25, 25, 25));
    assert_eq!(fills(&lay(&doc).pages[0]).len(), 3);
}

#[test]
fn a_single_web_shading_band_does_not_reorder_its_anchored_picture() {
    crate::test_fonts();
    const COUNT: usize = 200;
    const ANCHOR: usize = COUNT / 2;
    let mut doc = Document::from_text(&vec!["Shaded"; COUNT].join("\n"));
    for index in 0..COUNT {
        let props = &mut body_para(&mut doc, index).props;
        props.shading = Some(Rgb(238, 238, 238));
        props.space_before = Some(0.0);
        props.space_after = Some(0.0);
    }
    let float = skaf_docs_model::para::Float { wrap: skaf_docs_model::para::Wrap::InFrontOfText, x: 100.0, y: 4.0, ..Default::default() };
    doc.insert_object(&Pos::body(ANCHOR, 0), rect_shape(50.0, 20.0, float), &Default::default()).unwrap();
    let view = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { view: ViewMode::Web, web_width: 500.0, ..Default::default() });
    assert_eq!(view.pages.len(), 1);
    let page = &view.pages[0];
    assert_eq!(fills(page).len(), 1);
    let mut ranks = page.reading.clone();
    ranks.sort_unstable();
    assert!(ranks.into_iter().eq(0..page.items.len()));
    let item_index =
        |block: usize| page.items.iter().position(|item| matches!(item, Placed::Lines { path, .. } if path.0 == [block as u32])).unwrap();
    let shape_index = page.items.iter().position(|item| matches!(item, Placed::Shape { .. })).unwrap();
    assert!(shape_index > item_index(COUNT - 1));
    assert_eq!(page.reading[shape_index], page.reading[item_index(ANCHOR)] + 1);
}

#[test]
fn side_rules_and_shading_reach_around_the_text_and_join_the_top_rule() {
    let color = Rgb(79, 129, 189);
    let mut doc = Document::from_text("Example");
    for distance in [0.0, 4.0] {
        let rule = Some({
            let (value_color, value_space, mut stroke) = (Some(color), distance, Border::single(3.0));
            stroke.color = value_color;
            stroke.metrics.space = value_space;
            stroke
        });
        let props = &mut body_para(&mut doc, 0).props;
        props.borders = Some(Borders { outer: [rule, rule, None, rule], ..Default::default() });
        props.shading = Some(color);
        let view = lay(&doc);
        let page = &view.pages[0];
        let text = page
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { x, para, .. } => Some((*x, x + para.lines[0].right)),
                _ => None,
            })
            .unwrap();
        let rules: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Rule { x0, x1, .. } => Some((*x0, *x1)),
                _ => None,
            })
            .collect();
        assert_eq!(rules.len(), 3);
        let (above, left, right) = (rules[0], rules[1], rules[2]);
        near(left.0 + 1.5, text.0 - distance, 0.01);
        near(right.0 - 1.5, text.1 + distance, 0.01);
        near(above.0, left.0 - 1.5, 0.01);
        near(above.1, right.0 + 1.5, 0.01);
        let shade = fills(page)[0];
        near(shade.x, above.0, 0.01);
        near(shade.right(), above.1, 0.01);
    }
}
