//! Procedural mountain drawings for the Alpine Field Notes guide.

use std::f64::consts::{PI, TAU};
use std::fmt::Write;

use super::{Canvas, INK, Point, WIDTH};

use crate::random::Random;

fn segments(points: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    points.windows(2).map(|pair| (pair[0], pair[1]))
}

fn jagged(points: &[Point], rng: &mut Random, step: f64, amplitude: f64) -> Vec<Point> {
    let mut ridge = Vec::new();
    for ((x0, y0), (x1, y1)) in segments(points) {
        let count = ((x1 - x0) / step).round_ties_even().max(1.0) as usize;
        for index in 0..count {
            let fraction = index as f64 / count as f64;
            let roughness = rng.uniform(-amplitude, amplitude) * (PI * fraction).sin().powf(0.3);
            ridge.push((
                x0 + fraction * (x1 - x0),
                y0 + fraction * (y1 - y0) + roughness,
            ));
        }
    }
    ridge.extend(points.last().copied());
    ridge
}

fn grain(
    canvas: &mut Canvas,
    rng: &mut Random,
    [x0, y0, width, height]: [f64; 4],
    count: usize,
    color: u32,
    alpha: f64,
) {
    canvas.op("q");
    canvas.stroke(color, 0.42);
    canvas.op("1 J");
    canvas.alpha("CA", alpha);
    for _ in 0..count {
        let x = x0 + width * rng.random();
        let y = y0 + height * rng.random();
        let end_x = x + rng.uniform(0.08, 0.8);
        let end_y = y + rng.uniform(-0.25, 0.25);
        // The original grain uses tenths of a point.
        writeln!(canvas.ops, "{x:.1} {y:.1} m {end_x:.1} {end_y:.1} l").unwrap();
    }
    canvas.op("S Q");
}

struct PeakColors<'a> {
    lit: u32,
    shaded: &'a [u32],
    gleam: u32,
}

fn peaks(
    canvas: &mut Canvas,
    rng: &mut Random,
    anchors: &[Point],
    base: f64,
    colors: PeakColors<'_>,
    flecks: usize,
) {
    let ridge = jagged(anchors, rng, 3.7, 3.5);
    let left = anchors[0].0;
    let right = anchors[anchors.len() - 1].0;
    let highest = anchors.iter().map(|point| point.1).fold(base, f64::max);

    let mut bounds = ridge.clone();
    bounds.extend([(right, base), (left, base)]);
    canvas.polygon(&bounds, colors.lit);
    canvas.op("q");
    canvas.path(&bounds);
    canvas.op("h W* n");
    for (index, ((x0, y0), (x1, y1))) in segments(anchors).enumerate() {
        if y1 >= y0 {
            continue;
        }
        let slope = (y0 - y1) / 3.2;
        let mut dark: Vec<Point> = ridge
            .iter()
            .copied()
            .filter(|point| (x0..=x1).contains(&point.0))
            .collect();
        dark.extend([
            (x1 + rng.uniform(5.0, 50.0), base),
            (x0 + slope * 1.9, base + 6.0),
            (x0 + slope * 1.1, (y0 + base) / 2.0),
            (x0 + slope * 0.52, y0 - slope * 1.5),
        ]);
        canvas.polygon(&dark, colors.shaded[index % colors.shaded.len()]);
    }

    for &(x, y) in ridge[2..ridge.len() - 2].iter().step_by(2) {
        if y - base < 60.0 {
            continue;
        }
        let n = rng.uniform(16.0, 86.0);
        let dx = rng.uniform(-0.56, 0.49);
        let off = rng.uniform(4.0, 24.0);
        if rng.random() < 0.36 {
            canvas.polygon(
                &[
                    (x, y - off),
                    (x + dx * n, y - off - n),
                    (x + dx * n * 0.6 + 3.0, y - off - n * 0.72),
                    (x + 3.6, y - off - n * 0.31),
                ],
                colors.gleam,
            );
        }
    }

    canvas.op("q");
    canvas.stroke(colors.gleam, 0.48);
    canvas.alpha("CA", 0.52);
    for _ in 0..flecks {
        let x = rng.uniform(left, right);
        let y = rng.uniform(base, highest);
        let dx = rng.uniform(-9.0, 18.0);
        let dy = rng.uniform(-23.0, -2.0);
        canvas.path(&[
            (x, y),
            (x + dx * 0.4 + 1.8, y + dy * 0.43),
            (x + dx, y + dy),
        ]);
    }
    canvas.op("S Q");
    let bounds = [0.0, base, WIDTH, highest - base];
    grain(canvas, rng, bounds, 6600, 0xfff2df, 0.24);
    grain(canvas, rng, bounds, 2400, INK, 0.26);
    canvas.op("Q");
}

fn mist(canvas: &mut Canvas, y: f64, tint: u32, depth: f64) {
    for i in 0..36 {
        canvas.op("q");
        canvas.fill(tint);
        canvas.alpha(
            "ca",
            (PI * (f64::from(i) + 1.0) / 37.0).sin().powf(1.2) * 0.124,
        );
        let y = y + f64::from(i) * depth / 36.0;
        let top = y + depth / 7.0;
        canvas.path(&[(-9.0, y - 12.0)]);
        canvas.curve([(152.0, y - 24.0), (192.0, y + 45.0), (328.0, y + 30.0)]);
        canvas.curve([(453.0, y + 14.0), (498.0, y + 7.0), (621.0, y + 29.0)]);
        writeln!(canvas.ops, "620 {:.6} l", top + 29.0).unwrap();
        canvas.curve([(498.0, top + 7.0), (453.0, top + 14.0), (328.0, top + 30.0)]);
        canvas.curve([(192.0, top + 45.0), (152.0, top - 24.0), (-9.0, top - 12.0)]);
        canvas.op("h f* Q");
    }
}

fn fir(canvas: &mut Canvas, rng: &mut Random, x: f64, y: f64, height: f64, color: u32) {
    let skew = rng.uniform(-0.056, 0.056) * height;
    canvas.line(
        (x, y),
        (x + skew, y + height),
        color,
        (height * 0.018).max(0.28),
    );
    let mut shape = vec![(x + skew, y + height)];
    for (side, indices) in [(-1.0, 1..=12), (1.0, 13..=24)] {
        for index in indices {
            let i = f64::from(if index <= 12 { index } else { 25 - index });
            let level = 1.0 - i * 0.066;
            let stem = x + skew * level;
            let spread = height * (0.025 + i * 0.012) * rng.uniform(0.67, 1.18);
            let elevation = y + height * level;
            let mut branch = [
                (stem + side * spread * 0.25, elevation + height * 0.029),
                (
                    stem + side * spread,
                    elevation - height * rng.uniform(0.02, 0.066),
                ),
                (stem + side * spread * 0.38, elevation - height * 0.036),
            ];
            if side > 0.0 {
                branch.reverse();
            }
            shape.extend(branch);
        }
    }
    canvas.polygon(&shape, color);
}

fn forest(
    canvas: &mut Canvas,
    rng: &mut Random,
    crest: &[Point],
    base: f64,
    color: u32,
    trees: usize,
    (low, high): (f64, f64),
) {
    let left = crest[0].0;
    let right = crest[crest.len() - 1].0;
    let mut ground = crest.to_vec();
    ground.extend([(right, base), (left, base)]);
    canvas.polygon(&ground, color);
    let mut positions: Vec<f64> = (0..trees).map(|_| rng.uniform(left, right)).collect();
    positions.sort_by(f64::total_cmp);
    for ((x0, y0), (x1, y1)) in segments(crest) {
        for &x in positions.iter().filter(|point| (x0..x1).contains(*point)) {
            let y = y0 + (y1 - y0) * (x - x0) / (x1 - x0) - rng.uniform(0.0, 6.0);
            let height = rng.uniform(low, high);
            fir(canvas, rng, x, y, height, color);
        }
    }
}

pub(super) fn panorama(canvas: &mut Canvas) {
    let mut rng = Random::new(73);
    canvas.op("/Sky sh");
    grain(
        canvas,
        &mut rng,
        [0.0, 340.0, WIDTH, 452.0],
        9500,
        0x775b65,
        0.17,
    );
    canvas.fill(0xf9e1b6);
    // Four cubic Bézier segments, matching the original 39-point disc.
    canvas.path(&[(553.0, 548.0)]);
    canvas.curve([(553.0, 569.5391), (535.5391, 587.0), (514.0, 587.0)]);
    canvas.curve([(492.4609, 587.0), (475.0, 569.5391), (475.0, 548.0)]);
    canvas.curve([(475.0, 526.4609), (492.4609, 509.0), (514.0, 509.0)]);
    canvas.curve([(535.5391, 509.0), (553.0, 526.4609), (553.0, 548.0)]);
    canvas.op("h f*");
    grain(
        canvas,
        &mut rng,
        [475.0, 509.0, 78.0, 78.0],
        1050,
        0xb28276,
        0.14,
    );
    peaks(
        canvas,
        &mut rng,
        &[
            (-15.0, 274.0),
            (37.0, 343.0),
            (96.0, 376.0),
            (133.0, 351.0),
            (154.0, 362.0),
            (208.0, 327.0),
            (240.0, 343.0),
            (274.0, 302.0),
            (326.0, 306.0),
            (369.0, 371.0),
            (420.0, 385.0),
            (467.0, 355.0),
            (500.0, 387.0),
            (523.0, 369.0),
            (573.0, 429.0),
            (626.0, 347.0),
        ],
        140.0,
        PeakColors {
            lit: 0xa8a9d4,
            shaded: &[0x999bc7, 0x8f92c7],
            gleam: 0xb9b7d5,
        },
        1100,
    );
    peaks(
        canvas,
        &mut rng,
        &[
            (-18.0, 232.0),
            (44.0, 272.0),
            (92.0, 291.0),
            (123.0, 280.0),
            (155.0, 324.0),
            (178.0, 340.0),
            (221.0, 381.0),
            (246.0, 389.0),
            (271.0, 423.0),
            (300.0, 443.0),
            (327.0, 479.0),
            (341.0, 482.0),
            (359.0, 510.0),
            (375.0, 503.0),
            (384.0, 483.0),
            (402.0, 475.0),
            (423.0, 438.0),
            (440.0, 427.0),
            (465.0, 389.0),
            (507.0, 379.0),
            (534.0, 354.0),
            (558.0, 376.0),
            (585.0, 354.0),
            (627.0, 319.0),
        ],
        129.0,
        PeakColors {
            lit: 0x596ace,
            shaded: &[0x35489b, 0x4354ae, 0x4e59b2],
            gleam: 0x9da9ea,
        },
        3100,
    );
    canvas.polygon(
        &[
            (315.0, 464.0),
            (327.0, 479.0),
            (341.0, 482.0),
            (359.0, 510.0),
            (375.0, 503.0),
            (384.0, 483.0),
            (402.0, 475.0),
            (423.0, 438.0),
            (375.0, 466.0),
            (365.0, 486.0),
            (346.0, 473.0),
            (353.0, 489.0),
            (335.0, 473.0),
            (323.0, 471.0),
        ],
        0xc3c3ea,
    );
    canvas.polygon(
        &[
            (290.0, 434.0),
            (300.0, 443.0),
            (315.0, 464.0),
            (301.0, 438.0),
            (287.0, 427.0),
        ],
        0xc3c3ea,
    );
    canvas.polygon(
        &[
            (411.0, 455.0),
            (440.0, 427.0),
            (465.0, 389.0),
            (441.0, 409.0),
            (432.0, 402.0),
        ],
        0xc3c3ea,
    );
    mist(canvas, 203.0, 0xf4e7e4, 65.0);
    peaks(
        canvas,
        &mut rng,
        &[
            (-15.0, 297.0),
            (20.0, 315.0),
            (49.0, 313.0),
            (74.0, 286.0),
            (122.0, 257.0),
            (140.0, 262.0),
            (188.0, 219.0),
            (232.0, 193.0),
            (281.0, 176.0),
            (346.0, 174.0),
            (419.0, 194.0),
            (494.0, 219.0),
            (552.0, 247.0),
            (588.0, 253.0),
            (625.0, 274.0),
        ],
        67.0,
        PeakColors {
            lit: 0x3b55ae,
            shaded: &[0x394fa3, 0x31469b],
            gleam: 0x7889d1,
        },
        1100,
    );
    mist(canvas, 148.0, 0xcbc5ef, 37.0);
    forest(
        canvas,
        &mut rng,
        &[
            (-10.0, 132.0),
            (85.0, 103.0),
            (165.0, 82.0),
            (248.0, 66.0),
            (331.0, 77.0),
            (418.0, 105.0),
            (486.0, 142.0),
            (559.0, 155.0),
            (622.0, 179.0),
        ],
        0.0,
        0x273b8a,
        210,
        (9.0, 30.0),
    );
    forest(
        canvas,
        &mut rng,
        &[
            (-12.0, 109.0),
            (50.0, 98.0),
            (145.0, 55.0),
            (240.0, 31.0),
            (360.0, 39.0),
            (440.0, 61.0),
            (520.0, 100.0),
            (620.0, 116.0),
        ],
        0.0,
        0x192b6c,
        164,
        (15.0, 39.0),
    );
    forest(
        canvas,
        &mut rng,
        &[
            (-9.0, 58.0),
            (64.0, 54.0),
            (141.0, 28.0),
            (209.0, 6.0),
            (365.0, 0.0),
            (469.0, 27.0),
            (556.0, 47.0),
            (623.0, 68.0),
        ],
        0.0,
        0x132052,
        125,
        (20.0, 52.0),
    );
    for (x, y, height) in [
        (34.0, 21.0, 110.0),
        (70.0, 17.0, 81.0),
        (102.0, 7.0, 69.0),
        (553.0, 22.0, 63.0),
        (579.0, 17.0, 110.0),
        (602.0, 21.0, 144.0),
    ] {
        fir(canvas, &mut rng, x, y, height, 0x132052);
    }
    grain(
        canvas,
        &mut rng,
        [0.0, 0.0, WIDTH, 172.0],
        6500,
        0xacbaff,
        0.19,
    );
}

pub(super) fn relief(canvas: &mut Canvas) {
    let bounds = [365.0, 285.0, 191.0, 336.0];
    canvas.clip(bounds);
    canvas.rect(bounds, 0xdce1f0);
    let mut rng = Random::new(56);
    for (center_x, center_y, height) in [(443.0, 489.0, 32), (513.0, 390.0, 18)] {
        for level in (1..=height).rev() {
            let radius = f64::from(level) * 5.5;
            let points: Vec<Point> = (0..108)
                .map(|i| {
                    let theta = f64::from(i) * TAU / 108.0;
                    let lobes = 1.0
                        + 0.21 * (2.0 * theta + 0.8).sin()
                        + 0.12 * (3.0 * theta - 1.1).sin()
                        + 0.065 * (5.0 * theta + 0.037 * radius).cos();
                    let dx = radius * lobes * theta.cos();
                    let dy = radius * lobes * theta.sin() * 0.86;
                    (center_x + dx + 0.25 * dy, center_y + dy - radius * 0.24)
                })
                .collect();
            if (height == 32 && level >= 14) || level % 3 == 0 {
                canvas.polygon(&points, 0xdce1f0);
            }
            let (color, width) = if level % 5 == 0 {
                (0x425a9b, 0.76)
            } else {
                (0x7889b9, 0.36)
            };
            canvas.stroke(color, width);
            canvas.path(&points);
            canvas.op("h S");
        }
    }
    grain(canvas, &mut rng, bounds, 4500, 0x3c4f8c, 0.24);
    canvas.line((522.0, 575.0), (522.0, 592.0), 0x2d427c, 0.9);
    canvas.line((522.0, 592.0), (518.0, 584.0), 0x2d427c, 0.9);
    canvas.line((522.0, 592.0), (526.0, 584.0), 0x2d427c, 0.9);
    canvas.label("N", (520.0, 598.0), 6.5, INK, 0.6);
    canvas.op("Q");
}

pub(super) fn air(canvas: &mut Canvas) {
    let mut rng = Random::new(134);
    let bounds = [56.0, 290.0, 500.0, 237.0];
    canvas.rect(bounds, 0xe0e1f4);
    canvas.clip(bounds);
    peaks(
        canvas,
        &mut rng,
        &[
            (42.0, 317.0),
            (105.0, 352.0),
            (152.0, 346.0),
            (224.0, 389.0),
            (246.0, 395.0),
            (299.0, 451.0),
            (328.0, 431.0),
            (378.0, 372.0),
            (426.0, 367.0),
            (493.0, 328.0),
            (572.0, 308.0),
        ],
        285.0,
        PeakColors {
            lit: 0x7d8cce,
            shaded: &[0x5c6bbd, 0x697ac7],
            gleam: 0xa8b5e8,
        },
        950,
    );

    canvas.stroke(0xfbf2e3, 0.9);
    for i in 0..23 {
        let i = f64::from(i);
        let x = 216.0 + i * 1.15;
        let y = 432.0 + i * 1.85;
        canvas.path(&[(x, y)]);
        canvas.curve([
            (262.0, y + 6.0 + i * 0.3),
            (286.0, y + 35.0),
            (319.0, y + 11.0),
        ]);
        canvas.curve([
            (355.0, y - 11.0),
            (380.0, y - 18.0),
            (414.0 - i * 1.2, y - 22.0),
        ]);
        canvas.op("S");
    }
    grain(canvas, &mut rng, bounds, 2600, INK, 0.10);
    canvas.op("Q");
}

pub(super) fn trees(canvas: &mut Canvas) {
    let mut rng = Random::new(67);
    let bounds = [56.0, 285.0, 500.0, 242.0];
    canvas.rect(bounds, 0xe5e7f5);
    canvas.clip(bounds);
    let mut back = jagged(
        &[
            (49.0, 315.0),
            (122.0, 309.0),
            (190.0, 329.0),
            (271.0, 352.0),
            (322.0, 376.0),
            (405.0, 396.0),
            (481.0, 421.0),
            (556.0, 427.0),
            (565.0, 431.0),
        ],
        &mut rng,
        3.0,
        3.2,
    );
    back.extend([(570.0, 283.0), (49.0, 283.0)]);
    canvas.polygon(&back, 0xa7b3dd);
    let crest = jagged(
        &[
            (45.0, 343.0),
            (97.0, 334.0),
            (166.0, 330.0),
            (221.0, 338.0),
            (270.0, 346.0),
            (338.0, 345.0),
            (412.0, 362.0),
            (456.0, 371.0),
            (505.0, 365.0),
            (572.0, 390.0),
        ],
        &mut rng,
        3.0,
        2.1,
    );
    forest(canvas, &mut rng, &crest, 283.0, 0x5a6cb2, 70, (9.0, 24.0));
    for (x, y, height) in [
        (72.0, 327.0, 143.0),
        (93.0, 326.0, 179.0),
        (128.0, 328.0, 150.0),
        (161.0, 326.0, 107.0),
        (202.0, 334.0, 117.0),
        (237.0, 334.0, 76.0),
        (272.0, 340.0, 68.0),
        (310.0, 341.0, 46.0),
        (359.0, 344.0, 38.0),
        (392.0, 350.0, 26.0),
        (426.0, 358.0, 24.0),
    ] {
        fir(canvas, &mut rng, x, y, height, 0x253973);
    }
    grain(
        canvas,
        &mut rng,
        [56.0, 285.0, 500.0, 242.0],
        6300,
        0x343e7e,
        0.17,
    );
    grain(
        canvas,
        &mut rng,
        [56.0, 285.0, 500.0, 95.0],
        4200,
        0xfff2dd,
        0.22,
    );

    canvas.op("Q");
}

pub(super) fn snow(canvas: &mut Canvas) {
    let mut rng = Random::new(238);
    let bounds = [56.0, 285.0, 500.0, 240.0];
    canvas.rect(bounds, 0xe5e3ef);
    canvas.clip(bounds);
    peaks(
        canvas,
        &mut rng,
        &[
            (46.0, 330.0),
            (90.0, 350.0),
            (145.0, 412.0),
            (191.0, 399.0),
            (235.0, 435.0),
            (273.0, 427.0),
            (320.0, 476.0),
            (351.0, 457.0),
            (397.0, 417.0),
            (464.0, 374.0),
            (509.0, 369.0),
            (571.0, 321.0),
        ],
        265.0,
        PeakColors {
            lit: 0x7585c4,
            shaded: &[0x4e65b1, 0x566dbd, 0x5c70bc],
            gleam: 0xaeb6e1,
        },
        1700,
    );
    canvas.polygon(
        &[
            (116.0, 355.0),
            (136.0, 381.0),
            (150.0, 383.0),
            (163.0, 395.0),
            (184.0, 392.0),
            (178.0, 380.0),
            (165.0, 360.0),
            (149.0, 352.0),
            (142.0, 355.0),
            (131.0, 349.0),
        ],
        0xf6e9dd,
    );
    canvas.polygon(
        &[
            (198.0, 323.0),
            (219.0, 353.0),
            (236.0, 356.0),
            (257.0, 377.0),
            (267.0, 377.0),
            (263.0, 362.0),
            (246.0, 344.0),
            (232.0, 343.0),
            (213.0, 325.0),
        ],
        0xf6e9dd,
    );
    canvas.polygon(
        &[
            (283.0, 364.0),
            (305.0, 400.0),
            (313.0, 414.0),
            (320.0, 436.0),
            (339.0, 444.0),
            (355.0, 432.0),
            (352.0, 420.0),
            (364.0, 413.0),
            (353.0, 408.0),
            (336.0, 405.0),
            (323.0, 383.0),
            (310.0, 387.0),
            (297.0, 370.0),
        ],
        0xf6e9dd,
    );
    canvas.polygon(
        &[
            (391.0, 335.0),
            (407.0, 355.0),
            (434.0, 359.0),
            (451.0, 346.0),
            (431.0, 337.0),
            (418.0, 336.0),
            (409.0, 329.0),
        ],
        0xf6e9dd,
    );
    grain(
        canvas,
        &mut rng,
        [56.0, 285.0, 500.0, 240.0],
        4100,
        0xfff2df,
        0.22,
    );
    canvas.op("Q");
}
