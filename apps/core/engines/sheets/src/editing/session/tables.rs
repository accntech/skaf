use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{
    CellEdit, CellKind, CellState, CellStyle, CellValue, Error, StoredValue, WorkbookSession, grid,
};
use crate::editing::{
    MAX_EDITS, PACKAGE_LIMITS, qualified, style::CellMerge, translate_formula, trees,
};

mod create;

#[derive(Clone, Debug)]
pub struct SheetTable {
    pub range: CellMerge,
    pub name: String,
    pub(crate) column_names: Vec<String>,
    pub has_header: bool,
    pub has_totals: bool,
    pub can_resize: bool,
    pub(super) part: String,
}

#[derive(Clone, Debug)]
pub(super) struct TableEdit {
    pub(super) table: SheetTable,
    pub(super) bytes: Arc<Vec<u8>>,
}

pub(super) fn read(tree: &El, package: &mut LazyPackage<'_>, sheet_part: &str) -> Vec<SheetTable> {
    let Some(parts) = tree.child("x:tableParts") else {
        return Vec::new();
    };
    let Ok(rels) = package.rels(sheet_part) else {
        return Vec::new();
    };
    parts
        .children("x:tablePart")
        .filter_map(|part| {
            let rel = rels.by_id(part.attr("r:id")?)?;
            if rel.external || rel.kind() != "table" {
                return None;
            }
            let (table, canonical) = trees(package, &rel.target).ok()?;
            if !canonical.is("x:table") {
                return None;
            }
            let range = parse_range(table.attr("ref")?)?;
            let columns = table.child(Local("tableColumns"))?;
            let header = table
                .attr("headerRowCount")
                .unwrap_or("1")
                .parse::<u32>()
                .ok()?;
            let totals = table
                .attr("totalsRowCount")
                .unwrap_or("0")
                .parse::<u32>()
                .ok()?;
            let can_resize = header <= 1
                && totals <= 1
                && table
                    .attr("insertRow")
                    .is_none_or(|value| matches!(value, "0" | "false"))
                && table
                    .attr("tableType")
                    .is_none_or(|kind| kind == "worksheet")
                && columns.children(Local("tableColumn")).count()
                    == (range.last_col - range.first_col + 1) as usize
                && columns.children(Local("tableColumn")).all(|column| {
                    column.child(Local("xmlColumnPr")).is_none()
                        && ["calculatedColumnFormula", "totalsRowFormula"]
                            .into_iter()
                            .all(|tag| {
                                column
                                    .child_attr(Local(tag), "array")
                                    .is_none_or(|value| matches!(value, "0" | "false"))
                            })
                });
            Some(SheetTable {
                range,
                column_names: column_names(columns),
                name: table
                    .attr("displayName")
                    .or_else(|| table.attr("name"))?
                    .to_owned(),
                has_header: header != 0,
                has_totals: totals != 0,
                can_resize,
                part: rel.target.clone(),
            })
        })
        .collect()
}

fn column_names(columns: &El) -> Vec<String> {
    columns
        .children(Local("tableColumn"))
        .map(|column| column.attr("name").unwrap_or_default().to_owned())
        .collect()
}

pub(super) fn valid_structured_formula(source: &str) -> bool {
    use gridcraft_engine::formula::{Expr, parse};

    if !source.contains('[') {
        return false;
    }
    let Ok(expression) = parse(source) else {
        return false;
    };
    let mut structured = false;
    expression.walk(&mut |node| structured |= matches!(node, Expr::Struct(_)));
    structured
}

fn parse_range(reference: &str) -> Option<CellMerge> {
    let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
    let (first_row, first_col) = grid::cell_ref(first).ok()?;
    let (last_row, last_col) = grid::cell_ref(last).ok()?;
    (first_row <= last_row && first_col <= last_col).then_some(CellMerge {
        first_row,
        first_col,
        last_row,
        last_col,
    })
}

fn range_reference(range: CellMerge) -> String {
    format!(
        "{}:{}",
        grid::reference((range.first_row, range.first_col)),
        grid::reference((range.last_row, range.last_col))
    )
}

fn overlaps(a: CellMerge, b: CellMerge) -> bool {
    a.first_row <= b.last_row
        && a.last_row >= b.first_row
        && a.first_col <= b.last_col
        && a.last_col >= b.first_col
}

impl SheetTable {
    fn data_range(&self) -> CellMerge {
        CellMerge {
            first_row: self.range.first_row + u32::from(self.has_header),
            last_row: self
                .range
                .last_row
                .saturating_sub(u32::from(self.has_totals)),
            ..self.range
        }
    }
}

/// Keep each sort key on its original row or column. Extend the other axis only
/// where the old reference covered the edge of the sortable range.
fn resize_sort(parent: &mut El, old: CellMerge, new: CellMerge) -> Result<(), Error> {
    let Some(sort) = parent.child_mut(Local("sortState")) else {
        return Ok(());
    };
    let invalid = Error::Edit("The table has an invalid sort range.");
    let previous = sort.attr("ref").and_then(parse_range).ok_or(invalid)?;
    let sort_columns = matches!(sort.attr("columnSort"), Some("1" | "true"));
    let resized = CellMerge {
        first_row: previous.first_row.max(new.first_row),
        first_col: previous.first_col.max(new.first_col),
        last_row: if previous.last_row == old.last_row {
            new.last_row
        } else {
            previous.last_row.min(new.last_row)
        },
        last_col: if previous.last_col == old.last_col {
            new.last_col
        } else {
            previous.last_col.min(new.last_col)
        },
    };
    let valid = resized.first_row <= resized.last_row && resized.first_col <= resized.last_col;
    let mut retained = false;
    if valid {
        for condition in sort
            .elements_mut()
            .filter(|child| child.is(Local("sortCondition")))
        {
            if condition.attr("ref").and_then(parse_range).is_none() {
                return Err(Error::Edit("The table has an invalid sort key."));
            }
        }
        sort.children.retain_mut(|node| {
            let Node::El(key) = node else { return true };
            if !key.is(Local("sortCondition")) {
                return true;
            }
            let Some(mut range) = key.attr("ref").and_then(parse_range) else {
                return false;
            };
            if sort_columns && range.last_col == previous.last_col {
                range.last_col = resized.last_col;
            } else if !sort_columns && range.last_row == previous.last_row {
                range.last_row = resized.last_row;
            }
            range.first_row = range.first_row.max(resized.first_row);
            range.first_col = range.first_col.max(resized.first_col);
            range.last_row = range.last_row.min(resized.last_row);
            range.last_col = range.last_col.min(resized.last_col);
            if range.first_row > range.last_row || range.first_col > range.last_col {
                return false;
            }
            key.set_attr("ref", range_reference(range));
            retained = true;
            true
        });
        sort.set_attr("ref", range_reference(resized));
    }
    if !retained {
        parent
            .children
            .retain(|node| !matches!(node, Node::El(el) if el.is(Local("sortState"))));
    }
    Ok(())
}

fn filter_column_id(column: &El) -> Option<u32> {
    column.attr("colId")?.parse().ok()
}

fn cell_value(value: &StoredValue) -> CellValue<'_> {
    match value {
        StoredValue::Blank => CellValue::Blank,
        StoredValue::Boolean(value) => CellValue::Boolean(*value),
        StoredValue::Number(value) => CellValue::Number(*value),
        StoredValue::Text(value) => CellValue::Text(value),
        StoredValue::Formula(value) => CellValue::Formula(value),
    }
}

fn total_from_metadata(column: &El) -> Option<StoredValue> {
    if let Some(formula) = column
        .child_text(Local("totalsRowFormula"))
        .filter(|text| !text.is_empty())
    {
        return Some(StoredValue::Formula(formula.into_owned()));
    }
    if let Some(label) = column.attr("totalsRowLabel") {
        return Some(StoredValue::Text(label.to_owned()));
    }
    let function = match column.attr("totalsRowFunction")? {
        "average" => 101,
        "countNums" => 102,
        "count" => 103,
        "max" => 104,
        "min" => 105,
        "stdDev" => 107,
        "sum" => 109,
        "var" => 110,
        _ => return None,
    };
    let mut name = String::new();
    for character in column.attr("name")?.chars() {
        if matches!(character, '[' | ']' | '#' | '\'' | '@') {
            name.push('\'');
        }
        name.push(character);
    }
    Some(StoredValue::Formula(format!(
        "SUBTOTAL({function},[{name}])"
    )))
}

type ResizeEdits = BTreeMap<(u32, u32), StoredValue>;
type ResizeStyles = BTreeMap<(u32, u32), CellStyle>;

impl WorkbookSession {
    pub fn sheet_tables(&self, sheet: usize) -> impl Iterator<Item = (usize, &SheetTable)> {
        let sheet = self.sheet_at(sheet);
        self.model
            .tables
            .get(sheet)
            .into_iter()
            .flatten()
            .enumerate()
            .map(move |(index, table)| {
                (
                    index,
                    self.changes
                        .tables
                        .get(&(sheet, index))
                        .map_or(table, |edit| &edit.table),
                )
            })
    }

    /// Extend an existing table when a user enters a value directly below it.
    pub fn expand_table_at_row_entry(&mut self, sheet: usize, row: u32, column: u32) -> bool {
        if self
            .sheet_tables(sheet)
            .any(|(_, table)| table.range.contains(row, column))
        {
            return false;
        }
        let Some((index, last_col)) = self.sheet_tables(sheet).find_map(|(index, table)| {
            (table.can_resize
                && !table.has_totals
                && table.range.last_row.checked_add(1) == Some(row)
                && (table.range.first_col..=table.range.last_col).contains(&column))
            .then_some((index, table.range.last_col))
        }) else {
            return false;
        };
        self.resize_table(sheet, index, row, last_col)
            .unwrap_or(false)
    }

    pub fn resize_table(
        &mut self,
        sheet: usize,
        index: usize,
        last_row: u32,
        last_col: u32,
    ) -> Result<bool, Error> {
        let Some((_, original)) = self
            .sheet_tables(sheet)
            .find(|(candidate, _)| *candidate == index)
        else {
            return Err(Error::Edit("The worksheet table is missing."));
        };
        if (last_row, last_col) == (original.range.last_row, original.range.last_col) {
            return Ok(false);
        }
        grid::coordinate(last_row, last_col)?;
        if !original.can_resize
            || !self.can_format_cell(sheet, original.range.first_row, original.range.first_col)
        {
            return Err(Error::Edit("This table cannot be resized."));
        }
        if last_row < original.data_range().first_row + u32::from(original.has_totals)
            || last_col < original.range.first_col
        {
            return Err(Error::Edit(
                "The table must keep at least one data row and column.",
            ));
        }
        let mut table = original.clone();
        table.range.last_row = last_row;
        table.range.last_col = last_col;
        if self
            .sheet_tables(sheet)
            .any(|(other, existing)| other != index && overlaps(table.range, existing.range))
            || self.sheet_layout(sheet).is_some_and(|layout| {
                layout
                    .merges
                    .iter()
                    .any(|&merge| overlaps(table.range, merge))
            })
        {
            return Err(Error::Edit(
                "The new table range overlaps another table or merged cells.",
            ));
        }

        let key = (self.sheet_at(sheet), index);
        let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
        let mut root = if let Some(edit) = self.changes.tables.get(&key) {
            xml_tree::parse(edit.bytes.as_ref())
                .map_err(|_| Error::Edit("Invalid worksheet table XML."))?
        } else {
            trees(&mut package, &table.part)?.0
        };
        let old_body = original.data_range();
        let body = table.data_range();
        let width = body.last_col - body.first_col + 1;
        resize_sort(&mut root, old_body, body)?;
        if let Some(filter) = root.child_mut(Local("autoFilter")) {
            let removed_filter = |column: &El| {
                column.is(Local("filterColumn"))
                    && filter_column_id(column).is_some_and(|id| id >= width)
            };
            if filter
                .children(Local("filterColumn"))
                .filter(|column| removed_filter(column))
                .any(|column| column.elements().next().is_some())
            {
                return Err(Error::Edit(
                    "Clear the filter on the column before removing it from the table.",
                ));
            }
            filter
                .children
                .retain(|node| !matches!(node, Node::El(column) if removed_filter(column)));
            resize_sort(filter, old_body, body)?;
            // The filter covers the header and data. The totals row is outside it.
            filter.set_attr(
                "ref",
                range_reference(CellMerge {
                    first_row: table.range.first_row,
                    ..body
                }),
            );
        }
        let columns = root
            .child_mut(Local("tableColumns"))
            .ok_or(Error::Edit("The table column list is missing."))?;
        let mut edits = BTreeMap::new();
        let mut styles = BTreeMap::new();
        self.plan_totals_move(sheet, original, &table, columns, &mut edits, &mut styles)?;
        self.plan_calculated_growth(sheet, original, &table, columns, &mut edits, &mut styles)?;

        let mut current_width = 0;
        let mut names = HashSet::new();
        let mut id = 0;
        columns.children.retain(|node| {
            let Node::El(column) = node else { return true };
            if !column.is(Local("tableColumn")) {
                return true;
            }
            current_width += 1;
            if current_width > width {
                return false;
            }
            if let Some(name) = column.attr("name") {
                names.insert(name.to_lowercase());
            }
            id = id.max(
                column
                    .attr("id")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0),
            );
            true
        });
        let header_row = table.range.first_row;
        for offset in current_width..width {
            let column = table.range.first_col + offset;
            let existing = if table.has_header {
                self.grid_cell(sheet, header_row, column)?
            } else {
                None
            };
            let name = if let Some(cell) = existing.filter(|cell| !cell.text.trim().is_empty()) {
                if !names.insert(cell.text.to_lowercase()) {
                    return Err(Error::Edit("Table column names must be unique."));
                }
                cell.text
            } else {
                let name = (offset + 1..)
                    .map(|number| format!("Column{number}"))
                    .find(|name| names.insert(name.to_lowercase()))
                    .ok_or(Error::TooLarge)?;
                if table.has_header {
                    edits.insert((header_row, column), StoredValue::Text(name.clone()));
                }
                name
            };
            id = id.checked_add(1).ok_or(Error::TooLarge)?;
            columns.children.push(
                El::new(&qualified(columns, "tableColumn"))
                    .with_attr("id", id)
                    .with_attr("name", name)
                    .into(),
            );
        }
        columns.set_attr("count", width);
        table.column_names = column_names(columns);
        root.set_attr("ref", range_reference(table.range));

        // Column metadata, cells and styles publish together, so failed validation
        // leaves the workbook safe to retry or undo.
        let mut next = self.clone();
        let header = (key.0, table.range.first_row, table.range.first_col);
        Arc::make_mut(&mut next.changes).tables.insert(
            key,
            TableEdit {
                table,
                bytes: Arc::new(opc::encode_xml(&root)),
            },
        );
        if edits.is_empty() {
            let changes = Arc::make_mut(&mut next.changes);
            next.recalculated =
                next.model
                    .recalculate_with_order(changes, vec![header], next.order.as_deref());
        } else {
            next.edit_cells(
                &edits
                    .iter()
                    .map(|(&(row, column), value)| CellEdit {
                        sheet,
                        row,
                        column,
                        value: cell_value(value),
                    })
                    .collect::<Vec<_>>(),
            )?;
        }
        next.set_cell_styles(
            sheet,
            styles
                .into_iter()
                .map(|((row, column), style)| (row, column, style))
                .collect(),
        )?;
        *self = next;
        Ok(true)
    }

    fn plan_totals_move(
        &self,
        sheet: usize,
        old: &SheetTable,
        new: &SheetTable,
        columns: &El,
        edits: &mut ResizeEdits,
        styles: &mut ResizeStyles,
    ) -> Result<(), Error> {
        let old_row = old.range.last_row;
        let new_row = new.range.last_row;
        if !old.has_totals || old_row == new_row {
            return Ok(());
        }
        let shared_columns = old.range.first_col..=old.range.last_col.min(new.range.last_col);
        for (column, metadata) in shared_columns.zip(columns.children(Local("tableColumn"))) {
            let old_cell = self.cell(sheet, old_row, column)?;
            let new_cell = self.cell(sheet, new_row, column)?;
            if new_cell.state != CellState::Blank
                || [old_row, new_row].into_iter().any(|row| {
                    self.cell_comment_thread(sheet, row, column).is_some()
                        || self.cell_hyperlink(sheet, row, column).is_some()
                })
            {
                return Err(Error::Edit(
                    "The totals row cannot move through cells containing data, comments, or links.",
                ));
            }
            let value = if let Some(formula) = old_cell.formula {
                Some(StoredValue::Formula(formula))
            } else if old_cell.state == CellState::Error {
                return Err(Error::Edit(
                    "The totals row contains a saved Excel error that cannot be moved.",
                ));
            } else if let Some(cell) = old_cell.value {
                Some(match cell.kind {
                    CellKind::Text => StoredValue::Text(cell.text),
                    CellKind::Boolean => StoredValue::Boolean(
                        cell.text.eq_ignore_ascii_case("TRUE") || cell.text == "1",
                    ),
                    CellKind::Number => {
                        StoredValue::Number(cell.text.parse().map_err(|_| {
                            Error::Edit("The totals row contains an invalid number.")
                        })?)
                    }
                })
            } else {
                total_from_metadata(metadata)
            };
            if let Some(value) = value {
                edits.insert((old_row, column), StoredValue::Blank);
                edits.insert((new_row, column), value);
            }
            if let Some(style) = self.cell_style(sheet, old_row, column) {
                styles.insert((new_row, column), style.clone());
                let style = if old_row <= new.data_range().last_row {
                    self.resolved_cell_style(sheet, old.data_range().last_row, column)
                } else {
                    self.column_style(self.sheet_at(sheet), column)
                        .or_else(|| self.default_style())
                };
                styles.insert((old_row, column), style.cloned().unwrap_or_default());
            }
        }
        Ok(())
    }

    fn plan_calculated_growth(
        &self,
        sheet: usize,
        old: &SheetTable,
        new: &SheetTable,
        columns: &El,
        edits: &mut ResizeEdits,
        styles: &mut ResizeStyles,
    ) -> Result<(), Error> {
        let old_body = old.data_range();
        let new_body = new.data_range();
        let first_added_row = (old_body.last_row + 1).max(new_body.first_row);
        if first_added_row > new_body.last_row {
            return Ok(());
        }
        let columns = (old_body.first_col..=new_body.last_col.min(old_body.last_col))
            .zip(columns.children(Local("tableColumn")))
            .filter_map(|(column, metadata)| {
                let formula = metadata.child_text(Local("calculatedColumnFormula"))?;
                (!formula.trim().is_empty()).then_some((column, formula))
            })
            .collect::<Vec<_>>();
        let added_rows = (new_body.last_row - first_added_row + 1) as usize;
        if added_rows.saturating_mul(columns.len()) > MAX_EDITS {
            return Err(Error::Edit(
                "Expand this table in smaller steps to fill its calculated columns.",
            ));
        }
        for (column, formula) in columns {
            for row in first_added_row..=new_body.last_row {
                let at = (row, column);
                let cell = self.cell(sheet, row, column)?;
                let was_total = old.has_totals && row == old.range.last_row;
                if !was_total
                    && (cell.state != CellState::Blank
                        || self.cell_comment_thread(sheet, row, column).is_some()
                        || self.cell_hyperlink(sheet, row, column).is_some())
                {
                    continue;
                }
                let source = (old_body.first_row, column);
                edits.insert(
                    at,
                    StoredValue::Formula(translate_formula(&formula, source, at)?),
                );
                if self.cell_style(sheet, row, column).is_none()
                    && let Some(style) = self.cell_style(sheet, old_body.last_row, column)
                {
                    styles.insert(at, style.clone());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HyperlinkDestination, new_workbook};
    use std::collections::BTreeMap;

    const TABLE_PART: &str = "xl/tables/table1.xml";

    fn workbook_with_table(worksheet: &str, table_xml: &str) -> Result<Vec<u8>, Error> {
        let sheet = "xl/worksheets/sheet1.xml";
        let relationships = "xl/worksheets/_rels/sheet1.xml.rels";
        let original = new_workbook()?;
        let mut package = LazyPackage::open(&original, &PACKAGE_LIMITS)?;
        let mut types = xml_tree::parse(&package.read("[Content_Types].xml")?.unwrap()).unwrap();
        types.children.push(
            El::new("Override")
                .with_attr("PartName", format!("/{TABLE_PART}"))
                .with_attr(
                    "ContentType",
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml",
                )
                .into(),
        );
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
          <Relationship Id="table" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" Target="../tables/table1.xml"/>
          <Relationship Id="web" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" TargetMode="External" Target="https://example.com/"/>
          <Relationship Id="local" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" TargetMode="External" Target="file:///tmp/private"/>
        </Relationships>"#;
        Ok(opc::rewrite_parts_with_additions(
            &original,
            &PACKAGE_LIMITS,
            BTreeMap::from([
                (sheet.to_owned(), worksheet.as_bytes().to_vec()),
                ("[content_types].xml".to_owned(), opc::encode_xml(&types)),
            ]),
            BTreeMap::from([
                (relationships.to_owned(), rels.as_bytes().to_vec()),
                (TABLE_PART.to_owned(), table_xml.as_bytes().to_vec()),
            ]),
        )?)
    }

    fn saved_table(bytes: &[u8]) -> El {
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS).unwrap();
        xml_tree::parse(&package.read(TABLE_PART).unwrap().unwrap()).unwrap()
    }

    #[test]
    fn imported_table_resizes_and_hyperlinks_round_trip() -> Result<(), Error> {
        let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c></row></sheetData>
            <hyperlinks>
                <hyperlink ref="D1:D2" r:id="web" location="section"/>
                <hyperlink ref="E1" location="'Sheet1'!$A$1"/>
                <hyperlink ref="F1" r:id="local"/>
            </hyperlinks>
            <tableParts count="1"><tablePart r:id="table"/></tableParts>
        </worksheet>"#;
        let table = r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Items" displayName="Items" ref="A1:A3" totalsRowCount="0">
          <autoFilter ref="A1:A3"/><tableColumns count="1"><tableColumn id="1" name="Item"/></tableColumns>
        </table>"#;
        let input = workbook_with_table(worksheet, table)?;
        let mut book = WorkbookSession::open(input.into())?;
        assert!(matches!(
            book.hyperlink_destination(0, 1, 3),
            Some(HyperlinkDestination::External(
                "https://example.com/#section"
            ))
        ));
        assert!(matches!(
            book.hyperlink_destination(0, 0, 4),
            Some(HyperlinkDestination::Cell(0, 0, 0))
        ));
        assert!(book.hyperlink_destination(0, 0, 5).is_none());
        assert!(book.resize_table(0, 0, 4, 2)?);
        assert!(book.resize_table(0, 0, 3, 1)?);
        let saved = book.save_bytes()?;
        let saved_table = saved_table(&saved);
        assert_eq!(saved_table.attr("ref"), Some("A1:B4"));
        assert_eq!(
            saved_table.child(Local("autoFilter")).unwrap().attr("ref"),
            Some("A1:B4")
        );
        assert_eq!(
            saved_table
                .child(Local("tableColumns"))
                .unwrap()
                .children(Local("tableColumn"))
                .count(),
            2
        );
        let reopened = WorkbookSession::open(saved.into())?;
        assert_eq!(reopened.sheet_tables(0).next().unwrap().1.range.last_col, 1);
        assert_eq!(reopened.grid_cell(0, 0, 1)?.unwrap().text, "Column2");
        assert!(reopened.hyperlink_destination(0, 1, 3).is_some());
        Ok(())
    }

    fn rich_table() -> Result<WorkbookSession, Error> {
        let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheetData>
                <row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Amount</t></is></c><c r="C1" t="inlineStr"><is><t>Double</t></is></c></row>
                <row r="2"><c r="B2"><v>4</v></c><c r="C2"><f>[@Amount]*2</f><v>8</v></c></row>
                <row r="3"><c r="B3"><v>3</v></c><c r="C3"><f>[@Amount]*2</f><v>6</v></c></row>
                <row r="4"><c r="A4" t="inlineStr"><is><t>Total</t></is></c><c r="B4"><f>SUBTOTAL(109,[Amount])</f><v>7</v></c></row>
                <row r="5"><c r="C5"><v>99</v></c></row>
            </sheetData>
            <tableParts count="1"><tablePart r:id="table"/></tableParts>
        </worksheet>"#;
        let table = r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Items" displayName="Items" ref="A1:C4" totalsRowCount="1">
          <autoFilter ref="A1:C3">
            <filterColumn colId="1"><filters><filter val="3"/></filters></filterColumn>
            <filterColumn colId="2" showButton="0"/>
            <sortState ref="A2:C3"><sortCondition ref="B2:B3" descending="1"/><sortCondition ref="C2:C3"/></sortState>
          </autoFilter>
          <tableColumns count="3">
            <tableColumn id="1" name="Item" totalsRowLabel="Total"/>
            <tableColumn id="2" name="Amount" totalsRowFunction="sum"/>
            <tableColumn id="3" name="Double"><calculatedColumnFormula>[@Amount]*2</calculatedColumnFormula></tableColumn>
          </tableColumns>
        </table>"#;
        WorkbookSession::open(workbook_with_table(worksheet, table)?.into())
    }

    #[test]
    fn totals_and_calculated_columns_move_without_replacing_entered_values() -> Result<(), Error> {
        let mut book = rich_table()?;
        book.format_cells(0, (3, 0), (3, 0), |style| style.font.bold = true)?;
        assert!(book.sheet_tables(0).next().unwrap().1.has_totals);
        assert!(book.resize_table(0, 0, 6, 2)?);
        // Recovery saves layout first and restores the worksheet's staged edits separately.
        let mut recovery = WorkbookSession::open(book.save_recovery_base()?.into())?;
        recovery.edit_cells(&book.draft_cells().collect::<Vec<_>>())?;
        assert_eq!(
            recovery.cell(0, 5, 2)?.formula.as_deref(),
            Some("[@Amount]*2")
        );

        let saved = book.save_bytes()?;
        let table = saved_table(&saved);
        assert_eq!(table.attr("ref"), Some("A1:C7"));
        let filter = table.child(Local("autoFilter")).unwrap();
        assert_eq!(filter.attr("ref"), Some("A1:C6"));
        assert_eq!(filter.child_attr(Local("sortState"), "ref"), Some("A2:C6"));
        assert_eq!(
            filter
                .child(Local("sortState"))
                .unwrap()
                .child_attr(Local("sortCondition"), "ref"),
            Some("B2:B6")
        );

        let mut reopened = WorkbookSession::open(saved.into())?;
        assert_eq!(reopened.cell(0, 3, 0)?.state, CellState::Blank);
        assert_eq!(reopened.cell(0, 6, 0)?.value.unwrap().text, "Total");
        assert!(reopened.cell_style(0, 6, 0).unwrap().font.bold);
        assert_eq!(
            reopened.cell(0, 6, 1)?.formula.as_deref(),
            Some("SUBTOTAL(109,[Amount])")
        );
        assert_eq!(
            reopened.cell(0, 3, 2)?.formula.as_deref(),
            Some("[@Amount]*2")
        );
        assert_eq!(reopened.cell(0, 4, 2)?.value.unwrap().text, "99");
        assert_eq!(
            reopened.cell(0, 5, 2)?.formula.as_deref(),
            Some("[@Amount]*2")
        );
        assert!(reopened.resize_table(0, 0, 6, 1)?);
        let table = saved_table(&reopened.save_bytes()?);
        let filter = table.child(Local("autoFilter")).unwrap();
        assert_eq!(filter.children(Local("filterColumn")).count(), 1);
        let sort = filter.child(Local("sortState")).unwrap();
        assert_eq!(sort.attr("ref"), Some("A2:B6"));
        assert_eq!(sort.children(Local("sortCondition")).count(), 1);
        assert!(reopened.resize_table(0, 0, 6, 0).is_err());
        assert_eq!(reopened.sheet_tables(0).next().unwrap().1.range.last_col, 1);
        Ok(())
    }

    #[test]
    fn a_totals_collision_leaves_original_cells_and_table_intact() -> Result<(), Error> {
        let mut book = rich_table()?;
        let original = book.save_bytes()?;
        assert!(book.resize_table(0, 0, 4, 2).is_err());
        assert_eq!(book.save_bytes()?, original);
        assert_eq!(book.cell(0, 4, 2)?.value.unwrap().text, "99");
        Ok(())
    }

    #[test]
    fn headerless_table_resize_keeps_first_row_as_data() -> Result<(), Error> {
        let worksheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <sheetData><row r="3"><c r="A3"><v>4</v></c><c r="B3" t="inlineStr"><is><t>Data</t></is></c></row></sheetData>
            <tableParts count="1"><tablePart r:id="table"/></tableParts>
        </worksheet>"#;
        let table = r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Items" displayName="Items" ref="A3:A4" headerRowCount="0">
          <tableColumns count="1"><tableColumn id="1" name="Item"/></tableColumns>
        </table>"#;
        let mut book = WorkbookSession::open(workbook_with_table(worksheet, table)?.into())?;
        assert_eq!(
            book.sheet_tables(0).next().unwrap().1.column_names,
            ["Item"]
        );
        assert!(book.resize_table(0, 0, 2, 1)?);
        let saved = book.save_bytes()?;
        assert_eq!(saved_table(&saved).attr("ref"), Some("A3:B3"));
        let reopened = WorkbookSession::open(saved.into())?;
        assert!(!reopened.sheet_tables(0).next().unwrap().1.has_header);
        assert_eq!(
            reopened.sheet_tables(0).next().unwrap().1.column_names,
            ["Item", "Column2"]
        );
        assert_eq!(reopened.cell(0, 2, 0)?.value.unwrap().text, "4");
        assert_eq!(reopened.cell(0, 2, 1)?.value.unwrap().text, "Data");
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn expands_only_a_table_with_a_new_adjacent_data_row() -> Result<(), Error> {
    let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
    book.set_cell(0, 0, 0, CellValue::Text("Amount"))?;
    book.set_cell(0, 1, 0, CellValue::Number(1.))?;
    book.create_table(
        0,
        CellMerge {
            first_row: 0,
            last_row: 1,
            first_col: 0,
            last_col: 0,
        },
        true,
    )?;
    book.set_cell(0, 2, 0, CellValue::Number(4.))?;
    assert!(!book.expand_table_at_row_entry(0, 2, 1));
    assert!(book.expand_table_at_row_entry(0, 2, 0));
    let saved = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(saved.sheet_tables(0).next().unwrap().1.range.last_row, 2);
    assert_eq!(saved.cell(0, 2, 0)?.value.unwrap().text, "4");
    Ok(())
}
