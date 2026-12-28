//! Convert layout-only tables without changing shared attributes.
use std::collections::HashSet;

use craft_pdf::cos::{CosError, Dict, Document, ObjRef, Object};

use crate::alt;

const MAX_ELEMENTS: usize = 100_000;
const MAX_DEPTH: usize = 256;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum LayoutTableError {
    #[error("object {0} is not a reachable indirect structure tag")]
    NotATag(ObjRef),
    #[error("the tag is not a table")]
    NotATable,
    #[error("the table has too many tags, or tags nested too deeply")]
    TooLarge,
    #[error(transparent)]
    Cos(#[from] CosError),
}

fn strip(doc: &Document, d: &mut Dict) {
    let Some(entry) = d.get(b"A") else { return };
    let is_table = |o: &Object| o.as_dict().and_then(|a| a.get(b"O")).is_some_and(|k| doc.resolve(k).as_name() == Some(b"Table"));
    let attrs = doc.resolve(entry);
    if is_table(&attrs) {
        d.remove(b"A");
        return;
    }
    let Some(items) = attrs.as_array() else { return };
    let mut keep = Vec::new();
    let mut omit = false;
    for item in items {
        let actual = doc.resolve(item);
        if actual.as_int().is_none() {
            omit = is_table(&actual);
        }
        if !omit {
            keep.push(item.clone());
        }
    }
    if keep.len() == items.len() {
        return;
    }
    if keep.is_empty() {
        d.remove(b"A");
    } else {
        d.set("A", Object::Array(keep));
    }
}
struct Conversion<'a> {
    doc: &'a Document,
    aliases: Dict,
    visited: HashSet<ObjRef>,
    waiting: Vec<ObjRef>,
    changed: usize,
    remaining: usize,
}
impl Conversion<'_> {
    fn descend(&mut self, kid: &mut Object, depth: usize) -> Result<bool, LayoutTableError> {
        if depth > MAX_DEPTH || self.remaining == 0 {
            return Err(LayoutTableError::TooLarge);
        }
        self.remaining -= 1;
        match kid {
            Object::Dict(d) if d.contains(b"S") => {
                self.block(d, depth, false)?;
                Ok(true)
            }
            Object::Ref(key) => {
                let object = self.doc.get(*key);
                if object.as_dict().is_some_and(|d| d.contains(b"S")) {
                    if self.visited.insert(*key) {
                        self.waiting.push(*key);
                    }
                    return Ok(true);
                }
                if let Object::Array(items) = object.as_ref() {
                    if items.len() > self.remaining {
                        return Err(LayoutTableError::TooLarge);
                    }
                    let mut copy = Object::Array(items.clone());
                    let count = self.changed;
                    let tagged = self.descend(&mut copy, depth + 1)?;
                    if self.changed != count {
                        *kid = copy;
                    }
                    return Ok(tagged);
                }
                Ok(false)
            }
            Object::Array(items) => {
                let mut nested = false;
                for item in items {
                    nested |= self.descend(item, depth + 1)?;
                }
                Ok(nested)
            }
            _ => Ok(false),
        }
    }
    fn block(&mut self, tag: &mut Dict, depth: usize, root: bool) -> Result<bool, LayoutTableError> {
        let Some(role) = tag.name(b"S") else { return Ok(false) };
        let role = alt::standard(self.doc, &self.aliases, role);
        if root && role != b"Table" {
            return Err(LayoutTableError::NotATable);
        }
        let leaf = match role.as_slice() {
            b"Table" if root => false,
            b"TR" | b"THead" | b"TBody" | b"TFoot" => false,
            b"TD" | b"TH" | b"Caption" => true,
            _ => return Ok(false),
        };
        let nested = if let Some(child) = tag.get_mut(b"K") { self.descend(child, depth + 1)? } else { false };
        tag.set("S", Object::name(if leaf && !nested { "P" } else { "Div" }));
        strip(self.doc, tag);
        self.changed += 1;
        Ok(true)
    }
}
pub fn layout_table_to_blocks(doc: &mut Document, table: ObjRef) -> Result<usize, LayoutTableError> {
    if !alt::elements(doc).iter().any(|t| t.object == table) {
        return Err(LayoutTableError::NotATag(table));
    }
    let aliases = alt::tree_root(doc).and_then(|d| doc.dict(d.get(b"RoleMap")?)).unwrap_or_default();
    let mut converter = Conversion { doc, aliases, visited: HashSet::from([table]), waiting: vec![table], remaining: MAX_ELEMENTS * 8, changed: 0 };
    let mut staged = Vec::new();
    while let Some(id) = converter.waiting.pop() {
        if converter.visited.len() > MAX_ELEMENTS {
            return Err(LayoutTableError::TooLarge);
        }
        let Some(mut tag) = doc.get(id).as_dict().cloned() else { continue };
        if converter.block(&mut tag, 0, id == table)? {
            staged.push((id, tag));
        } else if id == table {
            return Err(LayoutTableError::NotATable);
        }
    }
    let count = converter.changed;
    for (id, tag) in staged {
        doc.set(id, Object::Dict(tag));
    }
    Ok(count)
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_pdf::cos::{Document, ObjRef, Object};

    use super::*;

    /// A tagged document: the catalog (1), the structure tree root (2, `root` its other entries)
    /// over the Document element (3), then `objects` from 4 on.
    fn doc(root: &str, objects: &[&str]) -> Document {
        let mut bodies = vec!["<< /Type /Catalog /StructTreeRoot 2 0 R >>".to_string(), format!("<< /Type /StructTreeRoot /K 3 0 R {root} >>")];
        bodies.extend(objects.iter().map(|s| s.to_string()));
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

    fn r(n: u32) -> ObjRef {
        ObjRef::new(n, 0)
    }

    fn dict(doc: &Document, n: u32) -> Dict {
        doc.get(r(n)).as_dict().cloned().unwrap()
    }

    fn ty(doc: &Document, n: u32) -> Vec<u8> {
        dict(doc, n).name(b"S").unwrap().to_vec()
    }

    #[test]
    fn a_label_and_value_table_becomes_divs_and_paragraphs() {
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R] >>",
                // 4: the table, with a layout attribute and a summary (revision 1).
                "<< /S /Table /K [5 0 R 8 0 R] /A [ << /O /Layout /Placement /Block >> << /O /Table /Summary (s) >> 1 ] >>",
                "<< /S /TR /K [6 0 R 7 0 R] >>",
                "<< /S /TH /K 0 /A << /O /Table /Scope /Row >> >>",
                "<< /S /TD /K 1 >>",
                "<< /S /TR /K [9 0 R 10 0 R] >>",
                "<< /S /TD /K 2 >>",
                "<< /S /TD /K 3 /A [ << /O /Table /ColSpan 1 >> << /O /Layout /TextAlign /End >> ] >>",
            ],
        );
        let before: Vec<ObjRef> = crate::tags(&d).iter().map(|t| t.object).collect();
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(7));
        for (n, want) in [(4, "Div"), (5, "Div"), (6, "P"), (7, "P"), (8, "Div"), (9, "P"), (10, "P")] {
            assert_eq!(ty(&d, n), want.as_bytes(), "object {n}");
        }
        // The content and the order stay; Table attributes go, layout ones stay.
        assert_eq!(crate::tags(&d).iter().map(|t| t.object).collect::<Vec<_>>(), before);
        assert_eq!(dict(&d, 6).get(b"K"), Some(&Object::Int(0)));
        assert_eq!(dict(&d, 6).get(b"A"), None);
        let Some(Object::Array(a)) = dict(&d, 4).get(b"A").cloned() else { panic!("{:?}", dict(&d, 4)) };
        assert_eq!(a.len(), 1, "the summary and its revision number go: {a:?}");
        assert_eq!(a[0].as_dict().and_then(|x| x.name(b"O")), Some(&b"Layout"[..]));
        let Some(Object::Array(a)) = dict(&d, 10).get(b"A").cloned() else { panic!() };
        assert_eq!(a.len(), 1);
    }

    #[test]
    fn what_the_cells_hold_stays_and_a_table_in_a_cell_stays_a_table() {
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R] >>",
                "<< /S /Table /K [5 0 R] >>",
                "<< /S /TR /K [6 0 R 7 0 R] >>",
                // 6: a cell holding a paragraph; 7: a cell holding a table of its own.
                "<< /S /TD /K [8 0 R] >>",
                "<< /S /TD /K [9 0 R] >>",
                "<< /S /P /K 0 >>",
                "<< /S /Table /K [10 0 R] >>",
                "<< /S /TR /K [11 0 R] >>",
                "<< /S /TD /K 1 >>",
            ],
        );
        layout_table_to_blocks(&mut d, r(4)).unwrap();
        for (n, want) in [(4, "Div"), (5, "Div"), (6, "Div"), (7, "Div"), (8, "P"), (9, "Table"), (10, "TR"), (11, "TD")] {
            assert_eq!(ty(&d, n), want.as_bytes(), "object {n}");
        }
    }

    #[test]
    fn direct_rows_and_cells_are_converted_in_place() {
        let mut d = doc(
            "/RoleMap << /Grid /Table /Row /TR >>",
            &[
                "<< /S /Document /K [4 0 R] >>",
                "<< /S /Grid /K [ << /S /Row /K [ << /S /TD /K 0 >> << /S /TD /K [5 0 R] >> ] >> ] >>",
                "<< /S /Span /K 1 >>",
            ],
        );
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(4));
        let table = dict(&d, 4);
        assert_eq!(table.name(b"S"), Some(&b"Div"[..]), "the role map makes /Grid a table");
        let Some(Object::Array(rows)) = table.get(b"K").cloned() else { panic!() };
        let row = rows[0].as_dict().unwrap();
        assert_eq!(row.name(b"S"), Some(&b"Div"[..]));
        let Some(Object::Array(cells)) = row.get(b"K").cloned() else { panic!() };
        assert_eq!(cells[0].as_dict().and_then(|c| c.name(b"S")), Some(&b"P"[..]));
        assert_eq!(cells[1].as_dict().and_then(|c| c.name(b"S")), Some(&b"Div"[..]), "it holds a Span tag");
        assert_eq!(ty(&d, 5), b"Span");
    }

    #[test]
    fn only_a_reachable_table_is_changed() {
        let mut d = doc("", &["<< /S /Document /K [4 0 R] >>", "<< /S /P /K 0 >>", "<< /S /Table >>"]);
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Err(LayoutTableError::NotATable));
        assert_eq!(layout_table_to_blocks(&mut d, r(5)), Err(LayoutTableError::NotATag(r(5))), "not in the structure tree");
        assert_eq!(layout_table_to_blocks(&mut d, ObjRef::new(4, 1)), Err(LayoutTableError::NotATag(ObjRef::new(4, 1))));
        assert_eq!(ty(&d, 5), b"Table");
    }

    #[test]
    fn a_single_child_written_as_a_reference_stays_its_own_object() {
        // /K 5 0 R: the table's one row, the row's one cell; 8: a row whose cells are an indirect
        // array (object 9) holding a direct cell and a reference.
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R 7 0 R] >>",
                "<< /S /Table /K 5 0 R >>",
                "<< /S /TR /K 6 0 R >>",
                "<< /S /TD /K 0 >>",
                "<< /S /Table /K 8 0 R >>",
                "<< /S /TR /K 9 0 R >>",
                "[ << /S /TD /K 1 >> 10 0 R ]",
                "<< /S /TD /K 2 >>",
            ],
        );
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(3));
        assert_eq!(dict(&d, 4).get(b"K"), Some(&Object::Ref(r(5))), "the row stays a reference");
        assert_eq!(dict(&d, 5).get(b"K"), Some(&Object::Ref(r(6))));
        for (n, want) in [(4, "Div"), (5, "Div"), (6, "P")] {
            assert_eq!(ty(&d, n), want.as_bytes(), "object {n}");
        }
        assert!(crate::tags(&d).iter().any(|t| t.object == r(6)), "the cell is still listed");
        assert_eq!(layout_table_to_blocks(&mut d, r(7)), Ok(4));
        let Some(Object::Array(cells)) = dict(&d, 8).get(b"K").cloned() else { panic!("{:?}", dict(&d, 8)) };
        assert_eq!(cells[0].as_dict().and_then(|c| c.name(b"S")), Some(&b"P"[..]));
        assert_eq!(cells[1], Object::Ref(r(10)));
        assert_eq!(ty(&d, 10), b"P");
    }

    #[test]
    fn rows_that_point_at_each_other_end() {
        // A row listed twice and a cell that lists its own row: each is converted once.
        let mut d =
            doc("", &["<< /S /Document /K [4 0 R] >>", "<< /S /Table /K [5 0 R 5 0 R] >>", "<< /S /TR /K [6 0 R] >>", "<< /S /TD /K [5 0 R] >>"]);
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(3));
        assert_eq!((ty(&d, 5), ty(&d, 6)), (b"Div".to_vec(), b"Div".to_vec()));
    }
}
