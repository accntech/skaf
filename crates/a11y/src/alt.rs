//! Baya PDF structure traversal, figure measurement and validated artifact edits.
use craft_pdf::cos::{
    CosError,
    content::{Op, Pieces},
};
use std::collections::{HashMap, HashSet};

use craft_pdf::cos::content::Matrix;
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, PdfString, Stream};

/// A Figure element (after the role map).
#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    pub obj: ObjRef,
    /// 0-based page of its content.
    pub page: Option<usize>,
    pub alt: Option<String>,
    /// Where its content is drawn, in user space (images, forms and paths it marks).
    pub bbox: Option<[f64; 4]>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum AltError {
    #[error("the document has no tags")]
    Untagged,
    #[error("object {0} is not a figure")]
    NotAFigure(u32),
    #[error("the tag has child structure elements; mark a leaf tag instead")]
    HasChildren,
    #[error("this action does not support form streams, annotation or object references, other pages or invalid content references")]
    UnsupportedContent,
    #[error("the page has more content than can be edited")]
    TooLarge,
    #[error("the figure's content may be in a damaged or unreadable content stream, or after the damage, so nothing was changed")]
    Damaged,
    #[error("{0}")]
    Cos(#[from] craft_pdf::cos::CosError),
}

/// Why a structure tag cannot safely become an artifact.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ArtifactError {
    #[error("the document has no tags")]
    Untagged,
    #[error("object {0} is not a reachable indirect structure tag")]
    NotATag(u32),
    #[error("the tag has child structure elements; mark a leaf tag instead")]
    HasChildren,
    #[error("the tag has no direct marked content")]
    NoMarkedContent,
    #[error("this action does not support form streams, annotation or object references, other pages or invalid content references")]
    UnsupportedContent,
    #[error("the tag has no page")]
    NoPage,
    #[error("the tag's marked content was not found on its page")]
    ContentNotFound,
    #[error("the tag has no removable structure-tree parent")]
    NoParent,
    #[error("the parent must list the tag exactly once")]
    AmbiguousParent,
    #[error("couldn't update the parent tree: {0}")]
    ParentTree(String),
    #[error("the page has more content than can be edited")]
    TooLarge,
    #[error("the tag's marked content may be in a damaged or unreadable content stream, or after the damage, so nothing was changed")]
    Damaged,
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
}

pub(crate) struct Element {
    pub object: ObjRef,
    pub dict: Dict,
    pub page: Option<ObjRef>,
    pub parent: Option<ObjRef>,
    pub depth: usize,
}

fn dictionary(doc: &Document, d: &Dict, key: &[u8]) -> Option<Dict> {
    doc.resolve(d.get(key)?).as_dict().cloned()
}
pub(crate) fn tree_root(doc: &Document) -> Option<Dict> {
    dictionary(doc, doc.get(doc.root()?).as_dict()?, b"StructTreeRoot")
}

pub(crate) fn standard(doc: &Document, map: &Dict, name: &[u8]) -> Vec<u8> {
    let mut role = name.to_owned();
    if map.iter().next().is_none() {
        return role;
    }
    let mut left = 12;
    while left > 0 && !crate::structure::is_standard(&role) {
        let Some(next) = map.get(&role).map(|o| doc.resolve(o)) else { break };
        let Some(alias) = next.as_name().filter(|&s| s != role) else { break };
        role.clear();
        role.extend_from_slice(alias);
        left -= 1;
    }
    role
}

#[derive(Default, Clone, Copy)]
struct Branch {
    page: Option<ObjRef>,
    parent: Option<ObjRef>,
    depth: usize,
}
pub(crate) fn elements(doc: &Document) -> Vec<Element> {
    let Some(start) = tree_root(doc).and_then(|mut d| d.remove(b"K")) else { return Vec::new() };
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut path = vec![(vec![start].into_iter(), Branch::default())];
    for _ in 0..2_000_000 {
        let Some((level, ctx)) = path.last_mut() else { break };
        let Some(mut v) = level.next() else {
            path.pop();
            continue;
        };
        let mut link = None;
        let mut next = *ctx;
        while let Object::Ref(r) = v {
            if !seen.insert(r) || seen.len() > 1_000_000 {
                break;
            }
            v = (*doc.get(r)).clone();
            link = Some(r);
        }
        match v {
            Object::Array(a) => path.push((a.into_iter(), next)),
            Object::Dict(mut d) if d.contains(b"S") => {
                next.page = d.reference(b"Pg").or(next.page);
                let kids = if let Some(object) = link {
                    let k = d.get(b"K").cloned();
                    result.push(Element { object, dict: d, parent: next.parent, depth: next.depth, page: next.page });
                    next.parent = link;
                    next.depth += 1;
                    k
                } else {
                    d.remove(b"K")
                };
                match kids {
                    Some(Object::Array(a)) => path.push((a.into_iter(), next)),
                    Some(one) => path.push((vec![one].into_iter(), next)),
                    None => (),
                }
            }
            _ => (),
        }
    }
    result
}
/// Only page-local leaf content can be detached. Repeated references
/// are legal siblings, but never legal ancestors.
fn editable(doc: &Document, d: &Dict, page: Option<ObjRef>) -> Result<HashSet<i64>, ArtifactError> {
    use ArtifactError::{HasChildren, UnsupportedContent as Bad};
    let mut ids = HashSet::new();
    let Some(first) = d.get(b"K") else { return Ok(ids) };
    let mut todo = vec![(first.clone(), 0usize)];
    let mut remaining = 4096usize;
    while let Some((item, depth)) = todo.pop() {
        if depth > 64 {
            return Err(Bad);
        }
        remaining = remaining.checked_sub(1).ok_or(Bad)?;
        let id = match item {
            Object::Int(n) => n,
            Object::Ref(r) if r.generation == doc.generation(r.num) => {
                todo.push(((*doc.get(r)).clone(), depth + 1));
                continue;
            }
            Object::Array(a) if a.len() <= remaining.saturating_sub(todo.len()) => {
                todo.extend(a.into_iter().rev().map(|v| (v, depth + 1)));
                continue;
            }
            Object::Dict(m) => {
                if m.contains(b"S") {
                    return Err(HasChildren);
                }
                if m.name(b"Type") != Some(b"MCR") || m.contains(b"Stm") || m.contains(b"StmOwn") {
                    return Err(Bad);
                }
                if m.contains(b"Pg") && (page.is_none() || m.reference(b"Pg") != page) {
                    return Err(Bad);
                }
                m.get(b"MCID").and_then(Object::as_int).ok_or(Bad)?
            }
            _ => return Err(Bad),
        };
        if id < 0 {
            return Err(Bad);
        }
        ids.insert(id);
    }
    Ok(ids)
}
pub(crate) fn page_content(doc: &Document, page: &Dict) -> Vec<u8> {
    let mut allowance = DecodeBudget::page();
    page_content_within(doc, page, &mut allowance)
}
pub(crate) fn page_content_within(doc: &Document, page: &Dict, budget: &mut DecodeBudget) -> Vec<u8> {
    let Some(contents) = page.get(b"Contents") else { return vec![] };
    let mut streams = budget.decode_contents(doc, contents).into_iter().flatten();
    let Some(mut bytes) = streams.next() else { return vec![] };
    bytes.push(32);
    for buffer in streams {
        bytes.extend_from_slice(&buffer);
        bytes.push(32);
    }
    bytes
}
fn mcid(doc: &Document, props: &Dict, op: &Op) -> Option<i64> {
    if op.op != b"BDC" {
        return None;
    }
    let read = |d: &Dict| d.get(b"MCID").and_then(Object::as_int);
    match op.operands.get(1)? {
        Object::Name(n) => read(doc.resolve(props.get(n)?).as_dict()?),
        Object::Dict(d) => read(d),
        _ => None,
    }
}

type Bounds = [f64; 4];
fn include(slot: &mut Option<Bounds>, rect: Bounds) {
    if !rect.iter().all(|x| x.is_finite()) {
        return;
    }
    let area = slot.get_or_insert(rect);
    for i in 0..2 {
        area[i] = area[i].min(rect[i]);
        area[i + 2] = area[i + 2].max(rect[i + 2]);
    }
}
const UNIT: Bounds = [0., 0., 1., 1.];
fn extent(doc: &Document, targets: &Dict, op: &Op, m: Matrix) -> Option<Bounds> {
    let node = doc.get(targets.reference(op.name(0)?)?);
    if let Object::Stream(st) = node.as_ref()
        && st.dict.name(b"Subtype") == Some(b"Form")
    {
        let bb = doc.resolve(st.dict.get(b"BBox")?);
        let [x, y, right, top] = bb.as_array()?.as_slice() else { return None };
        let transform = st.dict.get(b"Matrix").and_then(|o| Matrix::from_operands(doc.resolve(o).as_array()?)).unwrap_or(Matrix::IDENTITY);
        return Some(transform.then(&m).bbox([x.as_f64()?, y.as_f64()?, right.as_f64()?, top.as_f64()?]));
    }
    Some(m.bbox(UNIT))
}
#[derive(Default)]
struct Nest {
    frames: Vec<(Option<i64>, Option<Bounds>)>,
    active: usize,
    result: HashMap<i64, Bounds>,
}
impl Nest {
    fn paint(&mut self, b: Bounds) {
        if let Some((_, bounds)) = self.frames.last_mut() {
            include(bounds, b);
        }
    }
    fn close(&mut self) {
        if let Some((id, bounds)) = self.frames.pop() {
            self.active -= usize::from(id.is_some());
            if let Some(area) = bounds {
                if let Some(key) = id {
                    let mut previous = self.result.get(&key).copied();
                    include(&mut previous, area);
                    self.result.insert(key, previous.unwrap_or(area));
                }
                self.paint(area);
            }
        }
    }
}
pub(crate) fn content_bboxes(doc: &Document, page: &Dict, ids: &HashSet<i64>) -> HashMap<i64, Bounds> {
    #[cfg(test)]
    crate::BOUNDS_PASSES.with(|c| c.set(c.get() + 1));
    let res = dictionary(doc, page, b"Resources").unwrap_or_default();
    let targets = dictionary(doc, &res, b"XObject").unwrap_or_default();
    let props = dictionary(doc, &res, b"Properties").unwrap_or_default();
    let mut scopes = Nest::default();
    let mut stack = vec![];
    let mut m = Matrix::IDENTITY;
    let mut path = None;
    let bytes = page_content(doc, page);
    for op in craft_pdf::cos::content::ops(&bytes) {
        crate::count_mark_reads(1);
        match op.op.as_slice() {
            b"q" => {
                if stack.len() == 65536 {
                    break;
                }
                stack.push(m);
            }
            b"Q" => m = stack.pop().unwrap_or(m),
            b"cm" => {
                if let Some(a) = op.nums() {
                    m = Matrix(a).then(&m);
                }
            }
            b"BMC" | b"BDC" => {
                if scopes.frames.len() == 65536 {
                    break;
                }
                let id = mcid(doc, &props, &op).filter(|n| ids.contains(n));
                scopes.active += usize::from(id.is_some());
                scopes.frames.push((id, None));
            }
            b"EMC" => scopes.close(),
            b"m" | b"l" | b"c" | b"v" | b"y" => {
                if let [.., x, y] = op.operands.as_slice()
                    && let (Some(x), Some(y)) = (x.as_f64(), y.as_f64())
                {
                    let (x, y) = m.apply(x, y);
                    include(&mut path, [x, y, x, y]);
                }
            }
            b"re" => {
                if let Some([x, y, w, h]) = op.nums() {
                    include(&mut path, m.bbox([x, y, x + w, y + h]));
                }
            }
            b"n" => path = None,
            b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" => {
                if let Some(rect) = path.take()
                    && scopes.active > 0
                {
                    scopes.paint(rect);
                }
            }
            b"BI" if scopes.active > 0 => scopes.paint(m.bbox(UNIT)),
            b"Do" if scopes.active > 0 => {
                if let Some(rect) = extent(doc, &targets, &op, m) {
                    scopes.paint(rect);
                }
            }
            _ => (),
        }
    }
    while !scopes.frames.is_empty() {
        scopes.close();
    }
    scopes.result
}

fn is_figure(doc: &Document, roles: &Dict, d: &Dict) -> bool {
    d.name(b"S").is_some_and(|s| standard(doc, roles, s) == b"Figure")
}
pub fn figures(doc: &Document) -> Vec<Figure> {
    let roles = tree_root(doc).and_then(|d| dictionary(doc, &d, b"RoleMap")).unwrap_or_default();
    let pages = baya_pdf_model::pages(doc);
    let positions: HashMap<_, _> = pages.iter().map(|p| p.obj).zip(0..).collect();
    let mut answers = Vec::new();
    let mut owners: HashMap<usize, HashMap<i64, Vec<usize>>> = HashMap::new();
    for Element { object, dict, page, .. } in elements(doc) {
        if !is_figure(doc, &roles, &dict) {
            continue;
        }
        let page = page.and_then(|p| positions.get(&p).copied());
        let alt = dict.get(b"Alt").and_then(|s| doc.resolve(s).as_string().map(PdfString::to_text));
        if let Some(index) = page
            && let Some(k) = dict.get(b"K")
        {
            let root = doc.resolve(k);
            let kids = root.as_array().map_or_else(|| std::slice::from_ref(root.as_ref()), Vec::as_slice);
            for kid in kids {
                let n = match doc.resolve(kid).as_ref() {
                    Object::Int(n) => *n,
                    Object::Dict(d) if d.name(b"Type") == Some(b"MCR") => {
                        let Some(n) = d.get(b"MCID").and_then(Object::as_int) else { continue };
                        n
                    }
                    _ => continue,
                };
                owners.entry(index).or_default().entry(n).or_default().push(answers.len());
            }
        }
        answers.push(Figure { obj: object, page, alt, bbox: None });
    }
    for (page, by_id) in owners {
        let wanted = by_id.keys().copied().collect();
        for (id, rect) in content_bboxes(doc, &pages[page].dict, &wanted) {
            if let Some(indices) = by_id.get(&id) {
                for &i in indices {
                    include(&mut answers[i].bbox, rect);
                }
            }
        }
    }
    answers
}
fn figure_dict(doc: &Document, id: ObjRef) -> Result<Dict, AltError> {
    let root = tree_root(doc).ok_or(AltError::Untagged)?;
    let roles = dictionary(doc, &root, b"RoleMap").unwrap_or_default();
    doc.get(id).as_dict().filter(|d| is_figure(doc, &roles, d)).cloned().ok_or(AltError::NotAFigure(id.num))
}
pub fn set_alt(doc: &mut Document, obj: ObjRef, alt: Option<&str>) -> Result<(), AltError> {
    figure_dict(doc, obj)?;
    let label = alt.unwrap_or_default().trim();
    doc.update_dict(obj, |d| {
        if label.is_empty() {
            d.remove(b"Alt");
        } else {
            d.set("Alt", Object::String(PdfString::text(label)));
        }
    })?;
    Ok(())
}
/// How much of a content stream decoded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Read {
    Whole,
    /// Damaged partway: the data is what decoded before the damage. What follows it is unknown,
    /// the syntax the later streams start in too.
    Damaged,
    /// Not at all (a filter this reader lacks, say): the data is empty.
    Unread,
}

/// A `/Contents` entry and, for a stream, the stream, its decoded data and how much of it decoded.
pub(crate) type DecodedStream = (Object, Option<(Stream, Vec<u8>, Read)>);

pub(crate) fn decode_page_streams(doc: &Document, page: &Dict) -> Option<Vec<DecodedStream>> {
    let Some(raw) = page.get(b"Contents") else { return Some(vec![]) };
    let object = doc.resolve(raw);
    let values = match object.as_ref() {
        Object::Array(a) => a.as_slice(),
        Object::Stream(_) => std::slice::from_ref(raw),
        _ => return Some(vec![]),
    };
    if values.len() > 1_000_000 {
        return None;
    }
    let mut budget = DecodeBudget::page();
    values
        .iter()
        .map(|entry| {
            let v = doc.resolve(entry);
            let Object::Stream(stream) = v.as_ref() else { return Some((entry.clone(), None)) };
            let (bytes, state) = match budget.decode_with_damage(doc, stream, usize::MAX) {
                Ok((data, false)) => (data, Read::Whole),
                Ok((data, true)) => (data, Read::Damaged),
                Err(_) if !budget.exhausted() => (vec![], Read::Unread),
                Err(_) => return None,
            };
            Some((entry.clone(), Some((stream.clone(), bytes, state))))
        })
        .collect()
}
pub(crate) fn write_streams(doc: &mut Document, page: ObjRef, streams: Vec<DecodedStream>, spliced: Vec<Vec<u8>>) -> Result<(), CosError> {
    let mut edits = spliced.into_iter();
    let mut output: Vec<_> = streams
        .into_iter()
        .map(|(original, decoded)| {
            let Some((mut s, old, _)) = decoded else { return original };
            let Some(bytes) = edits.next().filter(|b| b != &old) else { return original };
            for k in ["Filter", "Length", "DecodeParms"] {
                s.dict.remove(k.as_bytes());
            }
            Object::Ref(doc.add(Object::Stream(Stream::flate(s.dict, &bytes))))
        })
        .collect();
    let contents = if output.len() == 1 { output.remove(0) } else { Object::Array(output) };
    doc.update_dict(page, |d| d.set("Contents", contents))
}
/// Verify every change before touching any /Contents or /ParentTree slot.
fn detach_content(doc: &mut Document, page: &baya_pdf_model::Page, ids: &HashSet<i64>, obj: ObjRef, strict: bool) -> Result<(), ArtifactError> {
    use ArtifactError::{ContentNotFound, Damaged, TooLarge};
    let streams = decode_page_streams(doc, &page.dict).ok_or(TooLarge)?;
    let (buffers, states): (Vec<_>, Vec<_>) = streams.iter().filter_map(|(_, e)| e.as_ref().map(|(_, b, r)| (b.as_slice(), *r))).unzip();
    let parts = Pieces::join(&buffers);
    let props = dictionary(doc, &page.dict, b"Resources").and_then(|d| dictionary(doc, &d, b"Properties")).unwrap_or_default();
    let mut missing = ids.clone();
    let mut splices = vec![];
    let first_bad = states.iter().position(|r| *r == Read::Damaged).unwrap_or(states.len());
    for op in parts.parse().ops {
        let Some(n) = mcid(doc, &props, &op).filter(|n| ids.contains(n)) else { continue };
        let (lo, hi) = parts.pieces_of(&op);
        if hi > first_bad || states.get(lo..hi).is_none_or(|rs| rs.contains(&Read::Unread)) {
            return Err(Damaged);
        }
        missing.remove(&n);
        splices.push((op.span, b"/Artifact BMC".to_vec()));
    }
    if !missing.is_empty() {
        if states.iter().any(|v| *v != Read::Whole) {
            return Err(Damaged);
        }
        if strict {
            return Err(ContentNotFound);
        }
        if splices.is_empty() {
            return Ok(());
        }
    }
    let patched = parts.splice(splices);
    for (index, quality) in states.into_iter().enumerate() {
        if quality != Read::Whole && patched.get(index).map(Vec::as_slice) != buffers.get(index).copied() {
            return Err(Damaged);
        }
    }
    write_streams(doc, page.obj, streams, patched)?;
    if let Some(key) = page.dict.get(b"StructParents").and_then(|k| doc.resolve(k).as_int()) {
        clear_links(doc, key, obj).map_err(|err| ArtifactError::ParentTree(err.to_string()))?;
    }
    Ok(())
}

fn clear_links(doc: &mut Document, key: i64, tag: ObjRef) -> Result<(), CosError> {
    let Some(tree) = tree_root(doc).and_then(|d| d.reference(b"ParentTree")) else { return Ok(()) };
    let owner = doc.get(tree);
    let Some(source) = owner.as_dict().and_then(|d| d.get(b"Nums")) else { return Ok(()) };
    let Some(mut nums) = doc.resolve(source).as_array().cloned() else { return Ok(()) };
    let mut dirty = false;
    for pair in nums.as_chunks_mut::<2>().0 {
        if pair[0].as_int() != Some(key) {
            continue;
        }
        let Some(mut refs) = doc.resolve(&pair[1]).as_array().cloned() else { continue };
        for r in &mut refs {
            if r.as_ref() == Some(tag) {
                *r = Object::Null;
            }
        }
        if let Some(link) = pair[1].as_ref() {
            doc.set(link, Object::Array(refs));
        } else {
            pair[1] = Object::Array(refs);
            dirty = true;
        }
    }
    if dirty {
        doc.update_dict(tree, |d| d.set("Nums", Object::Array(nums)))?;
    }
    Ok(())
}
fn siblings(doc: &Document, parent: ObjRef, obj: ObjRef, strict: bool) -> Result<Object, ArtifactError> {
    let node = doc.get(parent);
    let k = node.as_dict().and_then(|d| d.get(b"K")).ok_or(ArtifactError::NoParent)?;
    if k.as_ref() == Some(obj) {
        return Ok(Object::Array(Vec::new()));
    }
    let mut kids = doc.resolve(k).as_array().cloned().ok_or(ArtifactError::NoParent)?;
    let before = kids.len();
    kids.retain(|k| k.as_ref() != Some(obj));
    if strict && kids.len() + 1 != before {
        return Err(ArtifactError::AmbiguousParent);
    }
    Ok(Object::Array(kids))
}
pub fn mark_decorative(doc: &mut Document, obj: ObjRef) -> Result<(), AltError> {
    let d = figure_dict(doc, obj)?;
    let pg = d.reference(b"Pg").or_else(|| elements(doc).into_iter().find(|e| e.object == obj)?.page);
    let ids = editable(doc, &d, pg).map_err(|e| match e {
        ArtifactError::HasChildren => AltError::HasChildren,
        _ => AltError::UnsupportedContent,
    })?;
    if !ids.is_empty() {
        let page = baya_pdf_model::pages(doc).into_iter().find(|p| Some(p.obj) == pg).ok_or(AltError::UnsupportedContent)?;
        detach_content(doc, &page, &ids, obj, false).map_err(|e| match e {
            ArtifactError::Cos(err) => AltError::Cos(err),
            ArtifactError::TooLarge => AltError::TooLarge,
            _ => AltError::Damaged,
        })?;
    }
    if let Some(parent) = d.reference(b"P")
        && let Ok(k) = siblings(doc, parent, obj, false)
    {
        doc.update_dict(parent, |d| d.set("K", k))?;
    }
    Ok(())
}
pub fn mark_tag_artifact(doc: &mut Document, obj: ObjRef) -> Result<(), ArtifactError> {
    use ArtifactError::*;
    tree_root(doc).ok_or(Untagged)?;
    let e = elements(doc).into_iter().find(|e| e.object == obj).ok_or(NotATag(obj.num))?;
    let ids = editable(doc, &e.dict, e.page)?;
    if ids.is_empty() {
        return Err(NoMarkedContent);
    }
    let page = baya_pdf_model::pages(doc).into_iter().find(|p| Some(p.obj) == e.page).ok_or(NoPage)?;
    let owner = e.parent.or_else(|| doc.get(doc.root()?).as_dict()?.reference(b"StructTreeRoot")).ok_or(NoParent)?;
    if e.dict.reference(b"P") != Some(owner) {
        return Err(NoParent);
    }
    let remaining = siblings(doc, owner, obj, true)?;
    detach_content(doc, &page, &ids, obj, true)?;
    doc.update_dict(owner, |d| d.set("K", remaining))?;
    doc.update_dict(obj, |d| {
        d.remove(b"P");
    })?;
    Ok(())
}
