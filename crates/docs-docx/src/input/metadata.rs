//! Read scalar document properties and Skaf's page-fit history.
use skaf_docs_model::{
    CustomProp, FitState,
    interop::{LEGACY_FIT_KIND, LEGACY_FIT_PART, LEGACY_FIT_ROOT},
};
use skaf_docs_xml::{Canonical, Doctype, El, Node, Options};
use std::{collections::HashSet, fmt::Write};

pub(super) const CUSTOM_PROPERTIES: &str = "docProps/custom.xml";
pub(super) const FIT: &str = "customxml/skafdocsfit.xml";
const CUSTOM_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties";
const VARIANT_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes";
const FORMAT_ID: &str = "{D5CDD505-2E9C-101B-9397-08002B2CF9AE}";
const FIT_NS: &str = "urn:skaf-docs:fit";
pub(super) const MAX_CUSTOM_BYTES: u64 = 4 << 20;
pub(super) const MAX_FIT_BYTES: u64 = 8 << 20;

pub(super) fn is_fit_part(part: &str) -> bool {
    part.eq_ignore_ascii_case(FIT) || part.eq_ignore_ascii_case(LEGACY_FIT_PART)
}

pub(super) fn extended_properties(xml: &[u8]) -> Option<Option<Vec<u8>>> {
    const APP_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";
    let namespaces = [("ep", APP_NS), ("ep", "http://purl.oclc.org/ooxml/officeDocument/extendedProperties"), ("vt", VARIANT_NS)];
    let canonical = Canonical::new(&namespaces);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&canonical).strict() };
    let root = options.parse(xml).ok()?;
    if root.name != "ep:Properties" || !root.attrs.is_empty() {
        return None;
    }
    let mut result = String::new();
    let mut keys = crate::metadata::ExtendedKeys::default();
    for node in root.elements() {
        let Some(name) = node.name.strip_prefix("ep:") else { continue };
        let Some(first) = keys.accept(name) else { continue };
        if !first || !node.attrs.is_empty() || node.elements().next().is_some() {
            return None;
        }
        let value = node.text();
        if value.len() <= 2048 && !value.contains(['\t', '\r', '\n']) {
            writeln!(result, "{name}\t{value}").ok()?;
        }
    }
    Some((!result.is_empty()).then(|| result.into_bytes()))
}

pub(super) fn custom_properties(xml: &[u8]) -> Option<Vec<CustomProp>> {
    let namespaces = [("property", CUSTOM_NS), ("vt", VARIANT_NS)];
    let canonical = Canonical::new(&namespaces);
    let options = Options { doctype: Doctype::Reject, ..Options::canonical(&canonical).strict() };
    let root = options.parse(xml).ok()?;
    if root.name != "property:Properties" || !root.attrs.is_empty() || !whitespace_between_elements(&root) {
        return None;
    }
    let mut properties = Vec::new();
    let mut ids = HashSet::new();
    for node in root.elements() {
        if properties.len() == 4096
            || node.name != "property:property"
            || !whitespace_between_elements(node)
            || node.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "fmtid" | "pid" | "name" | "linkTarget"))
            || !node.attr("fmtid")?.eq_ignore_ascii_case(FORMAT_ID)
        {
            return None;
        }
        let id = node.attr_u32("pid")?;
        let name = node.attr("name")?;
        let link_target = node.attr("linkTarget");
        if id < 2 || !ids.insert(id) || name.is_empty() || name.len() > 1024 || link_target.is_some_and(|target| target.len() > 1024) {
            return None;
        }
        let mut values = node.elements();
        let item = values.next()?;
        if values.next().is_some() {
            return None;
        }
        if item.name == "vt:vector" {
            properties.push(CustomProp {
                name: name.into(),
                kind: "raw".into(),
                value: property_vector(item)?,
                link_target: link_target.map(str::to_owned),
                odf_user_field: false,
            });
            continue;
        }
        if !item.attrs.is_empty() || item.elements().next().is_some() {
            return None;
        }
        let kind = item.name.strip_prefix("vt:")?;
        if !matches!(kind, "lpwstr" | "lpstr" | "bstr" | "filetime" | "bool" | "i4" | "i8" | "r8" | "r4" | "date") {
            return None;
        }
        properties.push(CustomProp {
            name: name.to_owned(),
            kind: kind.to_owned(),
            value: item.text().into_owned(),
            link_target: link_target.map(str::to_owned),
            odf_user_field: false,
        });
    }
    Some(properties)
}

fn whitespace_between_elements(root: &El) -> bool {
    root.children.iter().all(|node| match node {
        Node::Text(value) => value.trim().is_empty(),
        Node::El(_) => true,
        _ => false,
    })
}

pub(super) fn fit_state(part: &str, xml: &[u8]) -> Option<FitState> {
    let options = Options { doctype: Doctype::Reject, ..Options::default().strict() };
    let root = options.parse(xml).ok()?;
    let (tag, kind) = if part.eq_ignore_ascii_case(FIT) {
        if root.attr("xmlns")? != FIT_NS {
            return None;
        }
        ("skafDocsFit", "skaf-docs-fit-v1")
    } else if part.eq_ignore_ascii_case(LEGACY_FIT_PART) {
        (LEGACY_FIT_ROOT, LEGACY_FIT_KIND)
    } else {
        return None;
    };
    if root.name != tag
        || root.attr("kind") != Some(kind)
        || root.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "kind" | "xmlns"))
        || !whitespace_between_elements(&root)
    {
        return None;
    }
    let mut children = root.elements();
    let content = children.next()?;
    if content.name != "fitState" || !content.attrs.is_empty() || content.elements().next().is_some() || children.next().is_some() {
        return None;
    }
    serde_json::from_str(content.text().as_ref()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_unknown_extensions_for_the_full_reader() {
        let custom = format!(
            r#"<Properties xmlns="{CUSTOM_NS}" xmlns:vt="{VARIANT_NS}" xmlns:ext="urn:example:odf">
                <property fmtid="{FORMAT_ID}" pid="2" name="Field" ext:odfUserField="true"><vt:lpwstr>Value</vt:lpwstr></property>
            </Properties>"#
        );
        assert!(custom_properties(custom.as_bytes()).is_none());
        let unknown_variant = custom.replace("<vt:lpwstr>", "<ext:lpwstr>").replace("</vt:lpwstr>", "</ext:lpwstr>");
        assert!(custom_properties(unknown_variant.replace(r#" ext:odfUserField="true""#, "").as_bytes()).is_none());
    }

    #[test]
    fn reads_the_legacy_fit_alias_and_rejects_dtds() {
        let expected = FitState { cum_delta: 2.5, cum_space: 0.91, ..Default::default() };
        let json = skaf_docs_xml::esc(&serde_json::to_string(&expected).unwrap());
        let text = format!(r#"<{LEGACY_FIT_ROOT} kind="{LEGACY_FIT_KIND}"><fitState>{json}</fitState></{LEGACY_FIT_ROOT}>"#);
        assert_eq!(fit_state(LEGACY_FIT_PART, text.as_bytes()), Some(expected));
        assert!(fit_state(FIT, text.as_bytes()).is_none());
        let dtd = format!(r#"<!DOCTYPE {LEGACY_FIT_ROOT}>{text}"#);
        assert!(fit_state(LEGACY_FIT_PART, dtd.as_bytes()).is_none());
    }
}

pub(super) const BIB_ITEM: &str = "customXml/item1.xml";

// A custom XML store may contain bibliographic fields the model doesn't know.
// The direct path is limited to a store we can reproduce byte for byte.
pub(super) fn bibliography(
    pkg: &mut skaf_docs_opc::LazyPackage<'_>,
    doc: &mut skaf_docs_model::Document,
    files: &mut HashSet<String>,
    xml: &[u8],
    decoded: crate::Sources,
) -> Option<()> {
    use skaf_docs_opc::{normalize, rels_path};
    const PROPS: &str = "customXml/itemProps1.xml";
    let relationships = pkg.rels(BIB_ITEM).ok()?;
    doc.sources = decoded.sources;
    doc.settings.bib_style = decoded.style;
    if relationships.list.is_empty() {
        return Some(());
    }
    let [edge] = relationships.list.as_slice() else { return None };
    if edge.external || edge.kind() != "customXmlProps" || !edge.target.eq_ignore_ascii_case(PROPS) || pkg.has(&rels_path(PROPS)) {
        return None;
    }
    let info = pkg.read_limited(PROPS, 16 << 10).ok()??;
    let (rebuilt, metadata) = crate::output::bibliography::serialize(doc)?;
    // Flat OPC stores parts without XML declarations. The remaining bytes must
    // still match what the local writer can regenerate.
    fn body(bytes: &[u8]) -> &[u8] {
        bytes.strip_prefix(skaf_docs_xml::DECL_STANDALONE.as_bytes()).unwrap_or(bytes)
    }
    if body(xml) != body(&rebuilt) || body(&metadata) != body(&info) {
        if body(xml) != body(&rebuilt) {
            if !doc.sources.is_empty() {
                return None;
            }
            if crate::output::bibliography::blank_store(xml, doc.settings.bib_style.as_deref()?)? {doc.passthrough.insert(crate::output::bibliography::APA6.to_owned(),Default::default());}
        }
        let id = crate::output::bibliography::store_id(&info)?;
        doc.passthrough.insert(crate::output::bibliography::STORE_ID.into(), std::sync::Arc::new(id.into_bytes()));
    }
    files.extend([normalize(BIB_ITEM), normalize(PROPS), normalize(&rels_path(BIB_ITEM))]);
    Some(())
}

// Restrict raw custom properties to typed, flat vectors. Rebuild every
// element, including when the source was supplied by an edited JSON model.
pub(crate) fn property_vector(el: &El) -> Option<String> {
    let size = el.attr_u32("size")? as usize;
    let kind = el.attr("baseType")?;
    if el.name != "vt:vector"
        || el.attrs.len() != 2
        || size > 16384
        || !whitespace_between_elements(el)
        || !matches!(kind, "lpwstr" | "lpstr" | "bstr" | "i4" | "i8" | "r4" | "r8" | "bool" | "date" | "filetime")
    {
        return None;
    }
    let tag = format!("vt:{kind}");
    let mut out = skaf_docs_xml::Writer::new();
    out.tag("vt:vector").attr("size", size).attr("baseType", kind).open();
    let mut count = 0;
    for entry in el.elements() {
        if count >= size || entry.name != tag || !entry.attrs.is_empty() || entry.elements().next().is_some() {
            return None;
        }
        count += 1;
        out.tag(&tag).text(&entry.text());
    }
    out.close();
    (count == size).then(|| out.finish())
}
