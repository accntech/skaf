use super::*;
use document::{ContentControl, InlineObject, Path, Table, props::VMerge};

fn prepared(data: &str) -> Session {
    let mut e = s();
    run(&mut e, "document.setText", json!({"text":data}));
    action(&mut e, "select.all");
    e
}

fn convert(data: &str, options: Value) -> Session {
    let mut e = prepared(data);
    run(&mut e, "table.fromText", options);
    e
}

fn grid(e: &Session) -> &Table {
    e.doc.body[0].as_table().unwrap()
}
fn change(e: &mut Session) -> &mut Table {
    e.doc.table_mut(StoryRef::Body, &Path::top(0)).unwrap()
}

fn rows(e: &Session) -> Vec<String> {
    grid(e)
        .rows
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| cell.blocks.iter().filter_map(|b| b.as_para()).map(|p| p.text.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

fn at(r: u32, c: u32, off: usize) -> Pos {
    Pos::new(StoryRef::Body, Path(vec![0, r, c, 0]), off)
}
fn range(e: &mut Session, a: Pos, b: Pos) {
    run(e, "select.range", json!({"anchor":a,"focus":b}));
}
fn area(e: &mut Session, top: u32, left: u32, bottom: u32, right: u32) {
    range(e, at(top, left, 0), at(bottom, right, 0));
}

fn reject(editor: &mut Session, id: &str, params: Value) {
    let before = editor.doc.clone();
    let depth = editor.undo_depth();
    assert!(editor.run(id, &params).is_err(), "{id} {params}");
    assert_eq!(editor.undo_depth(), depth);
    assert_eq!(editor.doc, before);
}

const PAIRS: &str = "w\tx\ny\tz";

#[test]
fn text_grid_boundaries_preserve_every_field() {
    for (data, params, expected) in [
        ("w,x,y\nz,r", json!({"separator":"comma"}), vec!["w|x|y", "z|r|"]),
        ("w\nx\ny\nz", json!({"separator":"paragraph"}), vec!["w", "x", "y", "z"]),
        ("w\nx\ny", json!({"separator":"paragraph","columns":2}), vec!["w|x", "y|"]),
        ("w\tx\ty\nz", json!({"columns":4}), vec!["w|x|y|", "z|||"]),
        ("w\tx\ty\nz", json!({"columns":2}), vec!["w|x", "y|", "z|"]),
        ("w:x:y\nz:r", json!({"separator":"other","char":":"}), vec!["w|x|y", "z|r|"]),
    ] {
        let mut e = convert(data, params);
        assert_eq!(rows(&e), expected);
        action(&mut e, "edit.undo");
        assert_eq!(text(&e), data);
    }
    let mut wide = prepared(&["field"; 64].join("\t"));
    reject(&mut wide, "table.fromText", json!({}));
    let clamped = convert("w@x", json!({"separator":"other","char":"@","columns":u32::MAX}));
    assert_eq!(grid(&clamped).grid.len(), 63);
    let mut heterogeneous = prepared("top\ncentre\nbottom");
    point(&mut heterogeneous, 1, 0);
    action(&mut heterogeneous, "table.fromText");
    assert!(heterogeneous.doc.body[1].as_table().is_some());
    range(&mut heterogeneous, Pos::body(0, 0), Pos::body(2, 0));
    reject(&mut heterogeneous, "table.fromText", json!({}));
}

#[test]
fn conversion_retains_runs_revisions_and_embedded_picture() {
    let mut e = prepared("Red\t\tURL\told");
    let line = e.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    line.format(9, 12, &|c| c.del = Some(9)).unwrap();
    line.format(5, 8, &|c| c.link = Some("https://example.org/".into())).unwrap();
    line.format(0, 3, &|c| c.bold = Some(true)).unwrap();
    let icon = InlineObject::Image {
        media: "leaf".into(),
        alt: "tree".into(),
        w: 14.,
        h: 16.,
        ole: None,
        crop: [0.; 4],
        fx: Default::default(),
        float: Default::default(),
    };
    line.insert_object(4, icon, &Default::default()).unwrap();
    action(&mut e, "select.all");
    action(&mut e, "table.fromText");
    let cells = &grid(&e).rows[0].cells;
    let p = |i: usize| cells[i].blocks[0].as_para().unwrap();
    assert_eq!(rows(&e), ["Red|\u{fffc}|URL|old"]);
    assert_eq!(p(0).props_of_char(1).bold, Some(true));
    assert_eq!(p(2).props_of_char(2).link.as_deref(), Some("https://example.org/"));
    assert_eq!(p(3).props_of_char(0).del, Some(9));
    assert!(matches!(&p(1).objects[..],[InlineObject::Image{media,..}] if media=="leaf"));
}

#[test]
fn delimiters_have_distinct_results_and_invalid_input_is_atomic() {
    for (options, result) in [
        (json!({}), PAIRS),
        (json!({"separator":"tab"}), PAIRS),
        (json!({"separator":"comma"}), "w,x\ny,z"),
        (json!({"separator":"paragraph"}), "w\nx\ny\nz"),
        (json!({"separator":"other","char":"•"}), "w•x\ny•z"),
    ] {
        let mut editor = convert(PAIRS, json!({}));
        run(&mut editor, "table.toText", options);
        assert!(editor.doc.body.iter().all(|b| b.as_para().is_some()));
        assert_eq!(text(&editor).trim_end(), result);
    }
    for command in ["table.fromText", "table.toText"] {
        let mut editor = if command.ends_with("fromText") { prepared(PAIRS) } else { convert(PAIRS, json!({})) };
        for params in [
            json!({"separator":"invalid"}),
            json!({"separator":"other"}),
            json!({"separator":"other","char":""}),
            json!({"separator":"other","char":"\r"}),
            json!({"separator":"other","char":"\n"}),
        ] {
            reject(&mut editor, command, params);
        }
        if command.ends_with("toText") {
            reject(&mut editor, command, json!({"separator":"other","char":"\u{fffc}"}))
        } else {
            reject(&mut editor, command, json!({"autofit":"anything"}));
            for invalid in [json!(1585), json!(-1), json!("pt")] {
                reject(&mut editor, command, json!({"width":invalid}));
            }
        }
    }
}

#[test]
fn width_policy_separates_requested_size_from_rendered_size() {
    let data = "x\ty\tz\np\tq\tr";
    let fixed = convert(data, json!({"autofit":"fixed"}));
    assert!(grid(&fixed).props.fixed);
    let width = cmd::page::sect(&fixed).text_width();
    for mode in ["contents", "window", "initial"] {
        let default = convert(data, json!({"autofit":mode}));
        let explicit = convert(data, json!({"autofit":mode,"width":84}));
        let t = grid(&default);
        assert!(!t.props.fixed);
        if mode == "initial" {
            assert!(t.grid.iter().all(|v| (v - width / 3.).abs() < 0.1));
            assert_eq!(t.grid, grid(&convert(data, json!({"width":0,"autofit":mode}))).grid);
            let given = grid(&explicit);
            assert_eq!(given.grid, [84.; 3]);
            assert!(given.props.width.is_none() && !given.props.fixed);
            assert!(given.rows.iter().flat_map(|row| &row.cells).all(|cell| cell.props.width == Some(84.)));
        } else {
            assert_eq!(grid(&explicit).grid, t.grid);
            if mode == "contents" { assert!(t.total_width() < width * 0.5) } else { assert_eq!(t.props.width_pct, Some(100.)) }
        }
    }
    let mut oversized = convert(data, json!({"width":400}));
    assert_eq!(grid(&oversized).grid, [400.; 3]);
    let painted: f32 = oversized.layout().pages[0]
        .items
        .iter()
        .map(|obj| match obj {
            layout::Placed::Cell { row: 0, rect, .. } => rect.w,
            _ => 0.,
        })
        .sum();
    assert!(painted > 0. && painted <= width + 0.5);
}

#[test]
fn columns_delete_in_either_direction_and_split_without_moving_neighbors() {
    let data = "aa\tbb\tcc\ndd\tee\tff";
    for (a, b) in [(at(0, 0, 0), at(1, 1, 1)), (at(1, 1, 1), at(0, 0, 0)), (at(0, 1, 0), at(0, 1, 0))] {
        let single = a == b;
        let mut e = convert(data, json!({}));
        range(&mut e, a, b);
        action(&mut e, "table.deleteColumn");
        assert_eq!(rows(&e), if single { ["aa|cc", "dd|ff"] } else { ["cc", "ff"] });
        action(&mut e, "edit.undo");
        assert_eq!(rows(&e), ["aa|bb|cc", "dd|ee|ff"]);
    }
    for input in ["aa\ndd", data] {
        let mut e = convert(input, json!({}));
        let original = grid(&e).total_width();
        run(&mut e, "table.split", json!({"columns":2}));
        let t = grid(&e);
        assert_eq!(t.rows[1].cells[0].span(), 2);
        assert_eq!(t.rows[0].cells.len(), t.rows[1].cells.len() + 1);
        assert!((t.total_width() - original).abs() < 0.1 && (t.grid[0] - t.grid[1]).abs() < 0.1);
    }
}

#[test]
fn split_range_obeys_merge_policy_and_restores_with_one_undo() {
    for (params, expected) in [
        (json!({"columns":2,"rows":2}), vec!["wxyz|", "|"]),
        (json!({"columns":2,"mergeFirst":false}), vec!["w||x|", "y||z|"]),
        (json!({"columns":1,"rows":1}), vec!["wxyz", ""]),
    ] {
        let mut e = convert(PAIRS, json!({}));
        area(&mut e, 0, 0, 1, 1);
        let depth = e.undo_depth();
        for bad in [json!({"columns":1,"rows":3}), json!({"columns":2,"rows":2,"mergeFirst":false})] {
            reject(&mut e, "table.split", bad);
        }
        run(&mut e, "table.split", params);
        assert_eq!(rows(&e), expected);
        assert_eq!(e.undo_depth(), depth + 1);
        if expected.len() == 2 && expected[0] == "wxyz" {
            assert_eq!(grid(&e).rows[0].cells[0].span(), 2);
        }
        action(&mut e, "edit.undo");
        assert_eq!(rows(&e), ["w|x", "y|z"]);
    }
}

#[test]
fn vertical_merge_divisibility_and_split_rows_preserve_spans() {
    for n in [2, 3] {
        let mut e = convert("a\tb\nc\td\ne\tf\ng\th", json!({}));
        area(&mut e, 0, 0, n - 1, 0);
        action(&mut e, "table.merge");
        for width in [1, 2] {
            reject(&mut e, "table.split", json!({"rows":5-n,"columns":width}));
        }
        let saved = rows(&e);
        run(&mut e, "table.split", json!({"rows":1,"columns":1}));
        assert_eq!(rows(&e), saved);
        let active = &grid(&e).rows[..n as usize];
        assert_eq!(active[0].cells[0].props.vmerge, VMerge::Restart);
        assert!(active[1..].iter().all(|row| row.cells[0].props.vmerge == VMerge::Continue));
        run(&mut e, "table.split", json!({"columns":1,"rows":n}));
        assert_eq!(rows(&e), saved);
        assert!(grid(&e).rows.iter().all(|r| r.cells[0].props.vmerge == VMerge::None));
    }
    for (width, height) in [(2, 2), (1, 3)] {
        let mut e = convert(PAIRS, json!({}));
        run(&mut e, "table.split", json!({"columns":width,"rows":height}));
        let t = grid(&e);
        assert_eq!(t.rows.len(), height + 1);
        assert_eq!(t.rows[height].cells[0].span(), width);
        for (i, row) in t.rows[..height].iter().enumerate() {
            assert_eq!(row.cells[width].props.vmerge, if i == 0 { VMerge::Restart } else { VMerge::Continue });
        }
        action(&mut e, "edit.undo");
        assert_eq!(rows(&e), ["w|x", "y|z"]);
    }
}

#[test]
fn equal_partition_respects_uneven_grid_and_other_rows() {
    for (span, count) in [(2, 3), (3, 2), (2, 2)] {
        let mut e = convert("p\tq\tr\ns\tt\tu", json!({}));
        let initial = [90., 60., 120.];
        change(&mut e).grid = initial.to_vec();
        area(&mut e, 1, 0, 1, span as u32 - 1);
        action(&mut e, "table.merge");
        run(&mut e, "table.split", json!({"columns":count,"rows":1}));
        let t = grid(&e);
        let size = |r, c| {
            let start = t.grid_col(r, c);
            t.grid[start..start + t.rows[r].cells[c].span()].iter().sum::<f32>()
        };
        for (i, original) in initial.iter().enumerate() {
            assert!((size(0, i) - original).abs() < 0.1);
        }
        let expected = initial[..span].iter().sum::<f32>() / count as f32;
        for i in 0..count {
            assert!((size(1, i) - expected).abs() < 0.1);
        }
    }
}

#[test]
fn control_boundaries_survive_partial_and_full_conversion() {
    for selected in [None, Some(0), Some(1), Some(2)] {
        let mut e = convert("a\tb\nc\td\ne\tf", json!({}));
        let wrapper = &mut change(&mut e).boundary.edit();
        wrapper.open.push(ContentControl { tag: "section".into(), ..Default::default() });
        wrapper.end_markers.set(1);
        if let Some(row) = selected {
            area(&mut e, row, 0, row, 1);
        }
        action(&mut e, "table.toText");
        assert!(!e.doc.has_unbalanced_controls());
        let markers: Vec<_> = e.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).collect();
        if matches!(selected, None | Some(0)) {
            assert!(markers.iter().any(|obj| matches!(obj, InlineObject::ControlStart { .. })));
        }
        if matches!(selected, None | Some(2)) {
            assert!(markers.iter().any(|obj| matches!(obj, InlineObject::ControlEnd)));
        }
    }
    let mut e = convert("a\tb\nc\td\ne\tf\ng\th", json!({}));
    let t = change(&mut e);
    t.rows[0].boundary.edit().open.push(ContentControl { id: Some(33), tag: "span".into(), ..Default::default() });
    t.rows[3].boundary.edit().end_markers.set(1);
    area(&mut e, 1, 0, 1, 1);
    action(&mut e, "table.toText");
    let tables: Vec<_> = e.doc.body.iter().filter_map(|b| b.as_table()).collect();
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].rows[0].boundary.markers().open[0].id, Some(33));
    assert_eq!(tables[1].rows[0].boundary.markers().open[0].id, None);
    assert_eq!(tables[1].rows[1].boundary.markers().end_markers.raw(), 1);
    assert!(!e.doc.has_unbalanced_controls());
}

#[test]
fn converting_rows_repairs_neighbor_merges_and_keeps_only_one_float() {
    let data = "a\tb\nc\td\ne\tf\ng\th";
    let mut editor = convert(data, json!({}));
    area(&mut editor, 1, 1, 3, 1);
    action(&mut editor, "table.merge");
    area(&mut editor, 1, 0, 1, 1);
    action(&mut editor, "table.toText");
    let tail = editor.doc.body[4].as_table().unwrap();
    assert_eq!(tail.rows[0].cells[1].props.vmerge, VMerge::Restart);
    assert_eq!(tail.rows[1].cells[1].props.vmerge, VMerge::Continue);
    for (i, value) in ["c\td", "f", "h"].into_iter().enumerate() {
        assert_eq!(editor.doc.body[i + 1].as_para().unwrap().text, value);
    }
    let mut e = convert(data, json!({}));
    let float = document::props::TableFloat { x: 54., y: 91., overlap: true, ..Default::default() };
    change(&mut e).props.float = Some(float);
    area(&mut e, 1, 0, 1, 1);
    action(&mut e, "table.toText");
    assert_eq!(grid(&e).props.float, Some(float));
    assert!(e.doc.body[2].as_table().unwrap().props.float.is_none());
    let mut e = convert(data, json!({}));
    area(&mut e, 0, 0, 1, 0);
    action(&mut e, "table.merge");
    area(&mut e, 1, 1, 2, 1);
    action(&mut e, "table.toText");
    assert_eq!(grid(&e).rows[0].cells[0].props.vmerge, VMerge::None);
}

#[test]
fn nested_cells_are_not_flattened_with_the_outer_group() {
    let mut e = convert("Key\tV", json!({}));
    range(&mut e, at(0, 0, 0), at(0, 0, 3));
    action(&mut e, "format.bold");
    e.sel = crate::Selection::caret(at(0, 1, 1));
    action(&mut e, "text.newParagraph");
    run(&mut e, "insert.table", json!({"rows":1,"cols":1}));
    run(&mut e, "text.insert", json!({"text":"Nested value"}));
    e.sel = crate::Selection::caret(at(0, 0, 0));
    action(&mut e, "table.toText");
    let first = e.doc.body[0].as_para().unwrap();
    assert_eq!(first.props_of_char(0).bold, Some(true));
    let nested = e.doc.body.iter().find_map(|block| block.as_table()).unwrap();
    assert_eq!(nested.rows[0].cells[0].blocks[0].as_para().unwrap().text, "Nested value");
    let mut e = convert("p\tq\n\tr", json!({}));
    e.sel = crate::Selection::caret(at(1, 0, 0));
    run(&mut e, "insert.table", json!({"rows":1,"cols":1}));
    area(&mut e, 1, 1, 1, 1);
    e.sel.drag.start = Pos::new(StoryRef::Body, Path(vec![0, 1, 0, 1]), 0);
    action(&mut e, "table.toText");
    assert!(e.doc.body[..2].iter().all(|b| b.as_table().is_some()));
    assert_eq!(e.doc.body[2].as_para().unwrap().text, "\tr");
    assert_eq!(e.sel.drag.end.path, Path::top(2));
}

#[test]
fn subdividing_a_four_row_merge_reuses_existing_rows() {
    for groups in [2, 4] {
        let mut e = convert("p\tq\nr\ts\nt\tu\nv\tw", json!({}));
        area(&mut e, 0, 0, 3, 0);
        action(&mut e, "table.merge");
        if groups == 4 {
            run(&mut e, "caret.set", json!({"pos":at(2,0,0)}));
        }
        run(&mut e, "table.split", json!({"rows":groups,"columns":4/groups}));
        let t = grid(&e);
        assert_eq!(t.rows.len(), 4);
        for (i, row) in t.rows.iter().enumerate() {
            let mark = if groups == 4 {
                VMerge::None
            } else if i % 2 == 0 {
                VMerge::Restart
            } else {
                VMerge::Continue
            };
            assert!(row.cells[..4 / groups].iter().all(|cell| cell.props.vmerge == mark));
            assert!(row.cells.iter().all(|cell| cell.span() == 1));
        }
    }
    for end in [0, 1] {
        let mut e = convert(PAIRS, json!({}));
        area(&mut e, 0, 0, 1, 0);
        action(&mut e, "table.merge");
        area(&mut e, 0, 0, 1, end);
        run(&mut e, "table.split", json!({"columns":2,"mergeFirst":false}));
        assert_eq!(grid(&e).grid.len(), 3 + end as usize);
        assert!(grid(&e).rows[1].cells[..2].iter().all(|c| c.props.vmerge == VMerge::Continue));
    }
}
