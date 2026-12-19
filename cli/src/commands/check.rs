use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use hayro::{RenderCache, hayro_syntax::Pdf};
use serde_json::{Value, json};

use crate::{Error, pdf, print_line};

const MAX_ENTRIES: usize = 10_000;

struct Arguments<'a> {
    files: Vec<&'a str>,
    dpi: f32,
    timeout: Duration,
    report: Option<&'a str>,
}

pub(super) fn one(args: &[String]) -> Result<(), Error> {
    let options = arguments(args, true)?;
    let [file] = options.files.as_slice() else {
        return Err(String::from("check-one: expected one PDF path").into());
    };
    let started = Instant::now();
    if let Err(error) = fs::metadata(file) {
        let error = format!("{file}: {error}");
        print_line(format_args!(
            "{}",
            result(file, "read-error", started, 0, 0, &error)
        ))?;
        return Err(error.into());
    }
    let details = (|| {
        let (bytes, document) = pdf::read_document(file)?;
        let page_count = document.get_pages().len();
        if page_count == 0 {
            return Err(String::from("the PDF contains no pages"));
        }
        drop(document);
        let rendered = Pdf::new(Arc::new(bytes)).map_err(|error| format!("{error:?}"))?;
        if rendered.pages().len() != page_count {
            return Err(String::from(
                "the parser and renderer disagree about the page count",
            ));
        }
        let cache = RenderCache::new();
        let mut failed = 0;
        for page in rendered.pages().iter() {
            if pdf::rasterize(page, options.dpi, &cache).is_err() {
                failed += 1;
            }
        }
        Ok((page_count, failed))
    })();
    let output = match details {
        Ok((pages, 0)) => result(file, "ok", started, pages, 0, ""),
        Ok((pages, failed)) => result(
            file,
            "render-error",
            started,
            pages,
            failed,
            "some pages could not be rendered",
        ),
        Err(error) => result(file, "open-error:the-file-is-not", started, 0, 0, &error),
    };
    print_line(format_args!("{output}"))
}

pub(super) fn run(args: &[String]) -> Result<(), Error> {
    let options = arguments(args, false)?;
    let files = collect(&options.files)?;
    if files.is_empty() {
        return Err(String::from("check: the selection contains no PDFs").into());
    }
    let mut reports = Vec::with_capacity(files.len());
    let mut counts = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        let report = child(file, options.dpi, options.timeout)?;
        let status = report["status"].as_str().unwrap_or("crash");
        let category = status.split(':').next().unwrap_or(status);
        *counts.entry(category.to_owned()).or_insert(0) += 1;
        if status != "ok" {
            let detail = report["detail"].as_str().unwrap_or_default();
            diagnostic(format_args!(
                "[{}/{}] {status:<28} {}  {detail}",
                index + 1,
                files.len(),
                file.display()
            ))?;
        }
        reports.push(report);
    }
    if let Some(path) = options.report {
        write_report(Path::new(path), &files, &reports)?;
    }
    diagnostic(format_args!("\nchecked {} files: {counts:?}", files.len()))
}

fn diagnostic(message: std::fmt::Arguments<'_>) -> Result<(), Error> {
    writeln!(std::io::stderr().lock(), "{message}").map_err(Error::Output)
}

fn arguments(args: &[String], single: bool) -> Result<Arguments<'_>, String> {
    let mut result = Arguments {
        files: Vec::new(),
        dpi: 36.0,
        timeout: Duration::from_secs(20),
        report: None,
    };
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--dpi" => {
                result.dpi = args
                    .next()
                    .and_then(|value| value.parse::<f32>().ok())
                    .filter(|dpi| dpi.is_finite() && *dpi > 0.0)
                    .ok_or_else(|| String::from("bad --dpi: expected a positive number"))?;
            }
            "--timeout" if !single => {
                result.timeout = args
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|seconds| *seconds > 0)
                    .map(Duration::from_secs)
                    .ok_or_else(|| {
                        String::from("bad --timeout: expected a positive whole number of seconds")
                    })?;
            }
            "--json" if !single => {
                result.report = Some(
                    args.next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| String::from("--json needs an output path"))?,
                );
            }
            option if option.starts_with('-') => {
                return Err(format!("check: unknown option {option}"));
            }
            file => result.files.push(file),
        }
    }
    Ok(result)
}

fn collect(operands: &[&str]) -> Result<BTreeSet<PathBuf>, String> {
    let mut files = BTreeSet::new();
    let mut pending: Vec<_> = operands
        .iter()
        .map(|path| (PathBuf::from(path), 0))
        .collect();
    let mut visited = 0;
    while let Some((path, depth)) = pending.pop() {
        visited += 1;
        if visited > MAX_ENTRIES || depth > 64 {
            return Err(String::from("check: directory discovery limit exceeded"));
        }
        let kind = fs::symlink_metadata(&path).map(|metadata| metadata.file_type());
        if kind.as_ref().is_ok_and(|kind| kind.is_dir()) {
            for entry in
                fs::read_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?
            {
                let entry = entry.map_err(|error| format!("{}: {error}", path.display()))?;
                if pending.len() + visited >= MAX_ENTRIES {
                    return Err(String::from("check: directory discovery limit exceeded"));
                }
                pending.push((entry.path(), depth + 1));
            }
        } else if depth == 0
            || kind.is_ok_and(|kind| kind.is_file())
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            files.insert(path);
        }
    }
    Ok(files)
}

fn child(file: &Path, dpi: f32, timeout: Duration) -> Result<Value, String> {
    let mut capture = tempfile::tempfile().map_err(|error| error.to_string())?;
    let output = capture.try_clone().map_err(|error| error.to_string())?;
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let started = Instant::now();
    let mut process = Command::new(executable)
        .arg("check-one")
        .arg(file)
        .arg("--dpi")
        .arg(dpi.to_string())
        .stdout(Stdio::from(output))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("check: could not start inspection: {error}"))?;
    let status = loop {
        match process.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => thread::sleep(Duration::from_millis(10)),
            wait => {
                let _ = process.kill();
                let _ = process.wait();
                return match wait {
                    Ok(None) => Ok(
                        json!({"file":file,"status":"timeout","detail":format!("exceeded {}s limit",timeout.as_secs())}),
                    ),
                    Err(error) => Err(format!("check: could not wait for inspection: {error}")),
                    Ok(Some(_)) => unreachable!(),
                };
            }
        }
    };
    capture
        .seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    capture
        .take(64 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({"file":file,"status":"crash","detail":status.to_string()})))
}

fn write_report(path: &Path, sources: &BTreeSet<PathBuf>, reports: &[Value]) -> Result<(), String> {
    for source in sources {
        if pdf::same_output(source, path)? {
            return Err(String::from("check: report would replace an input PDF"));
        }
    }
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let explain = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let mut output = tempfile::NamedTempFile::new_in(dir).map_err(|error| explain(&error))?;
    serde_json::to_writer_pretty(&mut output, reports).map_err(|error| explain(&error))?;
    output.flush().map_err(|error| explain(&error))?;
    output.persist(path).map_err(|error| explain(&error))?;
    Ok(())
}

fn result(
    file: &str,
    status: &str,
    started: Instant,
    pages: usize,
    failed: usize,
    detail: &str,
) -> Value {
    json!({"file":file,"status":status,"ms":started.elapsed().as_millis(),"pages":pages,
        "failed_pages":failed,"warnings":0,"detail":detail})
}
