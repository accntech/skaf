//! Saved ribbon tabs, custom groups and Quick Access Toolbar entries.

use std::{borrow::Cow, collections::HashSet, sync::LazyLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Registry;

/// Defaults follow the Skaf writing workflow. Start with file and editing
/// tools, set up the page before styling it, keep research tools together,
/// then review and distribute. Viewing and support tools finish the list.
pub const TABS: [&str; 13] =
    ["File", "Home", "Insert", "Draw", "Layout", "Design", "References", "Citations", "Review", "Mailings", "View", "Developer", "Help"];

/// Alphabetical inventory of labels reserved for host contextual controls.
/// These entries do not participate in the saved primary tab order.
pub const CONTEXTUAL_TABS: [&str; 7] =
    ["Chart Design", "Equation", "Picture Format", "Shape Format", "SmartArt Design", "Table Design", "Table Layout"];
pub const DEFAULT_QAT: [&str; 3] = ["file.save", "edit.undo", "edit.redo"];

const TAB_LIMIT: usize = 64;
const GROUP_LIMIT: usize = 64;
const COMMAND_LIMIT: usize = 200;
const NAME_LIMIT: usize = 64;
const ID_LIMIT: usize = 128;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TabEntry {
    pub name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<CustomGroup>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CustomGroup<Name = String, Commands = Vec<String>> {
    #[serde(rename = "name")]
    label: GroupLabel<Name>,
    pub commands: Commands,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
struct GroupLabel<Name>(Name);

impl<Name, Commands> CustomGroup<Name, Commands> {
    fn new(name: Name, commands: Commands) -> Self {
        Self { label: GroupLabel(name), commands }
    }

    pub fn name(&self) -> &Name {
        &self.label.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RibbonLayout<Tabs = Vec<TabEntry>, Toolbar = Vec<String>> {
    #[serde(rename = "tabs", skip_serializing_if = "Option::is_none")]
    overrides: Option<Tabs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qat: Option<Toolbar>,
}

fn builtin(name: &str) -> TabEntry {
    TabEntry { name: name.into(), custom: false, hidden: false, groups: Vec::new() }
}

static DEFAULT_TABS: LazyLock<[TabEntry; TABS.len() - 1]> = LazyLock::new(|| std::array::from_fn(|i| builtin(TABS[i + 1])));

fn list<'a>(object: &'a Value, key: &str) -> Option<&'a [Value]> {
    object.get(key)?.as_array().map(Vec::as_slice)
}

fn user_name(input: &str) -> Option<String> {
    let mut content: String = input.trim().chars().filter(|c| !c.is_control()).take(NAME_LIMIT).collect();
    content.truncate(content.trim_end().len());
    let first = content.len() - content.trim_start().len();
    if first != 0 {
        content.drain(..first);
    }
    (!content.is_empty()).then_some(content)
}

fn name_from(value: &Value) -> Option<String> {
    user_name(value.get("name")?.as_str()?)
}

fn reserved(lowercase: &str) -> bool {
    TABS.iter().chain(&CONTEXTUAL_TABS).any(|name| name.eq_ignore_ascii_case(lowercase))
}

fn read_commands(values: &[Value]) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .iter()
        .take(COMMAND_LIMIT)
        .filter_map(Value::as_str)
        .filter(|&id| !id.is_empty() && id.len() <= ID_LIMIT && seen.insert(id))
        .map(str::to_owned)
        .collect()
}

fn read_groups(tab: &Value) -> Vec<CustomGroup> {
    let mut seen = HashSet::new();
    list(tab, "groups")
        .unwrap_or_default()
        .iter()
        .take(GROUP_LIMIT)
        .filter_map(|group| {
            let name = name_from(group)?;
            if !seen.insert(name.to_lowercase()) {
                return None;
            }
            Some(CustomGroup::new(name, read_commands(list(group, "commands").unwrap_or_default())))
        })
        .collect()
}

fn read_tabs(saved: &[Value]) -> Vec<TabEntry> {
    let mut custom_names = HashSet::new();
    let mut present = 0u16;
    let mut entries = Vec::new();
    for value in saved.iter().take(TAB_LIMIT) {
        let Some(name) = name_from(value) else { continue };
        let custom = value["custom"].as_bool().unwrap_or(false);
        let ordinal = if custom {
            if custom_names.len() >= TAB_LIMIT - DEFAULT_TABS.len() {
                continue;
            }
            let key = name.to_lowercase();
            if reserved(&key) || !custom_names.insert(key) {
                continue;
            }
            None
        } else {
            let Some(ordinal) = TABS[1..].iter().position(|label| *label == name) else { continue };
            let flag = 1 << ordinal;
            if present & flag != 0 {
                continue;
            }
            present |= flag;
            Some(ordinal)
        };
        let hidden = value["hidden"].as_bool().unwrap_or(false);
        entries.push((ordinal, TabEntry { name, custom, hidden, groups: read_groups(value) }));
    }
    if entries.is_empty() {
        return Vec::new();
    }
    // A saved built-in anchors the missing built-ins that normally follow
    // it. Emit these runs as their anchors are encountered in saved order.
    // The run before the first saved built-in uses the head of the list.
    let mut result = Vec::with_capacity(DEFAULT_TABS.len() + custom_names.len());
    let append_run = |result: &mut Vec<TabEntry>, from: usize| {
        for (ordinal, tab) in DEFAULT_TABS.iter().enumerate().skip(from) {
            if present & (1 << ordinal) != 0 {
                break;
            }
            result.push(tab.clone());
        }
    };
    append_run(&mut result, 0);
    for (ordinal, tab) in entries {
        result.push(tab);
        if let Some(ordinal) = ordinal {
            append_run(&mut result, ordinal + 1);
        }
    }
    result
}

fn available_name(base: &str, mut occupied: impl FnMut(&str) -> bool) -> String {
    if !occupied(base) {
        return base.to_owned();
    }
    // There can be at most 64 user entries plus the reserved tab names.
    for index in 2..=TAB_LIMIT + TABS.len() + CONTEXTUAL_TABS.len() + 2 {
        let suffix = format!(" {index}");
        let end = base.char_indices().nth(NAME_LIMIT - suffix.len()).map_or(base.len(), |(i, _)| i);
        let name = format!("{}{suffix}", base[..end].trim_end());
        if !occupied(&name) {
            return name;
        }
    }
    base.to_owned()
}

fn lookup<T>(entries: &[T], name: &str, key: impl Fn(&T) -> &str) -> Option<usize> {
    entries.iter().position(|item| key(item) == name)
}

fn reorder<T>(entries: &mut [T], at: usize, step: i64) {
    let wanted = (at as i64).saturating_add(step).clamp(0, entries.len().saturating_sub(1) as i64) as usize;
    if wanted > at {
        entries[at..=wanted].rotate_left(1);
    } else if wanted < at {
        entries[wanted..=at].rotate_right(1);
    }
}

fn group_command(group: &CustomGroup, id: &str) -> Result<usize, String> {
    lookup(&group.commands, id, String::as_str).ok_or_else(|| format!("`{}` doesn't have `{id:.128}`", group.name()))
}

impl RibbonLayout {
    pub fn from_value(saved: &Value) -> Self {
        let tabs = read_tabs(list(saved, "tabs").unwrap_or_default());
        let mut settings = Self { overrides: (!tabs.is_empty()).then_some(tabs), qat: list(saved, "qat").map(read_commands) };
        settings.compact();
        settings
    }

    pub fn tabs(&self) -> Cow<'_, [TabEntry]> {
        Cow::Borrowed(self.overrides.as_deref().unwrap_or(DEFAULT_TABS.as_slice()))
    }

    pub fn ribbon_is_default(&self) -> bool {
        self.overrides.is_none()
    }

    pub fn qat(&self) -> Vec<&str> {
        self.qat.as_ref().map_or_else(|| DEFAULT_QAT.to_vec(), |custom| custom.iter().map(String::as_str).collect())
    }

    pub fn retain_known(&mut self, registry: &Registry) {
        let known = |id: &String| registry.get(id).is_some();
        for group in self.overrides.iter_mut().flatten().flat_map(|entry| &mut entry.groups) {
            group.commands.retain(known);
        }
        if let Some(toolbar) = &mut self.qat {
            toolbar.retain(known);
        }
    }

    fn compact(&mut self) {
        if self.overrides.as_ref().is_some_and(|tabs| tabs.is_empty() || *tabs == *DEFAULT_TABS) {
            self.overrides = None;
        }
    }

    fn tabs_mut(&mut self) -> &mut Vec<TabEntry> {
        self.overrides.get_or_insert_with(|| DEFAULT_TABS.to_vec())
    }

    fn tab_position(&self, name: &str) -> Result<usize, String> {
        lookup(&self.tabs(), name, |entry| &entry.name).ok_or_else(|| format!("no tab `{name:.64}`"))
    }

    fn group_position(&self, tab: usize, name: &str) -> Result<usize, String> {
        let tabs = self.tabs();
        let entry = &tabs[tab];
        lookup(&entry.groups, name, |group| group.name()).ok_or_else(|| format!("tab `{}` has no custom group `{name:.64}`", entry.name))
    }

    pub fn set_hidden(&mut self, name: &str, hidden: bool) -> Result<(), String> {
        let index = self.tab_position(name)?;
        if self.tabs()[index].hidden != hidden {
            self.tabs_mut()[index].hidden = hidden;
            self.compact();
        }
        Ok(())
    }

    pub fn new_tab(&mut self, name: Option<&str>, after: Option<&str>) -> Result<String, String> {
        let name = user_name(name.unwrap_or("New Tab")).ok_or("a tab needs a name")?;
        let tabs = self.tabs();
        if tabs.len() >= TAB_LIMIT {
            return Err("too many tabs".into());
        }
        let index = match after {
            Some(name) => self.tab_position(name)? + 1,
            None => tabs.len(),
        };
        let taken: HashSet<_> = tabs.iter().map(|tab| tab.name.to_lowercase()).collect();
        let label = available_name(&name, |name| {
            let lower = name.to_lowercase();
            reserved(&lower) || taken.contains(&lower)
        });
        let group = CustomGroup::new("New Group".into(), Vec::new());
        self.tabs_mut().insert(index, TabEntry { name: label.clone(), custom: true, hidden: false, groups: vec![group] });
        Ok(label)
    }

    pub fn new_group(&mut self, tab: &str, label: Option<&str>) -> Result<String, String> {
        let name = user_name(label.unwrap_or("New Group")).ok_or("a group needs a name")?;
        let index = self.tab_position(tab)?;
        let tabs = self.tabs();
        let groups = &tabs[index].groups;
        if groups.len() >= GROUP_LIMIT {
            return Err("This tab has reached its group limit".into());
        }
        let taken: HashSet<_> = groups.iter().map(|group| group.name().to_lowercase()).collect();
        let label = available_name(&name, |candidate| taken.contains(&candidate.to_lowercase()));
        self.tabs_mut()[index].groups.push(CustomGroup::new(label.clone(), Vec::new()));
        Ok(label)
    }

    pub fn add(&mut self, registry: &Registry, tab: &str, group: &str, id: &str, after: Option<&str>) -> Result<bool, String> {
        if registry.get(id).is_none() {
            return Err(format!("unknown command `{id:.128}`"));
        }
        let tab = self.tab_position(tab)?;
        let group = self.group_position(tab, group)?;
        let commands = &mut self.tabs_mut()[tab].groups[group].commands;
        if commands.iter().any(|current| current == id) {
            return Ok(false);
        }
        if commands.len() == COMMAND_LIMIT {
            return Err("This group has reached its command limit".into());
        }
        let at = after.and_then(|id| lookup(commands, id, String::as_str)).map_or(commands.len(), |i| i + 1);
        commands.insert(at, id.into());
        Ok(true)
    }

    pub fn remove(&mut self, tab: &str, group: Option<&str>, command: Option<&str>) -> Result<(), String> {
        let t = self.tab_position(tab)?;
        if let Some(name) = group {
            let g = self.group_position(t, name)?;
            let groups = &mut self.tabs_mut()[t].groups;
            if let Some(id) = command {
                let slot = group_command(&groups[g], id)?;
                groups[g].commands.remove(slot);
            } else {
                groups.remove(g);
            }
        } else if self.tabs()[t].custom {
            self.tabs_mut().remove(t);
        } else {
            return Err(format!("`{tab:.64}` is a built-in tab: hide it instead"));
        }
        self.compact();
        Ok(())
    }

    pub fn rename(&mut self, tab: &str, group: Option<&str>, to: &str) -> Result<String, String> {
        let name = user_name(to).ok_or("the new name is empty")?;
        let key = name.to_lowercase();
        let tab_index = self.tab_position(tab)?;
        if let Some(group) = group {
            let index = self.group_position(tab_index, group)?;
            let groups = &mut self.tabs_mut()[tab_index].groups;
            if groups.iter().enumerate().any(|(i, item)| i != index && item.name().to_lowercase() == key) {
                return Err(format!("`{tab:.64}` already has a group named `{name}`"));
            }
            groups[index].label.0.clone_from(&name);
        } else {
            let tabs = self.tabs();
            if !tabs[tab_index].custom {
                return Err(format!("`{tab:.64}` is a built-in tab and keeps its name"));
            }
            if reserved(&key) || tabs.iter().enumerate().any(|(i, item)| i != tab_index && item.name.to_lowercase() == key) {
                return Err(format!("there is already a tab named `{name}`"));
            }
            self.tabs_mut()[tab_index].name.clone_from(&name);
        }
        Ok(name)
    }

    pub fn move_by(&mut self, tab: &str, group: Option<&str>, command: Option<&str>, by: i64) -> Result<(), String> {
        let index = self.tab_position(tab)?;
        if let Some(group) = group {
            let position = self.group_position(index, group)?;
            let groups = &mut self.tabs_mut()[index].groups;
            if let Some(command) = command {
                let item = group_command(&groups[position], command)?;
                reorder(&mut groups[position].commands, item, by);
            } else {
                reorder(groups, position, by);
            }
        } else {
            reorder(self.tabs_mut(), index, by);
            self.compact();
        }
        Ok(())
    }

    pub fn reset_ribbon(&mut self) {
        self.overrides = None;
    }

    pub fn reset_qat(&mut self) {
        self.qat = None;
    }

    fn toolbar_position(&self, name: &str) -> Option<usize> {
        if let Some(toolbar) = &self.qat { lookup(toolbar, name, String::as_str) } else { DEFAULT_QAT.iter().position(|&id| id == name) }
    }

    fn toolbar_mut(&mut self) -> &mut Vec<String> {
        self.qat.get_or_insert_with(|| DEFAULT_QAT.into_iter().map(str::to_owned).collect())
    }

    pub fn qat_add(&mut self, registry: &Registry, id: &str, after: Option<&str>) -> Result<bool, String> {
        if registry.get(id).is_none() {
            return Err(format!("unknown command `{id:.128}`"));
        }
        if self.toolbar_position(id).is_some() {
            return Ok(false);
        }
        let length = self.qat.as_ref().map_or(DEFAULT_QAT.len(), Vec::len);
        if length >= COMMAND_LIMIT {
            return Err("Remove a shortcut before adding another to the Quick Access Toolbar".into());
        }
        let position = after.and_then(|name| self.toolbar_position(name)).map_or(length, |found| found + 1);
        self.toolbar_mut().insert(position, id.to_owned());
        Ok(true)
    }

    pub fn qat_remove(&mut self, id: &str) -> bool {
        self.toolbar_position(id).is_some_and(|index| {
            self.toolbar_mut().remove(index);
            true
        })
    }

    pub fn qat_move(&mut self, id: &str, by: i64) -> Result<(), String> {
        let at = self.toolbar_position(id).ok_or_else(|| format!("`{id:.128}` isn't on the Quick Access Toolbar"))?;
        reorder(self.toolbar_mut(), at, by);
        Ok(())
    }
}

impl<'de> Deserialize<'de> for RibbonLayout {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Value::deserialize(deserializer).map(|raw| Self::from_value(&raw))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use skaf_docs_model::Document;

    use super::*;

    #[test]
    fn citations_tab_is_available_under_its_neutral_label() {
        let ribbon = RibbonLayout::default();
        let tabs = ribbon.tabs();
        let citations = tabs.iter().find(|tab| tab.name == "Citations").unwrap();
        assert!(!citations.custom);
        assert!(tabs.iter().all(|tab| tab.name != "Zotero"));
        assert!(TABS.contains(&citations.name.as_str()));
        assert!(!TABS.contains(&"Zotero"));
    }

    const CUSTOMIZE: &str = "tools.customizeRibbon";

    #[test]
    fn editing_a_ribbon_does_not_request_a_dialog() {
        let mut session = crate::Session::new(Document::new());
        let initial = session.run(CUSTOMIZE, &json!({})).unwrap();
        assert_eq!(session.ui_requests.pop(), Some(json!({"open":"customizeRibbon"})));
        let answer = session
            .run(
                CUSTOMIZE,
                &json!({
                    "newGroup":{"tab":"Layout","name":"Inspection"},
                    "add":{"tab":"Layout","group":"Inspection","command":"edit.copy"},
                    "qatAdd":"format.italic", "qatRemove":"file.save",
                }),
            )
            .unwrap();
        let layout = answer["tabs"].as_array().unwrap().iter().find(|t| t["name"] == "Layout").unwrap();
        assert_eq!(layout["groups"][0]["commands"], json!(["edit.copy"]));
        assert_eq!(answer["qat"], json!(["edit.undo", "edit.redo", "format.italic"]));
        let reply = session
            .run(
                CUSTOMIZE,
                &json!({
                    "newTab":{"after":"View","name":"Proofs"},
                    "add":{"tab":"Proofs","group":"New Group","command":"format.italic"},
                    "rename":{"tab":"Proofs","to":"Manuscript"},
                    "move":{"tab":"Manuscript","by":-100},
                    "hide":"Design"
                }),
            )
            .unwrap();
        let tabs = reply["tabs"].as_array().unwrap();
        assert_eq!(tabs[0]["name"], "Manuscript");
        assert_eq!(tabs[0]["groups"][0]["commands"], json!(["format.italic"]));
        assert!(tabs.iter().any(|t| t["name"] == "Design" && t["hidden"] == true));
        assert_eq!(session.run(CUSTOMIZE, &json!({"reset":true})).unwrap(), initial);
        assert_eq!(session.ribbon, RibbonLayout::default());
        assert!(session.ui_requests.is_empty());
    }

    #[test]
    fn invalid_customizations_leave_saved_preferences_alone() {
        let mut session = crate::Session::new(Document::new());
        session.run(CUSTOMIZE, &json!({"newTab":{"name":"Invoices"}})).unwrap();
        let baseline = session.ribbon.clone();
        for request in [
            json!({"move":{"tab":"Finance","by":-2}}),
            json!({"rename":{"tab":"Invoices","to":"hOmE"}}),
            json!({"remove":{"tab":"Layout"}}),
            json!({"add":{"tab":"Invoices","group":"New Group","command":"finance.unknown"}}),
            json!({"rename":{"tab":"Insert","to":"Insertions"}}),
        ] {
            assert!(session.run(CUSTOMIZE, &request).is_err(), "{request}");
            assert_eq!(session.ribbon, baseline);
            assert!(session.ui_requests.is_empty());
        }
    }

    #[test]
    fn saved_layouts_round_trip_and_junk_is_ignored() {
        let registry = crate::cmd::registry();
        let mut original = RibbonLayout::default();
        let name = original.new_tab(None, None).unwrap();
        original.add(&registry, &name, "New Group", "format.italic", None).unwrap();
        original.set_hidden("Mailings", true).unwrap();
        original.qat_add(&registry, "edit.repeat", None).unwrap();
        let wire = serde_json::to_string(&original).unwrap();
        assert_eq!(serde_json::from_str::<RibbonLayout>(&wire).unwrap(), original);

        let custom = json!({"name":"Mine", "custom":true, "hidden":"bool expected", "groups":{"bad":true}});
        let home = json!({"name":"Home","groups":[{"name":"G","commands":["format.bold","missing",7,"format.bold"]}]});
        let trash =
            [home, json!({"name":"Home"}), json!({"name":"Unknown"}), json!({"name":"Review","custom":true}), json!({"name":"  "}), custom, json!(5)];
        let mut decoded: RibbonLayout = serde_json::from_value(json!({"tabs":trash,"qat":["edit.undo","missing",3,"edit.undo"]})).unwrap();
        decoded.retain_known(&registry);
        let tabs = decoded.tabs();
        assert_eq!(tabs.len(), TABS.len());
        assert_eq!(tabs[0].groups[0].commands, ["format.bold"]);
        let custom = tabs.last().unwrap();
        assert_eq!((&*custom.name, custom.custom, custom.hidden), ("Mine", true, false));
        assert_eq!(decoded.qat(), ["edit.undo"]);
        for invalid in [Value::Null, json!(9), json!("stray"), json!({"tabs": {"wrong":"shape"}, "qat":"file.save"})] {
            assert_eq!(serde_json::from_value::<RibbonLayout>(invalid).unwrap(), RibbonLayout::default());
        }
    }

    #[test]
    fn upgrading_a_reordered_ribbon_inserts_new_tabs_next_to_their_saved_anchors() {
        let saved = json!({"tabs":[{
            "name":"View", "hidden":true
        }, {"name":"Work", "custom":true}, {"name":"Home"},
        {"name":"home", "custom":true}, {"name":"Work", "custom":true}]});
        let ribbon = RibbonLayout::from_value(&saved);
        let tabs = ribbon.tabs();
        let names: Vec<_> = tabs.iter().map(|tab| tab.name.as_str()).collect();
        assert_eq!(
            names,
            ["View", "Developer", "Help", "Work", "Home", "Insert", "Draw", "Layout", "Design", "References", "Citations", "Review", "Mailings"]
        );
        assert!(tabs[0].hidden);
    }

    #[test]
    fn skaf_default_groups_leave_explicit_saved_order_and_contextual_names_intact() {
        let tabs = RibbonLayout::default();
        let names: Vec<_> = tabs.tabs().iter().map(|tab| tab.name.clone()).collect();
        assert!(names.windows(2).any(|pair| pair == ["Layout", "Design"]));
        assert!(names.windows(2).any(|pair| pair == ["References", "Citations"]));
        assert!(names.windows(2).any(|pair| pair == ["Review", "Mailings"]));
        assert!(CONTEXTUAL_TABS.is_sorted());

        let mut previous = names;
        previous.reverse();
        let saved_entries: Vec<_> = previous.iter().map(|name| json!({"name":name,"hidden":name == "Home"})).collect();
        let mut saved = RibbonLayout::from_value(&json!({"tabs":saved_entries}));
        let loaded: Vec<_> = saved.tabs().iter().map(|tab| tab.name.clone()).collect();
        assert_eq!(loaded, previous);
        assert!(saved.tabs().iter().any(|tab| tab.name == "Home" && tab.hidden));
        let custom = saved.new_tab(Some("table layout"), None).unwrap();
        assert_ne!(custom, "table layout");
    }

    #[test]
    fn duplicate_names_stay_unique_at_the_length_limit() {
        let mut settings = RibbonLayout::default();
        let long = "é".repeat(NAME_LIMIT);
        let first = settings.new_tab(Some(&long), None).unwrap();
        let second = settings.new_tab(Some(&long), None).unwrap();
        assert_ne!(first, second);
        assert!(second.ends_with(" 2"));
        assert_eq!(second.chars().count(), NAME_LIMIT);
        let read_back: RibbonLayout = serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(read_back, settings);
    }
}
