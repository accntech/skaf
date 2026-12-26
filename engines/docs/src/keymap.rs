//! Shortcut preferences for the Docs command registry.

mod chord;
mod overrides;

use std::collections::{BTreeMap, HashMap};

use chord::Press;
pub(crate) use chord::{Binding, Chord};
pub use overrides::Overrides;
use overrides::{MAX_COMMANDS, MAX_ID, MAX_KEYS};
use serde_json::Value;

use crate::Registry;

#[derive(Debug, thiserror::Error)]
pub(crate) enum AssignError {
    #[error("unknown command")]
    UnknownCommand,
    #[error("{0} is reserved by the system")]
    Reserved(String),
    #[error("more than {MAX_KEYS} bindings")]
    TooMany,
    #[error("unknown scope {0}")]
    UnknownScope(String),
    #[error("more than {MAX_COMMANDS} changed commands")]
    Full,
    #[error("{0} cannot be held")]
    NotHoldable(String),
}

struct CommandKeys {
    id: &'static str,
    defaults: Vec<Binding>,
    active: Vec<Binding>,
}

/// The catalog in registration order, plus the shortcuts active in this session.
pub(crate) struct Keymap {
    commands: Vec<CommandKeys>,
    by_id: HashMap<&'static str, usize>,
    overrides: Overrides,
    mac: bool,
    reserved: Option<Chord>,
}

fn native_mac() -> bool {
    cfg!(target_os = "macos")
}

fn usable(binding: &Binding, mac: bool, reserved: Option<Chord>) -> bool {
    binding.scope.is_none() && (binding.press != Press::Hold || binding.chord.holdable()) && reserved != Some(binding.chord.effective(mac))
}

fn compile<'a>(texts: impl Iterator<Item = &'a str>, mac: bool, reserved: Option<Chord>) -> Vec<Binding> {
    let mut bindings: Vec<Binding> = Vec::new();
    for binding in texts.filter_map(|text| Binding::parse(text).ok()).filter(|binding| usable(binding, mac, reserved)) {
        if !bindings.iter().any(|prior| prior.matches(&binding, mac)) {
            bindings.push(binding);
            if bindings.len() == MAX_KEYS {
                break;
            }
        }
    }
    bindings
}

pub(crate) fn registry_keymap(registry: &Registry, overrides: &Overrides) -> Keymap {
    Keymap::new(registry, overrides.clone(), native_mac())
}

impl Keymap {
    fn new(registry: &Registry, overrides: Overrides, mac: bool) -> Self {
        let reserved = if mac { None } else { Chord::parse("Alt+Q").ok() };
        let mut by_id = HashMap::new();
        let mut commands = Vec::new();
        for cmd in registry.all() {
            if commands.len() == MAX_COMMANDS {
                break;
            }
            if cmd.id.len() > MAX_ID || by_id.contains_key(cmd.id) {
                continue;
            }
            let defaults = compile(cmd.shortcut.split(" / "), mac, reserved);
            let active = match overrides.get(cmd.id) {
                Some([]) => Vec::new(),
                Some(texts) => {
                    let loaded = compile(texts.iter().map(String::as_str), mac, reserved);
                    if loaded.is_empty() { defaults.clone() } else { loaded }
                }
                None => defaults.clone(),
            };
            by_id.insert(cmd.id, commands.len());
            commands.push(CommandKeys { id: cmd.id, defaults, active });
        }
        Self { commands, by_id, overrides, mac, reserved }
    }

    pub(crate) fn into_overrides(self) -> Overrides {
        self.overrides
    }

    pub(crate) fn reset_all(&mut self) {
        self.overrides.clear();
        for item in &mut self.commands {
            item.active.clone_from(&item.defaults);
        }
    }

    pub(crate) fn bindings(&self, id: &str) -> Vec<Binding> {
        let Some(&index) = self.by_id.get(id) else {
            return Vec::new();
        };
        self.commands[index].active.iter().filter(|b| b.press != Press::Hold).cloned().collect()
    }

    pub(crate) fn holder(&self, chord: &Chord) -> Option<&'static str> {
        let effective = chord.effective(self.mac);
        if self.reserved == Some(effective) {
            return None;
        }
        self.commands
            .iter()
            .find_map(|entry| entry.active.iter().any(|b| b.press == Press::Once && b.chord.effective(self.mac) == effective).then_some(entry.id))
    }

    pub(crate) fn assign(&mut self, id: &str, binding: Binding) -> Result<Option<&'static str>, AssignError> {
        let index = *self.by_id.get(id).ok_or(AssignError::UnknownCommand)?;
        if let Some(scope) = binding.scope.as_ref() {
            return Err(AssignError::UnknownScope(scope.clone()));
        }
        if binding.press == Press::Hold && !binding.chord.holdable() {
            return Err(AssignError::NotHoldable(binding.text()));
        }
        if self.reserved == Some(binding.chord.effective(self.mac)) {
            return Err(AssignError::Reserved(binding.text()));
        }

        let mut own = self.commands[index].active.clone();
        if own.iter().any(|existing| existing.matches(&binding, self.mac)) {
            return Ok(None);
        }
        if own.len() == MAX_KEYS {
            return Err(AssignError::TooMany);
        }
        own.push(binding.clone());

        let mut changes = Vec::new();
        let mut replaced = None;
        for (other, command) in self.commands.iter().enumerate() {
            if other == index || !command.active.iter().any(|existing| existing.matches(&binding, self.mac)) {
                continue;
            }
            replaced.get_or_insert(command.id);
            let keep = command.active.iter().filter(|existing| !existing.matches(&binding, self.mac)).cloned().collect();
            changes.push((other, keep));
        }
        changes.push((index, own));
        self.apply(changes)?;
        Ok(replaced)
    }

    pub(crate) fn remove(&mut self, id: &str, binding: &Binding) -> bool {
        let Some(&index) = self.by_id.get(id) else {
            return false;
        };
        let active = &self.commands[index].active;
        let keep: Vec<_> = active.iter().filter(|existing| !existing.matches(binding, self.mac)).cloned().collect();
        keep.len() != active.len() && self.apply(vec![(index, keep)]).is_ok()
    }

    fn apply(&mut self, changes: Vec<(usize, Vec<Binding>)>) -> Result<(), AssignError> {
        let mut count = self.overrides.len();
        let mut updates = Vec::with_capacity(changes.len());
        for (index, bindings) in changes {
            let command = &self.commands[index];
            let previous = self.overrides.get(command.id);
            let same = command.defaults.len() == bindings.len() && command.defaults.iter().zip(&bindings).all(|(a, b)| a.matches(b, self.mac));
            let mut texts: Vec<_> = bindings.iter().map(Binding::text).collect();
            if !texts.is_empty()
                && let Some(previous) = previous
            {
                texts.extend(
                    previous
                        .iter()
                        .filter(|text| Binding::parse(text).map_or(true, |binding| !usable(&binding, self.mac, self.reserved)))
                        .take(MAX_KEYS - bindings.len())
                        .cloned(),
                );
            }
            let entry = (!same || texts.len() != bindings.len()).then_some(texts);
            count = count - usize::from(previous.is_some()) + usize::from(entry.is_some());
            updates.push((index, bindings, entry));
        }
        if count > MAX_COMMANDS {
            return Err(AssignError::Full);
        }
        // Free slots first so a full map can still replace one preference with another.
        for (index, _, _) in &updates {
            self.overrides.remove(self.commands[*index].id);
        }
        for (index, bindings, entry) in updates {
            let command = &mut self.commands[index];
            command.active = bindings;
            if let Some(texts) = entry {
                self.overrides.insert(command.id, texts);
            }
        }
        Ok(())
    }
}

type LegacyKeys = Vec<(Chord, String)>;

/// Translate old preferences containing separate assigned and removed keys.
pub fn overrides_from_legacy(registry: &Registry, saved: &Value) -> Overrides {
    let mac = native_mac();
    let mut original = BTreeMap::<&str, LegacyKeys>::new();
    let mut owners = HashMap::new();
    for cmd in registry.all() {
        let mut shortcuts = Vec::new();
        for text in cmd.shortcut.split(" / ") {
            if let Ok(chord) = Chord::parse(text) {
                let effective = chord.effective(mac);
                owners.entry(effective).or_insert(cmd.id);
                shortcuts.push((effective, text.to_owned()));
            }
        }
        original.entry(cmd.id).or_insert(shortcuts);
    }

    let decode = |text: &str| (text.len() <= 48).then(|| Chord::parse(text.trim()).ok()).flatten();
    let mut pending = BTreeMap::<&str, LegacyKeys>::new();
    for item in saved.get("removed").and_then(Value::as_array).into_iter().flatten().take(2000) {
        let Some(key) = item.as_str().and_then(decode).map(|c| c.effective(mac)) else { continue };
        if let Some(&id) = owners.get(&key) {
            pending.entry(id).or_insert_with(|| original[id].clone()).retain(|(c, _)| *c != key);
        }
    }
    if let Some(assigned) = saved.get("assigned").and_then(Value::as_object) {
        for (text, id) in assigned.iter().take(2000) {
            let Some(id) = id.as_str().filter(|id| !id.is_empty() && id.len() <= 128 && original.contains_key(id)) else { continue };
            let Some(chord) = decode(text) else { continue };
            let effective = chord.effective(mac);
            if let Some(&previous) = owners.get(&effective)
                && previous != id
            {
                pending.entry(previous).or_insert_with(|| original[previous].clone()).retain(|(c, _)| *c != effective);
            }
            let keys = pending.entry(id).or_insert_with(|| original[id].clone());
            if !keys.iter().any(|(c, _)| *c == effective) {
                keys.push((effective, chord.portable()));
            }
        }
    }

    let mut overrides = Overrides::new();
    for (id, keys) in pending {
        if !keys.iter().map(|k| k.0).eq(original[id].iter().map(|k| k.0)) {
            overrides.insert(id, keys.into_iter().map(|(_, text)| text).collect());
        }
    }
    overrides
}

#[cfg(test)]
mod tests;
