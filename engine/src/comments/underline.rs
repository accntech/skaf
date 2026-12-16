//! Baya PDF chooses a width per text quad. Keep its native underline paths,
//! colour and opacity, but use the explicit stroke width when one is set.
use craft_pdf::cos::{Dict, Document, Object, Stream};
use baya_pdf_annot::AnnotError;

fn stroke_width(doc: &Document, dict: &Dict) -> Option<f64> {
    let bs = doc.resolve(dict.get(b"BS")?);
    doc.resolve(bs.as_dict()?.get(b"W")?).as_f64().filter(|w| w.is_finite() && *w > 0.)
}

pub(crate) fn width(doc: &Document, page: usize, index: usize) -> Option<f64> {
    let (_, list) = super::annotations(doc, page)?;
    let annot = doc.resolve(list.as_array()?.get(index)?);
    stroke_width(doc, annot.as_dict()?)
}

/// Start from the text each time so a thinner stroke also shrinks the selection.
/// Half the line width on each edge covers any orientation of the quads.
fn stroke_bounds(doc: &Document, dict: &Dict, width: f64) -> Option<Object> {
    let points = doc.resolve(dict.get(b"QuadPoints")?);
    let quads = baya_pdf_geom::quad_points::usable_quads(points.as_array()?.iter().map(|p| doc.resolve(p).as_f64()));
    let [x, y, ..] = *quads.first()?;
    let mut bounds = [x, y, x, y];
    for &[x, y] in quads.as_flattened().as_chunks::<2>().0 {
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
    }
    let [l, b, r, t] = bounds;
    let half = width / 2.;
    Some(Object::Array([l - half, b - half, r + half, t + half].map(Object::Real).into()))
}

/// Only called immediately after Baya PDF creates a fresh normal appearance.
/// Style edits already write /BS /W. Creation needs to store it here.
pub(crate) fn apply(doc: &mut Document, page: usize, index: usize, initial_width: Option<f64>) -> Result<(), AnnotError> {
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (_, list) = super::annotations(doc, page).ok_or_else(missing)?;
    let reference = list.as_array().and_then(|a| a.get(index)).and_then(Object::as_ref).ok_or_else(missing)?;
    let annotation = doc.get(reference);
    let dict = annotation.as_dict().ok_or_else(missing)?;
    if dict.name(b"Subtype") != Some(b"Underline") {
        return Ok(());
    }
    let Some(width) = initial_width.or_else(|| stroke_width(doc, dict)).filter(|w| *w > 0.) else {
        // Older underlines without a width keep their automatic line weights.
        return Ok(());
    };
    let invalid = || AnnotError::Invalid("invalid underline appearance".into());
    let ap = dict.get(b"AP").and_then(Object::as_dict).and_then(|d| d.reference(b"N")).ok_or_else(invalid)?;
    let normal = doc.get(ap);
    let Object::Stream(form) = normal.as_ref() else { return Err(invalid()) };
    let rect = stroke_bounds(doc, dict, width).ok_or_else(invalid)?;
    let data = form.decoded()?;
    let mut out = Vec::with_capacity(data.len());
    for mut op in craft_pdf::cos::content::ops(&data) {
        if op.is("w") {
            op.operands = vec![Object::Real(width)];
        }
        craft_pdf::cos::content::write_op(&op, &mut out);
    }
    // Viewers map the form's bounding box onto /Rect. Keep the mapping 1:1.
    let mut form_dict = form.dict.clone();
    form_dict.set(b"BBox".to_vec(), rect.clone());
    doc.set(ap, Object::Stream(Stream::flate(form_dict, &out)));
    doc.update_dict(reference, |d| {
        d.set(b"Rect".to_vec(), rect);
        if initial_width.is_some() {
            let mut bs = Dict::new();
            bs.set(b"W".to_vec(), Object::Real(width));
            d.set(b"BS".to_vec(), bs);
        }
    })?;
    Ok(())
}
