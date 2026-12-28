//! Changes to one setting must not reset other settings or disconnect a data source.
use super::{LINKS, Package, REL, WORD};
use document::{Document, Zoom, ZoomFit, interop::SETTINGS_ORIG};

const PART: &str = "word/settings.xml";
const SIDECAR: &str = "word/_rels/settings.xml.rels";
const SOURCE: &str = "file:///__skaf_docs_missing_source__/letters.xlsx";
const PROOF: &str = r#"<w:proofState w:spelling="clean" w:grammar="clean"/>"#;
const VARS: &str = r#"<w:docVars><w:docVar w:name="ClauseSet" w:val="B"/></w:docVars>"#;
const IDS: &str = r#"<w:rsids><w:rsidRoot w:val="00A1B2C3"/><w:rsid w:val="00A1B2C3"/></w:rsids>"#;
const ZOOM: &str = r#"<w:zoom w:percent="120"/>"#;
const TRACK: &str = "<w:trackRevisions/>";
const MOVES: &str = "<w:doNotTrackMoves/>";

fn import(scale: &str, moves: &str) -> (Document, String) {
    let root = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n",
            r#"<w:settings xmlns:w="{}" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" xmlns:r="{}" "#,
            r#"xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" "#,
            r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="w14 w15">"#
        ),
        WORD, REL
    );
    let mut content = format!(
        r#"{root}{scale}<w:removePersonalInformation/><w:removeDateAndTime/>{PROOF}<w:mailMerge><w:mainDocumentType w:val="formLetters"/><w:dataSource r:id="letters"/></w:mailMerge>{TRACK}{moves}<w:defaultTabStop w:val="708"/><w:hyphenationZone w:val="425"/><w:characterSpacingControl w:val="doNotCompress"/><w:compat>"#
    );
    for (name, value) in [("compatibilityMode", 15), ("overrideTableStyleFontSizeAndJustification", 1), ("enableOpenTypeFeatures", 1)] {
        content.push_str(&format!(r#"<w:compatSetting w:name="{name}" w:uri="http://schemas.microsoft.com/office/word" w:val="{value}"/>"#));
    }
    content.push_str(&format!(r#"</w:compat>{VARS}{IDS}<m:mathPr><m:mathFont m:val="Cambria Math"/><m:smallFrac m:val="0"/></m:mathPr><w:themeFontLang w:val="pl-PL"/><w:decimalSymbol w:val=","/><w:listSeparator w:val=";"/><w14:docId w14:val="1A2B3C4D"/></w:settings>"#));
    let mut pkg = Package::new("<w:p><w:r><w:t>Invoice</w:t></w:r></w:p>");
    pkg.relations(LINKS, &[("prefs", "settings", "settings.xml")]);
    pkg.put(PART, content);
    pkg.relations(SIDECAR, &[("letters", "mailMergeSource", SOURCE)]);
    (pkg.open(), root)
}

fn ordered(settings: &str, tags: &[&str]) {
    let mut rest = settings;
    for &needle in tags {
        rest = rest.split_once(needle).unwrap_or_else(|| panic!("expected {needle} in {rest}")).1;
    }
}

fn stable(doc: &Document) -> Document {
    let saved = Package::save(doc);
    let text = saved.text(PART).to_owned();
    let restored = saved.open();
    assert_eq!(Package::save(&restored).text(PART), text);
    restored
}

#[test]
fn unmodelled_settings_survive_a_save_and_owned_ones_follow_the_model() {
    let (mut doc, root) = import(ZOOM, "");
    assert!(doc.settings.track_changes);
    doc.settings.track_changes = false;
    let saved = Package::save(&doc);
    let text = saved.text(PART);
    assert!(text.starts_with(&root));
    assert!(!text.contains("trackRevisions"));
    for token in [
        ZOOM,
        PROOF,
        "w:name=\"overrideTableStyleFontSizeAndJustification\"",
        "w:name=\"enableOpenTypeFeatures\"",
        VARS,
        IDS,
        r#"<m:mathFont m:val="Cambria Math"/>"#,
        r#"<m:smallFrac m:val="0"/>"#,
        r#"<w:themeFontLang w:val="pl-PL"/>"#,
        r#"<w:decimalSymbol w:val=","/>"#,
        r#"<w:listSeparator w:val=";"/>"#,
        r#"<w14:docId w14:val="1A2B3C4D"/>"#,
        "compatibilityMode",
        "removePersonalInformation",
        "removeDateAndTime",
    ] {
        assert_eq!(text.matches(token).count(), 1, "{token}");
    }
    ordered(text, &["removePersonalInformation", "defaultTabStop", "<w:compat>", IDS]);
    ordered(text, &["<m:mathFont ", "<m:brkBin ", "<m:brkBinSub ", "<m:smallFrac ", "<m:wrapIndent "]);
    let prefs = saved.xml(PART);
    let source = prefs.child("w:mailMerge").unwrap().child_attr("w:dataSource", "r:id").unwrap();
    let links = saved.xml(SIDECAR);
    let edge = links.elements().find(|e| e.attr("Id") == Some(source)).unwrap();
    assert_eq!(edge.attr("Target"), Some(SOURCE));
    assert_eq!(edge.attr("TargetMode"), Some("External"));
    assert_eq!(edge.attr("Type").unwrap(), format!("{REL}/mailMergeSource"));
    doc.settings.track_changes = true;
    ordered(Package::save(&doc).text(PART), &[PROOF, TRACK, "defaultTabStop"]);
    let mut private = stable(&doc);
    private.settings.remove_personal_info = false;
    private.settings.remove_date_time = false;
    let result = Package::save(&private);
    assert!(!result.text(PART).contains("removePersonalInformation"));
    assert!(!result.text(PART).contains("removeDateAndTime"));
}

#[test]
fn right_aligned_equation_wrap_excludes_indent() {
    let (mut doc, _) = import(ZOOM, "");
    doc.settings.math.as_mut().unwrap().continuation.at_right = true;
    let file = Package::save(&doc);
    let data = file.text(PART);
    ordered(data, &["<m:smallFrac ", "<m:wrapRight/>"]);
    assert!(!data.contains("<m:wrapIndent"));
    assert!(stable(&doc).settings.math.unwrap().continuation.at_right);
}

#[test]
fn changed_zoom_survives_merged_settings_and_reads_back_as_page_width() {
    for start in ["", ZOOM] {
        let (mut doc, root) = import(start, "");
        assert!(doc.passthrough.contains_key(SETTINGS_ORIG));
        doc.settings.zoom = Some(Zoom::new(145, Some(ZoomFit::PageWidth)));
        let file = Package::save(&doc);
        let data = file.text(PART);
        assert!(data.starts_with(&root));
        assert_eq!(data.matches("<w:zoom ").count(), 1);
        ordered(data, &[r#"<w:zoom w:val="bestFit" w:percent="145"/>"#, PROOF, VARS, IDS]);
        assert_eq!(stable(&doc).settings.zoom, doc.settings.zoom);
    }
}

#[test]
fn settings_written_by_skaf_docs_keep_no_original() {
    let opened = stable(&Document::new());
    assert!(!opened.passthrough.contains_key(SETTINGS_ORIG));
}

#[test]
fn do_not_track_moves_round_trips() {
    let (mut doc, _) = import(ZOOM, MOVES);
    assert!(!doc.settings.track_moves);
    let saved = Package::save(&doc);
    let data = saved.text(PART);
    assert_eq!(data.matches(MOVES).count(), 1);
    ordered(data, &[TRACK, MOVES, "<w:defaultTabStop", VARS]);
    doc.settings.track_moves = true;
    assert!(!Package::save(&doc).text(PART).contains("doNotTrackMoves"));
    assert!(import(ZOOM, r#"<w:doNotTrackMoves w:val="false"/>"#).0.settings.track_moves);
    let mut plain = Document::new();
    assert!(plain.settings.track_moves);
    assert!(!Package::save(&plain).text(PART).contains("doNotTrackMoves"));
    plain.settings.track_moves = false;
    let plain = Package::save(&plain);
    assert!(plain.text(PART).contains(MOVES));
    assert!(!plain.open().settings.track_moves);
}

#[test]
fn new_mail_merge_link_survives_save_and_can_be_removed() {
    let mut doc = Document::new();
    let link = docx::mail_merge::Source { target: SOURCE.into(), sheet: Some("Main `List".into()) };
    docx::mail_merge::set_source(&mut doc, Some(&link));
    let saved = Package::save(&doc);
    let settings = saved.xml(PART);
    assert_eq!(settings.attr("xmlns:r"), Some(REL));
    let merge = settings.child("w:mailMerge").unwrap();
    assert_eq!(merge.child_attr("w:mainDocumentType", "w:val"), Some("formLetters"));
    assert_eq!(merge.child_attr("w:query", "w:val"), Some("SELECT * FROM `Main ``List$`"));
    assert_eq!(merge.child_attr("w:dataType", "w:val"), Some("spreadsheet"));
    assert_eq!(merge.child("w:odso").unwrap().child_attr("w:table", "w:val"), Some("Main `List$"));
    let relation = merge.child_attr("w:dataSource", "r:id").unwrap();
    assert!(
        saved
            .xml(SIDECAR)
            .elements()
            .any(|edge| { edge.attr("Id") == Some(relation) && edge.attr("Target") == Some(SOURCE) && edge.attr("TargetMode") == Some("External") })
    );
    let mut reopened = saved.open();
    assert_eq!(docx::mail_merge::source(&reopened), Some(link));
    docx::mail_merge::set_source(&mut reopened, None);
    let cleared = Package::save(&reopened);
    assert!(cleared.xml(PART).child("w:mailMerge").is_none());
    assert!(docx::mail_merge::source(&cleared.open()).is_none());
}

#[test]
fn native_odso_source_and_unrelated_settings_survive_save() {
    let mut pkg = Package::new("<w:p><w:r><w:t>Invoice</w:t></w:r></w:p>");
    pkg.relations(LINKS, &[("prefs", "settings", "settings.xml")]);
    pkg.put(
        PART,
        format!(r#"<w:settings xmlns:w="{WORD}" xmlns:r="{REL}">{PROOF}<w:mailMerge><w:mainDocumentType w:val="formLetters"/><w:dataType w:val="native"/><w:dataSource r:id="primary"/><w:odso><w:table w:val="Main List$"/><w:src r:id="native"/><w:type w:val="native"/><w:recipientData r:id="excluded"/></w:odso></w:mailMerge></w:settings>"#),
    );
    let other = "file:///old%20data.xlsx";
    let part = "word/recipientData.xml";
    let mime = "application/vnd.ms-word.mailMergeRecipientData+xml";
    let recipients =
        format!(r#"<w:recipients xmlns:w="{WORD}"><w:recipientData><w:active w:val="0"/><w:hash w:val="52"/></w:recipientData></w:recipients>"#);
    pkg.put(part, recipients.clone());
    pkg.put("[Content_Types].xml", super::fixtures::content_types(&[], &[(part, mime)]));
    pkg.relations(
        SIDECAR,
        &[("primary", "mailMergeSource", other), ("native", "mailMergeSource", SOURCE), ("excluded", "recipientData", "recipientData.xml")],
    );
    let doc = pkg.open();
    let link = docx::mail_merge::Source { target: SOURCE.into(), sheet: Some("Main List".into()) };
    assert_eq!(docx::mail_merge::source(&doc), Some(link.clone()));
    let saved = Package::save(&doc);
    let settings = saved.xml(PART);
    let merge = settings.child("w:mailMerge").unwrap();
    let links = saved.xml(SIDECAR);
    for (id, target) in
        [(merge.child_attr("w:dataSource", "r:id").unwrap(), other), (merge.child("w:odso").unwrap().child_attr("w:src", "r:id").unwrap(), SOURCE)]
    {
        assert!(links.elements().any(|edge| edge.attr("Id") == Some(id) && edge.attr("Target") == Some(target)));
    }
    assert!(settings.child("w:proofState").is_some());
    let id = merge.child("w:odso").unwrap().child_attr("w:recipientData", "r:id").unwrap();
    assert!(links.elements().any(|edge| {
        edge.attr("Id") == Some(id)
            && edge.attr("Target") == Some("recipientData.xml")
            && edge.attr("Type").is_some_and(|kind| kind.ends_with("/recipientData"))
            && edge.attr("TargetMode").is_none()
    }));
    assert_eq!(saved.text(part), recipients);
    assert!(saved.text("[Content_Types].xml").contains(mime));
    let mut reopened = saved.open();
    assert_eq!(docx::mail_merge::source(&reopened), Some(link));
    docx::mail_merge::set_source(&mut reopened, None);
    let cleared = Package::save(&reopened);
    assert!(!cleared.0.contains_key(part));
    assert!(!cleared.0.contains_key(SIDECAR));
}

#[test]
fn query_only_file_source_reads_escaped_sheet_names() {
    let mut pkg = Package::new("<w:p><w:r><w:t>Invoice</w:t></w:r></w:p>");
    pkg.relations(LINKS, &[("prefs", "settings", "settings.xml")]);
    pkg.put(
        PART,
        format!(r#"<w:settings xmlns:w="{WORD}" xmlns:r="{REL}"><w:mailMerge><w:mainDocumentType w:val="formLetters"/><w:linkToQuery/><w:dataType w:val="textFile"/><w:query w:val="SELECT * FROM `Main ``List$`"/><w:dataSource r:id="letters"/></w:mailMerge></w:settings>"#),
    );
    pkg.relations(SIDECAR, &[("letters", "mailMergeSource", SOURCE)]);
    assert_eq!(docx::mail_merge::source(&pkg.open()).unwrap().sheet.as_deref(), Some("Main `List"));
}
