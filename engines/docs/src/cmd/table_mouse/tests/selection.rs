use super::*;

#[test]
fn column_selection_formats_counts_and_deletes_by_cells() {
    let mut s = sample(3, 3, false);
    populate(&mut s, 3, 3);
    let cell = box_at(&mut s, 0, 1);
    press(&mut s, "table.selectAt", (middle(cell).0, cell.y - 3.0));
    assert_eq!(span(&s), Some(((0, 2), (1, 1), false)));
    assert_eq!(s.column_segments().unwrap().len(), 3);
    let expect = (0..3).map(|r| label(r, 1)).collect::<Vec<_>>().join("\n");
    assert_eq!(s.selected_text(), expect);
    assert_eq!(perform(&mut s, "review.wordCount")["words"], 3);
    perform(&mut s, "format.bold");
    perform(&mut s, "para.alignCenter");
    issue(&mut s, "table.shading", json!({"color":"C02040"}));
    assert_eq!(span(&s), Some(((0, 2), (1, 1), false)));
    for r in 0..3 {
        for c in 0..3 {
            assert_eq!(bold(&s, r, c), c == 1);
            assert_eq!(contents(&s, r, c).props.align, (c == 1).then_some(Align::Center));
            assert_eq!(grid(&s).rows[r].cells[c].props.shading.is_some(), c == 1);
        }
    }
    let depth = s.undo_depth();
    perform(&mut s, "text.delete");
    assert_eq!(s.undo_depth(), depth + 1);
    for r in 0..3 {
        for c in 0..3 {
            assert_eq!(contents(&s, r, c).text, if c == 1 { String::new() } else { label(r, c) });
        }
    }
    perform(&mut s, "edit.undo");
    assert_eq!(s.selected_text(), expect);
    assert_eq!(span(&s), Some(((0, 2), (1, 1), false)));
}

#[test]
fn column_toggles_follow_first_cell_and_numbering_joins_one_list() {
    for initial_bold_row in [0, 1] {
        let mut s = sample(3, 3, false);
        populate(&mut s, 3, 3);
        s.sel = Selection::new(place(&s, initial_bold_row, 1, 0), place(&s, initial_bold_row, 1, 4));
        issue(&mut s, "format.bold", json!({"value":true}));
        s.sel = Selection::caret(place(&s, 2, 1, 0));
        perform(&mut s, "table.selectColumn");
        perform(&mut s, "format.bold");
        perform(&mut s, "para.numbering");
        let id = contents(&s, 0, 1).props.numbering.unwrap().num();
        assert_ne!(id, 0);
        for r in 0..3 {
            for c in 0..3 {
                assert_eq!(bold(&s, r, c), c == 1 && initial_bold_row != 0);
                assert_eq!(contents(&s, r, c).props.numbering.map(|value| value.num()), (c == 1).then_some(id));
            }
        }
    }
}

#[test]
fn empty_cells_keep_marks_and_tab_and_format_painter_keep_text() {
    let mut s = sample(2, 2, false);
    s.sel = Selection::caret(place(&s, 0, 0, 0));
    perform(&mut s, "table.selectColumn");
    perform(&mut s, "format.bold");
    for r in 0..2 {
        assert!(bold(&s, r, 0));
        assert!(!bold(&s, r, 1));
    }
    populate(&mut s, 2, 2);
    s.sel = Selection::caret(place(&s, 0, 1, 0));
    perform(&mut s, "table.selectColumn");
    perform(&mut s, "text.tab");
    s.sel = Selection::caret(place(&s, 0, 0, 0));
    perform(&mut s, "edit.formatPainter");
    s.sel = Selection::caret(place(&s, 0, 1, 0));
    perform(&mut s, "table.selectColumn");
    perform(&mut s, "edit.pasteFormat");
    for r in 0..2 {
        assert_eq!(contents(&s, r, 1).text, label(r, 1));
    }
    let mut s = sample(2, 2, false);
    let cell = box_at(&mut s, 1, 1);
    press(&mut s, "table.selectAt", (cell.x + 4.5, middle(cell).1));
    assert!(span(&s).is_some() && s.sel.is_collapsed());
    let endpoint = s.sel.drag.end.clone();
    mouse_caret(&mut s, endpoint, false);
    assert!(span(&s).is_none());
}

#[test]
fn mouse_drag_can_select_a_full_row_or_a_cell_rectangle() {
    let mut s = sample(3, 3, false);
    populate(&mut s, 3, 3);
    let rows = [box_at(&mut s, 0, 0), box_at(&mut s, 1, 0), box_at(&mut s, 2, 0)];
    let gutter = |index: usize| (rows[index].x - 10., middle(rows[index]).1);
    press(&mut s, "table.selectAt", gutter(1));
    assert_eq!(span(&s), Some(((1, 1), (0, 2), true)));
    assert!(s.column_segments().is_none());
    gesture(&mut s, "table.selectAt", gutter(1), (gutter(2).0, gutter(2).1 + 50.));
    assert_eq!(span(&s), Some(((1, 2), (0, 2), true)));
    let destination = middle(box_at(&mut s, 1, 1));
    gesture(&mut s, "table.selectAt", (rows[0].x + 2., middle(rows[0]).1), destination);
    assert_eq!(span(&s), Some(((0, 1), (0, 1), false)));
    perform(&mut s, "format.italic");
    for r in 0..3 {
        for c in 0..3 {
            assert_eq!(italic(&s, r, c), r <= 1 && c <= 1);
        }
    }
    let right = box_at(&mut s, 0, 2).right() + 30.;
    gesture(&mut s, "table.selectAt", (rows[0].x + 20., rows[0].y - 3.), (right, rows[0].y));
    assert_eq!(span(&s), Some(((0, 2), (0, 2), true)));
    let grab = handle(&table_resize::tables_on(&s.layout(), &s.doc, 0)[0]);
    press(&mut s, "table.selectAt", middle(grab));
    assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((0, 2), (0, 2))));
    s.sel = Selection::caret(place(&s, 2, 1, 0));
    perform(&mut s, "table.selectRow");
    assert_eq!(span(&s), Some(((2, 2), (0, 2), true)));
}

#[test]
fn explicit_row_anchor_is_clamped_and_stays_during_drag() {
    let mut s = sample(3, 3, false);
    let first = box_at(&mut s, 0, 0);
    let last = box_at(&mut s, 2, 0);
    let x = first.x - 10.;
    let y = middle(first).1;
    press(&mut s, "table.selectAt", (x, middle(last).1));
    issue(&mut s, "table.selectAt", json!({"page":0,"x":x,"y":y,"extend":true}));
    assert_eq!(span(&s).map(|v| v.0), Some((0, 2)));
    for (anchor, drag, expected) in [(2, true, 2), (u64::MAX / 2, false, 2), (1, false, 1)] {
        let mut request = json!({"page":0,"x":x,"y":y,"extend":true,"anchorRow":anchor});
        if drag {
            request["toX"] = json!(x);
            request["toY"] = json!(y + 1.);
        }
        issue(&mut s, "table.selectAt", request);
        assert_eq!(span(&s).map(|v| v.0), Some((0, expected)));
    }
}

#[test]
fn caret_drags_make_rectangles_and_resume_text_selection_within_a_cell() {
    let mut s = sample(3, 3, false);
    populate(&mut s, 3, 3);
    let origin = place(&s, 0, 1, 1);
    mouse_caret(&mut s, origin.clone(), false);
    let bottom = place(&s, 2, 1, 2);
    mouse_caret(&mut s, bottom, true);
    assert_eq!(span(&s), Some(((0, 2), (1, 1), false)));
    perform(&mut s, "format.bold");
    for r in 0..3 {
        for c in 0..3 {
            assert_eq!(bold(&s, r, c), c == 1);
        }
    }
    let left = place(&s, 1, 0, 0);
    mouse_caret(&mut s, left, true);
    assert_eq!(span(&s), Some(((0, 1), (0, 1), false)));
    let focus = place(&s, 0, 1, 3);
    mouse_caret(&mut s, focus.clone(), true);
    assert!(span(&s).is_none());
    assert_eq!(s.sel, Selection::new(origin, focus));

    let mut nested = sample(2, 2, false);
    nested.sel = Selection::caret(place(&nested, 0, 0, 0));
    add_grid(&mut nested, 2, 2);
    assert_eq!(nested.sel.drag.end.path.0.len(), 7);
    let other = place(&nested, 1, 1, 0);
    mouse_caret(&mut nested, other, true);
    assert_eq!(span(&nested), Some(((0, 1), (0, 1), true)));
    assert_eq!(nested.cell_range().unwrap().table, path(&nested));
}

#[test]
fn shift_arrows_extend_rows_outside_the_table_and_restore_the_original_anchor() {
    let mut s = with_lead(3, 3);
    let original = place(&s, 1, 1, 0);
    s.sel = Selection::caret(original.clone());
    let arrow = |s: &mut Session, direction: &str| {
        issue(s, direction, json!({"extend":true}));
    };
    arrow(&mut s, "caret.down");
    assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((1, 2), (1, 1))));
    arrow(&mut s, "caret.down");
    assert_eq!(span(&s), None);
    assert_eq!(s.sel.drag.start, place(&s, 1, 0, 0));
    assert_eq!(s.sel.drag.end.path, Path::top(path(&s).last() + 1));
    perform(&mut s, "format.italic");
    assert!(italic(&s, 1, 0) && italic(&s, 2, 2) && !italic(&s, 0, 1));
    arrow(&mut s, "caret.up");
    assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((1, 2), (1, 1))));
    arrow(&mut s, "caret.up");
    assert_eq!(span(&s), None);
    assert_eq!(s.sel.drag.start, original);
    assert_eq!(s.sel.drag.end.path, original.path);
    let corner = place(&s, 0, 0, 0);
    mouse_caret(&mut s, corner, true);
    assert_eq!(span(&s).map(|v| (v.0, v.1)), Some(((0, 1), (0, 1))));
    s.sel = Selection::caret(Pos::body(0, 2));
    let halfway = place(&s, 1, 1, 0);
    mouse_caret(&mut s, halfway, true);
    assert_eq!(span(&s), None);
    assert_eq!((s.sel.drag.start.clone(), s.sel.drag.end.clone()), (Pos::body(0, 2), place(&s, 1, 2, 4)));
}

#[test]
fn selection_from_outside_colors_each_cell_once_including_empty_cells() {
    let mut s = with_lead(3, 2);
    s.sel = Selection::new(place(&s, 0, 1, 0), place(&s, 0, 1, 4));
    perform(&mut s, "text.delete");
    assert!(contents(&s, 0, 1).is_empty());
    s.sel = Selection::caret(Pos::body(0, 2));
    let endpoint = place(&s, 1, 0, 0);
    mouse_caret(&mut s, endpoint, true);
    let (start, end) = s.sel.ordered();
    let layout = s.layout();
    let highlighted = selection_rects(&layout, &s.doc, &start, &end, 0);
    for r in 0..3 {
        for c in 0..2 {
            let frame = box_at(&mut s, r, c);
            assert_eq!(highlighted.iter().filter(|(_, item)| *item == frame).count(), usize::from(r < 2));
        }
    }
    let first = box_at(&mut s, 0, 0);
    let count = highlighted.iter().filter(|(_, item)| first.contains(Point::new(middle(*item).0, middle(*item).1))).count();
    assert_eq!(count, 1);
    assert!(highlighted.iter().any(|(_, area)| area.bottom() <= first.y));
    let (a, b) = table::row_ends(&s.doc, StoryRef::Body, &path(&s), 2).unwrap();
    assert_eq!(selection_rects(&layout, &s.doc, &a, &b, 0), layout.selection_rects(&s.doc, &a, &b, 0));
}
