use super::*;
use skaf_docs_model::CharProps;

fn initial_layout(text: &str, formatting: CharProps, select: impl FnOnce(&mut ParaProps)) -> Arc<ParaLayout> {
    let mut paragraph = Paragraph::with_text(text, formatting);
    paragraph.props.drop_cap = Some(3);
    select(&mut paragraph.props);
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(paragraph)];
    let view = lay(&doc);
    view.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, .. } => Some(para.clone()),
            _ => None,
        })
        .unwrap()
}

fn line_start(text: &ParaLayout, index: usize) -> f32 {
    text.lines[index].xs[0]
}

fn letter_start(text: &ParaLayout) -> f32 {
    line_start(text, 0) + text.glyphs[0].offset[0]
}

const CONTINUOUS: &str = "Even at noon the fog made it hard to see the opposite shore. ";

#[test]
fn large_initials_inset_three_lines_even_at_extreme_font_sizes() {
    crate::test_fonts();
    for size in [999.0, 1000.0, 1001.0, 1638.0] {
        let font = CharProps { size: Some(size), ..Default::default() };
        let text = initial_layout("Large initial letters", font, |_| {});
        let (count, lines, _) = text.drop_cap.unwrap();
        assert_eq!((count, lines), (1, 3), "{size}");
    }
    let text = initial_layout(&CONTINUOUS.repeat(6), CharProps::default(), |_| {});
    let (count, lines, width) = text.drop_cap.unwrap();
    assert_eq!((count, lines), (1, 3));
    assert!(width > 20.0 && text.lines.len() > 4);
    for (index, line) in text.lines.iter().enumerate() {
        let indent = line.xs.first().copied().unwrap_or_default();
        if index < 3 {
            assert!(indent >= width - 0.5, "{index}: {indent}");
        } else {
            assert!(indent < 1.0, "{index}: {indent}");
        }
    }
    assert!(text.glyphs[0].offset[1] < -20.0);
}

#[test]
fn an_initial_flows_around_text_in_following_paragraphs_in_both_directions() {
    for (rtl, content) in [(false, "Title\nNext\nAside\nFinish"), (true, "שלום\nאחת\nשתיים\nשלוש")] {
        let mut doc = pagination_fixture_document(content);
        for index in 0..4 {
            let props = para_props(&mut doc, index);
            props.space_after = Some(0.0);
            props.bidi = Some(rtl);
        }
        let props = para_props(&mut doc, 0);
        props.drop_cap = Some(3);
        props.drop_cap_distance = Some(6.0);
        let view = lay(&doc);
        let page = &view.pages[0];
        let lines: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Lines { story: StoryRef::Body, y, para, .. } => Some((*y, para)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 4);
        let width = lines[0].1.drop_cap_w;
        assert!(width > 0.0);
        for (index, &(y, text)) in lines.iter().enumerate().skip(1) {
            assert!((y - lines[0].0 - index as f32 * 14.0).abs() < 0.01, "{index}: {y}");
            let line = &text.lines[0];
            let inset = if rtl { page.body.w - line.right } else { line.left };
            let expected = if index < 3 { width + 6.0 } else { 0.0 };
            assert!((inset - expected).abs() < 0.01, "{rtl}/{index}: {inset} vs {expected}");
        }
    }
}

#[test]
fn paragraph_spacing_and_margin_mode_change_wrapping_of_the_next_paragraph() {
    let mut doc = pagination_fixture_document(&format!("Here\n{}", "The boats returned as the light faded. ".repeat(10)));
    let props = para_props(&mut doc, 0);
    props.drop_cap = Some(3);
    props.space_after = Some(14.0);
    for mode in [ViewMode::Print, ViewMode::Web] {
        let mut cache = LayoutCache::new();
        let options = LayoutOptions { view: mode, web_width: 360.0, ..Default::default() };
        for outside in [false, true] {
            let at = Pos::body(0, 0);
            doc.format_paragraphs(&at, &at, &|props| props.drop_cap_margin = Some(outside)).unwrap();
            let view = layout(&doc, &mut cache, &options);
            let next = view.pages[0]
                .items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { path, para, .. } if path.0 == [1] => Some(para),
                    _ => None,
                })
                .unwrap();
            assert!(next.lines.len() >= 2);
            for (index, line) in next.lines.iter().enumerate() {
                assert_eq!(line.left > 0.01, !outside && index == 0, "{mode:?}/{outside}/{index}");
            }
        }
    }
}

#[test]
fn drop_cap_options_control_the_initials_geometry_and_font() {
    crate::test_fonts();
    let sample = CONTINUOUS.repeat(6);
    let create = |edit| initial_layout(&sample, CharProps::default(), edit);
    let plain = create((|_: &mut ParaProps| {}) as fn(&mut ParaProps));
    assert!(plain.drop_cap_w > 20.0 && letter_start(&plain).abs() < 0.5);
    let far = create(|props| props.drop_cap_distance = Some(18.0));
    for index in 0..3 {
        assert!((line_start(&far, index) - plain.drop_cap_w - 18.0).abs() < 0.5);
    }
    assert!(line_start(&far, 3).abs() < 0.5 && letter_start(&far).abs() < 0.5);
    let margin = create(|props| {
        props.drop_cap_margin = Some(true);
        props.drop_cap_distance = Some(9.0);
    });
    assert!((0..4).all(|line| line_start(&margin, line).abs() < 0.5));
    assert!((letter_start(&margin) + margin.drop_cap_w + 9.0).abs() < 0.5 && margin.glyphs[0].offset[1] < -20.0);
    let font = create(|props| props.drop_cap_font = Some("Liberation Mono".into()));
    let initial = &font.styles[font.clusters[0].style as usize].rc;
    let following = &font.styles[font.clusters[1].style as usize].rc;
    assert_eq!(initial.font, "Liberation Mono");
    assert_eq!(initial.font_cs, "Liberation Mono");
    assert_eq!(initial.font_ea.as_deref(), Some("Liberation Mono"));
    assert_ne!(following.font, "Liberation Mono");
}

#[test]
fn a_margin_initial_preserves_its_gap_from_the_column_under_every_alignment() {
    for (align, indent, first, edge) in [
        (Align::Left, 0.0, 0.0, 0.0),
        (Align::Center, 0.0, 0.0, 0.0),
        (Align::Right, 0.0, 0.0, 0.0),
        (Align::Left, 0.0, 36.0, 0.0),
        (Align::Center, 18.0, 36.0, 18.0),
        (Align::Left, 36.0, -36.0, 0.0),
    ] {
        let text = initial_layout(&CONTINUOUS.repeat(6), CharProps::default(), |props| {
            props.align = Some(align);
            props.indent_left = Some(indent);
            props.indent_first = Some(first);
            props.drop_cap_margin = Some(true);
            props.drop_cap_distance = Some(9.0);
        });
        assert!((letter_start(&text) + text.drop_cap_w - (edge - 9.0)).abs() < 0.5, "{align:?}/{indent}/{first}");
    }
}

fn hyphenation(view: &DocLayout) -> impl Iterator<Item = &crate::para::Line> {
    view.pages[0].items.iter().flat_map(|item| match item {
        Placed::Lines { para, .. } => para.lines.as_slice(),
        _ => &[],
    })
}

#[test]
fn automatic_hyphenation_is_optional_respects_the_margin_and_honors_document_limits() {
    crate::test_fonts();
    let content =
        "Oceanographers investigating underwater communication recorded extraordinary variations in temperature throughout the Mediterranean. ";
    let mut doc = Document::from_text(&content.repeat(4));
    assert!(hyphenation(&lay(&doc)).all(|line| line.hyphen.is_none()));
    doc.settings.auto_hyphenation = true;
    let view = lay(&doc);
    let split: Vec<_> = hyphenation(&view).filter(|line| line.hyphen.is_some()).collect();
    assert_eq!(!split.is_empty(), skaf_docs_proof::packs::embedded_locales().contains(&"en-us"));
    assert!(split.iter().all(|line| line.xs.last().copied().unwrap_or_default() <= line.right + 0.5));
    let soft = Document::from_text(&format!("{}extra\u{ad}ordinary", "word ".repeat(13)));
    let _ = hyphenation(&lay(&soft)).filter(|line| line.hyphen.is_some()).count();

    let mut doc = Document::from_text(&content.repeat(6));
    doc.settings.auto_hyphenation = true;
    doc.settings.consecutive_hyphen_limit = 1;
    let ends: Vec<_> = hyphenation(&lay(&doc)).map(|line| line.hyphen.is_some()).collect();
    assert!(ends.windows(2).all(|pair| !(pair[0] && pair[1])));
    let mut caps = Document::from_text(&content.repeat(6).to_uppercase());
    caps.settings.auto_hyphenation = true;
    caps.settings.hyphenate_caps = false;
    assert!(hyphenation(&lay(&caps)).all(|line| line.hyphen.is_none()));
}
