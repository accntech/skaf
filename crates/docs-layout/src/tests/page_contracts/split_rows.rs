use super::*;
use skaf_docs_model::para::{Anchor, Float, Wrap};
use skaf_docs_model::props::{HeightRule, LineSpacing, VAlign, VMerge};

fn sheet() -> Document {
    let mut doc = Document::new();
    let section = &mut doc.last_section;
    section.page_w = 420.0;
    section.page_h = 360.0;
    section.margin_left = 36.0;
    section.margin_right = 36.0;
    section.margin_top = 36.0;
    section.margin_bottom = 36.0;
    doc
}

fn cells(rows: usize, columns: usize) -> Table {
    let mut table = Table::new(rows, columns, 348.0);
    table.props.style = None;
    table.props.cell_margins = Some([0.0; 4]);
    table
}

fn row_para(text: &str, height: f32, after: f32) -> Arc<Block> {
    let mut para = Paragraph::with_text(text, Default::default());
    para.props = ParaProps {
        line_spacing: Some(LineSpacing::fixed(height)),
        space_before: Some(0.0),
        space_after: Some(after),
        widow_control: Some(false),
        ..Default::default()
    };
    skaf_docs_model::para_block(para)
}

fn mockup(table: Table, preceding: f32) -> Document {
    let mut doc = sheet();
    doc.body = vec![row_para("Preceding paragraph", preceding, 0.0), Arc::new(Block::Grid(table))];
    doc
}

#[test]
fn continued_rows_apply_the_top_border_and_padding_again() {
    crate::test_fonts();
    for weight in [0.0, 0.75, 1.5] {
        for padding in [0.0, 5.0] {
            for spacing in [LineSpacing::fixed(11.0), LineSpacing::minimum(11.0)] {
                let mut doc = sheet();
                let mut table = cells(1, 1);
                let row = &mut table.rows[0];
                row.props.height = Some(80.0);
                row.props.height_rule = HeightRule::AtLeast;
                row.cells[0].props.margins = Some([padding, 4.0, 0.0, 4.0]);
                let stroke = Some(Border { style: BorderStyle::Single, metrics: From::from((weight, 0.)), ..Default::default() });
                table.props.borders = Some(Borders { outer: [stroke, stroke, stroke, stroke], seams: [stroke, stroke] });
                let mut para = Paragraph::with_text(
                    &["Detail"; 34].join("\n"),
                    skaf_docs_model::CharProps { font: Some("Arial".into()), size: Some(9.0), ..Default::default() },
                );
                para.props.line_spacing = Some(spacing);
                para.props.space_before = Some(0.0);
                para.props.space_after = Some(0.0);
                para.props.widow_control = Some(false);
                row.cells[0].blocks = vec![skaf_docs_model::para_block(para)];
                doc.body = vec![Arc::new(Block::Grid(table))];
                let layout = lay(&doc);
                assert_eq!(layout.pages.len(), 2);
                for page in &layout.pages {
                    let top = page
                        .items
                        .iter()
                        .find_map(|item| match item {
                            Placed::Cell { rect, .. } => Some(rect.y),
                            _ => None,
                        })
                        .unwrap();
                    let text_top = page
                        .items
                        .iter()
                        .find_map(|item| match item {
                            Placed::Lines { y, .. } => Some(*y),
                            _ => None,
                        })
                        .unwrap();
                    assert!((text_top - top - padding - weight).abs() < 0.01, "{padding} {weight} {spacing:?} {text_top} {top}");
                }
            }
        }
    }
}

#[test]
fn row_split_translates_image_ink_and_hit_frames_by_the_same_amount() {
    use crate::table::{CellPart, RowLayout, split_row};
    let picture_at = |y| Placed::Image {
        rect: Rect::new(14.0, y, 19.0, 24.0),
        media: "diagram".into(),
        crop: [0.05, 0.11, 0.2, 0.32],
        fx: Default::default(),
        story: StoryRef::Body,
        path: Path::top(2),
        off: 3,
        spin: Default::default(),
    };
    for inset in [0.0, 0.75, 5.0, 9.0] {
        let hit_box = Placed::Object {
            rect: Rect::new(14.0, 138.0, 19.0, 24.0),
            origin: skaf_docs_geom::Point::new(10.0, 131.0),
            spin: Default::default(),
            story: StoryRef::Body,
            path: Path::top(2),
            off: 3,
            text_box: None,
            wrap: Wrap::Square,
            group_boxes: Vec::new(),
        };
        let row = RowLayout {
            cant_split: false,
            header: false,
            height: 192.0,
            bottom: 4.0,
            edge: 0.0,
            items: vec![picture_at(inset), picture_at(138.0), hit_box],
            cells: vec![CellPart { top: inset, items: 0..3, content: 0..1, end: Some(162.0), align: None }],
            merge: Default::default(),
        };
        let (before, after) = split_row(&row, 90.0).expect("row splits between pictures");
        let [Placed::Image { rect: original, .. }] = before.items.as_slice() else {
            panic!("one retained image");
        };
        let [Placed::Image { rect, crop, media, off, .. }, Placed::Object { rect: hit, wrap, origin, .. }] = after.items.as_slice() else {
            panic!("one image and its hit frame");
        };
        assert_eq!(*rect, *original);
        assert_eq!(rect, hit);
        assert_eq!(*crop, [0.05, 0.11, 0.2, 0.32]);
        assert_eq!(media, "diagram");
        assert_eq!(*off, 3);
        assert_eq!(*wrap, Wrap::Square);
        assert_eq!(*origin, skaf_docs_geom::Point::new(10.0, inset - 7.0));
        assert!((after.height - (54.0 + inset)).abs() < 0.01);
    }
}

fn cell_tops<const C: usize>(doc: &Document) -> Vec<[Vec<f32>; C]> {
    lay(doc)
        .pages
        .iter()
        .map(|page| {
            let mut tops = std::array::from_fn(|_| Vec::new());
            for item in &page.items {
                if let Placed::Lines { path, y, .. } = item
                    && let [1, 0, column, _] = path.0[..]
                {
                    tops[column as usize].push(*y);
                }
            }
            tops
        })
        .collect()
}

fn align_fixture(left: usize, align: VAlign, after: f32, side: Option<ParaProps>) -> Document {
    let mut table = cells(1, if side.is_some() { 3 } else { 2 });
    let row = &mut table.rows[0];
    row.cells[0].props.valign = Some(align);
    row.cells[0].blocks = (0..left).map(|n| row_para(&format!("Key {n}"), 12.0, after)).collect();
    row.cells[1].blocks = (0..32).map(|n| row_para(&format!("Data {n}"), 12.0, after)).collect();
    if let Some(props) = side {
        let mut note = Paragraph::with_text("Side note", Default::default());
        note.props = props;
        row.cells[2].blocks = vec![row_para("Leading box", 160.0, 0.0), skaf_docs_model::para_block(note)];
    }
    mockup(table, 100.0)
}

#[test]
fn short_aligned_cells_fit_in_the_first_fragment_and_long_cells_start_at_the_top() {
    for (count, align, factor) in [(2, VAlign::Center, 0.5), (4, VAlign::Center, 0.5), (2, VAlign::Bottom, 1.0)] {
        let tops = cell_tops::<2>(&align_fixture(count, align, 0.0, None));
        let [keys, data] = &tops[0];
        assert!((6..32).contains(&data.len()));
        assert_eq!(keys.len(), count);
        assert!(tops[1..].iter().all(|[keys, _]| keys.is_empty()));
        let expected = data[0] + 12.0 * (data.len() - count) as f32 * factor;
        assert!((keys[0] - expected).abs() < 0.5, "{tops:?}");
        assert!(keys.last().unwrap() <= data.last().unwrap());
    }
    let spaced = cell_tops::<2>(&align_fixture(1, VAlign::Bottom, 6.0, None));
    assert_eq!(spaced[0][0].last(), spaced[0][1].last());
    let long = cell_tops::<2>(&align_fixture(24, VAlign::Center, 0.0, None));
    assert_eq!(long[0][0], long[0][1]);
    assert_eq!(long.iter().map(|[keys, _]| keys.len()).sum::<usize>(), 24);
}

#[test]
fn adjacent_cell_after_spacing_only_counts_when_the_spacing_survives() {
    let options = [(Some(280.0), Some(true), None), (None, None, Some(true)), (Some(15.0), Some(false), None)];
    for (after, contextual, auto) in options {
        let note = ParaProps {
            line_spacing: Some(LineSpacing::fixed(12.0)),
            space_before: Some(0.0),
            space_after: after,
            contextual_spacing: contextual,
            space_after_auto: auto,
            widow_control: Some(false),
            ..Default::default()
        };
        for align in [VAlign::Bottom, VAlign::Center] {
            let tops = cell_tops::<3>(&align_fixture(1, align, 0.0, Some(note.clone())));
            let [keys, data, notes] = &tops[0];
            assert!(data.len() < 32 && data.len() > 5);
            assert_eq!(notes.len(), 2);
            let last_data = *data.last().unwrap();
            let bottom = if contextual == Some(false) {
                let note_spacing = notes[1] + after.unwrap();
                assert!(note_spacing > last_data);
                note_spacing
            } else {
                last_data
            };
            let target = if align == VAlign::Bottom { bottom } else { f32::midpoint(data[0], bottom) };
            assert!((keys[0] - target).abs() < 0.02, "{align:?} {tops:?}");
        }
    }
}

fn keep_fixture() -> Document {
    let mut table = cells(2, 1);
    let head = &mut table.rows[0];
    head.props.height = Some(24.0);
    head.props.height_rule = HeightRule::Exact;
    let mut lead = Paragraph::with_text("Item name", Default::default());
    lead.props = row_para("", 12.0, 0.0).as_para().unwrap().props.clone();
    lead.props.style = Some("Carry".into());
    head.cells[0].blocks = vec![skaf_docs_model::para_block(lead)];
    let following = &mut table.rows[1];
    following.props.height = Some(180.0);
    following.props.height_rule = HeightRule::AtLeast;
    following.cells[0].blocks = vec![row_para("", 12.0, 0.0), row_para("Item details", 12.0, 0.0)];
    let mut doc = mockup(table, 190.0);
    Arc::make_mut(&mut doc.styles).upsert(skaf_docs_model::Style {
        id: "Carry".into(),
        name: "Carry row".into(),
        para: ParaProps { keep_lines: Some(true), keep_next: Some(true), ..Default::default() },
        ..Default::default()
    });
    doc
}

fn main_table(doc: &mut Document) -> &mut Table {
    doc.table_mut(StoryRef::Body, &Path::top(1)).unwrap()
}

fn editable_cell(doc: &mut Document, row: u32, col: u32, block: u32) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path(vec![1, row, col, block])).unwrap()
}

fn first_fragments(doc: &Document) -> Vec<usize> {
    let mut seen = vec![usize::MAX; doc.table(StoryRef::Body, &Path::top(1)).unwrap().rows.len()];
    for (page_number, page) in lay(doc).pages.iter().enumerate() {
        for item in &page.items {
            if let Placed::Lines { path, .. } = item
                && let [1, row, 0, _] = path.0[..]
            {
                seen[row as usize] = seen[row as usize].min(page_number);
            }
        }
    }
    seen
}

#[test]
fn row_keep_applies_style_and_direct_flags_for_fixed_and_minimum_heights() {
    for rule in [HeightRule::Exact, HeightRule::AtLeast] {
        let mut doc = keep_fixture();
        main_table(&mut doc).rows[1].props.height_rule = rule;
        assert_eq!(first_fragments(&doc), [1, 1]);
        editable_cell(&mut doc, 0, 0, 0).props.keep_next = Some(false);
        assert_eq!(first_fragments(&doc), [0, 1]);
    }
}

#[test]
fn splitting_either_row_can_supply_the_kept_content() {
    let mut doc = keep_fixture();
    main_table(&mut doc).rows[1].props.height = None;
    let props = editable_cell(&mut doc, 1, 0, 0).props.clone();
    *editable_cell(&mut doc, 1, 0, 0) = Paragraph::with_text(&["Data"; 29].join("\n"), Default::default());
    editable_cell(&mut doc, 1, 0, 0).props = props;
    assert_eq!(first_fragments(&doc), [0, 0]);
    let mut doc = keep_fixture();
    let rows = &mut main_table(&mut doc).rows;
    rows[0].props.height = None;
    rows[0].props.height_rule = HeightRule::Auto;
    rows[1].props.height = Some(21.0);
    let para = editable_cell(&mut doc, 0, 0, 0);
    let mut props = para.props.clone();
    props.keep_lines = Some(false);
    *para = Paragraph::with_text(&["Long item"; 12].join("\n"), Default::default());
    para.props = props;
    assert_eq!(first_fragments(&doc), [0, 1]);
}

#[test]
fn chains_move_together_and_oversized_followers_leave_the_prefix_whole() {
    let mut doc = keep_fixture();
    doc.body[0] = row_para("Previous", 190.0, 0.0);
    let mut middle = main_table(&mut doc).rows[0].clone();
    middle.props.height_rule = HeightRule::AtLeast;
    middle.props.height = Some(80.0);
    main_table(&mut doc).rows.insert(1, middle);
    assert_eq!(first_fragments(&doc), [1, 1, 1]);
    editable_cell(&mut doc, 0, 0, 0).props.keep_next = Some(false);
    assert_eq!(first_fragments(&doc), [0, 1, 1]);
    editable_cell(&mut doc, 0, 0, 0).props.keep_next = None;
    main_table(&mut doc).rows[2].props.height = Some(402.0);
    assert_eq!(first_fragments(&doc), [1, 1, 2]);
    main_table(&mut doc).rows.remove(1);
    assert_eq!(first_fragments(&doc), [1, 2]);
    assert!(lay(&doc).pages.len() <= 4);
}

#[test]
fn row_keep_is_controlled_by_the_first_direct_paragraph_of_the_first_cell() {
    for first in [false, true] {
        for other in [true, false] {
            let mut doc = keep_fixture();
            let table = main_table(&mut doc);
            table.grid = vec![174.0; 2];
            for row in &mut table.rows {
                row.cells.push(row.cells[0].clone());
            }
            editable_cell(&mut doc, 0, 0, 0).props.keep_next = Some(first);
            editable_cell(&mut doc, 0, 1, 0).props.keep_next = Some(other);
            main_table(&mut doc).rows[0].cells[0].blocks.push(row_para("Remark", 12.0, 0.0));
            editable_cell(&mut doc, 0, 0, 1).props.keep_next = Some(other);
            assert_eq!(first_fragments(&doc), [usize::from(first), 1]);
        }
    }
    let mut doc = keep_fixture();
    let row = &mut main_table(&mut doc).rows[0];
    row.props.height = Some(56.0);
    let mut nested = cells(1, 1);
    nested.rows[0].cells[0].blocks = std::mem::take(&mut row.cells[0].blocks);
    row.cells[0].blocks = vec![Arc::new(Block::Grid(nested)), row_para("Direct paragraph", 12.0, 0.0)];
    assert_eq!(first_fragments(&doc), [0, 1]);
}

fn image_anchor(wrap: Wrap, size: (f32, f32), offset: f32, add_inline: bool) -> Arc<Block> {
    let mut para = Paragraph::with_text("", Default::default());
    para.props.space_before = Some(0.0);
    para.props.space_after = Some(0.0);
    para.push_object(
        picture(size.0, size.1, Float { wrap, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, y: offset, ..Default::default() }),
        &Default::default(),
    );
    if add_inline {
        para.push_object(picture(size.0 - 24.0, size.1 - 26.0, Default::default()), &Default::default());
    }
    skaf_docs_model::para_block(para)
}

#[test]
fn cell_vertical_alignment_includes_floating_picture_extents() {
    let mut doc = Document::new();
    let mut table = Table::new(1, 2, 460.0);
    let row = &mut table.rows[0];
    row.props.height = Some(180.0);
    row.props.height_rule = HeightRule::Exact;
    for (column, cell) in row.cells.iter_mut().enumerate() {
        cell.props.valign = Some(VAlign::Center);
        cell.props.margins = Some([0.0; 4]);
        cell.blocks = vec![image_anchor(Wrap::BehindText, (220.0, 178.0), -12.0, column == 0)];
    }
    doc.body = vec![Arc::new(Block::Grid(table))];
    let frame_tops = |doc: &Document| {
        lay(doc).pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Object { rect, wrap: Wrap::BehindText | Wrap::InFrontOfText, .. } => Some(rect.y),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let pair = frame_tops(&doc);
    assert_eq!(pair.len(), 2);
    assert!((pair[0] - pair[1]).abs() < 0.01);
    assert!((pair[0] - 67.0).abs() < 0.6, "{pair:?}");
    for wrap in [Wrap::BehindText, Wrap::InFrontOfText] {
        let mut merged = Table::new(2, 1, 115.0);
        for (i, row) in merged.rows.iter_mut().enumerate() {
            row.props.height_rule = HeightRule::Exact;
            row.props.height = Some([35.0, 7.0][i]);
            let cell = &mut row.cells[0];
            cell.props.valign = Some(VAlign::Center);
            cell.props.margins = Some([0.0; 4]);
            cell.props.vmerge = [VMerge::Restart, VMerge::Continue][i];
        }
        merged.rows[0].cells[0].blocks = vec![image_anchor(wrap, (32.0, 38.0), -3.0, false)];
        doc.body[0] = Arc::new(Block::Grid(merged));
        let positions = frame_tops(&doc);
        assert_eq!(positions.len(), 1);
        assert!((positions[0] - 72.5).abs() < 0.5, "{positions:?}");
        assert!(positions[0] + 38.0 <= 114.0);
    }
}
