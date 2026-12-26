//! Run with cargo run -p skaf-docs-docx --example measure_bridge.
use std::{hint::black_box, sync::Arc, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let text = (0..2000).map(|i| format!("Paragraph {i} — repeated words for timing the document model conversion.")).collect::<Vec<_>>().join("\n");
    let mut source = skaf_docs_model::Document::from_text(&text);
    let image = Arc::new(vec![7; 8 << 20]);
    source.media.insert("test.png".into(), image.clone());
    let start = Instant::now();
    let mut times = Vec::new();
    for _ in 0..12 {
        let step = Instant::now();
        let shared = skaf_docs_docx::to_shared_model(black_box(&source))?;
        let back = skaf_docs_docx::from_shared_model(shared)?;
        times.push(step.elapsed());
        assert_eq!(back.body.len(), 2000);
        assert!(back.media.get("test.png").is_some_and(|data| Arc::ptr_eq(data, &image)));
        drop(back);
        assert_eq!(Arc::strong_count(&image), 2);
    }
    times.sort_unstable();
    println!("2000 paragraphs per round trip, median {:?}, total {:?}", times[times.len() / 2], start.elapsed());
    Ok(())
}
