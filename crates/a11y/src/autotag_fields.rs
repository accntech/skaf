//! Add untagged form widgets to a flat structure parent tree.
use craft_pdf::cos::{Dict, Document, ObjRef, Object};
use std::collections::HashSet;

fn widgets(doc: &Document) -> Vec<(ObjRef, ObjRef)> {
    let mut found = Vec::new();
    let mut arrays = HashSet::new();
    let mut seen = HashSet::new();
    for page in baya_pdf_model::pages(doc) {
        let Some(list) = page.dict.get(b"Annots") else { continue };
        if let Some(id) = list.as_ref()
            && !arrays.insert(id)
        {
            continue;
        }
        let resolved = doc.resolve(list);
        let Some(items) = resolved.as_array() else { continue };
        for id in items.iter().filter_map(Object::as_ref) {
            if !seen.insert(id) {
                continue;
            }
            let obj = doc.get(id);
            let Some(d) = obj.as_dict() else { continue };
            if d.get(b"Subtype").is_some_and(|s| doc.resolve(s).as_name() == Some(b"Widget"))
                && !d.get(b"StructParent").and_then(|v| doc.resolve(v).as_int()).is_some_and(|i| i >= 0)
            {
                found.push((page.obj, id));
            }
        }
    }
    found
}
struct Tree {
    root: ObjRef,
    body: ObjRef,
    parent: ObjRef,
    entries: Vec<Object>,
    children: Vec<Object>,
    first: i64,
}
impl Tree {
    fn read(doc: &Document, root: ObjRef) -> Result<Self, String> {
        let root_obj = doc.get(root);
        let attrs = root_obj.as_dict().ok_or("the structure tree root is invalid")?;
        let body = attrs
            .get(b"K")
            .and_then(|entry| {
                let target = doc.resolve(entry);
                match target.as_ref() {
                    Object::Dict(_) => entry.as_ref(),
                    Object::Array(kids) if kids.len() == 1 => kids[0].as_ref(),
                    _ => None,
                }
            })
            .ok_or("the structure tree root K must be an indirect reference")?;
        let body_obj = doc.get(body);
        let main = body_obj
            .as_dict()
            .filter(|d| d.get(b"S").is_some_and(|s| doc.resolve(s).as_name() == Some(b"Document")))
            .ok_or("the structure tree root must point directly to a Document element")?;
        let mut children = Vec::new();
        if let Some(kid) = main.get(b"K") {
            match doc.resolve(kid).as_ref() {
                Object::Array(list) => children.extend_from_slice(list),
                Object::Null => (),
                _ => children.push(kid.clone()),
            }
        }
        let parent = attrs.reference(b"ParentTree").ok_or("the structure parent tree must be an indirect reference")?;
        let number_tree = doc.get(parent);
        let nums = number_tree.as_dict().ok_or("the structure parent tree is invalid")?.get(b"Nums").map(|v| doc.resolve(v));
        let entries = nums.as_deref().and_then(Object::as_array).ok_or("the structure parent tree must use a direct Nums array")?;
        if !entries.len().is_multiple_of(2) {
            return Err("the structure parent tree has an odd number of entries".into());
        }
        let mut first = match attrs.get(b"ParentTreeNextKey").map(|v| doc.resolve(v)).as_deref() {
            None | Some(Object::Null) => 0,
            Some(v) => v.as_int().ok_or("the structure parent tree next key is invalid")?,
        };
        if first < 0 {
            return Err("the structure parent tree next key is negative".into());
        }
        for object in entries.iter().step_by(2) {
            let key = doc.resolve(object).as_int().ok_or("the structure parent tree has a non-integer key")?;
            if key < 0 {
                return Err("the structure parent tree has a negative key".into());
            }
            first = first.max(key.checked_add(1).ok_or("the structure parent tree has no available key")?);
        }
        Ok(Self { root, body, parent, entries: entries.clone(), children, first })
    }
    fn create(doc: &mut Document) -> Self {
        let parent = doc.add(Object::Dict(Dict::new()));
        let root = doc.add(Object::Dict(Dict::new()));
        let mut body = Dict::new();
        body.set("S", Object::name("Document"));
        body.set("P", Object::Ref(root));
        let body = doc.add(Object::Dict(body));
        let mut tree = Dict::new();
        tree.set("Type", Object::name("StructTreeRoot"));
        tree.set("K", Object::Ref(body));
        tree.set("ParentTree", Object::Ref(parent));
        doc.set(root, Object::Dict(tree));
        Self { root, body, parent, entries: vec![], children: vec![], first: 0 }
    }
}
fn set(doc: &mut Document, id: ObjRef, key: &str, value: Object) -> Result<(), String> {
    doc.update_dict(id, |d| d.set(key.as_bytes().to_vec(), value)).map_err(|e| e.to_string())
}
pub fn tag_form_fields(doc: &mut Document) -> Result<usize, String> {
    let root = doc.root().ok_or("the PDF has no catalog")?;
    let value = doc.get(root);
    let catalog = value.as_dict().ok_or("the PDF catalog is invalid")?;
    let present = |key: &[u8]| catalog.get(key).filter(|v| !matches!(doc.resolve(v).as_ref(), Object::Null));
    present(b"AcroForm").ok_or("the PDF has no AcroForm fields")?;
    let targets = widgets(doc);
    if targets.is_empty() {
        return Err("the AcroForm has no untagged page widgets".into());
    }
    let count = i64::try_from(targets.len()).map_err(|_| "too many form widgets")?;
    let mut mark = catalog.get(b"MarkInfo").and_then(|v| doc.dict(v)).unwrap_or_default();
    let existing = present(b"StructTreeRoot")
        .map(|obj| Tree::read(doc, obj.as_ref().ok_or("the structure tree root must be an indirect reference")?))
        .transpose()?;
    let mut tree = existing.unwrap_or_else(|| Tree::create(doc));
    let next = tree.first.checked_add(count).ok_or("the structure parent tree has no available next key")?;
    tree.children.reserve(targets.len());
    for (key, &(page, id)) in (tree.first..next).zip(&targets) {
        let mut child = Dict::new();
        child.set("Type", Object::name("OBJR"));
        child.set("Pg", Object::Ref(page));
        child.set("Obj", Object::Ref(id));
        let mut holder = Dict::new();
        holder.set("S", Object::name("Form"));
        holder.set("Pg", Object::Ref(page));
        holder.set("P", Object::Ref(tree.body));
        holder.set("K", Object::Dict(child));
        let element = doc.add(Object::Dict(holder));
        set(doc, id, "StructParent", Object::Int(key))?;
        tree.children.push(Object::Ref(element));
        tree.entries.push(Object::Int(key));
        tree.entries.push(Object::Ref(element));
    }
    set(doc, tree.body, "K", Object::Array(tree.children))?;
    set(doc, tree.parent, "Nums", Object::Array(tree.entries))?;
    set(doc, tree.root, "ParentTreeNextKey", Object::Int(next))?;
    mark.set("Marked", Object::Bool(true));
    set(doc, root, "MarkInfo", Object::Dict(mark))?;
    set(doc, root, "StructTreeRoot", Object::Ref(tree.root))?;
    Ok(targets.len())
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tags;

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

    fn existing_tree(next: &str) -> Document {
        pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> /StructTreeRoot 5 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".into(),
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /Rect [20 60 120 80] >>".into(),
            format!("<< /Type /StructTreeRoot /K 6 0 R /ParentTree 7 0 R {next} >>"),
            "<< /S /Document /P 5 0 R /K [] >>".into(),
            "<< /Nums [7 []] >>".into(),
            "null".into(),
        ])
    }

    #[test]
    fn extending_tree_creates_missing_next_key() {
        for next in ["", "/ParentTreeNextKey null", "/ParentTreeNextKey 8 0 R"] {
            let mut doc = existing_tree(next);
            assert_eq!(tag_form_fields(&mut doc).unwrap(), 1);
            assert_eq!(doc.get(ObjRef::new(4, 0)).as_dict().unwrap().int(b"StructParent"), Some(8));
            assert_eq!(doc.get(ObjRef::new(5, 0)).as_dict().unwrap().int(b"ParentTreeNextKey"), Some(9));
        }
    }

    #[test]
    fn exhausted_next_key_rejects_before_mutation() {
        let mut doc = existing_tree(&format!("/ParentTreeNextKey {}", i64::MAX));
        let before = doc.get(ObjRef::new(4, 0));
        let objects = doc.object_numbers().len();
        assert!(tag_form_fields(&mut doc).is_err());
        assert_eq!(doc.get(ObjRef::new(4, 0)), before);
        assert_eq!(doc.object_numbers().len(), objects);
    }

    #[test]
    fn extends_existing_tree_with_array_root_k_indirect_document_kids_and_indirect_nums_keys() {
        let mut doc = pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] >> /MarkInfo << /Marked true >> /StructTreeRoot 6 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [5 0 R] /StructParents 0 >>".into(),
            "<< /Length 0 >>\nstream\n\nendstream".into(),
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /Rect [20 60 120 80] /StructParent null >>".into(),
            "<< /Type /StructTreeRoot /K [7 0 R] /ParentTree 8 0 R /ParentTreeNextKey 5 >>".into(),
            "<< /S /Document /P 6 0 R /K 10 0 R >>".into(),
            "<< /Nums [11 0 R [9 0 R]] >>".into(),
            "<< /S /P /P 7 0 R /Pg 3 0 R /K 0 >>".into(),
            "[9 0 R]".into(),
            "0".into(),
        ]);
        assert_eq!(tag_form_fields(&mut doc).unwrap(), 1);
        // Existing paragraph (9 0 R) and new Form tag remain flat siblings under /Document (7 0 R).
        let doc_k = doc.get(ObjRef::new(7, 0)).as_dict().unwrap().get(b"K").unwrap().as_array().unwrap().clone();
        assert_eq!(doc_k.len(), 2);
        assert_eq!(doc_k[0].as_ref(), Some(ObjRef::new(9, 0)));
        let listed: Vec<_> = tags(&doc).into_iter().map(|t| t.kind).collect();
        assert_eq!(listed, ["Document", "P", "Form"]);
        // Widget got key 5 from /ParentTreeNextKey, and /ParentTreeNextKey advanced to 6.
        assert_eq!(doc.get(ObjRef::new(5, 0)).as_dict().unwrap().int(b"StructParent"), Some(5));
        assert_eq!(doc.get(ObjRef::new(6, 0)).as_dict().unwrap().int(b"ParentTreeNextKey"), Some(6));
    }
}
