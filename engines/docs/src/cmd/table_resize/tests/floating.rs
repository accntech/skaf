use super::*;
use skaf_docs_model::{Block, para::Anchor, props::TableFloat};

#[test]
fn mirrored_table_tracks_interior_start_corner_and_row_handles() {
    let mut s = scene(2, 3);
    run(&mut s, "table.rtl", json!({"value":true}));
    let original = table(&s).clone();
    let [first, middle, last] = [0, 1, 2].map(|c| cell(&mut s, 0, c));
    assert!(last.x < middle.x && middle.x < first.x);
    x_drag(&mut s, first.x, first, -30.);
    let new_first = cell(&mut s, 0, 0);
    near(new_first.x, first.x - 30., 1.);
    near(new_first.w, first.w + 30., 1.);
    near(cell(&mut s, 0, 1).w, middle.w - 30., 1.);
    near(cell(&mut s, 0, 2).x, last.x, 1.);
    near(new_first.right(), first.right(), 1.);
    assert!(table(&s).grid.iter().all(|width| *width >= MIN_COL));
    command(&mut s, "edit.undo");
    assert_eq!(table(&s), &original);

    x_drag(&mut s, first.right(), first, -40.);
    let new_first = cell(&mut s, 0, 0);
    near(new_first.right(), first.right() - 40., 1.);
    near(new_first.w, first.w - 40., 1.);
    near(cell(&mut s, 0, 2).x, last.x, 1.);
    command(&mut s, "edit.undo");

    let bottom = cell(&mut s, 1, 0).bottom();
    let handle = border_handle(last.x, first.right(), bottom, true);
    assert_eq!(edge(&mut s, handle), Some(Edge::Corner));
    resize(&mut s, handle, (-60., 0.), (false, false));
    assert!(cell(&mut s, 0, 2).x < last.x - 30.);
    near(cell(&mut s, 0, 0).right(), first.right(), 1.);
    command(&mut s, "edit.undo");

    resize(&mut s, (center(first).0, first.bottom() + 1.), (0., 20.), (false, false));
    near(cell(&mut s, 0, 0).h, first.h + 20., 0.1);
}

fn model(rtl: bool, x: f32, after_text: bool) -> Session {
    let mut doc = Document::from_text("Lead");
    doc.settings.mirror_margins = !rtl;
    let mut grid = Table::new(2, 3, 300.);
    grid.props.bidi_visual = rtl;
    grid.props.float = Some(TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, x, ..Default::default() });
    doc.body.insert(usize::from(after_text), std::sync::Arc::new(Block::Grid(grid)));
    Session::new(doc)
}

#[test]
fn floating_rtl_edge_and_corner_drags_keep_the_right_anchor() {
    let mut s = model(true, 100., false);
    let first = cell(&mut s, 0, 0);
    let left = cell(&mut s, 0, 2).x;
    let bottom = cell(&mut s, 1, 0).bottom();
    let handle = border_handle(left, first.right(), bottom, true);
    for start in [handle, (left, first.y + 5.)] {
        resize(&mut s, start, (-60., 0.), (false, false));
        assert!(cell(&mut s, 0, 2).x < left - 30.);
        near(cell(&mut s, 0, 0).right(), first.right(), 1.);
        command(&mut s, "edit.undo");
    }
}

#[test]
fn resizing_to_the_next_page_keeps_floating_anchor_or_offset() {
    for rtl in [true, false] {
        let offset = if rtl { 100. } else { 20. };
        let mut s = model(rtl, offset, true);
        let bottom = s.layout().pages[0].body.bottom();
        let adjust = bottom - 20. - cell(&mut s, 1, 0).bottom();
        edit(&mut s).props.float.as_mut().unwrap().y += adjust;
        s.touch();
        let (page, first) = drawn(&mut s, 1, 0);
        assert_eq!(page, 0);
        let last = cell(&mut s, 1, 2);
        let left = if rtl { last.x } else { first.x };
        let right = if rtl { first.right() } else { last.right() };
        let handle = border_handle(left, right, first.bottom(), rtl);
        resize(&mut s, handle, (if rtl { -60. } else { 0. }, 60.), (false, false));
        let (page, after) = drawn(&mut s, 1, 0);
        assert!(page > 0);
        if rtl {
            assert!(cell(&mut s, 1, 2).x < left - 30.);
            near(after.right(), right, 1.);
        } else {
            near(table(&s).props.float.unwrap().x, offset, 0.01);
        }
    }
}
