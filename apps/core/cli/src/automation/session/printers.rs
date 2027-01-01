use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::tool;
use super::storage::read_source;
use super::{NoArguments, input};
use crate::automation::filesystem::Root;

pub(super) fn tools() -> Vec<Value> {
    let printer = json!({"printer":{"type":"string"}});
    vec![
        tool(
            "printers",
            "List local print queues and identify the default.",
            true,
            None,
            &[],
            json!({}),
        ),
        tool(
            "printer_options",
            "Read selectable settings from a local printer description.",
            true,
            None,
            &["printer"],
            printer.clone(),
        ),
        tool(
            "printer_papers",
            "List the paper sizes advertised by a local queue.",
            true,
            None,
            &["printer"],
            printer,
        ),
        tool(
            "print_color_profiles",
            "Find installed RGB and gray ICC profiles.",
            true,
            None,
            &[],
            json!({}),
        ),
    ]
}
pub(super) fn run(name: &str, args: Value) -> Result<Value, String> {
    if matches!(name, "printers" | "print_color_profiles") {
        let _: NoArguments = input(name, args)?;
        if name == "print_color_profiles" {
            return Ok(profiles());
        }
        let printers = queues()?;
        return Ok(json!({"count":printers.len(),"printers":printers}));
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Queue {
        printer: String,
    }
    let Queue { printer } = input(name, args)?;
    if printer.is_empty() || printer.len() > 255 || printer.contains(['/', '\\', '\0']) {
        return Err("invalid queue name".into());
    }
    let mut data = String::new();
    if queues()?.iter().any(|q| q["name"] == printer) {
        let path = Path::new("/etc/cups/ppd").join(format!("{printer}.ppd"));
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 4 * 1024 * 1024) {
            let raw = fs::read(path).map_err(|e| e.to_string())?;
            data = String::from_utf8_lossy(&raw).into_owned();
        }
    }
    Ok(description(name, &printer, &data))
}
#[cfg(not(target_os = "windows"))]
fn queues() -> Result<Vec<Value>, String> {
    let (ok, text) = run_print_command(
        Command::new("/usr/bin/lpstat")
            .args(["-p", "-d"])
            .env("LC_ALL", "C")
            .env_remove("CUPS_SERVER")
            .env_remove("IPP_PORT"),
        None,
        4,
        "CUPS",
    )?;
    if !ok && !text.contains("No destinations") && !text.lines().any(|l| l.starts_with("printer "))
    {
        return Err("unable to query the system print queues".into());
    }
    let default = text
        .lines()
        .find_map(|s| s.strip_prefix("system default destination: "));
    Ok(text
        .lines()
        .filter_map(|s| s.strip_prefix("printer ")?.split_whitespace().next())
        .map(|name| json!({"name":name,"default":Some(name)==default}))
        .collect())
}

#[cfg(target_os = "windows")]
fn queues() -> Result<Vec<Value>, String> {
    let root = std::env::var_os("SystemRoot").ok_or("Windows system location is unavailable")?;
    let powershell = PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script = r#"[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$ErrorActionPreference = 'Stop'
$queues = @(Get-CimInstance -ClassName Win32_Printer | Select-Object -First 1024 Name, Default)
ConvertTo-Json -InputObject $queues -Compress"#;
    let (success, reply) = run_print_command(
        Command::new(powershell).args(["-NoProfile", "-NonInteractive", "-Command", script]),
        None,
        10,
        "Windows print service",
    )?;
    if !success {
        return Err("unable to query Windows print queues".into());
    }
    windows_queue_list(&reply)
}

#[cfg(any(target_os = "windows", test))]
fn windows_queue_list(reply: &str) -> Result<Vec<Value>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Queue {
        name: String,
        default: bool,
    }
    let queues: Vec<Queue> = serde_json::from_str(reply)
        .map_err(|error| format!("invalid Windows print queue list: {error}"))?;
    Ok(queues
        .into_iter()
        .filter(|queue| !queue.name.trim().is_empty())
        .map(|queue| json!({"name":queue.name,"default":queue.default}))
        .collect())
}
fn split_label(s: &str) -> (&str, &str) {
    s.split_once('/').unwrap_or((s, s))
}
enum PpdUi<'a> {
    Closed,
    Collecting { id: &'a str, option: usize },
}

enum PpdGroup<'a> {
    Ungrouped,
    Named(&'a str),
}

impl PpdGroup<'_> {
    fn label(&self) -> &str {
        match self {
            Self::Ungrouped => "",
            Self::Named(label) => label,
        }
    }
}

fn description(tool: &str, printer: &str, data: &str) -> Value {
    let mut defaults = BTreeMap::new();
    let mut papers = vec![];
    let mut options: Vec<Value> = vec![];
    let mut group = PpdGroup::Ungrouped;
    let mut ui = PpdUi::Closed;
    for line in data.lines() {
        let Some((key, value)) = line.strip_prefix('*').and_then(|line| line.split_once(':'))
        else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if let Some(name) = key.strip_prefix("Default") {
            defaults.insert(name, value);
            continue;
        }
        if let Some(label) = key.strip_prefix("PaperDimension ") {
            let mut pair = value
                .split_whitespace()
                .filter_map(|n| n.parse::<f64>().ok());
            if let (Some(width), Some(height)) = (pair.next(), pair.next())
                && width > 0.
                && height > 0.
                && width.is_finite()
                && height.is_finite()
            {
                papers.push(json!({"name":split_label(label).0,"width":width,"height":height}));
            }
        }
        match key {
            "OpenGroup" => group = PpdGroup::Named(split_label(value).1),
            "CloseGroup" => group = PpdGroup::Ungrouped,
            "CloseUI" => ui = PpdUi::Closed,
            _ => {}
        }
        if let Some(declaration) = key.strip_prefix("OpenUI *") {
            let (id, label) = split_label(declaration);
            ui = if matches!(id, "PageSize" | "PageRegion" | "Duplex" | "Collate") {
                PpdUi::Closed
            } else {
                let option = options.len();
                options.push(json!({"key":id,"label":label,"group":group.label(),"choices":[]}));
                PpdUi::Collecting { id, option }
            };
        } else if let PpdUi::Collecting { id, option } = ui
            && let Some((field, choice)) = key.split_once(' ')
            && field == id
            && let Some(choices) = options
                .get_mut(option)
                .and_then(|option| option["choices"].as_array_mut())
        {
            let (value, label) = split_label(choice);
            choices.push(json!({"label":label,"value":value}));
        }
    }
    if tool == "printer_papers" {
        let default = papers
            .iter()
            .find(|p| p["name"].as_str() == defaults.get("PageSize").copied());
        return json!({"count":papers.len(),"default":default,"papers":papers,"printer":printer});
    }
    for option in &mut options {
        option["default"] = json!(option["key"].as_str().and_then(|key| defaults.get(key)));
    }
    json!({"count":options.len(),"options":options,"printer":printer})
}

fn word(data: &[u8], pos: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(pos..pos + 4)?.try_into().ok()?) as usize)
}
fn icc_name(data: &[u8]) -> Option<String> {
    let count = word(data, 128)?.min(4096);
    for k in 0..count {
        let pos = 132 + k * 12;
        if data.get(pos..pos + 4)? != b"desc" {
            continue;
        }
        let start = word(data, pos + 4)?;
        let tag = data.get(start..start.checked_add(word(data, pos + 8)?)?)?;
        return match tag.get(..4)? {
            b"desc" => Some(
                std::str::from_utf8(tag.get(12..12 + word(tag, 8)?)?)
                    .ok()?
                    .trim_end_matches('\0')
                    .to_owned(),
            ),
            b"mluc" => {
                let offset = word(tag, 24)?;
                let bytes = tag.get(offset..offset.checked_add(word(tag, 20)?)?)?;
                let units = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_be_bytes)
                    .collect::<Vec<_>>();
                String::from_utf16(&units).ok()
            }
            _ => None,
        };
    }
    None
}
fn profiles() -> Value {
    let mut work: Vec<PathBuf> = [
        "/System/Library/ColorSync/Profiles",
        "/Library/ColorSync/Profiles",
        "/usr/share/color/icc",
        "/usr/local/share/color/icc",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if let Some(home) = std::env::home_dir() {
        for suffix in [
            "Library/ColorSync/Profiles",
            ".local/share/color/icc",
            ".color/icc",
        ] {
            work.push(home.join(suffix))
        }
    }
    let mut result = Vec::new();
    let mut budget = 128 * 1024 * 1024;
    let mut visited = 0;
    'scan: while let Some(folder) = work.pop() {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 20000 {
                break 'scan;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                work.push(path);
                continue;
            }
            if !kind.is_file()
                || !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm"))
            {
                continue;
            }
            if !entry
                .metadata()
                .is_ok_and(|m| m.len() <= budget.min(16 * 1024 * 1024))
            {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else { continue };
            budget = budget.saturating_sub(bytes.len() as u64);
            if bytes.get(36..40) != Some(b"acsp")
                || !matches!(
                    bytes.get(12..16),
                    Some(b"mntr" | b"prtr" | b"scnr" | b"spac")
                )
            {
                continue;
            }
            let space = match bytes.get(16..20) {
                Some(b"RGB ") => "rgb",
                Some(b"GRAY") => "gray",
                _ => continue,
            };
            let name = icc_name(&bytes).unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            result.push(json!({"name":name,"path":path,"color_space":space}));
        }
    }
    result.sort_by_cached_key(|p| p["name"].as_str().unwrap_or_default().to_lowercase());
    json!({"count":result.len(),"profiles":result})
}

pub(super) fn output_profile(args: &Value, root: Option<&Root>) -> Result<Option<Vec<u8>>, String> {
    if args["color_management"] != "app" {
        if args.get("color_profile").is_some() {
            return Err("select application color management for a profile".into());
        }
        return Ok(None);
    }
    let value = args["color_profile"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or("missing print profile")?;
    let mut path = PathBuf::from(value);
    if root.is_none() && path.components().count() == 1 && !path.is_file() {
        let options = profiles();
        if let Some(choice) = options["profiles"]
            .as_array()
            .and_then(|entries| entries.iter().find(|v| v["name"] == value))
            && let Some(installed) = choice["path"].as_str()
        {
            path = PathBuf::from(installed);
        }
    }
    Ok(Some(read_source(root, &path, 16 * 1024 * 1024)?.1))
}

#[cfg(target_os = "linux")]
const CUPS_SOCKET: &str = "/run/cups/cups.sock";
#[cfg(not(target_os = "linux"))]
const CUPS_SOCKET: &str = "/var/run/cupsd";
const MAX_PRINT_OUTPUT: u64 = 128 * 1024;
const MAX_SPOOL_BYTES: usize = 256 * 1024 * 1024;

pub(super) struct PrintJob {
    queue: String,
    media: String,
    sides: Option<&'static str>,
    copies: u64,
    collate: bool,
    options: Vec<(String, String)>,
}

pub(super) fn prepare_job(args: &mut Value) -> Result<Option<PrintJob>, String> {
    let Some(printer) = args.get("printer") else {
        return Ok(None);
    };
    if args.get("path").is_some() {
        return Err("select a printer or an output path".into());
    }
    let queue = printer
        .as_str()
        .filter(|name| valid_cups_token(name))
        .ok_or("invalid local print queue name")?;
    if !cfg!(target_os = "macos") {
        return Err("local print submission is available on macOS".into());
    }
    let inventory = spool_queues()?;
    let queue = configured_queue(queue, &inventory)?;
    let path = Path::new("/etc/cups/ppd").join(format!("{queue}.ppd"));
    let ppd = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 4 * 1024 * 1024 => {
            let mut bytes = Vec::new();
            File::open(path)
                .map_err(print_error)?
                .take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(print_error)?;
            if bytes.len() > 4 * 1024 * 1024 {
                return Err("printer description exceeds the size limit".into());
            }
            String::from_utf8_lossy(&bytes).into_owned()
        }
        Ok(_) => return Err("invalid local printer description".into()),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            String::new()
        }
        Err(e) => return Err(print_error(e)),
    };
    let (job, size) = plan_job(args, queue, &ppd)?;
    let object = args
        .as_object_mut()
        .ok_or("print arguments must be an object")?;
    for key in ["printer", "options", "copies", "collate"] {
        object.remove(key);
    }
    object.insert("paper".into(), json!(size));
    Ok(Some(job))
}

fn configured_queue<'a>(requested: &'a str, inventory: &'a str) -> Result<&'a str, String> {
    let queue = if requested.eq_ignore_ascii_case("default") {
        inventory
            .lines()
            .find_map(|line| line.strip_prefix("system default destination: "))
            .map(str::trim)
            .filter(|name| valid_cups_token(name))
            .ok_or("no default local CUPS queue is configured")?
    } else {
        requested
    };
    if inventory.lines().any(|line| {
        line.strip_prefix("printer ")
            .and_then(|rest| rest.split_whitespace().next())
            == Some(queue)
    }) {
        Ok(queue)
    } else {
        Err("the named printer is not a configured local CUPS queue".into())
    }
}

fn valid_cups_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 255
        && token.as_bytes()[0].is_ascii_alphanumeric()
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn plan_job(args: &Value, queue: &str, ppd: &str) -> Result<(PrintJob, String), String> {
    let paper = description("printer_papers", queue, ppd);
    let requested = args
        .get("paper")
        .map(|name| {
            name.as_str()
                .filter(|name| !name.is_empty())
                .ok_or("invalid printer paper name")
        })
        .transpose()?;
    let requested = requested.map(|name| match name.to_ascii_lowercase().as_str() {
        "us letter" => "Letter",
        "us legal" => "Legal",
        _ => name,
    });
    let advertised = paper["papers"]
        .as_array()
        .ok_or("invalid local printer description")?;
    let match_paper = requested.and_then(|name| {
        advertised.iter().find(|entry| {
            entry["name"]
                .as_str()
                .is_some_and(|size| size.eq_ignore_ascii_case(name))
        })
    });
    let selected = match match_paper {
        Some(entry) => entry.clone(),
        None if requested.is_none() && !paper["default"].is_null() => paper["default"].clone(),
        None if !advertised.is_empty() && requested.is_some() => {
            return Err("paper is not advertised by the requested queue".into());
        }
        None => match requested.unwrap_or("Letter").to_ascii_lowercase().as_str() {
            "letter" => json!({"name":"Letter","width":612,"height":792}),
            "legal" => json!({"name":"Legal","width":612,"height":1008}),
            "a3" => json!({"name":"A3","width":841.89,"height":1190.55}),
            "a4" => json!({"name":"A4","width":595.28,"height":841.89}),
            "a5" => json!({"name":"A5","width":419.53,"height":595.28}),
            "tabloid" | "ledger" => json!({"name":"Tabloid","width":792,"height":1224}),
            _ => {
                return Err(
                    "printer paper size must be a supported standard or an advertised size".into(),
                );
            }
        },
    };
    let media = selected["name"]
        .as_str()
        .filter(|name| valid_cups_token(name))
        .ok_or("invalid media name advertised by queue")?
        .to_owned();
    let dimension = |key: &str| {
        selected[key]
            .as_f64()
            .filter(|points| (3.0..=14400.0).contains(points))
            .ok_or("invalid paper dimensions advertised by queue")
    };
    let size = format!("{}x{}pt", dimension("width")?, dimension("height")?);
    let requested_duplex = args
        .get("duplex")
        .map(|value| value.as_str().ok_or("invalid duplex mode"))
        .transpose()?;
    let sides = if args["layout"] == "booklet" {
        match (
            args["booklet_subset"].as_str().unwrap_or("both"),
            requested_duplex,
        ) {
            ("both", None | Some("short-edge")) => Some("two-sided-short-edge"),
            ("front" | "back", None | Some("off")) => Some("one-sided"),
            ("both", _) => {
                return Err("a complete booklet requires short-edge duplex printing".into());
            }
            ("front" | "back", _) => return Err("a single booklet side requires duplex off".into()),
            _ => return Err("invalid booklet subset".into()),
        }
    } else {
        match requested_duplex {
            None | Some("off") => Some("one-sided"),
            Some("long-edge") => Some("two-sided-long-edge"),
            Some("short-edge") => Some("two-sided-short-edge"),
            Some("printer") => None,
            _ => return Err("invalid duplex mode".into()),
        }
    };
    let copies = args
        .get("copies")
        .map(|v| {
            v.as_u64()
                .filter(|n| (1..=999).contains(n))
                .ok_or("print copies must be an integer from 1 to 999")
        })
        .transpose()?
        .unwrap_or(1);
    let collate = args
        .get("collate")
        .map(|v| v.as_bool().ok_or("print collate must be boolean"))
        .transpose()?
        .unwrap_or(true);
    let mut options = Vec::new();
    if let Some(options_arg) = args.get("options") {
        let supplied = options_arg
            .as_object()
            .filter(|map| map.len() <= 32)
            .ok_or("printer options must be an object containing up to 32 settings")?;
        let caps = description("printer_options", queue, ppd);
        let available = caps["options"]
            .as_array()
            .ok_or("invalid printer options")?;
        for (key, value) in supplied {
            let text = value
                .as_str()
                .filter(|text| valid_cups_token(text))
                .ok_or("invalid native printer option value")?;
            if !valid_cups_token(key)
                || options_conflict(key)
                || !available.iter().any(|entry| {
                    entry["key"] == key.as_str()
                        && entry["choices"].as_array().is_some_and(|choices| {
                            choices.iter().any(|choice| choice["value"] == text)
                        })
                })
            {
                return Err(format!(
                    "unsupported or conflicting native printer option {key:?}"
                ));
            }
            options.push((key.clone(), text.to_owned()));
        }
    }
    Ok((
        PrintJob {
            queue: queue.into(),
            media,
            sides,
            copies,
            collate,
            options,
        },
        size,
    ))
}

fn options_conflict(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "media"
            | "media-col"
            | "pagesize"
            | "pageregion"
            | "sides"
            | "duplex"
            | "copies"
            | "collate"
            | "multiple-document-handling"
            | "number-up"
            | "orientation-requested"
            | "landscape"
            | "print-scaling"
            | "fit-to-page"
            | "scaling"
            | "page-ranges"
            | "page-set"
            | "outputorder"
            | "output-order"
            | "job-sheets"
            | "job-hold-until"
            | "job-password"
            | "job-priority"
            | "raw"
    )
}

impl PrintJob {
    fn arguments(&self) -> Vec<String> {
        let mut arguments = [
            "-d",
            &self.queue,
            "-n",
            &self.copies.to_string(),
            "-t",
            "Skaf PDF",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        let mut option = |setting: String| arguments.extend(["-o".into(), setting]);
        option(format!("media={}", self.media));
        if let Some(sides) = self.sides {
            option(format!("sides={sides}"));
        }
        option(format!(
            "Collate={}",
            if self.collate { "True" } else { "False" }
        ));
        for setting in [
            "number-up=1",
            "print-scaling=none",
            "job-sheets=none",
            "outputorder=normal",
        ] {
            option(setting.into());
        }
        for (key, value) in &self.options {
            option(format!("{key}={value}"));
        }
        arguments.extend(["--".into(), "-".into()]);
        arguments
    }

    pub(super) fn submit(&self, bytes: &[u8], mut report: Value) -> Result<Value, String> {
        use std::io::{Seek, SeekFrom};
        if bytes.len() > MAX_SPOOL_BYTES || !bytes.starts_with(b"%PDF-") {
            return Err("native submission requires a print-ready PDF under 256 MiB".into());
        }
        if !cfg!(target_os = "macos") {
            return Err("local print submission is available on macOS".into());
        }
        let mut input = tempfile::tempfile().map_err(print_error)?;
        input.write_all(bytes).map_err(print_error)?;
        input.seek(SeekFrom::Start(0)).map_err(print_error)?;
        let (success, reply) = run_cups("/usr/bin/lp", &self.arguments(), Some(input), 20)
            .map_err(|e| {
                format!("{e}; submission may have reached the queue, check before retrying")
            })?;
        if !success {
            return Err("CUPS did not confirm submission; check the queue before retrying".into());
        }
        let id = request_id(&reply, &self.queue)
            .ok_or("CUPS did not return a job ID; check the queue before retrying")?;
        report["printer"] = json!(self.queue);
        report["job_id"] = json!(id);
        report["copies"] = json!(self.copies);
        report["submitted"] = json!(true);
        Ok(report)
    }
}

fn request_id(output: &str, queue: &str) -> Option<String> {
    let id = output.lines().find_map(|line| {
        line.strip_prefix("request id is ")
            .and_then(|rest| rest.split_whitespace().next())
    })?;
    let (prefix, number) = id.rsplit_once('-')?;
    (prefix == queue && number.parse::<u32>().ok().is_some_and(|n| n > 0)).then(|| id.to_owned())
}

fn print_error(error: impl std::fmt::Display) -> String {
    format!("local CUPS service: {error}")
}

fn spool_queues() -> Result<String, String> {
    let (ok, reply) = run_cups(
        "/usr/bin/lpstat",
        &["-p".to_owned(), "-d".to_owned()],
        None,
        4,
    )?;
    if ok || reply.contains("No destinations") {
        Ok(reply)
    } else {
        Err("unable to query local CUPS queues".into())
    }
}

fn run_cups(
    executable: &str,
    arguments: &[String],
    input: Option<File>,
    seconds: u64,
) -> Result<(bool, String), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if !fs::symlink_metadata(CUPS_SOCKET).is_ok_and(|meta| meta.file_type().is_socket()) {
            return Err("local CUPS socket is unavailable".into());
        }
    }
    run_print_command(
        Command::new(executable)
            .env_clear()
            .env("LC_ALL", "C")
            .args(["-h", CUPS_SOCKET])
            .args(arguments),
        input,
        seconds,
        "local CUPS service",
    )
}

fn run_print_command(
    command: &mut Command,
    input: Option<File>,
    seconds: u64,
    service: &str,
) -> Result<(bool, String), String> {
    use std::io::{Seek, SeekFrom};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let describe = |error: std::io::Error| format!("{service}: {error}");
    let mut output = tempfile::tempfile().map_err(describe)?;
    let timeout = Instant::now() + Duration::from_secs(seconds);
    // lpstat writes the common "No destinations" result to stderr.
    let diagnostics = if command.get_program() == "/usr/bin/lpstat" {
        Stdio::from(output.try_clone().map_err(describe)?)
    } else {
        Stdio::null()
    };
    let mut child = command
        .stdin(input.map_or_else(Stdio::null, Stdio::from))
        .stdout(output.try_clone().map_err(describe)?)
        .stderr(diagnostics)
        .spawn()
        .map_err(describe)?;
    let result = loop {
        match (child.try_wait(), output.metadata()) {
            (_, Ok(meta)) if meta.len() > MAX_PRINT_OUTPUT => {
                break Err(format!("{service} reply exceeds the size limit"));
            }
            (Ok(Some(status)), Ok(_)) => break Ok(status.success()),
            (Err(error), _) | (_, Err(error)) => break Err(describe(error)),
            _ if Instant::now() >= timeout => break Err(format!("{service} request timed out")),
            _ => std::thread::sleep(Duration::from_millis(15)),
        }
    };
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let success = result?;
    output.seek(SeekFrom::Start(0)).map_err(describe)?;
    let mut bytes = Vec::new();
    output
        .take(MAX_PRINT_OUTPUT + 1)
        .read_to_end(&mut bytes)
        .map_err(describe)?;
    if bytes.len() as u64 > MAX_PRINT_OUTPUT {
        return Err(format!("{service} reply exceeds the size limit"));
    }
    Ok((success, String::from_utf8_lossy(&bytes).into_owned()))
}

#[cfg(test)]
mod spool_tests {
    use super::*;

    #[test]
    fn windows_queues_keep_full_names_and_identify_the_default() {
        let reply = r#"[{"Name":"Office Printer","Default":true},{"Name":"Microsoft Print to PDF","Default":false}]"#;
        assert_eq!(
            windows_queue_list(reply),
            Ok(vec![
                json!({"name":"Office Printer","default":true}),
                json!({"name":"Microsoft Print to PDF","default":false}),
            ])
        );
    }

    const PPD: &str = "*DefaultPageSize: A4\n*PaperDimension A4/A4: \"595 842\"\n*PaperDimension Label/Label: \"150 270\"\n*OpenUI *MediaType/Media type: PickOne\n*MediaType Plain/Plain: \"\"\n*CloseUI: *MediaType";

    #[test]
    fn paper_dimensions_and_job_options_match_local_queue_settings() {
        let (job, dimensions) = plan_job(
            &json!({"paper":"label","duplex":"long-edge","copies":3,
            "collate":false,"options":{"MediaType":"Plain"}}),
            "Office-1",
            PPD,
        )
        .unwrap();
        assert_eq!(dimensions, "150x270pt");
        let args = job.arguments();
        assert_eq!(&args[..6], ["-d", "Office-1", "-n", "3", "-t", "Skaf PDF"]);
        for option in [
            "media=Label",
            "sides=two-sided-long-edge",
            "Collate=False",
            "MediaType=Plain",
            "print-scaling=none",
        ] {
            assert!(args.windows(2).any(|pair| pair == ["-o", option]));
        }
        assert_eq!(&args[args.len() - 2..], ["--", "-"]);
        assert_eq!(
            plan_job(&json!({}), "Office-1", PPD).unwrap().1,
            "595x842pt"
        );
    }

    #[test]
    fn default_resolves_to_a_local_queue_and_booklets_use_the_right_sides() {
        let inventory = "printer Office-1 is idle\nsystem default destination: Office-1\n";
        assert_eq!(configured_queue("default", inventory), Ok("Office-1"));
        assert_eq!(configured_queue("Office-1", inventory), Ok("Office-1"));
        assert!(configured_queue("default", "system default destination: Missing").is_err());
        assert!(configured_queue("default", "system default destination: Queue/instance").is_err());
        let both = plan_job(&json!({"layout":"booklet"}), "Office-1", PPD)
            .unwrap()
            .0;
        assert_eq!(both.sides, Some("two-sided-short-edge"));
        let front = plan_job(
            &json!({"layout":"booklet","booklet_subset":"front"}),
            "Office-1",
            PPD,
        )
        .unwrap()
        .0;
        assert_eq!(front.sides, Some("one-sided"));
        assert!(
            plan_job(
                &json!({"layout":"booklet","duplex":"long-edge"}),
                "Office-1",
                PPD
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_conflicting_targets_and_separates_job_identifiers() {
        let mut both = json!({"printer":"Office-1","path":"local.pdf"});
        assert!(prepare_job(&mut both).is_err());
        assert!(
            prepare_job(&mut json!({"path":"local.pdf"}))
                .unwrap()
                .is_none()
        );
        assert!(!valid_cups_token("-hostname"));
        assert!(!valid_cups_token("Other/remote"));
        for args in [
            json!({"options":{"MediaType":"Plain copies=999"}}),
            json!({"options":{"page-ranges":"2"}}),
            json!({"copies":0}),
            json!({"paper":"unknown"}),
        ] {
            assert!(plan_job(&args, "Office-1", PPD).is_err());
        }
        assert_eq!(
            request_id("request id is Office-1-42 (1 file(s))", "Office-1").as_deref(),
            Some("Office-1-42")
        );
        assert!(request_id("request id is Neighbor-42 (1 file(s))", "Office-1").is_none());
    }
}
