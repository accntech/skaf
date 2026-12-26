//! Page-flow cases for a line that touches the top edge of a floating object.
use crate::{Arc, Block, Document, LayoutCache, LayoutOptions, Placed, StoryRef, layout};
use skaf_docs_model::para::{Anchor, Float, InlineObject, ShapeKind, Wrap};
use skaf_docs_model::props::{HeightRule, LineSpacing, ParaProps, TableFloat};
use skaf_docs_model::{CharProps, Paragraph, Pos, Table, para_block};

const MODES: [u32; 4] = [11, 12, 14, 15];
const MARGIN: f32 = 72.0;
const AVAILABLE: f32 = 468.0;
const FLOAT_HEIGHT: f32 = 50.0;
const LARGE_MARK: f32 = 62.5;
const NATURAL_LINE: f32 = 82.875;
const FIXED_LINE: f32 = 12.0;

fn font(size: f32) -> CharProps {
    CharProps { size: Some(size), font: Some("Source Sans 3".into()), ..Default::default() }
}

fn sample(mode: u32, line_spacing: LineSpacing, mark: f32, runs: f32, text: &[&str]) -> Document {
    let mut doc = Document::new();
    doc.settings.compat_mode = Some(mode);
    let mark = font(mark);
    let runs = font(runs);
    let properties = ParaProps {
        space_before: Some(0.0),
        space_after: Some(0.0),
        line_spacing: Some(line_spacing),
        widow_control: Some(false),
        ..Default::default()
    };
    doc.body = text
        .iter()
        .map(|text| {
            let mut line = Paragraph::with_text(text, runs.clone());
            line.mark.clone_from(&mark);
            line.props.clone_from(&properties);
            para_block(line)
        })
        .collect();
    doc
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnchorObject {
    Table,
    Shape,
}

fn place(doc: &mut Document, kind: AnchorObject, (x, y): (f32, f32), (w, h): (f32, f32)) {
    if kind == AnchorObject::Table {
        let mut table = Table::new(1, 1, w);
        table.props.float = Some(TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Page, x, y, ..Default::default() });
        table.props.fixed = true;
        table.props.style = None;
        table.props.width = Some(w);
        table.props.cell_margins = Some([0.0; 4]);
        let row = &mut table.rows[0].props;
        row.height = Some(h);
        row.height_rule = HeightRule::Exact;
        doc.body.insert(0, Arc::new(Block::Grid(table)));
        return;
    }
    let shape = InlineObject::Shape {
        kind: ShapeKind::Rectangle,
        w,
        h,
        float: Float { x, y, wrap: Wrap::Square, h_rel: Anchor::Page, v_rel: Anchor::Page, ..Default::default() },
        fill: None,
        stroke: None,
        stroke_width: 0.0,
        story: None,
        effects: Default::default(),
        freeform: None,
        extra: Default::default(),
    };
    let anchor = doc.body.iter().position(|block| block.as_para().is_some()).expect("test paragraph");
    doc.insert_object(&Pos::body(anchor, 0), shape, &CharProps::default()).unwrap();
}

#[derive(Debug, PartialEq)]
struct LineBox {
    start: f32,
    top: f32,
    height: f32,
}

fn scan(doc: &Document) -> Vec<LineBox> {
    let layout = layout(doc, &mut LayoutCache::new(), &LayoutOptions::default());
    let [page] = layout.pages.as_slice() else { panic!("expected one page") };
    page.items
        .iter()
        .filter_map(|item| {
            let Placed::Lines { story: StoryRef::Body, path, para, x, y, .. } = item else { return None };
            if path.0.len() != 1 {
                return None;
            }
            let [line] = para.lines.as_slice() else { panic!("expected one line") };
            Some(LineBox { start: x + line.left, top: *y, height: line.height })
        })
        .collect()
}

fn tall_sample(mode: u32) -> Document {
    sample(mode, LineSpacing::Multiple(1.0), LARGE_MARK, LARGE_MARK, &["P1", "P2", "P3", "P4", "P5", "P6"])
}

fn fixed_sample(mode: u32, mark: f32, text: &[&str]) -> Document {
    sample(mode, LineSpacing::fixed(FIXED_LINE), mark, 11.0, text)
}

fn check_close(actual: f32, expected: f32, model: (u32, AnchorObject, i32)) {
    assert!((actual - expected).abs() < 0.001, "{model:?} moved to {actual}, expected {expected}");
}

#[test]
fn only_tables_include_exact_line_bottom_contact_in_all_compatibility_modes() {
    for mode in MODES {
        let bare = scan(&tall_sample(mode));
        assert_eq!(bare.len(), 6);
        for (index, line) in bare.iter().enumerate() {
            assert_eq!((line.top, line.height), (MARGIN + index as f32 * NATURAL_LINE, NATURAL_LINE));
        }
        let contact = bare[3].top + bare[3].height;
        assert_eq!(contact, 403.5);
        for kind in [AnchorObject::Table, AnchorObject::Shape] {
            for delta in [-1, 0, 1] {
                let top = contact + delta as f32 * 0.05;
                let mut doc = tall_sample(mode);
                place(&mut doc, kind, (MARGIN, top), (AVAILABLE, FLOAT_HEIGHT));
                let actual = scan(&doc);
                assert_eq!(actual.len(), 6);
                assert_eq!(actual[..3], bare[..3]);
                let moves_fourth = delta < 0 || delta == 0 && kind == AnchorObject::Table;
                let below = top + FLOAT_HEIGHT;
                let expectation = if moves_fourth { [below, below + NATURAL_LINE] } else { [bare[3].top, below] };
                for (line, wanted) in actual[3..5].iter().zip(expectation) {
                    check_close(line.top, wanted, (mode, kind, delta));
                }
                assert_eq!(actual[5].top, actual[4].top + NATURAL_LINE);
            }
        }
    }
}

fn blocking_strip(doc: &mut Document, contact: f32) {
    place(doc, AnchorObject::Table, (MARGIN, contact), (168.0, FLOAT_HEIGHT));
    place(doc, AnchorObject::Shape, (MARGIN + 200.0, MARGIN), (AVAILABLE - 200.0, 500.0));
}

#[test]
fn a_word_skipping_a_narrow_strip_at_table_contact_resumes_when_the_table_ends() {
    let contact = MARGIN + 4.0 * NATURAL_LINE;
    for mode in MODES {
        let mut doc = tall_sample(mode);
        blocking_strip(&mut doc, contact);
        let actual = scan(&doc);
        assert_eq!((actual[3].start, actual[3].top), (MARGIN, contact + FLOAT_HEIGHT));
        for (index, line) in actual[..3].iter().enumerate() {
            assert_eq!(line.top, MARGIN + index as f32 * NATURAL_LINE);
        }
    }
}

#[test]
fn exact_spacing_does_not_make_mark_height_a_table_contact_boundary() {
    for mode in MODES {
        for kind in [AnchorObject::Table, AnchorObject::Shape] {
            let mut doc = fixed_sample(mode, LARGE_MARK, &["P1"]);
            place(&mut doc, kind, (MARGIN, MARGIN + NATURAL_LINE), (AVAILABLE, FLOAT_HEIGHT));
            assert_eq!(scan(&doc).iter().map(|line| (line.top, line.height)).collect::<Vec<_>>(), [(MARGIN, FIXED_LINE)]);
        }
    }
}

#[test]
fn exact_table_contact_uses_the_spacing_with_larger_and_smaller_marks() {
    for mode in MODES {
        for mark in [4.0, LARGE_MARK] {
            for delta in [-1, 0, 1] {
                let kind = AnchorObject::Table;
                let top = MARGIN + FIXED_LINE + delta as f32 * 0.05;
                let mut doc = fixed_sample(mode, mark, &["WWWWWWWWWWWW"]);
                place(&mut doc, kind, (MARGIN, top), (AVAILABLE, FLOAT_HEIGHT));
                let lines = scan(&doc);
                assert_eq!(lines.len(), 1);
                assert_eq!(lines[0].height, FIXED_LINE);
                check_close(lines[0].top, if delta <= 0 { top + FLOAT_HEIGHT } else { MARGIN }, (mode, kind, delta));
            }
        }
    }
}

#[test]
fn exact_table_contact_uses_the_spacing_when_a_word_skips_a_strip() {
    for mode in MODES {
        let contact = MARGIN + 2.0 * FIXED_LINE;
        let mut doc = fixed_sample(mode, 4.0, &["P0", "WWWWWWWWWWWW"]);
        blocking_strip(&mut doc, contact);
        let lines = scan(&doc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], LineBox { start: MARGIN, top: contact + FLOAT_HEIGHT, height: FIXED_LINE });
    }
}

#[test]
fn cell_diagonal_follows_the_merged_rectangle_without_reserving_height() -> Result<(), &'static str> {
    use skaf_docs_model::props::{Border, CellDiagonalBorders, VMerge};

    let mut doc = Document::new();
    let mut table = Table::new(2, 1, 96.0);
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.props.height = Some(48.0);
        row.props.height_rule = HeightRule::Exact;
        row.cells[0].props.vmerge = if index == 0 { VMerge::Restart } else { VMerge::Continue };
    }
    doc.body.insert(0, Arc::new(Block::Grid(table)));
    let layout_of = |doc: &Document| layout(doc, &mut LayoutCache::new(), &LayoutOptions::default());
    let before = layout_of(&doc);
    let Block::Grid(table) = Arc::make_mut(&mut doc.body[0]) else { return Err("missing table in the first block") };
    table.rows[0].cells[0].props.diagonal_borders = Some(Box::new(CellDiagonalBorders {
        top_left_to_bottom_right: Some(Border::single(2.0)),
        top_right_to_bottom_left: Some(Border::single(3.0)),
    }));
    let after = layout_of(&doc);
    let strokes: Vec<_> = after.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Rule { x0, y0, x1, y1, border } if x0 != x1 && y0 != y1 => Some((border.metrics.width, (*x0, *y0), (*x1, *y1))),
            _ => None,
        })
        .collect();
    assert_eq!(strokes.len(), 4);
    for width in [2.0, 3.0] {
        let [(_, start, at_cut), (_, next, end)] = strokes.iter().filter(|stroke| stroke.0 == width).copied().collect::<Vec<_>>()[..] else {
            panic!("each direction should appear in both rows");
        };
        assert_eq!(at_cut, next);
        assert_eq!((end.0 - start.0).signum(), if width == 2.0 { 1.0 } else { -1.0 });
        assert!((end.1 - start.1 - 96.0).abs() < 0.01);
    }
    let body_top = |layout: &crate::DocLayout| {
        layout.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, y, .. } if path.0.len() == 1 => Some(*y),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(body_top(&before), body_top(&after));
    Ok(())
}

#[test]
fn a_picture_bullet_draws_from_its_media_and_falls_back_after_replacement() {
    use crate::display::{DisplayOptions, Draw, page_display};
    use skaf_docs_model::{ListKind, Path, numbering::PictureBullet, props::NumRef};

    let mut doc = Document::from_text("Text after the marker");
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([0x27, 0x54, 0xa2, 255])));
    let bytes = skaf_docs_geom::picture::encode_png(&image).unwrap();
    let media = doc.add_media(bytes, "png");
    let numbering = Arc::make_mut(&mut doc.numbering);
    let num = numbering.add_list(ListKind::Bullet);
    let id = numbering.nums.last().unwrap().abstract_id;
    numbering.abstracts.iter_mut().find(|record| record.id == id).unwrap().levels[0].picture = Some(0);
    numbering.bullets.insert(0, PictureBullet { media: Some(media.clone()), size: [14.0, 24.0] });
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.numbering = Some(NumRef::new(num, 0));
    let mut cache = LayoutCache::new();

    let check = |doc: &Document, cache: &mut LayoutCache, has_picture| {
        let result = layout(doc, cache, &LayoutOptions::default());
        let page = &result.pages[0];
        let draws = page_display(doc, page, &DisplayOptions::default());
        let markers: Vec<_> = draws
            .iter()
            .filter_map(|draw| match draw {
                Draw::Image { media: key, rect, .. } if key == &media => Some(*rect),
                _ => None,
            })
            .collect();
        if has_picture {
            assert_eq!(markers.len(), 1);
            assert_eq!((markers[0].w, markers[0].h), (14.0, 24.0));
        } else {
            assert!(markers.is_empty());
            assert!(draws.iter().any(|draw| matches!(draw, Draw::Glyphs { text, .. } if text == "•")));
        }
    };
    check(&doc, &mut cache, true);
    doc.media.insert(media.clone(), Arc::new(vec![0x00, 0x11]));
    check(&doc, &mut cache, false);
    doc.media.remove(&media);
    check(&doc, &mut cache, false);
}
