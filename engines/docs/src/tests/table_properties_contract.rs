use super::*;
use document::{
    Document, Paragraph, PartKind, Path, Table,
    para::{Anchor, FloatAlign},
    props::{Align, HeightRule, TableFloat, VAlign},
};
use layout::Placed;
use serde_json::Value;
use units::Rect;

fn act(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
fn grid(edit: &mut Session, rows: usize, cols: usize) {
    run(edit, "insert.table", json!({"rows":rows,"cols":cols}));
}
fn first(edit: &Session) -> &Table {
    edit.doc.body.iter().find_map(|b| b.as_table()).unwrap()
}
fn typing(edit: &mut Session, value: &str) {
    run(edit, "text.insert", json!({"text":value}));
}
fn properties(edit: &mut Session, args: Value) -> Value {
    run(edit, "table.properties", args)
}
fn cell_rect(edit: &mut Session, row_index: usize, column: usize) -> Rect {
    edit.layout().pages[0]
        .items
        .iter()
        .find_map(|it| {
            if let Placed::Cell { rect, row, cell, .. } = it
                && *row == row_index
                && *cell == column
            {
                Some(*rect)
            } else {
                None
            }
        })
        .unwrap()
}

#[test]
fn autofit_uses_the_columns_contents_and_propagates_the_result_to_layout() {
    for (words, long) in [
        (vec!["X".to_owned(), "An extended description deserves more than one third of the available width. ".repeat(3), "Y".into()], true),
        (vec!["Key".to_owned(), "Counted".into()], false),
    ] {
        let mut edit = s();
        grid(&mut edit, if long { 2 } else { 1 }, words.len());
        let before = first(&edit).grid.clone();
        for (i, word) in words.iter().enumerate() {
            if i != 0 {
                act(&mut edit, "text.tab");
            }
            typing(&mut edit, word);
        }
        run(&mut edit, "table.autofit", json!({"mode":"contents"}));
        let table = first(&edit);
        let after = &table.grid;
        if long {
            for col in [0, 2] {
                assert!(after[col] < before[col] / 2.);
            }
            assert!(after[1] > before[1] * 1.5);
            let used = after.iter().sum::<f32>();
            let width = cmd::page::sect(&edit).text_width();
            assert!(used <= width + 0.5 && used > width - 1.);
            assert!(!table.props.fixed && table.props.width_pct.is_none());
            assert_eq!(table.rows[0].cells[1].props.width, None);
        } else {
            assert!(after[0] < after[1] && after[1] < 100.);
        }
        let first_width = cell_rect(&mut edit, 0, 0).w;
        let second_width = cell_rect(&mut edit, 0, 1).w;
        assert!(first_width < second_width);
        if long {
            let rendered = first_width + second_width + cell_rect(&mut edit, 0, 2).w;
            assert!((rendered - cmd::page::sect(&edit).text_width()).abs() < 1.);
        } else {
            assert!(second_width < 100.);
        }
    }
}

#[test]
fn contents_fit_follows_edits_after_reopening_and_fixed_freezes_the_result() {
    let mut edit = s();
    grid(&mut edit, 1, 2);
    typing(&mut edit, "X");
    run(&mut edit, "table.autofit", json!({"mode":"contents"}));
    let doc = docx::read(&docx::write(&edit.doc).unwrap()).unwrap();
    let mut edit = Session::new(doc);
    let start = Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0]), 0);
    run(&mut edit, "caret.set", json!({"pos":start}));
    let short = cell_rect(&mut edit, 0, 0).w;
    let extra = "A wider phrase with spaces ";
    typing(&mut edit, extra);
    assert!(cell_rect(&mut edit, 0, 0).w > short + 50.);
    for _ in extra.chars() {
        act(&mut edit, "text.backspace");
    }
    assert!((cell_rect(&mut edit, 0, 0).w - short).abs() < 0.5);
    typing(&mut edit, "Another wider phrase ");
    let live = cell_rect(&mut edit, 0, 0).w;
    run(&mut edit, "table.autofit", json!({"mode":"fixed"}));
    assert!((cell_rect(&mut edit, 0, 0).w - live).abs() < 0.5);
    typing(&mut edit, extra);
    assert!((cell_rect(&mut edit, 0, 0).w - live).abs() < 0.5);
}

#[test]
fn window_fit_preserves_uneven_columns_and_fixed_clears_percent_sizing() {
    let mut edit = s();
    grid(&mut edit, 1, 2);
    run(&mut edit, "table.columnWidth", json!({"width":80.}));
    let before = first(&edit);
    let share = before.grid[0] / before.total_width();
    run(&mut edit, "table.autofit", json!({"mode":"window"}));
    let available = cmd::page::sect(&edit).text_width();
    let window = cell_rect(&mut edit, 0, 0).w;
    assert!((window - available * share).abs() < 0.5);
    assert!((window + cell_rect(&mut edit, 0, 1).w - available).abs() < 0.5);

    let mut wider = docx::read(&docx::write(&edit.doc).unwrap()).unwrap();
    wider.last_section.page_w += 72.;
    let mut wider = Session::new(wider);
    assert!((cell_rect(&mut wider, 0, 0).w - (available + 72.) * share).abs() < 0.5);

    run(&mut edit, "table.autofit", json!({"mode":"fixed"}));
    assert!(first(&edit).props.fixed);
    assert_eq!(first(&edit).props.width_pct, None);
    assert!((cell_rect(&mut edit, 0, 0).w - window).abs() < 0.5);
    let mut doc = docx::read(&docx::write(&edit.doc).unwrap()).unwrap();
    doc.last_section.page_w += 72.;
    let mut reopened = Session::new(doc);
    assert!((cell_rect(&mut reopened, 0, 0).w - window).abs() < 0.5);
}

#[test]
fn fixed_fit_keeps_the_rendered_widths_of_an_rtl_table_with_cell_spacing() {
    let mut edit = s();
    grid(&mut edit, 1, 2);
    run(&mut edit, "table.columnWidth", json!({"width":90.}));
    properties(&mut edit, json!({"rtl":true,"widthPct":80.}));
    let story = edit.sel.drag.end.story;
    let address = edit.sel.drag.end.path.cell().unwrap().0;
    edit.doc.table_mut(story, &address).unwrap().props.cell_spacing = Some(12.);
    let before = [cell_rect(&mut edit, 0, 0).w, cell_rect(&mut edit, 0, 1).w];
    run(&mut edit, "table.autofit", json!({"mode":"fixed"}));
    for (column, width) in before.into_iter().enumerate() {
        assert!((cell_rect(&mut edit, 0, column).w - width).abs() < 0.5);
    }
}

#[test]
fn exact_height_and_width_update_geometry_and_undo_independently() {
    let mut edit = s();
    grid(&mut edit, 2, 2);
    run(&mut edit, "table.autofit", json!({"mode":"window"}));
    let original = first(&edit).clone();
    run(&mut edit, "table.columnWidth", json!({"width":102.}));
    run(&mut edit, "table.rowHeight", json!({"height":32.,"rule":"exact"}));
    let table = first(&edit);
    assert_eq!(table.grid[0], 102.);
    assert_eq!(table.rows[0].cells[0].props.width, Some(102.));
    assert!(table.props.width_pct.is_none());
    assert_eq!((table.rows[0].props.height, table.rows[0].props.height_rule), (Some(32.), HeightRule::Exact));
    let area = cell_rect(&mut edit, 0, 0);
    assert!((area.w - 102.).abs() < 0.5 && (area.h - 32.).abs() < 0.5);
    assert!(edit.run("table.rowHeight", &json!({"height":32.,"rule":"sideways"})).is_err());
    for _ in 0..2 {
        act(&mut edit, "edit.undo");
    }
    assert_eq!(first(&edit), &original);
}

#[test]
fn cell_size_boxes_apply_to_caret_column_and_whole_table() {
    let mut edit = s();
    grid(&mut edit, 3, 3);
    run(&mut edit, "table.autofit", json!({"mode":"window"}));
    let before = first(&edit).grid.clone();
    let heights = |v: &Session| first(v).rows.iter().map(|r| r.props.height).collect::<Vec<_>>();
    for (w, selection) in [(82., None), (69., Some("table.selectColumn"))] {
        if let Some(operation) = selection {
            act(&mut edit, operation);
        } else {
            run(&mut edit, "table.rowHeight", json!({"height":21.}));
        }
        run(&mut edit, "table.columnWidth", json!({"width":w}));
        assert_eq!(heights(&edit), [Some(21.), None, None]);
        assert_eq!(first(&edit).grid[0], w);
        assert_eq!(&first(&edit).grid[1..], &before[1..]);
    }
    let saved = first(&edit).clone();
    act(&mut edit, "table.selectTable");
    run(&mut edit, "table.rowHeight", json!({"height":42.}));
    assert_eq!(heights(&edit), [Some(42.); 3]);
    run(&mut edit, "table.columnWidth", json!({"width":92.}));
    assert_eq!(first(&edit).grid, [92.; 3]);
    assert!(first(&edit).rows.iter().flat_map(|r| &r.cells).all(|c| c.props.width == Some(92.)));
    for _ in 0..2 {
        act(&mut edit, "edit.undo");
    }
    assert_eq!(first(&edit), &saved);
}

#[test]
fn table_property_dialog_updates_related_fields_together_and_reports_its_values() {
    let mut edit = s();
    grid(&mut edit, 2, 2);
    let before = first(&edit).clone();
    properties(
        &mut edit,
        json!({
            "align":"center","indent":17.,"width":302.,"rowHeight":41.,"rowHeightRule":"exact",
            "allowBreak":false,"headerRow":true,"columnWidth":123.,"cellWidth":113.,"valign":"bottom",
        }),
    );
    let table = first(&edit);
    assert_eq!((table.props.align, table.props.indent, table.props.width), (Some(Align::Center), Some(17.), Some(302.)));
    let row = &table.rows[0];
    assert_eq!((row.props.height, row.props.height_rule), (Some(41.), HeightRule::Exact));
    assert!(row.props.cant_split && row.props.header);
    assert_eq!(table.grid[0], 123.);
    assert_eq!((row.cells[0].props.width, row.cells[0].props.valign), (Some(113.), Some(VAlign::Bottom)));
    let finished = table.clone();
    act(&mut edit, "edit.undo");
    assert_eq!(first(&edit), &before);
    act(&mut edit, "edit.redo");
    assert_eq!(first(&edit), &finished);
    let dialog = act(&mut edit, "table.properties");
    assert_eq!(dialog["align"], "center");
    assert_eq!(dialog["row"]["heightRule"], "exact");
    assert_eq!(dialog["columnWidth"], 123.);
    assert_eq!(dialog["cell"]["valign"], "bottom");
    properties(&mut edit, json!({"rowHeight":null}));
    assert_eq!(first(&edit).rows[0].props.height_rule, HeightRule::Auto);
    assert!(edit.run("table.properties", &json!({"valign":"middle"})).is_err());
}

#[test]
fn combined_properties_follow_the_selection_and_undo_as_a_group() {
    let mut edit = s();
    grid(&mut edit, 3, 2);
    let initial = first(&edit).clone();
    let split = |edit: &Session| first(edit).rows.iter().map(|r| r.props.cant_split).collect::<Vec<_>>();
    properties(&mut edit, json!({"allowBreak":false}));
    assert_eq!(split(&edit), [true, false, false]);
    act(&mut edit, "edit.undo");
    act(&mut edit, "table.selectTable");
    properties(&mut edit, json!({"allowBreak":false,"rowHeight":31.,"columnWidth":121.,"cellWidth":96.,"valign":"center"}));
    let t = first(&edit);
    assert_eq!(split(&edit), [true; 3]);
    assert!(t.rows.iter().all(|r| r.props.height == Some(31.)));
    assert_eq!(t.grid, [121., 121.]);
    assert!(t.rows.iter().flat_map(|r| &r.cells).all(|c| c.props.width == Some(96.) && c.props.valign == Some(VAlign::Center)));
    act(&mut edit, "edit.undo");
    assert_eq!(first(&edit), &initial);

    run(&mut edit, "caret.set", json!({"pos":Pos::new(StoryRef::Body,Path(vec![0,1,0,0]),0)}));
    act(&mut edit, "table.selectRow");
    properties(&mut edit, json!({"allowBreak":false}));
    assert_eq!(split(&edit), [false, true, false]);
    run(&mut edit, "caret.set", json!({"pos":Pos::new(StoryRef::Body,Path(vec![0,0,1,0]),0)}));
    act(&mut edit, "table.selectColumn");
    properties(&mut edit, json!({"columnWidth":126.}));
    assert_eq!(first(&edit).grid[1], 126.);
    assert_ne!(first(&edit).grid[0], 126.);
}

fn wrapping(edit: &mut Session, expected: bool) {
    assert_eq!(act(edit, "table.properties")["wrapping"], if expected { "around" } else { "none" });
    assert_eq!(first(edit).props.float.is_some(), expected);
}
fn wrap(edit: &mut Session, value: &str) {
    properties(edit, json!({"wrapping":value}));
}

#[test]
fn wrapping_aliases_validate_inputs_and_allow_only_top_level_body_floats() {
    let mut edit = s();
    grid(&mut edit, 2, 2);
    wrapping(&mut edit, false);
    wrap(&mut edit, "around");
    wrapping(&mut edit, true);
    for (cmd, state) in [("edit.undo", false), ("edit.redo", true)] {
        act(&mut edit, cmd);
        wrapping(&mut edit, state);
    }
    wrap(&mut edit, "none");
    wrapping(&mut edit, false);
    for matching in [false, true] {
        for (value, on) in [("around", true), ("none", false)] {
            properties(&mut edit, if matching { json!({"wrap":value,"wrapping":value}) } else { json!({"wrap":value}) });
            wrapping(&mut edit, on);
        }
    }
    for pair in [("around", "none"), ("none", "around")] {
        assert!(edit.run("table.properties", &json!({"wrapping":pair.0,"wrap":pair.1})).is_err());
    }
    for bad in [
        json!({"wrapping":"tight"}),
        json!({"wrap":"tight"}),
        json!({"wrapping":123}),
        json!({"wrap":true}),
        json!({"wrapping":[]}),
        json!({"wrap":{}}),
    ] {
        assert!(edit.run("table.properties", &bad).is_err(), "{bad}");
    }
    for header in [false, true] {
        if header {
            let id = edit.doc.add_part(PartKind::Header, vec![Arc::new(document::Block::Text(Paragraph::with_text("Head", Default::default())))]);
            edit.doc.last_section.headers.default = Some(id);
            edit.set_selection(crate::Selection::caret(edit.doc.start_of(StoryRef::part(id))));
        }
        grid(&mut edit, 1, 1);
        if !header {
            assert_eq!(edit.sel.drag.end.path.cell().unwrap().0.0.len(), 4);
        }
        assert!(matches!(edit.run("table.properties", &json!({"wrapping":"around"})), Err(crate::CmdError::Disabled(_))));
        assert!(edit.run("table.properties", &json!({"wrapping":"none"})).is_ok());
    }
}

#[test]
fn wrapping_preserves_custom_position_and_initializes_alignment_per_direction() {
    let mut edit = s();
    grid(&mut edit, 2, 2);
    let custom =
        TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Page, x: 44., y: 109., dist: [11., 13., 17., 19.], overlap: false, ..Default::default() };
    let path = edit.sel.drag.end.path.cell().unwrap().0;
    edit.doc.table_mut(StoryRef::Body, &path).unwrap().props.float = Some(custom);
    for args in [json!({"wrapping":"around"}), json!({"wrapping":"around","width":207.})] {
        properties(&mut edit, args);
        assert_eq!(first(&edit).props.float, Some(custom));
    }
    for (align, want) in [("center", Some(FloatAlign::Center)), ("right", Some(FloatAlign::End)), ("left", None)] {
        properties(&mut edit, json!({"align":align,"indent":19.}));
        let placed = first(&edit).props.float.unwrap();
        assert_eq!(placed.h_align, want);
        if want.is_none() {
            assert_eq!(placed.x, 19.);
        }
    }
    let adjusted = first(&edit).props.float;
    wrap(&mut edit, "none");
    wrapping(&mut edit, false);
    act(&mut edit, "edit.undo");
    assert_eq!(first(&edit).props.float, adjusted);

    run(&mut edit, "table.columnWidth", json!({"width":82.}));
    for rtl in [false, true] {
        for (align, alignment) in
            [("left", rtl.then_some(FloatAlign::End)), ("center", Some(FloatAlign::Center)), ("right", (!rtl).then_some(FloatAlign::End))]
        {
            let indent = if align == "left" && !rtl { 35. } else { 0. };
            properties(&mut edit, json!({"align":align,"rtl":rtl,"indent":indent,"wrapping":"none"}));
            let before = cell_rect(&mut edit, 0, 0).x;
            wrap(&mut edit, "around");
            assert_eq!(first(&edit).props.float.unwrap().h_align, alignment);
            assert!((cell_rect(&mut edit, 0, 0).x - before).abs() < 1., "{align} RTL {rtl}");
        }
    }
    properties(&mut edit, json!({"align":"center","rtl":false,"wrapping":"around"}));
    for rtl in [false, true] {
        properties(&mut edit, json!({"rtl":rtl}));
        assert_eq!(first(&edit).props.float.unwrap().h_align, Some(FloatAlign::Center));
    }
}

#[test]
fn wrapping_round_trips_default_anchors_and_stays_cleared_when_inline() {
    let mut edit = s();
    grid(&mut edit, 2, 2);
    wrap(&mut edit, "around");
    let package = |doc: &Document| docx::read(&docx::write(doc).unwrap()).unwrap();
    let mut opened = Session::new(package(&edit.doc));
    let position = opened.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
    let floats = first(&opened).props.float.unwrap();
    assert_eq!((floats.h_rel, floats.v_rel, floats.overlap), (Anchor::Column, Anchor::Paragraph, true));
    opened.set_selection(crate::Selection::caret(Pos::new(StoryRef::Body, Path(vec![position as u32, 0, 0, 0]), 0)));
    wrapping(&mut opened, true);
    wrap(&mut opened, "none");
    let reopened = Session::new(package(&opened.doc));
    assert!(first(&reopened).props.float.is_none());
}
