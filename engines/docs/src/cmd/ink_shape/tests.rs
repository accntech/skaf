use super::{InkShape, MAX_POINTS, pair_arrow, recognise};

type Point = [f32; 2];

const TAIL: Point = [20.0, 100.0];
const TIP: Point = [180.0, 100.0];
const STANDARD: [(f32, f32); 2] = [(25.0, 30.0); 2];

fn distance([x, y]: Point, [u, v]: Point) -> f32 {
    (x - u).hypot(y - v)
}

fn interpolate([x, y]: Point, [u, v]: Point, t: f32) -> Point {
    [x + (u - x) * t, y + (v - y) * t]
}

fn samples(from: Point, to: Point, count: usize) -> impl Iterator<Item = Point> {
    (0..count).map(move |i| interpolate(from, to, i as f32 / count as f32))
}

fn trace(nodes: &[Point], density: &[usize]) -> Vec<Point> {
    assert_eq!(nodes.len(), density.len() + 1);
    nodes.windows(2).zip(density).flat_map(|(ends, &count)| samples(ends[0], ends[1], count)).chain(nodes.last().copied()).collect()
}

fn polygon(vertices: &[Point], density: usize) -> Vec<Point> {
    let mut path = Vec::new();
    for (&from, &to) in vertices.iter().zip(vertices.iter().cycle().skip(1)) {
        for [x, y] in samples(from, to, density) {
            let jitter = ((path.len() as f32 * 1.7).sin()) * 0.6;
            path.push([x + jitter, y - jitter]);
        }
    }
    path.extend(vertices.first().copied());
    path
}

fn ring(width: f32, height: f32) -> Vec<Point> {
    (0..=64)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / 64.0;
            [100.0 + width * angle.cos() / 2.0, 80.0 + height * angle.sin() / 2.0]
        })
        .collect()
}

fn zigzag(count: usize, step: f32, offset: Point, height: f32) -> Vec<Point> {
    (0..count).map(|i| [offset[0] + step * i as f32, offset[1] + if i % 2 == 1 { height } else { 0.0 }]).collect()
}

fn arrow_result(result: Option<InkShape>, tail: Point, tip: Point, tolerance: f32) {
    let Some(InkShape::Arrow { a, b, head_at_end, head_at_start }) = result else { panic!("expected arrow {tail:?} to {tip:?}, got {result:?}") };
    assert!(head_at_end && !head_at_start, "{a:?} to {b:?}");
    assert!(distance(a, tail) < tolerance && distance(b, tip) < tolerance, "expected {tail:?} to {tip:?}, got {a:?} to {b:?}");
}

fn bidirectional(path: &[Point], tail: Point, tip: Point, tolerance: f32) {
    arrow_result(recognise(path), tail, tip, tolerance);
    let reversed: Vec<_> = path.iter().rev().copied().collect();
    arrow_result(recognise(&reversed), tail, tip, tolerance);
}

fn head_ends(tail: Point, tip: Point, settings: [(f32, f32); 2]) -> [Point; 2] {
    let backward = (tail[1] - tip[1]).atan2(tail[0] - tip[0]);
    std::array::from_fn(|i| {
        let (length, spread) = settings[i];
        let direction = if i == 0 { backward + spread.to_radians() } else { backward - spread.to_radians() };
        [tip[0] + length * direction.cos(), tip[1] + length * direction.sin()]
    })
}

fn open_arrow(tail: Point, tip: Point, settings: [(f32, f32); 2], count: [usize; 2], overshoot: bool) -> Vec<Point> {
    let [left, right] = head_ends(tail, tip, settings);
    let [shaft, head] = count;
    let restart = if overshoot { [tip[0] + 2.0, tip[1]] } else { tip };
    trace(&[tail, tip, left, restart, right], &[shaft, head, head, head])
}

fn closed_arrow(tail: Point, tip: Point, settings: [(f32, f32); 2], [shaft, head]: [usize; 2]) -> Vec<Point> {
    let [left, right] = head_ends(tail, tip, settings);
    trace(&[tail, tip, left, right, tip], &[shaft, head, head, head])
}

fn bowed_arrow(tail: Point, tip: Point, settings: [(f32, f32); 2], [shaft, head]: [usize; 2], sag: f32, rounded: bool) -> Vec<Point> {
    let length = distance(tail, tip);
    let [dx, dy] = [(tip[0] - tail[0]) / length, (tip[1] - tail[1]) / length];
    let mut points: Vec<_> = samples(tail, tip, shaft)
        .enumerate()
        .map(|(i, [x, y])| {
            let t = i as f32 / shaft as f32;
            let offset = sag * 4.0 * t * (1.0 - t) + (i as f32 * 1.7).sin() * 0.6;
            [x - dy * offset, y + dx * offset]
        })
        .collect();
    let [left, right] = head_ends(tail, tip, settings);
    let tip_radius = |side: f32| [tip[0] + dx - side * dy * 1.5, tip[1] + dy + side * dx * 1.5];
    points.push(if rounded { tip_radius(1.0) } else { tip });
    points.extend(samples(tip, left, head));
    points.extend(samples(left, tip, head));
    if rounded {
        points.push(tip_radius(-1.0));
    }
    points.extend(samples(tip, right, head));
    points.push(right);
    points
}

fn clutter() -> Vec<Point> {
    (0..MAX_POINTS * 2).map(|i| [(i % 977) as f32, ((i * 31) % 541) as f32]).collect()
}

#[test]
fn closed_shapes_fit_the_stroke_and_open_lines_keep_their_ends() {
    let rectangle = polygon(&[[50.0, 10.0], [110.0, 10.0], [110.0, 70.0], [10.0, 70.0], [10.0, 10.0]], 12);
    match recognise(&rectangle) {
        Some(InkShape::Rectangle { x, y, w, h }) => {
            for (actual, expected, epsilon) in [(x, 10.0, 2.0), (y, 10.0, 2.0), (w, 100.0, 3.0), (h, 60.0, 3.0)] {
                assert!((actual - expected).abs() < epsilon, "rectangle {x} {y} {w} {h}");
            }
        }
        other => panic!("expected rectangle, got {other:?}"),
    }
    match recognise(&ring(80.0, 50.0)) {
        Some(InkShape::Ellipse { x, w, h, .. }) => {
            assert!((x - 60.0).abs() < 0.5 && (w - 80.0).abs() < 0.5 && (h - 50.0).abs() < 0.5);
        }
        other => panic!("expected ellipse, got {other:?}"),
    }
    let line: Vec<_> = (0..=40)
        .map(|i| {
            let t = i as f32;
            [10.0 + 3.0 * t, 20.0 + t + 0.8 * (2.1 * t).sin()]
        })
        .collect();
    assert_eq!(recognise(&line), Some(InkShape::Line { a: line[0], b: line[40] }));
    let pentagon: Vec<_> = (0..5)
        .map(|i| {
            let angle = std::f32::consts::TAU * i as f32 / 5.0 - std::f32::consts::FRAC_PI_2;
            [60.0 + 50.0 * angle.cos(), 60.0 + 50.0 * angle.sin()]
        })
        .collect();
    for (path, name) in [
        (polygon(&[[0.0, 0.0], [60.0, 0.0], [60.0, 57.0], [0.0, 57.0]], 10), "square"),
        (ring(60.0, 58.0), "circle"),
        (polygon(&pentagon, 12), "polygon"),
    ] {
        assert_eq!(recognise(&path).map(|shape| shape.name()), Some(name));
    }
}

#[test]
fn scribbles_letters_and_short_strokes_remain_ink() {
    let star: Vec<_> = (0..=24)
        .map(|i| {
            let a = i as f32 / 24.0 * std::f32::consts::TAU;
            let r = if i % 2 == 0 { 60.0 } else { 20.0 };
            [80.0 + r * a.cos(), 80.0 + r * a.sin()]
        })
        .collect();
    let hook = open_arrow(TAIL, TIP, STANDARD, [24, 5], false);
    for bad in [
        &[][..],
        &[[5.0, 5.0]],
        &[[0.0, 0.0], [2.0, 3.0]],
        &[[0.0, 0.0], [50.0, 0.0], [50.0, 50.0]],
        &[[0.0, 40.0], [20.0, 70.0], [90.0, 0.0]],
        &[[0.0, 0.0], [0.0, 80.0], [50.0, 80.0]],
        &[[100.0, 100.0], [75.0, 87.5], [100.0, 100.0], [75.0, 112.5]],
        &[[75.0, 87.5], [100.0, 100.0], [75.0, 112.5]],
        &[[40.0, 0.0], [60.0, 30.0], [80.0, 0.0], [60.0, 30.0], [60.0, 90.0]],
        &[[60.0, 90.0], [60.0, 30.0], [40.0, 0.0], [60.0, 30.0], [80.0, 0.0]],
        &[[0.0, 0.0], [0.0, 100.0], [0.0, 60.0], [40.0, 30.0], [0.0, 60.0], [40.0, 100.0]],
        &[[0.0, 0.0], [0.0, 60.0], [40.0, 30.0], [0.0, 60.0], [40.0, 100.0]],
        &zigzag(20, 8.0, [0.0; 2], 30.0),
        &zigzag(9, 20.0, [0.0; 2], 40.0),
        &star,
        &hook[..34],
    ] {
        assert_eq!(recognise(bad), None, "{bad:?}");
    }
    assert_eq!(recognise(&trace(&[[20.0, 100.0], [170.0, 100.0]], &[30])).map(|shape| shape.name()), Some("line"));
}

#[test]
fn open_and_closed_heads_follow_arrow_direction_at_multiple_sampling_densities() {
    for (tail, tip) in [
        (TAIL, TIP),
        (TIP, TAIL),
        ([100.0, 20.0], [100.0, 180.0]),
        ([100.0, 180.0], [100.0, 20.0]),
        ([30.0, 30.0], [150.0, 120.0]),
        ([150.0, 120.0], [30.0, 30.0]),
    ] {
        let short = open_arrow(tail, tip, STANDARD, [24, 5], false);
        assert_eq!(recognise(&short).map(|shape| shape.name()), Some("arrow"));
        bidirectional(&short, tail, tip, 3.0);
        let count = distance(tail, tip).round() as usize;
        bidirectional(&open_arrow(tail, tip, STANDARD, [count, 25], false), tail, tip, 1.0);
        bidirectional(&closed_arrow(tail, tip, STANDARD, [24, 5]), tail, tip, 2.0);
        bidirectional(&closed_arrow(tail, tip, [(20.0, 25.0); 2], [count, 15]), tail, tip, 2.0);
    }
}

#[test]
fn head_length_angle_and_sidedness_constrain_recognition() {
    let common: [(f32, f32, bool); 8] = [
        (8.5, 30.0, true),
        (79.0, 30.0, true),
        (25.0, 17.0, true),
        (25.0, 73.0, true),
        (6.0, 30.0, false),
        (88.0, 30.0, false),
        (25.0, 11.0, false),
        (25.0, 80.0, false),
    ];
    let dense_only = [(8.5, 45.0, true), (8.5, 17.0, true), (12.0, 30.0, true), (12.0, 45.0, true), (25.0, 70.0, true)];
    let outside = [(25.0, 5.0, false), (25.0, 88.0, false), (100.0, 30.0, false), (1.0, 30.0, false)];
    for dense in [false, true] {
        for (length, angle, expected) in common.into_iter().chain(if dense { &dense_only[..] } else { &outside[..] }.iter().copied()) {
            let density = if dense { [160, length.round().max(2.0) as usize] } else { [24, 5] };
            let candidate = open_arrow(TAIL, TIP, [(length, angle); 2], density, false);
            assert_eq!(matches!(recognise(&candidate), Some(InkShape::Arrow { .. })), expected, "{length} pts, {angle}°, dense={dense}");
        }
    }
    for (length, angle, expected) in [
        (12.0, 30.0, true),
        (70.0, 30.0, true),
        (25.0, 20.0, true),
        (25.0, 70.0, true),
        (6.0, 30.0, false),
        (90.0, 30.0, false),
        (25.0, 8.0, false),
        (25.0, 85.0, false),
        (150.0, 30.0, false),
    ] {
        let candidate = closed_arrow(TAIL, TIP, [(length, angle); 2], [24, 5]);
        assert_eq!(matches!(recognise(&candidate), Some(InkShape::Arrow { .. })), expected, "{length} pts, {angle}°");
    }
    let one_side = [TAIL, TIP, [155.0, 87.0], TIP, [158.0, 80.0]];
    let dense_hook = open_arrow(TAIL, TIP, STANDARD, [160, 25], false);
    for candidate in [&one_side[..], &dense_hook[..186]] {
        assert!(!matches!(recognise(candidate), Some(InkShape::Arrow { .. })), "{candidate:?}");
    }
}

#[test]
fn hand_drawn_heads_allow_imprecise_shafts_and_tips() {
    let asymmetric = [(20.0, 25.0), (30.0, 40.0)];
    for (sag, rounded, head) in [
        (0.0, false, STANDARD),
        (4.0, false, STANDARD),
        (-4.0, false, STANDARD),
        (0.0, true, STANDARD),
        (2.0, false, asymmetric),
        (0.0, false, [(10.0, 45.0); 2]),
        (0.0, false, [(25.0, 70.0); 2]),
    ] {
        bidirectional(&bowed_arrow(TAIL, TIP, head, [160, 25], sag, rounded), TAIL, TIP, 2.0);
        if head == STANDARD || head == asymmetric {
            bidirectional(&bowed_arrow(TAIL, TIP, head, [30, 6], sag, rounded), TAIL, TIP, 3.0);
        }
    }
    let (tail, tip) = ([180.0, 160.0], [40.0, 30.0]);
    bidirectional(&bowed_arrow(tail, tip, asymmetric, [30, 6], 4.0, true), tail, tip, 3.0);
    for (density, tolerance) in [([24, 5], 3.0), ([160, 25], 1.0)] {
        bidirectional(&open_arrow(TAIL, TIP, STANDARD, density, true), TAIL, TIP, tolerance);
    }
}

#[test]
fn triangle_heads_need_a_shaft() {
    let vertices = [[0.0, 80.0], [45.0, 0.0], [90.0, 80.0]];
    let mut triangle = polygon(&vertices, 15);
    assert!(matches!(recognise(&triangle), Some(InkShape::Polygon(corners)) if corners.len() == 3));
    assert_eq!(recognise(&triangle).map(|shape| shape.name()), Some("triangle"));
    triangle.extend(samples(vertices[0], vertices[1], 15).skip(1).take(8));
    for path in [triangle, polygon(&[[0.0, 0.0], [160.0, 10.0], [0.0, 20.0]], 20)] {
        assert!(!matches!(recognise(&path), Some(InkShape::Arrow { .. })));
    }
}

fn separate_head(tail: Point, apex: Point, settings: [(f32, f32); 2]) -> Vec<Point> {
    let [left, right] = head_ends(tail, apex, settings);
    trace(&[left, apex, right], &[8, 8])
}

#[test]
fn separate_heads_pair_with_either_drawing_order() {
    for (tail, tip) in [(TAIL, TIP), ([180.0, 160.0], [40.0, 30.0]), ([100.0, 20.0], [100.0, 180.0])] {
        let shaft = trace(&[tail, tip], &[40]);
        let reverse_shaft: Vec<_> = shaft.iter().rev().copied().collect();
        let [left, right] = head_ends(tail, tip, STANDARD);
        for head in [separate_head(tail, tip, STANDARD), trace(&[tip, left, right, tip], &[8; 3]), vec![left, tip, right]] {
            let reverse_head: Vec<_> = head.iter().rev().copied().collect();
            for (shaft, head) in [(&shaft, &head), (&shaft, &reverse_head), (&reverse_shaft, &head)] {
                arrow_result(pair_arrow(shaft, head), tail, tip, 1.0);
            }
        }
        arrow_result(pair_arrow(&shaft, &[left, right, tip, left]), tail, tip, 1.0);
        let length = distance(tail, tip);
        let [dx, dy] = [(tip[0] - tail[0]) / length, (tip[1] - tail[1]) / length];
        let near = [tip[0] - 6.0 * dx + 3.0 * dy, tip[1] - 6.0 * dy - 3.0 * dx];
        assert!(pair_arrow(&shaft, &separate_head(tail, near, STANDARD)).is_some(), "nearby head {near:?}");
    }
}

#[test]
fn separate_heads_must_fit_the_shaft_end() {
    let shaft = trace(&[TAIL, TIP], &[40]);
    for apex in [[100.0, 100.0], [220.0, 100.0], [180.0, 140.0]] {
        assert_eq!(pair_arrow(&shaft, &separate_head(TAIL, apex, STANDARD)), None);
    }
    for (length, spread) in [(100.0, 30.0), (5.0, 30.0), (25.0, 5.0), (25.0, 85.0)] {
        assert_eq!(pair_arrow(&shaft, &separate_head(TAIL, TIP, [(length, spread); 2])), None);
    }
    for head in [
        separate_head([340.0, 100.0], TIP, STANDARD),
        vec![[155.0, 87.0], TIP, [158.0, 80.0]],
        vec![[150.0, 80.0], [170.0, 120.0], [175.0, 80.0], [180.0, 120.0]],
        polygon(&[[150.0, 60.0], [190.0, 60.0], [190.0, 140.0], [150.0, 140.0]], 8),
        vec![TIP],
    ] {
        assert_eq!(pair_arrow(&shaft, &head), None, "{head:?}");
    }
    assert_eq!(pair_arrow(&zigzag(9, 20.0, TAIL, 20.0), &separate_head(TAIL, TIP, STANDARD)), None);
    assert_eq!(pair_arrow(&[], &[]), None);
}

#[test]
fn oversized_degenerate_and_nonfinite_strokes_are_safe() {
    let poison = [[f32::NAN, 1.0], [f32::INFINITY, 2.0], [3.0, f32::NEG_INFINITY]];
    let repeated: Vec<_> = poison.into_iter().chain(std::iter::repeat_n([1.0, 1.0], MAX_POINTS * 3)).collect();
    assert_eq!(recognise(&repeated), None);
    let mut open = open_arrow(TAIL, TIP, STANDARD, [24, 5], false);
    open.insert(3, poison[0]);
    open.push(poison[1]);
    arrow_result(recognise(&open), TAIL, TIP, 3.0);
    let mut closed = closed_arrow(TAIL, TIP, STANDARD, [24, 5]);
    closed.insert(30, [f32::NAN, f32::INFINITY]);
    arrow_result(recognise(&closed), TAIL, TIP, 2.0);
    let shaft = trace(&[TAIL, TIP], &[40]);
    let mut head = separate_head(TAIL, TIP, STANDARD);
    head.insert(2, poison[0]);
    head.push(poison[1]);
    arrow_result(pair_arrow(&shaft, &head), TAIL, TIP, 1.0);

    let crowded = clutter();
    for malformed in [&crowded[..], &[[0.0, 0.0]; 7], &[[1e5, 1e5], [-1e5, 1e5], [1e5, -1e5], [-1e5, -1e5], [0.0, 0.0]]] {
        let _ = recognise(malformed);
    }
    let _ = pair_arrow(&crowded, &crowded);
    let _ = pair_arrow(&shaft, &crowded);
}

#[test]
fn clean_samples_borrow_the_bounded_prefix_and_ignore_invalid_duplicates() {
    let mut path: Vec<_> = (0..MAX_POINTS).map(|x| [x as f32, 5.0]).collect();
    path.push([0.0, 100.0]);
    let samples = super::samples(&path);
    assert!(matches!(samples, std::borrow::Cow::Borrowed(_)));
    assert_eq!(samples.len(), MAX_POINTS);
    assert_eq!(recognise(&path), Some(InkShape::Line { a: path[0], b: path[MAX_POINTS - 1] }));
    let filtered = [TAIL, [f32::NAN, 0.0], TAIL, [1e6, 0.0], TIP, TIP];
    assert_eq!(super::samples(&filtered).as_ref(), &[TAIL, TIP]);
}

#[test]
fn dense_closed_sawtooth_exhausts_the_simplification_budget_and_stays_ink() {
    let mut path: Vec<_> = (0..MAX_POINTS - 1).map(|i| [i as f32 / 10.0, (i % 2) as f32 * 200.0]).collect();
    path.push(path[0]);
    assert!(super::simplify(&path, 500.0_f32.hypot(200.0)).is_none());
    assert!(recognise(&path).is_none());
}
