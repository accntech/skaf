//! Edit a PDF ▸ Ungroup: draw a Form XObject's content in place of its `Do` (#2964, #3005).
//!
//! Text inside grouped Form artwork can't be edited, because editing rewrites only the page's own
//! content streams. Ungrouping copies the form's content into the page at the same place,
//! wrapped as `q <Matrix> cm <BBox> re W n … Q`, with the form's resources merged into a copy of
//! the page's under names that don't clash. Its text then edits like any other. The form object
//! itself is left alone, so another page or placement that draws it is unchanged. Each resource
//! name is read from the operand the renderer uses ([`resource_operand`]), so a surplus operand
//! before it changes neither the renaming nor the checks below.
//!
//! Drawing a form inline paints the same pixels unless the form is a transparency group whose
//! compositing differs from painting its parts one by one: a knockout group, a group that uses
//! a blend mode other than Normal inside, or a group drawn translucent, blended or under a soft
//! mask, or a group with a blending colour space (`/CS`) other than the page's: its contents
//! composite in that space and are then converted (ISO 32000-2 §11.6.6), inline they would
//! composite in the page's. Those are refused rather than changed, as is a form with resources
//! of its own whose `/DefaultGray`, `/DefaultRGB` or `/DefaultCMYK` differs from the page's, one
//! having it and the other not included (it remaps the device colours painted with it,
//! §8.6.5.6, and inline the page's resources apply), tagged form content (its structure link
//! would be lost) and content whose marked content or text objects don't balance (inlined, they
//! would change the scope of the page's own). A form in a layer (`/OC`) keeps its membership as `/OC … BDC … EMC`.
//!
//! A pattern's matrix maps pattern space to the default space of the content stream that uses it
//! (ISO 32000-2 §8.7.2): inside the form that is the form's space at the `Do`, on the page it is
//! the page's. So each pattern the form selects with `scn`/`SCN` is drawn from a copy whose
//! `/Matrix` also carries the form's placement; one that can't be copied that way is refused.
//!
//! Edit text's preparation of grouped text (`text::forms`) opens each placement with this same
//! code, and decides what to open from what [`Refusal`] and [`Ungrouped::shows_text`] say.

use std::collections::HashMap;

use craft_pdf::cos::content::{Matrix, Op, parse};
use craft_pdf::cos::{DecodeBudget, Dict, Document, Object};

use crate::EditError;

/// The largest form content ungrouped (decoded bytes): the page's own content cap is far above
/// any real form, and a bomb must not be copied into the page. Ungroup reads the form and what it
/// draws within one [`DecodeBudget`] of this size.
pub(crate) const MAX_FORM_BYTES: usize = 64 << 20;

/// Resource categories a content stream refers to by name (ISO 32000-2 §7.8.3, Table 34).
pub(crate) const CATEGORIES: [&[u8]; 7] = [b"Font", b"XObject", b"ExtGState", b"ColorSpace", b"Pattern", b"Shading", b"Properties"];

/// The `/ColorSpace` entries that remap device colours painted with the resources they are in
/// (ISO 32000-2 §8.6.5.6).
pub(crate) const DEFAULT_SPACES: [&[u8]; 3] = [b"DefaultGray", b"DefaultRGB", b"DefaultCMYK"];

/// The most distinct patterns one ungrouped form may select; each becomes a new object.
const MAX_MOVED_PATTERNS: usize = 256;

/// The most entries of one resource category merged: a form or page with more is refused.
const MAX_RESOURCES: usize = 4096;

/// The deepest `q` nesting a form's content may have.
const MAX_SAVES: usize = 4096;

/// What [`ungroup_ops`] gives back.
pub(crate) struct Ungrouped {
    /// The ops that draw the form inline.
    pub(crate) ops: Vec<Op>,
    /// The page resources with the form's merged in.
    pub(crate) resources: Dict,
    /// The pattern copies to add to the document, each under the name in the merged `/Pattern`
    /// dictionary that the ops already use.
    pub(crate) patterns: Vec<(Vec<u8>, Object)>,
    /// Whether the form shows text, in its own content or in a Form XObject it draws (at any
    /// depth [`MAX_NESTING`] allows). Text inside a tiling pattern or Type 3 glyph doesn't count:
    /// inlining the form doesn't make it editable. `None` when something it draws can't be read,
    /// is nested too deep, draws itself, or is past the reads or the decode budget allowed.
    pub(crate) shows_text: Option<bool>,
}

/// Why [`ungroup_ops`] left a placement grouped.
pub(crate) struct Refusal {
    pub(crate) error: EditError,
    /// The form itself is the reason (malformed, tagged, a knockout group, and so on), so every
    /// placement of it is refused the same way. Otherwise something about this placement or the
    /// page so far is: its translucency or matrix, the resources it would merge into (which grow
    /// as other groups are prepared), or the decode budget left.
    pub(crate) intrinsic: bool,
    /// The form's resources need renaming where it is drawn, and it draws something that would
    /// look them up by their old names. Names merged in for other forms can make the renaming
    /// unnecessary, which [`merges_without_renaming`] checks without reading the content.
    pub(crate) renaming: bool,
}

/// Ungroup the form drawn by the `Do` at `page_ops[at]` (the page's streams parsed as one, the
/// indexes `page_images` gives) from the page's `resources`. `page_space` is the page group's
/// blending colour space ([`page_blend_space`]). `placement` maps the form's space to the page's
/// default space at the `Do` (its `/Matrix`, then the CTM there). The form, and the forms and
/// patterns it draws, decode within `budget`.
pub(crate) fn ungroup_ops(
    doc: &Document,
    resources: &Dict,
    page_ops: &[Op],
    at: usize,
    page_space: Option<&Object>,
    placement: Matrix,
    budget: &mut DecodeBudget,
) -> Result<Ungrouped, Refusal> {
    let op = page_ops.get(at).filter(|op| op.is("Do")).ok_or_else(|| refuse("it is missing"))?;
    // The renderer draws a `Do`'s last operand, and the placement was read for its first
    // (`page_images`): with more than one they can be different forms.
    if op.operands.len() != 1 {
        return Err(refuse("it is drawn with an operand too many"));
    }
    let name = op.name(0).ok_or_else(|| refuse("it is missing"))?;
    let (translucent, open) = state_at(doc, resources, page_ops, at);
    // Inline, its clip would take in the page's unfinished path and its text objects would be
    // nested in the page's.
    if open {
        return Err(refuse("it is drawn inside an unfinished path or text object"));
    }
    let xobjects = resource_dict(doc, resources, b"XObject").ok_or_else(|| refuse("it is missing"))?;
    let form = xobjects.as_dict().and_then(|table| table.get(name)).ok_or_else(|| refuse("it is missing"))?;
    let source = doc.resolve(form);
    let Object::Stream(s) = source.as_ref() else { return Err(refuse("it is not a Form XObject")) };
    if !is_name(doc, &s.dict, b"Subtype", b"Form") {
        return Err(refuse("it is not a Form XObject"));
    }
    let bbox = s.dict.get(b"BBox").and_then(|value| array_numbers(doc, value)).ok_or_else(|| invalid("its bounding box is missing or unreadable"))?;
    let matrix =
        s.dict.get(b"Matrix").map(|value| array_numbers(doc, value).map(Matrix).ok_or_else(|| invalid("its matrix is unreadable"))).transpose()?;
    let own = resource_dict(doc, &s.dict, b"Resources");
    if s.dict.contains(b"Resources") && own.is_none() {
        return Err(invalid("its resources can't be read"));
    }
    let local = own.as_deref().and_then(Object::as_dict);
    let form_res = local.unwrap_or(resources);

    // A tagged form's content is a structure element's: drawn inline it would lose that link.
    if s.dict.get(b"StructParent").is_some() || s.dict.get(b"StructParents").is_some() {
        return Err(invalid("it is tagged content (Tags panel); edit its text in a copy without tags"));
    }
    let group_dict = resource_dict(doc, &s.dict, b"Group");
    if s.dict.get(b"Group").is_some() && group_dict.is_none() {
        return Err(invalid("its group dictionary can't be read"));
    }
    let group = group_dict.as_deref().and_then(Object::as_dict).filter(|g| is_name(doc, g, b"S", b"Transparency"));
    if let Some(group) = group {
        if group.get(b"K").is_some_and(|k| matches!(*doc.resolve(k), Object::Bool(true))) {
            return Err(invalid("it is a knockout transparency group"));
        }
        if translucent {
            return Err(refuse("it is a transparency group drawn translucent, blended or under a soft mask"));
        }
        // Its contents composite in its own colour space (ISO 32000-2 §11.6.6, Table 145 /CS);
        // inline they would composite in the page's.
        if let Some(cs) = group.get(b"CS")
            && !same_blend_space(doc, cs, page_space)
        {
            return Err(invalid("it is a transparency group that blends in a colour space of its own"));
        }
    }

    // Strictly: damaged data must not be copied in as a shorter form.
    let data = budget.decode_strict(doc, s).map_err(|e| refuse(&format!("its content can't be read ({e})")))?;
    let parsed = parse(&data);
    if parsed.skipped > 0 {
        return Err(invalid("its content has parts that can't be read"));
    }
    let mut ops = parsed.ops;
    // What it draws is read for text whether it is a group or not, and for blend modes only in a
    // group: without one, blending inside draws the same inline. The form itself is being read,
    // so drawing itself again is content that can't be checked.
    let mut walk =
        BlendWalk { path: form.as_ref().into_iter().collect(), known: HashMap::new(), reads: 0, budget, text: false, group: group.is_some() };
    let unchecked = blends_inside(doc, form_res, &ops, 0, &mut walk);
    if unchecked && group.is_some() {
        return Err(refuse("it is a transparency group with blend modes inside, or content inside that can't be checked"));
    }
    let shows_text = (!unchecked).then_some(walk.text);

    // A form's default colour space remaps its device colours (ISO 32000-2 §8.6.5.6); inline,
    // the page's resources are the current ones (§7.8.3).
    if own.is_some()
        && let Some((key, form_has)) = unshared_default_space(doc, form_res, resources)
    {
        let key = String::from_utf8_lossy(key);
        return Err(refuse(&if form_has {
            format!("it remaps its device colours with a /{key} the page doesn't share")
        } else {
            format!("the page's /{key} would remap its device colours, which it draws as they are")
        }));
    }

    let mut merge = MergePlan::build(doc, resources, local)?;
    if !merge.rename.is_empty() && ops.iter().any(|op| inherits_resources(doc, form_res, op, budget)) {
        return Err(Refusal { renaming: true, ..refuse("it draws a nested form, Type 3 font or pattern that uses its resources") });
    }
    let saved = merge.operators(&mut ops)?;
    let patterns = merge.overlay_patterns(doc, &mut ops, placement)?;
    let layer = s.dict.get(b"OC").map(|membership| merge.group_membership(doc, membership)).transpose()?;
    Ok(Ungrouped { ops: place_operators(ops, layer, matrix, bbox, saved), resources: merge.resources, patterns, shows_text })
}

fn refusal(why: &str, intrinsic: bool) -> Refusal {
    Refusal { error: EditError::Invalid(format!("this artwork can't be ungrouped: {why}")), intrinsic, renaming: false }
}

fn refuse(why: &str) -> Refusal {
    refusal(why, false)
}

fn invalid(why: &str) -> Refusal {
    refusal(why, true)
}

fn resource_dict(doc: &Document, parent: &Dict, key: &[u8]) -> Option<std::sync::Arc<Object>> {
    let value = doc.resolve(parent.get(key)?);
    value.as_dict()?;
    Some(value)
}

fn array_numbers<const N: usize>(doc: &Document, value: &Object) -> Option<[f64; N]> {
    let object = doc.resolve(value);
    let entries: &[Object; N] = object.as_array()?.as_slice().try_into().ok()?;
    let mut values = [0.0; N];
    for (out, entry) in values.iter_mut().zip(entries) {
        let value = doc.resolve(entry).as_f64()?;
        if !value.is_finite() {
            return None;
        }
        *out = value;
    }
    Some(values)
}

type RenamedCategories = HashMap<&'static [u8], HashMap<Vec<u8>, Vec<u8>>>;

struct MergePlan {
    resources: Dict,
    rename: RenamedCategories,
}

impl MergePlan {
    fn build(doc: &Document, page: &Dict, own: Option<&Dict>) -> Result<Self, Refusal> {
        let mut plan = Self { resources: page.clone(), rename: HashMap::new() };
        let Some(own) = own else { return Ok(plan) };
        for category in CATEGORIES {
            let Some(source) = resource_dict(doc, own, category) else { continue };
            let Some(source) = source.as_dict() else { continue };
            if source.len() > MAX_RESOURCES {
                return Err(invalid("too many resources"));
            }
            let mut target = crate::place::copied_dict(doc, page, category);
            if target.len() > MAX_RESOURCES {
                return Err(refuse("too many resources"));
            }
            let mut category_names = HashMap::new();
            let mut next = 0u32;
            for (name, object) in source.iter() {
                if category == b"ColorSpace" && DEFAULT_SPACES.contains(&name.as_slice()) || target.get(name) == Some(object) {
                    continue;
                }
                if target.len() == MAX_RESOURCES {
                    return Err(refuse("too many resources"));
                }
                let key = fresh_resource_name("PCUg", &mut next, |key| target.contains(key) || source.contains(key))?;
                target.set(key.clone(), object.clone());
                category_names.insert(name.clone(), key);
            }
            plan.resources.set(category.to_vec(), Object::Dict(target));
            if !category_names.is_empty() {
                plan.rename.insert(category, category_names);
            }
        }
        Ok(plan)
    }

    fn operators(&self, ops: &mut [Op]) -> Result<usize, Refusal> {
        let (mut states, mut marked, mut text) = (0usize, 0usize, false);
        for op in ops {
            match op.op.as_slice() {
                b"BDC" | b"BMC" => marked += 1,
                b"EMC" => marked = marked.checked_sub(1).ok_or_else(|| invalid("its content ends marked content it didn't begin"))?,
                b"BT" if text => return Err(invalid("its content begins a text object inside another")),
                b"BT" => text = true,
                b"ET" if !text => return Err(invalid("its content ends a text object it didn't begin")),
                b"ET" => text = false,
                b"q" if states >= MAX_SAVES => return Err(invalid("its graphics states are nested too deeply")),
                b"q" => states += 1,
                b"Q" => states = states.checked_sub(1).ok_or_else(|| invalid("its content restores more graphics states than it saves"))?,
                _ => {}
            }
            let operand = resource_operand(op).map_err(|Unreadable| invalid("its content selects a resource with operands that can't be read"))?;
            if let Some((category, index)) = operand
                && let Some(names) = self.rename.get(category)
                && let Some(Object::Name(name)) = op.operands.get_mut(index)
                && let Some(fresh) = names.get(name)
            {
                name.clone_from(fresh);
            }
            if let Some((inline, _)) = &mut op.inline
                && let Some(colours) = self.rename.get(b"ColorSpace".as_slice())
            {
                for key in [b"CS".as_slice(), b"ColorSpace"] {
                    if let Some(fresh) = inline.name(key).and_then(|name| colours.get(name)) {
                        inline.set(key.to_vec(), Object::Name(fresh.clone()));
                    }
                }
            }
        }
        if marked != 0 || text {
            return Err(invalid("its content leaves marked content or a text object open"));
        }
        Ok(states)
    }

    fn overlay_patterns(&mut self, doc: &Document, ops: &mut [Op], placement: Matrix) -> Result<Vec<(Vec<u8>, Object)>, Refusal> {
        if placement == Matrix::IDENTITY {
            return Ok(Vec::new());
        }
        let mut table = crate::place::copied_dict(doc, &self.resources, b"Pattern");
        let mut remapped = HashMap::new();
        let mut copies = Vec::new();
        let mut budget = MAX_FORM_BYTES;
        let mut next = 0u32;
        for op in ops {
            let Ok(Some((b"Pattern", index))) = resource_operand(op) else { continue };
            let Some(Object::Name(name)) = op.operands.get_mut(index) else { continue };
            let Some(entry) = table.get(name) else { continue };
            match remapped.entry(name.clone()) {
                std::collections::hash_map::Entry::Occupied(entry) => name.clone_from(entry.get()),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    if copies.len() >= MAX_MOVED_PATTERNS {
                        return Err(refuse("it paints with too many patterns"));
                    }
                    let copy = moved_pattern(doc, entry, placement).ok_or_else(|| refuse("it paints with a pattern whose position can't be kept"))?;
                    if let Object::Stream(stream) = &copy {
                        budget = budget.checked_sub(stream.raw.len()).ok_or_else(|| refuse("its pattern copies would be too large"))?;
                    }
                    let fresh = fresh_resource_name("PCUgPat", &mut next, |key| table.contains(key))?;
                    table.set(fresh.clone(), Object::Null);
                    name.clone_from(&fresh);
                    slot.insert(fresh.clone());
                    copies.push((fresh, copy));
                }
            }
        }
        if !copies.is_empty() {
            self.resources.set(b"Pattern".to_vec(), Object::Dict(table));
        }
        Ok(copies)
    }

    fn group_membership(&mut self, doc: &Document, membership: &Object) -> Result<Vec<u8>, Refusal> {
        let mut props = crate::place::copied_dict(doc, &self.resources, b"Properties");
        if let Some((key, _)) = props.iter().find(|(_, value)| *value == membership) {
            return Ok(key.clone());
        }
        let name = fresh_resource_name("PCUgOC", &mut 0, |key| props.contains(key))?;
        props.set(name.clone(), membership.clone());
        self.resources.set(b"Properties".to_vec(), Object::Dict(props));
        Ok(name)
    }
}

fn fresh_resource_name(prefix: &str, last: &mut u32, occupied: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>, Refusal> {
    while let Some(new) = last.checked_add(1) {
        *last = new;
        let key = format!("{prefix}{new}").into_bytes();
        if !occupied(&key) {
            return Ok(key);
        }
    }
    Err(refuse("too many resources"))
}

fn place_operators(body: Vec<Op>, layer: Option<Vec<u8>>, matrix: Option<Matrix>, [x0, y0, x1, y1]: [f64; 4], saved: usize) -> Vec<Op> {
    let marked = layer.is_some();
    let mut out = Vec::with_capacity(body.len() + saved + 10);
    if let Some(layer) = layer {
        out.push(Op::new("BDC", vec![Object::name("OC"), Object::Name(layer)]));
    }
    out.push(Op::new("q", Vec::new()));
    if let Some(matrix) = matrix {
        out.push(Op::new("cm", matrix.0.into_iter().map(Object::Real).collect()));
    }
    let rectangle = [x0.min(x1), y0.min(y1), x0.max(x1) - x0.min(x1), y0.max(y1) - y0.min(y1)];
    out.push(Op::new("re", rectangle.into_iter().map(Object::Real).collect()));
    out.extend([Op::new("W", Vec::new()), Op::new("n", Vec::new())]);
    out.extend(body);
    out.push(Op::new("n", Vec::new()));
    out.extend((0..=saved).map(|_| Op::new("Q", Vec::new())));
    if marked {
        out.push(Op::new("EMC", Vec::new()));
    }
    out
}

/// Whether form `name` in `resources` would merge into them without a rename: it has resources
/// of its own, and each of their entries is already in `resources` under the same name, as
/// [`ungroup_ops`] compares them. Only dictionaries are read, never the form's content.
pub(crate) fn merges_without_renaming(doc: &Document, resources: &Dict, name: &[u8]) -> bool {
    let Some(objects) = resource_dict(doc, resources, b"XObject") else { return false };
    let Some(form) = objects.as_dict().and_then(|dict| dict.get(name)).map(|entry| doc.resolve(entry)) else { return false };
    let Object::Stream(form) = form.as_ref() else { return false };
    let Some(own) = resource_dict(doc, &form.dict, b"Resources") else { return false };
    let Some(own) = own.as_dict() else { return false };
    for key in CATEGORIES {
        let Some(theirs) = resource_dict(doc, own, key) else { continue };
        let Some(theirs) = theirs.as_dict() else { continue };
        let mine = resource_dict(doc, resources, key);
        let mine = mine.as_deref().and_then(Object::as_dict);
        if theirs.len() > MAX_RESOURCES || mine.is_some_and(|mine| mine.len() > MAX_RESOURCES) {
            return false;
        }
        if theirs.iter().any(|(name, entry)| {
            !(key == b"ColorSpace" && DEFAULT_SPACES.contains(&name.as_slice())) && mine.and_then(|mine| mine.get(name)) != Some(entry)
        }) {
            return false;
        }
    }
    true
}

/// The first of `/DefaultGray`, `/DefaultRGB` and `/DefaultCMYK` that the form's and the page's
/// `/ColorSpace` resources don't share with an equal value (the same object, or the same value
/// resolved), and whether the form has it (else only the page does). A default colour space
/// remaps the device colours painted with the resource dictionary it is in (ISO 32000-2
/// §8.6.5.6, §7.8.3), so inline only the page's would apply: the form's would no longer remap
/// its colours, and the page's would start to.
fn unshared_default_space(doc: &Document, form: &Dict, page: &Dict) -> Option<(&'static [u8], bool)> {
    let form_space = resource_dict(doc, form, b"ColorSpace");
    let page_space = resource_dict(doc, page, b"ColorSpace");
    let mut only_page = None;
    for name in DEFAULT_SPACES {
        let in_form = form_space.as_deref().and_then(Object::as_dict).and_then(|form| form.get(name));
        let on_page = page_space.as_deref().and_then(Object::as_dict).and_then(|page| page.get(name));
        match (in_form, on_page) {
            (None, None) => {}
            (None, Some(_)) => {
                only_page.get_or_insert((name, false));
            }
            (Some(a), Some(b)) if a == b || doc.resolve(a) == doc.resolve(b) => {}
            (Some(_), _) => return Some((name, true)),
        }
    }
    only_page
}

/// A copy of pattern `entry` whose `/Matrix` maps its space to the page's default space instead
/// of the form's: its own matrix, then `placement`. `None` when it isn't a readable pattern, its
/// matrix is unreadable, the result isn't finite or a tiling pattern is too large to copy.
fn moved_pattern(doc: &Document, entry: &Object, placement: Matrix) -> Option<Object> {
    let object = doc.resolve(entry);
    let pattern = object.as_dict()?;
    let original = match pattern.get(b"Matrix") {
        Some(matrix) => Matrix(array_numbers(doc, matrix)?),
        None => Matrix::IDENTITY,
    };
    let output = original.then(&placement).0;
    if !output.into_iter().all(f64::is_finite) {
        return None;
    }
    let mut dict = pattern.clone();
    dict.set(b"Matrix".to_vec(), Object::Array(output.into_iter().map(Object::Real).collect()));
    if let Object::Stream(stream) = object.as_ref() {
        (stream.raw.len() <= MAX_FORM_BYTES).then(|| Object::Stream(craft_pdf::cos::Stream { dict, raw: stream.raw.clone() }))
    } else {
        Some(Object::Dict(dict))
    }
}

/// How deep [`blends_inside`] follows nested forms; deeper ones count as blending.
const MAX_NESTING: usize = 8;

/// The most nested forms and tiling patterns [`blends_inside`] reads in all; past that the rest
/// count as blending, so a file can't make the check run for ever.
const MAX_NESTED_READS: usize = 1024;

/// What [`blends_inside`] carries through its nested reads: the forms on the current path (a
/// form drawing itself), the answers for each form with resources of its own (whether it blends
/// or can't be checked, and whether it shows text; neither depends on who draws it), how many
/// reads it has made, the decode budget they share with the form itself, whether the content
/// being walked shows text itself or through a Form XObject it draws, and whether blend modes
/// count (they do in a group).
struct BlendWalk<'a> {
    path: Vec<craft_pdf::cos::ObjRef>,
    known: HashMap<craft_pdf::cos::ObjRef, bool>,
    reads: usize,
    budget: &'a mut DecodeBudget,
    text: bool,
    group: bool,
}

/// Whether `op` shows text (ISO 32000-2 §9.4.3, Table 107).
fn shows_text(op: &Op) -> bool {
    matches!(op.op.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"")
}

/// An operator whose operands the renderer can't read as it expects, so it skips the operator.
pub(crate) struct Unreadable;

/// Which operand of `op` names a resource, and from which category, read as the renderer reads
/// it: operands are taken from the end, so a surplus operand before them is ignored. `Do`, `gs`,
/// `sh`, `cs` and `CS` take the last operand; `Tf` a name then a size; `BDC` and `DP` a tag then
/// a name or an inline dictionary; `scn` and `SCN` numbers and the last name among them.
/// `Ok(None)` when `op` names no resource; [`Unreadable`] when the renderer would skip it, which
/// [`ungroup_ops`] refuses rather than guess at.
pub(crate) fn resource_operand(op: &Op) -> Result<Option<(&'static [u8], usize)>, Unreadable> {
    let name = op.op.as_slice();
    let operands = op.operands.as_slice();
    let last = operands.len().saturating_sub(1);
    match (name, operands) {
        (b"Tf", [.., Object::Name(_), Object::Int(_) | Object::Real(_)]) => Ok(Some((b"Font", last - 1))),
        (b"BDC" | b"DP", [.., Object::Name(_), Object::Name(_)]) => Ok(Some((b"Properties", last))),
        (b"BDC" | b"DP", [.., Object::Name(_), Object::Dict(_)]) => Ok(None),
        (b"scn" | b"SCN", _) => {
            let mut found = None;
            for (position, value) in operands.iter().enumerate() {
                match value {
                    Object::Int(_) | Object::Real(_) => (),
                    Object::Name(_) => found = Some((b"Pattern".as_slice(), position)),
                    _ => return Err(Unreadable),
                }
            }
            Ok(found)
        }
        (b"Do" | b"gs" | b"sh" | b"cs" | b"CS", [.., Object::Name(_)]) => {
            let category = match name {
                b"Do" => b"XObject".as_slice(),
                b"gs" => b"ExtGState",
                b"sh" => b"Shading",
                _ => b"ColorSpace",
            };
            Ok(Some((category, last)))
        }
        (b"Tf" | b"BDC" | b"DP" | b"Do" | b"gs" | b"sh" | b"cs" | b"CS", _) => Err(Unreadable),
        _ => Ok(None),
    }
}

/// Whether `op` draws a Form XObject (`Do`), Type 3 font (`Tf`) or tiling pattern (`scn`/`SCN`) from
/// `resources` that has no `/Resources` of its own, and so inherits the ones it is drawn with. A
/// form or pattern whose content names no resource inherits nothing (a filled shape, say), so it
/// needs no renaming; its content is read within `budget`. A Type 3 font's glyphs are not read,
/// and always count.
fn inherits_resources(doc: &Document, resources: &Dict, operator: &Op, budget: &mut DecodeBudget) -> bool {
    let Ok(Some((category @ (b"XObject" | b"Font" | b"Pattern"), index))) = resource_operand(operator) else { return false };
    let Some(name) = operator.name(index) else { return false };
    let Some(table) = resource_dict(doc, resources, category) else { return false };
    let Some(entry) = table.as_dict().and_then(|table| table.get(name)) else { return false };
    let object = doc.resolve(entry);
    let Some(dict) = object.as_dict().filter(|dict| !dict.contains(b"Resources")) else { return false };
    match category {
        b"Font" => return is_name(doc, dict, b"Subtype", b"Type3"),
        b"XObject" if !is_name(doc, dict, b"Subtype", b"Form") => return false,
        b"Pattern" if int_of(doc, dict, b"PatternType") != Some(1) => return false,
        _ => {}
    }
    match object.as_ref() {
        Object::Stream(stream) => names_resources(doc, stream, budget),
        _ => true,
    }
}

/// Whether content stream `s` names a resource (or can't be read within `budget` to tell): device
/// colour spaces are not resources; an inline image counts, as its colour space may be one.
fn names_resources(doc: &Document, s: &craft_pdf::cos::Stream, budget: &mut DecodeBudget) -> bool {
    let Ok(decoded) = budget.decode_strict(doc, s) else {
        return true;
    };
    let content = parse(&decoded);
    if content.skipped != 0 {
        return true;
    }
    for op in &content.ops {
        match resource_operand(op) {
            Ok(None) if op.inline.is_none() => continue,
            Ok(Some((b"ColorSpace", slot))) if matches!(op.name(slot), Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern")) => continue,
            _ => return true,
        }
    }
    false
}

/// Whether `ops` (drawn with `resources`) blend with something other than Normal, which counts
/// only in a group (`walk.group`): a `gs` they use, or one used by a form or pattern they draw, at
/// any depth. A shading pattern blends through its own `/ExtGState`, a tiling pattern through its
/// content. A nested form or pattern that can't be read, is nested too deep, draws itself or is
/// past the reads or the budget allowed counts as blending, so the caller refuses rather than
/// guesses. An operator the renderer skips ([`Unreadable`]) draws nothing and is skipped. Sets
/// `walk.text` when `ops` show text, or a Form XObject they draw does; text in a tiling pattern's
/// cell is not the page's text and is not counted.
fn blends_inside(doc: &Document, resources: &Dict, ops: &[Op], depth: usize, walk: &mut BlendWalk<'_>) -> bool {
    let states = resource_dict(doc, resources, b"ExtGState");
    let xobjects = resource_dict(doc, resources, b"XObject");
    let patterns = resource_dict(doc, resources, b"Pattern");
    let group = walk.group;
    let state_blends = |value: &Object| group && doc.resolve(value).as_dict().is_some_and(|state| blends(doc, state));
    walk.text |= ops.iter().any(shows_text);
    for operator in ops {
        let Ok(Some((category, position))) = resource_operand(operator) else { continue };
        let Some(name) = operator.name(position) else { continue };
        let table = match category {
            b"ExtGState" => &states,
            b"XObject" => &xobjects,
            b"Pattern" => &patterns,
            _ => continue,
        };
        let Some(entry) = table.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(name)) else { continue };
        if category == b"ExtGState" {
            if state_blends(entry) {
                return true;
            }
            continue;
        }

        let resolved = doc.resolve(entry);
        let is_form = category == b"XObject";
        let stream = match resolved.as_ref() {
            Object::Stream(stream) if is_form && is_name(doc, &stream.dict, b"Subtype", b"Form") => stream,
            Object::Stream(stream) if !is_form && int_of(doc, &stream.dict, b"PatternType") == Some(1) => stream,
            _ => {
                if !is_form && resolved.as_dict().and_then(|dict| dict.get(b"ExtGState")).is_some_and(state_blends) {
                    return true;
                }
                continue;
            }
        };
        let reference = entry.as_ref();
        if let Some(text) = reference.and_then(|r| walk.known.get(&r)) {
            walk.text |= is_form && *text;
            continue;
        }

        if depth >= MAX_NESTING || walk.reads == MAX_NESTED_READS || reference.is_some_and(|r| walk.path.contains(&r)) {
            return true;
        }
        walk.reads += 1;
        let Ok(data) = walk.budget.decode_strict(doc, stream) else { return true };
        let parsed = parse(&data);
        if parsed.skipped != 0 {
            return true;
        }

        let own = resource_dict(doc, &stream.dict, b"Resources");
        let local = own.as_deref().and_then(Object::as_dict);
        let outer = std::mem::take(&mut walk.text);
        walk.path.extend(reference);
        let fails = blends_inside(doc, local.unwrap_or(resources), &parsed.ops, depth + 1, walk);
        let nested_text = walk.text;
        walk.text = outer || is_form && nested_text;
        if let Some(reference) = reference {
            walk.path.pop();
            if local.is_some() && !fails {
                walk.known.insert(reference, nested_text);
            }
        }
        if fails {
            return true;
        }
    }
    false
}

/// The blending colour space of the page group (ISO 32000-2 §11.4.7): the page's transparency
/// `/Group /CS`, resolved. `None` when the page names none, and the PDF processor chooses.
pub(crate) fn page_blend_space(doc: &Document, page: &Dict) -> Option<Object> {
    let group = resource_dict(doc, page, b"Group")?;
    let group = group.as_dict()?;
    if !is_name(doc, group, b"S", b"Transparency") {
        return None;
    }
    Some(doc.resolve(group.get(b"CS")?).as_ref().clone())
}

/// Whether a group blending in `cs` composites as the page does: in the page group's own space
/// when it names one, else in DeviceRGB, the space viewers composite a page in on screen.
fn same_blend_space(doc: &Document, cs: &Object, page_space: Option<&Object>) -> bool {
    let cs = doc.resolve(cs);
    match page_space {
        Some(page) => *cs == *page,
        None => cs.as_name() == Some(b"DeviceRGB"),
    }
}

/// Whether `d`'s `key` is the name `want`, directly or through an indirect object (any value may
/// be one, ISO 32000-2 §7.3.10).
fn is_name(doc: &Document, d: &Dict, key: &[u8], want: &[u8]) -> bool {
    d.get(key).is_some_and(|v| doc.resolve(v).as_name() == Some(want))
}

/// `d`'s integer `key`, directly or through an indirect object.
fn int_of(doc: &Document, d: &Dict, key: &[u8]) -> Option<i64> {
    d.get(key).and_then(|v| doc.resolve(v).as_int())
}

/// Whether an ExtGState blends with something other than Normal.
fn blends(doc: &Document, gs: &Dict) -> bool {
    let Some(entry) = gs.get(b"BM") else { return false };
    let value = doc.resolve(entry);
    let standard = |name: Option<&[u8]>| matches!(name, Some(b"Normal" | b"Compatible"));
    match value.as_ref() {
        Object::Array(names) => !names.first().is_some_and(|name| standard(doc.resolve(name).as_name())),
        direct => !standard(direct.as_name()),
    }
}

/// The state at op `at` of the page's streams parsed as one: whether the graphics state is
/// translucent, blended or soft-masked there, following `q`/`Q` and `gs` (each `gs` changes only
/// the parameters it sets), which a transparency group composites as a whole; and whether a path
/// or a text object is open there.
fn state_at(doc: &Document, resources: &Dict, ops: &[Op], at: usize) -> (bool, bool) {
    let resources = resource_dict(doc, resources, b"ExtGState");
    let states = resources.as_deref().and_then(Object::as_dict);
    let mut cache = HashMap::new();
    let mut stack = Vec::new();
    let mut transparency = 0u8;
    let (mut path, mut text) = (false, false);
    for op in ops.iter().take(at) {
        match op.op.as_slice() {
            b"BT" => text = true,
            b"ET" => text = false,
            b"q" => stack.push(transparency),
            b"Q" => transparency = stack.pop().unwrap_or(transparency),
            b"gs" => {
                let Ok(Some((_, position))) = resource_operand(op) else { continue };
                let Some(name) = op.name(position) else { continue };
                let (affects, enabled) = *cache.entry(name).or_insert_with(|| {
                    states
                        .and_then(|states| states.get(name))
                        .map(|entry| doc.resolve(entry))
                        .as_deref()
                        .and_then(Object::as_dict)
                        .map_or((0, 0), |state| transparency_bits(doc, state))
                });
                transparency = transparency & !affects | enabled;
            }
            b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" | b"W" | b"W*" => path = true,
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => path = false,
            _ => {}
        }
    }
    (transparency != 0, path || text)
}

fn transparency_bits(doc: &Document, state: &Dict) -> (u8, u8) {
    let flags = [
        state.get(b"ca").and_then(|value| doc.resolve(value).as_f64()).map(|n| n < 1.0),
        state.get(b"CA").and_then(|value| doc.resolve(value).as_f64()).map(|n| n < 1.0),
        state.get(b"SMask").map(|value| doc.resolve(value).as_name() != Some(b"None")),
        state.contains(b"BM").then(|| blends(doc, state)),
    ];
    let (mut affects, mut enabled) = (0, 0);
    for (index, value) in flags.into_iter().enumerate() {
        if let Some(value) = value {
            affects |= 1 << index;
            enabled |= u8::from(value) << index;
        }
    }
    (affects, enabled)
}
