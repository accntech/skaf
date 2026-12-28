//! Generate the interactive Alpine Field Notes benchmark fixture.

mod art;
mod pdf;

use std::fmt::Write;
use std::path::Path;

const WIDTH: f64 = 612.0;
const HEIGHT: f64 = 792.0;
const INK: u32 = 0x151e38;
const PAPER: u32 = 0xf7f2e6;
const BLUE: u32 = 0x2e469b;
const MUTED: u32 = 0x495670;
const LINE: u32 = 0xb5b5c1;

const CHAPTERS: [&str; 6] = [
    "Alpine Field Notes",
    "Contents",
    "The shape of the wind",
    "At the tree line",
    "Where snow stays",
    "A place to begin",
];

type Point = (f64, f64);

#[derive(Clone, Copy)]
enum Font {
    Serif,
    Italic,
    Sans,
    Bold,
}

impl Font {
    const fn resource(self) -> &'static str {
        match self {
            Self::Serif => "Serif",
            Self::Italic => "Italic",
            Self::Sans => "Helv",
            Self::Bold => "Bold",
        }
    }
}

#[derive(Default)]
struct Canvas {
    ops: String,
    alphas: Vec<(&'static str, f64)>,
}

impl Canvas {
    fn op(&mut self, command: &str) {
        self.ops.push_str(command);
        self.ops.push('\n');
    }

    fn alpha(&mut self, channel: &'static str, value: f64) {
        let index = self
            .alphas
            .iter()
            .position(|alpha| *alpha == (channel, value))
            .unwrap_or_else(|| {
                self.alphas.push((channel, value));
                self.alphas.len() - 1
            });
        writeln!(self.ops, "/Alpha{index} gs").unwrap();
    }

    fn fill(&mut self, color: u32) {
        writeln!(self.ops, "{} rg", rgb(color)).unwrap();
    }

    fn stroke(&mut self, color: u32, width: f64) {
        writeln!(self.ops, "{} RG {width:.6} w", rgb(color)).unwrap();
    }

    fn rect(&mut self, [x, y, w, h]: [f64; 4], color: u32) {
        self.fill(color);
        writeln!(self.ops, "{x} {y} {w} {h} re f*").unwrap();
    }

    fn clip(&mut self, [x, y, w, h]: [f64; 4]) {
        writeln!(self.ops, "q {x} {y} {w} {h} re W* n").unwrap();
    }

    fn path(&mut self, points: &[Point]) {
        if let Some((&(x, y), remaining)) = points.split_first() {
            writeln!(self.ops, "{x:.6} {y:.6} m").unwrap();
            for &(x, y) in remaining {
                writeln!(self.ops, "{x:.6} {y:.6} l").unwrap();
            }
        }
    }

    fn curve(&mut self, [(x1, y1), (x2, y2), (x3, y3)]: [Point; 3]) {
        writeln!(
            self.ops,
            "{x1:.6} {y1:.6} {x2:.6} {y2:.6} {x3:.6} {y3:.6} c"
        )
        .unwrap();
    }

    fn polygon(&mut self, points: &[Point], color: u32) {
        self.fill(color);
        self.path(points);
        self.op("h f*");
    }

    fn line(&mut self, from: Point, to: Point, color: u32, width: f64) {
        self.stroke(color, width);
        self.path(&[from, to]);
        self.op("S");
    }

    fn rule(&mut self, from: Point, to: Point) {
        self.line(from, to, LINE, 0.55);
    }

    fn label(&mut self, text: &str, at: Point, size: f64, color: u32, tracking: f64) {
        self.op("q");
        self.fill(color);
        self.text_at(text, at, size, Font::Bold, tracking);
        self.op("Q");
    }

    fn text(&mut self, text: &str, at: Point, size: f64, color: u32, font: Font) {
        self.fill(color);
        self.text_at(text, at, size, font, 0.0);
    }

    fn text_at(&mut self, text: &str, (x, y): Point, size: f64, font: Font, tracking: f64) {
        writeln!(
            self.ops,
            "BT /{} {size} Tf {tracking} Tc 1 0 0 1 {x} {y} Tm ({}) Tj ET",
            font.resource(),
            literal(text, 0x92),
        )
        .unwrap();
    }

    // Explicit line breaks keep the typesetting stable with standard PDF fonts.
    fn paragraph(
        &mut self,
        lines: &[&str],
        (x, mut y): Point,
        (size, leading): (f64, f64),
        color: u32,
        font: Font,
    ) {
        for line in lines {
            self.text(line, (x, y), size, color, font);
            y -= leading;
        }
    }
}

fn rgb(color: u32) -> String {
    let channel = |shift| f64::from((color >> shift) & 255_u32) / 255.0;
    format!("{:.6} {:.6} {:.6}", channel(16), channel(8), channel(0))
}

fn literal(text: &str, apostrophe: u8) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        match ch {
            '(' | ')' | '\\' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '’' => write!(escaped, "\\{apostrophe:03o}").unwrap(),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn start(page: usize) -> Canvas {
    let mut canvas = Canvas::default();
    canvas.rect([0.0, 0.0, WIDTH, HEIGHT], PAPER);
    if page > 1 {
        canvas.label("ALPINE FIELD NOTES", (56.0, 744.0), 7.4, MUTED, 1.55);
        canvas.label(&format!("{page:02}"), (538.0, 744.0), 7.4, MUTED, 1.55);
        canvas.rule((56.0, 730.0), (556.0, 730.0));
    }
    canvas
}

fn cover() -> Canvas {
    let mut canvas = start(1);
    art::panorama(&mut canvas);
    canvas.label("A WALKER’S FIELD GUIDE", (58.0, 731.0), 8.2, INK, 2.25);
    canvas.text("Alpine", (50.0, 642.0), 89.0, INK, Font::Serif);
    canvas.text("Field Notes", (49.0, 560.0), 89.0, INK, Font::Serif);
    canvas.label("AIR, TREES & SNOW", (58.0, 522.0), 8.0, BLUE, 1.82);
    canvas
}

fn contents() -> Canvas {
    let mut canvas = start(2);
    canvas.text("The way up", (54.0, 650.0), 57.0, INK, Font::Serif);
    canvas.paragraph(
        &["A short guide to noticing what", "changes as you climb."],
        (58.0, 602.0),
        (18.0, 22.0),
        MUTED,
        Font::Italic,
    );
    art::relief(&mut canvas);
    canvas.label("CONTENTS", (58.0, 522.0), 8.0, BLUE, 1.55);
    let entries = [
        "Read the clouds around a ridge.",
        "Look for shelter close to the ground.",
        "Read the last patches of winter.",
        "Make a record of your own.",
    ];
    for (index, caption) in entries.iter().enumerate() {
        let y = contents_row(index);
        canvas.rule((58.0, y + 22.0), (335.0, y + 22.0));
        canvas.text(CHAPTERS[index + 2], (58.0, y), 20.0, INK, Font::Serif);
        canvas.label(
            &format!("{:02}", index + 3),
            (314.0, y + 2.0),
            8.0,
            BLUE,
            1.15,
        );
        canvas.text(caption, (58.0, y - 19.0), 10.1, MUTED, Font::Sans);
    }
    canvas.rule((58.0, 205.0), (556.0, 205.0));
    canvas.paragraph(
        &[
            "Begin with one small difference. Compare what you",
            "notice on either side of a bend, or return to the same spot",
            "later in the day. The walk will give you plenty to write",
            "down.",
        ],
        (58.0, 172.0),
        (15.0, 21.0),
        INK,
        Font::Serif,
    );
    canvas
}

fn contents_row(index: usize) -> f64 {
    480.0 - index as f64 * 74.0
}

fn header(page: usize, topic: &str, deck: &[&str]) -> Canvas {
    let mut canvas = start(page);
    canvas.label(topic, (57.0, 688.0), 8.0, BLUE, 1.55);
    canvas.text(CHAPTERS[page - 1], (53.0, 626.0), 52.0, INK, Font::Serif);
    canvas.paragraph(deck, (57.0, 584.0), (17.5, 22.0), MUTED, Font::Italic);
    canvas
}

fn sketch_caption(canvas: &mut Canvas, caption: &str, y: f64) {
    canvas.label(caption, (56.0, y), 7.0, MUTED, 1.55);
}

fn columns(canvas: &mut Canvas, y: f64, left: &[&str], right: &[&str]) {
    canvas.paragraph(left, (56.0, y), (13.8, 19.5), INK, Font::Serif);
    canvas.paragraph(right, (323.0, y), (13.8, 19.5), INK, Font::Serif);
}

fn air() -> Canvas {
    let mut canvas = header(
        3,
        "AIR",
        &[
            "Sometimes a cloud stays in one place while the air moves",
            "through it.",
        ],
    );
    art::air(&mut canvas);
    canvas.label("AIR RISES", (78.0, 466.0), 7.0, INK, 1.12);
    canvas.label("CLOUD CAN THIN", (420.0, 425.0), 7.0, INK, 1.12);
    canvas.line((128.0, 457.0), (194.0, 424.0), 0x394a82, 0.55);
    canvas.line((421.0, 416.0), (389.0, 410.0), 0x394a82, 0.55);
    sketch_caption(&mut canvas, "FIELD SKETCH  /  RIDGE CLOUD", 266.0);
    columns(
        &mut canvas,
        221.0,
        &[
            "Air that crosses a ridge can cool as it",
            "climbs. If the air is moist enough, water",
            "condenses and a cap of cloud forms near",
            "the crest. As air descends on the far side,",
            "the cloud can thin.",
        ],
        &[
            "Pick a notch in the skyline and watch it",
            "for a minute. Does the edge of the cloud",
            "grow there, drift past it, or disappear and",
            "form again? Sketch the edge twice using",
            "the notch as a reference.",
        ],
    );
    canvas
}

fn trees() -> Canvas {
    let mut canvas = header(
        4,
        "TREES",
        &[
            "On an exposed slope, a tree can tell you where it found",
            "shelter.",
        ],
    );
    art::trees(&mut canvas);
    sketch_caption(&mut canvas, "FIELD SKETCH  /  FROM FOREST TO SCRUB", 260.0);
    columns(
        &mut canvas,
        215.0,
        &[
            "The last trees rarely end in a straight line.",
            "Tall stems may follow a sheltered hollow",
            "while low, bent growth hugs the ground",
            "on an exposed shoulder. The transition",
            "can stretch across an entire slope.",
        ],
        &[
            "Find two trees of different shapes. Note",
            "where each is growing and which way its",
            "branches reach. Compare their",
            "surroundings for signs of shelter, such as",
            "a boulder, a dip or a taller stand uphill.",
        ],
    );
    canvas
}

fn snow() -> Canvas {
    let mut canvas = header(
        5,
        "SNOW",
        &[
            "The last white patches make small differences in shade and",
            "shelter visible.",
        ],
    );
    art::snow(&mut canvas);
    sketch_caption(
        &mut canvas,
        "FIELD SKETCH  /  EARLY SUMMER SNOW PATCHES",
        260.0,
    );
    columns(
        &mut canvas,
        215.0,
        &[
            "After open ground has thawed, snow can",
            "linger under a shaded wall or in a hollow",
            "where wind piled it deeper during winter.",
            "Two patches at the same elevation can",
            "melt weeks apart.",
        ],
        &[
            "From a dry spot, sketch the outline of one",
            "patch. Mark the nearest rock and the",
            "direction of the shadow. If you pass the",
            "same place again, keep those two details",
            "fixed in your sketch.",
        ],
    );
    canvas
}

fn notes() -> Canvas {
    let mut canvas = header(
        6,
        "FIELD RECORD",
        &["Write down one thing you could find again on another visit."],
    );
    canvas.label("NOTICE", (57.0, 504.0), 8.0, BLUE, 1.55);
    canvas.paragraph(
        &[
            "Start with the place and time. Describe what caught your eye, where",
            "it was and what else was nearby.",
        ],
        (57.0, 477.0),
        (15.0, 21.0),
        INK,
        Font::Serif,
    );
    canvas.label("YOUR OBSERVATION", (57.0, 404.0), 7.7, BLUE, 1.55);
    canvas.rule((57.0, 131.0), (555.0, 131.0));
    canvas.text(
        "What would you look for on a second visit?",
        (57.0, 97.0),
        14.0,
        MUTED,
        Font::Italic,
    );
    canvas
}

pub fn generate(output: &Path) -> anyhow::Result<()> {
    pdf::save(
        output,
        [cover(), contents(), air(), trees(), snow(), notes()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_preserves_interactive_elements_and_cross_references() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let output = dir.path().join("sample.pdf");
        generate(&output)?;
        let bytes = std::fs::read(&output)?;
        let pdf = String::from_utf8_lossy(&bytes);
        assert_eq!(pdf.matches("/Type /Page ").count(), 6);
        assert_eq!(pdf.matches("/Subtype /Link ").count(), 4);
        assert_eq!(pdf.matches("/Subtype /Text ").count(), 2);
        assert!(pdf.contains("/T (field_observation)"));
        for title in CHAPTERS {
            assert!(pdf.contains(&format!("/Title ({title})")));
        }
        let start: usize = pdf
            .rsplit_once("startxref\n")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap()
            .parse()?;
        assert!(bytes[start..].starts_with(b"xref\n"));
        let table = std::str::from_utf8(&bytes[start..])?;
        for (id, line) in table
            .lines()
            .skip(3)
            .take_while(|line| *line != "trailer")
            .enumerate()
        {
            let offset: usize = line[..10].parse()?;
            assert!(bytes[offset..].starts_with(format!("{} 0 obj\n", id + 1).as_bytes()));
        }
        Ok(())
    }
}
