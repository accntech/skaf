use super::*;

/// #2392: Fill & Sign marks are drawn as displayed on every page rotation, including after save:
/// a checkmark's long stroke rises to the right, and a line runs across.
#[test]
fn fill_sign_marks_are_upright_as_displayed_on_rotated_pages() {
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = rotated_blank(degrees);
        let info = session.get(id).unwrap().info.pages[0].clone();
        // Displayed boxes: a 40 pt checkmark centred at (50, 50), an 80 × 8 pt line at (130, 50).
        for (mark, vx, w, h) in [(FillMark::Check, 50.0, 40.0, 40.0), (FillMark::Line, 130.0, 80.0, 8.0)] {
            let shape = Shape::Mark { rect: displayed_rect(&info, vx, 50.0, w, h), mark };
            session
                .apply(
                    id,
                    Edit::AddAnnotation(NewAnnotation {
                        page: 0,
                        style: Style::default_for(&shape),
                        shape,
                        contents: String::new(),
                        author: "Test".into(),
                    }),
                )
                .unwrap();
        }
        let check = |session: &Session, id: DocId| {
            let rendered = render_page(session, id);
            // Dark pixels in a displayed box, rendered at scale 2.
            let ink = |x0: u32, y0: u32, x1: u32, y1: u32| -> Vec<(u32, u32)> {
                (y0 * 2..y1 * 2)
                    .flat_map(|y| (x0 * 2..x1 * 2).map(move |x| (x, y)))
                    .filter(|&(x, y)| stamp_pixel(&rendered, x, y)[..3].iter().all(|c| *c < 128))
                    .collect()
            };
            let tick = ink(30, 30, 70, 70);
            assert!(!tick.is_empty(), "rotation {degrees}: no checkmark drawn");
            let top = tick.iter().min_by_key(|p| p.1).unwrap();
            let bottom = tick.iter().max_by_key(|p| p.1).unwrap();
            // The long stroke ends at the top right; the short one meets it low, left of centre.
            assert!(top.0 > bottom.0 + 20, "rotation {degrees}: highest ink {top:?} should be right of the lowest {bottom:?}");
            assert!(bottom.0 < 100 && top.0 > 110, "rotation {degrees}: checkmark {bottom:?} .. {top:?} is not upright");
            let line = ink(85, 40, 175, 60);
            assert!(!line.is_empty(), "rotation {degrees}: no line drawn");
            let (x0, x1) = (line.iter().map(|p| p.0).min().unwrap(), line.iter().map(|p| p.0).max().unwrap());
            let (y0, y1) = (line.iter().map(|p| p.1).min().unwrap(), line.iter().map(|p| p.1).max().unwrap());
            assert!((x1 - x0) > 10 * (y1 - y0 + 1), "rotation {degrees}: line {x0}..{x1} x {y0}..{y1} should run across");
        };
        check(&session, id);
        let saved = session.save_bytes(id).unwrap();
        let mut reopened = Session::new().with_clock(|| 1_700_000_000);
        let again = reopened.open("drawing.pdf", None, saved, None).unwrap();
        check(&reopened, again);
    }
}

/// A visible digital signature reads upright as the page is displayed on every page rotation:
/// its picture, alone in the box, shows its quadrants where they are in the image.
#[test]
fn visible_signatures_keep_displayed_orientation_on_rotated_pages() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let picture = image::load_from_memory(&quadrant_png()).unwrap().to_rgba8();
    let graphic = sign::Graphic::Image { width: picture.width(), height: picture.height(), rgba: Arc::new(picture.into_raw()) };
    let bare = sign::Appearance { name: false, date: false, reason: false, location: false, distinguished_name: false, labels: false };
    for degrees in [0, 90, 180, 270] {
        // After the test certificate's start date (2026-10-02).
        let mut session = Session::new().with_clock(|| 1_800_000_000);
        let blank = session.create_blank(200.0, 300.0, 1).unwrap();
        let id = session.open_new("contract.pdf", blank).unwrap();
        session.apply(id, Edit::RotatePages { pages: vec![0], degrees }).unwrap();
        let info = session.get(id).unwrap().info.pages[0].clone();
        // The picture's proportions (2:1) as displayed, centred at (100, 100).
        let rect = displayed_rect(&info, 100.0, 100.0, 80.0, 40.0);
        let opts = SignOptions { page: 0, rect: Some(rect), graphic: Some(graphic.clone()), appearance: bare.clone(), ..SignOptions::default() };
        let signed = session.sign(id, &digital_id, opts).unwrap();
        let reopened = session.open("signed.pdf", None, signed, None).unwrap();
        assert_upright_quadrants(&session, reopened, degrees);
    }
}

#[test]
fn remove_bates_needs_modify_permission_and_re_inspects_content_only() {
    let p = craft_pdf::cos::Permissions { bits: 0, owner: false, revision: 3 };
    assert_eq!(check_permission(&Edit::RemoveBates, &p), Err(EditError::NotPermitted("changes to the document")));
    let p = craft_pdf::cos::Permissions { bits: 8, owner: false, revision: 3 };
    assert_eq!(check_permission(&Edit::RemoveBates, &p), Ok(()));
    assert_eq!(crate::history::scope_of(&Edit::RemoveBates), crate::history::Scope::Content);
}

/// "Any except extracting pages" (#5081) withholds page extraction on every handler revision. At
/// revision 3 and later the preset (bit 4 without bit 11) allows no page changes either; at
/// revision 2, where bit 4 covers assembly, extraction, splitting and being a page source are
/// still refused because copying is withheld.
#[test]
fn extraction_permissions_refuse_any_except_extract_on_every_revision() {
    use craft_pdf::cos::Algorithm::{Aes128, Aes256, Rc4_40, Rc4_128};

    for algorithm in [Rc4_128, Aes128, Aes256] {
        let bytes = protected_with_changes(algorithm, Changes::AnyExceptExtract);
        let doc = craft_pdf::cos::Document::open_with_password(bytes.clone(), None).unwrap();
        let permissions = doc.permissions().unwrap();
        assert!(!permissions.extract_pages(), "{algorithm:?}, /P={:#x}", permissions.bits);
        assert!(!permissions.assemble(), "{algorithm:?}: bit 4 without bit 11 allows no page changes");
    }
    let r2 = protected_with_changes(Rc4_40, Changes::AnyExceptExtract);
    let mut session = Session::new();
    let r2_id = session.open("r2.pdf", None, r2.clone(), None).unwrap();
    let permissions = session.get(r2_id).unwrap().permissions().unwrap();
    assert!(permissions.assemble() && !permissions.extract_pages(), "revision 2, /P={:#x}", permissions.bits);
    assert_eq!(session.extract(r2_id, &[0]), Err(EditError::NotPermitted("extracting pages")));
    assert_eq!(session.split(r2_id, &organize::SplitBy::PageCount(1)), Err(EditError::NotPermitted("splitting the document")));
    assert_eq!(crate::combine_source_check(&r2, None), Err(crate::SourceProblem::NotPermitted));
}

/// "Any except extracting pages" (#5081): Extract, Split and Combine refuse the file without the
/// permissions password and leave it unchanged; Combine takes it with that password.
#[test]
fn extraction_permissions_cover_revision_three_to_six_and_leave_no_partial_output() {
    let bytes = protected_with_changes(craft_pdf::cos::Algorithm::Aes256, Changes::AnyExceptExtract);
    assert_eq!(crate::combine_source_check(&bytes, None), Err(crate::SourceProblem::NotPermitted));
    assert_eq!(crate::combine_source_check(&bytes, Some("boss")), Ok(()));
    let mut restricted = Session::new();
    let id = restricted.open("restricted.pdf", None, bytes.clone(), None).unwrap();
    let before = restricted.get(id).unwrap().bytes.clone();
    assert_eq!(restricted.extract(id, &[0]), Err(EditError::NotPermitted("extracting pages")));
    assert_eq!(restricted.split(id, &organize::SplitBy::PageCount(1)), Err(EditError::NotPermitted("splitting the document")));
    assert_eq!(restricted.split_by_size(id, 1), Err(EditError::NotPermitted("splitting the document")));
    let doc = restricted.get(id).unwrap();
    assert_eq!(doc.info.pages.len(), 2);
    assert!(!doc.dirty);
    assert_eq!(doc.bytes, before, "a refused extraction leaves the source untouched");

    let sources = vec![("restricted.pdf".into(), bytes.clone(), None)];
    assert!(matches!(restricted.combine_unlocked(&sources, &[None]), Err(EditError::Source(_))));
    let combined = restricted.combine_unlocked(&sources, &[Some("boss")]).unwrap();
    assert_eq!(organize::page_count(&craft_pdf::cos::Document::open(combined).unwrap()).unwrap(), 2);
}

/// A file under "Any except extracting pages" (#5081) is refused as an Insert Pages or Replace
/// Pages source for an unprotected document, which is left as it was, with nothing to undo.
#[test]
fn extraction_permissions_refuse_a_restricted_page_source() {
    let bytes = protected_with_changes(craft_pdf::cos::Algorithm::Aes256, Changes::AnyExceptExtract);
    let plain = Arc::new(fixture(1));
    let mut destination = Session::new();
    let dest = destination.open("destination.pdf", None, plain.clone(), None).unwrap();
    let insert = Edit::InsertPagesFrom {
        name: "restricted.pdf".into(),
        bytes: bytes.clone(),
        pages: None,
        at: 1,
        field_conflicts: organize::FieldConflicts::Rename,
    };
    assert!(matches!(destination.apply(dest, insert), Err(EditError::Source(_))));
    assert_eq!(destination.get(dest).unwrap().bytes, plain, "a refused insert leaves the destination untouched");
    assert_eq!(destination.get(dest).unwrap().info.pages.len(), 1);
    assert_eq!(destination.get(dest).unwrap().can_undo(), None);
    assert!(matches!(
        destination.apply(dest, Edit::ReplacePages { pages: vec![0], name: "restricted.pdf".into(), bytes: bytes.clone(), src_pages: vec![0] }),
        Err(EditError::Source(_))
    ));
    assert_eq!(destination.get(dest).unwrap().bytes, plain, "a refused replace leaves the destination untouched");
}

/// Opened with the permissions password, a file under "Any except extracting pages" (#5081) can
/// be extracted from and split.
#[test]
fn extraction_permissions_yield_to_the_owner_password() {
    let bytes = protected_with_changes(craft_pdf::cos::Algorithm::Aes256, Changes::AnyExceptExtract);
    let mut owner = Session::new();
    let owner_id = owner.open("restricted.pdf", None, bytes, Some("boss")).unwrap();
    assert!(owner.get(owner_id).unwrap().permissions().unwrap().extract_pages());
    assert!(owner.extract(owner_id, &[0]).is_ok());
    assert_eq!(owner.split(owner_id, &organize::SplitBy::PageCount(1)).unwrap().len(), 2);
    assert_eq!(owner.split_by_size(owner_id, 1).unwrap().len(), 2);
}

/// A document that allows page changes but not copying, so not page extraction (#5081), takes
/// pages back from a file under exactly its own protection (a cut and paste, or another file
/// made with the same key and `/Encrypt` values), through Insert Pages' file check as well, and
/// through Replace Pages and its check, and keeps the restriction; the same file is refused as a
/// source for an unprotected or a differently protected document.
#[test]
fn pages_under_the_same_protection_are_inserted_without_page_extraction() {
    use craft_pdf::cos::Algorithm::Aes256;

    let bytes = protected_pages(2, Aes256, Changes::Pages, 8);
    let mut same = Session::new();
    let same_id = same.open("same.pdf", None, bytes.clone(), None).unwrap();
    let permissions = same.get(same_id).unwrap().permissions().unwrap();
    assert!(permissions.assemble() && !permissions.extract_pages(), "/P={:#x}", permissions.bits);
    let insert = |name: &str, bytes: &Arc<Vec<u8>>, at| Edit::InsertPagesFrom {
        name: name.into(),
        bytes: bytes.clone(),
        pages: None,
        at,
        field_conflicts: organize::FieldConflicts::Rename,
    };
    // Its own bytes, as Paste inserts them after a cut or copy.
    same.apply(same_id, insert("same.pdf", &bytes, 2)).unwrap();
    assert_eq!(same.get(same_id).unwrap().info.pages.len(), 4);
    assert!(same.get(same_id).unwrap().dirty);

    // A separate file made with the same key and /Encrypt values, and other pages.
    let other = protected_pages(3, Aes256, Changes::Pages, 8);
    let (a, b) = (craft_pdf::cos::Document::open(bytes.clone()).unwrap(), craft_pdf::cos::Document::open(other.clone()).unwrap());
    let (a, b) = (a.security().unwrap(), b.security().unwrap());
    assert!(a.file_key() == b.file_key() && a.dict() == b.dict(), "the two files share their protection");
    assert!(matches!(same.page_count_of("other.pdf", &other), Err(EditError::Source(_))), "a plain page source must allow extraction");
    assert_eq!(same.insert_source(same_id, "other.pdf", &other).map(|(n, _)| n), Ok(3));
    same.apply(same_id, insert("other.pdf", &other, 4)).unwrap();
    // Replace Pages takes them on the same terms.
    let replace = |bytes: &Arc<Vec<u8>>| Edit::ReplacePages { pages: vec![0], name: "other.pdf".into(), bytes: bytes.clone(), src_pages: vec![2] };
    assert_eq!(same.replace_source(same_id, "other.pdf", &other), Ok(3));
    same.apply(same_id, replace(&other)).unwrap();
    assert_eq!(same.get(same_id).unwrap().info.pages.len(), 7);
    let saved = same.save_bytes(same_id).unwrap();
    let reopened = craft_pdf::cos::Document::open_with_password(saved, None).unwrap();
    assert_eq!(organize::page_count(&reopened).unwrap(), 7);
    assert!(!reopened.permissions().unwrap().extract_pages(), "same-protection assembly keeps the extraction restriction");

    // Neither an unprotected document nor one under other protection takes them.
    for destination in [Arc::new(fixture(1)), protected_pages(1, Aes256, Changes::Pages, 9)] {
        let mut session = Session::new();
        let dest = session.open("destination.pdf", None, destination, None).unwrap();
        let before = session.get(dest).unwrap().bytes.clone();
        assert!(matches!(session.insert_source(dest, "same.pdf", &bytes), Err(EditError::Source(_))));
        assert!(matches!(session.apply(dest, insert("same.pdf", &bytes, 1)), Err(EditError::Source(_))));
        assert!(matches!(session.replace_source(dest, "same.pdf", &bytes), Err(EditError::Source(_))));
        assert!(matches!(session.apply(dest, replace(&bytes)), Err(EditError::Source(_))));
        assert_eq!(session.get(dest).unwrap().bytes, before, "a refused insert or replace leaves the destination untouched");
        assert_eq!(session.get(dest).unwrap().info.pages.len(), 1);
    }
}

/// Taking pages out also needs copying (bit 5, #5081): a document that withholds only copying
/// refuses Extract, Split and being a page source, on a revision-2 handler too, whose reserved
/// bit 11 is always set. The owner password still lifts it.
#[test]
fn page_extraction_needs_the_copy_permission_on_every_revision() {
    for algorithm in [craft_pdf::cos::Algorithm::Rc4_40, craft_pdf::cos::Algorithm::Aes256] {
        let mut doc = craft_pdf::cos::Document::open(Arc::new(fixture(2))).unwrap();
        doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
            algorithm,
            user_password: "",
            owner_password: "boss",
            permissions: -1 ^ 0b1_0000, // everything but copying
            encrypt_metadata: true,
            seed: [9; 32],
        })
        .unwrap();
        let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
        let mut s = Session::new();
        let id = s.open("no-copy.pdf", None, bytes.clone(), None).unwrap();
        let permissions = s.get(id).unwrap().permissions().unwrap();
        assert!(permissions.assemble() && !permissions.extract_pages(), "{algorithm:?}");
        assert!(s.get(id).unwrap().allows_assembly() && !s.get(id).unwrap().allows_page_extraction(), "{algorithm:?}");
        assert_eq!(s.extract(id, &[0]), Err(EditError::NotPermitted("extracting pages")), "{algorithm:?}");
        assert_eq!(s.split(id, &organize::SplitBy::PageCount(1)), Err(EditError::NotPermitted("splitting the document")));
        assert_eq!(crate::combine_source_check(&bytes, None), Err(crate::SourceProblem::NotPermitted), "{algorithm:?}");
        assert_eq!(crate::combine_source_check(&bytes, Some("boss")), Ok(()), "{algorithm:?}");
        let owner = s.open("no-copy.pdf", None, bytes, Some("boss")).unwrap();
        assert!(s.extract(owner, &[0]).is_ok(), "{algorithm:?}");
    }
}

#[test]
fn restricted_documents_refuse_changes_unless_opened_by_the_owner() {
    let bytes = protected("", "owner", 0b0100); // print only, no password to open
    let mut s = Session::new();
    let id = s.open("r.pdf", None, bytes.clone(), None).unwrap();
    let d = s.get(id).unwrap();
    assert!(!d.allows_assembly() && !d.allows_modification());
    let summary = d.security_summary().unwrap();
    assert!(!summary.owner && summary.permissions.print() && !summary.permissions.copy());
    assert_eq!(s.apply(id, Edit::DeletePages { pages: vec![0] }), Err(EditError::NotPermitted("page changes")));
    assert_eq!(s.apply(id, Edit::SetInfo { key: "Title".into(), value: "x".into() }), Err(EditError::NotPermitted("changes to the document")));
    assert!(matches!(s.extract(id, &[0]), Err(EditError::NotPermitted(_))));
    assert!(!s.get(id).unwrap().dirty);
    // The owner password lifts the restrictions.
    let oid = s.open("r.pdf", None, bytes, Some("owner")).unwrap();
    assert!(s.get(oid).unwrap().allows_assembly());
    s.apply(oid, Edit::DeletePages { pages: vec![0] }).unwrap();
}

/// Table 22, bit 5: "Copy or otherwise extract text and graphics" (#568). Snapshots, exports and
/// Save Image As are refused, other permissions are untouched, and the owner password lifts it.
#[test]
fn copy_restricted_documents_refuse_extraction_unless_opened_by_the_owner() {
    let bytes = protected("", "owner", -1 ^ 0b1_0000); // everything but copying, no password to open
    let mut s = Session::new();
    let id = s.open("r.pdf", None, bytes.clone(), None).unwrap();
    let d = s.get(id).unwrap();
    assert!(!d.allows_copying());
    assert!(d.allows_printing() && d.allows_modification() && d.allows_assembly(), "only copying is withheld");
    assert_eq!(d.check_copying(), Err(EditError::NotPermitted("copying text and images")));
    assert!(d.page_image_file(0, 0).unwrap_err().contains("don't allow copying"));
    assert!(matches!(d.export_office(compare::OfficeFormat::Docx), Err(compare::OfficeExportError::Pdf(EditError::NotPermitted(_)))));
    let extracting = [
        "edit.snapshot",
        "export.image",
        "export.text",
        "export.docx",
        "export.pptx",
        "export.html",
        "export.rtf",
        "export.markdown",
        "export.all_images",
    ];
    let enabled = |s: &Session, id, c| commands::is_enabled(commands::command(c).unwrap(), s, Some(id));
    for c in extracting {
        assert!(!enabled(&s, id, c), "{c} is disabled");
    }
    assert!(enabled(&s, id, "edit.find") && enabled(&s, id, "a11y.check"), "searching and accessibility don't copy");
    assert!(s.get(id).unwrap().autotag_preview(0).is_ok(), "like a11y.check, the auto-tag preview is allowed");
    let oid = s.open("r.pdf", None, bytes, Some("owner")).unwrap();
    assert!(s.get(oid).unwrap().allows_copying());
    assert!(extracting.iter().all(|c| enabled(&s, oid, c)));
    // Comparing reads both documents' text out, into the result, the report and the comments.
    let refused = || Err(EditError::NotPermitted("copying text and images"));
    assert_eq!((s.compare(id, oid).map(|_| ()), s.compare(oid, id).map(|_| ())), (refused(), refused()));
    assert_eq!(s.compare_report(oid, id).map(|_| ()), refused());
    assert!(s.compare(oid, oid).is_ok());
    assert_eq!(s.mark_differences(id, oid).map(|_| ()), refused());
    // The comment summary copies comment text out like the exports do.
    assert_eq!(s.summarize_comments(id, SummarySort::Page).map(|_| ()), refused());
    // Unencrypted documents allow everything.
    let (s, plain) = session_with(1);
    assert!(s.get(plain).unwrap().check_copying().is_ok() && extracting.iter().all(|c| enabled(&s, plain, c)));
}

/// Table 22, bit 3 (#2669): a document that forbids printing disables Print up front instead
/// of refusing once the dialog is confirmed. Low-resolution printing (bit 3 on, bit 12 off) is
/// still printing, and the owner password lifts the restriction.
#[test]
fn print_restricted_documents_disable_print_unless_opened_by_the_owner() {
    let enabled = |s: &Session, id, c| commands::is_enabled(commands::command(c).unwrap(), s, Some(id));
    let bytes = protected("", "owner", -1 ^ 0b100);
    let mut s = Session::new();
    let id = s.open("r.pdf", None, bytes.clone(), None).unwrap();
    assert!(!s.get(id).unwrap().allows_printing());
    assert!(!enabled(&s, id, "print.dialog"));
    assert!(enabled(&s, id, "export.text"), "only printing is withheld");
    let oid = s.open("r.pdf", None, bytes, Some("owner")).unwrap();
    assert!(enabled(&s, oid, "print.dialog"), "the owner may print");
    let low = s.open("low.pdf", None, protected("", "owner", -1 ^ (1 << 11)), None).unwrap();
    assert!(enabled(&s, low, "print.dialog"), "low-resolution printing is printing");
}

#[test]
fn remove_security_from_a_file_with_its_encrypt_dictionary_in_the_trailer() {
    // MuPDF writes /Encrypt inline in the trailer rather than as an object (#2661).
    let mut doc = craft_pdf::cos::Document::open_with_password(protected("user", "owner", -1), Some("owner")).unwrap();
    let r = doc.trailer().reference(b"Encrypt").unwrap();
    let dict = doc.get(r).as_dict().cloned().unwrap();
    doc.trailer_mut().set(b"Encrypt".to_vec(), craft_pdf::cos::Object::Dict(dict));
    let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
    let mut s = Session::new();
    let id = s.open("m.pdf", None, bytes, Some("owner")).unwrap();
    s.apply(id, Edit::RemoveProtection).unwrap();
    assert!(!s.get(id).unwrap().info.encrypted);
    let plain = s.save_bytes(id).unwrap();
    assert!(craft_pdf::cos::Document::open(plain).unwrap().security().is_none(), "security removed");
}

#[test]
fn combining_protected_files_is_refused_clearly() {
    let s = Session::new();
    let err = s.combine(&[("a.pdf".into(), protected("pw", "o", -1)), ("b.pdf".into(), Arc::new(fixture(1)))]).unwrap_err();
    assert_eq!(err, EditError::Source("a.pdf: it is password-protected".into()));
    let err = s.combine(&[("c.pdf".into(), protected("", "o", 0b0100))]).unwrap_err();
    assert!(matches!(err, EditError::Source(m) if m.contains("don't allow copying pages")));
}

#[test]
fn owner_password_of_older_revisions_opens_the_viewer_too() {
    for alg in [craft_pdf::cos::Algorithm::Rc4_128, craft_pdf::cos::Algorithm::Aes128] {
        let mut doc = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
        doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
            algorithm: alg,
            user_password: "u",
            owner_password: "o",
            permissions: 0,
            encrypt_metadata: true,
            seed: [1; 32],
        })
        .unwrap();
        let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
        let mut s = Session::new();
        let id = s.open("x.pdf", None, bytes, Some("o")).unwrap_or_else(|e| panic!("{alg:?}: {e}"));
        let d = s.get(id).unwrap();
        assert!(d.security_summary().unwrap().owner && d.allows_modification(), "{alg:?}");
        assert_eq!(page_texts(&s, id), ["Page 1"], "{alg:?}: the renderer reads it");
    }
}

/// Render paths outside a session (the CLI's `info`, `text`, `render`) get the password the
/// renderer takes: the recovered user password for an R2–R4 owner password, else as given.
#[test]
fn render_password_for_recovers_the_user_password_of_older_revisions() {
    for alg in
        [craft_pdf::cos::Algorithm::Rc4_40, craft_pdf::cos::Algorithm::Rc4_128, craft_pdf::cos::Algorithm::Aes128, craft_pdf::cos::Algorithm::Aes256]
    {
        let mut doc = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
        doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
            algorithm: alg,
            user_password: "u",
            owner_password: "o",
            permissions: 0,
            encrypt_metadata: true,
            seed: [1; 32],
        })
        .unwrap();
        let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
        let owner = crate::render_password_for(bytes.clone(), Some("o"));
        let expected = if alg == craft_pdf::cos::Algorithm::Aes256 { "o" } else { "u" };
        assert_eq!(owner.as_deref(), Some(expected), "{alg:?}");
        assert!(render::inspect(bytes.clone(), owner.as_deref()).is_ok(), "{alg:?}: the renderer opens it");
        assert_eq!(crate::render_password_for(bytes.clone(), Some("u")).as_deref(), Some("u"), "{alg:?}");
        assert_eq!(crate::render_password_for(bytes.clone(), Some("wrong")).as_deref(), Some("wrong"), "{alg:?}");
        assert_eq!(crate::render_password_for(bytes, None), None, "{alg:?}");
    }
}

#[test]
fn saving_a_password_protected_document_rebases_on_it() {
    let bytes = protected("pw", "owner", -1);
    let mut s = Session::new();
    let id = s.open("x.pdf", None, bytes, Some("pw")).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved.clone(), None).expect("rebases on the encrypted file");
    assert!(!s.get(id).unwrap().dirty);
    s.apply(id, Edit::RotatePages { pages: vec![1], degrees: 90 }).unwrap();
    let again = s.save_bytes(id).unwrap();
    assert_eq!(&again[..saved.len()], &saved[..], "the next save appends");
}

#[test]
fn permissions_password_restricts_others_but_not_this_session() {
    let (mut s, id) = session_with(1);
    let p = Protection { printing: Printing::Low, changes: Changes::CommentFillSign, copy: false, ..protection(None, Some("boss")) };
    s.apply(id, Edit::Protect(p.clone())).unwrap();
    assert!(s.get(id).unwrap().allows_modification(), "the author keeps full rights");
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved.clone(), None).unwrap();
    assert!(s.get(id).unwrap().allows_modification(), "…also after saving (re-opened as owner)");
    // Someone else opens it without a password: restricted as chosen.
    let mut s2 = Session::new();
    let id2 = s2.open("r.pdf", None, saved.clone(), None).unwrap();
    let perm = s2.get(id2).unwrap().permissions().unwrap();
    assert!(perm.print() && !perm.print_high_quality() && perm.annotate() && perm.fill_forms() && !perm.copy() && !perm.modify());
    assert!(perm.extract_for_accessibility());
    assert!(!s2.get(id2).unwrap().allows_security_change());
    assert_eq!(s2.apply(id2, Edit::RemoveProtection), Err(EditError::NotPermitted("changing security")));
    assert!(s2.get(id2).unwrap().allows_annotation(), "commenting was allowed");
    // The owner password lifts everything.
    let id3 = s2.open("r.pdf", None, saved, Some("boss")).unwrap();
    assert!(s2.get(id3).unwrap().allows_security_change());
}

/// Converting to PDF/A takes the encryption off (PDF/A forbids it), so on an encrypted document
/// it needs the same rights as removing security, not just the right to make changes (#3921).
#[test]
fn convert_to_pdfa_needs_the_owners_rights_on_an_encrypted_document() {
    let pdfa = || Edit::ConvertPdfA { level: preflight::Level::A2b };
    let refused = Err(EditError::NotPermitted("removing the encryption, which PDF/A forbids"));
    // Changes allowed; printing (bit 3) and copying (bit 5) withheld.
    let bytes = protected("pw", "owner", !((1 << 2) | (1 << 4)));
    let mut s = Session::new();
    let id = s.open("x.pdf", None, bytes.clone(), Some("pw")).unwrap();
    assert!(s.get(id).unwrap().allows_modification());
    assert_eq!(s.apply(id, pdfa()), refused);
    // Nor inside a batch.
    let batch = Edit::Batch { label: "x".into(), edits: vec![Edit::RotatePages { pages: vec![0], degrees: 90 }, pdfa()] };
    assert_eq!(s.apply(id, batch), refused);
    // Nothing was applied: no undo step, and saving gives back the encrypted original.
    assert!(s.get(id).unwrap().can_undo().is_none());
    assert_eq!(s.save_bytes(id).unwrap().as_slice(), bytes.as_slice());
    // The owner's password allows it, and the result is no longer encrypted.
    let id2 = s.open("x.pdf", None, bytes, Some("owner")).unwrap();
    s.apply(id2, pdfa()).unwrap();
    let saved = s.save_bytes(id2).unwrap();
    assert!(craft_pdf::cos::Document::open(saved).unwrap().trailer().get(b"Encrypt").is_none());
    // An unencrypted document needs nothing more.
    let (mut s, id) = session_with(1);
    s.apply(id, pdfa()).unwrap();
}

#[test]
fn passwords_that_encryption_would_make_empty_or_equal_are_refused() {
    use craft_pdf::cos::Algorithm::{Aes128, Rc4_128};
    use craft_pdf::cos::Auth::{Owner, User};
    let empty = "passwords can't be empty or made only of characters that passwords ignore, such as soft hyphens";
    let same = "the open password and the permissions password must be different (PDF readers treat these two as the same password)";
    // AES-256 keys on the SASLprep form of a password (soft hyphens dropped, then NFKC), RC4 and
    // AES-128 on its first 32 bytes. Written as typed, these would make a file that opens
    // without a password, or whose open password lifts the restrictions.
    let (a31, a32) = ("a".repeat(31), "a".repeat(32));
    let (long1, long2) = (format!("{a32}1"), format!("{a32}2"));
    // The 32-byte padding starts with "(": 31 characters and the same followed by "(" are one key.
    let padded = format!("{a31}(");
    let cases = [
        ("soft hyphen open password", protection(Some("\u{AD}"), None), empty),
        ("soft hyphen permissions password", protection(None, Some("\u{AD}")), empty),
        ("soft hyphen permissions password beside an open one", protection(Some("0"), Some("\u{AD}")), empty),
        ("fullwidth A, then A", protection(Some("\u{FF21}"), Some("A")), same),
        ("A, then fullwidth A", protection(Some("A"), Some("\u{FF21}")), same),
        ("fi ligature, then fi", protection(Some("\u{FB01}"), Some("fi")), same),
        ("fi, then fi ligature", protection(Some("fi"), Some("\u{FB01}")), same),
        ("RC4-128, same first 32 bytes", Protection { algorithm: Rc4_128, ..protection(Some(&long1), Some(&long2)) }, same),
        ("AES-128, same first 32 bytes", Protection { algorithm: Aes128, ..protection(Some(&long1), Some(&long2)) }, same),
        ("RC4-128, same once padded", Protection { algorithm: Rc4_128, ..protection(Some(&a31), Some(&padded)) }, same),
        ("AES-128, same once padded", Protection { algorithm: Aes128, ..protection(Some(&a31), Some(&padded)) }, same),
    ];
    let got: Vec<_> = cases.iter().map(|(case, p, _)| (*case, protect_and_reopen(p))).collect();
    let want: Vec<_> = cases.iter().map(|(case, _, message)| (*case, (Err(EditError::Protection(message.to_string())), None))).collect();
    assert_eq!(got, want, "each is refused, so no file is written");
    // Passwords that are empty or equal as typed keep their messages.
    let (mut s, id) = session_with(1);
    assert_eq!(s.apply(id, Edit::Protect(protection(Some(""), None))), Err(EditError::Protection("passwords can't be empty".into())));
    assert_eq!(
        s.apply(id, Edit::Protect(protection(Some("same"), Some("same")))),
        Err(EditError::Protection("the open password and the permissions password must be different".into()))
    );
    // Passwords that stay different are fine: only the permissions password gives owner rights.
    let distinct = [
        protection(Some("A"), Some("\u{FF21}\u{FF22}")),
        Protection { algorithm: Rc4_128, ..protection(Some(&format!("1{a32}")), Some(&format!("2{a32}"))) },
        Protection { algorithm: Aes128, ..protection(Some(&format!("1{a32}")), Some(&format!("2{a32}"))) },
    ];
    for p in &distinct {
        assert_eq!(protect_and_reopen(p), (Ok(()), Some([None, Some(User), Some(Owner)])), "{:?}", p.algorithm);
    }
}

#[test]
fn fresh_sessions_protecting_identical_documents_produce_different_salts() {
    // Characterization only: two sessions' salts differ. A per-call RandomState already did
    // that before Protect drew from the platform CSPRNG, so this does not prove the source.
    // `protect_fails_closed_when_randomness_is_unavailable` is the guard. It does not compile
    // against a Protect with no CSPRNG hook, and it fails closed when that hook errors or
    // returns zeros. Comparing the stored function with `getrandom::fill` is not reliable:
    // one function can have different addresses in different codegen units.
    let raw = Arc::new(fixture(1));
    let encrypt_bytes = |saved: Arc<Vec<u8>>, key: &[u8]| -> Vec<u8> {
        let doc = craft_pdf::cos::Document::open_with_password(saved, Some("secret")).unwrap();
        let enc = doc.trailer().get(b"Encrypt").map(|o| doc.resolve(o)).unwrap();
        enc.as_dict().unwrap().get(key).map(|o| doc.resolve(o)).unwrap().as_string().unwrap().bytes.clone()
    };
    let protect_once = |p: Protection| -> Arc<Vec<u8>> {
        let mut s = Session::new();
        let id = s.open("same.pdf", None, raw.clone(), None).unwrap();
        s.apply(id, Edit::Protect(p)).unwrap();
        s.save_bytes(id).unwrap()
    };
    let a = protect_once(protection(Some("secret"), None));
    let b = protect_once(protection(Some("secret"), None));
    let (u_a, u_b) = (encrypt_bytes(a.clone(), b"U"), encrypt_bytes(b.clone(), b"U"));
    let (o_a, o_b) = (encrypt_bytes(a.clone(), b"O"), encrypt_bytes(b.clone(), b"O"));
    let (ue_a, ue_b) = (encrypt_bytes(a.clone(), b"UE"), encrypt_bytes(b.clone(), b"UE"));
    let (oe_a, oe_b) = (encrypt_bytes(a, b"OE"), encrypt_bytes(b, b"OE"));
    assert_eq!((u_a.len(), u_b.len(), o_a.len(), o_b.len()), (48, 48, 48, 48));
    assert_ne!(&u_a[32..48], &u_b[32..48], "user validation and key salts must differ across fresh sessions");
    assert_ne!(&o_a[32..48], &o_b[32..48], "owner validation and key salts must differ across fresh sessions");
    assert_ne!(ue_a, ue_b, "wrapped user file keys must differ across fresh sessions");
    assert_ne!(oe_a, oe_b, "wrapped owner file keys must differ across fresh sessions");

    // Generated owner passwords in R4 (AES-128) must also come from CSPRNG entropy, even when the
    // document already carries a fixed /ID and only an open password is set.
    let mut with_id = craft_pdf::cos::Document::open(raw).unwrap();
    let fixed_id = craft_pdf::cos::Object::String(craft_pdf::cos::PdfString { bytes: b"0123456789abcdef".to_vec(), hex: true });
    with_id.trailer_mut().set(b"ID".to_vec(), craft_pdf::cos::Object::Array(vec![fixed_id.clone(), fixed_id]));
    let raw_with_id = Arc::new(craft_pdf::cos::write_full(&with_id, &Default::default()).unwrap());
    let protect_r4 = || -> Vec<u8> {
        let mut s = Session::new();
        let id = s.open("same.pdf", None, raw_with_id.clone(), None).unwrap();
        let p = Protection { algorithm: craft_pdf::cos::Algorithm::Aes128, ..protection(Some("secret"), None) };
        s.apply(id, Edit::Protect(p)).unwrap();
        encrypt_bytes(s.save_bytes(id).unwrap(), b"O")
    };
    assert_ne!(protect_r4(), protect_r4(), "generated owner passwords must differ across fresh sessions");
}

#[test]
fn protect_fails_closed_when_randomness_is_unavailable() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn fail_rng(_: &mut [u8]) -> Result<(), getrandom::Error> {
        Err(getrandom::Error::UNSUPPORTED)
    }
    fn zero_rng(out: &mut [u8]) -> Result<(), getrandom::Error> {
        out.fill(0);
        Ok(())
    }
    fn fail_second_rng(out: &mut [u8]) -> Result<(), getrandom::Error> {
        if CALLS.fetch_add(1, Ordering::SeqCst) == 0 {
            out.fill(0xA5);
            Ok(())
        } else {
            Err(getrandom::Error::UNSUPPORTED)
        }
    }
    CALLS.store(0, Ordering::SeqCst);
    for rng in [fail_rng, zero_rng, fail_second_rng] {
        let mut doc = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
        let mut cx = EditCtx::new(None, 0);
        cx.rng = rng;
        let err = run_edit(&mut doc, &Edit::Protect(protection(Some("secret"), None)), &mut cx);
        assert!(matches!(err, Err(EditError::Protection(_))), "Protect must fail closed when CSPRNG fails: {err:?}");
        assert!(doc.output_handler().is_none(), "document must stay unprotected when CSPRNG fails");
    }
}

/// #3943 review: recording a save rebases editing on the saved file, which carries no Password
/// value; the typed value stays in the open document all the same, and a later save still omits it.
#[test]
fn a_typed_password_value_survives_save_and_mark_saved() {
    let fixture = String::from_utf8(form_fixture()).unwrap().replace("/T (name)", "/T (name) /Ff 8192");
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, Arc::new(fixture.into_bytes()), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "name".into(), value: FieldValue::Text("hunter2".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, Some("saved.pdf".into())).unwrap();
    let value = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "name").unwrap().value.clone();
    assert_eq!(value(&s), ["hunter2"], "the open document keeps the value after Save");
    assert!(!s.get(id).unwrap().dirty, "restoring it is not an unsaved change");
    assert!(!appears_in_pdf(&s.save_bytes(id).unwrap(), "hunter2"), "the next save still omits it");
}

/// A later signature draws nothing and leaves the flag: either would be a change to what the
/// first signature covers.
#[test]
fn a_later_signature_leaves_need_appearances_forms_alone() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("form.pdf", None, Arc::new(need_appearances_form()), None).unwrap();
    let first = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    // The flag set again after the first signature, and `name` back to its empty placeholder.
    let mut cos = craft_pdf::cos::Document::open(first).unwrap();
    let root = cos.root().unwrap();
    cos.update_dict(root, |c| {
        if let Some(craft_pdf::cos::Object::Dict(af)) = c.get_mut(b"AcroForm") {
            af.set(b"NeedAppearances".to_vec(), craft_pdf::cos::Object::Bool(true));
        }
    })
    .unwrap();
    let placeholder = cos.add(craft_pdf::cos::Object::Stream(craft_pdf::cos::Stream::from_raw(Default::default(), b"/Tx BMC EMC".to_vec())));
    cos.update_dict(craft_pdf::cos::ObjRef::new(4, 0), |w| {
        let mut ap = craft_pdf::cos::Dict::new();
        ap.set(b"N".to_vec(), craft_pdf::cos::Object::Ref(placeholder));
        w.set(b"AP".to_vec(), craft_pdf::cos::Object::Dict(ap));
    })
    .unwrap();
    let flagged =
        Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions { object_streams: false, ..Default::default() }).unwrap());
    let id = s.open("flagged.pdf", None, flagged.clone(), None).unwrap();
    let second = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    let (before, after) = (craft_pdf::cos::Document::open(flagged).unwrap(), craft_pdf::cos::Document::open(second.clone()).unwrap());
    assert!(::forms::need_appearances(&after));
    let widget = |d: &craft_pdf::cos::Document| d.get(craft_pdf::cos::ObjRef::new(4, 0));
    assert_eq!(widget(&after), widget(&before));
    assert_eq!(normal_appearance(&after, 4), "/Tx BMC EMC");
    s.mark_signed(id, second, None).unwrap();
    assert_eq!(s.get(id).unwrap().signatures.iter().filter(|x| x.signed).count(), 2);
}

/// #2539 review: Apply redactions tells the caller where the removed text is still held that
/// it leaves as it is (here a bookmark title), and the next edit, or an undo, forgets it.
#[test]
fn applied_redactions_report_a_bookmark_that_still_holds_the_removed_text() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let page = one_line_page("/Font << /F1 4 0 R >>", "BT /F1 10 Tf 20 150 Td (Codename BLUEFIN report) Tj ET");
    let id = s.open("bookmark.pdf", None, Arc::new(page), None).unwrap();
    s.apply(id, Edit::AddBookmark { parent: vec![], index: 0, title: "Bluefin plans".into(), page: 0, left: None, top: None }).unwrap();
    s.apply(id, Edit::AddBookmark { parent: vec![], index: 1, title: "Annual figures".into(), page: 0, left: None, top: None }).unwrap();
    mark_shown_text(&mut s, id, "BLUEFIN");
    assert_eq!(s.get(id).unwrap().redaction_elsewhere(), None, "only applying redactions reports it");
    s.apply(id, Edit::ApplyRedactions { pages: None }).unwrap();
    let found = s.get(id).unwrap().redaction_elsewhere().expect("applying reports what it left");
    assert_eq!(found, crate::RedactionElsewhere { bookmarks: 1, ..Default::default() });
    // One of the edit notices, so tools and the interface say it with the others.
    let said: Vec<String> = s.get(id).unwrap().edit_notices.iter().map(ToString::to_string).collect();
    assert_eq!(said, ["the redacted text also appears in 1 bookmark title, which redaction doesn't change (Remove hidden information removes them)"]);
    assert_eq!(outline_titles(&s.get(id).unwrap().info.outline), ["Bluefin plans→1", "Annual figures→1"], "the bookmark is reported, not changed");
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().redaction_elsewhere(), None, "an undo forgets it");
}

/// #2539 review: applying redactions that remove the document's XMP packet, which named the
/// redacted word and said the file conforms to PDF/A-2b, writes the identification back and
/// says so; tools list it with the other edit notices, and an undo forgets it.
#[test]
fn applied_redactions_report_the_pdfa_identification_written_back() {
    let xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="2" pdfaid:conformance="B"/><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Bluefin report</dc:title></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
    let body = "BT /F1 10 Tf 20 150 Td (Codename BLUEFIN report) Tj ET";
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R /Metadata 6 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 300] >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
        format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len()),
        format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream", xmp.len()),
    ];
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("pdfa.pdf", None, Arc::new(pdf_of(&objs)), None).unwrap();
    mark_shown_text(&mut s, id, "BLUEFIN");
    s.apply(id, Edit::ApplyRedactions { pages: None }).unwrap();
    let kept = crate::RedactionIdentification { pdfa: crate::RedactionClaim::Kept, pdfua: crate::RedactionClaim::None };
    assert_eq!(s.get(id).unwrap().redaction_identification(), Some(kept));
    let said: Vec<String> = s.get(id).unwrap().edit_notices.iter().map(ToString::to_string).collect();
    assert_eq!(said, ["the document's XMP metadata held the redacted text and was removed; its PDF/A identification was written back on its own"]);
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().redaction_identification(), None, "an undo forgets it");
}

/// A word drawn as outlines reads through its /ActualText. A mark over part of it applies (the
/// outlines are clipped), and the name that would still read the whole word is gone from the page
/// and from the saved file.
#[test]
fn a_word_drawn_as_outlines_is_redacted_with_its_name() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let page = one_line_page("", "/Span <</ActualText (SECRET42)>> BDC 20 150 m 140 150 l 140 170 l 20 170 l h f EMC");
    let id = s.open("outlines.pdf", None, Arc::new(page), None).unwrap();
    assert_eq!(page_texts(&s, id), ["SECRET42"]);
    let shape = Shape::Redact { quads: vec![annot::rect_quad([10.0, 140.0, 90.0, 180.0])], overlay: String::new(), look: Default::default() };
    let mark =
        Edit::AddAnnotation(NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: String::new(), author: "Ada".into() });
    s.apply(id, mark).unwrap();
    s.apply(id, Edit::ApplyRedactions { pages: None }).unwrap();
    assert_eq!(page_texts(&s, id), [""]);
    let saved = s.save_bytes(id).unwrap();
    assert!(!saved.windows(b"SECRET42".len()).any(|w| w == b"SECRET42"), "the name is not left in the file");
}

#[test]
fn redaction_marks_apply_for_good_and_undo() {
    let (mut s, id) = session_with(2);
    // "Page 1" at 24 pt from x 20: the "1" starts near x 82.7 (Helvetica widths).
    let shape = Shape::Redact { quads: vec![annot::rect_quad([80.0, 140.0, 100.0, 180.0])], overlay: String::new(), look: Default::default() };
    let mark =
        Edit::AddAnnotation(NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: String::new(), author: "Ada".into() });
    s.apply(id, mark).unwrap();
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add redaction mark"));
    assert_eq!(s.get(id).unwrap().redaction_marks(), 1);
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2"], "marking alone changes nothing");
    s.apply(id, Edit::ApplyRedactions { pages: None }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!((d.can_undo(), d.redaction_marks()), (Some("Apply redactions"), 0));
    // An independent extractor (the renderer's) no longer finds the "1".
    assert_eq!(page_texts(&s, id), ["Page", "Page 2"]);
    let saved = s.save_bytes(id).unwrap();
    assert!(!saved.windows(8).any(|w| w == b"(Page 1)"), "a full rewrite: the old revision is gone");
    assert!(saved.windows(8).any(|w| w == b"(Page 2)"));
    let mut s2 = Session::new();
    let id2 = s2.open("r.pdf", None, saved, None).unwrap();
    assert_eq!(page_texts(&s2, id2), ["Page", "Page 2"]);
    s.undo(id).unwrap();
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2"]);
    assert_eq!(s.apply(id, Edit::ClearRedactions).map(|_| s.get(id).unwrap().redaction_marks()), Ok(0));
    assert!(matches!(s.apply(id, Edit::ApplyRedactions { pages: None }), Err(EditError::Redact(_))));
}

/// Marks removed before they are applied, all at once or one by one, are not saved, nor are
/// replies to them: the file would otherwise record where they were, their overlay text and who
/// made them, and the page is left as it was.
#[test]
fn removed_redaction_marks_are_not_saved() {
    for clear in [true, false] {
        let (mut s, id) = session_with(1);
        mark_with_reply(&mut s, id);
        let removal = if clear { Edit::ClearRedactions } else { Edit::DeleteAnnotation { page: 0, index: 0 } };
        s.apply(id, removal).unwrap();
        assert_eq!(s.get(id).unwrap().redaction_marks(), 0);
        let saved = s.save_bytes(id).unwrap();
        for trace in MARK_TRACES {
            assert!(!saved.windows(trace.len()).any(|w| w == trace.as_bytes()), "clear: {clear}, {trace:?}");
        }
        let mut reopened = Session::new();
        let back = reopened.open("saved.pdf", None, saved.clone(), None).unwrap();
        assert_eq!(page_texts(&reopened, back), ["Page 1"]);
        let page = model::pages(&reopened.get(back).unwrap().editor.as_ref().unwrap().cos).swap_remove(0);
        assert!(!page.dict.contains(b"Annots"), "clear: {clear}");

        // Undo past that save brings the mark back, under the number the saved file left free.
        s.mark_saved(id, saved, None).unwrap();
        s.undo(id).unwrap();
        let again = s.save_bytes(id).unwrap();
        let mut reopened = Session::new();
        let back = reopened.open("again.pdf", None, again.clone(), None).unwrap();
        let d = reopened.get(back).unwrap();
        assert!(d.info.warnings.is_empty() && d.editor.as_ref().unwrap().cos.repair_log().is_empty(), "{:?}", d.info.warnings);
        assert_eq!(d.redaction_marks(), 1, "clear: {clear}");
        let marks = redact::marks(&d.editor.as_ref().unwrap().cos);
        assert_eq!(marks.first().map(|m| m.overlay.as_str()), Some("MARKED OVERLAY"));
    }
}

/// Removed marks are not in a signed file either, nor in one with revocation evidence embedded:
/// no later save could take them out of those.
#[test]
fn removed_redaction_marks_are_not_signed() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(1)), None).unwrap();
    mark_with_reply(&mut s, id);
    s.apply(id, Edit::ClearRedactions).unwrap();
    let signed = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    let evidence = sign::dss::Evidence { certs: vec![digital_id.certificate.raw.clone()], ocsps: Vec::new(), crls: Vec::new() };
    let ltv = s.embed_ltv(id, &evidence).unwrap();
    for (what, out) in [("signed", signed), ("LTV", ltv)] {
        for trace in MARK_TRACES {
            assert!(!out.windows(trace.len()).any(|w| w == trace.as_bytes()), "{what}: {trace:?}");
        }
    }
}

#[test]
fn oversized_redaction_overlay_preserves_the_document_and_undo() {
    let (mut s, id) = session_with(1);
    let shape = Shape::Redact {
        quads: vec![annot::rect_quad([0.0, 0.0, 16000.0, 1600.0])],
        overlay: "X".into(),
        look: annot::OverlayLook { size: 2.0, repeat: true, ..Default::default() },
    };
    s.apply(
        id,
        Edit::AddAnnotation(NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: String::new(), author: "Tester".into() }),
    )
    .unwrap();
    let before = s.get(id).unwrap().bytes.clone();
    assert!(matches!(s.apply(id, Edit::ApplyRedactions { pages: None }), Err(EditError::Redact(redact::RedactError::OverlayLimit))));
    let doc = s.get(id).unwrap();
    assert_eq!(doc.bytes, before);
    assert_eq!(doc.redaction_marks(), 1);
    assert_eq!(doc.can_undo(), Some("Add redaction mark"));
    assert_eq!(page_texts(&s, id), ["Page 1"]);
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().redaction_marks(), 0);
    assert_eq!(page_texts(&s, id), ["Page 1"]);
}

#[test]
fn flattening_fill_and_sign_does_nothing_when_there_are_none() {
    let (mut s, id) = session_with(1);
    s.apply(id, fill_item(Shape::TextMarkup { kind: Markup::Highlight, quads: vec![[20.0, 200.0, 80.0, 200.0, 20.0, 190.0, 80.0, 190.0]] }, "keep"))
        .unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    assert!(!s.get(id).unwrap().dirty);
    s.apply(id, Edit::FlattenFillSign).unwrap();
    assert!(!s.get(id).unwrap().dirty, "nothing was baked in, so the document stays saved");
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add highlight"), "no undo step for a flatten that changed nothing");
    assert_eq!(comment_text(&s, id), ["keep"]);
}

#[test]
fn flattening_fill_and_sign_is_refused_without_permission_to_change() {
    let (mut s, id) = session_with(1);
    s.apply(id, fill_item(Shape::Typewriter { rect: [20.0, 200.0, 120.0, 220.0], font_size: 10.0 }, "Hello")).unwrap();
    let p = Protection { printing: Printing::Low, changes: Changes::CommentFillSign, copy: false, ..protection(None, Some("boss")) };
    s.apply(id, Edit::Protect(p)).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let mut other = Session::new();
    let id2 = other.open("locked.pdf", None, saved, None).unwrap();
    let before = other.get(id2).unwrap().bytes.clone();
    assert_eq!(other.apply(id2, Edit::FlattenFillSign), Err(EditError::NotPermitted("changes to the document")));
    assert_eq!(other.get(id2).unwrap().bytes, before);
    assert!(!other.get(id2).unwrap().dirty);
    assert!(comment_text(&other, id2).contains(&"Hello".to_string()));
}

#[test]
fn flattening_fill_and_sign_on_a_signed_file_stays_incremental() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(1)), None).unwrap();
    let opts = SignOptions { page: 0, rect: Some([20.0, 20.0, 160.0, 50.0]), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    s.mark_signed(id, signed.clone(), None).unwrap();
    s.apply(id, fill_item(Shape::Typewriter { rect: [20.0, 200.0, 120.0, 220.0], font_size: 10.0 }, "Hello")).unwrap();
    s.apply(id, Edit::FlattenFillSign).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert!(saved.starts_with(signed.as_ref()), "the signature's bytes stay an incremental update");
    assert!(!comment_text(&s, id).contains(&"Hello".to_string()));
}

#[test]
fn flattening_fill_and_sign_reopens_an_encrypted_file() {
    let (mut s, id) = session_with(1);
    s.apply(id, fill_item(Shape::Typewriter { rect: [20.0, 200.0, 120.0, 220.0], font_size: 10.0 }, "Hello")).unwrap();
    s.apply(id, Edit::Protect(protection(Some("secret"), None))).unwrap();
    s.apply(id, Edit::FlattenFillSign).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let mut again = Session::new();
    assert!(again.open("p.pdf", None, saved.clone(), None).is_err());
    let id2 = again.open("p.pdf", None, saved, Some("secret")).unwrap();
    assert!(!comment_text(&again, id2).contains(&"Hello".to_string()));
}

#[test]
fn signed_pages_render_trust_save_and_reopen() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(1)), None).unwrap();
    let opts = SignOptions { page: 0, rect: Some([20.0, 20.0, 180.0, 60.0]), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    // The signed bytes open elsewhere too: validity is in the file, not the session.
    let mut t = Session::new().with_clock(|| 1_800_000_000);
    let tid = t.open("signed.pdf", None, signed.clone(), None).unwrap();
    assert!(t.get(tid).unwrap().signatures.iter().any(|x| x.signed && x.status == SignatureStatus::Unknown));
    s.mark_signed(id, signed, None).unwrap();
    // The signed page renders, from the file and from the display copy alike.
    for bytes in [s.get(id).unwrap().bytes.clone(), s.get(id).unwrap().display.clone()] {
        let mut renderer = render::PageRenderer::new(bytes, s.get(id).unwrap().config.clone());
        let rendered = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(rendered.error.is_none(), "{:?}", rendered.error);
        assert!(rendered.width > 0 && rendered.height > 0);
    }
    // Trusting the signer makes it valid; saving keeps it valid across sessions.
    s.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    assert_eq!(s.get(id).unwrap().signatures[0].status, SignatureStatus::Valid);
    let saved = s.save_bytes(id).unwrap();
    let mut u = Session::new().with_clock(|| 1_800_000_000);
    u.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    let uid = u.open("saved.pdf", None, saved.clone(), None).unwrap();
    assert_eq!(u.get(uid).unwrap().signatures[0].status, SignatureStatus::Valid);
}

#[test]
fn signed_documents_round_trip_behind_a_user_password() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut doc = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
    doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes128,
        user_password: "user",
        owner_password: "owner",
        permissions: -1,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let encrypted = Arc::new(craft_pdf::cos::write_full(&doc, &craft_pdf::cos::SaveOptions::default()).unwrap());
    // Wrong passwords refuse; the right one signs, validates, saves and reopens.
    let mut e = Session::new().with_clock(|| 1_800_000_000);
    assert!(e.open("enc.pdf", None, encrypted.clone(), Some("wrong")).is_err(), "wrong passwords refuse");
    let eid = e.open("enc.pdf", None, encrypted, Some("user")).unwrap();
    let signed = e.sign(eid, &digital_id, SignOptions { page: 0, rect: Some([20.0, 20.0, 180.0, 60.0]), ..SignOptions::default() }).unwrap();
    e.mark_signed(eid, signed, None).unwrap();
    e.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    assert_eq!(e.get(eid).unwrap().signatures[0].status, SignatureStatus::Valid);
    let saved = e.save_bytes(eid).unwrap();
    let mut f = Session::new().with_clock(|| 1_800_000_000);
    f.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    assert!(f.open("enc-saved.pdf", None, saved.clone(), Some("wrong")).is_err());
    let fid = f.open("enc-saved.pdf", None, saved.clone(), Some("user")).unwrap();
    assert_eq!(f.get(fid).unwrap().signatures[0].status, SignatureStatus::Valid);
}

#[test]
fn chamfered_signature_borders_survive_trust_exports_printing_and_save() {
    for raster_glyph in [false, true] {
        let mut doc = craft_pdf::cos::Document::open(Arc::new(layered_signable_fixture())).unwrap();
        signature_layer_ops(&mut doc, 12, b"0 G 1 w 10 1 m 90 1 l 99 10 l 99 90 l 90 99 l 10 99 l 1 90 l 1 10 l h S");
        signature_layer_ops(&mut doc, 10, b"0 G 2 w 0 0 50 30 re S");
        if raster_glyph {
            let mut image = craft_pdf::cos::Dict::new();
            image.set(b"Subtype", craft_pdf::cos::Object::name("Image"));
            image.set(b"Width", craft_pdf::cos::Object::Int(8));
            image.set(b"Height", craft_pdf::cos::Object::Int(8));
            image.set(b"ColorSpace", craft_pdf::cos::Object::name("DeviceRGB"));
            image.set(b"BitsPerComponent", craft_pdf::cos::Object::Int(8));
            let image = doc.add(craft_pdf::cos::Object::Stream(craft_pdf::cos::Stream::from_raw(image, vec![0; 8 * 8 * 3])));
            let mut xobjects = craft_pdf::cos::Dict::new();
            xobjects.set(b"im", craft_pdf::cos::Object::Ref(image));
            xobjects.set(b"unused", craft_pdf::cos::Object::Ref(craft_pdf::cos::ObjRef::new(8, 0)));
            let mut resources = craft_pdf::cos::Dict::new();
            resources.set(b"XObject", craft_pdf::cos::Object::Dict(xobjects));
            doc.update_dict(craft_pdf::cos::ObjRef::new(10, 0), |d| d.set(b"Resources", craft_pdf::cos::Object::Dict(resources))).unwrap();
            signature_layer_ops(&mut doc, 10, b"q 20 0 0 20 5 5 cm /im Do Q");
        }
        assert_signature_artwork_survives_trust(doc, &["Not Verified"]);
    }
}

#[test]
fn mixed_signature_caption_details_survive_trust_exports_printing_and_save() {
    let mut doc = craft_pdf::cos::Document::open(Arc::new(layered_signable_fixture())).unwrap();
    signature_layer_ops(&mut doc, 11, b"BT /F1 5 Tf 2 27 Td (Alice Signer) Tj 0 -3 Td (alice@example.org) Tj 0 -3 Td (Signature Not Verified) Tj ET");
    assert_signature_artwork_survives_trust(doc, &["Alice Signer", "alice@example.org", "Not Verified"]);
}

#[test]
fn real_layered_signatures_keep_their_original_appearance() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let id = sign::pkcs12::open(&p12, "test").unwrap();
    let anchor = id.chain.first().cloned().unwrap_or_else(|| id.certificate.clone());
    let date = "D:20261002120000+01'00'";
    let mut doc = craft_pdf::cos::Document::open(Arc::new(layered_signable_fixture())).unwrap();
    let signed = Arc::new(sign_prepared(&mut doc, &id, date));
    check_layered_round_trip(signed, None, &anchor);
}

#[test]
fn real_layered_signatures_round_trip_behind_a_user_password() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let id = sign::pkcs12::open(&p12, "test").unwrap();
    let anchor = id.chain.first().cloned().unwrap_or_else(|| id.certificate.clone());
    let date = "D:20261002120000+01'00'";
    let mut doc = craft_pdf::cos::Document::open(Arc::new(layered_signable_fixture())).unwrap();
    doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes128,
        user_password: "user",
        owner_password: "owner",
        permissions: -1,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let encrypted = Arc::new(craft_pdf::cos::write_full(&doc, &craft_pdf::cos::SaveOptions::default()).unwrap());
    let mut doc = craft_pdf::cos::Document::open_with_password(encrypted, Some("user")).unwrap();
    let signed = Arc::new(sign_prepared(&mut doc, &id, date));
    let mut probe = Session::new().with_clock(|| 1_800_000_000);
    assert!(probe.open("enc.pdf", None, signed.clone(), Some("wrong")).is_err(), "wrong passwords refuse");
    // Encrypted appearance bytes remain unchanged through trust and save/reopen.
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let vid = s.open("enc.pdf", None, signed.clone(), Some("user")).unwrap();
    assert_eq!(s.get(vid).unwrap().signatures[0].status, SignatureStatus::Unknown);
    s.set_trusted_certificates(vec![anchor.clone()]);
    let doc = s.get(vid).unwrap();
    assert_eq!(doc.signatures[0].status, SignatureStatus::Valid);
    assert!(Arc::ptr_eq(&doc.display, &doc.bytes), "encrypted signature artwork remains original");
    let saved = s.save_bytes(vid).unwrap();
    let mut t = Session::new().with_clock(|| 1_800_000_000);
    t.set_trusted_certificates(vec![anchor.clone()]);
    assert!(t.open("enc-saved.pdf", None, saved.clone(), Some("wrong")).is_err());
    let tid = t.open("enc-saved.pdf", None, saved.clone(), Some("user")).unwrap();
    assert_eq!(t.get(tid).unwrap().signatures[0].status, SignatureStatus::Valid);
}

#[test]
fn named_layer_signatures_show_their_state_through_trust_save_and_reopen() {
    let (id, anchor) = test_identity();
    let mut doc = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let signed = Arc::new(sign_prepared(&mut doc, &id, "D:20261002120000+01'00'"));
    check_named_layer_states(signed, None, &anchor);
}

#[test]
fn named_layer_signatures_round_trip_behind_a_user_password() {
    let (id, anchor) = test_identity();
    let mut doc = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes128,
        user_password: "user",
        owner_password: "owner",
        permissions: -1,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let encrypted = Arc::new(craft_pdf::cos::write_full(&doc, &craft_pdf::cos::SaveOptions::default()).unwrap());
    let mut doc = craft_pdf::cos::Document::open_with_password(encrypted, Some("user")).unwrap();
    let signed = Arc::new(sign_prepared(&mut doc, &id, "D:20261002120000+01'00'"));
    check_named_layer_states(signed, Some("user"), &anchor);
}

#[test]
fn a_tampered_named_layer_signature_shows_the_invalid_state() {
    let (id, _) = test_identity();
    let mut doc = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let mut signed = sign_prepared(&mut doc, &id, "D:20261002120000+01'00'");
    let at = signed.windows(15).position(|w| w == b"(Contract text)").unwrap();
    signed[at + 10] = b'X';
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("tampered.pdf", None, Arc::new(signed), None).unwrap();
    let sig = &s.get(id).unwrap().signatures[0];
    assert!(sig.status == SignatureStatus::Invalid && sig.verdict_shown);
    let exported = exported_text(&s, id);
    assert!(exported.contains("Signature invalid"), "{exported}");
    let red = pixels_near(&displayed_pixels(&s, id), INVALID_RED);
    assert!(red > 500, "{red} red pixels");
}

#[test]
fn printing_draws_signature_states_only_where_the_screen_does() {
    let (mut s, id) = trusted_named_layer_session();
    let settings = print::Settings { pages: vec![0], paper: (400.0, 300.0), ..Default::default() };
    // The screen falls back to the file's artwork when its display copy cannot be written, and
    // takes the marks with it; print follows.
    let doc = s.docs.iter_mut().find(|d| d.id == id).unwrap();
    let mut cleared = doc.signatures.to_vec();
    cleared[0].verdict_shown = false;
    doc.signatures = Arc::new(cleared);
    let (_, _, printed) = printed_pixels(s.print_pdf(id, &settings).unwrap());
    let green = pixels_near(&printed, VALID_GREEN);
    assert!(green < 50, "{green} green pixels");
}

/// The CLI renders what the app shows with no trusted certificates: a named-layer signature in
/// the state it has then (validity unknown), not the "not verified" its file stores. The source
/// is not changed.
#[test]
fn cli_display_draws_signature_states_as_the_app_does_without_trust() {
    let (id, _) = test_identity();
    let mut doc = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let signed = Arc::new(sign_prepared(&mut doc, &id, "D:20261002120000+01'00'"));
    let display = display_bytes_for(signed.clone(), None);
    assert!(!Arc::ptr_eq(&display, &signed), "the state is drawn into a copy");
    let mut renderer = render::PageRenderer::new(display, render::RenderConfig::default());
    let page = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(pixels_near(&page.rgba, UNKNOWN_AMBER) > 500, "the unknown state is drawn");
    assert!(pixels_near(&page.rgba, [255, 214, 51]) < 50, "the stored question mark is not");
}

#[test]
fn group_move_respects_modify_permission_and_display_coordinate_rotation() {
    for rotation in [0, 90, 180, 270] {
        let (mut s, id) = session_with(1);
        s.apply(id, Edit::RotatePages { pages: vec![0], degrees: rotation }).unwrap();
        let doc = s.get(id).unwrap();
        let delta = doc.object_move_offset(0, [17.0, 23.0]).unwrap();
        let info = &doc.info.pages[0];
        let a = info.user_to_view(30.0, 70.0);
        let b = info.user_to_view(30.0 + delta[0] as f32, 70.0 + delta[1] as f32);
        assert!((b[0] - a[0] - 17.0).abs() < 0.001 && (b[1] - a[1] - 23.0).abs() < 0.001);
    }
    let (mut s, id) = session_with(1);
    let mut p = protection(None, Some("owner"));
    p.changes = Changes::None;
    s.apply(id, Edit::Protect(p)).unwrap();
    let bytes = s.save_bytes(id).unwrap();
    let mut reader = Session::new();
    let id = reader.open("restricted.pdf", None, bytes, None).unwrap();
    let objects = reader.get(id).unwrap().editable_objects(0).unwrap().iter().map(|o| o.target).collect();
    let generation = reader.get(id).unwrap().edit_generation();
    assert!(reader.apply(id, Edit::MoveObjects { page: 0, objects, offset: [10.0, 0.0] }).is_err());
    let doc = reader.get(id).unwrap();
    assert!(!doc.dirty && doc.can_undo().is_none() && doc.edit_generation() == generation);
}

#[test]
fn legacy_passwords_with_turkish_characters_open() {
    // RC4-128 (R3): user "ılık€" in PDFDocEncoding (ı = 0x9A, € = 0xA0), owner "Çağlar"
    // (PDFDocEncoding has no ğ: written without it, as craft-pdf writes R2–R4 passwords).
    let mut cos = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
    let params = craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Rc4_128,
        user_password: "ılık€",
        owner_password: "Çağlar",
        permissions: -1,
        encrypt_metadata: true,
        seed: [7; 32],
    };
    cos.set_encryption_legacy(&params).unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap());
    let mut s = Session::new();
    // The renderer used to try only the UTF-8 bytes, and the owner fallback handed it the
    // recovered user password as Latin-1: both came back as a wrong password.
    for pw in ["ılık€", "Çağlar"] {
        let id = s.open("x.pdf", None, bytes.clone(), Some(pw)).unwrap_or_else(|e| panic!("{pw}: {e:?}"));
        assert_eq!(page_texts(&s, id), ["Page 1"], "{pw}");
        assert!(s.get(id).unwrap().info.encrypted, "{pw}");
    }
    assert!(matches!(s.open("x.pdf", None, bytes, Some("ilik€")), Err(OpenError::WrongPassword)));
}

#[test]
fn recovered_user_passwords_reach_the_renderer_byte_for_byte() {
    assert_eq!(crate::renderer_password(b"pw"), "pw");
    // UTF-8 bytes (qpdf writes "şifre" so; its \xC5\x9F has no PDFDocEncoding reading).
    assert_eq!(crate::renderer_password("şifre".as_bytes()), "şifre");
    // PDFDocEncoding bytes: ı = 0x9A, € = 0xA0, Ç = 0xC7.
    assert_eq!(crate::renderer_password(&[0x9A, b'l', 0x9A, b'k', 0xA0]), "ılık€");
    assert_eq!(crate::renderer_password(&[0xC7, b'o', b'k']), "Çok");
}

/// #6759: a rebuilt page that draws both `4 0 R` and `4 1 R`, two generations of one number. The
/// rebuilt graph holds one of them, so Sign refuses the unedited file until it is saved: from
/// then on the page shows the rewrite that is signed, and the cover is still in it.
#[test]
fn a_rebuilt_file_reaching_two_generations_of_a_number_is_saved_before_it_is_signed() {
    let (digital_id, _) = test_identity();
    let opts = || SignOptions { rect: None, ..SignOptions::default() };
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("rebuilt.pdf", None, Arc::new(rebuilt_cover_file("[4 0 R 4 1 R]")), None).unwrap();
    assert!(s.get(id).unwrap().repair_log().iter().any(|l| l.contains("left out 1 objects")));
    assert!(shows_the_cover(&s, id), "the renderer draws 4 0 obj");
    let refused = s.sign(id, &digital_id, opts());
    assert!(matches!(&refused, Err(EditError::Sign(m)) if m.contains("save it first")), "{refused:?}");
    let saved = s.save_bytes(id).unwrap();
    s.check_save(id, &saved).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    assert!(shows_the_cover(&s, id), "the saved file keeps the cover the page drew");
    let signed = s.sign(id, &digital_id, opts()).unwrap();
    let mut t = Session::new().with_clock(|| 1_800_000_000);
    let tid = t.open("signed.pdf", None, signed, None).unwrap();
    assert!(t.get(tid).unwrap().is_signed());
    assert!(shows_the_cover(&t, tid), "the signed file shows the cover");
}

#[test]
fn saving_after_deleting_pages_from_a_signed_file_stays_incremental() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(3)), None).unwrap();
    let opts = SignOptions { page: 0, rect: Some([20.0, 20.0, 160.0, 50.0]), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    s.mark_signed(id, signed.clone(), None).unwrap();
    s.apply(id, Edit::DeletePages { pages: vec![2] }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert!(saved.starts_with(signed.as_ref()), "the signed bytes stay an incremental update");
    assert!(s.get(id).unwrap().is_signed());
}

/// A PDF used as a watermark or background has a page copied into the document: one whose
/// security settings withhold copying (Table 22, bit 5) or assembly (bit 11) is refused, as a
/// Combine source is. The same source is refused as a background and as a custom stamp's picture;
/// one that only withholds modifying, or withholds nothing, is accepted.
#[test]
fn restricted_pdf_mark_sources_are_refused() {
    let file = |bytes: Arc<Vec<u8>>| MarkFile { name: "src.pdf".into(), bytes, page: 0 };
    let mark = |kind: &str, bytes: Arc<Vec<u8>>| match kind {
        "watermark" => Edit::AddWatermark { pages: vec![0], settings: Watermark::default(), replace: false, file: Some(file(bytes)) },
        "background" => Edit::AddBackground { pages: vec![0], settings: Background::default(), replace: false, file: Some(file(bytes)) },
        _ => Edit::AddCustomStamp {
            page: 0,
            rect: [100.0, 100.0, 200.0, 200.0],
            name: "Stamp".into(),
            file: file(bytes),
            author: "Test".into(),
            line: None,
        },
    };
    for kind in ["watermark", "background", "stamp"] {
        let (mut s, id) = session_with(1);
        // Copying pages needs copying (bit 5) and assembly (bit 11); at this revision (6, AES-256)
        // the check reads no other bit, so each is withheld on its own.
        for withheld in [0b1_0000, 0b100_0000_0000] {
            let before = s.get(id).unwrap().bytes.clone();
            let err = s.apply(id, mark(kind, protected("", "owner", -1 ^ withheld))).unwrap_err();
            assert_eq!(err, EditError::Source("src.pdf: its security settings don't allow copying pages".into()), "{kind}");
            let doc = s.get(id).unwrap();
            assert_eq!(doc.bytes, before, "{kind}: the document's bytes are unchanged");
            assert!(!doc.dirty, "{kind}: the document is not dirty");
            assert!(doc.info.outline.is_empty() && doc.can_undo().is_none(), "{kind}: nothing changed");
        }
        // A source that only withholds modifying (bit 4) is still accepted, as is an unrestricted one.
        s.apply(id, mark(kind, protected("", "owner", -1 ^ 0b1000))).unwrap();
        s.apply(id, mark(kind, protected("", "owner", -1))).unwrap();
    }
}

/// The renderer's check covers a redaction applied inside a batch too, with the marks as they
/// were when it ran: one the batch itself added is checked, and text a later edit of the batch
/// puts back under a mark refuses the whole batch.
#[test]
fn redactions_applied_in_a_batch_get_the_renderer_check() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let page = one_line_page_with("/Font << /F1 4 0 R >>", "", "BT /F1 16 Tf 20 150 Td (Public words then SECRET42) Tj ET");
    let id = s.open("batch.pdf", None, Arc::new(page), None).unwrap();
    mark_shown_text(&mut s, id, "SECRET42");
    let apply = Edit::ApplyRedactions { pages: None };
    // Text added where the mark was shows under it again: the renderer sees it and refuses.
    let under = AddedText { rect: [150.0, 130.0, 300.0, 160.0], text: "SECRET42 SECRET42".into(), ..Default::default() };
    let refused = s.apply(id, Edit::Batch { label: "Redact then write".into(), edits: vec![apply.clone(), Edit::AddText { page: 0, text: under }] });
    assert!(matches!(refused, Err(EditError::Redact(redact::RedactError::Residue(n))) if n > 0), "{refused:?}");
    assert!(page_texts(&s, id)[0].contains("SECRET42"), "nothing changed");
    assert_eq!(s.get(id).unwrap().redaction_marks(), 1);
    // Applied alone in a batch, the redaction goes through, and the text is gone.
    s.apply(id, Edit::Batch { label: "Redact".into(), edits: vec![apply] }).unwrap();
    assert!(!page_texts(&s, id)[0].contains("SECRET42"), "{:?}", page_texts(&s, id));
    assert_eq!(s.get(id).unwrap().redaction_marks(), 0);
}

/// A batch that applies redactions and then copies a page is refused whole: the copy can't be tied
/// to the marks, so text restored under one would be unchecked. Copying first, or alone, is fine.
#[test]
fn a_batch_that_applies_redactions_and_copies_a_page_is_refused() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let page = one_line_page_with("/Font << /F1 4 0 R >>", "", "BT /F1 16 Tf 20 150 Td (Public words then SECRET42) Tj ET");
    let id = s.open("batch.pdf", None, Arc::new(page), None).unwrap();
    mark_shown_text(&mut s, id, "SECRET42");
    let apply = Edit::ApplyRedactions { pages: None };
    let copy = Edit::DuplicatePages { pages: vec![0], at: None };
    let refused = s.apply(id, Edit::Batch { label: "x".into(), edits: vec![apply.clone(), copy.clone()] });
    assert!(matches!(&refused, Err(EditError::Invalid(m)) if m.contains("copy pages")), "{refused:?}");
    assert!(page_texts(&s, id)[0].contains("SECRET42"), "nothing changed");
    assert_eq!(s.get(id).unwrap().redaction_marks(), 1);
    // Copying before the redaction is applied puts the mark on the copy too, and both are checked.
    s.apply(id, Edit::Batch { label: "y".into(), edits: vec![copy, apply] }).unwrap();
    assert!(page_texts(&s, id).iter().all(|t| !t.contains("SECRET42")), "{:?}", page_texts(&s, id));
}

/// Optimize has JBIG2 images share a symbol dictionary only where redaction can store each again
/// without it. Of four pages of the same scan, the two in DeviceGray and the image mask share one;
/// the one in a DeviceN of one colourant, which redaction doesn't store again, is coded alone.
/// Redacting the first page then stores the second and the mask again without the dictionary,
/// which leaves the file.
#[test]
fn redacting_an_optimized_jbig2_page_stores_the_rest_of_its_group_again() {
    use craft_pdf::cos::{Dict, Document, ObjRef, Object, SaveOptions, Stream, write_full};
    let (w, h) = (600usize, 480usize);
    // Lines of 26 letters, each 32 rows of a run from a stem down its left side, of 2 to 24 pixels,
    // the same to the pixel wherever it is, picked and spaced at random.
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let letters: Vec<Vec<usize>> = (0..26).map(|_| (0..16).map(|_| 1 + next() % 12).collect()).collect();
    let stride = w.div_ceil(8);
    let mut bits = vec![0xFFu8; stride * h];
    for top in (8..h - 40).step_by(44) {
        let mut x = 8 + next() % 8;
        while x + 32 < w {
            let letter = &letters[next() % 26];
            for (row, run) in letter.iter().enumerate() {
                for (px, py) in (x..x + 2 * run).flat_map(|px| [(px, top + 2 * row), (px, top + 2 * row + 1)]) {
                    bits[py * stride + px / 8] &= !(0x80 >> (px % 8));
                }
            }
            x += 2 * letter.iter().max().unwrap_or(&1) + 4 + next() % 5;
        }
    }
    let mut doc = Document::new_empty();
    let pages = doc.root().and_then(|r| doc.get(r).as_dict().and_then(|d| d.reference(b"Pages"))).unwrap();
    let device_n = Object::Array(vec![Object::name("DeviceN"), Object::Array(vec![Object::name("Black")]), Object::name("DeviceGray"), {
        let mut tint = Dict::new();
        tint.set(b"FunctionType".to_vec(), Object::Int(2));
        tint.set(b"Domain".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(1)]));
        tint.set(b"N".to_vec(), Object::Int(1));
        Object::Dict(tint)
    }]);
    let mut images: Vec<ObjRef> = Vec::new();
    let grey = || ("ColorSpace", Object::name("DeviceGray"));
    for (k, (key, value)) in [grey(), grey(), ("ColorSpace", device_n), ("ImageMask", Object::Bool(true))].into_iter().enumerate() {
        let mut d = Dict::new();
        d.set(b"Type".to_vec(), Object::name("XObject"));
        d.set(b"Subtype".to_vec(), Object::name("Image"));
        d.set(b"Width".to_vec(), Object::Int(w as i64));
        d.set(b"Height".to_vec(), Object::Int(h as i64));
        d.set(b"BitsPerComponent".to_vec(), Object::Int(1));
        d.set(key.as_bytes().to_vec(), value);
        let image = doc.add(Object::Stream(Stream::flate(d, &bits)));
        images.push(image);
        let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"q 144 0 0 115.2 36 600 cm /Im Do Q".to_vec())));
        let mut xobjects = Dict::new();
        xobjects.set(b"Im".to_vec(), Object::Ref(image));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Parent".to_vec(), Object::Ref(pages));
        page.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        page.set(b"Contents".to_vec(), Object::Ref(content));
        if k == 0 {
            let mut mark = Dict::new();
            mark.set(b"Type".to_vec(), Object::name("Annot"));
            mark.set(b"Subtype".to_vec(), Object::name("Redact"));
            mark.set(b"Rect".to_vec(), Object::Array(vec![40.into(), 610.into(), 100.into(), 650.into()]));
            let mark = doc.add(Object::Dict(mark));
            page.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(mark)]));
        }
        let page = doc.add(Object::Dict(page));
        doc.update_dict(pages, |d| {
            let mut kids = d.get(b"Kids").and_then(|k| k.as_array().cloned()).unwrap_or_default();
            kids.push(Object::Ref(page));
            d.set(b"Count".to_vec(), Object::Int(kids.len() as i64));
            d.set(b"Kids".to_vec(), Object::Array(kids));
        })
        .unwrap();
    }
    let mono = optimize::MonoSettings { compression: optimize::MonoCompression::Jbig2, downsample: false, ..optimize::MonoSettings::REDUCE };
    optimize::optimize(&mut doc, &optimize::Settings { mono, ..Default::default() }).unwrap();
    let globals = |doc: &Document, image: ObjRef| match &*doc.get(image) {
        Object::Stream(s) => s.dict.get(b"DecodeParms").and_then(Object::as_dict).and_then(|d| d.reference(b"JBIG2Globals")),
        _ => None,
    };
    let shared = globals(&doc, images[0]);
    assert!(shared.is_some() && globals(&doc, images[1]) == shared && globals(&doc, images[3]) == shared, "DeviceGray and the mask share");
    assert_eq!(globals(&doc, images[2]), None, "the DeviceN page is coded alone");
    redact::apply(&mut doc, None).unwrap();
    let saved = Document::open(Arc::new(write_full(&doc, &SaveOptions::default()).unwrap())).unwrap();
    // Optimize writes the parameters direct, so a stream that names the dictionary holds the key.
    let names = |s: &Stream| {
        let mut bytes = Vec::new();
        craft_pdf::cos::serialize(&Object::Dict(s.dict.clone()), &mut bytes);
        bytes.windows(12).any(|w| w == b"JBIG2Globals")
    };
    let named = saved.scan_objects().filter(|(_, o)| matches!(&**o, Object::Stream(s) if names(s))).count();
    assert_eq!(named, 0, "no image names the dictionary, which left with them");
}

/// A batch whose field scripts ran and that a redaction check then refuses leaves the script realm
/// as it was, like the document: here the check that a deleted marked page can't be tied to the
/// pages the batch added.
#[test]
fn a_batch_a_redaction_check_refuses_discards_callback_globals() {
    let (mut s, id) = reset_order_session("");
    let script = Some("var fromRefusedBatch = 1;".to_string());
    s.apply(id, Edit::SetFieldScript { name: "qty".into(), event: "keystroke".into(), script }).unwrap();
    let shape = Shape::Redact { quads: vec![annot::rect_quad([10.0, 10.0, 60.0, 30.0])], overlay: String::new(), look: Default::default() };
    let mark = NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: String::new(), author: "Ada".into() };
    s.apply(id, Edit::AddAnnotation(mark)).unwrap();
    s.set_javascript(true);
    let before = s.save_bytes(id).unwrap();
    let edits = vec![
        Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("10".into()) },
        Edit::ApplyRedactions { pages: None },
        Edit::InsertBlankPage { at: 1, width: 612.0, height: 792.0 },
        Edit::DeletePages { pages: vec![0] },
    ];
    let refused = s.apply(id, Edit::Batch { label: "x".into(), edits });
    assert!(matches!(&refused, Err(EditError::Invalid(m)) if m.contains("can't be verified")), "{refused:?}");
    assert_eq!(s.save_bytes(id).unwrap(), before);
    assert_eq!(s.run_javascript(id, "typeof fromRefusedBatch;", None).unwrap().result.as_deref(), Some("undefined"));
}

/// ISO 32000-2 §7.6.6, Table 25: a document whose only encryption is for its embedded files,
/// authorised when one is opened (`/AuthEvent /EFOpen`), opens without a password, lists its
/// attachment, and saves with the attachment still encrypted.
#[test]
fn a_document_encrypting_only_its_embedded_files_opens_and_saves_without_a_password() {
    // The password values of an AES-256 protection, as a save writes them.
    let protected = protected("pw", "owner", -1);
    let source = craft_pdf::cos::Document::open_with_password(protected, Some("pw")).unwrap();
    let encrypt = source.resolve(source.trailer().get(b"Encrypt").unwrap());
    let values: String = ["O", "U", "OE", "UE", "Perms"]
        .iter()
        .map(|k| {
            let value = source.resolve(encrypt.as_dict().unwrap().get(k.as_bytes()).unwrap());
            format!(" /{k} <{}>", value.as_string().unwrap().bytes.iter().map(|b| format!("{b:02X}")).collect::<String>())
        })
        .collect();
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(note.txt) 4 0 R] >> >> >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>".to_string(),
        "<< /Type /Filespec /F (note.txt) /EF << /F 5 0 R >> >>".to_string(),
        "<< /Type /EmbeddedFile /Length 32 >>\nstream\n0123456789abcdef0123456789abcdef\nendstream".to_string(),
        format!(
            "<< /Filter /Standard /V 5 /R 6{values} /P -4 /CF << /StdCF << /AuthEvent /EFOpen /CFM /AESV3 /Length 32 >> >> /StmF /Identity /StrF /Identity /EFF /StdCF >>"
        ),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R /Encrypt 6 0 R /ID [<00> <00>] >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes(),
    );
    let mut s = Session::new();
    let id = s.open("efopen.pdf", None, Arc::new(pdf), None).expect("opens without a password");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.pages.len(), 1);
    assert_eq!(doc.info.attachments.len(), 1);
    let saved = s.save_bytes(id).unwrap();
    let reopened = craft_pdf::cos::Document::open(saved).unwrap();
    assert!(reopened.embedded_files_locked(), "the attachment stays encrypted");
}
