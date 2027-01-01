use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Component, Path, PathBuf};

use cap_std::fs::Metadata;
use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};

use crate::automation::filesystem::Root;
use crate::pdf;

const MAX_FILES: usize = 10_000;
const MAX_DEPTH: usize = 64;

#[derive(Default)]
struct Options<'a> {
    files: Vec<&'a str>,
    flags: HashSet<&'a str>,
    values: BTreeMap<&'a str, &'a str>,
}

impl<'a> Options<'a> {
    fn parse(raw: &'a [String]) -> Result<Self, String> {
        let mut result = Self::default();
        let mut parts = raw.iter().map(String::as_str);
        while let Some(part) = parts.next() {
            match part {
                "--recursive" | "--stop-on-error" | "--ocr-all-pages" | "--dry-run" => {
                    result.flags.insert(part);
                }
                "--steps" | "--out-dir" | "--root" | "--ppi" | "--quality" | "--dpi"
                | "--language" | "--log" => {
                    let value = parts
                        .next()
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| format!("{part} requires a value"))?;
                    result.values.entry(part).or_insert(value);
                }
                invalid if invalid.starts_with('-') => {
                    return Err(format!("unknown batch option {invalid}"));
                }
                file => result.files.push(file),
            }
        }
        if !(1..=1000).contains(&result.files.len()) {
            return Err("batch needs between 1 and 1000 paths".to_owned());
        }
        Ok(result)
    }

    fn get(&self, key: &str) -> Option<&'a str> {
        self.values.get(key).copied()
    }

    fn has(&self, key: &str) -> bool {
        self.flags.contains(key)
    }
}

pub(crate) fn report(args: &[String], session_root: Option<&Root>) -> Result<Value, String> {
    let options = Options::parse(args)?;
    let steps: Vec<_> = options
        .get("--steps")
        .ok_or("batch requires --steps".to_owned())?
        .split(',')
        .collect();
    validate_options(&options, &steps)?;
    let dry = options.has("--dry-run");
    let requested_root = if session_root.is_none() {
        options
            .get("--root")
            .map(|path| Root::open(Path::new(path)))
            .transpose()?
    } else {
        None
    };
    let root = session_root.or(requested_root.as_ref());
    let base = match root {
        Some(root) => root.display_path().to_path_buf(),
        None => std::env::current_dir()
            .and_then(fs::canonicalize)
            .map_err(|error| error.to_string())?,
    };
    let files = BatchFiles { root, base };
    let out_dir = files.resolve(
        options
            .get("--out-dir")
            .ok_or("batch requires --out-dir".to_owned())?,
    )?;
    files.check_directory_path(&out_dir)?;
    let log_path = options
        .get("--log")
        .map(|path| files.resolve(path))
        .transpose()?;
    if let Some(path) = &log_path {
        files.check_parent(path)?;
    }
    let mut discovery = Discovery {
        output: &out_dir,
        files: &files,
        recursive: options.has("--recursive"),
        convert: steps.contains(&"convert"),
        records: Vec::new(),
        planned: BTreeMap::new(),
        visits: 0,
    };
    for argument in &options.files {
        let input = files.resolve(argument)?;
        if files.root.is_some() && input != files.base {
            files.check_parent(&input)?;
        }
        discovery.walk(&input, None, 0, true)?;
    }

    let mut protected = Vec::new();
    let log_identity = if let Some(log) = &log_path {
        protected.extend(discovery.planned.keys().cloned());
        protected.extend(
            discovery
                .records
                .iter()
                .filter_map(|item| item["path"].as_str())
                .map(PathBuf::from),
        );
        validate_log(&files, log, &protected)?
    } else {
        None
    };
    let mut reserved = HashSet::new();
    let mut jobs = Vec::new();
    for (source, relative) in discovery.planned {
        let proposed = out_dir.join(relative).with_extension("pdf");
        let output = available_name(&files, &proposed, &mut reserved)?;
        if log_path.as_ref().is_some_and(|log| *log == output) {
            return Err("batch log would overwrite an output file".to_owned());
        }
        if log_path.is_some() {
            protected.push(output.clone());
        }
        jobs.push((source, output));
    }

    let mode = if dry {
        BatchMode::Plan
    } else if options.has("--stop-on-error") {
        BatchMode::StopOnError
    } else {
        BatchMode::ContinueOnError
    };
    let skipped = discovery.records.len();
    let mut records = discovery.records;
    let mut completed = 0;
    let mut failed = 0;
    let mut completion = BatchCompletion::Drained;
    for (source, output) in jobs {
        if matches!(mode, BatchMode::Plan) {
            records.push(
                json!({"path": source, "output": output, "status": "planned", "steps": steps}),
            );
            continue;
        }
        match process(&files, &source, &output, &steps, &options) {
            Ok((bytes, step_results)) => {
                completed += 1;
                records.push(json!({"path": source, "output": output, "status": "ok", "bytes": bytes, "steps": step_results}));
            }
            Err(error) => {
                failed += 1;
                records.push(json!({"path": source, "status": "error", "error": error}));
                if matches!(mode, BatchMode::StopOnError) {
                    completion = BatchCompletion::StoppedOnError;
                    break;
                }
            }
        }
    }

    let mut log = String::new();
    use std::fmt::Write as _;
    for record in &records {
        let path = record["path"].as_str().unwrap_or_default();
        let status = record["status"].as_str().unwrap_or_default();
        let _ = write!(log, "{path}: {status}: ");
        if let Some(output) = record["output"].as_str() {
            let _ = writeln!(log, "output: {output} steps: {}", record["steps"]);
        } else {
            let message = record["error"]
                .as_str()
                .or_else(|| record["reason"].as_str())
                .unwrap_or_default();
            let _ = writeln!(log, "{message}");
        }
    }
    let _ = write!(
        log,
        "completed: {completed}, failed: {failed}, skipped: {skipped}"
    );
    if let Some(path) = log_path {
        // Revalidate after publishing outputs, when filesystem aliases to their
        // newly created names can be resolved by file identity.
        if validate_log(&files, &path, &protected)? != log_identity {
            return Err("batch log destination changed during processing".to_owned());
        }
        files.write_output(&path, log.as_bytes(), log_identity.is_some())?;
    }
    let report = json!({
        "completed": completed, "failed": failed, "skipped": skipped,
        "stopped": matches!(completion, BatchCompletion::StoppedOnError),
        "dry_run": dry, "files": records, "log": log,
    });
    Ok(report)
}

enum BatchMode {
    Plan,
    ContinueOnError,
    StopOnError,
}

enum BatchCompletion {
    Drained,
    StoppedOnError,
}

fn validate_options(options: &Options<'_>, steps: &[&str]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for (index, &step) in steps.iter().enumerate() {
        if !matches!(step, "convert" | "ocr" | "optimize")
            || !seen.insert(step)
            || step == "convert" && index > 0
        {
            return Err(
                "steps must be unique convert/ocr/optimize steps, with convert first when present"
                    .to_owned(),
            );
        }
    }
    for (flag, step, min, max) in [
        ("--ppi", "optimize", 9.0, 1600.0),
        ("--quality", "optimize", 1.0, 100.0),
        ("--dpi", "ocr", 72.0, 600.0),
    ] {
        if let Some(value) = options.get(flag) {
            if !seen.contains(step) {
                return Err(format!("{flag} requires {step}"));
            }
            let number: f64 = value.parse().map_err(|_| format!("invalid {flag}"))?;
            if !(min..=max).contains(&number) || flag == "--quality" && number.fract() != 0.0 {
                return Err(format!("{flag} requires a value from {min} to {max}"));
            }
        }
    }
    if (options.get("--language").is_some() || options.has("--ocr-all-pages"))
        && !seen.contains("ocr")
    {
        return Err("OCR settings require the ocr step".to_owned());
    }
    Ok(())
}

fn absolute(base: &Path, value: &str) -> Result<PathBuf, String> {
    let mut output = PathBuf::new();
    for part in base.join(value).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            other => output.push(other),
        }
    }
    #[cfg(target_os = "macos")]
    for alias in ["/tmp", "/var"] {
        if let Ok(suffix) = output.strip_prefix(alias) {
            let anchor = fs::canonicalize(alias).map_err(|error| format!("{alias}: {error}"))?;
            if !anchor.is_dir() {
                return Err(format!("{alias} is not a directory"));
            }
            return Ok(anchor.join(suffix));
        }
    }
    Ok(output)
}

struct BatchFiles<'a> {
    root: Option<&'a Root>,
    base: PathBuf,
}

type DirectoryNames = Box<dyn Iterator<Item = io::Result<OsString>>>;

impl BatchFiles<'_> {
    fn resolve(&self, value: &str) -> Result<PathBuf, String> {
        let mut path = absolute(&self.base, value)?;
        if let Some(root) = self.root {
            let (_, relative) = root.scoped_path(&path)?;
            path = if relative == Path::new(".") {
                self.base.clone()
            } else {
                self.base.join(relative)
            };
        }
        Ok(path)
    }

    fn check_parent(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
        self.check_directory_path(parent)
    }

    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        match self.root {
            Some(root) => {
                let (dir, relative) = root.scoped_path(path).map_err(permission_denied)?;
                dir.symlink_metadata(relative)
            }
            None => fs::symlink_metadata(path).map(Metadata::from_just_metadata),
        }
    }

    fn check_directory_path(&self, path: &Path) -> Result<(), String> {
        for folder in path.ancestors() {
            match self.metadata(folder) {
                Ok(metadata) if !metadata.is_dir() => {
                    return Err(format!(
                        "{} is not a directory or is a symbolic link",
                        folder.display()
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", folder.display())),
            }
            if self.root.is_some() && folder == self.base {
                break;
            }
        }
        Ok(())
    }

    fn read_dir(&self, path: &Path) -> io::Result<DirectoryNames> {
        match self.root {
            Some(root) => {
                let (dir, relative) = root.scoped_path(path).map_err(permission_denied)?;
                Ok(Box::new(
                    dir.read_dir(relative)?
                        .map(|entry| entry.map(|entry| entry.file_name())),
                ))
            }
            None => Ok(Box::new(
                fs::read_dir(path)?.map(|entry| entry.map(|entry| entry.file_name())),
            )),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        match self.root {
            Some(root) => {
                let (dir, relative) = root.scoped_path(path).map_err(permission_denied)?;
                Ok(self.base.join(dir.canonicalize(relative)?))
            }
            None => path.canonicalize(),
        }
    }

    fn identity(&self, path: &Path) -> io::Result<same_file::Handle> {
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = match self.root {
            Some(root) => {
                let (dir, relative) = root.scoped_path(path).map_err(permission_denied)?;
                dir.open_with(relative, &options)?
            }
            None => {
                cap_std::fs::File::open_ambient_with(path, &options, cap_std::ambient_authority())?
            }
        };
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular file",
            ));
        }
        same_file::Handle::from_file(file.into_std())
    }

    fn read(&self, input: &Path, limit: u64) -> Result<Vec<u8>, String> {
        match self.root {
            Some(root) => root.read(input, limit).map(|(_, bytes)| bytes),
            None => pdf::read_regular_file(input, limit),
        }
    }

    fn write_output(&self, path: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or("output has no parent folder".to_owned())?;
        self.check_directory_path(parent)?;
        match self.root {
            Some(root) => {
                root.create_directories(parent)?;
                let published = if overwrite {
                    root.save_document_bytes(path, bytes)
                } else {
                    root.save_bytes(path, bytes)
                };
                published.map(|_| ())
            }
            None => write_output(path, parent, bytes, overwrite),
        }
    }
}

fn permission_denied(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn validate_log(
    files: &BatchFiles<'_>,
    log: &Path,
    protected: &[PathBuf],
) -> Result<Option<same_file::Handle>, String> {
    let conflict = || {
        format!(
            "batch log {} would overwrite an input or output file",
            log.display()
        )
    };
    if protected.iter().any(|path| path == log) {
        return Err(conflict());
    }
    match files.metadata(log) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", log.display())),
        Ok(metadata) if !metadata.is_file() => {
            return Err(format!("batch log {} is not a regular file", log.display()));
        }
        Ok(_) => {}
    }
    let handle = files
        .identity(log)
        .map_err(|error| format!("{}: {error}", log.display()))?;
    for path in protected {
        match files.metadata(path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
        match files.identity(path) {
            Ok(other) if handle == other => return Err(conflict()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    Ok(Some(handle))
}

struct Discovery<'a> {
    output: &'a Path,
    files: &'a BatchFiles<'a>,
    recursive: bool,
    convert: bool,
    records: Vec<Value>,
    planned: BTreeMap<PathBuf, PathBuf>,
    visits: usize,
}

impl Discovery<'_> {
    fn walk(
        &mut self,
        input: &Path,
        top: Option<&Path>,
        depth: usize,
        explicit: bool,
    ) -> Result<(), String> {
        if self.visits >= MAX_FILES || depth > MAX_DEPTH {
            return Err("batch discovery limit exceeded".to_owned());
        }
        self.visits += 1;
        let metadata = self
            .files
            .metadata(input)
            .map_err(|error| format!("{}: {error}", input.display()))?;
        if metadata.is_dir() {
            if explicit || self.recursive && !input.starts_with(self.output) {
                let entries = self
                    .files
                    .read_dir(input)
                    .map_err(|error| format!("{}: {error}", input.display()))?;
                for entry in entries {
                    let entry = entry.map_err(|error| error.to_string())?;
                    self.walk(&input.join(entry), top.or(Some(input)), depth + 1, false)?;
                }
            }
        } else if !metadata.is_file() {
            self.records.push(
                json!({"path": input, "status": "skipped", "reason": "link or special file"}),
            );
        } else {
            let source = self
                .files
                .canonicalize(input)
                .map_err(|error| format!("{}: {error}", input.display()))?;
            let extension = source
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if extension == "pdf" || self.convert && convertible(&extension) {
                let relative = top
                    .and_then(|base| input.strip_prefix(base).ok())
                    .map(Path::to_path_buf)
                    .or_else(|| input.file_name().map(PathBuf::from))
                    .ok_or("invalid path".to_owned())?;
                self.planned.entry(source).or_insert(relative);
            } else {
                self.records.push(json!({"path": source, "status": "skipped", "reason": "unsupported input extension"}));
            }
        }
        Ok(())
    }
}

fn convertible(extension: &str) -> bool {
    matches!(
        extension,
        "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "tif"
            | "tiff"
            | "bmp"
            | "gif"
            | "txt"
            | "text"
            | "j2k"
            | "jp2"
            | "jpx"
    )
}

fn available_name(
    files: &BatchFiles<'_>,
    proposed: &Path,
    used: &mut HashSet<PathBuf>,
) -> Result<PathBuf, String> {
    let stem = proposed
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or("invalid output name".to_owned())?;
    for suffix in 1..=MAX_FILES + 1 {
        let output = if suffix == 1 {
            proposed.to_owned()
        } else {
            proposed.with_file_name(format!("{stem} ({suffix}).pdf"))
        };
        match files.metadata(&output) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if used.insert(output.clone()) {
                    return Ok(output);
                }
            }
            Ok(_) => {}
            Err(error) => return Err(format!("{}: {error}", output.display())),
        }
    }
    Err(format!(
        "no output name available for {}",
        proposed.display()
    ))
}

fn process(
    files: &BatchFiles<'_>,
    input: &Path,
    output: &Path,
    steps: &[&str],
    options: &Options<'_>,
) -> Result<(usize, Vec<Value>), String> {
    if options.get("--ppi").is_some() || options.get("--quality").is_some() {
        return Err(
            "optimize: image settings require a qualified optimization provider".to_owned(),
        );
    }
    let extension = input
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (mut bytes, mut document, converted_from) = if extension == "pdf" {
        let bytes = files.read(input, pdf::MAX_INPUT_BYTES)?;
        let document = pdf::parse_unencrypted(&bytes, &input.to_string_lossy())?;
        (bytes, document, None)
    } else if steps.contains(&"convert")
        && matches!(extension.as_str(), "png" | "jpeg" | "jpg" | "tif" | "tiff")
    {
        let (source_size, mut document) = raster_pdf(files, input)?;
        let mut bytes = Vec::new();
        document
            .save_to(&mut bytes)
            .map_err(|error| format!("convert: {error}"))?;
        (bytes, document, Some(source_size))
    } else {
        return Err("convert: no qualified conversion provider for this file type".to_owned());
    };
    if document.get_pages().is_empty() {
        return Err("the input has no readable PDF pages".to_owned());
    }
    let mut results = Vec::new();
    for &step in steps {
        let before = bytes.len();
        // Rewriting a signed document would invalidate its signatures.
        let has_forms = document
            .catalog()
            .is_ok_and(|catalog| catalog.has(b"AcroForm"));
        let signed = document
            .objects
            .values()
            .any(|object| object.as_dict().is_ok_and(|dict| dict.has(b"ByteRange")));
        if step == "ocr" {
            if signed || document.is_encrypted() || document.was_encrypted() {
                return Err("cannot add searchable text to a signed or protected document".into());
            }
            let mut settings = json!({"skip_text_pages":!options.has("--ocr-all-pages")});
            if let Some(language) = options.get("--language") {
                settings["language"] = json!(language);
            }
            if let Some(dpi) = options.get("--dpi") {
                settings["dpi"] = json!(dpi.parse::<f32>().map_err(|e| e.to_string())?);
            }
            let settings = serde_json::from_value(settings).map_err(|e| e.to_string())?;
            let words = crate::automation::ocr::recognize(&document, &settings)?;
            if words.apply(&mut document, false)?.is_some() {
                bytes = crate::automation::document::assembly::encode(&mut document)?;
            }
        }
        if step == "optimize" && !signed && !has_forms {
            document.compress();
            let mut candidate = Vec::new();
            document
                .save_to(&mut candidate)
                .map_err(|error| format!("optimize: {error}"))?;
            if candidate.len() < before {
                bytes = candidate;
            }
        }
        let before = if step == "convert" {
            converted_from.unwrap_or(before)
        } else {
            before
        };
        results.push(json!({"step": step, "bytes_before": before, "bytes_after": bytes.len()}));
    }
    files.write_output(output, &bytes, false)?;
    Ok((bytes.len(), results))
}

fn raster_pdf(files: &BatchFiles<'_>, input: &Path) -> Result<(usize, Document), String> {
    const MAX_RASTER_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_RASTER_PIXELS: u64 = 16_000_000;
    let error = |source: &dyn std::fmt::Display| format!("convert: {}: {source}", input.display());
    let raster = files.read(input, MAX_RASTER_BYTES)?;

    let reader = || {
        image::ImageReader::new(Cursor::new(&raster))
            .with_guessed_format()
            .map_err(|source| error(&source))
    };
    let (width, height) = reader()?
        .into_dimensions()
        .map_err(|source| error(&source))?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_RASTER_PIXELS {
        return Err("convert: unsupported raster page dimensions".to_owned());
    }
    let image = reader()?
        .decode()
        .map_err(|source| error(&source))?
        .into_rgba8();
    let mut rgb = Vec::with_capacity(image.len() / 4 * 3);
    let mut alpha = Vec::with_capacity(image.len() / 4);
    for pixel in image.pixels() {
        rgb.extend_from_slice(&pixel.0[..3]);
        alpha.push(pixel.0[3]);
    }

    let mut document = Document::with_version("1.7");
    let mut image_properties = dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "Width" => width, "Height" => height,
        "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
    };
    if alpha.iter().any(|&value| value != 255) {
        let mask = document.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => width, "Height" => height,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
            },
            alpha,
        ));
        image_properties.set("SMask", mask);
    }
    let image = document.add_object(Stream::new(image_properties, rgb));
    let contents = document.add_object(Stream::new(
        dictionary! {},
        format!("q {width} 0 0 {height} 0 0 cm /Raster Do Q\n").into_bytes(),
    ));
    let root = document.new_object_id();
    let page = document.add_object(dictionary! {
        "Type" => "Page", "Parent" => root, "Contents" => contents,
        "MediaBox" => vec![0.into(), 0.into(), width.into(), height.into()],
        "Resources" => dictionary! {"XObject" => dictionary! {"Raster" => image}},
    });
    document.objects.insert(
        root,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1,
        }),
    );
    let catalog = document.add_object(dictionary! {"Type" => "Catalog", "Pages" => root});
    document.trailer.set("Root", catalog);
    document.compress();
    Ok((raster.len(), document))
}

fn write_output(path: &Path, parent: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temporary
        .write_all(bytes)
        .map_err(|error| error.to_string())?;
    let published = if overwrite {
        temporary.persist(path)
    } else {
        temporary.persist_noclobber(path)
    };
    published.map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(())
}
