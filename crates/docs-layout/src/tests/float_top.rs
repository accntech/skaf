//! Measure space before the anchor using the following line as a baseline.
use crate::{LayoutCache, LayoutOptions, Placed, ViewMode, layout};
use skaf_docs_model::{Block, Document, InlineObject, Paragraph, StoryRef, Table, para::Anchor, para_block, props::TableFloat};
use std::sync::Arc;

#[derive(Default)]
struct Scenario {
    width: Option<f32>,
    second_page: bool,
    web: bool,
    text: &'static str,
    object: Option<InlineObject>,
}

impl Scenario {
    fn leading(width: f32) -> Self {
        Self { width: Some(width), ..Self::default() }
    }

    fn baseline(&self, spacing: f32) -> f32 {
        let mut doc = Document::from_text("Following line");
        let mut anchor = Paragraph::with_text(self.text, Default::default());
        if let Some(tag) = &self.object {
            anchor.push_object(tag.clone(), &Default::default());
        }
        anchor.props.space_before = Some(spacing);
        doc.body.insert(0, para_block(anchor));
        if let Some(width) = self.width {
            let mut frame = Table::new(1, 1, width);
            frame.rows[0].cells[0].blocks = Document::from_text("Floating").body;
            frame.props.float = Some(TableFloat { v_rel: Anchor::Paragraph, h_rel: Anchor::Margin, ..Default::default() });
            doc.body.insert(0, Arc::new(Block::Grid(frame)));
        }
        if self.second_page {
            let mut lead = Paragraph::with_text("Introduction", Default::default());
            lead.props.space_after = Some(super::lay(&Document::new()).pages[0].body.h - 20.);
            doc.body.insert(0, para_block(lead));
        }
        let mut opts = LayoutOptions::default();
        if self.web {
            opts.view = ViewMode::Web;
            opts.web_width = 500.;
        }
        let pages = layout(&doc, &mut LayoutCache::new(), &opts);
        let items = &pages.pages[usize::from(self.second_page)].items;
        let find = |index: usize| {
            items
                .iter()
                .find_map(|draw| match draw {
                    Placed::Lines { story: StoryRef::Body, path, y, .. } if path.depth() == 0 && path.last() == index => Some(*y),
                    _ => None,
                })
                .unwrap()
        };
        let end = doc.body.len() - 1;
        let y = find(end);
        assert!(find(end - 1) <= y);
        y
    }

    fn assert_absorbed(&self) {
        let expected = self.baseline(0.);
        for amount in [6., 12., 18.] {
            assert!((expected - self.baseline(amount)).abs() < 0.01);
        }
    }
    fn assert_kept(&self) {
        assert!(self.baseline(12.) - self.baseline(0.) > 11.99)
    }
}

#[test]
fn an_empty_paragraph_after_a_floating_table_at_the_page_top_takes_no_space_before() {
    let normal = Scenario::default();
    let start = Scenario::leading(200.);
    let y = start.baseline(12.);
    assert!((y - normal.baseline(0.)).abs() < 0.01);
    normal.assert_kept();
    assert!(Scenario { text: "Visible", ..start }.baseline(12.) > y + 11.99);
}

#[test]
fn a_paragraph_of_markers_only_after_the_leading_float_takes_no_space_before() {
    let control = Scenario::leading(200.).baseline(12.);
    for marker in [
        InlineObject::CommentStart { id: 7 },
        InlineObject::PermStart { group: "everyone".into(), editor: String::new(), id: 5 },
        InlineObject::BookmarkStart { name: "_GoBack".into() },
    ] {
        let case = Scenario { object: Some(marker), ..Scenario::leading(200.) };
        assert!((case.baseline(12.) - control).abs() < 0.01);
    }
}

#[test]
fn an_empty_paragraph_below_a_full_width_leading_float_takes_no_space_before() {
    Scenario::leading(468.).assert_absorbed();
}

#[test]
fn web_view_and_a_floating_table_on_a_later_page_keep_the_space_before() {
    Scenario { second_page: true, ..Scenario::leading(200.) }.assert_kept();
    Scenario { web: true, ..Scenario::leading(200.) }.assert_kept();
}
