//! Annotation colors and hit regions. Annotation flags apply to cosmetic covers
//! only. A pending redaction needs review even if it has been hidden.

use crate::{AuditError, Box2, Colour, FindingKind, brightness};
use craft_pdf::cos::{Dict, Document, Object};
use std::sync::Arc;

pub(super) fn field(doc: &Document, d: &Dict, key: &[u8]) -> Option<Arc<Object>> {
    d.get(key).map(|item| doc.resolve(item))
}

pub(super) fn numbers<const N: usize>(doc: &Document, items: &[Object]) -> Option<[f64; N]> {
    if items.len() != N {
        return None;
    }
    let mut values = [0.; N];
    for (slot, obj) in values.iter_mut().zip(items) {
        *slot = doc.resolve(obj).as_f64().filter(|n| n.is_finite())?;
    }
    Some(values)
}

pub(super) fn array<const N: usize>(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; N]> {
    numbers(doc, field(doc, dict, key)?.as_array()?)
}

fn colour(doc: &Document, dict: &Dict, key: &[u8]) -> Option<Colour> {
    let values = field(doc, dict, key)?;
    let a = values.as_array()?;
    match a.len() {
        1 => Some([numbers::<1>(doc, a)?[0]; 3]),
        3 => numbers(doc, a),
        4 => {
            let [c, m, y, k] = numbers(doc, a)?;
            Some([c, m, y].map(|pigment| (1. - pigment) * (1. - k)))
        }
        _ => None,
    }
}

fn highlight_boxes(doc: &Document, d: &Dict, reuse: &mut Vec<Box2>) -> Result<(), AuditError> {
    let Some(obj) = field(doc, d, b"QuadPoints") else { return Ok(()) };
    let Some(coords) = obj.as_array().filter(|v| v.len().is_multiple_of(8)) else { return Ok(()) };
    if coords.len() / 8 > 65536 {
        return Err(AuditError::TooManyComparisons);
    }
    for q in coords.as_chunks::<8>().0 {
        let Some([a, b, c, d, e, f, g, h]) = numbers(doc, q) else {
            reuse.clear();
            break;
        };
        let bounds = [a.min(c).min(e).min(g), b.min(d).min(f).min(h), a.max(c).max(e).max(g), b.max(d).max(f).max(h)];
        if crate::area(&bounds) > 0. {
            reuse.push(bounds);
        }
    }
    Ok(())
}

pub(super) fn visit(
    doc: &Document,
    page: &Dict,
    mut emit: impl FnMut(FindingKind, Box2, &[Box2], Option<f64>) -> Result<(), AuditError>,
) -> Result<(), AuditError> {
    let Some(raw) = page.get(b"Annots") else { return Ok(()) };
    if matches!(raw, Object::Null) {
        return Ok(());
    }
    // resolve returns Null for unreadable references too. A failed lookup
    // must never turn a malformed annotation list into a clean audit.
    let annots = doc.resolve(raw);
    let mut regions = Vec::new();
    let items = annots.as_array().ok_or(AuditError::BadAnnots)?;
    if items.len() > 1 << 20 {
        return Err(AuditError::TooManyComparisons);
    }
    for item in items {
        let obj = doc.resolve(item);
        let dict = obj.as_dict().ok_or(AuditError::BadAnnots)?;
        let sub = field(doc, dict, b"Subtype");
        let Some(category @ (b"Square" | b"Highlight" | b"Redact")) = sub.as_deref().and_then(Object::as_name) else {
            continue;
        };
        let [a, b, c, d] = array(doc, dict, b"Rect").ok_or(AuditError::BadAnnots)?;
        let rect = [a.min(c), b.min(d), c.max(a), d.max(b)];
        if category == b"Redact" {
            emit(FindingKind::UnappliedMark, rect, &[rect], None)?;
            continue;
        }
        let flags = field(doc, dict, b"F").and_then(|x| x.as_int()).unwrap_or_default();
        if flags & (2 | 32) != 0 || field(doc, dict, b"CA").and_then(|x| x.as_f64()).is_some_and(|x| x < 1.) {
            continue;
        }
        let highlight = category == b"Highlight";
        let Some(rgb) = colour(doc, dict, if highlight { b"C" } else { b"IC" }) else {
            continue;
        };
        let luminance = brightness(rgb);
        regions.clear();
        if highlight {
            highlight_boxes(doc, dict, &mut regions)?;
        }
        if regions.is_empty() {
            regions.push(rect);
        }
        if !highlight && luminance >= 0.9 {
            emit(FindingKind::HiddenUnderWhite, rect, &regions, None)?;
        } else {
            emit(FindingKind::CoveredText, rect, &regions, Some(luminance))?;
        }
    }
    Ok(())
}
