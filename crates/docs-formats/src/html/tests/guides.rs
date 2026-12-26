use super::*;
use skaf_docs_model::{CharProps, InlineObject, Paragraph};

fn guide_doc(base: &str, reading: &str, bold: bool) -> Document {
    let mut p = Paragraph::with_text("See ", CharProps::default());
    let info = InlineObject::Ruby {
        base: base.into(),
        ruby: reading.into(),
        align: Default::default(),
        size: 10.,
        raise: 18.,
        base_size: 20.,
        lang: String::new(),
        props: Box::default(),
    };
    let format = CharProps { bold: bold.then_some(true), ..Default::default() };
    p.insert_object(p.len(), info, &format).expect("insert guide");
    p.insert_text(p.len(), " here.", &Default::default()).expect("append suffix");
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(p)];
    doc
}

fn verify_guide(html: &str, base: &str, reading: &str, bold: bool) {
    let f = parse(html);
    let p = paragraph(&f.blocks[0]);
    assert_eq!(p.text(), format!("See {base} here."));
    let [Inline::Text(prefix, _), Inline::Ruby { base: shown, ruby, fmt, .. }, Inline::Text(suffix, _)] = p.inlines.as_slice() else {
        panic!("unexpected annotation structure {:?}", p.inlines)
    };
    assert_eq!((prefix.as_str(), shown.as_str(), ruby.as_str(), suffix.as_str(), fmt.bold), ("See ", base, reading, " here.", bold));
    let doc = import(html).expect("import annotated text");
    let p = editor_para(&doc, 0);
    let [InlineObject::Ruby { base: shown, ruby, .. }] = p.objects.as_slice() else { panic!("expected one phonetic guide") };
    assert_eq!((shown.as_str(), ruby.as_str()), (base, reading));
    assert_eq!(doc.plain_text(Default::default()), format!("See {base} here."));
}

#[test]
fn editor_phonetic_guides_round_trip_markup_formatting_and_reserved_characters() {
    for (base, reading, markup) in [("水", "みず", "水<rt>みず</rt>"), ("x&z", "a<b", "x&amp;z<rt>a&lt;b</rt>")] {
        for bold in [false, true] {
            let out = export(&guide_doc(base, reading, bold)).expect("export guide");
            let guide = format!("<ruby>{markup}</ruby>");
            let guide = if bold { format!("<strong>{guide}</strong>") } else { guide };
            assert!(out.contains(&format!("<p>See {guide} here.</p>")), "{out}");
            verify_guide(&out, base, reading, bold);
        }
    }
}

#[test]
fn annotation_segments_and_parenthesis_fallbacks_form_one_reading() {
    verify_guide("<p>See <ruby><rb>東</rb><rb>京</rb><rp>(</rp><rt>とうきょう</rt><rp>)</rp></ruby> here.</p>", "東京", "とうきょう", false);
    verify_guide("<p>See <ruby>山<ruby>水<rt>すい</rt></ruby><rt>さん</rt></ruby> here.</p>", "山水", "すいさん", false);
}

#[test]
fn guide_metrics_follow_the_base_font() {
    for (style, base, small, height) in [("", 10.5, 5., 9.4), ("style='font-size:20pt'", 20., 10., 18.)] {
        let d = import(&format!("<p {style}><ruby>猫<rt>ねこ</rt></ruby>")).expect("guide metrics");
        let [InlineObject::Ruby { size, base_size, raise, align, .. }] = editor_para(&d, 0).objects.as_slice() else { panic!("expected one guide") };
        assert_eq!((*size, *base_size, align.ooxml()), (small, base, "center"));
        assert!((raise - height).abs() < 0.001);
    }
}

#[test]
fn incomplete_annotations_preserve_readable_words_and_following_paragraphs() {
    for (inner, word) in [("base", "base"), ("base<rt></rt>", "base"), ("<rt>reading</rt>", "reading"), ("<rt></rt>", "")] {
        let f = parse(&format!("<p>See <ruby>{inner}</ruby> here."));
        let expected = ["See", word, "here."].into_iter().filter(|v| !v.is_empty()).collect::<Vec<_>>().join(" ");
        assert_eq!(lines(&f), [expected]);
    }
    assert!(parse("<ruby>").blocks.is_empty());
    for suffix in ["", " more"] {
        let f = parse(&format!("<p>See <ruby>base<rt>reading</rt>{suffix}</p><p>final"));
        assert_eq!(lines(&f), [format!("See base{suffix}"), "final".to_owned()]);
    }
}
