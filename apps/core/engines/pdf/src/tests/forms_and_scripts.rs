use super::*;

#[test]
fn edits_update_view_data_and_mark_dirty() {
    let (mut s, id) = session_with(3);
    assert!(s.get(id).unwrap().editable());
    assert!(!s.get(id).unwrap().dirty);
    s.apply(id, Edit::DeletePages { pages: vec![1] }).unwrap();
    let doc = s.get(id).unwrap();
    assert!(doc.dirty);
    assert_eq!(doc.info.pages.len(), 2, "inspection refreshed");
    assert_eq!(doc.can_undo(), Some("Delete page"));
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 3"], "renderer refreshed");
}

#[test]
fn field_and_comment_edits_still_rebuild_the_render_pool() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let _ = shown(&s, id, 0);
    assert_eq!(s.get(id).unwrap().render_stats().page_interpretations, 1);

    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) }).unwrap();
    assert_eq!(s.get(id).unwrap().render_stats().page_interpretations, 0);
    let _ = shown(&s, id, 0);
    assert_eq!(s.get(id).unwrap().render_stats().page_interpretations, 1);

    let shape = Shape::Rectangle { rect: [20.0, 20.0, 60.0, 60.0] };
    s.apply(
        id,
        Edit::AddAnnotation(NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: String::new(), author: "Test".into() }),
    )
    .unwrap();
    assert_eq!(s.get(id).unwrap().render_stats().page_interpretations, 0);
}

#[test]
fn save_is_incremental_stamps_mod_date_and_rebases() {
    let (mut s, id) = session_with(2);
    let original = s.get(id).unwrap().bytes.clone();
    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Quarterly report".into() }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    assert_eq!(&saved[..original.len()], &original[..], "incremental save keeps the original bytes");
    let text = String::from_utf8_lossy(&saved[original.len()..]);
    assert!(text.contains("/ModDate (D:20231114221320Z)"), "mod date stamped: {text}");
    s.mark_saved(id, saved.clone(), Some("/tmp/out/report.pdf".into())).unwrap();
    let doc = s.get(id).unwrap();
    assert!(!doc.dirty);
    assert_eq!(doc.name, "report.pdf");
    assert_eq!(doc.info_value("Title").as_deref(), Some("Quarterly report"));
    assert_eq!(doc.info.title.as_deref(), Some("Quarterly report"));
    // Saving again without edits writes the same bytes; a later edit appends just one revision.
    assert_eq!(s.save_bytes(id).unwrap(), saved);
    s.apply(id, Edit::RotatePages { pages: vec![1], degrees: -90 }).unwrap();
    let second = s.save_bytes(id).unwrap();
    assert_eq!(&second[..saved.len()], &saved[..]);
    let reopened = craft_pdf::cos::Document::open(second).unwrap();
    assert_eq!(reopened.revisions().len(), 3);
}

#[test]
fn layer_choices_survive_edits() {
    // No layers in the fixture: just make sure refresh keeps working with an empty list and
    // that unknown layers are rejected.
    let (mut s, id) = session_with(1);
    assert!(!s.set_layer_visible(id, 0, false));
    s.apply(id, Edit::InsertBlankPage { at: 1, width: 100.0, height: 100.0 }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
}

#[test]
fn set_layer_actions_toggle_in_order_and_keep_radio_groups() {
    use render::LayerOp::{Off, On, Toggle};
    let layer = |n: u32, visible: bool| Layer { id: (n, 0), name: format!("L{n}"), visible, initial: visible };
    let run = |changes: &[(LayerOp, u32)], preserve_rb: bool| {
        // L1 and L2 are a radio-button group; L3 is on its own.
        let mut layers = vec![layer(1, true), layer(2, false), layer(3, true)];
        let changes: Vec<_> = changes.iter().map(|&(op, n)| (op, (n, 0))).collect();
        let changed = apply_layer_state(&mut layers, &[vec![(1, 0), (2, 0)]], &changes, preserve_rb);
        (changed, layers.iter().map(|l| l.visible).collect::<Vec<_>>())
    };
    // Turning a layer on turns off the rest of its group, unless the action says not to.
    assert_eq!(run(&[(On, 2)], true), (true, vec![false, true, true]));
    assert_eq!(run(&[(On, 2)], false), (true, vec![true, true, true]));
    // A toggle that turns a layer on does the same.
    assert_eq!(run(&[(Toggle, 2)], true), (true, vec![false, true, true]));
    // Turning a layer off leaves its group alone.
    assert_eq!(run(&[(Off, 1)], true), (true, vec![false, false, true]));
    // Each toggle sees the state the changes before it left: twice is no change.
    assert_eq!(run(&[(Toggle, 3), (Toggle, 3)], true), (false, vec![true, false, true]));
    // Later changes win, and groups that aren't layers are skipped.
    assert_eq!(run(&[(On, 1), (On, 2), (Off, 99)], true), (true, vec![false, true, true]));
    // What counts is the end state: on and back off again is no change.
    assert_eq!(run(&[(On, 2), (On, 1), (Off, 99)], true), (false, vec![true, false, true]));
}

/// #7411: a full Save As renumbers the objects (the layer groups move from 9 and 10 to the lowest
/// free numbers); the open document keeps the layer the user hid hidden, and the other shown.
#[test]
fn a_full_save_as_keeps_the_layer_choices_of_the_open_document() {
    let content = b"/OC /R BDC 1 0 0 rg 10 10 40 80 re f EMC /OC /B BDC 0 0 1 rg 110 10 40 80 re f EMC";
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [9 0 R 10 0 R] /D << /BaseState /ON /Order [9 0 R 10 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Properties << /R 9 0 R /B 10 0 R >> >> >>".to_vec(),
        [format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(), content, b"\nendstream"].concat(),
    ];
    // Objects 5 to 8 are not used, so a rewrite closes the gap.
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
    let hidden = |s: &Session| s.get(id).unwrap().info.layers.iter().map(|l| (l.name.clone(), l.visible)).collect::<Vec<_>>();
    let (red, blue) = colours(&s);
    assert!(red > 100 && blue > 100, "both layers show as the file opens: {red} red, {blue} blue");
    assert!(s.set_layer_visible(id, 0, false));
    assert_eq!(colours(&s).0, 0, "the red rectangle is hidden");
    let before = s.get(id).unwrap().info.layers.iter().map(|l| l.id).collect::<Vec<_>>();

    let saved = s.save_full_bytes(id).unwrap();
    s.mark_saved(id, saved, Some("/tmp/out/layers.pdf".into())).unwrap();

    let after = s.get(id).unwrap().info.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    assert_ne!(before, after, "the rewrite renumbered the layer groups");
    assert_eq!(hidden(&s), [("Red rectangle".to_string(), false), ("Blue rectangle".to_string(), true)]);
    let (red, blue) = colours(&s);
    assert_eq!(red, 0, "the page is still drawn without the red rectangle");
    assert!(blue > 100, "and with the blue one: {blue}");
}

/// Inserting pages of a file whose form names a field as the open document's: the incoming
/// Duplicating a page copies the document's own field: the copy keeps its name (Duplicate is
/// not Combine), and nothing about renaming lands in the repair log.
#[test]
fn duplicating_a_page_with_a_field_keeps_the_field_name() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("a.pdf", None, Arc::new(form_with_field("Text1")), None).unwrap();
    s.apply(id, Edit::DuplicatePages { pages: vec![0], at: None }).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.pages.len(), 2);
    assert!(doc.form.iter().all(|f| f.name == "Text1"), "{:?}", doc.form.iter().map(|f| &f.name).collect::<Vec<_>>());
    assert!(!doc.repair_log().iter().any(|l| l.contains("Text1-1")), "{:?}", doc.repair_log());
}

/// field is renamed to keep the two separate, the repair log says so (warning that scripts
/// were not rewritten), the undo step's label counts the renames, and undo puts the names back.
#[test]
fn insert_from_file_renames_colliding_fields_and_notes_it() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("a.pdf", None, Arc::new(form_with_field("Text1")), None).unwrap();
    s.apply(
        id,
        Edit::InsertPagesFrom {
            name: "b.pdf".into(),
            bytes: Arc::new(form_with_field("Text1")),
            pages: None,
            at: 1,
            field_conflicts: organize::FieldConflicts::Rename,
        },
    )
    .unwrap();
    let doc = s.get(id).unwrap();
    let names: Vec<&str> = doc.form.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Text1", "Text1-1"]);
    assert!(
        doc.repair_log().iter().any(|l| l.contains("Text1 → Text1-1") && l.contains("were not rewritten")),
        "the note names the rename and the scripts caveat: {:?}",
        doc.repair_log()
    );
    let label = s.undo(id).unwrap();
    assert_eq!(label.as_str(), "Insert pages from b.pdf — 1 field renamed");
    let doc = s.get(id).unwrap();
    let names: Vec<&str> = doc.form.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Text1"], "undo restores the single original field");
}

/// A combine reports the fields it renamed — the tool result tells callers what their scripts
/// must call the field now — and honours a caller's choice to merge instead.
#[test]
fn combine_reports_renamed_fields_and_can_merge() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let sources: Vec<CombineSource> =
        vec![("a.pdf".into(), Arc::new(form_with_field("Text1")), None), ("b.pdf".into(), Arc::new(form_with_field("Text1")), None)];
    let out = s.combine_unlocked_reporting(&sources, &[], organize::FieldConflicts::Rename).unwrap();
    assert_eq!(out.renamed_fields, [("Text1".to_string(), "Text1-1".to_string())]);
    let cid = s.open_new("Combined.pdf", out.bytes).unwrap();
    let doc = s.get(cid).unwrap();
    let names: Vec<&str> = doc.form.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Text1", "Text1-1"]);
    let merged = s.combine_unlocked_reporting(&sources, &[], organize::FieldConflicts::Merge).unwrap();
    assert!(merged.renamed_fields.is_empty(), "merge renames nothing");
}

/// The Combine tab's pre-flight over byte sources: what combining them, in order, would rename
/// in each. A file that cannot be opened previews as nothing (its row already shows the problem).
#[test]
fn combine_field_conflicts_previews_over_bytes() {
    let s = Session::new().with_clock(|| 1_700_000_000);
    let sources: Vec<CombineSource> = vec![
        ("a.pdf".into(), Arc::new(form_with_field("Text1")), None),
        ("b.pdf".into(), Arc::new(form_with_field("Text1")), None),
        ("junk.pdf".into(), Arc::new(b"nope".to_vec()), None),
    ];
    let preview = s.combine_field_conflicts(&sources, &[]);
    assert_eq!(preview, vec![vec![], vec![("Text1".to_string(), "Text1-1".to_string())], vec![]]);
}

#[test]
fn a_page_with_a_form_field_shown_twice_keeps_one_field() {
    // Regression (found by review): the repeated page copied the whole field again, so the
    // result had two fields named "shared", filled in separately.
    use craft_pdf::cos::{Dict, Document, Object, PdfString};
    let mut doc = Document::open(Arc::new(fixture(2))).unwrap();
    let pages: Vec<_> = organize::pages(&doc).unwrap().into_iter().map(|p| p.obj).collect();
    let field = doc.add(Object::Null);
    let widgets: Vec<_> = pages
        .iter()
        .map(|p| {
            let mut w = Dict::new();
            w.set(b"Type".to_vec(), Object::name("Annot"));
            w.set(b"Subtype".to_vec(), Object::name("Widget"));
            w.set(b"Rect".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(100), Object::Int(20)]));
            w.set(b"Parent".to_vec(), Object::Ref(field));
            w.set(b"P".to_vec(), Object::Ref(*p));
            doc.add(w)
        })
        .collect();
    let mut f = Dict::new();
    f.set(b"FT".to_vec(), Object::name("Tx"));
    f.set(b"T".to_vec(), Object::String(PdfString::text("shared")));
    f.set(b"V".to_vec(), Object::String(PdfString::text("Ada")));
    f.set(b"Kids".to_vec(), Object::Array(widgets.iter().copied().map(Object::Ref).collect()));
    doc.set(field, Object::Dict(f));
    for (p, w) in pages.iter().zip(&widgets) {
        doc.update_dict(*p, |d| d.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(*w)]))).unwrap();
    }
    let mut form = Dict::new();
    form.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(field)]));
    doc.update_dict(doc.root().unwrap(), |d| d.set(b"AcroForm".to_vec(), Object::Dict(form))).unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
    // Pages 1, 2, then page 1 again: one file split around nothing but itself.
    let s = Session::new();
    let sources: Vec<CombineSource> = vec![("form".into(), bytes.clone(), Some("1-2".into())), ("form".into(), bytes, Some("1".into()))];
    let out = s.combine_grouped(&sources, &[1, 1], &[]).unwrap();
    let mut out = Document::open(out).unwrap();
    ::forms::set_value(&mut out, "shared", &::forms::FieldValue::Text("Grace".into())).unwrap();
    let fields = ::forms::fields(&out);
    assert!(
        !fields.is_empty() && fields.iter().all(|f| f.name == "shared" && f.value == ["Grace"]),
        "one field, one value: {:?}",
        fields.iter().map(|f| (&f.name, &f.value)).collect::<Vec<_>>()
    );
    let catalog = out.get(out.root().unwrap()).as_dict().cloned().unwrap();
    let form = out.resolve(catalog.get(b"AcroForm").unwrap()).as_dict().cloned().unwrap();
    let listed = form.get(b"Fields").and_then(|f| f.as_array()).cloned().unwrap();
    assert_eq!(listed.len(), 1, "the field isn't copied again for the repeated page");
    // Its widgets: one on each of the three pages, each belonging to its own page.
    let out_pages: Vec<_> = organize::pages(&out).unwrap().into_iter().map(|p| p.obj).collect();
    let kids = out.resolve(&listed[0]).as_dict().and_then(|f| f.get(b"Kids").and_then(|k| k.as_array()).cloned()).unwrap();
    assert_eq!(kids.len(), 3);
    let mut on: Vec<_> = kids.iter().map(|k| out.resolve(k).as_dict().and_then(|w| w.reference(b"P")).unwrap()).collect();
    on.sort();
    let mut expected = out_pages.clone();
    expected.sort();
    assert_eq!(on, expected, "a widget per page, on its own page");
}

/// A comment and a field the file leaves without an appearance print as the page shows them:
/// a text box (`/FreeText` with only `/Contents` and `/DA`) and a check box set on with
/// `/NeedAppearances`. The vector print drew only appearance streams, so both were on screen and
/// in Print as Image but not on paper (pdf.js `bug1865341`, `freetext_print_no_appearance`).
/// ISO 32000-2 §12.5.3: an annotation with the Print flag is printed.
#[test]
fn comments_and_fields_without_an_appearance_print_as_shown() {
    let content = "";
    let pdf = format!(
        "%PDF-1.7
         1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] /NeedAppearances true /DA (/Helv 0 Tf 0 g) >> >> endobj
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [5 0 R 6 0 R] >> endobj
         4 0 obj << /Length {} >> stream
{content}
endstream endobj
         5 0 obj << /Type /Annot /Subtype /FreeText /F 4 /P 3 0 R /Rect [10 120 190 190] /DA (/Helv 40 Tf 0 g) /Contents (WWWW) >> endobj
         6 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /T (Box) /V /Yes /AS /Yes /F 4 /P 3 0 R /Rect [10 10 110 110] /MK << /CA (8) >> >> endobj
         trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
    );
    let mut s = Session::new();
    let id = s.open("bare.pdf", None, Arc::new(pdf.into_bytes()), None).unwrap();
    let settings =
        print::Settings { pages: vec![0], paper: (200.0, 200.0), layout: print::Layout::Size(print::SizeMode::Actual), ..Default::default() };
    let (w, h, rgba) = printed_pixels(s.print_pdf(id, &settings).unwrap());
    assert_eq!((w, h), (200, 200));
    // Dark pixels in the text box (top half) and in the check box (bottom half).
    let dark = |y0: usize, y1: usize| {
        (y0..y1)
            .flat_map(|y| (0..w as usize).map(move |x| (x, y)))
            .filter(|&(x, y)| rgba.get((y * w as usize + x) * 4).is_some_and(|&r| r < 128))
            .count()
    };
    assert!(dark(10, 80) > 50, "the text box prints");
    assert!(dark(90, 190) > 50, "the check box prints");
}

#[test]
fn protection_is_validated_undoable_and_never_logged() {
    let (mut s, id) = session_with(1);
    assert!(matches!(s.apply(id, Edit::Protect(protection(None, None))), Err(EditError::Protection(_))));
    assert!(matches!(s.apply(id, Edit::Protect(protection(Some("same"), Some("same")))), Err(EditError::Protection(_))));
    let rc4 = Protection { algorithm: craft_pdf::cos::Algorithm::Rc4_128, ..protection(Some("pässword"), None) };
    assert!(matches!(s.apply(id, Edit::Protect(rc4)), Err(EditError::Protection(_))));
    assert!(!format!("{:?}", Edit::Protect(protection(Some("hunter2"), Some("x")))).contains("hunter2"));
    s.apply(id, Edit::Protect(protection(Some("pw"), Some("owner")))).unwrap();
    assert!(s.get(id).unwrap().info.encrypted);
    s.undo(id).unwrap();
    assert!(!s.get(id).unwrap().info.encrypted, "undo removes the pending protection");
    assert!(s.get(id).unwrap().security_summary().is_none());
    s.redo(id).unwrap();
    assert!(s.get(id).unwrap().info.encrypted);
    assert_eq!(page_texts(&s, id), ["Page 1"]);
}

/// #3926: a value typed into a text field with the Password flag stays in the open document but
/// is written to no file: Save, a full rewrite, Reduce File Size, a recovery snapshot, or a new
/// file made from its pages (Extract, Split, Combine). ISO
/// 32000-2 §12.7.5.3, Table 231, note to the Password flag: PDF processors should never store
/// the value in the PDF file.
#[test]
fn password_field_values_are_kept_in_memory_but_written_to_no_file() {
    let fixture = String::from_utf8(form_fixture()).unwrap().replace("/T (name)", "/T (name) /Ff 8192");
    // Offsets shift by the inserted text; the parser rebuilds the cross-reference table.
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, Arc::new(fixture.into_bytes()), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "name".into(), value: FieldValue::Text("hunter2".into()) }).unwrap();
    let field = s.get(id).unwrap().form.iter().find(|f| f.name == "name").cloned().unwrap();
    assert!(field.has(::forms::flags::PASSWORD));
    assert_eq!(field.value, vec!["hunter2".to_string()], "the open document keeps the value");
    assert!(appears_in_pdf(&s.get(id).unwrap().bytes, "hunter2"), "the working bytes do hold it (the test can see it)");

    let saved = s.save_bytes(id).unwrap();
    assert!(!appears_in_pdf(&saved, "hunter2"), "Save");
    // As Acrobat saves it (#3943 review): no default value, so an empty field whose appearance
    // no longer shows how long the typed password was.
    assert!(!appears_in_pdf(&saved, "*******"), "the typed length is not kept in the appearance");
    assert!(!appears_in_pdf(&s.save_full_bytes(id).unwrap(), "hunter2"), "a full rewrite");
    assert!(!appears_in_pdf(&s.reduced_bytes(id).unwrap().0, "hunter2"), "Reduce File Size");
    let snap = s.recovery_snapshot(id).expect("the document has unsaved work");
    assert!(!appears_in_pdf(&snap.bytes, "hunter2"), "the recovery snapshot");
    // New files built from its pages too (#3943 review): Extract copies the fields of the pages it
    // takes, and Split writes each part the same way.
    let extracted = s.extract(id, &[0]).unwrap();
    assert!(!appears_in_pdf(&extracted, "hunter2"), "Extract Pages");
    assert!(!appears_in_pdf(&extracted, "*******"), "nor on the extracted page");
    for (_, _, part) in s.split_by_size(id, 1).unwrap() {
        assert!(!appears_in_pdf(&part, "hunter2"), "Split");
    }
    assert!(!appears_in_pdf(&s.combine(&[("form.pdf".into(), s.get(id).unwrap().bytes.clone())]).unwrap(), "hunter2"), "Combine");
    // Reopened, the field is empty, as in any reader.
    let mut t = Session::new();
    let reopened = t.open("saved.pdf", None, saved, None).unwrap();
    assert!(t.get(reopened).unwrap().form.iter().find(|f| f.name == "name").unwrap().value.iter().all(|v| v.is_empty()));
}

/// #3926 / #3943 review: signing writes the signed file from the same copy a save does, so a
/// typed Password-field value is not signed into the file either.
#[test]
fn a_signed_file_carries_no_password_field_value() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    let fixture = String::from_utf8(form_fixture()).unwrap().replace("/T (name)", "/T (name) /Ff 8192");
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("form.pdf", None, Arc::new(fixture.into_bytes()), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "name".into(), value: FieldValue::Text("hunter2".into()) }).unwrap();
    assert!(appears_in_pdf(&s.get(id).unwrap().bytes, "hunter2"), "the working bytes hold it");
    let signed = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    assert!(!appears_in_pdf(&signed, "hunter2"), "the signed file");
    assert!(!appears_in_pdf(&signed, "*******"), "nor the typed length");
}

/// #5939 review: the first signature removes `/NeedAppearances`, so the fields are drawn from
/// their values first; without that, `name` and `town` would show their empty placeholders. A
/// field whose own appearance draws its value keeps it rather than get a `?` for `北`, which no
/// font Skaf draws with has; `ň` is drawn from the bundled Inter face (#6822).
#[test]
fn the_first_signature_draws_the_fields_need_appearances_left_to_the_viewer() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("form.pdf", None, Arc::new(need_appearances_form()), None).unwrap();
    let signed = s.sign(id, &digital_id, SignOptions { rect: None, ..SignOptions::default() }).unwrap();
    let doc = craft_pdf::cos::Document::open(signed.clone()).unwrap();
    assert!(!::forms::need_appearances(&doc));
    assert!(normal_appearance(&doc, 4).contains("(Ada Lovelace) Tj"), "{}", normal_appearance(&doc, 4));
    let town = normal_appearance(&doc, 5);
    assert!(town.contains("(Plze) Tj") && town.contains("/PCLa") && !town.contains('?'), "{town}");
    assert!(normal_appearance(&doc, 6).contains("(Brno r) Tj"), "{}", normal_appearance(&doc, 6));
    assert!(normal_appearance(&doc, 11).contains("(Main Street) Tj"), "{}", normal_appearance(&doc, 11));
    // Its own appearance only paints a background, so `river` gets the drawing, `?` and all.
    assert!(normal_appearance(&doc, 12).contains("(O?ech) Tj"), "{}", normal_appearance(&doc, 12));
    let city = |d: &craft_pdf::cos::Document| d.get(craft_pdf::cos::ObjRef::new(6, 0)).as_dict().unwrap().get(b"AP").cloned();
    let original = craft_pdf::cos::Document::open(Arc::new(need_appearances_form())).unwrap();
    assert_eq!(city(&doc), city(&original), "city keeps its own appearance");
    let lake = |d: &craft_pdf::cos::Document| d.get(craft_pdf::cos::ObjRef::new(15, 0)).as_dict().unwrap().get(b"AP").cloned();
    assert_eq!(lake(&doc), lake(&original), "lake keeps the appearance its form XObject draws");
    s.mark_signed(id, signed, None).unwrap();
    s.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    let sig = &s.get(id).unwrap().signatures[0];
    assert_eq!((sig.signed, sig.status, sig.modification.clone()), (true, SignatureStatus::Valid, sign::Modification::None));
}

/// #3944: a value typed into an XFA `<passwordEdit/>` field stays in the open document (both the
/// widget and the live XFA datasets, even across multiple edits and across Save + `mark_saved`),
/// but is written to no file — neither on the widget nor in the XFA datasets stream.
#[test]
fn xfa_password_field_values_are_not_saved_in_datasets_or_widgets() {
    let xfa_pdf = ::xfa::fixtures::shell(&::xfa::fixtures::fields_template(""));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("xfa.pdf", None, Arc::new(xfa_pdf), None).unwrap();
    let pin_name = s.get(id).unwrap().form.iter().find(|f| f.name.contains("pin")).unwrap().name.clone();

    // Edit the password twice so an earlier edit's datasets stream could not linger in the overlay.
    s.apply(id, Edit::SetFieldValue { name: pin_name.clone(), value: FieldValue::Text("secret1".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: pin_name.clone(), value: FieldValue::Text("hunter2".into()) }).unwrap();

    let field = s.get(id).unwrap().form.iter().find(|f| f.name == pin_name).cloned().unwrap();
    assert!(field.has(::forms::flags::PASSWORD));
    assert_eq!(field.value, vec!["hunter2".to_string()], "the open document keeps the value");
    assert!(appears_in_pdf(&s.get(id).unwrap().bytes, "hunter2"), "the working bytes hold the live datasets");
    assert!(!appears_in_pdf(&s.get(id).unwrap().bytes, "secret1"), "the first edit's datasets stream was replaced in place");

    let saved = s.save_bytes(id).unwrap();
    for leak in ["hunter2", "secret1", "*******"] {
        assert!(!appears_in_pdf(&saved, leak), "Save leaked {leak}");
        assert!(!appears_in_pdf(&s.save_full_bytes(id).unwrap(), leak), "save_full_bytes leaked {leak}");
        assert!(!appears_in_pdf(&s.reduced_bytes(id).unwrap().0, leak), "reduced_bytes leaked {leak}");
    }
    let snap = s.recovery_snapshot(id).expect("the document has unsaved work");
    for leak in ["hunter2", "secret1", "*******"] {
        assert!(!appears_in_pdf(&snap.bytes, leak), "autosave snapshot leaked {leak}");
    }

    // Reopening the saved file in a new session leaves the password field empty (it does not
    // repopulate from the XFA datasets on open).
    let mut t = Session::new();
    let reopened = t.open("saved.pdf", None, saved.clone(), None).unwrap();
    assert!(
        t.get(reopened).unwrap().form.iter().find(|f| f.name == pin_name).unwrap().value.iter().all(|v| v.is_empty()),
        "reopened XFA form must have an empty password field"
    );

    // Recording the save keeps the typed password in the open document (and its live datasets),
    // while a subsequent save still omits it.
    s.mark_saved(id, saved, Some("saved.pdf".into())).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == pin_name).unwrap().value, ["hunter2"]);
    assert!(!s.get(id).unwrap().dirty);
    for leak in ["hunter2", "secret1", "*******"] {
        assert!(!appears_in_pdf(&s.save_bytes(id).unwrap(), leak), "save after mark_saved leaked {leak}");
    }

    // Undo past `mark_saved` and edit again: the datasets stream in the restored overlay is
    // overwritten in place rather than left behind.
    s.undo(id).unwrap();
    s.apply(id, Edit::SetFieldValue { name: pin_name.clone(), value: FieldValue::Text("secret3".into()) }).unwrap();
    let saved_after_undo = s.save_bytes(id).unwrap();
    for leak in ["hunter2", "secret1", "secret3", "*******"] {
        assert!(!appears_in_pdf(&saved_after_undo, leak), "save after undo leaked {leak}");
    }

    // A relayout (`rerender`) after typing a password frees the replaced generated widget and its
    // masked appearance stream so neither remains in the overlay when saving.
    let relayout_xml = ::xfa::fixtures::fields_template("").replace(
        r#"<subform name="page1" layout="tb">"#,
        r#"<subform name="page1" layout="tb"><field name="grow" w="2in"><ui><textEdit multiLine="1"/></ui></field>"#,
    );
    let id2 = s.open("relayout.pdf", None, Arc::new(::xfa::fixtures::shell(&relayout_xml)), None).unwrap();
    let pin2 = s.get(id2).unwrap().form.iter().find(|f| f.name.contains("pin")).unwrap().name.clone();
    let grow2 = s.get(id2).unwrap().form.iter().find(|f| f.name.contains("grow")).unwrap().name.clone();
    s.apply(id2, Edit::SetFieldValue { name: pin2, value: FieldValue::Text("s3cr3t!".into()) }).unwrap();
    s.apply(id2, Edit::SetFieldValue { name: grow2, value: FieldValue::Text("line1\nline2\nline3\nline4\nline5".into()) }).unwrap();
    let saved_relayout = s.save_bytes(id2).unwrap();
    for leak in ["s3cr3t!", "*******"] {
        assert!(!appears_in_pdf(&saved_relayout, leak), "save after relayout leaked {leak}");
    }
}

#[test]
fn filling_a_form_shows_saves_and_undoes() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, Arc::new(form_fixture()), None).unwrap();
    assert_eq!(s.get(id).unwrap().form.len(), 2);
    s.apply(id, Edit::SetFieldValue { name: "name".into(), value: FieldValue::Text("Ada Lovelace".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "ok".into(), value: FieldValue::Check(true) }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.can_undo(), Some("Fill in ok"));
    assert_eq!(d.form[0].value, ["Ada Lovelace"]);
    assert_eq!(d.form[1].value, ["Yes"]);
    assert_eq!(page_texts(&s, id), ["Ada Lovelace"], "the new appearance shows the text");
    let err = s.apply(id, Edit::SetFieldValue { name: "missing".into(), value: FieldValue::Text("x".into()) }).unwrap_err();
    assert_eq!(err.to_string(), "there is no field named \"missing\"");
    s.apply(id, Edit::ResetForm { names: None }).unwrap();
    assert!(s.get(id).unwrap().form.iter().all(|f| f.value.is_empty()));
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().form[0].value, ["Ada Lovelace"]);
    let saved = s.save_bytes(id).unwrap();
    let mut s2 = Session::new();
    let id2 = s2.open("f.pdf", None, saved, None).unwrap();
    assert_eq!(s2.get(id2).unwrap().form[1].value, ["Yes"]);
}

#[test]
fn form_edits_refresh_field_values_without_a_full_inspection() {
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(form_fixture()), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "name".into(), value: FieldValue::Text("Ada".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "ok".into(), value: FieldValue::Check(true) }).unwrap();
    let d = s.get(id).unwrap();
    let full = render::inspect(d.bytes.clone(), None).unwrap();
    let values = |fs: &[render::Field]| fs.iter().map(|f| (f.name.clone(), f.value.clone())).collect::<Vec<_>>();
    assert_eq!(values(&d.info.fields), values(&full.fields));
    assert_eq!(values(&d.info.fields), [("name".to_string(), Some("Ada".to_string())), ("ok".to_string(), Some("Yes".to_string()))]);
}

#[test]
fn form_refresh_keeps_first_value_when_field_names_repeat() {
    // Two widgets share one name; the refresh reads the first.
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R 6 0 R] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 7 0 R >> >> >> >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>",
        "<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R 6 0 R] >>",
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (dup) /V (first) /Rect [20 250 180 270] /P 3 0 R >>",
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (dup) /V (second) /Rect [20 220 180 240] /P 3 0 R >>",
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (other) /Rect [20 190 180 210] /P 3 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ];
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
    let id = s.open("dup.pdf", None, Arc::new(bytes), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "other".into(), value: FieldValue::Text("x".into()) }).unwrap();
    let dup = s.get(id).unwrap().info.fields.iter().find(|f| f.name == "dup").unwrap().value.clone();
    assert_eq!(dup.as_deref(), Some("first"));
}

#[test]
fn multiselect_choice_indices_stay_sorted_through_engine_save_and_reopen() {
    let (mut s, id) = session_with(1);
    s.apply(
        id,
        Edit::AddField {
            page: 0,
            rect: [20.0, 180.0, 180.0, 240.0],
            kind: NewField::List { options: vec!["Cheese".into(), "Ham".into(), "Olives".into()], multi: true },
            name: Some("toppings".into()),
        },
    )
    .unwrap();
    let chosen = vec!["Olives".to_string(), "Ham".to_string()];
    s.apply(id, Edit::SetFieldValue { name: "toppings".into(), value: FieldValue::Choice(chosen.clone()) }).unwrap();
    assert_eq!(s.get(id).unwrap().form[0].value, chosen, "the live engine keeps selection order");
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let all = ::forms::fields(&cos);
    let list = all.iter().find(|field| field.name == "toppings").unwrap();
    let object = cos.get(list.obj);
    let indices = object.as_dict().unwrap().get(b"I").unwrap().as_array().unwrap();
    assert_eq!(indices.iter().map(|index| index.as_int().unwrap()).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(list.value, chosen, "sorted /I does not reorder /V");
    let reopened = s.open("reopened.pdf", None, saved, None).unwrap();
    assert_eq!(s.get(reopened).unwrap().form[0].value, chosen, "reopening keeps selection order");
}

#[test]
fn preparing_a_form_adds_renames_and_deletes_fields() {
    let (mut s, id) = session_with(1);
    assert!(s.get(id).unwrap().form.is_empty());
    let add = |kind: NewField, y: f64| Edit::AddField { page: 0, rect: [20.0, y, 180.0, y + 22.0], kind, name: None };
    s.apply(id, add(NewField::Text { multiline: false }, 250.0)).unwrap();
    s.apply(id, add(NewField::CheckBox, 200.0)).unwrap();
    s.apply(id, add(NewField::Text { multiline: false }, 150.0)).unwrap();
    let names = |s: &Session| s.get(id).unwrap().form.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s), ["Text1", "Check Box1", "Text2"]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Add field"));
    let props = FieldProps { name: Some("email".into()), tooltip: Some("Your e-mail".into()), required: Some(true), ..Default::default() };
    s.apply(id, Edit::SetFieldProps { name: "Text2".into(), props: Box::new(props) }).unwrap();
    s.apply(id, Edit::DeleteField { name: "Check Box1".into() }).unwrap();
    assert_eq!(names(&s), ["Text1", "email"]);
    s.apply(id, Edit::SetFieldValue { name: "email".into(), value: FieldValue::Text("ada@example.org".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let mut s2 = Session::new();
    let id2 = s2.open("f.pdf", None, saved, None).unwrap();
    let d = s2.get(id2).unwrap();
    assert_eq!(d.form.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Text1", "email"]);
    assert_eq!(d.form[1].value, ["ada@example.org"]);
    assert!(page_texts(&s2, id2).iter().any(|t| t.contains("ada@example.org")));
    s.undo(id).unwrap();
    s.undo(id).unwrap();
    assert_eq!(names(&s), ["Text1", "Check Box1", "email"]);
}

#[test]
fn a_new_comb_field_keeps_its_cells_and_value_after_reopening() {
    let (mut s, id) = session_with(1);
    let rect = [20.0, 230.0, 120.0, 250.0];
    let add = |cells| Edit::AddField { page: 0, rect, kind: NewField::Comb { cells }, name: Some("code".into()) };
    assert!(s.apply(id, add(0)).is_err());
    assert!(s.get(id).unwrap().form.is_empty());
    s.apply(id, add(5)).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "code".into(), value: FieldValue::Text("A1234".into()) }).unwrap();

    let bytes = s.save_bytes(id).unwrap();
    let reopened = s.open("code.pdf", None, bytes, None).unwrap();
    let [field] = s.get(reopened).unwrap().form.as_slice() else { panic!("expected one field") };
    assert_eq!(field.kind, FormFieldKind::Text);
    assert!(field.is_comb());
    assert_eq!(field.max_len, Some(5));
    assert_eq!(field.widgets[0].rect, rect);
    assert_eq!(field.value, ["A1234"]);
}

/// Setting the calculation order is one undoable edit that recalculates: values that ran too
/// early come out right at once, a script calculation included, and undo brings back the old
/// order and values together.
#[test]
fn setting_the_calculation_order_recalculates_and_undoes() {
    use form_scripts::{CalcOp, Calculate};
    let (mut s, id) = session_with(1);
    s.set_javascript(true);
    for (i, name) in ["qty", "sub", "total", "tax"].into_iter().enumerate() {
        let y = 250.0 - 40.0 * i as f64;
        let kind = NewField::Text { multiline: false };
        s.apply(id, Edit::AddField { page: 0, rect: [20.0, y, 180.0, y + 22.0], kind, name: Some(name.into()) }).unwrap();
    }
    let calculate = |name: &str, c: Calculate| Edit::SetFieldProps {
        name: name.into(),
        props: Box::new(FieldProps { calculate: Some(c), ..Default::default() }),
    };
    // Defined backwards: total, which reads sub, calculates first.
    s.apply(id, calculate("total", Calculate::Simple { op: CalcOp::Sum, fields: vec!["sub".into()] })).unwrap();
    s.apply(id, calculate("sub", Calculate::Notation("qty * 2".into()))).unwrap();
    let script = Some("event.value = this.getField(\"total\").value / 10;".to_string());
    s.apply(id, Edit::SetFieldScript { name: "tax".into(), event: "calculate".into(), script }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("5".into()) }).unwrap();
    let values = |s: &Session| {
        let form = &s.get(id).unwrap().form;
        ["sub", "total", "tax"].map(|n| form.iter().find(|f| f.name == n).and_then(|f| f.value.first().cloned()).unwrap_or_default())
    };
    assert_eq!(values(&s), ["10", "0", "0"], "total and tax ran before sub");
    let order = s.get(id).unwrap().calculation_order();
    assert_eq!(order.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["total", "sub", "tax"]);
    assert_eq!(order.fields[0].issues, [CalculationIssue::RunsTooEarly { field: "sub".into() }]);
    assert_eq!(order.fixed(), ["sub", "total", "tax"]);
    s.apply(id, Edit::SetCalculationOrder { names: order.fixed() }).unwrap();
    assert_eq!(values(&s), ["10", "10", "1"]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Set calculation order"));
    assert!(s.get(id).unwrap().calculation_order().fields.iter().all(|f| f.issues.is_empty()));
    s.undo(id).unwrap();
    assert_eq!(values(&s), ["10", "0", "0"]);
    assert_eq!(s.get(id).unwrap().calculation_order().fixed(), ["sub", "total", "tax"], "the old order is back");
    assert!(matches!(s.apply(id, Edit::SetCalculationOrder { names: vec!["qty".into()] }), Err(EditError::Form(_))));
}

/// A Calculate script that sets its own field through the field object, not `event.value`,
/// gives the field that value, text included; when it sets `event.value` as well, that wins.
#[test]
fn a_calculate_script_setting_its_own_field_object_keeps_the_value() {
    let (mut s, id) = session_with(1);
    s.set_javascript(true);
    for (i, name) in ["origin", "copy", "both"].into_iter().enumerate() {
        let y = 250.0 - 40.0 * i as f64;
        let kind = NewField::Text { multiline: false };
        s.apply(id, Edit::AddField { page: 0, rect: [20.0, y, 180.0, y + 22.0], kind, name: Some(name.into()) }).unwrap();
    }
    let script = |name: &str, js: &str| Edit::SetFieldScript { name: name.into(), event: "calculate".into(), script: Some(js.into()) };
    s.apply(id, script("copy", "var o = this.getField(\"origin\");\nthis.getField(\"copy\").value = o.value;")).unwrap();
    s.apply(id, script("both", "this.getField(\"both\").value = \"field\";\nevent.value = this.getField(\"origin\").value + \"!\";")).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "origin".into(), value: FieldValue::Text("abc".into()) }).unwrap();
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).and_then(|f| f.value.first().cloned());
    assert_eq!(value(&s, "copy").as_deref(), Some("abc"));
    assert_eq!(value(&s, "both").as_deref(), Some("abc!"), "event.value decides when the script sets both");
    s.apply(id, Edit::SetFieldValue { name: "origin".into(), value: FieldValue::Text("12".into()) }).unwrap();
    assert_eq!(value(&s, "copy").as_deref(), Some("12"));
}

/// A Calculate script that assigns `event.value` the value its field already holds keeps it, even
/// after writing another value through its field object; and a combo box a script moves to
/// another option selects that option in `/I` too.
#[test]
fn a_calculate_script_assigning_event_value_wins_and_a_combo_keeps_its_selection() {
    let (mut s, id) = session_with(1);
    s.set_javascript(true);
    s.apply(
        id,
        Edit::AddField { page: 0, rect: [20.0, 250.0, 180.0, 272.0], kind: NewField::Text { multiline: false }, name: Some("origin".into()) },
    )
    .unwrap();
    s.apply(id, Edit::AddField { page: 0, rect: [20.0, 210.0, 180.0, 232.0], kind: NewField::Text { multiline: false }, name: Some("kept".into()) })
        .unwrap();
    let kind = NewField::Combo { options: vec!["Small".into(), "Large".into()], editable: false };
    s.apply(id, Edit::AddField { page: 0, rect: [20.0, 170.0, 180.0, 192.0], kind, name: Some("size".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "size".into(), value: FieldValue::Choice(vec!["Small".into()]) }).unwrap();
    let script = |name: &str, js: &str| Edit::SetFieldScript { name: name.into(), event: "calculate".into(), script: Some(js.into()) };
    s.apply(
        id,
        script(
            "kept",
            "var v = event.value;
this.getField(\"kept\").value = \"field\";
event.value = v;",
        ),
    )
    .unwrap();
    s.apply(id, script("size", "event.value = this.getField(\"origin\").value > 5 ? \"Large\" : \"Small\";")).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "origin".into(), value: FieldValue::Text("9".into()) }).unwrap();
    assert!(s.take_js_output(id).errors.is_empty(), "both scripts ran to the end");
    let doc = s.get(id).unwrap();
    let value = |n: &str| doc.form.iter().find(|f| f.name == n).and_then(|f| f.value.first().cloned());
    assert_eq!(value("kept").as_deref(), None, "event.value, set to the field's own value, decides");
    assert_eq!(value("size").as_deref(), Some("Large"));
    let size = doc.form.iter().find(|f| f.name == "size").map(|f| f.obj).unwrap();
    let selected = doc.editor.as_ref().unwrap().cos.get(size).as_dict().and_then(|d| d.get(b"I")).cloned();
    assert_eq!(selected, Some(craft_pdf::cos::Object::Array(vec![craft_pdf::cos::Object::Int(1)])));
}

/// A dynamic XFA form's screen-only and print-only objects (`relevant`): on screen, the
/// screen-only field and draw show and the print-only ones don't; printed, the screen-only field
/// is left off and the print-only one is on paper. (Draws follow the layers' state on screen
/// when printed until printing applies the layers' print usage; other viewers read it from the
/// file.)
#[test]
fn xfa_screen_only_and_print_only_objects_show_and_print_where_the_form_says() {
    let field = |name: &str, attrs: &str| {
        format!(
            r#"<field name="{name}" w="3in" h="0.3in" {attrs}><ui><textEdit/></ui><font typeface="Arial" size="10pt"/><value><text>{name} value</text></value></field>"#
        )
    };
    let draw = |name: &str, attrs: &str| {
        format!(r#"<draw name="{name}" w="3in" h="0.3in" {attrs}><font typeface="Arial" size="10pt"/><value><text>{name} text</text></value></draw>"#)
    };
    let xdp = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form" layout="tb">
 <pageSet><pageArea name="page"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 {}{}{}{}
</subform></template></xdp:xdp>"##,
        field("screenField", r#"relevant="-print""#),
        field("paperField", r#"presence="invisible" relevant="+print""#),
        draw("screenDraw", r#"relevant="-print""#),
        draw("paperDraw", r#"presence="invisible" relevant="+print""#),
    );
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(::xfa::fixtures::shell(&xdp)), None).expect("opens");
    let screen = page_texts(&s, id).join("\n");
    assert!(screen.contains("screenField value") && screen.contains("screenDraw text"), "on screen: {screen}");
    assert!(!screen.contains("paperField value") && !screen.contains("paperDraw text"), "on screen: {screen}");
    let sheet = s.print_pdf(id, &print::Settings { pages: vec![0], ..Default::default() }).unwrap();
    let mut out = Session::new();
    let printed = out.open("print.pdf", None, Arc::new(sheet), None).unwrap();
    let paper = page_texts(&out, printed).join("\n");
    assert!(!paper.contains("screenField value"), "printed: {paper}");
    assert!(paper.contains("paperField value"), "printed: {paper}");
}

#[test]
fn headers_footers_watermarks_and_backgrounds_show_update_and_remove() {
    let (mut s, id) = session_with(2);
    let mut hf = HeaderFooter::default();
    hf.text[4] = "Page <<1>> of <<n>> · <<yyyy-mm-dd>>".into();
    s.apply(id, Edit::AddHeaderFooter { pages: vec![0, 1], settings: hf.clone(), replace: false }).unwrap();
    // The session clock is 2023-11-14.
    assert_eq!(page_texts(&s, id)[1], "Page 2\nPage 2 of 2 · 2023-11-14");
    assert_eq!(s.get(id).unwrap().marks(), [MarkKind::HeaderFooter]);
    hf.text[4] = "Draft".into();
    s.apply(id, Edit::AddHeaderFooter { pages: vec![0, 1], settings: hf, replace: true }).unwrap();
    assert_eq!(page_texts(&s, id)[0], "Page 1\nDraft");
    s.apply(
        id,
        Edit::AddWatermark { pages: vec![0], settings: Watermark { text: "SECRET".into(), ..Watermark::default() }, file: None, replace: false },
    )
    .unwrap();
    s.apply(
        id,
        Edit::AddBackground {
            pages: vec![1],
            settings: Background { color: [1.0, 0.9, 0.9], opacity: 1.0, ..Background::default() },
            replace: false,
            file: None,
        },
    )
    .unwrap();
    assert_eq!(s.get(id).unwrap().marks().len(), 3);
    assert!(page_texts(&s, id)[0].contains("SECRET"));
    s.apply(id, Edit::RemoveMarks { kind: MarkKind::HeaderFooter }).unwrap();
    s.apply(id, Edit::RemoveMarks { kind: MarkKind::Watermark }).unwrap();
    s.apply(id, Edit::RemoveMarks { kind: MarkKind::Background }).unwrap();
    assert_eq!(page_texts(&s, id), ["Page 1", "Page 2"]);
    assert!(s.get(id).unwrap().marks().is_empty());
    assert!(matches!(s.apply(id, Edit::RemoveMarks { kind: MarkKind::Watermark }), Err(EditError::Edit(_))));
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Remove background"));
}

/// Update previews its marks on the page without the ones it replaces: a yellow background
/// updated to blue isn't previewed as blue over yellow, nor a new watermark over the old one.
/// The other kinds of mark and the page's own content stay, every page is prepared at once (the
/// dialog steps through them), a document without that kind has nothing to prepare, and
/// preparing changes nothing in the document.
#[test]
fn update_previews_on_the_page_without_the_marks_it_replaces() {
    let (mut s, id) = session_with(2);
    let yellow = Background { color: [1.0, 1.0, 0.0], ..Background::default() };
    s.apply(id, Edit::AddBackground { pages: vec![0, 1], settings: yellow, replace: false, file: None }).unwrap();
    let red = Watermark { text: "SECRET".into(), color: [1.0, 0.0, 0.0], opacity: 1.0, ..Watermark::default() };
    s.apply(id, Edit::AddWatermark { pages: vec![0], settings: red, replace: false, file: None }).unwrap();
    let doc = s.get(id).unwrap();
    let (generation, dirty) = (doc.edit_generation(), doc.dirty);
    let px = |p: &render::RenderedPage, x: u32, y: u32| -> [u8; 3] { p.rgba[(((300 - y) * p.width + x) * 4) as usize..][..3].try_into().unwrap() };
    let reds = |p: &render::RenderedPage| p.rgba.as_chunks::<4>().0.iter().filter(|[r, g, b, _]| *r > 200 && *g < 80 && *b < 80).count();
    let dark = |p: &render::RenderedPage| p.rgba.as_chunks::<4>().0.iter().filter(|[r, g, b, _]| *r < 100 && *g < 100 && *b < 100).count();
    assert_eq!(pixel(&s, id, 0, 5, 5)[..3], [255, 255, 0], "the page has the yellow background");

    let mut unmarked = doc.without_marks(MarkKind::Background).unwrap().expect("the pages have a background");
    let page = unmarked.render_page(0, 1.0).unwrap();
    assert_eq!(px(&page, 5, 5), [255, 255, 255], "without the background the page is white");
    assert!(reds(&page) > 50, "the watermark stays");
    assert!(dark(&page) > 10, "the page text stays");

    let page = doc.without_marks(MarkKind::Watermark).unwrap().expect("page 1 has a watermark").render_page(0, 1.0).unwrap();
    assert_eq!(reds(&page), 0, "without the watermark");
    assert_eq!(px(&page, 5, 5), [255, 255, 0], "the background stays");

    assert_eq!(px(&unmarked.render_page(1, 1.0).unwrap(), 5, 5), [255, 255, 255], "made once, for every page: page 2 is white too");
    assert_eq!(unmarked.parser_builds(), 1, "parsed once for both pages");
    assert!(doc.without_marks(MarkKind::HeaderFooter).unwrap().is_none(), "the document has no header");
    assert!(unmarked.render_page(9, 1.0).is_err(), "no page 10");
    let doc = s.get(id).unwrap();
    assert_eq!((doc.edit_generation(), doc.dirty, doc.can_undo()), (generation, dirty, Some("Add watermark")), "the document is unchanged");
}

/// #5785: Update of one header and footer previews the page without that one alone, so a second
/// header and footer on the same page, which OK keeps, is still drawn in the preview.
#[test]
fn update_of_one_header_previews_the_page_with_the_others() {
    let (mut s, id) = session_with(2);
    let header = |text: &str, color: [f64; 3]| {
        let mut hf = ::edit::HeaderFooter { color, font_size: 24.0, ..::edit::HeaderFooter::default() };
        hf.text[1] = text.into();
        hf
    };
    let (red, blue) = (header("REDREDRED", [1.0, 0.0, 0.0]), header("BLUEBLUEBLUE", [0.0, 0.0, 1.0]));
    s.apply(id, Edit::AddHeaderFooter { pages: vec![0, 1], settings: red.clone(), replace: false }).unwrap();
    let mut footer = blue.clone();
    footer.text.swap(1, 4);
    s.apply(id, Edit::AddHeaderFooter { pages: vec![0], settings: footer.clone(), replace: false }).unwrap();
    let doc = s.get(id).unwrap();
    let generation = doc.edit_generation();
    let count = |p: &render::RenderedPage, f: fn(u8, u8, u8) -> bool| p.rgba.as_chunks::<4>().0.iter().filter(|[r, g, b, _]| f(*r, *g, *b)).count();
    let reds = |p: &render::RenderedPage| count(p, |r, g, b| r > 200 && g < 80 && b < 80);
    let blues = |p: &render::RenderedPage| count(p, |r, g, b| b > 200 && r < 80 && g < 80);

    let mut without_red = doc.without_header_footer(&red).unwrap().expect("the red header is on the pages");
    let page = without_red.render_page(0, 1.0).unwrap();
    assert_eq!(reds(&page), 0, "the header Update replaces is gone");
    assert_eq!(blues(&page), 0, "the footer added after it is drawn over the new one, so not under it");
    assert_eq!(reds(&without_red.render_page(1, 1.0).unwrap()), 0, "from every page it is on");
    // The footer OK keeps over the new header, alone.
    let mut over_red = doc.over_header_footer(&red).unwrap().expect("the blue footer is over the red header");
    let page = over_red.render_page(0, 1.0).unwrap();
    let opaque = |p: &render::RenderedPage| p.rgba.as_chunks::<4>().0.iter().filter(|[.., a]| *a > 0).count();
    assert!(blues(&page) > 20 && reds(&page) == 0, "the other header and footer on the page stays, as OK keeps it");
    assert!(opaque(&page) < page.rgba.len() / 8, "on a transparent page: the draft under it shows");
    assert_eq!(opaque(&over_red.render_page(1, 1.0).unwrap()), 0, "nothing is over it where it is alone");
    assert!(doc.over_header_footer(&footer).unwrap().is_none(), "nothing is over the newest");

    let page = doc.without_header_footer(&footer).unwrap().expect("the blue footer is on page 1").render_page(0, 1.0).unwrap();
    assert!(reds(&page) > 20 && blues(&page) == 0, "and the other way round");
    // Every header and footer goes for a page-wide replace, and a header no page records has nothing to prepare.
    let page = doc.without_marks(MarkKind::HeaderFooter).unwrap().expect("there are headers").render_page(0, 1.0).unwrap();
    assert_eq!((reds(&page), blues(&page)), (0, 0));
    assert!(doc.without_header_footer(&header("GONE", [0.0, 1.0, 0.0])).unwrap().is_none());
    assert_eq!(s.get(id).unwrap().edit_generation(), generation, "the document is unchanged");
}

#[test]
fn flattening_fill_and_sign_keeps_other_comments_fields_and_undoes() {
    let (mut s, id) = session_with(1);
    s.apply(id, fill_item(Shape::Typewriter { rect: [20.0, 200.0, 120.0, 220.0], font_size: 10.0 }, "Hello")).unwrap();
    s.apply(id, fill_item(Shape::Mark { rect: [140.0, 200.0, 160.0, 220.0], mark: FillMark::Check }, "")).unwrap();
    s.apply(id, fill_item(Shape::Signature { strokes: vec![vec![[10.0, 40.0], [40.0, 70.0], [70.0, 40.0]]] }, "")).unwrap();
    s.apply(id, fill_item(Shape::TypedSignature { rect: [90.0, 40.0, 150.0, 70.0], contours: vec![vec![[0.1, 0.2], [0.5, 0.9], [0.9, 0.2]]] }, ""))
        .unwrap();
    let img = craft_image_codecs::Image::from_u8(8, 8, craft_image_codecs::ChannelLayout::Rgba, [40u8, 60, 80, 200].repeat(64)).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let image = SignatureImage::from_bytes(&png).unwrap();
    let info = s.get(id).unwrap().info.pages[0].clone();
    s.apply(id, image.edit(0, &info, [20.0, 120.0], false, "Ada").unwrap()).unwrap();
    s.apply(id, fill_item(Shape::TextMarkup { kind: Markup::Highlight, quads: vec![[20.0, 280.0, 80.0, 280.0, 20.0, 270.0, 80.0, 270.0]] }, "keep"))
        .unwrap();
    s.apply(id, fill_item(Shape::TextBox { rect: [20.0, 150.0, 120.0, 180.0], font_size: 12.0 }, "Note")).unwrap();
    s.apply(id, Edit::AddField { page: 0, rect: [20.0, 230.0, 120.0, 250.0], kind: NewField::Text { multiline: false }, name: Some("email".into()) })
        .unwrap();

    s.apply(id, Edit::FlattenFillSign).unwrap();
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Flatten Fill & Sign"));
    assert_eq!(comment_text(&s, id), ["Note", "keep"]);
    assert_eq!(s.get(id).unwrap().form.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["email"]);
    s.undo(id).unwrap();
    assert!(comment_text(&s, id).contains(&"Hello".to_string()), "undo restores the typewriter");

    s.apply(id, Edit::FlattenFillSign).unwrap();
    let saved = s.save_bytes(id).unwrap();
    s.mark_saved(id, saved.clone(), None).unwrap();
    let mut again = Session::new();
    let id2 = again.open("saved.pdf", None, saved, None).unwrap();
    assert_eq!(comment_text(&again, id2), ["Note", "keep"]);
    assert_eq!(again.get(id2).unwrap().form.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["email"]);
}

#[test]
fn reading_colors_set_and_invalidated() {
    let (mut s, id) = session_with(1);
    // Every open document holds a value; the default is Off.
    assert_eq!(s.reading_colors(id), Some(ReadingColors::default()));
    assert!(s.set_reading_colors(id, ReadingColors::WHITE_ON_BLACK));
    assert_eq!(s.reading_colors(id), Some(ReadingColors::WHITE_ON_BLACK));
    assert!(!s.set_reading_colors(id, ReadingColors::WHITE_ON_BLACK), "unchanged");
    assert!(s.set_reading_colors(id, ReadingColors::default()), "back to Off");
    assert_eq!(s.reading_colors(id), Some(ReadingColors::default()));
    // No such document.
    assert_eq!(s.reading_colors(DocId(u64::MAX)), None);
    assert!(!s.set_reading_colors(DocId(u64::MAX), ReadingColors::WHITE_ON_BLACK));
}

#[test]
fn several_trust_changes_revalidate_the_open_documents_once() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let cert = sign::pkcs12::open(&p12, "test").unwrap().certificate;
    let mut s = Session::default();
    // Each setter changes one thing and revalidates.
    s.set_trusted_certificates(vec![cert.clone()]);
    s.set_trusted_certificates(Vec::new());
    assert_eq!(s.revalidations, 2);
    // One `update_trust` changes any number of things and revalidates once.
    let list = sign::trust::TrustList::from_bytes("Test list", &cert.raw).unwrap();
    s.update_trust(|trust| {
        trust.certs = vec![cert.clone()];
        trust.add_list(list.clone());
    });
    assert_eq!(s.revalidations, 3);
    assert_eq!((s.trusted_certificates().len(), s.trust_lists().len()), (1, 1));
    // A list loaded again under its name replaces itself; removing it by that name takes it back.
    s.add_trust_list(list);
    assert_eq!(s.trust_lists().len(), 1);
    s.remove_trust_list("Test list");
    assert!(s.trust_lists().is_empty());
    assert_eq!(s.revalidations, 5);
}

#[test]
fn validated_signatures_without_layers_keep_their_appearance() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let digital_id = sign::pkcs12::open(&p12, "test").unwrap();
    // After the test certificate's start date (2026-10-02).
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("fixture.pdf", None, Arc::new(fixture(1)), None).unwrap();
    let opts = SignOptions { page: 0, rect: Some([20.0, 20.0, 180.0, 60.0]), ..SignOptions::default() };
    let signed = s.sign(id, &digital_id, opts).unwrap();
    s.mark_signed(id, signed, None).unwrap();
    s.set_trusted_certificates(vec![digital_id.certificate.clone()]);
    let doc = s.get(id).unwrap();
    let sig = &doc.signatures[0];
    assert_eq!(sig.status, SignatureStatus::Valid);
    // Our own flat appearance has no validation layers: nothing is substituted, and
    // the display copy carries no generated caption.
    let display = doc.display.clone();
    assert!(!display.windows(b"Signature valid".len()).any(|w| w == b"Signature valid"));
    // With nothing to draw, the display copy aliases the file exactly as before.
    assert!(Arc::ptr_eq(&doc.display, &doc.bytes));
}

#[test]
fn named_layers_show_beside_fields_the_viewer_draws() {
    // A text field without an appearance makes the display copy for its own sake; the
    // signature's state is drawn into that same copy.
    use craft_pdf::cos::{Lexer, ObjRef, Object};
    let (signer, anchor) = test_identity();
    let mut cos = craft_pdf::cos::Document::open(Arc::new(named_layer_signable_fixture())).unwrap();
    let field = cos.add(
        Lexer::new(
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (Test Signer) /DA (/F1 12 Tf 0 g) /Rect [20 20 380 40] /F 4 /P 3 0 R >>",
            0,
        )
        .object()
        .unwrap(),
    );
    let both = Object::Array(vec![Object::Ref(ObjRef::new(4, 0)), Object::Ref(field)]);
    cos.update_dict(ObjRef::new(3, 0), |page| page.set(b"Annots".to_vec(), both.clone())).unwrap();
    let resources = Lexer::new(b"<< /Font << /F1 13 0 R >> >>", 0).object().unwrap();
    cos.update_dict(ObjRef::new(5, 0), |form| {
        form.set(b"Fields".to_vec(), both);
        form.set(b"DR".to_vec(), resources);
    })
    .unwrap();
    let signed = Arc::new(sign_prepared(&mut cos, &signer, "D:20261002120000+01'00'"));
    let mut s = Session::new().with_clock(|| 1_800_000_000);
    let id = s.open("filled.pdf", None, signed, None).unwrap();
    s.set_trusted_certificates(vec![anchor]);
    let shown = craft_pdf::cos::Document::open(s.get(id).unwrap().display.clone()).unwrap();
    assert!(shown.get(field).as_dict().is_some_and(|d| d.contains(b"AP")), "the field's appearance is in the same copy");
    assert!(s.get(id).unwrap().signatures[0].verdict_shown);
    let green = pixels_near(&displayed_pixels(&s, id), VALID_GREEN);
    assert!(green > 500, "{green} green pixels");
}

/// AcroForm field scripts validate, calculate and format through edits, and a button script's
/// changes, messages and requests come back.
#[test]
fn form_javascript_validates_calculates_and_formats() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) }).unwrap();
    assert_eq!(value(&s, "total"), ["10"], "calculated by the script");
    assert!(page_texts(&s, id)[0].contains("USD 10.00"), "{:?}", page_texts(&s, id));
    let out = s.take_js_output(id);
    assert!(out.console.contains(&"times".to_string()), "{out:?}");

    let err = s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("500".into()) }).unwrap_err();
    assert_eq!(err.to_string(), "At most 100");
    assert_eq!(value(&s, "qty"), ["4"]);

    // A button script changes fields in one undoable step, and asks for a page.
    let o =
        s.run_javascript(id, "getField('price').value = 3; getField('total').readonly = true; app.alert('Done'); this.print();", Some("go")).unwrap();
    assert_eq!(o.alerts, [crate::js::Message::plain("Done")]);
    assert_eq!(o.requests, [js::Request::Print]);
    assert_eq!(value(&s, "total"), ["12"], "recalculated after the change");
    assert!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().read_only());
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));

    s.apply(id, Edit::InsertBlankPage { at: 1, width: 200.0, height: 300.0 }).unwrap();
    s.apply(id, Edit::DuplicateField { name: "go".into(), pages: vec![1] }).unwrap();
    let props = Box::new(FieldProps { caption: Some((0, "Continue".into())), ..Default::default() });
    s.apply(id, Edit::SetFieldProps { name: "go".into(), props }).unwrap();
    s.apply(id, Edit::SetFieldProps { name: "go".into(), props: Box::new(FieldProps { caption: Some((1, "Old".into())), ..Default::default() }) })
        .unwrap();
    let caption =
        s.run_javascript(id, "getField('go').buttonSetCaption('Continue'); event.value = getField('go').buttonGetCaption();", Some("go")).unwrap();
    assert_eq!(caption.error, None);
    assert_eq!(caption.result.as_deref(), Some("Continue"));
    assert_eq!(
        s.get(id).unwrap().form.iter().find(|f| f.name == "go").map(|f| f.widgets.iter().map(|w| w.caption.as_deref()).collect::<Vec<_>>()),
        Some(vec![Some("Continue"), Some("Continue")]),
        "setting a caption already shown by the first widget updates every widget",
    );
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));
    s.undo(id).unwrap();
    assert_eq!(
        s.get(id).unwrap().form.iter().find(|f| f.name == "go").and_then(|f| f.widgets.first()).and_then(|w| w.caption.as_deref()),
        Some("Continue"),
        "undo keeps the first widget's original caption",
    );
    assert_eq!(
        s.get(id).unwrap().form.iter().find(|f| f.name == "go").and_then(|f| f.widgets.get(1)).and_then(|w| w.caption.as_deref()),
        Some("Old"),
        "undo restores the second widget's original caption",
    );
    s.redo(id).unwrap();
    assert_eq!(
        s.get(id).unwrap().form.iter().find(|f| f.name == "go").and_then(|f| f.widgets.first()).and_then(|w| w.caption.as_deref()),
        Some("Continue")
    );
    assert_eq!(
        s.get(id).unwrap().form.iter().find(|f| f.name == "go").and_then(|f| f.widgets.get(1)).and_then(|w| w.caption.as_deref()),
        Some("Continue")
    );

    // JavaScript off: scripts don't run.
    s.set_javascript(false);
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("500".into()) }).unwrap();
    assert_eq!(value(&s, "total"), ["12"]);
    assert!(s.run_javascript(id, "1", None).is_err());
}

#[test]
fn javascript_field_colours_persist_and_undo_without_changing_other_appearance_properties() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    s.apply(
        id,
        Edit::SetFieldProps {
            name: "price".into(),
            props: Box::new(FieldProps {
                appearance: Some(::forms::LookPatch {
                    border: Some(Some([0.1, 0.2, 0.3])),
                    font: Some(::forms::FieldFont::Courier),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        },
    )
    .unwrap();
    let before = s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().value.clone();
    let out = s.run_javascript(id, "var f = getField('price'); f.fillColor = color.red; f.textColor = color.blue;", None).unwrap();
    assert_eq!(out.error, None);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));

    let inspect = |bytes: Arc<Vec<u8>>| {
        let doc = craft_pdf::cos::Document::open(bytes).unwrap();
        let f = ::forms::fields(&doc).into_iter().find(|f| f.name == "price").unwrap();
        let look = ::forms::look(&doc, &f);
        assert_eq!(look.fill, Some([1.0, 0.0, 0.0]));
        assert_eq!(look.text, [0.0, 0.0, 1.0]);
        assert_eq!(look.border, Some([0.1, 0.2, 0.3]));
        assert_eq!(look.font, ::forms::FieldFont::Courier);
        assert_eq!(f.value, before);
    };
    inspect(s.save_bytes(id).unwrap());
    s.undo(id).unwrap();
    let undone = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let f = ::forms::fields(&undone).into_iter().find(|f| f.name == "price").unwrap();
    assert_eq!(::forms::look(&undone, &f).fill, None);
    s.redo(id).unwrap();
    inspect(s.save_bytes(id).unwrap());

    let reopened = s.open("saved.pdf", None, s.save_bytes(id).unwrap(), None).unwrap();
    let reopened_doc = craft_pdf::cos::Document::open(s.save_bytes(reopened).unwrap()).unwrap();
    let f = ::forms::fields(&reopened_doc).into_iter().find(|f| f.name == "price").unwrap();
    assert_eq!(::forms::look(&reopened_doc, &f).fill, Some([1.0, 0.0, 0.0]));
    assert_eq!(::forms::look(&reopened_doc, &f).text, [0.0, 0.0, 1.0]);
}

#[test]
fn javascript_invalid_field_colour_array_is_refused_without_partial_changes() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let before = s.save_bytes(id).unwrap();
    let err = s.run_javascript(id, "var f = getField('price'); f.value = '9'; f.fillColor = ['RGB', 2, 0, 0];", None).unwrap_err();
    assert!(err.to_string().contains("finite components between 0 and 1"), "{err}");
    assert_eq!(s.save_bytes(id).unwrap(), before, "a refused script changes nothing");
}

#[test]
fn javascript_field_colours_respect_document_fill_permissions() {
    let mut plain = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
    plain
        .set_encryption_legacy(&craft_pdf::cos::NewEncryption {
            algorithm: craft_pdf::cos::Algorithm::Aes256,
            user_password: "",
            owner_password: "owner",
            permissions: 0,
            encrypt_metadata: true,
            seed: [7; 32],
        })
        .unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&plain, &Default::default()).unwrap());
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("locked.pdf", None, bytes, None).unwrap();
    assert!(!s.get(id).unwrap().allows_form_filling());
    assert_eq!(
        s.run_javascript(id, "getField('price').fillColor = color.red;", None).unwrap_err(),
        EditError::NotPermitted("filling in form fields")
    );
    assert!(!s.get(id).unwrap().dirty);
}

#[test]
/// Synchronous calculation exposes pending values immediately and persists the invocation as one undo transaction.
fn calculate_now_updates_live_fields_in_one_undo_step() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("calculate-now.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let value = |s: &Session, name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
    let before_price = value(&s, "price");
    let before_qty = value(&s, "qty");
    let out = s
        .run_javascript(
            id,
            "getField('price').value = 3; getField('qty').value = 2; calculateNow(); var seen = getField('total').value; console.println(seen);",
            Some("go"),
        )
        .unwrap();
    assert!(out.console.iter().any(|line| line == "6"), "next statement sees calculation result: {out:?}");
    let total = s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value.clone();
    assert_eq!(total, ["6"]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));
    s.undo(id).unwrap();
    assert_eq!(value(&s, "price"), before_price);
    assert_eq!(value(&s, "qty"), before_qty);
    assert!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value.is_empty());
    s.redo(id).unwrap();
    assert_eq!(value(&s, "price"), ["3"]);
    assert_eq!(value(&s, "qty"), ["2"]);
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value, ["6"]);
    let bytes = s.save_bytes(id).unwrap();
    let reopened = s.open("reopened.pdf", None, bytes, None).unwrap();
    assert_eq!(s.get(reopened).unwrap().form.iter().find(|f| f.name == "total").unwrap().value, ["6"]);
}

#[test]
fn calculate_now_in_a_document_script_helper_gets_the_calculation_list() {
    let helpers = "function times\\(a, b\\) { return a * b; } function recalc\\(\\) { calculateNow\\(\\); }";
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    session.set_javascript(true);
    let id = session.open("calculate-helper.pdf", None, Arc::new(scripted_form_with(helpers)), None).unwrap();
    let out = session
        .run_javascript(id, "getField('price').value = 3; getField('qty').value = 2; recalc(); console.println(getField('total').value);", None)
        .unwrap();

    assert!(out.error.is_none(), "{out:?}");
    assert!(out.console.iter().any(|line| line == "6"), "the document helper recalculated total: {out:?}");
}

#[test]
/// Respect explicit calculation order, restore the outer event and stop recursive calculation requests.
fn calculate_now_uses_calculation_order_and_bounds_recursion() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("calculate-chain.pdf", None, Arc::new(scripted_form()), None).unwrap();
    for (name, script) in
        [("qty", "event.value = Number(getField('price').value) + 1;"), ("total", "event.value = Number(getField('qty').value) * 2;")]
    {
        s.apply(id, Edit::SetFieldScript { name: name.into(), event: "calculate".into(), script: Some(script.into()) }).unwrap();
    }
    s.apply(id, Edit::SetCalculationOrder { names: vec!["qty".into(), "total".into()] }).unwrap();
    let out = s.run_javascript(id, "getField('price').value = 3; calculateNow(); console.println(getField('total').value);", None).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert!(out.console.iter().any(|line| line == "8"), "{out:?}");

    s.set_javascript(false); // Installing scripts must not change the 4/8 starting values.
    for (name, script) in
        [("qty", "event.value = Number(getField('total').value) + 1;"), ("total", "event.value = Number(getField('qty').value) + 1;")]
    {
        s.apply(id, Edit::SetFieldScript { name: name.into(), event: "calculate".into(), script: Some(script.into()) }).unwrap();
    }
    s.set_javascript(true);
    let starting = |name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
    assert_eq!(starting("qty"), ["4"]);
    assert_eq!(starting("total"), ["8"]);
    let cyclic =
        s.run_javascript(id, "calculateNow(); console.println(getField('qty').value); console.println(getField('total').value);", None).unwrap();
    assert!(cyclic.error.is_none(), "a cyclic calculation runs once in order: {cyclic:?}");
    let field = |name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
    assert_eq!(cyclic.console, ["9", "10"], "the explicit ordered pass runs exactly once");
    // Applying the value delta invokes the existing automatic form-recalculation pass.
    assert_eq!(field("qty"), ["11"]);
    assert_eq!(field("total"), ["12"]);

    // A calculate script that calls calculateNow() itself (forms made in Acrobat do) joins the
    // pass under way instead of starting another, so it neither recurses nor is refused.
    let recursive =
        Edit::SetFieldScript { name: "total".into(), event: "calculate".into(), script: Some("calculateNow(); event.value = 12;".into()) };
    s.apply(id, recursive).unwrap();
    let out = s.run_javascript(id, "calculateNow(); console.println(getField('total').value);", None).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert_eq!(out.console, ["12"]);
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value, ["12"]);
    s.set_javascript(false);
    assert!(s.run_javascript(id, "calculateNow();", None).is_err());
    s.set_javascript(true);
    assert!(s.run_javascript(id, "1 + 1", None).unwrap().error.is_none());
}

#[test]
fn calculation_order_cache_tracks_script_edits_in_a_batch() {
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    session.set_javascript(true);
    let id = session.open("calculate-batch.pdf", None, Arc::new(scripted_form()), None).unwrap();
    session
        .apply(
            id,
            Edit::Batch {
                label: "Set calculations".into(),
                edits: vec![
                    Edit::SetFieldScript {
                        name: "qty".into(),
                        event: "calculate".into(),
                        script: Some("event.value = Number(getField('price').value) + 1;".into()),
                    },
                    Edit::SetFieldScript {
                        name: "total".into(),
                        event: "calculate".into(),
                        script: Some("event.value = Number(getField('qty').value) * 2;".into()),
                    },
                    Edit::SetCalculationOrder { names: vec!["qty".into(), "total".into()] },
                    Edit::SetFieldValue { name: "price".into(), value: FieldValue::Text("3".into()) },
                ],
            },
        )
        .unwrap();
    let total = session.get(id).unwrap().form.iter().find(|field| field.name == "total").unwrap().value.clone();
    assert_eq!(total, ["8"]);
}

#[test]
fn calculation_order_cache_tracks_field_property_edits_in_a_batch() {
    use form_scripts::{CalcOp, Calculate};

    let mut session = Session::new().with_clock(|| 1_700_000_000);
    session.set_javascript(true);
    let id = session.open("calculate-props-batch.pdf", None, Arc::new(scripted_form()), None).unwrap();
    session
        .apply(
            id,
            Edit::Batch {
                label: "Change calculation".into(),
                edits: vec![
                    Edit::SetFieldScript {
                        name: "qty".into(),
                        event: "format".into(),
                        script: Some("calculateNow(); console.println(getField('total').value);".into()),
                    },
                    Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("3".into()) },
                    Edit::SetFieldProps {
                        name: "total".into(),
                        props: Box::new(FieldProps {
                            calculate: Some(Calculate::Simple { op: CalcOp::Sum, fields: vec!["qty".into()] }),
                            ..FieldProps::default()
                        }),
                    },
                    Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) },
                ],
            },
        )
        .unwrap();

    let total = session.get(id).unwrap().form.iter().find(|field| field.name == "total").unwrap().value.clone();
    assert_eq!(total, ["4"]);
    let output = session.take_js_output(id);
    assert!(output.console.iter().any(|line| line == "4"), "calculateNow observed the refreshed Sum: {output:?}");
}

#[test]
fn calculation_order_cache_refreshes_after_inserting_pages() {
    use ::forms::{FieldEvent, Scripts};

    let mut doc = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
    ::forms::set_value(&mut doc, "qty", &FieldValue::Text("3".into())).unwrap();
    let fields = ::forms::fields(&doc);
    let qty = fields.iter().find(|field| field.name == "qty").unwrap();
    let mut js = crate::js::JsRunner::new(&doc, "destination.pdf", false);
    js.run(FieldEvent::Format, "calculateNow();", qty, "", &fields, &doc);

    let source = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /CO [4 0 R] >> >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Annots [4 0 R] >>")
        .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (importedTotal) /Rect [20 200 180 220] /V (0) /AA << /C << /S /JavaScript /JS (event.value = 9; console.println('inserted field calculated');) >> >> >>")
        .build();
    let mut cx = EditCtx::new(None, 0);
    cx.js = Some(js);
    run_edit(
        &mut doc,
        &Edit::InsertPagesFrom {
            name: "source.pdf".into(),
            bytes: Arc::new(source),
            pages: None,
            at: 1,
            field_conflicts: organize::FieldConflicts::Rename,
        },
        &mut cx,
    )
    .unwrap();

    let fields = ::forms::fields(&doc);
    let qty = fields.iter().find(|field| field.name == "qty").unwrap();
    let js = cx.js.as_mut().unwrap();
    let result = js.run(FieldEvent::Format, "calculateNow();", qty, "", &fields, &doc);
    assert!(
        result.changes.iter().any(|change| {
            change.name == "importedTotal" && change.value.as_ref().is_some_and(|value| value.len() == 1 && value.first().is_some_and(|v| v == "9"))
        }),
        "imported calculation result: {:?}",
        result.changes
    );
    assert!(js.output.console.iter().any(|line| line == "inserted field calculated"), "{:#?}", js.output);
}

#[test]
fn javascript_field_rect_moves_first_widget_and_undoes() {
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("rect.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let initial = s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().widgets[0].rect;
    s.run_javascript(id, "getField('price').rect = [30, 60, 130, 40];", Some("go")).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().widgets[0].rect, [30.0, 40.0, 130.0, 60.0]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().widgets[0].rect, initial);
    s.redo(id).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().widgets[0].rect, [30.0, 40.0, 130.0, 60.0]);
}

/// XFA forms check `xfa_installed` and `xfa_version` in a document script that runs before
/// each of their scripts, and alert when either is missing.
#[test]
fn scripts_in_an_xfa_form_see_the_xfa_plugin_installed() {
    let check = "typeof xfa_installed + ' ' + typeof xfa_version + ' ' + xfa_version";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let xfa = s.open("form.pdf", None, Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::template(3))), None).unwrap();
    let o = s.run_javascript(xfa, check, None).unwrap();
    assert_eq!((o.error, o.result.as_deref()), (None, Some("boolean number 3.5")));
    let plain = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let o = s.run_javascript(plain, check, None).unwrap();
    assert_eq!((o.error, o.result.as_deref()), (None, Some("undefined number 3.5")));
}

/// #3940: a document-level script that defines the helper and then calls a method Skaf lacks
/// (an Acrobat form copying a button icon at open) left every calculated field blank. The
/// helper stays defined, the form calculates, and the error is reported once.
#[test]
fn a_document_script_that_throws_still_lets_the_form_calculate() {
    let helpers = "function times\\(a, b\\) { return a * b; } this.getField\\('go'\\).missingTestMethod\\(\\);";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form_with(helpers)), None).unwrap();
    let initial = s.take_js_output(id);
    assert_eq!(initial.doc_errors.len(), 1, "the initializer error is reported at open");
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) }).unwrap();
    let total = s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value.clone();
    assert_eq!(total, ["10"], "calculated through the helper the failing script defined");
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "the initializer is not replayed: {out:?}");
    // The console runs too, without replaying the failed initializer.
    let o = s.run_javascript(id, "times(2, 3)", None).unwrap();
    assert_eq!((o.error, o.result.as_deref(), o.doc_errors.len()), (None, Some("6"), 0));
}

/// A looping initializer is reported once and later initializers and field events still run.
#[test]
fn a_document_script_at_the_vm_limit_does_not_block_field_edits() {
    let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form_with(r"while \(true\) {}"))).unwrap();
    ::forms::set_document_script(&mut cos, "later", Some("function times(a, b) { return a * b; }")).unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap());
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, bytes, None).unwrap();
    let initial = s.take_js_output(id);
    assert_eq!(initial.doc_errors.len(), 1, "{initial:?}");
    assert!(initial.doc_errors[0].contains("RuntimeLimitError"), "{initial:?}");

    for (qty, total) in [("4", "10"), ("6", "15")] {
        s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text(qty.into()) }).unwrap();
        assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value, [total]);
        let out = s.take_js_output(id);
        assert!(out.errors.is_empty() && out.doc_errors.is_empty(), "{out:?}");
    }
}

#[test]
fn active_xfa_does_not_run_pdf_container_scripts_but_keeps_requested_alerts() {
    let template = ::xfa::fixtures::scripted_template().replace(
        r#"xfa.host.messageBox("Hello " + qty.rawValue);"#,
        r#"xfa.host.messageBox("Hello " + qty.rawValue); xfa.host.print(1, "0", "0", 0, 0, 0, 0, 0);"#,
    );
    let mut cos = craft_pdf::cos::Document::open(Arc::new(::xfa::fixtures::shell(&template))).unwrap();
    let fallback = "app.alert('This PDF form requires a newer version of Adobe Acrobat');";
    ::forms::set_document_script(&mut cos, "viewerFallback", Some(fallback)).unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap());
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("xfa.pdf", None, bytes, None).unwrap();
    assert!(s.get(id).unwrap().xfa.is_some());
    assert!(s.take_js_output(id).alerts.is_empty());
    let out = s.run_javascript(id, "app.alert('Console message');", None).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert_eq!(out.alerts, [js::Message::plain("Console message")]);
    assert_eq!(s.get(id).unwrap().document_scripts(), [("viewerFallback".into(), fallback.into())]);
    let out = s.run_javascript(id, "", Some("hello")).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert_eq!(out.alerts, [js::Message::plain("Hello 2")]);
    assert_eq!(out.requests, [js::Request::Print]);
    // The same context rule applies to format/validate/calculate through JsRunner.
    s.apply(id, Edit::SetFieldScript { name: "qty".into(), event: "validate".into(), script: Some("app.alert('Field message');".into()) }).unwrap();
    s.take_js_output(id);
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("3".into()) }).unwrap();
    assert_eq!(s.take_js_output(id).alerts, [js::Message::plain("Field message")]);
    // Saved XFA keeps its container scripts for inspection, but does not execute them.
    let saved = s.get(id).unwrap().bytes.clone();
    let reopened = s.open("saved.pdf", None, saved, None).unwrap();
    assert!(s.run_javascript(reopened, "", None).unwrap().alerts.is_empty());
    // Making the form static restores the ordinary PDF context; undo restores XFA's.
    s.apply(id, Edit::XfaToStatic).unwrap();
    assert_eq!(s.run_javascript(id, "", None).unwrap().alerts.len(), 1);
    s.undo(id).unwrap();
    assert!(s.run_javascript(id, "", None).unwrap().alerts.is_empty());
}

#[test]
fn take_js_errors_reports_a_document_scripts_error_again_on_the_next_edit() {
    let helpers = "function times\\(a, b\\) { return a * b; } this.getField\\('go'\\).missingTestMethod\\(\\);";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form_with(helpers)), None).unwrap();
    assert_eq!(s.take_js_errors(id).len(), 1, "the document script fails at open");
    // The document scripts run again when the script list changes, which each pass does.
    for qty in ["4", "5"] {
        let script = format!("/* {qty} */ function times(a, b) {{ return a * b; }} this.getField('go').missingTestMethod();");
        s.apply(id, Edit::SetDocumentScript { name: "helpers".into(), script: Some(script) }).unwrap();
        s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text(qty.into()) }).unwrap();
        let errors = s.take_js_errors(id);
        assert_eq!(errors.len(), 1, "qty {qty}: {errors:?}");
        assert!(errors[0].starts_with("document script 1: TypeError"), "qty {qty}: {errors:?}");
    }
}

#[test]
fn active_xfa_without_template_scripts_does_not_initialize_pdf_fallback_scripts() {
    let template = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb"><pageSet><pageArea name="page">
<contentArea x="36pt" y="36pt" w="540pt" h="720pt"/><medium short="612pt" long="792pt"/>
</pageArea></pageSet><field name="text" w="200pt" h="30pt"><ui><textEdit/></ui></field></subform></template>"#;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("no-scripts.pdf", None, Arc::new(::xfa::fixtures::shell(template)), None).unwrap();
    assert!(s.get(id).unwrap().xfa.is_some());
    assert!(s.get(id).unwrap().xfa_template.is_none());
    s.apply(id, Edit::SetDocumentScript { name: "fallback".into(), script: Some("throw new Error('PDF fallback ran');".into()) }).unwrap();
    let out = s.run_javascript(id, "app.alert('Console message');", None).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert_eq!(out.alerts, [js::Message::plain("Console message")]);
}

#[test]
fn inactive_xfa_and_ordinary_pdfs_keep_document_helpers_and_alerts() {
    for bytes in [
        fixture(1),
        ::xfa::fixtures::static_shell("<form1><page1><name>Test</name></page1></form1>"),
        ::xfa::fixtures::shell(&::xfa::fixtures::scripted_template()),
    ] {
        let mut cos = craft_pdf::cos::Document::open(Arc::new(bytes)).unwrap();
        ::forms::set_document_script(&mut cos, "helper", Some("function twice(n) { return n * 2; } app.alert('PDF message');")).unwrap();
        // The raw dynamic shell has not been laid out: XFA's presence alone is not enough.
        let runner = js::JsRunner::new(&cos, "control.pdf", false);
        let out = ::js::run("twice(3)", &::js::Event::doc("Console"), &runner.doc, &[], &runner.doc_scripts, Default::default());
        assert!(out.error.is_none(), "{out:?}");
        assert_eq!(out.result.as_deref(), Some("6"));
        assert_eq!(out.alerts, [js::Message::plain("PDF message")]);
    }
}

#[test]
fn automatic_field_scripts_cannot_print() {
    use ::forms::{FieldEvent, Scripts};
    let cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
    let fields = ::forms::fields(&cos);
    let target = fields.iter().find(|f| f.name == "qty").unwrap();
    for event in [FieldEvent::Keystroke, FieldEvent::Validate, FieldEvent::Calculate, FieldEvent::Format] {
        let mut runner = js::JsRunner::new(&cos, "order.pdf", false);
        let result = runner.run(
            event,
            "console.println('before'); this.print(); app.execMenuItem('SaveAs'); app.execMenuItem('ShowHideFileAttachment'); \
             this.pageNum = 0; this.print(); app.alert('ok'); event.value = '4';",
            target,
            "2",
            &fields,
            &cos,
        );
        assert!(result.rc, "{event:?}: {result:?}");
        assert_eq!(result.value, "4");
        assert_eq!(runner.output.requests, [js::Request::GoToPage(0)], "{event:?}: {:?}", runner.output);
        assert_eq!(runner.output.alerts, [js::Message::plain("ok")]);
        assert!(runner.output.console.contains(&"before".to_string()));
        assert!(runner.output.console.iter().any(|line| line.contains("Print") && line.contains("ignored")), "{:?}", runner.output);
        assert_eq!(runner.output.console.iter().filter(|line| line.contains("only a button may")).count(), 2, "{:?}", runner.output);
        assert!(runner.output.errors.is_empty());

        runner.output = js::JsOutput::default();
        runner.run(event, "this.print(); throw new Error('broken script');", target, "2", &fields, &cos);
        assert!(runner.output.requests.is_empty(), "{event:?}: {:?}", runner.output);
        assert!(runner.output.errors.iter().any(|e| e.contains("broken script")));
    }
}

#[test]
fn form_calculations_cannot_print_but_buttons_and_console_can() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    s.apply(
        id,
        Edit::SetFieldScript {
            name: "total".into(),
            event: "calculate".into(),
            script: Some("this.print(); event.value = times(getField('price').value, getField('qty').value);".into()),
        },
    )
    .unwrap();
    s.take_js_output(id);
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.requests.is_empty(), "{out:?}");
    assert!(out.console.iter().any(|line| line.contains("Print") && line.contains("ignored")), "{out:?}");
    assert!(out.errors.is_empty(), "{out:?}");
    assert!(page_texts(&s, id)[0].contains("USD 10.00"));

    for (target, qty, formatted) in [(Some("go"), 6, "USD 15.00"), (None, 8, "USD 20.00")] {
        let out = s.run_javascript(id, &format!("getField('qty').value = {qty}; this.print();"), target).unwrap();
        assert_eq!(out.requests, [js::Request::Print]);
        let automatic = s.take_js_output(id);
        assert!(automatic.requests.is_empty(), "{automatic:?}");
        assert!(automatic.console.iter().any(|line| line.contains("Print") && line.contains("ignored")), "{automatic:?}");
        assert!(automatic.errors.is_empty(), "{automatic:?}");
        assert!(page_texts(&s, id)[0].contains(formatted));
    }
}

#[test]
fn edit_history_does_not_replay_field_script_side_effects() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let value = |s: &Session, name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
    let initial_qty = value(&s, "qty");
    let initial_total = value(&s, "total");
    assert!(s.take_js_output(id).is_empty());

    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) }).unwrap();
    assert_eq!(value(&s, "qty"), ["4"]);
    assert_eq!(value(&s, "total"), ["10"]);
    let output = s.take_js_output(id);
    assert!(output.console.contains(&"times".to_string()), "{output:?}");
    assert_eq!(output.console.iter().filter(|line| *line == "times").count(), 1, "{output:?}");

    s.apply(id, Edit::SetInfo { key: "Title".into(), value: "Report".into() }).unwrap();
    assert!(s.take_js_output(id).is_empty(), "a metadata edit does not rerun field scripts");

    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().info.title, None);
    assert_eq!(value(&s, "qty"), ["4"]);
    assert!(s.take_js_output(id).is_empty(), "undoing metadata does not rerun field scripts");

    s.redo(id).unwrap();
    assert_eq!(s.get(id).unwrap().info.title.as_deref(), Some("Report"));
    assert_eq!(value(&s, "qty"), ["4"]);
    assert!(s.take_js_output(id).is_empty(), "redoing metadata does not rerun field scripts");

    s.undo(id).unwrap();
    s.undo(id).unwrap();
    assert_eq!(value(&s, "qty"), initial_qty);
    assert_eq!(value(&s, "total"), initial_total);
    assert!(s.take_js_output(id).is_empty(), "undoing the scripted edit does not replay its side effect");

    s.redo(id).unwrap();
    assert_eq!(value(&s, "qty"), ["4"]);
    assert_eq!(value(&s, "total"), ["10"]);
    assert!(s.take_js_output(id).is_empty(), "redoing the scripted edit restores its snapshot without replay");
}

#[test]
fn detecting_fields_on_a_printed_form() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let text = s.create_from_text("t", "Name: ______________________\n\nEmail address: ____________________\n\nPlain text without blanks.").unwrap();
    let id = s.open("paper.pdf", None, text, None).unwrap();
    let found = s.detect_fields(id, &[]);
    let names: Vec<&str> = found.iter().map(|(_, c)| c.name.as_str()).collect();
    assert_eq!(names, ["Name", "Email address"], "{found:?}");
    let added = s.auto_detect_fields(id, &[]).unwrap();
    assert_eq!(added, ["Name", "Email address"]);
    let d = s.get(id).unwrap();
    assert_eq!(d.form.len(), 2);
    assert_eq!(d.can_undo(), Some("Detect form fields"));
    // The field sits on the blank: right of the label, at its height.
    let f = &d.form[0];
    assert!(f.widgets[0].rect[0] > 72.0 + 20.0, "{:?}", f.widgets[0].rect);
    assert!(s.detect_fields(id, &[]).is_empty(), "nothing left to detect");

    // #2943: a "label, box, label, box" line names each check box after the label before it.
    let labels_pdf = paper_form_with(
        595,
        842,
        "BT /F1 10 Tf 100 534 Td (Monsieur) Tj ET 146 532 11 10 re S BT /F1 10 Tf 180 534 Td (Madame) Tj ET 222 532 11 10 re S",
    );
    let labels_id = s.open("labels.pdf", None, Arc::new(labels_pdf), None).unwrap();
    let found = s.detect_fields(labels_id, &[]);
    let names: Vec<&str> = found.iter().map(|(_, c)| c.name.as_str()).collect();
    assert_eq!(names, ["Monsieur", "Madame"], "{found:?}");
}

#[test]
fn field_detection_worker_uses_current_fields_without_editing_the_document() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let bytes = s.create_from_text("t", "Name: ______________________\n\nEmail address: ____________________").unwrap();
    let id = s.open("paper.pdf", None, bytes, None).unwrap();
    let existing = &s.detect_fields(id, &[0])[0].1;
    let kind = NewField::Text { multiline: false };
    s.apply(id, Edit::AddField { page: 0, rect: existing.rect, kind, name: Some(existing.name.clone()) }).unwrap();

    let job = s.field_detection_job(id, 0).unwrap();
    let generation = s.get(id).unwrap().edit_generation();
    let edits = std::thread::spawn(job).join().unwrap().unwrap();
    assert_eq!(s.get(id).unwrap().edit_generation(), generation);
    assert_eq!(s.get(id).unwrap().form.len(), 1);

    s.apply(id, Edit::Batch { label: "Detect form fields".into(), edits }).unwrap();
    let names: Vec<_> = s.get(id).unwrap().form.iter().map(|field| field.name.as_str()).collect();
    assert_eq!(names, ["Name", "Email address"]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Detect form fields"));
}

/// #294, #2831: a detected field sits on a line or box the page already draws, so it gets no border
/// and no fill that would cover the printed form. A field drawn by hand keeps the defaults.
#[test]
fn detected_fields_have_no_border_or_fill() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("paper.pdf", None, Arc::new(paper_form()), None).unwrap();
    let added = s.auto_detect_fields(id, &[]).unwrap();
    let d = s.get(id).unwrap();
    let kinds: Vec<::forms::FieldKind> = d.form.iter().map(|f| f.kind).collect();
    assert!(kinds.contains(&::forms::FieldKind::Text) && kinds.contains(&::forms::FieldKind::CheckBox), "{kinds:?}");
    for name in &added {
        let look = d.field_look(name).unwrap();
        assert_eq!((look.border, look.fill), (None, None), "{name}");
    }
    assert_eq!(d.can_undo(), Some("Detect form fields"), "still one step");

    s.apply(id, Edit::AddField { page: 0, rect: [200.0, 10.0, 300.0, 30.0], kind: NewField::Text { multiline: false }, name: Some("drawn".into()) })
        .unwrap();
    let look = s.get(id).unwrap().field_look("drawn").unwrap();
    assert!(look.border.is_some() && look.fill.is_some(), "{look:?}");
}

/// Fields on a scanned paper form are found from its lines and boxes, wherever the page turns
/// them, and named from the labels when text recognition is installed.
#[test]
fn detecting_fields_on_a_scanned_form() {
    use ::forms::detect::Kind::{CheckBox, Text};
    for scan in [Scan::Straight, Scan::Sideways, Scan::Noisy, Scan::Skewed] {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        let id = s.open("scan.pdf", None, scanned_form(scan, paper_form()), None).unwrap();
        assert_eq!(page_texts(&s, id), [""], "{scan:?}: a picture has no text");
        let info = s.get(id).unwrap().info.pages[0].clone();
        assert_eq!((info.width.round(), info.height.round()), (420.0, 300.0), "{scan:?}");
        // Where a field shows on the page, in points from the bottom-left as displayed.
        let shown = |r: [f64; 4]| {
            let a = info.user_to_view(r[0] as f32, r[1] as f32);
            let b = info.user_to_view(r[2] as f32, r[3] as f32);
            [a[0].min(b[0]), 300.0 - a[1].max(b[1]), a[0].max(b[0]), 300.0 - a[1].min(b[1])].map(f64::from)
        };
        let found = s.detect_fields(id, &[]);
        let got: Vec<(::forms::detect::Kind, [f64; 4])> = found.iter().map(|(_, c)| (c.kind.clone(), shown(c.rect))).collect();
        // In reading order: the rule after "Name:", the box below "Anschrift", the "Telefon"
        // box, two check boxes.
        let want = [
            (Text, [80.0, 229.0, 380.0, 245.0]),
            (Text, [31.0, 151.0, 379.0, 189.0]),
            (Text, [31.0, 91.0, 379.0, 119.0]),
            (CheckBox, [30.0, 50.0, 40.0, 60.0]),
            (CheckBox, [150.0, 50.0, 160.0, 60.0]),
        ];
        assert_eq!(got.len(), want.len(), "{scan:?}: {got:?}");
        for ((kind, r), (want_kind, w)) in got.iter().zip(&want) {
            assert_eq!(kind, want_kind, "{scan:?}: {got:?}");
            // The labelled box's top is wherever the label ends; everything else is close. A
            // degree askew, a 350 pt line climbs 6 pt, and the field stays inside the box.
            let tol = if matches!(scan, Scan::Skewed) { [6.5; 4] } else { [2.5, 2.5, 2.5, if w[3] == 189.0 { 6.0 } else { 2.5 }] };
            assert!(r.iter().zip(w).zip(tol).all(|((a, b), t)| (a - b).abs() <= t), "{scan:?}: {r:?}, want {w:?}");
        }
        let names: Vec<&str> = found.iter().map(|(_, c)| c.name.as_str()).collect();
        if ocr::Models::find().is_some() {
            // (Askew, recognition may read "Haupt" and "Zweig" as one phrase.)
            assert!(names.contains(&"Name") && names.contains(&"Telefon") && names.iter().any(|n| n.starts_with("Haupt")), "{scan:?}: {names:?}");
        } else {
            // Without text recognition the fields get the default names.
            assert!(names.iter().all(|n| n.starts_with("Text") || n.starts_with("Check Box")), "{scan:?}: {names:?}");
        }

        // Added as one step, where they were found; on the turned page each field turns with
        // it, so typing reads upright.
        let added = s.auto_detect_fields(id, &[]).unwrap();
        assert_eq!(added.len(), want.len());
        let d = s.get(id).unwrap();
        assert_eq!(d.can_undo(), Some("Detect form fields"));
        let turn = if matches!(scan, Scan::Sideways) { 90 } else { 0 };
        for (_, c) in &found {
            let f = d.form.iter().find(|f| f.name == c.name).unwrap();
            assert_eq!(f.widgets[0].rotation, turn, "{scan:?}: {}", f.name);
            let r = f.widgets[0].rect;
            assert!(r.iter().zip(c.rect).all(|(a, b)| (a - b).abs() < 0.01), "{scan:?}: {r:?} moved from {:?}", c.rect);
        }
        assert!(s.detect_fields(id, &[]).is_empty(), "{scan:?}: nothing left to detect");
    }
}

#[test]
fn detecting_comb_boxes_adds_one_comb_field_per_row() {
    // The rows from #1887: five 18 x 22 cells and ten 16 x 20 cells, each a stroked `re`.
    let mut body = String::from("BT /F1 10 Tf 40 205 Td (Postcode A) Tj ET BT /F1 10 Tf 40 105 Td (Postcode B) Tj ET\n");
    for i in 0..5 {
        body.push_str(&format!("{} 200 18 22 re S\n", 120 + i * 18));
    }
    for i in 0..10 {
        body.push_str(&format!("{} 100 16 20 re S\n", 120 + i * 16));
    }
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("comb.pdf", None, Arc::new(one_line_page("/Font << /F1 4 0 R >>", &body)), None).unwrap();
    let found: Vec<(String, ::forms::detect::Kind)> = s.detect_fields(id, &[]).into_iter().map(|(_, c)| (c.name, c.kind)).collect();
    assert_eq!(
        found,
        [("Postcode A".to_string(), ::forms::detect::Kind::Comb { cells: 5 }), ("Postcode B".to_string(), ::forms::detect::Kind::Comb { cells: 10 })]
    );
    s.auto_detect_fields(id, &[]).unwrap();
    let d = s.get(id).unwrap();
    let combs: Vec<(&str, FormFieldKind, bool, Option<usize>)> =
        d.form.iter().map(|f| (f.name.as_str(), f.kind, f.has(::forms::flags::COMB), f.max_len)).collect();
    assert_eq!(combs, [("Postcode A", FormFieldKind::Text, true, Some(5)), ("Postcode B", FormFieldKind::Text, true, Some(10))]);
    assert_eq!(d.can_undo(), Some("Detect form fields"));
}

/// #5080: a "Run a JavaScript" step honours the caller's JavaScript preference. With it on, the
/// step runs and writes the field; with it off, the step does not run, so `run_on` reports the
/// refused script's error instead of saving a script-produced value. Before the fix each file
/// opened in a fresh JavaScript-on session, so the step ran whatever the caller chose.
#[test]
fn an_action_runs_a_javascript_step_only_when_javascript_is_on() {
    let action = actions::Action {
        name: "Set price".into(),
        description: String::new(),
        steps: vec![actions::Step::RunJavaScript("getField('price').value = 3;".into())],
        builtin: false,
    };
    let src = Arc::new(scripted_form());
    // JavaScript on: the step runs, so the saved file has price = 3.
    let on = actions::run_on(&action, "f.pdf", src.clone(), true, |_, _| {}).unwrap();
    let mut s = Session::new();
    s.set_javascript(false); // read the saved state without re-running any script
    let id = s.open("on.pdf", None, on.bytes, None).unwrap();
    let price = s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().value.clone();
    assert_eq!(price, ["3"], "the script ran with JavaScript on");
    // JavaScript off: the step does not run, so run_on fails rather than writing a scripted value.
    assert!(actions::run_on(&action, "f.pdf", src, false, |_, _| {}).is_err());
}

/// #314: a page whose content is drawn through a form XObject exports its text (the file from
/// the report: no xref table, wrong stream lengths).
#[test]
fn exporting_office_files_reads_form_xobjects() {
    let pdf = b"%PDF-1.4
1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj
2 0 obj <</Type/Pages/Kids[3 0 R]/Count 1>> endobj
3 0 obj <</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<</XObject<</Fm1 7 0 R>>>>/Contents 5 0 R>> endobj
4 0 obj <</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>> endobj
5 0 obj <</Length 22>> stream
q 1 0 0 1 0 0 cm /Fm1 Do Q
endstream endobj
7 0 obj <</Type/XObject/Subtype/Form/BBox[0 0 595 842]/Resources<</Font<</F1 4 0 R>>>>/Length 60>> stream
BT /F1 18 Tf 72 760 Td (Hello from a test invoice) Tj ET
endstream endobj
trailer <</Root 1 0 R>>
%%EOF
";
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(pdf.to_vec()), None).unwrap();
    let d = s.get(id).unwrap();
    let blocks: Vec<String> = d.export_pages()[0].blocks.iter().map(|b| b.text.clone()).collect();
    assert_eq!(blocks, ["Hello from a test invoice"]);
    assert!(String::from_utf8(d.export_office(compare::OfficeFormat::Html).unwrap()).unwrap().contains("Hello from a test invoice"));
    // Edit text still offers only what the page's own streams show.
    assert!(d.text_blocks(0).is_empty());
}

/// A field's exit scripts run every time it loses focus, changed or not, and its enter scripts
/// every time it gains it; each run that changes the form is one undo step.
#[test]
fn xfa_enter_and_exit_scripts_run_on_every_focus_change() {
    use crate::js::FieldFocus::{Enter, Exit};
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    for _ in 0..3 {
        assert!(s.field_focus(id, "probe", 0, Enter).unwrap(), "the enter script counted");
        assert!(s.field_focus(id, "probe", 0, Exit).unwrap(), "the exit script counted");
    }
    assert_eq!((field_text(&s, id, "exits"), field_text(&s, id, "enters")), ("3".into(), "3".into()));
    assert!(s.get(id).unwrap().dirty);
    s.undo(id).unwrap();
    assert_eq!(field_text(&s, id, "exits"), "2", "each run is its own undo step");
}

/// A value typed into a field runs its exit with the change; losing focus then doesn't run it
/// again. The next visit runs it as usual.
#[test]
fn an_exit_the_fields_change_ran_does_not_run_twice() {
    use crate::js::FieldFocus::{Enter, Exit};
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    s.field_focus(id, "probe", 0, Enter).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "probe".into(), value: FieldValue::Text("x".into()) }).unwrap();
    assert_eq!(field_text(&s, id, "exits"), "1", "the change ran the exit");
    assert!(!s.field_focus(id, "probe", 0, Exit).unwrap(), "not again on losing focus");
    assert_eq!(field_text(&s, id, "exits"), "1");
    s.field_focus(id, "probe", 0, Enter).unwrap();
    s.field_focus(id, "probe", 0, Exit).unwrap();
    assert_eq!(field_text(&s, id, "exits"), "2", "the next visit's exit runs");
}

/// A form-script event can't be batched with other edits: its scripts and those the batch's value
/// edits run would interleave (the field's exit running twice). The batch is refused whole, and
/// the document is left as it was.
#[test]
fn a_form_script_event_in_a_batch_is_refused() {
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    let som_of = |s: &Session, name: &str| {
        let doc = s.get(id).unwrap();
        let f = doc.form.iter().find(|f| f.name == name).unwrap();
        crate::xfa::widget_som(&doc.editor.as_ref().unwrap().cos, f, 0).unwrap()
    };
    let batch = |name: &str, som: String| Edit::Batch {
        label: "Fill and leave".into(),
        edits: vec![Edit::SetFieldValue { name: name.into(), value: FieldValue::Text("z".into()) }, Edit::XfaEvent { som, activity: "exit".into() }],
    };
    // An exit that counts: it would run once for the event and once for the change.
    let probe = som_of(&s, "probe");
    assert!(matches!(s.apply(id, batch("probe", probe)), Err(EditError::Invalid(_))));
    assert_eq!((field_text(&s, id, "probe"), field_text(&s, id, "exits")), (String::new(), "0".into()));
    // An exit that changes nothing: the batch's value isn't kept either, nor dropped silently.
    let quiet = som_of(&s, "quiet");
    assert!(s.apply(id, batch("quiet", quiet)).is_err());
    assert_eq!(field_text(&s, id, "quiet"), "");
    assert!(!s.get(id).unwrap().dirty, "nothing was applied");
}

/// Scripts that change nothing leave no edit: the document stays saved, with nothing to undo,
/// and what they showed still reaches the viewer. A field without such scripts runs nothing.
#[test]
fn focus_scripts_that_change_nothing_leave_the_document_clean() {
    use crate::js::FieldFocus::{Enter, Exit};
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    s.field_focus(id, "quiet", 0, Enter).unwrap();
    assert!(!s.field_focus(id, "quiet", 0, Exit).unwrap(), "nothing changed");
    let doc = s.get(id).unwrap();
    assert!(!doc.dirty && doc.can_undo().is_none(), "no edit kept");
    let out = s.take_js_output(id);
    assert_eq!(out.alerts.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["left quiet"]);
    // A field without focus scripts, and a field that doesn't exist.
    assert!(!s.field_focus(id, "exits", 0, Exit).unwrap());
    assert!(!s.field_focus(id, "nowhere", 0, Enter).unwrap());
    assert!(!s.get(id).unwrap().dirty);
}

/// A widget the field doesn't have gains or loses no focus: no script runs, rather than the
/// field's own.
#[test]
fn a_widget_the_field_doesnt_have_runs_no_focus_scripts() {
    use crate::js::FieldFocus::{Enter, Exit};
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    assert!(!s.field_focus(id, "probe", 3, Enter).unwrap(), "probe has one widget");
    assert!(!s.field_focus(id, "probe", usize::MAX, Exit).unwrap());
    assert_eq!((field_text(&s, id, "enters"), field_text(&s, id, "exits")), ("0".into(), "0".into()));
    assert!(!s.get(id).unwrap().dirty);
}

/// Each radio button of a group is a field of its own: reaching the second button runs its
/// enter script, reaching the first (which has none) runs nothing. Choosing the button changes
/// the group's value, which runs the group's scripts and the new button's (its exit among them,
/// as when leaving it), so leaving the button does not run that exit a second time.
#[test]
fn a_radio_buttons_own_focus_scripts_run() {
    use crate::js::FieldFocus::{Enter, Exit};
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("form.pdf", None, focus_form(), None).expect("opens");
    let group = s.get(id).unwrap().form.iter().find(|f| f.widgets.len() == 2).map(|f| f.name.clone()).expect("the radio group");
    assert!(!s.field_focus(id, &group, 0, Enter).unwrap(), "the first button has no enter script");
    assert!(s.field_focus(id, &group, 1, Enter).unwrap(), "the second button's ran");
    assert!(!s.field_focus(id, &group, 2, Enter).unwrap(), "there is no third button");
    assert_eq!(field_text(&s, id, "picks"), "1");
    s.apply(id, Edit::SetFieldValue { name: group.clone(), value: FieldValue::Radio(Some("L".into())) }).unwrap();
    assert_eq!(field_text(&s, id, "drops"), "1", "the click ran the button's exit");
    assert!(!s.field_focus(id, &group, 1, Exit).unwrap(), "that exit is not run again on leaving");
    assert_eq!(field_text(&s, id, "drops"), "1");
}

/// A laid-out XFA field that doesn't scroll (`hScrollPolicy="off"`) opens as a text field with
/// DoNotScroll, and its text box says what fits it: what the editor takes no more than.
#[test]
fn an_xfa_field_that_doesnt_scroll_opens_with_do_not_scroll_and_a_text_box() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form" layout="tb">
<field name="code" w="1in" h="0.3in"><ui><textEdit hScrollPolicy="off"/></ui><font typeface="Arial" size="10pt"/></field>
<field name="note" w="1in" h="0.3in"><ui><textEdit/></ui><font typeface="Arial" size="10pt"/></field>
</subform></template></xdp:xdp>"##;
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    let doc = s.get(id).unwrap();
    let field = |end: &str| doc.form.iter().find(|f| f.name.ends_with(end)).unwrap_or_else(|| panic!("no field {end}"));
    assert!(field("code").has(field_flags::DO_NOT_SCROLL) && !field("note").has(field_flags::DO_NOT_SCROLL));
    let tb = doc.field_text_box(&field("code").name, 0).expect("a text box");
    assert!(tb.fits("A1B2") && !tb.fits(&"W".repeat(40)), "a 1-inch field at 10 pt");
    assert!(doc.field_text_box("no such field", 0).is_none() && doc.field_text_box(&field("code").name, 5).is_none());
}

/// A round XFA check button opens drawn round: the appearance its laid-out widget gets draws a
/// circle, the on state with its mark in it, while a square one keeps its box.
#[test]
fn round_xfa_check_buttons_open_drawn_round() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form" layout="tb">
<field name="round" w="1in" h="0.3in"><ui><checkButton shape="round"/></ui><items><integer>1</integer><integer>0</integer></items></field>
<field name="square" w="1in" h="0.3in"><ui><checkButton/></ui><items><integer>1</integer><integer>0</integer></items></field>
</subform></template></xdp:xdp>"##;
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    let cos = s.get(id).unwrap().editor.as_ref().unwrap().cos.clone();
    let all = ::forms::fields(&cos);
    // The decoded appearance of `name`'s widget in `state`.
    let drawn = |name: &str, state: &[u8]| {
        let w = all.iter().find(|f| f.name.ends_with(name)).unwrap_or_else(|| panic!("no field {name}")).widgets[0].obj;
        let wd = cos.get(w).as_dict().cloned().unwrap();
        let n = cos.resolve(wd.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap());
        let r = n.as_dict().unwrap().reference(state).unwrap_or_else(|| panic!("{name} has no {} state", String::from_utf8_lossy(state)));
        let craft_pdf::cos::Object::Stream(st) = &*cos.get(r) else { panic!("a stream") };
        String::from_utf8_lossy(&st.decoded().unwrap()).into_owned()
    };
    for state in [&b"Off"[..], b"1"] {
        let round = drawn("round", state);
        assert!(round.contains(" c S") && !round.contains(" re S"), "the round one's border is a circle: {round}");
        assert!(drawn("square", state).contains(" re S"), "the square one keeps its box");
    }
}

/// A dynamic XFA form with usage rights is saved without them once laid out, as the layout voids
/// them, with a note saying so.
#[test]
fn a_dynamic_xfa_form_is_saved_without_the_usage_rights_its_layout_voided() {
    let xdp = ::xfa::fixtures::template(3);
    let original = Arc::new(::xfa::fixtures::usage_rights_shell(&xdp, "", false));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, original.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    let warnings = &doc.xfa.as_ref().expect("laid out from the template").warnings;
    assert!(warnings.iter().any(|w| w.contains("usage rights")), "the user is told: {warnings:?}");
    assert!(!doc.dirty, "laying out is still not an edit");
    s.apply(id, Edit::SetFieldValue { name: "familyName".into(), value: FieldValue::Text("Singh".into()) }).unwrap();
    let incremental = s.save_bytes(id).unwrap();
    assert!(incremental.starts_with(&original[..]), "still an incremental save");
    // Saved either way, the file no longer carries them, and keeps what was filled in.
    for saved in [incremental, s.save_full_bytes(id).unwrap()] {
        let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
        let catalog = cos.get(cos.root().unwrap()).as_dict().cloned().unwrap();
        assert!(!catalog.contains(b"Perms"), "{catalog:?}");
        let again = s.open("saved.pdf", None, saved, None).unwrap();
        let d2 = s.get(again).unwrap();
        assert_eq!(d2.form.iter().find(|f| f.name == "familyName").unwrap().value, vec!["Singh".to_string()]);
        let warnings = &d2.xfa.as_ref().expect("the layout is remembered").warnings;
        assert!(!warnings.iter().any(|w| w.contains("usage rights")), "nothing left to say: {warnings:?}");
    }
}

/// A dynamic XFA form is laid out from its template on opening (an appended revision, not an
/// edit), takes values from the datasets, and saves its filled values incrementally.
#[test]
fn dynamic_xfa_forms_are_laid_out_on_open_filled_and_saved_incrementally() {
    let original = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::template(3)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, original.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    let x = doc.xfa.as_ref().expect("laid out from the template");
    assert_eq!((x.pages, x.fields), (2, 14), "{x:?}");
    assert!(x.warnings.is_empty(), "{:?}", x.warnings);
    assert_eq!(doc.info.pages.len(), 2, "the placeholder page is gone");
    assert_eq!(doc.info.xfa, Some(render::Xfa::Dynamic), "still an XFA form for Adobe's viewers");
    assert!(!doc.dirty, "laying out is not an edit");
    assert!(doc.bytes.starts_with(&original[..]), "the layout is an appended revision; the original bytes stay");
    let path = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(path.path(), &*original).unwrap();
    assert!(doc.matches_saved_file(path.path()).unwrap());
    let names: Vec<&str> = doc.form.iter().map(|f| f.name.as_str()).collect();
    assert!(names.contains(&"familyName") && names.contains(&"answer") && names.contains(&"what2"), "{names:?}");
    let family = doc.form.iter().find(|f| f.name == "familyName").unwrap();
    assert_eq!((family.tooltip.as_deref(), family.max_len), (Some("Your family name"), Some(30)));
    let answer = doc.form.iter().find(|f| f.name == "answer").unwrap();
    assert_eq!(answer.widgets.iter().filter_map(|w| w.on_state.clone()).collect::<Vec<_>>(), ["Y", "N"]);
    assert!(page_texts(&s, id)[0].contains("Sample Form"), "{:?}", page_texts(&s, id));
    // Fill it in and save: one more incremental revision on top.
    s.apply(id, Edit::SetFieldValue { name: "familyName".into(), value: FieldValue::Text("Singh".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "answer".into(), value: FieldValue::Radio(Some("N".into())) }).unwrap();
    assert!(s.get(id).unwrap().dirty);
    let saved = s.save_bytes(id).unwrap();
    assert!(saved.starts_with(&original[..]));
    // The datasets packet carries the values too, for Adobe's viewers.
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).expect("a datasets packet");
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].head[0].familyName[0]")), Some("Singh"));
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].head[0].answer[0]")), Some("N"));
    s.mark_saved(id, saved.clone(), None).unwrap();
    assert!(!s.get(id).unwrap().matches_saved_file(path.path()).unwrap());
    std::fs::write(path.path(), &*saved).unwrap();
    assert!(s.get(id).unwrap().matches_saved_file(path.path()).unwrap());
    let id2 = s.open("saved.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    assert_eq!(d2.info.pages.len(), 2, "a saved form is not laid out a second time");
    assert_eq!(d2.xfa.as_ref().map(|x| (x.pages, x.fields)), Some((2, 14)), "the layout is remembered");
    assert_eq!(d2.form.iter().find(|f| f.name == "familyName").unwrap().value, vec!["Singh".to_string()]);
    assert_eq!(d2.form.iter().find(|f| f.name == "answer").unwrap().value, vec!["N".to_string()]);
}

/// A signature box's XFA preSign script runs as one undoable step, showing its notice and
/// changing the form; its postSign script runs too; a box without them runs nothing and changes
/// nothing.
#[test]
fn xfa_signing_scripts_run_before_and_after_signing() {
    use crate::js::SignEvent;
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::signing_events_template()));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("signing.pdf", None, bytes, None).expect("opens");
    let field =
        |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n || f.name.ends_with(&format!(".{n}[0]"))).cloned().unwrap();
    let sign = field(&s, "sign").name;
    let plain = field(&s, "plain").name;
    assert!(s.run_sign_event(id, &sign, SignEvent::Before).unwrap(), "it has a preSign script");
    assert_eq!(field(&s, "when").value, ["signed"]);
    assert!(field(&s, "when").read_only(), "and it locks the field");
    assert_eq!(s.take_js_output(id).alerts, [crate::js::Message::plain("Signing notice")]);
    assert!(s.run_sign_event(id, &sign, SignEvent::After).unwrap());
    assert_eq!(field(&s, "after").value, ["done"]);
    // Each one is an undo step of its own.
    s.undo(id).unwrap();
    assert!(field(&s, "after").value.is_empty());
    assert_eq!(field(&s, "when").value, ["signed"]);
    // No signing scripts: nothing runs, nothing to undo.
    let label = s.get(id).unwrap().undo_label().cloned();
    assert!(!s.run_sign_event(id, &plain, SignEvent::Before).unwrap());
    assert!(!s.run_sign_event(id, "no such field", SignEvent::Before).unwrap());
    assert_eq!(s.get(id).unwrap().undo_label().cloned(), label);
    // Nor with JavaScript off.
    s.set_javascript(false);
    assert!(!s.run_sign_event(id, &sign, SignEvent::Before).unwrap());
}

/// A signature box the file already holds a signature for is drawn with that signature's picture.
#[test]
fn a_signed_xfa_signature_box_shows_the_picture_the_file_holds() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("signed.pdf", None, Arc::new(::xfa::fixtures::signed_shell()), None).expect("opens");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.xfa.as_ref().map(|x| (x.pages, x.fields)), Some((1, 2)));
    let mut r = render::PageRenderer::new(doc.bytes.clone(), doc.config.clone());
    let out = r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(out.error.is_none(), "{:?}", out.error);
    let at = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * out.width + x) * 4) as usize;
        out.rgba[i..i + 4].try_into().unwrap()
    };
    // The signed box (3in by 1in from half an inch in) is filled with the signature's blue
    // picture; the unsigned one below it is not.
    assert_eq!(at(36 + 108, 36 + 36), [0, 0, 255, 255]);
    assert_ne!(at(36 + 108, 36 + 72 + 36), [0, 0, 255, 255]);
}

#[test]
fn an_xfa_form_without_a_template_opens_with_its_placeholder_and_a_warning() {
    let bytes = Arc::new(::xfa::fixtures::shell("<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"></xdp:xdp>"));
    let mut s = Session::new();
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    let doc = s.get(id).unwrap();
    assert!(doc.xfa.is_none());
    assert_eq!(doc.info.pages.len(), 1);
    assert!(doc.info.warnings.iter().any(|w| w.contains("could not be laid out") && w.contains("no template")), "{:?}", doc.info.warnings);
}

/// A dynamic form opens laid out with the values its datasets hold, and with the rows its data
/// adds to a repeating table row.
#[test]
fn dynamic_xfa_forms_open_with_the_values_and_rows_of_their_data() {
    let data = "<form><head><familyName>Kaur</familyName><born>2001-02-03</born><answer>Y</answer></head><table><row><what0>a</what0></row><row><what0>b</what0></row><row><what0>c</what0></row></table></form>";
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::template_with_data(1, data)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    let doc = s.get(id).unwrap();
    let value = |n: &str| doc.form.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("no field {n}")).value.clone();
    assert_eq!(value("familyName"), vec!["Kaur".to_string()]);
    assert_eq!(value("born"), vec!["2001-02-03".to_string()]);
    assert_eq!(value("answer"), vec!["Y".to_string()]);
    assert_eq!(value("what0_3"), vec!["c".to_string()], "three rows from the data: {:?}", doc.form.iter().map(|f| &f.name).collect::<Vec<_>>());
    assert!(!doc.dirty);
}

/// A dynamic form a viewer saved with its pages drawn holds only its signature box, so it opened as
/// a picture with nothing to fill in. When its configuration says it must be rendered dynamically
/// it is laid out from its template on opening, and its text field can be filled; once signed, it
/// opens as saved, its pages and signature untouched.
#[test]
fn a_form_saved_with_its_pages_that_requires_dynamic_rendering_is_laid_out_unless_signed() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let unsigned = Arc::new(::xfa::fixtures::saved_with_pages_shell("required", false));
    let id = s.open("saved.pdf", None, unsigned, None).expect("opens");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.xfa, Some(render::Xfa::Dynamic));
    assert!(doc.xfa.is_some(), "laid out from the template");
    let name = doc.form.iter().find(|f| f.name.contains("name")).map(|f| f.name.clone()).expect("the template's text field");
    s.apply(id, Edit::SetFieldValue { name: name.clone(), value: FieldValue::Text("Ada".into()) }).expect("fills");
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == name).map(|f| f.value.clone()), Some(vec!["Ada".to_string()]));
    let signed = Arc::new(::xfa::fixtures::saved_with_pages_shell("required", true));
    let id = s.open("signed.pdf", None, signed.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.xfa, Some(render::Xfa::Static), "signed: as saved");
    assert!(doc.xfa.is_none(), "nothing was laid out");
    assert_eq!(doc.bytes[..], signed[..], "no revision was appended on open");
}

/// #3180: an XFA form with no fields whose configuration says `dynamicRender` is `forbidden` is a
/// static form: its pages are the form. Opening it used to lay the template out into new pages
/// and write them as a revision, so even a save with no change replaced the pages.
#[test]
fn an_xfa_form_without_fields_that_forbids_dynamic_rendering_keeps_its_pages() {
    // The fixture's own config packet gains `acrobat/acrobat7/dynamicRender`.
    let template = ::xfa::fixtures::template(1);
    let forbidden = "<acrobat><acrobat7><dynamicRender>forbidden</dynamicRender></acrobat7></acrobat><present>";
    let with_config = template.replacen("<present>", forbidden, 1);
    assert_ne!(with_config, template, "the fixture has a config packet");
    // The fixture shell without /NeedsRendering (blanked in place, so the offsets stay right).
    let shell = |xdp: &str| {
        let bytes = ::xfa::fixtures::shell(xdp);
        let at = bytes.windows(20).position(|w| w == b"/NeedsRendering true").expect("the fixture sets it");
        let mut bytes = bytes;
        bytes.splice(at..at + 20, *b"                    ");
        Arc::new(bytes)
    };
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let original = shell(&with_config);
    let id = s.open("static.pdf", None, original.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.xfa, Some(render::Xfa::Static));
    assert!(doc.xfa.is_none(), "nothing was laid out");
    assert_eq!(doc.bytes[..], original[..], "no revision was appended on open");
    assert_eq!(doc.info.pages.len(), 1);
    // The same form without the config is still taken to be dynamic: laid out from the template
    // into an appended revision.
    let plain = shell(&template);
    let id = s.open("dynamic.pdf", None, plain.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    assert!(doc.xfa.is_some(), "laid out from the template");
    assert!(doc.bytes.len() > plain.len() && doc.bytes.starts_with(&plain[..]), "the layout is a revision");
}

/// A static XFA form's fields take their values from the datasets on opening, and edits are
/// written back there.
#[test]
fn static_xfa_forms_take_their_values_from_the_datasets_and_write_them_back() {
    let original = Arc::new(::xfa::fixtures::static_shell("<form1><page1><name>Ada</name><agree>1</agree></page1></form1>"));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("static.pdf", None, original.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.xfa, Some(render::Xfa::Static));
    assert!(doc.xfa.is_none(), "nothing was laid out");
    assert_eq!(doc.form.iter().find(|f| f.name == "form1[0].page1[0].name[0]").unwrap().value, vec!["Ada".to_string()]);
    assert_eq!(doc.form.iter().find(|f| f.name == "form1[0].page1[0].agree[0]").unwrap().value, vec!["1".to_string()]);
    assert!(!doc.dirty && doc.bytes.starts_with(&original[..]), "the values are an appended revision");
    // Rewriting the fields from the XFA data is recorded, not silent.
    let note = doc.info.warnings.iter().find(|w| w.contains("taken from this form's XFA data")).expect("a warning");
    assert!(note.starts_with("2 form field values") && note.contains("form1[0].page1[0].name[0]"), "{note}");
    s.apply(id, Edit::SetFieldValue { name: "form1[0].page1[0].name[0]".into(), value: FieldValue::Text("Grace".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "form1[0].page1[0].agree[0]".into(), value: FieldValue::Check(false) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
    assert_eq!(data.text_at(&::xfa::som_to_path("form1[0].page1[0].name[0]")), Some("Grace"));
    assert_eq!(data.text_at(&::xfa::som_to_path("form1[0].page1[0].agree[0]")), Some(""), "unchecked, with no off value");
    // Reopening agrees with itself: nothing to apply, nothing dirty.
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    assert_eq!(d2.form.iter().find(|f| f.name == "form1[0].page1[0].name[0]").unwrap().value, vec!["Grace".to_string()]);
    assert!(!d2.dirty);
    assert!(!d2.info.warnings.iter().any(|w| w.contains("taken from this form's XFA data")), "nothing was rewritten");
}

/// A static XFA exclusion group laid out as a radio group with `/Opt [(1) (2)]` and on states
/// named by position (`/0`, `/1`; ISO 32000-2 Table 230): the data's item `1` is the first
/// button, not the second one's state `/1`, and a click stores the clicked button's item.
/// Public benefit forms are built this way; their "English" came back as "French".
#[test]
fn a_static_xfa_radio_group_with_numeric_items_keeps_the_picked_button() {
    let lang = "form1[0].page1[0].lang[0]";
    let data_of = |bytes: Arc<Vec<u8>>| {
        let cos = craft_pdf::cos::Document::open(bytes).unwrap();
        let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
        data.text_at(&::xfa::som_to_path(lang)).map(str::to_owned)
    };
    let states = |s: &Session, id: DocId| {
        let f = s.get(id).unwrap().form.iter().find(|f| f.name == lang).unwrap().clone();
        (f.value.clone(), f.widgets.iter().map(|w| w.state.clone().unwrap_or_default()).collect::<Vec<_>>())
    };
    let form = |data: &str| Arc::new(::xfa::fixtures::static_radio_shell(&format!("<form1><page1>{data}</page1></form1>")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    // Data filled elsewhere: item 1 (English) turns the first button on, item 2 the second.
    let id = s.open("one.pdf", None, form("<lang>1</lang>"), None).unwrap();
    assert_eq!(states(&s, id), (vec!["0".to_string()], vec!["0".to_string(), "Off".to_string()]));
    let id = s.open("two.pdf", None, form("<lang>2</lang>"), None).unwrap();
    assert_eq!(states(&s, id), (vec!["1".to_string()], vec!["Off".to_string(), "1".to_string()]));
    // A click on a button (its on state, as the page sends it) stores that button's item.
    let id = s.open("blank.pdf", None, form("<lang/>"), None).unwrap();
    for (state, item) in [("0", "1"), ("1", "2")] {
        s.apply(id, Edit::SetFieldValue { name: lang.into(), value: FieldValue::Radio(Some(state.into())) }).unwrap();
        let saved = s.save_bytes(id).unwrap();
        assert_eq!(data_of(saved.clone()).as_deref(), Some(item), "clicked {state}");
        // Reopened, the same button is on and nothing is rewritten.
        let again = s.open("again.pdf", None, saved, None).unwrap();
        assert_eq!(states(&s, again).0, vec![state.to_string()], "clicked {state}");
        assert!(!s.get(again).unwrap().info.warnings.iter().any(|w| w.contains("taken from this form's XFA data")), "clicked {state}");
    }
}

/// The XFA data layer keeps its own copy of the forms crate's name spelling (it can't depend on
/// forms), and a radio group's value only finds its button while the two agree: UTF-8 as
/// itself, `#` and bytes that aren't UTF-8 as `#XX`.
#[test]
fn xfa_and_forms_spell_names_alike() {
    for bytes in [&b"Yes"[..], b"", b"a b", b"A#1", "はい".as_bytes(), b"\x82\xcd\x82\xa2", b"\xff#\x00", b"\x7f\x20~"] {
        assert_eq!(::xfa::data::name_text(bytes), ::forms::name_text(bytes), "{bytes:?}");
        assert_eq!(::forms::name_bytes(&::xfa::data::name_text(bytes)), bytes, "{bytes:?}");
    }
}

/// Taking the XFA out of a radio group whose buttons carry `/PCOn` as well as `/Opt` (the item
/// saving writes ahead of the `/Opt` entry) notes no lost data when the data holds that item:
/// one equal to the on state, and one equal to neither the state nor the `/Opt` entry.
#[test]
fn stripping_xfa_takes_a_radio_items_pcon_as_the_fields_value() {
    let lang = "form1[0].page1[0].lang[0]";
    let lost = |s: &Session, id: DocId| {
        s.get(id).unwrap().info.warnings.iter().filter(|w| w.contains("held a value other than the form's XFA data")).cloned().collect::<Vec<_>>()
    };
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    // `/PCOn` equals the state: the data's `0` is the first button, whose `/Opt` entry is `1`.
    let form = ::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang>0</lang></page1></form1>", ["0", "1"]);
    let id = s.open("pcon-state.pdf", None, Arc::new(form), None).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == lang).unwrap().value, ["0"]);
    s.apply(id, Edit::XfaToStatic).unwrap();
    assert_eq!(lost(&s, id), Vec::<String>::new());
    // `/PCOn` is neither: a click writes `en` to the data for the first button.
    let form = ::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang/></page1></form1>", ["en", "fr"]);
    let id = s.open("pcon-item.pdf", None, Arc::new(form), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: lang.into(), value: FieldValue::Radio(Some("0".into())) }).unwrap();
    s.apply(id, Edit::XfaToStatic).unwrap();
    assert_eq!(lost(&s, id), Vec::<String>::new());
    // The data names a button by its `/Opt` entry (`2`, as data from elsewhere does), while
    // saving would write that button's `/PCOn` (`fr`). Opening turned that button on, so the
    // field shows what the data selects and nothing is lost, although the spellings differ.
    let form = ::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang>2</lang></page1></form1>", ["en", "fr"]);
    let id = s.open("opt-item.pdf", None, Arc::new(form), None).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == lang).unwrap().value, ["1"]);
    s.apply(id, Edit::XfaToStatic).unwrap();
    assert_eq!(lost(&s, id), Vec::<String>::new());
}

/// Opening reads a radio group's data as saving writes it: with `/PCOn` items `4` `1` next to
/// `/Opt [(1) (2)]` and states `/0` `/1`, a click on the second button saves its item `1`, and
/// reopening turns the second button on again, not the first one whose `/Opt` entry is `1`; the
/// first button saves `4` and comes back too. Taking the XFA out then notes no lost data.
#[test]
fn a_radio_item_that_is_another_buttons_export_reopens_on_its_own_button() {
    let lang = "form1[0].page1[0].lang[0]";
    let data_of = |bytes: Arc<Vec<u8>>| {
        let cos = craft_pdf::cos::Document::open(bytes).unwrap();
        let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
        data.text_at(&::xfa::som_to_path(lang)).map(str::to_owned)
    };
    let value = |s: &Session, id: DocId| s.get(id).unwrap().form.iter().find(|f| f.name == lang).unwrap().value.clone();
    let form = Arc::new(::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang/></page1></form1>", ["4", "1"]));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    for (state, item) in [("1", "1"), ("0", "4")] {
        let id = s.open("blank.pdf", None, form.clone(), None).unwrap();
        s.apply(id, Edit::SetFieldValue { name: lang.into(), value: FieldValue::Radio(Some(state.into())) }).unwrap();
        let saved = s.save_bytes(id).unwrap();
        assert_eq!(data_of(saved.clone()).as_deref(), Some(item), "clicked {state}");
        let again = s.open("again.pdf", None, saved, None).unwrap();
        assert_eq!(value(&s, again), [state], "clicked {state}");
        s.apply(again, Edit::XfaToStatic).unwrap();
        assert!(!s.get(again).unwrap().info.warnings.iter().any(|w| w.contains("held a value other than the form's XFA data")), "clicked {state}");
    }
    // Data from elsewhere that no button saves is still read as an export value, then a state.
    let id = s
        .open(
            "two.pdf",
            None,
            Arc::new(::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang>2</lang></page1></form1>", ["4", "1"])),
            None,
        )
        .unwrap();
    assert_eq!(value(&s, id), ["1"]);
    let id = s
        .open(
            "zero.pdf",
            None,
            Arc::new(::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang>0</lang></page1></form1>", ["4", "1"])),
            None,
        )
        .unwrap();
    assert_eq!(value(&s, id), ["0"]);
}

/// A radio group whose buttons carry `/PCOn` items `1` `2` next to `/Opt [(1) (2)]` and on
/// states named by position (`/0`, `/1`): a click on either button saves that button's own item
/// to the datasets, reopening turns the same button on with nothing rewritten, and taking the XFA
/// out notes no lost data. The state `/1` used to match the first button's item `1`, so the
/// second button saved `1` and came back as the first.
#[test]
fn a_radio_group_with_pcon_items_saves_and_reopens_the_clicked_button() {
    let lang = "form1[0].page1[0].lang[0]";
    let data_of = |bytes: Arc<Vec<u8>>| {
        let cos = craft_pdf::cos::Document::open(bytes).unwrap();
        let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
        data.text_at(&::xfa::som_to_path(lang)).map(str::to_owned)
    };
    let value = |s: &Session, id: DocId| s.get(id).unwrap().form.iter().find(|f| f.name == lang).unwrap().value.clone();
    let form = Arc::new(::xfa::fixtures::static_radio_shell_with_pcon("<form1><page1><lang/></page1></form1>", ["1", "2"]));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    for (state, item) in [("0", "1"), ("1", "2")] {
        let id = s.open("blank.pdf", None, form.clone(), None).unwrap();
        s.apply(id, Edit::SetFieldValue { name: lang.into(), value: FieldValue::Radio(Some(state.into())) }).unwrap();
        let saved = s.save_bytes(id).unwrap();
        assert_eq!(data_of(saved.clone()).as_deref(), Some(item), "clicked {state}");
        let again = s.open("again.pdf", None, saved, None).unwrap();
        assert_eq!(value(&s, again), [state], "clicked {state}");
        assert!(!s.get(again).unwrap().info.warnings.iter().any(|w| w.contains("taken from this form's XFA data")), "clicked {state}");
        s.apply(again, Edit::XfaToStatic).unwrap();
        assert!(!s.get(again).unwrap().info.warnings.iter().any(|w| w.contains("held a value other than the form's XFA data")), "clicked {state}");
    }
}

/// A static XFA form whose values are only in its datasets takes every one on opening, as
/// filling the fields one at a time would leave it: values, appearances and the note; a
/// read-only field keeps its own value.
#[test]
fn a_static_xfa_form_takes_many_data_values_as_one_by_one() {
    let n = 60;
    let original = Arc::new(::xfa::fixtures::static_shell_many(n));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("many.pdf", None, original.clone(), None).expect("opens");
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.xfa, Some(render::Xfa::Static));
    assert!(!doc.dirty && doc.bytes.starts_with(&original[..]), "the values are an appended revision");
    // The read-only first field keeps its own (empty) value, and is not named.
    let note = doc.info.warnings.iter().find(|w| w.contains("taken from this form's XFA data")).expect("a warning");
    assert!(note.starts_with("59 form field values") && note.contains("form1[0].page1[0].f1[0]") && note.ends_with("and 54 more"), "{note}");
    assert!(!note.contains("f0[0]"), "{note}");
    // The same values filled one at a time.
    let mut one_by_one = craft_pdf::cos::Document::open(original).unwrap();
    for i in 0..n {
        let r = ::forms::set_value(&mut one_by_one, &format!("form1[0].page1[0].f{i}[0]"), &FieldValue::Text(format!("v{i}")));
        assert_eq!(r.is_err(), i == 0, "field {i}: {r:?}");
    }
    let opened = &doc.editor.as_ref().unwrap().cos;
    let shown = |d: &craft_pdf::cos::Document| -> Vec<(String, Vec<String>, String)> {
        ::forms::fields(d)
            .into_iter()
            .map(|f| {
                let w = f.widgets.first().map(|w| w.obj).unwrap();
                let ap = d.get(w).as_dict().and_then(|w| w.get(b"AP").cloned()).map(|a| d.resolve(&a));
                let n = ap.and_then(|ap| ap.as_dict().and_then(|a| a.get(b"N").cloned())).map(|n| d.resolve(&n));
                let look = match n.as_deref() {
                    Some(craft_pdf::cos::Object::Stream(st)) => String::from_utf8_lossy(&st.decoded().unwrap()).into_owned(),
                    _ => String::new(),
                };
                (f.name, f.value, look)
            })
            .collect()
    };
    let got = shown(opened);
    assert_eq!(got.len(), n);
    assert_eq!(got, shown(&one_by_one));
    assert!(got[0].1.is_empty());
    assert!(got.iter().enumerate().skip(1).all(|(i, (_, v, ap))| *v == [format!("v{i}")] && ap.contains(&format!("(v{i})"))));
}

/// Opening a static XFA form whose datasets fill thousands of fields took minutes: each value
/// read the whole form again (twice), so the time grew with the square of the fields. Eight
/// times the fields now takes at most about eight times as long (it took about fifty).
///
/// Each round opens the small form and then the large one, so a busy spell on a shared machine
/// slows both, and the best round's ratio is checked. Timing every small opening before the
/// large ones let such a spell fall on the large ones alone.
#[test]
fn opening_a_static_xfa_form_grows_linearly_with_its_data_values() {
    let small = Arc::new(::xfa::fixtures::static_shell_many(100));
    let large = Arc::new(::xfa::fixtures::static_shell_many(800));
    let time = |bytes: &Arc<Vec<u8>>| {
        let mut s = Session::new();
        let start = std::time::Instant::now();
        s.open("many.pdf", None, bytes.clone(), None).expect("opens");
        start.elapsed()
    };
    // The first openings also pay for what the process sets up once.
    time(&small);
    time(&large);
    let rounds: Vec<_> = (0..5).map(|_| (time(&small), time(&large))).collect();
    let ratio = |(s, l): &(std::time::Duration, std::time::Duration)| l.as_secs_f64() / s.as_secs_f64().max(1e-6);
    let best = rounds.iter().map(ratio).fold(f64::INFINITY, f64::min);
    assert!(best < 16.0, "100 and 800 fields, by round: {rounds:?} (best {best:.1}x)");
}

/// A date goes into the XFA data in the field's data picture (`<bind><picture>`), as other
/// viewers write and read it, and comes back from there when the form is opened again. It used
/// to be written as an ISO date whatever the picture said.
#[test]
fn xfa_dates_are_written_and_read_back_in_their_data_picture() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::bound_date_template("")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    s.apply(id, Edit::SetFieldValue { name: "due".into(), value: FieldValue::Text("10/18/2026".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "when".into(), value: FieldValue::Text("10/18/2026".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page[0].due[0]")), Some("20261018"), "in the field's data picture");
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page[0].when[0]")), Some("2026-10-18"), "ISO without one");
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    let value = |n: &str| d2.form.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("no field {n}")).value.clone();
    assert_eq!(value("due"), vec!["10/18/2026".to_string()]);
    assert_eq!(value("when"), vec!["10/18/2026".to_string()]);
}

/// #8411: an XFA time field is a time, not a date. Its data's canonical `HH:MM:SS` shows in the
/// field's time picture, a time typed there goes back to the data canonically, and text that
/// is no time is kept as typed.
#[test]
fn xfa_time_fields_show_their_picture_and_keep_canonical_times_in_the_data() {
    let bytes =
        Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::time_template("<form><page><start>14:30:00</start><at>08:15:00</at></page></form>")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    let value =
        |s: &Session, id, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("no field {n}")).value.clone();
    assert_eq!(value(&s, id, "start"), vec!["2:30 PM".to_string()], "shown in its time picture");
    assert_eq!(value(&s, id, "at"), vec!["08:15:00".to_string()], "canonical without a picture");
    let actions = |s: &Session, id, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().actions.clone();
    for name in ["start", "at"] {
        let a = actions(&s, id, name);
        assert!(matches!(a.format, ::forms::af::Format::Time(_)), "{name} formats a time: {:?}", a.format);
        assert!(a.xfa_date, "{name} keeps text its pattern doesn't read");
    }
    s.apply(id, Edit::SetFieldValue { name: "start".into(), value: FieldValue::Text("9:05 PM".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "at".into(), value: FieldValue::Text("after lunch".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
    let at = |som: &str| data.text_at(&::xfa::som_to_path(som)).map(str::to_string);
    assert_eq!(at("form[0].page[0].start[0]").as_deref(), Some("21:05:00"), "canonical in the data");
    assert_eq!(at("form[0].page[0].at[0]").as_deref(), Some("after lunch"), "no time: kept as typed");
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    assert_eq!(value(&s, id2, "start"), vec!["9:05 PM".to_string()]);
    assert_eq!(value(&s, id2, "at"), vec!["after lunch".to_string()]);
}

/// A time widget's appearance and saved XFA data retain text its time picture cannot read.
#[test]
fn an_xfa_time_field_draws_unrecognized_text_without_turning_it_into_midnight() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::time_template("<form><page><start>14:30:00</start></page></form>")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    for text in ["after lunch", "after 2 hours", "13:30 PM", "2:30"] {
        s.apply(id, Edit::SetFieldValue { name: "start".into(), value: FieldValue::Text(text.into()) }).unwrap();
        let saved = s.save_bytes(id).unwrap();
        let widget = s.get(id).unwrap().form.iter().find(|f| f.name == "start").expect("start").widgets[0].obj;
        let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
        let drawn = normal_appearance(&cos, widget.num);
        assert!(drawn.contains(text), "the appearance retains {text:?}: {drawn}");
        let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
        assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page[0].start[0]")), Some(text));
    }
}

/// The page draws an XFA time field's meridiem as its picture's `A` writes it, `PM`, not as
/// Acrobat's `tt` does (`pm`), so the drawn text matches the field's value (#8607 review).
#[test]
fn an_xfa_time_field_draws_its_meridiem_in_upper_case() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::time_template("<form><page><start>14:30:00</start></page></form>")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    s.apply(id, Edit::SetFieldValue { name: "start".into(), value: FieldValue::Text("9:05 PM".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let widget = s.get(id).unwrap().form.iter().find(|f| f.name == "start").expect("start").widgets[0].obj;
    let cos = craft_pdf::cos::Document::open(saved).unwrap();
    let drawn = normal_appearance(&cos, widget.num);
    assert!(drawn.contains("PM"), "the meridiem is drawn as the value shows it: {drawn}");
    assert!(!drawn.contains("pm"), "not in Acrobat's lower case: {drawn}");
}

/// A time field nobody changed keeps its data as it is, with the seconds, fraction or zone its
/// picture doesn't show (#8607 review: `14:30:00Z` was saved as `14:30:00`).
#[test]
fn an_xfa_time_nobody_changed_keeps_its_data_as_it_is() {
    let bytes =
        Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::time_template("<form><page><start>14:30:45Z</start><at>08:15:00.250</at></page></form>")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    let value =
        |s: &Session, id, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("no field {n}")).value.clone();
    assert_eq!(value(&s, id, "start"), vec!["2:30 PM".to_string()]);
    assert_eq!(value(&s, id, "at"), vec!["08:15:00".to_string()]);
    s.apply(id, Edit::SetFieldValue { name: "note".into(), value: FieldValue::Text("Tremblay".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved).unwrap();
    let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
    let at = |som: &str| data.text_at(&::xfa::som_to_path(som)).map(str::to_string);
    assert_eq!(at("form[0].page[0].note[0]").as_deref(), Some("Tremblay"), "the edit is saved");
    assert_eq!(at("form[0].page[0].start[0]").as_deref(), Some("14:30:45Z"), "seconds and zone kept");
    assert_eq!(at("form[0].page[0].at[0]").as_deref(), Some("08:15:00.250"), "fraction kept");
}

/// Same-named date fields are each written in their own data picture, and a data picture
/// without a day keeps the ISO date.
#[test]
fn each_xfa_date_field_is_written_in_its_own_data_picture_and_a_partial_one_keeps_iso() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::sibling_date_template("")));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    // Two siblings named `due` (laid out as `due` and `due_2`) and a field bound `YYYYMM`.
    for name in ["due", "due_2", "month"] {
        s.apply(id, Edit::SetFieldValue { name: name.into(), value: FieldValue::Text("10/18/2026".into()) }).unwrap();
    }
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).unwrap();
    let at = |som: &str| data.text_at(&::xfa::som_to_path(som)).map(str::to_string);
    assert_eq!(at("form[0].page[0].due[0]").as_deref(), Some("20261018"), "the first sibling's data picture");
    assert_eq!(at("form[0].page[0].due[1]").as_deref(), Some("18102026"), "the second sibling's own");
    // A data picture without a day would drop the one the field shows: the data keeps ISO.
    assert_eq!(at("form[0].page[0].month[0]").as_deref(), Some("2026-10-18"));
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    for name in ["due", "due_2", "month"] {
        let f = d2.form.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no field {name}"));
        assert_eq!(f.value, vec!["10/18/2026".to_string()], "{name} reads back");
    }
}

/// Data no field binds to (other namespaces, history) survives an edit and a save.
#[test]
fn xfa_data_no_field_binds_to_survives_an_edit_and_save() {
    // Regression: editing a field replaced the whole data element with the fields' values.
    let data = concat!(
        "<form1><page1><name>Ada</name><agree>1</agree><extra xmlns:my=\"urn:my\"><my:note id=\"7\">keep</my:note></extra></page1>",
        "<history><entry><when>2020</when></entry></history></form1><my:other xmlns:my=\"urn:my\"><my:x>unbound</my:x></my:other>"
    );
    let original = Arc::new(::xfa::fixtures::static_shell(data));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("static.pdf", None, original, None).expect("opens");
    s.apply(id, Edit::SetFieldValue { name: "form1[0].page1[0].name[0]".into(), value: FieldValue::Text("Grace".into()) }).unwrap();
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let xdp = ::xfa::read_packets(&cos).unwrap().unwrap().xdp;
    for kept in [
        "<extra xmlns:my=\"urn:my\"><my:note id=\"7\">keep</my:note></extra>",
        "<history><entry><when>2020</when></entry></history>",
        "<my:other xmlns:my=\"urn:my\"><my:x>unbound</my:x></my:other>",
    ] {
        assert!(xdp.contains(kept), "lost {kept:?}: {xdp}");
    }
    let data = ::xfa::parse_datasets(&xdp).unwrap();
    assert_eq!(data.text_at(&::xfa::som_to_path("form1[0].page1[0].name[0]")), Some("Grace"));
    assert_eq!(data.text_at(&::xfa::som_to_path("form1[0].page1[0].agree[0]")), Some("1"));
    // A value that can't be written is reported on the document.
    let original = Arc::new(::xfa::fixtures::static_shell("<form1><page1><name><b>rich</b></name></page1></form1>"));
    let id = s.open("rich.pdf", None, original, None).expect("opens");
    s.apply(id, Edit::SetFieldValue { name: "form1[0].page1[0].name[0]".into(), value: FieldValue::Text("plain".into()) }).unwrap();
    let doc = s.get(id).unwrap();
    assert!(doc.info.warnings.iter().any(|w| w.contains("structured content")), "{:?}", doc.info.warnings);
    assert!(doc.xfa_warnings.iter().any(|w| w.contains("structured content")));
}

/// An XFA form's choice lists, signature and picture fields open as their kinds of field, take
/// values that scripts read, and are saved into the datasets.
#[test]
fn xfa_choice_lists_signature_and_picture_fields_open_fill_script_and_save() {
    let data = "<form><page1><country>Japan</country><langs>English\nSpanish</langs></page1></form>";
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::fields_template(data)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("fields.pdf", None, bytes, None).expect("opens");
    let field = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).cloned().unwrap_or_else(|| panic!("no field {n}"));
    use ::forms::FieldKind as K;
    // The forms layer sees a combo box with its options and the data's saved value, a
    // multi-select list with both picks, an editable combo, a password field and a signature.
    let country = field(&s, "country");
    assert_eq!((country.kind, country.value.clone()), (K::Combo, vec!["JP".to_string()]));
    assert_eq!(country.options, vec![("CA".into(), "Canada".into()), ("FR".into(), "France".into()), ("JP".into(), "Japan".into())]);
    let langs = field(&s, "langs");
    assert_eq!(langs.kind, K::List);
    assert!(langs.has(::forms::flags::MULTI_SELECT));
    assert_eq!(langs.value, vec!["English".to_string(), "Spanish".to_string()]);
    assert!(field(&s, "other").has(::forms::flags::EDIT));
    assert!(field(&s, "pin").has(::forms::flags::PASSWORD));
    // The signature field is named by its SOM path, as another viewer finds a signature.
    assert_eq!(field(&s, "form[0].page1[0].sign[0]").kind, K::Signature);
    // Scripts read a choice list's saved value.
    assert_eq!(field(&s, "summary").value, vec!["Country: JP".to_string()], "{:?}", s.take_js_output(id));
    // Choosing another item recalculates; the list takes several values; a typed value is kept
    // in the editable list and refused in the fixed one.
    s.apply(id, Edit::SetFieldValue { name: "country".into(), value: FieldValue::Choice(vec!["CA".into()]) }).unwrap();
    assert_eq!(field(&s, "summary").value, vec!["Country: CA".to_string()]);
    s.apply(id, Edit::SetFieldValue { name: "langs".into(), value: FieldValue::Choice(vec!["French".into(), "Spanish".into()]) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "other".into(), value: FieldValue::Text("typed".into()) }).unwrap();
    assert!(s.apply(id, Edit::SetFieldValue { name: "country".into(), value: FieldValue::Choice(vec!["Mars".into()]) }).is_err());
    // Saved: the datasets hold the saved values, several on separate lines; reopened, the
    // fields and the calculation are what they were.
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    let d = ::xfa::data_of(&cos).unwrap();
    assert_eq!(d.text_at(&::xfa::som_to_path("form[0].page1[0].country[0]")), Some("CA"));
    assert_eq!(d.text_at(&::xfa::som_to_path("form[0].page1[0].langs[0]")), Some("French\nSpanish"));
    assert_eq!(d.text_at(&::xfa::som_to_path("form[0].page1[0].other[0]")), Some("typed"));
    let id2 = s.open("again.pdf", None, saved.clone(), None).unwrap();
    let d2 = s.get(id2).unwrap();
    let f2 = |n: &str| d2.form.iter().find(|f| f.name == n).unwrap().value.clone();
    assert_eq!(f2("country"), vec!["CA".to_string()]);
    assert_eq!(f2("langs"), vec!["French".to_string(), "Spanish".to_string()]);
    assert_eq!(f2("summary"), vec!["Country: CA".to_string()]);
    // The PNG of the image field and the GIF of the draw are pictures on the page.
    assert_eq!(s.get(id).unwrap().page_images(0).len(), 2);
    // Filled in by another viewer since: saved values, several on separate lines, and shown
    // text (an older viewer's), are taken on reopen; shown text that means the current value
    // is not a change.
    let mut cos = craft_pdf::cos::Document::open(saved).unwrap();
    ::xfa::write_data_value(&mut cos, &::xfa::som_to_path("form[0].page1[0].langs[0]"), "English\nSpanish").unwrap();
    ::xfa::write_data_value(&mut cos, &::xfa::som_to_path("form[0].page1[0].country[0]"), "Canada").unwrap();
    let edited = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap());
    let id3 = s.open("elsewhere.pdf", None, edited, None).unwrap();
    let d3 = s.get(id3).unwrap();
    let f3 = |n: &str| d3.form.iter().find(|f| f.name == n).unwrap().value.clone();
    assert_eq!(f3("langs"), vec!["English".to_string(), "Spanish".to_string()]);
    assert_eq!(f3("country"), vec!["CA".to_string()]);
    let taken: Vec<&String> = d3.info.warnings.iter().filter(|w| w.contains("another viewer")).collect();
    assert_eq!(taken.len(), 1, "{:?}", d3.info.warnings);
    assert!(taken[0].contains("langs") && !taken[0].contains("country"), "{}", taken[0]);
}

/// A form's data exports, imports and takes pictures through the session, and what it holds
/// comes back the same.
#[test]
fn xfa_data_exports_imports_and_pictures_round_trip_through_the_session() {
    use ::xfa::som_to_path;
    let data = "<form><page1><country>JP</country><langs>English\nSpanish</langs></page1></form>";
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::fields_template(data)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("fields.pdf", None, bytes, None).expect("opens");
    let field = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).cloned().unwrap_or_else(|| panic!("no field {n}"));
    // Export: XML is the datasets document, XDP wraps it; the fields' current values are in it.
    s.apply(id, Edit::SetFieldValue { name: "country".into(), value: FieldValue::Choice(vec!["CA".into()]) }).unwrap();
    let xml = String::from_utf8(s.export_data(id, DataFormat::Xml, false, true).unwrap()).unwrap();
    assert!(xml.starts_with("<?xml") && xml.contains("<form") && xml.contains("<country>CA</country>") && !xml.contains("<xfa:datasets"), "{xml}");
    let xdp = String::from_utf8(s.export_data(id, DataFormat::Xdp, false, true).unwrap()).unwrap();
    assert!(xdp.contains("<xdp:xdp") && xdp.contains("<country>CA</country>") && xdp.contains("href=\"fields.pdf\""), "{xdp}");
    // Import: the data file's values replace the form's; the calculation runs; undo brings
    // the old values back.
    let file = "<form><page1><country>FR</country><langs>French</langs><pin>1234</pin></page1></form>";
    s.apply(id, Edit::ImportData { name: "data.xml".into(), bytes: Arc::new(file.as_bytes().to_vec()) }).unwrap();
    assert_eq!(field(&s, "country").value, vec!["FR".to_string()]);
    assert_eq!(field(&s, "langs").value, vec!["French".to_string()]);
    assert_eq!(field(&s, "pin").value, vec!["1234".to_string()]);
    assert_eq!(field(&s, "summary").value, vec!["Country: FR".to_string()], "{:?}", s.take_js_output(id));
    s.undo(id).unwrap();
    assert_eq!(field(&s, "country").value, vec!["CA".to_string()]);
    s.redo(id).unwrap();
    assert_eq!(field(&s, "country").value, vec!["FR".to_string()]);
    // A file in another encoding, and one with a long comment before its root, import too.
    let latin1: Vec<u8> =
        "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><form><page1><other>Société</other></page1></form>".chars().map(|c| c as u32 as u8).collect();
    s.apply(id, Edit::ImportData { name: "l1.xml".into(), bytes: Arc::new(latin1) }).unwrap();
    assert_eq!(field(&s, "other").value, vec!["Société".to_string()]);
    let commented = format!("<!-- {} --><form><page1><other>after</other></page1></form>", "x".repeat(5000));
    s.apply(id, Edit::ImportData { name: "c.xml".into(), bytes: Arc::new(commented.into_bytes()) }).unwrap();
    assert_eq!(field(&s, "other").value, vec!["after".to_string()]);
    let utf16: Vec<u8> = "<form><page1><other>wide</other></page1></form>".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    s.apply(id, Edit::ImportData { name: "w.xml".into(), bytes: Arc::new([&[0xFF, 0xFE][..], &utf16].concat()) }).unwrap();
    assert_eq!(field(&s, "other").value, vec!["wide".to_string()]);
    let shift_jis = b"<?xml version=\"1.0\" encoding=\"Shift_JIS\"?><form/>".to_vec();
    assert!(s.apply(id, Edit::ImportData { name: "sj.xml".into(), bytes: Arc::new(shift_jis) }).is_err());
    // A data file for another form is refused.
    assert!(s.apply(id, Edit::ImportData { name: "o.xml".into(), bytes: Arc::new(b"<other><x>1</x></other>".to_vec()) }).is_err());
    assert_eq!(field(&s, "other").value, vec!["wide".to_string()]);
    // XFDF still goes the usual way on an XFA form.
    let xfdf =
        "<?xml version=\"1.0\"?><xfdf xmlns=\"http://ns.adobe.com/xfdf/\"><fields><field name=\"pin\"><value>9999</value></field></fields></xfdf>";
    s.apply(id, Edit::ImportData { name: "d.xfdf".into(), bytes: Arc::new(xfdf.as_bytes().to_vec()) }).unwrap();
    assert_eq!(field(&s, "pin").value, vec!["9999".to_string()]);
    assert_eq!(field(&s, "country").value, vec!["FR".to_string()]);
    // A picture chosen for the image field goes into the data and onto the page.
    let png = ::xfa::fixtures::tiny_png();
    assert_eq!(field(&s, "photo").button, Some(::forms::af::ButtonAction::ImportIcon), "clicking it picks a picture");
    s.apply(id, Edit::SetFieldImage { name: "photo".into(), image: Arc::new(::xfa::fixtures::TINY_GIF.to_vec()) }).unwrap();
    let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let d = ::xfa::data_of(&cos).unwrap();
    assert!(d.text_at(&som_to_path("form[0].page1[0].photo[0]")).unwrap().starts_with("R0lGODlh"));
    assert!(::xfa::read_packets(&cos).unwrap().unwrap().xdp.contains("xfa:contentType=\"image/gif\""));
    assert_eq!(s.get(id).unwrap().page_images(0).len(), 2, "the field's picture (now the GIF) and the logo");
    // Only pictures the form can show; only image fields.
    for (data, declared) in [(::xfa::fixtures::tiny_bmp(false), "image/bmp"), (::xfa::fixtures::tiny_tiff(false), "image/tiff")] {
        s.apply(id, Edit::SetFieldImage { name: "photo".into(), image: Arc::new(data) }).unwrap();
        let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
        assert!(::xfa::read_packets(&cos).unwrap().unwrap().xdp.contains(&format!("xfa:contentType=\"{declared}\"")));
    }
    assert!(s.apply(id, Edit::SetFieldImage { name: "photo".into(), image: Arc::new(b"BM\0\0\0\0".to_vec()) }).is_err());
    assert!(s.apply(id, Edit::SetFieldImage { name: "country".into(), image: Arc::new(::xfa::fixtures::TINY_GIF.to_vec()) }).is_err());
    // One datasets stream per edit, however many steps it took.
    let before = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap().object_numbers().len();
    s.apply(id, Edit::SetFieldImage { name: "photo".into(), image: Arc::new(::xfa::fixtures::TINY_GIF.to_vec()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "pin".into(), value: FieldValue::Text("1".into()) }).unwrap();
    let after = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let datasets = after
        .object_numbers()
        .into_iter()
        .filter(|n| matches!(&*after.get(craft_pdf::cos::ObjRef { num: *n, generation: 0 }), craft_pdf::cos::Object::Stream(st) if st.decoded().is_ok_and(|b| b.starts_with(b"<xfa:datasets"))))
        .count();
    assert!(datasets <= 3, "{datasets} datasets streams (one per edit at most), {before} objects before");
    s.apply(id, Edit::SetFieldImage { name: "photo".into(), image: Arc::new(png) }).unwrap();
    let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    assert!(::xfa::data_of(&cos).unwrap().text_at(&som_to_path("form[0].page1[0].photo[0]")).unwrap().starts_with("iVBOR"));
    // Reopened: the picture and the imported values are what they were.
    let id2 = s.open("again.pdf", None, s.save_bytes(id).unwrap(), None).unwrap();
    let d2 = s.get(id2).unwrap();
    assert_eq!(d2.form.iter().find(|f| f.name == "country").unwrap().value, vec!["FR".to_string()]);
    assert_eq!(d2.page_images(0).len(), 2);
}

/// Importing data into a static form replaces every value, emptying the fields the file
/// doesn't name, and pictures chosen for it reach its data.
#[test]
fn xfa_data_import_on_a_static_form_replaces_every_value_and_pictures_reach_its_data() {
    let original = Arc::new(::xfa::fixtures::static_shell("<form1><page1><name>Ada</name><agree>1</agree></page1></form1>"));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("static.pdf", None, original, None).expect("opens");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name.ends_with(n)).map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(value(&s, "name[0]"), vec!["Ada".to_string()]);
    assert_eq!(value(&s, "agree[0]"), vec!["1".to_string()]);
    // The file names only `name`: `agree` is emptied too, since the data was replaced.
    s.apply(id, Edit::ImportData { name: "d.xml".into(), bytes: Arc::new(b"<form1><page1><name>Bob</name></page1></form1>".to_vec()) }).unwrap();
    assert_eq!(value(&s, "name[0]"), vec!["Bob".to_string()]);
    assert!(value(&s, "agree[0]").is_empty(), "{:?}", value(&s, "agree[0]"));
    let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let d = ::xfa::data_of(&cos).unwrap();
    assert_eq!(d.text_at(&::xfa::som_to_path("form1[0].page1[0].name[0]")), Some("Bob"));
    assert!(d.text_at(&::xfa::som_to_path("form1[0].page1[0].agree[0]")).is_none_or(str::is_empty));
    let xml = String::from_utf8(s.export_data(id, DataFormat::Xml, false, true).unwrap()).unwrap();
    assert!(xml.contains("<name>Bob</name>") && !xml.contains("<agree>1</agree>"), "{xml}");
}

/// A click on an XFA check box or radio button runs its change scripts, then its click scripts,
/// which read the new value, show messages and may ask for the focus; a radio group's run before
/// those of the button now on. All as one undo step. A text field's click script doesn't run when
/// its value changes.
#[test]
fn xfa_check_box_and_radio_button_clicks_run_their_click_scripts() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::toggle_template()));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("toggle.pdf", None, bytes, None).expect("opens");
    // What the scripts have written to the form's log field so far.
    let log = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "log").and_then(|f| f.value.first().cloned()).unwrap_or_default();
    s.apply(id, Edit::SetFieldValue { name: "agree".into(), value: FieldValue::Check(true) }).unwrap();
    assert_eq!(log(&s), "change 1;click 1;", "change, then click, each seeing the new value");
    let out = s.take_js_output(id);
    assert_eq!(out.alerts, [crate::js::Message::plain("Agreed")]);
    assert!(
        out.requests.iter().any(|r| matches!(r, ::js::Request::FocusField { name, .. } if name == "note")),
        "a click may move the focus: {out:?}"
    );
    s.apply(id, Edit::SetFieldValue { name: "agree".into(), value: FieldValue::Check(false) }).unwrap();
    assert_eq!(log(&s), "change 1;click 1;change 0;click 0;", "turning it off is a click too");
    // One undo step takes back the click and what its scripts did.
    s.undo(id).unwrap();
    assert_eq!(log(&s), "change 1;click 1;");
    // A radio group runs each activity's scripts, then the button now on runs its own; the
    // button turned off runs none. Exit scripts follow, the button's first.
    let state = |s: &Session, i: usize| s.get(id).unwrap().form.iter().find(|f| f.name == "answer").and_then(|f| f.widgets.get(i)?.on_state.clone());
    let (yes, no) = (state(&s, 0).expect("yes"), state(&s, 1).expect("no"));
    s.apply(id, Edit::SetFieldValue { name: "answer".into(), value: FieldValue::Radio(Some(no)) }).unwrap();
    assert!(log(&s).ends_with("group change N;no change;group click;no click;no exit;group exit;"), "{}", log(&s));
    s.apply(id, Edit::SetFieldValue { name: "answer".into(), value: FieldValue::Radio(Some(yes)) }).unwrap();
    assert!(log(&s).ends_with("no exit;group exit;group change Y;yes change;group click;yes click;yes exit;group exit;"), "{}", log(&s));
    // A text field's value isn't set by a click.
    s.apply(id, Edit::SetFieldValue { name: "note".into(), value: FieldValue::Text("typed".into()) }).unwrap();
    assert!(!log(&s).contains("note click"), "{}", log(&s));
    // A value set again, unchanged, isn't a click: no click script, no message or request.
    let _ = s.take_js_output(id);
    let seen = log(&s);
    s.apply(id, Edit::SetFieldValue { name: "agree".into(), value: FieldValue::Check(true) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "answer".into(), value: FieldValue::Radio(Some(state(&s, 0).unwrap())) }).unwrap();
    let after = log(&s);
    assert!(!after.get(seen.len()..).unwrap_or_default().contains("click"), "{after}");
    let out = s.take_js_output(id);
    assert!(out.alerts.is_empty() && out.requests.is_empty(), "{out:?}");
    // A batch that turns the check box off twice clicks it once: the second set changes nothing.
    let off = || Edit::SetFieldValue { name: "agree".into(), value: FieldValue::Check(false) };
    let seen = log(&s);
    s.apply(id, Edit::Batch { label: "twice".into(), edits: vec![off(), off()] }).unwrap();
    let after = log(&s);
    assert_eq!(after.get(seen.len()..).unwrap_or_default().matches("click 0;").count(), 1, "{after}");
}

/// Importing data into a dynamic form adds and removes the rows of its repeating subform to
/// match, and the calculations over them run again.
#[test]
fn xfa_data_import_adds_and_removes_rows_of_a_dynamic_form() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::scripted_template()));
    // Raised time limits: a busy machine does not stop the calculations this checks.
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    let id = s.open("rows.pdf", None, bytes, None).expect("opens");
    let names = |s: &Session| s.get(id).unwrap().form.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(names(&s).iter().filter(|n| n.starts_with("amount")).count(), 1);
    let file = "<form><page1><qty>3</qty><table><row><item>a</item><amount>10</amount></row><row><item>b</item><amount>32</amount></row><row><item>c</item><amount>0.5</amount></row></table></page1></form>";
    s.apply(id, Edit::ImportData { name: "rows.xml".into(), bytes: Arc::new(file.as_bytes().to_vec()) }).unwrap();
    assert_eq!(names(&s).iter().filter(|n| n.starts_with("amount")).count(), 3, "{:?}", names(&s));
    assert_eq!(value(&s, "total"), vec!["15".to_string()], "qty 3 × price 5, calculated after the import: {:?}", s.take_js_output(id));
    assert_eq!(value(&s, "grand"), vec!["42.5".to_string()]);
    // More rows than the layout shows (1 000 for one repeating subform): the document says so.
    let rows: String = (0..1010).map(|i| format!("<row><item>r{i}</item><amount>1</amount></row>")).collect();
    let file = format!("<form><page1><qty>1</qty><table>{rows}</table></page1></form>");
    s.apply(id, Edit::ImportData { name: "many.xml".into(), bytes: Arc::new(file.into_bytes()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.errors.iter().chain(out.console.iter()).any(|l| l.contains("1010 rows") && l.contains("first 1000")), "{out:?}");
    // A file with one row takes the others away.
    let file = "<form><page1><qty>1</qty><table><row><item>only</item><amount>7</amount></row></table></page1></form>";
    s.apply(id, Edit::ImportData { name: "one.xml".into(), bytes: Arc::new(file.as_bytes().to_vec()) }).unwrap();
    assert_eq!(names(&s).iter().filter(|n| n.starts_with("amount")).count(), 1, "{:?}", names(&s));
    assert_eq!(value(&s, "grand"), vec!["7".to_string()]);
    // Not an XFA data file on an XFA form: refused with the usual message, nothing changed.
    assert!(s.apply(id, Edit::ImportData { name: "junk.xml".into(), bytes: Arc::new(b"<a><b></a>".to_vec()) }).is_err());
    assert_eq!(value(&s, "grand"), vec!["7".to_string()]);
    // The automation tool's view: export then import through a file round-trips the rows.
    let out = s.export_data(id, DataFormat::Xdp, false, true).unwrap();
    assert!(String::from_utf8_lossy(&out).contains("<item>only</item>"));
}

/// Hundreds of calculations, in JavaScript and FormCalc, run on opening in one engine, and a
/// change recalculates them in one more. The time limits are raised so that a busy machine
/// does not stop them; the next test checks that the limits stop them.
#[test]
fn hundreds_of_xfa_calculations_run_in_one_engine() {
    let (sections, rows) = (10, 20);
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::many_calculations_template(sections, rows)));
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    let engines = ::js::xfa_session::engines_started();
    let started = std::time::Instant::now();
    let id = s.open("many.pdf", None, bytes, None).expect("opens");
    let elapsed = started.elapsed();
    assert_eq!(::js::xfa_session::engines_started() - engines, 1, "the scripts of the opening share one engine");
    let out = s.take_js_output(id);
    assert!(!out.errors.iter().any(|e| e.contains("were skipped") || e.contains("stopped")), "{:?}", out.errors);
    let form = &s.get(id).unwrap().form;
    let totals: Vec<&::forms::Field> = form.iter().filter(|f| f.name.starts_with("total")).collect();
    assert_eq!(totals.len(), sections * rows);
    assert!(totals.iter().all(|f| !f.value.is_empty()), "every row's total was calculated");
    let sums: Vec<&::forms::Field> = form.iter().filter(|f| f.name.starts_with("sum")).collect();
    assert_eq!(sums.len(), sections);
    // 2 × (1 + 2 + … + rows)
    let expect = (rows * (rows + 1)).to_string();
    assert!(sums.iter().all(|f| f.value == vec![expect.clone()]), "{:?}", sums.iter().map(|f| f.value.clone()).collect::<Vec<_>>());
    eprintln!("{} calculate scripts on open in {elapsed:?}", sections * rows + sections);
    // A change recalculates them all again, in one more engine.
    let started = std::time::Instant::now();
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("100".into()) }).unwrap();
    assert_eq!(::js::xfa_session::engines_started() - engines, 2, "the scripts of the change share one engine");
    let out = s.take_js_output(id);
    assert!(!out.errors.iter().any(|e| e.contains("were skipped")), "{:?}", out.errors);
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value, vec!["200".to_string()]);
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "sum").unwrap().value, vec![(rows * (rows + 1) - 2 + 200).to_string()]);
    eprintln!("recalculated after a change in {:?}", started.elapsed());
}

/// The time the scripts of an opening share stops the calculations it has no time for, and
/// says how many were skipped; a change's scripts are stopped the same way.
#[test]
fn the_xfa_open_budget_stops_the_calculations_it_has_no_time_for() {
    let (sections, rows) = (10, 20);
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::many_calculations_template(sections, rows)));
    // A time scale of 0 leaves no time at all: every script is skipped before it starts.
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(0);
    s.set_javascript(true);
    let engines = ::js::xfa_session::engines_started();
    let id = s.open("many.pdf", None, bytes, None).expect("opens");
    let skipped = sections * rows + sections;
    let stopped = format!("The form's scripts were stopped: the scripts took more than 0 seconds; {skipped} more were skipped");
    assert_eq!(s.take_js_output(id).errors, vec![stopped.clone()]);
    let totals = |s: &Session| s.get(id).unwrap().form.iter().filter(|f| f.name.starts_with("total")).map(|f| f.value.clone()).collect::<Vec<_>>();
    assert_eq!(totals(&s).len(), sections * rows);
    assert!(totals(&s).iter().all(Vec::is_empty), "no total was calculated: {:?}", totals(&s));
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("100".into()) }).unwrap();
    assert!(s.take_js_output(id).errors.iter().any(|e| e.starts_with("The form's scripts were stopped: the scripts took more than 0 seconds")));
    assert!(totals(&s).iter().all(Vec::is_empty), "no total was calculated: {:?}", totals(&s));
    assert_eq!(::js::xfa_session::engines_started(), engines, "no script ran, so no engine started");
}

/// Opening lays the form out once after its initialize scripts, not after each one that
/// hides a subform (XFA 3.3 pp. 388, 390: initialize fires once data binding is complete;
/// the layout process has not run yet). Laying it out after every script spent the opening's
/// time on the first few, and a form whose initialize scripts hide its optional pages was
/// saved half initialized: the next opening hid more of it, and reset the data typed into
/// what it hid.
#[test]
fn xfa_initialize_scripts_that_hide_subforms_lay_the_form_out_once() {
    // Shaped like a form with optional extra pages: a check box, then more sections than one
    // event may lay the form out again for, each hiding itself while the box is clear.
    let sections = 60;
    let mut body = String::from(
        r#"<field name="wanted" w="0.3in" h="0.3in"><ui><checkButton/></ui><items><integer>1</integer><integer>0</integer></items><value><integer>0</integer></value></field>"#,
    );
    for n in 0..sections {
        body.push_str(&format!(
            r#"<subform name="extra{n}" layout="tb"><event activity="initialize"><script contentType="application/x-javascript">if (wanted.rawValue == 0) this.presence = "hidden";</script></event><field name="note" w="3in" h="0.3in"><ui><textEdit/></ui></field></subform>"#
        ));
    }
    let tpl = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><occur max="-1"/><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 {body}
</subform>
</template>
</xdp:xdp>
"#
    );
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    let id = s.open("extras.pdf", None, bytes, None).expect("opens");
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let names = |s: &Session, id| s.get(id).unwrap().form.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    let opened = names(&s, id);
    assert!(opened.iter().all(|n| !n.contains("note")), "every extra section is hidden on opening: {opened:?}");
    assert!(opened.iter().any(|n| n.contains("wanted")), "{opened:?}");
    // User input survives repeated saves and openings, with stable field and page counts
    // (strengthened by wireless89 in the review of #4791).
    let wanted = opened.iter().find(|n| n.contains("wanted")).unwrap().clone();
    s.apply(id, Edit::SetFieldValue { name: wanted.clone(), value: FieldValue::Check(true) }).unwrap();
    let pages = s.get(id).unwrap().info.pages.len();
    let mut saved = s.save_bytes(id).unwrap();
    for cycle in 0..3 {
        let again = s.open("again.pdf", None, saved, None).expect("reopens");
        let out = s.take_js_output(again);
        assert!(out.errors.is_empty(), "cycle {cycle}: {out:?}");
        assert_eq!(names(&s, again), opened, "cycle {cycle}: stable fields");
        let doc = s.get(again).unwrap();
        assert_eq!(doc.info.pages.len(), pages, "cycle {cycle}: stable pages");
        assert_eq!(doc.form.iter().find(|f| f.name == wanted).unwrap().value, ["1"], "cycle {cycle}: input survives");
        saved = s.save_bytes(again).unwrap();
    }
}

/// A script that resets several subforms one after another (`xfa.host.resetData` once for
/// each, as forms with optional pages do) resets every one of them, and nothing else; resets
/// in a row are applied together.
#[test]
fn xfa_resets_in_a_row_reset_every_named_subform_and_nothing_else() {
    let sections = 5;
    let mut body = String::from(
        r#"<field name="wanted" w="0.3in" h="0.3in"><ui><checkButton/></ui><items><integer>1</integer><integer>0</integer></items><value><integer>0</integer></value>"#,
    );
    let resets: String = (0..sections).map(|n| format!("xfa.host.resetData('form.extra{n}');")).collect();
    body.push_str(&format!(
        r#"<event activity="initialize"><script contentType="application/x-javascript">{resets} keep.rawValue = "kept";</script></event></field>"#
    ));
    body.push_str(r#"<field name="keep" w="3in" h="0.3in"><ui><textEdit/></ui></field>"#);
    // A field no script touches: the resets must leave what was typed in it.
    body.push_str(r#"<field name="other" w="3in" h="0.3in"><ui><textEdit/></ui><value><text>default</text></value></field>"#);
    for n in 0..sections {
        body.push_str(&format!(
            r#"<subform name="extra{n}" layout="tb"><field name="note" w="3in" h="0.3in"><ui><textEdit/></ui><value><text>default</text></value></field></subform>"#
        ));
    }
    let notes: String = (0..sections).map(|n| format!("<extra{n}><note>typed {n}</note></extra{n}>")).collect();
    let tpl = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><occur max="-1"/><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 {body}
</subform>
</template>
<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><keep>typed</keep><other>typed other</other>{notes}</form></xfa:data></xfa:datasets>
</xdp:xdp>
"#
    );
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    // Without the resets the sections show what was typed.
    let untouched = Arc::new(::xfa::fixtures::shell(&tpl.replace(&resets, "")));
    let plain = s.open("plain.pdf", None, untouched, None).expect("opens");
    let typed: Vec<_> = s.get(plain).unwrap().form.iter().filter(|f| f.name.contains("note")).map(|f| f.value.clone()).collect();
    assert_eq!(typed, (0..sections).map(|n| vec![format!("typed {n}")]).collect::<Vec<_>>());
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let id = s.open("resets.pdf", None, bytes, None).expect("opens");
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let form = &s.get(id).unwrap().form;
    let notes: Vec<_> = form.iter().filter(|f| f.name.contains("note")).map(|f| f.value.clone()).collect();
    assert_eq!(notes.len(), sections, "{form:?}");
    assert!(notes.iter().all(|v| v == &vec!["default".to_string()]), "every section is reset: {notes:?}");
    let keep = form.iter().find(|f| f.name.contains("keep")).map(|f| f.value.clone());
    assert_eq!(keep, Some(vec!["kept".to_string()]), "the script's later write stands");
    let other = form.iter().find(|f| f.name.contains("other")).map(|f| f.value.clone());
    assert_eq!(other, Some(vec!["typed other".to_string()]), "a field outside the named subforms keeps its value");
}

/// The scripts of one event share the form as the engine holds it: a failed script's
/// half-done writes reach nobody, and a script reads the saved value a choice list was given
/// by its shown text.
#[test]
fn xfa_scripts_of_one_event_see_the_form_as_the_engine_holds_it() {
    // In document order: `a` holds 1; `b`'s calculate writes `a` then fails; `c`'s calculate
    // reads `a`. A failed script keeps what it changed before the error, and the next script
    // sees it. And `d` sets a choice list by its shown text: the next script reads the saved
    // value the engine kept.
    let tpl = ::xfa::fixtures::fields_template("<form><page1><country>JP</country></page1></form>").replace(
        r#"<field name="summary" w="3in" h="0.3in" access="readOnly"><ui><textEdit/></ui>"#,
        r#"<field name="a" w="1in" h="0.3in"><ui><numericEdit/></ui><value><integer>1</integer></value></field>
  <field name="b" w="1in" h="0.3in"><ui><numericEdit/></ui><calculate><script contentType="application/x-javascript">a.rawValue = 99; throw new Error("boom");</script></calculate></field>
  <field name="c" w="1in" h="0.3in"><ui><numericEdit/></ui><calculate><script contentType="application/x-javascript">a.rawValue + 1</script></calculate></field>
  <field name="d" w="1in" h="0.3in"><ui><textEdit/></ui><calculate><script contentType="application/x-javascript">country.rawValue = "Canada"; "set"</script></calculate></field>
  <field name="e" w="1in" h="0.3in"><ui><textEdit/></ui><calculate><script>country</script></calculate></field>
  <field name="summary" w="3in" h="0.3in" access="readOnly"><ui><textEdit/></ui>"#,
    );
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("iso.pdf", None, bytes, None).expect("opens");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_default();
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|e| e.contains("boom")), "{out:?}");
    assert_eq!(value(&s, "a"), vec!["99".to_string()], "the failed script's write before the error stands");
    assert_eq!(value(&s, "c"), vec!["100".to_string()]);
    assert_eq!(value(&s, "country"), vec!["CA".to_string()], "shown text mapped to the saved value");
    assert_eq!(value(&s, "e"), vec!["CA".to_string()], "the next script reads the saved value");
    assert_eq!(value(&s, "summary"), vec!["Country: CA".to_string()]);
}

/// A row of dates worked out the way leave forms do it: the calculation checks that the raw value
/// is a whole ISO date, then adds days to the date as `formattedValue` shows it (`YYYYMMDD`).
#[test]
fn xfa_date_arithmetic_reads_the_date_as_its_display_picture_shows_it() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::date_row_template()));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("row.pdf", None, bytes, None).expect("opens");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_default();
    s.apply(id, Edit::SetFieldValue { name: "from".into(), value: FieldValue::Text("20261020".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "days".into(), value: FieldValue::Text("3".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert_eq!(value(&s, "to"), ["20261022"], "{:?}", out.errors);
}

#[test]
fn filling_growable_xfa_text_reflows_and_undo_restores_the_layout() {
    let text: String = (0..150).map(|i| format!("Row{i:03} {}sample\n", "sample ".repeat(8))).collect();
    assert_eq!(text.len(), 10_500);
    for scripted in [false, true] {
        let template = ::xfa::fixtures::growable_text_template(scripted);
        let mut s = Session::new();
        let id = s.open("growing.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
        assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
        s.apply(id, Edit::SetFieldValue { name: "ACTIVIDADES".into(), value: FieldValue::Text(text.clone()) }).unwrap();
        assert_eq!(s.get(id).unwrap().info.pages.len(), 3, "scripted={scripted}");
        let data = ::xfa::data_of(&s.get(id).unwrap().editor.as_ref().unwrap().cos).unwrap();
        assert_eq!(data.text_at(&::xfa::som_to_path("form[0].Page3[0].ACTIVIDADES[0]")), Some(text.as_str()));
        s.undo(id).unwrap();
        assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
        assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "ACTIVIDADES").unwrap().value, vec!["Short"]);
        s.redo(id).unwrap();
        assert_eq!(s.get(id).unwrap().info.pages.len(), 3);
    }
}

/// Typing text that makes a growable field take another page lays the form out again, and its
/// layout:ready scripts run again, reading the new page count.
#[test]
fn layout_ready_scripts_run_again_after_text_grows_the_form() {
    let template = ::xfa::fixtures::growable_text_template(false).replacen(
        "<pageSet>",
        r#"<event activity="ready" ref="$layout"><script contentType="application/x-javascript">xfa.form.form.pages.rawValue = String(xfa.layout.pageCount());</script></event><field name="pages" w="1in" h="0.3in"><ui><textEdit/></ui></field><pageSet>"#,
        1,
    );
    let text: String = (0..150).map(|i| format!("Row{i:03} {}sample\n", "sample ".repeat(8))).collect();
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("growing.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let pages = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "pages").map(|f| f.value.clone()).unwrap_or_default();
    let before = s.get(id).unwrap().info.pages.len();
    assert_eq!(pages(&s), vec![before.to_string()]);
    s.apply(id, Edit::SetFieldValue { name: "ACTIVIDADES".into(), value: FieldValue::Text(text) }).unwrap();
    let after = s.get(id).unwrap().info.pages.len();
    assert_eq!(after, before + 1, "the text takes another page");
    assert_eq!(pages(&s), vec![after.to_string()], "layout:ready read the new page count");
}

/// An edit whose change script runs away runs no more of the form's scripts, even when its text
/// lays the form out again: the layout:ready scripts that a new layout runs wait, and the scripts
/// turn off once the edit is done.
#[test]
fn a_new_layout_after_a_runaway_change_script_runs_no_layout_ready_scripts() {
    let template = ::xfa::fixtures::growable_text_template(false)
        .replacen(
            "<pageSet>",
            r#"<event activity="ready" ref="$layout"><script contentType="application/x-javascript">xfa.form.form.log.rawValue = (xfa.form.form.log.rawValue || "") + "L";</script></event><field name="log" w="1in" h="0.3in"><ui><textEdit/></ui></field><pageSet>"#,
            1,
        )
        .replacen(
            r#"<field name="ACTIVIDADES" w="540pt" minH="207.017mm">"#,
            r#"<field name="ACTIVIDADES" w="540pt" minH="207.017mm"><event activity="exit"><script contentType="application/x-javascript">function f() { for (var j = 0; j &lt; 99999; j++) {} } for (var k = 0; k &lt; 5000; k++) f();</script></event>"#,
            1,
        );
    let text: String = (0..150).map(|i| format!("Row{i:03} {}sample\n", "sample ".repeat(8))).collect();
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("growing.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let log = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "log").map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(log(&s), vec!["L".to_string()], "layout:ready ran once on opening");
    let before = s.get(id).unwrap().info.pages.len();
    s.apply(id, Edit::SetFieldValue { name: "ACTIVIDADES".into(), value: FieldValue::Text(text) }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), before + 1, "the text still takes another page");
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|e| e.contains("abandoned")), "{:?}", out.errors);
    assert!(s.get(id).unwrap().xfa_scripts_off());
    assert_eq!(log(&s), vec!["L".to_string()], "no layout:ready run after the runaway");
}

/// A check box's change script that shows a hidden section lays the form out onto a second
/// page: the view's pages and fields are rebuilt, the file saves and reopens, undo and redo
/// rebuild them too, and hiding the section again takes the page away.
#[test]
fn an_xfa_script_that_shows_a_section_adds_its_page_and_undo_takes_it_away() {
    let template = ::xfa::fixtures::presence_growth_template(false, "", "", "");
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("grow.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let pages = |s: &Session| s.get(id).unwrap().info.pages.len();
    let fields = |s: &Session| s.get(id).unwrap().info.fields.len();
    assert_eq!(pages(&s), 1);
    let before = fields(&s);
    assert!(s.get(id).unwrap().info.fields.iter().all(|f| f.name != "d1"), "a hidden section has no widgets");
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    let out = s.take_js_output(id);
    assert_eq!(pages(&s), 2, "{:?}", out.errors);
    assert_eq!(last_scope(&s, id), crate::history::Scope::Full);
    assert_eq!(fields(&s), s.get(id).unwrap().form.len(), "the field list is the form's");
    assert!(fields(&s) > before);
    for name in ["d1", "d2"] {
        let (page, rect) = field_place(&s, id, name);
        assert_eq!(page, Some(1), "{name}");
        assert!(rect.is_some(), "{name}");
    }
    saves_and_reopens(&mut s, id, 2);
    // A value typed into the new section lays nothing out: only the values are refreshed.
    s.apply(id, Edit::SetFieldValue { name: "d1".into(), value: FieldValue::Text("typed".into()) }).unwrap();
    assert_eq!(last_scope(&s, id), crate::history::Scope::Form);
    assert_eq!(pages(&s), 2);
    s.undo(id).unwrap();
    s.undo(id).unwrap();
    assert_eq!(pages(&s), 1);
    assert_eq!(fields(&s), before);
    saves_and_reopens(&mut s, id, 1);
    s.redo(id).unwrap();
    assert_eq!(pages(&s), 2);
    assert_eq!(field_place(&s, id, "d2").0, Some(1));
    saves_and_reopens(&mut s, id, 2);
    // Hidden again: the form shrinks back to one page.
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(false) }).unwrap();
    assert_eq!(pages(&s), 1);
    assert_eq!(fields(&s), before);
    saves_and_reopens(&mut s, id, 1);
}

/// A relayout that keeps the page count still replaces the pages: a field the shown section
/// pushes onto the second page is placed there in the view.
#[test]
fn an_xfa_script_relayout_that_keeps_the_page_count_moves_fields_in_the_view() {
    let after = r#"<field name="late" w="3in" h="0.5in"><ui><textEdit/></ui></field><draw name="tail" w="7.5in" h="2in"><value><text>Tail</text></value></draw>"#;
    let template = ::xfa::fixtures::presence_growth_template(false, "", after, "");
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("moves.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
    assert_eq!(field_place(&s, id, "late").0, Some(0));
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2, "{:?}", s.take_js_output(id).errors);
    let (page, rect) = field_place(&s, id, "late");
    assert_eq!(page, Some(1));
    let widget = s.get(id).unwrap().form.iter().find(|f| f.name == "late").unwrap().widgets[0].rect;
    assert_eq!(rect, Some(widget.map(|v| v as f32)), "the view has the new widget's place");
    s.undo(id).unwrap();
    assert_eq!(field_place(&s, id, "late").0, Some(0));
    saves_and_reopens(&mut s, id, 2);
}

/// A reset whose calculations hide the section lays the form out again too.
#[test]
fn an_xfa_reset_whose_calculations_hide_a_section_takes_its_page_away() {
    let template = ::xfa::fixtures::presence_growth_template(true, "", "", "");
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("reset.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 1);
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2, "{:?}", s.take_js_output(id).errors);
    s.apply(id, Edit::ResetForm { names: None }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 1, "{:?}", s.take_js_output(id).errors);
    assert_eq!(last_scope(&s, id), crate::history::Scope::Full);
    saves_and_reopens(&mut s, id, 1);
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
}

/// Two relayouts in one event, and a script that fails after them: the form was still laid
/// out again, so the view is rebuilt.
#[test]
fn an_xfa_event_that_lays_out_twice_then_fails_still_rebuilds_the_view() {
    let template = ::xfa::fixtures::presence_growth_template(false, "", "", r#"xfa.layout.relayout(); throw new Error("late failure");"#);
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("twice.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|e| e.contains("late failure")), "{:?}", out.errors);
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
    assert_eq!(last_scope(&s, id), crate::history::Scope::Full);
    saves_and_reopens(&mut s, id, 2);
}

/// A picture chosen for an image field lays the form out again from its data.
#[test]
fn an_xfa_picture_lays_the_form_out_again_and_rebuilds_the_view() {
    let after = r#"
        <field name="photo" w="1in" h="0.3in"><ui><imageEdit/></ui></field>
        <event activity="ready" ref="$layout"><script contentType="application/x-javascript">
            app.runtimeHighlight = true;
        </script></event>"#;
    let template = ::xfa::fixtures::presence_growth_template(false, "", after, "");
    let bytes = Arc::new(::xfa::fixtures::shell(&template));
    for javascript in [false, true] {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        s.set_javascript(javascript);
        let id = s.open("photo.pdf", None, bytes.clone(), None).unwrap();
        s.take_js_output(id);
        s.set_field_highlight(false);
        s.apply(id, Edit::SetFieldImage { name: "photo".into(), image: Arc::new(::xfa::fixtures::TINY_GIF.to_vec()) }).unwrap();
        let output = s.take_js_output(id);
        assert_eq!(last_scope(&s, id), crate::history::Scope::Full, "JavaScript enabled: {javascript}, errors: {:?}", output.errors);
        assert_eq!(output.requests.contains(&crate::js::Request::Highlight(true)), javascript, "{output:?}");
        saves_and_reopens(&mut s, id, 1);
    }
}

/// Text growth, then a script: each lays the form out onto one more page, and it saves.
#[test]
fn xfa_text_growth_then_a_script_relayout_both_add_pages() {
    let before = r#"<field name="notes" w="7.5in" minH="0.5in"><ui><textEdit multiLine="1"/></ui></field>"#;
    let template = ::xfa::fixtures::presence_growth_template(false, before, "", "");
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("mixed.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 1);
    let notes: String = (1..=60).map(|i| format!("line {i}\n")).collect();
    s.apply(id, Edit::SetFieldValue { name: "notes".into(), value: FieldValue::Text(notes) }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
    saves_and_reopens(&mut s, id, 2);
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 3, "{:?}", s.take_js_output(id).errors);
    saves_and_reopens(&mut s, id, 3);
}

/// Bookmarks and named destinations that name a dynamic form's page follow the pages a
/// re-layout replaces them with: the placeholder page is laid out onto a real one, and
/// typing into a growable field lays the form out onto a second; each time, the bookmarks
/// and the named destinations resolve to the first of the pages the layout wrote, not the
/// page it replaced.
#[test]
fn xfa_relayout_keeps_bookmarks_and_named_destinations_on_the_pages_it_writes() {
    let before = r#"<field name="notes" w="7.5in" minH="0.5in"><ui><textEdit multiLine="1"/></ui></field>"#;
    let template = ::xfa::fixtures::presence_growth_template(false, before, "", "");
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("dests.pdf", None, Arc::new(::xfa::fixtures::dests_shell(&template)), None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 1, "{:?}", s.take_js_output(id).errors);
    let pages = dest_pages(&s, id);
    assert_eq!(pages, vec![Some(0); 4], "the bookmarks and named destinations are on the first page the layout wrote");
    let notes: String = (1..=60).map(|i| format!("line {i}\n")).collect();
    s.apply(id, Edit::SetFieldValue { name: "notes".into(), value: FieldValue::Text(notes) }).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
    let pages = dest_pages(&s, id);
    assert_eq!(pages, vec![Some(0); 4], "the bookmarks and named destinations follow the first page to the second layout");
    saves_and_reopens(&mut s, id, 2);
}

#[test]
fn xfa_text_growth_refreshes_widget_geometry_but_fixed_height_fields_keep_their_widgets() {
    for fixed in [false, true] {
        let size = if fixed { r#"h="30pt""# } else { r#"minH="20pt""# };
        let template = ::xfa::fixtures::growable_text_template(false).replace(r#"minH="207.017mm""#, size);
        let mut s = Session::new();
        let id = s.open("geometry.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
        let field = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "ACTIVIDADES").unwrap().clone();
        let before = field(&s);
        s.apply(id, Edit::SetFieldValue { name: "ACTIVIDADES".into(), value: FieldValue::Text("Line\n".repeat(10)) }).unwrap();
        let after = field(&s);
        assert_eq!(s.get(id).unwrap().info.pages.len(), 2);
        if fixed {
            assert_eq!(before.obj, after.obj, "fixed-height fields must not trigger layout");
            assert_eq!(before.widgets[0].rect, after.widgets[0].rect);
        } else {
            assert_ne!(before.obj, after.obj);
            assert!(after.widgets[0].rect[3] - after.widgets[0].rect[1] > before.widgets[0].rect[3] - before.widgets[0].rect[1]);
            assert_eq!(
                s.get(id).unwrap().info.fields.iter().find(|f| f.name == "ACTIVIDADES").unwrap().value.as_deref(),
                Some("Line\n".repeat(10).trim_end())
            );
        }
        s.undo(id).unwrap();
        assert_eq!(field(&s).widgets[0].rect, before.widgets[0].rect);
        s.redo(id).unwrap();
        assert_eq!(field(&s).widgets[0].rect, after.widgets[0].rect);
    }
}

#[test]
fn xfa_text_that_cannot_sync_to_structured_data_is_not_replaced_by_a_relayout() {
    let template = ::xfa::fixtures::growable_text_template(false)
        .replace("<ACTIVIDADES>Short</ACTIVIDADES>", "<ACTIVIDADES><nested>Short</nested></ACTIVIDADES>");
    let mut s = Session::new();
    let id = s.open("structured.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let text = "Keep this accepted value\n".repeat(150);
    s.apply(id, Edit::SetFieldValue { name: "ACTIVIDADES".into(), value: FieldValue::Text(text.clone()) }).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.pages.len(), 2);
    assert_eq!(doc.form.iter().find(|f| f.name == "ACTIVIDADES").unwrap().value, vec![text]);
    assert!(doc.xfa_warnings.iter().any(|w| w.contains("structured content")));
}

#[test]
fn xfa_structured_data_whitespace_edits_survive_without_stale_relayout() {
    let template = ::xfa::fixtures::growable_text_template(false)
        .replace("<ACTIVIDADES>Short</ACTIVIDADES>", "<ACTIVIDADES><nested>Short</nested></ACTIVIDADES>");
    for text in ["Short\n", "\nShort", " Short ", "\tShort\t"] {
        let mut s = Session::new();
        let id = s.open("structured.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
        let field = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "ACTIVIDADES").unwrap().clone();
        let before = field(&s);
        s.apply(id, Edit::SetFieldValue { name: "ACTIVIDADES".into(), value: FieldValue::Text(text.into()) }).unwrap();
        assert_eq!(field(&s).value, vec![text], "the accepted whitespace must not be replaced from stale datasets");
        assert_eq!(field(&s).obj, before.obj, "a skipped data write must not rebuild the widgets");
        let doc = s.get(id).unwrap();
        assert!(doc.dirty);
        assert!(doc.xfa_warnings.iter().any(|w| w.contains("structured content")), "{:?}", doc.xfa_warnings);
        let cos = craft_pdf::cos::Document::open(doc.bytes.clone()).unwrap();
        let xdp = ::xfa::read_packets(&cos).unwrap().unwrap().xdp;
        assert!(xdp.contains("<ACTIVIDADES><nested>Short</nested></ACTIVIDADES>"));
        s.undo(id).unwrap();
        assert_eq!(field(&s).value, before.value);
        s.redo(id).unwrap();
        assert_eq!(field(&s).value, vec![text]);
    }
}

/// A script that fails partway keeps what it did before the error, as JavaScript does: a form
/// whose check box opens the next boxes and then trips over an object the form no longer has
/// still opens them (DA Form 31's leave types).
#[test]
fn an_xfa_script_that_fails_partway_keeps_what_it_changed_before_the_error() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::partly_failing_script_template()));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("form.pdf", None, bytes, None).expect("opens");
    let field = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).cloned();
    assert!(field(&s, "leave").is_some_and(|f| f.flags & 1 != 0), "protected until `kind` is checked");
    assert!(field(&s, "details").is_none(), "invisible: not laid out");
    s.take_js_output(id);
    s.apply(id, Edit::SetFieldValue { name: "kind".into(), value: FieldValue::Check(true) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|e| e.contains("kind") && e.contains("change")), "the error is still reported: {out:?}");
    assert!(field(&s, "leave").is_some_and(|f| f.flags & 1 == 0), "opened before the error");
    assert!(field(&s, "details").is_some(), "shown before the error");
    s.apply(id, Edit::SetFieldValue { name: "leave".into(), value: FieldValue::Check(true) }).expect("can be checked now");
}

/// A laid-out XFA form tabs the way its template's traversal says: the probe form, which
/// another viewer tabs `start A2 A3 A4 A1 B1 B3 B2 B4 C3 D1 D4 D6 finish C1 C2`.
#[test]
fn xfa_forms_tab_in_their_templates_traversal_order() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::traversal_template()));
    let mut s = Session::new();
    let id = s.open("tab.pdf", None, bytes, None).unwrap();
    let doc = s.get(id).unwrap();
    let mut tabs: Vec<(usize, &str)> = doc.form.iter().flat_map(|f| f.widgets.iter().map(move |w| (w.tab, f.name.as_str()))).collect();
    tabs.sort_unstable();
    let names: Vec<&str> = tabs.iter().map(|t| t.1).filter(|n| !["log", "D5"].contains(n)).collect();
    assert_eq!(names, ["start", "A2", "A3", "A4", "A1", "B1", "B3", "B2", "B4", "C3", "D1", "D4", "D6", "finish", "C1", "C2"]);
}

/// A scripted form end to end: initialize and calculate on open, recalculation after a change,
/// a failing validation's message, buttons that add and remove rows and show messages, a check
/// box that shows a subform (undoable), FormCalc, and a save and reopen that keep it all.
#[test]
fn repeated_xfa_print_buttons_run_their_click_script() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::repeated_print_button_template()));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("print.pdf", None, bytes, None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 3);
    for name in ["PrintButton1", "PrintButton1_2", "PrintButton1_3"] {
        let out = s.run_javascript(id, "throw new Error('AcroForm fallback ran')", Some(name)).unwrap();
        assert_eq!(out.error, None, "{name}: {out:?}");
        assert_eq!(out.requests, vec![::js::Request::Print], "{name}: {out:?}");
    }
}

/// A button on the page master runs its click script as the copy on the page that was clicked:
/// the field it writes next to it changes on that page only.
#[test]
fn a_page_master_button_writes_the_field_on_its_own_page() {
    let template = ::xfa::fixtures::repeated_print_button_template().replace(
        "</pageArea>",
        r#"<field name="stamp" x="200pt" y="24pt" w="100pt" h="25pt"><ui><textEdit/></ui></field>
  <field name="mark" x="320pt" y="24pt" w="80pt" h="25pt"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">stamp.rawValue = "clicked";</script></event>
  </field>
 </pageArea>"#,
    );
    let bytes = Arc::new(::xfa::fixtures::shell(&template));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("stamp.pdf", None, bytes, None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 3);
    let out = s.run_javascript(id, "throw new Error('AcroForm fallback ran')", Some("mark_2")).unwrap();
    assert_eq!(out.error, None, "{out:?}");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
    assert_eq!(value(&s, "stamp_2"), vec!["clicked".to_string()], "the page clicked");
    for other in ["stamp", "stamp_3"] {
        assert_ne!(value(&s, other), vec!["clicked".to_string()], "{other} is on another page");
    }
}

/// An initialize script that hides the last page's subform takes a page away; the page-master
/// button of that page, listed to initialize before it went, doesn't run with `this` at the
/// form instead and hide all of it.
#[test]
fn a_page_master_script_of_a_page_gone_does_not_hide_the_form() {
    let template = ::xfa::fixtures::repeated_print_button_template()
        .replace(
            r#"<caption><value><text>Print form</text></value></caption>"#,
            r#"<caption><value><text>Print form</text></value></caption>
   <event activity="initialize"><script contentType="application/x-javascript">this.presence = "hidden";</script></event>"#,
        )
        .replace(
            r#"<subform name="page3" layout="tb"><breakBefore targetType="pageArea"/>"#,
            r#"<subform name="page3" layout="tb"><breakBefore targetType="pageArea"/>
 <event activity="initialize"><script contentType="application/x-javascript">this.presence = "hidden";</script></event>"#,
        );
    let bytes = Arc::new(::xfa::fixtures::shell(&template));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("gone.pdf", None, bytes, None).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.info.pages.len(), 2, "page 3 is hidden");
    for note in ["note1", "note2"] {
        assert!(doc.form.iter().any(|f| f.name == note), "{note} is still shown");
    }
}

/// An XFA form's scripts initialize, calculate, validate, show subforms and add and remove rows,
/// with undo and save/reopen.
#[test]
fn xfa_scripts_initialize_calculate_validate_toggle_and_add_rows() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::scripted_template()));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("scripted.pdf", None, bytes, None).expect("opens");
    let add_row = s.get(id).unwrap().form.iter().find(|f| f.name == "addRow").expect("the XFA button is in the form snapshot");
    assert!(matches!(add_row.button.as_ref(), Some(::forms::af::ButtonAction::Script(_))));
    let value = |s: &Session, n: &str| {
        s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_else(|| panic!("no field {n}"))
    };
    let names = |s: &Session| s.get(id).unwrap().form.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    // On open: the initialize script set qty, the calculations ran, nothing is dirty.
    assert_eq!(value(&s, "qty"), vec!["2".to_string()]);
    assert_eq!(value(&s, "total"), vec!["10".to_string()], "{:?}", s.take_js_output(id));
    assert_eq!(value(&s, "grand"), vec!["0".to_string()]);
    assert!(!s.get(id).unwrap().xfa_scripts_off());
    assert!(!s.get(id).unwrap().dirty);
    assert!(!names(&s).iter().any(|n| n == "note"), "details is hidden");
    // A change recalculates.
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("3".into()) }).unwrap();
    assert_eq!(value(&s, "total"), vec!["15".to_string()], "{:?}", s.take_js_output(id));
    // A failing validate script shows its message; the value stays, as in Acrobat.
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("500".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.alerts.iter().any(|a| a.text == "Quantity must be 100 or less"), "{out:?}");
    assert_eq!(value(&s, "total"), vec!["2500".to_string()]);
    // A button adds a row: new fields, same page, one undo step.
    let before = names(&s).len();
    let o = s.run_javascript(id, "", Some("addRow")).unwrap();
    assert_eq!(o.error, None);
    let after = names(&s);
    assert_eq!(after.len(), before + 2, "{after:?}");
    assert!(after.iter().any(|n| n == "amount_2"));
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run form script"));
    s.apply(id, Edit::SetFieldValue { name: "amount".into(), value: FieldValue::Text("10".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "amount_2".into(), value: FieldValue::Text("32".into()) }).unwrap();
    assert_eq!(value(&s, "grand"), vec!["42".to_string()], "{:?}", s.take_js_output(id));
    // Message boxes reach the viewer.
    let o = s.run_javascript(id, "", Some("hello")).unwrap();
    assert_eq!(o.alerts, vec![crate::js::Message::plain("Hello 500")]);
    // The check box shows the hidden subform; undo hides it again.
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    assert!(names(&s).iter().any(|n| n == "note"), "{:?} {:?}", names(&s), s.take_js_output(id));
    s.undo(id).unwrap();
    assert!(!names(&s).iter().any(|n| n == "note"));
    s.redo(id).unwrap();
    assert!(names(&s).iter().any(|n| n == "note"));
    // Removing the row takes its amount out of the sum.
    s.run_javascript(id, "", Some("removeRow")).unwrap();
    assert!(!names(&s).iter().any(|n| n == "amount_2"));
    assert_eq!(value(&s, "grand"), vec!["10".to_string()]);
    // FormCalc scripts run too.
    let o = s.run_javascript(id, "", Some("legacy")).unwrap();
    assert_eq!(o.error, None);
    assert_eq!(o.alerts, vec![crate::js::Message::plain("FormCalc")]);
    // Saved and reopened: the visible subform, the values and the rows are what they were.
    let saved = s.save_bytes(id).unwrap();
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    let n2: Vec<&str> = d2.form.iter().map(|f| f.name.as_str()).collect();
    assert!(n2.contains(&"note") && !n2.contains(&"amount_2"), "{n2:?}");
    assert_eq!(d2.form.iter().find(|f| f.name == "grand").unwrap().value, vec!["10".to_string()]);
    assert_eq!(d2.form.iter().find(|f| f.name == "qty").unwrap().value, vec!["500".to_string()]);
    assert!(!d2.dirty);
}

/// An XFA button's click returns only what the click produced. The alerts and errors of the
/// scripts that ran on open stay in the document's output.
#[test]
fn an_xfa_click_returns_only_its_own_script_output() {
    let template = ::xfa::fixtures::scripted_template()
        .replace("if (qty.rawValue === null) qty.rawValue = 2;", "qty.rawValue = 2; xfa.host.messageBox('opened'); throw new Error('open failed');");
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("xfa.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let o = s.run_javascript(id, "", Some("hello")).unwrap();
    assert_eq!(o.alerts.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), ["Hello 2"]);
    assert!(o.error.is_none(), "{o:?}");
    let out = s.take_js_output(id);
    assert_eq!(out.alerts.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), ["opened"]);
    assert!(out.errors.iter().any(|e| e.contains("open failed")), "{out:?}");
    // A click whose script fails returns that error, and the next click does not repeat it.
    let broken = ::xfa::fixtures::scripted_template().replace(r#"xfa.host.messageBox("Hello " + qty.rawValue);"#, "throw new Error('click failed');");
    let id = s.open("broken.pdf", None, Arc::new(::xfa::fixtures::shell(&broken)), None).unwrap();
    s.take_js_output(id);
    assert!(s.run_javascript(id, "", Some("hello")).unwrap().error.is_some_and(|e| e.contains("click failed")));
    assert!(s.run_javascript(id, "", Some("legacy")).unwrap().error.is_none());
}

/// A repeating table inside an area of a positioned page (as in real Designer forms): every
/// row is laid out, the values Adobe wrote (under the area's parent: areas are
/// not data scopes) are read, a FormCalc total over all rows computes, and what is filled here
/// is written back where Adobe's viewers read it, with no element for the area.
#[test]
fn xfa_rows_in_areas_are_laid_out_read_calculated_and_written_where_adobe_binds_them() {
    let data = "<form><page><table><row><reason>Regular</reason><days>4</days></row><row><reason/><days/></row><row><reason/><days/></row></table><carried>5</carried></page></form>";
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::leave_template(data)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("leave.pdf", None, bytes, None).expect("opens");
    let value = |s: &Session, n: &str| {
        s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("no field {n}")).value.first().cloned().unwrap_or_default()
    };
    let names = |s: &Session| s.get(id).unwrap().form.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    // Three rows (occur min="3"), not one.
    assert_eq!(names(&s).iter().filter(|n| n.starts_with("reason")).count(), 3, "{:?}", names(&s));
    // Adobe's data, bound past the area.
    assert_eq!((value(&s, "reason"), value(&s, "days"), value(&s, "carried")), ("Regular".into(), "4".into(), "5".into()));
    // The total walks rows 0 to 2: 5 + 30 - 4.
    assert_eq!(value(&s, "rest"), "31", "{:?}", s.take_js_output(id));
    // A second regular row recalculates it.
    s.apply(id, Edit::SetFieldValue { name: "reason_2".into(), value: FieldValue::Text("Regular".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "days_2".into(), value: FieldValue::Text("2".into()) }).unwrap();
    assert_eq!(value(&s, "rest"), "29", "{:?}", s.take_js_output(id));
    assert!(s.take_js_output(id).errors.is_empty());
    // Written where Adobe reads it: no element for the area, the rows under the table.
    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let d = ::xfa::data_of(&cos).unwrap();
    let path = |som: &str| ::xfa::som_to_path(som);
    assert_eq!(d.count(&path("form[0].page[0]"), "box"), 0, "an element for the area was written");
    assert_eq!(d.count(&path("form[0].page[0].table[0]"), "row"), 3);
    assert_eq!(d.text_at(&path("form[0].page[0].table[0].row[1].days[0]")), Some("2"));
    assert_eq!(d.text_at(&path("form[0].page[0].rest[0]")), Some("29"));
    // Reopened, the values come back from that data.
    let mut s2 = Session::new().with_clock(|| 1_700_000_000);
    s2.set_javascript(true);
    let id2 = s2.open("again.pdf", None, s.get(id).unwrap().bytes.clone(), None).expect("reopens");
    let v2 = |n: &str| s2.get(id2).unwrap().form.iter().find(|f| f.name == n).unwrap().value.first().cloned().unwrap_or_default();
    assert_eq!((v2("days_2"), v2("rest")), ("2".into(), "29".into()));
}

#[test]
fn a_value_a_script_sets_reaches_every_field_bound_to_the_same_data_node() {
    // `carried` inside the area and a second `carried` outside it bind to one data node (areas
    // are not data scopes). In document order: `setter` writes the inner one, `echo` reads the
    // outer one in the same event, and the saved data holds the one value.
    let tpl = ::xfa::fixtures::leave_template("<form><page><carried>5</carried></page></form>")
        .replace(
            r#"    <field name="rest" y="2.5in" w="2in" h="0.3in" access="readOnly">"#,
            r#"    <field name="setter" y="3in" w="2in" h="0.3in"><ui><numericEdit/></ui><calculate><script>carried = 9
9</script></calculate></field>
    <field name="rest" y="2.5in" w="2in" h="0.3in" access="readOnly">"#,
        )
        .replace(
            "  </subform>\n </subform>\n</subform>",
            r#"  </subform>
  <field name="carried" y="8.2in" w="2in" h="0.3in"><ui><numericEdit/></ui></field>
  <field name="echo" y="8.5in" w="2in" h="0.3in"><ui><numericEdit/></ui><calculate><script>carried + 0</script></calculate></field>
 </subform>
</subform>"#,
        );
    assert!(tpl.contains("name=\"echo\"") && tpl.contains("name=\"setter\""), "the fixture was reshaped");
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("shared.pdf", None, bytes, None).expect("opens");
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{out:?}");
    let values = |s: &Session, id: DocId, n: &str| {
        s.get(id).unwrap().form.iter().filter(|f| f.name.starts_with(n)).map(|f| f.value.join("")).collect::<Vec<_>>()
    };
    assert_eq!(values(&s, id, "carried"), vec!["9".to_string(), "9".to_string()], "both fields show the node's value");
    assert_eq!(values(&s, id, "echo"), vec!["9".to_string()], "read in the same event the setter ran in");
    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let d = ::xfa::data_of(&cos).unwrap();
    assert_eq!(d.text_at(&::xfa::som_to_path("form[0].page[0].carried[0]")), Some("9"));
    assert_eq!(d.count(&::xfa::som_to_path("form[0].page[0]"), "carried"), 1, "one data node");
    // The inner field hidden (no widget): the outer widget still takes the node's value, and
    // an unrelated edit does not write the old value back over it.
    let hidden =
        Arc::new(::xfa::fixtures::shell(&tpl.replace(r#"<field name="carried" y="1.5in""#, r#"<field name="carried" presence="hidden" y="1.5in""#)));
    let id = s.open("hidden.pdf", None, hidden, None).expect("opens");
    assert_eq!(values(&s, id, "carried"), vec!["9".to_string()]);
    assert_eq!(values(&s, id, "echo"), vec!["9".to_string()]);
    s.apply(id, Edit::SetFieldValue { name: "allowance".into(), value: FieldValue::Text("31".into()) }).unwrap();
    assert_eq!(values(&s, id, "carried"), vec!["9".to_string()]);
    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    assert_eq!(::xfa::data_of(&cos).unwrap().text_at(&::xfa::som_to_path("form[0].page[0].carried[0]")), Some("9"));
    // A check box bound to the node a text field sets: checked by its own on state.
    let checkbox = Arc::new(::xfa::fixtures::shell(&tpl.replace(
        r#"<field name="carried" y="1.5in" w="2in" h="0.3in"><ui><numericEdit/></ui></field>"#,
        r#"<field name="carried" y="1.5in" w="2in" h="0.3in"><ui><checkButton/></ui><items><integer>9</integer><integer>0</integer></items></field>"#,
    )));
    let id = s.open("check.pdf", None, checkbox, None).expect("opens");
    let carried: Vec<(::forms::FieldKind, Vec<String>)> =
        s.get(id).unwrap().form.iter().filter(|f| f.name.starts_with("carried")).map(|f| (f.kind, f.value.clone())).collect();
    assert_eq!(
        carried,
        vec![(::forms::FieldKind::CheckBox, vec!["9".to_string()]), (::forms::FieldKind::Text, vec!["9".to_string()])],
        "{carried:?}"
    );
}

#[test]
fn flattening_an_xfa_form_bakes_its_pages_and_takes_the_xfa_out() {
    let data = "<form><page1><country>JP</country><langs>English\nSpanish</langs></page1></form>";
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::fields_template(data)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("fields.pdf", None, bytes, None).expect("opens");
    assert_eq!(s.get(id).unwrap().info.xfa, Some(render::Xfa::Dynamic));
    s.apply(id, Edit::SetFieldValue { name: "other".into(), value: FieldValue::Text("typed here".into()) }).unwrap();
    s.apply(id, Edit::Flatten { comments: false, fields: true }).unwrap();
    let d = s.get(id).unwrap();
    assert!(d.form.is_empty(), "no fields remain");
    assert_eq!(d.info.xfa, None, "no longer an XFA form: Adobe's viewers show the baked pages");
    assert!(d.xfa.is_none());
    let texts = page_texts(&s, id).join("\n");
    for want in ["Japan", "typed here", "Country: JP", "12345"] {
        assert!(texts.contains(want), "{want} is page content now: {texts}");
    }
    // Saved and reopened: a plain PDF, the same page content, nothing of the XFA left.
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    assert!(::xfa::read_packets(&cos).unwrap().is_none());
    let id2 = s.open("flat.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    assert_eq!((d2.info.xfa, d2.form.len()), (None, 0));
    assert!(page_texts(&s, id2).join("\n").contains("typed here"));
    // Undone, the form is a laid-out XFA form again.
    s.undo(id).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.info.xfa, Some(render::Xfa::Dynamic));
    assert_eq!(d.form.iter().find(|f| f.name == "other").unwrap().value, vec!["typed here".to_string()]);
    // Flattening comments alone leaves the XFA form as it is.
    s.apply(id, Edit::Flatten { comments: true, fields: false }).unwrap();
    assert_eq!(s.get(id).unwrap().info.xfa, Some(render::Xfa::Dynamic));
}

#[test]
fn a_dynamic_xfa_form_that_was_never_laid_out_keeps_its_xfa_and_the_user_is_told_what_went() {
    // A template that can't be read: the form keeps its placeholder page and its XFA.
    let broken = "<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"><template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\"><subform name=\"form\"</template></xdp:xdp>";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("broken.pdf", None, Arc::new(::xfa::fixtures::shell(broken)), None).expect("opens");
    assert_eq!(s.get(id).unwrap().info.xfa, Some(render::Xfa::Dynamic));
    assert!(s.get(id).unwrap().xfa.is_none(), "not laid out");
    assert!(s.apply(id, Edit::XfaToStatic).is_err(), "nothing to keep");
    s.apply(id, Edit::Flatten { comments: false, fields: true }).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.info.xfa, Some(render::Xfa::Dynamic), "the XFA stays: Adobe can still render the form");
    assert!(d.info.warnings.iter().any(|w| w.contains("The XFA was kept")), "{:?}", d.info.warnings);
    // A laid-out form with data no field holds: converting says what went with the XFA, and
    // the note stays on the document, while the XFA's own warnings go; undo brings those back.
    let data = "<form><page1><country>JP</country><nobody>holds this</nobody></page1></form>";
    s.set_javascript(true);
    let id = s.open("fields.pdf", None, Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::fields_template(data))), None).unwrap();
    let before: Vec<String> = s.get(id).unwrap().info.warnings.clone();
    assert!(before.iter().any(|w| w.contains("scripts changed it on opening")), "an XFA-only warning: {before:?}");
    s.apply(id, Edit::XfaToStatic).unwrap();
    let w = s.get(id).unwrap().info.warnings.clone();
    assert!(w.iter().any(|n| n.starts_with("XFA removed: The XFA was taken out") && n.contains("template, datasets")), "{w:?}");
    assert!(w.iter().any(|n| n.contains("1 value(s) the form's XFA data held that no field showed")), "{w:?}");
    assert!(w.iter().any(|n| n.contains("1 image field(s) do nothing now")), "{w:?}");
    assert!(!w.iter().any(|n| n.contains("scripts changed it on opening")), "the XFA's own warning is gone: {w:?}");
    let js = s.take_js_output(id);
    assert!(js.errors.is_empty(), "{js:?}");
    s.undo(id).unwrap();
    let w = s.get(id).unwrap().info.warnings.clone();
    assert!(!w.iter().any(|n| n.starts_with("XFA removed")), "{w:?}");
    assert_eq!(s.get(id).unwrap().info.xfa, Some(render::Xfa::Dynamic));
}

#[test]
fn an_xfa_form_converts_to_a_static_form_that_keeps_its_fields() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::scripted_template()));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("scripted.pdf", None, bytes, None).expect("opens");
    let value = |s: &Session, id: DocId, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(value(&s, id, "total"), vec!["10".to_string()], "the scripts ran on open");
    let fields_before = s.get(id).unwrap().form.len();
    s.apply(id, Edit::XfaToStatic).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.info.xfa, None);
    assert_eq!(d.form.len(), fields_before, "the fields stay");
    assert_eq!(value(&s, id, "qty"), vec!["2".to_string()]);
    assert_eq!(value(&s, id, "total"), vec!["10".to_string()]);
    assert_eq!(s.get(id).unwrap().can_undo(), Some("Convert to a static form"));
    // The form is an ordinary one now: a change no longer runs the XFA calculation.
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("7".into()) }).unwrap();
    assert_eq!(value(&s, id, "total"), vec!["10".to_string()]);
    assert!(s.take_js_output(id).is_empty());
    // Saved: no XFA, no private keys on the fields, the pages as laid out.
    let saved = s.save_bytes(id).unwrap();
    let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
    assert!(::xfa::read_packets(&cos).unwrap().is_none());
    assert!(::xfa::fields_by_som(&cos).is_empty(), "no /PCSom left");
    let id2 = s.open("static.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    assert_eq!(d2.info.xfa, None);
    assert_eq!(value(&s, id2, "qty"), vec!["7".to_string()]);
    assert_eq!(d2.info.pages.len(), 1);
    // Not an XFA form: refused.
    assert!(s.apply(id2, Edit::XfaToStatic).is_err());
    // Undone, the XFA form is back and its scripts run again.
    s.undo(id).unwrap();
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().info.xfa, Some(render::Xfa::Dynamic));
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("3".into()) }).unwrap();
    assert_eq!(value(&s, id, "total"), vec!["15".to_string()]);
}

/// A dynamic XFA form scripted in FormCalc runs as the JavaScript one does.
#[test]
fn dynamic_xfa_forms_run_formcalc_scripts() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::formcalc_template()));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("formcalc.pdf", None, bytes, None).expect("opens");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
    let names = |s: &Session| s.get(id).unwrap().form.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    // Initialize set qty; the calculates ran from it, including the English words.
    assert_eq!(value(&s, "qty"), vec!["2".to_string()], "{:?}", s.take_js_output(id));
    assert_eq!(value(&s, "total"), vec!["10".to_string()]);
    assert_eq!(value(&s, "words"), vec!["Ten".to_string()]);
    assert!(s.take_js_output(id).is_empty());
    // Editing recalculates and validates.
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("7".into()) }).unwrap();
    assert_eq!(value(&s, "total"), vec!["35".to_string()]);
    assert_eq!(value(&s, "words"), vec!["Thirty-Five".to_string()]);
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("500".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.alerts.iter().any(|a| a.text == "Quantity must be 100 or less"), "{out:?}");
    assert_eq!(value(&s, "qty"), vec!["500".to_string()]);
    // Buttons: a row is added, summed and removed; the message box reaches the viewer.
    let before = names(&s).len();
    let o = s.run_javascript(id, "", Some("addRow")).unwrap();
    assert_eq!(o.error, None, "{o:?}");
    assert_eq!(names(&s).len(), before + 2, "{:?}", names(&s));
    s.apply(id, Edit::SetFieldValue { name: "amount".into(), value: FieldValue::Text("10".into()) }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "amount_2".into(), value: FieldValue::Text("32".into()) }).unwrap();
    assert_eq!(value(&s, "grand"), vec!["42".to_string()], "{:?}", s.take_js_output(id));
    let o = s.run_javascript(id, "", Some("hello")).unwrap();
    assert_eq!(o.alerts, vec![crate::js::Message::plain("Hello 500")]);
    s.apply(id, Edit::SetFieldValue { name: "more".into(), value: FieldValue::Check(true) }).unwrap();
    assert!(names(&s).iter().any(|n| n == "note"), "{:?} {:?}", names(&s), s.take_js_output(id));
    s.run_javascript(id, "", Some("removeRow")).unwrap();
    assert!(!names(&s).iter().any(|n| n == "amount_2"));
    assert_eq!(value(&s, "grand"), vec!["10".to_string()]);
    // Saved and reopened, the form is what it was.
    let saved = s.save_bytes(id).unwrap();
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    let d2 = s.get(id2).unwrap();
    assert_eq!(d2.form.iter().find(|f| f.name == "words").unwrap().value, vec!["Two Thousand Five Hundred".to_string()]);
    assert!(d2.form.iter().any(|f| f.name == "note"));
}

#[test]
fn hostile_formcalc_scripts_cannot_hang_or_bloat_the_document() {
    let tpl = ::xfa::fixtures::formcalc_template()
        .replace(
            "<calculate><script>qty * price</script></calculate>",
            "<calculate><script>table._row.addInstance(1)
table._row.count</script></calculate>",
        )
        .replace("<script>table._row.addInstance(1)</script>", "<script>while (1) do table._row.addInstance(1) endwhile</script>")
        .replace(
            "<script>WordNum(total)</script>",
            "<script>func f(n) do f(n + 1) endfunc
f(1)</script>",
        );
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let started = std::time::Instant::now();
    let id = s.open("hostile.pdf", None, bytes, None).expect("opens");
    let rows = |s: &Session| s.get(id).unwrap().form.iter().filter(|f| f.name.starts_with("amount")).count();
    assert!(rows(&s) <= 50, "{} rows", rows(&s));
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|l| l.contains("nested")), "{out:?}");
    let o = s.run_javascript(id, "", Some("addRow")).unwrap();
    assert!(o.error.is_some() || rows(&s) <= 50, "{o:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "{:?}", started.elapsed());
}

#[test]
fn a_formcalc_calculate_result_is_cut_before_it_is_saved() {
    let tpl =
        ::xfa::fixtures::formcalc_template().replace("<script>WordNum(total)</script>", "<script>Replace(Space(100000), \" \", \"x\")</script>");
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("long.pdf", None, bytes, None).expect("opens");
    let words = |s: &Session, id| s.get(id).unwrap().form.iter().find(|f| f.name == "words").unwrap().value.concat();
    assert_eq!(words(&s, id).chars().count(), 65_536);
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|e| e.contains("cut")), "{out:?}");
    let saved = s.save_bytes(id).unwrap();
    let id2 = s.open("again.pdf", None, saved, None).unwrap();
    assert!(words(&s, id2).chars().count() <= 65_536);
}

#[test]
fn xfa_scripts_stay_off_by_default() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::scripted_template()));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("scripted.pdf", None, bytes, None).expect("opens");
    let qty = s.get(id).unwrap().form.iter().find(|f| f.name == "qty").unwrap().value.clone();
    assert!(qty.is_empty(), "no initialize script ran");
    assert!(s.run_javascript(id, "", Some("addRow")).is_err());
    assert!(!s.get(id).unwrap().xfa_scripts_off(), "the default preference keeps scripts disabled");
}

#[test]
fn hostile_xfa_scripts_cannot_hang_or_bloat_the_document() {
    // A calculate script that adds a row every time it runs, a click script that loops on
    // addInstance, and one that nests setInstances: each ends quickly with a bounded form.
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(
            r#"<calculate><script contentType="application/x-javascript">qty.rawValue * price.rawValue</script></calculate>"#,
            r#"<calculate><script contentType="application/x-javascript">table._row.addInstance(1); table._row.count</script></calculate>"#,
        )
        .replace(
            r#"table._row.addInstance(1);</script>"#,
            r#"for (var i = 0; i < 100000; i++) { table._row.addInstance(1); table._row.setInstances(0); }</script>"#,
        );
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let started = std::time::Instant::now();
    let id = s.open("hostile.pdf", None, bytes, None).expect("opens");
    let rows = |s: &Session| s.get(id).unwrap().form.iter().filter(|f| f.name.starts_with("amount")).count();
    assert!(rows(&s) <= 50, "{} rows", rows(&s));
    let o = s.run_javascript(id, "", Some("addRow")).unwrap();
    assert!(o.error.is_some() || rows(&s) <= 50, "{o:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(60), "{:?}", started.elapsed());
}

#[test]
fn xfa_focus_follows_the_surviving_row_after_removal() {
    let tpl = ::xfa::fixtures::scripted_template().replace(
        r#"if (table._row.count > 1) { table._row.removeInstance(table._row.count - 1); }"#,
        r#"xfa.host.setFocus("table.row[0].amount"); xfa.host.setFocus("table.row[1].amount"); table._row.removeInstance(0);"#,
    );
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("focus-row.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).unwrap();
    for _ in 0..2 {
        s.run_javascript(id, "", Some("addRow")).unwrap();
    }
    let out = s.run_javascript(id, "", Some("removeRow")).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.form.iter().filter(|f| f.name.starts_with("amount")).count(), 2);
    let cos = &doc.editor.as_ref().unwrap().cos;
    let by_som = ::xfa::field_objects_by_som(cos);
    let (name, object) = &by_som["form[0].page1[0].table[0].row[0].amount[0]"];
    assert_eq!(out.requests, [::js::Request::FocusField { name: name.clone(), object_id: crate::js::field_object_id(*object) }], "{out:?}");
}

#[test]
fn xfa_scripts_can_remove_rows_twice_and_reset_fields_by_name() {
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(r#"if (table._row.count > 1) { table._row.removeInstance(table._row.count - 1); }"#, r#"table._row.setInstances(1);"#)
        .replace(r#"xfa.host.messageBox("Hello " + qty.rawValue);"#, r#"xfa.host.resetData("qty, table");"#);
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("rows.pdf", None, bytes, None).expect("opens");
    let rows = |s: &Session| s.get(id).unwrap().form.iter().filter(|f| f.name.starts_with("amount")).count();
    s.run_javascript(id, "", Some("addRow")).unwrap();
    s.run_javascript(id, "", Some("addRow")).unwrap();
    assert_eq!(rows(&s), 3);
    s.apply(id, Edit::SetFieldValue { name: "amount".into(), value: FieldValue::Text("7".into()) }).unwrap();
    // setInstances(1) removes two rows in one script: both go, nothing comes back.
    s.run_javascript(id, "", Some("removeRow")).unwrap();
    assert_eq!(rows(&s), 1, "{:?}", s.get(id).unwrap().form.iter().map(|f| &f.name).collect::<Vec<_>>());
    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let data = ::xfa::data_of(&cos).unwrap();
    assert_eq!(data.count(&::xfa::som_to_path("form[0].page1[0].table[0]"), "row"), 1);
    // resetData with names clears those fields (the row's amount too) and nothing else.
    s.apply(id, Edit::SetFieldValue { name: "price".into(), value: FieldValue::Text("9".into()) }).unwrap();
    let o = s.run_javascript(id, "", Some("hello")).unwrap();
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
    assert!(value(&s, "qty").is_empty(), "{:?} {o:?}", value(&s, "qty"));
    assert!(value(&s, "amount").is_empty());
    assert_eq!(value(&s, "price"), vec!["9".to_string()]);
}

/// Hostile scripts run on open are merged, capped, kept from printing, saving and opening links,
/// and noted.
#[test]
fn hostile_xfa_open_scripts_are_merged_capped_kept_from_printing_and_noted() {
    // On open: a calculate setting its own value 20 000 times (50 000 sat right at the 1 s
    // unasked-script timeout and abandoned whenever the test machine was loaded), an
    // initialize script showing a thousand messages and asking to print, open a link and save.
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(
            r#"<calculate><script contentType="application/x-javascript">qty.rawValue * price.rawValue</script></calculate>"#,
            r#"<calculate><script contentType="application/x-javascript">for (var i = 0; i &lt; 20000; i++) this.rawValue = i;</script></calculate>"#,
        )
        .replace(
            r#"if (qty.rawValue === null) qty.rawValue = 2;"#,
            r#"for (var i = 0; i &lt; 1000; i++) xfa.host.messageBox("m" + i); xfa.host.print(); xfa.host.gotoURL("https://example.com/"); app.execMenuItem("SaveAs"); if (qty.rawValue === null) qty.rawValue = 2;"#,
        );
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let started = std::time::Instant::now();
    let id = s.open("hostile.pdf", None, bytes, None).expect("opens");
    // 30 s and not 5 s: the run is wall-clock timed and a loaded test machine (all suites in
    // parallel) can take several seconds for the 20 000 iterations; a real hang still fails.
    assert!(started.elapsed() < std::time::Duration::from_secs(30), "{:?}", started.elapsed());
    let doc = s.get(id).unwrap();
    assert_eq!(doc.form.iter().find(|f| f.name == "total").unwrap().value, vec!["19999".to_string()]);
    // One datasets stream for the scripts' revision, not one per value set.
    assert!(datasets_streams(&doc.bytes) <= 3, "{} datasets streams", datasets_streams(&doc.bytes));
    // What opening changed is noted with the form's other XFA notes.
    assert!(doc.xfa_warnings.iter().any(|w| w.contains("scripts changed it on opening")), "{:?}", doc.xfa_warnings);
    let out = s.take_js_output(id);
    assert_eq!(out.alerts.len(), 100, "message boxes are capped");
    assert!(out.errors.iter().any(|e| e.contains("more than 100 messages")), "{:?}", out.errors);
    assert!(out.requests.is_empty(), "only a click may print, save or open links: {:?}", out.requests);
    assert!(out.console.iter().any(|c| c.contains("only print when a button is clicked")), "{:?}", out.console);
}

/// An XFA button's message boxes reach the viewer with their titles, icons and buttons, from
/// JavaScript (`xfa.host.messageBox`, `app.alert` in its own order) and FormCalc alike, every
/// one of them and in order.
#[test]
fn xfa_message_boxes_keep_their_title_icon_and_buttons() {
    use crate::js::{Message, MessageButtons, MessageIcon};
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(
            r#"xfa.host.messageBox("Hello " + qty.rawValue);"#,
            r#"xfa.host.messageBox("Clear the rows?", "Order form", 2, 2); app.alert("Saved", 3, 0, "Order form");"#,
        )
        .replace(r#"$host.messageBox("FormCalc")"#, r#"$host.messageBox("Too many", "Limits", 1, 1)"#);
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("boxes.pdf", None, bytes, None).expect("opens");
    let o = s.run_javascript(id, "", Some("hello")).unwrap();
    assert_eq!(o.error, None);
    let titled = |text: &str, title: &str, icon, buttons| Message { text: text.into(), title: Some(title.into()), icon, buttons };
    assert_eq!(
        o.alerts,
        vec![
            titled("Clear the rows?", "Order form", MessageIcon::Question, MessageButtons::YesNo),
            titled("Saved", "Order form", MessageIcon::Status, MessageButtons::Ok),
        ]
    );
    let o = s.run_javascript(id, "", Some("legacy")).unwrap();
    assert_eq!(o.error, None);
    assert_eq!(o.alerts, vec![titled("Too many", "Limits", MessageIcon::Warning, MessageButtons::OkCancel)]);
}

/// An XFA button's message boxes return the answers given, in order, headless (`js_run`'s
/// answers), in JavaScript and FormCalc alike: a form can branch on No and Cancel (#4291).
/// Without answers each question gets its buttons' safe default (No; Cancel), not OK.
#[test]
fn xfa_message_boxes_return_the_answers_given() {
    let (mut s, id) = asking_form();
    assert_eq!(qty(&s, id), ["2"]);
    let o = s.run_javascript_answers(id, "", Some("hello"), &answers(&["1", "4", "1"])).unwrap();
    assert_eq!((o.error.as_deref(), o.alerts.len()), (None, 3), "{o:?}");
    assert_eq!(qty(&s, id), ["11"]);
    let o = s.run_javascript_answers(id, "", Some("hello"), &answers(&["1", "3", "2"])).unwrap();
    assert_eq!(o.error, None);
    assert_eq!(qty(&s, id), ["22"]);
    s.run_javascript(id, "", Some("hello")).unwrap();
    assert_eq!(qty(&s, id), ["22"], "no answers: No and Cancel");
    s.run_javascript_answers(id, "", Some("legacy"), &answers(&["4"])).unwrap();
    assert_eq!(qty(&s, id), ["50"]);
    s.run_javascript(id, "", Some("legacy")).unwrap();
    assert_eq!(qty(&s, id), ["1"]);
    // An answer the buttons can't give fails the script and says which.
    let o = s.run_javascript_answers(id, "", Some("hello"), &answers(&["1", "2"])).unwrap();
    assert!(o.error.as_deref().is_some_and(|e| e.contains("message box 2 (2)")), "{o:?}");
}

/// An XFA button clicked in the app runs on a worker and asks its message boxes' questions,
/// each script waiting for its answer, in JavaScript and FormCalc alike (#4291), as an AcroForm
/// script's `app.alert` does: nothing changes while it asks, and the click is kept as one undo
/// step once answered.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_xfa_click_started_in_the_app_asks_and_waits_for_each_answer() {
    use crate::js::{InteractiveEvent, Prompt};
    let (mut s, id) = asking_form();
    let p = s.start_javascript_target(id, "", Some("hello"), None).unwrap();
    let InteractiveEvent::Prompt(Prompt::Alert(m), reply) = next_event(&p) else { panic!("asks") };
    assert_eq!((m.text.as_str(), m.buttons), ("Starting", js::MessageButtons::Ok));
    // The script waits; the document is as it was.
    assert_eq!(qty(&s, id), ["2"]);
    assert!(s.get(id).unwrap().can_undo().is_none());
    reply.send(Some("1".into())).unwrap();
    let o = answer_click(&mut s, p, &["Clear?", "Really?"], &[Some("4"), None]).unwrap();
    assert_eq!((o.error, o.alerts.len()), (None, 3));
    assert_eq!(qty(&s, id), ["12"], "Yes, then closed (Cancel)");
    assert!(s.get(id).unwrap().can_undo().is_some());
    let p = s.start_javascript_target(id, "", Some("legacy"), None).unwrap();
    answer_click(&mut s, p, &["Sure?"], &[Some("3")]).unwrap();
    assert_eq!(qty(&s, id), ["1"]);
}

/// A document changed while its XFA click waits for an answer doesn't take the click.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_xfa_click_is_dropped_when_the_document_changes_while_it_asks() {
    use crate::js::{InteractiveEvent, Prompt};
    let (mut s, id) = asking_form();
    let p = s.start_javascript_target(id, "", Some("legacy"), None).unwrap();
    let InteractiveEvent::Prompt(Prompt::Alert(_), reply) = next_event(&p) else { panic!("asks") };
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("7".into()) }).unwrap();
    reply.send(Some("4".into())).unwrap();
    let InteractiveEvent::Complete(out) = next_event(&p) else { panic!("finishes") };
    assert!(!s.script_pending_current(&p));
    assert!(s.finish_javascript(p, out).is_err());
    assert_eq!(qty(&s, id), ["7"]);
}

/// A click asks at most 32 questions; every later message box gets its buttons' safe default (No
/// for Yes/No) without asking, and the script goes on, as it does when the click's questions are
/// spent across its script sessions (review on #6984).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_xfa_click_asks_at_most_32_questions() {
    use crate::js::{InteractiveEvent, Prompt};
    let tpl = ::xfa::fixtures::scripted_template().replace(
        r#"xfa.host.messageBox("Hello " + qty.rawValue);"#,
        r#"var yes = 0; var no = 0; for (var i = 0; i &lt; 60; i++) { var a = xfa.host.messageBox("Again?", "", 2, 2); if (a == 4) yes++; else if (a == 3) no++; } qty.rawValue = yes * 10000 + no;"#,
    );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("many.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).expect("opens");
    let p = s.start_javascript_target(id, "", Some("hello"), None).unwrap();
    let mut asked = 0;
    let out = loop {
        match next_event(&p) {
            InteractiveEvent::Prompt(Prompt::Alert(_), reply) => {
                asked += 1;
                reply.send(Some("4".into())).unwrap();
            }
            InteractiveEvent::Prompt(other, _) => panic!("{other:?}"),
            InteractiveEvent::Complete(out) => break out,
        }
    };
    assert_eq!(asked, 32);
    let o = s.finish_javascript(p, out).unwrap();
    assert!(o.error.is_none(), "the script goes on: {o:?}");
    // 32 answered Yes; the other 28 got No without being asked.
    assert_eq!(qty(&s, id), ["320028"]);
}

/// The 32-question limit holds for the whole click, not for each script session: a script that
/// turns field highlighting on or off starts a new session for the next, and the calculations
/// after it still can't ask more (they get the buttons' safe default).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_xfa_clicks_question_limit_holds_across_its_script_sessions() {
    use crate::js::{InteractiveEvent, Prompt};
    let asks = "app.runtimeHighlight = !app.runtimeHighlight; for (var i = 0; i &lt; 20; i++) xfa.host.messageBox(\"Again?\", \"\", 0, 1);";
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(r#"xfa.host.messageBox("Hello " + qty.rawValue);"#, asks)
        .replace(
            "<calculate><script contentType=\"application/x-javascript\">qty.rawValue * price.rawValue</script></calculate>",
            &format!("<calculate><script contentType=\"application/x-javascript\">{asks} qty.rawValue * price.rawValue</script></calculate>"),
        )
        .replace(
            r#"var t = 0; var rows = xfa.resolveNodes("table.row[*]"); for (var i = 0; i &lt; rows.length; i++) { t += (rows.item(i).amount.rawValue || 0); } t"#,
            &format!("{asks} 0"),
        );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("hostile.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).expect("opens");
    let p = s.start_javascript_target(id, "", Some("hello"), None).unwrap();
    let mut asked = 0;
    loop {
        match next_event(&p) {
            InteractiveEvent::Prompt(Prompt::Alert(_), reply) => {
                asked += 1;
                reply.send(Some("1".into())).unwrap();
            }
            InteractiveEvent::Prompt(other, _) => panic!("{other:?}"),
            InteractiveEvent::Complete(_) => break,
        }
    }
    assert_eq!(asked, 32, "the click and two calculations would ask 60 times");
}

/// A click whose script ran away turns the form's scripts off even when the click itself is
/// dropped (here the document changed while it ran), as a kept one does.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_dropped_xfa_click_that_ran_away_still_turns_the_scripts_off() {
    use crate::js::InteractiveEvent;
    let tpl = ::xfa::fixtures::scripted_template().replace(
        r#"xfa.host.messageBox("Hello " + qty.rawValue);"#,
        "xfa.host.messageBox(\"Go\"); function f() { for (var j = 0; j &lt; 99999; j++) {} } for (var k = 0; k &lt; 5000; k++) f();",
    );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("runaway.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).expect("opens");
    let p = s.start_javascript_target(id, "", Some("hello"), None).unwrap();
    // The script waits on its question until the other edit is in, so it cannot run away first.
    let InteractiveEvent::Prompt(_, reply) = next_event(&p) else { panic!("asks first") };
    s.apply(id, Edit::SetFieldValue { name: "price".into(), value: FieldValue::Text("6".into()) }).unwrap();
    reply.send(Some("1".into())).unwrap();
    let InteractiveEvent::Complete(out) = next_event(&p) else { panic!("finishes") };
    assert!(s.finish_javascript(p, out).is_err(), "the document changed");
    assert!(!s.get(id).unwrap().xfa_scripts_off());
    s.apply(id, Edit::SetFieldValue { name: "price".into(), value: FieldValue::Text("7".into()) }).unwrap();
    assert!(s.get(id).unwrap().xfa_scripts_off(), "the next edit turns them off");
    assert!(s.take_js_output(id).errors.iter().any(|e| e.contains("scripts are off")));
}

/// Another click kept while a dropped one ran away leaves its signal for the next edit.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_click_kept_beside_one_that_ran_away_leaves_the_scripts_to_turn_off() {
    use crate::js::InteractiveEvent;
    let tpl = ::xfa::fixtures::scripted_template().replace(
        r#"xfa.host.messageBox("Hello " + qty.rawValue);"#,
        "xfa.host.messageBox(\"Go\"); function f() { for (var j = 0; j &lt; 99999; j++) {} } for (var k = 0; k &lt; 5000; k++) f();",
    );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("runaway.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).expect("opens");
    let runaway = s.start_javascript_target(id, "", Some("hello"), None).unwrap();
    // The runaway script waits on its question until the other click has begun.
    let InteractiveEvent::Prompt(_, reply) = next_event(&runaway) else { panic!("asks first") };
    let kept = s.start_javascript_target(id, "", Some("addRow"), None).unwrap();
    reply.send(Some("1".into())).unwrap();
    let InteractiveEvent::Complete(ran) = next_event(&runaway) else { panic!("finishes") };
    let InteractiveEvent::Complete(out) = next_event(&kept) else { panic!("finishes") };
    assert_eq!(s.finish_javascript(kept, out).unwrap().error, None);
    assert!(s.finish_javascript(runaway, ran).is_err(), "the document changed");
    s.apply(id, Edit::SetFieldValue { name: "price".into(), value: FieldValue::Text("7".into()) }).unwrap();
    assert!(s.get(id).unwrap().xfa_scripts_off(), "the next edit turns them off");
}

/// The viewer is asked with a FormCalc message clipped, as the message box kept is.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_formcalc_question_is_asked_clipped() {
    use crate::js::{InteractiveEvent, Prompt};
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(r#"$host.messageBox("FormCalc")"#, r#"var t = "x" while (Len(t) &lt; 100000) do t = Concat(t, t) endwhile $host.messageBox(t, t)"#);
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("long.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).expect("opens");
    let p = s.start_javascript_target(id, "", Some("legacy"), None).unwrap();
    let InteractiveEvent::Prompt(Prompt::Alert(m), reply) = next_event(&p) else { panic!("asks") };
    assert!(m.text.chars().count() <= 4_097, "{}", m.text.len());
    assert!(m.title.as_deref().is_some_and(|t| t.chars().count() <= 4_097));
    reply.send(None).unwrap();
    let InteractiveEvent::Complete(out) = next_event(&p) else { panic!("finishes") };
    assert_eq!(s.finish_javascript(p, out).unwrap().error, None);
}

#[test]
fn runaway_xfa_calculations_at_open_end_quickly_with_a_report() {
    // Nested loops in one frame stop at the loop limit; loops in nested calls (that limit is per
    // call) are abandoned at the time limit and turn the form's scripts off.
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(
            r#"<calculate><script contentType="application/x-javascript">qty.rawValue * price.rawValue</script></calculate>"#,
            r#"<calculate><script contentType="application/x-javascript">for (var i = 0; i &lt; 1e9; i++) { for (var j = 0; j &lt; 1e9; j++) {} }</script></calculate>"#,
        )
        .replace(
            r#"var t = 0; var rows"#,
            r#"function f() { for (var j = 0; j &lt; 99999; j++) {} } for (var k = 0; k &lt; 5000; k++) f(); var t = 0; var rows"#,
        );
    let bytes = Arc::new(::xfa::fixtures::shell(&tpl));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let started = std::time::Instant::now();
    let id = s.open("runaway.pdf", None, bytes, None).expect("opens");
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "{:?}", started.elapsed());
    let out = s.take_js_output(id);
    assert!(out.errors.iter().any(|e| e.contains("total") && e.contains("maximum number of iteration")), "{:?}", out.errors);
    assert!(out.errors.iter().any(|e| e.contains("abandoned")), "{:?}", out.errors);
    assert!(out.errors.iter().any(|e| e.contains("scripts are off")), "{:?}", out.errors);
    assert!(s.get(id).unwrap().xfa_scripts_off());
    // The scripts stay off: a change runs nothing more.
    let started = std::time::Instant::now();
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("3".into()) }).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert!(s.take_js_output(id).errors.is_empty());
    assert!(s.get(id).unwrap().xfa_scripts_off());
}

/// A form whose fields are only page widgets (the `/Fields` list is empty): they are adopted, and
/// the leniency is recorded in the repair log rather than applied silently.
#[test]
fn adopting_page_only_fields_is_noted_as_a_repair() {
    let objs: Vec<&str> = vec![
        "<< /Type /Catalog /Pages 2 0 R /AcroForm 4 0 R >>",                                     // 1
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>",                     // 2
        "<< /Type /Page /Parent 2 0 R /Annots [5 0 R 6 0 R] >>",                                 // 3
        "<< /Fields [] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 7 0 R >> >> >>",               // 4
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (alpha) /Rect [10 200 90 220] /P 3 0 R >>", // 5
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (beta) /Rect [10 150 90 170] /P 3 0 R >>",  // 6
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",                                // 7
    ];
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
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("orphan.pdf", None, Arc::new(bytes), None).expect("opens");
    let doc = s.get(id).unwrap();
    let names: Vec<&str> = doc.form.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta"]);
    assert_eq!(doc.repair_log(), vec!["the form's /Fields list omits 2 fields; they were read from the page annotations".to_string()]);
}

/// A content-only edit must not disturb the inspection results: pages, annotations, fields,
/// links and marks are unchanged, only the working bytes, the added-content list and the
/// display copy move.
#[test]
fn content_edit_keeps_pages_annotations_fields_and_links() {
    let (mut session, id) = session_with(2);
    let before = session.get(id).unwrap();
    let pages = format!("{:?}", before.info.pages);
    let annotations = format!("{:?}", before.info.annotations);
    let links = format!("{:?}", before.links);
    let form = before.form.clone();
    let marks = before.marks().to_vec();
    let bytes = before.bytes.clone();
    let text = AddedText {
        rect: [20.0, 20.0, 200.0, 60.0],
        text: "hello".into(),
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
    };
    session.apply(id, Edit::AddText { page: 1, text }).unwrap();
    let after = session.get(id).unwrap();
    assert_eq!(format!("{:?}", after.info.pages), pages, "page geometry is untouched");
    assert_eq!(format!("{:?}", after.info.annotations), annotations);
    assert_eq!(format!("{:?}", after.links), links);
    assert_eq!(after.form, form, "no field was touched");
    assert_eq!(after.marks(), marks, "no mark was touched");
    assert!(after.added().iter().any(|a| a.page == 1), "the added text is listed");
    assert_ne!(after.bytes, bytes, "the working file carries the edit");
    assert_ne!(after.display, bytes, "the display copy carries the edit too");
    // The display bytes still open and render the edited page.
    let mut renderer = render::PageRenderer::new(after.display.clone(), after.config.clone());
    let rendered = renderer.render(render::RenderRequest { page: 1, scale: 1.0, ..Default::default() });
    assert!(rendered.error.is_none(), "{:?}", rendered.error);
    // Undo goes through the same narrow refresh without the edit at hand.
    session.undo(id).unwrap();
    let undone = session.get(id).unwrap();
    assert!(undone.added().is_empty(), "undo drops the added text");
    assert_eq!(format!("{:?}", undone.info.pages), pages);
}

/// Copy Image: a JPEG drawn through grouped Form artwork (as Word, InDesign and scanners write
/// them), with a caption over it and an empty full-page Form on top.
#[test]
fn copy_image_finds_a_picture_inside_form_artwork_under_text() {
    let jpeg = jpeg_bytes();
    let content = b"q 100 0 0 100 50 50 cm /Fm1 Do Q BT /F1 12 Tf 60 100 Td (Caption over the picture) Tj ET /Fm2 Do".to_vec();
    let form = b"/Im1 Do".to_vec();
    let stream = |dict: &str, data: &[u8]| {
        let mut o = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        o.extend_from_slice(data);
        o.extend_from_slice(b"\nendstream");
        o
    };
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [4 0 R] /Count 1 /MediaBox [0 0 200 300] >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 3 0 R >> /XObject << /Fm1 6 0 R /Fm2 9 0 R >> >> >>".to_vec(),
        stream("", &content),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /XObject << /Im1 7 0 R /Tiny 8 0 R >> >>", &form),
        stream("/Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", &jpeg),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8", &[255, 0, 0]),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 200 300]", b""),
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
    let id = s.open("form.pdf", None, Arc::new(out), None).unwrap();
    let d = s.get(id).unwrap();
    assert_eq!(d.page_images(0).len(), 2, "{:?}", d.page_images(0));
    // Under the caption, inside the picture: the Form holding it, not the empty Form on top.
    assert_eq!(d.page_image_at(0, [100.0, 100.0]), Some(0));
    assert_eq!(d.page_image_at(0, [10.0, 10.0]), None, "the empty full-page Form holds no picture");
    // The largest picture in the group, as the JPEG stored in the PDF.
    assert_eq!(d.page_image_copy_file(0, 0).unwrap(), ("jpg", jpeg));
    assert!(d.page_image_copy_file(0, 1).is_err());
}

/// A signed field behind a kid with no /T: one merged with its widget under a named field that
/// isn't a signature field (the walk can't list it, so its row is the unread one), and one under a
/// node with no /T (listed by its full name). Either way the document is signed, and neither a full
/// save nor Optimize may rewrite it.
#[test]
fn signed_fields_behind_kids_without_a_name_block_a_full_rewrite() {
    let page = |annot: u32| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Annots [{annot} 0 R] >>");
    let head = |annot: u32| {
        vec![
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            page(annot),
        ]
    };
    let sig = "<< /Type /Sig /SubFilter /ETSI.CAdES.detached /ByteRange [0 1 2 1] /Contents <00> >>".to_string();
    let mut merged = head(5);
    merged.extend([
        "<< /T (parent) /Kids [5 0 R] >>".to_string(),
        "<< /Type /Annot /Subtype /Widget /FT /Sig /V 6 0 R /Parent 4 0 R /Rect [20 20 180 60] /P 3 0 R >>".into(),
        sig.clone(),
    ]);
    let mut nested = head(6);
    nested.extend([
        "<< /T (p) /Kids [5 0 R] >>".to_string(),
        "<< /Kids [6 0 R] /Parent 4 0 R >>".into(),
        "<< /Type /Annot /Subtype /Widget /FT /Sig /T (s) /V 7 0 R /Parent 5 0 R /Rect [20 20 180 60] /P 3 0 R >>".into(),
        sig,
    ]);
    for (shape, objs, row) in [("merged", merged, "UnreadFields"), ("nested", nested, "p.s")] {
        let mut s = Session::new();
        let id = s.open("form.pdf", None, Arc::new(pdf_of(&objs)), None).expect("opens");
        let doc = s.get(id).unwrap();
        assert!(doc.is_signed() && doc.signatures.iter().any(|r| r.field == row), "{shape}: {:?}", doc.signatures);
        assert_eq!(s.save_full_bytes(id).unwrap_err(), EditError::Signed, "{shape}");
        assert!(matches!(s.optimize_job(id, &optimize::Settings::default(), &[]), Err(EditError::Signed)), "{shape}");
    }
}

/// The walk stops short of a signed field, so a signature may go unlisted; the document still
/// counts as signed, and each guard against rewriting a signed document holds.
#[test]
fn a_signature_the_field_walk_passes_over_still_counts_as_signed() {
    let (s, id) = open_signed_field_named(64 << 10);
    let doc = s.get(id).unwrap();
    assert!(doc.is_signed(), "{:?}", doc.signatures);
}

#[test]
fn a_full_rewrite_is_refused_when_the_field_walk_passes_a_signature_over() {
    let (s, id) = open_signed_field_named(64 << 10);
    assert_eq!(s.save_full_bytes(id).unwrap_err(), EditError::Signed);
}

#[test]
fn optimizing_is_refused_when_the_field_walk_passes_a_signature_over() {
    let (s, id) = open_signed_field_named(64 << 10);
    assert!(matches!(s.optimize_job(id, &optimize::Settings::default(), &[]), Err(EditError::Signed)));
}

#[test]
fn a_rewriting_edit_is_refused_when_the_field_walk_passes_a_signature_over() {
    let (mut s, id) = open_signed_field_named(64 << 10);
    assert!(matches!(s.apply(id, Edit::Sanitize), Err(EditError::SignedRewrite(_))));
}

#[test]
fn an_action_appends_to_a_file_whose_field_walk_passes_a_signature_over() {
    let bytes = Arc::new(signed_field_named(64 << 10));
    let steps = vec![actions::Step::from_id("set_title", "Checked").unwrap()];
    let title = actions::Action { name: "Title".into(), description: String::new(), steps, builtin: false };
    let r = actions::run_on(&title, "form.pdf", bytes.clone(), true, |_, _| {}).unwrap();
    assert!(r.bytes.starts_with(&bytes[..]), "the action rewrote the file instead of appending to it");
    let mut s = Session::new();
    let id = s.open("out.pdf", None, r.bytes, None).unwrap();
    assert_eq!(s.get(id).unwrap().info.title.as_deref(), Some("Checked"), "the title is in what was appended");
}

/// What opening an XFA form writes (its layout, the values from its data, its open scripts) is
/// Skaf's own working revision, not a change to the file: a certified government form
/// opened untouched is not "altered since it was signed" (#2759). Once the user changes it, or
/// saves, the file Save writes is what is judged, open-time revisions included.
#[test]
fn certified_xfa_forms_open_unaltered() {
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ec-p256.p12")).unwrap();
    let signer = sign::pkcs12::open(&p12, "test").unwrap().certificate;
    let forms = [
        // Laying the template out adds pages: a change the certification doesn't permit.
        ("dynamic", ::xfa::fixtures::shell(&::xfa::fixtures::template(3)), "familyName", sign::kind::PAGES, SignatureStatus::Invalid),
        // Taking the values from the data fills the fields: a permitted change.
        (
            "static",
            ::xfa::fixtures::static_shell("<form1><page1><name>Ada</name><agree>1</agree></page1></form1>"),
            "form1[0].page1[0].name[0]",
            sign::kind::FORM_FILL,
            SignatureStatus::Valid,
        ),
    ];
    for (what, form, field, saved_kind, saved_status) in forms {
        let certified = certified_xfa(&form);
        let mut s = Session::new().with_clock(|| 1_800_000_000);
        let id = s.open("imm.pdf", None, certified.clone(), None).expect("opens");
        let doc = s.get(id).unwrap();
        assert!(doc.bytes.len() > certified.len() && !doc.dirty, "{what}: opening wrote a working revision, not an edit");
        let verdict = |s: &Session| {
            let sig = s.get(id).unwrap().signatures[0].clone();
            (sig.status, sig.modification)
        };
        assert_eq!(s.get(id).unwrap().signatures[0].certify, Some(2), "{what}");
        assert_eq!(verdict(&s), (SignatureStatus::Unknown, sign::Modification::None), "{what}: {:?}", s.get(id).unwrap().signatures[0].details);
        // Trusting the signer revalidates the file as opened too.
        s.set_trusted_certificates(vec![signer.clone()]);
        assert_eq!(verdict(&s), (SignatureStatus::Valid, sign::Modification::None), "{what}");
        // An edit is judged with everything Save would write; undoing it is the file as opened.
        s.apply(id, Edit::SetFieldValue { name: field.into(), value: FieldValue::Text("Singh".into()) }).unwrap();
        assert_ne!(verdict(&s).1, sign::Modification::None, "{what}");
        s.undo(id).unwrap();
        assert_eq!(verdict(&s), (SignatureStatus::Valid, sign::Modification::None), "{what}");
        s.revert(id).unwrap();
        assert_eq!(verdict(&s), (SignatureStatus::Valid, sign::Modification::None), "{what}");
        // Saved, the open-time revision is part of the file.
        let saved = s.save_bytes(id).unwrap();
        s.mark_saved(id, saved, None).unwrap();
        let (status, modification) = verdict(&s);
        assert_eq!(status, saved_status, "{what}: {modification:?}");
        let kinds = match &modification {
            sign::Modification::Allowed(k) | sign::Modification::Disallowed(k) => k.clone(),
            sign::Modification::None => Vec::new(),
        };
        assert!(kinds.contains(&saved_kind), "{what}: {modification:?}");
    }
}

/// #3470: a filled form whose writer left the appearances to the viewer (`/NeedAppearances`):
/// field A has an empty appearance, B none. The page as displayed (and printed) shows both
/// values, and a comment without an appearance beside them still gets its own; the file itself
/// is not changed, so saving writes it as it was.
#[test]
fn fields_left_to_the_viewer_are_displayed_from_their_values() {
    let pdf = |need: bool| {
        let flag = if need { "/NeedAppearances true " } else { "" };
        format!(
            "%PDF-1.7\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Annots [6 0 R 7 0 R 10 0 R] >> endobj\n\
             10 0 obj << /Type /Annot /Subtype /Square /Rect [360 20 390 50] /C [1 0 0] /BS << /W 4 >> >> endobj\n\
             5 0 obj << /Fields [6 0 R 7 0 R] {flag}/DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 8 0 R >> >> >> endobj\n\
             6 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (a) /V (MMMMMMMM) /DA (/Helv 12 Tf 0 g) /Rect [50 120 350 140] /F 4 /P 3 0 R /AP << /N 9 0 R >> >> endobj\n\
             7 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (b) /V (MMMMMMMM) /DA (/Helv 12 Tf 0 g) /Rect [50 60 350 80] /F 4 /P 3 0 R >> endobj\n\
             8 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> endobj\n\
             9 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 20] /Length 4 >> stream\nq\nQ\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF"
        )
        .into_bytes()
    };
    let red = |s: &Session, id: DocId| {
        let doc = s.get(id).unwrap();
        let mut r = render::PageRenderer::new(doc.display.clone(), doc.config.clone());
        let page = r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        page.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] > 200 && p[1] < 80 && p[2] < 80).count()
    };
    // Dark pixels inside a field's box (user-space rectangle, page drawn at scale 1).
    let ink = |s: &Session, id: DocId, y0: u32, y1: u32| {
        let doc = s.get(id).unwrap();
        let mut r = render::PageRenderer::new(doc.display.clone(), doc.config.clone());
        let page = r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        let (px, _) = page.rgba.as_chunks::<4>();
        (200 - y1..200 - y0)
            .flat_map(|y| (55..345).map(move |x| (x, y)))
            .filter(|&(x, y)| px.get((y * page.width + x) as usize).is_some_and(|p| p[0] < 128))
            .count()
    };
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(pdf(true)), None).unwrap();
    let (a, b) = (ink(&s, id, 122, 138), ink(&s, id, 62, 78));
    assert!(a > 100 && b > 100, "both values are shown: a {a}, b {b}");
    assert!(red(&s, id) > 100, "the comment is drawn too");
    // The file is saved as it was: B still has no appearance, A its empty one.
    let saved = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let fields = ::forms::fields(&saved);
    let widget = |name: &str| saved.get(fields.iter().find(|f| f.name == name).unwrap().widgets[0].obj);
    assert!(widget("b").as_dict().is_some_and(|d| !d.contains(b"AP")), "B has no appearance");
    let n = widget("a").as_dict().and_then(|d| d.get(b"AP").and_then(|ap| saved.resolve(ap).as_dict().and_then(|ap| ap.reference(b"N")))).unwrap();
    let craft_pdf::cos::Object::Stream(n) = &*saved.get(n) else { panic!("A's appearance is a stream") };
    assert_eq!(n.decoded().unwrap().trim_ascii_end(), b"q\nQ", "A keeps its empty appearance");
    // Typing in one field redraws that field only, not the whole form, on each keystroke.
    let builds = |s: &Session| s.get(id).unwrap().editor.as_ref().unwrap().field_appearances.builds();
    let before = builds(&s);
    s.apply(id, Edit::SetFieldValue { name: "a".into(), value: ::forms::FieldValue::Text("Typed".into()) }).unwrap();
    assert_eq!(builds(&s), before + 1);

    // Without the flag, the empty appearance is the file's own, and only B is drawn.
    let id = s.open("form.pdf", None, Arc::new(pdf(false)), None).unwrap();
    let (a, b) = (ink(&s, id, 122, 138), ink(&s, id, 62, 78));
    assert!(a == 0 && b > 100, "a {a}, b {b}");
}

#[test]
fn acroform_interaction_benchmark() {
    let bytes = Arc::new(synthetic_acroform(3129, 190));
    // Optional local export for comparing CLI build profiles. Never overwrite an input.
    if let Some(path) = std::env::var_os("SKAF_BENCH_EXPORT") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
        file.write_all(&bytes).unwrap();
    }
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("synthetic-large-form.pdf", None, bytes, None).unwrap();
    let value = |s: &Session, name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
    for (name, v) in [
        ("ranks", FieldValue::Text("1".into())),
        ("trained", FieldValue::Check(true)),
        ("ranks", FieldValue::Text("2".into())),
        ("trained", FieldValue::Check(false)),
        ("ranks", FieldValue::Text("0".into())),
    ] {
        let started = std::time::Instant::now();
        s.apply(id, Edit::SetFieldValue { name: name.into(), value: v }).unwrap();
        eprintln!("BENCH {name}: {:.3} ms", started.elapsed().as_secs_f64() * 1000.0);
        assert!(s.take_js_output(id).errors.is_empty());
    }
    assert_eq!(value(&s, "bonus"), ["0"]);
    assert_eq!(value(&s, "field191"), ["189"]);
    assert_eq!(value(&s, "field3128"), ["0"]);
}

#[test]
fn checkbox_and_rank_changes_recalculate_ordered_dependents() {
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("skills.pdf", None, Arc::new(synthetic_acroform(8, 4)), None).unwrap();
    for (name, input, bonus) in [
        ("trained", FieldValue::Check(true), "0"),
        ("ranks", FieldValue::Text("1".into()), "4"),
        ("trained", FieldValue::Check(false), "1"),
        ("ranks", FieldValue::Text("2".into()), "2"),
        ("trained", FieldValue::Check(true), "5"),
        ("ranks", FieldValue::Text("0".into()), "0"),
    ] {
        s.apply(id, Edit::SetFieldValue { name: name.into(), value: input }).unwrap();
        let fields = &s.get(id).unwrap().form;
        let value = |name: &str| fields.iter().find(|f| f.name == name).unwrap().value.clone();
        assert_eq!(value("bonus"), [bonus]);
        assert_eq!(value("field5"), [(bonus.parse::<u32>().unwrap() + 3).to_string()]);
        assert_eq!(value("field7"), ["0"]);
        assert!(s.take_js_output(id).errors.is_empty());
    }
    s.undo(id).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "bonus").unwrap().value, ["5"]);
    let saved = s.save_bytes(id).unwrap();
    let reopened = s.open("saved.pdf", None, saved, None).unwrap();
    assert_eq!(s.get(reopened).unwrap().form.iter().find(|f| f.name == "bonus").unwrap().value, ["5"]);
    let appearance = |s: &Session| {
        let doc = s.get(id).unwrap();
        let widget = doc.form.iter().find(|f| f.name == "bonus").unwrap().widgets.first().unwrap().obj;
        doc.editor.as_ref().unwrap().cos.get(widget).as_dict().unwrap().get(b"AP").cloned()
    };
    let before = appearance(&s);
    assert!(before.is_some());
    s.apply(id, Edit::SetFieldValue { name: "field7".into(), value: FieldValue::Text("9".into()) }).unwrap();
    assert_eq!(appearance(&s), before, "unchanged calculated values keep their appearance streams");
}

#[test]
fn dynamic_calculation_reads_and_side_effects_reach_later_fields() {
    use craft_pdf::cos::{Dict, Object, PdfString};
    let mut cos = craft_pdf::cos::Document::open(Arc::new(synthetic_acroform(8, 4))).unwrap();
    let fields = ::forms::fields(&cos);
    let bonus = fields.iter().find(|f| f.name == "bonus").unwrap();
    let selector = fields.iter().find(|f| f.name == "field7").unwrap();
    cos.update_dict(selector.obj, |d| d.set(b"V".to_vec(), PdfString::text("ranks"))).unwrap();
    let mut a = Dict::new();
    a.set(b"S".to_vec(), Object::name("JavaScript"));
    a.set(b"JS".to_vec(), PdfString::text(
        "var key = getField('field7').value; var v = Number(getField(key).value); getField('field6').value = v * 2; getField('field6').readonly = true; event.value = v + 1;"
    ));
    let mut aa = Dict::new();
    aa.set(b"C".to_vec(), Object::Dict(a));
    cos.update_dict(bonus.obj, |d| d.set(b"AA".to_vec(), Object::Dict(aa))).unwrap();
    let bytes = craft_pdf::cos::write_incremental(&cos, &Default::default()).unwrap();
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("dynamic.pdf", None, Arc::new(bytes), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "ranks".into(), value: FieldValue::Text("4".into()) }).unwrap();
    let fields = &s.get(id).unwrap().form;
    let field = |name: &str| fields.iter().find(|f| f.name == name).unwrap();
    assert_eq!(field("bonus").value, ["5"]);
    assert_eq!(field("field5").value, ["8"], "later calculations see the ordered result");
    assert_eq!(field("field6").value, ["8"], "side-effect value applied");
    assert!(field("field6").read_only(), "side-effect property applied");
    assert_eq!(field("field7").value, ["ranks"]);
    assert!(s.take_js_output(id).errors.is_empty());
}

#[test]
/// Later field callbacks see current COS appearance/flags rather than the runner creation snapshot.
fn field_scripts_read_current_appearance_during_an_edit() {
    use ::forms::{FieldEvent, Scripts};
    let mut cos = craft_pdf::cos::Document::open(Arc::new(synthetic_acroform(2, 0))).unwrap();
    for (display, flags) in [(1, 6), (3, 36), (2, 0), (0, 4)] {
        let fields = ::forms::fields(&cos);
        let target = fields.iter().find(|f| f.name == "trained").unwrap();
        let other = fields.iter().find(|f| f.name == "ranks").unwrap();
        let mut runner = crate::js::JsRunner::new(&cos, "synthetic.pdf", false);
        let old_display = crate::js::field_state(&cos, other, &runner.doc).display;
        // Populate script state before a script writes the same field.
        let warm = runner.run(FieldEvent::Calculate, "event.value = getField('ranks').display;", target, "", &fields, &cos);
        assert_eq!(warm.value, old_display.to_string());
        let result = runner.run(
            FieldEvent::Calculate,
            &format!("getField('ranks').display = {display}; event.value = getField('ranks').display;"),
            target,
            "",
            &fields,
            &cos,
        );
        assert_eq!(result.value, display.to_string());
        assert_eq!(result.changes.len(), 1);
        assert_eq!(result.changes.first().unwrap().display, Some(display));
        ::forms::apply_script_changes(&mut cos, &result.changes, &mut ::forms::NoScripts).unwrap();
        assert_eq!(cos.get(other.widgets.first().unwrap().obj).as_dict().unwrap().int(b"F").unwrap() & 38, flags);
        ::forms::apply_script_changes(
            &mut cos,
            &[::forms::FieldChange {
                name: "ranks".into(),
                fill_color: Some(vec!["RGB".into(), "0".into(), "1".into(), "0".into()]),
                ..Default::default()
            }],
            &mut ::forms::NoScripts,
        )
        .unwrap();
        // A later script in this edit sees the document after the earlier appearance change.
        let same_edit = runner.run(FieldEvent::Calculate, "event.value = getField('ranks').display;", target, "", &fields, &cos);
        assert_eq!(same_edit.value, display.to_string());
        let same_edit_color = runner.run(FieldEvent::Calculate, "event.value = getField('ranks').fillColor.join(',');", target, "", &fields, &cos);
        assert_eq!(same_edit_color.value, "RGB,0,1,0");
        // A new runner sees the same current appearance.
        let mut next = crate::js::JsRunner::new(&cos, "synthetic.pdf", false);
        let read = next.run(FieldEvent::Calculate, "event.value = getField('ranks').display;", target, "", &::forms::fields(&cos), &cos);
        assert_eq!(read.value, display.to_string());
        assert!(read.changes.is_empty());
        assert!(runner.output.errors.is_empty());
        assert!(next.output.errors.is_empty());
    }
}

/// `run_javascript` runs an XFA click script only for a push button, as the app does: a text
/// field with a click event of its own, named as the target, asks to open no attached file.
#[test]
fn run_javascript_runs_xfa_click_scripts_only_for_buttons() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="guide" w="2in" h="0.3in"><ui><button/></ui><caption><value><text>Instructions</text></value></caption>
  <event activity="click"><script contentType="application/x-javascript">event.target.exportDataObject({cName: "Guide.pdf", nLaunch: 2});</script></event></field>
 <field name="note" w="2in" h="0.3in"><ui><textEdit/></ui>
  <event activity="click"><script contentType="application/x-javascript">event.target.exportDataObject({cName: "Guide.pdf", nLaunch: 2});</script></event></field>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("guide.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    s.take_js_output(id);
    let o = s.run_javascript(id, "", Some("guide")).unwrap();
    assert_eq!(o.requests, [::js::Request::OpenAttachment { name: "Guide.pdf".into(), open: true }], "the button's click: {o:?}");
    let o = s.run_javascript(id, "", Some("note")).unwrap();
    assert!(o.requests.is_empty(), "a text field's click script doesn't run here: {o:?}");
}

/// In an XFA form a button's click script may open an attached file; the same request from a
/// text field's exit script is noted in the console and not made.
#[test]
fn an_xfa_button_may_open_an_attached_file_and_other_events_may_not() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="guide" w="2in" h="0.3in"><ui><button/></ui><caption><value><text>Instructions</text></value></caption>
  <event activity="click"><script contentType="application/x-javascript">event.target.exportDataObject({cName: "Guide.pdf", nLaunch: 2});</script></event></field>
 <field name="note" w="2in" h="0.3in"><ui><textEdit/></ui>
  <event activity="exit"><script contentType="application/x-javascript">event.target.exportDataObject({cName: "Guide.pdf", nLaunch: 2});</script></event></field>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("guide.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    s.take_js_output(id);
    s.apply(id, Edit::XfaEvent { som: "form[0].guide[0]".into(), activity: "click".into() }).unwrap();
    let out = s.take_js_output(id);
    assert_eq!(out.requests, [::js::Request::OpenAttachment { name: "Guide.pdf".into(), open: true }], "{out:?}");
    s.apply(id, Edit::SetFieldValue { name: "note".into(), value: FieldValue::Text("x".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.requests.is_empty(), "only a click opens a file: {out:?}");
    assert!(out.console.iter().any(|c| c.contains("open an attached file")), "{:?}", out.console);
}

/// In a two-page XFA form a button's click script sees the bare `event` as another viewer
/// gives it: named `Mouse Up`, of type `Field`, its target the document with `numPages` 2 (what
/// `xfa.layout.pageCount()` says too); a text field's change and exit scripts see `Keystroke`
/// and `Blur`.
#[test]
fn xfa_scripts_see_the_field_event_name_type_and_page_count_in_event() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <subform name="first" layout="tb">
  <field name="go" w="2in" h="0.3in"><ui><button/></ui><caption><value><text>Go</text></value></caption>
   <event activity="click"><script contentType="application/x-javascript">log.rawValue = event.name + "|" + event.type + "|" + event.target.numPages + "|" + xfa.layout.pageCount();</script></event></field>
  <field name="log" w="4in" h="0.3in"><ui><textEdit/></ui></field>
  <field name="typed" w="2in" h="0.3in"><ui><textEdit/></ui>
   <event activity="change"><script contentType="application/x-javascript">changed.rawValue = event.name + "|" + event.type;</script></event>
   <event activity="exit"><script contentType="application/x-javascript">left.rawValue = event.name + "|" + event.type;</script></event></field>
  <field name="changed" w="2in" h="0.3in"><ui><textEdit/></ui></field>
  <field name="left" w="2in" h="0.3in"><ui><textEdit/></ui></field>
 </subform>
 <subform name="second" layout="tb"><breakBefore targetType="pageArea"/>
  <field name="later" w="2in" h="0.3in"><ui><textEdit/></ui></field>
 </subform>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("events.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    assert_eq!(s.get(id).unwrap().info.pages.len(), 2, "the form is laid out on two pages");
    s.take_js_output(id);
    let value = |s: &Session, n: &str| {
        s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_else(|| panic!("no field {n}"))
    };
    let o = s.run_javascript(id, "", Some("go")).unwrap();
    assert_eq!(o.error, None, "{o:?}");
    assert_eq!(value(&s, "log"), ["Mouse Up|Field|2|2"], "{o:?}");
    s.apply(id, Edit::SetFieldValue { name: "typed".into(), value: FieldValue::Text("x".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert_eq!(value(&s, "changed"), ["Keystroke|Field"], "{out:?}");
    assert_eq!(value(&s, "left"), ["Blur|Field"], "{out:?}");
}

/// A field whose layout:ready script only reads the page count keeps the value its script gives
/// it: only a field the script gives the page call's result is numbered by the layout.
#[test]
fn a_field_that_only_reads_the_page_count_keeps_its_scripts_value() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="reads" w="2in" h="0.3in"><ui><textEdit/></ui><event activity="ready" ref="$layout"><script contentType="application/x-javascript">var n = xfa.layout.pageCount(); this.rawValue = "pages: " + n;</script></event></field>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("reads.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    let value = s.get(id).unwrap().form.iter().find(|f| f.name == "reads").map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(value, vec!["pages: 1".to_string()]);
}

/// layout:ready scripts run once on opening: the root's turns field highlighting on (only when it
/// is off), a field's sets a value and a later script reads the new highlight, while page
/// numbering is left to the layout. form:ready is another event, and runs too.
#[test]
fn a_forms_layout_ready_scripts_run_once_it_is_laid_out() {
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::layout_ready_template()));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("ready.pdf", None, bytes.clone(), None).expect("opens");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_default();
    let out = s.take_js_output(id);
    assert_eq!(out.requests, vec![js::Request::Highlight(true)], "the form turns field highlighting on: {out:?}");
    assert_eq!(value(&s, "stamp"), vec!["laid out".to_string()]);
    assert_eq!(value(&s, "seen"), vec!["true".to_string()], "a later script reads the highlight the root's turned on");
    assert!(value(&s, "pageNo").iter().all(|v| v.is_empty()), "page numbers are the layout's: {:?}", value(&s, "pageNo"));
    assert_eq!(value(&s, "note"), vec!["form ready".to_string()], "form:ready runs on opening too");
    // With highlighting already on, the form has nothing to ask for.
    s.set_field_highlight(true);
    let id = s.open("ready.pdf", None, bytes, None).expect("opens");
    assert!(s.take_js_output(id).requests.is_empty());
}

/// On opening, the calculations run once the initialize scripts have, before form:ready (XFA
/// 3.3 fires the form ready event after them), and form:ready runs in the reverse of
/// initialize's order (the root, then its fields last to first), while layout:ready keeps
/// document order, as another viewer logged on a synthetic form. Since the ready scripts wrote a
/// value (the log), the calculations run once more after them: which ones read it isn't known
/// here. A form whose ready scripts write nothing runs them once.
#[test]
fn calculations_run_before_form_ready_which_runs_in_reverse() {
    let js = |what: &str| {
        format!(r#"var l = xfa.form.form.log; l.rawValue = (l.rawValue == null || l.rawValue == "" ? "" : l.rawValue + "|") + "{what}";"#)
    };
    let event = |activity: &str, reference: &str, what: &str| {
        format!(r#"<event activity="{activity}"{reference}><script contentType="application/x-javascript">{}</script></event>"#, js(what))
    };
    let field = |name: &str, extra: &str| {
        format!(
            r#"<field name="{name}" w="2in" h="0.3in"><ui><textEdit/></ui>{}{}{extra}</field>"#,
            event("initialize", "", &format!("{name} initialize")),
            event("ready", r#" ref="$form""#, &format!("{name} form:ready")),
        )
    };
    let calc = format!(r#"<calculate><script contentType="application/x-javascript">{} 42;</script></calculate>"#, js("calc calculate"));
    let layout = |name: &str| event("ready", r#" ref="$layout""#, &format!("{name} layout:ready"));
    let fields = [field("calc", &calc), field("a", &layout("a")), field("b", &layout("b"))].concat();
    let xdp = ::xfa::fixtures::ready_events_template().replace(r#" <field name="grow""#, &format!(" {fields}\n <field name=\"grow\""));
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("ready.pdf", None, Arc::new(::xfa::fixtures::shell(&xdp)), None).expect("opens");
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.join("")).unwrap_or_default();
    let initialize = "title initialize|calc initialize|a initialize|b initialize|root initialize";
    let ready = "root form:ready|b form:ready|a form:ready|calc form:ready|title form:ready";
    let layout = "root layout:ready pages=1|title layout:ready|a layout:ready|b layout:ready";
    assert_eq!(value(&s, "log"), format!("{initialize}|calc calculate|{ready}|{layout}|root docReady|calc calculate"));
    assert_eq!(value(&s, "calc"), "42");
    // Ready scripts that write nothing: the calculations run once, before form:ready.
    let mut quiet = xdp.clone();
    for start in
        [r#"<event activity="ready" ref="$form">"#, r#"<event activity="ready" ref="$layout">"#, r#"<event activity="docReady" ref="$host">"#]
    {
        // Each ready script writes nothing; its logging moves to an event that never fires.
        quiet =
            quiet.replace(start, &format!(r#"{start}<script contentType="application/x-javascript">1;</script></event><event activity="never">"#));
    }
    let id = s.open("quiet.pdf", None, Arc::new(::xfa::fixtures::shell(&quiet)), None).expect("opens");
    let log = s.get(id).unwrap().form.iter().find(|f| f.name == "log").map(|f| f.value.join("")).unwrap_or_default();
    assert_eq!(log.matches("calc calculate").count(), 1, "{log}");
}

/// An edit's two script runtimes share one field highlight: a change an XFA script makes reaches
/// the field scripts' runner, and one the field scripts make is what the next XFA script reads.
#[test]
fn an_edits_xfa_and_field_scripts_share_the_field_highlight() {
    let cos = craft_pdf::cos::Document::open(Arc::new(fixture(1))).unwrap();
    let mut cx = EditCtx::new(None, 0);
    cx.js = Some(js::JsRunner::new(&cos, "synthetic.pdf", false));
    cx.set_highlight(true);
    assert!(cx.js.as_ref().is_some_and(|js| js.doc.runtime_highlight), "an XFA script's change reaches the field scripts");
    if let Some(js) = cx.js.as_mut() {
        js.doc.runtime_highlight = false;
    }
    assert!(!cx.highlight(), "the next XFA script reads the field scripts' change");
}

/// In a batch of value edits, a later field's change script reads the page count an earlier one's
/// layout left: `bump`'s change shows a tall section (a second page), and `count`'s change, in the
/// same batch, records `xfa.layout.pageCount()`.
#[test]
fn a_later_xfa_edit_in_a_batch_reads_the_page_count_an_earlier_one_left() {
    let script = |js: &str| format!(r#"<event activity="change"><script contentType="application/x-javascript">{js}</script></event>"#);
    let xdp = ::xfa::fixtures::ready_events_template().replace(
        "<field name=\"log\"",
        &format!(
            r#"<field name="bump" w="1in" h="0.3in"><ui><textEdit/></ui>{bump}</field>
 <field name="count" w="1in" h="0.3in"><ui><textEdit/></ui>{count}</field>
 <field name="seen" w="1in" h="0.3in"><ui><textEdit/></ui></field>
 <field name="log""#,
            bump = script(r#"xfa.form.form.tall.presence = "visible";"#),
            count = script("xfa.form.form.seen.rawValue = String(xfa.layout.pageCount());"),
        ),
    );
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("batch.pdf", None, Arc::new(::xfa::fixtures::shell(&xdp)), None).expect("opens");
    let type_in = |name: &str| Edit::SetFieldValue { name: name.into(), value: FieldValue::Text("x".into()) };
    s.apply(id, Edit::Batch { edits: vec![type_in("bump"), type_in("count")], label: "Type".into() }).expect("types");
    let seen = s.get(id).unwrap().form.iter().find(|f| f.name == "seen").map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(seen, vec!["2".to_string()]);
}

/// In a batch of value edits, a later field's change script reads the field highlight an earlier
/// one's set: `on`'s change turns it on, and `look`'s, in the same batch, records what it reads.
/// (A form-script event itself can't be batched.)
#[test]
fn a_later_xfa_edit_in_a_batch_reads_the_highlight_an_earlier_one_set() {
    let script = |js: &str| format!(r#"<event activity="change"><script contentType="application/x-javascript">{js}</script></event>"#);
    let xdp = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="on" w="1in" h="0.3in"><ui><textEdit/></ui>{on}</field>
 <field name="look" w="1in" h="0.3in"><ui><textEdit/></ui>{look}</field>
 <field name="seen" w="2in" h="0.3in"><ui><textEdit/></ui></field>
</subform>
</template>
</xdp:xdp>
"##,
        on = script("app.runtimeHighlight = true;"),
        look = script("xfa.form.form.seen.rawValue = String(app.runtimeHighlight);"),
    );
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("batch.pdf", None, Arc::new(::xfa::fixtures::shell(&xdp)), None).expect("opens");
    let type_in = |name: &str| Edit::SetFieldValue { name: name.into(), value: FieldValue::Text("x".into()) };
    s.apply(id, Edit::Batch { edits: vec![type_in("on"), type_in("look")], label: "Type".into() }).expect("types");
    let seen = s.get(id).unwrap().form.iter().find(|f| f.name == "seen").map(|f| f.value.clone()).unwrap_or_default();
    assert_eq!(seen, vec!["true".to_string()]);
}

/// Field scripts of one edit read the field highlight an earlier one set: `on`'s calculation turns
/// it on, and `seen`'s, which runs after it, records what it reads.
#[test]
fn a_later_field_script_reads_the_highlight_an_earlier_one_set() {
    // Fields `input` (no script), then those named in `calculated` with their calculate scripts,
    // calculated in that order.
    let form = |calculated: &[(&str, &str)]| {
        let text = |name: &str, y: usize, aa: &str| {
            format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T ({name}) /Rect [20 {y} 180 {}] /P 3 0 R /F 4 {aa} >>", y + 20)
        };
        let n = calculated.len();
        let refs = |from: usize| (from..from + n).map(|i| format!("{i} 0 R")).collect::<Vec<_>>().join(" ");
        let mut objs = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R {}] /CO [{}] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv {} 0 R >> >> >> >>",
                refs(5),
                refs(5),
                5 + n
            ),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /Annots [4 0 R {}] >>", refs(5)),
            text("input", 250, ""),
        ];
        for (i, (name, js)) in calculated.iter().enumerate() {
            objs.push(text(name, 220 - 30 * i, &format!("/AA << /C << /S /JavaScript /JS ({js}) >> >>")));
        }
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string());
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        Arc::new(out)
    };
    let seen = ("seen", "event.value = String\\(app.runtimeHighlight\\);");
    let value = |s: &Session, id: DocId, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
    // `on`'s calculation turns it on, and `seen`'s, which runs after it, records what it reads.
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("seen.pdf", None, form(&[("on", "app.runtimeHighlight = true; event.value = 'set';"), seen]), None).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "input".into(), value: FieldValue::Text("1".into()) }).unwrap();
    assert_eq!(value(&s, id, "on"), ["set"]);
    assert_eq!(value(&s, id, "seen"), ["true"], "the later calculation reads the new setting");
    assert!(s.take_js_output(id).requests.contains(&js::Request::Highlight(true)));
    // A button's script that turns it off and changes a field: the calculations it sets off read
    // the new setting too.
    let mut s = Session::new();
    s.set_javascript(true);
    s.set_field_highlight(true);
    let id = s.open("seen.pdf", None, form(&[seen]), None).unwrap();
    let o = s.run_javascript(id, "app.runtimeHighlight = false; getField('input').value = '2';", Some("input")).unwrap();
    assert_eq!(o.requests, [js::Request::Highlight(false)]);
    assert_eq!(value(&s, id, "seen"), ["false"], "the button's own change reaches the calculations");
}

/// A date typed in another of an XFA date field's edit patterns is kept in its first: yymmdd and
/// yyyymd are rewritten as yyyymmdd, and the data holds the date. Text none of them reads is kept
/// as typed, in the field and the data, as another viewer keeps it.
#[test]
fn a_date_typed_by_another_of_an_xfa_fields_edit_patterns_is_kept_in_its_first() {
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("dates.pdf", None, Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::date_alternatives_template())), None).expect("opens");
    let value = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "leave").unwrap().value.clone();
    s.apply(id, Edit::SetFieldValue { name: "leave".into(), value: FieldValue::Text("261018".into()) }).expect("yymmdd is one of its patterns");
    assert_eq!(value(&s), ["20261018"]);
    s.apply(id, Edit::SetFieldValue { name: "leave".into(), value: FieldValue::Text("2026118".into()) }).expect("so is yyyymd");
    assert_eq!(value(&s), ["20261108"]);
    // The data holds the date.
    let data_of = |s: &Session| {
        let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
        let data = ::xfa::parse_datasets(&::xfa::read_packets(&cos).unwrap().unwrap().xdp).expect("a datasets packet");
        data.text_at(&::xfa::som_to_path("form[0].leave[0]")).map(str::to_string)
    };
    assert_eq!(data_of(&s).as_deref(), Some("2026-11-08"));
    s.apply(id, Edit::SetFieldValue { name: "leave".into(), value: FieldValue::Text("2618".into()) }).expect("kept as typed");
    assert_eq!(value(&s), ["2618"]);
    assert_eq!(data_of(&s).as_deref(), Some("2618"));
}

/// A date typed in another of an XFA date field's patterns is rewritten before any of the field's
/// scripts run, so they run once, and a date they refuse stays refused. This validate script counts
/// its runs in `name` and accepts on its second.
#[test]
fn a_date_its_validate_script_refuses_is_not_tried_again() {
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("dates.pdf", None, Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::date_alternatives_template())), None).expect("opens");
    let script = Some("var n = Number(getField('name').value || 0) + 1; getField('name').value = String(n); event.rc = n >= 2;".to_string());
    s.apply(id, Edit::SetFieldScript { name: "leave".into(), event: "validate".into(), script }).unwrap();
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).unwrap().value.clone();
    // Its DDMMMYY pattern reads 18OCT26, which its format would read more loosely too.
    let refused = s.apply(id, Edit::SetFieldValue { name: "leave".into(), value: FieldValue::Text("18OCT26".into()) });
    assert!(refused.is_err(), "the validate script refused it, once");
    assert!(value(&s, "name").is_empty(), "nothing the refused run changed is kept: {:?}", value(&s, "name"));
}

/// Floating fields (XFA 3.3 p. 1222): text that embeds a hidden field shows the value its
/// initialize script gives it, the value a button's script gives it later and the value a
/// calculation gives one, as it does the sheet number and count; the fields sit in an unnamed
/// subform, as forms place them (#6160).
#[test]
fn text_shows_the_values_scripts_give_its_floating_fields() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <subform w="7in" h="9in">
  <field name="Viewer" id="floatViewer" presence="hidden" access="readOnly" w="1in" h="0.3in"><ui><textEdit/></ui>
   <event activity="initialize"><script contentType="application/x-javascript">this.rawValue = "Opened";</script></event><bind match="none"/></field>
  <field name="Sheet" id="floatSheet" presence="hidden" w="1in" h="0.3in"><ui><textEdit/></ui>
   <event activity="ready" ref="$layout"><script contentType="application/x-javascript">this.rawValue = xfa.layout.sheet(this)+1</script></event><bind match="none"/></field>
  <field name="Sheets" id="floatSheets" presence="hidden" w="1in" h="0.3in"><ui><textEdit/></ui>
   <event activity="ready" ref="$layout"><script contentType="application/x-javascript">this.rawValue = xfa.layout.sheetCount()</script></event><bind match="none"/></field>
  <field name="Shout" id="floatShout" presence="hidden" w="1in" h="0.3in"><ui><textEdit/></ui>
   <calculate><script contentType="application/x-javascript">Viewer.rawValue + "!"</script></calculate><bind match="none"/></field>
  <field name="set" y="1in" w="2in" h="0.3in"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">Viewer.rawValue = "Clicked";</script></event></field>
  <draw name="line" y="2in" w="6in" h="1in"><value><exData contentType="text/html"><body xmlns="http://www.w3.org/1999/xhtml" xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><p>Viewer: <span xfa:embedType="uri" xfa:embedMode="raw" xfa:embed="#floatViewer"/><br/>Sheet <span xfa:embed="#floatSheet"/> of <span xfa:embed="#floatSheets"/><br/>Calculated: <span xfa:embed="#floatShout"/></p></body></exData></value></draw>
 </subform>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("float.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    let text = page_texts(&s, id).join(
        "
",
    );
    assert!(text.contains("Viewer: Opened"), "{text}");
    assert!(text.contains("Sheet 1 of 1"), "{text}");
    assert!(text.contains("Calculated: Opened!"), "{text}");
    let o = s.run_javascript(id, "", Some("set")).expect("clicks");
    assert_eq!(o.error, None, "{o:?}");
    let text = page_texts(&s, id).join(
        "
",
    );
    assert!(text.contains("Viewer: Clicked"), "{text}");
    assert!(text.contains("Calculated: Clicked!"), "{text}");
}

/// Text that embeds a field follows its data whoever writes it (XFA 3.3 pp. 221–222): a
/// script writing another field bound to the same data, a script writing a page area's field,
/// a typed value in a plain one-line field, a pick in a drop-down list, and a reset (of a
/// drop-down list, and of a page area's field that has no widget).
#[test]
fn floating_fields_follow_their_data_whoever_writes_it() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="1in" w="7.5in" h="9in"/><medium short="8.5in" long="11in"/>
  <field name="Stamp" id="floatStamp" presence="hidden" w="1in" h="0.3in"><ui><textEdit/></ui></field>
  <draw x="0.5in" y="0.2in" w="5in" h="0.4in"><value><exData contentType="text/html"><body xmlns="http://www.w3.org/1999/xhtml" xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><p>Stamp: <span xfa:embed="#floatStamp"/></p></body></exData></value></draw>
 </pageArea></pageSet>
 <subform w="7in" h="8in">
  <field name="Note" id="floatNote" presence="hidden" w="1in" h="0.3in"><ui><textEdit/></ui></field>
  <area name="box" y="0.5in"><field name="Note" w="2in" h="0.3in"><ui><textEdit/></ui></field></area>
  <field name="Edit" id="floatEdit" y="1in" w="2in" h="0.3in"><ui><textEdit/></ui><value><text>start</text></value></field>
  <field name="Pick" id="floatPick" y="4.5in" w="2in" h="0.3in"><ui><choiceList/></ui><items><text>A</text><text>B</text></items><value><text>A</text></value></field>
  <field name="pickB" y="5in" w="2in" h="0.3in"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">Pick.rawValue = "B";</script></event></field>
  <field name="clearPick" y="5.5in" w="2in" h="0.3in"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">xfa.host.resetData("Pick");</script></event></field>
  <field name="share" y="1.5in" w="2in" h="0.3in"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">box.Note.rawValue = "Shared";</script></event></field>
  <field name="stamp" y="2in" w="2in" h="0.3in"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">front.Stamp.rawValue = "Paid";</script></event></field>
  <field name="clear" y="2.5in" w="2in" h="0.3in"><ui><button/></ui>
   <event activity="click"><script contentType="application/x-javascript">xfa.host.resetData();</script></event></field>
  <draw y="3in" w="6in" h="1in"><value><exData contentType="text/html"><body xmlns="http://www.w3.org/1999/xhtml" xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><p>Note: <span xfa:embed="#floatNote"/><br/>Edit: <span xfa:embed="#floatEdit"/><br/>Pick: <span xfa:embed="#floatPick"/></p></body></exData></value></draw>
 </subform>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("follow.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    let text = |s: &Session| {
        page_texts(s, id).join(
            "
",
        )
    };
    let click = |s: &mut Session, button: &str| {
        let o = s.run_javascript(id, "", Some(button)).expect("clicks");
        assert_eq!(o.error, None, "{button}: {o:?}");
    };
    assert!(text(&s).contains("Edit: start"), "{}", text(&s));
    click(&mut s, "share");
    assert!(text(&s).contains("Note: Shared"), "the field bound to the same data: {}", text(&s));
    click(&mut s, "stamp");
    assert!(text(&s).contains("Stamp: Paid"), "a page area's field: {}", text(&s));
    let edit = s.get(id).unwrap().form.iter().find(|f| f.name.ends_with("Edit")).map(|f| f.name.clone()).expect("the Edit field");
    s.apply(id, Edit::SetFieldValue { name: edit, value: FieldValue::Text("typed".into()) }).unwrap();
    assert!(text(&s).contains("Edit: typed"), "a typed value in a one-line field: {}", text(&s));
    click(&mut s, "pickB");
    assert!(text(&s).contains("Pick: B"), "{}", text(&s));
    click(&mut s, "clearPick");
    assert!(text(&s).contains("Pick: A"), "a reset drop-down list: {}", text(&s));
    let pick = s.get(id).unwrap().form.iter().find(|f| f.name.ends_with("Pick")).map(|f| f.name.clone()).expect("the Pick field");
    s.apply(id, Edit::SetFieldValue { name: pick, value: FieldValue::Choice(vec!["B".into()]) }).unwrap();
    assert!(text(&s).contains("Pick: B"), "a picked value: {}", text(&s));
    click(&mut s, "pickB");
    click(&mut s, "clear");
    let after = text(&s);
    assert!(after.contains("Edit: start") && !after.contains("Shared"), "reset: {after}");
    assert!(after.contains("Pick: A"), "a reset drop-down list: {after}");
    assert!(after.contains("Stamp:") && !after.contains("Paid"), "a reset page-area field with no widget: {after}");
}

/// A reset gives a hidden floating field its default in every row of a repeating subform, not
/// only the first, and each row's text shows it.
#[test]
fn a_reset_clears_a_floating_field_in_every_row() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <subform name="row" layout="tb"><occur min="1" max="-1"/>
  <field name="amount" id="floatAmount" presence="hidden" w="1in" h="0.3in"><ui><textEdit/></ui><value><text>none</text></value></field>
  <draw w="5in" h="0.4in"><value><exData contentType="text/html"><body xmlns="http://www.w3.org/1999/xhtml" xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><p>Amount: <span xfa:embed="#floatAmount"/></p></body></exData></value></draw>
 </subform>
 <field name="clear" w="2in" h="0.3in"><ui><button/></ui>
  <event activity="click"><script contentType="application/x-javascript">xfa.host.resetData();</script></event></field>
</subform>
</template>
<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><row><amount>10</amount></row><row><amount>20</amount></row></form></xfa:data></xfa:datasets>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("rows.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    let text = page_texts(&s, id).join(
        "
",
    );
    assert!(text.contains("Amount: 10") && text.contains("Amount: 20"), "{text}");
    let o = s.run_javascript(id, "", Some("clear")).expect("clicks");
    assert_eq!(o.error, None, "{o:?}");
    let text = page_texts(&s, id).join(
        "
",
    );
    assert_eq!(text.matches("Amount: none").count(), 2, "both rows reset: {text}");
}

/// An XFA button's click script may show the attachments panel; a text field's exit script
/// asking the same is noted on the console and ignored.
#[test]
fn xfa_focus_targets_the_widget_after_relayout() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="go" w="2in" h="0.3in"><ui><button/></ui>
  <event activity="click"><script contentType="application/x-javascript">
   xfa.host.setFocus(note); extra.presence = "hidden";
  </script></event>
 </field>
 <field name="extra" w="2in" h="0.3in"><ui><textEdit/></ui></field>
 <field name="note" w="2in" h="0.3in"><ui><textEdit/></ui></field>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("focus.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).unwrap();
    let note = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "note").unwrap().obj;
    let before = note(&s);
    s.take_js_output(id);
    s.apply(id, Edit::XfaEvent { som: "form[0].go[0]".into(), activity: "click".into() }).unwrap();
    let after = note(&s);
    assert_ne!(before, after);
    let out = s.take_js_output(id);
    assert_eq!(out.requests, [::js::Request::FocusField { name: "note".into(), object_id: crate::js::field_object_id(after) }], "{out:?}");
}

#[test]
fn an_xfa_button_may_show_a_side_panel_and_other_events_may_not() {
    let xdp = r##"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="files" w="2in" h="0.3in"><ui><button/></ui><caption><value><text>Attachments</text></value></caption>
  <event activity="click"><script contentType="application/x-javascript">app.execMenuItem("ShowHideFileAttachment");</script></event></field>
 <field name="note" w="2in" h="0.3in"><ui><textEdit/></ui>
  <event activity="exit"><script contentType="application/x-javascript">app.execMenuItem("ShowHideFileAttachment");</script></event></field>
</subform>
</template>
</xdp:xdp>
"##;
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("files.pdf", None, Arc::new(::xfa::fixtures::shell(xdp)), None).expect("opens");
    s.take_js_output(id);
    s.apply(id, Edit::XfaEvent { som: "form[0].files[0]".into(), activity: "click".into() }).unwrap();
    let out = s.take_js_output(id);
    assert_eq!(out.requests, [::js::Request::ShowPanel(::js::Panel::Attachments)], "{out:?}");
    s.apply(id, Edit::SetFieldValue { name: "note".into(), value: FieldValue::Text("x".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.requests.is_empty(), "only a click shows a panel: {out:?}");
    assert!(out.console.iter().any(|c| c.contains("show a side panel")), "{:?}", out.console);
}

/// A validate script that asks for Save As and a side panel gets neither, with a console note
/// for each; a button's script may still open Save As.
#[test]
fn a_fields_own_script_may_not_save_as_or_show_a_panel() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    s.apply(
        id,
        Edit::SetFieldScript {
            name: "qty".into(),
            event: "validate".into(),
            script: Some("app.execMenuItem('SaveAs'); app.execMenuItem('ShowHideFileAttachment');".into()),
        },
    )
    .unwrap();
    s.take_js_output(id);
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("4".into()) }).unwrap();
    let out = s.take_js_output(id);
    assert!(out.requests.is_empty(), "a validate script runs unasked: {out:?}");
    assert_eq!(out.console.iter().filter(|c| c.contains("only a button may")).count(), 2, "{:?}", out.console);
    // A button's script may.
    let o = s.run_javascript(id, "app.execMenuItem('SaveAs');", Some("go")).unwrap();
    assert_eq!(o.requests, [js::Request::SaveAs]);
}

/// Transforming an added image, then rotating it, must keep the moved position.
#[test]
fn added_image_transform_then_rotate_keeps_position() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([20.0, 20.0, 60.0, 60.0]), name: "p.png".into(), bytes: Arc::new(png) }).unwrap();
    let rect = |s: &Session| s.get(id).unwrap().page_images(0)[0].rect;
    // Translate by (100, 100): matrix [1, 0, 0, 1, 100, 100]
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([1.0, 0.0, 0.0, 1.0, 100.0, 100.0]) }).unwrap();
    let transformed = rect(&s);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Rotate(1) }).unwrap();
    let rotated = rect(&s);
    let c = |r: [f64; 4]| ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    let (a, b) = (c(transformed), c(rotated));
    assert!((a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0, "rotate moved the centre from {a:?} to {b:?}");
}

#[test]
fn added_image_move_and_transform_on_rotated_and_user_unit_pages() {
    let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, vec![255u8; 12]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let png_bytes = Arc::new(png);

    let cases = [(90, 1.0), (180, 1.0), (270, 1.0), (0, 2.0), (90, 2.0)];

    for (rotate, user_unit) in cases {
        let pdf = fixture_with_rotation_and_user_unit(rotate, user_unit);
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        let id = s.open("test.pdf", None, Arc::new(pdf), None).expect("opens");

        s.apply(id, Edit::AddImage { page: 0, rect: Some([10.0, 10.0, 50.0, 50.0]), name: "img.png".into(), bytes: png_bytes.clone() }).unwrap();

        // Target user-space rectangle R
        let r = [30.0, 40.0, 80.0, 90.0];
        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move(r) }).unwrap();

        let painted = s.get(id).unwrap().page_images(0)[0].rect;
        for i in 0..4 {
            assert!(
                (painted[i] - r[i]).abs() < 1e-3,
                "Move: rotate={rotate}, user_unit={user_unit}: painted[{i}] = {}, expected {}",
                painted[i],
                r[i]
            );
        }

        let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
        let added = ::edit::list_added(&cos);
        assert_eq!(added.len(), 1);
        let stream_obj = match &*cos.get(added[0].obj) {
            craft_pdf::cos::Object::Stream(s) => s.clone(),
            other => panic!("expected stream, got {other:?}"),
        };
        let pc_rect = stream_obj
            .dict
            .get(b"PCAdded")
            .and_then(|o| cos.resolve(o).as_dict().cloned())
            .and_then(|d| d.get(b"Rect").cloned())
            .and_then(|o| cos.resolve(&o).as_array().cloned())
            .unwrap();
        let pc_box: [f64; 4] =
            [pc_rect[0].as_f64().unwrap(), pc_rect[1].as_f64().unwrap(), pc_rect[2].as_f64().unwrap(), pc_rect[3].as_f64().unwrap()];
        let content = String::from_utf8(stream_obj.decoded().unwrap()).unwrap();
        let re_idx = content.find(" re W n").expect("re W n in content stream");
        let prefix = &content[..re_idx];
        let nums: Vec<f64> =
            prefix.split_whitespace().rev().take(4).collect::<Vec<_>>().into_iter().rev().map(|val| val.parse::<f64>().unwrap()).collect();
        assert_eq!(nums.len(), 4);
        let (rx, ry, rw, rh) = (nums[0], nums[1], nums[2], nums[3]);
        assert!((rx - pc_box[0]).abs() < 1e-3, "re x {rx} != pc_box[0] {}", pc_box[0]);
        assert!((ry - pc_box[1]).abs() < 1e-3, "re y {ry} != pc_box[1] {}", pc_box[1]);
        assert!((rw - (pc_box[2] - pc_box[0])).abs() < 1e-3, "re w {rw} != {}", pc_box[2] - pc_box[0]);
        assert!((rh - (pc_box[3] - pc_box[1])).abs() < 1e-3, "re h {rh} != {}", pc_box[3] - pc_box[1]);

        // Transform test: user-space translation by (10, 10)
        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([1.0, 0.0, 0.0, 1.0, 10.0, 10.0]) }).unwrap();

        let expected_transformed = [r[0] + 10.0, r[1] + 10.0, r[2] + 10.0, r[3] + 10.0];
        let painted_transformed = s.get(id).unwrap().page_images(0)[0].rect;
        for i in 0..4 {
            assert!(
                (painted_transformed[i] - expected_transformed[i]).abs() < 1e-3,
                "Transform: rotate={rotate}, user_unit={user_unit}: painted[{i}] = {}, expected {}",
                painted_transformed[i],
                expected_transformed[i]
            );
        }
    }
}

#[test]
fn mirroring_transform_on_added_image_flips_and_non_finite_is_refused() {
    let make_png = |rgb: [u8; 3]| {
        let data = [rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2]].to_vec();
        let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, data).unwrap();
        Arc::new(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap())
    };
    let png1 = make_png([255, 0, 0]);

    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([0.0, 0.0, 80.0, 40.0]), name: "img1.png".into(), bytes: png1 }).unwrap();

    let initial_img = s.get(id).unwrap().page_images(0)[0].clone();
    assert_eq!(initial_img.rect, [0.0, 0.0, 80.0, 40.0]);
    assert!(initial_img.matrix[0] > 0.0, "initially unflipped");

    // Mirroring transform: [-1.0, 0.0, 0.0, 1.0, 80.0, 0.0]
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([-1.0, 0.0, 0.0, 1.0, 80.0, 0.0]) }).unwrap();

    let flipped_img = s.get(id).unwrap().page_images(0)[0].clone();
    assert!(flipped_img.matrix[0] < 0.0, "horizontal mirror flips matrix x-axis, got matrix: {:?}", flipped_img.matrix);

    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let added = ::edit::list_added(&cos);
    assert_eq!(added.len(), 1);
    let AddedContent::Image(ai) = &added[0].content else { panic!("expected added image") };
    assert!(ai.flip_h, "PCAdded record must have flip_h = true");

    // Mirroring horizontally again flips it back
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([-1.0, 0.0, 0.0, 1.0, 80.0, 0.0]) }).unwrap();
    let unflipped_img = s.get(id).unwrap().page_images(0)[0].clone();
    assert!(unflipped_img.matrix[0] > 0.0, "double horizontal mirror restores positive x-axis");
    let cos2 = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let AddedContent::Image(ai2) = &::edit::list_added(&cos2)[0].content else { panic!("expected added image") };
    assert!(!ai2.flip_h, "PCAdded record must have flip_h = false");

    // Mirroring vertically: [1.0, 0.0, 0.0, -1.0, 0.0, 40.0]
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([1.0, 0.0, 0.0, -1.0, 0.0, 40.0]) }).unwrap();
    let v_flipped_img = s.get(id).unwrap().page_images(0)[0].clone();
    assert!(v_flipped_img.matrix[3] < 0.0, "vertical mirror flips matrix y-axis, got matrix: {:?}", v_flipped_img.matrix);
    let cos3 = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let AddedContent::Image(ai3) = &::edit::list_added(&cos3)[0].content else { panic!("expected added image") };
    assert!(ai3.flip_v, "PCAdded record must have flip_v = true");

    // Non-finite transform must be refused with error
    let res = s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]) });
    assert!(res.is_err(), "NaN transform must be refused");

    let res_inf = s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([1.0, 0.0, 0.0, f64::INFINITY, 0.0, 0.0]) });
    assert!(res_inf.is_err(), "infinite transform must be refused");

    let res_move = s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([f64::NAN, 20.0, 100.0, 60.0]) });
    assert!(res_move.is_err(), "NaN position must be refused");
}

#[test]
fn transform_on_added_image_folds_quarter_turns_and_promotes_non_axis_aligned() {
    let make_png = |rgb: [u8; 3]| {
        let data = [rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2], rgb[0], rgb[1], rgb[2]].to_vec();
        let img = craft_image_codecs::Image::from_u8(2, 2, craft_image_codecs::ChannelLayout::Rgb, data).unwrap();
        Arc::new(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap())
    };
    let png1 = make_png([0, 128, 255]);

    let (mut s, id) = session_with(1);
    s.apply(id, Edit::AddImage { page: 0, rect: Some([100.0, 100.0, 200.0, 150.0]), name: "img.png".into(), bytes: png1 }).unwrap();

    // 1. A pure 90° clockwise rotation matrix about the image centre:
    let rot_90_cw = ::edit::turn_about_centre([100.0, 100.0, 200.0, 150.0], 1, false, false);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform(rot_90_cw) }).unwrap();

    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let added = ::edit::list_added(&cos);
    assert_eq!(added.len(), 1, "stays as PCAdded image");
    let AddedContent::Image(ai) = &added[0].content else { panic!("expected added image") };
    assert_eq!(ai.rotation, 3, "quarter turn clockwise folds into ai.rotation = 3 (270° CCW)");
    // Centre is (150, 125); rotated width=50, height=100 -> [125, 75, 175, 175]
    assert!((ai.rect[0] - 125.0).abs() < 1e-4);
    assert!((ai.rect[1] - 75.0).abs() < 1e-4);
    assert!((ai.rect[2] - 175.0).abs() < 1e-4);
    assert!((ai.rect[3] - 175.0).abs() < 1e-4);

    // 2. A pure 90° counter-clockwise rotation matrix:
    let rot_90_ccw = ::edit::turn_about_centre(ai.rect, 3, false, false);
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform(rot_90_ccw) }).unwrap();

    let cos2 = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    let AddedContent::Image(ai2) = &::edit::list_added(&cos2)[0].content else { panic!("expected added image") };
    assert_eq!(ai2.rotation, 0, "quarter turn counter-clockwise restores ai.rotation = 0");
    assert!((ai2.rect[0] - 100.0).abs() < 1e-4);
    assert!((ai2.rect[1] - 100.0).abs() < 1e-4);
    assert!((ai2.rect[2] - 200.0).abs() < 1e-4);
    assert!((ai2.rect[3] - 150.0).abs() < 1e-4);

    // Arbitrary transforms promote the added image, just like RotateBy.
    let initial_matrix = s.get(id).unwrap().page_images(0)[0].matrix;
    let rot_45 = ::edit::turn_by_degrees([100.0, 100.0, 200.0, 150.0], 45.0).unwrap();
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform(rot_45) }).unwrap();
    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    assert!(::edit::list_added(&cos).is_empty(), "arbitrary transform promotes the image");
    assert_eq!(s.get(id).unwrap().page_images(0).len(), 1);
    let expected = craft_pdf::cos::content::Matrix(initial_matrix).then(&craft_pdf::cos::content::Matrix(rot_45)).0;
    let actual = s.get(id).unwrap().page_images(0)[0].matrix;
    assert!(actual.into_iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3), "{actual:?} != {expected:?}");
    s.undo(id).unwrap();
    let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
    assert_eq!(::edit::list_added(&cos).len(), 1, "undo restores added-image editability");
    s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform([1.0, 0.5, 0.0, 1.0, 0.0, 0.0]) }).unwrap();
    assert_eq!(s.get(id).unwrap().page_images(0).len(), 1);
}

#[test]
fn test_added_image_transform_reflections_with_rotation() {
    let make_asymmetric_png = || {
        let mut px = Vec::with_capacity(20 * 20 * 3);
        for y in 0..20 {
            for x in 0..20 {
                let color = match (x < 10, y < 10) {
                    (true, true) => [255, 0, 0],     // TL: Red
                    (false, true) => [0, 255, 0],    // TR: Green
                    (true, false) => [0, 0, 255],    // BL: Blue
                    (false, false) => [255, 255, 0], // BR: Yellow
                };
                px.extend_from_slice(&color);
            }
        }
        let img = craft_image_codecs::Image::from_u8(20, 20, craft_image_codecs::ChannelLayout::Rgb, px).unwrap();
        Arc::new(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap())
    };

    let colour_at = |s: &Session, id: DocId, x: u32, y_from_top: u32| -> [u8; 3] {
        let doc = s.get(id).unwrap();
        let mut r = render::PageRenderer::new(doc.bytes.clone(), Default::default());
        let out = r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        let i = ((y_from_top * out.width + x) * 4) as usize;
        [out.rgba[i], out.rgba[i + 1], out.rgba[i + 2]]
    };

    let is_red = |c: [u8; 3]| c[0] > 200 && c[1] < 50 && c[2] < 50;
    let is_green = |c: [u8; 3]| c[0] < 50 && c[1] > 200 && c[2] < 50;
    let is_blue = |c: [u8; 3]| c[0] < 50 && c[1] < 50 && c[2] > 200;
    let is_yellow = |c: [u8; 3]| c[0] > 200 && c[1] > 200 && c[2] < 50;

    let check_quadrants =
        |s: &Session, id: DocId, tl: fn([u8; 3]) -> bool, tr: fn([u8; 3]) -> bool, bl: fn([u8; 3]) -> bool, br: fn([u8; 3]) -> bool, label: &str| {
            let c_tl = colour_at(s, id, 75, 125);
            let c_tr = colour_at(s, id, 125, 125);
            let c_bl = colour_at(s, id, 75, 175);
            let c_br = colour_at(s, id, 125, 175);
            assert!(tl(c_tl), "{label} TL mismatch: got {:?}", c_tl);
            assert!(tr(c_tr), "{label} TR mismatch: got {:?}", c_tr);
            assert!(bl(c_bl), "{label} BL mismatch: got {:?}", c_bl);
            assert!(br(c_br), "{label} BR mismatch: got {:?}", c_br);
        };

    // --- CASE 1: 90° clockwise rotation (ImageEdit::Rotate(1), ai.rotation = 3) ---
    // Unrotated: TL=Red, TR=Green, BL=Blue, BR=Yellow.
    // After 90° CW: TL=Blue, TR=Red, BL=Yellow, BR=Green.
    {
        // 1a: Flip Horizontal after 90° rotation
        let (mut s, id) = session_with(1);
        s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 150.0, 200.0]), name: "img.png".into(), bytes: make_asymmetric_png() })
            .unwrap();
        check_quadrants(&s, id, is_red, is_green, is_blue, is_yellow, "initial");

        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Rotate(1) }).unwrap();
        check_quadrants(&s, id, is_blue, is_red, is_yellow, is_green, "90° CW");

        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Flip { horizontal: true } }).unwrap();
        let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
        let AddedContent::Image(ai) = &::edit::list_added(&cos)[0].content else { panic!() };
        assert_eq!(ai.rotation, 3);
        assert!(!ai.flip_h, "at 90° rotation, horizontal flip toggles flip_v, not flip_h");
        assert!(ai.flip_v, "at 90° rotation, horizontal flip toggles flip_v");
        // Flipping horizontally on screen swaps left & right columns: TL=Red, TR=Blue, BL=Green, BR=Yellow
        check_quadrants(&s, id, is_red, is_blue, is_green, is_yellow, "90° CW + flip horizontal");
    }

    {
        // 1b: Flip Vertical after 90° rotation
        let (mut s, id) = session_with(1);
        s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 150.0, 200.0]), name: "img.png".into(), bytes: make_asymmetric_png() })
            .unwrap();
        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Rotate(1) }).unwrap();

        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Flip { horizontal: false } }).unwrap();
        let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
        let AddedContent::Image(ai) = &::edit::list_added(&cos)[0].content else { panic!() };
        assert_eq!(ai.rotation, 3);
        assert!(ai.flip_h, "at 90° rotation, vertical flip toggles flip_h");
        assert!(!ai.flip_v, "at 90° rotation, vertical flip toggles flip_h, not flip_v");
        // Flipping vertically on screen swaps top & bottom rows: TL=Yellow, TR=Green, BL=Blue, BR=Red
        check_quadrants(&s, id, is_yellow, is_green, is_blue, is_red, "90° CW + flip vertical");
    }

    // --- CASE 2: 270° clockwise rotation (ImageEdit::Rotate(3), ai.rotation = 1) ---
    // Unrotated: TL=Red, TR=Green, BL=Blue, BR=Yellow.
    // After 270° CW: TL=Green, TR=Yellow, BL=Red, BR=Blue.
    {
        // 2a: Flip Horizontal after 270° rotation
        let (mut s, id) = session_with(1);
        s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 150.0, 200.0]), name: "img.png".into(), bytes: make_asymmetric_png() })
            .unwrap();
        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Rotate(3) }).unwrap();
        check_quadrants(&s, id, is_green, is_yellow, is_red, is_blue, "270° CW");

        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Flip { horizontal: true } }).unwrap();
        let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
        let AddedContent::Image(ai) = &::edit::list_added(&cos)[0].content else { panic!() };
        assert_eq!(ai.rotation, 1);
        assert!(!ai.flip_h, "at 270° rotation, horizontal flip toggles flip_v, not flip_h");
        assert!(ai.flip_v, "at 270° rotation, horizontal flip toggles flip_v");
        // Flipping horizontally on screen swaps left & right columns: TL=Yellow, TR=Green, BL=Blue, BR=Red
        check_quadrants(&s, id, is_yellow, is_green, is_blue, is_red, "270° CW + flip horizontal");
    }

    {
        // 2b: Flip Vertical after 270° rotation
        let (mut s, id) = session_with(1);
        s.apply(id, Edit::AddImage { page: 0, rect: Some([50.0, 100.0, 150.0, 200.0]), name: "img.png".into(), bytes: make_asymmetric_png() })
            .unwrap();
        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Rotate(3) }).unwrap();

        s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Flip { horizontal: false } }).unwrap();
        let cos = craft_pdf::cos::Document::open(s.get(id).unwrap().bytes.clone()).unwrap();
        let AddedContent::Image(ai) = &::edit::list_added(&cos)[0].content else { panic!() };
        assert_eq!(ai.rotation, 1);
        assert!(ai.flip_h, "at 270° rotation, vertical flip toggles flip_h");
        assert!(!ai.flip_v, "at 270° rotation, vertical flip toggles flip_h, not flip_v");
        // Flipping vertically on screen swaps top & bottom rows: TL=Red, TR=Blue, BL=Green, BR=Yellow
        check_quadrants(&s, id, is_red, is_blue, is_green, is_yellow, "270° CW + flip vertical");
    }
}

/// ISO 32000-2 Table 192, 12.7.5.2.3 and Table 228 (Comb): a check box, a push button, a comb
/// field the file leaves to the viewer. The page as displayed and printed as an image shows the
/// check box's caption symbol in its text colour, the button's grey face and the comb's cells in
/// the border colour, and saving writes the file as it was.
#[test]
fn buttons_and_combs_left_to_the_viewer_are_displayed() {
    let pdf = b"%PDF-1.7\n\
        1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm 4 0 R >> endobj\n\
        2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
        3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Annots [6 0 R 7 0 R 8 0 R] >> endobj\n\
        4 0 obj << /Fields [6 0 R 7 0 R 8 0 R] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 5 0 R >> >> >> endobj\n\
        5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> endobj\n\
        6 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /T (k) /V /Yes /AS /Yes /DA (/ZaDb 0 Tf 1 0 0 rg) /MK << /CA (8) /BC [0 0 0] >> /Rect [20 150 60 190] /F 4 /P 3 0 R >> endobj\n\
        7 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (o) /DA (/Helv 12 Tf 0 g) /MK << /CA (Press) /BG [0.8 0.8 0.8] /BC [0 0 0] >> /BS << /W 2 /S /B >> /Rect [100 150 220 190] /F 4 /P 3 0 R >> endobj\n\
        8 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /Ff 16777216 /MaxLen 4 /T (d) /V (AB) /DA (/Helv 12 Tf 0 g) /MK << /BC [0 0 1] >> /Rect [20 80 220 110] /F 4 /P 3 0 R >> endobj\n\
        trailer << /Root 1 0 R >>\n%%EOF"
        .to_vec();
    let render = |bytes: Arc<Vec<u8>>| {
        let mut r = render::PageRenderer::new(bytes, render::RenderConfig::default());
        r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() })
    };
    // Pixels of the page (drawn at scale 1, 400 x 200) in user-space box x0..x1, y0..y1 that `keep`.
    let count = |page: &render::RenderedPage, (x0, y0, x1, y1): (u32, u32, u32, u32), keep: &dyn Fn(&[u8; 4]) -> bool| {
        let (px, _) = page.rgba.as_chunks::<4>();
        (200 - y1..200 - y0)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| px.get((y * page.width + x) as usize).is_some_and(keep))
            .count()
    };
    let red = |p: &[u8; 4]| p[0] > 200 && p[1] < 80 && p[2] < 80;
    let grey = |p: &[u8; 4]| (180..=230).contains(&p[0]) && p[0] == p[1] && p[1] == p[2];
    // Bluish: a 1 pt line on a pixel edge is half blue on each side.
    let blue = |p: &[u8; 4]| p[2] > 200 && p[0] < 180 && p[1] < 180 && p[0] + 40 < p[2];
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(pdf), None).unwrap();
    let shown = render(s.get(id).unwrap().display.clone());
    assert!(count(&shown, (24, 154, 56, 186), &red) > 60, "the check box's red cross");
    assert!(count(&shown, (104, 154, 216, 186), &grey) > 1000, "the push button's grey face");
    // The comb's three inner lines at x = 70, 120 and 170, between its cells.
    for x in [70, 120, 170] {
        assert!(count(&shown, (x - 1, 84, x + 1, 106), &blue) >= 20, "a cell line at {x}");
    }
    assert_eq!(count(&shown, (95, 84, 97, 106), &blue), 0, "no line inside a cell");
    // Print as Image: the page as a picture, at 72 dpi so it is the size of the page here.
    let raster = print::Raster { dpi: 72.0, grayscale: false, black_only: false, colour: None };
    let pictures = crate::print_raster::rasterize(s.get(id).unwrap(), &[0], &raster, print::Content::Document).unwrap();
    let printed = render(Arc::new(pictures));
    assert!(count(&printed, (24, 154, 56, 186), &red) > 60, "the check box prints");
    assert!(count(&printed, (104, 154, 216, 186), &grey) > 1000, "and the push button");
    // The file is saved as it was: no widget has an appearance.
    let saved = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    for f in ::forms::fields(&saved) {
        assert!(saved.get(f.widgets[0].obj).as_dict().is_some_and(|d| !d.contains(b"AP")), "{} has no appearance", f.name);
    }
}

/// An XFA form imports the comments of a PDF with binary bytes before its header, instead of
/// refusing it as a data file in an unknown encoding.
#[test]
fn an_xfa_form_imports_comments_from_a_pdf_with_binary_bytes_before_its_header() {
    let data = "<form><page1><country>JP</country></page1></form>";
    let bytes = Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::fields_template(data)));
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("fields.pdf", None, bytes, None).expect("opens");
    let review = pdf_with_annots(&[b"<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (from the review) /P 3 0 R >>"]);
    let prefixed = [b"\xC0\xC1\xF5\n".as_slice(), &review].concat();
    s.apply(id, Edit::ImportData { name: "prefixed.pdf".into(), bytes: Arc::new(prefixed) }).unwrap();
    let contents: Vec<_> = s.get(id).unwrap().info.annotations.iter().map(|a| a.contents.clone()).collect();
    assert!(contents.contains(&Some("from the review".to_string())), "{contents:?}");
}

/// ISO 32000-2 Table 224 (`/NeedAppearances`) and Table 192 (`/MK /CA`): a form that leaves its
/// appearances to the viewer shows its check boxes and radio buttons drawn from `/MK`, over the
/// filled squares the file carries: a checked box its check mark (ZapfDingbats `4`), an unchecked
/// one its empty border, a radio button its dot (`l`), on screen and printed as an image. Without
/// `/NeedAppearances` the file's own squares show. Saving writes the file as it was.
#[test]
fn need_appearances_buttons_are_displayed_from_their_captions() {
    let pdf = |need: bool| {
        let flag = if need { "/NeedAppearances true " } else { "" };
        format!(
            "%PDF-1.7\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R /AcroForm 4 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Annots [6 0 R 7 0 R 8 0 R] >> endobj\n\
             4 0 obj << /Fields [6 0 R 7 0 R 8 0 R] {flag}/DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 5 0 R >> >> >> endobj\n\
             5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> endobj\n\
             6 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /T (on) /V /Yes /AS /Yes /DA (/Helv 0 Tf 0 g) /MK << /BC [0 0 0] /CA (4) >> /Rect [20 100 60 140] /F 4 /P 3 0 R /AP << /N << /Yes 9 0 R /Off 9 0 R >> >> >> endobj\n\
             7 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /T (off) /V /Off /AS /Off /DA (/Helv 0 Tf 0 g) /MK << /BC [0 0 0] /CA (4) >> /Rect [100 100 140 140] /F 4 /P 3 0 R /AP << /N << /Yes 9 0 R /Off 9 0 R >> >> >> endobj\n\
             8 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /Ff 32768 /T (radio) /V /B /AS /B /DA (/Helv 0 Tf 0 g) /MK << /BC [0 0 0] /CA (l) >> /Rect [180 100 220 140] /F 4 /P 3 0 R /AP << /N << /B 9 0 R /Off 9 0 R >> >> >> endobj\n\
             9 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 40 40] /Length 18 >> stream\n0 g 4 4 32 32 re f\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF"
        )
        .into_bytes()
    };
    let render = |bytes: Arc<Vec<u8>>| {
        let mut r = render::PageRenderer::new(bytes, render::RenderConfig::default());
        r.render(render::RenderRequest { page: 0, scale: 1.0, ..Default::default() })
    };
    // Dark pixels of the page (drawn at scale 1, 400 x 200) in the user-space box x0..x1, y0..y1.
    let ink = |page: &render::RenderedPage, (x0, y0, x1, y1): (u32, u32, u32, u32)| {
        let (px, _) = page.rgba.as_chunks::<4>();
        (200 - y1..200 - y0)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| px.get((y * page.width + x) as usize).is_some_and(|p| p[0] < 128 && p[1] < 128 && p[2] < 128))
            .count()
    };
    // In a widget whose lower-left corner is (x, y): its whole inside, the top-left of its inside
    // (where a check mark leaves the box empty), and the lower-left corner (outside a dot).
    let inside = |x: u32, y: u32| (x + 6, y + 6, x + 34, y + 34);
    let top_left = |x: u32, y: u32| (x + 6, y + 26, x + 14, y + 34);
    let corner = |x: u32, y: u32| (x + 5, y + 5, x + 9, y + 9);
    let mut s = Session::new();
    let id = s.open("form.pdf", None, Arc::new(pdf(true)), None).unwrap();
    let shown = render(s.get(id).unwrap().display.clone());
    let raster = print::Raster { dpi: 72.0, grayscale: false, black_only: false, colour: None };
    let pictures = crate::print_raster::rasterize(s.get(id).unwrap(), &[0], &raster, print::Content::Document).unwrap();
    let printed = render(Arc::new(pictures));
    for (page, how) in [(&shown, "shown"), (&printed, "printed")] {
        let (check, check_corner) = (ink(page, inside(20, 100)), ink(page, top_left(20, 100)));
        assert!(check > 100 && check < 600, "{how}: a check mark, not the 28 x 28 square: {check}");
        assert_eq!(check_corner, 0, "{how}: the check mark leaves the top left empty");
        assert_eq!(ink(page, inside(100, 100)), 0, "{how}: the unchecked box is empty");
        assert!(ink(page, (100, 100, 140, 102)) > 30, "{how}: and keeps its border");
        let dot = ink(page, (188, 108, 212, 132));
        assert!(dot > 300 && ink(page, corner(180, 100)) == 0, "{how}: the radio button's dot: {dot}");
    }
    let saved = s.save_bytes(id).unwrap();
    assert!(saved.windows(18).any(|w| w == b"0 g 4 4 32 32 re f"), "the file keeps its own appearances");

    // Without /NeedAppearances the file's filled squares are shown.
    let id = s.open("plain.pdf", None, Arc::new(pdf(false)), None).unwrap();
    let shown = render(s.get(id).unwrap().display.clone());
    for x in [20, 100, 180] {
        assert!(ink(&shown, inside(x, 100)) > 700, "the file's square at {x}");
    }
}

/// A form saved with its pages whose signature box sits deeper than the 32 nested fields looked
/// through counts as signed, as the xfa crate counts it, so it is left as saved rather than laid
/// out again over a signature that may be there; nested less deep, unsigned, it is laid out.
#[test]
fn a_saved_form_too_deep_to_read_through_is_left_as_saved() {
    let xfa = |depth: usize| {
        let mut s = Session::new();
        let id = s.open("deep.pdf", None, Arc::new(::xfa::fixtures::deep_saved_with_pages_shell(depth)), None).expect("opens");
        s.get(id).unwrap().info.xfa
    };
    assert_eq!(xfa(5), Some(render::Xfa::Dynamic), "nested, unsigned: laid out");
    assert_eq!(xfa(40), Some(render::Xfa::Static), "too deep to tell: left as saved");
}

/// The renderer's inspection and the xfa crate each decide whether a form saved with its pages
/// is laid out again from its template, each walking the field tree for a signature in its own
/// way (the renderer reads the file through lopdf, the xfa crate through cos). They agree on every
/// such form: required or not, signed or not, and a signature box nested from shallow to past
/// the depth either looks through.
#[test]
fn the_renderer_and_the_xfa_crate_agree_on_which_saved_forms_are_laid_out() {
    let mut forms: Vec<(String, Vec<u8>)> = Vec::new();
    for render in ["required", "forbidden", ""] {
        for signed in [false, true] {
            forms.push((format!("{render:?}, signed {signed}"), ::xfa::fixtures::saved_with_pages_shell(render, signed)));
        }
    }
    for depth in [1, 5, 30, 31, 32, 33, 34, 40] {
        forms.push((format!("nested {depth} deep"), ::xfa::fixtures::deep_saved_with_pages_shell(depth)));
    }
    for (what, bytes) in forms {
        let bytes = Arc::new(bytes);
        let info = render::inspect(bytes.clone(), None).expect("inspects");
        let cos = craft_pdf::cos::Document::open(bytes).expect("opens");
        assert_eq!(info.xfa == Some(render::Xfa::Dynamic), ::xfa::is_dynamic(&cos), "{what}");
    }
}

/// A page still exists after its only master widget is hidden: its master nodes stay in the
/// script model, so a later script can address them again (test from wireless89's review of
/// #5368).
#[test]
fn xfa_page_master_instance_survives_hiding_its_last_widget() {
    let template = ::xfa::fixtures::repeated_print_button_template()
        .replace(r#"xfa.host.print(1, "0", (xfa.host.numPages -1).toString(), 0, 0, 0, 0, 0);"#, r#"this.presence = "hidden";"#)
        .replace(
            "</subform></template>",
            r#"<field name="restore" w="100pt" h="25pt"><ui><button/></ui>
<event activity="click"><script contentType="application/x-javascript">xfa.resolveNode("master[2].PrintButton1").presence = "visible";</script></event></field></subform></template>"#,
        );
    let (tpl, _) = ::xfa::parse(&template).unwrap();
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    let id = s.open("hidden-master.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    let out = s.run_javascript(id, "", Some("PrintButton1_3")).unwrap();
    assert_eq!(out.error, None, "{out:?}");
    let cos = &s.get(id).unwrap().editor.as_ref().unwrap().cos;
    assert_eq!(organize::page_count(cos).unwrap(), 3, "the body still fills three pages");
    assert!(!s.get(id).unwrap().form.iter().any(|f| f.name == "PrintButton1_3"));
    let uses = ::xfa::page_area_uses(cos, &tpl);
    let restored = s.run_javascript(id, "", Some("restore")).unwrap();
    assert_eq!((uses.get("master").copied(), restored.error), (Some(3), None), "the third page master remains addressable by scripts");
}

/// Page-local values and a globally bound control survive relayout, disappearing and
/// reappearing pages, incremental saves and vector printing (test from wireless89's review of #5368).
#[test]
fn xfa_master_values_survive_page_changes_save_reopen_and_print() {
    fn name(s: &Session, id: DocId, som: &str) -> String {
        let d = s.get(id).unwrap();
        ::xfa::fields_by_som(&d.editor.as_ref().unwrap().cos).get(som).unwrap_or_else(|| panic!("missing {som}")).clone()
    }
    fn set(s: &mut Session, id: DocId, som: &str, text: &str) {
        let n = name(s, id, som);
        s.apply(id, Edit::SetFieldValue { name: n, value: FieldValue::Text(text.into()) }).unwrap();
    }
    fn check(s: &Session, id: DocId, expected: &[&str]) {
        let d = s.get(id).unwrap();
        // Inspect the actual PDF tree: refreshing the cached view after XFA relayout is
        // a separate issue (#4604), not part of this master-value regression.
        assert_eq!(organize::page_count(&d.editor.as_ref().unwrap().cos).unwrap(), expected.len());
        let by_som = ::xfa::fields_by_som(&d.editor.as_ref().unwrap().cos);
        assert_eq!(by_som.keys().filter(|som| som.ends_with(".stamp[0]")).count(), expected.len());
        for (page, value) in expected.iter().enumerate() {
            for (field, expected) in [("stamp", *value), ("shared", "GLOBAL_VALUE")] {
                let n = name(s, id, &format!("master[{page}].{field}[0]"));
                assert_eq!(d.form.iter().find(|f| f.name == n).unwrap().value, [expected], "page {page}: {field}");
            }
        }
    }
    let template = master_round_trip_review_template();
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    let mut id = s.open("masters.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
    assert_eq!(s.get(id).unwrap().info.pages.len(), 3);
    for (page, value) in ["MASTER_A", "MASTER_B", "MASTER_C"].iter().enumerate() {
        set(&mut s, id, &format!("master[{page}].stamp[0]"), value);
    }
    check(&s, id, &["MASTER_A", "MASTER_B", "MASTER_C"]);
    let mark = name(&s, id, "master[1].mark[0]");
    let out = s.run_javascript(id, "throw new Error('AcroForm fallback ran')", Some(&mark)).unwrap();
    assert_eq!(out.error, None, "{out:?}");
    check(&s, id, &["MASTER_A", "MASTER_B_CLICK", "MASTER_C"]);
    let more = name(&s, id, "form[0].page1[0].more[0]");
    s.apply(id, Edit::SetFieldValue { name: more.clone(), value: FieldValue::Check(false) }).unwrap();
    assert!(s.take_js_output(id).errors.is_empty());
    check(&s, id, &["MASTER_A", "MASTER_B_CLICK"]);
    s.undo(id).unwrap();
    check(&s, id, &["MASTER_A", "MASTER_B_CLICK", "MASTER_C"]);
    s.redo(id).unwrap();
    check(&s, id, &["MASTER_A", "MASTER_B_CLICK"]);
    s.apply(id, Edit::SetFieldValue { name: more, value: FieldValue::Check(true) }).unwrap();
    check(&s, id, &["MASTER_A", "MASTER_B_CLICK", "MASTER_C"]);
    for cycle in 0..3 {
        let saved = s.save_bytes(id).unwrap();
        let cos = craft_pdf::cos::Document::open(saved.clone()).unwrap();
        let data = ::xfa::data_of(&cos).unwrap();
        for (page, value) in ["MASTER_A", "MASTER_B_CLICK", "MASTER_C"].iter().enumerate() {
            assert_eq!(data.text_at(&::xfa::som_to_path(&format!("master[{page}].stamp[0]"))), Some(*value), "cycle {cycle}: page {page}");
        }
        assert_eq!(data.text_at(&::xfa::som_to_path("master[0].shared[0]")), Some("GLOBAL_VALUE"));
        id = s.open("again.pdf", None, saved, None).unwrap();
        assert!(s.take_js_output(id).errors.is_empty());
        check(&s, id, &["MASTER_A", "MASTER_B_CLICK", "MASTER_C"]);
    }
    let printed = s.print_pdf(id, &print::Settings { pages: vec![0, 1, 2], ..Default::default() }).unwrap();
    let pid = s.open("printed.pdf", None, Arc::new(printed), None).unwrap();
    let texts = page_texts(&s, pid);
    assert_eq!(texts.len(), 3);
    for (page, value) in ["MASTER_A", "MASTER_B_CLICK", "MASTER_C"].iter().enumerate() {
        assert!(texts[page].contains(value) && texts[page].contains("GLOBAL_VALUE"), "page {page}: {:?}", texts[page]);
        for other in ["MASTER_A", "MASTER_B_CLICK", "MASTER_C"].iter().filter(|other| *other != value) {
            assert!(!texts[page].contains(other), "page {page} contains another page's value: {other}");
        }
    }
}

/// Hiding the first, middle, last or every page-master widget keeps every master
/// instance addressable, live and after save and reopen (wireless89, #5368).
#[test]
fn xfa_hidden_master_instances_remain_addressable_across_reopen_matrix() {
    let mut failures = Vec::new();
    for targets in [vec![0usize], vec![1], vec![2], vec![0, 1, 2]] {
        let hide =
            targets.iter().map(|page| format!("xfa.resolveNode('master[{page}].PrintButton1').presence = 'hidden';")).collect::<Vec<_>>().join(" ");
        let restore =
            targets.iter().map(|page| format!("xfa.resolveNode('master[{page}].PrintButton1').presence = 'visible';")).collect::<Vec<_>>().join(" ");
        let template = ::xfa::fixtures::repeated_print_button_template().replace(
            r#"xfa.host.print(1, "0", (xfa.host.numPages -1).toString(), 0, 0, 0, 0, 0);"#, &hide,
        ).replace("</subform></template>", &format!(r#"<field name="restore" w="100pt" h="25pt"><ui><button/></ui><event activity="click"><script contentType="application/x-javascript">{restore}</script></event></field></subform></template>"#));
        let (tpl, _) = ::xfa::parse(&template).unwrap();
        let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
        s.set_javascript(true);
        let id = s.open("hidden.pdf", None, Arc::new(::xfa::fixtures::shell(&template)), None).unwrap();
        assert_eq!(s.run_javascript(id, "", Some("PrintButton1")).unwrap().error, None);
        s.undo(id).unwrap();
        assert_eq!(
            ::xfa::fields_by_som(&s.get(id).unwrap().editor.as_ref().unwrap().cos).keys().filter(|name| name.contains("PrintButton1")).count(),
            3
        );
        s.redo(id).unwrap();
        let saved = s.save_bytes(id).unwrap();
        for (stage, current) in [("live", id), ("reopened", s.open("saved.pdf", None, saved, None).unwrap())] {
            let cos = &s.get(current).unwrap().editor.as_ref().unwrap().cos;
            assert_eq!(organize::page_count(cos).unwrap(), 3);
            let count = ::xfa::page_area_uses(cos, &tpl).get("master").copied();
            let error = s.run_javascript(current, "", Some("restore")).unwrap().error;
            let restored = targets.iter().all(|page| {
                ::xfa::fields_by_som(&s.get(current).unwrap().editor.as_ref().unwrap().cos).contains_key(&format!("master[{page}].PrintButton1[0]"))
            });
            eprintln!("targets={targets:?} stage={stage} count={count:?} error={error:?} restored={restored}");
            if count != Some(3) || error.is_some() || !restored {
                failures.push(format!("{targets:?}/{stage}: count={count:?}, error={error:?}, restored={restored}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A custom stamp's line template (#1741) fills in the author, date and time as the dynamic
/// stamps write them, and the "By" line itself is unchanged.
#[test]
fn stamp_lines_fill_in_the_name_date_and_time() {
    let s = Session::new().with_clock(|| 1_700_000_000);
    assert_eq!(s.stamp_line("Received {date} {time} by {name}", " Ada "), "Received Nov 14, 2023 10:13 pm by Ada");
    // Review on #2345 (gabglus): placeholders inside the author's name are kept as written.
    assert_eq!(s.stamp_line("By {name} — {date} {time}", "Ada {date} {time}"), "By Ada {date} {time} — Nov 14, 2023 10:13 pm");
    assert_eq!(s.stamp_line("{name}{name}", "{name}"), "{name}{name}");
    assert_eq!(s.stamp_by_line("Ada"), "By Ada at 10:13 pm, Nov 14, 2023");
    assert_eq!(s.stamp_by_line(""), "at 10:13 pm, Nov 14, 2023");
    assert_eq!(s.stamp_line(&"{date}".repeat(100), "Ada").chars().count(), MAX_STAMP_LINE);
}

#[test]
fn image_transform_engine_refuses_singular_matrices_without_mutation() {
    let img = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![100, 150, 200]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut s = Session::new();
    let bytes = s.create_from_images(&[("pixel.png".into(), png)]).unwrap();
    let id = s.open("image.pdf", None, bytes, None).unwrap();
    for matrix in [[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], [1.0, 1.0, 1.0, 1.0 + 1e-12, 0.0, 0.0], [1e308, 0.0, 0.0, 1e308, 0.0, 0.0]] {
        let before = s.get(id).unwrap().bytes.clone();
        assert!(s.apply(id, Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Transform(matrix) }).is_err());
        assert_eq!(s.get(id).unwrap().bytes, before);
    }
}

/// Exporting comments or form data (an XFA form's datasets whole, as XML or XDP) copies them out
/// of the document: one whose security settings withhold copying (Table 22, bit 5) refuses it,
/// as the text exports do, and the owner password lifts it.
#[test]
fn xfa_data_export_needs_copying_permission() {
    let data = "<form><page1><country>JP</country></page1></form>";
    let mut doc = craft_pdf::cos::Document::open(Arc::new(::xfa::fixtures::shell(&::xfa::fixtures::fields_template(data)))).unwrap();
    doc.set_encryption(&craft_pdf::cos::NewEncryption {
        algorithm: craft_pdf::cos::Algorithm::Aes256,
        user_password: "",
        owner_password: "owner",
        permissions: -1 ^ 0b1_0000,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let bytes = Arc::new(craft_pdf::cos::write_full(&doc, &Default::default()).unwrap());
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    let id = s.open("fields.pdf", None, bytes.clone(), None).unwrap();
    assert!(s.get(id).unwrap().info.xfa.is_some() && !s.get(id).unwrap().allows_copying());
    for format in [DataFormat::Xml, DataFormat::Xdp, DataFormat::Xfdf, DataFormat::Fdf] {
        assert_eq!(s.export_data(id, format, false, true).map(|_| ()), Err(EditError::NotPermitted("copying text and images")));
    }
    let oid = s.open("fields.pdf", None, bytes, Some("owner")).unwrap();
    let xml = String::from_utf8(s.export_data(oid, DataFormat::Xml, false, true).unwrap()).unwrap();
    assert!(xml.contains("<country>JP</country>"), "{xml}");
}

/// A reset in an opening script clears a multi-select list of a hidden subform (no widget)
/// whose picks the data holds as `value` elements: its empty default leaves no pick in the
/// saved data, and the rest of the data stays as it was.
#[test]
fn an_opening_reset_clears_structured_picks_of_a_field_without_a_widget() {
    let tpl = ::xfa::fixtures::scripted_template()
        .replace(
            r#"<field name="note" w="4in" h="0.3in">"#,
            r#"<field name="tags" w="2in" h="1in"><ui><choiceList open="multiSelect"/></ui><items><text>a</text><text>b</text><text>c</text></items></field><field name="note" w="4in" h="0.3in">"#,
        )
        .replace(
            "if (qty.rawValue === null) qty.rawValue = 2;",
            r#"if (qty.rawValue === null) qty.rawValue = 2; xfa.host.resetData("form.page1.details.tags");"#,
        )
        .replace(
            "</xdp:xdp>",
            r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><page1><qty>3</qty><details><tags><value>a</value><value>c</value></tags><note>kept</note></details></page1></form></xfa:data></xfa:datasets>
</xdp:xdp>"#,
        );
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("tags.pdf", None, Arc::new(::xfa::fixtures::shell(&tpl)), None).unwrap();
    let out = s.take_js_output(id);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let data = ::xfa::data_of(&cos).unwrap();
    assert_eq!(data.value_at(&::xfa::som_to_path("form[0].page1[0].details[0].tags[0]")).unwrap_or_default(), "", "picks reset in the data");
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page1[0].details[0].note[0]")), Some("kept"));
    assert_eq!(data.text_at(&::xfa::som_to_path("form[0].page1[0].qty[0]")), Some("3"));
}

/// A later opening script resets a section shown by an earlier one, including its datasets
/// value: the shown field and the saved form hold the template default, not the pre-reset
/// value, through three save/reopen cycles. Test by wireless89 (review of #4791, 2026-10-27).
#[test]
fn xfa_opening_reset_reaches_a_section_shown_by_an_earlier_script() {
    let tpl = r#"<?xml version="1.0" encoding="UTF-8"?>
<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><occur max="-1"/><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <field name="show" w="1in" h="0.3in"><ui><textEdit/></ui>
  <event activity="initialize"><script contentType="application/x-javascript">extra.presence = "visible";</script></event>
 </field>
 <field name="reset" w="1in" h="0.3in"><ui><textEdit/></ui>
  <event activity="initialize"><script contentType="application/x-javascript">xfa.host.resetData("form.extra");</script></event>
 </field>
 <subform name="extra" layout="tb" presence="hidden">
  <field name="note" w="3in" h="0.3in"><ui><textEdit/></ui><value><text>default</text></value></field>
 </subform>
 <field name="keep" w="1in" h="0.3in"><ui><textEdit/></ui></field>
</subform>
</template>
<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><extra><note>previous input</note></extra><keep>unrelated input</keep></form></xfa:data></xfa:datasets>
</xdp:xdp>"#;
    let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
    s.set_javascript(true);
    let mut bytes = Arc::new(::xfa::fixtures::shell(tpl));
    for opening in 0..3 {
        let id = s.open("reset.pdf", None, bytes, None).unwrap();
        let out = s.take_js_output(id);
        assert!(out.errors.is_empty(), "opening {opening}: {out:?}");
        let doc = s.get(id).unwrap();
        let note = doc.form.iter().find(|f| f.name == "note").expect("shown section has a widget");
        let shown = note.value.clone();
        assert_eq!(doc.form.iter().find(|f| f.name == "keep").unwrap().value, ["unrelated input"]);
        assert_eq!(doc.info.pages.len(), 1);
        bytes = s.save_bytes(id).unwrap();
        let cos = craft_pdf::cos::Document::open(bytes.clone()).unwrap();
        let data = ::xfa::data_of(&cos).unwrap();
        let saved = data.text_at(&::xfa::som_to_path("form[0].extra[0].note[0]"));
        assert_eq!((shown, saved), (vec!["default".to_string()], Some("default")), "opening {opening}: displayed and saved values reset");
    }
}

/// A reset of a choice list in a section an earlier opening script showed (so it has no widget
/// yet when the reset runs) puts the template default back in the shown widget, the open
/// document's datasets and the saved datasets alike, through three openings: a multi-select
/// with structured `<value>` picks and an empty or set default, and a single choice whose
/// default is a display label saved as its export value. Test by wireless89 (review of #4791,
/// 2026-10-30).
#[test]
fn xfa_deferred_choice_resets_preserve_the_reset_value_through_reopen() {
    let cases = [
        ("multi_empty", r#"<choiceList open="multiSelect"/>"#, "", "<value>A</value><value>B</value>", ""),
        ("multi_default", r#"<choiceList open="multiSelect"/>"#, "A", "<value>B</value>", "A"),
        ("choice_export", "<choiceList/>", "Alpha", "B", "A"),
    ];
    let mut failures = Vec::new();
    for (case, ui, default, initial, expected) in cases {
        let xml = format!(
            r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form" layout="tb">
<pageSet><pageArea name="front"><contentArea w="540pt" h="700pt"/><medium short="612pt" long="792pt"/></pageArea></pageSet>
<field name="show" w="30pt" h="20pt"><ui><textEdit/></ui><event activity="initialize"><script contentType="application/x-javascript">extra.presence = "visible";</script></event></field>
<field name="reset" w="30pt" h="20pt"><ui><textEdit/></ui><event activity="initialize"><script contentType="application/x-javascript">xfa.host.resetData("form.extra");</script></event></field>
<subform name="extra" presence="hidden" layout="tb"><field name="choice" w="120pt" h="40pt"><ui>{ui}</ui>
<items><text>Alpha</text><text>Beta</text></items><items save="1" presence="hidden"><text>A</text><text>B</text></items><value><text>{default}</text></value></field></subform>
<field name="keep" w="100pt" h="20pt"><ui><textEdit/></ui></field>
</subform></template><xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><extra><choice>{initial}</choice></extra><keep>KEEP</keep></form></xfa:data></xfa:datasets></xdp:xdp>"#
        );
        let mut s = Session::new().with_clock(|| 1_700_000_000).with_xfa_time_scale(100);
        s.set_javascript(true);
        let mut bytes = Arc::new(::xfa::fixtures::shell(&xml));
        for cycle in 0..3 {
            let id = s.open("choices.pdf", None, bytes, None).unwrap();
            assert!(s.take_js_output(id).errors.is_empty(), "{case}, cycle {cycle}: reset script must execute");
            let doc = s.get(id).unwrap();
            let shown = doc.form.iter().find(|f| f.name == "choice").expect("shown choice has a widget").value.clone();
            assert_eq!(doc.form.iter().find(|f| f.name == "keep").unwrap().value, ["KEEP"]);
            let opened_data = ::xfa::data_of(&doc.editor.as_ref().unwrap().cos).unwrap();
            let path = ::xfa::som_to_path("form[0].extra[0].choice[0]");
            let opened = opened_data.value_at(&path).unwrap_or_default();
            bytes = s.save_bytes(id).unwrap();
            let cos = craft_pdf::cos::Document::open(bytes.clone()).unwrap();
            let data = ::xfa::data_of(&cos).unwrap();
            let stored = data.value_at(&path).unwrap_or_default();
            assert_eq!(data.text_at(&::xfa::som_to_path("form[0].keep[0]")), Some("KEEP"));
            let expected_shown: Vec<String> = if expected.is_empty() { Vec::new() } else { vec![expected.into()] };
            if shown != expected_shown || opened != expected || stored != expected {
                failures.push(format!("{case}, cycle {cycle}: shown={shown:?}, opened={opened:?}, stored={stored:?}, expected={expected:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// An intervening edit gets a fresh realm before calculation, even after the worker has completed.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pending_button_globals_cannot_leak_into_intervening_edits() {
    use crate::js::InteractiveEvent;
    for valid in [true, false] {
        let mut s = Session::new();
        s.set_javascript(true);
        let id = s.open("pending.pdf", None, Arc::new(scripted_form()), None).unwrap();
        let value = |s: &Session, name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
        s.apply(id, Edit::SetDocumentScript { name: "lib".into(), script: Some("var retained='clean';".into()) }).unwrap();
        s.apply(id, Edit::SetFieldScript { name: "total".into(), event: "calculate".into(), script: Some("event.value=retained;".into()) }).unwrap();
        let pending = s.start_javascript(id, "retained='stale';getField('price').value=99;", Some("go")).unwrap();
        let InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(2)).unwrap() else { panic!("completion") };
        let edited = s.apply(id, Edit::SetFieldValue { name: if valid { "qty" } else { "missing" }.into(), value: FieldValue::Text("3".into()) });
        assert_eq!(edited.is_ok(), valid);
        assert_eq!(value(&s, "total"), ["clean"]);
        assert_eq!(s.run_javascript(id, "retained='fresh'", None).unwrap().error, None);
        assert!(s.finish_javascript(pending, out).is_err());
        assert_eq!(s.run_javascript(id, "retained", None).unwrap().result.as_deref(), Some("fresh"));
        assert_ne!(value(&s, "price"), ["99"]);
    }
}

#[test]
fn an_unavailable_validation_runtime_rejects_the_field_edit() {
    let mut s = Session::new();
    s.set_javascript(true);
    let script = " ".repeat((1 << 20) + 1);
    let id = s.open("oversized-script-library.pdf", None, Arc::new(scripted_form_with(&script)), None).unwrap();
    let result = s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("101".into()) });
    assert!(matches!(result, Err(EditError::Invalid(reason)) if reason.contains("document scripts exceed")));
    assert!(s.get(id).unwrap().can_undo().is_none());
}

#[test]
fn opening_reset_recalculates_custom_dependents() {
    let (mut s, id) = reset_order_session("resetForm(['price']);");
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("2".into()) }).unwrap();
    let bytes = s.save_bytes(id).unwrap();
    let mut s = Session::new();
    s.set_javascript(true);
    let id = s.open("opening-calculation.pdf", None, bytes, None).unwrap();
    let doc = s.get(id).unwrap();
    assert_eq!(doc.form.iter().find(|f| f.name == "total").unwrap().value, ["14"]);
}

#[test]
fn batch_reset_recalculates_before_later_validation() {
    let (mut s, id) = reset_order_session("");
    for (name, event, script) in [
        ("total", "calculate", "event.value = Number(getField('price').value);"),
        ("qty", "validate", "event.rc = Number(getField('total').value) === 7;"),
    ] {
        s.apply(id, Edit::SetFieldScript { name: name.into(), event: event.into(), script: Some(script.into()) }).unwrap();
    }
    s.set_javascript(true);
    s.run_javascript(id, "calculateNow();", None).unwrap();
    let value = |s: &Session, name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
    assert_eq!(value(&s, "total"), ["99"]);
    s.apply(
        id,
        Edit::Batch {
            label: "Reset and edit".into(),
            edits: vec![
                Edit::ResetForm { names: Some(vec!["price".into()]) },
                Edit::SetFieldValue { name: "qty".into(), value: ::forms::FieldValue::Text("10".into()) },
            ],
        },
    )
    .unwrap();
    assert_eq!(value(&s, "qty"), ["10"]);
    assert_eq!(value(&s, "total"), ["7"]);
}

/// VM limits reject earlier writes in the same script and clear its uncommitted globals.
#[test]
fn vm_limit_refuses_partial_script_writes() {
    let (mut s, id) = reset_order_session("");
    s.set_javascript(true);
    let before = s.save_bytes(id).unwrap();
    let script = "var rejected = 42; getField('price').value = 1; function recurse(){ return recurse(); } recurse();";
    let out = s.run_javascript(id, script, None).unwrap();
    assert!(out.execution_refused, "{out:?}");
    assert!(out.changed.is_empty() && out.requests.is_empty());
    assert_eq!(s.save_bytes(id).unwrap(), before);
    assert_eq!(s.run_javascript(id, "typeof rejected;", None).unwrap().result.as_deref(), Some("undefined"));
}

/// Replacing a document realm while a prompt is outstanding cannot spawn a second worker.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn invalidated_prompt_retains_the_documents_worker_until_completion() {
    use crate::js::InteractiveEvent;
    let (mut s, id) = reset_order_session("");
    s.set_javascript(true);
    let pending = s.start_javascript(id, "var discarded = app.response('wait');", None).unwrap();
    let InteractiveEvent::Prompt(_, reply) = pending.receiver.recv_timeout(std::time::Duration::from_secs(2)).unwrap() else {
        panic!("expected prompt")
    };
    let same_file = s.get(id).unwrap().bytes.clone();
    assert!(matches!(s.reload(id, same_file), Err(OpenError::Invalid(reason)) if reason.contains("a script is still running")));
    for _ in 0..3 {
        s.invalidate_javascript(id);
        assert!(matches!(s.start_javascript(id, "1;", None), Err(EditError::Invalid(reason)) if reason.contains("another script is active")));
    }
    reply.send(Some("discarded".into())).unwrap();
    let InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(2)).unwrap() else {
        panic!("expected completion")
    };
    assert!(s.finish_javascript(pending, out).is_err());
    assert_eq!(s.run_javascript(id, "typeof discarded;", None).unwrap().result.as_deref(), Some("undefined"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn timeout_after_undo_releases_the_stale_script_runtime() {
    let (mut s, id) = reset_order_session("");
    s.set_javascript(true);
    let pending = s.start_javascript(id, "1+1", None).unwrap();
    assert!(matches!(pending.receiver.recv_timeout(std::time::Duration::from_secs(2)).unwrap(), crate::js::InteractiveEvent::Complete(_)));
    s.undo(id).unwrap();
    s.timeout_javascript(pending);
    assert_eq!(s.run_javascript(id, "2+2", None).unwrap().result.as_deref(), Some("4"));
}

/// Reinitialization resets before the first event reads, while later writes survive save and Undo/Redo.
#[test]
fn doc_open_reset_and_first_event_persist_in_script_order() {
    for reset in ["resetForm();", "resetForm(['price']);"] {
        for (target, restore) in [(None, false), (None, true), (Some("go"), false), (Some("go"), true)] {
            let (mut s, id) = reset_order_session(reset);
            let value = |s: &Session, id, name: &str| s.get(id).unwrap().form.iter().find(|f| f.name == name).unwrap().value.clone();
            let before = [value(&s, id, "price"), value(&s, id, "qty")];
            s.set_javascript(true);
            let script =
                format!("getField('qty').value=held.value;{}openedValue+'/'+getField('qty').value", if restore { "held.value='99';" } else { "" });
            let out = s.run_javascript(id, &script, target).unwrap();
            let expected = if restore { "99" } else { "7" };
            assert_eq!(out.error, None);
            assert_eq!(out.result.as_deref(), Some("7/7"));
            assert_eq!(value(&s, id, "price"), [expected]);
            assert_eq!(value(&s, id, "qty"), ["7"]);
            s.undo(id).unwrap();
            assert_eq!([value(&s, id, "price"), value(&s, id, "qty")], before);
            s.redo(id).unwrap();
            assert_eq!(value(&s, id, "price"), [expected]);
            assert_eq!(value(&s, id, "qty"), ["7"]);
            let saved = s.save_bytes(id).unwrap();
            s.set_javascript(false);
            let reopened = s.open("saved-reset.pdf", None, saved, None).unwrap();
            assert_eq!(value(&s, reopened, "price"), [expected]);
            assert_eq!(value(&s, reopened, "qty"), ["7"]);
        }
    }
}

/// An unread default is preserved by both reset paths; explicit script assignments still win.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn javascript_reset_preserves_unknown_default_like_native_reset() {
    for inherited in [false, true] {
        for native in [false, true] {
            for reset in ["resetForm(['price']);", "resetForm();"] {
                for (before, after, expected) in
                    [("", "", "99"), ("getField('price').value=42;", "", "42"), ("", "getField('price').value=43;", "43")]
                {
                    let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
                    let price = ::forms::fields(&cos).into_iter().find(|f| f.name == "price").unwrap();
                    let mut dict = craft_pdf::cos::Dict::new();
                    dict.set(b"Filter".to_vec(), craft_pdf::cos::Object::name("UnknownReviewFilter"));
                    let dv = cos.add(craft_pdf::cos::Object::Stream(craft_pdf::cos::Stream::from_raw(dict, vec![1])));
                    let parent = if inherited {
                        let mut parent = craft_pdf::cos::Dict::new();
                        parent.set(b"DV".to_vec(), craft_pdf::cos::Object::Ref(dv));
                        parent.set(b"Kids".to_vec(), craft_pdf::cos::Object::Array(vec![craft_pdf::cos::Object::Ref(price.obj)]));
                        Some(cos.add(craft_pdf::cos::Object::Dict(parent)))
                    } else {
                        None
                    };
                    cos.update_dict(price.obj, |d| {
                        d.set(b"V".to_vec(), craft_pdf::cos::PdfString::text("99"));
                        if let Some(parent) = parent {
                            d.set(b"Parent".to_vec(), craft_pdf::cos::Object::Ref(parent));
                        } else {
                            d.set(b"DV".to_vec(), craft_pdf::cos::Object::Ref(dv));
                        }
                    })
                    .unwrap();
                    if let Some(parent) = parent {
                        let root = cos.root().unwrap();
                        cos.update_dict(root, |catalog| {
                            let mut form = catalog.get(b"AcroForm").unwrap().as_dict().unwrap().clone();
                            let mut refs = form.get(b"Fields").unwrap().as_array().unwrap().clone();
                            for reference in &mut refs {
                                if reference.as_ref() == Some(price.obj) {
                                    *reference = craft_pdf::cos::Object::Ref(parent);
                                }
                            }
                            form.set(b"Fields".to_vec(), craft_pdf::cos::Object::Array(refs));
                            catalog.set(b"AcroForm".to_vec(), craft_pdf::cos::Object::Dict(form));
                        })
                        .unwrap();
                    }
                    let mut direct = cos.clone();
                    ::forms::reset(&mut direct, Some(&["price".into()])).unwrap();
                    assert_eq!(::forms::fields(&direct).into_iter().find(|f| f.name == "price").unwrap().value, ["99"]);
                    let mut s = Session::new().with_clock(|| 1_700_000_000);
                    s.set_javascript(false);
                    let id =
                        s.open("unknown-default.pdf", None, Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap()), None).unwrap();
                    s.set_javascript(true);
                    let script = format!("{before}{reset}{after}String(getField('price').value);");
                    let out = if native {
                        let pending = s.start_javascript(id, &script, Some("go")).unwrap();
                        let crate::js::InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap()
                        else {
                            panic!("completion")
                        };
                        s.finish_javascript(pending, out).unwrap()
                    } else {
                        s.run_javascript(id, &script, None).unwrap()
                    };
                    assert_eq!(out.error, None);
                    assert_eq!(out.result.as_deref(), Some(expected));
                    let value = |s: &Session, id| s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().value.clone();
                    assert_eq!(value(&s, id), [expected]);
                    assert_eq!(s.get(id).unwrap().can_undo(), Some("Run JavaScript"));
                    s.undo(id).unwrap();
                    assert_eq!(value(&s, id), ["99"]);
                    s.redo(id).unwrap();
                    assert_eq!(value(&s, id), [expected]);
                    let saved = s.save_bytes(id).unwrap();
                    s.set_javascript(false);
                    let reopened = s.open("saved-unknown.pdf", None, saved, None).unwrap();
                    assert_eq!(value(&s, reopened), [expected]);
                }
            }
        }
    }
}

/// Exhausting the shared default decode budget must also reach the JavaScript snapshot as unknown.
#[test]
fn javascript_snapshot_preserves_default_decode_budget_exhaustion() {
    let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
    let stream = cos.add(craft_pdf::cos::Object::Stream(craft_pdf::cos::Stream::from_raw(craft_pdf::cos::Dict::new(), vec![b'd'; 1 << 20])));
    let mut refs = Vec::new();
    for i in 0..70 {
        let mut field = craft_pdf::cos::Dict::new();
        field.set(b"FT".to_vec(), craft_pdf::cos::Object::name("Tx"));
        field.set(b"T".to_vec(), craft_pdf::cos::PdfString::text(&format!("budget{i}")));
        field.set(b"V".to_vec(), craft_pdf::cos::PdfString::text("typed"));
        field.set(b"DV".to_vec(), craft_pdf::cos::Object::Ref(stream));
        refs.push(craft_pdf::cos::Object::Ref(cos.add(craft_pdf::cos::Object::Dict(field))));
    }
    let root = cos.root().unwrap();
    cos.update_dict(root, |catalog| {
        let mut form = craft_pdf::cos::Dict::new();
        form.set(b"Fields".to_vec(), craft_pdf::cos::Object::Array(refs));
        catalog.set(b"AcroForm".to_vec(), craft_pdf::cos::Object::Dict(form));
    })
    .unwrap();
    let fields = ::forms::fields(&cos);
    assert_eq!(fields.first().unwrap().default.first().unwrap().len(), 1 << 20);
    let last = fields.iter().find(|f| f.name == "budget69").unwrap();
    assert!(last.default.is_empty());
    let snapshot = crate::js::field_state(&cos, last, &::js::DocInfo::default());
    assert!(!snapshot.default_known);
    let out = ::js::run(
        "resetForm();String(getField('budget69').value);",
        &::js::Event::doc("Console"),
        &Default::default(),
        &[snapshot],
        &[],
        Default::default(),
    );
    assert_eq!(out.error, None);
    assert_eq!(out.result.as_deref(), Some("typed"));
    assert!(out.changed.is_empty());
}

/// Immediate dependent reads can explicitly request calculation without changing reset callback ordering.
#[test]
fn calculate_now_after_reset_reads_and_persists_recalculated_dependents() {
    use form_scripts::{CalcOp, Calculate};
    let (mut s, id) = reset_order_session("");
    s.apply(id, Edit::SetFieldValue { name: "qty".into(), value: FieldValue::Text("2".into()) }).unwrap();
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
    s.set_javascript(true);
    let out = s.run_javascript(id, "resetForm(['price']);calculateNow();String(getField('total').value);", None).unwrap();
    assert_eq!(out.error, None);
    assert_eq!(out.result.as_deref(), Some("14"));
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value, ["14"]);
}

/// Duplicate names retain distinct Calculate scripts, targets and persisted values.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn calculate_now_preserves_duplicate_field_object_identity() {
    for (native, reverse) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
        let fields = ::forms::fields(&cos);
        let a = fields.iter().find(|f| f.name == "price").unwrap().obj;
        let b = fields.iter().find(|f| f.name == "qty").unwrap().obj;
        for (obj, tag, color) in [(a, "A", "color.red"), (b, "B", "color.blue")] {
            cos.update_dict(obj, |d| {
                d.set(b"T".to_vec(), craft_pdf::cos::PdfString::text("duplicate"));
                d.set(b"V".to_vec(), craft_pdf::cos::PdfString::text(tag));
                let mut action = craft_pdf::cos::Dict::new();
                action.set(b"S".to_vec(), craft_pdf::cos::Object::name("JavaScript"));
                action.set(
                    b"JS".to_vec(),
                    craft_pdf::cos::PdfString::text(&format!(
                        "trace+='{tag}'+event.target.value;event.target.userName='{tag}';event.target.fillColor={color};event.target.value='{tag}-temporary';event.value='{tag}-done';"
                    )),
                );
                let mut aa = craft_pdf::cos::Dict::new();
                aa.set(b"C".to_vec(), craft_pdf::cos::Object::Dict(action));
                d.set(b"AA".to_vec(), craft_pdf::cos::Object::Dict(aa));
            })
            .unwrap();
        }
        let root = cos.root().unwrap();
        cos.update_dict(root, |d| {
            let mut af = d.get(b"AcroForm").unwrap().as_dict().unwrap().clone();
            af.set(b"CO".to_vec(), craft_pdf::cos::Object::Array(if reverse { vec![b.into(), a.into()] } else { vec![a.into(), b.into()] }));
            d.set(b"AcroForm".to_vec(), craft_pdf::cos::Object::Dict(af));
        })
        .unwrap();
        // Disable the unrelated original total calculation.
        let total = fields.iter().find(|f| f.name == "total").unwrap().obj;
        cos.update_dict(total, |d| {
            d.remove(b"AA");
        })
        .unwrap();
        let mut s = Session::new();
        s.set_javascript(false);
        let id = s.open("duplicate-calculations.pdf", None, Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap()), None).unwrap();
        s.set_javascript(true);
        let script = "var trace='';calculateNow();trace;";
        let out = if native {
            let p = s.start_javascript(id, script, Some("go")).unwrap();
            let crate::js::InteractiveEvent::Complete(out) = p.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else {
                panic!("completion")
            };
            s.finish_javascript(p, out).unwrap()
        } else {
            s.run_javascript(id, script, None).unwrap()
        };
        assert_eq!(out.error, None);
        let duplicate_fields: Vec<_> = s.get(id).unwrap().form.iter().filter(|f| f.name == "duplicate").collect();
        assert_eq!(duplicate_fields.iter().map(|f| f.tooltip.as_deref()).collect::<Vec<_>>(), [Some("A"), Some("B")]);
        let cos = &s.get(id).unwrap().editor.as_ref().unwrap().cos;
        assert_eq!(::forms::look(cos, duplicate_fields[0]).fill, Some([1.0, 0.0, 0.0]));
        assert_eq!(::forms::look(cos, duplicate_fields[1]).fill, Some([0.0, 0.0, 1.0]));

        assert_eq!(out.result.as_deref(), Some(if reverse { "BBAA" } else { "AABB" }));
        let values = |s: &Session| s.get(id).unwrap().form.iter().filter(|f| f.name == "duplicate").map(|f| f.value.clone()).collect::<Vec<_>>();
        assert_eq!(values(&s), vec![vec!["A-done"], vec!["B-done"]]);
        s.undo(id).unwrap();
        assert_eq!(values(&s), vec![vec!["A"], vec!["B"]]);
        s.redo(id).unwrap();
        assert_eq!(values(&s), vec![vec!["A-done"], vec!["B-done"]]);
        let bytes = s.save_bytes(id).unwrap();
        s.set_javascript(false);
        let reopened = s.open("saved-duplicates.pdf", None, bytes, None).unwrap();
        assert_eq!(
            s.get(reopened).unwrap().form.iter().filter(|f| f.name == "duplicate").map(|f| f.value.clone()).collect::<Vec<_>>(),
            vec![vec!["A-done"], vec!["B-done"]]
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn script_colors_do_not_mutate_another_fields_shared_mk() {
    for native in [false, true] {
        for (script, fill, border) in [
            ("getField('price').fillColor=color.red;", Some([1., 0., 0.]), Some([0., 0., 0.])),
            ("getField('price').strokeColor=color.blue;", Some([1., 1., 1.]), Some([0., 0., 1.])),
            ("getField('price').fillColor=color.red;getField('price').strokeColor=color.blue;", Some([1., 0., 0.]), Some([0., 0., 1.])),
            ("getField('price').fillColor=color.transparent;", None, Some([0., 0., 0.])),
        ] {
            let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
            let all = ::forms::fields(&cos);
            let price = all.iter().find(|f| f.name == "price").unwrap().obj;
            let qty = all.iter().find(|f| f.name == "qty").unwrap().obj;
            let total = all.iter().find(|f| f.name == "total").unwrap().obj;
            let mut mk = craft_pdf::cos::Dict::new();
            mk.set(b"BG".to_vec(), craft_pdf::cos::Object::Array(vec![1.into(), 1.into(), 1.into()]));
            mk.set(b"BC".to_vec(), craft_pdf::cos::Object::Array(vec![0.into(), 0.into(), 0.into()]));
            mk.set(b"CA".to_vec(), craft_pdf::cos::PdfString::text("keep"));
            let shared = cos.add(craft_pdf::cos::Object::Dict(mk));
            let alias = cos.add(craft_pdf::cos::Object::Ref(shared));
            for (object, reference) in [(qty, shared), (total, alias)] {
                cos.update_dict(object, |d| d.set(b"MK".to_vec(), reference)).unwrap();
            }
            let mut widgets = Vec::new();
            for x in [20, 90] {
                let mut w = craft_pdf::cos::Dict::new();
                w.set(b"Subtype".to_vec(), craft_pdf::cos::Object::name("Widget"));
                w.set(b"Parent".to_vec(), price);
                w.set(b"P".to_vec(), craft_pdf::cos::ObjRef::new(3, 0));
                w.set(b"Rect".to_vec(), craft_pdf::cos::Object::Array(vec![x.into(), 250.into(), (x + 50).into(), 270.into()]));
                w.set(b"MK".to_vec(), shared);
                widgets.push(cos.add(craft_pdf::cos::Object::Dict(w)));
            }
            cos.update_dict(price, |d| {
                d.remove(b"Rect");
                d.set(b"Kids".to_vec(), craft_pdf::cos::Object::Array(widgets.iter().map(|r| (*r).into()).collect()));
            })
            .unwrap();
            cos.update_dict(craft_pdf::cos::ObjRef::new(3, 0), |d| {
                let mut a = d.get(b"Annots").unwrap().as_array().unwrap().clone();
                a.retain(|o| o.as_ref() != Some(price));
                a.extend(widgets.iter().map(|r| (*r).into()));
                d.set(b"Annots".to_vec(), craft_pdf::cos::Object::Array(a));
            })
            .unwrap();
            let mut alias_probe = cos.clone();
            ::forms::apply_script_changes(
                &mut alias_probe,
                &[::forms::FieldChange {
                    name: "price".into(),
                    fill_color: Some(vec!["RGB".into(), "1".into(), "0".into(), "0".into()]),
                    ..Default::default()
                }],
                &mut ::forms::NoScripts,
            )
            .unwrap();
            for name in ["qty", "total"] {
                let field = ::forms::fields(&alias_probe).into_iter().find(|f| f.name == name).unwrap();
                assert_eq!(::forms::look(&alias_probe, &field).fill, Some([1., 1., 1.]));
            }
            let mut s = Session::new();
            s.set_javascript(false);
            let id = s.open("shared-colors.pdf", None, Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap()), None).unwrap();
            s.set_javascript(true);
            let original_id = id;
            let owned_reference = {
                let doc = s.get(id).unwrap();
                let widget = doc.form.iter().find(|f| f.name == "price").unwrap().widgets.first().unwrap().obj;
                doc.editor.as_ref().unwrap().cos.get(widget).as_dict().unwrap().reference(b"MK").unwrap()
            };
            let out = if native {
                let p = s.start_javascript(id, script, Some("go")).unwrap();
                let crate::js::InteractiveEvent::Complete(out) = p.receiver.recv_timeout(std::time::Duration::from_secs(3)).unwrap() else {
                    panic!("completion")
                };
                s.finish_javascript(p, out).unwrap()
            } else {
                s.run_javascript(id, script, None).unwrap()
            };
            assert_eq!(out.error, None);
            let verify = |s: &Session, id, expected_fill, expected_border| {
                let doc = s.get(id).unwrap();
                let cos = &doc.editor.as_ref().unwrap().cos;
                let f = doc.form.iter().find(|f| f.name == "price").unwrap();
                assert_eq!(f.widgets.len(), 2);
                let look = ::forms::look(cos, f);
                assert_eq!(look.fill, expected_fill);
                assert_eq!(look.border, expected_border);
                let actual_reference = cos.get(f.widgets.first().unwrap().obj).as_dict().unwrap().reference(b"MK").unwrap();
                if id == original_id {
                    assert_eq!(actual_reference, owned_reference);
                }
                for w in &f.widgets {
                    assert_eq!(cos.get(w.obj).as_dict().unwrap().reference(b"MK"), Some(actual_reference));
                }
                for name in ["qty", "total"] {
                    let f = doc.form.iter().find(|f| f.name == name).unwrap();
                    let look = ::forms::look(cos, f);
                    assert_eq!(look.fill, Some([1., 1., 1.]));
                    assert_eq!(look.border, Some([0., 0., 0.]));
                    let mk = cos.get(f.widgets.first().unwrap().obj).as_dict().unwrap().get(b"MK").cloned().unwrap();
                    assert_eq!(cos.resolve(&mk).as_dict().unwrap().get(b"CA").unwrap().as_string().unwrap().to_text(), "keep");
                }
            };
            verify(&s, id, fill, border);
            s.undo(id).unwrap();
            verify(&s, id, Some([1., 1., 1.]), Some([0., 0., 0.]));
            s.redo(id).unwrap();
            verify(&s, id, fill, border);
            let bytes = s.save_bytes(id).unwrap();
            s.set_javascript(false);
            let reopened = s.open("saved-colors.pdf", None, bytes, None).unwrap();
            verify(&s, reopened, fill, border);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn exact_button_target_ids_are_validated_before_script_execution() {
    for native in [false, true] {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        s.set_javascript(true);
        let id = s.open("buttons.pdf", None, Arc::new(scripted_form()), None).unwrap();
        let fields = s.get(id).unwrap().form.clone();
        let go = fields.iter().find(|f| f.name == "go").unwrap();
        let identity = crate::js::field_object_id(go.obj);
        let price = crate::js::field_object_id(fields.iter().find(|f| f.name == "price").unwrap().obj);
        let before = s.save_bytes(id).unwrap();
        for (name, key) in [(Some("go"), price), (None, identity), (Some("missing"), identity), (Some("go"), u64::MAX)] {
            if native {
                assert!(s.start_javascript_target(id, "var shouldNotRun=1;", name, Some(key)).is_err());
            } else {
                assert!(s.run_javascript_target(id, "var shouldNotRun=1;", name, Some(key)).is_err());
            }
        }
        assert_eq!(s.save_bytes(id).unwrap(), before);
        assert_eq!(s.run_javascript(id, "typeof shouldNotRun", None).unwrap().result.as_deref(), Some("undefined"));
        let out = s
            .run_javascript_answers_target(
                id,
                "event.target.buttonSetCaption(app.response({cQuestion:'Caption'}));event.target.name;",
                Some("go"),
                Some(identity),
                &[Some("answered".into())],
            )
            .unwrap();
        assert_eq!(out.error, None);
        assert_eq!(out.result.as_deref(), Some("go"));
        assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "go").unwrap().widgets.first().unwrap().caption.as_deref(), Some("answered"));
    }
}

/// Rejected host writeback must invalidate globals for both synchronous and native completion.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn refused_script_writeback_retires_the_runtime() {
    for native in [false, true] {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        s.set_javascript(true);
        let id = s.open("bounded.pdf", None, Arc::new(synthetic_acroform(1200, 500)), None).unwrap();
        let before = s.save_bytes(id).unwrap();
        let script = "var refusedGlobal=42;for(var i=0;i<32;i++)resetForm();";
        if native {
            let pending = s.start_javascript(id, script, None).unwrap();
            let crate::js::InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap() else {
                panic!("completion")
            };
            assert!(s.finish_javascript(pending, out).is_err());
        } else {
            assert!(s.run_javascript(id, script, None).is_err());
        }
        assert_eq!(s.save_bytes(id).unwrap(), before);
        assert_eq!(s.run_javascript(id, "typeof refusedGlobal", None).unwrap().result.as_deref(), Some("undefined"));
    }
}

/// History retires removed fields without discarding document globals or aliasing reused numbers.
#[test]
fn undo_removed_field_references_cannot_write_replacement_fields() {
    let (mut s, id) = session_with(1);
    s.set_javascript(true);
    let add =
        |name: &str| Edit::AddField { page: 0, rect: [20.0, 20.0, 120.0, 40.0], kind: NewField::Text { multiline: false }, name: Some(name.into()) };
    s.apply(id, add("old")).unwrap();
    let original = s.get(id).unwrap().form.iter().find(|f| f.name == "old").unwrap().obj;
    s.run_javascript(id, "var kept=99;var held=getField('old');held.custom=42;", None).unwrap();
    s.undo(id).unwrap();
    s.apply(id, add("replacement")).unwrap();
    let replacement = s.get(id).unwrap().form.iter().find(|f| f.name == "replacement").unwrap().obj;
    assert_eq!(original, replacement, "exercise the reused PDF number");
    assert_eq!(
        s.run_javascript(id, "kept===99 && getField('replacement')!==held && getField('replacement').custom===undefined;", None)
            .unwrap()
            .result
            .as_deref(),
        Some("true")
    );
    let out = s.run_javascript(id, "held.value='wrong';", None).unwrap();
    assert!(out.error.is_some());
    assert!(s.get(id).unwrap().form.iter().find(|f| f.name == "replacement").unwrap().value.is_empty());
    s.undo(id).unwrap();
    s.redo(id).unwrap();
    assert_eq!(s.run_javascript(id, "kept", None).unwrap().result.as_deref(), Some("99"));
}

/// An exact image target changes only the selected duplicate-name field, with history and persistence.
#[test]
fn exact_image_import_targets_only_the_selected_duplicate_button() {
    let (mut s, id) = session_with(1);
    for (name, x) in [("first", 20.0), ("second", 160.0)] {
        s.apply(id, Edit::AddField { page: 0, rect: [x, 20.0, x + 100.0, 80.0], kind: NewField::Image, name: Some(name.into()) }).unwrap();
    }
    let mut cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    for field in ::forms::fields(&cos) {
        cos.update_dict(field.obj, |d| d.set(b"T".to_vec(), craft_pdf::cos::PdfString::text("same"))).unwrap();
    }
    let bytes = craft_pdf::cos::write_full(&cos, &Default::default()).unwrap();
    let id = s.open("duplicate-image.pdf", None, Arc::new(bytes), None).unwrap();
    let target = s.get(id).unwrap().form[1].obj;
    let edit = Edit::SetFieldImageTarget { name: "same".into(), object: target, image: Arc::new(::xfa::fixtures::TINY_GIF.to_vec()) };
    let has_icons = |s: &Session, id| {
        let doc = s.get(id).unwrap();
        let cos = &doc.editor.as_ref().unwrap().cos;
        doc.form
            .iter()
            .map(|f| {
                cos.get(f.widgets[0].obj)
                    .as_dict()
                    .and_then(|d| d.get(b"MK").map(|m| cos.resolve(m)))
                    .is_some_and(|m| m.as_dict().is_some_and(|d| d.contains(b"I")))
            })
            .collect::<Vec<_>>()
    };
    s.apply(id, edit).unwrap();
    assert_eq!(has_icons(&s, id), [false, true]);
    s.undo(id).unwrap();
    assert_eq!(has_icons(&s, id), [false, false]);
    s.redo(id).unwrap();
    assert_eq!(has_icons(&s, id), [false, true]);
    let bytes = s.save_bytes(id).unwrap();
    let reopened = s.open("again.pdf", None, bytes, None).unwrap();
    s.apply(reopened, Edit::SetInfo { key: "Title".into(), value: "check".into() }).unwrap();
    assert_eq!(has_icons(&s, reopened), [false, true]);
}

/// Native automatic calculations and explicit calculateNow agree on the first selected value.
#[test]
fn multiselect_calculation_matches_explicit_script_and_saved_result() {
    let (mut s, id) = session_with(1);
    s.set_javascript(true);
    for (name, kind, y) in [
        ("choices", NewField::List { options: vec!["2".into(), "5".into()], multi: true }, 100.0),
        ("sum", NewField::Text { multiline: false }, 50.0),
    ] {
        s.apply(id, Edit::AddField { page: 0, rect: [20.0, y, 120.0, y + 30.0], kind, name: Some(name.into()) }).unwrap();
    }
    s.apply(
        id,
        Edit::SetFieldProps {
            name: "sum".into(),
            props: Box::new(::forms::FieldProps {
                calculate: Some(::forms::af::Calculate::Simple { op: ::forms::af::CalcOp::Sum, fields: vec!["choices".into()] }),
                ..Default::default()
            }),
        },
    )
    .unwrap();
    s.apply(id, Edit::SetFieldValue { name: "choices".into(), value: ::forms::FieldValue::Choice(vec!["2".into(), "5".into()]) }).unwrap();
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "sum").unwrap().value, ["2"]);
    let out = s.run_javascript(id, "calculateNow();getField('sum').value", None).unwrap();
    assert_eq!(out.error, None);
    assert_eq!(out.result.as_deref(), Some("2"));
    assert_eq!(s.get(id).unwrap().form.iter().find(|f| f.name == "sum").unwrap().value, ["2"]);
    let bytes = s.save_bytes(id).unwrap();
    let reopened = s.open("again.pdf", None, bytes, None).unwrap();
    assert_eq!(s.get(reopened).unwrap().form.iter().find(|f| f.name == "sum").unwrap().value, ["2"]);
}

/// Real mixed widgets converge even when buttonSetIcon repeats widget zero's existing icon.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn mixed_widget_icons_are_normalized_with_history_and_save() {
    for native in [false, true] {
        for first_has_icon in [false, true] {
            use craft_pdf::cos::{Dict, ObjRef, Object, Stream};
            let mut cos = craft_pdf::cos::Document::open(Arc::new(scripted_form())).unwrap();
            let go = ::forms::fields(&cos).into_iter().find(|f| f.name == "go").unwrap().obj;
            let mut dict = Dict::new();
            dict.set(b"Type".to_vec(), Object::name("XObject"));
            dict.set(b"Subtype".to_vec(), Object::name("Form"));
            dict.set(b"BBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 10.into(), 10.into()]));
            let a = cos.add(Object::Stream(Stream::flate(dict.clone(), b"")));
            let b = cos.add(Object::Stream(Stream::flate(dict, b"")));
            let mut widgets = vec![];
            for (i, icon) in [first_has_icon.then_some(a), Some(b)].into_iter().enumerate() {
                let mut w = Dict::new();
                w.set(b"Subtype".to_vec(), Object::name("Widget"));
                w.set(b"Parent".to_vec(), go);
                w.set(b"P".to_vec(), ObjRef::new(3, 0));
                w.set(b"Rect".to_vec(), Object::Array(vec![(20 + i as i64 * 80).into(), 20.into(), (80 + i as i64 * 80).into(), 60.into()]));
                let mut mk = Dict::new();
                if let Some(icon) = icon {
                    mk.set(b"I".to_vec(), icon);
                }
                w.set(b"MK".to_vec(), Object::Dict(mk));
                widgets.push(cos.add(Object::Dict(w)));
            }
            cos.update_dict(go, |d| {
                d.remove(b"Rect");
                d.set(b"Kids".to_vec(), Object::Array(widgets.iter().map(|r| (*r).into()).collect()));
            })
            .unwrap();
            cos.update_dict(ObjRef::new(3, 0), |d| {
                let mut annots = d.get(b"Annots").unwrap().as_array().unwrap().clone();
                annots.retain(|v| v.as_ref() != Some(go));
                annots.extend(widgets.iter().map(|r| Object::Ref(*r)));
                d.set(b"Annots".to_vec(), Object::Array(annots));
            })
            .unwrap();
            let mut s = Session::new().with_clock(|| 1_700_000_000);
            s.set_javascript(true);
            let id = s.open("mixed-icons.pdf", None, Arc::new(craft_pdf::cos::write_full(&cos, &Default::default()).unwrap()), None).unwrap();
            let script = "getField('go').buttonSetIcon(getField('go').buttonGetIcon());";
            if native {
                let pending = s.start_javascript(id, script, Some("go")).unwrap();
                let crate::js::InteractiveEvent::Complete(out) = pending.receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap() else {
                    panic!("completion")
                };
                assert_eq!(s.finish_javascript(pending, out).unwrap().error, None);
            } else {
                assert_eq!(s.run_javascript(id, script, Some("go")).unwrap().error, None);
            }
            let icons = |s: &mut Session, id| {
                let cos = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
                ::forms::fields(&cos)
                    .iter()
                    .find(|f| f.name == "go")
                    .unwrap()
                    .widgets
                    .iter()
                    .map(|w| {
                        cos.get(w.obj)
                            .as_dict()
                            .and_then(|d| d.get(b"MK").map(|v| cos.resolve(v)))
                            .and_then(|v| v.as_dict().and_then(|d| d.reference(b"I")))
                    })
                    .collect::<Vec<_>>()
            };
            let after = icons(&mut s, id);
            assert_eq!(after.len(), 2);
            assert_eq!(after[0], after[1]);
            assert_eq!(after[0].is_some(), first_has_icon);
            s.undo(id).unwrap();
            let before = icons(&mut s, id);
            assert_ne!(before[0], before[1]);
            s.redo(id).unwrap();
            let after = icons(&mut s, id);
            assert_eq!(after[0], after[1]);
            let bytes = s.save_bytes(id).unwrap();
            let reopened = s.open("again.pdf", None, bytes, None).unwrap();
            let after = icons(&mut s, reopened);
            assert_eq!(after[0], after[1]);
            assert_eq!(after[0].is_some(), first_has_icon);
        }
    }
}

/// #7409: a form-data file whose only known value the form refuses imports nothing, and says which
/// field refused it; the document, its Undo and its Redo stay as they were. A file with other
/// values that took still imports them, and the repair log names the field that refused.
#[test]
fn form_data_the_form_refuses_is_reported_and_leaves_the_document_alone() {
    let (mut s, id) = session_with(1);
    let combo = NewField::Combo { options: vec!["A".into(), "B".into()], editable: false };
    s.apply(id, Edit::AddField { page: 0, rect: [20.0, 250.0, 180.0, 272.0], kind: combo, name: Some("Choice".into()) }).unwrap();
    let notes = NewField::Text { multiline: false };
    s.apply(id, Edit::AddField { page: 0, rect: [20.0, 210.0, 180.0, 232.0], kind: notes, name: Some("Notes".into()) }).unwrap();
    let choose =
        |s: &mut Session, v: &str| s.apply(id, Edit::SetFieldValue { name: "Choice".into(), value: FieldValue::Choice(vec![v.into()]) }).unwrap();
    choose(&mut s, "A");
    choose(&mut s, "B");
    s.undo(id).unwrap();
    let value = |s: &Session, n: &str| s.get(id).unwrap().form.iter().find(|f| f.name == n).map(|f| f.value.clone()).unwrap_or_default();
    let import = |s: &mut Session, xml: &str| s.apply(id, Edit::ImportData { name: "data.xml".into(), bytes: Arc::new(xml.as_bytes().to_vec()) });
    let (undo, redo) = (s.get(id).unwrap().can_undo().map(String::from), s.get(id).unwrap().can_redo().map(String::from));
    assert!(redo.is_some());

    let err = import(&mut s, "<fields><Choice>INVALID</Choice></fields>").unwrap_err();
    assert!(err.to_string().contains("nothing was imported") && err.to_string().contains("\"Choice\""), "{err}");
    let doc = s.get(id).unwrap();
    assert_eq!((doc.can_undo().map(String::from), doc.can_redo().map(String::from)), (undo, redo), "no Import step, Redo kept");
    assert_eq!(value(&s, "Choice"), vec!["A".to_string()]);

    // Some values took: the file imports, and the refused field is named in the repair log.
    import(&mut s, "<fields><Choice>INVALID</Choice><Notes>hello</Notes></fields>").unwrap();
    assert_eq!((value(&s, "Choice"), value(&s, "Notes")), (vec!["A".to_string()], vec!["hello".to_string()]));
    let log = s.get(id).unwrap().repair_log().to_vec();
    assert!(log.iter().any(|l| l.contains("refused") && l.contains("\"Choice\"") && !l.contains("Notes")), "{log:?}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn script_objects_survive_incremental_save_but_not_a_full_rewrite() {
    let mut session = Session::new();
    let id = session.open("fields.pdf", None, Arc::new(scripted_form()), None).unwrap();
    session.set_javascript(true);
    let stored = session.run_javascript(id, "var retainedPrice = getField('price'); retainedPrice.value = '17';", None).unwrap();
    assert!(stored.error.is_none(), "{stored:?}");
    let incremental = session.save_bytes(id).unwrap();
    session.mark_saved(id, incremental.clone(), None).unwrap();
    let after_incremental = session.run_javascript(id, "String(retainedPrice.value)", None).unwrap();
    assert_eq!(after_incremental.result.as_deref(), Some("17"));
    let full = session.save_full_bytes(id).unwrap();
    assert!(!full.starts_with(incremental.as_slice()));
    session.mark_saved(id, full, Some("rewritten.pdf".into())).unwrap();
    let after_full = session.run_javascript(id, "typeof retainedPrice + ':' + getField('price').value", None).unwrap();
    assert_eq!(after_full.result.as_deref(), Some("undefined:17"));
}

#[test]
fn calculate_now_applies_format_script_to_updated_appearance() {
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    session.set_javascript(true);
    let id = session.open("calculate-format.pdf", None, Arc::new(scripted_form()), None).unwrap();
    session.run_javascript(id, "getField('price').value = 3; getField('qty').value = 2; calculateNow();", None).unwrap();

    assert_eq!(session.get(id).unwrap().form.iter().find(|field| field.name == "total").unwrap().value, ["6"]);
    assert!(page_texts(&session, id)[0].contains("USD 6.00"), "the appearance uses the Format script");
}

/// A button script that copies a number into a field with a Format script shows it formatted, as
/// typing it would: forms copy a looked-up rate into a currency field this way.
#[test]
fn a_value_a_script_assigns_is_shown_through_the_fields_format_script() {
    let mut session = Session::new().with_clock(|| 1_700_000_000);
    session.set_javascript(true);
    let id = session.open("assign-format.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let format = Some("event.value = 'USD ' + util.printf('%.2f', event.value);".into());
    session.apply(id, Edit::SetFieldScript { name: "price".into(), event: "format".into(), script: format }).unwrap();
    let out = session.run_javascript(id, "getField('price').value = 138;", Some("go")).unwrap();

    assert_eq!(out.error, None);
    assert_eq!(session.get(id).unwrap().form.iter().find(|field| field.name == "price").unwrap().value, ["138"], "the value stays the number");
    assert!(page_texts(&session, id)[0].contains("USD 138.00"), "{:?}", page_texts(&session, id));
}

#[test]
fn javascript_non_rgb_field_colours_convert_and_keep_the_scripts_other_changes() {
    let fill_after = |colour: &str| {
        let mut s = Session::new().with_clock(|| 1_700_000_000);
        s.set_javascript(true);
        let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
        s.run_javascript(id, "getField('price').fillColor = color.red;", None).unwrap();
        let out = s.run_javascript(id, &format!("var f = getField('price'); f.value = '9'; f.fillColor = {colour}; f.textColor = {colour};"), None);
        assert!(out.is_ok(), "{colour}: {out:?}");
        let f = s.get(id).unwrap().form.iter().find(|f| f.name == "price").unwrap().clone();
        assert_eq!(f.value, ["9"], "{colour}: the value write is kept");
        let doc = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
        let f = ::forms::fields(&doc).into_iter().find(|f| f.name == "price").unwrap();
        let look = ::forms::look(&doc, &f);
        (look.fill, look.text)
    };
    assert_eq!(fill_after("color.white"), (Some([1.0, 1.0, 1.0]), [1.0, 1.0, 1.0]));
    assert_eq!(fill_after("color.gray"), (Some([0.5, 0.5, 0.5]), [0.5, 0.5, 0.5]));
    assert_eq!(fill_after("color.cyan"), (Some([0.0, 1.0, 1.0]), [0.0, 1.0, 1.0]));
    assert_eq!(fill_after("['CMYK', 0, 0, 0, 1]"), (Some([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]));
    // Transparent clears the fill; text can't be transparent, so its colour stays.
    let (fill, text) = fill_after("color.transparent");
    assert_eq!(fill, None);
    assert_eq!(text, [0.0, 0.0, 0.0]);

    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    let before = s.save_bytes(id).unwrap();
    for bad in ["['CMYK', 1]", "['G']", "['T', 0]", "['Lab', 0, 0, 0]", "['G', 'x']"] {
        let err = s.run_javascript(id, &format!("var f = getField('price'); f.value = '9'; f.fillColor = {bad};"), None).unwrap_err();
        assert!(err.to_string().contains("T, G, RGB or CMYK"), "{bad}: {err}");
        assert_eq!(s.save_bytes(id).unwrap(), before, "{bad}: a malformed colour still refuses the script");
    }
}

#[test]
fn a_later_field_script_in_the_same_edit_reads_a_colour_an_earlier_one_wrote() {
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("order.pdf", None, Arc::new(scripted_form()), None).unwrap();
    for (name, script) in
        [("qty", "getField('price').fillColor = color.green; event.value = 1;"), ("total", "event.value = getField('price').fillColor.join(',');")]
    {
        s.apply(id, Edit::SetFieldScript { name: name.into(), event: "calculate".into(), script: Some(script.into()) }).unwrap();
    }
    s.apply(id, Edit::SetFieldScript { name: "total".into(), event: "format".into(), script: None }).unwrap();
    s.apply(id, Edit::SetCalculationOrder { names: vec!["qty".into(), "total".into()] }).unwrap();
    s.apply(id, Edit::SetFieldValue { name: "price".into(), value: FieldValue::Text("3".into()) }).unwrap();
    let total = s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value.clone();
    assert_eq!(total, ["RGB,0,1,0"]);
}

#[test]
fn a_document_script_helper_can_set_field_colours() {
    let helpers = "function mark\\(name\\) { getField\\(name\\).fillColor = color.red; }";
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("helpers.pdf", None, Arc::new(scripted_form_with(helpers)), None).unwrap();
    s.run_javascript(id, "mark('price');", None).unwrap();
    let doc = craft_pdf::cos::Document::open(s.save_bytes(id).unwrap()).unwrap();
    let f = ::forms::fields(&doc).into_iter().find(|f| f.name == "price").unwrap();
    assert_eq!(::forms::look(&doc, &f).fill, Some([1.0, 0.0, 0.0]));
}

#[test]
fn calculate_now_simple_calculation_reads_formatted_values_and_groups_as_the_native_path_does() {
    // amount (4), group b (5) with kids b.c (6) and b.d (7), total (8) = SUM(amount, b).
    let widget = |rest: &str, y: u32| format!("<< /Type /Annot /Subtype /Widget /Rect [20 {y} 180 {}] /P 3 0 R /F 4 {rest} >>", y + 20);
    let pdf = testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R 8 0 R] /CO [8 0 R] /DA (/Helv 0 Tf 0 g) >> >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 300] >>")
        .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R 6 0 R 7 0 R 8 0 R] >>")
        .obj(widget("/FT /Tx /T (amount) /V (1,234.50)", 250))
        .obj("<< /FT /Tx /T (b) /Kids [6 0 R 7 0 R] >>")
        .obj(widget("/Parent 5 0 R /T (c) /V ($10)", 220))
        .obj(widget("/Parent 5 0 R /T (d) /V (1.234,5)", 190))
        .obj(widget(
            "/FT /Tx /T (total) /AA << /C << /S /JavaScript /JS (AFSimple_Calculate\\(\"SUM\", new Array\\(\"amount\", \"b\"\\)\\);) >> >>",
            160,
        ))
        .build();
    let mut s = Session::new().with_clock(|| 1_700_000_000);
    s.set_javascript(true);
    let id = s.open("simple.pdf", None, Arc::new(pdf), None).unwrap();
    let total = |s: &Session| s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value.clone();
    // The commit path (native Simple calculation) on an edit elsewhere.
    s.apply(id, Edit::SetFieldValue { name: "b.c".into(), value: FieldValue::Text("$10".into()) }).unwrap();
    assert_eq!(total(&s), ["2479"], "native Simple calculation");
    let out = s.run_javascript(id, "getField('amount').value = '2,000.25'; calculateNow(); console.println(getField('total').value);", None).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert!(out.console.iter().any(|line| line == "3244.75"), "calculateNow agrees with the native path: {out:?}");
    assert_eq!(total(&s), ["3244.75"]);
}

#[test]
fn detected_radio_group_and_signature_survive_saving_and_reopening() {
    let mut session = Session::new();
    let id = session.open("approval.pdf", None, Arc::new(printed_approval()), None).unwrap();
    let suggestions = session.detect_fields(id, &[]);
    assert_eq!(suggestions.len(), 3, "{suggestions:?}");
    let added = session.auto_detect_fields(id, &[]).unwrap();
    assert_eq!(added, ["Accept", "Applicant signature"], "{suggestions:?}");
    assert_eq!(session.get(id).unwrap().can_undo(), Some("Detect form fields"));
    for index in [0, 1] {
        session.apply(id, Edit::SetFieldValue { name: "Accept".into(), value: FieldValue::Widget(index) }).unwrap();
    }
    let saved = session.save_bytes(id).unwrap();
    let reopened = session.open("saved.pdf", None, saved, None).unwrap();
    let fields = &session.get(reopened).unwrap().form;
    assert_eq!(fields.len(), 2);
    let radio = fields.iter().find(|f| f.kind == FormFieldKind::Radio).unwrap();
    assert_eq!(radio.widgets.len(), 2);
    assert_eq!([radio.export_of(0), radio.export_of(1)], [Some("Yes"), Some("No")]);
    assert!(!radio.widget_on(0) && radio.widget_on(1));
    assert!(fields.iter().any(|f| f.kind == FormFieldKind::Signature && f.name == "Applicant signature"));
    assert!(session.detect_fields(reopened, &[]).is_empty());
}

#[test]
fn detected_radio_options_keep_separate_positions_on_a_rotated_scan() {
    let mut session = Session::new();
    let id = session.open("scan.pdf", None, scanned_form(Scan::Sideways, printed_approval()), None).unwrap();
    let found = session.detect_fields(id, &[]);
    let options: Vec<_> = found.iter().filter(|(_, c)| matches!(c.kind, ::forms::detect::Kind::Radio { .. })).collect();
    assert_eq!(options.len(), 2, "{found:?}");
    session.auto_detect_fields(id, &[]).unwrap();
    let radio = session.get(id).unwrap().form.iter().find(|f| f.kind == FormFieldKind::Radio).unwrap();
    assert_eq!(radio.widgets.len(), 2);
    for (widget, (_, candidate)) in radio.widgets.iter().zip(options) {
        assert_eq!(widget.rotation, 90);
        assert!(widget.rect.iter().zip(candidate.rect).all(|(a, b)| (a - b).abs() < 0.01));
    }
}
