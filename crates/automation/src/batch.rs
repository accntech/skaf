//! One-shot folder jobs for local scripts. Discovery finishes before any output is made.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use baya_pdf_engine::{Session, ocr, optimize};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, failed};

const MAX_ENTRIES: usize = 10_000;
const MAX_DEPTH: usize = 64;

struct Recipe<'a> {
    readers: std::cell::OnceCell<std::result::Result<ocr::Recognizers, String>>,
    steps: Vec<&'a str>,
    images: optimize::ImageSettings,
    mono: optimize::MonoSettings,
    ocr: ocr::OcrSettings,
    /// The calling session's JavaScript preference, carried into each file's own session.
    javascript: bool,
}

impl<'a> Recipe<'a> {
    fn parse(owner: &Automation, a: &Args<'a>) -> Result<Self> {
        let steps = a.strs("steps")?;
        if !(1..=3).contains(&steps.len()) {
            return Err(Args::wrong("steps", "one to three unique steps: convert, ocr, optimize"));
        }
        for (i, &name) in steps.iter().enumerate() {
            let valid = match name {
                "convert" => i == 0,
                "ocr" | "optimize" => !steps[..i].contains(&name),
                _ => false,
            };
            if !valid {
                return Err(Args::wrong("steps", "unique convert/ocr/optimize steps, with convert first when present"));
            }
        }
        let require = |step: &str, keys: &[&str]| {
            if !steps.contains(&step) && keys.iter().any(|k| a.get(k).is_some()) {
                return Err(failed(format!("{} settings need the {step} step", keys.join("/"))));
            }
            Ok(())
        };
        require("optimize", &["ppi", "quality"])?;
        require("ocr", &["dpi", "language", "skip_text_pages"])?;
        let mut plan = Self {
            steps,
            images: optimize::ImageSettings::REDUCE,
            mono: optimize::MonoSettings::REDUCE,
            ocr: owner.ocr_settings(a)?,
            javascript: owner.session.javascript(),
            readers: Default::default(),
        };
        if let Some(target) = a.opt_num("ppi")? {
            if !(9.0..=1600.).contains(&target) {
                return Err(Args::wrong("ppi", "9 to 1600"));
            }
            plan.images.target_ppi = target;
            plan.images.above_ppi = 1.5 * target;
            plan.mono.target_ppi = target.max(plan.mono.target_ppi);
            plan.mono.above_ppi = 1.5 * plan.mono.target_ppi;
        }
        match a.opt_int("quality")? {
            Some(q @ 1..=100) => plan.images.compression = optimize::Compression::Jpeg(q as u8),
            Some(_) => return Err(Args::wrong("quality", "1 to 100")),
            None => {}
        }
        if let Some(dpi) = a.opt_num("dpi")?
            && !(72.0..=600.).contains(&dpi)
        {
            return Err(Args::wrong("dpi", "72 to 600"));
        }
        Ok(plan)
    }
    fn accepts(&self, file: &Path) -> bool {
        file.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
            ext.eq_ignore_ascii_case("pdf")
                || self.steps.first() == Some(&"convert") && baya_pdf_engine::CONVERTIBLE.iter().any(|k| ext.eq_ignore_ascii_case(k))
        })
    }
    fn process(&self, auto: &Automation, path: &Path) -> Result<(Arc<Vec<u8>>, Vec<Value>)> {
        let name = path.file_name().and_then(|part| part.to_str()).ok_or_else(|| failed("input name is not UTF-8"))?;
        let mut payload = Arc::new(crate::read_input(path)?);
        let mut session = Session::new();
        session.set_javascript(self.javascript);
        let mut entries = Vec::with_capacity(self.steps.len());
        for &stage in &self.steps {
            let start = payload.len();
            let error = |why: String| failed(format!("{stage}: {why}"));
            match stage {
                "convert" => {
                    let (_, converted) = session.convert_to_pdf(name, &payload).map_err(|why| error(why.to_string()))?;
                    payload = converted
                }
                "optimize" => {
                    let doc = session.open(name, None, payload.clone(), None).map_err(|e| error(e.to_string()))?;
                    let settings = optimize::Settings { mono: self.mono, gray: self.images, color: self.images, ..Default::default() };
                    let (result, _) = session.optimized_bytes(doc, &settings, &[]).map_err(|e| error(e.to_string()))?;
                    session.close(doc);
                    if result.len() < start {
                        payload = result
                    }
                }
                "ocr" => {
                    // Retain the model for this job only. Resolve add-ons under the same grants as a single-file request.
                    let readers = self
                        .readers
                        .get_or_init(|| {
                            let (folders, _) = auto.addon_roots();
                            ocr::recognizers_within(&self.ocr, Some(&folders), &|p| auto.readable(p))
                        })
                        .as_ref()
                        .map_err(|msg| error(msg.to_owned()))?;
                    let scan = ocr::recognize_file(name, payload, None, self.ocr.clone(), readers, self.javascript, |_, _| true)
                        .map_err(|why| error(why.to_string()))?;
                    let skipped = scan.pages.iter().filter(|p| p.skipped.is_some()).count();
                    entries.push(json!({"words":scan.words(),"step":stage,"skipped_pages":skipped}));
                    payload = scan.bytes;
                    continue;
                }
                _ => return Err(failed("unknown batch step")),
            }
            entries.push(json!({"bytes_before":start,"bytes_after":payload.len(),"step":stage}))
        }
        Ok((payload, entries))
    }
}
fn linked(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}
fn absolute(input: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(input).map_err(failed)?;
    for prefix in path.ancestors() {
        match prefix.canonicalize() {
            Ok(mut root) => {
                let suffix = path.strip_prefix(prefix).map_err(failed)?;
                root.push(suffix);
                return crate::lexical(&root).ok_or_else(|| failed("invalid batch path"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if prefix.symlink_metadata().is_ok() {
                    return Err(failed("broken link in batch path"));
                }
            }
            Err(e) => return Err(failed(e)),
        }
    }
    Err(failed("invalid batch path"))
}
#[derive(Default)]
struct Discovery {
    files: BTreeMap<PathBuf, PathBuf>,
    skipped: Vec<Value>,
    seen: HashSet<PathBuf>,
    visited: usize,
}

fn skip(path: &Path, why: &str) -> Value {
    json!({"status":"skipped","path":path.to_string_lossy(),"reason":why})
}
impl Discovery {
    fn walk(&mut self, path: &Path, relative: &Path, out: &Path, recursive: bool, depth: usize) -> Result<()> {
        let mut todo = vec![(path.to_owned(), relative.to_owned(), depth)];
        while let Some((here, rel, level)) = todo.pop() {
            if self.visited >= MAX_ENTRIES || level > MAX_DEPTH {
                return Err(failed("batch discovery exceeds 10000 entries or 64 folder levels"));
            }
            self.visited += 1;
            if level != 0 && here.starts_with(out) {
                continue;
            }
            let info = here.symlink_metadata().map_err(|e| failed(format!("{}: {e}", here.display())))?;
            if linked(&info) || (!info.is_dir() && !info.is_file()) {
                self.skipped.push(skip(&here, "link or special file"));
                continue;
            }
            if (!recursive && level != 0 && info.is_dir()) || !self.seen.insert(here.clone()) {
                continue;
            }
            if info.is_file() {
                self.files.insert(here, rel);
                continue;
            }
            let offset = todo.len();
            for result in std::fs::read_dir(&here).map_err(failed)? {
                if self.visited + todo.len() >= MAX_ENTRIES {
                    return Err(failed("batch discovery exceeds 10000 entries"));
                }
                let entry = result.map_err(failed)?;
                todo.push((entry.path(), rel.join(entry.file_name()), level + 1))
            }
            todo[offset..].sort_unstable_by(|l, r| r.0.cmp(&l.0));
        }
        Ok(())
    }
}
fn candidate(target: &Path, n: usize) -> Result<PathBuf> {
    if n == 1 {
        return Ok(target.to_owned());
    }
    let mut name = target.file_stem().ok_or_else(|| failed("output has no stem"))?.to_os_string();
    name.push(format!(" ({n}).pdf"));
    Ok(target.with_file_name(name))
}
pub(crate) fn publish(target: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let folder = target.parent().ok_or_else(|| failed("output has no parent"))?;
    std::fs::create_dir_all(folder).map_err(failed)?;
    let mut writer = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
    writer.write_all(bytes).map_err(failed)?;
    writer.as_file().sync_all().map_err(failed)?;
    for i in 1..=MAX_ENTRIES {
        let file = candidate(target, i)?;
        let Err(problem) = writer.persist_noclobber(&file) else { return Ok(file) };
        if problem.error.kind() != std::io::ErrorKind::AlreadyExists && file.symlink_metadata().is_err() {
            return Err(failed(problem.error));
        }
        writer = problem.file;
    }
    Err(failed("all 10000 output names are occupied"))
}

#[derive(Default)]
struct BatchLog {
    rows: Vec<Value>,
    done: usize,
    errors: usize,
    skipped: usize,
    stopped: bool,
    text: String,
}
impl BatchLog {
    fn add(&mut self, row: Value) {
        use std::fmt::Write;
        let clean = |s: &str| s.replace('\\', "\\\\").replace('\r', "\\r").replace('\n', "\\n");
        let value = |key: &str| clean(row[key].as_str().unwrap_or_default());
        let status = value("status");
        let _ = write!(self.text, "{}: {status}: ", value("path"));
        match status.as_str() {
            "error" => {
                self.errors += 1;
                self.text.push_str(&value("error"))
            }
            "skipped" => {
                self.skipped += 1;
                self.text.push_str(&value("reason"))
            }
            _ => {
                self.done += usize::from(status == "ok");
                let _ = write!(self.text, "output: {} steps: {}", value("output"), clean(&row["steps"].to_string()));
            }
        }
        self.text.push('\n');
        self.rows.push(row)
    }
    fn finish(mut self, dry: bool) -> Value {
        use std::fmt::Write;
        let _ = write!(self.text, "completed: {}, failed: {}, skipped: {}", self.done, self.errors, self.skipped);
        let mut report = json!({"dry_run":dry,"completed":self.done,"failed":self.errors,"skipped":self.skipped,"stopped":self.stopped});
        report["files"] = Value::Array(self.rows);
        report["log"] = Value::String(self.text);
        report
    }
}
impl Automation {
    pub fn resolve_path(&self, path: &str, write: bool) -> Result<PathBuf> {
        self.resolve(path, write)
    }
    fn batch_files(&self, a: &Args, out: &Path) -> Result<Discovery> {
        let inputs = a.strs("paths")?;
        if !(1..=1000).contains(&inputs.len()) {
            return Err(Args::wrong("paths", "1 to 1000 files or folders"));
        }
        let recursive = a.opt_bool("recursive")? == Some(true);
        let mut inventory = Discovery::default();
        for input in inputs {
            let resolved = self.resolve(input, false)?;
            let source = self.root.as_deref().unwrap_or(Path::new("")).join(input);
            if linked(&source.symlink_metadata().map_err(failed)?) {
                return Err(failed("input roots must be regular files or folders, not links"));
            }
            let path = absolute(&resolved)?;
            let rel = if path.is_dir() {
                if path.starts_with(out) {
                    return Err(failed("out_dir must not contain an input folder or equal it"));
                }
                Path::new("")
            } else {
                Path::new(path.file_name().ok_or_else(|| failed("input has no name"))?)
            };
            inventory.walk(&path, rel, out, recursive, 0)?;
        }
        Ok(inventory)
    }
    fn batch_target(&self, out: &Path, relative: &Path) -> Result<PathBuf> {
        let path = out.join(relative).with_extension("pdf");
        let resolved = self.resolve(path.to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?;
        let parent = resolved.parent().ok_or_else(|| failed("output has no parent"))?;
        if !absolute(parent)?.starts_with(out) {
            return Err(failed("output path leaves out_dir"));
        }
        Ok(resolved)
    }
    pub(crate) fn doc_batch(&self, a: &Args) -> Result<Value> {
        let recipe = Recipe::parse(self, a)?;
        let dry = a.opt_bool("dry_run")? == Some(true);
        let stop = a.opt_bool("stop_on_error")? == Some(true);
        let out = absolute(&self.resolve(a.str("out_dir")?, true)?)?;
        let found = self.batch_files(a, &out)?;
        let mut report = BatchLog::default();
        for skipped in found.skipped {
            report.add(skipped)
        }
        let mut planned = HashSet::new();
        for (path, relative) in found.files {
            if report.stopped || !recipe.accepts(&path) {
                report.add(skip(&path, if report.stopped { "stopped after error" } else { "unsupported input extension" }));
                continue;
            }
            let work = || -> Result<Value> {
                let target = self.batch_target(&out, &relative)?;
                if dry {
                    for i in 1..=MAX_ENTRIES {
                        let name = candidate(&target, i)?;
                        if !planned.contains(&name) && name.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
                            let shown = name.to_string_lossy().replace('\\', "/");
                            planned.insert(name);
                            return Ok(json!({"status":"planned","steps":recipe.steps,"output":shown}));
                        }
                    }
                    return Err(failed("all 10000 output names are occupied"));
                }
                let resolved = self.resolve(path.to_str().ok_or_else(|| failed("input path is not UTF-8"))?, false)?;
                let m = path.symlink_metadata().map_err(failed)?;
                if !m.is_file() || linked(&m) || absolute(&resolved)? != path {
                    return Err(failed("input path changed after discovery"));
                }
                let (bytes, log) = recipe.process(self, &resolved)?;
                let confirmed = self.batch_target(&out, &relative)?;
                if target != confirmed {
                    return Err(failed("output path changed after discovery"));
                }
                let published = publish(&confirmed, &bytes)?;
                let mut item = json!({"output":published.to_string_lossy(),"status":"ok","bytes":bytes.len()});
                item["steps"] = Value::Array(log);
                Ok(item)
            };
            let mut row = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(failed("batch conversion panicked; no output was published")))
            {
                Ok(value) => value,
                Err(error) => {
                    report.stopped = stop;
                    json!({"status":"error","error":error.to_string()})
                }
            };
            row["path"] = json!(path.to_string_lossy());
            report.add(row)
        }
        Ok(report.finish(dry))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_limits_fail_before_reading_another_entry() {
        let mut discovery = Discovery { files: BTreeMap::new(), skipped: Vec::new(), seen: HashSet::new(), visited: MAX_ENTRIES };
        assert!(discovery.walk(Path::new("absent"), Path::new(""), Path::new("output"), true, 0).unwrap_err().to_string().contains("10000"));
        discovery.visited = 0;
        assert!(discovery.walk(Path::new("absent"), Path::new(""), Path::new("output"), true, MAX_DEPTH + 1).unwrap_err().to_string().contains("64"));
    }

    #[test]
    fn doc_batch_dry_run_lists_outputs_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("input")).unwrap();
        let pdf = Session::new().create_from_text("Doc", "Hello").unwrap();
        std::fs::write(dir.path().join("input/a.pdf"), &*pdf).unwrap();
        let auto = Automation::new().with_root(dir.path()).unwrap();
        let report = auto.doc_batch(&Args(&json!({"paths":["input"],"steps":["optimize"],"out_dir":"out","dry_run":true}))).unwrap();
        assert_eq!(report["dry_run"], true, "{report}");
        assert_eq!(report["completed"], 0, "{report}");
        assert_eq!(report["failed"], 0, "{report}");
        assert_eq!(report["files"][0]["status"], "planned", "{report}");
        assert!(report["files"][0]["output"].as_str().unwrap().ends_with("out/a.pdf"), "{report}");
        assert!(!dir.path().join("out").exists());
    }

    #[test]
    fn batch_log_names_failed_file_step_and_reason() {
        let recipe = Recipe {
            steps: vec!["optimize"],
            images: optimize::ImageSettings::REDUCE,
            mono: optimize::MonoSettings::REDUCE,
            ocr: ocr::OcrSettings::default(),
            javascript: false,
            readers: Default::default(),
        };

        let input_dir = tempfile::tempdir().expect("input dir");
        let out_dir = tempfile::tempdir().expect("out dir");
        let input = input_dir.path().join("broken.pdf");
        std::fs::write(&input, b"broken").expect("broken input");
        let input_str = input.to_str().expect("input path is UTF-8");
        let out_str = out_dir.path().to_str().expect("out path is UTF-8");

        let process_result = recipe.process(&Automation::new(), &input);
        let process_error = match process_result {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        };
        assert!(process_error.contains("optimize"), "step error should name the failed step: {process_error}");

        let automation = Automation::new();
        let args_value = json!({"steps":["optimize"],"paths":[input_str],"out_dir":out_str});
        let args = Args(&args_value);
        let result = automation.doc_batch(&args).expect("batch should return a report even when a file fails");
        let Some(log) = result.get("log").and_then(|value| value.as_str()) else {
            panic!("batch result should carry a plain-text per-file log: {result}");
        };
        assert!(log.contains("broken.pdf"), "log should name the failed file: {log}");
        assert!(log.contains("optimize"), "log should name the failed step: {log}");
        assert!(log.contains(&process_error), "log should give the failure reason: {log}");
    }
    #[test]
    fn batch_log_reports_success_error_and_escaped_paths() {
        let pdf_bytes = Session::new().create_from_text("Original", "Original text").expect("pdf fixture").as_ref().clone();

        let input_dir = tempfile::tempdir().expect("input dir");
        let out_dir = tempfile::tempdir().expect("out dir");
        let good = input_dir.path().join("good.pdf");
        std::fs::write(&good, &pdf_bytes).expect("good input");
        let good_str = good.to_str().expect("input path is UTF-8");
        let out_str = out_dir.path().to_str().expect("out path is UTF-8");
        let automation = Automation::new();
        let args_value = json!({"steps":["optimize"],"paths":[good_str],"out_dir":out_str});
        let args = Args(&args_value);
        let result = automation.doc_batch(&args).expect("batch should succeed for a valid pdf");
        let Some(log) = result.get("log").and_then(|value| value.as_str()) else {
            panic!("batch result should carry a plain-text per-file log: {result}");
        };
        let published = out_dir.path().join("good.pdf").canonicalize().expect("published output");
        let published = published.to_str().expect("published path is UTF-8");
        let out_escaped = published.replace('\\', "\\\\").replace('\r', "\\r").replace('\n', "\\n");
        assert!(log.contains(&format!(": ok: output: {out_escaped} steps:")), "log should name the published output: {log}");
        assert!(log.contains("optimize"), "log should report the successful step result: {log}");
        assert!(log.contains("ok"), "log should mark the successful file: {log}");
        let lower = log.to_ascii_lowercase();
        assert!(lower.contains("completed"), "log should report final completed count: {log}");
        assert!(lower.contains("failed"), "log should report final failed count: {log}");
        assert!(lower.contains("skipped"), "log should report final skipped count: {log}");

        let broken = input_dir.path().join("broken.pdf");
        std::fs::write(&broken, b"broken").expect("broken input");
        let broken_str = broken.to_str().expect("input path is UTF-8");
        let args_value = json!({"steps":["optimize"],"paths":[broken_str],"out_dir":out_str});
        let args = Args(&args_value);
        let result = automation.doc_batch(&args).expect("batch should return a report even when a file fails");
        let Some(log) = result.get("log").and_then(|value| value.as_str()) else {
            panic!("batch result should carry a plain-text per-file log: {result}");
        };
        assert!(log.contains("error"), "log should explicitly mark the failed file as an error: {log}");

        // Newlines are valid in POSIX filenames but Windows rejects control
        // characters in filenames, so the escaped-path check only runs there.
        if cfg!(unix) {
            let escaped = input_dir.path().join("a\nb.pdf");
            std::fs::write(&escaped, b"broken").expect("escaped input");
            let escaped_str = escaped.to_str().expect("input path is UTF-8");
            // A literal backslash followed by n must not log the same as a newline.
            let literal = input_dir.path().join(r"a\nb.pdf");
            std::fs::write(&literal, b"broken").expect("literal backslash input");
            let literal_str = literal.to_str().expect("input path is UTF-8");
            let args_value = json!({"steps":["optimize"],"paths":[escaped_str, literal_str],"out_dir":out_str});
            let args = Args(&args_value);
            let result = automation.doc_batch(&args).expect("batch should return a report for a newline path");
            let Some(log) = result.get("log").and_then(|value| value.as_str()) else {
                panic!("batch result should carry a plain-text per-file log: {result}");
            };
            assert!(log.contains(r"a\nb.pdf: error"), "log should escape newlines in paths: {log}");
            assert!(log.contains(r"a\\nb.pdf: error"), "log should escape a literal backslash: {log}");
            assert!(!log.contains("a\nb.pdf"), "log should not contain a raw newline in a path: {log}");
        }
    }
}
