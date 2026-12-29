mod root;
use cap_std::{ambient_authority, fs::Dir};
pub(crate) use root::Root;
use root::describe;
use std::path::{Path, PathBuf};

/// Publish a new leaf name without replacing a file created by another writer.
pub(crate) fn rename_pdf(
    root: Option<&Root>,
    path: &Path,
    requested: &str,
) -> Result<PathBuf, String> {
    let name = requested.trim();
    if matches!(name, "" | "." | "..") || name.contains(['/', '\\', '\0', ':']) {
        return Err("doc_rename requires a single file name".into());
    }
    let name = if name.to_ascii_lowercase().ends_with(".pdf") {
        name.to_owned()
    } else {
        format!("{name}.pdf")
    };
    let leaf = path.file_name().ok_or("document has no file name")?;
    let parent = path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = match root {
        Some(root) => root
            .directory
            .open_dir(root.relative(parent)?)
            .map_err(|e| root.path_error(path, e))?,
        None => {
            Dir::open_ambient_dir(parent, ambient_authority()).map_err(|e| describe(path, e))?
        }
    };
    if !directory
        .symlink_metadata(leaf)
        .map_err(|e| describe(path, e))?
        .is_file()
    {
        return Err("doc_rename needs a regular file".into());
    }
    if leaf == std::ffi::OsStr::new(&name) {
        return Ok(path.to_owned());
    }
    let output = path.with_file_name(&name);
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        rustix::fs::renameat_with(
            &directory,
            leaf,
            &directory,
            name.as_str(),
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|e| describe(&output, e.into()))?;
        Ok(output)
    }
    #[cfg(windows)]
    {
        crate::windows_rename::rename_without_replacement(&directory, leaf, &name)
            .map_err(|e| describe(&output, e))?;
        Ok(output)
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", windows)))]
    {
        // The capability API can rename with replacement. A separate destination
        // lookup would lose the no-replace guarantee, so fail before any write.
        Err(format!(
            "exclusive rename is unavailable for {}",
            output.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_reads_a_regular_file_with_a_size_limit() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("report.txt");
        std::fs::write(&source, b"sample").unwrap();
        let root = Root::open(directory.path()).unwrap();

        let (reported, bytes) = root.read(Path::new("report.txt"), 6).unwrap();
        assert_eq!(reported, source.canonicalize().unwrap());
        assert_eq!(bytes, b"sample");
        assert_eq!(root.read(&source, 6).unwrap().1, b"sample");
        assert!(root.read(&source, 5).unwrap_err().contains("exceeds"));
        assert!(
            root.read(Path::new("."), 6)
                .unwrap_err()
                .contains("regular")
        );
    }

    #[test]
    fn publishing_an_output_fails_when_the_destination_already_exists() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::open(directory.path()).unwrap();
        let output = Path::new("image.png");

        let saved = root.save_bytes(output, b"new output").unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"new output");
        assert!(root.save_bytes(output, b"replacement").is_err());
        assert_eq!(std::fs::read(saved).unwrap(), b"new output");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn rename_pdf_preserves_both_files_when_the_destination_exists() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::open(directory.path()).unwrap();
        let source = directory.path().join("source.pdf");
        let occupied = directory.path().join("occupied.pdf");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&occupied, b"occupied").unwrap();

        assert!(rename_pdf(Some(&root), Path::new("source.pdf"), "occupied").is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&occupied).unwrap(), b"occupied");

        let fresh = directory.path().join("fresh.pdf");
        let result = rename_pdf(Some(&root), Path::new("source.pdf"), "fresh");
        #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
        {
            assert_eq!(result.unwrap(), Path::new("fresh.pdf"));
            assert!(!source.exists());
            assert_eq!(std::fs::read(&fresh).unwrap(), b"source");
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "linux", windows)))]
        {
            assert!(
                result
                    .unwrap_err()
                    .contains("exclusive rename is unavailable")
            );
            assert!(!fresh.exists());
            assert_eq!(std::fs::read(&source).unwrap(), b"source");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_rename_preserves_the_parent_and_uses_the_full_unicode_name() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::open(directory.path()).unwrap();
        let nested = Path::new("nested");
        std::fs::create_dir(directory.path().join(nested)).unwrap();
        let source = nested.join("source.pdf");
        let full_source = directory.path().join(&source);
        std::fs::write(&full_source, b"contents").unwrap();

        for invalid in ["aux.copy", "cOm¹", "has*wildcard", "stream:alternate"] {
            assert!(rename_pdf(Some(&root), &source, invalid).is_err());
            assert_eq!(std::fs::read(&full_source).unwrap(), b"contents");
        }

        let name = "報告-𐐀";
        let output = rename_pdf(Some(&root), &source, name).unwrap();
        assert_eq!(output, nested.join("報告-𐐀.pdf"));
        assert_eq!(
            std::fs::read(directory.path().join(output)).unwrap(),
            b"contents"
        );
        assert!(!full_source.exists());
        assert!(!directory.path().join("報告-𐐀.pdf").exists());
    }
}
