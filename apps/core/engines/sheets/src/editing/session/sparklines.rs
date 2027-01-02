//! Excel worksheet sparklines and their live cell sources.

use std::collections::BTreeMap;

use opc::LazyPackage;
use xml_tree::{El, Local};

use super::{CellKind, CellMerge, CellState, WorkbookSession, grid};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, qualified, trees},
};

const URI: &str = "{05C60535-1F16-4fd2-B633-F4F36F0B64E0}";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const MAX_LINES: u32 = 256;
const MAX_POINTS: u32 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SparklineKind {
    Line,
    Column,
    WinLoss,
}

impl SparklineKind {
    fn setting(self) -> Option<&'static str> {
        match self {
            Self::Line => None,
            Self::Column => Some("column"),
            Self::WinLoss => Some("stacked"),
        }
    }
}

#[derive(Debug)]
pub struct WorksheetSparkline {
    pub cell: (u32, u32),
    pub kind: SparklineKind,
    color: u32,
    source_sheet: String,
    start: (u32, u32),
    end: (u32, u32),
}

impl WorksheetSparkline {
    pub fn color(&self) -> u32 {
        self.color
    }
}

impl WorkbookSession {
    pub fn worksheet_sparklines(&self, sheet: usize) -> &[WorksheetSparkline] {
        self.model
            .sparklines
            .get(self.sheet_at(sheet))
            .map_or(&[], Vec::as_slice)
    }

    pub fn sparkline_values(&self, sparkline: &WorksheetSparkline) -> Vec<Option<f64>> {
        let Some(sheet) = self
            .sheet_names()
            .iter()
            .position(|name| name.eq_ignore_ascii_case(&sparkline.source_sheet))
        else {
            return Vec::new();
        };
        (sparkline.start.0..=sparkline.end.0)
            .flat_map(|row| {
                (sparkline.start.1..=sparkline.end.1).map(move |col| {
                    self.cell(sheet, row, col)
                        .ok()?
                        .value
                        .filter(|value| value.kind == CellKind::Number)?
                        .text
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                })
            })
            .collect()
    }

    /// Add one sparkline per source row or column next to the selection.
    pub fn insert_sparklines(
        &mut self,
        sheet: usize,
        range: CellMerge,
        kind: SparklineKind,
        by_rows: bool,
    ) -> Result<usize, Error> {
        self.check_layout_target(self.sheet_at(sheet), range.first_row, range.first_col)?;
        grid::coordinate(range.last_row, range.last_col)?;
        if range.first_row > range.last_row || range.first_col > range.last_col {
            return Err(Error::Edit("Select a rectangular source range."));
        }
        let rows = range.last_row - range.first_row + 1;
        let cols = range.last_col - range.first_col + 1;
        let (lines, points) = if by_rows { (rows, cols) } else { (cols, rows) };
        if lines > MAX_LINES || !(2..=MAX_POINTS).contains(&points) {
            return Err(Error::Edit(
                "Select up to 256 sparklines with 2 to 512 values each.",
            ));
        }
        let name = self
            .sheet_names()
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?;
        let name = format!("'{}'", name.replace('\'', "''"));
        let mut sparklines = Vec::new();
        for index in 0..lines {
            let (start, end, destination) = if by_rows {
                let row = range.first_row + index;
                (
                    (row, range.first_col),
                    (row, range.last_col),
                    (row, range.last_col + 1),
                )
            } else {
                let col = range.first_col + index;
                (
                    (range.first_row, col),
                    (range.last_row, col),
                    (range.last_row + 1, col),
                )
            };
            self.check_layout_target(self.sheet_at(sheet), destination.0, destination.1)?;
            if self.cell(sheet, destination.0, destination.1)?.state != CellState::Blank
                || self
                    .worksheet_sparklines(sheet)
                    .iter()
                    .any(|sparkline| sparkline.cell == destination)
                || self
                    .sheet_layout(sheet)
                    .is_some_and(|layout| layout.merge_at(destination.0, destination.1).is_some())
            {
                return Err(Error::Edit(
                    "Leave the sparkline destination cells empty and unmerged.",
                ));
            }
            if (start.0..=end.0).any(|row| {
                (start.1..=end.1).any(|col| {
                    self.cell(sheet, row, col).is_ok_and(|info| {
                        info.value
                            .is_some_and(|value| value.kind == CellKind::Number)
                    })
                })
            }) {
                sparklines.push((start, end, destination));
            }
        }
        if sparklines.is_empty() {
            return Err(Error::Edit("Select a source range with numeric values."));
        }
        if self.worksheet_sparklines(sheet).len() + sparklines.len() > MAX_LINES as usize {
            return Err(Error::Edit(
                "This worksheet has reached its sparkline limit.",
            ));
        }
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_deref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut xml, _) = trees(&mut package, path)?;
        if xml.child(Local("extLst")).is_none() {
            xml.push(El::new(qualified(&xml, "extLst")));
        }
        let extensions = xml.child_mut(Local("extLst")).unwrap();
        if !extensions
            .elements()
            .any(|node| node.is(Local("ext")) && node.attr("uri") == Some(URI))
        {
            extensions.push(El::new(qualified(extensions, "ext")).with_attr("uri", URI));
        }
        let ext = extensions
            .elements_mut()
            .find(|node| node.is(Local("ext")) && node.attr("uri") == Some(URI))
            .unwrap();
        if ext.child(Local("sparklineGroups")).is_none() {
            ext.push(El::new("x14:sparklineGroups").with_attr("xmlns:x14", X14));
        }
        let groups = ext.child_mut(Local("sparklineGroups")).unwrap();
        let mut group = El::new("x14:sparklineGroup")
            .with_attr("xmlns:x14", X14)
            .with_attr("xmlns:xm", XM)
            .with_attr("displayEmptyCellsAs", "gap")
            .with_child(El::new("x14:colorSeries").with_attr("rgb", "FF3459AE"));
        if let Some(setting) = kind.setting() {
            group.set_attr("type", setting);
        }
        let mut data = El::new("x14:sparklines");
        for &(start, end, destination) in &sparklines {
            data.push(
                El::new("x14:sparkline")
                    .with_child(El::new("xm:f").with_text(format!(
                        "{name}!{}:{}",
                        grid::reference(start),
                        grid::reference(end)
                    )))
                    .with_child(El::new("xm:sqref").with_text(grid::reference(destination))),
            );
        }
        group.push(data);
        groups.push(group);
        let updated = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([(opc::normalize(path), opc::encode_xml(&xml))]),
        )?;
        self.install_structural_bytes(updated)?;
        Ok(sparklines.len())
    }
}

pub(super) fn read_sparklines(sheet: &El) -> Vec<WorksheetSparkline> {
    let Some(groups) = sheet
        .child(Local("extLst"))
        .and_then(|list| {
            list.children(Local("ext"))
                .find(|ext| ext.attr("uri") == Some(URI))
        })
        .and_then(|ext| ext.child(Local("sparklineGroups")))
    else {
        return Vec::new();
    };
    groups
        .children(Local("sparklineGroup"))
        .flat_map(|group| {
            let kind = match group.attr("type") {
                Some("column") => SparklineKind::Column,
                Some("stacked") => SparklineKind::WinLoss,
                _ => SparklineKind::Line,
            };
            let color = group
                .child_attr(Local("colorSeries"), "rgb")
                .and_then(|value| u32::from_str_radix(value, 16).ok())
                .unwrap_or(0x3459ae)
                & 0xff_ffff;
            group
                .child(Local("sparklines"))
                .into_iter()
                .flat_map(|lines| lines.children(Local("sparkline")))
                .filter_map(move |line| {
                    let cell = grid::cell_ref(&line.child(Local("sqref"))?.deep_text()).ok()?;
                    let formula = line.child(Local("f"))?.deep_text();
                    let (sheet, source) = formula.rsplit_once('!')?;
                    let sheet = sheet
                        .strip_prefix('\'')
                        .and_then(|sheet| sheet.strip_suffix('\''))
                        .map_or_else(|| sheet.to_owned(), |sheet| sheet.replace("''", "'"));
                    let (start, end) = source.split_once(':').unwrap_or((source, source));
                    let start = grid::cell_ref(start).ok()?;
                    let end = grid::cell_ref(end).ok()?;
                    let row_count = end.0.checked_sub(start.0)? + 1;
                    let col_count = end.1.checked_sub(start.1)? + 1;
                    if row_count.max(col_count) > MAX_POINTS || row_count.min(col_count) != 1 {
                        return None;
                    }
                    Some(WorksheetSparkline {
                        cell,
                        kind,
                        color,
                        start,
                        end,
                        source_sheet: sheet,
                    })
                })
        })
        .take(MAX_LINES as usize)
        .collect()
}

#[test]
fn sparkline_data_reopens_and_follows_staged_values() -> Result<(), Error> {
    use crate::CellValue;
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Number(10.))?;
    book.set_cell(0, 0, 1, CellValue::Number(30.))?;
    assert_eq!(
        book.insert_sparklines(
            0,
            CellMerge {
                first_row: 0,
                last_row: 0,
                first_col: 0,
                last_col: 1
            },
            SparklineKind::Column,
            true
        )?,
        1
    );
    let bytes = book.save_bytes()?;
    if let Some(path) = std::env::var_os("SKAF_SPARKLINE_XLSX") {
        std::fs::write(path, &bytes).unwrap();
    }
    let mut book = WorkbookSession::open(bytes.into())?;
    book.set_cell(0, 0, 1, CellValue::Number(50.))?;
    let line = &book.worksheet_sparklines(0)[0];
    assert_eq!((line.cell, line.kind), ((0, 2), SparklineKind::Column));
    assert_eq!(book.sparkline_values(line), [Some(10.), Some(50.)]);
    Ok(())
}
