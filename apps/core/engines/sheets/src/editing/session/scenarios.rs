//! Worksheet scenarios stored with Excel's native OOXML scenario records.

use std::collections::BTreeSet;

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellEdit, CellKind, CellState, CellValue, WorkbookSession, grid};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, qualified, trees},
};

const MAX_INPUTS: usize = 32;
const MAX_SCENARIOS: usize = 256;
const INPUT_ERROR: Error = Error::Edit("A scenario needs 1 to 32 cells containing numbers.");
const MISSING: Error = Error::Edit("This scenario is unavailable.");
const FOLLOWING_SECTIONS: &[&str] = &[
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorksheetScenario {
    pub name: String,
    pub can_show: bool,
    pub can_delete: bool,
}

type ChangingCells = Vec<((u32, u32), f64)>;

impl WorkbookSession {
    pub fn worksheet_scenarios(&self, position: usize) -> Result<Vec<WorksheetScenario>, Error> {
        let physical = self.sheet_at(position);
        self.check_sheet(physical)?;
        let Some(path) = self
            .model
            .parts
            .sheets
            .get(physical)
            .and_then(Option::as_deref)
        else {
            return Ok(Vec::new());
        };
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let (_, sheet) = trees(&mut package, path)?;
        Ok(scenarios(&sheet)
            .filter(|scenario| !flag(scenario, "hidden"))
            .map(|scenario| WorksheetScenario {
                name: scenario.attr("name").unwrap_or_default().to_owned(),
                can_show: read_inputs(scenario).is_ok(),
                can_delete: !flag(scenario, "locked"),
            })
            .collect())
    }

    pub fn capture_worksheet_scenario(
        &mut self,
        position: usize,
        name: &str,
        first: (u32, u32),
        last: (u32, u32),
    ) -> Result<bool, Error> {
        let name = name.trim();
        if name.is_empty()
            || name.encode_utf16().count() > 255
            || !name.chars().all(xml_tree::is_xml_char)
        {
            return Err(Error::Edit(
                "Enter a scenario name with 1 to 255 characters.",
            ));
        }
        let first = grid::coordinate(first.0, first.1)?;
        let last = grid::coordinate(last.0, last.1)?;
        if first.0 > last.0
            || first.1 > last.1
            || u64::from(last.0 - first.0 + 1) * u64::from(last.1 - first.1 + 1) > MAX_INPUTS as u64
        {
            return Err(INPUT_ERROR);
        }

        let mut inputs = Vec::new();
        for row in first.0..=last.0 {
            for column in first.1..=last.1 {
                self.check_edit_target((self.sheet_at(position), row, column))?;
                let cell = self.cell(position, row, column)?;
                let number = cell
                    .value
                    .filter(|value| {
                        cell.formula.is_none()
                            && cell.state == CellState::Literal
                            && value.kind == CellKind::Number
                    })
                    .and_then(|value| finite_number(&value.text))
                    .ok_or(INPUT_ERROR)?;
                inputs.push((grid::reference((row, column)), number));
            }
        }

        self.edit_scenarios(position, |worksheet| {
            if scenarios(worksheet).any(|scenario| has_name(scenario, name)) {
                return Err(Error::Edit("A scenario already uses this name."));
            }
            if scenarios(worksheet).count() >= MAX_SCENARIOS {
                return Err(Error::Edit("This worksheet already has 256 scenarios."));
            }
            let input_tag = qualified(worksheet, "inputCells");
            let mut scenario = El::new(qualified(worksheet, "scenario"))
                .with_attr("name", name)
                .with_attr("count", inputs.len());
            for (reference, number) in inputs {
                scenario.children.push(Node::El(
                    El::new(input_tag.clone()).with_attr("r", reference).with_attr("val", number),
                ));
            }
            if worksheet.child(Local("scenarios")).is_none() {
                let index = worksheet.children.iter().position(
                    |child| matches!(child, Node::El(element) if FOLLOWING_SECTIONS.iter().any(|name| element.is(Local(name)))),
                ).unwrap_or(worksheet.children.len());
                let collection = El::new(qualified(worksheet, "scenarios"));
                worksheet.children.insert(index, Node::El(collection));
            }
            worksheet.child_mut(Local("scenarios")).ok_or(Error::UnsupportedEdit)?
                .children.push(Node::El(scenario));
            Ok(true)
        })
    }

    pub fn show_worksheet_scenario(&mut self, position: usize, name: &str) -> Result<bool, Error> {
        let physical = self.sheet_at(position);
        if let Some(rules) = self.check_sheet(physical)? {
            rules.check_protection()?;
        }
        let path = self
            .model
            .parts
            .sheets
            .get(physical)
            .and_then(Option::as_deref)
            .ok_or(MISSING)?;
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let (_, worksheet) = trees(&mut package, path)?;
        let scenario = scenarios(&worksheet)
            .find(|scenario| has_name(scenario, name) && !flag(scenario, "hidden"))
            .ok_or(MISSING)?;
        let inputs = read_inputs(scenario)?;
        for &((row, col), _) in &inputs {
            if self.cell(position, row, col)?.formula.is_some() {
                return Err(Error::Edit("A scenario input cell now contains a formula."));
            }
        }
        let edits = inputs
            .iter()
            .map(|&((row, column), number)| CellEdit {
                sheet: position,
                row,
                column,
                value: CellValue::Number(number),
            })
            .collect::<Vec<_>>();
        self.apply(&edits)?;
        Ok(true)
    }

    pub fn delete_worksheet_scenario(
        &mut self,
        position: usize,
        name: &str,
    ) -> Result<bool, Error> {
        self.edit_scenarios(position, |worksheet| {
            let collection = worksheet.child_mut(Local("scenarios")).ok_or(MISSING)?;
            let index = collection.children.iter().position(
                |child| matches!(child, Node::El(scenario) if scenario.is(Local("scenario")) && has_name(scenario, name)),
            ).ok_or(MISSING)?;
            if matches!(&collection.children[index], Node::El(scenario) if flag(scenario, "hidden") || flag(scenario, "locked")) {
                return Err(Error::Edit("This scenario is locked or hidden."));
            }
            collection.children.remove(index);
            // Optional presentation positions use scenario indices.
            collection.remove_attr("current");
            collection.remove_attr("show");
            if !collection.elements().any(|element| element.is(Local("scenario"))) {
                worksheet.children.retain(|child| !matches!(child, Node::El(element) if element.is(Local("scenarios")) && element.elements().next().is_none()));
            }
            Ok(true)
        })
    }

    fn edit_scenarios(
        &mut self,
        position: usize,
        edit: impl FnOnce(&mut El) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        if let Some(rules) = self.check_sheet(self.sheet_at(position))? {
            rules.check_protection()?;
        }
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let part = parts
            .sheets
            .get(position)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = trees(&mut package, part)?;
        if !edit(&mut worksheet)? {
            return Ok(false);
        }
        let bytes = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            [(opc::normalize(part), opc::encode_xml(&worksheet))].into(),
        )?;
        self.install_structural_bytes(bytes)?;
        Ok(true)
    }
}

fn scenarios(sheet: &El) -> impl Iterator<Item = &El> {
    sheet
        .child(Local("scenarios"))
        .into_iter()
        .flat_map(El::elements)
        .filter(|element| element.is(Local("scenario")))
}

fn has_name(scenario: &El, name: &str) -> bool {
    scenario
        .attr("name")
        .is_some_and(|value| gridcraft_engine::formula::same_name(value, name))
}

fn flag(element: &El, name: &str) -> bool {
    matches!(element.attr(name), Some("1" | "true"))
}

fn finite_number(value: &str) -> Option<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

fn read_inputs(scenario: &El) -> Result<ChangingCells, Error> {
    const UNSUPPORTED: Error = Error::Edit(
        "This scenario cannot be shown. Select a scenario with up to 32 numeric input values.",
    );
    let mut seen = BTreeSet::new();
    let mut inputs = Vec::new();
    for cell in scenario
        .elements()
        .filter(|element| element.is(Local("inputCells")))
    {
        if inputs.len() == MAX_INPUTS || flag(cell, "deleted") || flag(cell, "undone") {
            return Err(UNSUPPORTED);
        }
        let target = grid::cell_ref(cell.attr("r").ok_or(UNSUPPORTED)?)?;
        let number = cell
            .attr("val")
            .and_then(finite_number)
            .ok_or(UNSUPPORTED)?;
        if !seen.insert(target) {
            return Err(UNSUPPORTED);
        }
        inputs.push((target, number));
    }
    if inputs.is_empty() {
        return Err(UNSUPPORTED);
    }
    Ok(inputs)
}

#[test]
fn worksheet_scenarios_reopen_show_recalculate_shift_and_delete() -> Result<(), Error> {
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Number(8.))?;
    book.set_cell(0, 0, 1, CellValue::Number(3.))?;
    book.set_cell(0, 0, 2, CellValue::Formula("=A1*B1"))?;
    assert!(book.capture_worksheet_scenario(0, "Base", (0, 0), (0, 1))?);
    assert!(
        book.capture_worksheet_scenario(0, "base", (0, 0), (0, 1))
            .is_err()
    );
    assert!(
        book.capture_worksheet_scenario(0, "Mixed", (0, 0), (0, 2))
            .is_err()
    );

    book.set_cell(0, 0, 0, CellValue::Number(10.))?;
    assert!(book.capture_worksheet_scenario(0, "Alternative", (0, 0), (0, 1))?);
    let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(
        book.worksheet_scenarios(0)?
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["Base", "Alternative"]
    );
    assert_eq!(book.cell(0, 0, 2)?.value.unwrap().text, "30");
    assert!(book.show_worksheet_scenario(0, "Base")?);
    assert_eq!(book.cell(0, 0, 2)?.value.unwrap().text, "24");

    let first_row = super::CellMerge {
        first_row: 0,
        first_col: 0,
        last_row: 0,
        last_col: grid::MAX_COLUMNS - 1,
    };
    book.shift_cells_with_metadata(0, first_row, true, true)?;
    assert!(book.show_worksheet_scenario(0, "Alternative")?);
    assert!(book.cell(0, 0, 0)?.value.is_none());
    assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "10");
    book.set_cell(0, 1, 1, CellValue::Formula("=2+2"))?;
    assert!(book.show_worksheet_scenario(0, "Base").is_err());
    assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "10");
    assert!(book.delete_worksheet_scenario(0, "Alternative")?);
    let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(reopened.worksheet_scenarios(0)?.len(), 1);

    if let Some(dir) = std::env::var_os("SKAF_SHEET_SCENARIO_CAPTURE") {
        let file = std::path::Path::new(&dir).join("worksheet-scenario.xlsx");
        std::fs::write(file, reopened.save_bytes()?).expect("save the scenario workbook");
    }
    Ok(())
}
