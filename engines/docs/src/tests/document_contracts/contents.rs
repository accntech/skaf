use super::*;
use skaf_docs_model::{
    Block, BuildingBlock, CharProps, InlineObject, Paragraph, Path, Table, para_block,
    props::{NumRef, TabAlign, TabLeader, TabStop},
};

fn toc_heading(code: &str) -> Paragraph {
    let mut p = Paragraph::with_text("Directory", CharProps::default()).styled("TOCHeading");
    let field = InlineObject::Field { instr: code.into(), result: String::new(), form: String::new(), dirty: true, locked: false, code: false };
    p.insert_object(p.len(), field, &CharProps::default()).unwrap();
    p
}

#[test]
fn table_of_contents_tracks_nested_headings_and_their_printed_pages() {
    let table = |blocks| {
        let mut t = Table::new(1, 1, 200.);
        t.rows[0].cells[0].blocks = blocks;
        Arc::new(Block::Grid(t))
    };
    let entry = |title: &str, style: &str| para_block(Paragraph::with_text(title, CharProps::default()).styled(style));
    let mut indirect = Paragraph::with_text("Lake", CharProps::default());
    indirect.props.outline_level = Some(1);
    let mut d = Document::new();
    d.body = vec![
        table(vec![entry("River", "Heading1")]),
        para_block(toc_heading(r#"TOC \o "1-3" \h \u"#)),
        entry("\x0c", "Normal"),
        table(vec![para_block(indirect), table(vec![entry("Pond", "Heading3")]), entry("Details", "Normal")]),
    ];
    let mut e = Session::new(roundtrip(&d));
    for command in ["references.updateToc", "references.updateFields"] {
        action(&mut e, command);
        let view = e.layout();
        let names = e.doc.bookmarks();
        let items: Vec<_> =
            e.doc.body.iter().filter_map(|b| b.as_para()).filter(|p| matches!(p.props.style.as_deref(), Some("TOC1" | "TOC2" | "TOC3"))).collect();
        assert_eq!(items.len(), 3);
        assert_eq!(names.iter().filter(|(name, _)| name.starts_with("_Toc")).count(), 3);
        let mut actual = Vec::new();
        for (item, caption) in items.iter().zip(["River", "Lake", "Pond"]) {
            let payload = item.plain_text();
            assert!(payload.starts_with(caption));
            let page = payload.rsplit_once('\t').unwrap().1.parse::<u32>().unwrap();
            let reference = item.props_of_char(0).link.as_deref().unwrap().trim_start_matches('#');
            let target = &names.iter().find(|v| v.0 == reference).unwrap().1;
            assert!(target.path.depth() > 0);
            assert_eq!(e.doc.para_at(target).unwrap().plain_text(), caption);
            assert_eq!(view.pages[view.caret(target).unwrap().page].number, page);
            actual.push(page);
        }
        assert!(actual[1] > actual[0]);
        assert_eq!(action(&mut e, "link.targets")["headings"], json!([]));
        assert!(e.doc.body[1].as_para().is_some());
    }
}

#[test]
fn regenerating_numbered_contents_retains_direct_title_and_page_stops() {
    let mut d = Document::from_text("Directory\n\n1.\tHill\t8\nHill\nValley");
    d.body[0] = para_block(toc_heading(r#"TOC \o "1-2""#));
    d.last_section.page_w = 240.;
    d.last_section.margin_left = 20.;
    d.last_section.margin_right = 20.;
    let entry = TabStop { pos: 28., appearance: From::from((TabAlign::Left, TabLeader::None)) };
    let page = TabStop { pos: 199.5, appearance: From::from((TabAlign::Right, TabLeader::Dot)) };
    Arc::make_mut(&mut d.styles).get_mut("TOC2").unwrap().para.tabs = Some(vec![page]);
    let num = Arc::make_mut(&mut d.numbering).add_list(skaf_docs_model::ListKind::Numbered);
    for i in 1..5 {
        let attrs = &mut d.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props;
        if i < 3 {
            attrs.style = Some("TOC2".into());
            attrs.tabs = Some(if i == 1 { vec![page] } else { vec![entry, page] });
        } else {
            attrs.style = Some("Heading2".into());
            attrs.numbering = Some(NumRef::new(num, 0));
        }
    }
    let saved = roundtrip(&d);
    for id in ["references.updateFields", "references.toc", "references.updateToc"] {
        let mut e = Session::new(saved.clone());
        action(&mut e, id);
        let pages = e.layout();
        let mut count = 0;
        for (i, block) in e.doc.body.iter().enumerate() {
            let Some(p) = block.as_para().filter(|p| p.props.style.as_deref() == Some("TOC2")) else { continue };
            assert!(p.props.tabs.as_ref().unwrap().contains(&entry));
            let caret = |off| pages.caret(&Pos::body(i, off)).unwrap();
            let title = caret(p.text.find('\t').unwrap() + 1);
            let number = caret(p.text.rfind('\t').unwrap() + 1);
            assert_eq!((title.page, title.top), (number.page, number.top));
            assert!((title.x - 48.).abs() < 1. && number.x > 190.);
            count += 1;
        }
        assert_eq!(count, 2);
    }
}

#[test]
fn glossary_changes_roundtrip_and_session_only_entries_stay_local() {
    let mut doc = Document::new();
    for (name, gallery, body) in [("Closing", "docParts", "Best wishes, Lea"), ("Notice", "autoTxt", "Draft only.")] {
        doc.glossary.push(BuildingBlock {
            name: name.into(),
            gallery: gallery.into(),
            category: "General".into(),
            blocks: vec![para_block(Paragraph::with_text(body, CharProps::default()))],
            ..Default::default()
        });
    }
    let mut e = Session::new(roundtrip(&doc));
    let parts = "insert.quickParts";
    for (id, name, content) in [(parts, "Closing", "Best wishes, Lea"), ("insert.autoText", "Notice", "Draft only.")] {
        assert_eq!(action(&mut e, id)["document"], json!([name]));
        run(&mut e, id, json!({"insert":name}));
        assert!(text(&e).contains(content));
    }
    select(&mut e, "Best wishes");
    let choices = run(&mut e, parts, json!({"in":"document","save":"Regards"}));
    assert_eq!(choices["document"], json!(["Closing", "Regards"]));
    assert!(e.dirty && e.building_blocks.is_empty());
    action(&mut e, "edit.undo");
    assert_eq!(e.doc.glossary.len(), 2);
    action(&mut e, "edit.redo");
    let saved = roundtrip(&e.doc);
    let item = saved.glossary.iter().find(|item| item.name == "Regards").unwrap();
    assert_eq!(item.gallery, "docParts");
    assert_eq!(item.blocks[0].as_para().unwrap().text, "Best wishes");
    run(&mut e, parts, json!({"save":"Local"}));
    assert!(e.building_blocks.contains_key("Local"));
    assert_eq!(e.doc.glossary.len(), 3);
    for name in ["Local", "Regards"] {
        run(&mut e, parts, json!({"delete":name}));
    }
    assert!(e.building_blocks.is_empty() && e.doc.glossary.len() == 2);
    assert!(e.run(parts, &json!({"insert":"Regards"})).is_err());
    assert!(e.run(parts, &json!({"in":"document","save":"  "})).is_err());
}
