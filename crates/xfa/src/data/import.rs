use super::build::{escape, fresh_datasets, xml_name};
use super::merge::{Op, WRAP_CLOSE, WRAP_OPEN};
use super::values::Want;
use super::write::{DatasetsWrite, rewrite};
use super::{DataPath, Document, MAX_DEPTH, MAX_NODES, ObjRef, Object, XFA_DATA_NS, XfaError};

/// Data read from a file, held as a tree so it can be written into any packet with the
/// prefix that packet uses, never as the file's own markup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportNode {
    pub name: String,
    /// The element's namespace (`None`: none).
    pub ns: Option<String>,
    /// `(namespace, name, value)`.
    pub attrs: Vec<(Option<String>, String, String)>,
    pub text: String,
    pub children: Vec<ImportNode>,
}

/// Deepest data an import keeps.
const MAX_IMPORT_DEPTH: usize = MAX_DEPTH;

/// Most bytes of names, namespaces, attributes and text an import copies out of its file: a
/// namespace declared once is copied into every element and attribute that inherits it.
pub(crate) const MAX_IMPORT_BYTES: usize = 4 * MAX_IMPORT;

/// What an import may still copy: nodes and bytes.
struct ImportBudget {
    nodes: usize,
    bytes: usize,
}

impl ImportBudget {
    fn new() -> ImportBudget {
        ImportBudget { nodes: MAX_NODES as usize, bytes: MAX_IMPORT_BYTES }
    }

    fn take_bytes(&mut self, n: usize) -> Result<(), XfaError> {
        if n <= self.bytes {
            self.bytes -= n;
            return Ok(());
        }
        Err(XfaError::TooLarge(format!("the data file expands to more than {} MB", MAX_IMPORT_BYTES >> 20)))
    }
}

/// `n` as an [`ImportNode`], counting nodes and copied bytes against `budget`; `TooLarge` past
/// the depth or either budget.
fn import_node(n: crate::xml::Node, depth: usize, budget: &mut ImportBudget) -> Result<ImportNode, XfaError> {
    if depth > MAX_IMPORT_DEPTH {
        return Err(XfaError::TooLarge(format!("the data file nests more than {MAX_IMPORT_DEPTH} levels deep")));
    }
    budget.nodes = budget.nodes.checked_sub(1).ok_or_else(|| XfaError::TooLarge("the data file holds too many nodes".into()))?;
    let mut copy = |s: &str| -> Result<String, XfaError> {
        budget.take_bytes(s.len())?;
        Ok(s.to_string())
    };
    let mut output =
        ImportNode { name: copy(n.tag_name().name())?, ns: n.tag_name().namespace().map(&mut copy).transpose()?, ..ImportNode::default() };
    for attr in n.attributes() {
        if attr.name() == "xmlns" || attr.namespace() == Some("http://www.w3.org/2000/xmlns/") {
            continue;
        }
        output.attrs.push((attr.namespace().map(&mut copy).transpose()?, copy(attr.name())?, copy(attr.value())?));
    }
    for child in n.children() {
        if child.is_element() {
            output.children.push(import_node(child, depth + 1, budget)?);
        } else if let Some(text) = child.text() {
            budget.take_bytes(text.len())?;
            output.text.push_str(text);
        }
    }
    if !output.children.is_empty() && output.text.trim().is_empty() {
        output.text = String::new();
    }
    Ok(output)
}

/// `nodes` as markup for a packet whose XFA data namespace prefix is `xfa` (declared where
/// they go); other namespaces are declared on the elements and attributes that use them.
pub(super) fn serialize_nodes(nodes: &[ImportNode], xfa: &str) -> String {
    let mut out = String::new();
    for n in nodes {
        serialize_node(n, xfa, &mut out, 0);
    }
    out
}

fn serialize_node(n: &ImportNode, xfa: &str, out: &mut String, depth: usize) {
    use std::fmt::Write;
    const XML: &str = "http://www.w3.org/XML/1998/namespace";
    if depth > MAX_IMPORT_DEPTH {
        return;
    }
    let extra = |uri: &str| uri != XML && uri != XFA_DATA_NS;
    let mut prefixes = std::collections::HashMap::<&str, usize>::new();
    let mut ordered = Vec::new();
    for uri in
        n.ns.as_deref().into_iter().chain(n.attrs.iter().take(256).filter_map(|(namespace, ..)| namespace.as_deref())).filter(|&uri| extra(uri))
    {
        if let std::collections::hash_map::Entry::Vacant(slot) = prefixes.entry(uri) {
            slot.insert(ordered.len());
            ordered.push(uri);
        }
    }
    let qualified = |ns: Option<&str>, name: &str, out: &mut String| {
        match ns {
            Some(XML) => out.push_str("xml:"),
            Some(XFA_DATA_NS) => {
                out.push_str(xfa);
                out.push(':');
            }
            Some(uri) => {
                if let Some(index) = prefixes.get(uri) {
                    let _ = write!(out, "n{index}:");
                }
            }
            None => {}
        }
        out.push_str(&xml_name(name));
    };
    out.push('<');
    let start = out.len();
    qualified(n.ns.as_deref(), &n.name, out);
    let end = out.len();
    for (i, uri) in ordered.into_iter().enumerate() {
        let _ = write!(out, " xmlns:n{i}=\"");
        super::build::escape_into(uri, out);
        out.push('"');
    }
    for (ns, name, text) in n.attrs.iter().take(256) {
        out.push(' ');
        qualified(ns.as_deref(), name, out);
        out.push_str("=\"");
        super::build::escape_into(text, out);
        out.push('"');
    }
    if n.text.is_empty() && n.children.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    super::build::escape_into(&n.text, out);
    for node in &n.children {
        serialize_node(node, xfa, out, depth + 1);
    }
    out.push_str("</");
    out.extend_from_within(start..end);
    out.push('>');
}

/// Largest picture written into the data (its bytes, before base64): with the 64 MB cap on
/// all packets together, several pictures still fit.
const MAX_DATA_IMAGE: usize = 8 << 20;

/// Longest data file imported.
const MAX_IMPORT: usize = 16 << 20;

/// Put a picture into the data node at `path` as Designer saves one a user chose: base64, with
/// its content type (`image/png`, …) as `xfa:contentType` (in the packet's own prefix). The
/// node is made when missing; a data group is refused rather than wiped. `reuse`: the stream
/// this edit already wrote.
pub fn write_data_image(
    doc: &mut Document,
    path: &DataPath,
    content_type: &str,
    bytes: &[u8],
    reuse: Option<ObjRef>,
) -> Result<DatasetsWrite, XfaError> {
    use base64::Engine;
    if path.is_empty() {
        return Err(XfaError::Malformed("a picture needs a data path".into()));
    }
    if bytes.len() > MAX_DATA_IMAGE {
        return Err(XfaError::TooLarge(format!("the picture is larger than {} MB", MAX_DATA_IMAGE >> 20)));
    }
    let mime = content_type
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'+'))
        .take(64)
        .map(char::from)
        .collect::<String>();
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let target = Want { som: String::new(), path: path.to_vec(), text: String::new(), ensure: true };
    let ops = [Op::Values(std::slice::from_ref(&target)), Op::Picture(path, &mime, &encoded)];
    rewrite(doc, &ops, reuse)
}

/// What an import of a data file did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataImport {
    /// Element nodes the new data holds.
    pub nodes: usize,
    pub warnings: Vec<String>,
    /// The datasets stream written.
    pub stream: Option<ObjRef>,
}

/// The data a file holds, as the children of `xfa:data`: an XDP or datasets document (Export
/// Data's output, Designer's), a bare data element, or a data document whose root is the
/// form's root data node (named `expect_root`, when the caller knows it). Anything else is
/// refused: a form's data is never replaced by what is not its data.
pub fn parse_data_file(text: &str, expect_root: Option<&str>) -> Result<Vec<ImportNode>, XfaError> {
    read_import(text, expect_root, &mut ImportBudget::new())
}

fn read_import(text: &str, expect_root: Option<&str>, budget: &mut ImportBudget) -> Result<Vec<ImportNode>, XfaError> {
    if text.len() > MAX_IMPORT {
        return Err(XfaError::TooLarge(format!("the data file is larger than {} MB", MAX_IMPORT >> 20)));
    }
    let xml = text.trim_start_matches('\u{feff}');
    if crate::xml_nesting_depth(xml) > MAX_IMPORT_DEPTH {
        return Err(XfaError::TooLarge(format!("the data file nests more than {MAX_IMPORT_DEPTH} levels deep")));
    }
    let options = crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };
    let document = crate::xml::Document::parse_with_options(xml, options).map_err(|reason| match reason.as_str() {
        "namespace retention budget exceeded" => XfaError::TooLarge(format!("the data file exceeds the XML namespace retention budget: {reason}")),
        _ => XfaError::Malformed(format!("the data file is not XML: {reason}")),
    })?;
    fn named(node: crate::xml::Node, key: &str) -> bool {
        node.is_element() && node.tag_name().name() == key && node.tag_name().namespace().is_none_or(|uri| uri == XFA_DATA_NS)
    }
    let root = document.root_element();
    let name = root.tag_name().name();
    let dataset = if name == "xdp" {
        Some(root.children().find(|n| named(*n, "datasets")).ok_or_else(|| XfaError::Malformed("the XDP holds no datasets".into()))?)
    } else {
        named(root, "datasets").then_some(root)
    };
    let container = match dataset {
        Some(packet) => {
            Some(packet.children().find(|n| named(*n, "data")).ok_or_else(|| XfaError::Malformed("the datasets hold no data element".into()))?)
        }
        None => named(root, "data").then_some(root),
    };
    if let Some(container) = container {
        return container.children().filter(|n| n.is_element()).map(|node| import_node(node, 1, budget)).collect();
    }
    if root.tag_name().namespace().is_some() {
        return Err(XfaError::Malformed(format!("<{name}> is not XFA form data")));
    }
    if let Some(expected) = expect_root.filter(|&expected| expected != name) {
        return Err(XfaError::Malformed(format!("the data file's root is <{name}>; this form's data root is <{expected}>")));
    }
    Ok(vec![import_node(root, 0, budget)?])
}

/// Replace the form's data with what the file `text` holds (see [`parse_data_file`]), keeping
/// the rest of the datasets (data descriptions, say). `reuse`: the stream this edit already
/// wrote.
pub fn import_data(doc: &mut Document, text: &str, expect_root: Option<&str>, reuse: Option<ObjRef>) -> Result<DataImport, XfaError> {
    let mut remaining = ImportBudget::new();
    let nodes = read_import(text, expect_root, &mut remaining)?;
    let report = rewrite(doc, &[Op::ReplaceData(&nodes)], reuse)?;
    if report.written {
        Ok(DataImport { nodes: MAX_NODES as usize - remaining.nodes, warnings: report.warnings, stream: report.stream })
    } else {
        Err(XfaError::Malformed(report.warnings.into_iter().next().unwrap_or_else(|| "the data could not be written".into())))
    }
}

/// The datasets packet's text: from the XFA array's `datasets` item, or the whole XDP.
pub(super) fn datasets_packet(doc: &Document) -> Result<Option<String>, XfaError> {
    let Some(catalog) = doc.root().map(|id| doc.get(id)) else { return Ok(None) };
    let Some(acro) = catalog.as_dict().and_then(|d| d.get(b"AcroForm")).map(|obj| doc.resolve(obj)) else { return Ok(None) };
    let Some(entry) = acro.as_dict().and_then(|d| d.get(b"XFA")).map(|obj| doc.resolve(obj)) else { return Ok(None) };
    let source = match entry.as_ref() {
        Object::Array(entries) => {
            let Some(stream) = entries
                .as_chunks::<2>()
                .0
                .iter()
                .find_map(|[key, stream]| key.as_string().filter(|name| name.to_text() == "datasets").map(|_| doc.resolve(stream)))
            else {
                return Ok(None);
            };
            stream
        }
        _ => entry,
    };
    let Object::Stream(stream) = source.as_ref() else { return Ok(None) };
    Ok(crate::packets::decode(&stream.decoded_within(crate::packets::MAX_XDP)?).map(|(text, _)| text))
}

/// The data to export, as Acrobat's Export Data writes it: `xdp` false gives an XML document
/// holding the data alone (the form's root data node at the root, or the data element when
/// there are several); true gives an XDP holding the whole datasets and a reference to the
/// PDF, named `pdf_name`. A document whose packets can't be read is an error, not empty data.
pub fn export_data(doc: &Document, xdp: bool, pdf_name: &str) -> Result<String, XfaError> {
    crate::read_packets(doc)?.ok_or(XfaError::NotXfa)?;
    let packet = datasets_packet(doc)?;
    let (datasets, plain) = packet
        .as_deref()
        .map(datasets_markup)
        .transpose()
        .map_err(|()| XfaError::Malformed("the XFA data could not be read".into()))?
        .flatten()
        .unwrap_or_else(|| (fresh_datasets(""), String::new()));
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    if xdp {
        out.push_str("<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\n");
        out.push_str(&datasets);
        out.push_str("\n<pdf href=\"");
        super::build::escape_into(pdf_name, &mut out);
        out.push_str("\" xmlns=\"http://ns.adobe.com/xdp/pdf/\"/>\n</xdp:xdp>\n");
    } else {
        out.push_str(if plain.is_empty() { &datasets } else { &plain });
        out.push('\n');
    }
    Ok(out)
}

/// The `xfa:datasets` element of `text` as written, and the data alone (its one child, or the
/// data element), each with the namespaces it uses declared on it. `Ok(None)`: no datasets
/// element; `Err`: the text can't be read.
fn datasets_markup(text: &str) -> Result<Option<(String, String)>, ()> {
    let parse =
        |input: &str| crate::xml::Document::parse_with_options(input, crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES });
    let wrapped;
    let (src, doc) = match parse(text) {
        Ok(doc) => (text, doc),
        Err(_) => {
            wrapped = format!("{WRAP_OPEN}{text}{WRAP_CLOSE}");
            (wrapped.as_str(), parse(&wrapped).map_err(|_| ())?)
        }
    };
    let Some(packet) = doc.descendants().find(|n| n.tag_name().name() == "datasets") else { return Ok(None) };
    let data = packet.children().find(|n| n.tag_name().name() == "data");
    let extract = |n| element_markup(src, n).ok_or(());
    let content = data
        .map(|data| {
            let mut roots = data.children().filter(crate::xml::Node::is_element);
            match (roots.next(), roots.next()) {
                (Some(one), None) => extract(one),
                _ => extract(data),
            }
        })
        .transpose()?
        .unwrap_or_default();
    Ok(Some((extract(packet)?, content)))
}

fn element_markup(src: &str, node: crate::xml::Node) -> Option<String> {
    use quick_xml::{Reader, events::Event};
    let xml = src.get(node.range())?;
    let mut reader = Reader::from_str(xml);
    let tag = match reader.read_event().ok()? {
        Event::Start(tag) | Event::Empty(tag) => tag,
        _ => return None,
    };
    let mut declarations = std::collections::HashSet::new();
    for attr in tag.attributes() {
        let key = attr.ok()?.key.0;
        if key == b"xmlns" {
            declarations.insert(None);
        } else if let Some(prefix) = key.strip_prefix(b"xmlns:") {
            declarations.insert(Some(std::str::from_utf8(prefix).ok()?));
        }
    }
    let (name, tail) = xml.split_at_checked(1 + tag.name().0.len())?;
    let mut result = String::with_capacity(xml.len());
    result.push_str(name);
    for ns in node.namespaces().filter(|ns| !declarations.contains(&ns.name())) {
        result.push_str(" xmlns");
        if let Some(p) = ns.name() {
            result.push(':');
            result.push_str(p);
        }
        result.push_str("=\"");
        result.push_str(&escape(ns.uri()).0);
        result.push('"');
    }
    result.push_str(tail);
    Some(result)
}
