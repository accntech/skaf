#![cfg(not(target_arch = "wasm32"))]

use super::*;
use std::fs;

const PASSWORD: &str = "fixture-access-code";
fn initial(value: &str) -> Session {
    let mut edit = s();
    run(&mut edit, "document.setText", json!({"text":value}));
    edit
}

#[test]
fn password_protected_packages_authenticate_on_reopen_and_preserve_password_across_saves() {
    let folder = scratch_dir("document-authentication");
    let file = folder.join("record.docx");
    let path = file.to_string_lossy();
    let phrase = "Inventory report";
    let mut edit = initial(phrase);
    assert_eq!(run(&mut edit, "file.save", json!({"path":path,"password":PASSWORD}))["encrypted"], true);
    assert!(skaf_docs_docx::is_encrypted(&fs::read(&file).unwrap()));
    assert!(edit.run("file.save", &json!({"path":folder.join("record.txt").to_string_lossy(),"password":PASSWORD})).is_err());
    let mut reopen = initial("Existing workspace");
    for (args, predicate) in [
        (json!({"path":path}), crate::io::needs_password as fn(&str) -> bool),
        (json!({"path":path,"password":"invalid fixture secret"}), crate::io::wrong_password as fn(&str) -> bool),
    ] {
        let problem = reopen.run("file.open", &args).unwrap_err().to_string();
        assert!(predicate(&problem), "{problem}");
        assert!(reopen.path.is_none());
        assert_eq!(text(&reopen), "Existing workspace");
    }
    assert_eq!(run(&mut reopen, "file.open", json!({"path":path,"password":PASSWORD}))["encrypted"], true);
    assert_eq!(text(&reopen), phrase);
    assert_eq!(run(&mut reopen, "file.info", json!({}))["encrypted"], true);
    run(&mut reopen, "text.insert", json!({"text":"Update "}));
    run(&mut reopen, "file.save", json!({}));
    let (loaded, protected) = crate::io::open_path_with(&file, Some(PASSWORD)).unwrap();
    assert!(protected && loaded.plain_text(StoryRef::Body).contains("Update"));
    for invalid in [json!({}), json!({"password":"z".repeat(300)})] {
        assert!(reopen.run("file.encrypt", &invalid).is_err());
    }
    reopen.dirty = false;
    assert_eq!(run(&mut reopen, "file.encrypt", json!({"password":null}))["encrypted"], false);
    assert!(reopen.dirty);
    run(&mut reopen, "file.save", json!({}));
    assert!(crate::io::open_path(&file).unwrap().plain_text(StoryRef::Body).contains(phrase));
    assert_eq!(format!("{:?}", crate::io::Password::new(PASSWORD)), "Password(***)");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn failed_protected_save_cannot_overwrite_an_unprotected_file() {
    let folder = scratch_dir("save-policy");
    let mut edit = initial("Authorized readers");
    run(&mut edit, "file.encrypt", json!({"password":PASSWORD}));
    for name in ["export.rtf", "export.txt"] {
        let file = folder.join(name);
        let outcome = edit.run("file.save", &json!({"path":file.to_string_lossy()}));
        assert!(matches!(outcome,Err(crate::CmdError::Params(detail)) if detail.contains("password")));
        assert!(!file.exists() && edit.path.is_none() && edit.dirty && edit.password.is_some());
    }
    let source = folder.join("source.docx");
    assert_eq!(run(&mut edit, "file.save", json!({"path":source.to_string_lossy()}))["encrypted"], true);
    run(&mut edit, "text.insert", json!({"text":"Modified "}));
    let before = edit.disk_stamp;
    let pdf = folder.join(".PDF");
    let target = pdf.to_string_lossy();
    fs::write(&pdf, b"previous contents").unwrap();
    let outcome = edit.run("file.save", &json!({"path":target,"password":"rejected","metricFontNotices":true}));
    assert!(matches!(outcome,Err(crate::CmdError::Params(detail)) if detail.contains("can be saved with a password")));
    assert_eq!(fs::read(&pdf).unwrap(), b"previous contents");
    let check_session = |edit: &Session| {
        assert_eq!(edit.password.as_ref().map(crate::io::Password::as_str), Some(PASSWORD));
        assert_eq!(edit.path.as_deref(), Some(source.as_path()));
        assert_eq!(edit.disk_stamp, before);
        assert!(edit.dirty);
    };
    check_session(&edit);
    let pdf_copy = run(&mut edit, "file.save", json!({"path":target,"copy":true,"metricFontNotices":true}));
    assert_eq!((pdf_copy["saved"].as_bool(), pdf_copy["copy"].as_bool(), pdf_copy["encrypted"].as_bool()), (Some(true), Some(true), Some(false)));
    assert!(pdf_copy["metricFontNotices"].is_array());
    let bytes = fs::read(&pdf).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(!bytes.windows(8).any(|v| v == b"/Encrypt"));
    check_session(&edit);
    let plain = folder.join("copy.txt");
    assert_eq!(run(&mut edit, "file.save", json!({"path":plain.to_string_lossy(),"copy":true}))["encrypted"], false);
    assert!(fs::read_to_string(plain).unwrap().contains("Authorized readers"));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn conditional_pdf_save_updates_its_stamp_and_respects_later_external_changes() {
    let folder = scratch_dir("pdf-save-stamp");
    let path = folder.join("work.pdf");
    fs::write(&path, b"previous contents").unwrap();
    let original = crate::io::file_stamp(&path).unwrap();
    let mut edit = initial("Current contents");
    edit.path = Some(path.clone());
    edit.disk_stamp = Some(original);
    let flags = json!({"ifUnchanged":true,"metricFontNotices":true});
    let result = run(&mut edit, "file.save", flags.clone());
    assert_eq!(result["saved"], true);
    assert!(result["metricFontNotices"].is_array());
    assert!(fs::read(&path).unwrap().starts_with(b"%PDF-"));
    let written = crate::io::file_stamp(&path);
    assert_ne!(written, Some(original));
    assert_eq!(edit.disk_stamp, written);
    assert!(!edit.dirty);
    let external = b"replaced by another process";
    fs::write(&path, external).unwrap();
    run(&mut edit, "text.insert", json!({"text":"new"}));
    let error = edit.run("file.save", &flags).unwrap_err().to_string();
    assert!(error.contains("another program"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), external);
    assert_eq!(edit.disk_stamp, written);
    assert!(edit.dirty);
    fs::remove_dir_all(folder).unwrap();
}
