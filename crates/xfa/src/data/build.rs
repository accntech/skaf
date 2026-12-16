use super::values::{FieldDatum, Want, wanted, with_template};
use super::{Document, HashMap, MAX_DEPTH, XFA_DATA_NS};

pub(super) fn xml_name(s: &str) -> String {
    let mut name = String::with_capacity(s.len().saturating_add(1));
    if s.is_empty() || s.as_bytes().first().is_some_and(|b| b.is_ascii_digit() || matches!(b, b'-' | b'.')) {
        name.push('_');
    }
    name.extend(s.chars().map(|c| match c {
        'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' => c,
        _ => '_',
    }));
    name
}

pub(super) fn forbidden(c: char) -> bool {
    matches!(c, '\u{fffe}' | '\u{ffff}') || c.is_control() && !matches!(c, '\r' | '\n' | '\t')
}

pub(super) fn escape_into(s: &str, out: &mut String) -> bool {
    let mut last = 0;
    let mut dropped = false;
    for (i, c) in s.char_indices() {
        let replacement = match c {
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '&' => "&amp;",
            '\r' => "&#xD;",
            c if forbidden(c) => {
                dropped = true;
                ""
            }
            _ => continue,
        };
        out.push_str(&s[last..i]);
        out.push_str(replacement);
        last = i + c.len_utf8();
    }
    out.push_str(&s[last..]);
    dropped
}

pub(super) fn escape(s: &str) -> (String, bool) {
    let mut output = String::with_capacity(s.len());
    let omitted = escape_into(s, &mut output);
    (output, omitted)
}

/// Most data nodes one write may create (instances skipped by a SOM index count too).
const MAX_NEW_NODES: usize = 20_000;

/// Highest same-name sibling index a write follows.
pub(super) const MAX_INDEX: usize = 10_000;

/// Most bytes of names the nodes one write creates hold together: every sibling an index
/// skips over gets its own copy of the name.
pub(super) const MAX_NEW_NAME_BYTES: usize = 4 << 20;

/// What one write may still create: nodes and bytes of their names.
pub(super) struct NewNodes {
    nodes: usize,
    name_bytes: usize,
}

impl NewNodes {
    pub(super) fn new() -> NewNodes {
        NewNodes { nodes: MAX_NEW_NODES, name_bytes: MAX_NEW_NAME_BYTES }
    }
}

/// A data tree being built for writing.
#[derive(Default)]
pub(super) struct Build {
    name: String,
    pub(super) text: String,
    children: Vec<Build>,
    /// Positions in `children` by name, in order.
    by_name: HashMap<String, Vec<usize>>,
}

impl Build {
    /// The node at `path` below this one, created as needed. `None` when the path is deeper
    /// than [`MAX_DEPTH`], an index is above [`MAX_INDEX`], or creating it would spend more
    /// new nodes or name bytes than `budget` holds.
    pub(super) fn at(&mut self, path: &[(String, usize)], budget: &mut NewNodes) -> Option<&mut Build> {
        if path.len() > MAX_DEPTH || path.iter().any(|(_, i)| *i > MAX_INDEX) {
            return None;
        }
        path.iter().try_fold(self, |parent, (raw, index)| {
            let name = xml_name(raw);
            let existing = parent.by_name.get(&name).map_or(0, Vec::len);
            let missing = (index + 1).saturating_sub(existing);
            if missing > 0 {
                let bytes = missing.checked_mul(name.len())?;
                let left = budget.name_bytes.checked_sub(bytes)?;
                budget.nodes = budget.nodes.checked_sub(missing)?;
                budget.name_bytes = left;
                let positions = parent.by_name.entry(name.clone()).or_default();
                for _ in 0..missing {
                    positions.push(parent.children.len());
                    parent.children.push(Build { name: name.clone(), ..Default::default() });
                }
            }
            let position = parent.by_name.get(&name)?.get(*index)?;
            parent.children.get_mut(*position)
        })
    }

    fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        out.push('>');
        if self.children.is_empty() {
            escape_into(&self.text, out);
        } else {
            self.write_children(out);
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }

    pub(super) fn write_children(&self, out: &mut String) {
        for c in &self.children {
            c.write(out);
        }
    }
}

/// Note that a value could not be written (once per kind of reason, naming a few fields).
pub(super) fn skipped(warnings: &mut Vec<String>, reason: &str, som: &str) {
    if let Some(existing) = warnings.iter_mut().find(|msg| msg.starts_with(reason)) {
        if existing.match_indices(", ").nth(3).is_none() {
            existing.push_str(", ");
            existing.push_str(som);
        } else if !existing.ends_with('…') {
            existing.push_str(", …");
        }
    } else if warnings.len() < 20 {
        warnings.push(format!("{reason}: {som}"));
    }
}

pub(super) const TOO_MANY: &str = "XFA data not written for fields whose data path is too deep or repeats too often";

pub(super) const STRUCTURED: &str = "XFA data not written for fields whose data node holds structured content";

pub(super) const CONFLICT: &str = "XFA data not written for fields bound to the same data node as another field";

pub(super) const CONTROL: &str = "Characters XML can't hold were left out of the XFA data of";

/// Fresh data for `wants`: the children of an `xfa:data` element.
pub(super) fn build_children(wants: &[Want], warnings: &mut Vec<String>) -> String {
    let mut root = Build::default();
    let mut budget = NewNodes::new();
    for w in wants {
        match root.at(&w.path, &mut budget) {
            Some(node) => node.text.clone_from(&w.text),
            None => skipped(warnings, TOO_MANY, &w.som),
        }
        if w.text.chars().any(forbidden) {
            skipped(warnings, CONTROL, &w.som);
        }
    }
    let mut out = String::new();
    root.write_children(&mut out);
    out
}

/// The `xfa:data` element for `fields`, built afresh.
pub fn build_data(doc: &Document, fields: &[FieldDatum]) -> String {
    let wants = with_template(doc, None, |t| wanted(doc, fields, t));
    format!("<xfa:data>{}</xfa:data>", build_children(&wants, &mut Vec::new()))
}

pub(super) fn fresh_datasets(data_children: &str) -> String {
    format!("<xfa:datasets xmlns:xfa=\"{XFA_DATA_NS}\"><xfa:data>{data_children}</xfa:data></xfa:datasets>")
}
