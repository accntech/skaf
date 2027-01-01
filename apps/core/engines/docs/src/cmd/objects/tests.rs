use super::*;
use document::Document;
use document::para::{OBJ, ShapeKind};
use document::picfx::PicFx;

const OBJ_BYTES: usize = OBJ.len_utf8();

struct Editor(Session);

impl std::ops::Deref for Editor {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.0
    }
}

impl std::ops::DerefMut for Editor {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.0
    }
}

impl Editor {
    fn with_text(text: &str) -> Self {
        Self(Session::new(Document::from_text(text)))
    }

    fn do_(&mut self, command: &str, args: Value) -> Value {
        self.run(command, &args).unwrap_or_else(|error| panic!("{command} {args}: {error:?}"))
    }

    fn action(&mut self, command: &str) -> Value {
        self.do_(command, json!({}))
    }
    fn caret(&mut self, where_: Pos) {
        self.do_("caret.set", json!({"pos": where_}));
    }
    fn select(&mut self, index: usize) {
        self.do_("select.objects", json!({"index": index}));
    }
    fn range(&mut self, a: Pos, b: Pos) {
        self.do_("select.range", json!({"anchor": a, "focus": b}));
    }
    fn text(&mut self, text: &str) {
        self.do_("text.insert", json!({"text": text}));
    }
    fn text_box(&mut self, text: &str) -> u32 {
        self.do_("insert.textBox", json!({"text": text}))["story"].as_u64().unwrap() as u32
    }

    fn picture(&mut self, width: f32) {
        self.do_("insert.picture", photo(width));
    }
    fn rect(&mut self) {
        self.do_("insert.shape", json!({"kind": "rectangle"}));
    }
    fn wrap(&mut self, wrap: &str) {
        self.do_("arrange.wrap", json!({"wrap": wrap}));
    }
    fn link(&mut self, from: usize, to: usize) {
        self.select(from);
        self.do_("shape.link", json!({"target": to}));
    }

    fn object(&self) -> InlineObject {
        selected(self).unwrap().1
    }
    fn page_object(&mut self, index: usize) -> layout::hit::ObjectHit {
        self.layout().find_object(index, |hit| hit.text_box.is_none()).unwrap()
    }

    fn reopened(&self) -> Self {
        Self(Session::new(docx::read(&docx::write(&self.doc).unwrap()).unwrap()))
    }
}

fn independent_png(w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(w, h, |x, y| {
        let ink = (3..w.saturating_sub(3)).contains(&x) && (3..h.saturating_sub(3)).contains(&y);
        image::Rgba(if ink { [175, 40, 70, 255] } else { [255; 4] })
    });
    units::picture::encode_format(&image.into(), image::ImageFormat::Png).unwrap()
}

fn photo(width: f32) -> Value {
    json!({"data": super::super::insert::base64_encode(&independent_png(20, 12)), "width": width})
}

fn assert_near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.5, "expected {expected}, got {actual}");
}

fn position(hit: &layout::hit::ObjectHit, page: usize, x: f32, y: f32) {
    assert_eq!(hit.page, page);
    assert_near(hit.rect.x, x);
    assert_near(hit.rect.y, y);
}

fn floating_shape(kind: ShapeKind, w: f32, h: f32, float: document::para::Float) -> InlineObject {
    InlineObject::Shape {
        kind,
        w,
        h,
        fill: None,
        stroke: Some(document::props::Rgb::BLACK),
        stroke_width: 3.0,
        float,
        story: None,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    }
}

mod chain {
    use super::*;

    const FLOW: &str = "The overflowing text continues in the next linked frame.";

    fn frames(texts: &[&str]) -> (Editor, Vec<u32>) {
        let mut ed = Editor::with_text(&"\n".repeat(texts.len() - 1));
        let ids = texts
            .iter()
            .enumerate()
            .map(|(paragraph, text)| {
                ed.caret(Pos::body(paragraph, 0));
                ed.do_("insert.textBox", json!({"text": text, "width": 116, "height": 32}))["story"].as_u64().unwrap() as u32
            })
            .collect();
        (ed, ids)
    }

    fn linked(size: usize) -> (Editor, Vec<u32>) {
        let mut text = vec![""; size];
        text[0] = FLOW;
        let (mut ed, ids) = frames(&text);
        for from in 0..size - 1 {
            ed.link(from, from + 1);
        }
        check(&ed, &ids);
        (ed, ids)
    }

    fn check(ed: &Editor, ids: &[u32]) {
        assert_eq!(ed.doc.text_box_chains(), if ids.len() > 1 { vec![ids.to_vec()] } else { vec![] });
        for &id in ids {
            assert!(ed.doc.parts.contains_key(&id));
        }
    }

    #[test]
    fn linking_requires_a_visually_empty_destination() {
        use layout::Placed;
        use layout::display::{Draw, page_display};

        fn images(draws: &[Draw]) -> usize {
            draws
                .iter()
                .map(|draw| match draw {
                    Draw::Image { .. } => 1,
                    Draw::Figure { draws, .. } => images(draws),
                    Draw::Clip { items, .. } | Draw::Rotated { items, .. } | Draw::Turned { items, .. } => images(items),
                    _ => 0,
                })
                .sum()
        }

        for (name, accepted) in [
            ("empty", true),
            ("spaces", true),
            ("text", false),
            ("image", false),
            ("table", false),
            ("line break", false),
            ("page break", false),
            ("column break", false),
        ] {
            let (mut ed, ids) = frames(&[FLOW, ""]);
            let target = StoryRef::part(ids[1]);
            match name {
                "spaces" => ed.text(" \u{a0}\t"),
                "text" => ed.text("Already here"),
                "image" => ed.picture(24.0),
                "table" => {
                    ed.do_("insert.table", json!({"rows": 1, "cols": 2}));
                }
                "line break" => ed.text(&document::para::LINE_BREAK.to_string()),
                "page break" => ed.text(&document::para::PAGE_BREAK.to_string()),
                "column break" => ed.text(&document::para::COLUMN_BREAK.to_string()),
                _ => {}
            }
            let visible = |ed: &mut Editor| {
                ed.layout();
                let session: &mut Session = &mut ed.0;
                let layout = session.export_layout();
                if name == "image" {
                    layout.pages.iter().map(|page| images(&page_display(&session.doc, page, &Default::default()))).sum::<usize>()
                } else {
                    layout
                        .pages
                        .iter()
                        .flat_map(|page| &page.items)
                        .filter(|entry| matches!(entry, Placed::Cell { story, .. } if *story == target))
                        .count()
                }
            };
            let box_contents = ed.doc.story(target).unwrap().clone();
            let visible_before = visible(&mut ed);
            if matches!(name, "image" | "table") {
                assert!(visible_before > 0, "{name}");
                assert!(ed.doc.plain_text(target).trim().is_empty(), "{name}");
            }
            ed.select(0);
            let undo = ed.undo_depth();
            let result = ed.run("shape.link", &json!({"target": 1}));
            if accepted {
                result.unwrap();
                check(&ed, &ids);
            } else {
                assert_eq!(result, Err(CmdError::Failed("Choose an empty text box to receive the linked text.".into())), "{name}");
                assert_eq!(ed.undo_depth(), undo, "{name}");
                assert_eq!(ed.doc.story(target), Some(&box_contents), "{name}");
                assert_eq!(visible(&mut ed), visible_before, "{name}");
                check(&ed, &[]);
            }
        }
    }

    #[test]
    fn deleting_selected_boxes_rejoins_the_chain_and_moves_the_head_text() {
        for (size, removed, command) in
            [(2, 0, "text.delete"), (2, 1, "text.backspace"), (3, 0, "text.delete"), (3, 0, "text.backspace"), (3, 1, "text.delete")]
        {
            let (mut ed, ids) = linked(size);
            ed.select(removed);
            ed.action(command);
            let kept: Vec<_> = ids.iter().enumerate().filter_map(|(index, &id)| (index != removed).then_some(id)).collect();
            check(&ed, &kept);
            assert!(!ed.doc.parts.contains_key(&ids[removed]));
            assert_eq!(ed.doc.plain_text(StoryRef::part(kept[0])), FLOW);
            ed.action("edit.undo");
            check(&ed, &ids);
            assert_eq!(ed.doc.plain_text(StoryRef::part(ids[0])), FLOW);
        }
        let (mut ed, ids) = linked(2);
        ed.select(1);
        ed.action("text.delete");
        ed.caret(Pos::body(1, 0));
        let new_tail = ed.text_box("");
        ed.link(0, 1);
        check(&ed, &[ids[0], new_tail]);
        let (mut ed, ids) = frames(&["First", "Second"]);
        ed.select(1);
        ed.action("text.delete");
        check(&ed, &ids[..1]);
        assert!(!ed.doc.parts.contains_key(&ids[1]));
    }

    #[test]
    fn deleting_a_linked_anchor_through_a_range_repairs_the_tail() {
        for command in ["column", "text.deleteWordBack", "text.deleteWordForward", "text.insert"] {
            let (mut ed, ids) = linked(2);
            let first = Pos::body(1, 0);
            let last = Pos::body(1, OBJ_BYTES);
            match command {
                "column" => {
                    let sel = crate::Selection::new(first.clone(), last.clone());
                    ed.sel = sel.clone();
                    ed.column_selection = crate::session::ColumnSelectionState::Selected(crate::ColumnBlock {
                        sel,
                        axes: Some(crate::doc_state::ColumnAxes(0.0, 1.0)),
                        segments: vec![(first, last)],
                        cells: None,
                    });
                    assert_eq!(ed.column_segments().unwrap().len(), 1);
                    ed.action("text.delete");
                }
                "text.deleteWordBack" => {
                    ed.caret(last);
                    ed.action(command);
                }
                "text.deleteWordForward" => {
                    ed.caret(first);
                    ed.action(command);
                }
                _ => {
                    ed.range(first, last);
                    ed.text("Replacement");
                }
            }
            assert!(!ed.doc.parts.contains_key(&ids[1]), "{command}");
            assert!(ed.doc.parts[&ids[0]].body.next.is_none(), "{command}");
            ed.action("edit.undo");
            check(&ed, &ids);
        }
    }

    #[test]
    fn clearing_or_removing_a_table_disconnects_its_text_box() {
        for (command, keep_table) in [("text.delete", true), ("text.backspace", false)] {
            let (mut ed, ids) = frames(&[FLOW]);
            ed.caret(Pos::body(0, OBJ_BYTES));
            ed.action("text.newParagraph");
            ed.do_("insert.table", json!({"rows": 2, "cols": 2}));
            let cell = ed.doc.para_paths(StoryRef::Body).into_iter().find(|p| p.depth() > 0).unwrap();
            ed.caret(Pos::new(StoryRef::Body, cell, 0));
            let tail = ed.text_box("");
            ed.link(0, 1);
            ed.select(1);
            ed.action("table.selectTable");
            let table = ed.cell_range().unwrap().table.clone();
            ed.action(command);
            assert_eq!(ed.doc.table(StoryRef::Body, &table).is_some(), keep_table);
            assert!(ed.doc.parts[&ids[0]].body.next.is_none());
            assert!(!ed.doc.parts.contains_key(&tail));
            ed.action("edit.undo");
            check(&ed, &[ids[0], tail]);
        }
    }

    #[test]
    fn replacing_a_linked_frame_splices_the_chain_and_pasting_itself_keeps_its_place() {
        let verbs = [
            ("edit.paste", json!({})),
            ("edit.pasteMerge", json!({})),
            ("edit.pasteText", json!({})),
            ("insert.textBox", json!({})),
            ("insert.picture", photo(30.0)),
            ("insert.table", json!({"rows": 1, "cols": 1})),
        ];
        for (command, args) in verbs {
            for (replace, keep) in [(1, 2), (2, 1)] {
                let (mut ed, ids) = frames(&[FLOW, "", "", "Spare"]);
                ed.link(0, 1);
                ed.link(1, 2);
                ed.select(3);
                ed.action("edit.copy");
                ed.select(replace);
                ed.do_(command, args.clone());
                assert!(!ed.doc.parts.contains_key(&ids[replace]), "{command}, frame {replace}");
                check(&ed, &[ids[0], ids[keep]]);
                ed.action("edit.undo");
                check(&ed, &ids[..3]);
            }
        }
        let (mut ed, ids) = linked(3);
        ed.select(1);
        ed.action("edit.copy");
        ed.action("edit.paste");
        let result = ed.doc.text_box_chains();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].len(), 3);
        assert_eq!((result[0][0], result[0][2]), (ids[0], ids[2]));
    }
}

mod placement {
    use super::*;
    use document::para::{Anchor, Float, PAGE_BREAK};

    #[test]
    fn a_drag_follows_the_page_and_line_of_a_continued_paragraph() {
        let clause = "Turn the page while the same paragraph continues. ";
        for (text, offset, height) in [
            (clause.repeat(400), None, 275.0),
            (format!("{}{PAGE_BREAK}{}", clause.repeat(20), clause.repeat(40)), Some(clause.len() * 20 + PAGE_BREAK.len_utf8()), 80.0),
        ] {
            let mut ed = Editor::with_text(&text);
            ed.rect();
            ed.wrap("square");
            ed.do_("arrange.bounds", json!({"page": 0, "x": 85, "y": 230, "width": 100, "height": 50}));
            let initial = ed.page_object(0);
            let depth = ed.undo_depth();
            ed.do_("arrange.bounds", json!({"page": 1, "x": 108, "y": height}));
            let landing = ed.page_object(1);
            position(&landing, 1, 108.0, height);
            assert!(landing.off > 0);
            if let Some(after_break) = offset {
                assert_eq!(landing.off, after_break);
            }
            assert_eq!(ed.doc.body.len(), 1);
            assert_eq!(ed.undo_depth(), depth + 1);
            ed.action("edit.undo");
            assert_eq!(ed.page_object(0).rect, initial.rect);
            ed.action("edit.redo");
            ed.do_("arrange.bounds", json!({"page": 0, "x": 120, "y": 300}));
            let first_page = ed.page_object(0);
            position(&first_page, 0, 120.0, 300.0);
            assert_eq!(first_page.off, 0);
        }
    }

    #[test]
    fn wrapping_space_does_not_move_a_dropped_picture_back_over_a_break() {
        for spacing in [0.0, 6.0, 12.0] {
            let mut ed = Editor::with_text("Before\nAfter");
            ed.caret(Pos::body(1, 0));
            ed.do_("layout.break", json!({"kind": "page"}));
            ed.caret(Pos::body(0, 0));
            ed.picture(120.0);
            ed.wrap("square");
            super::super::select::with_float(&mut ed, |f| {
                f.dist = spacing;
                f.dist_top = spacing;
                f.dist_bottom = spacing;
            })
            .unwrap();
            let before = serde_json::to_value(&ed.doc.body).unwrap();
            let depth = ed.undo_depth();
            ed.do_("arrange.bounds", json!({"page": 1, "x": 103, "y": 110}));
            position(&ed.page_object(1), 1, 103.0, 110.0);
            assert_eq!(ed.undo_depth(), depth + 1);
            let saved = serde_json::to_value(&ed.doc.body).unwrap();
            ed.action("edit.undo");
            assert_eq!(serde_json::to_value(&ed.doc.body).unwrap(), before);
            ed.action("edit.redo");
            assert_eq!(serde_json::to_value(&ed.doc.body).unwrap(), saved);
            position(&ed.reopened().page_object(1), 1, 103.0, 110.0);
        }
    }

    #[test]
    fn editor_hit_testing_drives_resize_drag_and_nudge_for_shapes_and_images() {
        for kind in ["rectangle", "ellipse", "star", "arrow", "picture"] {
            let mut ed = Editor::with_text("Before ");
            ed.action("caret.docEnd");
            if kind == "picture" {
                ed.picture(85.0);
            } else {
                ed.do_("insert.shape", json!({"kind": kind}));
            }
            assert!(selected(&ed).is_some(), "{kind}");
            ed.do_("select.collapse", json!({"end": true}));
            ed.text(" after");
            assert!(selected(&ed).is_none(), "{kind}");
            let old = ed.page_object(0);
            let click = ed.layout().object_at(old.page, old.rect.x + old.rect.w / 2.0, old.rect.y + old.rect.h / 2.0, 4.0).unwrap();
            let pos = click.pos();
            assert_eq!(pos, old.pos());
            ed.range(pos.clone(), Pos { off: pos.off + OBJ_BYTES, ..pos });
            ed.do_("arrange.bounds", json!({"width": 155, "height": 86}));
            let resized = ed.page_object(0);
            assert_eq!((resized.rect.w, resized.rect.h, resized.wrap), (155.0, 86.0, Wrap::Inline));
            let moved = ed.do_("arrange.bounds", json!({"page": 0, "x": 242, "y": 298}));
            assert_eq!(moved["object"]["float"]["wrap"], "square");
            let placed = ed.page_object(0);
            position(&placed, 0, 242.0, 298.0);
            assert_eq!((placed.rect.w, placed.rect.h), (155.0, 86.0));
            assert!(selected(&ed).is_some(), "{kind}");
            ed.do_("arrange.nudge", json!({"dx": 5, "dy": -3}));
            position(&ed.page_object(0), 0, 247.0, 295.0);
            assert_eq!(ed.doc.plain_text(StoryRef::Body).replace(OBJ, ""), "Before  after");
            ed.action("edit.undo");
            assert_eq!(ed.page_object(0).rect, placed.rect);
        }
    }

    #[test]
    fn line_handles_work_in_drawn_coordinates_without_moving_the_other_endpoint() {
        let mut ed = Editor::with_text("");
        let float =
            Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Page, v_rel: Anchor::Page, x: 240.0, y: 510.0, flip_v: true, ..Default::default() };
        ed.doc.insert_object(&Pos::body(0, 0), floating_shape(ShapeKind::Line, 90.0, 90.0, float), &Default::default()).unwrap();
        ed.select(0);
        let drawn = |ed: &Editor, points: [(usize, usize); 3]| {
            let layout = ed.export_layout();
            let pix = page_render::render_page(&ed.doc, &layout.pages[0], 1.0, &Default::default());
            points.map(|(x, y)| {
                (y - 4..=y + 4).any(|row| {
                    (x - 4..=x + 4).any(|col| {
                        let index = (row * pix.width() as usize + col) * 4;
                        pix.pixels[index..index + 3].iter().all(|shade| *shade < 125)
                    })
                })
            })
        };
        assert_eq!(drawn(&ed, [(243, 597), (327, 513), (243, 513)]), [true, true, false]);
        ed.do_("shape.connect", json!({"end": {"x": 380, "y": 550}}));
        assert_eq!(drawn(&ed, [(243, 599), (377, 551), (327, 513)]), [true, true, false]);
    }

    #[test]
    fn level_lines_preserve_zero_height_on_moves_and_connect_only_when_floating() {
        for kind in [ShapeKind::Line, ShapeKind::StraightConnector] {
            for wrap in [Wrap::InFrontOfText, Wrap::Inline] {
                let mut ed = Editor::with_text("");
                let float = Float { wrap, x: 60.0, y: 125.0, ..Default::default() };
                ed.doc.insert_object(&Pos::body(0, 0), floating_shape(kind, 150.0, 0.0, float), &Default::default()).unwrap();
                ed.select(0);
                assert_eq!(ed.why_disabled("shape.connect").is_none(), wrap != Wrap::Inline);
                if wrap != Wrap::Inline {
                    ed.do_("arrange.bounds", json!({"page": 0, "x": 156, "y": 294}));
                    let line = ed.page_object(0);
                    position(&line, 0, 156.0, 294.0);
                    assert_eq!((line.rect.w, line.rect.h), (150.0, 0.0));
                    ed.do_("arrange.bounds", json!({"height": 0}));
                    assert_eq!(ed.page_object(0).rect.h, min_size(&ed.object()));
                }
                assert_eq!(ed.run("shape.connect", &json!({"end": {"x": 282, "y": 185}})).is_ok(), wrap != Wrap::Inline);
            }
        }
    }

    fn inline_photo() -> Editor {
        let mut ed = Editor::with_text("North hall.\nSouth hall.");
        ed.caret(Pos::body(1, 0));
        ed.action("format.bold");
        ed.picture(80.0);
        ed.select(0);
        ed
    }

    fn text_with_objects(ed: &Editor) -> String {
        ed.doc
            .para_paths(StoryRef::Body)
            .iter()
            .filter_map(|p| ed.doc.para(StoryRef::Body, p))
            .map(|p| p.text.replace(OBJ, "◼"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn inline_drag_moves_or_duplicates_the_picture_at_a_text_offset() {
        for command in ["arrange.bounds", "arrange.copyTo"] {
            let mut ed = inline_photo();
            let before = text_with_objects(&ed);
            assert_eq!(before, "North hall.\n◼South hall.");
            ed.clipboard_text = "Unrelated copy".into();
            let target = Pos::body(0, 5);
            ed.do_(command, json!({"to": target}));
            let (pos, object) = selected(&ed).unwrap();
            assert_eq!(pos, target);
            assert!(!object.is_floating());
            assert_eq!(&text_with_objects(&ed), if command.ends_with("bounds") { "North◼ hall.\nSouth hall." } else { "North◼ hall.\n◼South hall." });
            assert_eq!(ed.doc.para_at(&pos).unwrap().props_of_char(pos.off).bold, Some(true));
            assert_eq!(ed.clipboard_text, "Unrelated copy");
            if command.ends_with("bounds") {
                ed.do_(command, json!({"to": Pos::body(0, 13)}));
                assert_eq!(text_with_objects(&ed), "North hall◼.\nSouth hall.");
                ed.action("edit.undo");
                assert_eq!(selected(&ed).unwrap().0, target);
            }
            ed.action("edit.undo");
            assert_eq!(text_with_objects(&ed), before);
            for off in [0, OBJ_BYTES] {
                ed.do_("arrange.bounds", json!({"to": Pos::body(1, off)}));
            }
            assert_eq!(text_with_objects(&ed), before);
            assert_eq!(selected(&ed).unwrap().0, Pos::body(1, 0));
        }
    }

    #[test]
    fn invalid_inline_drops_are_atomic_and_an_oversized_offset_is_clamped() {
        let mut ed = inline_photo();
        let before = text_with_objects(&ed);
        let depth = ed.undo_depth();
        for target in [json!("wrong"), json!(Pos::body(8, 0)), json!({"story": {"part": 400}, "path": [0], "off": 0})] {
            for command in ["arrange.bounds", "arrange.copyTo"] {
                assert!(ed.run(command, &json!({"to": target})).is_err());
            }
        }
        for command in ["arrange.bounds", "arrange.copyTo"] {
            assert!(ed.run(command, &json!({"to": Pos::body(0, 0), "x": 25, "y": 40})).is_err());
        }
        assert_eq!(ed.undo_depth(), depth);
        assert_eq!(text_with_objects(&ed), before);
        ed.do_("arrange.bounds", json!({"to": Pos::body(0, 999_999)}));
        assert_eq!(text_with_objects(&ed), "North hall.◼\nSouth hall.");
        ed.do_("arrange.bounds", json!({"page": 0, "x": 210, "y": 305}));
        assert!(ed.run("arrange.bounds", &json!({"to": Pos::body(1, 0)})).is_err());
    }

    #[test]
    fn cloning_a_floating_selection_keeps_the_source_and_clipboard() {
        let mut ed = Editor::with_text("Floor plan");
        ed.rect();
        ed.do_("arrange.bounds", json!({"page": 0, "x": 114, "y": 215, "width": 83, "height": 55}));
        ed.clipboard_text = "Previously copied".into();
        ed.do_("arrange.copyTo", json!({"page": 0, "x": 298, "y": 218}));
        assert_eq!(ed.clipboard_text, "Previously copied");
        assert_eq!(all_objects(&ed).len(), 2);
        let duplicate = ed.layout().find_object(0, |hit| (hit.rect.x - 298.0).abs() < 0.5).unwrap();
        assert_eq!(selected(&ed).unwrap().0, duplicate.pos());
        assert!(matches!(ed.object(), InlineObject::Shape { .. }));
        assert!(ed.layout().find_object(0, |hit| (hit.rect.x - 114.0).abs() < 0.5).is_some());
        assert!(ed.run("arrange.copyTo", &json!({"page": 0})).is_err());
        ed.action("edit.undo");
        assert_eq!(all_objects(&ed).len(), 1);
        position(&ed.page_object(0), 0, 114.0, 215.0);
    }

    #[test]
    fn inserting_from_the_ribbon_uses_the_current_text_or_object_selection() {
        for (command, args) in [("insert.picture", photo(85.0)), ("insert.icon", json!({"id": "sun"}))] {
            let mut ed = Editor::with_text("Caption above");
            ed.action("caret.docEnd");
            ed.action("text.newParagraph");
            ed.do_(command, args);
            assert!(ed.sel.is_collapsed());
            assert!(selected(&ed).is_some());
            ed.action("text.newParagraph");
            ed.text("Caption below");
            assert_eq!(text_with_objects(&ed), "Caption above\n◼\nCaption below");
            assert_eq!(all_objects(&ed).len(), 1);
            assert_eq!(all_objects(&ed.reopened()).len(), 1);
        }
        let mut ed = Editor::with_text("");
        ed.picture(54.0);
        ed.picture(102.0);
        assert_eq!(ed.action("arrange.selectionPane").as_array().unwrap().len(), 2);
        ed.select(0);
        ed.picture(88.0);
        assert_eq!(all_objects(&ed).len(), 2);
        ed = Editor::with_text("Sail loft");
        ed.range(Pos::body(0, 0), Pos::body(0, 4));
        for (index, kind) in ["rectangle", "ellipse", "star"].into_iter().enumerate() {
            ed.do_("insert.shape", json!({"kind": kind}));
            assert_eq!(all_objects(&ed).len(), index + 1);
            let (first, last) = ed.sel.ordered();
            assert_eq!(last.off - first.off, OBJ_BYTES);
            if index == 0 {
                assert_eq!(first.off, 4);
            }
        }
        assert_eq!(ed.doc.plain_text(StoryRef::Body).replace(OBJ, ""), "Sail loft");
    }
}

mod picture_contract {
    use super::*;
    use image::{Rgba, RgbaImage};
    use document::para::Anchor;

    const INK: Rgba<u8> = Rgba([170, 25, 65, 255]);
    const CLEAR: Rgba<u8> = Rgba([0; 4]);
    const BORDER: Rgba<u8> = Rgba([23, 90, 145, 255]);

    fn insert(ed: &mut Editor, bytes: &[u8]) {
        ed.do_("insert.picture", json!({"data": super::super::super::insert::base64_encode(bytes)}));
    }

    fn bitmap(ed: &Editor) -> RgbaImage {
        image::load_from_memory(&ed.doc.media[&media(ed)]).unwrap().to_rgba8()
    }

    fn encode(img: impl Into<image::DynamicImage>) -> Vec<u8> {
        units::picture::encode_format(&img.into(), image::ImageFormat::Png).unwrap()
    }

    fn media(ed: &Editor) -> String {
        let InlineObject::Image { media, .. } = ed.object() else {
            panic!("expected a picture");
        };
        media
    }

    fn picture(w: u32, h: u32) -> Editor {
        let mut ed = Editor::with_text("");
        insert(&mut ed, &independent_png(w, h));
        ed
    }

    #[test]
    fn borders_use_the_whole_explicit_picture_selection_and_restore_every_picture() {
        for (indices, expected) in [
            (&[2, 0][..], [true, false]),
            (&[2, 0, 1][..], [true, true]),
            (&[0, 2, 1][..], [true, true]),
            (&[0, 1][..], [true, true]),
            (&[2][..], [false, false]),
        ] {
            let mut ed = picture(16, 8);
            insert(&mut ed, &independent_png(24, 12));
            ed.action("caret.docEnd");
            ed.rect();
            ed.action("caret.docStart");
            for index in indices {
                ed.do_("select.addObject", json!({"index": index}));
            }
            let selection = (ed.sel.clone(), ed.also_selected.clone());
            let old = all_objects(&ed);
            let depth = ed.undo_depth();
            let result = ed.run("picture.border", &json!({"width": 3}));
            let allowed = expected.contains(&true);
            assert_eq!(result.is_ok(), allowed);
            assert_eq!(ed.undo_depth(), depth + usize::from(allowed));
            assert_eq!((&ed.sel, &ed.also_selected), (&selection.0, &selection.1));
            assert_eq!(all_objects(&ed)[2], old[2]);
            let borders: Vec<_> = all_objects(&ed)
                .into_iter()
                .filter_map(|(_, obj)| match obj {
                    InlineObject::Image { media, .. } => Some(ed.picture_looks.get(&media).is_some_and(|look| look.border.is_some())),
                    _ => None,
                })
                .collect();
            assert_eq!(borders, expected, "{indices:?}");
            if allowed {
                ed.action("edit.undo");
                assert_eq!(all_objects(&ed), old);
            }
        }
    }

    #[test]
    fn pictures_in_a_text_selection_can_take_a_border_without_touching_text_or_shapes() {
        for kinds in [&[false, true][..], &[true, false], &[false]] {
            let mut ed = Editor::with_text("Ahead ");
            for picture in kinds {
                ed.action("caret.docEnd");
                if *picture {
                    ed.picture(28.0);
                } else {
                    ed.rect();
                }
            }
            ed.action("caret.docEnd");
            ed.text(" behind");
            ed.range(Pos::body(0, 0), ed.doc.end_of(StoryRef::Body));
            assert!(object_selection(&ed).is_none());
            let selection = ed.sel.clone();
            let old = all_objects(&ed);
            let text = ed.doc.plain_text(StoryRef::Body);
            let depth = ed.undo_depth();
            if !kinds[0] {
                assert!(matches!(ed.run("picture.crop", &json!({"left": 0.1})), Err(CmdError::Disabled(_))));
            }
            let result = ed.run("picture.border", &json!({"width": 5}));
            let expected = kinds.contains(&true);
            assert_eq!(result.is_ok(), expected);
            assert_eq!(ed.sel, selection);
            assert!(ed.also_selected.is_empty());
            assert_eq!(ed.doc.plain_text(StoryRef::Body), text);
            let changed = all_objects(&ed);
            for (a, b) in old.iter().zip(&changed) {
                if let InlineObject::Image { media, .. } = &b.1 {
                    assert!(ed.picture_looks[media].border.is_some());
                } else {
                    assert_eq!(a, b);
                }
            }
            assert_eq!(ed.undo_depth(), depth + usize::from(expected));
            if expected {
                ed.action("edit.undo");
                assert_eq!(all_objects(&ed), old);
                assert_eq!(ed.sel, selection);
            }
        }
    }

    fn unchecked_png_dimensions(width: u32, height: u32) -> Vec<u8> {
        let mut data = independent_png(8, 8);
        data[16..20].copy_from_slice(&width.to_be_bytes());
        data[20..24].copy_from_slice(&height.to_be_bytes());
        let checksum = data[12..29]
            .iter()
            .fold(!0_u32, |rolling, byte| (0..8).fold(rolling ^ u32::from(*byte), |bits, _| (bits >> 1) ^ (0xEDB8_8320 * (bits & 1))));
        data[29..33].copy_from_slice(&(!checksum).to_be_bytes());
        data
    }

    #[test]
    fn picture_edits_bound_source_decoding_and_destination_surface_size() {
        let mut ed = Editor::with_text("");
        insert(&mut ed, &unchecked_png_dimensions(18_000, 21_000));
        let edits = [
            ("picture.corrections", json!({"brightness": 10})),
            ("picture.color", json!({"mode": "sepia"})),
            ("picture.removeBackground", json!({})),
            ("picture.style", json!({"style": "shadow"})),
        ];
        let mut thin = Editor::with_text("");
        insert(&mut thin, &encode(image::GrayImage::new(1, 2_000_000)));
        let frames = [
            ("picture.style", json!({"style": "thickFrame"})),
            ("picture.style", json!({"style": "shadow"})),
            ("picture.style", json!({})),
            ("picture.border", json!({"width": 200})),
        ];
        for (ed, edits) in [(&mut ed, edits), (&mut thin, frames)] {
            let before = (media(ed), ed.doc.media.len(), ed.undo_depth());
            for (verb, args) in edits {
                let error = ed.run(verb, &args).unwrap_err().to_string();
                assert!(error.contains("editing size limit"), "{verb}: {error}");
                assert_eq!((media(ed), ed.doc.media.len(), ed.undo_depth()), before);
            }
        }
        assert_eq!(grown(u32::MAX, 1, 1), None);
    }

    fn equal_with_rounding(actual: &RgbaImage, expected: &RgbaImage) {
        assert_eq!(actual.dimensions(), expected.dimensions());
        for (a, b) in actual.pixels().zip(expected.pixels()) {
            assert!(a.0.into_iter().zip(b.0).all(|(x, y)| x.abs_diff(y) <= 2), "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn shadow_pixels_match_a_gaussian_reference() {
        for (w, h) in [(86, 43), (400, 221), (39, 305)] {
            let image = RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 3) as u8, (y * 11) as u8, 115, if (x + y) % 4 == 0 { 255 } else { 110 }]));
            let margin = (w.max(h) / 40).max(4);
            let start = margin + margin / 2;
            let mask = RgbaImage::from_fn(w + 2 * margin, h + 2 * margin, |x, y| {
                if (start..start + w).contains(&x) && (start..start + h).contains(&y) { Rgba([0, 0, 0, 90]) } else { CLEAR }
            });
            let mut expected = image::imageops::blur(&mask, margin as f32 / 2.0);
            image::imageops::overlay(&mut expected, &image, 0, 0);
            let actual = picture_style(image.into(), "shadow", None).unwrap().to_rgba8();
            equal_with_rounding(&actual, &expected);
        }
    }

    #[test]
    fn removing_background_clears_only_border_connected_pixels_with_bounded_scratch() {
        let mut white = RgbaImage::from_pixel(2000, 2000, Rgba([248, 248, 248, 255]));
        assert!(clear_background(&mut white, 30.0) <= 16008);
        assert!(white.pixels().all(|pixel| *pixel == Rgba([248, 248, 248, 0])));
        let mut enclosed = RgbaImage::from_fn(66, 50, |x, y| {
            let room = (16..48).contains(&x) && (12..38).contains(&y);
            let interior = (19..45).contains(&x) && (15..35).contains(&y);
            if room && !interior { INK } else { Rgba([255; 4]) }
        });
        clear_background(&mut enclosed, 30.0);
        for (x, y, alpha) in [(0, 0, 0), (4, 25, 0), (16, 25, 255), (21, 25, 255)] {
            assert_eq!(enclosed.get_pixel(x, y)[3], alpha);
        }
        assert_eq!(clear_background(&mut RgbaImage::new(0, 0), 30.0), 0);
    }

    fn decorate(img: &RgbaImage, style: Option<&str>, border: Option<u32>) -> RgbaImage {
        let mut ed = Editor::with_text("");
        insert(&mut ed, &encode(img.clone()));
        if let Some(style) = style {
            ed.do_("picture.style", json!({"style": style}));
        }
        if let Some(width) = border {
            ed.do_("picture.border", json!({"width": width, "color": "175A91"}));
        }
        bitmap(&ed)
    }

    #[test]
    fn picture_decoration_retains_source_alpha_and_fills_only_the_new_margin() {
        let cutout = RgbaImage::from_fn(40, 30, |x, y| if (10..30).contains(&x) && (8..22).contains(&y) { INK } else { CLEAR });
        for (style, border) in [(None, Some(4)), (Some("simpleFrame"), None), (Some("thickFrame"), None)] {
            let out = decorate(&cutout, style, border);
            let (dx, dy) = ((out.width() - 40) / 2, (out.height() - 30) / 2);
            if border.is_some() {
                assert_eq!((dx, dy, *out.get_pixel(0, 0)), (4, 4, BORDER));
            }
            assert_eq!(out.get_pixel(0, 0)[3], 255);
            assert_eq!(*out.get_pixel(dx, dy), CLEAR);
            assert_eq!(*out.get_pixel(dx + 20, dy + 15), INK);
        }
        let solid = RgbaImage::from_pixel(40, 30, INK);
        let mut holed = solid.clone();
        for y in 13..18 {
            for x in 17..24 {
                holed.put_pixel(x, y, CLEAR);
            }
        }
        for style in ["rounded", "softEdge", "shadow"] {
            let styled = decorate(&solid, Some(style), None);
            let bordered = decorate(&solid, Some(style), Some(4));
            let mut combined = RgbaImage::from_pixel(styled.width() + 8, styled.height() + 8, BORDER);
            image::imageops::overlay(&mut combined, &styled, 4, 4);
            equal_with_rounding(&bordered, &combined);
            assert!(bordered.pixels().all(|pixel| pixel[3] == 255), "{style}");
            assert_eq!(*bordered.get_pixel(24, 19), INK);
            let center = *decorate(&holed, Some(style), None).get_pixel(20, 15);
            assert_eq!(*decorate(&holed, Some(style), Some(4)).get_pixel(24, 19), center);
            assert!(center[3] < 255);
        }
        let rounded = decorate(&solid, Some("rounded"), Some(4));
        assert_eq!(*rounded.get_pixel(4, 4), BORDER);
        for style in ["rounded", "softEdge"] {
            let img = decorate(&cutout, Some(style), Some(4));
            for (x, y) in [(4, 4), (img.width() - 5, 4), (4, img.height() - 5), (img.width() - 5, img.height() - 5), (6, 19)] {
                assert_eq!(img.get_pixel(x, y)[3], 0);
            }
        }
    }

    #[test]
    fn absolute_pixel_edits_are_idempotent_and_reset_to_the_original() {
        let mut ed = picture(22, 11);
        let initial = bitmap(&ed);
        for (percent, alpha) in [(80, 50), (0, 255), (50, 127), (50, 127), (10, 229)] {
            ed.do_("picture.transparency", json!({"percent": percent}));
            assert!(bitmap(&ed).pixels().all(|p| p[3] == alpha));
            if percent == 0 {
                assert_eq!(bitmap(&ed), initial);
            }
        }
        ed.do_("picture.corrections", json!({"brightness": 17}));
        assert_ne!(bitmap(&ed), initial);
        ed.do_("picture.corrections", json!({"brightness": 0}));
        assert_eq!(bitmap(&ed), initial);
        for sharpen in [-1e-40_f64, -1e-45, -1e-38, 1e-40, -1e-30, 0.0, -0.5] {
            ed.do_("picture.corrections", json!({"sharpen": sharpen}));
        }
        ed.do_("picture.color", json!({"mode": "saturation", "saturation": 0}));
        assert!(bitmap(&ed).pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        ed.do_("picture.color", json!({"mode": "saturation", "saturation": 100}));
        equal_with_rounding(&bitmap(&ed), &initial);
        ed.action("picture.reset");
        assert_eq!(bitmap(&ed), initial);
    }

    fn effects(ed: &Editor) -> PicFx {
        let InlineObject::Image { fx, .. } = ed.object() else {
            panic!("expected a picture");
        };
        fx
    }

    fn set_effects(ed: &mut Editor, effects: PicFx) {
        with_obj(ed, |obj| {
            let InlineObject::Image { fx, .. } = obj else {
                panic!("expected a picture");
            };
            *fx = effects;
        })
        .unwrap();
    }

    #[test]
    fn imported_corrections_are_overridden_by_the_corresponding_command_only() {
        let mut ed = picture(24, 12);
        let original = (media(&ed), bitmap(&ed));
        let imported = PicFx::new(72_000, -62_000, 50_000);
        let luminance = PicFx::new(72_000, -62_000, 0);
        set_effects(&mut ed, imported);
        ed.do_("picture.transparency", json!({"percent": 50}));
        assert_eq!(effects(&ed), luminance);
        assert!(bitmap(&ed).pixels().all(|p| p[3] == 127));
        ed.do_("picture.transparency", json!({"percent": 0}));
        assert_eq!(effects(&ed), luminance);
        assert_eq!(bitmap(&ed), original.1);
        for (mode, expected) in [("grayscale", luminance), ("saturation", luminance), ("washout", PicFx::default())] {
            ed.do_("picture.color", json!({"mode": mode, "saturation": 100}));
            assert_eq!(effects(&ed), expected);
        }
        set_effects(&mut ed, imported);
        ed.do_("picture.corrections", json!({"brightness": 0}));
        assert_eq!(effects(&ed), PicFx::new(0, 0, 50_000));
        assert_eq!(bitmap(&ed), original.1);
        set_effects(&mut ed, imported);
        ed.action("picture.reset");
        assert_eq!((media(&ed), bitmap(&ed)), original);
        assert_eq!(effects(&ed), PicFx::default());
    }

    #[test]
    fn shared_bitmaps_keep_corrections_local_when_baked_and_reset() {
        let mut doc = Document::new();
        let original = doc.add_media(independent_png(18, 12), "png");
        let tint = PicFx::new(65_000, -65_000, 0);
        for (index, fx) in [tint, PicFx::default()].into_iter().enumerate() {
            let obj = InlineObject::Image {
                media: original.clone(),
                w: 42.0,
                h: 28.0,
                alt: String::new(),
                float: Default::default(),
                crop: [0.0; 4],
                fx,
                ole: None,
            };
            doc.insert_object(&Pos::body(0, index * OBJ_BYTES), obj, &Default::default()).unwrap();
        }
        let mut ed = Editor(Session::new(doc));
        let baked = [0, 1].map(|index| {
            ed.select(index);
            assert_eq!(effects(&ed), if index == 0 { tint } else { PicFx::default() });
            ed.do_("picture.transparency", json!({"percent": 30}));
            media(&ed)
        });
        assert_eq!(baked[0], baked[1]);
        ed.select(1);
        ed.action("picture.reset");
        assert_eq!((media(&ed), effects(&ed)), (original, PicFx::default()));
        ed.select(0);
        assert_eq!(effects(&ed), tint);
    }

    #[test]
    fn decoration_commands_replace_previous_options_and_undo_discards_stale_media_state() {
        let thick = ("picture.style", json!({"style":"thickFrame"}));
        let simple = ("picture.style", json!({"style":"simpleFrame"}));
        let wide = ("picture.border", json!({"width":8}));
        let thin = ("picture.border", json!({"width":2}));
        let invert = ("picture.effects", json!({"effect":"invert"}));
        let poster = ("picture.effects", json!({"effect":"posterize"}));
        let none = ("picture.effects", json!({"effect":"none"}));
        let trace = |commands: &[&(&str, Value)]| {
            let mut ed = picture(80, 40);
            for (id, args) in commands {
                ed.do_(id, args.clone());
            }
            bitmap(&ed)
        };
        for (first, second) in [
            (vec![&thick, &simple], vec![&simple]),
            (vec![&thick, &wide, &thin], vec![&thick, &thin]),
            (vec![&wide, &simple], vec![&simple]),
            (vec![&invert, &poster], vec![&poster]),
            (vec![&invert, &none], vec![]),
        ] {
            assert_eq!(trace(&first), trace(&second));
        }
        let mut ed = picture(80, 40);
        ed.do_(thick.0, thick.1);
        ed.action("edit.undo");
        ed.do_(invert.0, invert.1);
        ed.do_(thin.0, thin.1);
        assert_eq!(bitmap(&ed).dimensions(), (84, 44));
    }

    #[test]
    fn picture_pipeline_keeps_frame_and_supports_wrapping_and_position_commands() {
        let mut ed = picture(20, 10);
        ed.do_("picture.size", json!({"width":100}));
        assert_eq!(obj_size(&ed.object()), (100.0, 50.0));
        let media = ed.doc.media.len();
        ed.do_("picture.color", json!({"mode":"grayscale"}));
        ed.action("picture.removeBackground");
        assert!(ed.doc.media.len() > media);
        ed.do_("arrange.rotate", json!({"direction":"right"}));
        assert_eq!(obj_size(&ed.object()), (100.0, 50.0));
        ed.action("picture.reset");
        ed.wrap("square");
        ed.do_("arrange.wrapText", json!({"side":"largest"}));
        assert_eq!(ed.object().frame().unwrap().2.wrap_text, WrapText::Largest);
        assert!(ed.run("arrange.wrapText", &json!({"side":"middle"})).is_err());
        ed.action("edit.undo");
        assert_eq!(ed.object().frame().unwrap().2.wrap_text, WrapText::BothSides);
        ed.do_("arrange.position", json!({"preset":"topRight"}));
        assert_eq!(ed.action("arrange.selectionPane").as_array().unwrap().len(), 1);
        ed.layout();
        ed.do_("select.collapse", json!({"end":true}));
        ed.text("Words");
        assert!(ed.run("picture.crop", &json!({"left":0.1})).is_err());
    }

    #[test]
    fn anchor_mode_changes_the_reference_frame_without_shifting_the_picture() {
        let mut ed = Editor::with_text("First line\nSecond line");
        ed.action("caret.docEnd");
        ed.picture(100.0);
        assert!(ed.run("arrange.moveWithText", &json!({"value":false})).is_err());
        ed.wrap("square");
        let y = ed.page_object(0).rect.y;
        for value in [false, true] {
            ed.do_("arrange.moveWithText", json!({"value":value}));
            let object = ed.object();
            let anchor = object.frame().unwrap().2;
            assert_eq!(moves_with_text(anchor), value);
            if !value {
                assert_eq!(anchor.v_rel, Anchor::Page);
            }
            assert_near(ed.page_object(0).rect.y, y);
        }
        ed.action("edit.undo");
        assert_eq!(ed.object().frame().unwrap().2.v_rel, Anchor::Page);
    }

    #[test]
    fn rotating_and_mirroring_change_the_frame_and_keep_the_original_bitmap() {
        let mut ed = picture(22, 11);
        ed.do_("picture.size", json!({"width":200}));
        let before = (media(&ed), ed.doc.media.len());
        let spin = |ed: &Editor| ed.object().frame().unwrap().2.spin();
        for (direction, angle) in [("right", 90.0), ("left", 0.0), ("left", 270.0), ("flipHorizontal", 90.0)] {
            ed.do_("arrange.rotate", json!({"direction":direction}));
            assert_eq!(spin(&ed).deg, angle);
            assert_eq!((media(&ed), ed.doc.media.len()), before);
            assert_eq!(obj_size(&ed.object()), (200.0, 100.0));
            if direction == "right" {
                let b = ed.page_object(0).bounds();
                assert_near(b.w, 100.0);
                assert_near(b.h, 200.0);
            }
        }
        assert_eq!(spin(&ed), units::Spin::new(90.0, true, false));
        ed.do_("arrange.rotation", json!({"degrees":-30}));
        assert_eq!(spin(&ed), units::Spin::new(330.0, true, false));
        assert!(ed.run("arrange.rotation", &json!({"degrees":"NaN"})).is_err());
        assert!(ed.run("arrange.rotate", &json!({"direction":"sideways"})).is_err());
        ed.action("edit.undo");
        assert_eq!(spin(&ed), units::Spin::new(90.0, true, false));
        ed.do_("select.collapse", json!({"end":true}));
        ed.do_("insert.shape", json!({"kind":"textBox"}));
        ed.do_("arrange.rotation", json!({"degrees":45}));
        assert_eq!(spin(&ed).deg, 45.0);
    }
}

mod geometry {
    use super::*;
    use document::para::{Anchor, FloatAlign, MAX_GROUP_CHILDREN};

    fn rect_at(ed: &mut Editor, pos: &Pos) -> [f32; 4] {
        let r = ed.layout().object(pos, 0).unwrap().rect;
        [r.x, r.y, r.w, r.h]
    }

    fn expect_rect(a: [f32; 4], b: [f32; 4]) {
        for (a, b) in a.into_iter().zip(b) {
            assert_near(a, b);
        }
    }

    fn choose(ed: &mut Editor, indices: impl IntoIterator<Item = usize>) {
        let positions: Vec<_> = all_objects(ed).into_iter().map(|(p, _)| p).collect();
        let mut positions = indices.into_iter().map(|index| positions[index].clone());
        let first = positions.next().unwrap();
        ed.range(first.clone(), Pos { off: first.off + OBJ_BYTES, ..first });
        ed.also_selected = positions.collect();
    }

    fn put_shape(ed: &mut Editor, kind: &str, [x, y, w, h]: [f32; 4]) {
        ed.do_("insert.shape", json!({"kind":kind,"width":w,"height":h}));
        ed.do_("arrange.bounds", json!({"page":0,"x":x,"y":y}));
    }

    #[test]
    fn grouping_translates_and_scales_its_members_then_restores_editable_shapes() {
        let pair = || {
            let mut ed = Editor::with_text("");
            put_shape(&mut ed, "rectangle", [86.0, 137.0, 100.0, 50.0]);
            put_shape(&mut ed, "ellipse", [286.0, 187.0, 60.0, 40.0]);
            ed
        };
        let mut ed = pair();
        assert!(ed.run("arrange.group", &json!({})).is_err());
        ed.do_("select.addObject", json!({"index":0}));
        let result = ed.action("arrange.group");
        let group: Pos = serde_json::from_value(result["pos"].clone()).unwrap();
        assert_eq!(ed.action("arrange.selectionPane")[0]["kind"], "group");
        assert!(ed.also_selected.is_empty());
        expect_rect(rect_at(&mut ed, &group), [86.0, 137.0, 260.0, 90.0]);
        ed.do_("arrange.nudge", json!({"dx":22,"dy":15}));
        let [x, y, w, h] = rect_at(&mut ed, &group);
        let expected = [[108.0, 152.0, 100.0, 50.0], [308.0, 202.0, 60.0, 40.0]];
        for ((member, _), expect) in ed.object().group_rects(x, y, w, h).into_iter().zip(expected) {
            expect_rect(member, expect);
        }
        assert_eq!(ed.layout().pages[0].items.iter().filter(|entry| matches!(entry, layout::Placed::Shape { .. })).count(), 2);
        ed.action("arrange.ungroup");
        let objects = all_objects(&ed);
        assert_eq!(objects.len(), 2);
        for ((pos, _), wanted) in objects.into_iter().zip(expected) {
            expect_rect(rect_at(&mut ed, &pos), wanted);
        }
        assert_eq!(picked_objects(&ed).len(), 2);
        ed.action("arrange.group");
        assert_eq!(all_objects(&ed).len(), 1);
        ed.action("edit.undo");
        assert_eq!(all_objects(&ed).len(), 2);
        let objects = ["picture.size", "arrange.bounds"].map(|verb| {
            let mut ed = pair();
            choose(&mut ed, 0..2);
            ed.action("arrange.group");
            assert_eq!(ed.action("arrange.selectionPane")[0]["size"], json!([260.0, 90.0]));
            ed.do_(verb, json!({"width":390,"height":180}));
            assert_eq!(ed.action("arrange.selectionPane")[0]["size"], json!([390.0, 180.0]));
            ed.object()
        });
        assert_eq!(objects[0], objects[1]);
        expect_rect(objects[0].group_rects(0.0, 0.0, 390.0, 180.0)[1].0, [300.0, 100.0, 90.0, 80.0]);
    }

    #[test]
    fn the_group_child_budget_counts_members_of_subgroups() {
        let mut ed = Editor::with_text("");
        for _ in 0..=MAX_GROUP_CHILDREN {
            put_shape(&mut ed, "rectangle", [100.0, 100.0, 10.0, 10.0]);
        }
        choose(&mut ed, 0..=MAX_GROUP_CHILDREN);
        assert_eq!(picked_objects(&ed).len(), MAX_GROUP_CHILDREN + 1);
        let before = ed.doc.clone();
        assert!(ed.run("arrange.group", &json!({})).is_err());
        assert_eq!(ed.doc, before);
        choose(&mut ed, 0..MAX_GROUP_CHILDREN - 1);
        ed.action("arrange.group");
        assert_eq!(all_objects(&ed).len(), 3);
        let mut batches = all_objects(&ed)
            .iter()
            .enumerate()
            .filter_map(|(i, (_, obj))| matches!(obj, InlineObject::Shape { .. }).then_some(i))
            .collect::<Vec<_>>();
        batches.sort_unstable();
        choose(&mut ed, batches);
        ed.action("arrange.group");
        assert_eq!(all_objects(&ed).len(), 2);
        choose(&mut ed, 0..2);
        let before = ed.doc.clone();
        assert!(ed.run("arrange.group", &json!({})).is_err());
        assert_eq!(ed.doc, before);
    }

    fn paint(ed: &Editor) -> Vec<u8> {
        let l = ed.export_layout();
        page_render::render_page(&ed.doc, &l.pages[0], 1.0, &Default::default()).pixels
    }

    fn same_ink(a: &[u8], b: &[u8], limit: usize) {
        assert_eq!(a.len(), b.len());
        let change = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(x, y)| x != y).count();
        assert!(change <= limit, "{change} changed pixels");
    }

    #[test]
    fn rotations_survive_grouping_docx_and_ungrouping() {
        for (member_rotation, group_rotation) in [(30.0, 0.0), (90.0, 0.0), (0.0, 0.0), (0.0, 90.0)] {
            let mut ed = Editor::with_text("");
            put_shape(&mut ed, "rectangle", [107.0, 104.0, 80.0, 40.0]);
            put_shape(&mut ed, "arrow", [257.0, 104.0, 80.0, 40.0]);
            ed.do_("arrange.rotation", json!({"degrees":member_rotation}));
            let before = paint(&ed);
            choose(&mut ed, 0..2);
            ed.action("arrange.group");
            let InlineObject::Group { children, float, .. } = ed.object() else {
                panic!("expected group");
            };
            assert_eq!(float.rot, 0.0);
            assert_eq!(children.iter().map(|member| member.obj.frame().unwrap().2.rot).collect::<Vec<_>>(), [0.0, member_rotation]);
            assert!(children.iter().all(|c| matches!(c.obj, InlineObject::Shape { .. })));
            same_ink(&before, &paint(&ed), 19);
            same_ink(&before, &paint(&ed.reopened()), 19);
            if group_rotation > 0.0 {
                ed.do_("arrange.rotation", json!({"degrees":group_rotation}));
            }
            let before = paint(&ed);
            ed.action("arrange.ungroup");
            let objects = all_objects(&ed);
            assert_eq!(objects.len(), 2);
            assert_eq!(objects[0].1.frame().unwrap().2.rot, group_rotation);
            assert_eq!(objects[1].1.frame().unwrap().2.rot, member_rotation + group_rotation);
            if group_rotation == 90.0 {
                let a = rect_at(&mut ed, &objects[0].0);
                let b = rect_at(&mut ed, &objects[1].0);
                assert_near(a[0], b[0]);
                assert!(a[1] < b[1]);
            }
            same_ink(&before, &paint(&ed), 19);
            ed.action("edit.undo");
            assert!(matches!(ed.object(), InlineObject::Group { .. }));
            same_ink(&before, &paint(&ed), 0);
        }
    }

    fn image(w: u32, h: u32) -> Editor {
        let mut ed = Editor::with_text("");
        ed.do_("insert.picture", json!({"data":super::super::super::insert::base64_encode(&independent_png(w,h))}));
        ed
    }

    fn image_props(ed: &Editor) -> (String, [f32; 4], (f32, f32)) {
        let InlineObject::Image { alt, crop, w, h, .. } = ed.object() else {
            panic!("expected image");
        };
        (alt, crop, (w, h))
    }

    #[test]
    fn crop_and_alt_text_round_trip_and_reject_out_of_range_geometry() {
        let mut ed = image(20, 10);
        ed.do_("picture.altText", json!({"text":"Colored seal"}));
        ed.do_("picture.size", json!({"width":200,"height":100,"lockAspect":false}));
        let uncropped = ed.undo_depth();
        ed.do_("picture.crop", json!({"left":0.25,"bottom":0.1,"width":150,"height":90}));
        let cropped = image_props(&ed);
        assert_eq!(cropped, ("Colored seal".into(), [0.25, 0.0, 0.0, 0.1], (150.0, 90.0)));
        let mut reopened = ed.reopened();
        reopened.select(0);
        assert_eq!(image_props(&reopened), cropped);
        assert_eq!(ed.undo_depth(), uncropped + 1);
        ed.action("edit.undo");
        assert_eq!(image_props(&ed).1, [0.0; 4]);
        assert_eq!(image_props(&ed).2, (200.0, 100.0));
        ed.do_("picture.crop", json!({"left":9,"right":-3,"width":"invalid","height":-5}));
        let (_, crop, (w, h)) = image_props(&ed);
        assert_eq!(crop, [0.95, 0.0, 0.0, 0.0]);
        assert_eq!(w, 200.0);
        assert!(h >= 1.0);
        for (args, [left, right], width) in
            [(json!({"left":0.9}), [0.9, 0.0], 1.5), (json!({"left":0.9,"right":0.9}), [0.9, 0.05], 0.75), (json!({"right":4}), [0.0, 0.95], 0.75)]
        {
            ed.do_("picture.crop", args);
            let crop = image_props(&ed).1;
            for (a, b) in crop.into_iter().zip([left, 0.0, right, 0.0]) {
                assert!((a - b).abs() < 1e-5);
            }
            assert!((cropped_original_size(&ed, &ed.object()).unwrap().0 - width).abs() < 1e-3);
        }
    }

    #[test]
    fn floating_crop_keeps_the_visible_origin_after_mirroring() {
        for mirror in [false, true] {
            let mut ed = image(20, 10);
            ed.do_("picture.size", json!({"width":200,"height":100,"lockAspect":false}));
            ed.wrap("square");
            ed.do_("arrange.rotation", json!({"degrees":0,"flipH":mirror,"flipV":mirror}));
            let xy = |ed: &Editor| {
                let object = ed.object();
                let f = object.frame().unwrap().2;
                (f.x, f.y)
            };
            let (x, y) = xy(&ed);
            let args = if mirror {
                json!({"right":0.25,"bottom":0.1,"width":150,"height":90})
            } else {
                json!({"left":0.25,"top":0.1,"width":150,"height":90})
            };
            ed.do_("picture.crop", args.clone());
            let shifted = xy(&ed);
            assert_near(shifted.0, x + 50.0);
            assert_near(shifted.1, y + 10.0);
            if mirror {
                ed.do_("picture.crop", json!({"left":0.25,"right":0.25,"bottom":0.1,"width":100,"height":90}));
                assert_near(xy(&ed).0, shifted.0);
                ed.action("edit.undo");
            }
            ed.action("edit.undo");
            assert_eq!(xy(&ed), (x, y));
        }
    }

    #[test]
    fn size_preserves_original_pixel_geometry_through_compress_crop_and_scale() {
        let mut ed = image(40, 20);
        assert_eq!(obj_size(&ed.object()), (30.0, 15.0));
        ed.do_("picture.size", json!({"width":270,"height":120,"lockAspect":false}));
        ed.do_("picture.compress", json!({"maxPixels":32}));
        let InlineObject::Image { media, .. } = ed.object() else {
            panic!("expected picture");
        };
        assert_eq!(page_render::image_size(&ed.doc.media[&media]), Some((32, 16)));
        assert_eq!(original_size(&ed, &media), Some(OriginalSize { extent: units::Point::new(30.0, 15.0), pixels: Some((40, 20)) }));
        ed.do_("picture.size", json!({"original":true}));
        assert_eq!(obj_size(&ed.object()), (30.0, 15.0));
        ed.do_("picture.size", json!({"original":true,"scale":250}));
        assert_eq!(obj_size(&ed.object()), (75.0, 37.5));
        ed.do_("picture.crop", json!({"left":0.25,"right":0.25}));
        ed.do_("picture.size", json!({"original":true}));
        assert_eq!(obj_size(&ed.object()), (15.0, 15.0));
        ed.action("edit.undo");
        assert_eq!(obj_size(&ed.object()), (75.0, 37.5));
        ed.rect();
        assert!(ed.run("picture.size", &json!({"original":true})).is_err());
        let mut ed = image(400, 100);
        for start in [(3000.0, 1012.5), (4050.0, 0.0), (100.0, 100.0)] {
            with_obj(&mut ed, |o| o.set_size(start.0, start.1)).unwrap();
            ed.do_("picture.size", json!({"original":true,"scale":1350}));
            assert_eq!(obj_size(&ed.object()), (4000.0, 1000.0));
        }
        ed.do_("picture.size", json!({"original":true,"scale":5400,"width":200,"lockAspect":false}));
        assert_eq!(obj_size(&ed.object()), (200.0, 4000.0));
    }

    #[test]
    fn size_limits_are_applied_to_edited_axes_and_scaled_pairs() {
        let mut ed = image(40, 20);
        for (args, expected) in [
            (json!({"width":9000}), (4000.0, 2000.0)),
            (json!({"scale":1000}), (4000.0, 2000.0)),
            (json!({"width":9000,"height":10}), (4000.0, 10.0)),
            (json!({"height":30,"lockAspect":false}), (4000.0, 30.0)),
            (json!({"width":50,"height":200}), (50.0, 200.0)),
            (json!({"scale":1}), (1.0, 4.0)),
        ] {
            ed.do_("picture.size", args);
            assert_eq!(obj_size(&ed.object()), expected);
        }
        for (w, h, want) in [(0.5, 5000.0, (1.0, 4000.0)), (f32::NAN, 10.0, (1.0, 10.0)), (f32::INFINITY, 10.0, (4000.0, 10.0))] {
            assert_eq!(fit_size(w, h, true), want);
        }
        for args in [json!({"width":0,"height":-10}), json!({"width":50000,"height":60000}), json!({"scale":1e40}), json!({"scale":-2})] {
            ed.do_("picture.size", args);
            let (w, h) = obj_size(&ed.object());
            assert!((1.0..=4000.0).contains(&w) && (1.0..=4000.0).contains(&h));
        }
        ed.do_("insert.shape", json!({"kind":"straightConnector"}));
        let follow = [
            ((100.0, 0.0), [(200.0, 0.0), (100.0, 200.0), (50.0, 0.0), (200.0, 0.0)]),
            ((0.0, 100.0), [(200.0, 100.0), (0.0, 200.0), (0.0, 50.0), (200.0, 200.0)]),
            ((5000.0, 0.0), [(200.0, 0.0), (5000.0, 200.0), (2500.0, 0.0), (200.0, 0.0)]),
            ((0.0, 5000.0), [(200.0, 5000.0), (0.0, 200.0), (0.0, 2500.0), (200.0, 4000.0)]),
            ((100.0, 0.5), [(200.0, 1.0), (4000.0, 20.0), (200.0, 1.0), (200.0, 1.0)]),
            ((5000.0, 50.0), [(200.0, 2.0), (4000.0, 40.0), (2500.0, 25.0), (200.0, 2.0)]),
            ((100.0, 50.0), [(200.0, 100.0), (400.0, 200.0), (50.0, 25.0), (200.0, 100.0)]),
        ];
        for ((w, h), [by_width, by_height, scale, override_scale]) in follow {
            for (args, want) in [
                (json!({"width":200}), by_width),
                (json!({"height":200}), by_height),
                (json!({"scale":50}), scale),
                (json!({"scale":200,"width":200}), override_scale),
                (json!({"width":200,"lockAspect":false}), (200.0, h)),
                (json!({"height":200,"lockAspect":false}), (w, 200.0)),
                (json!({"scale":100}), (w, h)),
                (json!({}), (w, h)),
                (json!({"width":200,"height":h,"lockAspect":false}), (200.0, h)),
                (json!({"width":200,"height":300}), (200.0, 300.0)),
            ] {
                with_obj(&mut ed, |obj| obj.set_size(w, h)).unwrap();
                ed.do_("picture.size", args.clone());
                let got = obj_size(&ed.object());
                assert!((got.0 - want.0).abs() < 1e-3 && (got.1 - want.1).abs() < 1e-3, "{w}×{h} {args}: {got:?} vs {want:?}");
            }
        }
    }

    fn odt_xml(ed: &Editor, path: &str) -> String {
        let bytes = formats::odt::export(&ed.doc).unwrap();
        let mut archive = archive::Archive::open(&bytes, archive::Limits::new(10_000, 64 << 20)).unwrap();
        String::from_utf8(archive.read(path, 16 << 20).unwrap().unwrap()).unwrap()
    }

    #[test]
    fn header_and_body_drops_keep_their_distinct_odt_anchors() {
        let mut ed = Editor::with_text("Heading");
        ed.action("insert.editHeader");
        let header = ed.sel.drag.end.story;
        assert!(matches!(header, StoryRef(Some(_))));
        ed.picture(100.0);
        let pos = selected(&ed).unwrap().0;
        assert_eq!(pos.story, header);
        ed.do_("arrange.bounds", json!({"width":156,"height":92}));
        let moved = ed.do_("arrange.bounds", json!({"page":0,"x":203,"y":60}));
        assert_eq!(moved["object"]["float"]["wrap"], "square");
        let hit = ed.layout().object(&pos, 0).unwrap();
        position(&hit, 0, 203.0, 60.0);
        assert_eq!(ed.layout().object_at_in(0, 208.0, 65.0, 4.0, header).unwrap().pos(), pos);
        ed.do_("arrange.nudge", json!({"dx":6,"dy":4}));
        position(&ed.layout().object(&pos, 0).unwrap(), 0, 209.0, 64.0);
        ed.action("edit.undo");
        position(&ed.layout().object(&pos, 0).unwrap(), 0, 203.0, 60.0);
        for (x, y, fixed) in [(0, 0, false), (10, 20, true)] {
            if fixed {
                ed.do_("arrange.moveWithText", json!({"value":false}));
            }
            ed.do_("arrange.bounds", json!({"page":0,"x":x,"y":y}));
            let o = ed.object();
            let frame = o.frame().unwrap().2;
            assert_eq!((frame.h_rel, frame.v_rel, frame.x, frame.y), (Anchor::Page, Anchor::Page, x as f32, y as f32));
            let xml = odt_xml(&ed, "styles.xml");
            assert!(xml.contains(r#"text:anchor-type="page""#));
            assert!(!xml.contains(r#"text:anchor-type="paragraph""#));
            assert!(xml.contains(&format!(r#"svg:x="{x}pt""#)) && xml.contains(&format!(r#"svg:y="{y}pt""#)));
        }
        let mut ed = Editor::with_text("Room A\nRoom B");
        ed.picture(95.0);
        ed.wrap("square");
        let anchors = |ed: &Editor| {
            let o = ed.object();
            let f = o.frame().unwrap().2;
            (f.h_rel, f.v_rel)
        };
        assert_eq!(anchors(&ed), (Anchor::Column, Anchor::Column));
        ed.do_("arrange.moveWithText", json!({"value":false}));
        assert_eq!(anchors(&ed), (Anchor::Column, Anchor::Page));
        ed.do_("arrange.bounds", json!({"page":0,"x":50,"y":80}));
        assert_eq!(anchors(&ed), (Anchor::Column, Anchor::Paragraph));
        position(&ed.page_object(0), 0, 50.0, 80.0);
        let xml = odt_xml(&ed, "content.xml");
        assert!(xml.contains(r#"text:anchor-type="paragraph""#));
        assert!(!xml.contains("anchor-page-number"));
    }

    #[test]
    fn reanchoring_vertically_keeps_horizontal_reference_alignment_and_position() {
        for (reference, align) in [(Anchor::Margin, Some(FloatAlign::End)), (Anchor::Page, None), (Anchor::Margin, None), (Anchor::Column, None)] {
            let mut ed = image(20, 10);
            ed.wrap("square");
            super::super::select::with_float(&mut ed, |f| {
                f.h_rel = reference;
                f.h_align = align;
                f.x = 31.0;
            })
            .unwrap();
            let x = ed.page_object(0).rect.x;
            for (value, v_rel) in [(false, Anchor::Page), (true, Anchor::Paragraph)] {
                ed.do_("arrange.moveWithText", json!({"value":value}));
                let o = ed.object();
                let f = o.frame().unwrap().2;
                assert_eq!((f.h_rel, f.h_align, f.v_rel), (reference, align, v_rel));
                if align.is_none() {
                    assert_eq!(f.x, 31.0);
                }
                assert_near(ed.page_object(0).rect.x, x);
            }
        }
    }
}

mod formatting {
    use super::*;
    use document::para::Anchor;
    use document::{connector::LineCap, fill::Fill, line_dash::LineDash};

    fn box_object(ed: &Editor) -> InlineObject {
        let (pos, _) = text_box_target(ed).unwrap();
        ed.doc.para_at(&pos).unwrap().object_at(pos.off).unwrap().clone()
    }

    fn line(obj: &InlineObject) -> (Option<Rgb>, f32, LineDash, LineCap) {
        let InlineObject::Shape { stroke, stroke_width, extra, .. } = obj else {
            panic!("expected shape");
        };
        (*stroke, *stroke_width, extra.dash.clone(), extra.cap)
    }

    fn cast(ed: &mut Editor, options: &[(&str, Value)]) {
        for (command, args) in options {
            ed.do_(command, args.clone());
        }
    }

    fn rejects(ed: &mut Editor, options: &[(&str, Value)]) {
        let original = ed.doc.clone();
        let depth = ed.undo_depth();
        for (command, args) in options {
            assert!(matches!(ed.run(command, args), Err(CmdError::Disabled(_))), "{command}");
        }
        assert_eq!(ed.doc, original);
        assert_eq!(ed.undo_depth(), depth);
    }

    #[test]
    fn active_text_box_accepts_frame_changes_and_rejects_invalid_line_options() {
        let mut ed = Editor::with_text("");
        ed.text_box("A framed label");
        ed.do_("shape.outline", json!({"color":null}));
        assert_eq!(line(&box_object(&ed)).0, None);
        ed.do_("shape.outline", json!({"color":"276989","width":1.5,"dash":"dash","cap":"rnd"}));
        let color = Rgb::parse("276989");
        assert_eq!(line(&box_object(&ed)), (color, 1.5, LineDash::Dash, LineCap::Round));
        ed.do_("shape.outline", json!({"width":3}));
        let old = line(&box_object(&ed));
        assert_eq!(old, (color, 3.0, LineDash::Dash, LineCap::Round));
        for bad in [
            json!({"color":123}),
            json!({"color":"invalid"}),
            json!({"cap":"round"}),
            json!({"dash":"dotted"}),
            json!({"cap":42}),
            json!({"dash":false}),
            json!({"dash":null}),
            json!({"cap":null}),
        ] {
            assert!(matches!(ed.run("shape.outline", &bad), Err(CmdError::Params(_))), "{bad}");
            assert_eq!(line(&box_object(&ed)), old);
        }
        for (settings, expected) in [
            (json!({"width":100,"height":80,"lockAspect":false}), (100.0, 80.0)),
            (json!({"width":250,"lockAspect":false}), (250.0, 80.0)),
            (json!({"height":150,"lockAspect":false}), (250.0, 150.0)),
        ] {
            ed.do_("picture.size", settings);
            assert_eq!(obj_size(&box_object(&ed)), expected);
        }
        ed.do_("shape.effects", json!({"shadow":"offsetBottomRight"}));
        assert!(matches!(box_object(&ed),InlineObject::Shape{effects,..} if effects.shadow.is_some()));
        let caret = ed.sel.clone();
        ed.do_("arrange.bounds", json!({"width":300,"height":180}));
        ed.sel = caret.clone();
        assert!(selected(&ed).is_none());
        assert_eq!(obj_size(&box_object(&ed)), (300.0, 180.0));
        assert!(ed.run("arrange.moveWithText", &json!({"value":true})).is_err());
        ed.wrap("square");
        ed.sel = caret;
        ed.do_("arrange.moveWithText", json!({"value":false}));
        assert_eq!(box_object(&ed).frame().unwrap().2.v_rel, Anchor::Page);
        ed.picture(38.0);
        rejects(
            &mut ed,
            &[("shape.fill", json!({"color":"FF0000"})), ("shape.effects", json!({"shadow":"none"})), ("shape.outline", json!({"color":"FF0000"}))],
        );
        assert_eq!(fit_size(f32::NAN, 0.0, false), (1.0, 1.0));
        assert_eq!(fit_size(-50.0, 0.0, false), (1.0, 1.0));
    }

    #[test]
    fn text_box_alignment_uses_its_own_size_and_anchor_section_in_typing_mode() {
        let mut ed = Editor::with_text("");
        ed.do_("layout.break", json!({"kind":"nextPage"}));
        ed.do_("layout.margins", json!({"left":144,"right":144}));
        let width = crate::cmd::page::sect(&ed).text_width();
        assert!(width < ed.doc.sections()[0].1.text_width());
        ed.text_box("Tight margins");
        let caret = ed.sel.clone();
        let (position, _) = text_box_target(&ed).unwrap();
        ed.do_("picture.size", json!({"width":125,"height":74,"lockAspect":false}));
        let xy = |ed: &Editor| {
            let obj = ed.doc.para_at(&position).unwrap().object_at(position.off).unwrap();
            let f = obj.frame().unwrap().2;
            (f.x, f.y)
        };
        for (cmd, key, start, end) in [
            ("arrange.align", "value", "left", "center"),
            ("arrange.align", "value", "left", "right"),
            ("arrange.position", "preset", "topLeft", "middleCenter"),
            ("arrange.position", "preset", "topLeft", "bottomRight"),
            ("arrange.position", "preset", "topLeft", "topRight"),
        ] {
            let mut results = Vec::new();
            for select_outer in [true, false] {
                if select_outer {
                    ed.select(0)
                } else {
                    ed.sel = caret.clone();
                    assert!(selected(&ed).is_none());
                }
                ed.do_(cmd, json!({(key):start}));
                ed.do_(cmd, json!({(key):end}));
                results.push(xy(&ed));
            }
            assert_eq!(results[0], results[1], "{cmd} {end}");
            if end == "right" || end == "topRight" {
                assert_near(results[1].0, width - 125.0);
            }
        }
    }

    #[test]
    fn canvas_member_formatting_changes_one_child_and_regular_group_members_are_protected() {
        let mut ed = Editor::with_text("");
        ed.do_("insert.canvas", json!({"width":390,"height":285,"fill":"FFEDBD","outline":"234568"}));
        ed.do_("insert.shape", json!({"kind":"rectangle","width":93,"height":42}));
        ed.select(0);
        let id = ed.text_box("Sketch label");
        assert_eq!(ed.sel.drag.end.story, StoryRef::part(id));
        assert!(selected(&ed).is_none());
        assert!(crate::cmd::canvas::selected_member(&ed).is_none());
        let InlineObject::Group { children, .. } = all_objects(&ed)[0].1.clone() else {
            panic!("expected canvas");
        };
        let unedited = children[0].clone();
        ed.do_("shape.fill", json!({"color":"BE512F"}));
        ed.do_("shape.outline", json!({"color":null}));
        let canvas = all_objects(&ed)[0].1.clone();
        assert!(matches!(canvas,InlineObject::Group{ref children,..} if line(&children[1].obj).0.is_none()));
        assert_eq!(canvas.canvas_style().unwrap().stroke, Rgb::parse("234568"));
        let format = [
            ("shape.outline", json!({"color":"115D35","width":2,"dash":"dash","cap":"rnd"})),
            ("shape.effects", json!({"shadow":"offsetBottomRight"})),
            ("picture.size", json!({"width":186,"height":96,"lockAspect":false})),
            ("arrange.rotation", json!({"degrees":18})),
        ];
        cast(&mut ed, &format);
        let InlineObject::Group { w, h, float, children, canvas: Some(style), .. } = all_objects(&ed)[0].1.clone() else {
            panic!("expected canvas");
        };
        assert_eq!((w, h, float.rot), (390.0, 285.0, 0.0));
        assert_eq!((style.fill, style.stroke, style.stroke_width), (Rgb::parse("FFEDBD").map(Fill::solid), Rgb::parse("234568"), 0.75));
        assert_eq!(children[0], unedited);
        let obj = &children[1].obj;
        assert_eq!(line(obj), (Rgb::parse("115D35"), 2.0, LineDash::Dash, LineCap::Round));
        assert_eq!(obj_size(obj), (186.0, 96.0));
        assert_eq!(obj.frame().unwrap().2.rot, 18.0);
        assert!(
            matches!(obj,InlineObject::Shape{story:Some(story),fill,effects,..} if *story==id && *fill==Rgb::parse("BE512F").map(Fill::solid) && effects.shadow.is_some())
        );
        rejects(
            &mut ed,
            &[
                ("arrange.wrap", json!({"wrap":"square"})),
                ("arrange.align", json!({"value":"center"})),
                ("arrange.position", json!({"preset":"middleCenter"})),
                ("arrange.moveWithText", json!({"value":true})),
                ("arrange.copyTo", json!({"x":41,"y":47})),
            ],
        );
        let mut ed = Editor::with_text("");
        ed.rect();
        ed.wrap("square");
        ed.action("caret.docEnd");
        let box_id = ed.text_box("Ordinary group");
        ed.wrap("square");
        ed.select(0);
        ed.do_("select.addObject", json!({"index":1}));
        ed.action("arrange.group");
        ed.caret(ed.doc.end_of(StoryRef::part(box_id)));
        rejects(&mut ed, &format);
        rejects(&mut ed, &[("shape.fill", json!({"color":"BE512F"}))]);
    }

    #[test]
    fn multiple_text_boxes_keep_individual_sizes_and_share_text_and_line_formatting() {
        let mut ed = Editor::with_text("");
        let ids = [("Section label", 67), ("Footnote label", 92)].map(|(text, height)| {
            ed.caret(ed.doc.end_of(StoryRef::Body));
            let out = ed.do_("insert.textBox", json!({"text":text,"width":130,"height":height}));
            ed.wrap("square");
            out["story"].as_u64().unwrap() as u32
        });
        ed.select(0);
        ed.do_("select.addObject", json!({"index":1}));
        cast(
            &mut ed,
            &[
                ("shape.outline", json!({"color":"185679","width":2.5,"dash":"lgDash","cap":"sq"})),
                ("picture.size", json!({"width":168,"lockAspect":false})),
                ("arrange.rotation", json!({"degrees":30})),
                ("shape.alignText", json!({"anchor":"ctr"})),
                ("shape.textDirection", json!({"dir":"vert"})),
            ],
        );
        assert_eq!(picked_objects(&ed).len(), 2);
        for ((_, obj), height) in all_objects(&ed).iter().zip([67.0, 92.0]) {
            assert_eq!(obj_size(obj), (168.0, height));
            assert_eq!(line(obj), (Rgb::parse("185679"), 2.5, LineDash::LongDash, LineCap::Square));
            assert_eq!(obj.frame().unwrap().2.rot, 30.0);
        }
        for id in ids {
            let body = ed.doc.parts[&id].body;
            assert_eq!((body.anchor, body.vert), (VAlign::Center, TextVert::Vert));
        }
        ed.do_("shape.outline", json!({"color":null}));
        assert!(all_objects(&ed).iter().all(|(_, obj)| line(obj).0.is_none()));
    }

    #[test]
    fn outlines_round_trip_with_no_line_dash_preset_and_end_caps() {
        let mut ed = Editor::with_text("");
        ed.text_box("Label");
        ed.do_("shape.outline", json!({"color":null}));
        for (shape, color, width, dash, cap) in [("rectangle", "184E6F", 2.25, "dashDot", "rnd"), ("ellipse", "BB1035", 1.5, "sysDot", "sq")] {
            ed.caret(ed.doc.end_of(StoryRef::Body));
            ed.do_("insert.shape", json!({"kind":shape}));
            ed.do_("shape.outline", json!({"color":color,"width":width,"dash":dash,"cap":cap}));
        }
        let bytes = crate::io::save_bytes("line.docx", &ed.doc).unwrap();
        let mut reopened = Editor::with_text("");
        reopened.do_("file.open", json!({"path":"line.docx","data":crate::cmd::insert::base64_encode(&bytes)}));
        let objects = all_objects(&reopened);
        assert_eq!(objects.len(), 3);
        assert!(matches!(objects[0].1, InlineObject::Shape { stroke: None, story: Some(_), .. }));
        for ((_, obj), (color, width, dash, cap)) in
            objects[1..].iter().zip([("184E6F", 2.25, LineDash::DashDot, LineCap::Round), ("BB1035", 1.5, LineDash::SystemDot, LineCap::Square)])
        {
            let got = line(obj);
            assert_eq!((got.0, got.2, got.3), (Rgb::parse(color), dash, cap));
            assert!((got.1 - width).abs() < 0.05);
        }
    }

    #[test]
    fn shape_outline_updates_and_round_trips_arrows_on_open_shapes() {
        use document::connector::{ArrowKind, ArrowSize, ArrowStyle};

        let mut ed = Editor::with_text("");
        ed.do_("insert.shape", json!({"kind":"line","width":120,"height":0}));
        ed.do_("shape.outline", json!({"arrow":"both"}));
        let arrows = |obj: &InlineObject| match obj {
            InlineObject::Shape { extra, .. } => (extra.arrow_start, extra.start_style, extra.arrow_end, extra.end_style),
            _ => panic!("expected shape"),
        };
        assert_eq!(arrows(&all_objects(&ed)[0].1), (true, ArrowStyle::default(), true, ArrowStyle::default()));

        ed.do_(
            "shape.outline",
            json!({
                "color": "204A87",
                "width": 2.25,
                "dash": "lgDashDot",
                "cap": "rnd",
                "startArrow": {"kind": "oval", "width": "lg", "length": "sm"},
                "endArrow": "stealth"
            }),
        );
        let expected_start = ArrowStyle::new(ArrowKind::Oval, ArrowSize::Large, ArrowSize::Small);
        let expected_end = ArrowStyle::new(ArrowKind::Stealth, ArrowSize::Medium, ArrowSize::Medium);
        assert_eq!(arrows(&all_objects(&ed)[0].1), (true, expected_start, true, expected_end));

        for bad in [
            json!({"arrow": "middle"}),
            json!({"arrow": 1}),
            json!({"startArrow": "chevron"}),
            json!({"endArrow": 42}),
            json!({"startArrow": {"kind": "triangle", "width": "huge"}}),
            json!({"endArrow": {"kind": "oval", "length": 3}}),
        ] {
            assert!(matches!(ed.run("shape.outline", &bad), Err(CmdError::Params(_))), "{bad}");
        }
        assert_eq!(arrows(&all_objects(&ed)[0].1), (true, expected_start, true, expected_end));

        // Save and reopen DOCX to confirm weight, dash, cap, and arrow styles round-trip.
        let bytes = crate::io::save_bytes("arrows.docx", &ed.doc).unwrap();
        let mut reopened = Editor::with_text("");
        reopened.do_("file.open", json!({"path":"arrows.docx","data":crate::cmd::insert::base64_encode(&bytes)}));
        let reopened_line = &all_objects(&reopened)[0].1;
        let got_line = line(reopened_line);
        assert_eq!((got_line.0, got_line.2, got_line.3), (Rgb::parse("204A87"), LineDash::LongDashDot, LineCap::Round));
        assert!((got_line.1 - 2.25).abs() < 0.05);
        assert_eq!(arrows(reopened_line), (true, expected_start, true, expected_end));

        // Clearing one end resets its style, and closed shapes ignore arrow settings in mixed selections.
        ed.caret(ed.doc.end_of(StoryRef::Body));
        ed.do_("insert.shape", json!({"kind":"rectangle","width":80,"height":40}));
        ed.select(0);
        ed.do_("select.addObject", json!({"index":1}));
        ed.do_("shape.outline", json!({"startArrow":"none","endArrow":"diamond","dash":"dash"}));
        let objs = all_objects(&ed);
        assert_eq!(
            arrows(&objs[0].1),
            (false, ArrowStyle::default(), true, ArrowStyle::new(ArrowKind::Diamond, ArrowSize::Medium, ArrowSize::Medium))
        );
        assert_eq!(arrows(&objs[1].1), (false, ArrowStyle::default(), false, ArrowStyle::default()));
        assert_eq!(line(&objs[1].1).2, LineDash::Dash);
    }

    #[test]
    fn shape_outline_sets_compound_line_styles_and_round_trips_docx() {
        use document::connector::LineCompound;

        let mut ed = Editor::with_text("");
        ed.do_("insert.shape", json!({"kind":"line","width":120,"height":0}));
        for (token, expected) in [
            ("sng", LineCompound::Single),
            ("dbl", LineCompound::Double),
            ("thickThin", LineCompound::ThickThin),
            ("thinThick", LineCompound::ThinThick),
            ("tri", LineCompound::Triple),
        ] {
            ed.do_("shape.outline", json!({"compound": token}));
            let InlineObject::Shape { extra, .. } = &all_objects(&ed)[0].1 else {
                panic!("expected shape");
            };
            assert_eq!(extra.compound, expected);
        }
        for bad in [json!({"compound": "quad"}), json!({"compound": 2})] {
            assert!(matches!(ed.run("shape.outline", &bad), Err(CmdError::Params(_))), "{bad}");
        }
        let bytes = crate::io::save_bytes("compound.docx", &ed.doc).unwrap();
        let mut reopened = Editor::with_text("");
        reopened.do_("file.open", json!({"path":"compound.docx","data":crate::cmd::insert::base64_encode(&bytes)}));
        let InlineObject::Shape { extra, .. } = &all_objects(&reopened)[0].1 else {
            panic!("expected shape");
        };
        assert_eq!(extra.compound, LineCompound::Triple);
    }

    #[test]
    fn mixed_selections_route_shape_and_picture_commands_to_compatible_members() {
        let mut ed = Editor::with_text("");
        ed.picture(60.0);
        ed.action("caret.docEnd");
        ed.rect();
        ed.select(0);
        ed.do_("select.addObject", json!({"index":1}));
        let initial = all_objects(&ed);
        cast(
            &mut ed,
            &[
                ("shape.fill", json!({"color":"176A38"})),
                ("shape.outline", json!({"color":"ED6734","dash":"dash"})),
                ("shape.effects", json!({"shadow":"offsetBottomRight"})),
            ],
        );
        let objects = all_objects(&ed);
        assert_eq!(objects[0], initial[0]);
        assert!(matches!(&objects[1].1,InlineObject::Shape{fill,stroke,extra,effects,..}
            if *fill==Rgb::parse("176A38").map(Fill::solid) && *stroke==Rgb::parse("ED6734") && extra.dash==LineDash::Dash && effects.shadow.is_some()));
        rejects(&mut ed, &[("shape.alignText", json!({"anchor":"b"})), ("shape.textDirection", json!({"dir":"vert270"}))]);
        ed.action("caret.docEnd");
        let id = ed.text_box("Sideways label");
        ed.select(1);
        ed.do_("select.addObject", json!({"index":2}));
        ed.do_("shape.alignText", json!({"anchor":"b"}));
        ed.do_("shape.textDirection", json!({"dir":"vert270"}));
        let body = ed.doc.parts[&id].body;
        assert_eq!((body.anchor, body.vert), (VAlign::Bottom, TextVert::Vert270));
        let mut ed = Editor::with_text("");
        ed.rect();
        ed.action("caret.docEnd");
        ed.picture(58.0);
        ed.picture(83.0);
        ed.select(0);
        ed.do_("select.addObject", json!({"index":1}));
        rejects(&mut ed, &[("picture.crop", json!({"left":0.1})), ("picture.altText", json!({"text":"Seal"})), ("picture.change", photo(73.0))]);
        ed.do_("picture.border", json!({"color":"AE380C","width":3}));
        assert!(matches!(&all_objects(&ed)[1].1,InlineObject::Image{media,..} if ed.picture_looks[media].border.is_some()));
        ed.do_("select.addObject", json!({"index":2}));
        ed.do_("picture.style", json!({"style":"rounded"}));
        for (_, obj) in &all_objects(&ed)[1..] {
            assert!(matches!(obj,InlineObject::Image{media,..} if ed.picture_looks[media].style.as_deref()==Some("rounded")));
        }
        ed.select(1);
        ed.do_("picture.crop", json!({"left":0.1}));
    }

    #[test]
    fn charts_do_not_rotate_and_generic_size_continues_to_resize_mixed_objects() {
        let mut ed = Editor::with_text("");
        ed.picture(61.0);
        ed.do_("picture.size", json!({"width":61,"height":41,"lockAspect":false}));
        ed.do_("arrange.rotation", json!({"degrees":11}));
        ed.action("caret.docEnd");
        ed.do_("insert.chart", json!({"type":"column"}));
        ed.action("caret.docEnd");
        ed.do_("insert.shape", json!({"kind":"rectangle","width":153,"height":84}));
        ed.select(1);
        ed.do_("select.addObject", json!({"index":2}));
        ed.do_("arrange.rotation", json!({"degrees":42}));
        ed.do_("arrange.rotate", json!({"direction":"right"}));
        let objects = all_objects(&ed);
        let angle = |obj: &InlineObject| obj.frame().unwrap().2.rot;
        assert_eq!(angle(&objects[1].1), 0.0);
        assert_eq!(angle(&objects[2].1), 132.0);
        ed.do_("select.addObject", json!({"index":0}));
        ed.do_("shape.size", json!({"width":214,"lockAspect":false}));
        ed.do_("shape.rotation", json!({"degrees":48}));
        assert_eq!(picked_objects(&ed).len(), 3);
        let after = all_objects(&ed);
        assert_eq!(after[..2], objects[..2]);
        assert_eq!((obj_size(&after[2].1), angle(&after[2].1)), ((214.0, 84.0), 48.0));
        ed.do_("picture.size", json!({"width":185,"lockAspect":false}));
        assert!(all_objects(&ed).iter().all(|(_, obj)| obj_size(obj).0 == 185.0));
    }

    #[test]
    fn accessibility_metadata_supports_removal_caps_and_independent_undo() {
        let mut ed = Editor::with_text("");
        ed.rect();
        ed.do_("object.altText", json!({"text":"Surveyed boundary","title":"Map"}));
        let obj = ed.object();
        assert_eq!((obj.alt_text(), obj.frame().unwrap().2.alt.title.as_str(), obj.is_decorative()), ("Surveyed boundary", "Map", false));
        ed.do_("object.altText", json!({"decorative":true}));
        assert!(ed.object().is_decorative());
        ed.action("edit.undo");
        assert_eq!(ed.object(), obj);
        ed.action("edit.undo");
        assert_eq!(ed.object().alt_text(), "");
        ed.do_("object.altText", json!({"text":"x".repeat(50_000)}));
        assert_eq!(ed.object().alt_text().len(), document::para::MAX_ALT_TEXT);
        assert!(ed.run("object.altText", &json!({})).is_err());
        assert!(ed.run("picture.altText", &json!({"text":"A label"})).is_err());
        let mut table = Editor::with_text("");
        table.do_("insert.table", json!({"rows":2,"cols":2}));
        for text in ["Monthly costs", ""] {
            table.do_("table.altText", json!({"title":"Budget","text":text}));
            let props = &table
                .doc
                .body
                .iter()
                .find_map(|block| match &**block {
                    document::Block::Grid(table) => Some(table),
                    _ => None,
                })
                .unwrap()
                .props;
            assert_eq!(props.caption.as_deref(), Some("Budget"));
            assert_eq!(props.description.as_deref(), (!text.is_empty()).then_some(text));
        }
    }
}

mod linked_clipboard {
    use super::*;

    const HEAD: &str = "An extended sequence of words passes through the far frame.";
    fn fixture(tail: usize) -> (Editor, u32, u32) {
        let mut ed = Editor::with_text("Extend the main story.\nThe middle paragraph remains available.\nEnd.");
        let head = ed.text_box(HEAD);
        ed.caret(Pos::body(tail, 0));
        let tail = ed.text_box("");
        ed.link(0, 1);
        (ed, head, tail)
    }

    fn displayed(ed: &mut Editor, id: u32) -> usize {
        ed.layout()
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter(|item| matches!(item,layout::Placed::Object{text_box:Some(story),..} if *story==id))
            .count()
    }

    #[test]
    fn link_appearance_cycle_checks_and_break_undo_work_in_an_active_frame() {
        let (mut ed, head, tail) = fixture(1);
        ed.caret(ed.doc.end_of(StoryRef::part(head)));
        ed.do_("shape.textDirection", json!({"dir":"vert270"}));
        ed.do_("shape.alignText", json!({"anchor":"ctr"}));
        let body = ed.doc.parts[&head].body;
        assert_eq!((body.vert, body.anchor), (TextVert::Vert270, VAlign::Center));
        assert!(ed.run("shape.textDirection", &json!({"dir":"sideways"})).is_err());
        assert_eq!(ed.doc.parts[&head].body, body);
        ed.select(0);
        assert!(can_link(&ed).is_some());
        assert_eq!(displayed(&mut ed, head), 2);
        ed.select(1);
        assert!(ed.run("shape.link", &json!({"target":0})).is_err());
        ed.select(0);
        ed.action("shape.breakLink");
        assert!(ed.doc.text_box_chains().is_empty());
        ed.action("edit.undo");
        assert_eq!(ed.doc.text_box_chains(), vec![vec![head, tail]]);
        for _ in 0..3 {
            ed.action("edit.undo");
        }
        assert!(ed.doc.text_box_chains().is_empty());
    }

    #[test]
    fn copying_a_linked_head_keeps_it_standalone_and_moving_the_anchor_preserves_the_link() {
        for mode in ["ordinary", "accept", "reject", "column"] {
            let (mut ed, head, tail) = fixture(if mode == "column" { 2 } else { 1 });
            assert_eq!(displayed(&mut ed, head), 2);
            if mode == "ordinary" {
                ed.range(Pos::body(0, 0), Pos::body(1, 0));
                ed.action("edit.copy");
                ed.action("caret.docEnd");
                ed.action("edit.paste");
                assert_eq!(ed.doc.text_box_chains(), vec![vec![head, tail]]);
                assert_eq!(ed.doc.parts.values().filter(|part| part.body.next == Some(tail)).count(), 1);
                ed.action("edit.undo");
            }
            if matches!(mode, "accept" | "reject") {
                ed.do_("review.trackChanges", json!({"value":true}));
            }
            if mode == "column" {
                ed.do_("select.column", json!({"anchor":Pos::body(0,0),"focus":Pos::body(1,15)}));
            } else {
                ed.range(Pos::body(0, 0), Pos::body(1, 0));
            }
            let clip = ed.action("edit.cut");
            if mode == "column" {
                assert!(!ed.doc.shown_text_boxes().contains(&head));
            }
            if mode == "ordinary" {
                assert!(ed.doc.text_box_chains().is_empty());
            }
            ed.action("caret.docEnd");
            if mode == "column" {
                ed.do_("edit.paste", clip);
            } else {
                ed.action("edit.paste");
            }
            if matches!(mode, "accept" | "reject") {
                ed.do_("review.trackChanges", json!({"value":false}));
                ed.action(if mode == "accept" { "review.acceptAll" } else { "review.rejectAll" });
            }
            let chains = ed.doc.text_box_chains();
            assert_eq!(chains.len(), 1, "{mode}");
            assert_eq!(chains[0].len(), 2, "{mode}");
            assert_eq!(chains[0][1], tail, "{mode}");
            assert_eq!(ed.doc.plain_text(StoryRef::part(chains[0][0])), HEAD, "{mode}");
            if mode == "reject" {
                assert_eq!(ed.doc.parts.values().filter(|part| part.body.next == Some(tail)).count(), 1);
            }
            if mode == "ordinary" {
                assert_eq!(displayed(&mut ed, chains[0][0]), 2);
                ed.action("edit.undo");
                assert!(ed.doc.text_box_chains().is_empty());
                ed.action("edit.undo");
                assert_eq!(ed.doc.text_box_chains(), vec![vec![head, tail]]);
            }
        }
    }
}

mod relative {
    use super::*;
    use document::Path;
    use document::para::{Float, MAX_SHARE_LEN, RelSize, SizeFrom};
    use document::section::SectionStart;

    fn share(ed: &mut Editor, adjust: impl Fn(&mut Float)) {
        super::super::select::with_float(ed, adjust).unwrap();
        ed.touch();
    }

    fn page_share(percent: u32) -> Option<RelSize> {
        Some(RelSize::new(SizeFrom::Page, percent))
    }

    fn pair(ed: &mut Editor, page: usize) {
        for (kind, x, y, w, h) in [("rectangle", 99, 272, 100, 50), ("ellipse", 299, 322, 60, 40)] {
            ed.do_("insert.shape", json!({"kind":kind,"width":w,"height":h}));
            ed.do_("arrange.bounds", json!({"page":page,"x":x,"y":y}));
            ed.do_("select.collapse", json!({"end":true}));
        }
        ed.select(0);
        ed.do_("select.addObject", json!({"index":1}));
        ed.action("arrange.group");
    }

    #[test]
    fn edits_clear_only_requested_shares_and_scale_from_drawn_dimensions() {
        for (command, args, expected) in [
            ("arrange.bounds", json!({"width":100,"height":50}), (None, None)),
            ("shape.size", json!({"scale":50}), (None, None)),
            ("shape.size", json!({"width":100,"lockAspect":false}), (None, page_share(50_000))),
            ("shape.size", json!({"height":80,"lockAspect":false}), (page_share(50_000), None)),
            ("shape.size", json!({"lockAspect":false}), (page_share(50_000), page_share(50_000))),
        ] {
            let mut ed = Editor::with_text("Existing paragraph");
            ed.do_("insert.shape", json!({"kind":"rectangle","width":100,"height":50}));
            ed.do_("arrange.bounds", json!({"page":0,"x":108,"y":157}));
            share(&mut ed, |f| {
                f.rel_w = page_share(50_000);
                f.rel_h = page_share(50_000);
            });
            let original = ed.page_object(0).rect;
            assert_near(original.w, ed.doc.last_section.page_w / 2.0);
            assert_near(original.h, ed.doc.last_section.page_h / 2.0);
            ed.do_(command, args.clone());
            let obj = ed.object();
            let (w, h, f) = obj.frame().unwrap();
            assert_eq!((f.rel_w, f.rel_h), expected);
            if expected.0.is_some() {
                assert_eq!(w, 100.0);
            }
            if expected.1.is_some() {
                assert_eq!(h, 50.0);
            }
            let actual = ed.page_object(0).rect;
            let scale = args.get("scale").is_some();
            assert_near(
                actual.w,
                if scale {
                    original.w / 2.0
                } else if expected.0.is_some() {
                    original.w
                } else {
                    100.0
                },
            );
            assert_near(
                actual.h,
                if scale {
                    original.h / 2.0
                } else if expected.1.is_some() {
                    original.h
                } else if command == "arrange.bounds" {
                    50.0
                } else {
                    80.0
                },
            );
        }
    }

    #[test]
    fn grouping_drops_member_shares_and_ungrouping_preserves_drawn_extent() {
        let mut ed = Editor::with_text("Text before\nText after");
        ed.do_("insert.shape", json!({"kind":"rectangle","width":100,"height":50}));
        ed.do_("arrange.bounds", json!({"page":0,"x":100,"y":150}));
        share(&mut ed, |f| f.rel_w = page_share(25_000));
        assert_near(ed.page_object(0).rect.w, ed.doc.last_section.page_w / 4.0);
        ed.do_("arrange.bounds", json!({"width":100,"height":50}));
        assert_near(ed.page_object(0).rect.w, 100.0);
        share(&mut ed, |f| f.rel_w = page_share(25_000));
        ed.do_("select.collapse", json!({"end":true}));
        ed.do_("insert.shape", json!({"kind":"ellipse","width":60,"height":40}));
        ed.do_("arrange.bounds", json!({"page":0,"x":300,"y":200}));
        ed.do_("select.addObject", json!({"index":0}));
        ed.action("arrange.group");
        let group = ed.object();
        assert_eq!((group.frame().unwrap().2.rel_w, group.frame().unwrap().2.rel_h), (None, None));
        let drawn = ed.page_object(0).rect;
        assert_eq!((drawn.x, drawn.y, drawn.w, drawn.h), (100.0, 150.0, 260.0, 90.0));
        share(&mut ed, |f| f.rel_w = page_share(50_000));
        let drawn = ed.page_object(0).rect;
        assert_near(drawn.w, ed.doc.last_section.page_w / 2.0);
        ed.action("arrange.ungroup");
        let mut span = (f32::MAX, f32::MIN);
        for (pos, obj) in all_objects(&ed) {
            let f = obj.frame().unwrap().2;
            assert_eq!((f.rel_w, f.rel_h), (None, None));
            let r = ed.layout().object(&pos, 0).unwrap().rect;
            span = (span.0.min(r.x), span.1.max(r.right()));
        }
        assert_near(span.0, drawn.x);
        assert_near(span.1, drawn.right());
    }

    #[test]
    fn ungroup_uses_inline_own_size_and_floating_drawn_size_across_document_views() {
        for (view, pct) in
            [("inline", 50_000), ("tall", 1_000_000), ("tall", 4_000_000), ("web", 2_000_000), ("continuous", 3_000_000), ("turned", 2_000_000)]
        {
            let mut ed = Editor::with_text("Top section\nNext section");
            let mut hint = 0;
            if matches!(view, "continuous" | "turned") {
                let first = ed.doc.last_section.clone();
                ed.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(first));
                if view == "continuous" {
                    ed.doc.last_section.start = SectionStart::Continuous;
                    ed.doc.last_section.margin_left = 172.0;
                } else {
                    hint = 1;
                }
                ed.caret(Pos::body(1, 0));
            }
            pair(&mut ed, hint);
            let mut from = SizeFrom::Page;
            let based_on = match view {
                "inline" => 260.0,
                "tall" => ed.doc.last_section.page_h,
                "web" => {
                    ed.view.mode = layout::ViewMode::Web;
                    ed.view.web_width = 1000.0;
                    1000.0
                }
                "continuous" => {
                    from = SizeFrom::Margin;
                    ed.doc.last_section.text_width()
                }
                _ => {
                    ed.doc.last_section.text_direction = document::props::TextDirection::Down;
                    ed.view.read_mode = true;
                    ed.view.read_width = 500.0;
                    ed.doc.last_section.page_h
                }
            };
            share(&mut ed, |f| {
                if view == "tall" {
                    f.rel_h = page_share(pct);
                } else {
                    f.rel_w = Some(RelSize::new(from, pct));
                }
                if view == "inline" {
                    f.wrap = Wrap::Inline;
                }
            });
            let (group, _) = selected(&ed).unwrap();
            if matches!(view, "continuous" | "turned") {
                assert_eq!(group.path.0.first(), Some(&1));
            }
            let drawn = ed.layout().object(&group, hint).unwrap().rect;
            let actual = if view == "tall" { drawn.h } else { drawn.w };
            assert_near(actual, if view == "inline" { based_on } else { (based_on * pct as f32 / 100_000.0).min(MAX_SHARE_LEN) });
            ed.action("arrange.ungroup");
            let objects = all_objects(&ed);
            assert_eq!(objects.len(), 2);
            for ((pos, obj), (w, h)) in objects.into_iter().zip([(100.0, 50.0), (60.0, 40.0)]) {
                let r = ed.layout().object(&pos, hint).unwrap().rect;
                if view == "tall" {
                    assert_near(r.h, actual * h / 90.0);
                } else if view == "inline" {
                    assert_eq!(obj_size(&obj), (w, h));
                } else {
                    assert_near(r.w, actual * w / 260.0);
                }
            }
        }
    }

    #[test]
    fn relative_sizes_in_repeated_headers_follow_the_selected_page_hint() {
        let mut ed = Editor::with_text("First section\nSecond section");
        (ed.doc.last_section.page_w, ed.doc.last_section.page_h) = (512.0, 656.0);
        ed.action("insert.editHeader");
        ed.do_("insert.shape", json!({"kind":"rectangle","width":100,"height":50}));
        ed.do_("arrange.bounds", json!({"page":0,"x":70,"y":25}));
        share(&mut ed, |f| {
            f.wrap = Wrap::InFrontOfText;
            f.rel_w = page_share(25_000);
            f.rel_h = Some(RelSize::new(SizeFrom::Margin, 12_500));
        });
        let (pos, obj) = selected(&ed).unwrap();
        let first = ed.doc.last_section.clone();
        ed.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(first));
        ed.doc.last_section.headers = Default::default();
        (ed.doc.last_section.page_w, ed.doc.last_section.page_h) = (624.0, 808.0);
        ed.touch();
        let layout = ed.layout();
        let a = layout.object(&pos, 0).unwrap();
        let b = layout.object(&pos, 1).unwrap();
        assert_eq!((a.page, b.page), (0, 1));
        assert!(b.rect.w > a.rect.w && b.rect.h > a.rect.h);
        assert!(layout.object(&Pos::body(0, 0), 1).is_none());
        ed.set_page_hint(b.page);
        let frame = obj.frame().unwrap();
        assert_eq!(drawn_frame_size(&mut ed, &pos, frame), (b.rect.w, b.rect.h));
        assert_eq!(drawn_frame_size(&mut ed, &Pos::body(0, 0), frame), (frame.0, frame.1));
        ed.do_("shape.size", json!({"scale":50}));
        let (w, h) = obj_size(&ed.object());
        assert_near(w, b.rect.w / 2.0);
        assert_near(h, b.rect.h / 2.0);
    }

    fn columns(longer: bool) -> Editor {
        let phrase = "The hinged shutter was wide enough to catch afternoon light across the whole room.";
        let text = (0..40).map(|i| format!("Paragraph {i}: {}", phrase.repeat(if longer { 3 } else { 1 }))).collect::<Vec<_>>().join("\n");
        let mut ed = Editor::with_text(&text);
        ed.do_("layout.columns", json!({"count":2}));
        ed
    }

    #[test]
    fn a_two_column_drop_reflows_its_new_column_and_recovers_the_previous_one() {
        let mut ed = columns(false);
        ed.rect();
        ed.do_("arrange.bounds", json!({"width":80,"height":60}));
        let l = ed.layout();
        let mut cols: Vec<_> = layout::hit::page_lines(&l.pages[0], StoryRef::Body).iter().map(|line| (line.left, line.right)).collect();
        cols.sort_by(|a, b| a.0.total_cmp(&b.0));
        cols.dedup_by(|a, b| (a.0 - b.0).abs() < 1.0);
        assert_eq!(cols.len(), 2);
        for (current, y, last) in [(1, 300.0, None), (0, 200.0, Some(1)), (1, 400.0, Some(0))] {
            let old = ed.page_object(0).rect;
            let x = (cols[current].0 + cols[current].1) / 2.0 - 40.0;
            ed.do_("arrange.bounds", json!({"page":0,"x":x,"y":y}));
            let object = ed.page_object(0);
            position(&object, 0, x, y);
            let l = ed.layout();
            let lines = layout::hit::page_lines(&l.pages[0], StoryRef::Body);
            let adjacent: Vec<_> = lines.iter().filter(|line| line.top < object.rect.bottom() && line.bottom > object.rect.y).collect();
            assert!(!adjacent.is_empty());
            assert!(adjacent.iter().all(|line| line.right <= object.rect.x + 0.5 || line.left >= object.rect.right() - 0.5));
            if let Some(last) = last {
                let (left, right) = cols[last];
                for line in lines.iter().filter(|l| l.top < old.bottom() && l.bottom > old.y && l.left < right && l.right > left) {
                    assert_near(line.left, left);
                    assert_near(line.right, right);
                }
            }
        }
    }

    #[test]
    fn mirrored_paragraph_indents_do_not_count_as_an_extra_column() {
        let mut ed = columns(true);
        for i in (1..40).step_by(2) {
            let p = ed.doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap();
            p.props.mirror_indents = Some(true);
            p.props.indent_right = Some(36.0);
            p.touch();
        }
        ed.touch();
        let layout = ed.layout();
        let page = &layout.pages[1];
        let cols = ed.doc.sections()[page.section].1.column_boxes();
        let left = page.body.x + cols[0].0;
        let second = page.body.x + cols[1].0;
        let starts: Vec<_> = page
            .items
            .iter()
            .filter_map(|entry| match entry {
                layout::Placed::Lines { path, l0: 0, x, y, .. } if path.depth() == 0 && *x < second - 0.5 => Some((path.last(), *x, *y)),
                _ => None,
            })
            .collect();
        assert!(starts.iter().any(|item| item.1 > left + 1.0));
        let &(plain, _, top) = starts.iter().skip(1).find(|item| item.0 % 2 == 0).unwrap();
        assert_eq!(anchor_paragraph(&ed.doc, &layout, 1, (left + cols[0].1 / 2.0, top + 1.0), StoryRef::Body), Some(Path::top(plain)));
    }
}

mod ink_round_trip {
    use super::*;
    use archive::{Archive, Compression, Limits, Writer};

    const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const DRAW: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    const PICTURE: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const REL_PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const GROUP: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
    const SHAPE: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
    const WORD_14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
    const INK: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingInk";
    const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

    fn sample() -> Vec<u8> {
        let relations = |list: &[(&str, &str, &str)]| {
            let children =
                list.iter().map(|(id, kind, path)| format!(r#"<Relationship Target="{path}" Id="{id}" Type="{REL}/{kind}"/>"#)).collect::<String>();
            format!(r#"<Relationships xmlns="{REL_PACKAGE}">{children}</Relationships>"#)
        };
        let canvas = format!(
            r#"
            <w:document xmlns:w="{WORD}" xmlns:wp="{WP}" xmlns:a="{DRAW}" xmlns:r="{REL}" xmlns:pic="{PICTURE}"
              xmlns:mc="{MC}" xmlns:wpg="{GROUP}" xmlns:wps="{SHAPE}" xmlns:w14="{WORD_14}" xmlns:wpi="{INK}">
              <w:body><w:p><w:r><w:drawing>
                <wp:anchor behindDoc="0" simplePos="0" layoutInCell="1" allowOverlap="1">
                  <wp:simplePos x="0" y="0"/>
                  <wp:positionH relativeFrom="page"><wp:posOffset>914400</wp:posOffset></wp:positionH>
                  <wp:positionV relativeFrom="page"><wp:posOffset>914400</wp:posOffset></wp:positionV>
                  <wp:extent cx="1371600" cy="914400"/><wp:wrapNone/><wp:docPr id="19" name="Marked route"/>
                  <a:graphic><a:graphicData uri="{GROUP}"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr>
                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="1371600" cy="914400"/><a:chOff x="0" y="0"/><a:chExt cx="1371600" cy="914400"/></a:xfrm>
                  </wpg:grpSpPr>
                  <wps:wsp><wps:cNvPr id="21" name="Reference"/><wps:cNvSpPr/><wps:spPr>
                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom>
                  </wps:spPr><wps:bodyPr/></wps:wsp>
                  <mc:AlternateContent>
                    <mc:Choice Requires="wpi"><w14:contentPart r:id="sketch"><w14:nvContentPartPr><w14:cNvPr id="24" name="Route stroke"/><w14:cNvContentPartPr/></w14:nvContentPartPr>
                      <w14:xfrm><a:off x="457200" y="120000"/><a:ext cx="914400" cy="457200"/></w14:xfrm>
                    </w14:contentPart></mc:Choice>
                    <mc:Fallback><pic:pic><pic:nvPicPr><pic:cNvPr id="24" name="Route preview"/><pic:cNvPicPr/></pic:nvPicPr>
                      <pic:blipFill><a:blip r:embed="preview"/></pic:blipFill>
                      <pic:spPr><a:xfrm><a:off x="457200" y="120000"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
                    </pic:pic></mc:Fallback>
                  </mc:AlternateContent>
                  </wpg:wgp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p></w:body>
            </w:document>"#
        );
        let mut zip = Writer::new();
        for (name,data) in [
            ("_rels/.rels",relations(&[("main","officeDocument","word/document.xml")])),
            ("[Content_Types].xml",r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="png" ContentType="image/png"/><Override PartName="/word/ink/route.xml" ContentType="application/inkml+xml"/></Types>"#.into()),
            ("word/document.xml",canvas),
            ("word/_rels/document.xml.rels",relations(&[("sketch","customXml","ink/route.xml"),("preview","image","media/route.png")])),
            ("word/ink/route.xml",r#"<ink xmlns="http://www.w3.org/2003/InkML"><trace>1 3, 4 5, 8 13</trace></ink>"#.into()),
        ] {zip.add(name,data.as_bytes(),Compression::Deflated).unwrap();}
        zip.add("word/media/route.png", &independent_png(12, 8), Compression::Deflated).unwrap();
        zip.finish().unwrap()
    }

    #[test]
    fn word_ink_pins_its_group_and_round_trips_the_attachment_and_fallback() {
        let mut ed = Editor(Session::new(docx::read(&sample()).unwrap()));
        ed.select(0);
        let mut group = ed.object();
        assert!(holds_ink(&group));
        assert!(has_group(&ed).is_some());
        let before = docx::write(&ed.doc).unwrap();
        assert!(matches!(ed.run("arrange.ungroup", &json!({})), Err(CmdError::Disabled(_))));
        assert!(matches!(ungroup(&mut ed, &json!({})), Err(CmdError::Disabled(_))));
        let encoded = docx::write(&ed.doc).unwrap();
        assert_eq!(encoded, before);
        let mut zip = Archive::open(&encoded, Limits::new(100, 1 << 20)).unwrap();
        assert_eq!(zip.names().filter(|name| name.starts_with("word/ink/")).count(), 1);
        let mut text = |path| String::from_utf8(zip.read(path, 1 << 18).unwrap().unwrap()).unwrap();
        let document = text("word/document.xml");
        assert_eq!(document.matches("<w14:contentPart").count(), 1);
        assert!(document.contains("<mc:Fallback>"));
        assert_eq!(text("word/_rels/document.xml.rels").matches("/customXml\"").count(), 1);
        let mut copy = ed.reopened();
        copy.select(0);
        assert!(holds_ink(&copy.object()));
        let InlineObject::Group { children, .. } = &mut group else {
            panic!("expected group");
        };
        let pictures: Vec<_> = children
            .iter_mut()
            .filter_map(|child| match &mut child.obj {
                InlineObject::Graphic { graphic, .. } => Some(graphic),
                _ => None,
            })
            .collect();
        assert_eq!(pictures.len(), 1);
        for graphic in pictures {
            std::sync::Arc::make_mut(graphic).kind = GraphicKind::Chart;
        }
        assert!(!holds_ink(&group));
    }
}
