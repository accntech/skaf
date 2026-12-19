use std::collections::{BTreeMap, BTreeSet};

use kurbo::Affine;
use lopdf::{Dictionary, Document, Object, ObjectId, content::Content};

use super::{member, name};

const MAX_CONTENT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct Scan {
    images: BTreeMap<ObjectId, [f64; 2]>,
    combined_content: usize,
    operations: usize,
    active: BTreeSet<ObjectId>,
    objects: BTreeMap<ObjectId, (Dictionary, BTreeSet<Vec<u8>>)>,
}

pub(super) fn analyze(pdf: &mut Document) -> (BTreeMap<ObjectId, [f64; 2]>, usize) {
    // These rendering contexts can place the same image through transformations
    // unknown to page content. Keep images unchanged when those uses are present.
    let unsupported = pdf
        .objects
        .values()
        .filter_map(|o| super::dictionary_of(o).ok())
        .any(|d| {
            d.has(b"AP")
                || d.has(b"PatternType")
                || name(d, b"Subtype") == b"Type3"
                || d.has(b"SMask")
                || d.has(b"Alternates")
                || d.has(b"Thumb")
        });
    if unsupported {
        return (BTreeMap::new(), 0);
    }
    let Some(scan) = scan_pages(pdf) else {
        return (BTreeMap::new(), 0);
    };
    let mut unused = 0;
    for (owner, (mut resources, used)) in scan.objects {
        let Some(dictionary) = member(pdf, &resources, b"XObject").and_then(|o| o.as_dict().ok())
        else {
            continue;
        };
        let mut keep = Dictionary::new();
        for (key, value) in dictionary.iter() {
            if used.contains(key.as_slice()) || !super::resource_image_or_form(pdf, value) {
                keep.set(key.clone(), value.clone());
            }
        }
        if dictionary.len() != keep.len() {
            unused += dictionary.len() - keep.len();
            if keep.is_empty() {
                resources.remove(b"XObject");
            } else {
                resources.set("XObject", keep);
            }
            if let Ok(value) = pdf.get_object_mut(owner) {
                match value {
                    Object::Dictionary(dict) => dict.set("Resources", resources),
                    Object::Stream(stream) => stream.dict.set("Resources", resources),
                    _ => {}
                }
            }
        }
    }
    (scan.images, unused)
}

fn scan_pages(pdf: &Document) -> Option<Scan> {
    let summary = crate::pdf::Summary { document: pdf };
    let mut scan = Scan::default();
    for page in pdf.get_pages().into_values() {
        let Some(resources) = summary
            .inherited(page, b"Resources")
            .and_then(|o| pdf.dereference(o).ok())
            .and_then(|(_, o)| o.as_dict().ok())
        else {
            continue;
        };
        let bytes = pdf
            .get_page_content_with_limit(
                page,
                MAX_CONTENT_BYTES.checked_sub(scan.combined_content)?,
            )
            .ok()?;
        let unit = summary
            .inherited(page, b"UserUnit")
            .and_then(|o| o.as_float().ok())
            .unwrap_or(1.);
        if !unit.is_finite() || unit <= 0. {
            return None;
        }
        scan.walk(
            pdf,
            (page, resources),
            &bytes,
            Affine::scale(f64::from(unit)),
        )?;
    }
    Some(scan)
}

impl Scan {
    fn walk(
        &mut self,
        pdf: &Document,
        (owner, resources): (ObjectId, &Dictionary),
        bytes: &[u8],
        mut transform: Affine,
    ) -> Option<()> {
        self.combined_content = self.combined_content.checked_add(bytes.len())?;
        if self.combined_content > MAX_CONTENT_BYTES || self.active.len() > 48 {
            return None;
        }
        let operations = Content::decode(bytes).ok()?.operations;
        self.operations = self.operations.checked_add(operations.len())?;
        if self.operations > 1_000_000 {
            return None;
        }
        let objects = member(pdf, resources, b"XObject").and_then(|o| o.as_dict().ok());
        self.objects
            .entry(owner)
            .or_insert_with(|| (resources.clone(), BTreeSet::new()));
        let mut stack = Vec::new();
        for operation in operations {
            match operation.operator.as_str() {
                "q" => stack.push(transform),
                "Q" => transform = stack.pop()?,
                "cm" => transform *= matrix(&operation.operands)?,
                "Do" => {
                    let key = operation.operands.first()?.as_name().ok()?;
                    self.objects.get_mut(&owner)?.1.insert(key.to_vec());
                    let (id, value) = pdf.dereference(objects?.get(key).ok()?).ok()?;
                    let id = id?;
                    let stream = value.as_stream().ok()?;
                    match name(&stream.dict, b"Subtype") {
                        b"Image" => {
                            let [a, b, c, d, _, _] = transform.as_coeffs();
                            let size = [a.hypot(b), c.hypot(d)];
                            if !size.iter().all(|size| size.is_finite() && *size > 0.) {
                                return None;
                            }
                            let current = self.images.entry(id).or_default();
                            current[0] = current[0].max(size[0]);
                            current[1] = current[1].max(size[1]);
                        }
                        b"Form" => {
                            if !self.active.insert(id) || stream.dict.has(b"Ref") {
                                return None;
                            }
                            let form = if let Some(value) = member(pdf, &stream.dict, b"Matrix") {
                                matrix(value.as_array().ok()?)?
                            } else {
                                Affine::IDENTITY
                            };
                            let resources =
                                if let Some(value) = member(pdf, &stream.dict, b"Resources") {
                                    (id, value.as_dict().ok()?)
                                } else {
                                    (owner, resources)
                                };
                            let bytes = stream
                                .get_plain_content_with_limit(
                                    MAX_CONTENT_BYTES.checked_sub(self.combined_content)?,
                                )
                                .ok()?;
                            self.walk(pdf, resources, &bytes, transform * form)?;
                            self.active.remove(&id);
                        }
                        _ => return None,
                    }
                }
                _ => {}
            }
        }
        stack.is_empty().then_some(())
    }
}

fn matrix(values: &[Object]) -> Option<Affine> {
    let [a, b, c, d, e, f] = values else {
        return None;
    };
    let [a, b, c, d, e, f] = [a, b, c, d, e, f].map(|v| v.as_float().ok());
    let values = [a?, b?, c?, d?, e?, f?].map(f64::from);
    values
        .into_iter()
        .all(f64::is_finite)
        .then(|| Affine::new(values))
}
