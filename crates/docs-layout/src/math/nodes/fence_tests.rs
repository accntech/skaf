use super::*;

fn numbered(value: usize) -> Bx {
    let mut result = Bx::default();
    result.slot(&[], value, 0.);
    result
}

#[test]
fn replacement_stream_reads_each_input_once_and_preserves_unmodified_atoms() {
    for total in [0, 1, 7, 8] {
        let indices: Vec<_> = (0..total).filter(|i| i % 3 == 0).collect();
        let mut splits = FenceSplits::default();
        for &i in indices.iter().rev() {
            let parts = (0..(i / 3) % 3).rev().map(|j| numbered(200 + i + j));
            let start = splits.fragments.len();
            splits.fragments.push(numbered(300 + i));
            splits.fragments.extend(parts);
            splits.fragments.push(numbered(100 + i));
            splits.lengths.push((i, splits.fragments.len() - start));
        }
        let mut reads = 0;
        let output = splits.apply((0..total).map(|i| {
            reads += 1;
            numbered(i)
        }));
        let mut expected = Vec::new();
        for i in 0..total {
            if indices.contains(&i) {
                expected.push(100 + i);
                expected.extend((0..(i / 3) % 3).map(|j| 200 + i + j));
                expected.push(300 + i);
            } else {
                expected.push(i);
            }
        }
        assert_eq!(reads, total);
        assert_eq!(output.iter().map(|a| a.slots[0].off).collect::<Vec<_>>(), expected);
    }
}

fn expression(left: char, right: char, content: &str) -> MNode {
    MNode::Delim { beg: Some(left), end: Some(right), elems: vec![vec![MNode::Run(MRun::new(content))]], grow: false, sep: None, shp_match: false }
}

#[test]
fn rightmost_breakable_expression_receives_the_final_node() {
    crate::test_fonts();
    let (face, t) = skaf_docs_fonts::math::resolve_math("Cambria Math");
    let mut engine = Ctx {
        upem: face.upem.max(1.) as f32,
        face,
        t,
        base: 12.,
        color: Rgb::BLACK,
        text_font: "Cambria Math".into(),
        nodes: 0,
        run_scalars: Default::default(),
        path: Vec::new(),
        node_stack: Vec::new(),
    };
    let style = St::root(true);
    let input = [expression('[', ']', "u+v"), expression('(', ')', "constant"), expression('{', '}', "m+n")];
    for (remaining, open) in [(0, vec![]), (1, vec![2]), (MAX_NODES, vec![0, 2])] {
        engine.nodes = 0;
        let mut candidates = Vec::new();
        let mut boxes: Vec<_> = engine.row_with_fences(&input, style, 0, 0, Some(&mut candidates)).into_iter().map(|(bx, _)| bx).collect();
        let original = boxes.clone();
        engine.nodes = MAX_NODES - remaining;
        assert_eq!(engine.open_display_fences(&input, style, &mut boxes, candidates, 0.), !open.is_empty());
        assert!(engine.nodes <= MAX_NODES);
        if remaining == 1 {
            assert_eq!(engine.nodes, MAX_NODES);
        }
        assert_eq!(boxes.len(), 3 + 4 * open.len());
        let mut offset = 0;
        for (index, unchanged) in original.iter().enumerate() {
            if open.contains(&index) {
                let parts = &boxes[offset..offset + 5];
                for (box_index, outer_off) in [(0, index), (4, index + 1)] {
                    assert!(parts[box_index].slots.iter().any(|slot| slot.path.is_empty() && slot.off == outer_off));
                }
                for inner_off in [0, 3] {
                    assert!(parts[1..4].iter().flat_map(|bx| &bx.slots).any(|s| s.off == inner_off && s.path == [(index, 0)]));
                }
                offset += 5;
            } else {
                assert_eq!(boxes[offset].slots, unchanged.slots);
                assert_eq!(boxes[offset].w, unchanged.w);
                offset += 1;
            }
        }
        let visible: String = boxes
            .iter()
            .flat_map(|b| &b.items)
            .filter_map(|item| if let MItem::Glyphs { text, .. } = item { Some(text.as_str()) } else { None })
            .flat_map(str::chars)
            .filter(|c| "[](){}".contains(*c))
            .collect();
        assert_eq!(visible, "[](){}");
    }
}
