use super::*;
use skaf_docs_model::{PartKind, Pos, StoryRef, para::NoteKind};

fn opened(format: &str, bytes: &[u8]) -> Document {
    import(format, bytes).expect("recognized format").expect("imported fixture")
}

fn emitted(format: &str, doc: &Document) -> Vec<u8> {
    export(format, doc).expect("recognized format").expect("exported fixture")
}

fn first_paragraph(doc: &Document) -> &Paragraph {
    doc.body.iter().find_map(|block| block.as_para()).expect("body paragraph")
}

fn story_lines(blocks: &skaf_docs_model::Blocks) -> Vec<String> {
    blocks.iter().filter_map(|block| block.as_para()).map(|p| p.plain_text().trim().into()).collect()
}

fn note_lines(doc: &Document, kind: PartKind) -> Vec<Vec<String>> {
    doc.parts.values().filter(|part| part.kind == kind).map(|part| story_lines(&part.blocks)).collect()
}

fn comment_lines(doc: &Document) -> Vec<Vec<String>> {
    doc.comments.values().filter_map(|comment| doc.parts.get(&comment.part)).map(|part| story_lines(&part.blocks)).collect()
}

#[test]
fn rtf_keeps_document_footnotes_and_endnotes_but_flow_omits_them() {
    let source = br"{\rtf1\ansi {\fonttbl{\f0 Times New Roman;}}
\pard Open{\super\chftn}{\footnote \pard\plain {\super\chftn} Margin {\b detail}\par} the page now{\super\chftn}{\footnote\ftnalt \pard\plain {\super\chftn} Afterword\par\pard Further reading\par} again.\par}";
    let original = opened("rtf", source);
    let output = emitted("rtf", &original);
    let markup = std::str::from_utf8(&output).unwrap();
    assert!(["\\footnote", "\\footnote\\ftnalt", "\\chftn"].iter().all(|token| markup.contains(token)));
    let reloaded = opened("rtf", &output);
    for doc in [&original, &reloaded] {
        let body = first_paragraph(doc);
        let labels = body
            .objects
            .iter()
            .filter_map(|o| match o {
                InlineObject::NoteRef { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(labels, [NoteKind::Footnote, NoteKind::Endnote]);
        assert_eq!(body.objects.len(), 2);
        assert_eq!(body.plain_text().trim(), "Open the page now again.");
        assert_eq!(note_lines(doc, PartKind::Footnote), [vec!["Margin detail"]]);
        assert_eq!(note_lines(doc, PartKind::Endnote), [vec!["Afterword", "Further reading"]]);
        let foot = doc.parts.values().find(|p| p.kind == PartKind::Footnote).unwrap();
        let paragraph = foot.blocks.iter().find_map(|b| b.as_para()).unwrap();
        assert!(matches!(paragraph.objects.first(), Some(InlineObject::NoteRef { kind: NoteKind::Footnote, .. })));
        assert!(paragraph.runs.iter().any(|run| run.props.bold == Some(true)));
    }
    let flow = crate::rtf::parse(source).unwrap();
    assert!(matches!(flow.blocks.first(), Some(FBlock::Paragraph(p)) if p.text().trim() == "Open the page now again."));
}

#[test]
fn rtf_comments_keep_author_time_and_range_through_export() {
    let source = br"{\rtf1\ansi
\pard Mark {\*\atrfstart 11}this passage{\*\atrfend 11}{\*\atnid LS}{\*\atnauthor Lee Shaw}\chatn{\*\annotation{\*\atnref 11}{\*\atndate \yr2025\mo6\dy7\hr8\min9}\pard\plain Please \b review\b0  soon.\par} here.\par
\pard Plus {\*\atrfstart 12}more{\*\atrfend 12}{\*\atnid MP}{\*\atnauthor Mina Park}\chatn{\*\annotation{\*\atnref 12}\pard\plain I agree.\par}\par}";
    let original = opened("rtf", source);
    let bytes = emitted("rtf", &original);
    let markup = std::str::from_utf8(&bytes).unwrap();
    assert!(["\\atrfstart", "\\atnauthor Lee Shaw", "\\annotation"].iter().all(|token| markup.contains(token)));
    let reopened = opened("rtf", &bytes);
    for doc in [&original, &reopened] {
        assert_eq!(doc.comments.len(), 2);
        let lee = doc.comments.values().find(|c| c.initials == "LS").unwrap();
        assert_eq!((&*lee.author, &*lee.date), ("Lee Shaw", "2025-06-07T08:09:00Z"));
        assert_eq!(comment_lines(doc), [vec!["Please review soon."], vec!["I agree."]]);
        let p = first_paragraph(doc);
        assert_eq!(p.plain_text().trim(), "Mark this passage here.");
        let offsets = p.object_offsets();
        assert_eq!(offsets.len(), 2);
        assert!(matches!(p.object_at(offsets[0]), Some(InlineObject::CommentStart { .. })));
        assert!(matches!(p.object_at(offsets[1]), Some(InlineObject::CommentEnd { .. })));
        assert_eq!(&p.text[offsets[0] + skaf_docs_model::para::OBJ.len_utf8()..offsets[1]], "this passage");
    }
}

#[test]
fn rtf_annotation_parser_handles_truncation_and_limits() {
    let fixture = br"{\rtf1\ansi Start {\super\chftn}{\footnote\ftnalt \pard\plain {\super\chftn} Price \u163? value\par} {\*\atrfstart 2}entry{\*\atrfend 2}{\*\atnid Q}{\*\atnauthor Quinn}{\*\annotation{\*\atnref 2}{\*\atndate 7348}\pard check\par}\par}";
    for end in 0..fixture.len() {
        let _ = import("rtf", &fixture[..end]);
    }
    for malformed in [
        r"{\rtf1 \u63472?N1\u63473? {\footnote {\footnote inner}}}",
        r"{\rtf1 {\*\atrfstart 888888888888}{\*\atrfend -12}{\*\annotation{\*\atnref 888888888888}dup}{\*\annotation}}",
        r"{\rtf1 {\footnote{\annotation{\footnote{\*\annotation{\*\atrfstart 3}",
        r"{\rtf1 {\*\atndate \yr100789\mo-3\dy0\hr75\min688}{\*\annotation first}{\*\atndate 4294967295}{\*\annotation second}}",
        r"{\rtf1 {\footnote \trowd\cellx220\pard\intbl nested\cell\row}}",
        r"{\rtf1 {\annotation \chatn\chftn\atnparent 4}{\header {\footnote branch}}}",
    ] {
        let doc = opened("rtf", malformed.as_bytes());
        let saved = emitted("rtf", &doc);
        let _ = opened("rtf", &saved);
    }
    let repeated = format!("{{\\rtf1 {}}}", r"{\footnote many}".repeat(5_500));
    assert!(opened("rtf", repeated.as_bytes()).parts.len() <= 5_000);
    let forged = "{\\rtf1 prefix\u{f8f0}N1\u{f8f1}suffix}";
    assert!(opened("rtf", forged.as_bytes()).parts.is_empty());
}

#[test]
fn rtf_notes_comment_ranges_and_insertions_coexist_with_section_breaks() {
    let input = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\revtbl {Unknown;}{Lee;}}
\sectd{\footerr \pard opening footer\par}\pard First chapter.\par \sect
\sectd\lndscpsxn{\footerr \pard ending footer\par}\pard Closing{\super\chftn}{\footnote \pard\plain {\super\chftn} Inner note\sect\par} {\*\atrfstart 4}chapter{\*\atrfend 4}{\*\atnid ML}{\*\atnauthor Mina}\chatn{\*\annotation{\*\atnref 4}{\*\atndate 1001}\pard Clarify\par}{\revised\revauth1\revdttm-1480361314  saved}.\par}";
    let doc = opened("rtf", input);
    let saved = emitted("rtf", &doc);
    let words = std::str::from_utf8(&saved).unwrap();
    for keyword in ["\\revised", "\\footnote", "\\atrfstart"] {
        assert!(words.contains(keyword));
    }
    assert_eq!(doc.sections().len(), 2);
    for item in [doc, opened("rtf", &saved)] {
        let parts = note_lines(&item, PartKind::Footnote);
        let [lines] = parts.as_slice() else { panic!("expected one footnote") };
        let mut visible = lines.iter().filter(|line| !line.is_empty());
        assert_eq!(visible.next().map(String::as_str), Some("Inner note"));
        assert!(visible.next().is_none());
        assert_eq!(comment_lines(&item), [vec!["Clarify"]]);
        assert!(item.plain_text(StoryRef::Body).contains("saved"));
    }
}

fn spans(flow: &model::Flow) -> impl Iterator<Item = (&str, &model::Fmt)> {
    flow.blocks
        .iter()
        .filter_map(|block| match block {
            FBlock::Paragraph(p) => Some(&p.inlines),
            _ => None,
        })
        .flatten()
        .filter_map(|inline| match inline {
            model::Inline::Text(text, format) => Some((text.as_str(), format)),
            _ => None,
        })
}

#[test]
fn markdown_link_destinations_preserve_unicode_whitespace() {
    for separator in [' ', '\u{a0}', '\u{3000}'] {
        let target = format!("https://guides.example/red{separator}blue");
        let run = CharProps { link: Some(target.clone()), ..Default::default() };
        let mut doc = Document::new();
        doc.body = vec![para_block(Paragraph::with_text("color guide", run))];
        let exported = String::from_utf8(emitted("md", &doc)).unwrap();
        let flow = crate::markdown::parse(&exported);
        let reopened = spans(&flow).find(|(text, _)| *text == "color guide").and_then(|(_, format)| format.link.as_deref());
        assert_eq!(reopened, Some(target.as_str()), "{exported}");
    }
}

#[test]
fn html_serializes_only_visible_floating_images() {
    let mut doc = Document::from_text("Icons");
    let media = doc.add_media(png(), "png");
    for (hidden, alt) in [(true, "suppressed"), (false, "retained")] {
        doc.insert_object(
            &Pos::body(0, 0),
            InlineObject::Image {
                media: media.clone(),
                w: 11.0,
                h: 9.0,
                alt: alt.into(),
                float: skaf_docs_model::para::Float { hidden, ..Default::default() },
                crop: [0.0; 4],
                fx: Default::default(),
                ole: None,
            },
            &CharProps::default(),
        )
        .unwrap();
    }
    let exported = crate::html::export(&doc).unwrap();
    assert_eq!(exported.matches("<img").count(), 1);
    assert!(exported.contains("retained"));
    assert!(!exported.contains("suppressed"));
}

#[test]
fn oversized_name_and_href_attributes_do_not_take_their_text_with_them() {
    let huge = "z".repeat(1 << 20);
    let fixture = format!("{{\\rtf1{{\\fonttbl{{\\f0 Georgia;}}{{\\f1 {huge};}}}}\\f1 {}}}", r"{\i Z}q".repeat(1030));
    let flow = crate::rtf::parse(fixture.as_bytes()).unwrap();
    assert!(spans(&flow).map(|(text, _)| text.len()).sum::<usize>() >= 2060);
    assert!(spans(&flow).all(|(_, f)| f.font.is_none()));
    let accepted = crate::rtf::parse(br"{\rtf1{\fonttbl{\f0 Cambria;}}\f0 one}").unwrap();
    assert_eq!(spans(&accepted).next().and_then(|(_, f)| f.font.as_deref()), Some("Cambria"));

    let html =
        format!(r#"<p><span style="font-family:'{huge}'"><a href="https://long.example/{huge}">read</a></span><font face="{huge}">write</font></p>"#);
    let flow = crate::html::parse(&html);
    let text: String = spans(&flow).map(|(text, _)| text).collect();
    assert!(text.contains("read") && text.contains("write"));
    assert!(spans(&flow).all(|(_, f)| f.link.is_none() && f.font.is_none()));
    let md = crate::markdown::parse(&format!("[go](https://long.example/{huge})"));
    let pieces = spans(&md).map(|(t, f)| (t, f.link.is_some())).collect::<Vec<_>>();
    assert_eq!(pieces, [("go", false)]);
}

#[test]
fn long_link_destinations_share_storage_in_html_and_markdown() {
    let destination = format!("https://shared.example/{}", "h".repeat(3900));
    let seo = format!("{}\n\n[shared]: {destination}\n", "[left][shared] *[right][shared]* ".repeat(10_000));
    let html = format!(r#"<a href="{destination}">{}</a>"#, "<em>x</em>y".repeat(1100));
    for (flow, count) in [(crate::markdown::parse(&seo), 20_000), (crate::html::parse(&html), 2_200)] {
        let mut links = spans(&flow).filter_map(|(_, format)| format.link.as_ref());
        let head = links.next().expect("linked span");
        let mut total = 1;
        for target in links {
            assert!(Arc::ptr_eq(head, target));
            total += 1;
        }
        assert_eq!(total, count);
    }
}

#[test]
fn converting_shared_link_strings_to_document_runs_respects_the_copy_budget() {
    let url: Arc<str> = format!("https://budget.example/{}", "q".repeat(model::MAX_LINK - 30)).into();
    let mut paragraph = model::Para::default();
    for i in 0..20_000 {
        paragraph.push_text("x", &model::Fmt { italic: i & 1 == 0, link: Some(url.clone()), ..Default::default() });
    }
    let flow = model::Flow { blocks: vec![FBlock::paragraph(paragraph)], ..Default::default() };
    model::begin_import();
    let (document, warnings) = crate::test_log::warnings(|| model::to_doc(&flow));
    let paragraphs = document.body.iter().filter_map(|block| block.as_para());
    assert_eq!(paragraphs.clone().map(|p| p.text.len()).sum::<usize>(), 20_000);
    let bytes = paragraphs.flat_map(|p| &p.runs).filter_map(|run| run.props.link.as_ref()).map(String::len).sum::<usize>();
    assert!((1..=64 * 1024 * 1024).contains(&bytes));
    assert_single_warning(&warnings, "later runs lose them");
}

fn assert_single_warning(messages: &[String], keyword: &str) {
    assert_eq!(messages.iter().filter(|message| message.contains(keyword)).count(), 1, "{messages:?}");
}

#[test]
fn each_document_reports_dropped_attributes_once_per_kind() {
    let name = "wide".repeat(model::MAX_LINK / 4 + 1);
    let target = format!("https://property.example/{name}");
    let html = format!(
        r#"<p><span style="font-family:'{name}'"><a href="{target}">first</a></span> <font face="{name}">second</font> <a href="{target}">third</a></p>"#
    );
    for _ in 0..2 {
        let (doc, messages) = crate::test_log::warnings(|| crate::html::import(&html).unwrap());
        assert_eq!(para_texts(&doc), ["first second third"]);
        assert_single_warning(&messages, "font names longer");
        assert_single_warning(&messages, "links longer");
    }
    let (_, acceptable) =
        crate::test_log::warnings(|| crate::html::import(r#"<a href="https://property.example" style="font-family:Cambria">fine</a>"#).unwrap());
    assert!(acceptable.is_empty());
    let (_, markdown) = crate::test_log::warnings(|| crate::markdown::import(&format!("[one]({target}) [two]({target})")).unwrap());
    assert_single_warning(&markdown, "links longer");
    let rtf = format!(
        "{{\\rtf1{{\\fonttbl{{\\f0 Georgia;}}{{\\f1 {name};}}{{\\f2 {name};}}}}{{\\stylesheet{{\\s1 {name};}}{{\\s2 {name};}}}}\\f2 x\\f1 y}}"
    );
    let (_, warnings) = crate::test_log::warnings(|| crate::rtf::import(rtf.as_bytes()).unwrap());
    assert_single_warning(&warnings, "font names longer");
    assert_single_warning(&warnings, "style names longer");
    let tex = format!("\\href{{{target}}}{{one}} \\url{{{target}}}");
    let (_, latex) = crate::test_log::warnings(|| crate::latex::import(tex.as_bytes()).unwrap());
    assert_single_warning(&latex, "links longer");
}

#[test]
fn a_title_element_outside_head_sets_metadata() {
    for shell in ["<title>Room list</title><p>Seats</p>", "<html><title>Room list</title><body>Seats</body></html>"] {
        let doc = crate::html::import(shell).unwrap();
        assert_eq!(doc.core.title, "Room list");
        assert_eq!(para_texts(&doc), ["Seats"]);
    }
}

#[test]
fn latex_retains_runs_of_spaces_without_literal_repetition_in_markup() {
    let text = "before   center  after    end";
    let tex = String::from_utf8(emitted("tex", &Document::from_text(text))).unwrap();
    assert!(!tex.contains("  "), "{tex}");
    let back = opened("tex", tex.as_bytes());
    assert_eq!(para_texts(&back), [text]);
}

fn verify_shading(doc: &Document) {
    let rows = doc.body.iter().filter_map(|block| block.as_para()).collect::<Vec<_>>();
    assert_eq!(rows.len(), 7);
    let panel = Some(skaf_docs_model::Rgb(52, 38, 73));
    let highlighted = Some(skaf_docs_model::Rgb(255, 255, 0));
    for index in [0, 3, 4, 5, 6] {
        assert_eq!(rows[index].props.shading, panel, "paragraph {index}");
    }
    assert!(rows[0].runs.iter().all(|run| run.props.shading.is_none()));
    for index in [1, 2] {
        assert_eq!(rows[index].props.shading, None);
        assert_eq!(rows[index].runs[0].props.shading, highlighted);
    }
    assert_eq!(rows[3].props_of_char(1).shading, None);
    assert_eq!(rows[3].props_of_char(8).shading, Some(skaf_docs_model::Rgb(214, 233, 245)));
}

#[test]
fn container_shading_and_inline_highlight_round_trip_separately() {
    let source = concat!(
        r#"<div style="background-color:#342649"><p><span style="color:#ffcccc">let</span> flag = true;</p></div>"#,
        r#"<p><span style="background-color:#ffff00">yellow label</span></p>"#,
        "<p><mark>another label</mark></p>",
        r#"<div style="background-color:#342649"><p>command <code style="background-color:#d6e9f5">sum</code></p></div>"#,
        r#"<div style="background-color:#342649"><div>left</div><div>&nbsp;</div><div>right</div></div>"#,
    );
    let doc = crate::html::import(source).unwrap();
    verify_shading(&doc);
    for html in [crate::html::export_fragment(&doc).unwrap(), crate::html::export(&doc).unwrap()] {
        verify_shading(&crate::html::import(&html).unwrap());
    }
}

#[test]
fn a_list_continuation_stays_inside_its_odf_item() {
    let source = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document office:mimetype="application/vnd.oasis.opendocument.text" xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0">
 <office:automatic-styles><text:list-style style:name="numbered"><text:list-level-style-number text:level="1" style:num-format="1"/></text:list-style></office:automatic-styles>
 <office:body><office:text><text:list text:style-name="numbered">
 <text:list-item><text:p>Preheat</text:p><text:p>Keep the door closed</text:p></text:list-item>
 <text:list-item><text:p>Bake for fifteen minutes</text:p></text:list-item>
 </text:list></office:text></office:body>
</office:document>"#;
    let doc = crate::odt::import_flat(source.as_bytes()).unwrap();
    let html = crate::html::export(&doc).unwrap();
    assert_eq!(html.matches("<ol").count(), 1, "{html}");
    let (_, after_first) = html.split_once("Preheat").unwrap();
    let (inside, after_more) = after_first.split_once("Keep the door closed").unwrap();
    assert!(!inside.contains("</li>"), "{html}");
    assert!(after_more.find("</li>").unwrap() < after_more.find("Bake for fifteen minutes").unwrap(), "{html}");
}

fn first_fonts(doc: &Document) -> [String; 2] {
    let para = first_paragraph(doc);
    let props = para.props_of_char(0);
    let resolved = doc.styles.resolve_char(para.props.style.as_deref(), props);
    [resolved.font, resolved.font_cs]
}

#[test]
fn export_uses_document_default_font_in_rtf_and_odf() {
    use skaf_docs_model::{
        StyleSheet,
        styles::{BODY_FONT, UNNAMED_FONT},
    };
    for (styled, family) in [(false, UNNAMED_FONT), (true, BODY_FONT)] {
        let mut document = Document::from_text("Font specimen");
        if !styled {
            document.styles = Arc::new(StyleSheet::empty());
        }
        assert_eq!(first_fonts(&document), [family, family]);
        for format in ["rtf", "fodt", "odt"] {
            let file = emitted(format, &document);
            if format == "rtf" {
                let markup = std::str::from_utf8(&file).unwrap();
                assert!(markup.contains(family), "{markup}");
                if !styled {
                    assert!(!markup.contains("Aptos"));
                }
            }
            assert_eq!(first_fonts(&opened(format, &file)), [family, family], "{format}");
        }
    }
}

fn add_note(doc: &mut Document, offset: usize, kind: NoteKind, mark: &str, paragraphs: Vec<Paragraph>) {
    let story = if kind == NoteKind::Footnote { PartKind::Footnote } else { PartKind::Endnote };
    let blocks = paragraphs.into_iter().map(para_block).collect();
    let reference = InlineObject::NoteRef { kind, id: doc.add_part(story, blocks), custom: mark.to_owned() };
    doc.insert_object(&Pos::body(0, offset), reference, &CharProps::default()).expect("insert note reference");
}

pub(super) fn txt_of(doc: &Document) -> String {
    String::from_utf8(emitted("txt", doc)).expect("UTF-8 text")
}

fn paragraph(text: &str) -> Paragraph {
    let mut note = Paragraph::default();
    note.insert_text(0, text, &CharProps::default()).expect("insert note text");
    note
}

#[test]
fn plain_text_numbers_notes_in_body_order_and_keeps_custom_marks() {
    let body = "First article.";
    let mut doc = Document::from_text(body);
    add_note(&mut doc, body.len(), NoteKind::Footnote, "", vec![paragraph("Earlier note."), paragraph("Continued.")]);
    assert_eq!(txt_of(&doc), "First article.[1]\r\n\r\n[1] Earlier note. Continued.");
    add_note(&mut doc, 5, NoteKind::Footnote, "*", vec![paragraph("Custom mark.")]);
    add_note(&mut doc, 0, NoteKind::Endnote, "", vec![paragraph("Finishing note.")]);
    assert_eq!(txt_of(&doc), "[1]First[*] article.[3]\r\n\r\n[1] Finishing note.\r\n[*] Custom mark.\r\n[3] Earlier note. Continued.");
}

#[test]
fn plain_text_omits_references_in_a_body_only_copy() {
    let mut doc = Document::from_text("Clipped text");
    add_note(&mut doc, 7, NoteKind::Footnote, "", vec![paragraph("Outside clipboard")]);
    let mut clipboard = Document::new();
    clipboard.body.clone_from(&doc.body);
    assert_eq!(txt_of(&clipboard), "Clipped text");
}

#[test]
fn plain_text_filters_hidden_and_deleted_note_runs() {
    let mut doc = Document::from_text("Receipt");
    doc.revisions.push(skaf_docs_model::Revision::new(skaf_docs_model::RevisionKind::Delete, "Lee", "2025-04-02T18:00:00Z"));
    let mut note = paragraph("Public");
    let hidden = CharProps { hidden: Some(true), ..Default::default() };
    let deleted = CharProps { del: Some(0), ..Default::default() };
    for (text, style) in [(" draft", hidden), (" crossed out", deleted), (" revision", CharProps::default())] {
        note.insert_text(note.len(), text, &style).unwrap();
    }
    add_note(&mut doc, 7, NoteKind::Footnote, "", vec![note]);
    assert_eq!(txt_of(&doc), "Receipt[1]\r\n\r\n[1] Public revision");
}

#[test]
fn a_note_mark_before_a_page_break_does_not_split_plain_text() {
    let mut doc = Document::from_text("\u{000C}chapter");
    add_note(&mut doc, 0, NoteKind::Footnote, "", vec![paragraph("Page note")]);
    assert_eq!(txt_of(&doc), "[1]\u{000C}chapter\r\n\r\n[1] Page note");
}
