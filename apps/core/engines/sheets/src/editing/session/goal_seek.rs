//! Find an input value that drives a worksheet formula to a requested result.

use super::{CellKind, CellValue, WorkbookSession};
use crate::Error;

impl WorkbookSession {
    /// Solve for one numeric input on the same sheet using a finite bracket.
    /// The worksheet changes only after a result meets the target tolerance.
    pub fn seek_formula_result(
        &mut self,
        sheet: usize,
        result: (u32, u32),
        input: (u32, u32),
        target: f64,
        bounds: (f64, f64),
    ) -> Result<f64, Error> {
        let (mut low, mut high) = bounds;
        if result == input
            || !target.is_finite()
            || !low.is_finite()
            || !high.is_finite()
            || low >= high
        {
            return Err(Error::Edit(
                "Choose distinct cells and a finite input interval in ascending order.",
            ));
        }
        if self.cell(sheet, result.0, result.1)?.formula.is_none() {
            return Err(Error::Edit("Select a formula cell for Goal Seek."));
        }
        let original = self.cell(sheet, input.0, input.1)?;
        if original.formula.is_some()
            || original
                .value
                .is_some_and(|value| value.kind != CellKind::Number)
        {
            return Err(Error::Edit(
                "The input cell must contain a number or be blank.",
            ));
        }
        let mut probe = self.clone();
        let mut evaluate = |input_value| {
            probe.set_cell(sheet, input.0, input.1, CellValue::Number(input_value))?;
            let cell = probe.cell(sheet, result.0, result.1)?;
            cell.value
                .filter(|value| value.kind == CellKind::Number)
                .and_then(|value| value.text.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or(Error::Edit(
                    "The formula did not return a finite number inside the interval.",
                ))
        };
        let tolerance = 1e-9_f64 * target.abs().max(1.);
        let close = |value: f64| (value - target).abs() <= tolerance;
        let first = evaluate(low)?;
        let last = evaluate(high)?;
        let found = if close(first) {
            Some(low)
        } else if close(last) {
            Some(high)
        } else if (first < target) == (last < target) {
            None
        } else {
            let low_side = first < target;
            let mut found = None;
            for _ in 0..64 {
                let middle = low.midpoint(high);
                if middle == low || middle == high {
                    break;
                }
                let value = evaluate(middle)?;
                if close(value) {
                    found = Some(middle);
                    break;
                }
                if (value < target) == low_side {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            found
        };
        let Some(value) = found else {
            return Err(Error::Edit(
                "Goal Seek could not reach the target in the input interval.",
            ));
        };
        probe.set_cell(sheet, input.0, input.1, CellValue::Number(value))?;
        *self = probe;
        Ok(value)
    }
}

#[test]
fn goal_seek_inserts_the_solution_without_leaving_failed_probes() -> Result<(), Error> {
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Number(2.))?;
    book.set_cell(0, 0, 1, CellValue::Formula("A1^2+5"))?;
    assert!(
        book.seek_formula_result(0, (0, 1), (0, 0), 100., (0., 5.))
            .is_err()
    );
    assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "2");
    let result = book.seek_formula_result(0, (0, 1), (0, 0), 30., (1., 9.))?;
    assert_eq!(result, 5.);
    assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "30");
    Ok(())
}
