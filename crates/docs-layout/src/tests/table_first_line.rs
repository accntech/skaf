//! Page-break behavior when a table cell's content spans more than one page.

use super::{Block, DocLayout, Document, LayoutCache, LayoutOptions, Paragraph, Path, Placed, StoryRef, layout};
use skaf_docs_model::{
    Table,
    para::{Anchor, Float, InlineObject, LINE_BREAK, Wrap},
    para_block,
    props::LineSpacing,
};

#[derive(Clone, Copy)]
struct TextSpec {
    lines: usize,
    points: f32,
}

impl TextSpec {
    const fn new(lines: usize, points: f32) -> Self {
        Self { lines, points }
    }

    fn paragraph(self, tag: char, widow: bool) -> Paragraph {
        let mut text = String::new();
        for number in 1..=self.lines {
            if number > 1 {
                text.push(LINE_BREAK);
            }
            text.push(tag);
            text.push_str(&number.to_string());
        }
        let mut paragraph = Paragraph::with_text(&text, Default::default());
        paragraph.props.line_spacing = Some(LineSpacing::fixed(self.points));
        paragraph.props.widow_control = Some(widow);
        paragraph.props.space_before = Some(0.);
        paragraph.props.space_after = Some(0.);
        paragraph
    }
}

struct PageTrial {
    target: TextSpec,
    warm_up: Option<TextSpec>,
    cell_lead: TextSpec,
    page_lead: usize,
    repeated_header: bool,
    keep_row: bool,
    nested: bool,
    widow: bool,
    picture: bool,
}

impl PageTrial {
    fn document(&self) -> (DocLayout, Path) {
        crate::test_fonts();
        let mut doc = Document::new();
        doc.body.clear();
        for _ in 0..self.page_lead {
            doc.body.push(para_block(TextSpec::new(1, 16.).paragraph('L', self.widow)));
        }
        let body_row = usize::from(self.repeated_header);
        let mut table = Table::new(body_row + 1, 2, 400.);
        table.props.cell_margins = Some([0., 5.4, 0., 5.4]);
        if self.repeated_header {
            let row = &mut table.rows[0];
            row.props.header = true;
            let header = para_block(TextSpec::new(1, 14.).paragraph('H', self.widow));
            for cell in &mut row.cells {
                cell.blocks = vec![header.clone()];
            }
        }
        let row = &mut table.rows[body_row];
        row.props.cant_split = self.keep_row;
        let blocks = &mut row.cells[1].blocks;
        blocks.clear();
        if self.cell_lead.lines > 0 {
            blocks.push(para_block(self.cell_lead.paragraph('C', self.widow)));
        }
        let mut target = self.target.paragraph('T', self.widow);
        if self.picture {
            let anchor = Float { wrap: Wrap::Through, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 250., y: -6., ..Default::default() };
            target
                .insert_object(
                    0,
                    InlineObject::Image {
                        media: "marker".into(),
                        w: 20.,
                        h: 20.,
                        alt: "Marker".into(),
                        float: anchor,
                        crop: [0.; 4],
                        fx: Default::default(),
                        ole: None,
                    },
                    &Default::default(),
                )
                .unwrap();
        }
        let mut trace = vec![doc.body.len() as u32, body_row as u32, 1, blocks.len() as u32];
        if self.nested {
            let mut inner = Table::new(1, 1, 200.);
            let entries = &mut inner.rows[0].cells[0].blocks;
            entries.clear();
            if let Some(spec) = self.warm_up {
                entries.push(para_block(spec.paragraph('W', self.widow)));
            }
            trace.extend([0, 0, entries.len() as u32]);
            entries.push(para_block(target));
            blocks.push(Block::Grid(inner).into());
            blocks.push(para_block(TextSpec::new(1, 1.).paragraph('E', self.widow)));
        } else {
            if let Some(spec) = self.warm_up {
                blocks.push(para_block(spec.paragraph('W', self.widow)));
            }
            trace[3] = blocks.len() as u32;
            blocks.push(para_block(target));
        }
        doc.body.push(Block::Grid(table).into());
        doc.body.push(para_block(Paragraph::with_text("After", Default::default())));
        (layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default()), Path(trace))
    }

    fn assert_breaks(&self, expected: &[usize]) {
        let (placed, target) = self.document();
        let actual: Vec<_> = placed
            .pages
            .iter()
            .map(|page| {
                page.items.iter().fold(0, |total, item| match item {
                    Placed::Lines { story: StoryRef::Body, path, l0, l1, .. } if path == &target => total + l1 - l0,
                    _ => total,
                })
            })
            .collect();
        assert_eq!(
            actual, expected,
            "line height {} pt, {} lines, repeated header {}, nested {}, keep row {}",
            self.target.points, self.target.lines, self.repeated_header, self.nested, self.keep_row
        );
    }
}

fn trial(lines: usize, points: f32) -> PageTrial {
    PageTrial {
        target: TextSpec::new(lines, points),
        warm_up: None,
        cell_lead: TextSpec::new(45, 14.),
        page_lead: 0,
        repeated_header: false,
        keep_row: false,
        nested: false,
        widow: true,
        picture: false,
    }
}

#[test]
fn a_cell_fragment_at_the_top_of_a_page_uses_the_available_lines() {
    trial(3, 400.).assert_breaks(&[0, 1, 1, 1]);
    trial(2, 400.).assert_breaks(&[0, 1, 1]);
    trial(3, 300.).assert_breaks(&[0, 2, 1]);
    trial(4, 200.).assert_breaks(&[0, 2, 2]);
    PageTrial { widow: false, ..trial(3, 400.) }.assert_breaks(&[0, 1, 1, 1]);
}

#[test]
fn an_earlier_cell_paragraph_preserves_widow_and_orphan_control() {
    PageTrial { warm_up: Some(TextSpec::new(1, 300.)), ..trial(3, 200.) }.assert_breaks(&[0, 0, 3]);
    PageTrial { warm_up: Some(TextSpec::new(1, 100.)), ..trial(3, 300.) }.assert_breaks(&[0, 0, 2, 1]);
    PageTrial { warm_up: Some(TextSpec::new(1, 40.)), ..trial(4, 200.) }.assert_breaks(&[0, 2, 2]);
}

#[test]
fn nesting_and_repeating_headers_keep_the_same_line_break_rules() {
    PageTrial { nested: true, ..trial(3, 300.) }.assert_breaks(&[0, 2, 1]);
    PageTrial { nested: true, ..trial(2, 400.) }.assert_breaks(&[0, 1, 1]);
    PageTrial { nested: true, warm_up: Some(TextSpec::new(1, 100.)), ..trial(3, 300.) }.assert_breaks(&[0, 0, 2, 1]);
    let header = |lines, points| PageTrial { repeated_header: true, cell_lead: TextSpec::new(44, 14.), ..trial(lines, points) };
    header(3, 300.).assert_breaks(&[0, 2, 1]);
    PageTrial { warm_up: Some(TextSpec::new(1, 100.)), ..header(3, 300.) }.assert_breaks(&[0, 0, 2, 1]);
    header(4, 200.).assert_breaks(&[0, 2, 2]);
}

#[test]
fn rows_that_must_stay_together_split_when_taller_than_an_empty_page() {
    PageTrial { keep_row: true, ..trial(3, 400.) }.assert_breaks(&[0, 1, 1, 1]);
    PageTrial { keep_row: true, page_lead: 20, ..trial(3, 400.) }.assert_breaks(&[0, 0, 1, 1, 1]);
    PageTrial { keep_row: true, page_lead: 38, cell_lead: TextSpec::new(5, 16.), ..trial(3, 16.) }.assert_breaks(&[0, 3]);
    PageTrial { keep_row: true, ..trial(1, 10.) }.assert_breaks(&[1, 0]);
}

#[test]
fn an_anchored_picture_above_the_row_does_not_count_as_preceding_text() {
    PageTrial { picture: true, cell_lead: TextSpec::new(0, 0.), ..trial(3, 400.) }.assert_breaks(&[1, 1, 1]);
}
