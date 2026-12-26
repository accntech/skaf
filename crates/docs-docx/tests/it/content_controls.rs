//! Generated cases for the OOXML content-control grammar.
use skaf_docs_docx::{read, write};
use skaf_docs_model::{Block, ContentControl, ControlKind, ControlLock, Document, InlineObject, StoryRef, control::ListItem};
use skaf_docs_xml::{El, Writer};

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> TOC \o "1-3" \h \z \u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
const TOC_META: &str = r#"<w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj>"#;

fn package(body: &str) -> Vec<u8> {
    let mut doc = Writer::document();
    doc.tag("w:document")
        .attr("xmlns:w", WORD)
        .attr("xmlns:w14", "http://schemas.microsoft.com/office/word/2010/wordml")
        .attr("xmlns:w15", "http://schemas.microsoft.com/office/word/2012/wordml")
        .open();
    doc.open("w:body", &[]);
    doc.raw(body);
    doc.close();
    doc.close();
    super::fixtures::zip(&[("word/document.xml", doc.as_str().as_bytes())])
}

fn val(tag: &str, value: impl std::fmt::Display) -> String {
    let mut xml = Writer::new();
    xml.tag(tag).attr("w:val", value).empty();
    xml.as_str().to_owned()
}

fn text(value: &str) -> String {
    let mut xml = Writer::new();
    xml.open("w:r", &[]);
    xml.tag("w:t").attr("xml:space", "preserve").text(value);
    xml.close();
    xml.as_str().to_owned()
}

fn line(style: &str, content: &str) -> String {
    let properties = if style.is_empty() { String::new() } else { format!("<w:pPr>{}</w:pPr>", val("w:pStyle", style)) };
    format!("<w:p>{properties}{content}</w:p>")
}

fn paragraph(content: &str) -> String {
    line("", content)
}

fn sdt(id: i64, properties: &str, content: &str, end_properties: bool) -> String {
    let end = if end_properties { "<w:sdtEndPr/>" } else { "" };
    format!("<w:sdt><w:sdtPr>{}{properties}</w:sdtPr>{end}<w:sdtContent>{content}</w:sdtContent></w:sdt>", val("w:id", id))
}

fn cell(text_value: &str) -> String {
    let mut xml = Writer::new();
    for name in ["w:tc", "w:p", "w:r"] {
        xml.open(name, &[]);
    }
    xml.tag("w:t").attr("xml:space", "preserve").text(text_value);
    for _ in 0..3 {
        xml.close();
    }
    xml.as_str().to_owned()
}

fn form() -> Vec<u8> {
    let start = sdt(
        -1201,
        concat!(
            r#"<w:rPr><w:b/></w:rPr><w:alias w:val="Intro"/><w:tag w:val="intro"/><w:lock w:val="sdtLocked"/>"#,
            r#"<w:placeholder><w:docPart w:val="DefaultPlaceholder_1"/></w:placeholder><w:showingPlcHdr/><w15:appearance w15:val="tags"/>"#
        ),
        &(paragraph(&text("Write the introduction.")) + &paragraph(&text("Second paragraph"))),
        false,
    );
    let formatted = [
        (7, r#"<w:alias w:val="Name"/><w:text w:multiLine="1"/>"#, "Ada"),
        (
            8,
            concat!(
                r#"<w14:checkbox><w14:checked w14:val="1"/><w14:checkedState w14:val="2612" w14:font="Symbola"/>"#,
                r#"<w14:uncheckedState w14:val="2610" w14:font="Symbola"/></w14:checkbox>"#
            ),
            "☒",
        ),
        (
            9,
            concat!(
                r#"<w:lock w:val="contentLocked"/><w:dropDownList w:lastValue="b">"#,
                r#"<w:listItem w:displayText="Alpha" w:value="a"/><w:listItem w:displayText="Beta" w:value="b"/></w:dropDownList>"#
            ),
            "Beta",
        ),
        (
            10,
            concat!(
                r#"<w:dataBinding w:xpath="/root/when" w:storeItemID="{00000000-0000-0000-0000-000000000001}"/>"#,
                r#"<w:date w:fullDate="2026-10-11T00:00:00Z"><w:dateFormat w:val="d.M.yyyy"/><w:lid w:val="de-DE"/>"#,
                r#"<w:storeMappedDataAs w:val="dateTime"/><w:calendar w:val="gregorian"/></w:date>"#
            ),
            "11.10.2026",
        ),
    ];
    let mut values = text("Name: ");
    for (index, (id, kind, shown)) in formatted.into_iter().enumerate() {
        if index == 1 {
            values.push_str(&text(" Agree: "));
        }
        values.push_str(&sdt(id, kind, &text(shown), false));
    }
    let combo = sdt(
        11,
        r#"<w:comboBox><w:listItem w:displayText="One" w:value="1"/></w:comboBox>"#,
        &(text("Pick ") + &sdt(12, "<w:richText/>", &text("inner"), false)),
        false,
    );
    let gallery =
        sdt(13, r#"<w:docPartObj><w:docPartGallery w:val="Cover Pages"/><w:docPartUnique/></w:docPartObj>"#, &paragraph(&text("Cover")), false);

    let wrapped_cell = sdt(23, "<w:picture/>", &cell("pic"), false);
    let rows = [cell("x") + &cell("y"), cell("z") + &wrapped_cell];
    let items = rows
        .iter()
        .enumerate()
        .map(|(index, row)| sdt(21 + index as i64, "<w15:repeatingSectionItem/>", &format!("<w:tr>{row}</w:tr>"), false))
        .collect::<String>();
    let repeating = sdt(20, r#"<w15:repeatingSection><w15:sectionTitle w:val="Items"/></w15:repeatingSection>"#, &items, false);
    let table = |cols: usize, rows: &str| format!("<w:tbl><w:tblGrid>{}</w:tblGrid>{rows}</w:tbl>", r#"<w:gridCol w:w="2000"/>"#.repeat(cols));
    let whole = sdt(30, &val("w:tag", "grid"), &table(1, &format!("<w:tr>{}</w:tr>", cell("t"))), false);
    package(&(start + &paragraph(&values) + &paragraph(&combo) + &gallery + &table(2, &repeating) + &whole + &paragraph(&text("End"))))
}

fn control_properties<T>(doc: &Document, project: impl Fn(&ContentControl) -> T) -> Vec<T> {
    let mut items = Vec::new();
    skaf_docs_model::control::walk_controls(&doc.body, &mut |control| items.push(project(control)));
    items
}

fn controls(doc: &Document) -> Vec<ContentControl> {
    control_properties(doc, ContentControl::clone)
}

fn control_count(doc: &Document) -> usize {
    control_properties(doc, |_| ()).len()
}

fn xml(bytes: &[u8]) -> El {
    let part = super::border_lines::part(bytes, "word/document.xml");
    skaf_docs_xml::parse(part.as_bytes()).unwrap()
}

fn elements(root: &El) -> Vec<&El> {
    root.descendants().filter(|element| element.name == "w:sdt").collect()
}

#[test]
fn every_kind_reads_with_its_properties() {
    let model = read(&form()).unwrap();
    let all = controls(&model);
    let by_id = |id| all.iter().find(|item| item.id == Some(id)).unwrap();
    let greeting = by_id(-1201);
    assert!(greeting.block && greeting.showing_placeholder);
    assert_eq!(greeting.title, "Intro");
    assert_eq!(greeting.tag, "intro");
    assert_eq!(greeting.lock, ControlLock::SdtLocked);
    assert_eq!(greeting.placeholder, "DefaultPlaceholder_1");
    assert_eq!(greeting.placeholder_text, "Write the introduction.");
    assert!(greeting.rpr_xml.contains("w:b"));
    assert_eq!(greeting.extra, [r#"<w15:appearance w15:val="tags"/>"#]);
    let ranges = model.control_ranges(StoryRef::Body);
    let range = ranges.iter().find(|item| item.control.id == Some(-1201)).unwrap();
    assert_eq!(model.control_text(range), "Write the introduction.\nSecond paragraph");
    assert!(matches!(by_id(7).kind, ControlKind::Text { multi_line: true }) && !by_id(7).block);
    assert!(matches!(&by_id(8).kind, ControlKind::CheckBox { checked: true, checked_char: '☒', checked_font, .. } if checked_font == "Symbola"));
    assert_eq!(by_id(9).lock, ControlLock::ContentLocked);
    match &by_id(9).kind {
        ControlKind::DropDown { items, last_value } => {
            assert_eq!(items, &[ListItem::new("Alpha".into(), "a".into()), ListItem::new("Beta".into(), "b".into())]);
            assert_eq!(last_value, "b");
        }
        other => panic!("expected dropdown, found {other:?}"),
    }
    assert!(matches!(&by_id(10).kind, ControlKind::Date { full_date, format, .. } if full_date == "2026-10-11T00:00:00Z" && format == "d.M.yyyy"));
    assert_eq!(by_id(10).extra.len(), 1);
    assert!(matches!(by_id(11).kind, ControlKind::ComboBox { .. }));
    assert_eq!(by_id(12).kind, ControlKind::RichText);
    assert!(matches!(&by_id(13).kind, ControlKind::Gallery { list: false, gallery, unique: true, .. } if gallery == "Cover Pages"));
    assert!(matches!(&by_id(20).kind, ControlKind::RepeatingSection { title, .. } if title == "Items"));
    assert!(matches!(&by_id(21).kind, ControlKind::RepeatingSectionItem));
    assert!(matches!(&by_id(23).kind, ControlKind::Picture));
    let tables: Vec<_> = model.body.iter().filter_map(|block| block.as_table()).collect();
    assert_eq!(tables.len(), 2);
    let rows = &tables[0].rows;
    assert_eq!(rows[0].boundary.markers().open.iter().filter_map(|c| c.id).collect::<Vec<_>>(), [20, 21]);
    assert_eq!(
        [rows[0].boundary.markers().end_markers.raw(), rows[1].boundary.markers().end_markers.raw(), tables[1].boundary.markers().end_markers.raw()],
        [1, 2, 1]
    );
    assert_eq!(rows[1].cells[1].boundary.markers().open[0].id, Some(23));
    assert_eq!(tables[1].boundary.markers().open[0].tag, "grid");
    assert!(model.plain_text(StoryRef::Body).contains("Name: Ada Agree: ☒Beta11.10.2026"));
}

#[test]
fn controls_round_trip() {
    let first = read(&form()).unwrap();
    let saved = write(&first).unwrap();
    let again = read(&saved).unwrap();
    assert_eq!(controls(&first), controls(&again));
    assert_eq!(first.body.len(), again.body.len());
    assert_eq!(first.plain_text(StoryRef::Body), again.plain_text(StoryRef::Body));
    assert_eq!(first.control_ranges(StoryRef::Body), again.control_ranges(StoryRef::Body));

    let root = xml(&saved);
    let list = elements(&root);
    let properties = list[0].child("w:sdtPr").unwrap();
    let keys = properties.elements().map(|el| el.name.as_str()).collect::<Vec<_>>();
    assert_eq!(keys, ["w:rPr", "w:alias", "w:tag", "w:id", "w:lock", "w:placeholder", "w:showingPlcHdr", "w15:appearance"]);
    assert!(properties.child("w:rPr").unwrap().child("w:b").is_some());
    assert!(list[0].child("w:sdtContent").unwrap().child("w:p").is_some());
    let check = root.descendants().find(|n| n.name == "w14:checkbox").unwrap();
    assert_eq!(check.child_attr("w14:checked", "w14:val"), Some("1"));
    assert_eq!(check.child_attr("w14:checkedState", "w14:font"), Some("Symbola"));
    let date = list.iter().filter_map(|node| node.child("w:sdtPr")).find(|node| node.child("w:date").is_some()).unwrap();
    let children: Vec<_> = date.elements().map(|n| n.name.as_str()).collect();
    assert_eq!(children, ["w:id", "w:dataBinding", "w:date"]);
    assert_eq!(date.child_attr("w:dataBinding", "w:xpath"), Some("/root/when"));
    assert_eq!(date.child_attr("w:dataBinding", "w:storeItemID"), Some("{00000000-0000-0000-0000-000000000001}"));
}

#[test]
fn edited_documents_still_write_whole_controls() {
    let mut model = read(&form()).unwrap();
    let boundaries = model.control_ranges(StoryRef::Body);
    let endpoint = |id| boundaries.iter().find(|range| range.control.id == Some(id)).unwrap();
    let mut first = endpoint(-1201).end.clone();
    first.off = 3;
    let mut last = endpoint(7).start.clone();
    last.off += 4;
    model.delete_range(&first, &last).unwrap();
    let kept = controls(&model);
    for id in [-1201, 7] {
        assert!(kept.iter().any(|control| control.id == Some(id)));
    }
    assert_eq!(control_count(&read(&write(&model).unwrap()).unwrap()), kept.len());
    let end = model.body.iter_mut().rfind(|block| matches!(block.as_ref(), Block::Grid(_))).unwrap();
    let Block::Grid(table) = std::sync::Arc::make_mut(end) else { panic!("table") };
    table.boundary.edit().end_markers.set(0);
    assert!(model.has_unbalanced_controls());
    assert!(!read(&write(&model).unwrap()).unwrap().has_unbalanced_controls());
}

#[test]
fn deeply_nested_controls_are_bounded() {
    fn nested(n: i64, value: String) -> String {
        (0..n).fold(value, |child, id| sdt(id, "", &child, false))
    }
    for body in [paragraph(&nested(400, text("value"))), nested(400, paragraph(&text("value")))] {
        if let Ok(doc) = read(&package(&body)) {
            assert!(write(&doc).is_ok());
        }
    }
    let source = read(&package(&paragraph(&nested(60, text("value"))))).unwrap();
    assert_eq!(control_count(&read(&write(&source).unwrap()).unwrap()), 60);
}

#[test]
fn a_controls_run_properties_are_read_and_kept() {
    let appearance = r#"<w:rPr><w:rStyle w:val="Eingabe"/><w:sz w:val="20"/></w:rPr><w:showingPlcHdr/>"#;
    let body = paragraph(&(text("Name: ") + &sdt(11, appearance, &text("Eingabe"), false)));
    let doc = read(&package(&body)).unwrap();
    let records = control_properties(&doc, |control| control.run_props.clone());
    let style = records[0].as_ref().unwrap();
    assert_eq!((style.style.as_deref(), style.size), (Some("Eingabe"), Some(10.)));
    let root = xml(&write(&doc).unwrap());
    let run = elements(&root)[0].child("w:sdtPr").unwrap().child("w:rPr").unwrap();
    assert_eq!(run.child_attr("w:rStyle", "w:val"), Some("Eingabe"));
    assert_eq!(run.child_attr("w:sz", "w:val"), Some("20"));
}

fn entry(style: &str, field_begin: bool, field_end: bool, value: &str) -> String {
    let contents = format!("{}{}{}", if field_begin { BEGIN } else { "" }, text(value), if field_end { END } else { "" });
    line(style, &contents)
}

fn gallery(content: &str, end_properties: bool) -> String {
    sdt(-1234567, TOC_META, content, end_properties)
}

fn toc_handed_over(doc: &Document) {
    assert!(control_count(doc) == 0);
    let heading = doc.body[0].as_para().unwrap();
    assert!(heading.objects.iter().any(|item| matches!(item, InlineObject::Field { instr, .. } if instr.trim().starts_with("TOC"))));
}

fn verify_toc<F: FnMut(&Document, &El)>(source: String, count: usize, mut verify: F) {
    let mut bytes = package(&(source + &paragraph(&text("Chapter One"))));
    for _ in 0..2 {
        let doc = read(&bytes).unwrap();
        bytes = write(&doc).unwrap();
        let root = xml(&bytes);
        let wrappers = elements(&root);
        assert_eq!(wrappers.len(), count);
        assert_eq!(
            wrappers[0].child("w:sdtPr").unwrap().child("w:docPartObj").unwrap().child_attr("w:docPartGallery", "w:val"),
            Some("Table of Contents")
        );
        let body = root.child("w:body").unwrap();
        assert_eq!(body.children("w:p").last().unwrap().child("w:r").unwrap().child("w:t").unwrap().text(), "Chapter One");
        verify(&doc, &root);
    }
}

#[test]
fn toc_gallery_around_a_free_form_toc_round_trips() {
    let entries = paragraph(&format!(r#"{BEGIN}{}<w:r><w:tab/></w:r>{}"#, text("Chapter One"), text("1")));
    let contents = paragraph(&text("Contents")) + &entries + &paragraph(END);
    verify_toc(gallery(&contents, true), 1, |_, root| {
        let form = elements(root)[0];
        let pr = form.child("w:sdtPr").unwrap();
        assert_eq!(pr.child_attr("w:id", "w:val"), Some("-1234567"));
        assert!(form.child("w:sdtEndPr").is_some());
        let inside = form.child("w:sdtContent").unwrap();
        assert_eq!(inside.child("w:p").unwrap().child("w:r").unwrap().child("w:t").unwrap().text(), "Contents");
        assert!(inside.descendants().any(|node| node.name == "w:fldChar" && node.attr("w:fldCharType") == Some("end")));
    });
}

#[test]
fn toc_gallery_around_the_engine_form_goes_to_the_toc() {
    let contents =
        entry("TOCHeading", false, false, "Contents") + &entry("TOC1", true, false, "Chapter One\t1") + &entry("TOC2", false, true, "Section\t2");
    verify_toc(gallery(&contents, false), 1, |doc, _| toc_handed_over(doc));
}

#[test]
fn toc_gallery_around_a_toc_whose_heading_is_in_a_block_control_round_trips() {
    let heading = entry("TOCHeading", false, false, "Contents") + &entry("TOC1", true, false, "Chapter One\t1");
    let inner = sdt(31, "<w:richText/>", &heading, false) + &entry("TOC2", false, true, "Section\t2");
    verify_toc(gallery(&inner, false), 2, |_, root| {
        let outer = elements(root)[0];
        assert_eq!(outer.child("w:sdtPr").unwrap().child_attr("w:id", "w:val"), Some("-1234567"));
        let nested = outer.child("w:sdtContent").unwrap().child("w:sdt").unwrap();
        assert_eq!(nested.child("w:sdtPr").unwrap().child_attr("w:id", "w:val"), Some("31"));
        let title = nested.child("w:sdtContent").unwrap().child("w:p").unwrap();
        assert!(title.descendants().any(|node| node.name == "w:t" && node.text() == "Contents"));
    });
}

#[test]
fn word_toc_gallery_with_field_end_after_entries_round_trips_without_update() {
    let contents = entry("TOCHeading", false, false, "Contents")
        + &entry("TOC1", true, false, "Chapter One\t1")
        + &entry("TOC2", false, false, "Section\t2")
        + &paragraph(END);
    verify_toc(gallery(&contents, false), 1, |_, _| ());
}

#[test]
fn range_toc_without_control_stays_unwrapped_and_section_break_toc_control_hands_over() {
    let contents = entry("TOC1", true, false, "Chapter One\t1") + &entry("TOC2", false, false, "Section\t2") + &paragraph(END);
    let bare = entry("TOCHeading", false, false, "Contents") + &contents + &paragraph(&text("Chapter One"));
    let doc = read(&package(&bare)).unwrap();
    let root = xml(&write(&doc).unwrap());
    assert!(elements(&root).is_empty());

    let section = r#"<w:pPr><w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:pPr>"#;
    let wrapped = gallery(&(paragraph(section) + &contents), false) + &paragraph(&text("Chapter One"));
    let doc = read(&package(&wrapped)).unwrap();
    assert!(control_count(&doc) == 0 && doc.body[0].as_para().unwrap().section.is_some());
    let root = xml(&write(&doc).unwrap());
    let visible: String = root.descendants().filter(|node| node.name == "w:t").map(|node| node.text().into_owned()).collect();
    assert!(visible.contains("Chapter One") && visible.contains("Section"));
}
