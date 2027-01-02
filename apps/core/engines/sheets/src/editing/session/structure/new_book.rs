use std::path::Path;

use opc::{ContentTypes, PackageOut, Rel, RelOut, RelsOut};

use super::*;
use crate::editing::part_name;

mod links;

impl WorkbookSession {
    /// Export a worksheet and its dependencies as a standalone XLSX workbook.
    pub fn copy_sheet_to_new_book(
        &self,
        position: usize,
        source_path: Option<&Path>,
    ) -> Result<Vec<u8>, Error> {
        self.check_structure_lock()?;
        if self.sheet_names().get(position).is_none() {
            return Err(Error::SheetIndex(position));
        }
        if !self.can_copy_sheet(position) {
            return Err(Error::Edit("This sheet has no worksheet grid to copy."));
        }
        let bytes = self.save_bytes()?;
        StructurePackage::open(&bytes, &self.model.parts.main)?.export_sheet(
            position,
            self,
            source_path,
        )
    }
}

impl StructurePackage<'_> {
    fn export_sheet(
        mut self,
        position: usize,
        source: &WorkbookSession,
        source_path: Option<&Path>,
    ) -> Result<Vec<u8>, Error> {
        let (part, relationship) = self.sheet_part(position)?;
        let (mut worksheet, _) = trees(&mut self.package, &part)?;
        if let Some(properties) = worksheet.elements_mut().find(|el| el.is(Local("sheetPr"))) {
            if source.extension() == "xlsm" && properties.attr("codeName").is_some() {
                return Err(Error::Edit(
                    "This worksheet has a VBA code module that cannot yet be copied.",
                ));
            }
            properties.remove_attr("codeName");
        }

        let mut formula_links = links::ExportLinks::new(source, position, &self.workbook);
        mark_for_recalculation(&mut self.workbook, &self.canonical);
        self.remap_indexes(|index| (index == position).then_some(0), 0);
        self.workbook.children.retain(|node| match node {
            Node::El(el) => matches!(
                el.local(),
                "workbookPr"
                    | "bookViews"
                    | "sheets"
                    | "externalReferences"
                    | "definedNames"
                    | "calcPr"
            ),
            _ => true,
        });
        if let Some(properties) = self
            .workbook
            .elements_mut()
            .find(|el| el.is(Local("workbookPr")))
        {
            properties.remove_attr("codeName");
        }
        let sheets = self.sheets()?;
        let index = *sheet_nodes(sheets)
            .get(position)
            .ok_or(Error::SheetIndex(position))?;
        let Node::El(mut sheet) = sheets.children.remove(index) else {
            return Err(Error::SheetIndex(position));
        };
        sheet.remove_attr("state");
        sheets.children = vec![sheet.into()];

        let links = self.package.rels(self.main)?;
        let types = self
            .package
            .read_limited("[Content_Types].xml", 2 << 20)?
            .map(|bytes| ContentTypes::parse(&bytes))
            .unwrap_or_default();
        let mut written = HashSet::from([opc::normalize(self.main), opc::normalize(&part)]);
        let mut parts = vec![part.clone()];
        let mut workbook_links = RelsOut::default();
        for rel in &links.list {
            if rel.id == relationship.id
                || matches!(
                    rel.kind(),
                    "styles"
                        | "theme"
                        | "sharedStrings"
                        | "sheetMetadata"
                        | "externalLink"
                        | "person"
                        | "richValueRel"
                        | "rdRichValue"
                        | "rdRichValueStructure"
                        | "rdRichValueTypes"
                )
            {
                workbook_links.items.push(preserved_link(rel));
                if !rel.external {
                    let target = part_name(&self.package, &rel.target)
                        .ok_or(Error::Edit("A workbook part is missing."))?;
                    if written.insert(opc::normalize(&target)) {
                        parts.push(target);
                    }
                }
            }
        }

        let mut output = PackageOut::default();
        let mut root = RelsOut::default();
        let root_links = self.package.rels("")?;
        let document = root_links
            .first("officeDocument")
            .ok_or(Error::Edit("The workbook relationship is missing."))?;
        root.items.push(preserved_link(document));
        output.rels("", &root);
        output.rels(self.main, &workbook_links);

        let mut replacements = BTreeMap::new();
        if let Some(rel) = links.first("sharedStrings") {
            let (mut strings, _) = trees(&mut self.package, &rel.target)?;
            compact_shared_strings(&mut worksheet, &mut strings)?;
            replacements.insert(opc::normalize(&rel.target), opc::encode_xml(&strings));
        }
        formula_links.rewrite(&mut worksheet)?;
        formula_links.rewrite(&mut self.workbook)?;
        replacements.insert(opc::normalize(&part), opc::encode_xml(&worksheet));
        output.xml_part(
            self.main,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
            opc::encode_xml(&self.workbook),
        );

        while let Some(owner) = parts.pop() {
            let mime = types
                .of(&owner)
                .ok_or(Error::Edit("A workbook part has no content type."))?;
            let data = if let Some(data) = replacements.remove(&opc::normalize(&owner)) {
                data
            } else if mime.ends_with(".chart+xml") || mime.ends_with(".table+xml") {
                let (mut tree, _) = trees(&mut self.package, &owner)?;
                formula_links.rewrite(&mut tree)?;
                opc::encode_xml(&tree)
            } else {
                self.package
                    .read(&owner)?
                    .ok_or(Error::Edit("A workbook part is missing."))?
            };
            output.xml_part(&owner, mime, data);

            let mut owner_links = RelsOut::default();
            for rel in self.package.rels(&owner)?.list {
                if !rel.external {
                    if matches!(
                        rel.kind(),
                        "worksheet"
                            | "chartsheet"
                            | "dialogsheet"
                            | "officeDocument"
                            | "pivotTable"
                            | "pivotCacheDefinition"
                            | "queryTable"
                            | "slicer"
                            | "timeline"
                            | "control"
                            | "activeXControl"
                            | "vbaProject"
                    ) {
                        return Err(Error::Edit(
                            "This worksheet links to a workbook feature that cannot be copied to a new book.",
                        ));
                    }
                    let target = part_name(&self.package, &rel.target)
                        .ok_or(Error::Edit("A worksheet dependency is missing."))?;
                    if written.insert(opc::normalize(&target)) {
                        parts.push(target);
                    }
                }
                owner_links.items.push(preserved_link(&rel));
            }
            output.rels(&owner, &owner_links);
        }
        formula_links.finish(output.finish()?, self.main, source_path)
    }
}

fn preserved_link(rel: &Rel) -> RelOut {
    RelOut {
        id: rel.id.clone(),
        ty: rel.ty.clone(),
        target: rel.target_raw.clone(),
        external: rel.external,
    }
}

fn compact_shared_strings(worksheet: &mut El, strings: &mut El) -> Result<(), Error> {
    let source: Vec<_> = strings.children(Local("si")).cloned().collect();
    let mut used = BTreeMap::new();
    let mut compact = Vec::new();
    if let Some(data) = worksheet
        .elements_mut()
        .find(|el| el.is(Local("sheetData")))
    {
        for row in data.elements_mut().filter(|el| el.is(Local("row"))) {
            for cell in row
                .elements_mut()
                .filter(|el| el.is(Local("c")) && el.attr("t") == Some("s"))
            {
                let Some(value) = cell.elements_mut().find(|el| el.is(Local("v"))) else {
                    continue;
                };
                let index = value
                    .text()
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|&index| index < source.len())
                    .ok_or(Error::Edit("A worksheet shared string is missing."))?;
                let mapped = used.entry(index).or_insert_with(|| {
                    let next = compact.len();
                    compact.push(Node::El(source[index].clone()));
                    next
                });
                value.children = vec![Node::Text(mapped.to_string())];
            }
        }
    }
    let count = compact.len();
    strings.children = compact;
    strings.remove_attr("count");
    strings.set_attr("uniqueCount", count);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CellValue;

    #[test]
    fn new_book_links_source_formulas_and_excludes_unrelated_sheet_data() -> Result<(), Error> {
        let mut input = PackageOut::default();
        let mut root = RelsOut::default();
        root.add("officeDocument", "xl/workbook.xml", false);
        input.rels("", &root);
        let mut workbook = RelsOut::default();
        let other = workbook.add("worksheet", "worksheets/private.xml", false);
        let selected = workbook.add("worksheet", "worksheets/selected.xml", false);
        workbook.add("sharedStrings", "sharedStrings.xml", false);
        input.rels("xl/workbook.xml", &workbook);
        let mut sheet = RelsOut::default();
        let hyperlink = sheet.add("hyperlink", "https://example.com/", true);
        input.rels("xl/worksheets/selected.xml", &sheet);

        let namespace = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let rels = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let mime = "application/vnd.openxmlformats-officedocument.spreadsheetml";
        input.xml_part(
            "xl/workbook.xml",
            &format!("{mime}.sheet.main+xml"),
            format!(
                r#"<workbook xmlns="{namespace}" xmlns:r="{rels}">
                     <workbookPr date1904="1"/><sheets>
                     <sheet name="Other" sheetId="1" r:id="{other}"/>
                     <sheet name="Selected" sheetId="2" r:id="{selected}"/></sheets>
                     <definedNames><definedName name="Local" localSheetId="1">$A$1</definedName>
                     <definedName name="Budget">Other!$B$1</definedName>
                     <definedName name="Rate" localSheetId="0">Other!$B$1</definedName></definedNames>
                   </workbook>"#
            ).into_bytes(),
        );
        input.xml_part(
            "xl/worksheets/private.xml",
            &format!("{mime}.worksheet+xml"),
            format!(
                r#"<worksheet xmlns="{namespace}"><sheetData><row r="1">
                      <c r="A1" t="s"><v>0</v></c><c r="B1"><v>10</v></c></row>
                      <row r="2"><c r="C2"><v>5</v></c></row></sheetData></worksheet>"#
            )
            .into_bytes(),
        );
        input.xml_part(
            "xl/worksheets/selected.xml",
            &format!("{mime}.worksheet+xml"),
            format!(r#"<worksheet xmlns="{namespace}" xmlns:r="{rels}">
                      <sheetPr><tabColor rgb="FF123456"/></sheetPr><sheetData><row r="1">
                      <c r="A1" t="s"><v>1</v></c><c r="B1"><f>Other!$B$1</f></c>
                      <c r="C1"><f>Selected!B1+1</f></c><c r="D1"><f>Budget+1</f></c>
                      <c r="E1"><f>Other!Rate+1</f></c>
                      <c r="G1"><f t="shared" ref="G1:G2" si="0">Other!C1+1</f></c></row>
                      <row r="2"><c r="G2"><f t="shared" si="0"/></c></row>
                      </sheetData><mergeCells count="1"><mergeCell ref="A2:B2"/></mergeCells>
                      <hyperlinks><hyperlink ref="A1" r:id="{hyperlink}"/></hyperlinks></worksheet>"#).into_bytes(),
        );
        input.xml_part(
            "xl/sharedStrings.xml",
            &format!("{mime}.sharedStrings+xml"),
            format!(
                r#"<sst xmlns="{namespace}" count="2" uniqueCount="2">
                      <si><t>Private data</t></si><si><r><t>Keep</t></r><r><t> me</t></r></si>
                      </sst>"#
            )
            .into_bytes(),
        );

        let mut book = WorkbookSession::open(input.finish()?.into())?;
        book.set_cell(1, 2, 0, CellValue::Number(42.))?;
        book.set_cell(0, 0, 1, CellValue::Number(18.))?;
        let second_source = book.add_sheet()?;
        book.rename_sheet(second_source, "Inputs' FY")?;
        book.set_cell(second_source, 0, 0, CellValue::Number(7.))?;
        book.set_cell(
            1,
            0,
            5,
            CellValue::Formula("SUM(Other!B1:B2,'Inputs'' FY'!A1)"),
        )?;
        assert!(book.copy_sheet_to_new_book(1, None).is_err());
        let path = std::env::temp_dir().join("Source Budget.xlsx");
        let bytes = book.copy_sheet_to_new_book(1, Some(&path))?;
        let mut exported = WorkbookSession::open(bytes.clone().into())?;
        assert_eq!(exported.sheet_names(), ["Selected"]);
        assert_eq!(exported.grid_cell(0, 0, 0)?.unwrap().text, "Keep me");
        assert_eq!(exported.grid_cell(0, 2, 0)?.unwrap().text, "42");
        assert_eq!(
            exported.cell(0, 0, 1)?.formula.as_deref(),
            Some("'[1]Other'!$B$1")
        );
        for column in 1..=4 {
            let cell = exported.cell(0, 0, column)?;
            assert_eq!(
                cell.value.unwrap().text,
                if column == 1 { "18" } else { "19" }
            );
            assert!(cell.formula.is_some());
        }
        assert_eq!(exported.grid_cell(0, 0, 5)?.unwrap().text, "25");
        let shared = exported.cell(0, 1, 6)?;
        assert_eq!(shared.state, crate::CellState::Calculated);
        assert_eq!(shared.value.unwrap().text, "6");
        assert_eq!(exported.external_workbooks().len(), 1);
        assert_eq!(
            exported.external_workbooks()[0].file_name(),
            "Source Budget.xlsx"
        );
        exported.set_cell(0, 0, 1, CellValue::Formula("70"))?;
        assert_eq!(exported.grid_cell(0, 0, 2)?.unwrap().text, "71");
        assert_eq!(exported.sheet_tab_color(0), Some(0x123456));
        assert!(exported.cell_hyperlink(0, 0, 0).is_some());
        let mut parts = opc::LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        assert!(!parts.has("xl/worksheets/private.xml"));
        let shared = parts.read("xl/sharedStrings.xml")?.unwrap();
        assert!(!String::from_utf8_lossy(&shared).contains("Private data"));
        let xml = parts.read("xl/workbook.xml")?.unwrap();
        let xml = String::from_utf8_lossy(&xml);
        assert!(xml.contains(r#"localSheetId="0""#));
        assert!(xml.contains(r#"date1904="1""#));
        let cache = parts
            .read("xl/externalLinks/skaf-externalLink1.xml")?
            .unwrap();
        let cache = String::from_utf8_lossy(&cache);
        assert!(!cache.contains("Private data"));
        assert!(!cache.contains(r#"sheetId="1"><row"#));
        assert!(!cache.contains(r#"sheetId="0"><row r="1"><cell r="A1""#));
        assert_eq!(book.sheet_names(), ["Other", "Selected", "Inputs' FY"]);
        Ok(())
    }

    #[test]
    fn new_book_can_transfer_an_unsaved_sheet_with_local_formulas() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let sheet = book.add_sheet()?;
        book.set_cell(sheet, 0, 0, CellValue::Number(4.))?;
        book.set_cell(sheet, 0, 1, CellValue::Formula("Sheet2!A1+1"))?;
        let bytes = book.copy_sheet_to_new_book(sheet, None)?;
        assert!(book.delete_sheet(sheet)?);
        assert_eq!(book.sheet_names(), ["Sheet1"]);
        let moved = WorkbookSession::open(bytes.into())?;
        assert_eq!(moved.sheet_names(), ["Sheet2"]);
        assert!(!moved.has_external_workbooks());
        assert_eq!(moved.cell(0, 0, 1)?.formula.as_deref(), Some("Sheet2!A1+1"));
        assert_eq!(moved.grid_cell(0, 0, 1)?.unwrap().text, "5");
        Ok(())
    }
}
