#[test]
fn remote_documents_must_be_regular_pdf_files() {
    use super::{RemoteDocumentPathError as E, read_remote_document as read};
    let dir = std::env::temp_dir().join(format!("skaf-gotor-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("folder.pdf")).unwrap();
    std::fs::write(dir.join("doc.PDF"), b"%PDF-1.7\n").unwrap();
    std::fs::write(dir.join("notes.txt"), b"text").unwrap();
    assert_eq!(read(&dir.join("doc.PDF")).as_deref(), Ok(&b"%PDF-1.7\n"[..]));
    assert_eq!(read(&dir.join("folder.pdf")), Err(E::NotAFile), "a directory is refused");
    assert_eq!(read(&dir.join("notes.txt")), Err(E::NotPdf));
    assert_eq!(read(&dir), Err(E::NotPdf));
    #[cfg(unix)]
    {
        // Sparse: the size guard must reject this without allocating or reading a GiB.
        let large = dir.join("large.pdf");
        std::fs::File::create(&large).unwrap().set_len(super::MAX_REMOTE_DOCUMENT_BYTES + 1).unwrap();
        assert_eq!(read(&large), Err(E::TooLarge));
    }
    assert!(matches!(read(&dir.join("missing.pdf")), Err(E::Read(_))));
    #[cfg(unix)]
    {
        // A device (like /dev/zero, which never ends) and a FIFO (which blocks) are never opened.
        std::os::unix::fs::symlink("/dev/zero", dir.join("zero.pdf")).unwrap();
        assert_eq!(read(&dir.join("zero.pdf")), Err(E::NotAFile));
        let fifo = dir.join("pipe.pdf");
        if std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
            assert_eq!(read(&fifo), Err(E::NotAFile));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn remote_document_absolute_classification_uses_the_original_platform_path() {
    use super::remote_document_path_is_absolute as absolute;
    for relative in ["target.pdf", "../appendix/target.pdf", "folder/target.pdf"] {
        assert!(!absolute(relative), "{relative}");
    }
    #[cfg(unix)]
    {
        assert!(absolute("/manual/target.pdf"));
        assert!(absolute(r"\manual\target.pdf"));
        assert!(!absolute(r"C:\manual\target.pdf"));
    }
    #[cfg(windows)]
    {
        assert!(absolute(r"C:\manual\target.pdf"));
        assert!(absolute("C:/manual/target.pdf"));
        assert!(!absolute(r"C:target.pdf"), "drive-relative is not absolute");
        assert!(!absolute(r"\manual\target.pdf"), "rooted without a drive is not absolute");
    }
}

#[test]
fn remote_document_paths_are_local_and_source_relative() {
    use super::{RemoteDocumentPathError as E, resolve_remote_document_path as resolve};
    use std::path::Path;

    let source = std::env::temp_dir().join("chapter").join("source.pdf");
    let source = source.as_path();
    let folder = source.parent().unwrap();
    assert_eq!(resolve(Some(source), "target.pdf"), Ok(folder.join("target.pdf")));
    assert_eq!(resolve(Some(source), "../target.pdf").as_deref(), Ok(folder.parent().unwrap().join("target.pdf").as_path()));
    #[cfg(unix)]
    assert_eq!(resolve(Some(source), "/manual/target.pdf").as_deref(), Ok(Path::new("/manual/target.pdf")));
    assert_eq!(resolve(None, "target.pdf"), Err(E::MissingSourcePath));
    assert_eq!(resolve(Some(Path::new("source.pdf")), "target.pdf"), Err(E::MissingSourcePath), "a relative source is not used");
    #[cfg(unix)]
    assert_eq!(resolve(Some(source), "C:\\x.pdf"), Err(E::NotLocal(super::RemotePathRefusal::Invalid)), "a Windows path on Unix needs no source");
    assert_eq!(resolve(Some(source), ""), Err(E::Empty));
    assert_eq!(resolve(Some(source), "   "), Err(E::Empty));
    for url in
        ["file:///tmp/a.pdf", "file://h/s/a.pdf", "https://example.org/a.pdf", "smb://host/share/a.pdf", "ftp://host/a.pdf", "custom:target.pdf"]
    {
        assert!(matches!(resolve(Some(source), url), Err(E::NotLocal(_))), "{url}");
    }
    assert_eq!(resolve(Some(source), "folder/hidden\u{200B}.pdf"), Err(E::Hidden));
    #[cfg(windows)]
    assert_eq!(resolve(Some(source), "folder/a:b.pdf"), Err(E::NotLocal(super::RemotePathRefusal::Invalid)));
    assert_eq!(resolve(Some(source), &"a".repeat(super::MAX_REMOTE_DOCUMENT_PATH_BYTES + 1)), Err(E::TooLong));
}

#[test]
fn remote_document_paths_to_other_computers_and_devices_are_refused() {
    use super::{RemoteDocumentPathError as E, resolve_remote_document_path as resolve};

    let source = std::env::temp_dir().join("chapter").join("source.pdf");
    let source = source.as_path();
    // Refused before any filesystem access: none of these exist, and a stat of a network path
    // would contact its host.
    for not_local in [
        "//server/share/a.pdf",
        "\\\\server\\share\\a.pdf",
        "\\\\h\\s\\a.pdf",
        "\\\\?\\UNC\\h\\s\\a.pdf",
        "\\??\\UNC\\h\\s\\a.pdf",
        "/??/x",
        "\\??\\C:\\a.pdf",
        "\\\\.\\device\\a.pdf",
        "/\\server/share/a.pdf",
        "NUL.pdf",
    ] {
        assert!(matches!(resolve(Some(source), not_local), Err(E::NotLocal(_))), "{not_local:?}");
    }
    // Linux reads `//tmp/x` as `/tmp/x`, but on Windows it names a share.
    #[cfg(unix)]
    {
        let doubled = format!("/{}", source.with_file_name("a.pdf").display());
        assert!(matches!(resolve(Some(source), &doubled), Err(E::NotLocal(_))), "{doubled}");
    }
}

#[test]
fn remote_paths_check_the_root_after_normalizing_pdf_separators() {
    use super::{RemoteDocumentPathError as E, RemotePathRefusal as R, resolve_remote_document_path as resolve};
    use std::path::Path;

    #[cfg(unix)]
    let (source, target) = ("/manual/chapter/source.pdf", "/manual/figures/figure.pdf");
    #[cfg(windows)]
    let (source, target) = (r"C:\manual\chapter\source.pdf", r"C:\manual\figures\figure.pdf");

    let source = Some(Path::new(source));
    assert_eq!(resolve(source, r"...\..\..\figures/figure.pdf").as_deref(), Ok(Path::new(target)));
    assert_eq!(resolve(source, "../../../target.pdf"), Err(E::NotLocal(R::Invalid)));
    assert_eq!(resolve(source, "figures/AUX .pdf"), Err(E::NotLocal(R::Device)));
    assert_eq!(resolve(source, "figures/ /target.pdf"), Err(E::NotLocal(R::Invalid)));
    assert_eq!(resolve(source, "figures/COM².pdf"), Err(E::NotLocal(R::Device)));

    #[cfg(unix)]
    {
        assert_eq!(resolve(None, r"\manual\target.pdf").as_deref(), Ok(Path::new("/manual/target.pdf")));
        assert_eq!(resolve(None, "/../target.pdf"), Err(E::NotLocal(R::Invalid)));
        assert_eq!(resolve(Some(Path::new("//server/share/source.pdf")), "target.pdf"), Err(E::NotLocal(R::Network)));
    }

    #[cfg(windows)]
    {
        assert_eq!(resolve(source, r"\target.pdf").as_deref(), Ok(Path::new(r"C:\target.pdf")));
        assert_eq!(resolve(source, "c:target.pdf").as_deref(), Ok(Path::new(r"C:\manual\chapter\target.pdf")));
        assert_eq!(resolve(source, "D:target.pdf"), Err(E::MissingSourcePath));
        assert_eq!(resolve(source, "folder/.. /file.pdf"), Err(E::NotLocal(R::Invalid)));
    }
}
