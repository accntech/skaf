//! Page transitions must not pull a closing paragraph away from its section.

use std::sync::Arc;

use super::{DocLayout, Document, Placed, StoryRef, lay};
use skaf_docs_model::{Paragraph, SectionProps, para_block, props::LineSpacing, section::SectionStart};

fn page_breaks() -> impl Iterator<Item = SectionStart> {
    ["nextPage", "evenPage", "oddPage"].into_iter().map(|tag| SectionStart::from_native_name(tag).unwrap())
}

fn page(start: SectionStart) -> SectionProps {
    SectionProps {
        page_h: 300.,
        page_w: 400.,
        margin_left: 50.,
        margin_right: 50.,
        margin_top: 50.,
        margin_bottom: 50.,
        start,
        ..SectionProps::default()
    }
}

fn paragraph(text: &str, line: f32, keep: bool) -> Paragraph {
    let mut piece = Paragraph::with_text(text, Default::default());
    piece.props.line_spacing = Some(LineSpacing::fixed(line));
    piece.props.keep_next = keep.then_some(true);
    piece.props.space_before = Some(0.);
    piece.props.space_after = Some(0.);
    piece
}

struct Scenario {
    before: usize,
    transition: Option<SectionStart>,
    closing_text: bool,
    closing_keep: bool,
}

impl Scenario {
    fn body(&self) -> Document {
        let mut closing = paragraph(if self.closing_text { "End of the article" } else { "" }, 15., self.closing_keep);
        if self.transition.is_some() {
            closing.section = Some(Box::new(page(SectionStart::NextPage)));
        }
        let mut document = Document::new();
        document.last_section = page(self.transition.unwrap_or(SectionStart::NextPage));
        document.body = (0..self.before)
            .map(|i| paragraph(&format!("Notes {i}"), 20., false))
            .chain([closing, paragraph("Opening line", 20., false)])
            .map(para_block)
            .collect();
        document
    }
}

fn page_number(layout: &DocLayout, index: usize) -> Option<usize> {
    for (number, page) in layout.pages.iter().enumerate() {
        if page.items.iter().any(|item| matches!(item, Placed::Lines { story: StoryRef::Body, path, .. } if path.0.as_slice() == [index as u32])) {
            return Some(number);
        }
    }
    None
}

#[test]
fn closing_characters_or_an_empty_mark_stay_before_page_breaks() {
    for transition in page_breaks() {
        for closing_text in [false, true] {
            for before in 0..25 {
                let mut scenario = Scenario { before, transition: Some(transition), closing_text, closing_keep: false };
                let without = lay(&scenario.body());
                scenario.closing_keep = true;
                let with = lay(&scenario.body());
                assert_eq!(with.pages.len(), without.pages.len(), "{transition:?}, {before}, {closing_text}");
                assert_eq!(page_number(&with, before), page_number(&without, before));
            }
        }
    }
    let two = lay(&Scenario { before: 9, transition: Some(SectionStart::NextPage), closing_text: false, closing_keep: true }.body());
    assert_eq!(two.pages.len(), 2);
    assert_eq!((page_number(&two, 9), page_number(&two, 10)), (Some(0), Some(1)));
}

#[test]
fn same_page_transitions_keep_normal_paragraphs_together() {
    for transition in [None, Some(SectionStart::Continuous)] {
        let mut scenario = Scenario { before: 9, transition, closing_text: true, closing_keep: false };
        assert_eq!(page_number(&lay(&scenario.body()), 9), Some(0));
        scenario.closing_keep = true;
        assert_eq!(page_number(&lay(&scenario.body()), 9), Some(1), "{transition:?}");
    }
}

#[test]
fn a_heading_moves_with_a_kept_closing_paragraph_only_when_needed() {
    for transition in page_breaks() {
        for (closing_text, keep_lines, expected) in [(false, false, 0), (true, false, 1), (false, true, 1)] {
            let mut document = Scenario { before: 9, transition: Some(transition), closing_text, closing_keep: true }.body();
            let close = Arc::make_mut(&mut document.body[9]);
            let skaf_docs_model::Block::Text(close) = close else { panic!("closing paragraph expected") };
            close.props.keep_lines = keep_lines.then_some(true);
            document.body.insert(9, para_block(paragraph("Heading", 20., true)));
            let layout = lay(&document);
            assert_eq!([page_number(&layout, 9), page_number(&layout, 10)], [Some(expected); 2], "{transition:?}, {closing_text}, {keep_lines}");
            if transition == SectionStart::NextPage && expected == 0 {
                assert_eq!(layout.pages.len(), 2);
            }
        }
    }
}

#[test]
fn varying_heading_height_cannot_separate_it_from_a_double_spaced_closer() {
    let mut document = Scenario { before: 9, transition: Some(SectionStart::NextPage), closing_text: false, closing_keep: true }.body();
    let skaf_docs_model::Block::Text(closer) = Arc::make_mut(&mut document.body[9]) else { panic!("closing paragraph expected") };
    closer.props.line_spacing = Some(LineSpacing::Multiple(2.));
    document.body.insert(9, para_block(paragraph("Heading", 1., true)));
    for increment in 1..=200 {
        let height = increment as f32 * 0.1;
        document.body[9] = para_block(paragraph("Heading", height, true));
        let pages = lay(&document);
        assert_eq!(page_number(&pages, 9), page_number(&pages, 10), "heading height {height}");
    }
}
