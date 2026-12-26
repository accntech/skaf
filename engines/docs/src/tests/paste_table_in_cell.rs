//! Clipboard behavior when the target is inside a table.
use crate::{Selection, Session, cmd::table::cell_text};
use serde_json::{Value, json};
use skaf_docs_model::{
    Block, Cell, CharProps, ContentControl, ControlKind, ControlLock, Document, InlineObject, Paragraph, PartKind, Path, Pos, StoryRef, Table,
    edit::Fragment,
    para::ShapeKind,
    para_block,
    props::{Align, Border, BorderStyle, Borders, CellMergeChange, CellProps, MergeMark, PropChange, Rgb, TextDirection, VAlign, VMerge},
};
use std::sync::Arc;

const BODY: StoryRef = StoryRef::Body;

fn grid(label: &str, (rows, cols): (usize, usize)) -> Table {
    let mut t = Table::new(rows, cols, cols as f32 * 100.);
    for (i, row) in t.rows.iter_mut().enumerate() {
        for (j, cell) in row.cells.iter_mut().enumerate() {
            cell.blocks = Document::from_text(&format!("{label}{i}{j}")).body;
        }
    }
    t
}

fn address(row: usize, column: usize) -> Pos {
    Pos::new(BODY, Path(vec![0, row as u32, column as u32, 0]), 0)
}

fn session(table: Table, cursor: (usize, usize)) -> Session {
    let mut d = Document::new();
    d.body = vec![Arc::new(Block::Grid(table)), para_block(Paragraph::new())];
    let mut s = Session::new(d);
    s.sel = Selection::caret(address(cursor.0, cursor.1));
    s
}

fn base(cursor: (usize, usize)) -> Session {
    session(grid("d", (3, 3)), cursor)
}

fn src(dims: (usize, usize)) -> Table {
    grid("c", dims)
}

fn clipboard(t: Table) -> Fragment {
    Fragment::new(vec![Block::Grid(t)], Default::default(), Default::default())
}

fn run(s: &mut Session, command: &str) -> Value {
    s.run(command, &json!({})).unwrap()
}

fn paste(s: &mut Session, table: Table, command: &str) {
    s.clipboard = Some(clipboard(table));
    run(s, command);
}

fn editing(s: &mut Session) -> &mut Table {
    s.doc.table_mut(BODY, &Path::top(0)).unwrap()
}

fn active(s: &Session) -> &Table {
    s.doc.table(BODY, &Path::top(0)).unwrap()
}

fn nested(cell: &Cell) -> impl Iterator<Item = &Table> {
    cell.blocks.iter().filter_map(|block| block.as_table())
}

fn contains_table(table: &Table) -> bool {
    table.rows.iter().flat_map(|row| &row.cells).any(|cell| nested(cell).next().is_some())
}

fn matrix(t: &Table) -> Vec<Vec<String>> {
    t.rows.iter().map(|row| row.cells.iter().map(cell_text).collect()).collect()
}

fn model_overlay((row, col): (usize, usize), shape: (usize, usize)) -> Vec<Vec<String>> {
    let mut expect = matrix(&grid("d", (3, 3)));
    let (height, width) = shape;
    expect.resize_with((row + height).max(3), Vec::new);
    for record in &mut expect {
        record.resize_with((col + width).max(3), String::new);
    }
    for (ri, record) in expect.iter_mut().skip(row).take(height).enumerate() {
        for (ci, slot) in record.iter_mut().skip(col).take(width).enumerate() {
            *slot = format!("c{ri}{ci}");
        }
    }
    expect
}

fn roundtrip(s: &Session) -> Document {
    let data = crate::io::save_bytes("clipboard.docx", &s.doc).unwrap();
    crate::io::open_bytes("clipboard.docx", &data).unwrap()
}

#[test]
fn selected_cells_use_the_selection_origin_then_fit_the_clipboard_rectangle() {
    for columns in [2, 3] {
        let mut s = base((1, 1));
        crate::cmd::table::extend_selection(&mut s, address(0, 0));
        let shape = s.cell_range().unwrap();
        assert_eq!((shape.rows, shape.cols, shape.stream), ((0, 1), (0, 1), false));
        let before = active(&s).clone();
        paste(&mut s, src((2, columns)), "edit.paste");
        let expected = model_overlay((0, 0), (2, columns));
        assert_eq!(matrix(active(&s)), expected);
        assert_eq!(s.sel, Selection::caret(address(0, 0)));
        assert!(s.cell_range().is_none());
        run(&mut s, "edit.undo");
        assert_eq!(*active(&s), before);
        run(&mut s, "edit.redo");
        assert_eq!(matrix(active(&s)), expected);
        assert_eq!(matrix(roundtrip(&s).table(BODY, &Path::top(0)).unwrap()), expected);
    }
    let mut s = base((0, 0));
    crate::cmd::table::extend_selection(&mut s, address(1, 1));
    s.run("edit.paste", &json!({"text":"New"})).unwrap();
    assert_eq!(matrix(active(&s)), [["New", "", "d02"], ["", "", "d12"], ["d20", "d21", "d22"]]);
}

#[test]
fn the_caret_column_distinguishes_row_insertion_from_overwrite() {
    for (target, shape, inserts, empty_paragraphs) in [
        ((0, 0), (3, 3), true, false),
        ((1, 0), (3, 3), true, false),
        ((1, 0), (1, 3), true, true),
        ((1, 2), (3, 3), false, false),
        ((2, 2), (3, 3), false, false),
        ((1, 0), (2, 1), false, false),
        ((2, 0), (2, 1), false, false),
        ((0, 1), (2, 2), false, false),
        ((0, 0), (1, 1), false, false),
        ((1, 2), (1, 1), false, false),
        ((2, 2), (1, 1), false, false),
    ] {
        let mut s = base(target);
        let original = active(&s).clone();
        let payload = src(shape);
        let mut expected = matrix(&original);
        if inserts {
            expected.splice(target.0..target.0, matrix(&payload));
        } else {
            expected = model_overlay(target, shape);
        }
        if empty_paragraphs {
            let blank = || Block::Text(Paragraph::new());
            s.clipboard = Some(Fragment::new(vec![blank(), Block::Grid(payload), blank()], Default::default(), Default::default()));
            run(&mut s, "edit.paste");
        } else {
            paste(&mut s, payload, "edit.paste");
        }
        assert_eq!(matrix(active(&s)), expected);
        assert!(active(&s).rows.iter().all(|row| row.cells.len() == expected[0].len()));
        assert_eq!(active(&s).grid.len(), expected[0].len());
        assert!(!contains_table(active(&s)));
        assert_eq!(s.doc.body.iter().filter(|block| block.as_table().is_some()).count(), 1);
        assert!(s.sel.is_collapsed());
        assert_eq!(s.sel.drag.end.path, address(target.0, target.1).path);
        let result = active(&s).clone();
        run(&mut s, "edit.undo");
        assert_eq!(*active(&s), original);
        run(&mut s, "edit.redo");
        assert_eq!(*active(&s), result);
        if shape == (3, 3) {
            assert_eq!(matrix(roundtrip(&s).table(BODY, &Path::top(0)).unwrap()), expected);
        }
    }
}

#[test]
fn history_paste_and_explicit_nesting_keep_whole_tables_in_order() {
    for column in [0, 1] {
        let mut s = base((1, column));
        for label in ["North", "South"] {
            let part = clipboard(grid(label, (1, 3)));
            s.clip_history.push(&part, &part.clipboard_text());
        }
        run(&mut s, "edit.pasteAllClipboard");
        let names: Vec<_> = nested(&active(&s).rows[1].cells[column]).map(|table| cell_text(&table.rows[0].cells[0])).collect();
        assert_eq!(names, ["North00", "South00"]);
        assert_eq!(active(&s).rows.len(), 3);
    }
    let mut s = base((1, 0));
    paste(&mut s, src((3, 3)), "edit.pasteNestedTable");
    assert_eq!(active(&s).rows.len(), 3);
    assert_eq!(nested(&active(&s).rows[1].cells[0]).count(), 1);
    assert_eq!(cell_text(&active(&s).rows[1].cells[1]), "d11");
    let mut outer = grid("outside", (1, 1));
    outer.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(grid("d", (3, 3)))), para_block(Paragraph::new())];
    let mut s = session(outer, (0, 0));
    s.sel = Selection::caret(Pos::new(BODY, Path(vec![0, 0, 0, 0, 1, 0, 0]), 0));
    paste(&mut s, src((3, 3)), "edit.paste");
    let inside = nested(&active(&s).rows[0].cells[0]).next().unwrap();
    assert_eq!(inside.rows.len(), 6);
    assert!(!contains_table(inside));
}

#[test]
fn picture_bytes_keep_their_identity_during_a_cell_overwrite() {
    let mut source = Document::new();
    let picture = super::tiny_png();
    let id = source.add_media(picture.clone(), "png");
    let image = InlineObject::Image {
        media: id.clone(),
        alt: "Clipboard picture".into(),
        w: 24.,
        h: 24.,
        float: Default::default(),
        crop: [0.; 4],
        fx: Default::default(),
        ole: None,
    };
    let mut t = src((1, 2));
    let mut p = Paragraph::new();
    p.insert_object(0, image, &Default::default()).unwrap();
    t.rows[0].cells[0].blocks = vec![para_block(p)];
    source.body = vec![Arc::new(Block::Grid(t))];
    let piece = source.copy_table_cells(BODY, &Path::top(0), (0, 0), (0, 1)).unwrap();
    for selection in [false, true] {
        let mut s = base((0, 1));
        if selection {
            crate::cmd::table::extend_selection(&mut s, address(0, 2));
        }
        let collision = vec![3, 1, 4];
        s.doc.media.insert(id.clone(), Arc::new(collision.clone()));
        let props = active(&s).rows[0].cells[1].props.clone();
        s.clipboard = Some(piece.clone());
        run(&mut s, "edit.paste");
        let t = active(&s);
        assert!(!contains_table(t));
        assert_eq!(t.rows[0].cells.len(), 3);
        assert_eq!(t.rows[0].cells[1].props, props);
        assert_eq!(cell_text(&t.rows[0].cells[0]), "d00");
        assert_eq!(cell_text(&t.rows[0].cells[2]), "c01");
        let [InlineObject::Image { media, .. }] = t.rows[0].cells[1].blocks[0].as_para().unwrap().objects.as_slice() else {
            panic!("inline image missing");
        };
        assert_ne!(media, &id);
        assert_eq!(s.doc.media[media].as_slice(), picture);
        assert_eq!(s.doc.media[&id].as_slice(), collision);
    }
}

fn tag(lock: bool) -> ContentControl {
    let mut entry = ContentControl::new(ControlKind::RichText);
    entry.tag = "Protected area".into();
    if lock {
        entry.lock = ControlLock::SdtContentLocked;
    }
    entry
}

#[test]
fn a_source_control_forces_nesting_and_retains_its_boundaries() {
    for in_row in [false, true] {
        for column in [0, 1] {
            let mut s = base((1, column));
            let mut source = src((2, 3));
            let wrapper = if in_row { &mut source.rows[0].boundary.edit() } else { &mut source.boundary.edit() };
            wrapper.open.push(tag(false));
            wrapper.end_markers.set(1);
            let original = wrapper.clone();
            paste(&mut s, source, "edit.paste");
            let result = nested(&active(&s).rows[1].cells[column]).next().unwrap();
            let controls = if in_row { &result.rows[0].boundary.markers() } else { &result.boundary.markers() };
            assert_eq!(*controls, &original);
        }
    }
}

#[test]
fn unsuitable_rectangles_fall_back_without_overwriting_the_parent_grid() {
    for variant in 0..9 {
        let mut s = base((1, 0));
        let payload = match variant {
            0 => {
                let mut t = src((2, 3));
                t.rows[0].cells[0].props.span = 2;
                t.rows[0].cells.remove(1);
                s.sel = Selection::caret(address(1, 1));
                t
            }
            1 => {
                let mut t = src((2, 3));
                t.rows[1].cells.pop();
                t
            }
            2 => {
                s.sel = Selection::caret(address(1, 2));
                src((1, 62))
            }
            3 => {
                let mut t = src((1, 1));
                t.rows[0].cells[0].blocks = vec![Arc::new(Block::Grid(src((1, 1))))];
                t
            }
            4 => {
                let row = &mut editing(&mut s).rows[1];
                row.cells[0].props.span = 2;
                row.cells.remove(1);
                src((1, 1))
            }
            5 => {
                *editing(&mut s) = grid("n", (3, 1));
                src((2, 3))
            }
            6 => {
                editing(&mut s).rows[2].cells[0].boundary.edit().end_markers.set(1);
                src((3, 1))
            }
            7 => {
                editing(&mut s).rows[0].props.exceptions = Some(Default::default());
                src((1, 1))
            }
            _ => {
                s.doc.settings.track_changes = true;
                src((3, 3))
            }
        };
        let columns = active(&s).grid.len();
        paste(&mut s, payload, "edit.paste");
        assert_eq!((active(&s).rows.len(), active(&s).grid.len()), (3, columns), "variant {variant}");
        assert!(contains_table(active(&s)), "variant {variant}");
    }
    let mut hollow = src((1, 1));
    hollow.rows[0].cells[0].blocks.clear();
    let mut s = base((1, 0));
    s.clipboard = Some(clipboard(hollow));
    let _ = s.run("edit.paste", &json!({}));
    assert_eq!(active(&s).rows.len(), 3);
}

#[test]
fn large_and_malformed_sources_obey_table_geometry_bounds() {
    let mut oversized = src((1, 1));
    oversized.grid = vec![1.; 30_000];
    oversized.rows[0].cells = (0..30_000).map(|_| Cell::empty()).collect();
    let mut empty = src((1, 1));
    empty.rows.clear();
    let mut absent = src((1, 1));
    absent.rows[0].cells.clear();
    for t in [oversized, empty, absent] {
        for cursor in [(0, 0), (2, 2)] {
            let mut s = base(cursor);
            s.clipboard = Some(clipboard(t.clone()));
            let _ = s.run("edit.paste", &json!({}));
            assert_eq!((active(&s).rows.len(), active(&s).grid.len()), (3, 3));
        }
    }
    let mut tall = src((1, 2));
    let line = tall.rows[0].clone();
    tall.rows.resize(30_000, line.clone());
    for (row, col) in [(0, 0), (2, 1)] {
        let mut s = base((row, col));
        paste(&mut s, tall.clone(), "edit.paste");
        let t = active(&s);
        assert_eq!(t.rows.len(), 30_000 + row);
        assert!(t.rows.iter().all(|item| item.cells.len() == t.grid.len()));
    }
    tall.rows.resize(skaf_docs_model::table::MAX_ROWS, line);
    let mut s = base((1, 1));
    s.clipboard = Some(clipboard(tall));
    let _ = s.run("edit.paste", &json!({}));
    assert_eq!(active(&s).rows.len(), 3);
    s.sel = Selection::caret(address(9, 9));
    s.clipboard = Some(clipboard(src((1, 1))));
    let _ = s.run("edit.paste", &json!({}));
    assert_eq!(active(&s).rows.len(), 3);
}

#[test]
fn replacement_cannot_cut_through_locked_content_in_cells_or_rows() {
    for mode in 0..4 {
        let mut s = base(if mode == 3 { (1, 1) } else { (0, 0) });
        let before = match mode {
            0 => {
                let mut part = grid("Nested", (1, 1));
                let wrapper = &mut part.rows[0].cells[0].boundary.edit();
                wrapper.open.push(tag(true));
                wrapper.end_markers.set(1);
                let content = vec![Arc::new(Block::Grid(part)), para_block(Paragraph::new())];
                editing(&mut s).rows[1].cells[0].blocks = content.clone();
                Some(content)
            }
            1 => {
                let mut content = Paragraph::new();
                for object in [InlineObject::ControlStart { control: Box::new(tag(true)) }, InlineObject::ControlEnd] {
                    content.insert_object(content.len(), object, &Default::default()).unwrap();
                    if content.objects.len() == 1 {
                        content.insert_text(content.len(), "Guarded", &Default::default()).unwrap();
                    }
                }
                let id = s.doc.add_part(PartKind::TextBox, vec![para_block(content)]);
                let mut anchor = Paragraph::with_text("Box", Default::default());
                let shape = InlineObject::Shape {
                    story: Some(id),
                    kind: ShapeKind::TextBox,
                    w: 72.,
                    h: 36.,
                    stroke_width: 0.75,
                    stroke: None,
                    fill: None,
                    float: Default::default(),
                    freeform: None,
                    effects: Default::default(),
                    extra: Default::default(),
                };
                anchor.insert_object(0, shape, &Default::default()).unwrap();
                let content = vec![para_block(anchor)];
                editing(&mut s).rows[1].cells[0].blocks = content.clone();
                Some(content)
            }
            2 => {
                let wrapped = editing(&mut s).rows[1].boundary.edit();
                wrapped.open.push(tag(true));
                wrapped.end_markers.set(1);
                Some(active(&s).rows[1].cells[0].blocks.clone())
            }
            _ => {
                let grid = editing(&mut s);
                grid.rows[0].boundary.edit().open.push(tag(true));
                grid.rows[2].boundary.edit().end_markers.set(1);
                None
            }
        };
        paste(&mut s, src((if mode == 3 { 1 } else { 2 }, 1)), "edit.paste");
        let t = active(&s);
        assert!(contains_table(t));
        if let Some(protected) = before {
            assert!(t.rows.iter().flat_map(|row| &row.cells).any(|cell| cell.blocks == protected), "mode {mode}");
        } else {
            let cell = &t.rows[1].cells[1];
            assert!(cell_text(cell).lines().any(|line| line == "d11"));
            assert!(nested(cell).next().is_some());
            assert_eq!(t.rows[0].boundary.markers().open[0].lock, ControlLock::SdtContentLocked);
            assert_eq!(t.rows[2].boundary.markers().end_markers.raw(), 1);
        }
    }
}

#[test]
fn a_placeholder_is_replaced_using_the_ordinary_paste_path() {
    for outside in [false, true] {
        let mut s = base((1, 0));
        let start = s.sel.drag.end.clone();
        run(&mut s, "developer.plainText");
        let range = s.doc.control_at(&s.sel.drag.end).unwrap();
        assert!(range.control.showing_placeholder);
        let placeholder = s.doc.para_at(&start).unwrap().text[range.content_start().off..range.end.off].to_owned();
        assert!(!placeholder.is_empty());
        if outside {
            assert_eq!(range.start, start);
            s.doc.control_mut(&start).unwrap().block = true;
            s.sel = Selection::caret(start);
        }
        paste(&mut s, src((if outside { 1 } else { 3 }, 3)), "edit.paste");
        let output = active(&s);
        assert_eq!(output.rows.len(), 3);
        let cell = &output.rows[1].cells[0];
        assert!(nested(cell).next().is_some());
        if outside {
            assert!(!cell_text(cell).contains(&placeholder));
        }
    }
}

fn style_cell(cell: &mut Cell, color: Rgb, source: bool) {
    let (border, width, align, direction, padding) = if source {
        (BorderStyle::Double, 1.5, VAlign::Bottom, TextDirection::Down, [3., 9., 3., 9.])
    } else {
        (BorderStyle::Single, 1., VAlign::Center, TextDirection::Horizontal, [2., 5., 2., 5.])
    };
    cell.props.shading = Some(color);
    cell.props.valign = Some(align);
    cell.props.text_direction = direction;
    cell.props.margins = Some(padding);
    cell.props.borders = Some(Borders::all(Border { style: border, color: None, metrics: From::from((width, 0.)) }));
}

fn formatting(props: &CellProps) -> (Option<Rgb>, Option<VAlign>, TextDirection, Option<[f32; 4]>, Option<Borders>) {
    (props.shading, props.valign, props.text_direction, props.margins, props.borders)
}

#[test]
fn paste_inherits_geometry_and_can_choose_the_formatting_source() {
    for (target, height, width, select, merge) in [
        ((1, 0), 3, 3, false, false),
        ((1, 1), 3, 3, false, false),
        ((0, 1), 3, 3, true, false),
        ((1, 0), 2, 3, false, true),
        ((1, 1), 2, 2, false, true),
        ((1, 0), 2, 3, false, false),
        ((1, 1), 2, 2, false, false),
    ] {
        let mut copy = src((height, width));
        let mut target_table = grid("d", (3, 3));
        for (i, row) in copy.rows.iter_mut().enumerate() {
            for (j, cell) in row.cells.iter_mut().enumerate() {
                style_cell(cell, Rgb(200, 10 * i as u8, 10 * j as u8), true);
                cell.props.width = Some(40.);
                let mut p = Paragraph::with_text(&cell_text(cell), CharProps { bold: Some(true), ..Default::default() });
                p.props.align = Some(Align::Right);
                cell.blocks = vec![para_block(p)];
            }
        }
        for (i, row) in target_table.rows.iter_mut().enumerate() {
            for (j, cell) in row.cells.iter_mut().enumerate() {
                style_cell(cell, Rgb(10 * i as u8, 128, 10 * j as u8), false);
                let mut p = Paragraph::with_text(&cell_text(cell), Default::default());
                p.props.align = Some(Align::Center);
                cell.blocks = vec![para_block(p)];
            }
        }
        let mut s = session(target_table.clone(), target);
        if select {
            crate::cmd::table::extend_selection(&mut s, address(1, 2));
        }
        paste(&mut s, copy.clone(), if merge { "edit.pasteMerge" } else { "edit.paste" });
        let actual = active(&s);
        assert!(!contains_table(actual));
        for (i, row) in copy.rows.iter().enumerate() {
            for (j, cell) in row.cells.iter().enumerate() {
                let fitted = &actual.rows[target.0 + i].cells[target.1 + j];
                let baseline = if target.1 == 0 { target.0 } else { target.0 + i };
                let record = if merge { &target_table.rows[baseline].cells[target.1 + j] } else { cell };
                assert_eq!(formatting(&fitted.props), formatting(&record.props));
                assert_eq!(fitted.props.width, target_table.rows[0].cells[0].props.width);
                assert_eq!(cell_text(fitted), cell_text(cell));
                let para = fitted.blocks[0].as_para().unwrap();
                assert_eq!(para.props.align, Some(if merge { Align::Center } else { Align::Right }));
                assert_eq!(para.runs[0].props.bold, Some(true));
            }
        }
        assert_eq!(actual.rows[0].cells[0], target_table.rows[0].cells[0]);
        run(&mut s, "edit.undo");
        assert_eq!(*active(&s), target_table);
    }
}

fn horizontal_merge(row: &mut skaf_docs_model::Row, count: usize) {
    row.cells.drain(1..count);
    row.cells[0].props.span = count as u32;
}

fn vertical_merge(table: &mut Table, start: usize, stop: usize, column: usize) {
    for (index, row) in table.rows[start..=stop].iter_mut().enumerate() {
        row.cells[column].props.vmerge = if index == 0 { VMerge::Restart } else { VMerge::Continue };
    }
}

#[test]
fn source_merges_are_retained_only_if_their_grid_is_valid_at_the_target() {
    for command in ["edit.paste", "edit.pasteMerge"] {
        let mut payload = src((2, 3));
        horizontal_merge(&mut payload.rows[0], 3);
        let mut s = base((1, 0));
        paste(&mut s, payload, command);
        let result = active(&s);
        assert_eq!(result.rows.len(), 5);
        assert!(!contains_table(result));
        assert_eq!(result.rows[1].cells.len(), 1);
        let merged = &result.rows[1].cells[0];
        assert_eq!((cell_text(merged), merged.span(), merged.props.width), ("c00".into(), 3, Some(300.)));
        assert_eq!(result.rows[2].cells.len(), 3);
        assert_eq!(matrix(result)[3], ["d10", "d11", "d12"]);
        run(&mut s, "edit.undo");
        assert_eq!(active(&s).rows.len(), 3);
    }
    for valid in [false, true] {
        let mut t = src((3, 3));
        if valid {
            vertical_merge(&mut t, 0, 1, 1);
        } else {
            t.rows[0].cells[1].props.vmerge = VMerge::Continue;
        }
        let mut s = base((1, 0));
        paste(&mut s, t, "edit.paste");
        let outcome = active(&s);
        if valid {
            assert_eq!(outcome.rows.len(), 6);
            assert!(!contains_table(outcome));
            assert!(outcome.rows[1..=4].iter().map(|row| row.cells[1].props.vmerge).eq([
                VMerge::Restart,
                VMerge::Continue,
                VMerge::None,
                VMerge::None
            ]));
        } else {
            assert_eq!(outcome.rows.len(), 3);
            assert!(contains_table(outcome));
        }
    }
}

#[test]
fn insertion_keeps_nearby_destination_merges_whole() {
    for (row, vert, width) in [(0, false, 2), (1, false, 1), (1, true, 2), (0, true, 2)] {
        let mut s = base((row, 0));
        let t = editing(&mut s);
        if vert {
            vertical_merge(t, 0, 1, 1);
        } else {
            let target = if row == 0 { 2 } else { 1 };
            horizontal_merge(&mut t.rows[target], 2);
        }
        paste(&mut s, src((width, 3)), "edit.paste");
        let out = active(&s);
        if vert && row == 1 {
            assert_eq!(out.rows.len(), 3);
            assert!(contains_table(out));
        } else {
            assert!(!contains_table(out));
            assert_eq!(out.rows.len(), 3 + width);
            if vert {
                assert_eq!(out.rows[2].cells[1].props.vmerge, VMerge::Restart);
            } else {
                assert_eq!(out.rows[if row == 0 { 4 } else { 2 }].cells[0].span(), 2);
            }
        }
    }
}

#[test]
fn row_insertion_does_not_copy_the_template_revision_history() {
    for merged_template in [true, false] {
        let mut s = base((1, 0));
        let template = &mut editing(&mut s).rows[1];
        if merged_template {
            horizontal_merge(template, 2);
        }
        for cell in &mut template.cells {
            cell.props.fmt_change = PropChange::boxed(0, CellProps { width: Some(41.), ..Default::default() });
            cell.props.merge_change = Some(CellMergeChange::new(0, Some(MergeMark::Restart), None));
        }
        let mut source = src((if merged_template { 1 } else { 2 }, 3));
        if !merged_template {
            horizontal_merge(&mut source.rows[0], 3);
        }
        let count = source.rows.len();
        paste(&mut s, source, "edit.paste");
        let table = active(&s);
        let incoming = table.rows[1..1 + count].iter().flat_map(|row| &row.cells);
        assert!(incoming.clone().all(|cell| cell.props.fmt_change.is_none() && cell.props.merge_change.is_none()));
        assert!(table.rows[1 + count].cells.iter().all(|cell| cell.props.fmt_change.is_some() && cell.props.merge_change.is_some()));
        assert_eq!(table.rows[1].cells.len(), if merged_template { 3 } else { 1 });
    }
}
