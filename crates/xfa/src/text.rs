//! Text measurement and line breaking with the standard 14 fonts that stand in for the
//! template's typefaces (no font programs are embedded in dynamic XFA forms, and none are
//! bundled here).

use crate::model::{Font, HAlign, Para, Rect, RichText, Run};
use baya_pdf_fonts::Std14;

/// The standard-14 family a typeface maps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Helvetica,
    Courier,
    Times,
}

impl Family {
    pub fn of(typeface: &str) -> Family {
        let lower = typeface.to_ascii_lowercase();
        for (family, names) in [(Self::Courier, &["courier", "mono"][..]), (Self::Times, &["times", "georgia", "garamond", "minion"][..])] {
            if names.iter().any(|name| lower.contains(name)) {
                return family;
            }
        }
        if lower.contains("serif") && !lower.contains("sans") { Self::Times } else { Self::Helvetica }
    }

    fn face(self, bold: bool, italic: bool) -> (Std14, &'static str) {
        use Std14::*;
        const FACES: [[(Std14, &str); 4]; 3] = [
            [(Helvetica, "Helv"), (HelveticaBold, "HeBo"), (HelveticaOblique, "HeOb"), (HelveticaBoldOblique, "HeBO")],
            [(Courier, "Cour"), (CourierBold, "CoBo"), (CourierOblique, "CoOb"), (CourierBoldOblique, "CoBO")],
            [(TimesRoman, "TiRo"), (TimesBold, "TiBo"), (TimesItalic, "TiIt"), (TimesBoldItalic, "TiBI")],
        ];
        let index = usize::from(bold) + 2 * usize::from(italic);
        FACES[self as usize][index]
    }

    /// The standard-14 font this family draws in, as `bold` and `italic` ask.
    pub fn std14(self, bold: bool, italic: bool) -> Std14 {
        self.face(bold, italic).0
    }

    /// The PDF base font name for a face.
    pub fn base_font(self, bold: bool, italic: bool) -> &'static str {
        self.std14(bold, italic).base_font()
    }

    /// The resource name used in content streams and `/DA` strings (Acrobat's conventions).
    pub fn resource_name(self, bold: bool, italic: bool) -> &'static str {
        self.face(bold, italic).1
    }
}

/// A resolved face: family, weight, posture, size and colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub size: f64,
    pub color: [f64; 3],
    pub underline: bool,
    /// Horizontal scale of the glyphs (`fontHorizontalScale`), as a fraction: widths are
    /// measured at it and the text is written with `Tz`.
    pub h_scale: f64,
}

impl Face {
    fn drawable(mut self) -> Self {
        self.size = self.size.clamp(1., 300.);
        self.h_scale = self.h_scale.clamp(0.01, 10.);
        self
    }

    /// The face a resolved font is drawn in: the standard-14 family its typeface maps to,
    /// with its size and horizontal scale clamped to a drawable range.
    pub fn of(font: &Font) -> Face {
        let Font { typeface, size, bold, italic, underline, color, h_scale } = font;
        Face { family: Family::of(typeface), size: *size, bold: *bold, italic: *italic, underline: *underline, color: color.0, h_scale: *h_scale }
            .drawable()
    }

    /// This face with what a rich-text run sets in place of its own: weight, posture,
    /// underline, size and horizontal scale. The family and color stay.
    pub fn with_run(&self, run: &Run) -> Face {
        let mut face = self.clone();
        for (slot, override_) in [(&mut face.bold, run.bold), (&mut face.italic, run.italic), (&mut face.underline, run.underline)] {
            if let Some(value) = override_ {
                *slot = value;
            }
        }
        if let Some(value) = run.size {
            face.size = value;
        }
        if let Some(value) = run.h_scale {
            face.h_scale = value;
        }
        face.drawable()
    }

    /// This face as designed, without a horizontal scale: field text is drawn by the forms
    /// layer, whose appearances have none, so it is measured that way too.
    pub fn unscaled(self) -> Face {
        Face { h_scale: 1.0, ..self }
    }

    /// The resource name of this face's standard font, as content streams and `/DA` strings
    /// refer to it.
    pub fn resource_name(&self) -> &'static str {
        self.family.resource_name(self.bold, self.italic)
    }

    /// Advance of `s` at this face's size: the standard-14 font it is drawn in, at that font's
    /// own widths (ISO 32000-2 Annex D) and encoded as it is written, then the horizontal scale.
    pub fn width(&self, s: &str) -> f64 {
        #[cfg(test)]
        MEASURED.with(|m| m.set(m.get().saturating_add(s.len() as u64)));
        self.family.std14(self.bold, self.italic).text_width(s, self.size) * self.h_scale
    }
}

// Bytes of text measured on this thread, for tests that bound layout work.
#[cfg(test)]
thread_local! {
    pub(crate) static MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Default line height: XFA's font leading for the standard faces.
pub fn line_height(size: f64) -> f64 {
    size * 1.15
}

/// One positioned piece of text, ready to emit.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub x: f64,
    /// Baseline, top-left based (y grows downwards).
    pub baseline: f64,
    pub text: String,
    pub face: Face,
    /// Where the text links to (its run's `<a href>`), as the template writes it, shared with the
    /// link's other spans.
    pub link: Option<std::sync::Arc<str>>,
}

/// A laid-out block of text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub spans: Vec<Span>,
    /// Height used, from the top of the box.
    pub height: f64,
}

#[derive(Clone, Debug)]
struct Word {
    text: String,
    face: Face,
    width: f64,
    /// The link of the run the word came from, shared, not copied, so a long link over many
    /// words costs one address.
    link: Option<std::sync::Arc<str>>,
}

/// The width of `w` without the spaces it ends with: what it takes at the end of a line, where
/// a space is never drawn.
fn ink_width(w: &Word) -> f64 {
    let ink = w.text.trim_end_matches(' ');
    if ink.len() == w.text.len() { w.width } else { w.face.width(ink) }
}

/// Most bytes of embedded field values one text block shows, as much as a text of its own
/// holds: a value embedded over and over is expanded only so far.
pub(crate) const MAX_EMBEDDED: usize = 1 << 20;

/// The longest prefix which fits a byte budget.
pub fn prefix(s: &str, max: usize) -> &str {
    &s[..s.floor_char_boundary(max)]
}

fn normalized(ch: char) -> Option<char> {
    Some(match ch {
        '\r' | '\n' | '\t' | '\u{2028}' | '\u{2029}' | '\u{2009}' | '\u{202F}' | '\u{3000}' => ' ',
        '\u{00AD}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' => return None,
        '\u{2010}'..='\u{2013}' => '-',
        '\u{2018}' | '\u{2019}' => '\'',
        _ => ch,
    })
}

struct Resolver<'a> {
    base: &'a Face,
    embed: &'a dyn Fn(&str, usize) -> String,
    left: usize,
}

impl Resolver<'_> {
    fn words(&mut self, runs: &[Run]) -> Vec<Word> {
        let mut result = Vec::new();
        for run in runs {
            let face = self.base.with_run(run);
            let mut emit = |piece: &str| {
                let width = face.width(piece);
                result.push(Word { text: piece.to_owned(), face: face.clone(), width, link: run.link.clone() });
            };
            if let Some(id) = &run.embed {
                if self.left == 0 {
                    continue;
                }
                let value = (self.embed)(id, self.left);
                let shown = prefix(&value, self.left);
                self.left -= shown.len();
                shown.split_inclusive(' ').for_each(&mut emit);
            } else {
                let mut token = String::new();
                for ch in run.text.chars().filter_map(normalized) {
                    token.push(ch);
                    if ch == ' ' {
                        emit(&token);
                        token.clear();
                    }
                }
                if !token.is_empty() {
                    emit(&token);
                }
            }
        }
        result
    }
}

struct Line {
    words: Vec<Word>,
    advance: f64,
    ink_end: f64,
    size: f64,
    indent: f64,
}

impl Line {
    fn new(size: f64, indent: f64) -> Self {
        Self { words: Vec::new(), advance: 0.0, ink_end: 0.0, size, indent }
    }
    fn push(&mut self, word: Word, ink: f64) {
        if !word.text.trim_end_matches(' ').is_empty() {
            self.ink_end = self.advance + ink;
        }
        self.advance += word.width;
        self.size = self.size.max(word.face.size);
        self.words.push(word);
    }
}

fn flow(
    rich: &RichText,
    width: f64,
    para: &Para,
    base: &Face,
    embed: &dyn Fn(&str, usize) -> String,
    mut consume: impl FnMut(Line, f64, f64, HAlign, f64, f64),
) -> f64 {
    let mut resolver = Resolver { base, embed, left: MAX_EMBEDDED };
    let paragraphs = rich.paragraphs.iter().map(|p| resolver.words(&p.runs)).collect::<Vec<_>>();
    let hanging = if para.text_indent < 0.0 {
        let widest = paragraphs.iter().flatten().map(widest_glyph).fold(1.0, f64::max);
        (-para.text_indent).min((width - para.margin_right - widest).max(0.0))
    } else {
        0.0
    };
    let (margin, first) = indents(para, hanging);
    let room = (width - margin - para.margin_right).max(1.0);
    let mut height = 0.0;
    for (index, words) in paragraphs.into_iter().enumerate() {
        let mut line = Line::new(base.size, first);
        let align = rich.paragraphs[index].h_align.unwrap_or(para.h_align);
        let mut finish = |line: &mut Line| {
            let current = std::mem::replace(line, Line::new(base.size, 0.0));
            let leading = para.line_height.unwrap_or_else(|| line_height(current.size));
            consume(current, margin, room, align, height, leading);
            height += leading;
        };
        for word in words {
            let ink = ink_width(&word);
            let blank = word.text.trim_end_matches(' ').is_empty();
            if !blank && !line.words.is_empty() && line.advance + ink > room - line.indent {
                finish(&mut line);
            }
            if !line.words.is_empty() || ink <= room - line.indent {
                line.push(word, ink);
                continue;
            }
            let mut start = 0;
            let mut advance = 0.0;
            let mut buffer = [0; 4];
            let piece = |s: &str, advance| Word { text: s.to_string(), face: word.face.clone(), width: advance, link: word.link.clone() };
            for (offset, ch) in word.text.char_indices() {
                let next = word.face.width(ch.encode_utf8(&mut buffer));
                if offset > start && advance + next > room - line.indent {
                    let part = piece(&word.text[start..offset], advance);
                    let ink = ink_width(&part);
                    line.push(part, ink);
                    finish(&mut line);
                    start = offset;
                    advance = 0.0;
                }
                advance += next;
            }
            if start < word.text.len() {
                let part = piece(&word.text[start..], advance);
                let ink = ink_width(&part);
                line.push(part, ink);
            }
        }
        if !line.words.is_empty() || index + 1 < rich.paragraphs.len() {
            finish(&mut line);
        }
    }
    height + (para.space_above + para.space_below) * rich.paragraphs.len() as f64
}

/// Place text in page coordinates, coalescing adjacent words that share their typography and link.
pub fn layout(rich: &RichText, rect: Rect, para: &Para, base: &Face, embed: &dyn Fn(&str, usize) -> String) -> Block {
    let mut spans = Vec::new();
    let height = flow(rich, rect.w, para, base, embed, |line, margin, room, align, top, leading| {
        let slack = (room - line.indent - line.ink_end).max(0.0);
        let mut x = rect.x
            + margin
            + line.indent
            + match align {
                HAlign::Center => slack / 2.0,
                HAlign::Right => slack,
                _ => 0.0,
            };
        let baseline = rect.y + para.space_above + top + leading - (leading - 0.8 * line.size).max(0.0) * 0.5 - 0.08 * line.size;
        let mut previous: Option<&mut Span> = None;
        for word in line.words {
            let w = word.width;
            match previous.as_mut() {
                Some(last) if last.face == word.face && last.link == word.link => last.text.push_str(&word.text),
                _ => {
                    spans.push(Span { x, baseline, text: word.text, face: word.face, link: word.link });
                    previous = spans.last_mut();
                }
            }
            x += w;
        }
    });
    let free = (rect.h - height).max(0.0);
    let shift = match para.v_align {
        crate::model::VAlign::Top => 0.0,
        crate::model::VAlign::Middle => free / 2.0,
        crate::model::VAlign::Bottom => free,
    };
    if shift != 0.0 {
        for span in &mut spans {
            span.baseline += shift;
        }
    }
    Block { spans, height }
}

pub fn natural_width(rich: &RichText, para: &Para, base: &Face, embed: &dyn Fn(&str, usize) -> String) -> f64 {
    let (margin, indent) = indents(para, -para.text_indent);
    let mut resolver = Resolver { base, embed, left: MAX_EMBEDDED };
    let widest = rich.paragraphs.iter().fold(0.0_f64, |w, p| w.max(resolver.words(&p.runs).into_iter().map(|word| word.width).sum()));
    (widest + margin + indent + para.margin_right).max(0.0)
}

fn widest_glyph(word: &Word) -> f64 {
    let mut utf8 = [0; 4];
    word.text.chars().filter(|&c| c != ' ').fold(0.0_f64, |w, c| w.max(word.face.width(c.encode_utf8(&mut utf8))))
}

fn indents(para: &Para, hang: f64) -> (f64, f64) {
    let left = if para.text_indent < 0.0 { para.margin_left.max(hang) } else { para.margin_left };
    let first = if para.text_indent < 0.0 { para.text_indent.max(-left) } else { para.text_indent.max(0.0) };
    (left, first)
}

pub fn measure_height(rich: &RichText, width: f64, para: &Para, base: &Face, embed: &dyn Fn(&str, usize) -> String) -> f64 {
    flow(rich, width.max(1.0), para, base, embed, |_, _, _, _, _, _| {})
}

/// Plain text as rich text (paragraphs split on line breaks; a carriage return and line feed
/// together are one break, as form data often holds them).
pub fn plain(text: &str) -> RichText {
    let mut paragraphs = Vec::new();
    let mut rest = text;
    let mut push = |line: &str| paragraphs.push(crate::model::Paragraph { runs: vec![Run { text: line.into(), ..Run::default() }], h_align: None });
    while let Some((pos, ch)) = rest.char_indices().find(|(_, c)| matches!(c, '\r' | '\n' | '\u{2028}' | '\u{2029}')) {
        push(&rest[..pos]);
        rest = &rest[pos + ch.len_utf8()..];
        if ch == '\r' {
            rest = rest.strip_prefix('\n').unwrap_or(rest);
        }
    }
    push(rest);
    RichText { paragraphs }
}
