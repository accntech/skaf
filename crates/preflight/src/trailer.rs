//! Read and repair PDF/A file identifiers.

use craft_pdf::cos::{Document, Object, PdfString};

const MAX_PERMANENT_BYTES: usize = 32767;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdProblem {
    Missing,
    Malformed,
}

fn inspect<T>(doc: &Document, object: &Object, f: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { f(&doc.resolve(object)) } else { f(object) }
}

pub(crate) fn check(doc: &Document) -> Option<IdProblem> {
    let Some(id) = doc.trailer().get(b"ID") else { return Some(IdProblem::Missing) };
    inspect(doc, id, |value| match value {
        Object::Null => Some(IdProblem::Missing),
        Object::Array(entries)
            if entries.len() == 2
                && entries.iter().all(|entry| inspect(doc, entry, |entry| entry.as_string().is_some_and(|text| !text.bytes.is_empty()))) =>
        {
            None
        }
        _ => Some(IdProblem::Malformed),
    })
}

fn permanent(doc: &Document) -> Option<PdfString> {
    inspect(doc, doc.trailer().get(b"ID")?, |id| {
        inspect(doc, id.as_array()?.first()?, |first| {
            first.as_string().filter(|value| (1..=MAX_PERMANENT_BYTES).contains(&value.bytes.len())).cloned()
        })
    })
}

pub(crate) fn fix(doc: &mut Document) -> Option<String> {
    check(doc)?;
    let Object::Array(mut fresh) = craft_pdf::cos::new_file_id(doc.bytes(), 0) else { return None };
    let description = if let Some((value, target)) = permanent(doc).zip(fresh.first_mut()) {
        *target = Object::String(value);
        "Completed the file identifier (ID)"
    } else {
        "Added a file identifier (ID)"
    };
    doc.trailer_mut().set(b"ID".to_vec(), Object::Array(fresh));
    Some(description.to_string())
}
