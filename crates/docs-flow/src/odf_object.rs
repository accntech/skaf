//! Embedded ODF objects kept as related parts in the document.
use crate::OdfObject;
use skaf_docs_reader_model::{
    Document,
    graphic::{Embedded, EmbeddedRef},
};
use std::sync::Arc;

pub const MAX_OBJECTS: usize = 1000;
pub const MAX_FILES: usize = 256;
const NAMESPACE: &str = "odf-object/";

fn quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => quoted.push_str("&amp;"),
            '<' => quoted.push_str("&lt;"),
            '>' => quoted.push_str("&gt;"),
            '"' => quoted.push_str("&quot;"),
            ch => quoted.push(ch),
        }
    }
    quoted
}

pub fn store(doc: &mut Document, obj: &OdfObject) -> Option<Arc<Embedded>> {
    let mut occupied = [false; MAX_OBJECTS];
    if let Some((first, _)) = doc.passthrough.range(NAMESPACE.to_owned()..).next()
        && first.starts_with(NAMESPACE)
    {
        for (key, _) in doc.passthrough.range(first.clone()..).take_while(|(key, _)| key.starts_with(NAMESPACE)) {
            let id = key.strip_prefix(NAMESPACE).and_then(|tail| tail.split_once('/')).and_then(|(n, _)| n.parse::<usize>().ok());
            if let Some(slot) = id.and_then(|n| occupied.get_mut(n)) {
                *slot = true;
            }
        }
    }
    let id = occupied.iter().position(|&used| !used)?;
    let mut refs = Vec::with_capacity(obj.files.len().min(MAX_FILES) + usize::from(obj.replacement.is_some()));
    let put = |refs: &mut Vec<_>, doc: &mut Document, name: &str, kind: &str, suffix: &str, data: &Arc<Vec<u8>>| {
        let target = format!("{NAMESPACE}{id}/{suffix}");
        doc.passthrough.insert(target.clone(), Arc::clone(data));
        refs.push(EmbeddedRef::new(name.into(), kind.into(), target, false));
    };
    for (index, (path, data)) in obj.files.iter().take(MAX_FILES).enumerate() {
        put(&mut refs, doc, path, "file", &index.to_string(), data);
    }
    if let Some(data) = &obj.replacement {
        put(&mut refs, doc, "", "replacement", "replacement", data);
    }
    let xml = format!("{} mime=\"{}\" ole=\"{}\"/>", Embedded::ODF_OBJECT, quote(&obj.mime), obj.ole);
    Some(Arc::new(Embedded::new(xml, refs)))
}

pub fn load(doc: &Document, embedded: &Embedded) -> Option<Arc<OdfObject>> {
    if !embedded.is_odf_object() {
        return None;
    }
    let mut object = OdfObject::default();
    if let Some((value, _)) = embedded.xml().split_once(" mime=\"").and_then(|(_, attr)| attr.split_once('"')) {
        object.mime = value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&");
    }
    object.ole = embedded.xml().contains(" ole=\"true\"");
    for reference in embedded.refs.iter().take(MAX_FILES + 1) {
        if reference.external() || !reference.target().starts_with(NAMESPACE) {
            return None;
        }
        let data = doc.passthrough.get(reference.target())?;
        match reference.kind.as_str() {
            "file" if object.files.len() < MAX_FILES => object.files.push((reference.id.clone(), Arc::clone(data))),
            "replacement" => object.replacement = Some(Arc::clone(data)),
            _ => (),
        }
    }
    (!object.files.is_empty()).then(|| Arc::new(object))
}
