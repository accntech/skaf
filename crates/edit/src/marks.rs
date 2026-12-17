use std::collections::{HashMap, HashSet};

use baya_pdf_fonts::shaped_text::{Piece, ShapedFonts, clusters, first_undrawable_in_line, is_thai, thai_message, thai_pieces};

use super::{Dict, Document, EditError, Object, Rgb, added};

/// The Thai of a header, footer or text watermark, drawn from the Thai face as Add text draws it:
/// Type 3 fonts added to the document once and to each page the mark goes on, beside the page
/// font that draws the rest.
#[derive(Default)]
pub(crate) struct MarkText {
    shaped: ShapedFonts,
    /// The fonts, by the resource names the marked pages give them.
    fonts: Dict,
    pieces: HashMap<String, Vec<Piece>>,
}

impl MarkText {
    /// The fonts for the Thai in `lines` (every line the mark draws, on any page), named so that
    /// none of `pages` (of `all`) has the name already. Thai this build can't draw (it has no Thai
    /// face, or the face lacks a character) is refused, saying what to do.
    pub(crate) fn new<'a>(
        doc: &mut Document,
        all: &[baya_pdf_model::Page],
        pages: &[usize],
        lines: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, EditError> {
        let mut seen = HashSet::new();
        let mut unique = Vec::new();
        for line in lines {
            if line.chars().any(is_thai) && seen.insert(line) {
                let pieces = thai_pieces(line).map_err(|error| EditError::Invalid(thai_message(error, line)))?;
                unique.push((line, pieces));
            }
        }
        if unique.is_empty() {
            return Ok(Self::default());
        }
        let mut occupied = Dict::new();
        for page in pages.iter().filter_map(|&page| all.get(page)) {
            for (name, _) in crate::place::page_fonts(doc, page).iter() {
                occupied.set(name.clone(), Object::Null);
            }
        }

        let mut fonts = Dict::new();
        let glyphs = clusters(unique.iter().map(|(_, pieces)| pieces.as_slice()));
        let shaped =
            ShapedFonts::new(glyphs, baya_pdf_fonts::shaped_glyph, &occupied, &mut fonts, "PCTh", &mut |object| Object::Ref(doc.add(object)))
                .map_err(|(error, cluster)| EditError::Invalid(thai_message(error, &cluster.text)))?;
        let pieces = unique.into_iter().map(|(line, pieces)| (line.to_owned(), pieces)).collect();
        Ok(Self { shaped, fonts, pieces })
    }

    /// Show `line` inside `BT … ET` from `x` on baseline `y` at `size`: its Thai from the fonts,
    /// the rest in the page font `latin` (selected when `current` is `None`), `width` wide.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show(
        &self,
        out: &mut Vec<u8>,
        line: &str,
        x: f64,
        y: f64,
        size: f64,
        latin: &str,
        width: impl Fn(&str) -> f64,
        current: &mut Option<usize>,
    ) {
        let fallback;
        let pieces = if let Some(pieces) = self.pieces.get(line) {
            pieces.as_slice()
        } else {
            fallback = if !self.fonts.is_empty() && line.chars().any(is_thai) {
                thai_pieces(line).unwrap_or_else(|_| vec![Piece::Latin(line.to_owned())])
            } else {
                vec![Piece::Latin(line.to_owned())]
            };
            &fallback
        };
        self.shaped.show_line(out, pieces, x, y, size, latin, baya_pdf_fonts::win_ansi, width, current);
    }

    /// Add the fonts to `page`'s own resources.
    pub(crate) fn add_to(&self, doc: &mut Document, page: &baya_pdf_model::Page) -> Result<(), EditError> {
        if self.fonts.is_empty() {
            return Ok(());
        }
        crate::place::add_page_fonts(doc, page, &self.fonts)
    }
}

/// The kinds of page marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    HeaderFooter,
    Watermark,
    Background,
    /// Printer marks: trim, bleed, registration, colour bars, page information.
    PrinterMarks,
}

impl MarkKind {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            MarkKind::HeaderFooter => "HeaderFooter",
            MarkKind::Watermark => "Watermark",
            MarkKind::Background => "Background",
            MarkKind::PrinterMarks => "PrinterMarks",
        }
    }
}

/// Header and footer settings (Acrobat's Add Header and Footer dialog).
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderFooter {
    /// Left, centre and right header text, then left, centre and right footer text. Tokens:
    /// `<<1>>` page number, `<<n>>` page count, `<<1 of n>>`, `<<1/n>>`, `<<Page 1>>`,
    /// `<<Page 1 of n>>`, dates `<<m/d/yyyy>>`, `<<mm/dd/yyyy>>`, `<<d/m/yyyy>>`, `<<yyyy-mm-dd>>`,
    /// `<<yyyy/mm/dd>>`, `<<yyyy/m/d>>`, `<<m/d/yy>>`, `<<mmmm d, yyyy>>`, the dotted day-first
    /// dates of German-speaking and much of Central and Eastern Europe `<<dd.mm.yyyy>>`,
    /// `<<d.m.yyyy>>`, `<<dd.mm.yy>>`, `<<d.m.yy>>`, and Bates numbers `<<Bates Number#6#1#PRE#SUF>>`
    /// (digits, start, prefix, suffix).
    pub text: [String; 6],
    /// The standard face the text is drawn in (#3754): Helvetica (the default), Times or Courier.
    pub font: added::Family,
    pub font_size: f64,
    pub color: Rgb,
    pub underline: bool,
    /// Margins in points: top, bottom, left, right (the text's distance from the page edges).
    pub margins: [f64; 4],
    /// The number `<<1>>` shows on the first page of the range.
    pub start_number: u32,
    /// Shrink the page content so the header and footer don't cover it (Acrobat's Appearance
    /// Options): the original content is scaled down evenly into the band the header and footer
    /// leave free, centred across the page. Remove and Update take the scaling away again.
    pub shrink: bool,
}

impl Default for HeaderFooter {
    /// Acrobat's defaults: 8 pt black, margins 0.5 in top and bottom, 1 in left and right.
    fn default() -> Self {
        Self {
            text: Default::default(),
            font: added::Family::Helvetica,
            font_size: 8.0,
            color: [0.0; 3],
            underline: false,
            margins: [36.0, 36.0, 72.0, 72.0],
            start_number: 1,
            shrink: false,
        }
    }
}

fn recordable_text(text: &str) -> bool {
    let meets_ascii_encoding = |byte| matches!(byte, b' '..=b'~' | b'\n' | b'\r' | b'\t');
    if text.len() > MAX_RECORDED_TEXT.saturating_mul(2) {
        return false;
    }
    if text.bytes().all(meets_ascii_encoding) {
        text.len() <= MAX_RECORDED_TEXT
    } else {
        text.encode_utf16().take(MAX_RECORDED_TEXT / 2).count() < MAX_RECORDED_TEXT / 2
    }
}

impl HeaderFooter {
    /// The first character [`add_header_footer`] would refuse, because neither the standard
    /// fonts nor (for Thai) the Thai face can draw it (#125). Tokens only add ASCII (Bates
    /// prefixes and suffixes are part of the template), so checking the templates, split as
    /// `expand`'s output is, covers every page (and a `\r` that would be drawn is refused too).
    /// The dialog asks this too, so its preview never offers text that applying refuses (#2013).
    pub fn first_undrawable(&self) -> Option<char> {
        self.text.iter().flat_map(|t| t.lines()).find_map(first_undrawable_in_line)
    }

    /// The room the header and the footer take at the top and the bottom of a page, in points:
    /// the margin, the lines of the tallest box, and a clearance of half the font size. A side
    /// without text takes none. This is the room [`HeaderFooter::shrink`] keeps free.
    pub fn bands(&self) -> (f64, f64) {
        let mut lines = [0; 2];
        for (position, text) in self.text.iter().enumerate().filter(|(_, text)| !text.trim().is_empty()) {
            let band = position / 3;
            lines[band] = lines[band].max(text.lines().count().max(1));
        }
        let size = self.font_size;
        let height = |side, count: usize, cap| {
            if count == 0 { 0.0 } else { self.margins[side] + size * cap + (count - 1) as f64 * (size * 1.2) + size / 2.0 }
        };
        (height(0, lines[0], 1.0), height(1, lines[1], 0.8))
    }
}

/// One header and footer in a document: its settings and the pages (0-based, ascending) it is on.
/// Marks with the same settings count as one.
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderFooterMark {
    pub pages: Vec<usize>,
    pub settings: HeaderFooter,
}

/// The entry of a header and footer's content streams that keeps its settings, so Update can tell
/// several apart and fill the dialog with the one chosen (#5785). Drawn text alone can't say
/// which tokens made it. Private to Baya PDF (like `/PCMark`); other readers ignore it.
pub(crate) const SETTINGS_KEY: &[u8] = b"PCHeaderFooter";

/// The most bytes one recorded text box may take. A dialog box never needs more, and it bounds
/// what listing the headers and footers of a hostile file decodes.
const MAX_RECORDED_TEXT: usize = 16 * 1024;

/// `f` of `o`, or of what it refers to: a direct value is read in place, never copied, so a large
/// one costs nothing until it has been checked. (`Document::resolve` copies a direct value whole.)
pub(crate) fn read<T>(doc: &Document, o: &Object, f: impl FnOnce(&Object) -> Option<T>) -> Option<T> {
    match o {
        Object::Ref(_) => f(&doc.resolve(o)),
        _ => f(o),
    }
}

/// An array of exactly `N` numbers, each resolved: a rewriting tool may make any of them indirect.
fn numbers<const N: usize>(doc: &Document, object: &Object) -> Option<[f64; N]> {
    read(doc, object, |object| {
        let array: &[Object; N] = object.as_array()?.as_slice().try_into().ok()?;
        let mut result = [0.0; N];
        for (output, raw) in result.iter_mut().zip(array) {
            *output = read(doc, raw, Object::as_f64)?;
        }
        Some(result)
    })
}

impl HeaderFooter {
    /// Why [`add_header_footer`] refuses these settings, if it does. A recorded header and footer
    /// is listed only when it passes too, so every one Update offers is one OK can apply.
    pub(crate) fn check(&self) -> Result<(), EditError> {
        if self.text.iter().all(|t| t.trim().is_empty()) {
            return Err(EditError::Invalid("type the header or footer text first".into()));
        }
        // Measured as recorded: a box the listing would refuse to decode must not be added, or it
        // could never be listed and updated, only replaced page-wide.
        if self.text.iter().any(|text| !recordable_text(text)) {
            return Err(EditError::Invalid(format!("a header or footer box can hold at most {} KB of text", MAX_RECORDED_TEXT / 1024)));
        }
        if let Some(c) = self.first_undrawable() {
            return Err(super::place::undrawable(c));
        }
        if !(self.font_size.is_finite() && self.font_size > 0.0 && self.font_size <= 200.0 && self.margins.iter().all(|m| m.is_finite() && *m >= 0.0))
        {
            return Err(EditError::Invalid("invalid font size or margins".into()));
        }
        Ok(())
    }

    /// These settings as the [`SETTINGS_KEY`] entry. The colour is recorded as drawn (see `rgb`),
    /// so a header added with an out-of-range colour can still be listed and updated.
    pub(crate) fn to_object(&self) -> Object {
        let pdf_numbers = |values: &[f64]| Object::Array(values.iter().map(|&value| Object::Real(value)).collect());
        let color = self.color.map(|value| if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 });
        let text = self.text.iter().map(|text| Object::String(craft_pdf::cos::PdfString::text(text))).collect();
        Object::Dict(
            [
                (b"Text".as_slice(), Object::Array(text)),
                (b"Font", Object::name(self.font.label())),
                (b"Size", Object::Real(self.font_size)),
                (b"Color", pdf_numbers(&color)),
                (b"Underline", Object::Bool(self.underline)),
                (b"Margins", pdf_numbers(&self.margins)),
                (b"Start", Object::Int(i64::from(self.start_number))),
                (b"Shrink", Object::Bool(self.shrink)),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_vec(), value))
            .collect(),
        )
    }

    /// Settings back from a [`SETTINGS_KEY`] entry. `None` unless every value is one the dialog
    /// could have written: a file can say anything here.
    pub(crate) fn from_object(doc: &Document, o: &Object) -> Option<Self> {
        let mut unlimited = usize::MAX;
        Self::from_object_within(doc, o, &mut unlimited)
    }

    /// [`from_object`](Self::from_object), converting at most `budget` bytes of text, which it
    /// takes from: `None` once that is spent, leaving it 0 so a scan can tell settings it could not
    /// afford from ones it could not read. Bounds what one scan of a document converts.
    pub(crate) fn from_object_within(doc: &Document, o: &Object, budget: &mut usize) -> Option<Self> {
        #[cfg(test)]
        DECODED.with(|decoded| decoded.set(decoded.get() + 1));
        read(doc, o, |object| {
            let dict = object.as_dict()?;
            let text = read(doc, dict.get(b"Text")?, |array| {
                let raw: &[Object; 6] = array.as_array()?.as_slice().try_into().ok()?;
                let mut text = std::array::from_fn(|_| String::new());
                for (value, raw) in text.iter_mut().zip(raw) {
                    *value = read(doc, raw, |raw| {
                        let value = raw.as_string().filter(|value| value.bytes.len() <= MAX_RECORDED_TEXT)?;
                        match budget.checked_sub(value.bytes.len()) {
                            Some(remaining) => {
                                *budget = remaining;
                                Some(value.to_text())
                            }
                            None => {
                                *budget = 0;
                                None
                            }
                        }
                    })?;
                }
                Some(text)
            })?;
            let name = read(doc, dict.get(b"Font")?, |font| Some(font.as_name()?.to_vec()))?;
            let font =
                [added::Family::Helvetica, added::Family::Times, added::Family::Courier].into_iter().find(|font| font.label().as_bytes() == name)?;
            let flag = |key: &[u8]| read(doc, dict.get(key)?, |raw| if let Object::Bool(value) = raw { Some(*value) } else { None });
            let settings = Self {
                text,
                font,
                font_size: read(doc, dict.get(b"Size")?, Object::as_f64)?,
                color: numbers(doc, dict.get(b"Color")?)?,
                underline: flag(b"Underline")?,
                margins: numbers(doc, dict.get(b"Margins")?)?,
                start_number: read(doc, dict.get(b"Start")?, |raw| u32::try_from(raw.as_int()?).ok())?,
                shrink: flag(b"Shrink")?,
            };
            settings.check().ok()?;
            settings.color.iter().all(|color| (0.0..=1.0).contains(color)).then_some(settings)
        })
    }
}

#[cfg(test)]
thread_local! {
    /// How many settings entries [`HeaderFooter::from_object_within`] has read on this thread.
    pub(crate) static DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The header and footer settings a [`SETTINGS_KEY`] entry records, if it records ones that
/// [`add_header_footer`](crate::add_header_footer) would accept: what redaction matches a
/// header's streams by, however each stores them.
pub fn recorded_header_footer(doc: &Document, value: &Object) -> Option<HeaderFooter> {
    HeaderFooter::from_object(doc, value)
}

/// The `cm` that shrinks a page's original content (user space) into the band `hf` leaves free,
/// for a page shown `size` (display space) with view matrix `view` (display to user space): an
/// even scale, centred across, the content's bottom on the footer's band.
pub(crate) fn shrink_matrix(hf: &HeaderFooter, (width, height): (f64, f64), matrix: [f64; 6]) -> Result<[f64; 6], EditError> {
    let (top, bottom) = hf.bands();
    let available = height - top - bottom;
    if !available.is_finite() || available < 1.0 || !width.is_finite() || width <= 0.0 {
        return Err(EditError::Invalid("the header and footer margins leave no room for the page content to shrink into".into()));
    }
    let [a, b, c, d, e, f] = matrix;
    let determinant = a * d - b * c;
    if !determinant.is_finite() || determinant.abs() <= 1e-12 {
        return Err(EditError::Invalid("the page can't be shrunk: its view matrix is degenerate".into()));
    }
    // A uniform scale commutes with the linear part of the page's view transform.
    // Transform the display-space translation and compensate for the view's origin.
    let factor = available / height;
    let dx = (width - width * factor) / 2.0;
    let origin = 1.0 - factor;
    Ok([factor, 0.0, 0.0, factor, a * dx + c * bottom + origin * e, b * dx + d * bottom + origin * f])
}

/// A picture for a background or watermark (Acrobat: Source ▸ File): an XObject already in
/// the document, an image (drawn into a unit square) or a form (a page of a PDF).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkSource {
    pub xobject: craft_pdf::cos::ObjRef,
    /// Its natural size in points.
    pub size: (f64, f64),
    /// An image XObject (unit square); otherwise a form whose `/Matrix` maps it to `size`.
    pub image: bool,
}

/// A watermark: text, or a picture from a file (`source`; the text is then ignored).
#[derive(Clone, Debug, PartialEq)]
pub struct Watermark {
    pub text: String,
    pub source: Option<MarkSource>,
    /// Pictures: size relative to the page (1.0 fits the page).
    pub scale: f64,
    /// 0 = fit: about half the page diagonal.
    pub font_size: f64,
    pub color: Rgb,
    /// 0–1.
    pub opacity: f64,
    /// Degrees counter-clockwise (Acrobat's 45° runs from bottom-left to top-right).
    pub rotation: f64,
    /// Draw behind the page content instead of on top.
    pub behind: bool,
    /// Offset of the centre from the page centre, in points (right, up).
    pub offset: [f64; 2],
}

impl Watermark {
    /// The first character of a text watermark [`add_watermark`] would refuse, because neither
    /// the standard fonts nor (for Thai) the Thai face can draw it (#125). A picture watermark
    /// draws no text.
    pub fn first_undrawable(&self) -> Option<char> {
        match self.source {
            Some(_) => None,
            None => self.text.trim().lines().find_map(first_undrawable_in_line),
        }
    }
}

impl Default for Watermark {
    fn default() -> Self {
        Self {
            text: String::new(),
            source: None,
            scale: 0.5,
            font_size: 0.0,
            color: [0.6, 0.6, 0.6],
            opacity: 0.5,
            rotation: 45.0,
            behind: false,
            offset: [0.0; 2],
        }
    }
}

/// A background behind the page content: a solid colour, or a picture from a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Background {
    pub color: Rgb,
    pub opacity: f64,
    pub source: Option<MarkSource>,
    /// Pictures: size relative to the page (1.0 fits the page).
    pub scale: f64,
    /// Replace a white backdrop the page paints itself, which would hide the background
    /// ([`backdrop`](crate::backdrop)). Removing the background turns it back on where that is
    /// still safe ([`backdrops_left_off`](crate::backdrops_left_off) are the pages where it isn't).
    pub replace_backdrop: bool,
}

impl Default for Background {
    /// A light yellow that still reads as a colour on screen (a near-white default looked as if
    /// nothing had happened).
    fn default() -> Self {
        Self { color: [1.0, 0.95, 0.7], opacity: 1.0, source: None, scale: 1.0, replace_backdrop: true }
    }
}

/// Drawing a picture mark: fitted to the page at `scale`, centred (plus `offset`), turned by
/// `rotation` degrees. Returns the content and the resource name it uses.
pub(crate) fn picture(source: &MarkSource, page: (f64, f64), scale: f64, rotation: f64, offset: [f64; 2]) -> String {
    let [width, height] = [source.size.0, source.size.1].map(|side| side.max(0.01));
    let scale = if scale > 0.0 && scale.is_finite() { scale } else { 1.0 };
    let fit = (page.0 / width).min(page.1 / height) * scale;
    let [placed_width, placed_height] = [width * fit, height * fit];
    let (sine, cosine) = rotation.to_radians().sin_cos();
    let [a, b, c, d, x, y] = [cosine, sine, -sine, cosine, page.0 / 2.0 + offset[0], page.1 / 2.0 + offset[1]].map(n);
    let [sx, sy] = if source.image { [placed_width, placed_height] } else { [fit, fit] }.map(n);
    let [dx, dy] = [-placed_width / 2.0, -placed_height / 2.0].map(n);
    format!("{a} {b} {c} {d} {x} {y} cm\n{sx} 0 0 {sy} {dx} {dy} cm\n/PCPic{} Do\n", source.xobject.num)
}

/// Register a mark picture in the page's own resources (`/PCPic<num>`).
pub(crate) fn add_picture_resource(doc: &mut Document, page: &baya_pdf_model::Page, source: &MarkSource) -> Result<(), EditError> {
    let current = baya_pdf_model::Page { obj: page.obj, dict: doc.get(page.obj).as_dict().cloned().unwrap_or_default() };
    crate::place::edit_resources(doc, &current, |doc, resources| {
        let mut pictures = crate::place::copied_dict(doc, resources, b"XObject");
        let name = format!("PCPic{}", source.xobject.num).into_bytes();
        pictures.set(name, Object::Ref(source.xobject));
        resources.set(b"XObject".to_vec(), Object::Dict(pictures));
    })
}

/// Values tokens need that come from outside the document.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Context {
    /// Today's date: (year, month 1–12, day 1–31).
    pub date: (i64, u32, u32),
}

// Model-derived transforms can contain tiny scale factors; retain their PDF decimal precision.
pub(crate) fn matrix_number(value: f64) -> String {
    let mut bytes = Vec::new();
    craft_pdf::cos::serialize(&Object::Real(value), &mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn n(value: f64) -> String {
    if value.abs() < 0.0005 {
        return "0".to_owned();
    }
    let mut rounded = format!("{value:.3}");
    let used = rounded.trim_end_matches('0').trim_end_matches('.').len();
    rounded.truncate(used);
    if rounded == "-0" { "0".into() } else { rounded }
}

pub(crate) fn rgb(c: Rgb) -> String {
    let c = c.map(|x| x.clamp(0.0, 1.0));
    format!("{} {} {} rg", n(c[0]), n(c[1]), n(c[2]))
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Expand `<<…>>` tokens for page `index` (0-based within the range) of `count`.
pub fn expand(template: &str, page_number: u32, count: usize, bates: u64, cx: &Context) -> String {
    let mut output = String::with_capacity(template.len());
    let mut cursor = 0;
    let mut close = 0;
    while let Some(relative) = template[cursor..].find("<<") {
        let start = cursor + relative;
        output.push_str(&template[cursor..start]);
        if close < start + 2 {
            let Some(relative) = template[start + 2..].find(">>") else {
                output.push_str(&template[start..]);
                return output;
            };
            close = start + 2 + relative;
        }

        if expand_one(&mut output, &template[start + 2..close], page_number, count, bates, cx.date) {
            cursor = close + 2;
        } else {
            // A token can follow an unmatched '<', including inside an unknown token.
            output.push('<');
            cursor = start + 1;
        }
    }
    output.push_str(&template[cursor..]);
    output
}

fn expand_one(out: &mut String, token: &str, page: u32, count: usize, bates: u64, date: (i64, u32, u32)) -> bool {
    use std::fmt::Write;

    let (year, month, day) = date;
    let yy = year.rem_euclid(100);
    let result = match token {
        "1" => write!(out, "{page}"),
        "n" => write!(out, "{count}"),
        "1 of n" => write!(out, "{page} of {count}"),
        "1/n" => write!(out, "{page}/{count}"),
        "Page 1" => write!(out, "Page {page}"),
        "Page 1 of n" => write!(out, "Page {page} of {count}"),
        "m/d" => write!(out, "{month}/{day}"),
        "m/d/yy" => write!(out, "{month}/{day}/{yy:02}"),
        "m/d/yyyy" => write!(out, "{month}/{day}/{year}"),
        "mm/dd/yy" => write!(out, "{month:02}/{day:02}/{yy:02}"),
        "mm/dd/yyyy" => write!(out, "{month:02}/{day:02}/{year}"),
        "d/m/yy" => write!(out, "{day}/{month}/{yy:02}"),
        "d/m/yyyy" => write!(out, "{day}/{month}/{year}"),
        "dd/mm/yyyy" => write!(out, "{day:02}/{month:02}/{year}"),
        "d.m.yy" => write!(out, "{day}.{month}.{yy:02}"),
        "d.m.yyyy" => write!(out, "{day}.{month}.{year}"),
        "dd.mm.yy" => write!(out, "{day:02}.{month:02}.{yy:02}"),
        "dd.mm.yyyy" => write!(out, "{day:02}.{month:02}.{year}"),
        "yyyy-mm-dd" => write!(out, "{year}-{month:02}-{day:02}"),
        "yyyy/mm/dd" => write!(out, "{year}/{month:02}/{day:02}"),
        "yyyy/m/d" => write!(out, "{year}/{month}/{day}"),
        "mmmm d, yyyy" => write!(out, "{} {day}, {year}", MONTHS[(month.clamp(1, 12) - 1) as usize]),
        candidate if candidate.starts_with("Bates Number") => {
            let mut parts = candidate.split('#').skip(1);
            let digits = parts.next().and_then(|digits| digits.parse::<usize>().ok()).unwrap_or(6).clamp(1, 15);
            let prefix = parts.nth(1).unwrap_or_default();
            let suffix = parts.next().unwrap_or_default();
            write!(out, "{prefix}{bates:0digits$}{suffix}")
        }
        _ => return false,
    };
    result.is_ok()
}

/// The Bates start number in a template (`<<Bates Number#digits#start#…>>`), if any.
pub(crate) fn bates_start(template: &str) -> Option<u64> {
    let (_, tail) = template.split_once("<<Bates Number")?;
    let (parameters, _) = tail.split_once(">>")?;
    Some(parameters.split('#').nth(2).and_then(|value| value.parse().ok()).unwrap_or(1))
}

#[cfg(test)]
mod expand_tests {
    use super::*;

    #[test]
    fn expand_token_after_extra_angle_brackets() {
        let cx = Context::default();
        assert_eq!(expand("<<<1>>>", 3, 9, 1, &cx), "<3>");
        assert_eq!(expand("<< <<1>>", 3, 9, 1, &cx), "<< 3");
        assert_eq!(expand("<<x>> <<1>>", 3, 9, 1, &cx), "<<x>> 3");
    }
}
