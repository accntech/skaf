//! Compare explicit formatting, style inheritance and revision metadata on
//! import and after each edit-free save.
use super::{
    MAIN, Package,
    border_lines::{fixture, paragraph, run},
};
use skaf_docs_model::{Document, props::EmphasisMark};

const STYLES: &str = "word/styles.xml";

fn cycles(body: &str, styles: &str, inspect: impl Fn(&Document, &Package)) {
    let mut doc = fixture(body, Some(styles), &[]);
    for pass in 0..=2 {
        let package = Package::save(&doc);
        inspect(&doc, &package);
        if pass < 2 {
            doc = package.open();
        }
    }
}

#[test]
fn paragraph_adjust_right_indent_inherits_from_style() {
    let defs = r#"<w:style w:styleId="Normal" w:type="paragraph" w:default="1"><w:name w:val="Normal"/><w:pPr><w:adjustRightInd/></w:pPr></w:style>"#;
    let body = paragraph(r#"<w:adjustRightInd w:val="0"/>"#, "Exact margin") + &paragraph("", "Use style");
    cycles(&body, defs, |doc, package| {
        for (index, direct) in [Some(false), None].into_iter().enumerate() {
            let props = &doc.body[index].as_para().unwrap().props;
            assert_eq!(props.adjust_right_indent, direct);
            assert_eq!(doc.styles.resolve_para(props).adjust_right_indent, index == 1);
        }
        assert!(package.text(MAIN).contains(r#"<w:adjustRightInd w:val="0"/>"#));
        assert!(package.text(STYLES).contains("<w:adjustRightInd/>"));
    });
}

fn variant(id: &str, properties: &str) -> String {
    format!(r#"<w:style w:styleId="{id}" w:type="character"><w:rPr>{properties}</w:rPr></w:style>"#)
}

#[test]
fn run_and_style_snap_to_grid_and_web_hidden_survive_two_saves() {
    let yes = "<w:snapToGrid/><w:webHidden/>";
    let no = r#"<w:snapToGrid w:val="0"/><w:webHidden w:val="0"/>"#;
    let styles = variant("Grid", yes) + &variant("Free", no);
    let base = r#"<w:rStyle w:val="Grid"/>"#;
    let runs = [
        run(base, "via style"),
        run(yes, "via run"),
        run(&format!("{base}{no}"), "cancel"),
        run(r#"<w:rStyle w:val="Free"/><w:vanish/>"#, "hidden everywhere"),
        run("", "plain"),
    ];
    cycles(&format!("<w:p>{}</w:p>", runs.concat()), &styles, |doc, pkg| {
        let para = doc.body[0].as_para().unwrap();
        assert_eq!(para.runs.len(), 5);
        for (index, flag) in [None, Some(true), Some(false), None, None].into_iter().enumerate() {
            let c = &para.runs[index].props;
            assert_eq!((c.snap_to_grid, c.web_hidden), (flag, flag));
            assert_eq!(doc.styles.resolve_char(None, c).hidden, index == 3);
        }
        for path in [MAIN, STYLES] {
            assert!(pkg.text(path).contains(yes));
            assert!(pkg.text(path).contains(no));
        }
        assert!(pkg.text(MAIN).contains("<w:vanish/>"));
        assert!(para.text.contains("hidden everywhere"));
    });
}

#[test]
fn run_and_style_emphasis_marks_survive_two_saves() {
    let values = [
        ("dot", EmphasisMark::Dot),
        ("comma", EmphasisMark::Comma),
        ("circle", EmphasisMark::Circle),
        ("underDot", EmphasisMark::UnderDot),
        ("none", EmphasisMark::None),
    ];
    let mut styles = String::new();
    let mut body = String::from("<w:p>");
    let mut targets = Vec::new();
    for (name, mark) in values {
        let tag = format!(r#"<w:em w:val="{name}"/>"#);
        let id = format!("Accent_{name}");
        styles += &variant(&id, &tag);
        body += &run(&format!(r#"<w:rStyle w:val="{id}"/>"#), "inherited");
        targets.push((Some(id), None, mark));
        body += &run(&tag, "explicit");
        targets.push((None, Some(mark), mark));
    }
    body += &run(r#"<w:rStyle w:val="Accent_dot"/><w:em w:val="none"/>"#, "reset");
    targets.push((Some("Accent_dot".into()), Some(EmphasisMark::None), EmphasisMark::None));
    body += &run("", "ordinary");
    targets.push((None, None, EmphasisMark::None));
    body += "</w:p>";
    cycles(&body, &styles, |doc, pkg| {
        let para = doc.body[0].as_para().unwrap();
        assert_eq!(para.runs.len(), targets.len());
        assert!(para.text.contains("inherited"));
        for (run, expected) in para.runs.iter().zip(&targets) {
            let c = &run.props;
            assert_eq!(&(c.style.clone(), c.emphasis, doc.styles.resolve_char(None, c).emphasis), expected);
        }
        for (name, mark) in values {
            assert_eq!(doc.styles.get(&format!("Accent_{name}")).unwrap().chr.emphasis, Some(mark));
            for path in [MAIN, STYLES] {
                assert!(pkg.text(path).contains(&format!(r#"<w:em w:val="{name}"/>"#)));
            }
        }
    });
}

#[test]
fn style_paragraph_and_run_changes_keep_independent_authors() {
    let mut style = String::from(r#"<w:style w:type="paragraph" w:styleId="Callout"><w:name w:val="Callout"/>"#);
    for (kind, author, id, current, prior) in
        [("pPr", "Rae", 7, r#"<w:jc w:val="center"/>"#, r#"<w:jc w:val="right"/>"#), ("rPr", "Lee", 8, "<w:b/>", "<w:i/>")]
    {
        style += &format!(
            r#"<w:{kind}>{current}<w:{kind}Change w:author="{author}" w:id="{id}" w:date="2025-01-0{id}T12:00:00Z"><w:{kind}>{prior}</w:{kind}></w:{kind}Change></w:{kind}>"#
        );
    }
    style += "</w:style>";
    cycles("<w:p/>", &style, |doc, pkg| {
        let item = doc.styles.get("Callout").unwrap();
        let tree = pkg.xml(STYLES);
        for (element, rev, author) in [
            ("w:pPrChange", item.para_change.as_ref().unwrap().edit.revision, "Rae"),
            ("w:rPrChange", item.chr_change.as_ref().unwrap().edit.revision, "Lee"),
        ] {
            assert_eq!(doc.revisions[rev as usize].author, author);
            assert_eq!(tree.find(element).unwrap().attr("w:author"), Some(author));
        }
    });
}

#[test]
fn old_style_paragraph_properties_get_heading_and_list_normalization() {
    let base =
        r#"<w:style w:styleId="Normal" w:type="paragraph"><w:name w:val="Normal"/><w:pPr><w:numPr><w:numId w:val="12"/></w:numPr></w:pPr></w:style>"#;
    let edit = r#"<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="5"/><w:pPrChange w:author="Jen" w:id="9"><w:pPr><w:numPr><w:ilvl w:val="3"/></w:numPr></w:pPr></w:pPrChange></w:pPr></w:style>"#;
    cycles("<w:p/>", &format!("{edit}{base}"), |doc, _| {
        let item = doc.styles.get("Heading2").unwrap();
        let before = &item.para_change.as_ref().unwrap().edit.previous;
        assert_eq!((item.para.outline_level, before.outline_level), (Some(5), Some(1)));
        assert_eq!(before.numbering.map(|v| (v.num(), v.level())), Some((12, 3)));
        assert!(item.old_numbering_from_base);
    });
}
