//! Legacy Word Smart Tags annotate content with named properties.
use skaf_docs_model::props::{SmartTag, SmartTagProperty};
use skaf_docs_xml::{El, Writer};
use std::sync::Arc;

pub(crate) const MAX_DEPTH: usize = 8;
pub(crate) const MAX_TYPES: usize = 256;
const MAX_PROPERTIES: usize = 32;
const MAX_NAME: usize = 512;
const MAX_NAMESPACE: usize = 2048;
const MAX_VALUE: usize = 4096;

/// Preserve the declared tag name without registering handlers or fetching a URL.
pub(crate) fn declaration(node: &El) -> bool {
    node.elements().next().is_none()
        && node.attrs.iter().all(|(key, _)| matches!(key.as_str(), "w:name" | "w:namespaceuri"))
        && node.attr("w:namespaceuri").is_some_and(|uri| !uri.is_empty())
        && node.attr("w:name").is_some_and(|name| valid_identifier(name, node.attr("w:namespaceuri")))
}

pub(crate) fn read(node: &El) -> Option<SmartTag> {
    if node.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "w:uri" | "w:element")) {
        return None;
    }
    let mut properties = Vec::new();
    if let Some(list) = node.elements().next().filter(|child| child.is("w:smartTagPr")) {
        if !list.attrs.is_empty() {
            return None;
        }
        for item in list.elements() {
            if properties.len() == MAX_PROPERTIES
                || !item.is("w:attr")
                || item.elements().next().is_some()
                || item.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "w:uri" | "w:name" | "w:val"))
            {
                return None;
            }
            let name = item.attr("w:name")?;
            let namespace = item.attr("w:uri");
            let value = item.attr("w:val")?;
            if !valid_identifier(name, namespace) || value.len() > MAX_VALUE {
                return None;
            }
            properties.push(SmartTagProperty { namespace: namespace.map(str::to_owned), name: name.into(), value: value.into() });
        }
    }
    let name = node.attr("w:element")?;
    let namespace = node.attr("w:uri");
    valid_identifier(name, namespace).then(|| SmartTag { namespace: namespace.map(str::to_owned), name: name.into(), properties })
}

fn valid_identifier(name: &str, namespace: Option<&str>) -> bool {
    !name.trim().is_empty() && name.len() <= MAX_NAME && namespace.is_none_or(|uri| uri.len() <= MAX_NAMESPACE)
}

pub(crate) fn transition<'a>(xml: &mut Writer, current: &mut &'a [Arc<SmartTag>], next: &'a [Arc<SmartTag>]) -> Option<()> {
    if next.len() > MAX_DEPTH {
        return None;
    }
    let shared = current.iter().zip(next).take_while(|(left, right)| Arc::ptr_eq(left, right) || left == right).count();
    for _ in shared..current.len() {
        xml.close();
    }
    for tag in &next[shared..] {
        if !valid_identifier(&tag.name, tag.namespace.as_deref()) || tag.properties.len() > MAX_PROPERTIES {
            return None;
        }
        xml.tag("w:smartTag").attr("w:element", &tag.name).attr_opt("w:uri", tag.namespace.as_deref()).open();
        if !tag.properties.is_empty() {
            xml.open("w:smartTagPr", &[]);
            for property in &tag.properties {
                if !valid_identifier(&property.name, property.namespace.as_deref()) || property.value.len() > MAX_VALUE {
                    return None;
                }
                xml.tag("w:attr")
                    .attr("w:name", &property.name)
                    .attr("w:val", &property.value)
                    .attr_opt("w:uri", property.namespace.as_deref())
                    .empty();
            }
            xml.close();
        }
    }
    *current = next;
    Some(())
}
