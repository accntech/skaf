use super::*;

/// #1297: a 3D model on a page keeps the whole box as its rectangle and draws a PDF poster as a
/// form XObject fitted inside it, keeping its shape and centred.
#[test]
fn a_3d_model_gets_a_fitted_vector_poster_and_a_file_that_is_not_one_is_refused() {
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    let blank = session.create_blank(595.0, 842.0, 1).unwrap();
    let id = session.open_new("model.pdf", blank).unwrap();
    let mut prc = b"PRC".to_vec();
    prc.extend_from_slice(&[1; 64]);
    let add = |model: Vec<u8>| Edit::AddModel3d {
        page: 0,
        rect: [56.0, 400.0, 539.0, 700.0],
        model: Arc::new(model),
        poster: Some(MarkFile { name: "poster.pdf".into(), bytes: Arc::new(half_red_page()), page: 0 }),
        activation: Activation3d::default(),
        name: "Bracket".into(),
    };
    assert!(session.apply(id, add(b"%PDF-1.7 not a model".to_vec())).is_err());
    session.apply(id, add(prc)).unwrap();

    let doc = craft_pdf::cos::Document::open(session.save_bytes(id).unwrap()).unwrap();
    let page = &model::pages(&doc)[0];
    let annots = doc.resolve(page.dict.get(b"Annots").unwrap());
    let [only] = annots.as_array().unwrap().as_slice() else { panic!("the refused model added nothing: {annots:?}") };
    let annot = doc.get(only.as_ref().unwrap());
    let annot = annot.as_dict().unwrap();
    assert_eq!(annot.name(b"Subtype"), Some(&b"3D"[..]));
    let rect: Vec<f64> = annot.get(b"Rect").unwrap().as_array().unwrap().iter().filter_map(craft_pdf::cos::Object::as_f64).collect();
    assert_eq!(rect, [56.0, 400.0, 539.0, 700.0], "the whole box, not the fitted picture");
    assert_eq!(doc.resolve(annot.get(b"3DA").unwrap()).as_dict().unwrap().name(b"A"), Some(&b"XA"[..]));
    let ap = doc.resolve(annot.get(b"AP").unwrap());
    let craft_pdf::cos::Object::Stream(normal) = doc.get(ap.as_dict().unwrap().reference(b"N").unwrap()).as_ref().clone() else {
        panic!("an appearance stream")
    };
    let pic = doc.resolve(normal.dict.get(b"Resources").unwrap()).as_dict().unwrap().clone();
    let pic = doc.resolve(pic.get(b"XObject").unwrap()).as_dict().unwrap().reference(b"Pic").unwrap();
    let craft_pdf::cos::Object::Stream(picture) = doc.get(pic).as_ref().clone() else { panic!("the picture is a stream") };
    assert_eq!(picture.dict.name(b"Subtype"), Some(&b"Form"[..]), "the page is kept as a form XObject");
    // The 80 × 40 page in the 483 × 300 box: 483 × 241.5 from y 429.25.
    let content = String::from_utf8(normal.decoded().unwrap().to_vec()).unwrap();
    assert!(content.contains(" 56 429.25 cm /Pic Do"), "{content}");
}

/// A file with its title and author only in XMP shows them in the document information and in
/// Document Properties ▸ Description (#2373).
#[test]
fn document_information_stated_only_in_xmp_is_shown() {
    let mut cos = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
    let xmp = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
               <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
               <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Quarterly report</rdf:li></rdf:Alt></dc:title>\
               <dc:creator><rdf:Seq><rdf:li>Ada</rdf:li></rdf:Seq></dc:creator></rdf:Description></rdf:RDF></x:xmpmeta>";
    let mut dict = craft_pdf::cos::Dict::new();
    dict.set(b"Type".to_vec(), craft_pdf::cos::Object::name("Metadata"));
    dict.set(b"Subtype".to_vec(), craft_pdf::cos::Object::name("XML"));
    let m = cos.add(craft_pdf::cos::Object::Stream(craft_pdf::cos::Stream::from_raw(dict, xmp.as_bytes().to_vec())));
    let root = cos.root().unwrap();
    cos.update_dict(root, |c| c.set(b"Metadata".to_vec(), craft_pdf::cos::Object::Ref(m))).unwrap();
    let bytes = craft_pdf::cos::write_full(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap();
    let mut s = Session::new();
    let id = s.open("xmp.pdf", None, Arc::new(bytes), None).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!((doc.info.title.as_deref(), doc.info.author.as_deref(), doc.info.subject.as_deref()), (Some("Quarterly report"), Some("Ada"), None));
    assert_eq!(doc.info_value("Title").as_deref(), Some("Quarterly report"));
    assert_eq!(doc.info_value("Author").as_deref(), Some("Ada"));

    // A full refresh (any structural edit, undo, redo) reads /Info again and must not lose them.
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!((doc.info.title.as_deref(), doc.info.author.as_deref()), (Some("Quarterly report"), Some("Ada")), "after an edit");
    s.undo(id).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!((doc.info.title.as_deref(), doc.info.author.as_deref()), (Some("Quarterly report"), Some("Ada")), "after undo");
}

#[test]
fn undo_and_redo_restore_exact_states() {
    let (mut s, id) = session_with(3);
    let original = s.get(id).unwrap().bytes.clone();
    s.apply(id, Edit::MovePages { pages: vec![2], to: 0 }).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages[0].rotation, 90);
    assert_eq!(s.undo(id).unwrap().as_str(), "Rotate page");
    assert_eq!(s.get(id).unwrap().info.pages[0].rotation, 0);
    assert_eq!(s.undo(id).unwrap().as_str(), "Move page");
    assert_eq!(s.get(id).unwrap().bytes, original, "undoing everything returns the original bytes");
    assert_eq!(s.undo(id), Err(EditError::NothingToUndo));
    assert_eq!(s.redo(id).unwrap().as_str(), "Move page");
    assert_eq!(page_texts(&s, id), ["Page 3", "Page 1", "Page 2"]);
    // A new edit clears the redo stack.
    s.apply(id, Edit::InsertBlankPage { at: 0, width: 612.0, height: 792.0 }).unwrap();
    assert_eq!(s.redo(id), Err(EditError::NothingToRedo));
    assert_eq!(s.get(id).unwrap().info.pages.len(), 4);
}

#[test]
fn undo_to_the_opened_file_is_not_dirty() {
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    let opened = Arc::new(fixture(2));
    let id = session.open("existing.pdf", None, opened.clone(), None).unwrap();
    assert!(!session.get(id).unwrap().dirty);
    assert!(session.recovery_snapshot(id).is_none());

    session.apply(id, Edit::DeletePages { pages: vec![0] }).unwrap();
    assert_eq!(session.get(id).unwrap().info.pages.len(), 1);
    session.undo(id).unwrap();
    let document = session.get(id).unwrap();
    assert!(!document.dirty, "the opened bytes are the saved version");
    assert_eq!(document.bytes, opened);
    assert_eq!(document.info.pages.len(), 2);
    assert!(session.recovery_snapshot(id).is_none(), "nothing unsaved to recover");

    session.redo(id).unwrap();
    assert!(session.get(id).unwrap().dirty);
    session.undo(id).unwrap();
    assert!(!session.get(id).unwrap().dirty);
}

#[test]
fn reset_layers_returns_to_the_files_visibility() {
    // Red (left half, on) and Green (right half, off) are a radio-button group.
    let content = "/OC /R BDC 1 0 0 rg 0 0 50 100 re f EMC /OC /G BDC 0 1 0 rg 50 0 50 100 re f EMC";
    let pdf = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R] /D << /OFF [6 0 R] /RBGroups [[5 0 R 6 0 R]] >> >> >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Properties << /R 5 0 R /G 6 0 R >> >> >>")
        .stream("", content)
        .obj("<< /Type /OCG /Name (Red) >>")
        .obj("<< /Type /OCG /Name (Green) >>")
        .build();
    // A page drawing on layer Blue, which that file has off.
    let other = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >> >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Properties << /B 5 0 R >> >> >>")
        .stream("", "/OC /B BDC 0 0 1 rg 0 0 10 10 re f EMC")
        .obj("<< /Type /OCG /Name (Blue) >>")
        .build();
    let mut s = Session::new();
    let id = s.open("layers.pdf", None, Arc::new(pdf), None).unwrap();
    let shown = |s: &Session| s.get(id).unwrap().info.layers.iter().map(|l| (l.name.clone(), l.visible)).collect::<Vec<_>>();
    let left = |s: &Session| {
        let doc = s.get(id).unwrap();
        let mut r = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
        let p = r.render(render::RenderRequest { page: 0, kind: render::RequestKind::Pixels, scale: 1.0, ..Default::default() });
        let i = (50 * p.width as usize + 25) * 4;
        p.rgba[i..i + 3].to_vec()
    };
    assert!(s.set_layer_state(id, &[(LayerOp::On, (6, 0))], true));
    let edit =
        Edit::InsertPagesFrom { name: "b.pdf".into(), bytes: Arc::new(other), pages: None, at: 1, field_conflicts: organize::FieldConflicts::Rename };
    s.apply(id, edit).unwrap();
    let blue = s.get(id).unwrap().info.layers.iter().position(|l| l.name == "Blue").unwrap();
    assert!(s.set_layer_visible(id, blue, true));
    assert_eq!(shown(&s), [("Red".into(), false), ("Green".into(), true), ("Blue".into(), true)]);
    assert_eq!(left(&s), [255, 255, 255]);
    // Every layer, the inserted one too, goes back to the file's default configuration.
    assert!(s.reset_layers(id));
    assert_eq!(shown(&s), [("Red".into(), true), ("Green".into(), false), ("Blue".into(), false)]);
    assert_eq!(left(&s), [255, 0, 0]);
    assert!(!s.reset_layers(id), "already as the file opens");
    // What the eye sees is not an edit: Undo still undoes the insert.
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Insert pages from b.pdf"));
    assert!(!s.reset_layers(DocId(999)));
}

#[test]
fn edits_to_unknown_documents_are_rejected() {
    let (mut s, _) = session_with(1);
    assert_eq!(s.apply(DocId(999), Edit::DeletePages { pages: vec![0] }), Err(EditError::NoDocument));
    assert_eq!(s.undo(DocId(999)), Err(EditError::NoDocument));
    assert!(s.save_bytes(DocId(999)).is_err());
}

#[test]
fn batch_is_one_undo_step_and_all_or_nothing() {
    let (mut s, id) = session_with(3);
    let batch = Edit::Batch {
        label: "Change properties".into(),
        edits: vec![Edit::SetInfo { key: "Title".into(), value: "T".into() }, Edit::SetInfo { key: "Author".into(), value: "A".into() }],
    };
    s.apply(id, batch).unwrap();
    assert_eq!(s.get(id).unwrap().info_value("Author").as_deref(), Some("A"));
    assert_eq!(s.undo(id).unwrap().as_str(), "Change properties");
    assert_eq!(s.get(id).unwrap().info_value("Title"), None);
    assert_eq!(s.get(id).unwrap().can_undo(), None, "one step");
    // A failing member rolls back the whole batch.
    let bad = Edit::Batch { label: "x".into(), edits: vec![Edit::RotatePages { pages: vec![0], degrees: 90 }, Edit::DeletePages { pages: vec![9] }] };
    assert!(s.apply(id, bad).is_err());
    assert_eq!(s.get(id).unwrap().info.pages[0].rotation, 0);
}

#[test]
fn create_multiple_reads_each_source_only_after_the_previous_one_is_released() {
    let mut s = Session::new();
    let mut earlier: Vec<std::sync::Weak<Vec<u8>>> = Vec::new();
    let texts = ["Alpha", "Beta", "Gamma"];
    let sources = texts.iter().map(|text| {
        // The combine has finished with every earlier source, so their bytes are gone by now.
        assert!(earlier.iter().all(|w| w.upgrade().is_none()), "a source is released before the next is read");
        let (_, pdf) = s.convert_to_pdf(&format!("{text}.txt"), &Arc::new(text.as_bytes().to_vec())).unwrap();
        earlier.push(Arc::downgrade(&pdf));
        Ok::<CombineSource, EditError>((text.to_string(), pdf, None))
    });
    let combined = s.combine_each(sources).unwrap().unwrap();
    assert!(earlier.iter().all(|w| w.upgrade().is_none()));
    let id = s.open_new("Combined.pdf", combined).unwrap();
    assert_eq!(page_texts(&s, id), ["Alpha", "Beta", "Gamma"]);
    assert_eq!(outline_titles(&s.get(id).unwrap().info.outline), ["Alpha→1", "Beta→2", "Gamma→3"]);
}

#[test]
fn create_and_reduce() {
    let mut s = Session::new();
    let blank = s.create_blank(612.0, 792.0, 2).unwrap();
    let id = s.open_new("Untitled.pdf", blank).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
    let text = s.create_from_text("notes", "hello\nworld").unwrap();
    let t = s.open_new("notes.pdf", text).unwrap();
    assert_eq!(page_texts(&s, t), ["hello\nworld"]);
    // A file with the same page imported twice shares nothing until reduced.
    let (mut s2, id2) = session_with(1);
    let src = Arc::new(fixture(1));
    s2.apply(
        id2,
        Edit::InsertPagesFrom { name: "x".into(), bytes: src.clone(), pages: None, at: 1, field_conflicts: organize::FieldConflicts::Rename },
    )
    .unwrap();
    let full = s2.save_full_bytes(id2).unwrap();
    let (reduced, ..) = s2.reduced_bytes(id2).unwrap();
    assert!(reduced.len() <= full.len(), "{} > {}", reduced.len(), full.len());
    let mut s3 = Session::new();
    let r = s3.open("r.pdf", None, reduced, None).unwrap();
    assert_eq!(page_texts(&s3, r), ["Page 1", "Page 1"]);
}

#[test]
fn reload_reads_the_new_file_into_the_same_document() {
    let (mut s, id) = session_with(2);
    let other = s.open("other.pdf", None, Arc::new(fixture(1)), None).unwrap();
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let before = s.get(id).unwrap().edit_generation();
    s.reload(id, Arc::new(fixture(3))).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!((d.id, d.name.as_str()), (id, "fixture.pdf"), "same document, same name");
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2", "Page 3"], "the new version");
    assert!(!d.dirty && d.can_undo().is_none(), "nothing unsaved, nothing to undo");
    assert!(d.edit_generation() > before, "caches keyed by the generation see a change");
    assert_eq!(s.docs().iter().map(|d| d.id).collect::<Vec<_>>(), [id, other], "no new tab, same order");
    // A file that isn't a PDF (yet) leaves the document as it was.
    assert!(s.reload(id, Arc::new(b"%PDF-1.7 half written".to_vec())).is_err());
    assert_eq!(page_texts(&s, id).len(), 3);
    assert_eq!(s.docs().len(), 2);
}

/// Deleting a group's primary removes the subordinate's `/IRT` in the same edit, as Acrobat does:
/// the subordinate lists as a comment of its own and keeps `/RT /Group`. One undo puts the group
/// back, `/IRT` included.
#[test]
fn deleting_a_group_primary_releases_its_member_in_one_undo_step() {
    let bytes = pdf_with_annots(&[
        b"<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /NM (primary) /Contents (PRIMARY_TEXT) >>",
        b"<< /Type /Annot /Subtype /Circle /Rect [60 60 90 90] /NM (member) /IRT 4 0 R /RT /Group >>",
    ]);
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("group.pdf", None, Arc::new(bytes), None).unwrap();
    let names = |s: &Session| -> Vec<(Option<String>, bool, bool)> {
        s.get(id).unwrap().info.annotations.iter().map(|a| (a.name.clone(), a.is_comment(), a.is_group_member())).collect()
    };
    // Listed by top edge: the Circle is the higher one.
    let grouped = vec![(Some("member".into()), false, true), (Some("primary".into()), true, false)];
    assert_eq!(names(&s), grouped);
    s.apply(id, Edit::DeleteAnnotation { page: 0, index: 0 }).unwrap();
    assert_eq!(names(&s), [(Some("member".into()), true, false)], "a comment of its own");
    let member = |s: &Session| {
        let cos = &s.get(id).unwrap().editor.as_ref().unwrap().cos;
        cos.get(craft_pdf::cos::ObjRef::new(5, 0)).as_dict().cloned().unwrap()
    };
    assert!(member(&s).get(b"IRT").is_none() && member(&s).name(b"RT") == Some(b"Group".as_slice()), "{:?}", member(&s));
    s.undo(id).unwrap();
    assert_eq!(names(&s), grouped, "one undo puts the group back");
    assert!(member(&s).reference(b"IRT").is_some());
}

#[test]
fn verdict_marks_carry_over_only_while_every_verdict_is_unchanged() {
    let (s, id) = trusted_named_layer_session();
    let previous = s.get(id).unwrap().signatures.to_vec();
    assert!(previous[0].verdict_shown);
    let mut same = previous.clone();
    same[0].verdict_shown = false;
    assert!(carry_verdict_marks(&previous, &mut same) && same[0].verdict_shown);
    let mut changed = previous.clone();
    (changed[0].verdict_shown, changed[0].status) = (false, SignatureStatus::Invalid);
    assert!(!carry_verdict_marks(&previous, &mut changed) && !changed[0].verdict_shown);
    let mut later = previous.clone();
    (later[0].verdict_shown, later[0].revision) = (false, previous[0].revision + 1);
    assert!(!carry_verdict_marks(&previous, &mut later) && !later[0].verdict_shown);
}

#[test]
fn releasing_the_working_file_drops_the_marks() {
    // The page shows the original's own artwork until the refresh finishes.
    let (mut s, id) = trusted_named_layer_session();
    let doc = s.docs.iter_mut().find(|d| d.id == id).unwrap();
    assert!(doc.signatures[0].verdict_shown);
    Session::release_working(doc);
    assert!(!doc.signatures[0].verdict_shown);
}

#[test]
fn caption_language_follows_the_session_captions() {
    let (mut s, id) = trusted_named_layer_session();
    let generation = s.get(id).unwrap().generation;
    let german = StatusCaptions { valid: "Signatur gültig".into(), unknown: "Gültigkeit unbekannt".into(), invalid: "Signatur ungültig".into() };
    s.set_signature_captions(german);
    let doc = s.get(id).unwrap();
    assert!(!doc.dirty && doc.generation == generation, "captions are not an edit");
    assert!(doc.signatures[0].verdict_shown);
    let exported = exported_text(&s, id);
    assert!(exported.contains("Signatur gültig"), "{exported}");
    // Documents opened later draw with them too.
    let (signer, _) = test_identity();
    let mut cos = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let later = s.open("later.pdf", None, Arc::new(sign_prepared(&mut cos, &signer, "D:20261002120000+01'00'")), None).unwrap();
    let exported = exported_text(&s, later);
    assert!(exported.contains("Signatur gültig"), "{exported}");
}

#[test]
fn comparing_two_versions_of_a_document() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let v1 = s.create_from_text("t", "The contract starts on Monday.\n\nPayment is due within thirty days.\n\nSigned by both parties.").unwrap();
    let v2 = s
        .create_from_text("t", "The contract starts on Tuesday.\n\nPayment is due within thirty days of invoice.\n\nSigned by both parties.")
        .unwrap();
    let old = s.open("v1.pdf", None, v1, None).unwrap();
    let new = s.open("v2.pdf", None, v2, None).unwrap();
    let c = s.compare(old, new).unwrap();
    let got: Vec<(compare::Kind, &str, &str)> = c.changes.iter().map(|x| (x.kind, x.old.text.as_str(), x.new.text.as_str())).collect();
    assert_eq!(got, [(compare::Kind::Replaced, "Monday.", "Tuesday."), (compare::Kind::Replaced, "days.", "days of invoice.")], "{got:?}");
    assert!(s.compare(old, old).unwrap().identical());
    // limited to pages of the new file: both changes are on the first
    assert_eq!(s.compare_pages(old, new, &[]).unwrap().changes.len(), 2);
    assert_eq!(s.compare_pages(old, new, &[0]).unwrap().changes.len(), 2);
    assert!(s.compare_pages(old, new, &[1]).unwrap().identical());

    let report = s.compare_report(old, new).unwrap();
    let rid = s.open("report.pdf", None, report, None).unwrap();
    let text = page_texts(&s, rid).join(" ");
    assert!(text.contains("2 changes: 2 replaced") && text.contains("Tuesday."), "{text}");

    // Visually, only the changed words' places differ (and the page is otherwise the same).
    let vis = s.compare_visual(old, new, 72.0).unwrap();
    assert!(!vis.is_empty() && vis.iter().all(|(p, r)| *p == 0 && r[3] > 600.0), "{vis:?}");
    assert!(s.compare_visual(old, old, 72.0).unwrap().is_empty());
    // The changed page looks less alike than a page compared with itself.
    let score = |a, b| s.compare_visual_pages(a, b, 72.0, &[]).unwrap()[0].similarity.unwrap();
    assert!(score(old, new) < score(old, old), "{} {}", score(old, new), score(old, old));

    assert_eq!(s.mark_differences(old, new).unwrap(), 2);
    let d = s.get(new).unwrap();
    assert_eq!(d.can_undo(), Some("Mark differences"));
    let marks: Vec<_> = d.info.annotations.iter().filter(|a| a.author.as_deref() == Some("Compare")).collect();
    assert_eq!(marks.len(), 2);
    assert!(marks[0].contents.as_deref().unwrap().starts_with("Replaced: \"Monday.\""));
}

#[test]
fn actions_run_their_steps_on_files() {
    let s = Session::new();
    let src = s.create_from_text("t", "Quarterly numbers").unwrap();
    let built = actions::builtin();
    let numbers = built.iter().find(|a| a.name == "Add Page Numbers").unwrap();
    let r = actions::run_on(numbers, "q.pdf", src.clone(), true, |_, _| {}).unwrap();
    let mut s2 = Session::new();
    let id = s2.open("out.pdf", None, r.bytes, None).unwrap();
    assert!(page_texts(&s2, id)[0].contains("Page 1 of 1"), "{:?}", page_texts(&s2, id));
    assert_eq!(r.log, ["Add footer"]);

    let custom = actions::Action {
        name: "Mine".into(),
        description: String::new(),
        steps: vec![
            actions::Step::from_id("set_title", "Q3").unwrap(),
            actions::Step::AddWatermark("DRAFT".into()),
            actions::Step::ReduceFileSize,
            actions::Step::FlattenComments,
        ],
        builtin: false,
    };
    let mut steps = Vec::new();
    let r = actions::run_on(&custom, "q.pdf", src, true, |i, n| steps.push((i, n))).unwrap();
    assert_eq!(steps, [(0, 4), (1, 4), (2, 4), (3, 4)]);
    assert_eq!(r.log.len(), 4, "{:?}", r.log);
    let id = s2.open("out2.pdf", None, r.bytes, None).unwrap();
    let d = s2.get(id).unwrap();
    assert_eq!(d.info.title.as_deref(), Some("Q3"));
    assert!(page_texts(&s2, id)[0].contains("DRAFT"));
    assert!(actions::run_on(&custom, "bad.pdf", Arc::new(b"nope".to_vec()), true, |_, _| {}).is_err());
}

#[test]
fn guard_turns_a_panic_into_an_error() {
    assert_eq!(guard(|| 7), Ok(7));
    assert_eq!(guard(|| -> u8 { panic!("boom") }), Err("boom".to_string()));
    let n = 3;
    assert_eq!(guard(|| -> u8 { panic!("page {n} is bad") }), Err("page 3 is bad".to_string()));
}

/// The skip lasts only until the next edit, undo or redo: a change that is undone, or followed by
/// another edit, doesn't make a later focus loss skip the field's exit.
#[test]
fn an_exit_skip_does_not_outlive_its_change() {
    use crate::js::FieldFocus::{Enter, Exit};
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    s.field_focus(id, "probe", 0, Enter).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "probe".into(), value: FieldValue::Text("x".into()) }).unwrap();
    s.undo(id).unwrap();
    let before = field_text(&s, id, "exits");
    s.field_focus(id, "probe", 0, Exit).unwrap();
    assert_eq!(field_text(&s, id, "exits"), (before.parse::<u32>().unwrap() + 1).to_string(), "after an undo, the exit runs");
    // A change, then an edit of another field: the change's skip is gone.
    s.field_focus(id, "probe", 0, Enter).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "probe".into(), value: FieldValue::Text("y".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "quiet".into(), value: FieldValue::Text("z".into()) }).unwrap();
    let before = field_text(&s, id, "exits");
    s.field_focus(id, "probe", 0, Exit).unwrap();
    assert_eq!(field_text(&s, id, "exits"), (before.parse::<u32>().unwrap() + 1).to_string(), "after another edit, the exit runs");
}

/// The time a calculation waits for the user isn't the event's: the calculations after it still
/// run, though the wait is longer than their whole budget.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn waiting_for_an_answer_does_not_spend_the_events_time() {
    use crate::js::{InteractiveEvent, Prompt};
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(r#"xfa.host.messageBox("Hello " + qty.rawValue);"#, "qty.rawValue = 5;")
        .replace(
            "<calculate><script contentType=\"application/x-javascript\">qty.rawValue * price.rawValue</script></calculate>",
            "<calculate><script contentType=\"application/x-javascript\">if (qty.rawValue == 5) xfa.host.messageBox(\"Recalculate?\", \"\", 2, 2); qty.rawValue * price.rawValue</script></calculate>",
        )
        .replace(
            r#"var t = 0; var rows = xfa.resolveNodes("table.row[*]"); for (var i = 0; i &lt; rows.length; i++) { t += (rows.item(i).amount.rawValue || 0); } t"#,
            "qty.rawValue + 100",
        );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("slow.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).expect("opens");
    let grand = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "grand").unwrap().value.clone();
    assert_eq!(grand(&s), ["102"]);
    let p = s.start_javascript_target(id, "", Some("hello"), None).unwrap();
    let InteractiveEvent::Prompt(Prompt::Alert(m), reply) = next_event(&p) else { panic!("asks") };
    assert_eq!(m.text, "Recalculate?");
    // Longer than the calculations' 3 s budget.
    std::thread::sleep(std::time::Duration::from_millis(3_500));
    reply.send(Some("4".into())).unwrap();
    let InteractiveEvent::Complete(out) = next_event(&p) else { panic!("finishes") };
    let o = s.finish_javascript(p, out).unwrap();
    assert_eq!(o.error, None, "{o:?}");
    assert_eq!(grand(&s), ["105"], "the calculation after the question ran");
}

/// Titles a browser writes for a blank page or a pop-up name no document; real titles stay.
#[test]
fn placeholder_titles_are_recognised() {
    for t in ["about:blank", "About:Blank", " about:srcdoc ", "blob:https://bank.example/3f2a", "data:text/html,x", "Untitled", "untitled"] {
        assert!(is_placeholder_title(t), "{t:?}");
    }
    for t in ["Quarterly report", "Untitled report", "About: our company", "Statement", "blank"] {
        assert!(!is_placeholder_title(t), "{t:?}");
    }
}

#[test]
fn failed_group_moves_preserve_generation_dirty_state_and_redo_history() {
    let (mut s, id) = session_with(1);
    let objects: Vec<_> = s.get(id).unwrap().editable_objects(0).unwrap().iter().map(|o| o.target).collect();
    s.apply(id, Edit::MoveObjects { page: 0, objects: objects.clone(), offset: [10.0, 0.0] }).unwrap();
    s.undo(id).unwrap();
    let before = s.save_bytes(id).unwrap();
    let generation = s.get(id).unwrap().edit_generation();
    let dirty = s.get(id).unwrap().dirty;
    let mut bad = objects;
    bad.push(ObjectTarget { kind: ObjectKind::Image, index: 999 });
    assert!(s.apply(id, Edit::MoveObjects { page: 0, objects: bad, offset: [10.0, 0.0] }).is_err());
    let doc = s.get(id).unwrap();
    assert_eq!(doc.edit_generation(), generation);
    assert_eq!(doc.dirty, dirty);
    assert!(doc.can_undo().is_none());
    assert_eq!(doc.can_redo(), Some("Move object"));
    assert_eq!(s.save_bytes(id).unwrap(), before);
    s.redo(id).unwrap();
    assert!(s.get(id).unwrap().dirty);
}

#[test]
fn detect_camera_corners_finds_the_sheet_in_user_space() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let (png, sheet) = camera_photo();
    let bytes = s.create_from_images_with_resolution(&[("photo.png".into(), png)], ImageResolution::Dpi(72.0)).unwrap();
    let id = s.open("photo.pdf", None, bytes, None).unwrap();
    let found = s.detect_camera_corners(id, 0).expect("the sheet's edges");
    // One point per pixel, y flipped: the sheet's corners in reading order.
    for (f, p) in found.iter().zip(sheet.iter()) {
        let want = [p[0], 300.0 - p[1]];
        assert!((f[0] - want[0]).hypot(f[1] - want[1]) < 4.0, "{found:?} vs {sheet:?}");
    }
    // A page with no photo on it: nothing to find.
    let id = s.open("doc.pdf", None, Arc::new(fixture(1)), None).unwrap();
    assert_eq!(s.detect_camera_corners(id, 0), None);
    assert_eq!(s.detect_camera_corners(id, 7), None);
}

/// Gap 13: every edit writes a new working file (the original plus one revision). Before the
/// next one is written, the current one is let go of by the working bytes, the display bytes and
/// the renderer: on a 1 GiB file, keeping it is a whole extra gigabyte at the peak of each edit.
#[test]
fn the_working_file_is_let_go_of_before_the_next_is_written() {
    let (mut s, id) = session_with(2);
    s.apply(id, Edit::RotatePages { pages: vec![1], degrees: 90 }).unwrap();
    let doc = s.doc_mut(id).unwrap();
    let (working, original) = (Arc::downgrade(&doc.bytes), doc.editor.as_ref().unwrap().cos.bytes().clone());
    assert!(!Arc::ptr_eq(&doc.bytes, &original), "an edited working file is a buffer of its own");
    Session::release_working(doc);
    assert!(Arc::ptr_eq(&doc.bytes, &original) && Arc::ptr_eq(&doc.display, &original));
    // The old renderer's workers let go of the file when they exit, just after.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while working.upgrade().is_some() {
        assert!(std::time::Instant::now() < deadline, "the working file is still held");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The refresh that follows brings everything back.
    Session::refresh(doc).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages[1].rotation, 90);
    let _ = shown(&s, id, 1);
}

/// Every refresh path (full, comments, content, undo, redo) lets go of the previous working file
/// and still shows the current state.
#[test]
fn edits_let_go_of_the_previous_working_file() {
    let (mut s, id) = session_with(2);
    let shape = Shape::Rectangle { rect: [20.0, 20.0, 60.0, 60.0] };
    let comment = || {
        Edit::AddAnnotation(NewAnnotation {
            page: 0,
            style: Style::default_for(&shape),
            shape: shape.clone(),
            contents: String::new(),
            author: "Test".into(),
        })
    };
    let watermark =
        || Edit::AddWatermark { pages: vec![0], settings: Watermark { text: "Draft".into(), ..Watermark::default() }, file: None, replace: false };
    s.apply(id, Edit::RotatePages { pages: vec![1], degrees: 90 }).unwrap();
    // A full refresh, a comment refresh, a content refresh, then undo and redo.
    type Step<'a> = Box<dyn Fn(&mut Session) + 'a>;
    let steps: [(&str, Step<'_>); 5] = [
        ("rotate", Box::new(|s: &mut Session| s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap())),
        ("comment", Box::new(move |s: &mut Session| s.apply(id, comment()).unwrap())),
        ("watermark", Box::new(move |s: &mut Session| s.apply(id, watermark()).unwrap())),
        ("undo", Box::new(|s: &mut Session| drop(s.undo(id).unwrap()))),
        ("redo", Box::new(|s: &mut Session| drop(s.redo(id).unwrap()))),
    ];
    for (name, step) in steps {
        let (bytes, display) = {
            let doc = s.get(id).unwrap();
            (Arc::downgrade(&doc.bytes), Arc::downgrade(&doc.display))
        };
        step(&mut s);
        // The old renderer's workers let go of the file when they exit, just after.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while bytes.upgrade().is_some() || display.upgrade().is_some() {
            assert!(std::time::Instant::now() < deadline, "{name}: the previous working file is still held");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    // What is shown is still the current state.
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.annotations.len(), 1);
    let _ = shown(&s, id, 0);
}

#[test]
fn undo_and_redo_roll_back_on_a_refresh_panic_or_error() {
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
    let (bytes_90, gen_90) = {
        let d = s.get(id).unwrap();
        (d.bytes.clone(), d.generation)
    };

    // 1. A panic during undo's refresh catches the unwind and rolls back cos, undo/redo, info, and working bytes.
    panic_on_refresh(1);
    let err = s.undo(id).unwrap_err();
    assert_eq!(err, EditError::Reopen("injected refresh panic".into()));
    {
        let d = s.get(id).unwrap();
        let ed = d.editor.as_ref().unwrap();
        assert_eq!(d.info.pages[0].rotation, 90);
        assert_eq!(d.bytes, bytes_90);
        assert_eq!(d.generation, gen_90);
        assert!(d.dirty);
        assert!(ed.cos.is_modified());
        assert_eq!(ed.undo.len(), 1);
        assert!(ed.redo.is_empty());
    }
    let _ = shown(&s, id, 0);

    // 2. If the rollback refresh also panics, `show_released` restores the renderer so the page still draws.
    panic_on_refresh(2);
    assert_eq!(s.undo(id), Err(EditError::Reopen("injected refresh panic".into())));
    assert_eq!(s.get(id).unwrap().editor.as_ref().unwrap().undo.len(), 1);
    let _ = shown(&s, id, 0);

    // Undo now succeeds cleanly.
    assert_eq!(s.undo(id).unwrap().as_str(), "Rotate page");
    let (bytes_0, gen_0) = {
        let d = s.get(id).unwrap();
        assert_eq!(d.info.pages[0].rotation, 0);
        assert!(!d.dirty);
        (d.bytes.clone(), d.generation)
    };

    // 3. A panic during redo's refresh catches the unwind and rolls back to the undone state.
    panic_on_refresh(1);
    let err = s.redo(id).unwrap_err();
    assert_eq!(err, EditError::Reopen("injected refresh panic".into()));
    {
        let d = s.get(id).unwrap();
        let ed = d.editor.as_ref().unwrap();
        assert_eq!(d.info.pages[0].rotation, 0);
        assert_eq!(d.bytes, bytes_0);
        assert_eq!(d.generation, gen_0);
        assert!(!d.dirty);
        assert!(!ed.cos.is_modified());
        assert!(ed.undo.is_empty());
        assert_eq!(ed.redo.len(), 1);
    }
    let _ = shown(&s, id, 0);

    // 4. If redo's rollback refresh also panics, `show_released` restores the renderer.
    panic_on_refresh(2);
    assert_eq!(s.redo(id), Err(EditError::Reopen("injected refresh panic".into())));
    assert_eq!(s.get(id).unwrap().editor.as_ref().unwrap().redo.len(), 1);
    let _ = shown(&s, id, 0);

    // Redo now succeeds cleanly.
    assert_eq!(s.redo(id).unwrap().as_str(), "Rotate page");
    assert_eq!(s.get(id).unwrap().info.pages[0].rotation, 90);
    rolls_back_metadata_scope(&mut s, id);
    rolls_back_protection_keys(&mut s, id);
}

/// The ready events run on opening in the order another viewer ran them on a synthetic form:
/// initialize children first, form:ready and layout:ready parents first, docReady after the first
/// layout:ready. A click that lays the form out again (showing a tall section: a second page)
/// runs every layout:ready script again, once each, and they read the new page count.
#[test]
fn ready_events_run_in_order_and_layout_ready_runs_again_after_a_new_layout() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::ready_events_template()));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("ready.pdf", None, bytes, None).expect("opens");
    let log = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "log").map(|f| f.value.join("")).unwrap_or_default();
    let opened = "title initialize|root initialize|root form:ready|title form:ready|root layout:ready pages=1|title layout:ready|root docReady";
    assert_eq!(log(&s), opened);
    assert_eq!(s.get(id).unwrap().info.pages.len(), 1);
    s.apply(id, Edit::XfaEvent { som: "form[0].grow[0]".into(), activity: "click".into() }).expect("clicks");
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2, "the tall section takes a second page");
    assert_eq!(log(&s), format!("{opened}|root layout:ready pages=2|title layout:ready"));
}

/// A reset in an opening script reaches a field of a row an earlier opening script added, before
/// the form is laid out again with the row's widgets: its data goes back to its default and stays
/// so when the form is saved.
#[test]
fn an_opening_reset_reaches_a_row_added_while_opening() {
    // The row is added by a script of a field before `grand`: the initialize scripts run children
    // before their parents, so a script of `page1` would come after `grand`'s.
    let tpl = ::xfa::fixtures::scripted_template()
    .replace(
        r#"<field name="grand" w="2in" h="0.3in" access="readOnly">"#,
        r#"<field name="grand" w="2in" h="0.3in" access="readOnly"><event activity="initialize"><script contentType="application/x-javascript">table._row.addInstance(1);</script></event><event activity="initialize"><script contentType="application/x-javascript">xfa.resolveNode("form.page1.table.row[1].item").rawValue = "X"; xfa.host.resetData("form.page1.table.row[1].item");</script></event>"#,
    );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("rows.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).unwrap();
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let data = ::xfa::data_of(&cos).unwrap();
    assert_eq!(data.count(&::xfa::som_to_path("form[0].page1[0].table[0]"), "row"), 2, "the row was added");
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page1[0].table[0].row[1].item[0]")).unwrap_or(""), "", "reset in the data");
}

/// A reset in an opening script reaches an exclusion group of a row an earlier opening script
/// added, before the row has widgets: the group's data goes back to the on value of its default
/// button, and stays so when the form is saved.
#[test]
fn an_opening_reset_reaches_an_exclusion_group_of_a_row_added_while_opening() {
    let group = r#"<exclGroup name="pick" w="1in" h="0.3in"><field name="a" w="0.5in" h="0.3in"><ui><checkButton/></ui><items><text>A</text></items><value><text>A</text></value></field><field name="b" w="0.5in" h="0.3in"><ui><checkButton/></ui><items><text>B</text></items></field></exclGroup>"#;
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(r#"<field name="amount" h="0.3in"><ui><numericEdit/></ui></field>"#, &format!(r#"<field name="amount" h="0.3in"><ui><numericEdit/></ui></field>{group}"#))
        .replace(
            r#"<field name="grand" w="2in" h="0.3in" access="readOnly">"#,
            r#"<field name="grand" w="2in" h="0.3in" access="readOnly"><event activity="initialize"><script contentType="application/x-javascript">table._row.addInstance(1);</script></event><event activity="initialize"><script contentType="application/x-javascript">xfa.resolveNode("form.page1.table.row[1].pick").rawValue = "B"; xfa.host.resetData("form.page1.table.row[1].pick");</script></event>"#,
        );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("rows.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).unwrap();
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let data = ::xfa::data_of(&cos).unwrap();
    assert_eq!(data.count(&::xfa::som_to_path("form[0].page1[0].table[0]"), "row"), 2, "the row was added");
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page1[0].table[0].row[1].pick[0]")).unwrap_or(""), "A", "group reset in the data");
}

#[test]
fn reset_draws_the_formatted_default() {
    let (mut s, id) = reset_order_session("");
    s.apply(
        id,
        Edit::SetFieldProps { name: "qty".into(), props: Box::new(FieldProps { default_value: Some(Some("3".into())), ..Default::default() }) },
    )
    .unwrap();
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("9".into()) }).unwrap();
    for (name, event, script) in [
        ("price", "format", "event.value = 'USD ' + Number(event.value).toFixed(2) + ' ' + getField('qty').value + '/' + getField('total').value;"),
        ("price", "validate", "var resetValidated = true; event.rc = false;"),
        ("price", "keystroke", "var resetKeystroked = true;"),
        ("total", "calculate", "event.value = Number(getField('price').value) * Number(getField('qty').value);"),
    ] {
        s.apply(id, Edit::SetFieldScript { name: name.into(), event: event.into(), script: Some(script.into()) }).unwrap();
    }
    s.set_javascript(true);
    s.apply(id, Edit::ResetForm { names: Some(vec!["price".into(), "qty".into()]) }).unwrap();
    let form = &s.get(id).unwrap().form;
    for (name, value) in [("price", "7"), ("qty", "3"), ("total", "21")] {
        assert_eq!(form.iter().find(|f| f.name == name).unwrap().value, [value]);
    }
    assert!(page_texts(&s, id)[0].contains("USD 7.00 3/21"), "{:?}", page_texts(&s, id));
    let scripts = s.run_javascript(id, "typeof resetValidated + '/' + typeof resetKeystroked;", None).unwrap();
    assert_eq!(scripts.result.as_deref(), Some("undefined/undefined"));
}

/// A script refused before it runs fails on its own, as on `main`: the edit goes through, the
/// error is reported, and the committed realm is untouched.
#[test]
fn preflight_refusal_preserves_committed_callback_state() {
    let (mut s, id) = reset_order_session("");
    let nested = format!("{}1{}", "(".repeat(1_000), ")".repeat(1_000));
    s.apply(id, Edit::SetFieldScript { name: "qty".into(), event: "validate".into(), script: Some(nested) }).unwrap();
    s.set_javascript(true);
    s.run_javascript(id, "var committed = 42;", None).unwrap();
    let _ = s.take_js_output(id);
    let edit = Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("10".into()) };
    s.apply(id, edit).unwrap();
    assert!(s.take_js_output(id).errors.iter().any(|e| e.contains("nested too deeply")));
    assert_eq!(s.run_javascript(id, "committed;", None).unwrap().result.as_deref(), Some("42"));
}

/// Validation can reject an edit without hitting a runtime limit.
#[test]
fn validation_rejection_discards_callback_side_effects() {
    let (mut s, id) = reset_order_session("");
    let script = "var rejectedValue = event.value; event.rc = false;";
    s.apply(id, Edit::SetFieldScript { name: "qty".into(), event: "validate".into(), script: Some(script.into()) }).unwrap();
    s.set_javascript(true);
    let before = s.save_bytes(id).unwrap();
    let edit = Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("10".into()) };
    assert!(s.apply(id, edit).is_err());
    assert_eq!(s.save_bytes(id).unwrap(), before);
    assert_eq!(s.run_javascript(id, "typeof rejectedValue;", None).unwrap().result.as_deref(), Some("undefined"));
}

#[test]
fn a_no_op_opening_reset_leaves_the_document_clean() {
    let (mut s, id) = reset_order_session("resetForm(['price']);");
    s.apply(id, Edit::SetFieldValue { name: "price".into(), value: ::forms::FieldValue::Text("7".into()) }).unwrap();
    let bytes = s.save_bytes(id).unwrap();
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("already-reset.pdf", None, bytes, None).unwrap();
    assert!(s.get(id).unwrap().can_undo().is_none());
    assert_eq!(s.run_javascript(id, "openedValue;", None).unwrap().result.as_deref(), Some("7"));
}

/// Native completions preserve reset/default/restore ordering and persist the resulting values.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_reset_completion_preserves_values_and_atomic_undo() {
    use crate::js::InteractiveEvent;
    for repetitions in [1, 64] {
        for restore in [false, true] {
            let (mut s, id) = reset_order_session(&"resetForm(['price']);".repeat(repetitions));
            s.set_javascript(true);
            let script =
                format!("getField('qty').value=held.value;{}openedValue+'/'+getField('qty').value", if restore { "held.value='99';" } else { "" });
            let pending = s.start_javascript(id, &script, Some("go")).unwrap();
            let InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else {
                panic!("completion")
            };
            let out = s.finish_javascript(pending, out).unwrap();
            assert_eq!(out.error, None);
            assert_eq!(out.result.as_deref(), Some("7/7"));
            let value = |s: &Session, id, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
            let expected = if restore { "99" } else { "7" };
            assert_eq!(value(&s, id, "price"), [expected]);
            assert_eq!(value(&s, id, "qty"), ["7"]);
            assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));
            s.undo(id).unwrap();
            assert_eq!(value(&s, id, "price"), ["99"]);
            s.redo(id).unwrap();
            assert_eq!(value(&s, id, "price"), [expected]);
            let bytes = s.save_bytes(id).unwrap();
            s.set_javascript(false);
            let reopened = s.open("native-reset-saved.pdf", None, bytes, None).unwrap();
            assert_eq!(value(&s, reopened, "price"), [expected]);
            assert_eq!(value(&s, reopened, "qty"), ["7"]);
        }
    }
}

/// Over-budget native results are rejected before resetting or committing any PDF edits.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_reset_flood_is_rejected_without_changing_the_document() {
    use crate::js::InteractiveEvent;
    for (repetitions, caught) in [(65, false), (10_000, false), (10_000, true)] {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        s.set_javascript(true);
        let id = s.open("reset-flood.pdf", None, Arc::new(scripted_form()), None).unwrap();
        let before = s.save_bytes(id).unwrap();
        let generation = s.get(id).unwrap().generation;
        let reset = if caught { "try{resetForm(['price']);}catch(e){}" } else { "resetForm(['price']);" };
        let script = format!("for(var i=0;i<{repetitions};i++){{{reset}}}getField('qty').value='uncommitted';");
        let pending = s.start_javascript(id, &script, Some("go")).unwrap();
        let InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else { panic!("completion") };
        assert!(out.reset_limit_exceeded);
        assert_eq!(out.error.is_none(), caught);
        assert_eq!(out.requests.iter().filter(|r| matches!(r, crate::js::Request::Reset(_))).count(), ::js::MAX_RESET_CALLS);
        let error = s.finish_javascript(pending, out).expect_err("the reset flood must be rejected before applying it");
        assert!(error.to_string().contains("reset"), "{error}");
        assert_eq!(s.get(id).unwrap().generation, generation);
        assert_eq!(s.get(id).unwrap().can_undo(), None);
        assert_eq!(s.save_bytes(id).unwrap(), before);
        assert!(s.run_javascript(id, "1+1", None).unwrap().error.is_none());
    }
}

/// The aggregate budget also rejects expensive batches below the reset-count cap.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_reset_aggregate_work_is_bounded() {
    use crate::js::InteractiveEvent;
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("large-reset.pdf", None, Arc::new(synthetic_acroform(1200, 500)), None).unwrap();
    let before = s.save_bytes(id).unwrap();
    let generation = s.get(id).unwrap().generation;
    let pending = s.start_javascript(id, "for(var i=0;i<32;i++)resetForm();", None).unwrap();
    let InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else { panic!("completion") };
    assert_eq!(out.error, None);
    let error = s.finish_javascript(pending, out).expect_err("aggregate reset work must be refused");
    assert!(error.to_string().contains("reset work limit"), "{error}");
    assert_eq!(s.get(id).unwrap().generation, generation);
    assert_eq!(s.get(id).unwrap().can_undo(), None);
    assert_eq!(s.save_bytes(id).unwrap(), before);
}

/// A huge selector list must be rejected before copying requests or expanding names against fields.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_reset_selector_count_is_bounded() {
    use crate::js::InteractiveEvent;
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("selectors.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let before = s.save_bytes(id).unwrap();
    let generation = s.get(id).unwrap().generation;
    let pending = s.start_javascript(id, "resetForm(new Array(4097).fill('price'));", Some("go")).unwrap();
    let InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else { panic!("completion") };
    assert_eq!(out.error, None);
    assert!(s.finish_javascript(pending, out).unwrap_err().to_string().contains("reset work limit"));
    assert_eq!(s.get(id).unwrap().generation, generation);
    assert_eq!(s.save_bytes(id).unwrap(), before);
}
