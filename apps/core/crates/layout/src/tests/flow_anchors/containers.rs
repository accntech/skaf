use super::*;
use crate::boxes::keep_in_cell;
use document::{Paragraph, PartKind, para_block, props::TextColor};
fn marked(w: f32, h: f32, f: Float) -> Paragraph {
    let mut p = Paragraph::with_text("Section", Default::default());
    p.insert_object(0, rect_shape(w, h, f), &Default::default()).unwrap();
    p
}
fn pair(content: Paragraph, col: usize) -> Block {
    let mut grid = Table::new(1, 2, 468.);
    grid.rows[0].cells[col].blocks = vec![para_block(content)];
    Block::Grid(grid)
}
fn in_grid(p: Paragraph) -> (Rect, Rect) {
    let mut doc = Document::from_text("Order");
    doc.body.push(Arc::new(pair(p, 0)));
    let view = lay(&doc);
    let cell = cell_rect(&view, 0, 0, 0).unwrap();
    let pictures = shapes(&view.pages[0].items);
    assert_eq!(pictures.len(), 1);
    (cell, pictures[0])
}
#[test]
fn clipping_respects_cell_margins_and_bypasses_overlays() {
    let paint = |x, w, wrap, outside_cell| {
        in_grid(marked(w, 39., Float { h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: 6., x, outside_cell, wrap, ..Default::default() }))
    };
    let (bounds, origin) = paint(0., 70., Wrap::Tight, false);
    assert!((origin.x - bounds.x - 5.4).abs() < 0.5);
    for x in [-120., 25., 328.] {
        for (wrap, escape) in [(Wrap::Tight, false), (Wrap::Tight, true), (Wrap::InFrontOfText, false)] {
            for raw in [70., -1., 0., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let (_, r) = paint(x, raw, wrap, escape);
                let w = if raw.is_finite() { raw.max(0.) } else { 0. };
                assert_eq!(r.w, w);
                let offset = origin.x + x;
                let expected = if escape || wrap == Wrap::InFrontOfText { offset } else { offset.clamp(bounds.x, bounds.x + bounds.w - w) };
                assert!((expected - r.x).abs() < 0.5, "{raw} {x} {wrap:?} {expected} {r:?}");
            }
        }
    }
}
#[test]
fn position_projection_is_finite_idempotent_and_bounded() {
    for left in [-5.4, 0., 15.] {
        for width in [0.1, 0.3, 1., 217., 453.6] {
            let right = left + width;
            for fraction in [0.1, 0.98, 1., 1.2] {
                let w = width * fraction;
                for x in [left - width, left, left + width / 4., right, right + width, f32::NEG_INFINITY, f32::NAN, f32::INFINITY] {
                    let result = keep_in_cell(x, w, left, right);
                    assert!(result.is_finite() && result >= left && result <= (right - w).max(left));
                    assert_eq!(keep_in_cell(result, w, left, right), result);
                    if x.is_finite() {
                        assert_eq!(result, x.clamp(left, (right - w).max(left)));
                    }
                }
            }
        }
    }
    let bad = f32::NAN;
    assert_eq!(keep_in_cell(12., bad, 4., 41.), 4.);
    assert_eq!(keep_in_cell(12., 6., 4., bad), 4.);
    assert_eq!(keep_in_cell(12., 6., bad, 41.), 12.);
}
#[test]
fn oversized_object_starts_no_higher_than_the_row() {
    for edge in [FloatAlign::Center, FloatAlign::End] {
        let f = Float { h_rel: Anchor::Column, v_rel: Anchor::Margin, v_align: Some(edge), wrap: Wrap::Square, ..Default::default() };
        let (row, picture) = in_grid(marked(85., 193., f));
        assert!(picture.y >= row.y - 0.01);
    }
}
#[test]
fn individual_padding_values_govern_text_exclusion() {
    let base = Rect::new(50., 30., 37., 29.);
    let mut params = Float { wrap: Wrap::Square, dist: 7., dist_top: 2., dist_bottom: 6., ..Default::default() };
    let (area, full, ..) = wrap_area(base, &params, None).unwrap();
    assert_eq!(area, Rect::new(43., 28., 51., 37.));
    assert!(!full);
    params.wrap = Wrap::BehindText;
    assert!(wrap_area(base, &params, None).is_none());
    params.wrap = Wrap::TopAndBottom;
    params.dist_top = -4.;
    params.dist_bottom = f32::INFINITY;
    params.dist = f32::NAN;
    let (area, all, ..) = wrap_area(base, &params, None).unwrap();
    assert!(all && [area.x, area.y, area.w, area.h].iter().all(|x| x.is_finite()));
}
#[derive(Clone, Copy, Debug)]
enum Host {
    Head,
    Foot,
    Grid,
    Panel,
}
fn separation(host: Host, reference: Anchor, space: f32) -> f32 {
    let mut doc = Document::from_text("Main");
    let mut body = marked(31., 10., Float { wrap: Wrap::BehindText, y: 8., v_rel: reference, ..Default::default() });
    body.props.space_before = Some(space);
    let target = match host {
        Host::Head | Host::Foot => {
            let head = matches!(host, Host::Head);
            let part = doc.add_part(if head { PartKind::Header } else { PartKind::Footer }, vec![para_block(body)]);
            let section = &mut doc.last_section;
            let slot = if head { &mut section.headers } else { &mut section.footers };
            slot.default = Some(part);
            StoryRef::part(part)
        }
        Host::Grid => {
            doc.body.push(Arc::new(pair(body, 0)));
            StoryRef::Body
        }
        Host::Panel => {
            let id = text_box(&mut doc, 0, "", 175., 115., page_float(82., 140.));
            doc.parts.get_mut(&id).unwrap().blocks = vec![para_block(body)];
            StoryRef::part(id)
        }
    };
    let layout = lay(&doc);
    let page = &layout.pages[0];
    let layer = match host {
        Host::Head => &page.header,
        Host::Foot => &page.footer,
        _ => &page.items,
    };
    let line = layer
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story, path, y, .. } if *story == target && (target != StoryRef::Body || path.0.len() > 1) => Some(*y),
            _ => None,
        })
        .unwrap();
    shapes(layer).into_iter().find(|r| r.w == 31.).unwrap().y - line
}
#[test]
fn only_paragraph_relative_origins_precede_the_local_gap() {
    for host in [Host::Head, Host::Foot, Host::Grid, Host::Panel] {
        let mut refs = vec![Anchor::Line, Anchor::Paragraph];
        if matches!(host, Host::Grid | Host::Panel) {
            refs.extend([Anchor::Page, Anchor::Margin, Anchor::TopMargin, Anchor::BottomMargin, Anchor::InsideMargin, Anchor::OutsideMargin]);
        }
        for anchor in refs {
            let delta = separation(host, anchor, 19.) - separation(host, anchor, 0.);
            let expected = if anchor == Anchor::Paragraph { -19. } else { 0. };
            assert!((delta - expected).abs() < 0.05, "{host:?} {anchor:?} {delta}");
        }
    }
}
#[test]
fn explicit_run_colour_wins_over_text_box_default() {
    let accent = Rgb(120, 53, 15);
    for tint in [None, Some(Rgb(245, 235, 221))] {
        let mut doc = Document::from_text("Outside");
        let part = text_box(&mut doc, 0, "Inside", 165., 77., page_float(166., 250.));
        let panel = doc.parts.get_mut(&part).unwrap();
        panel.body.auto_color = tint;
        let mut caption = Paragraph::with_text("Accent", Default::default());
        caption.runs[0].props.color = Some(TextColor::explicit(accent));
        panel.blocks.push(para_block(caption));
        let list = display::page_display(&doc, &lay(&doc).pages[0], &Default::default());
        for (word, want) in [("Accent", accent), ("Inside", tint.unwrap_or(Rgb::BLACK)), ("Outside", Rgb::BLACK)] {
            assert!(list.iter().any(|op| matches!(op,display::Draw::Glyphs{text,color,..} if text.contains(word)&&*color==want)), "{word}");
        }
    }
}

fn add_header(doc: &mut Document, blocks: Vec<Arc<Block>>) {
    let id = doc.add_part(PartKind::Header, blocks);
    doc.last_section.headers.default = Some(id);
}
#[test]
fn header_placement_and_mouse_target_agree_on_each_page() {
    for outside_cell in [false, true] {
        let mut doc = Document::from_text(&"Monthly totals and additional details. ".repeat(240));
        let mut options = Float { outside_cell, wrap: Wrap::BehindText, ..Float::default() };
        options.h_rel = Anchor::Margin;
        options.v_rel = Anchor::Margin;
        options.v_align = Some(FloatAlign::Center);
        options.h_align = Some(FloatAlign::Center);
        let mut entry = marked(320., 236., options);
        entry.props.space_after = Some(0.);
        entry.props.space_before = Some(0.);
        entry.props.line_spacing = Some(LineSpacing::fixed(11.));
        let tail = Paragraph { props: entry.props.clone(), ..Default::default() };
        add_header(&mut doc, vec![Arc::new(pair(entry, 1)), para_block(tail)]);
        let layout = lay(&doc);
        assert!(layout.pages.len() > 1);
        for page in layout.pages {
            let drawings = shapes(&page.header);
            assert_eq!(drawings.len(), 1);
            let r = drawings[0];
            if outside_cell {
                assert!(matches!(page.header.first(), Some(Placed::Shape { .. })));
                assert_eq!((r.x + r.w / 2., r.y + r.h / 2.), (306., 396.));
                assert!(page.header.iter().any(|i| matches!(i,Placed::Object{rect,..} if rect.x==r.x && rect.y==r.y)));
                assert!(first_line_top(&page.items) < 80.);
            } else {
                assert!((r.x + r.w / 2. - 423.).abs() < 1.);
                assert!(r.y < 72.);
            }
        }
    }
}
#[test]
fn page_top_header_exclusions_do_not_reach_the_body() {
    let mut tops = vec![];
    for wrap in [Wrap::BehindText, Wrap::TopAndBottom, Wrap::InFrontOfText] {
        let mut doc = Document::from_text("Stock");
        let header = marked(390., 16., Float { wrap, ..page_float(81., 6.) });
        add_header(&mut doc, vec![para_block(header)]);
        doc.body.push(Arc::new(pair(
            marked(53., 17., Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 7., ..Default::default() }),
            0,
        )));
        let view = lay(&doc);
        let page = &view.pages[0];
        let [logo] = shapes(&page.header)[..] else { panic!("missing logo") };
        assert_eq!((logo.x, logo.y), (81., 6.));
        let [icon] = shapes(&page.items)[..] else { panic!("missing icon") };
        assert!((72.0..306.0).contains(&icon.x));
        tops.push(first_line_top(&page.items));
    }
    assert!(tops.iter().all(|top| (top - tops[0]).abs() < 0.1));
}
#[test]
fn only_an_inline_header_panel_reserves_its_full_height() {
    let plan = |placement: Option<Float>| {
        let mut doc = Document::from_text(&"Sample inspection report\n".repeat(55));
        doc.last_section.header = 17.;
        let mut label = Paragraph::with_text("Report", Default::default());
        label.props.space_before = Some(0.);
        label.props.space_after = Some(0.);
        let mut slot = Paragraph { props: label.props.clone(), ..Default::default() };
        if let Some(f) = placement {
            let caption = Paragraph::with_text("Internal", Default::default());
            let id = doc.add_part(PartKind::TextBox, vec![para_block(caption)]);
            let mut panel = rect_shape(374., 460., f);
            let InlineObject::Shape { story, kind, .. } = &mut panel else { panic!("expected a floating text-box shape") };
            *story = Some(id);
            *kind = document::para::ShapeKind::TextBox;
            slot.insert_object(0, panel, &Default::default()).unwrap();
        }
        add_header(&mut doc, vec![para_block(label), para_block(slot)]);
        let view = lay(&doc);
        (view.pages.len(), first_line_top(&view.pages[0].items))
    };
    let initial = plan(None);
    assert!(initial.0 > 1 && (initial.1 - 72.).abs() < 0.1);
    assert_eq!(plan(Some(Float { wrap: Wrap::BehindText, ..page_float(20., 100.) })), initial);
    let inline = plan(Some(Float::default()));
    assert!(inline.0 > initial.0 && inline.1 > 400.);
}
#[test]
fn moving_an_indented_paragraph_keeps_its_anchor_above_leading_space() {
    let mut doc = Document::from_text("One");
    let mut p = marked(92., 67., Float { wrap: Wrap::Square, v_rel: Anchor::Paragraph, h_rel: Anchor::Column, ..Default::default() });
    p.props.page_break_before = Some(true);
    p.props.space_before = Some(26.);
    doc.body.push(para_block(p));
    let layout = lay(&doc);
    let items = &layout.pages[1].items;
    let [r] = shapes(items)[..] else { panic!() };
    assert!((r.y - doc.last_section.margin_top).abs() < 0.1 && first_line_top(items) >= r.y);
}
