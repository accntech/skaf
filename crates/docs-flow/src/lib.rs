//! Shared editing records for ODF, RTF, and text-oriented formats.
#![forbid(unsafe_code)]

mod color;
mod export;
mod import;
mod media;
pub mod odf_object;
mod paragraphs;
mod records;

pub use color::parse_color;
pub use export::*;
pub use import::*;
pub use media::*;
pub use paragraphs::*;
pub use records::*;

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_reader_model::{Document, StoryRef};
    use std::sync::Arc;

    #[test]
    fn exporting_can_borrow_document_properties() {
        let mut source = Document::from_text("page");
        source.core.title = "current title".into();
        let projected = borrowed_flow(&source, FlowOpts::default());
        assert!(std::ptr::eq(projected.meta.title, source.core.title.as_str()));
        assert_eq!(projected.blocks, from_doc(&source).blocks);
    }

    #[test]
    fn table_walk_preserves_reading_order_across_empty_cells() {
        let paragraph = |name: &str, run: Inline| {
            let mut p = Para::default();
            p.push_text(name, &Fmt::default());
            p.inlines.push(run);
            FBlock::paragraph(p)
        };
        let pair = vec![
            paragraph("one", Inline::Anchor("span".into())),
            FBlock::table(FTable {
                rows: vec![vec![Cell::default(), Cell { blocks: vec![paragraph("two", Inline::AnchorEnd("span".into()))], ..Cell::default() }]],
                ..FTable::default()
            }),
            paragraph("three", Inline::AnchorEnd("never-open".into())),
        ];
        assert_eq!(ranged_anchors(&pair), std::collections::HashSet::from(["span".to_string()]));
        let flat = flatten_tables(&pair);
        let text: Vec<_> = flat.iter().filter_map(|block| if let FBlock::Paragraph(p) = block { Some(p.text()) } else { None }).collect();
        assert_eq!(text, ["one", "two", "three"]);
    }

    #[test]
    fn roundtrip_preserves_unicode_and_breaks() {
        let input = Document::from_text("L’été\n東京\nمرحبا");
        let flow = from_doc(&input);
        let output = to_doc(&flow);
        assert_eq!(input.plain_text(StoryRef::Body), output.plain_text(StoryRef::Body));
    }

    #[test]
    fn max_depth_and_rollover_are_bounded() {
        let mut labels = ListCounter::default();
        let item = ListInfo { ordered: true, start: u32::MAX, level: u8::MAX, ..Default::default() };
        assert_eq!(labels.next(item), u32::MAX);
        assert_eq!(labels.next(item), u32::MAX);
        assert_eq!(labels.next(ListInfo::default()), 1);
        assert_eq!(labels.next(ListInfo { start: 3, ..item }), 3);
    }

    #[test]
    fn scale_reuses_encoded_image_and_releases_it_with_the_last_reference() {
        let data = Arc::new(vec![0; 128]);
        let weak = Arc::downgrade(&data);
        let img = sized_img(data, "png", Some((1., 2.)), Some(999.), None, "diagram");
        assert_eq!(weak.strong_count(), 1);
        assert_eq!(img.w, 468.);
        assert!((img.h - 936.).abs() < 0.01);
        drop(img);
        assert!(weak.upgrade().is_none());
    }
}
