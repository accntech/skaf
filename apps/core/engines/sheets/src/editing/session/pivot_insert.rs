//! Build a PivotTable report while preserving the original workbook package.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use gridcraft_engine::{
    Session,
    core::{CellRef, DateSystem, RangeRef, Value},
    io,
    model::Sheet,
    pivot,
};
use opc::{LazyPackage, RelsOut};
use serde_json::json;
use xml_tree::{El, Local, Node};

use super::{CellEdit, CellKind, CellMerge, CellValue, Scalar, WorkbookSession, grid};
use crate::{
    Error, Workbook,
    editing::{
        PACKAGE_LIMITS, Parts, qualified,
        session::{
            charts::{attach_relation, override_type},
            clipboard_metadata::table_movement::{
                CONTENT_TYPES, TRANSITIONAL, TRANSITIONAL_RELS, namespace,
            },
        },
        trees,
    },
};

const REPORT: &str = "xl/pivotTables/pivotTable1.xml";
const CACHE: &str = "xl/pivotCache/pivotCacheDefinition1.xml";
const RECORDS: &str = "xl/pivotCache/pivotCacheRecords1.xml";

impl WorkbookSession {
    pub fn pivot_source_headings(
        &self,
        sheet: usize,
        source: CellMerge,
    ) -> Result<Vec<String>, Error> {
        grid::coordinate(source.first_row, source.first_col)?;
        grid::coordinate(source.last_row, source.last_col)?;
        let (Some(rows), Some(columns)) = (
            source.last_row.checked_sub(source.first_row),
            source.last_col.checked_sub(source.first_col),
        ) else {
            return Err(Error::Edit("Select a rectangular PivotTable source."));
        };
        if rows == 0
            || columns == 0
            || rows > 10_000
            || columns > 127
            || (rows + 1) * (columns + 1) > 100_000
        {
            return Err(Error::Edit(
                "Select headers and data in up to 10,000 rows and 128 columns, with at most 100,000 cells.",
            ));
        }
        if self
            .sheet_layout(sheet)
            .is_none_or(|layout| layout.merges.iter().any(|&merge| source.overlaps(merge)))
        {
            return Err(Error::Edit("Select an unmerged range on a worksheet."));
        }
        let mut unique = BTreeSet::new();
        (source.first_col..=source.last_col)
            .map(|column| {
                let heading = self
                    .cell(sheet, source.first_row, column)?
                    .value
                    .filter(|value| value.kind == CellKind::Text)
                    .map(|value| value.text)
                    .filter(|text| !text.trim().is_empty() && text.encode_utf16().count() <= 255)
                    .ok_or(Error::Edit("Enter a text heading for each source column."))?;
                if !unique.insert(gridcraft_engine::formula::fold_name(heading.trim())) {
                    return Err(Error::Edit(
                        "Use a different heading for each source column.",
                    ));
                }
                Ok(heading)
            })
            .collect()
    }

    /// Create an editable PivotTable on a new worksheet.
    pub fn create_pivot_table(
        &mut self,
        sheet: usize,
        source: CellMerge,
        row_field: &str,
        value_field: &str,
        summarize_by: &str,
    ) -> Result<usize, Error> {
        let headings = self.pivot_source_headings(sheet, source)?;
        if row_field == value_field
            || !headings.iter().any(|field| field == row_field)
            || !headings.iter().any(|field| field == value_field)
            || !matches!(summarize_by, "sum" | "count" | "average")
        {
            return Err(Error::Edit(
                "Choose different row and value fields and a summary function.",
            ));
        }
        self.create_pivot_report(
            sheet,
            source,
            "insert.pivotTable",
            json!({
                "rows": [row_field],
                "values": [{"field": value_field, "func": summarize_by}],
            }),
        )
    }

    pub fn recommended_pivot_tables(
        &self,
        sheet: usize,
        source: CellMerge,
    ) -> Result<Vec<String>, Error> {
        self.pivot_source_headings(sheet, source)?;
        let (mut session, source) = self.project_pivot_source(sheet, source)?;
        let result = session
            .execute_headless("insert.recommendedPivotTables", json!({"source": source}))
            .map_err(|_| Error::Edit("Suggestions are unavailable for this PivotTable source."))?;
        let suggestions = result
            .get("suggestions")
            .and_then(|array| array.as_array())
            .ok_or(Error::UnsupportedEdit)?;
        suggestions
            .iter()
            .map(|suggestion| {
                suggestion
                    .get("title")
                    .and_then(|text| text.as_str())
                    .map(str::to_owned)
                    .ok_or(Error::UnsupportedEdit)
            })
            .collect()
    }

    pub fn create_recommended_pivot_table(
        &mut self,
        sheet: usize,
        source: CellMerge,
        index: usize,
    ) -> Result<usize, Error> {
        self.pivot_source_headings(sheet, source)?;
        self.create_pivot_report(
            sheet,
            source,
            "insert.recommendedPivotTables",
            json!({"apply": index}),
        )
    }

    fn create_pivot_report(
        &mut self,
        sheet: usize,
        source: CellMerge,
        command: &str,
        mut parameters: serde_json::Value,
    ) -> Result<usize, Error> {
        let (mut session, source) = self.project_pivot_source(sheet, source)?;
        let mut draft = self.clone();
        let target = draft.add_sheet()?;
        let target_name = draft
            .sheet_names()
            .get(target)
            .ok_or(Error::SheetIndex(target))?;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let doc = session.doc_mut().map_err(|_| Error::UnsupportedEdit)?;
        Arc::make_mut(&mut doc.wb)
            .sheets
            .push(Arc::new(Sheet::new(target_name.clone())));
        let destination = RangeRef::new(CellRef::new(2, 0), CellRef::new(2, 0));
        parameters["source"] = source.into();
        parameters["destination"] = pivot::range_text(target_name, destination).into();
        session
            .execute_headless(command, parameters)
            .map_err(|_| Error::Edit("The selected fields could not make a PivotTable."))?;

        let projected = &session.doc().map_err(|_| Error::UnsupportedEdit)?.wb;
        let report = projected.sheet(1).ok_or(Error::UnsupportedEdit)?;
        let cells = report
            .cells
            .iter()
            .filter_map(|(coord, cell)| {
                let value = match &cell.value {
                    Value::Number(n) => CellValue::Number(*n),
                    Value::Bool(b) => CellValue::Boolean(*b),
                    Value::Text(text) => CellValue::Text(text),
                    _ => return None,
                };
                Some(CellEdit {
                    sheet: target,
                    row: coord.row,
                    column: coord.col,
                    value,
                })
            })
            .collect::<Vec<_>>();
        draft.edit_cells(&cells)?;

        let generated =
            io::save_bytes(projected, "pivot.xlsx").map_err(|_| Error::UnsupportedEdit)?;
        let bytes = install_report_parts(&draft.save_bytes()?, target, &generated, &suffix)?;
        self.install_structural_bytes(bytes)?;
        Ok(target)
    }
    fn project_pivot_source(
        &self,
        sheet: usize,
        source: CellMerge,
    ) -> Result<(Session, String), Error> {
        let source_name = self
            .sheet_names()
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?;
        let mut session = Session::new();
        session.new_workbook();
        let doc = session.doc_mut().map_err(|_| Error::UnsupportedEdit)?;
        let book = Arc::make_mut(&mut doc.wb);
        book.date_system = if self.model.parts.date_1904 {
            DateSystem::D1904
        } else {
            DateSystem::D1900
        };
        let origin = book.sheet_mut(0).ok_or(Error::UnsupportedEdit)?;
        source_name.clone_into(&mut origin.name);
        let physical = self.sheet_at(sheet);
        for row in source.first_row..=source.last_row {
            for col in source.first_col..=source.last_col {
                let value = match self.model.lookup(&self.changes, (physical, row, col)) {
                    Scalar::Number(n) => Value::number(n),
                    Scalar::Boolean(b) => Value::Bool(b),
                    Scalar::Text(text) => Value::from(text),
                    Scalar::Blank => continue,
                    Scalar::Error(_) | Scalar::Unknown => {
                        return Err(Error::Edit(
                            "Resolve formula errors and unavailable values in the PivotTable source.",
                        ));
                    }
                };
                origin.set_value(CellRef::new(row, col), value);
            }
        }
        let range = RangeRef::new(
            CellRef::new(source.first_row, source.first_col),
            CellRef::new(source.last_row, source.last_col),
        );
        Ok((session, pivot::range_text(source_name, range)))
    }
}

fn install_report_parts(
    bytes: &[u8],
    sheet: usize,
    generated: &[u8],
    suffix: &str,
) -> Result<Vec<u8>, Error> {
    let parts = Parts::open(&Workbook::open(bytes)?)?;
    let sheet = parts
        .sheets
        .get(sheet)
        .and_then(Option::as_deref)
        .ok_or(Error::UnsupportedEdit)?;
    let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
    let (mut workbook, _) = trees(&mut package, &parts.main)?;
    if namespace(&workbook) != Some(TRANSITIONAL) {
        return Err(Error::Edit(
            "PivotTables can be created in standard Excel XML workbooks.",
        ));
    }
    let mut generated = LazyPackage::open(generated, &PACKAGE_LIMITS)?;
    let (mut definition, _) = trees(&mut generated, REPORT)?;
    let cache = generated.read(CACHE)?.ok_or(Error::UnsupportedEdit)?;
    let records = generated.read(RECORDS)?;
    let root = opc::dir_of(&parts.main);
    let located = |tail: String| {
        if root.is_empty() {
            tail
        } else {
            format!("{root}/{tail}")
        }
    };
    let report_path = located(format!("pivotTables/pivotTable-{suffix}.xml"));
    let cache_path = located(format!("pivotCache/pivotCacheDefinition-{suffix}.xml"));
    let records_path = located(format!("pivotCache/pivotCacheRecords-{suffix}.xml"));
    let mut types = trees(&mut package, CONTENT_TYPES)?.0;
    let mut changes = BTreeMap::new();
    let mut additions = BTreeMap::new();

    let cache_id = workbook
        .child(Local("pivotCaches"))
        .into_iter()
        .flat_map(|caches| caches.children(Local("pivotCache")))
        .filter_map(|cache| cache.attr("cacheId")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(Error::TooLarge)?;
    definition.set_attr("cacheId", cache_id);
    definition.set_attr("name", format!("PivotTable_{}", &suffix[..12]));
    let relation_id = attach_relation(
        &mut package,
        &parts.main,
        &cache_path,
        "pivotCacheDefinition",
        &mut changes,
        &mut additions,
    )?;
    let reference = El::new(qualified(&workbook, "pivotCache"))
        .with_attr("cacheId", cache_id)
        .with_attr("r:id", relation_id)
        .with_attr("xmlns:r", TRANSITIONAL_RELS);
    if let Some(caches) = workbook.child_mut(Local("pivotCaches")) {
        caches.push(reference);
    } else {
        let position = workbook.children.iter().position(|node| matches!(node, Node::El(el)
            if matches!(el.local(), "smartTagPr" | "smartTagTypes" | "webPublishing" | "fileRecoveryPr" | "webPublishObjects" | "extLst")))
            .unwrap_or(workbook.children.len());
        let caches = El::new(qualified(&workbook, "pivotCaches")).with_child(reference);
        workbook.children.insert(position, caches.into());
    }
    attach_relation(
        &mut package,
        sheet,
        &report_path,
        "pivotTable",
        &mut changes,
        &mut additions,
    )?;
    let relationships = |part: &str, to: &str, kind: &str| {
        let mut rels = RelsOut::default();
        rels.add(kind, &opc::relative(part, to), false);
        rels.to_xml()
    };
    additions.insert(
        opc::rels_path(&report_path),
        relationships(&report_path, &cache_path, "pivotCacheDefinition"),
    );
    override_type(
        &mut types,
        &report_path,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml",
    );
    override_type(
        &mut types,
        &cache_path,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml",
    );
    additions.insert(report_path, opc::encode_xml(&definition));
    if let Some(records) = records {
        additions.insert(
            opc::rels_path(&cache_path),
            relationships(&cache_path, &records_path, "pivotCacheRecords"),
        );
        override_type(
            &mut types,
            &records_path,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheRecords+xml",
        );
        additions.insert(records_path, records);
    }
    additions.insert(cache_path, cache);
    changes.insert(opc::normalize(&parts.main), opc::encode_xml(&workbook));
    changes.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));

    Ok(opc::rewrite_parts_with_additions(
        bytes,
        &PACKAGE_LIMITS,
        changes,
        additions,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_editable_pivot_report_and_keeps_source_workbook_cells() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.set_cell(0, 2, 2, CellValue::Text("Region"))?;
        book.set_cell(0, 2, 3, CellValue::Text("Amount"))?;
        for (row, region, amount) in [(3, "West", 12.), (4, "East", 10.), (5, "West", 15.)] {
            book.set_cell(0, row, 2, CellValue::Text(region))?;
            book.set_cell(0, row, 3, CellValue::Number(amount))?;
        }
        book.set_cell(0, 0, 0, CellValue::Formula("SUM(D4:D6)"))?;
        let source = CellMerge {
            first_row: 2,
            first_col: 2,
            last_row: 5,
            last_col: 3,
        };
        let suggestions = book.recommended_pivot_tables(0, source)?;
        assert_eq!(
            suggestions.first().map(String::as_str),
            Some("Sum of Amount by Region")
        );
        let report = book.clone().create_recommended_pivot_table(0, source, 0)?;
        assert_eq!(report, 1);
        let target = book.create_pivot_table(0, source, "Region", "Amount", "sum")?;
        let bytes = book.save_bytes()?;
        if let Some(path) = std::env::var_os("SKAF_PIVOT_TEST_OUTPUT") {
            std::fs::write(path, &bytes).expect("save the PivotTable interoperability fixture");
        }
        let reopened = WorkbookSession::open(bytes.clone().into())?;
        assert_eq!(reopened.cell(0, 0, 0)?.value.unwrap().text, "37");
        assert!(reopened.cell(0, 0, 0)?.formula.is_some());
        assert_eq!(reopened.cell(0, 5, 2)?.value.unwrap().text, "West");
        let rows = (2..8)
            .filter_map(|row| {
                Some((
                    reopened.cell(target, row, 0).ok()?.value?.text,
                    reopened.cell(target, row, 1).ok()?.value?.text,
                ))
            })
            .collect::<Vec<_>>();
        assert!(rows.contains(&("West".into(), "27".into())));
        assert!(rows.contains(&("East".into(), "10".into())));
        let (independent, _) =
            io::open_bytes("reopened.xlsx", &bytes).expect("reopen the pivot graph");
        let report = independent.sheet(target).unwrap();
        assert_eq!(report.pivots.len(), 1);
        assert_eq!(
            report.pivots[0].source,
            pivot::range_text(
                "Sheet1",
                RangeRef::new(CellRef::new(2, 2), CellRef::new(5, 3))
            ),
        );
        assert_eq!(report.pivots[0].values.len(), 1);
        Ok(())
    }
}
