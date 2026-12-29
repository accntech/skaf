//! Convert the bounded, single-page XDP subset into editable PDF widgets.
//! The original packet stays in the file until the user converts or flattens it.

use super::*;
use quick_xml::{NsReader, events::Event, name::ResolveResult};
use std::ops::Range;

const PACKET_LIMIT: usize = 4 * 1024 * 1024;
pub(in crate::automation::forms) const OWN_LAYOUT: &[u8] = b"SkafXdpLayout";
const BINDING: &[u8] = b"SkafXdpDataPath";

struct Element {
    name: String,
    qualified: String,
    namespace: Option<String>,
    attributes: BTreeMap<String, String>,
    children: Vec<Self>,
    text: String,
    content: Range<usize>,
    empty: bool,
}

impl Element {
    fn read(
        start: &quick_xml::events::BytesStart<'_>,
        from: usize,
        to: usize,
        namespace: Option<String>,
        empty: bool,
    ) -> Result<Self, String> {
        let name = start.local_name().as_ref().to_owned();
        let qualified = start.name().as_ref().to_owned();
        let mut attributes = BTreeMap::new();
        for attr in start.attributes() {
            let attr = attr.map_err(explain)?;
            let key = attr.key.as_ref();
            if key == "xmlns" || key.starts_with("xmlns:") {
                continue;
            }
            let value = attr
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(explain)?;
            attributes.insert(key.into(), value.into_owned());
        }
        Ok(Self {
            name,
            qualified,
            namespace,
            attributes,
            children: vec![],
            text: String::new(),
            content: if empty { from..to } else { to..to },
            empty,
        })
    }
    fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|node| node.name == name)
    }
    fn exactly(&self, name: &str) -> Result<&Self, String> {
        let mut matches = self.children.iter().filter(|node| node.name == name);
        let value = matches
            .next()
            .ok_or_else(|| format!("XDP requires {name}"))?;
        if matches.next().is_some() {
            return Err(format!("XDP contains repeated {name}"));
        }
        Ok(value)
    }
    fn point(&self, name: &str, fallback: Option<f32>) -> Result<f32, String> {
        let Some(input) = self.attributes.get(name) else {
            return fallback.ok_or_else(|| format!("XDP requires a fixed {name} dimension"));
        };
        let (number, factor) = [
            ("pt", 1.),
            ("mm", 72. / 25.4),
            ("cm", 72. / 2.54),
            ("in", 72.),
        ]
        .into_iter()
        .find_map(|(unit, factor)| input.strip_suffix(unit).map(|number| (number, factor)))
        .unwrap_or((input, 1.));
        let points = number.trim().parse::<f32>().map_err(explain)? * factor;
        if !points.is_finite() || points.abs() > 14_400. {
            return Err("XDP dimension exceeds supported bounds".into());
        }
        Ok(points)
    }
    fn along(&self, path: &[String]) -> Result<Option<&Self>, String> {
        let mut current = self;
        for name in path {
            let mut matches = current.children.iter().filter(|node| &node.name == name);
            let Some(next) = matches.next() else {
                return Ok(None);
            };
            if matches.next().is_some() {
                return Err("XDP contains repeated data bindings".into());
            }
            current = next;
        }
        Ok(Some(current))
    }
}

fn parse(bytes: &[u8]) -> Result<Element, String> {
    std::str::from_utf8(bytes).map_err(explain)?;
    let mut reader = NsReader::from_reader(bytes);
    let mut stack: Vec<Element> = vec![];
    let mut root = None;
    let mut count = 0usize;
    loop {
        let start = reader.buffer_position() as usize;
        let (binding, event) = reader.read_resolved_event().map_err(explain)?;
        let namespace = match binding {
            ResolveResult::Bound(name) => Some(name.as_ref().to_owned()),
            ResolveResult::Unbound => None,
            ResolveResult::Unknown(_) => return Err("unknown XML namespace in XDP".into()),
        };
        let end = reader.buffer_position() as usize;
        let node = match event {
            Event::Start(ref part) | Event::Empty(ref part) => {
                count += 1;
                if count > 4096 || stack.len() >= 48 {
                    return Err("XDP exceeds the XML complexity limit".into());
                }
                let node = Element::read(
                    part,
                    start,
                    end,
                    namespace,
                    matches!(event, Event::Empty(_)),
                )?;
                if matches!(event, Event::Start(_)) {
                    stack.push(node);
                    continue;
                }
                node
            }
            Event::End(_) => {
                let mut node = stack.pop().ok_or("unbalanced XDP")?;
                node.content.end = start;
                node
            }
            Event::Text(t) => {
                let decoded = t.xml10_content();
                if let Some(element) = stack.last_mut() {
                    element.text.push_str(&decoded);
                } else if !decoded.trim().is_empty() {
                    return Err("text outside the XDP root".into());
                }
                continue;
            }
            Event::GeneralRef(r) => {
                let name: &str = r.as_ref();
                let value = match name {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "apos" => '\'',
                    "quot" => '"',
                    _ => r
                        .resolve_char_ref()
                        .map_err(explain)?
                        .ok_or("unknown XDP entity")?,
                };
                stack
                    .last_mut()
                    .ok_or("entity outside the XDP root")?
                    .text
                    .push(value);
                continue;
            }
            Event::CData(t) => {
                stack
                    .last_mut()
                    .ok_or("CDATA outside the XDP root")?
                    .text
                    .push_str(&t.xml10_content());
                continue;
            }
            Event::DocType(_) | Event::PI(_) => {
                return Err("XML declarations of external content are unsupported in XDP".into());
            }
            Event::Eof => break,
            _ => continue,
        };
        if let Some(parent) = stack.last_mut() {
            parent.children.push(node);
        } else if root.replace(node).is_some() {
            return Err("multiple XDP roots".into());
        }
    }
    if !stack.is_empty() {
        return Err("truncated XDP".into());
    }
    let root = root.ok_or("missing XDP root")?;
    if root.name != "xdp" || root.namespace.as_deref() != Some("http://ns.adobe.com/xdp/") {
        return Err("an XDP stream with one root is required".into());
    }
    Ok(root)
}

fn data_root(root: &Element) -> Result<&Element, String> {
    const XFA_DATA: &str = "http://www.xfa.org/schema/xfa-data/1.0/";
    let datasets = root.exactly("datasets")?;
    let data = datasets.exactly("data")?;
    if datasets.namespace.as_deref() != Some(XFA_DATA)
        || data.namespace.as_deref() != Some(XFA_DATA)
    {
        return Err("XDP data packet has an unknown namespace".into());
    }
    Ok(data)
}

struct PositionedField {
    path: Vec<String>,
    rect: [f32; 4],
    default: Option<String>,
    multiline: bool,
}

fn supported_template_namespace(node: &Element, expected: &str) -> bool {
    node.namespace.as_deref() == Some(expected)
        && node
            .children
            .iter()
            .all(|child| supported_template_namespace(child, expected))
}

fn layout(
    node: &Element,
    offset: [f32; 2],
    scope: &[String],
    fields: &mut Vec<PositionedField>,
) -> Result<f32, String> {
    let name = node
        .attributes
        .get("name")
        .filter(|n| !n.is_empty() && n.len() <= 256)
        .ok_or("expected a named XDP element")?;
    let mut path = scope.to_vec();
    path.push(name.clone());
    let [x, y] = offset;
    if node.name == "field" {
        let width = node.point("w", None)?;
        let height = node.point("h", None)?;
        if width <= 0. || height <= 0. {
            return Err("invalid XDP field dimensions".into());
        }
        let ui = node.exactly("ui")?.exactly("textEdit")?;
        if node
            .attributes
            .keys()
            .any(|key| !matches!(key.as_str(), "name" | "x" | "y" | "w" | "h"))
            || node
                .children
                .iter()
                .any(|entry| !matches!(entry.name.as_str(), "ui" | "value"))
            || !ui.children.is_empty()
            || ui.attributes.keys().any(|key| key != "multiLine")
        {
            return Err("XDP text field has unsupported properties".into());
        }
        let default = node
            .child("value")
            .map(|value| value.exactly("text").map(|text| text.text.clone()))
            .transpose()?;
        fields.push(PositionedField {
            path,
            rect: [x, y, x + width, y + height],
            default,
            multiline: ui.attributes.get("multiLine").is_some_and(|v| v == "1"),
        });
        return Ok(height);
    }
    let flow = match node
        .attributes
        .get("layout")
        .map(String::as_str)
        .unwrap_or("position")
    {
        "position" => false,
        "tb" => true,
        _ => return Err("unsupported XDP subform layout".into()),
    };
    if node
        .attributes
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "x" | "y" | "w" | "h" | "layout"))
        || node
            .children
            .iter()
            .any(|entry| !matches!(entry.name.as_str(), "field" | "subform" | "pageSet"))
    {
        return Err("XDP subform has unsupported layout objects".into());
    }
    let mut height = 0f32;
    for child in node.children.iter().filter(|entry| entry.name != "pageSet") {
        let child_x = if flow {
            0.
        } else {
            child.point("x", Some(0.))?
        };
        let child_y = if flow {
            height
        } else {
            child.point("y", Some(0.))?
        };
        height = height.max(child_y + layout(child, [x + child_x, y + child_y], &path, fields)?);
    }
    node.point("h", Some(height))
}

struct Packet {
    bytes: Vec<u8>,
    parts: Vec<(Range<usize>, ObjectId)>,
}

fn packet(pdf: &Document, form: &Dictionary) -> Result<Packet, String> {
    let (_, object) = pdf
        .dereference(form.get(b"XFA").map_err(explain)?)
        .map_err(explain)?;
    let ids = if let Object::Array(items) = object {
        if items.len() < 4 || items.len() > 128 || items.len() % 2 != 0 {
            return Err("invalid XDP packet array".into());
        }
        let mut names = BTreeSet::new();
        let mut ids = Vec::new();
        for [name, reference] in items.as_chunks::<2>().0 {
            if !names.insert(name.as_str().map_err(explain)?) {
                return Err("duplicate XDP packet".into());
            }
            ids.push(reference.as_reference().map_err(explain)?);
        }
        ids
    } else {
        vec![
            form.get(b"XFA")
                .and_then(Object::as_reference)
                .map_err(explain)?,
        ]
    };
    let mut result = Packet {
        bytes: vec![],
        parts: vec![],
    };
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err("reused XDP stream object".into());
        }
        let first = result.bytes.len();
        let stream = pdf
            .get_object(id)
            .and_then(Object::as_stream)
            .map_err(explain)?;
        let bytes = stream
            .get_plain_content_with_limit(PACKET_LIMIT - first)
            .map_err(explain)?;
        if bytes.len() > PACKET_LIMIT - first {
            return Err("XDP exceeds the packet size limit".into());
        }
        result.bytes.extend(bytes);
        result.parts.push((first..result.bytes.len(), id));
    }
    Ok(result)
}

pub(super) fn materialize(pdf: &mut Document) -> Result<bool, String> {
    let Some((_, acro)) = form(pdf)? else {
        return Ok(false);
    };
    if !acro.has(b"XFA")
        || !root_fields(pdf, acro)?.is_empty()
        || pdf
            .catalog()
            .map_err(explain)?
            .get(b"NeedsRendering")
            .and_then(Object::as_bool)
            .ok()
            != Some(true)
    {
        return Ok(false);
    }
    let packet = packet(pdf, acro)?;
    let root = parse(&packet.bytes)?;
    let template = root.exactly("template")?;
    if !template
        .namespace
        .as_deref()
        .is_some_and(|value| value.starts_with("http://www.xfa.org/schema/xfa-template/"))
    {
        return Err("XDP template has an unknown namespace".into());
    }
    if !supported_template_namespace(template, template.namespace.as_deref().unwrap_or_default()) {
        return Err("mixed XML namespaces in XDP template".into());
    }
    let page = page_id(pdf, 1)?;
    if pdf.get_pages().len() != 1
        || pdf
            .get_page_content_with_limit(page, 1024)
            .map_err(explain)?
            .iter()
            .any(|b| !b.is_ascii_whitespace())
        || !page_annots(pdf, page)?.is_empty()
    {
        return Err("XDP layout needs one blank placeholder page".into());
    }
    let subform = template.exactly("subform")?;
    let area = subform
        .exactly("pageSet")?
        .exactly("pageArea")?
        .exactly("contentArea")?;
    let [x, y] = [area.point("x", Some(0.))?, area.point("y", Some(0.))?];
    let [w, h] = [area.point("w", None)?, area.point("h", None)?];
    let geometry = geometry(pdf, page)?;
    let [_, _, pw, ph] = geometry.display(geometry.crop);
    if x < 0. || y < 0. || w <= 0. || h <= 0. || x + w > pw || y + h > ph {
        return Err("XDP content area must fit the placeholder page".into());
    }
    let mut fields = vec![];
    layout(subform, [x, y], &[], &mut fields)?;
    if fields.is_empty() || fields.len() > 256 {
        return Err("unsupported XDP field count".into());
    }
    let datasets = root
        .child("datasets")
        .map(|_| data_root(&root))
        .transpose()?;
    fields.sort_by(|left, right| {
        left.rect[1]
            .total_cmp(&right.rect[1])
            .then(left.rect[0].total_cmp(&right.rect[0]))
    });
    let mut names = BTreeSet::new();
    for positioned in fields {
        let name = positioned
            .path
            .last()
            .ok_or("XDP field has no name")?
            .clone();
        let [left, top, right, bottom] = positioned.rect;
        if !names.insert(name.clone()) || left < x || top < y || right > x + w || bottom > y + h {
            return Err("XDP fields must have unique names and fit in one page area".into());
        }
        let value = datasets
            .map(|node| node.along(&positioned.path))
            .transpose()?
            .flatten();
        if value.is_some_and(|node| !node.children.is_empty()) {
            return Err("XDP field binds to a non-text data node".into());
        }
        let value = value
            .map(|n| n.text.clone())
            .or_else(|| positioned.default.clone());
        let args: Add = decode(
            json!({"doc":1,"page":1,"type":"text","name":name,"rect":positioned.rect,"multiline":positioned.multiline}),
        )?;
        let (_, id) = create_field(pdf, args, false)?;
        if let Some(value) = value {
            let all = inventory(pdf)?;
            set_value(pdf, lookup(&all, &name)?, json!(value))?;
        }
        let field = pdf.get_dictionary_mut(id).map_err(explain)?;
        if let Some(default) = positioned.default {
            field.set("DV", text_string(&default));
        }
        field.set(
            BINDING,
            positioned
                .path
                .iter()
                .map(|part| text_string(part))
                .collect::<Vec<_>>(),
        );
    }
    let (form_id, form) = form(pdf)?.ok_or("missing XDP form")?;
    let mut form = form.clone();
    form.set(OWN_LAYOUT, true);
    save_form(pdf, form_id, form)?;
    Ok(true)
}

pub(super) fn synchronize(pdf: &mut Document, before: &Document) -> Result<(), String> {
    let Some((_, acro)) = form(pdf)? else {
        return Ok(());
    };
    if acro.get(OWN_LAYOUT).and_then(Object::as_bool).ok() != Some(true) {
        return Ok(());
    }
    let packet = packet(pdf, acro)?;
    let bytes = &packet.bytes;
    let root = parse(bytes)?;
    let datasets = data_root(&root)?;
    let mut edits = Vec::new();
    for id in root_fields(pdf, acro)? {
        let field = pdf.get_dictionary(id).map_err(explain)?;
        let path = field
            .get(BINDING)
            .and_then(Object::as_array)
            .map_err(explain)?
            .iter()
            .map(|part| decode_text_string(part).map_err(explain))
            .collect::<Result<Vec<_>, _>>()?;
        let old = before.get_dictionary(id).map_err(explain)?.get(b"V").ok();
        if field.get(b"V").ok() == old {
            continue;
        }
        let value = field
            .get(b"V")
            .ok()
            .filter(|v| !v.is_null())
            .map(|v| decode_text_string(v).map_err(explain))
            .transpose()?
            .unwrap_or_default();
        let escaped = quick_xml::escape::escape(&value);
        if let Some(node) = datasets.along(&path)? {
            if node.text == value {
                continue;
            }
            if !node.children.is_empty() {
                return Err("cannot rewrite a structured XDP data element".into());
            }
            if node.empty {
                let old_tag = std::str::from_utf8(&bytes[node.content.clone()]).map_err(explain)?;
                let open = old_tag.strip_suffix("/>").ok_or("invalid XDP data tag")?;
                edits.push((
                    node.content.clone(),
                    format!("{open}>{escaped}</{}>", node.qualified),
                ));
            } else {
                edits.push((node.content.clone(), escaped.into_owned()));
            }
        } else {
            let (name, group) = path.split_last().ok_or("invalid empty XDP binding")?;
            let parent = datasets
                .along(group)?
                .filter(|node| !node.empty)
                .ok_or("missing XDP dataset group")?;
            if !name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return Err("invalid XDP data element name".into());
            }
            edits.push((
                parent.content.end..parent.content.end,
                format!("<{name}>{escaped}</{name}>"),
            ));
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    let mut updated = bytes.clone();
    for (range, _) in &edits {
        if !packet.parts.iter().any(|(part, _)| {
            range.start >= part.start && range.start < part.end && range.end <= part.end
        }) {
            return Err("XDP edit would span packet streams".into());
        }
    }
    edits.sort_unstable_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, value) in &edits {
        updated.splice(range.clone(), value.bytes());
    }
    if updated.len() > PACKET_LIMIT || parse(&updated).is_err() {
        return Err("resulting XDP data packet is invalid or too large".into());
    }
    for (part, id) in packet.parts {
        let mut previous = None;
        for (range, value) in edits
            .iter()
            .filter(|(range, _)| range.start >= part.start && range.end <= part.end)
            .filter(|(range, _)| range.start < part.end)
        {
            let local = previous.get_or_insert_with(|| bytes[part.clone()].to_vec());
            local.splice(
                range.start - part.start..range.end - part.start,
                value.bytes(),
            );
        }
        if let Some(content) = previous {
            let stream = pdf
                .get_object_mut(id)
                .and_then(Object::as_stream_mut)
                .map_err(explain)?;
            stream.set_plain_content(content);
        }
    }
    Ok(())
}

pub(super) fn strip_layout_keys(pdf: &mut Document, acro: &mut Dictionary) -> Result<(), String> {
    if acro.remove(OWN_LAYOUT).is_some() {
        for id in root_fields(pdf, acro)? {
            pdf.get_dictionary_mut(id).map_err(explain)?.remove(BINDING);
        }
    }
    Ok(())
}
