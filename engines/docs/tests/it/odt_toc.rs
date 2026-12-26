use super::odt_objects::{fixture, roundtrip, xml};
use serde_json::json;
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{Pos, para::OBJ};

fn contents(title: bool, styles: Option<&str>) -> Session {
    let title = if title {
        "<text:index-title text:name='title'><text:p text:style-name='Contents_20_Heading'>Guide</text:p></text:index-title>"
    } else {
        ""
    };
    let cache = if styles.is_some() {
        "<text:p text:style-name='Contents_20_1'>1. Survey<text:tab/>2</text:p><text:p text:style-name='Contents_20_2'>1.1. Rivers<text:tab/>2</text:p>"
    } else {
        "<text:p text:style-name='Contents_20_1'>Draft<text:tab/>7</text:p>"
    };
    let mut body = format!(
        "<text:table-of-content text:name='Guide'><text:table-of-content-source text:outline-level='2'/><text:index-body>{title}{cache}</text:index-body></text:table-of-content>"
    );
    for (level, heading) in [(1, "Survey"), (2, "Rivers"), (3, "Tributaries")] {
        body += &format!("<text:h text:outline-level='{level}'>{heading}</text:h><text:p>Field notes.</text:p>");
    }
    let parts: Vec<_> = styles.map(|s| ("styles.xml", s.as_bytes())).into_iter().collect();
    Session::new(io::open_bytes("guide.odt", &fixture(&body, "", &parts)).expect("read guide"))
}

fn entries(session: &Session) -> Vec<String> {
    let mut names = Vec::new();
    for p in session.doc.body.iter().filter_map(|block| block.as_para()) {
        if let Some(style) = p.props.style.as_deref()
            && style.starts_with("TOC")
            && style != "TOCHeading"
        {
            let name = p.text.split('\t').next().unwrap_or_default().trim_matches(OBJ);
            if !name.is_empty() {
                names.push(name.to_owned());
            }
        }
    }
    names
}

#[test]
fn saved_contents_can_be_refreshed_with_or_without_a_title() {
    for titled in [false, true] {
        let mut s = contents(titled, None);
        assert_eq!(entries(&s), ["Draft"]);
        for round in 0..2 {
            if round == 1 {
                s = Session::new(roundtrip("guide.odt", &s.doc));
                assert_eq!(entries(&s), ["Survey", "Rivers"]);
            }
            s.run("references.updateToc", &json!({})).expect("rebuild guide");
            assert_eq!(entries(&s), ["Survey", "Rivers"]);
        }
    }
}

#[test]
fn rebuild_indices_from_point_range_and_citation_marks() {
    let alpha = "<text:alphabetical-index text:name='Terms'><text:alphabetical-index-source/><text:index-body><text:p>old listing</text:p></text:index-body></text:alphabetical-index><text:p>Observe <text:alphabetical-index-mark text:string-value='plumes'/>the <text:alphabetical-index-mark-start text:id='r'/>craters<text:alphabetical-index-mark-end text:id='r'/> today.</text:p>";
    let bib = "<text:p>See <text:bibliography-mark text:identifier='K24' text:bibliography-type='book' text:title='Lunar Caverns' text:author='Ives, Kit' text:year='2024'>[K24]</text:bibliography-mark></text:p><text:bibliography text:name='Reading'><text:bibliography-source/><text:index-body><text:p>old listing</text:p></text:index-body></text:bibliography>";
    for (source, alphabetical) in [(alpha, true), (bib, false)] {
        let mut s = Session::new(io::open_bytes("references.odt", &fixture(source, "", &[])).expect("index source"));
        s.run("references.updateIndex", &json!({})).expect("rebuild index");
        let paragraphs: Vec<_> = s.doc.body.iter().filter_map(|b| b.as_para()).map(|p| p.text.replace(OBJ, "")).collect();
        assert!(!paragraphs.iter().any(|p| p.contains("old listing")));
        if alphabetical {
            for term in ["craters", "plumes"] {
                assert!(paragraphs.iter().any(|p| p.starts_with(term)), "{paragraphs:?}");
            }
        } else {
            assert!(paragraphs.iter().any(|p| p.contains("Lunar Caverns")));
        }
    }
}

#[test]
fn numbered_titles_start_before_the_page_number_stop_and_share_its_line() {
    let mut list = String::new();
    let mut para = String::new();
    for (level, tab, indent) in [(1, "8mm", "0mm"), (2, "11mm", "5mm")] {
        list += &format!(
            "<text:outline-level-style text:level='{level}' text:display-levels='{level}' style:num-format='1' style:num-suffix='.'><style:list-level-properties text:list-level-position-and-space-mode='label-alignment'><style:list-level-label-alignment text:label-followed-by='listtab' text:list-tab-stop-position='{tab}' fo:margin-left='{tab}' fo:text-indent='-{tab}'/></style:list-level-properties></text:outline-level-style>"
        );
        para += &format!(
            "<style:style style:display-name='Contents {level}' style:name='Contents_20_{level}' style:family='paragraph'><style:paragraph-properties fo:margin-left='{indent}'><style:tab-stops><style:tab-stop style:type='right' style:leader-text='.' style:leader-style='dotted' style:position='169mm'/></style:tab-stops></style:paragraph-properties></style:style>"
        );
    }
    let styles = xml(
        "document-styles",
        &format!(
            "<office:styles>{para}<text:outline-style style:name='Outline'>{list}</text:outline-style></office:styles><office:automatic-styles><style:page-layout style:name='A4'><style:page-layout-properties fo:page-width='210mm' fo:page-height='297mm' fo:margin-left='20mm' fo:margin-right='20mm' fo:margin-top='20mm' fo:margin-bottom='20mm'/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name='Standard' style:page-layout-name='A4'/></office:master-styles>"
        ),
    );
    let mut s = contents(false, Some(&styles));
    s.run("references.updateToc", &json!({})).expect("number the guide");
    let layout = s.layout();
    let mut names = Vec::new();
    for (i, block) in s.doc.body.iter().enumerate() {
        let Some(p) = block.as_para() else { continue };
        if !matches!(p.props.style.as_deref(), Some("TOC1" | "TOC2")) {
            continue;
        }
        let Some((number, _)) = p.text.split_once('\t') else {
            continue;
        };
        let at = |offset| layout.caret(&Pos::body(i, offset)).expect("TOC caret");
        let (title, last) = (at(number.len() + 1), at(p.len()));
        assert_eq!((title.page, title.top), (last.page, last.top));
        assert!(title.x < 200., "{title:?}");
        names.push(["Survey", "Rivers"].into_iter().find(|name| p.plain_text().contains(name)).expect("entry title"));
    }
    assert_eq!(names, ["Survey", "Rivers"]);
}
