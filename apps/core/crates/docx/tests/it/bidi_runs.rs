//! Inspect directional runs as exported to WordprocessingML.

use super::border_lines::{part, tags};
use document::{Document, Paragraph, para_block, props::CharProps};
use std::sync::Arc;

fn specimen(text: &str, rtl: bool, style: CharProps) -> Document {
    let mut doc = Document::new();
    let mut paragraph = Paragraph::with_text(text, style);
    paragraph.props.bidi = rtl.then_some(true);
    doc.body = vec![para_block(paragraph)];
    doc
}

fn font() -> CharProps {
    CharProps { font: Some("Arial".into()), font_cs: Some("Arial".into()), size: Some(16.0), size_cs: Some(16.0), ..CharProps::default() }
}

#[derive(Debug, PartialEq)]
struct WrittenRun {
    text: String,
    rtl: Option<bool>,
    language: Option<String>,
}

fn first_paragraph(xml: &str) -> &str {
    xml.split_once("<w:body>").unwrap().1.split_once("</w:p>").unwrap().0
}

fn parse_runs(xml: &str) -> Vec<WrittenRun> {
    first_paragraph(xml)
        .split("<w:r>")
        .skip(1)
        .map(|chunk| {
            let xml = chunk.split_once("</w:r>").unwrap().0;
            let mut text = String::new();
            for child in xml.split('<').skip(1) {
                let Some((tag, value)) = child.split_once('>') else { continue };
                if tag == "w:t" || tag.starts_with("w:t ") {
                    text.push_str(value);
                } else if tag == "w:br/" {
                    text.push('\n');
                }
            }
            let rtl = tags(xml, "w:rtl").next().map(|tag| !tag.contains(r#"w:val="0""#));
            let language = tags(xml, "w:lang").find_map(|marker| {
                let (_, value) = marker.split_once(r#"w:bidi=""#)?;
                let (value, _) = value.split_once('"')?;
                Some(value.to_owned())
            });
            WrittenRun { text, rtl, language }
        })
        .collect()
}

fn output(doc: &Document) -> String {
    part(&docx::write(doc).unwrap(), "word/document.xml")
}

#[test]
fn directional_runs_follow_unicode_punctuation_and_line_breaks() {
    fn check(base: bool, first: bool, spans: &[&str]) {
        let source = spans.concat();
        let exported = output(&specimen(&source, base, font()));
        let actual = parse_runs(&exported);
        assert_eq!(actual.len(), spans.len(), "{source}");
        for (i, (part, expected)) in actual.iter().zip(spans).enumerate() {
            assert_eq!(&part.text, expected, "{source}");
            assert_eq!(part.rtl == Some(true), first ^ (i % 2 == 1), "{source} at {i}");
        }
    }
    for base in [false, true] {
        check(base, false, &["Arrival gate, 2027."]);
    }
    check(false, false, &["Boarding at ", "שער חדש", " today."]);
    for prefix in ["טיסה ", "המראה.\nטיסה "] {
        check(true, true, &[prefix, "SK 305", " נוחתת בערב."]);
    }
    check(true, true, &["בטיסה (", "SK 305", ") הערב; לפרטים ", "desk@example.org", "."]);
}

#[test]
fn formatting_is_repeated_on_split_runs_and_explicit_direction_prevents_splitting() {
    let text = "עברית Delta עברית";
    for direction in [None, Some(true), Some(false)] {
        let xml = output(&specimen(text, true, CharProps { rtl: direction, ..font() }));
        let paragraph = first_paragraph(&xml);
        let runs = parse_runs(&xml);
        if let Some(direction) = direction {
            assert_eq!(runs.len(), 1);
            assert_eq!((runs[0].rtl, runs[0].text.as_str()), (Some(direction), text));
        } else {
            assert_eq!(runs.len(), 3);
            let expected_font = r#"w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/"#;
            let expected_size = r#"w:szCs w:val="32"/"#;
            assert_eq!(tags(paragraph, "w:rFonts").filter(|s| *s == expected_font).count(), 4);
            assert_eq!(tags(paragraph, "w:szCs").filter(|s| *s == expected_size).count(), 4);
        }
    }
}

#[test]
fn reopening_then_resaving_preserves_text_and_directional_splits() {
    let text = "בטיסה (SK 305) הערב; לפרטים desk@example.org.\nמחר בשעה UTC 123 נצא לדרך.";
    let doc = specimen(text, true, font());
    let saved = docx::write(&doc).unwrap();
    let next = docx::read(&saved).unwrap();
    let p = next.body[0].as_para().unwrap();
    assert_eq!(p.text, text);
    assert_eq!(p.props.bidi, Some(true));
    assert!(p.runs.iter().any(|run| run.props.rtl == Some(true)));
    assert!(p.runs.iter().all(|run| run.props.font.as_deref() == Some("Arial") && run.props.size == Some(16.0)));
    assert_eq!(parse_runs(&output(&next)), parse_runs(&part(&saved, "word/document.xml")));
}

#[test]
fn bidi_language_inference_respects_script_and_preserves_existing_language() {
    type LanguageCase<'a> = (&'a str, bool, Option<&'a str>, Option<&'a str>, &'a [(bool, Option<&'a str>)]);
    let cases: &[LanguageCase<'_>] = &[
        (
            "בטיסה (SK 305) הערב; לפרטים desk@example.org.",
            true,
            None,
            None,
            &[(true, Some("he-IL")), (false, None), (true, Some("he-IL")), (false, None), (true, Some("he-IL"))],
        ),
        ("Boarding at שער חדש today.", false, None, None, &[(false, None), (true, Some("he-IL")), (false, None)]),
        ("مرحبا Delta بالعالم", true, None, None, &[(true, Some("ar-SA")), (false, None), (true, Some("ar-SA"))]),
        ("سلام Delta دنیا", true, Some("fa-IR"), None, &[(true, Some("fa-IR")), (false, Some("fa-IR")), (true, Some("fa-IR"))]),
        ("שלום Delta", true, None, Some("yi"), &[(true, Some("yi")), (false, None)]),
    ];
    for &(text, rtl, bidi, general, expected) in cases {
        let props = CharProps { lang_bidi: bidi.map(str::to_owned), lang: general.map(str::to_owned), ..font() };
        let runs = parse_runs(&output(&specimen(text, rtl, props)));
        let actual: Vec<_> = runs.iter().map(|run| (run.rtl == Some(true), run.language.as_deref())).collect();
        assert_eq!(actual, expected, "{text}");
    }
    let mut doc = specimen("سلام Delta دنیا", true, font());
    Arc::make_mut(&mut doc.styles).default_chr.lang_bidi = Some("fa-IR".into());
    let runs = parse_runs(&output(&doc));
    assert_eq!(runs.iter().map(|r| r.rtl == Some(true)).collect::<Vec<_>>(), [true, false, true]);
    assert!(runs.iter().all(|r| r.language.is_none()));
}
