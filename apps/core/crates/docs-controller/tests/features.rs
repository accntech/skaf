//! Exercise the same command surface as the native Docs editor. Inspect the
//! resulting OPC parts separately, including after another edit and save.
use anyhow::{Context, Result};
use serde_json::json;
use skaf_docs::{
    Session, Storage,
    doc::{Document, StoryRef},
};
use std::{fs, io::Read, path::Path};
use zip::ZipArchive;

fn xml(path: &Path, name: &str) -> Result<String> {
    let mut package = ZipArchive::new(fs::File::open(path)?)?;
    let mut part = String::new();
    package.by_name(name)?.read_to_string(&mut part)?;
    Ok(part)
}

#[test]
fn structured_features_survive_an_unrelated_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cases = [
        (
            "chart",
            "insert.chart",
            json!({"type":"column", "title":"Visits", "data":{"categories":["West","East"],"series":[{"name":"Count","values":[41,73]}]}}),
            "word/charts/chart1.xml",
            "Visits",
        ),
        (
            "header",
            "insert.header",
            json!({"text":"Field report"}),
            "word/header1.xml",
            "Field report",
        ),
        (
            "footer",
            "insert.footer",
            json!({"text":"End of report"}),
            "word/footer1.xml",
            "End of report",
        ),
        (
            "footnote",
            "references.footnote",
            json!({"text":"Source note"}),
            "word/footnotes.xml",
            "Source note",
        ),
        (
            "endnote",
            "references.endnote",
            json!({"text":"Final note"}),
            "word/endnotes.xml",
            "Final note",
        ),
        (
            "equation",
            "insert.equation",
            json!({"linear":"x+1"}),
            "word/document.xml",
            "<m:oMath",
        ),
        (
            "field",
            "insert.pageField",
            json!({}),
            "word/document.xml",
            "PAGE",
        ),
        (
            "link",
            "insert.link",
            json!({"text":"Reference","url":"https://example.org/"}),
            "word/_rels/document.xml.rels",
            "https://example.org/",
        ),
        (
            "numbering",
            "para.numbering",
            json!({}),
            "word/document.xml",
            "<w:numPr>",
        ),
        (
            "checkbox",
            "developer.checkBox",
            json!({"tag":"completed"}),
            "word/document.xml",
            "completed",
        ),
        (
            "section",
            "layout.break",
            json!({"kind":"nextPage"}),
            "word/document.xml",
            "w:sectPr",
        ),
        (
            "merge-field",
            "mailings.insertField",
            json!({"field":"FirstName"}),
            "word/document.xml",
            "MERGEFIELD",
        ),
    ];
    for (case, cmd, args, part, value) in cases {
        let mut s = Session::new(Document::from_text("Seed paragraph"));
        s.run("caret.docEnd", &json!({}))?;
        s.run(cmd, &args).with_context(|| case)?;
        let original = dir.path().join(format!("{case}.docx"));
        Storage::default().save(&original, &s.doc, true)?;
        let bytes = fs::read(&original)?;
        let (mut storage, doc) = Storage::open(&original, bytes.clone())?;
        let mut reopened = Session::new(doc);
        reopened.run("caret.docStart", &json!({}))?;
        reopened.run("text.insert", &json!({"text":"Updated "}))?;
        let copy = dir.path().join(format!("{case}-edit.docx"));
        storage.save(&copy, &reopened.doc, true)?;
        assert_eq!(fs::read(&original)?, bytes);
        for path in [&original, &copy] {
            let data = xml(path, part).with_context(|| format!("{case} {}", path.display()))?;
            assert!(
                data.contains(value),
                "{case} {} lost {value}",
                path.display()
            );
            if case == "chart" {
                for label in ["West", "East", "Count", ">41<", ">73<"] {
                    assert!(data.contains(label), "missing chart label or value {label}");
                }
            }
            if case == "section" {
                assert_eq!(data.matches("<w:sectPr").count(), 2);
            }
        }
        let (_, after) = Storage::open(&copy, fs::read(&copy)?)?;
        assert!(
            after.plain_text(StoryRef::Body).contains("Updated Seed"),
            "{case}"
        );
        if let Some(dir) = std::env::var_os("SKAF_FEATURE_OUTPUT") {
            let dest = Path::new(&dir).join(format!("{case}.docx"));
            fs::hard_link(&copy, dest)?;
        }
    }
    Ok(())
}

#[test]
fn proofing_selects_a_misspelling_and_applies_an_undoable_replacement() -> Result<()> {
    let mut s = Session::new(Document::from_text("The quick brwn fox."));
    let issue = s.run("review.spelling", &json!({}))?;
    assert_eq!(issue["text"], "brwn");
    assert_eq!(s.selected_text(), "brwn");
    s.run("review.applySuggestion", &json!({"text":"brown"}))?;
    assert_eq!(s.doc.plain_text(StoryRef::Body), "The quick brown fox.");
    s.run("edit.undo", &json!({}))?;
    assert_eq!(s.doc.plain_text(StoryRef::Body), "The quick brwn fox.");
    Ok(())
}

#[test]
fn exported_pdf_uses_embedded_horizontal_font_metrics() -> Result<()> {
    use skrifa::{FontRef, raw::TableProvider};
    let mut session = Session::new(Document::new());
    for (name, text) in [("Arial", "Résumé Ω 42"), ("Times New Roman", "Alpha gamma")] {
        session.run("format.font", &json!({"name":name}))?;
        session.run("text.insert", &json!({"text":text}))?;
        session.run("text.newParagraph", &json!({}))?;
    }
    for bytes in [
        Storage::default().pdf_bytes(&session.doc)?,
        skaf_docs::print::PrintSource::capture(&session).render_pdf(false, true)?,
    ] {
        let pdf = lopdf::Document::load_mem(&bytes)?;
        assert_eq!(pdf.get_pages().len(), 1);
        let mut checked = 0;
        for descriptor in pdf.objects.values().filter_map(|obj| obj.as_dict().ok()) {
            let Ok(reference) = descriptor.get(b"FontFile2") else {
                continue;
            };
            let stream = pdf.get_object(reference.as_reference()?)?.as_stream()?;
            let data = stream.get_plain_content()?;
            let face = FontRef::new(&data)?;
            let hhea = face.hhea()?;
            let unit = f64::from(face.head()?.units_per_em()) / 1000.;
            for (key, metric) in [("Ascent", hhea.ascender()), ("Descent", hhea.descender())] {
                let actual = f64::from(descriptor.get(key.as_bytes())?.as_float()?);
                assert!((actual * unit - f64::from(metric.to_i16())).abs() <= 0.501 * unit);
            }
            checked += 1;
        }
        assert!(checked > 0);
    }
    Ok(())
}

#[test]
fn docx_top_gutter_exports_with_the_equivalent_top_margin() -> Result<()> {
    let mut doc = Document::from_text("Top-bound report");
    doc.settings.gutter_at_top = true;
    doc.last_section.page_w = 200.;
    doc.last_section.gutter = 90.;
    let path = Path::new("top-bound.docx");
    let docx =
        skaf_docs_engine::io::save_bytes("top-bound.docx", &doc).map_err(anyhow::Error::msg)?;
    let bound = lopdf::Document::load_mem(&Storage::convert_to_pdf(path, &docx)?)?;

    doc.settings.gutter_at_top = false;
    doc.last_section.margin_top += 90.;
    doc.last_section.gutter = 0.;
    let expected = lopdf::Document::load_mem(&Storage::default().pdf_bytes(&doc)?)?;
    let page_content = |pdf: &lopdf::Document| {
        let pages = pdf.get_pages();
        assert_eq!(pages.len(), 1);
        pdf.get_page_content(pages[&1])
    };
    assert_eq!(page_content(&bound), page_content(&expected));
    Ok(())
}

#[test]
fn letter_merge_keeps_recipients_out_of_the_template() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let csv = dir.path().join("local.csv");
    fs::write(&csv, "Name,City\nZoë,Tokyo\nRavi,Paris\n")?;
    let mut template = Session::new(Document::from_text("Dear "));
    template.merge = skaf_docs::mail::read_recipients(&csv)?;
    template.run("caret.docEnd", &json!({}))?;
    template.run("mailings.insertField", &json!({"field":"Name"}))?;
    let path = dir.path().join("template.docx");
    Storage::default().save(&path, &template.doc, true)?;
    let before = template.doc.plain_text(StoryRef::Body);
    let revision = template.rev();
    let result = skaf_docs::mail::merge_letters(&template)?;
    assert_eq!(template.rev(), revision);
    assert_eq!(template.doc.plain_text(StoryRef::Body), before);
    for name in ["Zoë", "Ravi"] {
        assert!(
            result
                .plain_text(StoryRef::Body)
                .contains(&format!("Dear {name}"))
        );
        assert!(!xml(&path, "word/document.xml")?.contains(name));
    }
    let merged = dir.path().join("letters.docx");
    Storage::default().save(&merged, &result, true)?;
    let (_, saved) = Storage::open(&merged, fs::read(&merged)?)?;
    assert_eq!(Session::new(saved).layout().pages.len(), 2);
    Ok(())
}

#[test]
fn autofill_matches_fields_previews_and_creates_only_selected_rows() -> Result<()> {
    use skaf_docs::mail::{self, AutofillSource};
    use std::collections::HashMap;

    let dir = tempfile::tempdir()?;
    let csv = dir.path().join("invoices.csv");
    fs::write(
        &csv,
        "Customer_Name,Balance,Previous balance\nMara,8400,10\nSam,,20\nAri,4300,30\n",
    )?;
    let AutofillSource::Data {
        merge: source,
        sheet: None,
    } = mail::read_autofill_source(&csv, None)?
    else {
        panic!("a CSV imports directly without a sheet picker");
    };

    let mut template = Session::new(Document::new());
    assert!(!mail::autofill_has_fields(&template));
    template.run("mailings.insertField", &json!({"field":"Customer Name"}))?;
    template.run("caret.docEnd", &json!({}))?;
    template.run("text.insert", &json!({"text":" owes "}))?;
    template.run("caret.docEnd", &json!({}))?;
    template.run("mailings.insertField", &json!({"field":"Amount due"}))?;
    let original = template.doc.plain_text(StoryRef::Body);
    let revision = template.rev();
    let fields = mail::autofill_fields(&template);
    assert!(mail::autofill_has_fields(&template));
    assert_eq!(fields, ["Customer Name", "Amount due"]);
    assert_eq!(
        mail::autofill_missing_rows(&fields, &source, &HashMap::new()),
        [true; 3]
    );

    let matches = HashMap::from([("Amount due".to_owned(), 1)]);
    assert_eq!(
        mail::autofill_missing_rows(&fields, &source, &matches),
        [false, true, false]
    );
    assert!(
        mail::create_autofill_documents(&template, &source, &matches, &[true, true, true]).is_err()
    );
    let preview = mail::autofill_preview_document(&template, &source, &matches, 2)?;
    assert_eq!(preview.plain_text(StoryRef::Body), "Ari owes 4300");

    let (result, created) =
        mail::create_autofill_documents(&template, &source, &matches, &[true, false, true])?;
    assert_eq!(created, 2);
    let output = result.plain_text(StoryRef::Body);
    assert!(output.contains("Mara owes 8400"));
    assert!(output.contains("Ari owes 4300"));
    assert!(!output.contains("Sam"));
    assert_eq!(template.doc.plain_text(StoryRef::Body), original);
    assert_eq!(template.rev(), revision);

    template.run("caret.docEnd", &json!({}))?;
    template.run("text.insert", &json!({"text":" · Row "}))?;
    template.run("mailings.rules", &json!({"rule":"MERGEREC"}))?;
    let preview = mail::autofill_preview_document(&template, &source, &matches, 2)?;
    assert_eq!(preview.plain_text(StoryRef::Body), "Ari owes 4300 · Row 3");
    Ok(())
}

#[test]
fn autofill_loads_only_the_selected_workbook_sheet() -> Result<()> {
    use skaf_docs::mail::{AutofillSource, read_autofill_source};
    use std::io::Write;

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("invoices.xlsx");
    let mut package = zip::ZipWriter::new(fs::File::create(&path)?);
    let parts = [
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="December" r:id="dec"/><sheet name="January" r:id="jan"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="dec" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="jan" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet><sheetData><row><c t="str"><v>Name</v></c></row><row><c t="str"><v>Riley</v></c></row></sheetData></worksheet>"#,
        ),
        (
            "xl/worksheets/sheet2.xml",
            r#"<worksheet><sheetData><row><c t="str"><v>Name</v></c></row><row><c t="str"><v>Mara</v></c></row></sheetData></worksheet>"#,
        ),
    ];
    for (name, content) in parts {
        package.start_file(name, zip::write::SimpleFileOptions::default())?;
        package.write_all(content.as_bytes())?;
    }
    package.finish()?;

    let AutofillSource::Sheets(sheets) = read_autofill_source(&path, None)? else {
        panic!("a workbook with two sheets should ask which sheet to load");
    };
    assert_eq!(sheets, ["December", "January"]);
    let AutofillSource::Data { merge, sheet } = read_autofill_source(&path, Some(1))? else {
        panic!("a selected sheet should import directly");
    };
    assert_eq!(sheet.as_deref(), Some("January"));
    assert_eq!(merge.headers, ["Name"]);
    assert_eq!(merge.rows, [["Mara"]]);
    assert!(read_autofill_source(&path, Some(2)).is_err());

    let saved = skaf_docs::mail::read_saved_autofill_source(&path, Some("January"))?;
    assert_eq!(saved.sheets, ["December", "January"]);
    let Some((reloaded, reloaded_sheet)) = saved.data else {
        panic!("a saved sheet name should reload directly");
    };
    assert_eq!(reloaded_sheet.as_deref(), Some("January"));
    assert_eq!(reloaded.rows, [["Mara"]]);
    Ok(())
}

#[test]
fn autofill_link_persists_across_save_and_is_stripped_from_generated_copies() -> Result<()> {
    use skaf_docs::mail::{self, AutofillLink};
    use std::collections::{BTreeMap, HashMap};

    let dir = tempfile::tempdir()?;
    let csv = dir.path().join("clients.csv");
    fs::write(&csv, "Client,Balance\nMara,8400\n")?;
    let template_path = dir.path().join("template.docx");

    let mut template = Session::new(Document::new());
    template.run("mailings.insertField", &json!({"field":"Customer"}))?;
    template.run("text.insert", &json!({"text":" owes "}))?;
    template.run("mailings.insertField", &json!({"field":"Amount"}))?;

    let link = AutofillLink {
        path: csv.to_string_lossy().into_owned(),
        sheet: Some("Sheet1".into()),
        matches: BTreeMap::from([
            ("Customer".into(), "Client".into()),
            ("Amount".into(), "Balance".into()),
        ]),
    };
    assert!(mail::set_autofill_link(&mut template.doc, Some(&link)));
    assert!(!mail::set_autofill_link(&mut template.doc, Some(&link)));

    let mut storage = Storage::default();
    storage.save(&template_path, &template.doc, true)?;
    let (_, reopened) = Storage::open(&template_path, fs::read(&template_path)?)?;
    assert_eq!(mail::autofill_link(&reopened), Some(link));

    let mail::AutofillSource::Data { merge: source, .. } = mail::read_autofill_source(&csv, None)?
    else {
        panic!("CSV should load directly");
    };
    let matches = HashMap::from([("Customer".into(), 0), ("Amount".into(), 1)]);
    let (generated, count) =
        mail::create_autofill_documents(&Session::new(reopened), &source, &matches, &[true])?;
    assert_eq!(count, 1);
    assert!(mail::autofill_link(&generated).is_none());
    Ok(())
}

#[test]
fn autofill_excel_template_round_trips_as_a_word_mail_merge() -> Result<()> {
    use skaf_docs::mail::{self, AutofillLink};
    use std::{
        collections::{BTreeMap, HashMap},
        io::Write,
    };

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Invoice data #1.xlsx");
    let mut workbook = zip::ZipWriter::new(fs::File::create(&path)?);
    for (part, body) in [
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="January invoices" r:id="jan"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="jan" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet><sheetData><row><c t="str"><v>Client name</v></c><c t="str"><v>Balance total</v></c><c t="str"><v>Due date</v></c></row><row><c t="str"><v>Mara Reyes</v></c><c t="str"><v>8,400</v></c><c t="str"><v>January 15</v></c></row></sheetData></worksheet>"#,
        ),
    ] {
        workbook.start_file(part, zip::write::SimpleFileOptions::default())?;
        workbook.write_all(body.as_bytes())?;
    }
    workbook.finish()?;

    let template_path = dir.path().join("template.docx");
    let mut template = Session::new(Document::new());
    template.run("mailings.insertField", &json!({"field":"Customer"}))?;
    template.run("text.insert", &json!({"text":" owes "}))?;
    template.run("mailings.insertField", &json!({"field":"Client name"}))?;
    template.run("text.insert", &json!({"text":" by "}))?;
    template.run("mailings.insertField", &json!({"field":"Due date"}))?;
    let link = AutofillLink {
        path: path.to_str().unwrap().into(),
        sheet: Some("January invoices".into()),
        matches: BTreeMap::from([
            ("Customer".into(), "Client name".into()),
            ("Client name".into(), "Balance total".into()),
        ]),
    };
    assert!(mail::set_autofill_link(&mut template.doc, Some(&link)));
    // Simulate an existing Skaf template whose link was only saved as a custom property.
    let legacy = skaf_docs_engine::io::save_bytes("template.docx", &template.doc)
        .map_err(anyhow::Error::msg)?;
    fs::write(&template_path, &legacy)?;
    let (mut storage, legacy_doc) = Storage::open(&template_path, legacy)?;
    storage.save(&template_path, &legacy_doc, false)?;
    assert_eq!(
        mail::autofill_fields(&template),
        ["Customer", "Client name", "Due date"]
    );
    let settings = xml(&template_path, "word/settings.xml")?;
    assert!(settings.contains("w:mailMerge") && settings.contains("January invoices$"));
    let relations = xml(&template_path, "word/_rels/settings.xml.rels")?;
    assert!(
        relations.contains("mailMergeSource") && relations.contains("Invoice%20data%20%231.xlsx")
    );
    let (_, reopened) = Storage::open(&template_path, fs::read(&template_path)?)?;
    let reopened_link = mail::autofill_link_for_document(&reopened, Some(&template_path)).unwrap();
    assert_eq!(Path::new(&reopened_link.path), path);
    assert_eq!(reopened_link.sheet, link.sheet);
    assert!(reopened_link.matches.is_empty());
    let reopened = Session::new(reopened);
    assert_eq!(
        mail::autofill_fields(&reopened),
        ["Client_name", "Balance_total", "Due_date"]
    );
    let loaded = mail::read_saved_autofill_source(
        Path::new(&reopened_link.path),
        reopened_link.sheet.as_deref(),
    )?;
    let (source, _) = loaded.data.context("Word data source did not reopen")?;
    let (generated, count) =
        mail::create_autofill_documents(&reopened, &source, &HashMap::new(), &[true])?;
    assert_eq!(count, 1);
    assert_eq!(
        generated.plain_text(StoryRef::Body),
        "Mara Reyes owes 8,400 by January 15"
    );
    let merged_path = dir.path().join("letters.docx");
    Storage::default().save(&merged_path, &generated, true)?;
    assert!(!xml(&merged_path, "word/settings.xml")?.contains("w:mailMerge"));
    Ok(())
}

#[test]
fn mixed_scripts_and_font_choices_survive_edit_and_reopen() -> Result<()> {
    let directory = tempfile::tempdir()?;
    for (index, (font, text)) in [
        ("Arial", "مَرْحَبًا بالعالم ١٢٣"),
        ("Times New Roman", "שָׁלוֹם 42"),
        ("Arial", "東京 · हिन्दी · café · e\u{301}"),
        ("SkafMissingTypefaceFixture", "Résumé Ω 42"),
    ]
    .iter()
    .enumerate()
    {
        let mut session = Session::new(Document::from_text(text));
        session.run("select.all", &json!({}))?;
        session.run("format.font", &json!({"name":font}))?;
        let path = directory.path().join(format!("script-{index}.docx"));
        Storage::default().save(&path, &session.doc, true)?;
        let original = fs::read(&path)?;
        let (mut storage, doc) = Storage::open(&path, original.clone())?;
        let mut edit = Session::new(doc);
        edit.run("caret.docEnd", &json!({}))?;
        edit.run("text.insert", &json!({"text":"!"}))?;
        let copy = directory.path().join(format!("script-{index}-edit.docx"));
        storage.save(&copy, &edit.doc, true)?;
        let (_, new) = Storage::open(&copy, fs::read(&copy)?)?;
        assert_eq!(new.plain_text(StoryRef::Body), format!("{text}!"));
        assert!(xml(&copy, "word/document.xml")?.contains(font));
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(Session::new(new).layout().pages.len(), 1);
    }
    Ok(())
}

#[test]
fn two_authors_keep_their_thread_through_resolution_and_reopening() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("thread.docx");
    let mut author = Session::new(Document::from_text("Alpha gamma"));
    author.author = "Robin".into();
    author.run("select.text", &json!({"text":"Alpha"}))?;
    author.run("review.newComment", &json!({"text":"Check"}))?;
    Storage::default().save(&path, &author.doc, true)?;
    let source = fs::read(&path)?;
    let (mut storage, doc) = Storage::open(&path, source.clone())?;
    let mut reviewer = Session::new(doc);
    reviewer.author = "Morgan".into();
    let id = *reviewer
        .doc
        .comments
        .keys()
        .next()
        .context("missing comment")?;
    reviewer.run(
        "review.reply",
        &json!({"id":id,"text":"Checked the figures"}),
    )?;
    for (n, resolved) in [false, true, false].into_iter().enumerate() {
        reviewer.run("review.resolveComment", &json!({"id":id,"value":resolved}))?;
        let next = dir.path().join(format!("reply-{n}.docx"));
        storage.save(&next, &reviewer.doc, true)?;
        let (_, saved) = Storage::open(&next, fs::read(&next)?)?;
        assert_eq!(saved.comments.len(), 2);
        let (&root, original) = saved
            .comments
            .iter()
            .find(|(_, c)| c.parent.is_none())
            .context("missing root")?;
        assert_eq!(original.author, "Robin");
        assert_eq!(original.resolved, resolved);
        let reply = saved
            .comments
            .values()
            .find(|c| c.parent == Some(root))
            .context("reply detached")?;
        assert_eq!(reply.author, "Morgan");
        assert_eq!(
            saved.plain_text(StoryRef::part(reply.part)).trim_end(),
            "Checked the figures"
        );
        let main = xml(&next, "word/document.xml")?;
        for marker in ["commentRangeStart", "commentRangeEnd", "commentReference"] {
            assert_eq!(main.matches(&format!("<w:{marker} ")).count(), 2);
            for id in [0, 1] {
                assert!(main.contains(&format!(r#"<w:{marker} w:id="{id}""#)));
            }
        }
        assert_eq!(saved.plain_text(StoryRef::Body), "Alpha gamma");
        reviewer = Session::new(saved);
        assert!(xml(&next, "word/commentsExtended.xml")?.contains("paraIdParent"));
        if n == 2
            && let Some(folder) = std::env::var_os("SKAF_THREAD_OUTPUT")
        {
            let mut file = fs::File::create_new(Path::new(&folder).join("skaf-replies.docx"))?;
            std::io::copy(&mut fs::File::open(&next)?, &mut file)?;
        }
    }
    assert_eq!(fs::read(path)?, source);
    Ok(())
}

#[test]
fn nested_replies_use_the_parent_range_without_moving_live_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut s = Session::new(Document::from_text("Before Alpha after"));
    s.run("select.text", &json!({"text":"Alpha"}))?;
    let root = s.run("review.newComment", &json!({"text":"Question"}))?["id"].clone();
    let reply = s.run("review.reply", &json!({"id":root,"text":"Answer"}))?["id"].clone();
    s.run("review.reply", &json!({"id":reply,"text":"Thanks"}))?;
    let before = s.doc.plain_text(StoryRef::Body);
    let path = dir.path().join("nested.docx");
    Storage::default().save(&path, &s.doc, true)?;
    assert_eq!(s.doc.plain_text(StoryRef::Body), before);
    let main = xml(&path, "word/document.xml")?;
    let (left, right) = main.split_once(">Alpha<").context("lost selected text")?;
    assert_eq!(left.matches("w:commentRangeStart ").count(), 3);
    assert_eq!(right.matches("w:commentRangeEnd ").count(), 3);
    let ids = right
        .split(r#"<w:commentReference w:id=""#)
        .skip(1)
        .map(|part| part.split('"').next().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["0", "1", "2"]);
    let (_, saved) = Storage::open(&path, fs::read(&path)?)?;
    assert_eq!(saved.comments.len(), 3);
    assert_eq!(saved.plain_text(StoryRef::Body), before);
    Ok(())
}
