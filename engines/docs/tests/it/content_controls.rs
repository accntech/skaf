//! Completing a form applies the control's formatting to its new value.
use serde_json::{Value, json};
use skaf_docs_engine::{
    Session,
    io::{open_bytes, save_bytes},
};
use skaf_docs_model::{CharProps, Document, StoryRef};

const NAME: &str = "formatting.docx";
const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const OFFICE_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const ZIP_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

struct Choice {
    tag: &'static str,
    kind: &'static str,
    command: &'static str,
    entered: Value,
}

impl Choice {
    fn paragraph(&self) -> String {
        const BLUE: &str = concat!(
            r#"<w:rPr><w:rFonts w:ascii="Source Serif 4" w:hAnsi="Source Serif 4"/>"#,
            r#"<w:color w:val="1F4E79"/><w:sz w:val="28"/></w:rPr>"#
        );
        const GRAY: &str = concat!(
            r#"<w:rPr><w:rStyle w:val="PlaceholderText"/><w:color w:val="808080"/>"#,
            r#"<w:bdr w:val="single" w:sz="4" w:space="0" w:color="808080"/></w:rPr>"#
        );
        format!(
            r#"<w:p><w:sdt><w:sdtPr>{BLUE}<w:tag w:val="{}"/><w:showingPlcHdr/>{}</w:sdtPr><w:sdtContent><w:r>{GRAY}<w:t>Pick a value.</w:t></w:r></w:sdtContent></w:sdt></w:p>"#,
            self.tag, self.kind,
        )
    }

    fn properties(&self, document: &Document) -> (CharProps, CharProps) {
        let item = document.control_ranges(StoryRef::Body).into_iter().find(|item| item.control.tag == self.tag).expect(self.tag);
        let position = item.content_start();
        let paragraph = document.para_at(&position).unwrap();
        (paragraph.props_of_char(position.off).clone(), item.control.run_props.expect("form formatting"))
    }
}

fn fixture(choices: &[Choice]) -> Vec<u8> {
    let body: String = choices.iter().map(Choice::paragraph).collect();
    let relations = |kind, path| {
        format!(r#"<Relationships xmlns="{ZIP_NS}"><Relationship Type="{OFFICE_NS}/{kind}" Id="local" Target="{path}"/></Relationships>"#)
    };
    let main = format!(
        r#"<w:document xmlns:w="{WORD_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:body>{body}</w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:styleId="PlaceholderText" w:type="character"><w:name w:val="Placeholder Text"/><w:rPr><w:color w:val="808080"/></w:rPr></w:style></w:styles>"#
    );
    let mut package = skaf_docs_archive::Writer::new();
    for (name, value) in [
        ("word/document.xml", main),
        ("word/styles.xml", styles),
        ("word/_rels/document.xml.rels", relations("styles", "styles.xml")),
        ("_rels/.rels", relations("officeDocument", "word/document.xml")),
    ] {
        package.add(name, value.as_bytes(), skaf_docs_archive::Compression::Deflated).unwrap();
    }
    package.finish().unwrap()
}

fn same_visible_format(actual: &CharProps, expected: &CharProps) -> bool {
    actual.color == expected.color && actual.size == expected.size && actual.font == expected.font && actual.border == expected.border
}

#[test]
fn choosing_over_a_placeholder_takes_the_controls_formatting() {
    let schema = [
        Choice {
            tag: "size",
            kind: r#"<w:dropDownList><w:listItem w:displayText="Small" w:value="S"/><w:listItem w:displayText="Large" w:value="L"/></w:dropDownList>"#,
            command: "developer.chooseItem",
            entered: json!({ "control": "size", "index": 1 }),
        },
        Choice {
            tag: "due",
            kind: r#"<w:date><w:dateFormat w:val="d MMMM yyyy"/></w:date>"#,
            command: "developer.setDate",
            entered: json!({ "control": "due", "date": "2026-12-01" }),
        },
        Choice {
            tag: "ok",
            kind: r#"<w14:checkbox><w14:checked w14:val="0"/></w14:checkbox>"#,
            command: "developer.toggleCheckBox",
            entered: json!({ "control": "ok" }),
        },
    ];
    let mut session = Session::new(open_bytes(NAME, &fixture(&schema)).expect("open form"));
    let mut formats = Vec::new();
    for entry in &schema {
        let (placeholder, form) = entry.properties(&session.doc);
        assert!(!same_visible_format(&placeholder, &form), "{} should start with independent formatting", entry.tag);
        session.run(entry.command, &entry.entered).expect(entry.command);
        let (value, _) = entry.properties(&session.doc);
        assert!(same_visible_format(&value, &form), "{} should apply the form formatting", entry.tag);
        formats.push(form);
    }
    let reopened = open_bytes(NAME, &save_bytes(NAME, &session.doc).unwrap()).unwrap();
    for (entry, expected) in schema.iter().zip(formats) {
        let (value, form) = entry.properties(&reopened);
        assert!(same_visible_format(&form, &expected) && same_visible_format(&value, &expected), "{} after saving", entry.tag);
    }
}
