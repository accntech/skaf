//! Convert colours (Acrobat's Print production ▸ Convert Colors): every colour
//! operator in the page content and the artwork it draws is rewritten in a target space -
//! grayscale, RGB or CMYK - by the standard device formulas (no ICC profile is applied), black
//! preserved on request; pictures are re-encoded through a helper the caller supplies.
//!
//! This is not a prepress separation. No ICC profile, rendering intent or output intent is
//! used, so the numbers are not calibrated for any press, and the catalog's `/OutputIntents`
//! stay as they were. A PDF/A or PDF/X file may no longer conform afterwards, and still says it
//! does: nothing here changes what it declares (the `doc_convert_colours` tool lists what it
//! declared; `standards_remove_id` takes that off).
//!
//! Spot colours are converted, not kept: Separation and DeviceN through a Type 2 tint transform
//! into their alternate space, any other tint transform as a gray of the strongest tint's
//! darkness (the hue is lost). `/All` converts like any other; `/None` paints nothing and stays.
//! Patterns, shadings, inline images and transparency group spaces stay as they are.
//!
//! Soft masks are not touched: a picture keeps the one it has. The helper leaves a picture alone
//! when it cannot re-encode it (indexed, CMYK, not 8-bit, an explicit mask, a matted soft mask,
//! JPEG 2000 ...); those that are not in the target already are counted in
//! [`Converted::images_left`].

use craft_pdf::cos::content::{Op, parse, serialize_ops};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};
use std::collections::{HashMap, HashSet};

use crate::colour::{Space, rgb, space_of};
use crate::page_streams::PageStreams;
use crate::{EditError, check, page_list};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourTarget {
    Gray,
    Rgb,
    Cmyk,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConvertColours {
    pub target: ColourTarget,
    /// Pure black stays 100% K (or gray 0) rather than a mix.
    pub preserve_black: bool,
    /// Re-encode pictures too (through the caller's helper).
    pub images: bool,
    /// The appearance streams of the pages' comments and form fields too.
    pub annotations: bool,
}

impl Default for ConvertColours {
    fn default() -> Self {
        Self { target: ColourTarget::Gray, preserve_black: true, images: true, annotations: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Converted {
    /// Colour operators rewritten.
    pub colours: usize,
    /// Pictures re-encoded.
    pub images: usize,
    /// Pictures not in the target space that could not be re-encoded and are left as they were.
    pub images_left: usize,
    /// Pages on which something changed.
    pub pages: usize,
}

/// Re-encode one image stream in the target space, if it can be: the caller's (the optimizer
/// knows how to decode and encode pictures; the edit crate does not).
pub type ImageRecolour<'a> = dyn FnMut(&Document, &Stream, ColourTarget) -> Option<Stream> + 'a;

fn luma(c: [f64; 3]) -> f64 {
    (0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]).clamp(0.0, 1.0)
}

/// sRGB → the target's components.
pub fn components(target: ColourTarget, c: [f64; 3], preserve_black: bool) -> Vec<f64> {
    let maximum = c.into_iter().fold(0_f64, f64::max);
    let black = preserve_black && c.into_iter().all(|v| v < 0.02);
    match target {
        ColourTarget::Rgb => Vec::from(c),
        ColourTarget::Gray => vec![if black { 0. } else { luma(c) }],
        ColourTarget::Cmyk if black || 1. - maximum >= 0.999 => vec![0., 0., 0., 1.],
        ColourTarget::Cmyk => {
            let mut result = Vec::with_capacity(4);
            result.extend(c.map(|channel| ((maximum - channel) / maximum).clamp(0., 1.)));
            result.push(1. - maximum);
            result
        }
    }
}

fn op_for(target: ColourTarget, stroke: bool) -> &'static str {
    match (target, stroke) {
        (ColourTarget::Gray, false) => "g",
        (ColourTarget::Gray, true) => "G",
        (ColourTarget::Rgb, false) => "rg",
        (ColourTarget::Rgb, true) => "RG",
        (ColourTarget::Cmyk, false) => "k",
        (ColourTarget::Cmyk, true) => "K",
    }
}

/// Whether a `cs` operand names DeviceCMYK itself (directly or through a `/ColorSpace`
/// resource), whose initial colour is black, unlike an ICC CMYK space's all-zero white.
fn device_cmyk(doc: &Document, operand: &Object, cs_res: &Dict) -> bool {
    fn follow(doc: &Document, resources: &Dict, value: &Object, left: u8) -> bool {
        let resolved = doc.resolve(value);
        let next = match &*resolved {
            Object::Name(n) if matches!(n.as_slice(), b"DeviceCMYK" | b"CMYK") => return true,
            Object::Name(n) => resources.get(n),
            Object::Array(a) if a.len() == 1 => a.first(),
            _ => None,
        };
        left > 0 && next.is_some_and(|x| follow(doc, resources, x, left - 1))
    }
    follow(doc, cs_res, operand, 8)
}

fn r3(v: f64) -> Object {
    Object::Real((v * 1000.0).round() / 1000.0)
}

/// The current fill and stroke spaces (None = a device space set by g/rg/k, which the
/// converted operator sets again), with the q/Q stack: what one content stream leaves for the
/// next on the same page.
#[derive(Clone, Debug, Default)]
struct State {
    fill: Option<Space>,
    stroke: Option<Space>,
    stack: std::collections::VecDeque<(Option<Space>, Option<Space>)>,
}

/// Rewrite one content stream's colour operators, starting from `state` and leaving in it the
/// state at the stream's end. `cs_res` is its `/ColorSpace` resource dictionary. Returns the
/// new bytes when anything changed, and how many operators.
fn rewrite(data: &[u8], state: &mut State, doc: &Document, cs_res: &Dict, settings: &ConvertColours) -> (Option<Vec<u8>>, usize) {
    let mut ops = parse(data).ops;
    let mut changed = 0;
    let mut numbers = Vec::new();
    for op in &mut ops {
        let code = op.op.as_slice();
        if code == b"q" {
            if state.stack.len() == 512 {
                state.stack.pop_front();
            }
            state.stack.push_back((state.fill.clone(), state.stroke.clone()));
            continue;
        }
        if code == b"Q" {
            if let Some((fill, stroke)) = state.stack.pop_back() {
                state.fill = fill;
                state.stroke = stroke;
            }
            continue;
        }
        let stroke = code.first().is_some_and(u8::is_ascii_uppercase);
        let active = if stroke { &mut state.stroke } else { &mut state.fill };
        let colour = match code {
            b"cs" | b"CS" => {
                let operand = op.operands.first();
                let space = active.insert(operand.map(|v| space_of(doc, v, cs_res, 0)).unwrap_or(Space::Gray));
                let initial: &[f64] = match space {
                    Space::Pattern => continue,
                    Space::Tint { .. } => &[1.; 8],
                    Space::Cmyk if operand.is_some_and(|v| device_cmyk(doc, v, cs_res)) => &[0., 0., 0., 1.],
                    _ => &[],
                };
                rgb(space, initial)
            }
            b"g" | b"G" | b"rg" | b"RG" | b"k" | b"K" | b"sc" | b"SC" | b"scn" | b"SCN" => {
                let device = match code {
                    b"g" | b"G" => Some(Space::Gray),
                    b"rg" | b"RG" => Some(Space::Rgb),
                    b"k" | b"K" => Some(Space::Cmyk),
                    _ => None,
                };
                if let Some(space) = &device {
                    *active = None;
                    if in_target(space, settings.target) {
                        continue;
                    }
                } else if matches!(active, Some(Space::Pattern)) || (active.is_none() && op.operands.iter().any(|v| v.as_name().is_some())) {
                    continue;
                }
                numbers.clear();
                numbers.extend(op.operands.iter().filter_map(Object::as_f64));
                let inferred = match numbers.len() {
                    1 => Space::Gray,
                    4 => Space::Cmyk,
                    _ => Space::Rgb,
                };
                rgb(device.as_ref().or(active.as_ref()).unwrap_or(&inferred), &numbers)
            }
            _ => continue,
        };
        *op = Op::new(op_for(settings.target, stroke), components(settings.target, colour, settings.preserve_black).into_iter().map(r3).collect());
        changed += 1;
    }
    ((changed != 0).then(|| serialize_ops(&ops)), changed)
}

/// Whether `space`'s colours are `target`'s (an indexed space's are its base's).
fn in_target(space: &Space, target: ColourTarget) -> bool {
    let mut underlying = space;
    while let Space::Indexed { base, .. } = underlying {
        underlying = base;
    }
    matches!((target, underlying), (ColourTarget::Gray, Space::Gray) | (ColourTarget::Rgb, Space::Rgb) | (ColourTarget::Cmyk, Space::Cmyk))
}

/// Whether the picture `s` is outside `target`: a stencil mask has no colours of its own (it
/// paints with the fill colour, which is converted).
fn needs_converting(doc: &Document, s: &Stream, target: ColourTarget) -> bool {
    if let Some(mask) = s.dict.get(b"ImageMask")
        && matches!(&*doc.resolve(mask), Object::Bool(true))
    {
        return false;
    }
    s.dict.get(b"ColorSpace").is_none_or(|v| !in_target(&space_of(doc, v, &Dict::new(), 0), target))
}

fn stream_of(doc: &Document, r: ObjRef) -> Option<Stream> {
    match &*doc.get(r) {
        Object::Stream(s) => Some(s.clone()),
        _ => None,
    }
}

fn cs_resources(doc: &Document, resources: Option<&Dict>) -> Dict {
    resources.and_then(|r| r.get(b"ColorSpace")).map(|c| doc.resolve(c)).and_then(|c| c.as_dict().cloned()).unwrap_or_default()
}

/// What a run keeps across pages: each XObject already handled, and the object that now
/// stands for it (itself, or the converted copy made because a page not being converted draws
/// it too); and the XObjects those other pages draw.
struct Run {
    done: HashMap<ObjRef, ObjRef>,
    shared: HashSet<ObjRef>,
}

/// The XObjects (forms and images, and those the forms draw), and appearance streams, that
/// the pages not in `pages` draw: converting one of those in place would change those pages.
fn drawn_elsewhere(doc: &Document, pages: &[usize]) -> HashSet<ObjRef> {
    crate::page_streams::shared_drawings(doc, pages, false)
}

/// Store a converted XObject: in place, or, when another page draws `r` too, as a new object
/// the caller points to instead. Returns the object that now stands for `r`.
fn put(doc: &mut Document, run: &mut Run, r: ObjRef, obj: Object) -> ObjRef {
    let to = if run.shared.contains(&r) {
        doc.add(obj)
    } else {
        doc.set(r, obj);
        r
    };
    run.done.insert(r, to);
    to
}

/// Convert the XObjects of `resources`: forms rewritten (and their own XObjects after them),
/// images through `recolour`. Each object is converted once; one that a page not being
/// converted draws is converted as a copy, and the returned `/XObject` dictionary, when there
/// is one, points at the copies (the caller puts it in `resources`' place). When `may_copy` is
/// false the caller cannot do that, so such objects are left alone.
fn convert_xobjects(
    doc: &mut Document,
    resources: Option<&Dict>,
    settings: &ConvertColours,
    recolour: &mut ImageRecolour<'_>,
    run: &mut Run,
    result: &mut Converted,
    may_copy: bool,
) -> Option<Dict> {
    struct Form {
        name: Vec<u8>,
        id: ObjRef,
        stream: Stream,
        resources: Option<Dict>,
        data: Option<Vec<u8>>,
        n: usize,
    }
    struct Frame {
        entries: std::vec::IntoIter<(Vec<u8>, ObjRef)>,
        original: Dict,
        repointed: bool,
        may_copy: bool,
        parent: Option<Form>,
    }
    impl Frame {
        fn new(doc: &Document, res: Option<&Dict>, may_copy: bool) -> Self {
            let group = res.and_then(|r| r.get(b"XObject")).map(|v| doc.resolve(v));
            let original = group.as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
            let entries = original.iter().filter_map(|(name, v)| Some((name.clone(), v.as_ref()?))).collect::<Vec<_>>().into_iter();
            Self { entries, original, repointed: false, may_copy, parent: None }
        }
        fn point(&mut self, name: Vec<u8>, from: ObjRef, to: ObjRef) {
            if from != to {
                self.original.set(name, Object::Ref(to));
                self.repointed = true;
            }
        }
    }
    let mut frames = vec![Frame::new(doc, resources, may_copy)];
    while let Some(current) = frames.last_mut() {
        let Some((name, id)) = current.entries.next() else {
            let frame = frames.pop()?;
            let children = frame.repointed.then_some(frame.original);
            let Some(Form { name, id, mut stream, resources, data, n }) = frame.parent else {
                return children;
            };
            if children.is_none() && data.is_none() {
                continue;
            }
            if let Some(children) = children {
                let mut resources = resources.unwrap_or_default();
                resources.set(b"XObject".to_vec(), Object::Dict(children));
                stream.dict.set(b"Resources".to_vec(), Object::Dict(resources));
            }
            if let Some(data) = data {
                for key in [b"Length".as_slice(), b"Filter", b"DecodeParms"] {
                    stream.dict.remove(key);
                }
                stream = Stream::flate(stream.dict, &data);
                result.colours += n;
            }
            let target = put(doc, run, id, Object::Stream(stream));
            frames.last_mut()?.point(name, id, target);
            continue;
        };
        if let Some(&target) = run.done.get(&id) {
            current.point(name, id, target);
            continue;
        }
        if !current.may_copy && run.shared.contains(&id) {
            continue;
        }
        run.done.insert(id, id);
        let Some(stream) = stream_of(doc, id) else { continue };
        match stream.dict.name(b"Subtype") {
            Some(b"Form") => {
                let own = stream.dict.get(b"Resources").map(|v| doc.resolve(v)).and_then(|v| v.as_dict().cloned());
                let (data, n) = stream
                    .decoded()
                    .ok()
                    .map_or((None, 0), |bytes| rewrite(&bytes, &mut State::default(), doc, &cs_resources(doc, own.as_ref()), settings));
                let mut child = Frame::new(doc, own.as_ref(), true);
                child.parent = Some(Form { name, id, stream, resources: own, data, n });
                frames.push(child);
            }
            Some(b"Image") if settings.images => {
                if let Some(image) = recolour(doc, &stream, settings.target) {
                    result.images += 1;
                    let target = put(doc, run, id, Object::Stream(image));
                    current.point(name, id, target);
                } else {
                    result.images_left += usize::from(needs_converting(doc, &stream, settings.target));
                }
            }
            _ => {}
        }
    }
    None
}

/// Convert the colours on `pages` (0-based). An object that pages not in `pages` also draw is
/// converted as a copy for these pages, so the others keep their colours.
pub fn convert_colours(
    doc: &mut Document,
    pages: &[usize],
    settings: &ConvertColours,
    recolour: &mut ImageRecolour<'_>,
) -> Result<Converted, EditError> {
    let pages_in_file = page_list(doc);
    check(pages, pages_in_file.len())?;
    let mut run = Run { done: HashMap::new(), shared: drawn_elsewhere(doc, pages) };
    let mut totals = Converted::default();
    let mut visited = HashSet::new();
    for &index in pages {
        let original = &pages_in_file[index];
        let refreshed = (!visited.insert(original.obj)).then(|| page_list(doc).get(index).cloned()).flatten();
        let page = refreshed.as_ref().unwrap_or(original);
        let local = page.dict.get(b"Resources").map(|v| doc.resolve(v));
        let resources = local.as_deref().and_then(Object::as_dict);
        let before = (totals.images, totals.colours);
        if let Some(streams) = PageStreams::read(doc, &page.dict) {
            let cs = cs_resources(doc, resources);
            let mut state = State::default();
            let updates = streams
                .data
                .iter()
                .map(|data| {
                    let (update, n) = rewrite(data, &mut state, doc, &cs, settings);
                    totals.colours += n;
                    update
                })
                .collect();
            streams.write(doc, page.obj, updates)?;
        }
        if let Some(objects) = convert_xobjects(doc, resources, settings, recolour, &mut run, &mut totals, true) {
            let mut own = resources.cloned().unwrap_or_default();
            own.set(b"XObject".to_vec(), Object::Dict(objects));
            doc.update_dict(page.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(own)))?;
        }
        if settings.annotations {
            let annotations = page.dict.get(b"Annots").map(|v| doc.resolve(v));
            for id in annotations.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref) {
                let annot = doc.get(id);
                let appearance = annot.as_dict().and_then(|d| d.get(b"AP")).map(|v| doc.resolve(v));
                let mut refs = Vec::new();
                for (_, v) in appearance.as_deref().and_then(Object::as_dict).into_iter().flat_map(Dict::iter) {
                    match &*doc.resolve(v) {
                        Object::Stream(_) => refs.extend(v.as_ref()),
                        Object::Dict(states) => refs.extend(states.iter().filter_map(|(_, s)| s.as_ref())),
                        _ => {}
                    }
                }
                let mut x = Dict::new();
                for (k, r) in refs.into_iter().enumerate() {
                    x.set(k.to_string().into_bytes(), Object::Ref(r));
                }
                let mut res = Dict::new();
                res.set(b"XObject".to_vec(), Object::Dict(x));
                convert_xobjects(doc, Some(&res), settings, recolour, &mut run, &mut totals, false);
            }
        }
        totals.pages += usize::from(before != (totals.images, totals.colours));
    }
    Ok(totals)
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{Dict, Document, Object, Stream};

    use super::{ColourTarget, ConvertColours, State, device_cmyk, rewrite};

    #[test]
    fn nested_device_cmyk_resource_chain_keeps_black_initial_colour() {
        let mut doc = Document::new_empty();
        let mut icc_dict = Dict::new();
        icc_dict.set(b"N".to_vec(), Object::Int(4));
        let icc_ref = doc.add(Object::Stream(Stream::from_raw(icc_dict, Vec::new())));

        let mut cs_res = Dict::new();
        cs_res.set(b"A".to_vec(), Object::name("B"));
        cs_res.set(b"B".to_vec(), Object::name("DeviceCMYK"));
        cs_res.set(b"C1".to_vec(), Object::name("C2"));
        cs_res.set(b"C2".to_vec(), Object::name("C1"));
        cs_res.set(b"Icc".to_vec(), Object::Array(vec![Object::name("ICCBased"), Object::Ref(icc_ref)]));

        assert!(device_cmyk(&doc, &Object::name("A"), &cs_res));
        assert!(!device_cmyk(&doc, &Object::name("C1"), &cs_res));
        assert!(!device_cmyk(&doc, &Object::name("Icc"), &cs_res));

        let settings = ConvertColours { target: ColourTarget::Gray, preserve_black: false, ..ConvertColours::default() };
        let mut state = State::default();
        let (rewritten, count) = rewrite(b"/A cs 0 0 10 10 re f", &mut state, &doc, &cs_res, &settings);
        assert_eq!(count, 1);
        let text = String::from_utf8_lossy(rewritten.as_deref().unwrap_or_default());
        assert!(text.contains("0 g"), "expected black (0 g) initial colour for chained DeviceCMYK: {text}");
    }
}
