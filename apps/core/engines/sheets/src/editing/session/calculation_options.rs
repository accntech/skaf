//! Workbook calculation preferences and recovery of iterative circular formulas.

use gridcraft_engine::{
    calc::Calc,
    core::{CellError, Value},
    model::{CalcSettings, Cell},
};
use xml_tree::{El, Local};

use super::{
    Address, CalculationSchedule, CellRef, Changes, Error, FormulaPhase, Model, Scalar, SheetOrder,
    WorkbookSession, gridcraft, sheet_position, source_scalar,
};
use crate::editing::qualified;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CalculationMode {
    #[default]
    Automatic,
    AutomaticExceptDataTables,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalculationOptions {
    pub mode: CalculationMode,
    pub iterate: bool,
    pub iterate_count: u32,
    pub iterate_delta: f64,
}

impl Default for CalculationOptions {
    fn default() -> Self {
        Self {
            mode: CalculationMode::Automatic,
            iterate: false,
            iterate_count: CalcSettings::DEFAULT_ITERATIONS,
            iterate_delta: CalcSettings::DEFAULT_CHANGE,
        }
    }
}

impl CalculationOptions {
    pub(in crate::editing) fn read(book: &El) -> Self {
        let Some(settings) = book.child(Local("calcPr")) else {
            return Self::default();
        };
        Self {
            mode: match settings.attr("calcMode") {
                Some("manual") => CalculationMode::Manual,
                Some("autoNoTable") => CalculationMode::AutomaticExceptDataTables,
                _ => CalculationMode::Automatic,
            },
            iterate: matches!(settings.attr("iterate"), Some("1" | "true")),
            iterate_count: settings
                .attr("iterateCount")
                .and_then(|count| count.parse::<u32>().ok())
                .map(|count| count.clamp(1, CalcSettings::MAX_ITERATIONS))
                .unwrap_or(CalcSettings::DEFAULT_ITERATIONS),
            iterate_delta: settings
                .attr("iterateDelta")
                .and_then(|change| change.parse::<f64>().ok())
                .filter(|change| change.is_finite() && *change >= 0.)
                .unwrap_or(CalcSettings::DEFAULT_CHANGE),
        }
    }
}

impl WorkbookSession {
    pub fn calculation_options(&self) -> CalculationOptions {
        self.model.parts.calculation_options
    }

    pub fn set_calculation_options(&mut self, options: CalculationOptions) -> Result<bool, Error> {
        if !(1..=CalcSettings::MAX_ITERATIONS).contains(&options.iterate_count)
            || !options.iterate_delta.is_finite()
            || options.iterate_delta < 0.
        {
            return Err(Error::Edit(
                "Use 1 to 32,767 iterations and a finite, nonnegative maximum change.",
            ));
        }
        if self.calculation_options() == options {
            return Ok(false);
        }
        self.edit_workbook_metadata(|root| {
            let settings = if let Some(settings) = root.child_mut(Local("calcPr")) {
                settings
            } else {
                let new = El::new(qualified(root, "calcPr"));
                super::workbook_settings::insert_before(
                    root,
                    new,
                    &[
                        "oleSize",
                        "customWorkbookViews",
                        "pivotCaches",
                        "smartTagPr",
                        "smartTagTypes",
                        "webPublishing",
                        "fileRecoveryPr",
                        "webPublishObjects",
                        "extLst",
                    ],
                );
                root.child_mut(Local("calcPr"))
                    .ok_or(Error::UnsupportedEdit)?
            };
            settings.set_attr(
                "calcMode",
                match options.mode {
                    CalculationMode::Automatic => "auto",
                    CalculationMode::AutomaticExceptDataTables => "autoNoTable",
                    CalculationMode::Manual => "manual",
                },
            );
            settings.set_attr("iterate", u8::from(options.iterate));
            settings.set_attr("iterateCount", options.iterate_count);
            settings.set_attr("iterateDelta", options.iterate_delta.to_string());
            Ok(true)
        })?;
        if options.mode != CalculationMode::Manual {
            self.recalculate_all();
        }
        Ok(true)
    }

    pub(super) fn recalculate_if_automatic(&mut self) {
        if self.calculation_options().mode != CalculationMode::Manual {
            self.recalculate_all();
        }
    }
}

impl Model {
    pub(super) fn recalculate_iterative(
        &self,
        changes: &mut Changes,
        schedule: &mut CalculationSchedule,
        order: Option<&SheetOrder>,
    ) -> usize {
        let options = self.parts.calculation_options;
        if !options.iterate
            || schedule.pending.len() > 4096
            || !schedule
                .pending
                .values()
                .any(|phase| matches!(phase, FormulaPhase::Waiting(_)))
        {
            return 0;
        }

        let mut projection = self.calculation_book(changes, order);
        projection.calc.iterative = true;
        projection.calc.max_iterations = options.iterate_count;
        projection.calc.max_change = options.iterate_delta;
        let mut formulas = Vec::<Address>::new();
        for key @ (sheet, row, column) in self
            .source
            .keys()
            .copied()
            .filter(|key| !changes.edits.contains_key(key))
            .chain(changes.edits.keys().copied())
        {
            let position = sheet_position(order, sheet);
            let at = CellRef::new(row, column);
            let Some(projected) = projection.sheet_mut(position) else {
                continue;
            };
            // Circular spills cannot use a stable previous value. Retain the normal
            // scheduler's unavailable result for those formulas.
            if matches!(schedule.pending.get(&key), Some(FormulaPhase::Waiting(_)))
                && !self.arrays.contains_key(&key)
                && !changes.legacy_arrays.contains_key(&key)
                && let Some(cell) = projected.cells.get_mut(at)
                && cell.formula.is_some()
            {
                cell.value = self
                    .source
                    .get(&key)
                    .map(source_scalar)
                    .map_or(Value::Empty, calculation_value);
                if cell.value == Value::Error(CellError::Calc) {
                    cell.value = Value::Empty;
                }
                formulas.push(key);
            } else {
                projected.cells.set(
                    at,
                    Cell::value(calculation_value(self.lookup(changes, key))),
                );
            }
        }
        for (&(sheet, row, column), (_, value)) in &changes.spill_values {
            if let Some(projected) = projection.sheet_mut(sheet_position(order, sheet)) {
                projected.cells.set(
                    CellRef::new(row, column),
                    Cell::value(calculation_value(value.clone())),
                );
            }
        }
        if formulas.is_empty() {
            return 0;
        }
        Calc::new().recalc_all(&mut projection);
        let mut calculated = 0;
        for key @ (sheet, row, column) in formulas {
            let Some(projected) = projection.sheet(sheet_position(order, sheet)) else {
                continue;
            };
            let at = CellRef::new(row, column);
            if projected.spill_ranges.contains_key(&at) {
                continue;
            }
            let Some(cell) = projected.cell(at) else {
                continue;
            };
            let result = if cell.value == Value::Error(CellError::Calc) {
                Scalar::Unknown
            } else {
                gridcraft::output_scalar(&cell.value)
            };
            if result == Scalar::Unknown || changes.result_bytes + result.text_len() > 64 << 20 {
                continue;
            }
            changes.result_bytes += result.text_len();
            changes.results.insert(key, result);
            schedule.pending.remove(&key);
            calculated += 1;
        }
        calculated
    }
}

fn calculation_value(value: Scalar) -> Value {
    match value {
        Scalar::Blank => Value::Empty,
        Scalar::Number(number) => Value::number(number),
        Scalar::Boolean(value) => Value::Bool(value),
        Scalar::Text(text) => Value::from(text),
        Scalar::Error(error) => Value::Error(CellError::parse(error).unwrap_or(CellError::Calc)),
        Scalar::Unknown => Value::Error(CellError::Calc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn manual_mode_preserves_caches_until_explicit_recalculation() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 0, 0, CellValue::Number(2.))?;
        book.set_cell(0, 0, 1, CellValue::Formula("A1*2"))?;
        let options = CalculationOptions {
            mode: CalculationMode::Manual,
            ..book.calculation_options()
        };
        assert!(book.set_calculation_options(options)?);
        book.edit_cell(0, 0, 0, CellValue::Number(3.))?;
        assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "4");
        let mut reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(reopened.calculation_options(), options);
        assert_eq!(reopened.cell(0, 0, 1)?.value.unwrap().text, "4");
        reopened.recalculate_all();
        assert_eq!(reopened.cell(0, 0, 1)?.value.unwrap().text, "6");
        Ok(())
    }

    #[test]
    fn iterative_options_converge_and_survive_reopen() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let options = CalculationOptions {
            iterate: true,
            iterate_count: 40,
            iterate_delta: 0.000001,
            ..book.calculation_options()
        };
        book.set_calculation_options(options)?;
        book.edit_cell(0, 0, 0, CellValue::Formula("(A1+6)/2"))?;
        book.edit_cell(0, 0, 1, CellValue::Formula("A1+5"))?;
        let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        assert_eq!(reopened.calculation_options(), options);
        let displayed = reopened
            .cell(0, 0, 1)?
            .value
            .unwrap()
            .text
            .parse::<f64>()
            .unwrap();
        assert!((displayed - 11.).abs() < 0.00001);
        Ok(())
    }
}
