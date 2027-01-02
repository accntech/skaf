use gridcraft_engine::formula::Expr;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use xml_tree::{El, Local, Node};

use super::{
    Address, Error, GridCell, WorkbookSession, grid, gridcraft, scalar_grid_value, sheet_position,
};
use crate::editing::{CellKind, qualified, style::CellMerge, translate_formula};

const EXT_URI: &str = "{CCE6A557-97BC-4B89-ADB6-D9C93CAAB3DF}";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const RULE_ATTRIBUTES: &[&str] = &[
    "type",
    "errorStyle",
    "imeMode",
    "operator",
    "allowBlank",
    "showDropDown",
    "showInputMessage",
    "showErrorMessage",
    "errorTitle",
    "error",
    "promptTitle",
    "prompt",
];

/// A portable Excel data-validation rule with formulas relative to its anchor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationRule {
    attributes: Vec<(String, String)>,
    formulas: [Option<String>; 2],
    anchor: (u32, u32),
    extended: bool,
}

pub(in crate::editing) type ValidationEdits = BTreeMap<Address, Option<ValidationRule>>;

#[derive(Debug)]
pub(super) struct ValidationRegion {
    ranges: Vec<CellMerge>,
    rule: ValidationRule,
}

pub(super) fn read_validations(sheet: &El) -> Vec<ValidationRegion> {
    let standard = sheet
        .child("x:dataValidations")
        .into_iter()
        .map(|group| (group, false));
    let extended = sheet
        .child("x:extLst")
        .into_iter()
        .flat_map(|extensions| extensions.children("x:ext"))
        .flat_map(|extension| extension.children(Local("dataValidations")))
        .map(|group| (group, true));
    standard
        .chain(extended)
        .flat_map(|(group, extended)| {
            group
                .children(Local("dataValidation"))
                .map(move |rule| (rule, extended))
        })
        .take(16_384)
        .filter_map(|(node, extended)| {
            let ranges = ranges(node);
            let first = ranges.first()?;
            let rule = ValidationRule {
                attributes: node
                    .attrs
                    .iter()
                    .filter(|(name, _)| RULE_ATTRIBUTES.contains(&name.as_str()))
                    .cloned()
                    .collect(),
                formulas: ["formula1", "formula2"]
                    .map(|tag| node.child(Local(tag)).map(El::deep_text)),
                anchor: (first.first_row, first.first_col),
                extended,
            };
            Some(ValidationRegion { ranges, rule })
        })
        .collect()
}

fn ranges(el: &El) -> Vec<CellMerge> {
    let reference = el
        .attr("sqref")
        .map(str::to_owned)
        .or_else(|| el.child(Local("sqref")).map(El::deep_text))
        .unwrap_or_default();
    reference
        .split_ascii_whitespace()
        .filter_map(|word| {
            let (first, last) = word.split_once(':').unwrap_or((word, word));
            let (first_row, first_col) = grid::cell_ref(first).ok()?;
            let (last_row, last_col) = grid::cell_ref(last).ok()?;
            (first_row <= last_row && first_col <= last_col).then_some(CellMerge {
                first_row,
                first_col,
                last_row,
                last_col,
            })
        })
        .collect()
}

impl ValidationRule {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find_map(|(key, val)| (key == name).then_some(val.as_str()))
    }

    fn translated(&self, to: (u32, u32)) -> Result<Self, Error> {
        let mut translated = self.clone();
        for formula in translated.formulas.iter_mut().flatten() {
            *formula = translate_formula(formula, self.anchor, to)?;
        }
        translated.anchor = to;
        Ok(translated)
    }

    fn valid(&self) -> bool {
        self.attributes.len() <= RULE_ATTRIBUTES.len()
            && self.attributes.iter().all(|(name, text)| {
                RULE_ATTRIBUTES.contains(&name.as_str())
                    && text.len() <= 8192
                    && text.chars().all(xml_tree::is_xml_char)
            })
            && self
                .formulas
                .iter()
                .flatten()
                .all(|text| text.len() <= 8192 && text.chars().all(xml_tree::is_xml_char))
    }
}

impl WorkbookSession {
    /// Set a literal drop-down list for a worksheet range. Pass no items to clear the rules.
    pub fn set_validation_list(
        &mut self,
        sheet: usize,
        range: CellMerge,
        items: Option<&[&str]>,
    ) -> Result<bool, Error> {
        let anchor = (range.first_row, range.first_col);
        let last = (range.last_row, range.last_col);
        grid::coordinate(anchor.0, anchor.1)?;
        grid::coordinate(last.0, last.1)?;
        let rows = last
            .0
            .checked_sub(anchor.0)
            .map(|count| u64::from(count) + 1);
        let cols = last
            .1
            .checked_sub(anchor.1)
            .map(|count| u64::from(count) + 1);
        if rows
            .zip(cols)
            .is_none_or(|(rows, cols)| rows * cols > 16_384)
        {
            return Err(Error::Edit(
                "Select up to 16,384 cells for data validation.",
            ));
        }
        let rule = match items {
            Some(items) => {
                let source = items.join(",");
                if items.is_empty()
                    || source.encode_utf16().count() > 255
                    || items.iter().any(|item| {
                        item.is_empty()
                            || item.contains([',', '"', '\r', '\n'])
                            || !item.chars().all(xml_tree::is_xml_char)
                    })
                {
                    return Err(Error::Edit(
                        "Enter nonempty list items totaling up to 255 characters, with no quotation marks.",
                    ));
                }
                Some(ValidationRule {
                    attributes: [
                        ("type", "list"),
                        ("errorStyle", "stop"),
                        ("allowBlank", "1"),
                        ("showErrorMessage", "1"),
                    ]
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
                    .to_vec(),
                    formulas: [Some(format!("\"{source}\"")), None],
                    anchor,
                    extended: false,
                })
            }
            None => None,
        };
        let edits = (anchor.0..=last.0)
            .flat_map(|row| (anchor.1..=last.1).map(move |col| (row, col)))
            .map(|(row, col)| (row, col, rule.clone()))
            .collect::<Vec<_>>();
        self.paste_validation_rules(sheet, &edits)
    }

    pub fn literal_validation_items(&self, sheet: usize, row: u32, col: u32) -> Option<&str> {
        let rule = self.validation_at((self.sheet_at(sheet), row, col))?;
        if rule.attr("type") != Some("list") {
            return None;
        }
        rule.formulas[0]
            .as_deref()?
            .strip_prefix('"')?
            .strip_suffix('"')
    }

    /// Check a direct literal cell entry against a stop-style literal list.
    pub fn accepts_validated_entry(
        &self,
        sheet: usize,
        row: u32,
        col: u32,
        value: super::CellValue<'_>,
    ) -> bool {
        use super::CellValue;

        let Some(rule) = self.validation_at((self.sheet_at(sheet), row, col)) else {
            return true;
        };
        if rule.attr("type") != Some("list")
            || !matches!(rule.attr("showErrorMessage"), Some("1" | "true"))
            || !matches!(rule.attr("errorStyle"), None | Some("stop"))
            || matches!(value, CellValue::Blank | CellValue::Formula(_))
        {
            return true;
        }
        let Some(items) = self.literal_validation_items(sheet, row, col) else {
            return true;
        };
        items.split(',').any(|item| match value {
            CellValue::Text(value) => item.to_lowercase() == value.to_lowercase(),
            CellValue::Number(value) => item.parse::<f64>().ok() == Some(value),
            CellValue::Boolean(value) => {
                item.eq_ignore_ascii_case(if value { "TRUE" } else { "FALSE" })
            }
            CellValue::Blank | CellValue::Formula(_) => true,
        })
    }

    pub fn validation_rule(&self, sheet: usize, row: u32, col: u32) -> Option<ValidationRule> {
        self.validation_at((self.sheet_at(sheet), row, col))
            .cloned()
    }

    fn validation_at(&self, key @ (sheet, row, col): Address) -> Option<&ValidationRule> {
        if let Some(rule) = self.changes.validation_edits.get(&key) {
            return rule.as_ref();
        }
        self.model
            .validations
            .get(sheet)?
            .iter()
            .find(|region| region.ranges.iter().any(|range| range.contains(row, col)))
            .map(|region| &region.rule)
    }

    pub fn paste_validation_rules(
        &mut self,
        sheet: usize,
        updates: &[(u32, u32, Option<ValidationRule>)],
    ) -> Result<bool, Error> {
        let sheet = self.sheet_at(sheet);
        let mut staged = BTreeMap::new();
        for (row, col, rule) in updates {
            self.check_layout_target(sheet, *row, *col)?;
            let key = (sheet, *row, *col);
            if rule.as_ref().is_some_and(|rule| !rule.valid()) {
                return Err(Error::Edit(
                    "The clipboard contains an invalid validation rule.",
                ));
            }
            let rule = rule
                .as_ref()
                .map(|rule| rule.translated((*row, *col)))
                .transpose()?;
            let previous = self
                .validation_at(key)
                .map(|old| old.translated((*row, *col)))
                .transpose()?;
            if rule != previous {
                staged.insert(key, rule);
            }
        }
        if staged.len() + self.changes.validation_edits.len() > crate::editing::MAX_EDITS {
            return Err(Error::Edit("Too many validation rules are staged."));
        }
        if staged.is_empty() {
            return Ok(false);
        }
        Arc::make_mut(&mut self.changes)
            .validation_edits
            .extend(staged);
        Ok(true)
    }

    /// Values from the cell's Excel list validation. `None` means there is no list rule.
    pub fn validation_list(&self, sheet: usize, row: u32, col: u32) -> Option<Vec<GridCell>> {
        let sheet = self.sheet_at(sheet);
        let rule = self
            .validation_at((sheet, row, col))
            .filter(|rule| rule.attr("type") == Some("list"))?;
        Some(
            self.validation_values(sheet, row, col, rule)
                .unwrap_or_default(),
        )
    }

    fn validation_values(
        &self,
        sheet: usize,
        row: u32,
        col: u32,
        rule: &ValidationRule,
    ) -> Option<Vec<GridCell>> {
        if matches!(rule.attr("showDropDown"), Some("1" | "true")) {
            return None;
        }
        let source = rule.formulas[0].as_ref()?;
        let formula =
            translate_formula(source, rule.anchor, (row, col)).unwrap_or_else(|_| source.clone());
        let expr = gridcraft::parse(&formula)?;
        if let Expr::Text(text) = expr {
            return Some(
                text.split(',')
                    .map(|text| GridCell {
                        text: text.to_owned(),
                        kind: CellKind::Text,
                    })
                    .collect(),
            );
        }
        let order = self.order.as_deref();
        let book = self.model.calculation_book(&self.changes, order);
        let origin = (sheet_position(order, sheet), row, col);
        let result = gridcraft::evaluate(
            &expr,
            origin,
            &book,
            &self.model.parts.external_links,
            super::current_serial(),
            &mut |(sheet, row, col), _| {
                let sheet = order.map_or(sheet, |order| order.by_position[sheet]);
                self.model.lookup(&self.changes, (sheet, row, col))
            },
        );
        let values = match result {
            gridcraft::FormulaResult::Scalar(value) => vec![value],
            gridcraft::FormulaResult::Array { values, .. } => values,
        };
        Some(
            values
                .iter()
                .filter(|value| !matches!(value, super::Scalar::Error(_)))
                .filter_map(scalar_grid_value)
                .collect(),
        )
    }
}

pub(in crate::editing) fn write_validations(
    sheet: &mut El,
    index: usize,
    changes: &ValidationEdits,
) -> bool {
    let edits: BTreeMap<_, _> = changes
        .range((index, 0, 0)..=(index, u32::MAX, u32::MAX))
        .map(|(&(_, row, col), value)| ((row, col), value.as_ref()))
        .collect();
    if edits.is_empty() {
        return false;
    }

    let standard = |el: &El| el.is(Local("dataValidations"));
    if let Some(group) = sheet.child_mut(Local("dataValidations")) {
        rewrite_group(group, &edits, false);
    } else if edits.values().flatten().any(|rule| !rule.extended) {
        let mut group = El::new(qualified(sheet, "dataValidations"));
        rewrite_group(&mut group, &edits, false);
        let before = sheet.children.iter().position(|node| matches!(node, Node::El(el) if matches!(el.local(),
            "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks"
            | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing"
            | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems"
            | "tableParts" | "extLst"))).unwrap_or(sheet.children.len());
        sheet.children.insert(before, group.into());
    }
    sheet.children.retain(
        |node| !matches!(node, Node::El(el) if standard(el) && el.attr("count") == Some("0")),
    );

    let add_extended = edits.values().flatten().any(|rule| rule.extended);
    if sheet.child(Local("extLst")).is_none() && add_extended {
        sheet.push(El::new(qualified(sheet, "extLst")));
    }
    if let Some(extensions) = sheet.child_mut(Local("extLst")) {
        if !extensions.children(Local("ext")).any(|node| {
            node.attr("uri")
                .is_some_and(|uri| uri.eq_ignore_ascii_case(EXT_URI))
        }) && add_extended
        {
            extensions.push(El::new(qualified(extensions, "ext")).with_attr("uri", EXT_URI));
        }
        if let Some(extension) = extensions.elements_mut().find(|node| {
            node.is(Local("ext"))
                && node
                    .attr("uri")
                    .is_some_and(|uri| uri.eq_ignore_ascii_case(EXT_URI))
        }) {
            if extension.child(Local("dataValidations")).is_none() && add_extended {
                extension.push(El::new("x14:dataValidations").with_attr("xmlns:x14", X14));
            }
            if let Some(group) = extension.child_mut(Local("dataValidations")) {
                rewrite_group(group, &edits, true);
            }
            extension.children.retain(|node| !matches!(node, Node::El(el) if standard(el) && el.attr("count") == Some("0")));
        }
    }
    true
}

fn rewrite_group(
    group: &mut El,
    edits: &BTreeMap<(u32, u32), Option<&ValidationRule>>,
    extended: bool,
) {
    group.children.retain_mut(|node| {
        let Node::El(rule) = node else {
            return true;
        };
        if !rule.is(Local("dataValidation")) {
            return true;
        }
        let old = ranges(rule);
        let new = old
            .iter()
            .flat_map(|range| subtract_cells(*range, edits))
            .collect::<Vec<_>>();
        let Some((old_first, new_first)) = old.first().zip(new.first()) else {
            return old.is_empty();
        };
        if old == new {
            return true;
        }
        let from = (old_first.first_row, old_first.first_col);
        let to = (new_first.first_row, new_first.first_col);
        if from != to {
            for tag in ["formula1", "formula2"] {
                if let Some(container) = rule.child_mut(Local(tag)) {
                    let formula = if extended && container.child(Local("f")).is_some() {
                        let Some(formula) = container.child_mut(Local("f")) else {
                            continue;
                        };
                        formula
                    } else {
                        container
                    };
                    if let Ok(text) = translate_formula(&formula.deep_text(), from, to) {
                        formula.children = vec![Node::Text(text)];
                    }
                }
            }
        }
        let references = new
            .iter()
            .map(|range| {
                let first = grid::reference((range.first_row, range.first_col));
                if range.first_row == range.last_row && range.first_col == range.last_col {
                    first
                } else {
                    format!(
                        "{first}:{}",
                        grid::reference((range.last_row, range.last_col))
                    )
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if extended {
            if let Some(reference) = rule.child_mut(Local("sqref")) {
                reference.children = vec![Node::Text(references)];
            }
        } else {
            rule.set_attr("sqref", references);
        }
        true
    });
    let tag = qualified(group, "dataValidation");
    for (&at, rule) in edits {
        let Some(rule) = rule.filter(|rule| rule.extended == extended) else {
            continue;
        };
        let mut node = if extended {
            El::new("x14:dataValidation")
                .with_attr("xmlns:x14", X14)
                .with_attr("xmlns:xm", XM)
        } else {
            El::new(&tag)
        };
        for (key, value) in &rule.attributes {
            node.set_attr(key, value);
        }
        for (tag, value) in ["formula1", "formula2"].into_iter().zip(&rule.formulas) {
            if let Some(value) = value {
                node.push(if extended {
                    El::new(format!("x14:{tag}")).with_child(El::new("xm:f").with_text(value))
                } else {
                    El::new(qualified(&node, tag)).with_text(value)
                });
            }
        }
        let reference = grid::reference(at);
        if extended {
            node.push(El::new("xm:sqref").with_text(reference));
        } else {
            node.set_attr("sqref", reference);
        }
        group.push(node);
    }
    group.set_attr("count", group.children(Local("dataValidation")).count());
}

fn subtract_cells(
    range: CellMerge,
    edits: &BTreeMap<(u32, u32), Option<&ValidationRule>>,
) -> Vec<CellMerge> {
    let mut result = Vec::new();
    let mut pending = edits
        .range((range.first_row, 0)..=(range.last_row, u32::MAX))
        .map(|(&at, _)| at)
        .filter(|&(_, col)| (range.first_col..=range.last_col).contains(&col))
        .peekable();
    let mut first_row = range.first_row;
    while let Some(&(row, _)) = pending.peek() {
        if first_row < row {
            result.push(CellMerge {
                first_row,
                last_row: row - 1,
                ..range
            });
        }
        let mut first_col = range.first_col;
        while let Some((_, col)) = pending.next_if(|&(r, _)| r == row) {
            if first_col < col {
                result.push(CellMerge {
                    first_row: row,
                    last_row: row,
                    first_col,
                    last_col: col - 1,
                });
            }
            first_col = col + 1;
        }
        if first_col <= range.last_col {
            result.push(CellMerge {
                first_row: row,
                last_row: row,
                first_col,
                ..range
            });
        }
        first_row = row + 1;
    }
    if first_row <= range.last_row {
        result.push(CellMerge { first_row, ..range });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn literal_list_validation_saves_checks_values_and_clears_one_cell() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let range = CellMerge {
            first_row: 1,
            last_row: 2,
            first_col: 2,
            last_col: 2,
        };
        assert!(book.set_validation_list(0, range, Some(&["Pending", "Approved"]))?);
        let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(book.accepts_validated_entry(0, 1, 2, CellValue::Text("approved")));
        assert!(!book.accepts_validated_entry(0, 1, 2, CellValue::Text("Other")));
        assert_eq!(book.validation_list(0, 2, 2).unwrap()[0].text, "Pending");
        assert!(book.set_validation_list(
            0,
            CellMerge {
                last_row: 1,
                ..range
            },
            None
        )?);
        let book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(book.validation_rule(0, 1, 2).is_none());
        assert_eq!(
            book.literal_validation_items(0, 2, 2),
            Some("Pending,Approved")
        );
        Ok(())
    }
}
