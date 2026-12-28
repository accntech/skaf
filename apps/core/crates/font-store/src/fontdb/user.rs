//! Validate and register user-supplied fonts and keep their stored files in sync.
//!
//! The registry records only new family/style pairs. Registered faces share the bytes decoded
//! from an input file and can remain alive after removal while a document still uses them.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use skrifa::MetadataProvider;
use skrifa::raw::FileRef;

use super::{FontBytes, FontDb, FontFace, enumerate_faces};

mod web;
#[cfg(test)]
use web::{BAD_COLLECTION, TOO_MANY_POINTS};

const MIB: usize = 1 << 20;
/// Maximum input file size before decompressing web fonts.
pub const MAX_FONT_FILE_BYTES: usize = 50 * MIB;
const MAX_DECODED_BYTES: usize = 128 * MIB;
const MAX_FACES_PER_FILE: usize = 256;
const MAX_USER_FONTS: usize = 1_000;

/// Native SFNT files and WOFF envelopes accepted by the font importer.
/// The first four extensions are the native store's formats.
pub const FONT_FILE_EXTS: &[&str] = &[
    FontFormat::TrueType.extension(),
    FontFormat::OpenType.extension(),
    FontFormat::Collection.extension(),
    CFF_COLLECTION_EXTENSION,
    FontFormat::Woff.extension(),
    FontFormat::Woff2.extension(),
];

const CFF_COLLECTION_EXTENSION: &str = "otc";

pub fn is_font_file_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, suffix)| FontFormat::extension_index(suffix).is_some())
}

/// Recoverable errors when registering, decoding, or deleting a user font.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserFontError {
    /// No bytes were supplied.
    Empty,
    /// Input or decoded font size exceeded the corresponding limit.
    TooLarge { bytes: usize },
    /// The file has an unsupported signature.
    NotAFont,
    /// The web font parser rejected the compressed envelope.
    BadWebFont(String),
    /// OpenType parsing or face validation failed.
    Unusable(String),
    /// Registering this file would add no family and style pairs.
    AlreadyAvailable(Vec<String>),
    /// The registry has reached its user-font limit.
    TooMany,
    /// The requested family has no user-owned registration.
    NotUserFont(String),
    /// Some files remained registered after a file deletion failed.
    RemoveFailed {
        /// Registrations that were successfully removed.
        removed: Vec<UserFont>,
        warning: String,
    },
}

impl std::fmt::Display for UserFontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let plain = match self {
            Self::Empty => "the font file is empty",
            Self::NotAFont => "Choose a TrueType, OpenType, TTC, WOFF or WOFF2 font file",
            Self::RemoveFailed { warning, .. } => warning.as_str(),
            Self::TooLarge { bytes } => {
                let size = bytes.div_ceil(MIB);
                let input = MAX_FONT_FILE_BYTES / MIB;
                let unpacked = MAX_DECODED_BYTES / MIB;
                return write!(f, "the font is too large ({size} MB; file limit {input} MB, unpacked limit {unpacked} MB)");
            }
            Self::BadWebFont(error) => return write!(f, "the web font couldn't be read: {error}"),
            Self::Unusable(error) => return write!(f, "the font couldn't be read: {error}"),
            Self::AlreadyAvailable(known) => return write!(f, "already available: {}", known.join(", ")),
            Self::NotUserFont(family) => return write!(f, "{family:?} is outside your added font collection"),
            Self::TooMany => return write!(f, "Remove a font before adding another. Skaf allows {MAX_USER_FONTS} user fonts"),
        };
        f.write_str(plain)
    }
}

impl std::error::Error for UserFontError {}

/// The portion of a font file that was registered as user-owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserFont {
    /// A store-relative name, also used as the browser persistence key.
    pub file: String,
    /// Typographic family and style pairs contributed by this file, in face order.
    pub faces: Vec<(String, String)>,
    /// On-disk path, present when the desktop store committed the file.
    pub path: Option<PathBuf>,
    /// Stable identities used to remove only the registered faces.
    registered: Box<[u32]>,
}

#[derive(Clone, Copy)]
struct Uncased<'a>(&'a str);

impl PartialEq for Uncased<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for Uncased<'_> {}

impl Hash for Uncased<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.0.len());
        for byte in self.0.bytes() {
            state.write_u8(byte.to_ascii_lowercase());
        }
    }
}

impl UserFont {
    /// Unique typographic family names, in order of appearance in the file.
    pub fn families(&self) -> Vec<String> {
        let mut seen = HashSet::with_capacity(self.faces.len());
        self.faces.iter().filter(|(family, _)| seen.insert(Uncased(family))).map(|(family, _)| family.to_owned()).collect()
    }

    fn belongs_to(&self, family: &str, resolved: &HashSet<u32>) -> bool {
        self.registered.iter().any(|id| resolved.contains(id)) || self.faces.iter().any(|(name, _)| name.eq_ignore_ascii_case(family))
    }
}

/// Registration result from [`FontDb::install_font`].
#[derive(Clone, Debug, PartialEq)]
pub struct Installed<F = UserFont> {
    /// Font available to the current process.
    pub font: F,
    pub storage: Storage,
}

/// A memory-only installation is expected when no font directory is configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Storage {
    OnDisk,
    InMemory,
    WriteFailed(String),
}

impl<F> Installed<F> {
    pub fn warning(&self) -> Option<&str> {
        match &self.storage {
            Storage::WriteFailed(message) => Some(message),
            _ => None,
        }
    }

    fn map_font<T>(self, materialize: impl FnOnce(F) -> T) -> Installed<T> {
        Installed { font: materialize(self.font), storage: self.storage }
    }
}

#[derive(Default)]
pub(super) struct UserFonts {
    /// Registration order is retained for display and deterministic reload.
    fonts: Vec<Arc<UserFont>>,
    dir: Option<Arc<PathBuf>>,
    // The store can restore files that differ only in ASCII case from a
    // case-sensitive volume. Keep the folded spelling reserved until the
    // final matching registration is removed.
    reservations: HashMap<String, usize>,
}

impl UserFonts {
    fn has_filename(&self, name: &str) -> bool {
        self.reservations.contains_key(&name.to_ascii_lowercase())
    }

    fn publish(&mut self, font: UserFont) -> Arc<UserFont> {
        *self.reservations.entry(font.file.to_ascii_lowercase()).or_default() += 1;
        let shared = Arc::new(font);
        self.fonts.push(Arc::clone(&shared));
        shared
    }

    fn release(&mut self, name: &str) {
        if let std::collections::hash_map::Entry::Occupied(mut reservation) = self.reservations.entry(name.to_ascii_lowercase()) {
            if *reservation.get() <= 1 {
                reservation.remove();
            } else {
                *reservation.get_mut() -= 1;
            }
        }
    }
}

// Keep the extension, format signature and decoder choice in one table.
// The decoder still validates the file contents after recognizing its signature.
macro_rules! font_formats {
    ($( $(#[$doc:meta])* $kind:ident => $extension:literal, $web:literal, $signature:pat,)+) => {
        /// Recognized font file envelope.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontFormat { suffix: &'static str, container: Container }

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Container { Sfnt, Compressed }

        #[allow(non_upper_case_globals)]
        impl FontFormat {
            $($(#[$doc])* pub const $kind: Self = Self {
                suffix: $extension,
                container: if $web { Container::Compressed } else { Container::Sfnt },
            };)+
            const fn extension(self) -> &'static str { self.suffix }
            pub const fn is_web(self) -> bool { matches!(self.container, Container::Compressed) }
        }

        pub fn sniff(bytes: &[u8]) -> Option<FontFormat> {
            match bytes.first_chunk::<4>()? {
                $($signature => Some(FontFormat::$kind),)+
                _ => None,
            }
        }
    };
}
font_formats! {
    /// SFNT with TrueType or legacy Macintosh outlines.
    TrueType => "ttf", false, b"true" | b"typ1" | [0, 1, 0, 0],
    /// SFNT with the OpenType CFF signature.
    OpenType => "otf", false, b"OTTO",
    Collection => "ttc", false, b"ttcf",
    Woff => "woff", true, b"wOFF",
    Woff2 => "woff2", true, b"wOF2",
}

impl FontFormat {
    fn extension_index(suffix: &str) -> Option<usize> {
        FONT_FILE_EXTS.iter().position(|expected| suffix.eq_ignore_ascii_case(expected))
    }

    fn is_native_extension(suffix: &str) -> bool {
        if suffix.eq_ignore_ascii_case("otc") {
            return true;
        }
        [Self::TrueType, Self::OpenType, Self::Collection].into_iter().any(|format| suffix.eq_ignore_ascii_case(format.extension()))
    }
}

/// Inspect the file envelope and unwrap a web font into OpenType bytes.
/// Face and character-map validation happens when it is installed.
pub fn decode_font_file(bytes: &[u8]) -> Result<Vec<u8>, UserFontError> {
    decode(Cow::Borrowed(bytes))
}

fn decode(bytes: Cow<'_, [u8]>) -> Result<Vec<u8>, UserFontError> {
    if bytes.is_empty() {
        return Err(UserFontError::Empty);
    }
    let len = bytes.len();
    if len > MAX_FONT_FILE_BYTES {
        return Err(UserFontError::TooLarge { bytes: len });
    }
    let format = sniff(&bytes).ok_or(UserFontError::NotAFont)?;
    if format.is_web() { web::decode(&bytes, format) } else { Ok(bytes.into_owned()) }
}

fn stored_name(input: &str, sfnt: &[u8]) -> String {
    let filename = input.rsplit(['/', '\\']).next().unwrap_or_default();
    let bare = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
    let scrubbed: String = bare
        .chars()
        .take(64)
        .map(|ch| match ch {
            ' ' | '-' | '_' => ch,
            alphanumeric if alphanumeric.is_alphanumeric() => alphanumeric,
            _ => '_',
        })
        .collect();
    let label = scrubbed.trim();
    let format = match sniff(sfnt) {
        Some(kind @ (FontFormat::Collection | FontFormat::OpenType)) => kind,
        _ => FontFormat::TrueType,
    };
    let prefix = if label.is_empty() || label.starts_with('-') { "font" } else { "" };
    [prefix, label, ".", format.extension()].concat()
}

/// Owned once, then shared between every added face and the persistence step.
struct PreparedFont {
    bytes: Arc<Vec<u8>>,
    faces: Vec<Arc<FontFace>>,
    name: String,
}

impl PreparedFont {
    fn from_bytes(name: &str, bytes: Vec<u8>) -> Result<Self, UserFontError> {
        FileRef::new(&bytes).map_err(|_| UserFontError::Unusable("Invalid OpenType font data".into()))?;
        let found = enumerate_faces(&bytes, MAX_FACES_PER_FILE + 1);
        if found.is_empty() {
            return Err(UserFontError::Unusable("The font contains no named family".into()));
        }
        if found.len() > MAX_FACES_PER_FILE {
            return Err(UserFontError::Unusable(format!("This file contains more than {MAX_FACES_PER_FILE} font faces")));
        }

        let filename = stored_name(name, &bytes);
        let bytes = Arc::new(bytes);
        let mut faces = Vec::with_capacity(found.len());
        for mut record in found {
            let label = format!("{} {}", record.family, record.style);
            // User imports register the selected family without localized aliases.
            record.local.clear();
            let face = record.open(FontBytes::Owned(Arc::clone(&bytes))).ok_or_else(|| UserFontError::Unusable(format!("{label} doesn't parse")))?;
            if !face.skrifa().is_some_and(|font| font.charmap().mappings().next().is_some()) {
                return Err(UserFontError::Unusable(format!("No character mapping in {label}")));
            }
            faces.push(Arc::new(face));
        }
        Ok(Self { bytes, faces, name: filename })
    }
}

fn identity(face: &FontFace) -> (Uncased<'_>, Uncased<'_>) {
    (Uncased(&face.family), Uncased(&face.style))
}

enum FontSource<'a> {
    Install(&'a str),
    Restore { name: String, path: PathBuf },
}

fn log_persistence_warning(warning: std::fmt::Arguments<'_>) {
    log::warn!("{warning}");
}

impl FontDb {
    fn read_user(&self) -> std::sync::RwLockReadGuard<'_, UserFonts> {
        self.user.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_user(&self) -> std::sync::RwLockWriteGuard<'_, UserFonts> {
        self.user.write().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The added fonts in registration order.
    pub fn user_fonts(&self) -> Vec<UserFont> {
        // Keep the read lock only while taking references. A font can have
        // hundreds of named instances that need separate owned strings.
        let requested = self.read_user().fonts.clone();
        requested.into_iter().map(Arc::unwrap_or_clone).collect()
    }

    /// The directory that stores added fonts, if configured.
    pub fn user_font_dir(&self) -> Option<PathBuf> {
        let directory = self.read_user().dir.clone()?;
        Some(Arc::unwrap_or_clone(directory))
    }

    /// Validate all faces and add the family/style pairs that are new to the
    /// database. When a store is configured, write the unwrapped file there.
    pub fn install_font(&self, name: &str, bytes: &[u8]) -> Result<Installed, UserFontError> {
        self.register_file(name, Cow::Borrowed(bytes), FontSource::Install(name), log_persistence_warning)
            .map(|registration| registration.map_font(Arc::unwrap_or_clone))
    }

    /// Register embedded faces for this process without recording them as user-installed fonts.
    pub fn add_document_fonts(&self, files: Vec<(Vec<u8>, String)>) -> usize {
        let decoded = files.into_iter().flat_map(|(data, name)| super::catalog::decode_faces(data, Some(&name)));
        self.publish_faces(decoded.collect(), true)
    }

    /// Remove matching document faces and invalidate cached fallback selections.
    #[cfg(any(test, feature = "test-support"))]
    pub fn remove_document_fonts(&self, families: &[&str]) {
        let ids: HashSet<_> = self.read_faces().iter().filter(|face| families.iter().any(|name| face.named(name))).map(|face| face.id()).collect();
        if !ids.is_empty() {
            let (revision, retired) = self.retire_faces(&ids);
            self.forget_drawings(&ids);
            self.expire_fallbacks(revision);
            drop(retired);
        }
    }

    fn register_file(
        &self,
        name: &str,
        bytes: Cow<'_, [u8]>,
        source: FontSource<'_>,
        report: impl FnOnce(std::fmt::Arguments<'_>),
    ) -> Result<Installed<Arc<UserFont>>, UserFontError> {
        let sfnt = decode(bytes)?;
        if self.read_user().fonts.len() >= MAX_USER_FONTS {
            return Err(UserFontError::TooMany);
        }
        let prepared = PreparedFont::from_bytes(name, sfnt)?;
        let mut ledger = self.write_user();
        // Preparation does not hold the lock. Other installs may have filled the store.
        if ledger.fonts.len() >= MAX_USER_FONTS {
            return Err(UserFontError::TooMany);
        }

        let mut record = UserFont { file: prepared.name, faces: Vec::new(), path: None, registered: Box::default() };
        let revision = {
            let mut loaded = self.faces.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            // This set indexes only incoming faces, so installs do not copy the system font catalog.
            let mut pending = prepared.faces.iter().map(|face| identity(face)).collect::<HashSet<_>>();
            for face in loaded.iter() {
                pending.remove(&identity(face));
                if pending.is_empty() {
                    break;
                }
            }
            let additions: Vec<_> = prepared.faces.iter().filter(|face| pending.remove(&identity(face))).collect();
            if additions.is_empty() {
                None
            } else {
                record.faces = additions.iter().map(|face| (face.family.clone(), face.style.clone())).collect();
                record.registered = additions.iter().map(|face| face.id).collect();
                loaded.extend(additions.into_iter().map(Arc::clone));
                Some(self.mark_registry_change())
            }
        };

        let Some(revision) = revision else {
            let mut families: Vec<_> = prepared.faces.iter().map(|face| face.family.clone()).collect();
            families.dedup();
            return Err(UserFontError::AlreadyAvailable(families));
        };
        self.expire_fallbacks(revision);

        // A removal holds the same ledger lock. It cannot race ahead of the file commit.
        let persistence_error = match source {
            FontSource::Restore { name, path } => {
                record.file = name;
                record.path = Some(path);
                None
            }
            FontSource::Install(original) => {
                let reserved = |name: &str| ledger.has_filename(name);
                record.file = unique_name(&record.file, reserved);
                ledger.dir.as_deref().and_then(|dir| match write_unique_avoiding(dir, &record.file, &prepared.bytes, reserved) {
                    Ok(path) => {
                        if let Some(filename) = path.file_name() {
                            record.file = filename.to_string_lossy().into_owned();
                        }
                        record.path = Some(path);
                        None
                    }
                    Err(error) => Some((original, dir.to_owned(), error)),
                })
            }
        };
        let shared = ledger.publish(record);
        drop(ledger);
        let warning = persistence_error.map(|(original, directory, error)| {
            // Log the supplied name escaped, after publishing the transaction.
            report(format_args!("couldn't store the font {original:?} in {:?}: {error}", directory));
            format!("added for this session only: couldn't store it in {}: {error}", directory.display())
        });
        let storage = match warning {
            Some(error) => Storage::WriteFailed(error),
            None if shared.path.is_some() => Storage::OnDisk,
            None => Storage::InMemory,
        };
        Ok(Installed { font: shared, storage })
    }

    /// Delete added files and their faces. A deletion failure leaves that file
    /// registered, and returns whichever other removals had already succeeded.
    pub fn remove_user_font(&self, family: &str) -> Result<Vec<UserFont>, UserFontError> {
        let delete: fn(&Path) -> std::io::Result<()> = |path| std::fs::remove_file(path);
        self.remove_user_font_with(family, delete)
    }

    fn remove_user_font_with(&self, family: &str, mut remove_file: impl FnMut(&Path) -> std::io::Result<()>) -> Result<Vec<UserFont>, UserFontError> {
        let mut ledger = self.write_user();
        let named: HashSet<_> = self.read_faces().iter().filter(|face| face.named(family)).map(|face| face.id).collect();
        let mut failures = Vec::new();
        let removed: Vec<_> = ledger
            .fonts
            .extract_if(.., |font| {
                let selected = font.belongs_to(family, &named);
                if !selected {
                    return false;
                }
                if let Some(path) = &font.path
                    && let Err(error) = remove_file(path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    failures.push(format!("{:?}: {error}", font.file));
                    return false;
                }
                true
            })
            .collect();

        if removed.is_empty() && failures.is_empty() {
            return Err(UserFontError::NotUserFont(family.to_owned()));
        }
        if !removed.is_empty() {
            for font in &removed {
                ledger.release(&font.file);
            }
            let ids: HashSet<_> = removed.iter().flat_map(|font| font.registered.iter().copied()).collect();
            let (revision, retired) = self.retire_faces(&ids);
            drop(ledger);
            self.forget_drawings(&ids);
            self.expire_fallbacks(revision);
            drop(retired);
        } else {
            drop(ledger);
        }
        // Concurrent readers may still own registration handles. Only copy
        // their names after releasing the ledger's exclusive lock.
        let removed = removed.into_iter().map(Arc::unwrap_or_clone).collect();
        if failures.is_empty() {
            Ok(removed)
        } else {
            Err(UserFontError::RemoveFailed { removed, warning: format!("couldn't delete {}", failures.join("; ")) })
        }
    }

    /// Configure the font store, then load its saved files in filename order.
    /// Failed files are returned with their error messages.
    pub fn load_user_fonts(&self, dir: &Path) -> (Vec<UserFont>, Vec<(String, String)>) {
        self.write_user().dir = Some(Arc::new(dir.to_owned()));
        let mut loaded = Vec::new();
        let mut skipped = Vec::new();
        let Ok(children) = std::fs::read_dir(dir) else { return (loaded, skipped) };
        let mut paths: Vec<_> = children
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(FontFormat::is_native_extension) && path.is_file())
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let result = read_stored(&path).and_then(|bytes| {
                self.register_file(&name, Cow::Owned(bytes), FontSource::Restore { name: name.clone(), path: path.clone() }, log_persistence_warning)
            });
            match result {
                Ok(installed) => loaded.push(Arc::unwrap_or_clone(installed.font)),
                Err(error) => {
                    log::warn!("skipped the user font {path:?}: {error}");
                    skipped.push((name, error.to_string()));
                }
            }
        }
        (loaded, skipped)
    }
}

fn read_stored(path: &Path) -> Result<Vec<u8>, UserFontError> {
    use std::io::Read;

    let io_error = |error: std::io::Error| UserFontError::Unusable(error.to_string());
    let over_limit = |bytes: u64| UserFontError::TooLarge { bytes: usize::try_from(bytes).unwrap_or(usize::MAX) };
    let limit = MAX_FONT_FILE_BYTES as u64;
    let metadata = std::fs::metadata(path).map_err(io_error)?;
    if !metadata.is_file() {
        return Err(UserFontError::Unusable("not a regular file".into()));
    }
    if metadata.len() > limit {
        return Err(over_limit(metadata.len()));
    }
    let input = std::fs::File::open(path).map_err(io_error)?;
    let current = input.metadata().map_err(io_error)?;
    if !current.is_file() {
        return Err(UserFontError::Unusable("not a regular file".into()));
    }
    if current.len() > limit {
        return Err(over_limit(current.len()));
    }
    let mut result = Vec::new();
    input.take(limit + 1).read_to_end(&mut result).map_err(io_error)?;
    if result.len() > MAX_FONT_FILE_BYTES {
        return Err(over_limit(result.len() as u64));
    }
    Ok(result)
}

/// The preferred name followed by the storage suffixes.
fn candidate_names(name: &str) -> impl Iterator<Item = String> + '_ {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    std::iter::once(name.to_owned())
        .chain((2..10_000).map(move |index| format!("{stem}-{index}.{extension}")))
        .chain(std::iter::once_with(move || format!("{stem}-x.{extension}")))
}

fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    candidate_names(name).find(|candidate| !taken(candidate)).unwrap_or_else(|| {
        let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
        format!("{stem}-x.{extension}")
    })
}

/// Stage beside the destination so publication never crosses a filesystem.
/// Close the handle before linking or moving the complete file on Windows.
fn stage_font(dir: &Path, bytes: &[u8]) -> std::io::Result<tempfile::TempPath> {
    use std::io::Write;
    let mut stage = tempfile::Builder::new().prefix(".skaf-font-").suffix(".part").tempfile_in(dir)?;
    stage.write_all(bytes)?;
    Ok(stage.into_temp_path())
}

#[cfg(test)]
fn write_unique(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    write_unique_avoiding(dir, name, bytes, |_| false)
}

fn write_unique_avoiding(dir: &Path, name: &str, bytes: &[u8], reserved: impl Fn(&str) -> bool) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind};

    std::fs::create_dir_all(dir)?;
    let obsolete = dir.join(format!(".{name}.part"));
    match std::fs::remove_file(obsolete) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let stage = stage_font(dir, bytes)?;
    for candidate in candidate_names(name).filter(|candidate| !reserved(candidate)) {
        let destination = dir.join(candidate);
        // In one step, publish a completed file only if the destination is still vacant.
        match std::fs::hard_link(&stage, &destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) if error.kind() == ErrorKind::Unsupported => {
                // Filesystems without links reserve the destination before replacing it.
                let slot = match std::fs::OpenOptions::new().write(true).create_new(true).open(&destination) {
                    Ok(file) => file,
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                };
                drop(slot);
                match std::fs::rename(&stage, &destination) {
                    Ok(()) => return Ok(destination),
                    Err(error) => {
                        let _ = std::fs::remove_file(destination);
                        return Err(error);
                    }
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(Error::new(ErrorKind::AlreadyExists, "all font filenames are taken"))
}

#[cfg(test)]
pub(crate) mod tests;
