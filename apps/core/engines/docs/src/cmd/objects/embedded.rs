//! Save a copy of a package already kept in the selected picture's document.
use std::sync::Arc;

use super::{CmdError, CmdResult, InlineObject, Session, Value, json, p, selected};

const OOXML: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_OOXML: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

#[derive(Debug)]
pub struct EmbeddedFile<Text = String, Content = Arc<Vec<u8>>> {
    description: PackageLabel<Text>,
    pub bytes: Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageLabel<Text> {
    pub part: Text,
    pub name: Text,
}

impl<Text, Content> std::ops::Deref for EmbeddedFile<Text, Content> {
    type Target = PackageLabel<Text>;

    fn deref(&self) -> &Self::Target {
        &self.description
    }
}

impl EmbeddedFile<&str, &Arc<Vec<u8>>> {
    fn into_owned(self) -> EmbeddedFile {
        EmbeddedFile { description: PackageLabel { part: self.part.into(), name: self.name.into() }, bytes: Arc::clone(self.bytes) }
    }
}

enum Unavailable {
    SelectObject,
    OpenDocument,
    External,
    LegacyStorage,
    NoPackage,
}

impl Unavailable {
    fn message(self) -> &'static str {
        match self {
            Self::SelectObject => "To save an attachment, select an embedded object first.",
            Self::OpenDocument => "Saving attachments from OpenDocument files is unavailable.",
            Self::External => "The object is linked to a separate file. Open that file to make a copy.",
            Self::LegacyStorage => "Saving this object is unavailable for the older format it uses.",
            Self::NoPackage => "There is no embedded file to save from this picture.",
        }
    }
}

struct Package<'a> {
    name: &'a str,
    path: &'a str,
    bytes: &'a Arc<Vec<u8>>,
}

fn selected_package(editor: &Session) -> Result<Package<'_>, Unavailable> {
    let Some((_, InlineObject::Image { ole: Some(source), .. })) = selected(editor) else {
        return Err(Unavailable::SelectObject);
    };
    if source.is_odf_object() {
        return Err(Unavailable::OpenDocument);
    }

    let mut has_storage = false;
    let mut has_link = false;
    for relation in &source.refs {
        let Some((namespace, kind)) = relation.kind.rsplit_once('/') else { continue };
        if !matches!(namespace, OOXML | STRICT_OOXML) {
            continue;
        }
        match kind {
            "package" if !relation.external() => {
                let target = relation.target().trim_start_matches('/');
                if let Some((path, bytes)) = editor.doc.passthrough.get_key_value(target) {
                    return Ok(Package { path, bytes, name: suggested_filename(path) });
                }
            }
            "oleObject" => {
                has_storage = true;
                has_link |= relation.external();
            }
            _ => (),
        }
    }
    Err(match (has_link, has_storage) {
        (true, _) => Unavailable::External,
        (false, true) => Unavailable::LegacyStorage,
        (false, false) => Unavailable::NoPackage,
    })
}

fn suggested_filename(target: &str) -> &str {
    let leaf = target.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = leaf.split('.').next().unwrap_or_default().trim_end_matches(' ');
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].iter().any(|name| stem.eq_ignore_ascii_case(name))
        || stem.split_at_checked(3).is_some_and(|(prefix, suffix)| {
            (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
                && (matches!(suffix.as_bytes(), [b'1'..=b'9']) || matches!(suffix, "¹" | "²" | "³"))
        });
    if leaf.trim().is_empty()
        || leaf.ends_with(['.', ' '])
        || leaf.len() > 255
        || reserved
        || leaf.contains([':', '<', '>', '|', '"', '?', '*'])
        || leaf
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        "attachment.bin"
    } else {
        leaf
    }
}

pub fn embedded_file(editor: &Session) -> Result<EmbeddedFile, &'static str> {
    let package = selected_package(editor).map_err(Unavailable::message)?;
    Ok(EmbeddedFile { description: PackageLabel { part: package.path, name: package.name }, bytes: package.bytes }.into_owned())
}

pub(super) fn has_embedded_file(editor: &Session) -> Option<&'static str> {
    selected_package(editor).err().map(Unavailable::message)
}

pub(super) fn save_embedded(editor: &mut Session, args: &Value) -> CmdResult {
    let package = selected_package(editor).map_err(|reason| CmdError::Disabled(reason.message().into()))?;
    match p::str(args, "path") {
        Some(path) => {
            crate::io::write_file_beside_open(path, package.bytes, &editor.open_paths()).map_err(CmdError::Failed)?;
            Ok(json!({"saved": true, "part": package.path, "name": package.name, "path": path, "bytes": package.bytes.len()}))
        }
        None => {
            let response = json!({"saved": false, "name": package.name});
            editor.push_ui_request(json!({"open": "saveEmbedded", "part": package.path, "name": package.name}));
            Ok(response)
        }
    }
}

#[cfg(test)]
mod tests;
