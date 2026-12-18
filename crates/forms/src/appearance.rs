//! Field appearances (§12.7.4.3 and §12.5.5), execution plan M6.2.
//!
//! Text and choice fields are drawn from their `/DA` (font, size, colour) and the widget's `/MK`
//! (background and border colours) and `/BS` (border width and style), inside a `/Tx BMC … EMC`
//! marked-content block as viewers expect. Supported: single-line, multiline (wrapped), comb,
//! password, quadding, auto font size (`0 Tf`), combo boxes and list boxes (selection shown).
//!
//! The `/DA` font is used when the form's `/DR` defines it as a simple font that can encode the
//! displayed text (using its own encoding and Differences), or as a composite font with a
//! predefined Unicode CMap such as `UniJIS-UTF16-H`, as Japanese forms use. Otherwise (unsupported
//! characters, other composite fonts, missing resources) Helvetica is used. Text the chosen font
//! can't hold (outside WinAnsi in Helvetica, or beyond U+FFFF in a UCS-2 CMap) is drawn as `?`, as
//! Acrobat keeps a value its field font can't show: the value itself is stored as typed,
//! [`field_appearance_drawn`] returns the first such character, and the caller marks the widget
//! (`baya_pdf_fonts::UNDRAWN_MARK`) and asks other viewers to redraw the field
//! (`/NeedAppearances`). Widths are the field font's own (its `/Widths`, or the standard-14
//! metrics), Helvetica's when Helvetica stands in, and one em per full-width character in
//! composite fonts.
//!
//! `/MK /R` (0, 90, 180, 270, counterclockwise) lays the content out in the upright box and sets
//! the appearance `/Matrix` so that box lands on the widget rectangle. Any other value is 0, and
//! rotation 0 leaves `/Matrix` off.

use baya_pdf_fonts::pdf::Metrics;
use baya_pdf_fonts::shaped_text::{self, Piece, ShapedFonts};
use baya_pdf_fonts::{UnicodeCMap, cjk_width, helvetica_width, literal, win_ansi, wrap_with};
use craft_pdf::cos::{Dict, Document, Object, Stream};

use crate::{Field, FieldKind, Widget, acroform, flags};

/// Format a number for content streams.
fn n(value: f64) -> String {
    if value.abs() < 0.0005 {
        return String::from("0");
    }
    let mut number = format!("{value:.3}");
    if number.contains('.') {
        let digits = number.trim_end_matches('0').trim_end_matches('.').len();
        number.truncate(digits);
    }
    number
}

/// Format a number for content streams (up to three decimals).
pub fn fmt(v: f64) -> String {
    n(v)
}

/// The font size an auto-sized (`0 Tf`) text field uses for `text` in a `width` × `height` box
/// (inside the padding), measured by `width_of(text, size)`, never under 4 pt. Single-line text
/// takes the size the height gives, as Acrobat Reader draws it however tall the box (the size is
/// implementation-defined, ISO 32000-2 §12.7.4.3), and shrinks until it fits the width; multiline
/// text takes the largest size up to 12 pt whose wrapped lines fit the height. The page
/// appearance and the on-screen editor share this.
pub fn auto_text_size(text: &str, width: f64, height: f64, multiline: bool, width_of: impl Fn(&str, f64) -> f64) -> f64 {
    let one_line = |size| width_of(text, size);
    let wrapped = |size| wrap_with(text, size, layout_width(width), &width_of).len() as f64 * size * 1.15;
    auto_text_size_by(width, height, multiline, one_line, wrapped)
}

fn layout_width(width: f64) -> f64 {
    if width.is_finite() { width.max(1.0) } else { 1.0 }
}

/// The automatic font size of a comb field (`Field::is_comb`) whose cells are `height` tall inside
/// the padding: 4 to 12 pt, as only the height bounds a one-character cell. The page appearance
/// and the on-screen editor share this.
pub fn comb_auto_text_size(height: f64) -> f64 {
    if height.is_finite() { (height / 1.15).clamp(4.0, 12.0) } else { 4.0 }
}

/// The tallest box single-line auto-size follows, as a sanity bound: the largest page side
/// ISO 32000-1 Annex C recommends.
pub(crate) const MAX_AUTO_HEIGHT: f64 = 14_400.0;

/// [`auto_text_size`] with the text measured by the caller: `line_width(size)` is its width on
/// one line, `wrapped_height(size)` its height wrapped at `width`. The screen measures in its
/// own font, whose widths and line breaks differ from the page's.
pub fn auto_text_size_by(width: f64, height: f64, multiline: bool, line_width: impl Fn(f64) -> f64, wrapped_height: impl Fn(f64) -> f64) -> f64 {
    let height = if height.is_finite() { height } else { 0.0 };
    if multiline {
        return (9..=24)
            .rev()
            .map(|half_points| f64::from(half_points) / 2.0)
            .find(|&size| !matches!(wrapped_height(size).partial_cmp(&height), Some(std::cmp::Ordering::Greater)))
            .unwrap_or(4.0);
    }
    let size = (height.min(MAX_AUTO_HEIGHT) / 1.15).max(4.0);
    let available = layout_width(width);
    let measured = line_width(size);
    if measured > available && measured.is_finite() { (size * available / measured).max(4.0) } else { size }
}

/// How a text field's widget lays its value out in [`field_appearance_drawn`], for asking
/// whether a value fits it ([`TextBox::fits`]): what a field that doesn't scroll (`DoNotScroll`,
/// ISO 32000-2 Table 228) still takes. Built from the same pieces the appearance uses: the `/DA`
/// font from the form's `/DR` (Helvetica where that font can't show the text), the room inside
/// the border and the 2 pt padding, the `/DA` size (or the automatic size), and wrapping for a
/// multi-line field; the two must change together.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    /// The `/DA` font from `/DR`, when it is one the appearance can draw with.
    font: Option<FontText>,
    /// Width and height inside the border and padding.
    inner_w: f64,
    inner_h: f64,
    /// The `/DA` size; `None` for an automatic (`0 Tf`) size, which shrinks to fit.
    size: Option<f64>,
    multiline: bool,
    password: bool,
    /// A comb field: its cells, not its width, bound it (`/MaxLen`).
    comb: bool,
}

/// The [`TextBox`] widget `w` of text field `f` lays its value out in.
pub fn text_box(doc: &Document, field: &Field, widget: &Widget) -> TextBox {
    let object = doc.get(widget.obj);
    let empty = Dict::new();
    let properties = object.as_dict().unwrap_or(&empty);
    let place = widget_placement(doc, properties, widget);
    let content_inset = (border_width(doc, properties) + 2.0) * 2.0;
    let local = properties.get(b"DA").and_then(|raw| doc.resolve(raw).as_string().map(|text| text.to_text()));
    let da = parse_da(local.as_deref().unwrap_or(&field.da));
    TextBox {
        font: dr_font(doc, &da.font).map(|(_, font)| font),
        inner_w: (place.layout_w - content_inset).max(1.0),
        inner_h: place.layout_h - content_inset,
        size: (da.size.is_finite() && da.size > 0.0).then_some(da.size),
        multiline: field.has(flags::MULTILINE),
        password: field.has(flags::PASSWORD),
        comb: field.is_comb(),
    }
}

pub(crate) fn widget_placement(doc: &Document, properties: &Dict, widget: &Widget) -> Placement {
    let [left, bottom, right, top] = widget.rect;
    placement(mk_rotation(doc, properties), (right - left).max(1.0), (top - bottom).max(1.0))
}

impl TextBox {
    /// Whether `text` fits: on one line within the width, or, multi-line, wrapped within the
    /// height, as the appearance draws it. An automatic size shrinks before text stops fitting,
    /// so such a field is full only when the text no longer fits at its smallest size (4 pt). A
    /// comb field always fits (its `/MaxLen` bounds it).
    pub fn fits(&self, text: &str) -> bool {
        if text.is_empty() || self.comb {
            return true;
        }
        let shown = if self.password { std::borrow::Cow::Owned("*".repeat(text.chars().count())) } else { std::borrow::Cow::Borrowed(text) };
        let encodes = |font: &FontText, skip_latin: bool| {
            let run = |text: &str| {
                if skip_latin {
                    let own: String = text.chars().filter(|&ch| !shaped_text::latin_fallback(ch)).collect();
                    font.can_encode(&own)
                } else {
                    font.can_encode(text)
                }
            };
            if self.multiline { shown.split(['\n', '\r']).all(run) } else { run(&shown) }
        };
        let latin = !self.font.as_ref().is_some_and(|font| encodes(font, false));
        let font = self.font.as_ref().filter(|font| !latin || encodes(font, true)).unwrap_or(&FontText::WinAnsi);
        let measure = |text: &str, size: f64| shaped_text::fallback_width(text, size, false, latin, |text, size| font.width(text, size));
        let size = self.size.unwrap_or(4.0);
        if self.multiline {
            let lines = wrap_with(&shown, size, self.inner_w, measure);
            let extension = lines.len().saturating_sub(1) as f64 * size * 1.15;
            return extension + 1.057 * size <= self.inner_h + 2.0 + 0.01 && lines.iter().all(|line| measure(line, size) <= self.inner_w + 0.01);
        }
        let display = if shown.contains(['\r', '\n']) { std::borrow::Cow::Owned(shown.replace(['\r', '\n'], " ")) } else { shown };
        measure(&display, size) <= self.inner_w + 1e-6
    }

    /// An edit from `before` to `after` as a field that doesn't scroll takes it: all of it when
    /// `after` fits, and otherwise as much of the text it inserted (typed or pasted) as still
    /// fits, keeping what it removed removed. Returns the text and where the caret goes (in
    /// characters, after what was kept of the insertion).
    pub fn fitted_edit(&self, before: &str, after: &str) -> (String, usize) {
        let (mut shared_bytes, mut shared_chars) = (0, 0);
        for (old, new) in before.chars().zip(after.chars()) {
            if old != new {
                break;
            }
            shared_bytes += old.len_utf8();
            shared_chars += 1;
        }
        let old_tail = &before[shared_bytes..];
        let new_tail = &after[shared_bytes..];
        let matching_tail =
            old_tail.chars().rev().zip(new_tail.chars().rev()).take_while(|(old, new)| old == new).map(|(ch, _)| ch.len_utf8()).sum::<usize>();
        let (prefix, trailing) = after.split_at(shared_bytes);
        let (inserted, suffix) = trailing.split_at(trailing.len() - matching_tail);
        if self.fits(after) {
            return (after.to_owned(), shared_chars + inserted.chars().count());
        }

        // Byte offsets let the binary search reuse one candidate buffer and move the
        // caret by scalar count, including when the pasted text is multi-byte.
        let ends: Vec<_> = std::iter::once(0).chain(inserted.char_indices().map(|(offset, ch)| offset + ch.len_utf8())).collect();
        let mut candidate = String::with_capacity(after.len());
        candidate.push_str(prefix);
        let mut render = |count: usize| {
            candidate.truncate(prefix.len());
            candidate.push_str(&inserted[..ends[count]]);
            candidate.push_str(suffix);
            self.fits(&candidate)
        };

        let n = ends.len() - 1;
        let changes_font = self.font_switch(prefix, inserted, suffix);
        let keep = match changes_font {
            Some(first) => {
                // Search the new face first. A fitting prefix there wins over every
                // shorter prefix measured in the original face.
                longest_prefix(first, n, &mut render).or_else(|| longest_prefix(0, first - 1, &mut render))
            }
            None => longest_prefix(0, n, &mut render),
        }
        .unwrap_or(0);

        candidate.truncate(prefix.len());
        candidate.push_str(&inserted[..ends[keep]]);
        candidate.push_str(suffix);
        (candidate, shared_chars + keep)
    }

    fn font_switch(&self, prefix: &str, inserted: &str, suffix: &str) -> Option<usize> {
        let font = self.font.as_ref().filter(|_| !self.password)?;
        let encodes = |ch: char| {
            let mut utf8 = [0; 4];
            (self.multiline && matches!(ch, '\n' | '\r')) || font.can_encode(ch.encode_utf8(&mut utf8))
        };
        if prefix.chars().chain(suffix.chars()).all(encodes) { inserted.chars().position(|ch| !encodes(ch)).map(|index| index + 1) } else { None }
    }
}

fn longest_prefix(mut lower: usize, mut upper: usize, fits: &mut impl FnMut(usize) -> bool) -> Option<usize> {
    if lower > upper || !fits(lower) {
        return None;
    }
    while lower < upper {
        let middle = lower + (upper - lower).div_ceil(2);
        if fits(middle) {
            lower = middle;
        } else {
            upper = middle - 1;
        }
    }
    Some(lower)
}
/// `/MK /R` as a quadrant, or 0 when it is missing or not a multiple of 90.
pub(crate) fn mk_rotation(doc: &Document, widget: &Dict) -> i64 {
    let cardinal = (|| {
        let mk = doc.resolve(widget.get(b"MK")?);
        let rotation = doc.resolve(mk.as_dict()?.get(b"R")?);
        let angle = degrees(&rotation)?;
        (angle % 90 == 0).then(|| angle.rem_euclid(360))
    })();
    cardinal.unwrap_or_default()
}

fn degrees(o: &Object) -> Option<i64> {
    if let Some(i) = o.as_int() {
        return Some(i);
    }
    let v = o.as_f64()?;
    (v.is_finite() && v.abs() <= 1.0e6).then_some(v.round() as i64)
}

/// Where an appearance is drawn: the upright layout box, and the `/Matrix` that turns it onto
/// the widget rectangle. Rotation 0 has no matrix.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub layout_w: f64,
    pub layout_h: f64,
    pub matrix: Option<[f64; 6]>,
}

pub(crate) fn placement(rotation: i64, page_w: f64, page_h: f64) -> Placement {
    let (layout_w, layout_h) = if matches!(rotation, 90 | 270) { (page_h, page_w) } else { (page_w, page_h) };
    let matrix = match rotation {
        90 => Some([0.0, 1.0, -1.0, 0.0, page_w, 0.0]),
        180 => Some([-1.0, 0.0, 0.0, -1.0, page_w, page_h]),
        270 => Some([0.0, -1.0, 1.0, 0.0, 0.0, page_h]),
        _ => None,
    };
    Placement { layout_w, layout_h, matrix }
}

pub(crate) fn set_form_box(dict: &mut Dict, place: Placement) {
    let Placement { layout_w, layout_h, matrix } = place;
    let dimensions: Vec<_> = [0.0, 0.0, layout_w, layout_h].into_iter().map(Object::Real).collect();
    dict.set(b"BBox".to_vec(), Object::Array(dimensions));
    if let Some(matrix) = matrix {
        dict.set(b"Matrix".to_vec(), Object::Array(matrix.map(Object::Real).to_vec()));
    }
}

/// A parsed default appearance string: font resource name, size (0 = auto) and colour operator.
#[derive(Clone, Debug, PartialEq)]
pub struct Da {
    pub font: String,
    pub size: f64,
    /// The colour operation as written (`0 g`, `1 0 0 rg`, `0 0 0 1 k`).
    pub color: String,
}

pub fn parse_da(da: &str) -> Da {
    let mut result = Da { font: "Helv".to_owned(), size: 0.0, color: "0 g".to_owned() };
    let mut most_recent = [None; 4];
    for token in da.split_whitespace() {
        let operands = match token {
            "Tf" => {
                if let [_, _, Some(font), Some(size)] = most_recent {
                    result.font = str::trim_start_matches(font, '/').to_owned();
                    result.size = size.parse::<f64>().ok().filter(|size| size.is_finite() && *size >= 0.0).unwrap_or(0.0).min(300.0);
                }
                None
            }
            "g" => Some(&most_recent[3..]),
            "rg" => Some(&most_recent[1..]),
            "k" => Some(&most_recent[..]),
            _ => None,
        };
        if let Some(operands) = operands
            && operands.iter().all(|operand| operand.is_some_and(|value| value.parse::<f64>().is_ok()))
        {
            result.color.clear();
            for operand in operands.iter().flatten() {
                result.color.push_str(operand);
                result.color.push(' ');
            }
            result.color.push_str(token);
        }
        most_recent.rotate_left(1);
        most_recent[3] = Some(token);
    }
    result
}

/// How a field font's text is encoded and measured.
#[derive(Clone, Debug, PartialEq)]
enum FontText {
    WinAnsi,
    /// A reused simple font's encoding, including indirect dictionaries and Differences.
    Simple(Box<Metrics>),
    /// A composite font with a predefined Unicode CMap.
    Unicode(UnicodeCMap),
}

impl FontText {
    fn encode(&self, text: &str) -> Vec<u8> {
        match self {
            Self::WinAnsi => win_ansi(text),
            Self::Simple(metrics) => metrics.encode(&font_space(text, false)).unwrap_or_default(),
            Self::Unicode(cmap) => cmap.encode(text),
        }
    }

    fn can_encode(&self, text: &str) -> bool {
        if let Self::Simple(metrics) = self {
            return metrics.encode(&font_space(text, false)).is_some();
        }
        true
    }

    /// The first character of `s` the encoding can't hold, which [`Self::encode`] writes as `?`
    /// (a reused simple font is only chosen when it holds them all): reported by
    /// [`field_appearance_drawn`], so that `?` is never silent (app-agents.md rule 13).
    fn first_unencodable(&self, text: &str) -> Option<char> {
        match self {
            Self::WinAnsi => baya_pdf_fonts::first_undrawable(text),
            Self::Unicode(cmap) => cmap.first_unencodable(text),
            Self::Simple(metrics) => {
                let text = font_space(text, false);
                if metrics.encode(&text).is_some() {
                    return None;
                }
                let mut seen = std::collections::HashSet::new();
                let mut utf8 = [0; 4];
                text.chars().find(|&ch| seen.insert(ch) && metrics.encode(ch.encode_utf8(&mut utf8)).is_none())
            }
        }
    }

    fn width(&self, text: &str, size: f64) -> f64 {
        let simple = match self {
            Self::WinAnsi => return helvetica_width(text, size),
            Self::Unicode(_) => return cjk_width(text, size),
            Self::Simple(metrics) => metrics,
        };
        let Some(encoded) = simple.encode(&font_space(text, true)) else {
            return helvetica_width(text, size);
        };
        let units = simple.codes(&encoded).iter().map(|&(code, _)| simple.width(code)).sum::<f64>();
        units * size
    }
}

fn font_space(text: &str, include_newlines: bool) -> std::borrow::Cow<'_, str> {
    let breaks = if include_newlines { &['\t', '\r', '\n'][..] } else { &['\t'][..] };
    if text.contains(breaks) { std::borrow::Cow::Owned(text.replace(breaks, " ")) } else { std::borrow::Cow::Borrowed(text) }
}

/// The font resource for `name` from the form's `/DR`, if it is a font we can encode for.
fn dr_font(doc: &Document, name: &str) -> Option<(Object, FontText)> {
    let form = acroform(doc)?;
    let resources = doc.resolve(form.get(b"DR")?);
    let fonts = doc.resolve(resources.as_dict()?.get(b"Font")?);
    let entry = fonts.as_dict()?.get(name.as_bytes())?;
    let font = entry.as_ref().map(|_| doc.resolve(entry));
    let description = font.as_deref().unwrap_or(entry).as_dict()?;
    let encoding = match description.name(b"Subtype")? {
        b"Type0" => FontText::Unicode(UnicodeCMap::from_name(description.name(b"Encoding")?)?),
        b"TrueType" | b"Type1" | b"MMType1" if !matches!(description.name(b"BaseFont"), Some(b"ZapfDingbats" | b"Symbol")) => {
            FontText::Simple(Box::new(Metrics::from_dict(doc, description)))
        }
        _ => return None,
    };
    Some((entry.clone(), encoding))
}

/// Draw a push button's centered caption and return its font and first undrawable character.
pub(crate) fn button_caption(doc: &Document, da: &str, caption: &str, width: f64, height: f64, auto: f64) -> (Vec<u8>, String, Object, Option<char>) {
    use std::io::Write;

    let face = parse_da(da);
    let selected = dr_font(doc, &face.font).filter(|(_, encoding)| encoding.can_encode(caption));
    let (resource, object, encoding) = match selected {
        Some((object, encoding)) => (face.font, object, encoding),
        None => (String::from("Helv"), helvetica(), FontText::WinAnsi),
    };
    let size = if face.size > 0.0 { face.size } else { auto };
    let x = (width - encoding.width(caption, size)) / 2.0;
    let y = (height - 0.7 * size) / 2.0;
    let mut operators = Vec::with_capacity(52 + caption.len() + resource.len());
    let _ = write!(operators, "BT /{resource} {size:.2} Tf {} 1 0 0 1 {x:.3} {y:.3} Tm ", face.color);
    operators.extend(literal(&encoding.encode(caption)));
    operators.extend_from_slice(b" Tj ET\n");
    let missing = encoding.first_unencodable(caption);
    (operators, resource, object, missing)
}

/// A non-embedded Helvetica font dictionary in WinAnsi encoding, the fallback when the form's
/// `/DR` has no font that can show the text.
fn helvetica() -> Object {
    Object::Dict(
        [(b"Type".as_slice(), "Font"), (b"Subtype", "Type1"), (b"BaseFont", "Helvetica"), (b"Encoding", "WinAnsiEncoding")]
            .into_iter()
            .map(|(key, name)| (key.to_vec(), Object::name(name)))
            .collect(),
    )
}

pub(crate) fn form_xobject(place: Placement, resources: Option<Dict>) -> Dict {
    let mut object = Dict::new();
    object.set(b"Type".to_vec(), Object::name("XObject"));
    object.set(b"Subtype".to_vec(), Object::name("Form"));
    set_form_box(&mut object, place);
    if let Some(resources) = resources {
        object.set(b"Resources".to_vec(), Object::Dict(resources));
    }
    object
}

/// An `/MK /BC` or `/BG` colour (ISO 32000-2 Table 192) as a fill operator. A four-entry array
/// with a non-number in it, such as `[1 0 0 null]`, is CMYK with that entry 0, as annotation `/C`
/// colours are read.
fn color_array(doc: &Document, mk: Option<&Dict>, key: &[u8]) -> Option<String> {
    let object = doc.resolve(mk?.get(key)?);
    let entries = object.as_array()?;
    let number = |value: &Object| doc.resolve(value).as_f64();
    if let [c, m, y, k] = entries.as_slice() {
        let channels = [c, m, y, k].map(|entry| n(number(entry).unwrap_or_default()));
        let [c, m, y, k] = channels;
        return Some(format!("{c} {m} {y} {k} k"));
    }

    let mut channels = entries.iter().filter_map(number);
    match std::array::from_fn(|_| channels.next()) {
        [Some(gray), None, None, None, None] => Some(format!("{} g", n(gray))),
        [Some(r), Some(g), Some(b), None, None] => Some(format!("{} {} {} rg", n(r), n(g), n(b))),
        [Some(c), Some(m), Some(y), Some(k), None] => Some(format!("{} {} {} {} k", n(c), n(m), n(y), n(k))),
        _ => None,
    }
}

fn stroke_op(fill: &str) -> String {
    match fill.rsplit_once(' ') {
        Some((nums, "g")) => format!("{nums} G"),
        Some((nums, "rg")) => format!("{nums} RG"),
        Some((nums, "k")) => format!("{nums} K"),
        _ => "0 G".into(),
    }
}

/// Background and border from `/MK` and `/BS`; returns (content, border width).
/// A round button draws a circle inside its widget rectangle.
fn frame(doc: &Document, wd: &Dict, w: f64, h: f64) -> (String, f64) {
    use std::fmt::Write;

    let mk = wd.get(b"MK").map(|raw| doc.resolve(raw));
    let colors = mk.as_deref().and_then(Object::as_dict);
    let border = wd.get(b"BS").map(|raw| doc.resolve(raw));
    let border = border.as_deref().and_then(Object::as_dict);
    let width = border.and_then(|dict| dict.get(b"W")).and_then(|raw| doc.resolve(raw).as_f64()).unwrap_or(1.0).max(0.0);
    let style = border.and_then(|dict| dict.name(b"S")).unwrap_or_default();
    let round = is_round(doc, wd);
    let center = (w / 2.0, h / 2.0);
    let radius = w.min(h).max(0.0) / 2.0;

    let mut out = String::new();
    if let Some(background) = color_array(doc, colors, b"BG") {
        let _ = if round {
            writeln!(out, "{background}\n{}f", circle_path(center.0, center.1, radius))
        } else {
            writeln!(out, "{background}\n0 0 {} {} re f", n(w), n(h))
        };
    }
    let Some(color) = color_array(doc, colors, b"BC").filter(|_| width > 0.0) else {
        return (out, 0.0);
    };

    let half = width / 2.0;
    if style == b"U" {
        let _ = writeln!(out, "{}\n{} w\n0 {} m {} {} l S", stroke_op(&color), n(width), n(half), n(w), n(half));
        return (out, width);
    }
    if round && width >= 2.0 * radius {
        let _ = writeln!(out, "{color}\n{}f", circle_path(center.0, center.1, radius));
        return (out, 2.0 * radius);
    }

    let _ = writeln!(out, "{}\n{} w", stroke_op(&color), n(width));
    if style == b"D" {
        out.push_str("[3] 0 d\n");
    }
    let _ = if round {
        writeln!(out, "{}S", circle_path(center.0, center.1, radius - half))
    } else {
        writeln!(out, "{} {} {} {} re S", n(half), n(half), n(w - width), n(h - width))
    };
    out.push_str("[] 0 d\n");

    let inset = if !round && matches!(style, b"B" | b"I") {
        bevel_edges(&mut out, [w, h], width, style == b"B");
        2.0 * width
    } else {
        width
    };
    (out, inset)
}

fn bevel_edges(out: &mut String, [w, h]: [f64; 2], k: f64, raised: bool) {
    use std::fmt::Write;

    let (x0, y0, x1, y1) = (k, k, w - k, h - k);
    let near = [[x0, y0], [x0, y1], [x1, y1], [x1 - k, y1 - k], [x0 + k, y1 - k], [x0 + k, y0 + k]];
    let far = [[x1, y1], [x1, y0], [x0, y0], [x0 + k, y0 + k], [x1 - k, y0 + k], [x1 - k, y1 - k]];
    let colors = if raised { ["1 g", "0.5 g"] } else { ["0.5 g", "0.75 g"] };
    for (color, edge) in colors.into_iter().zip([near, far]) {
        let _ = writeln!(out, "{color}");
        for ([x, y], op) in edge.into_iter().zip(["m", "l", "l", "l", "l", "l"]) {
            let _ = write!(out, "{} {} {op} ", n(x), n(y));
        }
        out.push_str("f\n");
    }
}

/// The widget flag that keeps authored radio frames round when an appearance is regenerated.
pub(crate) const ROUND_RADIO_KEY: &[u8] = b"PCFormRound";

/// Whether `wd` is an authored radio or a round XFA check button.
pub(crate) fn is_round(doc: &Document, wd: &Dict) -> bool {
    has_round_flag(doc, wd, ROUND_RADIO_KEY) || has_round_flag(doc, wd, b"PCXfaRound")
}

fn has_round_flag(doc: &Document, widget: &Dict, key: &[u8]) -> bool {
    widget.get(key).is_some_and(|flag| matches!(doc.resolve(flag).as_ref(), Object::Bool(true)))
}

/// A closed circle of radius `r` around (`cx`, `cy`) as four Bézier arcs, ending with a space
/// so a paint operator can follow.
fn circle_path(cx: f64, cy: f64, r: f64) -> String {
    let k = 0.5523 * r;
    let mut content = format!("{} {} m ", n(cx + r), n(cy));
    let arcs = [[(r, k), (k, r), (0.0, r)], [(-k, r), (-r, k), (-r, 0.0)], [(-r, -k), (-k, -r), (0.0, -r)], [(k, -r), (r, -k), (r, 0.0)]];
    for arc in arcs {
        for (x, y) in arc {
            content.push_str(&n(cx + x));
            content.push(' ');
            content.push_str(&n(cy + y));
            content.push(' ');
        }
        content.push_str("c ");
    }
    content
}

/// The width [`frame`] insets the content by: the `/BS` border width when the widget has a
/// border colour, doubled for beveled and inset borders, and 0 without a border.
fn border_width(doc: &Document, widget: &Dict) -> f64 {
    let Some(appearance) = widget.get(b"MK").map(|raw| doc.resolve(raw)) else { return 0.0 };
    if color_array(doc, appearance.as_dict(), b"BC").is_none() {
        return 0.0;
    }
    border_geometry(doc, widget).1
}

/// Line width and padding for the widget's border style.
fn border_geometry(doc: &Document, widget: &Dict) -> (f64, f64) {
    let border = widget.get(b"BS").map(|raw| doc.resolve(raw));
    let border = border.as_deref().and_then(Object::as_dict);
    let width = border.and_then(|dict| dict.get(b"W")).and_then(|raw| doc.resolve(raw).as_f64()).unwrap_or(1.0).max(0.0);
    let depth = if matches!(border.and_then(|dict| dict.name(b"S")), Some(b"B" | b"I")) { 2.0 } else { 1.0 };
    (width, width * depth)
}

/// Comb fields stop drawing their cells past this many; they would be a solid block anyway.
const MAX_COMB_DIVIDERS: usize = 500;

/// The lines between comb cells. Each ends inside the widget's border.
fn comb_dividers(doc: &Document, widget: &Dict, w: f64, h: f64, cells: usize) -> String {
    use std::fmt::Write;

    if !(2..=MAX_COMB_DIVIDERS).contains(&cells) {
        return String::new();
    }
    let Some(mark) = widget.get(b"MK").map(|raw| doc.resolve(raw)) else { return String::new() };
    let (stroke, inset) = border_geometry(doc, widget);
    if stroke <= 0.0 || !inset.is_finite() {
        return String::new();
    }
    let Some(color) = color_array(doc, mark.as_dict(), b"BC") else { return String::new() };
    let step = w / cells as f64;
    let bottom = n(inset);
    let top = n(h - inset);
    let mut output = format!("{}\n{} w\n", stroke_op(&color), n(stroke));
    for i in 1..cells {
        let x = n(step * i as f64);
        let _ = writeln!(output, "{x} {bottom} m {x} {top} l");
    }
    output.push_str("S\n");
    output
}

/// Where a list box draws its options: one row per option from the top, starting with option
/// `top` (`/TI`, §12.7.4.4). The appearance Baya PDF writes and the viewer's in-place list share
/// it, so a click picks the option drawn under the pointer (#1524).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListRows {
    /// The first option shown (`/TI`).
    pub top: usize,
    /// From the widget's top edge to the first row, in points.
    pub inset: f64,
    /// The height of one row, in points.
    pub row: f64,
    /// The text size, in points.
    pub size: f64,
}

impl ListRows {
    /// How many whole rows fit in a list box `height` points tall (at least one).
    pub fn visible(&self, height: f64) -> usize {
        if height.is_finite() && self.row > 0.0 {
            let whole = ((height - self.inset) / self.row).floor();
            (whole.clamp(1.0, 10_000.0) as usize).max(1)
        } else {
            1
        }
    }

    /// The option at `y` points below the widget's top edge when the list starts at option `top`,
    /// or `None` above the first row. The caller checks it against the number of options.
    pub fn option_at(&self, start: usize, y: f64) -> Option<usize> {
        if !y.is_finite() || self.row <= 0.0 || self.row.is_nan() || y < self.inset {
            return None;
        }
        let relative = (y - self.inset) / self.row;
        (relative < 1.0e6).then_some(start.saturating_add(relative as usize))
    }

    /// The top index that shows as many of the `selected` option indices as fit in `visible`
    /// rows, staying at `current` when they are all shown already, among `count` options.
    pub fn top_showing(current: usize, selected: &[usize], visible: usize, count: usize) -> usize {
        let window = visible.max(1);
        let last_start = count.saturating_sub(window);
        let Some((&start, rest)) = selected.split_first() else { return current.min(last_start) };
        let (first, last) = rest.iter().fold((start, start), |(first, last), &index| (first.min(index), last.max(index)));
        if first < current || last - first >= window {
            return first.min(last_start);
        }
        current.max(last.saturating_add(1).saturating_sub(window)).min(last_start)
    }
}

/// `/TI` of a list box: on the widget, else on the field.
fn top_index(doc: &Document, widget: &Dict, field: Option<&Dict>) -> usize {
    let raw = [Some(widget), field].into_iter().flatten().find_map(|dict| {
        let value = dict.get(b"TI")?;
        let resolved = value.as_ref().map(|_| doc.resolve(value));
        resolved.as_deref().unwrap_or(value).as_int()
    });
    raw.and_then(|value| usize::try_from(value).ok()).unwrap_or_default()
}

/// The rows of a list box whose field's `/DA` is `f_da`, in widget `wd`.
pub(crate) fn list_rows_of(doc: &Document, field_da: &str, field: Option<&Dict>, widget: &Dict) -> ListRows {
    let appearance = widget_da(doc, widget, field_da);
    let size = if appearance.size > 0.0 { appearance.size } else { 12.0 };
    let inset = border_width(doc, widget) + 2.0;
    ListRows { top: top_index(doc, widget, field), inset, row: size * 1.15, size }
}

/// The rows of list box `f` as drawn in widget `w`.
pub fn list_rows(doc: &Document, field: &Field, widget: &Widget) -> ListRows {
    let annotation = doc.get(widget.obj);
    let empty = Dict::new();
    let owner = doc.get(field.obj);
    list_rows_of(doc, &field.da, owner.as_dict(), annotation.as_dict().unwrap_or(&empty))
}

/// The appearance of a text or choice field's widget showing `values`. Latin, Greek and Cyrillic
/// characters that neither its font nor Helvetica holds are drawn from the bundled Inter face
/// (Type 3 glyphs beside its font); characters no font here holds come out as `?`, and
/// [`field_appearance_drawn`] says which.
pub fn field_appearance(doc: &Document, f: &Field, w: &Widget, values: &[String]) -> Stream {
    field_appearance_as(doc, f, w, values, true)
}

/// [`field_appearance`], where `format` false means `values` are already what to show (a
/// custom Format script ran).
pub fn field_appearance_as(doc: &Document, f: &Field, w: &Widget, values: &[String], format: bool) -> Stream {
    field_appearance_drawn(doc, f, w, values, format).0
}

/// [`field_appearance_as`] with the first character it drew as `?` because no font it draws with
/// holds it: the form's font is a simple (WinAnsi) font, or Helvetica stands in for one Baya PDF
/// can't write with (an embedded subset, `Identity-H`), and the character is not one the bundled
/// Inter face draws either (CJK, emoji, Thai without a Thai face); or a UCS-2 CMap meets a
/// character beyond U+FFFF. Greek such as "Γειά σου" is drawn, not reported (#6822).
pub fn field_appearance_drawn(doc: &Document, f: &Field, w: &Widget, values: &[String], format: bool) -> (Stream, Option<char>) {
    let (stream, unencodable, _) = field_appearance_fit(doc, f, w, values, format);
    (stream, unencodable)
}

/// A text value that its box cuts off at the field's font size (#4018).
#[derive(Clone, Debug, PartialEq)]
pub enum Overflow {
    /// One line `width` points wide, with `room` for it, at `size` points.
    Wide { width: f64, room: f64, size: f64 },
    /// `lines` wrapped lines, of which the box shows `room`, at `size` points.
    Tall { lines: usize, room: usize, size: f64 },
    /// One line `height` points high (ascent to descent), with `room` for it, at `size` points.
    High { height: f64, room: f64, size: f64 },
}

impl std::fmt::Display for Overflow {
    fn fmt(&self, writer: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (measurement, dimension, room, size) = match self {
            Self::Wide { width, room, size } => (width, "wide", room, size),
            Self::High { height, room, size } => (height, "high", room, size),
            Self::Tall { lines, room, size } => {
                return write!(writer, "the value does not fit: {lines} lines at {} pt, room for {room}", fmt(*size));
            }
        };
        write!(writer, "the value does not fit: {} pt {dimension} at {} pt, room for {} pt", fmt(*measurement), fmt(*size), fmt(*room))
    }
}

/// Whether the text field's value, drawn in widget `w`, is cut off by its box.
pub fn value_overflow(doc: &Document, f: &Field, w: &Widget) -> Option<Overflow> {
    if f.kind != FieldKind::Text {
        return None;
    }
    field_appearance_fit(doc, f, w, &f.value, true).2
}

/// Whether `text` draws in widget `wd` of `f` with no `?`, as [`field_appearance_fit`] picks: in
/// the field's `/DR` font when that holds it, or else in that font or the Helvetica (WinAnsi)
/// stand-in with the bundled Inter face drawing the Latin, Greek and Cyrillic they lack.
fn draws(doc: &Document, field: &Field, widget: &Dict, text: &str) -> bool {
    let appearance = widget_da(doc, widget, &field.da);
    let requested = dr_font(doc, &appearance.font).map(|(_, font)| font);
    match requested {
        Some(font) if font.can_encode(text) => font.first_unencodable(text).is_none(),
        other => {
            let ordinary = text.chars().filter(|&ch| !shaped_text::latin_fallback(ch)).collect::<String>();
            let font = other.filter(|font| font.can_encode(&ordinary)).unwrap_or(FontText::WinAnsi);
            font.first_unencodable(&ordinary).is_none()
        }
    }
}

fn widget_da(doc: &Document, widget: &Dict, fallback: &str) -> Da {
    let local = widget.get(b"DA").and_then(|value| doc.resolve(value).as_string().map(|text| text.to_text()));
    parse_da(local.as_deref().unwrap_or(fallback))
}

/// Why text field `f` can't take `text`: it has Thai that a widget's font can't hold and this
/// build can't draw (it has no Thai face, or the face lacks a character), which would come out
/// as `?`. `None` for text it can draw, and for a password field, which shows `*`.
pub(crate) fn thai_refusal(doc: &Document, field: &Field, text: &str) -> Option<String> {
    if field.has(flags::PASSWORD) || !text.chars().any(shaped_text::is_thai) {
        return None;
    }
    let empty = Dict::new();
    for widget in &field.widgets {
        let object = doc.get(widget.obj);
        let appearance = widget_da(doc, object.as_dict().unwrap_or(&empty), &field.da);
        let supported = dr_font(doc, &appearance.font)
            .filter(|(_, font)| matches!(font, FontText::Simple(_)))
            .is_some_and(|(_, font)| text.split(['\n', '\r']).all(|line| font.can_encode(line)));
        if !supported {
            return shaped_text::thai_refusal(text);
        }
    }
    None
}

/// The font chosen for the widget, with fallback runs for characters it cannot encode.
struct DrawingFont {
    name: String,
    object: Object,
    encoding: FontText,
    thai: bool,
    latin: bool,
}

impl DrawingFont {
    fn for_widget(doc: &Document, field: &Field, name: &str, text: &str) -> Self {
        let can_use = |encoding: &FontText, text: &str, latin_fallback: bool| {
            let holds = |line: &str| {
                if latin_fallback {
                    let rest: String = line.chars().filter(|c| !shaped_text::latin_fallback(*c)).collect();
                    encoding.can_encode(&rest)
                } else {
                    encoding.can_encode(line)
                }
            };
            match field.kind {
                FieldKind::List => field.options.iter().all(|(_, label)| holds(label)),
                FieldKind::Text if field.has(flags::MULTILINE) => text.split(['\n', '\r']).all(holds),
                _ => holds(text),
            }
        };
        let primary = dr_font(doc, name);
        let thai = matches!(field.kind, FieldKind::Text | FieldKind::Combo)
            && !field.is_comb()
            && text.chars().any(shaped_text::is_thai)
            && !primary.as_ref().is_some_and(|(_, encoding)| matches!(encoding, FontText::Simple(_)) && can_use(encoding, text, false))
            && shaped_text::thai_refusal(text).is_none();
        let unshaped;
        let fallback_input = if thai {
            unshaped = text.chars().filter(|&c| !shaped_text::is_thai(c)).collect::<String>();
            &unshaped
        } else {
            text
        };
        let latin = !primary.as_ref().is_some_and(|(_, encoding)| can_use(encoding, fallback_input, false));
        let (name, object, encoding) = match primary.filter(|(_, encoding)| can_use(encoding, fallback_input, latin)) {
            Some((object, encoding)) => (name.to_owned(), object, encoding),
            None => ("Helv".to_owned(), helvetica(), FontText::WinAnsi),
        };
        Self { name, object, encoding, thai, latin }
    }

    fn width(&self, text: &str, size: f64) -> f64 {
        if self.thai || self.latin {
            shaped_text::fallback_width(text, size, self.thai, self.latin, |text, size| self.encoding.width(text, size))
        } else {
            self.encoding.width(text, size)
        }
    }

    fn reach(&self, text: &str) -> Option<[f64; 2]> {
        if !self.thai {
            return None;
        }
        shaped_text::thai_reach(text).map(|[lo, hi]| [lo.min(-0.207), hi.max(0.718)])
    }
}

struct FieldCanvas {
    width: f64,
    height: f64,
    border: f64,
    size: f64,
    alignment: i64,
    commands: String,
    lines: Vec<(f64, f64, String)>,
    overflow: Option<Overflow>,
}

impl FieldCanvas {
    fn pad(&self) -> f64 {
        2.0 + self.border
    }

    fn inner_width(&self) -> f64 {
        (self.width - 2.0 * self.pad()).max(1.0)
    }

    fn x(&self, width: f64) -> f64 {
        match self.alignment {
            1 => self.pad() + (self.inner_width() - width) / 2.0,
            2 => self.width - self.pad() - width,
            _ => self.pad(),
        }
    }

    fn show(&mut self, x: f64, y: f64, text: &str) {
        self.lines.push((x, y, text.replace(['\n', '\r'], " ")));
    }

    fn list(&mut self, rows: ListRows, field: &Field, values: &[String]) {
        self.size = rows.size;
        let fallback;
        let selected = if values == field.value.as_slice() {
            &field.selected
        } else {
            fallback = crate::selected_options(&field.options, values, None);
            &fallback
        };
        let mut y = self.height - rows.inset;
        for (index, (_, display)) in field.options.iter().enumerate().skip(rows.top) {
            let next = y - rows.row;
            if next < 0.0 {
                break;
            }
            if selected.binary_search(&index).is_ok() {
                self.commands.push_str(&format!(
                    "0.6 0.75 0.86 rg\n{} {} {} {} re f\n",
                    n(self.border),
                    n(next),
                    n(self.width - 2.0 * self.border),
                    n(rows.row),
                ));
            }
            self.show(self.pad(), next + self.size * 0.25, display);
            y = next;
        }
    }

    fn multiline(&mut self, text: &str, font: &DrawingFont) {
        let inner_width = self.inner_width();
        let measured = |text: &str, size| font.width(text, size);
        if self.size == 0.0 {
            self.size = auto_text_size(text, inner_width, self.height - 2.0 * self.pad(), true, measured);
        }
        let lines = wrap_with(text, self.size, inner_width, measured);
        let rise = lines.first().and_then(|line| font.reach(line)).map_or(0.85, |[_, high]| high.max(0.85));
        let mut baseline = self.height - self.pad() - self.size * rise;
        let mut fit = 0;
        let mut widest: Option<f64> = None;
        for line in &lines {
            if baseline < -self.size {
                break;
            }
            let descent = font.reach(line).map_or(0.207, |[low, _]| -low);
            if baseline - descent * self.size >= self.border - 0.01 {
                fit += 1;
            }
            let width = font.width(line, self.size);
            if width > inner_width + 0.01 {
                widest = Some(widest.map_or(width, |previous| previous.max(width)));
            }
            self.show(self.x(width), baseline, line);
            baseline -= self.size * 1.15;
        }
        self.overflow = if fit < lines.len() {
            Some(Overflow::Tall { lines: lines.len(), room: fit, size: self.size })
        } else {
            widest.map(|width| Overflow::Wide { width, room: inner_width, size: self.size })
        };
    }

    fn single_line(&mut self, doc: &Document, dict: &Dict, field: &Field, text: &str, font: &DrawingFont) {
        let automatic = self.size == 0.0;
        let inner_height = self.height - 2.0 * self.pad();
        let inner_width = self.inner_width();
        let comb = field.is_comb();
        if automatic {
            self.size = if comb {
                comb_auto_text_size(inner_height)
            } else {
                auto_text_size(text, inner_width, inner_height, false, |text, size| font.width(text, size))
            };
        }
        let reach = font.reach(text);
        if let Some([lo, hi]) = reach.filter(|_| automatic) {
            self.size = self.size.min(inner_height / (hi - lo)).max(4.0);
        }
        let (baseline, ink) = match reach {
            Some([lo, hi]) => ((self.height - (hi - lo) * self.size) / 2.0 - lo * self.size, (hi - lo) * self.size),
            None => ((self.height - 0.925 * self.size) / 2.0 + 0.207 * self.size, 0.925 * self.size),
        };
        let room = self.height - 2.0 * self.border;
        if ink > room + 0.01 {
            self.overflow = Some(Overflow::High { height: ink, room, size: self.size });
        }
        if comb {
            let cells = field.max_len.unwrap_or(1).max(1);
            let cell_width = self.width / cells as f64;
            self.commands.push_str(&comb_dividers(doc, dict, self.width, self.height, cells));
            for (index, character) in text.chars().take(cells).enumerate() {
                let text = character.encode_utf8(&mut [0; 4]).to_owned();
                let left = cell_width * index as f64 + (cell_width - font.width(&text, self.size)) / 2.0;
                self.show(left, baseline, &text);
            }
        } else {
            let displayed_width = font.width(&text.replace(['\n', '\r'], " "), self.size);
            if self.overflow.is_none() && displayed_width > inner_width + 0.01 {
                self.overflow = Some(Overflow::Wide { width: displayed_width, room: inner_width, size: self.size });
            }
            self.show(self.x(font.width(text, self.size)), baseline, text);
        }
    }
}

fn field_appearance_fit(doc: &Document, field: &Field, widget: &Widget, values: &[String], format: bool) -> (Stream, Option<char>, Option<Overflow>) {
    let object = doc.get(widget.obj);
    let empty = Dict::new();
    let dict = object.as_dict().unwrap_or(&empty);

    let formatted;
    let values = if format
        && matches!(field.kind, FieldKind::Text | FieldKind::Combo)
        && let [value] = values
        && field.actions.format != crate::af::Format::None
    {
        let text = field.actions.format_value(value);
        let date = matches!(field.actions.format, crate::af::Format::Date(_) | crate::af::Format::Time(_));
        formatted =
            [if date && !draws(doc, field, dict, &text) { field.actions.format_value_in(value, &crate::af::ENGLISH_DATE_NAMES) } else { text }];
        &formatted
    } else {
        values
    };

    let [x0, y0, x1, y1] = widget.rect;
    let place = placement(mk_rotation(doc, dict), (x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let (width, height) = (place.layout_w, place.layout_h);
    let default_appearance = dict.get(b"DA").and_then(|value| doc.resolve(value).as_string().map(|value| value.to_text()));
    let da = parse_da(default_appearance.as_deref().unwrap_or(&field.da));
    let mut text = if field.kind == FieldKind::Combo {
        let first = crate::first_by_export(&field.options);
        values
            .iter()
            .map(|value| first.get(value.as_str()).map_or(value.as_str(), |&index| field.options[index].1.as_str()))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        values.first().cloned().unwrap_or_default()
    };
    if field.has(flags::PASSWORD) {
        text = "*".repeat(text.chars().count());
    }
    let selected_font = DrawingFont::for_widget(doc, field, &da.font, &text);
    let (commands, border) = frame(doc, dict, width, height);
    let alignment = dict.get(b"Q").and_then(|value| doc.resolve(value).as_int()).unwrap_or(field.quadding);
    let mut canvas = FieldCanvas { width, height, border, size: da.size, alignment, commands, lines: Vec::new(), overflow: None };
    if field.kind == FieldKind::List {
        let object = doc.get(field.obj);
        canvas.list(list_rows_of(doc, &field.da, object.as_dict(), dict), field, values);
    } else if field.kind == FieldKind::Text && field.has(flags::MULTILINE) {
        canvas.multiline(&text, &selected_font);
    } else {
        canvas.single_line(doc, dict, field, &text, &selected_font);
    }

    let DrawingFont { name, object, encoding, thai, latin } = selected_font;
    let (body, fonts, missing) = draw_lines(canvas.lines, canvas.size, &name, object, &encoding, thai, latin);
    // Acrobat rebuilds the contents of the text block on focus. Keep the frame with it.
    let mut content = format!(
        "/Tx BMC\nq\n{}{} {} {} {} re W n\nBT\n/{name} {} Tf\n{}\n",
        canvas.commands,
        n(border),
        n(border),
        n(width - 2.0 * border),
        n(height - 2.0 * border),
        n(canvas.size),
        da.color,
    )
    .into_bytes();
    content.extend(body);
    content.extend_from_slice(b"ET\nQ\nEMC\n");
    let mut resources = Dict::new();
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    let stream = form_xobject(place, Some(resources));
    (Stream::flate(stream, &content), missing, canvas.overflow.filter(|_| !text.is_empty()))
}

/// The text operators for the `shown` lines (where each starts, and what it says) at `size`, in
/// the field's font `font_name` (`font`, written with `enc`); with `thai`, their Thai from the
/// Thai face, and with `latin`, the Latin, Greek and Cyrillic characters the standard fonts lack
/// from the bundled Inter face. Returns the font resources they use, and the first character
/// drawn as `?` because no font here holds it, for the caller to report.
fn draw_lines(
    lines: Vec<(f64, f64, String)>,
    size: f64,
    font_name: &str,
    font: Object,
    encoding: &FontText,
    thai: bool,
    latin: bool,
) -> (Vec<u8>, Dict, Option<char>) {
    let mut fonts = Dict::new();
    fonts.set(font_name.as_bytes().to_vec(), font);
    let mut commands = Vec::new();
    let mut current_font = None;
    let mut missing = None;
    let mut draw = |shaped: &ShapedFonts, x, y, pieces: &[Piece]| {
        shaped.show_line(
            &mut commands,
            pieces,
            x,
            y,
            size,
            font_name,
            |text| encoding.encode(text),
            |text| encoding.width(text, size),
            &mut current_font,
        );
        if missing.is_none() {
            missing = pieces.iter().find_map(|piece| match piece {
                Piece::Latin(text) => encoding.first_unencodable(text),
                Piece::Shaped(_) => None,
            });
        }
    };

    if thai || latin {
        let (positions, text): (Vec<_>, Vec<_>) = lines.into_iter().map(|(x, y, text)| ((x, y), text)).unzip();
        let (pieces, fonts) = shaped_text::fallback_appearance_lines(&text, thai, latin, &mut fonts);
        for ((x, y), line) in positions.into_iter().zip(pieces) {
            draw(&fonts, x, y, &line);
        }
    } else {
        let plain = ShapedFonts::default();
        for (x, y, text) in lines {
            draw(&plain, x, y, &[Piece::Latin(text)]);
        }
    }
    (commands, fonts, missing)
}

/// On/Off appearances for a check box or radio button that has none (a check mark or a dot,
/// drawn as paths, so no symbol font is needed).
/// The mark is drawn in the colour of the widget's `/DA`, else of `f_da` (the field's): the
/// Appearance tab's Text Color (#4261).
/// The streams are added to `doc` as indirect objects (streams can't be direct objects).
pub fn check_box_states(doc: &mut Document, w: &Widget, kind: FieldKind, on_name: &str, f_da: &str) -> Dict {
    let widget = doc.get(w.obj);
    let empty = Dict::new();
    let properties = widget.as_dict().unwrap_or(&empty);
    let place = widget_placement(doc, properties, w);
    let (width, height) = (place.layout_w, place.layout_h);
    let (blank, _) = frame(doc, properties, width, height);
    let mark = widget_check_mark(doc, properties, kind, f_da, width, height);

    let form = form_xobject(place, None);
    let mut checked = Vec::with_capacity(blank.len() + mark.len());
    checked.extend_from_slice(blank.as_bytes());
    checked.extend_from_slice(mark.as_bytes());
    let mut states = Dict::new();
    for (name, drawing) in [(crate::name_bytes(on_name), checked.as_slice()), (b"Off".to_vec(), blank.as_bytes())] {
        let reference = doc.add(Object::Stream(Stream::flate(form.clone(), drawing)));
        states.set(name, Object::Ref(reference));
    }
    let mut appearances = Dict::new();
    appearances.set(b"N".to_vec(), Object::Dict(states));
    appearances
}

fn widget_check_mark(doc: &Document, widget: &Dict, kind: FieldKind, field_da: &str, width: f64, height: f64) -> String {
    let da = widget_text(doc, widget, b"DA");
    let color = parse_da(da.as_deref().unwrap_or(field_da)).color;
    let style = crate::author::CheckStyle::of_widget(doc, widget, kind);
    check_mark(style, width / 2.0, height / 2.0, width.min(height), &color)
}

/// The on-state mark for `style` (#94), centred on (`cx`, `cy`) in a box whose smaller side is
/// `s`, drawn in the fill colour operation `color` (`0 g`, `0 0 1 rg`).
fn check_mark(style: crate::author::CheckStyle, cx: f64, cy: f64, s: f64, color: &str) -> String {
    use crate::author::CheckStyle;
    use std::fmt::Write;
    let mut ink = String::new();
    let place = |x, y| (cx + x, cy + y);
    match style {
        CheckStyle::Check | CheckStyle::Cross => {
            let stroke = stroke_op(color);
            let line = n((s * 0.1).max(1.0));
            let join = if style == CheckStyle::Check { " 1 j" } else { "" };
            let _ = writeln!(ink, "{stroke}\n{line} w 1 J{join}");
            if style == CheckStyle::Check {
                mark_path(&mut ink, [place(-s * 0.28, 0.0), place(-s * 0.08, -s * 0.22), place(s * 0.3, s * 0.25)]);
                ink.push_str("S\n");
            } else {
                let half = s * 0.25;
                for y in [-half, half] {
                    mark_path(&mut ink, [place(-half, y), place(half, -y)]);
                    ink.push_str("S\n");
                }
            }
        }
        CheckStyle::Square => {
            let half = s * 0.22;
            let side = n(2.0 * half);
            let _ = writeln!(ink, "{color}\n{} {} {side} {side} re f", n(cx - half), n(cy - half));
        }
        CheckStyle::Diamond | CheckStyle::Star => {
            let _ = writeln!(ink, "{color}");
            if style == CheckStyle::Diamond {
                let d = s * 0.3;
                mark_path(&mut ink, [place(0.0, d), place(d, 0.0), place(0.0, -d), place(-d, 0.0)]);
            } else {
                let radius = [s * 0.32, s * 0.32 * 0.382];
                mark_path(
                    &mut ink,
                    (0..10).map(|i| {
                        let theta = std::f64::consts::FRAC_PI_2 + i as f64 * std::f64::consts::PI / 5.0;
                        let r = radius[i % 2];
                        place(r * theta.cos(), r * theta.sin())
                    }),
                );
            }
            ink.push_str("h f\n");
        }
        CheckStyle::Circle => {
            let _ = writeln!(ink, "{color}\n{}f", circle_path(cx, cy, s * 0.25));
        }
    }
    ink
}

fn mark_path(out: &mut String, points: impl IntoIterator<Item = (f64, f64)>) {
    use std::fmt::Write;
    for (step, (x, y)) in points.into_iter().enumerate() {
        let verb = if step == 0 { 'm' } else { 'l' };
        let _ = write!(out, "{} {} {verb} ", n(x), n(y));
    }
}

/// Geometry and default appearance shared by synthesized button states.
struct ButtonCanvas {
    place: Placement,
    content: Vec<u8>,
    border: f64,
}

impl ButtonCanvas {
    fn new(doc: &Document, widget: &Widget, dict: &Dict) -> Self {
        let [left, bottom, right, top] = widget.rect;
        let place = placement(mk_rotation(doc, dict), (right - left).max(1.0), (top - bottom).max(1.0));
        let (frame, border) = frame(doc, dict, place.layout_w, place.layout_h);
        Self { place, content: frame.into_bytes(), border }
    }

    fn finish(self, fonts: Option<Dict>) -> Stream {
        let mut resources = Dict::new();
        if let Some(fonts) = fonts {
            resources.set(b"Font".to_vec(), Object::Dict(fonts));
        }
        let mut dict = Dict::new();
        dict.set(b"Type".to_vec(), Object::name("XObject"));
        dict.set(b"Subtype".to_vec(), Object::name("Form"));
        set_form_box(&mut dict, self.place);
        dict.set(b"Resources".to_vec(), Object::Dict(resources));
        Stream::flate(dict, &self.content)
    }
}

fn widget_text(doc: &Document, dict: &Dict, key: &[u8]) -> Option<String> {
    doc.resolve(dict.get(key)?).as_string().map(|text| text.to_text())
}

pub(crate) fn button_state_shown(doc: &Document, field: &Field, widget: &Widget, on: bool) -> Stream {
    let object = doc.get(widget.obj);
    let empty = Dict::new();
    let dict = object.as_dict().unwrap_or(&empty);
    let mut canvas = ButtonCanvas::new(doc, widget, dict);
    if !on {
        return canvas.finish(None);
    }
    if has_round_flag(doc, dict, ROUND_RADIO_KEY) {
        let mark = widget_check_mark(doc, dict, field.kind, &field.da, canvas.place.layout_w, canvas.place.layout_h);
        canvas.content.extend(mark.into_bytes());
        return canvas.finish(None);
    }
    let dingbats = baya_pdf_fonts::Std14::ZapfDingbats;
    let caption = dict.get(b"MK").map(|value| doc.resolve(value)).and_then(|value| widget_text(doc, value.as_dict()?, b"CA"));
    let code = caption
        .as_deref()
        .and_then(|text| text.chars().next())
        .and_then(|character| u8::try_from(u32::from(character)).ok())
        .filter(|&code| dingbats.width(code) > 0.0)
        .unwrap_or(if field.kind == FieldKind::Radio { b'l' } else { b'4' });
    let da = widget_text(doc, dict, b"DA");
    let style = parse_da(da.as_deref().unwrap_or(&field.da));
    let (width, height) = (canvas.place.layout_w, canvas.place.layout_h);
    let advance = dingbats.width(code) / 1000.0;
    let glyph_height = 0.75;
    let space = |dimension: f64| (dimension - 2.0 * canvas.border - 2.0).max(1.0);
    let chosen_size =
        if style.size > 0.0 { style.size } else { (0.8 * space(width) / advance.max(0.1)).min(0.8 * space(height) / glyph_height).clamp(1.0, 300.0) };
    let x = (width - advance * chosen_size) / 2.0;
    let y = (height - glyph_height * chosen_size) / 2.0 + 0.05 * chosen_size;
    canvas.content.extend(format!("q\nBT\n/ZaDb {} Tf\n{}\n{} {} Td\n", n(chosen_size), style.color, n(x), n(y)).bytes());
    canvas.content.extend(literal(&[code]));
    canvas.content.extend_from_slice(b" Tj\nET\nQ\n");
    let mut font = Dict::new();
    for (key, value) in [(b"Type".as_slice(), "Font"), (b"Subtype", "Type1"), (b"BaseFont", "ZapfDingbats")] {
        font.set(key.to_vec(), Object::name(value));
    }
    let mut fonts = Dict::new();
    fonts.set(b"ZaDb".to_vec(), Object::Dict(font));
    canvas.finish(Some(fonts))
}

/// Draw a push button that has no appearance. An icon follows the same layout as an authored
/// button; without one, the background, border and caption are enough.
pub(crate) fn push_button_shown(doc: &Document, field: &Field, widget: &Widget) -> Stream {
    let object = doc.get(widget.obj);
    let empty = Dict::new();
    let dict = object.as_dict().unwrap_or(&empty);
    let look = dict.get(b"MK").map(|value| doc.resolve(value));
    let look = look.as_deref().and_then(Object::as_dict).unwrap_or(&empty);
    if look.contains(b"I") {
        return crate::author::button_appearance(doc, widget, &field.da).0;
    }

    let mut canvas = ButtonCanvas::new(doc, widget, dict);
    let mut fonts = Dict::new();
    if let Some(caption) = widget_text(doc, look, b"CA").filter(|caption| !caption.is_empty())
        && !look.get(b"TP").is_some_and(|value| doc.resolve(value).as_int() == Some(1))
    {
        let style = widget_text(doc, dict, b"DA");
        let (width, height) = (canvas.place.layout_w, canvas.place.layout_h);
        let size = ((height - 4.0) * 0.6).clamp(4.0, 14.0);
        let (commands, name, font, _) = button_caption(doc, style.as_deref().unwrap_or(&field.da), &caption, width, height, size);
        canvas.content.extend(commands);
        fonts.set(name.into_bytes(), font);
    }
    canvas.finish(Some(fonts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_appearance_strings_parse() {
        assert_eq!(parse_da("/Helv 0 Tf 0 g"), Da { font: "Helv".into(), size: 0.0, color: "0 g".into() });
        assert_eq!(parse_da("0.1 0.2 0.3 rg /F1 11 Tf"), Da { font: "F1".into(), size: 11.0, color: "0.1 0.2 0.3 rg".into() });
        assert_eq!(parse_da("/Cour 9 Tf 0 0 0 1 k").color, "0 0 0 1 k");
        assert_eq!(parse_da("garbage").font, "Helv");
        assert_eq!(stroke_op("1 0 0 rg"), "1 0 0 RG");
    }

    #[test]
    fn list_rows_visibility_and_scrolling() {
        let rows = ListRows { top: 0, inset: 2.0, row: 11.5, size: 10.0 };
        assert_eq!(rows.visible(46.0), 3);
        assert_eq!(rows.option_at(0, 1.0), None);
        assert_eq!(rows.option_at(0, 5.0), Some(0));
        assert_eq!(rows.option_at(0, 15.0), Some(1));
        assert_eq!(rows.option_at(2, 5.0), Some(2));

        // When Tue (1) and Thu (3) are selected in 5 options with 3 visible rows:
        assert_eq!(ListRows::top_showing(0, &[1, 3], 3, 5), 1);
        // When staying within view:
        assert_eq!(ListRows::top_showing(1, &[1, 2], 3, 5), 1);
        // When selecting before current top:
        assert_eq!(ListRows::top_showing(2, &[0], 3, 5), 0);
        // When empty selection:
        assert_eq!(ListRows::top_showing(0, &[], 3, 5), 0);
    }

    #[test]
    fn first_unencodable_finds_the_first_character_the_simple_font_cannot_hold() {
        let doc = Document::new_empty();
        let mut f = Dict::new();
        f.set(b"Type".to_vec(), Object::name("Font"));
        f.set(b"Subtype".to_vec(), Object::name("Type1"));
        f.set(b"BaseFont".to_vec(), Object::name("Helvetica"));
        f.set(b"Encoding".to_vec(), Object::name("WinAnsiEncoding"));
        let font = FontText::Simple(Box::new(Metrics::from_dict(&doc, &f)));
        assert_eq!(font.first_unencodable("h\u{e9}llo\tw\u{e9}rld"), None);
        assert_eq!(font.first_unencodable(&"a\u{e9}".repeat(1000)), None);
        assert_eq!(font.first_unencodable("ab\u{3a9}c\u{3a8}"), Some('\u{3a9}'));
        assert_eq!(font.first_unencodable(""), None);
    }
}
