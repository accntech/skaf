use super::*;
use document::PartKind;
use document::para::{Anchor, Float, GroupChild, ShapeKind, Wrap};

fn box_part(doc: &mut Document, content: &str) -> u32 {
    let paragraph = Paragraph::with_text(content, Default::default());
    doc.add_part(PartKind::TextBox, vec![document::para_block(paragraph)])
}

fn box_shape(id: u32, width: f32, height: f32, anchor: Float) -> InlineObject {
    InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: width,
        h: height,
        fill: None,
        stroke: None,
        stroke_width: 0.75,
        float: anchor,
        story: Some(id),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    }
}

pub(super) fn text_box_at(doc: &mut Document, at: &Pos, content: &str, width: f32, height: f32, anchor: Float) -> u32 {
    let id = box_part(doc, content);
    doc.insert_object(at, box_shape(id, width, height, anchor), &Default::default()).unwrap();
    id
}

pub(super) fn text_box(doc: &mut Document, offset: usize, content: &str, width: f32, height: f32, anchor: Float) -> u32 {
    text_box_at(doc, &Pos::body(0, offset), content, width, height, anchor)
}

pub(super) fn box_rect(view: &DocLayout, id: u32) -> Rect {
    for item in &view.pages[0].items {
        if let Placed::Object { rect, text_box: Some(story), .. } = item
            && *story == id
        {
            return *rect;
        }
    }
    panic!("missing text box {id}");
}

fn items_with_initial(draws: impl IntoIterator<Item = display::Draw>) -> Option<(f32, bool, bool)> {
    draws.into_iter().find_map(|item| match item {
        display::Draw::Rotated { spin, items, .. }
            if items.iter().any(|draw| matches!(draw, display::Draw::Glyphs { text, .. } if text.contains("Rotated"))) =>
        {
            Some((spin.deg, spin.flip_h(), spin.flip_v()))
        }
        _ => None,
    })
}

#[test]
fn text_boxes_rotate_text_without_mirroring_letters_in_both_drawing_paths() {
    for (rotation, horizontal, vertical, expected) in [
        (0.0, false, false, None),
        (30.0, false, false, Some((30.0, false, false))),
        (0.0, true, false, None),
        (0.0, false, true, Some((180.0, false, false))),
    ] {
        let mut doc = Document::from_text("Body text.");
        let float = Float { wrap: Wrap::Square, x: 20.0, y: 20.0, rot: rotation, flip_h: horizontal, flip_v: vertical, ..Default::default() };
        text_box(&mut doc, 0, "Rotated words", 140.0, 50.0, float);
        let view = lay(&doc);
        let page = &view.pages[0];
        assert_eq!(items_with_initial(display::page_display(&doc, page, &Default::default())), expected);
        if rotation == 30.0 {
            let exporter = display::ItemDisplay::new(&doc, page);
            let individual = page.items.iter().flat_map(|item| exporter.draws(item, &Default::default()));
            assert_eq!(items_with_initial(individual), expected);
        }
    }
}

fn center(rect: Rect) -> Point {
    Point::new(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
}

#[test]
fn editing_a_text_box_includes_empty_interior_and_respects_body_text() {
    crate::test_fonts();
    let mut doc = Document::from_text("Before after");
    let id = text_box(&mut doc, 7, "Inside the box", 144.0, 72.0, Float::default());
    let view = lay(&doc);
    let frame = box_rect(&view, id);
    let story = StoryRef::part(id);
    assert!((frame.w - 144.0).abs() < 0.5 && (frame.h - 72.0).abs() < 0.5);
    for probe in [Point::new(frame.x + 20.0, frame.y + 10.0), Point::new(frame.right() - 4.0, frame.bottom() - 4.0)] {
        assert_eq!(view.story_at(0, probe.x, probe.y), Some(story));
        assert_eq!(view.hit(0, probe.x, probe.y, story).map(|pos| pos.story), Some(story));
    }
    let beside = view.caret(&Pos::body(0, 2)).unwrap();
    assert_eq!(view.story_at(0, beside.x, beside.top + beside.height * 0.5), Some(StoryRef::Body));
    assert_ne!(view.story_at(0, frame.right() + 8.0, frame.y + 10.0), Some(story));
    let editing = view.caret(&Pos::new(story, Path::top(0), 0)).unwrap();
    assert!(frame.contains(Point::new(editing.x, editing.top)));

    let mut doc = Document::from_text("Hi");
    let background = Float { wrap: Wrap::BehindText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
    let id = text_box(&mut doc, 0, "Behind", 200.0, 150.0, background);
    let view = lay(&doc);
    let frame = box_rect(&view, id);
    let text = view.caret(&Pos::body(0, 0)).unwrap();
    assert!(frame.contains(Point::new(text.x + 2.0, text.top + 2.0)));
    assert_eq!(view.story_at(0, text.x + 2.0, text.top + text.height * 0.5), Some(StoryRef::Body));
    assert_eq!(view.story_at(0, frame.right() - 10.0, frame.bottom() - 10.0), Some(StoryRef::part(id)));
}

#[test]
fn object_handles_distinguish_a_text_box_border_from_editable_text() {
    crate::test_fonts();
    let mut doc = Document::from_text("Words before the objects.");
    let id = text_box(&mut doc, 0, "Inside", 144.0, 72.0, Float::default());
    doc.insert_object(&Pos::body(0, 0), rect_shape(60.0, 40.0, Float::default()), &Default::default()).unwrap();
    let view = lay(&doc);
    let frame = box_rect(&view, id);
    let middle = center(frame);
    let edge = view.object_at(0, frame.x + 1.0, middle.y, 4.0).unwrap();
    assert_eq!(edge.text_box, Some(id));
    assert_eq!(view.object(&edge.pos(), 0).map(|object| object.rect), Some(frame));
    assert_eq!(view.text_box(id, 5).map(|object| object.rect), Some(frame));
    assert!(view.object_at(0, middle.x, middle.y, 4.0).is_none());
    let rect = view.find_object(0, |object| object.text_box.is_none()).unwrap().rect;
    let shape = center(rect);
    let grabbed = view.object_at(0, shape.x, shape.y, 4.0).unwrap();
    assert_eq!((grabbed.off, grabbed.text_box, grabbed.floating()), (0, None, false));
    let words = view.caret(&Pos::body(0, 10)).unwrap();
    assert!(view.object_at(0, words.x, words.top + 2.0, 4.0).is_none());
}

fn scanned_form(wrap: Wrap, image_order: u32, rotation: f32) -> (DocLayout, u32) {
    let mut doc = Document::from_text("Form");
    let anchor = |order| Float { wrap, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, z: order, ..Default::default() };
    let image = InlineObject::Image {
        media: "form".into(),
        w: 300.0,
        h: 400.0,
        alt: String::new(),
        float: anchor(image_order),
        crop: [0.0; 4],
        ole: None,
        fx: Default::default(),
    };
    let start = Pos::body(0, 0);
    doc.insert_object(&start, image, &Default::default()).unwrap();
    let id = text_box(&mut doc, 0, "Name", 200.0, 100.0, Float { x: 50.0, y: 150.0, rot: rotation, ..anchor(2) });
    (lay(&doc), id)
}

#[test]
fn clicking_a_layered_form_chooses_the_top_visible_element_including_rotated_text() {
    for wrap in [Wrap::InFrontOfText, Wrap::BehindText] {
        for priority in [1, 3] {
            let (view, id) = scanned_form(wrap, priority, 0.0);
            let frame = box_rect(&view, id);
            let pt = center(frame);
            let hit = view.object_at(0, pt.x, pt.y, 4.0);
            if priority == 3 {
                assert_eq!(hit.map(|object| object.text_box), Some(None));
            } else {
                assert!(hit.is_none());
                assert_eq!(view.story_at(0, pt.x, pt.y), Some(StoryRef::part(id)));
                if wrap == Wrap::InFrontOfText {
                    assert_eq!(view.object_at(0, frame.x + 1.0, pt.y, 4.0).map(|object| object.text_box), Some(Some(id)));
                    assert_eq!(view.object_at(0, pt.x, frame.y - 40.0, 4.0).map(|object| object.text_box), Some(None));
                }
            }
        }
    }
    let (view, id) = scanned_form(Wrap::InFrontOfText, 1, 90.0);
    let frame = box_rect(&view, id);
    let mut pt = center(frame);
    pt.y += 80.0;
    assert!(!frame.contains(pt));
    assert!(view.object_at(0, pt.x, pt.y, 4.0).is_none());
    let story = StoryRef::part(id);
    assert_eq!(view.story_at(0, pt.x, pt.y), Some(story));
    assert_eq!(view.hit(0, pt.x, pt.y, story).map(|pos| pos.story), Some(story));
}

#[test]
fn text_box_height_limits_visible_lines_but_a_tiny_box_can_show_one() {
    crate::test_fonts();
    let content = "The quick brown fox jumps over the lazy dog. ".repeat(12);
    for height in [18.0, 72.0, 1500.0] {
        let mut doc = Document::from_text("Body");
        let id = text_box(&mut doc, 0, &content, 144.0, height, Float::default());
        let view = lay(&doc);
        let frame = box_rect(&view, id);
        let mut shown = 0;
        let mut total = 0;
        for item in &view.pages[0].items {
            if let Placed::Lines { story: StoryRef(Some(part)), para, l0, l1, .. } = item
                && *part == id
            {
                shown += l1 - l0;
                total += para.lines.len();
                assert!(item.vertical_span().1 <= frame.bottom() + 0.5 || shown == 1);
            }
        }
        match height as u32 {
            18 => assert_eq!(shown, 1),
            72 => {
                assert!(shown >= 2 && shown < total);
                assert_ne!(view.story_at(0, frame.x + 20.0, frame.bottom() + 6.0), Some(StoryRef::part(id)));
            }
            1500 => assert_eq!(shown, total),
            _ => panic!("unexpected text-box test case"),
        }
    }
}

fn group_at(rect: Rect, parts: Vec<(Rect, u32)>) -> Placed {
    Placed::Object {
        rect,
        spin: Default::default(),
        story: StoryRef::part(1),
        path: Path::top(0),
        off: 0,
        text_box: None,
        wrap: Default::default(),
        origin: Default::default(),
        group_boxes: parts,
    }
}

#[test]
fn an_editable_text_box_inside_a_group_uses_its_relative_geometry() {
    crate::test_fonts();
    let mut doc = Document::from_text("Body text");
    let id = box_part(&mut doc, "Inside");
    let group = InlineObject::Group {
        w: 200.0,
        h: 100.0,
        ch_w: 200.0,
        ch_h: 100.0,
        canvas: None,
        float: Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Page, v_rel: Anchor::Page, x: 100.0, y: 300.0, ..Default::default() },
        children: vec![
            GroupChild { link: None, x: 0.0, y: 0.0, obj: rect_shape(200.0, 30.0, Float::default()) },
            GroupChild { link: None, x: 0.0, y: 40.0, obj: box_shape(id, 200.0, 60.0, Float::default()) },
        ],
    };
    doc.insert_object(&Pos::body(0, 0), group, &Default::default()).unwrap();
    let view = lay(&doc);
    let p = &view.pages[0];
    let (group, boxes) = p
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Object { rect, group_boxes, .. } => Some((rect, group_boxes)),
            _ => None,
        })
        .unwrap();
    assert_eq!((group.x, group.y), (100.0, 300.0));
    assert_eq!(boxes, &[(Rect::new(0.0, 40.0, 200.0, 60.0), id)]);
    assert_eq!(view.story_at(0, 200.0, 370.0), Some(StoryRef::part(id)));
    assert_eq!(view.object_at(0, 200.0, 370.0, 4.0), None);
    assert_eq!(view.text_box_story(id, 0), Some(StoryRef::Body));
    assert_ne!(view.story_at(0, 200.0, 315.0), Some(StoryRef::part(id)));
    for y in [315.0, 340.5] {
        let selected = view.object_at(0, 200.0, y, 4.0).unwrap();
        assert_eq!((selected.path, selected.text_box), (Path::top(0), None));
    }
}

#[test]
fn grouped_text_box_coordinates_rotate_and_topmost_boxes_receive_hits() {
    let relative = Rect::new(0.0, 40.0, 200.0, 60.0);
    let mut rotated = group_at(Rect::new(0.0, 0.0, 200.0, 100.0), vec![(relative, 7)]);
    rotated.turn(TextDirection::Down, 300.0, 50.0);
    let Placed::Object { rect, group_boxes, .. } = &rotated else { panic!("expected a placed shape group") };
    let point = group_boxes[0].0;
    let placed = Rect::new(rect.x + point.x, rect.y + point.y, point.w, point.h);
    assert_eq!(placed, crate::placed::turn_rect(TextDirection::Down, 300.0, 50.0, relative));
    let header = group_at(Rect::new(100.0, 30.0, 200.0, 100.0), vec![(relative, 7)]);
    let view = DocLayout { pages: vec![Page { header: vec![header], ..Default::default() }], ..Default::default() };
    assert_eq!(view.header_footer_text_box_at(0, 150.0, 100.0), Some(7));
    assert_eq!(view.header_footer_text_box_at(0, 150.0, 40.0), None);

    let a = Rect::new(0.0, 0.0, 100.0, 100.0);
    let b = Rect::new(50.0, 50.0, 100.0, 100.0);
    let group = group_at(Rect::new(100.0, 100.0, 150.0, 150.0), vec![(a, 3), (b, 4)]);
    let page = Page { items: vec![group.clone()], header: vec![group], ..Default::default() };
    let view = DocLayout { pages: vec![page], ..Default::default() };
    for (coordinate, id) in [(110.0, 3), (175.0, 4), (240.0, 4)] {
        assert_eq!(view.story_at(0, coordinate, coordinate), Some(StoryRef::part(id)));
    }
    assert_eq!(view.header_footer_text_box_at(0, 175.0, 175.0), Some(4));
}

fn part_paragraph(doc: &mut Document, kind: PartKind, content: &str) -> u32 {
    doc.add_part(kind, vec![document::para_block(Paragraph::with_text(content, Default::default()))])
}

fn box_at_story_end(doc: &mut Document, story: u32, label: &str, width: f32, height: f32, anchor: Float) -> u32 {
    let end = doc.end_of(StoryRef::part(story));
    text_box_at(doc, &end, label, width, height, anchor)
}

#[test]
fn editable_text_boxes_are_placed_and_reachable_in_every_story() {
    crate::test_fonts();
    let mut doc = Document::from_text("Body paragraph.\nBody paragraph.\nBody paragraph.\nBody paragraph.\n");
    let header = part_paragraph(&mut doc, PartKind::Header, "Header");
    let footer = part_paragraph(&mut doc, PartKind::Footer, "Footer");
    doc.last_section.headers.default = Some(header);
    doc.last_section.footers.default = Some(footer);
    let inline = box_at_story_end(&mut doc, header, "Header text", 100.0, 30.0, Float::default());
    let high = box_at_story_end(&mut doc, header, "Page header", 100.0, 40.0, page_float(400.0, 20.0));
    let low = box_at_story_end(&mut doc, footer, "Page footer", 100.0, 30.0, page_float(300.0, 740.0));
    let table = Table::new(1, 1, 300.0);
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
    let cell = Pos::new(StoryRef::Body, Path(vec![1, 0, 0, 0]), 0);
    let in_cell = text_box_at(&mut doc, &cell, "In cell", 120.0, 30.0, Float::default());
    let note = footnote(&mut doc, &Pos::body(0, 4), "Note: ");
    let in_note = box_at_story_end(&mut doc, note, "In note", 120.0, 30.0, Float::default());
    let view = lay(&doc);
    let page = &view.pages[0];
    for id in [inline, high, low, in_cell, in_note] {
        let story = StoryRef::part(id);
        assert!(
            page.header
                .iter()
                .chain(&page.footer)
                .chain(&page.items)
                .any(|item| matches!(item, Placed::Lines { story: found, .. } if *found == story))
        );
        assert!(view.caret(&doc.start_of(story)).is_some());
    }
    for (id, point) in [(high, (400.0, 20.0)), (low, (300.0, 740.0))] {
        assert_eq!(view.text_box(id, 0).map(|object| (object.rect.x, object.rect.y)), Some(point));
    }
    assert!(page.header.iter().any(|item| matches!(item, Placed::Shape { rect, .. } if rect.x == 400.0)));
    let inline_rect = view.text_box(inline, 0).unwrap().rect;
    assert_eq!(view.header_footer_text_box_at(0, inline_rect.x + 5.0, inline_rect.y + 5.0), Some(inline));
}

#[test]
fn notes_from_box_text_are_numbered_in_reading_order_and_placed_with_body_notes() {
    crate::test_fonts();
    let mut doc = Document::from_text(&"Body text line.\n".repeat(30));
    let id = text_box_at(&mut doc, &Pos::body(2, 0), "Box text", 144.0, 40.0, Float::default());
    let at = doc.end_of(StoryRef::part(id));
    let first = footnote(&mut doc, &at, "Box note");
    let second = footnote(&mut doc, &Pos::body(5, 4), "Body note");
    let view = lay(&doc);
    let a = view.caret(&doc.start_of(StoryRef::part(first))).unwrap();
    let b = view.caret(&doc.start_of(StoryRef::part(second))).unwrap();
    assert_eq!((a.page, b.page), (0, 0));
    assert!(a.top > 600.0 && a.top < b.top);
    let numbers = note_info(&doc, HideDeleted::default(), &Default::default());
    assert_eq!([first, second].map(|id| numbers.get(&id).map(|entry| entry.label.0)), [Some(1), Some(2)]);
}

fn nested_boxes(depth: usize, children: usize) -> Document {
    let mut doc = Document::from_text("Body");
    let levels: Vec<_> = (0..depth).map(|index| box_part(&mut doc, &format!("Level {index}"))).collect();
    for (index, &id) in levels.iter().enumerate() {
        let next = levels.get(index + 1).copied().unwrap_or(id);
        let at = doc.start_of(StoryRef::part(id));
        for _ in 0..children {
            doc.insert_object(&at, box_shape(next, 40.0, 20.0, Float::default()), &Default::default()).unwrap();
        }
    }
    doc.insert_object(&Pos::body(0, 0), box_shape(levels[0], 40.0, 20.0, Float::default()), &Default::default()).unwrap();
    doc
}

#[test]
fn cyclic_and_fanned_out_text_boxes_have_bounded_layout_and_enumeration() {
    crate::test_fonts();
    assert_eq!(lay(&nested_boxes(1, 30)).text_boxes, 1);
    let doc = nested_boxes(5, 30);
    assert!(lay(&doc).text_boxes <= 1 + document::BoxBudget::MAX_NESTED);
    let mut visits = 0;
    doc.objects_in_reading_order(&mut |_| visits += 1);
    assert!(visits < 5000);
}

#[test]
fn normally_nested_and_many_independent_text_boxes_remain_readable() {
    crate::test_fonts();
    let mut doc = Document::from_text("Body");
    let outer = text_box(&mut doc, 0, "Outer ", 300.0, 200.0, Float::default());
    let inner = box_at_story_end(&mut doc, outer, "Inner", 120.0, 40.0, Float::default());
    let view = lay(&doc);
    assert_eq!(view.text_boxes, 2);
    assert!(view.caret(&doc.start_of(StoryRef::part(inner))).is_some());

    let mut doc = Document::from_text(&format!("Paragraph with a box.{}", "\n".repeat(399)));
    let parts: Vec<_> =
        (0..400).map(|block| text_box_at(&mut doc, &Pos::body(block, 0), &format!("Box {block}"), 100.0, 30.0, Float::default())).collect();
    let header = part_paragraph(&mut doc, PartKind::Header, "Top");
    doc.last_section.headers.default = Some(header);
    let repeating = box_at_story_end(&mut doc, header, "Header box", 100.0, 30.0, Float::default());
    let view = lay(&doc);
    assert!(view.pages.len() >= 10);
    for id in parts {
        assert!(view.caret(&doc.start_of(StoryRef::part(id))).is_some(), "{id}");
    }
    for page in &view.pages {
        assert!(page.header.iter().any(|item| matches!(item, Placed::Lines { story: StoryRef(Some(id)), .. } if *id == repeating)));
    }
}
