//! Time the engine save path on a document with several copies of the bundled sample.
//!
//! cargo run --release -p skaf-docs-engine --example export_bench -- [ext] [copies] [runs] [out]

use std::{env, fs, mem, sync::Arc, time::Instant};

use skaf_docs_engine::doc::props::CharProps;
use skaf_docs_engine::doc::{Block, Document};
use skaf_docs_engine::{io, sample};

fn document(copies: usize) -> Document {
    let mut doc = sample::sample_document();
    // A stable timestamp allows comparison of the last output across benchmark runs.
    doc.core.created = "2026-01-01T00:00:00Z".into();
    let source = mem::take(&mut doc.body);
    let formatting = CharProps::default();
    for chapter in 0..copies {
        let suffix = format!(" {chapter}");
        doc.body.extend(source.iter().map(|original| match original.as_ref() {
            Block::Text(para) => {
                let mut paragraph = para.clone();
                let _ = paragraph.insert_text(paragraph.len(), &suffix, &formatting);
                Arc::new(Block::Text(paragraph))
            }
            other => Arc::new(other.clone()),
        }));
    }
    doc
}

fn main() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let extension = args.next().unwrap_or_else(|| "pdf".into());
    let copies = args.next().and_then(|value| value.parse().ok()).unwrap_or(40);
    let repeats = args.next().and_then(|value| value.parse::<usize>().ok()).unwrap_or(7).max(1);
    let destination = args.next();

    let file = format!("bench.{extension}");
    let doc = document(copies);
    let mut times = Vec::with_capacity(repeats);
    let mut last = Vec::new();
    for _ in 0..repeats {
        let started = Instant::now();
        last = io::save_bytes(&file, &doc)?;
        times.push(started.elapsed().as_secs_f64() * 1000.0);
    }

    let rounded = times.iter().map(|ms| ms.round()).collect::<Vec<_>>();
    times.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    let min = times[0];
    println!("{extension}: {copies} copies, {} bytes, runs {rounded:?} ms, median {median:.1} ms, min {min:.1} ms", last.len());
    if let Some(destination) = destination {
        fs::write(destination, last).map_err(|error| error.to_string())?;
    }
    Ok(())
}
