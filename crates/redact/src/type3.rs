//! Unlink unused Type 3 font glyph programs and prune exclusive graphical resources (F-011).

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::content::Pieces;
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object};

use crate::{RedactError, page_streams};

const MAX_DEPTH: usize = 64;
const MAX_HOLDERS: usize = 1_000_000;

fn res_dict(doc: &Document, res: &Dict, key: &[u8]) -> Dict {
    res.get(key).and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap_or_default()
}

/// Identifies a font in the document. Only fonts that are indirect objects are cleaned: a Type 3
/// font held directly in a resource dictionary fails closed (see [`unlink_type3`]), because its
/// glyph programs could not be told apart or rewritten reliably.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum FontKey {
    Ref(ObjRef),
}

/// Build the mapping from character code (0..=255) to glyph name in a Type 3 font.
/// Fails closed if the encoding cannot be safely resolved or parsed.
pub(crate) fn type3_code_to_glyph(doc: &Document, font_dict: &Dict) -> Result<[Option<Vec<u8>>; 256], RedactError> {
    let Some(encoding) = font_dict.get(b"Encoding") else {
        return Err(RedactError::Refused("a Type 3 font has no /Encoding".into()));
    };
    crate::read_value(doc, encoding, |encoding| {
        let (name, differences) = match encoding {
            Object::Name(name) => (name.as_slice(), None),
            Object::Dict(dict) => (dict.name(b"BaseEncoding").unwrap_or(b"StandardEncoding"), dict.get(b"Differences")),
            _ => return Err(RedactError::Refused("a Type 3 font's /Encoding is neither a name nor a dictionary".into())),
        };
        let table = match name {
            b"StandardEncoding" => &crate::type3_tables::STANDARD,
            b"WinAnsiEncoding" => &crate::type3_tables::WIN_ANSI,
            b"MacRomanEncoding" => &crate::type3_tables::MAC_ROMAN,
            b"MacExpertEncoding" => &crate::type3_tables::MAC_EXPERT,
            _ => {
                return Err(RedactError::Refused(format!(
                    "a Type 3 font's base encoding /{} isn't one whose glyph names are known",
                    String::from_utf8_lossy(name)
                )));
            }
        };
        let mut glyphs = (*table).map(|name| name.map(<[u8]>::to_vec));
        if let Some(differences) = differences {
            crate::read_value(doc, differences, |values| {
                let mut code = 0i64;
                for value in values.as_array().into_iter().flatten() {
                    crate::read_value(doc, value, |value| match value {
                        Object::Int(number) => code = *number,
                        Object::Name(name) => {
                            if let Ok(index) = u8::try_from(code) {
                                glyphs[usize::from(index)] = Some(name.clone());
                            }
                            code = code.saturating_add(1);
                        }
                        _ => {}
                    });
                }
            });
        }
        Ok(glyphs)
    })
}

#[derive(Default)]
struct UsedInGlyphs {
    xobjects: HashSet<Vec<u8>>,
    colorspaces: HashSet<Vec<u8>>,
    patterns: HashSet<Vec<u8>>,
    shadings: HashSet<Vec<u8>>,
    extgstates: HashSet<Vec<u8>>,
    fonts: HashSet<Vec<u8>>,
    properties: HashSet<Vec<u8>>,
}

impl UsedInGlyphs {
    fn merge(&mut self, other: &UsedInGlyphs) {
        for (into, from) in [
            (&mut self.xobjects, &other.xobjects),
            (&mut self.colorspaces, &other.colorspaces),
            (&mut self.patterns, &other.patterns),
            (&mut self.shadings, &other.shadings),
            (&mut self.extgstates, &other.extgstates),
            (&mut self.fonts, &other.fonts),
            (&mut self.properties, &other.properties),
        ] {
            for name in from {
                if !into.contains(name) {
                    into.insert(name.clone());
                }
            }
        }
    }
}

/// What one Type 3 cleanup reads of glyph programs: the resource names each indirect program
/// uses, read once however many fonts share it, and one decoding allowance for all of them.
struct GlyphReads {
    used: HashMap<ObjRef, UsedInGlyphs>,
    budget: DecodeBudget,
}

fn collect_used_resources_in_stream(data: &[u8]) -> Result<UsedInGlyphs, RedactError> {
    let mut operators = craft_pdf::cos::content::ops(data);
    let used = operators.by_ref().fold(UsedInGlyphs::default(), |mut used, operator| {
        record_used(&operator, &mut used);
        used
    });
    if operators.skipped() != 0 {
        return Err(RedactError::Refused("a Type 3 font's glyph has bytes that can't be read".into()));
    }
    Ok(used)
}

/// Record the resource name `op` uses, if any.
fn record_used(op: &craft_pdf::cos::content::Op, used: &mut UsedInGlyphs) {
    let (names, name) = match op.op.as_slice() {
        b"Do" => (&mut used.xobjects, op.last_name()),
        b"cs" | b"CS" => (&mut used.colorspaces, op.last_name()),
        b"scn" | b"SCN" => (&mut used.patterns, op.last_name()),
        b"sh" => (&mut used.shadings, op.last_name()),
        b"gs" => (&mut used.extgstates, op.last_name()),
        b"Tf" => (&mut used.fonts, op.name_back(1)),
        b"BDC" | b"DP" => (&mut used.properties, op.last_name()),
        _ => return,
    };
    if let Some(name) = name.filter(|&name| !names.contains(name)) {
        names.insert(name.to_vec());
    }
}

/// Prune the own `/Resources` of every Form a Type 3 font's (already pruned) resources still
/// list, and of the Forms those list in turn, to the names each Form's content uses. A Form a
/// surviving glyph draws may name, unused, an image only a removed glyph drew; that entry would
/// keep the image in the file. Pruning only unused entries is safe for a shared Form: no drawer
/// of it can use a name its content doesn't. Fails closed when a Form can't be read.
fn prune_font_forms(doc: &mut Document, font_res: &Dict) -> Result<(), RedactError> {
    let mut pending: Vec<_> = xobject_references(doc, font_res).into_iter().map(|reference| (reference, 0)).collect();
    let mut visited = HashSet::new();
    while let Some((reference, depth)) = pending.pop() {
        if !visited.insert(reference) {
            continue;
        }
        if depth > MAX_DEPTH || visited.len() > MAX_HOLDERS {
            return Err(RedactError::Refused("the forms a Type 3 font's resources draw nest deeper, or are more, than can be followed".into()));
        }
        let object = doc.get(reference);
        let Object::Stream(stream) = &*object else { continue };
        if stream.dict.name(b"Subtype") != Some(b"Form") {
            continue;
        }
        let Some(entry) = stream.dict.get(b"Resources") else { continue };
        let resources = crate::read_value(doc, entry, |value| match value {
            Object::Null => Ok(None),
            _ => value
                .as_dict()
                .cloned()
                .map(Some)
                .ok_or_else(|| RedactError::Refused("a form a Type 3 font's resources draw has /Resources that isn't a dictionary".into())),
        })?;
        let Some(mut resources) = resources else { continue };
        let data = doc.with_direct_parms(stream).decoded()?;
        let mut used = UsedInGlyphs::default();
        let xobjects = res_dict(doc, &resources, b"XObject");
        crate::interp::walk_resources(doc, &mut DecodeBudget::page(), &xobjects, std::slice::from_ref(&data), |op| record_used(&op, &mut used))?;
        used.colorspaces.extend([b"DefaultRGB".to_vec(), b"DefaultGray".to_vec(), b"DefaultCMYK".to_vec()]);
        let changed = prune_type3_font_resources(doc, &mut resources, &used);
        pending.extend(xobject_references(doc, &resources).into_iter().map(|reference| (reference, depth + 1)));
        if changed {
            doc.update_dict(reference, |dict| dict.set(b"Resources".to_vec(), Object::Dict(resources)))?;
        }
    }
    Ok(())
}

fn xobject_references(doc: &Document, resources: &Dict) -> Vec<ObjRef> {
    resources.get(b"XObject").map_or_else(Vec::new, |value| {
        crate::read_value(doc, value, |value| value.as_dict().into_iter().flat_map(Dict::iter).filter_map(|(_, child)| child.as_ref()).collect())
    })
}

fn filter_category(doc: &Document, resources: &mut Dict, category: &[u8], mut keep: impl FnMut(&[u8], &Object) -> bool) -> bool {
    let filtered = resources.get(category).and_then(|value| {
        crate::read_value(doc, value, |value| {
            let entries = value.as_dict()?;
            let mut suffix = entries.iter();
            let first_drop = suffix.position(|(name, value)| !keep(name, value))?;
            let mut filtered = Dict::new();
            for (name, value) in entries.iter().take(first_drop).chain(suffix.filter(|(name, value)| keep(name, value))) {
                filtered.set(name.clone(), value.clone());
            }
            Some(filtered)
        })
    });
    let Some(filtered) = filtered else { return false };
    if filtered.is_empty() {
        resources.remove(category);
    } else {
        resources.set(category.to_vec(), Object::Dict(filtered));
    }
    true
}

fn prune_type3_font_resources(doc: &Document, font_res: &mut Dict, used: &UsedInGlyphs) -> bool {
    let mut changed = false;
    for (category, retained) in [
        (b"XObject".as_slice(), &used.xobjects),
        (b"ColorSpace", &used.colorspaces),
        (b"Pattern", &used.patterns),
        (b"Shading", &used.shadings),
        (b"ExtGState", &used.extgstates),
        (b"Font", &used.fonts),
        (b"Properties", &used.properties),
    ] {
        changed |= filter_category(doc, font_res, category, |name, _| retained.contains(name));
    }
    changed
}

struct ScanContext<'a> {
    doc: &'a Document,
    used_codes: &'a mut HashMap<FontKey, [u64; 4]>,
    /// A form scanned with its inherited font and the resources it draws through: the same form
    /// drawn in another context is scanned again.
    seen_forms: &'a mut HashSet<(ObjRef, Option<FontKey>, ObjRef)>,
    drawn_forms: &'a mut HashSet<ObjRef>,
}

fn scan_content_stream(
    ctx: &mut ScanContext<'_>,
    content: &[Vec<u8>],
    holder: ObjRef,
    res: &Dict,
    initial_font: Option<FontKey>,
    depth: usize,
) -> Result<(), RedactError> {
    if depth > MAX_DEPTH {
        return Err(RedactError::Refused(
            "content that may show a Type 3 font nests forms, patterns or soft masks deeper than can be followed".into(),
        ));
    }
    let doc = ctx.doc;
    let mut local = GlyphState { current: initial_font, ..GlyphState::default() };
    let joined = Pieces::join(content);
    let mut read = craft_pdf::cos::content::ops(joined.data());
    for op in read.by_ref() {
        let selected = match op.op.as_slice() {
            b"q" => {
                local.saved.push(local.current);
                None
            }
            b"Q" => {
                if let Some(saved) = local.saved.pop() {
                    local.current = saved;
                }
                None
            }
            b"Tf" => {
                if let Some(name) = op.name_back(1) {
                    local.current = resolve_once(&mut local.fonts, name, |name| {
                        in_category(doc, res, b"Font", name, |font| font.as_ref().map(FontKey::Ref).filter(|_| is_type3(doc, font)))
                    });
                }
                None
            }
            b"gs" => {
                if let Some(name) = op.last_name() {
                    let (font, mask) = resolve_once(&mut local.states, name, |name| {
                        in_category(doc, res, b"ExtGState", name, |state| {
                            Some((
                                gs_font_object(doc, state).filter(|font| is_type3(doc, font)).and_then(|font| font.as_ref()).map(FontKey::Ref),
                                soft_mask_reference(doc, state),
                            ))
                        })
                        .unwrap_or_default()
                    });
                    if font.is_some() {
                        local.current = font;
                    }
                    mask.map(|reference| (reference, None))
                } else {
                    None
                }
            }
            b"Do" => op
                .last_name()
                .and_then(|name| {
                    resolve_once(&mut local.forms, name, |name| {
                        in_category(doc, res, b"XObject", name, |value| {
                            value.as_ref().filter(
                                |&reference| matches!(&*doc.get(reference), Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Form")),
                            )
                        })
                    })
                })
                .map(|reference| (reference, local.current)),
            b"scn" | b"SCN" => op
                .last_name()
                .and_then(|name| resolve_once(&mut local.patterns, name, |name| in_category(doc, res, b"Pattern", name, Object::as_ref)))
                .map(|reference| (reference, None)),
            b"Tj" | b"'" | b"\"" => {
                if let Some(string) = op.back(0).and_then(Object::as_string) {
                    mark_shown(ctx, local.current, &string.bytes);
                }
                None
            }
            b"TJ" => {
                for string in op.back(0).and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_string) {
                    mark_shown(ctx, local.current, &string.bytes);
                }
                None
            }
            _ => None,
        };
        if let Some((reference, font)) = selected {
            scan_stream_object(ctx, res, holder, reference, font, depth)?;
        }
    }
    if read.skipped() == 0 { Ok(()) } else { Err(RedactError::Refused("content that may show a Type 3 font has bytes that can't be read".into())) }
}

#[derive(Default)]
struct GlyphState {
    current: Option<FontKey>,
    saved: Vec<Option<FontKey>>,
    fonts: HashMap<Vec<u8>, Option<FontKey>>,
    states: HashMap<Vec<u8>, (Option<FontKey>, Option<ObjRef>)>,
    forms: HashMap<Vec<u8>, Option<ObjRef>>,
    patterns: HashMap<Vec<u8>, Option<ObjRef>>,
}

fn resolve_once<T: Copy>(cache: &mut HashMap<Vec<u8>, T>, name: &[u8], load: impl FnOnce(&[u8]) -> T) -> T {
    if let Some(&hit) = cache.get(name) {
        hit
    } else {
        let value = load(name);
        cache.insert(name.to_vec(), value);
        value
    }
}

fn in_category<T>(doc: &Document, resources: &Dict, category: &[u8], name: &[u8], take: impl FnOnce(&Object) -> Option<T>) -> Option<T> {
    crate::read_value(doc, resources.get(category)?, |category| take(category.as_dict()?.get(name)?))
}

fn soft_mask_reference(doc: &Document, state: &Object) -> Option<ObjRef> {
    crate::read_value(doc, state, |state| {
        let mask = state.as_dict()?.get(b"SMask")?;
        crate::read_value(doc, mask, |mask| mask.as_dict()?.reference(b"G"))
    })
}

/// Record every glyph of `font` that the shown string `bytes` uses.
fn mark_shown(ctx: &mut ScanContext<'_>, font: Option<FontKey>, bytes: &[u8]) {
    let Some(key) = font else { return };
    let Some(used) = ctx.used_codes.get_mut(&key) else { return };
    for &byte in bytes {
        used[usize::from(byte / 64)] |= 1 << (byte % 64);
    }
}

/// Scan the appearance streams of a page's annotations. A comment, stamp or field can show glyphs
/// of a Type 3 font that the page lists too. An appearance without resources of its own draws
/// through the page's.
fn scan_appearances(ctx: &mut ScanContext<'_>, page: &Dict, page_ref: ObjRef, page_res: &Dict) -> Result<(), RedactError> {
    for annot in crate::annots_of(ctx.doc, page) {
        for r in appearance_streams(ctx.doc, &annot) {
            scan_stream_object(ctx, page_res, page_ref, r, None, 0)?;
        }
    }
    Ok(())
}

/// The streams an annotation can show: its normal, rollover and down appearances (ISO 32000-2
/// §12.5.5), each one stream or a dictionary of streams by appearance state. Readers draw no
/// other `/AP` entry, so one can't keep a glyph the page no longer shows.
fn appearance_streams(doc: &Document, annot: &Object) -> Vec<ObjRef> {
    let mut streams = Vec::new();
    crate::read_value(doc, annot, |annotation| {
        let Some(source) = annotation.as_dict().and_then(|annotation| annotation.get(b"AP")) else { return };
        crate::read_value(doc, source, |value| {
            let Some(appearance) = value.as_dict() else { return };
            for label in [b"N", b"R", b"D"] {
                let Some(state) = appearance.get(label) else { continue };
                crate::read_value(doc, state, |value| {
                    if let Object::Dict(variants) = value {
                        streams.extend(variants.iter().filter_map(|(_, variant)| variant.as_ref()));
                    } else {
                        streams.extend(state.as_ref());
                    }
                });
            }
        });
    });
    streams
}

/// The appearance streams of a page's annotations that have no resources of their own: they draw
/// through the page's, as [`scan_stream_object`] reads them.
fn resourceless_appearances(doc: &Document, page: &Dict) -> Vec<ObjRef> {
    let mut visited = HashSet::new();
    crate::annots_of(doc, page)
        .iter()
        .flat_map(|annotation| appearance_streams(doc, annotation))
        .filter(|&reference| visited.insert(reference))
        .filter(|&reference| match &*doc.get(reference) {
            Object::Stream(stream) => {
                stream.dict.get(b"Resources").is_none_or(|value| crate::read_value(doc, value, |value| value.as_dict().is_none()))
            }
            _ => false,
        })
        .collect()
}

/// Add to `ops` those of the soft mask groups without resources of their own that `ops` set
/// (`gs`), and of the forms and further ones those draw in turn: they draw through `res`, as
/// [`scan_stream_object`] reads them. The forms that the first `known` operators draw are in `ops`
/// already. Tiling patterns are not read here: a tiling pattern must have resources of its own,
/// so its cell draws through them, and Apply Redactions refuses one without them
/// (`pattern_guard`).
fn add_soft_mask_ops(doc: &Document, res: &Dict, ops: &mut Vec<craft_pdf::cos::content::Op>, known: usize) -> Result<(), RedactError> {
    let mut seen = HashSet::new();
    let mut mask_cache = HashMap::new();
    let mut form_cache = HashMap::new();
    let mut cursor = 0;
    while let Some(op) = ops.get(cursor) {
        let target = match op.op.as_slice() {
            b"gs" => op.last_name().and_then(|name| {
                resolve_once(&mut mask_cache, name, |name| in_category(doc, res, b"ExtGState", name, |state| soft_mask_reference(doc, state)))
            }),
            b"Do" if cursor >= known => op.last_name().and_then(|name| {
                resolve_once(&mut form_cache, name, |name| {
                    in_category(doc, res, b"XObject", name, Object::as_ref)
                        .filter(|&reference| matches!(&*doc.get(reference), Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Form")))
                })
            }),
            _ => None,
        };
        cursor += 1;
        let Some(reference) = target.filter(|reference| seen.insert(*reference)) else { continue };
        let value = doc.get(reference);
        let Object::Stream(stream) = &*value else { continue };
        if stream.dict.get(b"Resources").is_some_and(|value| crate::read_value(doc, value, |value| value.as_dict().is_some())) {
            continue;
        }
        let data = doc.with_direct_parms(stream).decoded()?;
        let mut reader = craft_pdf::cos::content::ops(&data);
        ops.extend(reader.by_ref().take(2_000_001usize.saturating_sub(ops.len())));
        if reader.skipped() != 0 || ops.len() > 2_000_000 {
            return Err(RedactError::Refused("a soft mask or form without resources of its own has bytes that can't be read, or takes what draws with those resources past 2,000,000 operators".into()));
        }
    }
    Ok(())
}

/// Scan a content stream object (a form, a pattern cell, a soft mask group or an appearance), once
/// per (stream, font, drawing holder). One with resources of its own draws through them; one
/// without draws through its caller's.
fn scan_stream_object(
    ctx: &mut ScanContext<'_>,
    res: &Dict,
    holder_ref: ObjRef,
    r: ObjRef,
    current_font: Option<FontKey>,
    depth: usize,
) -> Result<(), RedactError> {
    let obj = ctx.doc.get(r);
    let Object::Stream(s) = &*obj else { return Ok(()) };
    let own_res = s.dict.get(b"Resources").and_then(|ro| ctx.doc.resolve(ro).as_dict().cloned());
    let through = if own_res.is_some() { r } else { holder_ref };
    if !ctx.seen_forms.insert((r, current_font, through)) {
        return Ok(());
    }
    ctx.drawn_forms.insert(r);
    let data = ctx.doc.with_direct_parms(s).decoded()?;
    match own_res {
        Some(own) => scan_content_stream(ctx, std::slice::from_ref(&data), r, &own, current_font, depth + 1),
        None => scan_content_stream(ctx, std::slice::from_ref(&data), holder_ref, res, current_font, depth + 1),
    }
}

/// The font object an ExtGState's `/Font` entry names (its first element), if any.
fn gs_font_object(doc: &Document, state_obj: &Object) -> Option<Object> {
    let state = doc.resolve(state_obj).as_dict()?.clone();
    let font_entry = doc.resolve(state.get(b"Font")?).as_array()?.clone();
    font_entry.into_iter().next()
}

/// Whether font `f` (a reference, or a font dictionary) is a Type 3 font, the only kind the font
/// cleanup prunes: its `/Subtype` is read directly, as the cleanup's other readers read it, so one
/// given by reference isn't recognised by any of them. Which allowance the cleanup's read is charged
/// to, and what it prunes, both go by this.
fn is_type3(doc: &Document, f: &Object) -> bool {
    doc.resolve(f).as_dict().is_some_and(|d| d.name(b"Subtype") == Some(b"Type3"))
}

/// Prune Type 3 fonts from a rewritten page or form's `/Resources` dictionary if the rewritten
/// content no longer draws any text using that font name. `page` is the page's dictionary when
/// `res` are a page's resources. What it reads is charged to `budget`, what is left of the page's
/// allowance, when the resources list a Type 3 font, and otherwise to an allowance of a page of its
/// own (below).
pub(crate) fn prune_type3_from_resources(
    doc: &Document,
    budget: &mut craft_pdf::cos::DecodeBudget,
    res: &mut Dict,
    content: &[Vec<u8>],
    page: Option<&Dict>,
) -> Result<(), RedactError> {
    let fonts = res_dict(doc, res, b"Font");
    if fonts.is_empty() {
        return Ok(());
    }
    let type3_names: HashSet<&[u8]> = fonts.iter().filter(|(_, value)| is_type3(doc, value)).map(|(name, _)| name.as_slice()).collect();
    let type3 = !type3_names.is_empty();

    // The operators of forms that draw through these resources count too: dropping a font a child
    // form still shows would leave its text without one. Without a Type 3 font nothing is pruned,
    // but the read is still made: it refuses bytes the parser can't read in what the content draws,
    // and on a page with nothing replaced and no properties listed no other check does, unless the
    // document still lists a Type 3 font (`unlink_type3` then reads every page). The walk reads
    // past them, so text they hide would stay under the mark. The read is then charged to an
    // allowance of a page of its own, not to what the walk left of the page's, since it decides
    // nothing about the fonts.
    let mut own = craft_pdf::cos::DecodeBudget::page();
    let mut ops = crate::interp::resource_ops(doc, if type3 { &mut *budget } else { &mut own }, res, content)?;
    // So do those of a page's annotation appearances, and of soft mask groups, without resources of
    // their own. They are read only when there is a Type 3 font to keep, so other files are not
    // refused over them.
    if type3 {
        if let Some(page) = page {
            // One total for all of them, as for the content: each appearance under the cap could
            // still add up to far more than it. Their decoded bytes, and their forms', are charged to
            // the page's allowance, which the content and its forms spend too, and each is decoded
            // only in its turn, so they are never all held at once.
            for r in resourceless_appearances(doc, page) {
                let Object::Stream(s) = &*doc.get(r) else { continue };
                // Past what the page may read where the budget refused it, as in `resource_ops`.
                let refused = budget.refused();
                let data = budget
                    .decode(&doc.with_direct_parms(s))
                    .map_err(|e| if budget.refused() > refused { RedactError::past_allowance(e) } else { e.into() })?;
                let more = crate::interp::resource_ops(doc, budget, res, std::slice::from_ref(&data))?;
                if ops.len().saturating_add(more.len()) > 2_000_000 {
                    return Err(RedactError::Refused(
                        "the page's annotation appearances take what draws with its resources past 2,000,000 operators".into(),
                    ));
                }
                ops.extend(more);
            }
        }
        let known = ops.len();
        add_soft_mask_ops(doc, res, &mut ops, known)?;
    }

    if !type3 {
        return Ok(());
    }
    let mut directly_drawn = HashSet::new();
    let states = res_dict(doc, res, b"ExtGState");
    let mut checked_states = HashSet::new();
    let mut selected_by_state = HashSet::new();
    for op in &ops {
        match op.op.as_slice() {
            b"Tf" => directly_drawn.extend(op.name_back(1)),
            b"gs" => {
                if let Some(state) = op.last_name().filter(|&name| checked_states.insert(name)) {
                    selected_by_state.extend(states.get(state).and_then(|state| gs_font_object(doc, state)).and_then(|font| font.as_ref()));
                }
            }
            _ => {}
        }
    }
    filter_category(doc, res, b"Font", |name, font| {
        !type3_names.contains(name) || directly_drawn.contains(name) || font.as_ref().is_some_and(|reference| selected_by_state.contains(&reference))
    });

    Ok(())
}

/// Unlink unused Type 3 glyph programs from `CharProcs`, prune their exclusive resources from the
/// font's `/Resources`, and remove completely unused Type 3 fonts across all reachable resource
/// holders in the document. Fails closed if safe cleanup cannot be established.
pub(crate) fn unlink_type3(doc: &mut Document) -> Result<(), RedactError> {
    let (holders, _) = crate::interp::resource_holders(doc, false);
    if holders.is_empty() {
        return Ok(());
    }
    let form_holders = reachable_form_holders(doc, &holders)?;
    let mut type3_fonts = HashMap::new();
    for &(reference, _) in &holders {
        let value = doc.get(reference);
        if let Some(resources) = value.as_dict().and_then(|holder| holder.get(b"Resources")) {
            crate::read_value(doc, resources, |resources| match resources.as_dict() {
                Some(resources) => collect_type3_fonts(doc, resources, &mut type3_fonts),
                None => Ok(()),
            })?;
        }
    }
    for (_, resources) in &form_holders {
        collect_type3_fonts(doc, resources, &mut type3_fonts)?;
    }
    if type3_fonts.is_empty() {
        return Ok(());
    }

    // Build code-to-glyph mappings for each Type 3 font. Fails closed on error.
    let mut font_maps: HashMap<FontKey, [Option<Vec<u8>>; 256]> = HashMap::new();
    for (key, font_dict) in &type3_fonts {
        let map = type3_code_to_glyph(doc, font_dict)?;
        font_maps.insert(*key, map);
    }

    // Scan all page contents and reachable forms to discover surviving glyph usage.
    let page_list = baya_pdf_model::pages(doc);
    let mut used_codes: HashMap<_, _> = font_maps.keys().map(|&key| (key, [0; 4])).collect();
    let mut seen_drawn_forms = HashSet::new();

    let mut drawn = HashSet::new();
    let mut ctx = ScanContext { doc, used_codes: &mut used_codes, seen_forms: &mut seen_drawn_forms, drawn_forms: &mut drawn };
    let owners: HashMap<_, _> = holders.iter().flat_map(|(owner, leaves)| leaves.iter().map(|&leaf| (leaf, *owner))).collect();

    for (pi, p) in page_list.iter().enumerate() {
        let (_, content) = page_streams(ctx.doc, &p.dict, pi)?;
        let page_res = p
            .dict
            .get(b"Resources")
            .and_then(|r| ctx.doc.resolve(r).as_dict().cloned())
            .or_else(|| {
                owners.get(&p.obj).and_then(|owner| {
                    ctx.doc.get(*owner).as_dict().and_then(|d| d.get(b"Resources")).and_then(|ro| ctx.doc.resolve(ro).as_dict().cloned())
                })
            })
            .unwrap_or_default();

        scan_content_stream(&mut ctx, &content, p.obj, &page_res, None, 0)
            .and_then(|()| scan_appearances(&mut ctx, &p.dict, p.obj, &page_res))
            .map_err(|e| e.on_page(pi + 1))?;
    }

    // Also scan any surviving form that wasn't reached by page streams directly.
    for (form_ref, form_res) in &form_holders {
        if !ctx.drawn_forms.contains(form_ref) {
            let Object::Stream(s) = &*ctx.doc.get(*form_ref) else { continue };
            let data = ctx.doc.with_direct_parms(s).decoded()?;
            scan_content_stream(&mut ctx, std::slice::from_ref(&data), *form_ref, form_res, None, 0)?;
        }
    }

    // For each Type 3 font: unlink unused glyphs from CharProcs and prune exclusive resources.
    let mut reads = GlyphReads { used: HashMap::new(), budget: DecodeBudget::page() };
    for (font_key, font_dict) in &type3_fonts {
        let mut surviving = HashSet::new();
        if let Some((codes, map)) = used_codes.get(font_key).zip(font_maps.remove(font_key)) {
            for (index, name) in map.into_iter().enumerate() {
                if codes[index / 64] & (1 << (index % 64)) != 0 {
                    surviving.extend(name);
                }
            }
        }
        clean_type3_font(doc, &holders, &form_holders, font_key, font_dict, &surviving, &mut reads)?;
    }

    Ok(())
}

/// Every reachable Form XObject with resources of its own, with those resources, found by
/// walking the resources of the holders and of the forms they draw.
fn reachable_form_holders(doc: &Document, holders: &[(ObjRef, Vec<ObjRef>)]) -> Result<Vec<(ObjRef, Dict)>, RedactError> {
    let mut forms = Vec::new();
    let mut stack: Vec<Vec<ObjRef>> = holders
        .iter()
        .filter_map(|(holder, _)| {
            let held = doc.get(*holder);
            let resources = held.as_dict()?.get(b"Resources")?;
            crate::read_value(doc, resources, |value| value.as_dict().map(|resources| xobject_references(doc, resources)))
        })
        .collect();
    let mut visited = HashSet::new();
    while let Some(references) = stack.pop() {
        for reference in references {
            if !visited.insert(reference) {
                continue;
            }
            if visited.len() > MAX_HOLDERS {
                return Err(RedactError::Refused("the forms the document's resources draw are more than can be followed".into()));
            }
            let held = doc.get(reference);
            let Object::Stream(stream) = &*held else { continue };
            if stream.dict.name(b"Subtype") != Some(b"Form") {
                continue;
            }
            let Some(resources) = stream.dict.get(b"Resources") else { continue };
            crate::read_value(doc, resources, |value| {
                if let Some(resources) = value.as_dict() {
                    stack.push(xobject_references(doc, resources));
                    forms.push((reference, resources.clone()));
                }
            });
        }
    }
    Ok(forms)
}

/// Record every Type 3 font named by a resource dictionary's `/Font` and `/ExtGState` entries.
/// A Type 3 font held directly in a resource dictionary can neither be named reliably nor have its
/// glyph programs rewritten, so redaction fails closed rather than leaving its glyphs unchecked.
fn collect_type3_fonts(doc: &Document, res: &Dict, t3_fonts: &mut HashMap<FontKey, Dict>) -> Result<(), RedactError> {
    let mut add = |source: &Object| -> Result<(), RedactError> {
        crate::read_value(doc, source, |value| {
            let Some(font) = value.as_dict().filter(|font| font.name(b"Subtype") == Some(b"Type3")) else { return Ok(()) };
            let reference = source
                .as_ref()
                .ok_or_else(|| RedactError::Refused("a Type 3 font is written inside a resource dictionary, not as an object of its own".into()))?;
            t3_fonts.entry(FontKey::Ref(reference)).or_insert_with(|| font.clone());
            Ok(())
        })
    };
    for category in [b"Font".as_slice(), b"ExtGState"] {
        if let Some(value) = res.get(category) {
            crate::read_value(doc, value, |value| {
                for (_, source) in value.as_dict().into_iter().flat_map(Dict::iter) {
                    if category == b"Font" {
                        add(source)?;
                    } else if let Some(font) = gs_font_object(doc, source) {
                        add(&font)?;
                    }
                }
                Ok::<_, RedactError>(())
            })?;
        }
    }
    Ok(())
}

/// Unlink the glyph programs of one Type 3 font that no longer draw, then either remove the font
/// (when no glyph survives) or prune the resources only its surviving glyphs used.
fn clean_type3_font(
    doc: &mut Document,
    holders: &[(ObjRef, Vec<ObjRef>)],
    form_holders: &[(ObjRef, Dict)],
    font_key: &FontKey,
    font_dict: &Dict,
    surviving: &HashSet<Vec<u8>>,
    reads: &mut GlyphReads,
) -> Result<(), RedactError> {
    let char_procs_val = font_dict.get(b"CharProcs").ok_or_else(|| RedactError::Refused("a Type 3 font has no /CharProcs".into()))?;
    let (char_procs, filtered) = crate::read_value(doc, char_procs_val, |value| {
        let programs = value.as_dict().ok_or_else(|| RedactError::Refused("a Type 3 font's /CharProcs isn't a dictionary".into()))?;
        let mut kept = Dict::new();
        for (name, program) in programs.iter().filter(|(name, _)| surviving.contains(name.as_slice())) {
            kept.set(name.clone(), program.clone());
        }
        let filtered = kept.len() != programs.len();
        Ok::<_, RedactError>((kept, filtered))
    })?;

    let FontKey::Ref(reference) = *font_key;
    if char_procs.is_empty() {
        doc.update_dict(reference, |dict| {
            dict.remove(b"CharProcs");
            dict.remove(b"Resources");
        })?;
        return remove_font_from_holders(doc, holders, form_holders, font_key);
    }
    let mut resources = res_dict(doc, font_dict, b"Resources");
    let mut resources_changed = false;
    if font_dict.contains(b"Resources") {
        let mut used = UsedInGlyphs::default();
        for (_, program) in char_procs.iter() {
            reads.collect(doc, program, &mut used)?;
        }
        resources_changed = prune_type3_font_resources(doc, &mut resources, &used);
    }
    if filtered || resources_changed {
        // CharProcs and Resources may both be shared with other owners.
        doc.update_dict(reference, |font| {
            if filtered {
                font.set(b"CharProcs".to_vec(), Object::Dict(char_procs));
            }
            if resources_changed {
                if resources.is_empty() {
                    font.remove(b"Resources");
                } else {
                    font.set(b"Resources".to_vec(), Object::Dict(resources.clone()));
                }
            }
        })?;
    }
    if font_dict.contains(b"Resources") {
        prune_font_forms(doc, &resources)?;
    }
    Ok(())
}

impl GlyphReads {
    fn collect(&mut self, doc: &Document, program: &Object, total: &mut UsedInGlyphs) -> Result<(), RedactError> {
        let reference = program.as_ref();
        if let Some(used) = reference.and_then(|reference| self.used.get(&reference)) {
            total.merge(used);
            return Ok(());
        }
        let used = crate::read_value(doc, program, |value| {
            let Object::Stream(stream) = value else { return Err(RedactError::Refused("a Type 3 font's glyph isn't a stream".into())) };
            let refused = self.budget.refused();
            let data = self
                .budget
                .decode(&doc.with_direct_parms(stream))
                .map_err(|error| if self.budget.refused() > refused { RedactError::past_glyph_allowance(error) } else { error.into() })?;
            collect_used_resources_in_stream(&data)
        })?;
        total.merge(&used);
        if let Some(reference) = reference {
            self.used.insert(reference, used);
        }
        Ok(())
    }
}

fn remove_font_from_holders(
    doc: &mut Document,
    holders: &[(ObjRef, Vec<ObjRef>)],
    form_holders: &[(ObjRef, Dict)],
    target_key: &FontKey,
) -> Result<(), RedactError> {
    let clean_res = |doc: &Document, resources: &mut Dict| {
        filter_category(doc, resources, b"Font", |_, font| font.as_ref().map(FontKey::Ref) != Some(*target_key))
    };

    for (node, _) in holders {
        if let Some(mut res) = doc.get(*node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned())
            && clean_res(doc, &mut res)
        {
            doc.update_dict(*node, |d| {
                d.set(b"Resources".to_vec(), Object::Dict(res));
            })?;
        }
    }

    for (form_ref, _) in form_holders {
        let obj = doc.get(*form_ref);
        if let Object::Stream(s) = &*obj
            && let Some(mut res) = s.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned())
            && clean_res(doc, &mut res)
        {
            doc.update_dict(*form_ref, |d| {
                d.set(b"Resources".to_vec(), Object::Dict(res));
            })?;
        }
    }

    Ok(())
}
