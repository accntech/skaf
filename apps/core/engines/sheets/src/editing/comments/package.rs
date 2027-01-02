//! Package parts staged by comment edits and linked during workbook save.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use opc::LazyPackage;
use xml_tree::{Canonical, El, Local, Node};

use super::{Error, NAMESPACE, encode_part, qualified, read_part, related_part};
use crate::editing::{Coord, NAMES, grid};

const SHEET_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const SHEET_REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const VML_NS: &str = "urn:schemas-microsoft-com:vml";
const OFFICE_NS: &str = "urn:schemas-microsoft-com:office:office";
const EXCEL_NS: &str = "urn:schemas-microsoft-com:office:excel";
const VML_TYPE: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const SHAPE_BLOCK: u64 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CommentPart {
    People,
    Thread,
    LegacyNote,
    NoteDrawing,
}

impl CommentPart {
    fn relation(self) -> &'static str {
        match self {
            Self::People => "person",
            Self::Thread => "threadedComment",
            Self::LegacyNote => "comments",
            Self::NoteDrawing => "vmlDrawing",
        }
    }

    fn relationship_type(self) -> String {
        let namespace = match self {
            Self::People | Self::Thread => {
                "http://schemas.microsoft.com/office/2017/10/relationships"
            }
            Self::LegacyNote | Self::NoteDrawing => SHEET_REL_NS,
        };
        format!("{namespace}/{}", self.relation())
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::People => "application/vnd.ms-excel.person+xml",
            Self::Thread => "application/vnd.ms-excel.threadedcomments+xml",
            Self::LegacyNote => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"
            }
            Self::NoteDrawing => VML_TYPE,
        }
    }

    fn stem(self) -> &'static str {
        match self {
            Self::People => "xl/persons/skaf-people",
            Self::Thread => "xl/threadedComments/skaf-thread",
            Self::LegacyNote => "xl/skaf-notes",
            Self::NoteDrawing => "xl/drawings/skaf-note-drawing",
        }
    }

    fn root(self) -> &'static str {
        match self {
            Self::People => "personList",
            Self::Thread => "ThreadedComments",
            Self::LegacyNote => "comments",
            Self::NoteDrawing => "xml",
        }
    }

    fn element(self) -> El {
        let el = El::new(self.root());
        match self {
            Self::People | Self::Thread => el.with_attr("xmlns", NAMESPACE),
            Self::LegacyNote => el.with_attr("xmlns", SHEET_NS),
            Self::NoteDrawing => vml_namespaces(el),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::editing) struct PartEdits {
    pub(super) bytes: BTreeMap<String, Arc<[u8]>>,
    links: BTreeMap<(String, CommentPart), String>,
}

impl PartEdits {
    pub(in crate::editing) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub(in crate::editing) fn snapshot_weight(&self) -> usize {
        self.bytes.values().map(|part| part.len() * 2).sum()
    }

    pub(in crate::editing) fn has_new_people(&self, workbook: &str) -> bool {
        self.links
            .contains_key(&(workbook.to_owned(), CommentPart::People))
    }

    pub(in crate::editing) fn extend(&mut self, changes: Self) {
        self.bytes.extend(changes.bytes);
        self.links.extend(changes.links);
    }

    pub(super) fn existing(&self, package: &mut LazyPackage<'_>, source: &str, kind: CommentPart) -> Result<Option<String>, Error> {
        if let Some(path) = self.links.get(&(source.to_owned(), kind)) {
            return Ok(Some(path.clone()));
        }
        let rels = package.rels(source)?;
        Ok(related_part(package, &rels, kind.relation()))
    }

    pub(super) fn open_or_create(
        &mut self,
        package: &mut LazyPackage<'_>,
        staged: &Self,
        source: &str,
        kind: CommentPart,
    ) -> Result<(String, El), Error> {
        let key = (source.to_owned(), kind);
        let rels = package.rels(source)?;
        if let Some(path) = staged
            .links
            .get(&key)
            .cloned()
            .or_else(|| related_part(package, &rels, kind.relation()))
        {
            let root = read_part(package, &path, staged)?;
            if !root.is(Local(kind.root())) {
                return Err(Error::Edit("A workbook comment part has invalid XML."));
            }
            return Ok((path, root));
        }
        if rels
            .list
            .iter()
            .any(|rel| rel.kind() == kind.relation() && !rel.external)
        {
            return Err(Error::Edit("A workbook comment part is missing."));
        }
        Ok(self.create_part(package, staged, source, kind))
    }

    fn create_part(
        &mut self,
        package: &LazyPackage<'_>,
        staged: &Self,
        source: &str,
        kind: CommentPart,
    ) -> (String, El) {
        // Only add relationships for new parts. Keep original part names and IDs.
        let extension = if kind == CommentPart::NoteDrawing {
            "vml"
        } else {
            "xml"
        };
        let path = (1..)
            .map(|index| format!("{}{index}.{extension}", kind.stem()))
            .find(|path| {
                !package.has(path)
                    && !staged.bytes.contains_key(path)
                    && !self.bytes.contains_key(path)
            })
            .expect("comment part filenames are unbounded");
        self.links.insert((source.to_owned(), kind), path.clone());
        (path, kind.element())
    }

    pub(super) fn add_note_shape(
        &mut self,
        package: &mut LazyPackage<'_>,
        staged: &Self,
        source: &str,
        position: Coord,
        notes: impl Iterator<Item = Coord>,
    ) -> Result<(), Error> {
        let kind = CommentPart::NoteDrawing;
        let (sheet, canonical) = crate::editing::trees(package, source)?;
        let namespace_attr = if sheet.prefix().is_empty() {
            "xmlns".to_owned()
        } else {
            format!("xmlns:{}", sheet.prefix())
        };
        if sheet.attr(&namespace_attr) != Some(SHEET_NS) {
            return Err(Error::Edit(
                "This worksheet does not support legacy note drawings.",
            ));
        }
        let key = (source.to_owned(), kind);
        let mut created = false;
        let (path, mut drawing) = if let Some(path) = staged.links.get(&key) {
            (path.clone(), read_part(package, path, staged)?)
        } else if let Some(reference) = canonical.child("x:legacyDrawing") {
            let rels = package.rels(source)?;
            let related = reference
                .attr("r:id")
                .and_then(|id| rels.by_id(id))
                .filter(|rel| rel.kind() == kind.relation() && !rel.external)
                .and_then(|rel| crate::editing::part_name(package, &rel.target))
                .ok_or(Error::Edit("The worksheet's legacy drawing is missing."))?;
            let root = read_part(package, &related, staged)?;
            (related, root)
        } else {
            created = true;
            self.create_part(package, staged, source, kind)
        };
        if !drawing.is("xml") || drawing.attr("xmlns").is_some_and(|ns| !ns.is_empty()) {
            return Err(Error::Edit("The worksheet has an invalid legacy drawing."));
        }
        let mut positions = if created {
            // Some workbooks store note text without a drawing. Create shapes
            // for those older notes too when attaching the first drawing.
            notes.collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        positions.insert(position);
        for position in drawing
            .find_all(Local("ClientData"))
            .filter_map(note_position)
        {
            positions.remove(&position);
        }
        if positions.is_empty() {
            return Ok(());
        }
        append_shapes(package, staged, &mut drawing, positions)?;
        self.set(path, &drawing)
    }

    pub(super) fn remove_note_shape(
        &mut self,
        package: &mut LazyPackage<'_>,
        staged: &Self,
        source: &str,
        position: Coord,
    ) -> Result<(), Error> {
        let (_, sheet) = crate::editing::trees(package, source)?;
        let existing = |package: &mut LazyPackage<'_>| -> Result<Option<String>, Error> {
            let Some(id) = sheet.child("x:legacyDrawing").and_then(|drawing| drawing.attr("r:id")) else { return Ok(None); };
            Ok(package.rels(source)?.by_id(id)
                .filter(|rel| rel.kind() == "vmlDrawing" && !rel.external)
                .and_then(|rel| crate::editing::part_name(package, &rel.target)))
        };
        let path = if let Some(path) = staged.links.get(&(source.to_owned(), CommentPart::NoteDrawing)) {
            Some(path.clone())
        } else { existing(package)? };
        let Some(path) = path else { return Ok(()); };
        let mut drawing = read_part(package, &path, staged)?;
        fn remove_shape(node: &mut El, position: Coord) {
            node.children.retain_mut(|child| {
                let Node::El(el) = child else { return true; };
                if el.is(Local("shape")) && el.child(Local("ClientData")).and_then(note_position) == Some(position) {
                    return false;
                }
                remove_shape(el, position);
                true
            });
        }
        remove_shape(&mut drawing, position);
        self.set(path, &drawing)
    }

    pub(super) fn existing_note_part(
        &self, package: &mut LazyPackage<'_>, source: &str,
    ) -> Result<Option<String>, Error> {
        let kind = CommentPart::LegacyNote;
        let rels = package.rels(source)?;
        Ok(self.links.get(&(source.to_owned(), kind)).cloned()
            .or_else(|| related_part(package, &rels, kind.relation())))
    }

    pub(super) fn set(&mut self, path: String, root: &El) -> Result<(), Error> {
        self.bytes.insert(path, encode_part(root)?);
        Ok(())
    }

    pub(in crate::editing) fn write_to_package(
        &self,
        package: &mut LazyPackage<'_>,
        replacements: &mut BTreeMap<String, Vec<u8>>,
        additions: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), Error> {
        for (path, content) in &self.bytes {
            if package.canonical(path).is_some() {
                replacements.insert(opc::normalize(path), content.to_vec());
            } else {
                additions.insert(path.clone(), content.to_vec());
            }
        }
        if self.links.is_empty() {
            return Ok(());
        }
        const REL_NS: &str = opc::NS_RELATIONSHIPS;
        const CT_NS: &str = opc::NS_CONTENT_TYPES;
        const CONTENT_TYPES: &str = "[Content_Types].xml";
        let mut types = editable_part(
            changed_bytes(package, replacements, additions, CONTENT_TYPES)?
                .ok_or(Error::Edit("Workbook package metadata is missing."))?,
            CONTENT_TYPES,
            "ct",
            CT_NS,
            "Types",
        )?;
        for ((source, kind), path) in &self.links {
            let rel_path = opc::rels_path(source);
            let mut rels = match changed_bytes(package, replacements, additions, &rel_path)? {
                Some(data) => editable_part(data, &rel_path, "pr", REL_NS, "Relationships")?,
                None => El::new("Relationships").with_attr("xmlns", REL_NS),
            };
            let id = (1..)
                .map(|index| format!("rIdSkafComment{index}"))
                .find(|id| {
                    !rels
                        .children(Local("Relationship"))
                        .any(|rel| rel.attr("Id") == Some(id))
                })
                .expect("relationship IDs are unbounded");
            let relation = El::new(qualified(&rels, "Relationship"))
                .with_attr("Id", &id)
                .with_attr("Type", kind.relationship_type())
                .with_attr("Target", format!("/{path}"));
            rels.push(relation);
            write_xml(package, replacements, additions, &rel_path, &rels);
            if *kind == CommentPart::NoteDrawing {
                let data = changed_bytes(package, replacements, additions, source)?
                    .ok_or(Error::Edit("The worksheet is missing."))?;
                let (mut sheet, canonical) = opc::editable_xml(source, &data, &NAMES)?;
                if !canonical.is("x:worksheet") || canonical.child("x:legacyDrawing").is_some() {
                    return Err(Error::Edit(
                        "The worksheet legacy drawing could not be attached.",
                    ));
                }
                attach_drawing(&mut sheet, &id);
                write_xml(package, replacements, additions, source, &sheet);
            }

            let part_name = format!("/{path}");
            if let Some(item) = types.elements_mut().find(|el| {
                el.is(Local("Override"))
                    && el
                        .attr("PartName")
                        .is_some_and(|name| name.eq_ignore_ascii_case(&part_name))
            }) {
                item.set_attr("ContentType", kind.content_type());
            } else {
                let item = El::new(qualified(&types, "Override"))
                    .with_attr("PartName", part_name)
                    .with_attr("ContentType", kind.content_type());
                types.push(item);
            }
        }
        replacements.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));
        Ok(())
    }
}

fn changed_bytes<'a>(
    package: &mut LazyPackage<'_>,
    replacements: &'a BTreeMap<String, Vec<u8>>,
    additions: &'a BTreeMap<String, Vec<u8>>,
    path: &str,
) -> Result<Option<Cow<'a, [u8]>>, Error> {
    if let Some(bytes) = replacements
        .get(&opc::normalize(path))
        .or_else(|| additions.get(path))
    {
        return Ok(Some(Cow::Borrowed(bytes)));
    }
    Ok(package.read(path)?.map(Cow::Owned))
}

fn write_xml(
    package: &LazyPackage<'_>,
    replacements: &mut BTreeMap<String, Vec<u8>>,
    additions: &mut BTreeMap<String, Vec<u8>>,
    path: &str,
    document: &El,
) {
    let bytes = opc::encode_xml(document);
    if package.has(path) {
        replacements.insert(opc::normalize(path), bytes);
    } else {
        additions.insert(path.to_owned(), bytes);
    }
}

fn editable_part(
    data: Cow<'_, [u8]>,
    path: &str,
    prefix: &str,
    namespace: &str,
    root: &str,
) -> Result<El, Error> {
    let names = [(prefix, namespace)];
    let (original, canonical) = opc::editable_xml(path, &data, &Canonical::new(&names))?;
    if !canonical.is(format!("{prefix}:{root}").as_str()) {
        return Err(Error::Edit("Workbook package metadata has invalid XML."));
    }
    Ok(original)
}

fn attach_drawing(sheet: &mut El, id: &str) {
    let drawing = El::new(qualified(sheet, "legacyDrawing"))
        .with_attr("xmlns:r", SHEET_REL_NS)
        .with_attr("r:id", id);
    let offset = sheet.children.iter().position(|node| {
        matches!(node, Node::El(el) if matches!(
            el.local(),
            "legacyDrawingHF" | "drawingHF" | "picture" | "oleObjects"
                | "controls" | "webPublishItems" | "tableParts" | "extLst"
        ))
    });
    sheet
        .children
        .insert(offset.unwrap_or(sheet.children.len()), drawing.into());
}

fn vml_namespaces(el: El) -> El {
    el.with_attr("xmlns:v", VML_NS)
        .with_attr("xmlns:o", OFFICE_NS)
        .with_attr("xmlns:x", EXCEL_NS)
}

fn note_position(client: &El) -> Option<Coord> {
    if client.attr("ObjectType") != Some("Note") {
        return None;
    }
    let row = client.child_text(Local("Row"))?.trim().parse().ok()?;
    let column = client.child_text(Local("Column"))?.trim().parse().ok()?;
    Some((row, column))
}

fn last_shape(drawing: &El) -> u64 {
    drawing
        .descendants()
        .flat_map(|el| &el.attrs)
        .filter(|(key, _)| matches!(key.rsplit(':').next(), Some("id" | "spid")))
        .filter_map(|(_, id)| id.strip_prefix("_x0000_s")?.parse().ok())
        .max()
        .unwrap_or(0)
}

fn shape_blocks(drawing: &El) -> BTreeSet<u64> {
    drawing
        .find_all(Local("idmap"))
        .filter_map(|map| map.attr("data"))
        .flat_map(|blocks| blocks.split(','))
        .filter_map(|block| block.trim().parse().ok())
        .collect()
}

fn next_shape_block(package: &mut LazyPackage<'_>, staged: &PartEdits) -> Result<u64, Error> {
    let parts: BTreeSet<String> = package
        .names()
        .into_iter()
        .chain(staged.bytes.keys().map(String::as_str))
        .filter(|path| {
            path.rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("vml"))
        })
        .map(str::to_owned)
        .collect();
    let mut last = 0;
    for path in parts {
        let drawing = read_part(package, &path, staged)?;
        last = last.max(last_shape(&drawing) / SHAPE_BLOCK);
        if let Some(block) = shape_blocks(&drawing).last() {
            last = last.max(*block);
        }
    }
    last.checked_add(1).ok_or(Error::Edit(
        "The workbook has too many legacy drawing shapes.",
    ))
}

fn append_shapes(
    package: &mut LazyPackage<'_>,
    staged: &PartEdits,
    drawing: &mut El,
    positions: impl IntoIterator<Item = Coord>,
) -> Result<(), Error> {
    let mut blocks = shape_blocks(drawing);
    let mut last = last_shape(drawing);
    if last >= SHAPE_BLOCK {
        blocks.insert(last / SHAPE_BLOCK);
    }
    let mut block = blocks.last().copied().unwrap_or(0);
    let mut new_blocks = None;
    if drawing
        .find_all(Local("shapetype"))
        .all(|el| el.attr("id") != Some("_x0000_t202"))
    {
        let shape_type = vml_namespaces(El::new("v:shapetype"))
            .with_attr("id", "_x0000_t202")
            .with_attr("coordsize", "21600,21600")
            .with_attr("o:spt", "202")
            .with_attr("path", "m,l,21600r21600,l21600,xe")
            .with_child(El::new("v:stroke").with_attr("joinstyle", "miter"))
            .with_child(El::new("v:path").with_attr("o:connecttype", "rect"));
        drawing.push(shape_type);
    }
    for position in positions {
        let start = block.checked_mul(SHAPE_BLOCK).ok_or(Error::Edit(
            "The workbook has too many legacy drawing shapes.",
        ))?;
        let mut id = last.max(start).checked_add(1).ok_or(Error::Edit(
            "The workbook has too many legacy drawing shapes.",
        ))?;
        if block == 0 || id / SHAPE_BLOCK != block {
            let next = match new_blocks {
                Some(previous) => previous + 1,
                None => next_shape_block(package, staged)?.max(block + 1),
            };
            id = next
                .checked_mul(SHAPE_BLOCK)
                .and_then(|base| base.checked_add(1))
                .ok_or(Error::Edit(
                    "The workbook has too many legacy drawing shapes.",
                ))?;
            block = next;
            new_blocks = Some(next);
            blocks.insert(block);
        }
        last = id;
        drawing.push(note_shape(position, id));
    }
    let data = blocks
        .into_iter()
        .map(|block| block.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let map = vml_namespaces(El::new("o:idmap"))
        .with_attr("v:ext", "edit")
        .with_attr("data", &data);
    if let Some(layout) = drawing.child_mut(Local("shapelayout")) {
        if let Some(map) = layout.child_mut(Local("idmap")) {
            map.set_attr("data", data);
        } else {
            layout.push(map);
        }
    } else {
        let layout = vml_namespaces(El::new("o:shapelayout"))
            .with_attr("v:ext", "edit")
            .with_child(map);
        drawing.children.insert(0, layout.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, WorkbookSession, editing::PACKAGE_LIMITS, new_workbook};

    const SHEET: &str = "xl/worksheets/sheet1.xml";

    #[test]
    fn creates_edits_and_reopens_new_notes_without_losing_cell_edits() {
        let bytes = new_workbook().unwrap();
        assert!(
            !LazyPackage::open(&bytes, &PACKAGE_LIMITS)
                .unwrap()
                .has(&opc::rels_path(SHEET))
        );
        let mut book = WorkbookSession::open(bytes.into()).unwrap();
        book.create_cell_note(0, 1, 1, "Draft balance note")
            .unwrap();
        book.edit_cell_comment(0, 1, 1, "Reviewed balance\nCheck invoice")
            .unwrap();
        book.create_cell_note(0, 3, 3, "Second note").unwrap();
        book.edit_cell(0, 1, 1, CellValue::Text("retained value"))
            .unwrap();
        let saved = book.save_bytes().unwrap();
        if let Some(folder) = std::env::var_os("SKAF_SHEETS_INTEROP_CAPTURE") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("new-note.xlsx"), &saved).unwrap();
        }
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS).unwrap();
        let (_, worksheet) = crate::editing::trees(&mut package, SHEET).unwrap();
        let id = worksheet
            .child("x:legacyDrawing")
            .unwrap()
            .attr("r:id")
            .unwrap();
        let rels = package.rels(SHEET).unwrap();
        let drawing = rels.by_id(id).filter(|r| r.kind() == "vmlDrawing").unwrap();
        let root = read_part(&mut package, &drawing.target, &PartEdits::default()).unwrap();
        let positions = root
            .find_all(Local("ClientData"))
            .filter_map(note_position)
            .collect::<Vec<_>>();
        assert_eq!(positions, [(1, 1), (3, 3)]);
        assert_eq!(
            rels.list
                .iter()
                .filter(|rel| rel.kind() == "comments")
                .count(),
            1
        );
        let mut reopened = WorkbookSession::open(saved.into()).unwrap();
        let note = reopened.cell_comment_thread(0, 1, 1).unwrap();
        assert_eq!(note.root.author.as_deref(), Some("Skaf"));
        assert_eq!(note.root.text, "Reviewed balance\nCheck invoice");
        assert!(note.can_edit());
        assert!(!note.is_thread());
        assert_eq!(
            reopened.formatted_cell(0, 1, 1).unwrap().unwrap().text,
            "retained value"
        );
        assert_eq!(reopened.cell_comment(0, 3, 3), Some("Second note"));
        reopened
            .edit_cell_comment(0, 1, 1, "Reopened edit")
            .unwrap();
        let again = WorkbookSession::open(reopened.save_bytes().unwrap().into()).unwrap();
        assert_eq!(again.cell_comment(0, 1, 1), Some("Reopened edit"));
    }

    #[test]
    fn adds_a_note_to_the_linked_vml_and_keeps_controls_and_header_drawings() {
        const MIXED: &str = "xl/drawings/mixed.vml";
        const HEADER: &str = "xl/drawings/header.vml";
        const HEADER_DATA: &[u8] =
            br#"<xml xmlns:v="urn:schemas-microsoft-com:vml"><v:shape id="_x0000_s2049"/></xml>"#;
        let bytes = new_workbook().unwrap();
        let original_sheet = format!(
            r#"<worksheet xmlns="{SHEET_NS}" xmlns:r="{SHEET_REL_NS}"><sheetData/><legacyDrawing r:id="mixed"/><legacyDrawingHF r:id="header"/></worksheet>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="header" Type="{SHEET_REL_NS}/vmlDrawing" Target="../drawings/header.vml"/><Relationship Id="mixed" Type="{SHEET_REL_NS}/vmlDrawing" Target="../drawings/mixed.vml"/></Relationships>"#,
            opc::NS_RELATIONSHIPS,
        );
        let mixed_drawing = format!(
            r#"<xml xmlns:v="{VML_NS}" xmlns:o="{OFFICE_NS}" xmlns:x="{EXCEL_NS}"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shape id="_x0000_s1025"><x:ClientData ObjectType="Button"><x:Row>4</x:Row><x:Column>4</x:Column></x:ClientData></v:shape></xml>"#
        );
        let bytes = opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([(SHEET.to_owned(), original_sheet.into_bytes())]),
            BTreeMap::from([
                (opc::rels_path(SHEET), rels.into_bytes()),
                (MIXED.to_owned(), mixed_drawing.into_bytes()),
                (HEADER.to_owned(), HEADER_DATA.to_vec()),
            ]),
        )
        .unwrap();
        let mut book = WorkbookSession::open(bytes.into()).unwrap();
        book.create_cell_note(0, 0, 2, "Note beside a control")
            .unwrap();
        let saved = book.save_bytes().unwrap();
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS).unwrap();
        assert_eq!(package.read(HEADER).unwrap().unwrap(), HEADER_DATA);
        let (_, worksheet) = crate::editing::trees(&mut package, SHEET).unwrap();
        assert_eq!(
            worksheet.child("x:legacyDrawing").unwrap().attr("r:id"),
            Some("mixed")
        );
        assert_eq!(
            worksheet.child("x:legacyDrawingHF").unwrap().attr("r:id"),
            Some("header")
        );
        let drawing = read_part(&mut package, MIXED, &PartEdits::default()).unwrap();
        let mut clients = drawing.find_all(Local("ClientData"));
        assert_eq!(clients.next().unwrap().attr("ObjectType"), Some("Button"));
        assert_eq!(clients.next().and_then(note_position), Some((0, 2)));
        assert!(
            drawing
                .find_all(Local("shape"))
                .any(|shape| shape.attr("id") == Some("_x0000_s1026"))
        );
        assert_eq!(
            WorkbookSession::open(saved.into())
                .unwrap()
                .cell_comment(0, 0, 2),
            Some("Note beside a control"),
        );
    }
}

fn note_shape((row, column): Coord, id: u64) -> El {
    let left = (column + 1).min(grid::MAX_COLUMNS - 2);
    let top = row.saturating_sub(1).min(grid::MAX_ROWS - 2);
    let right = (left + 3).min(grid::MAX_COLUMNS - 1);
    let bottom = (top + 4).min(grid::MAX_ROWS - 1);
    let anchor = format!("{left}, 15, {top}, 2, {right}, 15, {bottom}, 4");
    vml_namespaces(El::new("v:shape"))
        .with_attr("id", format!("_x0000_s{id}"))
        .with_attr("type", "#_x0000_t202")
        .with_attr(
            "style",
            "position:absolute;width:108pt;height:54pt;visibility:hidden",
        )
        .with_attr("fillcolor", "#ffffe1")
        .with_attr("o:insetmode", "auto")
        .with_child(El::new("v:fill").with_attr("color2", "#ffffe1"))
        .with_child(El::new("v:textbox").with_child(El::new("div")))
        .with_child(
            El::new("x:ClientData")
                .with_attr("ObjectType", "Note")
                .with_child(El::new("x:MoveWithCells"))
                .with_child(El::new("x:SizeWithCells"))
                .with_child(El::new("x:Anchor").with_text(anchor))
                .with_child(El::new("x:AutoFill").with_text("False"))
                .with_child(El::new("x:Row").with_text(row.to_string()))
                .with_child(El::new("x:Column").with_text(column.to_string())),
        )
}
