use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use super::{MAX_SCRIPT_BYTES, Root, Session, dispatch::execute, registry};
use crate::{Error, print_line};

const MAX_STEPS: usize = 64;

enum ScriptOutput {
    Direct,
    Report {
        outcomes: Vec<Value>,
        progress: ReportProgress,
    },
}

enum ReportProgress {
    Running,
    Failed(String),
}

pub(crate) fn run(args: &[String]) -> Result<(), Error> {
    let mut session = Session::default();
    let mut script = None;
    let mut image_output = None;
    let mut root = None;
    let mut report = false;
    let mut operands = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--script" if script.is_none() => {
                script = Some(
                    args.next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| String::from("run: --script needs a file"))?,
                );
            }
            "--report" => report = true,
            "--root" if root.is_none() => {
                root = Some(
                    args.next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| String::from("run: --root needs a directory"))?,
                );
            }
            "--out" if image_output.is_none() => {
                image_output = Some(
                    args.next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| String::from("run: --out needs a file"))?,
                );
            }
            option if option.starts_with("--") => {
                return Err(format!("run: unsupported option {option}").into());
            }
            operand => operands.push(operand),
        }
    }
    session.root = root
        .map(|directory| Root::open(Path::new(directory)))
        .transpose()?;
    if let Some(path) = script {
        if !operands.is_empty() || image_output.is_some() {
            return Err(String::from("run: --script takes no tool operands").into());
        }
        return run_script(&mut session, path, report);
    }
    if report {
        return Err(String::from("run: --report needs --script").into());
    }
    let (tool, pairs) = operands
        .split_first()
        .ok_or_else(|| String::from("run: supply a tool name or --script"))?;
    let mut arguments = serde_json::Map::new();
    for pair in pairs {
        let (name, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("run: expected key=value, got {pair:?}"))?;
        arguments.insert(
            name.to_owned(),
            serde_json::from_str(value).unwrap_or_else(|_| json!(value)),
        );
    }
    print_json(&execute(
        tool,
        Value::Object(arguments),
        image_output,
        &mut session,
    )?)
}

fn run_script(session: &mut Session, path: &str, report: bool) -> Result<(), Error> {
    let bytes = read_script(path)?;
    let steps: Vec<Value> =
        serde_json::from_slice(&bytes).map_err(|error| format!("{path}: {error}"))?;
    if steps.len() > MAX_STEPS {
        return Err(format!("run: at most {MAX_STEPS} steps are supported").into());
    }

    let mut output = if report {
        ScriptOutput::Report {
            outcomes: Vec::with_capacity(steps.len()),
            progress: ReportProgress::Running,
        }
    } else {
        ScriptOutput::Direct
    };
    for (index, step) in steps.into_iter().enumerate() {
        let number = index + 1;
        let name = step.get("tool").and_then(Value::as_str);
        if let ScriptOutput::Report {
            outcomes,
            progress: ReportProgress::Failed(_),
        } = &mut output
        {
            outcomes.push(json!({"step":number,"tool":name,"status":"skipped"}));
            continue;
        }
        let result = match name {
            Some(tool) => execute(
                tool,
                step.get("args").cloned().unwrap_or(Value::Null),
                step.get("out").and_then(Value::as_str),
                session,
            )
            .map_err(|error| format!("step {number} ({tool}): {error}")),
            None => Err(format!("step {number}: missing \"tool\"")),
        };
        match (&mut output, result) {
            (ScriptOutput::Report { outcomes, .. }, Ok(value)) => {
                let results = if name == Some("comment_image_preview") {
                    value
                } else {
                    json!([value])
                };
                outcomes.push(json!({"step":number,"tool":name,"status":"ok","result":results}))
            }
            (ScriptOutput::Direct, Ok(Value::Array(parts)))
                if name == Some("comment_image_preview") =>
            {
                for part in parts {
                    print_json(&part)?;
                }
            }
            (ScriptOutput::Direct, Ok(value)) => print_json(&value)?,
            (ScriptOutput::Report { outcomes, progress }, Err(error)) => {
                outcomes.push(json!({"step":number,"tool":name,"status":"error","error":error}));
                *progress = ReportProgress::Failed(error);
            }
            (ScriptOutput::Direct, Err(error)) => return Err(error.into()),
        }
    }
    match output {
        ScriptOutput::Direct => Ok(()),
        ScriptOutput::Report { outcomes, progress } => {
            print_line(format_args!(
                "{}",
                json!({"steps":outcomes,"ok":matches!(progress, ReportProgress::Running)})
            ))?;
            match progress {
                ReportProgress::Running => Ok(()),
                ReportProgress::Failed(error) => Err(error.into()),
            }
        }
    }
}

fn print_json(value: &Value) -> Result<(), Error> {
    let output = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    print_line(format_args!("{output}"))
}

pub(crate) fn tools() -> Result<(), Error> {
    print_json(&Value::Array(registry::tools()))
}

fn read_script(path: &str) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(path).map_err(|error| format!("{path}: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_SCRIPT_BYTES {
        return Err(format!(
            "{path}: expected a regular script file of at most 1 MiB"
        ));
    }
    let file = File::open(path).map_err(|error| format!("{path}: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_SCRIPT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{path}: {error}"))?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(format!("{path}: script exceeds 1 MiB"));
    }
    Ok(bytes)
}
