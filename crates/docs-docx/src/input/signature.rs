//! Validate the package structure of a signature before making an unsigned copy.
//! Never fetch a target or interpret the signature as proof of authenticity.
use skaf_docs_opc::{ContentTypes, LazyPackage, NS_RELATIONSHIPS, normalize, rels_path};
use skaf_docs_xml::{Doctype, Options};
use std::collections::HashSet;
pub(super) const ORIGIN: &str = "_xmlsignatures/origin.sigs";
const EDGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/signature";
const SIGNATURE: &str = "application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml";
const ORIGIN_TYPE: &str = "application/vnd.openxmlformats-package.digital-signature-origin";

pub(super) fn claim(pkg: &mut LazyPackage<'_>, types: &ContentTypes, files: &mut HashSet<String>) -> Option<()> {
    if types.of(ORIGIN)? != ORIGIN_TYPE || !pkg.read_limited(ORIGIN, 0).ok()??.is_empty() {
        return None;
    }
    let index = rels_path(ORIGIN);
    let xml = pkg.read_limited(&index, 64 << 10).ok()??;
    // The general relationship reader tolerates incomplete records. Here a
    // partial list would let an unrecognized relationship disappear on edit.
    let root = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(&xml).ok()?;
    if root.name != "Relationships" || root.attr("xmlns") != Some(NS_RELATIONSHIPS) {
        return None;
    }
    let mut ids = HashSet::new();
    let mut claims = HashSet::new();
    for link in root.elements() {
        let id = link.attr("Id")?;
        if ids.len() >= 64
            || link.name != "Relationship"
            || link.elements().next().is_some()
            || link.attr("Type")? != EDGE
            || !matches!(link.attr("TargetMode"), None | Some("Internal"))
            || id.trim().is_empty()
            || !ids.insert(id)
        {
            return None;
        }
        let raw = link.attr("Target")?;
        let file = raw.strip_prefix("/_xmlsignatures/").unwrap_or(raw);
        let serial = file.strip_prefix("sig")?.strip_suffix(".xml")?;
        if serial.is_empty() || !serial.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let path = format!("_xmlsignatures/{file}");
        if !pkg.has(&path) || types.of(&path)? != SIGNATURE || pkg.has(&rels_path(&path)) || !claims.insert(normalize(&path)) {
            return None;
        }
    }
    if claims.is_empty() || !claims.is_disjoint(files) {
        return None;
    }
    files.extend(claims);
    files.extend([normalize(ORIGIN), normalize(&index)]);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_archive::{Compression, Writer};
    use skaf_docs_opc::Limits;

    fn accepted(body: &str, origin: &[u8], sidecar: bool) -> bool {
        let mut zip = Writer::new();
        let relationships = format!(r#"<Relationships xmlns="{NS_RELATIONSHIPS}">{body}</Relationships>"#);
        let types = ContentTypes::parse(
            format!(r#"<Types><Default Extension="sigs" ContentType="{ORIGIN_TYPE}"/><Default Extension="xml" ContentType="{SIGNATURE}"/></Types>"#)
                .as_bytes(),
        );
        let path = "_xmlsignatures/sig1.xml";
        for (name, bytes) in [(ORIGIN, origin), (&rels_path(ORIGIN), relationships.as_bytes()), (path, b"opaque" as &[u8])] {
            zip.add(name, bytes, Compression::Deflated).unwrap();
        }
        if sidecar {
            zip.add(&rels_path(path), b"unknown", Compression::Deflated).unwrap();
        }
        let bytes = zip.finish().unwrap();
        let mut pkg = LazyPackage::open(&bytes, &Limits::new(8, 128 << 10, 256 << 10)).unwrap();
        let mut files = HashSet::new();
        let valid = claim(&mut pkg, &types, &mut files).is_some();
        assert_eq!(files.len(), if valid { 3 } else { 0 });
        valid
    }
    #[test]
    fn only_unambiguous_local_signature_links_are_claimed() {
        let row = format!(r#"<Relationship Id="s" Type="{EDGE}" Target="sig1.xml"/>"#);
        assert!(accepted(&row, b"", false));
        assert!(accepted(&row.replace("sig1.xml", "/_xmlsignatures/sig1.xml"), b"", false));
        assert!(!accepted(&row, b"unexpected", false));
        assert!(!accepted(&row, b"", true));
        for bad in [
            String::new(),
            row.repeat(2),
            format!("{row}<Relationship/>"),
            row.replace("Id=", r#"TargetMode="External" Id="#),
            row.replace("sig1", "../_xmlsignatures/sig1"),
            row.replace("sig1", "sig2"),
            row.replace(EDGE, "unrelated"),
            " ".repeat(65536) + &row,
        ] {
            assert!(!accepted(&bad, b"", false));
        }
    }
}
