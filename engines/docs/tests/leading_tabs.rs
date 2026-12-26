//! Measure caret placement before and after saving two leading tab stops.
use skaf_docs_archive::{Compression, Writer};
use skaf_docs_docx::{read, write};
use skaf_docs_layout::{LayoutCache, LayoutOptions, layout};
use skaf_docs_model::{Document, Pos};

type Stops = [(&'static str, u16); 2];
const EDGE: Stops = [("center", 5018), ("left", 8625)];
const LABEL: &str = "Synthetic greeting";

fn fixture(label: &str, stops: Stops) -> Document {
    let mut tabs = String::new();
    for (kind, position) in stops {
        tabs.push_str(&format!("<w:tab w:pos='{position}' w:val='{kind}'/>"));
    }
    let font = "<w:rPr><w:rFonts w:hAnsi='Source Sans 3' w:ascii='Source Sans 3'/><w:sz w:val='28'/></w:rPr>";
    let line = |settings: &str, content: &[&str]| {
        let mut result = format!("<w:p><w:pPr>{settings}<w:spacing w:after='0' w:before='0'/>{font}</w:pPr>");
        for run in content {
            result.push_str(&format!("<w:r>{font}{run}</w:r>"));
        }
        result + "</w:p>"
    };
    let first = line(&format!("<w:tabs>{tabs}</w:tabs><w:ind w:firstLine='539'/>"), &["<w:tab/>", "<w:tab/>", &format!("<w:t>{label}</w:t>")]);
    let next = line("", &["<w:t>Next line</w:t>"]);
    let section = "<w:sectPr><w:pgSz w:h='16838' w:w='11906'/><w:pgMar w:left='1440' w:right='1440' w:bottom='1440' w:top='1440'/></w:sectPr>";
    let xml = format!(
        "<w:document xmlns:w='http://schemas.openxmlformats.org/wordprocessingml/2006/main'><w:body>{first}{next}{section}</w:body></w:document>"
    );
    let mut zip = Writer::new();
    zip.add("word/document.xml", xml.as_bytes(), Compression::Deflated).unwrap();
    zip.add("_rels/.rels",b"<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Id='doc' Target='word/document.xml' Type='http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument'/></Relationships>",Compression::Deflated).unwrap();
    read(&zip.finish().unwrap()).unwrap()
}
fn verify(doc: &Document, label: &str, aligned: impl Fn(f32, f32) -> f32, expected: f32) {
    let paragraph = doc.body[0].as_para().unwrap();
    assert_eq!(paragraph.text.strip_prefix("\t\t"), Some(label));
    assert_eq!(paragraph.props.tabs.as_ref().unwrap().len(), 2);
    assert!((paragraph.props.indent_first.unwrap() - 539. / 20.).abs() < 0.01);
    let pages = layout(doc, &mut LayoutCache::new(), &LayoutOptions::default());
    assert_eq!(pages.pages.len(), 1);
    let left = pages.caret(&Pos::body(0, 2)).unwrap();
    let right = pages.caret(&Pos::body(0, paragraph.text.len())).unwrap();
    let next = pages.caret(&Pos::body(1, 0)).unwrap();
    let observed = aligned(left.x, right.x);
    assert!((expected - observed).abs() < 0.1, "{label} at {observed}, expected {expected}");
    assert!((next.x - 72.).abs() < 0.01 && next.top > left.top);
}
#[test]
fn wrapped_word_uses_the_center_stop() {
    let mut current = fixture(LABEL, EDGE);
    for _ in 0..3 {
        verify(&current, LABEL, |x, y| 0.5 * (x + y), 72. + 5018. / 20.);
        current = read(&write(&current).unwrap()).unwrap();
    }
}
#[test]
fn content_that_fits_uses_the_second_left_stop() {
    for (label, stops) in [("Hi", EDGE), (LABEL, [("left", 2160), ("left", 4320)])] {
        let doc = fixture(label, stops);
        verify(&doc, label, |x, _| x, 72. + f32::from(stops[1].1) / 20.);
    }
}
