use super::*;

#[test]
fn image_drag_uses_the_source_proportions_and_stays_in_bounds() {
    let drag = Drag {
        kind: DragKind::Place,
        from: [550., 70.],
        initial: [360., 70., 600., 190.],
    };
    assert_eq!(
        resized(drag, [596., 140.], [600., 800.], false),
        [550., 70., 600., 95.]
    );
    assert_eq!(
        resized(drag, [596., 140.], [600., 800.], true),
        [550., 70., 596., 140.]
    );
}

#[test]
fn default_image_placement_keeps_aspect_ratio_and_stays_on_page() {
    let rect = image_box([599., 797.], [300., 150.], [600., 800.]);
    assert_eq!(rect, [360., 680., 600., 800.]);
    assert_eq!(dimensions(rect), [240., 120.]);
}

#[test]
fn corner_resize_keeps_opposite_corner_and_aspect_ratio() {
    let drag = Drag {
        kind: DragKind::Resize(0),
        from: [35., 60.],
        initial: [35., 60., 155., 120.],
    };
    let rect = resized(drag, [15., 20.], [400., 400.], false);
    assert_eq!(rect[2..], [155., 120.]);
    assert_eq!(dimensions(rect)[0] / dimensions(rect)[1], 2.);
    assert_eq!(rect[0], 0.);
}

#[test]
fn wrapping_warns_about_new_text_collisions_but_ignores_touching_lines() {
    let old = [4., 10., 24., 21.];
    let neighbor = [4., 21., 36., 35.];
    assert!(!super::super::grows_into(old, old, neighbor));
    assert!(!super::super::grows_into(
        old,
        [4., 10., 42., 21.5],
        neighbor
    ));
    assert!(super::super::grows_into(old, [4., 10., 42., 32.], neighbor));
    assert!(!super::super::grows_into(
        old,
        [40., 12., 67., 30.],
        neighbor
    ));
}

#[test]
fn field_overlap_requires_area_and_not_just_a_touching_edge() {
    assert!(intersects([0., 0., 10., 10.], [9., 9., 20., 20.]));
    assert!(!intersects([0., 0., 10., 10.], [10., 0., 20., 10.]));
}
