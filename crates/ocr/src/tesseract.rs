//! Invoke the user's installed Tesseract executable with private local files.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{Line, OcrError, OcrImage, RecognizeOptions, Recognizer, Word};

/// How long one recognition may run before the process is killed.
const TIMEOUT: Duration = Duration::from_secs(120);
/// How much TSV output is accepted before the run is abandoned.
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;
/// How much of the program's stderr is read back (its end): enough for a `--list-langs` list
/// printed there, small enough that error text stays a message, not a memory DoS.
const MAX_STDERR: u64 = 256 * 1024;
/// The most words one TSV reading may hold. Known limit: a reading with more words than this
/// is truncated at the cap — corrupt or runaway output must not become unbounded memory in
/// the word list, the text layer and the review UI.
pub const MAX_WORDS: usize = 50_000;
/// Tesseract's code for each language Skaf offers (ISO 639-1 → tessdata name). Only these
/// codes ever reach the process, whatever the settings say.
pub const LANGUAGE_CODES: &[(&str, &str)] = &[
    ("en", "eng"),
    ("de", "deu"),
    ("fr", "fra"),
    ("es", "spa"),
    ("it", "ita"),
    ("pt", "por"),
    ("ru", "rus"),
    ("zh", "chi_sim"),
    ("ja", "jpn"),
    ("ko", "kor"),
    ("ar", "ara"),
    ("nl", "nld"),
];

/// English names for [`LANGUAGE_CODES`] (dropdowns show code + name).
pub const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("en", "English"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("zh", "Chinese (Simplified)"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("ar", "Arabic"),
    ("nl", "Dutch"),
];

fn pack(code: &str) -> Option<&'static str> {
    let code = code.trim();
    LANGUAGE_CODES.iter().find_map(|&(settings, name)| settings.eq_ignore_ascii_case(code).then_some(name))
}

pub fn language_code(code: &str) -> &'static str {
    pack(code).unwrap_or("eng")
}

pub fn reads_language(language: &str) -> bool {
    if crate::languages::is_set(language) { language_arg(language).is_ok() } else { pack(language).is_some() }
}

pub fn language_arg(language: &str) -> Result<String, OcrError> {
    if !crate::languages::is_set(language) {
        return Ok(language_code(language).into());
    }
    let codes = crate::languages::parse_set(language).map_err(OcrError::Recognize)?;
    let mut packs = Vec::with_capacity(codes.len());
    for code in codes {
        let mapped = pack(&code).ok_or_else(|| {
            let names = LANGUAGE_CODES.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ");
            OcrError::Recognize(format!("Tesseract does not read language {code:?} here (it reads {names})"))
        })?;
        if !packs.contains(&mapped) {
            packs.push(mapped);
        }
    }
    Ok(packs.join("+"))
}

pub fn missing_packs(arguments: &str, installed: &[(String, String)]) -> Vec<String> {
    let installed: std::collections::HashSet<_> = installed
        .iter()
        .flat_map(|(code, _)| {
            // Retain the engine's pack names and known settings aliases.
            [Some(code.as_str()), pack(code)].into_iter().flatten()
        })
        .collect();
    arguments.split('+').filter(|code| !installed.contains(code)).map(str::to_owned).collect()
}

fn unloaded_packs(arguments: &str, stderr: &str) -> Vec<String> {
    let mut failed = std::collections::HashSet::new();
    for line in stderr.lines().filter(|l| l.contains("Failed loading language")) {
        for token in line.split('\'').skip(1).step_by(2) {
            failed.insert(token);
        }
    }
    arguments.split('+').filter(|name| failed.contains(name)).map(str::to_owned).collect()
}

pub fn configured_path() -> Option<PathBuf> {
    locate(super::tesseract_override(), || None)
}

fn locate(configured: Option<OsString>, lookup: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(path) = configured {
        let path = PathBuf::from(path);
        program_is_usable(&path).then_some(path)
    } else {
        lookup()
    }
}

pub fn path_search() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    path_search_in(std::env::split_paths(&paths))
}

fn path_search_in(dirs: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.filter(|dir| dir.is_absolute())
        .flat_map(|dir| program_file_names().iter().map(move |name| dir.join(name)))
        .find(|file| program_is_usable(file))
}

fn program_file_names() -> &'static [&'static str] {
    if cfg!(windows) { &["tesseract.exe"] } else { &["tesseract"] }
}

pub fn program_is_usable(program: &Path) -> bool {
    program.is_absolute() && fs::metadata(program).is_ok_and(|m| m.is_file() && executable_mode(&m))
}

#[cfg(unix)]
fn executable_mode(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}
#[cfg(not(unix))]
fn executable_mode(_: &fs::Metadata) -> bool {
    true
}

pub fn parse_tsv(tsv: &str) -> Vec<Line> {
    parse_tsv_bounded(tsv).0
}

type LineKey = [u32; 3];

fn word_row(text: &str) -> Option<(LineKey, Word)> {
    let mut columns = text.split('\t');
    if columns.next()? != "5" {
        return None;
    }
    let [_, block, paragraph, line, _, x, y, w, h, confidence, text] = std::array::from_fn(|_| columns.next());
    let key = [block?.trim().parse().ok()?, paragraph?.trim().parse().ok()?, line?.trim().parse().ok()?];
    let number = |value: Option<&str>| value?.trim().parse::<f32>().ok().filter(|n| n.is_finite());
    let (x, y, w, h, confidence) = (number(x)?, number(y)?, number(w)?, number(h)?, number(confidence)?);
    let text = text?;
    let rect = [x, y, x + w, y + h];
    if w < 0.0 || h < 0.0 || confidence < 0.0 || text.trim().is_empty() || !rect.into_iter().all(f32::is_finite) {
        return None;
    }
    Some((key, Word::new(text, rect, "tesseract").with_confidence(confidence.min(100.0))))
}

fn parse_tsv_bounded(tsv: &str) -> (Vec<Line>, bool) {
    let mut lines: Vec<Line> = Vec::new();
    let mut active = None;
    for (n, (id, word)) in tsv.lines().filter_map(word_row).enumerate() {
        if n == MAX_WORDS {
            return (lines, true);
        }
        if active != Some(id) {
            lines.push(Line::default());
            active = Some(id);
        }
        if let Some(line) = lines.last_mut() {
            line.words.push(word);
        }
    }
    (lines, false)
}

pub fn parse_list_langs(out: &str) -> Vec<String> {
    out.lines().map(str::trim).filter(|line| !line.is_empty() && !line.contains(char::is_whitespace)).map(str::to_owned).collect()
}
pub fn list_langs_from(stdout: &str, stderr: &str) -> Vec<String> {
    let languages = parse_list_langs(stdout);
    if languages.is_empty() { parse_list_langs(stderr) } else { languages }
}

fn version_line(stdout: &str, stderr: &str) -> Option<String> {
    [stdout, stderr].into_iter().flat_map(str::lines).map(str::trim).find(|l| !l.is_empty()).map(str::to_owned)
}

type Languages = Vec<(String, String)>;

pub struct TesseractCli {
    program: PathBuf,
    timeout: Duration,
    max_output: u64,
    langs: Mutex<Languages>,
}

impl TesseractCli {
    pub fn new(program: PathBuf) -> Self {
        Self { program, timeout: TIMEOUT, max_output: MAX_OUTPUT, langs: Mutex::new(Vec::new()) }
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn at(program: PathBuf) -> Option<Self> {
        if !program_is_usable(&program) {
            return None;
        }
        let engine = Self::new(program);
        engine.probe(false).ok()?;
        Some(engine)
    }

    pub fn find() -> Option<Self> {
        Self::at(locate(super::tesseract_override(), path_search)?)
    }

    pub fn version(&self) -> Option<String> {
        let (text, diagnostic) = self.run_capture(&["--version"], self.timeout, self.max_output).ok()?;
        version_line(&text, &diagnostic)
    }

    fn probe(&self, refresh: bool) -> Result<Languages, OcrError> {
        let mut current = self.langs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if refresh || current.is_empty() {
            let (text, diagnostic) = self.run_capture(&["--list-langs"], self.timeout, self.max_output)?;
            let reported = list_langs_from(&text, &diagnostic);
            if reported.is_empty() {
                return Err(OcrError::NoTesseract("--list-langs reported no languages".into()));
            }
            *current = reported
                .into_iter()
                .map(|pack| {
                    let name = LANGUAGE_NAMES.iter().find_map(|&(code, name)| (code == pack).then_some(name)).unwrap_or(&pack).to_owned();
                    (pack, name)
                })
                .collect();
        }
        Ok(current.clone())
    }

    fn run_capture(&self, args: &[&str], timeout: Duration, maximum: u64) -> Result<(String, String), OcrError> {
        let work = TempDir::create()?;
        self.capture(&work, args, timeout, maximum)
    }

    fn capture(&self, work: &TempDir, args: &[&str], timeout: Duration, maximum: u64) -> Result<(String, String), OcrError> {
        let (mut stdout, out_handle) = Capture::create(work, "result.tsv", maximum)?;
        let (mut stderr, err_handle) = Capture::create(work, "diagnostic.txt", MAX_STDERR)?;
        if !program_is_usable(&self.program) {
            return Err(OcrError::NoTesseract(format!("{} is not an absolute executable path", self.program.display())));
        }
        let mut command = Command::new(&self.program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command.args(args).current_dir(&work.path).env_clear().stdin(Stdio::null()).stdout(out_handle).stderr(err_handle);
        for (key, value) in std::env::vars_os() {
            if ["TESSDATA_PREFIX", "PATH", "SystemRoot"].iter().any(|allowed| key.eq_ignore_ascii_case(OsStr::new(allowed))) {
                command.env(key, value);
            }
        }
        command.env("TMP", &work.path).env("TEMP", &work.path);
        let child = command.spawn().map_err(|e| OcrError::NoTesseract(format!("{} could not start: {e}", self.program.display())))?;
        let mut guard = ActiveChild(Some(child));
        let status = guard.finish(&self.program, timeout, &stdout, &stderr)?;
        let diagnostic = stderr.read()?;
        if !status.success() {
            let cause = diagnostic.char_indices().rev().nth(2047).map_or(0, |(i, _)| i);
            let cause = diagnostic[cause..].trim();
            let code = status.code().map_or_else(|| "a signal".into(), |code| code.to_string());
            let cause = if cause.is_empty() { "no error message" } else { cause };
            return Err(OcrError::Process(format!("{} exited with {code}: {cause}", self.program.display())));
        }
        Ok((stdout.read()?, diagnostic))
    }
}

impl Recognizer for TesseractCli {
    fn id(&self) -> &'static str {
        "tesseract"
    }

    fn available(&self) -> bool {
        self.probe(false).is_ok()
    }

    fn languages(&self) -> Languages {
        self.probe(false).unwrap_or_default()
    }

    fn recognize(&self, image: &OcrImage, options: &RecognizeOptions) -> Result<Vec<Line>, OcrError> {
        let language = language_arg(&options.language)?;
        if crate::languages::is_set(&language) {
            let mut missing = missing_packs(&language, &self.languages());
            if !missing.is_empty()
                && let Ok(fresh) = self.probe(true)
            {
                missing = missing_packs(&language, &fresh);
            }
            if !missing.is_empty() {
                let missing = missing.join(", ");
                return Err(OcrError::Recognize(format!(
                    "the Tesseract language pack {missing} is not installed; a set of languages is read only when every pack is"
                )));
            }
        }
        let work = TempDir::create()?;
        let image_data = encode_png(image)?;
        work.private_file("page.png")?.write_all(&image_data).map_err(|e| OcrError::Process(format!("writing the image failed: {e}")))?;
        let (data, diagnostic) = self.capture(&work, &["page.png", "stdout", "-l", &language, "tsv"], self.timeout, self.max_output)?;
        let failed = unloaded_packs(&language, &diagnostic);
        if !failed.is_empty() {
            let failed = failed.join(", ");
            return Err(OcrError::Recognize(format!(
                "the Tesseract language pack {failed} could not be loaded; the reading without it was rejected"
            )));
        }
        let (lines, truncated) = parse_tsv_bounded(&data);
        if truncated {
            Err(OcrError::Recognize(format!("the {MAX_WORDS}-word limit was exceeded; the incomplete reading was rejected")))
        } else {
            Ok(lines)
        }
    }
}

/// Capture regular files so a wrapper's descendant retaining a descriptor
/// cannot keep the reader blocked at process exit. Delivery is bounded even
/// if a descendant keeps appending to a file. The direct child is reaped.
struct Capture {
    file: File,
    maximum: u64,
}

impl Capture {
    fn create(work: &TempDir, name: &str, maximum: u64) -> Result<(Self, File), OcrError> {
        let writer = work.private_file(name)?;
        // An independently opened reader stays at offset zero even if a
        // descendant of the child still has its stdout or stderr descriptor.
        let file = File::open(work.path.join(name)).map_err(capture_error)?;
        Ok((Self { file, maximum }, writer))
    }

    fn over_limit(&self) -> Result<bool, OcrError> {
        Ok(self.file.metadata().map_err(capture_error)?.len() > self.maximum)
    }

    fn read(&mut self) -> Result<String, OcrError> {
        self.file.seek(SeekFrom::Start(0)).map_err(capture_error)?;
        let bytes = read_output(&mut self.file, self.maximum)?;
        Ok(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }
}

struct ActiveChild(Option<Child>);

impl ActiveChild {
    fn finish(&mut self, program: &Path, timeout: Duration, stdout: &Capture, stderr: &Capture) -> Result<ExitStatus, OcrError> {
        let start = Instant::now();
        let child = self.0.as_mut().ok_or_else(|| OcrError::Process("the OCR process was not started".into()))?;
        loop {
            let done = child.try_wait().map_err(|e| OcrError::Process(format!("waiting for {} failed: {e}", program.display())))?;
            if stdout.over_limit()? || stderr.over_limit()? {
                return Err(OcrError::OutputTooLarge(stdout.maximum));
            }
            if let Some(status) = done {
                self.0.take();
                return Ok(status);
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(OcrError::Timeout(timeout.as_secs()));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(15)));
        }
    }
}

impl Drop for ActiveChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn capture_error(error: io::Error) -> OcrError {
    OcrError::Process(format!("reading the OCR process output failed: {error}"))
}

fn read_output(mut input: impl Read, limit: u64) -> Result<Vec<u8>, OcrError> {
    let mut data = Vec::new();
    input.by_ref().take(limit).read_to_end(&mut data).map_err(capture_error)?;
    if input.read(&mut [0; 1]).map_err(capture_error)? != 0 {
        return Err(OcrError::OutputTooLarge(limit));
    }
    Ok(data)
}

fn encode_png(image: &OcrImage) -> Result<Vec<u8>, OcrError> {
    let pixels = u64::from(image.width) * u64::from(image.height);
    let bytes = usize::try_from(pixels).ok().and_then(|count| count.checked_mul(4));
    if pixels == 0 || bytes != Some(image.rgba.len()) {
        return Err(OcrError::Process("encoding the page image failed: invalid RGBA dimensions".into()));
    }

    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let failure = |error: png::EncodingError| OcrError::Process(format!("encoding the page image failed: {error}"));
    let mut writer = encoder.write_header().map_err(failure)?;
    writer.write_image_data(&image.rgba).map_err(failure)?;
    writer.finish().map_err(failure)?;
    Ok(png)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create() -> Result<Self, OcrError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir();
        let pid = std::process::id();
        let stamp = std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |elapsed| elapsed.as_nanos());
        let mut directory = fs::DirBuilder::new();
        directory.recursive(false);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
        for _ in 0..4 {
            let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("skaf-ocr-{pid}-{stamp}-{ticket}"));
            match directory.create(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(OcrError::Process(format!("creating the private temp directory failed: {e}"))),
            }
        }
        Err(OcrError::Process("creating the private temp directory failed: every candidate name already exists".into()))
    }

    fn private_file(&self, name: &str) -> Result<File, OcrError> {
        let mut open = OpenOptions::new();
        open.create_new(true).read(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        open.open(self.path.join(name)).map_err(|e| OcrError::Process(format!("creating a private OCR file failed: {e}")))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
#[test]
fn output_limit_applies_to_the_read_even_when_the_writer_keeps_going() {
    assert_eq!(read_output(&b"abc"[..], 3).unwrap(), b"abc");
    assert!(matches!(read_output(std::io::repeat(0), 4), Err(OcrError::OutputTooLarge(4))));
}

#[cfg(test)]
mod tests {
    use super::*;
    // The Unix process tests below build fake scripts and name their paths.
    #[cfg(unix)]
    use std::path::Path;

    /// Several directories alive at once never share a name: the recognizer is shared across
    /// threads (`Arc`), so two `recognize` calls can create their directories concurrently,
    /// and the counter in the name — not the clock alone — tells them apart.
    #[test]
    fn temp_directories_alive_at_once_have_distinct_names() {
        let dirs: Vec<TempDir> = (0..32).map(|_| TempDir::create().expect("create")).collect();
        let distinct: std::collections::BTreeSet<std::path::PathBuf> = dirs.iter().map(|d| d.path.clone()).collect();
        assert_eq!(distinct.len(), dirs.len(), "{:?}", dirs.iter().map(|d| &d.path).collect::<Vec<_>>());
    }

    /// A tiny image with one dark square (a synthetic "word"); the Unix process tests use it.
    #[cfg(unix)]
    fn blot(w: u32, h: u32, x0: u32, y0: u32, bw: u32, bh: u32) -> OcrImage {
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        for y in y0..(y0 + bh).min(h) {
            for x in x0..(x0 + bw).min(w) {
                let o = ((y * w + x) * 4) as usize;
                rgba[o..o + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        OcrImage::new(w, h, rgba).unwrap()
    }

    /// The literal TSV fixture: two header rows (conf −1) and two lines of words.
    const TSV: &str = "level\tpage\tblock\tpar\tline\tword\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t100\t50\t-1\t
5\t1\t1\t1\t1\t1\t10\t10\t40\t12\t96.5\tHello
5\t1\t1\t1\t1\t2\t55\t10\t30\t12\t91.0\tworld
5\t1\t1\t2\t2\t1\t10\t30\t20\t12\t42.123\tsecond";

    #[test]
    fn tsv_parses_words_into_lines() {
        let lines = parse_tsv(TSV);
        assert_eq!(lines.len(), 2, "two (block, par, line) groups: {lines:?}");
        let first = &lines[0].words;
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].text, "Hello");
        assert_eq!(first[0].rect, [10.0, 10.0, 50.0, 22.0], "left + width, top + height");
        assert_eq!(first[0].confidence, Some(96.5));
        assert_eq!(first[0].source, "tesseract");
        assert_eq!(first[1].text, "world");
        assert_eq!(lines[1].words.len(), 1, "a new par starts a new line");
        assert_eq!(lines[1].words[0].text, "second");
        assert_eq!(lines[1].words[0].confidence, Some(42.123));
    }

    /// Conf −1 rows and level ≠ 5 rows are structure, not words; blank text is dropped.
    #[test]
    fn tsv_treats_header_rows_and_blank_text_as_not_words() {
        let tsv = "5\t1\t1\t1\t1\t1\t0\t0\t10\t10\t-1\tskipped\n\
                   4\t1\t1\t1\t1\t0\t0\t0\t10\t10\t95.0\tline row\n\
                   5\t1\t1\t1\t1\t1\t0\t0\t10\t10\t95.0\t   \n\
                   5\t1\t1\t1\t1\t2\t0\t0\t10\t10\t88\tkept";
        let lines = parse_tsv(tsv);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].words.len(), 1);
        assert_eq!(lines[0].words[0].text, "kept");
    }

    /// Garbage rows (short, non-numeric) are skipped; CRLF endings survive; boxes saturate
    /// instead of overflowing.
    #[test]
    fn tsv_skips_garbage_and_never_panics() {
        let lines = parse_tsv("not a tsv row\n\n5\t1\t1\n5\t1\t1\t1\t1\t1\tx\ty\tw\th\tzzz\ttext\r\n");
        assert!(lines.is_empty(), "{lines:?}");
        let big = parse_tsv(&format!("5\t1\t1\t1\t1\t1\t{}\t0\t{}\t10\t50\tbig", u32::MAX, u32::MAX));
        let rect = big[0].words[0].rect;
        assert!(rect[2].is_finite() && rect[3].is_finite(), "no overflow: {rect:?}");
        // A row whose text field is empty yields no words.
        assert!(parse_tsv("5\t1\t1\t1\t1\t1\t1\t1\t2\t2\t50\t\t").is_empty());
    }

    /// Non-finite numbers and negative sizes are not words: a row with NaN/inf coordinates or
    /// a negative width/height never reaches the output (and so never reaches the content
    /// stream). `1e39` overflows f32 to infinity, so it is refused the same way.
    #[test]
    fn tsv_rejects_non_finite_and_negative_geometry() {
        let row = |left: &str, top: &str, w: &str, h: &str, conf: &str| format!("5\t1\t1\t1\t1\t1\t{left}\t{top}\t{w}\t{h}\t{conf}\tword");
        for (why, r) in [
            ("NaN left", row("NaN", "0", "10", "10", "50")),
            ("NaN width", row("0", "0", "NaN", "10", "50")),
            ("NaN height", row("0", "0", "10", "NaN", "50")),
            ("NaN confidence", row("0", "0", "10", "10", "NaN")),
            ("inf left", row("inf", "0", "10", "10", "50")),
            ("inf width", row("0", "0", "inf", "10", "50")),
            ("1e39 width overflows to inf", row("0", "0", "1e39", "10", "50")),
            ("negative width", row("0", "0", "-10", "10", "50")),
            ("negative height", row("0", "0", "10", "-10", "50")),
        ] {
            let lines = parse_tsv(&r);
            assert!(lines.is_empty(), "{why}: {lines:?}");
        }
        // A sane row still parses.
        assert_eq!(parse_tsv(&row("0", "0", "10", "10", "50"))[0].words[0].text, "word");
    }

    #[test]
    fn individually_finite_columns_cannot_make_an_overflowed_corner() {
        let rows = "5\t1\t1\t1\t1\t1\t3e38\t0\t3e38\t10\t50\toverflow";
        assert!(parse_tsv(rows).is_empty());
    }

    /// A reading longer than the word cap is truncated at [`MAX_WORDS`] (a known limit, not an
    /// error): the words before the cap are kept, the rest is dropped.
    #[test]
    fn tsv_truncates_readings_past_the_word_cap() {
        let mut tsv = String::new();
        for i in 0..MAX_WORDS + 5 {
            tsv.push_str(&format!("5\t1\t1\t1\t1\t{}\t{}\t10\t40\t12\t96.5\tw{i}\n", i % 7 + 1, i % 500));
        }
        let lines = parse_tsv(&tsv);
        let count: usize = lines.iter().map(|l| l.words.len()).sum();
        assert_eq!(count, MAX_WORDS, "truncated at the cap");
        assert_eq!(lines.last().and_then(|l| l.words.last()).map(|w| w.text.as_str()), Some(&*format!("w{}", MAX_WORDS - 1)));
    }

    #[test]
    fn language_table_maps_and_falls_back() {
        assert_eq!(language_code("en"), "eng");
        assert_eq!(language_code(" EN "), "eng", "trimmed, case-insensitive");
        assert_eq!(language_code("de"), "deu");
        assert_eq!(language_code("ZH"), "chi_sim");
        assert_eq!(language_code("ja"), "jpn");
        assert_eq!(language_code("ko"), "kor");
        assert_eq!(language_code("nl"), "nld");
        assert_eq!(language_code("klingon"), "eng", "unknown → eng");
        assert_eq!(language_code(""), "eng");
        // The security property: whatever the settings say, only allow-listed codes reach a
        // process.
        for code in ["en", "de", "fr", "es", "it", "pt", "ru", "zh", "ja", "ko", "ar", "nl", "klingon", "", " eng ", "EN/;rm"] {
            let mapped = language_code(code);
            assert!(LANGUAGE_CODES.iter().any(|(_, v)| *v == mapped), "{code:?} → {mapped:?} is not allow-listed");
        }
    }

    #[test]
    fn a_language_set_maps_every_code_and_refuses_an_unknown_one() {
        assert_eq!(language_arg("en+fr").unwrap(), "eng+fra");
        assert_eq!(language_arg(" ZH + en + zh ").unwrap(), "chi_sim+eng", "trimmed, case-insensitive, once each");
        // One code keeps the single-language fallback; in a set an unknown code is an error,
        // never a reading without it.
        assert_eq!(language_arg("klingon").unwrap(), "eng");
        assert!(language_arg("en+klingon").unwrap_err().to_string().contains("klingon"));
        assert!(language_arg("en+;rm").is_err());
        let all = LANGUAGE_CODES.iter().map(|(k, _)| *k).collect::<Vec<_>>().join("+");
        assert!(language_arg(&all).is_err(), "more languages than one reading combines");
    }

    #[test]
    fn a_set_is_short_of_every_pack_the_program_lacks() {
        let installed = |codes: &[&str]| codes.iter().map(|c| ((*c).to_string(), (*c).to_string())).collect::<Vec<_>>();
        assert!(missing_packs("eng+fra", &installed(&["eng", "fra", "osd"])).is_empty());
        assert_eq!(missing_packs("eng+fra+deu", &installed(&["eng"])), ["fra", "deu"]);
        assert_eq!(missing_packs("eng+fra", &[]).len(), 2, "a program that reported nothing has no pack");
    }

    /// `languages()` may report settings codes (`en`) rather than pack names (`eng`); a pack
    /// is installed either way, and an unmapped code never stands in for a pack.
    #[test]
    fn a_set_is_checked_against_settings_codes_too() {
        let installed = |codes: &[&str]| codes.iter().map(|c| ((*c).to_string(), (*c).to_string())).collect::<Vec<_>>();
        assert!(missing_packs("eng+fra", &installed(&["en", "fr"])).is_empty());
        assert!(missing_packs("chi_sim+eng", &installed(&["zh", "eng"])).is_empty(), "the two forms mix");
        assert_eq!(missing_packs("eng+deu", &installed(&["en", "osd", "klingon"])), ["deu"]);
    }

    #[test]
    fn list_langs_come_from_stderr_when_stdout_has_none() {
        let listing = "List of available languages in \"/usr/share/tessdata/\" (2):\neng\nosd\n";
        assert_eq!(list_langs_from(listing, ""), ["eng", "osd"]);
        assert_eq!(list_langs_from("", listing), ["eng", "osd"], "3.x prints the list on stderr");
        assert_eq!(list_langs_from("", "Error opening data file\n"), Vec::<String>::new(), "a warning is not a language");
        assert_eq!(list_langs_from("eng\n", "deu\n"), ["eng"], "stdout wins when it has the list");
    }

    /// The private temp directory is created owner-only (Unix) and removed on drop.
    #[test]
    fn temp_dir_is_private_and_removed() {
        let dir = TempDir::create().unwrap();
        let path = dir.path.clone();
        assert!(path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
        }
        drop(dir);
        assert!(!path.exists());
    }

    /// A set `SKAF_TESSERACT` decides alone: when it is invalid, [`TesseractCli::find`] does
    /// not fall back to a PATH copy (which would run a program the user did not name); the PATH
    /// search only runs when nothing is configured.
    #[test]
    fn an_invalid_configured_program_fails_closed() {
        let Ok(real) = std::env::current_exe() else { return };
        let searched = std::cell::Cell::new(false);
        let on_path = || {
            searched.set(true);
            Some(real.clone())
        };
        assert_eq!(locate(None, on_path), Some(real.clone()), "nothing configured: the PATH search decides");
        assert!(searched.get());
        searched.set(false);
        assert_eq!(locate(Some(real.clone().into_os_string()), on_path), Some(real.clone()), "a valid location is used as is");
        assert!(!searched.get(), "and the PATH is not searched");
        let dir = real.parent().map(Path::to_path_buf).unwrap_or_default().into_os_string();
        for bad in [std::ffi::OsString::from("relative/tesseract"), std::ffi::OsString::from(""), dir, "/no/such/program-0123456789".into()] {
            assert_eq!(locate(Some(bad.clone()), on_path), None, "{bad:?} is invalid, so there is no program");
            assert!(!searched.get(), "{bad:?}: an invalid location never falls back to the PATH");
        }
    }

    #[test]
    fn the_version_comes_from_stdout_or_stderr() {
        assert_eq!(version_line("tesseract 5.4.0\n leptonica-1.84\n", ""), Some("tesseract 5.4.0".into()));
        assert_eq!(version_line("", "\ntesseract 4.0.0\n"), Some("tesseract 4.0.0".into()), "older versions print it on stderr");
        assert_eq!(version_line("  \n", ""), None);
    }

    #[test]
    fn list_langs_output_parses() {
        let out = "List of available languages in \"C:\\Program Files\\Tesseract-OCR\\tessdata/\" (2):\neng\nosd\n";
        assert_eq!(parse_list_langs(out), vec!["eng".to_string(), "osd".to_string()]);
        assert_eq!(parse_list_langs("List of available languages (1):\neng\n"), vec!["eng".to_string()]);
        assert!(parse_list_langs("").is_empty());
    }

    /// The real binary, when it is installed: a run end to end, with words that carry a
    /// confidence and the engine's name (skipped where `tesseract` is missing).
    #[test]
    fn recognize_runs_the_installed_binary() {
        let Some(t) = TesseractCli::find() else {
            eprintln!("skipped: the tesseract program is not installed");
            return;
        };
        assert_eq!(t.id(), "tesseract");
        assert!(t.available());
        // 300 dpi-ish block capitals, black on white.
        let (w, h, rgba) = hello_world_image();
        let image = OcrImage::new(w, h, rgba).unwrap();
        let lines = t.recognize(&image, &RecognizeOptions::default()).unwrap();
        let text: Vec<String> = lines.iter().map(Line::text).collect();
        assert!(text.iter().any(|t| t.to_uppercase().contains("HELL")), "{text:?}");
        let words: Vec<&Word> = lines.iter().flat_map(|l| &l.words).collect();
        assert!(words.iter().all(|w| w.source == "tesseract"));
        assert!(words.iter().all(|w| matches!(w.confidence, Some(c) if (0.0..=100.0).contains(&c))), "{words:?}");
    }

    /// A stand-in for the program in `dir`: it lists `eng` and `fra`, and a reading finds no
    /// words, writes `stderr` and exits normally.
    fn stand_in(dir: &TempDir, stderr: &str) -> TesseractCli {
        let (name, script) = if cfg!(windows) {
            (
                "stand-in.cmd",
                format!(
                    "@echo off\r\nif \"%~1\"==\"--list-langs\" goto langs\r\necho \"{stderr}\" 1>&2\r\nexit /b 0\r\n:langs\r\necho eng\r\necho fra\r\n"
                ),
            )
        } else {
            ("stand-in", format!("#!/bin/sh\nif [ \"$1\" = --list-langs ]; then echo eng; echo fra; else echo \"{stderr}\" >&2; fi\n"))
        };
        let path = dir.path.join(name);
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        make_executable(&path);
        TesseractCli::new(path)
    }

    fn read_with(t: &TesseractCli, language: &str) -> Result<Vec<Line>, OcrError> {
        let image = OcrImage::new(2, 2, vec![255; 16]).unwrap();
        t.recognize(&image, &RecognizeOptions { language: language.into() })
    }

    #[test]
    fn a_pack_installed_after_the_list_was_read_is_found() {
        let dir = TempDir::create().unwrap();
        let t = stand_in(&dir, "");
        *t.langs.lock().unwrap() = vec![("eng".into(), "English".into())];
        let read = read_with(&t, "en+fr");
        assert!(read.is_ok(), "{read:?}");
        assert!(read_with(&t, "en+de").unwrap_err().to_string().contains("deu"), "still missing");
    }

    #[test]
    fn a_reading_without_a_listed_pack_that_did_not_load_is_refused() {
        let dir = TempDir::create().unwrap();
        let err = read_with(&stand_in(&dir, "Failed loading language 'fra'"), "en+fr").unwrap_err().to_string();
        assert!(err.contains("fra") && !err.contains("eng"), "{err}");
        assert!(read_with(&stand_in(&dir, "Failed loading language 'fra_vert'"), "en+fr").is_ok(), "a pack not asked for");
    }

    /// `available`/`languages` come from `--list-langs` (skipped without the binary).
    #[test]
    fn languages_come_from_list_langs() {
        let Some(t) = TesseractCli::find() else {
            eprintln!("skipped: the tesseract program is not installed");
            return;
        };
        let langs = t.languages();
        assert!(!langs.is_empty());
        assert!(langs.iter().all(|(c, n)| !c.is_empty() && !n.is_empty()), "{langs:?}");
    }

    #[cfg(unix)]
    #[test]
    fn recognize_refuses_a_truncated_reading() {
        let dir = TempDir::create().unwrap();
        let script = dir.path.join("synthetic-recognizer");
        let mut tsv = String::new();
        for i in 0..=MAX_WORDS {
            use std::fmt::Write as _;
            writeln!(tsv, "5\t1\t1\t1\t1\t{i}\t0\t0\t1\t1\t95\tword{i}").unwrap();
        }
        let exact = tsv.lines().take(MAX_WORDS).collect::<Vec<_>>().join("\n");
        std::fs::write(dir.path.join("reading.tsv"), tsv).unwrap();
        std::fs::write(&script, "#!/bin/sh\ncat \"$(dirname \"$0\")/reading.tsv\"\n").unwrap();
        make_executable(&script);
        let recognizer = TesseractCli::new(script);
        let result = recognizer.recognize(&blot(8, 8, 0, 0, 4, 4), &RecognizeOptions::default());
        let status = result.as_ref().map(|lines| lines.iter().map(|line| line.words.len()).sum::<usize>()).map_err(ToString::to_string);
        assert!(
            matches!(result, Err(OcrError::Recognize(ref reason)) if reason.contains("word limit")),
            "a capped reading must be reported, never accepted as complete: {status:?}"
        );
        std::fs::write(dir.path.join("reading.tsv"), exact).unwrap();
        let complete = recognizer.recognize(&blot(8, 8, 0, 0, 4, 4), &RecognizeOptions::default()).unwrap();
        assert_eq!(complete.iter().map(|line| line.words.len()).sum::<usize>(), MAX_WORDS);
    }

    /// A hung binary is killed at the timeout and reported (Unix: a fake `tesseract` script;
    /// this test needs a real process, so it is off the web and off Windows).
    #[cfg(unix)]
    #[test]
    fn a_hung_program_is_killed_at_the_timeout() {
        let dir = std::env::temp_dir().join(format!("skaf-ocr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("tesseract-hang");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        make_executable(&script);
        let mut t = TesseractCli::new(script);
        t.timeout = Duration::from_millis(500);
        let started = Instant::now();
        let r = t.recognize(&blot(8, 8, 0, 0, 4, 4), &RecognizeOptions::default());
        assert!(matches!(r, Err(OcrError::Timeout(_))), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(10), "killed, not waited out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Output past the cap kills the run EARLY, while the child is still writing (Unix only,
    /// same fake-script trick): the script floods far past the cap and would sleep for 30 s
    /// after; a cap checked only after the exit would come back as a timeout instead.
    #[cfg(unix)]
    #[test]
    fn flooding_output_is_capped_and_killed_early() {
        let dir = std::env::temp_dir().join(format!("skaf-ocr-test-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("tesseract-flood");
        std::fs::write(&script, "#!/bin/sh\nhead -c 100000000 /dev/zero | tr '\\0' 'x'\nsleep 30\n").unwrap();
        make_executable(&script);
        let mut t = TesseractCli::new(script);
        t.max_output = 1024;
        t.timeout = Duration::from_secs(20);
        let started = Instant::now();
        let r = t.recognize(&blot(8, 8, 0, 0, 4, 4), &RecognizeOptions::default());
        assert!(matches!(r, Err(OcrError::OutputTooLarge(_))), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(10), "killed early, at {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An stderr flood does not block the child, so it does not cause a false timeout (Unix
    /// only): the script writes megabytes of stderr — far more than a pipe would swallow —
    /// then exits successfully with a small output, which must come back as a reading.
    #[cfg(unix)]
    #[test]
    fn an_stderr_flood_does_not_cause_a_false_timeout() {
        let dir = std::env::temp_dir().join(format!("skaf-ocr-test-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("tesseract-err-flood");
        // (below MAX_STDERR, past which the child is stopped: `an_stderr_flood_is_killed_while_the_child_runs`)
        std::fs::write(&script, "#!/bin/sh\nhead -c 200000 /dev/zero | tr '\\0' 'e' >&2\necho flooded away\n").unwrap();
        make_executable(&script);
        let mut t = TesseractCli::new(script);
        t.timeout = Duration::from_secs(10);
        let r = t.recognize(&blot(8, 8, 0, 0, 4, 4), &RecognizeOptions::default());
        assert!(r.is_ok(), "stderr flood must not fail the run: {r:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The child runs with a minimal environment (its data prefix, the PATH, the Windows
    /// system root, and a temp dir), never the caller's whole environ. This is checked with a
    /// script that prints its own environ as the "TSV" (Unix only).
    #[cfg(unix)]
    #[test]
    fn the_child_gets_a_minimal_environment() {
        let dir = std::env::temp_dir().join(format!("skaf-ocr-test-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("tesseract-env");
        std::fs::write(&script, "#!/bin/sh\nenv | grep -v '^_='\n").unwrap();
        make_executable(&script);
        let t = TesseractCli::new(script);
        let png = encode_png(&blot(8, 8, 0, 0, 4, 4)).unwrap();
        std::fs::write(dir.join("page.png"), png).unwrap();
        let png_arg = dir.join("page.png").to_string_lossy().into_owned();
        let (tsv, _) = t.run_capture(&[png_arg.as_str(), "stdout", "-l", "eng", "tsv"], t.timeout, t.max_output).unwrap();
        for (why, name) in [("the child's temp dir", "TMP="), ("temp", "TEMP="), ("lookup path", "PATH=")] {
            assert!(tsv.contains(name), "{why} must be passed: {tsv}");
        }
        // cargo always sets CARGO_* for the test process; env_clear must drop them.
        assert!(!tsv.contains("CARGO_"), "the caller's environment must not leak: {tsv}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The program starts without a console window (Windows): the app has no console, so a
    /// console program that isn't told otherwise gets a window of its own, which flashes up on
    /// every OCR run. PowerShell stands in for tesseract and reports, through the same output file
    /// a reading comes back in, its console's window and the processes attached to that console.
    /// Both are checked, because a program started without the flag by a process that has a
    /// console shares it instead, and that console may itself have no window.
    #[cfg(windows)]
    #[test]
    fn the_program_starts_without_a_console_window() {
        const PROBE: &str = r#"Add-Type -Namespace SkafOcrProbe -Name Console -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("kernel32.dll")] public static extern uint GetConsoleProcessList(uint[] ids, uint count);'
$ids = New-Object uint32[] 256
$n = [SkafOcrProbe.Console]::GetConsoleProcessList($ids, 256)
"$([SkafOcrProbe.Console]::GetConsoleWindow()) $($ids[0..($n-1)] -join ',')""#;
        let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let t = TesseractCli::new(root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
        let (text, _) = t.run_capture(&["-NoProfile", "-NonInteractive", "-Command", PROBE], t.timeout, t.max_output).unwrap();
        let (window, attached) = text.trim().split_once(' ').unwrap();
        assert_eq!(window, "0", "the program has a console window: {text}");
        let attached: Vec<u32> = attached.split(',').map(|id| id.parse().unwrap()).collect();
        assert!(!attached.is_empty() && !attached.contains(&std::process::id()), "the program shares this process's console: {text}");
    }

    #[cfg(unix)]
    fn make_executable(p: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
    }

    /// The temp directory and its contents are gone after a run (private files do not linger).
    #[cfg(unix)]
    #[test]
    fn temp_files_are_deleted_and_private() {
        let dir = TempDir::create().unwrap();
        assert!(dir.path.is_dir());
        std::fs::write(dir.path.join("x"), b"secret").unwrap();
        let p = dir.path.clone();
        drop(dir);
        assert!(!p.exists(), "the temp directory is deleted after use");
    }

    /// A configured program location is only usable as an absolute path to an existing,
    /// executable file: a relative path, a missing file and a directory are unavailable (and
    /// [`TesseractCli::at`] refuses them without spawning anything).
    #[test]
    fn a_configured_program_must_be_an_absolute_executable_file() {
        assert!(!program_is_usable(Path::new(".")), "relative");
        assert!(!program_is_usable(Path::new("definitely/missing/tesseract")), "missing");
        let temp = std::env::temp_dir();
        assert!(!program_is_usable(&temp), "a directory is not a program");
        let file = temp.join(format!("skaf-ocr-not-a-program-{}", std::process::id()));
        std::fs::write(&file, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644));
            assert!(!program_is_usable(&file), "a file without executable bits is not a program");
        }
        #[cfg(not(unix))]
        assert!(program_is_usable(&file), "an existing file is usable on this platform");
        let _ = std::fs::remove_file(&file);
        // `at` validates before any process starts, so these are None and not panics.
        assert!(TesseractCli::at(PathBuf::from(".")).is_none());
        assert!(TesseractCli::at(temp).is_none());
        assert!(TesseractCli::at(PathBuf::from("definitely/missing/tesseract")).is_none());
    }

    /// The PATH search resolves through absolute entries only and skips relative ones: a
    /// relative PATH entry would resolve against the caller's working directory.
    #[test]
    fn path_search_skips_relative_entries() {
        let dir = std::env::temp_dir().join(format!("skaf-ocr-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join(program_file_names()[0]);
        std::fs::write(&program, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755));
        }
        let found = path_search_in([PathBuf::from("relative/dir"), PathBuf::from("definitely/missing"), dir.clone()].into_iter());
        assert_eq!(found.as_deref(), Some(program.as_path()), "the absolute entry with the program wins, relative entries are skipped");
        let none = path_search_in([PathBuf::from("relative/dir")].into_iter());
        assert_eq!(none, None, "only relative entries: nothing is found");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "HELLO" as blocky 5×7 glyphs, 8 pixels per dot with wide tracking, at roughly 300 dpi
    /// scale (each dot ~10 px): big enough for Tesseract's word detector.
    fn hello_world_image() -> (u32, u32, Vec<u8>) {
        const GLYPHS: &[&str] = &[
            "X...X", "X...X", "X...X", "XXXXX", "X...X", "X...X", "X...X", // H
        ];
        // Draw the five glyphs of HELLO with per-letter shapes for E, L, L, O.
        const E: &[&str] = &["XXXXX", "X....", "X....", "XXXX.", "X....", "X....", "XXXXX"];
        const L: &[&str] = &["X....", "X....", "X....", "X....", "X....", "X....", "XXXXX"];
        const O: &[&str] = &[".XXX.", "X...X", "X...X", "X...X", "X...X", "X...X", ".XXX."];
        let letters: [&[&str]; 5] = [GLYPHS, E, L, L, O];
        let (dot, x0, y0, advance) = (8u32, 40u32, 40u32, 7u32 * 8);
        let w = x0 * 2 + advance * 5;
        let h = y0 * 2 + 7 * dot;
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        for (i, rows) in letters.iter().enumerate() {
            for (ry, row) in rows.iter().enumerate() {
                for (rx, b) in row.bytes().enumerate() {
                    if b != b'X' {
                        continue;
                    }
                    for dy in 0..dot {
                        for dx in 0..dot {
                            let x = x0 + i as u32 * advance + rx as u32 * dot + dx;
                            let y = y0 + ry as u32 * dot + dy;
                            let o = ((y * w + x) * 4) as usize;
                            rgba[o..o + 3].copy_from_slice(&[0, 0, 0]);
                        }
                    }
                }
            }
        }
        (w, h, rgba)
    }
}

#[cfg(all(test, unix))]
mod process_tests {
    use super::*;

    /// A stderr flood is killed at the cap while the child still runs, not accepted until it
    /// exits (an endless writer would otherwise run out the whole timeout and fill the disk).
    /// The fixture needs a Unix shell, like the other process fixtures.
    #[test]
    fn a_stderr_flood_is_killed_while_the_child_runs() {
        let dir = std::env::temp_dir().join(format!("skaf-tesseract-flood-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("flood-tesseract");
        std::fs::write(&program, "#!/bin/sh\nwhile true; do echo aaaaaaaaaaaaaaaaaaaaaaaa >&2; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&program).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&program, perms).unwrap();
        let t = TesseractCli::new(program);
        let started = std::time::Instant::now();
        let err = t.run_capture(&["--list-langs"], Duration::from_secs(60), 1024 * 1024).unwrap_err();
        assert!(matches!(err, OcrError::OutputTooLarge(_)), "{err}");
        assert!(started.elapsed() < Duration::from_secs(30), "killed at the cap, not at the timeout");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
