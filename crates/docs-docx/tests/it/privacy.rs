use super::border_lines::{WORD, part, tags};
use skaf_docs_model::Document;

const FIRST: &str = "Nina Avila";
const SECOND: &str = "Joao Costa";
const OWNER_MARKS: [&str; 4] = [FIRST, SECOND, "\"NA\"", "\"JC\""];
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn source(flags: &str) -> Document {
    let mark = |id, text| {
        format!(r#"<w:p><w:commentRangeStart w:id="{id}"/>{text}<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r></w:p>"#)
    };
    let revisions = format!(
        r#"<w:ins w:id="71" w:author="{FIRST}" w:date="2026-03-04T11:02:00Z"><w:r><w:t>Insert</w:t></w:r></w:ins><w:del w:id="74" w:author="{SECOND}" w:date="2026-03-05T11:02:00Z"><w:r><w:delText>Remove</w:delText></w:r></w:del>"#
    );
    let document = format!(
        r#"<w:document xmlns:w="{WORD}"><w:body>{}{}</w:body></w:document>"#,
        mark(13, "<w:r><w:t>Clause.</w:t></w:r>"),
        mark(27, &revisions)
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{WORD}"><w:comment w:id="13" w:author="{FIRST}" w:initials="NA" w:date="2026-03-03T11:02:00Z"><w:p><w:r><w:t>Review this.</w:t></w:r></w:p></w:comment><w:comment w:id="27" w:author="{SECOND}" w:initials="JC" w:date="2026-03-06T11:02:00Z"><w:p><w:r><w:t>OK.</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let core = format!(
        r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Sample agreement</dc:title><dc:creator>{FIRST}</dc:creator><cp:lastModifiedBy>{SECOND}</cp:lastModifiedBy></cp:coreProperties>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WORD}">{flags}</w:settings>"#);
    let root_rels = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="doc" Type="{REL}officeDocument" Target="word/document.xml"/><Relationship Id="core" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#
    );
    let relationships = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="comments" Type="{REL}comments" Target="comments.xml"/><Relationship Id="settings" Type="{REL}settings" Target="settings.xml"/></Relationships>"#
    );
    skaf_docs_docx::read(&crate::fixtures::zip(&[
        ("word/document.xml", document.as_bytes()),
        ("word/comments.xml", comments.as_bytes()),
        ("word/settings.xml", settings.as_bytes()),
        ("docProps/core.xml", core.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("word/_rels/document.xml.rels", relationships.as_bytes()),
    ]))
    .unwrap()
}

#[test]
fn saved_parts_honor_each_privacy_switch_without_mutating_the_open_document() {
    for (markup, hide_person, hide_date) in [
        ("<w:removePersonalInformation/><w:removeDateAndTime/>", true, true),
        ("<w:removeDateAndTime/>", false, true),
        (r#"<w:removePersonalInformation w:val="1"/>"#, true, false),
        (r#"<w:removePersonalInformation w:val="0"/><w:removeDateAndTime w:val="false"/>"#, false, false),
        ("", false, false),
    ] {
        let doc = source(markup);
        let untouched = doc.clone();
        assert_eq!((doc.settings.remove_personal_info, doc.settings.remove_date_time), (hide_person, hide_date));
        let output = skaf_docs_docx::write(&doc).unwrap();
        assert_eq!(doc, untouched);
        assert_eq!(doc.core.creator, FIRST);
        assert!(doc.comments.values().any(|entry| entry.author == SECOND && !entry.date.is_empty()));

        let mut archive = skaf_docs_archive::Archive::open(&output, skaf_docs_archive::Limits::new(10_000, 64 << 20)).unwrap();
        let names: Vec<_> = archive.names().map(|name| name.into_owned()).collect();
        let text: String =
            names.into_iter().filter_map(|name| archive.read(&name, 16 << 20).unwrap().and_then(|bytes| String::from_utf8(bytes).ok())).collect();
        for mark in OWNER_MARKS {
            assert_eq!(text.contains(mark), !hide_person, "{mark}");
        }
        assert_eq!(text.matches("w:date=").count(), if hide_date { 0 } else { 4 });
        assert_eq!(text.contains("2026-03-0"), !hide_date);
        let comments = part(&output, "word/comments.xml");
        let revisions = part(&output, "word/document.xml");
        let core = part(&output, "docProps/core.xml");
        let settings = part(&output, "word/settings.xml");
        assert!(core.contains("Sample agreement"));
        if hide_person {
            assert!(!core.contains("dc:creator") && !core.contains("cp:lastModifiedBy"));
            for comment in tags(&comments, "w:comment") {
                assert!(comment.contains(r#"w:author="Author""#) && comment.contains(r#"w:initials="A""#), "{comment}");
            }
            assert_eq!(tags(&comments, "w:comment").count(), 2);
            for tag in ["w:ins", "w:del"] {
                assert!(tags(&revisions, tag).next().unwrap().contains(r#"w:author="Author""#));
            }
        } else {
            assert!(core.contains(&format!("<dc:creator>{FIRST}</dc:creator>")));
            assert!(core.contains(&format!("<cp:lastModifiedBy>{SECOND}</cp:lastModifiedBy>")));
        }
        let personal = settings.find("<w:removePersonalInformation/>");
        let dates = settings.find("<w:removeDateAndTime/>");
        assert_eq!((personal.is_some(), dates.is_some()), (hide_person, hide_date));
        if let Some((personal, dates)) = personal.zip(dates) {
            assert!(settings.find("<w:zoom").unwrap() < personal && personal < dates);
        }
        let reopened = skaf_docs_docx::read(&output).unwrap();
        assert_eq!((reopened.settings.remove_personal_info, reopened.settings.remove_date_time), (hide_person, hide_date));
    }
}
