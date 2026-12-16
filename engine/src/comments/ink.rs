use craft_pdf::cos::{Document, Object};
use baya_pdf_annot::{AnnotError, Meta};

const ANGLE: &[u8] = b"POXInkAngle";
const ASPECT: &[u8] = b"POXInkAspect";

fn valid(angle: f64, aspect: f64) -> bool {
    angle.abs() <= 360. && (0.0001..=10000.).contains(&aspect)
}

impl crate::Document {
    /// Only the local axes need private metadata. PDF readers draw and hit-test
    /// the transformed points directly, even if they discard these two keys.
    pub fn ink_orientation(&self, page: usize, index: usize) -> Option<[f64; 2]> {
        let doc = &self.editor.as_ref()?.cos;
        let (_, list) = super::annotations(doc, page)?;
        let object = doc.resolve(list.as_array()?.get(index)?);
        let dict = object.as_dict().filter(|d| d.name(b"Subtype") == Some(b"Ink"))?;
        let angle = doc.resolve(dict.get(ANGLE)?).as_f64()?;
        let aspect = doc.resolve(dict.get(ASPECT)?).as_f64()?;
        valid(angle, aspect).then_some([angle, aspect])
    }
}

pub(crate) fn transform(
    doc: &mut Document,
    page: usize,
    index: usize,
    rect: [f64; 4],
    [angle, aspect]: [f64; 2],
    strokes: &[Vec<[f64; 2]>],
    meta: &Meta,
) -> Result<(), AnnotError> {
    let [l, b, r, t] = rect;
    if !valid(angle, aspect)
        || ![l, b, r, t, r - l, t - b].into_iter().all(f64::is_finite)
        || r - l < 1.
        || t - b < 1.
        || strokes.is_empty()
        || strokes.iter().any(Vec::is_empty)
        || !strokes.iter().flatten().flatten().all(|v| v.is_finite())
    {
        return Err(AnnotError::Invalid("The drawing has invalid bounds or points.".into()));
    }
    // Baya PDF checks the lock, promotes inline annotations and updates the edit date.
    baya_pdf_annot::set_info(doc, page, index, None, None, None, meta)?;
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (_, list) = super::annotations(doc, page).ok_or_else(missing)?;
    let reference = list.as_array().and_then(|a| a.get(index)).and_then(Object::as_ref).ok_or_else(missing)?;
    if doc.get(reference).as_dict().and_then(|d| d.name(b"Subtype")) != Some(b"Ink") {
        return Err(AnnotError::Invalid("Select a drawing.".into()));
    }
    let lines = strokes.iter().map(|s| Object::Array(s.iter().flatten().copied().map(Object::Real).collect())).collect();
    doc.update_dict(reference, |d| {
        d.set(b"InkList".to_vec(), Object::Array(lines));
        d.set(b"Rect".to_vec(), Object::Array(rect.map(Object::Real).into()));
        d.set(ANGLE.to_vec(), Object::Real(angle));
        d.set(ASPECT.to_vec(), Object::Real(aspect));
    })?;
    baya_pdf_annot::set_appearance(doc, reference)
}
