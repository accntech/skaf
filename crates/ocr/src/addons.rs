//! Discover OCR add-ons and read their model data under explicit limits.
//!
//! Symlinks below search roots and path traversal in model file names are
//! refused. File identity is checked on the opened handle where supported.
//! These checks assume locally installed model folders. A concurrent writer
//! with access to the same folders can still race component checks.

use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub use crate::addon_manifest::MANIFEST_FILE;
use crate::addon_manifest::{MAX_MANIFEST_BYTES, ManifestError, OcrModelManifest, parse_manifest_bytes, safe_relative, to_hex};

/// Folder names that are a bare model of the engine of the same name.
pub const BARE_ENGINE_FOLDERS: [&str; 1] = ["ocrs"];

/// The folder, under each of [`Models::search_dirs`](crate::Models::search_dirs), that
/// [`default_roots`] names.
pub const ADDONS_FOLDER: &str = "ocr-addons";

/// Folder levels below a root searched for add-ons.
pub const MAX_ADDON_DEPTH: usize = 3;

/// Ceiling on folders visited across all roots.
pub const MAX_FOLDERS_VISITED: usize = 2_000;

/// Ceiling on entries read from one folder listing.
pub const MAX_ENTRIES_PER_FOLDER: usize = 4_096;

/// Ceiling on folder entries read across all roots.
pub const MAX_ENTRIES_READ: usize = 20_000;

/// Ceiling on models registered across all roots.
pub const MAX_MODELS: usize = 256;

/// Largest single file [`OcrModel::verify_within`] hashes, in bytes (1 GiB).
pub const MAX_VERIFY_FILE_BYTES: u64 = 1 << 30;

/// Bytes a [`VerifyBudget::default`] lets one caller hash across models (4 GiB).
pub const MAX_VERIFY_BYTES: u64 = 4 << 30;

/// The default search roots: [`ADDONS_FOLDER`] under each model search directory, in its order.
#[must_use]
pub fn default_roots() -> Vec<PathBuf> {
    crate::Models::search_dirs().into_iter().map(|d| d.join(ADDONS_FOLDER)).collect()
}

/// One discovered model folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrModel {
    /// Unique id: the manifest's `name`, or the engine for a bare folder.
    pub name: String,
    /// The engine token.
    pub engine: String,
    /// The model folder.
    pub folder: PathBuf,
    /// The search root it was found under.
    pub root: PathBuf,
    /// The manifest; `None` for a bare engine folder.
    pub manifest: Option<OcrModelManifest>,
}

impl OcrModel {
    pub fn label(&self) -> Option<&str> {
        self.manifest.as_ref()?.label.as_deref()
    }
    pub fn languages(&self) -> &[String] {
        self.manifest.as_ref().map_or(&[], |m| m.languages.as_slice())
    }
    pub fn version(&self) -> Option<&str> {
        self.manifest.as_ref()?.version.as_deref()
    }
    pub fn licence(&self) -> Option<&str> {
        self.manifest.as_ref()?.licence.as_deref()
    }
    pub fn listed_files(&self) -> impl Iterator<Item = &str> {
        self.manifest.iter().flat_map(|m| &m.files).map(|digest| digest.file.as_str())
    }

    pub fn file_path(&self, rel: &str) -> PathBuf {
        let mut path = self.folder.clone();
        for name in rel.split('/') {
            path.push(name);
        }
        path
    }

    pub fn has_files(&self, required: &[&str]) -> bool {
        required.iter().all(|name| resolve_file(&self.folder, name).is_ok())
    }

    pub fn verify(&self) -> Result<usize, VerifyError> {
        self.verify_within(&mut VerifyBudget::default(), |_| true)
    }

    pub fn verify_within(&self, budget: &mut VerifyBudget, mut allowed: impl FnMut(&Path) -> bool) -> Result<usize, VerifyError> {
        let Some(manifest) = &self.manifest else { return Ok(0) };
        let mut scratch = Vec::new();
        for entry in &manifest.files {
            let requested = self.file_path(&entry.file);
            if !allowed(&requested) {
                return Err(VerifyError::Outside { path: requested });
            }
            let checked = resolve_file(&self.folder, &entry.file)?;
            let bytes = checked.check_limit(budget.remaining)?;
            budget.remaining -= bytes;
            let mut input = checked.open()?.take(bytes.saturating_add(1));
            if scratch.is_empty() {
                scratch.resize(64 * 1024, 0);
            }
            let (digest, n) = stream_hash(&checked.path, &mut input, &mut scratch)?;
            if n != bytes {
                return Err(VerifyError::Changed { path: checked.path });
            }
            require_digest(&checked.path, digest, &entry.sha256)?;
        }
        Ok(manifest.files.len())
    }

    pub fn read_file(&self, rel: &str, limit: u64) -> Result<Vec<u8>, VerifyError> {
        let checked = resolve_file(&self.folder, rel)?;
        let expected_length = checked.check_limit(limit)?;
        let mut bytes = Vec::new();
        let capacity = usize::try_from(expected_length).map_err(|_| checked.oversize(limit))?;
        bytes.try_reserve_exact(capacity).map_err(|_| checked.oversize(limit))?;
        let mut file = checked.open()?;
        file.by_ref().take(expected_length).read_to_end(&mut bytes).map_err(|e| io_error(&checked.path, e))?;
        if bytes.len() != capacity || file.read(&mut [0u8; 1]).map_err(|e| io_error(&checked.path, e))? != 0 {
            return Err(VerifyError::Changed { path: checked.path });
        }
        if let Some(expected) = self.manifest.as_ref().and_then(|m| m.files.iter().find(|f| f.file == rel)) {
            require_digest(&checked.path, Sha256::digest(&bytes).into(), &expected.sha256)?;
        }
        Ok(bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifyBudget {
    remaining: u64,
}

impl VerifyBudget {
    pub fn new(bytes: u64) -> Self {
        Self { remaining: bytes }
    }
    pub fn remaining(&self) -> u64 {
        self.remaining
    }
}
impl Default for VerifyBudget {
    fn default() -> Self {
        Self::new(MAX_VERIFY_BYTES)
    }
}

/// Why [`OcrModel::verify_within`] refused a model.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum VerifyError {
    /// A listed file could not be read.
    #[error("{}: {reason}", path.display())]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The I/O error, as text.
        reason: String,
    },
    /// A listed file's SHA-256 differs from the manifest's.
    #[error("{}: SHA-256 is {actual}, the manifest says {expected}", path.display())]
    Mismatch {
        /// The file.
        path: PathBuf,
        /// Manifest value, lower-case hex.
        expected: String,
        /// Computed value, lower-case hex.
        actual: String,
    },
    /// A listed path, or a folder on the way to it, is a link or not a plain file.
    #[error("{}: not a plain file in the add-on folder (links are not followed)", path.display())]
    NotAFile {
        /// The path.
        path: PathBuf,
    },
    /// A listed file is larger than the per-file limit or what is left of the budget.
    #[error("{}: {len} bytes, over the {limit}-byte limit left for checking", path.display())]
    TooLarge {
        /// The file.
        path: PathBuf,
        /// Its size.
        len: u64,
        /// The limit it exceeded.
        limit: u64,
    },
    /// The caller does not allow reading this file.
    #[error("{}: outside the folders that may be read", path.display())]
    Outside {
        /// The path.
        path: PathBuf,
    },
    /// The file changed between being looked at and being read.
    #[error("{}: changed while it was being checked", path.display())]
    Changed {
        /// The file.
        path: PathBuf,
    },
}

struct CheckedFile {
    path: PathBuf,
    seen: Metadata,
}

impl CheckedFile {
    fn check_limit(&self, limit: u64) -> Result<u64, VerifyError> {
        let limit = limit.min(MAX_VERIFY_FILE_BYTES);
        let len = self.seen.len();
        if len > limit { Err(self.oversize(limit)) } else { Ok(len) }
    }

    fn oversize(&self, limit: u64) -> VerifyError {
        VerifyError::TooLarge { path: self.path.clone(), len: self.seen.len(), limit }
    }

    fn open(&self) -> Result<File, VerifyError> {
        let file = open_unfollowed(&self.path).map_err(|e| io_error(&self.path, e))?;
        let fresh = file.metadata().map_err(|e| io_error(&self.path, e))?;
        if !same_plain_file(&self.seen, &fresh) || self.seen.len() != fresh.len() {
            return Err(VerifyError::Changed { path: self.path.clone() });
        }
        Ok(file)
    }
}

fn resolve_file(folder: &Path, rel: &str) -> Result<CheckedFile, VerifyError> {
    if !safe_relative(rel) {
        return Err(VerifyError::NotAFile { path: folder.join(rel) });
    }
    let mut path = folder.to_path_buf();
    let (directories, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    for part in directories.split('/').filter(|p| !p.is_empty()) {
        path.push(part);
        let form = fs::symlink_metadata(&path).map_err(|e| io_error(&path, e))?;
        if !form.is_dir() || form.file_type().is_symlink() {
            return Err(VerifyError::NotAFile { path });
        }
    }
    path.push(file);
    let seen = fs::symlink_metadata(&path).map_err(|e| io_error(&path, e))?;
    if !seen.is_file() || seen.file_type().is_symlink() {
        return Err(VerifyError::NotAFile { path });
    }
    Ok(CheckedFile { path, seen })
}

fn io_error(path: &Path, error: io::Error) -> VerifyError {
    VerifyError::Unreadable { path: path.to_path_buf(), reason: error.to_string() }
}

fn open_unfollowed(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    options.open(path)
}

fn same_plain_file(seen: &Metadata, current: &Metadata) -> bool {
    if current.file_type().is_symlink() || !current.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if seen.dev() != current.dev() || seen.ino() != current.ino() {
            return false;
        }
    }
    #[cfg(not(unix))]
    let _ = seen;
    true
}

fn stream_hash(path: &Path, reader: &mut impl Read, buffer: &mut [u8]) -> Result<([u8; 32], u64), VerifyError> {
    let mut count = 0u64;
    let mut hash = Sha256::new();
    loop {
        match reader.read(buffer) {
            Ok(0) => return Ok((hash.finalize().into(), count)),
            Ok(n) => {
                hash.update(&buffer[..n]);
                count = count.saturating_add(n as u64);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io_error(path, e)),
        }
    }
}

fn require_digest(path: &Path, actual: [u8; 32], expected: &[u8; 32]) -> Result<(), VerifyError> {
    if &actual == expected {
        Ok(())
    } else {
        Err(VerifyError::Mismatch { path: path.to_path_buf(), expected: to_hex(expected), actual: to_hex(&actual) })
    }
}

pub fn check_digest(path: &Path, reader: &mut impl Read, expected: &[u8; 32]) -> Result<(), VerifyError> {
    let (actual, _) = stream_hash(path, reader, &mut vec![0; 64 * 1024])?;
    require_digest(path, actual, expected)
}

/// Something discovery skipped or chose; each is a line a caller should show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DiscoveryNote {
    /// A search root does not exist or is not a folder.
    #[error("OCR model folder {} does not exist", .0.display())]
    RootMissing(PathBuf),
    /// A folder's manifest did not parse; the folder was skipped.
    #[error("skipped {}: {error}", path.display())]
    BadManifest {
        /// The manifest file.
        path: PathBuf,
        /// Why.
        error: ManifestError,
    },
    /// A folder or manifest could not be read; it was skipped.
    #[error("skipped {}: {reason}", path.display())]
    Unreadable {
        /// The path.
        path: PathBuf,
        /// The I/O error, as text.
        reason: String,
    },
    /// A linked folder or manifest below a root; links are not followed.
    #[error("skipped {}: links are not followed", .0.display())]
    Link(PathBuf),
    /// A second model with an already-seen name; the first one wins.
    #[error("OCR model `{name}` in {} is shadowed by the one in {}", ignored.display(), kept.display())]
    Shadowed {
        /// The shared name.
        name: String,
        /// The folder in use.
        kept: PathBuf,
        /// The folder ignored.
        ignored: PathBuf,
    },
    /// A manifest carries keys this build does not know; they were ignored.
    #[error("{}: ignored unknown manifest key(s): {}", folder.display(), keys.join(", "))]
    UnknownKeys {
        /// The add-on folder.
        folder: PathBuf,
        /// The keys.
        keys: Vec<String>,
    },
    /// A ceiling stopped the walk or a listing; what lay beyond it was not searched.
    #[error("stopped searching for OCR models at {}: {limit}", at.display())]
    Ceiling {
        /// Where it stopped.
        at: PathBuf,
        /// Which ceiling.
        limit: String,
    },
}

/// What [`discover_ocr_models`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OcrModelDiscovery {
    /// Models in priority order: root order, then sorted folder order.
    pub models: Vec<OcrModel>,
    /// Everything skipped or shadowed, in walk order.
    pub notes: Vec<DiscoveryNote>,
    /// Roots and folders the caller's filter refused: counted, never read or named.
    pub outside: usize,
}

/// The result of [`OcrModelDiscovery::for_engine`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineMatch<'a> {
    /// The first model of the engine holding every required file.
    pub chosen: Option<&'a OcrModel>,
    /// Earlier models of the engine passed over for lacking a required file.
    pub incomplete: Vec<&'a OcrModel>,
}

impl OcrModelDiscovery {
    pub fn by_name(&self, name: &str) -> Option<&OcrModel> {
        self.models.iter().find(|model| model.name == name)
    }

    pub fn for_engine(&self, engine: &str, required: &[&str]) -> EngineMatch<'_> {
        let mut incomplete = Vec::new();
        for model in &self.models {
            if model.engine != engine {
                continue;
            }
            if model.has_files(required) {
                return EngineMatch { chosen: Some(model), incomplete };
            }
            incomplete.push(model);
        }
        EngineMatch { chosen: None, incomplete }
    }
}

pub fn discover_ocr_models(roots: &[PathBuf]) -> OcrModelDiscovery {
    discover_ocr_models_within(roots, |_| true)
}

pub fn discover_ocr_models_within(roots: &[PathBuf], mut allowed: impl FnMut(&Path) -> bool) -> OcrModelDiscovery {
    let mut scan = Discovery::default();
    for root in roots {
        if scan.stop {
            break;
        }
        if !allowed(root) {
            scan.report.outside += 1;
            continue;
        }
        if !root.is_dir() {
            scan.report.notes.push(DiscoveryNote::RootMissing(root.clone()));
            continue;
        }
        let mut pending = vec![(root.clone(), 0usize)];
        while let Some((folder, depth)) = pending.pop() {
            if scan.stop {
                break;
            }
            if depth > 0 && !allowed(&folder) {
                scan.report.outside += 1;
                continue;
            }
            if scan.folders == MAX_FOLDERS_VISITED {
                scan.ceiling(&folder, format!("{MAX_FOLDERS_VISITED} folders visited"), true);
                break;
            }
            scan.folders += 1;
            let identity = fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
            if !scan.seen.insert(identity) {
                continue;
            }
            let mut manifest = folder.join(MANIFEST_FILE);
            let mut metadata = fs::symlink_metadata(&manifest);
            if metadata.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
                manifest = folder.join("pdfox-ocr-model.txt");
                metadata = fs::symlink_metadata(&manifest);
            }
            match metadata {
                Ok(metadata) if metadata.file_type().is_symlink() => scan.link(manifest, &mut allowed),
                Ok(metadata) if metadata.is_file() => {
                    if !allowed(&manifest) {
                        scan.report.outside += 1;
                        continue;
                    }
                    if let Some(value) = scan.read_manifest(&folder, manifest, metadata) {
                        let model =
                            OcrModel { name: value.name.clone(), engine: value.engine.clone(), folder, root: root.clone(), manifest: Some(value) };
                        scan.register(model);
                    }
                }
                _ => {
                    let bare = folder.file_name().and_then(|n| n.to_str()).filter(|id| BARE_ENGINE_FOLDERS.contains(id));
                    if let Some(engine) = bare.filter(|_| depth == 1) {
                        let model = OcrModel { name: engine.into(), engine: engine.into(), folder, root: root.clone(), manifest: None };
                        scan.register(model);
                    } else if depth < MAX_ADDON_DEPTH {
                        pending.extend(scan.children(&folder, &mut allowed).into_iter().rev().map(|child| (child, depth + 1)));
                    }
                }
            }
        }
    }
    scan.report
}

#[derive(Default)]
struct Discovery {
    report: OcrModelDiscovery,
    seen: HashSet<PathBuf>,
    named: HashMap<String, usize>,
    folders: usize,
    entries: usize,
    stop: bool,
}

impl Discovery {
    fn ceiling(&mut self, where_: &Path, limit: String, stop: bool) {
        self.report.notes.push(DiscoveryNote::Ceiling { at: where_.to_path_buf(), limit });
        self.stop |= stop;
    }

    fn link(&mut self, path: PathBuf, allowed: &mut impl FnMut(&Path) -> bool) {
        if allowed(&path) {
            self.report.notes.push(DiscoveryNote::Link(path));
        } else {
            self.report.outside += 1;
        }
    }

    fn children(&mut self, path: &Path, allowed: &mut impl FnMut(&Path) -> bool) -> Vec<PathBuf> {
        let contents = match fs::read_dir(path) {
            Ok(rd) => rd,
            Err(e) => {
                self.report.notes.push(DiscoveryNote::Unreadable { path: path.to_path_buf(), reason: e.to_string() });
                return Vec::new();
            }
        };
        let mut children = Vec::new();
        for (local, entry) in contents.enumerate() {
            if self.entries == MAX_ENTRIES_READ {
                self.ceiling(path, format!("{MAX_ENTRIES_READ} folder entries read"), true);
                break;
            }
            if local == MAX_ENTRIES_PER_FOLDER {
                self.ceiling(path, format!("{MAX_ENTRIES_PER_FOLDER} entries in one folder"), false);
                break;
            }
            self.entries += 1;
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                self.link(entry.path(), allowed);
            } else if kind.is_dir() {
                children.push(entry.path());
            }
        }
        children.sort_unstable();
        children
    }

    fn register(&mut self, model: OcrModel) {
        if let Some(&same) = self.named.get(&model.name) {
            self.report.notes.push(DiscoveryNote::Shadowed {
                name: model.name,
                kept: self.report.models[same].folder.clone(),
                ignored: model.folder,
            });
        } else if self.report.models.len() == MAX_MODELS {
            self.ceiling(&model.folder, format!("{MAX_MODELS} models found"), true);
        } else {
            self.named.insert(model.name.clone(), self.report.models.len());
            self.report.models.push(model);
        }
    }

    fn read_manifest(&mut self, folder: &Path, path: PathBuf, metadata: Metadata) -> Option<OcrModelManifest> {
        let checked = CheckedFile { path, seen: metadata };
        let mut bytes = Vec::new();
        match checked.open().and_then(|file| file.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| io_error(&checked.path, e)))
        {
            Ok(_) => {}
            Err(VerifyError::Changed { path }) => {
                self.report.notes.push(DiscoveryNote::Link(path));
                return None;
            }
            Err(VerifyError::Unreadable { path, reason }) => {
                self.report.notes.push(DiscoveryNote::Unreadable { path, reason });
                return None;
            }
            Err(_) => return None,
        }
        match parse_manifest_bytes(&bytes) {
            Ok(value) => {
                if !value.unknown_keys.is_empty() {
                    self.report.notes.push(DiscoveryNote::UnknownKeys { folder: folder.to_path_buf(), keys: value.unknown_keys.clone() });
                }
                Some(value)
            }
            Err(error) => {
                self.report.notes.push(DiscoveryNote::BadManifest { path: checked.path, error });
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn addon(dir: &Path, manifest: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
    }

    fn names(found: &OcrModelDiscovery) -> Vec<&str> {
        found.models.iter().map(|m| m.name.as_str()).collect()
    }

    #[test]
    fn discovers_legacy_manifests_and_prefers_the_new_name_when_both_exist() {
        let root = scratch();
        let folder = root.path().join("example");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("pdfox-ocr-model.txt"), "name = legacy\nengine = ocrs\n").unwrap();
        let roots = [root.path().to_path_buf()];
        assert_eq!(names(&discover_ocr_models(&roots)), ["legacy"]);

        addon(&folder, "name = current\nengine = ocrs\n");
        assert_eq!(names(&discover_ocr_models(&roots)), ["current"]);
    }

    #[test]
    fn bare_engine_folders_and_manifest_addons_are_found_in_root_order() {
        let (a, b) = (scratch(), scratch());
        let (a, b) = (a.path().to_path_buf(), b.path().to_path_buf());
        std::fs::create_dir_all(a.join("ocrs")).unwrap();
        std::fs::create_dir_all(a.join("notes")).unwrap();
        addon(&a.join("vendor").join("ja"), "name = tess-ja\nengine = tesseract\n");
        addon(&b.join("x"), "name = big\nengine = ocrs\nlicence = MIT\n");
        let found = discover_ocr_models(&[a.clone(), b]);
        assert_eq!(names(&found), ["ocrs", "tess-ja", "big"]);
        assert!(found.models[0].manifest.is_none());
        assert_eq!(found.models[1].root, a);
        assert_eq!(found.models[2].licence(), Some("MIT"));
        assert!(found.notes.is_empty(), "{:?}", found.notes);
    }

    #[test]
    fn a_bare_engine_name_counts_only_directly_under_a_root() {
        let r = scratch();
        std::fs::create_dir_all(r.path().join("group").join("ocrs")).unwrap();
        assert!(discover_ocr_models(&[r.path().to_path_buf()]).models.is_empty());
    }

    #[test]
    fn a_manifest_wins_over_a_bare_engine_folder_name() {
        let r = scratch();
        let r = r.path().to_path_buf();
        addon(
            &r.join("ocrs"),
            "name = custom
engine = ocrs
",
        );
        let found = discover_ocr_models(std::slice::from_ref(&r));
        assert_eq!(names(&found), ["custom"]);
        assert!(found.models[0].manifest.is_some());
        assert_eq!(found.models[0].file_path("a/b"), r.join("ocrs").join("a").join("b"));
    }

    #[test]
    fn a_root_that_is_itself_an_addon_is_one_model() {
        let r = scratch();
        let r = r.path().to_path_buf();
        addon(&r, "name = solo\nengine = tesseract\n");
        addon(&r.join("inner"), "name = inner\nengine = ocrs\n");
        let found = discover_ocr_models(std::slice::from_ref(&r));
        assert_eq!(names(&found), ["solo"]);
        assert_eq!(found.models[0].folder, r);
    }

    #[test]
    fn the_first_name_wins_and_the_shadow_is_reported() {
        let (a, b) = (scratch(), scratch());
        let (a, b) = (a.path().to_path_buf(), b.path().to_path_buf());
        std::fs::create_dir_all(a.join("ocrs")).unwrap();
        addon(&b.join("mine"), "name = ocrs\nengine = ocrs\n");
        let found = discover_ocr_models(&[a.clone(), b.clone()]);
        assert_eq!(found.models.len(), 1);
        assert_eq!(found.models[0].folder, a.join("ocrs"));
        assert_eq!(found.notes, [DiscoveryNote::Shadowed { name: "ocrs".into(), kept: a.join("ocrs"), ignored: b.join("mine") }]);
    }

    #[test]
    fn a_bad_manifest_skips_only_its_folder_and_names_it() {
        let r = scratch();
        let r = r.path().to_path_buf();
        addon(&r.join("broken"), "name = x\n");
        addon(&r.join("good"), "name = g\nengine = ocrs\nfuture = 1\n");
        let missing = r.join("nope");
        let found = discover_ocr_models(&[r.clone(), missing.clone()]);
        assert_eq!(names(&found), ["g"]);
        let text: Vec<String> = found.notes.iter().map(ToString::to_string).collect();
        assert!(text[0].contains("broken") && text[0].contains("no `engine` line"), "{text:?}");
        assert!(text[1].contains("future"), "{text:?}");
        assert_eq!(found.notes[2], DiscoveryNote::RootMissing(missing));
    }

    #[test]
    fn depth_is_bounded() {
        let r = scratch();
        let r = r.path().to_path_buf();
        addon(&r.join("a").join("b").join("c"), "name = ok\nengine = ocrs\n");
        addon(&r.join("a").join("b").join("c2").join("d"), "name = deep\nengine = ocrs\n");
        assert_eq!(names(&discover_ocr_models(&[r])), ["ok"]);
    }

    #[test]
    fn a_root_listed_twice_is_walked_once() {
        let r = scratch();
        let r = r.path().to_path_buf();
        addon(&r.join("m"), "name = m\nengine = ocrs\n");
        let found = discover_ocr_models(&[r.clone(), r.join(".").join("")]);
        assert_eq!(found.models.len(), 1);
        assert!(found.notes.is_empty(), "{:?}", found.notes);
    }

    #[test]
    fn the_model_ceiling_stops_the_walk_and_says_so() {
        let r = scratch();
        let r = r.path().to_path_buf();
        for i in 0..=MAX_MODELS {
            addon(&r.join(format!("m{i:04}")), &format!("name = m{i}\nengine = ocrs\n"));
        }
        let found = discover_ocr_models(&[r]);
        assert_eq!(found.models.len(), MAX_MODELS);
        assert!(matches!(found.notes.last(), Some(DiscoveryNote::Ceiling { .. })), "{:?}", found.notes.last());
    }

    #[test]
    fn for_engine_skips_and_reports_incomplete_folders() {
        let (a, b) = (scratch(), scratch());
        let (a, b) = (a.path().to_path_buf(), b.path().to_path_buf());
        std::fs::create_dir_all(a.join("ocrs")).unwrap();
        addon(&b.join("full"), "name = full\nengine = ocrs\n");
        std::fs::write(b.join("full").join("det.onnx"), b"x").unwrap();
        let found = discover_ocr_models(&[a.clone(), b]);
        let m = found.for_engine("ocrs", &["det.onnx"]);
        assert_eq!(m.chosen.map(|m| m.name.as_str()), Some("full"));
        assert_eq!(m.incomplete.len(), 1);
        assert_eq!(m.incomplete[0].folder, a.join("ocrs"));
        assert!(found.for_engine("tesseract", &[]).chosen.is_none());
    }

    #[test]
    fn verify_checks_every_listed_file() {
        let r = scratch();
        let dir = r.path().join("m");
        // SHA-256("abc").
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        addon(&dir, &format!("name = m\nengine = ocrs\nsha256 = sub/f.bin {abc}\n"));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("f.bin"), b"abc").unwrap();
        let found = discover_ocr_models(&[r.path().to_path_buf()]);
        assert_eq!(found.models[0].verify().unwrap(), 1);

        std::fs::write(dir.join("sub").join("f.bin"), b"abd").unwrap();
        let err = found.models[0].verify().unwrap_err().to_string();
        assert!(err.contains("the manifest says") && err.contains(abc) && err.contains("f.bin"), "{err}");

        std::fs::remove_file(dir.join("sub").join("f.bin")).unwrap();
        assert!(matches!(found.models[0].verify(), Err(VerifyError::Unreadable { .. })));
    }

    #[test]
    fn read_file_returns_only_bytes_that_match_their_listed_digest() {
        let r = scratch();
        let dir = r.path().join("m");
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        addon(&dir, &format!("name = m\nengine = ocrs\nsha256 = f.bin {abc}\n"));
        std::fs::write(dir.join("f.bin"), b"abc").unwrap();
        std::fs::write(dir.join("unlisted.bin"), b"anything").unwrap();
        let found = discover_ocr_models(&[r.path().to_path_buf()]);
        let m = &found.models[0];
        assert_eq!(m.read_file("f.bin", 1024).unwrap(), b"abc");
        assert_eq!(m.read_file("unlisted.bin", 1024).unwrap(), b"anything", "a file with no digest is read as it is");
        assert!(matches!(m.read_file("unlisted.bin", 3), Err(VerifyError::TooLarge { .. })));

        std::fs::write(dir.join("f.bin"), b"abd").unwrap();
        assert!(matches!(m.read_file("f.bin", 1024), Err(VerifyError::Mismatch { .. })));
        std::fs::create_dir_all(dir.join("d")).unwrap();
        assert!(matches!(m.read_file("d", 1024), Err(VerifyError::NotAFile { .. })));
    }

    #[test]
    fn refused_roots_and_folders_are_counted_but_never_read_or_named() {
        let (r, away) = (scratch(), scratch());
        let (r, away) = (r.path().to_path_buf(), away.path().to_path_buf());
        addon(
            &r.join("in"),
            "name = in
engine = ocrs
",
        );
        addon(
            &r.join("out"),
            "name = broken
",
        );
        addon(
            &r.join("out2").join("deep"),
            "name = deep
engine = ocrs
",
        );
        addon(
            &away,
            "name = x
",
        );
        let found = discover_ocr_models_within(&[away.clone(), r.clone()], |p| p.starts_with(&r) && !p.ends_with("out") && !p.ends_with("out2"));
        assert_eq!(names(&found), ["in"]);
        assert!(found.notes.is_empty(), "{:?}", found.notes);
        assert_eq!(found.outside, 3);

        let unread = discover_ocr_models_within(std::slice::from_ref(&r), |p| p.starts_with(&r) && !p.ends_with(MANIFEST_FILE));
        assert!(unread.models.is_empty(), "{:?}", unread.models);
        assert!(unread.notes.is_empty(), "a refused manifest is not read or named: {:?}", unread.notes);
        assert!(unread.outside >= 3);
    }

    #[test]
    fn verify_refuses_folders_refused_paths_and_spent_budgets() {
        let r = scratch();
        let dir = r.path().join("m");
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        addon(
            &dir,
            &format!(
                "name = m
engine = ocrs
sha256 = f.bin {abc}
sha256 = sub {abc}
"
            ),
        );
        std::fs::write(dir.join("f.bin"), b"abc").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let found = discover_ocr_models(&[r.path().to_path_buf()]);
        let model = &found.models[0];
        assert!(matches!(model.verify(), Err(VerifyError::NotAFile { path }) if path.ends_with("sub")));
        assert!(!model.has_files(&["sub"]) && model.has_files(&["f.bin"]));
        let outside = model.verify_within(&mut VerifyBudget::default(), |p| !p.ends_with("f.bin"));
        assert!(matches!(outside, Err(VerifyError::Outside { .. })), "{outside:?}");
        let mut small = VerifyBudget::new(2);
        assert!(matches!(model.verify_within(&mut small, |_| true), Err(VerifyError::TooLarge { len: 3, .. })));
        let mut budget = VerifyBudget::new(5);
        let _ = model.verify_within(&mut budget, |_| true);
        assert!(budget.remaining() < 5, "the hashed bytes are charged");
    }

    /// Links are made where the system allows it (Unix; Windows with symbolic-link rights) and
    /// the test returns early elsewhere.
    #[test]
    fn links_below_a_root_are_skipped_and_never_verified_through() {
        let (r, away) = (scratch(), scratch());
        let (r, away) = (r.path().to_path_buf(), away.path().to_path_buf());
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        addon(
            &away.join("x"),
            "name = far
engine = ocrs
",
        );
        std::fs::write(away.join("f.bin"), b"abc").unwrap();
        addon(
            &r.join("near"),
            &format!(
                "name = near
engine = ocrs
sha256 = sub/f.bin {abc}
"
            ),
        );
        std::fs::create_dir_all(r.join("lm")).unwrap();
        if !link_dir(&away.join("x"), &r.join("linked"))
            || !link_dir(&away, &r.join("near").join("sub"))
            || !link_file(&away.join("x").join(MANIFEST_FILE), &r.join("lm").join(MANIFEST_FILE))
        {
            eprintln!("symbolic links are not allowed here; skipped");
            return;
        }
        let found = discover_ocr_models(std::slice::from_ref(&r));
        assert_eq!(names(&found), ["near"]);
        assert!(found.notes.iter().any(|n| matches!(n, DiscoveryNote::Link(p) if p.ends_with("linked"))), "{:?}", found.notes);
        assert!(found.notes.iter().any(|n| matches!(n, DiscoveryNote::Link(p) if p.ends_with(MANIFEST_FILE))), "{:?}", found.notes);
        let refused = discover_ocr_models_within(std::slice::from_ref(&r), |p| !p.ends_with("linked") && !p.ends_with(MANIFEST_FILE));
        assert!(!refused.notes.iter().any(|n| matches!(n, DiscoveryNote::Link(_))), "{:?}", refused.notes);
        assert!(refused.outside >= found.outside.saturating_add(2));
        assert!(matches!(found.models[0].verify(), Err(VerifyError::NotAFile { .. })));
    }

    /// A path that was a plain file when looked at and is a link to another file when opened is
    /// refused, both for a model file and for a manifest.
    #[test]
    fn a_file_swapped_for_a_link_after_the_look_is_refused_once_open() {
        let (r, away) = (scratch(), scratch());
        let (r, away) = (r.path().to_path_buf(), away.path().to_path_buf());
        let file = r.join("f.bin");
        std::fs::write(&file, b"abc").unwrap();
        std::fs::write(away.join("g.bin"), b"abc").unwrap();
        let seen = std::fs::symlink_metadata(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        if !link_file(&away.join("g.bin"), &file) {
            eprintln!("symbolic links are not allowed here; skipped");
            return;
        }
        let opened = open_unfollowed(&file).and_then(|f| f.metadata());
        assert!(opened.is_err() || !same_plain_file(&seen, &opened.unwrap()));

        let folder = r.join("m");
        addon(&folder, "name = m\nengine = ocrs\n");
        let manifest = folder.join(MANIFEST_FILE);
        let seen = std::fs::symlink_metadata(&manifest).unwrap();
        addon(&away.join("far"), "name = far\nengine = ocrs\n");
        std::fs::remove_file(&manifest).unwrap();
        assert!(link_file(&away.join("far").join(MANIFEST_FILE), &manifest));
        let mut scan = Discovery::default();
        assert!(scan.read_manifest(&folder, manifest, seen).is_none());
        assert!(scan.report.models.is_empty(), "{:?}", scan.report.models);
        assert!(!scan.report.notes.iter().any(|n| matches!(n, DiscoveryNote::BadManifest { .. })), "{:?}", scan.report.notes);
    }

    #[test]
    fn model_read_revalidates_caller_supplied_relative_names() {
        let root = scratch();
        let folder = root.path().join("model");
        fs::create_dir(&folder).unwrap();
        fs::write(root.path().join("outside.dat"), b"outside").unwrap();
        let model = OcrModel { name: "ocrs".into(), engine: "ocrs".into(), folder, root: root.path().into(), manifest: None };
        assert!(matches!(model.read_file("../outside.dat", 100), Err(VerifyError::NotAFile { .. })));
        assert!(!model.has_files(&["../outside.dat"]));
    }

    fn link_file(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        return std::os::windows::fs::symlink_file(target, link).is_ok();
        #[cfg(not(any(unix, windows)))]
        return false;
    }

    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        return std::os::windows::fs::symlink_dir(target, link).is_ok();
        #[cfg(not(any(unix, windows)))]
        return false;
    }
}
