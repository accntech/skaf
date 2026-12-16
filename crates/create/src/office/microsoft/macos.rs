use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use craft_pdf::cos::{Document, SaveOptions, write_full};

use super::super::native::{OUTPUT_LIMIT, Run, WorkDir, oversized, read_pdf, run_bounded, run_bounded_with};
use super::{AUTOMATION, Application, CreateError, log_message};

const OSASCRIPT: &str = "/usr/bin/osascript";

impl Application {
    fn bundle_id(self) -> &'static str {
        match self {
            Self::Word => "com.microsoft.Word",
            Self::Excel => "com.microsoft.Excel",
            Self::PowerPoint => "com.microsoft.Powerpoint",
        }
    }

    fn documents(self) -> &'static str {
        match self {
            Self::Word => "documents",
            Self::Excel => "workbooks",
            Self::PowerPoint => "presentations",
        }
    }

    fn render_script(self, template: &str) -> String {
        template
            .replace("__INSTANCE_HELPERS__", include_str!("instance.applescript"))
            .replace("__APP_ID__", self.bundle_id())
            .replace("__DOCUMENTS__", self.documents())
    }

    fn script(self) -> String {
        let (open, save) = match self {
            Self::Word => (
                "open inputFile confirm conversions false read only true add to recent files false password document \"\" password template \"\"",
                "save as ownedDoc file name outputPath file format format PDF add to recent files false",
            ),
            Self::Excel => (
                "open workbook workbook file name inputFile update links do not update links read only true password \"\" write reserved password \"\" ignore read only recommended true editable true add to mru false",
                include_str!("excel.applescript"),
            ),
            Self::PowerPoint => ("open inputFile", "save ownedDoc in outputFile as save as PDF"),
        };
        self.render_script(include_str!("macos.applescript"))
            .replace("__ALLOW_MISSING_SECURITY__", if self == Self::PowerPoint { "true" } else { "false" })
            .replace("__OPEN__", open)
            .replace("__SAVE__", save)
    }
}

struct OwnedApp {
    app: Application,
    cache: PathBuf,
    token: String,
}

#[derive(Default)]
pub(crate) struct Batch {
    owned: Vec<OwnedApp>,
}

impl Batch {
    fn record_launch(&mut self, app: Application, cache: &Path, marker: &Path) {
        let Ok(token) = fs::read_to_string(marker) else {
            return;
        };
        let token = token.trim();
        if !token.is_empty() {
            self.preserve(app);
            self.owned.push(OwnedApp { app, cache: cache.to_owned(), token: token.to_owned() });
        }
    }

    fn preserve(&mut self, app: Application) {
        self.owned.retain(|entry| entry.app != app);
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        if self.owned.is_empty() {
            return;
        }
        let _automation = AUTOMATION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in &self.owned {
            let Ok(_lock) = lock_office(&entry.cache, Duration::from_secs(1)) else {
                continue;
            };
            let mut command = Command::new(OSASCRIPT);
            command
                .arg("-e")
                .arg(entry.app.render_script(include_str!("quit.applescript")))
                .arg(&entry.token)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = run_bounded(command, Duration::from_secs(5), None, false);
        }
    }
}

fn installed(app: Application) -> io::Result<bool> {
    let name = format!("Microsoft {app}.app");
    if Path::new("/Applications").join(&name).is_dir()
        || env::var_os("HOME").is_some_and(|home| PathBuf::from(home).join("Applications").join(name).is_dir())
    {
        return Ok(true);
    }
    // Launch Services knows about applications installed outside the standard folders.
    let log_dir = WorkDir::new()?;
    let log = File::create(log_dir.0.join("installed"))?;
    let mut command = Command::new(OSASCRIPT);
    command
        .args([
            "-l",
            "JavaScript",
            "-e",
            "function run(argv) { ObjC.import('AppKit'); return !$.NSWorkspace.sharedWorkspace.URLForApplicationWithBundleIdentifier(argv[0]).isNil(); }",
            app.bundle_id(),
        ])
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(Stdio::null());
    match run_bounded(command, Duration::from_secs(5), None, false)? {
        Run::Exited(status) if status.success() => match fs::read_to_string(log_dir.0.join("installed"))?.trim() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(io::Error::other("unexpected response from Launch Services")),
        },
        _ => Err(io::Error::other("Launch Services did not report whether the app is installed")),
    }
}

fn lock_office(cache: &Path, timeout: Duration) -> io::Result<File> {
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(cache.join("automation.lock"))?;
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "another Baya PDF Office conversion is still running"));
            }
            Err(TryLockError::Error(err)) => return Err(err),
        }
    }
}

struct StagedFiles {
    input: PathBuf,
    output: PathBuf,
    excel: bool,
    retained: bool,
}

impl StagedFiles {
    fn new(cache: &Path, unique: &str, extension: &str, bytes: &[u8], excel: bool) -> io::Result<Self> {
        // Office can reuse its sandbox access only when document paths share a stable folder.
        let input = cache.join(format!("{unique}.{extension}"));
        let output = cache.join(format!("{unique}.pdf"));
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&input)?;
        let staged = Self { input, output, excel, retained: false };
        file.write_all(bytes)?;
        Ok(staged)
    }

    fn exports(&self) -> impl Iterator<Item = PathBuf> + '_ {
        let marker = self.excel.then(|| sibling_export(&self.output, ".sheets"));
        // Excel may fail before writing the marker. Identify partial exports by the
        // exact output stem and a numeric sheet suffix, even when an index is missing.
        let directory = self.output.parent().filter(|_| self.excel);
        let entries = directory.and_then(|dir| fs::read_dir(dir).ok());
        let sheets = entries.into_iter().flat_map(|entries| entries.filter_map(Result::ok)).filter_map(|entry| {
            let name = entry.file_name();
            let output_name = self.output.file_name()?.to_str()?;
            let suffix = name.to_str()?.strip_prefix(output_name)?;
            let index = suffix.strip_prefix('.')?.strip_suffix(".pdf")?;
            (!index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())).then(|| entry.path())
        });
        std::iter::once(self.output.clone()).chain(marker).chain(sheets)
    }

    fn exceeds_output_limit(&self, limit: u64) -> bool {
        self.exports()
            .filter_map(|path| fs::symlink_metadata(path).ok())
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len())
            .try_fold(limit, u64::checked_sub)
            .is_none()
    }
}

impl Drop for StagedFiles {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        for path in std::iter::once(self.input.clone()).chain(self.exports()) {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) fn convert(
    app: Application,
    extension: &str,
    bytes: &[u8],
    timeout: Duration,
    error: &impl Fn(String) -> CreateError,
    batch: Option<&mut Batch>,
) -> Result<Option<Vec<u8>>, CreateError> {
    if !installed(app).map_err(|err| error(format!("installation check failed: {err}")))? {
        return Ok(None);
    }
    let prepare_error = |err| error(format!("couldn't prepare its temporary conversion files: {err}"));
    let home = env::var_os("HOME").ok_or_else(|| error("couldn't locate the user’s Library folder".into()))?;
    let cache = PathBuf::from(home).join("Library/Caches/app.baya-pdf.desktop/office");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&cache).map_err(prepare_error)?;
    if !fs::symlink_metadata(&cache).map_err(prepare_error)?.is_dir() {
        return Err(error("couldn't stage the document in a private cache folder".into()));
    }
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).map_err(prepare_error)?;
    let cache = fs::canonicalize(cache).map_err(prepare_error)?;
    let _lock = lock_office(&cache, timeout).map_err(|err| error(format!("automation couldn’t start: {err}")))?;
    let mut job = WorkDir::new_in(&cache).map_err(prepare_error)?;
    let directory = &job.0;
    let unique = directory.file_name().and_then(|name| name.to_str()).ok_or_else(|| error("couldn't name the temporary document".into()))?;
    let mut staged = StagedFiles::new(&cache, unique, extension, bytes, app == Application::Excel).map_err(prepare_error)?;
    let state = directory.join("automation-security.txt");
    let ownership = directory.join("launched.txt");
    let script = directory.join("convert.applescript");
    let log = directory.join("conversion.log");
    fs::write(&script, app.script()).map_err(prepare_error)?;

    let marker = if batch.is_some() { ownership.as_path() } else { Path::new("") };
    let args = [&script as &Path, &staged.input, &staged.output, &state, marker];
    let started = Instant::now();
    let mut result = run_script(args, &log, timeout, "convert", Some(&staged));
    if matches!(&result, Ok(Run::Exited(status)) if !status.success()) && !state.exists() && log_message(&log).ends_with("(-609)") {
        // A cold Office launch can disconnect before the first Apple event is delivered.
        // Retry only before the script has changed settings or opened a document.
        std::thread::sleep(Duration::from_millis(750));
        let remaining = timeout.saturating_sub(started.elapsed());
        if !remaining.is_zero() {
            result = run_script(args, &log, remaining, "convert", Some(&staged));
        }
    }
    let reason = match result {
        Ok(Run::Exited(status)) if status.success() => {
            if let Some(batch) = batch {
                batch.record_launch(app, &cache, &ownership);
            }
            if staged.exceeds_output_limit(OUTPUT_LIMIT) {
                return Err(error(oversized()));
            }
            return if staged.excel { collect_excel(&staged.output, error).map(Some) } else { read_pdf(&staged.output, error).map(Some) };
        }
        Ok(Run::Exited(status)) => {
            let log = log_message(&log);
            if log.is_empty() { format!("couldn't export a PDF ({status})") } else { format!("couldn't export a PDF: {log}") }
        }
        Ok(Run::TimedOut) => format!("didn't finish within {} seconds", timeout.as_secs()),
        Ok(Run::TooLarge) => format!("export was stopped because {}", oversized()),
        Err(err) => format!("couldn't complete AppleScript automation: {err}"),
    };
    // The state file is created before changing settings or opening a document.
    if state.is_file()
        && !matches!(run_script(args, &directory.join("cleanup.log"), Duration::from_secs(5), "cleanup", None), Ok(Run::Exited(status)) if status.success())
    {
        if let Some(batch) = batch {
            batch.preserve(app);
        }
        let message = format!(
            "{reason}. Office cleanup failed. The staged document is at {} and the automation state is at {}",
            staged.input.display(),
            directory.display()
        );
        staged.retained = true;
        job.retain();
        return Err(error(message));
    }
    if let Some(batch) = batch {
        batch.record_launch(app, &cache, &ownership);
    }
    Err(error(reason))
}

fn run_script(paths: [&Path; 5], log: &Path, timeout: Duration, mode: &str, staged: Option<&StagedFiles>) -> io::Result<Run> {
    let log = File::create(log)?;
    let mut command = Command::new(OSASCRIPT);
    command.args(paths).arg(timeout.as_secs().max(1).to_string()).arg(mode).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    // Allow the AppleScript timeout to finish before stopping its interpreter.
    run_bounded_with(command, timeout + Duration::from_secs(2), false, || staged.is_some_and(|files| files.exceeds_output_limit(OUTPUT_LIMIT)))
}

fn sibling_export(output: &Path, suffix: &str) -> PathBuf {
    let mut path = output.as_os_str().to_os_string();
    path.push(suffix);
    path.into()
}

fn collect_excel(output: &Path, error: &impl Fn(String) -> CreateError) -> Result<Vec<u8>, CreateError> {
    let sections = sibling_export(output, ".sheets");
    if !sections.exists() {
        return read_pdf(output, error);
    }
    let invalid = || error("didn't record a valid number of exported sheets".into());
    let mut count = String::new();
    File::open(sections).and_then(|file| file.take(16).read_to_string(&mut count)).map_err(|_| invalid())?;
    let count = count.trim().parse::<usize>().ok().filter(|count| (1..=crate::MAX_PAGES).contains(count)).ok_or_else(invalid)?;
    if count == 1 {
        return read_pdf(&sibling_export(output, ".1.pdf"), error);
    }

    let mut result = Document::new_empty();
    let mut imported = 0;
    for index in 1..=count {
        let bytes = read_pdf(&sibling_export(output, &format!(".{index}.pdf")), error)?;
        let sheet_error = |reason| error(format!("couldn't collect sheet {index}: {reason}"));
        let document = Document::open(Arc::new(bytes)).map_err(|err| sheet_error(err.to_string()))?;
        let pages = baya_pdf_organize::page_count(&document).map_err(|err| sheet_error(err.to_string()))?;
        let selected: Vec<_> = (0..pages).collect();
        imported += baya_pdf_organize::import_pages(&mut result, &document, &selected, imported).map_err(|err| sheet_error(err.to_string()))?.len();
    }
    let pdf = write_full(&result, &SaveOptions::default()).map_err(|err| error(format!("couldn't assemble the exported sheets: {err}")))?;
    if pdf.len() as u64 > OUTPUT_LIMIT {
        return Err(error(format!("produced too much output: {}", oversized())));
    }
    Ok(pdf)
}

#[cfg(test)]
#[test]
fn automation_state_can_be_written_and_read_by_osascript() -> io::Result<()> {
    let work = WorkDir::new()?;
    let state = work.0.join("automation state.txt");
    let script = work.0.join("state-test.applescript");
    // Exercise the production handlers without sending Apple events to Office.
    let conversion = Application::Excel.script();
    let (handlers, _) = conversion.split_once("\non run argv").expect("Office script handlers");
    fs::write(
        &script,
        format!(
            r#"{handlers}
on run argv
    set statePath to item 1 of argv
    my writeState(statePath, "3")
    if (my readState(statePath)) is not "3" then error "Could not read prior state"
    my writeState(statePath, "0")
    return my readState(statePath)
end run"#
        ),
    )?;
    let result = Command::new(OSASCRIPT).arg(script).arg(&state).output()?;
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), "0");
    assert_eq!(fs::read_to_string(&state)?, "0");
    Ok(())
}

#[cfg(test)]
#[test]
fn batch_tracks_only_recorded_launches_and_preserves_apps_needing_recovery() -> io::Result<()> {
    let work = WorkDir::new()?;
    let marker = work.0.join("launched.txt");
    let mut batch = Batch::default();
    batch.record_launch(Application::Excel, &work.0, &marker);
    assert!(batch.owned.is_empty());

    fs::write(&marker, "999999:1.0\n")?;
    batch.record_launch(Application::Word, &work.0, &marker);
    fs::write(&marker, "999999:2.0\n")?;
    batch.record_launch(Application::Word, &work.0, &marker);
    batch.record_launch(Application::PowerPoint, &work.0, &marker);
    batch.preserve(Application::PowerPoint);

    let owned = std::mem::take(&mut batch.owned);
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0].app, Application::Word);
    assert_eq!(owned[0].token, "999999:2.0");
    Ok(())
}

#[cfg(test)]
#[test]
fn collecting_excel_sheets_preserves_page_sizes_and_order() -> Result<(), Box<dyn std::error::Error>> {
    let work = WorkDir::new()?;
    let output = work.0.join("document.pdf");
    for (index, (width, height)) in [(612.0, 792.0), (842.0, 595.0)].into_iter().enumerate() {
        let sheet = crate::blank(width, height, 1)?;
        let path = sibling_export(&output, &format!(".{}.pdf", index + 1));
        fs::write(path, write_full(&sheet, &SaveOptions::default())?)?;
    }
    fs::write(sibling_export(&output, ".sheets"), "2")?;
    let result = collect_excel(&output, &CreateError::Office)?;
    let document = Document::open(Arc::new(result))?;
    let pages = baya_pdf_organize::page_boxes(&document)?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0][0], [0.0, 0.0, 612.0, 792.0]);
    assert_eq!(pages[1][0], [0.0, 0.0, 842.0, 595.0]);
    Ok(())
}

#[cfg(test)]
#[test]
fn flat_staging_counts_and_removes_only_its_own_exports() -> io::Result<()> {
    let cache = WorkDir::new()?;
    let staged = StagedFiles::new(&cache.0, "current", "xlsx", b"staged workbook", true)?;
    let other = StagedFiles::new(&cache.0, "current-other", "xlsx", b"other workbook", true)?;
    let duplicate = StagedFiles::new(&cache.0, "current", "xlsx", b"duplicate workbook", true);
    assert_eq!(duplicate.err().map(|error| error.kind()), Some(io::ErrorKind::AlreadyExists));
    assert_eq!(fs::read(&staged.input)?, b"staged workbook");
    let marker = sibling_export(&staged.output, ".sheets");
    let first = sibling_export(&staged.output, ".1.pdf");
    let third = sibling_export(&staged.output, ".3.pdf");
    let other_sheet = sibling_export(&other.output, ".3.pdf");
    let near_match = sibling_export(&staged.output, ".3.pdf.backup");
    for path in [&staged.output, &marker, &first, &third] {
        fs::write(path, b"1")?;
    }
    for path in [&other.output, &other_sheet, &near_match] {
        fs::write(path, b"unrelated files")?;
    }
    assert_eq!(staged.input.parent(), Some(cache.0.as_path()));
    assert_eq!(staged.output.parent(), Some(cache.0.as_path()));
    assert!(!staged.exceeds_output_limit(4));
    assert!(staged.exceeds_output_limit(3));

    let input = staged.input.clone();
    let output = staged.output.clone();
    drop(staged);
    assert!([input, output, marker, first, third].iter().all(|path| !path.exists()));
    assert!([&other.input, &other.output, &other_sheet, &near_match].iter().all(|path| path.is_file()));
    Ok(())
}

#[cfg(test)]
#[test]
fn flat_staging_retains_files_when_office_cleanup_fails() -> io::Result<()> {
    let cache = WorkDir::new()?;
    let mut staged = StagedFiles::new(&cache.0, "recovery", "docx", b"staged document", false)?;
    let input = staged.input.clone();
    let output = staged.output.clone();
    fs::write(&output, b"partial export")?;
    staged.retained = true;
    drop(staged);
    assert!(input.is_file());
    assert!(output.is_file());
    Ok(())
}
