use super::copy::Copier;
use super::{Dict, Document, HashMap, HashSet, ObjRef, Object, OrganizeError};

/// Copy a source's document-level attachments (`/Names /EmbeddedFiles`) into `dst`.
pub(super) fn collect_attachments(dst: &mut Document, src: &Document, out: &mut Vec<(Vec<u8>, Object)>) -> Result<(), OrganizeError> {
    let entries = crate::attachments::entries(src);
    out.reserve(entries.len());
    let mut copier = Copier::new(src, HashMap::new(), HashMap::new());
    for (k, v) in entries {
        let v = copier.copy_value(dst, &v, None)?;
        out.push((k, v));
    }
    Ok(())
}

/// Write attachments as a flat, sorted `/EmbeddedFiles` name tree; duplicate names get " (2)"…
pub(crate) fn set_attachments(dst: &mut Document, entries: Vec<(Vec<u8>, Object)>) -> Result<(), OrganizeError> {
    write_attachments(dst, entries, true)
}

/// Rewrite the name tree without changing attachment keys (used when editing one file spec).
pub(crate) fn set_attachments_exact(dst: &mut Document, entries: Vec<(Vec<u8>, Object)>) -> Result<(), OrganizeError> {
    write_attachments(dst, entries, false)
}

/// Write a flat, sorted `/EmbeddedFiles` name tree, optionally renaming duplicate keys.
fn write_attachments(dst: &mut Document, mut entries: Vec<(Vec<u8>, Object)>, uniquify: bool) -> Result<(), OrganizeError> {
    if entries.is_empty() {
        return Ok(());
    }
    // Names are compared and numbered as text, and a renamed key keeps the encoding it came in:
    // " (2)" is appended as UTF-16 to a UTF-16 key (either byte order) and as bytes to a
    // PDFDocEncoding one, so a name with an accent or Chinese letters never gets ASCII bytes
    // appended to it and the rest of the key stays byte for byte as the file wrote it.
    if uniquify {
        let reserved: std::collections::HashSet<String> = entries.iter().map(|(k, _)| key_text(k)).collect();
        let mut seen = HashSet::new();
        let mut next_suffix = HashMap::new();
        for (k, _) in entries.iter_mut() {
            let base = key_text(k);
            if seen.insert(base.clone()) {
                continue;
            }
            let n = next_suffix.entry(base.clone()).or_insert(2);
            let suffix = loop {
                let suffix = format!(" ({n})");
                *n += 1;
                let text = format!("{base}{suffix}");
                if !reserved.contains(&text) && seen.insert(text) {
                    break suffix;
                }
            };
            append_in_encoding(k, &suffix);
        }
    }
    super::set_catalog_name_tree(dst, b"EmbeddedFiles", entries, false)
}

/// A source's entry in the combined outline (see [`add_outline`]): its title, its first page in the
/// result, and its own bookmarks, read from the source when it was added.
pub(super) struct Mark {
    pub(super) title: String,
    pub(super) page: ObjRef,
    pub(super) outline: Vec<OutlineNode>,
}

/// One of a source's bookmarks, read and ready to write: its title, colour and flags, its destination
/// in the result (`None` when the page it points at was not copied), whether it is open, and its own
/// bookmarks.
pub(super) struct OutlineNode {
    title: Option<Object>,
    colour: Option<Object>,
    flags: Option<Object>,
    dest: Option<Object>,
    open: bool,
    children: Vec<OutlineNode>,
}

/// The bookmarks of `src`, with destinations mapped through `pages` (source page to copied page). They
/// are read while `src` is at hand, so the source itself need not be kept.
pub(super) fn source_outline(src: &Document, pages: HashMap<ObjRef, ObjRef>, keep_full_outline: bool) -> Vec<OutlineNode> {
    let Some(catalog) = src.root().map(|root| src.get(root)) else { return Vec::new() };
    let Some(outline) = catalog.as_dict().and_then(|dict| dict.get(b"Outlines")).map(|object| src.resolve(object)) else { return Vec::new() };
    let first = outline.as_dict().and_then(|dict| dict.reference(b"First"));
    let copied = pages.values().collect::<HashSet<_>>().len();
    let keep_headings = keep_full_outline && crate::page_count(src).is_ok_and(|pages| copied >= pages);
    let mapper = Copier::new(src, HashMap::new(), pages);
    outline_level(&mapper, first, 33, &mut 10_000, keep_headings)
}

/// One level of bookmarks from `first` (its siblings), each with its children. Cycle- and size-safe:
/// at most `budget` bookmarks are read in all, and nesting stops at 32 levels.
fn outline_level(mapper: &Copier<'_>, first: Option<ObjRef>, depth_left: usize, budget: &mut usize, keep_headings: bool) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    if depth_left == 0 {
        return out;
    }
    let mut seen = HashSet::new();
    let mut next = first;
    while let Some(reference) = next.filter(|reference| seen.insert(*reference) && *budget > 0) {
        *budget -= 1;
        let object = mapper.src.get(reference);
        let Some(item) = object.as_dict() else { break };
        next = item.reference(b"Next");
        let children = outline_level(mapper, item.reference(b"First"), depth_left - 1, budget, keep_headings);
        let resolve = |key| item.get(key).map(|value| mapper.src.resolve(value));
        let destination = match item.get(b"Dest") {
            Some(target) => mapper.map_dest(target),
            None => resolve(b"A").as_deref().and_then(Object::as_dict).and_then(|action| {
                let kind = mapper.src.resolve(action.get(b"S")?);
                if kind.as_name() != Some(b"GoTo") {
                    return None;
                }
                mapper.map_dest(action.get(b"D")?)
            }),
        };
        if !keep_headings && destination.is_none() && children.is_empty() {
            continue;
        }
        let text = |key| resolve(key).as_deref().cloned();
        out.push(OutlineNode {
            title: text(b"Title"),
            colour: text(b"C"),
            flags: text(b"F"),
            dest: destination,
            open: resolve(b"Count").and_then(|value| value.as_int()).is_some_and(|count| count > 0),
            children,
        });
    }
    out
}

/// Write `nodes` as one level under `parent`: each bookmark is created, then its children, depth first
/// and in order, so the object numbers come out as they always did. Returns the level's first and last
/// item and how many items it has (`None` when it is empty).
pub(super) fn write_outline_level(
    dst: &mut Document,
    parent: ObjRef,
    nodes: &[OutlineNode],
) -> Result<Option<(ObjRef, ObjRef, usize)>, OrganizeError> {
    let mut first = None;
    let mut previous: Option<(ObjRef, Dict)> = None;
    for node in nodes {
        let current = dst.add(Object::Null);
        first.get_or_insert(current);
        let mut dict = Dict::new();
        for (key, value) in [(b"Title".as_slice(), &node.title), (b"C", &node.colour), (b"F", &node.flags), (b"Dest", &node.dest)] {
            if let Some(value) = value {
                dict.set(key.to_vec(), value.clone());
            }
        }
        dict.set(b"Parent".to_vec(), Object::Ref(parent));
        if let Some((previous, mut previous_dict)) = previous.take() {
            previous_dict.set(b"Next".to_vec(), Object::Ref(current));
            dst.set(previous, Object::Dict(previous_dict));
            dict.set(b"Prev".to_vec(), Object::Ref(previous));
        }
        if let Some((first, last, count)) = write_outline_level(dst, current, &node.children)? {
            dict.set(b"First".to_vec(), Object::Ref(first));
            dict.set(b"Last".to_vec(), Object::Ref(last));
            dict.set(b"Count".to_vec(), Object::Int(if node.open { count as i64 } else { -(count as i64) }));
        }
        previous = Some((current, dict));
    }
    if let (Some(first), Some((last, dict))) = (first, previous) {
        dst.set(last, Object::Dict(dict));
        Ok(Some((first, last, nodes.len())))
    } else {
        Ok(None)
    }
}

/// Build the bookmark holding one file's outline. The file's own children start collapsed.
pub(super) fn bookmark_for_file(doc: &mut Document, item: ObjRef, mark: &Mark) -> Result<Dict, OrganizeError> {
    let mut bookmark = Dict::new();
    bookmark.set(b"Title".to_vec(), craft_pdf::cos::PdfString::text(&mark.title));
    bookmark.set(b"Dest".to_vec(), Object::Array(vec![Object::Ref(mark.page), Object::name("Fit")]));
    if let Some((first, last, count)) = write_outline_level(doc, item, &mark.outline)? {
        bookmark.set(b"First".to_vec(), Object::Ref(first));
        bookmark.set(b"Last".to_vec(), Object::Ref(last));
        bookmark.set(b"Count".to_vec(), Object::Int(-(count as i64)));
    }
    Ok(bookmark)
}

/// Write the file bookmarks and select the outline panel.
pub(super) fn add_outline(doc: &mut Document, marks: &[Mark]) -> Result<(), OrganizeError> {
    if marks.is_empty() {
        return Ok(());
    }
    let root = doc.root().ok_or(OrganizeError::NoPageTree)?;
    let mut container = Dict::new();
    container.set(b"Type".to_vec(), Object::name("Outlines"));
    let outlines = doc.add(container);
    let items: Vec<_> = marks.iter().map(|_| doc.add(Object::Null)).collect();
    for (&item, mark) in items.iter().zip(marks) {
        let bookmark = bookmark_for_file(doc, item, mark)?;
        doc.set(item, Object::Dict(bookmark));
    }
    crate::outline::relink(doc, outlines, &items)?;
    doc.update_dict(outlines, |dict| dict.set(b"Count".to_vec(), Object::Int(items.len() as i64)))?;
    doc.update_dict(root, |catalog| {
        catalog.set(b"Outlines".to_vec(), Object::Ref(outlines));
        catalog.set(b"PageMode".to_vec(), Object::name("UseOutlines"));
    })?;
    Ok(())
}

/// A name-tree key as text: UTF-16 with either byte-order mark, else PDFDocEncoding.
fn key_text(key: &[u8]) -> String {
    if let Some(little_endian) = key.strip_prefix(&[0xff, 0xfe]) {
        let units = little_endian.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes);
        char::decode_utf16(units).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    } else {
        craft_pdf::cos::PdfString::literal(key.to_vec()).to_text()
    }
}

/// Append a suffix using the byte order of the original name. Ignore a trailing half-unit
/// when a malformed UTF-16 key ends at an odd offset.
fn append_in_encoding(key: &mut Vec<u8>, suffix: &str) {
    let convert: Option<fn(u16) -> [u8; 2]> = if key.starts_with(&[0xfe, 0xff]) {
        Some(u16::to_be_bytes)
    } else if key.starts_with(&[0xff, 0xfe]) {
        Some(u16::to_le_bytes)
    } else {
        None
    };
    if let Some(convert) = convert {
        key.truncate(key.len() & !1);
        key.extend(suffix.encode_utf16().flat_map(convert));
    } else {
        key.extend_from_slice(suffix.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::attachment_keys;

    fn build(bodies: &[&str]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, b) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{b}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).as_bytes());
        Document::open(Arc::new(out)).expect("opens")
    }

    #[test]
    fn set_attachments_renames_a_truncated_utf16_key_without_misaligning_the_suffix() {
        // A UTF-16 "A" with a leftover trailing byte: to_text ignores that byte, and a
        // byte-preserving append of " (2)" would pair it with the suffix and store the wrong name.
        let bodies = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ];
        for (order, truncated) in [("BE", [0xfe, 0xff, 0x00, 0x41, 0x00].as_slice()), ("LE", [0xff, 0xfe, 0x41, 0x00, 0x00].as_slice())] {
            let mut doc = build(&bodies);
            set_attachments(&mut doc, vec![(truncated.to_vec(), Object::Null), (truncated.to_vec(), Object::Null)]).unwrap();
            let entries = crate::attachments::entries(&doc);
            let names: Vec<String> = entries.iter().map(|(k, _)| key_text(k)).collect();
            assert_eq!(names, ["A", "A (2)"], "{order}");
            let renamed = entries.iter().map(|(k, _)| k).find(|k| key_text(k) == "A (2)").expect("{order}: renamed key");
            assert_eq!(renamed.len() % 2, 0, "{order}: the renamed key is a complete UTF-16 string");
        }
    }

    #[test]
    fn set_attachments_does_not_clobber_later_numbered_attachment_name() {
        let mut doc = build(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ]);
        let entries =
            vec![(b"report.pdf".to_vec(), Object::Null), (b"report.pdf".to_vec(), Object::Null), (b"report.pdf (2)".to_vec(), Object::Null)];
        set_attachments(&mut doc, entries).unwrap();
        assert_eq!(attachment_keys(&doc), ["report.pdf", "report.pdf (2)", "report.pdf (3)"]);
    }

    #[test]
    fn source_outline_resolves_indirect_goto_action_type_and_count() {
        let src = build(&[
            "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Outlines /First 5 0 R /Last 5 0 R /Count 1 >>",
            "<< /Title (Parent) /Parent 4 0 R /First 6 0 R /Last 6 0 R /Count 8 0 R /A << /S 7 0 R /D [3 0 R /Fit] >> >>",
            "<< /Title (Child) /Parent 5 0 R /Dest [3 0 R /Fit] >>",
            "/GoTo",
            "1",
        ]);
        let nodes = source_outline(&src, HashMap::from([(ObjRef::new(3, 0), ObjRef::new(3, 0))]), true);
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].dest.is_some());
        assert!(nodes[0].open);
    }
}
