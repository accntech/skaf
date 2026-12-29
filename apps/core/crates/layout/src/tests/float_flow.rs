use super::*;
use document::para::{Anchor, Float, GroupChild, OBJ, Wrap};
use document::props::NumRef;
use document::{CharProps, ListKind, Style, StyleKind, wrap::WrapPolygon};

fn square_anchor() -> Float {
    Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: 9.0, ..Default::default() }
}

fn story() -> Document {
    Document::from_text(&"Several launches are ready to sail. ".repeat(30))
}

fn first_body_text(view: &DocLayout) -> (&ParaLayout, f32) {
    view.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, x, .. } => Some((para.as_ref(), *x)),
            _ => None,
        })
        .unwrap()
}

fn has_shape(view: &DocLayout) -> bool {
    view.pages[0].items.iter().any(|item| matches!(item, Placed::Shape { .. }))
}

#[test]
fn square_wrapping_reserves_width_only_beside_the_object() {
    crate::test_fonts();
    let mut doc = story();
    doc.insert_object(&Pos::body(0, 0), rect_shape(144.0, 100.0, square_anchor()), &Default::default()).unwrap();
    let view = lay(&doc);
    let (text, base) = first_body_text(&view);
    assert!(has_shape(&view));
    let beside = text.lines[0].left;
    assert!(beside >= 144.0 && base + beside > 216.0);
    assert!(text.lines.iter().find(|line| line.top > 120.0).unwrap().left < 1.0);
}

struct OldWrap {
    mode: u32,
    option: bool,
    anchor: Float,
    numbered: bool,
    drop_cap: Option<u8>,
}

impl Default for OldWrap {
    fn default() -> Self {
        Self { mode: 11, option: true, anchor: square_anchor(), numbered: false, drop_cap: None }
    }
}

fn positions(settings: OldWrap) -> (Vec<f32>, Option<f32>) {
    let mut doc = story();
    doc.settings.compat_mode = Some(settings.mode);
    doc.settings.do_not_suppress_indentation = settings.option;
    let list = settings.numbered.then(|| Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered));
    let props = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
    props.indent_left = Some(216.0);
    props.indent_first = Some(0.0);
    props.numbering = list.map(|num| NumRef::new(num, 0));
    props.drop_cap = settings.drop_cap;
    doc.insert_object(&Pos::body(0, 6), rect_shape(144.0, 100.0, settings.anchor), &Default::default()).unwrap();
    let view = lay(&doc);
    let (paragraph, _) = first_body_text(&view);
    let beside = paragraph.lines.iter().take_while(|line| line.top < 100.0).map(|line| line.left).collect();
    let below = paragraph.lines.iter().find(|line| line.top > 120.0).map(|line| line.left);
    (beside, below)
}

#[test]
fn legacy_wrapping_can_replace_the_indent_with_the_objects_right_edge() {
    for (mode, option, initial) in [(11, true, 153.0), (12, true, 153.0), (14, true, 153.0), (11, false, 216.0), (15, true, 216.0)] {
        let (beside, below) = positions(OldWrap { mode, option, ..Default::default() });
        assert!((beside[0] - initial).abs() < 0.01, "{mode}/{option}: {beside:?}");
        if initial == 153.0 {
            assert!(beside.iter().all(|x| (x - initial).abs() < 0.01));
            assert_eq!(below, Some(216.0));
        }
    }
}

#[test]
fn legacy_tight_and_through_wrapping_follow_the_width_of_the_polygon_on_each_line() {
    let outline = WrapPolygon::new(true, [(0, 0), (0, 21_600), (21_600, 21_600)]).map(Arc::new);
    for wrap in [Wrap::Tight, Wrap::Through] {
        let anchor = Float { wrap, wrap_polygon: outline.clone(), ..square_anchor() };
        let (beside, _) = positions(OldWrap { anchor, ..Default::default() });
        assert!(beside.len() > 2 && beside[0] < 60.0);
        assert!(beside.windows(2).all(|pair| pair[0] < pair[1]), "{wrap:?}: {beside:?}");
        assert!(beside.iter().all(|x| *x <= 153.01));
    }
}

#[test]
fn legacy_wrapping_respects_numbering_drop_caps_and_the_column_edge() {
    for settings in [OldWrap { numbered: true, ..Default::default() }, OldWrap { drop_cap: Some(3), ..Default::default() }] {
        let (beside, _) = positions(settings);
        assert!(beside.iter().all(|x| *x >= 215.99));
    }
    let anchor = Float { x: -197.0, ..square_anchor() };
    let (beside, _) = positions(OldWrap { anchor, ..Default::default() });
    assert!(beside.iter().all(|x| *x >= -0.01));
    assert!(beside[0].abs() < 0.01);
}

#[test]
fn hidden_object_flags_remove_all_wrap_and_paint_even_when_hidden_text_is_shown() {
    crate::test_fonts();
    let mut doc = story();
    let hidden = |anchored| Float { hidden: true, ..if anchored { square_anchor() } else { Float::default() } };
    for (w, h, anchored) in [(200.0, 200.0, false), (144.0, 100.0, true)] {
        doc.insert_object(&Pos::body(0, 0), picture(w, h, hidden(anchored)), &Default::default()).unwrap();
    }
    for show_hidden in [false, true] {
        let view = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { show_hidden, ..Default::default() });
        let (text, _) = first_body_text(&view);
        assert!(text.lines[0].left < 1.0);
        assert!(!view.pages[0].items.iter().any(|item| matches!(item, Placed::Shape { .. } | Placed::Object { .. })));
        if !show_hidden {
            assert!(text.lines[0].baseline - text.lines[0].top < 20.0);
            assert!(
                !flat(display::page_display(&doc, &view.pages[0], &Default::default()))
                    .iter()
                    .any(|draw| matches!(draw, display::Draw::Shape { .. }))
            );
        }
    }
    let mut doc = Document::new();
    let children = [true, false]
        .into_iter()
        .enumerate()
        .map(|(column, hidden)| GroupChild {
            link: None,
            x: column as f32 * 50.0,
            y: 0.0,
            obj: picture(50.0, 50.0, Float { hidden, ..Default::default() }),
        })
        .collect();
    let group = InlineObject::Group { w: 100.0, h: 50.0, float: Default::default(), ch_w: 100.0, ch_h: 50.0, children, canvas: None };
    doc.insert_object(&Pos::body(0, 0), group, &Default::default()).unwrap();
    let draws = flat(display::page_display(&doc, &lay(&doc).pages[0], &Default::default()));
    assert_eq!(draws.iter().filter(|draw| matches!(draw, display::Draw::Shape { .. })).count(), 1);
}

#[test]
fn a_float_wraps_only_in_views_that_show_its_anchor() {
    crate::test_fonts();
    for deletion in [false, true] {
        let mut doc = story();
        Arc::make_mut(&mut doc.styles).upsert(Style {
            id: "HiddenAnchor".into(),
            name: "Hidden Anchor".into(),
            kind: StyleKind::Character,
            chr: CharProps { hidden: Some(true), ..Default::default() },
            ..Default::default()
        });
        let anchor = Float { dist_top: 9.0, dist_bottom: 9.0, ..square_anchor() };
        doc.insert_object(&Pos::body(0, 0), rect_shape(144.0, 100.0, anchor), &Default::default()).unwrap();
        doc.format_range(&Pos::body(0, 0), &Pos::body(0, OBJ.len_utf8()), &|chars| {
            if deletion {
                chars.del = Some(0);
            } else {
                chars.style = Some("HiddenAnchor".into());
            }
        })
        .unwrap();
        for show in [true, false] {
            let opts = LayoutOptions { hide_deleted: deletion && !show, show_hidden: !deletion && show, ..Default::default() };
            let view = layout(&doc, &mut LayoutCache::new(), &opts);
            let (text, _) = first_body_text(&view);
            assert_eq!(has_shape(&view), show);
            if show {
                assert!(text.lines[0].left >= 144.0);
            } else {
                assert_eq!(text.lines[0].left, 0.0);
            }
        }
    }
}

pub(super) fn ink_end(paragraph: &ParaLayout, line: &crate::para::Line) -> f32 {
    paragraph
        .clusters
        .get(line.c0..line.c1)
        .unwrap_or_default()
        .iter()
        .zip(&line.xs)
        .filter_map(|(cluster, origin)| (cluster.kind != crate::para::ClKind::Space).then_some(origin + cluster.adv))
        .fold(0.0, f32::max)
}

#[test]
fn wide_text_follows_both_sides_of_a_square_float_and_very_narrow_strips_stay_empty() {
    crate::test_fonts();
    let content = "The north and south channels meet at the outer marker. ".repeat(20);
    for (position, two_sides) in [(160.0, true), (304.0, false)] {
        let mut doc = Document::from_text(&content);
        let anchor = Float { x: position, ..square_anchor() };
        let id = text_box(&mut doc, 0, "Caption", 144.0, 100.0, anchor);
        let view = lay(&doc);
        let frame = box_rect(&view, id);
        let (paragraph, x, y) = view.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { story: StoryRef::Body, para, x, y, .. } => Some((para, *x, *y)),
                _ => None,
            })
            .unwrap();
        if two_sides {
            let mut adjacent = 0;
            for pair in paragraph.lines.windows(2).filter(|pair| pair[1].beside) {
                adjacent += 1;
                let (left, right) = (&pair[0], &pair[1]);
                assert_eq!((left.top, left.height, left.stop), (right.top, right.height, right.start));
                assert!(x + ink_end(paragraph, left) <= frame.x + 0.01 && x + right.xs[0] >= frame.right());
            }
            assert!(adjacent >= 4);
            let below = paragraph.lines.iter().find(|line| y + line.top > frame.bottom() + 10.0).unwrap();
            assert!(!below.beside && below.right - below.left > 400.0);
            let right = paragraph.lines.iter().find(|line| line.beside).unwrap();
            let pos = view.hit(0, x + right.xs[1], y + right.top + 2.0, StoryRef::Body).unwrap();
            assert!((right.start..=right.stop).contains(&pos.off));
            assert!(view.caret(&pos).unwrap().x >= frame.right());
        } else {
            assert!(paragraph.lines.iter().all(|line| !line.beside && ink_end(paragraph, line) <= (frame.x - x).max(line.right) + 0.01));
        }
    }
}

struct Strand {
    y: f32,
    x: f32,
    second: bool,
    split_word: bool,
    ink_right: f32,
}

fn beside_square(content: &str, x: f32, width: f32) -> Vec<Strand> {
    let mut doc = Document::from_text(&content.repeat(6));
    let anchor = Float { x, dist: 0.0, ..square_anchor() };
    doc.insert_object(&Pos::body(0, 0), rect_shape(width, 150.0, anchor), &Default::default()).unwrap();
    let view = lay(&doc);
    let (text, _) = first_body_text(&view);
    text.lines
        .iter()
        .map(|line| Strand {
            y: line.top,
            x: line.left,
            second: line.beside,
            split_word: line.end == crate::para::LineEnd::Wrap && line.c1 > line.c0 && !text.clusters[line.c1 - 1].break_after,
            ink_right: ink_end(text, line),
        })
        .collect()
}

#[test]
fn narrow_float_strips_keep_words_whole_unless_a_full_line_cannot_fit_them() {
    crate::test_fonts();
    let long = "La stazione meteorologica pubblica le misurazioni della velocità del vento e della temperatura alla fine di ogni giornata. ";
    let oversized = format!("{} ", "x".repeat(120));
    let fixtures = [
        (long, 286.0, 150.0),
        ("Go up to it or go by it as we did. ", 286.0, 150.0),
        (long, 0.0, 436.0),
        (&oversized, 286.0, 150.0),
        (long, 32.0, 150.0),
    ];
    for (index, (content, left, width)) in fixtures.into_iter().enumerate() {
        let lines = beside_square(content, left, width);
        assert!(lines.windows(2).all(|pair| { if pair[1].second { pair[1].y == pair[0].y } else { pair[1].y > pair[0].y } }));
        if index == 3 {
            assert!(lines[0].y < 1.0 && lines.iter().any(|line| line.split_word));
            continue;
        }
        assert!(lines.iter().all(|line| !line.split_word));
        match index {
            0 => assert!(lines.iter().all(|line| line.ink_right <= 468.01)),
            1 => assert!(lines.iter().any(|line| line.second)),
            2 => {
                assert!(lines.iter().all(|line| line.y >= 149.99 || line.x >= 435.99));
                assert!(lines.iter().any(|line| line.y >= 149.99 && line.x < 1.0));
            }
            4 => assert!(lines.iter().any(|line| line.y < 150.0 && line.x >= 181.99 && !line.second)),
            _ => panic!("unexpected floating-object test case"),
        }
    }
}

fn stretched_shape(doc: &Document, flipped_page: bool, mirrored: bool, object: InlineObject) -> Rect {
    let mut doc = doc.clone();
    doc.settings.mirror_margins = mirrored;
    let index = usize::from(flipped_page);
    if flipped_page {
        doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(true);
    }
    doc.insert_object(&Pos::body(index, 3), object, &Default::default()).unwrap();
    shapes(&lay(&doc).pages[index].items)[0]
}

#[test]
fn relative_float_sizes_follow_pages_margins_and_even_page_mirroring() {
    use document::para::{RelSize, SizeFrom};
    let mut doc = Document::from_text("One\nTwo");
    let section = &mut doc.last_section;
    (section.margin_left, section.margin_right, section.margin_top, section.margin_bottom) = (90.0, 54.0, 60.0, 80.0);
    let share = |from, pct| Some(RelSize::new(from, pct));
    let full = |from| share(from, 100_000);
    let zero = share(SizeFrom::Page, 0);
    let (w, h) = (section.page_w, section.page_h);
    let text_width = section.text_width();
    let cases = [
        (false, None, full(SizeFrom::Page), (50.0, h)),
        (false, share(SizeFrom::Page, 25_000), share(SizeFrom::Margin, 50_000), (w / 4.0, (h - 140.0) / 2.0)),
        (false, full(SizeFrom::Margin), None, (text_width, 50.0)),
        (false, full(SizeFrom::LeftMargin), full(SizeFrom::BottomMargin), (90.0, 80.0)),
        (false, full(SizeFrom::InsideMargin), full(SizeFrom::OutsideMargin), (54.0, 60.0)),
        (true, full(SizeFrom::InsideMargin), full(SizeFrom::InsideMargin), (90.0, 80.0)),
        (true, full(SizeFrom::OutsideMargin), full(SizeFrom::TopMargin), (54.0, 60.0)),
        (false, zero, zero, (50.0, 50.0)),
        (false, None, share(SizeFrom::Page, 600_000), (50.0, h * 6.0)),
    ];
    for (even, rel_w, rel_h, expected) in cases {
        let anchor = Float { rel_w, rel_h, ..page_float(0.0, 0.0) };
        let object = rect_shape(50.0, 50.0, anchor);
        let mut resized = object.clone();
        resized.set_size(50.0, 70.0);
        assert_eq!(resized.frame().map(|(_, _, anchor)| (anchor.rel_w, anchor.rel_h)), Some((rel_w, None)));
        let rect = stretched_shape(&doc, even, false, object);
        assert!((rect.w - expected.0).abs() < 0.01 && (rect.h - expected.1).abs() < 0.01);
    }
    for (reference, width) in
        [(SizeFrom::LeftMargin, 54.0), (SizeFrom::RightMargin, 90.0), (SizeFrom::InsideMargin, 54.0), (SizeFrom::OutsideMargin, 90.0)]
    {
        let object = rect_shape(50.0, 50.0, Float { rel_w: full(reference), ..page_float(0.0, 0.0) });
        let rect = stretched_shape(&doc, true, true, object);
        assert!((rect.w - width).abs() < 0.01, "{reference:?}/{rect:?}");
    }
}

#[test]
fn contours_and_group_members_use_actual_placed_dimensions() {
    use document::para::{RelSize, ShapeKind, SizeFrom};
    let rounded = |width| {
        let mut shape = rect_shape(width, 100.0, Float { wrap: Wrap::Tight, ..page_float(0.0, 0.0) });
        if let InlineObject::Shape { kind, .. } = &mut shape {
            *kind = ShapeKind::RoundedRectangle;
        }
        shape
    };
    let outline = |width, rendered| crate::contour::wrap_outline(&rounded(width), (rendered, 100.0), |_: &str, _| None);
    let at_rendered = outline(50.0, 300.0);
    assert!(at_rendered.is_some());
    assert_eq!(at_rendered, outline(300.0, 300.0));
    assert_ne!(at_rendered, outline(50.0, 50.0));

    let group = InlineObject::Group {
        w: 100.0,
        h: 100.0,
        ch_w: 100.0,
        ch_h: 100.0,
        canvas: None,
        float: Float { rel_h: Some(RelSize::new(SizeFrom::Page, 600_000)), ..page_float(0.0, 0.0) },
        children: vec![GroupChild { link: None, x: 0.0, y: 0.0, obj: rect_shape(100.0, 100.0, Float::default()) }],
    };
    let doc = Document::from_text("One");
    let rect = stretched_shape(&doc, false, false, group);
    assert!((rect.h - doc.last_section.page_h * 6.0).abs() < 0.5);
}
