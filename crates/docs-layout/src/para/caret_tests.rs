use super::*;

fn env<'a>(doc: &'a Document, fields: &'a FieldCtx, width: f32) -> ParaEnv<'a> {
    ParaEnv {
        doc,
        fields,
        width,
        grid: Grid::default(),
        numeral: NumeralMode::default(),
        hide_deleted: Default::default(),
        exclusions: &[],
        fitted: &[],
        fit_objects: false,
        eq_number: 0,
        space_before: 0.,
        read_line_spacing: None,
        table: None,
        label: None,
        proofing: None,
        typing_word: None,
        show_hidden: false,
        field_codes: false,
        joined: false,
    }
}

fn measured(spacing: LineSpacing, body_metrics: (f32, f32), marker: (f32, f32, f32), text: &str) -> Vec<Line> {
    let (above, below, cap) = marker;
    let doc = Document::new();
    let fields = FieldCtx::default();
    let level = Level { suffix: LevelSuffix::Nothing, chr: CharProps { size: Some(24.), ..Default::default() }, ..Default::default() };
    let mut opts = env(&doc, &fields, 100.);
    opts.label = Some(("•".to_owned(), level.clone()));
    let mut p = Paragraph::with_text(text, CharProps::default());
    p.props.line_spacing = Some(spacing);
    let mut layout = layout_para(&p, &opts);
    let list = layout.label.as_mut().unwrap();
    list.ascent = cap;
    let marker_style = list.style as usize;
    for (index, style) in layout.styles.iter_mut().enumerate() {
        (style.ascent, style.descent) = if index == marker_style { (above, below) } else { body_metrics };
    }
    let style = layout.clusters[0].style;
    lines::break_lines(&mut layout, &opts, style, Some(&level), text);
    layout.lines
}

fn close(actual: f32, target: f32, allowed: f32) {
    assert!((actual - target).abs() <= allowed, "expected {target}, received {actual}");
}

#[test]
fn fallback_marker_ascent_contributes_to_the_first_baseline() {
    let text_metrics = (1921. / 2048. * 11., 434. / 2048. * 11.);
    let marker_line = |metrics| measured(LineSpacing::Multiple(1.15), text_metrics, metrics, "List text").remove(0);
    let lower = marker_line((9.802246, 2.379395, 9.802246));
    let taller = marker_line((11., 3.586, 11.));
    close(lower.height, 14.546265, 0.001);
    close(taller.height - lower.height, 0.682129, 0.001);
}

const BODY: (f32, f32) = (11.1328125, 2.9296875);
const LARGE_MARKER: (f32, f32, f32) = (22.265625, 5.859375, 22.265625);

#[test]
fn line_pitch_multiplies_body_spacing_and_keeps_marker_clearance() {
    let cases = [
        (1., LARGE_MARKER, 25.2),
        (1.25, LARGE_MARKER, 28.8),
        (2., LARGE_MARKER, 39.36),
        (1.25, (8.499023, 3.5009766, 9.), 17.52),
        (1.25, (16.998047, 7.001953, 18.), 24.48),
        (1.25, (8., 3., 18.), 24.48),
    ];
    for (factor, marker, expected) in cases {
        let row = measured(LineSpacing::Multiple(factor), BODY, marker, "Short item").remove(0);
        close(row.height, expected, 0.25);
        if factor == 1. {
            close(row.height - row.baseline, BODY.1, 0.001);
        }
    }
}

#[test]
fn marker_and_body_follow_minimum_and_fixed_spacing() {
    for (spacing, marker, height, tolerance) in [
        (LineSpacing::minimum(12.), LARGE_MARKER, 25.2, 0.25),
        (LineSpacing::minimum(12.), (8.499023, 3.5009766, 9.), 13.92, 0.25),
        (LineSpacing::minimum(12.), (16.998047, 7.001953, 18.), 20.88, 0.25),
        (LineSpacing::fixed(24.), LARGE_MARKER, 24., 0.001),
        (LineSpacing::minimum(30.), LARGE_MARKER, 30., 0.001),
    ] {
        close(measured(spacing, BODY, marker, "Line")[0].height, height, tolerance);
    }
}

#[test]
fn continuation_lines_have_no_marker_clearance() {
    let rows = measured(LineSpacing::Multiple(1.25), BODY, LARGE_MARKER, "Wrap this paragraph after a few words");
    let (first, rest) = rows.split_first().unwrap();
    assert!(!rest.is_empty());
    close(first.height, 28.8, 0.25);
    for row in rest {
        close(row.height, 17.52, 0.25);
    }
}

#[test]
fn fast_script_classification_agrees_with_unicode() {
    use unicode_bidi::BidiClass;
    for code in 0..=char::MAX as u32 {
        let Some(ch) = char::from_u32(code) else { continue };
        let class = unicode_bidi::bidi_class(ch);
        let strong = if class == BidiClass::L {
            Some(false)
        } else if [BidiClass::R, BidiClass::AL].contains(&class) {
            Some(true)
        } else {
            None
        };
        let mark = !ch.is_control() && [BidiClass::BN, BidiClass::NSM].contains(&class);
        assert_eq!((bidi::strong_rtl(ch), chars::is_mark(ch)), (strong, mark), "U+{code:04X}");
    }
}

#[test]
fn roman_hint_preserves_symbol_fonts_and_selects_serif_for_unknown_roman_faces() {
    crate::test_fonts();
    let symbol_families = ["Symbol (PCL6)", "Wingdings"];
    let missing = "Unavailable Roman Example";
    let mut doc = Document::new();
    doc.settings.roman_fonts = symbol_families.into_iter().chain([missing]).map(str::to_owned).collect();
    for font in symbol_families {
        assert_eq!(chars::lookup_family(&doc, font), font);
    }
    assert_eq!(chars::lookup_family(&doc, missing), chars::MISSING_ROMAN_FONT);
}

#[test]
fn normal_run_lookup_follows_alias_installation_and_family_class() {
    crate::test_fonts();
    let mut doc = Document::new();
    let roman = "Missing Roman";
    let modern = "Missing Modern";
    let mono_alias = "Missing Mono Name";
    let unresolved_alias = "Unknown Product Family";
    doc.settings.roman_fonts.push(roman.to_owned());
    doc.settings.modern_fonts.push(modern.to_owned());
    doc.settings.font_alt_names = [(mono_alias, "Courier New"), (unresolved_alias, "Unknown Alternate")]
        .into_iter()
        .map(|(name, alias)| (name.to_owned(), alias.to_owned()))
        .collect();
    let installed = skaf_docs_fonts::FALLBACK_FAMILY;
    for (name, expected) in [
        (roman, chars::MISSING_ROMAN_FONT),
        (modern, chars::MISSING_SANS_FONT),
        ("Missing Swiss", chars::MISSING_SANS_FONT),
        (mono_alias, "Courier New"),
        (unresolved_alias, chars::MISSING_SANS_FONT),
        (installed, installed),
        ("Wingdings", "Wingdings"),
        ("Angsana New", "Angsana New"),
        ("Times New Roman", "Times New Roman"),
        ("Liberation Sans;Arial", "Liberation Sans;Arial"),
    ] {
        assert_eq!(chars::lookup_family(&doc, name), expected, "{name}");
    }
}

#[test]
fn branded_missing_fonts_follow_recognized_prefixes_unless_an_alias_exists() {
    crate::test_fonts();
    let mut doc = Document::new();
    doc.settings.modern_fonts.push("Helvetica Probe".into());
    doc.settings.roman_fonts.extend(["Arial Probe".into(), "Times MT Missing".into()]);
    let names = [
        ("Arial MT", "Arial"),
        ("ArialFoo", "Arial"),
        ("Arial Probe", "Arial"),
        ("Helvetica Probe", "Arial"),
        ("Helv Probe", "Arial"),
        ("Times MT Missing", "Times New Roman"),
        ("Times New Roman Probe", "Times New Roman"),
        ("Courier Probe", "Courier New"),
        ("Segoe UI Probe", "Segoe UI"),
        ("Verdana MT", chars::MISSING_SANS_FONT),
        ("Georgia Probe", chars::MISSING_SANS_FONT),
        ("Prefix Arial", chars::MISSING_SANS_FONT),
    ];
    for (name, expected) in names {
        assert_eq!(chars::lookup_family(&doc, name), expected, "{name}");
    }
    doc.settings.font_alt_names.push(("Arial Probe".into(), "Courier New".into()));
    assert_eq!(chars::lookup_family(&doc, "Arial Probe"), "Courier New");
}

#[test]
fn missing_script_faces_preserve_fallback_script_context() {
    crate::test_fonts();
    let mut doc = Document::new();
    let name = "Missing East Asian";
    assert_eq!(chars::lookup_script_family_in(skaf_docs_fonts::FontDb::global(), &doc, name), name);
    doc.settings.font_alt_names.push((name.into(), "Courier New".into()));
    assert_eq!(chars::lookup_script_family_in(skaf_docs_fonts::FontDb::global(), &doc, name), "Courier New");
    let roman = "Missing Arabic Roman";
    doc.settings.roman_fonts.push(roman.into());
    assert_eq!(chars::lookup_script_family_in(skaf_docs_fonts::FontDb::global(), &doc, roman), chars::MISSING_ROMAN_FONT);
}

#[test]
fn compression_skips_a_tab_segment_without_gaps() {
    let mut doc = Document::new();
    doc.settings.compat_mode = Some(15);
    let context = FieldCtx::default();
    let options = env(&doc, &context, 468.);
    let mut p = Paragraph::with_text(
        "one two three\tWordWithoutSpaces",
        CharProps { font: Some("Source Sans 3".into()), size: Some(12.), ..Default::default() },
    );
    p.props.align = Some(Align::Justify);
    p.props.tabs = Some(vec![TabStop::new(150., TabAlign::Left, TabLeader::default())]);
    let layout = layout_para(&p, &options);
    let line = &layout.lines[0];
    let split = layout.clusters[line.c0..line.c1].iter().rposition(|c| c.kind == ClKind::Tab).unwrap() + line.c0 + 1;
    assert!(layout.clusters[split..line.c1].iter().all(|c| c.kind != ClKind::Space));
    for amount in [0., -20., f32::NEG_INFINITY] {
        let mut x = line.xs.clone();
        justify::shrink_line_spaces(&layout, &mut x, (line.c0, split), line.c1, line.end_x(), amount);
        assert_eq!(x, line.xs);
    }
}
