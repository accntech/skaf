use std::{collections::BTreeSet, path::Path};

use gridcraft_engine::{
    core::RangeRef,
    formula::{SheetSel, parse_name},
};

use super::*;
use crate::editing::{
    Coord, external_links,
    formula::{MAX_CELLS, Scalar},
    formula_file, grid,
    session::{clipboard_metadata::links, source_scalar},
};

const MAX_CACHE_CELLS: usize = 4 * MAX_CELLS;

pub(super) struct ExportLinks<'a> {
    source: &'a WorkbookSession,
    selected: usize,
    index: usize,
    other_sheets: Vec<(&'a str, &'a str)>,
    scoped_names: BTreeMap<(usize, String), String>,
    linked_names: BTreeMap<(usize, String), Expr>,
    references: BTreeMap<usize, BTreeSet<Coord>>,
    seen_ranges: HashSet<(usize, RangeRef)>,
    remaining_cells: usize,
}

impl<'a> ExportLinks<'a> {
    pub(super) fn new(source: &'a WorkbookSession, selected: usize, workbook: &El) -> Self {
        let index = workbook
            .child(Local("externalReferences"))
            .map_or(1, |refs| {
                refs.children(Local("externalReference")).count() + 1
            });
        let other_sheets = source
            .sheet_names()
            .iter()
            .enumerate()
            .filter(|&(index, _)| index != selected)
            .map(|(_, name)| (name.as_str(), name.as_str()))
            .collect();
        let scoped_names = workbook
            .child(Local("definedNames"))
            .into_iter()
            .flat_map(|names| names.children(Local("definedName")))
            .filter_map(|name| {
                let scope = sheet_index(name, "localSheetId")?;
                Some((
                    (scope, name.attr("name")?.to_lowercase()),
                    name.text().into_owned(),
                ))
            })
            .collect();
        Self {
            source,
            selected,
            index,
            other_sheets,
            scoped_names,
            linked_names: BTreeMap::new(),
            references: BTreeMap::new(),
            seen_ranges: HashSet::new(),
            remaining_cells: MAX_CACHE_CELLS,
        }
    }

    pub(super) fn rewrite(&mut self, element: &mut El) -> Result<(), Error> {
        match element.local() {
            "f"
            | "formula"
            | "formula1"
            | "formula2"
            | "definedName"
            | "calculatedColumnFormula"
            | "totalsRowFormula" => {
                let source = element.text();
                if let Some(next) = self.formula(&source)? {
                    element.children = vec![Node::Text(next)];
                }
            }
            "hyperlinks" => element.children.retain(|node| {
                !matches!(node, Node::El(link)
                if link.is(Local("hyperlink"))
                && !link.attrs.iter().any(|(key, _)| key.ends_with(":id"))
                && link.attr("location").is_some_and(|location| {
                    sheet_names::rewrite_reference(
                        location.strip_prefix('#').unwrap_or(location), &self.other_sheets
                    ).is_some()
                }))
            }),
            _ => {}
        }
        for child in element.elements_mut() {
            self.rewrite(child)?;
        }
        if element.is(Local("c"))
            && let Some((formula_index, formula)) =
                element
                    .children
                    .iter()
                    .enumerate()
                    .find_map(|(index, node)| match node {
                        Node::El(el) if el.is(Local("f")) => Some((index, el)),
                        _ => None,
                    })
            && let Some((row, column)) = element.attr("r").and_then(|r| grid::cell_ref(r).ok())
        {
            // The shared anchor was rewritten above. Collect the translated
            // source references for followers whose XML stores only an index.
            if formula.attr("t") == Some("shared")
                && formula.text().is_empty()
                && let Some(expanded) = self.source.cell(self.selected, row, column)?.formula
            {
                self.formula(&expanded)?;
            }
            if element.child(Local("v")).is_none() {
                let value = self.value(self.selected, (row, column));
                if !matches!(value, Scalar::Blank | Scalar::Unknown) {
                    element.remove_attr("t");
                    grid::write_formula_cache(element, formula_index + 1, value);
                }
            }
        }
        Ok(())
    }

    fn formula(&mut self, source: &str) -> Result<Option<String>, Error> {
        if sheet_names::rewrite_reference(source, &self.other_sheets).is_none() {
            return Ok(None);
        }
        let body = source.strip_prefix('=').unwrap_or(source);
        let expr = parse_name(&external_links::normalize_source(body))
            .map_err(|_| Error::Edit("A formula from another sheet could not be linked."))?;
        let mut error = None;
        let linked = expr.map(&mut |mut node| {
            let result = match &mut node {
                Expr::Ref(reference) => {
                    let range = reference.range();
                    self.qualify(&mut reference.sheet, range)
                }
                Expr::Name(name) => self.qualify_name(name),
                _ => Ok(()),
            };
            if let Err(cause) = result {
                error = Some(cause);
            }
            node
        });
        if let Some(error) = error {
            return Err(error);
        }
        let formula = print(&linked);
        Ok(Some(format!(
            "{}{}",
            &source[..source.len() - body.len()],
            formula_file::to_file(&formula)
        )))
    }

    fn sheet(&self, name: &str) -> Option<usize> {
        self.source
            .sheet_names()
            .iter()
            .position(|sheet| same_name(name, sheet))
    }

    fn qualify(&mut self, selector: &mut SheetSel, range: RangeRef) -> Result<(), Error> {
        match selector {
            SheetSel::Named(name) => {
                if let Some(sheet) = self.sheet(name).filter(|&sheet| sheet != self.selected) {
                    self.cache_range(sheet, range);
                    *name = format!("[{}]{}", self.index, self.source.sheet_names()[sheet]);
                }
            }
            SheetSel::Span(first, last) => {
                if let (Some(a), Some(b)) = (self.sheet(first), self.sheet(last)) {
                    let span = a.min(b)..=a.max(b);
                    if span.contains(&self.selected) {
                        if a != b {
                            return Err(Error::Edit(
                                "A formula spans both this sheet and other sheets in the workbook.",
                            ));
                        }
                    } else {
                        for sheet in span {
                            self.cache_range(sheet, range);
                        }
                        *first = format!("[{}]{}", self.index, self.source.sheet_names()[a]);
                    }
                }
            }
            SheetSel::Current => {}
        }
        Ok(())
    }

    fn qualify_name(&mut self, name: &mut String) -> Result<(), Error> {
        let Some((scope, local)) = name.rsplit_once('!') else {
            return Ok(());
        };
        let Some(sheet) = self.sheet(scope).filter(|&sheet| sheet != self.selected) else {
            return Ok(());
        };
        let key = (sheet, local.to_lowercase());
        if !self.linked_names.contains_key(&key) {
            let mut definition = self
                .scoped_names
                .get(&key)
                .and_then(|formula| external_links::linked_definition(formula, "0", Some(scope)))
                .ok_or(Error::Edit(
                    "A defined name from another sheet could not be linked.",
                ))?;
            if let Expr::Ref(reference) = &mut definition {
                match &mut reference.sheet {
                    SheetSel::Named(name) => {
                        if let Some(sheet) =
                            name.strip_prefix("[0]").and_then(|name| self.sheet(name))
                        {
                            self.cache_range(sheet, reference.range());
                        }
                    }
                    SheetSel::Span(first, last) => {
                        let a = first.strip_prefix("[0]").and_then(|name| self.sheet(name));
                        let b = last.strip_prefix("[0]").and_then(|name| self.sheet(name));
                        if let (Some(a), Some(b)) = (a, b) {
                            for sheet in a.min(b)..=a.max(b) {
                                self.cache_range(sheet, reference.range());
                            }
                        }
                        if let SheetSel::Span(_, last) = &mut reference.sheet {
                            *last = last.strip_prefix("[0]").unwrap_or(last).to_owned();
                        }
                    }
                    SheetSel::Current => {}
                }
            }
            self.linked_names.insert(key, definition);
        }
        *name = format!(
            "[{}]{}!{local}",
            self.index,
            self.source.sheet_names()[sheet]
        );
        Ok(())
    }

    fn cache_range(&mut self, sheet: usize, range: RangeRef) {
        let cells = self.references.entry(sheet).or_default();
        // Larger references can use the formula's own saved result until the link is refreshed.
        if range.count() <= MAX_CELLS as u64
            && self.remaining_cells != 0
            && self.seen_ranges.insert((sheet, range))
        {
            let count = (range.count() as usize).min(self.remaining_cells);
            cells.extend(range.iter().take(count).map(|cell| (cell.row, cell.col)));
            self.remaining_cells -= count;
        }
    }

    fn value(&self, sheet: usize, (row, column): Coord) -> Scalar {
        let key = (self.source.sheet_at(sheet), row, column);
        let value = self.source.model.lookup(&self.source.changes, key);
        if value == Scalar::Unknown && !self.source.changes.results.contains_key(&key) {
            return self
                .source
                .model
                .source
                .get(&key)
                .filter(|cell| cell.value.is_some())
                .map_or(value, source_scalar);
        }
        value
    }

    pub(super) fn finish(
        self,
        bytes: Vec<u8>,
        main: &str,
        path: Option<&Path>,
    ) -> Result<Vec<u8>, Error> {
        if self.references.is_empty() && self.linked_names.is_empty() {
            return Ok(bytes);
        }
        let path = path.ok_or(Error::Edit(
            "Save the original workbook before transferring a sheet with linked formulas.",
        ))?;
        let mut names = El::new("sheetNames");
        for name in self.source.sheet_names() {
            names.push(El::new("sheetName").with_attr("val", name));
        }
        let mut cache = El::new("externalBook").with_child(names);
        if !self.linked_names.is_empty() {
            let mut definitions = El::new("definedNames");
            for ((sheet, name), expr) in &self.linked_names {
                definitions.push(
                    El::new("definedName")
                        .with_attr("name", name)
                        .with_attr("sheetId", sheet)
                        .with_attr("refersTo", print(expr)),
                );
            }
            cache.push(definitions);
        }
        let mut dataset = El::new("sheetDataSet");
        let mut remaining_text: usize = 8 << 20;
        for (&sheet, positions) in &self.references {
            let mut data = El::new("sheetData").with_attr("sheetId", sheet);
            let mut rows = BTreeMap::new();
            for &(row, column) in positions {
                let position = (row, column);
                let value = self.value(sheet, position);
                if let Some(remaining) = remaining_text.checked_sub(value.text_len()) {
                    remaining_text = remaining;
                    if let Some(cell) = links::cached_cell(position, &value) {
                        rows.entry(row)
                            .or_insert_with(|| El::new("row").with_attr("r", row + 1))
                            .push(cell);
                    }
                }
            }
            for row in rows.into_values() {
                data.push(row);
            }
            dataset.push(data);
        }
        cache.push(dataset);
        let (bytes, _) =
            links::add_external_link(&bytes, main, &links::local_file_url(path)?, cache)?;
        Ok(bytes)
    }
}
