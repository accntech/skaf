//! Atomic worksheet structure edits on the workbook package.
use std::collections::BTreeMap;

use gridcraft_engine::{
    core::{CellRef, RangeRef},
    formula::adjust::{Axis, Edit},
};
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellMerge, WorkbookSession};
use crate::{
    Error, Workbook,
    editing::{Coord, PACKAGE_LIMITS, Parts, grid as worksheet, mark_for_recalculation, trees},
};

mod cells;
mod metadata;

#[derive(Clone, Copy)]
struct Shift {
    vertical: bool,
    insert: bool,
    start: u32,
    end: u32,
    low_lane: u32,
    high_lane: u32,
}

impl Shift {
    fn new(selection: CellMerge, vertical: bool, insert: bool) -> Result<Self, Error> {
        let first = worksheet::coordinate(selection.first_row, selection.first_col)?;
        let last = worksheet::coordinate(selection.last_row, selection.last_col)?;
        if last.0 < first.0 || last.1 < first.1 {
            return Err(Error::Edit("The selected cell range is reversed."));
        }
        let (start, low_lane) = if vertical { first } else { (first.1, first.0) };
        let (end, high_lane) = if vertical { last } else { (last.1, last.0) };
        Ok(Self {
            vertical,
            insert,
            start,
            end,
            low_lane,
            high_lane,
        })
    }

    fn orient(self, (row, col): Coord) -> Coord {
        if self.vertical {
            (row, col)
        } else {
            (col, row)
        }
    }

    fn count(self) -> u32 {
        self.end - self.start + 1
    }

    fn lane_limit(self) -> u32 {
        if self.vertical {
            worksheet::MAX_COLUMNS
        } else {
            worksheet::MAX_ROWS
        }
    }

    fn axis_limit(self) -> u32 {
        if self.vertical {
            worksheet::MAX_ROWS
        } else {
            worksheet::MAX_COLUMNS
        }
    }

    fn whole_lines(self) -> bool {
        self.low_lane == 0 && self.high_lane + 1 == self.lane_limit()
    }

    fn edit(self) -> Edit {
        let axis = if self.vertical {
            Axis::Rows
        } else {
            Axis::Cols
        };
        let count = self.count();
        let at = self.start;
        if self.whole_lines() {
            return if self.insert {
                Edit::Insert { axis, at, count }
            } else {
                Edit::Delete { axis, at, count }
            };
        }
        let (top, left) = self.orient((self.start, self.low_lane));
        let (bottom, right) = self.orient((self.end, self.high_lane));
        let range = RangeRef::new(CellRef::new(top, left), CellRef::new(bottom, right));
        if self.insert {
            Edit::InsertCells { axis, range }
        } else {
            Edit::DeleteCells { axis, range }
        }
    }

    fn point(self, point: Coord) -> Result<Option<Coord>, Error> {
        worksheet::coordinate(point.0, point.1)?;
        let (index, lane) = self.orient(point);
        if index < self.start || !(self.low_lane..=self.high_lane).contains(&lane) {
            return Ok(Some(point));
        }
        if self.insert {
            let index = index + self.count();
            if index >= self.axis_limit() {
                return Err(Error::Edit(
                    "The insertion would move existing worksheet data off the grid.",
                ));
            }
            Ok(Some(self.orient((index, lane))))
        } else {
            Ok((index > self.end).then(|| self.orient((index - self.count(), lane))))
        }
    }

    fn interval(self, first: u32, last: u32) -> Result<Option<(u32, u32)>, Error> {
        if last < self.start {
            return Ok(Some((first, last)));
        }
        let count = self.count();
        if self.insert {
            let new_first = if first >= self.start {
                first + count
            } else {
                first
            };
            if last + count >= self.axis_limit() {
                return Err(Error::Edit(
                    "The insertion would move an existing worksheet range off the grid.",
                ));
            }
            return Ok(Some((new_first, last + count)));
        }
        if first > self.end {
            return Ok(Some((first - count, last - count)));
        }
        let before = first < self.start;
        let after = last > self.end;
        Ok(match (before, after) {
            (true, true) => Some((first, last - count)),
            (true, false) => Some((first, self.start - 1)),
            (false, true) => Some((self.start, last - count)),
            (false, false) => None,
        })
    }

    fn rectangles(self, first: Coord, last: Coord) -> Result<Vec<(Coord, Coord)>, Error> {
        self.rectangles_inner(first, last, false)
    }

    fn rectangles_inner(
        self,
        first: Coord,
        last: Coord,
        clip: bool,
    ) -> Result<Vec<(Coord, Coord)>, Error> {
        let (start, low) = self.orient(first);
        let (end, high) = self.orient(last);
        if end < self.start || high < self.low_lane || low > self.high_lane {
            return Ok(vec![(first, last)]);
        }
        let mut portions = Vec::with_capacity(3);
        if low < self.low_lane {
            portions.push((start, end, low, self.low_lane - 1));
        }
        let interval = if clip {
            self.property_interval(start, end)
        } else {
            self.interval(start, end)?
        };
        if let Some((at, to)) = interval {
            portions.push((at, to, low.max(self.low_lane), high.min(self.high_lane)));
        }
        if high > self.high_lane {
            portions.push((start, end, self.high_lane + 1, high));
        }
        Ok(portions
            .into_iter()
            .map(|(a, b, l, r)| (self.orient((a, l)), self.orient((b, r))))
            .collect())
    }

    fn property_interval(self, first: u32, last: u32) -> Option<(u32, u32)> {
        if self.insert && last >= self.start {
            let count = self.count();
            let new_first = if first >= self.start {
                first + count
            } else {
                first
            };
            return (new_first < self.axis_limit())
                .then(|| (new_first, (last + count).min(self.axis_limit() - 1)));
        }
        self.interval(first, last).ok().flatten()
    }
}

impl WorkbookSession {
    /// Shift a stripe of cells or whole rows/columns, keeping the workbook package and its metadata together.
    pub fn shift_cells_with_metadata(
        &mut self,
        sheet: usize,
        range: CellMerge,
        vertical: bool,
        insert: bool,
    ) -> Result<(), Error> {
        let shift = Shift::new(range, vertical, insert)?;
        if let Some(rules) = self.check_sheet(self.sheet_at(sheet))? {
            rules.check_protection()?;
        }
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let target = self
            .sheet_names()
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut replacements = BTreeMap::new();
        let edit = shift.edit();
        let (mut workbook, canonical) = trees(&mut package, &parts.main)?;
        metadata::adjust_defined_names(&mut workbook, self.sheet_names(), target, &edit);
        mark_for_recalculation(&mut workbook, &canonical);
        replacements.insert(opc::normalize(&parts.main), opc::encode_xml(&workbook));
        detach_calc_chain(&mut package, &parts.main, &mut replacements)?;
        metadata::shift_pivot_sources(&mut package, &parts.main, target, shift, &mut replacements)?;
        for (index, part) in parts.sheets.iter().enumerate() {
            let Some(part) = part else {
                continue;
            };
            let (mut worksheet, _) = trees(&mut package, part)?;
            let host = self
                .sheet_names()
                .get(index)
                .ok_or(Error::SheetIndex(index))?;
            let is_target = index == sheet;
            let changed = cells::adjust(
                &mut worksheet,
                host,
                target,
                &edit,
                is_target.then_some(shift),
            )?;
            let links_changed =
                metadata::adjust_formula_elements(&mut worksheet, host, target, &edit);
            if is_target {
                metadata::shift_sheet(&mut worksheet, shift)?;
            }
            metadata::shift_related(
                &mut package,
                part,
                is_target.then_some(shift),
                (host, target),
                &edit,
                &mut replacements,
                &mut worksheet,
            )?;
            if changed || links_changed || is_target {
                replacements.insert(opc::normalize(part), opc::encode_xml(&worksheet));
            }
        }
        self.install_structural_bytes(opc::rewrite_parts(&bytes, &PACKAGE_LIMITS, replacements)?)?;
        self.recalculate_all();
        Ok(())
    }
}

fn detach_calc_chain(
    package: &mut LazyPackage<'_>,
    main: &str,
    replacements: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), Error> {
    let rels = opc::rels_path(main);
    let Some(bytes) = package.read(&rels)? else {
        return Ok(());
    };
    let mut root = xml_tree::parse(&bytes)
        .map_err(|_| Error::Edit("The workbook relationships are invalid."))?;
    let count = root.children.len();
    root.children.retain(|child| !matches!(child, Node::El(el) if el.is(Local("Relationship")) && el.attr("Type").is_some_and(|ty| ty.ends_with("/calcChain"))));
    if root.children.len() != count {
        replacements.insert(opc::normalize(&rels), opc::encode_xml(&root));
    }
    Ok(())
}

fn range_coords(text: &str) -> Result<(Coord, Coord), Error> {
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    let first = worksheet::cell_ref(first)?;
    let last = worksheet::cell_ref(last)?;
    if first.0 > last.0 || first.1 > last.1 {
        return Err(Error::Edit("A worksheet metadata range is reversed."));
    }
    Ok((first, last))
}

fn print_range(first: Coord, last: Coord) -> String {
    let first_ref = worksheet::reference(first);
    if first == last {
        first_ref
    } else {
        format!("{first_ref}:{}", worksheet::reference(last))
    }
}

fn put_text(el: &mut El, value: String) {
    el.children = vec![Node::Text(value)];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, HyperlinkDestination, new_workbook};
    use calamine::{Data, Reader, Xlsx};

    const SHEET: &str = "xl/worksheets/sheet1.xml";
    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    fn range(first: Coord, last: Coord) -> CellMerge {
        CellMerge {
            first_row: first.0,
            first_col: first.1,
            last_row: last.0,
            last_col: last.1,
        }
    }

    #[test]
    fn row_shifts_move_cell_notes_merges_validations_and_defined_names() -> Result<(), Error> {
        let original = new_workbook()?;
        let worksheet = format!(
            r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><dimension ref="A1:D4"/><sheetData>
          <row r="2" ht="25" customHeight="1"><c r="A2"><v>7</v></c><c r="C2"><f>A2</f><v>7</v></c></row>
          <row r="3" hidden="1"><c r="A3"><v>8</v></c></row>
          </sheetData><mergeCells count="1"><mergeCell ref="C2:D2"/></mergeCells>
          <conditionalFormatting sqref="A2:A3"><cfRule type="expression" priority="1"><formula>A2&gt;5</formula></cfRule></conditionalFormatting>
          <dataValidations count="1"><dataValidation type="list" sqref="B2:B3"><formula1>$A$2:$A$3</formula1></dataValidation></dataValidations>
          <hyperlinks><hyperlink ref="A2" location="Sheet1!A3"/></hyperlinks></worksheet>"#
        );
        let mut package = LazyPackage::open(&original, &PACKAGE_LIMITS)?;
        let main = "xl/workbook.xml";
        let (mut workbook, _) = trees(&mut package, main)?;
        workbook.push(
            El::new("definedNames").with_child(
                El::new("definedName")
                    .with_attr("name", "Costs")
                    .with_text("Sheet1!$A$2:$A$3"),
            ),
        );
        let bytes = opc::rewrite_parts(
            &original,
            &PACKAGE_LIMITS,
            BTreeMap::from([
                (SHEET.to_owned(), worksheet.into_bytes()),
                (main.to_owned(), opc::encode_xml(&workbook)),
            ]),
        )?;
        let mut book = WorkbookSession::open(bytes.clone().into())?;
        book.create_cell_note(0, 1, 0, "Source note")?;
        book.shift_cells_with_metadata(
            0,
            range((0, 0), (0, worksheet::MAX_COLUMNS - 1)),
            true,
            true,
        )?;
        let saved = book.save_bytes()?;
        let mut independent = Xlsx::new(std::io::Cursor::new(&saved)).unwrap();
        let cells = independent.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(cells.get_value((2, 0)), Some(&Data::Float(7.)));
        assert_eq!(cells.get_value((2, 2)), Some(&Data::Float(7.)));
        assert_eq!(cells.get_value((3, 0)), Some(&Data::Float(8.)));
        if let Some(path) = std::env::var_os("SKAF_SHEETS_STRUCTURAL_CAPTURE") {
            let path = std::path::PathBuf::from(path);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("original.xlsx"), &bytes).unwrap();
            std::fs::write(path.join("shifted-rows.xlsx"), &saved).unwrap();
        }
        let copy = WorkbookSession::open(saved.into())?;
        let layout = copy.sheet_layout(0).unwrap();
        assert!(layout.row_heights_px.contains_key(&2));
        assert!(layout.hidden_rows.contains(&3));
        assert_eq!(layout.merges, [range((2, 2), (2, 3))]);
        assert_eq!(copy.cell_comment(0, 2, 0), Some("Source note"));
        assert_eq!(copy.cell(0, 2, 2)?.formula.as_deref(), Some("A3"));
        assert_eq!(
            copy.validation_list(0, 2, 1)
                .unwrap()
                .into_iter()
                .map(|cell| cell.text)
                .collect::<Vec<_>>(),
            ["7", "8"]
        );
        assert!(matches!(
            copy.hyperlink_destination(0, 2, 0),
            Some(HyperlinkDestination::Cell(0, 3, 0))
        ));
        let named = copy
            .named_ranges()
            .iter()
            .find(|name| name.name == "Costs")
            .unwrap();
        assert_eq!(named.first_cell, (0, 2, 0));
        assert_eq!(named.last_cell, (0, 3, 0));
        assert_eq!(
            WorkbookSession::open(bytes.into())?
                .cell(0, 1, 2)?
                .formula
                .as_deref(),
            Some("A2")
        );
        Ok(())
    }

    #[test]
    fn whole_column_insert_and_delete_keep_table_schema_filters_and_widths() -> Result<(), Error> {
        let worksheet = format!(
            r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><cols><col min="2" max="2" width="21" customWidth="1"/></cols>
          <sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Amount</t></is></c></row>
          <row r="2"><c r="A2" t="inlineStr"><is><t>X</t></is></c><c r="B2"><v>9</v></c></row></sheetData>
          <tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#
        );
        let table = format!(
            r#"<table xmlns="{NS}" name="Items" id="1" displayName="Items" ref="A1:B2">
          <autoFilter ref="A1:B2"><filterColumn colId="1"><filters><filter val="9"/></filters></filterColumn></autoFilter>
          <tableColumns count="2"><tableColumn id="1" name="Item"/><tableColumn id="2" name="Amount"/></tableColumns></table>"#
        );
        let original = new_workbook()?;
        let mut rels = opc::RelsOut::default();
        rels.add("table", "../tables/table1.xml", false);
        let rels_path = opc::rels_path(SHEET);
        let bytes = opc::rewrite_parts_with_additions(
            &original,
            &PACKAGE_LIMITS,
            BTreeMap::from([(SHEET.to_owned(), worksheet.into_bytes())]),
            BTreeMap::from([
                (rels_path, rels.to_xml()),
                ("xl/tables/table1.xml".into(), table.into_bytes()),
            ]),
        )?;
        let mut book = WorkbookSession::open(bytes.into())?;
        let stripe = range((0, 1), (worksheet::MAX_ROWS - 1, 1));
        book.shift_cells_with_metadata(0, stripe, false, true)?;
        let inserted = WorkbookSession::open(book.save_bytes()?.into())?;
        let table = inserted.sheet_tables(0).next().unwrap().1;
        assert_eq!(table.range, range((0, 0), (1, 2)));
        assert_eq!(table.column_names, ["Item", "Column1", "Amount"]);
        assert_eq!(inserted.grid_cell(0, 0, 1)?.unwrap().text, "Column1");
        assert_eq!(
            inserted.auto_filter(0, 0, 2).unwrap().selected.unwrap(),
            ["9"]
        );
        assert!(
            inserted
                .sheet_layout(0)
                .unwrap()
                .col_widths_px
                .contains_key(&2)
        );
        book.shift_cells_with_metadata(0, stripe, false, false)?;
        let roundtrip = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(
            roundtrip.sheet_tables(0).next().unwrap().1.column_names,
            ["Item", "Amount"]
        );
        assert_eq!(
            roundtrip.auto_filter(0, 0, 1).unwrap().selected.unwrap(),
            ["9"]
        );
        assert_eq!(roundtrip.grid_cell(0, 1, 1)?.unwrap().text, "9");
        book.shift_cells_with_metadata(
            0,
            range((0, 0), (1, worksheet::MAX_COLUMNS - 1)),
            true,
            false,
        )?;
        let cleared = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(cleared.sheet_tables(0).count(), 0);
        Ok(())
    }

    #[test]
    fn structural_edits_update_data_table_input_locations() -> Result<(), Error> {
        let original = new_workbook()?;
        let worksheet = format!(
            r#"<worksheet xmlns="{NS}"><sheetData>
          <row r="1"><c r="A1"><v>2</v></c><c r="D1"><f t="dataTable" ref="D1:E2" dt2D="1" r1="A1" r2="A2"/><v>6</v></c></row>
          <row r="2"><c r="A2"><v>3</v></c></row></sheetData></worksheet>"#
        );
        let bytes = opc::rewrite_parts(
            &original,
            &PACKAGE_LIMITS,
            BTreeMap::from([(SHEET.into(), worksheet.into_bytes())]),
        )?;
        let mut book = WorkbookSession::open(bytes.into())?;
        book.shift_cells_with_metadata(0, range((0, 0), (0, 0)), true, true)?;
        let saved = book.save_bytes()?;
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let (sheet, _) = trees(&mut package, SHEET)?;
        let table = sheet.find_all(Local("f")).next().unwrap();
        assert_eq!(table.attr("r1"), Some("A2"));
        assert_eq!(table.attr("r2"), Some("A3"));
        book.shift_cells_with_metadata(0, range((1, 0), (1, 0)), true, false)?;
        let saved = book.save_bytes()?;
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let (sheet, _) = trees(&mut package, SHEET)?;
        let table = sheet.find_all(Local("f")).next().unwrap();
        assert_eq!(table.attr("r1"), None);
        assert_eq!(table.attr("del1"), Some("1"));
        assert_eq!(table.attr("r2"), Some("A2"));
        Ok(())
    }

    #[test]
    fn shifting_part_of_a_fixed_array_is_atomic() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_cell(0, 0, 0, CellValue::Number(3.))?;
        book.edit_legacy_array(0, range((0, 2), (2, 3)), "SEQUENCE(3,2)")?;
        let snapshot = book.save_bytes()?;
        assert!(
            book.shift_cells_with_metadata(0, range((1, 2), (1, 2)), true, false)
                .is_err()
        );
        assert_eq!(book.save_bytes()?, snapshot);
        assert_eq!(book.grid_cell(0, 2, 3)?.unwrap().text, "6");
        Ok(())
    }

    #[test]
    fn partial_cell_shift_preserves_disjoint_validation_and_hyperlink_ranges() -> Result<(), Error>
    {
        let input = new_workbook()?;
        let worksheet = format!(
            r#"<worksheet xmlns="{NS}"><sheetData/>
          <dataValidations count="1"><dataValidation type="list" sqref="A2:B3"><formula1>"One,Two"</formula1></dataValidation></dataValidations>
          <hyperlinks><hyperlink ref="A2:B3" location="Sheet1!D5"/></hyperlinks></worksheet>"#
        );
        let bytes = opc::rewrite_parts(
            &input,
            &PACKAGE_LIMITS,
            BTreeMap::from([(SHEET.into(), worksheet.into_bytes())]),
        )?;
        let mut book = WorkbookSession::open(bytes.into())?;
        book.shift_cells_with_metadata(0, range((1, 1), (1, 1)), true, true)?;
        let copy = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(copy.validation_list(0, 1, 0).is_some());
        assert!(copy.validation_list(0, 1, 1).is_none());
        assert!(copy.validation_list(0, 3, 1).is_some());
        assert!(matches!(
            copy.hyperlink_destination(0, 3, 1),
            Some(HyperlinkDestination::Cell(0, 4, 3))
        ));
        Ok(())
    }
}
