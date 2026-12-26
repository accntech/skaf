//! Building blocks are an editable story and an independently saved package graph.
use super::{LINKS, MAIN, Package, REL, WORD};
use skaf_docs_model::{BuildingBlock, Document, Paragraph, StoryRef, para_block};
use skaf_docs_opc::{ContentTypes, Rels, rels_path};
use skaf_docs_xml::Writer;
use std::sync::Arc;

const KIND: &str = "glossaryDocument";
const INDEX: &str = "[Content_Types].xml";
const GLOSSARY: &str = "word/glossary/document.xml";
const GLOSSARY_LINKS: &str = "word/glossary/_rels/document.xml.rels";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.glossary+xml";
const STYLE_PART: &str = "word/glossary/styles.xml";
const WEB_PART: &str = "word/glossary/webSettings.xml";
const COMMENT_PART: &str = "word/glossary/comments.xml";
const AUTHOR: &str = "Casey Sample";
const DATE: &str = "2025-10-13T09:12:15Z";
const GUID: &str = "{C27D8901-5DDC-427D-98CF-7610E48EFDC8}";
const CELL: &str = r#"<w:tc><w:p><w:r><w:t>Amount</w:t></w:r></w:p></w:tc>"#;

fn glossary(entries: &str) -> String {
    format!(r#"<?xml version="1.0"?><w:glossaryDocument xmlns:w="{WORD}" xmlns:r="{REL}"><w:docParts>{entries}</w:docParts></w:glossaryDocument>"#)
}

fn entry(properties: &str, body: &str) -> String {
    format!("<w:docPart><w:docPartPr>{properties}</w:docPartPr><w:docPartBody>{body}</w:docPartBody></w:docPart>")
}

fn text_paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn named(name: &str) -> String {
    format!(r#"<w:name w:val="{name}"/>"#)
}

fn track(text: &str) -> String {
    format!(r#"<w:p><w:ins w:id="4" w:author="{AUTHOR}" w:date="{DATE}"><w:r><w:t>{text}</w:t></w:r></w:ins></w:p>"#)
}

fn fixture(xml: impl Into<Vec<u8>>, mime: &str, others: &[(&str, &str)]) -> Package {
    let mut options = vec![(GLOSSARY, mime)];
    options.extend_from_slice(others);
    let mut types = Writer::document();
    types.open("Types", &[("xmlns", "http://schemas.openxmlformats.org/package/2006/content-types")]);
    types.empty("Default", &[("Extension", "rels"), ("ContentType", "application/vnd.openxmlformats-package.relationships+xml")]);
    types.empty("Default", &[("Extension", "xml"), ("ContentType", "application/xml")]);
    for (path, mime) in options {
        types.empty("Override", &[("PartName", &format!("/{path}")), ("ContentType", mime)]);
    }
    types.close();
    let mut package = Package::new(&text_paragraph("Main story"));
    package.put(INDEX, types.into_bytes());
    package.put(GLOSSARY, xml);
    package.relations(LINKS, &[("blocks", KIND, "glossary/document.xml")]);
    package
}

fn catalogue() -> Package {
    let signature = entry(
        &format!(
            r#"{}<w:style w:val="Normal"/><w:category><w:name w:val="Letters"/><w:gallery w:val="docParts"/></w:category><w:types><w:type w:val="normal"/></w:types><w:behaviors><w:behavior w:val="content"/></w:behaviors><w:description w:val="Business closing"/><w:guid w:val="{GUID}"/>"#,
            named("Closing")
        ),
        &text_paragraph("Thank you for your time."),
    );
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="1600"/><w:gridCol w:w="1600"/></w:tblGrid><w:tr><w:tc>{}</w:tc>{CELL}</w:tr></w:tbl>"#,
        text_paragraph("Service")
    );
    let prices = entry(
        &format!(
            r#"{}<w:category><w:name w:val="Accounts"/><w:gallery w:val="autoTxt"/></w:category><w:types><w:type w:val="bbPlcHdr"/><w:type w:val="autoExp"/><w:type w:val="unknownChoice"/></w:types><w:behaviors><w:behavior w:val="p"/><w:behavior w:val="pg"/></w:behaviors>"#,
            named("Rates")
        ),
        &format!("{table}{}", text_paragraph("Tax applies.")),
    );
    let mut pkg = fixture(
        glossary(&(signature + &prices)),
        MIME,
        &[
            (STYLE_PART, "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"),
            (WEB_PART, "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml"),
        ],
    );
    pkg.put(STYLE_PART, format!(r#"<w:styles xmlns:w="{WORD}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#));
    pkg.put(WEB_PART, format!(r#"<w:webSettings xmlns:w="{WORD}"><w:optimizeForBrowser/></w:webSettings>"#));
    pkg.relations(GLOSSARY_LINKS, &[("xmlStyles", "styles", "styles.xml"), ("xmlWeb", "webSettings", "webSettings.xml")]);
    pkg
}

fn story_link(pkg: &Package) -> Option<String> {
    let rels = Rels::parse(&pkg.0[LINKS], MAIN);
    assert!(rels.all(KIND).count() <= 1);
    Some(rels.first(KIND)?.target.clone())
}

fn story_xml(pkg: &Package) -> &str {
    pkg.text(&story_link(pkg).expect("glossary relationship"))
}

fn edition(doc: &Document) -> Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(doc).unwrap()).unwrap()
}

fn titles(doc: &Document) -> Vec<&str> {
    doc.glossary.iter().map(|item| item.name.as_str()).collect()
}

fn sample() -> String {
    glossary(&entry(&named("Welcome"), &text_paragraph("Good day.")))
}

fn private_versions(doc: &Document) -> impl Iterator<Item = (bool, bool, Package)> + '_ {
    [(true, false), (false, true), (true, true)].into_iter().map(move |(identity, dates)| {
        let mut private = doc.clone();
        private.settings.remove_personal_info = identity;
        private.settings.remove_date_time = dates;
        (identity, dates, Package::save(&private))
    })
}

fn check_privacy(xml: &str, text: &str, identity: bool, dates: bool) {
    assert!(xml.contains(text), "{xml}");
    assert_eq!(xml.contains(AUTHOR), !identity);
    assert_eq!(xml.contains(DATE), !dates);
}

#[test]
fn unchanged_glossary_is_carried_byte_for_byte() {
    let input = catalogue();
    let mut doc = catalogue().open();
    doc.body.push(para_block(Paragraph::with_text("Later edit", Default::default())));
    let saved = Package::save(&doc);
    assert_eq!(story_link(&saved).as_deref(), Some(GLOSSARY));
    for path in [GLOSSARY, GLOSSARY_LINKS, STYLE_PART, WEB_PART] {
        assert_eq!(saved.0[path], input.0[path]);
    }
    let types = ContentTypes::parse(&saved.0[INDEX]);
    assert_eq!(types.of(GLOSSARY), Some(MIME));
    assert_eq!(types.of(STYLE_PART), ContentTypes::parse(&input.0[INDEX]).of(STYLE_PART));
    let reopened = saved.open();
    assert_eq!(titles(&reopened), ["Closing", "Rates"]);
    assert!(reopened.plain_text(StoryRef::Body).ends_with("Later edit"));
}

#[test]
fn glossary_entries_are_read_into_the_model() {
    let model = catalogue().open();
    assert_eq!(titles(&model), ["Closing", "Rates"]);
    let first = &model.glossary[0];
    assert_eq!(first.description, "Business closing");
    assert_eq!(first.guid, GUID);
    assert_eq!(first.style, "Normal");
    assert_eq!(first.category, "Letters");
    assert_eq!(first.gallery, "docParts");
    assert_eq!((&first.types, &first.behaviors), (&vec!["normal".to_owned()], &vec!["content".to_owned()]));
    assert_eq!(first.blocks[0].as_para().unwrap().text, "Thank you for your time.");
    let second = &model.glossary[1];
    assert_eq!(second.category, "Accounts");
    assert_eq!(second.gallery, "autoTxt");
    assert_eq!(second.types, ["bbPlcHdr", "autoExp"]);
    assert_eq!(second.behaviors, ["p", "pg"]);
    let row = &second.blocks[0].as_table().unwrap().rows[0];
    assert_eq!(row.cells.iter().map(|c| c.blocks[0].as_para().unwrap().text.as_str()).collect::<Vec<_>>(), ["Service", "Amount"]);
    assert_eq!(second.blocks[1].as_para().unwrap().text, "Tax applies.");
    assert_eq!(model.plain_text(StoryRef::Body), "Main story");
}

#[test]
fn edited_glossary_is_written_from_the_model() {
    let mut model = catalogue().open();
    model.glossary[0].name = "Formal closing".into();
    let num = Arc::make_mut(&mut model.numbering).add_list(skaf_docs_model::ListKind::Bullet);
    let mut paragraph = Paragraph::with_text("North entrance", Default::default());
    paragraph.props.numbering = Some(skaf_docs_model::props::NumRef::new(num, 0));
    model.glossary.push(BuildingBlock {
        name: "Directions".into(),
        blocks: vec![para_block(Paragraph::with_text("25 Lake Road", Default::default())), para_block(paragraph)],
        ..Default::default()
    });
    let saved = Package::save(&model);
    let path = story_link(&saved).unwrap();
    let xml = story_xml(&saved).to_owned();
    assert!(xml.contains("<w:glossaryDocument") && xml.contains("Formal closing") && xml.contains("25 Lake Road"));
    assert!(saved.0.values().all(|data| !String::from_utf8_lossy(data).contains(r#"w:val="Closing""#)));
    assert_eq!(ContentTypes::parse(&saved.0[INDEX]).of(&path), Some(MIME));
    let definitions = Rels::parse(&saved.0[&rels_path(&path)], &path);
    let numbering = saved.text(&definitions.first("numbering").unwrap().target);
    assert!(numbering.contains("w:abstractNum") && numbering.contains(&format!(r#"w:numId="{num}""#)));
    let edited = saved.open();
    assert_eq!(titles(&edited), ["Formal closing", "Rates", "Directions"]);
    for (open, before) in edited.glossary.iter().zip(&model.glossary) {
        assert_eq!((&open.style, &open.types, &open.behaviors), (&before.style, &before.types, &before.behaviors));
        assert_eq!((&open.gallery, &open.guid, &open.description), (&before.gallery, &before.guid, &before.description));
    }
    let rates = &edited.glossary[1];
    assert!(rates.blocks[0].as_table().is_some());
    assert_eq!(rates.blocks[1].as_para().unwrap().text, "Tax applies.");
    let locations = &edited.glossary[2].blocks;
    assert_eq!(locations[0].as_para().unwrap().text, "25 Lake Road");
    assert_eq!(locations[1].as_para().unwrap().text, "North entrance");
    let saved_again = Package::save(&edited);
    assert_eq!(story_link(&saved_again).as_deref(), Some(path.as_str()));
    assert_eq!(story_xml(&saved_again), xml);
}

#[test]
fn an_unchanged_glossary_follows_the_privacy_settings() {
    let xml = glossary(&entry(&named("Clause"), &track("New wording")));
    let model = fixture(xml, MIME, &[]).open();
    assert!(story_xml(&Package::save(&model)).contains(AUTHOR));
    for (identity, dates, saved) in private_versions(&model) {
        check_privacy(story_xml(&saved), "New wording", identity, dates);
    }
}

#[test]
fn a_private_save_keeps_the_glossary_entries_the_model_passed_over() {
    let body = track("Unnamed block").replace(
        "</w:p>",
        r#"<w:commentRangeStart w:id="7"/><w:r><w:t>Label</w:t></w:r><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r></w:p>"#,
    );
    let mut pkg =
        fixture(glossary(&entry("", &body)), MIME, &[(COMMENT_PART, "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml")]);
    pkg.put(COMMENT_PART, format!(r#"<other:comments xmlns:other="{WORD}"><other:comment other:id="7" other:author="{AUTHOR}" other:date="{DATE}" other:initials="CS"><other:p><other:r><other:t>Review note</other:t></other:r></other:p></other:comment></other:comments>"#));
    pkg.relations(GLOSSARY_LINKS, &[("notes", "comments", "comments.xml")]);
    let model = pkg.open();
    assert!(model.glossary.is_empty());
    for (identity, dates, saved) in private_versions(&model) {
        check_privacy(story_xml(&saved), "Unnamed block", identity, dates);
        let comments = saved.text(COMMENT_PART);
        check_privacy(comments, "Review note", identity, dates);
        assert_eq!(comments.contains(r#"other:initials="CS""#), !identity);
    }
}

mod messages {
    use std::{cell::RefCell, sync::Once};

    thread_local! {
        static WARNINGS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    }

    struct Capture;
    impl log::Log for Capture {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Warn
        }
        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                WARNINGS.with_borrow_mut(|current| {
                    if let Some(lines) = current {
                        lines.push(record.args().to_string());
                    }
                });
            }
        }
        fn flush(&self) {}
    }

    pub(super) fn during<T>(operation: impl FnOnce() -> T) -> (T, Vec<String>) {
        static ACTIVE: Once = Once::new();
        ACTIVE.call_once(|| {
            log::set_logger(&Capture).unwrap();
            log::set_max_level(log::LevelFilter::Warn);
        });
        WARNINGS.set(Some(Vec::new()));
        let outcome = operation();
        (outcome, WARNINGS.take().unwrap())
    }
}

#[test]
fn a_kept_glossary_that_cant_be_rewritten_privately_is_written_from_the_model() {
    let xml = glossary(&entry(&named("Clause"), &track("New wording")));
    let mut encoded = vec![255, 254];
    encoded.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    let mut model = fixture(encoded, MIME, &[]).open();
    assert_eq!(titles(&model), ["Clause"]);
    model.settings.remove_personal_info = true;
    let (pkg, messages) = messages::during(|| Package::save(&model));
    check_privacy(story_xml(&pkg), "New wording", true, false);
    assert_eq!(messages.iter().filter(|line| line.contains("written from its entries")).count(), 1);
}

#[test]
fn an_unchanged_glossary_whose_bytes_werent_kept_is_written_from_the_model() {
    let mut model = catalogue().open();
    assert!(model.passthrough.remove(GLOSSARY).is_some());
    let saved = Package::save(&model);
    assert!(story_xml(&saved).contains("Thank you for your time."));
    assert_eq!(titles(&saved.open()), ["Closing", "Rates"]);
}

#[test]
fn an_external_glossary_relationship_is_passed_over() {
    let expected = sample();
    let mut pkg = fixture(expected.clone(), MIME, &[]);
    pkg.relations(LINKS, &[("remote", KIND, "https://example.org/template.xml"), ("local", KIND, "glossary/document.xml")]);
    let model = pkg.open();
    assert_eq!(titles(&model), ["Welcome"]);
    assert_eq!(story_xml(&Package::save(&model)), expected);
}

#[test]
fn a_document_without_glossary_writes_none() {
    let mut with = catalogue().open();
    with.glossary.clear();
    for model in [Document::new(), with] {
        let saved = Package::save(&model);
        assert!(story_link(&saved).is_none());
        assert!(saved.0.keys().all(|key| !key.contains("glossary")));
        assert!(!saved.text(INDEX).contains("glossary"));
        assert!(saved.open().glossary.is_empty());
    }
}

#[test]
fn a_new_entry_in_a_new_document_makes_a_glossary() {
    let mut model = Document::new();
    model.glossary.push(BuildingBlock {
        name: "Thank you".into(),
        category: "Letters".into(),
        gallery: "docParts".into(),
        blocks: vec![para_block(Paragraph::with_text("With thanks", Default::default()))],
        ..Default::default()
    });
    let imported = edition(&model);
    assert_eq!(titles(&imported), ["Thank you"]);
    assert_eq!(imported.glossary[0].blocks[0].as_para().unwrap().text, "With thanks");
    assert!(imported.plain_text(StoryRef::Body).is_empty());
}

#[test]
fn hostile_glossaries_never_panic() {
    let no_body = format!("<w:docPart><w:docPartPr>{}</w:docPartPr></w:docPart>", named("Missing body"));
    let no_properties = "<w:docPart><w:docPartBody><w:p/></w:docPartBody></w:docPart>";
    let empty = entry(&named("Empty"), "");
    let nameless = entry("", &text_paragraph("Elsewhere"));
    let incomplete = glossary(&(no_body + &empty + &nameless + no_properties));
    let repeated = entry(&named("Repeated"), "<w:p/>");
    let duplicates = glossary(&repeated.repeat(2));
    let crowded = glossary(&repeated.repeat(12_000));
    let deep_table = format!("{}<w:p/>{}", "<w:tbl><w:tr><w:tc>".repeat(400), "</w:tc></w:tr></w:tbl>".repeat(400));
    let too_deep = glossary(&entry(&named("Deep"), &deep_table));
    let foreign = format!(r#"<w:document xmlns:w="{WORD}"><w:body><w:p/></w:body></w:document>"#);
    let broken = format!(r#"<w:glossaryDocument xmlns:w="{WORD}"><w:docParts><w:docPart>"#);
    for (xml, mime, expected) in [
        (incomplete, MIME, 0..=0),
        (duplicates, MIME, 2..=2),
        (crowded, MIME, 0..=10_000),
        (too_deep, MIME, 0..=1),
        (foreign, MIME, 0..=0),
        (broken, MIME, 0..=0),
        (sample(), "image/png", 0..=0),
    ] {
        let model = fixture(xml, mime, &[]).open();
        assert!(expected.contains(&model.glossary.len()));
        assert!(model.glossary.iter().all(|value| !value.name.is_empty() && !value.blocks.is_empty()));
        assert_eq!(titles(&edition(&model)), titles(&model));
    }
    for target in ["document.xml", "unknown.xml", "../../../outside.xml"] {
        let mut pkg = fixture(sample(), MIME, &[]);
        pkg.0.remove(GLOSSARY);
        pkg.relations(LINKS, &[("unavailable", KIND, target)]);
        let reopened = edition(&pkg.open());
        assert!(reopened.glossary.is_empty());
        assert_eq!(reopened.plain_text(StoryRef::Body), "Main story");
    }
    let nested = "word/glossary/other.xml";
    for series in [vec![("same", KIND, "document.xml")], vec![("nested", KIND, "other.xml"), ("main", KIND, "../document.xml")]] {
        let mut pkg = fixture(sample(), MIME, &[(nested, MIME)]);
        pkg.put(nested, glossary(&entry(&named("Different"), "<w:p/>")));
        pkg.relations(GLOSSARY_LINKS, &series);
        assert_eq!(titles(&edition(&pkg.open())), ["Welcome"]);
    }
    let mut pkg = fixture(sample(), MIME, &[]);
    pkg.relations(LINKS, &[("lead", KIND, "glossary/document.xml"), ("duplicate", KIND, "glossary/document.xml")]);
    assert_eq!(titles(&edition(&pkg.open())), ["Welcome"]);
}

#[test]
fn a_private_save_escapes_the_attribute_values_it_rewrites() {
    let properties = r#"<w:name w:val='Use "high" &amp; &lt;low&gt;'/>"#;
    let mut model = fixture(glossary(&entry(properties, &track("Instructions"))), MIME, &[]).open();
    assert_eq!(titles(&model), [r#"Use "high" & <low>"#]);
    model.settings.remove_personal_info = true;
    let private = Package::save(&model);
    assert!(!story_xml(&private).contains(AUTHOR));
    assert_eq!(titles(&private.open()), titles(&model));
}

#[test]
fn a_private_save_keeps_character_references_in_attribute_values_as_written() {
    let properties = named("Clause") + r#"<w:description w:val="north&#10;south&#9;east"/>"#;
    let mut model = fixture(glossary(&entry(&properties, &track("Compass"))), MIME, &[]).open();
    let expected = "north\nsouth\teast";
    assert_eq!(model.glossary[0].description, expected);
    model.settings.remove_personal_info = true;
    let private = Package::save(&model);
    assert!(story_xml(&private).contains("north&#10;south&#9;east"));
    assert!(!story_xml(&private).contains(AUTHOR));
    assert_eq!(private.open().glossary[0].description, expected);
}

#[test]
fn a_missing_picture_in_a_building_block_names_the_glossary_part() {
    let pic = r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="381000" cy="508000"/><wp:docPr id="3" name="Insignia"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><p:pic xmlns:p="http://schemas.openxmlformats.org/drawingml/2006/picture"><p:nvPicPr><p:cNvPr id="0" name="Illustration"/><p:cNvPicPr/></p:nvPicPr><p:blipFill><a:blip r:embed="logo"/></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="381000" cy="508000"/></a:xfrm><a:prstGeom prst="rect"/></p:spPr></p:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let mut pkg = fixture(glossary(&entry(&named("Insignia"), pic)), MIME, &[]);
    pkg.relations(GLOSSARY_LINKS, &[("logo", "image", "media/unavailable.png")]);
    let model = pkg.open();
    let missing = &model.missing_pictures.list;
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].story(), GLOSSARY);
}

#[test]
fn preserved_glossary_lists_are_independent_of_edited_body_lists() {
    const LISTS: &str = "word/glossary/numbering.xml";
    let payload = format!(
        r#"<w:numbering xmlns:w="{WORD}"><w:abstractNum w:abstractNumId="42"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum></w:numbering>"#
    );
    let xml = glossary(&entry(&named("Item"), &text_paragraph("Entry")));
    let mut package = fixture(xml, MIME, &[(LISTS, "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml")]);
    package.relations(GLOSSARY_LINKS, &[("lists", "numbering", "numbering.xml")]);
    package.put(LISTS, payload.as_bytes());
    let mut model = package.open();
    let lists = Arc::make_mut(&mut model.numbering);
    let id = lists.add_list(skaf_docs_model::ListKind::Numbered);
    lists.durable_ids.insert(id, 123);
    let saved = Package::save(&model);
    assert_eq!(saved.text(LISTS), payload);
    assert_ne!(saved.text("word/numbering.xml"), payload);
}
