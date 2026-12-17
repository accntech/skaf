//! Printer marks (Acrobat's Print production ▸ Add Printer Marks): trim and
//! bleed marks, registration targets, colour bars and page information drawn outside the trim
//! box, as a page mark like a header, so they can be removed or replaced. The page is widened
//! when asked and the marks would otherwise fall outside it; the trim box stays where it is.
//!
//! Lines, targets and the information line are in registration colour, the `/All` Separation
//! (ISO 32000-2, 8.6.6.4), so they print on every plate, spot plates too; viewers show its
//! four-ink alternate. The colour bars are process inks and stay DeviceCMYK.

use baya_pdf_fonts::{literal, win_ansi};
use craft_pdf::cos::{Dict, Document, Object};

use crate::marks::{MarkKind, n};
use crate::place::{END, add_resources, begin, check, page_list, place};
use crate::{EditError, remove_marks};

/// Which marks, and how heavy.
#[derive(Clone, Debug, PartialEq)]
pub struct PrinterMarks {
    pub trim: bool,
    pub bleed: bool,
    pub registration: bool,
    pub color_bars: bool,
    pub page_info: bool,
    /// Line weight in points (Acrobat: 0.25, 0.5, 1).
    pub line_weight: f64,
    /// Widen the page by this many points on each side (at least what the marks need) when
    /// they would fall outside it; `None` leaves the page and clips the marks.
    pub make_room: Option<f64>,
    /// What the page information line says before the page number (the file's name).
    pub label: String,
    /// The date on the page information line.
    pub date: String,
}

impl Default for PrinterMarks {
    fn default() -> Self {
        Self {
            trim: true,
            bleed: true,
            registration: true,
            color_bars: true,
            page_info: true,
            line_weight: 0.25,
            make_room: Some(36.0),
            label: String::new(),
            date: String::new(),
        }
    }
}

/// How far a mark reaches beyond the trim box: a gap, then the mark itself.
const GAP: f64 = 6.0;
const LENGTH: f64 = 18.0;
/// Registration targets sit this far beyond the trim box, centred on each side.
const TARGET_OFFSET: f64 = 16.0;
const TARGET_RADIUS: f64 = 4.0;
const BAR: f64 = 10.0;
const INFO_SIZE: f64 = 7.0;
/// The colour space resource holding registration colour.
const REGISTRATION: &str = "PCReg";
/// The largest page side PDF viewers take (Annex C of ISO 32000-1 lists it as Acrobat's limit).
const MAX_PAGE_SIDE: f64 = 14_400.0;

/// `[/Separation /All /DeviceCMYK <tint>]`: full tint is all four process inks.
fn registration() -> Object {
    let real = |value| Object::Real(value);
    let tint: Dict = [
        (b"FunctionType".as_slice(), Object::Int(2)),
        (b"Domain", Object::Array(vec![real(0.0), real(1.0)])),
        (b"C0", Object::Array(vec![real(0.0); 4])),
        (b"C1", Object::Array(vec![real(1.0); 4])),
        (b"N", Object::Int(1)),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_vec(), value))
    .collect();
    let mut space: Vec<_> = ["Separation", "All", "DeviceCMYK"].into_iter().map(Object::name).collect();
    space.push(Object::Dict(tint));
    Object::Array(space)
}

impl PrinterMarks {
    /// The line weights a run accepts, in points.
    pub const WEIGHTS: std::ops::RangeInclusive<f64> = 0.1..=4.0;
    /// The most a run widens a page by on each side at the caller's asking, in points.
    pub const MAX_ROOM: f64 = 288.0;

    fn any(&self) -> bool {
        self.trim || self.bleed || self.registration || self.color_bars || self.page_info
    }

    /// How far beyond the trim box the chosen marks reach.
    pub fn reach(&self) -> f64 {
        let extents = [
            (self.trim || self.bleed, GAP + LENGTH),
            (self.registration, TARGET_OFFSET + TARGET_RADIUS + 2.0),
            (self.color_bars || self.page_info, GAP + BAR + 6.0),
        ];
        extents.into_iter().filter_map(|(enabled, points)| enabled.then_some(points)).fold(0.0, f64::max)
    }

    /// The marks' content for a page whose trim box is `trim` and bleed box `bleed` (user
    /// space), `page` of `count` (1-based).
    pub fn content(&self, trim: [f64; 4], bleed: [f64; 4], page: usize, count: usize) -> String {
        use std::fmt::Write;

        let weight = self.line_weight.clamp(*Self::WEIGHTS.start(), *Self::WEIGHTS.end());
        let mut commands = format!("/{REGISTRATION} CS 1 SCN /{REGISTRATION} cs 1 scn {} w 0 J\n", n(weight));
        if self.trim {
            corner_rules(&mut commands, trim);
        }
        if self.bleed && bleed != trim {
            let dash = n(weight * 4.0);
            let _ = writeln!(commands, "[{dash} {dash}] 0 d");
            corner_rules(&mut commands, bleed);
            commands.push_str("[] 0 d\n");
        }
        let [left, bottom, right, top] = trim;
        if self.registration {
            let middle = (left + right) / 2.0;
            let half = (bottom + top) / 2.0;
            for center in
                [[middle, top + TARGET_OFFSET], [middle, bottom - TARGET_OFFSET], [left - TARGET_OFFSET, half], [right + TARGET_OFFSET, half]]
            {
                target(&mut commands, center);
            }
        }

        let base_x = left + LENGTH + GAP + 12.0;
        if self.color_bars {
            process_bars(&mut commands, base_x, top + GAP + 2.0);
        }
        if self.page_info {
            let mut text = String::new();
            if !self.label.trim().is_empty() {
                let _ = write!(text, "{}  ", self.label.trim());
            }
            let _ = write!(text, "{page} of {count}");
            if !self.date.trim().is_empty() {
                let _ = write!(text, "  {}", self.date.trim());
            }
            text.retain(baya_pdf_fonts::win_ansi_encodable);
            let label = ascii_literal(&literal(&win_ansi(&text)));
            let _ = writeln!(commands, "BT /PCHelv {} Tf 1 0 0 1 {} {} Tm {label} Tj ET", n(INFO_SIZE), n(base_x), n(bottom - GAP - BAR));
        }
        commands
    }
}

fn rule(commands: &mut String, start: [f64; 2], end: [f64; 2]) {
    use std::fmt::Write;
    let [a, b] = start.map(n);
    let [c, d] = end.map(n);
    let _ = writeln!(commands, "{a} {b} m {c} {d} l S");
}

fn corner_rules(commands: &mut String, [left, bottom, right, top]: [f64; 4]) {
    for (x, horizontal) in [(left, -1.0), (right, 1.0)] {
        for y in [bottom, top] {
            let vertical = if y == bottom { -1.0 } else { 1.0 };
            rule(commands, [x, y + vertical * GAP], [x, y + vertical * GAP + vertical * LENGTH]);
            rule(commands, [x + horizontal * GAP, y], [x + horizontal * (GAP + LENGTH), y]);
        }
    }
}

fn target(commands: &mut String, [cx, cy]: [f64; 2]) {
    use std::fmt::Write;
    let radius = TARGET_RADIUS;
    let tangent = radius * 0.5523;
    let _ = write!(commands, "{} {} m ", n(cx + radius), n(cy));
    let quadrants = [
        [[radius, tangent], [tangent, radius], [0.0, radius]],
        [[-tangent, radius], [-radius, tangent], [-radius, 0.0]],
        [[-radius, -tangent], [-tangent, -radius], [0.0, -radius]],
        [[tangent, -radius], [radius, -tangent], [radius, 0.0]],
    ];
    for quadrant in quadrants {
        for [x, y] in quadrant {
            let _ = write!(commands, "{} {} ", n(cx + x), n(cy + y));
        }
        commands.push_str("c ");
    }
    commands.push_str("S\n");
    let cross = radius * 1.6;
    rule(commands, [cx - cross, cy], [cx + cross, cy]);
    rule(commands, [cx, cy - cross], [cx, cy + cross]);
}

fn process_bars(commands: &mut String, x: f64, y: f64) {
    use std::fmt::Write;
    const COLORS: [&str; 7] = ["1 0 0 0", "0 1 0 0", "0 0 1 0", "0 0 0 1", "0 0 0 0.75", "0 0 0 0.5", "0 0 0 0.25"];
    let y = n(y);
    let bar = n(BAR);
    for (i, color) in COLORS.iter().enumerate() {
        let _ = writeln!(commands, "{color} k {} {y} {bar} {bar} re f", n(x + i as f64 * BAR));
    }
    let _ = writeln!(commands, "/{REGISTRATION} cs 1 scn");
}

/// A PDF literal string made of WinAnsi bytes, as ASCII text: bytes from 0x80 up are written as
/// octal escapes, so they reach the content stream unchanged instead of being replaced when the
/// bytes are turned into a `String`.
fn ascii_literal(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii() {
            text.push(char::from(byte));
        } else {
            text.push('\\');
            for shift in [6, 3, 0] {
                text.push(char::from(b'0' + ((byte >> shift) & 7)));
            }
        }
    }
    text
}

/// How far the chosen marks reach beyond the trim box on each side (left, bottom, right, top):
/// `reach`, or more where the bleed marks, which start at the bleed box, go further out.
fn side_reach(marks: &PrinterMarks, trim: [f64; 4], bleed: [f64; 4]) -> [f64; 4] {
    let base = marks.reach();
    std::array::from_fn(|side| if marks.bleed && bleed != trim { base.max((trim[side] - bleed[side]).abs() + GAP + LENGTH) } else { base })
}

/// Add printer marks to `pages` (0-based). With `replace`, marks already there are removed
/// first. Returns the pages that were widened (media or crop box) to make room.
pub fn add_printer_marks(doc: &mut Document, pages: &[usize], marks: &PrinterMarks, replace: bool) -> Result<Vec<usize>, EditError> {
    let initial = page_list(doc);
    check(pages, initial.len())?;
    marks.validate()?;
    let mut updated = doc.clone();
    if replace {
        remove_marks(&mut updated, pages, MarkKind::PrinterMarks)?;
    }
    let mut widened = Vec::new();
    for &index in pages {
        let mut page = page_snapshot(&updated, &initial[index]);
        let boxes = PageBoxes::read(&updated, &page);
        if let Some(room) = marks.make_room
            && let Some((media, crop)) = boxes.make_room(marks, room, index)?
        {
            update_borders(&mut updated, &page, &boxes, media, crop)?;
            page = page_snapshot(&updated, &page);
            widened.push(index);
        }

        let content = marks.content(boxes.trim, boxes.bleed, index + 1, initial.len());
        let draw = format!("{}{content}{END}", begin(MarkKind::PrinterMarks, "PrinterMarks", [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        add_resources(&mut updated, &page, None, Some(draw.as_bytes()))?;
        page = page_snapshot(&updated, &page);
        install_registration(&mut updated, &page)?;
        page = page_snapshot(&updated, &page);
        place(&mut updated, &page, MarkKind::PrinterMarks, draw.into_bytes(), false)?;
    }
    *doc = updated;
    Ok(widened)
}

impl PrinterMarks {
    fn validate(&self) -> Result<(), EditError> {
        if !self.any() {
            return Err(EditError::Invalid("choose at least one kind of mark".into()));
        }
        if !Self::WEIGHTS.contains(&self.line_weight) {
            let [low, high] = [Self::WEIGHTS.start(), Self::WEIGHTS.end()];
            return Err(EditError::Invalid(format!("the line weight must be from {low} to {high} points")));
        }
        if self.make_room.is_some_and(|value| !(0.0..=Self::MAX_ROOM).contains(&value)) {
            return Err(EditError::Invalid(format!("the room to make must be from 0 to {} points", Self::MAX_ROOM)));
        }
        Ok(())
    }
}

/// Refresh the edited leaf, reusing inherited values already found during the page-tree walk.
fn page_snapshot(doc: &Document, original: &baya_pdf_model::Page) -> baya_pdf_model::Page {
    let mut dict = doc.get(original.obj).as_dict().cloned().unwrap_or_default();
    for key in baya_pdf_model::INHERITABLE {
        if !dict.contains(key)
            && let Some(value) = original.dict.get(key)
        {
            dict.set(key.to_vec(), value.clone());
        }
    }
    baya_pdf_model::Page { obj: original.obj, dict }
}

type Rect = [f64; 4];

struct PageBoxes {
    media: Rect,
    crop: Rect,
    bleed: Rect,
    trim: Rect,
    art: Rect,
}

impl PageBoxes {
    fn read(doc: &Document, page: &baya_pdf_model::Page) -> Self {
        let read = |key: &[u8]| {
            let raw = doc.resolve(page.dict.get(key)?);
            let mut numbers = raw.as_array()?.iter().filter_map(|value| doc.resolve(value).as_f64());
            let [x0, y0, x1, y1] = [numbers.next()?, numbers.next()?, numbers.next()?, numbers.next()?];
            if numbers.next().is_some() || [x0, y0, x1, y1].iter().any(|value| !value.is_finite()) {
                return None;
            }
            Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
        };
        let media = read(b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let bound = |key: &[u8]| read(key).map(|rect| intersection(rect, media));
        let crop = bound(b"CropBox").unwrap_or(media);
        Self {
            media,
            crop,
            bleed: bound(b"BleedBox").unwrap_or(crop),
            trim: bound(b"TrimBox").unwrap_or(crop),
            art: bound(b"ArtBox").unwrap_or(crop),
        }
    }

    fn make_room(&self, marks: &PrinterMarks, extra: f64, index: usize) -> Result<Option<(Option<Rect>, Rect)>, EditError> {
        let reach = side_reach(marks, self.trim, self.bleed);
        let needed = expand(self.trim, reach);
        if fits(needed, self.crop) {
            return Ok(None);
        }
        if fits(needed, self.media) {
            return Ok(Some((None, intersection(union(self.crop, needed), self.media))));
        }

        let expanded = union(self.media, expand(self.trim, reach.map(|side| extra.max(side))));
        if expanded[2] - expanded[0] > MAX_PAGE_SIDE || expanded[3] - expanded[1] > MAX_PAGE_SIDE {
            return Err(EditError::Invalid(format!("page {} would be wider than the {MAX_PAGE_SIDE} points a PDF page can be", index + 1)));
        }
        Ok(Some((Some(expanded), expanded)))
    }
}

fn fits(inside: Rect, outside: Rect) -> bool {
    inside[0] >= outside[0] && inside[1] >= outside[1] && inside[2] <= outside[2] && inside[3] <= outside[3]
}

fn expand([left, bottom, right, top]: Rect, [a, b, c, d]: Rect) -> Rect {
    [left - a, bottom - b, right + c, top + d]
}

fn union(a: Rect, b: Rect) -> Rect {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn intersection(a: Rect, b: Rect) -> Rect {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

fn update_borders(doc: &mut Document, page: &baya_pdf_model::Page, boxes: &PageBoxes, wider: Option<Rect>, crop: Rect) -> Result<(), EditError> {
    let pdf_box = |bounds: Rect| Object::Array(bounds.map(Object::Real).to_vec());
    doc.update_dict(page.obj, |dict| {
        if let Some(media) = wider {
            dict.set(b"MediaBox".to_vec(), pdf_box(media));
        }
        for (key, bounds) in [(b"CropBox".as_slice(), crop), (b"BleedBox", boxes.bleed), (b"TrimBox", boxes.trim), (b"ArtBox", boxes.art)] {
            dict.set(key.to_vec(), pdf_box(bounds));
        }
    })?;
    Ok(())
}

fn install_registration(doc: &mut Document, page: &baya_pdf_model::Page) -> Result<(), EditError> {
    let mut resources = page.dict.get(b"Resources").and_then(|raw| doc.resolve(raw).as_dict().cloned()).unwrap_or_default();
    let mut colors = resources.get(b"ColorSpace").and_then(|raw| doc.resolve(raw).as_dict().cloned()).unwrap_or_default();
    colors.set(REGISTRATION.as_bytes().to_vec(), registration());
    resources.set(b"ColorSpace".to_vec(), Object::Dict(colors));
    doc.update_dict(page.obj, |dict| dict.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    Ok(())
}
