//! Check paint extents separately for table backgrounds, paragraph fills and highlights.
use crate::{LayoutCache, LayoutOptions, Placed, layout};
use skaf_docs_geom::Rect;
use skaf_docs_model::{
    Block, Document, Paragraph, Table, para_block,
    props::{Border, Borders, CharProps, Highlight, Rgb},
};
use std::sync::Arc;

const BACK: Rgb = Rgb(163, 32, 19);
const FRONT: Rgb = Rgb(51, 102, 153);

struct Paint {
    bounds: Rect,
    layers: Vec<(Rgb, Rect)>,
}

impl Paint {
    fn measure(p: Paragraph, inset: f32) -> Self {
        let mut table = Table::new(1, 2, 200.);
        table.props.fixed = true;
        table.props.style = None;
        table.props.cell_margins = Some([0., inset, 0., inset]);
        let first = &mut table.rows[0].cells[0];
        first.blocks = vec![para_block(p)];
        first.props.shading = Some(BACK);
        let mut doc = Document::from_text("Inventory");
        doc.body.push(Arc::new(Block::Grid(table)));
        let pages = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
        let mut area = None;
        let mut layers = Vec::new();
        for draw in &pages.pages[0].items {
            if let Placed::Fill { rect, color } = draw {
                if *color == BACK { area = Some(*rect) } else { layers.push((*color, *rect)) }
            }
        }
        Self { bounds: area.unwrap(), layers }
    }

    fn sample(rtl: bool, indent: f32, bordered: bool, repeat: usize) -> Self {
        let mut para = Paragraph::with_text(&"Stock ".repeat(repeat), Default::default());
        let props = &mut para.props;
        props.shading = Some(FRONT);
        props.indent_left = Some(indent);
        if rtl {
            props.bidi = Some(true)
        }
        if bordered {
            let rule = Some(Border::single(0.5).with_spacing(1.));
            props.borders = Some(Borders { outer: [rule, rule, rule, rule], ..Default::default() });
        }
        Self::measure(para, if bordered { 5.4 } else { 1.4 })
    }

    fn check(&self, left: f32, right: f32) -> f32 {
        let mut height = 0.;
        for (_, area) in self.layers.iter().filter(|(paint, _)| *paint == FRONT) {
            assert!((area.x - left).abs() < 0.01, "{area:?}, expected left {left}");
            assert!((area.right() - right).abs() < 0.01, "{area:?}, expected right {right}");
            assert!(area.y >= self.bounds.y - 0.01 && area.bottom() <= self.bounds.bottom() + 0.01);
            height += area.h;
        }
        assert!(height > 0.);
        height
    }
    fn full_width(&self) -> f32 {
        self.check(self.bounds.x, self.bounds.right())
    }
}

#[test]
fn paragraph_shading_covers_the_cell_margins() {
    Paint::sample(false, 0., false, 1).full_width();
}
#[test]
fn wrapped_paragraph_shading_covers_the_cell_margins_on_every_line() {
    assert!(Paint::sample(false, 0., false, 23).full_width() > 20.);
}
#[test]
fn indented_paragraph_shading_starts_at_its_indent() {
    let row = Paint::sample(false, 20., false, 1);
    row.check(row.bounds.x + 21.4, row.bounds.right());
}
#[test]
fn rtl_paragraph_shading_covers_the_cell_margins() {
    Paint::sample(true, 0., false, 1).full_width();
}
#[test]
fn rtl_paragraph_shading_stops_at_its_start_indent_on_the_right() {
    let row = Paint::sample(true, 20., false, 1);
    row.check(row.bounds.x, row.bounds.right() - 21.4);
}

fn inside_rules(rtl: bool) {
    let row = Paint::sample(rtl, 0., true, 1);
    row.check(75.9, 168.1);
    assert!(row.bounds.x + 1. < 75.9 && row.bounds.right() - 1. > 168.1);
}
#[test]
fn bordered_paragraph_shading_stays_within_its_borders() {
    inside_rules(false)
}
#[test]
fn rtl_bordered_paragraph_shading_stays_within_its_borders() {
    inside_rules(true)
}
#[test]
fn unshaded_paragraph_with_a_highlight_adds_no_fill_over_the_cell_margins() {
    let format = CharProps { highlight: Some(Highlight::Yellow), ..Default::default() };
    let row = Paint::measure(Paragraph::with_text("Label", format), 1.4);
    assert!(row.layers.iter().all(|(_, area)| area.x > row.bounds.x + 1.));
}
