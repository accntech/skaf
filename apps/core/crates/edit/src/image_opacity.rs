//! Opacity of individual image and form paints, with private graphics-state scopes.

use std::collections::HashMap;
use std::sync::Arc;

use craft_pdf::cos::content::Op;
use craft_pdf::cos::{Dict, Document, Object};

use crate::EditError;
use crate::images::{PageImage, page_images};
use crate::text::{content_streams, joined};

const PREFIX: &str = "PCAlpha";
const MAX_NAME_TRIES: u32 = 64;
const MAX_DEPTH: usize = 4096;
const MAX_FORMS_READ: usize = 64;
const MAX_FORM_BYTES: usize = 8 * 1024 * 1024;
const SAME: f64 = 1e-6;

/// The fill opacity at each image paint, in the order returned by `page_images`.
pub fn image_opacities(doc: &Document, page: usize) -> Result<Vec<f64>, EditError> {
    let page_object = crate::images::page_of(doc, page)?;
    let contents = content_streams(doc, &page_object.dict)?;
    let parsed = joined(&contents).parse();
    let resources = resource(doc, &page_object.dict, b"Resources");
    let states = resources.as_deref().and_then(Object::as_dict).and_then(|dict| resource(doc, dict, b"ExtGState"));
    let states = states.as_deref().and_then(Object::as_dict);
    let scan = AlphaScan::read(doc, states, &parsed.ops, None)?;
    Ok(page_images(doc, page)?
        .into_iter()
        .map(|image| scan.images.binary_search_by_key(&image.op, |sample| sample.op).ok().map_or(1.0, |index| scan.images[index].actual))
        .collect())
}

/// Set the fill and stroke opacity of one image or an ungrouped form.
pub(crate) fn set_image_opacity(doc: &mut Document, page: usize, image: &PageImage, alpha: f64) -> Result<(), EditError> {
    if !(0.0..=1.0).contains(&alpha) {
        return Err(EditError::Invalid("the opacity must be a number from 0 to 1".into()));
    }
    let page = crate::images::page_of(doc, page)?;
    let contents = content_streams(doc, &page.dict)?;
    crate::text::drawn_before_damage(&contents, image.stream)?;
    let joined = joined(&contents);
    let parsed = joined.parse().ops;
    let end = crate::text::first_op_after_damage(&contents, &joined, &parsed);
    let Some(draw) = parsed.get(image.op).filter(|op| op.is("Do")) else {
        return Err(EditError::Invalid("the image operation is missing".into()));
    };

    let resources = resource(doc, &page.dict, b"Resources").unwrap_or_else(|| Arc::new(Object::Dict(Dict::new())));
    let mut page_resources = resources.as_dict().cloned().unwrap_or_default();
    if let Some(drawing) = draw.name(0).and_then(|name| resource_entry(doc, &resources, b"XObject", name))
        && form_overrides_alpha(doc, drawing, Arc::clone(&resources))
    {
        return Err(EditError::Invalid("the artwork sets its own opacity, which would replace the one set around it".into()));
    }
    let mut states = resource(doc, &page_resources, b"ExtGState").as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
    let scope = opacity_scope(doc, &states, &parsed, image.op, end);
    let scan = AlphaScan::read(doc, Some(&states), &parsed, scope.map(|scope| scope.state))?;
    let sample = scan
        .images
        .binary_search_by_key(&image.op, |sample| sample.op)
        .ok()
        .map(|at| scan.images[at])
        .ok_or_else(|| EditError::Invalid("the image operation is missing".into()))?;
    if (alpha - sample.actual).abs() < SAME {
        return Err(EditError::Invalid(format!("the image is already at {}% opacity", (alpha * 100.0).round())));
    }
    let remove = (alpha - 1.0).abs() < SAME && (sample.without - 1.0).abs() < SAME;
    if !remove && scope.is_none() && sample.depth == MAX_DEPTH {
        return Err(depth_error());
    }
    let replacement = if remove {
        None
    } else {
        let name = reserve_alpha(doc, &mut states, alpha)?;
        Some(Op::new("gs", vec![Object::Name(name)]))
    };

    let at = image.op;
    let bare = scope.filter(|scope| scope.state + 1 == at && scope.close == at + 1 && replacement.is_none());
    let updated = crate::text::splice(&joined, &parsed, |index| {
        if let Some(scope) = bare
            && [scope.open, scope.state, scope.close].contains(&index)
        {
            return (Vec::new(), false);
        }
        if scope.is_some_and(|scope| scope.state == index) {
            return (replacement.clone().into_iter().collect(), false);
        }
        if scope.is_none()
            && index == at
            && let Some(replacement) = &replacement
        {
            return (vec![Op::new("q", vec![]), replacement.clone(), draw.clone(), Op::new("Q", vec![])], false);
        }
        (Vec::new(), true)
    });
    let rewritten = crate::text::rewritten_contents(doc, &contents, updated)?;
    page_resources.set(b"ExtGState".to_vec(), Object::Dict(states));
    doc.update_dict(page.obj, |page| {
        page.set(b"Contents".to_vec(), rewritten);
        page.set(b"Resources".to_vec(), Object::Dict(page_resources));
    })?;
    Ok(())
}

fn resource(doc: &Document, dictionary: &Dict, key: &[u8]) -> Option<Arc<Object>> {
    dictionary.get(key).map(|value| doc.resolve(value)).filter(|value| value.as_dict().is_some())
}

fn resource_entry(doc: &Document, resources: &Object, group: &[u8], name: &[u8]) -> Option<Arc<Object>> {
    let group = resource(doc, resources.as_dict()?, group)?;
    Some(doc.resolve(group.as_dict()?.get(name)?))
}

/// Follow ungrouped form draws as a bounded worklist. A transparency group is painted at the
/// surrounding opacity as one object, so its internal graphics states are outside this walk.
fn form_overrides_alpha(doc: &Document, first: Arc<Object>, inherited: Arc<Object>) -> bool {
    let mut available = MAX_FORMS_READ;
    let mut pending = vec![(first, inherited)];
    while let Some((drawing, inherited)) = pending.pop() {
        let Object::Stream(form) = drawing.as_ref() else { continue };
        if form.dict.name(b"Subtype") != Some(b"Form") || form.dict.contains(b"Group") {
            continue;
        }
        let Some(left) = available.checked_sub(1) else { return true };
        available = left;
        let Ok(bytes) = form.decoded_strict_within(MAX_FORM_BYTES) else { return true };
        let resources = resource(doc, &form.dict, b"Resources").unwrap_or(inherited);
        let start = pending.len();
        for operator in craft_pdf::cos::content::parse(&bytes).ops {
            let Some(name) = operator.name(0) else { continue };
            match operator.op.as_slice() {
                b"gs" => {
                    if resource_entry(doc, &resources, b"ExtGState", name)
                        .as_deref()
                        .and_then(Object::as_dict)
                        .is_some_and(|dict| dict.contains(b"CA") || dict.contains(b"ca"))
                    {
                        return true;
                    }
                }
                b"Do" => {
                    if let Some(child) = resource_entry(doc, &resources, b"XObject", name)
                        && matches!(child.as_ref(), Object::Stream(form) if form.dict.name(b"Subtype") == Some(b"Form") && !form.dict.contains(b"Group"))
                    {
                        if pending.len() == available {
                            return true;
                        }
                        pending.push((child, Arc::clone(&resources)));
                    }
                }
                _ => {}
            }
        }
        pending[start..].reverse();
    }
    false
}

fn reserve_alpha(doc: &Document, states: &mut Dict, alpha: f64) -> Result<Vec<u8>, EditError> {
    let root = format!("{PREFIX}{}", (1000.0 * alpha).round() as i64);
    let names = std::iter::once(root.clone()).chain((1..=MAX_NAME_TRIES).map(|number| format!("{root}_{number}")));
    for name in names {
        let key = name.into_bytes();
        if let Some(existing) = states.get(&key) {
            let object = doc.resolve(existing);
            let reusable = object
                .as_dict()
                .is_some_and(|dict| alpha_only(dict) && [b"CA", b"ca"].iter().all(|key| alpha_entry(doc, dict, key.as_slice()) == Some(alpha)));
            if !reusable {
                continue;
            }
        }
        let state = [(b"Type".as_slice(), Object::name("ExtGState")), (b"CA", Object::Real(alpha)), (b"ca", Object::Real(alpha))]
            .into_iter()
            .map(|(key, value)| (key.to_vec(), value))
            .collect::<Dict>();
        states.set(key.clone(), Object::Dict(state));
        return Ok(key);
    }
    Err(EditError::Invalid("the page has too many graphics states with this name".into()))
}

#[derive(Clone, Copy)]
struct OpacityScope {
    open: usize,
    state: usize,
    close: usize,
}

/// Identify private scopes containing this paint. A prior paint or an overriding gs invalidates
/// a candidate opener; a later paint invalidates every candidate still open.
fn opacity_scope(doc: &Document, states: &Dict, ops: &[Op], target: usize, end: usize) -> Option<OpacityScope> {
    enum BeforeTarget {
        NoCandidate,
        PrivateStateCandidate { open: usize, state: usize },
    }

    let mut stack = Vec::new();
    let mut candidate = BeforeTarget::NoCandidate;
    for (index, op) in ops.iter().take(target).enumerate() {
        match op.op.as_slice() {
            b"q" => {
                if stack.len() == MAX_DEPTH {
                    return None;
                }
                stack.push(index);
            }
            b"Q" => {
                if let Some(closed) = stack.pop()
                    && matches!(candidate, BeforeTarget::PrivateStateCandidate { open, .. } if open == closed)
                {
                    candidate = BeforeTarget::NoCandidate;
                }
            }
            b"gs" => {
                candidate = match stack.last().copied() {
                    Some(open) if open + 1 == index => BeforeTarget::PrivateStateCandidate { open, state: index },
                    _ => BeforeTarget::NoCandidate,
                };
            }
            _ if paints(op) => candidate = BeforeTarget::NoCandidate,
            _ => {}
        }
    }

    let BeforeTarget::PrivateStateCandidate { open, state } = candidate else { return None };
    let mut depth = stack.len().checked_sub(stack.iter().position(|&entry| entry == open)?)?;
    for (close, op) in ops.iter().enumerate().take(end).skip(target + 1) {
        match op.op.as_slice() {
            b"q" => depth += 1,
            b"Q" => {
                depth -= 1;
                if depth == 0 {
                    return ops.get(state).filter(|op| owned_state(doc, states, op)).map(|_| OpacityScope { open, state, close });
                }
            }
            _ if paints(op) => return None,
            _ => {}
        }
    }
    None
}

fn owned_state(doc: &Document, states: &Dict, op: &Op) -> bool {
    if !op.is("gs") {
        return false;
    }
    let Some(name) = op.name(0).filter(|name| name.starts_with(PREFIX.as_bytes())) else { return false };
    let Some(raw) = states.get(name) else { return false };
    doc.resolve(raw).as_dict().is_some_and(alpha_only)
}

fn alpha_only(dict: &Dict) -> bool {
    dict.iter().all(|(key, _)| matches!(key.as_slice(), b"Type" | b"CA" | b"ca"))
}

fn alpha_entry(doc: &Document, dict: &Dict, key: &[u8]) -> Option<f64> {
    let raw = dict.get(key)?;
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    resolved.as_deref().unwrap_or(raw).as_f64()
}

fn paints(op: &Op) -> bool {
    matches!(op.op.as_slice(), b"Do" | b"Tj" | b"TJ" | b"'" | b"\"" | b"sh" | b"BI" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*")
}

#[derive(Clone, Copy)]
struct ImageAlpha {
    op: usize,
    actual: f64,
    without: f64,
    depth: usize,
}

struct AlphaScan {
    images: Vec<ImageAlpha>,
}

impl AlphaScan {
    fn read(doc: &Document, states: Option<&Dict>, ops: &[Op], omit: Option<usize>) -> Result<Self, EditError> {
        let mut images = Vec::new();
        let mut current = [1.0; 2];
        let mut saves = Vec::new();
        let mut opacity = HashMap::new();
        for (index, operator) in ops.iter().enumerate() {
            match operator.op.as_slice() {
                b"q" if saves.len() == MAX_DEPTH => return Err(depth_error()),
                b"q" => saves.push(current),
                b"Q" => current = saves.pop().unwrap_or(current),
                b"gs" => {
                    let Some(name) = operator.name(0) else { continue };
                    let value = opacity.entry(name).or_insert_with(|| {
                        let state = doc.resolve(states?.get(name)?);
                        let alpha = alpha_entry(doc, state.as_dict()?, b"ca")?;
                        alpha.is_finite().then(|| alpha.clamp(0.0, 1.0))
                    });
                    if let Some(value) = *value {
                        current[0] = value;
                        if omit != Some(index) {
                            current[1] = value;
                        }
                    }
                }
                b"Do" => images.push(ImageAlpha { op: index, actual: current[0], without: current[1], depth: saves.len() }),
                _ => {}
            }
        }
        Ok(Self { images })
    }
}

fn depth_error() -> EditError {
    EditError::Invalid("the image graphics state is too deeply nested".into())
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn image_opacity_scope_requires_one_private_graphics_state_and_paint() {
        let doc = Document::new_empty();
        let mut alpha = Dict::new();
        alpha.set(b"ca".to_vec(), Object::Real(0.5));
        let mut states = Dict::new();
        states.set(b"PCAlpha1".to_vec(), Object::Dict(alpha));

        for (names, expected) in [
            (&["q", "gs", "q", "Do", "Q", "Q"][..], Some((0, 1, 5))),
            (&["q", "gs", "f", "Do", "Q"][..], None),
            (&["q", "gs", "Do", "q", "f", "Q", "Q"][..], None),
            (&["q", "gs", "q", "gs", "Do", "Q", "Q"][..], Some((2, 3, 5))),
            (&["q", "gs", "q", "gs", "Q", "Do", "Q"][..], None),
        ] {
            let target = names.iter().position(|&name| name == "Do").unwrap();
            let ops = names
                .iter()
                .map(|&name| {
                    let operands = if name == "gs" { vec![Object::name("PCAlpha1")] } else { Vec::new() };
                    Op::new(name, operands)
                })
                .collect::<Vec<_>>();
            let scope = opacity_scope(&doc, &states, &ops, target, ops.len()).map(|scope| (scope.open, scope.state, scope.close));
            assert_eq!(scope, expected, "{names:?}");
        }
    }
}
