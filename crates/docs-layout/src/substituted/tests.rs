use super::*;
use crate::{LayoutCache, LayoutOptions, Rect, Spin, layout};
use skaf_docs_model::{CharProps, Document, Paragraph, para_block};

#[test]
fn substitution_index_keeps_inline_notices_and_reuses_full_masks() {
    let mut index = FontNoticeIndex::default();
    assert_eq!(index.insert(FontNotices { substituted_mask: 42, ..Default::default() }), 42);
    let high = 1 << 63;
    let first = index.insert(FontNotices { substituted_mask: high, ..Default::default() });
    assert_eq!(first, INDEX_TAG);
    assert_eq!(index.insert(FontNotices { substituted_mask: high, ..Default::default() }), first);
    let mut merged = FontNotices::default();
    for stamp in [42, first, first, u32::MAX] {
        merged.include(&index.sets, stamp);
    }
    assert_eq!(merged.substituted_mask, high | 42);
    assert_eq!(mask_at(&index.sets, INDEX_TAG + 7), 0);
}

#[test]
fn substitutions_keep_depth_first_drawing_order_inside_clips() -> Result<(), &'static str> {
    let mut doc = Document::new();
    let names = ["Skaf Missing Nested Face", "Skaf Missing Body Face", "Skaf Missing Header Face"];
    doc.body =
        names.iter().map(|&name| para_block(Paragraph::with_text("Text", CharProps { font: Some(name.into()), ..Default::default() }))).collect();
    let mut laid = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
    let pieces: Vec<_> = laid.pages[0].items.drain(..).filter(|item| matches!(item, Placed::Lines { .. })).collect();
    let [nested, body, header]: [Placed; 3] = pieces.try_into().expect("three distinct paragraph pieces");
    let clip = |items| Placed::Clip { rect: Rect::new(0.0, 0.0, 100.0, 100.0), spin: Spin::default(), items };
    let mut deep = nested;
    for _ in 0..8192 {
        deep = clip(vec![deep]);
    }
    laid.pages[0].items = vec![clip(vec![deep, body.clone()]), body];
    laid.pages[0].header = vec![header];
    let noticed: Vec<_> = laid.substituted_fonts().into_iter().map(|(font, _)| font).collect();
    // Unwrap the synthetic chain iteratively as well, so recursive enum
    // destruction cannot hide a regression in the traversal.
    let Placed::Clip { mut items, .. } = laid.pages[0].items.remove(0) else { return Err("test scene lost the outer clip") };
    let mut inside = items.remove(0);
    while let Placed::Clip { mut items, .. } = inside {
        inside = items.pop().expect("one child");
    }
    assert_eq!(noticed, names);
    Ok(())
}
