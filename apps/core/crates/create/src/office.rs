//! Office input recognition and desktop PDF export.

use crate::CreateError;

mod format;
pub use format::{OFFICE_EXTENSIONS, OfficeKind};

#[cfg(not(target_arch = "wasm32"))]
pub const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

pub fn is_office(name: &str, bytes: &[u8]) -> bool {
    [OLE, b"PK\x03\x04", b"{\\rtf"].iter().any(|signature| bytes.starts_with(signature)) && OfficeKind::for_filename(name).is_some()
}

fn convert_office(name: &str, bytes: &[u8], external: impl FnOnce(OfficeKind, &str) -> Result<Vec<u8>, CreateError>) -> Result<Vec<u8>, CreateError> {
    let (editor, ext) =
        OfficeKind::for_filename(name).ok_or_else(|| CreateError::Office(format!("{name}: expected a Word, Excel or PowerPoint file")))?;
    if editor == OfficeKind::Docs {
        // Never retry a rejected or protected Word document in an external application.
        let pdf =
            skaf_docs::Storage::convert_to_pdf(std::path::Path::new(name), bytes).map_err(|error| CreateError::Office(format!("{name}: {error}")))?;
        #[cfg(not(target_arch = "wasm32"))]
        if pdf.len() as u64 > native::OUTPUT_LIMIT {
            return Err(CreateError::Office(format!("{name}: {}", native::oversized())));
        }
        return Ok(pdf);
    }
    external(editor, ext)
}

/// Convert Word and OpenDocument text files with Skaf Docs. Spreadsheets and presentations use LibreOffice.
pub fn office_to_pdf(name: &str, bytes: &[u8]) -> Result<Vec<u8>, CreateError> {
    #[cfg(target_arch = "wasm32")]
    return convert_office(name, bytes, |_, _| Err(CreateError::Office(format!("{name}: this format requires the desktop app and LibreOffice"))));
    #[cfg(not(target_arch = "wasm32"))]
    convert_office(name, bytes, |_, ext| {
        convert_with_libreoffice(ext, name, bytes, || {
            format!("{name}: opening this file needs LibreOffice, which isn't installed (get it free from libreoffice.org)")
        })
    })
}

/// Prefer Microsoft Office over LibreOffice for formats that need an external converter.
#[cfg(any(target_os = "macos", windows))]
pub fn office_to_pdf_prefer_microsoft(name: &str, bytes: &[u8]) -> Result<Vec<u8>, CreateError> {
    convert_using_microsoft(name, bytes, None)
}

/// Tracks the Office apps launched for one merge so they can be closed afterward.
#[derive(Default)]
pub struct OfficeMerge {
    #[cfg(any(target_os = "macos", windows))]
    batch: microsoft::Batch,
}

impl OfficeMerge {
    pub fn convert(&mut self, name: &str, bytes: &[u8]) -> Result<Vec<u8>, CreateError> {
        #[cfg(any(target_os = "macos", windows))]
        return convert_using_microsoft(name, bytes, Some(&mut self.batch));
        #[cfg(not(any(target_os = "macos", windows)))]
        office_to_pdf(name, bytes)
    }
}

#[cfg(any(target_os = "macos", windows))]
fn convert_using_microsoft(name: &str, bytes: &[u8], batch: Option<&mut microsoft::Batch>) -> Result<Vec<u8>, CreateError> {
    convert_office(name, bytes, |editor, ext| {
        let app = microsoft::Application::from(editor);
        if let Some(pdf) = microsoft::convert(app, ext, name, bytes, TIMEOUT, batch)? {
            return Ok(pdf);
        }
        convert_with_libreoffice(ext, name, bytes, || format!("{name}: Install Microsoft {app} or LibreOffice to convert this file"))
    })
}

#[cfg(not(any(target_os = "macos", windows)))]
pub use self::office_to_pdf as office_to_pdf_prefer_microsoft;

#[cfg(not(target_arch = "wasm32"))]
fn convert_with_libreoffice(ext: &str, name: &str, bytes: &[u8], unavailable: impl FnOnce() -> String) -> Result<Vec<u8>, CreateError> {
    let program = libreoffice().ok_or_else(|| CreateError::Office(unavailable()))?;
    native::convert_with(&program, ext, name, bytes, TIMEOUT)
}

#[cfg(any(target_os = "macos", windows))]
mod microsoft;

#[cfg(not(target_arch = "wasm32"))]
pub fn libreoffice() -> Option<std::path::PathBuf> {
    native::locate()
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::ffi::OsString;
    use std::fs::{self, File};
    use std::io::{self, Read};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use super::CreateError;

    pub(super) const OUTPUT_LIMIT: u64 = 512 * 1024 * 1024;

    #[cfg(windows)]
    const FILENAMES: &[&str] = &["soffice.exe"];
    #[cfg(not(windows))]
    const FILENAMES: &[&str] = &["soffice", "libreoffice"];

    pub(super) fn locate() -> Option<PathBuf> {
        let configured = std::env::var_os("SKAF_SOFFICE");
        candidates(configured, std::env::var_os("PATH"), default_locations(&|name| std::env::var_os(name))).into_iter().find(|path| path.is_file())
    }

    pub(super) fn candidates(override_path: Option<OsString>, path: Option<OsString>, defaults: Vec<PathBuf>) -> Vec<PathBuf> {
        let configured = override_path.into_iter().filter(|p| !p.is_empty()).map(PathBuf::from);
        let path_dirs = path.as_ref().into_iter().flat_map(std::env::split_paths);
        configured.chain(path_dirs.flat_map(|folder| FILENAMES.iter().map(move |filename| folder.join(filename)))).chain(defaults).collect()
    }

    pub(super) fn default_locations(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let global = std::iter::once(PathBuf::from("/Applications"));
            let user = env("HOME").map(|home| PathBuf::from(home).join("Applications"));
            global.chain(user).map(|dir| dir.join("LibreOffice.app/Contents/MacOS/soffice")).collect()
        }
        #[cfg(windows)]
        {
            ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
                .iter()
                .filter_map(|name| env(name))
                .map(|root| PathBuf::from(root).join("LibreOffice/program/soffice.exe"))
                .collect()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = env;
            ["/usr/bin", "/usr/local/bin", "/usr/lib/libreoffice/program", "/opt/libreoffice/program"]
                .into_iter()
                .enumerate()
                .flat_map(|(index, root)| FILENAMES[..if index < 2 { FILENAMES.len() } else { 1 }].iter().map(move |file| Path::new(root).join(file)))
                .collect()
        }
    }

    // LibreOffice uses different numeric values for "never refresh links" in Writer and Calc.
    // Keep a complete, fresh profile for each conversion.
    pub(super) const PROFILE_SETTINGS: &str = include_str!("office-profile.xcu");

    pub(super) struct WorkDir(pub(super) PathBuf, bool);

    impl WorkDir {
        pub(super) fn new() -> io::Result<Self> {
            Self::new_in(&std::env::temp_dir())
        }

        pub(super) fn new_in(temporary: &Path) -> io::Result<Self> {
            static SEQUENCE: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
            let builder = &mut fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(builder, 0o700);
            for _ in 0..16 {
                let serial = SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let candidate = temporary.join(format!("skaf-office-{}-{stamp:x}-{serial:x}", std::process::id()));
                match builder.create(&candidate) {
                    Ok(()) => return Ok(Self(candidate, false)),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e),
                }
            }
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "unable to reserve a private conversion directory"))
        }

        #[cfg(any(target_os = "macos", windows))]
        pub(super) fn retain(&mut self) {
            self.1 = true;
        }
    }

    impl Drop for WorkDir {
        fn drop(&mut self) {
            if !self.1 {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    pub(super) fn file_url(path: &Path) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let path = path.to_string_lossy();
        let prefix = if path.starts_with('/') { "file://" } else { "file:///" };
        let mut url = String::with_capacity(prefix.len() + path.len());
        url.push_str(prefix);
        for byte in path.bytes() {
            match byte {
                b'\\' => url.push('/'),
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => url.push(char::from(byte)),
                other => {
                    url.push('%');
                    url.push(char::from(HEX[usize::from(other >> 4)]));
                    url.push(char::from(HEX[usize::from(other & 15)]));
                }
            }
        }
        url
    }

    pub(super) enum Run {
        Exited(ExitStatus),
        TimedOut,
        TooLarge,
    }

    fn files(dir: &Path) -> impl Iterator<Item = u64> {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| fs::symlink_metadata(entry.path()).ok())
            .filter_map(|info| info.is_file().then_some(info.len()))
    }

    #[cfg(test)]
    pub(super) fn folder_size(dir: &Path) -> u64 {
        files(dir).fold(0, u64::saturating_add)
    }

    struct Running {
        child: Child,
        reaped: bool,
        terminate_tree: bool,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            if self.reaped {
                return;
            }
            if self.terminate_tree {
                #[cfg(unix)]
                {
                    use rustix::process::{Pid, Signal, kill_process_group};
                    if let Some(group) = i32::try_from(self.child.id()).ok().and_then(Pid::from_raw) {
                        let _ = kill_process_group(group, Signal::KILL);
                    }
                }
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    if let Some(root) = std::env::var_os("SystemRoot") {
                        let _ = Command::new(PathBuf::from(root).join("System32/taskkill.exe"))
                            .args(["/T", "/F", "/PID", &self.child.id().to_string()])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .creation_flags(0x0800_0000)
                            .status();
                    }
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    pub(super) fn run_limited(command: Command, timeout: Duration, watch: Option<(&Path, u64)>) -> io::Result<Run> {
        run_bounded(command, timeout, watch, true)
    }

    pub(super) fn run_bounded(command: Command, timeout: Duration, watch: Option<(&Path, u64)>, terminate_tree: bool) -> io::Result<Run> {
        run_bounded_with(command, timeout, terminate_tree, || {
            watch.is_some_and(|(folder, limit)| files(folder).try_fold(limit, u64::checked_sub).is_none())
        })
    }

    pub(super) fn run_bounded_with(
        mut command: Command,
        timeout: Duration,
        terminate_tree: bool,
        output_over_limit: impl Fn() -> bool,
    ) -> io::Result<Run> {
        #[cfg(unix)]
        if terminate_tree {
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
        }
        let mut process = Running { child: command.spawn()?, reaped: false, terminate_tree };
        let start = Instant::now();
        loop {
            if output_over_limit() {
                return Ok(Run::TooLarge);
            }
            if let Some(status) = process.child.try_wait()? {
                process.reaped = true;
                return Ok(Run::Exited(status));
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Ok(Run::TimedOut);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    }

    struct Conversion {
        _temp: WorkDir,
        input: PathBuf,
        profile: PathBuf,
        output: PathBuf,
    }

    impl Conversion {
        fn prepare(temp: WorkDir, ext: &str, bytes: &[u8]) -> io::Result<Self> {
            let input = temp.0.join(format!("document.{ext}"));
            let profile = temp.0.join("profile");
            let user = profile.join("user");
            let output = temp.0.join("out");
            fs::create_dir_all(&user)?;
            fs::write(user.join("registrymodifications.xcu"), PROFILE_SETTINGS)?;
            fs::write(&input, bytes)?;
            fs::create_dir(&output)?;
            Ok(Self { _temp: temp, input, profile, output })
        }

        fn command(&self, program: &Path) -> Command {
            let mut cmd = Command::new(program);
            cmd.arg(format!("-env:UserInstallation={}", file_url(&self.profile)))
                .args(["--headless", "--invisible", "--nologo", "--norestore", "--nodefault", "--nolockcheck", "--convert-to", "pdf", "--outdir"])
                .arg(&self.output)
                .arg(&self.input)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
            cmd
        }
    }

    pub(super) fn convert_with(program: &Path, ext: &str, name: &str, bytes: &[u8], timeout: Duration) -> Result<Vec<u8>, CreateError> {
        let error = |message: String| CreateError::Office(format!("{name}: {message}"));
        let temp = WorkDir::new().map_err(|e| error(format!("couldn't make a temporary folder: {e}")))?;
        let job = Conversion::prepare(temp, ext, bytes).map_err(|e| error(format!("couldn't prepare the conversion: {e}")))?;
        let outcome = run_limited(job.command(program), timeout, Some((&job.output, OUTPUT_LIMIT)))
            .map_err(|e| error(format!("couldn't start LibreOffice ({}): {e}", program.display())))?;
        let status = match outcome {
            Run::Exited(status) => status,
            Run::TooLarge => return Err(error(format!("{}; LibreOffice was stopped", oversized()))),
            Run::TimedOut => return Err(error(format!("LibreOffice took longer than {} seconds and was stopped", timeout.as_secs()))),
        };
        let path = job.output.join("document.pdf");
        if !status.success() && !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            return Err(error(format!("LibreOffice couldn't convert it ({status})")));
        }
        read_pdf(&path, &|message| error(format!("LibreOffice {message}")))
    }

    pub(super) fn oversized() -> String {
        format!("the converted PDF is larger than {} MB", OUTPUT_LIMIT / (1024 * 1024))
    }

    pub(super) fn read_pdf(path: &Path, error: &impl Fn(String) -> CreateError) -> Result<Vec<u8>, CreateError> {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Err(error("didn't produce a PDF; the file may be damaged or password-protected".into()));
        };
        if !meta.is_file() {
            return Err(error("produced output that isn't a regular file".into()));
        }
        if meta.len() > OUTPUT_LIMIT {
            return Err(error(format!("produced too much output: {}", oversized())));
        }
        let unreadable = |e| error(format!("couldn't read the converted PDF: {e}"));
        let file = File::open(path).map_err(unreadable)?;
        if !file.metadata().map_err(unreadable)?.is_file() {
            return Err(error("produced output that isn't a regular file".into()));
        }
        let mut pdf = Vec::with_capacity(usize::try_from(meta.len().min(1 << 20)).unwrap_or_default());
        file.take(OUTPUT_LIMIT + 1).read_to_end(&mut pdf).map_err(unreadable)?;
        if pdf.len() as u64 > OUTPUT_LIMIT {
            Err(error(format!("produced too much output: {}", oversized())))
        } else if !pdf.starts_with(b"%PDF-") {
            Err(error("produced output that isn't a PDF".into()))
        } else {
            Ok(pdf)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCX_HEAD: &[u8] = b"PK\x03\x04\x14\x00\x06\x00";

    #[test]
    fn office_files_are_recognised_by_extension_and_signature() {
        assert!(is_office("Report.docx", DOCX_HEAD));
        assert!(is_office("SHEET.XLSX", DOCX_HEAD));
        assert!(is_office("deck.odp", DOCX_HEAD));
        assert!(is_office("old.doc", OLE));
        assert!(is_office("old.ppt", &[OLE, b"rest"].concat()));
        assert!(is_office("letter.rtf", b"{\\rtf1\\ansi"));
        // Word saves RTF under .doc too.
        assert!(is_office("letter.doc", b"{\\rtf1\\ansi"));
    }

    #[test]
    fn word_import_errors_do_not_fall_back_to_external_converters() {
        for name in ["report.DOC", "report.Docx"] {
            let err = convert_office(name, DOCX_HEAD, |_, _| Ok(Vec::new())).unwrap_err();
            assert_eq!(err, CreateError::Office(format!("{name}: Invalid Word package.")));
        }
    }

    #[test]
    fn native_conversion_handles_rtf_and_never_retries_invalid_docs_externally() {
        let pdf = convert_office("letter.rtf", br"{\rtf1\ansi Native text}", |_, _| panic!("RTF must stay local")).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        for extension in ["doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf"] {
            let name = format!("invalid.{extension}");
            let result = convert_office(&name, DOCX_HEAD, |_, _| panic!("unexpected external conversion of {name}"));
            assert!(matches!(result, Err(CreateError::Office(_))), "{name}");
        }
    }

    #[test]
    fn other_office_formats_still_use_the_external_converter() {
        for (name, expected) in [("book.XLSX", (OfficeKind::Sheets, "xlsx")), ("deck.pptx", (OfficeKind::Slides, "pptx"))] {
            let pdf = convert_office(name, DOCX_HEAD, |editor, ext| {
                assert_eq!((editor, ext), expected);
                Ok(b"external".to_vec())
            })
            .unwrap();
            assert_eq!(pdf, b"external");
        }
    }

    #[test]
    fn other_files_are_not_office_documents() {
        // The right signature with another extension, or an Office name with other bytes.
        assert!(!is_office("archive.zip", DOCX_HEAD));
        assert!(!is_office("Report.docx", b"%PDF-1.7"));
        assert!(!is_office("Report.docx", b"plain text"));
        assert!(!is_office("Report.docx", b""));
        assert!(!is_office("docx", DOCX_HEAD));
        assert!(!is_office("", DOCX_HEAD));
        // A multi-byte name never splits a character.
        assert!(!is_office("résumé.dócx", DOCX_HEAD));
        assert!(is_office("résumé.docx", DOCX_HEAD));
    }

    #[cfg(not(target_arch = "wasm32"))]
    mod native {
        use super::super::native::*;
        use super::DOCX_HEAD;
        use std::ffi::OsString;
        use std::path::{Path, PathBuf};
        use std::time::Duration;

        #[test]
        fn file_urls_escape_spaces_and_keep_drive_letters() {
            assert_eq!(file_url(Path::new("/tmp/a b/profile")), "file:///tmp/a%20b/profile");
            assert_eq!(file_url(Path::new(r"C:\Users\Jo Ann\profile")), "file:///C:/Users/Jo%20Ann/profile");
            assert_eq!(file_url(Path::new("/tmp/é")), "file:///tmp/%C3%A9");
        }

        #[test]
        fn the_override_comes_first_then_the_path_then_the_defaults() {
            let path = std::env::join_paths([Path::new("first"), Path::new("second")]).unwrap();
            let found = candidates(Some(OsString::from("custom/soffice")), Some(path), vec![PathBuf::from("default/soffice")]);
            assert_eq!(found.first(), Some(&PathBuf::from("custom/soffice")));
            assert!(found.get(1).is_some_and(|p| p.starts_with("first")));
            assert_eq!(found.last(), Some(&PathBuf::from("default/soffice")));
            // An empty override is no override.
            assert_eq!(candidates(Some(OsString::new()), None, Vec::new()), Vec::<PathBuf>::new());
        }

        #[test]
        fn default_locations_read_only_the_given_environment() {
            let found = default_locations(&|_| None);
            assert!(found.iter().all(|p| p.is_absolute()), "{found:?}");
        }

        /// Each setting the fresh profile makes, as (path, property, value).
        fn profile_settings() -> Vec<(&'static str, &'static str, &'static str)> {
            let between = |s: &'static str, start: &str, end: &str| s.split_once(start).and_then(|(_, rest)| rest.split_once(end)).map(|(v, _)| v);
            PROFILE_SETTINGS
                .split("<item ")
                .skip(1)
                .filter_map(|item| {
                    Some((between(item, "oor:path=\"", "\"")?, between(item, "oor:name=\"", "\"")?, between(item, "<value>", "</value>")?))
                })
                .collect()
        }

        #[test]
        fn the_profile_turns_off_macros_and_never_updates_links() {
            let settings = profile_settings();
            let scripting = "/org.openoffice.Office.Common/Security/Scripting";
            assert!(settings.contains(&(scripting, "DisableMacrosExecution", "true")), "{settings:?}");
            assert!(settings.contains(&(scripting, "MacroSecurityLevel", "3")), "{settings:?}");
            assert!(settings.contains(&(scripting, "BlockUntrustedRefererLinks", "true")), "{settings:?}");
            // "Never" is 2 for Writer but 1 for Calc (Writer.xcs and Calc.xcs); Writer's 1 is
            // its default, "On request".
            assert!(settings.contains(&("/org.openoffice.Office.Writer/Content/Update", "Link", "2")), "{settings:?}");
            assert!(settings.contains(&("/org.openoffice.Office.Calc/Content/Update", "Link", "1")), "{settings:?}");
            assert_eq!(settings.len(), 5, "{settings:?}");
        }

        #[test]
        fn a_missing_converter_is_an_error_not_a_crash() {
            let missing = std::env::temp_dir().join("skaf-no-such-soffice").join("soffice");
            let error = convert_with(&missing, "docx", "Report.docx", DOCX_HEAD, Duration::from_secs(5)).unwrap_err();
            assert!(error.to_string().contains("couldn't start LibreOffice"), "{error}");
        }

        #[test]
        fn a_converter_that_makes_no_pdf_is_reported() {
            // This test binary stands in for LibreOffice: it rejects the arguments and exits
            // without writing anything.
            let program = std::env::current_exe().unwrap();
            let error = convert_with(&program, "docx", "Report.docx", DOCX_HEAD, Duration::from_secs(60)).unwrap_err();
            assert!(error.to_string().contains("LibreOffice"), "{error}");
        }

        // Only the explicitly selected subprocess runs a simulated converter. Each
        // command has its own temporary working directory, including the grandchild.
        const ROLE: &str = "SKAF_TEST_OFFICE_ROLE";
        const CHUNK: usize = 64 * 1024;

        fn stand_in(role: &str, dir: &Path) -> std::process::Command {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "office::tests::native::a_converter_can_exit_successfully", "--nocapture"]).env(ROLE, role).current_dir(dir);
            command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            command
        }

        fn simulate_converter(role: &str) {
            use std::io::Write;
            match role {
                "finish" => std::fs::File::create_new("done").unwrap().write_all(b"ok").unwrap(),
                "hang" => std::thread::sleep(Duration::from_secs(60)),
                "parent" | "hanging-parent" => {
                    let child = if role == "parent" { "beat" } else { "keep-beating" };
                    assert!(stand_in(child, Path::new(".")).status().unwrap().success());
                }
                "beat" | "keep-beating" => {
                    let mut file = std::fs::OpenOptions::new().create(true).append(true).open("heartbeat").unwrap();
                    for _ in 0..if role == "beat" { 1 } else { 1200 } {
                        file.write_all(b".").unwrap();
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                "fill" | "overflow" => {
                    let mut file = std::fs::File::create_new("document.pdf").unwrap();
                    let chunk = vec![0u8; CHUNK];
                    for _ in 0..if role == "fill" { 4 } else { 6000 } {
                        file.write_all(&chunk).unwrap();
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                _ => panic!("unknown converter role {role}"),
            }
        }

        fn assert_completed(role: &str, dir: &Path, limit: u64) {
            let run = run_limited(stand_in(role, dir), Duration::from_secs(30), Some((dir, limit)));
            assert!(matches!(run, Ok(Run::Exited(status)) if status.success()));
        }

        #[test]
        fn a_converter_can_exit_successfully() {
            if let Ok(role) = std::env::var(ROLE) {
                return simulate_converter(&role);
            }
            let work = WorkDir::new().unwrap();
            assert_completed("finish", &work.0, 1024);
            assert_eq!(std::fs::read(work.0.join("done")).unwrap(), b"ok");
        }

        #[test]
        fn a_converter_that_hangs_is_stopped() {
            let work = WorkDir::new().unwrap();
            let command = stand_in("hang", &work.0);
            let started = std::time::Instant::now();
            assert!(matches!(run_limited(command, Duration::from_millis(500), None), Ok(Run::TimedOut)));
            assert!(started.elapsed() < Duration::from_secs(30));
        }

        #[test]
        fn a_converter_can_finish_with_its_child() {
            let work = WorkDir::new().unwrap();
            assert_completed("parent", &work.0, 1024);
            assert_eq!(std::fs::read(work.0.join("heartbeat")).unwrap(), b".");
        }

        #[test]
        fn a_converter_can_append_to_an_existing_file() {
            let work = WorkDir::new().unwrap();
            let path = work.0.join("heartbeat");
            std::fs::write(&path, b"start").unwrap();
            assert_completed("beat", &work.0, 6);
            assert_eq!(std::fs::read(path).unwrap(), b"start.");
        }

        #[test]
        fn a_converter_can_write_exactly_the_output_limit() {
            let work = WorkDir::new().unwrap();
            let limit = (4 * CHUNK) as u64;
            assert_completed("fill", &work.0, limit);
            assert_eq!(folder_size(&work.0), limit);
        }

        /// `soffice` starts `soffice.bin` as its own child: a timeout must stop both, or the
        /// child keeps running, holding the profile folder.
        #[test]
        fn a_timeout_stops_the_processes_the_converter_started() {
            let work = WorkDir::new().unwrap();
            let heartbeat = work.0.join("heartbeat");
            let parent = stand_in("hanging-parent", &work.0);
            assert!(matches!(run_limited(parent, Duration::from_secs(5), None), Ok(Run::TimedOut)));
            let beats = || std::fs::metadata(&heartbeat).map_or(0, |m| m.len());
            // A killed process may take a moment to go.
            std::thread::sleep(Duration::from_millis(300));
            let after_kill = beats();
            assert!(after_kill > 0, "the grandchild started and was beating before the timeout");
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!(beats(), after_kill, "the grandchild was stopped with its parent");
        }

        /// A converter that writes without end is stopped as soon as its output passes the
        /// limit, not after it has run out its time.
        #[test]
        fn a_converter_whose_output_grows_past_the_limit_is_stopped() {
            let work = WorkDir::new().unwrap();
            let command = stand_in("overflow", &work.0);
            let limit = 256 * 1024;
            let started = std::time::Instant::now();
            let run = run_limited(command, Duration::from_secs(60), Some((&work.0, limit)));
            assert!(matches!(run, Ok(Run::TooLarge)), "stopped for size, not for time");
            assert!(started.elapsed() < Duration::from_secs(30), "stopped long before the timeout");
            // A killed process may take a moment to go; after that nothing is written.
            std::thread::sleep(Duration::from_millis(300));
            let after_kill = folder_size(&work.0);
            assert!(after_kill > limit, "the stand-in had written past the limit");
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!(folder_size(&work.0), after_kill, "the converter was stopped");
        }

        #[test]
        fn a_folder_that_cannot_be_read_counts_as_empty() {
            assert_eq!(folder_size(&std::env::temp_dir().join("skaf-no-such-folder")), 0);
        }

        /// The temporary folder holds a confidential document and its PDF: on Unix only the owner
        /// may enter it.
        #[cfg(unix)]
        #[test]
        fn the_temporary_folder_is_private_to_its_owner() {
            use std::os::unix::fs::PermissionsExt;
            let work = WorkDir::new().unwrap();
            let mode = std::fs::metadata(&work.0).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{mode:o}");
        }

        #[test]
        fn temporary_folders_are_removed_with_their_contents() {
            let work = WorkDir::new().unwrap();
            let other = WorkDir::new().unwrap();
            assert_ne!(work.0, other.0);
            let dir = work.0.clone();
            std::fs::create_dir_all(dir.join("profile").join("user")).unwrap();
            std::fs::write(dir.join("document.docx"), DOCX_HEAD).unwrap();
            drop(work);
            assert!(!dir.exists());
        }

        /// A real conversion, when LibreOffice is installed (skipped otherwise).
        #[test]
        fn libreoffice_converts_a_document_when_installed() {
            let Some(program) = super::super::libreoffice() else {
                eprintln!("skipped: LibreOffice isn't installed");
                return;
            };
            let rtf = b"{\\rtf1\\ansi{\\fonttbl\\f0\\fswiss Helvetica;}\\f0\\pard Hello from Skaf.\\par}";
            let pdf = convert_with(&program, "rtf", "hello.rtf", rtf, super::super::TIMEOUT).unwrap();
            assert!(pdf.starts_with(b"%PDF-"));
        }
    }
}
