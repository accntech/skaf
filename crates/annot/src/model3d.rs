//! Reading the model a 3D annotation shows (ISO 32000-2 §13.6.3 and §13.6.4): its `/3DD` is a
//! 3D stream, or a 3D reference dictionary naming the stream another annotation shares.

use super::lookup::{page_ref, read_value, with_annotation, with_annots};
use super::threed::MAX_MODEL_BYTES;
use super::{AnnotError, Document, Object};

/// The format of a 3D stream, from its `/Subtype`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model3dKind {
    /// Product Representation Compact (ISO 14739-1).
    Prc,
    /// Universal 3D (ECMA-363).
    U3d,
}

/// A 3D annotation's model: its format and the decoded stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Model3d {
    pub kind: Model3dKind,
    pub data: Vec<u8>,
}

/// The `/Annots` positions of the 3D annotations on 0-based `page`, in order.
///
/// # Errors
/// [`AnnotError::NoPageTree`] or [`AnnotError::NoSuchPage`].
pub fn model_3d_annotations(doc: &Document, page: usize) -> Result<Vec<usize>, AnnotError> {
    let p = page_ref(doc, page)?;
    Ok(with_annots(doc, p, |entries| {
        entries.iter().enumerate().filter_map(|(index, entry)| read_value(doc, entry, |entry| is_model(entry).then_some(index))).collect()
    }))
}

fn is_model(entry: &Object) -> bool {
    entry.as_dict().and_then(|dict| dict.name(b"Subtype")) == Some(b"3D")
}

/// The model of the 3D annotation at `/Annots` position `index` on 0-based `page`, decoded.
///
/// # Errors
/// [`AnnotError::NoSuchAnnotation`] when there is no annotation there; [`AnnotError::Invalid`]
/// when it is not a 3D annotation, has no readable 3D stream, names a format other than PRC or
/// U3D, or decodes past [`MAX_MODEL_BYTES`].
pub fn model_3d(doc: &Document, page: usize, index: usize) -> Result<Model3d, AnnotError> {
    with_annotation(doc, page, index, |entry| {
        read_value(doc, entry, |entry| {
            let dict = entry.as_dict().ok_or(AnnotError::NoSuchAnnotation { page, index })?;
            let message =
                |detail: &str| AnnotError::Invalid(format!("annotation {} on page {}{detail}", index.saturating_add(1), page.saturating_add(1)));
            if !is_model(entry) {
                return Err(message(" is not a 3D annotation"));
            }
            let read_stream = |entry: &Object| {
                let Object::Stream(stream) = entry else {
                    return Err(message(" has no 3D stream"));
                };
                let kind = match stream.dict.name(b"Subtype") {
                    Some(b"PRC") => Model3dKind::Prc,
                    Some(b"U3D") => Model3dKind::U3d,
                    name => {
                        let name = String::from_utf8_lossy(name.unwrap_or(b"none"));
                        return Err(message(&format!("'s 3D stream is of an unknown format ({name})")));
                    }
                };
                let data = doc
                    .with_direct_parms(stream)
                    .decoded_within(MAX_MODEL_BYTES)
                    .map_err(|e| message(&format!("'s 3D stream could not be decoded: {e}")))?;
                Ok(Model3d { kind, data })
            };
            let source = dict.get(b"3DD").ok_or_else(|| message(" has no 3D stream"))?;
            read_value(doc, source, |source| match source {
                Object::Dict(reference) if reference.name(b"Type") == Some(b"3DRef") => {
                    let stream = reference.get(b"3D").ok_or_else(|| message(" has no 3D stream"))?;
                    read_value(doc, stream, read_stream)
                }
                stream => read_stream(stream),
            })
        })
    })?
}

#[cfg(test)]
mod tests;
