use super::*;

#[test]
fn rule_priority_is_independent_of_declaration_order_and_spelling() {
    for (sheet, inline, color) in [
        ("color:#123456", "color:#abcdef", Rgb(171, 205, 239)),
        ("color:#123456 !important", "color:#abcdef", Rgb(18, 52, 86)),
        ("color:#123456 !important", "color:#abcdef !IMPORTANT", Rgb(171, 205, 239)),
        ("", "color:#123456 !important;color:#abcdef", Rgb(18, 52, 86)),
    ] {
        let f = parse(&format!("<style>p{{{sheet}}}</style><p style='{inline}'>sample"));
        assert_eq!(run(paragraph(&f.blocks[0]), 0).1.color, Some(color));
    }
    let f = parse("<p style='text-align:center !IMPORTANT; color:#123456 !Important; font-weight:700 !IMPORTANT; font-size:15pt ! important'>label");
    assert_eq!(f.blocks.len(), 1);
    let p = paragraph(&f.blocks[0]);
    let fmt = run(p, 0).1;
    assert_eq!((p.align, fmt.bold, fmt.size, fmt.color), (Some(Align::Center), true, Some(15.), Some(Rgb(18, 52, 86))));
}

#[test]
fn selector_specificity_comments_and_unsupported_rules() {
    let f = parse(
        "<style><!--p{font-size:11pt;color:#123456} .caption{font-size:19pt} p.caption{font-weight:bold} /* p{ } */ @media print{p{color:red}} div p,li:hover{font-style:italic} .005{ text-align:center } --></style><p>one<p class='other caption'>two<p class=caption style='font-size:9pt'>three<p class=005>four",
    );
    for (i, (size, bold)) in [(11., false), (19., true), (9., true), (11., false)].into_iter().enumerate() {
        let fmt = run(paragraph(&f.blocks[i]), 0).1;
        assert_eq!((fmt.size, fmt.bold, fmt.italic, fmt.color), (Some(size), bold, false, Some(Rgb(18, 52, 86))));
    }
    assert_eq!(paragraph(&f.blocks[3]).align, Some(Align::Center));
}

#[test]
fn font_sizes_use_points_and_clamp_offsets() {
    for (open, close, size) in [
        ("<small>", "</small>", 10.),
        ("<big>", "</big>", 14.),
        ("<span style='font-size:xxx-large'>", "</span>", 36.),
        ("<span style='font-size:smaller'>", "</span>", 10.),
    ] {
        let f = parse(&format!("before{open}value{close}after"));
        assert_eq!(run(paragraph(&f.blocks[0]), 1).1.size, Some(size));
    }
    for (size, points) in [
        ("+1", Some(13.5)),
        ("-1", Some(10.)),
        ("5", Some(18.)),
        ("+2147483647", Some(36.)),
        ("--2147483648", Some(36.)),
        ("-2147483647", Some(7.5)),
        ("+99999999999", None),
    ] {
        let f = parse(&format!("<font size='{size}'>caption</font>"));
        let (text, fmt) = run(paragraph(&f.blocks[0]), 0);
        assert_eq!(text, "caption");
        if let Some(expected) = points {
            assert_eq!(fmt.size, Some(expected));
        }
    }
}

#[test]
fn paragraph_geometry_preserves_units_and_ignores_unparseable_lengths() {
    let f = parse(
        "<style>.item{margin:8pt 0.5in 4pt; text-indent:-9pt; line-height:125%}</style><p class=item>one<p style='margin-top:0,3px;margin-bottom:auto;line-height:16pt'>two<p>three",
    );
    assert_eq!(
        paragraph(&f.blocks[0]).spacing,
        Spacing {
            before: Some(8.),
            after: Some(4.),
            left: Some(36.),
            right: Some(36.),
            first: Some(-9.),
            line: Some(LineSpacing::Multiple(1.25)),
            ..Spacing::default()
        }
    );
    assert_eq!(paragraph(&f.blocks[1]).spacing, Spacing { line: Some(LineSpacing::fixed(16.)), ..Spacing::default() });
    assert_eq!(paragraph(&f.blocks[2]).spacing, Spacing::default());
    for (element, rule) in [("p", "page-break-after:always"), ("div", "break-after:page")] {
        let f = parse(&format!("<{element} style='{rule}'>{}</{element}><p>remaining", if element == "p" { "begin" } else { "<p>begin</p>" }));
        assert_eq!(lines(&f), ["begin", "remaining"]);
        assert!(!paragraph(&f.blocks[0]).page_break && paragraph(&f.blocks[1]).page_break);
    }
}

#[test]
fn page_mode_sets_margins_fonts_and_empty_paragraph_metrics() {
    use skaf_docs_model::props::LineSpacing as EditorLine;
    let html = "<style>.spaced{margin-bottom:12px}.reset{margin:0in}</style><p>first<h1>heading</h1><p class=spaced><span class=reset>reset</span><p class=spaced>keep<div>bare</div><p>&nbsp;</p><table><tr><td>inside</table>";
    let doc = import_page(html, &|_| None).expect("page import");
    let first = editor_para(&doc, 0);
    assert_eq!((first.props_at(0).font.as_deref(), first.props_at(0).size), (Some(PAGE_FONT), Some(12.)));
    assert_eq!(first.props.line_spacing, Some(EditorLine::Multiple(1.)));
    let head = editor_para(&doc, 1).props_at(0);
    assert_eq!(
        (head.bold, head.size, head.color),
        (Some(true), Some(24.), Some(skaf_docs_model::props::TextColor::explicit(skaf_docs_model::Rgb(0, 0, 0))))
    );
    for (i, before, after, size) in [
        (0, Some(true), Some(true), None),
        (1, Some(true), Some(true), None),
        (2, Some(true), None, Some(0.)),
        (3, Some(true), None, Some(9.)),
        (4, None, None, None),
    ] {
        let p = &editor_para(&doc, i).props;
        assert_eq!((p.space_before_auto, p.space_after_auto, p.space_before, p.space_after), (before, after, None, size));
    }
    let blank = editor_para(&doc, 5);
    assert_eq!(blank.mark.size, Some(12.));
    assert!(blank.is_empty());
    let Block::Grid(t) = doc.body[6].as_ref() else { panic!("missing page table") };
    let Block::Text(cell) = t.rows[0].cells[0].blocks[0].as_ref() else { panic!("missing cell paragraph") };
    assert_eq!(cell.props.line_spacing, Some(EditorLine::Multiple(1.)));
    let doc = import_page("<body style='color:#334455'><h1>Q</h1><p style='font-family:sans-serif'>S<p style='font-family:serif'>R", &|_| None)
        .expect("page fonts");
    assert_eq!(editor_para(&doc, 0).props_at(0).color, Some(skaf_docs_model::props::TextColor::explicit(skaf_docs_model::Rgb(51, 68, 85))));
    for (i, font) in [(1, "Arial"), (2, PAGE_FONT)] {
        assert_eq!(editor_para(&doc, i).props_at(0).font.as_deref(), Some(font));
    }
    for fragment in [html, "<p style='font-family:sans-serif'>sample"] {
        let flow = parse(fragment);
        let p = paragraph(&flow.blocks[0]);
        assert!(run(p, 0).1.font.is_none());
        assert_eq!(p.spacing, Spacing::default());
    }
}

#[test]
fn stylesheet_limits_and_invalid_selectors_preserve_body_text() {
    let doc=import_page("<style>@charset 'utf-8'; @import url(style.css); .a{color:#334455} body{margin:16px}.b{margin:3 6% medium}</style><body><p class=a>A</p>B<p class=b>C",&|_|None).expect("page rules");
    assert_eq!(editor_para(&doc, 0).props_at(0).color, Some(skaf_docs_model::props::TextColor::explicit(skaf_docs_model::Rgb(51, 68, 85))));
    let bare = &editor_para(&doc, 1).props;
    assert_eq!((bare.indent_left, bare.space_before), (None, None));
    let invalid = &editor_para(&doc, 2).props;
    assert_eq!((invalid.space_before_auto, invalid.indent_left), (Some(true), None));
    let long = "unused:1;".repeat(650);
    let f = parse(&format!("<style>p{{{long}color:red}}</style><p style='color:blue'>priority"));
    assert_eq!(run(paragraph(&f.blocks[0]), 0).1.color, Some(Rgb(0, 0, 255)));
    let fanout = format!("{}p{{color:blue;{}}}", "p,".repeat(20_000), "x:1;".repeat(200_000));
    let rules = ".q{color:blue}".repeat(20_000);
    for sheet in ["{", "}", "p{", "@media {p{x}", ".q{color:blue", "/*unclosed", ".{}", "p..q{}", "\0.ñ{x:y}", &fanout, &rules] {
        let doc = import_page(&format!("<style>{sheet}</style><p class='q ñ'>survives</p><td style='width:1e40px'>end</td>"), &|_| None)
            .expect("page with invalid rules");
        assert!(doc.plain_text(Default::default()).contains("survives"));
    }
}

#[test]
fn a_list_item_with_mixed_backgrounds_keeps_its_number_and_run_colors() {
    let flow = parse("<ol><li><div style='background:#abcd12'>highlight</div>plain</li></ol>");
    assert_eq!(flow.blocks.len(), 1);
    let p = paragraph(&flow.blocks[0]);
    assert!(p.list.as_ref().is_some_and(|l| l.ordered));
    assert_eq!(run(p, 0).1.background, Some(Rgb(0xab, 0xcd, 0x12)));
    assert_eq!(run(p, 1).1.background, None);
    assert_eq!(p.extra.as_ref().and_then(|e| e.shading), None);
}
