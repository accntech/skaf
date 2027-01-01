use serde::Deserialize;
use serde_json::{Map, Value, json};

const MAX_COMMANDS: usize = 64;

pub(crate) fn definitions() -> Vec<Value> {
    let string = json!({"type":"string"});
    let invocation = json!({"id":string,"params":{"type":"object"}});
    let step = json!({"type":"object","additionalProperties":false,"properties":invocation,"required":["id"]});
    [
        ("command_list", "List the command identifiers available in this session.", true,
            json!({"doc":{"type":"integer","minimum":1},"enabled_only":{"type":"boolean"},"filter":string}), &[][..]),
        ("command_run", "Run a command by its identifier.", false, invocation, &["id"][..]),
        ("command_batch", "Execute a group of commands in the session.", false,
            json!({"steps":{"type":"array","items":step},"stop_on_error":{"type":"boolean"}}), &["steps"][..]),
    ].into_iter().map(|(name,description,read_only,properties,required)| json!({
        "name":name,"command":null,"description":description,"read_only":read_only,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    doc: Option<usize>,
    #[serde(default)]
    enabled_only: bool,
    filter: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invocation {
    id: String,
    #[serde(default)]
    params: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    steps: Vec<Invocation>,
    stop_on_error: Option<bool>,
}

enum OnFailure {
    Stop,
    Continue,
}

pub(crate) fn list(
    registry: &[Value],
    args: Value,
    enabled: impl Fn(Option<usize>, &str, bool) -> bool,
) -> Result<Value, String> {
    let args: List = decode(args)?;
    let query = args.filter.as_deref().unwrap_or_default().to_lowercase();
    let mut commands = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for tool in registry {
        let Some(id) = tool["command"].as_str() else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let description = tool["description"].as_str().unwrap_or(id);
        if !query.is_empty()
            && !id.to_lowercase().contains(&query)
            && !description.to_lowercase().contains(&query)
        {
            continue;
        }
        let needs_document = tool["input_schema"]["required"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|key| key == "doc"));
        let enabled = enabled(args.doc, id, needs_document);
        if !args.enabled_only || enabled {
            let group = match id.split_once('.').map(|(group, _)| group) {
                Some("file" | "create" | "export" | "optimize") => Some("File"),
                Some("page") => Some("Pages"),
                Some("edit") => Some("Edit"),
                _ => None,
            };
            commands.push(json!({"id":id,"label":description.trim_end_matches('.'),"menu":group,"shortcut":null,
                "tool":tool["name"],"params":tool["input_schema"],"enabled":enabled}));
        }
    }
    Ok(json!({"commands":commands}))
}

pub(crate) fn run(
    registry: &[Value],
    args: Value,
    mut invoke: impl FnMut(&str, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    invoke_one(registry, decode(args)?, &mut invoke)
}

pub(crate) fn batch(
    registry: &[Value],
    args: Value,
    mut invoke: impl FnMut(&str, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let batch: Batch = decode(args)?;
    if batch.steps.len() > MAX_COMMANDS {
        return Err(format!("command_batch accepts up to {MAX_COMMANDS} steps"));
    }
    let on_failure = if batch.stop_on_error.unwrap_or(true) {
        OnFailure::Stop
    } else {
        OnFailure::Continue
    };
    let mut completed = 0;
    let mut failed = 0;
    let mut results = Vec::with_capacity(batch.steps.len());
    for step in batch.steps {
        match invoke_one(registry, step, &mut invoke) {
            Ok(result) => {
                completed += 1;
                results.push(json!({"ok":true,"result":result}));
            }
            Err(error) => {
                failed += 1;
                results.push(json!({"ok":false,"error":error}));
                match on_failure {
                    OnFailure::Stop => break,
                    OnFailure::Continue => {}
                }
            }
        }
    }
    Ok(json!({"completed":completed,"failed":failed,"results":results}))
}

fn invoke_one(
    registry: &[Value],
    command: Invocation,
    invoke: &mut impl FnMut(&str, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let tool = registry
        .iter()
        .find(|tool| tool["command"] == command.id)
        .ok_or_else(|| format!("unknown command id {:?}; see command_list", command.id))?;
    let name = tool["name"]
        .as_str()
        .ok_or_else(|| String::from("command mapping has no tool name"))?;
    if let Some(required) = tool["input_schema"]["required"].as_array() {
        for key in required.iter().filter_map(Value::as_str) {
            if !command.params.contains_key(key) {
                return Err(format!("{name}: missing argument {key}"));
            }
        }
    }
    invoke(name, Value::Object(command.params))
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|error| error.to_string())
}
