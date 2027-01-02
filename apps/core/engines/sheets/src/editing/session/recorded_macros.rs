//! Store Skaf's native worksheet macro definitions in a versioned workbook extension.

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{Error, WorkbookSession};
use crate::editing::{PACKAGE_LIMITS, qualified};

const EXTENSION: &str = "urn:skaf:worksheet-macros";
const VERSION: &str = "1";
pub const MAX_RECORDED_MACRO_BYTES: usize = 2 << 20;

impl WorkbookSession {
    /// Read the native recorder payload. This does not inspect VBA project parts.
    pub fn recorded_macro_storage(&self) -> Result<Option<String>, Error> {
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let part = &self.model.parts.main;
        let root = crate::editing::trees(&mut package, part)?.0;
        read_payload(&root)
    }

    /// Save a bounded native recorder payload in the workbook metadata.
    pub fn set_recorded_macro_storage(&mut self, payload: &str) -> Result<bool, Error> {
        if !self.can_edit_sheet_structure() {
            return Err(Error::Edit(
                "Unprotect the workbook structure before saving macros.",
            ));
        }
        if payload.len() > MAX_RECORDED_MACRO_BYTES || !payload.chars().all(xml_tree::is_xml_char) {
            return Err(Error::Edit("The workbook macro storage exceeds its limit."));
        }
        self.edit_workbook_metadata(|root| {
            if read_payload(root)?.as_deref() == Some(payload) {
                return Ok(false);
            }
            if root.child(Local("extLst")).is_none() {
                root.push(El::new(qualified(root, "extLst")));
            }
            let list = root.child_mut(Local("extLst")).unwrap();
            list.children.retain(|node| !matches!(node, Node::El(ext) if ext.is(Local("ext")) && ext.attr("uri") == Some(EXTENSION)));
            list.push(El::new(qualified(list, "ext")).with_attr("uri", EXTENSION)
                .with_child(El::new("skaf:recordedMacros").with_attr("xmlns:skaf", EXTENSION)
                    .with_attr("version", VERSION).with_text(payload)));
            Ok(true)
        })
    }
}

fn read_payload(root: &El) -> Result<Option<String>, Error> {
    let mut extensions = root
        .child(Local("extLst"))
        .into_iter()
        .flat_map(|list| list.children(Local("ext")))
        .filter(|node| node.attr("uri") == Some(EXTENSION));
    let Some(extension) = extensions.next() else {
        return Ok(None);
    };
    let error = || Error::Edit("The workbook contains an unsupported macro storage version.");
    let data = extension.child(Local("recordedMacros")).ok_or_else(error)?;
    if extensions.next().is_some() || data.attr("version") != Some(VERSION) {
        return Err(error());
    }
    let payload = data.deep_text();
    if payload.len() > MAX_RECORDED_MACRO_BYTES {
        return Err(Error::Edit("The workbook macro storage exceeds its limit."));
    }
    Ok(Some(payload))
}

#[test]
fn native_recorded_macro_payload_is_preserved_on_reopen() -> Result<(), Error> {
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    let payload = r#"{"entries":[{"name":"<Macro & one>"}]}"#;
    assert!(book.set_recorded_macro_storage(payload)?);
    assert!(!book.set_recorded_macro_storage(payload)?);
    let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(reopened.recorded_macro_storage()?.as_deref(), Some(payload));
    assert_eq!(reopened.model.parts.extension, "xlsx");
    Ok(())
}
