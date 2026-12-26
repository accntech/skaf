use super::*;
use skaf_docs_model::math::{ColJc, FracKind, LimLoc, ScriptKind};

fn read_xml(xml: &str) -> Option<(String, bool)> {
    read(&parse(xml)?)
}

#[test]
fn clipboard_finds_the_first_equation_and_preserves_display_mode() {
    let html = "<html><body><div>Note</div><P>Area <m:math mode='display'><m:mi>A</m:mi><m:mo>=</m:mo><m:msup><m:mi>r</m:mi><m:mn>2</m:mn></m:msup></m:math><math><mn>9</mn></math>";
    assert_eq!(read_xml(html), Some(("A=r^2".into(), true)));
    assert_eq!(read_xml("<p>Partial <math><mi>y"), Some(("y".into(), false)));
    assert_eq!(read_xml("<p>Area only</p>"), None);
}

#[test]
fn annotation_precedes_presentation_with_tex_as_a_fallback() {
    let equation = "<math><semantics><mn>99</mn><annotation encoding='APPLICATION/X-UNICODEMATH'> x&amp;=8 </annotation><annotation encoding='application/x-tex'>z</annotation></semantics></math>";
    assert_eq!(read_xml(equation), Some(("x&=8".into(), false)));
    let equation = r"<math><semantics><mrow/><annotation encoding='application/x-tex'>\frac{3}{7}</annotation></semantics></math>";
    assert_eq!(read_xml(equation), Some(("3/7".into(), false)));
    let equation = r"<math><semantics><mi>p</mi><annotation encoding='application/x-tex'>\pi</annotation></semantics></math>";
    assert_eq!(read_xml(equation), Some(("p".into(), false)));
}

#[test]
fn presentation_recovers_ranges_and_implicit_function_arguments() {
    let xml = "<math><msubsup><mo>∑</mo><mn>1</mn><mi>n</mi></msubsup><mi>j</mi><mi>sin</mi><msqrt><mi>x</mi></msqrt></math>";
    let tree = to_tree(&parse(xml).unwrap());
    assert!(matches!(&tree[..], [
        MNode::Nary { chr: '∑', lim_loc: Some(LimLoc::SubSup), e: operand, .. },
        MNode::Func { name, e: radical }
    ] if to_linear(operand) == "j" && to_linear(name) == "sin" && to_linear(radical) == "√x"));
}

#[test]
fn empty_fraction_rule_and_all_border_flags_survive_import() {
    let el = parse("<math><mfrac linethickness='0px'><mi>a</mi><mi>b</mi></mfrac><menclose notation='actuarial cross verticalstrike'><mn>7</mn></menclose></math>").unwrap();
    let tree = to_tree(&el);
    assert!(matches!(
        &tree[..],
        [MNode::Frac { kind: FracKind::NoBar, .. }, MNode::BorderBox { hide: [false, true, true, false], strike: [false, true, true, true], .. }]
    ));
}

#[test]
fn parser_decodes_pre_scripts_and_post_scripts_without_empty_slots() {
    let tree = to_tree(&parse("<math><mmultiscripts><mi>T</mi><mi>i</mi><none/><mprescripts/><none/><mn>4</mn></mmultiscripts></math>").unwrap());
    assert!(matches!(&tree[..], [MNode::Script {kind: ScriptKind::Sub, base, sub, sup}] if to_linear(sub) == "i" && sup.is_empty()
        && matches!(&base[..], [MNode::Script {kind: ScriptKind::Pre, sub, sup, ..}] if sub.is_empty() && to_linear(sup) == "4")));
}

#[test]
fn one_column_preserves_matrix_or_array_semantics() {
    let column = "<mtr><mtd columnalign='right'><mn>4</mn></mtd></mtr><mtr><mtd><mn>5</mn></mtd></mtr>";
    for marked in [false, true] {
        let modifier = if marked { " displaystyle='true'" } else { "" };
        let parsed = parse(&format!("<math><mtable{modifier}>{column}</mtable></math>")).unwrap();
        let tree = to_tree(&parsed);
        if marked {
            assert!(matches!(&tree[..], [MNode::EqArr {rows}] if rows.len() == 2));
        } else {
            assert!(matches!(&tree[..], [MNode::Matrix {rows, col_jc}] if rows.len() == 2 && col_jc == &[ColJc::Right]));
        }
    }
    let tree = to_tree(&parse("<math><mtable><mlabeledtr><mtd><mrow><malignmark/><mi>r</mi></mrow></mtd></mlabeledtr></mtable></math>").unwrap());
    assert!(matches!(&tree[..], [MNode::EqArr {rows}] if rows.len() == 1));
}

#[test]
fn serialized_equations_preserve_source_and_never_emit_untrusted_markup() {
    let source = "α=√(r^2+s^2)";
    let output = linear_to_mathml(source, true);
    assert!(output.contains("<msqrt>") && output.contains("<msup>"));
    assert_eq!(read_xml(&output), Some((source.into(), true)));
    let text = "unchanged <annotation>& words";
    let output = to_mathml(&[MNode::Run(skaf_docs_model::math::MRun { text: text.into(), nor: true, ..Default::default() })], false, text);
    assert_eq!(output.matches("<annotation").count(), 1);
    assert!(output.contains("unchanged &lt;annotation&gt;&amp; words"));
    assert_eq!(read_xml(&output), Some((text.into(), false)));
}

#[test]
fn deeply_nested_expressions_and_large_sibling_lists_are_bounded() {
    let deep = format!("<math>{}x{}</math>", "<mrow>".repeat(5000), "</mrow>".repeat(5000));
    assert!(parse(&deep).is_some());
    let wide = format!("<math>{}<mi>tail</mi></math>", "<mi>x</mi>".repeat(MAX_NODES + 500));
    let math = parse(&wide).unwrap();
    assert_eq!(math.children.len(), MAX_NODES);
    assert!(read(&math).is_some_and(|(text, _)| text.len() == MAX_NODES));

    let repeated = vec![MNode::Run(skaf_docs_model::math::MRun::new("r")); MAX_NODES * 2];
    let xml = to_mathml(&repeated, false, "");
    assert!(xml.ends_with("</math>"));
    assert!(xml.matches("<mi>").count() < repeated.len());
}

#[test]
fn interchange_script_groups_keep_the_complete_base_without_visible_fences() {
    let fx = "<math><msup><mrow><mi>m</mi><mi>c</mi></mrow><mn>2</mn></msup></math>";
    let (linear, _) = read_xml(fx).unwrap();
    assert_eq!(linear, "〖mc〗^2");
    let editor = skaf_docs_model::math::parse_linear(&linear);
    let [MNode::Script { base, sup, .. }] = &editor[..] else { panic!("expected a script") };
    assert!(matches!(&base[..], [MNode::Run(run)] if run.text == "mc"));
    assert_eq!(to_linear(sup), "2");
}

#[test]
fn interchange_number_uses_the_whole_numeric_atom_as_fraction_numerator() {
    let xml = linear_to_mathml("2,35/10", false);
    assert!(xml.contains("<mfrac><mrow><mn>2,35</mn></mrow>"));
    assert_eq!(read_xml(&xml), Some(("2,35/10".into(), false)));
    let grouping = skaf_docs_model::math::parse_linear("2,35/10");
    assert!(grouping.len() > 1);
}

#[test]
fn document_type_entities_are_never_expanded() {
    let xml = "<!DOCTYPE math [<!ENTITY ex 'expanded'>]><math><mi>&ex;</mi></math>";
    assert!(parse(xml).is_none());
}
