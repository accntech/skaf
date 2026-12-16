//! A minimal text extractor, independent of the interpreter's font metrics and hit test.

use std::collections::HashMap;

use craft_pdf::cos::content::{Matrix, ops};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use super::util::{Ctx, read_strict};
use crate::annots_of;
use crate::verify::limits::{MAX_CMAP, MAX_CMAP_ENTRIES, MAX_CMAP_WORK, MAX_DEPTH};

/// Is this one of the glyph-carrying text-showing operators (`Tj`, `'`, `"`, and `TJ` with at
/// least one non-empty string)? A `TJ` of numbers only (the gap redaction leaves for a removed
/// string) moves the cursor but shows nothing, so it does not count.
#[cfg(test)]
pub(super) fn carries_glyphs(op: &craft_pdf::cos::content::Op) -> bool {
    let nonempty = |o: &Object| o.as_string().is_some_and(|s| !s.bytes.is_empty());
    match op.op.as_slice() {
        b"Tj" | b"'" | b"\"" => op.operands.last().is_some_and(nonempty),
        b"TJ" => op.back(0).and_then(Object::as_array).is_some_and(|a| a.iter().any(nonempty)),
        _ => false,
    }
}

/// A page's text as two whitespace-free views: decoded text, and the character codes as Latin-1
/// (what fonts without a usable mapping show).
#[derive(Default)]
pub(super) struct Extracted {
    pub(super) text: String,
    pub(super) raw: String,
    pub(super) glyph_ops: usize,
    /// Glyph-carrying operators whose text could not be decoded.
    pub(super) undecodable_ops: usize,
    /// Per region asked about: glyphs whose centre this extractor places inside it.
    pub(super) shown_in: Vec<usize>,
    /// Glyph-carrying operators drawn where this extractor can't place them (tiling patterns,
    /// or an annotation appearance without a usable `/Rect`).
    pub(super) unplaced: usize,
}

/// How one font turns codes into text.
#[derive(Clone, Default)]
pub(super) struct Decoder {
    pub(super) map: HashMap<u32, String>,
    /// Bytes per code.
    pub(super) width: usize,
    /// No way to read these codes as text (composite font without a mapping).
    pub(super) opaque: bool,
}

impl Decoder {
    fn latin1() -> Self {
        Decoder { map: HashMap::new(), width: 1, opaque: false }
    }

    /// `Err` when the font's own data can't be read in full (a damaged or oversized CMap).
    fn new(doc: &Document, font: &Dict, ctx: &Ctx) -> Result<Self, ()> {
        let composite = font.name(b"Subtype") == Some(b"Type0");
        let default_width = if composite { 2 } else { 1 };
        if let Some(unicode) = font.get(b"ToUnicode") {
            let mapping = crate::read_value(doc, unicode, |value| {
                let Object::Stream(stream) = value else { return Ok(None) };
                let data = ctx.decode(doc, stream)?;
                if data.len() > MAX_CMAP {
                    return Err(());
                }
                let (map, width) = parse_cmap(&data).ok_or(())?;
                Ok((!map.is_empty()).then_some(Decoder { map, width: width.unwrap_or(default_width), opaque: false }))
            })?;
            if let Some(decoder) = mapping {
                return Ok(decoder);
            }
        }
        let mut decoder = Decoder { map: HashMap::new(), width: default_width, opaque: composite };
        if composite {
            return Ok(decoder);
        }
        if let Some(encoding) = font.get(b"Encoding") {
            crate::read_value(doc, encoding, |value| {
                if let Some(differences) = value.as_dict().and_then(|encoding| encoding.get(b"Differences")) {
                    crate::read_value(doc, differences, |value| {
                        let Some(items) = value.as_array() else { return Ok(()) };
                        if !ctx.charge(items.len()) {
                            return Err(());
                        }
                        let mut code = 0u32;
                        for item in items {
                            crate::read_value(doc, item, |value| match value {
                                Object::Int(reset) => code = u32::try_from(*reset).unwrap_or(0),
                                Object::Name(name) => {
                                    if let Some(text) = std::str::from_utf8(name).ok().and_then(baya_pdf_fonts::pdf::glyph_unicode) {
                                        decoder.map.insert(code, text.to_string());
                                    }
                                    code = code.saturating_add(1);
                                }
                                _ => {}
                            });
                        }
                        Ok(())
                    })?;
                }
                Ok(())
            })?;
        }
        Ok(decoder)
    }

    fn glyphs<'a>(&'a self, data: &'a [u8]) -> impl Iterator<Item = (u32, CodeText<'a>)> + 'a {
        let width = self.width.max(1);
        data.chunks(width).map(move |bytes| {
            let code = code_of(bytes);
            let text = if self.opaque {
                CodeText::Opaque
            } else if let Some(text) = self.map.get(&code) {
                CodeText::Mapped(text)
            } else if self.map.is_empty() || width == 1 && code < 256 {
                CodeText::Latin(char::from(u8::try_from(code).unwrap_or(b'?')))
            } else {
                CodeText::Opaque
            };
            (code, text)
        })
    }
}

enum CodeText<'a> {
    Mapped(&'a str),
    Latin(char),
    Opaque,
}

/// A font as the geometric check sees it: its decoder and its own simple width model.
#[derive(Clone)]
pub(super) struct Font {
    pub(super) dec: Decoder,
    /// Advance per code, in text space units per 1 em of font size (0.5 = half an em).
    pub(super) widths: HashMap<u32, f64>,
    /// Advance of a code `widths` doesn't list.
    pub(super) default_width: f64,
    pub(super) vertical: bool,
}

/// The width a font without usable `/Widths` is assumed to have (half an em).
pub(super) const FLAT_WIDTH: f64 = 0.5;

impl Font {
    fn flat() -> Self {
        Font { dec: Decoder::latin1(), widths: HashMap::new(), default_width: FLAT_WIDTH, vertical: false }
    }

    fn new(doc: &Document, font: &Dict, ctx: &Ctx) -> Result<Self, ()> {
        let mut result = Font { dec: Decoder::new(doc, font, ctx)?, widths: HashMap::new(), default_width: FLAT_WIDTH, vertical: false };
        let read_number = |value: &Object| crate::read_value(doc, value, Object::as_f64);
        if font.name(b"Subtype") == Some(b"Type0") {
            result.vertical = font
                .get(b"Encoding")
                .is_some_and(|encoding| crate::read_value(doc, encoding, |value| value.as_name().is_some_and(|name| name.ends_with(b"-V"))));
            if let Some(descendants) = font.get(b"DescendantFonts") {
                crate::read_value(doc, descendants, |value| {
                    let Some(first) = value.as_array().and_then(|values| values.first()) else { return Ok(()) };
                    crate::read_value(doc, first, |value| {
                        let Some(dict) = value.as_dict() else { return Ok(()) };
                        result.default_width = dict.get(b"DW").and_then(read_number).map_or(1.0, |width| width / 1000.0);
                        if let Some(widths) = dict.get(b"W") {
                            crate::read_value(doc, widths, |value| {
                                if let Some(widths) = value.as_array() {
                                    read_cid_widths(doc, ctx, widths, &mut result.widths)?;
                                }
                                Ok(())
                            })?;
                        }
                        Ok(())
                    })
                })?;
            }
            return Ok(result);
        }
        if let Some(widths) = font.get(b"Widths") {
            let loaded = crate::read_value(doc, widths, |value| {
                let Some(widths) = value.as_array() else { return Ok(false) };
                if widths.len() > MAX_CMAP_ENTRIES {
                    return Err(());
                }
                let scale = if font.name(b"Subtype") == Some(b"Type3") {
                    font.get(b"FontMatrix")
                        .and_then(|matrix| crate::read_value(doc, matrix, |value| value.as_array()?.first().and_then(read_number)))
                        .unwrap_or(0.001)
                } else {
                    0.001
                };
                let first = font.get(b"FirstChar").and_then(read_number).map_or(0, |value| value.max(0.0) as u32);
                for (index, object) in widths.iter().enumerate() {
                    if let Some(width) = read_number(object) {
                        result.widths.insert(first.saturating_add(index as u32), width * scale);
                    }
                }
                result.default_width = font
                    .get(b"FontDescriptor")
                    .and_then(|descriptor| crate::read_value(doc, descriptor, |value| value.as_dict()?.get(b"MissingWidth").and_then(read_number)))
                    .map_or(0.0, |width| width * scale);
                Ok(true)
            })?;
            if loaded {
                return Ok(result);
            }
        }
        if let Some(standard) = baya_pdf_fonts::Std14::from_base_font(&String::from_utf8_lossy(font.name(b"BaseFont").unwrap_or_default())) {
            result.widths.extend((0..=255u8).map(|code| (u32::from(code), standard.width(code) / 1000.0)));
            result.default_width = if standard.is_fixed_pitch() { 0.6 } else { 0.0 };
        }
        Ok(result)
    }

    fn width(&self, code: u32) -> f64 {
        self.widths.get(&code).copied().unwrap_or(self.default_width)
    }
}

fn read_cid_widths(doc: &Document, ctx: &Ctx, items: &[Object], widths: &mut HashMap<u32, f64>) -> Result<(), ()> {
    if !ctx.charge(items.len()) {
        return Err(());
    }
    let mut work = 0usize;
    let mut step = |count: usize| {
        work = work.saturating_add(count);
        (work <= MAX_CMAP_WORK && ctx.charge(count)).then_some(()).ok_or(())
    };
    let num = |value: &Object| crate::read_value(doc, value, Object::as_f64);
    let mut iter = items.iter();
    while let (Some(first), Some(extension)) = (iter.next().and_then(num), iter.next()) {
        let first = first.max(0.0) as u32;
        let recognized = crate::read_value(doc, extension, |value| {
            if let Some(list) = value.as_array() {
                step(list.len())?;
                for (offset, width) in list.iter().enumerate() {
                    if widths.len() >= MAX_CMAP_ENTRIES {
                        return Err(());
                    }
                    if let (Some(width), Ok(offset)) = (num(width), u32::try_from(offset)) {
                        widths.insert(first.saturating_add(offset), width / 1000.0);
                    }
                }
            } else if let (Some(last), Some(width)) = (value.as_f64(), iter.next().and_then(num)) {
                let last = (last.max(0.0) as u32).min(first.saturating_add(0xFFFF));
                step(last.saturating_sub(first) as usize + 1)?;
                for code in first..=last {
                    if widths.len() >= MAX_CMAP_ENTRIES {
                        return Err(());
                    }
                    widths.insert(code, width / 1000.0);
                }
            } else {
                return Ok(false);
            }
            Ok(true)
        })?;
        if !recognized {
            break;
        }
    }
    Ok(())
}

fn hex_token(token: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut half = None;
    for digit in token.iter().filter_map(|&byte| char::from(byte).to_digit(16)) {
        if let Some(high) = half.take() {
            out.push((high | digit) as u8);
        } else {
            half = Some(digit << 4);
        }
    }
    (half.is_none() && !out.is_empty()).then_some(out)
}

fn utf16_text(bytes: &[u8]) -> String {
    if let [only] = bytes {
        return char::from(*only).to_string();
    }
    char::decode_utf16(bytes.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes))
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn code_of(bytes: &[u8]) -> u32 {
    bytes.iter().rev().take(4).enumerate().fold(0, |code, (place, &byte)| code | u32::from(byte) << (8 * place))
}

enum Token<'a> {
    Hex(Vec<u8>),
    Word(&'a [u8]),
    Open,
    Close,
}

struct CMapTokens<'a> {
    source: &'a [u8],
    held: std::collections::VecDeque<Token<'a>>,
}

impl<'a> CMapTokens<'a> {
    fn lex(&mut self) -> Option<Token<'a>> {
        while let [first, then @ ..] = self.source {
            let original = self.source;
            self.source = then;
            match first {
                b'<' if then.first() != Some(&b'<') => {
                    let end = then.iter().position(|byte| *byte == b'>').unwrap_or(then.len());
                    self.source = then.get(end + 1..).unwrap_or_default();
                    if let Some(value) = hex_token(&then[..end]) {
                        return Some(Token::Hex(value));
                    }
                }
                b'[' => return Some(Token::Open),
                b']' => return Some(Token::Close),
                b'%' => {
                    let end = then.iter().position(|byte| matches!(byte, b'\r' | b'\n')).unwrap_or(then.len());
                    self.source = &then[end..];
                }
                letter if letter.is_ascii_alphabetic() => {
                    let rest = then.iter().take_while(|byte| byte.is_ascii_alphanumeric()).count();
                    let word = &original[..rest + 1];
                    self.source = &then[rest..];
                    return Some(Token::Word(word));
                }
                _ => {}
            }
        }
        None
    }

    fn at(&mut self, index: usize) -> Option<&Token<'a>> {
        while self.held.len() <= index {
            let token = self.lex()?;
            self.held.push_back(token);
        }
        self.held.get(index)
    }

    fn take(&mut self) -> Option<Token<'a>> {
        self.held.pop_front().or_else(|| self.lex())
    }

    fn range(&mut self) -> Option<(u32, u32)> {
        let Some(Token::Hex(first)) = self.at(0) else { return None };
        let first = code_of(first);
        let Some(Token::Hex(last)) = self.at(1) else { return None };
        Some((first, code_of(last)))
    }

    fn hex(&mut self) -> Option<Vec<u8>> {
        if matches!(self.at(0), Some(Token::Hex(_)))
            && let Some(Token::Hex(hex)) = self.take()
        {
            Some(hex)
        } else {
            None
        }
    }
}

/// Read the ToUnicode mappings with at most three tokens of lookahead. Both the number of
/// mappings and the decoded destination text are bounded, including overwritten entries.
pub(super) fn parse_cmap(data: &[u8]) -> Option<(HashMap<u32, String>, Option<usize>)> {
    const MAX_OUTPUT_BYTES: usize = 32 << 20;
    let mut lexer = CMapTokens { source: data, held: std::collections::VecDeque::new() };
    let mut codespace = None;
    let mut mappings = HashMap::new();
    let mut steps = MAX_CMAP_WORK;
    let mut output = MAX_OUTPUT_BYTES;
    while let Some(token) = lexer.take() {
        match token {
            Token::Word(b"begincodespacerange") => {
                if let Some(Token::Hex(code)) = lexer.at(0) {
                    codespace = Some(code.len());
                }
            }
            Token::Word(b"beginbfchar") => {
                while let Some((code, _)) = lexer.range() {
                    lexer.take();
                    let text = utf16_text(&lexer.hex()?);
                    steps = steps.checked_sub(1)?;
                    output = output.checked_sub(text.len())?;
                    mappings.insert(code, text);
                    if mappings.len() > MAX_CMAP_ENTRIES {
                        return None;
                    }
                }
            }
            Token::Word(b"beginbfrange") => {
                while let Some((lo, hi)) = lexer.range() {
                    if !matches!(lexer.at(2), Some(Token::Hex(_) | Token::Open)) {
                        break;
                    }
                    lexer.take();
                    lexer.take();
                    match lexer.take()? {
                        Token::Hex(dst) => {
                            let mut prefix = utf16_text(&dst);
                            let last = prefix.pop();
                            let span = hi.saturating_sub(lo).min(0xFFFF);
                            steps = steps.checked_sub(span as usize + 1)?;
                            for offset in 0..=span {
                                let character = last.map(|last| char::from_u32(u32::from(last) + offset).unwrap_or(char::REPLACEMENT_CHARACTER));
                                output = output.checked_sub(prefix.len() + character.map_or(0, char::len_utf8))?;
                                let mut value = prefix.clone();
                                value.extend(character);
                                mappings.insert(lo.saturating_add(offset), value);
                            }
                            if mappings.len() > MAX_CMAP_ENTRIES {
                                return None;
                            }
                        }
                        Token::Open => {
                            let mut offset = 0u32;
                            while let Some(destination) = lexer.hex() {
                                let text = utf16_text(&destination);
                                steps = steps.checked_sub(1)?;
                                output = output.checked_sub(text.len())?;
                                mappings.insert(lo.saturating_add(offset), text);
                                if mappings.len() > MAX_CMAP_ENTRIES {
                                    return None;
                                }
                                offset = offset.saturating_add(1);
                            }
                            lexer.take();
                        }
                        _ => return None,
                    }
                }
            }
            _ => {}
        }
    }
    Some((mappings, codespace))
}

pub(super) fn res_dict(doc: &Document, res: &Dict, key: &[u8]) -> Dict {
    res.get(key).map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).unwrap_or_default()
}

pub(super) fn push_squashed(into: &mut String, s: &str) {
    into.extend(s.chars().filter(|c| !c.is_whitespace() && *c != '\u{feff}'));
}

/// A form's or an annotation appearance's `/Matrix`, the array and each entry direct or by reference: absent or null
/// is the identity, present but malformed is an error (guessing the identity would put its content in the
/// wrong place). A reference to a reference is malformed here: readers disagree on following it
/// (Poppler doesn't, the app's renderer does), so where the content draws can't be told. The
/// redaction walk reads a form's with it too.
pub(crate) fn matrix_of(doc: &Document, dict: &Dict) -> Result<Matrix, ()> {
    let Some(entry) = dict.get(b"Matrix") else { return Ok(Matrix::IDENTITY) };
    read_geometry(doc, entry, true).map(|matrix| matrix.map_or(Matrix::IDENTITY, Matrix))
}

/// A form's normalized `/BBox`, or no clip for a missing or null entry.
pub(crate) fn bbox_of(doc: &Document, dict: &Dict) -> Result<Option<[f64; 4]>, ()> {
    let Some(entry) = dict.get(b"BBox") else { return Ok(None) };
    read_geometry(doc, entry, false).map(|bounds| bounds.map(normalize_box))
}

fn normalize_box([x0, y0, x1, y1]: [f64; 4]) -> [f64; 4] {
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

fn read_geometry<const N: usize>(doc: &Document, entry: &Object, one_reference: bool) -> Result<Option<[f64; N]>, ()> {
    let held = resolve_geometry(doc, entry, one_reference);
    let source = held.as_deref().unwrap_or(entry);
    if matches!(source, Object::Null) {
        return Ok(None);
    }
    let entries: &[Object; N] = source.as_array().and_then(|items| items.as_slice().try_into().ok()).ok_or(())?;
    let mut output = [0.0; N];
    for (slot, object) in output.iter_mut().zip(entries) {
        let resolved = resolve_geometry(doc, object, one_reference);
        let number = resolved.as_deref().unwrap_or(object).as_f64().filter(|n| n.is_finite()).ok_or(())?;
        *slot = number;
    }
    Ok(Some(output))
}

fn resolve_geometry(doc: &Document, object: &Object, one_reference: bool) -> Option<std::sync::Arc<Object>> {
    object.as_ref().map(|reference| if one_reference { doc.get(reference) } else { doc.resolve(object) })
}

/// Decode the page's pieces, excluding identified overlays when requested.
pub(super) fn page_content(doc: &Document, page: &Dict, ctx: &Ctx, skip_overlay: bool) -> Result<Vec<u8>, ()> {
    let Some(contents) = page.get(b"Contents") else { return Ok(Vec::new()) };
    let mut output = Vec::new();
    let mut append = |piece: &Object| -> Result<(), ()> {
        match piece {
            Object::Stream(stream) => {
                let mut data = ctx.decode(doc, stream)?;
                if !skip_overlay || !ctx.is_overlay(&data) {
                    output.append(&mut data);
                    output.push(b'\n');
                }
                Ok(())
            }
            Object::Null => Ok(()),
            _ => Err(()),
        }
    };
    read_strict(doc, contents, |contents| {
        if let Object::Array(pieces) = contents {
            for piece in pieces {
                read_strict(doc, piece, &mut append)??;
            }
            Ok(())
        } else {
            append(contents)
        }
    })??;
    Ok(output)
}

/// The text of a page: its content, the forms and patterns it reaches (visible or not), and the
/// appearance streams of its annotations; and which of `regions` still hold glyphs.
pub(super) fn extract_page(doc: &Document, page: &Dict, ctx: &Ctx, regions: &[[f64; 4]]) -> Result<Extracted, ()> {
    let data = page_content(doc, page, ctx, true)?;
    let mut extractor =
        Extractor { doc, ctx, regions, out: Extracted { shown_in: vec![0; regions.len()], ..Extracted::default() }, stack: Vec::new() };
    let empty = Dict::new();
    let read = |extractor: &mut Extractor<'_>, res: &Dict| {
        extractor.scope(&data, res, Matrix::IDENTITY, 0, true)?;
        for annotation in annots_of(doc, page) {
            crate::read_value(doc, &annotation, |annotation| extractor.annotation(annotation, res))?;
        }
        Ok(())
    };
    if let Some(resources) = page.get(b"Resources") {
        crate::read_value(doc, resources, |resources| read(&mut extractor, resources.as_dict().unwrap_or(&empty)))?;
    } else {
        read(&mut extractor, &empty)?;
    }
    Ok(extractor.out)
}

pub(super) fn visit_appearances<E>(
    doc: &Document,
    appearance: &Object,
    mut visit: impl FnMut(&Stream, Option<ObjRef>) -> Result<(), E>,
) -> Result<(), E> {
    crate::read_value(doc, appearance, |value| {
        let Some(states) = value.as_dict() else { return Ok(()) };
        for (_, entry) in states.iter() {
            crate::read_value(doc, entry, |value| match value {
                Object::Stream(stream) => visit(stream, entry.as_ref()),
                Object::Dict(variants) => {
                    for (_, variant) in variants.iter() {
                        crate::read_value(doc, variant, |value| match value {
                            Object::Stream(stream) => visit(stream, variant.as_ref()),
                            _ => Ok(()),
                        })?;
                    }
                    Ok(())
                }
                _ => Ok(()),
            })?;
        }
        Ok(())
    })
}

/// The matrix that maps an appearance stream's form space onto an annotation's `/Rect`
/// (ISO 32000-2 §12.5.5): the appearance's `/Matrix`, then the scale that fits the mapped
/// `/BBox` into the rectangle. `None` when that can't be told (no usable `/Rect`, `/BBox` or
/// `/Matrix`, or a mapped box that degenerates).
pub(crate) fn appearance_matrix(doc: &Document, ap: &Stream, rect: &[f64]) -> Option<Matrix> {
    let [left, bottom, right, top] = normalize_box(rect.try_into().ok()?);
    let matrix = matrix_of(doc, &ap.dict).ok()?;
    let [x0, y0, x1, y1] = matrix.bbox(bbox_of(doc, &ap.dict).ok()??);
    let width = x1 - x0;
    let height = y1 - y0;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let scale_x = (right - left) / width;
    let scale_y = (top - bottom) / height;
    let placement = Matrix([scale_x, 0.0, 0.0, scale_y, left - x0 * scale_x, bottom - y0 * scale_y]);
    Some(matrix.then(&placement))
}

/// Text-state parameters that `q`/`Q` save and restore.
#[derive(Clone)]
pub(super) struct TextGs {
    pub(super) ctm: Matrix,
    pub(super) tc: f64,
    pub(super) tw: f64,
    pub(super) th: f64,
    pub(super) tl: f64,
    pub(super) rise: f64,
    pub(super) size: f64,
    pub(super) font: Vec<u8>,
}

pub(super) struct Extractor<'a> {
    pub(super) doc: &'a Document,
    pub(super) ctx: &'a Ctx,
    pub(super) regions: &'a [[f64; 4]],
    pub(super) out: Extracted,
    pub(super) stack: Vec<ObjRef>,
}

impl Extractor<'_> {
    /// A form or pattern stream. `ctm` maps its space onto the page's; `placed` is false where
    /// that mapping is not known.
    fn stream(&mut self, s: &Stream, id: Option<ObjRef>, parent: &Dict, ctm: Matrix, depth: usize, placed: bool) -> Result<(), ()> {
        if let Some(r) = id {
            if self.stack.contains(&r) {
                return Ok(());
            }
            self.stack.push(r);
        }
        let result = self.ctx.decode(self.doc, s).and_then(|data| {
            let doc = self.doc;
            if let Some(resources) = s.dict.get(b"Resources") {
                crate::read_value(doc, resources, |resources| self.scope(&data, resources.as_dict().unwrap_or(parent), ctm, depth, placed))
            } else {
                self.scope(&data, parent, ctm, depth, placed)
            }
        });
        if id.is_some() {
            self.stack.pop();
        }
        result
    }

    fn annotation(&mut self, annotation: &Object, resources: &Dict) -> Result<(), ()> {
        let Some(dict) = annotation.as_dict() else { return Ok(()) };
        let Some(appearance) = dict.get(b"AP") else { return Ok(()) };
        let doc = self.doc;
        let rect = dict.get(b"Rect").and_then(|value| {
            crate::read_value(doc, value, |value| {
                value.as_array().map(|coordinates| {
                    coordinates.iter().filter_map(|coordinate| crate::read_value(doc, coordinate, Object::as_f64)).collect::<Vec<_>>()
                })
            })
        });
        visit_appearances(doc, appearance, |stream, reference| self.appearance(stream, reference, resources, rect.as_deref()))
    }

    fn appearance(&mut self, stream: &Stream, reference: Option<ObjRef>, resources: &Dict, rect: Option<&[f64]>) -> Result<(), ()> {
        let ctm = rect.and_then(|rect| appearance_matrix(self.doc, stream, rect));
        self.stream(stream, reference, resources, ctm.unwrap_or_default(), 1, ctm.is_some())
    }

    fn show_text(&mut self, font: &Font, op: &craft_pdf::cos::content::Op, gs: &TextGs, tm: &mut Matrix, placed: bool) {
        let items = if op.is("TJ") {
            op.back(0).and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default()
        } else {
            op.back(0).map(std::slice::from_ref).unwrap_or_default()
        };
        let mut carries_text = false;
        let mut had_glyphs = false;
        for item in items {
            if let Some(number) = item.as_f64() {
                let delta = -number / 1000.0 * gs.size;
                let adjust = if font.vertical { Matrix::translate(0.0, delta) } else { Matrix::translate(delta * gs.th, 0.0) };
                *tm = adjust.then(tm);
                continue;
            }
            let Some(string) = item.as_string() else { continue };
            had_glyphs |= !string.bytes.is_empty();
            self.out.raw.extend(string.bytes.iter().map(|&byte| char::from(byte)).filter(|character| !character.is_whitespace()));
            for (code, text) in font.dec.glyphs(&string.bytes) {
                let (visible, space) = match text {
                    CodeText::Mapped(text) => {
                        let start = self.out.text.len();
                        push_squashed(&mut self.out.text, text);
                        let readable = self.out.text.len() != start;
                        carries_text |= readable;
                        (readable, text == " ")
                    }
                    CodeText::Latin(character) => {
                        let readable = !character.is_whitespace();
                        if readable {
                            self.out.text.push(character);
                            carries_text = true;
                        }
                        (readable, character == ' ')
                    }
                    CodeText::Opaque => (true, false),
                };
                let spacing = if space { gs.tw } else { 0.0 };
                let (centre, advance) = if font.vertical {
                    ((0.0, gs.rise - 0.5 * gs.size), Matrix::translate(0.0, -gs.size + gs.tc + spacing))
                } else {
                    let width = font.width(code);
                    ((0.5 * width * gs.size * gs.th, gs.rise + 0.3 * gs.size), Matrix::translate((width * gs.size + gs.tc + spacing) * gs.th, 0.0))
                };
                if placed && visible && !self.regions.is_empty() {
                    let (x, y) = tm.then(&gs.ctm).apply(centre.0, centre.1);
                    for (region, count) in self.regions.iter().zip(&mut self.out.shown_in) {
                        *count += usize::from(x >= region[0] && x <= region[2] && y >= region[1] && y <= region[3]);
                    }
                }
                *tm = advance.then(tm);
            }
        }
        if had_glyphs {
            self.out.glyph_ops += 1;
            self.out.undecodable_ops += usize::from(!carries_text);
            self.out.unplaced += usize::from(!placed);
        }
    }

    fn scope(&mut self, data: &[u8], res: &Dict, ctm: Matrix, depth: usize, placed: bool) -> Result<(), ()> {
        if depth > MAX_DEPTH {
            return Err(());
        }
        let doc = self.doc;
        let fonts = res_dict(doc, res, b"Font");
        let forms = res_dict(doc, res, b"XObject");
        let mut cache: HashMap<Vec<u8>, Font> = HashMap::new();
        let mut text = TextState::new(ctm);
        for op in ops(data) {
            if op.is("Do") {
                if let Some(form) = op.last_name().and_then(|name| forms.get(name)) {
                    crate::read_value(doc, form, |value| {
                        let Object::Stream(stream) = value else { return Ok(()) };
                        if stream.dict.name(b"Subtype") == Some(b"Form") {
                            let local = matrix_of(doc, &stream.dict)?;
                            bbox_of(doc, &stream.dict)?;
                            self.stream(stream, form.as_ref(), res, local.then(&text.gs.ctm), depth + 1, placed)?;
                        }
                        Ok(())
                    })?;
                }
                continue;
            }
            if text.adjust(&op)? {
                let name = &text.gs.font;
                if !cache.contains_key(name) {
                    let font = fonts.get(name).map_or_else(
                        || Ok(Font::flat()),
                        |object| {
                            crate::read_value(doc, object, |value| {
                                value.as_dict().map_or_else(|| Ok(Font::flat()), |font| Font::new(doc, font, self.ctx))
                            })
                        },
                    )?;
                    cache.insert(name.clone(), font);
                }
                if let Some(font) = cache.get(name) {
                    self.show_text(font, &op, &text.gs, &mut text.pen, placed);
                }
            }
        }
        if let Some(patterns) = res.get(b"Pattern") {
            crate::read_value(doc, patterns, |value| {
                if let Some(patterns) = value.as_dict() {
                    for (_, pattern) in patterns.iter() {
                        crate::read_value(doc, pattern, |value| {
                            if let Object::Stream(stream) = value {
                                self.stream(stream, pattern.as_ref(), res, Matrix::IDENTITY, depth + 1, false)?;
                            }
                            Ok(())
                        })?;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

struct TextState {
    gs: TextGs,
    saved: Vec<TextGs>,
    pen: Matrix,
    line: Matrix,
}

impl TextState {
    fn new(ctm: Matrix) -> Self {
        Self {
            gs: TextGs { ctm, tc: 0.0, tw: 0.0, th: 1.0, tl: 0.0, rise: 0.0, size: 0.0, font: Vec::new() },
            saved: Vec::new(),
            pen: Matrix::IDENTITY,
            line: Matrix::IDENTITY,
        }
    }

    fn set_line(&mut self, transform: Matrix) {
        self.line = transform;
        self.pen = transform;
    }

    fn advance_line(&mut self, x: f64, y: f64) {
        self.set_line(Matrix::translate(x, y).then(&self.line));
    }

    /// Performs the state transition and indicates whether the operator draws glyphs.
    fn adjust(&mut self, op: &craft_pdf::cos::content::Op) -> Result<bool, ()> {
        match op.op.as_slice() {
            b"q" if self.saved.len() >= 4096 => return Err(()),
            b"q" => self.saved.push(self.gs.clone()),
            b"Q" => {
                if let Some(saved) = self.saved.pop() {
                    self.gs = saved;
                }
            }
            b"cm" => {
                if let Some(matrix) = op.nums::<6>() {
                    self.gs.ctm = Matrix(matrix).then(&self.gs.ctm);
                }
            }
            b"BT" => self.set_line(Matrix::IDENTITY),
            b"Tm" => {
                if let Some(matrix) = op.nums::<6>() {
                    self.set_line(Matrix(matrix));
                }
            }
            b"Td" | b"TD" => {
                if let Some([x, y]) = op.nums::<2>() {
                    if op.is("TD") {
                        self.gs.tl = -y;
                    }
                    self.advance_line(x, y);
                }
            }
            b"T*" => self.advance_line(0.0, -self.gs.tl),
            b"Tc" => self.gs.tc = op.num_back(0).unwrap_or(0.0),
            b"Tw" => self.gs.tw = op.num_back(0).unwrap_or(0.0),
            b"Tz" => self.gs.th = op.num_back(0).unwrap_or(100.0) / 100.0,
            b"TL" => self.gs.tl = op.num_back(0).unwrap_or(0.0),
            b"Ts" => self.gs.rise = op.num_back(0).unwrap_or(0.0),
            b"Tf" => {
                self.gs.size = op.num_back(0).unwrap_or(0.0);
                self.gs.font.clear();
                self.gs.font.extend_from_slice(op.name_back(1).unwrap_or_default());
            }
            b"'" | b"\"" => {
                self.advance_line(0.0, -self.gs.tl);
                if op.is("\"")
                    && let (Some(word), Some(characters)) = (op.num_back(2), op.num_back(1))
                {
                    (self.gs.tw, self.gs.tc) = (word, characters);
                }
                return Ok(true);
            }
            b"Tj" | b"TJ" => return Ok(true),
            _ => {}
        }
        Ok(false)
    }
}
