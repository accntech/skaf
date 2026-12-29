//! Filesystem portion of document import and export.
use super::{Arc, Document, ExportOptions, FileCheckError, FileStamp, MAX_READ_FILE, OPEN_DOCUMENT_FILE, Opened, Path, Region, safe_save};
use crate::file_access as grants;
use safe_save::FallbackPolicy;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read, Write},
    path::PathBuf,
};

fn permitted(path: &Path, action: grants::Access) -> Result<(), String> {
    // A replacement character is valid in a filename. Never authorize that
    // spelling as a stand-in for an unrelated, non-Unicode path.
    match path.to_str() {
        Some(s) => match action {
            grants::Access::Write => grants::check_write(s),
            grants::Access::Read => grants::check_read(s),
        },
        None if grants::current().is_none() => Ok(()),
        None => Err("automation path rejected: invalid filename encoding".into()),
    }
}
fn readable(path: &Path) -> Result<(), String> {
    permitted(path, grants::Access::Read)
}
fn writable(path: &Path) -> Result<(), String> {
    permitted(path, grants::Access::Write)
}
fn describe(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

pub fn is_empty_file(path: &Path) -> bool {
    readable(path).is_ok() && regular(path, false).is_ok_and(|(_, m)| m.len() == 0)
}
pub(crate) fn canonical(path: &Path) -> Option<PathBuf> {
    readable(path).ok()?;
    path.canonicalize().ok()
}

/// Check before opening devices and again on the handle. Nonblocking mode
/// also covers an intervening replacement with a FIFO.
fn regular(path: &Path, write: bool) -> Result<(File, Metadata), String> {
    let error = describe(path);
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(path, if write { grants::Access::Write } else { grants::Access::Read })?;
        let file = if write {
            let (dir, leaf) = root.scoped_path(&relative)?;
            if !dir.symlink_metadata(leaf).map_err(&error)?.is_file() {
                return Err(format!("{}: not a regular file", path.display()));
            }
            let mut flags = confined_files::OpenOptions::new();
            flags.write(true);
            #[cfg(unix)]
            {
                use confined_files::OpenOptionsExt;
                flags.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
            }
            dir.open_with(leaf, &flags).map_err(&error)?
        } else {
            root.open_regular(&relative, u64::MAX)?.1
        }
        .into_std();
        let stat = file.metadata().map_err(&error)?;
        if !stat.is_file() {
            return Err(format!("{}: not a regular file", path.display()));
        }
        return Ok((file, stat));
    }
    let before = path.metadata().map_err(&error)?;
    if !before.is_file() {
        return Err(format!("{}: not a file", path.display()));
    }
    let mut flags = File::options();
    flags.write(write).read(!write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        flags.custom_flags(libc::O_NONBLOCK | if write { libc::O_NOFOLLOW } else { 0 });
    }
    let handle = flags.open(path).map_err(&error)?;
    let after = handle.metadata().map_err(&error)?;
    if !after.is_file() {
        return Err(format!("{}: not a file", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(format!("{}: file changed while opening", path.display()));
        }
    }
    Ok((handle, after))
}

fn read_up_to(file: File, size: u64, cap: u64) -> io::Result<Vec<u8>> {
    let mut result = Vec::new();
    result.try_reserve_exact(cap.min(size).min(8 << 20) as usize).map_err(io::Error::other)?;
    file.take(cap).read_to_end(&mut result)?;
    Ok(result)
}

/// Low-level reader used for pre-authorized sources. A sentinel byte
/// distinguishes a file that ended at the limit from a truncated prefix.
pub fn read_regular_file(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let (file, stat) = regular(path, false).ok()?;
    read_up_to(file, stat.len(), limit.saturating_add(1)).ok()
}
pub fn read_regular_file_within(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let (file, stat) = regular(path, false).ok()?;
    if stat.len() > limit {
        return None;
    }
    let bytes = read_up_to(file, stat.len(), limit.saturating_add(1)).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}
fn entire(path: &Path, max: u64, excess: impl Fn() -> String) -> Result<Vec<u8>, String> {
    readable(path)?;
    let (file, meta) = regular(path, false)?;
    if meta.len() > max {
        return Err(excess());
    }
    let bytes = read_up_to(file, meta.len(), max.saturating_add(1)).map_err(describe(path))?;
    if bytes.len() as u64 > max { Err(excess()) } else { Ok(bytes) }
}
pub fn read_document(path: &Path) -> Result<Vec<u8>, String> {
    entire(path, MAX_READ_FILE, || format!("{} exceeds the 2 GB file limit", path.display()))
}
pub fn read_file(path: &str) -> Result<Vec<u8>, String> {
    read_file_capped(path, MAX_READ_FILE, "file")
}
pub fn read_file_capped(path: &str, max: u64, label: &str) -> Result<Vec<u8>, String> {
    entire(Path::new(path), max, || format!("{path}: the {label} is larger than {} MB", max >> 20))
}
pub fn read_file_head(path: &str, max: u64) -> Result<Vec<u8>, String> {
    let source = Path::new(path);
    readable(source)?;
    let (file, stat) = regular(source, false)?;
    read_up_to(file, stat.len(), max).map_err(describe(source))
}

pub fn open_path_in(path: &Path, key: Option<&str>, region: &Region) -> Opened {
    open_path_with_region(path, key, Some(region))
}

pub(super) fn open_path_with_region(path: &Path, key: Option<&str>, region: Option<&Region>) -> Opened {
    let input = read_document(path)?;
    let name = path.to_string_lossy();
    if !matches!(super::extension(&name).as_ref(), "htm" | "html" | "xhtml") {
        return super::open_prepared(&name, &input, key, region);
    }
    let images = LocalImages::new(path.parent().unwrap_or(Path::new(".")));
    let page = super::page_defaults(region);
    let decoded = formats::html::decode(&input);
    let mut book = formats::html::import_on(&decoded, &|src| images.load(src), &page)?;
    super::fit_pictures(&mut book);
    Ok((super::prepare(book), false))
}

/// Per-import cache. Each occurrence consumes the budget even on a hit.
pub(crate) struct LocalImages {
    base: Option<PathBuf>,
    limit: u64,
    available: Cell<u64>,
    known: RefCell<HashMap<PathBuf, Arc<Vec<u8>>>>,
}
impl LocalImages {
    pub(crate) fn new(dir: &Path) -> Self {
        Self::with_limits(dir, 256 << 20, 1 << 30)
    }
    pub(crate) fn with_limits(dir: &Path, limit: u64, total: u64) -> Self {
        let directory = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        Self { base: directory.canonicalize().ok(), limit, available: Cell::new(total), known: RefCell::default() }
    }
    fn local(&self, reference: &str) -> Option<PathBuf> {
        let base = self.base.as_ref()?;
        let raw = reference.split(['?', '#']).next()?;
        if raw.is_empty() || raw.starts_with("//") {
            return None;
        }
        let decoded = String::from_utf8(formats::model::percent_decode(raw)).ok()?;
        let path = Path::new(&decoded);
        if path.has_root() || decoded.split('/').next()?.contains(':') || (cfg!(windows) && decoded.contains(':')) {
            return None;
        }
        let absolute = base.join(path).canonicalize().ok()?;
        if !absolute.starts_with(base) {
            return None;
        }
        readable(&absolute).ok()?;
        Some(absolute)
    }
    fn charge(&self, count: u64) -> Option<()> {
        let before = self.available.get();
        self.available.set(before.saturating_sub(count));
        (count <= before).then_some(())
    }
    pub(crate) fn load(&self, reference: &str) -> Option<Arc<Vec<u8>>> {
        let path = self.local(reference)?;
        if let Some(hit) = self.known.borrow().get(&path) {
            self.charge(hit.len() as u64)?;
            return Some(Arc::clone(hit));
        }
        let capacity = self.limit.min(self.available.get());
        let probe = capacity.saturating_add(1);
        let (stream, metadata) = regular(&path, false).ok()?;
        // Charge a rejected probe without reading a large file just to
        // discover that it is too big.
        if metadata.len() > capacity {
            self.charge(probe)?;
            return None;
        }
        let content = read_up_to(stream, metadata.len(), probe).ok()?;
        self.charge(content.len() as u64)?;
        if content.len() as u64 > capacity {
            return None;
        }
        let bytes = Arc::new(content);
        let mut cache = self.known.borrow_mut();
        if cache.len() < 64 {
            cache.insert(path, Arc::clone(&bytes));
        }
        Some(bytes)
    }
}

pub fn check_regular_file_setting(path: &Path, max: u64, key: &str) -> Result<(), FileCheckError> {
    use super::FileCheckKind::{Access, Directory, Missing, Size, Symlink};
    let access = |detail| FileCheckError::new(Access, detail);
    readable(path).and_then(|()| writable(path)).map_err(access)?;
    let label = path.display();
    let state = path.symlink_metadata().map_err(|error| access(describe(path)(error)))?;
    if state.is_symlink() {
        return Err(FileCheckError::new(Symlink, format!("`{key}`: {label} is a symbolic link, not a regular file")));
    }
    if state.is_dir() {
        return Err(FileCheckError::new(Directory, format!("`{key}`: {label} is a folder, not a file")));
    }
    if !state.is_file() {
        return Err(FileCheckError::new(Missing, format!("no file at {label}")));
    }
    let large = || FileCheckError::new(Size, format!("{label} is larger than the custom dictionary limit"));
    if state.len() > max {
        return Err(large());
    }
    if state.permissions().readonly() {
        return Err(access(format!("{label}: file is read-only")));
    }
    let (_, actual) = regular(path, true).map_err(access)?;
    if actual.len() > max {
        return Err(large());
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub len: u64,
    pub modified: Option<u64>,
}
impl DirEntry {
    fn from_disk(item: fs::DirEntry) -> Option<Self> {
        let path = item.path();
        readable(&path).ok()?;
        let meta = path.metadata().ok()?;
        if !(meta.is_dir() || meta.is_file()) {
            return None;
        }
        let modified = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|time| time.as_secs());
        Some(Self {
            name: item.file_name().to_string_lossy().into_owned(),
            path,
            dir: meta.is_dir(),
            len: if meta.is_dir() { 0 } else { meta.len() },
            modified,
        })
    }
}
pub fn list_dir(path: &Path, max: usize) -> Result<(Vec<DirEntry>, bool), String> {
    readable(path)?;
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(path, grants::Access::Read)?;
        let (dir, name) = root.scoped_path(&relative)?;
        let folder = dir.open_dir(name).map_err(describe(path))?;
        let mut entries = folder.entries().map_err(describe(path))?;
        let batch = entries
            .by_ref()
            .take(max)
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let stat = folder.symlink_metadata(&name).ok()?;
                if !stat.is_file() && !stat.is_dir() {
                    return None;
                }
                let modified = stat.modified().ok()?.into_std().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
                Some(DirEntry {
                    path: path.join(&name),
                    name: name.to_string_lossy().into_owned(),
                    dir: stat.is_dir(),
                    len: if stat.is_dir() { 0 } else { stat.len() },
                    modified,
                })
            })
            .collect();
        return Ok((batch, entries.next().is_some()));
    }
    let mut entries = path.read_dir().map_err(describe(path))?;
    let batch = entries.by_ref().take(max).filter_map(Result::ok).filter_map(DirEntry::from_disk).collect();
    Ok((batch, entries.next().is_some()))
}
pub fn package_title(path: &Path, max_file: u64, max_part: u64) -> Option<String> {
    readable(path).ok()?;
    let (input, info) = regular(path, false).ok()?;
    if info.len() > max_file {
        return None;
    }
    docx::package_title(io::BufReader::new(input), max_part)
}

pub(crate) fn read_app_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(describe(path)(e)),
        Ok(_) => {
            read_regular_file_within(path, limit).map(Some).ok_or_else(|| format!("Cannot read {} within the limit of {limit} bytes", path.display()))
        }
    }
}
pub(crate) fn write_app_file(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(path, grants::Access::Write)?;
        if let Some(parent) = relative.parent().filter(|p| !p.as_os_str().is_empty()) {
            root.create_directories(parent)?;
        }
        return root.save_document_bytes(&relative, content).map(drop);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(describe(parent))?;
    }
    publish(path, content)
}
pub(crate) fn remove_app_file(path: &Path) -> Result<(), String> {
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(path, grants::Access::Write)?;
        let (dir, name) = root.scoped_path(&relative)?;
        return match dir.remove_file(name) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(describe(path)(e)),
            _ => Ok(()),
        };
    }
    fs::remove_file(path).or_else(|error| if error.kind() == ErrorKind::NotFound { Ok(()) } else { Err(describe(path)(error)) })
}
fn publish(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(path, grants::Access::Write)?;
        return root.save_document_bytes(&relative, data).map(drop);
    }
    safe_save::publish_profile_bytes(path, data).map_err(describe(path))
}

fn can_recase(source: &Path, target: &Path) -> bool {
    let Some((a, b)) = source.file_name().zip(target.file_name()) else { return false };
    if source.parent() != target.parent() || a == b || a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase() {
        return false;
    }
    let parent = source.parent().filter(|s| !s.as_os_str().is_empty()).unwrap_or(Path::new("."));
    parent.read_dir().is_ok_and(|mut files| files.all(|f| f.is_ok_and(|entry| entry.file_name() != b)))
}
pub fn rename_file(source: &Path, target: &Path) -> Result<(), String> {
    readable(source)?;
    writable(source)?;
    writable(target)?;
    let failure = |e: io::Error| format!("Rename failed for this document ({e})");
    if let Some(rules) = grants::current() {
        let (root, old) = rules.binding(source, grants::Access::Write)?;
        let (_, new) = rules.binding(target, grants::Access::Write)?;
        let (dir, old) = root.scoped_path(&old)?;
        if source.symlink_metadata().map_err(failure)?.is_symlink() || !dir.symlink_metadata(old).map_err(failure)?.is_file() || target.is_symlink() {
            return Err("Only regular documents can be renamed".into());
        }
        #[cfg(any(target_vendor = "apple", target_os = "linux"))]
        {
            // Pin both parents before using the single-component syscall.
            let parent = |p: &Path| dir.open_dir(p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))).map_err(failure);
            let from = parent(old)?;
            let to = parent(&new)?;
            return rustix::fs::renameat_with(
                &from,
                old.file_name().ok_or("Missing source name")?,
                &to,
                new.file_name().ok_or("Missing output name")?,
                rustix::fs::RenameFlags::NOREPLACE,
            )
            .map_err(|e| failure(e.into()));
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
        {
            dir.hard_link(old, dir, &new).map_err(failure)?;
            return dir.remove_file(old).map_err(failure);
        }
    }
    if let Err(e) = fs::hard_link(source, target) {
        return if e.kind() == ErrorKind::AlreadyExists && can_recase(source, target) {
            fs::rename(source, target).map_err(failure)
        } else {
            Err(failure(e))
        };
    }
    if let Err(e) = fs::remove_file(source) {
        // Avoid removing an independently replaced entry on rollback.
        if let Ok(id) = grants::file_identity(source)
            && grants::file_identity(target).is_ok_and(|other| id == other)
        {
            let _ = fs::remove_file(target);
        }
        return Err(failure(e));
    }
    Ok(())
}

impl FileStamp {
    fn of_scoped(info: &confined_files::Metadata) -> Self {
        Self { observed: (info.len(), info.modified().ok().map(|time| time.into_std())) }
    }
    pub(super) fn of(info: &Metadata) -> Self {
        Self { observed: (info.len(), info.modified().ok()) }
    }

    fn matches(&self, info: &Metadata) -> bool {
        // Verify kind and length before asking for the optional modification time.
        let (len, modified) = self.observed;
        info.is_file() && info.len() == len && info.modified().ok() == modified
    }
}
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(path, grants::Access::Read).or_else(|_| rules.binding(path, grants::Access::Write)).ok()?;
        let (dir, name) = root.scoped_path(&relative).ok()?;
        let stat = dir.metadata(name).ok()?;
        return stat.is_file().then(|| FileStamp::of_scoped(&stat));
    }
    let stat = path.metadata().ok()?;
    stat.is_file().then(|| FileStamp::of(&stat))
}
#[derive(Copy, Clone, Default)]
pub(crate) struct DocumentSaveTarget<'a> {
    pub(crate) allow_in_place: bool,
    pub(crate) recovery_root: Option<&'a Path>,
}

#[derive(Debug)]
struct SaveConflict(String);
impl std::fmt::Display for SaveConflict {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(fmt, "Skaf cannot save {} because another program changed or removed the file", self.0)
    }
}
impl std::error::Error for SaveConflict {}

struct Publication<'a> {
    file: &'a Path,
    prior: Option<FileStamp>,
    config: DocumentSaveTarget<'a>,
}
impl<'a> Publication<'a> {
    fn begin(file: &'a Path, prior: Option<FileStamp>, config: DocumentSaveTarget<'a>) -> Result<Self, String> {
        writable(file)?;
        Ok(Self { file, prior, config })
    }
    fn validate(&self, handle: Option<&Metadata>) -> io::Result<()> {
        let Some(expected) = self.prior else { return Ok(()) };
        let same = match handle {
            None => self.file.metadata().is_ok_and(|stat| expected.matches(&stat)),
            Some(stat) => expected.matches(stat),
        };
        if same {
            return Ok(());
        }
        let name = self.file.file_name().unwrap_or(self.file.as_os_str());
        Err(io::Error::other(SaveConflict(name.to_string_lossy().into_owned())))
    }
    fn finish(self, data: &[u8], locked: bool) -> Result<FileStamp, String> {
        if let Some(rules) = grants::current() {
            let (root, relative) = rules.binding(self.file, grants::Access::Write)?;
            let (_, staged) = root.save_checked(
                &relative,
                true,
                |out| out.write_all(data),
                |stat| {
                    if stat.is_some_and(|s| s.permissions().readonly()) {
                        return Err(format!("{}: file is read-only", self.file.display()));
                    }
                    if self.prior.is_some() && stat.map(FileStamp::of_scoped) != self.prior {
                        return Err(SaveConflict(self.file.display().to_string()).to_string());
                    }
                    Ok(())
                },
            )?;
            return Ok(FileStamp::of_scoped(&staged));
        }
        let policy = match (locked, self.config.allow_in_place) {
            (true, _) => FallbackPolicy::AtomicOnly,
            (_, true) => FallbackPolicy::AllowInPlace,
            _ => FallbackPolicy::ReplaceOnly,
        };
        writable(self.file)?;
        let action = safe_save::write_checked(self.file, data, policy, self.prior.is_some(), self.config.recovery_root, |meta| self.validate(meta));
        match action {
            Ok(info) => Ok(FileStamp::of(&info)),
            Err(e) if safe_save::has_error::<SaveConflict>(&e) => Err(e.to_string()),
            Err(e) => Err(describe(self.file)(e)),
        }
    }
}
pub fn save_path_with(file: &Path, doc: &Document, password: Option<&str>, options: &ExportOptions) -> Result<(), String> {
    let publication = Publication::begin(file, None, DocumentSaveTarget::default())?;
    let name = file.to_string_lossy();
    let (content, protected) = super::encode_for_publication(&name, doc, password, options)?;
    publication.finish(&content, protected)?;
    Ok(())
}

pub fn save_path_checked(
    file: &Path,
    doc: &Document,
    key: Option<&str>,
    opts: &ExportOptions,
    prior: Option<FileStamp>,
) -> Result<FileStamp, String> {
    save_path_checked_for_document(file, doc, key, opts, prior, DocumentSaveTarget::default())
}
pub(crate) fn save_path_checked_for_document(
    file: &Path,
    doc: &Document,
    key: Option<&str>,
    opts: &ExportOptions,
    prior: Option<FileStamp>,
    config: DocumentSaveTarget<'_>,
) -> Result<FileStamp, String> {
    let job = Publication::begin(file, prior, config)?;
    let label = file.to_string_lossy();
    let (encoded, protected) = super::encode_for_publication(&label, doc, key, opts)?;
    job.finish(&encoded, protected)
}
pub fn save_text_path_checked(file: &Path, value: &str, prior: Option<FileStamp>) -> Result<FileStamp, String> {
    save_text_path_checked_for_document(file, value, prior, DocumentSaveTarget::default())
}
pub(crate) fn save_text_path_checked_for_document(
    file: &Path,
    value: &str,
    prior: Option<FileStamp>,
    config: DocumentSaveTarget<'_>,
) -> Result<FileStamp, String> {
    Publication::begin(file, prior, config)?.finish(value.as_bytes(), false)
}
pub(crate) fn save_pdf_with_font_notices(
    file: &Path,
    doc: &Document,
    opts: &ExportOptions,
    prior: Option<FileStamp>,
) -> Result<(FileStamp, Vec<(&'static str, String)>), String> {
    let job = Publication::begin(file, prior, DocumentSaveTarget::default())?;
    let mut report = vec![];
    let data = crate::io_ext::export_pdf(doc, opts, |pages| {
        report = crate::cmd::font::output_metric_font_notices(&pages.pages);
    })?;
    Ok((job.finish(&data, false)?, report))
}

/// Publish an automation export without converting its path to Unicode.
/// Check grants for the original entry and any redirected destination.
pub fn write_export(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if grants::current().is_some() {
        return Publication::begin(path, None, DocumentSaveTarget::default())?.finish(bytes, false).map(drop);
    }
    let mut file = path.to_owned();
    for _ in 0..=40 {
        writable(&file)?;
        match file.symlink_metadata() {
            Ok(entry) if entry.is_symlink() => {
                let target = file.read_link().map_err(describe(&file))?;
                file.pop();
                file.push(target);
            }
            Ok(entry) if !entry.is_file() => return Err(format!("{}: expected a regular file", file.display())),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(describe(&file)(e)),
            _ => return safe_save::export::install(&file, bytes).map_err(describe(&file)),
        }
    }
    Err(format!("{}: too many symbolic links", path.display()))
}

pub fn write_file(path: &str, bytes: &[u8]) -> Result<(), String> {
    grants::check_write(path)?;
    publish(Path::new(path), bytes)
}
pub(crate) fn write_dictionary_file(path: &str, bytes: &[u8], expected: Option<FileStamp>) -> Result<(), String> {
    let file = Path::new(path);
    if expected.is_some() {
        return Publication::begin(file, expected, DocumentSaveTarget::default())?.finish(bytes, false).map(drop);
    }
    writable(file)?;
    if let Some(rules) = grants::current() {
        let (root, relative) = rules.binding(file, grants::Access::Write)?;
        return root.save_bytes(&relative, bytes).map(drop);
    }
    safe_save::write_new(file, bytes).map_err(describe(file))
}

/// For missing files a directory identity and folded basename stand in for
/// the inode. Resolve dangling link chains with the same finite hop limit.
fn pending_name(path: &Path) -> Option<((u64, u64), String)> {
    let mut current = std::path::absolute(path).ok()?;
    let mut place = None;
    for step in 0..=40 {
        let parent = current.parent()?;
        let Ok(folder) = grants::file_identity(parent) else { break };
        place = Some((folder, current.file_name()?.to_string_lossy().to_lowercase()));
        if step == 40 {
            break;
        }
        let Ok(link) = current.read_link() else { break };
        current = parent.join(link);
    }
    place
}
pub(crate) fn overlaps(path: &Path, opened: &[PathBuf]) -> Result<bool, String> {
    if opened.iter().any(|p| p == path) {
        return Ok(true);
    }
    let key = |file: &Path| match grants::file_identity(file) {
        Ok(id) => Ok(Some(id)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot check whether {} is already open ({e})", file.display())),
    };
    if let Some(id) = key(path)? {
        for other in opened {
            if key(other)? == Some(id) {
                return Ok(true);
            }
        }
    } else if let Some(destination) = pending_name(path) {
        for other in opened {
            if key(other)?.is_none() && pending_name(other).as_ref() == Some(&destination) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
pub fn write_file_beside_open(path: &str, bytes: &[u8], opened: &[PathBuf]) -> Result<(), String> {
    let destination = Path::new(path);
    writable(destination)?;
    if overlaps(destination, opened)? {
        return Err(OPEN_DOCUMENT_FILE.to_owned());
    }
    publish(destination, bytes)
}

#[cfg(all(test, unix))]
mod grant_tests {
    use super::*;

    #[test]
    fn replacing_a_root_does_not_redirect_reads_or_saves() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let saved = tmp.path().join("original");
        fs::create_dir(&root).unwrap();
        let file = root.join("letter.txt");
        fs::write(&file, b"original").unwrap();
        let grant = grants::AutomationRoots::new(Some(&root), Some(&root)).unwrap();
        fs::rename(&root, &saved).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(&file, b"private").unwrap();
        grants::confine(grant.as_ref(), || {
            assert_eq!(read_document(&file).unwrap(), b"original");
            let stamp = file_stamp(&file).unwrap();
            let written = save_text_path_checked(&file, "edited", Some(stamp)).unwrap();
            assert_eq!(file_stamp(&file), Some(written));
            assert!(save_text_path_checked(&file, "stale", Some(stamp)).is_err());
            write_export(&root.join("new.txt"), b"export").unwrap();
            assert_eq!(list_dir(&root, 10).unwrap().0.len(), 2);
        });
        assert_eq!(fs::read(&file).unwrap(), b"private");
        assert_eq!(fs::read(saved.join("letter.txt")).unwrap(), b"edited");
        assert_eq!(fs::read(saved.join("new.txt")).unwrap(), b"export");
        assert!(!root.join("new.txt").exists());
    }
}
