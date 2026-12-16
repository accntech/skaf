//! Baya PDF structure property reads, sibling ordering and direct content indexes.
use craft_pdf::cos::{CosError, Dict, Document, ObjRef, Object, PdfString};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::alt;

/// A tag that can be addressed by an edit. Inline dictionaries have no stable object reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagInfo {
    pub object: ObjRef,
    /// Nearest reachable indirect parent, if any. Inline ancestors are skipped.
    pub parent: Option<ObjRef>,
    /// Indentation level among reachable indirect tags.
    pub depth: usize,
    pub kind: String,
    pub title: Option<String>,
    pub actual_text: Option<String>,
    pub alt: Option<String>,
    pub language: Option<String>,
    /// A table's `Summary` attribute.
    pub summary: Option<String>,
    /// A header cell's `Scope` attribute (`Row`, `Column` or `Both`).
    pub scope: Option<String>,
    /// Zero-based page when `/Pg` is known.
    pub page: Option<usize>,
}

/// A marked-content reference directly owned by a structure tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagContentItem {
    pub page: Option<usize>,
    pub mcid: i64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagProperty {
    Type,
    Title,
    ActualText,
    AlternateText,
    Language,
    /// A table's `Summary`: a Table attribute (an attribute object with `/O /Table` in `/A`).
    Summary,
    /// A header cell's `Scope` (a Table attribute): `Row`, `Column` or `Both`.
    Scope,
}

/// Where to place a structure tag relative to one of its direct siblings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagPlacement {
    Before,
    After,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum TagError {
    #[error("object {0} is not a reachable indirect structure tag")]
    NotATag(ObjRef),
    #[error("a tag type must be a nonempty PDF name using letters, digits, colon, period, underscore or hyphen")]
    InvalidType,
    #[error("tag property text is too long (maximum 65536 bytes)")]
    TooLong,
    #[error("both tags must be distinct, reachable, direct children of the same structure parent")]
    NotSiblings,
    #[error("the parent must list each tag exactly once in its /K array")]
    AmbiguousChildren,
    #[error("the tag has too much or too deeply nested marked content")]
    ContentLimit,
    #[error("the tag is already at the requested position")]
    AlreadyThere,
    #[error("{0} applies only to {1} tags")]
    WrongTagType(&'static str, &'static str),
    #[error("a scope must be Row, Column or Both")]
    InvalidScope,
    #[error(transparent)]
    Cos(#[from] CosError),
}
use TagError::*;
impl TagProperty {
    const FIELDS: [(Self, &'static str, &'static [u8]); 7] = [
        (Self::Type, "type", b"S"),
        (Self::Title, "title", b"T"),
        (Self::ActualText, "actual_text", b"ActualText"),
        (Self::AlternateText, "alternate_text", b"Alt"),
        (Self::Language, "language", b"Lang"),
        (Self::Summary, "summary", b"Summary"),
        (Self::Scope, "scope", b"Scope"),
    ];
    pub fn from_id(id: &str) -> Option<Self> {
        Self::FIELDS.iter().find_map(|(kind, s, _)| (*s == id).then_some(*kind))
    }
    fn key(self) -> &'static [u8] {
        Self::FIELDS[self as usize].2
    }
}
fn resolve(doc: &Document, v: &Object) -> Option<Arc<Object>> {
    let mut value = doc.resolve(v);
    for _ in 0..16 {
        let Object::Ref(key) = *value else { return Some(value) };
        value = doc.get(key);
    }
    None
}
fn get(doc: &Document, d: &Dict, key: &[u8]) -> Option<Arc<Object>> {
    resolve(doc, d.get(key)?).filter(|v| !matches!(v.as_ref(), Object::Null))
}
pub fn move_tag(doc: &mut Document, object: ObjRef, anchor: ObjRef, placement: TagPlacement) -> Result<(), TagError> {
    if object == anchor {
        return Err(NotSiblings);
    }
    let root = doc.root().and_then(|id| doc.get(id).as_dict()?.reference(b"StructTreeRoot"));
    let mut common = None;
    let mut hits = 0;
    for tag in alt::elements(doc) {
        if tag.object != object && tag.object != anchor {
            continue;
        }
        let actual = tag.parent.or(root).ok_or(NotSiblings)?;
        if tag.dict.reference(b"P") != Some(actual) || common.is_some_and(|p| p != actual) {
            return Err(NotSiblings);
        }
        common = Some(actual);
        hits += 1;
    }
    if hits != 2 {
        return Err(NotSiblings);
    }
    let parent = common.ok_or(NotSiblings)?;
    let owner = doc.get(parent);
    let kids = get(doc, owner.as_dict().ok_or(NotSiblings)?, b"K").ok_or(AmbiguousChildren)?;
    let list = kids.as_array().ok_or(AmbiguousChildren)?;
    let mut positions = [None, None];
    for (i, v) in list.iter().enumerate() {
        let slot = match v.as_ref() {
            Some(key) if key == object => 0,
            Some(key) if key == anchor => 1,
            _ => continue,
        };
        if positions[slot].replace(i).is_some() {
            return Err(AmbiguousChildren);
        }
    }
    let [Some(old), Some(at)] = positions else { return Err(AmbiguousChildren) };
    let dest = at + usize::from(placement == TagPlacement::After) - usize::from(old < at);
    if dest == old {
        return Err(AlreadyThere);
    }
    let mut new = list.clone();
    if old < dest {
        new[old..=dest].rotate_left(1);
    } else {
        new[dest..=old].rotate_right(1);
    }
    doc.update_dict(parent, |attrs| attrs.set("K", Object::Array(new)))?;
    Ok(())
}

fn attr_table(doc: &Document, entry: &Object) -> Option<Arc<Object>> {
    let value = resolve(doc, entry)?;
    (get(doc, value.as_dict()?, b"O")?.as_name() == Some(b"Table")).then_some(value)
}
fn attr_pair(doc: &Document, d: &Dict) -> (Option<String>, Option<String>) {
    let (mut summary, mut scope) = (None, None);
    if let Some(attrs) = get(doc, d, b"A") {
        let slice = attrs.as_array().map_or(std::slice::from_ref(attrs.as_ref()), Vec::as_slice);
        for entry in slice {
            let Some(table) = attr_table(doc, entry) else { continue };
            let Some(table) = table.as_dict() else { continue };
            if summary.is_none() {
                summary = get(doc, table, b"Summary").and_then(|v| v.as_string().map(PdfString::to_text));
            }
            if scope.is_none() {
                scope = get(doc, table, b"Scope").and_then(|v| Some(String::from_utf8_lossy(v.as_name()?).into_owned()));
            }
        }
    }
    (summary, scope)
}
fn page_lookup(pages: &[baya_pdf_model::Page]) -> HashMap<ObjRef, usize> {
    pages.iter().map(|page| page.obj).zip(0..).collect()
}
pub fn tags(doc: &Document) -> Vec<TagInfo> {
    let indexes = page_lookup(&baya_pdf_model::pages(doc));
    let mut out = Vec::new();
    for element in alt::elements(doc) {
        let d = &element.dict;
        let Some(kind) = get(doc, d, b"S") else { continue };
        let Some(raw) = kind.as_name() else { continue };
        let read = |k: &[u8]| get(doc, d, k)?.as_string().map(PdfString::to_text);
        let (summary, scope) = attr_pair(doc, d);
        out.push(TagInfo {
            object: element.object,
            kind: String::from_utf8_lossy(raw).into_owned(),
            page: element.page.and_then(|key| indexes.get(&key).copied()),
            parent: element.parent,
            depth: element.depth,
            title: read(b"T"),
            actual_text: read(b"ActualText"),
            alt: read(b"Alt"),
            language: read(b"Lang"),
            summary,
            scope,
        });
    }
    out
}

/// Each array frame owns its container, so a flat list of thousands of
/// children needs a single frame, without a clone per child.
fn marks(doc: &Document, first: Object, default_page: Option<ObjRef>) -> Result<Vec<(Option<ObjRef>, i64)>, TagError> {
    let mut stack = vec![(Arc::new(first), 0usize, 0usize)];
    let mut seen = HashSet::new();
    let mut left = 65537usize;
    let mut out = vec![];
    while let Some((owner, index, depth)) = stack.last_mut() {
        let (node, level, finished) = if let Object::Array(list) = owner.as_ref() {
            if *index == 0 {
                left = left.checked_sub(1).ok_or(ContentLimit)?;
            }
            let Some(item) = list.get(*index) else {
                stack.pop();
                continue;
            };
            *index += 1;
            (item, *depth + 1, false)
        } else {
            (owner.as_ref(), *depth, true)
        };
        if level > 512 {
            return Err(ContentLimit);
        }
        left = left.checked_sub(1).ok_or(ContentLimit)?;
        let mut push = None;
        match node {
            Object::Int(id) => out.push((default_page, *id)),
            Object::Dict(d) => {
                if get(doc, d, b"Type").is_some_and(|v| v.as_name() == Some(b"MCR"))
                    && let Some(id) = get(doc, d, b"MCID").and_then(|v| v.as_int())
                {
                    out.push((d.reference(b"Pg").or(default_page), id));
                }
            }
            Object::Array(_) => {
                left += 1;
                push = Some((Arc::new(node.clone()), 0, level));
            }
            Object::Ref(r) if seen.insert(*r) => {
                let item = doc.get(*r);
                let child = item.as_dict().is_some_and(|d| !get(doc, d, b"Type").is_some_and(|v| v.as_name() == Some(b"MCR")));
                if !child {
                    push = Some((item, 0, level + 1));
                }
            }
            _ => (),
        }
        if finished {
            stack.pop();
        }
        if let Some(frame) = push {
            stack.push(frame);
        }
    }
    Ok(out)
}
pub fn tag_content(doc: &Document, object: ObjRef) -> Result<Vec<TagContentItem>, TagError> {
    let mut element = alt::elements(doc).into_iter().find(|entry| entry.object == object).ok_or(NotATag(object))?;
    let Some(kids) = element.dict.remove(b"K") else { return Ok(Vec::new()) };
    let hits = marks(doc, kids, element.page)?;
    let pages = baya_pdf_model::pages(doc);
    let indexes = page_lookup(&pages);
    let mut cache = HashMap::new();
    let mut out = Vec::with_capacity(hits.len());
    let mut allowance = 64usize << 20;
    for (id, mcid) in hits {
        let page = id.and_then(|r| indexes.get(&r).copied());
        let content = page
            .and_then(|n| cache.entry(n).or_insert_with(|| crate::headings::mcid_texts(doc, &pages[n].dict)).get(&mcid))
            .map_or("", String::as_str);
        allowance = allowance.checked_sub(content.len()).ok_or(ContentLimit)?;
        out.push(TagContentItem { mcid, page, text: content.into() });
    }
    Ok(out)
}
/// Rewrite just the attribute that changes. Keep other references and their
/// optional revision numbers intact, even when the array itself is indirect.
fn change_attributes(doc: &Document, d: &Dict, key: &[u8], value: Option<Object>) -> Option<Object> {
    let raw = d.get(b"A");
    let root = raw.and_then(|r| resolve(doc, r));
    let array = root.as_deref().and_then(Object::as_array);
    let entries = match array {
        Some(v) => &v[..],
        None => raw.map_or(&[][..], std::slice::from_ref),
    };
    let mut first = None;
    let mut holding = None;
    for (pos, item) in entries.iter().enumerate() {
        let Some(table) = attr_table(doc, item) else { continue };
        first.get_or_insert(pos);
        if table.as_dict().and_then(|d| get(doc, d, key)).is_some() {
            holding = Some(pos);
            break;
        }
    }
    let mut list = Vec::with_capacity(entries.len() + 1);
    if let Some(replacement) = value {
        list.extend_from_slice(entries);
        let target = holding.or(first);
        let mut updated = target.and_then(|i| attr_table(doc, &entries[i])).and_then(|v| v.as_dict().cloned()).unwrap_or_default();
        updated.set("O", Object::name("Table"));
        updated.set(key.to_vec(), replacement);
        if let Some(index) = target {
            list[index] = Object::Dict(updated);
        } else {
            list.push(Object::Dict(updated));
        }
    } else {
        holding?;
        let mut iter = entries.iter().peekable();
        while let Some(item) = iter.next() {
            if let Some(v) = attr_table(doc, item)
                && let Some(mut table) = v.as_dict().filter(|attrs| attrs.contains(key)).cloned()
            {
                table.remove(key);
                if table.iter().any(|(k, _)| k.as_slice() != b"O") {
                    list.push(Object::Dict(table));
                } else if iter.peek().is_some_and(|r| doc.resolve(r).as_int().is_some()) {
                    iter.next();
                }
            } else {
                list.push(item.clone());
            }
        }
    }
    Some(match list.len() {
        0 => Object::Null,
        1 if array.is_none() => list.remove(0),
        _ => Object::Array(list),
    })
}
pub fn set_tag_property(doc: &mut Document, object: ObjRef, property: TagProperty, value: Option<&str>) -> Result<(), TagError> {
    let d = alt::elements(doc).into_iter().find_map(|e| (e.object == object).then_some(e.dict)).ok_or(NotATag(object))?;
    let text = value.filter(|s| !s.is_empty());
    if text.is_some_and(|s| s.len() > 65536) {
        return Err(TooLong);
    }
    let key = property.key();
    let (field, object_value) = match property {
        TagProperty::Type => {
            let Some(name) = text.filter(|s| s.len() <= 127 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b":._-".contains(&b))) else {
                return Err(InvalidType);
            };
            (key, Object::name(name))
        }
        TagProperty::Summary | TagProperty::Scope => {
            let (label, owner) = if property == TagProperty::Scope { ("scope", "TH") } else { ("summary", "Table") };
            let roles = alt::tree_root(doc).and_then(|tree| get(doc, &tree, b"RoleMap")).and_then(|o| o.as_dict().cloned()).unwrap_or_default();
            let name = get(doc, &d, b"S");
            let standard = alt::standard(doc, &roles, name.as_deref().and_then(Object::as_name).unwrap_or_default());
            if standard != owner.as_bytes() {
                return Err(WrongTagType(label, owner));
            }
            let edit = match (text, property) {
                (Some(s @ ("Row" | "Column" | "Both")), TagProperty::Scope) => Some(Object::name(s)),
                (Some(_), TagProperty::Scope) => return Err(InvalidScope),
                (Some(s), _) => Some(Object::String(PdfString::text(s))),
                _ => None,
            };
            let Some(result) = change_attributes(doc, &d, key, edit) else { return Ok(()) };
            (&b"A"[..], result)
        }
        _ => (key, text.map_or(Object::Null, |s| Object::String(PdfString::text(s)))),
    };
    doc.update_dict(object, |attrs| {
        if matches!(object_value, Object::Null) {
            attrs.remove(field);
        } else {
            attrs.set(field.to_vec(), object_value);
        }
    })?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn pdf(bodies: &[String]) -> Document {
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
        out.extend_from_slice(format!("trailer << /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).as_bytes());
        Document::open(Arc::new(out)).unwrap()
    }

    #[test]
    fn tag_content_and_table_attributes_resolve_indirect_entries() {
        let content = "/P << /MCID 0 >> BDC BT /F1 12 Tf (Hello) Tj ET EMC /P << /MCID 1 >> BDC BT /F1 12 Tf (World) Tj ET EMC";
        let doc = pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 5 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>".into(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
            "<< /Type /StructTreeRoot /K 6 0 R >>".into(),
            "<< /S /Document /P 5 0 R /K [7 0 R 8 0 R] >>".into(),
            "<< /S /Table /P 6 0 R /Pg 3 0 R /A << /O 11 0 R /Summary 12 0 R >> /K 9 0 R >>".into(),
            "<< /S /TH /P 6 0 R /Pg 3 0 R /A [ << /O 11 0 R /Scope 13 0 R >> 14 0 R ] /K 10 0 R >>".into(),
            "[15 0 R << /Type /MCR /MCID 16 0 R >>]".into(),
            "15 0 R".into(),
            "/Table".into(),
            "(Indirect summary)".into(),
            "/Column".into(),
            "1".into(),
            "0".into(),
            "1".into(),
        ]);
        let listed = tags(&doc);
        let table = listed.iter().find(|t| t.object == ObjRef::new(7, 0)).unwrap();
        let th = listed.iter().find(|t| t.object == ObjRef::new(8, 0)).unwrap();
        assert_eq!(table.summary.as_deref(), Some("Indirect summary"));
        assert_eq!(th.scope.as_deref(), Some("Column"));

        let table_marks = tag_content(&doc, ObjRef::new(7, 0)).unwrap();
        assert_eq!(
            table_marks,
            [TagContentItem { page: Some(0), mcid: 0, text: "Hello".into() }, TagContentItem { page: Some(0), mcid: 1, text: "World".into() },]
        );
        let th_marks = tag_content(&doc, ObjRef::new(8, 0)).unwrap();
        assert_eq!(th_marks, [TagContentItem { page: Some(0), mcid: 0, text: "Hello".into() }]);
    }

    #[test]
    fn move_tag_resolves_indirect_array_children_and_cycles() {
        let mut doc = pdf(&[
            "<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(),
            "<< /Type /StructTreeRoot /K 3 0 R >>".into(),
            "<< /S /Document /P 2 0 R /K 7 0 R >>".into(),
            "<< /S /P /P 3 0 R >>".into(),
            "<< /S /P /P 3 0 R >>".into(),
            "[4 0 R 6 0 R 5 0 R]".into(),
            "6 0 R".into(),
        ]);
        let first = ObjRef::new(4, 7);
        let second = ObjRef::new(5, 9);
        doc.set(first, (*doc.get(ObjRef::new(4, 0))).clone());
        doc.set(second, (*doc.get(ObjRef::new(5, 0))).clone());
        doc.set(ObjRef::new(6, 0), Object::Array(vec![Object::Ref(first), Object::Ref(ObjRef::new(6, 0)), Object::Ref(second)]));
        assert_eq!(tags(&doc).iter().map(|t| t.object).collect::<Vec<_>>(), [ObjRef::new(3, 0), first, second]);
        move_tag(&mut doc, second, first, TagPlacement::Before).unwrap();
        assert_eq!(tags(&doc).iter().map(|t| t.object).collect::<Vec<_>>(), [ObjRef::new(3, 0), second, first]);
    }

    #[test]
    fn tag_content_rejects_excessive_indirect_depth() {
        let mut doc =
            pdf(&["<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(), "<< /Type /StructTreeRoot /K 3 0 R >>".into(), "<< /S /P /P 2 0 R >>".into()]);
        let mut kid = doc.add(Object::Int(42));
        for _ in 0..128 {
            kid = doc.add(Object::Ref(kid));
        }
        doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"K".to_vec(), Object::Ref(kid))).unwrap();
        assert_eq!(tag_content(&doc, ObjRef::new(3, 0)).unwrap().iter().map(|m| m.mcid).collect::<Vec<_>>(), [42]);
        for _ in 0..1024 {
            kid = doc.add(Object::Ref(kid));
        }
        doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"K".to_vec(), Object::Ref(kid))).unwrap();
        assert_eq!(tag_content(&doc, ObjRef::new(3, 0)), Err(TagError::ContentLimit));
    }

    #[test]
    fn tag_content_rejects_excessive_mark_count() {
        let mut doc =
            pdf(&["<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(), "<< /Type /StructTreeRoot /K 3 0 R >>".into(), "<< /S /P /P 2 0 R >>".into()]);
        doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"K".to_vec(), Object::Array(vec![Object::Int(1); 65_537]))).unwrap();
        assert_eq!(tag_content(&doc, ObjRef::new(3, 0)), Err(TagError::ContentLimit));
    }

    #[test]
    fn tag_content_accepts_full_mark_limit() {
        let mut doc =
            pdf(&["<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(), "<< /Type /StructTreeRoot /K 3 0 R >>".into(), "<< /S /P /P 2 0 R >>".into()]);
        doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"K".to_vec(), Object::Array(vec![Object::Int(1); 65_536]))).unwrap();
        assert_eq!(tag_content(&doc, ObjRef::new(3, 0)).unwrap().len(), 65_536);
    }

    #[test]
    fn tag_content_skips_many_child_elements_without_spending_mark_budget() {
        let mut doc =
            pdf(&["<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(), "<< /Type /StructTreeRoot /K 3 0 R >>".into(), "<< /S /P /P 2 0 R >>".into()]);
        let mut kids = Vec::new();
        for _ in 0..33_000 {
            let mut child = Dict::new();
            child.set(b"S".to_vec(), Object::name("P"));
            kids.push(Object::Ref(doc.add(Object::Dict(child))));
        }
        kids.push(Object::Int(42));
        doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"K".to_vec(), Object::Array(kids))).unwrap();
        assert_eq!(tag_content(&doc, ObjRef::new(3, 0)).unwrap().iter().map(|m| m.mcid).collect::<Vec<_>>(), [42]);
    }

    #[test]
    fn tag_content_keeps_order_and_stops_indirect_cycles() {
        let doc = pdf(&[
            "<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(),
            "<< /Type /StructTreeRoot /K 3 0 R >>".into(),
            "<< /S /P /P 2 0 R /K 4 0 R >>".into(),
            "[1 5 0 R 4 0 R 3]".into(),
            "<< /Type /MCR /MCID 2 >>".into(),
        ]);
        assert_eq!(tag_content(&doc, ObjRef::new(3, 0)).unwrap().iter().map(|m| m.mcid).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn move_tag_rejects_non_sibling_tags_sharing_stale_parent_ref() {
        // 8 0 R is a child of 6 0 R, while 9 0 R is a child of 7 0 R, even though both point /P at 6 0 R.
        let mut doc = pdf(&[
            "<< /Type /Catalog /StructTreeRoot 2 0 R >>".into(),
            "<< /Type /StructTreeRoot /K 3 0 R >>".into(),
            "<< /S /Document /P 2 0 R /K [6 0 R 7 0 R] >>".into(),
            "<< /S /P >>".into(),
            "<< /S /P >>".into(),
            "<< /S /Sect /P 3 0 R /K [8 0 R 9 0 R] >>".into(),
            "<< /S /Sect /P 3 0 R /K [9 0 R] >>".into(),
            "<< /S /P /P 6 0 R >>".into(),
            "<< /S /P /P 6 0 R >>".into(),
        ]);
        // Give 6 0 R only [8 0 R] in the reachable tree, and put [8 0 R 9 0 R] on an unreachable object 4 0 R.
        doc.update_dict(ObjRef::new(6, 0), |d| d.set(b"K".to_vec(), Object::Array(vec![Object::Ref(ObjRef::new(8, 0))]))).unwrap();
        doc.update_dict(ObjRef::new(4, 0), |d| {
            d.set(b"K".to_vec(), Object::Array(vec![Object::Ref(ObjRef::new(8, 0)), Object::Ref(ObjRef::new(9, 0))]));
        })
        .unwrap();
        doc.update_dict(ObjRef::new(8, 0), |d| d.set(b"P".to_vec(), Object::Ref(ObjRef::new(4, 0)))).unwrap();
        doc.update_dict(ObjRef::new(9, 0), |d| d.set(b"P".to_vec(), Object::Ref(ObjRef::new(4, 0)))).unwrap();
        assert_eq!(move_tag(&mut doc, ObjRef::new(9, 0), ObjRef::new(8, 0), TagPlacement::Before), Err(TagError::NotSiblings));
    }
}
