//! Exercise independent Latin and complex-script cascades. Check each source
//! character after saving, even if Word run boundaries were introduced.
use super::border_lines::{fixture, part, run, tags};
use skaf_docs_docx::{read, write};
use skaf_docs_model::{CharProps, Document, Paragraph};

const CONTENT: &str = "בְּדִיקָה Mix 72";
const CS_ON: &str = r#"<w:bCs/><w:iCs/><w:szCs w:val="38"/>"#;
const LATIN_OFF: &str = r#"<w:b w:val="0"/><w:i w:val="0"/><w:sz w:val="22"/>"#;
const CS_OFF: &str = r#"<w:bCs w:val="0"/><w:iCs w:val="0"/><w:szCs w:val="22"/>"#;

fn input(defaults: &str, styles: &str, id: &str, props: &str) -> Document {
    let definitions = format!("<w:docDefaults><w:rPrDefault><w:rPr>{defaults}</w:rPr></w:rPrDefault></w:docDefaults>{styles}");
    let reference = if id.is_empty() { String::new() } else { format!(r#"<w:pStyle w:val="{id}"/>"#) };
    let data = format!("<w:p><w:pPr>{reference}<w:bidi/></w:pPr>{}</w:p>", run(props, CONTENT));
    fixture(&data, Some(&definitions), &[])
}

fn without_direction(props: &CharProps) -> CharProps {
    let mut copy = props.clone();
    for span in copy.fmt_change.iter_mut().map(|change| &mut change.edit.previous) {
        span.lang_bidi = None;
        span.rtl = None;
    }
    copy.lang_bidi = None;
    copy.rtl = None;
    copy
}

fn cycles(mut doc: Document, verify: impl Fn(&Document, &Paragraph, &CharProps)) {
    let mut prior = None;
    let initial = without_direction(&doc.body[0].as_para().unwrap().runs[0].props);
    for generation in 0..4 {
        let paragraph = doc.body[0].as_para().unwrap();
        assert_eq!(paragraph.text, CONTENT);
        assert_eq!(paragraph.props.bidi, Some(true));
        assert_eq!(paragraph.runs.iter().map(|r| r.len).sum::<usize>(), CONTENT.len());
        for (offset, _) in CONTENT.char_indices() {
            let props = paragraph.props_of_char(offset);
            assert_eq!(without_direction(props), initial, "offset {offset}, save {generation}");
            verify(&doc, paragraph, props);
        }
        if let Some(expected) = prior.take() {
            assert_eq!(paragraph.runs, expected);
        }
        if generation > 0 {
            prior = Some(paragraph.runs.clone());
        }
        if generation != 3 {
            doc = read(&write(&doc).unwrap()).unwrap();
        }
    }
}

#[test]
fn explicit_bilingual_values_override_both_defaults() {
    let fonts = r#"<w:rFonts w:ascii="Literata" w:hAnsi="Literata" w:cs="David"/><w:lang w:val="en-NZ" w:bidi="he-IL"/><w:rtl/><w:cs/>"#;
    cycles(input("", "", "", &format!("{fonts}{LATIN_OFF}{CS_ON}")), |_, _, r| {
        assert_eq!((r.font_cs.as_deref(), r.font.as_deref()), (Some("David"), Some("Literata")));
        assert_eq!((r.lang_bidi.as_deref(), r.lang.as_deref()), (Some("he-IL"), Some("en-NZ")));
        assert_eq!((r.rtl, r.cs), (Some(true), Some(true)));
        assert_eq!((r.size, r.italic, r.bold), (Some(11.), Some(false), Some(false)));
        assert_eq!((r.size_cs, r.italic_cs, r.bold_cs), (Some(19.), Some(true), Some(true)));
    });
}

#[test]
fn latin_only_direct_settings_leave_hebrew_defaults_free_to_change() {
    cycles(input(CS_ON, "", "", LATIN_OFF), |doc, _, r| {
        assert_eq!((r.size_cs, r.bold_cs, r.italic_cs), (None, None, None));
        let normal = doc.styles.resolve_char(None, r);
        let complex = normal.complex();
        assert_eq!((normal.size, normal.bold, normal.italic), (11., false, false));
        assert_eq!((complex.size, complex.bold, complex.italic), (19., true, true));
    });
}

#[test]
fn style_parent_supplies_hebrew_face_while_child_and_run_control_latin() {
    let classes = format!(
        r#"
        <w:style w:type="paragraph" w:styleId="Base"><w:name w:val="Base"/><w:rPr>{CS_ON}<w:rFonts w:cs="David"/><w:lang w:bidi="he-IL"/></w:rPr></w:style>
        <w:style w:type="paragraph" w:styleId="Translation"><w:name w:val="Translation"/><w:basedOn w:val="Base"/><w:rPr><w:sz w:val="30"/><w:b w:val="0"/><w:i w:val="0"/></w:rPr></w:style>
        <w:style w:type="character" w:styleId="Latin"><w:name w:val="Latin"/><w:rPr>{LATIN_OFF}</w:rPr></w:style>"#
    );
    let local = r#"<w:rStyle w:val="Latin"/><w:rFonts w:ascii="Literata" w:hAnsi="Literata"/>"#;
    cycles(input("", &classes, "Translation", local), |doc, p, r| {
        let a = doc.styles.resolve_char(p.props.style.as_deref(), r);
        let b = a.complex();
        assert_eq!((a.font.as_str(), a.size, a.bold, a.italic), ("Literata", 11., false, false));
        assert_eq!((b.font.as_str(), b.size, b.bold, b.italic), ("David", 19., true, true));
        assert_eq!(doc.styles.get("Base").unwrap().chr.lang_bidi.as_deref(), Some("he-IL"));
    });
}

#[test]
fn identical_explicit_settings_still_override_the_style_on_both_sides() {
    cycles(input(CS_ON, "", "", &format!("{LATIN_OFF}{CS_OFF}")), |doc, _, r| {
        assert_eq!((r.size_cs, r.bold_cs, r.italic_cs), (Some(11.), Some(false), Some(false)));
        let complex = doc.styles.resolve_char(None, r).complex();
        assert_eq!((complex.size, complex.bold, complex.italic), (11., false, false));
    });
}

#[test]
fn complex_only_properties_and_explicit_direction_off_leave_latin_inherited() {
    let default = r#"<w:b/><w:i/><w:sz w:val="32"/>"#;
    let off = r#"<w:cs w:val="0"/><w:rtl w:val="0"/>"#;
    cycles(input(default, "", "", &format!("{CS_OFF}{off}")), |doc, _, r| {
        assert_eq!((r.rtl, r.cs), (Some(false), Some(false)));
        assert_eq!((r.size, r.italic, r.bold), (None, None, None));
        let a = doc.styles.resolve_char(None, r);
        let b = a.complex();
        assert_eq!((a.size, a.bold, a.italic), (16., true, true));
        assert_eq!((b.size, b.bold, b.italic), (11., false, false));
    });
}

#[test]
fn complex_flag_controls_whether_latin_weight_and_slant_can_be_borrowed() {
    let styles = r#"<w:style w:type="paragraph" w:styleId="A"><w:name w:val="A"/><w:rPr><w:b/><w:i/></w:rPr></w:style>
        <w:style w:type="paragraph" w:styleId="B"><w:name w:val="B"/><w:rPr><w:bCs/><w:iCs/></w:rPr></w:style>"#;
    for (style, direct, latin, complex) in [
        ("", "<w:cs/><w:b/><w:i/>", true, false),
        ("A", "<w:cs/>", true, false),
        ("B", "<w:cs/><w:b/><w:i/>", true, true),
        ("", "<w:bCs/><w:iCs/><w:cs/><w:b/><w:i/>", true, true),
        ("", "<w:b/><w:i/>", true, true),
        ("B", "<w:cs/>", false, true),
    ] {
        cycles(input("", styles, style, direct), |doc, p, r| {
            let face = doc.styles.resolve_char(p.props.style.as_deref(), r);
            assert_eq!((face.bold, face.italic), (latin, latin));
            let face = face.complex();
            assert_eq!((face.bold, face.italic), (complex, complex));
        });
    }
}

fn tracked(old: &str) -> Document {
    let change = format!(r#"{LATIN_OFF}<w:rPrChange w:author="Reviewer" w:date="2025-02-02T11:20:00Z" w:id="12"><w:rPr>{old}</w:rPr></w:rPrChange>"#);
    input(CS_ON, "", "", &change)
}

#[test]
fn a_revision_keeps_the_previous_script_specific_properties() {
    cycles(tracked(&format!("{LATIN_OFF}{CS_OFF}")), |doc, _, r| {
        let prior = &r.fmt_change.as_ref().unwrap().edit.previous;
        assert_eq!((prior.size_cs, prior.bold_cs, prior.italic_cs), (Some(11.), Some(false), Some(false)));
        let before = doc.styles.resolve_char(None, prior).complex();
        let after = doc.styles.resolve_char(None, r).complex();
        assert_eq!((before.size, before.bold, before.italic), (11., false, false));
        assert_eq!((after.size, after.bold, after.italic), (19., true, true));
        let mut applied = CharProps::default();
        applied.overlay(r);
        assert_eq!(applied.fmt_change, r.fmt_change);
    });
}

#[test]
fn directional_boundaries_do_not_invent_formatting_revisions() {
    let data = write(&tracked(r#"<w:sz w:val="17"/>"#)).unwrap();
    let xml = part(&data, "word/document.xml");
    let saved = read(&data).unwrap();
    let p = saved.body[0].as_para().unwrap();
    assert!(p.runs.len() > 1 && p.runs.iter().any(|r| r.props.rtl == Some(true)));
    assert_eq!(tags(&xml, "w:rPrChange").count(), p.runs.len());
    for chunk in xml.split("<w:r>").skip(1) {
        let (now, previous) = chunk.split_once("<w:rPrChange ").unwrap();
        let previous = previous.split_once("</w:rPrChange>").unwrap().0;
        for key in ["w:rtl", "w:lang"] {
            assert!(tags(now, key).eq(tags(previous, key)));
        }
    }
    for r in &p.runs {
        let old = &r.props.fmt_change.as_ref().unwrap().edit.previous;
        assert_eq!((old.rtl, &old.lang_bidi), (r.props.rtl, &r.props.lang_bidi));
    }
}
