//! Baya PDF streaming artifact planner. Reduce a balanced scope to a single span
//! when its content can be wrapped together. Barriers split runs as they arrive.
use std::collections::HashMap;
use std::ops::Range;

use craft_pdf::cos::content::{Op, Pieces};
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object};

use crate::untagged::Claims;

const OPEN: &[u8] = b"/Artifact BMC\n";
const CLOSE: &[u8] = b"\nEMC\n";
/// Pairs open at once.
const MAX_NESTING: usize = 256;
/// Forms drawn inside forms, as deep as the checker reads them.
const MAX_FORM_DEPTH: usize = 12;

/// The wraps for one page, and what was left.
#[derive(Debug, Default)]
pub(crate) struct Wraps {
    /// Insertions into the joined content, in ascending order.
    pub edits: Vec<(Range<usize>, Vec<u8>)>,
    pub sequences: usize,
    /// Content items the wraps cover.
    pub items: usize,
    /// Sequences with an `/MCID` the structure tree doesn't claim, left as they are.
    pub orphans: usize,
    /// Forms holding marked content with an `/MCID` beside unmarked content.
    pub mixed_forms: Vec<ObjRef>,
    /// Forms that could not be read in full, left as they are.
    pub unread_forms: Vec<ObjRef>,
    /// Untagged items whose operands and operator are in different content streams.
    pub split_items: usize,
    /// Paths begun in one content stream and painted or ended in a later one, outside tagged
    /// content and artifacts.
    pub split_paths: usize,
}
const ITEMS: &[&[u8]] = &[b"Tj", b"TJ", b"'", b"\"", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"S", b"s", b"sh", b"BI"];
/// Operators that build a path or set it as the clip (ISO 32000-1 §8.5.2, §8.5.4).
const PATH: &[&[u8]] = &[b"m", b"l", b"c", b"v", b"y", b"h", b"re", b"W", b"W*"];
/// Operators that end a path (§8.5.3).
const PATH_ENDS: &[&[u8]] = &[b"S", b"s", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"n"];

struct Scope {
    end: &'static [u8],
    start: usize,
    checkpoint: usize,
    protected: bool,
    blocked: bool,
    count: usize,
}
impl Scope {
    fn new(end: &'static [u8], start: usize, checkpoint: usize, protected: bool) -> Self {
        Self { end, start, checkpoint, protected, blocked: protected, count: 0 }
    }
}
enum Span {
    Safe(Range<usize>, usize),
    Boundary,
}
#[derive(Default)]
struct Run {
    begin: Option<(usize, usize)>,
    stop: usize,
    items: usize,
}
impl Run {
    fn finish(&mut self, out: &mut Wraps) {
        if let Some((at, _)) = self.begin.take()
            && self.items > 0
        {
            out.edits.extend([(at..at, OPEN.to_vec()), (self.stop..self.stop, CLOSE.to_vec())]);
            out.sequences += 1;
            out.items += self.items;
        }
        self.items = 0;
    }
}
#[derive(Clone, Copy, Default)]
struct Coverage {
    marked: bool,
    raw: bool,
    failed: bool,
}
fn dictionary(doc: &Document, owner: &Dict, k: &[u8]) -> Dict {
    owner.get(k).and_then(|v| doc.resolve(v).as_dict().cloned()).unwrap_or_default()
}
fn marker(doc: &Document, properties: &Dict, op: &Op) -> Option<Option<i64>> {
    if op.op != b"BDC" {
        return None;
    }
    let id = |dict: &Dict| dict.get(b"MCID").map(|o| doc.resolve(o).as_int());
    match op.operands.get(1)? {
        Object::Name(n) => id(doc.resolve(properties.get(n)?).as_dict()?),
        Object::Dict(d) => id(d),
        _ => None,
    }
}

struct Resources {
    names: Dict,
    props: Dict,
}
impl Resources {
    fn read(doc: &Document, d: &Dict) -> Option<Self> {
        let node = doc.resolve(d.get(b"Resources")?);
        let dict = node.as_dict()?;
        Some(Self { names: dictionary(doc, dict, b"XObject"), props: dictionary(doc, dict, b"Properties") })
    }
    fn target(&self, op: &Op) -> Option<ObjRef> {
        self.names.reference(op.name(0)?)
    }
}

/// Only form calls recurse. The active set fits within the form depth bound.
fn examine(doc: &Document, id: ObjRef, inherited: &Resources, covered: bool, stack: &mut Vec<ObjRef>, budget: &mut DecodeBudget) -> Coverage {
    let mut result = Coverage::default();
    if stack.contains(&id) {
        return result;
    }
    let value = doc.get(id);
    let Object::Stream(stream) = &*value else { return result };
    let Some(ty) = stream.dict.get(b"Subtype").map(|v| doc.resolve(v)) else { return result };
    match ty.as_name() {
        Some(b"Image" | b"Form") if stream.dict.contains(b"StructParent") => {
            result.marked = true;
            return result;
        }
        Some(b"Image") => {
            result.raw = !covered;
            return result;
        }
        Some(b"Form") => (),
        _ => return result,
    }
    if stack.len() >= MAX_FORM_DEPTH || !budget.enter_form() {
        result.failed = true;
        return result;
    }
    let Ok(data) = budget.decode(stream) else {
        result.failed = true;
        return result;
    };
    let local = Resources::read(doc, &stream.dict);
    let res = local.as_ref().unwrap_or(inherited);
    stack.push(id);
    let mut nesting = vec![covered];
    let mut parser = craft_pdf::cos::content::ops(&data);
    for op in parser.by_ref() {
        let hidden = nesting.last().copied().unwrap_or(covered);
        match op.op.as_slice() {
            b"BDC" | b"BMC" => {
                if nesting.len() > MAX_NESTING {
                    result.failed = true;
                    break;
                }
                let marked = marker(doc, &res.props, &op).is_some();
                result.marked |= marked;
                nesting.push(hidden || marked || op.name(0) == Some(b"Artifact"));
            }
            b"EMC" => {
                if nesting.len() == 1 {
                    result.failed = true;
                    break;
                }
                nesting.pop();
            }
            b"Do" => {
                if let Some(child) = res.target(&op) {
                    let c = examine(doc, child, res, hidden, stack, budget);
                    result.raw |= c.raw;
                    result.marked |= c.marked;
                    if c.failed {
                        result.failed = true;
                        break;
                    }
                }
            }
            cmd if !hidden && ITEMS.contains(&cmd) => result.raw = true,
            _ => (),
        }
    }
    result.failed |= nesting.len() != 1 || parser.skipped() != 0 || parser.ambiguous_images() != 0;
    stack.pop();
    result
}

pub(crate) struct Planner<'a> {
    doc: &'a Document,
    claims: &'a Claims,
    page: ObjRef,
    res: Resources,
    budget: DecodeBudget,
    objects: HashMap<ObjRef, Option<usize>>,
    out: Wraps,
}
impl<'a> Planner<'a> {
    pub(crate) fn new(doc: &'a Document, page: ObjRef, d: &Dict, claims: &'a Claims) -> Self {
        let res = Resources::read(doc, d).unwrap_or_else(|| Resources { names: Dict::new(), props: Dict::new() });
        Self { doc, claims, page, res, budget: DecodeBudget::page(), objects: HashMap::new(), out: Wraps::default() }
    }
    fn count(&mut self, op: &Op) -> Option<usize> {
        if op.op != b"Do" {
            return Some(usize::from(ITEMS.contains(&op.op.as_slice())));
        }
        let Some(id) = self.res.target(op) else { return Some(0) };
        *self.objects.entry(id).or_insert_with(|| {
            let state = examine(self.doc, id, &self.res, false, &mut vec![], &mut self.budget);
            if state.failed {
                self.out.unread_forms.push(id);
            } else if state.marked && state.raw {
                self.out.mixed_forms.push(id);
            }
            (!state.failed && !state.marked).then_some(usize::from(state.raw))
        })
    }
    pub(crate) fn plan(mut self, pieces: &Pieces, ops: &[Op]) -> Result<Wraps, String> {
        let mut spans = Vec::new();
        let mut scopes = vec![Scope::new(b"", 0, 0, false)];
        let mut path = None;
        for op in ops {
            let name = op.op.as_slice();
            let here = scopes.last_mut().ok_or("its content has no root")?;
            let mut protected = here.protected;
            let end: &[u8] = match name {
                b"q" => b"Q",
                b"BT" => b"ET",
                b"BX" => b"EX",
                b"BMC" | b"BDC" => {
                    if op.name(0) == Some(b"Artifact") {
                        protected = true;
                    } else if let Some(id) = marker(self.doc, &self.res.props, op) {
                        protected = true;
                        if !id.is_some_and(|n| self.claims.claims(self.page, n)) {
                            self.out.orphans += 1;
                        }
                    }
                    b"EMC"
                }
                b"Q" | b"EX" | b"ET" | b"EMC" => {
                    if here.end != name {
                        return Err(format!("its content operators don't pair up (an unmatched {})", String::from_utf8_lossy(name)));
                    }
                    let child = scopes.pop().ok_or("its content has no root")?;
                    let parent = scopes.last_mut().ok_or("its content operators don't pair up")?;
                    if parent.protected {
                        continue;
                    }
                    if child.blocked || pieces.piece_of(child.start) != pieces.piece_of(op.span.end.saturating_sub(1)) {
                        parent.blocked = true;
                        spans[child.checkpoint] = Span::Boundary;
                        spans.push(Span::Boundary);
                    } else {
                        parent.count += child.count;
                        spans.truncate(child.checkpoint);
                        spans.push(Span::Safe(child.start..op.span.end, child.count));
                    }
                    continue;
                }
                _ => b"",
            };
            if !end.is_empty() {
                if scopes.len() >= MAX_NESTING {
                    return Err(format!("its content nests more than {MAX_NESTING} levels deep"));
                }
                scopes.push(Scope::new(end, op.span.start, spans.len(), protected));
                spans.push(Span::Boundary);
                continue;
            }
            let piece = pieces.piece_of(op.span.start);
            if PATH.contains(&name) {
                path.get_or_insert(piece);
            }
            let last = pieces.piece_of(op.span.end.saturating_sub(1));
            let split = PATH_ENDS.contains(&name) && path.take().is_some_and(|first| first != last);
            if protected {
                continue;
            }
            if split {
                self.out.split_paths += 1;
            }
            let count = if split { None } else { self.count(op) };
            if piece == last
                && let Some(n) = count
            {
                here.count += n;
                spans.push(Span::Safe(op.span.clone(), n));
            } else {
                here.blocked = true;
                spans.push(Span::Boundary);
                self.out.split_items += count.unwrap_or_default();
            }
        }
        if scopes.len() != 1 {
            return Err("its content leaves a q, BT, BX or marked-content sequence open".into());
        }
        let mut run = Run::default();
        for token in spans {
            let Span::Safe(span, n) = token else {
                run.finish(&mut self.out);
                continue;
            };
            let piece = pieces.piece_of(span.start);
            if run.begin.is_some_and(|(_, prev)| prev != piece) {
                run.finish(&mut self.out);
            }
            run.begin.get_or_insert((span.start, piece));
            if n > 0 {
                run.items += n;
                run.stop = span.end;
            }
        }
        run.finish(&mut self.out);
        Ok(self.out)
    }
}
