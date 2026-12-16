//! Baya PDF bookmarks from structure, with a lazy cache of text by marked content.
use craft_pdf::cos::content::Op;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_pdf::cos::content::Matrix;
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use baya_pdf_fonts::pdf::Metrics;

use crate::alt::{page_content, standard, tree_root};

/// The most headings [`headings`] returns.
pub const MAX_HEADINGS: usize = 10_000;
const MAX_VISITS: usize = 1_000_000;
const MAX_DEPTH: usize = 256;
/// Characters kept of a heading's title.
const MAX_TITLE: usize = 256;

/// A heading element.
#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    /// The structure element (`None` for a direct element, which can't be referenced).
    pub obj: Option<ObjRef>,
    /// 1 for H1 … 6 for H6; a plain H takes the number of sections (Sect, Part, Art) around it.
    pub level: u8,
    pub title: String,
    /// 0-based page of its content.
    pub page: usize,
}

fn resource(doc: &Document, d: &Dict, k: &[u8]) -> Dict {
    d.get(k).and_then(|v| doc.resolve(v).as_dict().cloned()).unwrap_or_default()
}

#[derive(Clone, Copy, Default)]
struct Position {
    page: Option<ObjRef>,
    sections: u8,
}
struct Draft {
    heading: Heading,
    marks: Vec<(Option<ObjRef>, i64)>,
    fallback: Dict,
    pg: Option<ObjRef>,
}
enum Work {
    Visit(Object, Position),
    List(std::vec::IntoIter<Object>, Position),
    Finish,
}
fn clean(t: &str) -> Option<String> {
    let mut s = String::new();
    let mut spaced = false;
    let mut left = MAX_TITLE;
    for ch in t.chars() {
        if ch.is_whitespace() {
            spaced = !s.is_empty();
            continue;
        }
        if spaced {
            s.push(' ');
            spaced = false;
            left -= 1;
            if left == 0 {
                break;
            }
        }
        s.push(ch);
        left -= 1;
        if left == 0 {
            break;
        }
    }
    (!s.is_empty()).then_some(s)
}
pub fn headings(doc: &Document) -> Vec<Heading> {
    headings_with_truncation(doc).0
}
pub fn headings_with_truncation(doc: &Document) -> (Vec<Heading>, bool) {
    let Some(mut root) = tree_root(doc) else { return Default::default() };
    let Some(first) = root.remove(b"K") else { return Default::default() };
    let roles = resource(doc, &root, b"RoleMap");
    let pages = baya_pdf_model::pages(doc);
    let indexes: HashMap<_, _> = pages.iter().map(|p| p.obj).zip(0..).collect();
    let mut cache = HashMap::new();
    let mut remaining = 32usize << 20;
    let mut visits = MAX_VISITS;
    let mut open = vec![(0usize, Work::Visit(first, Position::default()))];
    let mut found = Vec::new();
    let mut cut = false;
    let mut seen = HashSet::new();
    let mut active: Option<Draft> = None;
    while let Some((depth, job)) = open.pop() {
        let (item, mut pos) = match job {
            Work::List(mut iter, at) => {
                if let Some(v) = iter.next() {
                    open.push((depth, Work::List(iter, at)));
                    open.push((depth, Work::Visit(v, at)));
                }
                continue;
            }
            Work::Finish => {
                let Some(Draft { mut heading, marks, fallback, pg }) = active.take() else { continue };
                let Some(&page) = pg.or_else(|| marks.iter().find_map(|t| t.0)).and_then(|r| indexes.get(&r)) else { continue };
                let mut declined = false;
                let mut read = |key: &[u8]| {
                    let src = doc.resolve(fallback.get(key)?);
                    let s = src.as_string()?;
                    if s.bytes.len() > remaining / 3 {
                        declined = true;
                        return None;
                    }
                    let t = s.to_text();
                    remaining -= s.bytes.len().max(t.len());
                    clean(&t)
                };
                let title = read(b"ActualText")
                    .or_else(|| {
                        let mut text = String::new();
                        for (p, n) in marks {
                            let index = p.and_then(|id| indexes.get(&id).copied()).unwrap_or(page);
                            let values = cache.entry(index).or_insert_with(|| mcid_texts(doc, &pages[index].dict));
                            if let Some(t) = values.get(&n) {
                                text.push_str(t);
                                text.push(' ');
                            }
                            if text.len() >= MAX_TITLE * 4 {
                                break;
                            }
                        }
                        clean(&text)
                    })
                    .or_else(|| read(b"Alt"))
                    .or_else(|| read(b"T"));
                if let Some(name) = title {
                    heading.title = name;
                    heading.page = page;
                    found.push(heading);
                } else {
                    cut |= declined;
                }
                continue;
            }
            Work::Visit(v, at) => (v, at),
        };
        if visits == 0 {
            cut = true;
            break;
        }
        visits -= 1;
        if depth > MAX_DEPTH {
            cut = true;
            continue;
        }
        let obj = item.as_ref();
        let item = if let Some(id) = obj {
            if !seen.insert(id) {
                continue;
            }
            (*doc.get(id)).clone()
        } else {
            item
        };
        let mut d = match item {
            Object::Array(a) => {
                open.push((depth + 1, Work::List(a.into_iter(), pos)));
                continue;
            }
            Object::Int(n) => {
                if let Some(draft) = &mut active {
                    draft.marks.push((pos.page, n));
                }
                continue;
            }
            Object::Dict(d) => d,
            _ => continue,
        };
        pos.page = d.reference(b"Pg").or(pos.page);
        if let Some(draft) = &mut active
            && d.name(b"Type") == Some(b"MCR")
        {
            if let Some(n) = d.get(b"MCID").and_then(|o| doc.resolve(o).as_int()) {
                draft.marks.push((pos.page, n));
            }
            continue;
        }
        let Some(tag) = d.name(b"S") else { continue };
        let role = standard(doc, &roles, tag);
        let kids = d.remove(b"K");
        if active.is_none() {
            let level = match role.as_slice() {
                b"H" => pos.sections.max(1),
                [b'H', n @ b'1'..=b'6'] => *n - b'0',
                b"Sect" | b"Part" | b"Art" => {
                    pos.sections = pos.sections.saturating_add(1);
                    0
                }
                _ => 0,
            };
            if level > 0 {
                if found.len() == MAX_HEADINGS {
                    cut = true;
                    break;
                }
                active = Some(Draft { heading: Heading { obj, level, title: String::new(), page: 0 }, marks: Vec::new(), pg: pos.page, fallback: d });
                open.push((depth, Work::Finish));
            }
        }
        if let Some(node) = kids {
            open.push((depth + 1, Work::Visit(node, pos)));
        }
    }
    (found, cut)
}

#[derive(Clone)]
struct Pen {
    face: Option<Rc<Metrics>>,
    world: Matrix,
    cursor: Matrix,
    baseline: Matrix,
    size: f64,
    scale: f64,
    leading: f64,
    word: f64,
    tracking: f64,
}
#[derive(Default)]
struct Fragment {
    value: String,
    end: Option<(f64, f64)>,
}
impl Pen {
    fn shift(&mut self, x: f64, y: f64) {
        self.baseline = Matrix::translate(x, y).then(&self.baseline);
        self.cursor = self.baseline;
    }
    fn gap(&self, end: (f64, f64)) -> bool {
        let [a, b, c, d, x, y] = self.cursor.then(&self.world).0;
        let Some(inv) = Matrix([a, b, c, d, 0., 0.]).invert() else { return true };
        let (dx, dy) = inv.apply(x - end.0, y - end.1);
        let width = self.size * self.scale;
        let dist = if width.is_sign_negative() { -dx } else { dx };
        !(-width.abs()..=width.abs() * 0.2).contains(&dist) || !dy.is_finite() || dy.abs() > self.size.abs() / 2.
    }
    fn show(&mut self, op: &Op, mut dest: Option<&mut Fragment>) {
        let Some(font) = &self.face else { return };
        let Some(last) = op.operands.last() else { return };
        let values = match last {
            Object::Array(list) => list.as_slice(),
            v => std::slice::from_ref(v),
        };
        for part in values {
            let Some(s) = part.as_string() else {
                let adjustment = part.as_f64().unwrap_or_default() * self.size * self.scale / (-1000.);
                self.cursor = Matrix::translate(adjustment, 0.).then(&self.cursor);
                continue;
            };
            for (code, len) in font.codes(&s.bytes) {
                if let Some(chunk) = dest.as_deref_mut()
                    && chunk.value.len() < MAX_TITLE * 4
                    && let Some(t) = font.text_of(code)
                {
                    if chunk.end.is_some_and(|e| self.gap(e)) && !chunk.value.is_empty() && !chunk.value.ends_with(' ') && !t.starts_with(' ') {
                        chunk.value.push(' ');
                    }
                    chunk.value.push_str(&t);
                }
                let pad = if font.is_space(code, len) { self.word } else { 0. };
                let dx = (self.tracking + font.width(code) * self.size + pad) * self.scale;
                self.cursor = Matrix::translate(dx, 0.).then(&self.cursor);
                if let Some(f) = dest.as_deref_mut() {
                    f.end = Some(self.cursor.then(&self.world).apply(0., 0.));
                }
            }
        }
    }
}

struct FontBook {
    fonts: Dict,
    loaded: HashMap<ObjRef, Rc<Metrics>>,
    lookup: HashMap<Vec<u8>, Rc<Metrics>>,
}
impl FontBook {
    fn fetch(&mut self, doc: &Document, name: &[u8]) -> Option<Rc<Metrics>> {
        if let Some(v) = self.lookup.get(name) {
            return Some(v.clone());
        }
        let raw = self.fonts.get(name)?;
        let mut key = raw.as_ref();
        let mut node = doc.resolve(raw);
        for _ in 0..16 {
            let Object::Ref(id) = *node else { break };
            key = Some(id);
            node = doc.get(id);
        }
        let face = if let Some(cached) = key.and_then(|k| self.loaded.get(&k)) {
            cached.clone()
        } else {
            let face = Rc::new(Metrics::from_dict(doc, node.as_dict()?));
            if let Some(id) = key {
                self.loaded.insert(id, face.clone());
            }
            face
        };
        self.lookup.insert(name.to_vec(), face.clone());
        Some(face)
    }
}

pub(crate) fn mcid_texts(doc: &Document, page: &Dict) -> HashMap<i64, String> {
    let res = resource(doc, page, b"Resources");
    let props = resource(doc, &res, b"Properties");
    let mut book = FontBook { fonts: resource(doc, &res, b"Font"), loaded: HashMap::new(), lookup: HashMap::new() };
    let mut pen = Pen {
        face: None,
        world: Matrix::IDENTITY,
        cursor: Matrix::IDENTITY,
        baseline: Matrix::IDENTITY,
        size: 0.,
        scale: 1.,
        leading: 0.,
        word: 0.,
        tracking: 0.,
    };
    let mut save = Vec::new();
    let mut extra = 0usize;
    let mut marks: Vec<Option<i64>> = vec![];
    let mut fragments: HashMap<i64, Fragment> = HashMap::new();
    let bytes = page_content(doc, page);
    for op in craft_pdf::cos::content::ops(&bytes) {
        crate::count_mark_reads(1);
        let id = marks.last().copied().flatten();
        let param = || op.num(0).unwrap_or_default();
        match op.op.as_slice() {
            b"BMC" | b"BDC" => {
                if marks.len() >= 65536 {
                    break;
                }
                let own = match op.operands.get(1) {
                    Some(Object::Dict(d)) => d.get(b"MCID").and_then(Object::as_int),
                    Some(Object::Name(n)) => resource(doc, &props, n).get(b"MCID").and_then(Object::as_int),
                    _ => None,
                };
                marks.push(own.or(id));
            }
            b"EMC" => {
                marks.pop();
            }
            b"q" => {
                if save.len() == 256 {
                    extra += 1;
                } else {
                    save.push(pen.clone());
                }
            }
            b"Q" => {
                if extra != 0 {
                    extra -= 1;
                } else if let Some(prior) = save.pop() {
                    pen = prior;
                }
            }
            b"BT" => {
                pen.baseline = Matrix::IDENTITY;
                pen.cursor = pen.baseline;
            }
            b"Tf" => {
                pen.face = op.name(0).and_then(|n| book.fetch(doc, n));
                pen.size = op.num(1).unwrap_or(pen.size);
            }
            b"Tm" => {
                if let Some(m) = op.nums() {
                    pen.baseline = Matrix(m);
                    pen.cursor = pen.baseline;
                }
            }
            b"cm" => {
                if let Some(m) = op.nums() {
                    pen.world = Matrix(m).then(&pen.world);
                }
            }
            b"Td" | b"TD" => {
                if let Some([x, y]) = op.nums() {
                    if op.op == b"TD" {
                        pen.leading = -y;
                    }
                    pen.shift(x, y);
                }
            }
            b"TL" => pen.leading = param(),
            b"Tz" => pen.scale = op.num(0).unwrap_or(100.) * 0.01,
            b"Tw" => pen.word = param(),
            b"Tc" => pen.tracking = param(),
            b"T*" | b"'" | b"\"" | b"Tj" | b"TJ" => {
                if op.op == b"\"" {
                    pen.word = op.num(0).unwrap_or(pen.word);
                    pen.tracking = op.num(1).unwrap_or(pen.tracking);
                }
                if !matches!(op.op.as_slice(), b"Tj" | b"TJ") {
                    pen.shift(0., -pen.leading);
                }
                if op.op != b"T*" {
                    pen.show(&op, id.map(|k| fragments.entry(k).or_default()));
                }
            }
            _ => (),
        }
    }
    fragments.into_iter().filter(|(_, v)| !v.value.is_empty()).map(|(id, s)| (id, s.value)).collect()
}
