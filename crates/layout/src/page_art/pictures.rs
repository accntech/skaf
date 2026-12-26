//! Original vector illustrations for the pictorial page border designs.
use super::Tile;

const DARK: u32 = 0x292f42;
const NAVY: u32 = 0x254564;
const CREAM: u32 = 0xfff4d6;
const WHITE: u32 = 0xffffff;
const GOLD: u32 = 0xf4b342;
const ORANGE: u32 = 0xed783c;
const RED: u32 = 0xd54754;
const WINE: u32 = 0x942f57;
const PINK: u32 = 0xef8fac;
const PURPLE: u32 = 0x77519e;
const BLUE: u32 = 0x4a80c1;
const SKY: u32 = 0x89cad7;
const TEAL: u32 = 0x3d9089;
const GREEN: u32 = 0x507b51;
const MINT: u32 = 0x88af70;
const BROWN: u32 = 0x875333;

pub(super) fn draw(t: &mut Tile, name: &str) -> bool {
    match name {
        "apples" => apple(t),
        "babyPacifier" => pacifier(t),
        "babyRattle" => rattle(t),
        "balloons3Colors" => balloons(t),
        "balloonsHotAir" => hot_air(t),
        "bats" => bat(t),
        "birds" => bird(t),
        "birdsFlight" => bird_flight(t),
        "cabins" => house(t, false),
        "cakeSlice" => cake(t),
        "candyCorn" => candy(t),
        "champagneBottle" => bottle(t),
        "christmasTree" => tree(t, true),
        "clocks" => clock(t),
        "compass" => compass(t),
        "creaturesButterfly" => butterfly(t),
        "creaturesFish" => fish(t),
        "creaturesInsects" => beetle(t, false),
        "creaturesLadyBug" => beetle(t, true),
        "cup" => cup(t, false),
        "earth1" => earth(t, false),
        "earth2" => earth(t, true),
        "eggsBlack" => t.path("M50 13C73 13 87 49 85 62C83 96 17 96 15 62C13 49 27 13 50 13Z", 0),
        "fans" => fan(t),
        "firecrackers" => firecracker(t),
        "flowersBlockPrint" | "flowersDaisies" | "flowersModern1" | "flowersModern2" | "flowersPansy" | "flowersRedRose" | "flowersRoses"
        | "flowersTeacup" | "flowersTiny" | "poinsettias" | "whiteFlowers" => flower(t, name),
        "gems" => gem(t),
        "gingerbreadMan" => gingerbread(t),
        "heartBalloon" => heart_balloon(t),
        "heartGray" => heart(t, 50., 49., 0.86, 0x757682),
        "hearts" => {
            heart(t, 35., 52., 0.70, WINE);
            heart(t, 65., 43., 0.57, PINK);
        }
        "holly" => holly(t),
        "houseFunky" => house(t, true),
        "iceCreamCones" => ice_cream(t),
        "lightBulb" => bulb(t),
        "lightning1" => lightning(t, false),
        "lightning2" => lightning(t, true),
        "mapPins" => map_pin(t),
        "mapleLeaf" => maple(t),
        "mapleMuffins" => muffin(t),
        "moons" => moon(t),
        "musicNotes" => music_note(t),
        "packages" => gift(t),
        "palmsBlack" => palm(t, true),
        "palmsColor" => palm(t, false),
        "paperClips" => paperclip(t),
        "partyFavor" => favor(t),
        "partyGlass" => party_glass(t),
        "pencils" => pencil(t),
        "people" => person(t, false, false),
        "peopleWaving" => person(t, true, false),
        "peopleHats" => person(t, false, true),
        "pumpkin1" => pumpkin(t),
        "pushPinNote2" => pinned(t, false),
        "pushPinNote1" => pinned(t, true),
        "rings" => rings(t),
        "safari" => safari(t),
        "scaredCat" => cat(t),
        "shorebirdTracks" => tracks(t),
        "skyrocket" => rocket(t),
        "snowflakeFancy" => snowflake(t, true),
        "snowflakes" => snowflake(t, false),
        "sombrero" => sombrero(t),
        "stars" => star(t, 50., 50., 36., GOLD),
        "starsTop" => {
            star(t, 50., 42., 29., GOLD);
            star(t, 21., 74., 10., ORANGE);
            star(t, 79., 74., 10., ORANGE);
        }
        "stars3d" => star_3d(t),
        "starsBlack" => star(t, 50., 50., 35., 0),
        "starsShadowed" => {
            star(t, 53., 55., 34., WINE);
            star(t, 46., 46., 34., PINK);
        }
        "sun" => sun(t),
        "trees" => tree(t, false),
        _ => return false,
    }
    true
}

fn apple(t: &mut Tile) {
    t.path("M49 31C27 19 13 36 17 55C22 78 32 87 49 80C69 88 81 68 83 51C85 34 67 22 49 31Z", RED);
    t.path("M78 37C79 58 66 76 49 80C70 89 86 61 82 48Z", WINE);
    t.path("M47 36C48 25 47 20 43 15L50 12C54 21 54 29 52 36Z", BROWN);
    t.path("M51 25C54 15 66 11 76 14C72 23 61 30 51 28Z", GREEN);
    t.ellipse(31., 44., 4., 7., PINK);
}

fn pacifier(t: &mut Tile) {
    t.ellipse(50., 33., 15., 21., CREAM);
    t.path("M14 42C27 33 39 44 50 44C61 44 73 33 86 42C85 58 73 68 50 68C27 68 15 58 14 42Z", TEAL);
    t.circle(28., 51., 4., SKY);
    t.circle(72., 51., 4., SKY);
    t.path("M50 51A19 19 0 1 1 49.99 89A19 19 0 0 1 50 51ZM50 58A12 12 0 1 0 50.01 82A12 12 0 0 0 50 58Z", PURPLE);
}

fn rattle(t: &mut Tile) {
    t.path("M44 49H56L60 78Q50 90 40 78Z", TEAL);
    t.circle(50., 35., 24., PURPLE);
    t.path("M28 27Q50 36 72 27L74 38Q50 48 26 38Z", PINK);
    t.circle(43., 20., 4., WHITE);
    t.circle(59., 45., 4., GOLD);
    t.circle(46., 45., 3., CREAM);
}

fn balloons(t: &mut Tile) {
    for (x, y, color) in [(25., 40., SKY), (51., 29., RED), (75., 40., GOLD)] {
        t.line(&[(x, y + 17.), (x + 4., y + 29.), (53., 83.)], 2., BROWN);
        t.ellipse(x, y, 16., 21., color);
        t.poly(&[(x, y + 17.), (x - 4., y + 22.), (x + 4., y + 22.)], color);
        t.ellipse(x - 5., y - 7., 2.5, 5., CREAM);
    }
}

fn hot_air(t: &mut Tile) {
    t.line(&[(32., 58.), (43., 78.), (57., 78.), (68., 58.)], 2., BROWN);
    t.path("M50 11C13 11 14 38 28 57L42 69H58L72 57C86 38 87 11 50 11Z", GOLD);
    t.path("M50 11C27 12 29 44 43 69H57C71 44 73 12 50 11Z", RED);
    t.path("M41 75H59L56 88H44Z", BROWN);
    t.rect(40., 74., 20., 4., ORANGE);
}

fn bat(t: &mut Tile) {
    t.path("M50 72C43 59 35 56 27 65C28 50 20 45 10 48Q18 30 14 22Q32 24 41 45L45 33L50 38L55 33L59 45Q68 24 86 22Q82 30 90 48C80 45 72 50 73 65C65 56 57 59 50 72Z", DARK);
    t.poly(&[(15., 24.), (41., 45.), (30., 44.)], PURPLE);
    t.poly(&[(85., 24.), (59., 45.), (70., 44.)], PURPLE);
    t.circle(46., 46., 2., GOLD);
    t.circle(54., 46., 2., GOLD);
}

fn bird(t: &mut Tile) {
    t.line(&[(41., 67.), (41., 81.), (50., 81.)], 3., BROWN);
    t.line(&[(57., 66.), (57., 79.), (66., 79.)], 3., BROWN);
    t.path("M15 39L41 44Q48 37 57 39C53 26 64 20 73 25Q83 30 78 44Q74 72 49 73C31 74 26 61 15 39Z", TEAL);
    t.path("M27 46Q41 41 65 51Q58 70 46 68Q36 66 27 46Z", SKY);
    t.poly(&[(77., 32.), (87., 36.), (77., 42.)], GOLD);
    t.circle(72., 32., 2.4, DARK);
}

fn bird_flight(t: &mut Tile) {
    t.path("M12 33Q36 32 54 52Q68 40 86 36L88 43Q72 49 69 58Q59 67 47 60Q27 56 12 33Z", NAVY);
    t.path("M45 55Q51 24 69 16Q69 36 60 55Z", BLUE);
    t.path("M47 61Q54 69 45 82L62 68L67 60Z", BLUE);
    t.circle(78., 42., 2., WHITE);
}

fn house(t: &mut Tile, funky: bool) {
    let (wall, roof) = if funky { (SKY, PURPLE) } else { (GOLD, BROWN) };
    if funky {
        t.poly(&[(25., 39.), (78., 48.), (72., 82.), (17., 75.)], wall);
        t.poly(&[(12., 43.), (59., 13.), (86., 53.)], roof);
        t.poly(&[(42., 57.), (58., 59.), (54., 80.), (39., 78.)], TEAL);
        t.circle(57., 35., 7., CREAM);
    } else {
        t.rect(19., 43., 62., 36., wall);
        t.rect(66., 22., 9., 19., WINE);
        t.poly(&[(13., 46.), (50., 18.), (87., 46.)], roof);
        t.rect(42., 52., 16., 27., BROWN);
        t.rect(26., 52., 10., 10., CREAM);
        t.rect(64., 52., 10., 10., CREAM);
        for y in [49., 64., 73.] {
            t.line(&[(20., y), (41., y)], 2., ORANGE);
            t.line(&[(59., y), (80., y)], 2., ORANGE);
        }
    }
}

fn cake(t: &mut Tile) {
    t.poly(&[(17., 45.), (82., 47.), (80., 78.), (17., 75.)], GOLD);
    t.poly(&[(17., 46.), (82., 47.), (81., 55.), (17., 54.)], WINE);
    t.poly(&[(17., 61.), (81., 63.), (80., 69.), (17., 67.)], RED);
    t.path("M16 45L64 20Q78 26 85 47Q65 59 54 47Q45 56 37 47Q27 53 16 45Z", PINK);
    t.circle(64., 25., 7., RED);
    t.path("M64 25Q60 17 72 14Q63 17 67 24Z", BROWN);
}

fn candy(t: &mut Tile) {
    t.path("M45 19Q50 11 55 19L82 67Q90 83 73 85H27Q10 83 18 67Z", GOLD);
    t.poly(&[(22., 60.), (78., 60.), (64., 34.), (36., 34.)], ORANGE);
    t.path("M36 35L45 19Q50 11 55 19L64 35Z", CREAM);
}

fn bottle(t: &mut Tile) {
    t.path("M45 17H56V33C56 46 67 50 67 61V79Q67 85 60 85H40Q33 85 33 79V61C33 50 45 46 45 33Z", GREEN);
    t.rect(43., 14., 15., 20., GOLD);
    t.rect(35., 55., 30., 19., CREAM);
    t.poly(&[(50., 58.), (58., 64.), (50., 71.), (42., 64.)], ORANGE);
    t.line(&[(48., 14.), (48., 29.)], 2., CREAM);
}

fn tree(t: &mut Tile, festive: bool) {
    t.rect(45., 66., 10., 16., BROWN);
    if festive {
        t.poly(&[(50., 25.), (72., 51.), (63., 51.), (80., 73.), (20., 73.), (37., 51.), (28., 51.)], GREEN);
        star(t, 50., 22., 11., GOLD);
        for (x, y, color) in [(45., 44., RED), (58., 49., GOLD), (35., 61., PINK), (63., 64., ORANGE)] {
            t.circle(x, y, 3.6, color);
        }
    } else {
        t.path("M27 39Q22 24 37 21Q44 10 53 19Q69 15 70 33Q89 39 79 53Q79 70 59 67Q48 75 39 66Q20 73 17 55Q15 44 27 39Z", GREEN);
        t.path("M23 50Q33 48 31 35Q46 38 48 22Q59 35 66 31Q66 46 79 48Q63 57 52 52Q37 62 23 50Z", MINT);
    }
}

fn clock(t: &mut Tile) {
    t.circle(50., 50., 35., BROWN);
    t.circle(50., 50., 29., CREAM);
    for (x, y) in [(50., 26.), (74., 50.), (50., 74.), (26., 50.)] {
        t.circle(x, y, 2.4, BROWN);
    }
    t.line(&[(42., 34.), (50., 50.), (64., 43.)], 4., DARK);
    t.circle(50., 50., 4., RED);
}

fn compass(t: &mut Tile) {
    t.circle(50., 50., 34., NAVY);
    t.circle(50., 50., 30., CREAM);
    t.poly(&[(62., 21.), (58., 58.), (37., 78.), (42., 43.)], TEAL);
    t.poly(&[(62., 21.), (58., 58.), (42., 43.)], RED);
    t.circle(50., 50., 4., GOLD);
}

fn butterfly(t: &mut Tile) {
    t.path("M50 49C37 20 11 13 12 36C13 46 24 54 34 57C10 64 28 89 46 66L50 57L54 66C72 89 90 64 66 57C76 54 87 46 88 36C89 13 63 20 50 49Z", PURPLE);
    t.path("M46 48Q24 25 20 33Q16 43 43 54ZM54 48Q76 25 80 33Q84 43 57 54Z", PINK);
    t.ellipse(33., 66., 7., 6., GOLD);
    t.ellipse(67., 66., 7., 6., GOLD);
    t.ellipse(50., 54., 4., 15., DARK);
    t.line(&[(49., 44.), (44., 35.), (40., 35.)], 2., DARK);
    t.line(&[(51., 44.), (56., 35.), (60., 35.)], 2., DARK);
}

fn fish(t: &mut Tile) {
    t.poly(&[(40., 39.), (50., 22.), (62., 40.)], NAVY);
    t.poly(&[(31., 48.), (12., 34.), (12., 67.), (31., 53.)], BLUE);
    t.path("M26 51C44 25 77 28 87 51C72 75 43 75 26 51Z", TEAL);
    t.path("M59 33Q45 49 59 68L52 69Q37 50 52 33Z", SKY);
    t.circle(73., 46., 5., CREAM);
    t.circle(74., 46., 2., DARK);
}

fn beetle(t: &mut Tile, ladybug: bool) {
    for y in [39., 52., 66.] {
        t.line(&[(33., y), (23., y - 4.), (17., y + 3.)], 3., DARK);
        t.line(&[(67., y), (77., y - 4.), (83., y + 3.)], 3., DARK);
    }
    t.circle(50., 30., 13., DARK);
    t.line(&[(44., 24.), (37., 15.)], 3., DARK);
    t.line(&[(56., 24.), (63., 15.)], 3., DARK);
    t.ellipse(50., 57., 24., 26., if ladybug { RED } else { TEAL });
    t.line(&[(50., 33.), (50., 81.)], 2.5, DARK);
    if ladybug {
        for (x, y) in [(37., 47.), (41., 66.), (63., 48.), (60., 67.)] {
            t.circle(x, y, 4.7, DARK);
        }
    } else {
        t.ellipse(38., 53., 5., 12., MINT);
        t.ellipse(62., 53., 5., 12., SKY);
    }
}

fn cup(t: &mut Tile, decorative: bool) {
    let (color, accent) = if decorative { (PURPLE, PINK) } else { (BLUE, SKY) };
    t.ellipse(47., 75., 37., 7., accent);
    t.path("M69 38Q90 35 89 50Q86 64 68 64L69 57Q81 56 82 49Q81 44 70 46Z", color);
    t.path("M18 34H73Q70 71 48 75Q25 71 18 34Z", color);
    t.ellipse(45.5, 34., 27.5, 6., accent);
    if decorative {
        for x in [35., 46., 57.] {
            t.circle(x, 53., 3., CREAM);
        }
    } else {
        t.path("M33 25Q29 20 34 15Q40 10 35 8Q47 11 40 18Q35 22 39 25ZM50 24Q46 19 51 15Q56 10 53 8Q64 10 57 17Q52 22 56 24Z", SKY);
    }
}

fn earth(t: &mut Tile, alternate: bool) {
    t.circle(50., 50., 34., if alternate { NAVY } else { BLUE });
    if alternate {
        t.path("M34 21L50 17L66 22L68 29L76 30L82 43L66 47L61 43L54 48L50 63L44 72L34 57L36 46L25 36Z", MINT);
        t.path("M72 63L79 61L78 71L65 79L63 72Z", GOLD);
    } else {
        t.path("M29 23L46 16L52 25L42 31L43 39L34 45L31 55L20 47L19 37ZM35 57L44 52L55 63L50 71L44 84L38 78L39 69Z", MINT);
        t.path("M64 25L75 32L83 44L78 52L67 50L56 39Z", GREEN);
    }
}

fn fan(t: &mut Tile) {
    t.path("M50 76L13 40Q50 6 87 40Z", WINE);
    t.path("M50 69L18 39Q50 14 82 39Z", PINK);
    for (x, y) in [(20., 39.), (33., 30.), (50., 26.), (67., 30.), (80., 39.)] {
        t.line(&[(x, y), (50., 75.)], 2.5, RED);
    }
    t.circle(50., 76., 7., GOLD);
}

fn firecracker(t: &mut Tile) {
    t.poly(&[(28., 68.), (59., 33.), (74., 46.), (43., 81.)], RED);
    t.poly(&[(31., 65.), (36., 59.), (51., 72.), (46., 78.)], GOLD);
    t.poly(&[(52., 41.), (58., 34.), (73., 47.), (67., 54.)], GOLD);
    t.line(&[(66., 39.), (69., 30.), (64., 23.), (68., 17.)], 2.6, DARK);
    for (a, b) in [((63., 11.), (56., 12.)), ((71., 12.), (75., 7.)), ((76., 17.), (83., 17.)), ((74., 22.), (80., 27.))] {
        t.line(&[a, b], 3., ORANGE);
    }
}

fn flower(t: &mut Tile, name: &str) {
    match name {
        "flowersBlockPrint" => {
            t.poly(
                &[
                    (50., 13.),
                    (60., 32.),
                    (80., 24.),
                    (76., 44.),
                    (88., 50.),
                    (74., 62.),
                    (79., 81.),
                    (59., 75.),
                    (50., 89.),
                    (39., 75.),
                    (20., 81.),
                    (26., 62.),
                    (12., 50.),
                    (24., 42.),
                    (20., 24.),
                    (40., 32.),
                ],
                WINE,
            );
            blossom(t, (50., 50.), 22., 8, PINK, CREAM);
        }
        "flowersDaisies" => {
            flower_stem(t);
            blossom(t, (47., 43.), 24., 10, CREAM, GOLD);
            t.circle(47., 43., 3., ORANGE);
        }
        "flowersModern1" => {
            blossom(t, (50., 48.), 31., 5, TEAL, GOLD);
            blossom(t, (50., 48.), 19., 5, SKY, DARK);
        }
        "flowersModern2" => {
            for (center, radius, petals, color) in [((37., 37.), 18., 4, RED), ((63., 60.), 20., 4, PURPLE), ((28., 72.), 10., 4, TEAL)] {
                blossom(t, center, radius, petals, color, GOLD);
            }
        }
        "flowersPansy" => {
            t.ellipse(37., 35., 19., 16., PURPLE);
            t.ellipse(62., 35., 19., 16., PURPLE);
            t.ellipse(31., 52., 18., 15., PINK);
            t.ellipse(69., 52., 18., 15., PINK);
            t.ellipse(50., 64., 23., 16., PINK);
            t.path("M35 40L50 44L65 40L59 53L63 65L50 61L36 65L42 53Z", WINE);
            t.ellipse(50., 50., 8., 6., GOLD);
        }
        "flowersRedRose" | "flowersRoses" => {
            flower_stem(t);
            let (outer, middle, inner) = if name == "flowersRedRose" { (WINE, RED, PINK) } else { (RED, PINK, CREAM) };
            t.path("M24 43C20 25 38 20 46 25C49 15 67 18 71 29C85 42 74 63 54 65C38 67 24 60 24 43Z", outer);
            t.path("M28 38Q38 48 52 45Q62 43 70 30Q79 47 65 56Q51 66 37 54Q29 49 28 38Z", middle);
            t.path("M34 32Q42 24 53 32Q57 27 65 28Q61 42 51 44Q42 44 34 32Z", inner);
            t.path("M43 33Q53 30 58 33Q53 38 47 39Z", outer);
        }
        "flowersTeacup" => cup(t, true),
        "flowersTiny" => {
            t.line(&[(18., 76.), (49., 54.), (77., 36.)], 3., GREEN);
            t.line(&[(42., 63.), (36., 37.)], 3., GREEN);
            t.line(&[(51., 56.), (71., 70.)], 3., GREEN);
            blossom(t, (34., 35.), 14., 5, SKY, CREAM);
            blossom(t, (72., 71.), 12., 5, PINK, GOLD);
            blossom(t, (72., 32.), 15., 5, PURPLE, CREAM);
        }
        "poinsettias" => {
            for i in 0_u8..8 {
                let angle = f32::from(i) * std::f32::consts::TAU / 8.;
                petal(t, (50., 50.), angle, 35., 12., if i % 2 == 0 { WINE } else { RED });
            }
            for (x, y) in [(48., 46.), (55., 49.), (52., 55.), (44., 53.)] {
                t.circle(x, y, 3.5, GOLD);
            }
        }
        "whiteFlowers" => {
            t.path("M17 64Q30 41 55 63Q65 38 86 49Q83 75 62 73Q45 89 17 64Z", GREEN);
            blossom(t, (42., 44.), 27., 6, CREAM, GOLD);
            blossom(t, (67., 61.), 17., 6, WHITE, ORANGE);
        }
        _ => {}
    }
}

fn blossom(t: &mut Tile, (x, y): (f32, f32), radius: f32, petals: u8, color: u32, core: u32) {
    let petal_radius = radius * 0.49;
    for index in 0..petals {
        let angle = f32::from(index) * std::f32::consts::TAU / f32::from(petals);
        let (sin, cos) = angle.sin_cos();
        t.circle(x + cos * radius * 0.65, y + sin * radius * 0.65, petal_radius, color);
    }
    t.circle(x, y, radius * 0.34, core);
}

fn petal(t: &mut Tile, (x, y): (f32, f32), angle: f32, length: f32, width: f32, color: u32) {
    let (sin, cos) = angle.sin_cos();
    let at = |forward, across| (x + forward * cos - across * sin, y + forward * sin + across * cos);
    t.poly(&[at(0., 0.), at(length * 0.46, width), at(length, 0.), at(length * 0.46, -width)], color);
}

fn flower_stem(t: &mut Tile) {
    t.line(&[(55., 83.), (51., 65.), (46., 50.)], 4., GREEN);
    t.path("M52 73Q40 48 22 59Q28 76 52 73Z", MINT);
    t.path("M52 77Q62 59 77 66Q73 81 52 77Z", GREEN);
}

fn gem(t: &mut Tile) {
    t.poly(&[(27., 28.), (73., 28.), (86., 44.), (50., 81.), (14., 44.)], TEAL);
    t.poly(&[(14., 44.), (35., 43.), (50., 81.)], BLUE);
    t.poly(&[(35., 43.), (65., 43.), (50., 81.)], SKY);
    t.poly(&[(27., 28.), (73., 28.), (65., 43.), (35., 43.)], CREAM);
    t.poly(&[(73., 28.), (86., 44.), (65., 43.)], MINT);
}

fn gingerbread(t: &mut Tile) {
    t.path("M50 14C68 14 69 32 62 38L79 46Q85 51 80 58Q77 62 64 55L65 65L72 82Q64 89 57 83L50 71L43 83Q36 89 28 82L35 65L36 55Q23 62 20 58Q15 51 21 46L38 38C31 32 32 14 50 14Z", BROWN);
    t.circle(45., 25., 2., CREAM);
    t.circle(55., 25., 2., CREAM);
    t.path("M44 31Q50 35 56 31Q50 39 44 31Z", CREAM);
    t.circle(50., 47., 3., RED);
    t.circle(50., 57., 3., RED);
    for (x, y) in [(23., 53.), (77., 53.), (34., 78.), (66., 78.)] {
        t.circle(x, y, 2.6, CREAM);
    }
}

fn heart(t: &mut Tile, x: f32, y: f32, scale: f32, ink: u32) {
    let points: [_; 32] = std::array::from_fn(|i| {
        let a = std::f32::consts::TAU * i as f32 / 32.;
        let (sin, cos) = a.sin_cos();
        let width = 16. * sin.powi(3);
        let height = 13. * cos - 5. * (2. * a).cos() - 2. * (3. * a).cos() - (4. * a).cos();
        (x + 2.3 * scale * width, y - 2.3 * scale * height)
    });
    t.poly(&points, ink);
}

fn heart_balloon(t: &mut Tile) {
    t.path("M49 58Q67 71 46 75Q38 78 47 87L44 90Q33 77 45 72Q58 68 47 60Z", BROWN);
    heart(t, 50., 36., 0.69, RED);
    t.poly(&[(50., 59.), (45., 64.), (55., 64.)], WINE);
    t.ellipse(37., 25., 3., 5., PINK);
}

fn holly(t: &mut Tile) {
    t.path("M49 54Q32 68 10 58Q23 52 18 40Q30 42 34 33Q43 43 49 54Z", GREEN);
    t.path("M51 47Q41 24 61 16Q59 29 72 28Q65 34 75 42Q61 39 51 47Z", MINT);
    t.path("M59 55Q68 41 87 45Q76 54 85 65Q72 63 71 75Q62 68 59 55Z", TEAL);
    for (x, y) in [(45., 50.), (57., 52.), (49., 61.)] {
        t.circle(x, y, 7., RED);
        t.circle(x - 2., y - 2., 1.5, PINK);
    }
}

fn ice_cream(t: &mut Tile) {
    t.poly(&[(31., 49.), (69., 49.), (50., 87.)], GOLD);
    t.poly(&[(50., 50.), (69., 49.), (50., 87.), (53., 66.)], ORANGE);
    t.path("M30 48C27 43 31 38 34 38Q35 20 50 20Q65 20 66 38C72 39 74 49 68 52Q62 56 57 51Q50 57 43 51Q37 57 30 48Z", PINK);
    t.circle(50., 18., 6., RED);
    t.line(&[(45., 58.), (58., 71.)], 1.4, BROWN);
    t.line(&[(40., 63.), (55., 77.)], 1.4, BROWN);
}

fn bulb(t: &mut Tile) {
    t.path("M50 13C20 13 19 43 35 57Q40 61 40 70H60Q60 61 65 57C81 43 80 13 50 13Z", GOLD);
    t.path("M36 42L43 38L50 43L57 38L64 42L58 49L54 66H50L55 49L57 43L50 47L43 43L45 49L49 66H45L41 49Z", CREAM);
    t.rect(39., 67., 22., 11., NAVY);
    t.path("M43 78H57Q55 88 50 88Q45 88 43 78Z", DARK);
    t.line(&[(40., 72.), (60., 72.)], 2., SKY);
}

fn lightning(t: &mut Tile, double: bool) {
    if double {
        t.poly(&[(52., 12.), (76., 16.), (59., 42.), (77., 42.), (46., 89.), (50., 60.), (32., 60.)], BLUE);
        t.poly(&[(35., 20.), (50., 20.), (36., 43.), (48., 43.), (26., 75.), (29., 55.), (18., 55.)], SKY);
    } else {
        t.poly(&[(52., 12.), (75., 17.), (57., 42.), (75., 42.), (34., 89.), (45., 55.), (27., 55.)], GOLD);
        t.poly(&[(34., 89.), (56., 51.), (48., 51.), (52., 41.), (57., 42.), (75., 42.)], ORANGE);
    }
}

fn map_pin(t: &mut Tile) {
    t.ellipse(51., 81., 24., 6., SKY);
    t.path("M50 14C35 14 26 24 26 38C26 53 38 64 50 80C62 64 74 53 74 38C74 24 65 14 50 14Z", RED);
    t.circle(50., 36., 11., CREAM);
    t.path("M69 25Q76 37 68 51Q61 66 50 80Q56 64 58 58Q70 46 69 25Z", WINE);
}

fn maple(t: &mut Tile) {
    t.poly(
        &[
            (50., 12.),
            (58., 31.),
            (68., 24.),
            (65., 42.),
            (79., 36.),
            (78., 47.),
            (90., 48.),
            (70., 64.),
            (74., 74.),
            (54., 70.),
            (53., 87.),
            (47., 87.),
            (47., 70.),
            (26., 74.),
            (31., 64.),
            (10., 49.),
            (22., 47.),
            (21., 36.),
            (35., 43.),
            (32., 24.),
            (42., 31.),
        ],
        RED,
    );
    t.poly(
        &[
            (50., 12.),
            (58., 31.),
            (68., 24.),
            (65., 42.),
            (79., 36.),
            (78., 47.),
            (90., 48.),
            (70., 64.),
            (74., 74.),
            (54., 70.),
            (53., 87.),
            (50., 87.),
        ],
        ORANGE,
    );
    t.line(&[(50., 47.), (50., 79.)], 2., WINE);
}

fn muffin(t: &mut Tile) {
    t.poly(&[(23., 54.), (77., 54.), (69., 82.), (31., 82.)], BROWN);
    for (x, end) in [(35., 40.), (50., 50.), (65., 60.)] {
        t.line(&[(x, 59.), (end, 78.)], 2.5, GOLD);
    }
    t.path("M18 54Q13 44 24 39Q21 27 36 26Q40 14 51 19Q67 15 70 29Q82 28 81 40Q92 48 80 57Z", ORANGE);
    for (x, y) in [(37., 38.), (55., 30.), (70., 46.), (50., 50.)] {
        t.circle(x, y, 3., BROWN);
    }
}

fn moon(t: &mut Tile) {
    t.path("M70 71C50 79 24 67 23 45C22 30 32 20 43 16C38 42 54 63 79 59Q75 67 70 71Z", GOLD);
    star(t, 74., 29., 12., PURPLE);
    star(t, 56., 14., 6., SKY);
}

fn music_note(t: &mut Tile) {
    t.poly(&[(35., 25.), (74., 15.), (74., 30.), (35., 39.)], NAVY);
    t.rect(35., 27., 5., 42., NAVY);
    t.rect(69., 25., 5., 36., NAVY);
    t.ellipse(28., 69., 13., 9., NAVY);
    t.ellipse(62., 60., 13., 9., NAVY);
    t.circle(81., 74., 4., GOLD);
    t.circle(20., 37., 3.5, SKY);
}

fn gift(t: &mut Tile) {
    t.rect(21., 39., 58., 42., TEAL);
    t.rect(17., 36., 66., 15., SKY);
    t.rect(44., 35., 12., 46., RED);
    t.path("M50 37Q23 44 23 28Q24 18 36 22Q46 26 50 37ZM50 37Q77 44 77 28Q76 18 64 22Q54 26 50 37Z", RED);
    t.path("M43 33Q28 37 28 29Q34 24 43 33ZM57 33Q72 37 72 29Q66 24 57 33Z", PINK);
}

fn palm(t: &mut Tile, monochrome: bool) {
    let leaf = if monochrome { 0 } else { GREEN };
    let bark = if monochrome { 0 } else { BROWN };
    t.path("M45 79Q51 61 47 38L53 34Q54 59 57 79Z", bark);
    t.path("M48 41Q26 36 13 55Q12 32 41 33Q31 24 17 27Q31 13 46 28Q51 13 68 18Q61 22 58 32Q77 25 88 40Q71 34 57 41Q78 41 83 58Q62 47 48 41Z", leaf);
    if !monochrome {
        t.path("M48 38Q43 24 25 23Q32 20 42 25Q46 29 48 38Z", MINT);
        t.ellipse(51., 80., 25., 4., GOLD);
    }
}

fn paperclip(t: &mut Tile) {
    t.path("M26 67L58 25Q69 11 79 21Q86 29 78 40L43 82Q32 94 21 83Q13 75 19 65L48 27L52 31L23 69Q19 76 25 80Q32 86 39 78L74 37Q80 29 75 24Q69 20 62 29L30 71Q27 75 31 76Q33 78 36 74L64 39L68 42L40 77Q34 85 27 80Q21 75 26 67Z", BLUE);
}

fn favor(t: &mut Tile) {
    t.poly(&[(21., 79.), (78., 58.), (50., 33.)], PURPLE);
    t.poly(&[(21., 79.), (62., 46.), (70., 53.)], PINK);
    t.poly(&[(25., 75.), (53., 34.), (47., 29.), (37., 36.)], RED);
    t.ellipse(62., 45., 18., 5., WINE);
    t.path("M55 34Q62 17 74 22Q84 28 82 14Q89 30 77 30Q66 25 59 36Z", TEAL);
    t.circle(83., 38., 4., GOLD);
    t.circle(70., 14., 3.5, RED);
    star(t, 53., 17., 7., ORANGE);
}

fn party_glass(t: &mut Tile) {
    t.path("M23 27H77Q74 50 54 61V76L68 81V85H32V81L46 76V61Q26 50 23 27Z", TEAL);
    t.path("M29 34H71Q66 46 50 55Q34 46 29 34Z", PINK);
    t.ellipse(50., 28., 27., 3., SKY);
    t.line(&[(45., 34.), (55., 15.), (66., 15.)], 2.5, RED);
    t.path("M65 28Q66 13 79 16Q81 30 69 33Z", GOLD);
}

fn pencil(t: &mut Tile) {
    t.poly(&[(17., 82.), (22., 60.), (68., 14.), (86., 32.), (40., 78.)], GOLD);
    t.poly(&[(22., 60.), (17., 82.), (40., 78.)], CREAM);
    t.poly(&[(17., 82.), (20., 70.), (28., 79.)], DARK);
    t.poly(&[(28., 66.), (74., 20.), (80., 26.), (36., 74.)], ORANGE);
    t.poly(&[(62., 20.), (68., 14.), (86., 32.), (80., 38.)], PINK);
    t.poly(&[(56., 26.), (63., 19.), (81., 37.), (74., 44.)], SKY);
}

fn person(t: &mut Tile, waving: bool, hat: bool) {
    t.line(&[(45., 63.), (40., 83.), (32., 83.)], 6., NAVY);
    t.line(&[(55., 63.), (61., 83.), (69., 83.)], 6., NAVY);
    t.path("M39 40Q50 34 61 40L63 65H37Z", if hat { PURPLE } else { TEAL });
    t.line(&[(40., 43.), (29., 55.), (22., 63.)], 5., if hat { PURPLE } else { TEAL });
    let arms = if waving { [(60., 43.), (73., 43.), (77., 26.)] } else { [(60., 43.), (71., 55.), (78., 63.)] };
    t.line(&arms, 5., if hat { PURPLE } else { TEAL });
    t.circle(50., 26., 11., ORANGE);
    if hat {
        t.rect(39., 10., 22., 11., NAVY);
        t.rect(34., 19., 32., 4., NAVY);
        t.rect(39., 15., 22., 3., RED);
    } else {
        t.path("M39 26Q36 15 47 14Q61 10 62 24Q54 26 48 19Q44 26 39 26Z", BROWN);
    }
}

fn pumpkin(t: &mut Tile) {
    t.path("M46 36Q51 20 59 19L63 25Q54 29 54 37Z", GREEN);
    t.ellipse(33., 56., 19., 25., ORANGE);
    t.ellipse(67., 56., 19., 25., ORANGE);
    t.ellipse(50., 56., 22., 28., GOLD);
    t.poly(&[(35., 48.), (43., 46.), (40., 55.)], BROWN);
    t.poly(&[(57., 46.), (65., 48.), (60., 55.)], BROWN);
    t.path("M35 62Q50 69 65 62Q61 76 50 75Q38 76 35 62Z", BROWN);
    t.rect(44., 65., 5., 5., GOLD);
}

fn pinned(t: &mut Tile, yellow: bool) {
    let (paper, fold) = if yellow { (CREAM, GOLD) } else { (SKY, BLUE) };
    t.poly(&[(23., 28.), (78., 28.), (78., 64.), (62., 82.), (23., 82.)], paper);
    t.poly(&[(62., 82.), (62., 64.), (78., 64.)], fold);
    for y in [46., 54., 62.] {
        t.line(&[(33., y), (60., y)], 2., fold);
    }
    t.line(&[(53., 21.), (47., 39.)], 3., DARK);
    t.path("M45 19Q46 11 56 12Q63 13 62 20L58 25L59 29L43 26L46 23Z", RED);
    t.ellipse(53., 15., 3., 1.8, PINK);
}

fn rings(t: &mut Tile) {
    t.path("M39 25A24 24 0 1 1 38.99 73A24 24 0 0 1 39 25ZM39 31A18 18 0 1 0 39.01 67A18 18 0 0 0 39 31Z", ORANGE);
    t.path("M62 33A23 23 0 1 1 61.99 79A23 23 0 0 1 62 33ZM62 39A17 17 0 1 0 62.01 73A17 17 0 0 0 62 39Z", GOLD);
    t.poly(&[(60., 34.), (55., 24.), (61., 18.), (69., 24.), (64., 34.)], SKY);
    t.poly(&[(55., 24.), (61., 18.), (64., 25.)], WHITE);
    t.path("M56 30Q63 37 63 46H57Q56 38 51 34Z", ORANGE);
}

fn safari(t: &mut Tile) {
    t.path("M30 78L33 45L23 40L16 22L34 31L52 31L65 19L67 35Q72 41 69 52L84 62Q90 68 82 77Q72 84 59 77L50 69L48 80Z", CREAM);
    t.path("M33 32L28 14L34 16L42 30L49 28L52 22L58 25L54 36L45 42L43 57L28 77L26 72L32 47Z", DARK);
    t.poly(&[(64., 43.), (55., 51.), (53., 58.), (70., 50.)], DARK);
    t.poly(&[(61., 59.), (71., 65.), (79., 60.), (73., 56.)], DARK);
    t.path("M74 64Q83 58 88 66Q90 74 80 79Q74 80 68 77Z", DARK);
    t.circle(62., 43., 2.8, NAVY);
    t.circle(81., 68., 1.4, CREAM);
}

fn cat(t: &mut Tile) {
    t.path("M22 49L19 17L40 34Q50 31 60 34L81 17L78 49Q89 65 74 75Q50 90 26 75Q11 65 22 49Z", DARK);
    t.poly(&[(25., 29.), (35., 37.), (26., 44.)], PINK);
    t.poly(&[(75., 29.), (65., 37.), (74., 44.)], PINK);
    t.ellipse(36., 52., 8., 7., GOLD);
    t.ellipse(64., 52., 8., 7., GOLD);
    t.ellipse(36., 52., 2., 5., DARK);
    t.ellipse(64., 52., 2., 5., DARK);
    t.poly(&[(45., 63.), (55., 63.), (50., 68.)], PINK);
    for (from, to) in [((14., 62.), (34., 64.)), ((16., 73.), (34., 68.)), ((86., 62.), (66., 64.)), ((84., 73.), (66., 68.))] {
        t.line(&[from, to], 1.7, BLUE);
    }
}

fn tracks(t: &mut Tile) {
    for (x, y, size) in [(26., 69., 13.), (47., 47., 14.), (72., 65., 12.)] {
        for (dx, dy) in [(-0.72, -0.75), (0.2, -1.25), (0.94, -0.87)] {
            t.line(&[(x, y), (x + size * dx, y + size * dy)], 3.2, BROWN);
        }
        t.line(&[(x, y), (x - size * 0.45, y + size * 0.28)], 2.1, BROWN);
    }
}

fn rocket(t: &mut Tile) {
    t.path("M39 58Q29 52 23 66L25 78Q31 68 39 69ZM62 58Q72 52 78 66L76 78Q70 68 62 69Z", RED);
    t.path("M50 12C33 25 34 56 41 71H59C66 56 67 25 50 12Z", SKY);
    t.path("M50 12Q41 20 38 34H62Q59 20 50 12Z", RED);
    t.circle(50., 44., 8., NAVY);
    t.circle(48., 42., 2., WHITE);
    t.path("M44 72H56Q57 84 50 91Q43 84 44 72Z", ORANGE);
    t.path("M47 74H53Q54 80 50 85Q46 80 47 74Z", GOLD);
}

fn snowflake(t: &mut Tile, fancy: bool) {
    let (ink, accent) = if fancy { (BLUE, PURPLE) } else { (TEAL, SKY) };
    for i in 0_u8..6 {
        let a = f32::from(i) * std::f32::consts::TAU / 6.;
        let (sin, cos) = a.sin_cos();
        let at = |along, across| (50. + cos * along - sin * across, 50. + sin * along + cos * across);
        t.line(&[at(2., 0.), at(35., 0.)], 3., ink);
        t.line(&[at(32., -8.), at(24., 0.), at(32., 8.)], 2.8, ink);
        if fancy {
            t.poly(&[at(8., 0.), at(17., -6.), at(25., 0.), at(17., 6.)], accent);
            let (x, y) = at(36., 0.);
            t.circle(x, y, 2.8, accent);
        }
    }
    t.circle(50., 50., 4., accent);
}

fn sombrero(t: &mut Tile) {
    t.path("M29 57C31 37 32 27 46 22C64 18 65 49 72 57L89 51Q87 76 51 77Q14 75 11 54Z", GOLD);
    t.path("M17 61Q51 72 85 57L82 65Q54 82 22 68Z", RED);
    t.path("M30 52Q50 58 67 49L70 55Q52 66 28 59Z", ORANGE);
    t.line(&[(27., 62.), (33., 69.), (39., 65.), (46., 71.), (53., 66.), (60., 70.), (68., 63.), (75., 65.)], 2.6, CREAM);
}

fn star_points(x: f32, y: f32, radius: f32) -> [(f32, f32); 10] {
    std::array::from_fn(|point| {
        let angle = std::f32::consts::TAU * point as f32 / 10. - std::f32::consts::FRAC_PI_2;
        let length = if point % 2 == 0 { radius } else { radius * 0.47 };
        (x + length * angle.cos(), y + length * angle.sin())
    })
}

fn star(t: &mut Tile, x: f32, y: f32, radius: f32, color: u32) {
    t.poly(&star_points(x, y, radius), color);
}

fn star_3d(t: &mut Tile) {
    let points = star_points(50., 51., 39.);
    t.poly(&points, GOLD);
    for tip in (0..10).step_by(2) {
        t.poly(&[(50., 51.), points[tip], points[(tip + 1) % 10]], ORANGE);
    }
}

fn sun(t: &mut Tile) {
    for i in 0_u8..12 {
        let a = f32::from(i) * std::f32::consts::TAU / 12.;
        petal(t, (50., 50.), a, 39., 8., ORANGE);
    }
    t.circle(50., 50., 24., GOLD);
    t.path("M37 42Q42 35 50 36Q41 39 39 45Z", CREAM);
}
