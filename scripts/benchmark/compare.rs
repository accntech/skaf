//! Standalone comparison workloads on deterministic word lists.
#![forbid(unsafe_code)]

use baya_pdf_compare::{Word, compare};
use std::{
    collections::hash_map::DefaultHasher,
    env,
    hash::{Hash, Hasher},
    hint::black_box,
    time::Instant,
};

fn make_words(count: usize, repeating: bool) -> Vec<Word> {
    (0..count)
        .map(|i| Word {
            text: if repeating {
                format!("token-{}", i % 17)
            } else {
                format!("token-{i}")
            },
            page: i / 400,
            rect: [
                i as f64 % 10.0 * 10.0,
                (i % 400 / 10) as f64 * 12.0,
                i as f64 % 10.0 * 10.0 + 8.0,
                (i % 400 / 10) as f64 * 12.0 + 10.0,
            ],
        })
        .collect()
}

fn main() {
    let case = env::args().nth(1).expect("workload name");
    let (size, edits, repeat) = match case.as_str() {
        "compare_local" => (12_000, vec![6000], false),
        "compare_sparse" => (12_000, (12..12_000).step_by(97).collect(), false),
        "compare_repetitive" => (12_000, (12..12_000).step_by(97).collect(), true),
        _ => panic!("unknown workload {case}"),
    };
    let before = make_words(size, repeat);
    let mut after = before.clone();
    for &i in &edits {
        after[i].text = format!("revision-{i}");
    }
    let iterations = if case == "compare_local" { 64 } else { 8 };
    let mut result = None;
    let start = Instant::now();
    for _ in 0..iterations {
        result = Some(black_box(compare(black_box(&before), black_box(&after))));
    }
    let duration = start.elapsed().as_nanos() / iterations;
    let result = result.unwrap();
    assert_eq!(
        (result.old_words, result.new_words, result.changes.len()),
        (size, size, edits.len())
    );
    let mut output = DefaultHasher::new();
    for (change, index) in result.changes.iter().zip(edits) {
        assert_eq!(change.kind, baya_pdf_compare::Kind::Replaced);
        for (side, original) in [(&change.old, &before[index]), (&change.new, &after[index])] {
            assert_eq!(
                (&side.text, side.page, side.last_page),
                (&original.text, original.page, original.page)
            );
            assert_eq!(side.rects, [original.rect]);
            assert_eq!(side.near, None);
            side.text.hash(&mut output);
            side.page.hash(&mut output);
            side.last_page.hash(&mut output);
            for rect in &side.rects {
                rect.map(f64::to_bits).hash(&mut output);
            }
        }
    }
    println!("{duration} {:016x}", output.finish());
}
