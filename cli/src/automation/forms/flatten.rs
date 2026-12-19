use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) fn names() -> &'static [&'static str] {
    &["doc_flatten", "xfa_to_static"]
}

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    [
        ("doc_flatten","Draw form and comment appearances into their pages.",json!({"doc":doc,"comments":{"type":"boolean"},"fields":{"type":"boolean"}})),
        ("xfa_to_static","Keep existing hybrid PDF form fields and remove XFA packets.",json!({"doc":doc})),
    ].into_iter().map(|(name,description,properties)|json!({"name":name,"description":description,
        "command":null,"read_only":false,"input_schema":{"type":"object","additionalProperties":false,
            "required":["doc"],"properties":properties}})).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlattenArgs {
    #[serde(rename = "doc")]
    _doc: usize,
    comments: Option<bool>,
    fields: Option<bool>,
}

pub(crate) struct Change {
    label: &'static str,
    max: u32,
    objects: Vec<(ObjectId, Option<Object>, Option<Object>)>,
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
        pdf.max_id = pdf.max_id.max(self.max);
        Ok(())
    }
}

pub(crate) fn change(
    name: &str,
    pdf: &mut Document,
    args: Value,
) -> Result<(Value, Change), String> {
    let mut draft = pdf.clone();
    let label = match name {
        "doc_flatten" => {
            let args: FlattenArgs = serde_json::from_value(args).map_err(explain)?;
            let (comments, fields) = (args.comments.unwrap_or(true), args.fields.unwrap_or(true));
            let label = match (comments, fields) {
                (true, true) => "Flatten",
                (true, false) => "Flatten comments",
                (false, true) => "Flatten form fields",
                _ => return Err("nothing to flatten".into()),
            };
            flatten(&mut draft, comments, fields)?;
            label
        }
        "xfa_to_static" => {
            static_form(&mut draft)?;
            "Convert to a static form"
        }
        _ => return Err(format!("unknown flatten action {name}")),
    };
    let ids: BTreeSet<_> = draft
        .objects
        .keys()
        .chain(pdf.objects.keys())
        .copied()
        .collect();
    let change = Change {
        label,
        max: draft.max_id,
        objects: ids
            .into_iter()
            .filter_map(|id| {
                let before = pdf.objects.get(&id);
                let after = draft.objects.get(&id);
                (before != after).then(|| (id, before.cloned(), after.cloned()))
            })
            .collect(),
    };
    change.apply(pdf, true)?;
    Ok((json!({}), change))
}

fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn flatten(pdf: &mut Document, comments: bool, fields: bool) -> Result<(), String> {
    if fields && acroform(pdf)?.is_some_and(|(_, dictionary)| dictionary.has(b"XFA")) {
        static_form(pdf)?;
    }
    for page in pdf.get_pages().into_values() {
        let dictionary = pdf.get_dictionary(page).map_err(explain)?;
        if dictionary.has(b"StructParents") {
            return Err(
                "flattening tagged annotations without a structure update is unsupported".into(),
            );
        }
        let original = array(pdf, dictionary.get(b"Annots").ok())?;
        if original.is_empty() {
            continue;
        }
        let mut selected = Vec::new();
        let mut remaining = Vec::new();
        for entry in original {
            let annot = pdf
                .dereference(&entry)
                .and_then(|(_, object)| object.as_dict())
                .map_err(explain)?;
            let kind = annot
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map_err(explain)?;
            let flatten = if kind == b"Widget" {
                fields
            } else {
                comments
                    && !matches!(
                        kind,
                        b"Link"
                            | b"Screen"
                            | b"3D"
                            | b"RichMedia"
                            | b"Movie"
                            | b"Sound"
                            | b"PrinterMark"
                            | b"TrapNet"
                    )
            };
            if !flatten {
                remaining.push(entry);
                continue;
            }
            if annot.has(b"StructParent") {
                return Err("flattening tagged annotations is unsupported".into());
            }
            let flags = annot.get(b"F").and_then(Object::as_i64).unwrap_or(0);
            if flags & (1 | 2 | 32) != 0 || kind == b"Popup" {
                continue;
            }
            if flags & (8 | 16) != 0 {
                return Err(
                    "annotations fixed to the viewport cannot be flattened faithfully".into(),
                );
            }
            let (Some(normal), rect) = (
                appearance(pdf, annot)?,
                coordinates::<4>(
                    annot
                        .get(b"Rect")
                        .and_then(Object::as_array)
                        .map_err(explain)?,
                )?,
            ) else {
                if kind == b"Widget" && blank_widget(pdf, annot) {
                    continue;
                }
                return Err(format!(
                    "{} has no normal appearance to flatten",
                    String::from_utf8_lossy(kind)
                ));
            };
            selected.push((rect, normal));
        }
        if selected.is_empty()
            && remaining.len() == array(pdf, dictionary.get(b"Annots").ok())?.len()
        {
            continue;
        }
        bake_page(pdf, page, &selected, remaining)?;
    }
    if fields && let Some((id, mut form)) = acroform(pdf)? {
        form.set("Fields", Vec::<Object>::new());
        for key in [b"CO".as_slice(), b"NeedAppearances", b"SigFlags"] {
            form.remove(key);
        }
        replace_acroform(pdf, id, form)?;
    }
    Ok(())
}

fn blank_widget(pdf: &Document, annot: &Dictionary) -> bool {
    let mut current = annot;
    let mut visited = BTreeSet::new();
    for _ in 0..32 {
        if let Ok(value) = current.get(b"V") {
            return value.is_null()
                || value.as_str().is_ok_and(|bytes| bytes.is_empty())
                || value.as_name().is_ok_and(|name| name == b"Off");
        }
        let Ok(parent) = current.get(b"Parent").and_then(Object::as_reference) else {
            return true;
        };
        if !visited.insert(parent) {
            return false;
        }
        let Ok(parent) = pdf.get_dictionary(parent) else {
            return false;
        };
        current = parent;
    }
    false
}

fn appearance(pdf: &Document, annot: &Dictionary) -> Result<Option<Object>, String> {
    let Ok(normal) = annot
        .get_deref(b"AP", pdf)
        .and_then(Object::as_dict)
        .and_then(|ap| ap.get(b"N"))
    else {
        return Ok(None);
    };
    match pdf.dereference(normal).map_err(explain)?.1 {
        Object::Stream(_) => Ok(Some(normal.clone())),
        Object::Dictionary(states) => {
            let value = annot.get(b"AS").and_then(Object::as_name).unwrap_or(b"Off");
            states
                .get(value)
                .or_else(|_| states.get(b"Off"))
                .cloned()
                .map(Some)
                .map_err(explain)
        }
        _ => Err("annotation appearance has an invalid type".into()),
    }
}

fn array(pdf: &Document, object: Option<&Object>) -> Result<Vec<Object>, String> {
    match object
        .map(|value| pdf.dereference(value).map(|(_, object)| object))
        .transpose()
        .map_err(explain)?
    {
        Some(Object::Array(values)) => Ok(values.clone()),
        None | Some(Object::Null) => Ok(Vec::new()),
        _ => Err("invalid PDF array".into()),
    }
}

fn coordinates<const N: usize>(values: &[Object]) -> Result<[f32; N], String> {
    if values.len() != N {
        return Err("invalid appearance geometry".into());
    }
    let mut output = [0.; N];
    for (slot, value) in output.iter_mut().zip(values) {
        *slot = value.as_float().map_err(explain)?;
    }
    if output
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 1_000_000.)
    {
        return Err("appearance coordinates exceed the supported range".into());
    }
    Ok(output)
}

fn fit(matrix: [f32; 6], bbox: [f32; 4], target: [f32; 4]) -> Result<[f32; 4], String> {
    let [a, b, c, d, e, f] = matrix;
    let [l, bot, r, t] = bbox;
    let mut actual = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for [x, y] in [[l, bot], [l, t], [r, bot], [r, t]] {
        let tx = a * x + c * y + e;
        let ty = b * x + d * y + f;
        actual = [
            actual[0].min(tx),
            actual[1].min(ty),
            actual[2].max(tx),
            actual[3].max(ty),
        ];
    }
    let [l, b, r, t] = target;
    let (width, height) = (actual[2] - actual[0], actual[3] - actual[1]);
    if width <= 0. || height <= 0. || l >= r || b >= t {
        return Err("appearance has empty bounds".into());
    }
    let (sx, sy) = ((r - l) / width, (t - b) / height);
    let result = [sx, sy, l - sx * actual[0], b - sy * actual[1]];
    if result
        .iter()
        .any(|value| !value.is_finite() || value.abs() > 1_000_000.)
    {
        return Err("invalid appearance transform".into());
    }
    Ok(result)
}

fn bake_page(
    pdf: &mut Document,
    page: ObjectId,
    selected: &[([f32; 4], Object)],
    annots: Vec<Object>,
) -> Result<(), String> {
    use std::fmt::Write as _;
    let mut resources = crate::pdf::Summary { document: pdf }
        .inherited(page, b"Resources")
        .map_or_else(
            || Ok(Dictionary::new()),
            |object| object.as_dict().cloned().map_err(explain),
        )?;
    let mut xobjects = resources
        .get_deref(b"XObject", pdf)
        .ok()
        .map(|o| o.as_dict().cloned())
        .transpose()
        .map_err(explain)?
        .unwrap_or_default();
    let mut operations = String::new();
    for (rect, object) in selected {
        let stream = pdf
            .dereference(object)
            .and_then(|(_, object)| object.as_stream())
            .map_err(explain)?;
        if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form") {
            return Err("appearance is not a Form XObject".into());
        }
        let bbox = coordinates(
            stream
                .dict
                .get(b"BBox")
                .and_then(Object::as_array)
                .map_err(explain)?,
        )?;
        let matrix = match stream.dict.get(b"Matrix") {
            Ok(object) => coordinates(object.as_array().map_err(explain)?)?,
            Err(_) => [1., 0., 0., 1., 0., 0.],
        };
        let [sx, sy, dx, dy] = fit(matrix, bbox, *rect)?;
        let key = (0..20_000)
            .map(|i| format!("SkafFlattened{i}"))
            .find(|name| !xobjects.has(name.as_bytes()))
            .ok_or("flattened form resource quota exceeded")?;
        let reference = if object.as_reference().is_ok() {
            object.clone()
        } else {
            Object::Reference(pdf.add_object(stream.clone()))
        };
        xobjects.set(key.as_bytes(), reference);
        let _ = writeln!(
            operations,
            "q {sx:.7} 0 0 {sy:.7} {dx:.5} {dy:.5} cm /{key} Do Q"
        );
    }
    if !operations.is_empty() {
        resources.set("XObject", xobjects);
        let page_dictionary = pdf.get_dictionary(page).map_err(explain)?;
        let mut streams = match page_dictionary.get(b"Contents") {
            Ok(value) => match pdf.dereference(value).map_err(explain)?.1 {
                Object::Stream(_) => vec![value.clone()],
                Object::Array(values) => values.clone(),
                Object::Null => Vec::new(),
                _ => return Err("invalid page content data".into()),
            },
            Err(_) => Vec::new(),
        };
        if !streams.is_empty() {
            let begin = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
            let end = pdf.add_object(Stream::new(Dictionary::new(), b"Q\n".to_vec()));
            streams.insert(0, Object::Reference(begin));
            streams.push(Object::Reference(end));
        }
        streams.push(Object::Reference(
            pdf.add_object(Stream::new(Dictionary::new(), operations.into_bytes())),
        ));
        let dictionary = pdf.get_dictionary_mut(page).map_err(explain)?;
        dictionary.set("Contents", streams);
        dictionary.set("Resources", resources);
    }
    pdf.get_dictionary_mut(page)
        .map_err(explain)?
        .set("Annots", annots);
    Ok(())
}

fn acroform(pdf: &Document) -> Result<Option<(Option<ObjectId>, Dictionary)>, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let Ok(acro) = catalog.get(b"AcroForm") else {
        return Ok(None);
    };
    let (_, dictionary) = pdf.dereference(acro).map_err(explain)?;
    Ok(Some((
        acro.as_reference().ok(),
        dictionary.as_dict().cloned().map_err(explain)?,
    )))
}

fn replace_acroform(
    pdf: &mut Document,
    id: Option<ObjectId>,
    form: Dictionary,
) -> Result<(), String> {
    if let Some(id) = id {
        pdf.set_object(id, form);
    } else {
        pdf.catalog_mut().map_err(explain)?.set("AcroForm", form);
    }
    Ok(())
}

fn static_form(pdf: &mut Document) -> Result<(), String> {
    let (id, mut form) = acroform(pdf)?
        .filter(|(_, form)| form.has(b"XFA"))
        .ok_or("An XFA form is required for this operation")?;
    if crate::automation::forms::is_laid_out_xdp(&form) {
        crate::automation::forms::clear_xdp_layout(pdf, &mut form)?;
        let packet = form.remove(b"XFA").ok_or("missing XDP packet")?;
        replace_acroform(pdf, id, form)?;
        discard_packet_objects(pdf, &packet);
        pdf.catalog_mut()
            .map_err(explain)?
            .remove(b"NeedsRendering");
        return Ok(());
    }
    if pdf
        .catalog()
        .map_err(explain)?
        .get(b"NeedsRendering")
        .and_then(Object::as_bool)
        .ok()
        == Some(true)
    {
        return Err("dynamic XFA requires a layout engine; existing PDF pages cannot be taken as its fallback".into());
    }
    let mut painted = 0usize;
    for page in pdf.get_pages().into_values() {
        let dictionary = pdf.get_dictionary(page).map_err(explain)?;
        for widget in array(pdf, dictionary.get(b"Annots").ok())? {
            let widget = pdf
                .dereference(&widget)
                .and_then(|(_, value)| value.as_dict())
                .map_err(explain)?;
            if widget.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget")
                && appearance(pdf, widget)?.is_some()
            {
                painted += 1;
            }
        }
    }
    if painted == 0 || array(pdf, form.get(b"Fields").ok())?.is_empty() {
        return Err("XFA has no already-laid-out AcroForm fallback with widget appearances".into());
    }
    let xfa = form.remove(b"XFA").ok_or("missing XFA packets")?;
    let pairs = pdf
        .dereference(&xfa)
        .map_err(explain)?
        .1
        .as_array()
        .map_err(|_| "only packet-based hybrid XFA with static PDF pages is supported")?;
    if pairs.is_empty() || pairs.len() % 2 != 0 {
        return Err("invalid XFA packet list".into());
    }
    let mut datasets = Vec::new();
    let mut template = false;
    for pair in pairs.as_chunks::<2>().0 {
        let name = pair[0].as_str().map_err(explain)?;
        let stream = pdf
            .dereference(&pair[1])
            .and_then(|(_, value)| value.as_stream())
            .map_err(explain)?;
        if name == b"datasets" {
            let bytes = stream
                .get_plain_content_with_limit(4 * 1024 * 1024)
                .map_err(explain)?;
            datasets.extend(xml_values(&bytes)?);
        } else if name == b"template" {
            template = true;
        }
    }
    if !template {
        return Err("hybrid XFA has no template packet".into());
    }
    let mut inventory = pdf.clone();
    replace_acroform(&mut inventory, id, form.clone())?;
    let values = crate::automation::forms::list(&inventory)?;
    for (name, text) in datasets {
        if !values.iter().any(|entry| {
            entry["name"]
                .as_str()
                .is_some_and(|field| field.rsplit('.').next() == Some(&name))
                && entry["value"].as_str().is_some_and(|value| value == text)
        }) {
            return Err(format!(
                "XFA dataset value for {name:?} does not match a static PDF field"
            ));
        }
    }
    replace_acroform(pdf, id, form)?;
    discard_packet_objects(pdf, &xfa);
    pdf.catalog_mut()
        .map_err(explain)?
        .remove(b"NeedsRendering");
    Ok(())
}

// Remove only detached packet objects. The rest of the PDF retains its
// original object inventory, including streams shared by another feature.
fn discard_packet_objects(pdf: &mut Document, packet: &Object) {
    let mut candidates = BTreeSet::new();
    if let Ok(id) = packet.as_reference() {
        candidates.insert(id);
    }
    if let Ok((_, Object::Array(entries))) = pdf.dereference(packet) {
        candidates.extend(entries.iter().filter_map(|entry| entry.as_reference().ok()));
    }
    let reachable: BTreeSet<_> = pdf.traverse_objects(|_| {}).into_iter().collect();
    for id in candidates.difference(&reachable) {
        pdf.objects.remove(id);
    }
}

fn xml_values(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut values = BTreeMap::new();
    let mut stack = Vec::new();
    let mut data_depth = None;
    loop {
        match reader.read_event().map_err(explain)? {
            Event::Start(start) => {
                let key = start.local_name().as_ref().to_owned();
                stack.push(key);
                if stack.last().is_some_and(|name| name == "data") && data_depth.is_none() {
                    data_depth = Some(stack.len());
                }
                if stack.len() > 64 {
                    return Err("XFA data nesting exceeds 64 levels".into());
                }
            }
            Event::End(_) => {
                if data_depth == Some(stack.len()) {
                    data_depth = None;
                }
                stack.pop();
            }
            Event::Text(content) if data_depth.is_some_and(|depth| stack.len() > depth) => {
                let key = stack.last().ok_or("invalid XFA data element")?;
                let text = content.to_string();
                if !text.is_empty() && values.insert(key.clone(), text).is_some() {
                    return Err(format!("repeated XFA dataset value {key:?} is unsupported"));
                }
            }
            Event::DocType(_) | Event::GeneralRef(_) | Event::CData(_) => {
                return Err("complex XFA dataset type is unsupported".into());
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(values.into_iter().collect())
}
