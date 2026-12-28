//! Keep detached Word XML and alternate PDF pictures as inert package parts.
//! They have no active relationship and are never opened by an external viewer.
use document::Document;
use opc::{LazyPackage, normalize, rels_path};
use std::{collections::HashSet, sync::Arc};
use xml_tree::{Doctype, Options};

const KEY: &str = "skaf:docx-detached/";
const TOTAL: usize = 8 << 20;
const LIMIT: usize = 32;
pub(crate) fn is_key(k: &str) -> bool {
    k.starts_with(KEY)
}
fn kind(path: &str, data: &[u8]) -> Option<&'static str> {
    if let Some(stem) = path.strip_prefix("media/").and_then(|f| f.strip_suffix(".jpg"))
        && !stem.is_empty()
        && stem.len() <= 128
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && data.starts_with(&[0xff, 0xd8, 0xff])
    {
        return Some("image/jpeg");
    }
    if let Some(id) = path.strip_prefix("word/media/image").and_then(|v| v.strip_suffix(".pdf")) {
        return (id.parse::<u32>().is_ok() && data.starts_with(b"%PDF-")).then_some("application/pdf");
    }
    if path.is_empty() || path.len() > 128 || !path.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) || data.len() > 256 << 10 {
        return None;
    }
    let root = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(data).ok()?;
    (root.name == "w:document" && root.attr("xmlns:w") == Some("http://schemas.openxmlformats.org/wordprocessingml/2006/main"))
        .then_some("application/xml")
}
pub(crate) fn collect(pkg: &mut LazyPackage<'_>, used: &HashSet<String>, base: &[&str], doc: &mut Document) -> Option<()> {
    let pending: Vec<_> = pkg
        .names()
        .into_iter()
        .filter(|name| !used.contains(*name) && !base.iter().any(|n| n.eq_ignore_ascii_case(name)))
        .take(LIMIT + 1)
        .map(str::to_owned)
        .collect();
    if pending.len() > LIMIT {
        return None;
    }
    let mut left = TOTAL;
    for key in pending {
        let name = pkg.canonical(&key)?;
        if pkg.has(&rels_path(&name)) || normalize(&name) != key {
            return None;
        }
        let data = pkg.read_limited(&name, left as u64).ok()??;
        left = left.checked_sub(data.len())?;
        kind(&name, &data)?;
        doc.passthrough.insert(format!("{KEY}{name}"), Arc::new(data));
    }
    Some(())
}
pub(crate) type Part<'a> = (&'a str, &'static str, Arc<Vec<u8>>);
pub(crate) fn prepare(doc: &Document) -> Option<Vec<Part<'_>>> {
    let mut left = TOTAL;
    let mut retained = Vec::new();
    for (key, bytes) in &doc.passthrough {
        let Some(name) = key.strip_prefix(KEY) else { continue };
        if retained.len() == LIMIT {
            return None;
        }
        left = left.checked_sub(bytes.len())?;
        retained.push((name, kind(name, bytes)?, Arc::clone(bytes)));
    }
    retained.sort_unstable_by_key(|item| item.0);
    Some(retained)
}
