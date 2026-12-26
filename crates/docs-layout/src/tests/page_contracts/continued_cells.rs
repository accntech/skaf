use super::*;
use display::Draw;
use skaf_docs_model::para::{Anchor, CanvasStyle, Float, FloatAlign, GroupChild, OBJ, Wrap};
use skaf_docs_model::props::{CellPicture, HeightRule, LineSpacing, PictureRepeat, VMerge};

fn lines(value: &str) -> Arc<Block> {
    let mut p = Paragraph::with_text(value, Default::default());
    p.props.space_before = Some(0.0);
    p.props.space_after = Some(0.0);
    p.props.line_spacing = Some(LineSpacing::fixed(14.0));
    skaf_docs_model::para_block(p)
}

fn small_sheet() -> Document {
    let mut doc = Document::new();
    doc.last_section.page_h = 320.0;
    doc.last_section.margin_top = 40.0;
    doc.last_section.margin_bottom = 40.0;
    doc
}

fn background(media: &str, repeat: PictureRepeat) -> Option<Box<CellPicture>> {
    Some(Box::new(CellPicture { media: media.into(), size: [27.0, 8.0], repeat, align: [0.0, 0.0] }))
}

fn backgrounds<'a>(draws: &'a [Draw], media: &'a str) -> impl Iterator<Item = (Rect, Vec<Rect>)> + 'a {
    draws.iter().filter_map(move |draw| {
        let Draw::Clip { rect, items } = draw else { return None };
        let images = items
            .iter()
            .filter_map(|child| match child {
                Draw::Image { rect, media: key, .. } if key == media => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        (!images.is_empty()).then_some((*rect, images))
    })
}

fn same_height(a: Rect, b: Rect) {
    assert!((a.y - b.y).abs() < 0.01 && (a.h - b.h).abs() < 0.01, "{a:?} {b:?}");
}

#[test]
fn split_merge_background_stops_before_the_following_row_in_tile_and_stretch_modes() {
    for (split, repeat) in [(false, PictureRepeat::Tile), (true, PictureRepeat::Tile), (true, PictureRepeat::Stretch)] {
        let mut doc = small_sheet();
        let media = doc.add_media(vec![0; 8], "png");
        let shade = Rgb(210, 182, 65);
        let mut table = Table::new(3, 2, 206.0);
        let anchor = &mut table.rows[0].cells[0];
        anchor.props.vmerge = VMerge::Restart;
        anchor.props.shading = Some(shade);
        anchor.props.picture = background(&media, repeat);
        anchor.blocks = vec![lines("Merge label")];
        table.rows[0].cells[1].blocks = vec![lines("First row")];
        table.rows[1].cells[0].props.vmerge = VMerge::Continue;
        table.rows[1].cells[1].blocks = vec![lines("Record"); if split { 27 } else { 3 }];
        table.rows[2].cells[0].blocks = vec![lines("Final")];
        if !split {
            table.rows[1].props.cant_split = true;
            table.rows[0].props.height = Some(219.0);
            table.rows[0].props.height_rule = HeightRule::Exact;
        }
        doc.body = vec![Arc::new(Block::Grid(table)), lines("Following")];
        let layout = lay(&doc);
        let fragments = (0..layout.pages.len()).filter_map(|i| cell_rect(&layout, i, 1, 0).map(|rect| (i, rect))).collect::<Vec<_>>();
        assert_eq!(fragments.len(), if split { 2 } else { 1 });
        let &(last, continued) = fragments.last().unwrap();
        assert!(last >= 1);
        let following = cell_rect(&layout, last, 2, 0).unwrap();
        let draw = display::page_display(&doc, &layout.pages[last], &Default::default());
        let (clip, images) = backgrounds(&draw, &media).next().unwrap();
        same_height(clip, continued);
        assert!(clip.bottom() <= following.y + 0.01);
        assert!(draw.iter().any(|item| matches!(item, Draw::Fill { rect, color, .. } if *rect == clip && *color == shade)));
        if matches!(repeat, PictureRepeat::Tile) {
            assert!(images.iter().all(|r| clip.intersects(r) && r.w == 27.0 && r.h == 8.0));
            assert!(images.iter().any(|r| (r.y - clip.y).abs() < 0.01));
            assert!(images.iter().any(|r| r.bottom() >= clip.bottom() - 0.01));
        } else {
            assert_eq!(images.len(), 1);
            same_height(images[0], clip);
        }
        for phrase in ["Final", "Following"] {
            assert!(draw.iter().any(|item| matches!(item, Draw::Glyphs { text, glyphs, .. } if text == phrase && !glyphs.is_empty() && glyphs.iter().all(|g| g.2 > clip.bottom()))));
        }
    }
}

#[test]
fn split_row_backgrounds_occupy_both_fragments_with_text_at_the_top() {
    let mut doc = small_sheet();
    let key = doc.add_media(vec![0; 8], "png");
    let mut grid = Table::new(1, 1, 212.0);
    let cell = &mut grid.rows[0].cells[0];
    cell.props.picture = background(&key, PictureRepeat::Tile);
    cell.blocks = (0..32).map(|i| lines(&format!("Value {i}"))).collect();
    doc.body = vec![Arc::new(Block::Grid(grid)), lines("After")];
    let layout = lay(&doc);
    assert!(layout.pages.len() >= 2);
    for (idx, page) in layout.pages.iter().take(2).enumerate() {
        let draw = display::page_display(&doc, page, &Default::default());
        let clips = backgrounds(&draw, &key).collect::<Vec<_>>();
        assert_eq!(clips.len(), 1);
        let clip = clips[0].0;
        same_height(clip, cell_rect(&layout, idx, 0, 0).unwrap());
        assert!(clip.y >= 0.0 && clip.bottom() <= page.h + 0.01);
        assert!(first_line_top(&page.items) - clip.y < 20.0);
    }
}

fn long_merge() -> Table {
    let mut table = Table::new(52, 2, 188.0);
    for (i, row) in table.rows.iter_mut().enumerate() {
        row.cells[0].props.vmerge = if i == 0 { VMerge::Restart } else { VMerge::Continue };
        row.cells[1].blocks = vec![lines(&format!("Record {i}"))];
    }
    table.rows[0].cells[0].blocks = vec![lines("Category")];
    table
}

#[test]
fn continuation_pages_paint_a_merged_cell_background_behind_border_and_text() {
    let mut doc = small_sheet();
    let media = doc.add_media(vec![0; 8], "png");
    let mut table = long_merge();
    let stroke = Rgb(33, 54, 145);
    let shade = Rgb(235, 218, 160);
    let edge = Some(Border { color: Some(stroke), ..Border::single(5.0) });
    table.props.borders = Some(Borders { outer: [None, None, None, edge], seams: [None, edge] });
    table.rows[0].cells[0].props.shading = Some(shade);
    table.rows[0].cells[0].props.picture = background(&media, PictureRepeat::Tile);
    doc.body = vec![Arc::new(Block::Grid(table)), lines("Legend")];
    let layout = lay(&doc);
    assert!(layout.pages.len() >= 2);
    for page in layout.pages.iter().take(2) {
        let draw = display::page_display(&doc, page, &Default::default());
        let pics = backgrounds(&draw, &media).collect::<Vec<_>>();
        assert_eq!(pics.len(), 1);
        let area = pics[0].0;
        assert!(area.h > 0.0 && area.bottom() <= page.h + 0.01);
        let backdrop = draw.iter().position(|d| matches!(d, Draw::Fill { rect, color, .. } if *color == shade && *rect == area)).unwrap();
        let image = draw.iter().position(|d| matches!(d, Draw::Clip { rect, .. } if *rect == area)).unwrap();
        let first_text = draw.iter().position(|d| matches!(d, Draw::Glyphs { text, .. } if !text.trim().is_empty())).unwrap();
        assert!(backdrop < image && image < first_text);
        for x in [area.x, area.right()] {
            let border = draw.iter().position(|d| {
                matches!(d, Draw::Line { color, width, x0, x1, y0, y1, .. } if *color == stroke && *width >= 5.0
                && (*x0 - x).abs() < 0.01 && (*x1 - x).abs() < 0.01 && (*y0 - area.y).abs() < 0.01 && *y1 > *y0)
            });
            assert!(border.is_some_and(|i| i > image));
        }
    }
}

fn basic_float(wrap: Wrap, y: f32) -> Float {
    Float { h_rel: Anchor::Column, v_rel: Anchor::Paragraph, wrap, y, ..Default::default() }
}

#[test]
fn page_end_trimming_keeps_the_extent_of_a_floating_canvas_in_a_row() {
    let mut doc = Document::new();
    let mut table = Table::new(50, 2, 200.0);
    for (n, row) in table.rows.iter_mut().enumerate() {
        row.cells[0].props.vmerge = if n == 0 { VMerge::Restart } else { VMerge::Continue };
        row.cells[1].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text(&format!("Item {n}"), Default::default()))];
    }
    table.rows[0].cells[0].props.shading = Some(Rgb(30, 45, 60));
    doc.body = vec![Arc::new(Block::Grid(table.clone())), skaf_docs_model::para_block(Paragraph::new())];
    let probe = lay(&doc);
    assert!(probe.pages.len() > 1);
    let row = probe.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { row, .. } => Some(*row),
            _ => None,
        })
        .max()
        .unwrap();
    let canvas = InlineObject::Group {
        w: 73.0,
        h: 113.0,
        ch_w: 73.0,
        ch_h: 113.0,
        float: basic_float(Wrap::InFrontOfText, 40.0),
        children: vec![GroupChild { x: 11.0, y: 12.0, obj: rect_shape(36.0, 24.0, Default::default()) }],
        canvas: Some(CanvasStyle { fill: Some(Fill::solid(Rgb(200, 219, 246))), stroke: None, stroke_width: 0.0 }),
    };
    let mut p = table.rows[row].cells[1].blocks[0].as_para().unwrap().clone();
    p.insert_object(0, canvas, &Default::default()).unwrap();
    table.rows[row].cells[1].blocks = vec![skaf_docs_model::para_block(p)];
    doc.body[0] = Arc::new(Block::Grid(table));
    let fixed = lay(&doc);
    let clips = fixed.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Clip { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(clips.iter().any(|rect| (rect.h - 113.0).abs() < 0.01), "{row} {clips:?}");
}

#[test]
fn a_page_field_in_a_repaginated_table_uses_the_destination_page() {
    let mut doc = Document::from_text("Before");
    let mut p = Paragraph::with_text("Sheet ", Default::default());
    p.props.page_break_before = Some(true);
    p.push_object(
        InlineObject::Field { instr: "PAGE".into(), result: "47".into(), dirty: true, locked: false, code: false, form: String::new() },
        &Default::default(),
    );
    let mut table = Table::new(1, 1, 310.0);
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(p)];
    doc.body.push(Arc::new(Block::Grid(table)));
    let layout = lay(&doc);
    assert_eq!(layout.pages.len(), 2);
    let shown = layout.pages[1]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { para, .. } => Some(para.shown.iter().map(|(_, text, _)| text.as_str())),
            _ => None,
        })
        .flatten()
        .collect::<Vec<_>>();
    assert_eq!(shown, ["2"]);
}

#[test]
fn turned_cell_float_confinement_keeps_placement_along_the_text_axis() {
    for direction in [TextDirection::Up, TextDirection::Down] {
        let ys = [true, false].map(|outside_cell| {
            let mut doc = Document::from_text("Before");
            let mut table = Table::new(1, 2, 448.0);
            table.rows[0].props.height = Some(103.0);
            table.rows[0].props.height_rule = HeightRule::Exact;
            let cell = &mut table.rows[0].cells[0];
            cell.props.text_direction = direction;
            let mut paragraph = Paragraph::with_text("Vertical text", Default::default());
            let anchor = Float { x: 147.0, outside_cell, ..basic_float(Wrap::Tight, 0.0) };
            paragraph.insert_object(0, rect_shape(24.0, 14.0, anchor), &Default::default()).unwrap();
            cell.blocks = vec![skaf_docs_model::para_block(paragraph)];
            doc.body.push(Arc::new(Block::Grid(table)));
            let positions = shapes(&lay(&doc).pages[0].items);
            assert_eq!(positions.len(), 1);
            positions[0].y
        });
        assert!((ys[0] - ys[1]).abs() < 0.01, "{direction:?} {ys:?}");
    }
}

#[test]
fn displaced_text_rebases_overlaid_siblings_while_preserving_the_wrapping_frames_origin() {
    let mut doc = Document::new();
    doc.last_section.page_w = 596.0;
    doc.last_section.page_h = 842.0;
    let mut paragraph = Paragraph::new();
    let heading = Float { h_rel: Anchor::Margin, h_align: Some(FloatAlign::Center), ..basic_float(Wrap::InFrontOfText, -650.0) };
    let image = Float { x: 32.0, ..basic_float(Wrap::InFrontOfText, -455.0) };
    for (w, h, placement) in [(369.0, 101.0, heading), (187.0, 36.0, image), (550.0, 804.0, basic_float(Wrap::TopAndBottom, -45.0))] {
        paragraph.push_object(rect_shape(w, h, placement), &Default::default());
    }
    doc.body = vec![skaf_docs_model::para_block(paragraph)];
    let layout = lay(&doc);
    assert_eq!(layout.pages.len(), 1);
    let page = &layout.pages[0];
    let placed = shapes(&page.items);
    assert_eq!(placed.len(), 3);
    let locate = |height: f32| placed.iter().find(|r| (r.h - height).abs() < 0.1).unwrap();
    let wrapping = locate(804.0);
    let line = first_line_top(&page.items);
    assert!((wrapping.y - 27.0).abs() < 0.5);
    for (height, delta) in [(101.0, 650.0), (36.0, 455.0)] {
        let rect = locate(height);
        assert!((rect.y - (line - delta)).abs() < 0.5 && rect.y >= wrapping.y && rect.bottom() <= wrapping.bottom());
    }
    let overlay = layout.object(&Pos::body(0, 0), 0).unwrap();
    let frame = layout.object(&Pos::body(0, 2 * OBJ.len_utf8()), 0).unwrap();
    assert!((overlay.origin.y - line).abs() < 0.5);
    assert!((frame.rect.y - frame.origin.y + 45.0).abs() < 0.5);
}

#[test]
fn an_above_line_obstacle_stays_clear_after_another_float_pushes_its_paragraph() {
    let mut doc = Document::from_text("Lead line of the report");
    for (w, h, wrap, y) in [(148.0, 52.0, Wrap::Square, -11.0), (197.0, 102.0, Wrap::TopAndBottom, 0.0)] {
        doc.insert_object(&Pos::body(0, 0), rect_shape(w, h, basic_float(wrap, y)), &Default::default()).unwrap();
    }
    let layout = lay(&doc);
    let items = &layout.pages[0].items;
    let square = shapes(items).into_iter().find(|r| (r.h - 52.0).abs() < 0.1).unwrap();
    let start = items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, x, y, story: StoryRef::Body, .. } => para.lines.first().map(|line| Rect::new(x + line.left, *y, 1.0, line.height)),
            _ => None,
        })
        .unwrap();
    assert!(start.y >= 173.0);
    assert!(!start.intersects(&square), "{start:?} {square:?}");
}
