use super::*;
use display::Draw;
use skaf_docs_model::effects::{Shadow, ShapeEffects};
use skaf_docs_model::para::{Anchor, Float, GroupChild, ShapeKind, Wrap};
use skaf_docs_model::props::LineSpacing;
use skaf_docs_model::wrap::WrapPolygon;

#[test]
fn japanese_prohibited_line_starters_are_applied_only_at_automatic_breaks() {
    let content = "漢っ漢ゃ漢ー漢ッ漢ャ漢ゕ漢ヶ漢ㇺ漢ｯ漢ｬ漢ｰ漢";
    let chars = "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿｧｨｩｪｫｬｭｮｯーｰ";
    let mut doc = Document::new();
    doc.last_section.page_w = 214.0;
    for (text, manual) in [(content, false), ("漢字を読む\n」確認", true)] {
        doc.body = vec![skaf_docs_model::para_block(Paragraph::with_text(text, Default::default()))];
        let layout = lay(&doc);
        let starts = layout
            .pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|item| match item {
                Placed::Lines { para, l0, l1, .. } => Some(para.lines[*l0..*l1].iter().map(|line| (line.start, line.end))),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>();
        assert!(starts.len() > 1);
        if manual {
            assert_eq!(starts.len(), 2);
            assert_eq!(starts[0].1, LineEnd::LineBreak);
            assert_eq!(starts[1].0, text.find('」').unwrap());
        } else {
            assert!(starts.iter().all(|(offset, _)| !chars.contains(text[*offset..].chars().next().unwrap())));
        }
    }
}

fn shape(kind: ShapeKind, w: f32, h: f32, anchor: Float) -> InlineObject {
    let mut obj = rect_shape(w, h, Float { h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: 9.0, ..anchor });
    if let InlineObject::Shape { kind: ty, .. } = &mut obj {
        *ty = kind;
    }
    obj
}

fn flow_document(text: &str, mode: u32, spacing: Option<LineSpacing>, objects: impl IntoIterator<Item = InlineObject>) -> Document {
    let mut doc = Document::from_text(text);
    doc.settings.compat_mode = Some(mode);
    let style = Arc::make_mut(&mut doc.styles);
    style.default_chr.font = Some(WRAP_TEST_FONT.into());
    style.default_para.line_spacing = spacing;
    let mut at = Pos::body(0, 0);
    for object in objects {
        at = doc.insert_object(&at, object, &Default::default()).unwrap();
    }
    doc
}

fn bands(layout: &DocLayout) -> Vec<(f32, f32, f32, f32)> {
    let lines = layout.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, path, .. } if path.0.as_slice() == [0] => Some(&para.lines),
            _ => None,
        })
        .unwrap();
    lines.iter().map(|line| (line.top, line.top + line.height, line.left, line.right)).collect()
}

#[test]
fn rotated_square_wrap_uses_ink_bounds_for_flow_and_hit_testing() {
    let text = "Words fit on the side of the rectangle. ".repeat(34);
    let render = |angle| {
        let object = shape(ShapeKind::Rectangle, 140.0, 48.0, Float { wrap: Wrap::Square, rot: angle, y: 41.0, ..Default::default() });
        let doc = flow_document(&text, 15, None, [object]);
        let layout = lay(&doc);
        let draw = display::page_display(&doc, &layout.pages[0], &Default::default());
        let is_drawn = draw.iter().any(|item| matches!(item, Draw::Rotated { .. }));
        let max = bands(&layout).iter().map(|row| row.2).reduce(f32::max).unwrap();
        (layout, is_drawn, max)
    };
    let (plain, no_rotation, basic) = render(0.0);
    let (rotated, angle, expanded) = render(30.0);
    let at = Pos::body(0, 0);
    let pivot = rotated.object(&at, 0).unwrap();
    let bounds = pivot.bounds();
    assert_eq!(pivot.rect, plain.object(&at, 0).unwrap().rect);
    assert!(expanded > basic && expanded >= bounds.right() - pivot.origin.x);
    assert!(angle && !no_rotation);
    assert!((bounds.w - (140.0 * 30.0f32.to_radians().cos() + 24.0)).abs() < 0.01);
    let rect = pivot.rect;
    assert!(rotated.object_at(0, rect.right() - 2.0, rect.y + 2.0, 0.0).is_none());
    assert!(rotated.object_at(0, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0, 0.0).is_some());
}

#[test]
fn a_rotated_group_repositions_its_members_and_preserves_each_shadow_mode() {
    let mut children = Vec::new();
    for (x, rotation, with_shape) in [(0.0, 0.0, false), (62.0, 12.0, true)] {
        let mut obj = rect_shape(62.0, 36.0, Float { rot: rotation, ..Default::default() });
        let InlineObject::Shape { effects, .. } = &mut obj else { unreachable!() };
        *effects = ShapeEffects { shadow: Some(Shadow { angle: 0.0, rot_with_shape: with_shape, ..Default::default() }), ..Default::default() };
        children.push(GroupChild { x, y: 0.0, obj });
    }
    let float =
        Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 99.0, y: 98.0, rot: 90.0, ..Default::default() };
    let group = InlineObject::Group { w: 124.0, h: 36.0, ch_w: 124.0, ch_h: 36.0, float, children, canvas: None };
    let doc = flow_document("Text beneath the group", 15, None, [group]);
    let layout = lay(&doc);
    let object = layout.object(&Pos::body(0, 0), 0).unwrap();
    assert_eq!(object.spin.deg, 90.0);
    let g = object.rect;
    let center = (g.x + 62.0, g.y + 18.0);
    let parts = layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Shape { rect, spin, .. } => Some((*rect, spin.deg)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(parts.len(), 2);
    for ((rect, turn), (dy, expected)) in parts.into_iter().zip([(-31.0, 90.0), (31.0, 102.0)]) {
        assert!((rect.x + rect.w / 2.0 - center.0).abs() < 0.01);
        assert!((rect.y + rect.h / 2.0 - center.1 - dy).abs() < 0.01);
        assert_eq!(turn, expected);
    }
    let draws = display::page_display(&doc, &layout.pages[0], &Default::default());
    let angles = draws
        .iter()
        .filter_map(|item| match item {
            Draw::Rotated { items, .. } => items.iter().find_map(|inner| match inner {
                Draw::Shape { effects, .. } => effects.shadow.map(|shadow| shadow.angle),
                _ => None,
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(angles, [270.0, 0.0]);
    assert!(layout.object_at(0, g.x + 5.0, center.1, 0.0).is_none());
    assert!(layout.object_at(0, center.0, center.1 - 50.0, 0.0).is_some());
}

fn contour(kind: ShapeKind, w: f32, h: f32, f: Float) -> Vec<(f32, f32, f32, f32)> {
    let text = "A passage flows around the foreground shape. ".repeat(40);
    bands(&lay(&flow_document(&text, 15, None, [shape(kind, w, h, f)])))
}

#[test]
fn legacy_vertical_clearance_applies_to_square_wrapping_and_modern_modes_apply_it_to_every_wrap() {
    let text = "Rows sit above and below the figure. ".repeat(36);
    let probe = |mode, wrap, distance| {
        let attrs = Float { wrap, y: 61.0, dist_top: distance, dist_bottom: distance, ..Default::default() };
        let doc = flow_document(&text, mode, None, [shape(ShapeKind::Rectangle, 468.0, 96.0, attrs)]);
        let lay = lay(&doc);
        let tops = bands(&lay);
        let boundary = tops.partition_point(|line| line.0 < 61.0);
        (boundary, tops[boundary].0)
    };
    for mode in [14, 15] {
        for wrap in [Wrap::Square, Wrap::Tight, Wrap::Through] {
            let near = probe(mode, wrap, 0.0);
            let far = probe(mode, wrap, 22.0);
            if mode == 14 && wrap != Wrap::Square {
                assert_eq!(near, far);
            } else {
                assert!(far.0 < near.0 && far.1 > near.1 + 10.0);
            }
        }
    }
}

#[test]
fn tight_and_through_clear_full_width_obstacles_at_the_next_line_slot() {
    let text = "Text will flow around the obstacle. ".repeat(400);
    let math = |wrap, spacing, boxes: &[(f32, f32, f32)]| {
        let objects = boxes.iter().map(|&(y, width, height)| shape(ShapeKind::Rectangle, width, height, Float { wrap, y, ..Default::default() }));
        let doc = flow_document(&text, 15, Some(spacing), objects);
        bands(&lay(&doc)).into_iter().map(|span| span.0).collect::<Vec<_>>()
    };
    for spacing in [LineSpacing::minimum(20.0), LineSpacing::minimum(5.0), LineSpacing::fixed(14.0), LineSpacing::Multiple(1.5)] {
        let y = 100.0;
        let before = math(Wrap::Square, spacing, &[(y, 468.0, 100.0)]).into_iter().take_while(|t| *t < y).collect::<Vec<_>>();
        let pitch = before[2] - before[1];
        let last = *before.last().unwrap();
        let clear = |w, h, wrap| math(wrap, spacing, &[(y, w, h)]).into_iter().find(|top| *top >= y + h - 0.01).unwrap();
        for h in [100.0, 100.0 + pitch * 0.4, 100.0 + pitch * 0.9, 100.0 + 3.0 * pitch + 1.0, 70.0 * pitch + 3.0] {
            let slot = last + ((y + h - last) / pitch - 0.001).ceil() * pitch;
            assert!((clear(468.0, h, Wrap::Square) - (y + h)).abs() < 0.5);
            for wrap in [Wrap::Tight, Wrap::Through] {
                assert!((clear(468.0, h, wrap) - slot).abs() < 0.5);
            }
        }
        let h = 100.0 + pitch * 0.4;
        let slot = last + ((y + h - last) / pitch - 0.001).ceil() * pitch;
        assert!((clear(430.0, h, Wrap::Tight) - slot).abs() < 0.5);
        assert!((clear(430.0, h, Wrap::Square) - (y + h)).abs() < 0.5);
    }
    let stacked = (0..6).map(|i| (82.0 * i as f32, 468.0, 82.0)).collect::<Vec<_>>();
    let after = math(Wrap::Tight, LineSpacing::fixed(8.0), &stacked);
    assert!((491.99..500.0).contains(&after[0]));
}

#[test]
fn tight_and_through_wrap_follow_the_curve_of_an_ellipse() {
    let shape_bands = |wrap| contour(ShapeKind::Ellipse, 160.0, 160.0, Float { wrap, ..Default::default() });
    let square = shape_bands(Wrap::Square);
    let tight = shape_bands(Wrap::Tight);
    assert_eq!(tight, shape_bands(Wrap::Through));
    assert!(square.iter().take_while(|line| line.0 < 160.0).all(|line| line.2 >= 168.99));
    let mut touches = [false; 3];
    for &(top, bottom, left, right) in tight.iter().take_while(|line| line.0 < 160.0) {
        let nearest = 80.0_f32.clamp(top, bottom);
        let radius = (6400.0 - (nearest - 80.0).powi(2)).max(0.0).sqrt() + 9.0;
        assert!(right <= 81.5 - radius || left >= 78.5 + radius);
        if left > 60.0 {
            if top < 1.0 {
                touches[0] = left <= 83.0 + radius && left < 159.0;
            }
            if top > 140.0 {
                touches[1] |= left <= 83.0 + radius && left < 159.0;
            }
            if (65.0..80.0).contains(&top) {
                touches[2] = left >= 160.0;
            }
        }
    }
    assert_eq!(touches, [true; 3]);
}

#[test]
fn the_width_of_an_empty_line_beside_a_float_obeys_the_compatibility_minimum() {
    for mode in [14, 15] {
        for wrap in [Wrap::Square, Wrap::Tight, Wrap::Through] {
            let minimum = if mode == 14 && wrap != Wrap::Square { 9.0 } else { 18.0 };
            for (free, expected) in [(minimum - 0.1, 0), (minimum + 0.1, 7)] {
                let occupied = 468.0 - 9.0 - free;
                let object = shape(ShapeKind::Rectangle, occupied, 201.0, Float { wrap, ..Default::default() });
                let mut doc = flow_document("", mode, None, [object]);
                doc.body.extend((0..6).map(|_| skaf_docs_model::para_block(Paragraph::new())));
                let layout = lay(&doc);
                let count = layout.pages[0]
                    .items
                    .iter()
                    .filter(|entry| matches!(entry, Placed::Lines { para, .. } if para.lines[0].left >= occupied + 8.99))
                    .count();
                assert_eq!(count, expected, "{mode} {wrap:?} {free}");
            }
        }
    }
}

#[test]
fn mirrored_and_rotated_wrap_polygons_move_to_the_correct_side() {
    let half = WrapPolygon::new(true, [(0, 0), (10_800, 0), (10_800, 21_600), (0, 21_600)]).map(Arc::new);
    for (wrap, rot, flip, wanted) in [
        (Wrap::Square, 0.0, false, vec![(209, 468)]),
        (Wrap::Tight, 0.0, false, vec![(109, 468)]),
        (Wrap::Tight, 180.0, false, vec![(0, 91), (209, 468)]),
        (Wrap::Tight, 0.0, true, vec![(0, 91), (209, 468)]),
    ] {
        let f = Float { wrap, rot, flip_h: flip, wrap_polygon: half.clone(), ..Default::default() };
        let spans = contour(ShapeKind::Rectangle, 200.0, 100.0, f);
        let first = spans.into_iter().take_while(|span| span.0 < 1.0).map(|span| (span.2.round() as i32, span.3.round() as i32)).collect::<Vec<_>>();
        assert_eq!(first, wanted);
    }
}

#[test]
fn left_right_and_largest_side_wrap_modes_use_the_corresponding_line_band() {
    use skaf_docs_model::para::WrapText;
    let positions = |wrap, x, side| {
        contour(ShapeKind::Rectangle, 100.0, 100.0, Float { wrap, wrap_text: side, x, ..Default::default() })
            .into_iter()
            .take_while(|row| row.0 < 100.0)
            .collect::<Vec<_>>()
    };
    for wrap in [Wrap::Square, Wrap::Tight] {
        let both = positions(wrap, 180.0, WrapText::BothSides);
        assert!(both.iter().any(|row| row.2 == 0.0) && both.iter().any(|row| row.2 >= 288.0));
        for side in [WrapText::Left, WrapText::Right] {
            let selected = positions(wrap, 180.0, side);
            assert!(!selected.is_empty());
            if side == WrapText::Left {
                assert!(selected.iter().all(|row| row.2 == 0.0 && row.3 <= 172.0));
            } else {
                assert!(selected.iter().all(|row| row.2 >= 288.0));
            }
        }
    }
    for (x, expected) in [(98.0, WrapText::Right), (266.0, WrapText::Left)] {
        assert_eq!(positions(Wrap::Square, x, WrapText::Largest), positions(Wrap::Square, x, expected));
    }
}
