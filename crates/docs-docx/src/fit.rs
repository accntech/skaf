//! Persist the editor's page-fit history as a custom XML item, independent
//! of user properties. A malformed or unrelated item remains opaque.
use crate::DocxError;
use skaf_docs_model::{
    Document, FitState,
    interop::{CUSTOM_XML_ROOTS, EMBEDDED_PARTS, LEGACY_FIT_KIND, LEGACY_FIT_PART as LEGACY_PART, LEGACY_FIT_ROOT},
};
use std::sync::Arc;

const PART: &str = "customxml/skafdocsfit.xml";
const RELATION: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";

pub(super) fn extract(doc: &mut Document) {
    for (part, tag, id) in [(PART, "skafDocsFit", "skaf-docs-fit-v1"), (LEGACY_PART, LEGACY_FIT_ROOT, LEGACY_FIT_KIND)] {
        let Some((key, data)) = doc.passthrough.iter().find(|(name, _)| name.eq_ignore_ascii_case(part)) else { continue };
        let options = skaf_docs_xml::Options { doctype: skaf_docs_xml::Doctype::Reject, ..Default::default() }.strict();
        let Ok(xml) = options.parse(data) else { continue };
        if xml.local() != tag || xml.attr("kind") != Some(id) {
            continue;
        }
        let Some(json) = xml.child_text("fitState") else { continue };
        let Ok(fit) = serde_json::from_str(json.as_ref()) else { continue };
        let key = key.clone();
        doc.fit_state = Some(fit);
        doc.passthrough.remove(&key);
        return;
    }
}

fn serialize(state: &FitState) -> Result<Vec<u8>, DocxError> {
    let json = serde_json::to_string(state).map_err(|err| DocxError::Xml(err.to_string()))?;
    let mut xml = skaf_docs_xml::Writer::new();
    xml.decl(false);
    xml.tag("skafDocsFit").attr("xmlns", "urn:skaf-docs:fit").attr("kind", "skaf-docs-fit-v1").open();
    xml.leaf("fitState", &[], &json);
    xml.close();
    Ok(xml.into_bytes())
}

pub(super) fn write(package: &mut skaf_docs_opc::PackageOut, links: &mut skaf_docs_opc::RelsOut, state: &FitState) -> Result<(), DocxError> {
    package.xml_part(PART, "application/xml", serialize(state)?);
    links.add(RELATION, &format!("../{PART}"), false);
    Ok(())
}

pub(super) fn attach(package: &mut skaf_docs_reader_model::Document, state: &FitState) -> Result<(), DocxError> {
    let entries = &mut package.passthrough;
    entries.insert(PART.into(), Arc::new(serialize(state)?));
    for (key, line) in [(CUSTOM_XML_ROOTS, format!("D\t{RELATION}\t{PART}\n")), (EMBEDDED_PARTS, format!("P\t{PART}\tapplication/xml\n"))] {
        let current = entries.entry(key.into()).or_default();
        if !current.split(|&ch| ch == b'\n').any(|row| row == line.trim_end().as_bytes()) {
            let list = Arc::make_mut(current);
            if !list.is_empty() && !list.ends_with(b"\n") {
                list.push(b'\n');
            }
            list.extend_from_slice(line.as_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::props::LineSpacing;

    fn state() -> FitState {
        let mut history =
            FitState { cum_space: 0.94, cum_delta: 1., original_font_locations: [("header<&>1".into(), 12.)].into(), ..FitState::default() };
        for size in [12., 15.] {
            history.original_font_sizes.push(size);
            history.reduced_font_sizes.push(size - history.cum_delta);
        }
        for spacing in [1., 1.5] {
            history.original_line_spacings.push(LineSpacing::Multiple(spacing));
            history.reduced_line_spacings.push(LineSpacing::Multiple(spacing * history.cum_space));
        }
        history.original_paragraph_spacings.push(20.);
        history.reduced_paragraph_spacings.push(20. * history.cum_space);
        history
    }
    #[test]
    fn invalid_fit_data_remains_an_opaque_part() {
        for prefix in ["<!DOCTYPE skafDocsFit>", "<broken>"] {
            let mut doc = Document::new();
            let payload = format!(
                "{prefix}<skafDocsFit kind='skaf-docs-fit-v1'><fitState>{}</fitState></skafDocsFit>",
                skaf_docs_xml::esc(&serde_json::to_string(&state()).unwrap())
            );
            doc.passthrough.insert(PART.to_uppercase(), Arc::new(payload.clone().into_bytes()));
            extract(&mut doc);
            assert!(doc.fit_state.is_none());
            assert_eq!(doc.passthrough[&PART.to_uppercase()].as_slice(), payload.as_bytes());
        }
    }

    #[test]
    fn previous_fit_parts_are_read_and_replaced_on_export() {
        let mut shared = crate::to_shared_model(&skaf_docs_model::Document::new()).unwrap();
        let legacy = format!(
            r#"<{LEGACY_FIT_ROOT} kind="{LEGACY_FIT_KIND}"><fitState>{}</fitState></{LEGACY_FIT_ROOT}>"#,
            skaf_docs_xml::esc(&serde_json::to_string(&state()).unwrap())
        );
        shared.passthrough.insert(LEGACY_PART.into(), std::sync::Arc::new(legacy.into_bytes()));
        let doc = crate::from_shared_model(shared).unwrap();
        assert_eq!(doc.fit_state, Some(state()));
        let saved = crate::to_shared_model(&doc).unwrap();
        assert!(saved.passthrough.contains_key(PART));
        assert!(!saved.passthrough.contains_key(LEGACY_PART));
    }

    /// Save and reopen a DOCX package before checking the remaining page adjustment allowance.
    #[test]
    fn repeated_saves_preserve_history_and_respect_its_removal() {
        use skaf_docs_model::Document;
        let mut current = Document::from_text("Order number\nRésumé\n商品名");
        for expected in [Some(state()), None] {
            current.fit_state = expected.clone();
            for pass in 1..=2 {
                current = crate::write(&current).and_then(|data| crate::read(&data)).unwrap();
                assert_eq!(current.fit_state, expected, "cycle {pass}");
                assert_eq!(current.body[1].as_para().unwrap().text, "Résumé");
            }
        }
    }
}
