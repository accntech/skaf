//! The data model (`datasets` packet, XFA 3.3 part 1, "Data Binding"): reading the values a
//! form was saved with, and writing the values of its fields back, so Adobe's viewers (which
//! lay the form out from the XFA packets) show what was filled in here.
//!
//! Binding is the default "normal" one: a field's data node is named after the field and nested
//! under nodes named after its named ancestor subforms, repeated instances as repeated sibling
//! elements. Areas are named in SOM expressions but are not data scopes, so their contents bind
//! under the area's parent ([`data_path`]). Explicit `bind ref` expressions are not followed.

use std::collections::HashMap;

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, Stream};

use crate::XfaError;
use crate::model::{Field, Node, SomIndices, Template, Ui};
use crate::packets::{Encoding, encode};

mod build;
mod dates;
mod import;
mod merge;
mod passwords;
mod path;
mod times;
mod values;
mod write;

use build::MAX_INDEX;
pub use build::build_data;
#[cfg(test)]
pub(crate) use dates::iso_to_data;
pub(crate) use dates::{data_date_letters, data_to_iso, date_letters, date_tokens};
pub use dates::{iso_to_pattern, pattern_to_iso};
#[cfg(test)]
pub(crate) use import::MAX_IMPORT_BYTES;
pub use import::{DataImport, ImportNode, export_data, import_data, parse_data_file, write_data_image};
pub use passwords::{clear_password_values, has_password_values};
pub use path::{data_path, parse_datasets, som_to_path};
pub(crate) use path::{dataset_from_xml, fields_with_ids, template_field, template_object};
pub(crate) use times::{canonical_to_pattern, is_time_field, pattern_to_canonical, time_letters, time_pattern, time_pattern_is_ambiguous};
pub use values::{FieldData, FieldDatum, is_on, name_text, radio_dataset_value, radio_state_for_item, read_values, read_values_with};
#[cfg(test)]
pub(crate) use write::ENSURED;
pub use write::{
    DatasetsWrite, add_data_instances, remove_data_instance, write_data_ops, write_data_value, write_datasets, write_datasets_reusing,
    write_datasets_with,
};

const XFA_DATA_NS: &str = "http://www.xfa.org/schema/xfa-data/1.0/";
/// Most data nodes read.
const MAX_NODES: u32 = 1_000_000;
const MAX_DEPTH: usize = 64;

/// One element of the data document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataNode {
    pub name: String,
    pub text: String,
    pub children: Vec<DataNode>,
    /// Whether the element is a data group even with no children: marked
    /// `xfa:dataNode="dataGroup"` (XFA 3.3 p. 150), or a multi-select list's group emptied of its
    /// picks here, which the packet writer marks so.
    pub group: bool,
}

/// A path into the data: `(name, index among same-named siblings)` per level.
pub type DataPath = Vec<(String, usize)>;

impl DataNode {
    /// The node at `path` below this one.
    pub fn get(&self, path: &[(String, usize)]) -> Option<&DataNode> {
        path.iter().try_fold(self, |parent, (name, index)| parent.children.iter().filter(|node| node.name == *name).nth(*index))
    }

    /// Enumerate paths in document order with stack space proportional to the path length.
    pub fn paths_named(&self, names: &[String], cap: usize) -> Vec<DataPath> {
        if cap == 0 {
            return Vec::new();
        }
        if names.is_empty() {
            return vec![vec![]];
        }
        let mut paths = Vec::new();
        let mut frames = vec![(self.children.iter(), 0usize)];
        let mut indices = Vec::new();
        while let Some((children, occurrence)) = frames.last_mut() {
            let name = &names[indices.len()];
            let Some(child) = children.find(|node| &node.name == name) else {
                frames.pop();
                indices.pop();
                continue;
            };
            indices.push(*occurrence);
            *occurrence += 1;
            if indices.len() == names.len() {
                paths.push(names.iter().cloned().zip(indices.iter().copied()).collect());
                if paths.len() == cap {
                    break;
                }
                indices.pop();
            } else {
                frames.push((child.children.iter(), 0));
            }
        }
        paths
    }

    /// How many children of the node at `parent` are named `name`.
    pub fn count(&self, parent: &[(String, usize)], name: &str) -> usize {
        self.get(parent).map_or(0, |n| n.children.iter().filter(|c| c.name == name).count())
    }

    pub fn text_at(&self, path: &[(String, usize)]) -> Option<&str> {
        self.get(path).map(|n| n.text.as_str())
    }

    /// The value at `path`: its text, or, for a container whose children are all `value`
    /// elements (one way a multi-select list's picks are stored), those on separate lines.
    pub fn value_at(&self, path: &[(String, usize)]) -> Option<String> {
        let node = self.get(path)?;
        if node.holds_picks() {
            let mut joined = String::new();
            for pick in picks_of(node.children.iter().map(|child| child.text.as_str())) {
                if !joined.is_empty() {
                    joined.push('\n');
                }
                joined.push_str(pick);
            }
            Some(joined)
        } else {
            Some(node.text.clone())
        }
    }

    /// Whether this node holds a multi-select list's picks: children, all `value` elements.
    pub(crate) fn holds_picks(&self) -> bool {
        !self.children.is_empty() && self.children.iter().all(|c| c.name == "value")
    }
}

/// Most picks a multi-select value is read or written with.
pub(crate) const MAX_PICKS: usize = 1000;

/// The picks among `texts` (`value` elements, or the lines of a value): non-empty, trimmed, at
/// most [`MAX_PICKS`].
pub(crate) fn picks_of<'a>(texts: impl Iterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    texts.map(str::trim).filter(|t| !t.is_empty()).take(MAX_PICKS)
}

/// One change to the data, for [`write_data_ops`].
#[derive(Clone, Debug, PartialEq)]
pub enum DataOp {
    /// Put `text` at the node `path`, adding the node (and the ones above it) as needed.
    Value { path: DataPath, text: String },
    /// Make sure the node at `parent` has at least `count` children named `name` (a script
    /// added rows: the layout repeats the subform once per data instance).
    Instances { parent: DataPath, name: String, count: usize },
    /// Take the node at `path` out (a script removed a row).
    Remove(DataPath),
}

impl DataNode {
    /// The node at `path`, made (with empty siblings before it) where missing; `None` past
    /// the index cap.
    fn ensure(&mut self, path: &[(String, usize)], budget: &mut usize) -> Option<&mut DataNode> {
        let mut current = self;
        for (name, index) in path {
            if *index >= MAX_INDEX {
                return None;
            }
            let mut found = 0;
            let slot = current.children.iter().position(|node| {
                if node.name != *name {
                    return false;
                }
                found += 1;
                found == index + 1
            });
            let position = match slot {
                Some(pos) => pos,
                None => {
                    let needed = index + 1 - found;
                    *budget = budget.checked_sub(needed.checked_mul(name.len())?)?;
                    current.children.extend((0..needed).map(|_| DataNode { name: name.clone(), ..DataNode::default() }));
                    current.children.len() - 1
                }
            };
            current = &mut current.children[position];
        }
        Some(current)
    }

    /// Apply `op` to this tree (the root is the `xfa:data` element), as [`write_data_ops`]
    /// will to the packet, so scripts that run before it is written see the change.
    pub fn apply(&mut self, op: &DataOp) {
        let mut budget = build::MAX_NEW_NAME_BYTES;
        match op {
            DataOp::Value { path, text } => {
                let Some(target) = self.ensure(path, &mut budget) else { return };
                if target.children.is_empty() && !target.group {
                    target.text.clone_from(text);
                    return;
                }
                if target.children.iter().all(|child| child.name == "value" && child.children.is_empty()) {
                    target.children.clear();
                    target.children.extend(text.split('\n').filter(|line| !line.is_empty()).map(|line| DataNode {
                        name: "value".into(),
                        text: line.into(),
                        ..Default::default()
                    }));
                    target.group = true;
                }
            }
            DataOp::Instances { parent, name, count } => {
                let Some(index) = count.min(&MAX_INDEX).checked_sub(1) else { return };
                if let Some(target) = self.ensure(parent, &mut budget) {
                    target.ensure(&[(name.to_owned(), index)], &mut budget);
                }
            }
            DataOp::Remove(path) => {
                let Some(((name, index), parent)) = path.split_last() else { return };
                let target = parent.iter().try_fold(self, |node, (name, index)| node.children.iter_mut().filter(|c| c.name == *name).nth(*index));
                if let Some(node) = target
                    && let Some((pos, _)) = node.children.iter().enumerate().filter(|(_, c)| c.name == *name).nth(*index)
                {
                    node.children.remove(pos);
                }
            }
        }
    }
}
