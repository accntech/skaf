use super::*;
use skaf_docs_model::props::CharProps;

fn line_regions(view: &DocLayout) -> impl Iterator<Item = std::ops::Range<usize>> {
    view.pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Lines { para, l0, l1, .. } => Some(&para.lines[*l0..*l1]),
            _ => None,
        })
        .flatten()
        .map(|line| line.start..line.stop)
}

pub(super) fn body_lines(view: &DocLayout, content: &str) -> Vec<String> {
    line_regions(view).map(|range| content[range].to_owned()).collect()
}

fn wrap(content: &str) -> Vec<String> {
    body_lines(&lay(&Document::from_text(content)), content)
}

#[test]
fn character_indents_read_the_paragraph_mark_size() {
    crate::test_fonts();
    let mut text = Paragraph::with_text(&"字".repeat(80), CharProps::default());
    text.mark.size = Some(20.0);
    text.props.indent_first = Some(5.0);
    text.props.indent_first_chars = Some(2.0);
    text.props.indent_left_chars = Some(1.0);
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(text)];
    let view = lay(&doc);
    let first = view.pages[0]
        .items
        .iter()
        .find_map(|piece| match piece {
            Placed::Lines { para, .. } => Some(para),
            _ => None,
        })
        .unwrap();
    for (line, left) in first.lines[..2].iter().zip([60.0, 20.0]) {
        assert!((line.left - left).abs() < 0.01);
    }
}

#[test]
fn latin_slash_words_and_query_addresses_do_not_wrap_at_internal_punctuation() {
    crate::test_fonts();
    const HOST: &str = "https://catalog.example";
    let bulk = format!("See north/south {HOST}/trips/2027/spring/overview ").repeat(45);
    let draft = Document::from_text(&bulk);
    let view = lay(&draft);
    assert!(line_regions(&view).count() > 10);
    assert!(line_regions(&view).all(|range| range.end == bulk.len() || !bulk[range].ends_with('/')));

    // Shift the first address across the line edge without changing the available width.
    for path in ["/station/_v2/?id=sea_route&sort=title", "/station/_archives/voyages/route_summary"] {
        for padding in 0..60 {
            let content = format!("{}{HOST}{path} close", "x ".repeat(padding));
            let view = lay(&Document::from_text(&content));
            for range in line_regions(&view).filter(|range| range.end < content.len()) {
                assert!(!content[range].ends_with(['?', '/']), "{path} at {padding}: {content}");
            }
        }
    }
}

fn with_runs(head: &str, fragments: &[(&str, CharProps)]) -> Paragraph {
    let mut paragraph = Paragraph::with_text(head, CharProps::default());
    for (part, chars) in fragments {
        paragraph.push_text(part, chars);
    }
    paragraph
}

fn thai_slash_boundaries(sides: &[(&str, bool)]) -> (bool, bool, bool) {
    let heading = "log ".repeat(8);
    let mut paragraph = Paragraph::with_text(&heading, CharProps::default());
    for &(content, complex) in sides {
        paragraph.push_text(content, &CharProps { cs: complex.then_some(true), ..Default::default() });
    }
    let content = paragraph.text.clone();
    let slash = content.rfind('/').unwrap();
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(paragraph)];
    let mut boundaries = (false, false, false);
    for margin in 100..=380 {
        doc.last_section.margin_right = margin as f32;
        let view = lay(&doc);
        for end in line_regions(&view).map(|range| range.end) {
            boundaries.0 |= end == slash + 1;
            boundaries.1 |= end == slash;
            boundaries.2 |= end > heading.len() && end < slash && content.as_bytes()[end - 1] == b'/';
        }
    }
    boundaries
}

#[test]
fn thai_line_breaks_follow_the_scripts_on_either_side_of_the_slash() {
    let thai = "แผนการพัฒนา";
    let latin = "planning";
    let year = "2563";
    for (left, l_cs, right, r_cs, slash_cs, after, before) in [
        ("ดำเนินการ", true, thai, true, true, true, false),
        ("ดำเนินการ", true, thai, true, false, true, false),
        ("ปีงบประมาณ", true, year, false, true, true, false),
        ("ปีงบประมาณ", true, year, false, false, false, false),
        (thai, true, latin, false, true, true, false),
        (thai, true, latin, false, false, false, false),
        (latin, false, thai, true, false, true, false),
        (latin, false, thai, true, true, true, true),
        (year, false, thai, true, false, true, false),
        (year, false, thai, true, true, true, true),
        ("development", false, latin, false, false, false, false),
        ("development", false, latin, false, true, false, false),
        (year, false, "2564", false, true, false, false),
    ] {
        let (after_slash, before_slash, _) = thai_slash_boundaries(&[(left, l_cs), ("/", slash_cs), (right, r_cs)]);
        assert_eq!((after_slash, before_slash), (after, before), "{left}/{right}/{slash_cs}");
    }
    let (after, _, earlier) = thai_slash_boundaries(&[("https://thai.example/library/", false), ("ภาษาไทย", true)]);
    assert!(after && !earlier);
}

#[test]
fn punctuation_breaks_at_spaces_and_never_before_zero_width_joiners() {
    let closing: String =
        (1..80).map(|i| format!("{} := 1; {} ); {} , ", "w".repeat(i % 9 + 1), "v".repeat(i % 7 + 1), "u".repeat(i % 5 + 1))).collect();
    let lines = wrap(&closing);
    assert!(lines.len() > 5 && lines.iter().any(|line| line.starts_with([':', ')', ','])));
    for joiner in ['\u{2060}', '\u{feff}', '\u{200b}'] {
        let input: String = (1..80).map(|i| format!("{} {joiner}{} ", "w".repeat(i % 9 + 1), "v".repeat(i % 7 + 1))).collect();
        let lines = wrap(&input);
        assert!(lines.len() > 5 && lines.iter().all(|line| !line.starts_with(joiner)));
    }
    let opening: String = (1..60).map(|i| format!("{} ( word ", "w".repeat(i % 9 + 1))).collect();
    assert!(wrap(&opening).iter().any(|line| line.trim_end().ends_with('(')));
}

#[test]
fn slash_paths_wrap_whole_and_a_cjk_question_mark_remains_breakable() {
    crate::test_fonts();
    let stem = "documentation ";
    let path = "/_annual_summary_csv";
    let heading = format!("{stem}{path}");
    let mut doc = Document::from_text(&heading);
    in_wrap_test_font(&mut doc);

    // Find widths where the complete path can fit on its own line.
    let full = lay(&doc);
    let x = |offset| full.caret(&Pos::body(0, offset)).unwrap().x;
    let path_width = x(heading.len()) - x(stem.len());
    let available = doc.last_section.text_width() + doc.last_section.margin_right;
    let largest_margin = (available - path_width - 4.0).floor() as u32;
    let mut wrapped = 0;
    for margin in 100..=largest_margin {
        doc.last_section.margin_right = margin as f32;
        let view = lay(&doc);
        let mut lines = line_regions(&view).map(|range| &heading[range]);
        match (lines.next(), lines.next()) {
            (Some(complete), None) => assert_eq!(complete, heading),
            (Some(prefix), Some(suffix)) => {
                assert_eq!((prefix, suffix), (stem, path), "{margin}");
                assert!(lines.next().is_none(), "{margin}");
                wrapped += 1;
            }
            _ => panic!("no layout at margin {margin}"),
        }
    }
    assert!(wrapped > 50);
    let content = "你好?世界".repeat(40);
    let mut doc = Document::from_text(&content);
    let mut ends_with_query = false;
    for margin in 300..=440 {
        doc.last_section.margin_right = margin as f32;
        let view = lay(&doc);
        ends_with_query |= line_regions(&view).any(|range| range.end < content.len() && content[range].ends_with('?'));
    }
    assert!(ends_with_query);
}

#[test]
fn a_split_across_script_runs_keeps_slash_words_whole_in_body_and_fixed_tables() {
    crate::test_fonts();
    let italic = CharProps { italic: Some(true), ..Default::default() };
    let sample = with_runs(
        "",
        &[("Қала бойынша жол сызбасы берілген", italic.clone()), (" /", CharProps::default()), ("карта показывает путь вдоль реки", italic)],
    );
    for in_table in [false, true] {
        let mut wrapped = 0;
        let widths = if in_table { 90..=400 } else { 100..=450 };
        for width in widths {
            let mut doc = Document::new();
            if in_table {
                let mut table = Table::new(1, 1, width as f32);
                table.props.style = None;
                table.props.fixed = true;
                table.props.cell_margins = Some([0.0; 4]);
                table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(sample.clone())];
                doc.body = vec![Arc::new(Block::Grid(table))];
            } else {
                doc.last_section.margin_right = width as f32;
                doc.body = vec![skaf_docs_model::para_block(sample.clone())];
            }
            let view = lay(&doc);
            let mut lines = line_regions(&view).map(|range| &sample.text[range]).peekable();
            let mut line_count = 0;
            while let Some(line) = lines.next() {
                line_count += 1;
                if lines.peek().is_some() {
                    assert!(line.ends_with(' '), "{in_table}/{width}: {line:?}");
                } else {
                    assert!(in_table || !line.is_empty(), "{width}");
                }
            }
            wrapped += usize::from(line_count > 1);
        }
        assert!(wrapped > 100);
    }
}

#[test]
fn only_breakable_spaces_can_wrap_a_following_slash_word() {
    crate::test_fonts();
    for space in [' ', '\u{a0}', '\u{2007}', '\u{202f}'] {
        let content: String = (0..80).map(|i| format!("caption{space}/word {} ", "w".repeat(i % 5 + 1))).collect();
        let view = lay(&Document::from_text(&content));
        let lines: Vec<_> = line_regions(&view).collect();
        assert!(lines.len() > 10);
        let after_space = lines.iter().filter(|range| content[..range.start].ends_with(space)).count();
        if space == ' ' {
            assert!(after_space > 0);
        } else {
            assert_eq!(after_space, 0, "{space:?}");
        }
    }
}

fn short_distinct_runs(count: usize, props: impl Fn(usize) -> CharProps) -> Document {
    let mut paragraph = Paragraph::new();
    paragraph.text = "ab ".repeat(count);
    paragraph.runs = (0..count).map(|index| skaf_docs_model::Run::new(3, props(index))).collect();
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(paragraph)];
    doc
}

#[test]
#[cfg_attr(coverage, ignore = "binary instrumentation changes relative rendering times")]
fn style_lookup_scales_for_non_reflexive_hostile_formats() {
    crate::test_fonts();
    let create =
        |count| short_distinct_runs(count, |index| CharProps { spacing: Some(f32::NAN), bold: Some(index.is_multiple_of(2)), ..Default::default() });
    let (small, large, ratio) = layout_time_ratio(create, 5000, &LayoutOptions::default());
    assert!(ratio < 24.0, "8× formats cost {ratio:.1}× ({small:.4}s to {large:.4}s)");
}

#[test]
fn format_indices_and_style_properties_survive_the_sixteen_bit_boundary() {
    crate::test_fonts();
    let count = usize::from(u16::MAX) + 3;
    let properties = |index: usize| CharProps {
        link: Some(format!("#run-{index}")),
        del: (!index.is_multiple_of(2)).then_some(0),
        size: Some(if index.is_multiple_of(3) { 9.0 } else { 11.0 }),
        ..Default::default()
    };
    let doc = short_distinct_runs(count, properties);
    let view = lay(&doc);
    let body = view
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(para),
            _ => None,
        })
        .unwrap();
    assert!(body.styles.len() > count);
    let mut greatest = 0;
    for cluster in &body.clusters {
        let index = cluster.start / 3;
        let expected = properties(index);
        let actual = &body.styles[cluster.style as usize].rc;
        assert_eq!((actual.link.as_deref(), actual.del, actual.size), (expected.link.as_deref(), expected.del, expected.size.unwrap()), "{index}");
        greatest = greatest.max(index);
    }
    assert_eq!(greatest, count - 1);
}
