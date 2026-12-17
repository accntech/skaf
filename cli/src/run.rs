use super::options::{RUN_OPTIONS, flag, positional, validate_options};
use super::{CliError, stdout_line};

// ---- automation --------------------------------------------------------------------------------

pub(crate) fn automation(args: &[String]) -> Result<baya_pdf_automation::Automation, String> {
    let a = baya_pdf_automation::Automation::new();
    match flag(args, "--root") {
        Some(root) => a.with_root(root).map_err(|e| format!("--root {root}: {e}")),
        None => Ok(a),
    }
}

pub(crate) fn tools() -> Result<(), CliError> {
    let list: Vec<serde_json::Value> = baya_pdf_automation::tools()
        .iter()
        .map(|t| serde_json::json!({ "name": t.name, "description": t.description, "read_only": t.read_only, "command": t.command, "input_schema": t.input_schema }))
        .collect();
    stdout_line(format_args!(
        "{}",
        serde_json::to_string_pretty(&list).unwrap_or_default()
    ))?;
    Ok(())
}

/// Print a tool's result: JSON as JSON; images go to `--out` (or are summarised). The image is
/// written like a tool's own output, so `--root` confines it too.
pub(crate) fn print_output(
    auto: &baya_pdf_automation::Automation,
    content: Vec<baya_pdf_automation::Content>,
    out: Option<&str>,
) -> Result<(), CliError> {
    for c in content {
        match c {
            baya_pdf_automation::Content::Json(v) => stdout_line(format_args!(
                "{}",
                serde_json::to_string_pretty(&v).unwrap_or_default()
            ))?,
            baya_pdf_automation::Content::Png {
                data,
                width,
                height,
            } => match out {
                Some(path) => {
                    let written = auto.write_output(path, &data).map_err(|e| e.to_string())?;
                    stdout_line(format_args!(
                        "{}",
                        serde_json::json!({ "image": written.to_string_lossy(), "width": width, "height": height })
                    ))?;
                }
                None => stdout_line(format_args!("{}", png_summary(&data, width, height)))?,
            },
        }
    }
    Ok(())
}

/// What a PNG result is reported as when it isn't written to a file.
fn png_summary(data: &[u8], width: u32, height: u32) -> serde_json::Value {
    serde_json::json!({ "image": "png", "width": width, "height": height, "bytes": data.len(), "hint": "pass --out file.png to save it" })
}

/// A tool's result as JSON values, for the `--report` of a script. Same content as
/// [`print_output`], collected instead of printed.
fn output_values(
    auto: &baya_pdf_automation::Automation,
    content: Vec<baya_pdf_automation::Content>,
    out: Option<&str>,
) -> Result<Vec<serde_json::Value>, String> {
    let mut values = Vec::new();
    for c in content {
        values.push(match c {
            baya_pdf_automation::Content::Json(v) => v,
            baya_pdf_automation::Content::Png { data, width, height } => match out {
                Some(path) => {
                    let written = auto.write_output(path, &data).map_err(|e| e.to_string())?;
                    serde_json::json!({ "image": written.to_string_lossy(), "width": width, "height": height })
                }
                None => png_summary(&data, width, height),
            },
        });
    }
    Ok(values)
}

/// Run a script and print one JSON document: per step its number, tool and `ok`/`error`/`skipped`
/// with the result or the message. The first failing step ends the run, as without `--report`;
/// the steps after it are listed as skipped and the exit status is the same.
fn run_script_report(
    auto: &mut baya_pdf_automation::Automation,
    steps: &[serde_json::Value],
) -> Result<(), CliError> {
    use std::io::Write;
    let mut output = std::io::BufWriter::new(std::io::stdout().lock());
    let mut written = output.write_all(b"{\"steps\":[");
    let mut failure: Option<String> = None;
    for (i, step) in steps.iter().enumerate() {
        let n = i + 1;
        let tool = step["tool"].as_str();
        let row = if failure.is_some() {
            serde_json::json!({ "step": n, "tool": tool, "status": "skipped" })
        } else {
            let outcome = match tool {
                None => Err(format!("step {n}: missing \"tool\"")),
                Some(t) => auto
                    .call(t, &step["args"])
                    .map_err(|e| e.to_string())
                    .and_then(|content| output_values(auto, content, step["out"].as_str()))
                    .map_err(|e| format!("step {n} ({t}): {e}")),
            };
            match outcome {
                Ok(result) => {
                    let mut row = serde_json::json!({ "step": n, "tool": tool, "status": "ok" });
                    row["result"] = serde_json::Value::Array(result);
                    row
                }
                Err(message) => {
                    let row = serde_json::json!({ "step": n, "tool": tool, "status": "error", "error": message });
                    failure = Some(message);
                    row
                }
            }
        };
        // Report mode executes each step even if the consumer closes its pipe.
        written = written.and_then(|()| {
            if i > 0 {
                output.write_all(b",")?;
            }
            write!(output, "{row}")
        });
    }
    written
        .and_then(|()| writeln!(output, "],\"ok\":{}}}", failure.is_none()))
        .and_then(|()| output.flush())
        .map_err(CliError::Stdout)?;
    failure.map_or(Ok(()), |message| Err(CliError::Message(message)))
}

pub(crate) fn run(args: &[String]) -> Result<(), CliError> {
    validate_options("run", args, RUN_OPTIONS)?;
    let report = args.iter().any(|a| a == "--report");
    if report && flag(args, "--script").is_none() {
        return Err("run: --report needs --script".to_string().into());
    }
    let mut auto = automation(args)?;
    if let Some(script) = flag(args, "--script") {
        let text = std::fs::read_to_string(script).map_err(|e| format!("{script}: {e}"))?;
        let steps: Vec<serde_json::Value> =
            serde_json::from_str(&text).map_err(|e| format!("{script}: {e}"))?;
        if report {
            return run_script_report(&mut auto, &steps);
        }
        for (i, step) in steps.iter().enumerate() {
            let tool = step["tool"]
                .as_str()
                .ok_or(format!("step {}: missing \"tool\"", i + 1))?;
            let content = auto
                .call(tool, &step["args"])
                .map_err(|e| format!("step {} ({tool}): {e}", i + 1))?;
            print_output(&auto, content, step["out"].as_str()).map_err(|e| match e {
                CliError::Message(message) => {
                    CliError::Message(format!("step {} ({tool}): {message}", i + 1))
                }
                stdout => stdout,
            })?;
        }
        return Ok(());
    }
    let tool = *positional(args, RUN_OPTIONS)
        .first()
        .ok_or("run: missing tool name (see `baya-pdf-cli tools`)")?;
    let mut obj = serde_json::Map::new();
    for kv in positional(args, RUN_OPTIONS).iter().skip(1) {
        let (k, v) = kv
            .split_once('=')
            .ok_or(format!("run: expected key=value, got {kv:?}"))?;
        let value =
            serde_json::from_str(v).unwrap_or_else(|_| serde_json::Value::String(v.to_string()));
        obj.insert(k.to_string(), value);
    }
    let content = auto
        .call(tool, &serde_json::Value::Object(obj))
        .map_err(|e| e.to_string())?;
    print_output(&auto, content, flag(args, "--out"))
}
