//! Examine the PDF/A file signature and binary marker.

use craft_pdf::cos::Document;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) version: bool,
    pub(crate) comment: bool,
}

fn accepts_version(bytes: &[u8]) -> bool {
    matches!(bytes, b"1.0" | b"1.1" | b"1.2" | b"1.3" | b"1.4" | b"1.5" | b"1.6" | b"1.7")
}

fn current_version(doc: &Document) -> bool {
    doc.version().as_bytes().get(..3).is_some_and(accepts_version)
}

pub(crate) fn check(doc: &Document) -> Header {
    if doc.full_save_required() || doc.encryption_changed() {
        return Header { version: !current_version(doc), comment: false };
    }
    let Some(body) = doc.bytes().strip_prefix(b"%PDF-") else {
        return Header { version: true, comment: false };
    };
    let mut lines = body.splitn(2, |byte| matches!(byte, b'\r' | b'\n'));
    let signature = lines.next().unwrap_or_default();
    let second = lines.next().map(|rest| if body.get(signature.len()) == Some(&b'\r') { rest.strip_prefix(b"\n").unwrap_or(rest) } else { rest });
    let comment = second.and_then(|rest| rest.strip_prefix(b"%")).and_then(|rest| rest.get(..4));
    Header { version: second.is_none() || !accepts_version(signature), comment: comment.is_none_or(|marker| marker.iter().any(|&byte| byte < 128)) }
}

pub(crate) fn rewrite(doc: &mut Document) -> Option<String> {
    match check(doc) {
        Header { version: false, comment: false } => None,
        _ => {
            if !current_version(doc) {
                doc.set_version("1.7");
            }
            doc.require_full_save();
            Some(String::from("Rewrote the file header"))
        }
    }
}
