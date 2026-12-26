//! Select markup-compatibility branches only at structural table boundaries.
//! Drawing choices in paragraph runs are handled by the drawing reader.
use super::{El, Node};
use skaf_docs_xml::Scope;

pub(super) fn requirement(name: &str, attr: &str, value: &str, scope: &Scope<'_>) -> Option<String> {
    if name != "mc:Choice" || attr != "Requires" || value.len() > 1024 {
        return None;
    }
    let mut tokens = String::new();
    for prefix in value.split_ascii_whitespace() {
        let uri = scope.uri(prefix)?;
        let canonical = super::parts::PREFIXES.iter().find(|(_, ns)| *ns == uri).map_or("?", |(prefix, _)| *prefix);
        if !tokens.is_empty() {
            tokens.push(' ')
        }
        tokens.push_str(canonical);
    }
    Some(tokens)
}

fn choose(node: &mut El) -> Option<Vec<Node>> {
    let selected = node.elements_mut().find(|branch| {
        if branch.name == "mc:Fallback" {
            return true;
        }
        branch.name == "mc:Choice"
            && branch.attr("Requires").is_some_and(|s| {
                !s.trim().is_empty() && s.len() <= 1024 && s.split_ascii_whitespace().all(|token| matches!(token, "wps" | "wpg" | "w14" | "w15"))
            })
    })?;
    Some(std::mem::take(&mut selected.children))
}

pub(super) fn expand(node: &mut El, depth: usize) -> Option<()> {
    if !matches!(node.name.as_str(), "w:tbl" | "w:tr" | "w:tc" | "w:sdt" | "w:sdtContent" | "w:customXml") {
        return Some(());
    }
    if depth > 60 {
        return Some(());
    }
    if node.elements().any(|child| child.name == "mc:AlternateContent") {
        let old = std::mem::take(&mut node.children);
        for item in old {
            match item {
                Node::El(mut branch) if branch.name == "mc:AlternateContent" => node.children.extend(choose(&mut branch)?),
                other => node.children.push(other),
            }
        }
    }
    for element in node.elements_mut() {
        expand(element, depth + 1)?;
    }
    Some(())
}
