//! Exercise properties via the public reader, writer and emitted XML.
use skaf_docs_archive::{Archive, Compression, Limits, Writer};
use skaf_docs_docx::{read, write};
use skaf_docs_model::{
    Document,
    section::{LineNumberRestart, LineNumbering, PageVAlign},
};
use skaf_docs_xml::{El, Options};

const MAIN: &str = "word/document.xml";

pub(super) fn load(fragment: &str) -> Document {
    let rel = El::new("Relationships").with_attr("xmlns", "http://schemas.openxmlformats.org/package/2006/relationships").with_child(
        El::new("Relationship")
            .with_attr("Target", MAIN)
            .with_attr("Id", "doc")
            .with_attr("Type", "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"),
    );
    let mut xml = skaf_docs_xml::Writer::document();
    xml.tag("w:document")
        .attr("xmlns:w", "http://schemas.openxmlformats.org/wordprocessingml/2006/main")
        .attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
        .attr("xmlns:w15", "http://schemas.microsoft.com/office/word/2012/wordml")
        .attr("mc:Ignorable", "w15")
        .open();
    xml.open("w:body", &[]);
    xml.raw(fragment);
    let mut zip = Writer::new();
    zip.add("_rels/.rels", rel.to_xml().as_bytes(), Compression::Deflated).unwrap();
    zip.add(MAIN, &xml.into_bytes(), Compression::Deflated).unwrap();
    read(&zip.finish().unwrap()).expect("import fixture")
}

fn sections(items: &[&str]) -> Document {
    let mut body = String::new();
    for (number, properties) in items.iter().enumerate() {
        let section = format!("<w:sectPr>{properties}</w:sectPr>");
        let run = format!("<w:r><w:t>Section {number}</w:t></w:r>");
        if number + 1 == items.len() {
            body.push_str(&format!("<w:p>{run}</w:p>{section}"));
        } else {
            body.push_str(&format!("<w:p><w:pPr>{section}</w:pPr>{run}</w:p>"));
        }
    }
    load(&body)
}

pub(super) fn save(doc: &Document) -> (El, Document) {
    let blob = write(doc).unwrap();
    let mut package = Archive::open(&blob, Limits::new(128, 16 << 20)).unwrap();
    let data = package.read(MAIN, 2 << 20).unwrap().expect("main part");
    (Options::default().strict().parse(&data).unwrap(), read(&blob).unwrap())
}
pub(super) fn sequence(container: &El) -> Vec<&str> {
    container.elements().map(|e| e.name.as_str()).collect()
}

#[test]
fn line_count_requires_nonzero_interval() {
    for spec in ["", "w:countBy='0'"] {
        let doc = sections(&[&format!("<w:lnNumType w:distance='0' {spec}/>")]);
        let (xml, reloaded) = save(&doc);
        assert!(xml.find("w:lnNumType").is_none());
        for d in [&doc, &reloaded] {
            assert!(d.last_section.line_numbers.is_none());
        }
    }
}
#[test]
fn section_counter_starts_at_one() {
    let doc = sections(&["<w:lnNumType w:restart='newSection' w:distance='0' w:start='0' w:countBy='1'/>"]);
    let (xml, reloaded) = save(&doc);
    assert_eq!(xml.find("w:lnNumType").unwrap().attr_u32("w:countBy"), Some(1));
    for d in [&doc, &reloaded] {
        let n = d.last_section.line_numbers.as_ref().unwrap();
        assert_eq!((n.count_by, n.start, n.distance, n.restart), (1, 1, 0., LineNumberRestart::Section));
    }
}
#[test]
fn counter_style_and_columns_across_saves() {
    use skaf_docs_model::{CharProps, Rgb, Style, StyleKind, TextColor};
    let color = TextColor::explicit(Rgb(192, 0, 0));
    let mut source = Document::from_text("North\nSouth\nEast");
    let format = LineNumbering { start: 3, distance: 21.6, count_by: 5, restart: LineNumberRestart::Continuous };
    source.last_section.columns.count = 2;
    source.last_section.columns.space = 36.;
    source.last_section.line_numbers = Some(format.clone());
    let style = Style {
        name: "Line Number".into(),
        id: "Zeilennummer".into(),
        kind: StyleKind::Character,
        chr: CharProps { italic: Some(true), color: Some(color), size: Some(8.), ..CharProps::default() },
        ..Style::default()
    };
    std::sync::Arc::make_mut(&mut source.styles).upsert(style);
    for _ in 0..2 {
        source = save(&source).1;
        let s = source.styles.find("line number").unwrap();
        assert_eq!(s.id, "Zeilennummer");
        assert_eq!(s.chr.italic, Some(true));
        assert_eq!(s.chr.color, Some(color));
        assert_eq!(s.chr.size, Some(8.));
        assert_eq!(source.last_section.columns.count, 2);
        assert_eq!(source.last_section.line_numbers.as_ref(), Some(&format));
    }
}
#[test]
fn omitted_page_format_stays_implicit() {
    assert!(save(&sections(&[""])).0.find("w:pgNumType").is_none());
}
#[test]
fn explicit_decimal_keeps_its_presence() {
    let (xml, _) = save(&sections(&["<w:pgNumType w:fmt='decimal'/>"]));
    let node = xml.find("w:pgNumType").unwrap();
    assert_eq!(node.attr("w:fmt"), Some("decimal"));
    assert!(!node.has_attr("w:start"));
}
#[test]
fn zero_and_nonzero_page_starts() {
    for (value, fmt) in [(0, "decimal"), (3, "upperRoman")] {
        let source = sections(&[&format!("<w:pgNumType w:start='{value}' w:fmt='{fmt}'/>")]);
        let (xml, copy) = save(&source);
        let property = xml.find("w:pgNumType").unwrap();
        assert_eq!(property.attr("w:fmt"), Some(fmt));
        assert_eq!(property.attr("w:start").unwrap(), value.to_string());
        for doc in [&source, &copy] {
            assert_eq!(doc.last_section.page_num_start, Some(value));
        }
    }
}
#[test]
fn protection_is_tristate_and_precedes_title_page() {
    let source = sections(&["<w:formProt/><w:titlePg/>", "<w:formProt w:val='0'/>", ""]);
    let (xml, copy) = save(&source);
    for doc in [&source, &copy] {
        let flags: Vec<_> = doc.sections().iter().map(|(_, sect)| sect.form_prot).collect();
        assert_eq!(flags, [Some(true), Some(false), None]);
    }
    let props: Vec<_> = xml.find_all("w:sectPr").collect();
    assert!(sequence(props[0]).windows(2).any(|w| w == ["w:formProt", "w:titlePg"]));
    assert!(props[0].child("w:formProt").unwrap().attrs.is_empty());
    assert_eq!(props[1].child_attr("w:formProt", "w:val"), Some("0"));
    assert_eq!(xml.find_all("w:formProt").count(), 2);
}
#[test]
fn vertical_placement_defaults_to_top() {
    use PageVAlign::*;
    let specs = ["both", "center", "bottom", "top", "sideways"].map(|v| format!("<w:vAlign w:val='{v}'/>"));
    let source = sections(&specs.each_ref().map(String::as_str));
    let (xml, copy) = save(&source);
    for doc in [&source, &copy] {
        let values: Vec<_> = doc.sections().iter().map(|(_, sect)| sect.valign).collect();
        assert_eq!(values, [Justify, Center, Bottom, Top, Top]);
    }
    let saved: Vec<_> = xml.find_all("w:vAlign").map(|v| v.attr("w:val").unwrap()).collect();
    assert_eq!(saved, ["both", "center", "bottom"]);
}
#[test]
fn invalid_settings_are_not_reintroduced_on_write() {
    let mut doc =
        sections(&["<w:paperSrc w:other='-1' w:first='65536'/><w15:footnoteColumns w:val='0'/><w:pgNumType w:chapSep='invalid' w:chapStyle='256'/>"]);
    for _ in 0..2 {
        let (xml, _) = save(&doc);
        for tag in ["w:paperSrc", "w15:footnoteColumns", "w:noEndnote"] {
            assert!(xml.find(tag).is_none());
        }
        for e in xml.descendants() {
            assert!(!e.has_attr("w:chapSep") && !e.has_attr("w:chapStyle"));
        }
        doc.last_section.footnote_columns = Some(0);
    }
}
#[test]
fn paper_source_notes_and_chapter_numbers_use_independent_sections() {
    let mut doc = sections(&[
        "<w:paperSrc w:other=' 260 ' w:first=' +261 '/><w:noEndnote/><w15:footnoteColumns w:val='2'/><w:pgNumType w:chapSep='hyphen' w:fmt='decimal' w:chapStyle='1'/>",
        "<w:paperSrc w:other='34' w:first='12'/><w:noEndnote w:val='0'/><w15:footnoteColumns w:val='3'/><w:pgNumType w:chapSep='colon' w:fmt='upperRoman' w:chapStyle='10'/>",
    ]);
    for _ in 0..2 {
        let json = serde_json::to_vec(&doc).unwrap();
        let (xml, restored) = save(&serde_json::from_slice(&json).unwrap());
        doc = restored;
        assert!(xml.has_attr("xmlns:w15"));
        assert_eq!(xml.attr("mc:Ignorable"), Some("w14 w15 wp14 w16du"));
        let groups: Vec<_> = xml.find_all("w:sectPr").collect();
        assert_eq!(groups.len(), 2);
        for (i, (first, other, columns, style, sep, endnote)) in
            [("261", "260", "2", "1", "hyphen", None), ("12", "34", "3", "10", "colon", Some("0"))].into_iter().enumerate()
        {
            let group = groups[i];
            assert_eq!(group.child_attr("w:paperSrc", "w:first"), Some(first));
            assert_eq!(group.child_attr("w:paperSrc", "w:other"), Some(other));
            assert_eq!(group.child_attr("w15:footnoteColumns", "w:val"), Some(columns));
            assert_eq!(group.child_attr("w:pgNumType", "w:chapStyle"), Some(style));
            assert_eq!(group.child_attr("w:pgNumType", "w:chapSep"), Some(sep));
            assert_eq!(group.child("w:noEndnote").unwrap().attr("w:val"), endnote);
        }
    }
}
#[test]
fn paragraph_alignment_and_property_order() {
    use skaf_docs_model::props::TextAlignment::*;
    let mut body = String::new();
    for v in ["top", "center", "baseline", "bottom", "auto", "sideways", ""] {
        let mut properties = El::new("w:pPr");
        if v == "top" {
            properties.push(El::new("w:jc").with_attr("w:val", "center"));
        }
        if !v.is_empty() {
            properties.push(El::new("w:textAlignment").with_attr("w:val", v));
        }
        if v == "top" {
            properties.push(El::new("w:outlineLvl").with_attr("w:val", 1));
        }
        body.push_str(&format!("<w:p>{}<w:r><w:t>Sample</w:t></w:r></w:p>", properties.to_xml()));
    }
    let source = load(&body);
    let (xml, copy) = save(&source);
    for doc in [&source, &copy] {
        let values: Vec<_> = doc.body.iter().filter_map(|b| b.as_para()).map(|p| p.props.text_alignment).collect();
        assert_eq!(values, [Some(Top), Some(Center), Some(Baseline), Some(Bottom), Some(Auto), None, None]);
    }
    let tags = sequence(xml.find("w:pPr").unwrap());
    assert!(tags.windows(3).any(|w| w == ["w:jc", "w:textAlignment", "w:outlineLvl"]));
    let names: Vec<_> = xml.find_all("w:textAlignment").map(|n| n.attr("w:val").unwrap()).collect();
    assert_eq!(names, ["top", "center", "baseline", "bottom", "auto"]);
}
#[test]
fn emphasis_marks_merge_unknown_into_none() {
    use skaf_docs_model::props::EmphasisMark as Mark;
    let mut body = String::from("<w:p>");
    for v in ["dot", "comma", "circle", "underDot", "none", "sparkle"] {
        body.push_str(&format!("<w:r><w:rPr><w:cs/><w:em w:val='{v}'/><w:lang w:val='ja-JP'/></w:rPr><w:t>{v}</w:t></w:r>"));
    }
    body.push_str("</w:p>");
    let source = load(&body);
    let (xml, copy) = save(&source);
    for doc in [&source, &copy] {
        let runs = &doc.body[0].as_para().unwrap().runs;
        let marks: Vec<_> = runs.iter().map(|r| r.props.emphasis).collect();
        assert_eq!(marks, [Mark::Dot, Mark::Comma, Mark::Circle, Mark::UnderDot, Mark::None].map(Some));
    }
    let pr = xml.find_all("w:rPr").find(|p| p.child_attr("w:em", "w:val") == Some("underDot")).unwrap();
    assert!(sequence(pr).windows(3).any(|w| w == ["w:cs", "w:em", "w:lang"]));
}
