mod stacked_scripts;

#[test]
fn nested_equations_survive_linear_conversion() {
    use skaf_docs_model::math::{parse_linear, to_linear};
    for expression in ["a^b^c", "α_1^2", "(x+y)^2", "x_1+x_2"] {
        let tree = parse_linear(expression);
        let written = to_linear(&tree);
        assert!(!written.is_empty());
        assert_eq!(parse_linear(&written), tree, "{expression} became {written}");
    }
}
