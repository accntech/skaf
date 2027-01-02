//! Insert charts linked to existing Excel PivotTable reports.

use opc::LazyPackage;
use std::collections::{BTreeMap, BTreeSet};

use xml_tree::{El, Local, Node};

use super::{CellMerge, ChartKind, WorkbookSession, charts::chart_element, grid};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, trees},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PivotChartSource {
    pub name: String,
    pub report: CellMerge,
    pub data: CellMerge,
}

impl WorkbookSession {
    /// Locate the saved PivotTable behind a cell in the active report.
    pub fn pivot_chart_source(
        &self,
        sheet: usize,
        (row, column): (u32, u32),
    ) -> Result<PivotChartSource, Error> {
        let position = self.sheet_at(sheet);
        let path = self
            .model
            .parts
            .sheets
            .get(position)
            .and_then(Option::as_deref)
            .ok_or(Error::SheetIndex(sheet))?;
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let relations = package.rels(path)?;
        let mut matching = None;
        for link in relations
            .list
            .iter()
            .filter(|rel| rel.kind() == "pivotTable" && !rel.external)
        {
            let (definition, _) = trees(&mut package, &link.target)?;
            let Some(location) = definition.child(Local("location")) else {
                continue;
            };
            let Some((first, last)) = location.attr("ref").and_then(|range| range.split_once(':'))
            else {
                continue;
            };
            let (Ok((first_row, first_col)), Ok((last_row, last_col))) =
                (grid::cell_ref(first), grid::cell_ref(last))
            else {
                continue;
            };
            if !(first_row..=last_row).contains(&row) || !(first_col..=last_col).contains(&column) {
                continue;
            }
            let report = CellMerge {
                first_row,
                first_col,
                last_row,
                last_col,
            };
            if matching.is_some() {
                return Err(Error::Edit("More than one PivotTable covers this cell."));
            }
            matching = Some((definition, report));
        }
        let (definition, report) =
            matching.ok_or(Error::Edit("Select a cell in an existing PivotTable."))?;
        let location = definition
            .child(Local("location"))
            .ok_or(Error::UnsupportedEdit)?;
        let row_fields = definition
            .child(Local("rowFields"))
            .map_or(0, |fields| fields.children(Local("field")).count());
        let col_fields = definition
            .child(Local("colFields"))
            .map_or(0, |fields| fields.children(Local("field")).count());
        let data_fields = definition
            .child(Local("dataFields"))
            .map_or(0, |fields| fields.children(Local("dataField")).count());
        // A single category column and one header row describe a contiguous report.
        // Nested hierarchies can insert subtotals between detail rows.
        if row_fields != 1
            || col_fields > 1
            || data_fields == 0
            || location.attr("firstDataRow") != Some("1")
            || location.attr("firstDataCol") != Some("1")
            || definition.child(Local("rowItems")).is_some_and(|items| {
                items
                    .children(Local("i"))
                    .any(|item| !matches!(item.attr("t"), None | Some("data" | "grand")))
            })
        {
            return Err(Error::Edit(
                "Choose a PivotTable with one row field and one header row.",
            ));
        }
        let total_row = !matches!(definition.attr("rowGrandTotals"), Some("0" | "false"));
        let total_col = col_fields > 0
            && data_fields == 1
            && !matches!(definition.attr("colGrandTotals"), Some("0" | "false"));
        let last_row = report.last_row.saturating_sub(u32::from(total_row));
        let last_col = report.last_col.saturating_sub(u32::from(total_col));
        if last_row <= report.first_row || last_col <= report.first_col {
            return Err(Error::Edit(
                "The PivotTable needs detail rows and value columns.",
            ));
        }
        let name = definition
            .attr("name")
            .filter(|part| !part.is_empty())
            .ok_or(Error::UnsupportedEdit)?;
        Ok(PivotChartSource {
            name: name.into(),
            report,
            data: CellMerge {
                last_row,
                last_col,
                ..report
            },
        })
    }

    /// Create a PivotChart with an Excel pivotSource link to the selected report.
    pub fn create_pivot_chart(
        &mut self,
        sheet: usize,
        cell: (u32, u32),
        kind: ChartKind,
        title: &str,
        workbook_name: &str,
    ) -> Result<(), Error> {
        self.check_layout_target(self.sheet_at(sheet), cell.0, cell.1)?;
        if kind == ChartKind::Scatter {
            return Err(Error::Edit(
                "Choose a PivotChart type with a category axis.",
            ));
        }
        if title.encode_utf16().count() > 255 || !title.chars().all(xml_tree::is_xml_char) {
            return Err(Error::Edit(
                "Use up to 255 valid characters for the chart title.",
            ));
        }
        let source = self.pivot_chart_source(sheet, cell)?;
        let data = self.chart_data(sheet, source.data, true, true, kind)?;
        let sheet_name = self
            .sheet_names()
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?;
        let link = gridcraft_engine::pivot::chart_link(sheet_name, &source.name);
        let workbook_name = if workbook_name.is_empty()
            || workbook_name.contains(['[', ']'])
            || !workbook_name.chars().all(xml_tree::is_xml_char)
        {
            "Workbook.xlsx"
        } else {
            workbook_name
        };
        let mut element = chart_element(kind, title, sheet_name, &data);
        element.children.insert(
            0,
            El::new("pivotSource")
                .with_child(El::new("name").with_text(format!("[{workbook_name}]{link}")))
                .with_child(El::new("fmtId").with_attr("val", 0))
                .into(),
        );
        self.install_chart_part(sheet, source.report, element, "skafPivotChart")
    }

    /// Save a named copy with Skaf-authored PivotCharts bound to its new file name.
    pub fn save_bytes_for_filename(&self, filename: &str) -> Result<Vec<u8>, Error> {
        let bytes = if self.calculate_on_save() {
            let mut copy = self.clone();
            copy.recalculate_all();
            copy.save_bytes()?
        } else {
            self.save_bytes()?
        };
        if filename.is_empty()
            || filename.contains(['[', ']'])
            || !filename.chars().all(xml_tree::is_xml_char)
        {
            return Ok(bytes);
        }
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let charts = package
            .names()
            .into_iter()
            .filter(|part| {
                part.rsplit_once('/').is_some_and(|(directory, tail)| {
                    directory.rsplit('/').next() == Some("charts")
                        && tail
                            .strip_prefix("skafpivotchart")
                            .and_then(|suffix| suffix.strip_suffix(".xml"))
                            .is_some_and(|suffix| {
                                !suffix.is_empty()
                                    && suffix.bytes().all(|byte| byte.is_ascii_digit())
                            })
                })
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if charts.is_empty() {
            return Ok(bytes);
        }
        let workbook = Workbook::open(&bytes)?;
        let parts = Parts::open(&workbook)?;
        let chart_parts = charts
            .iter()
            .map(|part| opc::normalize(part))
            .collect::<BTreeSet<_>>();
        let mut owners = BTreeMap::new();
        for (sheet, part) in workbook.sheet_names().iter().zip(&parts.sheets) {
            let Some(part) = part else {
                continue;
            };
            let links = package.rels(part)?;
            for drawing in links
                .list
                .iter()
                .filter(|link| !link.external && link.kind() == "drawing")
            {
                for chart in package
                    .rels(&drawing.target)?
                    .list
                    .into_iter()
                    .filter(|link| !link.external && link.kind() == "chart")
                {
                    let chart = opc::normalize(&chart.target);
                    if chart_parts.contains(&chart) {
                        // Shared drawing parts have no unambiguous owner.
                        owners
                            .entry(chart)
                            .and_modify(|owner| *owner = None)
                            .or_insert(Some(sheet));
                    }
                }
            }
        }
        let mut replacements = BTreeMap::new();
        for part in charts {
            let (mut root, _) = trees(&mut package, &part)?;
            let Some(name) = root
                .child_mut(Local("pivotSource"))
                .and_then(|source| source.child_mut(Local("name")))
            else {
                continue;
            };
            let text = name.deep_text();
            let Some((previous, target)) =
                text.strip_prefix('[').and_then(|text| text.split_once(']'))
            else {
                continue;
            };
            let updated_target =
                gridcraft_engine::pivot::parse_chart_link(target).and_then(|(_, pivot)| {
                    owners
                        .get(&opc::normalize(&part))
                        .copied()
                        .flatten()
                        .map(|sheet| gridcraft_engine::pivot::chart_link(sheet, &pivot))
                });
            if previous != filename
                || updated_target
                    .as_deref()
                    .is_some_and(|value| value != target)
            {
                name.children = vec![Node::Text(format!(
                    "[{filename}]{}",
                    updated_target.as_deref().unwrap_or(target)
                ))];
                replacements.insert(opc::normalize(&part), opc::encode_xml(&root));
            }
        }
        if replacements.is_empty() {
            return Ok(bytes);
        }
        Ok(opc::rewrite_parts_with_additions(
            &bytes,
            &PACKAGE_LIMITS,
            replacements,
            BTreeMap::new(),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn pivot_chart_roundtrips_the_report_link_without_charting_grand_totals() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let rows = [
            ("Region", "Sales"),
            ("East", "3"),
            ("West", "5"),
            ("East", "7"),
        ];
        for (row, (region, sales)) in rows.into_iter().enumerate() {
            book.set_cell(0, row as u32, 0, CellValue::Text(region))?;
            book.set_cell(
                0,
                row as u32,
                1,
                match sales.parse() {
                    Ok(value) => CellValue::Number(value),
                    _ => CellValue::Text(sales),
                },
            )?;
        }
        let source = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 3,
            last_col: 1,
        };
        let report = book.create_pivot_table(0, source, "Region", "Sales", "sum")?;
        let anchor = (2, 0);
        assert!(book.pivot_chart_source(0, (0, 0)).is_err());
        let pivot = book.pivot_chart_source(report, anchor)?;
        assert_eq!(pivot.data.last_row + 1, pivot.report.last_row);
        book.create_pivot_chart(
            report,
            anchor,
            ChartKind::Column,
            "Sales by region",
            "Sales.xlsx",
        )?;
        let name = "Regional Trends";
        book.rename_sheet(report, name)?;
        let bytes = book.save_bytes_for_filename("Sales copy.xlsx")?;
        let reopened = WorkbookSession::open(bytes.clone().into())?;
        assert_eq!(reopened.pivot_chart_source(report, anchor)?, pivot);
        let chart = &reopened.worksheet_charts(report)[0];
        assert_eq!(
            reopened.worksheet_chart_data(report, chart)?.series[0].values,
            [Some(10.), Some(5.)]
        );
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let sheet_path = parts.sheets[report].as_deref().unwrap();
        let sheet_links = package.rels(sheet_path)?;
        let drawing = sheet_links
            .list
            .iter()
            .find(|link| link.kind() == "drawing")
            .unwrap();
        let drawing_links = package.rels(&drawing.target)?;
        let chart = drawing_links
            .list
            .iter()
            .find(|link| link.kind() == "chart")
            .unwrap();
        let (root, _) = trees(&mut package, &chart.target)?;
        let pivot_link = root
            .child(Local("pivotSource"))
            .unwrap()
            .child(Local("name"))
            .unwrap();
        assert_eq!(
            pivot_link.deep_text(),
            format!(
                "[Sales copy.xlsx]{}",
                gridcraft_engine::pivot::chart_link(name, &pivot.name)
            )
        );
        if let Some(path) = std::env::var_os("SKAF_PIVOT_CHART_TEST_OUTPUT") {
            std::fs::write(path, bytes).expect("write PivotChart fixture");
        }
        Ok(())
    }
}
