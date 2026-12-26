//! Equation creation shared by command callers and the editor's picker.
mod examples;
mod menu;

pub use examples::{BUILT_INS, SYMBOL_SETS};
pub use menu::STRUCTURES;
use skaf_docs_model::{
    math::{Arg, LimLoc, parse_linear},
    math_edit::set_limits,
};
use std::{
    collections::HashMap,
    sync::{LazyLock, OnceLock},
};

/// A formula can be edited or pasted without carrying picker metadata.
#[derive(Clone, Copy, Debug)]
pub struct Recipe<Text = &'static str> {
    pub linear: Text,
    pub limits: Option<LimLoc>,
}

impl<Text: AsRef<str>> Recipe<Text> {
    pub fn nodes(&self) -> Arg {
        let mut expression = parse_linear(self.linear.as_ref());
        if let Some(placement) = self.limits {
            set_limits(&mut expression, Some(placement));
        }
        expression
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Template<Text = &'static str> {
    pub id: Text,
    pub label: Text,
    pub recipe: Recipe<Text>,
}

/// Locate the section of a preset without searching every group on each request.
pub struct Gallery {
    pub id: &'static str,
    pub label: &'static str,
    pub groups: &'static [Section],
}

pub struct Section {
    pub title: &'static str,
    pub items: &'static [Template],
}

impl Gallery {
    fn presets(&self) -> impl Iterator<Item = &'static Template> {
        self.groups.iter().flat_map(|group| group.items)
    }
}

impl<Text: AsRef<str>> Template<Text> {
    pub fn nodes(&self) -> Arg {
        if let Some(entry) = INDEX.get(self.id.as_ref()) {
            let recipe = &entry.source.recipe;
            if (recipe.linear, recipe.limits) == (self.recipe.linear.as_ref(), self.recipe.limits) {
                return entry.parsed.get_or_init(|| recipe.nodes()).clone();
            }
        }
        self.recipe.nodes()
    }
}

struct IndexedTemplate {
    source: &'static Template,
    section: &'static Section,
    parsed: OnceLock<Arg>,
}

static INDEX: LazyLock<HashMap<&'static str, IndexedTemplate>> = LazyLock::new(|| {
    let mut index = HashMap::new();
    for section in STRUCTURES.iter().flat_map(|gallery| gallery.groups) {
        for source in section.items {
            index.insert(source.id, IndexedTemplate { source, section, parsed: OnceLock::new() });
        }
    }
    index
});

pub fn section(id: &str) -> Option<&'static Section> {
    INDEX.get(id).map(|entry| entry.section)
}

pub fn templates() -> impl Iterator<Item = &'static Template> {
    STRUCTURES.iter().flat_map(Gallery::presets)
}

pub fn template(id: &str) -> Option<&'static Template> {
    Some(INDEX.get(id)?.source)
}

#[cfg(test)]
mod tests;
