//! PDF/A repairs that preserve the document's drawable content.

use std::collections::HashSet;

use craft_pdf::cos::{CosError, Dict, Document, ObjRef, Object, PdfString, Stream};
use baya_pdf_model::Page;

use super::{
    FORBIDDEN_ANNOTS, Level, Report, actions, catalog, has_pdfa_intent, header, icc, is_annotation, objects, trailer, uses_device_colour, verify, xmp,
};

/// Repair the document and report rules that still need attention.
pub fn convert(doc: &mut Document, level: Level) -> Result<Report, CosError> {
    let mut fixed = Vec::new();
    if doc.trailer().contains(b"Encrypt") {
        doc.remove_encryption();
        fixed.push("Removed encryption".into());
    }
    fixed.extend(header::rewrite(doc));
    fixed.extend(trailer::fix(doc));
    update_catalog(doc, level, &mut fixed)?;

    let mut counts = Counts::default();
    let pages = baya_pdf_model::pages(doc);
    let listed = listed_annotations(doc, &pages);
    let mut remove = HashSet::new();
    for (reference, object) in objects(doc) {
        match &*object {
            Object::Dict(dict) => {
                let annotation = is_annotation(doc, dict, dict.name(b"Type"), dict.name(b"Subtype"), listed.contains(&reference))
                    || dict.name(b"Subtype") == Some(b"Widget");
                if annotation && forbidden_annotation(dict) {
                    remove.insert(reference);
                } else if let Some(repaired) = repair_dict(doc, dict, annotation, level, &mut counts) {
                    doc.set_existing(reference, Object::Dict(repaired))?;
                }
            }
            Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Image") => {
                if let Some(repaired) = repair_image(stream) {
                    doc.set_existing(reference, Object::Stream(repaired))?;
                    counts.images += 1;
                }
            }
            Object::Stream(stream) if file_needs_relationship(&stream.dict, level) => {
                let mut repaired = stream.dict.clone();
                repaired.set(b"AFRelationship".to_vec(), Object::name("Unspecified"));
                doc.set_existing(reference, Object::Dict(repaired))?;
                counts.files += 1;
            }
            _ => {}
        }
    }
    // Page-local changes and removal of all references to excluded annotations
    // share one visit. Snapshot each page's list so shared arrays remain readable.
    counts.removed += remove.len();
    for page in &pages {
        apply_page(doc, page, &remove, &mut counts)?;
    }
    for reference in remove {
        doc.set(reference, Object::Null);
    }
    clean_action_objects(doc, &mut counts)?;
    counts.append_messages(&mut fixed);
    Ok(Report { fixed, remaining: verify(doc, level) })
}

fn inspect<T>(doc: &Document, object: &Object, operate: impl FnOnce(&Object) -> T) -> T {
    if object.as_ref().is_some() { operate(&doc.resolve(object)) } else { operate(object) }
}

fn edit_fields<const N: usize>(entries: [(&[u8], Object); N]) -> Dict {
    let mut dict = Dict::new();
    for (key, value) in entries {
        dict.set(key.to_vec(), value);
    }
    dict
}

fn update_catalog(doc: &mut Document, level: Level, fixed: &mut Vec<String>) -> Result<(), CosError> {
    let root = doc.root().ok_or_else(|| CosError::Syntax { offset: 0, detail: "no catalog".into() })?;
    let mut dictionary = catalog(doc);
    if dictionary.remove(b"AA").is_some() {
        fixed.push("Removed the document's additional actions".into());
    }
    let forbidden_open = dictionary
        .get(b"OpenAction")
        .is_some_and(|open| inspect(doc, open, |open| open.as_dict().is_some_and(|action| actions::chain_forbidden(doc, action).is_some())));
    if forbidden_open {
        dictionary.remove(b"OpenAction");
        fixed.push("Removed the open action".into());
    }
    let edited_names = dictionary
        .get(b"Names")
        .and_then(|names| inspect(doc, names, |names| names.as_dict().filter(|names| names.contains(b"JavaScript")).cloned()));
    if let Some(mut edited_names) = edited_names {
        edited_names.remove(b"JavaScript");
        dictionary.set(b"Names".to_vec(), Object::Dict(edited_names));
        fixed.push("Removed document-level JavaScript".into());
    }
    let mut cleared = false;
    match dictionary.get(b"AcroForm") {
        Some(Object::Ref(form)) => {
            doc.update_dict(*form, |form| cleared = form.remove(b"NeedAppearances").is_some())?;
        }
        Some(Object::Dict(form)) if form.contains(b"NeedAppearances") => {
            let mut repaired = form.clone();
            cleared = repaired.remove(b"NeedAppearances").is_some();
            dictionary.set(b"AcroForm".to_vec(), Object::Dict(repaired));
        }
        _ => {}
    }
    if cleared {
        fixed.push("Cleared NeedAppearances".into());
    }
    if !has_pdfa_intent(doc) {
        let color = uses_device_colour(doc, &objects(doc));
        if !color.cmyk && !color.incomplete {
            append_output_intent(doc, &mut dictionary);
            fixed.push("Added an sRGB output intent".into());
        }
    }
    let packet = xmp::packet(doc, level);
    let xml = edit_fields([(b"Type", Object::name("Metadata")), (b"Subtype", Object::name("XML"))]);
    let metadata = doc.add(Object::Stream(Stream::from_raw(xml, packet.into_bytes())));
    dictionary.set(b"Metadata".to_vec(), Object::Ref(metadata));
    fixed.push(format!("Identified the file as {} in its XMP metadata", level.label()));
    doc.update_dict(root, |catalog| *catalog = dictionary)
}

fn append_output_intent(doc: &mut Document, catalog: &mut Dict) {
    const IDENTIFIER: &str = "sRGB IEC61966-2.1";
    let profile = doc.add(Object::Stream(Stream::flate(edit_fields([(b"N", Object::Int(3))]), icc::srgb())));
    let intent = edit_fields([
        (b"Type", Object::name("OutputIntent")),
        (b"S", Object::name("GTS_PDFA1")),
        (b"OutputConditionIdentifier", PdfString::text(IDENTIFIER).into()),
        (b"Info", PdfString::text(IDENTIFIER).into()),
        (b"DestOutputProfile", Object::Ref(profile)),
    ]);
    let mut existing = catalog.get(b"OutputIntents").and_then(|object| inspect(doc, object, |object| object.as_array().cloned())).unwrap_or_default();
    existing.push(Object::Dict(intent));
    catalog.set(b"OutputIntents".to_vec(), Object::Array(existing));
}

#[derive(Default)]
struct Counts {
    actions: usize,
    flags: usize,
    images: usize,
    removed: usize,
    files: usize,
}

impl Counts {
    fn append_messages(self, fixed: &mut Vec<String>) {
        fixed.extend(
            [
                (self.actions, "removed forbidden or additional actions"),
                (self.flags, "set annotations to print and show"),
                (self.images, "cleared image interpolation and alternates"),
                (self.removed, "removed multimedia annotations"),
                (self.files, "marked embedded files' relationship"),
            ]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, description)| format!("{count}: {description}")),
        );
    }
}

fn listed_annotations(doc: &Document, pages: &[Page]) -> HashSet<ObjRef> {
    let mut listed = HashSet::new();
    for page in pages {
        if let Some(array) = page.dict.get(b"Annots") {
            inspect(doc, array, |array| {
                if let Some(array) = array.as_array() {
                    listed.extend(array.iter().filter_map(Object::as_ref));
                }
            });
        }
    }
    listed
}

fn forbidden_annotation(dict: &Dict) -> bool {
    dict.name(b"Subtype").is_some_and(|subtype| FORBIDDEN_ANNOTS.contains(&subtype))
}

fn repair_image(stream: &Stream) -> Option<Stream> {
    let interpolate = matches!(stream.dict.get(b"Interpolate"), Some(Object::Bool(true)));
    if !interpolate && !stream.dict.contains(b"Alternates") && !stream.dict.contains(b"OPI") {
        return None;
    }
    let mut next = stream.clone();
    if interpolate {
        next.dict.set(b"Interpolate".to_vec(), Object::Bool(false));
    }
    next.dict.remove(b"Alternates");
    next.dict.remove(b"OPI");
    Some(next)
}

fn file_needs_relationship(dict: &Dict, level: Level) -> bool {
    level == Level::A3b && dict.name(b"Type") == Some(b"Filespec") && dict.contains(b"EF") && !dict.contains(b"AFRelationship")
}

fn repair_dict(doc: &Document, dict: &Dict, annotation: bool, level: Level, counts: &mut Counts) -> Option<Dict> {
    if annotation || dict.contains(b"FT") {
        return repair_annotation_or_field(doc, dict, annotation, counts);
    }
    if file_needs_relationship(dict, level) {
        counts.files += 1;
        let mut repaired = dict.clone();
        repaired.set(b"AFRelationship".to_vec(), Object::name("Unspecified"));
        return Some(repaired);
    }
    None
}

fn repair_annotation_or_field(doc: &Document, dictionary: &Dict, annotation: bool, counts: &mut Counts) -> Option<Dict> {
    let invalid = dictionary.get(b"A").is_some_and(|value| actions::invalid(doc, value));
    let strip = dictionary.contains(b"AA") || invalid;
    let current = dictionary.int(b"F").unwrap_or_default();
    let print_visible = (current | 4) & !(1 | 2 | 32);
    let flags = annotation && dictionary.name(b"Subtype") != Some(b"Popup") && print_visible != current;
    if !strip && !flags {
        return None;
    }
    let mut repaired = dictionary.clone();
    if strip {
        repaired.remove(b"AA");
        if invalid {
            repaired.remove(b"A");
        }
        counts.actions += 1;
    }
    if flags {
        repaired.set(b"F".to_vec(), Object::Int(print_visible));
        counts.flags += 1;
    }
    Some(repaired)
}

fn apply_page(doc: &mut Document, page: &Page, remove: &HashSet<ObjRef>, counts: &mut Counts) -> Result<(), CosError> {
    let list = page.dict.get(b"Annots").and_then(|array| {
        inspect(doc, array, |array| {
            let entries = array.as_array()?;
            let mut replacement: Option<Vec<Object>> = None;
            for (index, entry) in entries.iter().enumerate() {
                let mut edited = None;
                let delete = match entry {
                    Object::Ref(reference) => remove.contains(reference),
                    Object::Dict(dict) => {
                        let annotation = is_annotation(doc, dict, dict.name(b"Type"), dict.name(b"Subtype"), true);
                        if annotation && forbidden_annotation(dict) {
                            counts.removed += 1;
                            true
                        } else {
                            if annotation || dict.contains(b"FT") {
                                edited = repair_annotation_or_field(doc, dict, annotation, counts).map(Object::Dict);
                            }
                            false
                        }
                    }
                    _ => false,
                };
                if delete || edited.is_some() {
                    let list = replacement.get_or_insert_with(|| entries[..index].to_vec());
                    if let Some(new) = edited {
                        list.push(new);
                    }
                } else if let Some(list) = &mut replacement {
                    list.push(entry.clone());
                }
            }
            replacement
        })
    });
    let clear = page.dict.contains(b"AA");
    if clear || list.is_some() {
        doc.update_dict(page.obj, |page| {
            if page.remove(b"AA").is_some() {
                counts.actions += 1;
            }
            if let Some(list) = list {
                page.set(b"Annots".to_vec(), Object::Array(list));
            }
        })?;
    }
    Ok(())
}

fn clean_action_objects(doc: &mut Document, counts: &mut Counts) -> Result<(), CosError> {
    for (reference, object) in objects(doc) {
        let Some(dict) = object.as_dict() else { continue };
        let invalid = dict.contains(b"S") && actions::is_action(dict) && actions::chain_forbidden(doc, dict).is_some();
        let replacement = if invalid {
            Object::Null
        } else if let Some(action) = dict.get(b"A").and_then(Object::as_dict)
            && actions::chain_forbidden(doc, action).is_some()
        {
            let mut next = dict.clone();
            next.remove(b"A");
            Object::Dict(next)
        } else {
            continue;
        };
        doc.set_existing(reference, replacement)?;
        counts.actions += 1;
    }
    Ok(())
}
