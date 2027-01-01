//! Structural inspection and removal. The caller writes these edits only to a
//! fresh, fully rewritten output so superseded objects do not survive in history.
use std::collections::BTreeSet;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, content::Content};
use quick_xml::{
    NsReader, Writer,
    events::{BytesStart, Event},
    name::ResolveResult,
};
use serde::Deserialize;
use serde_json::{Value, json};

const CATEGORIES: &[(&str, &str)] = &[
    ("metadata", "Metadata"),
    ("attachments", "File attachments"),
    ("comments", "Comments and markups"),
    ("form-fields", "Form fields"),
    ("hidden-text", "Hidden text"),
    ("hidden-layers", "Hidden layers"),
    ("bookmarks", "Bookmarks"),
    ("links-actions-scripts", "Links, actions and JavaScripts"),
    ("private-data", "Application-specific private data"),
];
const SUPPORTED_REMOVAL: &[&str] = &[
    "metadata",
    "attachments",
    "comments",
    "form-fields",
    "bookmarks",
];
const MAX_STREAM_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let names = CATEGORIES.iter().map(|(key, _)| *key).collect::<Vec<_>>();
    [
        ("doc_hidden_info","Report structural indicators of hidden information.",true,json!(["doc"]),json!({"doc":doc})),
        ("doc_remove_hidden","Remove supported categories and require a complete rewrite.",false,json!(["doc"]),
            json!({"doc":doc,"categories":{"type":"array","items":{"type":"string","enum":names}}})),
        ("standards_remove_id","Remove a selected PDF standards declaration.",false,json!(["doc","standard"]),
            json!({"doc":doc,"standard":{"type":"string","enum":["pdfa","pdfx"]}})),
    ].into_iter().map(|(name,description,read_only,required,properties)|json!({
        "name":name,"description":description,"command":null,"read_only":read_only,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(rename = "doc")]
    _doc: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    #[serde(rename = "doc")]
    _doc: usize,
    categories: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveId {
    #[serde(rename = "doc")]
    _doc: usize,
    standard: String,
}

pub(crate) struct Change {
    label: &'static str,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
    trailer: (Dictionary, Dictionary),
    max_id: u32,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        self.label
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        for (id, before, after) in &self.objects {
            if let Some(value) = if forward { after } else { before } {
                pdf.objects.insert(*id, value.clone());
            } else {
                pdf.objects.remove(id);
            }
        }
        pdf.trailer = if forward {
            self.trailer.1.clone()
        } else {
            self.trailer.0.clone()
        };
        pdf.max_id = pdf.max_id.max(self.max_id);
        Ok(())
    }
}

pub(crate) fn info(pdf: &Document, args: Value) -> Result<Value, String> {
    let _: Query = decode(args)?;
    let counts = report_counts(pdf)?;
    let categories = CATEGORIES
        .iter()
        .zip(counts)
        .map(|((category, label), count)| json!({"category":category,"count":count,"label":label}))
        .collect::<Vec<_>>();
    Ok(json!({"categories":categories,"total":counts.into_iter().sum::<usize>()}))
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    if pdf.is_encrypted()
        || pdf.was_encrypted()
        || pdf.objects.values().any(|object| {
            as_dictionary(object).is_some_and(|dictionary| dictionary.has(b"ByteRange"))
        })
    {
        return Err("protected or signed documents cannot be rewritten by this tool".into());
    }
    let mut working = pdf.clone();
    let (label, result) = match name {
        "doc_remove_hidden" => (
            "Remove hidden information",
            json!({"removed":remove_hidden(&mut working,decode(args)?)?}),
        ),
        "standards_remove_id" => (remove_standard(&mut working, decode(args)?)?, json!({})),
        _ => return Err("unknown privacy tool".into()),
    };
    working.prune_objects();
    let ids = pdf
        .objects
        .keys()
        .chain(working.objects.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let objects = ids
        .into_iter()
        .filter_map(|id| {
            let before = pdf.objects.get(&id);
            let after = working.objects.get(&id);
            (before != after).then(|| (id, before.cloned(), after.cloned()))
        })
        .collect();
    let change = Change {
        label,
        objects,
        trailer: (pdf.trailer.clone(), working.trailer.clone()),
        max_id: working.max_id,
    };
    change.apply(pdf, true)?;
    Ok((result, change))
}

fn remove_hidden(pdf: &mut Document, args: Remove) -> Result<usize, String> {
    let categories = args
        .categories
        .ok_or("select explicit removable categories; complete sanitization is unsupported")?;
    let categories = categories
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if let Some(category) = categories
        .iter()
        .find(|category| !SUPPORTED_REMOVAL.contains(category))
    {
        return Err(format!("complete removal of {category:?} is unsupported"));
    }
    let before = structural_counts(pdf)?;
    let mut removed_objects = BTreeSet::new();
    if categories.contains("metadata") {
        if let Some(object) = pdf.trailer.remove(b"Info")
            && let Ok(id) = object.as_reference()
        {
            removed_objects.insert(id);
        }
        remove_key_from_objects(pdf, b"Metadata", &mut removed_objects);
    }
    if categories.contains("attachments") {
        remove_catalog_name_key(pdf, b"EmbeddedFiles", &mut removed_objects)?;
        remove_key_from_objects(pdf, b"AF", &mut removed_objects);
    }
    if categories.contains("bookmarks") {
        let catalog = pdf.catalog_mut().map_err(explain)?;
        if let Some(object) = catalog.remove(b"Outlines")
            && let Ok(id) = object.as_reference()
        {
            removed_objects.insert(id);
        }
        if catalog.get(b"PageMode").and_then(Object::as_name).ok() == Some(b"UseOutlines") {
            catalog.remove(b"PageMode");
        }
    }
    if categories.contains("form-fields")
        && let Some(object) = pdf.catalog_mut().map_err(explain)?.remove(b"AcroForm")
        && let Ok(id) = object.as_reference()
    {
        removed_objects.insert(id);
    }
    if categories
        .iter()
        .any(|key| matches!(*key, "attachments" | "comments" | "form-fields"))
    {
        let pages = pdf.get_pages().into_values().collect::<Vec<_>>();
        for id in pages {
            let page = pdf.get_dictionary(id).map_err(explain)?;
            let Some(annots) = member(pdf, page, b"Annots") else {
                continue;
            };
            if matches!(annots, Object::Null) {
                continue;
            }
            let original = annots.as_array().map_err(explain)?;
            let mut keep = Vec::new();
            for value in original {
                let data = deref(pdf, value)
                    .and_then(as_dictionary)
                    .ok_or("invalid annotation entry")?;
                let kind = annotation_type(data).ok_or("missing annotation type")?;
                let remove = (categories.contains("attachments") && kind == b"FileAttachment")
                    || (categories.contains("form-fields") && kind == b"Widget")
                    || (categories.contains("comments") && !matches!(kind, b"Link" | b"Widget"));
                if remove {
                    if let Ok(id) = value.as_reference() {
                        removed_objects.insert(id);
                    }
                } else {
                    keep.push(value.clone());
                }
            }
            if keep.len() != original.len() {
                let page = pdf.get_dictionary_mut(id).map_err(explain)?;
                if keep.is_empty() {
                    page.remove(b"Annots");
                } else {
                    page.set("Annots", keep);
                }
            }
        }
    }
    pdf.prune_objects();
    if removed_objects
        .iter()
        .any(|id| pdf.objects.contains_key(id))
    {
        return Err("a selected object is still referenced elsewhere in the document".into());
    }
    let after = structural_counts(pdf)?;
    let mut removed = 0;
    for (index, (key, _)) in CATEGORIES.iter().enumerate() {
        if categories.contains(key) {
            if after[index] != 0 {
                return Err(format!("objects in {key:?} remain reachable"));
            }
            removed += before[index];
        }
    }
    Ok(removed)
}

fn remove_key_from_objects(pdf: &mut Document, key: &[u8], removed: &mut BTreeSet<ObjectId>) {
    fn visit(object: &mut Object, key: &[u8], removed: &mut BTreeSet<ObjectId>, depth: usize) {
        if depth >= 128 {
            return;
        }
        if let Object::Array(items) = object {
            for value in items {
                visit(value, key, removed, depth + 1);
            }
            return;
        }
        let dictionary = match object {
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &mut stream.dict,
            _ => return,
        };
        if let Some(value) = dictionary.remove(key)
            && let Ok(id) = value.as_reference()
        {
            removed.insert(id);
        }
        for (_, value) in dictionary.iter_mut() {
            visit(value, key, removed, depth + 1);
        }
    }
    for object in pdf.objects.values_mut() {
        visit(object, key, removed, 0);
    }
}

fn remove_catalog_name_key(
    pdf: &mut Document,
    key: &[u8],
    removed: &mut BTreeSet<ObjectId>,
) -> Result<(), String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let Ok(source) = catalog.get(b"Names") else {
        return Ok(());
    };
    let (id, data) = pdf.dereference(source).map_err(explain)?;
    let mut tree = data.as_dict().map_err(explain)?.clone();
    if let Some(value) = tree.remove(key)
        && let Ok(id) = value.as_reference()
    {
        removed.insert(id);
    }
    if let Some(id) = id {
        pdf.objects.insert(id, Object::Dictionary(tree));
    } else {
        pdf.catalog_mut().map_err(explain)?.set("Names", tree);
    }
    Ok(())
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(explain)
}
fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn as_dictionary(object: &Object) -> Option<&Dictionary> {
    match object {
        Object::Stream(stream) => Some(&stream.dict),
        _ => object.as_dict().ok(),
    }
}
fn deref<'a>(pdf: &'a Document, object: &'a Object) -> Option<&'a Object> {
    pdf.dereference(object).ok().map(|(_, value)| value)
}
fn member<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    deref(pdf, dictionary.get(key).ok()?)
}
fn annotation_type(dictionary: &Dictionary) -> Option<&[u8]> {
    dictionary.get(b"Subtype").and_then(Object::as_name).ok()
}

fn report_counts(pdf: &Document) -> Result<[usize; 9], String> {
    let mut live = pdf.clone();
    live.prune_objects();
    let mut result = structural_counts(&live)?;
    result[4] = hidden_text_count(&live)?;
    Ok(result)
}

fn structural_counts(pdf: &Document) -> Result<[usize; 9], String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let mut counts = [0; 9];
    let mut metadata = member(pdf, &pdf.trailer, b"Info")
        .and_then(as_dictionary)
        .map_or(0, Dictionary::len);
    let mut metadata_streams = BTreeSet::new();
    let mut page_comments = BTreeSet::new();
    let mut page_widgets = BTreeSet::new();
    let mut page_attachment_ids = BTreeSet::new();
    for page in pdf.get_pages().into_values() {
        let dictionary = pdf.get_dictionary(page).map_err(explain)?;
        let Some(array) = member(pdf, dictionary, b"Annots").filter(|a| !matches!(a, Object::Null))
        else {
            continue;
        };
        for annotation in array.as_array().map_err(explain)? {
            let tag = deref(pdf, annotation)
                .and_then(as_dictionary)
                .and_then(annotation_type)
                .ok_or("invalid annotation entry")?;
            match tag {
                b"Link" => counts[7] += 1,
                b"Widget" => {
                    if let Ok(id) = annotation.as_reference() {
                        page_widgets.insert(id);
                    }
                }
                b"FileAttachment" => {
                    if let Ok(id) = annotation.as_reference() {
                        page_attachment_ids.insert(id);
                    } else {
                        counts[1] += 1;
                    }
                    if let Ok(id) = annotation.as_reference() {
                        page_comments.insert(id);
                    }
                    counts[2] += 1;
                }
                b"Popup" => {}
                _ => {
                    if let Ok(id) = annotation.as_reference() {
                        page_comments.insert(id);
                    }
                    counts[2] += 1;
                }
            }
        }
    }
    let mut files = BTreeSet::new();
    let mut actions = BTreeSet::new();
    for (&id, object) in &pdf.objects {
        let Some(dictionary) = as_dictionary(object) else {
            continue;
        };
        let kind = dictionary
            .get(b"Type")
            .and_then(Object::as_name)
            .unwrap_or_default();
        if kind == b"Metadata" {
            metadata_streams.insert(id);
        }
        if let Ok(value) = dictionary.get(b"Metadata") {
            if let Ok(id) = value.as_reference() {
                metadata_streams.insert(id);
            } else if !matches!(value, Object::Null) {
                metadata += 1;
            }
        }
        if (kind == b"Filespec" && dictionary.has(b"EF")) || kind == b"EmbeddedFile" {
            files.insert(id);
        }
        if kind == b"Annot"
            && let Some(tag) = annotation_type(dictionary)
        {
            if tag == b"Widget" {
                page_widgets.insert(id);
            }
            if !matches!(tag, b"Widget" | b"Popup" | b"Link") && !page_comments.contains(&id) {
                counts[2] += 1;
            }
            if tag == b"FileAttachment" {
                page_attachment_ids.insert(id);
            }
        }
        if let Some(value) = dictionary.get(b"AF").ok().and_then(|o| deref(pdf, o)) {
            counts[1] += value.as_array().map(Vec::len).unwrap_or(1);
        }
        if kind == b"Action" || dictionary.has(b"JS") || dictionary.has(b"AA") {
            actions.insert(id);
        }
        counts[8] += usize::from(dictionary.has(b"PieceInfo"));
    }
    let names = member(pdf, catalog, b"Names").and_then(as_dictionary);
    if let Some(tree) = names.and_then(|names| names.get(b"EmbeddedFiles").ok()) {
        counts[1] += named_files(pdf, tree)?;
    }
    counts[1] += page_attachment_ids.len();
    if counts[1] == 0 && !files.is_empty() {
        counts[1] = files.len();
    }
    counts[0] = metadata + metadata_streams.len();
    if catalog.has(b"AcroForm") {
        counts[3] = crate::automation::forms::list(pdf)
            .map(|items| items.len())
            .unwrap_or_else(|_| page_widgets.len().max(1));
    } else {
        counts[3] = page_widgets.len();
    }
    if let Some(props) = member(pdf, catalog, b"OCProperties").and_then(as_dictionary)
        && let Some(configuration) = member(pdf, props, b"D").and_then(as_dictionary)
    {
        counts[5] += member(pdf, configuration, b"OFF")
            .and_then(|o| o.as_array().ok())
            .map_or(0, Vec::len);
        if configuration
            .get(b"BaseState")
            .and_then(Object::as_name)
            .ok()
            == Some(b"OFF")
        {
            let groups = member(pdf, props, b"OCGs")
                .and_then(|o| o.as_array().ok())
                .map_or(0, Vec::len);
            let enabled = member(pdf, configuration, b"ON")
                .and_then(|o| o.as_array().ok())
                .map_or(0, Vec::len);
            counts[5] = groups.saturating_sub(enabled);
        }
    }
    if let Some(tree) = member(pdf, catalog, b"Outlines").and_then(as_dictionary) {
        counts[6] = bookmark_count(pdf, tree)?;
    }
    counts[7] += actions.len()
        + usize::from(catalog.has(b"OpenAction"))
        + usize::from(names.is_some_and(|names| names.has(b"JavaScript")));
    Ok(counts)
}

fn named_files(pdf: &Document, root: &Object) -> Result<usize, String> {
    let mut seen = BTreeSet::new();
    let mut queue = vec![(root, 0)];
    let mut count = 0usize;
    while let Some((object, depth)) = queue.pop() {
        if depth > 64 || queue.len() > 10_000 {
            return Err("attachment name tree exceeds the supported limits".into());
        }
        if let Ok(id) = object.as_reference()
            && !seen.insert(id)
        {
            return Err("cyclic attachment name tree".into());
        }
        let dictionary = deref(pdf, object)
            .and_then(as_dictionary)
            .ok_or("invalid attachment name tree")?;
        if let Some(names) = member(pdf, dictionary, b"Names").and_then(|o| o.as_array().ok()) {
            count += names.len() / 2;
        }
        if let Some(children) = member(pdf, dictionary, b"Kids").and_then(|o| o.as_array().ok()) {
            queue.extend(children.iter().map(|child| (child, depth + 1)));
        }
    }
    Ok(count)
}

fn bookmark_count(pdf: &Document, root: &Dictionary) -> Result<usize, String> {
    let mut seen = BTreeSet::new();
    let mut work = root.get(b"First").into_iter().collect::<Vec<_>>();
    let mut total = 0;
    while let Some(item) = work.pop() {
        let id = item.as_reference().map_err(explain)?;
        if !seen.insert(id) || seen.len() > 10_000 {
            return Err("invalid or oversized bookmark tree".into());
        }
        let bookmark = pdf.get_dictionary(id).map_err(explain)?;
        total += 1;
        work.extend(bookmark.get(b"First"));
        work.extend(bookmark.get(b"Next"));
    }
    Ok(total)
}

fn hidden_text_count(pdf: &Document) -> Result<usize, String> {
    let mut scanned = BTreeSet::new();
    let mut budget = 64 * 1024 * 1024usize;
    let mut count = 0;
    let mut read = |stream: &Stream| {
        let bytes = stream
            .get_plain_content_with_limit(budget.min(MAX_STREAM_BYTES))
            .map_err(explain)?;
        budget = budget
            .checked_sub(bytes.len())
            .ok_or("hidden text scan exceeded the decoded stream budget")?;
        Ok::<Vec<u8>, String>(bytes)
    };
    for page in pdf.get_pages().into_values() {
        let mut bytes = Vec::new();
        for id in pdf.get_page_contents(page) {
            scanned.insert(id);
            let stream = pdf
                .get_object(id)
                .and_then(Object::as_stream)
                .map_err(explain)?;
            let plain = read(stream)?;
            if bytes.len() + plain.len() > MAX_STREAM_BYTES {
                return Err("page content exceeds the hidden text scan limit".into());
            }
            bytes.extend(plain);
            bytes.push(b' ');
        }
        count += hidden_operations(&bytes)?;
    }
    for (&id, object) in &pdf.objects {
        if let Ok(stream) = object.as_stream()
            && annotation_type(&stream.dict) == Some(b"Form")
            && !scanned.contains(&id)
        {
            count += hidden_operations(&read(stream)?)?;
        }
    }
    Ok(count)
}

fn hidden_operations(bytes: &[u8]) -> Result<usize, String> {
    #[derive(Clone, Copy, Default)]
    enum TextVisibility {
        #[default]
        Visible,
        Hidden,
    }

    let mut visibility = TextVisibility::Visible;
    let mut history = Vec::new();
    let mut count = 0;
    for operation in Content::decode(bytes).map_err(explain)?.operations {
        match operation.operator.as_str() {
            "Tr" => {
                let mode = operation
                    .operands
                    .first()
                    .and_then(|value| value.as_i64().ok());
                visibility = match mode {
                    Some(3 | 7) => TextVisibility::Hidden,
                    _ => TextVisibility::Visible,
                };
            }
            "q" => history.push(visibility),
            "Q" => visibility = history.pop().unwrap_or_default(),
            "Tj" | "TJ" | "'" | "\"" if matches!(visibility, TextVisibility::Hidden) => count += 1,
            _ => {}
        }
    }
    Ok(count)
}

#[cfg(test)]
mod hidden_text_tests {
    use super::hidden_operations;

    #[test]
    fn hidden_text_visibility_is_restored_with_the_graphics_state() {
        let operations = br#"
            BT
            (visible) Tj 3 Tr (hidden) Tj
            q 0 Tr (visible) Tj q 7 Tr (hidden) Tj Q (visible) Tj Q
            (hidden) Tj
            ET
        "#;
        assert_eq!(hidden_operations(operations).unwrap(), 3);
    }
}

fn remove_standard(pdf: &mut Document, args: RemoveId) -> Result<&'static str, String> {
    let label = match args.standard.as_str() {
        "pdfa" => "PDF/A",
        "pdfx" => "PDF/X",
        _ => return Err("unknown PDF standard".into()),
    };
    let mut changed = false;
    if args.standard == "pdfx" {
        let location = pdf.trailer.get(b"Info").ok().cloned();
        if let Some(value) = location {
            let (id, object) = pdf.dereference(&value).map_err(explain)?;
            if !matches!(object, Object::Null) {
                let mut data = object.as_dict().map_err(explain)?.clone();
                let version = data.remove(b"GTS_PDFXVersion").is_some();
                let conformance = data.remove(b"GTS_PDFXConformance").is_some();
                if version || conformance {
                    changed = true;
                    if let Some(id) = id {
                        pdf.objects.insert(id, Object::Dictionary(data));
                    } else {
                        pdf.trailer.set("Info", data);
                    }
                }
            }
        }
    }
    let metadata = pdf.catalog().map_err(explain)?.get(b"Metadata").ok();
    if let Some(raw) = metadata
        && !matches!(raw, Object::Null)
    {
        let (id, object) = pdf.dereference(raw).map_err(explain)?;
        let mut stream = object.as_stream().map_err(explain)?.clone();
        let decoded = stream
            .get_plain_content_with_limit(MAX_STREAM_BYTES)
            .map_err(explain)?;
        if let Some(clean) = strip_identification(&decoded, &args.standard)? {
            changed = true;
            stream.set_plain_content(clean);
            if let Some(id) = id {
                pdf.objects.insert(id, Object::Stream(stream));
            } else {
                let id = pdf.add_object(stream);
                pdf.catalog_mut().map_err(explain)?.set("Metadata", id);
                // The privacy edit records new objects and keeps the allocated id.
            }
        }
    }
    if !changed {
        return Err(format!("the document doesn't declare {label}"));
    }
    Ok(if args.standard == "pdfa" {
        "Remove PDF/A identification"
    } else {
        "Remove PDF/X identification"
    })
}

fn strip_identification(input: &[u8], standard: &str) -> Result<Option<Vec<u8>>, String> {
    let text = std::str::from_utf8(input)
        .map_err(explain)?
        .trim_start_matches('\u{feff}');
    let mut reader = NsReader::from_str(text);
    let mut output = Writer::new(Vec::new());
    let mut skipped = 0usize;
    let mut changes = false;
    let mut depth = 0usize;
    loop {
        let event = reader.read_event().map_err(explain)?;
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(node) | Event::Empty(node) => {
                if !empty {
                    depth += 1;
                }
                if depth > 128 {
                    return Err("XMP metadata XML nesting limit exceeded".into());
                }
                if skipped > 0 {
                    if !empty {
                        skipped += 1;
                    }
                    continue;
                }
                let (namespace, name) = reader.resolver().resolve_element(node.name());
                if identification(namespace, name.as_ref(), standard) {
                    changes = true;
                    skipped = usize::from(!empty);
                    continue;
                }
                let node = strip_attributes(&reader, node, standard, &mut changes)?;
                output
                    .write_event(if empty {
                        Event::Empty(node)
                    } else {
                        Event::Start(node)
                    })
                    .map_err(explain)?;
            }
            Event::End(end) => {
                depth = depth.checked_sub(1).ok_or("unexpected XMP closing tag")?;
                if skipped > 0 {
                    skipped -= 1;
                } else {
                    output.write_event(Event::End(end)).map_err(explain)?;
                }
            }
            Event::DocType(_) => {
                return Err("XMP document type declarations are unsupported".into());
            }
            Event::Eof => break,
            event if skipped == 0 => output.write_event(event).map_err(explain)?,
            _ => {}
        }
    }
    if depth != 0 || skipped != 0 {
        return Err("unclosed XMP metadata XML".into());
    }
    Ok(changes.then(|| output.into_inner()))
}

fn strip_attributes<'a>(
    reader: &NsReader<&[u8]>,
    node: BytesStart<'a>,
    standard: &str,
    changes: &mut bool,
) -> Result<BytesStart<'a>, String> {
    let mut output = node.clone();
    output.clear_attributes();
    for attribute in node.attributes() {
        let attribute = attribute.map_err(explain)?;
        let (namespace, name) = reader.resolver().resolve_attribute(attribute.key);
        if identification(namespace, name.as_ref(), standard) {
            *changes = true;
        } else {
            output.push_attribute(attribute);
        }
    }
    Ok(output)
}

fn identification(namespace: ResolveResult<'_>, name: &str, standard: &str) -> bool {
    let ResolveResult::Bound(namespace) = namespace else {
        return false;
    };
    match (standard, namespace.as_ref()) {
        ("pdfa", "http://www.aiim.org/pdfa/ns/id/") => true,
        ("pdfx", "http://www.npes.org/pdfx/ns/id/" | "http://ns.adobe.com/pdfx/1.3/") => {
            matches!(name, "GTS_PDFXVersion" | "GTS_PDFXConformance")
        }
        _ => false,
    }
}
