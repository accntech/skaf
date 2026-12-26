//! Linear equation syntax uses right-associative repeats and explicit visible groups.

use skaf_docs_model::math::{Arg, MNode, MRun, ScriptKind, parse_linear};

fn run(value: &str) -> Arg {
    vec![MNode::Run(MRun::new(value))]
}

fn script(base: Arg, sub: Arg, sup: Arg) -> Arg {
    let kind = match (sub.is_empty(), sup.is_empty()) {
        (true, _) => ScriptKind::Sup,
        (_, true) => ScriptKind::Sub,
        _ => ScriptKind::SubSup,
    };
    vec![MNode::Script { kind, base, sub, sup }]
}

fn chain(op: char, prefix: Arg, operands: &[&str]) -> Arg {
    let Some((last, inner)) = operands.split_last() else { return prefix };
    let wrap = |base, suffix| if op == '^' { script(base, vec![], suffix) } else { script(base, suffix, vec![]) };
    wrap(prefix, inner.iter().rev().fold(run(last), |suffix, term| wrap(run(term), suffix)))
}

#[test]
fn repeated_script_operators_bind_from_the_last_operand() {
    for (input, operator, initial, tail) in [
        ("a^b^c", '^', "a", &["b", "c"][..]),
        ("a_b_c", '_', "a", &["b", "c"][..]),
        ("x^2^3", '^', "x", &["2", "3"][..]),
        ("a^b^c^d", '^', "a", &["b", "c", "d"][..]),
    ] {
        assert_eq!(parse_linear(input), chain(operator, run(initial), tail), "{input}");
    }
}

#[test]
fn mixed_operators_start_a_pair_while_parentheses_keep_the_base_group() {
    for (source, lower, upper) in [("a_b^c", "b", "c"), ("a^b_c", "c", "b")] {
        assert_eq!(parse_linear(source), script(run("a"), run(lower), run(upper)));
    }
    let outer = parse_linear("(a^b)^c");
    let [MNode::Script { kind: ScriptKind::Sup, base, sup, .. }] = outer.as_slice() else {
        panic!("expected grouped superscript, got {outer:?}");
    };
    assert_eq!(*sup, run("c"));
    let [MNode::Delim { beg: Some('('), elems, .. }] = base.as_slice() else {
        panic!("expected a visible group, got {base:?}");
    };
    assert_eq!(elems.first(), Some(&script(run("a"), vec![], run("b"))));
}

#[test]
fn function_scripts_are_applied_to_the_upright_name() {
    let upright = |s| vec![MNode::Run(MRun::plain(s))];
    for (source, name) in [
        ("sin^2^3 x", chain('^', upright("sin"), &["2", "3"])),
        ("log_a_b x", chain('_', upright("log"), &["a", "b"])),
        ("log_2^3 x", script(upright("log"), run("2"), run("3"))),
        ("sin^2_a_b x", script(upright("sin"), chain('_', run("a"), &["b"]), run("2"))),
        ("sin_a^2^3 x", script(upright("sin"), run("a"), chain('^', run("2"), &["3"]))),
    ] {
        assert_eq!(parse_linear(source), vec![MNode::Func { name, e: run("x") }], "{source}");
    }
}

#[test]
fn deeply_nested_operands_stay_serializable_with_limited_stack_space() {
    let thread = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let nested = ["(", &"b^".repeat(30), "c)"].concat();
            let repeated = ["^", &nested].concat().repeat(40);
            for (before, after) in [("a", ""), ("sin", " x")] {
                let nodes = parse_linear(&[before, &repeated, after].concat());
                let encoded = serde_json::to_vec(&nodes).expect("the bounded tree can be saved");
                let decoded: Arg = serde_json::from_slice(&encoded).expect("the saved tree fits JSON's depth limit");
                assert_eq!(decoded, nodes);
            }
        })
        .expect("start limited-stack thread");
    thread.join().expect("limited-stack parsing completes");
}

fn assert_operator_does_not_start_function_argument(input: &str) {
    let tree = parse_linear(input);
    for e in tree.iter().filter_map(|node| match node {
        MNode::Func { e, .. } => Some(e),
        _ => None,
    }) {
        assert!(!matches!(e.first(), Some(MNode::Run(run)) if run.text.starts_with(['^','_'])), "{input}: {tree:?}");
    }
}

#[test]
fn the_operator_remaining_at_the_depth_cap_stays_outside_the_function_argument() {
    assert_operator_does_not_start_function_argument(&format!("sin{} x", "^1".repeat(40)));
}

#[test]
fn an_unconsumed_operator_cannot_begin_the_function_argument() {
    for input in ["sin ^2 x", "lim_n^2 x", "max_a^b x", "sin^2_a^3 x"] {
        assert_operator_does_not_start_function_argument(input);
    }
}
