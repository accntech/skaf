use super::*;
use serde_json::Value;
use skaf_docs_layout::Placed;
use skaf_docs_model::{
    Document, Table,
    props::TextDirection::{self, Down, Horizontal, Up},
};
fn act(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
fn grid(edit: &mut Session, rows: usize, cols: usize) {
    run(edit, "insert.table", json!({"rows":rows,"cols":cols}));
}
fn typing(edit: &mut Session, value: &str) {
    run(edit, "text.insert", json!({"text":value}));
}
fn first(edit: &Session) -> &Table {
    edit.doc.body.iter().find_map(|b| b.as_table()).unwrap()
}
fn row_pages(edit: &mut Session, block: u32) -> Vec<usize> {
    edit.layout()
        .pages
        .iter()
        .enumerate()
        .filter_map(|(page, data)| {
            data.items.iter().any(|item| matches!(item,Placed::Lines{path,..} if path.0.starts_with(&[block,1]))).then_some(page)
        })
        .collect()
}

#[test]
fn disabling_breaks_moves_a_selected_row_intact_to_the_next_page() {
    let (mut edit, index) = (0..80)
        .find_map(|num| {
            let start = (0..num).map(|i| format!("Above {i}\n")).collect::<String>();
            let mut edit = Session::new(Document::from_text(&start));
            act(&mut edit, "caret.docEnd");
            grid(&mut edit, 3, 1);
            typing(&mut edit, "Heading");
            act(&mut edit, "text.tab");
            for i in 0..12 {
                typing(&mut edit, &format!("Detail {i}"));
                act(&mut edit, "text.newParagraph");
            }
            let (path, _, _) = edit.sel.drag.end.path.cell().unwrap();
            let index = path.0[0];
            (row_pages(&mut edit, index).len() == 2).then_some((edit, index))
        })
        .expect("a row crossing the first page break");
    act(&mut edit, "table.selectTable");
    run(&mut edit, "table.properties", json!({"allowBreak":false}));
    assert_eq!(row_pages(&mut edit, index), [1]);
}

fn direction(edit: &Session) -> Vec<TextDirection> {
    first(edit).rows[0].cells.iter().map(|c| c.props.text_direction).collect()
}
#[test]
fn turning_a_cell_cycles_the_display_and_applies_to_the_selection() {
    let mut edit = s();
    grid(&mut edit, 1, 3);
    typing(&mut edit, "Vertical");
    let placed = |edit: &mut Session| {
        edit.layout().pages[0].items.iter().find_map(|item| match item {
            Placed::Lines { para, turn, .. } if para.lines.first().is_some_and(|l| l.stop > 0) => Some(*turn),
            _ => None,
        })
    };
    for (i, expected) in [Horizontal, Down, Up, Horizontal].into_iter().enumerate() {
        if i > 0 {
            act(&mut edit, "table.textDirection");
        }
        assert_eq!(direction(&edit), [expected, Horizontal, Horizontal]);
        assert_eq!(placed(&mut edit), Some(expected));
    }
    let anchor = edit.sel.drag.end.clone();
    let mut end = anchor.clone();
    end.path.0[2] = 1;
    end.off = 0;
    edit.sel = crate::Selection::new(anchor, end);
    act(&mut edit, "table.textDirection");
    assert_eq!(direction(&edit), [Down, Down, Horizontal]);
    run(&mut edit, "table.textDirection", json!({"value":"up"}));
    assert_eq!(direction(&edit), [Up, Up, Horizontal]);
    assert!(edit.run("table.textDirection", &json!({"value":"sideways"})).is_err());
    act(&mut edit, "edit.undo");
    assert_eq!(direction(&edit), [Down, Down, Horizontal]);
    let outside = edit.doc.end_of(StoryRef::Body);
    assert!(outside.path.cell().is_none());
    edit.set_selection(crate::Selection::caret(outside));
    assert!(edit.run("table.textDirection", &json!({})).is_err());
}

#[test]
fn single_page_handles_match_the_pointer_targets() {
    use crate::cmd::{table_mouse, table_resize};
    let mut edit = s();
    grid(&mut edit, 2, 2);
    let layout = edit.layout();
    let (key, _, _) = edit.sel.drag.end.path.cell().unwrap();
    let story = StoryRef::Body;
    let (move_handle, resize_handle) = table_mouse::caret_handles(&layout, &edit.doc, story, &key, 0);
    let (pickup, resize) = (move_handle.unwrap(), resize_handle.unwrap());
    let (_, x, y) = table_mouse::corner(&layout, story, &key).unwrap();
    assert!(pickup.right() <= x && pickup.bottom() <= y);
    assert!(resize.x > pickup.right() && resize.y > pickup.bottom());
    let center = |r: skaf_docs_geom::Rect| (r.x + r.w / 2., r.y + r.h / 2.);
    let (x, y) = center(pickup);
    let target = table_mouse::handle_table(&layout, &edit.doc, story, 0, x, y, 4.).unwrap();
    assert_eq!(table_mouse::handle(&target), pickup);
    let (x, y) = center(resize);
    assert_eq!(table_resize::table_under(&layout, &edit.doc, 0, x, y, 4.).unwrap().handle(), resize);
    assert_eq!(table_mouse::caret_handles(&layout, &edit.doc, story, &key, 1), (None, None));
}

#[test]
fn handle_display_tracks_the_first_and_last_page_with_or_without_a_repeated_header() {
    for repeat in [true, false] {
        let mut edit = s();
        if repeat {
            grid(&mut edit, 65, 2);
            run(&mut edit, "table.properties", json!({"headerRow":true}));
        } else {
            grid(&mut edit, 1, 1);
            for i in 0..84 {
                typing(&mut edit, &format!("detail {i}"));
                act(&mut edit, "text.newParagraph");
            }
        }
        let (path, _, _) = edit.sel.drag.end.path.cell().unwrap();
        let layout = edit.layout();
        let hits = |page: usize, row_index: Option<usize>| {
            layout.pages[page].items.iter().any(|item| matches!(item,Placed::Cell{table,row,..} if *table==path&&row_index.is_none_or(|n|*row==n)))
        };
        assert!(layout.pages.len() >= 2 && hits(1, Some(0)));
        let final_page = (0..layout.pages.len()).rfind(|&page| hits(page, None)).unwrap();
        for n in 0..layout.pages.len() {
            let (x, y) = crate::cmd::table_mouse::caret_handles(&layout, &edit.doc, StoryRef::Body, &path, n);
            assert_eq!((x.is_some(), y.is_some()), (n == 0, n == final_page));
        }
    }
}

#[test]
fn toggling_rtl_mirrors_columns_and_undoes_for_the_table_and_the_section() {
    let mut edit = s();
    grid(&mut edit, 1, 3);
    let x = |edit: &mut Session| {
        edit.layout().pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Cell { cell: 0, rect, .. } => Some(rect.x),
                _ => None,
            })
            .unwrap()
    };
    let left = x(&mut edit);
    act(&mut edit, "table.rtl");
    assert!(first(&edit).props.bidi_visual && x(&mut edit) > left + 100.);
    run(&mut edit, "table.rtl", json!({"value":true}));
    assert!(first(&edit).props.bidi_visual);
    run(&mut edit, "table.properties", json!({"rtl":false}));
    assert!(!first(&edit).props.bidi_visual);
    act(&mut edit, "edit.undo");
    assert!(first(&edit).props.bidi_visual);
    assert_eq!(act(&mut edit, "table.properties")["bidiVisual"], true);
    act(&mut edit, "layout.sectionRtl");
    assert!(crate::cmd::page::sect(&edit).rtl);
    run(&mut edit, "layout.sectionRtl", json!({"value":false}));
    assert!(!crate::cmd::page::sect(&edit).rtl);
    act(&mut edit, "edit.undo");
    assert!(crate::cmd::page::sect(&edit).rtl);
    let outside = edit.doc.end_of(StoryRef::Body);
    edit.set_selection(crate::Selection::caret(outside));
    assert!(edit.why_disabled("table.rtl").is_some());
}

#[test]
fn border_presets_write_explicit_none_to_disable_inherited_grid_rules() {
    let mut edit = s();
    grid(&mut edit, 2, 2);
    let count = |edit: &mut Session| {
        let mut points = [Vec::new(), Vec::new()];
        for item in &edit.layout().pages[0].items {
            if let Placed::Rule { x0, x1, y0, y1, .. } = item {
                for (i, (p, q)) in [(*x0, *x1), (*y0, *y1)].into_iter().enumerate() {
                    if (p - q).abs() < 1e-3 && !points[i].contains(&p) {
                        points[i].push(p);
                    }
                }
            }
        }
        points.map(|p| p.len())
    };
    assert_eq!(count(&mut edit), [3, 3]);
    for (request, want) in [("outside", [2, 2]), ("inside", [1, 1])] {
        run(&mut edit, "table.borders", json!({"kind":request}));
        assert_eq!(count(&mut edit), want);
        let borders = first(&edit).props.borders.unwrap();
        let gaps = if request == "outside" {
            vec![borders.seams[0], borders.seams[1]]
        } else {
            vec![borders.outer[0], borders.outer[2], borders.outer[3], borders.outer[1]]
        };
        assert!(gaps.iter().all(|b| b.is_some_and(|b| b.style == BorderStyle::None)));
    }
}
