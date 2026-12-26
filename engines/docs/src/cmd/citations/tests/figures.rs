use super::*;

fn caption(s: &mut Session, needle: &str, label: &str, title: &str) {
    pick(s, needle);
    command(s, "references.caption", json!({"text":title,"label":label}));
}

fn list_figures(s: &mut Session, args: Value) {
    command(s, "references.tableOfFigures", args);
}

fn rows(s: &Session) -> Vec<(String, Option<TabLeader>)> {
    s.doc
        .body
        .iter()
        .filter_map(|block| block.as_para())
        .filter(|para| para.props.style.as_deref() == Some(ENTRY_STYLE))
        .map(|para| (para.plain_text(), para.props.tabs.as_ref().and_then(|tabs| tabs.last()).map(|tab| tab.appearance.leader)))
        .collect()
}

fn entries(s: &Session) -> Vec<String> {
    rows(s).into_iter().map(|(entry, _)| entry).collect()
}

fn ref_for(s: &mut Session, to: &str, target: &str, show: Option<&str>) {
    let mut params = json!({"to":to,"target":target});
    if let Some(show) = show {
        params["show"] = json!(show);
    }
    command(s, "insert.crossReference", params);
}

fn target_text(s: &Session, name: &str) -> Option<String> {
    crate::cmd::references::bookmark_text(&s.doc, name)
}

#[test]
fn index_captions_and_cross_references_all_remain_live() {
    let mut s = editor("Harbors matter.\nShips arrive.\nRecords");
    for word in ["Harbors", "Ships"] {
        pick(&mut s, word);
        action(&mut s, "references.markEntry");
    }
    tail(&mut s, true);
    action(&mut s, "references.index");
    let list = text(&s);
    for expected in ["Harbors, 1", "Ships, 1"] {
        assert!(list.contains(expected), "{list}");
    }
    action(&mut s, "caret.docStart");
    command(&mut s, "references.caption", json!({"label":"Figure","text":"The harbor"}));
    tail(&mut s, false);
    list_figures(&mut s, json!({}));
    assert!(text(&s).contains("Figure 1: The harbor\t1"));
    assert_eq!(command(&mut s, "insert.crossReference", json!({"to":"figure"})).as_array().unwrap().len(), 1);
    ref_for(&mut s, "figure", "Figure 1", Some("number"));
    let (name, _) = s.doc.bookmarks().into_iter().find(|(name, _)| name.starts_with("_Ref")).unwrap();
    assert_eq!(target_text(&s, &name).as_deref(), Some("Figure 1"));
    let field_instruction = format!("REF {name} \\h");
    assert!(fields(&s).contains(&(field_instruction.as_str(), "Figure 1")));
}

#[test]
fn custom_caption_targets_match_full_labels_and_accept_nondecimal_sequences() {
    let mut s = editor("Ceramic\nLead \nStone\nCopper\nSee ");
    for (subject, label, style) in [("Ceramic", "Artifact", "ARABIC"), ("Stone", "Photo Plate", "ROMAN"), ("Copper", "Chart", "ALPHABETIC")] {
        pick(&mut s, subject);
        command(&mut s, "references.caption", json!({"label":label,"text":subject,"format":style}));
    }
    assert_eq!(caption_labels(&s), ["Artifact", "Photo Plate", "Chart"]);
    assert_eq!(command(&mut s, "insert.crossReference", json!({"to":"label:Artifact"})), json!(["Artifact 1: Ceramic"]));
    for name in ["label:", "label:Art", "label:Figure"] {
        assert!(ref_targets(&s, name).is_empty());
    }
    for name in ["label:Artifact", "label:Photo Plate", "label:Chart"] {
        assert_eq!(ref_targets(&s, name).len(), 1);
    }
    tail(&mut s, false);
    ref_for(&mut s, "label:Artifact", "Artifact 1", Some("number"));
    typing(&mut s, " and ");
    ref_for(&mut s, "label:Photo Plate", "Photo Plate I", Some("number"));
    assert!(text(&s).ends_with("See Artifact 1 and Photo Plate I"));
}

#[test]
fn caption_style_inheritance_is_followed_through_docx() {
    let mut s = editor("W1\nW2\nW3\nW4\nW5\nNote\nGrid\nStone\nTarget");
    for n in 1..=6 {
        let body = if n == 6 { "Note".into() } else { format!("W{n}") };
        caption(&mut s, &body, "Example", &format!("Work {n}"));
    }
    caption(&mut s, "Grid", "Table", "Grid plan");
    caption(&mut s, "Stone", "Plate", "Cut stone");
    for (name, based_on) in [("Caption Base", "Caption"), ("Caption Variant", "Caption Base"), ("Aside", "Normal")] {
        command(&mut s, "styles.create", json!({"name":name,"basedOn":based_on,"fromSelection":false}));
    }
    let ids = ["Caption Base", "Caption Variant", "Aside"].map(|name| s.doc.styles.find(name).unwrap().id.clone());
    for route in s.doc.para_paths(StoryRef::Body) {
        let para = s.doc.para_mut(StoryRef::Body, &route).unwrap();
        let wording = para.plain_text();
        let style = if wording.starts_with("Example 1:") || wording.starts_with("Example 2:") {
            Some(&ids[0])
        } else if wording.starts_with("Example 3:") || wording.starts_with("Table 1:") {
            Some(&ids[1])
        } else if wording.starts_with("Example 6:") || wording.starts_with("Plate 1:") {
            Some(&ids[2])
        } else {
            None
        };
        if let Some(style) = style {
            para.props.style = Some(style.clone());
        }
    }
    let mut s = reopen(&s);
    let expected = (1..=5).map(|n| format!("Example {n}: Work {n}")).collect::<Vec<_>>();
    assert_eq!(command(&mut s, "insert.crossReference", json!({"to":"label:Example"})), json!(expected));
    assert_eq!(command(&mut s, "insert.crossReference", json!({"to":"table"})), json!(["Table 1: Grid plan"]));
    assert_eq!(caption_labels(&s), ["Example", "Table"]);
    tail(&mut s, false);
    list_figures(&mut s, json!({"label":"Example","pageNumbers":false}));
    assert_eq!(entries(&s), expected);
}

#[test]
fn figure_list_instructions_and_layout_are_configurable() {
    for (request, instruction) in [
        (json!({}), r#"TOC \c "Figure""#),
        (json!({"label":"Table","includeLabel":false}), r#"TOC \a "Table""#),
        (json!({"pageNumbers":false}), r#"TOC \c "Figure" \n"#),
        (json!({"rightAlign":false}), r#"TOC \c "Figure" \p " ""#),
        (json!({"label":"\"\\ "}), r#"TOC \c "Figure""#),
    ] {
        assert_eq!(figures_instr(&request), instruction);
    }
    for (request, want) in [
        (json!({"includeLabel":false}), "New atlas\t1"),
        (json!({"pageNumbers":false}), "Figure 1: New atlas"),
        (json!({"rightAlign":false,"includeLabel":false}), "New atlas 1"),
    ] {
        let mut s = editor("Atlas\n");
        caption(&mut s, "Atlas", "Figure", "New atlas");
        tail(&mut s, false);
        list_figures(&mut s, request);
        assert_eq!(entries(&s), [want]);
        assert_eq!(rows(&s)[0].1.is_some(), want.contains('\t'));
    }
}

#[test]
fn lists_by_label_refresh_stale_entries_without_changing_leader_styles() {
    let mut s = editor("Tall tower\nBoat\nMountain\nSurvey\n");
    caption(&mut s, "Tall tower", "Figure", "Tower");
    caption(&mut s, "Boat", "Table", "Boats");
    caption(&mut s, "Mountain", "Photo Plate", "Peak");
    tail(&mut s, false);
    list_figures(&mut s, json!({}));
    assert_eq!(entries(&s), ["Figure 1: Tower\t1"]);
    caption(&mut s, "Survey", "Figure", "Survey work");
    assert_eq!(entries(&s), ["Figure 1: Tower\t1"]);
    tail(&mut s, true);
    list_figures(&mut s, json!({"label":"Table","tabLeader":"hyphen"}));
    tail(&mut s, true);
    list_figures(&mut s, json!({"label":"Photo Plate"}));
    let expected = [
        ("Figure 1: Tower\t1", TabLeader::Dot),
        ("Figure 2: Survey work\t1", TabLeader::Dot),
        ("Table 1: Boats\t1", TabLeader::Hyphen),
        ("Photo Plate 1: Peak\t1", TabLeader::Dot),
    ]
    .map(|(line, leader)| (line.to_owned(), Some(leader)));
    assert_eq!(rows(&s), expected);
    assert_eq!(
        fields(&s).into_iter().filter(|(code, _)| code.starts_with("TOC")).map(|(code, _)| code).collect::<Vec<_>>(),
        [r#"TOC \c "Figure""#, r#"TOC \c "Table""#, r#"TOC \c "Photo_Plate""#]
    );
    for refresh in ["references.updateFigures", "references.updateToc"] {
        action(&mut s, refresh);
        assert_eq!(rows(&s), expected);
    }
}

#[test]
fn equation_table_refresh_keeps_the_users_selection() {
    let mut s = editor("Required selection\nSample\nNext\n");
    caption(&mut s, "Sample", "Equation", "First one");
    tail(&mut s, false);
    list_figures(&mut s, json!({"label":"Equation"}));
    assert_eq!(entries(&s), ["Equation 1: First one\t1"]);
    caption(&mut s, "Next", "Equation", "Second one");
    assert_eq!(entries(&s).len(), 1);
    pick(&mut s, "Required selection");
    action(&mut s, "references.updateFigures");
    assert_eq!(entries(&s), ["Equation 1: First one\t1", "Equation 2: Second one\t1"]);
    assert_eq!(s.selected_text(), "Required selection");
}

#[test]
fn imported_figure_list_recognizes_typed_variants_and_replaces_saved_text() {
    let mut s = editor("Figure 1: Typed here\nFigures 2: Irrelevant\nFigure 3 — Alternate\nfigure 4: lowercase\nList");
    for index in 0..4 {
        s.doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.style = Some("Caption".into());
    }
    let p = s.doc.para_mut(StoryRef::Body, &Path::top(4)).unwrap();
    p.props.style = Some("TableofFigures".into());
    p.props.tabs = Some(vec![TabStop::new(380., TabAlign::Right, TabLeader::Hyphen)]);
    p.delete(0, p.len()).unwrap();
    append_imported_field(p, r#"TOC \h \z \a "Figure""#, ImportedField::Saved("Typed here\t1"));
    for _ in 0..2 {
        action(&mut s, "references.updateFigures");
        assert_eq!(entries(&s), ["Typed here\t1", "Alternate\t1", "lowercase\t1"]);
        assert_eq!(rows(&s)[0].1, Some(TabLeader::Hyphen));
        assert_eq!(text(&s).matches("Typed here\t1").count(), 1);
    }
}

#[test]
fn chapter_field_labels_and_sequence_identifiers_are_distinct() {
    let mut s = editor(
        "Subject
Note
",
    );
    let mut imported = Paragraph::new().styled("Caption");
    append_imported_field(&mut imported, r"STYLEREF 1 \s", ImportedField::NoResult);
    imported.push_text(" Example ", &Default::default());
    append_imported_field(&mut imported, r"SEQ Figure \* ARABIC", ImportedField::NoResult);
    imported.push_text(": Drawing", &Default::default());
    s.doc.insert_block(StoryRef::Body, &Path::top(1), Block::Text(imported)).unwrap();
    pick(&mut s, "Subject");
    command(&mut s, "references.caption", json!({"label":"Plate","chapter":1,"separator":"-"}));
    let mut numbered = Paragraph::new().styled("Caption");
    append_imported_field(&mut numbered, r"STYLEREF 1 \s", ImportedField::NoResult);
    numbered.push_text("-", &Default::default());
    append_imported_field(&mut numbered, "SEQ Photo_Plate", ImportedField::NoResult);
    s.doc.body.push(skaf_docs_model::para_block(numbered));
    let labels = caption_labels(&s);
    assert!(labels.iter().any(|label| label == "Example"));
    assert!(labels.iter().any(|label| label == "Plate"));
    assert!(labels.iter().any(|label| label == "Photo Plate"));
    assert!(labels.iter().all(|label| !label.is_empty() && label != "-" && label != "Figure"));
    for (request, count) in [("Figure", 1), ("Example", 0)] {
        let mut view = Session::new(s.doc.clone());
        tail(&mut view, true);
        list_figures(&mut view, json!({"label":request,"includeLabel":false}));
        let found = entries(&view);
        assert_eq!(found.len(), count);
        if let Some(value) = found.first() {
            assert_eq!(value.split('\t').next(), Some("Drawing"));
        }
    }
}

#[test]
fn authority_refresh_includes_new_marks_and_uses_section_page_labels() {
    let case = "Ames v. Cody";
    let mut s = editor("Ames v. Cody set a rule.\nDay v. Owens cited Ames v. Cody again.");
    pick(&mut s, "Day v. Owens");
    action(&mut s, "caret.home");
    command(&mut s, "layout.break", json!({"kind":"page"}));
    command(&mut s, "references.caption", json!({"label":"Figure","text":"Courthouse"}));
    for occurrence in [1, 2] {
        command(&mut s, "select.text", json!({"text":case,"occurrence":occurrence}));
        action(&mut s, "references.markCitation");
    }
    action(&mut s, "caret.docStart");
    command(&mut s, "layout.pageNumberFormat", json!({"format":"lowerRoman","start":1}));
    tail(&mut s, true);
    list_figures(&mut s, json!({}));
    tail(&mut s, true);
    action(&mut s, "references.tableOfAuthorities");
    let old = text(&s);
    assert!(old.contains("Figure 1: Courthouse\tii"), "{old}");
    assert!(old.contains("Ames v. Cody\ti, ii"), "{old}");
    pick(&mut s, "Day v. Owens");
    action(&mut s, "references.markCitation");
    action(&mut s, "references.updateAuthorities");
    assert!(text(&s).matches("Day v. Owens").count() > old.matches("Day v. Owens").count());
}

#[test]
fn heading_and_named_bookmark_targets_use_real_anchors_and_refresh() {
    let mut s = editor("Cliffs\nSee also ");
    command(&mut s, "styles.apply", json!({"style":"Heading 1"}));
    tail(&mut s, false);
    ref_for(&mut s, "heading", "Cliffs", None);
    ref_for(&mut s, "heading", "Cliffs", Some("page"));
    let marks = s.doc.bookmarks();
    assert_eq!(marks.len(), 1);
    let (name, pos) = &marks[0];
    assert!(name.starts_with("_Ref"));
    assert_eq!(pos.path, Path::top(0));
    let codes = [format!("REF {name} \\h"), format!("PAGEREF {name} \\h")];
    assert_eq!(fields(&s), [(codes[0].as_str(), "Cliffs"), (codes[1].as_str(), "1")]);
    pick(&mut s, "liffs");
    typing(&mut s, "LIFFS");
    action(&mut s, "references.updateFields");
    assert_eq!(fields(&s)[0].1, "CLIFFS");
    assert!(text(&s).ends_with("See also CLIFFS1"));

    let mut s = editor("Waves are rising.\nSee ");
    pick(&mut s, "Waves");
    command(&mut s, "insert.bookmark", json!({"name":"Focal"}));
    tail(&mut s, false);
    ref_for(&mut s, "bookmark", "Focal", None);
    assert_eq!(s.doc.bookmarks().len(), 1);
    assert_eq!(fields(&s), [(r"REF Focal \h", "Waves")]);

    let mut s = editor("Harbors");
    command(&mut s, "styles.apply", json!({"style":"Heading 1"}));
    tail(&mut s, false);
    ref_for(&mut s, "heading", "Harbors", None);
    assert_eq!(text(&s), "HarborsHarbors");
    assert_eq!(target_text(&s, &s.doc.bookmarks()[0].0).as_deref(), Some("Harbors"));
}

#[test]
fn heading_bookmark_before_a_break_resolves_to_heading_page() {
    let mut s = editor("Intro\nBackground");
    pick(&mut s, "Background");
    command(&mut s, "styles.apply", json!({"style":"Heading 1"}));
    action(&mut s, "caret.home");
    command(&mut s, "layout.break", json!({"kind":"page"}));
    let route = s
        .doc
        .para_paths(StoryRef::Body)
        .into_iter()
        .find(|p| s.doc.para(StoryRef::Body, p).is_some_and(|para| para.text.contains("Background")))
        .unwrap();
    let para = s.doc.para_mut(StoryRef::Body, &route).unwrap();
    let name = "_Ref000000019";
    let end = para.len();
    para.insert_object(end, InlineObject::BookmarkEnd { name: name.into() }, &Default::default()).unwrap();
    para.insert_object(0, InlineObject::BookmarkStart { name: name.into() }, &Default::default()).unwrap();
    tail(&mut s, false);
    ref_for(&mut s, "heading", "Background", Some("page"));
    for _ in 0..2 {
        assert_eq!(fields(&s), [(r"PAGEREF _Ref000000019 \h", "2")]);
        command(&mut s, "references.updateFields", json!({"all":true}));
    }
}

#[test]
fn table_of_contents_and_figures_refresh_together_without_page_drift() {
    let mut s = editor("Cover");
    for page in 2..=5 {
        tail(&mut s, false);
        action(&mut s, "text.pageBreak");
        action(&mut s, "text.newParagraph");
        typing(&mut s, &format!("Subject {page}"));
        command(&mut s, "para.style", json!({"style":"Heading 1"}));
        action(&mut s, "text.newParagraph");
        command(&mut s, "para.style", json!({"style":"Normal"}));
        command(&mut s, "references.caption", json!({"label":"Table","text":format!("Items {page}")}));
        tail(&mut s, true);
    }
    action(&mut s, "caret.docStart");
    action(&mut s, "references.toc");
    list_figures(&mut s, json!({"label":"Table"}));
    let original = entries(&s);
    assert_eq!(original.len(), 4);
    for (text, page) in original.iter().zip(2..=5) {
        assert!(text.ends_with(&format!("\t{page}")), "{original:?}");
    }
    command(&mut s, "references.updateFields", json!({"all":true}));
    assert_eq!(entries(&s), original);
}
