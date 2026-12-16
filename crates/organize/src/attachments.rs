//! Document-level file attachments (Acrobat: Edit ▸ Attach file; the Attachments panel): the
//! `/Names /EmbeddedFiles` name tree of file specifications, each with its embedded stream.
//!
//! A FileAttachment annotation (a paper clip on a page) is a comment and lives in the annot
//! crate; this is the document level only.

use craft_pdf::cos::{Dict, Document, Object, PdfString, Stream};

pub use baya_pdf_model::mime_for_name;

use crate::OrganizeError;
use crate::import::{set_attachments, set_attachments_exact, visit_name_pairs};

/// The keys of the document-level attachments, in name-tree order.
pub fn attachment_keys(doc: &Document) -> Vec<String> {
    let mut keys = Vec::new();
    visit_attachments(doc, |name, _| keys.push(PdfString::literal(name.to_vec()).to_text()));
    keys
}

/// Attach `bytes` to the document under `name` (a file name; any folder part is dropped). The
/// name tree's key is the name, made unique with " (2)", " (3)"… when it is already taken, and
/// is returned so the caller can find the attachment again. `date` is a PDF date string for the
/// embedded file's `/ModDate`; `mime` its `/Subtype` when known.
pub fn add_attachment(
    doc: &mut Document,
    name: &str,
    bytes: &[u8],
    description: Option<&str>,
    mime: Option<&str>,
    date: Option<&str>,
) -> Result<String, OrganizeError> {
    let name = file_name(name);
    if name.is_empty() {
        return Err(OrganizeError::Invalid("the attachment needs a file name".into()));
    }
    let mut all = entries(doc);
    let taken: std::collections::HashSet<String> = all.iter().map(|(k, _)| PdfString::literal(k.clone()).to_text()).collect();
    let mut key = name.clone();
    let mut n = 2;
    while taken.contains(&key) {
        key = format!("{name} ({n})");
        n += 1;
    }

    let mut params = Dict::new();
    params.set(b"Size".to_vec(), Object::Int(bytes.len() as i64));
    if let Some(d) = date {
        params.set(b"ModDate".to_vec(), Object::String(PdfString::literal(d.as_bytes().to_vec())));
    }
    let mut ef = Dict::new();
    ef.set(b"Type".to_vec(), Object::name("EmbeddedFile"));
    if let Some(m) = mime.map(str::trim).filter(|m| !m.is_empty()) {
        ef.set(b"Subtype".to_vec(), Object::Name(m.as_bytes().to_vec()));
    }
    ef.set(b"Params".to_vec(), Object::Dict(params));
    let stream = doc.add(Object::Stream(Stream::flate(ef, bytes)));

    let mut spec = Dict::new();
    let mut files = Dict::new();
    let pdf_name = PdfString::text(&key);
    for name_key in [b"F".as_slice(), b"UF"] {
        spec.set(name_key.to_vec(), Object::String(pdf_name.clone()));
        files.set(name_key.to_vec(), Object::Ref(stream));
    }
    spec.set(b"Type".to_vec(), Object::name("Filespec"));
    spec.set(b"EF".to_vec(), Object::Dict(files));
    if let Some(d) = clean_description(description) {
        spec.set(b"Desc".to_vec(), d);
    }
    all.push((pdf_name.bytes, Object::Ref(doc.add(spec))));
    set_attachments(doc, all)?;
    Ok(key)
}

/// Remove the document-level attachment whose name-tree key is `key`. The embedded stream is
/// left for the writer's garbage collection, as with every other removal.
pub fn delete_attachment(doc: &mut Document, key: &str) -> Result<(), OrganizeError> {
    let mut retained = Vec::new();
    let mut deleted = false;
    visit_attachments(doc, |name, file| {
        if PdfString::literal(name.to_vec()).to_text() == key {
            deleted = true;
        } else {
            retained.push((name.to_vec(), file.clone()));
        }
    });
    match (deleted, retained.is_empty()) {
        (false, _) => Err(OrganizeError::Invalid(format!("there is no attachment named {key}"))),
        (true, true) => clear_embedded_files(doc),
        (true, false) => set_attachments(doc, retained),
    }
}

/// Set or clear the description of a document-level attachment without replacing its file
/// specification or embedded stream.
pub fn set_attachment_description(doc: &mut Document, key: &str, description: Option<&str>) -> Result<(), OrganizeError> {
    let mut all = entries(doc);
    let Some((_, value)) = all.iter_mut().find(|(name, _)| PdfString::literal(name.clone()).to_text() == key) else {
        return Err(OrganizeError::Invalid(format!("there is no attachment named {key}")));
    };
    let set = |spec: &mut Dict| {
        if let Some(value) = clean_description(description) {
            spec.set(b"Desc".to_vec(), value);
        } else {
            spec.remove(b"Desc");
        }
    };
    match value {
        Object::Ref(reference) => doc.update_dict(*reference, set)?,
        Object::Dict(spec) => {
            set(spec);
            set_attachments_exact(doc, all)?;
        }
        _ => return Err(OrganizeError::Invalid(format!("attachment {key} has an invalid file specification"))),
    };
    Ok(())
}

/// The `/EmbeddedFiles` entries (key, file specification), in tree order.
pub(crate) fn entries(doc: &Document) -> Vec<(Vec<u8>, Object)> {
    let mut files = Vec::new();
    visit_attachments(doc, |key, value| files.push((key.to_vec(), value.clone())));
    files
}

fn visit_attachments(doc: &Document, mut visit: impl FnMut(&[u8], &Object)) {
    if let Some(catalog) = doc.root().map(|root| doc.get(root))
        && let Some(names) = catalog.as_dict().and_then(|c| c.get(b"Names")).map(|n| doc.resolve(n))
        && let Some(tree) = names.as_dict().and_then(|dict| dict.get(b"EmbeddedFiles"))
    {
        let _ = visit_name_pairs::<()>(doc, tree, 0, &mut std::collections::HashSet::new(), &mut |name, value| {
            visit(name, value);
            std::ops::ControlFlow::Continue(())
        });
    }
}

fn clean_description(description: Option<&str>) -> Option<Object> {
    let text = description?.trim();
    (!text.is_empty()).then(|| Object::String(PdfString::text(text)))
}

/// Drop `/EmbeddedFiles` from the catalog's `/Names` (and `/Names` itself when nothing is left).
fn clear_embedded_files(doc: &mut Document) -> Result<(), OrganizeError> {
    if let Some(root) = doc.root()
        && let Some(names) = doc.get(root).as_dict().and_then(|catalog| catalog.reference(b"Names"))
        && doc.get(names).as_dict().is_none()
    {
        // Keep the indirect-slot error behavior for an invalid name dictionary.
        doc.update_dict(names, |_| ())?;
        return Ok(());
    }
    crate::import::set_catalog_name_tree(doc, b"EmbeddedFiles", Vec::new(), true)
}

/// The last path component of `name`, trimmed: a dragged-in path or a folder part never becomes
/// the attachment's name.
fn file_name(name: &str) -> String {
    name.rsplit(['/', '\\']).next().unwrap_or(name).trim().to_string()
}
