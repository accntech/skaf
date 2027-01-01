//! Flat OPC containers. Extract XML payloads from their original spans so
//! embedded markup, compatibility attributes and whitespace survive a save.
use crate::DocxError;
use archive::{Archive, Compression, Limits, Writer, sanitize_path};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use opc::{ContentTypes, normalize};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use xml_tree::{DECL, Doctype, Event, Options, push_esc_attr, to_utf8};

const COUNT: usize = 20_000;
const PART: usize = 256 << 20;
const TOTAL: usize = 512 << 20;
const TYPES: &str = "[Content_Types].xml";
const NS: &str = "http://schemas.microsoft.com/office/2006/xmlPackage";
type Result<T> = std::result::Result<T, DocxError>;
type Attrs = Vec<(String, String)>;
fn limit() -> DocxError {
    DocxError::Limit("Word XML package exceeds the part, depth or byte budget".into())
}
fn xml(e: impl ToString) -> DocxError {
    DocxError::Xml(e.to_string())
}
fn part_error(e: archive::Error) -> DocxError {
    if e.is_limit() { limit() } else { DocxError::Zip(e.to_string()) }
}
fn options() -> Options<'static> {
    let mut opts = Options::default().strict();
    opts.doctype = Doctype::Reject;
    opts.limits.max_input = crate::MAX_XML_FILE;
    opts
}
type Namespace = BTreeMap<String, String>;

fn is_package_prefix(prefix: &str, attrs: &Attrs, parent: Option<&Namespace>, root: &Namespace) -> bool {
    let declared = attrs.iter().find_map(|(key, uri)| {
        let name = if key == "xmlns" { "" } else { key.strip_prefix("xmlns:")? };
        (name == prefix).then_some(uri.as_str())
    });
    if let Some(uri) = declared {
        return uri == NS;
    }
    let key = if prefix.is_empty() { "xmlns".to_owned() } else { format!("xmlns:{prefix}") };
    parent.and_then(|scope| scope.get(&key)).or_else(|| root.get(&key)).is_some_and(|uri| uri == NS)
}

fn package_tag<'a>(name: &'a str, attrs: &Attrs, parent: Option<&Namespace>, root: &Namespace) -> Option<&'a str> {
    let (prefix, local) = name.split_once(':').unwrap_or(("", name));
    is_package_prefix(prefix, attrs, parent, root).then_some(local)
}

fn package_attr<'a>(attrs: &'a Attrs, root: &Namespace, local: &str) -> Option<&'a str> {
    attrs.iter().find_map(|(name, value)| {
        let (prefix, key) = name.split_once(':')?;
        (key == local && is_package_prefix(prefix, attrs, None, root)).then_some(value.as_str())
    })
}
fn declarations(attrs: Attrs) -> BTreeMap<String, String> {
    attrs.into_iter().filter(|(k, _)| k == "xmlns" || k.starts_with("xmlns:")).collect()
}
#[derive(Default)]
enum PartPayload {
    #[default]
    Awaiting,
    Xml(XmlRoot),
    Binary(String),
    Complete,
}

enum XmlRoot {
    Awaiting,
    Reading { start: usize },
    Complete,
}

#[derive(Default)]
struct Member {
    name: String,
    mime: String,
    ns: BTreeMap<String, String>,
    bytes: Vec<u8>,
    payload: PartPayload,
}
impl Member {
    fn new(attrs: Attrs, root: &Namespace) -> Self {
        let name = package_attr(&attrs, root, "name").unwrap_or_default();
        let name = name.strip_prefix('/').unwrap_or(name).to_owned();
        let mime = package_attr(&attrs, root, "contentType").unwrap_or_default().to_owned();
        Self { name, mime, ns: declarations(attrs), ..Default::default() }
    }
    fn start_payload(&mut self, tag: Option<&str>, attrs: Attrs) -> Result<()> {
        match tag {
            Some("xmlData" | "binaryData") if !matches!(self.payload, PartPayload::Awaiting) => {
                return Err(xml("Multiple payloads in a package part"));
            }
            Some("binaryData") => self.payload = PartPayload::Binary(String::new()),
            Some("xmlData") => {
                self.payload = PartPayload::Xml(XmlRoot::Awaiting);
                self.ns.extend(declarations(attrs));
            }
            _ => {}
        }
        Ok(())
    }
    fn finish_payload(&mut self) -> Result<()> {
        match std::mem::take(&mut self.payload) {
            PartPayload::Binary(encoded) => {
                if !self.bytes.is_empty() {
                    return Err(xml("Mixed part encodings"));
                }
                self.bytes = STANDARD.decode(&encoded).map_err(xml)?;
                self.payload = PartPayload::Complete;
            }
            PartPayload::Xml(_) | PartPayload::Complete => self.payload = PartPayload::Complete,
            PartPayload::Awaiting => {}
        }
        Ok(())
    }
    fn start_xml(&mut self, attrs: &Attrs, span: std::ops::Range<usize>, input: &[u8], ns: &BTreeMap<String, String>, room: usize) -> Result<()> {
        let PartPayload::Xml(root) = &mut self.payload else { return Ok(()) };
        if !matches!(root, XmlRoot::Awaiting) {
            return Err(xml("Multiple XML roots in one part"));
        }
        let token = &input[span.clone()];
        let insert = token.iter().position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>')).ok_or_else(|| xml("Incomplete element"))?;
        self.bytes.extend_from_slice(&token[..insert]);
        let own: HashSet<_> = attrs.iter().map(|(k, _)| k.as_str()).collect();
        for (k, v) in self.ns.iter().chain(ns.iter().filter(|(k, _)| !self.ns.contains_key(*k))) {
            if own.contains(k.as_str()) || v == NS {
                continue;
            }
            let extra = format!(" {k}=\"{}\"", xml_tree::esc_attr(v));
            if self.bytes.len() + extra.len() > room.min(PART) {
                return Err(limit());
            }
            self.bytes.extend_from_slice(extra.as_bytes());
        }
        *root = XmlRoot::Reading { start: span.start + insert };
        Ok(())
    }
    fn close_xml(&mut self, input: &[u8], end: usize, room: usize) -> Result<()> {
        if let PartPayload::Xml(root @ XmlRoot::Reading { .. }) = &mut self.payload
            && let XmlRoot::Reading { start } = std::mem::replace(root, XmlRoot::Complete)
        {
            let tail = input.get(start..end).ok_or_else(|| xml("Invalid XML range"))?;
            if self.bytes.len() + tail.len() > room.min(PART) {
                return Err(limit());
            }
            self.bytes.extend_from_slice(tail);
        }
        Ok(())
    }
}
pub(super) fn unpack(input: &[u8]) -> Result<Vec<u8>> {
    if input.len() > crate::MAX_XML_FILE {
        return Err(limit());
    }
    let raw = to_utf8(input);
    let mut events = options().events(&raw);
    let mut root = BTreeMap::new();
    let mut depth = 0usize;
    let mut top = 0usize;
    let mut room = TOTAL;
    let mut elements = 0usize;
    let mut paths = HashSet::new();
    let mut part = None;
    let mut out = Writer::new();
    let mut types = format!(r#"{DECL}<Types xmlns="{}">"#, opc::NS_CONTENT_TYPES);
    while let Some(token) = events.next().map_err(|e| if e.is_limit() { limit() } else { xml(e) })? {
        match token {
            Event::Start { name, attrs } => {
                depth += 1;
                elements += 1;
                if elements > 8_000_000 {
                    return Err(limit());
                }
                match depth {
                    1 => {
                        if package_tag(&name, &attrs, None, &root) != Some("package") {
                            return Err(DocxError::NotWordXml);
                        }
                        root = declarations(attrs);
                    }
                    2 => {
                        top += 1;
                        if top > COUNT {
                            return Err(limit());
                        }
                        if package_tag(&name, &attrs, None, &root) == Some("part") {
                            part = Some(Member::new(attrs, &root));
                        }
                    }
                    3 => {
                        if let Some(p) = &mut part {
                            let tag = package_tag(&name, &attrs, Some(&p.ns), &root);
                            p.start_payload(tag, attrs)?;
                        }
                    }
                    4 => {
                        if let Some(p) = &mut part {
                            if matches!(p.payload, PartPayload::Binary(_)) {
                                return Err(xml("Unexpected markup in binaryData"));
                            }
                            if matches!(p.payload, PartPayload::Xml(_)) {
                                p.start_xml(&attrs, events.span(), &raw, &root, room)?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(value) | Event::CData(value) if depth == 3 => {
                if let Some(Member { payload: PartPayload::Binary(encoded), .. }) = part.as_mut() {
                    if encoded.len() + value.len() > crate::MAX_XML_FILE {
                        return Err(limit());
                    }
                    let max_encoded = room.min(PART).div_ceil(3) * 4;
                    for ch in value.chars().filter(|c| !c.is_ascii_whitespace()) {
                        if encoded.len() >= max_encoded {
                            return Err(limit());
                        }
                        if !ch.is_ascii() {
                            return Err(xml("Invalid binary data"));
                        }
                        encoded.push(ch);
                    }
                }
            }
            Event::End { .. } => {
                match depth {
                    4 => {
                        if let Some(p) = &mut part {
                            p.close_xml(&raw, events.span().end, room)?;
                        }
                    }
                    3 => {
                        if let Some(p) = &mut part {
                            p.finish_payload()?;
                        }
                    }
                    2 => {
                        if let Some(p) = part.take() {
                            if p.bytes.len() > PART {
                                return Err(limit());
                            }
                            room = room.checked_sub(p.bytes.len()).ok_or_else(limit)?;
                            let key = normalize(&p.name);
                            if !(p.bytes.is_empty() && p.mime == "application/xml")
                                && !p.name.is_empty()
                                && key != "[content_types].xml"
                                && paths.insert(key)
                            {
                                if sanitize_path(&p.name) != Some(p.name.as_str()) {
                                    return Err(xml("Invalid package path"));
                                }
                                out.add(&p.name, &p.bytes, Compression::Stored).map_err(part_error)?;
                                if !p.mime.is_empty() {
                                    let _ = write!(
                                        types,
                                        r#"<Override PartName="/{}" ContentType="{}"/>"#,
                                        xml_tree::esc_attr(&p.name),
                                        xml_tree::esc_attr(&p.mime)
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
                depth = depth.checked_sub(1).ok_or_else(|| xml("Unexpected end tag"))?;
            }
            _ => {}
        }
    }
    types.push_str("</Types>");
    out.add(TYPES, types.as_bytes(), Compression::Stored).map_err(part_error)?;
    out.finish().map_err(part_error)
}
fn element(bytes: &[u8]) -> Option<&str> {
    let bytes = bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes).trim_ascii();
    let text = std::str::from_utf8(bytes).ok()?;
    let body = if text.starts_with("<?xml ") { text.split_once("?>")?.1.trim_start() } else { text };
    let mut tokens = options().events(body.as_bytes());
    let mut count = 0;
    while let Some(token) = tokens.next().ok()? {
        if matches!(token, Event::Start { .. }) {
            count += 1;
        }
        if count > 8_000_000 {
            return None;
        }
    }
    (count > 0).then_some(body)
}
pub(super) fn pack(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut pkg = Archive::open(bytes, Limits::new(COUNT as u64, TOTAL as u64)).map_err(part_error)?;
    let manifest = pkg.read(TYPES, PART as u64).map_err(part_error)?.ok_or_else(|| DocxError::MissingPart(TYPES.into()))?;
    let types = ContentTypes::parse(&manifest);
    let mut output = format!(r#"{DECL}<?mso-application progid="Word.Document"?><pkg:package xmlns:pkg="{NS}">"#);
    for i in 0..pkg.len() {
        let Some(name) = pkg.entry_name(i).map_err(part_error)? else {
            continue;
        };
        if name == TYPES || name.ends_with('/') {
            continue;
        }
        let mime = types.of(&name).unwrap_or("application/octet-stream");
        let data = pkg.read_index(i, PART as u64).map_err(part_error)?.ok_or_else(|| DocxError::MissingPart(name.clone()))?;
        output.push_str(r#"<pkg:part pkg:name="/"#);
        push_esc_attr(&mut output, &name);
        output.push_str(r#"" pkg:contentType=""#);
        push_esc_attr(&mut output, mime);
        output.push_str("\">");
        if (mime.ends_with("+xml") || mime.ends_with("/xml") || name.ends_with(".rels"))
            && let Some(body) = element(&data)
        {
            if body.len().saturating_add(23) > crate::MAX_XML_FILE.saturating_sub(output.len()) {
                return Err(limit());
            }
            output.push_str("<pkg:xmlData>");
            output.push_str(body);
            output.push_str("</pkg:xmlData>");
        } else {
            if data.len().div_ceil(3) * 4 + 33 > crate::MAX_XML_FILE.saturating_sub(output.len()) {
                return Err(limit());
            }
            output.push_str("<pkg:binaryData>");
            STANDARD.encode_string(&data, &mut output);
            output.push_str("</pkg:binaryData>");
        }
        output.push_str("</pkg:part>");
        if output.len() > crate::MAX_XML_FILE {
            return Err(limit());
        }
    }
    if output.len() > crate::MAX_XML_FILE - "</pkg:package>".len() {
        return Err(limit());
    }
    output.push_str("</pkg:package>");
    Ok(output.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiple_payloads_do_not_concatenate_or_replace_a_part() {
        for second in ["<pkg:binaryData>AQ==</pkg:binaryData>", "<pkg:xmlData><x/></pkg:xmlData>"] {
            let input = format!(r#"<pkg:package xmlns:pkg="{NS}"><pkg:part pkg:name="/a"><pkg:binaryData/>{second}</pkg:part></pkg:package>"#);
            assert!(matches!(unpack(input.as_bytes()), Err(DocxError::Xml(_))));
        }
    }

    #[test]
    fn part_and_payload_names_follow_namespace_scope() {
        let source = format!(
            r#"<z:package xmlns:z="{NS}" xmlns:other="urn:test:other">
<other:part z:name="/ignored"><z:binaryData>AQ==</z:binaryData></other:part>
<part xmlns="{NS}" z:name="/media.bin"><payload:binaryData xmlns:payload="{NS}">Ag==</payload:binaryData></part>
<z:part other:name="/fake" z:name="/kept"><z:binaryData>Aw==</z:binaryData></z:part>
</z:package>"#
        );
        let zip = unpack(source.as_bytes()).unwrap();
        let mut archive = Archive::open(&zip, Limits::new(5, 1000)).unwrap();
        for (name, content) in [("media.bin", Some(vec![2])), ("kept", Some(vec![3])), ("ignored", None), ("fake", None)] {
            assert_eq!(archive.read(name, 100).unwrap(), content);
        }
    }
}
