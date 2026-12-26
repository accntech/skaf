use super::*;

#[derive(Clone, Copy, Debug)]
enum Family {
    Unspecified,
    Roman,
    Modern,
}

fn font_probe(font: &str, alternate_names: &[(&str, &str)], family: Family) -> skaf_docs_fonts::FaceRef {
    let mut doc = Document::from_text("Manifest");
    doc.settings.font_alt_names = alternate_names.iter().map(|&(requested, alternate)| (requested.into(), alternate.into())).collect();
    match family {
        Family::Roman => doc.settings.roman_fonts.push(font.into()),
        Family::Modern => doc.settings.modern_fonts.push(font.into()),
        Family::Unspecified => {}
    }
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().runs[0].props.font = Some(font.into());
    let view = lay(&doc);
    let text = view.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(para),
            _ => None,
        })
        .expect("shaped manifest");
    text.styles[text.clusters[0].style as usize].face.clone()
}

#[test]
fn unavailable_font_selection_combines_alternates_family_rules_and_known_substitutions() {
    crate::test_fonts();
    const MISSING: &str = "Uninstalled Test Family";
    const ALT: &str = "Unknown Test Alternate";
    let lookup = |name| skaf_docs_fonts::word::resolve(name, false, false).face;
    let sans = lookup("Calibri");
    let serif = lookup("Cambria");
    assert_ne!(lookup("Times New Roman"), sans);
    assert_ne!(serif, sans);

    for (requested, alternate, family, expected) in [
        (MISSING, None, Family::Unspecified, "Calibri"),
        (MISSING, None, Family::Roman, "Cambria"),
        (MISSING, None, Family::Modern, "Calibri"),
        (MISSING, Some("Times New Roman"), Family::Unspecified, "Times New Roman"),
        (MISSING, Some("Times New Roman"), Family::Roman, "Times New Roman"),
        (MISSING, Some("Courier New"), Family::Unspecified, "Courier New"),
        (MISSING, Some("Courier New"), Family::Roman, "Courier New"),
        (MISSING, Some("Courier New"), Family::Modern, "Courier New"),
        (MISSING, Some("Calibri"), Family::Unspecified, "Calibri"),
        (MISSING, Some(ALT), Family::Roman, "Cambria"),
        (MISSING, Some(ALT), Family::Modern, "Cambria"),
        (MISSING, Some(ALT), Family::Unspecified, "Calibri"),
        (MISSING, Some("Unknown Test Alternate, Times New Roman"), Family::Roman, "Cambria"),
        (MISSING, Some("Unknown Test Alternate, Times New Roman"), Family::Unspecified, "Calibri"),
        ("Liberation Mono", None, Family::Modern, "Calibri"),
        ("Georgia", Some("Courier New"), Family::Unspecified, "Courier New"),
        ("Times New Roman", None, Family::Roman, "Times New Roman"),
    ] {
        let alternate_names = alternate.map(|alt| (requested, alt)).into_iter().collect::<Vec<_>>();
        assert_eq!(font_probe(requested, &alternate_names, family), lookup(expected), "{requested}, {alternate:?}, {family:?}");
    }

    for font in ["Liberation Serif", "Georgia", "Liberation Mono", "Source Code Pro"] {
        let default_face = lookup(font);
        assert_ne!(default_face, sans, "{font}");
        assert_eq!(font_probe(font, &[], Family::Unspecified), default_face, "{font}");
    }

    let chain = [(MISSING, ALT), (ALT, "Courier New")];
    assert_eq!(font_probe(MISSING, &chain, Family::Unspecified), sans);

    let embedded = skaf_docs_fonts::FALLBACK_FAMILY;
    let alternate = "Times New Roman";
    assert_ne!(lookup(embedded), lookup(alternate));
    assert_eq!(font_probe(embedded, &[(embedded, alternate)], Family::Unspecified), lookup(embedded));
}
