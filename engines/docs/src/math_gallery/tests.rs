use super::*;
use crate::Session;
use serde_json::json;
use skaf_docs_model::{
    Block, Document, InlineObject,
    math::{MNode, to_linear},
    math_edit,
};
use std::collections::HashSet;

fn validate(id: &str, nodes: &[MNode], source: &str) {
    assert!(!nodes.is_empty(), "{id} produced an empty tree");
    let mut todo = vec![nodes];
    let mut slots = 0;
    while let Some(argument) = todo.pop() {
        for node in argument {
            if let MNode::Run(run) = node {
                assert!(!run.text.contains(['⬚', '▒', '┬', '┴']), "{id} exposed editing syntax");
            }
            for slot in (0..math_edit::child_count(node)).filter_map(|index| math_edit::child(node, index)) {
                slots += usize::from(slot.is_empty());
                todo.push(slot);
            }
        }
    }
    if source.contains('⬚') {
        assert!(slots > 0, "{id} has no editable slot for its placeholder");
    }
}

#[test]
fn public_equation_commands_accept_every_structure_and_worked_example() {
    let mut seen = HashSet::new();
    for (option, id, source, limits) in templates()
        .map(|item| ("id", item.id, item.recipe.linear, item.recipe.limits))
        .chain(BUILT_INS.iter().map(|&(id, _, source)| ("builtin", id, source, None)))
    {
        assert!(seen.insert((option, id)), "duplicate equation command {id}");
        let mut session = Session::new(Document::new());
        let _ = session.run("insert.equation", &json!({(option):id, "edit":false})).unwrap();
        let [Block::Text(_)] = session.doc.body.iter().map(std::convert::AsRef::as_ref).collect::<Vec<_>>().as_slice() else {
            panic!("unexpected insertion into document for {id}");
        };
        let paragraph = session.doc.body[0].as_para().unwrap();
        let [InlineObject::Equation { math, .. }] = paragraph.objects.as_slice() else {
            panic!("{id} did not create an equation");
        };
        validate(id, &math.nodes, source);
        if let Some(expected) = limits {
            assert!(
                matches!(math.nodes.first(), Some(MNode::Nary { lim_loc: Some(actual), .. }) if *actual == expected),
                "{id} ignored its limit placement"
            );
        }
    }
    assert_eq!(seen.len(), 236);
}

#[test]
fn only_matching_shipped_recipes_use_their_cached_tree() {
    let original = template("int.stacked").unwrap();
    assert!(std::ptr::eq(original, templates().find(|preset| preset.id == original.id).unwrap()));
    let result = original.nodes();
    let replacement = Template { recipe: Recipe { linear: "p+q", ..original.recipe }, ..*original };
    let side_limits = Template { recipe: Recipe { limits: Some(LimLoc::SubSup), ..original.recipe }, ..*original };
    assert_eq!(to_linear(&replacement.nodes()), "p+q");
    assert!(matches!(side_limits.nodes().first(), Some(MNode::Nary { lim_loc: Some(LimLoc::SubSup), .. })));
    let mut editable = original.nodes();
    editable.clear();
    assert_eq!(original.nodes(), result);
    assert!(template("unregistered.user.equation").is_none());
}

#[test]
fn symbol_palettes_contain_unique_printable_characters() {
    let mut groups = HashSet::new();
    for &(name, symbols) in SYMBOL_SETS {
        assert!(groups.insert(name));
        assert!(!symbols.is_empty());
        let mut seen = HashSet::new();
        for symbol in symbols.chars() {
            assert!(!symbol.is_control() && !symbol.is_whitespace() && seen.insert(symbol), "{name} contains repeated or invalid {symbol:?}");
        }
    }
    assert_eq!(groups.len(), 8);
}

#[test]
fn indexed_recipes_allocate_only_visible_bounds_and_keep_the_operand_editable() {
    for (id, symbol, place, lower, upper) in [
        ("int.surface", '∯', None, false, false),
        ("int.contourLimits", '∮', Some(LimLoc::SubSup), true, true),
        ("int.doubleStacked", '∬', Some(LimLoc::UndOvr), true, true),
        ("nary.sumSub", '∑', Some(LimLoc::SubSup), true, false),
        ("nary.prodLower", '∏', Some(LimLoc::UndOvr), true, false),
        ("nary.orLimits", '⋁', Some(LimLoc::UndOvr), true, true),
    ] {
        let nodes = template(id).unwrap().nodes();
        let [MNode::Nary { chr, lim_loc, sub_hide, sup_hide, e, sub, sup, .. }] = nodes.as_slice() else {
            panic!("{id} should insert one editable operator");
        };
        assert_eq!((*chr, *lim_loc, !*sub_hide, !*sup_hide), (symbol, place, lower, upper));
        assert!(e.is_empty() && sub.is_empty() && sup.is_empty());
    }
}

#[test]
fn every_preset_resolves_in_its_section_and_produces_editable_content() {
    for item in templates() {
        assert!(section(item.id).unwrap().items.iter().any(|candidate| std::ptr::eq(candidate, item)));
        let nodes = item.nodes();
        assert!(!to_linear(&nodes).contains(r"\form{"), "{}", item.id);
        if item.recipe.linear.contains('?') {
            validate(item.id, &nodes, "⬚");
        }
    }
    assert!(section("missing").is_none());
}
