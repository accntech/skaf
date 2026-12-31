//! Plan fill series against a bounded snapshot of the worksheet's seed cells.
use std::{collections::BTreeMap, sync::Arc};

use gridcraft_engine::{
    Selection,
    cmd::Ctx,
    core::{
        CellRef, DateSystem, RangeRef, Value,
        date::{datetime_from_serial, days_in_month_in, serial_from_ymd},
    },
    fill::{self, DateUnit, FillMode},
    model::{Cell, NumFmt, Sheet, Style, StyleId, Workbook},
    numfmt::NumberFormat,
};

use super::{CellKind, CellMerge, Error, MAX_EDITS, WorkbookSession, grid};
use crate::editing::{Coord, MAX_EDIT_BYTES};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutofillMode {
    Automatic,
    Alternate,
    Extend,
    CalendarDays,
    Weekdays,
    Months,
    Years,
    LinearTrend,
    GrowthTrend,
}

impl From<AutofillMode> for FillMode {
    fn from(mode: AutofillMode) -> Self {
        match mode {
            AutofillMode::Automatic => Self::Series,
            AutofillMode::Alternate => Self::Alternate,
            AutofillMode::Extend => Self::Extend,
            AutofillMode::CalendarDays => Self::Dates(DateUnit::Day),
            AutofillMode::Weekdays => Self::Dates(DateUnit::Weekday),
            AutofillMode::Months => Self::Dates(DateUnit::Month),
            AutofillMode::Years => Self::Dates(DateUnit::Year),
            AutofillMode::LinearTrend => Self::LinearTrend,
            AutofillMode::GrowthTrend => Self::GrowthTrend,
        }
    }
}

pub enum AutofillValue {
    Number(f64),
    Text(String),
}

impl WorkbookSession {
    /// Plan the new literal values only. Callers still translate copied formulas
    /// and commit values and formatting with the workbook's normal editing APIs.
    pub fn autofill_series(
        &self,
        sheet: usize,
        source: CellMerge,
        target: CellMerge,
        mode: AutofillMode,
    ) -> Result<BTreeMap<Coord, AutofillValue>, Error> {
        let source = checked_range(source)?;
        let target = checked_range(target)?;
        if source == target {
            return Ok(BTreeMap::new());
        }
        if !fill::holds_source_in_corner(source, target)
            || (source.width() != target.width() && source.height() != target.height())
        {
            return Err(Error::Edit(
                "Extend the selection in one direction to fill.",
            ));
        }
        let mut snapshot = Workbook::new();
        if self.model.parts.date_1904 {
            snapshot.date_system = DateSystem::D1904;
        }
        let calendar = snapshot.styles.intern(Style {
            num_fmt: NumFmt(Arc::from("yyyy-mm-dd")),
            ..Style::default()
        });
        let clock = snapshot.styles.intern(Style {
            num_fmt: NumFmt(Arc::from("h:mm")),
            ..Style::default()
        });
        let date_system = snapshot.date_system;
        let seed_sheet = snapshot
            .sheet_mut(0)
            .ok_or(Error::Edit("The AutoFill worksheet is missing."))?;
        let mut remaining = MAX_EDIT_BYTES;
        for row in source.start.row..=source.end.row {
            for column in source.start.col..=source.end.col {
                let position = CellRef::new(row, column);
                let cell = self.cell(sheet, row, column)?;
                let seed = if cell.formula.is_some() {
                    // Logical values cannot join number or text series, just like formulas.
                    Cell::value(Value::Bool(false))
                } else if let Some(cell) = cell.value {
                    match cell.kind {
                        CellKind::Boolean => Cell::value(Value::Bool(false)),
                        CellKind::Text => {
                            remaining = remaining
                                .checked_sub(cell.text.len())
                                .ok_or(Error::TooLarge)?;
                            Cell::value(Value::text(cell.text))
                        }
                        CellKind::Number => {
                            let number = cell.text.parse::<f64>().map_err(|_| {
                                Error::Edit("The source includes an invalid number.")
                            })?;
                            let date_shape =
                                self.resolved_cell_style(sheet, row, column)
                                    .and_then(|style| {
                                        NumberFormat::parse_cached(style.number_format_code())
                                            .date_shape(number)
                                    });
                            match date_shape {
                                Some((true, _)) => Cell::styled(Value::number(number), calendar),
                                Some((false, true)) => Cell::styled(Value::number(number), clock),
                                _ => Cell::value(Value::number(number)),
                            }
                        }
                    }
                } else {
                    continue;
                };
                seed_sheet.set_cell(position, seed);
            }
        }
        let vertical = source.height() != target.height();
        let month_end = month_end_series(seed_sheet, source, calendar, vertical, date_system, mode);
        let mut selection = Selection::default();
        let mut context = Ctx {
            wb: snapshot,
            changed: Vec::new(),
            structural: false,
            recalc_all: false,
            sel: &mut selection,
            fit_rows: Vec::new(),
            protection_checked: false,
            edits: Vec::new(),
        };
        fill::fill(&mut context, 0, source, target, mode.into()).map_err(|_| {
            Error::Edit(match mode {
                AutofillMode::LinearTrend => "Linear Trend needs a number in every source cell.",
                AutofillMode::GrowthTrend => {
                    "Growth Trend needs numbers that are all above zero or all below zero."
                }
                _ => "The selection could not be filled.",
            })
        })?;
        let sheet = context
            .wb
            .sheet(0)
            .ok_or(Error::Edit("The AutoFill worksheet is missing."))?;
        let mut remaining = MAX_EDIT_BYTES;
        let mut values = BTreeMap::new();
        for (_, position) in context.changed {
            let line = if vertical { position.col } else { position.row };
            let offset = if vertical {
                i64::from(position.row) - i64::from(source.start.row)
            } else {
                i64::from(position.col) - i64::from(source.start.col)
            };
            let fallback = sheet.cell(position).map(|cell| &cell.value);
            let calendar_value = month_end
                .get(&line)
                .and_then(|series| series.at(offset, date_system))
                .map(Value::Number);
            let value = match calendar_value.as_ref().or(fallback) {
                Some(Value::Number(number)) => AutofillValue::Number(*number),
                Some(Value::Text(text)) => {
                    remaining = remaining.checked_sub(text.len()).ok_or(Error::TooLarge)?;
                    AutofillValue::Text(text.to_string())
                }
                Some(Value::Error(_)) => {
                    return Err(Error::Edit(
                        "The series exceeds the supported number range.",
                    ));
                }
                _ => continue,
            };
            values.insert((position.row, position.col), value);
        }
        Ok(values)
    }
}

struct MonthEndSeries {
    first: i64,
    step: i64,
    time: f64,
}

impl MonthEndSeries {
    fn at(&self, offset: i64, system: DateSystem) -> Option<f64> {
        let index = self.first.checked_add(self.step.checked_mul(offset)?)?;
        let year = index.div_euclid(12);
        let month = index.rem_euclid(12) + 1;
        let end = days_in_month_in(system, i32::try_from(year).ok()?, month as u32);
        Some(serial_from_ymd(system, year, month, i64::from(end))? + self.time)
    }
}

/// Variable month lengths make a series such as Jan 31, Feb 29 look like a
/// fixed day interval. Keep the end-of-month pattern when every seed fits it.
fn month_end_series(
    sheet: &Sheet,
    source: RangeRef,
    calendar: StyleId,
    vertical: bool,
    date_system: DateSystem,
    mode: AutofillMode,
) -> BTreeMap<u32, MonthEndSeries> {
    if !matches!(
        mode,
        AutofillMode::Automatic | AutofillMode::Extend | AutofillMode::Months | AutofillMode::Years
    ) {
        return BTreeMap::new();
    }
    let (lanes, offsets) = if vertical {
        (
            source.start.col..=source.end.col,
            source.start.row..=source.end.row,
        )
    } else {
        (
            source.start.row..=source.end.row,
            source.start.col..=source.end.col,
        )
    };
    if offsets.start() == offsets.end() {
        return BTreeMap::new();
    }
    lanes
        .filter_map(|lane| {
            let mut samples = offsets.clone().map(|offset| {
                let position = if vertical {
                    CellRef::new(offset, lane)
                } else {
                    CellRef::new(lane, offset)
                };
                let cell = sheet.cell(position).filter(|cell| cell.style == calendar)?;
                let serial = cell.value.as_f64()?;
                let date = datetime_from_serial(date_system, serial)?;
                (date.day == days_in_month_in(date_system, date.year, date.month)).then(|| {
                    (
                        i64::from(date.year) * 12 + i64::from(date.month) - 1,
                        serial.fract(),
                    )
                })
            });
            let (first, time) = samples.next()??;
            let (second, second_time) = samples.next()??;
            let step = second - first;
            if step == 0
                || (mode == AutofillMode::Years && step % 12 != 0)
                || (second_time - time).abs() > 1e-8
                || samples.enumerate().any(|(index, sample)| {
                    !sample.is_some_and(|(month, fraction)| {
                        month == first + step * (index as i64 + 2)
                            && (fraction - time).abs() <= 1e-8
                    })
                })
            {
                return None;
            }
            Some((lane, MonthEndSeries { first, step, time }))
        })
        .collect()
}

fn checked_range(range: CellMerge) -> Result<RangeRef, Error> {
    grid::coordinate(range.first_row, range.first_col)?;
    grid::coordinate(range.last_row, range.last_col)?;
    if range.first_row > range.last_row
        || range.first_col > range.last_col
        || range.area() > MAX_EDITS as u64
    {
        return Err(Error::Edit("Select a smaller range to fill."));
    }
    Ok(RangeRef::new(
        CellRef::new(range.first_row, range.first_col),
        CellRef::new(range.last_row, range.last_col),
    ))
}
