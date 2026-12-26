//! Check body table placement against drawing outlines, painted borders, and page boundaries.
use super::lay;
use crate::{Arc, Block, DocLayout, Document, Path, Placed, Rect, StoryRef};
use skaf_docs_model::{
    Paragraph, PartKind, Table,
    para::{Anchor, Float, InlineObject, LINE_BREAK, ShapeKind, Wrap, WrapText},
    para_block,
    props::{Align, Border, BorderStyle, Borders, HeightRule, LineSpacing, Rgb, TableFloat, VMerge},
    wrap::WrapPolygon,
};

const TOL: f32 = 0.011;
const INK: Rgb = Rgb(94, 25, 207);
const SHADE: Rgb = Rgb(218, 78, 129);

fn paragraph(contents: &str) -> Arc<Block> {
    let mut line = Paragraph::with_text(contents, Default::default());
    line.props.space_before = Some(0.);
    line.props.space_after = Some(0.);
    line.props.line_spacing = Some(LineSpacing::fixed(14.));
    para_block(line)
}

fn frame() -> Document {
    let mut doc = Document::new();
    let section = &mut doc.last_section;
    (section.page_w, section.page_h) = (612., 792.);
    (section.margin_left, section.margin_right) = (36., 36.);
    (section.margin_top, section.margin_bottom) = (36., 113.4);
    doc.body = vec![paragraph("Start"), paragraph("After the schedule")];
    doc
}

fn symbol(size: (f32, f32), float: Float, story: Option<u32>) -> InlineObject {
    let (w, h) = size;
    if let Some(story) = story {
        return InlineObject::Shape {
            float,
            story: Some(story),
            w,
            h,
            kind: ShapeKind::TextBox,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        };
    }
    InlineObject::Image { w, h, float, media: "synthetic-layout-shape".into(), alt: String::new(), crop: [0.; 4], fx: Default::default(), ole: None }
}

fn add(doc: &mut Document, anchor: usize, size: (f32, f32), float: Float, shape: bool) {
    let story = shape.then(|| doc.add_part(PartKind::TextBox, vec![paragraph("Caption")]));
    doc.insert_object(&skaf_docs_model::Pos::body(anchor, 0), symbol(size, float, story), &Default::default()).unwrap();
}

fn obstacle(wrap: Wrap, x: f32, y: f32, gap: f32) -> Float {
    Float { h_rel: Anchor::Margin, v_rel: Anchor::Margin, wrap, x, y, dist: gap, ..Default::default() }
}

fn grid(rows: usize, columns: usize, width: f32, points: Option<f32>) -> Table {
    let mut result = Table::new(rows, columns, width);
    result.props.fixed = true;
    result.props.width = Some(width);
    result.props.style = None;
    for row in &mut result.rows {
        if let Some(height) = points {
            row.props.height_rule = HeightRule::Exact;
            row.props.height = Some(height);
        }
        for cell in &mut row.cells {
            cell.blocks = vec![paragraph("Data")];
        }
    }
    result
}

fn attach(doc: &mut Document, table: Table) {
    doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
}

fn rects(doc: &DocLayout, page: usize, table: u32) -> Vec<(usize, Rect)> {
    doc.pages[page]
        .items
        .iter()
        .filter_map(|piece| {
            if let Placed::Cell { story: StoryRef::Body, table: path, row, rect, .. } = piece
                && path.0 == [table]
            {
                Some((*row, *rect))
            } else {
                None
            }
        })
        .collect()
}

fn drawings(doc: &DocLayout, page: usize) -> impl Iterator<Item = Rect> + '_ {
    doc.pages[page].items.iter().filter_map(|piece| match piece {
        Placed::Image { rect, .. } | Placed::Object { rect, text_box: Some(_), .. } => Some(*rect),
        _ => None,
    })
}

fn position(doc: &DocLayout, index: u32) -> (usize, f32, f32) {
    let target = Path::top(index as usize);
    for (number, page) in doc.pages.iter().enumerate() {
        for entry in &page.items {
            let Placed::Lines { story, path, x, y, para, l0, .. } = entry else { continue };
            if *story == StoryRef::Body && *path == target {
                let first_line = &para.lines[*l0];
                return (number, first_line.left + x, *y);
            }
        }
    }
    panic!("missing top-level paragraph {index}")
}

fn paths(doc: &DocLayout, page: usize, path: &[u32]) -> Vec<(std::ops::Range<usize>, (f32, f32))> {
    doc.pages[page]
        .items
        .iter()
        .filter_map(|piece| match piece {
            Placed::Lines { path: p, l0, l1, .. } if p.0 == path => Some((*l0..*l1, piece.vertical_span())),
            _ => None,
        })
        .collect()
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < TOL, "{a} vs {b}");
}

#[test]
fn side_room_requires_width_and_wrap_permission() {
    for (wrap, wrap_text, width, text_frame, fits) in [
        (Wrap::Square, WrapText::BothSides, 144., false, true),
        (Wrap::Square, WrapText::BothSides, 144., true, true),
        (Wrap::Square, WrapText::BothSides, 360., false, false),
        (Wrap::Square, WrapText::Left, 144., false, false),
        (Wrap::TopAndBottom, WrapText::BothSides, 144., false, false),
    ] {
        let mut doc = frame();
        let placement = Float { wrap_text, ..obstacle(wrap, 0., 0., 6.) };
        add(&mut doc, 0, (204., if fits { 640. } else { 250. }), placement, text_frame);
        let controls = position(&lay(&doc), 1);
        attach(&mut doc, grid(1, 1, width, None));
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 1);
        let image = drawings(&view, 0).next().unwrap();
        let cell = rects(&view, 0, 1)[0].1;
        let (page, x, y) = position(&view, 2);
        assert_eq!(page, 0);
        assert!(y >= cell.bottom() - TOL);
        if fits {
            assert!(cell.x >= image.right() + 6. - TOL && cell.right() <= view.pages[0].body.right() + TOL);
            assert!(y < image.bottom() && y > controls.2);
            close(x, controls.1);
        } else {
            assert!(cell.y >= image.bottom() - TOL);
        }
    }
}

#[test]
fn windows_between_contour_steps_hold_whole_rows() {
    for (wrap, step) in [(Wrap::Tight, false), (Wrap::Tight, true), (Wrap::Through, true)] {
        let mut outline = vec![(0., 0.), (0.5, 0.), (0.5, 0.33), (1., 0.33)];
        if step {
            outline.extend([(1., 0.53), (0.5, 0.53), (0.5, 1.)]);
        } else {
            outline.push((1., 1.));
        }
        outline.push((0., 1.));
        let mut doc = frame();
        let placement =
            Float { wrap_polygon: WrapPolygon::from_unit(true, &outline).map(Arc::new), dist_top: 3., dist_bottom: 4., ..obstacle(wrap, 0., 0., 6.) };
        add(&mut doc, 0, (204., 640.), placement, false);
        let count = if step { 20 } else { 1 };
        attach(&mut doc, grid(count, 1, 400., Some(20.)));
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 1);
        let rows = rects(&view, 0, 1);
        let image = drawings(&view, 0).next().unwrap();
        let slit = (image.y + image.h * 0.33 - 3., image.y + image.h * 0.53 + 4.);
        assert!(rows.iter().map(|r| r.0).eq(0..count));
        assert!(rows.iter().filter(|r| r.1.bottom() <= slit.0 + TOL).count() >= if step { 8 } else { 1 });
        assert!(rows.iter().all(|(_, r)| r.bottom() <= slit.0 + TOL || step && r.y >= slit.1 - TOL));
        for (_, r) in &rows {
            assert!(r.x < image.right() && r.x >= image.x + image.w / 2. + 6. - TOL);
            assert!(r.right() <= view.pages[0].body.right() + TOL);
        }
        let last = rows.last().unwrap().1;
        assert!(last.bottom() < image.bottom() && position(&view, 2).2 >= last.bottom() - TOL);
    }
}

#[test]
fn split_rows_headers_and_column_breaks_take_the_new_origin() {
    for variant in 0..3 {
        let mut doc = frame();
        let within_page = variant == 2;
        let split_text = variant == 1;
        let repeat = variant == 0;
        doc.last_section.columns.count = if within_page { 2 } else { 1 };
        add(&mut doc, 0, (if within_page { 72. } else { 204. }, 640.), obstacle(Wrap::Square, 0., 0., 6.), false);
        let mut table = grid(if split_text { 1 } else { 18 }, 1, 150., (!split_text).then_some(55.));
        table.rows[0].props.header = repeat;
        if split_text {
            let text = std::iter::repeat_n("Block line", 56).collect::<Vec<_>>().join(&LINE_BREAK.to_string());
            table.rows[0].cells[0].blocks = vec![paragraph(&text)];
        } else if repeat {
            if let Block::Text(line) = Arc::make_mut(&mut table.rows[10].cells[0].blocks[0]) {
                line.props.keep_next = Some(true);
            }
        }
        attach(&mut doc, table);
        let view = lay(&doc);
        let image = drawings(&view, 0).next().unwrap();
        let first = rects(&view, 0, 1);
        if within_page {
            assert_eq!(view.pages.len(), 1);
            assert!(first.iter().map(|r| r.0).eq(0..18));
            let sheet = &view.pages[0];
            let edge = sheet.body.x + sheet.body.w / 2.;
            let (left, right) = first.split_at(first.iter().position(|(_, r)| r.x > edge).unwrap());
            assert!(left.iter().all(|(_, r)| r.x >= image.right() - TOL && r.right() < edge));
            close(right[0].1.y, sheet.body.y);
            assert!(right[0].1.y < left.last().unwrap().1.bottom());
            assert!(right.iter().all(|(_, r)| r.x == right[0].1.x && r.right() <= sheet.body.right() + TOL));
            let (_, x, y) = position(&view, 2);
            assert!(x > edge && y >= right.last().unwrap().1.bottom() - TOL);
            continue;
        }
        assert_eq!(view.pages.len(), 2);
        let next = rects(&view, 1, 1);
        assert!(first[0].1.x >= image.right() + 6. - TOL && next[0].1.x < image.right());
        if repeat {
            assert_eq!((first.last().unwrap().0, next[0].0, next[1].0, next[2].0), (9, 0, 10, 11));
        } else {
            assert_eq!((first[0].0, next[0].0), (0, 0));
            assert!(paths(&view, 0, &[1, 0, 0, 0]).iter().chain(&paths(&view, 1, &[1, 0, 0, 0])).flat_map(|(range, _)| range.clone()).eq(0..56));
        }
        for rows in [&first, &next] {
            assert!(rows.iter().all(|row| (row.1.x - rows[0].1.x).abs() < TOL));
        }
        let (page, _, y) = position(&view, 2);
        assert_eq!(page, 1);
        assert!(y >= next.last().unwrap().1.bottom() - TOL);
    }
}

#[test]
fn earlier_rows_stay_in_front_of_late_wrap() {
    for repeat in [false, true] {
        let mut doc = frame();
        add(&mut doc, 0, (204., 238.), obstacle(Wrap::Square, 0., 400., 6.), false);
        let mut table = grid(30, 1, doc.last_section.text_width(), Some(20.));
        table.rows[0].props.header = repeat;
        attach(&mut doc, table);
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 2);
        let image = drawings(&view, 0).next().unwrap();
        let first = rects(&view, 0, 1);
        let next = rects(&view, 1, 1);
        assert!(first.len() >= 15 && first.last().unwrap().1.bottom() <= image.y + TOL);
        assert!(image.y - first.last().unwrap().1.bottom() < 21.);
        if repeat {
            assert_eq!(next[0].0, 0);
        }
        assert!(first.iter().chain(next.iter().skip(usize::from(repeat))).map(|row| row.0).eq(0..30));
        assert!(position(&view, 2).2 >= next.last().unwrap().1.bottom() - TOL);
    }
}

#[test]
fn a_later_paragraph_cannot_move_an_earlier_table_fragment() {
    for (filler, header, height, y) in [(0, false, 60., -10.), (0, false, 220., -40.), (42, true, 220., -40.), (42, false, 60., -40.)] {
        let build = |drawing| {
            let mut doc = frame();
            doc.body = (0..=filler).map(|_| paragraph("Before")).collect();
            let index = doc.body.len();
            doc.body.push(paragraph("Anchor"));
            if drawing {
                add(&mut doc, index, (120., height), Float { v_rel: Anchor::Paragraph, ..obstacle(Wrap::Square, 0., y, 6.) }, false);
            }
            let mut table = grid(3, 1, doc.last_section.text_width(), Some(20.));
            table.rows[0].props.header = header;
            doc.insert_block(StoryRef::Body, &Path::top(index), Block::Grid(table)).unwrap();
            lay(&doc)
        };
        let (base, with) = (build(false), build(true));
        assert_eq!(base.pages.len(), with.pages.len());
        if filler == 0 {
            assert_eq!(with.pages.len(), 1);
        }
        for (page, sheet) in with.pages.iter().enumerate() {
            assert!(!sheet.items.is_empty());
            assert_eq!(rects(&base, page, filler as u32 + 1), rects(&with, page, filler as u32 + 1));
        }
    }
}

#[test]
fn a_footer_obstacle_uses_part_of_the_available_side_room() {
    let mut doc = frame();
    add(&mut doc, 0, (204., 640.), obstacle(Wrap::Square, 0., 0., 6.), false);
    let mut footer_table = grid(1, 1, 75., Some(120.));
    footer_table.props.float = Some(TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Page, x: 260., y: 36., ..Default::default() });
    let footer = doc.add_part(PartKind::Footer, vec![paragraph("Below"), Arc::new(Block::Grid(footer_table))]);
    doc.last_section.footers.default = Some(footer);
    attach(&mut doc, grid(1, 1, 150., None));
    let view = lay(&doc);
    assert_eq!(view.pages.len(), 1);
    let blocker = view.pages[0]
        .footer
        .iter()
        .find_map(|p| match p {
            Placed::Cell { story: StoryRef(Some(id)), rect, .. } if *id == footer => Some(*rect),
            _ => None,
        })
        .unwrap();
    let cell = rects(&view, 0, 1)[0].1;
    let start = drawings(&view, 0).next().unwrap().right() + 6.;
    assert!(start < blocker.x && blocker.x < start + cell.w);
    assert!(blocker.y < cell.bottom() && blocker.bottom() > cell.y);
    assert!(cell.x >= blocker.right() - TOL && cell.right() <= view.pages[0].body.right() + TOL);
    assert!(position(&view, 2).2 >= cell.bottom() - TOL);
}

fn restart_row(table: &mut Table, first: usize, last: usize) {
    for (index, row) in table.rows.iter_mut().enumerate().take(last + 1).skip(first) {
        row.cells[0].props.vmerge = if index == first { VMerge::Restart } else { VMerge::Continue };
    }
}

fn assert_split_fill(sheet: &[Placed], image: Rect) {
    let sides = sheet
        .iter()
        .filter_map(|item| match item {
            Placed::Fill { rect, color: SHADE } if rect.h > TOL => {
                let above = rect.bottom() <= image.y + TOL;
                let below = rect.y >= image.bottom() - TOL;
                assert!(above || below, "fill intersects drawing: {rect:?}");
                Some((above, below))
            }
            _ => None,
        })
        .fold((false, false), |(a, b), (before, after)| (a || before, b || after));
    assert_eq!(sides, (true, true));
}

#[test]
fn a_gap_within_a_page_keeps_row_order_and_splits_merge_shading() {
    for merged in [false, true] {
        let mut doc = frame();
        if merged {
            add(&mut doc, 0, (204., 96.), obstacle(Wrap::Square, 0., 105., 6.), false);
        } else {
            add(&mut doc, 0, (204., 96.), obstacle(Wrap::BehindText, 0., 0., 6.), false);
        }
        let mut table = grid(10, if merged { 2 } else { 1 }, doc.last_section.text_width(), Some(20.));
        if merged {
            restart_row(&mut table, 2, 7);
            table.rows[2].cells[0].props.shading = Some(SHADE);
        } else {
            table.rows[0].props.header = true;
            if let Block::Text(line) = Arc::make_mut(&mut table.rows[7].cells[0].blocks[0]) {
                line.props.keep_next = Some(true);
            }
        }
        attach(&mut doc, table);
        if !merged {
            let control = lay(&doc);
            let top = rects(&control, 0, 1)[7].1.bottom() + 1. - doc.last_section.margin_top;
            let para = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
            if let InlineObject::Image { float, .. } = &mut para.objects[0] {
                float.y = top;
                float.wrap = Wrap::Square;
            }
        }
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 1);
        let image = drawings(&view, 0).next().unwrap();
        if merged {
            assert_split_fill(&view.pages[0].items, image);
        } else {
            let rows = rects(&view, 0, 1);
            assert!(rows.iter().map(|row| row.0).eq(0..10));
            assert!(rows[6].1.bottom() <= image.y + TOL && rows[7].1.y >= image.bottom() - TOL);
            close(rows[7].1.bottom(), rows[8].1.y);
            assert!(rows.iter().all(|r| (r.1.x - rows[0].1.x).abs() < TOL));
            assert!(position(&view, 2).2 >= rows[9].1.bottom() - TOL);
        }
    }
}

struct Cover {
    doc: Document,
    table: Table,
}

impl Cover {
    fn new(right_wrap: Wrap, right_height: f32, lines: usize, header: bool, start: usize) -> Self {
        let mut doc = frame();
        add(&mut doc, 0, (204., 640.), obstacle(Wrap::Square, 0., 0., 0.), false);
        add(&mut doc, 0, (336., right_height), obstacle(right_wrap, 204., 114., 0.), false);
        let mut table = grid(11, 1, 150., Some(20.));
        table.rows[0].props.header = header;
        restart_row(&mut table, start, 9);
        let content = (0..lines).map(|i| format!("Item {i}")).collect::<Vec<_>>().join(&LINE_BREAK.to_string());
        table.rows[start].cells[0].blocks = vec![paragraph(&content)];
        Self { doc, table }
    }

    fn layout(mut self) -> DocLayout {
        attach(&mut self.doc, self.table);
        lay(&self.doc)
    }
}

fn right_shape(view: &DocLayout) -> Rect {
    drawings(view, 0).find(|r| r.x > 200.).unwrap()
}

#[test]
fn merged_text_uses_the_first_fragment_that_can_hold_it() {
    for (blocking, height, count, header) in
        [(true, 100., 8, false), (true, 100., 2, false), (false, 100., 8, false), (true, 507., 10, false), (true, 507., 10, true)]
    {
        let wrap = if blocking { Wrap::Square } else { Wrap::BehindText };
        let view = Cover::new(wrap, height, count, header, 2).layout();
        let long = height > 200.;
        assert_eq!(view.pages.len(), 1 + usize::from(long));
        let image = right_shape(&view);
        let first = rects(&view, 0, 1);
        assert!(first[1].1.bottom() <= image.y + TOL);
        let target = usize::from(long);
        let content = paths(&view, target, &[1, 2, 0, 0]);
        assert!(content.iter().flat_map(|(lines, _)| lines.clone()).eq(0..count));
        if long {
            assert!(first.iter().map(|r| r.0).eq(0..2));
            assert!(paths(&view, 0, &[1, 2, 0, 0]).is_empty());
            assert!((20. ..40.).contains(&(view.pages[0].body.bottom() - image.bottom())));
            let rows = rects(&view, 1, 1);
            assert!(rows.iter().map(|r| r.0).eq(header.then_some(0).into_iter().chain(2..11)));
            assert!(content.iter().all(|(_, (top, end))| *top >= view.pages[1].body.y - TOL && *end <= view.pages[1].body.bottom() + TOL));
            let (page, _, y) = position(&view, 2);
            assert_eq!(page, 1);
            assert!(y >= rows.last().unwrap().1.bottom() - TOL);
        } else {
            assert!(first.iter().map(|r| r.0).eq(0..11));
            if blocking {
                assert!(content.iter().all(|(_, (top, end))| *end <= image.y + TOL || *top >= image.bottom() - TOL));
                assert!(first.last().unwrap().1.y >= image.bottom() - TOL);
            }
            assert_eq!(first[2].1.y >= image.bottom() - TOL, blocking && count > 2);
        }
    }
}

#[test]
fn first_header_respects_the_body_rows_actual_required_space() {
    let modern = skaf_docs_model::COMPAT_MODE_CURRENT;
    for (mode, size, merged, automatic, page_index) in [
        (modern, 100., true, false, 0),
        (modern, 507., true, false, 1),
        (14, 507., true, false, 1),
        (modern, 100., false, false, 0),
        (modern, 507., false, false, 1),
        (14, 507., false, false, 1),
        (modern, 507., false, true, 0),
    ] {
        let lines = if merged { 10 } else { 6 };
        let mut cover = Cover::new(Wrap::Square, size, lines, true, 1);
        cover.doc.settings.compat_mode = Some(mode);
        if !merged {
            for row in &mut cover.table.rows {
                row.cells[0].props.vmerge = VMerge::None;
            }
            let props = &mut cover.table.rows[1].props;
            props.height_rule = if automatic { HeightRule::Auto } else { HeightRule::Exact };
            props.height = (!automatic).then_some(100.);
        }
        let view = cover.layout();
        let obstacle = right_shape(&view);
        let first = rects(&view, 0, 1);
        if automatic {
            assert!(first.iter().map(|row| row.0).eq([0, 1]));
            assert!((28. ..84.).contains(&(obstacle.y - first[0].1.bottom())));
            assert!(first[1].1.bottom() <= obstacle.y + TOL);
            assert!((1..view.pages.len()).any(|n| !paths(&view, n, &[1, 1, 0, 0]).is_empty()));
            continue;
        }
        if page_index == 1 {
            assert!(first.iter().map(|row| row.0).eq((mode == 14).then_some(0)));
            assert!(paths(&view, 0, &[1, 1, 0, 0]).is_empty());
        }
        let rows = rects(&view, page_index, 1);
        assert_eq!((rows[0].0, rows[1].0), (0, 1));
        close(rows[0].1.bottom(), rows[1].1.y);
        if page_index == 0 {
            assert!(rows[0].1.y >= obstacle.bottom() - TOL && rows.iter().filter(|row| row.0 == 0).count() == 1);
        }
        if merged {
            assert_eq!(view.pages.len(), page_index + 1);
            assert!(rows.iter().map(|row| row.0).eq(0..11));
            let visible = paths(&view, page_index, &[1, 1, 0, 0]);
            assert!(visible.iter().flat_map(|entry| entry.0.clone()).eq(0..lines));
            assert!(visible.iter().all(|(_, (y, end))| *y >= rows[0].1.bottom() - TOL && *end <= view.pages[page_index].body.bottom() + TOL));
        } else {
            close(rows[1].1.h, 100.);
        }
    }
}

#[test]
fn painted_outer_strokes_consume_side_room() {
    let border = {
        let mut edges = Borders::default();
        edges.outer[3] = Some(Border::single(6.));
        edges.outer[1] = Some(Border::single(8.));
        edges
    };
    for far_side in [false, true] {
        for wrap in [Wrap::Square, Wrap::BehindText] {
            let mut doc = frame();
            add(&mut doc, 0, (204., 640.), obstacle(wrap, if far_side { 336. } else { 0. }, 0., 0.), false);
            let mut table = grid(1, 1, 150., None);
            table.props.align = far_side.then_some(Align::Right);
            table.props.borders = Some(border);
            attach(&mut doc, table);
            let view = lay(&doc);
            assert_eq!(view.pages.len(), 1);
            let (start, end) = view.pages[0].items.iter().fold((f32::MAX, f32::MIN), |(lo, hi), item| {
                if let Placed::Rule { x0, x1, border, .. } = item
                    && x0 == x1
                {
                    (lo.min(x0 - border.metrics.width / 2.), hi.max(x0 + border.metrics.width / 2.))
                } else {
                    (lo, hi)
                }
            });
            let image = drawings(&view, 0).next().unwrap();
            let cell = rects(&view, 0, 1)[0].1;
            let body = view.pages[0].body;
            assert!(cell.y < image.bottom());
            match (wrap, far_side) {
                (Wrap::Square, true) => {
                    close(end, image.x);
                    assert!(start >= body.x - TOL);
                }
                (Wrap::Square, false) => {
                    close(start, image.right());
                    assert!(end <= body.right() + TOL);
                }
                (_, true) => close(cell.right(), body.right()),
                (_, false) => close(start, body.x),
            }
        }
    }
    let mut doc = frame();
    add(&mut doc, 0, (204., 240.), obstacle(Wrap::Square, 0., 0., 0.), false);
    let mut table = grid(1, 1, 336., None);
    table.props.borders = Some(border);
    attach(&mut doc, table);
    let view = lay(&doc);
    let cell = rects(&view, 0, 1)[0].1;
    let drawing = drawings(&view, 0).next().unwrap();
    close(drawing.right() + cell.w, view.pages[0].body.right());
    assert!(cell.y >= drawing.bottom() - TOL);
}

#[test]
fn horizontal_caps_touch_but_do_not_cross_drawing_edges() {
    for right in [false, true] {
        for top in [false, true] {
            for (style, cap) in [(BorderStyle::Single, 0.), (BorderStyle::Double, 0.), (BorderStyle::Dashed, 0.), (BorderStyle::Wave, 1.6)] {
                let mut doc = frame();
                add(&mut doc, 0, (204., 640.), obstacle(Wrap::Square, if right { 336. } else { 0. }, 0., 0.), false);
                let mut table = grid(1, 1, 150., None);
                let pen = Border { style, ..Border::single(4.) };
                table.props.borders = Some(Borders { outer: [top.then_some(pen), None, (!top).then_some(pen), None], ..Default::default() });
                table.props.align = right.then_some(Align::Right);
                attach(&mut doc, table);
                let view = lay(&doc);
                let image = drawings(&view, 0).next().unwrap();
                let (x0, x1, y) = view.pages[0]
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Placed::Rule { x0, x1, y0, y1, border } if y0 == y1 && x0 != x1 && border.style == style => {
                            Some((x0.min(*x1), x0.max(*x1), *y0))
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!((image.y..image.bottom()).contains(&y));
                if right {
                    close(x1 + cap, image.x);
                } else {
                    close(x0 - cap, image.right());
                }
            }
        }
    }
}

const PEN_WIDTH: f32 = 4.;
fn inset_table(height: f32) -> Vec<Arc<Block>> {
    let mut content = grid(1, 1, 95., Some(height));
    content.props.borders = Some(Borders::all(Border { color: Some(INK), style: BorderStyle::Double, ..Border::single(PEN_WIDTH) }));
    vec![Arc::new(Block::Grid(content)), paragraph("")]
}

fn ink_spans(items: &[Placed], obstacle: Rect) -> Vec<(f32, f32)> {
    items
        .iter()
        .filter_map(|item| {
            if let Placed::Rule { x0, x1, y0, y1, border } = item
                && border.color == Some(INK)
            {
                let extra = if (x1 - x0).abs() > TOL { 1.2 * PEN_WIDTH } else { 0. };
                (x0.min(*x1) < obstacle.right() && x0.max(*x1) > obstacle.x).then_some((y0.min(*y1) - extra, y0.max(*y1) + extra))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn nested_ink_influences_merge_placement_without_counting_shading_as_text() {
    for (height, defer) in [(24., false), (138., true)] {
        let mut cover = Cover::new(Wrap::Square, 100., 1, false, 2);
        cover.table.rows[2].cells[0].props.shading = Some(SHADE);
        cover.table.rows[2].cells[0].blocks = inset_table(height);
        let view = cover.layout();
        let image = right_shape(&view);
        assert_eq!(view.pages.len(), 1);
        let rows = rects(&view, 0, 1);
        assert!(rows.iter().map(|r| r.0).eq(0..11));
        assert!(rows.iter().all(|r| (r.1.x - rows[0].1.x).abs() < TOL));
        assert!(rows[1].1.bottom() <= image.y + TOL);
        assert_eq!(paths(&view, 0, &[1, 2, 0, 0, 0, 0, 0]).len(), 1);
        let paint = ink_spans(&view.pages[0].items, image);
        assert!(!paint.is_empty());
        if defer {
            assert!(rows[2].1.y >= image.bottom() - TOL);
            assert!(paint.iter().all(|&(top, _)| top >= image.bottom() - TOL));
        } else {
            assert!(rows[2].1.y < image.y);
            assert!(paint.iter().all(|&(_, end)| end <= image.y + TOL));
            assert_split_fill(&view.pages[0].items, image);
        }
    }
}

#[test]
fn first_row_clears_nested_outlines_when_wrapping_pushes_it_down() {
    for wrap in [Wrap::Square, Wrap::BehindText] {
        let mut doc = frame();
        add(&mut doc, 0, (204., 100.), obstacle(wrap, 0., 0., 0.), false);
        let mut table = grid(3, 1, doc.last_section.text_width(), Some(20.));
        restart_row(&mut table, 0, 1);
        table.rows[0].cells[0].blocks = inset_table(24.);
        attach(&mut doc, table);
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 1);
        let rows = rects(&view, 0, 1);
        assert!(rows.iter().map(|r| r.0).eq(0..3));
        let image = drawings(&view, 0).next().unwrap();
        let top = ink_spans(&view.pages[0].items, image).iter().map(|&(top, _)| top).reduce(f32::min).unwrap();
        if wrap == Wrap::Square {
            assert!(rows[0].1.y >= image.bottom() - TOL && top >= image.bottom() - TOL);
        } else {
            assert!(rows[0].1.y < image.bottom() - TOL && top < rows[0].1.y - TOL);
        }
    }
}
