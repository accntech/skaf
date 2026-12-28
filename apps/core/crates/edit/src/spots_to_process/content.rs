//! The content side: `cs`/`CS` and `sc`/`scn`/`SC`/`SCN` under a converted space become `k`/`K`,
//! through page content, forms, tiling patterns and annotation appearances, and paints whose
//! overprint does not survive are reported (ISO 32000-1 §8.6.7).
//!
//! A form is drawn with its caller's graphics state (§8.10.1), so a form drawn under different
//! colour states is not converted (see `units`). A page's content streams are parsed as the one
//! stream they are (§7.8.2). Only the operators that change are replaced: the rest of each stream
//! keeps its bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use craft_pdf::cos::content::{Op, Parsed, Pieces, parse, serialize_ops};
use craft_pdf::cos::{Dict, ObjRef, Object, Stream};

use super::reach::{Reach, gs_font, smask_group};
use super::units::{Unit, settle};
use super::{Painted, Spaces, SpotsConverted, Work, real, shading_key};
use crate::page_list;

/// Forms, patterns and appearances nest at most this deep.
const MAX_DEPTH: usize = 32;
/// Streams walked for one page and its appearances, counting a form once per time it is drawn.
const MAX_VISITS: usize = 4096;
/// `q` nesting tracked.
const MAX_SAVES: usize = 512;

/// The graphics state this rewrite tracks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct GState {
    /// The converted fill space, by index into `Spaces::conversions`.
    fill: Option<usize>,
    stroke: Option<usize>,
    /// `/OP`.
    op_stroke: bool,
    /// `/op`, or `/OP` when `/op` is absent (§8.6.7).
    op_fill: bool,
    /// The text rendering mode, `Tr` (§9.3.6).
    text_mode: u8,
    /// The `Tf` font is a Type 3 font, whose glyphs may set colours in the caller's space.
    type3: bool,
    /// The fill's shading pattern, when its shading is in a converted space.
    fill_shade: Option<Shade>,
    stroke_shade: Option<Shade>,
}

/// A shading pattern whose shading is in a converted space: the shading's index in
/// `Marks::shades`, and the overprint its own ExtGState sets (§8.7.4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shade {
    index: usize,
    over: Overprint,
}

/// The `/OP` and `/op` an ExtGState sets, `/op` taking `/OP` when absent (§8.6.7); `None` leaves
/// the current one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Overprint {
    stroke: Option<bool>,
    fill: Option<bool>,
}

impl Overprint {
    fn read(doc: &craft_pdf::cos::Document, d: &Dict) -> Self {
        let flag = |key: &[u8]| {
            let raw = doc.resolve(d.get(key)?);
            if let Object::Bool(on) = *raw { Some(on) } else { None }
        };
        let upper = flag(b"OP");
        Self { fill: flag(b"op").or(upper), stroke: upper }
    }
}

struct Rewriter<'a, 'd> {
    spaces: &'a mut Spaces<'d>,
    report: &'a mut SpotsConverted,
    active: Vec<ObjRef>,
    /// Streams walked in the current unit, counting a form once per time it is drawn.
    visits: usize,
    unit: Unit,
    /// Streams listed for the current unit without being walked.
    reach: Reach,
    /// The distinct rewrites kept so far for each stream, which units share instead of copying.
    kept: BTreeMap<ObjRef, Vec<Arc<Vec<u8>>>>,
    marks: Marks,
    /// Each distinct shading in a converted space, by its key, as its index in `Marks::shades`.
    shade_ids: BTreeMap<Vec<u8>, usize>,
    /// What each indirect pattern paints, and the shading index of each indirect shading, met,
    /// so a repeat is not read again.
    pattern_shades: BTreeMap<ObjRef, Option<Shade>>,
    shading_refs: BTreeMap<ObjRef, Option<usize>>,
}

/// An image, or a shading by its index in [`Marks::shades`], painted with overprint on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Mark {
    Image(ObjRef),
    Shade(usize),
}

/// Images and shadings painted in a converted space with overprint on, and the stream painting
/// each; reported once the object is converted.
#[derive(Default)]
pub(super) struct Marks {
    /// The key of each shading a mark names.
    shades: Vec<Vec<u8>>,
    painted: BTreeSet<(Mark, ObjRef)>,
}

impl Marks {
    /// The streams that painted something now in `done`, in mark order.
    pub(super) fn converted(self, done: &BTreeSet<Painted>) -> Vec<ObjRef> {
        let shades: BTreeSet<_> =
            self.shades.into_iter().enumerate().filter_map(|(i, key)| done.contains(&Painted::Shading(key)).then_some(i)).collect();
        self.painted
            .into_iter()
            .filter_map(|(mark, page)| {
                let yes = match mark {
                    Mark::Shade(i) => shades.contains(&i),
                    Mark::Image(id) => done.contains(&Painted::Image(id)),
                };
                yes.then_some(page)
            })
            .collect()
    }
}

/// Distinct rewrites kept for one stream: past two the units drawing it disagree whichever is
/// kept, so the bytes of later ones need not be.
const MAX_KEPT: usize = 2;

/// Rewrite every page's content and its annotations' appearances; the images and shadings that
/// streams paint with overprint on, for reporting once they are converted.
pub(super) fn rewrite_pages(spaces: &mut Spaces<'_>, work: &mut Work, report: &mut SpotsConverted) -> Marks {
    let doc = spaces.doc;
    let mut r = Rewriter {
        spaces,
        report,
        active: Vec::new(),
        visits: 0,
        unit: Unit::default(),
        reach: Reach::new(&Dict::new()),
        kept: BTreeMap::new(),
        marks: Marks::default(),
        shade_ids: BTreeMap::new(),
        pattern_shades: BTreeMap::new(),
        shading_refs: BTreeMap::new(),
    };
    let empty = Dict::new();
    let units = page_list(doc)
        .into_iter()
        .map(|page| {
            let resources = dict_at(doc, page.dict.get(b"Resources"));
            r.visits = 0;
            r.reach = Reach::new(&resources);
            r.unit = Unit { page: Some(page.obj), ..Default::default() };
            r.page(&page.dict, &resources);
            for appearance in appearances(doc, &page.dict) {
                r.form(appearance, &empty, GState::default(), 0);
            }
            std::mem::take(&mut r.unit)
        })
        .collect();
    for (id, (data, n)) in settle(units, &mut r.spaces.used, r.report) {
        r.report.paints += n;
        let object = doc.get(id);
        let Some(s) = work.objects.get(&id).unwrap_or(&object).as_dict() else {
            continue;
        };
        let mut dict = s.clone();
        for key in [b"Length".as_slice(), b"Filter", b"DecodeParms", b"DL"] {
            dict.remove(key);
        }
        work.objects.insert(id, Object::Stream(Stream::flate(dict, &data)));
    }
    r.marks
}

pub(super) fn dict_at(doc: &craft_pdf::cos::Document, o: Option<&Object>) -> Dict {
    o.map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).unwrap_or_default()
}

/// Every appearance stream of a page's annotations: `/N`, `/R` and `/D`, and their states.
fn appearances(doc: &craft_pdf::cos::Document, page: &Dict) -> Vec<ObjRef> {
    let list = page.get(b"Annots").map(|v| doc.resolve(v));
    let mut ids = Vec::new();
    for value in list.as_deref().and_then(Object::as_array).into_iter().flatten() {
        let annotation = doc.resolve(value);
        let appearance = annotation.as_dict().and_then(|d| d.get(b"AP")).map(|v| doc.resolve(v));
        for (_, item) in appearance.as_deref().and_then(Object::as_dict).into_iter().flat_map(Dict::iter) {
            let source = doc.resolve(item);
            match &*source {
                Object::Stream(_) => ids.extend(item.as_ref()),
                Object::Dict(states) => ids.extend(states.iter().filter_map(|(_, v)| v.as_ref())),
                _ => {}
            }
        }
    }
    ids
}

/// The entry `name` of resource category `kind`.
fn resource(doc: &craft_pdf::cos::Document, resources: &Dict, kind: &[u8], name: &[u8]) -> Option<Object> {
    match resources.get(kind)? {
        Object::Dict(d) => d.get(name).cloned(),
        o => doc.resolve(o).as_dict().and_then(|d| d.get(name).cloned()),
    }
}

impl Rewriter<'_, '_> {
    /// A page's content streams, parsed as one: an operator's operands may end one stream and
    /// its keyword start the next.
    fn page(&mut self, page: &Dict, resources: &Dict) {
        let doc = self.spaces.doc;
        let Some(content) = page.get(b"Contents") else {
            return;
        };
        let root = doc.resolve(content);
        let entries = root.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(content));
        let mut ids = Vec::with_capacity(entries.len());
        let mut buffers = Vec::with_capacity(entries.len());
        for entry in entries {
            let id = entry.as_ref();
            let bytes = id.and_then(|r| match &*doc.get(r) {
                Object::Stream(s) => s.decoded().ok(),
                _ => None,
            });
            if let Some((r, data)) = id.zip(bytes) {
                ids.push(r);
                buffers.push(data);
            } else {
                self.doubt(id, "a page's content cannot be read".into());
            }
        }
        if ids.is_empty() {
            return;
        }
        let pieces = Pieces::join(&buffers);
        let mut stack = vec![GState::default()];
        let edits = self.walk(&|op| ids.get(pieces.piece_of(op.span.start)).copied().unwrap_or(ids[0]), &pieces.parse(), resources, &mut stack, 0);
        if edits.is_empty() {
            for id in ids {
                self.record(id, None);
            }
            return;
        }
        let mut counts = vec![0; ids.len()];
        for (span, _) in &edits {
            if let Some(n) = counts.get_mut(pieces.piece_of(span.start)) {
                *n += 1;
            }
        }
        for ((id, old), (new, count)) in ids.into_iter().zip(buffers).zip(pieces.splice(edits).into_iter().zip(counts)) {
            self.record(id, (old != new).then_some((new, count)));
        }
    }

    /// Something that makes converting the current unit unsafe.
    fn doubt(&mut self, at: Option<ObjRef>, why: String) {
        let doubt = (at, why);
        if !self.unit.doubts.contains(&doubt) {
            self.unit.doubts.push(doubt);
        }
    }

    /// Keep a stream's rewrite; a different one for the same stream is a doubt.
    fn record(&mut self, at: ObjRef, bytes: Option<(Vec<u8>, usize)>) {
        let proposal = bytes.map(|(bytes, n)| (self.share(at, bytes), n));
        use std::collections::btree_map::Entry;
        match self.unit.streams.entry(at) {
            Entry::Vacant(slot) => {
                slot.insert(proposal);
            }
            Entry::Occupied(first) if *first.get() != proposal => self.doubt(Some(at), "it is drawn under different colour states".into()),
            _ => {}
        }
    }

    /// `new` as kept for `at`: an equal rewrite kept before, or these bytes, kept.
    fn share(&mut self, at: ObjRef, new: Vec<u8>) -> Arc<Vec<u8>> {
        let held = self.kept.entry(at).or_default();
        if let Some(same) = held.iter().find(|v| v.as_slice() == new.as_slice()) {
            return Arc::clone(same);
        }
        if held.len() == MAX_KEPT {
            return Arc::clone(&held[MAX_KEPT - 1]);
        }
        let item = Arc::new(new);
        held.push(Arc::clone(&item));
        item
    }

    /// A form, tiling pattern or appearance, drawn with `caller`'s state.
    fn form(&mut self, at: ObjRef, outer: &Dict, caller: GState, depth: usize) {
        if self.active.contains(&at) {
            return;
        }
        let refusal = if depth >= MAX_DEPTH {
            Some(format!("forms are drawn more than {MAX_DEPTH} deep"))
        } else {
            self.visits = self.visits.saturating_add(1);
            (self.visits > MAX_VISITS).then(|| format!("the page draws more than {MAX_VISITS} nested streams"))
        };
        let doc = self.spaces.doc;
        if let Some(why) = refusal {
            self.doubt(Some(at), why);
            self.reach.run(doc, &mut self.unit, at, outer);
            return;
        }
        let stream = doc.get(at);
        let Some((dict, bytes)) = (match &*stream {
            Object::Stream(s) => s.decoded().ok().map(|b| (&s.dict, b)),
            _ => None,
        }) else {
            self.doubt(Some(at), "its content cannot be read".into());
            self.unit.unresolved.insert(at);
            return;
        };
        let inherited = dict.get(b"Resources").map(|v| dict_at(doc, Some(v)));
        self.active.push(at);
        let edits = self.walk(&|_| at, &parse(&bytes), inherited.as_ref().unwrap_or(outer), &mut vec![caller], depth);
        self.active.pop();
        let rewrite = (!edits.is_empty()).then(|| (splice(&bytes, &edits), edits.len()));
        self.record(at, rewrite);
    }

    /// Walk one parsed stream; the replacements of the operators that change. `owner` gives the
    /// stream each operator is in.
    fn walk(&mut self, owner: &dyn Fn(&Op) -> ObjRef, parsed: &Parsed, resources: &Dict, stack: &mut Vec<GState>, depth: usize) -> Edits {
        let mut edits = Vec::new();
        if stack.is_empty() {
            stack.push(GState::default());
        }
        for op in &parsed.ops {
            let id = owner(op);
            let top = stack.len() - 1;
            if let Some((params, _)) = &op.inline {
                self.inline_image(id, params, resources, stack[top]);
                continue;
            }
            match op.op.as_slice() {
                b"q" if stack.len() == MAX_SAVES => {
                    self.doubt(Some(id), format!("its graphics state is saved more than {MAX_SAVES} deep, so its colours can't be followed"))
                }
                b"q" => stack.push(stack[top]),
                b"Q" => {
                    if top > 0 {
                        stack.pop();
                    }
                }
                _ => {
                    if let Some(new) = self.operator(id, op, resources, &mut stack[top], depth) {
                        edits.push((op.span.clone(), padded(&new)));
                    }
                }
            }
        }
        if let Some(op) = parsed.ops.first().filter(|_| parsed.ambiguous_images != 0) {
            self.doubt(Some(owner(op)), "an inline image in its content can't be read with certainty, so where its operators end is a guess".into());
        }
        edits
    }

    /// One operator other than `q`/`Q`: update `state`, and return its replacement when it is
    /// rewritten.
    fn operator(&mut self, at: ObjRef, op: &Op, resources: &Dict, state: &mut GState, depth: usize) -> Option<Op> {
        let code = op.op.as_slice();
        let stroke = code.first().is_some_and(u8::is_ascii_uppercase);
        let (channel, shade) = if stroke { (&mut state.stroke, &mut state.stroke_shade) } else { (&mut state.fill, &mut state.fill_shade) };
        match code {
            b"g" | b"rg" | b"k" | b"G" | b"RG" | b"K" => {
                *channel = None;
                *shade = None;
            }
            b"cs" | b"CS" => {
                *shade = None;
                *channel = self.set_space(at, op, resources);
                let id = (*channel)?;
                let initial = self.spaces.conversions.get(id)?.initial()?;
                self.unit.uses.insert(id);
                return Some(cmyk_op(initial, stroke));
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                if let Some(id) = *channel {
                    let output = self.set_colour(at, op, id, stroke)?;
                    self.unit.uses.insert(id);
                    return Some(output);
                }
                *shade = self.pattern(op, resources, depth);
            }
            b"gs" => self.ext_gstate(op, resources, state),
            b"Tf" => {
                state.type3 =
                    op.name(0).and_then(|name| resource(self.spaces.doc, resources, b"Font", name)).is_some_and(|v| self.select_font(&v, resources))
            }
            b"Tr" => state.text_mode = op.num(0).filter(|v| (0.0..=7.0).contains(v)).unwrap_or_default() as u8,
            b"Do" => self.xobject(at, op, resources, *state, depth),
            b"sh" => self.shading(at, op, resources, *state),
            _ => self.paint(at, op, *state),
        }
        None
    }

    /// `cs`/`CS`: the converted space it selects, if any.
    fn set_space(&mut self, at: ObjRef, op: &Op, resources: &Dict) -> Option<usize> {
        let doc = self.spaces.doc;
        let space = resource(doc, resources, b"ColorSpace", op.name(0)?)?;
        let o = doc.resolve(&space);
        let array = o.as_array().map(Vec::as_slice).unwrap_or_default();
        if !array.first().is_some_and(|v| doc.resolve(v).as_name() == Some(b"Pattern")) {
            return self.spaces.lookup(&space, Some(at), self.report);
        }
        if let Some(id) = array.get(1).and_then(|base| self.spaces.lookup(base, Some(at), self.report)) {
            self.report.refuse(Some(at), self.spaces.conversions[id].ink(), "an uncoloured pattern paints in it".into());
        }
        None
    }

    /// `sc`/`scn` under converted space `c`.
    fn set_colour(&mut self, at: ObjRef, op: &Op, c: usize, stroke: bool) -> Option<Op> {
        let conversion = self.spaces.conversions.get(c)?;
        let mut tints = [0.; super::MAX_COLORANTS];
        let colour = tints.get_mut(..op.operands.len()).and_then(|out| {
            for (dest, input) in out.iter_mut().zip(&op.operands) {
                *dest = input.as_f64()?;
            }
            conversion.cmyk(out)
        });
        let cmyk = if let Some(value) = colour {
            value
        } else {
            let initial = conversion.initial()?;
            self.report.refuse(
                Some(at),
                conversion.ink(),
                format!("a colour operator has {} operands it cannot use; it was given the initial colour", op.operands.len()),
            );
            initial
        };
        Some(cmyk_op(cmyk, stroke))
    }

    fn ext_gstate(&mut self, op: &Op, resources: &Dict, state: &mut GState) {
        let doc = self.spaces.doc;
        let entry = op.name(0).and_then(|name| resource(doc, resources, b"ExtGState", name)).map(|value| doc.resolve(&value));
        let Some(d) = entry.as_deref().and_then(Object::as_dict) else {
            return;
        };
        let Overprint { stroke, fill } = Overprint::read(doc, d);
        if let Some(v) = stroke {
            state.op_stroke = v;
        }
        if let Some(v) = fill {
            state.op_fill = v;
        }
        if let Some(value) = gs_font(doc, d) {
            state.type3 = self.select_font(&value, resources);
        }
        if let Some(group) = smask_group(doc, d) {
            self.reach.run(doc, &mut self.unit, group, resources);
        }
    }

    /// Whether `font` is a Type 3 font. Its glyphs are drawn, though not walked: they are listed
    /// with the font's resources, or else the page's and the caller's (§9.6.5).
    fn select_font(&mut self, font: &Object, resources: &Dict) -> bool {
        self.reach.select_font(self.spaces.doc, &mut self.unit, font, resources)
    }

    /// Note a fill or stroke that overprints in a converted colour, and doubt Type 3 text shown
    /// while a converted space is set: its glyphs may set colours in that space.
    fn paint(&mut self, at: ObjRef, op: &Op, state: GState) {
        let code = op.op.as_slice();
        let text = matches!(code, b"Tj" | b"TJ" | b"'" | b"\"");
        let (fill, stroke) = match code {
            b"S" | b"s" => (false, true),
            b"f" | b"f*" | b"F" => (true, false),
            b"B" | b"B*" | b"b" | b"b*" => (true, true),
            _ if text => match state.text_mode % 4 {
                0 => (true, false),
                1 => (false, true),
                2 => (true, true),
                _ => (false, false),
            },
            _ => return,
        };
        if fill {
            self.fill_overprinted(at, state);
        }
        if stroke {
            self.mark_channel(at, state.stroke.is_some(), state.op_stroke, state.stroke_shade.map(|s| (s.index, s.over.stroke)));
        }
        if text && state.type3 && (state.fill.is_some() || state.stroke.is_some()) {
            self.doubt(Some(at), "text in a Type 3 font is shown in a converted colour, and its glyphs may set colours in that space".into());
        }
    }

    /// A stencil mask in `at` paints the current fill colour (§8.9.6.2): note it as `paint` does a fill.
    fn fill_overprinted(&mut self, at: ObjRef, state: GState) {
        self.mark_channel(at, state.fill.is_some(), state.op_fill, state.fill_shade.map(|s| (s.index, s.over.fill)));
    }

    fn mark_channel(&mut self, at: ObjRef, converted: bool, overprint: bool, shade: Option<(usize, Option<bool>)>) {
        if overprint && converted && !self.unit.overprinted.contains(&at) {
            self.unit.overprinted.push(at);
        }
        if let Some((index, setting)) = shade
            && setting.unwrap_or(overprint)
        {
            self.marks.painted.insert((Mark::Shade(index), at));
        }
    }

    fn xobject(&mut self, at: ObjRef, op: &Op, resources: &Dict, state: GState, depth: usize) {
        let doc = self.spaces.doc;
        let id = op.name(0).and_then(|name| resource(doc, resources, b"XObject", name)).and_then(|value| value.as_ref());
        let Some(x) = id else {
            return;
        };
        let value = doc.get(x);
        let Object::Stream(s) = &*value else {
            return;
        };
        match s.dict.name(b"Subtype") {
            Some(b"Form") => self.form(x, resources, state, depth + 1),
            Some(b"Image") if stencil(doc, &s.dict, b"ImageMask") => self.fill_overprinted(at, state),
            Some(b"Image") => {
                if let Some(image) = s.dict.get(b"ColorSpace").and_then(|v| self.image_space_holder(x, v))
                    && state.op_fill
                {
                    self.marks.painted.insert((Mark::Image(image), at));
                }
            }
            _ => {}
        }
    }

    /// The object that holds the colour space `cs` of image `x` once it is converted: the image
    /// itself for a spot space, the space's own object (or the image, when direct) for an `Indexed`
    /// space over one; `None` for any other space.
    fn image_space_holder(&mut self, x: ObjRef, cs: &Object) -> Option<ObjRef> {
        if self.spaces.lookup(cs, Some(x), self.report).is_some() {
            return Some(x);
        }
        let object = self.spaces.doc.resolve(cs);
        let [tag, base, ..] = object.as_array()?.as_slice() else {
            return None;
        };
        if self.spaces.doc.resolve(tag).as_name() == Some(b"Indexed") && self.spaces.lookup(base, Some(x), self.report).is_some() {
            Some(cs.as_ref().unwrap_or(x))
        } else {
            None
        }
    }

    fn shading(&mut self, at: ObjRef, op: &Op, resources: &Dict, state: GState) {
        let object = op.name(0).and_then(|key| resource(self.spaces.doc, resources, b"Shading", key));
        if let Some(index) = self.shade_of(object.as_ref())
            && state.op_fill
        {
            self.marks.painted.insert((Mark::Shade(index), at));
        }
    }

    /// [`Self::shade_index`] of shading `s`, found once per indirect shading.
    fn shade_of(&mut self, s: Option<&Object>) -> Option<usize> {
        let value = s?;
        let id = value.as_ref();
        if let Some(hit) = id.and_then(|r| self.shading_refs.get(&r)) {
            return *hit;
        }
        let resolved = self.spaces.doc.resolve(value);
        let found = resolved.as_dict().and_then(|d| self.shade_index(d));
        if let Some(id) = id {
            self.shading_refs.insert(id, found);
        }
        found
    }

    /// The index of shading `d` in `Marks::shades` when its space is converted: the one place a
    /// shading is keyed, met once per indirect pattern or shading.
    fn shade_index(&mut self, d: &Dict) -> Option<usize> {
        self.spaces.lookup(d.get(b"ColorSpace")?, None, self.report)?;
        let index = self.shade_ids.entry(shading_key(d)).or_insert_with_key(|key| {
            let id = self.marks.shades.len();
            self.marks.shades.push(key.clone());
            id
        });
        Some(*index)
    }

    /// `scn` naming a pattern: walk a tiling pattern's cell. A shading pattern whose shading is in
    /// a converted space gives that shading and the overprint the pattern sets (§8.7.4.3).
    fn pattern(&mut self, op: &Op, resources: &Dict, depth: usize) -> Option<Shade> {
        let doc = self.spaces.doc;
        let pattern = resource(doc, resources, b"Pattern", op.last_name()?)?;
        let id = pattern.as_ref();
        if let Some(cached) = id.and_then(|r| self.pattern_shades.get(&r)) {
            return *cached;
        }
        let source = doc.resolve(&pattern);
        if let Some(r) = id
            && matches!(&*source, Object::Stream(_))
        {
            self.form(r, resources, GState::default(), depth + 1);
            return None;
        }
        let hit = source.as_dict().and_then(|d| {
            let gs = d.get(b"ExtGState").map(|x| doc.resolve(x));
            let over = gs.as_deref().and_then(Object::as_dict).map_or_else(Overprint::default, |g| Overprint::read(doc, g));
            self.shade_of(d.get(b"Shading")).map(|index| Shade { index, over })
        });
        if let Some(r) = id {
            self.pattern_shades.insert(r, hit);
        }
        hit
    }

    /// An inline image in a converted space is refused: its samples are part of the content.
    fn inline_image(&mut self, at: ObjRef, params: &Dict, resources: &Dict, state: GState) {
        let doc = self.spaces.doc;
        if [b"IM".as_slice(), b"ImageMask"].iter().any(|key| stencil(doc, params, key)) {
            self.fill_overprinted(at, state);
            return;
        }
        let Some(value) = params.get(b"CS").or_else(|| params.get(b"ColorSpace")) else { return };
        let bound;
        let cs = if let Some(name) = value.as_name() {
            bound = resource(doc, resources, b"ColorSpace", name);
            let Some(v) = &bound else {
                return;
            };
            v
        } else {
            value
        };
        if let Some(id) = self.spaces.lookup(cs, Some(at), self.report) {
            self.report.refuse(Some(at), self.spaces.conversions[id].ink(), "an inline image paints in it; its samples were not converted".into());
        }
    }
}

/// Whether `key` of an image dictionary is `true`: the image is a stencil mask.
fn stencil(doc: &craft_pdf::cos::Document, d: &Dict, key: &[u8]) -> bool {
    matches!(d.get(key).map(|o| doc.resolve(o)).as_deref(), Some(Object::Bool(true)))
}

/// `c m y k k`, or `K` for a stroke.
fn cmyk_op(cmyk: [f64; 4], stroke: bool) -> Op {
    Op::new(if stroke { "K" } else { "k" }, cmyk.iter().map(|v| real(*v)).collect())
}

/// `op` written between spaces, so it can't run into the tokens around it.
fn padded(op: &Op) -> Vec<u8> {
    let content = serialize_ops(std::slice::from_ref(op));
    [b" ".as_slice(), content.trim_ascii(), b" "].concat()
}

/// Replacements of byte ranges, in stream order.
type Edits = Vec<(Range<usize>, Vec<u8>)>;

/// `data` with each range replaced; `edits` are in stream order and don't overlap.
fn splice(data: &[u8], edits: &[(Range<usize>, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut cursor = 0;
    for (range, bytes) in edits {
        let Some(prefix) = data.get(cursor..range.start) else {
            continue;
        };
        if range.end > data.len() || range.end < range.start {
            continue;
        }
        out.extend(prefix);
        out.extend(bytes);
        cursor = range.end;
    }
    out.extend(&data[cursor..]);
    out
}
