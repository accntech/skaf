use super::*;
use skaf_docs_model::para::OBJ;
use skaf_docs_model::{Comment, Document, ListKind, Paragraph, Part, PartKind, Path};

fn command(edit: &mut Session, id: &str) -> serde_json::Value {
    run(edit, id, json!({}))
}
fn enter_text(edit: &mut Session, value: &str) {
    run(edit, "text.insert", json!({"text":value}));
}
fn insert(edit: &mut Session, value: Option<&str>) -> (u32, StoryRef) {
    let response = match value {
        Some(text) => run(edit, "insert.textBox", json!({"text":text})),
        None => command(edit, "insert.textBox"),
    };
    let id = response["story"].as_u64().unwrap() as u32;
    (id, StoryRef::part(id))
}
fn select_frame(edit: &mut Session, id: u32) {
    let after = edit.doc.text_box_anchor(id).unwrap();
    let before = Pos { off: after.off - OBJ.len_utf8(), ..after.clone() };
    run(edit, "select.range", json!({"anchor":before,"focus":after}));
}
fn first(edit: &Session, story: StoryRef) -> &Paragraph {
    edit.doc.para(story, &Path::top(0)).unwrap()
}

#[test]
fn inserting_a_box_routes_typing_to_its_own_story_and_undo_restores_the_body_caret() {
    let mut edit = s();
    enter_text(&mut edit, "Prefix ");
    let (id, story) = insert(&mut edit, None);
    assert_eq!(edit.sel.drag.end.story, story);
    enter_text(&mut edit, "Annotation");
    assert_eq!(edit.doc.plain_text(story), "Annotation");
    assert!(!text(&edit).contains("Annotation"));
    let anchor = edit.doc.text_box_anchor(id).unwrap();
    assert_eq!(anchor, Pos::body(0, "Prefix ".len() + OBJ.len_utf8()));
    run(&mut edit, "caret.set", json!({"pos":anchor}));
    enter_text(&mut edit, " suffix");
    assert_eq!(first(&edit, StoryRef::Body).text, format!("Prefix {OBJ} suffix"));
    for _ in 0..3 {
        command(&mut edit, "edit.undo");
    }
    assert_eq!(edit.sel.drag.end.story, StoryRef::Body);
    assert_eq!(text(&edit), "Prefix ");

    let (_, story) = insert(&mut edit, Some("Label"));
    assert_eq!(edit.sel.drag.end, Pos::new(story, Path::top(0), "Label".len()));
}

#[test]
fn font_group_applies_to_all_runs_of_a_selected_box_and_uses_its_own_bold_state() {
    let mut edit = Session::new(Document::from_text("Intro "));
    command(&mut edit, "caret.docEnd");
    let (id, story) = insert(&mut edit, Some("Label"));
    command(&mut edit, "text.newParagraph");
    enter_text(&mut edit, "Description");
    select_frame(&mut edit, id);
    let font = "TH Sarabun New";
    run(&mut edit, "format.font", json!({"name":font}));
    run(&mut edit, "format.size", json!({"size":19}));
    command(&mut edit, "format.bold");

    let blocks = edit.doc.para_paths(story);
    assert_eq!(blocks.len(), 2);
    for path in &blocks {
        assert!(
            edit.doc.para(story, path).unwrap().run_ranges().all(|(_, c)| {
                c.font.as_deref() == Some(font) && c.font_cs.as_deref() == Some(font) && c.size == Some(19.) && c.bold == Some(true)
            })
        );
    }
    assert!(first(&edit, StoryRef::Body).run_ranges().all(|(_, c)| c.font.is_none() && c.bold.is_none()));
    assert!(crate::cmd::objects::object_selection(&edit).is_some());
    command(&mut edit, "format.bold");
    assert!(first(&edit, story).run_ranges().all(|(_, c)| c.bold == Some(false)));
    command(&mut edit, "edit.undo");
    assert!(first(&edit, story).run_ranges().all(|(_, c)| c.bold == Some(true)));

    let mut edit = s();
    run(&mut edit, "format.bold", json!({"value":true}));
    enter_text(&mut edit, "Prominent body ");
    let (id, story) = insert(&mut edit, None);
    select_frame(&mut edit, id);
    command(&mut edit, "format.bold");
    assert_eq!(first(&edit, story).mark.bold, Some(true));
}

#[test]
fn selected_frame_has_its_own_style_case_and_character_formatting() {
    for action in ["format.changeCase", "format.clear", "format.resetChar"] {
        let mut edit = s();
        enter_text(&mut edit, "Prefix ");
        run(&mut edit, "format.bold", json!({"value":true}));
        enter_text(&mut edit, "suffix");
        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,"Prefix ".len())}));
        let (id, story) = insert(&mut edit, Some("note"));
        command(&mut edit, "select.all");
        run(&mut edit, "format.italic", json!({"value":true}));
        run(&mut edit, "para.style", json!({"style":"Heading 1"}));
        let inside = command(&mut edit, "format.state");
        select_frame(&mut edit, id);
        let frame = command(&mut edit, "format.state");
        assert_ne!(inside["style"], "Normal");
        for key in ["style", "styleName"] {
            assert_eq!(frame[key], inside[key]);
        }
        if action == "format.changeCase" {
            run(&mut edit, action, json!({"mode":"upper"}));
            assert_eq!(edit.doc.plain_text(story), "NOTE");
            assert_eq!(first(&edit, StoryRef::Body).text, format!("Prefix {OBJ}suffix"));
        } else {
            command(&mut edit, action);
            assert!(first(&edit, story).run_ranges().all(|(_, c)| c.italic.is_none()));
            assert!(first(&edit, StoryRef::Body).run_ranges().any(|(_, c)| c.bold == Some(true)));
        }
        assert!(crate::cmd::objects::object_selection(&edit).is_some(), "{action}");
    }
}

#[test]
fn text_boxes_inserted_in_table_cells_get_their_own_layout_position() {
    let mut edit = s();
    run(&mut edit, "insert.table", json!({"rows":1,"cols":1}));
    assert!(edit.sel.drag.end.path.0.len() > 1);
    let (id, story) = insert(&mut edit, None);
    assert_eq!(edit.sel.drag.end.story, story);
    enter_text(&mut edit, "Label in cell");
    let position = edit.sel.drag.end.clone();
    let layout = edit.layout();
    let caret = layout.caret(&position).unwrap();
    let frame = layout.find_object(0, |placed| placed.text_box == Some(id)).unwrap();
    assert!(frame.rect.contains(skaf_docs_geom::Point::new(caret.x, caret.top)));
    assert!(edit.run("insert.textBox", &json!({})).is_err());
}

#[test]
fn generated_parts_comments_and_numbering_preserve_existing_boundary_ids() {
    let mut edit = Session::new(Document::from_text("Review the item"));
    for id in [0, u32::MAX] {
        let comment = Part::new(PartKind::Comment, vec![skaf_docs_model::para_block(Paragraph::new())], Default::default());
        edit.doc.parts.insert(id, comment);
        edit.doc.comments.insert(id, Comment { part: id, ..Default::default() });
    }
    let nums = Arc::make_mut(&mut edit.doc.numbering);
    nums.add_list(ListKind::Bullet);
    nums.abstracts[0].id = u32::MAX;
    nums.nums[0].id = u32::MAX;
    nums.nums[0].abstract_id = u32::MAX;
    let baseline = edit.doc.clone();
    assert_eq!(run(&mut edit, "review.newComment", json!({"text":"Review"})), json!({"id":1,"story":1}));
    assert_eq!(run(&mut edit, "review.reply", json!({"id":0,"text":"Response"})), json!({"id":2}));
    command(&mut edit, "para.numbering");
    assert_eq!(run(&mut edit, "list.define", json!({"levels":[]}))["num"], 2);
    assert_eq!(run(&mut edit, "references.footnote", json!({"text":"Source"}))["id"], 3);
    for action in ["insert.wordArt", "insert.textBox"] {
        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,0)}));
        run(&mut edit, action, json!({"text":"Sidebar"}));
    }
    assert_eq!(edit.doc.parts.len(), baseline.parts.len() + 5);
    assert_eq!(edit.doc.comments.len(), 4);
    assert!(baseline.parts.iter().all(|(id, part)| edit.doc.parts.get(id) == Some(part)));
    assert!(baseline.comments.iter().all(|(id, comment)| edit.doc.comments.get(id) == Some(comment)));
    let nums = &edit.doc.numbering;
    assert!(baseline.numbering.nums.iter().all(|old| nums.nums.contains(old)));
    assert!(baseline.numbering.abstracts.iter().all(|old| nums.abstracts.contains(old)));
    let numbers = nums.nums.iter().map(|n| n.id).collect::<std::collections::HashSet<_>>();
    let abstracts = nums.abstracts.iter().map(|a| a.id).collect::<std::collections::HashSet<_>>();
    assert_eq!(numbers.len(), nums.nums.len());
    assert_eq!(abstracts.len(), nums.abstracts.len());
    assert_eq!(numbers.len(), 3);
}

use crate::cmd::paste::Pasted;
use skaf_docs_model::{InlineObject, para::ShapeKind};

fn body_caret(edit: &mut Session, offset: usize) {
    run(edit, "caret.set", json!({"pos":Pos::body(0,offset)}));
}

#[test]
fn copied_body_text_and_box_own_distinct_stories_and_drop_the_copy_on_undo() {
    let mut edit = Session::new(Document::from_text("A"));
    command(&mut edit, "caret.docEnd");
    let (id, initial) = insert(&mut edit, Some("Draft"));
    let after = 1 + OBJ.len_utf8();
    let parts = edit.doc.parts.len();
    select(&mut edit, (0, 0), (0, after));
    command(&mut edit, "edit.copy");
    body_caret(&mut edit, after);
    command(&mut edit, "edit.paste");
    assert_eq!(edit.doc.parts.len(), parts + 1);
    let stories: Vec<_> = first(&edit, StoryRef::Body).objects.iter().filter_map(|o| o.text_box()).collect();
    assert_eq!(stories.len(), 2);
    assert_eq!(stories[0], id);
    assert_ne!(stories[1], id);
    let copied = StoryRef::part(stories[1]);
    run(&mut edit, "caret.set", json!({"pos": Pos::new(copied, Path::top(0), 0)}));
    enter_text(&mut edit, "Copy of ");
    assert_eq!(edit.doc.plain_text(copied), "Copy of Draft");
    assert_eq!(edit.doc.plain_text(initial), "Draft");
    for _ in 0..2 {
        command(&mut edit, "edit.undo");
    }
    assert_eq!(edit.doc.parts.len(), parts);
}

#[test]
fn shape_clipboard_preserves_frame_geometry_and_style_by_value() {
    let mut edit = s();
    let id = run(&mut edit, "insert.textBox", json!({"text":"Summary","width":190.0,"height":85.0}))["story"].as_u64().unwrap() as u32;
    select_frame(&mut edit, id);
    run(&mut edit, "shape.fill", json!({"color":"F0EEDD"}));
    run(&mut edit, "shape.outline", json!({"color":"123654","width":2.25}));
    let item = first(&edit, StoryRef::Body).objects[0].clone();
    let InlineObject::Shape { w, h, stroke_width, fill, stroke, .. } = item else {
        panic!("Expected a box");
    };
    assert_eq!((w, h, stroke_width), (190., 85., 2.25));
    assert!(fill.is_some() && stroke.is_some());
    select_frame(&mut edit, id);
    assert!(crate::cmd::objects::object_selection(&edit).is_some());
    assert_eq!(command(&mut edit, "edit.copy")["text"], "Summary");
    assert_eq!(edit.clipboard_text, "Summary");
    assert!(edit.clipboard.is_some());
    body_caret(&mut edit, OBJ.len_utf8());
    command(&mut edit, "edit.paste");
    let objects = &first(&edit, StoryRef::Body).objects;
    assert_eq!(objects.len(), 2);
    let InlineObject::Shape { w: width, h: height, stroke_width: line, fill: paint, stroke: color, story: Some(copy), .. } = &objects[1] else {
        panic!("Expected a duplicate");
    };
    let copy = *copy;
    assert_eq!((*width, *height, *line, paint, color), (w, h, stroke_width, &fill, &stroke));
    assert_ne!(id, copy);
    assert_eq!(edit.doc.plain_text(StoryRef::part(copy)), "Summary");
    select_frame(&mut edit, copy);
    assert!(crate::cmd::objects::object_selection(&edit).is_some());
    assert_eq!(command(&mut edit, "edit.cut")["text"], "Summary");
    assert_eq!(first(&edit, StoryRef::Body).objects.iter().map(|o| o.text_box()).collect::<Vec<_>>(), [Some(id)]);
    command(&mut edit, "edit.paste");
    assert_eq!(first(&edit, StoryRef::Body).objects.len(), 2);

    let at = OBJ.len_utf8() * 2;
    body_caret(&mut edit, at);
    run(&mut edit, "insert.shape", json!({"kind":"star","width":61.,"height":49.}));
    run(&mut edit, "shape.fill", json!({"color":"00DD44"}));
    select(&mut edit, (0, at), (0, at + OBJ.len_utf8()));
    command(&mut edit, "edit.copy");
    assert!(edit.clipboard.is_some());
    body_caret(&mut edit, at + OBJ.len_utf8());
    command(&mut edit, "edit.paste");
    let objects = &first(&edit, StoryRef::Body).objects;
    assert_eq!(objects.len(), 4);
    let InlineObject::Shape { kind, w, h, fill, .. } = &objects[3] else {
        panic!("Expected a shape");
    };
    assert_eq!((*kind, *w, *h), (ShapeKind::Star, 61., 49.));
    assert!(fill.is_some());
}

#[test]
fn caret_beside_a_box_cannot_cut_or_copy_it() {
    let mut edit = s();
    let (id, _) = insert(&mut edit, Some("Reminder"));
    for offset in [0, OBJ.len_utf8()] {
        body_caret(&mut edit, offset);
        assert!(edit.sel.is_collapsed());
        assert!(crate::cmd::objects::object_selection(&edit).is_none());
        for cmd in ["edit.copy", "edit.cut"] {
            assert!(matches!(edit.run(cmd, &json!({})), Err(crate::CmdError::Disabled(_))));
            assert!(edit.clipboard.is_none());
        }
        let objects = &first(&edit, StoryRef::Body).objects;
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].text_box(), Some(id));
    }
}

#[test]
fn clipboard_plain_text_comes_from_box_story_when_body_contributes_only_structure() {
    let mut fragment = skaf_docs_model::edit::Fragment::default();
    let mut para = Paragraph::new();
    para.text = format!("{OBJ}\n");
    fragment.blocks.push(skaf_docs_model::Block::Text(para));
    fragment.parts.insert(
        37,
        Part::new(PartKind::TextBox, vec![skaf_docs_model::para_block(Paragraph::with_text("Sidebar", Default::default()))], Default::default()),
    );
    assert_eq!(fragment.plain_text(), "Sidebar");
    assert_eq!(fragment.clipboard_text(), "Sidebar");
}

#[test]
fn paste_reuses_a_box_story_only_for_matching_session_clipboard_content() {
    let mut edit = s();
    let (id, _) = insert(&mut edit, Some("Local sidebar"));
    select_frame(&mut edit, id);
    command(&mut edit, "edit.copy");
    let html = edit.clipboard_html.clone();
    let rtf = edit.clipboard_rtf.clone();
    let plain = edit.clipboard_text.clone();
    assert!(!html.is_empty() && !rtf.is_empty());
    assert!(edit.clipboard.as_ref().is_some_and(|fragment| !fragment.parts.is_empty()));
    let wrapped = format!("<html><head><meta charset='utf-8'></head><body>{html}</body></html>");
    let external_rtf = r"{\rtf1\ansi Remote document}";
    let matches = [
        json!({"html":html,"rtf":rtf}),
        json!({"text":"","html":html,"rtf":rtf}),
        json!({"text":"","html":wrapped,"rtf":rtf}),
        json!({"text":plain,"html":wrapped,"rtf":rtf}),
    ];
    for (i, args) in matches.into_iter().enumerate() {
        let Pasted::Fragment(fragment) = crate::cmd::paste::paste_content(&mut edit, &args).unwrap() else {
            panic!("Clipboard payload {i}");
        };
        assert_eq!(fragment.parts.len(), 1);
        assert_eq!(fragment.plain_text(), "Local sidebar");
        assert!(crate::cmd::paste::available(&edit, &args).contains(&"formatted"));
    }
    for args in [
        json!({"html":html,"rtf":external_rtf}),
        json!({"text":plain,"rtf":external_rtf}),
        json!({"privateClipboard":false,"text":plain,"rtf":external_rtf}),
        json!({"html":"<p>External markup</p>","rtf":rtf}),
    ] {
        let Pasted::Fragment(fragment) = crate::cmd::paste::paste_content(&mut edit, &args).unwrap() else {
            panic!("Clipboard data {args}");
        };
        assert!(fragment.parts.is_empty());
        if args["html"] == "<p>External markup</p>" {
            assert_eq!(fragment.plain_text(), "External markup");
        }
        if args["html"].is_null() {
            assert!(!crate::cmd::paste::available(&edit, &args).contains(&"formatted"));
        }
    }
    command(&mut edit, "caret.docEnd");
    run(&mut edit, "edit.paste", json!({"text":plain,"rtf":external_rtf}));
    assert_eq!(edit.doc.parts.len(), 1);
    assert!(text(&edit).contains("Remote document"));
    run(&mut edit, "edit.pasteSpecial", json!({"as":"formatted","text":"","html":html,"rtf":rtf}));
}

#[test]
fn word_counts_include_boxes_conditionally_and_ignore_structural_characters() {
    let mut edit = Session::new(Document::from_text("prologue index "));
    command(&mut edit, "caret.docEnd");
    let (id, _) = insert(&mut edit, Some("table of records"));
    body_caret(&mut edit, 0);
    assert_eq!(edit.word_count(), 5);
    let value = command(&mut edit, "review.wordCount");
    assert_eq!(value["includeTextBoxes"], true);
    assert_eq!(value["words"], 5);
    assert_eq!(value["paragraphs"], 2);
    assert_eq!(run(&mut edit, "review.wordCount", json!({"includeTextBoxes":false}))["words"], 2);
    assert_eq!(edit.word_count(), 2);
    assert_eq!(command(&mut edit, "review.wordCount")["words"], 2);
    run(&mut edit, "review.wordCount", json!({"includeTextBoxes":true}));
    select_frame(&mut edit, id);
    command(&mut edit, "text.delete");
    assert_eq!(edit.word_count(), 2);

    let mut edit = Session::new(Document::from_text("Index"));
    let num = Arc::make_mut(&mut edit.doc.numbering).add_list(ListKind::Numbered);
    edit.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.numbering = Some(skaf_docs_model::props::NumRef::new(num, 0));
    assert_eq!(edit.word_count(), 2);
    let stats = command(&mut edit, "review.wordCount");
    assert_eq!((stats["words"].as_u64(), stats["characters"].as_u64(), stats["charactersWithSpaces"].as_u64()), (Some(2), Some(5), Some(5)));

    let mut edit = s();
    enter_text(&mut edit, "Summary\r\nData");
    command(&mut edit, "select.all");
    let stats = command(&mut edit, "review.wordCount");
    assert_eq!((stats["words"].as_u64(), stats["characters"].as_u64(), stats["charactersWithSpaces"].as_u64()), (Some(2), Some(11), Some(11)));
}

#[test]
fn deleting_and_cutting_a_box_removes_its_story_until_undo_or_paste() {
    let mut edit = Session::new(Document::from_text("Introduction"));
    command(&mut edit, "caret.docEnd");
    let (id, story) = insert(&mut edit, Some("Sidebar"));
    select_frame(&mut edit, id);
    assert_eq!(command(&mut edit, "review.wordCount")["words"], 2);
    select(&mut edit, (0, 0), (0, "Introduction".len()));
    assert_eq!(command(&mut edit, "review.wordCount")["words"], 1);
    select_frame(&mut edit, id);
    command(&mut edit, "text.delete");
    assert!(!edit.doc.parts.contains_key(&id));
    command(&mut edit, "edit.undo");
    assert_eq!(edit.doc.plain_text(story), "Sidebar");
    select_frame(&mut edit, id);
    command(&mut edit, "edit.cut");
    assert!(edit.doc.parts.is_empty());
    command(&mut edit, "edit.paste");
    assert_eq!(edit.doc.parts.len(), 1);
    assert_eq!(edit.doc.parts.values().next().unwrap().kind, PartKind::TextBox);
    assert_eq!(edit.doc.word_count_including_notes(), 2);
}

#[test]
fn unrelated_edits_prune_orphans_without_removing_boxes_in_deeply_nested_tables() {
    use skaf_docs_model::{Block, Table, para_block};
    let mut doc = Document::from_text("Introduction");
    let note = || vec![para_block(Paragraph::with_text("Nested note", Default::default()))];
    let id = doc.add_part(PartKind::TextBox, note());
    let box_shape = InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: 75.,
        h: 40.,
        fill: None,
        stroke: None,
        stroke_width: 0.7,
        float: Default::default(),
        story: Some(id),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    };
    let mut leaf = Paragraph::with_text("Cell", Default::default());
    leaf.insert_object(0, box_shape, &Default::default()).unwrap();
    let mut position = Path(vec![1]);
    let mut branch = vec![para_block(leaf)];
    for _ in 0..17 {
        let mut home = Table::new(1, 1, 300.);
        home.rows[0].cells[0].blocks = branch;
        branch = vec![Arc::new(Block::Grid(home))];
        position.0.extend([0, 0, 0]);
    }
    doc.body.extend(branch);
    let stored = |d: &Document| skaf_docs_docx::read(&skaf_docs_docx::write(d).unwrap()).unwrap();
    let in_table = |d: &Document| {
        let leaf = d.para(StoryRef::Body, &position).unwrap();
        let id = leaf.objects.iter().find_map(InlineObject::text_box).unwrap();
        assert_eq!(d.parts[&id].kind, PartKind::TextBox);
        assert_eq!(d.plain_text(StoryRef::part(id)), "Nested note");
    };
    let mut edit = Session::new(stored(&doc));
    in_table(&edit.doc);
    let unused = edit.doc.add_part(PartKind::TextBox, note());
    enter_text(&mut edit, "Revised ");
    assert!(!edit.doc.parts.contains_key(&unused));
    in_table(&edit.doc);
    let saved = stored(&edit.doc);
    in_table(&saved);
    assert!(saved.plain_text(StoryRef::Body).starts_with("Revised Introduction"));
}

use skaf_docs_layout::hit::{ObjectHit, page_lines};
use skaf_docs_model::para::{Anchor, Float, FloatAlign, Wrap};

fn box_in_view(edit: &mut Session, page: usize) -> ObjectHit {
    edit.layout().find_object(page, |hit| hit.text_box.is_some()).unwrap()
}
fn bounds(edit: &mut Session, args: serde_json::Value) -> serde_json::Value {
    run(edit, "arrange.bounds", args)
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.01, "{a} and {b}");
}
fn coords(hit: &ObjectHit, x: f32, y: f32) {
    near(hit.rect.x, x);
    near(hit.rect.y, y);
}
fn frame(edit: &Session, hit: &ObjectHit) -> Float {
    edit.doc.para_at(&hit.pos()).unwrap().object_at(hit.off).unwrap().frame().unwrap().2.clone()
}

#[test]
fn box_resize_move_nudge_and_undo_follow_active_layout_coordinates() {
    let mut edit = Session::new(Document::from_text("Read the sidebar "));
    command(&mut edit, "caret.docEnd");
    let (id, story) = insert(&mut edit, Some("Sidebar"));
    select_frame(&mut edit, id);
    bounds(&mut edit, json!({"width":208,"height":6}));
    let inline = box_in_view(&mut edit, 0);
    assert_eq!((inline.rect.w, inline.rect.h, inline.wrap), (208., 18., Wrap::Inline));
    assert!(edit.run("arrange.nudge", &json!({"dx":4})).is_err());
    assert_eq!(bounds(&mut edit, json!({"page":0,"x":285,"y":380}))["object"]["float"]["wrap"], "square");
    coords(&box_in_view(&mut edit, 0), 285., 380.);
    assert_eq!(edit.doc.plain_text(story), "Sidebar");
    select_frame(&mut edit, id);
    bounds(&mut edit, json!({"x":315,"y":375}));
    let placed = box_in_view(&mut edit, 0);
    coords(&placed, 315., 375.);
    let f = frame(&edit, &placed);
    assert_eq!((f.h_rel, f.v_rel), (Anchor::Column, Anchor::Paragraph));
    near(f.x, placed.rect.x - placed.origin.x);
    near(f.y, placed.rect.y - placed.origin.y);
    run(&mut edit, "arrange.nudge", json!({"dx":7,"dy":-3}));
    let nudged = box_in_view(&mut edit, 0);
    coords(&nudged, 322., 372.);
    bounds(&mut edit, json!({"x":-2e9,"y":2e9,"width":2e9}));
    let limited = box_in_view(&mut edit, 0).rect;
    assert!(limited.right() >= 12. && limited.y <= 792. && limited.w <= 4000.);
    command(&mut edit, "edit.undo");
    assert_eq!(box_in_view(&mut edit, 0).rect, nudged.rect);
}

#[test]
fn moving_an_aligned_box_converts_alignment_to_offsets() {
    let mut edit = Session::new(Document::from_text("Index of studies"));
    let (id, _) = insert(&mut edit, Some("Index"));
    select_frame(&mut edit, id);
    run(&mut edit, "arrange.position", json!({"preset":"topLeft"}));
    let hit = box_in_view(&mut edit, 0);
    let body = edit.doc.para_mut(StoryRef::Body, &hit.path).unwrap();
    let Some(InlineObject::Shape { float, .. }) = body.object_at_mut(hit.off) else {
        panic!("Expected a box");
    };
    float.h_rel = Anchor::Page;
    float.h_align = Some(FloatAlign::Center);
    float.v_rel = Anchor::BottomMargin;
    float.v_align = Some(FloatAlign::Start);
    body.touch();
    edit.touch();
    let actual = box_in_view(&mut edit, 0).rect;
    select_frame(&mut edit, id);
    run(&mut edit, "arrange.nudge", json!({"dx":7,"dy":-3}));
    let nudged = box_in_view(&mut edit, 0);
    coords(&nudged, actual.x + 7., actual.y - 3.);
    let offsets = frame(&edit, &nudged);
    assert_eq!((offsets.h_align, offsets.v_align), (None, None));
    bounds(&mut edit, json!({"x":105,"y":155}));
    coords(&box_in_view(&mut edit, 0), 105., 155.);
}

#[test]
fn drops_preserve_the_chosen_page_and_keep_the_object_selected() {
    let body = "A draft paragraph describes the procedures, methods, test results and follow up for the project.";
    let mut edit = Session::new(Document::from_text(&[body; 60].join("\n")));
    let (id, story) = insert(&mut edit, Some("Page annotation"));
    select_frame(&mut edit, id);
    bounds(&mut edit, json!({"width":451,"height":300}));
    assert!(edit.layout().pages.len() >= 2);
    for y in [402., 601., 761.] {
        select_frame(&mut edit, id);
        bounds(&mut edit, json!({"page":0,"x":82,"y":y}));
        let hit = box_in_view(&mut edit, 0);
        coords(&hit, 82., y);
        assert_eq!(hit.page, 0);
    }
    select_frame(&mut edit, id);
    bounds(&mut edit, json!({"page":1,"x":110,"y":210}));
    let hit = box_in_view(&mut edit, 1);
    coords(&hit, 110., 210.);
    assert_eq!(hit.page, 1);
    assert!(hit.path.0[0] > 0);
    assert_eq!(edit.doc.plain_text(story), "Page annotation");
    assert_eq!(edit.sel.drag.start, hit.pos());
    assert!(edit.run("arrange.bounds", &json!({"page":99,"x":1,"y":1})).is_err());
}

#[test]
fn moving_a_box_reanchors_it_and_wraps_the_affected_text() {
    let body = std::array::from_fn::<_, 6, _>(|i| {
        format!("Paragraph {i} describes an outcome and gives examples of changes observed, both before and after the update.")
    });
    let mut edit = Session::new(Document::from_text(&body.join("\n")));
    run(&mut edit, "caret.set", json!({"pos":Pos::body(4,0)}));
    let (id, _) = insert(&mut edit, Some("Annotation"));
    select_frame(&mut edit, id);
    let position =
        page_lines(&edit.layout().pages[0], StoryRef::Body).iter().find(|line| line.source.path.0 == [1] && line.source.li == 0).unwrap().top;
    bounds(&mut edit, json!({"x":298,"y":position+2.}));
    let hit = box_in_view(&mut edit, 0);
    assert_eq!(hit.path.0, [1]);
    coords(&hit, 298., position + 2.);
    let layout = edit.layout();
    let lines = page_lines(&layout.pages[0], StoryRef::Body);
    let beside: Vec<_> = lines.iter().filter(|ln| ln.bottom > hit.rect.y && ln.top < hit.rect.bottom()).collect();
    assert!(!beside.is_empty());
    assert!(beside.iter().all(|ln| ln.right <= hit.rect.x + 0.5 || ln.left >= hit.rect.right() - 0.5));
    assert!(lines.iter().any(|ln| ln.top > hit.rect.bottom() + 10. && ln.right > hit.rect.right()));
    assert!(edit.doc.para(StoryRef::Body, &Path::top(4)).unwrap().objects.is_empty());
}

#[test]
fn first_line_push_does_not_offset_shape_drop_or_move_with_text() {
    fn rectangle(w: f32, h: f32, float: Float) -> InlineObject {
        InlineObject::Shape {
            kind: ShapeKind::Rectangle,
            w,
            h,
            float,
            fill: None,
            stroke: None,
            stroke_width: 1.,
            story: None,
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        }
    }
    for wrap in [Wrap::TopAndBottom, Wrap::BehindText] {
        let mut doc = Document::from_text("A paragraph positioned below a floating illustration.");
        let top = doc.last_section.margin_top;
        let (x, y) = (125., top - 24.);
        let a = Pos::body(0, 0);
        let b = Pos::body(0, OBJ.len_utf8());
        let moving = Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Page, v_rel: Anchor::Page, x, y: top + 15., ..Default::default() };
        let illustration = Float { wrap, v_rel: Anchor::Paragraph, y: -22., ..Default::default() };
        doc.insert_object(&a, rectangle(42., 20., moving), &Default::default()).unwrap();
        doc.insert_object(&b, rectangle(312., 249., illustration), &Default::default()).unwrap();
        let mut edit = Session::new(doc);
        select(&mut edit, (0, 0), (0, OBJ.len_utf8()));
        bounds(&mut edit, json!({"page":0,"x":x,"y":y}));
        let hit = edit.layout().object(&a, 0).unwrap();
        coords(&hit, x, y);
        assert_eq!(hit.origin.y > top + 1., wrap == Wrap::TopAndBottom);
        for (value, relative_to) in [(false, Anchor::Page), (true, Anchor::Paragraph)] {
            run(&mut edit, "arrange.moveWithText", json!({"value":value}));
            let hit = edit.layout().object(&a, 0).unwrap();
            let placement = frame(&edit, &hit);
            assert_eq!(placement.v_rel, relative_to);
            near(hit.rect.y, y);
            near(hit.rect.y - placement.y, if value { hit.origin.y } else { 0. });
        }
        run(&mut edit, "draw.stroke", json!({"page":0,"points":[[x,y],[x+13.,y]],"width":2.}));
        near(edit.layout().object(&a, 0).unwrap().rect.y, y - 1.);
    }
}

#[test]
fn resizing_an_odt_page_frame_preserves_its_original_page_and_moving_it_clears_it() {
    fn open() -> Session {
        let mut odt = skaf_docs_archive::Writer::new();
        let content = r#"<office:document-content
xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0">
<office:body><office:text>
<draw:frame svg:height="2cm" svg:width="4cm" svg:y="4cm" svg:x="4cm" text:anchor-page-number="3" text:anchor-type="page"><draw:text-box><text:p>Summary</text:p></draw:text-box></draw:frame>
<text:p>Introduction</text:p><text:p>Scope</text:p>
</office:text></office:body>
</office:document-content>"#;
        for (name, value) in [("mimetype", "application/vnd.oasis.opendocument.text"), ("content.xml", content)] {
            odt.add(name, value.as_bytes(), skaf_docs_archive::Compression::Stored).unwrap();
        }
        Session::new(crate::io::open_bytes("frame.odt", &odt.finish().unwrap()).unwrap())
    }
    let written_frame = |edit: &Session| {
        let bytes = skaf_docs_formats::odt::export(&edit.doc).unwrap();
        let mut reader = skaf_docs_archive::Archive::open(&bytes, skaf_docs_archive::Limits::new(256, 8 << 20)).unwrap();
        let xml = String::from_utf8(reader.read("content.xml", 1 << 20).unwrap().unwrap()).unwrap();
        let (_, suffix) = xml.split_once("<draw:frame").unwrap();
        suffix.split_once('>').unwrap().0.to_owned()
    };
    for drag in [false, true] {
        let mut edit = open();
        let id = box_in_view(&mut edit, 0).text_box.unwrap();
        select_frame(&mut edit, id);
        if drag {
            bounds(&mut edit, json!({"page":0,"x":205,"y":305}));
            let frame = written_frame(&edit);
            assert!(!frame.contains("anchor-page-number") && !frame.contains(r#"text:anchor-type="page""#));
            run(&mut edit, "arrange.position", json!({"preset":"topLeft"}));
            assert!(!written_frame(&edit).contains("anchor-page-number"));
        } else {
            bounds(&mut edit, json!({"width":150,"height":80}));
            assert!(written_frame(&edit).contains(r#"text:anchor-page-number="3""#));
        }
    }
}
