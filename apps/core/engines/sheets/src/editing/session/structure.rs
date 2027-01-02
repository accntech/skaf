use std::collections::{BTreeMap, HashSet};

use gridcraft_engine::{
    core::CellError,
    formula::{Expr, adjust, parse, print, same_name},
};
use xml_tree::{El, Local, Node};

use super::{Arc, Error, WorkbookSession, pictures::rewrite_camera_links};
use crate::editing::{
    PACKAGE_LIMITS, mark_for_recalculation, qualified, sheet_names, show_visible_sheet, trees,
};

mod copy_parts;
mod new_book;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetVisibility {
    Visible,
    Hidden,
    VeryHidden,
}

impl WorkbookSession {
    pub fn sheet_visibility(&self, position: usize) -> Option<SheetVisibility> {
        self.sheet_names().get(position)?;
        let sheet = self.sheet_at(position);
        Some(
            self.changes
                .visibility
                .get(&sheet)
                .copied()
                .or_else(|| self.model.parts.visibility.get(sheet).copied())
                .unwrap_or(SheetVisibility::Visible),
        )
    }

    pub fn can_hide_sheet(&self, position: usize) -> bool {
        self.can_edit_sheet_structure()
            && self.sheet_visibility(position) == Some(SheetVisibility::Visible)
            && self.another_sheet_is_visible(position)
    }

    pub fn can_delete_sheet(&self, position: usize) -> bool {
        self.can_edit_sheet_structure()
            && self.sheet_visibility(position).is_some()
            && self.another_sheet_is_visible(position)
    }

    pub fn can_copy_sheet(&self, position: usize) -> bool {
        self.can_edit_sheet_structure()
            && self.sheet_names().get(position).is_some()
            && self.has_cell_grid(position)
    }

    fn another_sheet_is_visible(&self, position: usize) -> bool {
        (0..self.sheet_names().len()).any(|index| {
            index != position && self.sheet_visibility(index) == Some(SheetVisibility::Visible)
        })
    }

    pub fn set_sheet_visibility(
        &mut self,
        position: usize,
        visibility: SheetVisibility,
    ) -> Result<bool, Error> {
        let current = self
            .sheet_visibility(position)
            .ok_or(Error::SheetIndex(position))?;
        if current == visibility {
            return Ok(false);
        }
        self.check_structure_lock()?;
        if visibility != SheetVisibility::Visible && !self.another_sheet_is_visible(position) {
            return Err(Error::Edit("Keep at least one worksheet visible."));
        }
        let sheet = self.sheet_at(position);
        let original = self
            .model
            .parts
            .visibility
            .get(sheet)
            .copied()
            .unwrap_or(SheetVisibility::Visible);
        let states = &mut Arc::make_mut(&mut self.changes).visibility;
        if visibility == original {
            states.remove(&sheet);
        } else {
            states.insert(sheet, visibility);
        }
        Ok(true)
    }

    pub fn delete_sheet(&mut self, position: usize) -> Result<bool, Error> {
        self.check_structure_lock()?;
        if self.sheet_names().get(position).is_none() {
            return Err(Error::SheetIndex(position));
        }
        if !self.can_delete_sheet(position) {
            return Err(Error::Edit("Keep at least one worksheet visible."));
        }
        let bytes = self.save_bytes()?;
        let parts = StructurePackage::open(&bytes, &self.model.parts.main)?;
        self.install_structural_bytes(parts.delete(
            position,
            self.sheet_names(),
            self.extension() == "xlsm",
        )?)?;
        Ok(true)
    }

    pub fn copy_sheet(&mut self, position: usize, to: usize) -> Result<usize, Error> {
        self.check_structure_lock()?;
        let names = self.sheet_names();
        let original = names.get(position).ok_or(Error::SheetIndex(position))?;
        if to > names.len() {
            return Err(Error::SheetIndex(to));
        }
        if !self.can_copy_sheet(position) {
            return Err(Error::Edit("This sheet has no worksheet grid to copy."));
        }
        let name = (2..)
            .map(|index| {
                let suffix = format!(" ({index})");
                let prefix: String = original
                    .chars()
                    .take(31usize.saturating_sub(suffix.len()))
                    .collect();
                format!("{prefix}{suffix}")
            })
            .find(|name| !names.iter().any(|other| same_name(other, name)))
            .ok_or(Error::TooLarge)?;
        let bytes = self.save_bytes()?;
        let parts = StructurePackage::open(&bytes, &self.model.parts.main)?;
        self.install_structural_bytes(parts.copy(
            position,
            to,
            original,
            &name,
            self.extension() == "xlsm",
        )?)?;
        Ok(to)
    }

    fn check_structure_lock(&self) -> Result<(), Error> {
        if self.can_edit_sheet_structure() {
            Ok(())
        } else {
            Err(Error::Edit("The workbook structure is protected."))
        }
    }

    pub(super) fn install_structural_bytes(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        let mut next = Self::open(bytes.into())?;
        next.base = super::WorkbookBase::Rebased;
        *self = next;
        Ok(())
    }
}

struct StructurePackage<'a> {
    bytes: &'a [u8],
    main: &'a str,
    package: opc::LazyPackage<'a>,
    workbook: El,
    canonical: El,
    rels_path: String,
    relations: El,
    content_types: Option<El>,
}

impl<'a> StructurePackage<'a> {
    fn open(bytes: &'a [u8], main: &'a str) -> Result<Self, Error> {
        let mut package = opc::LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let (workbook, canonical) = trees(&mut package, main)?;
        let rels_path = opc::rels_path(main);
        let (relations, _) = trees(&mut package, &rels_path)?;
        let content_types = if package.canonical("[Content_Types].xml").is_some() {
            Some(trees(&mut package, "[Content_Types].xml")?.0)
        } else {
            None
        };
        Ok(Self {
            bytes,
            main,
            package,
            workbook,
            canonical,
            rels_path,
            relations,
            content_types,
        })
    }

    fn sheet_part(&mut self, position: usize) -> Result<(String, opc::Rel), Error> {
        let id = self
            .canonical
            .child("x:sheets")
            .and_then(|sheets| sheets.children("x:sheet").nth(position))
            .and_then(|sheet| sheet.attr("r:id"))
            .ok_or(Error::SheetIndex(position))?;
        let rels = self.package.rels(self.main)?;
        let relation = rels
            .by_id(id)
            .filter(|rel| !rel.external)
            .ok_or(Error::Edit("The worksheet relationship is missing."))?
            .clone();
        let part = crate::editing::part_name(&self.package, &relation.target)
            .ok_or(Error::Edit("The worksheet part is missing."))?;
        Ok((part, relation))
    }

    fn sheets(&mut self) -> Result<&mut El, Error> {
        self.workbook
            .elements_mut()
            .find(|el| el.is(Local("sheets")))
            .ok_or(Error::Edit("Workbook sheets list is missing."))
    }

    fn delete(mut self, position: usize, names: &[String], macros: bool) -> Result<Vec<u8>, Error> {
        let (part, rel) = self.sheet_part(position)?;
        self.ensure_removable(position, &part, &names[position], macros)?;
        let ids = sheet_nodes(self.sheets()?);
        let node = *ids.get(position).ok_or(Error::SheetIndex(position))?;
        self.sheets()?.children.remove(node);
        self.relations.children.retain(|node| {
            !matches!(node, Node::El(el) if el.is(Local("Relationship")) && el.attr("Id") == Some(&rel.id))
        });
        let count = names.len();
        let removed = |index| (index != position).then_some(index - usize::from(index > position));
        self.remap_indexes(removed, position.min(count - 2));

        let mut removals = self.collect_removed_parts(&part)?;
        let dropped_chain = self.detach_calc_chain()?;
        removals.extend(dropped_chain);

        remove_references(&mut self.workbook, &names[position], names)?;
        let mut replacements = BTreeMap::new();
        let types = self
            .package
            .read_limited("[Content_Types].xml", 2 << 20)?
            .map(|bytes| opc::ContentTypes::parse(&bytes));
        let sheet_parts: HashSet<_> = self
            .package
            .rels(self.main)?
            .list
            .into_iter()
            .filter(|rel| {
                !rel.external && matches!(rel.kind(), "worksheet" | "chartsheet" | "dialogsheet")
            })
            .map(|rel| opc::normalize(&rel.target))
            .collect();
        let parts: Vec<_> = self
            .package
            .names()
            .into_iter()
            .filter(|name| !removals.contains(&opc::normalize(name)))
            .filter(|name| {
                sheet_parts.contains(&opc::normalize(name))
                    || types
                        .as_ref()
                        .and_then(|types| types.of(name))
                        .is_some_and(|mime| {
                            mime.ends_with(".chart+xml")
                                || mime.ends_with(".table+xml")
                                || mime == "application/vnd.openxmlformats-officedocument.drawing+xml"
                        })
            })
            .map(str::to_owned)
            .collect();
        for part in parts {
            let (mut tree, _) = trees(&mut self.package, &part)?;
            let name = &names[position];
            let changed = if tree.is(Local("wsDr")) {
                rewrite_camera_links(&mut tree, "", &mut |reference| {
                    sheet_names::rewrite_reference(reference, &[(name, name)])
                        .map(|_| "#REF!".to_owned())
                })
            } else {
                remove_references(&mut tree, name, names)?
            };
            if changed {
                replacements.insert(opc::normalize(&part), opc::encode_xml(&tree));
            }
        }
        if let Some(content_types) = &mut self.content_types {
            content_types.children.retain(|child| !matches!(child,
                Node::El(el) if el.is(Local("Override"))
                    && el.attr("PartName").is_some_and(|part| removals.contains(&opc::normalize(part)))));
        }
        self.finish(replacements, BTreeMap::new(), removals)
    }

    fn ensure_removable(
        &mut self,
        position: usize,
        part: &str,
        name: &str,
        macros: bool,
    ) -> Result<(), Error> {
        if macros {
            let (sheet, _) = trees(&mut self.package, part)?;
            if sheet
                .child(Local("sheetPr"))
                .and_then(|p| p.attr("codeName"))
                .is_some()
            {
                return Err(Error::Edit(
                    "This worksheet has a VBA code module that cannot yet be deleted safely.",
                ));
            }
        }
        let rels = self.package.rels(self.main)?;
        let pivot_caches = rels
            .list
            .into_iter()
            .filter(|rel| !rel.external && rel.kind() == "pivotCacheDefinition")
            .collect::<Vec<_>>();
        if pivot_caches.is_empty() {
            return Ok(());
        }

        let mut sources = Vec::new();
        if let Some(defined) = self.workbook.child(Local("definedNames")) {
            sources.extend(
                defined
                    .elements()
                    .filter(|range| {
                        sheet_index(range, "localSheetId") == Some(position)
                            || sheet_names::rewrite_reference(&range.text(), &[(name, name)])
                                .is_some()
                    })
                    .filter_map(|el| el.attr("name").map(str::to_owned)),
            );
        }
        for rel in self
            .package
            .rels(part)?
            .list
            .into_iter()
            .filter(|rel| !rel.external && rel.kind() == "table")
        {
            let (table, _) = trees(&mut self.package, &rel.target)?;
            sources.extend(
                [table.attr("name"), table.attr("displayName")]
                    .into_iter()
                    .flatten()
                    .map(str::to_owned),
            );
        }
        for rel in pivot_caches {
            let (cache, _) = trees(&mut self.package, &rel.target)?;
            if pivot_uses_worksheet(&cache, name, &sources) {
                return Err(Error::Edit(
                    "This worksheet supplies a pivot table and cannot yet be deleted safely.",
                ));
            }
        }
        Ok(())
    }

    fn copy(
        mut self,
        from: usize,
        to: usize,
        from_name: &str,
        name: &str,
        macros: bool,
    ) -> Result<Vec<u8>, Error> {
        let (source, relation) = self.sheet_part(from)?;
        let (mut copy, _) = trees(&mut self.package, &source)?;
        if let Some(properties) = copy.elements_mut().find(|el| el.is(Local("sheetPr"))) {
            if macros && properties.attr("codeName").is_some() {
                return Err(Error::Edit(
                    "This worksheet has a VBA code module that cannot yet be copied.",
                ));
            }
            properties.remove_attr("codeName");
        }
        sheet_names::rewrite_elements(&mut copy, &[(from_name, name)]);
        if let Some(views) = copy.elements_mut().find(|el| el.is(Local("sheetViews"))) {
            for view in views.elements_mut().filter(|el| el.is(Local("sheetView"))) {
                view.remove_attr("tabSelected");
            }
        }
        let base = source
            .rsplit_once('.')
            .map_or(source.as_str(), |(base, _)| base);
        let part = (1..)
            .map(|index| format!("{base}-copy-{index}.xml"))
            .find(|path| {
                self.package.canonical(path).is_none()
                    && self.package.canonical(&opc::rels_path(path)).is_none()
            })
            .ok_or(Error::TooLarge)?;
        let types = self
            .package
            .read_limited("[Content_Types].xml", 2 << 20)?
            .map(|bytes| opc::ContentTypes::parse(&bytes))
            .unwrap_or_default();
        let copied = copy_parts::clone_parts(
            &mut self.package,
            &types,
            &source,
            &part,
            &[(from_name, name)],
        )?;
        let mut additions = copied.parts;
        additions.insert(part.clone(), opc::encode_xml(&copy));
        let id = (1..)
            .map(|number| format!("rId{number}"))
            .find(|id| {
                !self
                    .relations
                    .elements()
                    .any(|el| el.attr("Id") == Some(id))
            })
            .ok_or(Error::TooLarge)?;
        let entry = El::new(qualified(&self.relations, "Relationship"))
            .with_attr("Id", &id)
            .with_attr("Type", &relation.ty)
            .with_attr("Target", opc::relative(self.main, &part));
        self.relations.children.push(entry.into());
        let sheets = self.sheets()?;
        let ids = sheet_nodes(sheets);
        let sheet_id = sheets
            .elements()
            .filter_map(|sheet| sheet.attr("sheetId")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::TooLarge)?;
        let Node::El(mut duplicate) =
            sheets.children[*ids.get(from).ok_or(Error::SheetIndex(from))?].clone()
        else {
            return Err(Error::SheetIndex(from));
        };
        let Some(key) = duplicate
            .attrs
            .iter()
            .find(|(key, value)| key.ends_with(":id") && value == &relation.id)
            .map(|(key, _)| key.clone())
        else {
            return Err(Error::Edit("The worksheet relationship is missing."));
        };
        duplicate.set_attr(&key, &id);
        duplicate.set_attr("name", name);
        duplicate.set_attr("sheetId", sheet_id);
        duplicate.remove_attr("state");
        let destination = ids.get(to).copied().unwrap_or(sheets.children.len());
        sheets.children.insert(destination, duplicate.into());

        let local_names = self.workbook.child(Local("definedNames")).map(|names| {
            names
                .elements()
                .filter(|el| {
                    el.is(Local("definedName")) && sheet_index(el, "localSheetId") == Some(from)
                })
                .cloned()
                .collect::<Vec<_>>()
        });
        self.remap_indexes(|index| Some(index + usize::from(index >= to)), to);
        if let Some(list) = self
            .workbook
            .elements_mut()
            .find(|el| el.is(Local("definedNames")))
        {
            for mut range in local_names.into_iter().flatten() {
                range.set_attr("localSheetId", to);
                sheet_names::rewrite_elements(&mut range, &[(from_name, name)]);
                list.children.push(range.into());
            }
        }
        let removals: HashSet<_> = self.detach_calc_chain()?.into_iter().collect();
        if let Some(content_types) = &mut self.content_types {
            content_types.children.retain(|child| !matches!(child,
                Node::El(el) if el.is(Local("Override"))
                    && el.attr("PartName").is_some_and(|part| removals.contains(&opc::normalize(part)))));
            for (path, mime) in copied.types.into_iter().chain([(
                part,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"
                    .to_owned(),
            )]) {
                let entry = El::new(qualified(content_types, "Override"))
                    .with_attr("PartName", format!("/{path}"))
                    .with_attr("ContentType", mime);
                content_types.children.push(entry.into());
            }
        }
        self.finish(BTreeMap::new(), additions, removals)
    }

    fn remap_indexes(&mut self, remap: impl Fn(usize) -> Option<usize>, fallback: usize) {
        for section in self.workbook.elements_mut() {
            match section.local() {
                "definedNames" => section.children.retain_mut(|node| {
                    let Node::El(name) = node else { return true };
                    let Some(index) = sheet_index(name, "localSheetId") else {
                        return true;
                    };
                    let Some(next) = remap(index) else {
                        return false;
                    };
                    name.set_attr("localSheetId", next);
                    true
                }),
                "bookViews" => {
                    for view in section
                        .elements_mut()
                        .filter(|el| el.is(Local("workbookView")))
                    {
                        for attr in ["firstSheet", "activeTab"] {
                            let index = sheet_index(view, attr).unwrap_or(0);
                            view.set_attr(attr, remap(index).unwrap_or(fallback));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn detach_calc_chain(&mut self) -> Result<Option<String>, Error> {
        let rels = self.package.rels(self.main)?;
        for rel in rels
            .list
            .into_iter()
            .filter(|rel| rel.kind() == "calcChain" && !rel.external)
        {
            self.relations
                .children
                .retain(|node| !matches!(node, Node::El(el) if el.attr("Id") == Some(&rel.id)));
            if let Some(part) = crate::editing::part_name(&self.package, &rel.target) {
                return Ok(Some(opc::normalize(&part)));
            }
        }
        Ok(None)
    }

    fn collect_removed_parts(&mut self, part: &str) -> Result<HashSet<String>, Error> {
        let root = opc::normalize(part);
        let mut candidates = HashSet::from([root.clone()]);
        let mut follow = vec![root.clone()];
        while let Some(owner) = follow.pop() {
            for rel in self
                .package
                .rels(&owner)?
                .list
                .into_iter()
                .filter(|rel| !rel.external)
            {
                if let Some(part) = crate::editing::part_name(&self.package, &rel.target) {
                    let part = opc::normalize(&part);
                    if part != opc::normalize(self.main) && candidates.insert(part.clone()) {
                        follow.push(part);
                    }
                }
            }
        }

        // Keep assets shared by another document part, such as drawings or media.
        let relation_parts: Vec<_> = self
            .package
            .names()
            .into_iter()
            .filter_map(owner_of_rels)
            .collect();
        let mut retained = HashSet::new();
        for owner in relation_parts
            .into_iter()
            .filter(|owner| !candidates.contains(owner))
        {
            for link in self
                .package
                .rels(&owner)?
                .list
                .into_iter()
                .filter(|link| !link.external)
            {
                if let Some(target) = crate::editing::part_name(&self.package, &link.target) {
                    let target = opc::normalize(&target);
                    if target == root && owner != opc::normalize(self.main) {
                        return Err(Error::Edit(
                            "Another document part links to this worksheet.",
                        ));
                    }
                    if target != root && candidates.contains(&target) {
                        retained.insert(target);
                    }
                }
            }
        }
        let mut follow: Vec<_> = retained.iter().cloned().collect();
        while let Some(owner) = follow.pop() {
            for rel in self
                .package
                .rels(&owner)?
                .list
                .into_iter()
                .filter(|rel| !rel.external)
            {
                if let Some(part) = crate::editing::part_name(&self.package, &rel.target) {
                    let part = opc::normalize(&part);
                    if part != root && candidates.contains(&part) && retained.insert(part.clone()) {
                        follow.push(part);
                    }
                }
            }
        }
        let mut removals = HashSet::new();
        for owner in candidates.difference(&retained) {
            removals.insert(owner.clone());
            if let Some(rels) = self.package.canonical(&opc::rels_path(owner)) {
                removals.insert(opc::normalize(&rels));
            }
        }
        Ok(removals)
    }

    fn finish(
        mut self,
        mut replacements: BTreeMap<String, Vec<u8>>,
        additions: BTreeMap<String, Vec<u8>>,
        removals: HashSet<String>,
    ) -> Result<Vec<u8>, Error> {
        mark_for_recalculation(&mut self.workbook, &self.canonical);
        show_visible_sheet(&mut self.workbook);
        replacements.insert(opc::normalize(self.main), opc::encode_xml(&self.workbook));
        replacements.insert(
            opc::normalize(&self.rels_path),
            opc::encode_xml(&self.relations),
        );
        if let Some(content_types) = &self.content_types {
            replacements.insert(
                opc::normalize("[Content_Types].xml"),
                opc::encode_xml(content_types),
            );
        }
        let output = opc::rewrite_parts_with_changes(
            self.bytes,
            &PACKAGE_LIMITS,
            replacements,
            additions,
            removals,
        )?;
        Ok(output)
    }
}

fn sheet_nodes(sheets: &El) -> Vec<usize> {
    sheets
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, node)| matches!(node, Node::El(el) if el.is(Local("sheet"))).then_some(i))
        .collect()
}

fn sheet_index(element: &El, attr: &str) -> Option<usize> {
    element.attr(attr)?.parse().ok()
}

fn owner_of_rels(path: &str) -> Option<String> {
    let path = opc::normalize(path);
    if path == "_rels/.rels" {
        return Some(String::new());
    }
    let path = path.strip_suffix(".rels")?;
    if let Some((dir, name)) = path.rsplit_once("/_rels/") {
        Some(format!("{dir}/{name}"))
    } else {
        path.strip_prefix("_rels/").map(str::to_owned)
    }
}

fn pivot_uses_worksheet(el: &El, sheet: &str, sources: &[String]) -> bool {
    if matches!(el.local(), "worksheetSource" | "rangeSet")
        && !el.attrs.iter().any(|(name, _)| name.ends_with(":id"))
        && (el.attr("sheet").is_some_and(|name| same_name(name, sheet))
            || el
                .attr("name")
                .is_some_and(|name| sources.iter().any(|source| same_name(name, source))))
    {
        return true;
    }
    el.elements()
        .any(|child| pivot_uses_worksheet(child, sheet, sources))
}

fn remove_references(el: &mut El, name: &str, order: &[String]) -> Result<bool, Error> {
    let mut changed = false;
    match el.local() {
        "f"
        | "formula"
        | "formula1"
        | "formula2"
        | "definedName"
        | "calculatedColumnFormula"
        | "totalsRowFormula" => {
            let source = el.text();
            let (prefix, body) = source
                .strip_prefix('=')
                .map_or(("", source.as_ref()), |v| ("=", v));
            if body.contains('!')
                && let Some(next) = deleted_formula(body, name, order)?
            {
                el.children = vec![Node::Text(format!("{prefix}{next}"))];
                changed = true;
            }
        }
        "hyperlinks" => {
            let before = el.children.len();
            el.children.retain(|node| {
                !matches!(node, Node::El(link)
                if link.is(Local("hyperlink"))
                    && !link.attrs.iter().any(|(key, _)| key.ends_with(":id"))
                    && link.attr("location").is_some_and(|location| {
                        let body = location.strip_prefix('#').unwrap_or(location);
                        sheet_names::rewrite_reference(body, &[(name, name)]).is_some()
                    }))
            });
            changed = before != el.children.len();
        }
        _ => {}
    }
    for child in el.elements_mut() {
        changed |= remove_references(child, name, order)?;
    }
    if changed && el.is(Local("c")) && el.child(Local("f")).is_some() {
        // A cached result from before the deletion no longer describes this formula.
        el.children
            .retain(|node| !matches!(node, Node::El(value) if value.is(Local("v"))));
        el.remove_attr("t");
    }
    Ok(changed)
}

fn deleted_formula(body: &str, name: &str, order: &[String]) -> Result<Option<String>, Error> {
    // Match only real sheet qualifiers, canonicalizing their case before GridCraft adjusts them.
    // Other formulas keep their original syntax, including syntax from future versions.
    let Some(body) = sheet_names::rewrite_reference(body, &[(name, name)]) else {
        return Ok(None);
    };
    let parsed = parse(&body).map_err(|_| {
        Error::Edit("A workbook formula that refers to this worksheet cannot be safely updated.")
    })?;
    let updated = adjust::delete_sheet(parsed, name, order).map(&mut |expr| match expr {
        Expr::Name(ref value)
            if value
                .rsplit_once('!')
                .is_some_and(|(sheet, _)| same_name(sheet, name)) =>
        {
            Expr::Error(CellError::Ref)
        }
        other => other,
    });
    Ok(Some(print(&updated)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellState, CellValue};

    #[test]
    fn visibility_survives_reordering_and_recovery_and_keeps_one_visible_sheet() -> Result<(), Error>
    {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        assert!(!book.can_hide_sheet(0));
        assert!(
            book.set_sheet_visibility(0, SheetVisibility::Hidden)
                .is_err()
        );
        let second = book.add_sheet()?;
        assert!(book.set_sheet_visibility(0, SheetVisibility::Hidden)?);
        assert!(!book.can_delete_sheet(second));
        assert!(book.move_sheet(0, second)?);
        assert_eq!(book.sheet_visibility(1), Some(SheetVisibility::Hidden));

        let mut restored = WorkbookSession::open(book.save_recovery_base()?.into())?;
        assert_eq!(restored.sheet_names(), &["Sheet2", "Sheet1"]);
        assert_eq!(restored.sheet_visibility(1), Some(SheetVisibility::Hidden));
        assert!(restored.set_sheet_visibility(1, SheetVisibility::Visible)?);
        assert_eq!(
            WorkbookSession::open(restored.save_bytes()?.into())?.sheet_visibility(1),
            Some(SheetVisibility::Visible)
        );
        Ok(())
    }

    #[test]
    fn copy_then_delete_preserves_staged_data_and_updates_references() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        let source = book.add_sheet()?;
        book.set_cell(source, 0, 0, CellValue::Number(7.0))?;
        book.set_cell(source, 0, 1, CellValue::Formula("Sheet2!A1*2"))?;
        book.set_cell(0, 0, 0, CellValue::Formula("Sheet2!A1+1"))?;
        book.set_sheet_tab_color(source, Some(0xff0000))?;
        let before = book.clone();

        assert_eq!(book.copy_sheet(source, 1)?, 1);
        assert_eq!(book.sheet_names(), &["Sheet1", "Sheet2 (2)", "Sheet2"]);
        assert_eq!(book.sheet_tab_color(1), Some(0xff0000));
        book.set_cell(1, 0, 0, CellValue::Number(3.0))?;
        assert_eq!(
            book.cell(1, 0, 1)?.value.map(|value| value.text),
            Some("6".into())
        );
        assert_eq!(
            book.cell(2, 0, 1)?.value.map(|value| value.text),
            Some("14".into())
        );
        assert_eq!(
            book.cell(0, 0, 0)?.value.map(|value| value.text),
            Some("8".into())
        );
        assert!(book.delete_sheet(2)?);
        assert_eq!(book.cell(0, 0, 0)?.state, CellState::Error);
        assert_eq!(book.sheet_names(), &["Sheet1", "Sheet2 (2)"]);
        assert_eq!(before.sheet_names(), &["Sheet1", "Sheet2"]);
        assert_eq!(
            before.cell(0, 0, 0)?.value.map(|value| value.text),
            Some("8".into())
        );

        assert!(book.has_layout_edits());
        assert_eq!(book.draft_cells().count(), 0);
        let recovery = book.save_recovery_base()?;
        let mut package = opc::LazyPackage::open(&recovery, &PACKAGE_LIMITS)?;
        assert!(package.read("xl/worksheets/sheet2.xml")?.is_none());
        let restored = WorkbookSession::open(recovery.into())?;
        assert_eq!(
            restored.cell(1, 0, 1)?.value.map(|value| value.text),
            Some("6".into())
        );
        assert_eq!(restored.cell(0, 0, 0)?.state, CellState::Error);
        Ok(())
    }

    #[test]
    fn copy_preserves_page_setup_and_clones_printer_settings() -> Result<(), Error> {
        let bytes = crate::new_workbook()?;
        let mut fixture = StructurePackage::open(&bytes, "xl/workbook.xml")?;
        let (sheet, _) = fixture.sheet_part(0)?;
        let (mut worksheet, _) = trees(&mut fixture.package, &sheet)?;
        let printer = "xl/printerSettings/printerSettings1.bin";
        let mime = "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings";
        let settings = b"\0printer settings\xff";
        let mut relationships = opc::RelsOut::default();
        let id = relationships.add("printerSettings", &opc::relative(&sheet, printer), false);
        let page_setup = El::new("pageSetup")
            .with_attr("xmlns:r", opc::RT_BASE.trim_end_matches('/'))
            .with_attr("r:id", &id)
            .with_attr("paperSize", "9")
            .with_attr("scale", "95")
            .with_attr("orientation", "portrait");
        worksheet.children.push(page_setup.clone().into());
        fixture.content_types.as_mut().unwrap().children.push(
            El::new("Default")
                .with_attr("Extension", "bin")
                .with_attr("ContentType", mime)
                .into(),
        );
        let input = fixture.finish(
            BTreeMap::from([(opc::normalize(&sheet), opc::encode_xml(&worksheet))]),
            BTreeMap::from([
                (opc::rels_path(&sheet), relationships.to_xml()),
                (printer.to_owned(), settings.to_vec()),
            ]),
            HashSet::new(),
        )?;

        let mut book = WorkbookSession::open(input.into())?;
        assert_eq!(book.copy_sheet(0, 1)?, 1);
        let saved = book.save_bytes()?;
        let reopened = WorkbookSession::open(saved.as_slice().into())?;
        assert_eq!(reopened.sheet_names(), ["Sheet1", "Sheet1 (2)"]);

        let mut edited = StructurePackage::open(&saved, "xl/workbook.xml")?;
        let types = opc::ContentTypes::parse(&edited.package.read("[Content_Types].xml")?.unwrap());
        for position in 0..2 {
            let (part, _) = edited.sheet_part(position)?;
            let (worksheet, _) = trees(&mut edited.package, &part)?;
            let setup = worksheet.child(Local("pageSetup")).unwrap();
            assert_eq!(setup.attrs, page_setup.attrs);
            let rels = edited.package.rels(&part)?;
            let rel = rels.by_id(setup.attr("r:id").unwrap()).unwrap();
            assert_eq!(rel.kind(), "printerSettings");
            assert!(!rel.external);
            assert_eq!(rel.target == printer, position == 0);
            assert_eq!(types.of(&rel.target), Some(mime));
            assert_eq!(
                edited.package.read(&rel.target)?.as_deref(),
                Some(settings.as_slice())
            );
        }
        Ok(())
    }

    #[test]
    fn copy_clones_legacy_and_threaded_comments_independently() -> Result<(), Error> {
        let bytes = include_bytes!("../../../testdata/cell-comments.xlsx");
        let mut book = WorkbookSession::open(bytes.as_slice().into())?;
        assert_eq!(book.copy_sheet(0, 1)?, 1);
        assert_eq!(
            book.cell_comment_thread(1, 7, 10).unwrap().replies[0].text,
            "Matched the ledger."
        );
        let original_note = book.cell_comment_thread(0, 3, 2).unwrap().root.text.clone();
        assert!(book.edit_cell_comment(1, 3, 2, "Copied note")?);
        assert!(book.edit_cell_comment(1, 5, 3, "Copied thread")?);
        assert!(book.reply_to_cell_comment(1, 5, 3, "This reply belongs only to the copy.")?);

        let saved = book.save_bytes()?;
        let reopened = WorkbookSession::open(saved.as_slice().into())?;
        assert_eq!(
            reopened.cell_comment_thread(0, 3, 2).unwrap().root.text,
            original_note
        );
        assert_eq!(
            reopened.cell_comment_thread(1, 3, 2).unwrap().root.text,
            "Copied note"
        );
        assert!(
            reopened
                .cell_comment_thread(0, 5, 3)
                .unwrap()
                .replies
                .is_empty()
        );
        assert_eq!(
            reopened.cell_comment_thread(1, 5, 3).unwrap().root.text,
            "Copied thread"
        );
        assert_eq!(
            reopened.cell_comment_thread(1, 5, 3).unwrap().replies.len(),
            1
        );

        let mut package = opc::LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let sheets: Vec<_> = package
            .rels("xl/workbook.xml")?
            .list
            .into_iter()
            .filter(|rel| rel.kind() == "worksheet")
            .collect();
        let mut roots = Vec::new();
        for sheet in sheets {
            let thread = package
                .rels(&sheet.target)?
                .list
                .into_iter()
                .find(|rel| rel.kind() == "threadedComment")
                .unwrap();
            let (tree, _) = trees(&mut package, &thread.target)?;
            let id = tree
                .elements()
                .find(|comment| comment.attr("ref") == Some("D6"))
                .and_then(|comment| comment.attr("id"))
                .unwrap()
                .to_owned();
            roots.push(id);
        }
        assert_ne!(roots[0], roots[1]);
        Ok(())
    }
}
