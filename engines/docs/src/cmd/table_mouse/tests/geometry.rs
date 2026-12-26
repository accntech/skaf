use super::*;
use crate::cmd::table_mouse::Axis;

fn grab_rect(s: &mut Session) -> Rect {
    handle(&table_resize::tables_on(&s.layout(), &s.doc, 0)[0])
}

fn fit(s: &mut Session, cell: Rect, x: f32) {
    press(s, "table.fitColumn", (x, middle(cell).1));
}

#[test]
fn table_edges_and_margin_targets_distinguish_editing_from_resize() {
    let mut s = sample(3, 3, false);
    let first = box_at(&mut s, 0, 0);
    let next = box_at(&mut s, 0, 1);
    let corner = box_at(&mut s, 1, 2);
    let second = box_at(&mut s, 1, 0);
    let handle = grab_rect(&mut s);
    for (location, expected) in [
        ((middle(next).0, first.y - 3.), Some(Spot::Select(Axis::Vertical, 1))),
        ((middle(next).0, first.y + 1.), Some(Spot::Select(Axis::Vertical, 1))),
        ((first.x - 10., middle(second).1), Some(Spot::Select(Axis::Horizontal, 1))),
        ((corner.x + 4.5, middle(corner).1), Some(Spot::Cell(1, 2))),
        ((second.x + 2., middle(second).1), Some(Spot::Cell(1, 0))),
        ((corner.x + 20., middle(corner).1), None),
        ((next.x, middle(first).1), None),
        ((next.x, first.y - 8.), Some(Spot::Insert(Axis::Vertical, 1))),
        ((first.x - 10., first.bottom()), Some(Spot::Insert(Axis::Horizontal, 1))),
        ((first.x - 10., first.y), Some(Spot::Insert(Axis::Horizontal, 0))),
        (middle(handle), Some(Spot::Handle)),
    ] {
        assert_eq!(hit(&mut s, location), expected, "{location:?}");
    }
    assert!(target_at(&s.layout(), &s.doc, StoryRef::part(7), 0, middle(next).0, first.y - 3., REACH).is_none());
}

#[test]
fn outer_margin_row_selection_mirrors_and_extends_in_rtl() {
    for rtl in [false, true] {
        let mut s = sample(3, 3, rtl);
        let rect = box_at(&mut s, 1, 0);
        let y = middle(rect).1;
        let layout = s.layout();
        let page = &layout.pages[0];
        let active = if rtl { page.w - 5. } else { 10. };
        let near = if rtl { page.body.right() + 30. } else { page.body.x - 35. };
        let opposite = if rtl { 10. } else { page.body.right() + 20. };
        assert_eq!(hit(&mut s, (active, y)), Some(Spot::Select(Axis::Horizontal, 1)));
        assert_eq!(hit(&mut s, (near, y)), Some(Spot::Select(Axis::Horizontal, 1)));
        assert_eq!(hit(&mut s, (opposite, y)), None);
        press(&mut s, "table.selectAt", (near, y));
        for (row, extent) in [(2, (1, 2)), (0, (0, 2))] {
            let y = middle(box_at(&mut s, row, 0)).1;
            issue(&mut s, "table.selectAt", json!({"page":0,"x":near,"y":y,"extend":true}));
            assert_eq!(span(&s).map(|value| value.0), Some(extent));
        }
    }
}

#[test]
fn row_bar_starts_at_flush_top_but_leaves_space_for_adjacent_text() {
    let mut doc = Document::from_text("Lead line");
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.space_after = Some(0.);
    doc.body.insert(1, Arc::new(Block::Grid(Table::new(2, 2, 410.))));
    let mut s = Session::new(doc);
    let first = box_at(&mut s, 0, 0);
    for y in [first.y + 0.30, middle(first).1] {
        assert_eq!(hit(&mut s, (10., y)), Some(Spot::Select(Axis::Horizontal, 0)));
    }

    let mut s = Session::new(Document::new());
    issue(&mut s, "layout.columns", json!({"count":2}));
    let lines = (0..36).map(|line| format!("Entry {line}\r")).collect::<String>();
    type_word(&mut s, &lines);
    add_grid(&mut s, 2, 2);
    let first = box_at(&mut s, 0, 0);
    let body = s.layout().pages[0].body;
    assert!(first.x > middle(body).0);
    assert_eq!(hit(&mut s, (10., middle(first).1)), None);

    let mut d = Document::from_text(&"Text wraps around the floating frame in a column. ".repeat(44));
    let mut grid = Table::new(3, 1, 150.);
    grid.props.float = Some(TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, x: 300., overlap: false, ..Default::default() });
    d.body.insert(0, Arc::new(Block::Grid(grid)));
    let mut s = Session::new(d);
    let first = box_at(&mut s, 0, 0);
    assert!(first.x > 300.);
    assert_eq!(hit(&mut s, (10., middle(first).1)), None);
}

#[test]
fn row_and_column_insertion_handles_insert_at_the_displayed_boundary() {
    let mut s = sample(2, 3, false);
    populate(&mut s, 2, 3);
    let first = box_at(&mut s, 0, 0);
    for (y, row) in [(first.bottom(), 1), (first.y, 0)] {
        press(&mut s, "table.insertAt", (first.x - 10., y));
        assert_eq!(grid(&s).rows.len(), 3);
        assert!(contents(&s, row, 0).is_empty());
        assert_eq!(contents(&s, row + 1, 0).text, label(row, 0));
        assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((row, row), (0, 2))));
        type_word(&mut s, "Entered");
        assert_eq!(contents(&s, row, 0).text, "Entered");
        perform(&mut s, "edit.undo");
        perform(&mut s, "edit.undo");
        assert_eq!(grid(&s).rows.len(), 2);
    }
    let original = grid(&s).grid.iter().sum();
    let between = box_at(&mut s, 0, 1);
    press(&mut s, "table.insertAt", (between.x, first.y - 8.));
    assert_eq!(grid(&s).cols(), 4);
    assert!(contents(&s, 0, 1).is_empty());
    assert_eq!(contents(&s, 0, 2).text, label(0, 1));
    close_number(grid(&s).grid.iter().sum(), original);
    assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((0, 1), (1, 1))));
    let last = box_at(&mut s, 0, 3);
    press(&mut s, "table.insertAt", (last.right(), last.y - 8.));
    assert_eq!(grid(&s).cols(), 5);
    assert!(contents(&s, 0, 4).is_empty());
    assert_eq!(contents(&s, 0, 3).text, label(0, 2));
    assert_eq!(span(&s).map(|value| value.1), Some((4, 4)));
}

#[test]
fn right_to_left_column_gestures_use_physical_edges_and_logical_indices() {
    let mut s = sample(2, 3, true);
    populate(&mut s, 2, 3);
    let boxes = [box_at(&mut s, 0, 0), box_at(&mut s, 0, 1), box_at(&mut s, 0, 2)];
    for index in [0, 2] {
        let cell = boxes[index];
        assert_eq!(hit(&mut s, (middle(cell).0, cell.y - 3.)), Some(Spot::Select(Axis::Vertical, index)));
    }
    press(&mut s, "table.selectAt", (middle(boxes[2]).0, boxes[2].y - 3.));
    assert_eq!(s.selected_text(), format!("{}\n{}", label(0, 2), label(1, 2)));
    gesture(&mut s, "table.selectAt", (boxes[0].x + 20., boxes[0].y - 3.), (boxes[1].x + 20., boxes[1].y - 3.));
    assert_eq!(span(&s).map(|v| v.1), Some((0, 1)));
    let after_first = (boxes[0].x, boxes[0].y - 8.);
    assert_eq!(hit(&mut s, after_first), Some(Spot::Insert(Axis::Vertical, 1)));
    press(&mut s, "table.insertAt", after_first);
    assert_eq!(grid(&s).cols(), 4);
    assert_eq!(contents(&s, 0, 0).text, label(0, 0));
    assert!(contents(&s, 0, 1).is_empty());
    assert_eq!(contents(&s, 0, 2).text, label(0, 1));
    assert_eq!(span(&s).map(|v| v.1), Some((1, 1)));

    let table = table_resize::tables_on(&s.layout(), &s.doc, 0).remove(0);
    let below = (table.left() - BUTTON_OUT, table.bottom());
    assert_eq!(hit(&mut s, below), Some(Spot::Insert(Axis::Horizontal, 2)));
    press(&mut s, "table.insertAt", below);
    assert_eq!(grid(&s).rows.len(), 3);
    let corner = table_resize::tables_on(&s.layout(), &s.doc, 0)[0].handle();
    assert_eq!(
        table_resize::resize_target(&s.layout(), &s.doc, 0, middle(corner).0, corner.bottom() - 1., REACH).map(|v| v.edge),
        Some(Edge::Corner)
    );
}

#[test]
fn move_handles_translate_tables_and_clamp_their_drawn_extent() {
    for rtl in [true, false] {
        let mut s = sample(3, 4, rtl);
        let row = |s: &mut Session| [0, 1, 2, 3].map(|column| box_at(s, 0, column));
        let before = row(&mut s);
        let layout = s.layout();
        let mut tab = table_resize::tables_on(&layout, &s.doc, 0).remove(0);
        let grab = grab_rect(&mut s);
        let start = middle(grab);
        assert_eq!(hit(&mut s, start), Some(Spot::Handle));
        assert_eq!(caret_handles(&layout, &s.doc, StoryRef::Body, &path(&s), 0).0, Some(grab));
        assert_eq!(handle_table(&layout, &s.doc, StoryRef::Body, 0, grab.right(), grab.bottom(), REACH).map(|v| v.table), Some(path(&s)));
        assert!(movable(&tab));
        tab.table.0.extend([0, 0, 0]);
        assert!(!movable(&tab));
        if rtl {
            assert_eq!((tab.left(), tab.right()), (before[3].x, before[0].right()));
            assert!(grab.x > before[0].right() && grab.bottom() < before[0].y);
            assert_ne!(hit(&mut s, (before[0].x - 6., before[0].y - 6.)), Some(Spot::Handle));
        }
        press(&mut s, "table.selectAt", start);
        assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((0, 2), (0, 3))));
        gesture(&mut s, "table.moveDrag", start, start);
        assert!(grid(&s).props.float.is_none());
        let dx = if rtl { -40. } else { 50. };
        gesture(&mut s, "table.moveDrag", start, (start.0 + dx, start.1 + 30.));
        let float = grid(&s).props.float.unwrap();
        assert_eq!((float.h_rel, float.v_rel, float.overlap), (Anchor::Column, Anchor::Paragraph, true));
        let moved = row(&mut s);
        for (old, new) in before.iter().zip(moved) {
            close_number(new.x, old.x + dx);
            close_number(new.y, old.y + 30.);
            close_number(new.w, old.w);
        }
        let handle = middle(grab_rect(&mut s));
        let next = if rtl { (handle.0 + 1000., handle.1) } else { (handle.0 - 20., handle.1 + 10.) };
        gesture(&mut s, "table.moveDrag", handle, next);
        let final_row = row(&mut s);
        if rtl {
            close_number(final_row[0].right(), s.layout().pages[0].w);
            close_number(final_row[0].right() - final_row[3].x, before[0].right() - before[3].x);
        } else {
            close_number(final_row[0].x, moved[0].x - 20.);
            close_number(final_row[0].y, moved[0].y + 10.);
        }
        perform(&mut s, "edit.undo");
        perform(&mut s, "edit.undo");
        assert!(grid(&s).props.float.is_none());
        assert_eq!(row(&mut s), before);
    }
}

#[test]
fn double_click_fitting_preserves_neighbor_widths_and_moves_the_edges() {
    for rtl in [false, true] {
        let mut s = sample(1, 3, rtl);
        if rtl {
            let path = path(&s);
            s.doc.table_mut(StoryRef::Body, &path).unwrap().props.float =
                Some(TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, x: 20., ..Default::default() });
            s.touch();
        } else {
            s.sel = Selection::caret(place(&s, 0, 0, 0));
            type_word(&mut s, "AB");
        }
        let before = [0, 1, 2].map(|i| box_at(&mut s, 0, i));
        let measures = skaf_docs_layout::measure_table_columns(&s.doc, grid(&s));
        let a = before[0];
        fit(&mut s, a, if rtl { a.x } else { a.right() });
        let after = [0, 1, 2].map(|i| box_at(&mut s, 0, i));
        let difference = after[0].w - a.w;
        assert!(difference < -30.);
        for j in [1, 2] {
            close_number(after[j].w, before[j].w);
            close_number(after[j].x, before[j].x + if rtl { -difference } else { difference });
        }
        if rtl {
            close_number(after[0].right(), a.right());
        } else {
            close_number(after[0].w, measures[0].1);
            fit(&mut s, after[2], after[2].right());
            close_number(box_at(&mut s, 0, 2).w, measures[2].1);
            assert!(box_at(&mut s, 0, 2).w < before[2].w);
        }
    }
}

#[test]
fn fitting_nested_columns_stops_at_the_host_cells_physical_padding() {
    for rtl in [false, true] {
        let mut s = sample(1, 2, rtl);
        s.sel = Selection::caret(place(&s, 0, 0, 0));
        add_grid(&mut s, 1, 2);
        let (inner, _, _) = s.sel.drag.end.path.cell().unwrap();
        let outer = path(&s);
        if rtl {
            s.doc.table_mut(StoryRef::Body, &outer).unwrap().rows[0].cells[0].props.margins = Some([0., 20., 0., 2.]);
            s.doc.table_mut(StoryRef::Body, &inner).unwrap().props.bidi_visual = false;
            s.touch();
        }
        for col in [1, 0] {
            let cell = bounds(&mut s, &inner, 0, col);
            fit(&mut s, cell, cell.right());
        }
        type_word(&mut s, &"item ".repeat(45));
        let host = bounds(&mut s, &outer, 0, 0);
        let left = bounds(&mut s, &inner, 0, 0);
        let right = bounds(&mut s, &inner, 0, 1);
        assert!(right.right() < host.right() - 40.);
        fit(&mut s, left, left.right());
        let filled = bounds(&mut s, &inner, 0, 1);
        let padding = if rtl { 2. } else { skaf_docs_layout::cell_margins(&s.doc, grid(&s), 0, 0)[3] };
        close_number(filled.right(), host.right() - padding);
        close_number(filled.w, right.w);
        assert!(bounds(&mut s, &inner, 0, 0).w > left.w + 40.);
        let afterward = bounds(&mut s, &outer, 0, 0);
        assert_eq!((afterward.x, afterward.w), (host.x, host.w));
    }
}

#[test]
fn invalid_geometry_is_rejected_and_extreme_drags_end_inside_the_page() {
    let mut s = sample(2, 2, false);
    let original = grid(&s).clone();
    let (x, y) = middle(box_at(&mut s, 1, 1));
    for command in ["table.selectAt", "table.insertAt", "table.moveDrag", "table.fitColumn"] {
        for bad in [
            json!({"page":0,"x":x,"y":y,"toX":1,"toY":1}),
            json!({"page":75,"x":1,"y":1}),
            json!({"page":0,"x":1e30,"y":-1e30,"toX":1e30,"toY":1e30,"reach":1e30}),
            json!({}),
        ] {
            assert!(s.run(command, &bad).is_err(), "{command} {bad}");
        }
    }
    let first = box_at(&mut s, 0, 0);
    assert!(s.run("table.selectAt", &json!({"page":0,"x":first.x-10.,"y":first.bottom()})).is_err());
    assert!(s.run("table.insertAt", &json!({"page":0,"x":first.x-10.,"y":middle(first).1})).is_err());
    assert_eq!(grid(&s), &original);
    let start = middle(grab_rect(&mut s));
    gesture(&mut s, "table.moveDrag", start, (3e38, -3e38));
    let f = grid(&s).props.float.unwrap();
    assert!(f.x.is_finite() && f.y.is_finite());
    let first = box_at(&mut s, 0, 0);
    let page = s.layout().pages[0].w;
    assert!(first.x >= -0.5 && first.y >= -0.5 && first.right() <= page + 0.5);
}

#[test]
fn clicking_below_floating_tables_targets_the_following_paragraph() {
    let mut s = sample(3, 3, false);
    let start = middle(grab_rect(&mut s));
    gesture(&mut s, "table.moveDrag", start, (start.0 + 60., start.1 + 10.));
    assert!(grid(&s).props.float.is_some());
    let tail = Path::top(path(&s).last() + 1);
    assert!(s.doc.para(StoryRef::Body, &tail).is_some());
    let first = box_at(&mut s, 0, 0);
    let last = box_at(&mut s, 2, 2);
    let mid = (first.x + last.right()) / 2.;
    let margin = s.layout().pages[0].body.x + 5.;
    for (x, y) in [(mid, last.bottom() + 12.), (mid, last.bottom() + 200.), (margin, last.bottom() + 12.)] {
        press(&mut s, "caret.set", (x, y));
        assert_eq!(s.sel.drag.end.path, tail);
    }
    let center = middle(box_at(&mut s, 1, 1));
    press(&mut s, "caret.set", center);
    assert_eq!(s.sel.drag.end.path, place(&s, 1, 1, 0).path);
    press(&mut s, "caret.set", (middle(last).0, last.bottom() - 1.));
    assert_eq!(s.sel.drag.end.path, place(&s, 2, 2, 0).path);
    perform(&mut s, "caret.docEnd");
    assert_eq!(s.sel.drag.end.path, tail);
}
