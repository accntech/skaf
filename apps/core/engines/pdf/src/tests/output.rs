use super::*;

#[test]
fn undo_still_works_after_save() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::DeletePages { pages: vec![0] }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    s.undo(id).unwrap();
    let doc = s.get(id).unwrap();
    assert!(!doc.dirty, "undo back to the saved file is clean");
    assert_eq!(doc.info.pages.len(), 1);
    assert_eq!(doc.info.pages[0].rotation, 0);
    s.undo(id).unwrap();
    let doc = s.get(id).unwrap();
    assert!(doc.dirty, "undoing past a save makes the document dirty again");
    assert_eq!(doc.info.pages.len(), 2);
}

#[test]
fn save_after_undo_retains_the_latest_saved_revision() {
    let (mut session, document) = session_with(3);
    session.apply(document, Edit::DeletePages { pages: vec![1] }).unwrap();
    let deleted = session.save_bytes(document).unwrap();
    session.mark_saved(document, deleted, None).unwrap();
    session.apply(document, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let rotated = session.save_bytes(document).unwrap();
    session.mark_saved(document, rotated.clone(), None).unwrap();
    let rotated_revisions = craft_pdf::cos::Document::open(rotated.clone()).unwrap().revisions().len();

    session.undo(document).unwrap();
    session.apply(document, Edit::SetInfo { key: "Title".into(), value: "Report".into() }).unwrap();
    let saved = session.save_bytes(document).unwrap();
    assert!(saved.starts_with(rotated.as_slice()), "the saved rotation stays in the file");
    let reopened = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    assert!(reopened.revisions().len() > rotated_revisions, "the title is a newer revision, not a rewrite of the earlier one");
    assert_eq!(organize::info(&reopened, "Title").as_deref(), Some("Report"));

    session.mark_saved(document, saved, None).unwrap();
    let doc = session.get(document).unwrap();
    assert_eq!(page_texts(&session, document), ["Page 1", "Page 3"]);
    assert_eq!(doc.info.pages[0].rotation, 0, "the undone rotation is the current page");
    assert_eq!(doc.info_value("Title").as_deref(), Some("Report"));
}

#[test]
fn revert_preserves_the_saved_pages_after_undo() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::DeletePages { pages: vec![0] }).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let saved_bytes = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved_bytes, None).unwrap();
    s.undo(id).unwrap();
    assert!(s.get(id).unwrap().dirty);
    assert_eq!(s.get(id).unwrap().info.pages[0].rotation, 0);

    s.revert(id).unwrap();
    let d = s.get(id).unwrap();
    assert!(!d.dirty && d.can_undo().is_none() && d.can_redo().is_none());
    assert_eq!(page_texts(&s, id), ["Page 2"], "the last saved pages, not the file as opened");
    assert_eq!(d.info.pages[0].rotation, 90);
}

#[test]
fn full_save_is_readable_and_smaller_after_deletes() {
    let (mut s, id) = session_with(5);
    let original = s.save_bytes(id).unwrap();
    s.apply(id, Edit::DeletePages { pages: vec![0, 1, 2] }).unwrap();
    let full = s.save_full_bytes(id).unwrap();
    assert!(full.len() < original.len());
    let mut s2 = Session::new();
    let id2 = s2.open("full.pdf", None, full, None).unwrap();
    assert_eq!(page_texts(&s2, id2), ["Page 4", "Page 5"]);
}

/// #7411: undo history survives the full Save As, whose renumbering the restored graph does not
/// share. Undo and redo carry the user's layer choices over by name, so the layer hidden before the
/// save stays hidden in the layer list and in the pixels, and the renderer's overrides name the
/// numbers the restored graph has.
#[test]
fn undo_and_redo_after_a_full_save_as_keep_the_hidden_layer_hidden() {
    let content = b"/OC /R BDC 1 0 0 rg 10 10 40 80 re f EMC /OC /B BDC 0 0 1 rg 110 10 40 80 re f EMC";
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [9 0 R 10 0 R] /D << /BaseState /ON /Order [9 0 R 10 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Properties << /R 9 0 R /B 10 0 R >> >> >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(), content, b"\nendstream"].concat(),
    ];
    objs.extend((5..=8).map(|_| b"null".to_vec()));
    objs.push(b"<< /Type /OCG /Name (Red rectangle) >>".to_vec());
    objs.push(b"<< /Type /OCG /Name (Blue rectangle) >>".to_vec());
    let mut s = Session::new();
    let id = s.open("layers.pdf", None, Arc::new(pdf_of_objects(&objs)), None).unwrap();
    let colours = |s: &Session| {
        let page = render_page(s, id);
        let px = page.rgba.as_chunks::<4>().0;
        let red = px.iter().filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60).count();
        let blue = px.iter().filter(|p| p[2] > 200 && p[0] < 60 && p[1] < 60).count();
        (red, blue)
    };
    let layers = |s: &Session| s.get(id).unwrap().info.layers.iter().map(|l| (l.name.clone(), l.visible)).collect::<Vec<_>>();
    let ids = |s: &Session| s.get(id).unwrap().info.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 180 }).unwrap();
    assert!(s.set_layer_visible(id, 0, false));
    let saved = s.save_full_bytes(id).unwrap();
    s.mark_saved(id, saved, Some("/tmp/out/layers.pdf".into())).unwrap();
    let saved_ids = ids(&s);
    let expect_red_hidden = |s: &Session, step: &str| {
        assert_eq!(layers(s), [("Red rectangle".to_string(), false), ("Blue rectangle".to_string(), true)], "{step}: the layer list");
        let (red, blue) = colours(s);
        assert_eq!((red, blue > 100), (0, true), "{step}: the pixels show the blue rectangle only");
    };
    expect_red_hidden(&s, "after the save");

    s.undo(id).unwrap();
    assert_ne!(ids(&s), saved_ids, "undo brings back the numbers from before the save");
    expect_red_hidden(&s, "after undo");
    s.redo(id).unwrap();
    assert_eq!(ids(&s), saved_ids, "redo brings back the numbers the save wrote");
    expect_red_hidden(&s, "after redo");
    // Choices made after the trip still apply to the numbers now in use.
    assert!(s.set_layer_visible(id, 0, true));
    assert!(colours(&s).0 > 100, "the red rectangle shows again when asked for");
}

#[test]
fn combine_extract_split_and_insert_from_file() {
    let (mut s, id) = session_with(3);
    let other = Arc::new(fixture(2));
    // Combine: the first file then the second.
    let combined = s.combine(&[("a.pdf".into(), Arc::new(fixture(3))), ("b.pdf".into(), other.clone())]).unwrap();
    let cid = s.open_new("Combined.pdf", combined).unwrap();
    assert_eq!(page_texts(&s, cid), ["Page 1", "Page 2", "Page 3", "Page 1", "Page 2"]);
    assert!(s.get(cid).unwrap().dirty, "a new document starts unsaved");
    assert_eq!(s.get(cid).unwrap().info.outline.len(), 2, "one bookmark per file");
    // Extract pages 3 and 1 into a new document.
    let ex = s.extract(id, &[2, 0]).unwrap();
    let eid = s.open_new("Extract.pdf", ex).unwrap();
    assert_eq!(page_texts(&s, eid), ["Page 3", "Page 1"]);
    // Split every 2 pages.
    let parts = s.split(id, &organize::SplitBy::PageCount(2)).unwrap();
    assert_eq!(parts.iter().map(|(a, b, _)| (*a, *b)).collect::<Vec<_>>(), [(1, 2), (3, 3)]);
    // Insert pages from a file, undoably, into the open document.
    s.apply(
        id,
        Edit::InsertPagesFrom { name: "b.pdf".into(), bytes: other, pages: Some(vec![1]), at: 1, field_conflicts: organize::FieldConflicts::Rename },
    )
    .unwrap();
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2", "Page 2", "Page 3"]);
    assert_eq!(s.undo(id).unwrap().as_str(), "Insert pages from b.pdf");
    assert_eq!(page_texts(&s, id).len(), 3);
    // Garbage sources fail cleanly.
    let bad = s.apply(
        id,
        Edit::InsertPagesFrom {
            name: "junk.pdf".into(),
            bytes: Arc::new(b"nope".to_vec()),
            pages: None,
            at: 0,
            field_conflicts: organize::FieldConflicts::Rename,
        },
    );
    assert!(matches!(bad, Err(EditError::Source(_))));
}

#[test]
fn mixed_files_convert_and_combine_in_order() {
    let mut s = Session::new();
    let pdf = Arc::new(fixture(2));
    let (kind, same) = s.convert_to_pdf("a.pdf", &pdf).unwrap();
    assert_eq!(kind, SourceKind::Pdf);
    assert!(Arc::ptr_eq(&same, &pdf), "a PDF is passed through untouched");
    let (kind, image) = s.convert_to_pdf("scan.jpg", &Arc::new(jpeg_bytes())).unwrap();
    assert_eq!(kind, SourceKind::Image);
    let (kind, text) = s.convert_to_pdf("notes.txt", &Arc::new(b"hello".to_vec())).unwrap();
    assert_eq!(kind, SourceKind::Text);
    let combined = s.combine_ranges(&[("notes".into(), text, None), ("a".into(), pdf, Some("2".into())), ("scan".into(), image, None)]).unwrap();
    let id = s.open_new("Combined.pdf", combined).unwrap();
    assert_eq!(page_texts(&s, id), ["hello", "Page 2", ""]);
    assert_eq!(outline_titles(&s.get(id).unwrap().info.outline), ["notes→1", "a→2", "scan→3"]);
}

/// Low-resolution printing prints what the chosen content prints when the pages themselves are
/// printed: form fields only leaves out the page content and every comment, the document alone
/// leaves out the comments, and the document with stamps keeps only the stamps.
#[test]
fn low_resolution_printing_prints_only_the_chosen_content() {
    let mut cos = craft_pdf::cos::Document::open(Arc::new(print_content_pdf())).unwrap();
    cos.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes256,
        user_password: "",
        owner_password: "owner",
        permissions: -1 ^ (1 << 11),
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap());
    let mut s = Session::new();
    let low = s.open("low.pdf", None, bytes.clone(), None).unwrap();
    let owner = s.open("low.pdf", None, bytes, Some("owner")).unwrap();
    // Each band's centre, in pixels from the top of the sheet at 72 dpi, and its colour.
    let bands = [("content", 50, [0, 0, 255]), ("field", 150, [0, 255, 0]), ("stamp", 250, [255, 0, 0]), ("comment", 350, [255, 255, 0])];
    let all: &[&str] = &["content", "field", "stamp", "comment"];
    for (content, shown) in [
        (print::Content::DocumentAndMarkups, all),
        (print::Content::Document, &["content", "field"][..]),
        (print::Content::DocumentAndStamps, &["content", "field", "stamp"][..]),
        (print::Content::FormFieldsOnly, &["field"][..]),
    ] {
        let settings = print::Settings {
            pages: vec![0],
            paper: (100.0, 400.0),
            layout: print::Layout::Size(print::SizeMode::Actual),
            content,
            ..Default::default()
        };
        for (id, how) in [(owner, "pages"), (low, "pictures")] {
            let (w, h, rgba) = printed_pixels(s.print_pdf(id, &settings).unwrap());
            assert_eq!((w, h), (100, 400), "{content:?} as {how}");
            for (band, y, colour) in bands {
                let px = rgba.get((y * w as usize + 50) * 4..).and_then(|p| p.get(..3)).unwrap();
                let near = |c: [u8; 3]| px.iter().zip(c).all(|(&a, b)| a.abs_diff(b) < 40);
                let expected = shown.contains(&band);
                assert!(if expected { near(colour) } else { near([255; 3]) }, "{content:?} as {how}: {band} drawn {expected} expected, pixel {px:?}");
            }
        }
    }
}

#[test]
fn autosave_snapshots_only_changed_documents() {
    let (mut s, id) = session_with(2);
    let entry = |s: &Session| s.autosave_docs().find(|(d, ..)| *d == id).unwrap();
    assert!(!entry(&s).2);
    assert!(s.recovery_snapshot(id).is_none(), "clean documents are not snapshotted");
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let (_, first, dirty) = entry(&s);
    assert!(dirty);
    let snap = s.recovery_snapshot(id).unwrap();
    assert_eq!(snap.bytes, s.get(id).unwrap().bytes, "the working file");
    assert_eq!(entry(&s).1, first, "taking a snapshot marks nothing");
    s.apply(id, Edit::DeletePages { pages: vec![1] }).unwrap();
    assert_ne!(entry(&s).1, first, "an edit is a new generation");
    let second = entry(&s).1;
    s.undo(id).unwrap();
    assert!(s.get(id).unwrap().dirty, "the rotation is still unsaved");
    assert!(entry(&s).2 && entry(&s).1 != second, "undo that leaves unsaved work is a change");
    assert!(s.recovery_snapshot(id).is_some());
    s.undo(id).unwrap();
    assert!(!s.get(id).unwrap().dirty, "undo back to the opened file is saved");
    assert!(s.recovery_snapshot(id).is_none(), "a clean document needs no recovery");
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    assert!(!entry(&s).2 && s.recovery_snapshot(id).is_none(), "saved documents need no recovery");
}

#[test]
fn autosave_snapshots_a_new_unsaved_document_once() {
    let (mut s, clean) = session_with(1);
    let id = s.open_new("Untitled.pdf", Arc::new(fixture(1))).unwrap();
    let dirty: Vec<(DocId, u64)> = s.autosave_docs().filter(|d| d.2).map(|d| (d.0, d.1)).collect();
    assert_eq!(dirty.len(), 1, "the new document is unsaved work");
    assert_eq!(dirty[0].0, id);
    assert!(s.recovery_snapshot(clean).is_none(), "the clean document stays out");
    assert_eq!(s.recovery_snapshot(id).unwrap().doc, id);
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let after = s.autosave_docs().find(|d| d.0 == id).unwrap().1;
    assert_ne!(after, dirty[0].1, "a later edit is a new generation");
}

/// #3046: a layer hidden in the Layers panel stays off on paper, as it is on screen; with the
/// layers untouched, the document's own configuration prints.
#[test]
fn printing_keeps_hidden_layers_hidden() {
    let content = b"/OC /A BDC 1 0 0 rg 10 10 80 80 re f EMC /OC /B BDC 0 1 0 rg 110 10 80 80 re f EMC";
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R] /D << /Order [5 0 R 6 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Properties << /A 5 0 R /B 6 0 R >> >> >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(), content, b"\nendstream"].concat(),
        b"<< /Type /OCG /Name (Layer A) >>".to_vec(),
        b"<< /Type /OCG /Name (Layer B) >>".to_vec(),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(o);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());

    // Red and green pixels on the first printed sheet.
    let printed = |s: &Session, id: DocId| {
        let bytes = s.print_pdf(id, &print::Settings { pages: vec![0], ..Default::default() }).unwrap();
        let mut out = Session::new();
        let printed = out.open("print.pdf", None, Arc::new(bytes), None).unwrap();
        let page = render_page(&out, printed);
        let px = page.rgba.as_chunks::<4>().0;
        let red = px.iter().filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60).count();
        let green = px.iter().filter(|p| p[1] > 200 && p[0] < 60 && p[2] < 60).count();
        (red, green)
    };
    let mut s = Session::new();
    let id = s.open("layers.pdf", None, Arc::new(pdf), None).unwrap();
    let (red, green) = printed(&s, id);
    assert!(red > 100 && green > 100, "untouched layers both print: {red} red, {green} green");
    let a = s.get(id).unwrap().info.layers.iter().position(|l| l.name == "Layer A").unwrap();
    assert!(s.set_layer_visible(id, a, false));
    let (red, green) = printed(&s, id);
    assert_eq!(red, 0, "Layer A was hidden, so it doesn't print");
    assert!(green > 100, "Layer B still prints: {green} green");
    assert!(s.set_layer_visible(id, a, true));
    let (red, _) = printed(&s, id);
    assert!(red > 100, "shown again, Layer A prints again: {red} red");
}

/// ISO 32000-2 §8.11.4.4: the default configuration's auto state for the Print event sets the
/// layers it names when the document prints. Red is on screen but `/PrintState /OFF`, green is off
/// on screen but `/PrintState /ON`: on paper, vector or as an image, green prints and red doesn't.
/// Two blue squares are on screen and `/PrintState /OFF` too, but no Print recommendation reaches
/// them (one is named only in the View entry, the other in a Print entry without the Print
/// category), so they print as shown.
#[test]
fn printing_applies_the_print_auto_state() {
    let content = b"/OC /A BDC 1 0 0 rg 10 10 80 80 re f EMC /OC /B BDC 0 1 0 rg 110 10 80 80 re f EMC \
                    /OC /C BDC 0 0 1 rg 210 10 40 40 re f EMC /OC /D BDC 0 0 1 rg 210 55 40 40 re f EMC";
    let screen_only = b"/Usage << /View << /ViewState /ON >> /Print << /PrintState /OFF >> >> >>";
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R 7 0 R 8 0 R] /D << /OFF [6 0 R] \
          /AS [<< /Event /Print /OCGs [5 0 R 6 0 R] /Category [/Print] >> << /Event /View /OCGs [5 0 R 6 0 R 7 0 R] /Category [/View] >> \
          << /Event /Print /OCGs [8 0 R] /Category [/Language] >>] >> >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 100] /Contents 4 0 R \
          /Resources << /Properties << /A 5 0 R /B 6 0 R /C 7 0 R /D 8 0 R >> >> >>"
            .to_vec(),
        [format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(), content, b"\nendstream"].concat(),
        [b"<< /Type /OCG /Name (View only) ".as_slice(), screen_only].concat(),
        b"<< /Type /OCG /Name (Print only) /Usage << /View << /ViewState /OFF >> /Print << /PrintState /ON >> >> >>".to_vec(),
        [b"<< /Type /OCG /Name (View entry) ".as_slice(), screen_only].concat(),
        [b"<< /Type /OCG /Name (Other category) ".as_slice(), screen_only].concat(),
    ];
    let pdf = pdf_of_objects(&objs);

    let colours = |page: &render::RenderedPage| {
        let px = page.rgba.as_chunks::<4>().0;
        let red = px.iter().filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60).count();
        let green = px.iter().filter(|p| p[1] > 200 && p[0] < 60 && p[2] < 60).count();
        let blue = px.iter().filter(|p| p[2] > 200 && p[0] < 60 && p[1] < 60).count();
        (red, green, blue)
    };
    let mut s = Session::new();
    let id = s.open("auto-state.pdf", None, Arc::new(pdf), None).unwrap();
    let (red, green, shown_blue) = colours(&render_page(&s, id));
    assert!(red > 100 && green == 0, "on screen, red shows and green doesn't: {red} red, {green} green");
    // The print dialog's preview shows the page as it prints, the view as it shows; so after a
    // Layers panel change too.
    let preview = |s: &Session, tag: u64| {
        let doc = s.get(id).unwrap();
        let mut renderer = render::PageRenderer::new(doc.display.clone(), display_config(&doc.config));
        colours(&renderer.render(render::RenderRequest { page: 0, scale: 2.0, tag, ..Default::default() }))
    };
    let view_entry = s.get(id).unwrap().info.layers.iter().position(|l| l.name == "View entry").unwrap();
    let mut printed_blue = Vec::new();
    for _ in 0..2 {
        let (red, green, blue) = preview(&s, render::PRINT_TAG);
        assert!(red == 0 && green > 100, "the preview shows the print: {red} red, {green} green");
        printed_blue.push(blue);
        let (red, green, _) = preview(&s, 0);
        assert!(red > 100 && green == 0, "the view is unchanged: {red} red, {green} green");
        // Hidden after the first round, shown again after the second.
        assert!(s.set_layer_visible(id, view_entry, printed_blue.len() == 2));
    }
    // Hidden in the panel, View entry (no Print recommendation) leaves the preview too.
    assert!(printed_blue[1] * 4 < printed_blue[0] * 3, "the preview follows the panel: {printed_blue:?} blue");
    for raster in [None, Some(print::Raster { dpi: 72.0, grayscale: false, black_only: false, colour: None })] {
        let bytes = Arc::new(s.print_pdf(id, &print::Settings { pages: vec![0], raster: raster.clone(), ..Default::default() }).unwrap());
        let mut out = Session::new();
        let printed = out.open("print.pdf", None, bytes.clone(), None).unwrap();
        let (red, green, blue) = colours(&render_page(&out, printed));
        assert_eq!(red, 0, "the view-only layer doesn't print (as image: {})", raster.is_some());
        assert!(green > 100, "the print-only layer prints (as image: {}): {green} green", raster.is_some());
        // Both blue squares print: the one shown on screen alone is half of them.
        assert!(
            blue * 4 > shown_blue * 3,
            "the layers no Print recommendation reaches print as shown (as image: {}): {blue} of {shown_blue} blue",
            raster.is_some()
        );
        // The vector copy's states are final: nothing a reader applies when drawing is left to
        // turn them back (the auto state, or a layer's `/Usage /View /ViewState`).
        let layers = &out.get(printed).unwrap().info.layers;
        if raster.is_none() {
            let cos = craft_pdf::cos::Document::open(bytes).unwrap();
            assert_eq!(layers.len(), 4);
            for layer in layers {
                let group = cos.get(craft_pdf::cos::ObjRef::new(layer.id.0, layer.id.1));
                assert!(group.as_dict().is_some_and(|g| !g.contains(b"Usage")), "{} keeps its /Usage", layer.name);
            }
            let root = cos.trailer().get(b"Root").map(|r| cos.resolve(r)).unwrap();
            let properties = root.as_dict().and_then(|r| r.get(b"OCProperties")).map(|p| cos.resolve(p)).unwrap();
            let config = properties.as_dict().and_then(|p| p.get(b"D")).map(|d| cos.resolve(d)).unwrap();
            assert!(config.as_dict().is_some_and(|d| !d.contains(b"AS")), "the print copy keeps /AS");
        }
    }
}

/// ISO 32000-2 §8.11.4.4: a group prints only if every category of every Print entry naming it
/// recommends ON. A Print category (`/PrintState /ON`) and a View category of another Print entry
/// (`/ViewState /OFF`) disagree, so the group stays off; with both ON it prints. A `/Category`
/// written as a single name (Table 101 asks for an array) is read as one.
#[test]
fn a_layer_prints_only_if_every_recommendation_is_on() {
    let auto = "[<< /Event /Print /OCGs [5 0 R 6 0 R] /Category [/Print] >> << /Event /Print /OCGs [5 0 R 6 0 R] /Category [/View] >> \
                << /Event /Print /OCGs [7 0 R] /Category /Print >>]";
    let states = print_states_of(
        auto,
        &[
            "<< /Type /OCG /Name (Disagree) /Usage << /View << /ViewState /OFF >> /Print << /PrintState /ON >> >> >>",
            "<< /Type /OCG /Name (Agree) /Usage << /View << /ViewState /ON >> /Print << /PrintState /ON >> >> >>",
            "<< /Type /OCG /Name (Single name) /Usage << /Print << /PrintState /OFF >> >> >>",
        ],
    );
    assert_eq!(states, [false, true, false]);
}

/// At most 1,024 `/AS` entries are read: an entry past them that would turn the layer off is not
/// reached, while the same entry within them is.
#[test]
fn the_print_auto_state_reads_a_bounded_number_of_entries() {
    let layer = "<< /Type /OCG /Name (Layer) /Usage << /Print << /PrintState /OFF >> >> >>";
    let other = "<< /Type /OCG /Name (Other) >>";
    let auto = |before: usize| {
        let filler = "<< /Event /Print /OCGs [6 0 R] /Category [/Print] >> ".repeat(before);
        format!("[{filler} << /Event /Print /OCGs [5 0 R] /Category [/Print] >>]")
    };
    assert_eq!(print_states_of(&auto(1023), &[layer, other]), [false, true], "the 1,024th entry is read");
    assert_eq!(print_states_of(&auto(1024), &[layer, other]), [true, true], "the 1,025th entry is not");
}

/// Reading the print auto state is bounded over all `/AS` entries together: 1,024 Print entries
/// sharing one `/Category` array of 70,000 names, `/Print` last, read 65,536 names in all, find no
/// Print category and recommend nothing, instead of reading the array 1,024 times.
#[test]
fn the_print_auto_state_reads_a_bounded_number_of_categories() {
    let names = format!("[{} /Print]", "/View ".repeat(70_000));
    let entries = "<< /Event /Print /OCGs [5 0 R] /Category 6 0 R >> ".repeat(1024);
    let objs: Vec<Vec<u8>> = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << /AS [{entries}] >> >> >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>".to_vec(),
        b"<< /Length 0 >>\nstream\n\nendstream".to_vec(),
        b"<< /Type /OCG /Name (Layer) /Usage << /Print << /PrintState /OFF >> >> >>".to_vec(),
        names.into_bytes(),
    ];
    let cos = craft_pdf::cos::Document::open(Arc::new(pdf_of_objects(&objs))).unwrap();
    let layer = Layer { id: (5, 0), name: "Layer".into(), visible: true, initial: true };
    let printed = crate::print_layer_states(&cos, std::slice::from_ref(&layer)).expect("there are Print entries");
    assert!(printed.iter().all(|l| l.visible), "past the bound nothing is read, so the layer prints as shown");
}

#[test]
fn a_layer_that_is_off_does_not_print_and_one_that_is_on_does() {
    for (off, prints) in [(true, false), (false, true)] {
        let source = red_layer_pdf(off);
        assert_eq!(first_page_has_red(source.clone()), prints, "on screen (off: {off})");
        let mut s = Session::new();
        let id = s.open("layers.pdf", None, Arc::new(source), None).unwrap();
        let sheet = s.print_pdf(id, &print::Settings { pages: vec![0], ..Default::default() }).unwrap();
        assert_eq!(first_page_has_red(sheet), prints, "printed (layer off by default: {off})");
    }
}

/// Discarding a category that holds nothing discards nothing; it used to end the whole
/// optimization with an error about redaction marks.
#[test]
fn optimize_discarding_an_empty_category_still_runs() {
    let (s, id) = session_with(2);
    let (bytes, report) = s.optimized_bytes(id, &optimize::Settings::default(), &[crate::Hidden::Bookmarks, crate::Hidden::Comments]).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(report.discarded.is_empty(), "{:?}", report.discarded);
    // An outline root with no entries is no bookmarks: it stays, as Remove Hidden Information,
    // which refuses then, leaves it.
    let outline = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R /PageMode /UseOutlines >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>")
        .obj("<< /Type /Page /Parent 2 0 R >>")
        .obj("<< /Type /Outlines /Count 0 >>")
        .build();
    let mut s = Session::new();
    let id = s.open("outline.pdf", None, Arc::new(outline), None).unwrap();
    let (bytes, report) = s.optimized_bytes(id, &optimize::Settings::default(), &[crate::Hidden::Bookmarks]).unwrap();
    assert!(report.discarded.is_empty(), "{:?}", report.discarded);
    let saved = craft_pdf::cos::Document::open(bytes).unwrap();
    let catalog = saved.get(saved.root().unwrap()).as_dict().cloned().unwrap();
    assert!(catalog.contains(b"Outlines") && catalog.contains(b"PageMode"), "{catalog:?}");
    // Beside an empty tick, one that holds something is discarded, and only that one.
    let noted = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>")
        .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>")
        .obj("<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (internal note) >>")
        .build();
    let mut s = Session::new();
    let id = s.open("noted.pdf", None, Arc::new(noted), None).unwrap();
    let (_, report) = s.optimized_bytes(id, &optimize::Settings::default(), &[crate::Hidden::Bookmarks, crate::Hidden::Comments]).unwrap();
    assert_eq!(report.discarded, vec![(crate::Hidden::Comments, 1)]);
    // A field whose appearance draws text invisibly: flattening it brings that text onto the page,
    // which no scan before counts as hidden, and discarding hidden text takes it too.
    let form = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /DA (/F1 0 Tf 0 g) >> >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>")
        .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R] /Resources << /Font << /F1 6 0 R >> >> /Contents 7 0 R >>")
        .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (shown) /Rect [100 100 300 130] /P 3 0 R /F 4 /AP << /N 5 0 R >> >>")
        .stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 30] /Resources << /Font << /F1 6 0 R >> >>",
            "/Tx BMC BT /F1 12 Tf 2 10 Td (shown) Tj ET BT /F1 12 Tf 3 Tr 2 20 Td (HIDDENSECRET) Tj ET EMC",
        )
        .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
        .stream("", "BT /F1 12 Tf 72 700 Td (Page text) Tj ET")
        .build();
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(form), None).unwrap();
    let (bytes, _) = s.optimized_bytes(id, &optimize::Settings::default(), &[crate::Hidden::FormFields, crate::Hidden::HiddenText]).unwrap();
    let saved = craft_pdf::cos::Document::open(bytes).unwrap();
    for (r, object) in saved.scan_objects() {
        if let craft_pdf::cos::Object::Stream(st) = &*object {
            let data = st.decoded().unwrap_or_default();
            assert!(!data.windows(12).any(|w| w == b"HIDDENSECRET"), "the hidden text stays in {r:?}");
        }
    }
}

#[test]
fn an_optimize_job_reports_its_stages_and_can_be_cancelled() {
    use crate::optimizer::OptimizeStage;
    let (s, id) = session_with(2);
    let settings = optimize::Settings::default();
    let mut stages = Vec::new();
    let (bytes, _) = s
        .optimize_job(id, &settings, &[])
        .unwrap()
        .run(|st| {
            stages.push(st);
            true
        })
        .unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert_eq!(stages.first(), Some(&OptimizeStage::Reading { done: 0, total: 2 }), "it says what it does first");
    assert!(!stages.contains(&OptimizeStage::Discarding), "nothing was chosen to discard: {stages:?}");
    assert!(stages.iter().any(|st| matches!(st, OptimizeStage::Images { .. })), "{stages:?}");
    assert_eq!(&stages[stages.len() - 3..], [OptimizeStage::CleaningUp, OptimizeStage::Merging, OptimizeStage::Writing]);
    let fractions: Vec<f32> = stages.iter().map(|st| st.fraction()).collect();
    assert!(fractions.windows(2).all(|w| w[0] <= w[1]), "the bar never goes back: {fractions:?}");
    assert!(fractions.iter().all(|f| (0.0..=1.0).contains(f)));
    assert_eq!(
        OptimizeStage::Images { done: 0, total: 0 }.fraction(),
        OptimizeStage::Images { done: 5, total: 5 }.fraction(),
        "no images: no division by zero"
    );

    // What the bar shows before anything is reported says nothing of user data either.
    assert_eq!(OptimizeStage::default(), OptimizeStage::Reading { done: 0, total: 0 });
    assert_eq!(OptimizeStage::default().fraction(), 0.0);
    assert!(OptimizeStage::Reading { done: 2, total: 4 }.fraction() > 0.0, "reading pages moves the bar");

    // Discarding says so when something is. This document has no metadata, which only stops it after
    // the stage is reported.
    let mut with_discard = Vec::new();
    let _ = s.optimize_job(id, &settings, &[crate::Hidden::Metadata]).unwrap().run(|st| {
        with_discard.push(st);
        true
    });
    assert_eq!(with_discard.first(), Some(&OptimizeStage::Discarding));

    // Cancelled at the merge: nothing is written, the open document is untouched.
    let before = s.get(id).unwrap().bytes.clone();
    let r = s.optimize_job(id, &settings, &[]).unwrap().run(|st| st != OptimizeStage::Merging);
    assert!(matches!(r, Err(EditError::Cancelled)), "{r:?}");
    assert_eq!(s.get(id).unwrap().bytes, before);
}

#[test]
fn pages_export_as_png_jpeg_and_tiff() {
    use crate::export::{Exporter, ImageFormat};
    let (s, id) = session_with(1);
    let mut ex = Exporter::new(s.get(id).unwrap());
    let png = ex.image(0, 72.0, ImageFormat::Png).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let jpg = ex.image(0, 72.0, ImageFormat::Jpeg { quality: 85 }).unwrap();
    let decoded = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (200, 300), "the page at 72 dpi");
    let corner = decoded.to_rgb8().get_pixel(2, 2).0;
    assert!(corner.iter().all(|c| *c > 240), "white paper, not black: {corner:?}");
    let tif = ex.image(0, 144.0, ImageFormat::Tiff).unwrap();
    let decoded = image::load_from_memory_with_format(&tif, image::ImageFormat::Tiff).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (400, 600));
    let tiff = craft_tiff::Tiff::parse(&tif).unwrap();
    let ifd = &tiff.ifds[0];
    let compression = ifd.u32(craft_tiff::tags::COMPRESSION).unwrap();
    let predictor = ifd.u32(craft_tiff::tags::PREDICTOR).unwrap();
    assert_eq!((compression, predictor), (5, 2), "LZW, with horizontal predictor");
}

/// Export ▸ Image draws several pages at once: each file is the one exporting that page alone
/// writes, handed over in the order asked for, whatever the number of pages drawn at once.
#[test]
fn pages_exported_at_once_are_the_files_each_page_exports_alone_in_order() {
    use crate::export::{Exporter, ImageFormat};
    let (s, id) = session_with(12);
    let pages = [3, 0, 11, 5, 5, 7, 1, 2, 10, 9, 8, 6, 4];
    for format in [ImageFormat::Png, ImageFormat::Jpeg { quality: 85 }, ImageFormat::Tiff] {
        let alone: Vec<(usize, Vec<u8>)> = pages.iter().map(|&p| (p, Exporter::new(s.get(id).unwrap()).image(p, 96.0, format).unwrap())).collect();
        for workers in [1, 2, 4, 8] {
            let mut got = Vec::new();
            let mut ex = Exporter::new(s.get(id).unwrap());
            ex.images_on(workers, &pages, 96.0, format, |p, img| {
                got.push((p, img));
                Ok(())
            })
            .unwrap();
            assert!(got == alone, "{} with {workers} workers", format.label());
        }
        let mut got = Vec::new();
        Exporter::new(s.get(id).unwrap())
            .images(&pages, 96.0, format, |p, img| {
                got.push((p, img));
                Ok(())
            })
            .unwrap();
        assert!(got == alone, "{}", format.label());
    }
}

/// A page that can't be exported, or a file that can't be written, stops the export there with
/// its error: every page before it is handed over, none after it.
#[test]
fn exporting_pages_at_once_stops_at_the_first_error() {
    use crate::export::{Exporter, ImageFormat};
    let (s, id) = session_with(6);
    for workers in [1, 4] {
        let mut ex = Exporter::new(s.get(id).unwrap());
        let mut got = Vec::new();
        let result = ex.images_on(workers, &[0, 1, 99, 2, 3], 72.0, ImageFormat::Png, |p, _| {
            got.push(p);
            Ok(())
        });
        assert_eq!(result, Err("page 100 does not exist".to_string()), "{workers} workers");
        assert_eq!(got, [0, 1], "{workers} workers");

        let mut got = Vec::new();
        let result = ex.images_on(workers, &[0, 1, 2, 3, 4, 5], 72.0, ImageFormat::Png, |p, _| {
            got.push(p);
            if p == 2 { Err("disk full".to_string()) } else { Ok(()) }
        });
        assert_eq!(result, Err("disk full".to_string()), "{workers} workers");
        assert_eq!(got, [0, 1, 2], "{workers} workers");
        // The exporter is still usable afterwards.
        assert!(ex.image(5, 72.0, ImageFormat::Png).is_ok());
    }
    // A panicking sink stops the workers rather than leaving them waiting for it.
    let mut ex = Exporter::new(s.get(id).unwrap());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ex.images_on(4, &[0, 1, 2, 3, 4, 5], 72.0, ImageFormat::Png, |p, _| if p == 1 { panic!("sink") } else { Ok(()) })
    }));
    assert!(panicked.is_err());
}

/// An exported TIFF or JPEG says the resolution it was drawn at, so other programs show and print it
/// at the page's size. A TIFF said 1 × 1 with no unit, and a JPEG said nothing.
#[test]
fn exported_pages_record_the_resolution_they_were_drawn_at() {
    use crate::export::{Exporter, ImageFormat};
    let (s, id) = session_with(1);
    let mut ex = Exporter::new(s.get(id).unwrap());
    assert_eq!(tiff_resolution(&ex.image(0, 144.0, ImageFormat::Tiff).unwrap()), (2, 144.0, 144.0));
    let jpg = ex.image(0, 144.0, ImageFormat::Jpeg { quality: 85 }).unwrap();
    assert_eq!(&jpg[6..11], b"JFIF\0");
    assert_eq!(jpg[13..18], [1, 0, 144, 0, 144], "JFIF density in dots per inch");
    // pHYs counts pixels per metre: 72 dpi would read back as 72.009, and a page made from the PNG
    // (doc_create from images) would come out 0.01% small.
    let png = ex.image(0, 72.0, ImageFormat::Png).unwrap();
    assert!(craft_image_codecs::decode(&png).unwrap().meta.dpi.is_none(), "a PNG states no resolution");

    // A page too large for the renderer at the asked resolution says the one it was drawn at.
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let bytes = s.create_blank(14_400.0, 792.0, 1).unwrap();
    let id = s.open("wide.pdf", None, bytes, None).unwrap();
    let mut ex = Exporter::new(s.get(id).unwrap());
    let used = ex.dpi_used(0, 600.0);
    let (unit, x, y) = tiff_resolution(&ex.image(0, 600.0, ImageFormat::Tiff).unwrap());
    assert!(unit == 2 && (x - used).abs() < 0.01 && (y - used).abs() < 0.01, "{x} × {y}, drawn at {used}");
}

#[test]
fn revert_goes_back_to_the_saved_version() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::DeletePages { pages: vec![0] }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved, None).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    s.apply(id, Edit::InsertBlankPage { at: 0, width: 200.0, height: 300.0 }).unwrap();
    assert!(s.get(id).unwrap().dirty);
    s.revert(id).unwrap();
    let d = s.get(id).unwrap();
    assert!(!d.dirty && d.can_undo().is_none() && d.can_redo().is_none());
    assert_eq!(page_texts(&s, id), ["Page 2"], "the saved state, not the opened one");
    assert_eq!(d.info.pages[0].rotation, 0);
}

#[test]
fn named_layer_states_reach_exports_and_both_print_modes() {
    // What is drawn on the page is what leaves it.
    let (s, id) = trusted_named_layer_session();
    let doc = s.get(id).unwrap();
    let source = doc.export_source();
    let mut file = export::Exporter::from_source(export::ExportSource { bytes: doc.bytes.clone(), ..source.clone() });
    let mut shown = export::Exporter::from_source(source);
    assert_ne!(shown.png(0, 72.0).unwrap(), file.png(0, 72.0).unwrap(), "image export follows the display copy");
    let text = shown.text_of(&[0]).unwrap();
    assert!(text.contains("Signature valid") && !text.contains("Not Verified"), "{text:?}");
    let mut settings = print::Settings { pages: vec![0], paper: (400.0, 300.0), ..Default::default() };
    let (_, _, vector) = printed_pixels(s.print_pdf(id, &settings).unwrap());
    settings.raster = Some(print::Raster { dpi: 72.0, grayscale: false, black_only: false, colour: None });
    let (_, _, raster) = printed_pixels(s.print_pdf(id, &settings).unwrap());
    for (mode, pixels) in [("vector", &vector), ("raster", &raster)] {
        assert!(pixels_near(pixels, VALID_GREEN) > 500, "{mode} print draws the valid state");
        assert!(pixels_near(pixels, [255, 214, 51]) < 50, "{mode} print drops the stored question mark");
    }
}

#[test]
fn synthetic_ocr_scan_keeps_the_original_page_size_without_models() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let (id, expected) = synthetic_ocr_scan(&mut s);
    let page = &s.get(id).unwrap().info.pages[0];
    // Rounding to whole raster pixels may change a page edge by at most one pixel.
    let tolerance = 72.0 / SYNTHETIC_SCAN_DPI;
    for (actual, expected) in [page.width, page.height].into_iter().zip(expected) {
        assert!(f64::from((actual - expected).abs()) <= tolerance, "page edge {actual} pt, expected {expected} pt");
    }
    assert_eq!(page_texts(&s, id), [""], "the scan has no text until OCR runs");
}

#[test]
fn take_js_errors_leaves_the_alerts_for_take_js_output() {
    let template = ::xfa::fixtures::scripted_template()
        .replace("if (qty.rawValue === null) qty.rawValue = 2;", "qty.rawValue = 2; xfa.host.messageBox('opened'); throw new Error('open failed');");
    // Raised time limits: a busy machine does not stop the scripts this checks.
    let mut s = Session::new().with_xfa_time_scale(100);
    s.set_javascript(true);
    let id = s.open("xfa.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let errors = s.take_js_errors(id);
    assert!(errors.iter().any(|e| e.contains("open failed")), "{errors:?}");
    assert!(s.take_js_errors(id).is_empty());
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{out:?}");
    assert_eq!(out.alerts, [js::Message::plain("opened")]);
}

#[test]
fn automatic_print_suppression_preserves_document_errors() {
    use ::forms::{FieldEvent, Scripts};
    let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
    ::forms::set_document_script(&mut cos, "failure", Some("throw new Error('document failure');")).unwrap();
    let fields = ::forms::fields(&cos);
    let target = fields.iter().find(|f| f.name == "qty").unwrap();
    let mut runner = js::JsRunner::new(&cos, "order.pdf", false);
    for event in [FieldEvent::Keystroke, FieldEvent::Validate, FieldEvent::Calculate, FieldEvent::Format] {
        runner.run(event, "this.print(); throw new Error('field failure');", target, "2", &fields, &cos);
    }
    let out = runner.output;
    assert!(out.requests.is_empty(), "{out:?}");
    assert_eq!(out.console.iter().filter(|line| line.contains("Print") && line.contains("ignored")).count(), 4, "{out:?}");
    assert_eq!(out.doc_errors.len(), 1, "the document script's error is reported once: {out:?}");
    assert!(out.doc_errors[0].contains("document failure"), "{out:?}");
    assert_eq!(out.errors.iter().filter(|e| e.contains("document failure")).count(), 1, "{out:?}");
    assert_eq!(out.errors.iter().filter(|e| e.contains("field failure")).count(), 4, "each field script's error is retained: {out:?}");
}

/// A PDF whose catalog names its language (`/Lang`) exports to Word and HTML in that language, so
/// Word checks the spelling in it, not in English; one that names none exports as before.
#[test]
fn office_exports_take_the_documents_language() {
    let pdf = |catalog: &str| {
        testkit::Pdf::new()
            .obj(catalog)
            .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
            .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>")
            .stream("", b"BT /F1 12 Tf 20 200 Td (Hello) Tj ET")
            .build()
    };
    let mut s = Session::new();
    let bg = s.open("lang.pdf", None, Arc::new(pdf("<< /Type /Catalog /Pages 2 0 R /Lang (bg-BG) >>")), None).unwrap();
    let plain = s.open("plain.pdf", None, Arc::new(pdf("<< /Type /Catalog /Pages 2 0 R >>")), None).unwrap();
    let d = s.get(bg).unwrap();
    let docx = d.export_office(compare::OfficeFormat::Docx).unwrap();
    assert!(docx == ::export::docx_with_language(&d.export_pages(), "lang", Some("bg-BG")).unwrap(), "Word names bg-BG");
    assert!(docx != ::export::docx(&d.export_pages(), "lang").unwrap(), "Word names a language");
    for format in [compare::OfficeFormat::Html, compare::OfficeFormat::HtmlSimple] {
        let html = String::from_utf8(d.export_office(format).unwrap()).unwrap();
        assert!(html.contains("<html lang=\"bg-BG\">"), "{html}");
    }
    let d = s.get(plain).unwrap();
    assert!(d.export_office(compare::OfficeFormat::Docx).unwrap() == ::export::docx(&d.export_pages(), "plain").unwrap(), "no language, as before");
    assert!(String::from_utf8(d.export_office(compare::OfficeFormat::Html).unwrap()).unwrap().contains("<html>\n"));
    assert!(String::from_utf8(d.export_office(compare::OfficeFormat::HtmlSimple).unwrap()).unwrap().contains("<html>\n"));
}

/// A page too large for the renderer at the asked resolution exports at the most it allows (and
/// says at what), as File ▸ Export does; a source that asks for strictness refuses it instead.
#[test]
fn oversized_exports_clamp_and_report_their_dpi_unless_strict() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    // 14,400 pt (200 in) wide: 600 dpi would be 120,000 px.
    let bytes = s.create_blank(14_400.0, 792.0, 1).unwrap();
    let id = s.open("wide.pdf", None, bytes, None).unwrap();
    let src = s.get(id).unwrap().export_source();
    let mut ex = export::Exporter::from_source(src.clone());
    let used = ex.dpi_used(0, 600.0);
    assert!(used < 600.0 && used > 0.0, "{used}");
    let png = ex.png(0, 600.0).expect("clamped, not refused");
    assert!(png.starts_with(b"\x89PNG"));
    assert!((ex.dpi_used(0, 18.0) - 18.0).abs() < 0.01, "a small enough request (3,600 px) is drawn as asked");
    let mut strict = src;
    strict.config.reject_oversize = true;
    let err = export::Exporter::from_source(strict).png(0, 600.0).unwrap_err();
    assert!(err.contains("exceeds renderer limits"), "{err}");
}

/// Recognized text is an invisible text layer on its page, so applying it refreshes like any
/// other content edit, not by re-inspecting the whole document (#6310): on a 567-page file with
/// 60,102 font resources one word took 2.4 s, the full refresh nearly all of it. The page tree,
/// comments, fields, links and marks stay as they were; the words are on their page, the font
/// list picks up the OCR font on `refresh_fonts`, undo and redo take the words out and back
/// without a full refresh either, and a save keeps them.
#[test]
fn ocr_words_refresh_only_the_page_content_they_add() {
    use crate::ocr::{OcrPage, PlacedWord};
    let (mut s, id) = session_with(3);
    let words_on = |s: &Session, page: usize| s.get(id).unwrap().text_lines(page).iter().map(|l| l.text.trim().to_string()).collect::<Vec<_>>();
    let before = s.get(id).unwrap();
    let view = format!("{:?}", (&before.info.pages, &before.info.annotations, &before.info.fields, &before.links, before.marks()));
    let others = (words_on(&s, 0), words_on(&s, 2));
    assert!(!words_on(&s, 1).iter().any(|w| w.contains("HELLO")));
    take_full_refreshes();
    let word =
        PlacedWord { text: "HELLO".into(), origin: [40.0, 40.0], across: [60.0, 0.0], up: [0.0, 20.0], confidence: None, source: "ocrs".into() };
    assert_eq!(s.apply_ocr(id, &[OcrPage { page: 1, words: vec![word], already_on_page: 0, skipped: None, notes: Vec::new() }]).unwrap(), 1);
    assert_eq!(take_full_refreshes(), 0, "applying OCR words doesn't re-inspect the document");
    let after = s.get(id).unwrap();
    assert_eq!(format!("{:?}", (&after.info.pages, &after.info.annotations, &after.info.fields, &after.links, after.marks())), view);
    assert!(words_on(&s, 1).iter().any(|w| w == "HELLO"), "{:?}", words_on(&s, 1));
    assert_eq!((words_on(&s, 0), words_on(&s, 2)), others, "the other pages are untouched");
    s.refresh_fonts(id);
    let d = s.get(id).unwrap();
    let full = render::inspect(d.bytes.clone(), None).unwrap();
    assert_eq!(format!("{:?}", d.info.fonts), format!("{:?}", full.fonts), "the font list is what a full inspection reads");
    assert_eq!(d.info.file_size, full.file_size);
    s.undo(id).unwrap();
    assert!(!words_on(&s, 1).iter().any(|w| w.contains("HELLO")), "undo takes the words out");
    s.redo(id).unwrap();
    assert!(words_on(&s, 1).iter().any(|w| w == "HELLO"), "redo puts them back");
    assert_eq!(take_full_refreshes(), 0, "undo and redo refresh the content alone too");
    let saved = s.save_bytes(id).unwrap();
    let mut reopened = Session::new();
    let rid = reopened.open("saved.pdf", None, saved, None).unwrap();
    assert!(reopened.get(rid).unwrap().text_lines(1).iter().any(|l| l.text.trim() == "HELLO"), "the save keeps the words");
}

/// Print colours as black: the printed pictures are pure black and white. Colour and light grey
/// print solid black, near-white paper noise prints white, and nothing in between is left for a
/// printer to screen.
#[test]
fn printing_colours_as_black_leaves_only_black_and_white() {
    let mut s = Session::new();
    let id = s.open("swatches.pdf", None, Arc::new(swatches_pdf()), None).unwrap();
    let print = |black_only| print_swatches(&s, id, black_only);
    let colour = print(false);
    let (red, grey) = (swatch(&colour, 0), swatch(&colour, 1));
    assert!(red[0] > 200 && red[1] < 50, "red as drawn: {red:?}");
    assert!((220..=235).contains(&grey[0]), "light grey as drawn: {grey:?}");
    let black = print(true);
    assert_eq!(swatch(&black, 0), [0, 0, 0, 255], "red prints black");
    assert_eq!(swatch(&black, 1), [0, 0, 0, 255], "light grey prints black");
    assert_eq!(swatch(&black, 2), [255, 255, 255, 255], "near-white prints as paper");
    assert!(only_black_and_white(&black), "only black and white");
}

/// A document that only allows low-resolution printing still prints colours as black.
#[test]
fn low_resolution_printing_keeps_colours_as_black() {
    let mut doc = craft_pdf::cos::Document::open(Arc::new(swatches_pdf())).unwrap();
    doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes256,
        user_password: "",
        owner_password: "owner",
        permissions: -1 ^ (1 << 11),
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let bytes = craft_pdf::cos::write_full(&doc, &Default::default()).unwrap();
    let mut s = Session::new();
    let low = s.open("low.pdf", None, Arc::new(bytes), None).unwrap();
    let black = print_swatches(&s, low, true);
    assert_eq!(swatch(&black, 0), [0, 0, 0, 255], "red prints black");
    assert!(only_black_and_white(&black), "only black and white");
}

/// A new document, or one restored from recovery, has never been written where it belongs: undo
/// back to the bytes it was opened from must not make it clean, or closing it would discard the
/// whole document without asking. Saving makes it clean; Revert of a saved one too.
#[test]
fn undo_never_makes_an_unsaved_document_clean() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let new = s.open_new("Combined.pdf", Arc::new(fixture(2))).unwrap();
    s.apply(new, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    s.undo(new).unwrap();
    assert!(s.get(new).unwrap().dirty, "a new document is unsaved until it is saved");
    assert!(s.recovery_snapshot(new).is_some(), "and still needs recovery");
    s.revert(new).unwrap();
    assert!(s.get(new).unwrap().dirty, "Revert goes back to the created bytes, which aren't saved anywhere");

    let recovered = s.open("Report.pdf", None, Arc::new(fixture(2)), None).unwrap();
    s.mark_recovered(recovered, Some("Report.pdf".into()));
    s.apply(recovered, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    s.undo(recovered).unwrap();
    assert!(s.get(recovered).unwrap().dirty, "the recovered work was never saved");

    let saved = s.save_bytes(new).unwrap();
    s.mark_saved(new, saved, Some("Combined.pdf".into())).unwrap();
    assert!(!s.get(new).unwrap().dirty);
    s.apply(new, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    s.undo(new).unwrap();
    assert!(!s.get(new).unwrap().dirty, "once saved, undo back to the saved state is clean");
}

/// #2992: a page coloured with Edit a PDF ▸ Background exports to Word with that page colour,
/// behind its text.
#[test]
fn exporting_to_word_keeps_the_page_background() {
    let mut s = Session::new();
    let text = s.create_from_text("t", "Blue text on teal").unwrap();
    let id = s.open("t.pdf", None, text, None).unwrap();
    assert_eq!(s.get(id).unwrap().export_pages()[0].background, None, "no background yet");
    s.apply(
        id,
        Edit::AddBackground {
            pages: vec![0],
            settings: Background { color: [0.0, 0.5, 0.5], opacity: 1.0, ..Background::default() },
            replace: false,
            file: None,
        },
    )
    .unwrap();
    let d = s.get(id).unwrap();
    let page = &d.export_pages()[0];
    assert!(page.background.is_some_and(|c| c.iter().zip([0.0, 0.5, 0.5]).all(|(a, b)| (a - b).abs() < 1e-6)), "{:?}", page.background);
    assert!(page.blocks.iter().any(|b| b.text.contains("Blue text")), "the text is still there");
    let docx = d.export_office(compare::OfficeFormat::Docx).unwrap();
    assert!(docx.windows(b"word/settings.xml".len()).any(|w| w == b"word/settings.xml"), "Word is told to show the page colour");
}

#[test]
fn repeated_backdrop_artwork_survives_background_undo_redo_and_both_save_modes() {
    let white = "1 g";
    let rectangle = "0 0 100 100 re f";
    let artwork = "q 0 g 0.25 0 0 0.25 20 20 cm";
    let raw = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [4 0 R 5 0 R 6 0 R 5 0 R 7 0 R] >> endobj\n\
         4 0 obj << /Length {} >> stream\n{white}\nendstream endobj\n\
         5 0 obj << /Length {} >> stream\n{rectangle}\nendstream endobj\n\
         6 0 obj << /Length {} >> stream\n{artwork}\nendstream endobj\n\
         7 0 obj << /Length 1 >> stream\nQ\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF",
        white.len(),
        rectangle.len(),
        artwork.len()
    );
    // Start with a conventional xref, so the first save can exercise incremental output.
    let source = craft_pdf::cos::Document::open(Arc::new(raw.into_bytes())).unwrap();
    let bytes = craft_pdf::cos::write_full(&source, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let mut s = Session::new();
    let id = s.open("shared-backdrop.pdf", None, Arc::new(bytes), None).unwrap();
    let black = |s: &Session, id| {
        let doc = s.get(id).unwrap();
        let mut renderer = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
        let out = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!((out.width, out.height), (100, 100));
        // PDF point (30, 30), inside the later black square, in top-down raster coordinates.
        let i = ((70 * out.width + 30) * 4) as usize;
        let rgba = &out.rgba[i..i + 4];
        assert!(rgba[0] < 20 && rgba[1] < 20 && rgba[2] < 20, "later artwork survives: {rgba:?}");
    };
    black(&s, id);
    s.apply(
        id,
        Edit::AddBackground { pages: vec![0], settings: Background { color: [1.0, 0.0, 0.0], ..Background::default() }, replace: false, file: None },
    )
    .unwrap();
    black(&s, id);
    s.undo(id).unwrap();
    black(&s, id);
    s.redo(id).unwrap();
    black(&s, id);
    let saved = s.save_bytes(id).unwrap();
    let reopened = s.open("incremental.pdf", None, saved.clone(), None).unwrap();
    black(&s, reopened);
    let doc = craft_pdf::cos::Document::open(saved).unwrap();
    let full = craft_pdf::cos::write_full(&doc, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let rewritten = s.open("full.pdf", None, Arc::new(full), None).unwrap();
    black(&s, rewritten);
    s.apply(rewritten, Edit::RemoveMarks { kind: MarkKind::Background }).unwrap();
    black(&s, rewritten);
}

#[test]
fn saving_without_deleting_pages_stays_incremental() {
    let (mut s, id) = session_with(3);
    let original = s.save_bytes(id).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert!(saved.starts_with(original.as_slice()), "an edit that deletes nothing is still appended");
}

/// Table 22, bit 4 (modify) withheld while forms may be filled in: the console's script may
/// set values, but not make a field read-only, required or hidden, which the property editor
/// refuses too; optimizing (a rewrite that removes data) is refused; bookmarks from the
/// structure copy the headings' text out, so they need copying (bit 5) as the text-style
/// bookmarks do.
#[test]
fn fill_only_documents_refuse_property_changes_from_the_console_and_optimizing() {
    let encrypt = |bytes: Vec<u8>, permissions: i32| {
        let mut doc = craft_pdf::cos::Document::open(Arc::new(bytes)).unwrap();
        doc.set_encryption(&craft_pdf::cos::NewEncryption {
            algorithm: craft_pdf::cos::Algorithm::Aes256,
            user_password: "",
            owner_password: "owner",
            permissions,
            encrypt_metadata: true,
            seed: [7; 32],
        })
        .unwrap();
        Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap())
    };
    let refused = Err(EditError::NotPermitted("changes to the document"));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, encrypt(scripted_form(), -1 ^ 0b1000), None).unwrap();
    assert!(s.get(id).unwrap().allows_form_filling() && !s.get(id).unwrap().allows_modification());
    assert_eq!(s.run_javascript(id, "getField('total').readonly = true;", None).map(|_| ()), refused);
    assert_eq!(s.run_javascript(id, "getField('total').display = display.hidden;", None).map(|_| ()), refused);
    // Not only the flags: installing a script or naming a field changes the form as well.
    assert_eq!(s.run_javascript(id, "getField('price').setAction('Calculate', 'app.alert(1)');", None).map(|_| ()), refused);
    assert_eq!(s.run_javascript(id, "getField('price').userName = 'X';", None).map(|_| ()), refused);
    assert!(!s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().read_only(), "nothing changed");
    s.run_javascript(id, "getField('price').value = 3;", None).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().value, ["3"], "values may be filled in");
    assert_eq!(s.optimize_job(id, &optimize::Settings::default(), &[]).map(|_| ()), refused);

    let id = s.open("tagged.pdf", None, encrypt(tagged_headings_fixture(), -1 ^ 0b1_0000), None).unwrap();
    assert_eq!(s.apply(id, Edit::BookmarksFromStructure), Err(EditError::NotPermitted("copying text and images")));
    assert!(s.get(id).unwrap().info.outline.is_empty());
}

/// PDF/A-2 6.1.2 through the ordinary save: Save as PDF/A on a file without a binary comment, or
/// with a 2.0 header, saves a file whose header verifies.
#[test]
fn save_as_pdfa_saves_a_compliant_file_header() {
    let plain = fixture(1);
    assert!(plain.starts_with(b"%PDF-1.7\n1 0 obj"), "the fixture has no binary comment");
    let mut newer = plain.clone();
    newer.splice(5..8, *b"2.0");
    for bytes in [plain, newer] {
        let mut s = Session::new();
        let id = s.open("x.pdf", None, Arc::new(bytes), None).unwrap();
        s.apply(id, Edit::ConvertPdfA { level: preflight::Level::A2b }).unwrap();
        let saved = s.save_bytes(id).unwrap();
        assert!(saved.starts_with(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n"), "{:?}", String::from_utf8_lossy(&saved[..20]));
        let reopened = craft_pdf::cos::Document::open(saved).unwrap();
        assert!(preflight::verify(&reopened, preflight::Level::A2b).iter().all(|i| i.clause != "6.1.2"));
    }
}

#[test]
fn word_documents_convert_with_skaf_docs() {
    let mut s = Session::new();
    let text = s.create_from_text("t", "Quarterly report").unwrap();
    let id = s.open("t.pdf", None, text, None).unwrap();
    let docx = s.get(id).unwrap().export_office(compare::OfficeFormat::Docx).unwrap();
    // Word can also save RTF under a .doc filename.
    let doc = br"{\rtf1\ansi Quarterly report\par}".to_vec();
    let mut merge = OfficeMerge::default();
    for (name, bytes) in [("Report.DoCx", docx), ("Report.DOC", doc)] {
        let bytes = Arc::new(bytes);
        let (kind, pdf) = s.convert_to_pdf(name, &bytes).unwrap();
        assert_eq!(kind, SourceKind::Office);
        for pdf in [
            pdf,
            s.as_pdf(name, &bytes).unwrap(),
            s.as_pdf_for_desktop_combine(name, &bytes).unwrap(),
            Arc::new(merge.convert(name, &bytes).unwrap()),
        ] {
            let converted = s.open_new("Report.pdf", pdf).unwrap();
            assert!(page_texts(&s, converted).concat().contains("Quarterly report"));
        }
    }
}

#[test]
fn office_documents_convert_for_desktop_combine() {
    const REPORT: &[u8] = br"{\rtf1\ansi{\fonttbl{\f0 Georgia;}}\f0\fs24 Quarterly report}";
    fn export(name: &str, input: &[u8]) -> Result<Vec<u8>, create::CreateError> {
        assert_eq!(name, "Report.rtf");
        assert_eq!(input, REPORT);
        let pdf = Session::new().create_from_text("Report", "Quarterly report").unwrap();
        Ok((*pdf).clone())
    }

    let mut s = Session::new();
    let rtf = Arc::new(REPORT.to_vec());
    // Desktop automation can prompt for permission. Always exercise the same routing
    // and PDF validation with a controlled exporter, even without an Office install.
    let pdf = s.as_pdf_for_desktop_combine_with("Report.rtf", &rtf, export).unwrap();
    let combined = s.open_new("Combined.pdf", pdf).unwrap();
    assert!(page_texts(&s, combined).concat().contains("Quarterly report"));
    assert!(s.as_pdf_for_desktop_combine_with("Report.rtf", &rtf, |_, _| Ok(b"not a PDF".to_vec())).is_err());

    #[cfg(not(target_arch = "wasm32"))]
    let live = if std::env::var("SKAF_TEST_NATIVE_OFFICE").as_deref() == Ok("1") {
        Some(s.as_pdf_for_desktop_combine("Report.rtf", &rtf))
    } else {
        create::libreoffice().map(|_| s.as_pdf_for_desktop_combine_with("Report.rtf", &rtf, create::office_to_pdf))
    };
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(pdf) = live {
        let combined = s.open_new("Converted.pdf", pdf.unwrap()).unwrap();
        assert!(page_texts(&s, combined).concat().contains("Quarterly report"));
    }
}
