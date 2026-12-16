use super::build::{Build, CONFLICT, CONTROL, NewNodes, STRUCTURED, TOO_MANY, build_children, escape, fresh_datasets, skipped, xml_name};
use super::import::{ImportNode, serialize_nodes};
use super::values::Want;
use super::write::MAX_PACKET_WRITE;
use super::{DataPath, HashMap, MAX_NODES, XFA_DATA_NS};

/// What a rewrite of the datasets packet does.
#[derive(Clone, Copy)]
pub(super) enum Op<'a> {
    /// Put these values in (adding nodes as needed).
    Values(&'a [Want]),
    /// Take the node at this path out.
    Remove(&'a DataPath),
    /// Make these nodes the whole content of the `xfa:data` element (an import).
    ReplaceData(&'a [ImportNode]),
    /// Make the leaf at this path a picture: base64 text with its content type.
    Picture(&'a DataPath, &'a str, &'a str),
}

/// Where an element's start tag ends (the index of its `>`), skipping quoted attribute values.
pub(super) fn start_tag_end(src: &str, range: &std::ops::Range<usize>) -> Option<usize> {
    let region = src.get(range.clone())?;
    let mut cursor = 0;
    while let Some(pos) = region[cursor..].find(['>', '\'', '"']) {
        cursor += pos;
        let delimiter = region.as_bytes()[cursor];
        if delimiter == b'>' {
            return Some(range.start + cursor);
        }
        cursor += 1;
        cursor += region[cursor..].find(char::from(delimiter))? + 1;
    }
    None
}

/// An element's qualified name as written.
pub(super) fn qname<'s>(src: &'s str, range: &std::ops::Range<usize>) -> Option<&'s str> {
    let start = src.get(range.clone())?.strip_prefix('<')?;
    let (name, _) = start.split_once(|c: char| c == '>' || c == '/' || c.is_whitespace())?;
    (!name.is_empty()).then_some(name)
}

/// One change to the packet text: replace `start..end` with `text`.
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

/// The edit that puts `inner` (markup) at the end of `node`'s content.
fn append_edit(src: &str, node: crate::xml::Node, inner: &str) -> Option<Edit> {
    edit_content(src, node, inner, true)
}

fn replace_edit(src: &str, node: crate::xml::Node, text: &str) -> Option<Edit> {
    edit_content(src, node, text, false)
}

fn edit_content(src: &str, node: crate::xml::Node, text: &str, append: bool) -> Option<Edit> {
    let span = node.range();
    let tag = start_tag_end(src, &span)?;
    if tag + 1 == span.end {
        let prefix = src.get(..tag)?.strip_suffix('/')?;
        let name = qname(src, &span)?;
        return Some(Edit { start: prefix.len(), end: span.end, text: format!(">{text}</{name}>") });
    }
    let inner_start = tag + 1;
    let inner_end = inner_start + src.get(inner_start..span.end)?.rfind("</")?;
    Some(Edit { start: if append { inner_end } else { inner_start }, end: inner_end, text: text.into() })
}

/// What merging the values into a packet's text came to.
enum Merged {
    /// The data already holds every value.
    Unchanged,
    Changed(String),
    /// The text could not be merged into (the reason is in the warnings).
    Failed,
}

/// Where a datasets packet sits: one packet of an array (`Packet`), or inside the whole XDP.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Within {
    Packet,
    Xdp,
}

pub(super) const WRAP_OPEN: &str = "<baya-pdf-wrap xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xmlns:xdp=\"http://ns.adobe.com/xdp/\">";

pub(super) const WRAP_CLOSE: &str = "</baya-pdf-wrap>";

/// Write `wants` into the data of the datasets packet in `text`, changing only what has to
/// change: values go into the data nodes they bind to, missing nodes are added, and everything
/// else (data no field binds to, other namespaces, attributes, comments, layout) stays as
/// written.
/// The prefix bound to the XFA data namespace where `n` is (`None`: unbound or the default
/// namespace, which attributes can't use).
fn xfa_prefix(n: crate::xml::Node) -> Option<String> {
    n.namespaces().find(|ns| ns.uri() == XFA_DATA_NS).and_then(|ns| ns.name()).filter(|p| !p.is_empty()).map(str::to_string)
}

fn merge(text: &str, within: Within, op: Op, warnings: &mut Vec<String>) -> Merged {
    let opts = || crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };
    let wrapped;
    let (source, doc, range) = match crate::xml::Document::parse_with_options(text, opts()) {
        Ok(doc) => (text, doc, 0..text.len()),
        Err(error) => {
            if crate::xml_nesting_depth(text) > crate::MAX_XML_DEPTH {
                warnings.push("The XFA data nests XML elements deeper than the reader accepts; the field values were not written to it".into());
                return Merged::Failed;
            }
            let retry = if within == Within::Packet {
                wrapped = format!("{WRAP_OPEN}{text}{WRAP_CLOSE}");
                crate::xml::Document::parse_with_options(&wrapped, opts())
                    .ok()
                    .map(|doc| (wrapped.as_str(), doc, WRAP_OPEN.len()..WRAP_OPEN.len() + text.len()))
            } else {
                None
            };
            let Some(retry) = retry else {
                warnings.push(format!("The XFA data could not be read ({error}); the field values were not written to it"));
                return Merged::Failed;
            };
            retry
        }
    };
    let mut ds = None;
    for node in doc.descendants().filter(|n| n.tag_name().name() == "datasets") {
        if node.tag_name().namespace() == Some(XFA_DATA_NS) {
            ds = Some(node);
            break;
        }
        ds.get_or_insert(node);
    }
    let data = ds.and_then(|n| n.children().find(|child| child.tag_name().name() == "data"));
    let mut edits = Vec::new();
    match (data, op) {
        (Some(data), Op::Values(values)) => merge_values(source, data, values, &mut edits, warnings),
        (Some(data), Op::ReplaceData(nodes)) => {
            let prefix = xfa_prefix(data);
            let markup = serialize_nodes(nodes, prefix.as_deref().unwrap_or("xfa"));
            let Some(edit) = replace_edit(source, data, &markup) else {
                warnings.push("The XFA data element could not be rewritten; the data was not imported".into());
                return Merged::Failed;
            };
            edits.push(edit);
        }
        (Some(data), Op::Picture(path, mime, bytes)) => {
            let Some(node) = data_target(data, path, true) else { return Merged::Unchanged };
            if node.children().any(|c| c.is_element()) {
                skipped(warnings, STRUCTURED, &super::path::path_som(path));
                return Merged::Failed;
            }
            let span = node.range();
            let name = qname(source, &span).unwrap_or("value");
            let mime = escape(mime).0;
            let attr = match xfa_prefix(node) {
                Some(ns) => format!("{ns}:contentType=\"{mime}\""),
                None => format!("xmlns:xfa=\"{XFA_DATA_NS}\" xfa:contentType=\"{mime}\""),
            };
            edits.push(Edit { start: span.start, end: span.end, text: format!("<{name} {attr}>{bytes}</{name}>") });
        }
        (Some(data), Op::Remove(path)) => {
            if let Some(node) = data_target(data, path, false) {
                let span = node.range();
                let before = &source[..span.start];
                edits.push(Edit { start: before.trim_end().len(), end: span.end, text: String::new() });
            }
        }
        (None, Op::Picture(..) | Op::Remove(_)) => return Merged::Unchanged,
        (None, action) => {
            let (outer, has_datasets) = match ds {
                Some(ds) => (ds, true),
                None if within == Within::Xdp => (doc.root_element(), false),
                None => {
                    warnings.push("The XFA datasets packet holds no datasets element; the field values were not written to it".into());
                    return Merged::Failed;
                }
            };
            let content = match action {
                Op::Values(wants) => build_children(wants, warnings),
                Op::ReplaceData(nodes) => serialize_nodes(nodes, "xfa"),
                _ => return Merged::Unchanged,
            };
            let fragment = if has_datasets {
                let prefix = qname(source, &outer.range()).and_then(|q| q.rsplit_once(':')).map_or("", |(x, _)| x);
                let tag = if prefix.is_empty() { "data".into() } else { format!("{prefix}:data") };
                format!("<{tag}>{content}</{tag}>")
            } else {
                fresh_datasets(&content)
            };
            let Some(edit) = append_edit(source, outer, &fragment) else {
                let subject = if has_datasets { "datasets" } else { "packets" };
                warnings.push(format!("The XFA {subject} could not be extended with data; the field values were not written"));
                return Merged::Failed;
            };
            edits.push(edit);
        }
    }
    if edits.is_empty() {
        return Merged::Unchanged;
    }
    edits.sort_by_key(|e| (e.start, e.end));
    let mut result = String::with_capacity(text.len());
    let mut cursor = range.start;
    let mut last = None;
    for edit in &edits {
        if edit.start < cursor {
            if last != Some(&edit.text) && !warnings.iter().any(|w| w == CONFLICT) {
                warnings.push(CONFLICT.into());
            }
            continue;
        }
        let Some(gap) = source.get(cursor..edit.start).filter(|_| edit.end <= range.end && source.get(edit.start..edit.end).is_some()) else {
            warnings.push("The XFA data could not be updated; the field values were not written to it".into());
            return Merged::Failed;
        };
        result.push_str(gap);
        result.push_str(&edit.text);
        cursor = edit.end;
        last = Some(&edit.text);
    }
    result.push_str(&source[cursor..range.end]);
    Merged::Changed(result)
}

fn data_target<'a>(root: crate::xml::Node<'a>, path: &DataPath, sanitize: bool) -> Option<crate::xml::Node<'a>> {
    path.iter().try_fold(root, |node, (name, index)| {
        let wanted = if sanitize { std::borrow::Cow::Owned(xml_name(name)) } else { std::borrow::Cow::Borrowed(name.as_str()) };
        node.children().filter(|c| c.is_element() && c.tag_name().name() == wanted).nth(*index)
    })
}

/// Whether `node` is a multi-select choice list's data group: element children only, every one
/// a `value` holding text alone; or, with no children, an element marked `xfa:dataNode=
/// "dataGroup"`, as a group with no picks is written (XFA 3.3 p. 150).
fn is_value_group(node: crate::xml::Node) -> bool {
    let mut count = 0;
    for child in node.children() {
        if child.is_element() {
            if child.tag_name().name() != "value" || child.children().any(|v| v.is_element()) {
                return false;
            }
            count += 1;
        } else if child.is_text() && !child.text().is_some_and(|s| s.trim().is_empty()) {
            return false;
        }
    }
    count > 0 || marked_data_group(node)
}

/// Whether `node` carries `xfa:dataNode="dataGroup"`.
fn marked_data_group(node: crate::xml::Node) -> bool {
    node.attribute((XFA_DATA_NS, "dataNode")) == Some("dataGroup")
}

/// The edit that marks the data group `node` as one, so that emptied of its picks it still loads
/// as a group and not as a data value (XFA 3.3 p. 150): `xfa:dataNode="dataGroup"` added to its
/// start tag, with the namespace declared there when the packet has no prefix for it.
fn mark_data_group_edit(src: &str, node: crate::xml::Node) -> Option<Edit> {
    use std::fmt::Write;
    let close = start_tag_end(src, &node.range())?;
    let at = close - usize::from(src[..close].ends_with('/'));
    let mut name = String::new();
    let mut text = String::new();
    let prefix = if let Some(bound) = node.lookup_prefix(XFA_DATA_NS).filter(|p| !p.is_empty()) {
        bound
    } else {
        for suffix in 0..16 {
            name.clear();
            name.push_str("pcxfa");
            if suffix != 0 {
                let _ = write!(name, "{suffix}");
            }
            if node.lookup_namespace_uri(Some(name.as_str())).is_none() {
                break;
            }
            if suffix == 15 {
                return None;
            }
        }
        let _ = write!(text, r#" xmlns:{name}="{XFA_DATA_NS}""#);
        name.as_str()
    };
    let _ = write!(text, r#" {prefix}:dataNode="dataGroup""#);
    Some(Edit { start: at, end: at, text })
}

/// The edits that put `wants` into the `data` element.
fn merge_values(src: &str, data: crate::xml::Node, wants: &[Want], edits: &mut Vec<Edit>, warnings: &mut Vec<String>) {
    type NodeId = crate::xml::NodeId;
    let mut by_parent = HashMap::<NodeId, HashMap<&str, Vec<crate::xml::Node>>>::new();
    let mut new_trees = HashMap::<NodeId, Build>::new();
    let mut budget = NewNodes::new();
    for want in wants {
        let mut node = data;
        let mut missing = None;
        for (depth, (label, nth)) in want.path.iter().enumerate() {
            let children = by_parent.entry(node.id()).or_insert_with(|| {
                let mut by = HashMap::<&str, Vec<_>>::new();
                for child in node.children().filter(crate::xml::Node::is_element) {
                    by.entry(child.tag_name().name()).or_default().push(child);
                }
                by
            });
            let family = children.get(label.as_str()).map(Vec::as_slice).unwrap_or_default();
            if let Some(&child) = family.get(*nth) {
                node = child;
            } else {
                missing = Some((depth, family.len()));
                break;
            }
        }
        if let Some((start, count)) = missing {
            if !want.ensure && want.text.is_empty() {
                continue;
            }
            let mut suffix = want.path[start..].to_vec();
            suffix[0].1 -= count;
            let Some(n) = new_trees.entry(node.id()).or_default().at(&suffix, &mut budget) else {
                skipped(warnings, TOO_MANY, &want.som);
                continue;
            };
            n.text.clone_from(&want.text);
            if want.text.chars().any(super::build::forbidden) {
                skipped(warnings, CONTROL, &want.som);
            }
            continue;
        }
        if want.ensure && want.text.is_empty() {
            continue;
        }
        if is_value_group(node) {
            let picks = || want.text.split('\n').filter(|s| !s.is_empty());
            let held = node
                .children()
                .filter(crate::xml::Node::is_element)
                .map(|v| v.children().filter(|t| t.is_text()).filter_map(|t| t.text()).collect::<String>());
            if held.eq(picks()) {
                continue;
            }
            let mut markup = String::new();
            let mut dropped = false;
            for pick in picks() {
                markup.push_str("<value>");
                dropped |= super::build::escape_into(pick, &mut markup);
                markup.push_str("</value>");
            }
            let annotation = if markup.is_empty() && !marked_data_group(node) {
                let Some(mark) = mark_data_group_edit(src, node) else {
                    skipped(warnings, STRUCTURED, &want.som);
                    continue;
                };
                Some(mark)
            } else {
                None
            };
            if let Some(edit) = replace_edit(src, node, &markup) {
                edits.extend(annotation);
                edits.push(edit);
            } else {
                skipped(warnings, STRUCTURED, &want.som);
            }
            if dropped {
                skipped(warnings, CONTROL, &want.som);
            }
        } else if node.children().any(|c| c.is_element()) {
            let text = node.descendants().filter(|t| t.is_text()).filter_map(|t| t.text()).collect::<String>();
            if text.trim() != want.text {
                skipped(warnings, STRUCTURED, &want.som);
            }
        } else {
            let held = node.children().filter(|t| t.is_text()).filter_map(|t| t.text()).flat_map(str::bytes);
            if held.eq(want.text.bytes()) {
                continue;
            }
            let (encoded, dropped) = escape(&want.text);
            if let Some(edit) = replace_edit(src, node, &encoded) {
                edits.push(edit);
            } else {
                skipped(warnings, STRUCTURED, &want.som);
            }
            if dropped {
                skipped(warnings, CONTROL, &want.som);
            }
        }
    }
    for (id, tree) in new_trees {
        let Some(parent) = data.document().get_node(id) else { continue };
        let mut markup = String::new();
        tree.write_children(&mut markup);
        if let Some(edit) = append_edit(src, parent, &markup) {
            edits.push(edit);
        } else {
            warnings.push("Some XFA data nodes could not be added; their field values were not written".into());
        }
    }
}

/// Merge `ops` into `text` in order. `None`: nothing changed (or nothing could be merged).
pub(super) fn merge_all(text: &str, within: Within, ops: &[Op], warnings: &mut Vec<String>) -> Option<String> {
    ops.iter().fold(None, |prior, op| match merge(prior.as_deref().unwrap_or(text), within, *op, warnings) {
        Merged::Changed(updated) => Some(updated),
        _ => prior,
    })
}

/// Is `text` a packet the reader will take back (well-formed, within size)? A rewrite that
/// isn't is not written: better the old data than an unreadable packet.
pub(super) fn readable(text: &str, within: Within, warnings: &mut Vec<String>) -> bool {
    use crate::xml::{Document, ParsingOptions};
    let valid = |src: &str| Document::parse_with_options(src, ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES }).is_ok();
    if text.len() <= MAX_PACKET_WRITE {
        if valid(text) {
            return true;
        }
        if within == Within::Packet {
            let packet = [WRAP_OPEN, text, WRAP_CLOSE].concat();
            if valid(&packet) {
                return true;
            }
        }
        warnings.push("The XFA data would not be well-formed XML after this change; it was not written".into());
    } else {
        warnings.push(format!("The XFA data would be larger than {} MB; it was not written", MAX_PACKET_WRITE >> 20));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_splices_keep_utf8_markup_and_untouched_data() {
        let source = "<xfa:datasets><xfa:data><a>short</a><!-- 毎日 --><b>longer</b><keep attr=\"é\"/></xfa:data></xfa:datasets>";
        let wants = [("b", "短"), ("a", "A longer value"), ("c", "new")].map(|(name, text)| Want {
            som: name.into(),
            path: vec![(name.into(), 0)],
            text: text.into(),
            ensure: false,
        });
        let mut warnings = Vec::new();
        let actual = merge_all(source, Within::Packet, &[Op::Values(&wants)], &mut warnings).unwrap();
        assert_eq!(
            actual,
            "<xfa:datasets><xfa:data><a>A longer value</a><!-- 毎日 --><b>短</b><keep attr=\"é\"/><c>new</c></xfa:data></xfa:datasets>"
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}
