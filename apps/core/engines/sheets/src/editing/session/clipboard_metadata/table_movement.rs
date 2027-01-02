//! Transfer ordinary Excel table parts alongside a cross-workbook cell move.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use gridcraft_engine::formula::{
    Anchor, Expr, RefKind, Reference, SheetSel, StructItem, StructRef, fold_name, parse, same_name,
};
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{CellMerge, Error, PACKAGE_LIMITS, SheetTable, WorkbookSession, grid};
use crate::editing::{Coord, formula_file, qualified, trees};

pub(in crate::editing::session) const CONTENT_TYPES: &str = "[Content_Types].xml";
pub(in crate::editing::session) const TABLE_CONTENT: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml";
pub(in crate::editing::session) const TRANSITIONAL: &str =
    "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(in crate::editing::session) const STRICT: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
pub(in crate::editing::session) const STRICT_RELS: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships";
pub(in crate::editing::session) const TRANSITIONAL_RELS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

mod styles;

pub(super) enum TableReference {
    Keep(Expr),
    Cells(Reference),
}

pub(super) struct TableMove {
    source: CellMerge,
    target: CellMerge,
    names: Vec<String>,
    defined_names: Vec<(Option<usize>, String)>,
    source_tables: Vec<(usize, SheetTable)>,
    moved: Vec<Part>,
    formulas: Vec<(Coord, String)>,
    hidden_rows: BTreeSet<u32>,
    style_source: Option<styles::StyleSource>,
}

struct Part {
    original_part: String,
    original_name: String,
    new_name: String,
    root: El,
    formulas: Vec<usize>,
}

impl TableMove {
    pub(super) fn prepare(
        book: &WorkbookSession,
        sheet: usize,
        source: CellMerge,
        target: &WorkbookSession,
        target_sheet: usize,
        destination: CellMerge,
    ) -> Result<Self, Error> {
        if target
            .sheet_tables(target_sheet)
            .any(|(_, table)| table.range.overlaps(destination))
        {
            return Err(Error::Edit(
                "The destination overlaps an existing Excel table.",
            ));
        }
        let should_move = |table: &SheetTable| table.range.overlaps(source);
        let source_tables: Vec<_> = (0..book.sheet_names().len())
            .flat_map(|sheet| {
                book.sheet_tables(sheet)
                    .map(move |(_, table)| (sheet, table.clone()))
            })
            .collect();
        let mut plan = Self {
            source,
            target: destination,
            names: book.sheet_names().to_vec(),
            defined_names: book
                .model
                .parts
                .formula_names
                .iter()
                .map(|name| {
                    (
                        name.scope.map(|sheet| book.position_of(sheet)),
                        name.name.clone(),
                    )
                })
                .collect(),
            source_tables,
            moved: Vec::new(),
            formulas: Vec::new(),
            hidden_rows: BTreeSet::new(),
            style_source: None,
        };
        if !plan
            .source_tables
            .iter()
            .any(|(host, table)| *host == sheet && should_move(table))
        {
            return Ok(plan);
        }
        let bytes = book.save_bytes()?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut names: BTreeSet<_> = (0..target.sheet_names().len())
            .flat_map(|sheet| {
                target
                    .sheet_tables(sheet)
                    .map(|(_, table)| fold_name(&table.name))
            })
            .chain(
                target
                    .model
                    .parts
                    .formula_names
                    .iter()
                    .map(|name| fold_name(&name.name)),
            )
            .collect();
        for (_, table) in plan
            .source_tables
            .iter()
            .filter(|(host, table)| *host == sheet && should_move(table))
        {
            if !contains(source, table.range) {
                return Err(Error::Edit(
                    "Select the entire Excel table before cutting it.",
                ));
            }
            let (root, _) = trees(&mut package, &table.part)?;
            if !table.can_resize
                || !package.rels(&table.part)?.list.is_empty()
                || styles::uses_named_cell_styles(&root)
            {
                return Err(Error::Edit(
                    "This table uses named cell styles or attachments that cannot be transferred.",
                ));
            }
            if styles::requires_transfer(&root) && plan.style_source.is_none() {
                let parts = crate::editing::Parts::open(&crate::Workbook::open(&bytes)?)?;
                plan.style_source = Some(styles::StyleSource::read(&mut package, &parts)?);
            }
            let new_name = allocate_name(&mut names, &table.name)?;
            let mut formulas = Vec::new();
            if let Some(columns) = root.child(Local("tableColumns")) {
                for (index, column) in columns.children(Local("tableColumn")).enumerate() {
                    for (tag, row) in [
                        (
                            "calculatedColumnFormula",
                            table.range.first_row + u32::from(table.has_header),
                        ),
                        ("totalsRowFormula", table.range.last_row),
                    ] {
                        if let Some(formula) = column.child(Local(tag)) {
                            formulas.push(plan.formulas.len());
                            plan.formulas.push((
                                (row, table.range.first_col + index as u32),
                                formula_file::from_file(&formula.deep_text()),
                            ));
                        }
                    }
                }
            }
            if root
                .child(Local("autoFilter"))
                .is_some_and(|filter| filter.children(Local("filterColumn")).next().is_some())
                && let Some(layout) = book.sheet_layout(sheet)
            {
                let data_start = table.range.first_row + u32::from(table.has_header);
                let data_end = table
                    .range
                    .last_row
                    .saturating_sub(u32::from(table.has_totals));
                plan.hidden_rows.extend(
                    layout
                        .hidden_rows
                        .iter()
                        .copied()
                        .filter(|row| (data_start..=data_end).contains(row)),
                );
            }
            plan.moved.push(Part {
                original_part: table.part.clone(),
                original_name: table.name.clone(),
                new_name,
                root,
                formulas,
            });
        }
        plan.check_other_metadata_references(book, &mut package)?;
        Ok(plan)
    }

    pub(super) fn formulas(&self) -> Vec<(usize, Coord, String)> {
        self.formulas
            .iter()
            .enumerate()
            .map(|(index, (position, source))| (index, *position, source.clone()))
            .collect()
    }

    pub(super) fn resolve(
        &self,
        node: &Expr,
        host: usize,
        position: Coord,
        carried: bool,
    ) -> Result<Option<TableReference>, Error> {
        let (structured, identified) = match node {
            Expr::Struct(reference) if reference.table.is_empty() => (
                Some(reference),
                self.source_tables.iter().find(|(sheet, table)| {
                    *sheet == host && table.range.contains(position.0, position.1)
                }),
            ),
            Expr::Struct(reference) => (Some(reference), self.find_table(&reference.table)),
            Expr::Name(name)
                if !self.defined_names.iter().any(|(scope, declared)| {
                    scope.is_none_or(|scope| scope == host) && same_name(declared, name)
                }) =>
            {
                (None, self.find_table(name))
            }
            _ => return Ok(None),
        };
        let Some((sheet, table)) = identified else {
            return Ok(None);
        };
        if let Some(moved) = self
            .moved
            .iter()
            .find(|part| same_name(&part.original_name, &table.name))
        {
            if carried {
                let updated = match structured {
                    Some(reference) if reference.table.is_empty() => node.clone(),
                    Some(reference) => Expr::Struct(StructRef {
                        table: moved.new_name.clone(),
                        ..reference.clone()
                    }),
                    None => Expr::Name(moved.new_name.clone()),
                };
                return Ok(Some(TableReference::Keep(updated)));
            }
        } else if !carried {
            return Ok(None);
        }
        let range = structured_range(table, structured, position)?;
        let absolute = |row, col| Anchor {
            row,
            col,
            row_abs: true,
            col_abs: true,
        };
        let first = absolute(range.first_row, range.first_col);
        let last = absolute(range.last_row, range.last_col);
        Ok(Some(TableReference::Cells(Reference {
            sheet: SheetSel::Named(
                self.names
                    .get(*sheet)
                    .ok_or(Error::SheetIndex(*sheet))?
                    .clone(),
            ),
            kind: if first == last {
                RefKind::Cell(first)
            } else {
                RefKind::Range(first, last)
            },
        })))
    }

    fn find_table(&self, name: &str) -> Option<&(usize, SheetTable)> {
        self.source_tables
            .iter()
            .find(|(_, table)| same_name(&table.name, name))
    }

    fn check_other_metadata_references(
        &self,
        book: &WorkbookSession,
        package: &mut LazyPackage<'_>,
    ) -> Result<(), Error> {
        let refers_to_moved = |source: &str| {
            let Ok(expr) = parse(source.trim_start_matches('=')) else {
                return false;
            };
            let mut found = false;
            expr.walk(&mut |node| {
                let name = match node {
                    Expr::Name(name) => Some(name.as_str()),
                    Expr::Struct(r) => Some(r.table.as_str()),
                    _ => None,
                };
                found |= name.is_some_and(|name| {
                    self.moved
                        .iter()
                        .any(|table| same_name(&table.original_name, name))
                });
            });
            found
        };
        if book
            .model
            .parts
            .formula_names
            .iter()
            .any(|name| refers_to_moved(&name.formula))
        {
            return Err(Error::Edit(
                "A workbook defined name refers to the table being moved.",
            ));
        }
        for relation in package
            .rels(&book.model.parts.main)?
            .list
            .into_iter()
            .filter(|relation| !relation.external && relation.kind() == "pivotCacheDefinition")
        {
            let pivot = read_xml(package, &relation.target)?;
            if pivot.find_all(Local("worksheetSource")).any(|source| {
                source.attr("name").is_some_and(|name| {
                    self.moved
                        .iter()
                        .any(|table| same_name(&table.original_name, name))
                })
            }) {
                return Err(Error::Edit("A PivotTable uses the table being moved."));
            }
        }
        for (_, table) in &self.source_tables {
            if self
                .moved
                .iter()
                .any(|part| part.original_part == table.part)
            {
                continue;
            }
            let (root, _) = trees(package, &table.part)?;
            if ["totalsRowFormula", "calculatedColumnFormula"]
                .into_iter()
                .any(|tag| {
                    root.find_all(Local(tag)).any(|element| {
                        refers_to_moved(&formula_file::from_file(&element.deep_text()))
                    })
                })
            {
                return Err(Error::Edit(
                    "Another table's formula refers to the table being moved.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn apply(
        self,
        outgoing: WorkbookSession,
        sheet: usize,
        mut incoming: WorkbookSession,
        target_sheet: usize,
        formulas: Vec<(usize, String)>,
    ) -> Result<(WorkbookSession, WorkbookSession), Error> {
        if self.moved.is_empty() {
            return Ok((outgoing, incoming));
        }
        let formula_map: BTreeMap<_, _> = formulas.into_iter().collect();
        self.validate_destination_formula_count(&formula_map)?;
        let incoming_bytes = incoming.save_bytes()?;
        let outgoing_bytes = outgoing.save_bytes()?;
        let new_source = self.remove_parts(&outgoing_bytes, sheet)?;
        let new_destination = self.add_parts(&incoming_bytes, target_sheet, &formula_map)?;
        let mut outgoing = outgoing;
        outgoing.install_structural_bytes(new_source)?;
        incoming.install_structural_bytes(new_destination)?;
        outgoing.recalculate_all();
        incoming.recalculate_all();
        Ok((outgoing, incoming))
    }

    fn validate_destination_formula_count(
        &self,
        formulas: &BTreeMap<usize, String>,
    ) -> Result<(), Error> {
        if formulas.len() != self.formulas.len()
            || !(0..self.formulas.len()).all(|slot| formulas.contains_key(&slot))
        {
            return Err(Error::Edit("A moved table formula was not translated."));
        }
        Ok(())
    }

    fn remove_parts(&self, bytes: &[u8], sheet: usize) -> Result<Vec<u8>, Error> {
        let workbook = crate::Workbook::open(bytes)?;
        let parts = crate::editing::Parts::open(&workbook)?;
        let path = worksheet_path(&parts, sheet)?;
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = trees(&mut package, path)?;
        let rel_path = opc::rels_path(path);
        let mut relationships = read_xml(&mut package, &rel_path)?;
        let mut content_types = read_xml(&mut package, CONTENT_TYPES)?;
        let mut removals = HashSet::new();
        let mut ids = BTreeSet::new();
        for table in &self.moved {
            let canonical = opc::normalize(&table.original_part);
            let relation = package
                .rels(path)?
                .list
                .into_iter()
                .find(|rel| {
                    !rel.external
                        && rel.kind() == "table"
                        && opc::normalize(&rel.target) == canonical
                })
                .ok_or(Error::Edit("The moved table relationship is unavailable."))?;
            ids.insert(relation.id);
            removals.insert(canonical.clone());
            content_types.children.retain(|node| !matches!(node, Node::El(entry) if entry.is(Local("Override")) && entry.attr("PartName").is_some_and(|name| opc::normalize(name)==canonical)));
        }
        if let Some(list) = worksheet.child_mut(Local("tableParts")) {
            list.children.retain(|node| !matches!(node,Node::El(element) if element.is(Local("tablePart")) && element.attrs.iter().any(|(attr,id)| attr.ends_with(":id") && ids.contains(id))));
            let count = list.children(Local("tablePart")).count();
            if count == 0 {
                worksheet
                    .children
                    .retain(|node| !matches!(node,Node::El(el) if el.is(Local("tableParts"))));
            } else {
                list.set_attr("count", count);
            }
        }
        relationships.children.retain(|node| !matches!(node,Node::El(el) if el.is(Local("Relationship")) && el.attr("Id").is_some_and(|id| ids.contains(id))));
        let replacements = BTreeMap::from([
            (opc::normalize(path), opc::encode_xml(&worksheet)),
            (opc::normalize(&rel_path), opc::encode_xml(&relationships)),
            (
                opc::normalize(CONTENT_TYPES),
                opc::encode_xml(&content_types),
            ),
        ]);
        Ok(opc::rewrite_parts_with_changes(
            bytes,
            &PACKAGE_LIMITS,
            replacements,
            BTreeMap::new(),
            removals,
        )?)
    }

    fn add_parts(
        &self,
        bytes: &[u8],
        sheet: usize,
        formulas: &BTreeMap<usize, String>,
    ) -> Result<Vec<u8>, Error> {
        let workbook = crate::Workbook::open(bytes)?;
        let parts = crate::editing::Parts::open(&workbook)?;
        let path = worksheet_path(&parts, sheet)?;
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let (mut worksheet, _) = trees(&mut package, path)?;
        let namespace = namespace(&worksheet)
            .ok_or(Error::Edit(
                "The destination worksheet namespace is unavailable.",
            ))?
            .to_owned();
        let relationship_base = if namespace == STRICT {
            STRICT_RELS
        } else {
            TRANSITIONAL_RELS
        };
        let rel_path = opc::rels_path(path);
        let mut relationships = if package.has(&rel_path) {
            read_xml(&mut package, &rel_path)?
        } else {
            El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS)
        };
        let mut content_types = read_xml(&mut package, CONTENT_TYPES)?;
        let mut replacements = BTreeMap::new();
        let mut additions = BTreeMap::new();
        let mut style_copies = self
            .style_source
            .as_ref()
            .map(|source| styles::StyleCopies::open(source, &mut package, &parts, &namespace))
            .transpose()?;
        let max_table = workbook_max_table_id(&mut package, &parts)?;
        let dir = opc::dir_of(&parts.main);
        for (index, part) in self.moved.iter().enumerate() {
            if self::namespace(&part.root) != Some(namespace.as_str())
                || !matches!(namespace.as_str(), STRICT | TRANSITIONAL)
            {
                return Err(Error::Edit(
                    "The two workbooks use different Excel XML formats.",
                ));
            }
            let mut table = part.root.clone();
            let id = max_table
                .checked_add(index as u32 + 1)
                .ok_or(Error::TooLarge)?;
            table.set_attr("id", id);
            table.set_attr("name", &part.new_name);
            table.set_attr("displayName", &part.new_name);
            if let Some(styles) = &mut style_copies {
                styles.apply(&mut table)?;
            }
            self.translate_table_ranges(&mut table)?;
            replace_table_formulas(&mut table, &part.formulas, formulas)?;
            let target = (1..)
                .map(|n| {
                    let suffix = format!("tables/skaf-table{n}.xml");
                    if dir.is_empty() {
                        suffix
                    } else {
                        format!("{dir}/{suffix}")
                    }
                })
                .find(|candidate| !package.has(candidate) && !additions.contains_key(candidate))
                .ok_or(Error::TooLarge)?;
            let rid = (1..)
                .map(|n| format!("rIdSkafTable{n}"))
                .find(|id| {
                    !relationships
                        .children(Local("Relationship"))
                        .any(|entry| entry.attr("Id") == Some(id))
                })
                .ok_or(Error::TooLarge)?;
            relationships.push(
                El::new(qualified(&relationships, "Relationship"))
                    .with_attr("Id", &rid)
                    .with_attr("Type", format!("{relationship_base}/table"))
                    .with_attr("Target", opc::relative(path, &target)),
            );
            content_types.push(
                El::new(qualified(&content_types, "Override"))
                    .with_attr("PartName", format!("/{target}"))
                    .with_attr("ContentType", TABLE_CONTENT),
            );
            attach_table(&mut worksheet, relationship_base, &rid)?;
            additions.insert(target, opc::encode_xml(&table));
        }
        self.copy_filter_row_visibility(&mut worksheet)?;
        if let Some(styles) = style_copies {
            styles.write(
                &mut package,
                &parts,
                relationship_base,
                &mut content_types,
                &mut replacements,
                &mut additions,
            )?;
        }
        replacements.insert(opc::normalize(path), opc::encode_xml(&worksheet));
        replacements.insert(
            opc::normalize(CONTENT_TYPES),
            opc::encode_xml(&content_types),
        );
        if package.has(&rel_path) {
            replacements.insert(opc::normalize(&rel_path), opc::encode_xml(&relationships));
        } else {
            additions.insert(rel_path, opc::encode_xml(&relationships));
        }
        Ok(opc::rewrite_parts_with_additions(
            bytes,
            &PACKAGE_LIMITS,
            replacements,
            additions,
        )?)
    }

    fn translate_table_ranges(&self, element: &mut El) -> Result<(), Error> {
        if matches!(
            element.local(),
            "table" | "autoFilter" | "sortState" | "sortCondition"
        ) && let Some(reference) = element.attr("ref")
        {
            let (start, end) = reference.split_once(':').unwrap_or((reference, reference));
            let from = grid::cell_ref(start)?;
            let to = grid::cell_ref(end)?;
            if !self.source.contains(from.0, from.1) || !self.source.contains(to.0, to.1) {
                return Err(Error::Edit(
                    "A table address falls outside the selected cells.",
                ));
            }
            let place = |point: Coord| {
                grid::reference((
                    self.target.first_row + point.0 - self.source.first_row,
                    self.target.first_col + point.1 - self.source.first_col,
                ))
            };
            let new_start = place(from);
            let new_end = place(to);
            element.set_attr(
                "ref",
                if from == to {
                    new_start
                } else {
                    format!("{new_start}:{new_end}")
                },
            );
        }
        for child in element.elements_mut() {
            self.translate_table_ranges(child)?;
        }
        Ok(())
    }

    fn copy_filter_row_visibility(&self, worksheet: &mut El) -> Result<(), Error> {
        if self.hidden_rows.is_empty() {
            return Ok(());
        }
        let data = worksheet
            .child_mut(Local("sheetData"))
            .ok_or(Error::Edit("The destination worksheet has no data."))?;
        let mut desired = self
            .hidden_rows
            .iter()
            .map(|row| self.target.first_row + row - self.source.first_row)
            .peekable();
        let tag = qualified(data, "row");
        let mut next = 0;
        let mut rows = Vec::with_capacity(data.children.len());
        for mut node in std::mem::take(&mut data.children) {
            if let Node::El(row) = &mut node
                && row.is(Local("row"))
            {
                let index = grid::row_number(row, &mut next)?;
                while let Some(missing) = desired.next_if(|want| *want < index) {
                    rows.push(Node::El(
                        El::new(&tag)
                            .with_attr("r", missing + 1)
                            .with_attr("hidden", 1),
                    ));
                }
                if desired.next_if(|want| *want == index).is_some() {
                    row.set_attr("hidden", 1);
                }
            }
            rows.push(node);
        }
        rows.extend(
            desired
                .map(|row| Node::El(El::new(&tag).with_attr("r", row + 1).with_attr("hidden", 1))),
        );
        data.children = rows;
        Ok(())
    }
}

fn contains(outer: CellMerge, inner: CellMerge) -> bool {
    outer.contains(inner.first_row, inner.first_col)
        && outer.contains(inner.last_row, inner.last_col)
}

fn allocate_name(names: &mut BTreeSet<String>, original: &str) -> Result<String, Error> {
    if names.insert(fold_name(original)) {
        return Ok(original.to_owned());
    }
    for i in 2..=u32::MAX {
        let suffix = format!("_{i}");
        let prefix: String = original.chars().take(255 - suffix.len()).collect();
        let candidate = format!("{prefix}{suffix}");
        if names.insert(fold_name(&candidate)) {
            return Ok(candidate);
        }
    }
    Err(Error::TooLarge)
}

fn structured_range(
    table: &SheetTable,
    reference: Option<&StructRef>,
    position: Coord,
) -> Result<CellMerge, Error> {
    let invalid = || Error::Edit("A moved formula refers to an invalid table section or column.");
    let specifiers = reference.map_or(&[][..], |r| r.specifiers.as_slice());
    let range = table.range;
    let data_start = range.first_row + u32::from(table.has_header);
    let data_end = range.last_row.saturating_sub(u32::from(table.has_totals));
    let (first_row, last_row) = if specifiers.contains(&StructItem::All) {
        (range.first_row, range.last_row)
    } else if specifiers.contains(&StructItem::ThisRow) {
        if !(range.first_row..=range.last_row).contains(&position.0) {
            return Err(invalid());
        }
        (position.0, position.0)
    } else if specifiers.is_empty() || specifiers == [StructItem::Data] {
        if data_start > data_end {
            return Err(invalid());
        }
        (data_start, data_end)
    } else {
        let mut first = u32::MAX;
        let mut last = 0;
        for item in specifiers {
            let (start, end) = match item {
                StructItem::Headers if table.has_header => (range.first_row, range.first_row),
                StructItem::Totals if table.has_totals => (range.last_row, range.last_row),
                StructItem::Data if data_start <= data_end => (data_start, data_end),
                _ => return Err(invalid()),
            };
            first = first.min(start);
            last = last.max(end);
        }
        (first, last)
    };
    let column = |name: &str| {
        table
            .column_names
            .iter()
            .position(|column| same_name(column, name))
            .map(|position| range.first_col + position as u32)
            .ok_or_else(invalid)
    };
    let (first_col, last_col) = if let Some(start) = reference.and_then(|r| r.col_start.as_deref())
    {
        let first = column(start)?;
        let last = reference
            .and_then(|r| r.col_end.as_deref())
            .map(column)
            .transpose()?
            .unwrap_or(first);
        (first.min(last), first.max(last))
    } else {
        (range.first_col, range.last_col)
    };
    Ok(CellMerge {
        first_row,
        first_col,
        last_row,
        last_col,
    })
}

fn read_xml(package: &mut LazyPackage<'_>, path: &str) -> Result<El, Error> {
    let bytes = package
        .read(path)?
        .ok_or(Error::Edit("A moved table package part is missing."))?;
    xml_tree::parse(&bytes)
        .map_err(|_| Error::Edit("A moved table package part contains invalid XML."))
}

fn worksheet_path(parts: &crate::editing::Parts, sheet: usize) -> Result<&str, Error> {
    parts
        .sheets
        .get(sheet)
        .and_then(Option::as_deref)
        .ok_or(Error::SheetIndex(sheet))
}

pub(in crate::editing::session) fn namespace(element: &El) -> Option<&str> {
    let prefix = element.prefix();
    if prefix.is_empty() {
        element.attr("xmlns")
    } else {
        element.attr(&format!("xmlns:{prefix}"))
    }
}

pub(in crate::editing::session) fn workbook_max_table_id(
    package: &mut LazyPackage<'_>,
    parts: &crate::editing::Parts,
) -> Result<u32, Error> {
    let mut max_id = 0;
    for sheet in parts.sheets.iter().flatten() {
        for relation in package
            .rels(sheet)?
            .list
            .into_iter()
            .filter(|link| !link.external && link.kind() == "table")
        {
            let table = read_xml(package, &relation.target)?;
            let id = table
                .attr("id")
                .and_then(|id| id.parse::<u32>().ok())
                .ok_or(Error::Edit("An existing table has an invalid identifier."))?;
            max_id = max_id.max(id);
        }
    }
    Ok(max_id)
}

pub(in crate::editing::session) fn attach_table(
    worksheet: &mut El,
    namespace: &str,
    id: &str,
) -> Result<(), Error> {
    if worksheet.child(Local("tableParts")).is_none() {
        let index = worksheet
            .children
            .iter()
            .position(|node| matches!(node,Node::El(el) if el.is(Local("extLst"))))
            .unwrap_or(worksheet.children.len());
        worksheet
            .children
            .insert(index, Node::El(El::new(qualified(worksheet, "tableParts"))));
    }
    let list = worksheet
        .child_mut(Local("tableParts"))
        .ok_or(Error::Edit("The worksheet table list is missing."))?;
    list.push(
        El::new(qualified(list, "tablePart"))
            .with_attr("xmlns:skafR", namespace)
            .with_attr("skafR:id", id),
    );
    let count = list.children(Local("tablePart")).count();
    list.set_attr("count", count);
    Ok(())
}

fn replace_table_formulas(
    table: &mut El,
    slots: &[usize],
    formulas: &BTreeMap<usize, String>,
) -> Result<(), Error> {
    let Some(columns) = table.child_mut(Local("tableColumns")) else {
        return Err(Error::Edit("The moved table column list is missing."));
    };
    let mut remaining = slots.iter();
    for column in columns
        .elements_mut()
        .filter(|el| el.is(Local("tableColumn")))
    {
        for tag in ["calculatedColumnFormula", "totalsRowFormula"] {
            if let Some(formula) = column.child_mut(Local(tag)) {
                let source = remaining
                    .next()
                    .and_then(|slot| formulas.get(slot))
                    .ok_or(Error::Edit("The moved table formula is unavailable."))?;
                formula.children = vec![Node::Text(formula_file::to_file(source).into_owned())];
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_workbook;

    const SHEET: &str = "xl/worksheets/sheet1.xml";
    const TABLE: &str = "xl/tables/table1.xml";

    fn workbook_with_table(id: u32, dependent: bool) -> Result<Vec<u8>, Error> {
        let source = new_workbook()?;
        let dependency = if dependent {
            "<c r=\"D1\"><f>SUM(Items[Twice])</f><v>14</v></c>"
        } else {
            ""
        };
        let sheet = format!(
            r#"<worksheet xmlns="{TRANSITIONAL}" xmlns:r="{TRANSITIONAL_RELS}"><sheetData>
          <row r="1"><c r="A1" t="inlineStr"><is><t>Amount</t></is></c><c r="B1" t="inlineStr"><is><t>Twice</t></is></c>{dependency}</row>
          <row r="2"><c r="A2"><v>3</v></c><c r="B2"><f>[@Amount]*2</f><v>6</v></c></row>
          <row r="3" hidden="1"><c r="A3"><v>4</v></c><c r="B3"><f>[@Amount]*2</f><v>8</v></c></row>
          <row r="4"><c r="A4" t="inlineStr"><is><t>Total</t></is></c><c r="B4"><f>SUBTOTAL(109,Items[Twice])</f><v>6</v></c></row>
          </sheetData><tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#
        );
        let table = format!(
            r#"<table xmlns="{TRANSITIONAL}" id="{id}" name="Items" displayName="Items" ref="A1:B4" totalsRowCount="1">
          <autoFilter ref="A1:B3"><filterColumn colId="0"><filters><filter val="3"/></filters></filterColumn></autoFilter>
          <tableColumns count="2"><tableColumn id="1" name="Amount" totalsRowLabel="Total"/><tableColumn id="2" name="Twice" totalsRowFunction="custom">
          <calculatedColumnFormula>[@Amount]*2</calculatedColumnFormula><totalsRowFormula>SUBTOTAL(109,Items[Twice])</totalsRowFormula></tableColumn></tableColumns>
          <tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#
        );
        let mut package = LazyPackage::open(&source, &PACKAGE_LIMITS)?;
        let mut types = read_xml(&mut package, CONTENT_TYPES)?;
        types.push(
            El::new("Override")
                .with_attr("PartName", format!("/{TABLE}"))
                .with_attr("ContentType", TABLE_CONTENT),
        );
        let mut relationships = opc::RelsOut::default();
        relationships.add("table", "../tables/table1.xml", false);
        Ok(opc::rewrite_parts_with_additions(
            &source,
            &PACKAGE_LIMITS,
            BTreeMap::from([
                (SHEET.into(), sheet.into_bytes()),
                (opc::normalize(CONTENT_TYPES), opc::encode_xml(&types)),
            ]),
            BTreeMap::from([
                (opc::rels_path(SHEET), relationships.to_xml()),
                (TABLE.into(), table.into_bytes()),
            ]),
        )?)
    }

    #[test]
    fn complete_table_cut_preserves_filters_totals_and_structured_dependents() -> Result<(), Error>
    {
        let original = workbook_with_table(1, true)?;
        let target_original = workbook_with_table(9, false)?;
        let mut source = WorkbookSession::open(original.clone().into())?;
        let mut target = WorkbookSession::open(target_original.clone().into())?;
        let area = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 3,
            last_col: 1,
        };
        let source_path = std::env::temp_dir().join("table-cut-source.xlsx");
        let target_path = std::env::temp_dir().join("table-cut-target.xlsx");
        source.move_cells_to_workbook(
            0,
            area,
            Some(&source_path),
            &mut target,
            0,
            (5, 3),
            Some(&target_path),
        )?;
        let outgoing = source.save_bytes()?;
        let incoming = target.save_bytes()?;
        let source = WorkbookSession::open(outgoing.clone().into())?;
        let target = WorkbookSession::open(incoming.clone().into())?;
        assert_eq!(source.sheet_tables(0).count(), 0);
        assert_eq!(source.cell(0, 0, 3)?.value.unwrap().text, "14");
        assert!(source.cell(0, 0, 3)?.formula.unwrap().contains("[1]Sheet1"));
        assert!(source.grid_cell(0, 1, 0)?.is_none());
        let moved = target
            .sheet_tables(0)
            .find(|(_, table)| table.name == "Items_2")
            .unwrap()
            .1;
        assert_eq!(
            moved.range,
            (CellMerge {
                first_row: 5,
                first_col: 3,
                last_row: 8,
                last_col: 4
            })
        );
        assert!(moved.has_totals);
        assert_eq!(target.cell(0, 6, 4)?.value.unwrap().text, "6");
        assert_eq!(target.cell(0, 7, 4)?.value.unwrap().text, "8");
        assert_eq!(target.cell(0, 8, 4)?.value.unwrap().text, "6");
        assert!(
            target
                .cell(0, 8, 4)?
                .formula
                .unwrap()
                .contains("Items_2[Twice]")
        );
        assert_eq!(
            target.auto_filter(0, 5, 3).unwrap().selected.unwrap(),
            ["3"]
        );
        assert!(target.sheet_layout(0).unwrap().hidden_rows.contains(&7));
        let mut package = LazyPackage::open(&incoming, &PACKAGE_LIMITS)?;
        let table = read_xml(&mut package, &moved.part)?;
        assert_eq!(table.attr("id"), Some("10"));
        assert_eq!(
            table
                .find_all(Local("totalsRowFormula"))
                .next()
                .unwrap()
                .deep_text(),
            "SUBTOTAL(109,Items_2[Twice])"
        );
        assert_eq!(
            WorkbookSession::open(original.clone().into())?
                .sheet_tables(0)
                .count(),
            1
        );
        if let Some(folder) = std::env::var_os("SKAF_SHEETS_TABLE_CUT_CAPTURE") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            for (name, bytes) in [
                ("source-original.xlsx", &original),
                ("destination-original.xlsx", &target_original),
                ("source.xlsx", &outgoing),
                ("destination.xlsx", &incoming),
            ] {
                std::fs::write(folder.join(name), bytes).unwrap();
            }
        }
        Ok(())
    }

    #[test]
    fn partial_cross_workbook_table_cut_keeps_both_workbooks_unchanged() -> Result<(), Error> {
        let source_bytes = workbook_with_table(1, false)?;
        let target_bytes = new_workbook()?;
        let mut source = WorkbookSession::open(source_bytes.clone().into())?;
        let mut target = WorkbookSession::open(target_bytes.clone().into())?;
        let partial = CellMerge {
            first_row: 1,
            first_col: 0,
            last_row: 2,
            last_col: 1,
        };
        assert!(
            source
                .move_cells_to_workbook(0, partial, None, &mut target, 0, (3, 0), None)
                .is_err()
        );
        assert_eq!(source.save_bytes()?, source_bytes);
        assert_eq!(target.save_bytes()?, target_bytes);
        Ok(())
    }

    fn with_custom_style(bytes: &[u8], indexed: u32, num_fmt: &str) -> Result<Vec<u8>, Error> {
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let mut table = read_xml(&mut package, TABLE)?;
        table.set_attr("headerRowDxfId", 0);
        table
            .child_mut(Local("tableStyleInfo"))
            .unwrap()
            .set_attr("name", "Quarterly");
        let filter = table
            .child_mut(Local("autoFilter"))
            .unwrap()
            .child_mut(Local("filterColumn"))
            .unwrap();
        filter.children = vec![Node::El(
            El::new("colorFilter")
                .with_attr("dxfId", 0)
                .with_attr("cellColor", 1),
        )];
        let mut stylesheet = crate::editing::style_writer::starter_styles(TRANSITIONAL);
        stylesheet.push(
            El::new("dxfs").with_attr("count", 1).with_child(
                El::new("dxf")
                    .with_child(
                        El::new("numFmt")
                            .with_attr("numFmtId", 164)
                            .with_attr("formatCode", num_fmt),
                    )
                    .with_child(
                        El::new("fill").with_child(
                            El::new("patternFill")
                                .with_attr("patternType", "solid")
                                .with_child(El::new("fgColor").with_attr("indexed", indexed)),
                        ),
                    ),
            ),
        );
        stylesheet.push(
            El::new("tableStyles")
                .with_attr("count", 1)
                .with_attr("defaultTableStyle", "Quarterly")
                .with_child(
                    El::new("tableStyle")
                        .with_attr("name", "Quarterly")
                        .with_attr("pivot", 0)
                        .with_attr("table", 1)
                        .with_attr("count", 1)
                        .with_child(
                            El::new("tableStyleElement")
                                .with_attr("type", "headerRow")
                                .with_attr("dxfId", 0),
                        ),
                ),
        );
        let rels_path = opc::rels_path("xl/workbook.xml");
        let mut rels = read_xml(&mut package, &rels_path)?;
        rels.push(
            El::new("Relationship")
                .with_attr("Id", "tableTestStyles")
                .with_attr("Type", format!("{TRANSITIONAL_RELS}/styles"))
                .with_attr("Target", "styles.xml"),
        );
        let mut types = read_xml(&mut package, CONTENT_TYPES)?;
        types.push(
            El::new("Override")
                .with_attr("PartName", "/xl/styles.xml")
                .with_attr("ContentType", crate::editing::style_writer::STYLES_TYPE),
        );
        Ok(opc::rewrite_parts_with_additions(
            bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([
                (opc::normalize(&rels_path), opc::encode_xml(&rels)),
                (opc::normalize(CONTENT_TYPES), opc::encode_xml(&types)),
                (TABLE.into(), opc::encode_xml(&table)),
            ]),
            BTreeMap::from([("xl/styles.xml".into(), opc::encode_xml(&stylesheet))]),
        )?)
    }

    #[test]
    fn table_cut_reindexes_filter_and_table_differential_styles_and_renames_custom_styles()
    -> Result<(), Error> {
        let source_bytes = with_custom_style(&workbook_with_table(1, false)?, 12, "0.0000")?;
        let target_bytes = with_custom_style(&workbook_with_table(9, false)?, 10, "0.0")?;
        let mut source = WorkbookSession::open(source_bytes.clone().into())?;
        let mut target = WorkbookSession::open(target_bytes.clone().into())?;
        let area = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 3,
            last_col: 1,
        };
        source.move_cells_to_workbook(0, area, None, &mut target, 0, (5, 3), None)?;
        let dest = target.save_bytes()?;
        let reopened = WorkbookSession::open(dest.clone().into())?;
        let moved = reopened
            .sheet_tables(0)
            .find(|(_, table)| table.name == "Items_2")
            .unwrap()
            .1;
        let mut package = LazyPackage::open(&dest, &PACKAGE_LIMITS)?;
        let table = read_xml(&mut package, &moved.part)?;
        assert_eq!(table.attr("headerRowDxfId"), Some("1"));
        assert_eq!(
            table
                .find_all(Local("colorFilter"))
                .next()
                .unwrap()
                .attr("dxfId"),
            Some("1")
        );
        assert_eq!(
            table.child(Local("tableStyleInfo")).unwrap().attr("name"),
            Some("Quarterly_2")
        );
        let styles = read_xml(&mut package, "xl/styles.xml")?;
        let groups = styles.child(Local("tableStyles")).unwrap();
        assert_eq!(groups.attr("defaultTableStyle"), Some("Quarterly"));
        let table_styles: Vec<_> = groups.children(Local("tableStyle")).collect();
        assert_eq!(table_styles[0].attr("name"), Some("Quarterly"));
        assert_eq!(
            table_styles[0]
                .find_all(Local("tableStyleElement"))
                .next()
                .unwrap()
                .attr("dxfId"),
            Some("0")
        );
        assert_eq!(table_styles[1].attr("name"), Some("Quarterly_2"));
        assert_eq!(
            table_styles[1]
                .find_all(Local("tableStyleElement"))
                .next()
                .unwrap()
                .attr("dxfId"),
            Some("1")
        );
        let dxfs: Vec<_> = styles
            .child(Local("dxfs"))
            .unwrap()
            .children(Local("dxf"))
            .collect();
        assert_eq!(
            dxfs[0]
                .find_all(Local("fgColor"))
                .next()
                .unwrap()
                .attr("indexed"),
            Some("10")
        );
        assert_eq!(
            dxfs[1]
                .find_all(Local("fgColor"))
                .next()
                .unwrap()
                .attr("rgb"),
            Some("FF0000FF")
        );
        assert_eq!(
            dxfs[1]
                .find_all(Local("numFmt"))
                .next()
                .unwrap()
                .attr("numFmtId"),
            Some("165")
        );
        if let Some(folder) = std::env::var_os("SKAF_SHEETS_TABLE_CUT_CAPTURE") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("styled-destination.xlsx"), &dest).unwrap();
            std::fs::write(
                folder.join("styled-destination-original.xlsx"),
                &target_bytes,
            )
            .unwrap();
        }
        Ok(())
    }
}
