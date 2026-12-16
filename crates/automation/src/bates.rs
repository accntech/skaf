use std::io::Write;

use baya_pdf_engine::{Edit, HeaderFooter};
use serde_json::{Value, json};

use super::error::{Result, failed};
use super::json::Args;
use super::printing::bad;
use super::{Arc, Automation, Path, PathBuf};

const MAX_BATES_BYTES: u64 = 512 * 1024 * 1024;

use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    io::ErrorKind,
};
use tempfile::{NamedTempFile, TempPath};
struct Sequence<'v> {
    number: u64,
    width: u8,
    left: &'v str,
    right: &'v str,
}
impl<'v> Sequence<'v> {
    fn parse(a: &Args<'v>) -> Result<Self> {
        let width = match a.opt_int("digits")?.unwrap_or(6) {
            n @ 1..=12 => n as u8,
            _ => return Err(bad("digits must be from 1 to 12")),
        };
        let number = match a.get("start_number") {
            Some(v) => v.as_u64().filter(|&n| n != 0).ok_or_else(|| bad("start_number must be an integer of at least 1"))?,
            None => 1,
        };
        let left = a.opt_str("prefix")?.unwrap_or_default();
        let right = a.opt_str("suffix")?.unwrap_or_default();
        for word in [left, right] {
            if word.chars().nth(128).is_some() || word.contains('#') || word.contains(">>") {
                return Err(bad("prefix and suffix must be at most 128 characters and cannot contain # or >>"));
            }
        }
        Ok(Self { number, width, left, right })
    }
    fn stamp(&self, pages: usize) -> Edit {
        let mut settings = HeaderFooter::default();
        settings.text[4] = format!("<<Bates Number#{}#{}#{}#{}>>", self.width, self.number, self.left, self.right);
        Edit::AddHeaderFooter { settings, pages: (0..pages).collect(), replace: false }
    }
}
fn stage(target: &Path, data: &[u8]) -> Result<TempPath> {
    let dir = target.parent().ok_or_else(|| failed("output has no parent directory"))?;
    let mut file = NamedTempFile::new_in(dir).map_err(failed)?;
    file.write_all(data).and_then(|_| file.as_file().sync_all()).map_err(failed)?;
    Ok(file.into_temp_path())
}
fn install(file: TempPath, target: &Path) -> Result<()> {
    if let Err(problem) = file.persist_noclobber(target) {
        if problem.error.kind() == ErrorKind::AlreadyExists {
            return Err(failed(format!("output appeared after preflight; refusing to replace it: {}", target.display())));
        }
        return Err(failed(problem.error));
    }
    Ok(())
}
pub(super) fn publish_new(path: &Path, bytes: &[u8]) -> Result<()> {
    install(stage(path, bytes)?, path)
}

impl Automation {
    pub(crate) fn doc_bates_multi(&mut self, args: &Args) -> Result<Value> {
        let files = args.0["files"].as_array().ok_or_else(|| bad("files must be an array"))?;
        if !(1..=1000).contains(&files.len()) {
            return Err(bad("files must contain 1 to 1000 entries"));
        }
        let mut seq = Sequence::parse(args)?;
        let dry = args.opt_bool("dry_run")? == Some(true);
        let mut targets = Vec::with_capacity(files.len());
        let mut sources = Vec::with_capacity(files.len());
        for row in files {
            let required =
                |key: &str| row[key].as_str().filter(|v| !v.is_empty()).ok_or_else(|| bad(format!("each file needs a non-empty {key} path")));
            let name = required("input")?;
            let display = required("output")?;
            let input = self.resolve(name, false)?;
            let output = self.resolve(display, true)?;
            if output.symlink_metadata().is_ok() {
                return Err(failed(format!("output already exists; refusing to replace it: {display}")));
            }
            let parent = output.parent().ok_or_else(|| failed(format!("output has no parent directory: {display}")))?;
            if !parent.is_dir() {
                return Err(failed(format!("output directory does not exist: {}", parent.display())));
            }
            sources.push((name, input, Args(row).opt_str("password")?));
            targets.push((display.to_owned(), output));
        }
        check_unique_outputs(&targets, dry)?;
        let mut reports = Vec::with_capacity(files.len());
        let mut staged = vec![];
        let mut remaining = MAX_BATES_BYTES;
        let mut available = MAX_BATES_BYTES;
        // Inspect and stamp the same open document. Hold only temporary names until every range is known.
        for (i, ((name, source, password), (label, dest))) in sources.into_iter().zip(&targets).enumerate() {
            let resolved = self.resolve(name, false)?;
            if source != resolved {
                return Err(failed("input path changed after preflight"));
            }
            let limit = || failed("combined Bates input exceeds the 512 MiB safety limit");
            if resolved.metadata().map_err(failed)?.len() > remaining {
                return Err(limit());
            }
            let data = baya_pdf_engine::input::read_limited(&resolved, remaining).map_err(failed)?;
            remaining = remaining.checked_sub(data.len() as u64).ok_or_else(limit)?;
            let title = resolved.file_name().unwrap_or_default().to_string_lossy();
            let id = self.session.open(title.as_ref(), Some(resolved.to_string_lossy().into_owned()), Arc::new(data), password).map_err(failed)?;
            let result: Result<Value> = (|| {
                let pages = self.session.get(id).ok_or_else(|| failed("opened document disappeared during Bates preflight"))?.info.pages.len();
                let offset = pages.checked_sub(1).ok_or_else(|| failed(format!("{name} has no pages to number")))?;
                let last = seq.number.checked_add(offset as u64).ok_or_else(|| failed(format!("Bates number range overflows for {name}")))?;
                let mut row = json!({"first":seq.number,"last":last,"input":name,"output":label,"pages":pages});
                if !dry {
                    row["output"] = json!(dest);
                    let bytes = self.session.apply(id, seq.stamp(pages)).and_then(|_| self.session.save_full_bytes(id)).map_err(failed);
                    let file = bytes.and_then(|data| {
                        let left = available
                            .checked_sub(data.len() as u64)
                            .ok_or_else(|| failed("combined Bates output exceeds the 512 MiB safety limit"))?;
                        if self.resolve(label, true)? != *dest {
                            return Err(failed("output path changed after preflight"));
                        }
                        let file = stage(dest, &data)?;
                        available = left;
                        Ok(file)
                    });
                    staged.push(file);
                }
                if i + 1 < files.len() {
                    seq.number = last.checked_add(1).ok_or_else(|| failed(format!("Bates sequence overflows after {name}")))?
                }
                Ok(row)
            })();
            self.session.close(id);
            reports.push(result?);
        }
        let mut result = json!({"dry_run":dry});
        if !dry {
            let mut ok = 0;
            for ((row, file), (label, path)) in reports.iter_mut().zip(staged).zip(targets) {
                let published = file.and_then(|file| {
                    if self.resolve(&label, true)? != path {
                        return Err(failed("output path changed after preflight"));
                    }
                    install(file, &path)
                });
                match published {
                    Ok(()) => {
                        ok += 1;
                        row["status"] = json!("ok")
                    }
                    Err(e) => {
                        row["status"] = json!("error");
                        row["error"] = json!(e.to_string())
                    }
                }
            }
            result["completed"] = json!(ok);
            result["failed"] = json!(reports.len() - ok);
        }
        result["files"] = Value::Array(reports);
        Ok(result)
    }
}

fn duplicate(label: &str) -> super::ToolError {
    failed(format!("two files use the same output path: {label}"))
}
fn probe_error(label: &str, error: std::io::Error) -> super::ToolError {
    if error.kind() == ErrorKind::AlreadyExists { duplicate(label) } else { failed(format!("could not validate output path {label}: {error}")) }
}
#[cfg(not(windows))]
fn output_probe_name(path: &Path) -> std::io::Result<OsString> {
    path.file_name().map(OsString::from).ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "output has no file name"))
}
#[cfg(windows)]
fn output_probe_name(path: &Path) -> std::io::Result<OsString> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let raw = path.file_name().ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "output has no file name"))?;
    if path.as_os_str().encode_wide().take(4).eq([92, 92, 63, 92]) {
        return Ok(raw.to_owned());
    }
    let wide: Vec<u16> = raw.encode_wide().collect();
    let end = wide.iter().rposition(|c| !matches!(*c, 32 | 46)).map_or(0, |i| i + 1);
    Ok(OsString::from_wide(&wide[..end]))
}
#[cfg(windows)]
fn comparison_key(name: &OsString) -> Vec<u32> {
    use std::os::windows::ffi::OsStrExt;
    char::decode_utf16(name.encode_wide())
        .map(|x| {
            let ch = match x {
                Err(e) => return u32::from(e.unpaired_surrogate()) + 0x110000,
                Ok(c) => c,
            };
            let mut upper = ch.to_uppercase();
            let first = upper.next().unwrap_or(ch);
            if upper.next().is_none() { first as u32 } else { ch as u32 }
        })
        .collect()
}
#[cfg(windows)]
fn probe_files_for_resolved_outputs(dir: &Path, files: Vec<(&str, OsString)>) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut spec = std::fs::OpenOptions::new();
    spec.share_mode(0).create_new(true).custom_flags(0x0400_0000).write(true);
    let _handles = files.into_iter().map(|(label, name)| spec.open(dir.join(name)).map_err(|e| probe_error(label, e))).collect::<Result<Vec<_>>>()?;
    Ok(())
}
fn check_unique_outputs(targets: &[(String, PathBuf)], dry: bool) -> Result<()> {
    if targets.len() < 2 {
        return Ok(());
    }
    let mut dirs = BTreeMap::<PathBuf, Vec<(&str, OsString)>>::new();
    for (label, path) in targets {
        let parent = path.parent().ok_or_else(|| failed(format!("output has no parent directory: {label}")))?;
        let key = parent.canonicalize().map_err(failed)?;
        dirs.entry(key).or_default().push((label.as_str(), output_probe_name(path).map_err(failed)?))
    }
    for (folder, entries) in dirs {
        if dry {
            let mut seen = HashSet::with_capacity(entries.len());
            for (label, file) in &entries {
                #[cfg(windows)]
                let file = comparison_key(file);
                if !seen.insert(file) {
                    return Err(duplicate(label));
                }
            }
            continue;
        }
        let probe = match tempfile::tempdir_in(&folder) {
            Ok(dir) => dir,
            #[cfg(windows)]
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                probe_files_for_resolved_outputs(&folder, entries)?;
                continue;
            }
            Err(e) => return Err(failed(e)),
        };
        for (label, file) in entries {
            std::fs::File::create_new(probe.path().join(file)).map_err(|e| probe_error(label, e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_unique_outputs;

    #[test]
    fn dry_run_path_check_creates_no_probe_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("same.pdf");
        let targets = vec![("first.pdf".into(), path.clone()), ("second.pdf".into(), path)];
        assert!(check_unique_outputs(&targets, true).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn dry_run_detects_output_parent_aliases_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        let first = dir.path().join("same.pdf");
        let second = alias.join("same.pdf");
        let targets = vec![("first.pdf".into(), first), ("second.pdf".into(), second)];
        assert!(check_unique_outputs(&targets, true).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn long_output_names_fit_in_probe_directory() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join(format!("{}.pdf", "a".repeat(220)));
        let second = dir.path().join(format!("{}.pdf", "b".repeat(220)));
        let targets = vec![("first.pdf".into(), first), ("second.pdf".into(), second)];
        assert!(check_unique_outputs(&targets, false).is_ok());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    // Not on macOS: APFS keeps only UTF-8 file names, so no output there can have such a name, and
    // creating the probe fails before the check runs.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn output_probe_paths_preserve_non_utf8_names() {
        use std::os::unix::ffi::OsStringExt;
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join(std::ffi::OsString::from_vec(vec![b'o', 0xff]));
        let second = dir.path().join(std::ffi::OsString::from_vec(vec![b'o', 0xfe]));
        let targets = vec![("first.pdf".into(), first), ("second.pdf".into(), second)];
        assert!(check_unique_outputs(&targets, false).is_ok());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn windows_probe_names_trim_only_non_verbatim_paths() {
        use std::ffi::OsString;
        use std::path::Path;

        let normal = Path::new(r"C:\root\report.pdf. ");
        assert_eq!(super::output_probe_name(normal).unwrap(), OsString::from("report.pdf"));

        let verbatim = Path::new(r"\\?\C:\root\report.pdf. ");
        assert_eq!(super::output_probe_name(verbatim).unwrap(), OsString::from("report.pdf. "));
    }

    #[cfg(windows)]
    #[test]
    fn dry_run_detects_case_only_output_collisions_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("Case.pdf");
        let second = dir.path().join("CASE.pdf");
        let targets = vec![("first.pdf".into(), first), ("second.pdf".into(), second)];
        assert!(check_unique_outputs(&targets, true).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn permission_denied_child_directory_uses_delete_on_close_file_probes() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let identity = Command::new("whoami.exe").args(["/user", "/fo", "csv", "/nh"]).output().unwrap();
        assert!(identity.status.success());
        let identity = String::from_utf8(identity.stdout).unwrap();
        let sid = identity.split('"').nth(3).unwrap();
        let acl = Command::new("icacls.exe").arg(dir.path()).arg("/deny").arg(format!("*{sid}:(AD)")).status().unwrap();
        assert!(acl.success());

        // Where the deny entry does not bind the test's own account (it did not on CI's Windows image),
        // there is no denied folder to probe.
        if !matches!(tempfile::tempdir_in(dir.path()), Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied) {
            return;
        }
        let direct_probe = dir.path().join("direct-probe");
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&direct_probe).unwrap();
        drop(file);
        std::fs::remove_file(&direct_probe).unwrap();

        let targets = vec![("first.pdf".into(), dir.path().join("first.pdf")), ("second.pdf".into(), dir.path().join("second.pdf"))];
        assert!(check_unique_outputs(&targets, false).is_ok());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
