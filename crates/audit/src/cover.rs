//! PDF painting interpreter for the audit. Each form has its own path and marked
//! content stack. The decoding, operation and candidate quotas span the page.

use super::{
    AuditError, Box2, Colour, charge,
    marks::{array, field},
    path::{Outline, ordered},
};
use craft_pdf::cos::{
    DecodeBudget, Dict, Document, ObjRef, Object,
    content::{Matrix, Op, Pieces, ops},
};
use std::{collections::HashSet, sync::Arc};

#[cfg(test)]
pub(crate) use super::path::{join_touching, painted};

type Position = (usize, usize);
type Result<T> = std::result::Result<T, AuditError>;

#[derive(Clone, Debug)]
pub(super) struct GlyphSource {
    pub operators: std::ops::Range<usize>,
    pub painted: bool,
}

#[derive(Debug)]
pub(super) struct FilledRect {
    pub rect: Box2,
    pub rgb: Colour,
    pub pos: Position,
    pub glyph_source: Option<GlyphSource>,
}

pub(super) fn intersection(a: Box2, b: Box2) -> Box2 {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

#[derive(Clone)]
struct Pen {
    transform: Matrix,
    colours: [Colour; 2],
    opaque: [bool; 2],
    radius: f64,
    extend: bool,
    window: Box2,
    mode: u8,
    source: Option<GlyphSource>,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            transform: Matrix::IDENTITY,
            colours: [[0.; 3]; 2],
            opaque: [true; 2],
            radius: 0.5,
            extend: false,
            window: [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY],
            mode: 0,
            source: None,
        }
    }
}

fn named(doc: &Document, res: &Dict, group: &[u8], key: &[u8]) -> Option<Arc<Object>> {
    field(doc, field(doc, res, group)?.as_dict()?, key)
}

impl Pen {
    fn adjust(&mut self, doc: &Document, res: &Dict, cmd: &Op) {
        let first = cmd.op.first().copied().unwrap_or_default();
        let colour = &mut self.colours[usize::from(first.is_ascii_uppercase())];
        let number = || cmd.nums::<1>().map(|[x]| x).filter(|n| n.is_finite());
        match cmd.op.as_slice() {
            b"cm" => {
                if let Some(m) = cmd.nums::<6>().filter(|a| a.iter().all(|f| f.is_finite())) {
                    self.transform = Matrix(m).then(&self.transform);
                }
            }
            b"rg" | b"RG" => {
                if let Some(rgb) = cmd.nums() {
                    *colour = rgb;
                }
            }
            b"g" | b"G" => {
                if let Some(value) = number() {
                    *colour = [value; 3];
                }
            }
            b"k" | b"K" => {
                if let Some([c, m, y, k]) = cmd.nums() {
                    *colour = [c, m, y].map(|v| (1. - v.clamp(0., 1.)) * (1. - k.clamp(0., 1.)));
                }
            }
            b"Tr" => {
                if let Some(v) = number().filter(|x| x.fract() == 0. && (0.0..=7.).contains(x)) {
                    self.mode = v as u8;
                }
            }
            b"J" => {
                if let Some(which) = number() {
                    self.extend = matches!(which, 1.0 | 2.0);
                }
            }
            b"w" => {
                if let Some(width) = number().filter(|v| *v >= 0.) {
                    self.radius = width / 2.;
                }
            }
            b"gs" => {
                let Some(entry) = cmd.last_name().and_then(|name| named(doc, res, b"ExtGState", name)) else {
                    return;
                };
                let Some(dict) = entry.as_dict() else {
                    return;
                };
                let get = |key: &[u8]| field(doc, dict, key).and_then(|o| o.as_f64()).filter(|x| x.is_finite());
                if let Some(w) = get(b"LW").filter(|v| *v >= 0.) {
                    self.radius = w / 2.;
                }
                if let Some(v) = get(b"LC") {
                    self.extend = matches!(v, 1.0 | 2.0);
                }
                for (i, key) in [b"ca", b"CA"].into_iter().enumerate() {
                    if let Some(alpha) = get(key) {
                        self.opaque[i] = alpha >= 1.;
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn disabled_groups(doc: &Document) -> HashSet<ObjRef> {
    let mut value = doc.trailer().get(b"Root").map(|o| doc.resolve(o));
    for key in [b"OCProperties".as_slice(), b"D", b"OFF"] {
        value = value.as_deref().and_then(Object::as_dict).and_then(|d| field(doc, d, key));
    }
    value.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref).collect()
}

struct Interpreter<'a> {
    pdf: &'a Document,
    disabled: &'a HashSet<ObjRef>,
    blank: &'a HashSet<usize>,
    page: &'a Pieces,
    decoder: DecodeBudget,
    steps: usize,
    contours: usize,
    candidates: usize,
    callback: &'a mut dyn FnMut(FilledRect) -> Result<()>,
}

impl Interpreter<'_> {
    fn submit(&mut self, pen: &Pen, r: Box2, stroke: bool, at: Position) -> Result<()> {
        let rect = intersection(pen.window, r);
        if rect[0] < rect[2] && rect[1] < rect[3] {
            charge(&mut self.candidates, 1, 1 << 20, AuditError::TooManyComparisons)?;
            (self.callback)(FilledRect { rect, rgb: pen.colours[usize::from(stroke)], pos: at, glyph_source: pen.source.clone() })?;
        }
        Ok(())
    }

    fn draw(&mut self, mut path: Outline, pen: &mut Pen, at: Position, cmd: &[u8], visible: bool) -> Result<()> {
        if visible
            && pen.opaque[1]
            && matches!(cmd, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*")
            && let Some(rect) = path.marker(&pen.transform, 2. * pen.radius, pen.extend)
        {
            self.submit(pen, rect, true, at)?;
        }
        path.close();
        let clip = path.boundary();
        if visible && pen.opaque[0] && !matches!(cmd, b"n" | b"s" | b"S") {
            for r in path.finish(cmd.ends_with(b"*"), &mut self.contours)? {
                self.submit(pen, r, false, at)?;
            }
        }
        if let Some(c) = clip {
            pen.window = intersection(pen.window, c);
        }
        Ok(())
    }

    fn form(&mut self, scope: &Dict, name: &[u8], mut pen: Pen, depth: usize, at: Position) -> Result<()> {
        let Some(value) = named(self.pdf, scope, b"XObject", name) else { return Ok(()) };
        let Object::Stream(data) = &*value else { return Ok(()) };
        let dict = &data.dict;
        if field(self.pdf, dict, b"Subtype").as_deref().and_then(Object::as_name) != Some(b"Form")
            || dict.reference(b"OC").is_some_and(|id| self.disabled.contains(&id))
        {
            return Ok(());
        }
        if depth >= 32 {
            return Err(AuditError::TooDeep);
        }
        if !self.decoder.enter_form() {
            return Err(AuditError::TooManyForms);
        }
        if let Some(m) = array(self.pdf, dict, b"Matrix") {
            pen.transform = Matrix(m).then(&pen.transform);
        }
        if let Some(bounds) = array(self.pdf, dict, b"BBox") {
            pen.window = intersection(pen.window, pen.transform.bbox(ordered(bounds)));
        }
        let child = field(self.pdf, dict, b"Resources");
        let data = self.decoder.decode_strict(self.pdf, data)?;
        self.execute(&data, child.as_deref().and_then(Object::as_dict).unwrap_or(scope), pen, depth + 1, Some(at))
    }

    fn invisible(&self, op: &Op, scope: &Dict) -> bool {
        if self.disabled.is_empty() || op.name(0) != Some(b"OC") {
            return false;
        }
        let Some(prop) = op.operands.get(1) else {
            return false;
        };
        let group = if let Some(key) = prop.as_name() {
            field(self.pdf, scope, b"Properties").as_deref().and_then(Object::as_dict).and_then(|d| d.reference(key))
        } else {
            prop.as_ref()
        };
        group.is_some_and(|id| self.disabled.contains(&id))
    }

    fn execute(&mut self, data: &[u8], res: &Dict, mut pen: Pen, depth: usize, place: Option<Position>) -> Result<()> {
        let mut saves = Vec::new();
        let mut nesting = 0usize;
        let mut path = Outline::default();
        let mut text_start = 0;
        let mut text_clip = None;
        for (sequence, op) in ops(data).enumerate() {
            charge(&mut self.steps, 1, 2_000_000, AuditError::TooManyOps)?;
            let at = || place.unwrap_or_else(|| (self.page.pieces_of(&op).0, sequence));
            match op.op.as_slice() {
                b"q" => {
                    if saves.len() >= 65536 {
                        return Err(AuditError::TooManyOps);
                    }
                    saves.push(pen.clone());
                }
                b"Q" => {
                    if let Some(saved) = saves.pop() {
                        pen = saved;
                    }
                }
                b"m" | b"l" | b"v" | b"y" | b"c" | b"h" | b"re" | b"W" | b"W*" => path.add(&op, &pen.transform),
                b"n" | b"f" | b"f*" | b"F" | b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" => {
                    self.draw(std::mem::take(&mut path), &mut pen, at(), &op.op, nesting == 0)?;
                }
                b"BDC" | b"BMC" => {
                    if nesting > 0 || self.invisible(&op, res) {
                        nesting += 1;
                    }
                }
                b"EMC" => nesting = nesting.saturating_sub(1),
                b"Do" if nesting == 0 => {
                    if let Some(key) = op.last_name() {
                        self.form(res, key, pen.clone(), depth, at())?;
                    }
                }
                b"BT" => {
                    text_start = sequence;
                    text_clip = None;
                }
                b"Tj" | b"TJ" | b"'" | b"\"" if nesting == 0 && pen.mode >= 4 && (place.is_some() || !self.blank.contains(&sequence)) => {
                    let glyphs = |o: &Object| matches!(o,Object::String(s) if !s.bytes.is_empty());
                    if op.operands.last().is_some_and(|last| glyphs(last) || last.as_array().is_some_and(|a| a.iter().any(glyphs))) {
                        text_clip = Some(text_clip.unwrap_or(false) || pen.mode < 7);
                    }
                }
                b"ET" => {
                    if let Some(painted) = text_clip.take()
                        && place.is_none()
                    {
                        pen.source = Some(GlyphSource { operators: text_start..sequence + 1, painted });
                    }
                }
                _ => pen.adjust(self.pdf, res, &op),
            }
        }
        Ok(())
    }
}

pub(super) fn scan(
    doc: &Document,
    page: &Dict,
    disabled: &HashSet<ObjRef>,
    blanks: &HashSet<usize>,
    emit: &mut dyn FnMut(FilledRect) -> Result<()>,
) -> Result<()> {
    let Some(raw) = page.get(b"Contents") else { return Ok(()) };
    if matches!(raw, Object::Null) {
        return Ok(());
    }
    let contents = doc.resolve(raw);
    let mut decoder = DecodeBudget::page();
    let mut chunks = Vec::new();
    let mut read = |value: &Object| -> Result<()> {
        if let Object::Stream(s) = value {
            if chunks.len() >= 1 << 20 {
                return Err(AuditError::TooManyOps);
            }
            chunks.push(decoder.decode_strict(doc, s)?);
        } else {
            return Err(craft_pdf::cos::CosError::Filter("page contents must resolve to streams".into()).into());
        }
        Ok(())
    };
    if let Some(parts) = contents.as_array() {
        for part in parts {
            read(&doc.resolve(part))?;
        }
    } else {
        read(&contents)?;
    }
    let joined = Pieces::join(&chunks);
    drop(chunks);
    let resources = field(doc, page, b"Resources");
    let empty = Dict::new();
    let mut engine = Interpreter { pdf: doc, disabled, blank: blanks, page: &joined, decoder, steps: 0, contours: 0, candidates: 0, callback: emit };
    engine.execute(joined.data(), resources.as_deref().and_then(Object::as_dict).unwrap_or(&empty), Pen::default(), 0, None)
}

#[cfg(test)]
pub(super) fn filled_rects(doc: &Document, page: &Dict, blanks: &HashSet<usize>) -> Result<Vec<FilledRect>> {
    let mut all = vec![];
    scan(doc, page, &disabled_groups(doc), blanks, &mut |c| {
        all.push(c);
        Ok(())
    })?;
    Ok(all)
}
