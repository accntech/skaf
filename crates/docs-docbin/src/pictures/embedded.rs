//! Repackage only the compound storage selected by an embedded Word field.
//! The resulting bytes are retained as a document attachment.
use skaf_docs_compound::{CompoundFile, EntryKind, Writer};
use skaf_docs_model::graphic::{Embedded, EmbeddedRef};

pub(super) const MAX_OBJECTS: usize = 1024;
pub(super) const MAX_BYTES: usize = 96 << 20;
const MAX_OBJECT_BYTES: usize = 24 << 20;
const MAX_MEMBERS: usize = 512;
const MAX_DEPTH: usize = 16;
const OLE_RELATION: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject";
const INLINE_PREVIEW: &str = "<v:shape><v:imagedata/></v:shape>";
const FLOATING_PREVIEW: &str = "<w:drawing/>";

pub(super) fn attachment(file: &CompoundFile<'_>, id: i32, budget: usize) -> Option<Vec<u8>> {
    let storage = file.find(&format!("ObjectPool/_{id}")).ok()?;
    let object = file.entry(storage)?;
    if object.kind != EntryKind::Storage || object.children.is_empty() {
        return None;
    }
    let mut writer = Writer::default();
    writer.set_clsid(Writer::ROOT, object.clsid);
    let quota = budget.min(MAX_OBJECT_BYTES);
    let mut remaining = quota;
    let mut entries = 0;
    let mut pending = vec![(object.children.iter(), Writer::ROOT)];
    while !pending.is_empty() {
        let depth = pending.len();
        let (children, parent) = pending.last_mut()?;
        let Some(&id) = children.next() else {
            pending.pop();
            continue;
        };
        entries += 1;
        if entries > MAX_MEMBERS {
            return None;
        }
        let entry = file.entry(id)?;
        match entry.kind {
            EntryKind::Storage if depth < MAX_DEPTH => {
                let path = writer.storage(*parent, &entry.name, entry.clsid).ok()?;
                pending.push((entry.children.iter(), path));
            }
            EntryKind::Stream => {
                remaining = remaining.checked_sub(entry.size.try_into().ok()?)?;
                let stream = file.read_capped(id, entry.size).ok()?;
                writer.stream(*parent, &entry.name, stream).ok()?;
            }
            _ => return None,
        }
    }
    let bytes = writer.try_finish().ok()?;
    (bytes.len() <= quota).then_some(bytes)
}

pub(super) fn object(program: &str, path: String, floating: bool) -> Option<Embedded> {
    if program.is_empty() || program.len() > 256 || !program.bytes().all(|value| value.is_ascii_alphanumeric() || matches!(value, b'.' | b'_' | b'-'))
    {
        return None;
    }
    let preview = if floating { FLOATING_PREVIEW } else { INLINE_PREVIEW };
    Some(Embedded::new(
        format!(
            "<w:object xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
             xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:v=\"urn:schemas-microsoft-com:vml\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
             {preview}<o:OLEObject Type=\"Embed\" ProgID=\"{program}\" DrawAspect=\"Content\" r:id=\"rId1\"/></w:object>"
        ),
        vec![EmbeddedRef::new("rId1".into(), OLE_RELATION.into(), path, false)],
    ))
}

pub(super) fn with_floating_preview(source: &Embedded) -> Option<Embedded> {
    if !source.xml().contains(INLINE_PREVIEW) {
        return None;
    }
    Some(Embedded::new(source.xml().replacen(INLINE_PREVIEW, FLOATING_PREVIEW, 1), source.refs.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_only_the_referenced_storage_with_its_class() {
        let mut input = Writer::default();
        let pool = input.storage(Writer::ROOT, "ObjectPool", [0; 16]).unwrap();
        let class = [42; 16];
        let object = input.storage(pool, "_12", class).unwrap();
        input.stream(object, "Workbook", vec![5, 6]).unwrap();
        let sibling = input.storage(pool, "_42", [0; 16]).unwrap();
        input.stream(sibling, "Private", vec![7]).unwrap();
        let payload = input.try_finish().unwrap();
        let doc = CompoundFile::open(&payload).unwrap();
        let retained = attachment(&doc, 12, MAX_OBJECT_BYTES).unwrap();
        let object = CompoundFile::open(&retained).unwrap();
        assert_eq!(object.root().clsid, class);
        assert_eq!(object.read_path("Workbook").unwrap(), [5, 6]);
        assert!(object.find("Private").is_err());
        assert!(attachment(&doc, 77, MAX_OBJECT_BYTES).is_none());
        assert!(attachment(&doc, 12, 1).is_none());
        assert!(super::object("Unsupported<script>", "a".into(), false).is_none());
    }
}
