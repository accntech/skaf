use super::*;

/// Fill & Sign text and text boxes read across as displayed on turned pages (scanned forms are
/// often stored sideways with `/Rotate`), including after save.
#[test]
fn typed_text_reads_across_as_displayed_on_rotated_pages() {
    for degrees in [0, 90, 180, 270] {
        let (mut session, id) = rotated_blank(degrees);
        let info = session.get(id).unwrap().info.pages[0].clone();
        // Displayed top-left of the text at (40, 60): a wide first line, then one letter below
        // its start.
        let at = info.view_to_user(40.0, 60.0);
        let at = [f64::from(at[0]), f64::from(at[1])];
        let rect = text_box_at(degrees, at, 120.0, 2.0 * 12.0 * 1.2 + 6.0).unwrap();
        let shape = Shape::Typewriter { rect, font_size: 12.0 };
        let style = Style::default_for(&shape);
        session
            .apply(
                id,
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    style,
                    shape,
                    contents: "MMMMMMMM
I"
                    .into(),
                    author: "Test".into(),
                }),
            )
            .unwrap();
        let check = |session: &Session, id: DocId| {
            let rendered = render_page(session, id);
            let dark = |x: u32, y: u32| stamp_pixel(&rendered, x, y)[..3].iter().all(|c| *c < 128);
            let ink: Vec<(u32, u32)> =
                (0..rendered.height).flat_map(|y| (0..rendered.width).map(move |x| (x, y))).filter(|&(x, y)| dark(x, y)).collect();
            assert!(!ink.is_empty(), "rotation {degrees}: no text drawn");
            let (x0, x1) = (ink.iter().map(|p| p.0).min().unwrap(), ink.iter().map(|p| p.0).max().unwrap());
            let (y0, y1) = (ink.iter().map(|p| p.1).min().unwrap(), ink.iter().map(|p| p.1).max().unwrap());
            // Rendered at scale 2: the text starts at the clicked point and runs to the right.
            assert!((x1 - x0) > 2 * (y1 - y0), "rotation {degrees}: ink {x0}..{x1} x {y0}..{y1} should be wide, not tall");
            assert!(x0.abs_diff(80) < 16 && y0.abs_diff(120) < 16, "rotation {degrees}: text starts at ({x0}, {y0}), not near (80, 120)");
            // The lone "I" is on the second line under the start of the first, not upside down
            // (above the end).
            let mid = (y0 + y1) / 2;
            let lower: Vec<u32> = ink.iter().filter(|p| p.1 > mid + 2).map(|p| p.0).collect();
            assert!(!lower.is_empty() && lower.iter().all(|x| *x < x0 + (x1 - x0) / 4), "rotation {degrees}: second line is not under the start");
        };
        check(&session, id);
        let saved = session.save_bytes(id).unwrap();
        let mut reopened = Session::new().with_clock(|| 1_700_000_000);
        let again = reopened.open("drawing.pdf", None, saved, None).unwrap();
        check(&reopened, again);
    }
}

#[test]
fn deleting_an_added_image_preserves_its_metadata_on_a_page_sharing_the_stream() {
    let mut session = Session::new();
    let blank = session.create_blank(300., 400., 2).unwrap();
    let id = session.open_new("Image.pdf", blank).unwrap();
    session.apply(id, Edit::AddImage { page: 0, rect: Some([40., 50., 120., 90.]), name: "Image.png".into(), bytes: quadrant_png() }).unwrap();

    let mut cos = craft_pdf::cos::Document::open(session.save_bytes(id).unwrap()).unwrap();
    let pages = model::pages(&cos);
    let contents = pages[0].dict.get(b"Contents").unwrap().clone();
    let resources = pages[0].dict.get(b"Resources").unwrap().clone();
    cos.update_dict(pages[1].obj, |page| {
        page.set(b"Contents".to_vec(), contents);
        page.set(b"Resources".to_vec(), resources);
    })
    .unwrap();
    let bytes = craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let id = session.open("Shared image.pdf", None, Arc::new(bytes), None).unwrap();
    let added_pages = |session: &Session| session.get(id).unwrap().added().iter().map(|item| item.page).collect::<Vec<_>>();
    assert_eq!(added_pages(&session), vec![0, 1]);

    session.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Delete }).unwrap();
    let doc = session.get(id).unwrap();
    assert!(doc.page_images(0).is_empty());
    assert_eq!(doc.page_images(1).len(), 1);
    assert_eq!(added_pages(&session), vec![1]);
    session.undo(id).unwrap();
    assert_eq!(added_pages(&session), vec![0, 1]);
}

/// A font of an Adobe CJK collection that a PDF does not embed is drawn with an installed face on
/// the viewer's pool only. An export of the same page, which can be saved, has nothing drawn with
/// an installed font (licences.md; docs/development.md "Fonts and attribution"). Skipped where no such face is installed.
#[test]
fn installed_cjk_fonts_draw_in_the_viewer_but_not_in_an_export() {
    let content = "BT /F1 40 Tf 5 15 Td <7E419AD45B57> Tj ET";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /MSung-Light /Encoding /UniCNS-UCS2-H /DescendantFonts [6 0 R] >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType0 /BaseFont /MSung-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (CNS1) /Supplement 2 >> /FontDescriptor 7 0 R /DW 1000 >> endobj
7 0 obj << /Type /FontDescriptor /FontName /MSung-Light /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let mut s = Session::new();
    let id = s.open("cns1.pdf", None, Arc::new(pdf.into_bytes()), None).unwrap();
    let doc = s.get(id).unwrap();
    doc.set_render_queue(vec![render::RenderRequest { page: 0, kind: render::RequestKind::Pixels, scale: 1.0, ..Default::default() }]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let viewer = loop {
        if let Some(page) = doc.try_rendered_page() {
            assert!(page.error.is_none(), "{:?}", page.error);
            break page;
        }
        assert!(std::time::Instant::now() < deadline, "page render did not finish");
        std::thread::yield_now();
    };
    let inked = |rgba: &[u8]| rgba.as_chunks::<4>().0.iter().filter(|c| c[0] < 128).count();
    // Whether this machine has a face that can draw the page at all, asked of a renderer with the
    // fallback switched on by hand, so a viewer pool that lost it fails below instead of skipping.
    let probe = render::PageRenderer::new(doc.display.clone(), render::RenderConfig { system_fonts: true, ..Default::default() })
        .render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(probe.error.is_none(), "{:?}", probe.error);
    if inked(&probe.rgba) < 300 {
        eprintln!("no installed Traditional Chinese face (or SKAF_SYSTEM_FONTS=0): skipped");
        return;
    }
    assert!(inked(&viewer.rgba) > 300, "the viewer's pool draws it with the installed face ({} dark pixels)", inked(&viewer.rgba));
    let png = export::Exporter::new(doc).png(0, 72.0).unwrap();
    let exported = image::load_from_memory(&png).unwrap().into_rgba8();
    assert!(inked(exported.as_raw()) < 50, "an export draws nothing with an installed font ({} dark pixels)", inked(exported.as_raw()));

    // Reload rebuilds the pool when retaining a view preference. That path must keep
    // the display-only fallback too; otherwise Chinese disappears after a file refresh.
    let bytes = doc.bytes.clone();
    assert!(s.set_hide_comments(id, true));
    s.reload(id, bytes).unwrap();
    let doc = s.get(id).unwrap();
    assert!(doc.comments_hidden());
    doc.set_render_queue(vec![render::RenderRequest { page: 0, scale: 1.0, ..Default::default() }]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let reloaded = loop {
        if let Some(page) = doc.try_rendered_page() {
            assert!(page.error.is_none(), "{:?}", page.error);
            break page;
        }
        assert!(std::time::Instant::now() < deadline, "reloaded page render did not finish");
        std::thread::yield_now();
    };
    assert!(inked(&reloaded.rgba) > 300, "reload must retain visible Chinese text");
}

#[test]
fn metadata_edit_keeps_the_renderer_without_changing_page_content() {
    let (mut s, id) = session_with(1);
    let request = render::RenderRequest { page: 0, kind: render::RequestKind::Pixels, scale: 1.0, ..Default::default() };
    let render = |session: &Session| {
        let doc = session.get(id).unwrap();
        doc.set_render_queue(vec![request]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if let Some(page) = doc.try_rendered_page() {
                assert!(page.error.is_none(), "{:?}", page.error);
                return (doc.render_stats(), page.rgba);
            }
            assert!(std::time::Instant::now() < deadline, "page render did not finish");
            std::thread::yield_now();
        }
    };

    let (before, before_pixels) = render(&s);
    assert_eq!(before.page_interpretations, 1);
    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Report".into() }).unwrap();
    assert_eq!(s.get(id).unwrap().info_value("Title").as_deref(), Some("Report"));
    assert_eq!(s.get(id).unwrap().render_stats().page_interpretations, 1, "a metadata edit keeps the renderer and its page interpretation");
    let (after, after_pixels) = render(&s);
    assert_eq!(after.page_interpretations, 2, "the same renderer serves the second request, so its count continues");
    assert_eq!(before_pixels, after_pixels, "document properties do not change page pixels");
}

#[test]
fn metadata_edits_and_history_reuse_the_render_pool() {
    let (mut s, id) = session_with(1);
    let pixels = shown(&s, id, 0).rgba;
    let doc = s.get(id).unwrap();
    let stats = doc.render_stats();
    let display = doc.display.clone();
    assert_eq!(stats.page_interpretations, 1);

    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Report".into() }).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.title.as_deref(), Some("Report"));
    assert_eq!(doc.render_stats(), stats);
    assert!(Arc::ptr_eq(&doc.display, &display));
    assert_eq!(pixels.as_ref().len(), 200 * 300 * 4);

    s.undo(id).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.title, None);
    assert_eq!(doc.render_stats(), stats);
    assert!(Arc::ptr_eq(&doc.display, &display));

    s.redo(id).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.title.as_deref(), Some("Report"));
    assert_eq!(doc.render_stats(), stats);
    assert!(Arc::ptr_eq(&doc.display, &display));
}

#[test]
fn failed_edit_changes_nothing() {
    let (mut s, id) = session_with(2);
    let before = s.get(id).unwrap().bytes.clone();
    let err = s.apply(id, Edit::DeletePages { pages: vec![0, 1] }).unwrap_err();
    assert_eq!(err, EditError::Organize(organize::OrganizeError::WouldRemoveAllPages));
    let doc = s.get(id).unwrap();
    assert!(!doc.dirty);
    assert_eq!(doc.can_undo(), None);
    assert_eq!(doc.bytes, before);
}

/// #1937: a file whose cross-reference data had to be rebuilt saved as its original bytes when
/// nothing was edited, so the damage Document Properties reported as repaired was still in the
/// file. Save writes the rebuilt file in full; reopened, it needs no repair.
#[test]
fn a_repaired_file_is_rewritten_by_save_even_without_edits() {
    let good = fixture(2);
    // Every offset in the table is off by the inserted line: the chain reads but leads nowhere.
    let mut shifted = b"%PDF-1.7\n%shifted\n".to_vec();
    shifted.extend_from_slice(&good[b"%PDF-1.7\n".len()..]);
    // No cross-reference table at all.
    let mut lost = good.clone();
    lost.truncate(good.windows(9).rposition(|w| w == b"startxref").unwrap());
    lost.extend_from_slice(b"startxref\n999999\n%%EOF\n");
    for (name, damaged) in [("shifted", shifted), ("lost", lost)] {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        let id = s.open("broken.pdf", Some("/tmp/broken.pdf".into()), Arc::new(damaged.clone()), None).unwrap();
        let doc = s.get(id).unwrap();
        assert!(doc.repair_log().iter().any(|l| l.contains("rebuilt cross-reference index")), "{name}: {:?}", doc.repair_log());
        assert_eq!(doc.info.pages.len(), 2, "{name}");
        assert!(!doc.dirty, "{name}: a repair is not an edit");
        let saved = s.save_bytes(id).unwrap();
        assert_ne!(&saved[..], &damaged[..], "{name}: the damaged bytes are not what Save writes");
        let reopened = craft_pdf::cos::Document::open(saved.clone()).unwrap();
        assert!(reopened.repair_log().is_empty(), "{name}: {:?}", reopened.repair_log());
        assert_eq!(reopened.revisions().len(), 1, "{name}");
        s.mark_saved(id, saved.clone(), None).unwrap();
        let doc = s.get(id).unwrap();
        assert!(doc.repair_log().is_empty(), "{name}: {:?}", doc.repair_log());
        assert_eq!(doc.info.pages.len(), 2, "{name}");
        // Sound now: saving again without edits writes the same bytes.
        assert_eq!(s.save_bytes(id).unwrap(), saved, "{name}");
    }
}

/// A damaged file that is signed keeps its bytes on a Save without edits: rewriting it in full
/// to put the repair on disk would invalidate its signatures without a word.
#[test]
fn a_signed_repaired_file_keeps_its_bytes_when_saved_without_edits() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(1)), None).unwrap();
    let opts = SignOptions { page: 0, rect: Some([20.0, 20.0, 180.0, 60.0]), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    // A trailing `startxref` that points nowhere: the signed revision's bytes are untouched, but
    // the file's cross-reference data has to be rebuilt.
    let mut damaged = signed.to_vec();
    damaged.extend_from_slice(b"\nstartxref\n999999\n%%EOF\n");
    let mut t = Session::new().with_clock(|| 1_800_000_000);
    let tid = t.open("damaged.pdf", Some("/tmp/damaged.pdf".into()), Arc::new(damaged.clone()), None).unwrap();
    let doc = t.get(tid).unwrap();
    assert!(doc.repair_log().iter().any(|l| l.contains("rebuilt cross-reference index")), "{:?}", doc.repair_log());
    assert!(doc.is_signed());
    assert_eq!(&t.save_bytes(tid).unwrap()[..], &damaged[..], "a signed file is not rewritten without edits");
}

#[test]
fn utf16_and_code_page_text_files_convert_to_their_text() {
    let mut s = Session::new();
    // Notepad's "Unicode": UTF-16 little endian with a byte order mark.
    let mut utf16 = vec![0xFF, 0xFE];
    utf16.extend("Grüße aus Köln".encode_utf16().flat_map(u16::to_le_bytes));
    let (_, pdf) = s.convert_to_pdf("notes.txt", &Arc::new(utf16)).unwrap();
    let id = s.open_new("notes.pdf", pdf).unwrap();
    assert_eq!(page_texts(&s, id), ["Grüße aus Köln"]);
    // A UTF-8 byte order mark is not text; Windows-1252 bytes are not replacement characters.
    let (_, pdf) = s.convert_to_pdf("menu.txt", &Arc::new(b"\xEF\xBB\xBFCaf\xC3\xA9".to_vec())).unwrap();
    let id = s.open_new("menu.pdf", pdf).unwrap();
    assert_eq!(page_texts(&s, id), ["Café"]);
    let (_, pdf) = s.convert_to_pdf("old.txt", &Arc::new(b"Cr\xE8me br\xFBl\xE9e".to_vec())).unwrap();
    let id = s.open_new("old.pdf", pdf).unwrap();
    assert_eq!(page_texts(&s, id), ["Crème brûlée"]);
}

/// The renderer can open an encrypted file the editing parser rejects. Its permission bits are
/// then unknown, which is not the same as none: copying and printing stay refused.
#[test]
fn an_encrypted_document_without_an_editor_allows_neither_copying_nor_printing() {
    let mut s = Session::new();
    let id = s.open("r.pdf", None, protected("", "owner", -1 ^ 0b1_0000), None).unwrap();
    s.doc_mut(id).unwrap().editor = None;
    let d = s.get(id).unwrap();
    assert!(d.info.encrypted && d.permissions().is_none());
    assert!(!d.allows_copying() && !d.allows_printing());
    let (mut s, plain) = session_with(1);
    s.doc_mut(plain).unwrap().editor = None;
    assert!(s.get(plain).unwrap().allows_copying(), "an unencrypted document is not restricted");
}

/// Table 22, bit 12 clear: printing is limited to a low-level representation. Whatever the
/// settings ask for, the print-ready PDF carries each page as a picture of at most 150 dpi, with
/// no text or vector artwork left; the owner password lifts the limit.
#[test]
fn low_resolution_printing_prints_pictures_of_at_most_150_dpi() {
    let bytes = protected("", "owner", -1 ^ (1 << 11));
    let mut s = Session::new();
    let low = s.open("low.pdf", None, bytes.clone(), None).unwrap();
    let width = f64::from(s.get(low).unwrap().info.pages[0].width);
    let actual = print::Settings { pages: vec![0], layout: print::Layout::Size(print::SizeMode::Actual), ..Default::default() };
    for raster in [None, Some(print::Raster { dpi: 600.0, grayscale: false, black_only: false, colour: None })] {
        let printed = s.print_pdf(low, &print::Settings { raster: raster.clone(), ..actual.clone() }).unwrap();
        let mut s2 = Session::new();
        let id2 = s2.open("print.pdf", None, Arc::new(printed.clone()), None).unwrap();
        assert!(page_texts(&s2, id2).iter().all(|t| t.trim().is_empty()), "{raster:?}: no text is left");
        let doc = craft_pdf::cos::Document::open(Arc::new(printed)).unwrap();
        let widths: Vec<i64> = doc
            .scan_objects()
            .filter_map(|(_, o)| match &*o {
                craft_pdf::cos::Object::Stream(st) if st.dict.name(b"Subtype") == Some(b"Image") => st.dict.int(b"Width"),
                _ => None,
            })
            .collect();
        assert!(!widths.is_empty() && widths.iter().all(|&w| w as f64 <= width * 150.0 / 72.0 + 1.0), "{raster:?}: {widths:?} px for {width} pt");
    }
    let owner = s.open("low.pdf", None, bytes, Some("owner")).unwrap();
    let printed = s.print_pdf(owner, &actual).unwrap();
    let mut s2 = Session::new();
    let id2 = s2.open("print.pdf", None, Arc::new(printed), None).unwrap();
    assert!(page_texts(&s2, id2).iter().any(|t| !t.trim().is_empty()), "the owner prints the pages themselves");
}

#[test]
fn bookmark_edits_show_in_the_viewer_undo_and_save() {
    let (mut s, id) = session_with(3);
    let titles = |s: &Session| outline_titles(&s.get(id).unwrap().info.outline);
    s.apply(id, Edit::AddBookmark { parent: vec![], index: 0, title: "Start".into(), page: 0, left: None, top: None }).unwrap();
    s.apply(id, Edit::AddBookmark { parent: vec![], index: 1, title: "End".into(), page: 2, left: None, top: None }).unwrap();
    s.apply(id, Edit::AddBookmark { parent: vec![1], index: 0, title: "Détail".into(), page: 1, left: None, top: None }).unwrap();
    // The inspector (an independent parser) sees the same tree and destinations.
    assert_eq!(titles(&s), ["Start→1", "End→3[Détail→2]"]);
    s.apply(id, Edit::MoveBookmark { from: vec![1, 0], to_parent: vec![], index: 0 }).unwrap();
    s.apply(id, Edit::RenameBookmark { path: vec![2], title: "Finish".into() }).unwrap();
    s.apply(id, Edit::SetBookmarkPage { path: vec![1], page: 1 }).unwrap();
    assert_eq!(titles(&s), ["Détail→2", "Start→2", "Finish→3"]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Set bookmark destination"));
    s.undo(id).unwrap();
    assert_eq!(titles(&s), ["Détail→2", "Start→1", "Finish→3"]);
    s.apply(id, Edit::DeleteBookmark { path: vec![0] }).unwrap();
    assert!(matches!(s.apply(id, Edit::DeleteBookmark { path: vec![7] }), Err(EditError::Bookmark(_))));

    let saved = s.save_bytes(id).unwrap();
    let mut again = Session::new();
    let id2 = again.open("again.pdf", None, saved, None).unwrap();
    assert_eq!(outline_titles(&again.get(id2).unwrap().info.outline), ["Start→1", "Finish→3"]);
}

/// #1693: the document's text styles, largest first, and bookmarks made from the chosen ones:
/// chapters at level 1, sections nested under the chapter before them. A two-line title is one
/// bookmark; a subset of the same font and a size set by the text matrix count as the style.
/// Each bookmark goes to its heading's top. One undo step; no style, or none in use, is refused.
#[test]
fn bookmarks_from_text_styles_nest_the_headings_and_undo() {
    let mut s = Session::new();
    let id = s.open("styled.pdf", None, Arc::new(styled_headings_fixture()), None).unwrap();
    let styles = s.get(id).unwrap().text_styles();
    let listed: Vec<(String, f64, bool, usize, usize)> =
        styles.iter().map(|u| (u.style.font.clone(), u.style.size, u.style.bold, u.lines, u.pages)).collect();
    assert_eq!(
        listed,
        [
            ("Helvetica-Bold".to_string(), 18.0, true, 3, 2),
            ("Helvetica-Bold".to_string(), 14.0, true, 5, 3),
            ("Helvetica".to_string(), 11.0, false, 3, 2),
        ]
    );
    assert_eq!(styles[0].sample, "Chapter One");
    let (chapter, section) = (styles[0].style.clone(), styles[1].style.clone());
    s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![chapter.clone(), section.clone()] }).unwrap();
    let outline = s.get(id).unwrap().info.outline.clone();
    assert_eq!(
        outline_titles(&outline),
        ["Untitled→0[Chapter One→1[Section A→1],Chapter Two and its subtitle→2[Section B→2,Section C→2,Left part→3,Right part→3]]"]
    );
    let first = &outline[0].children[0];
    match first.view {
        render::DestView::Xyz { left: None, top: Some(top), zoom: None } => {
            assert!((700.0..720.0).contains(&top), "the top of the heading's line: {top}")
        }
        ref v => panic!("{v:?}"),
    }
    assert_eq!(s.get(id).unwrap().can_undo(), Some("New bookmarks from text styles"));
    s.undo(id).unwrap();
    assert!(s.get(id).unwrap().info.outline.is_empty());
    // One level is enough; the sections are then left out.
    s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![chapter] }).unwrap();
    assert_eq!(outline_titles(&s.get(id).unwrap().info.outline), ["Untitled→0[Chapter One→1,Chapter Two and its subtitle→2]"]);
    s.undo(id).unwrap();
    // Nothing chosen, or a style no text is in: refused, nothing changes.
    let err = s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![] }).unwrap_err();
    assert!(err.to_string().contains("at least one bookmark level"), "{err}");
    let unused = skaf_pdf_engine_style(&section, 30.0);
    let err = s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![unused] }).unwrap_err();
    assert!(err.to_string().contains("no text is set in the chosen styles"), "{err}");
    assert!(s.get(id).unwrap().info.outline.is_empty());
}

/// CodeRabbit on #4560: a line goes to the first level whose style it is in, so the same style
/// for two levels (or one within the size tolerance of the other) would leave the later level
/// empty. Refused at the edit, for the dialog and automation alike; nothing changes.
#[test]
fn bookmarks_from_text_styles_refuse_one_style_for_two_levels() {
    let mut s = Session::new();
    let id = s.open("styled.pdf", None, Arc::new(styled_headings_fixture()), None).unwrap();
    let styles = s.get(id).unwrap().text_styles();
    let (chapter, section) = (styles[0].style.clone(), styles[1].style.clone());
    let near = skaf_pdf_engine_style(&section, section.size + 0.1);
    for levels in [vec![chapter.clone(), chapter.clone()], vec![chapter.clone(), section.clone(), near]] {
        let n = levels.len();
        let err = s.apply(id, Edit::BookmarksFromTextStyles { levels }).unwrap_err();
        assert!(err.to_string().contains(&format!("levels {} and {n} have the same text style", n - 1)), "{err}");
        assert!(s.get(id).unwrap().info.outline.is_empty());
    }
}

/// CodeRabbit on #4560: bookmark titles from text styles are the document's text, so a document
/// that forbids copying lists no styles and refuses the edit, as it refuses other extraction.
#[test]
fn bookmarks_from_text_styles_need_copying_permission() {
    let mut doc = craft_pdf::cos::Document::open(Arc::new(styled_headings_fixture())).unwrap();
    doc.set_encryption_legacy(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes256,
        user_password: "",
        owner_password: "owner",
        permissions: -1 ^ 0b1_0000,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
    let mut s = Session::new();
    let id = s.open("r.pdf", None, bytes.clone(), None).unwrap();
    assert!(s.get(id).unwrap().allows_assembly() && !s.get(id).unwrap().allows_copying());
    assert!(s.get(id).unwrap().text_styles().is_empty(), "no samples of text that may not be copied");
    let style = text_style_bookmarks::TextStyle { font: "Helvetica-Bold".into(), size: 18.0, bold: true, italic: false };
    let err = s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![style.clone()] }).unwrap_err();
    assert_eq!(err, EditError::NotPermitted("copying text and images"));
    let owner = s.open("r.pdf", None, bytes, Some("owner")).unwrap();
    assert!(!s.get(owner).unwrap().text_styles().is_empty());
    assert!(s.apply(owner, Edit::BookmarksFromTextStyles { levels: vec![style] }).is_ok(), "the owner may");
}

/// #7415: a heading's bookmark goes to the top of the heading as displayed. The same heading is
/// shown at the same place on four pages turned 0, 90, 180 and 270 degrees; on a quarter turn the
/// displayed top is a user-space x, so it is the destination's `left` and `top` stays unspecified.
#[test]
fn style_bookmarks_go_to_the_displayed_heading_top_on_turned_pages() {
    // (rotation, media box, text matrix): each shows "Birch Survey" at 90 pt from the left and
    // 130 pt (baseline) from the top of a 400 x 600 displayed page.
    let pages = [
        (0, "0 0 400 600", "1 0 0 1 90 470"),
        (90, "0 0 600 400", "0 1 -1 0 130 90"),
        (180, "0 0 400 600", "-1 0 0 -1 310 130"),
        (270, "0 0 600 400", "0 -1 1 0 470 310"),
    ];
    let mut pdf = testkit::Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R >>").obj("<< /Type /Pages /Kids [3 0 R 5 0 R 7 0 R 9 0 R] /Count 4 >>");
    for (i, (rotate, media, tm)) in pages.iter().enumerate() {
        let content = format!("BT /F1 20 Tf {tm} Tm (Birch Survey) Tj ET");
        pdf = pdf
            .obj(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [{media}] /Rotate {rotate} /Resources << /Font << /F1 11 0 R >> >> /Contents {} 0 R >>",
                4 + 2 * i
            ))
            .stream("", &content);
    }
    let bytes = pdf.obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>").build();
    let mut s = Session::new();
    let id = s.open("turned.pdf", None, Arc::new(bytes), None).unwrap();
    let style = s.get(id).unwrap().text_styles()[0].style.clone();
    s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![style] }).unwrap();
    let doc = s.get(id).unwrap();
    let kids = &doc.info.outline[0].children;
    assert_eq!(kids.len(), 4);
    // The displayed top of the heading, from the upright page.
    let top_of_heading = {
        let cos = craft_pdf::cos::Document::open(doc.bytes.clone()).unwrap();
        let line = &::edit::text_lines(&cos, 0).unwrap()[0];
        600.0 - line.rect[1].max(line.rect[3]) as f32
    };
    assert!((110.0..115.0).contains(&top_of_heading), "{top_of_heading}");
    for (i, kid) in kids.iter().enumerate() {
        let page = &doc.info.pages[i];
        assert_eq!(page.rotation, pages[i].0);
        let [want_left, want_top] = page.xyz_for_view(None, Some(top_of_heading));
        match kid.view {
            render::DestView::Xyz { left, top, zoom: None } => {
                let near = |got: Option<f32>, want: Option<f32>| match (got, want) {
                    (None, None) => true,
                    (Some(g), Some(w)) => (g - w).abs() < 1.0,
                    _ => false,
                };
                assert!(near(left, want_left) && near(top, want_top), "rotate {}: got {left:?} {top:?}, want {want_left:?} {want_top:?}", pages[i].0);
            }
            ref v => panic!("{v:?}"),
        }
    }
}

/// #7415: on a turned page the headings are read in displayed order (top to bottom), a heading
/// set on two lines is one bookmark, and each goes to the top of its first displayed line. One
/// layout (two headings and a two-line heading, written to the file out of order) on pages turned
/// 0, 90, 180 and 270 degrees must give the same bookmarks at the same displayed tops, with and
/// without a crop box whose origin is not the page's.
#[test]
fn style_bookmarks_read_and_join_headings_as_displayed_on_turned_pages() {
    for cropped in [false, true] {
        let (mut s, id) = turned_headings_session(cropped);
        let style = s.get(id).unwrap().text_styles()[0].style.clone();
        s.apply(id, Edit::BookmarksFromTextStyles { levels: vec![style] }).unwrap();
        check_turned_headings(&s, id, cropped);
        // The destinations survive a save and reopen (`/XYZ left null` on the quarter turns).
        let bytes = s.save_bytes(id).unwrap();
        let mut s2 = Session::new();
        let id2 = s2.open("saved.pdf", None, bytes, None).unwrap();
        check_turned_headings(&s2, id2, cropped);
    }
}

/// Redaction removes text by the positions its own interpreter works out, and the renderer has
/// the last word: where the two disagree, a page that still shows a glyph mostly under a mark
/// fails the edit. The check is run here on a page nothing was removed from, as if the
/// interpreter had placed the word elsewhere. Only the overlay streams an apply added are left
/// out: a content stream of the input labelled like one (`/PCMark /Redaction`) is checked too.
#[test]
fn the_renderer_check_refuses_text_still_shown_under_a_mark() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let page = one_line_page_with("/Font << /F1 4 0 R >>", "/PCMark /Redaction", "BT /F1 16 Tf 20 150 Td (Public words then SECRET42) Tj ET");
    let id = s.open("shown.pdf", None, Arc::new(page), None).unwrap();
    mark_shown_text(&mut s, id, "SECRET42");
    let doc = s.get(id).unwrap();
    let mut cos = doc.editor.as_ref().unwrap().cos.clone();
    let model = model::pages(&cos);
    let marks: Vec<_> = redact::marks(&cos).into_iter().filter_map(|m| model.get(m.page).map(|p| (p.obj, m))).collect();
    let refused = |cos: &craft_pdf::cos::Document| {
        let shown = shown_under_redactions(cos, &marks, &[], None);
        matches!(shown, Err(EditError::Redact(redact::RedactError::Residue(n))) if n > 0)
    };
    assert!(refused(&cos));
    // The page's contents as an array, as they are once an apply has added its overlay.
    let page = model::pages(&cos).swap_remove(0);
    let contents = page.dict.get(b"Contents").cloned().unwrap();
    cos.update_dict(page.obj, |d| d.set(b"Contents".to_vec(), craft_pdf::cos::Object::Array(vec![contents]))).unwrap();
    assert!(refused(&cos), "the labelled input stream was not checked");
}

/// Inline image data `7FEI 1 0 0 1 200 0 cm` holds an `EI` the renderer ends the image at, so it
/// runs the `cm` and shows SECRET 200 pt to the right. Redaction reads the image the same way, so
/// a mark drawn over the word as shown takes it out of the file.
#[test]
fn text_after_an_inline_image_is_redacted_where_the_page_shows_it() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let page = one_line_page(
        "/Font << /F1 4 0 R >>",
        "BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7FEI 1 0 0 1 200 0 cm EI BT /F1 10 Tf 10 100 Td (SECRET) Tj ET",
    );
    let id = s.open("inline.pdf", None, Arc::new(page), None).unwrap();
    mark_shown_text(&mut s, id, "SECRET");
    s.apply(id, Edit::ApplyRedactions { pages: None }).unwrap();
    assert!(!page_texts(&s, id).concat().contains("SECRET"));
    let saved = s.save_bytes(id).unwrap();
    let held = |d: &[u8]| d.windows(6).any(|w| w == b"SECRET");
    assert!(!held(&saved), "the saved file holds the redacted word");
    let reopened = craft_pdf::cos::Document::open(saved).unwrap();
    assert!(
        !reopened.scan_objects().any(|(_, o)| matches!(&*o, craft_pdf::cos::Object::Stream(st) if st.decoded().is_ok_and(|d| held(&d)))),
        "a saved stream holds the redacted word"
    );
}

/// A word whose font and size an ExtGState /Font entry (`gs`) sets is placed where the renderer
/// draws it, so a mark drawn over it as displayed takes it out of the file.
#[test]
fn a_word_in_a_font_set_by_an_extgstate_is_redacted() {
    let line = "Public words then SECRET42 and more";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let by_gs = one_line_page("/ExtGState << /GS1 << /Type /ExtGState /Font [4 0 R 16] >> >>", &format!("BT /GS1 gs 20 150 Td ({line}) Tj ET"));
    let id = s.open("gs.pdf", None, Arc::new(by_gs), None).unwrap();
    mark_shown_text(&mut s, id, "SECRET42");
    s.apply(id, Edit::ApplyRedactions { pages: None }).unwrap();
    let shown = page_texts(&s, id).swap_remove(0);
    assert!(shown.starts_with("Public words then") && shown.ends_with("and more") && !shown.contains("SECRET42"), "{shown}");
    let saved = s.save_bytes(id).unwrap();
    let held = |d: &[u8]| d.windows(8).any(|w| w == b"SECRET42");
    assert!(!held(&saved), "the saved file holds the redacted word");
    let reopened = craft_pdf::cos::Document::open(saved).unwrap();
    assert!(
        !reopened.scan_objects().any(|(_, o)| matches!(&*o, craft_pdf::cos::Object::Stream(st) if st.decoded().is_ok_and(|d| held(&d)))),
        "a saved stream holds the redacted word"
    );
}

#[test]
fn crop_and_duplicate_pages_show_in_the_viewer() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::SetPageBox { pages: vec![0], which: PageBox::Crop, spec: BoxSpec::Margins([10.0, 20.0, 30.0, 40.0]) }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.can_undo(), Some("Crop page"));
    assert_eq!(d.info.pages[0].crop, [10.0, 20.0, 170.0, 260.0]);
    assert_eq!((d.info.pages[0].width, d.info.pages[0].height), (160.0, 240.0), "the viewer shows the cropped size");
    assert_eq!(d.page_boxes()[1][1], [0.0, 0.0, 200.0, 300.0]);
    s.apply(id, Edit::DuplicatePages { pages: vec![1], at: None }).unwrap();
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2", "Page 2"]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Duplicate page"));
}

/// With the white backdrops a background replaces taken away, a page's own white fill goes
/// clear on the sheet, so the picture behind shows where OK shows it; kept, the fill stays.
#[test]
fn the_pages_on_glass_lose_the_white_backdrop_a_background_replaces() {
    let mut s = Session::new();
    let id = s.open("a.pdf", None, Arc::new(backdrop_pdf(None)), None).unwrap();
    let doc = s.get(id).unwrap();
    let at = |p: &render::RenderedPage, x: u32, y: u32| {
        let i = (((p.height - 1 - y) * p.width + x) * 4) as usize;
        [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2], p.rgba[i + 3]]
    };

    let page = doc.pages_on_glass(Some(MarkKind::Background), true).unwrap().render_page(0, 1.0).unwrap();
    assert_eq!(at(&page, 5, 5)[3], 0, "the white backdrop is taken away: bare paper is clear");

    let page = doc.pages_on_glass(Some(MarkKind::Background), false).unwrap().render_page(0, 1.0).unwrap();
    assert_eq!(at(&page, 5, 5), [255, 255, 255, 255], "kept, the white backdrop paints the page");
}

#[test]
fn secondary_indexes_load_once_and_follow_edit_scopes() {
    reset_secondary_scan_counts();
    let (mut session, id) = session_with(1);
    assert_eq!(secondary_scan_counts(), (0, 0), "open does not scan markers or links");

    {
        let doc = session.get(id).unwrap();
        assert!(doc.marks().is_empty());
        assert!(doc.added().is_empty());
        assert!(doc.added().is_empty());
        assert_eq!(secondary_scan_counts(), (1, 0), "marks and added content share one scan");
        assert!(doc.links().is_empty());
        assert!(doc.links().is_empty());
        assert_eq!(secondary_scan_counts(), (1, 1), "repeated reads reuse the link list");
    }
    metadata_and_comment_edits_keep_the_indexes(&mut session, id);
    link_edits_rebuild_only_the_link_list(&mut session, id);
    content_and_marker_edits_rebuild_the_markers(&mut session, id);
}

#[test]
fn export_images_and_text_follow_the_working_file() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::RotatePages { pages: vec![1], degrees: 90 }).unwrap();
    let doc = s.get(id).unwrap();
    let mut ex = export::Exporter::new(doc);
    let png = ex.png(1, 144.0).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    // 200×300 pt rotated → 300×200 pt at 2 px/pt.
    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!((w, h), (600, 400));
    assert_eq!(ex.text_of(&[0, 1]).unwrap(), "Page 1\n\u{c}Page 2\n");
    assert!(ex.png(5, 72.0).is_err());
}

#[test]
fn flattening_keeps_the_look_and_drops_the_objects() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, Arc::new(form_fixture()), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "name".into(), value: FieldValue::Text("Ada".into()) }).unwrap();
    s.apply(id, rect_comment(0, [80.0, 80.0, 120.0, 120.0])).unwrap();
    let red_before = pixel(&s, id, 0, 100, 100);
    s.apply(id, Edit::Flatten { comments: true, fields: true }).unwrap();
    let d = s.get(id).unwrap();
    assert!(d.info.annotations.is_empty() && d.form.is_empty(), "no comments or fields remain");
    assert_eq!(pixel(&s, id, 0, 100, 100), red_before, "the rectangle is now page content");
    assert_eq!(page_texts(&s, id), ["Ada"], "the field's text is now page content");
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().form.len(), 2);
}

#[test]
fn added_text_and_images_render_and_stay_editable() {
    let (mut s, id) = session_with(1);
    let text = AddedText { rect: [20.0, 250.0, 180.0, 280.0], text: "Added note".into(), size: 12.0, ..AddedText::default() };
    s.apply(id, Edit::AddText { page: 0, text: text.clone() }).unwrap();
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add text"));
    assert!(page_texts(&s, id)[0].contains("Added note"), "the renderer's extractor sees page content");
    // A PNG, centred at its natural size.
    let img = craft_image_codecs::Image::from_u8(20, 10, craft_image_codecs::ChannelLayout::Rgb, vec![0u8; 600]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    s.apply(id, Edit::AddImage { page: 0, rect: None, name: "dot.png".into(), bytes: Arc::new(png) }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.added().len(), 2);
    assert_eq!(d.added()[1].content.rect(), [90.0, 145.0, 110.0, 155.0], "20×10 px at 72 dpi, centred on 200×300");
    let moved = d.added()[0].content.with_rect([30.0, 100.0, 190.0, 130.0]);
    s.apply(id, Edit::UpdateContent { page: 0, index: 0, content: moved }).unwrap();
    assert_eq!(s.get(id).unwrap().added()[0].content.rect()[3], 130.0);
    s.apply(id, Edit::DeleteContent { page: 0, index: 1 }).unwrap();
    assert_eq!(s.get(id).unwrap().added().len(), 1);
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().added().len(), 2);
}

/// Edit ▸ Copy and Paste of added content (#2636): a text box comes back with all its style, an
/// image with its picture and transforms, in the same document and in another.
#[test]
fn pasted_added_content_keeps_its_style_and_picture() {
    let (mut s, id) = session_with(2);
    let text = AddedText {
        rect: [20.0, 250.0, 180.0, 264.4],
        text: "Styled note".into(),
        family: FontFamily::Times,
        bold: true,
        italic: true,
        size: 12.0,
        color: [0.8, 0.1, 0.2],
        ink: None,
        align: TextAlign::Center,
        aligns: Vec::new(),
        char_spacing: 0.0,
        font_resource: None,
    };
    s.apply(id, Edit::AddText { page: 0, text: text.clone() }).unwrap();
    let copied = s.get(id).unwrap().added()[0].content.clone();
    let moved = copied.with_rect([40.0, 100.0, 200.0, 114.4]);
    s.apply(id, Edit::PasteContent { page: 1, content: moved.clone(), file: None }).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.can_undo(), Some("Paste"));
    assert_eq!(doc.added()[1].page, 1);
    assert_eq!(doc.added()[1].content, moved, "every part of the style, in the new box");

    // An image, turned, flipped and cropped.
    let px: Vec<u8> = (0..200).flat_map(|i| [(i % 256) as u8, 40, 200]).collect();
    let img = craft_image_codecs::Image::from_u8(20, 10, craft_image_codecs::ChannelLayout::Rgb, px).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 150.0, 150.0]), name: "p.png".into(), bytes: Arc::new(png) }).unwrap();
    let AddedContent::Image(mut img) = s.get(id).unwrap().added()[1].content.clone() else { panic!("the image is the page's second item") };
    (img.rotation, img.flip_h, img.crop) = (1, true, [0.1, 0.0, 0.2, 0.05]);
    s.apply(id, Edit::UpdateContent { page: 0, index: 1, content: AddedContent::Image(img.clone()) }).unwrap();
    let (ext, file) = s.get(id).unwrap().added_image_file(0, 1).unwrap();
    assert_eq!(ext, "png");
    let file = Some(("Pasted image.png".to_string(), Arc::new(file)));
    assert!(s.get(id).unwrap().added_image_file(0, 0).is_err(), "the first item is text");
    let pasted = AddedImage { rect: [60.0, 90.0, 160.0, 140.0], ..img.clone() };
    s.apply(id, Edit::PasteContent { page: 0, content: AddedContent::Image(pasted.clone()), file: file.clone() }).unwrap();
    let AddedContent::Image(got) = s.get(id).unwrap().added()[2].content.clone() else { panic!("an image was pasted") };
    assert_eq!(got, pasted, "the same picture object, box, turn, flip and crop");

    // Into another document: the picture comes along as a file of its own.
    let other = s.open("other.pdf", None, Arc::new(fixture(1)), None).unwrap();
    s.apply(other, Edit::PasteContent { page: 0, content: AddedContent::Image(pasted.clone()), file: file.clone() }).unwrap();
    s.apply(other, Edit::PasteContent { page: 0, content: copied.clone(), file: None }).unwrap();
    let d = s.get(other).unwrap();
    let AddedContent::Image(theirs) = &d.added()[0].content else { panic!("an image was pasted") };
    assert_eq!(AddedImage { image: img.image, ..theirs.clone() }, pasted, "the same box and transforms");
    assert_eq!(d.added_image_file(0, 0).unwrap().1, file.as_ref().unwrap().1.as_slice(), "the same picture");
    assert_eq!(d.added()[1].content, copied);
    // Pasted there again, it draws the first paste's picture object rather than storing a third.
    let first = theirs.image;
    s.apply(other, Edit::PasteContent { page: 0, content: AddedContent::Image(pasted.clone()), file: file.clone() }).unwrap();
    let AddedContent::Image(again) = s.get(other).unwrap().added()[2].content.clone() else { panic!("an image was pasted") };
    assert_eq!(again.image, first, "one picture object for both pastes");
    // The object holds another picture of the same size (another document's numbering, an undone
    // add): the file is embedded instead of drawing the wrong picture.
    let other_img = craft_image_codecs::Image::from_u8(20, 10, craft_image_codecs::ChannelLayout::Rgb, vec![7u8; 600]).unwrap();
    let other_png = craft_image_codecs::encode(&other_img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let other_file = Some(("other.png".to_string(), Arc::new(other_png)));
    s.apply(id, Edit::PasteContent { page: 0, content: AddedContent::Image(pasted.clone()), file: other_file }).unwrap();
    let AddedContent::Image(fresh) = s.get(id).unwrap().added()[3].content.clone() else { panic!("an image was pasted") };
    assert_ne!(fresh.image, img.image, "a picture object of its own");
    assert_ne!(s.get(id).unwrap().added_image_file(0, 3).unwrap().1, file.as_ref().unwrap().1.as_slice());
    assert!(matches!(
        s.apply(id, Edit::PasteContent { page: 0, content: AddedContent::Image(pasted), file: None }),
        Err(EditError::Edit(::edit::EditError::Invalid(_)))
    ));
    // Four items on page 1 and the pasted text on page 2.
    assert_eq!(s.get(id).unwrap().added().len(), 5, "refused pastes add nothing");
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().added().len(), 4, "a paste is one undo step");
}

/// An added JPEG 2000 picture is copied as the file it was added from: pasted into its own
/// document it draws the same object, and into another one it is embedded once.
#[test]
fn an_added_jpeg_2000_image_is_copied_as_its_file() {
    // A JP2 file (30 × 20, three components) with a stub codestream, as Add Image takes it.
    let bx = |ty: &[u8], payload: &[u8]| [((payload.len() + 8) as u32).to_be_bytes().as_slice(), ty, payload].concat();
    let ihdr = [20u32.to_be_bytes().as_slice(), &30u32.to_be_bytes(), &[0, 3, 7, 7, 0, 0]].concat();
    let signature = [0, 0, 0, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A];
    let file = [signature.as_slice(), &bx(b"ftyp", b"jp2 \0\0\0\0jp2 "), &bx(b"jp2h", &bx(b"ihdr", &ihdr)), &bx(b"jp2c", &[0xFF, 0x4F, 0xFF, 0x51])]
        .concat();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 110.0, 140.0]), name: "photo.jp2".into(), bytes: Arc::new(file.clone()) })
        .unwrap();
    let (ext, copied) = s.get(id).unwrap().added_image_file(0, 0).unwrap();
    assert_eq!((ext, &copied), ("jp2", &file), "the file as it was added");
    let AddedContent::Image(img) = s.get(id).unwrap().added()[0].content.clone() else { panic!("an image was added") };
    let copied = Arc::new(copied);
    let file = Some(("Pasted image.jp2".to_string(), copied.clone()));
    let pasted = AddedContent::Image(AddedImage { rect: [70.0, 80.0, 130.0, 120.0], ..img.clone() });
    s.apply(id, Edit::PasteContent { page: 0, content: pasted.clone(), file: file.clone() }).unwrap();
    assert!(matches!(&s.get(id).unwrap().added()[1].content, AddedContent::Image(i) if i.image == img.image), "the same picture object");
    let other = s.open("other.pdf", None, Arc::new(fixture(1)), None).unwrap();
    for _ in 0..2 {
        s.apply(other, Edit::PasteContent { page: 0, content: pasted.clone(), file: file.clone() }).unwrap();
    }
    let d = s.get(other).unwrap();
    let images: Vec<_> = d
        .added()
        .iter()
        .filter_map(|a| match &a.content {
            AddedContent::Image(i) => Some(i.image),
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0], images[1], "embedded once");
    assert_eq!(d.added_image_file(0, 0).unwrap().1, copied.as_slice());
}

#[test]
fn a_batch_of_content_edits_refreshes_the_added_content_and_marks() {
    let (mut s, id) = session_with(1);
    let text = |t: &str, y: f64| AddedText { rect: [20.0, y, 180.0, y + 14.4], text: t.into(), ..AddedText::default() };
    let edits = vec![Edit::AddText { page: 0, text: text("One", 200.0) }, Edit::AddText { page: 0, text: text("Two", 150.0) }];
    s.apply(id, Edit::Batch { label: "Script".into(), edits }).unwrap();
    assert_eq!(s.get(id).unwrap().added().len(), 2);
    s.apply(id, Edit::Batch { label: "Script".into(), edits: vec![Edit::DeleteContent { page: 0, index: 0 }] }).unwrap();
    assert_eq!(s.get(id).unwrap().added().len(), 1);
    let watermark =
        Edit::AddWatermark { pages: vec![0], settings: Watermark { text: "Draft".into(), ..Watermark::default() }, file: None, replace: false };
    s.apply(id, Edit::Batch { label: "Script".into(), edits: vec![watermark] }).unwrap();
    assert_eq!(s.get(id).unwrap().marks().len(), 1);
}

#[test]
fn added_images_rotate_flip_and_crop_as_drawn() {
    // A 20×10 image: left half red, right half blue.
    let mut px = Vec::new();
    for _y in 0..10 {
        for x in 0..20 {
            px.extend_from_slice(if x < 10 { &[255, 0, 0] } else { &[0, 0, 255] });
        }
    }
    let img = craft_image_codecs::Image::from_u8(20, 10, craft_image_codecs::ChannelLayout::Rgb, px).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    // A 100×100 box at (50, 100) on the 200×300 page.
    s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 150.0, 200.0]), name: "rb.png".into(), bytes: Arc::new(png) }).unwrap();
    let colour_at = |s: &Session, x: u32, y_from_top: u32| -> [u8; 3] {
        let doc = s.get(id).unwrap();
        let mut r = render::PageRenderer::new(doc.bytes.clone(), Default::default());
        let out = r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        let i = ((y_from_top * out.width + x) * 4) as usize;
        [out.rgba[i], out.rgba[i + 1], out.rgba[i + 2]]
    };
    let red = |c: [u8; 3]| c[0] > 200 && c[2] < 60;
    let blue = |c: [u8; 3]| c[2] > 200 && c[0] < 60;
    // Display y 100–200 is rows 100–200 from the top on a 300 pt page.
    assert!(red(colour_at(&s, 70, 150)) && blue(colour_at(&s, 130, 150)), "as placed: red left, blue right");
    let item = |s: &Session| s.get(id).unwrap().added()[0].content.clone();
    let AddedContent::Image(mut img) = item(&s) else { panic!() };
    img.rotation = 1;
    s.apply(id, Edit::UpdateContent { page: 0, index: 0, content: AddedContent::Image(img.clone()) }).unwrap();
    assert!(red(colour_at(&s, 100, 180)) && blue(colour_at(&s, 100, 120)), "a quarter turn left: red at the bottom");
    img.rotation = 0;
    img.flip_h = true;
    s.apply(id, Edit::UpdateContent { page: 0, index: 0, content: AddedContent::Image(img.clone()) }).unwrap();
    assert!(blue(colour_at(&s, 70, 150)) && red(colour_at(&s, 130, 150)), "flipped");
    img.flip_h = false;
    img.crop = [0.0, 0.0, 0.5, 0.0];
    s.apply(id, Edit::UpdateContent { page: 0, index: 0, content: AddedContent::Image(img.clone()) }).unwrap();
    assert!(red(colour_at(&s, 130, 150)), "the right half cropped away: red fills the box");
    // More than half from one side: only the blue right part is left.
    img.crop = [0.7, 0.0, 0.0, 0.0];
    s.apply(id, Edit::UpdateContent { page: 0, index: 0, content: AddedContent::Image(img) }).unwrap();
    assert!(blue(colour_at(&s, 53, 150)) && blue(colour_at(&s, 130, 150)), "70 % trimmed from the left: blue fills the box to its left edge");
}

#[test]
fn appearance_only_edit_preserves_gotor_action_semantics() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_vec(),
        b"<< /Type /Annot /Subtype /Link /Rect [10 10 80 30] /A << /S /GoToR /F (target.pdf) /D [2 /FitH 180] /NewWindow true >> >>".to_vec(),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        bytes.extend_from_slice(object);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());

    let mut session = Session::new();
    let id = session.open("source.pdf", Some("/docs/source.pdf".into()), Arc::new(bytes), None).unwrap();
    let before = session.get(id).unwrap().info.links[0].target.clone();
    let mut style = session.get(id).unwrap().links()[0].style;
    style.visible = true;
    style.width = 2.0;
    session.apply(id, Edit::SetLink { page: 0, index: 0, rect: None, action: None, style: Some(style) }).unwrap();

    let after = &session.get(id).unwrap().info.links[0].target;
    assert_eq!(*after, before, "the GoToR file, destination and /NewWindow hint must remain unchanged");
    assert_eq!(session.get(id).unwrap().links()[0].style, style, "the appearance edit is applied");
}

/// Metadata edits retain the original caption; the UI can still show its verdict badge.
#[test]
fn a_metadata_edit_keeps_the_original_signature_appearance() {
    let (mut s, vid) = trusted_layered_session();
    s.apply(vid, Edit::SetInfo { key: "Title".into(), value: "Contract".into() }).unwrap();
    let doc = s.get(vid).unwrap();
    assert_eq!(doc.signatures[0].status, SignatureStatus::Valid);
    assert!(bytes_has(&doc.display, b"Not Verified"));
    assert!(!bytes_has(&doc.display, b"Signature valid"));
}

/// An unchanged document never reaches the writer, so the edit is what makes this the
/// place the display copy would leak if saving ever read it.
#[test]
fn saving_after_an_edit_keeps_the_baked_appearance() {
    let (mut s, vid) = trusted_layered_session();
    s.apply(vid, Edit::SetInfo { key: "Title".into(), value: "Contract".into() }).unwrap();
    let saved = s.save_bytes(vid).unwrap();
    assert!(bytes_has(&saved, b"Not Verified"), "the writer keeps the baked appearance: {saved:?}");
    assert!(!bytes_has(&saved, b"Signature valid"), "the validated state never reaches the file");
}

#[test]
fn a_metadata_edit_keeps_the_regenerated_state() {
    let (mut s, id) = trusted_named_layer_session();
    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Contract".into() }).unwrap();
    let doc = s.get(id).unwrap();
    assert!(doc.signatures[0].verdict_shown, "the page still draws the state");
    let exported = exported_text(&s, id);
    assert!(exported.contains("Signature valid"), "{exported}");
}

#[test]
fn a_metadata_edit_that_changes_a_verdict_redraws_it() {
    // A certification that allows no changes: setting the title invalidates the signature, and
    // the page has to say so rather than keep the valid state it drew.
    let (signer, anchor) = test_identity();
    let mut cos = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let signed = sign_prepared_with(&mut cos, &signer, "D:20261002120000+01'00'", |v| {
        let reference = craft_pdf::cos::Lexer::new(
            b"[<< /Type /SigRef /TransformMethod /DocMDP /TransformParams << /Type /TransformParams /P 1 /V /1.2 >> >>]",
            0,
        )
        .object()
        .unwrap();
        v.set(b"Reference".to_vec(), reference);
    });
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("certified.pdf", None, Arc::new(signed), None).unwrap();
    s.set_trusted_certificates(vec![anchor]);
    assert_eq!(s.get(id).unwrap().signatures[0].status, SignatureStatus::Valid);
    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Changed".into() }).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.signatures[0].status, SignatureStatus::Invalid);
    assert!(doc.signatures[0].verdict_shown);
    let exported = exported_text(&s, id);
    assert!(exported.contains("Signature invalid"), "{exported}");
    let red = pixels_near(&displayed_pixels(&s, id), INVALID_RED);
    assert!(red > 500, "{red} red pixels");
}

#[test]
fn probe_edit_latency_on_a_large_signed_document() {
    // Bound peak memory when running in parallel with other workspace tests.
    let size = if std::env::var("SKAF_FULL_BENCH").as_deref() == Ok("1") { 120_000_000u32 } else { 4 * 1024 * 1024 };
    let big: Vec<u8> = (0..size).map(|i| b"0123456789 "[(i % 11) as usize]).collect();
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offs = vec![];
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", big.len() + 3).into_bytes(), b"%  ".to_vec(), big, b"\nendstream".to_vec()].concat(),
    ];
    for (i, o) in objs.iter().enumerate() {
        offs.push(pdf.len());
        pdf.extend(format!("{} 0 obj\n", i + 1).bytes());
        pdf.extend(o);
        pdf.extend(b"\nendobj\n");
    }
    let x = pdf.len();
    pdf.extend(b"xref\n0 5\n0000000000 65535 f \n");
    for o in offs {
        pdf.extend(format!("{o:010} 00000 n \n").bytes());
    }
    pdf.extend(format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n").bytes());
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let t = std::time::Instant::now();
    let id = s.open("big.pdf", None, Arc::new(pdf), None).unwrap();
    eprintln!("open: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    s.apply(id, rect_comment(0, [5.0, 10.0, 50.0, 50.0])).unwrap();
    eprintln!("comment edit before signing: {:?}", t.elapsed());
    s.undo(id).unwrap();
    let t = std::time::Instant::now();
    let signed = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    eprintln!("sign: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    s.mark_signed(id, signed, None).unwrap();
    eprintln!("mark_signed (reopen + validate): {:?}", t.elapsed());
    for k in 0..3 {
        let t = std::time::Instant::now();
        s.apply(id, rect_comment(0, [10.0 + k as f64, 10.0, 50.0, 50.0])).unwrap();
        eprintln!("comment edit {k}: {:?}", t.elapsed());
        let doc = s.get(id).unwrap();
        assert_eq!(doc.info.annotations.len(), k + 1);
        assert!(doc.is_signed());
        assert_eq!(doc.signatures[0].modification, sign::Modification::Allowed(vec![sign::kind::COMMENTS]));
    }
}

/// Scan & OCR ▸ Recognize text on a page that is only a picture of text (needs the models:
/// `cargo xtask models`; skipped without them).
#[test]
fn recognize_text_reads_the_euro_sign() {
    if ocr::Models::find().is_none() {
        eprintln!("skipped: default OCR models not installed");
        return;
    }
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let text = s.create_from_text("t", "Total amount due: €250 by Friday").unwrap();
    let id = s.open("text.pdf", None, text, None).unwrap();
    let png = export::Exporter::new(s.get(id).unwrap()).png(0, 150.0).unwrap();
    let scan = s.create_from_images(&[("scan.png".into(), png)]).unwrap();
    let id = s.open("scan.pdf", None, scan, None).unwrap();
    s.recognize_text(id, &[], ocr::OcrSettings::default()).unwrap();
    let text = page_texts(&s, id)[0].clone();
    // The model was trained with € where the ocrs crate's alphabet has a second E.
    assert!(text.contains("€250"), "{text}");
}

#[test]
fn recognize_text_makes_a_scanned_page_searchable() {
    if ocr::Models::find().is_none() {
        eprintln!("skipped: default OCR models not installed");
        return;
    }
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let (id, _) = synthetic_ocr_scan(&mut s);
    assert_eq!(page_texts(&s, id), [""], "a picture has no text");

    let found = s.recognize_text(id, &[], ocr::OcrSettings::default()).unwrap();
    assert_eq!(found.len(), 1);
    let text = page_texts(&s, id)[0].to_lowercase();
    for w in ["quick", "brown", "fox", "lazy"] {
        assert!(text.contains(w), "{text}");
    }
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Recognize text"));
    // The text sits over the words: "quick" is left of "lazy" and on the same line.
    let words = &found[0].words;
    let q = words.iter().find(|w| w.text.to_lowercase().contains("quick")).unwrap();
    let l = words.iter().find(|w| w.text.to_lowercase().contains("lazy")).unwrap();
    let top = |w: &ocr::PlacedWord| w.origin[1] + w.up[1];
    // OCR boxes can differ by a few pixels at 300 DPI and still sit on the same line.
    let line_tolerance = q.up[1].abs().max(l.up[1].abs()) / 4.0;
    assert!(q.origin[0] < l.origin[0] && (top(q) - top(l)).abs() < line_tolerance, "{q:?} {l:?}");

    // A second pass skips the page: it has text now.
    let again = s.recognize_text(id, &[], ocr::OcrSettings::default()).unwrap();
    assert!(again[0].skipped.is_some());
}

/// #1028: a page with its own text and a picture of text. By default it is skipped, as before;
/// with `skip_text_pages: false` the picture is read and the page's own text is not added again.
#[test]
fn recognize_text_reads_a_picture_on_a_page_that_has_text() {
    if ocr::Models::find().is_none() {
        eprintln!("skipped: default OCR models not installed");
        return;
    }
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let text = s.create_from_text("t", "The quick brown fox jumps over the lazy dog.").unwrap();
    let id = s.open("text.pdf", None, text, None).unwrap();
    let png = export::Exporter::new(s.get(id).unwrap()).png(0, 150.0).unwrap();
    let scan = s.create_from_images(&[("scan.png".into(), png)]).unwrap();
    let id = s.open("scan.pdf", None, scan, None).unwrap();
    // Real text in the empty lower part of the picture.
    let (w, h) = {
        let p = &s.get(id).unwrap().info.pages[0];
        (p.width as f64, p.height as f64)
    };
    let note = AddedText { rect: [w * 0.1, h * 0.75, w * 0.9, h * 0.85], text: "Invoice reference 4711".into(), size: 18.0, ..Default::default() };
    s.apply(id, Edit::AddText { page: 0, text: note }).unwrap();
    let count = |s: &Session, word: &str| page_texts(s, id)[0].to_lowercase().matches(word).count();
    assert_eq!((count(&s, "invoice"), count(&s, "brown")), (1, 0));

    let skipped = s.recognize_text(id, &[], ocr::OcrSettings::default()).unwrap();
    assert!(skipped[0].skipped.is_some(), "pages with text are still skipped by default");
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add text"), "nothing was added");

    let hybrid = ocr::OcrSettings { skip_text_pages: false, ..Default::default() };
    let found = s.recognize_text(id, &[], hybrid.clone()).unwrap();
    assert_eq!(found[0].skipped, None);
    assert!(found[0].already_on_page >= 2, "the page's own words were recognised and left out: {:?}", found[0]);
    let added = found[0].text().to_lowercase();
    assert!(added.contains("brown") && added.contains("lazy") && !added.contains("invoice"), "{added}");
    assert_eq!((count(&s, "invoice"), count(&s, "brown")), (1, 1), "{:?}", page_texts(&s, id));
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Recognize text"));

    // Reading the page again adds nothing: every word is there now.
    let again = s.recognize_text(id, &[], hybrid).unwrap();
    assert!(again[0].words.is_empty(), "{:?}", again[0]);
    assert_eq!((count(&s, "invoice"), count(&s, "brown")), (1, 1));
}

#[test]
/// Read inherited page boxes without dirtying the document and reject invalid box/page requests.
fn js_get_page_box_reads_effective_boxes_without_editing_the_document() {
    let (mut s, id) = session_with(1);
    s.set_javascript(true);
    let before = s.get(id).expect("opened document").can_undo().map(str::to_owned);
    let out = s.run_javascript(id, "JSON.stringify([this.getPageBox(), this.getPageBox('Media', 0)])", None).expect("script runs");
    assert_eq!(out.error, None, "{out:?}");
    assert_eq!(out.result.as_deref(), Some("[[0,300,200,0],[0,300,200,0]]"));
    assert_eq!(s.get(id).expect("document remains open").can_undo(), before.as_deref());

    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).expect("rotate page");
    let before = s.get(id).expect("rotated document").can_undo().map(str::to_owned);
    let out = s.run_javascript(id, "JSON.stringify(this.getPageBox('Crop', 0))", None).expect("script runs");
    assert_eq!(out.error, None, "{out:?}");
    assert_eq!(out.result.as_deref(), Some("[0,200,300,0]"));
    assert_eq!(s.get(id).expect("document remains open").can_undo(), before.as_deref());
}

#[test]
fn exporting_office_files_keeps_images() {
    let mut s = Session::new();
    let text = s.create_from_text("t", "Picture page").unwrap();
    let id = s.open("t.pdf", None, text, None).unwrap();
    let png = export::Exporter::new(s.get(id).unwrap()).png(0, 20.0).unwrap();
    let pic = s.create_from_images(&[("p.png".into(), png)]).unwrap();
    let pid = s.open("p.pdf", None, pic, None).unwrap();
    let d = s.get(pid).unwrap();
    assert_eq!(d.export_pages()[0].images.len(), 1);
    let docx = d.export_office(compare::OfficeFormat::Docx).unwrap();
    assert!(docx.windows(16).any(|w| w == b"word/media/image"));
    let pptx = d.export_office(compare::OfficeFormat::Pptx).unwrap();
    assert!(pptx.windows(15).any(|w| w == b"ppt/media/image"));
    if let Ok(dir) = std::env::var("SKAF_EXPORT_DIR") {
        std::fs::write(format!("{dir}/pic.docx"), &docx).unwrap();
    }
    assert!(String::from_utf8(d.export_office(compare::OfficeFormat::Html).unwrap()).unwrap().contains("data:image/png;base64,"));
}

#[test]
fn exporting_office_files_keeps_text_colour() {
    // #526: a dark green heading came out black in Word.
    let content = "BT /F1 24 Tf 0.05 0.23 0.18 rg 72 700 Td (Annual Report) Tj ET \
BT /F1 11 Tf 0 g 72 650 Td (Black body text that is long enough to be the body size.) Tj ET";
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".into(),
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
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    let mut s = Session::new();
    let id = s.open("c.pdf", None, Arc::new(pdf), None).unwrap();
    let d = s.get(id).unwrap();
    let html = String::from_utf8(d.export_office(compare::OfficeFormat::Html).unwrap()).unwrap();
    assert!(html.contains("style=\"color:#0D3B2E\">Annual Report"), "{html}");
    let pptx = d.export_office(compare::OfficeFormat::Pptx).unwrap();
    assert!(pptx.starts_with(b"PK"));
    assert!(pptx.windows(b"ppt/slides/slide1.xml".len()).any(|w| w == b"ppt/slides/slide1.xml"));
    let blocks = &d.export_pages()[0].blocks;
    assert!(blocks.iter().any(|b| b.text == "Annual Report" && b.color == [0.05, 0.23, 0.18]), "{blocks:?}");
}

/// A regular face whose letters the text matrix leans, a word processor's italic for a face
/// without one, exports as italic.
#[test]
fn exporting_office_files_keeps_letters_the_matrix_leans_italic() {
    let pdf = one_line_page(
        "/Font << /F1 4 0 R >>",
        "BT /F1 12 Tf 72 200 Td (Upright words) Tj ET BT /F1 12 Tf 1 0 0.2679 1 72 150 Tm (Leaning words) Tj ET",
    );
    let mut s = Session::new();
    let id = s.open("slanted.pdf", None, Arc::new(pdf), None).unwrap();
    let d = s.get(id).unwrap();
    let pages = d.export_pages();
    let italic = |text: &str| pages[0].blocks.iter().find(|b| b.text == text).map(|b| b.italic);
    assert_eq!((italic("Upright words"), italic("Leaning words")), (Some(false), Some(true)), "{:?}", pages[0].blocks);
    let html = String::from_utf8(d.export_office(compare::OfficeFormat::Html).unwrap()).unwrap();
    assert!(html.contains("<em>Leaning words</em>") && !html.contains("<em>Upright"), "{html}");
}

/// An upright face whose descriptor sets only the Italic flag (a THSarabunPSK subset with
/// `/Flags 96` and `/ItalicAngle 0`) exports upright; a non-zero italic angle exports italic.
#[test]
fn exporting_office_files_takes_italic_from_the_angle_not_the_flag_alone() {
    let font = |flags: u32, angle: i32| {
        format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /THSarabunPSK /Encoding /WinAnsiEncoding /FontDescriptor << /Type /FontDescriptor /FontName /THSarabunPSK /Flags {flags} /ItalicAngle {angle} >> >>"
        )
    };
    let pdf = one_line_page(
        &format!("/Font << /F1 {} /F2 {} >>", font(96, 0), font(32, -12)),
        "BT /F1 12 Tf 72 200 Td (Flagged words) Tj ET BT /F2 12 Tf 72 150 Td (Angled words) Tj ET",
    );
    let mut s = Session::new();
    let id = s.open("flagged.pdf", None, Arc::new(pdf), None).unwrap();
    let pages = s.get(id).unwrap().export_pages();
    let italic = |text: &str| pages[0].blocks.iter().find(|b| b.text == text).map(|b| b.italic);
    assert_eq!((italic("Flagged words"), italic("Angled words")), (Some(false), Some(true)), "{:?}", pages[0].blocks);
}

#[test]
fn office_export_positions_follow_the_displayed_crop_rotation_and_units() {
    use craft_pdf::cos::{Document as CosDocument, ObjRef, Object, SaveOptions, write_full};
    let mut pdf = CosDocument::open(Arc::new(fixture(1))).unwrap();
    let mut page = pdf.get(ObjRef::new(4, 0)).as_dict().unwrap().clone();
    page.set("CropBox", Object::Array([10, 20, 190, 280].map(Object::Int).to_vec()));
    page.set("Rotate", Object::Int(90));
    page.set("UserUnit", Object::Int(2));
    pdf.set(ObjRef::new(4, 0), page);
    let mut session = Session::new();
    let id = session.open("turned.pdf", None, Arc::new(write_full(&pdf, &SaveOptions::default()).unwrap()), None).unwrap();
    let doc = session.get(id).unwrap();
    let pages = doc.export_pages();
    let b = &pages[0].blocks[0];
    assert!((b.rotation + 90.0).abs() < 0.01, "clockwise page rotation: {b:?}");
    assert!((b.rect[0] - 248.0).abs() < 0.01, "crop and UserUnit applied: {b:?}");
    assert_eq!(b.size, 48.0);
    assert_eq!((pages[0].width, pages[0].height), (520.0, 360.0));
}

/// ISO 32000-2 Table 178: with `/LL`, `/L` gives the ends of the leader lines, and the line itself
/// is drawn `/LL` from it (above, for a positive `/LL` on a line drawn left to right). The page
/// view shows the line there, with its leaders down to `/L`, and nothing along `/L` itself.
#[test]
fn a_line_without_an_appearance_is_drawn_at_its_leader_length() {
    let objs: Vec<&[u8]> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>",
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
        b"<< /Type /Annot /Subtype /Line /Rect [0 0 200 300] /L [40 100 160 100] /LL 30 /C [1 0 0] /BS << /W 4 >> >>",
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
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("line.pdf", None, Arc::new(bytes), None).expect("opens");
    let p = shown(&s, id, 0);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    // y down: /L is row 200, the line itself row 170.
    assert_eq!(px(100, 170), vec![255, 0, 0, 255], "the line, 30 above /L");
    assert_eq!(px(40, 185), vec![255, 0, 0, 255], "the leader line at the start");
    assert_eq!(px(160, 185), vec![255, 0, 0, 255], "the leader line at the end");
    assert_eq!(px(100, 200), vec![255, 255, 255, 255], "nothing along /L");
}

/// A text box without `/AP`, `/BS` or `/Border` is drawn with the `/Border` default, a 1-pt
/// border in its text colour (ISO 32000-2 Table 166), and a redaction mark without `/AP` or
/// `/QuadPoints` is outlined around `/Rect` (Table 195), here in its array `/OC` colour.
#[test]
fn text_boxes_and_redaction_marks_without_appearances_show_their_outlines() {
    let objs: Vec<&[u8]> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>",
        b"<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>",
        b"<< /Type /Annot /Subtype /FreeText /Rect [20 200 180 260] /Contents (Box) /DA (1 0 0 rg /Helv 10 Tf) >>",
        b"<< /Type /Annot /Subtype /Redact /Rect [20 20 180 120] /IC [0 0 0] /OC [0 0 1] >>",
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
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("outlines.pdf", None, Arc::new(bytes), None).expect("opens");
    let p = shown(&s, id, 0);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..3].to_vec();
    // y down: the text box spans rows 40..100, the redaction mark rows 180..280; both left edges
    // are column 20.
    assert_eq!(px(20, 70), [255, 0, 0], "the text box's left border, in its /DA colour");
    assert_eq!(px(100, 99), [255, 0, 0], "the text box's bottom border");
    assert_eq!(px(20, 230), [0, 0, 255], "the redaction mark's outline, in its /OC colour");
    assert_eq!(px(100, 230), [255, 255, 255], "no fill before the redaction is applied");
}

#[test]
fn mixed_object_moves_are_one_undo_step_and_survive_save_reopen() {
    let (mut s, id) = session_with(1);
    let text = AddedText { text: "Added label".into(), rect: [20.0, 240.0, 140.0, 265.0], ..Default::default() };
    s.apply(id, Edit::AddText { page: 0, text }).unwrap();
    let image = image::RgbImage::from_pixel(12, 8, image::Rgb([240, 20, 20]));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    s.apply(id, Edit::AddImage { page: 0, rect: Some([40.0, 40.0, 80.0, 70.0]), name: "red.png".into(), bytes: Arc::new(png.into_inner()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved.clone(), None).unwrap();
    let before = s.get(id).unwrap().editable_objects(0).unwrap();
    assert_eq!(before.len(), 3, "one native paragraph, one added label and one added image");
    let generation = s.get(id).unwrap().edit_generation();
    let targets = before.iter().map(|o| o.target).collect();
    s.apply(id, Edit::MoveObjects { page: 0, objects: targets, offset: [24.0, -24.0] }).unwrap();
    let doc = s.get(id).unwrap();
    assert!(doc.dirty && doc.edit_generation() > generation);
    assert_eq!(doc.can_undo(), Some("Move objects"));
    let after = doc.editable_objects(0).unwrap();
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(a.text, b.text);
        for (i, (x, y)) in a.rect.iter().zip(b.rect).enumerate() {
            assert!((y - x - if i % 2 == 0 { 24.0 } else { -24.0 }).abs() < 0.001);
        }
    }
    let moved = s.save_bytes(id).unwrap();
    assert!(moved.starts_with(saved.as_ref()), "an incremental update preserves the original revision");
    let mut again = Session::new();
    let other = again.open("moved.pdf", None, moved.clone(), None).unwrap();
    assert_eq!(again.get(other).unwrap().editable_objects(0).unwrap(), after);
    assert_eq!(s.undo(id).unwrap().as_str(), "Move objects");
    assert_eq!(s.get(id).unwrap().editable_objects(0).unwrap(), before);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add image"), "one undo restores all three objects");
    s.redo(id).unwrap();
    assert_eq!(s.get(id).unwrap().editable_objects(0).unwrap(), after);
    let mut renderer = render::PageRenderer::new(moved, Default::default());
    let rendered = renderer.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    let pixel = |x: usize, y: usize| &rendered.rgba[(y * rendered.width as usize + x) * 4..][..3];
    assert!(pixel(84, 269)[0] > 200 && pixel(84, 269)[1] < 50, "the added image renders at its new position");
    assert!(pixel(45, 240).iter().all(|v| *v > 240), "the old image position is clear");
}

/// `refresh_content` re-reads only the derived lists the edit can change (undo/redo, with no
/// edit at hand, re-read both).
#[test]
fn content_refresh_lists_match_the_storages_an_edit_touches() {
    let target = |kind| ObjectTarget { kind, index: 0 };
    let added = [
        Edit::AddText {
            page: 0,
            text: AddedText {
                rect: [0.0, 0.0, 10.0, 10.0],
                text: String::new(),
                family: FontFamily::Helvetica,
                bold: false,
                italic: false,
                size: 12.0,
                color: [0.0, 0.0, 0.0],
                ink: None,
                align: TextAlign::Left,
                aligns: Vec::new(),
                char_spacing: 0.0,
                font_resource: None,
            },
        },
        Edit::EditTextBlock { page: 0, block: 0, text: String::new(), style: ::edit::BlockStyle::default() },
        Edit::MoveObjects { page: 0, objects: vec![target(crate::ObjectKind::Added)], offset: [1.0, 0.0] },
    ];
    for edit in &added {
        assert_eq!(Session::content_refresh_lists(Some(edit)), (true, false), "{}", edit.label());
    }
    let plain = [Edit::MoveObjects { page: 0, objects: vec![target(crate::ObjectKind::Text)], offset: [1.0, 0.0] }];
    for edit in &plain {
        assert_eq!(Session::content_refresh_lists(Some(edit)), (false, false), "{}", edit.label());
    }
    let marks = [Edit::AddWatermark { pages: vec![0], settings: Watermark::default(), replace: false, file: None }];
    for edit in &marks {
        assert_eq!(Session::content_refresh_lists(Some(edit)), (false, true), "{}", edit.label());
    }
    assert_eq!(Session::content_refresh_lists(None), (true, true), "undo/redo re-read both");
}

/// A content edit can add a font (Add text in Times); the narrow refresh leaves the font list
/// as it was, and `refresh_fonts` reads it again before Properties ▸ Fonts or `doc_info` show it.
#[test]
fn fonts_added_by_a_content_edit_show_after_refresh_fonts() {
    let (mut session, id) = session_with(1);
    let has_times = |s: &Session| s.get(id).unwrap().info.fonts.iter().any(|f| f.name.contains("Times"));
    assert!(!has_times(&session));
    let text = AddedText { text: "serif".into(), rect: [20.0, 20.0, 200.0, 60.0], family: FontFamily::Times, ..Default::default() };
    session.apply(id, Edit::AddText { page: 0, text }).unwrap();
    assert!(!has_times(&session), "the narrow refresh doesn't re-inspect");
    session.refresh_fonts(id);
    assert!(has_times(&session), "{:?}", session.get(id).unwrap().info.fonts);
    // Nothing changed since: a second call is a no-op.
    let fonts = format!("{:?}", session.get(id).unwrap().info.fonts);
    session.refresh_fonts(id);
    assert_eq!(format!("{:?}", session.get(id).unwrap().info.fonts), fonts);
}

#[test]
fn copy_image_finds_the_image_under_a_point_and_decodes_it_at_full_size() {
    let mut s = Session::new();
    let mut px = image::RgbaImage::new(3, 2);
    px.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    px.put_pixel(2, 1, image::Rgba([0, 0, 255, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(px.clone()).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let pic = s.create_from_images(&[("p.png".into(), png.into_inner())]).unwrap();
    let id = s.open("p.pdf", None, pic, None).unwrap();
    let d = s.get(id).unwrap();
    let r = d.page_images(0)[0].rect;
    // On its red top-left pixel; its other pixels but the blue one are transparent.
    assert_eq!(d.page_image_at(0, [r[0] + (r[2] - r[0]) / 6.0, r[3] - (r[3] - r[1]) / 4.0]), Some(0));
    assert_eq!(d.page_image_at(0, [(r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0]), None);
    assert_eq!(d.page_image_at(0, [r[2] + 10.0, r[3] + 10.0]), None);
    assert_eq!(d.page_image_at(7, [0.0, 0.0]), None);
    let (w, h, rgba) = d.page_image_rgba(0, 0).unwrap();
    assert_eq!((w, h), (3, 2));
    assert_eq!(rgba, px.into_raw());
    assert!(d.page_image_rgba(0, 1).is_err());

    // When the image is cropped, page_image_at only hit-tests the visible cropped region:
    let crop_keep = [r[0] + (r[2] - r[0]) * 0.25, r[1] + (r[3] - r[1]) * 0.25, r[0] + (r[2] - r[0]) * 0.75, r[1] + (r[3] - r[1]) * 0.75];
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Crop(crop_keep) }).unwrap();
    let d = s.get(id).unwrap();
    // Probe the red pixel: a picture is picked only where it shows, so a transparent pixel would
    // not hit-test positive whether or not it was cropped away.
    assert_eq!(d.page_image_at(0, [r[0] + (r[2] - r[0]) * 0.29, r[1] + (r[3] - r[1]) * 0.65]), Some(0));
    assert_eq!(d.page_image_at(0, [r[0] + 0.1, r[3] - 0.1]), None, "cropped-away corner must not hit-test positive");
}

/// Copy Image reads a JBIG2 image's `/JBIG2Globals`: here they hold the page information, and the
/// image's own stream only an extension segment decoders skip, so it has a picture only through
/// them. Its default pixel is black.
#[test]
fn copy_image_reads_the_globals_of_a_jbig2_picture() {
    let mut globals = vec![0, 0, 0, 0, 48, 0, 1, 0, 0, 0, 19];
    globals.extend_from_slice(&16u32.to_be_bytes());
    globals.extend_from_slice(&2u32.to_be_bytes());
    globals.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0]); // resolution, flags, striping
    let image = [0, 0, 0, 1, 62, 0, 1, 0, 0, 0, 0];
    let stream = |dict: &str, data: &[u8]| {
        let mut o = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        o
    };
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >>".to_vec(),
        stream("", b"q 160 0 0 20 20 100 cm /Im1 Do Q"),
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode /DecodeParms << /JBIG2Globals 6 0 R >>",
            &image,
        ),
        stream("", &globals),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    let mut s = Session::new();
    let id = s.open("scan.pdf", None, Arc::new(out), None).unwrap();
    let d = s.get(id).unwrap();
    let (w, h, rgba) = d.page_image_rgba(0, 0).unwrap();
    assert_eq!((w, h), (16, 2));
    assert!(rgba.chunks(4).all(|p| p == [0, 0, 0, 255]), "the page's default pixel, from the globals");
    // An Office export shares one allowance across its pictures. One past it is left out, and the
    // export says the page is missing something, as for a picture past its bytes.
    let (pages, truncated) = d.export_pages_within(true, 1 << 20, &mut craft_pdf::cos::ImageBudget::with_work(u64::MAX));
    assert_eq!((pages[0].images.len(), truncated.len()), (1, 0));
    let (pages, truncated) = d.export_pages_within(true, 1 << 20, &mut craft_pdf::cos::ImageBudget::with_work(0));
    assert!(pages[0].images.is_empty());
    assert_eq!(truncated, [0]);
}

/// An Office export leaves out a picture it can't encode, as it did. That isn't a page cut short:
/// only a picture past what the export may do is reported as one.
#[test]
fn an_office_export_doesnt_call_an_unreadable_picture_truncated() {
    let pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
        2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >> endobj\n\
        3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n\
        4 0 obj << /Length 31 >> stream\nq 160 0 0 20 20 100 cm /Im1 Do Q\nendstream endobj\n\
        5 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode /Length 4 >> stream\nnone\nendstream endobj\n\
        trailer << /Root 1 0 R >>\n%%EOF"
        .to_vec();
    let mut s = Session::new();
    let id = s.open("picture.pdf", None, Arc::new(pdf), None).unwrap();
    let (pages, truncated) = s.get(id).unwrap().export_pages_within(true, 1 << 20, &mut craft_pdf::cos::ImageBudget::with_work(u64::MAX));
    assert!(pages[0].images.is_empty());
    assert_eq!(truncated, Vec::<usize>::new());
}

/// Copy Image takes a JBIG2 picture as its pixels and as a PNG file, behind another filter
/// (ASCIIHexDecode) too: Export's decoding, through `ImageBudget::decode`.
#[test]
fn copy_image_copies_a_jbig2_picture_behind_another_filter() {
    // 16 × 2: the left half of the top row black, the rest white.
    let bits = [0x00, 0xFF, 0xFF, 0xFF];
    let coded = craft_pdf::filters::encode_jbig2_generic(&bits, 16, 2).unwrap();
    let hex: Vec<u8> = coded.iter().flat_map(|b| format!("{b:02x}").into_bytes()).chain(*b">").collect();
    let stream = |dict: &str, data: &[u8]| {
        let mut o = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        o
    };
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >>".to_vec(),
        stream("", b"q 160 0 0 20 20 100 cm /Im1 Do Q"),
        stream(
            "/Type /XObject /Subtype /Image /Width 16 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter [/ASCIIHexDecode /JBIG2Decode]",
            &hex,
        ),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    let mut s = Session::new();
    let id = s.open("scan.pdf", None, Arc::new(out), None).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.page_image_at(0, [30.0, 115.0]), Some(0));
    assert_eq!(d.page_image_copy_file(0, 0).unwrap().0, "png");
    let (w, h, rgba) = d.page_image_rgba(0, 0).unwrap();
    assert_eq!((w, h), (16, 2));
    let grey: Vec<u8> = rgba.chunks(4).map(|px| px[0]).collect();
    let expected: Vec<u8> = (0..32).map(|i| if i < 8 { 0 } else { 255 }).collect();
    assert_eq!(grey, expected, "the picture, black as 0");
}

#[test]
fn a_recovered_page_tree_opens_unmodified_and_edits_the_pages_shown() {
    let mut s = Session::new();
    let id = s.open("damaged.pdf", None, Arc::new(fixture_without_page_tree()), None).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.pages.len(), 2);
    assert!(!doc.editor.as_ref().unwrap().cos.is_modified(), "the repair is a revision of the opened file, not an unsaved edit");
    assert!(doc.repair_log().iter().any(|l| l.contains("page tree is missing")), "{:?}", doc.repair_log());
    s.apply(id, Edit::RotatePages { pages: vec![1], degrees: 90 }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.iter().map(|p| p.rotation).collect::<Vec<_>>(), [0, 90]);
}

#[test]
fn a_signed_document_rebuilt_from_object_headers_refuses_edits() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(2)), None).unwrap();
    let opts = SignOptions { page: 1, rect: Some([20.0, 20.0, 180.0, 60.0]), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    s.mark_signed(id, signed, None).unwrap();
    // A broken startxref: the file opens only by rebuilding from object headers, and any save
    // of it is a full rewrite.
    let mut bytes = s.get(id).unwrap().bytes.as_ref().clone();
    let sx = bytes.windows(10).rposition(|w| w == b"startxref\n").unwrap() + 10;
    let end = sx + bytes[sx..].iter().position(|b| !b.is_ascii_digit()).unwrap();
    bytes.splice(sx..end, b"1".iter().copied());
    let id = s.open("damaged.pdf", None, Arc::new(bytes), None).unwrap();
    assert!(s.get(id).unwrap().is_signed());
    assert!(s.get(id).unwrap().editor.as_ref().unwrap().cos.revisions().is_empty(), "the fixture must be rebuilt");
    assert!(matches!(s.apply(id, rect_comment(0, [80.0, 80.0, 120.0, 120.0])), Err(EditError::SignedRewrite(_))));
    assert!(!s.get(id).unwrap().dirty);
}

/// #6759: a rebuilt file whose page draws `4 0 R` alone signs as it is, and the signed file
/// shows the cover the page showed: the later `4 1 obj` nothing reaches changes nothing.
#[test]
fn a_rebuilt_file_signs_the_object_its_page_draws() {
    let (digital_id, _) = test_identity();
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("rebuilt.pdf", None, Arc::new(rebuilt_cover_file("4 0 R")), None).unwrap();
    assert!(s.get(id).unwrap().repair_log().iter().any(|l| l.contains("rebuilt cross-reference index")));
    assert!(shows_the_cover(&s, id), "the renderer draws 4 0 obj");
    let signed = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    let mut t = Session::new().with_clock(|| 1_800_000_000);
    let tid = t.open("signed.pdf", None, signed, None).unwrap();
    assert!(t.get(tid).unwrap().is_signed());
    assert!(shows_the_cover(&t, tid), "the signed file shows the cover");
}

/// The cap's boundary as the engine meets it: a 4096-byte name is read, and its signature blocks a
/// full rewrite.
#[test]
fn a_signature_named_at_the_cap_is_listed_and_blocks_a_full_rewrite() {
    let (s, id) = open_signed_field_named(4096);
    let doc = s.get(id).unwrap();
    let listed: Vec<_> = doc.signatures.iter().map(|r| (r.field.len(), r.signed)).collect();
    assert_eq!(listed, [(4096, true)], "the field is read, and no row stands for unread ones");
    assert_eq!(s.save_full_bytes(id).unwrap_err(), EditError::Signed);
}

/// One byte past the cap the field goes unread: the list says so, and a full rewrite is still
/// refused.
#[test]
fn a_signature_named_one_byte_past_the_cap_still_blocks_a_full_rewrite() {
    let (s, id) = open_signed_field_named(4097);
    let doc = s.get(id).unwrap();
    let unread = doc.signatures.iter().find(|r| r.field == "UnreadFields");
    let said = unread.map(|r| (r.signed, r.status, r.details.first().is_some_and(|d| d.message.starts_with("This form has too many fields"))));
    assert_eq!(said, Some((true, SignatureStatus::Unknown, true)), "{:?}", doc.signatures);
    assert_eq!(s.save_full_bytes(id).unwrap_err(), EditError::Signed);
}

/// Print as image (Acrobat's Advanced Print Setup): the print-ready PDF carries each page as a
/// picture, the size of the page, with no text left to search; in grayscale the pictures are
/// grey. A page used on several sheets is rendered once.
#[test]
fn printing_as_image_sends_pictures_instead_of_pages() {
    let (s, id) = session_with(3);
    let page_size = (s.get(id).unwrap().info.pages[1].width as f64, s.get(id).unwrap().info.pages[1].height as f64);
    let settings = print::Settings {
        pages: vec![1, 2, 1],
        layout: print::Layout::Size(print::SizeMode::Actual),
        raster: Some(print::Raster { dpi: 100.0, grayscale: false, black_only: false, colour: None }),
        ..Default::default()
    };
    let bytes = s.print_pdf(id, &settings).unwrap();
    let mut s2 = Session::new();
    let id2 = s2.open("print.pdf", None, Arc::new(bytes.clone()), None).unwrap();
    assert_eq!(s2.get(id2).unwrap().info.pages.len(), 3, "three sheets, one page each");
    assert!(page_texts(&s2, id2).iter().all(|t| t.trim().is_empty()), "pictures carry no text");
    let doc = craft_pdf::cos::Document::open(Arc::new(bytes)).unwrap();
    let images: Vec<craft_pdf::cos::Dict> = doc
        .scan_objects()
        .filter_map(|(_, o)| match &*o {
            craft_pdf::cos::Object::Stream(st) if st.dict.name(b"Subtype") == Some(b"Image") => Some(st.dict.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(images.len(), 2, "two distinct pages, each rendered once: {images:?}");
    // 100 dpi: the picture's pixels match the page size.
    let w = images.iter().map(|d| d.int(b"Width").unwrap_or(0)).max().unwrap();
    assert!((w as f64 - page_size.0 * 100.0 / 72.0).abs() <= 1.0, "{w} px for {} pt", page_size.0);
    assert!(images.iter().all(|d| d.name(b"ColorSpace") == Some(b"DeviceRGB")), "{images:?}");
    // Grayscale renders the pictures grey (the printer is not merely asked for monochrome).
    let grey = s
        .print_pdf(
            id,
            &print::Settings { raster: Some(print::Raster { dpi: 72.0, grayscale: true, black_only: false, colour: None }), ..settings.clone() },
        )
        .unwrap();
    let mut s3 = Session::new();
    let id3 = s3.open("grey.pdf", None, Arc::new(grey), None).unwrap();
    let mut ex = crate::export::Exporter::new(s3.get(id3).unwrap());
    let png = ex.png(0, 36.0).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert!(img.pixels().all(|p| p[0] == p[1] && p[1] == p[2]), "every pixel grey");
}

/// #6269: with app-managed colour the printed pictures carry the printer profile's values, not
/// sRGB's: a pure green page converted into a wider-gamut RGB profile gains red; without it the
/// pictures stay sRGB.
#[test]
fn app_managed_colour_converts_the_printed_pictures() {
    let pdf = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>")
        .stream("", "0 1 0 rg 0 0 100 100 re f")
        .build();
    let mut s = Session::new();
    let id = s.open("green.pdf", None, Arc::new(pdf), None).unwrap();
    let wide = craft_cms::Builtin::AdobeRgbCompat.profile().to_bytes();
    let colour = print::colour::ManagedColour {
        profile: print::colour::PrinterProfile::from_bytes(&wide).unwrap(),
        intent: print::colour::Intent::RelativeColorimetric,
        black_point: true,
    };
    let middle = |colour: Option<print::colour::ManagedColour>| {
        let settings = print::Settings {
            pages: vec![0],
            layout: print::Layout::Size(print::SizeMode::Actual),
            raster: Some(print::Raster { dpi: 72.0, grayscale: false, black_only: false, colour }),
            ..Default::default()
        };
        let mut out = Session::new();
        let printed = out.open("print.pdf", None, Arc::new(s.print_pdf(id, &settings).unwrap()), None).unwrap();
        let png = crate::export::Exporter::new(out.get(printed).unwrap()).png(0, 72.0).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        img.get_pixel(img.width() / 2, img.height() / 2).0
    };
    let srgb = middle(None);
    assert!(srgb[0] < 10 && srgb[1] > 245, "sRGB green: {srgb:?}");
    let converted = middle(Some(colour));
    assert!(converted[0] > 100 && converted[1] > 240, "the profile's values for sRGB green: {converted:?}");
}

/// #1936: a JPEG logo on a cover page reaches the Word file as the unchanged JPEG, both where it
/// sits clear of the title (inline) and where it overlaps it (a positioned page).
#[test]
fn exporting_a_jpeg_logo_to_word_keeps_the_image() {
    for (logo_y, overlaps) in [(650, false), (560, true)] {
        let pdf = jpeg_cover_pdf(logo_y);
        let mut s = Session::new();
        let id = s.open("c.pdf", None, Arc::new(pdf), None).unwrap();
        let d = s.get(id).unwrap();
        let pages = d.export_pages();
        assert_eq!((pages[0].images.len(), pages[0].images[0].ext), (1, "jpg"), "overlap {overlaps}");
        let jpeg = pages[0].images[0].bytes.clone();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        let docx = d.export_office(compare::OfficeFormat::Docx).unwrap();
        assert!(docx.windows(21).any(|w| w == b"word/media/image1.jpg"), "overlap {overlaps}");
        assert!(docx.windows(jpeg.len()).any(|w| w == &jpeg[..]), "the JPEG is stored unchanged (overlap {overlaps})");
    }
}

/// Cropping an existing page image (Acrobat's crop handles on a picture) shows only the chosen
/// box, the pixels staying where they are: `visible_rect` says what shows, the full placement is
/// unchanged, and a later move carries the crop along.
#[test]
fn cropping_an_existing_image_clips_it_and_moves_with_it() {
    let mut s = Session::new();
    let mut px = image::RgbaImage::new(40, 40);
    for (x, y, p) in px.enumerate_pixels_mut() {
        *p = if x < 20 {
            image::Rgba([255, 0, 0, 255])
        } else if y < 20 {
            image::Rgba([0, 255, 0, 255])
        } else {
            image::Rgba([0, 0, 255, 255])
        };
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(px).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let pic = s.create_from_images(&[("p.png".into(), png.into_inner())]).unwrap();
    let id = s.open("p.pdf", None, pic, None).unwrap();
    let full = s.get(id).unwrap().page_images(0)[0].rect;
    let (w, h) = (full[2] - full[0], full[3] - full[1]);
    // Keep the right half, upper part.
    let keep = [full[0] + w / 2.0, full[1] + h / 2.0, full[2], full[3]];
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Crop(keep) }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.can_undo(), Some("Crop image"));
    let im = &d.page_images(0)[0];
    assert_eq!(im.rect, full, "the placement is not scaled");
    let v = im.visible_rect.expect("clipped");
    assert!(v.iter().zip(keep.iter()).all(|(a, b)| (a - b).abs() < 0.01), "{v:?} vs {keep:?}");
    // What shows: the kept quarter is green, the cropped-away quarters are paper.
    let (pw, ph, rgba) = {
        let mut ex = crate::export::Exporter::new(d);
        let png = ex.png(0, 72.0).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        (img.width(), img.height(), img)
    };
    let at = |fx: f64, fy: f64| rgba.get_pixel((pw as f64 * fx) as u32, (ph as f64 * fy) as u32).0;
    let page_h = d.info.pages[0].height as f64;
    let page_w = d.info.pages[0].width as f64;
    // Fractions of the page from the top-left: the kept box is the top-right quarter of the image.
    let fx = |x: f64| x / page_w;
    let fy = |y: f64| 1.0 - y / page_h;
    assert_eq!(at(fx(full[0] + 0.75 * w), fy(full[1] + 0.75 * h))[1], 255, "kept green");
    assert_eq!(at(fx(full[0] + 0.25 * w), fy(full[1] + 0.25 * h)), [255, 255, 255, 255], "cropped-away red is gone");
    // A move takes the crop along (down and left, so the kept part stays on the page).
    let to = [full[0] - 10.0, full[1] - 10.0, full[2] - 10.0, full[3] - 10.0];
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move(to) }).unwrap();
    let im = &s.get(id).unwrap().page_images(0)[0];
    let v = im.visible_rect.expect("still clipped");
    let moved_keep = [keep[0] - 10.0, keep[1] - 10.0, keep[2] - 10.0, keep[3] - 10.0];
    assert!(v.iter().zip(moved_keep.iter()).all(|(a, b)| (a - b).abs() < 0.01), "{v:?} vs {moved_keep:?}");
    // Cropping again replaces the earlier crop, so the picture can grow back (Remove crop).
    let full_now = s.get(id).unwrap().page_images(0)[0].rect;
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Crop(full_now) }).unwrap();
    let im = &s.get(id).unwrap().page_images(0)[0];
    let v = im.visible_rect.expect("visible");
    let page = [0.0, 0.0, page_w, page_h];
    let shown = [full_now[0].max(page[0]), full_now[1].max(page[1]), full_now[2].min(page[2]), full_now[3].min(page[3])];
    assert!(v.iter().zip(shown.iter()).all(|(a, b)| (a - b).abs() < 0.01), "{v:?} vs {shown:?}");
    // No area, or a box off the image, is refused.
    assert!(s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Crop([10.0, 10.0, 10.0, 50.0]) }).is_err());
}

/// Convert colours re-encodes pictures too (RGB → gray, the JPEG staying JPEG) and is one undo
/// step; a document with nothing to convert refuses rather than leaving an empty step.
#[test]
fn converting_colours_recolours_pictures() {
    let mut s = Session::new();
    let mut px = image::RgbImage::new(8, 8);
    for p in px.pixels_mut() {
        *p = image::Rgb([200, 40, 40]);
    }
    let mut jpg = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(px).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
    let pic = s.create_from_images(&[("p.jpg".into(), jpg.into_inner())]).unwrap();
    let id = s.open("p.pdf", None, pic, None).unwrap();
    // The picture's colour space and filter, read from the document's current bytes.
    let picture = |s: &Session| -> (String, String) {
        let doc = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
        doc.scan_objects()
            .find_map(|(_, o)| match &*o {
                craft_pdf::cos::Object::Stream(st) if st.dict.name(b"Subtype") == Some(b"Image") => Some((
                    String::from_utf8_lossy(st.dict.name(b"ColorSpace").unwrap_or_default()).into_owned(),
                    String::from_utf8_lossy(st.dict.name(b"Filter").unwrap_or_default()).into_owned(),
                )),
                _ => None,
            })
            .expect("the picture")
    };
    assert_eq!(picture(&s).0, "DeviceRGB");
    s.apply(id, Edit::ConvertColours { pages: vec![0], settings: ConvertColours::default() }).unwrap();
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Convert colours"));
    assert_eq!(picture(&s), ("DeviceGray".to_string(), "DCTDecode".to_string()));
    assert!(matches!(s.apply(id, Edit::ConvertColours { pages: vec![0], settings: ConvertColours::default() }), Err(EditError::Edit(_))));
    s.undo(id).unwrap();
    assert_eq!(picture(&s).0, "DeviceRGB");
}

/// Opening a paragraph and applying its edit read the page's text blocks; after an edit they are
/// still read once per document state, and undo and redo never get another state's blocks.
#[test]
fn text_blocks_stay_cached_after_an_edit_and_follow_undo_and_redo() {
    let (mut session, id) = session_with(1);
    let blocks = |s: &Session| s.get(id).unwrap().editor.as_ref().unwrap().text_blocks(0).unwrap();
    let before = blocks(&session);
    assert_eq!(before[0].editor_text, "Page 1");
    let edit = Edit::EditTextBlock { page: 0, block: 0, text: "Edited".into(), style: ::edit::BlockStyle::default() };
    session.apply(id, edit).unwrap();
    let edited = blocks(&session);
    assert_eq!(edited[0].editor_text, "Edited");
    assert!(Arc::ptr_eq(&edited, &blocks(&session)), "the edited page is grouped once");
    session.undo(id).unwrap();
    assert_eq!(blocks(&session)[0].editor_text, "Page 1");
    session.redo(id).unwrap();
    let redone = blocks(&session);
    assert_eq!(redone[0].editor_text, "Edited");
    assert!(Arc::ptr_eq(&redone, &blocks(&session)));
}

/// #4199, #3797: the spaces typed into a paragraph are all there after saving and reopening.
#[test]
fn edited_text_keeps_every_space_typed_through_save_and_reopen() {
    let (mut s, id) = session_with(1);
    let typed = "  A   b  c";
    s.apply(id, Edit::EditTextBlock { page: 0, block: 0, text: typed.into(), style: ::edit::BlockStyle::default() }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let reopened = s.open("saved.pdf", None, saved, None).unwrap();
    let blocks = s.get(reopened).unwrap().editor.as_ref().unwrap().text_blocks(0).unwrap();
    assert_eq!(blocks[0].editor_text, typed);
}

/// A table of contents' entries with dotted leaders export to an office document as paragraphs, in
/// reading order, not as a table.
#[test]
fn exporting_office_keeps_dotted_leader_entries_as_paragraphs() {
    let mut content = String::new();
    for (title, page, y) in [("Art.1. Scope", "3", 200), ("Art.2. Eligibility", "7", 180), ("Art.3. Application", "12", 160)] {
        content.push_str(&format!(
            "BT /F1 12 Tf 72 {y} Td ({title}) Tj ET \
             BT /F1 12 Tf 250 {y} Td (....................) Tj ET \
             BT /F1 12 Tf 500 {y} Td ({page}) Tj ET\n"
        ));
    }
    let pdf = one_line_page("/Font << /F1 4 0 R >>", &content);
    let mut session = Session::new();
    let id = session.open("contents.pdf", None, Arc::new(pdf), None).unwrap();
    let doc = session.get(id).unwrap();
    let html = String::from_utf8(doc.export_office(compare::OfficeFormat::Html).unwrap()).unwrap();
    assert!(!html.contains("<table>"), "contents entries are paragraphs: {html}");
    let entries = ["Art.1. Scope .................... 3", "Art.2. Eligibility .................... 7", "Art.3. Application .................... 12"];
    let positions: Vec<_> = entries.iter().map(|entry| html.find(&format!("<p>{entry}</p>")).expect("one paragraph per entry")).collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "reading order: {html}");
}

/// The allowance is the export's, not each picture's: a page of many small pictures stops where it
/// runs out, the rest are left out and counted, and the page is listed, which is what the export's
/// warning goes by. A few large pictures are well within it, and all come through.
#[test]
fn a_page_of_many_pictures_stops_at_the_exports_allowance() {
    let export = |pdf: Vec<u8>, work: &mut craft_pdf::cos::ImageBudget| {
        let mut s = Session::new();
        let id = s.open("pictures.pdf", None, Arc::new(pdf), None).unwrap();
        s.get(id).unwrap().export_pages_within(true, 1 << 30, work)
    };
    let mut one = craft_pdf::cos::ImageBudget::with_work(u64::MAX);
    export(page_of_pictures(1, 2), &mut one);
    let cost = u64::MAX - one.work_left();
    assert!(cost > 0);

    let mut work = craft_pdf::cos::ImageBudget::with_work(100 * cost);
    let (pages, truncated) = export(page_of_pictures(10_000, 2), &mut work);
    assert_eq!(pages[0].images.len(), 100);
    assert_eq!(truncated, vec![0]);
    assert_eq!(work.refused(), 9_900);

    let mut s = Session::new();
    let id = s.open("large.pdf", None, Arc::new(page_of_pictures(3, 1_000)), None).unwrap();
    let (pages, truncated) = s.get(id).unwrap().export_pages_checked(true, 1 << 30);
    assert_eq!(pages[0].images.len(), 3);
    assert_eq!(truncated, Vec::<usize>::new());
}

/// A page whose forms go past the reading limit and whose picture goes past the image budget is
/// listed once among the truncated pages.
#[test]
fn a_page_truncated_for_forms_and_pictures_is_listed_once() {
    let depth = compare::MAX_FORM_DEPTH + 1;
    let mut objs: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>".into(),
        String::new(),
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 4 >>\nstream\n\0\x20\x40\x7f\nendstream".into(),
        "<< /Length 34 >>\nstream\nq 10 0 0 10 0 0 cm /Im Do Q /D1 Do\nendstream".into(),
    ];
    // Forms D1..D{depth}, objects 6 onwards, each drawing the next.
    let xobjects: String = (1..=depth).map(|i| format!("/D{i} {} 0 R ", 5 + i)).collect();
    let resources = format!("<< /XObject << /Im 4 0 R {xobjects}>> >>");
    for i in 1..=depth {
        let body = if i == depth { "q Q".to_string() } else { format!("/D{} Do", i + 1) };
        objs.push(format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources {resources} /Length {} >>\nstream\n{body}\nendstream",
            body.len()
        ));
    }
    objs[2] = format!("<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources {resources} >>");
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        bytes.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    let mut s = Session::new();
    let id = s.open("both.pdf", None, Arc::new(bytes), None).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.export_pages_checked(false, 0).1, [0], "the forms alone truncate the page");
    let (exported, _) = doc.export_pages_checked(true, 1 << 20);
    assert_eq!(exported[0].images.len(), 1, "the picture exports within a sufficient budget");
    let (pages, truncated) = doc.export_pages_checked(true, 0);
    assert!(pages[0].images.is_empty(), "the picture is past the budget");
    assert_eq!(truncated, [0]);
}

/// Moving an added image, then rotating it, must keep the moved position.
#[test]
fn added_image_move_then_rotate_keeps_position() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([20.0, 20.0, 60.0, 60.0]), name: "p.png".into(), bytes: Arc::new(png) }).unwrap();
    let rect = |s: &Session| s.get(id).unwrap().page_images(0)[0].rect;
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([120.0, 120.0, 160.0, 160.0]) }).unwrap();
    let moved = rect(&s);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Rotate(1) }).unwrap();
    let rotated = rect(&s);
    let c = |r: [f64; 4]| ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    let (a, b) = (c(moved), c(rotated));
    assert!((a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0, "rotate moved the centre from {a:?} to {b:?}");
}

/// Moving an added image, then rotating by degrees, must keep the moved position.
#[test]
fn added_image_move_then_rotate_by_keeps_position() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([20.0, 20.0, 60.0, 60.0]), name: "p.png".into(), bytes: Arc::new(png) }).unwrap();
    let rect = |s: &Session| s.get(id).unwrap().page_images(0)[0].rect;
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([120.0, 120.0, 160.0, 160.0]) }).unwrap();
    let moved = rect(&s);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::RotateBy(90.0) }).unwrap();
    let rotated = rect(&s);
    let c = |r: [f64; 4]| ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    let (a, b) = (c(moved), c(rotated));
    assert!((a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0, "rotate_by moved the centre from {a:?} to {b:?}");
}

/// Arranging an added image moves it into the document stream and converts it to an ordinary
/// page image (dropping the PCAdded marker), so no empty shell remains in list_added.
#[test]
fn added_image_arrange_converts_to_ordinary_image() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([20.0, 20.0, 60.0, 60.0]), name: "p1.png".into(), bytes: Arc::new(png.clone()) }).unwrap();
    s.apply(id, Edit::AddImage { page: 0, rect: Some([100.0, 100.0, 200.0, 200.0]), name: "p2.png".into(), bytes: Arc::new(png) }).unwrap();
    assert_eq!(s.get(id).unwrap().page_images(0).len(), 2);
    assert_eq!(s.get(id).unwrap().added().len(), 2);
    s.apply(id, Edit::EditPageImage { page: 0, index: 1, change: ImageEdit::Arrange(ArrangeOrder::SendToBack) }).unwrap();
    assert_eq!(s.get(id).unwrap().page_images(0).len(), 2);
    assert_eq!(s.get(id).unwrap().added().len(), 1, "arranged image is converted and no longer an added-item shell");
}

#[test]
fn added_image_crop_then_move_keeps_crop() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([20.0, 20.0, 100.0, 100.0]), name: "p.png".into(), bytes: Arc::new(png) }).unwrap();
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Crop([30.0, 30.0, 70.0, 70.0]) }).unwrap();
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([50.0, 50.0, 130.0, 130.0]) }).unwrap();
    let img = s.get(id).unwrap().page_images(0)[0].clone();
    assert_eq!(img.visible_rect, Some([60.0, 60.0, 100.0, 100.0]));
}

#[test]
fn replace_on_added_image_replaces_xobject_and_undo_restores() {
    let make_png = |rgb: [u8; 3]| {
        let data = [rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2]].to_vec();
        let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, data).unwrap();
        Arc::new(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap())
    };
    let png1 = make_png([255, 0, 0]);
    let png2 = make_png([0, 0, 255]);

    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([20.0, 20.0, 60.0, 60.0]), name: "img1.png".into(), bytes: png1 }).unwrap();

    let old_obj = s.get(id).unwrap().page_images(0)[0].object.expect("initial image object ref");

    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Replace { name: "img2.png".into(), bytes: png2 } }).unwrap();

    let new_obj = s.get(id).unwrap().page_images(0)[0].object.expect("new image object ref");
    assert_ne!(new_obj, old_obj, "after Replace the page references the new XObject");

    s.undo(id).unwrap();

    let restored_obj = s.get(id).unwrap().page_images(0)[0].object.expect("restored image object ref");
    assert_eq!(restored_obj, old_obj, "undo restores the old XObject");

    // Also test replacement on an image with active crop (promoted path)
    let png3 = make_png([0, 255, 0]);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Crop([25.0, 25.0, 55.0, 55.0]) }).unwrap();
    let crop_obj = s.get(id).unwrap().page_images(0)[0].object.expect("crop image object ref");
    assert_eq!(crop_obj, old_obj);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Replace { name: "img3.png".into(), bytes: png3 } }).unwrap();
    let promoted_new_obj = s.get(id).unwrap().page_images(0)[0].object.expect("promoted replace object ref");
    assert_ne!(promoted_new_obj, crop_obj);
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().page_images(0)[0].object.expect("undo promoted replace"), crop_obj);
}

/// ISO 32000-2 Tables 166 and 183, drawn on the page: a square without an appearance whose
/// `/Border [0 0 3 [6 3]]` names its width before a dash array is stroked 3 pt wide and dashed
/// (it was 1 pt and solid), and a caret with `/Sy /P` shows a ¶ to its right.
#[test]
fn legacy_border_dashes_and_the_caret_paragraph_symbol_are_drawn() {
    let original = Arc::new(pdf_with_annots(&[
        b"<< /Type /Annot /Subtype /Square /Rect [20 180 120 280] /Border [0 0 3 [6 3]] /C [1 0 0] >>",
        b"<< /Type /Annot /Subtype /Caret /Rect [20 20 80 80] /Sy /P /C [0 0 1] >>",
    ]));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("noap.pdf", None, original, None).expect("opens");
    let p = shown(&s, id, 0);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    // y down: the bottom edge's stroke is centred 1.5 pt inside /Rect, on row 118.
    let row: Vec<Vec<u8>> = (24..116).map(|x| px(x, 118)).collect();
    let red = row.iter().filter(|c| c[0] > 200 && c[1] < 80).count();
    let white = row.iter().filter(|c| c[1] > 200).count();
    assert!(red > 40 && white > 15, "3 pt and dashed: {red} red, {white} white");
    // The ¶ sits in the right part of the caret's /Rect, where the caret no longer reaches.
    let blue = (250..270).flat_map(|y| (68..80).map(move |x| (x, y))).filter(|&(x, y)| {
        let c = px(x, y);
        c[2] > 150 && c[0] < 100
    });
    assert!(blue.count() > 20, "the pilcrow is drawn beside the caret");
}

/// #3069 review: a picture that shows nowhere (a soft mask below the opacity threshold
/// everywhere: a faint watermark, a transparent placeholder) keeps its whole box, so it can still
/// be picked to move or delete.
#[test]
fn a_picture_that_shows_nowhere_is_picked_by_its_whole_box() {
    let objects = vec![
        ("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R".to_string(), vec![0x80; 48]),
        ("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8".to_string(), vec![8; 16]),
    ];
    let mut s = Session::new();
    let id = s.open("faint.pdf", None, Arc::new(images_pdf("/Faint 5 0 R", b"q 100 0 0 100 20 20 cm /Faint Do Q", &objects)), None).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.page_image_at(0, [70.0, 70.0]), Some(0));
    assert!(d.image_shows_at(&d.page_images(0)[0], [30.0, 110.0]));
}

/// Pictures are picked where they show. Overlapping pictures with transparent margins (a PNG
/// signature over a table, cut-out photos side by side) give a click through the margin to the
/// picture below; stencil images and colour-keyed pictures likewise. Pictures that can't be
/// read, or show everywhere, keep their whole box.
#[test]
fn pictures_are_picked_where_they_show() {
    let rgb = |n: usize| ("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8".to_string(), vec![0x80; n]);
    let with = |(d, data): (String, Vec<u8>), extra: &str| (format!("{d} {extra}"), data);
    let gray = |rows: [[u8; 4]; 4]| {
        ("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8".to_string(), rows.concat())
    };
    let (a, o) = (255, 0);
    let objects = vec![
        rgb(48),                                                                                                // 5: Low, opaque
        with(rgb(48), "/SMask 7 0 R"),                                                                          // 6: Top
        gray([[o, o, a, a], [o, o, a, a], [o, o, o, o], [o, o, o, o]]),                                         // 7: its top-right quarter shows
        ("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ImageMask true".into(), vec![0x40]),               // 8
        ("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ImageMask true /Decode [1 0]".into(), vec![0x40]), // 9
        (
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [250 255 0 5 0 5]".into(),
            vec![255, 0, 0, 0, 0, 255],
        ), // 10: red keyed out
        (
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /JPXDecode /SMask 7 0 R".into(),
            b"not a JPEG 2000 codestream".to_vec(),
        ), // 11: can't be read
        with(rgb(48), "/SMask 13 0 R"),                                                                         // 12
        gray([[a; 4]; 4]),                                                                                      // 13: shows everywhere
    ];
    let content = b"q 100 0 0 100 20 20 cm /Low Do Q q 100 0 0 100 60 60 cm /Top Do Q \
        q 40 0 0 40 200 20 cm /St Do Q q 40 0 0 40 250 20 cm /StI Do Q q 40 0 0 40 200 100 cm /Key Do Q \
        q 40 0 0 40 200 200 cm /Jpx Do Q q 40 0 0 40 250 200 cm /Full Do Q q -40 0 0 40 140 200 cm /Top Do Q q 0 40 -40 0 300 250 cm /Top Do Q";
    let xobjects = "/Low 5 0 R /Top 6 0 R /St 8 0 R /StI 9 0 R /Key 10 0 R /Jpx 11 0 R /Full 12 0 R";
    let mut s = Session::new();
    let id = s.open("alpha.pdf", None, Arc::new(images_pdf(xobjects, content, &objects)), None).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.page_images(0).len(), 9, "{:?}", d.page_images(0));
    let cases: [([f64; 2], Option<usize>); 14] = [
        // Top's transparent lower-left, over Low: Low is picked.
        ([70.0, 70.0], Some(0)),
        ([100.0, 100.0], Some(0)),
        // Top's showing quarter, over Low and beyond it.
        ([115.0, 145.0], Some(1)),
        ([150.0, 150.0], Some(1)),
        // Top's transparent lower-right, over nothing.
        ([150.0, 70.0], None),
        // A stencil paints its 0 samples; with /Decode [1 0], its 1 samples.
        ([210.0, 40.0], Some(2)),
        ([230.0, 40.0], None),
        ([260.0, 40.0], None),
        ([280.0, 40.0], Some(3)),
        // The colour-keyed red half doesn't show.
        ([210.0, 120.0], None),
        ([230.0, 120.0], Some(4)),
        // Unreadable, and showing everywhere: the whole box.
        ([205.0, 205.0], Some(5)),
        ([255.0, 205.0], Some(6)),
        // Top mirrored: its showing quarter is on the left.
        ([105.0, 235.0], Some(7)),
    ];
    for (at, want) in cases {
        assert_eq!(d.page_image_at(0, at), want, "at {at:?}");
    }
    assert_eq!(d.page_image_at(0, [135.0, 235.0]), None, "the mirrored placement's transparent right");
    // Top turned a quarter: its showing quarter is at the top left.
    assert_eq!(d.page_image_at(0, [265.0, 285.0]), Some(8));
    assert_eq!(d.page_image_at(0, [295.0, 285.0]), None);
    assert_eq!(d.page_image_at(0, [265.0, 255.0]), None);
    let images = d.page_images(0);
    assert!(!d.image_shows_at(&images[1], [70.0, 70.0]));
    assert!(d.image_shows_at(&images[1], [150.0, 150.0]));

    // An edit changing only Top's soft mask is seen at once: it now shows everywhere.
    let doc = s.doc_mut(id).unwrap();
    let editor = doc.editor.as_mut().unwrap();
    let full = editor.cos.get(craft_pdf::cos::ObjRef::new(13, 0));
    editor.cos.set(craft_pdf::cos::ObjRef::new(7, 0), (*full).clone());
    doc.generation += 1;
    let d = s.get(id).unwrap();
    assert_eq!(d.page_image_at(0, [70.0, 70.0]), Some(1));
    assert_eq!(d.page_image_at(0, [150.0, 70.0]), Some(1));
}

/// A picture larger than the opacity grid is picked where it shows, its pixels scaled onto the
/// grid: a 300 × 300 picture showing only its top-left 150 × 150.
#[test]
fn large_pictures_are_picked_where_they_show() {
    let mask: Vec<u8> = (0..300).flat_map(|y| (0..300).map(move |x| if x < 150 && y < 150 { 255 } else { 0 })).collect();
    let objects = vec![
        (
            "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 6 0 R".to_string(),
            vec![0x80; 90_000],
        ),
        ("/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceGray /BitsPerComponent 8".to_string(), mask),
    ];
    let mut s = Session::new();
    let id = s.open("large.pdf", None, Arc::new(images_pdf("/Big 5 0 R", b"q 100 0 0 100 0 0 cm /Big Do Q", &objects)), None).unwrap();
    let d = s.get(id).unwrap();
    // Just inside and just outside the showing quarter, along each axis.
    assert_eq!(d.page_image_at(0, [45.0, 55.5]), Some(0));
    assert_eq!(d.page_image_at(0, [45.0, 44.0]), None);
    assert_eq!(d.page_image_at(0, [49.0, 80.0]), Some(0));
    assert_eq!(d.page_image_at(0, [56.0, 80.0]), None);
}

/// #3069 review: a soft mask larger than the opacity grid's decoding limit keeps the picture's
/// whole box, however small the picture: the mask would be decoded in full before being scaled
/// to the picture's size.
#[test]
fn a_picture_whose_soft_mask_is_too_large_keeps_its_whole_box() {
    // 8000 × 8001 pixels, just past 64 million; its left quarter shows, so once scaled to the
    // picture's two pixels the left one shows and the right one doesn't.
    let (w, h) = (8000usize, 8001usize);
    let row: Vec<u8> = (0..w).map(|x| if x < w / 4 { 255 } else { 0 }).collect();
    let mask = flated(&row.repeat(h));
    let objects = vec![
        ("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 6 0 R".to_string(), vec![0x80; 2]),
        (format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"), mask),
    ];
    let mut s = Session::new();
    let id = s.open("mask.pdf", None, Arc::new(images_pdf("/Small 5 0 R", b"q 100 0 0 100 0 0 cm /Small Do Q", &objects)), None).unwrap();
    let d = s.get(id).unwrap();
    assert!(d.image_shows_at(&d.page_images(0)[0], [75.0, 50.0]), "the whole box, without decoding the mask");
}

/// #3069 review: a picture or soft mask whose stream inflates far past what its declared size
/// needs keeps the picture's whole box, rather than being decoded in full on the first hover.
#[test]
fn picture_streams_that_inflate_past_their_size_keep_the_whole_box() {
    let flate = "/Filter /FlateDecode";
    let image = |extra: &str, data: Vec<u8>| {
        (format!("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 {extra}"), data)
    };
    let huge = || flated(&[255u8, 0].repeat(4 << 20));
    let objects = vec![
        image(&format!("{flate} /SMask 7 0 R"), huge()),          // 5: its samples inflate to 8 MiB
        image("/SMask 9 0 R", vec![0x80; 2]),                     // 6: its mask inflates to 8 MiB
        image("", vec![255, 0]),                                  // 7: the left half shows
        image(&format!("{flate} /SMask 7 0 R"), flated(&[9, 9])), // 8: as declared
        image(flate, huge()),                                     // 9: 6's mask
    ];
    let content = b"q 100 0 0 100 0 0 cm /A Do Q q 100 0 0 100 0 100 cm /B Do Q q 100 0 0 100 0 200 cm /C Do Q";
    let mut s = Session::new();
    let id = s.open("inflate.pdf", None, Arc::new(images_pdf("/A 5 0 R /B 6 0 R /C 8 0 R", content, &objects)), None).unwrap();
    let d = s.get(id).unwrap();
    let images = d.page_images(0);
    assert_eq!(images.len(), 3);
    assert!(d.image_shows_at(&images[0], [75.0, 50.0]), "the picture's samples are too large: its whole box");
    assert!(d.image_shows_at(&images[1], [75.0, 150.0]), "its soft mask's samples are too large: its whole box");
    assert!(!d.image_shows_at(&images[2], [75.0, 250.0]), "Flate data as large as declared is read");
    assert!(d.image_shows_at(&images[2], [25.0, 250.0]));
}

#[test]
fn saving_after_deleting_pages_rewrites_the_file_without_them() {
    let (mut s, id) = session_with(6);
    let original = s.save_bytes(id).unwrap();
    s.apply(id, Edit::DeletePages { pages: vec![1, 2, 3, 4] }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert!(saved.len() < original.len(), "the file shrank: {} -> {}", original.len(), saved.len());
    assert!(!saved.starts_with(original.as_slice()), "a full rewrite, not an update appended to the old file");
    assert!(!contains(&saved, b"Page 3"), "a deleted page's text is not left in an earlier revision");
    let mut again = Session::new();
    let id2 = again.open("saved.pdf", None, saved, None).unwrap();
    assert_eq!(page_texts(&again, id2), ["Page 1", "Page 6"]);
}

#[test]
fn saving_after_a_batch_that_deletes_pages_rewrites_the_file() {
    let (mut s, id) = session_with(6);
    let original = s.save_bytes(id).unwrap();
    let batch = Edit::Batch {
        label: "Delete and rotate".into(),
        edits: vec![
            Edit::Batch { label: "Delete pages".into(), edits: vec![Edit::DeletePages { pages: vec![1, 2, 3, 4] }] },
            Edit::RotatePages { pages: vec![0], degrees: 90 },
        ],
    };
    s.apply(id, batch).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert!(!saved.starts_with(original.as_slice()), "a full rewrite, not an update appended to the old file");
    assert!(!contains(&saved, b"Page 3"), "a deleted page's text is not left in an earlier revision");
}

#[test]
fn original_image_edit_does_not_match_an_added_sibling_of_the_same_xobject() {
    let mut document = craft_pdf::cos::Document::open(Arc::new(jpeg_cover_pdf(650))).unwrap();
    let original = ::edit::page_images(&document, 0).unwrap()[0].clone();
    let added = AddedImage::new([20.0, 30.0, 80.0, 90.0], original.object.unwrap());
    ::edit::add_content(&mut document, 0, &AddedContent::Image(added.clone())).unwrap();
    let bytes = craft_pdf::cos::write_full(&document, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let mut session = Session::new();
    let id = session.open("shared-image.pdf", None, Arc::new(bytes), None).unwrap();
    let before_added = session.get(id).unwrap().added()[0].content.clone();
    session.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([40.0, 50.0, 140.0, 150.0]) }).unwrap();
    let doc = session.get(id).unwrap();
    assert_eq!(doc.added()[0].content, before_added, "matching an original Do must not select the added sibling's metadata");
    assert_eq!(doc.page_images(0)[0].rect, [40.0, 50.0, 140.0, 150.0]);
}

#[test]
fn resizing_an_added_image_back_inside_the_page_keeps_its_identity() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([-30.0, -20.0, 70.0, 80.0]), name: "edge.png".into(), bytes: Arc::new(png) }).unwrap();
    let original = s.get(id).unwrap().added()[0].obj;
    let target = [10.0, 10.0, 60.0, 60.0];
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move(target) }).unwrap();
    let added = s.get(id).unwrap().added();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].obj, original);
    assert_eq!(added[0].content.rect(), target);
}

#[test]
fn a_budget_refusal_discards_pdf_edits_and_callback_globals() {
    let (mut s, id) = reset_order_session("");
    for (event, script) in [("keystroke", "var fromRejectedEdit = 99;"), ("validate", "for (var i = 0; i < 65; i++) resetForm();")] {
        s.apply(id, Edit::SetFieldScript { name: "qty".into(), event: event.into(), script: Some(script.into()) }).unwrap();
    }
    s.set_javascript(true);
    let before = s.save_bytes(id).unwrap();
    let edit = Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("10".into()) };
    assert!(matches!(s.apply(id, edit), Err(EditError::Invalid(_))));
    assert_eq!(s.save_bytes(id).unwrap(), before);
    assert_eq!(s.run_javascript(id, "typeof fromRejectedEdit;", None).unwrap().result.as_deref(), Some("undefined"));
}

/// Reset comparison includes unnamed built-in dependents and never runs custom calculations in the preview.
#[test]
fn reset_baseline_includes_builtin_dependents_without_custom_preview_runs() {
    use form_scripts::{CalcOp, Calculate};
    for combo in [false, true] {
        let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
        for f in ::forms::fields(&cos) {
            match f.name.as_str() {
                "price" => cos
                    .update_dict(f.obj, |d| {
                        d.set(b"V".to_vec(), craft_pdf::cos::PdfString::text("99"));
                        d.set(b"DV".to_vec(), craft_pdf::cos::PdfString::text("7"));
                    })
                    .unwrap(),
                "qty" => cos.update_dict(f.obj, |d| d.set(b"V".to_vec(), craft_pdf::cos::PdfString::text("2"))).unwrap(),
                "total" if combo => cos
                    .update_dict(f.obj, |d| {
                        d.set(b"FT".to_vec(), craft_pdf::cos::Object::Name(b"Ch".to_vec()));
                        d.set(b"Ff".to_vec(), craft_pdf::cos::Object::Int((1 << 17) | (1 << 18)));
                        d.set(
                            b"Opt".to_vec(),
                            craft_pdf::cos::Object::Array(vec![
                                craft_pdf::cos::PdfString::text("14").into(),
                                craft_pdf::cos::PdfString::text("198").into(),
                            ]),
                        );
                    })
                    .unwrap(),
                _ => (),
            }
        }
        let mut s = Session::new();
        s.set_javascript(false);
        let id = s.open("reset-dependent.pdf", None, Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap()), None).unwrap();
        s.apply(id, Edit::SetDocumentScript { name: "counter".into(), script: Some("var calculationCalls=0;".into()) }).unwrap();
        s.apply(id, Edit::SetFieldScript { name: "qty".into(), event: "calculate".into(), script: Some("calculationCalls++;event.value=2;".into()) })
            .unwrap();
        s.apply(
            id,
            Edit::SetFieldProps {
                name: "total".into(),
                props: Box::new(FieldProps {
                    calculate: Some(Calculate::Simple { op: CalcOp::Product, fields: vec!["price".into(), "qty".into()] }),
                    ..Default::default()
                }),
            },
        )
        .unwrap();
        let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
        assert_eq!(value(&s, "total"), ["198"]);
        s.set_javascript(true);
        let out = s.run_javascript(id, "resetForm(['price']);getField('total').value=198;", None).unwrap();
        assert_eq!(out.error, None);
        // The explicit dependent-field delta must be emitted even though it restores its original value.
        // Its normal writeback recalculation runs the custom callback exactly once; preview/reset run none.
        assert_eq!(s.run_javascript(id, "calculationCalls", None).unwrap().result.as_deref(), Some("1"));
        assert_eq!(value(&s, "price"), ["7"]);
        assert_eq!(value(&s, "total"), ["14"], "existing automatic calculation after a value write is preserved");
    }
}

/// The frame thread never waits for Office automation: Insert, Combine and Create Multiple refuse an
/// Office document and point to File ▸ Open, while images and text still convert there.
#[test]
fn inline_conversions_refuse_office_documents_without_running_a_converter() {
    let s = Session::new();
    let docx = Arc::new(b"PK\x03\x04\x14\x00".to_vec());
    for err in
        [s.convert_to_pdf_inline("Report.docx", &docx).map(|_| ()).unwrap_err(), s.as_pdf_inline("Report.docx", &docx).map(|_| ()).unwrap_err()]
    {
        assert_eq!(
            err,
            EditError::Source(
                "Report.docx: Word, Excel and PowerPoint files can't be added here yet; open it with File ▸ Open, which converts it to a PDF".into()
            )
        );
    }
    assert_eq!(s.convert_to_pdf_inline("notes.txt", &Arc::new(b"hello".to_vec())).unwrap().0, SourceKind::Text);
    assert!(s.as_pdf_inline("scan.jpg", &Arc::new(jpeg_bytes())).unwrap().starts_with(b"%PDF-"));
}
