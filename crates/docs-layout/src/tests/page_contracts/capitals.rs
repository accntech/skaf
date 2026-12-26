use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Case {
    Original,
    Small,
    Upper,
    Both,
    Symbol,
}

fn styled(text: &str, size: f32, case: Case) -> Arc<ParaLayout> {
    crate::test_fonts();
    let style = CharProps {
        size: Some(size),
        caps: matches!(case, Case::Upper | Case::Both | Case::Symbol).then_some(true),
        small_caps: matches!(case, Case::Small | Case::Both).then_some(true),
        font: (case == Case::Symbol).then(|| "Wingdings".into()),
        ..Default::default()
    };
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(Paragraph::with_text(text, style))];
    lay(&doc).pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(Arc::clone(para)),
            _ => None,
        })
        .unwrap()
}

fn natural_width(para: &ParaLayout) -> f32 {
    let line = &para.lines[0];
    para.clusters[line.c0..line.c1].iter().map(|cluster| cluster.adv).sum()
}

#[test]
fn casing_expansion_preserves_one_hit_target_and_the_original_unicode_offsets() {
    const VALUE: &str = "Süße";
    let base = styled("SÜSE", 12., Case::Original);
    let source_offsets = [0, 1, 3, 5, 6];
    for case in [Case::Small, Case::Upper, Case::Original, Case::Symbol] {
        let para = styled(VALUE, 12., case);
        let visible: Vec<_> = para.clusters.iter().enumerate().filter(|(_, part)| part.kind == para::ClKind::Text).collect();
        assert_eq!(visible.len(), 4);
        let &(sharp_idx, sharp) = visible.iter().find(|(_, part)| part.start == source_offsets[2]).unwrap();
        assert_eq!(sharp.end, source_offsets[3]);
        let expanded = matches!(case, Case::Small | Case::Upper);
        let glyph_total: usize = visible.iter().map(|(_, part)| (part.g1 - part.g0) as usize).sum();
        assert_eq!(glyph_total, if expanded { 5 } else { 4 }, "{case:?}");
        if expanded {
            let first = visible[0].1;
            let s = para.glyphs[first.g0 as usize].gid;
            assert_eq!(sharp.g1 - sharp.g0, 2);
            assert!(para.glyphs[sharp.g0 as usize..sharp.g1 as usize].iter().all(|glyph| glyph.gid == s));
            assert_eq!(para.line_offsets(0), source_offsets);
            let left = para.lines[0].cl_left(sharp_idx).unwrap();
            assert_eq!(para.off_at_x(0, left + sharp.adv * 0.25), source_offsets[2]);
            assert_eq!(para.off_at_x(0, left + sharp.adv * 0.75), source_offsets[3]);
            if case == Case::Small {
                assert_eq!(sharp.style, visible[1].1.style);
                assert_ne!(sharp.style, first.style);
            } else {
                assert!(natural_width(&para) > natural_width(&base) + 1.);
            }
        } else {
            assert_eq!(sharp.g1 - sharp.g0, 1);
        }
    }
}

fn letter_gap(text: &str, size: f32, mode: Case) -> f32 {
    let para = styled(text, size, mode);
    let line = &para.lines[0];
    let x = |source| {
        let index = (line.c0..line.c1).find(|&index| para.clusters[index].start == source).unwrap();
        line.cl_left(index).unwrap()
    };
    x(text.len() - 1) - x(1)
}

#[test]
fn all_caps_takes_priority_and_small_caps_only_reduces_regular_spaces() {
    let plain = format!("m{}m", " ".repeat(13));
    let protected = format!("m{}m", "\u{a0}".repeat(13));
    let full = letter_gap(&plain, 10., Case::Original);
    assert!((letter_gap(&plain, 10., Case::Small) / full - 0.8).abs() < 0.01);
    assert!((letter_gap(&plain, 10., Case::Both) - full).abs() < 0.01);
    assert!((letter_gap(&protected, 10., Case::Small) - letter_gap(&protected, 10., Case::Original)).abs() < 0.01);
}

#[test]
fn small_cap_glyph_sizes_round_to_a_half_point_without_shrinking_line_height() {
    for (size, target) in [(16., 13.), (14., 11.), (12., 9.5)] {
        let width = |text, size, case| natural_width(&styled(text, size, case));
        assert!((width("mmmmmmm", size, Case::Small) - width("MMMMMMM", target, Case::Original)).abs() < 0.01);
        assert!((letter_gap("m            m", size, Case::Small) - letter_gap("m            m", target, Case::Original)).abs() < 0.01);
    }
    let words = "layout uses its original metrics";
    let default = styled(words, 12., Case::Original);
    let changed = styled(words, 12., Case::Small);
    for (from, to) in [(default.lines[0].height, changed.lines[0].height), (default.lines[0].baseline, changed.lines[0].baseline)] {
        assert!((from - to).abs() < 0.01);
    }
}
