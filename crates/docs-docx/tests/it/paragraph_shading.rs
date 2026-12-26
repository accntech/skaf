use super::border_lines::{fixture, paragraph, part, tags};
use skaf_docs_model::{
    Document, Rgb,
    props::{Shading, ShadingPattern},
};

#[test]
fn patterned_and_automatic_paragraph_style_shading_round_trip() {
    let custom = r#"
        <w:style w:type="paragraph" w:styleId="Base"><w:name w:val="Base"/>
        <w:pPr><w:shd w:val="clear" w:color="auto" w:fill="000000"/></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="Automatic"><w:name w:val="Automatic"/>
        <w:basedOn w:val="Base"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="auto"/></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="Checkered"><w:name w:val="Checkered"/>
        <w:basedOn w:val="Base"/><w:pPr><w:shd w:val="pct50" w:color="auto" w:fill="FFFFFF"/></w:pPr></w:style>
    "#;
    let body = [paragraph(r#"<w:pStyle w:val="Automatic"/>"#, "Auto"), paragraph(r#"<w:pStyle w:val="Checkered"/>"#, "Half coverage")].join("");
    let original = fixture(&body, Some(custom), &[]);
    let verify = |doc: &Document| {
        let automatic = doc.styles.get("Automatic").unwrap();
        assert_eq!(automatic.para.shading_detail, Some(Shading { pattern: ShadingPattern::Clear, foreground: None, background: None }));
        let patterned = doc.styles.get("Checkered").unwrap();
        assert_eq!(
            patterned.para.shading_detail,
            Some(Shading { pattern: ShadingPattern::Percent50, foreground: None, background: Some(Rgb::WHITE) })
        );
        let shade = |index: usize| doc.styles.resolve_para(&doc.body[index].as_para().unwrap().props).shading;
        assert_eq!(shade(0), None);
        assert_eq!(shade(1), Some(Rgb(128, 128, 128)));
    };
    verify(&original);
    let bytes = skaf_docs_docx::write(&original).unwrap();
    let xml = part(&bytes, "word/styles.xml");
    assert!(tags(&xml, "w:shd").any(|tag| tag.contains(r#"w:val="clear" w:color="auto" w:fill="auto""#)));
    assert!(tags(&xml, "w:shd").any(|tag| tag.contains(r#"w:val="pct50" w:color="auto" w:fill="FFFFFF""#)));
    verify(&skaf_docs_docx::read(&bytes).unwrap());
}

#[test]
fn replacing_the_preview_color_replaces_the_pattern_on_export() {
    let body = paragraph(r#"<w:shd w:val="pct50" w:color="543210" w:fill="FFFFFF"/>"#, "Before");
    let mut doc = fixture(&body, None, &[]);
    let skaf_docs_model::Block::Text(item) = std::sync::Arc::make_mut(&mut doc.body[0]) else { panic!("paragraph") };
    item.props.shading = Some(Rgb(1, 2, 3));
    let bytes = skaf_docs_docx::write(&doc).unwrap();
    let reopened = skaf_docs_docx::read(&bytes).unwrap();
    let props = &reopened.body[0].as_para().unwrap().props;
    assert_eq!(props.shading, Some(Rgb(1, 2, 3)));
    assert!(props.shading_detail.is_none());
}

#[test]
fn the_legacy_form_shading_preference_keeps_its_explicit_value() {
    use super::{LINKS, Package, WORD};
    for value in ["0", "1"] {
        let mut source = Package::new("<w:p/>");
        source.relations(LINKS, &[("settings", "settings", "settings.xml")]);
        source.put("word/settings.xml", format!(r#"<w:settings xmlns:w="{WORD}"><w:doNotShadeFormData w:val="{value}"/></w:settings>"#));
        let saved = Package::save(&source.open());
        let xml = saved.xml("word/settings.xml");
        assert_eq!(xml.child("w:doNotShadeFormData").and_then(|node| node.attr("w:val")), Some(value));
    }
}

#[test]
fn run_shading_preserves_mask_colors_and_theme_references() {
    use skaf_docs_model::props::ShadingTheme;

    let doc = fixture(
        r#"<w:p><w:r><w:rPr><w:shd w:val="pct20" w:color="002244" w:fill="FFFFFF"
            w:themeColor="accent4" w:themeTint="66" w:themeFill="light1" w:themeFillShade="7F"/>
        </w:rPr><w:t>Shaded</w:t></w:r></w:p>"#,
        None,
        &[],
    );
    let verify = |doc: &Document| {
        let p = doc.body[0].as_para().unwrap();
        let shaded = &p.runs[0].props;
        assert_eq!(shaded.shading, Some(Rgb(204, 211, 218)));
        let detail = shaded.shading_detail.as_deref().unwrap();
        assert_eq!(detail.mask.pattern, ShadingPattern::Percent20);
        assert_eq!(detail.mask.foreground, Some(Rgb(0, 34, 68)));
        assert_eq!(detail.mask.background, Some(Rgb::WHITE));
        assert_eq!(detail.foreground_theme.unwrap().slot, ShadingTheme::Accent4);
        assert_eq!(detail.foreground_theme.unwrap().tint, Some(0x66));
        assert_eq!(detail.background_theme.unwrap().slot, ShadingTheme::Light1);
        assert_eq!(detail.background_theme.unwrap().shade, Some(0x7F));
    };
    verify(&doc);
    let saved = skaf_docs_docx::write(&doc).unwrap();
    let xml = part(&saved, "word/document.xml");
    assert!(tags(&xml, "w:shd").any(|tag| tag.contains(r#"w:val="pct20""#) && tag.contains(r#"w:themeFillShade="7F""#)));
    verify(&skaf_docs_docx::read(&saved).unwrap());
}

#[test]
fn no_run_shading_cancels_an_inherited_mask_and_a_solid_edit_supersedes_it() {
    let style = r#"<w:style w:type="paragraph" w:styleId="Striped"><w:name w:val="Striped"/>
        <w:rPr><w:shd w:val="thinHorzStripe" w:color="FF0000" w:fill="FFFFFF"/></w:rPr></w:style>"#;
    let mut doc = fixture(
        r#"<w:p><w:pPr><w:pStyle w:val="Striped"/></w:pPr><w:r><w:t>A</w:t></w:r>
          <w:r><w:rPr><w:shd w:val="nil"/></w:rPr><w:t>B</w:t></w:r></w:p>"#,
        Some(style),
        &[],
    );
    let skaf_docs_model::Block::Text(p) = std::sync::Arc::make_mut(&mut doc.body[0]) else { panic!("paragraph") };
    assert_eq!(doc.styles.resolve_char(Some("Striped"), &p.runs[0].props).shading, Some(Rgb(255, 191, 191)));
    assert_eq!(doc.styles.resolve_char(Some("Striped"), &p.runs[1].props).shading, None);
    p.runs[1].props.set_shading(Some(Rgb(1, 2, 3)));
    assert!(p.runs[1].props.shading_detail.is_none());
    let reloaded = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    let p = reloaded.body[0].as_para().unwrap();
    assert_eq!(p.runs[1].props.shading, Some(Rgb(1, 2, 3)));
    assert!(p.runs[1].props.shading_detail.is_none());
}
