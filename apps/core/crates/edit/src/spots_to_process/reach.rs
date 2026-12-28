//! Streams a unit may draw but does not walk, found from resources alone: forms and patterns,
//! soft-mask groups (ISO 32000-1 §11.6.5.2) and Type 3 glyphs (§9.6.5). A stream with no
//! `/Resources` uses the ones it inherits (§7.8.3), so what it reaches depends on them: it is
//! listed once per distinct inherited resources, a stream with its own once. A Type 3 font with no
//! `/Resources` has its glyphs listed under the page's resources (§9.6.5) and under its caller's,
//! which some readers use instead: listing more only refuses more.
//!
//! Work is capped per unit: each listing started and each resource entry and glyph met counts,
//! repeats included, and past [`MAX_REACHED`] the unit may draw any stream, which is a doubt on it.

use std::collections::BTreeSet;
use std::rc::Rc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object};

use super::content::dict_at;
use super::units::Unit;

/// Listings started and entries met for one unit; past this the unit may draw any stream.
const MAX_REACHED: usize = 4096;
/// Inherited resources told apart by value; past this each is taken as new.
const MAX_CONTEXTS: usize = 64;

/// Resources a listed stream inherits and which of them those are.
type Context = (Rc<Dict>, usize);
/// A stream to list, the resources it inherits and which of them those are.
type Item = (ObjRef, Context);

/// What one unit has listed so far.
pub(super) struct Reach {
    /// Streams with their own resources, listed.
    owned: BTreeSet<ObjRef>,
    /// Type 3 fonts with their own resources, their glyphs listed.
    fonts: BTreeSet<ObjRef>,
    /// Type 3 fonts without their own resources, their glyphs listed under these resources.
    bare: BTreeSet<(ObjRef, usize)>,
    /// Streams without their own resources, listed under these inherited resources.
    seen: BTreeSet<(ObjRef, usize)>,
    /// Resources whose entries are listed.
    expanded: BTreeSet<usize>,
    contexts: Vec<(Rc<Dict>, usize)>,
    /// The page's resources, which a Type 3 font without its own uses (§9.6.5).
    page: Context,
    next: usize,
    work: usize,
}

impl Reach {
    /// A unit whose page has resources `page`.
    pub(super) fn new(page: &Dict) -> Self {
        let page = (Rc::new(page.clone()), 0);
        Reach {
            owned: BTreeSet::new(),
            fonts: BTreeSet::new(),
            bare: BTreeSet::new(),
            seen: BTreeSet::new(),
            expanded: BTreeSet::new(),
            contexts: vec![page.clone()],
            page,
            next: 0,
            work: 0,
        }
    }

    /// List every stream `at` may draw, inheriting `outer`, as streams `unit` did not walk.
    pub(super) fn run(&mut self, doc: &Document, unit: &mut Unit, at: ObjRef, outer: &Dict) {
        if !self.owned.contains(&at) {
            self.listing(doc, unit, outer, |this, u, pending, scope| this.edge(u, pending, Some(at), &scope));
        }
    }

    /// Whether Type 3 font `at` has its own resources and its glyphs are listed already.
    pub(super) fn listed_font(&self, at: ObjRef) -> bool {
        self.fonts.contains(&at)
    }

    /// List the glyphs of Type 3 font `font` (object `at`, if indirect), selected by a stream
    /// whose resources are `outer`.
    pub(super) fn font(&mut self, doc: &Document, unit: &mut Unit, at: Option<ObjRef>, font: &Dict, outer: &Dict) {
        if unit.unbounded || at.is_some_and(|id| self.listed_font(id)) {
            return;
        }
        if self.charge(unit, at) {
            self.listing(doc, unit, outer, |this, u, pending, scope| this.glyphs(doc, u, pending, at, font, scope));
        }
    }

    pub(super) fn select_font(&mut self, doc: &Document, unit: &mut Unit, entry: &Object, outer: &Dict) -> bool {
        let id = entry.as_ref();
        if id.is_some_and(|r| self.listed_font(r)) {
            return true;
        }
        let raw = doc.resolve(entry);
        if let Some(font) = raw.as_dict().filter(|d| is_type3(d)) {
            self.font(doc, unit, id, font, outer);
            return true;
        }
        false
    }

    fn listing(
        &mut self,
        doc: &Document,
        unit: &mut Unit,
        outer: &Dict,
        collect: impl FnOnce(&mut Self, &mut Unit, &mut Vec<Item>, Context) -> bool,
    ) {
        if unit.unbounded {
            return;
        }
        let context = self.context(outer);
        let mut pending = Vec::new();
        if collect(self, unit, &mut pending, context) {
            self.drain(doc, unit, pending);
        }
    }

    /// A font's own resources as a new context, noting the font as listed; `None` when it has none.
    fn font_context(&mut self, doc: &Document, at: Option<ObjRef>, font: &Dict) -> Option<Context> {
        let own = font.get(b"Resources")?;
        self.fonts.extend(at);
        let id = self.fresh();
        Some((Rc::new(dict_at(doc, Some(own))), id))
    }

    /// Queue Type 3 font `font`'s glyphs under its own resources, or else under the page's and
    /// `caller`'s, each pair once per indirect font; `false` once past the cap.
    fn glyphs(&mut self, doc: &Document, unit: &mut Unit, todo: &mut Vec<Item>, at: Option<ObjRef>, font: &Dict, caller: Context) -> bool {
        let contexts = if let Some(own) = self.font_context(doc, at, font) {
            [Some(own), None]
        } else {
            let same = caller.1 == self.page.1;
            let mut consider = |ctx: Context| at.is_none_or(|r| self.bare.insert((r, ctx.1))).then_some(ctx);
            [consider(caller), (!same).then(|| consider(self.page.clone())).flatten()]
        };
        if contexts.iter().all(Option::is_none) {
            return true;
        }
        let procs = font.get(b"CharProcs").map(|v| doc.resolve(v));
        values(procs.as_deref()).all(|g| contexts.iter().flatten().all(|c| self.edge(unit, todo, g.as_ref(), c)))
    }

    /// List the queued streams and every stream they may draw.
    fn drain(&mut self, doc: &Document, unit: &mut Unit, mut todo: Vec<Item>) {
        while let Some((id, (dict, context))) = todo.pop() {
            unit.unresolved.insert(id);
            let object = doc.get(id);
            let Object::Stream(stream) = &*object else {
                continue;
            };
            let scope = if let Some(own) = stream.dict.get(b"Resources") {
                if !self.owned.insert(id) {
                    continue;
                }
                (Rc::new(dict_at(doc, Some(own))), self.fresh())
            } else {
                if !self.seen.insert((id, context)) {
                    continue;
                }
                (dict, context)
            };
            if !self.expand(doc, unit, &mut todo, &scope) {
                break;
            }
        }
    }

    /// Count one entry met and queue the stream it names, unless listed already; `false` once the
    /// unit's work is past the cap.
    fn edge(&mut self, unit: &mut Unit, todo: &mut Vec<Item>, at: Option<ObjRef>, ctx: &Context) -> bool {
        let allowed = self.charge(unit, at);
        if allowed && let Some(id) = at.filter(|r| !(self.owned.contains(r) || self.seen.contains(&(*r, ctx.1)))) {
            todo.push((id, ctx.clone()));
        }
        allowed
    }

    /// Count one step of work; past the cap the unit may draw any stream, so converting it would
    /// be unsafe.
    fn charge(&mut self, unit: &mut Unit, at: Option<ObjRef>) -> bool {
        if self.work < MAX_REACHED {
            self.work += 1;
            return true;
        }
        if !unit.unbounded {
            unit.unbounded = true;
            unit.doubts.push((at, "it may draw more streams through forms, patterns, soft masks or Type 3 glyphs than can be listed".into()));
        }
        false
    }

    /// The id of resources equal to `res`, or a new one.
    fn context(&mut self, res: &Dict) -> Context {
        if let Some(known) = self.contexts.iter().find(|(d, _)| d.as_ref() == res) {
            return known.clone();
        }
        let scope = (Rc::new(res.clone()), self.fresh());
        if self.contexts.len() != MAX_CONTEXTS {
            self.contexts.push(scope.clone());
        }
        scope
    }

    fn fresh(&mut self) -> usize {
        self.next = self.next.saturating_add(1);
        self.next
    }

    /// Queue the streams resources `ctx` let a stream draw, each inheriting them, once per
    /// resources; `false` once past the cap.
    fn expand(&mut self, doc: &Document, unit: &mut Unit, todo: &mut Vec<Item>, ctx: &Context) -> bool {
        if !self.expanded.insert(ctx.1) {
            return true;
        }
        for group in [b"XObject".as_slice(), b"Pattern", b"Font", b"ExtGState"] {
            let entries = ctx.0.get(group).map(|v| doc.resolve(v));
            for entry in values(entries.as_deref()) {
                match group {
                    b"Font" | b"ExtGState" => {
                        if !self.charge(unit, entry.as_ref()) {
                            return false;
                        }
                        if group == b"Font" {
                            if !self.font_glyphs(doc, unit, todo, entry, ctx) {
                                return false;
                            }
                            continue;
                        }
                        let value = doc.resolve(entry);
                        let Some(gs) = value.as_dict() else { continue };
                        if let Some(id) = smask_group(doc, gs)
                            && !self.edge(unit, todo, Some(id), ctx)
                        {
                            return false;
                        }
                        if let Some(font) = gs_font(doc, gs)
                            && !self.font_glyphs(doc, unit, todo, &font, ctx)
                        {
                            return false;
                        }
                    }
                    _ if !self.edge(unit, todo, entry.as_ref(), ctx) => return false,
                    _ => {}
                }
            }
        }
        true
    }

    /// Queue `font`'s glyphs when it is a Type 3 font not listed already; `false` once past the cap.
    fn font_glyphs(&mut self, doc: &Document, unit: &mut Unit, todo: &mut Vec<Item>, font: &Object, ctx: &Context) -> bool {
        if font.as_ref().is_some_and(|id| self.fonts.contains(&id)) {
            return true;
        }
        let value = doc.resolve(font);
        value.as_dict().filter(|d| is_type3(d)).is_none_or(|d| self.glyphs(doc, unit, todo, font.as_ref(), d, ctx.clone()))
    }
}

/// The values of a dictionary, or none.
fn values(o: Option<&Object>) -> impl Iterator<Item = &Object> {
    o.and_then(Object::as_dict).into_iter().flat_map(|d| d.iter().map(|(_, v)| v))
}

/// The transparency group of an ExtGState's soft mask.
pub(super) fn smask_group(doc: &Document, gs: &Dict) -> Option<ObjRef> {
    let mask = doc.resolve(gs.get(b"SMask")?);
    mask.as_dict()?.get(b"G").and_then(Object::as_ref)
}

/// The font an ExtGState's `/Font [font size]` selects (§8.4.5, Table 57).
pub(super) fn gs_font(doc: &Document, gs: &Dict) -> Option<Object> {
    gs.get(b"Font").map(|f| doc.resolve(f)).and_then(|f| f.as_array().and_then(|a| a.first().cloned()))
}

/// Whether a font dictionary is a Type 3 font's.
pub(super) fn is_type3(font: &Dict) -> bool {
    font.name(b"Subtype") == Some(b"Type3")
}
