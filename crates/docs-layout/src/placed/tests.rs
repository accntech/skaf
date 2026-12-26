use super::*;

#[test]
fn point_mapping_is_invertible_and_bounds_enclose_each_corner() {
    for d in [Horizontal, Up, Down] {
        let bounds = turn_rect(d, -31., 47., Rect::new(-3., 9., 5., 6.));
        for u in [-3., 2.] {
            for v in [9., 15.] {
                let (a, b) = turn_point(d, -31., 47., u, v);
                assert_eq!(unturn_point(d, -31., 47., a, b), (u, v));
                assert!(a == bounds.x || a == bounds.x + bounds.w);
                assert!(b == bounds.y || b == bounds.y + bounds.h);
            }
        }
    }
}

#[test]
fn moving_nested_clips_also_moves_following_siblings_once() -> Result<(), &'static str> {
    let rect = Rect::new(8., 11., 13., 17.);
    let leaf = Placed::Fill { rect, color: Rgb::WHITE };
    let clip = |items| Placed::Clip { rect, spin: Spin::default(), items };
    let mut root = clip(vec![clip(vec![leaf.clone()]), leaf]);
    root.turn(Up, 5., 28.);
    root.translate(2., -4.);
    let Placed::Clip { items, .. } = &root else { return Err("missing nested clip in test scene") };
    let Placed::Clip { items: children, .. } = &items[0] else { return Err("missing nested clip in test scene") };
    for item in [&root, &items[0], &children[0], &items[1]] {
        assert_eq!(item.vertical_span(), (3., 16.));
    }
    Ok(())
}
