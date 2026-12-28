use super::*;

fn mapping(source: &str, target: &str) -> Vec<usize> {
    let opts = CompareOptions::parse(&json!({"caseChanges":false,"whiteSpace":false}));
    assert_eq!(opts.key(source), opts.key(target));
    let index = map_byte_offsets(source, target, &opts);
    assert_eq!(index.len(), source.len() + 1);
    assert_eq!(index.last(), Some(&target.len()));
    let mut prev = 0;
    for (at, _) in source.char_indices() {
        let n = index[at];
        assert!(target.is_char_boundary(n) && n >= prev);
        prev = n;
    }
    index
}

#[test]
fn collapse_spaces_without_shifting_the_next_run() {
    for (a, b, want) in [
        ("   x", "  X", &[0, 1, 2, 2, 3][..]),
        ("x", "    x", &[4, 5]),
        ("R\t ", "r\t ", &[0, 1, 2, 3]),
        ("x\t\t\ty", "X  Y", &[0, 1, 2, 3, 3, 4]),
        ("A\u{2003}\u{2003}", "a\u{2003}", &[0, 1, 1, 1, 4, 4, 4, 4]),
        ("a\u{2003}\u{2003}\u{2003}z", "a\u{2003}Z", &[0, 1, 1, 1, 4, 4, 4, 4, 4, 4, 4, 5]),
    ] {
        assert_eq!(mapping(a, b), want);
    }
}

#[test]
fn expanding_lowercase_precedes_ignored_spaces() {
    let index = mapping("İ  K", "i\u{307}  k");
    assert_eq!([index[0], index[2], index[3], index[4]], [0, 3, 4, 5]);
    let back = mapping("i\u{307}  k", "İ  K");
    assert_eq!([back[0], back[1], back[3], back[4], back[5]], [0, 0, 2, 3, 4]);
}

#[test]
fn every_boundary_in_a_large_gap_is_stable() {
    let gap = "\t".repeat(32_768);
    let positions = mapping(&format!("e{gap}f"), &format!("E{gap}F"));
    assert!(positions.into_iter().enumerate().all(|(from, to)| from == to));
}
