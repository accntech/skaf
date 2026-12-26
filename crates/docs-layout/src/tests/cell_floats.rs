//! Floats anchored to table cells should use the outer cell bounds.

use super::*;
use skaf_docs_model::para::{Anchor, Float, Wrap};
use skaf_docs_model::props::VAlign;
use skaf_docs_model::{Paragraph, PartKind, para_block};

fn picture(name: &str, size: (f32, f32), offset: (f32, f32), wrap: Wrap, clearance: f32) -> InlineObject {
    let position = Float { x: offset.0, y: offset.1, wrap, dist: clearance, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
    InlineObject::Image {
        media: name.to_owned(),
        alt: name.to_owned(),
        w: size.0,
        h: size.1,
        float: position,
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
    }
}

fn cell(items: &[Placed], index: usize) -> Rect {
    items
        .iter()
        .find_map(|item| match item {
            Placed::Cell { cell, rect, .. } if *cell == index => Some(*rect),
            _ => None,
        })
        .expect("cell bounds")
}

fn letterhead_base() -> Document {
    let mut doc = Document::from_text("A memo with a boxed title.");
    doc.last_section.page_w = 612.0;
    doc.last_section.page_h = 792.0;
    doc.last_section.margin_left = 71.0;
    doc.last_section.margin_right = 32.0;
    doc.last_section.margin_top = 32.0;
    doc
}

fn append_object(paragraph: &mut Paragraph, object: InlineObject) {
    paragraph.insert_object(paragraph.len(), object, &Default::default()).expect("fixture object");
}

#[test]
fn floats_keep_their_offsets_when_their_rectangles_fit_inside_a_body_cell() {
    let mut doc = letterhead_base();
    let box_story = doc.add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text("Memo", Default::default()))]);

    let mut paragraph = Paragraph::new();
    let mut title = rect_shape(324.0, 50.0, Float { x: 61.0, y: 5.0, dist: 8.0, wrap: Wrap::InFrontOfText, ..Default::default() });
    let InlineObject::Shape { story, .. } = &mut title else { panic!("title shape") };
    *story = Some(box_story);
    append_object(&mut paragraph, title);
    append_object(&mut paragraph, picture("seal", (60.0, 51.0), (-4.0, 2.0), Wrap::Through, 7.0));
    append_object(&mut paragraph, picture("date", (46.0, 59.0), (394.0, 1.5), Wrap::Through, 10.0));

    let edge = Some(Border { style: BorderStyle::Single, metrics: From::from((0.5, 0.)), ..Default::default() });
    let mut grid = Table::new(1, 1, 454.0);
    grid.props.style = None;
    grid.props.width = Some(454.0);
    grid.props.indent = Some(21.0);
    grid.props.borders = Some(Borders { outer: [edge, edge, edge, edge], ..Default::default() });
    grid.rows[0].props.height = Some(66.0);
    grid.rows[0].cells[0].blocks = vec![para_block(paragraph)];
    doc.insert_block(StoryRef::Body, &Path::top(0), Block::Grid(grid)).expect("body table");

    let layout = lay(&doc);
    let placed = &layout.pages[0].items;
    let bounds = cell(placed, 0);
    let floats = placed.iter().filter_map(|item| match item {
        Placed::Object { rect, origin, .. } => Some((*rect, *origin)),
        _ => None,
    });
    let mut count = 0;
    for (rect, origin) in floats {
        assert!(rect.x >= bounds.x - 0.01 && rect.right() <= bounds.right() + 0.01);
        let (left, down) = if rect.w > 300.0 {
            (61.0, 5.0)
        } else if rect.w > 50.0 {
            (-4.0, 2.0)
        } else {
            (394.0, 1.5)
        };
        assert!((rect.x - origin.x - left).abs() < 0.5, "{rect:?} {origin:?}");
        assert!((rect.y - origin.y - down).abs() < 0.01);
        count += 1;
    }
    assert_eq!(count, 3);
}

#[test]
fn wide_centered_header_tables_clamp_floats_at_the_cell_boundary() {
    for clearance in [0.0, 7.5, 23.0] {
        let mut doc = letterhead_base();
        doc.last_section.margin_left = 72.0;
        doc.last_section.margin_right = 72.0;
        doc.last_section.header = 6.0;
        let mut grid = Table::new(1, 1, 496.08);
        grid.props.style = None;
        grid.props.width_pct = Some(106.0);
        grid.props.align = Some(Align::Center);
        grid.rows[0].props.height = Some(70.0);
        grid.rows[0].cells[0].props.valign = Some(VAlign::Center);
        let mut paragraph = Paragraph::with_text("Memo references", Default::default());
        append_object(&mut paragraph, picture("badge", (74.0, 44.0), (-100.0, 3.0), Wrap::BehindText, clearance));
        grid.rows[0].cells[0].blocks = vec![para_block(paragraph)];
        let id = doc.add_part(PartKind::Header, vec![Arc::new(Block::Grid(grid))]);
        doc.last_section.headers.default = Some(id);

        let layout = lay(&doc);
        let placed = &layout.pages[0].header;
        let bounds = cell(placed, 0);
        assert!((bounds.x - (612.0 - 496.08) / 2.0).abs() < 0.5);
        let mut pictures = placed.iter().filter_map(|item| match item {
            Placed::Object { origin, rect, .. } => Some((origin, rect)),
            _ => None,
        });
        let (origin, rect) = pictures.next().expect("header picture");
        assert!(pictures.next().is_none());
        assert!((rect.x - bounds.x).abs() < 0.5, "clearance {clearance}");
        assert!((rect.y - origin.y - 3.0).abs() < 0.01);
    }
}

#[test]
fn right_and_left_clamps_follow_the_selected_cell_in_either_order() {
    for mirrored in [false, true] {
        for choose_left in [false, true] {
            let mut doc = Document::from_text("Table sample");
            let mut grid = Table::new(1, 2, 460.0);
            grid.props.bidi_visual = mirrored;
            grid.props.cell_margins = Some([0.0, 15.0, 0.0, 4.0]);
            let mut object = Paragraph::new();
            let x = if choose_left { -110.0 } else { 315.0 };
            append_object(&mut object, picture("chip", (36.0, 18.0), (x, 1.5), Wrap::BehindText, 13.0));
            grid.rows[0].cells[1].blocks = vec![para_block(object)];
            doc.insert_block(StoryRef::Body, &Path::top(0), Block::Grid(grid)).expect("body table");
            let layout = lay(&doc);
            let placed = &layout.pages[0].items;
            let target = cell(placed, 1);
            let image = placed
                .iter()
                .find_map(|item| match item {
                    Placed::Image { rect, .. } => Some(*rect),
                    _ => None,
                })
                .expect("placed picture");
            let diff = if choose_left { image.x - target.x } else { image.right() - target.right() };
            assert!(diff.abs() < 0.5, "mirrored={mirrored}, clamped to {image:?} inside {target:?}");
        }
    }
}
