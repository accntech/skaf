//! Original vector patterns for the geometric page-border designs.
use super::Tile;

const BLACK: u32 = 0x000000;
const WHITE: u32 = 0xffffff;
const INK: u32 = 0x26323d;
const GRAY: u32 = 0x778490;
const TEAL: u32 = 0x177f80;
const MINT: u32 = 0x66c0ac;
const GOLD: u32 = 0xd69a46;
const CREAM: u32 = 0xfcf1dc;
const RUST: u32 = 0xbf5140;
const NAVY: u32 = 0x294977;
const BLUE: u32 = 0x548cc4;
const PLUM: u32 = 0x844b78;

fn band(tile: &mut Tile, y: f32, height: f32, color: u32) {
    tile.rect(0., y, 100., height, color);
}

fn rails(tile: &mut Tile, offsets: &[f32], height: f32, color: u32) {
    for &y in offsets {
        band(tile, y, height, color);
    }
}

fn diamond(tile: &mut Tile, (x, y): (f32, f32), (rx, ry): (f32, f32), color: u32) {
    tile.poly(&[(x - rx, y), (x, y - ry), (x + rx, y), (x, y + ry)], color);
}

fn outlined_square(tile: &mut Tile, x: f32, y: f32, size: f32, color: u32, inset: u32) {
    tile.rect(x, y, size, size, color);
    tile.rect(x + 5., y + 5., size - 10., size - 10., inset);
}

fn outlined_circle(tile: &mut Tile, x: f32, y: f32, radius: f32, color: u32, inset: u32) {
    tile.circle(x, y, radius, color);
    tile.circle(x, y, radius - 5., inset);
}

fn basic_mark(tile: &mut Tile, mark: &str, white: bool) {
    tile.standalone = mark != "dash";
    let color = if white { WHITE } else { BLACK };
    match mark {
        "dot" => {
            if white {
                outlined_circle(tile, 50., 50., 27., GRAY, color);
            } else {
                tile.circle(50., 50., 25., color);
            }
        }
        "square" => {
            if white {
                outlined_square(tile, 23., 23., 54., GRAY, color);
            } else {
                tile.rect(25., 25., 50., 50., color);
            }
        }
        _ => {
            // Center each dash in its cell. Half a dash extends from the
            // center of a corner in each direction, keeping the same gap.
            let mut dash = |end: f32, outer: f32, inner: f32, ink| {
                tile.rect(100. - end, outer, 2. * end - 100., inner - outer, ink);
                let mut corner = super::polyline(&[(outer, outer), (end, outer), (end, inner), (inner, inner), (inner, end), (outer, end)]);
                corner.close_path();
                if let Some(layer) = tile.layers.last_mut() {
                    layer.corner = corner;
                }
            };
            if white {
                dash(83., 34., 66., GRAY);
                dash(78., 39., 61., WHITE);
            } else {
                dash(83., 39., 61., BLACK);
            }
        }
    }
}

fn checked_bar(tile: &mut Tile, color: u32) {
    band(tile, 19., 62., BLACK);
    for x in [7., 54.] {
        tile.rect(x, 28., 39., 44., color);
    }
}

fn arch(tile: &mut Tile, color: u32, accent: Option<u32>) {
    tile.path("M 0 75 C 20 75 16 23 50 23 C 84 23 80 75 100 75 V 87 C 78 87 84 35 50 35 C 16 35 22 87 0 87 Z", color);
    if let Some(accent) = accent {
        tile.path("M 0 54 C 21 54 19 9 50 9 C 81 9 79 54 100 54 V 62 C 77 62 78 17 50 17 C 22 17 23 62 0 62 Z", accent);
    }
}

fn linked_loops(tile: &mut Tile, color: u32, accent: u32, braided: bool) {
    tile.path("M 0 28 C 36 28 64 62 100 62 V 74 C 65 74 35 41 0 41 Z M 0 62 C 36 62 64 28 100 28 V 41 C 65 41 35 74 0 74 Z", color);
    tile.path("M 0 31 C 35 31 65 65 100 65 V 70 C 65 70 35 37 0 37 Z M 0 65 C 35 65 65 31 100 31 V 37 C 65 37 35 70 0 70 Z", accent);
    if braided {
        tile.path("M 37 42 L 61 52 L 64 61 L 36 49 Z", color);
        tile.path("M 38 44 L 61 54 L 62 58 L 37 47 Z", accent);
    }
}

fn confetti(tile: &mut Tile, palette: [u32; 4], outline: bool, streamers: bool) {
    let [a, b, c, d] = palette;
    if streamers {
        tile.path("M 0 36 C 11 36 16 14 27 14 C 41 14 39 57 52 57 C 64 57 63 18 80 18 C 88 18 92 36 100 36 V 44 C 90 44 85 26 80 26 C 70 26 71 65 52 65 C 33 65 34 22 27 22 C 20 22 15 44 0 44 Z", a);
    } else if outline {
        outlined_circle(tile, 15., 23., 12., a, WHITE);
        outlined_square(tile, 65., 9., 24., b, WHITE);
    } else {
        tile.circle(15., 23., 10., a);
        diamond(tile, (77., 23.), (15., 11.), b);
    }
    tile.poly(&[(12., 54.), (33., 53.), (33., 66.), (15., 72.)], b);
    tile.poly(&[(47., 66.), (58., 55.), (73., 71.), (63., 83.)], c);
    tile.circle(82., 68., 8., a);
    tile.poly(&[(29., 35.), (48., 30.), (43., 48.)], d);
}

fn teeth(tile: &mut Tile, upper: u32, lower: Option<u32>) {
    tile.poly(&[(0., 48.), (25., 11.), (50., 48.), (75., 11.), (100., 48.), (100., 57.), (0., 57.)], upper);
    if let Some(lower) = lower {
        tile.poly(&[(0., 57.), (100., 57.), (100., 66.), (75., 88.), (50., 66.), (25., 88.), (0., 66.)], lower);
    }
}

fn sawtooth(tile: &mut Tile, upper: u32, lower: u32) {
    band(tile, 48., 24., lower);
    tile.poly(&[(0., 50.), (35., 14.), (35., 50.), (85., 14.), (85., 50.), (100., 50.), (100., 56.), (0., 56.)], upper);
    tile.poly(&[(0., 70.), (100., 70.), (100., 76.), (85., 76.), (65., 90.), (65., 76.), (35., 76.), (15., 90.), (15., 76.), (0., 76.)], lower);
}

fn zig(tile: &mut Tile, amplitude: f32, thickness: f32, color: u32) {
    let top = 50. - thickness / 2.;
    let bottom = 50. + thickness / 2.;
    tile.poly(
        &[
            (0., top),
            (25., top - amplitude),
            (50., top),
            (75., top + amplitude),
            (100., top),
            (100., bottom),
            (75., bottom + amplitude),
            (50., bottom),
            (25., bottom - amplitude),
            (0., bottom),
        ],
        color,
    );
}

fn flourished_triangle(tile: &mut Tile, upper: u32, lower: u32, detail: u32) {
    band(tile, 46., 8., detail);
    tile.poly(&[(4., 46.), (48., 7.), (92., 46.)], upper);
    tile.poly(&[(8., 54.), (94., 54.), (50., 92.)], lower);
    diamond(tile, (50., 50.), (13., 16.), detail);
}

fn torn(tile: &mut Tile, top: u32, shade: u32) {
    tile.poly(
        &[
            (0., 28.),
            (10., 18.),
            (34., 28.),
            (46., 12.),
            (77., 22.),
            (93., 15.),
            (100., 28.),
            (100., 73.),
            (94., 82.),
            (76., 74.),
            (60., 90.),
            (39., 79.),
            (22., 83.),
            (0., 73.),
        ],
        top,
    );
    tile.poly(
        &[
            (0., 67.),
            (21., 74.),
            (41., 67.),
            (61., 79.),
            (75., 68.),
            (100., 67.),
            (100., 75.),
            (75., 77.),
            (65., 85.),
            (39., 75.),
            (19., 81.),
            (0., 73.),
        ],
        shade,
    );
}

fn weave_strips(tile: &mut Tile, color: u32, accent: u32) {
    rails(tile, &[19., 65.], 16., accent);
    for x in [12., 58.] {
        tile.poly(&[(x, 12.), (x + 13., 12.), (x + 29., 88.), (x + 16., 88.)], color);
    }
    tile.rect(51., 19., 23., 16., accent);
}

#[allow(clippy::too_many_lines, reason = "One explicit match arm per named decorative art design")]
pub(super) fn draw(t: &mut Tile, name: &str) -> bool {
    match name {
        "archedScallops" => {
            t.path("M 0 53 Q 25 0 50 53 Q 75 0 100 53 V 64 Q 75 11 50 64 Q 25 11 0 64 Z", RUST);
            t.path("M 0 70 Q 25 17 50 70 Q 75 17 100 70 V 78 Q 75 25 50 78 Q 25 25 0 78 Z", GOLD);
        }
        "basicBlackDashes" => basic_mark(t, "dash", false),
        "basicBlackDots" => basic_mark(t, "dot", false),
        "basicBlackSquares" => basic_mark(t, "square", false),
        "basicThinLines" => rails(t, &[27., 69.], 4., BLACK),
        "basicWhiteDashes" => basic_mark(t, "dash", true),
        "basicWhiteDots" => basic_mark(t, "dot", true),
        "basicWhiteSquares" => basic_mark(t, "square", true),
        "basicWideInline" => {
            rails(t, &[21., 71.], 8., BLACK);
            band(t, 33., 8., BLACK);
        }
        "basicWideMidline" => {
            rails(t, &[23., 72.], 5., BLACK);
            band(t, 42., 16., BLACK);
        }
        "basicWideOutline" => {
            rails(t, &[17., 67.], 16., BLACK);
            rails(t, &[39., 55.], 5., BLACK);
        }
        "celticKnotwork" => {
            band(t, 17., 66., 0x153b39);
            linked_loops(t, GOLD, CREAM, true);
            rails(t, &[18., 78.], 4., MINT);
        }
        "certificateBanner" => {
            band(t, 22., 56., NAVY);
            rails(t, &[22., 73.], 5., GOLD);
            t.poly(&[(5., 36.), (95., 36.), (82., 50.), (95., 64.), (5., 64.), (18., 50.)], 0x4864a7);
            diamond(t, (50., 50.), (11., 9.), GOLD);
        }
        "chainLink" => {
            t.path("M 0 44 H 33 Q 46 44 46 50 Q 46 56 33 56 H 0 Z M 100 44 H 67 Q 54 44 54 50 Q 54 56 67 56 H 100 Z", GRAY);
            t.path("M 22 30 H 78 C 97 30 97 70 78 70 H 22 C 3 70 3 30 22 30 Z M 22 39 C 14 39 14 61 22 61 H 78 C 86 61 86 39 78 39 Z", INK);
            t.line(&[(27., 35.), (71., 35.)], 4., 0xd1d9de);
        }
        "checkedBarBlack" => checked_bar(t, WHITE),
        "checkedBarColor" => {
            band(t, 21., 58., NAVY);
            for (i, color) in [GOLD, TEAL, RUST].into_iter().enumerate() {
                t.rect(5. + i as f32 * 32., 29., 26., 42., color);
            }
        }
        "checkered" => {
            band(t, 25., 50., WHITE);
            for (x, top) in [(0., true), (25., false), (50., true), (75., false)] {
                let y = if top { 25. } else { 50. };
                t.rect(x, y, 25., 25., BLACK);
            }
            rails(t, &[22., 75.], 3., BLACK);
        }
        "circlesLines" => {
            band(t, 47., 6., NAVY);
            outlined_circle(t, 50., 50., 22., NAVY, CREAM);
            t.circle(50., 50., 8., GOLD);
        }
        "circlesRectangles" => {
            band(t, 47., 6., PLUM);
            t.rect(7., 32., 30., 36., BLUE);
            outlined_circle(t, 69., 50., 21., PLUM, CREAM);
        }
        "classicalWave" => {
            band(t, 72., 6., BLACK);
            t.path("M 0 59 C 31 59 20 19 53 19 C 77 19 85 43 66 53 C 50 62 38 50 46 40 C 54 30 67 40 60 44 C 56 35 47 47 56 48 C 70 54 78 27 54 28 C 30 29 39 68 0 68 Z M 100 59 H 87 L 74 68 H 100 Z", BLACK);
        }
        "confetti" => confetti(t, [RUST, GOLD, TEAL, NAVY], false, false),
        "confettiGrays" => confetti(t, [0x3b4148, GRAY, 0xa8acb3, 0x202429], false, false),
        "confettiOutline" => confetti(t, [PLUM, TEAL, GOLD, NAVY], true, false),
        "confettiStreamers" => confetti(t, [TEAL, GOLD, RUST, PLUM], false, true),
        "confettiWhite" => {
            band(t, 7., 86., NAVY);
            confetti(t, [WHITE, 0xbad4e4, WHITE, 0xd6e4f1], false, false);
        }
        "cornerTriangles" => {
            t.poly(&[(0., 18.), (31., 18.), (0., 49.)], GOLD);
            t.poly(&[(100., 18.), (69., 18.), (100., 49.)], GOLD);
            t.poly(&[(0., 81.), (31., 81.), (0., 50.)], TEAL);
            t.poly(&[(100., 81.), (69., 81.), (100., 50.)], TEAL);
            diamond(t, (50., 50.), (18., 18.), NAVY);
        }
        "couponCutoutDashes" => {
            t.rect(0., 39., 33., 22., BLACK);
            t.rect(67., 39., 33., 22., BLACK);
            t.path("M 36 29 L 62 57 L 57 60 L 34 34 Z M 64 26 L 70 29 L 44 61 L 40 58 Z", BLACK);
            outlined_circle(t, 39., 66., 9., BLACK, WHITE);
            outlined_circle(t, 61., 66., 9., BLACK, WHITE);
        }
        "couponCutoutDots" => {
            for x in [17., 39., 61., 83.] {
                t.circle(x, 50., 6., BLACK);
            }
        }
        "crazyMaze" => {
            rails(t, &[16., 79.], 6., INK);
            t.line(
                &[(0., 42.), (20., 42.), (20., 68.), (38., 68.), (38., 33.), (62., 33.), (62., 60.), (82., 60.), (82., 42.), (100., 42.)],
                6.,
                INK,
            );
            t.line(&[(46., 65.), (51., 65.), (51., 44.), (56., 44.)], 5., GRAY);
        }
        "crossStitch" => {
            t.standalone = true;
            t.line(&[(22., 22.), (78., 78.)], 9., RUST);
            t.line(&[(78., 22.), (22., 78.)], 9., PLUM);
            t.line(&[(25., 26.), (74., 75.)], 2., GOLD);
            t.line(&[(75., 25.), (26., 74.)], 2., CREAM);
        }
        "decoArch" => arch(t, BLACK, Some(GRAY)),
        "decoArchColor" => arch(t, TEAL, Some(GOLD)),
        "decoBlocks" => {
            rails(t, &[13., 80.], 7., NAVY);
            for (x, y, color) in [(0., 28., NAVY), (21., 55., TEAL), (45., 38., GOLD), (72., 24., RUST)] {
                t.rect(x, y, 18., 20., color);
            }
        }
        "diamondsGray" => {
            band(t, 48., 4., GRAY);
            diamond(t, (50., 50.), (33., 31.), 0x3a454c);
            diamond(t, (50., 50.), (23., 21.), 0xbfc5cb);
            diamond(t, (50., 50.), (12., 10.), GRAY);
        }
        "doubleD" => {
            band(t, 46., 8., TEAL);
            t.path("M 19 24 H 42 C 70 24 70 76 42 76 H 19 Z M 27 33 V 67 H 42 C 59 67 59 33 42 33 Z", NAVY);
            t.path("M 58 24 H 81 V 76 H 58 C 30 76 30 24 58 24 Z M 73 33 H 58 C 41 33 41 67 58 67 H 73 Z", TEAL);
        }
        "doubleDiamonds" => {
            band(t, 48., 4., GOLD);
            for (x, color) in [(31., PLUM), (69., NAVY)] {
                diamond(t, (x, 50.), (24., 27.), color);
                diamond(t, (x, 50.), (14., 14.), GOLD);
            }
        }
        "eclipsingSquares1" | "eclipsingSquares2" => {
            t.standalone = true;
            let second = name == "eclipsingSquares2";
            let (a, b) = if second { (NAVY, GOLD) } else { (PLUM, MINT) };
            t.rect(14., 23., 49., 49., b);
            if second {
                diamond(t, (61., 57.), (34., 36.), a);
                diamond(t, (61., 57.), (18., 19.), b);
            } else {
                outlined_square(t, 37., 32., 48., a, WHITE);
            }
        }
        "film" => {
            band(t, 16., 68., BLACK);
            t.rect(8., 33., 84., 34., 0x5c646e);
            t.rect(15., 38., 70., 24., 0x88939d);
            for x in [7., 31., 56., 81.] {
                t.rect(x, 20., 12., 7., CREAM);
                t.rect(x, 73., 12., 7., CREAM);
            }
        }
        "gradient" => {
            for (i, color) in [0xf1e7ef, 0xd8bdd7, 0xaa82b1, 0x774b88, 0x52315f, 0x412441, 0x251b30].into_iter().enumerate() {
                band(t, 19. + i as f32 * 9., 9., color);
            }
        }
        "handmade1" => {
            rails(t, &[21., 74.], 5., RUST);
            zig(t, 15., 7., GOLD);
            t.circle(50., 55., 8., TEAL);
        }
        "handmade2" => {
            band(t, 28., 44., 0xe8cbbb);
            t.line(&[(0., 44.), (7., 44.), (21., 32.), (39., 59.), (65., 37.), (79., 60.), (93., 44.), (100., 44.)], 7., PLUM);
            for (x, y) in [(23., 62.), (49., 27.), (78., 33.)] {
                t.circle(x, y, 6., RUST);
            }
        }
        "heebieJeebies" => {
            band(t, 46., 8., NAVY);
            t.path("M 4 53 L 16 26 L 31 30 L 27 12 L 49 22 L 64 12 L 61 33 L 84 26 L 73 55 L 90 70 L 67 68 L 63 89 L 48 76 L 24 90 L 29 68 Z", PLUM);
            t.path("M 27 51 Q 49 31 73 47 Q 49 66 27 51 Z", WHITE);
            t.circle(50., 49., 7., BLACK);
        }
        "hypnotic" => {
            t.standalone = true;
            t.path("M 53 7 C 87 7 96 32 94 55 C 91 81 72 95 46 95 C 23 95 8 77 7 55 C 5 31 22 15 46 14 C 70 13 84 32 82 52 C 80 70 69 81 51 81 C 32 81 21 68 21 52 C 21 35 33 26 49 26 C 64 26 73 36 70 51 C 68 64 56 68 46 65 C 33 61 32 50 38 42 C 44 35 57 37 58 46 C 55 42 47 43 44 46 C 40 52 46 57 51 57 C 60 57 63 48 61 43 C 58 33 45 31 37 37 C 26 46 27 60 36 69 C 49 81 68 72 73 58 C 81 37 69 22 50 21 C 29 20 14 38 15 55 C 16 77 31 87 47 87 C 70 87 85 72 87 53 C 89 26 74 14 53 7 Z", NAVY);
            t.circle(51., 49., 3., GOLD);
        }
        "marquee" | "marqueeToothed" => {
            band(t, 25., 50., PLUM);
            rails(t, &[22., 72.], 6., GOLD);
            for x in [13., 37., 63., 87.] {
                t.circle(x, 50., 7., CREAM);
            }
            if name == "marqueeToothed" {
                t.poly(&[(0., 23.), (13., 7.), (26., 23.), (40., 8.), (50., 23.), (63., 7.), (75., 23.), (88., 8.), (100., 23.)], GOLD);
                t.poly(&[(0., 77.), (13., 93.), (26., 77.), (40., 92.), (50., 77.), (63., 93.), (75., 77.), (88., 92.), (100., 77.)], GOLD);
            }
        }
        "mosaic" => {
            band(t, 20., 60., 0xe6dcd0);
            for (x, y, color) in [
                (2., 23., NAVY),
                (27., 22., TEAL),
                (52., 23., GOLD),
                (77., 22., BLUE),
                (2., 52., RUST),
                (27., 53., GOLD),
                (52., 52., NAVY),
                (77., 53., TEAL),
            ] {
                t.poly(&[(x, y + 2.), (x + 20., y), (x + 21., y + 23.), (x + 1., y + 24.)], color);
            }
        }
        "northwest" | "southwest" => {
            let (a, b, c) = if name == "northwest" { (TEAL, NAVY, MINT) } else { (RUST, GOLD, CREAM) };
            band(t, 16., 68., a);
            rails(t, &[20., 74.], 6., c);
            t.poly(
                &[
                    (0., 43.),
                    (19., 43.),
                    (19., 32.),
                    (32., 32.),
                    (32., 24.),
                    (68., 24.),
                    (68., 32.),
                    (81., 32.),
                    (81., 43.),
                    (100., 43.),
                    (100., 57.),
                    (81., 57.),
                    (81., 68.),
                    (68., 68.),
                    (68., 76.),
                    (32., 76.),
                    (32., 68.),
                    (19., 68.),
                    (19., 57.),
                    (0., 57.),
                ],
                b,
            );
            diamond(t, (50., 50.), (18., 15.), c);
        }
        "ovals" => {
            t.standalone = true;
            t.ellipse(50., 50., 39., 27., PLUM);
            t.ellipse(50., 50., 30., 18., CREAM);
            t.ellipse(50., 50., 20., 9., GOLD);
        }
        "papyrus" => {
            torn(t, 0xeed6a2, 0xd4ae72);
            t.line(&[(0., 43.), (4., 43.), (18., 40.), (58., 43.), (66., 38.), (96., 43.), (100., 43.)], 3., 0xc4a475);
            t.line(&[(5., 56.), (38., 59.), (47., 55.), (89., 59.)], 3., 0xab8755);
        }
        "postageStamp" => {
            t.standalone = true;
            t.path("M 12 12 H 20 Q 20 23 28 23 Q 36 23 36 12 H 42 Q 42 23 50 23 Q 58 23 58 12 H 64 Q 64 23 72 23 Q 80 23 80 12 H 88 V 21 Q 77 21 77 29 Q 77 37 88 37 V 42 Q 77 42 77 50 Q 77 58 88 58 V 63 Q 77 63 77 71 Q 77 79 88 79 V 88 H 80 Q 80 77 72 77 Q 64 77 64 88 H 58 Q 58 77 50 77 Q 42 77 42 88 H 36 Q 36 77 28 77 Q 20 77 20 88 H 12 V 79 Q 23 79 23 71 Q 23 63 12 63 V 58 Q 23 58 23 50 Q 23 42 12 42 V 37 Q 23 37 23 29 Q 23 21 12 21 Z", NAVY);
            t.rect(30., 30., 40., 40., BLUE);
            diamond(t, (50., 50.), (14., 13.), CREAM);
        }
        "pyramids" | "pyramidsAbove" => {
            let baseline = if name == "pyramidsAbove" { 70. } else { 61. };
            band(t, baseline, 7., 0x946545);
            let apex = 98. - baseline;
            t.poly(&[(7., baseline), (48., apex - 11.), (91., baseline)], GOLD);
            t.poly(&[(48., apex - 11.), (91., baseline), (61., baseline)], 0xb67541);
            if name == "pyramids" {
                t.poly(&[(59., baseline), (79., 43.), (100., baseline)], CREAM);
            }
        }
        "quadrants" => {
            t.standalone = true;
            t.circle(50., 50., 35., NAVY);
            t.path("M 50 15 A 35 35 0 0 1 85 50 H 50 Z M 50 85 A 35 35 0 0 1 15 50 H 50 Z", GOLD);
            t.line(&[(15., 50.), (85., 50.)], 4., CREAM);
            t.line(&[(50., 15.), (50., 85.)], 4., CREAM);
        }
        "sawtooth" => sawtooth(t, RUST, GOLD),
        "sawtoothGray" => sawtooth(t, 0x434b53, 0xa5aeb6),
        "seattle" => {
            band(t, 71., 8., NAVY);
            for (x, y, w, color) in [(8., 47., 14., BLUE), (24., 37., 16., TEAL), (61., 28., 15., BLUE), (79., 50., 15., NAVY)] {
                t.rect(x, y, w, 72. - y, color);
            }
            t.rect(48., 23., 5., 48., NAVY);
            t.ellipse(51., 28., 11., 5., NAVY);
            t.ellipse(51., 23., 8., 3., MINT);
        }
        "shadowedSquares" => {
            t.standalone = true;
            t.rect(29., 33., 53., 53., GRAY);
            outlined_square(t, 18., 19., 53., 0x374655, 0xc1cad1);
        }
        "sharksTeeth" => teeth(t, NAVY, Some(BLUE)),
        "swirligig" => {
            t.path("M 0 59 C 17 59 15 29 31 29 C 45 29 52 48 45 60 C 38 73 20 74 20 60 C 20 51 32 48 36 54 C 30 51 22 58 28 63 C 35 70 45 55 40 44 C 29 24 24 67 0 67 Z M 100 59 C 84 59 86 29 69 29 C 55 29 48 48 55 60 C 62 73 80 74 80 60 C 80 51 68 48 64 54 C 70 51 78 58 72 63 C 65 70 55 55 60 44 C 71 24 76 67 100 67 Z", TEAL);
            diamond(t, (50., 23.), (8., 11.), GOLD);
        }
        "tornPaper" => torn(t, 0xddb693, 0xa77360),
        "tornPaperBlack" => torn(t, BLACK, GRAY),
        "triangleParty" => flourished_triangle(t, RUST, TEAL, GOLD),
        "triangles" => teeth(t, NAVY, Some(GOLD)),
        "tribal1" => {
            rails(t, &[17., 78.], 5., BLACK);
            flourished_triangle(t, BLACK, BLACK, 0x9ca6ab);
        }
        "tribal2" => {
            band(t, 15., 70., 0x473430);
            diamond(t, (50., 50.), (42., 27.), RUST);
            diamond(t, (50., 50.), (29., 15.), CREAM);
            diamond(t, (50., 50.), (19., 10.), 0x473430);
            rails(t, &[18., 76.], 5., GOLD);
        }
        "tribal3" => {
            band(t, 22., 56., BLACK);
            zig(t, 19., 8., CREAM);
            for x in [13., 39., 65., 89.] {
                t.circle(x, 35., 4., GOLD);
                t.circle(x, 65., 4., GOLD);
            }
        }
        "tribal4" => {
            rails(t, &[13., 79.], 8., TEAL);
            for x in [0., 36., 72.] {
                t.poly(&[(x, 26.), (x + 15., 26.), (x + 27., 72.), (x + 12., 72.)], RUST);
            }
            diamond(t, (50., 50.), (12., 13.), GOLD);
        }
        "tribal5" => {
            band(t, 18., 64., 0x452d46);
            rails(t, &[21., 74.], 5., GOLD);
            for x in [17., 50., 83.] {
                t.circle(x, 50., 12., 0xe5b473);
                t.circle(x, 50., 5., 0x452d46);
            }
        }
        "tribal6" => {
            band(t, 13., 74., CREAM);
            sawtooth(t, BLACK, RUST);
            rails(t, &[14., 84.], 4., BLACK);
        }
        "twistedLines1" => linked_loops(t, NAVY, BLUE, false),
        "twistedLines2" => {
            band(t, 21., 58., PLUM);
            linked_loops(t, CREAM, GOLD, true);
        }
        "vine" => {
            t.path("M 0 51 C 21 51 31 24 51 24 C 70 24 80 51 100 51 V 58 C 79 58 66 31 51 31 C 35 31 21 58 0 58 Z", 0x39724b);
            t.path("M 20 42 Q 6 41 9 24 Q 27 24 20 42 Z M 50 27 Q 45 4 65 8 Q 70 23 50 27 Z M 72 47 Q 65 68 48 61 Q 48 44 72 47 Z M 88 54 Q 97 59 96 83 Q 75 79 88 54 Z", 0x72a45c);
            for x in [10., 42., 85.] {
                t.circle(x, 68., 5., PLUM);
            }
        }
        "waveline" => {
            t.path("M 0 44 C 16 44 16 21 33 21 C 58 21 46 67 68 67 C 84 67 84 44 100 44 V 54 C 84 54 84 77 68 77 C 44 77 53 31 33 31 C 16 31 16 54 0 54 Z", TEAL);
        }
        "weavingAngles" => {
            band(t, 19., 62., CREAM);
            zig(t, 22., 12., NAVY);
            t.poly(&[(0., 59.), (25., 71.), (50., 49.), (75., 27.), (100., 59.), (100., 70.), (75., 39.), (50., 61.), (25., 82.), (0., 70.)], TEAL);
        }
        "weavingBraid" => {
            band(t, 19., 62., 0x633e47);
            linked_loops(t, GOLD, CREAM, true);
            rails(t, &[19., 77.], 4., 0xcc8d6f);
        }
        "weavingRibbon" => {
            band(t, 24., 52., NAVY);
            linked_loops(t, BLUE, MINT, true);
        }
        "weavingStrips" => weave_strips(t, PLUM, GOLD),
        "woodwork" => {
            band(t, 19., 62., 0xae673d);
            rails(t, &[21., 74.], 5., 0xe4bb85);
            t.path("M 0 41 C 24 41 28 29 51 29 C 78 29 77 41 100 41 V 46 C 75 46 77 34 51 34 C 28 34 25 46 0 46 Z M 0 60 C 27 60 25 66 53 66 C 71 66 81 56 100 60 V 64 C 81 60 72 70 53 70 C 27 70 24 64 0 64 Z", 0x7e4937);
            diamond(t, (51., 50.), (17., 10.), 0xe4bb85);
            diamond(t, (51., 50.), (9., 5.), 0x7e4937);
        }
        "xIllusions" => {
            band(t, 17., 66., 0x242735);
            t.poly(&[(0., 21.), (15., 21.), (100., 74.), (100., 83.), (85., 83.), (0., 30.)], WHITE);
            t.poly(&[(0., 74.), (85., 21.), (100., 21.), (100., 30.), (15., 83.), (0., 83.)], 0xb8c0d6);
            diamond(t, (50., 51.), (10., 9.), 0x242735);
        }
        "zanyTriangles" => {
            t.standalone = true;
            t.poly(&[(5., 30.), (32., 12.), (28., 54.)], PLUM);
            t.poly(&[(20., 65.), (67., 32.), (54., 87.)], GOLD);
            t.poly(&[(65., 24.), (93., 38.), (77., 65.)], TEAL);
            t.poly(&[(77., 58.), (98., 73.), (67., 83.)], RUST);
        }
        "zigZag" => zig(t, 23., 10., BLACK),
        "zigZagStitch" => {
            zig(t, 22., 5., GRAY);
            for (x, y) in [(14., 40.), (34., 36.), (50., 50.), (66., 66.), (85., 62.)] {
                t.line(&[(x - 5., y - 7.), (x + 5., y + 7.)], 5., RUST);
            }
        }
        _ => return false,
    }
    true
}
