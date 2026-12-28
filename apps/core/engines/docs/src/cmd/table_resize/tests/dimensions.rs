use super::*;

#[test]
fn interior_drag_balances_neighbors_at_minimum_width_and_undoes_once() {
    for dx in [24_f32, 5000.] {
        let mut s = scene(2, 3);
        let model = table(&s).clone();
        let initial = [0, 1, 2].map(|c| cell(&mut s, 0, c));
        let left = initial[0];
        let actual = dx.min(initial[1].w - MIN_COL);
        x_drag(&mut s, left.right() + 1., left, dx);
        for (i, target) in [left.w + actual, initial[1].w - actual, initial[2].w].into_iter().enumerate() {
            near(cell(&mut s, 0, i).w, target, 1.);
            near(cell(&mut s, 1, i).w, target, 1.);
        }
        if dx > 1000. {
            near(table(&s).grid[1], MIN_COL, 0.01);
        }
        near(cell(&mut s, 0, 2).right(), initial[2].right(), 1.);
        command(&mut s, "edit.undo");
        assert_eq!(table(&s), &model);
    }
}

#[test]
fn shift_and_outer_edge_change_the_total_width() {
    let mut s = scene(1, 2);
    let first = cell(&mut s, 0, 0);
    let second = cell(&mut s, 0, 1);
    resize(&mut s, (first.right(), center(first).1), (-37., 0.), (false, true));
    near(cell(&mut s, 0, 0).w, first.w - 37., 1.);
    let current = cell(&mut s, 0, 1);
    near(current.w, second.w, 1.);
    x_drag(&mut s, current.right() - 1., current, -48.);
    near(cell(&mut s, 0, 1).w, second.w - 48., 1.);
}

#[test]
fn ctrl_distributes_width_change_across_remaining_columns_with_or_without_shift() {
    for shift in [true, false] {
        let mut s = scene(1, 4);
        let row = [0, 1, 2, 3].map(|c| cell(&mut s, 0, c));
        resize(&mut s, (row[0].right(), center(row[0]).1), (27., 0.), (true, shift));
        for (i, was) in row.iter().enumerate() {
            near(cell(&mut s, 0, i).w, was.w + if i == 0 { 27. } else { -9. }, 1.);
        }
        near(cell(&mut s, 0, 3).right(), row[3].right(), 1.);
    }
    let mut balanced = [100., 40., 80.];
    assert_eq!(share_out(&mut balanced, 0, 30., Share::Proportional), Some(30.));
    assert_eq!(balanced, [130., 30., 60.]);
    let mut clamped = [100., 12., 120.];
    assert!(share_out(&mut clamped, 0, 500., Share::Proportional).is_some());
    near(clamped[1], MIN_COL, 0.01);
    near(clamped.iter().sum(), 232., 0.01);
    assert_eq!(share_out(&mut clamped, 3, 1., Share::Proportional), None);
}

#[test]
fn undersized_imports_only_move_when_there_is_space() {
    for strategy in [Share::Neighbour, Share::Proportional, Share::LeftOnly] {
        for dx in [-2., 0., 2.] {
            let mut widths = [3., 4., 100.];
            share_out(&mut widths, 0, dx, strategy);
            assert!(widths.iter().all(|width| *width > 1.));
            if strategy == Share::Neighbour {
                assert_eq!(widths, [3., 4., 100.]);
            }
        }
    }
    for dx in [0., 10.] {
        let mut widths = [3., 100.];
        assert_eq!(share_out(&mut widths, 0, dx, Share::Neighbour), Some(dx));
        assert_eq!(widths, [3. + dx, 100. - dx]);
    }
}

#[test]
fn bottom_borders_respect_minimum_and_exact_height_rules() {
    for exact in [false, true] {
        let mut s = scene(2, 2);
        if exact {
            let model = edit(&mut s);
            model.props.cell_margins = Some([0., 5.4, 4., 5.4]);
            model.rows[0].props.height = Some(31.);
            model.rows[0].props.height_rule = HeightRule::Exact;
            s.touch();
        }
        let first = cell(&mut s, 0, 0);
        let add = 24.;
        if exact {
            near(first.h, 35., 0.1);
        }
        resize(&mut s, (center(first).0, first.bottom() + if exact { 0. } else { 1. }), (0., add), (false, false));
        near(cell(&mut s, 0, 0).h, first.h + add, 0.1);
        let ph = &table(&s).rows[0].props;
        if exact {
            assert_eq!(ph.height_rule, HeightRule::Exact);
            near(ph.height.unwrap(), 55., 0.1);
        } else {
            assert_eq!(ph.height_rule, HeightRule::AtLeast);
            assert!(ph.height.unwrap() < first.h + add);
        }
        assert!(table(&s).rows[1].props.height.is_none());
    }
}

#[test]
fn start_edge_moves_the_indent_or_preserves_the_old_alignment() {
    let mut s = scene(2, 3);
    let start = table(&s).clone();
    let first = cell(&mut s, 0, 0);
    let neighbor = cell(&mut s, 0, 1);
    let y = center(first).1;
    assert_eq!(edge(&mut s, (first.x - 2., y)), Some(Edge::Line(crate::cmd::table_resize::Axis::Across, 0)));
    assert_eq!(edge(&mut s, (first.x + 2.5, y)), None);
    x_drag(&mut s, first.x - 1., first, 36.);
    let changed = cell(&mut s, 0, 0);
    near(changed.x, first.x + 36., 0.5);
    near(changed.right(), first.right(), 0.5);
    let beside = cell(&mut s, 0, 1);
    near(beside.x, neighbor.x, 0.5);
    near(beside.w, neighbor.w, 0.5);
    near(cell(&mut s, 1, 0).x, changed.x, 0.02);
    near(table(&s).props.indent.unwrap(), 36., 0.5);
    command(&mut s, "edit.undo");
    assert_eq!(table(&s), &start);
    for (value, align) in [("center", Align::Center), ("right", Align::Right)] {
        run(&mut s, "table.properties", json!({"align":value,"width":300}));
        let left = cell(&mut s, 0, 0);
        let right = cell(&mut s, 0, 2);
        x_drag(&mut s, left.x, left, -23.);
        let after_left = cell(&mut s, 0, 0);
        let after_right = cell(&mut s, 0, 2);
        near(after_left.w, left.w + 23., 0.5);
        near(after_right.w, right.w, 0.5);
        assert_eq!(table(&s).props.align, Some(align));
        if align == Align::Center {
            near(after_left.x + after_right.right(), left.x + right.right(), 1.);
        } else {
            near(after_right.right(), right.right(), 0.5);
            near(after_left.x, left.x - 23., 0.5);
        }
        command(&mut s, "edit.undo");
    }
}

#[test]
fn corner_scales_width_and_height() {
    let mut s = scene(2, 2);
    let start = cell(&mut s, 0, 0);
    let end = cell(&mut s, 1, 1);
    let w = end.right() - start.x;
    let h = end.bottom() - start.y;
    let handle = border_handle(start.x, end.right(), end.bottom(), false);
    assert_eq!(edge(&mut s, handle), Some(Edge::Corner));
    resize(&mut s, handle, (-w / 2., h), (false, false));
    let start = cell(&mut s, 0, 0);
    let end = cell(&mut s, 1, 1);
    near(end.right() - start.x, w / 2., 1.5);
    near(end.bottom() - start.y, h * 2., 0.5);
}

#[test]
fn invalid_requests_leave_model_intact_and_distances_are_bounded() {
    let mut s = scene(2, 2);
    let initial = table(&s).clone();
    let first = cell(&mut s, 0, 0);
    let (x, y) = center(first);
    for args in [
        json!({"page":0,"x":x,"y":y,"toX":10,"toY":10}),
        json!({"page":0,"x":1e30,"y":-1e30,"toX":1e30,"toY":1e30}),
        json!({"page":99,"x":1,"y":1,"toX":1,"toY":1}),
        json!({}),
    ] {
        assert!(s.run("table.resizeDrag", &args).is_err());
    }
    assert_eq!(table(&s), &initial);
    run(&mut s, "table.resizeDrag", json!({"page":0,"x":first.right(),"y":y,"toX":f32::MAX,"toY":y,"reach":1e9}));
    assert!(table(&s).grid.iter().all(|w| w.is_finite() && *w >= MIN_COL));
    command(&mut s, "edit.undo");
    assert_eq!(table(&s), &initial);
}
