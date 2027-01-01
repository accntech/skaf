//! File identity and persistence for a single Word document tab.
use anyhow::{Context, Result, ensure};
use skaf_docs_engine::{doc::Document, io};
#[cfg(test)]
use std::io::Cursor;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

enum ImportMode {
    Open,
    EditableCopy,
    Pdf,
}

#[derive(Debug)]
struct PasswordRequired;

impl std::fmt::Display for PasswordRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Encrypted documents require an opening password.")
    }
}

impl std::error::Error for PasswordRequired {}

const NEW_FILENAME: &str = "Choose a new filename. The destination could not be created.";

#[derive(Debug)]
pub struct SaveAsRequired;

impl std::fmt::Display for SaveAsRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This file requires Save As to preserve its original contents.")
    }
}

impl std::error::Error for SaveAsRequired {}

#[derive(Debug)]
pub struct InvalidSaveExtension(&'static str);

impl std::fmt::Display for InvalidSaveExtension {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidSaveExtension {}

#[derive(Default)]
pub struct Storage {
    origin: DocumentOrigin,
    opening_password: OpeningPassword,
    original: Vec<u8>,
    access: SaveAccess,
    protected: bool,
    needs_word_connection: bool,
}

#[derive(Default)]
enum DocumentOrigin {
    #[default]
    Untitled,
    File(SavedFile),
    Repaired {
        source: PathBuf,
        copy: Option<SavedFile>,
    },
}

struct SavedFile {
    path: PathBuf,
    stamp: Option<io::FileStamp>,
}

impl DocumentOrigin {
    fn saved_file(&self) -> Option<&SavedFile> {
        match self {
            Self::Untitled => None,
            Self::File(file) => Some(file),
            Self::Repaired { copy, .. } => copy.as_ref(),
        }
    }

    fn repair_source(&self) -> Option<&Path> {
        match self {
            Self::Repaired { source, .. } => Some(source),
            Self::Untitled | Self::File(_) => None,
        }
    }

    fn bind(&mut self, path: &Path) {
        let file = SavedFile {
            path: path.to_owned(),
            stamp: io::file_stamp(path),
        };
        match self {
            Self::Repaired { copy, .. } => *copy = Some(file),
            Self::Untitled | Self::File(_) => *self = Self::File(file),
        }
    }
}

#[derive(Default)]
enum SaveAccess {
    #[default]
    SaveAs,
    Overwrite,
    CopyOnly(PreviewSource),
}

enum PreviewSource {
    Unavailable,
    ReadOnly(Box<Document>),
    Detachable(Box<Document>),
}

impl PreviewSource {
    fn original(&self) -> Option<&Document> {
        match self {
            Self::Unavailable => None,
            Self::ReadOnly(original) | Self::Detachable(original) => Some(original),
        }
    }
}

#[derive(Default)]
struct OpeningPassword {
    saved: Option<io::Password>,
    update: PasswordUpdate,
}

#[derive(Default)]
enum PasswordUpdate {
    #[default]
    Keep,
    Set(io::Password),
    Remove,
}

impl OpeningPassword {
    fn effective(&self) -> Option<&io::Password> {
        match &self.update {
            PasswordUpdate::Keep => self.saved.as_ref(),
            PasswordUpdate::Set(password) => Some(password),
            PasswordUpdate::Remove => None,
        }
    }

    fn published(&mut self) {
        match std::mem::take(&mut self.update) {
            PasswordUpdate::Keep => {}
            PasswordUpdate::Set(password) => self.saved = Some(password),
            PasswordUpdate::Remove => self.saved = None,
        }
    }
}

pub enum WordOpen {
    Original(Box<(Storage, Document)>),
    Repair(WordRepair),
    PasswordRequired,
}

/// A detached copy of an editable tab, ready to serialize off the UI thread.
pub struct WordRecovery {
    document: Document,
    password: Option<io::Password>,
}

impl WordRecovery {
    pub fn into_bytes(self) -> Result<Vec<u8>> {
        let doc = crate::charts::for_write(crate::replies::for_write(&self.document)?)?;
        let doc = crate::watermark::prepare(doc)?;
        let bytes = io::save_bytes("Recovered.docx", &doc).map_err(anyhow::Error::msg)?;
        let bytes = crate::watermark::for_word(&doc, bytes)?;
        if let Some(password) = self.password {
            return Ok(docx::encrypt(&Zeroizing::new(bytes), password.as_str())?);
        }
        Ok(bytes)
    }
}

#[derive(Clone)]
pub struct WordRepair {
    source: PathBuf,
    document: Arc<Document>,
    removed: usize,
}

impl WordRepair {
    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn removed(&self) -> usize {
        self.removed
    }

    pub fn into_copy(self) -> (Storage, Document) {
        let doc = Arc::unwrap_or_clone(self.document);
        let storage = Storage {
            origin: DocumentOrigin::Repaired {
                source: self.source,
                copy: None,
            },
            needs_word_connection: crate::mail::needs_word_connection(&doc),
            ..Storage::default()
        };
        (storage, doc)
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn package(ext: &str) -> bool {
    matches!(ext, "docx" | "docm" | "dotx" | "dotm")
}

fn name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .context("Choose a Unicode document filename.")
}

// A new chart is registered after the font table. When imported, the writer
// registers the same parts in the opposite order. Compare only this unordered
// list of unique, empty Override elements, retaining every other byte.
fn chart_content_types(s: &str) -> Option<String> {
    let xml = roxmltree::Document::parse(s).ok()?;
    let root = xml.root_element();
    let mut names = std::collections::HashSet::new();
    let mut entries = vec![];
    let mut ranges = vec![];
    let mut chart = false;
    for node in root.children().filter(|n| n.has_tag_name("Override")) {
        let name = node.attribute("PartName")?;
        if node.has_children() || !names.insert(name.to_ascii_lowercase()) {
            return None;
        }
        chart |= name.starts_with("/word/charts/")
            && node.attribute("ContentType")?
                == "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
        entries.push(&s[node.range()]);
        ranges.push(node.range());
    }
    if !chart {
        return None;
    }
    entries.sort_unstable();
    let mut out = String::with_capacity(s.len());
    let mut offset = 0;
    for (range, entry) in ranges.into_iter().zip(entries) {
        out.push_str(&s[offset..range.start]);
        out.push_str(entry);
        offset = range.end;
    }
    out.push_str(&s[offset..]);
    Some(out)
}

// Use the expanded bytes of each part. ZIP timestamps and compression settings
// can differ between two otherwise identical Office packages.
fn same_parts(old: &[u8], new: &[u8]) -> Result<bool> {
    let mut a = archive::open_zip(old, archive::OFFICE_MAX_ZIP_ENTRIES)?;
    let mut b = archive::open_zip(new, archive::OFFICE_MAX_ZIP_ENTRIES)?;
    if a.len() != b.len() {
        return Ok(false);
    }
    let mut budget = 256 * 1024 * 1024_u64;
    let mut names = std::collections::HashSet::new();
    for index in 0..a.len() {
        let mut left = a.by_index(index)?;
        let name = left.name()?.into_owned();
        if !names.insert(name.clone()) {
            return Ok(false);
        }
        let Ok(mut right) = b.by_name(&name) else {
            return Ok(false);
        };
        if left.size() > budget || left.size() != right.size() {
            return Ok(false);
        }
        budget -= left.size();
        if left.crc32() != right.crc32() {
            if name != "[Content_Types].xml" || left.size() > 4 * 1024 * 1024 {
                return Ok(false);
            }
            let (mut a, mut b) = (String::new(), String::new());
            left.take(4 * 1024 * 1024 + 1).read_to_string(&mut a)?;
            right.take(4 * 1024 * 1024 + 1).read_to_string(&mut b)?;
            if !chart_content_types(&a)
                .zip(chart_content_types(&b))
                .is_some_and(|(x, y)| x == y)
            {
                return Ok(false);
            }
            continue;
        }
        let (mut x, mut y) = ([0; 8192], [0; 8192]);
        loop {
            let count = left.read(&mut x)?;
            if count == 0 {
                break;
            }
            right.read_exact(&mut y[..count])?;
            if x[..count] != y[..count] {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

// When preservation of active, signed or Strict content has not been
// established, a byte-for-byte copy is the only supported package write.
fn sensitive_package(bytes: &[u8]) -> Result<(bool, bool, bool)> {
    let mut archive = archive::open_zip(bytes, archive::OFFICE_MAX_ZIP_ENTRIES)?;
    let mut sensitive = archive.file_names().any(|part| {
        let Ok(part) = part else { return true };
        let part = part.to_ascii_lowercase();
        part.starts_with("_xmlsignatures/")
            || part.ends_with("/documentsignatures.xml")
            || part.contains("vbaproject")
            || part.ends_with("/vbadata.xml")
            || part.starts_with("word/activex/")
    });
    let mut protected = false;
    let mut strict = false;
    for part in [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/_rels/document.xml.rels",
        "word/settings.xml",
    ] {
        let Ok(entry) = archive.by_name(part) else {
            continue;
        };
        if entry.size() > 4 * 1024 * 1024 {
            sensitive = true;
            protected |= part == "word/settings.xml";
            continue;
        }
        let mut raw = Vec::new();
        entry.take(4 * 1024 * 1024 + 1).read_to_end(&mut raw)?;
        let Ok(xml) = std::str::from_utf8(&raw) else {
            sensitive = true;
            protected |= part == "word/settings.xml";
            continue;
        };
        let xml = xml.to_ascii_lowercase();
        protected |=
            part == "word/settings.xml" && (xml.contains('\0') || xml.contains("writeprotection"));
        strict |= xml.contains("purl.oclc.org/ooxml");
        sensitive |= xml.contains('\0')
            || ["digital-signature", "vbaproject", "macroenabled"]
                .iter()
                .any(|marker| xml.contains(marker));
    }
    if let Ok(entry) = archive.by_name("word/document.xml") {
        // A Strict document can use a Transitional package relationship. The
        // document element declares its own namespace near the start of the part.
        let mut prefix = Vec::new();
        entry.take(64 * 1024).read_to_end(&mut prefix)?;
        let prefix = String::from_utf8_lossy(&prefix);
        strict |= prefix
            .split('<')
            .skip(1)
            .filter_map(|node| node.split_once('>').map(|(tag, _)| tag))
            .any(|tag| tag.contains("xmlns") && tag.contains("purl.oclc.org/ooxml"));
    }
    Ok((sensitive || strict, protected, strict))
}

fn sensitive_compound_file(bytes: &[u8]) -> Result<bool> {
    let file = compound::CompoundFile::open(bytes)?;
    Ok(file.walk().iter().any(|&id| {
        file.entry(id).is_some_and(|entry| {
            ["Macros", "VBA", "\u{5}DigitalSignature", "_VBA_PROJECT_CUR"]
                .iter()
                .any(|name| entry.name.eq_ignore_ascii_case(name))
        })
    }))
}

fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn new_file(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?
        .persist_noclobber(path)
        .context(NEW_FILENAME)?;
    Ok(())
}

pub struct SaveReplacement {
    path: PathBuf,
    stamp: io::FileStamp,
    bytes: Vec<u8>,
}

impl SaveReplacement {
    /// Capture the existing file before asking the user to replace it.
    pub fn prepare(path: &Path) -> Result<Option<Self>> {
        let Some(replacement) = Self::prepare_regular_file(path)? else {
            return Ok(None);
        };
        let ext = extension(path);
        let can_replace = match ext.as_str() {
            "docx" | "dotx" => {
                Storage::import(path, &ext, &replacement.bytes, ImportMode::Open, None)
                    .is_ok_and(|(storage, _)| !storage.read_only())
            }
            "pdf" => replacement.bytes.starts_with(b"%PDF-"),
            _ => false,
        };
        ensure!(can_replace, NEW_FILENAME);
        Ok(Some(replacement))
    }

    /// Capture a regular file for a confirmed replacement by an export.
    pub fn prepare_regular_file(path: &Path) -> Result<Option<Self>> {
        match path.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_file() && !meta.permissions().readonly(),
                NEW_FILENAME
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context(NEW_FILENAME),
        }
        let stamp = io::file_stamp(path).context(NEW_FILENAME)?;
        let bytes = io::read_document(path).map_err(anyhow::Error::msg)?;
        Ok(Some(Self {
            path: path.to_owned(),
            stamp,
            bytes,
        }))
    }

    /// Replace the selected file only if it still matches what the user approved.
    pub fn publish(self, path: &Path, bytes: &[u8]) -> Result<()> {
        self.publish_checked(path, bytes, || Ok(()))
    }

    /// Recheck an export immediately before replacing the selected file.
    pub fn publish_checked(
        self,
        path: &Path,
        bytes: &[u8],
        check: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        ensure!(self.path == path, "Choose the file again to replace it.");
        replace_file(path, bytes, || {
            ensure!(
                Some(self.stamp) == io::file_stamp(path)
                    && io::read_regular_file_within(path, self.bytes.len() as u64).as_deref()
                        == Some(self.bytes.as_slice()),
                "The destination changed on disk. Choose the file again to replace it."
            );
            check()
        })
    }
}

fn replace_file(path: &Path, bytes: &[u8], check: impl FnOnce() -> Result<()>) -> Result<()> {
    let file = stage(path, bytes)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && !meta.permissions().readonly(),
        "Choose Save As for a read-only file or link."
    );
    file.as_file().set_permissions(meta.permissions())?;
    check()?;
    file.persist(path)?;
    Ok(())
}

enum SaveDestination<'a> {
    New,
    Source(&'a Storage),
    ConfirmedReplacement(SaveReplacement),
}

impl SaveDestination<'_> {
    fn selected(expected: Option<SaveReplacement>) -> Self {
        expected.map_or(Self::New, Self::ConfirmedReplacement)
    }

    fn publish(self, path: &Path, bytes: &[u8]) -> Result<()> {
        match self {
            Self::New => new_file(path, bytes),
            Self::Source(storage) => replace_file(path, bytes, || storage.check_source(path)),
            Self::ConfirmedReplacement(expected) => expected.publish(path, bytes),
        }
    }
}

impl Storage {
    pub fn open(path: &Path, bytes: Vec<u8>) -> Result<(Self, Document)> {
        let (mut storage, doc) = Self::open_source(path, &bytes, None)?;
        storage.original = bytes;
        Ok((storage, doc))
    }

    pub fn open_for_editor(path: &Path, bytes: Vec<u8>) -> Result<WordOpen> {
        if docx::is_encrypted(&bytes) {
            return Ok(WordOpen::PasswordRequired);
        }
        match Self::open_source(path, &bytes, None) {
            Ok((mut storage, doc)) => {
                storage.original = bytes;
                Ok(WordOpen::Original(Box::new((storage, doc))))
            }
            Err(error) if error.is::<PasswordRequired>() => Ok(WordOpen::PasswordRequired),
            Err(error) => Self::prepare_repair(path, &bytes)
                .map(WordOpen::Repair)
                .ok_or(error),
        }
    }

    pub fn open_encrypted(
        path: &Path,
        bytes: Vec<u8>,
        password: io::Password,
    ) -> Result<(Self, Document)> {
        let (mut storage, doc) = if docx::is_encrypted(&bytes) {
            let plain = Zeroizing::new(docx::decrypt(&bytes, Some(password.as_str()))?);
            ensure!(plain.starts_with(b"PK\x03\x04"), "Invalid Word package.");
            Self::open_source(path, &plain, None)?
        } else {
            Self::open_source(path, &bytes, Some(&password))?
        };
        storage.original = bytes;
        storage.opening_password.saved = Some(password);
        if let SaveAccess::CopyOnly(source) = &mut storage.access {
            *source = match std::mem::replace(source, PreviewSource::Unavailable) {
                PreviewSource::Detachable(original) => PreviewSource::ReadOnly(original),
                original => original,
            };
        }
        Ok((storage, doc))
    }

    fn prepare_repair(path: &Path, bytes: &[u8]) -> Option<WordRepair> {
        if extension(path) != "docx"
            || !bytes.starts_with(b"PK\x03\x04")
            || sensitive_package(bytes).ok()? != (false, false, false)
        {
            return None;
        }
        let (mut doc, removed) = io::repair_docx_lines(bytes)?;
        if doc.settings.protection.is_some() || doc.settings.protect_formatting {
            return None;
        }
        crate::charts::load(&mut doc);
        crate::watermark::identify_imported(&mut doc, bytes);
        Some(WordRepair {
            source: path.into(),
            document: Arc::new(doc),
            removed,
        })
    }

    fn open_source(
        path: &Path,
        bytes: &[u8],
        password: Option<&io::Password>,
    ) -> Result<(Self, Document)> {
        let ext = extension(path);
        let (mut storage, doc) = Self::import(path, &ext, bytes, ImportMode::Open, password)?;
        let can_overwrite = ext == "docx"
            && !storage.read_only()
            && crate::charts::for_write(std::borrow::Cow::Borrowed(&doc))
                .and_then(|d| {
                    let raw = io::save_bytes(name(path)?, &d).map_err(anyhow::Error::msg)?;
                    // Earlier Skaf files stored picture watermarks as plain drawings.
                    // Allow lossless upgrades on the next edit to those files too.
                    if same_parts(bytes, &raw)? {
                        return Ok(true);
                    }
                    if !crate::watermark::has_picture(&d) {
                        return Ok(false);
                    }
                    let prepared = crate::watermark::prepare(std::borrow::Cow::Borrowed(&*d))?;
                    let raw = if matches!(prepared, std::borrow::Cow::Owned(_)) {
                        io::save_bytes(name(path)?, &prepared).map_err(anyhow::Error::msg)?
                    } else {
                        raw
                    };
                    same_parts(bytes, &crate::watermark::for_word(&prepared, raw)?)
                })
                .unwrap_or(false);
        if can_overwrite {
            storage.access = SaveAccess::Overwrite;
        }
        storage.origin.bind(path);
        Ok((storage, doc))
    }

    /// Use the editor's import and export rules without accessing the source path
    /// or re-serializing a DOCX to check whether it can be overwritten.
    pub fn convert_to_pdf(path: &Path, bytes: &[u8]) -> Result<Vec<u8>> {
        let (storage, doc) = Self::import(path, &extension(path), bytes, ImportMode::Pdf, None)?;
        storage.pdf_bytes(&doc)
    }

    /// Import the document into a detached tab. Saving requires a new DOCX.
    /// Signatures do not transfer to the edited copy. VBA is omitted on export.
    /// A partial preview or a document with editing restrictions cannot be detached.
    pub fn open_editable_copy(path: &Path, bytes: &[u8]) -> Result<(Self, Document)> {
        let ext = extension(path);
        ensure!(
            package(&ext) && bytes.starts_with(b"PK\x03\x04"),
            "Choose an unencrypted Word package."
        );
        Self::import(path, &ext, bytes, ImportMode::EditableCopy, None)
    }

    fn import(
        path: &Path,
        ext: &str,
        bytes: &[u8],
        mode: ImportMode,
        password: Option<&io::Password>,
    ) -> Result<(Self, Document)> {
        ensure!(
            crate::EXTENSIONS.contains(&ext),
            "Unsupported Word document type."
        );
        let (sensitive, write_protection, strict) = if bytes.starts_with(b"PK\x03\x04") {
            sensitive_package(bytes).context("Invalid Word package.")?
        } else if compound::sniff(bytes) {
            (sensitive_compound_file(bytes)?, false, false)
        } else if package(ext) {
            anyhow::bail!("Invalid Word package.");
        } else {
            (false, false, false)
        };
        let preview = (strict && !matches!(mode, ImportMode::EditableCopy))
            .then(|| crate::strict::preview(bytes))
            .transpose()?;
        let input = preview.as_deref().unwrap_or(bytes);
        let (mut doc, encrypted, copy_preview) =
            match io::open_bytes_with(name(path)?, input, password.map(io::Password::as_str)) {
                Ok((doc, encrypted)) => (doc, encrypted, false),
                Err(error) if io::needs_password(&error) => {
                    return Err(PasswordRequired.into());
                }
                Err(error) if password.is_some() || matches!(mode, ImportMode::EditableCopy) => {
                    return Err(anyhow::Error::msg(error));
                }
                Err(error) => {
                    let Some(doc) = io::open_docx_copy_preview(input) else {
                        return Err(anyhow::Error::msg(error));
                    };
                    (doc, false, true)
                }
            };
        ensure!(
            password.is_some() == encrypted,
            "Expected a password-encrypted document."
        );
        crate::charts::load(&mut doc);
        crate::watermark::identify_imported(&mut doc, input);
        let protected = doc.settings.protection.is_some()
            || doc.settings.protect_formatting
            || write_protection;
        if matches!(mode, ImportMode::EditableCopy) {
            ensure!(!protected, "Editing is restricted for this document.");
            return Ok((Self::default(), doc));
        }
        let copy_only = copy_preview || protected || sensitive || matches!(ext, "docm" | "dotm");
        let access = if !copy_only {
            SaveAccess::SaveAs
        } else if !matches!(mode, ImportMode::Open) {
            SaveAccess::CopyOnly(PreviewSource::Unavailable)
        } else {
            let original = Box::new(doc.clone());
            if package(ext) && !protected && !copy_preview && bytes.starts_with(b"PK\x03\x04") {
                SaveAccess::CopyOnly(PreviewSource::Detachable(original))
            } else {
                SaveAccess::CopyOnly(PreviewSource::ReadOnly(original))
            }
        };
        Ok((
            Self {
                access,
                protected,
                needs_word_connection: !copy_only && crate::mail::needs_word_connection(&doc),
                ..Self::default()
            },
            doc,
        ))
    }

    pub fn path(&self) -> Option<&Path> {
        self.origin.saved_file().map(|file| file.path.as_path())
    }

    pub fn is_source(&self, path: &Path) -> bool {
        self.path().is_some_and(|source| same_path(source, path))
    }

    pub fn read_only(&self) -> bool {
        matches!(self.access, SaveAccess::CopyOnly(_))
    }

    pub fn is_encrypted(&self) -> bool {
        self.open_password().is_some()
    }

    fn open_password(&self) -> Option<&io::Password> {
        self.opening_password.effective()
    }

    pub fn password_pending(&self) -> bool {
        !matches!(self.opening_password.update, PasswordUpdate::Keep)
    }

    pub fn can_start_live_editing(&self) -> bool {
        !self.read_only() && self.opening_password.saved.is_none() && !self.is_encrypted()
    }

    pub fn recovery_snapshot(&self, doc: &Document) -> Option<WordRecovery> {
        (!self.read_only()).then(|| WordRecovery {
            document: doc.clone(),
            // A pending removal must not publish plaintext before an explicit save.
            password: self
                .open_password()
                .or(self.opening_password.saved.as_ref())
                .cloned(),
        })
    }

    pub fn set_open_password(&mut self, password: io::Password) -> Result<()> {
        ensure!(!self.read_only(), "This document is read-only.");
        docx::check_password(password.as_str())?;
        self.opening_password.update = PasswordUpdate::Set(password);
        Ok(())
    }

    pub fn remove_open_password(&mut self) -> Result<()> {
        ensure!(!self.read_only(), "This document is read-only.");
        ensure!(
            self.is_encrypted(),
            "This document has no opening password."
        );
        self.opening_password.update = PasswordUpdate::Remove;
        Ok(())
    }

    /// A fully imported, unrestricted Office package may seed a separate tab.
    /// The saved snapshot has no edits or transient selection from the viewer.
    pub fn editable_source(&self) -> Option<&Document> {
        match &self.access {
            SaveAccess::CopyOnly(PreviewSource::Detachable(original)) => Some(original),
            _ => None,
        }
    }

    pub fn can_overwrite(&self) -> bool {
        matches!(self.access, SaveAccess::Overwrite)
            && self
                .origin
                .saved_file()
                .is_some_and(|file| file.stamp.is_some())
    }

    pub fn suggested_name(&self) -> String {
        let Some(path) = self.path() else {
            return self
                .repaired_copy_name()
                .unwrap_or_else(|| "Untitled.docx".into());
        };
        let ext = extension(path);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let target = if self.read_only() || (!self.is_encrypted() && package(&ext)) {
            ext.as_str()
        } else {
            "docx"
        };
        format!("{stem} copy.{target}")
    }

    pub fn repaired_copy_name(&self) -> Option<String> {
        let source = self.origin.repair_source()?;
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        Some(format!("{stem} (repaired).docx"))
    }

    fn check_source(&self, path: &Path) -> Result<()> {
        let stamp = self.origin.saved_file().and_then(|file| file.stamp);
        ensure!(
            stamp.is_some()
                && stamp == io::file_stamp(path)
                && io::read_regular_file_within(path, self.original.len() as u64).as_deref()
                    == Some(self.original.as_slice()),
            "The source changed on disk. Choose Save As."
        );
        Ok(())
    }

    pub fn save(&mut self, path: &Path, doc: &Document, dirty: bool) -> Result<()> {
        self.save_selected(path, doc, dirty, None)
    }

    /// Supply a replacement snapshot only after the user approves the destination.
    pub fn save_selected(
        &mut self,
        path: &Path,
        doc: &Document,
        dirty: bool,
        replacement: Option<SaveReplacement>,
    ) -> Result<()> {
        self.save_bounded(path, doc, dirty, None, replacement)
    }

    pub(crate) fn matches_original(&self, bytes: &[u8]) -> bool {
        self.original == bytes
    }

    pub(crate) fn original_document(&self) -> Result<Document> {
        let mut doc = io::open_bytes("Working.docx", &self.original).map_err(anyhow::Error::msg)?;
        crate::charts::load(&mut doc);
        crate::watermark::identify_imported(&mut doc, &self.original);
        Ok(doc)
    }

    pub(crate) fn save_live(&mut self, path: &Path, doc: &Document, limit: u64) -> Result<()> {
        self.save_bounded(path, doc, true, Some(limit), None)
    }

    fn save_bounded(
        &mut self,
        path: &Path,
        doc: &Document,
        dirty: bool,
        limit: Option<u64>,
        replacement: Option<SaveReplacement>,
    ) -> Result<()> {
        ensure!(
            !self
                .origin
                .repair_source()
                .is_some_and(|source| same_path(source, path)),
            "Choose a separate file for the repaired copy."
        );
        let ext = extension(path);
        let same = self.is_source(path);
        let source_ext = self.path().map(extension).unwrap_or_default();
        let upgrade_connection =
            self.needs_word_connection && matches!(ext.as_str(), "docx" | "dotx");
        let raw_copy = !dirty
            && !self.password_pending()
            && !upgrade_connection
            && self.path().is_some()
            && source_ext == ext;
        if raw_copy && let SaveAccess::CopyOnly(source) = &self.access {
            ensure!(
                source.original().is_none_or(|original| original == doc),
                "The document has changed. Only an unchanged copy of this Word package can be saved."
            );
        }
        ensure!(
            raw_copy || package(&ext),
            InvalidSaveExtension("Choose a Word package (.docx).")
        );
        ensure!(
            raw_copy || !self.is_encrypted() || ext == "docx",
            InvalidSaveExtension("Choose .docx to keep the opening password.")
        );
        ensure!(
            raw_copy || !self.read_only(),
            "Only an unchanged copy of this Word package can be saved."
        );
        ensure!(
            raw_copy || ext == "docx" || (ext == "dotx" && source_ext == "dotx"),
            InvalidSaveExtension("Choose .docx, or .dotx when saving a copy of a Word template.")
        );
        if same {
            if raw_copy {
                return self.check_source(path);
            }
            ensure!(self.can_overwrite(), SaveAsRequired);
        }
        let candidate = if raw_copy {
            std::borrow::Cow::Borrowed(self.original.as_slice())
        } else {
            let output = crate::charts::for_write(crate::replies::for_write(doc)?)?;
            let output = crate::watermark::prepare(output)?;
            let output = crate::mail::prepare_word_template(output, path);
            let bytes = io::save_bytes(name(path)?, &output).map_err(anyhow::Error::msg)?;
            let bytes = crate::watermark::for_word(&output, bytes)?;
            std::borrow::Cow::Owned(if let Some(limit) = limit {
                ensure!(
                    self.can_start_live_editing(),
                    "Encrypted documents cannot be shared live."
                );
                ensure!(
                    bytes.len() as u64 <= limit,
                    "Live copies must be at most 32 MiB."
                );
                // Peers must be able to rejoin the published file and edit it safely.
                let (copy, _) = Self::open_source(path, &bytes, None)?;
                ensure!(
                    copy.can_overwrite(),
                    "This edit requires a separate Word copy."
                );
                bytes
            } else if let Some(password) = self.open_password() {
                let bytes = Zeroizing::new(bytes);
                io::open_bytes(name(path)?, &bytes)
                    .map_err(anyhow::Error::msg)
                    .context("The generated Word package could not be reopened.")?;
                docx::encrypt(&bytes, password.as_str())?
            } else {
                io::open_bytes(name(path)?, &bytes)
                    .map_err(anyhow::Error::msg)
                    .context("The generated Word package could not be reopened.")?;
                bytes
            })
        };
        // Commit the exact validated bytes. Re-serializing here could change
        // timestamps or generated part IDs after we checked the package.
        let destination = if same {
            SaveDestination::Source(self)
        } else {
            SaveDestination::selected(replacement)
        };
        destination.publish(path, &candidate)?;
        if !raw_copy {
            self.access = if ext == "docx" {
                SaveAccess::Overwrite
            } else {
                SaveAccess::SaveAs
            };
        }
        if let std::borrow::Cow::Owned(bytes) = candidate {
            self.original = bytes;
        }
        self.opening_password.published();
        self.needs_word_connection = false;
        self.origin.bind(path);
        Ok(())
    }

    pub fn export_pdf(&self, path: &Path, doc: &Document) -> Result<()> {
        self.export_pdf_selected(path, doc, None)
    }

    /// Capture the editable document as it was when Export was selected.
    pub fn export_copy_job(
        &self,
        doc: &Document,
        format: &'static str,
    ) -> Result<impl FnOnce() -> Result<Vec<u8>> + Send + 'static + use<>> {
        ensure!(
            matches!(format, "md" | "html" | "rtf" | "odt"),
            "Unsupported export format."
        );
        ensure!(
            !self.read_only()
                && doc.settings.protection.is_none()
                && !doc.settings.protect_formatting,
            "Export is unavailable for this protected or read-only document."
        );
        let snapshot = doc.clone();
        Ok(move || {
            io::save_bytes(&format!("export.{format}"), &snapshot).map_err(anyhow::Error::msg)
        })
    }

    /// Supply a replacement snapshot only after the user approves the destination.
    pub fn export_pdf_selected(
        &self,
        path: &Path,
        doc: &Document,
        replacement: Option<SaveReplacement>,
    ) -> Result<()> {
        ensure!(
            extension(path) == "pdf",
            InvalidSaveExtension("Choose a PDF filename.")
        );
        ensure!(!self.is_source(path), "Choose a separate PDF destination.");
        SaveDestination::selected(replacement).publish(path, &self.pdf_bytes(doc)?)
    }

    /// Render for both standalone export and the desktop Combine workspace.
    pub fn pdf_bytes(&self, doc: &Document) -> Result<Vec<u8>> {
        ensure!(
            !self.protected
                && doc.settings.protection.is_none()
                && !doc.settings.protect_formatting,
            "PDF export is unavailable for this protected document."
        );
        let opts = io::ExportOptions {
            strict: true,
            word_line_metrics: true,
            ..Default::default()
        };
        io::save_bytes_opts("export.pdf", doc, &opts).map_err(anyhow::Error::msg)
    }
}

fn same_path(source: &Path, target: &Path) -> bool {
    source == target
        || target
            .canonicalize()
            .is_ok_and(|target| source.canonicalize().is_ok_and(|source| source == target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn macro_packages_only_allow_untouched_copies() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("template.docm");
        let copy = temp.path().join("copy.docm");
        let original =
            io::save_bytes("template.docm", &Document::new()).map_err(anyhow::Error::msg)?;
        fs::write(&path, &original)?;
        let (mut storage, doc) = Storage::open(&path, original.clone())?;
        assert!(!storage.can_overwrite());
        assert!(storage.save(&path, &doc, true).is_err());
        assert!(storage.save(&copy, &doc, true).is_err());
        assert!(!copy.exists());
        storage.save(&copy, &doc, false)?;
        assert_eq!(fs::read(copy)?, original);
        assert_eq!(fs::read(path)?, original);
        Ok(())
    }

    #[test]
    fn malformed_package_is_rejected() {
        assert!(Storage::open(Path::new("bad.docx"), b"invalid".to_vec()).is_err());
    }

    fn docx_with_invalid_line(extra: Option<(&str, &str)>) -> Result<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        zip.write_all(
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                  xmlns:v="urn:schemas-microsoft-com:vml">
                <w:body><w:p><w:r><w:t>Report</w:t><w:pict><v:line stroked="invalid"/></w:pict></w:r></w:p></w:body>
            </w:document>"#,
        )?;
        if let Some((part, xml)) = extra {
            zip.start_file(part, zip::write::SimpleFileOptions::default())?;
            zip.write_all(xml.as_bytes())?;
            if part == "word/settings.xml" {
                zip.start_file(
                    "word/_rels/document.xml.rels",
                    zip::write::SimpleFileOptions::default(),
                )?;
                zip.write_all(
                    br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                        <Relationship Id="settings" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
                    </Relationships>"#,
                )?;
            }
        }
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn word_line_repair_saves_a_new_copy_and_protects_the_source() -> Result<()> {
        use skaf_docs_engine::doc::StoryRef;

        let temp = tempfile::tempdir()?;
        let path = temp.path().join("report.docx");
        let original = docx_with_invalid_line(None)?;
        fs::write(&path, &original)?;
        assert!(Storage::open(&path, original.clone()).is_err());
        let WordOpen::Repair(repair) = Storage::open_for_editor(&path, original.clone())? else {
            panic!("expected a repair offer");
        };
        assert_eq!(repair.removed(), 1);
        let (mut storage, doc) = repair.into_copy();
        assert!(storage.path().is_none());
        assert!(!storage.read_only());
        assert_eq!(storage.suggested_name(), "report (repaired).docx");
        assert_eq!(doc.plain_text(StoryRef::Body), "Report");
        assert!(storage.save(&path, &doc, true).is_err());
        #[cfg(unix)]
        {
            let alias = temp.path().join("alias.docx");
            std::os::unix::fs::symlink(&path, &alias)?;
            assert!(storage.save(&alias, &doc, true).is_err());
        }
        let copy = temp.path().join(storage.suggested_name());
        storage.save(&copy, &doc, false)?;
        let (_, reopened) = Storage::open(&copy, fs::read(&copy)?)?;
        assert_eq!(reopened.plain_text(StoryRef::Body), "Report");
        assert_eq!(fs::read(&path)?, original);
        Ok(())
    }

    #[test]
    fn word_line_repair_respects_package_policy() -> Result<()> {
        let path = Path::new("report.docx");
        let signature = docx_with_invalid_line(Some(("_xmlsignatures/sig1.xml", "<signature/>")))?;
        assert!(Storage::open_for_editor(path, signature).is_err());
        let protected = docx_with_invalid_line(Some((
            "word/settings.xml",
            r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:writeProtection/></w:settings>"#,
        )))?;
        assert!(io::repair_docx_lines(&protected).is_some());
        assert!(Storage::open_for_editor(path, protected).is_err());
        Ok(())
    }

    #[test]
    fn copies_without_rewriting_and_refuses_external_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("original.docx");
        let copy = temp.path().join("copy.docx");
        let doc = Document::new();
        let mut storage = Storage::default();
        storage.save(&path, &doc, true)?;
        let original = fs::read(&path)?;
        let (mut reopened, doc) = Storage::open(&path, original.clone())?;
        reopened.save(&copy, &doc, false)?;
        assert_eq!(fs::read(&copy)?, original);
        fs::write(&copy, b"external changes")?;
        assert!(reopened.save(&copy, &doc, false).is_err());
        assert_eq!(fs::read(&copy)?, b"external changes");
        assert!(storage.save(&copy, &doc, true).is_err());
        Ok(())
    }

    #[test]
    fn selected_replacement_refuses_a_file_changed_after_the_prompt() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("report.docx");
        let doc = Document::new();
        Storage::default().save(&path, &doc, true)?;
        let replacement = SaveReplacement::prepare(&path)?;
        fs::write(&path, b"changed while the prompt was open")?;

        let mut storage = Storage::default();
        let error = storage
            .save_selected(&path, &doc, true, replacement)
            .unwrap_err();
        assert!(error.to_string().contains("destination changed on disk"));
        assert_eq!(fs::read(&path)?, b"changed while the prompt was open");
        assert!(storage.path().is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_folder_alias_checks_the_original_file() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("real");
        let alias = temp.path().join("alias");
        fs::create_dir(&folder)?;
        std::os::unix::fs::symlink(&folder, &alias)?;
        let path = folder.join("report.docx");
        let alternate = alias.join("report.docx");
        let doc = Document::new();
        let mut storage = Storage::default();
        storage.save(&path, &doc, true)?;
        storage.save(&alternate, &doc, true)?;

        fs::write(&path, b"changed on disk")?;
        assert!(storage.save(&path, &doc, true).is_err());
        assert_eq!(fs::read(&alternate)?, b"changed on disk");
        Ok(())
    }
}
