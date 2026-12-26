//! The small OOXML vocabulary allowed in a complex field's form definition.
use skaf_docs_xml::{Doctype, El, Limits, Node, Options};

const MAX_BYTES: usize = 64 << 10;
const MAX_OPTIONS: usize = 256;

fn accept(node: &El) -> bool {
    if node.name != "w:ffData" || !node.attrs.is_empty() || !structural(node) {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    let mut kind = false;
    for child in node.elements() {
        if !seen.insert(child.name.as_str()) {
            return false;
        }
        let allowed: &[&str] = match child.name.as_str() {
            "w:name" | "w:label" | "w:tabIndex" | "w:enabled" | "w:calcOnExit" | "w:entryMacro" | "w:exitMacro" => &["w:val"],
            "w:helpText" | "w:statusText" => &["w:type", "w:val"],
            "w:checkBox" | "w:ddList" | "w:textInput" => {
                if kind || !definition(child) {
                    return false;
                }
                kind = true;
                continue;
            }
            _ => return false,
        };
        if !leaf(child, allowed) {
            return false;
        }
    }
    true
}

fn structural(node: &El) -> bool {
    node.children.iter().all(|child| match child {
        Node::El(_) => true,
        Node::Text(text) => text.trim().is_empty(),
        _ => false,
    })
}

fn leaf(node: &El, attributes: &[&str]) -> bool {
    node.elements().next().is_none()
        && structural(node)
        && node.attrs.iter().all(|(key, value)| attributes.contains(&key.as_str()) && value.len() <= 4096)
}

fn definition(node: &El) -> bool {
    if !node.attrs.is_empty() || !structural(node) {
        return false;
    }
    let allowed: &[&str] = match node.name.as_str() {
        "w:checkBox" => &["w:size", "w:sizeAuto", "w:default", "w:checked"],
        "w:ddList" => &["w:result", "w:default", "w:listEntry"],
        "w:textInput" => &["w:type", "w:default", "w:maxLength", "w:format"],
        _ => return false,
    };
    let mut entries = 0;
    let mut seen = [false; 4];
    for child in node.elements() {
        let Some(index) = allowed.iter().position(|key| *key == child.name) else { return false };
        if child.name == "w:listEntry" {
            entries += 1;
            if entries > MAX_OPTIONS {
                return false;
            }
        } else if std::mem::replace(&mut seen[index], true) {
            return false;
        }
        if !leaf(child, &["w:val"]) {
            return false;
        }
    }
    true
}

pub(crate) fn instruction(code: &str) -> bool {
    code.split_ascii_whitespace()
        .next()
        .is_some_and(|kind| ["FORMCHECKBOX", "FORMDROPDOWN", "FORMTEXT"].iter().any(|tag| kind.eq_ignore_ascii_case(tag)))
}

pub(crate) fn read(node: &El) -> Option<String> {
    if !accept(node) {
        return None;
    }
    let mut budget = MAX_BYTES;
    for part in std::iter::once(node).chain(node.descendants()) {
        budget = budget.checked_sub(2 * part.name.len() + 5)?;
        for (name, value) in &part.attrs {
            budget = budget.checked_sub(name.len() + value.len() + 4)?;
        }
    }
    let mut clean = node.clone();
    clean.children.retain(|child| matches!(child, Node::El(_)));
    for item in clean.elements_mut() {
        item.children.retain(|child| matches!(child, Node::El(_)));
        for property in item.elements_mut() {
            property.children.clear();
        }
    }
    let markup = clean.to_xml();
    (markup.len() <= MAX_BYTES).then_some(markup)
}

pub(crate) fn write(markup: &str) -> Option<String> {
    let mut opts = Options::default().strict();
    opts.doctype = Doctype::Reject;
    opts.limits = Limits { max_depth: 4, max_input: MAX_BYTES, max_attrs: 2, max_attrs_total: 600, max_elements: 300, max_nodes: 1024 };
    read(&opts.parse(markup.as_bytes()).ok()?)
}
