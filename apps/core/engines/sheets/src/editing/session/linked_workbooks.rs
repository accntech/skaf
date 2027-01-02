//! Refresh an existing embedded workbook cache from a file explicitly selected by the caller.
use super::{Scalar, WorkbookBase, WorkbookSession, source_scalar};
use crate::{
    Error, MAX_WORKBOOK_BYTES,
    editing::{PACKAGE_LIMITS, external_links, formula::MAX_CELLS, grid, qualified, trees},
};
use opc::LazyPackage;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};
use xml_tree::{El, Local, Node};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalWorkbookLink {
    /// One-based index used in XLSX formulas.
    pub index: usize,
    /// Original relationship target, for display only.
    pub target: String,
}

impl ExternalWorkbookLink {
    pub fn file_name(&self) -> String {
        let path = self.target.split(['?', '#']).next().unwrap_or(&self.target);
        let leaf = path
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(path);
        opc::percent_decode(leaf)
    }
}

impl WorkbookSession {
    pub fn has_external_workbooks(&self) -> bool {
        !self.model.parts.external_links.targets.is_empty()
    }

    pub fn external_workbooks(&self) -> Vec<ExternalWorkbookLink> {
        self.model
            .parts
            .external_links
            .targets
            .iter()
            .map(|(&index, (_, target))| ExternalWorkbookLink {
                index,
                target: target.clone(),
            })
            .collect()
    }

    pub fn refresh_external_workbook(
        &mut self,
        index: usize,
        source: &Path,
    ) -> Result<bool, Error> {
        let spelling = source.as_os_str().to_string_lossy();
        if spelling.starts_with("//") || spelling.starts_with(r"\\") || spelling.contains("://") {
            return Err(Error::Edit("Choose a local workbook file."));
        }
        if !self.model.parts.external_links.targets.contains_key(&index) {
            return Err(Error::Edit("This workbook link is missing."));
        }
        if !source
            .metadata()
            .map_err(|e| Error::Read(e.to_string()))?
            .is_file()
        {
            return Err(Error::Edit("Choose a regular workbook file."));
        }
        let file = File::open(source).map_err(|e| Error::Read(e.to_string()))?;
        let metadata = file.metadata().map_err(|e| Error::Read(e.to_string()))?;
        if !metadata.is_file() {
            return Err(Error::Edit("Choose a regular workbook file."));
        }
        if metadata.len() > MAX_WORKBOOK_BYTES as u64 {
            return Err(Error::TooLarge);
        }
        let mut bytes = Vec::new();
        file.take(MAX_WORKBOOK_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error::Read(e.to_string()))?;
        if bytes.len() > MAX_WORKBOOK_BYTES {
            return Err(Error::TooLarge);
        }
        self.refresh_external_cache(index, &Self::open(bytes.into())?)
    }

    fn refresh_external_cache(&mut self, index: usize, source: &Self) -> Result<bool, Error> {
        let (path, _) = self
            .model
            .parts
            .external_links
            .targets
            .get(&index)
            .ok_or(Error::Edit("This workbook link is missing."))?;
        let saved = self.save_bytes()?;
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let (mut root, _) = trees(&mut package, path)?;
        let previous = root.clone();
        let book = root
            .child_mut(Local("externalBook"))
            .ok_or(Error::Edit("Invalid external workbook cache."))?;
        let mut names = El::new(qualified(book, "sheetNames"));
        let mut defined = El::new(qualified(book, "definedNames"));
        let mut dataset = El::new(qualified(book, "sheetDataSet"));
        let mut complete = Vec::new();
        if source.sheet_names().len() > 4096 {
            return Err(Error::Edit("The linked workbook contains too many sheets."));
        }
        let positions: BTreeSet<_> = source
            .model
            .source
            .keys()
            .chain(source.changes.spill_values.keys())
            .copied()
            .collect();
        if positions.len() > 4 * MAX_CELLS {
            return Err(Error::Edit(
                "The linked workbook contains too many cached cells.",
            ));
        }
        for (sheet, name) in source.sheet_names().iter().enumerate() {
            names.push(El::new(qualified(book, "sheetName")).with_attr("val", name));
            if !source.has_cell_grid(sheet) {
                continue;
            }
            let mut data = El::new(qualified(book, "sheetData")).with_attr("sheetId", sheet);
            let mut rows = BTreeMap::new();
            let mut all_known = true;
            for &key @ (_, row, col) in positions.range((sheet, 0, 0)..=(sheet, u32::MAX, u32::MAX))
            {
                let live = source.model.lookup(&source.changes, key);
                let value = match live {
                    Scalar::Unknown => source
                        .model
                        .source
                        .get(&key)
                        .filter(|cell| cell.value.is_some())
                        .map_or(Scalar::Unknown, source_scalar),
                    value => value,
                };
                let (kind, value) = match value {
                    Scalar::Number(number) => ("n", number.to_string()),
                    Scalar::Boolean(value) => ("b", u8::from(value).to_string()),
                    Scalar::Text(value) => ("str", grid::encode_text(&value)),
                    Scalar::Error(error) => ("e", error.to_owned()),
                    Scalar::Blank => continue,
                    Scalar::Unknown => {
                        all_known = false;
                        continue;
                    }
                };
                let item = El::new(qualified(book, "cell"))
                    .with_attr("r", grid::reference((row, col)))
                    .with_attr("t", kind)
                    .with_child(El::new(qualified(book, "v")).with_text(value));
                rows.entry(row)
                    .or_insert_with(|| El::new(qualified(book, "row")).with_attr("r", row + 1))
                    .push(item);
            }
            for (_, row) in rows {
                data.push(row);
            }
            if all_known {
                complete.push(sheet);
            }
            dataset.push(data);
        }
        for name in &source.model.parts.formula_names {
            let Some(mut formula) = external_links::linked_definition(
                &name.formula,
                "0",
                name.scope
                    .and_then(|i| source.sheet_names().get(i))
                    .map(String::as_str),
            ) else {
                continue;
            };
            if let gridcraft_engine::formula::Expr::Ref(reference) = &mut formula
                && let gridcraft_engine::formula::SheetSel::Span(_, last) = &mut reference.sheet
                && let Some(sheet) = last.strip_prefix("[0]")
            {
                *last = sheet.to_owned();
            }
            let mut item = El::new(qualified(book, "definedName"))
                .with_attr("name", &name.name)
                .with_attr("refersTo", gridcraft_engine::formula::print(&formula));
            if let Some(sheet) = name.scope {
                item.set_attr("sheetId", sheet);
            }
            defined.push(item);
        }
        book.children.retain(|n| !matches!(n, Node::El(el) if matches!(el.local(), "sheetNames" | "definedNames" | "sheetDataSet")));
        let mut children = vec![Node::El(names)];
        if !defined.children.is_empty() {
            children.push(Node::El(defined));
        }
        children.push(Node::El(dataset));
        book.children.splice(0..0, children);
        if root.child(Local("extLst")).is_none() {
            root.push(El::new(qualified(&root, "extLst")));
        }
        let extensions = root.child_mut(Local("extLst")).unwrap();
        extensions.children.retain(|node| !matches!(node, Node::El(el) if el.attr("uri") == Some(external_links::CACHE_EXTENSION)));
        let mut list = El::new("cache:completeSheets")
            .with_attr("xmlns:cache", external_links::CACHE_EXTENSION);
        for id in complete {
            list.push(El::new("cache:sheet").with_attr("id", id));
        }
        extensions.push(
            El::new(qualified(extensions, "ext"))
                .with_attr("uri", external_links::CACHE_EXTENSION)
                .with_child(list),
        );
        if previous == root {
            return Ok(false);
        }
        let xml = opc::encode_xml(&root);
        if xml.len() > (32 << 20) {
            return Err(Error::Edit("The linked workbook cache exceeds 32 MiB."));
        }
        let bytes = opc::rewrite_parts(
            &saved,
            &PACKAGE_LIMITS,
            BTreeMap::from([(opc::normalize(path), xml)]),
        )?;
        let mut next = Self::open(bytes.into())?;
        next.base = WorkbookBase::Rebased;
        next.recalculate_all();
        *self = next;
        Ok(true)
    }
}
