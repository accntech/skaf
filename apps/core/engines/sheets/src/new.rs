use crate::Error;
use opc::{PackageOut, RelsOut};

/// Create an empty Excel XML workbook with a single editable worksheet.
pub fn new_workbook() -> Result<Vec<u8>, Error> {
    let mut package = PackageOut::default();
    let mut root = RelsOut::default();
    root.add("officeDocument", "xl/workbook.xml", false);
    package.rels("", &root);
    let mut sheets = RelsOut::default();
    let id = sheets.add("worksheet", "worksheets/sheet1.xml", false);
    package.rels("xl/workbook.xml", &sheets);
    package.xml_part("xl/workbook.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        format!(r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="{id}"/></sheets></workbook>"#).into_bytes());
    package.xml_part("xl/worksheets/sheet1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml",
        br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#.to_vec());
    Ok(package.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, WorkbookEditor};

    #[test]
    fn starter_book_accepts_its_first_cell() -> Result<(), Error> {
        let bytes = new_workbook()?;
        let mut book = WorkbookEditor::open(&bytes)?;
        assert_eq!(book.workbook().sheet_names(), ["Sheet1"]);
        book.set_cell(0, 2, 1, CellValue::Text("Opening balance"))?;
        let saved = book.save_bytes()?;
        assert_eq!(
            WorkbookEditor::open(&saved)?.read_cell(0, 2, 1)?.as_deref(),
            Some("Opening balance")
        );
        Ok(())
    }
}
