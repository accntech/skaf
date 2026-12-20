use std::io::Write;

use super::layout::{
    Piece, arabic_error, hebrew_error, is_arabic, is_hebrew, is_thai, latin_width, norm, shaped_layout, text_rect, thai_error, wrapped,
};
use super::types::{AddedText, Align, Family, Ink};
use super::{
    Content, Dict, Document, EditError, GlyphError, GlyphOutline, Object, PdfString, ShapedScript, align_code, literal, matrix_number, n,
    shaped_glyph, win_ansi,
};
use skaf_fonts::shaped_text::{self, ShapedFonts};

fn standard_font(t: &AddedText) -> Dict {
    let mut font = crate::place::standard_font(t.family.base_font(t.bold, t.italic));
    if t.family == Family::Courier && t.text.is_ascii() {
        font.remove(b"Encoding");
    }
    font
}

fn font_name(doc: &Document, t: &AddedText, taken: &Dict) -> String {
    let family = t.family.base_font(t.bold, t.italic);
    let stem = "PCF".chars().chain(family.chars().filter(|&ch| ch != '-')).collect::<String>();
    let written = standard_font(t);
    let vacant_or_same = |name: &str| {
        taken.get(name.as_bytes()).is_none_or(|object| {
            doc.resolve(object)
                .as_dict()
                .is_some_and(|dict| dict.len() == written.len() && written.iter().all(|(key, entry)| dict.get(key) == Some(entry)))
        })
    };
    if vacant_or_same(&stem) {
        return stem;
    }
    (1..=taken.len().saturating_add(1)).map(|suffix| format!("{stem}{suffix}")).find(|name| vacant_or_same(name)).unwrap_or(stem)
}

#[cfg(test)]
pub(super) use skaf_fonts::shaped_text::GLYPHS_PER_FONT;

/// A line of a shaped-text item after layout: its text, whether its paragraph runs right to left,
/// its paragraph, its pieces in drawing order and its width at the item's size.
pub(super) type LaidLine = (String, bool, usize, Vec<Piece>, f64);

/// Where line `i` (`w` wide unstretched, with `spaces` spaces) starts in the box `r`, and its word
/// spacing. `paragraphs` holds each line's paragraph: a line takes its paragraph's alignment, and
/// every line of a justified paragraph but its last is stretched to the box's width.
fn placed(t: &AddedText, rect: [f64; 4], paragraphs: &[usize], i: usize, width: f64, spaces: usize, rtl: bool) -> (f64, f64) {
    let [left, _, right, _] = rect;
    let paragraph = paragraphs.get(i).copied().unwrap_or_default();
    let remaining = (right - left) - width;
    let justify = |spaces: usize| remaining.max(0.0) / spaces as f64;
    match t.paragraph_align(paragraph) {
        Align::Left => (left, 0.0),
        Align::Center => (left + remaining / 2.0, 0.0),
        Align::Right => (right - width, 0.0),
        Align::Justify => {
            let same_paragraph = paragraphs.get(i + 1) == Some(&paragraph);
            let spacing = if same_paragraph && spaces != 0 { justify(spaces) } else { 0.0 };
            let start = if rtl { right - width - spacing * spaces as f64 } else { left };
            (start, spacing)
        }
    }
}

/// Draw a text item that has Arabic, Hebrew or Thai in it. Each line is laid out in display order; their glyphs
/// come from Type 3 fonts drawn from the craft-fonts face's outlines (no font file is embedded),
/// with a ToUnicode map for copy and search. Other text uses the item's standard font.
fn draw_shaped(doc: &mut Document, t: &AddedText, taken: &Dict, fonts: &mut Dict, out: &mut Vec<u8>) -> Result<[f64; 4], EditError> {
    let laid = wrapped(t)
        .into_iter()
        .map(|(line, rtl, paragraph)| shaped_layout(t, &line, rtl).map(|(pieces, w)| (line, rtl, paragraph, pieces, w)))
        .collect::<Result<Vec<_>, _>>()?;
    draw_laid_shaped(doc, t, &laid, taken, fonts, out, shaped_glyph)?;
    Ok(drawn_rect(t, laid.len()))
}

/// [`draw_shaped`] for lines that are already laid out. `outline` is the source of glyph outlines
/// for a script's face (the craft-fonts faces, or a stand-in in tests).
pub(super) fn draw_laid_shaped(
    doc: &mut Document,
    t: &AddedText,
    laid: &[LaidLine],
    taken: &Dict,
    fonts: &mut Dict,
    out: &mut Vec<u8>,
    outline: impl Fn(ShapedScript, u32) -> Result<GlyphOutline, GlyphError>,
) -> Result<(), EditError> {
    let r = drawn_rect(t, laid.len());
    let latin = font_name(doc, t, taken);
    let shaped =
        ShapedFonts::new(shaped_text::clusters(laid.iter().map(|(_, _, _, pieces, _)| pieces.as_slice())), outline, taken, fonts, "PCAr", &mut |o| {
            Object::Ref(doc.add(o))
        })
        .map_err(|(e, c)| match c.script {
            ShapedScript::Arabic => arabic_error(e, &c.text),
            ShapedScript::Hebrew => hebrew_error(e, &c.text),
            ShapedScript::Thai => thai_error(e, &c.text),
            ShapedScript::Latin => EditError::Invalid(skaf_fonts::shaped_text::latin_message(e, &c.text)),
        })?;
    // A run the shaped layout leaves as a `Piece::Latin` but that WinAnsi cannot encode (Greek or
    // Cyrillic) is drawn with the bundled Inter face, embedded, so it is not silently lost to
    // WinAnsi `?`. The face is added only when a run needs it, so pure Hebrew stays as before.
    let needs = laid.iter().any(|(_, _, _, pieces, _)| pieces.iter().any(|p| matches!(p, Piece::Latin(s) if piece_needs_inter_face(s))));
    let inter = if needs { inter_resources(doc, t, taken, fonts)? } else { None };
    let _ = writeln!(out, "BT {}", t.fill_op());
    write_char_spacing(out, t.char_spacing);
    let paragraphs: Vec<usize> = laid.iter().map(|(_, _, p, ..)| *p).collect();
    for (i, (line, rtl, _, pieces, w)) in laid.iter().enumerate() {
        // Shaped glyphs are painted in visual order. Keep the original line's typing order
        // explicitly, including marks, ligatures, digits and mixed-script punctuation.
        actual_text(out, line);
        let spaces = line.matches(' ').count();
        let (x, tw) = placed(t, r, &paragraphs, i, *w, spaces, *rtl);
        let y = r[3] - (i as f64 * 1.2 + 0.95) * t.size;
        let mut pen = x;
        let mut current = None;
        for piece in pieces {
            match piece {
                Piece::Latin(s) => {
                    // A run WinAnsi cannot encode (Greek or Cyrillic) is drawn with the bundled Inter
                    // face; every other run stays on the standard font as before.
                    let inter_pick = inter.as_ref().filter(|_| piece_needs_inter_face(s));
                    // The face has no soft hyphen: draw it as a hyphen, as `draw_inter_face` does.
                    let encoded = inter_pick.as_ref().and_then(|(_, m)| encode_face(m, s, true));
                    if let (Some((name, metrics)), Some(encoded)) = (inter_pick, encoded) {
                        out.extend(format!("/{name} {} Tf {} Tw 1 0 0 1 {} {} Tm <", n(t.size), n(tw), n(pen), n(y)).bytes());
                        let glyph_w = encoded_width(metrics, &encoded, t.size);
                        write_hex(out, encoded);
                        out.extend_from_slice(b"> Tj\n");
                        pen += glyph_w + t.char_spacing * s.chars().count() as f64 + tw * s.matches(' ').count() as f64;
                        current = None;
                    } else {
                        out.extend(format!("/{latin} {} Tf {} Tw 1 0 0 1 {} {} Tm ", n(t.size), n(tw), n(pen), n(y)).bytes());
                        out.extend(literal(&win_ansi(s)));
                        out.extend_from_slice(b" Tj\n");
                        current = None;
                        pen += latin_width(t, s) + tw * s.matches(' ').count() as f64;
                    }
                }
                Piece::Shaped(clusters) => pen = shaped.show(out, clusters, pen, y, t.size, t.char_spacing, tw, &mut current),
            }
        }
        out.extend_from_slice(b"EMC\n");
    }
    out.extend_from_slice(b"ET\n");
    Ok(())
}

/// Wrap each paragraph using advances from the face that will actually draw it.
fn wrap_measured(t: &AddedText, mut measure: impl FnMut(&str) -> Result<f64, EditError>) -> Result<Vec<(String, usize)>, EditError> {
    let maximum = (t.rect[2] - t.rect[0]).abs().max(t.size);
    let space = if t.text.contains(' ') { measure(" ")? } else { 0.0 };
    let mut rows = Vec::new();
    for (paragraph, text) in t.text.split('\n').enumerate() {
        let mut end = 0;
        let mut start = 0;
        let mut row_width = 0.0;
        let mut words = text.split(' ');
        if let Some(first) = words.next() {
            end = first.len();
            row_width = measure(first)?;
        }
        for word in words {
            let width = measure(word)?;
            if end != start && row_width + space + width > maximum {
                rows.push((text[start..end].to_owned(), paragraph));
                start = end + 1;
                row_width = width;
            } else {
                row_width = row_width + space + width;
            }
            end += word.len() + 1;
        }
        rows.push((text[start..].to_owned(), paragraph));
    }
    Ok(rows)
}

/// Shape complex text with the selected PDF font program. The output CIDs map to
/// shaped glyphs. ActualText keeps each line in logical Unicode order for copying.
fn draw_selected_shaped(doc: &mut Document, t: &AddedText, taken: &Dict, font: &Dict, mut out: Vec<u8>) -> Result<DrawnItem, EditError> {
    use skaf_fonts::source_shaping::{ShapedRun, shape};
    let bytes = skaf_fonts::pdf::embedded_sfnt(doc, font)
        .ok_or_else(|| EditError::Invalid("the selected PDF font has no embedded font program for shaping; choose an installed font".into()))?;
    let measure = |run: &ShapedRun| run.advance * t.size + t.char_spacing * run.glyphs.iter().filter(|glyph| !glyph.text.is_empty()).count() as f64;
    let mut word_width = std::collections::HashMap::<String, f64>::new();
    let lines = wrap_measured(t, |word| {
        if let Some(&width) = word_width.get(word) {
            return Ok(width);
        }
        let width = shape(&bytes, word).map(|run| measure(&run)).map_err(EditError::Invalid)?;
        if word_width.len() < 4096 && word.len() < 256 {
            word_width.insert(word.to_owned(), width);
        }
        Ok(width)
    })?;
    let mut runs = Vec::with_capacity(lines.len());
    let mut mappings = Vec::new();
    for (text, _) in &lines {
        let run = shape(&bytes, text).map_err(EditError::Invalid)?;
        mappings.extend(run.glyphs.iter().map(|glyph| (glyph.text.clone(), glyph.id)));
        runs.push(run);
    }
    let family = font.name(b"BaseFont").and_then(|name| std::str::from_utf8(name).ok()).unwrap_or("Selected");
    let mut fonts = Dict::new();
    let embedded = skaf_fonts::embedding::embed_mapping(doc, &mut fonts, &bytes, family, &mappings).map_err(EditError::Invalid)?;
    let program = fonts.remove(embedded.as_bytes()).ok_or_else(|| EditError::Invalid("missing shaped font".into()))?;
    let resource = crate::text::unique_font_name(taken, "PCArSource");
    let resources = make_resources(b"Font", [(resource.as_bytes().to_vec(), program)].into_iter().collect());
    let rect = drawn_rect(t, runs.len());
    let paragraphs: Vec<_> = lines.iter().map(|(_, paragraph)| *paragraph).collect();
    let mut code = 0usize;
    let size = n(t.size);
    let fill = t.fill_op();
    for (index, ((text, _), run)) in lines.iter().zip(&runs).enumerate() {
        let rtl = unicode_bidi::get_base_direction(text.as_str()) == unicode_bidi::Direction::Rtl;
        let (x, word_spacing) = placed(t, rect, &paragraphs, index, measure(run), text.matches(' ').count(), rtl);
        let y = baseline(t, rect, index);
        actual_text(&mut out, text);
        let _ = writeln!(out, "BT /{resource} {size} Tf {fill}");
        let (mut before_glyph, mut after_cluster) = (0.0, 0.0);
        for glyph in &run.glyphs {
            if !glyph.text.is_empty() {
                before_glyph += after_cluster;
                after_cluster = t.char_spacing + word_spacing * glyph.text.matches(' ').count() as f64;
            }
            code += 1;
            let gx = x + glyph.position[0] * t.size + before_glyph;
            let gy = y + glyph.position[1] * t.size;
            let _ = writeln!(out, "1 0 0 1 {} {} Tm <{code:04X}> Tj", n(gx), n(gy));
        }
        out.extend_from_slice(b"ET\nEMC\n");
    }
    out.extend_from_slice(b"Q\n");
    Ok(DrawnItem { stream: out, resources, custom_rect: Some(rect) })
}

/// Content and resources produced by drawing an added item.
pub(super) struct DrawnItem {
    /// Content stream operations.
    pub stream: Vec<u8>,
    /// Added resources for fonts or images.
    pub resources: Dict,
    /// Adjusted bounding box if drawn with custom font metrics.
    pub custom_rect: Option<[f64; 4]>,
}

/// Whether `t` has a character the standard font (WinAnsi) can't draw, which the bundled Inter
/// face draws: the text is set in the embedded face, as `doc_create` does. Arabic, Hebrew and
/// Thai go to their own shaped face (or are drawn as `?` when it's missing), not the Inter face.
fn needs_inter_face(t: &AddedText) -> bool {
    t.text.chars().any(|c| !matches!(c, '\n' | '\r') && !skaf_fonts::win_ansi_encodable(c) && !is_arabic(c) && !is_hebrew(c) && !is_thai(c))
}

/// Whether a run the shaped layout leaves as a `Piece::Latin` must be drawn with the bundled Inter
/// face instead of WinAnsi: it holds a character WinAnsi cannot encode that the shaped face does
/// not shape (Greek or Cyrillic). WinAnsi-encodable and shaped-script runs stay on WinAnsi.
fn piece_needs_inter_face(s: &str) -> bool {
    s.chars().any(|c| !matches!(c, '\n' | '\r') && !skaf_fonts::win_ansi_encodable(c) && !is_arabic(c) && !is_hebrew(c) && !is_thai(c))
}

/// Copy the page's own `PCFull*` fonts into `fonts` before the bundled face is embedded. `embed`
/// names a new resource by looking only at the dict it is given, so an empty dict always yields
/// `PCFull0`, which `write` would then set over a different font the page already has under that
/// name. Seeded, it picks a free name, or reuses an identical face already on the page.
fn seed_full_fonts(fonts: &mut Dict, taken: &Dict) {
    for (key, value) in taken.iter().filter(|(key, _)| key.starts_with(b"PCFull")) {
        fonts.set(key.to_vec(), value.clone());
    }
}

/// Draw `t` with the bundled Inter face, embedded: its real outlines, for the Latin, Greek and
/// Cyrillic letters WinAnsiEncoding lacks. A soft hyphen is drawn as a hyphen, as the face has
/// no glyph for it.
fn draw_inter_face(doc: &mut Document, t: &AddedText, taken: &Dict, out: Vec<u8>) -> Result<DrawnItem, EditError> {
    let mut fonts = Dict::new();
    let (name, metrics) = inter_resources(doc, t, taken, &mut fonts)?
        .ok_or_else(|| EditError::Invalid("this build has no bundled Latin, Greek and Cyrillic face".into()))?;
    draw_encoded(t, &name, &metrics, fonts, out, true)
}

fn inter_resources(
    doc: &mut Document,
    t: &AddedText,
    taken: &Dict,
    fonts: &mut Dict,
) -> Result<Option<(String, skaf_fonts::pdf::Metrics)>, EditError> {
    let Some(face) = skaf_fonts::document_latin_fonts(t.bold).into_iter().next() else { return Ok(None) };
    seed_full_fonts(fonts, taken);
    let name = skaf_fonts::embedding::embed(doc, fonts, face.bytes, face.family).map_err(EditError::Invalid)?;
    let font = fonts.reference(name.as_bytes()).ok_or_else(|| EditError::Invalid("the bundled face could not be added".into()))?;
    let dict = doc.get(font);
    let dict = dict.as_dict().ok_or_else(|| EditError::Invalid("the bundled face could not be read".into()))?;
    Ok(Some((name, skaf_fonts::pdf::Metrics::from_dict(doc, dict))))
}

fn encode_face(metrics: &skaf_fonts::pdf::Metrics, text: &str, soft_hyphen: bool) -> Option<Vec<u8>> {
    if soft_hyphen && text.contains('\u{ad}') {
        return metrics.encode(&text.replace('\u{ad}', "-"));
    }
    metrics.encode(text)
}

fn encoded_width(metrics: &skaf_fonts::pdf::Metrics, bytes: &[u8], size: f64) -> f64 {
    metrics.codes(bytes).into_iter().map(|(code, _)| metrics.width(code) * size).sum()
}

fn draw_encoded(
    t: &AddedText,
    name: &str,
    metrics: &skaf_fonts::pdf::Metrics,
    fonts: Dict,
    mut out: Vec<u8>,
    inter: bool,
) -> Result<DrawnItem, EditError> {
    let missing = |text: &str| text.chars().find(|ch| encode_face(metrics, &ch.to_string(), inter).is_none()).unwrap_or('?');
    let width = |encoded: &[u8], text: &str| encoded_width(metrics, encoded, t.size) + t.char_spacing * text.chars().count() as f64;
    let rows = wrap_measured(t, |word| {
        let code = encode_face(metrics, word, inter).ok_or_else(|| {
            let code = u32::from(missing(word));
            EditError::Invalid(if inter {
                format!("the bundled Inter face can't show U+{code:04X}")
            } else {
                format!("the selected font /{name} cannot show U+{code:04X}")
            })
        })?;
        Ok(width(&code, word))
    })?;
    let rect = drawn_rect(t, rows.len());
    out.extend_from_slice(b"BT ");
    out.extend(craft_pdf::cos::content::serialize_ops(&[craft_pdf::cos::content::Op::new("Tf", vec![Object::name(name), Object::Real(t.size)])]));
    let _ = writeln!(out, "{}", t.fill_op());
    write_char_spacing(&mut out, t.char_spacing);
    let paragraphs: Vec<_> = rows.iter().map(|(_, paragraph)| *paragraph).collect();
    for (index, (row, _)) in rows.iter().enumerate() {
        let encoded = encode_face(metrics, row, inter).ok_or_else(|| {
            let character = missing(row);
            let code = u32::from(character);
            EditError::Invalid(if inter {
                format!("the bundled Inter face cannot show '{character}' (U+{code:04X})")
            } else {
                format!("the selected font resource {name} cannot show '{character}' (U+{code:04X})")
            })
        })?;
        let (x, spacing) = placed(t, rect, &paragraphs, index, width(&encoded, row), row.matches(' ').count(), false);
        let y = baseline(t, rect, index);
        let _ = write!(out, "1 0 0 1 {} {} Tm {} Tw <", n(x), n(y), n(spacing));
        write_hex(&mut out, encoded);
        out.extend_from_slice(b"> Tj\n");
    }
    out.extend_from_slice(b"ET\nQ\n");
    Ok(DrawnItem { stream: out, resources: make_resources(b"Font", fonts), custom_rect: Some(rect) })
}

fn actual_text(out: &mut Vec<u8>, line: &str) {
    out.extend_from_slice(b"/Span <</ActualText <FEFF");
    write_hex(out, line.encode_utf16().flat_map(u16::to_be_bytes));
    out.extend_from_slice(b">>> BDC\n");
}

fn write_hex(out: &mut Vec<u8>, bytes: impl IntoIterator<Item = u8>) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for byte in bytes {
        out.extend_from_slice(&[DIGITS[(byte >> 4) as usize], DIGITS[(byte & 15) as usize]]);
    }
}

fn drawn_rect(text: &AddedText, row_count: usize) -> [f64; 4] {
    let [left, _, right, top] = norm(text.rect);
    [left, top - row_count.max(1) as f64 * text.size * 1.2, right, top]
}

fn baseline(t: &AddedText, rect: [f64; 4], index: usize) -> f64 {
    rect[3] - (index as f64 * 1.2 + 0.95) * t.size
}

fn make_resources(category: &[u8], entries: Dict) -> Dict {
    [(category.to_vec(), Object::Dict(entries))].into_iter().collect()
}

fn write_char_spacing(out: &mut Vec<u8>, spacing: f64) {
    if spacing != 0.0 {
        let _ = writeln!(out, "{} Tc", n(spacing));
    }
}

/// Draws an added item in the supplied display-to-page transformation.
pub(super) fn draw(doc: &mut Document, content: &Content, view: [f64; 6], taken: &Dict, existing: bool) -> Result<DrawnItem, EditError> {
    let [a, b, c, d, e, f] = view.map(matrix_number);
    let mut out = format!("q {a} {b} {c} {d} {e} {f} cm\n").into_bytes();
    match content {
        Content::Text(t) => draw_text(doc, t, taken, out, existing),
        Content::Image(image) => {
            let source = doc.get(image.image);
            if !matches!(source.as_ref(), Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Image")) {
                return Err(EditError::Invalid("not an image".into()));
            }
            // Turn the clipping path together with the image, so its corners remain visible.
            if image.angle != 0.0 {
                let turn = crate::turn_by_degrees(image.rect, image.angle).ok_or_else(|| EditError::Invalid("invalid image angle".into()))?;
                let [a, b, c, d, e, f] = turn.map(matrix_number);
                let _ = writeln!(out, "{a} {b} {c} {d} {e} {f} cm");
            }
            let [left, bottom, right, top] = norm(image.rect);
            let [x0, y0, width, height] = [left, bottom, right - left, top - bottom].map(n);
            let [a, b, c, d, e, f] = image.matrix().0.map(n);
            let name = format!("PCImg{}", image.image.num);
            let _ = writeln!(out, "{x0} {y0} {width} {height} re W n {a} {b} {c} {d} {e} {f} cm /{name} Do");
            out.extend_from_slice(b"Q\n");
            let entries = [(name.into_bytes(), Object::Ref(image.image))].into_iter().collect();
            Ok(DrawnItem { stream: out, resources: make_resources(b"XObject", entries), custom_rect: None })
        }
    }
}

fn draw_text(doc: &mut Document, t: &AddedText, taken: &Dict, mut out: Vec<u8>, existing: bool) -> Result<DrawnItem, EditError> {
    if let Some(name) = &t.font_resource {
        let entry = taken.get(name.as_bytes()).ok_or_else(|| EditError::Invalid(format!("font resource /{name} not found on page")))?;
        let object = doc.resolve(entry);
        let font = object.as_dict().ok_or_else(|| EditError::Invalid(format!("font resource /{name} is not a dictionary")))?;
        if skaf_fonts::source_shaping::required(&t.text) {
            return draw_selected_shaped(doc, t, taken, font, out);
        }
        let metrics = skaf_fonts::pdf::Metrics::from_dict(doc, font);
        return draw_encoded(t, name, &metrics, [(name.as_bytes().to_vec(), entry.clone())].into_iter().collect(), out, false);
    }

    let can_shape = |test: fn(char) -> bool, bundled: bool| (!existing || bundled) && t.text.chars().any(test);
    let shaped = t.text.chars().any(is_thai)
        || can_shape(is_arabic, skaf_fonts::document_arabic_font().is_some())
        || can_shape(is_hebrew, skaf_fonts::document_hebrew_font(false).is_some());
    if !shaped && needs_inter_face(t) {
        return draw_inter_face(doc, t, taken, out);
    }

    let name = font_name(doc, t, taken);
    let mut fonts = Dict::new();
    if !taken.contains(name.as_bytes()) {
        fonts.set(name.as_bytes().to_vec(), Object::Dict(standard_font(t)));
    }
    let rect = if shaped {
        draw_shaped(doc, t, taken, &mut fonts, &mut out)?
    } else {
        let rows = wrapped(t);
        let rect = drawn_rect(t, rows.len());
        let _ = writeln!(out, "BT /{name} {} Tf {}", n(t.size), t.fill_op());
        write_char_spacing(&mut out, t.char_spacing);
        let paragraphs: Vec<_> = rows.iter().map(|(_, _, paragraph)| *paragraph).collect();
        for (index, (row, ..)) in rows.iter().enumerate() {
            let (x, spacing) = placed(t, rect, &paragraphs, index, latin_width(t, row), row.matches(' ').count(), false);
            let _ = write!(out, "1 0 0 1 {} {} Tm {} Tw ", n(x), n(baseline(t, rect, index)), n(spacing));
            out.extend(literal(&win_ansi(row)));
            out.extend_from_slice(b" Tj\n");
        }
        out.extend_from_slice(b"ET\n");
        rect
    };
    out.extend_from_slice(b"Q\n");
    Ok(DrawnItem { stream: out, resources: make_resources(b"Font", fonts), custom_rect: Some(rect) })
}

/// Extracts the parameters of an added item into a `/PCAdded` dictionary.
pub(super) fn params(c: &Content, rect: Option<[f64; 4]>) -> Dict {
    let mut d = Dict::new();
    let arr = |v: &[f64]| Object::Array(v.iter().map(|x| Object::Real(*x)).collect());
    match c {
        Content::Text(t) => {
            d.set(b"Kind".to_vec(), Object::name("Text"));
            d.set(b"Text".to_vec(), PdfString::text(&t.text));
            d.set(b"Font".to_vec(), Object::name(t.family.base_font(t.bold, t.italic)));
            if let Some(font_resource) = &t.font_resource {
                d.set(b"FontResource".to_vec(), Object::name(font_resource));
            }
            d.set(b"Size".to_vec(), Object::Real(t.size));
            d.set(b"Color".to_vec(), arr(&t.color));
            // The ink beside its RGB look, which a reader that knows no ink keeps showing.
            match t.painted_ink() {
                Some(Ink::Gray(g)) => d.set(b"Gray".to_vec(), Object::Real(g)),
                Some(Ink::Cmyk(c)) => d.set(b"CMYK".to_vec(), arr(&c)),
                None => {}
            }
            d.set(b"Align".to_vec(), Object::Int(align_code(t.align)));
            // Each paragraph's own alignment, or null where it follows /Align.
            let aligns = crate::paragraph_align::tidy(t.aligns.clone(), t.align);
            if !aligns.is_empty() {
                d.set(b"Aligns".to_vec(), Object::Array(aligns.iter().map(|a| a.map_or(Object::Null, |a| Object::Int(align_code(a)))).collect()));
            }
            d.set(b"Rect".to_vec(), arr(&rect.unwrap_or_else(|| text_rect(t))));
            if t.char_spacing != 0.0 {
                d.set(b"CharSpacing".to_vec(), Object::Real(t.char_spacing));
            }
        }
        Content::Image(i) => {
            d.set(b"Kind".to_vec(), Object::name("Image"));
            d.set(b"Image".to_vec(), Object::Ref(i.image));
            if let Some(text) = &i.qr_text {
                d.set(b"QRText".to_vec(), PdfString::text(text));
            }
            d.set(b"Rect".to_vec(), arr(&norm(i.rect)));
            if i.angle != 0.0 {
                d.set(b"Angle".to_vec(), Object::Real(i.angle));
            }
            if i.rotation % 4 != 0 {
                d.set(b"Rotate".to_vec(), Object::Int(i64::from(i.rotation % 4) * 90));
            }
            if i.flip_h {
                d.set(b"FlipH".to_vec(), Object::Bool(true));
            }
            if i.flip_v {
                d.set(b"FlipV".to_vec(), Object::Bool(true));
            }
            if i.crop != [0.0; 4] {
                d.set(b"Crop".to_vec(), arr(&i.crop));
            }
        }
    }
    d
}

/// Existing Thai text uses absolute shaped glyph positions. Reuse Add Text's bounded outline
/// writer instead of trying to embed the matching craft-fonts variable program as a static face.
pub(crate) fn thai_glyph_resources(
    doc: &mut Document,
    fonts: &mut Dict,
    shaped: &skaf_fonts::source_shaping::ShapedRun,
) -> Result<Vec<(String, Vec<u8>)>, EditError> {
    use std::collections::{HashMap, hash_map::Entry};
    const SCRIPT: ShapedScript = ShapedScript::Thai;
    const PER_FONT: usize = shaped_text::GLYPHS_PER_FONT;
    if shaped.glyphs.len() > 65_534 {
        return Err(EditError::Invalid("shaped row exceeds its geometry budget".into()));
    }
    let mut outlines = HashMap::new();
    let mut indices = HashMap::new();
    let mut unique = Vec::new();
    let mut glyph_order = Vec::with_capacity(shaped.glyphs.len());
    for glyph in &shaped.glyphs {
        let id = glyph.id.to_u32();
        let entry = match outlines.entry((SCRIPT, id)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(slot) => slot.insert(shaped_glyph(SCRIPT, id).map_err(|error| thai_error(error, &glyph.text))?),
        };
        glyph_order.push(*indices.entry((id, glyph.text.as_str())).or_insert_with(|| {
            let index = unique.len();
            unique.push(skaf_fonts::ShapedCluster { script: SCRIPT, glyphs: vec![(id, [0.0; 2])], advance: entry.width, text: glyph.text.clone() });
            index
        }));
    }

    let mut names = Vec::with_capacity(unique.len().div_ceil(PER_FONT));
    let ordered: Vec<_> = unique.iter().collect();
    for chunk in ordered.chunks(PER_FONT) {
        let font = shaped_text::add_type3_font(doc, chunk, &outlines);
        doc.update_dict(font, |dict| dict.set(b"Name".to_vec(), Object::name("PCThai")))?;
        let mut name = format!("PCThai{}", font.num);
        while fonts.contains(name.as_bytes()) {
            name.push('_');
        }
        fonts.set(name.as_bytes().to_vec(), Object::Ref(font));
        names.push(name);
    }
    glyph_order
        .into_iter()
        .map(|index| {
            let name = names.get(index / PER_FONT).ok_or_else(|| EditError::Invalid("Thai font resource is missing".into()))?;
            let code = u8::try_from(index % PER_FONT + 1).map_err(|_| EditError::Invalid("Thai glyph limit".into()))?;
            Ok((name.clone(), vec![code]))
        })
        .collect()
}
