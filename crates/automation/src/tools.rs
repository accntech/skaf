//! Baya PDF automation registry. Tool descriptions and wire schemas live in catalog.tsv.
//! Each input schema is decoded once, on first access to that tool.
use crate::ToolError;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{LazyLock, OnceLock},
};

#[derive(Clone, Debug)]
pub struct ToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// JSON Schema (draft 2020-12 subset) for the arguments object.
    pub input_schema: Value,
    /// Does not change any document or file.
    pub read_only: bool,
    /// May remove content or overwrite files.
    pub destructive: bool,
    pub command: Option<&'static str>,
}

struct Spec {
    name: &'static str,
    title: &'static str,
    access: &'static str,
    command: Option<&'static str>,
    description: &'static str,
    schema: &'static str,
    cached: OnceLock<Option<ToolDef>>,
}
impl Spec {
    fn parse(line: &'static str) -> Option<Self> {
        let mut fields = line.splitn(6, '\t');
        let (name, title, access, command, description, schema) =
            (fields.next()?, fields.next()?, fields.next()?, fields.next()?, fields.next()?, fields.next()?);
        if !matches!(access, "read" | "edit" | "destructive") {
            return None;
        }
        Some(Self { name, title, access, description, schema, command: (!command.is_empty()).then_some(command), cached: OnceLock::new() })
    }
    fn definition(&self) -> Option<&ToolDef> {
        self.cached
            .get_or_init(|| {
                let mut schema: Value = serde_json::from_str(self.schema).ok()?;
                // Keep these two policy values tied to the running engine.
                match self.name {
                    "redact_mark" => {
                        schema["properties"]["pattern"]["enum"] = baya_pdf_engine::REDACT_PATTERNS.iter().map(|p| Value::from(p.id())).collect()
                    }
                    "sign_id_create" => {
                        schema["properties"]["password"]["minLength"] = Value::from(baya_pdf_engine::sign::pkcs12::MIN_PASSWORD_CHARS)
                    }
                    _ => {}
                }
                Some(ToolDef {
                    name: self.name,
                    title: self.title,
                    command: self.command,
                    description: self.description,
                    input_schema: schema,
                    read_only: self.access == "read",
                    destructive: self.access == "destructive",
                })
            })
            .as_ref()
    }
}
struct Catalog {
    entries: Vec<Spec>,
    by_name: HashMap<&'static str, usize>,
    commands: HashMap<&'static str, &'static str>,
}
const SOURCE: &str = include_str!("catalog.tsv");
const MORE_COMMANDS: &[(&str, &str, &str)] = &[("edit.header_footer.update", "doc_header_footer", "update")];
static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let entries: Vec<_> = SOURCE.lines().skip(1).filter_map(Spec::parse).collect();
    let mut commands = HashMap::new();
    let mut by_name = HashMap::with_capacity(entries.len());
    for (i, tool) in entries.iter().enumerate() {
        by_name.insert(tool.name, i);
        if let Some(cmd) = tool.command {
            commands.entry(cmd).or_insert(tool.name);
        }
    }
    for &(cmd, name, _) in MORE_COMMANDS {
        commands.entry(cmd).or_insert(name);
    }
    Catalog { entries, by_name, commands }
});
pub fn tools() -> Vec<ToolDef> {
    CATALOG.entries.iter().filter_map(Spec::definition).cloned().collect()
}
pub(crate) fn find(name: &str) -> Option<&'static ToolDef> {
    CATALOG.entries.get(*CATALOG.by_name.get(name)?)?.definition()
}
pub(crate) fn tool_for_command(id: &str) -> Option<&'static str> {
    CATALOG.commands.get(id).copied()
}
pub(crate) fn command_needs(id: &str) -> Option<&'static str> {
    MORE_COMMANDS.iter().find_map(|&(key, _, argument)| (id == key).then_some(argument))
}
pub(crate) fn check_args(def: &ToolDef, args: &Value) -> Result<(), ToolError> {
    let invalid = ToolError::InvalidArgs;
    let fields = args.as_object().ok_or_else(|| invalid("arguments must be a JSON object".into()))?;
    let name = def.name;
    let valid = &def.input_schema["properties"];
    for key in fields.keys() {
        if valid.get(key).is_none() {
            let known = valid.as_object().into_iter().flat_map(|o| o.keys()).map(String::as_str).collect::<Vec<_>>().join(", ");
            return Err(invalid(format!("{name}: unknown argument {key:?} (expected: {known})")));
        }
    }
    if let Some(required) = def.input_schema["required"].as_array() {
        for key in required.iter().filter_map(Value::as_str) {
            if args[key].is_null() {
                return Err(invalid(format!("{name}: missing argument {key}")));
            }
        }
    }
    Ok(())
}
#[cfg(test)]
static TOOLS: LazyLock<Vec<ToolDef>> = LazyLock::new(tools);
#[test]
fn catalog_has_unique_names_and_complete_schemas() {
    let count = SOURCE.lines().count() - 1;
    assert_eq!(CATALOG.by_name.len(), count);
    assert_eq!(TOOLS.len(), count);
    for spec in TOOLS.iter() {
        assert!(spec.input_schema["properties"].is_object(), "{}", spec.name);
        if let Some(author) = spec.input_schema["properties"].get("author") {
            assert_eq!(author["default"], "User", "{}", spec.name);
            assert_eq!(author["default"], crate::comments::DEFAULT_AUTHOR);
            assert!(spec.description.contains("\"User\""), "{}", spec.name);
        }
        if matches!(spec.name, "doc_print" | "sign_document") {
            assert!(spec.description.contains("\"User\""), "{}", spec.name);
        }
        assert!(!spec.input_schema.to_string().contains("\"@patterns\""));
        assert!(!spec.input_schema.to_string().contains("\"@minimum\""));
    }
}

#[cfg(test)]
mod tests {
    /// Each extra command is a registered one, run by a tool that takes the argument it needs.
    #[test]
    fn more_commands_name_real_commands_tools_and_arguments() {
        for (command, tool, arg) in super::MORE_COMMANDS {
            assert!(baya_pdf_engine::commands::command(command).is_some(), "{command} is not registered");
            assert!(super::TOOLS.iter().all(|t| t.command != Some(*command)), "{command} already has a tool");
            let def = super::find(tool).unwrap_or_else(|| panic!("{tool} is not a tool"));
            assert!(def.input_schema["properties"].get(*arg).is_some(), "{tool} takes no {arg}");
            assert_eq!(super::tool_for_command(command), Some(*tool));
        }
    }
}
