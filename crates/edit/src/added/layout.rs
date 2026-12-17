use super::types::AddedText;
use super::{Content, EditError, GlyphError, Level, ParagraphBidiInfo, ShapedScript, shape_arabic, shape_hebrew, shape_thai};

pub(super) fn norm(r: [f64; 4]) -> [f64; 4] {
    [r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3])]
}

/// The advance of `s` in the item's standard font: its glyphs' widths and the character spacing
/// after each of them, as `Tc` moves the pen (ISO 32000-2 §9.3.2).
pub(super) fn latin_width(t: &AddedText, s: &str) -> f64 {
    t.family.width(s, t.size, t.bold, t.italic) + t.char_spacing * s.chars().count() as f64
}

/// The lines of a text item after wrapping to its box width.
pub fn lines(t: &AddedText) -> Vec<String> {
    wrapped(t).into_iter().map(|(line, ..)| line).collect()
}

#[cfg(test)]
thread_local! {
    /// How often [`wrapped`] laid a text out on this thread, for the test that keeps it out of per-line loops.
    pub(crate) static WRAP_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`lines`], each with whether its paragraph runs right to left (its first strong character
/// does) and which paragraph it is in.
pub(super) fn wrapped(t: &AddedText) -> Vec<(String, bool, usize)> {
    #[cfg(test)]
    WRAP_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
    let width = (t.rect[2] - t.rect[0]).max(t.size);
    let mut result = Vec::new();
    for (paragraph, text) in t.text.split('\n').enumerate() {
        let (mut bidi, mut thai) = (false, false);
        for ch in text.chars() {
            bidi |= is_arabic(ch) || is_hebrew(ch);
            thai |= is_thai(ch);
            if bidi && thai {
                break;
            }
        }
        if thai
            && !bidi
            && let Ok(rows) = thai_lines(t, text, width)
        {
            result.extend(rows.into_iter().map(|row| (row, false, paragraph)));
            continue;
        }
        let rtl = bidi && unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl;
        let measure = |word| if bidi || thai { shaped_width(t, word, rtl) } else { latin_width(t, word) };
        let advance = measure(" ");
        let (mut start, mut end, mut used) = (None, 0, 0.0);
        let mut offset = 0;
        for word in text.split(' ') {
            let next = offset + word.len();
            let word_width = measure(word);
            if let Some(from) = start {
                let candidate = used + advance + word_width;
                if candidate > width {
                    result.push((text[from..end].to_owned(), rtl, paragraph));
                    start = (!word.is_empty()).then_some(offset);
                    used = word_width;
                } else {
                    used = candidate;
                }
            } else if !word.is_empty() {
                start = Some(offset);
                used = word_width;
            }
            end = next;
            offset = next + 1;
        }
        result.push((start.map_or_else(String::new, |from| text[from..end].to_owned()), rtl, paragraph));
    }
    result
}

/// Thai wrapping: a row ends before a word that would overflow it, the words found by the
/// dictionary ([`crate::linebreak`]) inside runs without spaces and at the spaces between them. The
/// spaces where a row ends are dropped, as in the Latin wrapper. Only a word wider than the row is
/// broken inside, at shaped cluster boundaries, which never detach a tone or vowel mark from its
/// base.
fn thai_lines(t: &AddedText, para: &str, width: f64) -> Result<Vec<String>, EditError> {
    let (pieces, _) = shaped_layout(t, para, false)?;
    let mut atoms = Vec::with_capacity(para.chars().count());
    for piece in pieces {
        if let Piece::Shaped(clusters) = piece {
            for cluster in clusters {
                atoms.push((cluster.text, cluster.advance * t.size + t.char_spacing));
            }
        } else if let Piece::Latin(latin) = piece {
            for ch in latin.chars() {
                let mut buffer = [0; 4];
                let glyph = ch.encode_utf8(&mut buffer);
                atoms.push((glyph.to_owned(), latin_width(t, glyph)));
            }
        }
    }
    Ok(wrap_words(thai_words(atoms), width))
}

/// `words` (each a list of text and advance, with the spaces that follow it) laid into rows no
/// wider than `width`: a word that doesn't fit what is left of a row starts the next one, and only
/// a word wider than a whole row is split, between its clusters.
fn wrap_words(words: Vec<Vec<(String, f64)>>, width: f64) -> Vec<String> {
    fn append_row(out: &mut Vec<String>, row: &mut String) {
        row.truncate(row.trim_end().len());
        out.push(std::mem::take(row));
    }

    let mut lines = Vec::new();
    let mut line = String::new();
    let (mut used, mut ink_on_row) = (0.0, false);
    for word in words {
        let ink_width = word.iter().filter_map(|(text, width)| (!text.chars().all(char::is_whitespace)).then_some(width)).sum::<f64>();
        if ink_on_row && used + ink_width > width {
            append_row(&mut lines, &mut line);
            (used, ink_on_row) = (0.0, false);
        }
        let split = !ink_on_row && used + ink_width > width;
        for (text, advance) in word {
            let ink = !text.chars().all(char::is_whitespace);
            if split && ink_on_row && ink && used + advance > width {
                append_row(&mut lines, &mut line);
                (used, ink_on_row) = (0.0, false);
            }
            if ink || !line.is_empty() || lines.is_empty() {
                line.push_str(&text);
                used += advance;
                ink_on_row |= ink;
            }
        }
    }
    lines.push(line);
    lines
}

/// The shaped clusters `atoms` (text and advance) grouped into words: a word starts after spaces,
/// or where [`crate::linebreak::breaks`] lets a row end inside a run without spaces, and keeps the
/// spaces that follow it. A break that falls inside a cluster is not one.
fn thai_words(atoms: Vec<(String, f64)>) -> Vec<Vec<(String, f64)>> {
    let logical: String = atoms.iter().map(|(text, _)| text.as_str()).collect();
    let mut boundaries = Vec::new();
    let mut start = 0;
    for segment in logical.split_inclusive(char::is_whitespace) {
        let run = segment.trim_end_matches(char::is_whitespace);
        if !run.is_empty() {
            boundaries.push(start);
            boundaries.extend(crate::linebreak::breaks(run).into_iter().map(|cut| start + cut));
        }
        start += segment.len();
    }
    let mut offset = 0;
    let mut result = Vec::new();
    let mut word = Vec::new();
    let mut boundaries = boundaries.into_iter().peekable();
    for atom in atoms {
        while boundaries.peek().is_some_and(|&at| at < offset) {
            boundaries.next();
        }
        if !word.is_empty() && boundaries.peek() == Some(&offset) {
            result.push(std::mem::take(&mut word));
        }
        offset += atom.0.len();
        word.push(atom);
    }
    if !word.is_empty() {
        result.push(word);
    }
    result
}

pub(super) use baya_pdf_fonts::shaped_text::{Piece, is_thai};

/// Arabic letters, marks, digits and punctuation: an item with any of them is shaped with the
/// craft-fonts Arabic face.
pub(super) fn is_arabic(c: char) -> bool {
    matches!(u32::from(c), 0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFC)
}

/// Hebrew letters, points, cantillation marks and punctuation (and the presentation forms): an
/// item with any of them is drawn with the craft-fonts Hebrew face.
pub(super) fn is_hebrew(c: char) -> bool {
    matches!(u32::from(c), 0x0591..=0x05F4 | 0xFB1D..=0xFB4F)
}

/// The first character of `t` that would be drawn as `?`: outside WinAnsiEncoding and not drawn
/// with the bundled Inter face (Greek, Cyrillic), or not drawn with the craft-fonts Arabic (#125)
/// or Hebrew (#128) face, or Arabic or Hebrew that the face can't draw (or that has no face to
/// draw it). Page-content tools refuse such text; the Add-text editor keeps it open.
pub fn first_undrawable(t: &AddedText) -> Option<char> {
    if t.font_resource.is_some() {
        return None;
    }
    let mut thai = false;
    for ch in t.text.chars().filter(|&ch| is_thai(ch)) {
        if !baya_pdf_fonts::thai_has(ch) {
            return Some(ch);
        }
        thai = true;
    }
    let mut shaped = false;
    let arabic = baya_pdf_fonts::document_arabic_font().is_some();
    let hebrew = baya_pdf_fonts::document_hebrew_font(false).is_some();
    for ch in t.text.chars() {
        if shaped_arabic(ch) && !baya_pdf_fonts::arabic_has(ch) || is_hebrew(ch) && !baya_pdf_fonts::hebrew_has(ch) {
            return Some(ch);
        }
        shaped |= is_arabic(ch) && arabic || is_hebrew(ch) && hebrew;
    }

    let face = baya_pdf_fonts::document_latin_fonts(false).into_iter().next();
    let mut known = std::collections::HashMap::new();
    let mut missing = |ch: char| {
        !baya_pdf_fonts::win_ansi_encodable(ch)
            && *known.entry(ch).or_insert_with(|| {
                let control = ch != '\n' && ch <= '\u{1f}';
                control || !face.as_ref().is_some_and(|f| baya_pdf_fonts::embedding::covers(f.bytes, ch.encode_utf8(&mut [0; 4])))
            })
    };
    if !shaped {
        return t.text.chars().filter(|&ch| ch != '\n' && !is_thai(ch)).find(|&ch| missing(ch));
    }

    let without_thai = thai.then(|| AddedText { text: t.text.chars().filter(|&ch| !is_thai(ch)).collect(), ..t.clone() });
    let measured = without_thai.as_ref().unwrap_or(t);
    for (line, rtl, _) in wrapped(measured) {
        let Ok((pieces, _)) = shaped_layout(measured, &line, rtl) else { continue };
        for piece in pieces {
            if let Piece::Latin(text) = piece
                && let Some(ch) = text.chars().find(|&ch| missing(ch))
            {
                return Some(ch);
            }
        }
    }
    None
}

/// An Arabic character the face shapes and draws (U+061C, a direction mark, is dropped).
pub(super) fn shaped_arabic(c: char) -> bool {
    is_arabic(c) && !is_bidi_control(c)
}

/// Direction marks, embeddings, overrides and isolates: they steer the order and are not drawn.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn mirrored(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        other => other,
    }
}

/// A line of a shaped-text item in drawing order (the Unicode bidirectional algorithm, UAX #9), and
/// its width at the item's size. `rtl` is its paragraph's direction.
pub(super) fn shaped_layout(t: &AddedText, line: &str, rtl: bool) -> Result<(Vec<Piece>, f64), EditError> {
    if line.is_empty() {
        return Ok((Vec::new(), 0.0));
    }

    let direction = if rtl { Level::rtl() } else { Level::ltr() };
    let bidi = ParagraphBidiInfo::new(line, Some(direction));
    let (levels, visual_order) = bidi.visual_runs(0..line.len());
    let mut pieces = Vec::new();
    let mut spans = Vec::new();
    for run in visual_order {
        let rtl = levels.get(run.start).is_some_and(Level::is_rtl);
        let Some(text) = line.get(run) else { continue };
        spans.clear();
        let mut prior = None;
        for (position, ch) in text.char_indices().filter(|(_, c)| !is_bidi_control(*c)) {
            let script = script_for(ch, rtl, prior);
            if prior != script || spans.is_empty() {
                spans.push((position, script));
            }
            prior = script;
        }
        spans.push((text.len(), None));
        let mut draw = |(start, script), (end, _)| -> Result<(), EditError> {
            let body = &text[start..end];
            let body = if body.chars().any(is_bidi_control) {
                std::borrow::Cow::Owned(body.chars().filter(|ch| !is_bidi_control(*ch)).collect::<String>())
            } else {
                std::borrow::Cow::Borrowed(body)
            };
            let piece = match script {
                Some(ShapedScript::Arabic) => Piece::Shaped(shape_arabic(&body, rtl).map_err(|e| arabic_error(e, &body))?),
                Some(ShapedScript::Hebrew) => Piece::Shaped(shape_hebrew(&body, rtl).map_err(|e| hebrew_error(e, &body))?),
                Some(ShapedScript::Thai) => Piece::Shaped(shape_thai(&body).map_err(|e| thai_error(e, &body))?),
                Some(ShapedScript::Latin) => Piece::Shaped(
                    baya_pdf_fonts::shape_latin(&body).map_err(|e| EditError::Invalid(baya_pdf_fonts::shaped_text::latin_message(e, &body)))?,
                ),
                None if rtl => Piece::Latin(body.chars().rev().map(mirrored).collect()),
                None => Piece::Latin(body.into_owned()),
            };
            pieces.push(piece);
            Ok(())
        };
        let mut ranges = spans.iter().copied().zip(spans.iter().copied().skip(1));
        if rtl {
            ranges.rev().try_for_each(|(start, end)| draw(start, end))?;
        } else {
            ranges.try_for_each(|(start, end)| draw(start, end))?;
        }
    }
    let width = baya_pdf_fonts::shaped_text::pieces_width(&pieces, t.size, t.char_spacing, |s, _| latin_width(t, s));
    Ok((pieces, width))
}

fn script_for(ch: char, rtl: bool, prev: Option<ShapedScript>) -> Option<ShapedScript> {
    if is_thai(ch) {
        return Some(ShapedScript::Thai);
    }
    let rtl_symbol = rtl && !ch.is_alphanumeric();
    if is_hebrew(ch) || (rtl_symbol && prev == Some(ShapedScript::Hebrew) && baya_pdf_fonts::hebrew_has(ch)) {
        Some(ShapedScript::Hebrew)
    } else if is_arabic(ch) || (rtl_symbol && baya_pdf_fonts::arabic_has(ch)) {
        Some(ShapedScript::Arabic)
    } else {
        None
    }
}

/// The width of `s` in a shaped-text item; the item's font's estimate if it can't be shaped (drawing
/// then reports why).
pub(crate) fn shaped_width(t: &AddedText, s: &str, rtl: bool) -> f64 {
    shaped_layout(t, s, rtl).map(|(_, w)| w).unwrap_or_else(|_| latin_width(t, s))
}

pub(super) fn arabic_error(error: GlyphError, text: &str) -> EditError {
    missing_script_glyph("Arabic", "an Arab", error, text)
}

pub(super) fn hebrew_error(error: GlyphError, text: &str) -> EditError {
    missing_script_glyph("Hebrew", "a Hebr", error, text)
}

fn missing_script_glyph(script: &str, face: &str, error: GlyphError, text: &str) -> EditError {
    let message = match error {
        GlyphError::NoFont => format!(
            "{script} text needs Baya PDF's {script} font, which this build doesn't include \
             (to build it in, set CRAFT_FONTS_DIR to a craft-fonts checkout that has {face} face)"
        ),
        GlyphError::Missing => format!("the {script} font can't show \"{text}\""),
        GlyphError::TooComplex => format!("the {script} font's glyphs for \"{text}\" are too complex"),
    };
    EditError::Invalid(message)
}

pub(super) fn thai_error(e: GlyphError, text: &str) -> EditError {
    EditError::Invalid(baya_pdf_fonts::shaped_text::thai_message(e, text))
}

/// The box a text item occupies (height from its lines).
pub fn text_rect(t: &AddedText) -> [f64; 4] {
    let r = norm(t.rect);
    let h = lines(t).len().max(1) as f64 * t.size * 1.2;
    [r[0], r[3] - h, r[2], r[3]]
}

/// How far each paste onto a page already holding the copy is offset, down and to the right, so a
/// copy doesn't hide what it was copied from (points).
pub const PASTE_STEP: f64 = 18.0;

/// Where a pasted item of box `rect` goes on a page of `size` (display space): with its top-left
/// corner at `at`, else where it was, `steps` paste steps ([`PASTE_STEP`]) down and to the right.
/// It is kept on the page; one larger than the page keeps its left and top edges on it. A page
/// or point that isn't a number leaves the box where it was.
pub fn paste_rect(rect: [f64; 4], size: [f64; 2], steps: u32, at: Option<[f64; 2]>) -> [f64; 4] {
    let [left, bottom, right, top] = norm(rect);
    let delta = PASTE_STEP * f64::from(steps);
    let anchor = at.unwrap_or([left + delta, top - delta]);
    let [width, height] = [right - left, top - bottom];
    if ![size[0], size[1], width, height, anchor[0], anchor[1]].into_iter().all(f64::is_finite) {
        return rect;
    }
    let x = anchor[0].max(0.0).min((size[0] - width).max(0.0));
    let y = anchor[1].max(height).min(size[1]);
    [x, y - height, x + width, y]
}

/// Most paste steps [`paste_place`] tries before giving up on finding a free place.
const MAX_PASTE_STEPS: u32 = 64;

/// Where Edit ▸ Paste puts `content` on a page of `size` already holding `items` (display space):
/// where it was, or as many paste steps down and to the right as it takes not to land exactly on
/// a copy of it (the original it was copied from, or an earlier paste).
pub fn paste_place<'a>(items: impl IntoIterator<Item = &'a Content>, content: &Content, size: [f64; 2]) -> [f64; 4] {
    let positions: Vec<_> = items.into_iter().filter(|item| same_content(item, content)).map(Content::rect).collect();
    let original = content.rect();
    for step in 0..MAX_PASTE_STEPS {
        let candidate = paste_rect(original, size, step, None);
        if positions.iter().all(|other| !other.iter().zip(candidate).all(|(a, b)| (a - b).abs() < 0.5)) {
            return candidate;
        }
    }
    paste_rect(original, size, MAX_PASTE_STEPS, None)
}

fn same_content(a: &Content, b: &Content) -> bool {
    match (a, b) {
        (Content::Image(a), Content::Image(b)) => a.rotation == b.rotation && a.flip_h == b.flip_h && a.flip_v == b.flip_v && a.crop == b.crop,
        (Content::Text(a), Content::Text(b)) => {
            a.text == b.text
                && a.family == b.family
                && a.bold == b.bold
                && a.italic == b.italic
                && a.size == b.size
                && a.color == b.color
                && a.ink == b.ink
                && a.align == b.align
                && a.aligns == b.aligns
                && a.char_spacing == b.char_spacing
                && a.font_resource == b.font_resource
        }
        _ => false,
    }
}

/// The widest explicit line before wrapping, measured with the PDF writing fonts.
pub fn text_width(t: &AddedText) -> f64 {
    t.text.split('\n').map(|line| shaped_width(t, line, unicode_bidi::get_base_direction(line) == unicode_bidi::Direction::Rtl)).fold(0.0, f64::max)
}

#[cfg(test)]
mod thai_wrap_tests {
    use super::{thai_words, wrap_words};

    /// One atom per character, each `advance` wide: what shaping hands over, without a Thai face.
    fn atoms(text: &str, advance: f64) -> Vec<(String, f64)> {
        text.chars().map(|c| (c.to_string(), advance)).collect()
    }

    fn texts(words: &[Vec<(String, f64)>]) -> Vec<String> {
        words.iter().map(|w| w.iter().map(|(s, _)| s.as_str()).collect()).collect()
    }

    #[test]
    fn thai_atoms_group_into_dictionary_words_with_their_spaces() {
        assert_eq!(texts(&thai_words(atoms("น้ำประปาสะอาด", 1.0))), ["น้ำ", "ประปา", "สะอาด"]);
        assert_eq!(texts(&thai_words(atoms("สวัสดี ครับ", 1.0))), ["สวัสดี ", "ครับ"]);
        // A break the dictionary finds inside one shaped cluster is not a place to end a row.
        assert_eq!(texts(&thai_words(vec![("น้ำประปา".into(), 8.0)])), ["น้ำประปา"]);
        assert!(thai_words(Vec::new()).is_empty());
    }

    #[test]
    fn words_wrap_whole_and_only_an_overlong_word_is_split() {
        let words = || vec![vec![("ab".into(), 2.0), (" ".into(), 1.0)], vec![("cd".into(), 2.0)]];
        assert_eq!(wrap_words(words(), 10.0), ["ab cd"]);
        // The space that ends a row hangs past it, and the next row doesn't begin with it.
        assert_eq!(wrap_words(words(), 3.0), ["ab", "cd"]);
        let long = vec![vec![("a".into(), 2.0), ("b".into(), 2.0), ("c".into(), 2.0)]];
        assert_eq!(wrap_words(long, 3.0), ["a", "b", "c"]);
        // Spaces that open a paragraph stay, and a word too wide for the rest of their row is split.
        let opening = vec![vec![(" ".into(), 1.0)], vec![("a".into(), 2.0), ("b".into(), 2.0)]];
        assert_eq!(wrap_words(opening, 3.0), [" a", "b"]);
        assert_eq!(wrap_words(Vec::new(), 3.0), [""]);
    }
}
