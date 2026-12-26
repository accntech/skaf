//! An unfinished script needs an editable slot after saving and reopening.
use skaf_docs_model::math::{MNode, parse_linear, to_linear};

#[test]
fn unfinished_limits_remain_editable() {
    for fragment in ["∫_0^▒x", "∑^", "∑_()^n▒i", "∑_", "∑_^▒x"] {
        let tree = parse_linear(fragment);
        let saved = to_linear(&tree);
        assert_eq!(tree, parse_linear(&saved), "input {fragment:?}, saved {saved:?}");
    }
}

#[test]
fn independent_upper_and_lower_visibility() -> Result<(), String> {
    for bottom in ["", "_()", "_i"] {
        for top in ["", "^()", "^n"] {
            let expected = format!("∑{bottom}{top}▒x");
            let terms = parse_linear(&expected);
            let [MNode::Nary { sub, sup, sub_hide, sup_hide, .. }] = terms.as_slice() else {
                return Err(format!("expected one n-ary operator in {expected}, got {terms:?}"));
            };
            assert_eq!((*sub_hide, *sup_hide), (bottom.is_empty(), top.is_empty()), "{expected}");
            assert_eq!((sub.is_empty(), sup.is_empty()), (bottom != "_i", top != "^n"), "{expected}");
            assert_eq!(to_linear(&terms), expected);
        }
    }
    Ok(())
}
