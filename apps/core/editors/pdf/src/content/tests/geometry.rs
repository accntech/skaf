use super::*;

#[test]
fn image_drag_uses_the_source_proportions_and_stays_in_bounds() {
    let drag = Drag {
        kind: DragKind::Place,
        from: [550., 70.],
        initial: super::super::BoxFrame::from_rect([360., 70., 600., 190.]),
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
        initial: super::super::BoxFrame::from_rect([35., 60., 155., 120.]),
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

#[test]
fn picture_rotation_works_on_full_page_scans_and_keeps_qr_resize_square() {
    use super::super::BoxFrame;
    let page = [600., 800.];
    let snap = crate::alignment::Settings::default().snap(page, 1.);
    let scan = BoxFrame::from_rect([0., 0., 600., 800.]);
    let knob = scan.rotation_handle(1., page).1;
    assert!(super::super::contains(scan.bounds(), knob, -6.));
    let drag = Drag::pick(scan, knob, 1., page, true).unwrap();
    let turned = drag.update([500., 290.], page, snap, false, false);
    assert_eq!(turned.center, scan.center);
    assert_eq!(turned.size, scan.size);
    assert!((turned.angle - 61.19).abs() < 0.1);
    let code = BoxFrame {
        center: [200., 200.],
        size: [108.; 2],
        angle: 37.,
    };
    let corner = code.grip([1, 1]);
    let drag = Drag::pick(code, corner, 1., page, true).unwrap();
    let bigger = drag.update([corner[0] + 8., corner[1] + 31.], page, snap, true, true);
    assert_eq!(bigger.angle, code.angle);
    assert_eq!(bigger.size[0], bigger.size[1]);
    assert!(bigger.size[0] > code.size[0]);
    let [x, y] = bigger.grip([-1, -1]);
    let [a, b] = code.grip([-1, -1]);
    assert!((x - a).hypot(y - b) < 1e-6);
}
