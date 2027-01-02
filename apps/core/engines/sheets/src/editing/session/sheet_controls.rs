use xml_tree::{El, Node};

use super::{Error, WorkbookSession};
use crate::editing::{LazyPackage, PACKAGE_LIMITS, Parts, Workbook, qualified, trees};

mod vba;
pub use vba::MacroSource;

impl WorkbookSession {
    pub fn sheet_protected(&self, position: usize) -> bool {
        self.check_sheet(self.sheet_at(position))
            .ok()
            .flatten()
            .is_some_and(|rules| rules.check_protection().is_err())
    }

    pub fn can_unprotect_sheet(&self, position: usize) -> bool {
        self.check_sheet(self.sheet_at(position))
            .ok()
            .flatten()
            .is_some_and(|rules| {
                rules.check_protection().is_err() && !rules.has_protection_credentials()
            })
    }

    /// Apply or remove password-free worksheet protection. Any existing
    /// protection credentials stay with the workbook.
    pub fn set_sheet_protected(&mut self, position: usize, protected: bool) -> Result<bool, Error> {
        let rules = self.check_sheet(self.sheet_at(position))?;
        if rules.is_some_and(|rules| rules.check_protection().is_err()) == protected {
            return Ok(false);
        }
        if rules.is_some_and(|rules| rules.has_protection_credentials()) {
            return Err(Error::Edit(
                "Change this password-protected worksheet in Excel.",
            ));
        }

        // Include changes already made to this sheet. Recovery can then open
        // the protected workbook without replaying edits against a locked grid.
        let bytes = self.save_bytes()?;
        let workbook = Workbook::open(&bytes)?;
        let parts = Parts::open(&workbook)?;
        let part = parts
            .sheets
            .get(position)
            .and_then(Option::as_deref)
            .ok_or(Error::SheetIndex(position))?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, canonical) = trees(&mut package, part)?;
        let previous = canonical.children.iter().rposition(|node| {
            matches!(node, Node::El(el) if el.is("x:sheetCalcPr") || el.is("x:sheetData"))
        }).ok_or(Error::Edit("The worksheet has no cell data part."))?;
        let is_protection =
            |node: &Node| matches!(node, Node::El(el) if el.is("x:sheetProtection"));
        let position = canonical.children[..=previous]
            .iter()
            .filter(|node| !is_protection(node))
            .count();
        let mut nodes = canonical.children.iter();
        worksheet
            .children
            .retain(|_| !nodes.next().is_some_and(is_protection));
        if protected {
            let element = El::new(qualified(&worksheet, "sheetProtection"))
                .with_attr("sheet", "1")
                .with_attr("objects", "1")
                .with_attr("scenarios", "1");
            worksheet.children.insert(position, element.into());
        }
        let bytes = opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            [(opc::normalize(part), opc::encode_xml(&worksheet))].into(),
            Default::default(),
        )?;
        self.install_structural_bytes(bytes)?;
        Ok(true)
    }

    /// View the sheet's document module as text without starting VBA.
    pub fn worksheet_code(&self, position: usize) -> Result<Option<String>, Error> {
        let sheet = self.sheet_at(position);
        self.check_sheet(sheet)?;
        let Some(worksheet) = self
            .model
            .parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
        else {
            return Ok(None);
        };
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let relations = package.rels(&self.model.parts.main)?;
        let Some(project) = relations
            .list
            .iter()
            .find(|rel| rel.kind() == "vbaProject" && !rel.external)
        else {
            return Ok(None);
        };
        let root = crate::editing::load_sheet(&mut package, worksheet)?;
        let Some(module) = root
            .child("x:sheetPr")
            .and_then(|properties| properties.attr("codeName"))
        else {
            return Ok(None);
        };
        let bytes = package
            .read_limited(&project.target, vba::MAX_PROJECT_BYTES)?
            .ok_or(Error::Edit("The workbook's VBA project is missing."))?;
        vba::module_source(&bytes, module)
    }

    /// Browse visible VBA source without running code.
    pub fn visible_macros(&self) -> Result<Vec<MacroSource>, Error> {
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let relations = package.rels(&self.model.parts.main)?;
        let Some(project) = relations
            .list
            .iter()
            .find(|rel| rel.kind() == "vbaProject" && !rel.external)
        else {
            return Ok(Vec::new());
        };
        let bytes = package
            .read_limited(&project.target, vba::MAX_PROJECT_BYTES)?
            .ok_or(Error::Edit("The workbook's VBA project is missing."))?;
        vba::visible_macros(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CellValue;

    #[test]
    fn password_free_protection_preserves_edits_and_blocks_changes_until_removed()
    -> Result<(), Error> {
        let mut workbook = WorkbookSession::open(crate::new_workbook()?.into())?;
        let added = workbook.add_sheet()?;
        assert!(workbook.move_sheet(added, 0)?);
        workbook.set_cell(0, 0, 0, CellValue::Number(42.))?;
        assert!(workbook.set_sheet_protected(0, true)?);
        assert!(workbook.can_unprotect_sheet(0));
        assert!(!workbook.can_edit_cell(0, 0, 0));
        assert!(!workbook.can_format_cell(0, 0, 0));
        assert!(workbook.set_cell(0, 0, 0, CellValue::Number(13.)).is_err());
        assert!(workbook.can_edit_cell(1, 0, 0));

        let mut recovery = WorkbookSession::open(workbook.save_recovery_base()?.into())?;
        assert_eq!(recovery.cell(0, 0, 0)?.value.unwrap().text, "42");
        assert!(recovery.sheet_protected(0));
        assert!(recovery.set_sheet_protected(0, false)?);
        let mut reopened = WorkbookSession::open(recovery.save_bytes()?.into())?;
        assert!(!reopened.sheet_protected(0));
        reopened.set_cell(0, 0, 0, CellValue::Number(13.))?;
        Ok(())
    }

    #[test]
    fn password_protection_stays_in_the_workbook() -> Result<(), Error> {
        let bytes = crate::new_workbook()?;
        let part = "xl/worksheets/sheet1.xml";
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = trees(&mut package, part)?;
        worksheet.children.push(
            El::new("sheetProtection")
                .with_attr("sheet", "1")
                .with_attr("password", "1234")
                .into(),
        );
        let bytes = opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            [(part.to_owned(), opc::encode_xml(&worksheet))].into(),
            Default::default(),
        )?;
        let mut workbook = WorkbookSession::open(bytes.clone().into())?;
        assert!(workbook.sheet_protected(0));
        assert!(!workbook.can_unprotect_sheet(0));
        assert!(workbook.set_sheet_protected(0, false).is_err());
        assert_eq!(workbook.save_bytes()?, bytes);
        Ok(())
    }

    #[test]
    fn a_workbook_without_vba_has_no_worksheet_code() -> Result<(), Error> {
        let book = WorkbookSession::open(crate::new_workbook()?.into())?;
        assert_eq!(book.worksheet_code(0)?, None);
        assert!(book.visible_macros()?.is_empty());
        Ok(())
    }

    #[test]
    fn view_code_reads_an_unlocked_worksheet_module_by_code_name() -> Result<(), Error> {
        fn record(out: &mut Vec<u8>, id: u16, payload: &[u8]) {
            out.extend(id.to_le_bytes());
            out.extend((payload.len() as u32).to_le_bytes());
            out.extend(payload);
        }
        fn compressed_stream(bytes: &[u8]) -> Vec<u8> {
            // A small OVBA compressed chunk using only literal tokens.
            let size = bytes.len() + bytes.len().div_ceil(8);
            let mut stream = vec![1];
            stream.extend((0xb000 | (size as u16 - 1)).to_le_bytes());
            for tokens in bytes.chunks(8) {
                stream.push(0);
                stream.extend(tokens);
            }
            stream
        }
        let mut directory = Vec::new();
        record(&mut directory, 0x0001, &1u32.to_le_bytes()); // Windows system kind
        record(&mut directory, 0x0002, &0x0409u32.to_le_bytes()); // project locale
        record(&mut directory, 0x0014, &0x0409u32.to_le_bytes()); // invocation locale
        record(&mut directory, 0x0003, &1252u16.to_le_bytes());
        record(&mut directory, 0x0004, b"Example");
        for id in [0x0005, 0x0040, 0x0006, 0x003d] {
            record(&mut directory, id, &[]);
        }
        record(&mut directory, 0x0007, &[0; 4]);
        record(&mut directory, 0x0008, &[0; 4]);
        record(&mut directory, 0x0009, &[0; 4]);
        directory.extend([0; 2]); // Version minor
        record(&mut directory, 0x000c, &[]);
        record(&mut directory, 0x003c, &[]);
        record(&mut directory, 0x000f, &2u16.to_le_bytes());
        record(&mut directory, 0x0013, &[0; 2]);
        for (name, kind) in [(&b"ReportsModule"[..], 0x0022), (&b"Actions"[..], 0x0021)] {
            record(&mut directory, 0x0019, name);
            record(&mut directory, 0x001a, name);
            for id in [0x0032, 0x001c, 0x0048] {
                record(&mut directory, id, &[]);
            }
            record(&mut directory, 0x0031, &[0; 4]);
            record(&mut directory, 0x001e, &[0; 4]);
            record(&mut directory, 0x002c, &[0; 2]);
            record(&mut directory, kind, &[]);
            record(&mut directory, 0x002b, &[]);
        }

        let code = b"Attribute VB_Name = \"ReportsModule\"\r\nPublic Sub DocumentProcedure()\r\nEnd Sub\r\n";
        let actions = b"Attribute VB_Name = \"Actions\"\r\nPrivate Sub Helper()\r\nEnd Sub\r\nPublic Sub Report()\r\n    Debug.Print \"test\"\r\nEnd Sub\r\n";
        let project = compound::write_streams(compound::Version::V3, &[
            ("PROJECT", b"Document=ReportsModule/&H00000000\r\nModule=Actions\r\nCMG=\"0705D8E3D8EDDBF1DBF1DBF1DBF1\"\r\nGC=\"1517CAF1D6F9D7F9D706\"\r\n"),
            ("VBA/dir", &compressed_stream(&directory)),
            ("VBA/ReportsModule", &compressed_stream(code)),
            ("VBA/Actions", &compressed_stream(actions)),
        ]).unwrap();
        let base = crate::new_workbook()?;
        let mut package = LazyPackage::open(&base, &PACKAGE_LIMITS)?;
        let rels = "xl/_rels/workbook.xml.rels";
        let sheet = "xl/worksheets/sheet1.xml";
        let types = "[Content_Types].xml";
        let mut xml = |part| String::from_utf8(package.read(part).unwrap().unwrap()).unwrap();
        let rels_xml = xml(rels).replace("</Relationships>",
            r#"<Relationship Id="rIdVba" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="vbaProject.bin"/></Relationships>"#);
        let sheet_xml = xml(sheet).replace(
            "<sheetData",
            r#"<sheetPr codeName="ReportsModule"/><sheetData"#,
        );
        let types_xml = xml(types).replace("openxmlformats-officedocument.spreadsheetml.sheet.main+xml", "ms-excel.sheet.macroEnabled.main+xml")
            .replace("</Types>", r#"<Override PartName="/xl/vbaProject.bin" ContentType="application/vnd.ms-office.vbaProject"/></Types>"#);
        let bytes = opc::rewrite_parts_with_additions(
            &base,
            &PACKAGE_LIMITS,
            [
                (rels.into(), rels_xml.into_bytes()),
                (sheet.into(), sheet_xml.into_bytes()),
                (opc::normalize(types), types_xml.into_bytes()),
            ]
            .into(),
            [("xl/vbaProject.bin".into(), project)].into(),
        )?;
        let book = WorkbookSession::open(bytes.clone().into())?;
        assert_eq!(book.worksheet_code(0)?.unwrap().as_bytes(), code);
        assert_eq!(
            book.visible_macros()?,
            [MacroSource {
                module: "Actions".into(),
                name: "Report".into(),
                source: "Public Sub Report()\r\n    Debug.Print \"test\"\r\nEnd Sub".into(),
            }]
        );
        assert_eq!(book.save_bytes()?, bytes);
        Ok(())
    }
}
