use super::*;
use skaf_docs_model::{
    props::{Highlight, Ligatures, NumRef, Rgb, Underline},
    styles::{Style, StyleKind},
};

fn with_paragraph(p: Paragraph) -> Document {
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(p)];
    doc
}

fn first_layout(plan: &DocLayout) -> (&ParaLayout, f32) {
    plan.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, x, .. } => Some((para.as_ref(), *x)),
            _ => None,
        })
        .unwrap()
}

#[test]
fn kerning_threshold_includes_fonts_at_the_threshold_and_book_defaults_are_explicit() {
    crate::test_fonts();
    let across = |threshold| {
        const TEXT: &str = "WAVY AVON To Yo Wa TA TA VO";
        let doc = with_paragraph(Paragraph::with_text(TEXT, CharProps { size: Some(15.), kern: threshold, ..Default::default() }));
        let plan = lay(&doc);
        plan.caret(&Pos::body(0, TEXT.len())).unwrap().x - plan.caret(&Pos::body(0, 0)).unwrap().x
    };
    let plain = across(Some(0.));
    let kerned = across(Some(1.));
    assert!(kerned < plain - 1.);
    for (threshold, want) in [(None, kerned), (Some(15.), kerned), (Some(16.), plain)] {
        assert!((across(threshold) - want).abs() < 0.01);
    }
    let mut doc = Document::new();
    Arc::make_mut(&mut doc.styles).default_chr.kern = None;
    assert_eq!(doc.styles.resolve_char(None, &Default::default()).kern, 0.);
}

#[test]
fn a_run_can_override_character_style_ligatures_and_features_match_the_ooxml_flags() {
    crate::test_fonts();
    const FONT: &str = "Source Serif 4";
    let face = skaf_docs_fonts::word::resolve(FONT, false, false).face;
    assert_eq!(skaf_docs_fonts::shape(&face, "fi", &[], |glyph| glyph).len(), 1);
    let text = "five officials";
    let glyph_count = |from_style, from_text| {
        let mut doc = with_paragraph(Paragraph::with_text(
            text,
            CharProps { style: Some("RegisterText".into()), font: Some(FONT.into()), size: Some(15.), ligatures: from_text, ..Default::default() },
        ));
        Arc::make_mut(&mut doc.styles).upsert(Style {
            id: "RegisterText".into(),
            name: "Register text".into(),
            kind: StyleKind::Character,
            chr: CharProps { ligatures: from_style, ..Default::default() },
            ..Default::default()
        });
        first_layout(&lay(&doc)).0.glyphs.len()
    };
    let off = Ligatures::from_ooxml("none");
    let standard = Ligatures::from_ooxml("standard");
    for (inherited, on_text, use_ligatures) in
        [(None, None, true), (None, off, false), (off, None, false), (off, standard, true), (None, Ligatures::from_ooxml("contextual"), false)]
    {
        let count = glyph_count(inherited, on_text);
        let raw = text.chars().count();
        if use_ligatures { assert!(count < raw) } else { assert_eq!(count, raw) }
    }
    for (value, on) in [
        (Ligatures { standard: true, contextual: true, ..Default::default() }, [1, 1, 0, 0]),
        (Ligatures { historical: true, discretional: true, ..Default::default() }, [0, 0, 1, 1]),
    ] {
        let tags = [b"liga", b"clig", b"hlig", b"dlig"];
        let expected = std::array::from_fn(|i| skaf_docs_fonts::feature_value(tags[i], on[i]));
        assert_eq!(para::ligature_features(value), expected);
    }
}

fn layout_props<const N: usize>(props: [ParaProps; N], mut doc: Document, in_cell: bool) -> [f32; N] {
    let blocks = props
        .into_iter()
        .enumerate()
        .map(|(n, props)| {
            let mut p = Paragraph::with_text(&format!("Ledger part {n}"), Default::default());
            p.props = props;
            skaf_docs_model::para_block(p)
        })
        .collect();
    if in_cell {
        let mut table = Table::new(1, 1, 323.);
        table.rows[0].cells[0].blocks = blocks;
        doc.body = vec![Arc::new(Block::Grid(table))];
    } else {
        doc.body = blocks;
    }
    let plan = lay(&doc);
    std::array::from_fn(|row| {
        let pos = if in_cell { Pos::new(StoryRef::Body, Path(vec![0, 0, 0, row as u32]), 0) } else { Pos::body(row, 0) };
        plan.caret(&pos).unwrap().top
    })
}

fn plain() -> ParaProps {
    ParaProps { space_before: Some(0.), space_after: Some(0.), ..Default::default() }
}

fn automatic(before: bool, after: bool) -> ParaProps {
    ParaProps { space_before: Some(6.), space_after: Some(6.), space_before_auto: Some(before), space_after_auto: Some(after), ..Default::default() }
}

fn close_diff(actual: f32, want: f32) {
    assert!((actual - want).abs() < 0.05, "expected {want}, got {actual}");
}

#[test]
fn automatic_spacing_resolves_to_fourteen_points_and_collapses_at_a_shared_boundary() {
    crate::test_fonts();
    let uniform = |parts| layout_props(parts, Document::new(), false);
    let baseline = uniform([plain(), plain(), plain()]);
    let line = baseline[1] - baseline[0];
    let first = uniform([automatic(true, false), automatic(true, false), plain()]);
    close_diff(first[0], baseline[0]);
    close_diff(first[1] - first[0], line + 14.);
    for (middle, last, gap) in [
        (automatic(false, true), plain(), 14.),
        (automatic(true, true), automatic(true, true), 14.),
        (automatic(false, true), ParaProps { space_before: Some(11.), ..plain() }, 14.),
        (automatic(false, false), plain(), 6.),
    ] {
        let measured = uniform([plain(), middle, last]);
        close_diff(measured[2] - measured[1] - line, gap);
    }
}

#[test]
fn automatic_spacing_adds_space_between_cell_paragraphs_and_leaves_containing_row_edges_in_place() {
    let tops = |on| {
        let mut doc = Document::from_text("Prior\nLater");
        let mut table = Table::new(1, 1, 311.);
        table.rows[0].cells[0].blocks = ["Left item", "Right item"]
            .map(|text| {
                let mut p = Paragraph::with_text(text, Default::default());
                p.props = ParaProps { space_before_auto: Some(on), space_after_auto: Some(on), ..plain() };
                skaf_docs_model::para_block(p)
            })
            .to_vec();
        doc.body.insert(1, Arc::new(Block::Grid(table)));
        let fitted = lay(&doc);
        let top = |path| fitted.caret(&Pos::new(StoryRef::Body, path, 0)).unwrap().top;
        [top(Path(vec![1, 0, 0, 0])), top(Path(vec![1, 0, 0, 1])), top(Path::top(2))]
    };
    let p = tops(false);
    let a = tops(true);
    close_diff(p[0], a[0]);
    close_diff((a[1] - a[0]) - (p[1] - p[0]), 14.);
    close_diff(a[2] - a[1], p[2] - p[1]);
}

#[test]
fn automatic_spacing_skips_adjacent_list_items_even_across_list_definitions() {
    crate::test_fonts();
    let mut doc = Document::new();
    let lists = Arc::make_mut(&mut doc.numbering);
    let a = lists.add_list(skaf_docs_model::ListKind::Numbered);
    let b = lists.add_list(skaf_docs_model::ListKind::Numbered);
    let with_num = |num, level, props| ParaProps { numbering: Some(NumRef::new(num, level)), ..props };
    let listed = || with_num(a, 0, automatic(true, true));
    let measured = || with_num(a, 0, ParaProps { space_before: Some(14.), ..plain() });
    for cell in [false, true] {
        let scan = |trio: [ParaProps; 3]| {
            let [x, y, z] = trio;
            layout_props([plain(), x, y, z, plain()], doc.clone(), cell)
        };
        let base = scan([plain(), plain(), plain()]);
        let line = base[1] - base[0];
        for (trio, gaps) in [
            ([listed(), listed(), listed()], [14., 0., 0., 14.]),
            ([listed(), with_num(b, 0, automatic(true, true)), with_num(b, 0, automatic(true, true))], [14., 0., 0., 14.]),
            ([listed(), with_num(a, 1, automatic(true, true)), listed()], [14., 0., 0., 14.]),
            ([listed(), with_num(a, 0, plain()), listed()], [14., 0., 0., 14.]),
            ([listed(), with_num(0, 0, automatic(true, true)), listed()], [14.; 4]),
            ([automatic(true, true), automatic(true, true), automatic(true, true)], [14.; 4]),
            ([measured(), measured(), measured()], [14., 14., 14., 0.]),
        ] {
            let points = scan(trio);
            for ([top, next], expected) in points.array_windows().zip(gaps) {
                close_diff(next - top - line, expected);
            }
        }
    }
}

#[test]
fn vietnamese_lines_wrap_without_inserting_hyphens() {
    crate::test_fonts();
    let mut doc = Document::from_text(&"Buổi chiều những người hướng dẫn tiếp tục chương trình khảo sát quanh vùng đồng bằng Việt Nam. ".repeat(16));
    doc.settings.auto_hyphenation = true;
    let fitted = lay(&doc);
    let (p, _) = first_layout(&fitted);
    assert!(p.lines.len() > 2);
    assert!(p.lines.iter().all(|line| line.hyphen.is_none()));
}

fn display_text(p: Paragraph) -> Vec<display::Draw> {
    let doc = with_paragraph(p);
    display::page_display(&doc, &lay(&doc).pages[0], &Default::default())
}

fn backgrounds(samples: &[display::Draw]) -> Vec<(Rgb, Rect)> {
    samples
        .iter()
        .filter_map(|part| if let display::Draw::Fill { color, rect, text_bg: true, .. } = part { Some((*color, *rect)) } else { None })
        .collect()
}

#[test]
fn highlights_tint_glyphs_and_decoration_strokes_without_tinting_paragraph_backgrounds() {
    crate::test_fonts();
    let yellow = Rgb(255, 255, 0);
    let paragraph_color = Rgb(213, 227, 232);
    let mut p = Paragraph::with_text("Tagged", CharProps { highlight: Some(Highlight::Yellow), ..Default::default() });
    p.push_text(" Unmarked", &Default::default());
    p.props.shading = Some(paragraph_color);
    let original = display_text(p);
    assert!(original.iter().any(|item| matches!(item,display::Draw::Fill{color,text_bg:false,..}if *color==paragraph_color)));
    assert!(backgrounds(&original).iter().any(|(color, _)| *color == yellow));
    assert!(original.iter().any(|item| matches!(item,display::Draw::Glyphs{text,text_bg:Some(bg),..}if text.contains("Tagged")&& *bg==yellow)));
    assert!(original.iter().any(|item| matches!(item,display::Draw::Glyphs{text,text_bg:None,..}if text.contains("Unmarked"))));

    let p = Paragraph::with_text(
        "Checked",
        CharProps { highlight: Some(Highlight::Teal), underline: Some(Underline::Single), strike: Some(true), ..Default::default() },
    );
    let tinted = display_text(p);
    let strokes: Vec<_> =
        tinted.iter().filter_map(|item| if let display::Draw::Line { text_bg, .. } = item { Some(*text_bg) } else { None }).collect();
    assert_eq!(strokes, [Some(Rgb(0, 128, 128)); 2]);
}

#[test]
fn text_background_rectangles_merge_only_across_adjacent_visual_runs() {
    crate::test_fonts();
    let color = Rgb(116, 191, 207);
    let shaded = CharProps { shading: Some(color), ..Default::default() };
    let mut p = Paragraph::new();
    for (label, props) in [
        ("Lake", &shaded),
        ("Blue", &CharProps { highlight: Some(Highlight::Yellow), ..Default::default() }),
        (" uncolored ", &Default::default()),
        ("Shore", &shaded),
    ] {
        p.push_text(label, props);
    }
    let fills = backgrounds(&display_text(p));
    assert_eq!(fills.iter().map(|(color, _)| *color).collect::<Vec<_>>(), [color, Rgb(255, 255, 0), color]);
    let left = fills[0].1;
    assert!((left.right() - fills[1].1.x).abs() < 0.001);
    assert!(fills.iter().all(|(_, r)| r.y == left.y && r.h == left.h && r.w > 0.));

    let mut p = Paragraph::with_text("צפון מערב", shaded.clone());
    p.props.bidi = Some(true);
    let doc = with_paragraph(p);
    let fitted = lay(&doc);
    let colored = backgrounds(&display::page_display(&doc, &fitted.pages[0], &Default::default()));
    let [(_, painted)] = colored.as_slice() else { panic!("expected joined right-to-left shading") };
    let (p, x) = first_layout(&fitted);
    let line = &p.lines[0];
    let left = (line.c0..line.c1).filter_map(|i| line.cl_left(i)).reduce(f32::min).unwrap();
    let right = (line.c0..line.c1).filter_map(|i| line.cl_right(i)).reduce(f32::max).unwrap();
    assert!((painted.x - x - left).abs() < 0.001 && (painted.right() - x - right).abs() < 0.001);

    let blank = CharProps::default();
    for rtl in [false, true] {
        for broken in [false, true] {
            let mut mixed = Paragraph::new();
            for (i, ch) in ["M", "ד", "ה", "X"].into_iter().enumerate() {
                mixed.push_text(ch, if broken && i == 2 { &blank } else { &shaded });
            }
            mixed.props.bidi = Some(rtl);
            let mut blocks = backgrounds(&display_text(mixed));
            assert_eq!(blocks.len(), if broken { 2 } else { 1 });
            if broken {
                blocks.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
                assert!(blocks[0].1.right() + 1. < blocks[1].1.x);
            }
        }
    }
}
