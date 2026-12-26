//! Address the ordered arguments of an equation and visit its styled text.
use skaf_docs_model::math::{Arg, MAX_DEPTH, MNode, MRun};

pub fn child_count(node: &MNode) -> usize {
    use MNode::*;
    match node {
        Run(_) => 0,
        Script { .. } | Nary { .. } => 3,
        Frac { .. } | Rad { .. } | Func { .. } | Lim { .. } => 2,
        EqArr { rows } | Delim { elems: rows, .. } => rows.len(),
        Matrix { rows, .. } => rows.iter().fold(0usize, |total, row| total.saturating_add(row.len())),
        Acc { .. } | Bar { .. } | BorderBox { .. } | Boxed { .. } | GroupChr { .. } | Phant { .. } => 1,
    }
}

// Matching either kind of reference binds the fields with the same mutability.
// Keep the argument order in one place so reading and editing use the same indices.
macro_rules! argument_at {
    ($node:ident, $index:ident, $get:ident, $iter:ident) => {{
        use MNode::*;
        match $node {
            Run(_) => None,
            Script { base, sub, sup, .. } => [base, sub, sup].into_iter().nth($index),
            Nary { sub, sup, e, .. } => [sub, sup, e].into_iter().nth($index),
            Frac { num, den, .. } => [num, den].into_iter().nth($index),
            Lim { e, lim, .. } => [e, lim].into_iter().nth($index),
            Func { name, e } => [name, e].into_iter().nth($index),
            Rad { deg, e, .. } => [deg, e].into_iter().nth($index),
            Delim { elems, .. } | EqArr { rows: elems } => elems.$get($index),
            Matrix { rows, .. } => {
                let mut offset = $index;
                rows.$iter().find_map(|row| {
                    if offset < row.len() {
                        row.$get(offset)
                    } else {
                        offset -= row.len();
                        None
                    }
                })
            }
            Acc { e, .. } | Bar { e, .. } | BorderBox { e, .. } | Boxed { e } | GroupChr { e, .. } | Phant { e, .. } => ($index == 0).then_some(e),
        }
    }};
}
pub fn child(node: &MNode, index: usize) -> Option<&Arg> {
    argument_at!(node, index, get, iter)
}
pub fn child_mut(node: &mut MNode, index: usize) -> Option<&mut Arg> {
    argument_at!(node, index, get_mut, iter_mut)
}

pub fn each_run_mut(root: &mut Arg, edit: &mut dyn FnMut(&mut MRun)) {
    fn visit(nodes: &mut [MNode], remaining: usize, edit: &mut dyn FnMut(&mut MRun)) {
        for node in nodes {
            match node {
                MNode::Run(text) => edit(text),
                _ if remaining == 0 => {}
                MNode::Matrix { rows, .. } => {
                    for cell in rows.iter_mut().flatten() {
                        visit(cell, remaining - 1, edit);
                    }
                }
                other => {
                    for index in 0..child_count(other) {
                        if let Some(arg) = child_mut(other, index) {
                            visit(arg, remaining - 1, edit);
                        }
                    }
                }
            }
        }
    }
    visit(root, MAX_DEPTH, edit);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ragged_matrix_indices_and_run_order_agree() {
        let cell = |s| vec![MNode::Run(MRun::new(s))];
        let mut root = vec![MNode::Matrix { rows: vec![vec![], vec![cell("a"), cell("b")], vec![], vec![cell("c")]], col_jc: Vec::new() }];
        assert_eq!(child_count(&root[0]), 3);
        assert!(child(&root[0], usize::MAX).is_none());
        *child_mut(&mut root[0], 1).unwrap() = cell("x");
        let mut text = String::new();
        each_run_mut(&mut root, &mut |r| text.push_str(&r.text));
        assert_eq!(text, "axc");
    }
}
