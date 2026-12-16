use super::{DataNode, DataPath, Field, MAX_DEPTH, MAX_NODES, Node, SomIndices, Template, XFA_DATA_NS};
use std::fmt::Write;

fn to_node(element: crate::xml::Node, depth: usize) -> DataNode {
    let mut node = DataNode {
        name: element.tag_name().name().to_owned(),
        group: element.attribute((XFA_DATA_NS, "dataNode")) == Some("dataGroup"),
        ..Default::default()
    };
    for child in element.children() {
        if child.is_element() && depth < MAX_DEPTH {
            node.children.push(to_node(child, depth + 1));
            node.text.clear();
        } else if child.is_text() && node.children.is_empty() {
            node.text.push_str(child.text().unwrap_or_default());
        }
    }
    node
}

fn dataset(text: &str, prefer_namespace: bool) -> Option<DataNode> {
    let doc = crate::xml::Document::parse_with_options(text, crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES }).ok()?;
    dataset_from_xml(&doc, prefer_namespace)
}

// A combined template and datasets packet shares one XML arena. Preserve the
// lower dataset limit even when the template reader accepted a larger tree.
pub(crate) fn dataset_from_xml(doc: &crate::xml::Document, prefer_namespace: bool) -> Option<DataNode> {
    if doc.node_count() > MAX_NODES as usize {
        return None;
    }
    let mut selected = None;
    for node in doc.descendants().filter(|n| n.tag_name().name() == "datasets") {
        if !prefer_namespace || node.tag_name().namespace() == Some(XFA_DATA_NS) {
            selected = Some(node);
            break;
        }
        selected.get_or_insert(node);
    }
    let data = selected?.children().find(|n| n.tag_name().name() == "data")?;
    Some(to_node(data, 0))
}

pub fn parse_datasets(xdp: &str) -> Option<DataNode> {
    dataset(xdp, false)
}

pub(super) fn parse_datasets_packet(text: &str) -> Option<DataNode> {
    dataset(text, true).or_else(|| {
        let capacity = text.len().checked_add(super::merge::WRAP_OPEN.len() + super::merge::WRAP_CLOSE.len())?;
        if capacity > crate::packets::MAX_TEMPLATE_TEXT {
            return None;
        }
        let mut wrapped = String::with_capacity(capacity);
        wrapped.push_str(super::merge::WRAP_OPEN);
        wrapped.push_str(text);
        wrapped.push_str(super::merge::WRAP_CLOSE);
        dataset(&wrapped, true)
    })
}

pub fn som_to_path(som: &str) -> DataPath {
    let mut path = DataPath::new();
    for segment in som.split('.').map(str::trim) {
        if matches!(segment.as_bytes().first(), None | Some(b'#' | b'$')) {
            continue;
        }
        let (name, index) = segment
            .split_once('[')
            .map_or((segment, 0), |(name, digits)| (name, digits.trim_end_matches(']').parse::<usize>().unwrap_or_default().min(100_000)));
        path.push((name.into(), index));
    }
    path
}

fn children(node: &Node) -> Option<&[Node]> {
    match node {
        Node::Subform(sf) => Some(&sf.children),
        Node::Area(area) => Some(&area.children),
        _ => None,
    }
}

pub fn data_path(tpl: &Template, som: &str) -> DataPath {
    let mut path = som_to_path(som);
    let Some((root, _)) = path.first() else { return path };
    if tpl.root.common.name.as_ref() != Some(root) {
        if let Some(i) = page_area_index(tpl, &path) {
            path[0].1 = i;
        }
        return path;
    }
    let mut level = Some(tpl.root.children.as_slice());
    let mut is_root = true;
    path.retain(|(name, _)| {
        if std::mem::take(&mut is_root) {
            return true;
        }
        let matched = level.and_then(|nodes| named_at(nodes, name, 0, 0));
        level = matched.and_then(children);
        !matches!(matched, Some(Node::Area(_)))
    });
    path
}

fn page_area_index(tpl: &Template, segments: &[(String, usize)]) -> Option<usize> {
    let ((page, index), rest) = segments.split_first()?;
    let area = tpl.root.page_set.as_ref()?.areas.iter().find(|area| area.name.as_ref() == Some(page))?;
    let target = descend(&area.items, rest);
    match target {
        Some(Node::Field(field)) if field.data_shared => Some(0),
        Some(_) => Some(*index),
        None if rest.is_empty() => Some(*index),
        None => None,
    }
}

fn named_at<'a>(nodes: &'a [Node], name: &str, index: usize, depth: usize) -> Option<&'a Node> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut repeated = None;
    for (i, node) in nodes.iter().filter(|n| n.common().name.as_deref() == Some(name)).enumerate() {
        if i == index {
            return Some(node);
        }
        if matches!(node, Node::Subform(sf) if sf.occur.max != Some(1)) {
            repeated = Some(node);
        }
    }
    repeated.or_else(|| {
        nodes.iter().filter(|n| n.common().name.is_none()).filter_map(children).find_map(|nested| named_at(nested, name, index, depth + 1))
    })
}

fn descend<'a>(mut level: &'a [Node], path: &[(String, usize)]) -> Option<&'a Node> {
    let mut target = None;
    for (name, index) in path {
        let node = named_at(level, name, *index, 0)?;
        target = Some(node);
        level = children(node).unwrap_or_default();
    }
    target
}

pub(crate) fn template_field<'a>(tpl: &'a Template, som: &str) -> Option<&'a Field> {
    let Node::Field(field) = template_object(tpl, som)? else { return None };
    Some(field)
}

pub(crate) fn template_object<'a>(tpl: &'a Template, som: &str) -> Option<&'a Node> {
    let path = som_to_path(som);
    let ((root, _), steps) = path.split_first()?;
    if tpl.root.common.name.as_ref() != Some(root) {
        return None;
    }
    descend(&tpl.root.children, steps)
}

/// Every field with an `id`, with the SOM path the layout gives it: the root subform's
/// fields under the root, a page area's under the area (as master pages lay them out), each
/// named object adding its name and its number among its siblings (repeating subforms as their
/// first instance). Bounded by [`MAX_DEPTH`].
pub(crate) fn fields_with_ids(tpl: &Template) -> Vec<(&str, String, &Field)> {
    use std::fmt::Write;
    type Indexed<'a> = (&'a str, String, &'a Field);
    fn subform<'a>(sf: &'a crate::model::Subform, prefix: &mut String, depth: usize, out: &mut Vec<Indexed<'a>>) {
        visit(&sf.children, prefix, depth, out);
        if let Some(set) = &sf.page_set {
            for area in &set.areas {
                let mut base = crate::script::child_som("", area.name.as_deref(), 0);
                visit(&area.items, &mut base, depth, out);
            }
        }
    }
    fn visit<'a>(nodes: &'a [Node], prefix: &mut String, depth: usize, out: &mut Vec<Indexed<'a>>) {
        if depth > MAX_DEPTH {
            return;
        }
        let siblings = SomIndices::of(nodes);
        for (i, node) in nodes.iter().enumerate() {
            if matches!(node, Node::Draw(_) | Node::ExclGroup(_)) {
                continue;
            }
            let saved = prefix.len();
            if let Some(name) = node.common().name.as_deref() {
                if saved != 0 {
                    prefix.push('.');
                }
                let _ = write!(prefix, "{name}[{}]", siblings.at(i));
            }
            match node {
                Node::Subform(sf) => subform(sf, prefix, depth + 1, out),
                Node::Area(area) => visit(&area.children, prefix, depth + 1, out),
                Node::Field(f) => {
                    if let Some(id) = f.common.id.as_deref() {
                        out.push((id, prefix.clone(), f));
                    }
                }
                _ => {}
            }
            prefix.truncate(saved);
        }
    }
    let mut result = Vec::new();
    let mut prefix = crate::script::child_som("", tpl.root.common.name.as_deref(), 0);
    subform(&tpl.root, &mut prefix, 1, &mut result);
    result
}

pub(super) fn path_som(path: &DataPath) -> String {
    let mut som = String::new();
    for (name, index) in path {
        if !som.is_empty() {
            som.push('.');
        }
        let _ = write!(som, "{name}[{index}]");
    }
    som
}
