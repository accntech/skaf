use super::*;
use skaf_docs_model::math_edit::{MathPos, move_right, units};

const PAGE: f32 = 400.0;
const SUM: &str = "y=a+b+c+d+e+f+g+h+i+j+k+l+m+n+o+p+q+r+s+t+u+v+w";

fn resolved_style() -> ResolvedChar {
    skaf_docs_model::styles::StyleSheet::default().resolve_char(None, &Default::default())
}

fn render(math: &Math, text: &str, display: bool, width: f32, props: &MathProps) -> MathLayout {
    crate::test_fonts();
    layout_equation(math, text, &resolved_style(), display, width, props, &mut 0)
}

fn formula(text: &str, display: bool) -> MathLayout {
    render(&Math::default(), text, display, PAGE, &MathProps::default())
}

fn elements(nodes: Vec<MNode>) -> Math {
    Math { nodes, ..Math::default() }
}

fn text_run(content: &str) -> MNode {
    MNode::Run(MRun::new(content))
}

fn parse(content: &str) -> Math {
    elements(parse_linear(content))
}

#[derive(Debug)]
struct Fragment<'a> {
    x: f32,
    baseline: f32,
    size: f32,
    text: &'a str,
}

fn fragments(result: &MathLayout) -> impl Iterator<Item = Fragment<'_>> {
    result.items.iter().filter_map(|item| match item {
        MItem::Glyphs { size, text, glyphs, .. } => glyphs.first().map(|&(_, x, baseline)| Fragment { x, baseline, size: *size, text }),
        _ => None,
    })
}

fn rows(result: &MathLayout) -> Vec<Vec<Fragment<'_>>> {
    let mut parts: Vec<_> = fragments(result).collect();
    parts.sort_by(|a, b| b.baseline.total_cmp(&a.baseline));
    let mut baselines: Vec<Vec<Fragment<'_>>> = Vec::new();
    for part in parts {
        if let Some(row) = baselines.last_mut().filter(|row| (row[0].baseline - part.baseline).abs() < 0.5) {
            row.push(part);
        } else {
            baselines.push(vec![part]);
        }
    }
    for row in &mut baselines {
        row.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    baselines
}

fn near(actual: f32, expected: f32, allowance: f32) {
    assert!((actual - expected).abs() < allowance, "expected {expected}, got {actual}");
}

fn array(input: &[&str]) -> MathLayout {
    let rows = input.iter().map(|row| vec![text_run(row)]).collect();
    render(&elements(vec![MNode::EqArr { rows }]), "", true, PAGE, &MathProps::default())
}

#[test]
fn equation_arrays_centre_unsplit_rows_and_keep_aligned_columns() {
    for (short, long, measured_long) in [("a", "bbbbbb&c", "bbbbbbc"), ("a", "bbbbbbc", "bbbbbbc"), ("mmm", "x&yyyyyyyy", "xyyyyyyyy")] {
        let m = array(&[short, long]);
        let rows = rows(&m);
        assert_eq!(rows.len(), 2);
        let top_start = rows[0][0].x;
        let bottom_start = rows[1][0].x;
        assert!(top_start >= -0.5 && bottom_start >= -0.5);
        assert!(top_start > bottom_start + 1.0);
        near(bottom_start, 0.0, 0.5);
        near(top_start, bottom_start + (m.width - bottom_start - formula(short, true).width) / 2.0, 1.0);
        assert!(m.width < formula(measured_long, true).width + 1.0);
    }
    let text = "bbbbbbbbbb";
    let m = array(&[text, "a&c"]);
    let rows = rows(&m);
    assert_eq!(rows.len(), 2);
    near(rows[0][0].x, 0.0, 0.5);
    let aligned = rows[1][0].x;
    assert!(aligned > 1.0);
    near(aligned, (m.width - formula("a", true).width - formula("c", true).width) / 2.0, 1.0);
    near(m.width, formula(text, true).width, 1.0);
    assert!(m.width > array(&["a&c"]).width + 1.0);
}

#[test]
fn long_display_formula_wraps_according_to_the_operator_setting() {
    let defaults = MathProps::default();
    let plain = Math::default();
    let wide = render(&plain, SUM, true, 1e4, &defaults);
    assert_eq!(rows(&wide).len(), 1);
    let width = wide.width * 0.45;
    assert!(width > 2.0 * defaults.continuation.indent);
    for (operator, ends_with_plus, next_starts_with_plus, right) in
        [(BrkBin::Before, false, true, false), (BrkBin::After, true, false, false), (BrkBin::Repeat, true, true, true)]
    {
        let mut props = MathProps::default();
        props.operators.placement = operator;
        props.continuation.at_right = right;
        let laid = render(&plain, SUM, true, width, &props);
        let lines = rows(&laid);
        assert!(lines.len() >= 2, "{lines:?}");
        if !matches!(operator, BrkBin::Before) {
            assert_eq!(lines[0].last().unwrap().text == "+", ends_with_plus);
        }
        assert_eq!(lines[1][0].text == "+", next_starts_with_plus);
        if matches!(operator, BrkBin::Before) {
            near(laid.width, width, 0.01);
            assert!(matches!(lines[0][0].text, "𝑦" | "y"));
            near(lines[0][0].x, 0.0, 0.01);
            for row in &lines[1..] {
                assert_eq!(row[0].text, "+");
                near(row[0].x, props.continuation.indent, 0.01);
            }
            assert!(lines.iter().flatten().all(|part| part.x < width));
        }
    }
    assert_eq!(rows(&render(&plain, SUM, false, width, &defaults)).len(), 1);
    let fraction = format!("y=({})/2", SUM.strip_prefix("y=").unwrap());
    let laid = render(&plain, &fraction, true, width, &defaults);
    assert!(laid.width > width && laid.items.iter().any(|item| matches!(item, MItem::Rect { .. })));
}

#[test]
fn simple_fence_allows_display_wrap_and_keeps_caret_paths() {
    let short = "0.524637+1.221949+1.413971+1.581638+1.736821+2.102351";
    let long = format!("{short}+2.761324+3.410289");
    let prefix = "≈0.5\u{2009}";
    let fenced = |sum| {
        elements(vec![
            text_run("Q"),
            text_run(prefix),
            MNode::Delim { beg: Some('('), end: Some(')'), sep: None, grow: false, shp_match: false, elems: vec![vec![text_run(sum)]] },
        ])
    };
    let props = MathProps::default();
    let wide = |sum| render(&fenced(sum), "", true, 1e4, &props).width;
    let available = 468.0_f32.clamp(wide(short) + 1.0, wide(&long) - 1.0);
    let equation = render(&fenced(&long), "", true, available, &props);
    let shown = rows(&equation);
    assert!(shown.len() >= 2);
    for row in &shown[1..] {
        near(row[0].x, props.continuation.indent.min(available / 2.0), 0.01);
        assert_eq!(row[0].text, "+");
    }
    let text: String = shown.iter().flatten().map(|part| part.text).collect();
    assert!(text.ends_with(&format!("({long})")), "{text}");
    assert!(equation.width <= available + 0.01);
    assert!(equation.slots.iter().all(|slot| (-0.01..=available + 0.01).contains(&slot.x)));
    let opening = equation.slot(&[(2, 0)], 0).unwrap();
    let closing = equation.slot(&[(2, 0)], long.len()).unwrap();
    assert_eq!((opening.off, closing.off), (0, long.len()));
    assert!(closing.y < opening.y);
    let next_pos = prefix.chars().count() + 2;
    let next = equation.slot(&[], next_pos).unwrap();
    assert_eq!(next.off, next_pos);
    assert!(next.x > closing.x);
    near(next.y, closing.y, 0.01);
    assert_eq!(rows(&render(&fenced(short), "", true, available, &props)).len(), 1);
    assert_eq!(rows(&render(&fenced(&long), "", false, available, &props)).len(), 1);
}

#[test]
fn equations_follow_manual_breaks_and_operator_alignment() {
    let props = MathProps::default();
    for alignment in [0, 1] {
        let mut continued = MRun::new("+c");
        continued.brk = Some(alignment);
        let laid = render(&elements(vec![text_run("a=b"), MNode::Run(continued)]), "", true, PAGE, &props);
        let rows = rows(&laid);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].text, "+");
        if alignment == 0 {
            near(rows[1][0].x, props.continuation.indent, 0.01);
            assert!(laid.width < PAGE);
        } else {
            near(rows[1][0].x, rows[0].iter().find(|part| part.text == "=").unwrap().x, 0.01);
        }
    }
    let short = formula("a+b=c", true);
    assert_eq!(rows(&short).len(), 1);
    assert!(short.width < PAGE);
    near(short.width, formula("a+b=c", false).width, 0.01);
}

fn height(layout: &MathLayout) -> f32 {
    layout.ascent + layout.descent
}

#[test]
fn mathematical_notation_affects_metrics_and_glyph_placement() {
    let flat = formula("ab", true);
    let fraction = formula("a/b", true);
    assert!(fraction.ascent > flat.ascent + 2.0 && fraction.descent > flat.descent + 2.0);
    assert!(fraction.width < flat.width * 1.2);
    assert!(fraction.items.iter().any(|item| matches!(item, MItem::Rect { .. })));

    let script = formula("x^2", false);
    let glyphs: Vec<_> = fragments(&script).collect();
    assert_eq!(glyphs.len(), 2);
    assert!(glyphs[1].size < glyphs[0].size && glyphs[1].baseline > 2.0);

    let plus = formula("+", false).width;
    let tight = formula("ab", false).width;
    assert!(formula("a+b", false).width > tight + plus + 2.0);
    assert!(formula("−b", false).width < formula("b", false).width + plus + 1.0);

    const SUM_WITH_LIMITS: &str = "∑_(i=1)^n▒i";
    let display = formula(SUM_WITH_LIMITS, true);
    let inline = formula(SUM_WITH_LIMITS, false);
    assert!(height(&display) > height(&inline));
    assert!(display.width < inline.width + 4.0);
    assert!(height(&formula("((a)/(b))", true)) > 1.4 * height(&formula("(x)", true)));
}

#[test]
fn math_constructs_render_finite_glyph_positions() {
    let operand = || vec![text_run("x")];
    let mut nodes = vec![
        MNode::Bar { top: false, e: operand() },
        MNode::BorderBox { hide: [false; 4], strike: [true; 4], e: operand() },
        MNode::Boxed { e: operand() },
        MNode::GroupChr { chr: '⏟', top: false, e: operand() },
        MNode::EqArr { rows: vec![vec![text_run("x&=1")], vec![text_run("y&=22")]] },
        MNode::Matrix { rows: vec![vec![operand(), operand()], vec![operand(), vec![]]], col_jc: vec![] },
        MNode::Phant { show: false, zero_wid: false, zero_asc: false, zero_desc: true, e: operand() },
        MNode::Lim { upper: false, e: vec![MNode::Run(MRun::plain("lim"))], lim: operand() },
        MNode::Rad { deg: operand(), deg_hide: false, e: operand() },
        MNode::Script { kind: ScriptKind::Pre, base: operand(), sub: operand(), sup: operand() },
        MNode::Delim { beg: None, end: Some('|'), sep: Some('|'), grow: true, shp_match: true, elems: vec![operand(), operand()] },
        MNode::Run(MRun { nor: true, ..MRun::new("text") }),
        MNode::Run(MRun { scr: MScr::DoubleStruck, ..MRun::new("R") }),
    ];
    nodes.extend(['\u{302}', '\u{305}'].map(|chr| MNode::Acc { chr, e: operand() }));
    nodes.extend([FracKind::Skewed, FracKind::Linear, FracKind::NoBar].map(|kind| MNode::Frac { kind, num: operand(), den: operand() }));
    for node in nodes {
        let equation = elements(vec![node]);
        let laid = render(&equation, "", true, PAGE, &MathProps::default());
        assert!(laid.width > 0.0 && height(&laid) > 0.0, "{:?}", equation.nodes);
        for item in &laid.items {
            if let MItem::Glyphs { glyphs, .. } = item {
                assert!(glyphs.iter().all(|&(_, x, y)| x.is_finite() && y.is_finite()), "{:?}", equation.nodes);
            }
        }
    }
}

#[test]
fn symbols_missing_in_the_math_font_use_a_covering_face() {
    crate::test_fonts();
    let (face, _) = skaf_docs_fonts::math::resolve_math("Cambria Math");
    let Some(symbol) = "⨌⫿⟅ア中가".chars().find(|&symbol| !face.covers(symbol) && FontDb::global().fallback_for(symbol, face.id()).is_some())
    else {
        return;
    };
    let expression = || vec![text_run("x")];
    let cases = [
        MNode::Nary { chr: symbol, lim_loc: None, grow: false, sub_hide: true, sup_hide: true, sub: vec![], sup: vec![], e: expression() },
        MNode::Delim { beg: Some(symbol), end: Some(symbol), sep: None, grow: true, shp_match: false, elems: vec![expression()] },
        MNode::Acc { chr: symbol, e: expression() },
        MNode::GroupChr { chr: symbol, top: true, e: expression() },
    ];
    for node in cases {
        let math = elements(vec![node]);
        for display in [true, false] {
            let laid = render(&math, "", display, PAGE, &MathProps::default());
            for item in &laid.items {
                if let MItem::Glyphs { glyphs, .. } = item {
                    assert!(glyphs.iter().all(|&(glyph, _, _)| glyph != 0), "{symbol:?} {:?}", math.nodes);
                }
            }
        }
    }
}

#[test]
fn editor_stops_and_hit_testing_follow_math_arguments() {
    let expression = parse("x=(-b±√(b^2-4ac))/2a+■(a&b@c&d)");
    let rendered = render(&expression, "", true, PAGE, &MathProps::default());
    let positions = std::iter::successors(Some(MathPos::default()), |current| move_right(&expression.nodes, current));
    let mut last = 0;
    for (index, position) in positions.enumerate() {
        assert!(index < 499, "navigation did not terminate");
        assert!(rendered.slot(&position.path, position.off).is_some_and(|slot| slot.off == position.off), "{position:?}");
        last = position.off;
    }
    assert_eq!(last, units(&expression.nodes));
    let denominator = rendered.slots.iter().find(|slot| slot.path == [(1, 1)]).unwrap();
    assert_eq!(rendered.hit(denominator.x + 1.0, denominator.y).unwrap().path, [(1, 1)]);

    let fraction = render(&parse("y=(a+b)/c"), "", true, PAGE, &MathProps::default());
    let (numerator_start, numerator_end, numerator_top, numerator_bottom) = fraction.arg_extent(&[(1, 0)]).unwrap();
    let (denominator_start, denominator_end, denominator_top, denominator_bottom) = fraction.arg_extent(&[(1, 1)]).unwrap();
    assert!(numerator_start > 0.0 && numerator_end > numerator_start && numerator_end <= fraction.width);
    assert!(denominator_end > denominator_start && denominator_end <= fraction.width);
    assert!(numerator_bottom < 0.0 && numerator_top <= fraction.ascent + 0.01);
    assert!(denominator_top < -numerator_bottom && denominator_bottom > 0.0 && denominator_bottom <= fraction.descent + 0.01);
    let (left, right, ..) = fraction.arg_extent(&[]).unwrap();
    near(left, 0.0, 0.01);
    near(right, fraction.width, 0.01);
    assert!(fraction.arg_extent(&[(9, 0)]).is_none());
}

#[test]
fn missing_math_arguments_are_screen_only() {
    let placeholders = render(&parse("⬚/⬚"), "", true, PAGE, &MathProps::default());
    assert!(placeholders.items.iter().all(|item| matches!(item, MItem::ScreenOnly(_) | MItem::Rect { .. })));
    assert!(placeholders.slot(&[(0, 0)], 0).is_some_and(|slot| slot.off == 0));
    let empty = formula("", true);
    assert!(empty.width > 10.0);
    assert!(empty.items.iter().all(|item| matches!(item, MItem::ScreenOnly(_))));
}

#[test]
fn equation_numbering_advances_and_paints_at_the_right_margin() {
    let labeled = render(&parse("E=mc^2#(1)"), "", true, PAGE, &MathProps::default());
    near(labeled.width, PAGE, 0.01);
    let (left, right) = fragments(&labeled).fold((f32::MAX, 0.0_f32), |(left, right), part| (left.min(part.x), right.max(part.x)));
    assert!(left > 120.0 && left < 220.0);
    assert!(right > 350.0);
    let math = parse("a=b#");
    let mut counter = 4;
    layout_equation(&math, "", &resolved_style(), true, PAGE, &MathProps::default(), &mut counter);
    assert_eq!(counter, 5);
    assert_eq!(auto_numbers(&math, true), 1);
}

#[test]
fn math_alphabet_converts_characters_with_unicode_exceptions() {
    crate::test_fonts();
    for (input, bold, italic, script, expected) in [
        ('x', false, true, MScr::Roman, '𝑥'),
        ('h', false, true, MScr::Roman, 'ℎ'),
        ('R', false, false, MScr::DoubleStruck, 'ℝ'),
        ('α', false, true, MScr::Roman, '𝛼'),
        ('2', false, true, MScr::Roman, '2'),
        ('A', true, false, MScr::Roman, '𝐀'),
    ] {
        assert_eq!(math_alnum(input, bold, italic, script), expected);
    }
}

#[test]
fn layout_limits_handle_deep_empty_and_wide_math() {
    let props = MathProps::default();
    let mut deep = vec![text_run("x")];
    for _ in 0..500 {
        deep = vec![MNode::Frac { kind: FracKind::Bar, num: deep, den: vec![] }];
    }
    render(&elements(deep), "", true, PAGE, &props);

    let missing_operator =
        MNode::Nary { chr: '\0', lim_loc: None, grow: true, sub_hide: false, sup_hide: false, sub: vec![], sup: vec![], e: vec![] };
    let unavailable_fence = MNode::Delim { beg: Some('\u{10FFFF}'), end: None, sep: None, grow: true, shp_match: false, elems: vec![] };
    let mut preceding = Vec::new();
    for node in [
        MNode::Matrix { rows: vec![vec![]], col_jc: vec![] },
        missing_operator,
        MNode::Run(MRun { size: Some(f32::NAN), ..MRun::default() }),
        unavailable_fence,
        MNode::EqArr { rows: vec![] },
    ] {
        let lone = render(&elements(vec![node.clone()]), "", true, PAGE, &props);
        preceding.push(node);
        let combined = render(&elements(preceding.clone()), "", true, PAGE, &props);
        for layout in [lone, combined] {
            assert!([layout.width, layout.ascent, layout.descent].into_iter().all(f32::is_finite));
        }
    }

    let many_runs = elements(
        (0..2000)
            .map(|index| {
                let mut run = MRun::new("−+=");
                if index % 3 == 0 {
                    run.brk = Some((index % 256) as u8);
                }
                MNode::Run(run)
            })
            .collect(),
    );
    for width in [0.0, f32::NAN, 1e9] {
        for rule in [BrkBin::Before, BrkBin::After, BrkBin::Repeat] {
            let props = MathProps::new(rule, BrkBinSub::PlusMinus, f32::INFINITY, width == 0.0);
            let laid = render(&many_runs, "", true, width, &props);
            assert!(laid.width.is_finite() && laid.descent.is_finite(), "width {width}, binary break {rule:?}");
        }
    }
}

#[test]
fn text_run_layout_scales_linearly() {
    let eq = |len| elements(vec![MNode::Run(MRun { nor: true, ..MRun::new("a".repeat(len)) })]);
    let render_run = |math: &Math| drop(std::hint::black_box(render(math, "", false, 1e6, &MathProps::default())));
    crate::tests::linear::assert_linear_steps("math text run", 400, eq, render_run);
}
