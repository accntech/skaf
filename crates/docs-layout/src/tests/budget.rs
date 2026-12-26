//! Resource accounting for linked text boxes, table headers, and image wrapping.

use super::lay as render;
use std::cell::Cell;
use std::collections::HashSet;
use std::thread::LocalKey;

use crate::ctx::Outlines;
use crate::*;
use skaf_docs_model::para::{Anchor, CanvasStyle, Float, GroupChild, Run, ShapeKind, Wrap};
use skaf_docs_model::props::{HeightRule, TextVert};
use skaf_docs_model::table::{MAX_COLS, Table};
use skaf_docs_model::{Block, PartKind, Pos, para_block};

struct Limit {
    variable: &'static LocalKey<Cell<usize>>,
    previous: usize,
}

impl Limit {
    fn set(variable: &'static LocalKey<Cell<usize>>, value: usize) -> Self {
        Self { variable, previous: variable.with(|limit| limit.replace(value)) }
    }
}

impl Drop for Limit {
    fn drop(&mut self) {
        self.variable.with(|limit| limit.set(self.previous));
    }
}

fn text_block(text: &str) -> Arc<Block> {
    para_block(Paragraph::with_text(text, Default::default()))
}

fn append_box(doc: &mut Document, paragraph: usize, width: f32, direction: TextVert) -> u32 {
    let id = doc.add_part(PartKind::TextBox, vec![text_block("")]);
    doc.parts.get_mut(&id).unwrap().body.vert = direction;
    let shape = InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: width,
        h: 28.0,
        fill: None,
        stroke: None,
        stroke_width: 1.0,
        float: Float::default(),
        story: Some(id),
        effects: Default::default(),
        freeform: None,
        extra: Default::default(),
    };
    let end = doc.para(StoryRef::Body, &Path::top(paragraph)).unwrap().len();
    doc.insert_object(&Pos::body(paragraph, end), shape, &Default::default()).unwrap();
    id
}

fn chain(count: usize, width: impl Fn(usize) -> f32, direction: impl Fn(usize) -> TextVert, blocks: Vec<Arc<Block>>) -> (Document, u32) {
    let mut doc = Document::from_text(&vec!["p"; count].join("\n"));
    let head = append_box(&mut doc, 0, width(0), direction(0));
    let mut previous = head;
    for index in 1..count {
        let next = append_box(&mut doc, index, width(index), direction(index));
        doc.parts.get_mut(&previous).unwrap().body.next = Some(next);
        previous = next;
    }
    doc.parts.get_mut(&head).unwrap().blocks = blocks;
    (doc, head)
}

fn paragraph_layouts(output: &DocLayout, owner: u32) -> Vec<*const ParaLayout> {
    output
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Lines { story: StoryRef(Some(id)), para, .. } if *id == owner => Some(Arc::as_ptr(para)),
            _ => None,
        })
        .collect()
}

fn paragraph_count(output: &[*const ParaLayout]) -> usize {
    output.iter().copied().collect::<HashSet<_>>().len()
}

const STORY: &str = "Tide charts record the height of the water at each pier. ";

#[test]
fn linked_boxes_reuse_widths_only_when_their_shape_or_budget_requires_it() {
    for (count, start, increment, repeats, stacked, cap, expected) in [
        (40, 100.0, 3.0, 200, false, Some(2000), 1..=8),
        (20, 100.0, 5.0, 200, false, None, 20..=20),
        (20, 100.0, 3.0, 20, true, None, 1..=1),
        (30, 150.0, 0.0005, 100, false, None, 1..=1),
    ] {
        let source = if stacked { "Signal flags mark the end of each watch. " } else { STORY };
        let (doc, head) = chain(
            count,
            |index| start + increment * index as f32,
            |_| if stacked { TextVert::Stacked } else { TextVert::default() },
            vec![text_block(&source.repeat(repeats))],
        );
        let result = match cap {
            Some(cap) => textbox::measure_flow(cap, || render(&doc)).0,
            None => render(&doc),
        };
        let shown = paragraph_layouts(&result, head);
        assert_eq!(shown.len(), count, "every box shows its part of the story");
        let unique = paragraph_count(&shown);
        assert!(expected.contains(&unique), "{count} boxes shared {unique} layouts");
    }
}

#[test]
fn linked_box_budget_accounts_for_text_even_when_few_lines_fit() {
    let hidden = "Private notes about the pier. ".repeat(3500 / 30);
    let hidden_run = Run::new(hidden.len(), CharProps { hidden: Some(true), ..Default::default() });
    let mostly_hidden = (0..300)
        .map(|number| {
            let shown = format!("Line {number}.");
            let text = format!("{shown}{hidden}");
            let mut p = Paragraph::with_text(&text, Default::default());
            p.runs = vec![Run::new(shown.len(), CharProps::default()), hidden_run.clone()];
            p.touch();
            para_block(p)
        })
        .collect();
    let wide = vec![text_block(&STORY.repeat(64 * 1024 / 58))];

    for (width, blocks, cap, max_layouts) in [(300.0, mostly_hidden, 100_000, 8), (1500.0, wide, 2000, 4)] {
        let (doc, _) = chain(skaf_docs_model::MAX_LINKED_BOXES, |index| width + 0.1 * index as f32, |_| TextVert::default(), blocks);
        let (_, attempts) = textbox::measure_flow(cap, || render(&doc));
        assert!(attempts <= max_layouts, "{attempts} layouts at width {width} with cap {cap}");
    }
}

#[test]
fn vertical_linked_box_keeps_its_direction_after_horizontal_layouts_fill_the_budget() {
    let (doc, head) = chain(
        17,
        |index| 100.0 + index as f32 * 3.0,
        |index| if index == 16 { TextVert::Vert } else { TextVert::default() },
        vec![text_block(&STORY.repeat(200))],
    );
    for _ in 0..2 {
        let (result, _) = textbox::measure_flow(2000, || render(&doc));
        let shown = paragraph_layouts(&result, head);
        assert_eq!(shown.len(), 17);
        assert!((2..17).contains(&paragraph_count(&shown)));
        let (vertical, horizontal) = shown.split_last().unwrap();
        assert!(!horizontal.contains(vertical));
    }
}

fn table_doc(tables: impl IntoIterator<Item = Table>) -> Document {
    let mut doc = Document::from_text("");
    for (index, table) in tables.into_iter().enumerate() {
        doc.insert_block(StoryRef::Body, &Path::top(index + 1), Block::Grid(table)).unwrap();
    }
    doc
}

fn tall_table(rows: usize, heading_height: f32, text: Vec<Arc<Block>>) -> Table {
    let mut table = Table::new(rows, 1, 468.0);
    for (index, row) in table.rows.iter_mut().enumerate() {
        row.props.height_rule = HeightRule::Exact;
        row.props.height = Some(if index == 0 { heading_height } else { 600.0 });
    }
    table.rows[0].props.header = true;
    table.rows[0].cells[0].blocks = text;
    table
}

fn header_cells(output: &DocLayout) -> usize {
    all_items(output).filter(|item| matches!(item, Placed::Cell { row: 0, .. })).count()
}

fn all_items(output: &DocLayout) -> impl Iterator<Item = &Placed> {
    output.pages.iter().flat_map(|page| &page.items)
}

#[test]
fn repeated_header_budget_is_shared_by_rows_and_tables() {
    for table_count in [1, 3] {
        let tables = (0..table_count).map(|_| tall_table(201, 20.0, (0..3000).map(|_| text_block("x")).collect()));
        let output = render(&table_doc(tables));
        assert!(output.pages.len() >= 200);
        let count = all_items(&output).count();
        assert!(count <= MAX_HEADER_ITEMS + table_count * 3000 + 50 * output.pages.len(), "{count} items across {table_count} tables");
    }

    let mut table = Table::new(80, 2, 468.0);
    table.rows[0].props.header = true;
    let output = render(&table_doc([table]));
    assert!(output.pages.len() >= 2);
    assert!(output.pages.iter().all(|page| page.items.iter().any(|item| matches!(item, Placed::Cell { row: 0, .. }))));
}

#[test]
fn excessive_grid_after_preserves_real_cells() {
    let mut table = Table::new(1, 2, 468.0);
    table.grid.clear();
    table.rows[0].props.grid_after = u32::MAX;
    assert!(table.cols() <= 2 + MAX_COLS, "{} columns", table.cols());
    let output = render(&table_doc([table]));
    assert!(output.pages[0].items.iter().any(|item| matches!(item, Placed::Cell { row: 0, cell: 1, .. })));
}

fn png(side: u32, transparent: bool) -> Vec<u8> {
    let bitmap = if transparent {
        let centre = f64::from(side) / 2.0;
        let radius_squared = centre * centre / 2.0;
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(side, side, |x, y| {
            let distance = (f64::from(x) + 0.5 - centre).powi(2) + (f64::from(y) + 0.5 - centre).powi(2);
            image::Rgba([0, 0, 0, if distance < radius_squared { 255 } else { 0 }])
        }))
    } else {
        image::DynamicImage::ImageRgb8(image::RgbImage::new(side, side))
    };
    skaf_docs_geom::picture::encode_format(&bitmap, image::ImageFormat::Png).unwrap()
}

fn allowance(remaining: u64) -> contour::Alphas {
    let mut alphas = contour::Alphas::default();
    alphas.decoded = contour::MAX_DECODED_PIXELS - remaining;
    alphas
}

#[test]
fn cropped_pictures_charge_their_decode_cost_once_each() {
    let first = png(64, true);
    let second = png(32, true);
    for alternate in [false, true] {
        let mut budget = contour::Alphas::default();
        for index in 0..300 {
            let offset = index as f32 / 1000.0;
            let top = if alternate { 0.0 } else { offset };
            assert!(budget.outline(&first, [offset, top, 0.0, 0.0]).is_ok_and(|outline| outline.is_some()), "{index}");
            if alternate {
                assert!(budget.outline(&second, [0.0, offset, 0.0, 0.0]).is_ok_and(|outline| outline.is_some()), "{index}");
            }
        }
        assert_eq!(budget.decoded, 64 * 64 + u64::from(alternate) * 32 * 32);
        let crop = [0.1, 0.0, 0.2, 0.0];
        let expected = contour::Alphas::default().outline(&first, crop);
        assert_eq!(budget.outline(&first, crop), expected);
    }
}

#[test]
fn decode_allowance_handles_large_small_and_opaque_images() {
    let large = png(64, true);
    let small = png(32, true);
    let opaque = png(64, false);
    let mut nearly_spent = allowance(64 * 64 - 1);
    assert_eq!(nearly_spent.outline(&large, [0.0; 4]), Err(contour::OverBudget));
    assert!(nearly_spent.outline(&small, [0.0; 4]).is_ok_and(|outline| outline.is_some()));
    assert!(nearly_spent.decoded <= contour::MAX_DECODED_PIXELS);
    for _ in 0..10 {
        assert_eq!(nearly_spent.outline(&large, [0.0; 4]), Err(contour::OverBudget));
        nearly_spent.outline(&small, [0.0; 4]).unwrap();
    }
    assert!(nearly_spent.decoded <= contour::MAX_DECODED_PIXELS);

    let mut exact = allowance(64 * 64);
    for _ in 0..3 {
        assert_eq!(exact.outline(&opaque, [0.0; 4]), Ok(None));
    }
    assert!(exact.outline(&large, [0.0; 4]).is_ok_and(|outline| outline.is_some()));
    assert_eq!(exact.decoded, contour::MAX_DECODED_PIXELS);
}

struct Picture {
    bytes: Arc<Vec<u8>>,
    id: &'static str,
}

impl Picture {
    fn new(id: &'static str, bytes: Vec<u8>) -> Self {
        Self { bytes: Arc::new(bytes), id }
    }

    fn key(&self) -> (String, usize, usize, [u32; 4]) {
        (self.id.to_owned(), Arc::as_ptr(&self.bytes) as usize, self.bytes.len(), [0; 4])
    }

    fn has_outline(&self, cache: &mut Outlines, budget: &mut contour::Alphas) -> bool {
        picture_outline(cache, budget, self.key(), &self.bytes, [0.0; 4]).is_some()
    }
}

#[test]
fn outline_entries_are_weak_and_exhausted_passes_leave_no_negative_entry() {
    let picture = Picture::new("disc", png(64, true));
    let mut cache = Outlines::new();
    assert!(!picture.has_outline(&mut cache, &mut allowance(0)));
    assert!(cache.is_empty());
    assert!(picture.has_outline(&mut cache, &mut contour::Alphas::default()));
    let (weak, outline, _) = cache.get(&picture.key()).unwrap();
    assert!(outline.is_some());
    assert!(std::ptr::eq(weak.as_ptr(), Arc::as_ptr(&picture.bytes)));
    assert_eq!(Arc::strong_count(&picture.bytes), 1);
    assert_eq!(Arc::weak_count(&picture.bytes), 1);
    drop(picture);
    assert!(weak.upgrade().is_none());
}

fn broken_png(side: u32) -> Vec<u8> {
    fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], contents: &[u8]) {
        const POLYNOMIAL: u32 = 0xEDB8_8320;
        let checksum = kind
            .iter()
            .chain(contents)
            .fold(u32::MAX, |state, &byte| (0..8).fold(state ^ u32::from(byte), |value, _| (value >> 1) ^ (POLYNOMIAL * (value & 1))));
        png.extend((contents.len() as u32).to_be_bytes());
        png.extend(kind);
        png.extend(contents);
        png.extend((!checksum).to_be_bytes());
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut dimensions = Vec::new();
    dimensions.extend(side.to_be_bytes());
    dimensions.extend(side.to_be_bytes());
    dimensions.extend([8, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &dimensions);
    chunk(&mut png, b"IDAT", &[0x78, 0x9c, 1, 2, 3, 4]);
    png
}

#[test]
fn cached_outlines_and_failed_decodes_consume_the_same_budget_on_every_pass() {
    for (first, cost, expected) in
        [(Picture::new("disc", png(64, true)), 64 * 64, [true, false]), (Picture::new("broken", broken_png(8000)), 8000 * 8000, [false, false])]
    {
        let second = Picture::new("second", png(64, true));
        let pass = |cache: &mut Outlines| {
            let mut remaining = allowance(cost);
            let outcome = [&first, &second].map(|picture| picture.has_outline(cache, &mut remaining));
            (outcome, remaining.decoded)
        };
        let mut cold = Outlines::new();
        let baseline = pass(&mut cold);
        assert_eq!(baseline, (expected, contour::MAX_DECODED_PIXELS));
        assert_eq!(cold.get(&first.key()).map(|entry| entry.2), Some(cost));

        let mut warm = Outlines::new();
        let mut unconstrained = contour::Alphas::default();
        assert_eq!(first.has_outline(&mut warm, &mut unconstrained), expected[0]);
        assert!(second.has_outline(&mut warm, &mut unconstrained));
        assert_eq!(warm.len(), 2);
        for _ in 0..2 {
            assert_eq!(pass(&mut warm), baseline);
        }
    }
}

fn rule() -> Placed {
    Placed::Rule { x0: 0.0, y0: 0.0, x1: 1.0, y1: 0.0, border: Default::default() }
}

fn clip(items: Vec<Placed>) -> Placed {
    Placed::Clip { rect: Rect::new(0.0, 0.0, 10.0, 10.0), spin: Default::default(), items }
}

#[test]
fn repeat_cost_counts_every_descendant_and_stops_at_the_limit() {
    let hundred = |count| clip((0..count).map(|_| rule()).collect());
    let twenty_deep = (0..20).fold(hundred(1000), |item, _| clip(vec![item]));
    for (fixture, cap, expected) in [
        (rule(), usize::MAX, 1),
        (hundred(1000), usize::MAX, 1001),
        (clip(vec![clip(vec![rule(), rule()]), rule()]), usize::MAX, 5),
        (twenty_deep.clone(), usize::MAX, 1021),
        (twenty_deep, 10, 11),
    ] {
        assert_eq!(placed_cost(&fixture, cap), expected);
    }

    let deep = (0..100_000).fold(rule(), |item, _| clip(vec![item]));
    let limited = placed_cost(&deep, 50);
    let full = placed_cost(&deep, usize::MAX);
    // Take each child out before dropping its parent to avoid recursive drop on the test thread.
    let mut pending = vec![deep];
    while let Some(mut item) = pending.pop() {
        if let Placed::Clip { items, .. } = &mut item {
            pending.append(items);
        }
    }
    assert_eq!(limited, 51);
    assert_eq!(full, 100_001);
}

#[test]
fn linked_box_budget_counts_group_members_and_lines_inside_clips() {
    let base = clip((0..100).map(|_| rule()).collect());
    let deep = (0..12).fold(base, |item, _| clip(vec![item, rule()]));
    assert_eq!(textbox::flow_work(&[rule(), deep]), 126);

    let laid = render(&Document::from_text(&"Seven ships pass at dawn. ".repeat(200)));
    let (lines, count) = all_items(&laid)
        .find_map(|item| match item {
            Placed::Lines { l0, l1, .. } => Some((item.clone(), l1 - l0)),
            _ => None,
        })
        .unwrap();
    assert!(count > 1);
    assert_eq!(textbox::flow_work(&[clip(vec![lines])]), 1 + count);
}

#[test]
fn repeated_drawing_canvas_respects_header_budget() {
    const SIDE: f32 = 40.0;
    const TILES: usize = 800;
    let children = (0..TILES)
        .map(|tile| {
            let side = SIDE / 10.0;
            GroupChild {
                x: 1.0 + (tile % 8) as f32 * side,
                y: 1.0 + (tile % 7) as f32 * side,
                obj: InlineObject::Shape {
                    kind: ShapeKind::Rectangle,
                    w: side,
                    h: side,
                    fill: None,
                    stroke: None,
                    stroke_width: 0.0,
                    story: None,
                    float: Float::default(),
                    effects: Default::default(),
                    freeform: None,
                    extra: Default::default(),
                },
            }
        })
        .collect();
    let canvas = InlineObject::Group {
        children,
        canvas: Some(CanvasStyle { fill: None, stroke: None, stroke_width: 0.0 }),
        w: SIDE,
        h: SIDE,
        ch_w: SIDE,
        ch_h: SIDE,
        float: Float { x: 5.0, y: 5.0, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, wrap: Wrap::InFrontOfText, ..Float::default() },
    };
    let mut heading = Paragraph::new();
    heading.insert_object(0, canvas, &CharProps::default()).unwrap();
    let doc = table_doc([tall_table(2001, 60.0, vec![para_block(heading)])]);
    let laid = render(&doc);
    assert!(laid.pages.len() >= 1000);
    fn descend(item: &Placed) -> usize {
        match item {
            Placed::Clip { items, .. } => 1 + items.iter().map(descend).sum::<usize>(),
            _ => 1,
        }
    }
    let count: usize = all_items(&laid).map(descend).sum();
    assert!(count <= MAX_HEADER_ITEMS + 2000 + 50 * laid.pages.len(), "{count}");
    assert!(count > 100_000, "early pages still repeat the drawing canvas: {count}");
}

#[test]
fn column_balancing_returns_the_budget_from_discarded_attempts() {
    let repeat_table = |rows| {
        let mut table = Table::new(rows, 1, 200.0);
        table.rows[0].props.header = true;
        table
    };
    let mut columns = Document::from_text("Before\nEnd of the section\nAfter the break");
    let mut section = SectionProps::default();
    section.columns.count = 2;
    columns.para_mut(StoryRef::Body, &Path::top(1)).unwrap().section = Some(Box::new(section));
    columns.last_section.start = SectionStart::Continuous;
    columns.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(repeat_table(120))).unwrap();
    let natural = header_cells(&render(&columns));
    assert!(natural >= 3);

    let plain = table_doc([repeat_table(80)]);
    let cost = (1..=200)
        .find(|&candidate| {
            let _limit = Limit::set(&headers::HEADER_ITEMS_CAP, candidate);
            header_cells(&render(&plain)) >= 2
        })
        .unwrap();
    let _limit = Limit::set(&headers::HEADER_ITEMS_CAP, (natural - 1) * cost);
    assert_eq!(header_cells(&render(&columns)), natural);
}
