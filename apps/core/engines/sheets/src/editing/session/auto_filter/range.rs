use std::collections::{BTreeMap, BTreeSet};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{Error, MAX_FILTER_ROWS, WorkbookSession, grid, qualified};
use crate::{
    Workbook,
    editing::{PACKAGE_LIMITS, Parts, style::CellMerge, trees},
};

impl WorkbookSession {
    /// Enable filtering for an ordinary range, or remove the worksheet filter and its criteria.
    pub fn toggle_sheet_auto_filter(
        &mut self,
        sheet: usize,
        range: CellMerge,
    ) -> Result<(), Error> {
        let physical = self.sheet_at(sheet);
        self.check_layout_target(physical, range.first_row, range.first_col)?;
        let active = self
            .model
            .filters
            .get(physical)
            .into_iter()
            .flatten()
            .enumerate()
            .find(|(_, filter)| filter.table_part.is_none());
        let mut next = self.clone();
        if let Some((id, filter)) = active {
            let columns: BTreeSet<_> = filter
                .columns
                .keys()
                .copied()
                .chain(
                    self.changes
                        .filters
                        .columns
                        .range((physical, id, 0)..=(physical, id, u32::MAX))
                        .map(|(&(.., column), _)| column),
                )
                .collect();
            for column in columns {
                next.set_auto_filter_rule(
                    sheet,
                    filter.range.first_row,
                    filter.range.first_col + column,
                    None,
                )?;
            }
        } else {
            grid::coordinate(range.last_row, range.last_col)?;
            if range.first_row >= range.last_row
                || range.first_col > range.last_col
                || range.last_row - range.first_row > MAX_FILTER_ROWS
            {
                return Err(Error::Edit("Select a header and data rows to filter."));
            }
            if self
                .sheet_tables(sheet)
                .any(|(_, table)| range.overlaps(table.range))
            {
                return Err(Error::Edit("Use the filter on the table's own header."));
            }
        }
        let bytes = next.save_bytes()?;
        let book = Workbook::open(&bytes)?;
        let parts = Parts::open(&book)?;
        let path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_ref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut xml, _) = trees(&mut package, path)?;
        let mut replacements = BTreeMap::new();
        if active.is_some() {
            xml.children
                .retain(|node| !matches!(node, Node::El(el) if el.is(Local("autoFilter"))));
            let (mut main, _) = trees(&mut package, &parts.main)?;
            if let Some(names) = main.child_mut(Local("definedNames")) {
                let initial = names.children.len();
                names.children.retain(|node| !matches!(node, Node::El(el) if el.is(Local("definedName"))
                    && el.attr("name").is_some_and(|name| name.eq_ignore_ascii_case("_xlnm._FilterDatabase"))
                    && el.attr("localSheetId").and_then(|index| index.parse().ok()) == Some(sheet)));
                if initial != names.children.len() {
                    if names.elements().next().is_none() {
                        main.children.retain(
                            |node| !matches!(node, Node::El(el) if el.is(Local("definedNames"))),
                        );
                    }
                    replacements.insert(parts.main.clone(), opc::encode_xml(&main));
                }
            }
        } else {
            let reference = format!(
                "{}:{}",
                grid::reference((range.first_row, range.first_col)),
                grid::reference((range.last_row, range.last_col))
            );
            let position = xml.children.iter().position(|node| matches!(node, Node::El(el) if matches!(el.local(),
                "sortState" | "dataConsolidate" | "customSheetViews" | "mergeCells" | "phoneticPr" | "conditionalFormatting"
                | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter"
                | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags"
                | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls"
                | "webPublishItems" | "tableParts" | "extLst"))).unwrap_or(xml.children.len());
            xml.children.insert(
                position,
                El::new(qualified(&xml, "autoFilter"))
                    .with_attr("ref", reference)
                    .into(),
            );
        }
        replacements.insert(path.clone(), opc::encode_xml(&xml));
        self.install_structural_bytes(opc::rewrite_parts(&bytes, &PACKAGE_LIMITS, replacements)?)
    }
}
