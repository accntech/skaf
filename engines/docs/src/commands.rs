//! Command declarations and the immutable index used by an editing session.
use crate::Session;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(thiserror::Error, Debug, PartialEq, Clone)]
pub enum CmdError {
    #[error("{0}")]
    Failed(String),
    #[error("the clipboard is empty")]
    ClipboardEmpty,
    #[error("not available: {0}")]
    Disabled(String),
    #[error("bad parameters: {0}")]
    Params(String),
    #[error("unknown command `{0}`")]
    Unknown(String),
}

impl From<crate::doc::DocError> for CmdError {
    fn from(reason: crate::doc::DocError) -> Self {
        Self::Failed(reason.to_string())
    }
}

pub type CmdResult = Result<Value, CmdError>;
type Check = fn(&Session) -> Option<&'static str>;
type Action = fn(&mut Session, &Value) -> CmdResult;

#[derive(Clone)]
pub struct CommandSpec {
    pub id: &'static str,
    pub run: Action,
    pub enabled: Check,
    pub mutates: bool,
    pub location: &'static str,
    pub label: &'static str,
    pub params: &'static str,
    pub shortcut: &'static str,
}

impl CommandSpec {
    /// A new action can edit the document until marked pure.
    pub const fn new(id: &'static str, label: &'static str, location: &'static str, run: Action) -> Self {
        Self { id, run, enabled: |_| None, mutates: true, location, label, params: "{}", shortcut: "" }
    }

    pub const fn key(self, shortcut: &'static str) -> Self {
        Self { shortcut, ..self }
    }
    pub const fn params(self, params: &'static str) -> Self {
        Self { params, ..self }
    }
    pub const fn pure(self) -> Self {
        Self { mutates: false, ..self }
    }
    pub const fn when(self, enabled: Check) -> Self {
        Self { enabled, ..self }
    }

    fn public_fields(&self) -> Value {
        json!({
            "id": self.id, "label": self.label, "location": self.location,
            "shortcut": self.shortcut, "params": self.params, "mutates": self.mutates
        })
    }
}

/// The palette lists commands in registration order. An overriding id
/// takes priority, while a shared accelerator selects its first binding.
pub struct Registry {
    entries: Box<[CommandSpec]>,
    positions: HashMap<&'static str, usize>,
    bindings: Box<[(&'static str, usize)]>,
}

impl Registry {
    pub fn new(entries: Vec<CommandSpec>) -> Self {
        let positions = entries.iter().enumerate().map(|(slot, item)| (item.id, slot)).collect();
        let bindings = entries
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.shortcut.is_empty())
            .flat_map(|(index, item)| item.shortcut.split(" / ").map(move |name| (name, index)))
            .collect();
        Self { entries: entries.into_boxed_slice(), positions, bindings }
    }

    pub fn get(&self, id: &str) -> Option<&CommandSpec> {
        self.entries.get(*self.positions.get(id)?)
    }

    pub fn by_shortcut(&self, key: &str) -> Option<&CommandSpec> {
        let &(_, slot) = self.bindings.iter().find(|(binding, _)| binding.eq_ignore_ascii_case(key))?;
        self.entries.get(slot)
    }

    pub fn all(&self) -> &[CommandSpec] {
        self.entries.as_ref()
    }

    pub fn describe(&self) -> Value {
        self.entries.iter().map(CommandSpec::public_fields).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_and_dispatch_keep_their_independent_order() {
        let spec = CommandSpec::new("action", "First", "Test", |_, _| Ok(Value::Null));
        let second = CommandSpec { label: "Second", ..spec.clone() };
        let catalog = Registry::new(vec![spec.key("X / Alt+Y"), second.pure().key("Alt+Y")]);
        assert_eq!(catalog.get("action").unwrap().label, "Second");
        assert_eq!(catalog.by_shortcut("alt+y").unwrap().label, "First");
        assert!(catalog.by_shortcut("Y").is_none());
        let view = catalog.describe();
        assert_eq!(view[0]["shortcut"], "X / Alt+Y");
        assert_eq!(view[1]["mutates"], false);
        assert_eq!(view[0].as_object().unwrap().len(), 6);
    }
}
