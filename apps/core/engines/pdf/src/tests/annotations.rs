use super::*;

#[test]
fn prepared_open_does_not_mutate_the_session_until_commit() {
    fn assert_send<T: Send>() {}
    assert_send::<crate::PreparedDocument>();

    let mut session = Session::new();
    let prepared = session.prepare_open("prepared.pdf", None, Arc::new(fixture(3)), None).expect("prepares");
    assert!(session.get(DocId(1)).is_none());

    let id = session.commit_open(prepared);
    assert_eq!(id, DocId(1));
    assert_eq!(session.get(id).expect("committed document").info.pages.len(), 3);
}

#[test]
fn custom_image_stamp_keeps_displayed_orientation_on_rotated_pages() {
    let colours = [[240, 20, 20, 255], [20, 180, 20, 255], [20, 20, 240, 255], [230, 180, 20, 255]];
    let image = image::RgbaImage::from_fn(80, 40, |x, y| image::Rgba(colours[usize::from(y >= 20) * 2 + usize::from(x >= 40)]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let bytes = Arc::new(png.into_inner());
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = session_with(1);
        session.apply(id, Edit::RotatePages { pages: vec![0], degrees }).unwrap();
        let at = session.get(id).unwrap().info.pages[0].view_to_user(100.0, 100.0).map(f64::from);
        session
            .apply(
                id,
                Edit::AddCustomStamp {
                    page: 0,
                    rect: [at[0], at[1], at[0], at[1]],
                    name: "Original quadrants".into(),
                    file: MarkFile { name: "quadrants.png".into(), bytes: bytes.clone(), page: 0 },
                    author: "Test".into(),
                    line: None,
                },
            )
            .unwrap();
        let check = |session: &Session, points: [(u32, u32); 4]| {
            let doc = session.get(id).unwrap();
            let mut renderer = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
            let rendered = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
            assert!(rendered.error.is_none(), "{:?}", rendered.error);
            for ((x, y), colour) in points.into_iter().zip(colours) {
                let offset = ((y * rendered.width + x) * 4) as usize;
                assert_eq!(&rendered.rgba[offset..offset + 4], &colour, "page rotation {degrees}; displayed point ({x}, {y})");
            }
        };
        let points = [(80, 90), (120, 90), (80, 110), (120, 110)];
        check(&session, points);
        let info = session.get(id).unwrap().info.pages[0].clone();
        let rect = session.get(id).unwrap().info.annotations[0].rect;
        let a = info.user_to_view(rect[0], rect[1]);
        let b = info.user_to_view(rect[2], rect[3]);
        let bounds = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
        for (actual, expected) in bounds.into_iter().zip([60.0, 80.0, 140.0, 120.0]) {
            assert!((actual - expected).abs() < 0.0001, "displayed bounds {bounds:?}");
        }
        session.apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: None, opacity: Some(1.0), width: None, endings: None }).unwrap();
        check(&session, points);
        let resized = info.view_rect_to_user([40.0, 70.0, 160.0, 130.0]).map(f64::from);
        session.apply(id, Edit::ResizeAnnotation { page: 0, index: 0, rect: resized }).unwrap();
        let resized_points = [(70, 85), (130, 85), (70, 115), (130, 115)];
        check(&session, resized_points);
        session.undo(id).unwrap();
        check(&session, points);
        session.redo(id).unwrap();
        check(&session, resized_points);
        let from = info.view_to_user(100.0, 100.0);
        let to = info.view_to_user(110.0, 115.0);
        session.apply(id, Edit::MoveAnnotation { page: 0, index: 0, dx: f64::from(to[0] - from[0]), dy: f64::from(to[1] - from[1]) }).unwrap();
        check(&session, [(80, 100), (140, 100), (80, 130), (140, 130)]);
        session.undo(id).unwrap();
        check(&session, resized_points);
        session.redo(id).unwrap();
        check(&session, [(80, 100), (140, 100), (80, 130), (140, 130)]);
    }
}

/// #1398: a Sign Here tag points left as displayed, on every page rotation, including after save.
#[test]
fn rubber_stamps_point_left_as_displayed_on_rotated_pages() {
    let (w, h) = StampKind::SignHere.size();
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = rotated_blank(degrees);
        let info = session.get(id).unwrap().info.pages[0].clone();
        let rect = displayed_rect(&info, 100.0, 40.0, w, h);
        let shape = Shape::Stamp { rect, stamp: StampKind::SignHere, by: None };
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
        let check = |session: &Session, id: DocId| {
            let rendered = render_page(session, id);
            let doc = session.get(id).unwrap();
            let info = doc.info.pages[0].clone();
            let stamp = doc.info.annotations[0].rect;
            let a = info.user_to_view(stamp[0], stamp[1]);
            let b = info.user_to_view(stamp[2], stamp[3]);
            let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
            let (right, bottom) = (a[0].max(b[0]), a[1].max(b[1]));
            let scale = 2.0;
            let at = |x: f32, y: f32| stamp_pixel(&rendered, (x * scale) as u32, (y * scale) as u32);
            // The tag's point is the left edge. The flat end fills the right edge.
            let tip = at(left + 4.0, (top + bottom) / 2.0);
            let outside = at(left + 4.0, top + 4.0);
            let end = at(right - 4.0, top + 4.0);
            assert!(tip[0] > 180 && tip[2] < 80, "rotation {degrees}: tip {tip:?} should be the orange point");
            assert!(outside.iter().all(|c| *c > 240), "rotation {degrees}: above the point {outside:?} should be paper");
            assert!(end[0] > 180 && end[2] < 80, "rotation {degrees}: flat end {end:?} should be orange");
        };
        check(&session, id);
        let saved = session.save_bytes(id).unwrap();
        let mut reopened = Session::new().with_clock(|| 1_700_000_000);
        let again = reopened.open("drawing.pdf", None, saved, None).unwrap();
        check(&reopened, again);
    }
}

/// #2583, #1869: a sticky note placed on a turned page is drawn upright, with its top-left as
/// displayed where it was placed (the corner its `/Rect` keeps, as the NoRotate flag it is saved
/// with asks), exactly as on an unturned page, including after save. The comment list's
/// `shown_rect`, which the UI hit-tests, is that square.
#[test]
fn sticky_notes_stay_upright_where_they_are_placed_on_rotated_pages() {
    // The displayed 20 × 20 pt square whose top-left is (100, 40), in device pixels at scale 2.
    let crop = |rendered: &render::RenderedPage| -> Vec<[u8; 4]> {
        (80..120).flat_map(|y| (200..240).map(move |x| (x, y))).map(|(x, y)| stamp_pixel(rendered, x, y)).collect()
    };
    let mut upright = None;
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = rotated_blank(degrees);
        let info = session.get(id).unwrap().info.pages[0].clone();
        let [x, y] = info.view_to_user(100.0, 40.0);
        let shape = Shape::Note { at: [f64::from(x), f64::from(y)], icon: NoteIcon::Comment };
        let style = Style::default_for(&shape);
        session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, style, shape, contents: "Turned".into(), author: "Test".into() })).unwrap();
        let mut check = |session: &Session, id: DocId| {
            let doc = session.get(id).unwrap();
            let info = &doc.info.pages[0];
            let note = &doc.info.annotations[0];
            assert!(note.no_rotate, "rotation {degrees}: notes are saved NoRotate");
            let shown = note.shown_rect(info.rotation);
            let (a, b) = (info.user_to_view(shown[0], shown[1]), info.user_to_view(shown[2], shown[3]));
            let shown = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
            assert!(shown.iter().zip([100.0, 40.0, 120.0, 60.0]).all(|(v, w)| (v - w).abs() < 0.01), "rotation {degrees}: shown at {shown:?}");
            let icon = crop(&render_page(session, id));
            let reference = upright.get_or_insert_with(|| icon.clone());
            assert!(reference.iter().filter(|c| c.iter().any(|v| *v < 200)).count() > 100, "the note's icon is drawn");
            let off = icon.iter().zip(reference.iter()).filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 48)).count();
            assert!(off <= 8, "rotation {degrees}: {off} of the icon's {} pixels differ from the unturned page's", icon.len());
        };
        check(&session, id);
        let saved = session.save_bytes(id).unwrap();
        let mut reopened = Session::new().with_clock(|| 1_700_000_000);
        let again = reopened.open("drawing.pdf", None, saved, None).unwrap();
        check(&reopened, again);
    }
}

/// #1398: an explicit rectangle keeps the caller's box and turns the picture upright.
#[test]
fn explicit_image_stamps_keep_displayed_orientation_on_rotated_pages() {
    let bytes = quadrant_png();
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = rotated_blank(degrees);
        let info = session.get(id).unwrap().info.pages[0].clone();
        let rect = displayed_rect(&info, 100.0, 100.0, 80.0, 40.0);
        session
            .apply(
                id,
                Edit::AddCustomStamp {
                    page: 0,
                    rect,
                    name: "Original quadrants".into(),
                    file: MarkFile { name: "quadrants.png".into(), bytes: bytes.clone(), page: 0 },
                    author: "Test".into(),
                    line: None,
                },
            )
            .unwrap();
        assert_upright_quadrants(&session, id, degrees);
        session.apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: None, opacity: Some(1.0), width: None, endings: None }).unwrap();
        assert_upright_quadrants(&session, id, degrees);
    }
}

/// #1398: a PDF page used as a stamp stays upright, at its natural size and in an explicit box.
#[test]
fn pdf_page_stamps_keep_displayed_orientation_on_rotated_pages() {
    let bytes = Arc::new(half_red_page());
    for (natural, degrees) in [true, false].into_iter().flat_map(|natural| [0, 90, 180, 270].map(|degrees| (natural, degrees))) {
        let (mut session, id) = rotated_blank(degrees);
        let info = session.get(id).unwrap().info.pages[0].clone();
        let at = info.view_to_user(100.0, 100.0).map(f64::from);
        let rect = if natural { [at[0], at[1], at[0], at[1]] } else { displayed_rect(&info, 100.0, 100.0, 80.0, 40.0) };
        session
            .apply(
                id,
                Edit::AddCustomStamp {
                    page: 0,
                    rect,
                    name: "Half red".into(),
                    file: MarkFile { name: "half.pdf".into(), bytes: bytes.clone(), page: 0 },
                    author: "Test".into(),
                    line: None,
                },
            )
            .unwrap();
        let doc = session.get(id).unwrap();
        let mut renderer = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
        let rendered = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(rendered.error.is_none(), "{:?}", rendered.error);
        let left = stamp_pixel(&rendered, 80, 100);
        let right = stamp_pixel(&rendered, 120, 100);
        assert!(left[0] > 200 && left[1] < 40, "rotation {degrees}, natural {natural}: left {left:?} should be red");
        assert!(right.iter().all(|c| *c > 240), "rotation {degrees}, natural {natural}: right {right:?} should be paper");
    }
}

/// #4077: a PDF page stamped into a box of another shape is fitted inside it, keeping its shape
/// and centred, and stays vector: a form XObject, not a picture of it.
#[test]
fn pdf_page_stamps_fit_inside_an_explicit_box() {
    let bytes = Arc::new(half_red_page());
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    let blank = session.create_blank(595.0, 842.0, 1).unwrap();
    let id = session.open_new("text.pdf", blank).unwrap();
    // 483 pt wide (a text column) and 300 pt tall: the 80 × 40 page is 483 × 241.5, centred.
    let stamp = |rect| Edit::AddCustomStamp {
        page: 0,
        rect,
        name: "Diagram".into(),
        file: MarkFile { name: "diagram.pdf".into(), bytes: bytes.clone(), page: 0 },
        author: "Test".into(),
        line: None,
    };
    session.apply(id, stamp([56.0, 400.0, 539.0, 700.0])).unwrap();
    assert_eq!(session.get(id).unwrap().info.annotations[0].rect, [56.0, 429.25, 539.0, 670.75]);
    // A box too tall and narrow: the width limits it, and it is centred vertically.
    session.apply(id, stamp([100.0, 100.0, 140.0, 300.0])).unwrap();
    assert_eq!(session.get(id).unwrap().info.annotations[1].rect, [100.0, 190.0, 140.0, 210.0]);

    let doc = craft_pdf::cos::Document::open(session.save_bytes(id).unwrap()).unwrap();
    let page = &model::pages(&doc)[0];
    let annots = doc.resolve(page.dict.get(b"Annots").unwrap());
    let first = annots.as_array().unwrap()[0].as_ref().unwrap();
    let annot = doc.get(first);
    let annot = annot.as_dict().unwrap();
    let craft_pdf::cos::Object::Stream(picture) = doc.get(annot.reference(b"PCPicture").unwrap()).as_ref().clone() else {
        panic!("the picture is a stream")
    };
    assert_eq!(picture.dict.name(b"Subtype"), Some(&b"Form"[..]), "the page is kept as a form XObject");
    let ap = doc.resolve(annot.get(b"AP").unwrap());
    let craft_pdf::cos::Object::Stream(normal) = doc.get(ap.as_dict().unwrap().reference(b"N").unwrap()).as_ref().clone() else {
        panic!("an appearance stream")
    };
    let bbox: Vec<f64> = normal.dict.get(b"BBox").unwrap().as_array().unwrap().iter().filter_map(craft_pdf::cos::Object::as_f64).collect();
    assert_eq!(bbox, [56.0, 429.25, 539.0, 670.75]);
    let content = String::from_utf8(normal.decoded().unwrap().to_vec()).unwrap();
    assert!(content.contains("/Pic Do") && !content.contains("BI"), "{content}");
}

/// Adding a 3D model is a comment change: refused without the comments permission, and only the
/// comments are rebuilt after it.
#[test]
fn a_3d_model_needs_the_comments_permission_and_changes_the_comments() {
    let edit = Edit::AddModel3d {
        page: 0,
        rect: [0.0, 0.0, 100.0, 100.0],
        model: Arc::new(b"PRC rest".to_vec()),
        poster: None,
        activation: Activation3d::default(),
        name: String::new(),
    };
    let p = craft_pdf::cos::Permissions { bits: 0, owner: false, revision: 3 };
    assert_eq!(check_permission(&edit, &p), Err(EditError::NotPermitted("comments")));
    assert_eq!(crate::history::scope_of(&edit), crate::history::Scope::Comments);
}

/// Converting spots changes the appearances of comments and form fields, so it needs the
/// comments permission as well as the content one.
#[test]
fn converting_spots_needs_the_comments_permission() {
    let edit = Edit::ConvertSpotsToProcess { inks: Vec::new() };
    let modify_only = craft_pdf::cos::Permissions { bits: 8, owner: false, revision: 3 };
    assert_eq!(check_permission(&edit, &modify_only), Err(EditError::NotPermitted("comments")));
    let both = craft_pdf::cos::Permissions { bits: 8 | 32, owner: false, revision: 3 };
    assert_eq!(check_permission(&edit, &both), Ok(()));
    let neither = craft_pdf::cos::Permissions { bits: 0, owner: false, revision: 3 };
    assert_eq!(check_permission(&edit, &neither), Err(EditError::NotPermitted("changes to the document")));
}

/// Create ▸ PDF from a text file in Cyrillic was refused, and a comment summary quoting Cyrillic
/// wrote each letter as `[U+XXXX]`. Both are set in the bundled Inter face now and read back as
/// typed.
#[test]
fn cyrillic_text_files_and_comment_summaries_read_back_as_typed() {
    let mut s = Session::new();
    let text = "Договор № 12\nЖълтата дюля беше щастлива, че пухът, който цъфна, замръзна като гьон.";
    let (_, pdf) = s.convert_to_pdf("бележки.txt", &Arc::new(text.as_bytes().to_vec())).unwrap();
    let id = s.open_new("бележки.pdf", pdf).unwrap();
    assert_eq!(page_texts(&s, id), [text]);
    // A sticky note in Russian, summarized.
    let note = "Проверьте сумму в разделе 3";
    let hex: String = note.encode_utf16().map(|u| format!("{u:04X}")).collect();
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Text /Rect [20 140 40 160] /T (Reviewer) /Contents <FEFF{hex}> >> endobj
trailer << /Root 1 0 R >>
%%EOF"
    );
    let id = s.open("note.pdf", None, Arc::new(pdf.into_bytes()), None).expect("opens");
    let summary = s.summarize_comments(id, SummarySort::Page).unwrap();
    let id = s.open_new("summary.pdf", summary).unwrap();
    let shown = page_texts(&s, id).join("\n");
    assert!(shown.contains(note) && !shown.contains("[U+"), "{shown}");
}

#[test]
fn files_that_cannot_be_converted_are_refused_clearly() {
    let s = Session::new();
    let err = s.convert_to_pdf("archive.zip", &Arc::new(b"PK\x03\x04".to_vec())).unwrap_err();
    assert_eq!(
        err,
        EditError::Source(
            "archive.zip: this file type can't be converted; use a PDF, an image, a .txt file or a Word, Excel or PowerPoint file".into()
        )
    );
    assert!(matches!(s.convert_to_pdf("empty", &Arc::new(Vec::new())), Err(EditError::Source(_))));
    // Damaged inputs of a known type fail with an error, not a panic.
    assert!(s.convert_to_pdf("bad.png", &Arc::new(b"\x89PNG\r\n\x1a\nnope".to_vec())).is_err());
    assert!(s.convert_to_pdf("bad.jpg", &Arc::new(vec![0xFF, 0xD8, 0xFF])).is_err());
    assert!(s.convert_to_pdf("bad.pdf", &Arc::new(b"%PDF-1.7 nope".to_vec())).is_err());
    let err = s.convert_to_pdf("locked.pdf", &protected("pw", "o", -1)).unwrap_err();
    assert_eq!(err, EditError::Source("locked.pdf: it is password-protected".into()));
}

#[test]
fn encrypted_documents_open_edit_and_save_encrypted() {
    let bytes = protected("pw", "owner", -1);
    let mut s = Session::new();
    assert!(s.open("x.pdf", None, bytes.clone(), None).is_err(), "needs a password");
    let id = s.open("x.pdf", None, bytes.clone(), Some("pw")).unwrap();
    assert!(s.get(id).unwrap().editable(), "{:?}", s.get(id).unwrap().read_only_reason);
    assert_eq!(s.get(id).unwrap().security_summary().unwrap().method, "AES, 256-bit");
    assert!(s.get(id).unwrap().info.encrypted, "reported as encrypted");
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert_eq!(&saved[..bytes.len()], &bytes[..], "incremental");
    assert!(craft_pdf::cos::Document::open(saved.clone()).is_err(), "still protected after saving");
    let mut s2 = Session::new();
    let id2 = s2.open("x.pdf", None, saved, Some("pw")).unwrap();
    assert_eq!(s2.get(id2).unwrap().info.pages[0].rotation, 90);
}

#[test]
fn the_permissions_password_unlocks_an_open_document() {
    // Only a permissions password (#995, #1077): opens without asking. Changes are allowed,
    // security changes aren't.
    let bytes = protected("", "owner", 0b1100);
    let mut s = Session::new();
    let id = s.open("r.pdf", None, bytes, None).unwrap();
    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Before".into() }).unwrap();
    assert!(!s.get(id).unwrap().allows_security_change());
    assert!(matches!(s.apply(id, Edit::RemoveProtection), Err(EditError::NotPermitted(_))));
    for wrong in ["", "nope"] {
        assert_eq!(s.unlock(id, wrong), Err(EditError::WrongPassword), "{wrong:?}");
    }
    assert!(!s.get(id).unwrap().allows_security_change());
    s.unlock(id, "owner").unwrap();
    let d = s.get(id).unwrap();
    assert!(d.allows_security_change() && d.security_summary().unwrap().owner);
    assert!(d.dirty, "unlocking leaves the unsaved edit alone");
    assert_eq!(d.can_undo(), Some("Change Title"), "and adds no undo step");
    // Undo and redo don't bring the restrictions back.
    s.undo(id).unwrap();
    assert!(s.get(id).unwrap().allows_security_change(), "after undo");
    s.redo(id).unwrap();
    assert!(s.get(id).unwrap().allows_security_change(), "after redo");
    // Neither does saving.
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    assert!(s.get(id).unwrap().allows_security_change(), "after saving");
    s.apply(id, Edit::RemoveProtection).unwrap();
    let plain = s.save_bytes(id).unwrap();
    assert!(craft_pdf::cos::Document::open(plain).unwrap().security().is_none(), "security removed");
}

#[test]
fn unlocking_needs_the_permissions_password_not_the_open_password() {
    let mut s = Session::new();
    let id = s.open("r.pdf", None, protected("open", "perms", 0b0100), Some("open")).unwrap();
    assert_eq!(s.unlock(id, "open"), Err(EditError::WrongPassword));
    s.unlock(id, "perms").unwrap();
    assert!(s.get(id).unwrap().allows_security_change());
    // Nothing to unlock: opened by the owner already, or not encrypted.
    s.unlock(id, "anything").unwrap();
    let plain = s.open("p.pdf", None, Arc::new(fixture(1)), None).unwrap();
    s.unlock(plain, "anything").unwrap();
}

#[test]
fn recovered_documents_reopen_unsaved_at_their_original_path() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::DeletePages { pages: vec![1] }).unwrap();
    let snap = s.recovery_snapshot(id).unwrap();
    // A new session after a crash.
    let mut s2 = Session::new();
    let rid = s2.open(snap.name.clone(), None, snap.bytes.clone(), None).unwrap();
    s2.mark_recovered(rid, Some("/docs/report.pdf".into()));
    let d = s2.get(rid).unwrap();
    assert!(d.dirty);
    assert_eq!(d.path.as_deref(), Some("/docs/report.pdf"));
    assert_eq!(d.info.pages.len(), 1, "the edit survived");
    assert!(s2.autosave_docs().any(|(d, _, dirty)| d == rid && dirty), "listed as unsaved work");
}

#[test]
fn comments_are_added_drawn_threaded_and_undone() {
    let (mut s, id) = session_with(2);
    assert_eq!(pixel(&s, id, 1, 100, 100), [255, 255, 255, 255]);
    s.apply(id, rect_comment(1, [80.0, 80.0, 120.0, 120.0])).unwrap();
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add rectangle"));
    let px = pixel(&s, id, 1, 100, 100);
    assert!(px[0] > 200 && px[1] < 40 && px[2] < 40, "the rectangle is drawn: {px:?}");
    let a = &s.get(id).unwrap().info.annotations;
    assert_eq!(a.len(), 1);
    assert_eq!((a[0].page, a[0].index, a[0].author.as_deref(), a[0].contents.as_deref()), (1, 0, Some("Reviewer"), Some("Look here")));
    assert_eq!(a[0].modified.as_deref().map(|m| m.contains("2023")), Some(true), "dated by the session clock");
    let nm = a[0].name.clone().expect("has an /NM");
    assert_eq!(nm.len(), 36);

    s.apply(id, Edit::ReplyToAnnotation { page: 1, index: 0, text: "Done".into(), author: "Ada".into() }).unwrap();
    s.apply(id, Edit::SetAnnotationStatus { page: 1, index: 0, state: ReviewState::Completed, author: "Ada".into() }).unwrap();
    let a = &s.get(id).unwrap().info.annotations;
    assert_eq!(a.len(), 3);
    assert!(a.iter().filter(|r| r.in_reply_to.as_deref() == Some(nm.as_str())).count() == 2);
    assert!(a.iter().any(|r| r.state.as_deref() == Some("Completed")));
    assert_ne!(a[1].name, a[2].name, "every comment gets its own id");

    s.apply(id, Edit::MoveAnnotation { page: 1, index: 0, dx: 50.0, dy: 0.0 }).unwrap();
    assert_eq!(pixel(&s, id, 1, 100, 100), [255, 255, 255, 255]);
    let px = pixel(&s, id, 1, 150, 100);
    assert!(px[0] > 200 && px[1] < 40, "moved: {px:?}");

    s.apply(id, Edit::DeleteAnnotation { page: 1, index: 0 }).unwrap();
    assert!(s.get(id).unwrap().info.annotations.is_empty(), "replies go with their parent");
    for _ in 0..4 {
        s.undo(id).unwrap();
    }
    assert_eq!(s.get(id).unwrap().info.annotations.len(), 1);
    let px = pixel(&s, id, 1, 100, 100);
    assert!(px[0] > 200 && px[1] < 40, "back where it was: {px:?}");
}

#[test]
fn highlight_multiplies_over_text() {
    let (mut s, id) = session_with(1);
    // "Page 1" is drawn at 20,150 in 24 pt Helvetica.
    let quad = [18.0, 172.0, 100.0, 172.0, 18.0, 145.0, 100.0, 145.0];
    s.apply(
        id,
        Edit::AddAnnotation(NewAnnotation {
            page: 0,
            shape: Shape::TextMarkup { kind: Markup::Highlight, quads: vec![quad] },
            style: Style { color: [1.0, 1.0, 0.0], ..Style::default() },
            contents: String::new(),
            author: String::new(),
        }),
    )
    .unwrap();
    let a = &s.get(id).unwrap().info.annotations[0];
    assert_eq!(a.subtype, "Highlight");
    assert_eq!(a.quads, vec![quad.map(|v| v as f32)]);
    // Background inside the quad turns yellow; text stays dark (multiply).
    let bg = pixel(&s, id, 0, 19, 170);
    assert!(bg[0] > 240 && bg[1] > 240 && bg[2] < 30, "{bg:?}");
}

#[test]
fn text_markup_colour_and_opacity_survive_saving() {
    for (kind, y) in [(Markup::Highlight, 110), (Markup::Underline, 103)] {
        let (mut session, id) = session_with(1);
        let red = [1.0, 0.0, 0.0];
        let blue = [0.0, 0.0, 1.0];
        let shape = Shape::TextMarkup { kind, quads: vec![[30.0, 140.0, 100.0, 140.0, 30.0, 100.0, 100.0, 100.0]] };
        let style = Style { color: red, opacity: 0.25, width: 3., ..Style::default_for(&shape) };
        let width = (kind == Markup::Underline).then_some(style.width);
        session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, shape, style, contents: String::new(), author: String::new() })).unwrap();
        let props = session.get(id).unwrap().comment_props(0, 0).unwrap();
        assert_eq!((props.color, props.opacity, props.width), (Some(red), 0.25, width));
        let [r, g, b, _] = pixel(&session, id, 0, 60, y);
        assert!(r > 245 && (180..205).contains(&g) && (180..205).contains(&b), "{kind:?}: {r}, {g}, {b}");

        session.apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: Some(blue), opacity: Some(0.5), width: None, endings: None }).unwrap();
        let mut reopened = Session::new();
        let saved = reopened.open("markup.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let props = reopened.get(saved).unwrap().comment_props(0, 0).unwrap();
        assert_eq!((props.color, props.opacity, props.width), (Some(blue), 0.5, width));
        let [r, g, b, _] = pixel(&reopened, saved, 0, 60, y);
        assert!((115..145).contains(&r) && (115..145).contains(&g) && b > 245, "{kind:?}: {r}, {g}, {b}");
    }
}

#[test]
fn underline_width_survives_restyling_range_changes_and_flattening() {
    let (mut session, id) = session_with(1);
    let quad = [30., 112., 100., 112., 30., 100., 100., 100.];
    let vertical = [140., 100., 140., 30., 128., 100., 128., 30.];
    let shape = Shape::TextMarkup { kind: Markup::Underline, quads: vec![quad, vertical] };
    let style = Style { width: 8., color: [1., 0., 0.], ..Style::default_for(&shape) };
    session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, shape, style, contents: String::new(), author: String::new() })).unwrap();
    // Both strokes extend beyond the selected text. Neither should be clipped to its quad.
    assert_eq!(pixel(&session, id, 0, 60, 98), [255, 0, 0, 255]);
    assert_eq!(pixel(&session, id, 0, 126, 60), [255, 0, 0, 255]);
    let thick = session.get(id).unwrap().info.annotations[0].rect;
    let change = |width, color| Edit::StyleAnnotation { page: 0, index: 0, color, opacity: None, width, endings: None };
    session.apply(id, change(Some(0.5), None)).unwrap();
    assert_eq!(pixel(&session, id, 0, 60, 98), [255; 4]);
    assert_eq!(session.get(id).unwrap().comment_props(0, 0).unwrap().width, Some(0.5));
    let thin = session.get(id).unwrap().info.annotations[0].rect;
    assert!(thin[0] > thick[0] && thin[1] > thick[1] && thin[2] < thick[2] && thin[3] < thick[3]);
    session.undo(id).unwrap();
    session.apply(id, change(None, Some([0., 0., 1.]))).unwrap();
    assert_eq!(pixel(&session, id, 0, 60, 98), [0, 0, 255, 255]);
    let moved = [30., 82., 100., 82., 30., 70., 100., 70.];
    session.apply(id, Edit::SetMarkupRange { page: 0, index: 0, quads: vec![moved] }).unwrap();
    let mut reopened = Session::new();
    let saved = reopened.open("underline.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
    let doc = reopened.get(saved).unwrap();
    assert_eq!(doc.info.annotations[0].subtype, "Underline");
    assert_eq!(doc.info.annotations[0].quads, vec![moved.map(|v| v as f32)]);
    assert_eq!(doc.comment_props(0, 0).unwrap().width, Some(8.));
    assert_eq!(pixel(&reopened, saved, 0, 60, 68), [0, 0, 255, 255]);
    reopened.apply(saved, Edit::Flatten { comments: true, fields: false }).unwrap();
    assert_eq!(pixel(&reopened, saved, 0, 60, 68), [0, 0, 255, 255]);
}

#[test]
fn pdf_underline_styles_draw_distinct_appearances() {
    let mut rasters = Vec::new();
    for style in UnderlineStyle::ALL {
        let (mut session, id) = session_with(1);
        let shape = Shape::TextMarkup { kind: Markup::Underline, quads: vec![[30., 112., 160., 112., 30., 100., 160., 100.]] };
        let annotation = NewAnnotation {
            page: 0,
            style: Style { width: 2., color: [1., 0., 0.], ..Style::default_for(&shape) },
            shape,
            contents: String::new(),
            author: String::new(),
        };
        session.apply(id, Edit::AddStyledUnderline { annotation, style }).unwrap();
        let draw = |session: &Session, id| {
            let doc = session.get(id).unwrap();
            let mut renderer = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
            let raster = renderer.render(render::RenderRequest { page: 0, scale: 2.0, ..Default::default() });
            assert!(raster.error.is_none(), "{style:?}: {:?}", raster.error);
            raster.rgba
        };
        let raster = draw(&session, id);
        assert!(!rasters.contains(&raster), "{style:?} must draw a distinct stroke");
        assert_eq!(session.get(id).unwrap().underline_style(0, 0), style);

        let other = if style == UnderlineStyle::Wave { UnderlineStyle::DotDotDash } else { UnderlineStyle::Wave };
        session.apply(id, Edit::SetUnderlineStyle { page: 0, index: 0, style: other }).unwrap();
        assert_eq!(session.get(id).unwrap().underline_style(0, 0), other);
        session.undo(id).unwrap();
        assert_eq!(draw(&session, id), raster, "{style:?} after undo");
        session.redo(id).unwrap();
        assert_eq!(session.get(id).unwrap().underline_style(0, 0), other);
        session.undo(id).unwrap();

        let moved = [140., 100., 140., 30., 128., 100., 128., 30.];
        session.apply(id, Edit::SetMarkupRange { page: 0, index: 0, quads: vec![moved] }).unwrap();
        session
            .apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: Some([0., 0., 1.]), opacity: Some(0.5), width: Some(3.), endings: None })
            .unwrap();
        session.apply(id, Edit::MoveAnnotation { page: 0, index: 0, dx: 10., dy: 5. }).unwrap();
        let mut reopened = Session::new();
        let saved = reopened.open("styled underline.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let doc = reopened.get(saved).unwrap();
        assert_eq!(doc.info.annotations[0].subtype, "Underline");
        assert_eq!(doc.info.annotations[0].quads, vec![[150., 105., 150., 35., 138., 105., 138., 35.]]);
        assert_eq!(doc.underline_style(0, 0), style);
        let props = doc.comment_props(0, 0).unwrap();
        assert_eq!((props.width, props.opacity, props.color), (Some(3.), 0.5, Some([0., 0., 1.])));
        let lock = |locked| Edit::LockAnnotation { page: 0, index: 0, locked };
        reopened.apply(saved, lock(true)).unwrap();
        assert!(reopened.apply(saved, Edit::SetUnderlineStyle { page: 0, index: 0, style: other }).is_err());
        assert_eq!(reopened.get(saved).unwrap().underline_style(0, 0), style);
        reopened.apply(saved, lock(false)).unwrap();
        let expected = draw(&reopened, saved);
        reopened.apply(saved, Edit::Flatten { comments: true, fields: false }).unwrap();
        let flattened = draw(&reopened, saved);
        assert!(expected.iter().zip(flattened.iter()).all(|(a, b)| a.abs_diff(*b) <= 2), "{style:?} after flattening");
        rasters.push(raster);
    }
}

#[test]
fn drawn_markup_styles_and_note_icons_survive_saving() {
    let strokes = vec![vec![[80.0, 90.0], [90.0, 100.0], [100.0, 90.0]]];
    for shape in [
        Shape::Rectangle { rect: [80.0, 80.0, 120.0, 120.0] },
        Shape::Ink { strokes: strokes.clone() },
        Shape::Signature { strokes },
        Shape::Note { at: [80.0, 100.0], icon: NoteIcon::Comment },
    ] {
        let (mut session, id) = session_with(1);
        let rectangle = matches!(shape, Shape::Rectangle { .. });
        let note = matches!(shape, Shape::Note { .. });
        let red = [1.0, 0.0, 0.0];
        let green = [0.0, 1.0, 0.0];
        let blue = [0.0, 0.0, 1.0];
        let style = Style { color: red, opacity: 0.5, width: 3.0, fill: rectangle.then_some(green), ..Style::default_for(&shape) };
        session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, shape, style, contents: String::new(), author: String::new() })).unwrap();
        let props = session.get(id).unwrap().comment_props(0, 0).unwrap();
        assert_eq!((props.color, props.opacity, props.width), (Some(red), 0.5, Some(3.0)));
        assert_eq!(props.fill, rectangle.then_some(green));
        assert_eq!(props.icon, note.then_some(NoteIcon::Comment));

        session
            .apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: Some(blue), opacity: Some(0.75), width: Some(5.0), endings: None })
            .unwrap();
        if rectangle {
            session.apply(id, Edit::FillAnnotation { page: 0, index: 0, fill: Some(red) }).unwrap();
        }
        if note {
            session.apply(id, Edit::SetAnnotationInfo { page: 0, index: 0, author: None, subject: None, icon: Some(NoteIcon::Star) }).unwrap();
        }
        let mut reopened = Session::new();
        let saved = reopened.open("markup.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let props = reopened.get(saved).unwrap().comment_props(0, 0).unwrap();
        assert_eq!((props.color, props.opacity, props.width), (Some(blue), 0.75, Some(5.0)));
        assert_eq!(props.fill, rectangle.then_some(red));
        assert_eq!(props.icon, note.then_some(NoteIcon::Star));
    }
}

#[test]
fn imported_markup_properties_read_legacy_border_width() {
    let bytes = pdf_with_annots(&[
        b"<< /Type /Annot /Subtype /Square /Rect [20 20 60 60] /Border [0 0 4] >>",
        b"<< /Type /Annot /Subtype /Ink /Rect [10 70 60 120] /InkList [[20 80 40 100]] /Border [0 0 6 [2 2]] >>",
        b"<< /Type /Annot /Subtype /Square /Rect [20 130 60 170] /Border [0 0 4] /BS << /W 2 >> >>",
        b"<< /Type /Annot /Subtype /Square /Rect [20 180 60 220] /Border [0 0 4] /BS << /S /S >> >>",
    ]);
    let mut session = Session::new();
    let id = session.open("imported-markup.pdf", None, Arc::new(bytes), None).unwrap();
    let doc = session.get(id).unwrap();
    for (index, expected) in [4.0, 6.0, 2.0, 1.0].into_iter().enumerate() {
        assert_eq!(doc.comment_props(0, index).unwrap().width, Some(expected), "annotation {index}");
    }
}

#[test]
fn sticky_note_print_flags_survive_edits_and_saving() {
    let (mut session, id) = session_with(1);
    let shape = Shape::Note { at: [30.0, 95.0], icon: NoteIcon::Comment };
    let note = NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: "A note".into(), author: "Ada".into() };
    session.apply(id, Edit::AddAnnotation(note.clone())).unwrap();
    session.apply(id, rect_comment(0, [80.0, 80.0, 120.0, 120.0])).unwrap();
    let saved_flags = |session: &Session| {
        let doc = craft_pdf::cos::Document::open(session.save_bytes(id).unwrap()).unwrap();
        let page = model::page_at(&doc, 0).unwrap();
        let annots = doc.resolve(page.dict.get(b"Annots").unwrap());
        annots
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| doc.resolve(entry).as_dict().unwrap().get(b"F").and_then(|value| doc.resolve(value).as_int()).unwrap_or(0))
            .collect::<Vec<_>>()
    };
    assert_eq!(saved_flags(&session), [24, 24, 4], "NoZoom and NoRotate stay set on the note and popup");
    assert_eq!(session.get(id).unwrap().note_printable(0, 0), Some(false));
    assert_eq!(session.get(id).unwrap().note_printable(0, 2), None);
    let printed_subtypes = |session: &Session| {
        let mut doc = craft_pdf::cos::Document::open(session.save_bytes(id).unwrap()).unwrap();
        print::keep_printed(&mut doc, print::Content::DocumentAndMarkups);
        annot::summaries(&doc).into_iter().map(|a| a.subtype).collect::<Vec<_>>()
    };
    assert_eq!(printed_subtypes(&session), ["Square"]);
    session.apply(id, Edit::SetNotePrintable { page: 0, index: 0, printable: true }).unwrap();
    assert_eq!(saved_flags(&session), [28, 24, 4]);
    assert_eq!(printed_subtypes(&session), ["Square", "Text"]);
    session.undo(id).unwrap();
    assert_eq!(session.get(id).unwrap().note_printable(0, 0), Some(false));
    session.redo(id).unwrap();
    assert_eq!(session.get(id).unwrap().note_printable(0, 0), Some(true));

    session.apply(id, Edit::MoveAnnotation { page: 0, index: 0, dx: 10.0, dy: 5.0 }).unwrap();
    session.apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: Some([1.0, 0.0, 0.0]), opacity: None, width: None, endings: None }).unwrap();
    session.apply(id, Edit::ReplyToAnnotation { page: 0, index: 0, text: "A reply".into(), author: "Bob".into() }).unwrap();
    assert_eq!(saved_flags(&session)[..3], [28, 24, 4]);
    session.apply(id, Edit::AddPrintableNote(note)).unwrap();
    assert!(saved_flags(&session).ends_with(&[28, 24]), "the new note prints but its popup does not");

    let mut reopened = Session::new();
    let saved = reopened.open("notes.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
    let doc = reopened.get(saved).unwrap();
    assert_eq!(doc.note_printable(0, 0), Some(true));
    let reply = doc.info.annotations.iter().find(|a| a.contents.as_deref() == Some("A reply")).unwrap();
    assert_eq!(reply.parent, Some((0, 0)));
    assert_eq!(doc.note_printable(0, reply.index), None);
}

#[test]
fn flattening_bakes_a_visible_nonprinting_sticky_note_into_page_content() {
    let (mut session, id) = session_with(1);
    let shape = Shape::Note { at: [30.0, 95.0], icon: NoteIcon::Note };
    session
        .apply(
            id,
            Edit::AddAnnotation(NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: String::new(), author: String::new() }),
        )
        .unwrap();
    // Sample the document outline and the open interior to the left of its text lines.
    assert_eq!(pixel(&session, id, 0, 35, 85), [255; 4]);
    let before = pixel(&session, id, 0, 32, 85);
    assert_ne!(before, [255; 4], "the note remains visible on screen");
    session.apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: None, opacity: None, width: Some(5.), endings: None }).unwrap();
    let thick = pixel(&session, id, 0, 35, 85);
    assert_ne!(thick, [255; 4], "a wider stroke covers more of the icon");
    session.apply(id, Edit::Flatten { comments: true, fields: false }).unwrap();
    assert!(session.get(id).unwrap().info.annotations.is_empty());
    assert_eq!(pixel(&session, id, 0, 35, 85), thick, "flattening preserves the wider stroke");
}

#[test]
fn star_note_fills_the_symbol_only_and_rotates_after_reopening() {
    let (mut session, id) = session_with(1);
    let shape = Shape::Note { at: [40., 170.], icon: NoteIcon::Star };
    let style = Style { color: [0.; 3], fill: Some([0., 1., 0.]), ..Style::default_for(&shape) };
    session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, style, shape, contents: "Star".into(), author: "Ada".into() })).unwrap();
    session.apply(id, Edit::ResizeAnnotation { page: 0, index: 0, rect: [40., 50., 160., 170.] }).unwrap();
    assert_eq!(pixel(&session, id, 0, 100, 110), [0, 255, 0, 255]);
    assert_eq!(pixel(&session, id, 0, 55, 155), [255; 4]);
    assert_eq!(pixel(&session, id, 0, 100, 146), [0, 255, 0, 255]);
    assert_eq!(pixel(&session, id, 0, 100, 63), [255; 4]);
    session.apply(id, Edit::TransformNote { page: 0, index: 0, rect: [40., 50., 160., 170.], angle: 90., aspect: 1. }).unwrap();
    let mut reopened = Session::new();
    let saved = reopened.open("star.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
    assert_eq!(reopened.get(saved).unwrap().note_orientation(0, 0), Some([90., 1.]));
    assert_eq!(pixel(&reopened, saved, 0, 100, 110), [0, 255, 0, 255]);
    assert_eq!(pixel(&reopened, saved, 0, 55, 155), [255; 4]);
    assert_eq!(pixel(&reopened, saved, 0, 136, 110), [0, 255, 0, 255]);
    assert_eq!(pixel(&reopened, saved, 0, 53, 110), [255; 4]);
    session.undo(id).unwrap();
    assert_eq!(session.get(id).unwrap().note_orientation(0, 0), Some([0., 1.]));
}

#[test]
fn sticky_note_background_can_be_cleared_without_hiding_the_icon() {
    let (mut session, id) = session_with(1);
    let shape = Shape::Note { at: [30., 95.], icon: NoteIcon::Note };
    let yellow = [1., 1., 0.];
    let style = Style { color: [0.; 3], fill: Some(yellow), ..Style::default_for(&shape) };
    session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, style, shape, contents: "Review".into(), author: "Ada".into() })).unwrap();
    let mut reopened = Session::new();
    let id = reopened.open("notes.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
    assert_eq!(reopened.get(id).unwrap().comment_props(0, 0).unwrap().fill, Some(yellow));
    assert_eq!(pixel(&reopened, id, 0, 45, 85), [255, 255, 0, 255]);
    reopened.apply(id, Edit::FillAnnotation { page: 0, index: 0, fill: None }).unwrap();
    reopened.undo(id).unwrap();
    assert_eq!(pixel(&reopened, id, 0, 45, 85), [255, 255, 0, 255]);
    reopened.redo(id).unwrap();
    let mut saved = Session::new();
    let id = saved.open("clear.pdf", None, reopened.save_bytes(id).unwrap(), None).unwrap();
    let doc = saved.get(id).unwrap();
    assert_eq!(doc.comment_props(0, 0).unwrap().fill, None);
    assert!(!doc.note_has_original_background(0, 0));
    assert_eq!(doc.info.annotations[0].contents.as_deref(), Some("Review"));
    assert_eq!(pixel(&saved, id, 0, 45, 85), [255; 4]);
    assert_ne!(pixel(&saved, id, 0, 32, 85), [255; 4]);
}

#[test]
fn imported_sticky_note_background_changes_preserve_size_and_print_flags() {
    let bytes = pdf_with_annots(&[b"<< /Type /Annot /Subtype /Text /Name /Note /Rect [20 20 46 46] /C [0 0 0] /F 28 >>"]);
    let mut session = Session::new();
    let id = session.open("imported.pdf", None, Arc::new(bytes), None).unwrap();
    assert!(session.get(id).unwrap().note_has_original_background(0, 0));
    let fill = |fill| Edit::FillAnnotation { page: 0, index: 0, fill };
    session.apply(id, fill(None)).unwrap();
    assert!(!session.get(id).unwrap().note_has_original_background(0, 0));
    session.apply(id, fill(Some([0., 0., 1.]))).unwrap();
    session.apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: None, opacity: Some(0.5), width: None, endings: None }).unwrap();
    let mut reopened = Session::new();
    let id = reopened.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
    let doc = reopened.get(id).unwrap();
    assert_eq!(doc.info.annotations[0].rect, [20., 20., 46., 46.]);
    assert_eq!(doc.note_printable(0, 0), Some(true));
    assert_eq!(doc.comment_props(0, 0).unwrap().fill, Some([0., 0., 1.]));
    let [r, g, b, _] = pixel(&reopened, id, 0, 33, 33);
    assert!((115..145).contains(&r) && r == g && b > 245, "{r}, {g}, {b}");
    assert!(reopened.apply(id, fill(Some([0., f64::NAN, 0.]))).is_err());
    reopened.apply(id, Edit::LockAnnotation { page: 0, index: 0, locked: true }).unwrap();
    assert!(reopened.apply(id, fill(None)).is_err());
}

#[test]
fn imported_sticky_note_print_flags_are_preserved_until_edited() {
    let bytes = pdf_with_annots(&[
        b"<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /F 28 /Popup 5 0 R >>",
        b"<< /Type /Annot /Subtype /Popup /Rect [50 20 100 50] /Parent 4 0 R /F 28 >>",
        b"<< /Type /Annot /Subtype /Text /Rect [20 80 40 100] /F 24 >>",
    ]);
    let mut session = Session::new();
    let id = session.open("imported-notes.pdf", None, Arc::new(bytes), None).unwrap();
    assert_eq!(session.get(id).unwrap().note_printable(0, 0), Some(true));
    assert_eq!(session.get(id).unwrap().note_printable(0, 2), Some(false));
    session.apply(id, Edit::SetNotePrintable { page: 0, index: 0, printable: false }).unwrap();
    let saved = craft_pdf::cos::Document::open(session.save_bytes(id).unwrap()).unwrap();
    let flags = |obj| saved.get(craft_pdf::cos::ObjRef::new(obj, 0)).as_dict().unwrap().get(b"F").and_then(craft_pdf::cos::Object::as_int);
    assert_eq!((flags(4), flags(5), flags(6)), (Some(24), Some(28), Some(24)));
}

/// Converting the appearances of comments and form fields needs the permission to comment;
/// converting the page alone needs only the permission to modify.
#[test]
fn converting_colours_of_comments_needs_the_comment_permission() {
    let mut cos = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
    let params = craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes256,
        user_password: "",
        owner_password: "own",
        permissions: !(1 << 5),
        encrypt_metadata: true,
        seed: [7; 32],
    };
    cos.set_encryption_legacy(&params).unwrap();
    let bytes = craft_pdf::cos::write_full(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let mut s = Session::new();
    let id = s.open("locked.pdf", None, Arc::new(bytes), None).unwrap();
    let with = ConvertColours { annotations: true, ..ConvertColours::default() };
    assert_eq!(s.apply(id, Edit::ConvertColours { pages: vec![0], settings: with }), Err(EditError::NotPermitted("comments")));
    let without = s.apply(id, Edit::ConvertColours { pages: vec![0], settings: ConvertColours::default() });
    assert!(!matches!(without, Err(EditError::NotPermitted(_))), "{without:?}");
}

#[test]
fn comment_permission_is_enforced() {
    let mut cos = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
    // Owner "own", empty user password, everything allowed except commenting (bit 6).
    let params = craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes256,
        user_password: "",
        owner_password: "own",
        permissions: !(1 << 5),
        encrypt_metadata: true,
        seed: [7; 32],
    };
    cos.set_encryption_legacy(&params).unwrap();
    let bytes = craft_pdf::cos::write_full(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let mut s = Session::new();
    let id = s.open("locked.pdf", None, Arc::new(bytes), None).unwrap();
    let err = s.apply(id, rect_comment(0, [10.0, 10.0, 50.0, 50.0])).unwrap_err();
    assert_eq!(err, EditError::NotPermitted("comments"));
}

#[test]
fn protect_with_an_open_password_then_save_reopen_and_undo() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::Protect(protection(Some("secret"), None))).unwrap();
    let d = s.get(id).unwrap();
    assert!(d.info.encrypted, "the working file is encrypted: {:?}", d.info.warnings);
    assert_eq!(d.security_summary().unwrap().method, "AES, 256-bit");
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2"], "still viewable in this session");
    let saved = s.save_bytes(id).unwrap();
    assert!(craft_pdf::cos::Document::open(saved.clone()).is_err(), "needs the password");
    s.mark_saved(id, saved.clone(), None).unwrap();
    // Further edits keep working and saving stays encrypted.
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let again = s.save_bytes(id).unwrap();
    let mut s2 = Session::new();
    assert!(s2.open("p.pdf", None, again.clone(), None).is_err());
    let id2 = s2.open("p.pdf", None, again, Some("secret")).unwrap();
    assert_eq!(s2.get(id2).unwrap().info.pages[0].rotation, 90);
    // Nothing is restricted without a permissions password: the opener may remove security.
    assert!(s2.get(id2).unwrap().allows_security_change());
    s2.apply(id2, Edit::RemoveProtection).unwrap();
    let plain = s2.save_bytes(id2).unwrap();
    assert!(craft_pdf::cos::Document::open(plain).is_ok());
}

#[test]
fn combine_source_check_says_why_a_file_cannot_be_combined() {
    let (mut s, id) = session_with(1);
    let plain = s.get(id).unwrap().bytes.clone();
    assert_eq!(crate::combine_source_check(&plain, None), Ok(()));
    // Page assembly withheld (Changes::None) without a password to open it.
    let p = Protection { changes: Changes::None, ..protection(None, Some("boss")) };
    s.apply(id, Edit::Protect(p)).unwrap();
    let locked = s.save_bytes(id).unwrap();
    assert_eq!(crate::combine_source_check(&locked, None), Err(crate::SourceProblem::NotPermitted));
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::Protect(protection(Some("pw"), Some("owner")))).unwrap();
    let secret = s.save_bytes(id).unwrap();
    assert_eq!(crate::combine_source_check(&secret, None), Err(crate::SourceProblem::Password));
    assert_eq!(crate::combine_source_check(&secret, Some("nope")), Err(crate::SourceProblem::WrongPassword));
    // Its open password reads it, but its permissions withhold assembling pages: the owner's
    // password allows it.
    assert_eq!(crate::combine_source_check(&secret, Some("pw")), Err(crate::SourceProblem::NotPermitted));
    assert_eq!(crate::combine_source_check(&secret, Some("owner")), Ok(()));
    // The permissions password lifts the restriction on copying pages.
    assert_eq!(crate::combine_source_check(&locked, Some("boss")), Ok(()));
    // Combining with the passwords: the result opens without any.
    let s = Session::new();
    let sources = vec![("secret".to_string(), secret, None), ("locked".to_string(), locked, None)];
    assert!(s.combine_ranges(&sources).is_err(), "no passwords, no combining");
    let out = s.combine_unlocked(&sources, &[Some("owner"), Some("boss")]).unwrap();
    let combined = craft_pdf::cos::Document::open(out).unwrap();
    assert!(combined.permissions().is_none(), "the combined file is not encrypted");
    assert_eq!(organize::page_count(&combined).unwrap(), 2);
    assert!(matches!(crate::combine_source_check(&Arc::new(b"not a pdf".to_vec()), None), Err(crate::SourceProblem::Unreadable(_))));
}

/// A value its field's font can't draw is kept, and the edit that drew it reports it in
/// `edit_notices` (the interface shows it, tools return it): not a later unrelated edit, not a
/// failed one, and not a value that can be drawn. The form (an inline AcroForm here) asks other
/// viewers to redraw it.
#[test]
fn a_value_its_font_cannot_draw_is_reported_by_the_edit_that_drew_it() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, Arc::new(form_fixture()), None).unwrap();
    let fill = |s: &mut Session, name: &str, v: FieldValue| s.apply(id, Edit::SetFieldValue { name: name.into(), value: v });
    fill(&mut s, "name", FieldValue::Text("张三".into())).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.form[0].value, ["张三"]);
    let [EditNotice::Undrawn(n)] = d.edit_notices.as_slice() else { panic!("{:?}", d.edit_notices) };
    assert_eq!((n.field.as_deref(), n.page, n.ch, n.redrawn_elsewhere), (Some("name"), 0, '张', true));
    let said = d.edit_notices[0].to_string();
    assert!(said.contains("\"张\" (U+5F20)") && said.contains("other PDF viewers redraw"), "{said}");
    fill(&mut s, "ok", FieldValue::Check(true)).unwrap();
    assert!(s.get(id).unwrap().edit_notices.is_empty(), "an unrelated edit reports nothing");
    fill(&mut s, "name", FieldValue::Text("李四".into())).unwrap();
    assert_eq!(s.get(id).unwrap().edit_notices.len(), 1, "a new value is reported again");
    assert!(fill(&mut s, "missing", FieldValue::Text("x".into())).is_err());
    assert!(s.get(id).unwrap().edit_notices.is_empty(), "no stale notice after a failed edit");
    fill(&mut s, "name", FieldValue::Text("Ada".into())).unwrap();
    assert!(s.get(id).unwrap().edit_notices.is_empty());
    let saved = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    assert!(::forms::need_appearances(&saved));
}

#[test]
fn comment_edits_refresh_the_list_exactly_as_a_full_inspection_would() {
    let (mut s, id) = session_with(3);
    let add = |page: usize, shape: Shape, contents: &str| {
        Edit::AddAnnotation(NewAnnotation {
            page,
            shape,
            style: Style::default_for(&Shape::Rectangle { rect: [0.0; 4] }),
            contents: contents.into(),
            author: "Ada".into(),
        })
    };
    s.apply(id, add(0, Shape::Rectangle { rect: [10.0, 10.0, 60.0, 60.0] }, "box")).unwrap();
    s.apply(id, add(1, Shape::TextMarkup { kind: Markup::Highlight, quads: vec![[20.0, 170.0, 90.0, 170.0, 20.0, 150.0, 90.0, 150.0]] }, ""))
        .unwrap();
    s.apply(id, add(1, Shape::TextBox { rect: [10.0, 200.0, 150.0, 240.0], font_size: 11.0 }, "Text box")).unwrap();
    s.apply(id, add(2, Shape::Note { at: [100.0, 280.0], icon: NoteIcon::Comment }, "Sticky")).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 2, index: 0, text: "Reply".into(), author: "Bob".into() }).unwrap();
    s.apply(id, Edit::SetAnnotationStatus { page: 2, index: 0, state: ReviewState::Accepted, author: "Bob".into() }).unwrap();
    s.apply(id, Edit::MarkAnnotation { page: 2, index: 0, marked: true, author: "Bob".into() }).unwrap();
    s.apply(id, Edit::LockAnnotation { page: 1, index: 1, locked: true }).unwrap();
    s.apply(id, Edit::MoveAnnotation { page: 0, index: 0, dx: 5.0, dy: 5.0 }).unwrap();
    s.apply(id, Edit::DeleteAnnotation { page: 1, index: 0 }).unwrap();
    s.undo(id).unwrap();
    let d = s.get(id).unwrap();
    let full = render::inspect(d.bytes.clone(), None).unwrap();
    assert_eq!(format!("{:?}", d.info.annotations), format!("{:?}", full.annotations));
    assert_eq!(d.info.file_size, full.file_size);
    assert_eq!(d.info.annotations.len(), 7);
    assert!(d.info.annotations.iter().any(|a| a.locked));
}

#[test]
fn marker_indexes_match_after_open_and_save_when_requested() {
    let (mut source, source_id) = session_with(1);
    let mut header = HeaderFooter::default();
    header.text[0] = "Header".into();
    source.apply(source_id, Edit::AddHeaderFooter { pages: vec![0], settings: header, replace: false }).unwrap();
    source
        .apply(
            source_id,
            Edit::AddWatermark { pages: vec![0], settings: Watermark { text: "Draft".into(), ..Watermark::default() }, file: None, replace: false },
        )
        .unwrap();
    source
        .apply(
            source_id,
            Edit::AddBackground {
                pages: vec![0],
                settings: Background { color: [0.9, 0.9, 1.0], opacity: 1.0, ..Background::default() },
                replace: false,
                file: None,
            },
        )
        .unwrap();
    source
        .apply(
            source_id,
            Edit::AddText { page: 0, text: AddedText { rect: [20.0, 250.0, 180.0, 280.0], text: "Added note".into(), ..Default::default() } },
        )
        .unwrap();

    let bytes = source.save_bytes(source_id).unwrap();
    let reference = craft_pdf::cos::Document::open(bytes.clone()).unwrap();
    let expected_marks = ::edit::marks_present(&reference);
    let expected_added = ::edit::list_added(&reference);
    source.mark_saved(source_id, bytes.clone(), None).unwrap();
    let refreshed = source.get(source_id).unwrap();
    assert_eq!(refreshed.marks(), expected_marks);
    assert_eq!(refreshed.added(), expected_added);
    let mut reopened = Session::new();
    let reopened_id = reopened.open("marked.pdf", None, bytes, None).unwrap();
    let opened = reopened.get(reopened_id).unwrap();
    assert_eq!(opened.marks(), expected_marks);
    assert_eq!(opened.added(), expected_added);
    assert_eq!(opened.marks().len(), 3);
    assert!(opened.marks().contains(&MarkKind::HeaderFooter));
    assert!(opened.marks().contains(&MarkKind::Watermark));
    assert!(opened.marks().contains(&MarkKind::Background));
    assert_eq!(opened.added().len(), 1);
}

/// A stamp whose reply is locked can still be dragged, so its layers are still prepared: the page
/// beneath is drawn on a copy, where locks don't count. Deleting the stamp is what they refuse.
#[test]
fn a_stamp_with_a_locked_reply_still_has_its_drag_layers() {
    let (mut s, id) = session_with(1);
    s.apply(id, fill_item(Shape::Mark { rect: [30.0, 60.0, 130.0, 66.0], mark: FillMark::Line }, "")).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 0, index: 0, text: "Approved".into(), author: "Bob".into() }).unwrap();
    let reply = s.get(id).unwrap().info.annotations.iter().find(|a| a.parent == Some((0, 0))).expect("the reply").index;
    s.apply(id, Edit::LockAnnotation { page: 0, index: reply, locked: true }).unwrap();
    let doc = s.get(id).unwrap();
    let background = doc.stamp_preview(0, 0).unwrap().expect("the line is a stamp").render_background(1.0).unwrap();
    let px = |p: &render::RenderedPage, x: u32, y: u32| -> [u8; 4] { p.rgba[(((300 - y) * p.width + x) * 4) as usize..][..4].try_into().unwrap() };
    assert!((30..=130).all(|x| px(&background, x, 63) == [255, 255, 255, 255]), "the page beneath has no line");
    assert!(s.apply(id, Edit::DeleteAnnotation { page: 0, index: 0 }).is_err(), "the locked reply keeps the stamp");
}

/// A dragged stamp's layers: the page without it (its text and other comments kept) and the
/// stamp alone on a transparent page. Preparing them changes nothing in the document.
#[test]
fn stamp_preview_layers_split_the_stamp_from_its_page() {
    let (mut s, id) = session_with(1);
    s.apply(id, fill_item(Shape::Mark { rect: [30.0, 60.0, 130.0, 66.0], mark: FillMark::Line }, "")).unwrap();
    s.apply(id, rect_comment(0, [140.0, 40.0, 190.0, 90.0])).unwrap();
    let doc = s.get(id).unwrap();
    let (generation, dirty) = (doc.edit_generation(), doc.dirty);
    let preview = doc.stamp_preview(0, 0).unwrap().expect("the line is a stamp");
    let (stamp, background) = (preview.render_stamp(1.0).unwrap(), preview.render_background(1.0).unwrap());
    let px = |p: &render::RenderedPage, x: u32, y: u32| -> [u8; 4] { p.rgba[(((300 - y) * p.width + x) * 4) as usize..][..4].try_into().unwrap() };
    let line = |x: u32, y: u32| (30..=130).contains(&x) && (59..=67).contains(&y);
    let (mut drawn, mut stray) = (0, Vec::new());
    for y in 1..300 {
        for x in 0..200 {
            match (line(x, y), px(&stamp, x, y)) {
                (true, [.., 255]) => drawn += 1,
                (false, v) if v != [0, 0, 0, 0] => stray.push((x, y)),
                _ => {}
            }
        }
    }
    assert!(drawn > 100, "the line is drawn opaque: {drawn} pixels");
    assert!(stray.is_empty(), "only the line is drawn on its layer: {:?}", &stray[..stray.len().min(8)]);
    assert!((30..=130).all(|x| px(&background, x, 63) == [255, 255, 255, 255]), "the page beneath has no line");
    assert!((138..=142).any(|x| px(&background, x, 65) != [255, 255, 255, 255]), "other comments stay");
    assert!((20..120).any(|x| (150..170).any(|y| px(&background, x, y)[0] < 128)), "the page text stays");
    assert!(doc.stamp_preview(0, 1).unwrap().is_none(), "a rectangle isn't a stamp");
    assert!(doc.stamp_preview(0, 9).unwrap().is_none());
    let doc = s.get(id).unwrap();
    assert_eq!((doc.edit_generation(), doc.dirty, doc.can_undo()), (generation, dirty, Some("Add rectangle")), "the document is unchanged");

    // Another app's comments without appearances: beneath a dragged stamp they are drawn as on
    // screen, and such a stamp has nothing to lay over the page.
    let bare = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Square /Rect [140 40 190 90] /C [1 0 0] >> endobj
5 0 obj << /Type /Annot /Subtype /Stamp /Rect [20 20 80 40] /Name /Draft >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut s = Session::new();
    let id = s.open("bare.pdf", None, Arc::new(bare.to_vec()), None).unwrap();
    s.apply(id, fill_item(Shape::Mark { rect: [30.0, 60.0, 130.0, 66.0], mark: FillMark::Line }, "")).unwrap();
    let doc = s.get(id).unwrap();
    let background = doc.stamp_preview(0, 2).unwrap().expect("the line is a stamp").render_background(1.0).unwrap();
    assert!((138..=142).any(|x| px(&background, x, 65)[..3] == [255, 0, 0]), "the square without an appearance is drawn beneath");
    assert!(doc.stamp_preview(0, 1).unwrap().is_none(), "a stamp without an appearance");
}

/// A moved comment's layer: the comment alone on a transparent page (no page text, no other
/// comment), drawn as on screen, another app's comment without an appearance too. Preparing it
/// changes nothing in the document.
#[test]
fn comment_layer_draws_the_comment_alone() {
    let (mut s, id) = session_with(1);
    s.apply(id, rect_comment(0, [140.0, 40.0, 190.0, 90.0])).unwrap();
    s.apply(id, rect_comment(0, [20.0, 20.0, 60.0, 60.0])).unwrap();
    let doc = s.get(id).unwrap();
    let (generation, dirty) = (doc.edit_generation(), doc.dirty);
    let layer = doc.comment_layer(0, &[0]).unwrap().expect("a rectangle").render(1.0).unwrap();
    let px = |p: &render::RenderedPage, x: u32, y: u32| -> [u8; 4] { p.rgba[(((300 - y) * p.width + x) * 4) as usize..][..4].try_into().unwrap() };
    assert_eq!(px(&layer, 165, 65), [255, 0, 0, 255], "the rectangle is drawn");
    let near = |x: u32, y: u32| (137..=193).contains(&x) && (37..=93).contains(&y);
    let stray: Vec<(u32, u32)> =
        (1..300).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|&(x, y)| !near(x, y) && px(&layer, x, y) != [0, 0, 0, 0]).collect();
    assert!(stray.is_empty(), "only the rectangle is on its layer: {:?}", &stray[..stray.len().min(8)]);
    assert!(doc.comment_layer(0, &[9]).unwrap().is_none(), "no such comment");
    let both = doc.comment_layer(0, &[0, 1]).unwrap().expect("both").render(1.0).unwrap();
    assert_eq!((px(&both, 165, 65), px(&both, 40, 40)), ([255, 0, 0, 255], [255, 0, 0, 255]), "moved together, drawn together");
    let doc = s.get(id).unwrap();
    assert_eq!((doc.edit_generation(), doc.dirty, doc.can_undo()), (generation, dirty, Some("Add rectangle")), "the document is unchanged");

    let bare = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Square /Rect [140 40 190 90] /C [1 0 0] >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut s = Session::new();
    let id = s.open("bare.pdf", None, Arc::new(bare.to_vec()), None).unwrap();
    let layer = s.get(id).unwrap().comment_layer(0, &[0]).unwrap().expect("drawn as on screen").render(1.0).unwrap();
    assert!((138..=142).any(|x| px(&layer, x, 65)[..3] == [255, 0, 0]), "the square without an appearance is drawn");
}

/// #3443: reloading the file (it changed on disk) keeps how the reader shows it. Reading colours
/// reached the new renderer, not just the setting; hidden comments stay hidden. Each setting is
/// checked alone, so neither one rides on the other being changed.
#[test]
fn reload_keeps_reading_colours_and_hidden_comments() {
    let dark_share = |s: &Session, id: DocId| {
        let doc = s.get(id).unwrap();
        doc.set_render_queue(vec![render::RenderRequest { page: 0, kind: render::RequestKind::Pixels, scale: 1.0, ..Default::default() }]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let page = loop {
            if let Some(page) = doc.try_rendered_page() {
                break page;
            }
            assert!(std::time::Instant::now() < deadline, "page render did not finish");
            std::thread::yield_now();
        };
        let (px, _) = page.rgba.as_chunks::<4>();
        px.iter().filter(|p| p[0] < 64 && p[1] < 64 && p[2] < 64).count() as f64 / px.len() as f64
    };
    let (mut s, id) = session_with(1);
    assert!(dark_share(&s, id) < 0.1, "a white page as the file draws it");
    assert!(s.set_reading_colors(id, ReadingColors::WHITE_ON_BLACK));
    assert!(dark_share(&s, id) > 0.9, "white on black");
    s.reload(id, Arc::new(fixture(2))).unwrap();
    assert_eq!(s.reading_colors(id), Some(ReadingColors::WHITE_ON_BLACK));
    assert!(dark_share(&s, id) > 0.9, "the reloaded page is drawn white on black too");
    assert!(!s.get(id).unwrap().comments_hidden());

    let (mut s, id) = session_with(1);
    assert!(s.set_hide_comments(id, true));
    s.reload(id, Arc::new(fixture(2))).unwrap();
    assert!(s.get(id).unwrap().comments_hidden(), "hidden comments stay hidden");
    assert_eq!(s.reading_colors(id), Some(ReadingColors::default()));
    assert!(dark_share(&s, id) < 0.1);
}

/// A zoomed link follows its target page, not its number: deleting a page before the target keeps
/// the link on that page at its zoom. Deleting the target page drops the link's destination, as
/// for any link to a deleted page, and undo brings it back with its zoom.
#[test]
fn a_zoomed_link_follows_its_page_and_loses_it_when_the_page_is_deleted() {
    let (mut s, id) = session_with(3);
    let zoom = LinkZoom::Percent(200.0);
    let rect = [10.0, 10.0, 60.0, 30.0];
    s.apply(id, Edit::AddLink { page: 0, rect, action: LinkAction::Page { page: 2, zoom }, style: LinkStyle::default() }).unwrap();
    let action = |s: &Session| s.get(id).unwrap().links()[0].action.clone();
    s.apply(id, Edit::DeletePages { pages: vec![1] }).unwrap();
    assert_eq!(action(&s), LinkAction::Page { page: 1, zoom }, "the link follows its page");
    s.apply(id, Edit::DeletePages { pages: vec![1] }).unwrap();
    // The destination is removed, not left pointing at a page that is gone.
    assert_eq!(action(&s), LinkAction::Other("no action".into()), "no destination left");
    s.undo(id).unwrap();
    assert_eq!(action(&s), LinkAction::Page { page: 1, zoom }, "undo restores the destination and its zoom");
}

#[test]
fn links_from_urls_and_link_edits() {
    // One page whose text contains a web address.
    let mut objs: Vec<Vec<u8>> =
        vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [4 0 R] /Count 1 /MediaBox [0 0 300 200] >>".to_vec()];
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    objs.push(b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 3 0 R >> >> >>".to_vec());
    let body = b"BT /F1 12 Tf 20 100 Td (Visit www.example.org today) Tj ET";
    objs.push([format!("<< /Length {} >>\nstream\n", body.len()).into_bytes(), body.to_vec(), b"\nendstream".to_vec()].concat());
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let x = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).as_bytes());
    let mut s = Session::new();
    let id = s.open("u.pdf", None, Arc::new(out), None).unwrap();
    let found = s.find_urls(id);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].2, "http://www.example.org");
    s.apply(id, Edit::AddLinks { links: found, style: LinkStyle::default() }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.links().len(), 1);
    assert_eq!(d.info.links.len(), 1, "the viewer follows it");
    assert!(s.find_urls(id).is_empty(), "already linked");
    // Remove all links and undo.
    s.apply(id, Edit::RemoveLinks { pages: None }).unwrap();
    assert!(s.get(id).unwrap().links().is_empty());
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Remove all links"));
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().links().len(), 1);
    // Link Properties and delete.
    let l = s.get(id).unwrap().links()[0].clone();
    s.apply(
        id,
        Edit::SetLink { page: 0, index: l.index, rect: None, action: Some(LinkAction::Page { page: 0, zoom: LinkZoom::FitPage }), style: None },
    )
    .unwrap();
    assert_eq!(s.get(id).unwrap().links()[0].action, LinkAction::Page { page: 0, zoom: LinkZoom::FitPage });
    s.apply(id, Edit::DeleteLink { page: 0, index: l.index }).unwrap();
    assert!(s.get(id).unwrap().links().is_empty());
    assert!(s.apply(id, Edit::RemoveLinks { pages: None }).is_err(), "nothing left to remove");
}

#[test]
fn comments_lock_take_checkmarks_hide_and_summarize() {
    let (mut s, id) = session_with(2);
    s.apply(id, rect_comment(1, [80.0, 80.0, 120.0, 120.0])).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 1, index: 0, text: "Agreed".into(), author: "Ada".into() }).unwrap();
    s.apply(id, Edit::LockAnnotation { page: 1, index: 0, locked: true }).unwrap();
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Lock comment"));
    assert!(s.get(id).unwrap().info.annotations[0].locked);
    assert!(s.apply(id, Edit::MoveAnnotation { page: 1, index: 0, dx: 5.0, dy: 0.0 }).is_err(), "locked comments stay put");
    assert!(s.apply(id, Edit::DeleteAnnotation { page: 1, index: 0 }).is_err(), "and can't be deleted");
    s.apply(id, Edit::SetAnnotationContents { page: 1, index: 0, text: "Still editable".into() }).unwrap();
    s.apply(id, Edit::LockAnnotation { page: 1, index: 0, locked: false }).unwrap();
    s.apply(id, Edit::MoveAnnotation { page: 1, index: 0, dx: 5.0, dy: 0.0 }).unwrap();

    s.apply(id, Edit::MarkAnnotation { page: 1, index: 0, marked: true, author: "Ada".into() }).unwrap();
    let a = &s.get(id).unwrap().info.annotations;
    let mark = a.iter().find(|r| r.is_mark()).expect("a checkmark reply");
    assert_eq!(mark.state.as_deref(), Some("Marked"));

    // Hiding comments drops the rectangle but keeps the page.
    let px = pixel(&s, id, 1, 105, 100);
    assert!(px[0] > 200 && px[1] < 40, "drawn: {px:?}");
    assert!(s.set_hide_comments(id, true));
    assert!(!s.set_hide_comments(id, true));
    assert_eq!(pixel(&s, id, 1, 105, 100), [255, 255, 255, 255]);
    assert!(s.set_hide_comments(id, false));
    assert!(pixel(&s, id, 1, 105, 100)[1] < 40);

    let text = comment_summary("doc.pdf", &s.get(id).unwrap().info.annotations, SummarySort::Page);
    assert!(text.starts_with("Summary of Comments on doc.pdf"));
    assert!(text.contains("Page: 2\nNumber: 1  Author: Reviewer  Subject: Rectangle"), "{text}");
    assert!(text.contains("Still editable") && text.contains("    Agreed"), "{text}");
    assert!(!text.contains("Marked"), "checkmarks aren't listed: {text}");
    let pdf = s.summarize_comments(id, SummarySort::Author).unwrap();
    let n = s.open_new("summary.pdf", pdf).unwrap();
    assert!(!s.get(n).unwrap().info.pages.is_empty());
    assert_eq!(comment_summary("x", &[], SummarySort::Page), "Summary of Comments on x\n\nThis document has no comments.\n");
}

/// Replies thread by their `/IRT` reference, not `/NM`: PyMuPDF names the first comment on every
/// page `fitz-A0`, which used to file every reply under page 1's comment. An `/IRT` to the
/// annotation itself, or to a link (never listed as a comment), leaves it a comment of its own. Both readers (inspect on open, and the
/// comment list the engine refreshes after an edit) must agree.
#[test]
fn replies_thread_by_reference_when_names_repeat_across_pages() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Annots [5 0 R 8 0 R 9 0 R 10 0 R] >> endobj
4 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Annots [6 0 R 7 0 R] >> endobj
5 0 obj << /Type /Annot /Subtype /Text /Rect [20 140 40 160] /NM (fitz-A0) /T (Alpha) /Contents (COVER) >> endobj
6 0 obj << /Type /Annot /Subtype /Text /Rect [20 140 40 160] /NM (fitz-A0) /T (Beta) /Contents (SECOND) >> endobj
7 0 obj << /Type /Annot /Subtype /Text /Rect [20 100 40 120] /NM (fitz-A1) /IRT 6 0 R /T (Gamma) /Contents (ANSWER) >> endobj
8 0 obj << /Type /Annot /Subtype /Text /Rect [20 100 40 120] /NM (fitz-A1) /IRT 8 0 R /T (Delta) /Contents (SELF) >> endobj
9 0 obj << /Type /Annot /Subtype /Link /Rect [200 20 260 40] /Border [0 0 0] /Dest [3 0 R /Fit] >> endobj
10 0 obj << /Type /Annot /Subtype /Text /Rect [20 60 40 80] /NM (fitz-A2) /IRT 9 0 R /T (Echo) /Contents (LINKED) >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("fitz.pdf", None, Arc::new(pdf.to_vec()), None).expect("opens");
    let check = |s: &Session, replies: usize| {
        let all = &s.get(id).unwrap().info.annotations;
        let answer = all.iter().find(|a| a.contents.as_deref() == Some("ANSWER")).unwrap();
        assert_eq!(answer.parent, Some((1, 0)), "{answer:?}");
        let looped = all.iter().find(|a| a.contents.as_deref() == Some("SELF")).unwrap();
        assert!(!looped.is_reply(), "{looped:?}");
        let linked = all.iter().find(|a| a.contents.as_deref() == Some("LINKED")).unwrap();
        assert!(!linked.is_reply(), "{linked:?}");
        let text = comment_summary("fitz.pdf", all, SummarySort::Page);
        let (cover, second) = text.split_once("SECOND").unwrap();
        assert!(!cover.contains("ANSWER"), "page 1's comment has no replies: {text}");
        assert!(cover.contains("Number: 2  Author: Delta"), "the self-reply is a comment of its own: {text}");
        assert!(cover.contains("Number: 3  Author: Echo"), "so is the reply to a link: {text}");
        assert_eq!(second.matches("    Author:").count(), replies, "{text}");
    };
    check(&s, 1);
    s.apply(id, Edit::ReplyToAnnotation { page: 1, index: 0, text: "LATER".into(), author: "Delta".into() }).unwrap();
    check(&s, 2);
}

/// A comment listed through a reference chain (`/Annots [5 0 R]`, `5 0 obj 6 0 R`) keeps its
/// replies after an edit, whether their `/IRT` names the comment or the chain, as on open.
#[test]
fn replies_thread_through_a_reference_chain_after_an_edit() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Annots [5 0 R 7 0 R 8 0 R 9 0 R] >> endobj
5 0 obj 6 0 R endobj
6 0 obj << /Type /Annot /Subtype /Text /Rect [20 140 40 160] /NM (one) /Contents (CHAINED) >> endobj
7 0 obj << /Type /Annot /Subtype /Text /Rect [20 120 40 130] /IRT 6 0 R /Contents (TO THE COMMENT) >> endobj
8 0 obj << /Type /Annot /Subtype /Text /Rect [20 100 40 110] /IRT 5 0 R /Contents (THROUGH THE CHAIN) >> endobj
9 0 obj << /Type /Annot /Subtype /Text /Rect [20 60 40 80] /NM (two) /Contents (PLAIN) >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("chain.pdf", None, Arc::new(pdf.to_vec()), None).expect("opens");
    let check = |s: &Session| {
        let all = &s.get(id).unwrap().info.annotations;
        let comment = all.iter().find(|a| a.contents.as_deref() == Some("CHAINED")).expect("listed");
        assert_eq!((comment.page, comment.index, comment.is_reply()), (0, 0, false), "{all:?}");
        for reply in ["TO THE COMMENT", "THROUGH THE CHAIN"] {
            let a = all.iter().find(|a| a.contents.as_deref() == Some(reply)).expect("listed");
            assert_eq!((a.parent, a.in_reply_to.as_deref()), (Some((0, 0)), Some("one")), "{reply}: {all:?}");
        }
    };
    check(&s);
    s.apply(id, Edit::ReplyToAnnotation { page: 0, index: 3, text: "LATER".into(), author: "Delta".into() }).unwrap();
    check(&s);
}

/// #820: the generated summary includes replies to replies, indented one level deeper.
#[test]
fn comment_summary_includes_replies_to_replies() {
    let (mut s, id) = session_with(1);
    s.apply(id, rect_comment(0, [40.0, 40.0, 90.0, 90.0])).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 0, index: 0, text: "FIRST_REPLY".into(), author: "A".into() }).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 0, index: 1, text: "NESTED_REPLY".into(), author: "B".into() }).unwrap();
    let text = comment_summary("doc.pdf", &s.get(id).unwrap().info.annotations, SummarySort::Page);
    assert!(text.contains("FIRST_REPLY"), "{text}");
    assert!(text.contains("NESTED_REPLY"), "replies to replies are summarized: {text}");
    assert!(text.contains("        NESTED_REPLY"), "the nested reply is indented under its parent: {text}");
}

/// ISO 32000-2 §12.5.6.2: a group subordinate (`/RT /Group`) is part of its primary's comment,
/// not a reply: the summary leaves it out and writes the replies to it as the comment's.
#[test]
fn comment_summary_leaves_group_members_out_and_keeps_their_replies() {
    let (mut s, id) = session_with(1);
    s.apply(id, rect_comment(0, [40.0, 40.0, 90.0, 90.0])).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 0, index: 0, text: "MEMBER_TEXT".into(), author: "Bob".into() }).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 0, index: 1, text: "REPLY_TO_MEMBER".into(), author: "Carol".into() }).unwrap();
    let mut all = s.get(id).unwrap().info.annotations.clone();
    all.iter_mut().find(|a| a.contents.as_deref() == Some("MEMBER_TEXT")).unwrap().grouped = true;
    let text = comment_summary("doc.pdf", &all, SummarySort::Page);
    assert!(!text.contains("MEMBER_TEXT") && !text.contains("Bob"), "{text}");
    assert!(text.lines().any(|l| l == "    REPLY_TO_MEMBER"), "the reply is the comment's, one level in: {text}");
}

/// The summary follows `/IRT` down from a comment at most 64 steps, group subordinates included:
/// a reply under a longer chain of subordinates is left out, one under a short chain is written,
/// and a subordinate listed at its own primary's position (a loop, from a malformed listing)
/// ends the walk.
#[test]
fn comment_summary_follows_a_group_chain_a_bounded_number_of_steps() {
    let (mut s, id) = session_with(1);
    s.apply(id, rect_comment(0, [40.0, 40.0, 90.0, 90.0])).unwrap();
    let top = s.get(id).unwrap().info.annotations.iter().find(|a| a.is_comment()).unwrap().clone();
    let at = |a: &render::Annotation| (a.page, a.index);
    let under = |index: usize, parent: (usize, usize), grouped: bool, text: &str| render::Annotation {
        index,
        parent: Some(parent),
        grouped,
        contents: Some(text.into()),
        ..top.clone()
    };
    for (members, written) in [(10, true), (100, false)] {
        let mut all = vec![top.clone()];
        let mut up = at(&top);
        for k in 0..members {
            let m = under(1000 + k, up, true, "MEMBER");
            up = at(&m);
            all.push(m);
        }
        all.push(under(5000, up, false, "DEEP_REPLY"));
        let text = comment_summary("doc.pdf", &all, SummarySort::Page);
        assert_eq!(text.contains("DEEP_REPLY"), written, "{members}: {text}");
        assert!(!text.contains("MEMBER"), "{members}: {text}");
    }
    let looped = vec![top.clone(), under(top.index, at(&top), true, "LOOP")];
    let text = comment_summary("doc.pdf", &looped, SummarySort::Page);
    assert!(!text.contains("LOOP"), "{text}");
}

#[test]
fn signing_saving_trusting_and_commenting_afterwards() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(2)), None).unwrap();
    assert!(s.get(id).unwrap().signatures.is_empty());
    let opts = SignOptions { page: 1, rect: Some([20.0, 20.0, 180.0, 60.0]), reason: Some("Approved".into()), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    s.mark_signed(id, signed, Some("/tmp/signed.pdf".into())).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.name, "signed.pdf");
    assert!(doc.is_signed() && !doc.dirty && doc.can_undo().is_none(), "signing can't be undone");
    let sig = &doc.signatures[0];
    assert_eq!((sig.status, sig.page, sig.date.as_deref()), (SignatureStatus::Unknown, Some(1), Some("D:20270115080000Z")));
    assert_eq!(s.save_full_bytes(id).unwrap_err(), EditError::Signed);
    // Trusting the signer makes it valid; a later comment is permitted.
    s.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    assert_eq!(s.get(id).unwrap().signatures[0].status, SignatureStatus::Valid);
    s.apply(id, rect_comment(0, [80.0, 80.0, 120.0, 120.0])).unwrap();
    let sig = &s.get(id).unwrap().signatures[0];
    let comments = sign::Modification::Allowed(vec![sign::kind::COMMENTS]);
    assert_eq!((sig.status, sig.modification.clone()), (SignatureStatus::Valid, comments));
    // Saving keeps the signature (incremental).
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    assert_eq!(s.get(id).unwrap().signatures[0].status, SignatureStatus::Valid);
    // Edits that would need a full rewrite are refused, and change nothing.
    let before = s.get(id).unwrap().can_undo().map(str::to_owned);
    assert!(matches!(s.apply(id, Edit::Sanitize), Err(EditError::SignedRewrite(_))));
    assert!(!s.get(id).unwrap().dirty && s.get(id).unwrap().can_undo().map(str::to_owned) == before);
}

#[test]
fn named_layers_show_beside_comments_that_need_appearances() {
    // A comment without an appearance makes the display copy for its own sake; the signature's
    // state is drawn into that same copy.
    use craft_pdf::cos::{ObjRef, Object};
    let (signer, anchor) = test_identity();
    let mut cos = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let square = cos.add(craft_pdf::cos::Lexer::new(b"<< /Type /Annot /Subtype /Square /Rect [10 10 60 60] /C [1 0 0] >>", 0).object().unwrap());
    cos.update_dict(ObjRef::new(3, 0), |page| page.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(ObjRef::new(4, 0)), Object::Ref(square)])))
        .unwrap();
    let signed = Arc::new(sign_prepared(&mut cos, &signer, "D:20261002120000+01'00'"));
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("commented.pdf", None, signed, None).unwrap();
    s.set_trusted_certificates(vec![anchor]);
    let shown = craft_pdf::cos::Document::open(s.get(id).unwrap().display.clone()).unwrap();
    assert!(shown.get(square).as_dict().is_some_and(|d| d.contains(b"AP")), "the comment's appearance is in the same copy");
    assert!(s.get(id).unwrap().signatures[0].verdict_shown);
    let green = pixels_near(&displayed_pixels(&s, id), VALID_GREEN);
    assert!(green > 500, "{green} green pixels");
}

#[test]
fn background_open_uses_the_current_trust_at_commit() {
    let (signer, anchor) = test_identity();
    let mut cos = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let signed = Arc::new(sign_prepared(&mut cos, &signer, "D:20261002120000+01'00'"));
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let prepared = s.open_context().prepare_open("background.pdf", None, signed, None).unwrap();
    s.set_trusted_certificates(vec![anchor]);
    let id = s.commit_open(prepared);
    let sig = &s.get(id).unwrap().signatures[0];
    assert!(sig.status == SignatureStatus::Valid && sig.verdict_shown);
    let exported = exported_text(&s, id);
    assert!(exported.contains("Signature valid"), "{exported}");
}

#[test]
fn background_open_uses_the_current_trust_and_language_at_commit() {
    // Both changed while the document was prepared: the state and its words are both the new ones.
    let (signer, anchor) = test_identity();
    let mut cos = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let signed = Arc::new(sign_prepared(&mut cos, &signer, "D:20261002120000+01'00'"));
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let prepared = s.open_context().prepare_open("background.pdf", None, signed, None).unwrap();
    s.set_trusted_certificates(vec![anchor]);
    s.set_signature_captions(StatusCaptions {
        valid: "Signatur gültig".into(),
        unknown: "Gültigkeit unbekannt".into(),
        invalid: "Signatur ungültig".into(),
    });
    let id = s.commit_open(prepared);
    assert_eq!(s.get(id).unwrap().signatures[0].status, SignatureStatus::Valid);
    let exported = exported_text(&s, id);
    assert!(exported.contains("Signatur gültig"), "{exported}");
}

#[test]
fn background_open_uses_the_current_caption_language_at_commit() {
    let (mut s, id) = trusted_named_layer_session();
    let bytes = s.get(id).unwrap().bytes.clone();
    let prepared = s.open_context().prepare_open("background.pdf", None, bytes, None).unwrap();
    s.set_signature_captions(StatusCaptions {
        valid: "Signatur gültig".into(),
        unknown: "Gültigkeit unbekannt".into(),
        invalid: "Signatur ungültig".into(),
    });
    let later = s.commit_open(prepared);
    let exported = exported_text(&s, later);
    assert!(exported.contains("Signatur gültig"), "{exported}");
    assert!(s.get(later).unwrap().signatures[0].verdict_shown);
    assert!(!s.get(later).unwrap().dirty);
}

/// Edit reads a scan that only has comments on it, not a page with real text and a picture
/// (`native_text_only`): a text box over the picture is not the page's text, page content is.
#[test]
fn native_text_only_ignores_comments_but_not_page_text() {
    if ocr::Models::find().is_none() {
        eprintln!("skipped: default OCR models not installed");
        return;
    }
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let text = s.create_from_text("t", "The quick brown fox jumps over the lazy dog.").unwrap();
    let id = s.open("text.pdf", None, text, None).unwrap();
    let png = export::Exporter::new(s.get(id).unwrap()).png(0, 150.0).unwrap();
    let scan = s.create_from_images(&[("scan.png".into(), png)]).unwrap();
    let comment_only = |s: &mut Session| {
        let id = s.open("scan.pdf", None, scan.clone(), None).unwrap();
        let (w, h) = {
            let p = &s.get(id).unwrap().info.pages[0];
            (p.width as f64, p.height as f64)
        };
        let shape = annot::Shape::TextBox { rect: [w * 0.1, h * 0.75, w * 0.9, h * 0.85], font_size: 18.0 };
        s.apply(
            id,
            Edit::AddAnnotation(NewAnnotation {
                page: 0,
                style: annot::Style::default_for(&shape),
                shape,
                contents: "Invoice reference 4711".into(),
                author: "Test".into(),
            }),
        )
        .unwrap();
        id
    };
    let native = ocr::OcrSettings { native_text_only: true, ..Default::default() };

    // A comment over the picture: the default run counts it as text and skips the page, the
    // native-text run reads the picture.
    let id = comment_only(&mut s);
    let skipped = s.recognize_text(id, &[], ocr::OcrSettings::default()).unwrap();
    assert!(skipped[0].skipped.is_some(), "a comment is text for the default run");
    let found = s.recognize_text(id, &[], native.clone()).unwrap();
    assert_eq!(found[0].skipped, None, "{:?}", found[0]);
    assert!(found[0].text().to_lowercase().contains("brown"), "{:?}", found[0]);

    // Page content over the picture is the page's own text: skipped, whatever the setting.
    let id = comment_only(&mut s);
    let (w, h) = {
        let p = &s.get(id).unwrap().info.pages[0];
        (p.width as f64, p.height as f64)
    };
    let note = AddedText { rect: [w * 0.1, h * 0.6, w * 0.9, h * 0.7], text: "Page text".into(), size: 18.0, ..Default::default() };
    s.apply(id, Edit::AddText { page: 0, text: note }).unwrap();
    let skipped = s.recognize_text(id, &[], native).unwrap();
    assert!(skipped[0].skipped.is_some(), "{:?}", skipped[0]);
}

/// Measurement edits are single undoable steps that leave the file unchanged when they fail, and
/// respect the document's annotation permissions.
#[test]
fn measurement_edits_are_transactional_and_honour_annotation_permissions() {
    let mut session = Session::default();
    let id = session.open("plan.pdf", None, Arc::new(fixture(1)), None).unwrap();
    let m = measure::NewMeasurement {
        page: 0,
        kind: measure::Kind::Distance,
        points: vec![[10.0, 20.0], [40.0, 60.0]],
        scale: measure::Scale::new(0.1, "m", 2).unwrap(),
        style: Style::default(),
        label: "Wall".into(),
        author: "Tester".into(),
    };
    session.apply(id, Edit::AddMeasurement(m.clone())).unwrap();
    let before = session.get(id).unwrap().bytes.clone();
    assert_eq!(session.get(id).unwrap().measurements().unwrap().measurements[0].reading.label, "5.00 m");
    let mut invalid = m.clone();
    invalid.points[1][0] = f64::INFINITY;
    assert!(session.apply(id, Edit::AddMeasurement(invalid)).is_err());
    assert_eq!(session.get(id).unwrap().bytes, before);
    session.undo(id).unwrap();
    assert!(session.get(id).unwrap().measurements().unwrap().measurements.is_empty());
    session.redo(id).unwrap();
    assert_eq!(session.get(id).unwrap().bytes, before);
    let p = craft_pdf::cos::Permissions { bits: 0, owner: false, revision: 3 };
    assert_eq!(check_permission(&Edit::AddMeasurement(m), &p), Err(EditError::NotPermitted("comments")));
    assert_eq!(
        check_permission(
            &Edit::SetMeasurementScale { page: 0, bbox: [0.0, 0.0, 100.0, 100.0], name: "Detail".into(), scale: measure::Scale::default() },
            &p
        ),
        Err(EditError::NotPermitted("comments"))
    );
}

/// A field's exit is noted as run (for the focus loss to skip) only when an exit script ran:
/// with every script skipped, as when the event's budget is spent or a script ran away, nothing
/// is noted and the next focus loss runs the exit.
#[test]
fn on_changes_notes_only_the_exits_that_ran() {
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    let doc = s.get(id).unwrap();
    let mut cos = doc.editor.as_ref().unwrap().cos.clone();
    let tpl = doc.xfa_template.clone().unwrap();
    let names = vec!["probe".to_string()];
    let mut exited = Vec::new();
    let mut out = crate::js::JsOutput::default();
    let mut stopped = crate::xfa::XfaRun {
        page_count: 1,
        out: &mut out,
        datasets: None,
        ran_away: true,
        highlight: false,
        time_scale: 1,
        answers: Default::default(),
        relaid: false,
    };
    crate::xfa::on_changes(&mut cos, &tpl, &names, &Default::default(), &mut stopped, &mut exited).unwrap();
    assert!(exited.is_empty(), "no exit ran: {exited:?}");
    let mut out = crate::js::JsOutput::default();
    let mut running = crate::xfa::XfaRun {
        page_count: 1,
        out: &mut out,
        datasets: None,
        ran_away: false,
        highlight: false,
        time_scale: 1,
        answers: Default::default(),
        relaid: false,
    };
    crate::xfa::on_changes(&mut cos, &tpl, &names, &Default::default(), &mut running, &mut exited).unwrap();
    assert_eq!(exited.len(), 1, "the exit ran: {exited:?}");
}

/// #260 (page 7): comments without an appearance stream, here a FreeText box (`/C` background,
/// blue `/DA` text) and an Ink stroke, weren't drawn. The page view now draws them from
/// appearances made for display only; the working file and what Save writes stay as they were.
#[test]
fn comments_without_appearances_are_drawn_but_not_saved() {
    let objs: Vec<&[u8]> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>",
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>",
        b"<< /Type /Annot /Subtype /FreeText /Rect [20 200 180 260] /Contents (Box) /DA (/Helv 10 Tf 0 0 1 rg) /Border [0 0 1] /C [.85 .47 .02] >>",
        b"<< /Type /Annot /Subtype /Ink /Rect [20 20 180 120] /InkList [[30 30 100 110 170 30]] /Border [0 0 4] /C [0 .6 0] >>",
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        bytes.extend_from_slice(o);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        bytes.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    let original = Arc::new(bytes);
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("comments.pdf", None, original.clone(), None).expect("opens");
    let check = |s: &Session| {
        let p = shown(s, id, 0);
        let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
        // y down: the FreeText box spans rows 40..100, the Ink apex is at (100, 190).
        assert_eq!(px(100, 90), vec![217, 120, 5, 255], "the FreeText background");
        // On the apex row: Ink is drawn as a curve through its points (#374), level at the apex.
        assert_eq!(px(100, 190), vec![0, 153, 0, 255], "the Ink stroke");
    };
    check(&s);
    let doc = s.get(id).unwrap();
    assert!(Arc::ptr_eq(&doc.bytes, &original), "the working file is the file as opened");
    assert!(!Arc::ptr_eq(&doc.display, &doc.bytes) && Arc::ptr_eq(&doc.export_source().bytes, &doc.display), "page images show it too");
    // After an edit (a scoped refresh) they are still drawn, and Save writes no appearances.
    s.apply(id, rect_comment(0, [150.0, 270.0, 190.0, 290.0])).unwrap();
    check(&s);
    let saved = s.save_bytes(id).unwrap();
    let reopened = craft_pdf::cos::Document::open(saved).unwrap();
    for r in [craft_pdf::cos::ObjRef::new(4, 0), craft_pdf::cos::ObjRef::new(5, 0)] {
        assert!(reopened.get(r).as_dict().is_some_and(|d| !d.contains(b"AP")), "{r:?} is saved without /AP");
    }
}

/// Rubber stamps without an appearance are drawn from their `/Name` (ISO 32000-2 Table 184), in
/// the colour of the stamp they name; an unknown name gets a grey placeholder; a stamp's own
/// artwork is drawn as it is. Display only: Save writes the file without new appearances.
#[test]
fn stamps_without_appearances_draw_the_stamp_they_name() {
    let (original, expected) = stamps_without_appearances();
    let mut s = Session::new();
    let id = s.open("stamps.pdf", None, original.clone(), None).expect("opens");
    let p = shown(&s, id, 0);
    for (i, (rect, family)) in expected.iter().enumerate() {
        let mut counts = std::collections::HashMap::new();
        for y in (792.0 - rect[3]) as u32..(792.0 - rect[1]) as u32 {
            for x in rect[0] as u32..rect[2] as u32 {
                let px = &p.rgba[((y * p.width + x) * 4) as usize..][..4];
                if let Some(f) = colour_family(px) {
                    *counts.entry(f).or_insert(0) += 1;
                }
            }
        }
        let total: u32 = counts.values().sum();
        let main = counts.iter().max_by_key(|(_, n)| **n).map(|(f, _)| *f);
        assert!(total > 300, "stamp {i} draws ink inside its /Rect: {counts:?}");
        assert_eq!(main, Some(*family), "stamp {i} is drawn in its colour: {counts:?}");
    }
    let saved = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    for n in 4..20 {
        assert!(saved.get(craft_pdf::cos::ObjRef::new(n, 0)).as_dict().is_some_and(|d| !d.contains(b"AP")), "{n} is saved without /AP");
    }
}

#[test]
fn aes256_open_passwords_that_saslprep_changes_protect_and_reopen_as_typed() {
    for (typed, prepared) in SASLPREP_CHANGES {
        let (mut s, id) = session_with(1);
        // The renderer used to take the password as typed, so the protected file didn't reopen
        // and the edit was rolled back: "the password is incorrect".
        s.apply(id, Edit::Protect(protection(Some(typed), None))).unwrap_or_else(|e| panic!("{typed:?}: {e:?}"));
        assert!(s.get(id).unwrap().info.encrypted, "{typed:?}");
        assert_eq!(page_texts(&s, id), ["Page 1"], "{typed:?}");
        let saved = s.save_bytes(id).unwrap();
        for pw in [typed, prepared] {
            let mut again = Session::new();
            let reopened = again.open("x.pdf", None, saved.clone(), Some(pw)).unwrap_or_else(|e| panic!("{typed:?} as {pw:?}: {e:?}"));
            assert_eq!(page_texts(&again, reopened), ["Page 1"], "{typed:?} as {pw:?}");
        }
        assert!(matches!(Session::new().open("x.pdf", None, saved, Some("cafe")), Err(OpenError::WrongPassword)), "{typed:?}");
    }
}

#[test]
fn aes256_files_whose_passwords_saslprep_changes_open_as_typed() {
    // A fullwidth Ｏ: SASLprep makes the owner password "Owner".
    let (owner, owner_prepared) = ("\u{FF2F}wner", "Owner");
    for (typed, prepared) in SASLPREP_CHANGES {
        // craft-pdf keys the file on the SASLprep forms, as ISO 32000-2 asks.
        let mut cos = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
        let params = craft_pdf::cos::NewEncryption {
            algorithm: craft_pdf::cos::Algorithm::Aes256,
            user_password: typed,
            owner_password: owner,
            permissions: -1,
            encrypt_metadata: true,
            seed: [7; 32],
        };
        cos.set_encryption_legacy(&params).unwrap();
        let bytes = Arc::new(craft_pdf::cos::write_full(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap());
        let mut s = Session::new();
        // craft-pdf accepts the password as typed (it applies SASLprep); the renderer used to
        // refuse it, so the session called it a wrong password.
        for pw in [typed, prepared, owner, owner_prepared] {
            let id = s.open("x.pdf", None, bytes.clone(), Some(pw)).unwrap_or_else(|e| panic!("{typed:?} as {pw:?}: {e:?}"));
            assert_eq!(page_texts(&s, id), ["Page 1"], "{typed:?} as {pw:?}");
            assert!(s.get(id).unwrap().info.encrypted, "{typed:?} as {pw:?}");
        }
        assert!(matches!(s.open("x.pdf", None, bytes, Some("cafe")), Err(OpenError::WrongPassword)), "{typed:?}");
    }
}

/// #9322 review: an edit doesn't lift the refusal. The signing step can make the first edit (a
/// field typed while the save picker is open, a form script run before signing) with no redraw,
/// so the page the signer saw is still the damaged file's. Signing with a timestamp and a document
/// timestamp, which write the same rebuilt graph, refuse too; once the file is saved, all three go
/// ahead.
#[test]
fn an_edited_rebuilt_file_reaching_two_generations_is_saved_before_it_is_signed_or_stamped() {
    let (digital_id, _) = test_identity();
    let opts = || SignOptions { rect: None, ..SignOptions::default() };
    let refused = |r: Result<Arc<Vec<u8>>, EditError>| matches!(&r, Err(EditError::Sign(m)) if m.contains("save it first"));
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("rebuilt.pdf", None, Arc::new(rebuilt_cover_file("[4 0 R 4 1 R]")), None).unwrap();
    s.apply(id, rect_comment(0, [150.0, 20.0, 190.0, 60.0])).unwrap();
    assert!(s.get(id).unwrap().editor.as_ref().unwrap().cos.is_modified(), "the comment is an unsaved edit");
    assert!(refused(s.sign(id, &digital_id, opts())), "an edit is not a save");
    assert!(refused(s.sign_with_timestamp(id, &digital_id, opts(), &UnaskedTsa)), "signing with a timestamp");
    assert!(refused(s.timestamp_document(id, &UnaskedTsa, String::new())), "a document timestamp");
    let saved = s.save_bytes(id).unwrap();
    s.check_save(id, &saved).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    let signed = s.sign(id, &digital_id, opts()).unwrap();
    let mut t = Session::new().with_clock(|| 1_800_000_000);
    let tid = t.open("signed.pdf", None, signed, None).unwrap();
    assert!(t.get(tid).unwrap().is_signed());
    assert!(shows_the_cover(&t, tid), "the signed file shows the cover");
    // Saved, the timestamp paths go as far as asking the authority.
    for stamped in [s.sign_with_timestamp(id, &digital_id, opts(), &UnaskedTsa), s.timestamp_document(id, &UnaskedTsa, String::new())] {
        match stamped {
            Err(e) => assert!(e.to_string().contains("the authority was asked"), "refused before asking: {e}"),
            Ok(_) => panic!("the authority that refuses every request answered"),
        }
    }
}

#[test]
fn a_phone_photo_used_as_a_custom_stamp_is_embedded_upright() {
    let mut session = Session::new();
    let blank = session.create_blank(300.0, 400.0, 1).unwrap();
    let id = session.open_new("form.pdf", blank).unwrap();
    // A click places the stamp at its natural size: 30 x 20 pt as stored, 20 x 30 pt upright.
    // Named "Signature" so `signature_image` finds its picture.
    let file = MarkFile { name: "photo.jpg".into(), bytes: Arc::new(phone_jpeg()), page: 0 };
    let stamp =
        Edit::AddCustomStamp { page: 0, rect: [100.0, 100.0, 100.0, 100.0], name: "Signature".into(), file, author: "Ada".into(), line: None };
    session.apply(id, stamp).unwrap();
    let cos = &session.get(id).unwrap().editor.as_ref().unwrap().cos;
    let picture = annot::signature_image(cos, 0, 0).unwrap().unwrap();
    let obj = cos.get(picture);
    let craft_pdf::cos::Object::Stream(s) = &*obj else { panic!() };
    assert_eq!((s.dict.int(b"Width"), s.dict.int(b"Height")), (Some(20), Some(60)));
    let rect = annot::summaries(cos)[0].rect;
    assert!(((rect[2] - rect[0]) - 20.0).abs() < 0.01 && ((rect[3] - rect[1]) - 30.0).abs() < 0.01, "{rect:?}");
}

/// Import comments with a PDF chosen copies that PDF's comments in one undoable step, and refuses
/// a PDF that has none.
#[test]
fn importing_a_pdf_copies_its_comments() {
    let mut s = Session::new();
    let id = s.open("doc.pdf", None, Arc::new(pdf_with_annots(&[])), None).unwrap();
    let review = pdf_with_annots(&[
        b"<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (from the review) /P 3 0 R >>",
        b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI (https://example.com/) >> /P 3 0 R >>",
    ]);
    s.apply(id, Edit::ImportData { name: "review.pdf".into(), bytes: Arc::new(review.clone()) }).unwrap();
    let contents = |s: &Session| s.get(id).unwrap().info.annotations.iter().map(|a| a.contents.clone()).collect::<Vec<_>>();
    assert_eq!(contents(&s), [Some("from the review".to_string())], "the comment, not the link");
    assert_eq!(s.undo(id).unwrap().to_string(), "Import review.pdf");
    assert!(s.get(id).unwrap().info.annotations.is_empty());

    // Bytes before the header, as the reader allows them.
    let prefixed = [b"\r\n  \n".as_slice(), &review].concat();
    s.apply(id, Edit::ImportData { name: "prefixed.pdf".into(), bytes: Arc::new(prefixed) }).unwrap();
    assert_eq!(contents(&s), [Some("from the review".to_string())]);
    s.undo(id).unwrap();

    let links = pdf_with_annots(&[b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /P 3 0 R >>"]);
    let err = s.apply(id, Edit::ImportData { name: "links.pdf".into(), bytes: Arc::new(links.clone()) }).unwrap_err();
    assert_eq!(err.to_string(), xfdf::DataError::NothingImported.to_string());
    // A PDF that needs a password is refused with that reason, with or without bytes before its header.
    let mut locked = craft_pdf::cos::Document::open(Arc::new(review)).unwrap();
    locked
        .set_encryption_legacy(&craft_pdf::cos::NewEncryption {
            algorithm: craft_pdf::cos::Algorithm::Aes256,
            user_password: "u",
            owner_password: "o",
            permissions: 0,
            encrypt_metadata: true,
            seed: [1; 32],
        })
        .unwrap();
    let locked = craft_pdf::cos::write_full(&locked, &Default::default()).unwrap();
    for bytes in [locked.clone(), [b"\n".as_slice(), &locked].concat()] {
        let err = s.apply(id, Edit::ImportData { name: "locked.pdf".into(), bytes: Arc::new(bytes) }).unwrap_err();
        assert_eq!(err.to_string(), EditError::Source("locked.pdf: it is password-protected".into()).to_string());
    }

    // An XFDF file that mentions the PDF header is still read as XFDF.
    let xfdf = r#"<?xml version="1.0"?><!-- exported from a file starting %PDF-1.7 --><xfdf xmlns="http://ns.adobe.com/xfdf/"><annots><text page="0" name="n1" rect="10,10,30,30"><contents>from the data file</contents></text></annots></xfdf>"#;
    s.apply(id, Edit::ImportData { name: "notes.xfdf".into(), bytes: Arc::new(xfdf.as_bytes().to_vec()) }).unwrap();
    assert_eq!(contents(&s), [Some("from the data file".to_string())]);
}

/// Copy and paste: the copies of a comment and its reply land on the asked-for page of another
/// document under names of their own (nothing replaced; a second paste gives a second set),
/// undo takes a paste away as one step, and a clipboard without comments is refused.
#[test]
fn pasting_copied_comments_adds_copies_that_undo_as_one_step() {
    let (mut s, id) = session_with(2);
    s.apply(id, rect_comment(1, [80.0, 80.0, 120.0, 120.0])).unwrap();
    s.apply(id, Edit::ReplyToAnnotation { page: 1, index: 0, text: "Done".into(), author: "Ada".into() }).unwrap();
    let xfdf = s.export_comments(id, &[(1, 0)]).unwrap();
    assert!(xfdf.contains("<square") && xfdf.contains("inreplyto="), "{xfdf}");
    let other = s.open("other.pdf", None, Arc::new(fixture(2)), None).expect("opens");
    s.apply(other, Edit::PasteComments { xfdf: xfdf.clone(), page: 0, offset: None }).unwrap();
    let a = s.get(other).unwrap().info.annotations.clone();
    assert_eq!(a.len(), 2, "{a:?}");
    assert!(a.iter().all(|x| x.page == 0), "on the asked-for page: {a:?}");
    let parent = a.iter().find(|x| x.in_reply_to.is_none()).unwrap();
    let reply = a.iter().find(|x| x.in_reply_to.is_some()).unwrap();
    assert_eq!(reply.in_reply_to, parent.name, "the reply follows its copied parent");
    assert_ne!(parent.name, s.get(id).unwrap().info.annotations[0].name, "a name of its own");
    assert_eq!(parent.contents.as_deref(), Some("Look here"));
    assert_eq!(s.get(other).unwrap().can_undo(), Some("Paste comments"));
    s.apply(other, Edit::PasteComments { xfdf: xfdf.clone(), page: 1, offset: Some([30.0, -10.0]) }).unwrap();
    let a = s.get(other).unwrap().info.annotations.clone();
    assert_eq!(a.len(), 4, "a second set");
    let placed = a.iter().find(|x| x.page == 1 && x.in_reply_to.is_none()).unwrap();
    assert!((placed.rect[0] - 110.0).abs() < 0.5 && (placed.rect[1] - 70.0).abs() < 0.5, "moved by the offset: {:?}", placed.rect);
    assert_eq!(comment_count(&xfdf), 1);
    assert_eq!(comments_bounds(&xfdf).map(|b| b.map(|v| v.round())), Some([80.0, 80.0, 120.0, 120.0]));
    s.undo(other).unwrap();
    assert_eq!(s.get(other).unwrap().info.annotations.len(), 2);
    assert!(s.apply(other, Edit::PasteComments { xfdf: "hello".into(), page: 0, offset: None }).is_err(), "no comments in it");
    assert!(s.apply(other, Edit::PasteComments { xfdf, page: 9, offset: None }).is_err(), "no such page");
    assert_eq!(s.get(other).unwrap().info.annotations.len(), 2, "a refused paste changes nothing");
    assert_eq!(s.get(id).unwrap().info.annotations.len(), 2, "the source is untouched");
}

/// A custom stamp's line keeps Western European letters (#1741): the appearance holds them as
/// WinAnsi bytes. A lossy UTF-8 round trip once turned them into replacement characters.
#[test]
fn a_custom_stamp_line_keeps_accented_letters() {
    let image = image::RgbaImage::from_pixel(80, 40, image::Rgba([20, 120, 220, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let (mut session, id) = session_with(1);
    let edit = Edit::AddCustomStamp {
        page: 0,
        rect: [100.0, 100.0, 100.0, 100.0],
        name: "Logo".into(),
        file: MarkFile { name: "logo.png".into(), bytes: Arc::new(png.into_inner()), page: 0 },
        author: "Zoë".into(),
        line: Some(session.stamp_line("Reçu à Zürich par {name}", "Zoë")),
    };
    session.apply(id, edit).unwrap();
    let saved = session.save_bytes(id).unwrap();
    let doc = craft_pdf::cos::Document::open(saved).unwrap();
    const WANT: &[u8] = b"(Re\xe7u \xe0 Z\xfcrich par Zo\xeb)";
    let found = doc.scan_objects().any(|(_, o)| match o.as_ref() {
        craft_pdf::cos::Object::Stream(st) => st.decoded().is_ok_and(|b| b.windows(WANT.len()).any(|w| w == WANT)),
        _ => false,
    });
    assert!(found, "the line's letters are WinAnsi bytes in the appearance");
}

/// A custom stamp with a line keeps its picture's shape over the line on a turned page: it is
/// laid out in the displayed box, then turned into `/Rect`. Laid out in user space, a quarter
/// turn squashed the picture into a narrow strip and stretched the band.
#[test]
fn a_lined_custom_stamp_keeps_its_layout_on_turned_pages() {
    let colours = [[240, 20, 20, 255], [20, 180, 20, 255], [20, 20, 240, 255], [230, 180, 20, 255]];
    let image = image::RgbaImage::from_fn(80, 40, |x, y| image::Rgba(colours[usize::from(y >= 20) * 2 + usize::from(x >= 40)]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let bytes = Arc::new(png.into_inner());
    // A short line: the stamp is the picture's 80 pt wide, 40 / 0.78 pt tall with its band.
    let (w, h) = annot::custom_stamp_size((80.0, 40.0), Some("OK"));
    assert_eq!(w, 80.0);
    let top = 100.0 - h / 2.0;
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = session_with(1);
        session.apply(id, Edit::RotatePages { pages: vec![0], degrees }).unwrap();
        let at = session.get(id).unwrap().info.pages[0].view_to_user(100.0, 100.0).map(f64::from);
        let edit = Edit::AddCustomStamp {
            page: 0,
            rect: [at[0], at[1], at[0], at[1]],
            name: "Quadrants".into(),
            file: MarkFile { name: "quadrants.png".into(), bytes: bytes.clone(), page: 0 },
            author: "Test".into(),
            line: Some("OK".into()),
        };
        session.apply(id, edit).unwrap();
        let doc = session.get(id).unwrap();
        let mut renderer = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
        let rendered = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(rendered.error.is_none(), "{:?}", rendered.error);
        let pixel = |x: f64, y: f64| {
            let offset = ((y as u32 * rendered.width + x as u32) * 4) as usize;
            rendered.rgba[offset..offset + 4].to_vec()
        };
        // The picture fills the top 80 x 40 pt of the displayed box, its quadrants in place.
        let points = [(70.0, top + 5.0), (130.0, top + 5.0), (70.0, top + 35.0), (130.0, top + 35.0)];
        for ((x, y), colour) in points.into_iter().zip(colours) {
            assert_eq!(pixel(x, y), colour, "page rotation {degrees}; displayed point ({x}, {y})");
        }
        // The band under it holds no picture.
        assert_eq!(pixel(64.0, top + h - 3.0), [255, 255, 255, 255], "page rotation {degrees}: the band");
    }
}

#[test]
fn fill_sign_multiline_text_survives_engine_save_reopen_and_render() {
    let (mut session, id) = rotated_blank(0);
    let text = "\nAda\n\nLovelace\n";
    let shape = Shape::Typewriter { rect: text_box_at(0, [20.0, 250.0], 120.0, 66.0).unwrap(), font_size: 10.0 };
    let style = Style::default_for(&shape);
    session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, shape, style, contents: text.into(), author: "Test".into() })).unwrap();
    assert_eq!(session.get(id).unwrap().info.annotations[0].contents.as_deref(), Some(text), "engine keeps outer typewriter line breaks");
    let before = render_page(&session, id);
    assert!(before.rgba.as_chunks::<4>().0.iter().any(|p| p[..3] == [0, 0, 0]), "the appearance contains ink");
    let bytes = session.save_bytes(id).unwrap();
    let mut reopened = Session::new();
    let again = reopened.open("multiline.pdf", None, bytes, None).unwrap();
    assert_eq!(reopened.get(again).unwrap().info.annotations[0].contents.as_deref(), Some(text), "reopening preserves all blank lines");
    assert_eq!(before.rgba, render_page(&reopened, again).rgba, "the saved appearance is identical");
}

/// A comment imported or pasted without the appearance its file carried (unreadable there) is
/// said in the repair log, which the interface shows and the tools return.
#[test]
fn a_comment_imported_without_its_appearance_is_said_in_the_repair_log() {
    let xfdf = r#"<?xml version="1.0"?><xfdf xmlns="http://ns.adobe.com/xfdf/"><annots><stamp page="0" name="st" rect="10,10,110,60" icon="Draft"><appearance>@@@not base 64@@@</appearance></stamp></annots></xfdf>"#;
    let said = |s: &Session, id: DocId| {
        s.get(id)
            .unwrap()
            .repair_log()
            .iter()
            .filter(|l| l.contains("imported 1 comment without the appearance") && l.contains("st: the appearance is not base 64"))
            .count()
    };
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::ImportData { name: "notes.xfdf".into(), bytes: Arc::new(xfdf.as_bytes().to_vec()) }).unwrap();
    assert_eq!(said(&s, id), 1, "{:?}", s.get(id).unwrap().repair_log());
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::PasteComments { xfdf: xfdf.into(), page: 0, offset: None }).unwrap();
    assert_eq!(said(&s, id), 1, "{:?}", s.get(id).unwrap().repair_log());
}

/// A comment whose action was dropped is said in its own repair-log line, not as one imported
/// without its appearance.
#[test]
fn a_dropped_comment_action_is_said_in_its_own_repair_log_line() {
    let fdf = b"%FDF-1.2\n1 0 obj\n<< /FDF << /Annots [<< /Subtype /Text /NM (t1) /Page 0 /Rect [10 10 30 30] /Contents (hi) /A << /S /Launch /F (calc.exe) >> >>] >> >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::ImportData { name: "notes.fdf".into(), bytes: Arc::new(fdf.to_vec()) }).unwrap();
    let log = s.get(id).unwrap().repair_log();
    let actions: Vec<_> = log.iter().filter(|l| l.contains("actions of 1 comment") && l.contains("t1")).collect();
    assert_eq!(actions.len(), 1, "{log:?}");
    assert!(!log.iter().any(|l| l.contains("without the appearance")), "{log:?}");
}

/// Six comments without their appearances: one line naming five and counting the sixth, a name
/// holding a line break stays on that line, and a long name is cut short.
#[test]
fn many_comments_imported_without_their_appearances_are_summed_up_in_one_line() {
    let long = "L".repeat(1000);
    let names = ["a&#10;imported 9 comments", "b", "c", "d", long.as_str(), "f"];
    let stamps: String = names
        .iter()
        .map(|nm| format!(r#"<stamp page="0" name="{nm}" rect="10,10,110,60" icon="Draft"><appearance>@@@</appearance></stamp>"#))
        .collect();
    let xfdf = format!(r#"<?xml version="1.0"?><xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>{stamps}</annots></xfdf>"#);
    let (mut s, id) = session_with(1);
    let before = s.get(id).unwrap().repair_log().len();
    s.apply(id, Edit::PasteComments { xfdf, page: 0, offset: None }).unwrap();
    let log = s.get(id).unwrap().repair_log();
    let added = log.get(before..).unwrap_or_default();
    assert_eq!(added.len(), 1, "{added:?}");
    let line = &added[0];
    assert!(line.starts_with("imported 6 comments without the appearance"), "{line}");
    assert!(line.ends_with("; and 1 more"), "{line}");
    assert!(!line.contains('\n') && line.contains(r"a\nimported 9 comments: "), "{line}");
    assert!(line.contains(&format!("{}…", "L".repeat(200))) && !line.contains(&"L".repeat(201)), "{line}");
    assert_eq!(line.matches(": the appearance").count(), 4, "five named, the long one cut before its reason: {line}");
}

#[test]
fn review_attachment_indexes_survive_comment_deletion_and_history() {
    let bytes = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Annots [4 0 R 5 0 R 6 0 R] >>")
        .obj("<< /Type /Annot /Subtype /Text /Rect [1 1 20 20] /Contents (Note) >>")
        .obj("<< /Type /Annot /Subtype /FileAttachment /Rect [30 30 50 50] /FS << /Type /Filespec /F (a.txt) /EF << /F 7 0 R >> >> >>")
        .obj("<< /Type /Annot /Subtype /FileAttachment /Rect [60 60 80 80] /FS << /Type /Filespec /F (b.txt) /EF << /F 8 0 R >> >> >>")
        .stream("/Type /EmbeddedFile", b"Alpha")
        .stream("/Type /EmbeddedFile", b"Bravo")
        .build();
    let mut session = Session::new();
    let id = session.open("paperclips.pdf", None, Arc::new(bytes), None).unwrap();
    let check = |session: &Session, id: DocId| {
        let doc = session.get(id).unwrap();
        assert_eq!(doc.info.attachments.len(), 2);
        for (att, (name, expected)) in doc.info.attachments.iter().zip([("a.txt", b"Alpha"), ("b.txt", b"Bravo")]) {
            assert_eq!(att.name, name);
            assert_eq!(render::attachment_data(&doc.bytes, None, att).unwrap(), expected.as_slice());
        }
    };
    check(&session, id);
    let stale = session.get(id).unwrap().info.attachments[0].clone();
    session.apply(id, Edit::DeleteAnnotation { page: 0, index: 0 }).unwrap();
    check(&session, id);
    assert!(render::attachment_data(&session.get(id).unwrap().bytes, None, &stale).is_err());
    session.undo(id).unwrap();
    check(&session, id);
    session.redo(id).unwrap();
    check(&session, id);
    let bytes = session.save_bytes(id).unwrap();
    session.close(id);
    let mut reopened = Session::new();
    let reopened_id = reopened.open("paperclips.pdf", None, bytes, None).unwrap();
    check(&reopened, reopened_id);
}
