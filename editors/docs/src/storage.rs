//! File identity and persistence for a single Word document tab.
use anyhow::{Context, Result, ensure};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use wordcraft_engine::{doc::Document, io};
use zip::ZipArchive;

#[derive(Default)]
pub struct Storage {
    path: Option<PathBuf>,
    original: Vec<u8>,
    stamp: Option<io::FileStamp>,
    overwrite: bool,
    copy_only: bool,
    protected: bool,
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

// Use the expanded bytes of each part. ZIP timestamps and compression settings
// can differ between two otherwise identical Office packages.
fn same_parts(old: &[u8], new: &[u8]) -> Result<bool> {
    let mut a = ZipArchive::new(Cursor::new(old))?;
    let mut b = ZipArchive::new(Cursor::new(new))?;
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
        if left.size() > budget || left.size() != right.size() || left.crc32() != right.crc32() {
            return Ok(false);
        }
        budget -= left.size();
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
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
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
    let file = craft_cfb::CompoundFile::open(bytes)?;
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
        .context("Choose a new filename. The destination could not be created.")?;
    Ok(())
}

impl Storage {
    pub fn open(path: &Path, bytes: Vec<u8>) -> Result<(Self, Document)> {
        let ext = extension(path);
        ensure!(
            crate::EXTENSIONS.contains(&ext.as_str()),
            "Unsupported Word document type."
        );
        let (sensitive, write_protection, strict) = if bytes.starts_with(b"PK\x03\x04") {
            sensitive_package(&bytes).context("Invalid Word package.")?
        } else if craft_cfb::sniff(&bytes) {
            (sensitive_compound_file(&bytes)?, false, false)
        } else if package(&ext) {
            anyhow::bail!("Invalid Word package.");
        } else {
            (false, false, false)
        };
        let preview = strict.then(|| crate::strict::preview(&bytes)).transpose()?;
        let input = preview.as_deref().unwrap_or(&bytes);
        let (doc, encrypted) = io::open_bytes_with(name(path)?, input, None).map_err(|error| {
            if io::needs_password(&error) {
                anyhow::anyhow!("Encrypted documents require a password-aware editor.")
            } else {
                anyhow::Error::msg(error)
            }
        })?;
        ensure!(
            !encrypted,
            "Encrypted documents require a password-aware editor."
        );
        let protected = doc.settings.protection.is_some()
            || doc.settings.protect_formatting
            || write_protection;
        let copy_only = protected || sensitive || matches!(ext.as_str(), "docm" | "dotm");
        let overwrite = ext == "docx"
            && !copy_only
            && io::save_bytes(name(path)?, &doc)
                .ok()
                .is_some_and(|out| same_parts(&bytes, &out).unwrap_or(false));
        Ok((
            Self {
                path: Some(path.into()),
                original: bytes,
                stamp: io::file_stamp(path),
                overwrite,
                copy_only,
                protected,
            },
            doc,
        ))
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn read_only(&self) -> bool {
        self.copy_only
    }

    pub fn can_overwrite(&self) -> bool {
        self.overwrite && self.stamp.is_some()
    }

    pub fn suggested_name(&self) -> String {
        let Some(path) = self.path() else {
            return "Untitled.docx".into();
        };
        let ext = extension(path);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let target = if self.copy_only || package(&ext) {
            ext.as_str()
        } else {
            "docx"
        };
        format!("{stem} copy.{target}")
    }

    fn check_source(&self, path: &Path) -> Result<()> {
        ensure!(
            self.stamp.is_some()
                && self.stamp == io::file_stamp(path)
                && io::read_regular_file_within(path, self.original.len() as u64).as_deref()
                    == Some(self.original.as_slice()),
            "The source changed on disk. Choose Save As."
        );
        Ok(())
    }

    pub fn save(&mut self, path: &Path, doc: &Document, dirty: bool) -> Result<()> {
        self.save_bounded(path, doc, dirty, None)
    }

    pub(crate) fn matches_original(&self, bytes: &[u8]) -> bool {
        self.original == bytes
    }

    pub(crate) fn original_document(&self) -> Result<Document> {
        io::open_bytes("Working.docx", &self.original).map_err(anyhow::Error::msg)
    }

    pub(crate) fn save_live(&mut self, path: &Path, doc: &Document, limit: u64) -> Result<()> {
        self.save_bounded(path, doc, true, Some(limit))
    }

    fn save_bounded(
        &mut self,
        path: &Path,
        doc: &Document,
        dirty: bool,
        limit: Option<u64>,
    ) -> Result<()> {
        let ext = extension(path);
        let same = self.path() == Some(path);
        let source_ext = self.path().map(extension).unwrap_or_default();
        let raw_copy = !dirty && self.path.is_some() && source_ext == ext;
        ensure!(raw_copy || package(&ext), "Choose a Word package (.docx).");
        ensure!(
            raw_copy || !self.copy_only,
            "Only an unchanged copy of this protected, signed, macro-enabled or Strict document can be saved."
        );
        ensure!(
            raw_copy || ext == "docx" || (ext == "dotx" && source_ext == "dotx"),
            "Choose .docx, or .dotx when saving a copy of a Word template."
        );
        if same {
            if raw_copy {
                return self.check_source(path);
            }
            ensure!(
                self.can_overwrite(),
                "This file requires Save As to preserve its original contents."
            );
        }
        let candidate = if raw_copy {
            self.original.clone()
        } else {
            let output = crate::replies::for_write(doc)?;
            let bytes = io::save_bytes(name(path)?, &output).map_err(anyhow::Error::msg)?;
            if let Some(limit) = limit {
                ensure!(
                    bytes.len() as u64 <= limit,
                    "Live copies must be at most 32 MiB."
                );
                // Peers must be able to rejoin the published file and edit it safely.
                let (copy, _) = Self::open(path, bytes.clone())?;
                ensure!(
                    copy.can_overwrite(),
                    "This edit requires a separate Word copy."
                );
            } else {
                io::open_bytes(name(path)?, &bytes)
                    .map_err(anyhow::Error::msg)
                    .context("The generated Word package could not be reopened.")?;
            }
            bytes
        };
        // Commit the exact validated bytes. Re-serializing here could change
        // timestamps or generated part IDs after we checked the package.
        if same {
            let file = stage(path, &candidate)?;
            let meta = path.symlink_metadata()?;
            ensure!(
                meta.is_file() && !meta.permissions().readonly(),
                "Choose Save As for a read-only file or link."
            );
            file.as_file().set_permissions(meta.permissions())?;
            self.check_source(path)?;
            file.persist(path)?;
        } else {
            new_file(path, &candidate)?;
        }
        self.overwrite = if raw_copy {
            self.overwrite
        } else {
            ext == "docx"
        };
        self.path = Some(path.into());
        self.original = candidate;
        self.stamp = io::file_stamp(path);
        Ok(())
    }

    pub fn export_pdf(&self, path: &Path, doc: &Document) -> Result<()> {
        ensure!(extension(path) == "pdf", "Choose a PDF filename.");
        ensure!(
            self.path() != Some(path),
            "Choose a separate PDF destination."
        );
        new_file(path, &self.pdf_bytes(doc)?)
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
            ..Default::default()
        };
        let bytes = io::save_bytes_opts("export.pdf", doc, &opts).map_err(anyhow::Error::msg)?;
        crate::pdf::word_line_metrics(bytes)
    }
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
}
