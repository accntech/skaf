//! Command coverage for editable decorative text and shape connections.
use serde_json::{Value, json};
use skaf_docs_model::{
    Document, Paragraph, Pos, StoryRef,
    connector::{ConnEnd, ShapeExtra, ends},
    para::{Anchor, Float, InlineObject, OBJ, ShapeKind, Wrap},
    para_block,
    wordart::{MAX_ADJ_VALUE, MAX_OUTLINE, TextEffects, TextFill},
};

use crate::Session;

fn command(editor: &mut Session, name: &str, input: Value) -> Value {
    editor.run(name, &input).unwrap_or_else(|error| panic!("{name} failed: {error}"))
}

const RECTANGLE: usize = "Body ".len();
const MIDDLE: usize = RECTANGLE + OBJ.len_utf8();
const FINAL: usize = MIDDLE + OBJ.len_utf8();

fn drawing(kind: ShapeKind, bounds: [f32; 4], turn: f32, connection: ShapeExtra) -> InlineObject {
    let [x, y, w, h] = bounds;
    InlineObject::Shape {
        kind,
        w,
        h,
        float: Float { x, y, rot: turn, h_rel: Anchor::Page, v_rel: Anchor::Page, wrap: Wrap::InFrontOfText, ..Default::default() },
        extra: connection,
        story: None,
        fill: None,
        stroke: None,
        stroke_width: 1.,
        freeform: None,
        effects: Default::default(),
    }
}

fn canvas(drawings: [InlineObject; 3]) -> Session {
    let mut paragraph = Paragraph::with_text("Body ", Default::default());
    for item in drawings {
        paragraph.push_object(item, &Default::default());
    }
    let mut document = Document::new();
    document.body = vec![para_block(paragraph)];
    Session::new(document)
}

fn joined() -> Session {
    canvas([
        drawing(ShapeKind::Rectangle, [100., 200., 72., 36.], 0., ShapeExtra { id: 1, ..Default::default() }),
        drawing(ShapeKind::Ellipse, [300., 200., 72., 36.], 0., ShapeExtra { id: 2, ..Default::default() }),
        drawing(
            ShapeKind::ElbowConnector,
            [0., 200., 72., 36.],
            0.,
            ShapeExtra { start: Some(ConnEnd::new(1, 3)), end: Some(ConnEnd::new(2, 2)), ..Default::default() },
        ),
    ])
}

fn select(editor: &mut Session, offset: usize) {
    let marker = Pos::body(0, offset);
    let paragraph = editor.doc.para_at(&marker).expect("shape paragraph");
    assert!(paragraph.object_at(marker.off).is_some(), "expected a shape marker at {offset}");
    let focus = Pos { off: marker.off + OBJ.len_utf8(), ..marker.clone() };
    command(editor, "select.range", json!({"anchor": marker, "focus": focus}));
}

fn object(editor: &Session, paragraph: usize, offset: usize) -> &InlineObject {
    editor.doc.para_at(&Pos::body(paragraph, offset)).unwrap().object_at(offset).unwrap()
}

fn details(editor: &Session, offset: usize) -> &ShapeExtra {
    let InlineObject::Shape { extra, .. } = object(editor, 0, offset) else { panic!("expected a shape") };
    extra
}

fn rounded((x, y): (f32, f32)) -> (f32, f32) {
    ((x * 100.).round() / 100., (y * 100.).round() / 100.)
}

fn connector_nodes(editor: &mut Session) -> ((f32, f32), (f32, f32)) {
    let bounds = editor.layout().object(&Pos::body(0, FINAL), 0).unwrap().rect;
    let InlineObject::Shape { float, .. } = object(editor, 0, FINAL) else { panic!("expected a connector") };
    let (from, to) = ends(bounds.x, bounds.y, bounds.w, bounds.h, float.flip_h, float.flip_v);
    (rounded(from), rounded(to))
}

#[test]
fn connected_nodes_follow_position_and_size_edits() {
    let mut editor = joined();
    select(&mut editor, RECTANGLE);
    command(&mut editor, "arrange.nudge", json!({"dy": 30}));
    let moved = ((172., 248.), (300., 218.));
    assert_eq!(connector_nodes(&mut editor), moved);

    select(&mut editor, MIDDLE);
    command(&mut editor, "arrange.bounds", json!({"width": 100, "height": 60}));
    assert_eq!(connector_nodes(&mut editor), (moved.0, (300., 230.)));

    command(&mut editor, "edit.undo", json!({}));
    assert_eq!(connector_nodes(&mut editor), moved);
}

#[test]
fn off_page_and_missing_targets_do_not_move_a_connector() {
    let mut editor = joined();
    let mut spare = object(&editor, 0, FINAL).clone();
    let InlineObject::Shape { extra, .. } = &mut spare else { panic!("expected a connector") };
    extra.end = Some(ConnEnd::new(404, 2));
    let mut second_page = Paragraph::new();
    second_page.props.page_break_before = Some(true);
    second_page.push_object(spare.clone(), &Default::default());
    editor.doc.body.push(para_block(second_page));
    editor.touch();

    select(&mut editor, RECTANGLE);
    command(&mut editor, "arrange.nudge", json!({"dx": 10, "dy": 30}));
    assert_eq!(editor.layout().pages.len(), 2);
    assert_eq!(object(&editor, 1, 0), &spare);
    assert_eq!(connector_nodes(&mut editor), ((182., 248.), (300., 218.)));

    command(&mut editor, "edit.undo", json!({}));
    assert_eq!(object(&editor, 1, 0), &spare);
}

#[test]
fn routing_a_stale_connection_is_itself_undoable() {
    let mut editor = joined();
    let before = connector_nodes(&mut editor);
    select(&mut editor, RECTANGLE);
    command(&mut editor, "arrange.nudge", json!({"dx": 0, "dy": 0}));
    assert_ne!(connector_nodes(&mut editor), before);
    assert_eq!(editor.undo_depth(), 1);
    command(&mut editor, "edit.undo", json!({}));
    assert_eq!(connector_nodes(&mut editor), before);
}

#[test]
fn dragging_endpoints_accepts_points_or_valid_shape_sites() {
    let mut editor = joined();
    select(&mut editor, FINAL);
    command(&mut editor, "shape.connect", json!({"end": {"x": 340, "y": 195}}));
    assert_eq!(details(&editor, FINAL).end, Some(ConnEnd::new(2, 0)));
    assert_eq!(connector_nodes(&mut editor).1, (336., 200.));

    command(&mut editor, "shape.connect", json!({"start": {"x": 20, "y": 30}}));
    assert!(details(&editor, FINAL).start.is_none());
    assert_eq!(connector_nodes(&mut editor).0, (20., 30.));

    command(&mut editor, "shape.connect", json!({"start": {"path": [0], "off": RECTANGLE, "site": 1}}));
    assert_eq!(connector_nodes(&mut editor).0, (100., 218.));
    for input in [json!({"path":[0], "off":RECTANGLE, "site":40}), json!({"path":[0], "off":FINAL})] {
        assert!(editor.run("shape.connect", &json!({"start": input})).is_err());
    }
    select(&mut editor, MIDDLE);
    command(&mut editor, "text.delete", json!({}));
    select(&mut editor, RECTANGLE);
    command(&mut editor, "arrange.nudge", json!({"dx": 1}));
}

fn line_nodes(editor: &mut Session, offset: usize) -> ((f32, f32), (f32, f32)) {
    let placement = editor.layout().object(&Pos::body(0, offset), 0).unwrap();
    let (bounds, turn) = (placement.rect, placement.spin.deg);
    let InlineObject::Shape { float, .. } = object(editor, 0, offset) else { panic!("expected a line") };
    let (a, b) = crate::cmd::connectors::page_ends(bounds, float.flip_h, float.flip_v, turn);
    (rounded(a), rounded(b))
}

#[test]
fn plain_lines_move_in_page_coordinates_without_attaching() {
    let mut editor = canvas([
        drawing(ShapeKind::Rectangle, [100., 200., 72., 36.], 0., ShapeExtra { id: 1, ..Default::default() }),
        drawing(ShapeKind::Line, [300., 300., 200., 0.], 0., ShapeExtra::default()),
        drawing(ShapeKind::Line, [300., 500., 200., 0.], 90., ShapeExtra::default()),
    ]);
    select(&mut editor, MIDDLE);
    command(&mut editor, "shape.connect", json!({"end": {"x":500, "y":350}}));
    assert_eq!(line_nodes(&mut editor, MIDDLE), ((300., 300.), (500., 350.)));
    command(&mut editor, "shape.connect", json!({"start": {"x":101, "y":217}}));
    assert_eq!(line_nodes(&mut editor, MIDDLE).0, (101., 217.));
    let line = details(&editor, MIDDLE);
    assert_eq!((line.start, line.end), (None, None));
    assert!(editor.run("shape.connect", &json!({"end":{"path":[0], "off":RECTANGLE}})).is_err());

    select(&mut editor, FINAL);
    assert_eq!(line_nodes(&mut editor, FINAL), ((400., 400.), (400., 600.)));
    command(&mut editor, "shape.connect", json!({"end": {"x":400, "y":650}}));
    assert_eq!(line_nodes(&mut editor, FINAL), ((400., 400.), (400., 650.)));
}

fn add_art(editor: &mut Session, args: Value) -> StoryRef {
    let reply = command(editor, "insert.wordArt", args);
    StoryRef::part(reply["story"].as_u64().unwrap().try_into().unwrap())
}

fn effects(editor: &Session, story: StoryRef) -> Option<&TextEffects> {
    editor.doc.para_at(&editor.doc.start_of(story)).unwrap().props_at(0).text_effects.as_deref()
}

#[test]
fn wordart_can_be_inserted_drawn_exported_and_restyled() {
    let mut editor = Session::new(Document::new());
    let story = add_art(&mut editor, json!({"text":"Hello", "style":"gradient", "transform":"textArchUp"}));
    assert_eq!(editor.doc.plain_text(story), "Hello");
    assert_eq!(editor.sel.drag.end, editor.doc.end_of(story));
    assert!(matches!(effects(&editor, story).unwrap().fill, Some(TextFill::Gradient { .. })));

    let layout = editor.layout();
    let display = skaf_docs_layout::display::page_display(&editor.doc, &layout.pages[0], &Default::default());
    assert!(display.iter().any(|item| matches!(item, skaf_docs_layout::display::Draw::Art { .. })));
    assert!(skaf_docs_pdf::export(&editor.doc, &Default::default()).unwrap().starts_with(b"%PDF"));

    command(&mut editor, "format.textEffects", json!({"outline": {"color":"C00000","width":1e9}, "glow": 5}));
    let appearance = effects(&editor, story).unwrap();
    assert_eq!(appearance.outline.unwrap().width, MAX_OUTLINE);
    assert!(appearance.fill.is_some() && appearance.glow.is_some());

    command(&mut editor, "wordArt.transform", json!({"preset":"textWave1", "adj":1e300}));
    let warp = details(&editor, 0).warp.as_ref().unwrap();
    assert_eq!((warp.preset.as_str(), warp.adj_value("adj")), ("textWave1", Some(MAX_ADJ_VALUE)));
    for (id, bad) in [
        ("wordArt.transform", json!({"preset":"textBogus"})),
        ("format.textEffects", json!({"style":"word"})),
        ("format.textEffects", json!({"glow":"much"})),
    ] {
        assert!(editor.run(id, &bad).is_err());
    }
    command(&mut editor, "wordArt.transform", json!({"preset":"none"}));
    assert!(details(&editor, 0).warp.is_none());
}

#[test]
fn effect_aliases_support_clearing_without_removing_other_properties() {
    let mut editor = Session::new(Document::new());
    let story = add_art(&mut editor, json!({"text":"Reflect", "style":"solid"}));
    command(&mut editor, "format.textEffects", json!({"reflection":true}));
    assert!(effects(&editor, story).unwrap().reflection.is_some());
    command(&mut editor, "format.textEffects", json!({"reflection":"none"}));
    assert!(effects(&editor, story).unwrap().reflection.is_none());
    command(&mut editor, "wordArt.textOutline", json!({"color":"none", "width":1.5}));
    let outline = effects(&editor, story).unwrap().outline.unwrap();
    assert_eq!((outline.ink.color, outline.width), (None, 1.5));

    command(&mut editor, "wordArt.textFill", json!({"color": "CC0102"}));
    command(&mut editor, "wordArt.textFill", json!({"fill": null, "color": "CC0102"}));
    let after = effects(&editor, story).unwrap();
    assert!(after.fill.is_none());
    assert_eq!(after.outline, Some(outline));
}

#[test]
fn registry_keeps_public_ids_and_their_display_labels() {
    let editor = Session::new(Document::new());
    let commands = [("insert.smartArt", "Diagram"), ("insert.wordArt", "Decorative Text"), ("wordArt.style", "Decorative Text Styles")];
    for (id, label) in commands {
        assert_eq!(editor.registry.get(id).unwrap().label, label);
    }
    assert!(editor.registry.get("smartArt.colors").unwrap().location.starts_with("SmartArt Design › "));
}
