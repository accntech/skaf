//! End-to-end tests for package metadata and relationships through a DOCX save.

use std::collections::BTreeMap;
use std::sync::Arc;

use archive::{Archive, Limits};
use document::{Comment, Document, Paragraph, Part, PartKind, StoryRef, para_block};
use opc::{PackageOut, RelsOut};
use xml_tree::{El, Writer, parse};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
const CID: &str = "http://schemas.microsoft.com/office/word/2016/wordml/cid";
const CEX: &str = "http://schemas.microsoft.com/office/word/2018/wordml/cex";
const MAIN: &str = "word/document.xml";
const MAIN_RELS: &str = "word/_rels/document.xml.rels";
const MAIN_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const UNKNOWN: &str = "urn:skaf-fixture:relationships/manifest-note";

struct Fixture {
    package: PackageOut,
    document: RelsOut,
    root: RelsOut,
}

impl Fixture {
    fn new() -> Self {
        let mut root = RelsOut::default();
        root.add("officeDocument", MAIN, false);
        Self { package: PackageOut::default(), document: RelsOut::default(), root }
    }

    fn document_part(&mut self, target: &str, kind: &str, mime: &str, contents: impl Into<Vec<u8>>) -> String {
        self.package.xml_part(&format!("word/{target}"), mime, contents.into());
        if kind == UNKNOWN { archived_attachment(&mut self.document, target) } else { self.document.add(kind, target, false) }
    }

    fn finish(mut self, body: &str) -> Vec<u8> {
        let content = format!("<w:document xmlns:w=\"{W}\" xmlns:r=\"{R}\"><w:body>{body}</w:body></w:document>");
        self.package.xml_part(MAIN, MAIN_MIME, content.into_bytes());
        self.package.rels("", &self.root);
        self.package.rels(MAIN, &self.document);
        self.package.finish().unwrap()
    }

    fn read(self, body: &str) -> Document {
        docx::read(&self.finish(body)).unwrap()
    }
}

fn archived_attachment(relationships: &mut RelsOut, target: &str) -> String {
    let id = relationships.add_new("manifest-note", target, false);
    relationships.items.last_mut().unwrap().ty = UNKNOWN.into();
    id
}

type Files = BTreeMap<String, Vec<u8>>;

fn parts(bytes: &[u8]) -> Files {
    let mut archive = Archive::open(bytes, Limits::new(10_000, 64 << 20)).unwrap();
    let names: Vec<_> = archive.names().map(|name| name.into_owned()).collect();
    let mut files = BTreeMap::new();
    for name in names {
        assert!(!files.contains_key(&name), "duplicate package entry {name}");
        let data = archive.read(&name, 16 << 20).unwrap().unwrap();
        files.insert(name, data);
    }
    files
}

fn save(document: &Document) -> Vec<u8> {
    docx::write(document).expect("document save")
}

fn xml(files: &Files, path: &str) -> El {
    parse(files.get(path).unwrap_or_else(|| panic!("missing part {path}"))).unwrap()
}

fn relationship_count(rels: &El, kind: &str) -> usize {
    rels.children("Relationship").filter(|node| node.attr("Type").is_some_and(|value| value.rsplit('/').next() == Some(kind))).count()
}

fn relationship_target<'a>(rels: &'a El, kind: &str) -> &'a str {
    rels.children("Relationship")
        .find(|node| node.attr("Type").is_some_and(|value| value.rsplit('/').next() == Some(kind)))
        .and_then(|node| node.attr("Target"))
        .unwrap_or_else(|| panic!("missing relationship {kind}"))
}

fn word_xml(name: &str, payload: &str) -> Vec<u8> {
    format!("<{name} xmlns:w=\"{W}\">{payload}</{name}>").into_bytes()
}

const SAMPLE_BODY: &str = "<w:p><w:r><w:t>Archive note</w:t></w:r></w:p>";

#[test]
fn unmodelled_parts_are_carried_with_relationships_and_content_types() {
    let mut fixture = Fixture::new();
    let opaque_parts = [
        (
            "webSettings.xml",
            "webSettings",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml",
            word_xml("w:webSettings", "<w:frameset/><w:allowPNG/>"),
        ),
        (
            "stylesWithEffects.xml",
            "http://schemas.microsoft.com/office/2007/relationships/stylesWithEffects",
            "application/vnd.ms-word.stylesWithEffects+xml",
            word_xml("w:styles", r#"<w:style w:type="character" w:styleId="WebNote"/>"#),
        ),
        (
            "people.xml",
            "http://schemas.microsoft.com/office/2011/relationships/people",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.people+xml",
            format!(r#"<w15:people xmlns:w15="{W15}"><w15:person w15:author="Mira"/></w15:people>"#).into_bytes(),
        ),
        ("attachment.xml", UNKNOWN, "application/vnd.example.attachment+xml", b"<memo status='reviewed'/>".to_vec()),
    ];
    for (name, relation, mime, data) in opaque_parts {
        fixture.document_part(name, relation, mime, data);
    }
    const THUMB: &str = "docProps/page.jpeg";
    const PANES: &str = "word/webextensions/panel.xml";
    const EXTENSION: &str = "word/webextensions/office-tool.xml";
    const PANEL_MIME: &str = "application/vnd.ms-office.webextensiontaskpanes+xml";
    const EXTENSION_MIME: &str = "application/vnd.ms-office.webextension+xml";
    fixture.root.add("http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail", THUMB, false);
    fixture.root.add("http://schemas.microsoft.com/office/2011/relationships/webextensiontaskpanes", PANES, false);
    fixture.package.binary(THUMB, "image/jpeg", vec![0xff, 0xd8, 0xff, 0xd9]);
    let mut pane_rels = RelsOut::default();
    let id = pane_rels.add("http://schemas.microsoft.com/office/2011/relationships/webextension", "office-tool.xml", false);
    let panes = format!(
        r#"<taskpanes xmlns="http://schemas.microsoft.com/office/webextensions/taskpanes/2010/11" xmlns:r="{R}"><taskpane dockstate="left"><webextensionref r:id="{id}"/></taskpane></taskpanes>"#
    );
    fixture.package.xml_part(PANES, PANEL_MIME, panes.into_bytes());
    fixture.package.rels(PANES, &pane_rels);
    fixture.package.xml_part(
        EXTENSION,
        EXTENSION_MIME,
        br#"<webextension xmlns="http://schemas.microsoft.com/office/webextensions/webextension/2010/11" id="{00000000-0000-0000-0000-000000000073}"/>"#.to_vec(),
    );

    let input = fixture.finish(SAMPLE_BODY);
    let originals = parts(&input);
    let mut current = input;
    for _ in 0..2 {
        let document = docx::read(&current).unwrap();
        assert_eq!(document.plain_text(StoryRef::Body).trim(), "Archive note");
        current = save(&document);
        let files = parts(&current);
        let rels = xml(&files, MAIN_RELS);
        let manifest = xml(&files, "[Content_Types].xml");
        for (path, mime) in [
            ("word/webSettings.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml"),
            ("word/stylesWithEffects.xml", "application/vnd.ms-word.stylesWithEffects+xml"),
            ("word/people.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.people+xml"),
            ("word/attachment.xml", "application/vnd.example.attachment+xml"),
            (THUMB, "image/jpeg"),
            (PANES, PANEL_MIME),
            (EXTENSION, EXTENSION_MIME),
        ] {
            assert_eq!(files.get(path), originals.get(path), "{path}");
            let absolute = format!("/{path}");
            let override_node = manifest.children("Override").find(|node| node.attr("PartName") == Some(&absolute)).unwrap();
            assert_eq!(override_node.attr("ContentType"), Some(mime), "{path}");
        }
        for kind in ["webSettings", "stylesWithEffects", "people", "manifest-note"] {
            assert_eq!(relationship_count(&rels, kind), 1, "{kind}");
        }
        let root_rels = xml(&files, "_rels/.rels");
        assert_eq!(relationship_target(&root_rels, "thumbnail"), THUMB);
        assert_eq!(relationship_target(&root_rels, "webextensiontaskpanes"), PANES);
        let nested_rels = xml(&files, "word/webextensions/_rels/panel.xml.rels");
        assert_eq!(relationship_target(&nested_rels, "webextension"), "office-tool.xml");
    }
}

#[test]
fn parts_the_writer_owns_or_the_body_refers_to_are_not_carried() {
    let mut fixture = Fixture::new();
    fixture.document_part("alternate-styles.xml", "styles", "application/xml", word_xml("w:styles", ""));
    let id = fixture.document_part("active-note.xml", UNKNOWN, "application/xml", b"<note/>".to_vec());
    let body = format!("<w:p><w:r><w:t>Attached</w:t></w:r><w:unknownReference r:id=\"{id}\"/></w:p>");
    let files = parts(&save(&fixture.read(&body)));
    for name in ["word/alternate-styles.xml", "word/active-note.xml"] {
        assert!(!files.contains_key(name), "{name}");
    }
    let relationships = xml(&files, MAIN_RELS);
    assert_eq!(relationship_count(&relationships, "styles"), 1);
    assert_eq!(relationship_count(&relationships, "manifest-note"), 0);
}

const REFERENCE_STYLE: &str = "KommentarVerweis";
const FIRST_DURABLE_ID: &str = "690C4129";
const SECOND_DURABLE_ID: &str = "5F47AB02";
const THREAD: [(u32, &str, &str, &str, &str, &str); 2] = [
    (7, "91C942DD", "Mira", "Can you review this?", "2031-07-11T12:05:00", "2031-07-11T08:05:00Z"),
    (18, "86E314A0", "Dan", "Reviewed.", "2031-07-12T12:20:00", "2031-07-12T08:20:00Z"),
];

fn comment_fixture(with_ids: bool) -> Document {
    let mut fixture = Fixture::new();
    let mut comments = Writer::document();
    comments.open("w:comments", &[("xmlns:w", W), ("xmlns:w14", W14)]);
    let mut extended = Writer::document();
    extended.open("w15:commentsEx", &[("xmlns:w15", W15)]);
    let mut body = String::from("<w:p>");
    for (id, paragraph, author, text, date, _) in THREAD {
        comments.tag("w:comment").attr("w:id", id).attr("w:author", author).attr("w:date", date).open();
        comments.open("w:p", &[("w14:paraId", paragraph)]);
        comments.open("w:r", &[]);
        comments.tag("w:t").text(text);
        comments.close();
        comments.close();
        comments.close();
        let comment_ex = extended.tag("w15:commentEx").attr("w15:paraId", paragraph).attr("w15:done", "0");
        if id == THREAD[0].0 {
            comment_ex.empty();
        } else {
            comment_ex.attr("w15:paraIdParent", THREAD[0].1).empty();
        }
        body.push_str(&format!("<w:commentRangeStart w:id=\"{id}\"/>"));
    }
    body.push_str("<w:r><w:t>Draft note</w:t></w:r>");
    for (id, ..) in THREAD {
        body.push_str(&format!(
            r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:rPr><w:rStyle w:val="{REFERENCE_STYLE}"/></w:rPr><w:commentReference w:id="{id}"/></w:r>"#
        ));
    }
    body.push_str("</w:p>");
    comments.close();
    extended.close();
    fixture.document_part("comments.xml", "comments", "application/xml", comments.into_bytes());
    fixture.document_part(
        "commentsExtended.xml",
        "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
        "application/xml",
        extended.into_bytes(),
    );
    let styles = format!(
        r#"<w:style w:type="character" w:styleId="{REFERENCE_STYLE}"><w:name w:val="annotation reference"/><w:rPr><w:sz w:val="18"/></w:rPr></w:style>"#
    );
    fixture.document_part("styles.xml", "styles", "application/xml", word_xml("w:styles", &styles));
    if with_ids {
        let mut ids = Writer::document();
        let mut dates = Writer::document();
        ids.open("w16cid:commentsIds", &[("xmlns:w16cid", CID)]);
        dates.open("w16cex:commentsExtensible", &[("xmlns:w16cex", CEX)]);
        for ((_, para, _, _, _, date), durable) in THREAD.into_iter().zip([FIRST_DURABLE_ID, SECOND_DURABLE_ID]) {
            ids.empty("w16cid:commentId", &[("w16cid:paraId", para), ("w16cid:durableId", durable)]);
            dates.empty("w16cex:commentExtensible", &[("w16cex:durableId", durable), ("w16cex:dateUtc", date)]);
        }
        ids.close();
        dates.close();
        fixture.document_part(
            "commentsIds.xml",
            "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds",
            "application/xml",
            ids.into_bytes(),
        );
        fixture.document_part(
            "commentsExtensible.xml",
            "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible",
            "application/xml",
            dates.into_bytes(),
        );
    }
    fixture.read(&body)
}

fn durable_ids(files: &Files) -> Vec<(String, String)> {
    xml(files, "word/commentsIds.xml")
        .children("w16cid:commentId")
        .map(|node| (node.attr("w16cid:paraId").unwrap().into(), node.attr("w16cid:durableId").unwrap().into()))
        .collect()
}

fn utc_dates(files: &Files) -> Vec<(String, String)> {
    xml(files, "word/commentsExtensible.xml")
        .children("w16cex:commentExtensible")
        .map(|node| (node.attr("w16cex:durableId").unwrap().into(), node.attr("w16cex:dateUtc").unwrap_or_default().into()))
        .collect()
}

#[test]
fn comment_durable_ids_and_utc_dates_survive_and_match_the_written_paragraph_ids() {
    let document = comment_fixture(true);
    let saved = save(&document);
    let files = parts(&saved);
    let manifest = xml(&files, "[Content_Types].xml");
    for name in ["commentsExtended", "commentsIds", "commentsExtensible"] {
        let path = format!("/word/{name}.xml");
        let mime = format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{name}+xml");
        let entry = manifest.children("Override").find(|node| node.attr("PartName") == Some(path.as_str())).unwrap();
        assert_eq!(entry.attr("ContentType"), Some(mime.as_str()), "{path}");
    }
    let pairs = durable_ids(&files);
    let model_keys = |doc: &Document| doc.comments.values().map(|c| (c.durable_id.clone().unwrap(), c.date_utc.clone().unwrap())).collect::<Vec<_>>();
    let expected = vec![(FIRST_DURABLE_ID.into(), THREAD[0].5.into()), (SECOND_DURABLE_ID.into(), THREAD[1].5.into())];
    assert_eq!(model_keys(&document), expected);
    assert_eq!(utc_dates(&files), expected);
    let comments = xml(&files, "word/comments.xml");
    for ((comment, (para, durable)), (name, expected_durable)) in
        comments.children("w:comment").zip(&pairs).zip(THREAD.map(|row| row.2).into_iter().zip([FIRST_DURABLE_ID, SECOND_DURABLE_ID]))
    {
        assert_eq!(comment.attr("w:author"), Some(name));
        assert_eq!(comment.child_attr("w:p", "w14:paraId"), Some(para.as_str()));
        assert_eq!(durable, expected_durable);
    }
    assert_eq!(pairs.len(), THREAD.len());
    assert_eq!(comments.children("w:comment").count(), THREAD.len());
    let relationships = xml(&files, MAIN_RELS);
    assert_eq!(relationship_count(&relationships, "commentsIds"), 1);
    assert_eq!(relationship_count(&relationships, "commentsExtensible"), 1);
    let restored = docx::read(&saved).unwrap();
    assert_eq!(model_keys(&restored), expected);
}

#[test]
fn comments_without_durable_ids_get_unique_ones() {
    let document = comment_fixture(false);
    assert!(document.comments.values().all(|comment| comment.durable_id.is_none()));
    let files = parts(&save(&document));
    let ids = durable_ids(&files);
    assert_eq!(ids.len(), THREAD.len());
    assert_ne!(ids[0].1, ids[1].1);
    for (_, durable) in ids {
        assert!((1..0x7FFF_FFFF).contains(&u32::from_str_radix(&durable, 16).unwrap()), "{durable}");
    }
    assert!(utc_dates(&files).iter().all(|(_, date)| date.is_empty()));
}

#[test]
fn a_local_date_with_a_z_is_not_saved_as_utc() {
    let mut document = comment_fixture(false);
    for comment in document.comments.values_mut() {
        comment.date.push('Z');
    }
    let saved = save(&document);
    assert!(utc_dates(&parts(&saved)).iter().all(|(_, date)| date.is_empty()));
    let restored = docx::read(&saved).unwrap();
    assert_eq!(restored.comments.len(), THREAD.len());
    for (comment, (_, _, _, _, date, _)) in restored.comments.values().zip(THREAD) {
        assert_eq!(comment.date, format!("{date}Z"));
        assert!(comment.date_utc.is_none());
    }
}

#[test]
fn comment_references_use_the_documents_annotation_reference_style() {
    let mut document = comment_fixture(true);
    for style in [REFERENCE_STYLE, "CommentReference"] {
        let body = xml(&parts(&save(&document)), MAIN);
        let para = body.child("w:body").unwrap().child("w:p").unwrap();
        let refs: Vec<_> = para.children("w:r").filter(|run| run.child("w:commentReference").is_some()).collect();
        assert_eq!(refs.len(), THREAD.len());
        for run in refs {
            assert_eq!(run.child("w:rPr").unwrap().child_attr("w:rStyle", "w:val"), Some(style));
        }
        Arc::make_mut(&mut document.styles).styles.retain(|style| !style.name.eq_ignore_ascii_case("annotation reference"));
    }
}

#[test]
fn localized_default_styles_keep_their_default_flag() {
    let mut fixture = Fixture::new();
    let mut styles = Writer::document();
    styles.open("w:styles", &[("xmlns:w", W)]);
    styles.open("w:latentStyles", &[("w:defUIPriority", "99"), ("w:count", "300")]);
    styles.empty("w:lsdException", &[("w:name", "heading 2"), ("w:uiPriority", "12"), ("w:qFormat", "1")]);
    styles.close();
    let defaults = [
        ("paragraph", "Standardtext", "Normal"),
        ("character", "Absatzschrift", "Default Paragraph Font"),
        ("table", "Basistabelle", "Normal Table"),
        ("numbering", "OhneListe", "No List"),
    ];
    for (kind, id, name) in defaults {
        styles.open("w:style", &[("w:type", kind), ("w:styleId", id), ("w:default", "1")]);
        styles.empty("w:name", &[("w:val", name)]);
        styles.close();
    }
    styles.close();
    fixture.document_part("styles.xml", "styles", "application/xml", styles.into_bytes());

    let output = xml(&parts(&save(&fixture.read(SAMPLE_BODY))), "word/styles.xml");
    let serialized: Vec<_> = output.children("w:style").filter(|style| style.attr("w:default") == Some("1")).collect();
    assert_eq!(serialized.len(), defaults.len());
    for (kind, input_id, name) in defaults {
        let output_id = if kind == "paragraph" { "Normal" } else { input_id };
        let style = serialized.iter().find(|style| style.attr("w:type") == Some(kind) && style.attr("w:styleId") == Some(output_id)).unwrap();
        assert_eq!(style.child_attr("w:name", "w:val"), Some(name), "{input_id}");
    }
    let mut ordered = output.elements().filter(|node| node.name == "w:latentStyles" || node.name == "w:style");
    let latent = ordered.next().unwrap();
    assert_eq!(latent.name, "w:latentStyles");
    let exception = latent.child("w:lsdException").unwrap();
    assert_eq!(exception.attr("w:name"), Some("heading 2"));
    assert_eq!(exception.attr("w:uiPriority"), Some("12"));
    assert_eq!(exception.attr("w:qFormat"), Some("1"));

    let fresh = xml(&parts(&save(&Document::new())), "word/styles.xml");
    assert!(fresh.children("w:style").any(|node| node.attr("w:styleId") == Some("Normal") && node.attr("w:default") == Some("1")));
}

#[test]
fn list_identities_survive_and_a_copied_definition_gets_none() {
    const ID: &str = "5E98B681";
    const TEMPLATE: &str = "24C350E2";
    let mut fixture = Fixture::new();
    let numbering = format!(
        r#"<w:abstractNum w:abstractNumId="33"><w:nsid w:val="{ID}"/><w:multiLevelType w:val="hybridMultilevel"/><w:tmpl w:val="{TEMPLATE}"/><w:lvl w:ilvl="0"><w:start w:val="4"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="(%1)"/></w:lvl></w:abstractNum><w:num w:numId="19"><w:abstractNumId w:val="33"/></w:num>"#
    );
    fixture.document_part("numbering.xml", "numbering", "application/xml", word_xml("w:numbering", &numbering));
    let mut document = fixture.read(concat!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="19"/></w:numPr></w:pPr>"#,
        "<w:r><w:t>Index entry</w:t></w:r></w:p>"
    ));
    let read_numbering = |doc: &Document| xml(&parts(&save(doc)), "word/numbering.xml");
    let initial = read_numbering(&document);
    let definition = initial.child("w:abstractNum").unwrap();
    let keys: Vec<_> = definition
        .elements()
        .filter(|node| matches!(node.name.as_str(), "w:nsid" | "w:multiLevelType" | "w:tmpl" | "w:lvl"))
        .map(|node| node.name.as_str())
        .collect();
    assert_eq!(keys, ["w:nsid", "w:multiLevelType", "w:tmpl", "w:lvl"]);
    assert_eq!(definition.child_attr("w:nsid", "w:val"), Some(ID));
    assert_eq!(definition.child_attr("w:multiLevelType", "w:val"), Some("hybridMultilevel"));
    assert_eq!(definition.child_attr("w:tmpl", "w:val"), Some(TEMPLATE));
    assert_eq!(definition.child("w:lvl").unwrap().child_attr("w:start", "w:val"), Some("4"));

    let mut copy = document.numbering.abstracts[0].clone();
    copy.id = 62;
    Arc::make_mut(&mut document.numbering).abstracts.push(copy);
    let output = read_numbering(&document);
    let definitions: Vec<_> = output.children("w:abstractNum").collect();
    assert_eq!(definitions.len(), 2);
    assert_eq!(definitions.iter().filter(|node| node.child_attr("w:nsid", "w:val") == Some(ID)).count(), 1);
}

#[test]
fn extended_properties_are_kept_without_words_counts_and_personal_ones_follow_the_privacy_setting() {
    const APP: &str = "docProps/app.xml";
    let entries = [
        ("Template", "Invoices.dotm"),
        ("TotalTime", "81"),
        ("Pages", "57"),
        ("Words", "95700"),
        ("Characters", "340560"),
        ("Lines", "1399"),
        ("Paragraphs", "789"),
        ("Application", "Source Editor"),
        ("DocSecurity", "0"),
        ("Manager", "Lopez"),
        ("Company", "Lingfield Press"),
        ("HyperlinkBase", "https://example.invalid/invoices/"),
        ("AppVersion", "15.6000"),
    ];
    for private in [false, true] {
        let mut fixture = Fixture::new();
        let mut registration = Writer::document();
        registration.open("Properties", &[("xmlns", "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties")]);
        for (name, value) in entries {
            registration.tag(name).text(value);
        }
        registration.close();
        fixture.root.add("extended-properties", APP, false);
        fixture.package.xml_part(APP, "application/vnd.openxmlformats-officedocument.extended-properties+xml", registration.into_bytes());
        if private {
            fixture.document_part(
                "settings.xml",
                "settings",
                "application/xml",
                word_xml("w:settings", "<w:removePersonalInformation/><w:removeDateAndTime/>"),
            );
        }
        let properties = xml(&parts(&save(&fixture.read(SAMPLE_BODY))), APP);
        assert_eq!(properties.child_text("Application").as_deref(), Some("Skaf Docs"));
        assert_eq!(properties.child_text("Template").as_deref(), Some("Invoices.dotm"));
        assert_eq!(properties.child_text("HyperlinkBase").as_deref(), Some("https://example.invalid/invoices/"));
        assert_eq!(properties.child_text("Manager").as_deref(), (!private).then_some("Lopez"));
        assert_eq!(properties.child_text("Company").as_deref(), (!private).then_some("Lingfield Press"));
        for key in ["TotalTime", "Pages", "Words", "Characters", "Lines", "Paragraphs", "AppVersion"] {
            assert!(properties.child(key).is_none(), "{key}");
        }
    }
}

fn path_variant(path: &str, mask: usize) -> String {
    let mut bits = mask;
    path.bytes()
        .map(|byte| {
            if byte.is_ascii_alphabetic() {
                let letter = if bits & 1 == 1 { byte.to_ascii_uppercase() } else { byte.to_ascii_lowercase() };
                bits >>= 1;
                letter
            } else {
                byte
            }
        })
        .map(char::from)
        .collect()
}

#[test]
fn a_part_reached_under_many_spellings_is_kept_and_written_once() {
    const DRAW: &str = "http://schemas.openxmlformats.org/drawingml/2006/";
    const PIXEL_PATH: &str = "media/proof-chart.png";
    const NOTE_PATH: &str = "release-note.xml";
    let mut fixture = Fixture::new();
    let mut body = String::new();
    use std::fmt::Write as _;
    for index in 0..64 {
        let picture = fixture.document.add_new("image", &path_variant(PIXEL_PATH, index), false);
        archived_attachment(&mut fixture.document, &path_variant(NOTE_PATH, index));
        write!(
            body,
            r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="{DRAW}wordprocessingDrawing" xmlns:a="{DRAW}main" xmlns:pic="{DRAW}picture"><wp:extent cx="19050" cy="19050"/><wp:docPr id="{}" name="Proof image"/><a:graphic><a:graphicData uri="{DRAW}picture"><pic:pic><pic:blipFill><a:blip r:embed="{picture}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,
            index + 1,
        ).unwrap();
    }
    let mut noise = 19u32;
    let bitmap = image::RgbImage::from_fn(152, 149, |_, _| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [red, green, blue, _] = noise.to_be_bytes();
        image::Rgb([red, green, blue])
    });
    let pixels = units::picture::encode_format(&image::DynamicImage::ImageRgb8(bitmap), image::ImageFormat::Png).unwrap();
    let note = format!("<release-note>{}</release-note>", "check layout".repeat(5_600));
    fixture.package.binary(&format!("word/{PIXEL_PATH}"), "image/png", pixels.clone());
    fixture.package.xml_part(&format!("word/{NOTE_PATH}"), "application/xml", note.as_bytes().to_vec());
    let document = fixture.read(&body);
    assert_eq!(document.media.len(), 1);
    let files = parts(&save(&document));
    let carried: Vec<_> = files.iter().filter(|(name, _)| name.eq_ignore_ascii_case(&format!("word/{NOTE_PATH}"))).collect();
    assert_eq!(carried.len(), 1);
    assert_eq!(carried[0].1, note.as_bytes());
    let media: Vec<_> = files.iter().filter(|(name, _)| name.starts_with("word/media/")).collect();
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].1, &pixels);
    let unpacked_size = files.values().map(Vec::len).sum::<usize>();
    assert!(unpacked_size < 256 * 1024, "{unpacked_size} bytes");
}

#[test]
fn embedded_fonts_load_and_save_when_the_package_spells_the_font_table_in_capitals() {
    let mut fixture = Fixture::new();
    let mut fonts = RelsOut::default();
    let regular = fonts.add("font", "fonts/proof.odttf", false);
    let table = format!(r#"<w:fonts xmlns:w="{W}" xmlns:r="{R}"><w:font w:name="Pine Sans"><w:embedRegular r:id="{regular}"/></w:font></w:fonts>"#);
    let raw_font: Vec<u8> = (0u32..4096).map(|index| index.rotate_left(12).wrapping_mul(0x9752_4301).rotate_right(12) as u8).collect();
    fixture.document.add("fontTable", "fontTable.xml", false);
    fixture.package.xml_part("WORD/FONTTABLE.XML", "application/xml", table.into_bytes());
    fixture.package.raw("WORD/_RELS/FONTTABLE.XML.RELS", fonts.to_xml());
    fixture.package.binary("WORD/FONTS/PROOF.ODTTF", "application/vnd.openxmlformats-officedocument.obfuscatedFont", raw_font.clone());
    let document = fixture.read(SAMPLE_BODY);
    let saved = save(&document);
    let files = parts(&saved);
    assert_eq!(files.keys().filter(|name| name.eq_ignore_ascii_case("word/fontTable.xml")).count(), 1);
    let reopened = docx::read(&saved).unwrap();
    for doc in [&document, &reopened] {
        let fonts = docx::embedded_fonts(doc);
        assert_eq!(fonts.len(), 1);
        assert_eq!(fonts[0].name, "Pine Sans");
        assert_eq!(fonts[0].data, raw_font);
    }
}

#[test]
fn comment_ids_keep_sparse_threads_reservations_and_missing_parts() {
    let mut document = Document::from_text("Release decisions");
    const FIRST: u32 = 104;
    const SECOND: u32 = 152;
    const ORPHAN: u32 = 348;
    const ROOT: u32 = 735;
    const OMITTED: u32 = 964;
    const LAST: u32 = u32::MAX;
    for (id, parent, durable_id, resolved, text) in [
        (FIRST, Some(ROOT), None, false, Some("Review layout")),
        (SECOND, Some(ROOT), Some("6f20d971"), true, Some("Update caption")),
        (ORPHAN, Some(OMITTED), Some("6F20D971"), false, Some("Remember alt text")),
        (ROOT, None, Some("10000001"), true, Some("Publish notes")),
        (OMITTED, None, Some("10000002"), false, None),
        (LAST, Some(FIRST), Some("not-an-id"), false, Some("Acknowledge revision")),
    ] {
        if let Some(text) = text {
            document
                .parts
                .insert(id, Part::new(PartKind::Comment, vec![para_block(Paragraph::with_text(text, Default::default()))], Default::default()));
        }
        document.comments.insert(id, Comment { part: id, parent, resolved, durable_id: durable_id.map(str::to_owned), ..Default::default() });
    }
    let saved = save(&document);
    let files = parts(&saved);
    let pairs = durable_ids(&files);
    assert_eq!(pairs.iter().map(|(_, value)| value.as_str()).collect::<Vec<_>>(), ["10000003", "6F20D971", "10000004", "10000001", "10000005"]);

    let serialized = xml(&files, "word/commentsExtended.xml");
    let threads: Vec<_> = serialized.children("w15:commentEx").collect();
    assert_eq!(threads.len(), pairs.len());
    for (index, (parent, resolved)) in [(Some(3), "0"), (Some(3), "1"), (None, "0"), (None, "1"), (Some(0), "0")].into_iter().enumerate() {
        assert_eq!(threads[index].attr("w15:paraId"), Some(pairs[index].0.as_str()));
        assert_eq!(threads[index].attr("w15:paraIdParent"), parent.map(|parent| pairs[parent].0.as_str()));
        assert_eq!(threads[index].attr("w15:done"), Some(resolved));
    }

    let reopened = docx::read(&saved).unwrap();
    let find = |text: &str| reopened.comments.iter().find(|(_, comment)| reopened.plain_text(StoryRef::part(comment.part)).trim() == text).unwrap();
    let (&root, _) = find("Publish notes");
    let (&first, first_comment) = find("Review layout");
    let (_, second) = find("Update caption");
    assert_eq!(first_comment.parent, Some(root));
    assert_eq!(second.parent, Some(root));
    assert!(second.resolved);
    assert_eq!(find("Remember alt text").1.parent, None);
    assert_eq!(find("Acknowledge revision").1.parent, Some(first));
}
