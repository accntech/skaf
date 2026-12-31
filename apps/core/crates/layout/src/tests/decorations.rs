use super::*;
use document::props::{CharProps, Rgb, Underline};

#[derive(Debug)]
struct Edge {
    start: Point,
    end: Point,
}

fn edges(doc: &Document, layout: &DocLayout) -> Vec<Edge> {
    display::page_display(doc, &layout.pages[0], &Default::default())
        .into_iter()
        .filter_map(|piece| match piece {
            display::Draw::Line { x0, y0, x1, y1, .. } => Some(Edge { start: Point::new(x0, y0), end: Point::new(x1, y1) }),
            _ => None,
        })
        .collect()
}

fn change(doc: &mut Document, start: usize, end: usize, update: &dyn Fn(&mut CharProps)) {
    doc.format_range(&Pos::body(0, start), &Pos::body(0, end), update).unwrap();
}

fn near(measured: f32, expected: f32) {
    assert!((measured - expected).abs() < 0.01, "{measured} vs {expected}");
}

fn comment_highlights(doc: &Document, view: &DocLayout) -> Vec<Rect> {
    view.pages
        .iter()
        .flat_map(|page| display::page_layers(doc, page, &Default::default()))
        .flat_map(|(_, draws)| draws)
        .filter_map(|draw| match draw {
            display::Draw::Fill { rect, color: Rgb(239, 227, 247), .. } => Some(rect),
            _ => None,
        })
        .collect()
}

#[test]
fn a_point_comment_does_not_highlight_preceding_text() {
    let mut doc = Document::from_text("Earlier text. Later text.");
    doc.comments.insert(1, document::Comment::default());
    doc.insert_object(&Pos::body(0, 14), InlineObject::CommentEnd { id: 1 }, &Default::default()).unwrap();
    assert!(comment_highlights(&doc, &lay(&doc)).is_empty());
}

#[test]
fn comment_highlights_follow_overlapping_ranges_across_paragraphs_and_pages() {
    let mut doc = Document::from_text("Before Start text\nMiddle paragraph\nEnd text After");
    doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(true);
    for id in 1..=3 {
        doc.comments.insert(id, document::Comment::default());
    }
    // A point comment and the end of the shorter range both fall inside the longer range.
    for (block, off, marker) in [
        (2, 8, InlineObject::CommentEnd { id: 1 }),
        (0, 15, InlineObject::CommentEnd { id: 2 }),
        (0, 13, InlineObject::CommentEnd { id: 3 }),
        (0, 9, InlineObject::CommentStart { id: 2 }),
        (0, 7, InlineObject::CommentStart { id: 1 }),
    ] {
        doc.insert_object(&Pos::body(block, off), marker, &Default::default()).unwrap();
    }
    let view = lay(&doc);
    assert_eq!(view.pages.len(), 2);
    let marks = comment_highlights(&doc, &view);
    assert_eq!(marks.len(), 3);
    for (block, rect) in marks.into_iter().enumerate() {
        let para = doc.para_at(&Pos::body(block, 0)).unwrap();
        let start = if block == 0 { para.text.find("St").unwrap() } else { 0 };
        let end = if block == 2 { 8 } else { para.len() };
        let left = view.caret(&Pos::body(block, start)).unwrap();
        let right = view.caret(&Pos::body(block, end)).unwrap();
        near(rect.x, left.x);
        near(rect.right(), right.x);
        near(rect.y, left.top);
    }
}

#[test]
fn editor_comment_highlights_pad_the_range_and_follow_the_rounded_accent() {
    use kurbo::Shape as _;
    let mut doc = Document::from_text("Before following words");
    doc.comments.insert(1, document::Comment::default());
    doc.insert_object(&Pos::body(0, 16), InlineObject::CommentEnd { id: 1 }, &Default::default()).unwrap();
    doc.insert_object(&Pos::body(0, 7), InlineObject::CommentStart { id: 1 }, &Default::default()).unwrap();

    let view = lay(&doc);
    let [original] = comment_highlights(&doc, &view)[..] else { panic!("expected one comment range") };
    let color = Rgb(70, 150, 128);
    let mut options = display::DisplayOptions { comment_selector_color: Some(color), ..Default::default() };
    let draws = display::page_display(&doc, &view.pages[0], &options);
    let body = draws
        .iter()
        .position(|draw| matches!(draw, display::Draw::Path { fill: Some(display::Paint::Solid(ink, 0.2)), .. } if *ink == color))
        .unwrap();
    let [display::Draw::Path { segs: body, .. }, display::Draw::Clip { items, rect }] = &draws[body..body + 2] else {
        panic!("the accent should follow the filled selector")
    };
    let [display::Draw::Path { segs: accent, fill: Some(display::Paint::Solid(ink, 1.0)), .. }] = items.as_slice() else {
        panic!("expected the clipped accent path");
    };
    assert_eq!(*ink, color);
    assert_eq!(body, accent);
    assert!(body.iter().any(|seg| matches!(seg, document::graphic::PathSeg::Cubic(..))));
    let bounds = display::seg_path(body).bounding_box();
    near(bounds.x0 as f32, original.x - 2.0);
    near(bounds.x1 as f32, original.right() + 2.0);
    near(rect.bottom(), original.bottom());
    near(rect.h, 1.4);

    options.markup = false;
    assert!(
        !display::page_display(&doc, &view.pages[0], &options)
            .iter()
            .any(|draw| matches!(draw, display::Draw::Path { fill: Some(display::Paint::Solid(ink, _)), .. } if *ink == color))
    );
}

#[test]
fn character_border_edges_close_around_the_decorated_run() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start finish");
    assert!(edges(&doc, &lay(&doc)).is_empty());
    change(&mut doc, 0, 5, &|style| style.border = Some(Border::single(0.5)));
    let view = lay(&doc);
    let visible = edges(&doc, &view);
    assert_eq!(visible.len(), 4);
    let (horizontal, vertical): (Vec<_>, Vec<_>) = visible.iter().partition(|edge| edge.start.y == edge.end.y);
    assert_eq!(horizontal.len(), 2);
    assert_eq!(vertical.iter().filter(|edge| edge.start.x == edge.end.x).count(), 2);
    let frame = view.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { x, y, para, .. } => Some((*x, *y, para)),
            _ => None,
        })
        .unwrap();
    for y in [frame.1, frame.1 + frame.2.lines[0].height] {
        assert!(horizontal.iter().any(|edge| (edge.start.y - y).abs() < 0.01));
    }
    let start = frame.0 + frame.2.x_of(0, 0).unwrap();
    let end = frame.0 + frame.2.x_of(0, 5).unwrap();
    for edge in horizontal {
        near(edge.start.x, start - 0.25);
        near(edge.end.x, end + 0.25);
    }
}

#[test]
fn character_border_boxes_merge_identical_runs_and_split_at_each_line() {
    crate::test_fonts();
    let mut doc = Document::from_text("AB");
    change(&mut doc, 0, 2, &|style| style.border = Some(Border::single(0.5)));
    change(&mut doc, 1, 2, &|style| style.bold = Some(true));
    assert_eq!(edges(&doc, &lay(&doc)).len(), 4);
    change(&mut doc, 1, 2, &|style| style.border = Some(Border::single(1.0)));
    assert_eq!(edges(&doc, &lay(&doc)).len(), 8);

    let content = "boxed ".repeat(20);
    let content = content.trim_end();
    let mut doc = Document::from_text(content);
    change(&mut doc, 0, content.len(), &|style| style.border = Some(Border::single(0.5)));
    let view = lay(&doc);
    assert_eq!(lines_of(&view), 2);
    assert_eq!(edges(&doc, &view).len(), 8);
}

#[test]
fn word_underlining_observes_invisible_separators_and_ignores_bookmarks_inside_words() {
    for (condensed, bookmark) in [(false, false), (true, false), (false, true)] {
        let mut doc = Document::from_text("ab cd");
        if bookmark {
            doc.insert_object(&Pos::body(0, 1), InlineObject::BookmarkStart { name: "inside".into() }, &Default::default()).unwrap();
        }
        let end = doc.para_at(&Pos::body(0, 0)).unwrap().len();
        change(&mut doc, 0, end, &|style| {
            style.underline = Some(Underline::Words);
            if condensed {
                style.spacing = Some(-4.0);
            }
        });
        assert_eq!(edges(&doc, &lay(&doc)).len(), 2, "{condensed}/{bookmark}");
    }
}

#[test]
fn paragraph_rule_junctions_account_for_the_other_rules_width() {
    let mut doc = Document::from_text("A bordered paragraph");
    let horizontal = Some(Border::single(3.0));
    let vertical = Some(Border::single(1.0));
    for has_top in [true, false] {
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.borders = Some({
            let mut edges = Borders::default();
            edges.outer[0] = if has_top { horizontal } else { None };
            edges.outer[3] = vertical;
            edges.outer[2] = horizontal;
            edges
        });
        let view = lay(&doc);
        let lines = edges(&doc, &view);
        let (horizontal, vertical): (Vec<_>, Vec<_>) = lines.iter().partition(|edge| edge.start.y == edge.end.y);
        assert_eq!(vertical.len(), 1);
        assert_eq!(horizontal.len(), 1 + usize::from(has_top));
        let side = vertical[0];
        assert_eq!(side.start.x, side.end.x);
        let max_y = horizontal.iter().map(|edge| edge.start.y).fold(f32::NEG_INFINITY, f32::max);
        near(side.end.y, max_y + 1.5);
        let upper_edge = if has_top {
            for edge in &horizontal {
                near(edge.start.x, side.start.x - 0.5);
                near(edge.end.x, doc.last_section.page_w - doc.last_section.margin_right + 1.5);
            }
            horizontal.iter().map(|edge| edge.start.y).fold(f32::INFINITY, f32::min) - 1.5
        } else {
            view.pages[0]
                .items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { y, .. } => Some(y - 0.5),
                    _ => None,
                })
                .unwrap()
        };
        near(side.start.y, upper_edge);
    }
}

#[test]
fn draw_runs_retain_individual_links_strike_styles_and_underline_colors() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start Link Mark Cross");
    let links = [(0, 5, "Start", "https://start.example/"), (6, 10, "Link", "https://link.example/")];
    for (start, end, _, url) in links {
        change(&mut doc, start, end, &|style| style.link = Some(url.into()));
    }
    change(&mut doc, 11, 15, &|style| style.strike = Some(true));
    change(&mut doc, 16, 21, &|style| style.double_strike = Some(true));
    let items = display::page_display(&doc, &lay(&doc).pages[0], &Default::default());
    for (_, _, word, url) in links {
        let found = items.iter().find_map(|item| match item {
            display::Draw::Glyphs { text, link, .. } if text.contains(word) => Some(link.as_deref()),
            _ => None,
        });
        assert_eq!(found, Some(Some(url)));
    }
    for expected in [display::Stroke::Solid, display::Stroke::Double] {
        assert!(items.iter().any(|item| matches!(item, display::Draw::Line { stroke, .. } if *stroke == expected)));
    }

    let mut doc = Document::from_text("Red Blue");
    let ranges = [(0, 3, Rgb(255, 0, 0)), (4, 8, Rgb(0, 0, 255))];
    for (start, end, color) in ranges {
        change(&mut doc, start, end, &|style| {
            style.underline = Some(Underline::Single);
            style.underline_color = Some(color);
        });
    }
    let items = display::page_display(&doc, &lay(&doc).pages[0], &Default::default());
    for (_, _, expected) in ranges {
        assert!(items.iter().any(|item| matches!(item, display::Draw::Line { color, .. } if *color == expected)));
    }
}

#[test]
fn web_view_grows_to_one_page_and_print_layout_can_handle_extreme_margins() {
    crate::test_fonts();
    let long = Document::from_text(&"text ".repeat(3000));
    let web = layout(&long, &mut LayoutCache::new(), &LayoutOptions { view: ViewMode::Web, web_width: 800.0, ..Default::default() });
    assert_eq!(web.pages.len(), 1);
    assert!(web.pages[0].h > 800.0);

    let mut cramped = Document::from_text("x\ny");
    cramped.last_section.page_w = 1.0;
    cramped.last_section.margin_left = 500.0;
    for block in 0..2 {
        let props = &mut cramped.para_mut(StoryRef::Body, &Path::top(block)).unwrap().props;
        props.indent_left = Some(1e9);
        props.indent_right = Some(1e9);
        props.indent_first = Some(-1e9);
    }
    assert!(!lay(&cramped).pages.is_empty());
}

#[test]
fn a_cached_single_edit_finishes_faster_than_initial_layout() {
    crate::test_fonts();
    let paragraph = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore.\n";
    let mut doc = Document::from_text(&paragraph.repeat(3000));
    let mut cache = LayoutCache::new();
    let options = LayoutOptions::default();
    let start = std::time::Instant::now();
    let initial = layout(&doc, &mut cache, &options);
    let cold = start.elapsed();
    doc.insert_text(&Pos::body(1500, 0), "x", &Default::default()).unwrap();
    let start = std::time::Instant::now();
    let edited = layout(&doc, &mut cache, &options);
    let warm = start.elapsed();
    assert!(!edited.pages.is_empty());
    assert!(warm < cold, "{} pages: initial {cold:?}, after one edit {warm:?}", initial.pages.len());
}

#[test]
fn autofill_chips_use_screen_geometry_and_only_paint_merge_fields() {
    let mut doc = Document::from_text("Dear reader ");
    for (offset, instr, result) in [(12, "PAGEREF no_bookmark", "2"), (5, "MERGEFIELD Name", "«Name»")] {
        let object =
            InlineObject::Field { instr: instr.into(), result: result.into(), locked: false, dirty: false, code: false, form: String::new() };
        doc.insert_object(&Pos::body(0, offset), object, &Default::default()).unwrap();
    }
    let ordinary = lay(&doc);
    let mut cache = LayoutCache::default();
    let layout = layout(&doc, &mut cache, &LayoutOptions { autofill_fields: true, ..Default::default() });
    let field_end = Pos::body(0, 5 + document::para::OBJ.len_utf8());
    assert!(layout.caret(&field_end).unwrap().x < ordinary.caret(&field_end).unwrap().x);
    let options = display::DisplayOptions { autofill_fields: true, ..Default::default() };
    let highlights = |options: &display::DisplayOptions| {
        display::page_display(&doc, &layout.pages[0], options)
            .into_iter()
            .filter_map(|draw| match draw {
                display::Draw::Path { segs, fill: Some(display::Paint::Solid(Rgb(234, 240, 248) | Rgb(218, 232, 251), _)), stroke, .. } => {
                    Some((segs, stroke))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let rects = highlights(&options);
    assert_eq!(rects.len(), 1);
    let position = layout.caret(&Pos::body(0, 5)).unwrap();
    let (outline, stroke) = &rects[0];
    assert!(stroke.is_none());
    let Some(document::graphic::PathSeg::Move(x, _)) = outline.first() else { panic!("missing chip outline") };
    assert!(*x > position.x);
    assert!(highlights(&Default::default()).is_empty());
    let active = display::DisplayOptions { active_autofill_field: Some(display::autofill_field_key("Name")), ..options };
    assert_eq!(highlights(&active)[0].1, Some(Rgb(144, 174, 221)));
}

#[test]
fn autofill_chip_and_preview_keep_authored_character_formatting() {
    let color = Rgb(138, 24, 80);
    let shading = Rgb(255, 233, 153);
    let props = CharProps {
        size: Some(22.),
        color: Some(document::props::TextColor(Some(color))),
        underline: Some(Underline::Single),
        shading: Some(shading),
        ..Default::default()
    };
    for (autofill_fields, expected) in [(true, "Customer name"), (false, "Mara Reyes")] {
        let mut doc = Document::from_text("Dear ");
        doc.insert_object(
            &Pos::body(0, 5),
            InlineObject::Field {
                instr: "MERGEFIELD Customer_name".into(),
                result: "Mara Reyes".into(),
                locked: false,
                dirty: false,
                code: false,
                form: String::new(),
            },
            &props,
        )
        .unwrap();
        let options = LayoutOptions { autofill_fields, ..Default::default() };
        let layout = layout(&doc, &mut LayoutCache::new(), &options);
        let draws = display::page_display(
            &doc,
            &layout.pages[0],
            &display::DisplayOptions {
                autofill_fields,
                active_autofill_field: autofill_fields.then(|| display::autofill_field_key("Customer_name")),
                ..Default::default()
            },
        );
        let mut text = String::new();
        for draw in &draws {
            if let display::Draw::Glyphs { text: run, size, color: ink, .. } = draw
                && *ink == color
            {
                near(*size, 22.);
                text.push_str(run);
            }
        }
        assert_eq!(text, expected);
        assert!(draws.iter().any(|draw| matches!(draw, display::Draw::Line { color: ink, .. } if *ink == color)));
        assert!(draws.iter().any(|draw| matches!(draw, display::Draw::Fill { color: fill, text_bg: true, .. } if *fill == shading)));
        let has_pill = draws.iter().any(|draw| matches!(draw, display::Draw::Path { .. }));
        assert_eq!(has_pill, autofill_fields);
    }
}

#[test]
fn autofill_pills_reserve_padding_on_both_sides() {
    let color = Rgb(138, 24, 80);
    let props = CharProps { color: Some(document::props::TextColor(Some(color))), ..Default::default() };
    let start = Pos::body(0, 5);
    let end = Pos::body(0, 5 + document::para::OBJ.len_utf8());
    let mut doc = Document::from_text("Dear ,");
    let object =
        InlineObject::Field { instr: "MERGEFIELD Name".into(), result: "Name".into(), locked: false, dirty: false, code: false, form: String::new() };
    doc.insert_object(&start, object, &props).unwrap();
    let mut cache = LayoutCache::new();
    let ordinary = layout(&doc, &mut cache, &Default::default());
    let options = LayoutOptions { autofill_fields: true, ..Default::default() };
    let pill = layout(&doc, &mut cache, &options);
    let first_glyph = |view: &DocLayout| {
        display::page_display(&doc, &view.pages[0], &Default::default())
            .into_iter()
            .find_map(|draw| match draw {
                display::Draw::Glyphs { color: ink, glyphs, .. } if ink == color => glyphs.first().copied(),
                _ => None,
            })
            .unwrap()
    };
    let (_, plain_x, plain_y) = first_glyph(&ordinary);
    let (_, pill_x, pill_y) = first_glyph(&pill);
    near(pill_x - plain_x, 3.0);
    near(pill_y, plain_y);
    near(pill.caret(&start).unwrap().x, ordinary.caret(&start).unwrap().x);
    near(pill.caret(&end).unwrap().x - ordinary.caret(&end).unwrap().x, 6.0);
}
