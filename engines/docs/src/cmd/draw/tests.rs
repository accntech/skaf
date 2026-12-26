use super::DrawMode;
use crate::Session;
use serde_json::{Value, json};
use skaf_docs_model::{
    Document, Pos, Rgb, StoryRef,
    freeform::InkTool,
    para::{InlineObject, ShapeKind, Wrap},
};

mod page_lookup;

fn canvas() -> Session {
    let mut session = Session::new(Document::new());
    call(&mut session, "document.setText", json!({"text": "Diagram notes.\nMeasurements and labels."}));
    session
}

fn call(session: &mut Session, name: &str, args: Value) -> Value {
    let result = session.run(name, &args);
    assert!(result.is_ok(), "{name}: {result:?}");
    result.unwrap_or_default()
}

fn click(session: &mut Session, name: &str) -> Value {
    call(session, name, json!({}))
}

fn drawings(doc: &Document) -> impl Iterator<Item = &InlineObject> {
    let objects = doc.body.iter().flat_map(|block| match block.as_para() {
        Some(p) => p.objects.as_slice(),
        None => &[],
    });
    objects.filter(|item| matches!(item, InlineObject::Shape { .. }))
}

fn ink_count(session: &Session) -> usize {
    drawings(&session.doc).filter(|shape| shape.ink().is_some()).count()
}

fn draw_stroke(session: &mut Session, points: impl serde::Serialize) -> Value {
    call(session, "draw.stroke", json!({"page": 0, "points": points}))
}

fn red_stroke(session: &mut Session, points: impl serde::Serialize) -> Value {
    call(session, "draw.stroke", json!({"page": 0, "points": points, "color": "A02030", "width": 2}))
}

fn lasso(session: &mut Session, x: f32, y: f32, right: f32, bottom: f32) -> u64 {
    call(session, "draw.lasso", json!({"page": 0, "points": [[x,y],[right,y],[right,bottom],[x,bottom]]}))["count"].as_u64().unwrap()
}

fn erase_at(session: &mut Session, command: &str, [x, y]: [f32; 2]) -> bool {
    session.run(command, &json!({"page":0,"x":x,"y":y})).is_ok()
}

fn close(actual: f32, expected: f32, tolerance: f32) {
    assert!((actual - expected).abs() < tolerance, "expected {expected}, saw {actual}");
}

fn position(result: &Value) -> Pos {
    serde_json::from_value(result["pos"].clone()).unwrap()
}

#[test]
fn pen_normalizes_points_and_bounds_and_undo_restores_body_text() {
    let mut sketch = canvas();
    let before = sketch.doc.plain_text(StoryRef::Body);
    let history = sketch.undo_depth();
    let received = red_stroke(&mut sketch, [[112., 103.], [153., 122.], [f64::NAN, 3.], [212., 108.]]);
    let rect = received["rect"].as_array().unwrap();
    assert_eq!((rect[0].as_f64(), rect[1].as_f64()), (Some(111.), Some(102.)));
    let objects: Vec<_> = drawings(&sketch.doc).collect();
    let [InlineObject::Shape { stroke, stroke_width, float, freeform: Some(path), .. }] = objects.as_slice() else {
        panic!("expected one pen stroke")
    };
    assert_eq!((*stroke, *stroke_width, float.wrap, path.ink), (Some(Rgb(160, 32, 48)), 2., Wrap::InFrontOfText, Some(InkTool::Pen)));
    assert_eq!(path.paths[0].pts, [[1., 1.], [42., 20.], [101., 6.]]);
    let placed = sketch.layout().object(&position(&received), 0).unwrap().rect;
    close(placed.x, 111., 0.01);
    close(placed.y, 102., 0.01);
    assert_eq!(sketch.undo_depth(), history + 1);
    click(&mut sketch, "edit.undo");
    assert_eq!(ink_count(&sketch), 0);
    assert_eq!(sketch.doc.plain_text(StoryRef::Body), before);

    call(&mut sketch, "draw.highlighter", json!({"color":"30BB21"}));
    draw_stroke(&mut sketch, [[92, 94]]);
    let objects: Vec<_> = drawings(&sketch.doc).collect();
    let [InlineObject::Shape { float, freeform: Some(path), stroke, .. }] = objects.as_slice() else { panic!("expected one highlighter stroke") };
    assert_eq!((float.wrap, path.ink, *stroke), (Wrap::BehindText, Some(InkTool::Highlighter), Some(Rgb(48, 187, 33))));
    assert!(path.alpha < 1.);
    for bad in [json!({"page":99,"points":[[2,3]]}), json!({"page":0,"points":[["bad",2],[3]]}), json!({"page":0,"points":[[2,3]],"tool":"crayon"})] {
        assert!(sketch.run("draw.stroke", &bad).is_err(), "{bad}");
    }
    assert_eq!(ink_count(&sketch), 1);
}

fn straight_ink(turn: bool) -> Session {
    let mut sketch = canvas();
    red_stroke(&mut sketch, [[118, 116], [218, 116]]);
    if turn {
        call(&mut sketch, "select.objects", json!({"index":0}));
        call(&mut sketch, "arrange.rotation", json!({"degrees":90}));
    }
    sketch
}

#[test]
fn eraser_respects_hidden_ink_and_without_a_point_changes_the_tool() {
    let mut sketch = straight_ink(false);
    assert!(!erase_at(&mut sketch, "draw.eraser", [168., 150.]));
    assert_eq!(ink_count(&sketch), 1);
    assert_eq!(click(&mut sketch, "review.hideInk")["value"], true);
    assert!(sketch.view.hide_ink);
    assert!(!erase_at(&mut sketch, "draw.eraser", [168., 117.]));
    call(&mut sketch, "review.hideInk", json!({"value":false}));
    assert!(erase_at(&mut sketch, "draw.eraser", [168., 117.]));
    assert_eq!(ink_count(&sketch), 0);
    click(&mut sketch, "draw.eraser");
    assert_eq!(sketch.view.draw.mode, DrawMode::Eraser);
    call(&mut sketch, "draw.pencil", json!({"width":1e9}));
    assert_eq!((sketch.view.draw.mode, sketch.view.draw.pencil.width()), (DrawMode::Pen(InkTool::Pencil), super::MAX_WIDTH));
    click(&mut sketch, "draw.select");
    assert_eq!(sketch.view.draw.mode, DrawMode::Select);
}

#[test]
fn both_eraser_commands_follow_a_strokes_rotated_geometry() {
    for (command, hit) in [("draw.erase", [168., 76.]), ("draw.eraser", [168., 156.])] {
        let mut sketch = straight_ink(true);
        assert!(!erase_at(&mut sketch, command, [128., 116.]));
        assert_eq!(ink_count(&sketch), 1);
        assert!(erase_at(&mut sketch, command, hit));
        assert_eq!(ink_count(&sketch), 0);
    }
    let mut hidden = straight_ink(true);
    call(&mut hidden, "review.hideInk", json!({"value":true}));
    assert!(!erase_at(&mut hidden, "draw.erase", [168., 76.]));
}

#[test]
fn lasso_hits_rotated_ink_only_at_its_current_orientation() {
    let mut sketch = straight_ink(true);
    assert_eq!(lasso(&mut sketch, 108., 111., 228., 121.), 0);
    assert_eq!(lasso(&mut sketch, 158., 56., 178., 176.), 1);
}

#[test]
fn point_eraser_mutation_is_dirty_and_undoable_once() {
    let mut sketch = straight_ink(false);
    sketch.dirty = false;
    let depth = sketch.undo_depth();
    assert!(erase_at(&mut sketch, "draw.eraser", [168., 117.]));
    assert!(sketch.dirty);
    assert_eq!((ink_count(&sketch), sketch.undo_depth()), (0, depth + 1));
    click(&mut sketch, "edit.undo");
    assert_eq!(ink_count(&sketch), 1);
    click(&mut sketch, "edit.redo");
    assert_eq!(ink_count(&sketch), 0);
}

#[test]
fn lasso_move_recolor_and_delete_keep_the_selection_until_an_unrelated_edit() {
    let mut sketch = canvas();
    draw_stroke(&mut sketch, [[111, 111], [151, 121]]);
    draw_stroke(&mut sketch, [[311, 311], [351, 321]]);
    click(&mut sketch, "draw.lasso");
    assert_eq!(sketch.view.draw.mode, DrawMode::Lasso);
    assert_eq!(lasso(&mut sketch, 90., 90., 210., 170.), 1);
    let selected = super::lasso_selection(&sketch).unwrap().items[0].clone();
    let before = sketch.layout().object(&selected, 0).unwrap().rect;
    let depth = sketch.undo_depth();
    call(&mut sketch, "draw.lassoMove", json!({"dx":23,"dy":-12}));
    let recolor = json!({"color":"2468A0"});
    call(&mut sketch, "draw.lassoColor", recolor.clone());
    let after = sketch.layout().object(&selected, 0).unwrap().rect;
    close(after.x, before.x + 23., 0.01);
    close(after.y, before.y - 12., 0.01);
    assert_eq!(drawings(&sketch.doc).filter(|shape| matches!(shape, InlineObject::Shape { stroke: Some(Rgb(36, 104, 160)), .. })).count(), 1);
    assert_eq!(sketch.undo_depth(), depth + 2);
    call(&mut sketch, "draw.lassoColor", recolor);
    assert_eq!(sketch.undo_depth(), depth + 2);
    assert_eq!(super::lasso_selection(&sketch).unwrap().items, [selected]);
    call(&mut sketch, "text.insert", json!({"text":"N"}));
    assert!(super::lasso_selection(&sketch).is_none());
    assert_eq!(lasso(&mut sketch, 80., 80., 260., 180.), 1);
    click(&mut sketch, "draw.lassoDelete");
    assert_eq!(ink_count(&sketch), 1);
    assert!(super::lasso_selection(&sketch).is_none());
    assert!(sketch.run("draw.lassoMove", &json!({"dx":1,"dy":1})).is_err());
    assert!(sketch.run("draw.lasso", &json!({"page":0,"points":[[1,1],[2,2]]})).is_err());
    let dense: Vec<_> = (0..20_000).map(|i| [i % 600, i / 40]).collect();
    let _ = sketch.run("draw.lasso", &json!({"page":0,"points":dense}));
}

fn segment(a: [f32; 2], b: [f32; 2], count: usize) -> impl Iterator<Item = [f32; 2]> {
    (0..count).map(move |index| {
        let t = index as f32 / count as f32;
        std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * t)
    })
}

fn ring(x: f32, y: f32, w: f32, h: f32) -> Vec<[f32; 2]> {
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h], [x, y]];
    corners.windows(2).flat_map(|edge| segment(edge[0], edge[1], 11)).chain([corners[0]]).collect()
}

fn recognition(session: &mut Session, enabled: bool) {
    call(session, "draw.inkToShape", json!({"value":enabled}));
}

#[test]
fn recognized_rectangle_and_selected_ellipse_replace_ink_but_scribble_stays() {
    let mut sketch = canvas();
    assert_eq!(click(&mut sketch, "draw.inkToShape")["value"], true);
    let steps = sketch.undo_depth();
    let output = red_stroke(&mut sketch, ring(105., 112., 126., 64.));
    assert_eq!(output["shape"], "rectangle");
    assert_eq!(sketch.undo_depth(), steps + 1);
    let at = position(&output);
    let object = sketch.doc.para_at(&at).unwrap().object_at(at.off).unwrap();
    let InlineObject::Shape { kind, w, h, stroke, stroke_width, freeform, .. } = object else { panic!("expected rectangle") };
    assert_eq!((*kind, *stroke, *stroke_width, freeform.is_none()), (ShapeKind::Rectangle, Some(Rgb(160, 32, 48)), 2., true));
    close(*w, 126., 2.);
    close(*h, 64., 2.);
    let bounds = sketch.layout().object(&at, 0).unwrap().rect;
    close(bounds.x, 105., 2.);
    close(bounds.y, 112., 2.);
    assert!(draw_stroke(&mut sketch, [[300, 302], [320, 342], [340, 302], [360, 342], [380, 302]])["shape"].is_null());
    assert_eq!(ink_count(&sketch), 1);
    recognition(&mut sketch, false);
    let oval: Vec<_> = (0..=48).map(|i| std::f32::consts::TAU * i as f32 / 48.).map(|a| [211. + 50. * a.cos(), 501. + 30. * a.sin()]).collect();
    draw_stroke(&mut sketch, oval);
    assert_eq!(ink_count(&sketch), 2);
    lasso(&mut sketch, 141., 451., 281., 551.);
    assert_eq!(click(&mut sketch, "draw.inkToShape")["converted"][0]["shape"], "ellipse");
    assert_eq!(ink_count(&sketch), 1);
    assert!(!sketch.view.draw.ink_to_shape);
}

fn shaft(y: f32) -> Vec<[f32; 2]> {
    segment([110., y], [310., y], 40).chain([[310., y]]).collect()
}

const OPEN_HEAD: [[f32; 2]; 3] = [[284., 286.], [310., 301.], [284., 316.]];

fn assert_arrow(doc: &Document, flip_h: bool) {
    let all: Vec<_> = drawings(doc).collect();
    assert!(
        matches!(all.as_slice(), [InlineObject::Shape { kind: ShapeKind::StraightConnector, extra, float, .. }]
            if extra.arrow_end && !extra.arrow_start && float.flip_h == flip_h && !float.flip_v),
        "{all:?}"
    );
}

#[test]
fn continuous_diagonal_arrow_keeps_its_tip_and_flip_after_docx_round_trip() {
    let mut sketch = canvas();
    recognition(&mut sketch, true);
    let tail = [313., 199.];
    let tip = [113., 299.];
    let head = |offset: f32| {
        let angle: f32 = (-100_f32).atan2(200.) + offset;
        [tip[0] + 30. * angle.cos(), tip[1] + 30. * angle.sin()]
    };
    let points: Vec<_> = segment(tail, tip, 20).chain([tip, head(0.5), tip, head(-0.5)]).collect();
    let result = red_stroke(&mut sketch, points);
    assert_eq!(result["shape"], "arrow");
    assert_arrow(&sketch.doc, true);
    let at = position(&result);
    let InlineObject::Shape { w, h, stroke, stroke_width, freeform, .. } = sketch.doc.para_at(&at).unwrap().object_at(at.off).unwrap() else {
        panic!("one arrow")
    };
    close(*w, 200., 1.);
    close(*h, 100., 1.);
    assert_eq!((*stroke, *stroke_width, freeform.is_none()), (Some(Rgb(160, 32, 48)), 2., true));
    let reread = skaf_docs_docx::read(&skaf_docs_docx::write(&sketch.doc).unwrap()).unwrap();
    assert_arrow(&reread, true);
}

#[test]
fn a_following_head_pairs_in_one_undo_step_and_returns_the_arrows_bounds() {
    let mut sketch = canvas();
    recognition(&mut sketch, true);
    assert_eq!(red_stroke(&mut sketch, shaft(301.))["shape"], "line");
    let steps = sketch.undo_depth();
    let head = [[284., 286.], [297., 293.5], [310., 301.], [297., 308.5], [284., 316.]];
    let result = draw_stroke(&mut sketch, head);
    assert_eq!(result["shape"], "arrow");
    assert_eq!((ink_count(&sketch), sketch.undo_depth()), (0, steps + 1));
    assert_arrow(&sketch.doc, false);
    let at = position(&result);
    let InlineObject::Shape { kind: ShapeKind::StraightConnector, w, stroke, stroke_width, .. } =
        sketch.doc.para_at(&at).unwrap().object_at(at.off).unwrap()
    else {
        panic!("arrow position")
    };
    close(*w, 200., 1.);
    assert_eq!((*stroke, *stroke_width), (Some(Rgb(160, 32, 48)), 2.));
    let rect = sketch.layout().object(&at, 0).unwrap().rect;
    close(rect.x, 110., 1.);
    close(rect.y, 301., 1.);
    let reported = result["rect"].as_array().unwrap();
    assert_eq!(reported.len(), 4);
    for (actual, expected) in [rect.x, rect.y, rect.w, rect.h].into_iter().zip(reported) {
        close(actual, expected.as_f64().unwrap() as f32, 0.5);
    }
    let saved = skaf_docs_docx::read(&skaf_docs_docx::write(&sketch.doc).unwrap()).unwrap();
    assert_arrow(&saved, false);
    click(&mut sketch, "edit.undo");
    let objects: Vec<_> = drawings(&sketch.doc).collect();
    let [InlineObject::Shape { kind: ShapeKind::Freeform, extra, .. }] = objects.as_slice() else { panic!("expected original shaft") };
    assert!(!extra.arrow_end);
    assert_eq!(ink_count(&sketch), 0);
}

#[test]
fn closed_head_at_start_and_open_head_drawn_first_pair_but_distant_head_does_not() {
    let mut sketch = canvas();
    recognition(&mut sketch, true);
    draw_stroke(&mut sketch, shaft(301.));
    let triangle = [[110., 301.], [123., 293.5], [136., 286.], [136., 301.], [136., 316.], [123., 308.5], [110., 301.]];
    assert_eq!(draw_stroke(&mut sketch, triangle)["shape"], "arrow");
    assert_arrow(&sketch.doc, true);

    let mut sketch = canvas();
    recognition(&mut sketch, true);
    assert!(draw_stroke(&mut sketch, OPEN_HEAD)["shape"].is_null());
    assert_eq!(draw_stroke(&mut sketch, shaft(301.))["shape"], "arrow");
    assert_eq!(ink_count(&sketch), 0);
    assert_arrow(&sketch.doc, false);

    let mut sketch = canvas();
    recognition(&mut sketch, true);
    draw_stroke(&mut sketch, shaft(301.));
    assert!(draw_stroke(&mut sketch, [[184., 385.], [210., 400.], [184., 415.]])["shape"].is_null());
    assert_eq!(ink_count(&sketch), 1);
    assert!(drawings(&sketch.doc).all(|shape| !matches!(shape, InlineObject::Shape { kind: ShapeKind::StraightConnector, .. })));
}

fn conversion_names(result: &Value) -> impl Iterator<Item = &str> {
    result["converted"].as_array().unwrap().iter().filter_map(|item| item["shape"].as_str())
}

#[test]
fn lasso_converts_arrow_and_rectangle_and_undo_restores_the_three_ink_strokes() {
    let mut sketch = canvas();
    call(&mut sketch, "draw.stroke", json!({"page":0,"points":shaft(301.),"color":"2468A0"}));
    draw_stroke(&mut sketch, OPEN_HEAD);
    draw_stroke(&mut sketch, ring(110., 401., 120., 60.));
    assert_eq!(ink_count(&sketch), 3);
    let depth = sketch.undo_depth();
    lasso(&mut sketch, 88., 264., 352., 482.);
    let output = click(&mut sketch, "draw.inkToShape");
    let names: Vec<_> = conversion_names(&output).collect();
    assert!(names.contains(&"arrow") && names.contains(&"rectangle"), "{names:?}");
    assert_eq!((ink_count(&sketch), drawings(&sketch.doc).count()), (0, 2));
    assert!(drawings(&sketch.doc).any(
        |shape| matches!(shape,InlineObject::Shape {kind:ShapeKind::StraightConnector,extra,stroke:Some(Rgb(36,104,160)),..} if extra.arrow_end)
    ));
    click(&mut sketch, "draw.lassoDelete");
    assert_eq!(drawings(&sketch.doc).count(), 0);
    click(&mut sketch, "edit.undo");
    assert_eq!(drawings(&sketch.doc).count(), 2);
    click(&mut sketch, "edit.undo");
    assert_eq!((ink_count(&sketch), sketch.undo_depth()), (3, depth));
}

#[test]
fn crowded_lasso_converts_many_shafts_with_at_most_two_recognitions_per_stroke() {
    let mut sketch = canvas();
    draw_stroke(&mut sketch, shaft(301.));
    draw_stroke(&mut sketch, OPEN_HEAD);
    let count = 40;
    for index in 0..count {
        draw_stroke(&mut sketch, shaft(421. + index as f32 * 2.));
    }
    lasso(&mut sketch, 88., 264., 352., 565.);
    super::super::ink_shape::RECOGNISED.with(|c| c.set(0));
    let output = click(&mut sketch, "draw.inkToShape");
    let calls = super::super::ink_shape::RECOGNISED.with(std::cell::Cell::get);
    assert!(calls <= 2 * (count + 2), "{calls}");
    let names: Vec<_> = conversion_names(&output).collect();
    assert_eq!(names.iter().filter(|&&name| name == "arrow").count(), 1);
    assert_eq!(names.iter().filter(|&&name| name == "line").count(), count);
    assert_eq!(ink_count(&sketch), 0);
}

#[test]
fn replay_uses_drawing_sequence_rather_than_vertical_position() {
    let mut sketch = canvas();
    for y in [415, 94] {
        draw_stroke(&mut sketch, [[109, y], [164, y]]);
    }
    let report = click(&mut sketch, "draw.replay");
    assert!(sketch.view.draw.replay);
    let orders: Vec<_> = report["strokes"].as_array().unwrap().iter().map(|item| item["order"].as_u64().unwrap()).collect();
    assert_eq!(orders, [1, 2]);
    let y: Vec<_> = super::strokes_in_drawing_order(&mut sketch).iter().map(|(_, item)| item.rect.y).collect();
    assert!(y[0] > y[1]);
    assert_eq!(click(&mut sketch, "draw.replay")["replaying"], false);
    assert!(canvas().run("draw.replay", &json!({})).is_err());
}

#[test]
fn pen_gallery_bounds_inputs_and_round_trips_only_valid_saved_entries() {
    let mut sketch = canvas();
    let output = call(&mut sketch, "draw.addPen", json!({"kind":"highlighter","color":"3CB040","width":1e9}));
    assert_eq!(output["pen"], json!({"kind":"highlighter","color":"3CB040","width":super::MAX_WIDTH}));
    assert_eq!(sketch.view.draw.mode, DrawMode::Pen(InkTool::Highlighter));
    for invalid in [json!({"kind":"crayon"}), json!({"color":"blue"}), json!(5), Value::Null] {
        assert!(sketch.run("draw.addPen", &invalid).is_err(), "{invalid}");
    }
    for _ in 0..super::MAX_PENS + 3 {
        let _ = sketch.run("draw.addPen", &json!({}));
    }
    assert_eq!(sketch.view.draw.pens.len(), super::MAX_PENS);
    call(&mut sketch, "draw.removePen", json!({"index":0}));
    assert!(sketch.run("draw.removePen", &json!({"index":999})).is_err());
    let input = json!({"pens":[{"kind":"pencil","color":"5060A1","width":4},"junk",{"kind":"crayon"},{"width":"x"}],"inkToShape":true});
    let gallery: super::DrawState = serde_json::from_value(input).unwrap();
    assert_eq!(gallery.pens.len(), 2);
    assert_eq!((gallery.pens[0].kind, gallery.pens[0].color.hex(), gallery.pens[0].width()), (InkTool::Pencil, "5060A1".into(), 4.));
    assert!(gallery.ink_to_shape);
    let restored: super::DrawState = serde_json::from_value(serde_json::to_value(&gallery).unwrap()).unwrap();
    assert_eq!(restored.pens, gallery.pens);
}
