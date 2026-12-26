//! Keep sparse comment IDs and forward-reply references scalable during DOCX export.

use std::{hint::black_box, time::Instant};

use skaf_docs_model::{Comment, Document, Paragraph, Part, PartKind, para_block};

fn thread(size: u32, source_ids: bool) -> Document {
    let mut doc = Document::from_text("Comment cost sample");
    let ids = (0..size).map(|i| 19 + 11 * i);
    for (index, id) in ids.enumerate() {
        let part = Part::new(PartKind::Comment, vec![para_block(Paragraph::new())], Default::default());
        let comment = Comment {
            part: id,
            parent: (index + 1 < size as usize).then_some(id + 11),
            durable_id: source_ids.then(|| format!("{:08X}", index + 17)),
            ..Comment::default()
        };
        doc.parts.insert(id, part);
        doc.comments.insert(id, comment);
    }
    doc
}

fn thread_ticks() -> Option<u64> {
    let stats = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    stats.split_ascii_whitespace().next()?.parse().ok()
}

fn seconds_per_save(doc: &Document, count: u32) -> f64 {
    let clock = Instant::now();
    let cpu = thread_ticks();
    for _ in 0..count {
        black_box(skaf_docs_docx::write(doc).unwrap());
    }
    let elapsed = match cpu.zip(thread_ticks()) {
        Some((start, end)) if end > start => (end - start) as f64 * 1e-9,
        _ => clock.elapsed().as_secs_f64(),
    };
    elapsed / f64::from(count)
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn eightfold_comment_growth_stays_below_quadratic_export_cost() {
    for source_ids in [false, true] {
        let small = thread(4_000, source_ids);
        let large = thread(32_000, source_ids);
        seconds_per_save(&small, 1);
        seconds_per_save(&large, 1);
        let mut worst = 0.0;
        let acceptable = (0..3).any(|_| {
            let (mut base, mut full) = (f64::INFINITY, f64::INFINITY);
            for _ in 0..3 {
                base = base.min(seconds_per_save(&small, 8));
                full = full.min(seconds_per_save(&large, 1));
            }
            worst = full / base.max(1e-9);
            eprintln!("Imported IDs {source_ids}, export cost ratio {worst:.2}");
            worst < 24.0
        });
        assert!(acceptable, "8x items took {worst:.1}x as long, imported IDs {source_ids}");
    }
}
