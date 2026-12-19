use super::*;

#[test]
fn ranges_support_single_and_partial_parts() -> Result<()> {
    assert_eq!(parse_count(" 3 ", 7).unwrap(), 3);
    assert!(parse_count("7", 7).is_err());
    assert!(parse_count("0", 7).is_err());
    assert_eq!(
        split_ranges(7, &SplitBy::PageCount(3)),
        vec![0..3, 3..6, 6..7]
    );
    assert_eq!(parse_pages("3, 1-2", 3).unwrap(), vec![2, 0, 1]);
    assert_eq!(parse_pages("All", 3).unwrap(), vec![0, 1, 2]);
    assert_eq!(
        super::super::custom_ranges("1-2, 3, 4-6", 6)?,
        vec![(1, 2), (3, 3), (4, 6)]
    );
    assert!(super::super::custom_ranges("1-2, 4-6", 6).is_err());
    assert!(super::super::custom_ranges("1-2, 2-6", 6).is_err());
    assert!(super::super::custom_ranges("1-2, 3-5", 6).is_err());
    assert!(super::super::custom_ranges("1-6", 6).is_err());
    Ok(())
}

#[test]
fn validates_filenames_and_refuses_overwrites_during_commit() -> Result<()> {
    assert!(output_name("../outside", "pdf").is_err());
    assert!(output_name("trail {typo}", "pdf").is_err());
    assert_eq!(output_name("trail.PDF", "pdf")?, "trail.PDF");
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("trail.pdf");
    let files = [file("trail.pdf")];
    assert!(StagedOutput::new(folder.path(), &files, std::slice::from_ref(&path)).is_err());
    let mut writer = StagedOutput::new(folder.path(), &files, &[])?;
    writer.stage(b"new output")?;
    fs::write(&path, b"other data")?;
    assert!(writer.finish().is_err());
    assert_eq!(fs::read(&path)?, b"other data");
    assert!(StagedOutput::new(folder.path(), &files, &[]).is_err());
    Ok(())
}

#[test]
fn splitting_21_pages_writes_21_independent_pdf_files() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let files = (1..=21).map(|n| file(format!("Part {n}.pdf"))).collect();
    let output = run_output(
        Plan {
            operation: Operation::Split(
                super::super::SplitPlan::page_count("Test.pdf", 1),
                "Part {part}".into(),
            ),
            files,
        },
        Some(source(21, super::super::OutputKind::Split)?),
        Some(folder.path().to_path_buf()),
        vec![],
        &AtomicBool::new(false),
    )?;
    let CompletedOutput::Disk { path, count } = output else {
        panic!("expected saved files")
    };
    assert_eq!(count, 21);
    let session = document::session();
    for i in 1..=21 {
        let bytes = std::sync::Arc::new(fs::read(path.join(format!("Part {i}.pdf")))?);
        assert_eq!(session.page_count_of("Part.pdf", &bytes)?, 1);
    }
    Ok(())
}

#[test]
fn whitespace_only_text_leaves_no_staged_files() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let output = run_output(
        Plan {
            operation: Operation::Text(vec![0, 0]),
            files: vec![file("Empty.txt")],
        },
        Some(source(1, super::super::OutputKind::Text)?),
        Some(folder.path().to_path_buf()),
        vec![],
        &AtomicBool::new(false),
    );
    assert!(matches!(output, Err(error) if error.to_string().contains("no selectable text")));
    assert!(folder.path().read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn staged_text_keeps_repeated_pages_and_separators() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut session = document::session();
    let pdf = session.create_from_text("Greeting", "Hello")?;
    let id = session.open_new("Greeting.pdf", pdf)?;
    let snapshot = Snapshot::capture(
        &session,
        session.get(id).unwrap(),
        super::super::OutputKind::Text,
    )?;
    run_output(
        Plan {
            operation: Operation::Text(vec![0, 0]),
            files: vec![file("Greeting.txt")],
        },
        Some(snapshot),
        Some(folder.path().to_path_buf()),
        vec![],
        &AtomicBool::new(false),
    )?;
    assert_eq!(
        fs::read_to_string(folder.path().join("Greeting.txt"))?,
        "Hello\n\nHello\n\n"
    );
    Ok(())
}

#[test]
fn png_export_honors_resolution() -> Result<()> {
    let folder = tempfile::tempdir()?;
    run_output(
        Plan {
            operation: Operation::Images(vec![0, 1], 72., super::super::ImageFormat::Png),
            files: vec![file("1.png"), file("2.png")],
        },
        Some(source(2, super::super::OutputKind::Images)?),
        Some(folder.path().to_path_buf()),
        vec![],
        &AtomicBool::new(false),
    )?;
    for n in 1..=2 {
        assert_eq!(
            image::image_dimensions(folder.path().join(format!("{n}.png")))?,
            (612, 792)
        );
    }
    Ok(())
}

#[test]
fn static_copy_preserves_source_fields_and_open_password() -> Result<()> {
    use skaf_pdf_engine::{Edit, FieldValue, NewField, Protection};
    use std::sync::Arc;

    let mut session = document::session();
    let pdf = session.create_blank(612., 792., 1)?;
    let id = session.open_new("Source.pdf", pdf)?;
    let name = "Visitor".to_owned();
    session.apply(
        id,
        Edit::AddField {
            page: 0,
            rect: [20., 20., 180., 42.],
            kind: NewField::Text { multiline: false },
            name: Some(name.clone()),
        },
    )?;
    session.apply(
        id,
        Edit::SetFieldValue {
            name,
            value: FieldValue::Text("Mira".into()),
        },
    )?;
    session.apply(
        id,
        Edit::Protect(Protection {
            open_password: Some("sample-password".into()),
            ..Default::default()
        }),
    )?;
    let doc = session.get(id).unwrap();
    let original = doc.bytes.clone();
    let snapshot = Snapshot::capture(&session, doc, super::super::OutputKind::StaticCopy)?;
    let folder = tempfile::tempdir()?;
    run_output(
        Plan {
            operation: Operation::StaticCopy,
            files: vec![file("Flattened.pdf")],
        },
        Some(snapshot),
        Some(folder.path().to_path_buf()),
        vec![],
        &AtomicBool::new(false),
    )?;
    let flat = Arc::new(fs::read(folder.path().join("Flattened.pdf"))?);
    let mut verify = document::session();
    assert!(
        verify
            .open("Flattened.pdf", None, flat.clone(), None)
            .is_err()
    );
    let flat_id = verify.open("Flattened.pdf", None, flat, Some("sample-password"))?;
    let saved = verify.get(flat_id).unwrap();
    assert!(saved.info.fields.is_empty());
    let source = session.get(id).unwrap();
    assert!(source.info.encrypted);
    assert_eq!(source.info.fields[0].value.as_deref(), Some("Mira"));
    assert!(Arc::ptr_eq(&original, &source.bytes));
    Ok(())
}

#[test]
fn extraction_respects_requested_page_order() -> Result<()> {
    let mut session = document::session();
    let sources = [
        ("Right.pdf".into(), session.create_blank(600., 700., 1)?),
        ("Left.pdf".into(), session.create_blank(500., 700., 1)?),
    ];
    let bytes = session.combine(&sources)?;
    let id = session.open_new("Source.pdf", bytes)?;
    let doc = session.get(id).unwrap();
    let extract = run_output(
        Plan {
            operation: Operation::Extract(vec![1, 0]),
            files: vec![file("Extracted.pdf")],
        },
        Some(Snapshot::capture(
            &session,
            doc,
            super::super::OutputKind::Extract,
        )?),
        None,
        vec![],
        &AtomicBool::new(false),
    )?;
    let CompletedOutput::Tab(name, bytes) = extract else {
        panic!("expected a new tab")
    };
    let extracted = session.open_new(name, bytes)?;
    let doc = session.get(extracted).unwrap();
    assert_eq!(doc.info.pages[0].width, 500.);
    assert_eq!(doc.info.pages[1].width, 600.);
    Ok(())
}

#[test]
fn legacy_encryption_preserves_owner_rights_without_disclosing_credentials() -> Result<()> {
    use skaf_pdf_engine::{Algorithm, Edit, Protection};
    let mut session = document::session();
    let id = session.open_new("Source.pdf", session.create_blank(612., 792., 2)?)?;
    session.apply(
        id,
        Edit::Protect(Protection {
            open_password: Some("open-secret".into()),
            permissions_password: Some("owner-secret".into()),
            algorithm: Algorithm::Aes128,
            ..Default::default()
        }),
    )?;
    let bytes = session.save_bytes(id)?;
    let source = session.open("Source.pdf", None, bytes.clone(), Some("owner-secret"))?;
    let user = session.open("Source.pdf", None, bytes, Some("open-secret"))?;
    let (detached_owner, owned) = session.output_copy_job(source)?()?;
    let (detached_user, restricted) = session.output_copy_job(user)?()?;
    assert!(detached_owner.extract(owned, &[0]).is_ok());
    assert!(detached_user.extract(restricted, &[0]).is_err());
    Ok(())
}
