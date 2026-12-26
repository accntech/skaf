//! Open Word objects through their preview and retain the embedded part as bytes.
use super::{Cache, El, InlineObject, drawing, vml};
use skaf_docs_model::{
    Document,
    graphic::{Embedded, EmbeddedRef},
};
use skaf_docs_opc::{LazyPackage, Rels, normalize, rels_path};
use std::sync::Arc;

pub(crate) const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject";
pub(crate) const PACKAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package";
pub(crate) const WORKBOOK: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

pub(crate) fn descriptor(path: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let (_, suffix) = path.rsplit_once('.')?;
    if suffix.eq_ignore_ascii_case("xlsx") {
        Some((PACKAGE, "xlsx", WORKBOOK))
    } else if suffix.eq_ignore_ascii_case("xls") {
        Some((REL, "xls", "application/vnd.ms-excel"))
    } else if suffix.eq_ignore_ascii_case("doc") {
        Some((REL, "doc", "application/msword"))
    } else if suffix.eq_ignore_ascii_case("bin") {
        Some((REL, "bin", MIME))
    } else {
        None
    }
}

pub(crate) const MIME: &str = "application/vnd.openxmlformats-officedocument.oleObject";
pub(crate) const MAX_PART: u64 = 24 << 20;
pub(crate) const MAX_TOTAL: usize = 96 << 20;
pub(crate) const MAX_OBJECTS: usize = 1024;

pub(crate) fn owned_path(path: &str) -> bool {
    let Some(file) = path.strip_prefix("word/embeddings/") else { return false };
    !file.is_empty()
        && file.len() <= 128
        && !file.starts_with('.')
        && descriptor(file).is_some()
        && file.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

pub(crate) fn field_codes(object: &El) -> bool {
    let mut children = object.elements();
    let Some(field) = children.next() else {
        return true;
    };
    field.name == "o:FieldCodes"
        && children.next().is_none()
        && field.attrs.is_empty()
        && field.elements().next().is_none()
        && field.text().trim() == r"\s"
}

pub(super) fn signature(node: &El) -> bool {
    node.name == "w:pict" && node.children("v:shape").any(|shape| shape.child("o:signatureline").is_some())
}

pub(super) fn read(node: &El, cache: &mut Cache, pkg: &mut LazyPackage<'_>, rels: &Rels, doc: &mut Document) -> Option<Vec<InlineObject>> {
    let is_object = node.name == "w:object";
    if node.attrs.iter().any(|(name, value)| {
        !is_object
            || match name.as_str() {
                "w:dxaOrig" | "w:dyaOrig" => value.parse::<u32>().is_err(),
                "w14:anchorId" => value.len() != 8 || !value.bytes().all(|c| c.is_ascii_hexdigit()),
                _ => true,
            }
    }) {
        return None;
    }
    let mut shape = None;
    let mut preview = None;
    let mut definition = None;
    let mut attachment = None;
    for child in node.elements() {
        match child.name.as_str() {
            "v:shape" if shape.is_none() => shape = Some(child),
            "v:shapetype" if definition.is_none() => definition = Some(child),
            "w:drawing" if is_object && preview.is_none() => preview = Some(child),
            "o:OLEObject" if is_object && attachment.is_none() => attachment = Some(child),
            _ => return None,
        }
    }
    let signature = shape.and_then(|e| e.child("o:signatureline"));
    let mut display = match (shape, preview) {
        (Some(shape), None) => {
            let mut shape = shape.clone();
            shape.children.retain(|node| !matches!(node, skaf_docs_xml::Node::El(e) if matches!(e.name.as_str(), "o:signatureline" | "o:lock")));
            let picture = El::new("w:pict").with_node(shape);
            vml::decode(&picture, &mut drawing::Context { cache, pkg, rels, doc })?
        }
        (None, Some(drawing)) => cache.objects(drawing, pkg, rels, doc)?,
        _ => return None,
    };
    if display.is_empty() {
        // Without a preview there is no image to carry an attachment.
        // Refuse the import instead of dropping it on save.
        return (attachment.is_none() && signature.is_none()).then_some(display);
    }
    let [InlineObject::Image { ole, .. }] = display.as_mut_slice() else { return None };
    if attachment.is_none() && signature.is_none() {
        return Some(display);
    }
    let mut refs = Vec::new();
    if let Some(object) = attachment {
        if !field_codes(object)
            || object.attrs.iter().any(|(key, value)| {
                !matches!(key.as_str(), "Type" | "ProgID" | "ShapeID" | "DrawAspect" | "ObjectID" | "UpdateMode" | "id" | "r:id") || value.len() > 256
            })
        {
            return None;
        }
        let id = object.attr("r:id").or_else(|| object.attr("id"))?;
        let relation = rels.by_id(id).filter(|rel| matches!(rel.ty.as_str(), REL | PACKAGE))?;
        // The relationship mode controls access. Some producers mark a
        // linked preview as Embed. Never resolve that target as a local file.
        if !matches!(object.attr("Type"), Some("Embed" | "Link")) || (object.attr("Type") == Some("Link") && !relation.external) {
            return None;
        }
        let linked = relation.external;
        let target = if linked {
            if relation.target.len() > 2048
                || relation.ty != REL
                || !(relation.target.starts_with("file:///")
                    || matches!(relation.target.split_once("://"), Some(("https" | "http", _)))
                        && skaf_docs_model::link::is_safe_href(&relation.target))
                || relation.target.chars().any(char::is_control)
            {
                return None;
            }
            relation.target.clone()
        } else {
            let name = pkg.canonical(&relation.target).filter(|path| owned_path(path))?;
            if descriptor(&name)?.0 != relation.ty || pkg.has(&rels_path(&name)) {
                return None;
            }
            if !cache.ole_files.contains(&name) {
                let bytes = pkg.read_limited(&name, MAX_PART).ok()??;
                cache.ole_bytes = cache.ole_bytes.checked_add(bytes.len())?;
                if cache.ole_bytes > MAX_TOTAL || cache.ole_files.len() >= MAX_OBJECTS {
                    return None;
                }
                cache.ole_files.insert(name.clone());
                doc.passthrough.insert(name.clone(), Arc::new(bytes));
            }
            cache.files.insert(normalize(&name));
            name
        };
        refs.push(EmbeddedRef::new(id.to_owned(), relation.ty.clone(), target, linked));
    }
    if signature.is_some_and(|element| element.elements().next().is_some()) {
        return None;
    }
    // Construct a small template that contains only editable preview metadata.
    // The renderer uses typed fields and never appends this XML verbatim.
    let mut template = El::new(&node.name);
    template.attrs.clone_from(&node.attrs);
    if let Some(definition) = definition {
        template.push(El::new("v:shapetype").with_attr("id", definition.attr("id")?));
    }
    if let Some(shape) = shape {
        let mut mini = El::new("v:shape");
        for key in ["id", "type", "o:ole"] {
            if let Some(value) = shape.attr(key) {
                mini.set_attr(key, value);
            }
        }
        if let Some(data) = shape.child("v:imagedata") {
            let mut image = El::new("v:imagedata");
            if data.attr("id").is_some() && data.attr("r:id").is_none() {
                image.set_attr("id", data.attr("id")?);
            }
            mini.push(image);
        }
        for node in shape.elements().filter(|e| matches!(e.name.as_str(), "o:signatureline" | "o:lock")) {
            mini.push(node.clone());
        }
        template.push(mini);
    } else {
        template.push(El::new("w:drawing"));
    }
    if let Some(object) = attachment {
        template.push(object.clone());
    }
    let xml = template.to_xml();
    if xml.len() > 64 << 10 {
        return None;
    }
    *ole = Some(Arc::new(Embedded::new(xml, refs)));
    Some(display)
}
