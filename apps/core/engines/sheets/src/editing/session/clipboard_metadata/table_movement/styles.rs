//! Copy custom table styles and their differential formats into the destination style table.
use std::collections::{BTreeMap, BTreeSet};

use gridcraft_engine::formula::{fold_name, same_name};
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{Error, allocate_name, qualified, read_xml};
use crate::editing::{
    Parts, options,
    style::StyleSheet,
    style_writer::{STYLES_TYPE, starter_styles},
};

pub(super) struct StyleSource {
    root: El,
    colors: StyleSheet,
}

impl StyleSource {
    pub(super) fn read(package: &mut LazyPackage<'_>, parts: &Parts) -> Result<Self, Error> {
        let path = parts.styles.as_deref().ok_or(Error::Edit(
            "The moved table's style definitions are missing.",
        ))?;
        let root = read_xml(package, path)?;
        let colors = StyleSheet::load(package, Some(path), parts.theme.as_deref(), &options());
        Ok(Self { root, colors })
    }
}

pub(super) fn uses_named_cell_styles(table: &El) -> bool {
    table
        .descendants()
        .flat_map(|element| &element.attrs)
        .any(|(name, value)| {
            name.to_ascii_lowercase().ends_with("cellstyle")
                && !value.is_empty()
                && value != "Normal"
        })
}

pub(super) fn requires_transfer(table: &El) -> bool {
    custom_style_name(table).is_some()
        || table
            .descendants()
            .flat_map(|element| &element.attrs)
            .any(|(name, _)| differential_id(name))
}

fn differential_id(attribute: &str) -> bool {
    attribute.to_ascii_lowercase().ends_with("dxfid")
}

fn custom_style_name(table: &El) -> Option<&str> {
    let name = table.child(Local("tableStyleInfo"))?.attr("name")?;
    let lower = name.to_ascii_lowercase();
    let builtin = [
        ("tablestylelight", 21),
        ("tablestylemedium", 28),
        ("tablestyledark", 11),
    ]
    .into_iter()
    .any(|(prefix, max)| {
        lower
            .strip_prefix(prefix)
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| (1..=max).contains(&n))
    });
    (!name.is_empty() && !builtin).then_some(name)
}

pub(super) struct StyleCopies<'a> {
    source: &'a StyleSource,
    root: El,
    path: Option<String>,
    mapped_dxfs: BTreeMap<usize, usize>,
    mapped_styles: BTreeMap<String, String>,
    destination_names: BTreeSet<String>,
    destination_formats: BTreeMap<String, u32>,
    next_format: u32,
}

impl<'a> StyleCopies<'a> {
    pub(super) fn open(
        source: &'a StyleSource,
        package: &mut LazyPackage<'_>,
        parts: &Parts,
        namespace: &str,
    ) -> Result<Self, Error> {
        let path = parts.styles.clone();
        let root = match path.as_deref() {
            Some(path) => read_xml(package, path)?,
            None => starter_styles(namespace),
        };
        if !root.is(Local("styleSheet")) || !source.root.is(Local("styleSheet")) {
            return Err(Error::Edit("A workbook style table is invalid."));
        }
        let destination_names = root
            .child(Local("tableStyles"))
            .into_iter()
            .flat_map(|styles| styles.children(Local("tableStyle")))
            .filter_map(|style| style.attr("name").map(fold_name))
            .collect();
        let mut destination_formats = BTreeMap::new();
        let mut next_format = 164;
        for format in root.find_all(Local("numFmt")) {
            if let Some(index) = format
                .attr("numFmtId")
                .and_then(|id| id.parse::<u32>().ok())
            {
                next_format = next_format.max(index.saturating_add(1));
                if let Some(code) = format.attr("formatCode") {
                    destination_formats.entry(code.to_owned()).or_insert(index);
                }
            }
        }
        Ok(Self {
            source,
            root,
            path,
            mapped_dxfs: BTreeMap::new(),
            mapped_styles: BTreeMap::new(),
            destination_names,
            destination_formats,
            next_format,
        })
    }

    pub(super) fn apply(&mut self, table: &mut El) -> Result<(), Error> {
        if let Some(name) = custom_style_name(table).map(str::to_owned) {
            let new = self.table_style(&name)?;
            if let Some(info) = table.child_mut(Local("tableStyleInfo")) {
                info.set_attr("name", new);
            }
        }
        self.remap_dxfs(table)
    }

    fn table_style(&mut self, name: &str) -> Result<String, Error> {
        let key = fold_name(name);
        if let Some(mapped) = self.mapped_styles.get(&key) {
            return Ok(mapped.clone());
        }
        let group = self
            .source
            .root
            .child(Local("tableStyles"))
            .ok_or(Error::Edit("The moved custom table style is missing."))?;
        let mut matches = group.children(Local("tableStyle")).filter(|style| {
            style
                .attr("name")
                .is_some_and(|value| same_name(value, name))
        });
        let element = matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or(Error::Edit(
                "The moved custom table style is missing or ambiguous.",
            ))?;
        let mut new_style = with_source_namespaces(element, &[&self.source.root, group]);
        let new_name = allocate_name(&mut self.destination_names, name)?;
        new_style.set_attr("name", &new_name);
        self.remap_dxfs(&mut new_style)?;
        let destination = group_mut(&mut self.root, "tableStyles")?;
        append_counted(destination, new_style, "tableStyle");
        self.mapped_styles.insert(key, new_name.clone());
        Ok(new_name)
    }

    fn remap_dxfs(&mut self, element: &mut El) -> Result<(), Error> {
        for (attribute, value) in &mut element.attrs {
            if differential_id(attribute) {
                let index = value.parse::<usize>().map_err(|_| {
                    Error::Edit("A moved table refers to an invalid differential style.")
                })?;
                *value = self.copy_dxf(index)?.to_string();
            }
        }
        for child in element.elements_mut() {
            self.remap_dxfs(child)?;
        }
        Ok(())
    }

    fn copy_dxf(&mut self, index: usize) -> Result<usize, Error> {
        if let Some(mapped) = self.mapped_dxfs.get(&index) {
            return Ok(*mapped);
        }
        let group = self.source.root.child(Local("dxfs")).ok_or(Error::Edit(
            "The moved table's differential styles are missing.",
        ))?;
        let format = group.children(Local("dxf")).nth(index).ok_or(Error::Edit(
            "The moved table's differential style index is missing.",
        ))?;
        let mut copied = with_source_namespaces(format, &[&self.source.root, group]);
        self.remap_dxf_properties(&mut copied)?;
        let target = group_mut(&mut self.root, "dxfs")?;
        let mapped = append_counted(target, copied, "dxf");
        self.mapped_dxfs.insert(index, mapped);
        Ok(mapped)
    }

    fn remap_dxf_properties(&mut self, element: &mut El) -> Result<(), Error> {
        if (element.has_attr("theme") || element.has_attr("indexed"))
            && matches!(
                element.local(),
                "color" | "fgColor" | "bgColor" | "startColor" | "endColor"
            )
            && let Some(rgb) = self.source.colors.resolve_color(element)
        {
            for attr in ["theme", "indexed", "tint"] {
                element.remove_attr(attr);
            }
            element.set_attr("rgb", format!("FF{rgb:06X}"));
        }
        if element.is(Local("numFmt"))
            && let Some(old_id) = element
                .attr("numFmtId")
                .and_then(|id| id.parse::<u32>().ok())
                .filter(|id| *id >= 164)
        {
            let code = element
                .attr("formatCode")
                .map(str::to_owned)
                .or_else(|| self.source.colors.number_formats.get(&old_id).cloned())
                .ok_or(Error::Edit(
                    "A moved table uses a differential number format with no format code.",
                ))?;
            let index = if let Some(index) = self.destination_formats.get(&code) {
                *index
            } else {
                let index = self.next_format;
                self.next_format = index.checked_add(1).ok_or(Error::TooLarge)?;
                self.destination_formats.insert(code.clone(), index);
                let group = group_mut(&mut self.root, "numFmts")?;
                let format = El::new(qualified(group, "numFmt"))
                    .with_attr("numFmtId", index)
                    .with_attr("formatCode", &code);
                append_counted(group, format, "numFmt");
                index
            };
            element.set_attr("numFmtId", index);
            element.set_attr("formatCode", code);
        }
        for child in element.elements_mut() {
            self.remap_dxf_properties(child)?;
        }
        Ok(())
    }

    pub(super) fn write(
        self,
        package: &mut LazyPackage<'_>,
        parts: &Parts,
        relationships_namespace: &str,
        types: &mut El,
        replacements: &mut BTreeMap<String, Vec<u8>>,
        additions: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), Error> {
        if let Some(path) = self.path {
            replacements.insert(opc::normalize(&path), opc::encode_xml(&self.root));
            return Ok(());
        }
        let dir = opc::dir_of(&parts.main);
        let path = (1..)
            .map(|n| {
                let leaf = format!("skaf-table-styles{n}.xml");
                if dir.is_empty() {
                    leaf
                } else {
                    format!("{dir}/{leaf}")
                }
            })
            .find(|path| !package.has(path) && !additions.contains_key(path))
            .ok_or(Error::TooLarge)?;
        let relations_path = opc::rels_path(&parts.main);
        let mut relationships = read_xml(package, &relations_path)?;
        let id = (1..)
            .map(|n| format!("rIdSkafTableStyles{n}"))
            .find(|id| {
                !relationships
                    .children(Local("Relationship"))
                    .any(|rel| rel.attr("Id") == Some(id))
            })
            .ok_or(Error::TooLarge)?;
        relationships.push(
            El::new(qualified(&relationships, "Relationship"))
                .with_attr("Id", id)
                .with_attr("Type", format!("{relationships_namespace}/styles"))
                .with_attr("Target", opc::relative(&parts.main, &path)),
        );
        replacements.insert(
            opc::normalize(&relations_path),
            opc::encode_xml(&relationships),
        );
        types.push(
            El::new(qualified(types, "Override"))
                .with_attr("PartName", format!("/{path}"))
                .with_attr("ContentType", STYLES_TYPE),
        );
        additions.insert(path, opc::encode_xml(&self.root));
        Ok(())
    }
}

fn with_source_namespaces(element: &El, ancestors: &[&El]) -> El {
    let mut declarations = BTreeMap::new();
    for ancestor in ancestors {
        declarations.extend(
            ancestor
                .attrs
                .iter()
                .filter(|(name, _)| {
                    name == "xmlns" || name.starts_with("xmlns:") || name.ends_with(":Ignorable")
                })
                .map(|(name, value)| (name, value)),
        );
    }
    let mut copied = element.clone();
    for (name, value) in declarations {
        if !copied.has_attr(name) {
            copied.set_attr(name, value);
        }
    }
    copied
}

fn group_mut<'a>(root: &'a mut El, name: &'static str) -> Result<&'a mut El, Error> {
    const ORDER: &[&str] = &[
        "numFmts",
        "fonts",
        "fills",
        "borders",
        "cellStyleXfs",
        "cellXfs",
        "cellStyles",
        "dxfs",
        "tableStyles",
        "colors",
        "extLst",
    ];
    if root.child(Local(name)).is_none() {
        let position = |local: &str| {
            ORDER
                .iter()
                .position(|tag| *tag == local)
                .unwrap_or(ORDER.len())
        };
        let slot = root.children.iter().position(|node| matches!(node,Node::El(element) if position(element.local()) > position(name))).unwrap_or(root.children.len());
        root.children
            .insert(slot, Node::El(El::new(qualified(root, name))));
    }
    root.child_mut(Local(name)).ok_or(Error::Edit(
        "A differential style group could not be attached.",
    ))
}

fn append_counted(parent: &mut El, element: El, tag: &'static str) -> usize {
    let index = parent.children(Local(tag)).count();
    let position = parent
        .children
        .iter()
        .position(|node| matches!(node,Node::El(child) if child.is(Local("extLst"))))
        .unwrap_or(parent.children.len());
    parent.children.insert(position, Node::El(element));
    parent.set_attr("count", index + 1);
    index
}
