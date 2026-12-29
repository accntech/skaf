use super::*;
use crate::word::DocsPanel;

mod background;
mod chart;
mod drawings;
mod drop_cap;
mod page_setup;
mod properties;
mod watermark;
use gpui::{Entity, Pixels};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use skaf_docs::{
    Selection, Storage,
    doc::{
        Pos,
        control::ControlKind,
        math::{Arg, MNode, to_linear},
        para::{InlineObject, OBJ},
    },
};

fn open(cx: &mut TestAppContext) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1120.), px(800.)), |w, cx| {
        let prefs = Preferences {
            startup: crate::preferences::Startup::Home,
            ..Default::default()
        };
        let entity = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        entity.update(cx, |editor, cx| {
            editor.dispatch(Command::New(FileFormat::Docs), w, cx);
        });
        w.activate_window();
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    draw(&mut view);
    (editor.unwrap(), view)
}

fn draw(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.update(|w, cx| w.draw(cx).clear(cx));
}

#[track_caller]
fn reveal_in_inspector(view: &mut VisualTestContext, target: &'static str) {
    let panel = view.debug_bounds("word-inspector-scroll").unwrap();
    let bounds = view.debug_bounds(target).unwrap();
    if bounds.top() < panel.top() || bounds.bottom() > panel.bottom() {
        view.simulate_event(gpui::ScrollEvent {
            position: panel.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), panel.center().y - bounds.center().y)),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        draw(view);
    }
    let visible = view.debug_bounds(target).unwrap();
    assert!(
        panel.contains(&visible.center()),
        "{target} is outside the inspector"
    );
}

#[track_caller]
fn click(view: &mut VisualTestContext, target: &'static str) {
    let bounds = view
        .debug_bounds(target)
        .unwrap_or_else(|| panic!("missing {target}"));
    view.simulate_click(bounds.center(), Modifiers::default());
    draw(view);
}

fn double_click(view: &mut VisualTestContext, position: Point<Pixels>) {
    view.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position,
        click_count: 2,
        ..Default::default()
    });
    view.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position,
        click_count: 2,
        ..Default::default()
    });
    draw(view);
}

#[gpui::test]
fn docs_inserts_and_edits_a_qr_code_after_reopening(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Tools)), w, cx);
        });
    });
    draw(&mut view);
    reveal_in_inspector(&mut view, "word-insert-qr-code");
    click(&mut view, "word-insert-qr-code");
    assert!(view.debug_bounds("word-qr-text").is_some());
    view.simulate_input("Café");
    view.simulate_keystrokes("shift-enter");
    view.simulate_input("東京");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-qr-text").is_none());

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("qr-code.docx");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.word().unwrap().session();
            assert_eq!(skaf_docs::selected_qr_text(session), Some("Café\n東京"));
            Storage::default().save(&path, &session.doc, true).unwrap();
            let (storage, doc) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
            editor.add_word(storage, doc, w, cx);
            editor.test_word_mut().unwrap().session_mut().sel =
                Selection::new(Pos::body(0, 0), Pos::body(0, OBJ.len_utf8()));
            editor.dispatch(Command::Word(Action::Panel(DocsPanel::Picture)), w, cx);
        });
    });
    draw(&mut view);
    click(&mut view, "word-edit-qr-code");
    view.simulate_input("https://example.org");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            skaf_docs::selected_qr_text(editor.read(cx).word().unwrap().session()),
            Some("https://example.org")
        );
    });
}

fn equation_point(view: &mut VisualTestContext, editor: &Entity<Editor>) -> Point<Pixels> {
    equation_position(view, editor, None)
}

fn equation_position(
    view: &mut VisualTestContext,
    editor: &Entity<Editor>,
    operand: Option<usize>,
) -> Point<Pixels> {
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
            let layout = tab.session_mut().layout();
            let eq = layout.equation_box(&Pos::body(0, 0), 0).unwrap();
            let (x, y) = if let Some(side) = operand {
                let (left, right, top, bottom) = eq.math.arg_extent(&[(0, side)]).unwrap();
                (eq.x + (left + right) / 2., eq.base + (bottom - top) / 2.)
            } else {
                (eq.x + eq.math.width / 2., eq.base)
            };
            origin + point(px(x * scale), px(y * scale))
        })
    })
}

fn fraction_operands(view: &mut VisualTestContext, editor: &Entity<Editor>) -> [Arg; 2] {
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let Some(InlineObject::Equation { math, .. }) =
            doc.para_at(&Pos::body(0, 0)).unwrap().object_at(0)
        else {
            panic!("missing equation");
        };
        let [MNode::Frac { num, den, .. }] = math.nodes.as_slice() else {
            panic!("missing stacked fraction");
        };
        [num.clone(), den.clone()]
    })
}

fn copy_operand_text(view: &mut VisualTestContext) -> String {
    view.dispatch_action(SelectAll);
    view.dispatch_action(Copy);
    view.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap())
}

#[gpui::test]
fn word_fraction_operands_are_editable_in_place_and_share_one_undo(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Tools)),
                w,
                cx,
            );
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run(
                    "insert.equation",
                    &serde_json::json!({ "linear": "(1234+56)/30", "edit": false }),
                )
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let denominator = equation_position(&mut view, &editor, Some(1));
    let assert_values = |view: &mut VisualTestContext, expected: [&str; 2]| {
        assert_eq!(
            fraction_operands(view, &editor).map(|arg| to_linear(&arg)),
            expected
        );
    };
    view.simulate_click(denominator, Modifiers::default());
    draw(&mut view);
    let bounds = view.debug_bounds("word-fraction-editor").unwrap();
    let frame = view.debug_bounds("word-fraction-frame").unwrap();
    assert!(bounds.contains(&denominator));
    assert!(frame.contains(&bounds.origin) && frame.contains(&bounds.bottom_right()));
    assert!(view.debug_bounds("word-equation-input").is_none());
    assert!(view.debug_bounds("word-fraction-caret").is_some());
    click(&mut view, "word-edit-numerator");
    assert_eq!(copy_operand_text(&mut view), "1234+56");
    click(&mut view, "word-edit-denominator");
    assert!(view.debug_bounds("word-fraction-frame").is_some());
    view.simulate_input("75");
    draw(&mut view);
    view.simulate_keystrokes("tab");
    draw(&mut view);
    assert!(view.debug_bounds("word-fraction-frame").is_some());
    view.simulate_input("β+2");
    draw(&mut view);
    view.simulate_keystrokes("shift-tab");
    draw(&mut view);
    assert!(view.debug_bounds("word-fraction-frame").is_some());
    view.dispatch_action(Undo);
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), "1234+56");
    click(&mut view, "word-undo");
    assert_eq!(copy_operand_text(&mut view), "30");
    click(&mut view, "word-redo");
    assert_eq!(copy_operand_text(&mut view), "75");
    view.dispatch_action(Redo);
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), "β+2");
    view.simulate_keystrokes("tab");
    draw(&mut view);
    view.simulate_input("80");
    draw(&mut view);
    assert_values(&mut view, ["1234+56", "30"]);

    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-fraction-editor").is_none());
    assert!(view.debug_bounds("word-fraction-frame").is_none());
    assert_values(&mut view, ["β+2", "80"]);
    view.update(|w, cx| editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_values(&mut view, ["1234+56", "30"]);

    let numerator = equation_position(&mut view, &editor, Some(0));
    double_click(&mut view, numerator);
    assert!(view.debug_bounds("word-fraction-frame").is_some());
    view.simulate_input("8");
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-fraction-editor").is_none());
    assert_values(&mut view, ["1234+56", "30"]);
}

#[gpui::test]
fn word_fraction_inspector_tracks_selection_and_handles_cancel_and_done(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run(
                    "insert.equation",
                    &serde_json::json!({ "linear": "12/34", "edit": false }),
                )
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let selected = |view: &mut VisualTestContext, id| {
        let mark = view.debug_bounds("word-fraction-selected").unwrap();
        assert!(view.debug_bounds(id).unwrap().contains(&mark.center()));
    };
    let denominator = equation_position(&mut view, &editor, Some(1));
    view.simulate_click(denominator, Modifiers::default());
    draw(&mut view);
    selected(&mut view, "word-edit-denominator");
    let top = view.debug_bounds("word-edit-numerator").unwrap();
    let bottom = view.debug_bounds("word-edit-denominator").unwrap();
    assert!(top.bottom() <= bottom.top());
    assert_eq!(top.size.width, bottom.size.width);
    view.simulate_keystrokes("tab");
    draw(&mut view);
    selected(&mut view, "word-edit-numerator");
    view.simulate_input("56");
    click(&mut view, "word-fraction-cancel");
    assert!(view.debug_bounds("word-fraction-editor").is_none());
    assert_eq!(
        fraction_operands(&mut view, &editor).map(|arg| to_linear(&arg)),
        ["12", "34"]
    );

    let numerator = equation_position(&mut view, &editor, Some(0));
    view.simulate_click(numerator, Modifiers::default());
    draw(&mut view);
    click(&mut view, "word-edit-denominator");
    selected(&mut view, "word-edit-denominator");
    view.simulate_input("78");
    click(&mut view, "word-fraction-apply");
    assert!(view.debug_bounds("word-fraction-editor").is_none());
    assert_eq!(
        fraction_operands(&mut view, &editor).map(|arg| to_linear(&arg)),
        ["12", "78"]
    );
}

#[gpui::test]
fn word_fraction_clipboard_preserves_native_math_and_draft_history(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .run(
                    "insert.equation",
                    &serde_json::json!({ "linear": "(x^2+√(y))/30", "edit": false }),
                )
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let [numerator, denominator] = fraction_operands(&mut view, &editor);
    assert!(
        numerator
            .iter()
            .any(|node| matches!(node, MNode::Script { .. }))
    );
    assert!(
        numerator
            .iter()
            .any(|node| matches!(node, MNode::Rad { .. }))
    );

    let point = equation_position(&mut view, &editor, Some(1));
    double_click(&mut view, point);
    view.simulate_keystrokes("tab");
    draw(&mut view);
    let linear = to_linear(&numerator);
    assert_eq!(copy_operand_text(&mut view), linear);
    view.dispatch_action(Cut);
    draw(&mut view);
    let cut_item = view.update(|_, cx| cx.read_from_clipboard().unwrap());
    assert_eq!(cut_item.text().unwrap(), linear);
    view.simulate_keystrokes("tab");
    draw(&mut view);
    view.dispatch_action(Paste);
    draw(&mut view);
    view.simulate_keystrokes("shift-tab");
    draw(&mut view);
    view.dispatch_action(Undo);
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), "30");
    view.dispatch_action(Undo);
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), linear);
    view.dispatch_action(Redo);
    draw(&mut view);
    view.dispatch_action(Redo);
    draw(&mut view);
    view.simulate_keystrokes("enter");
    draw(&mut view);

    assert_eq!(
        fraction_operands(&mut view, &editor),
        [vec![], numerator.clone()]
    );
    view.update(|w, cx| editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, w, cx)));
    draw(&mut view);
    assert_eq!(
        fraction_operands(&mut view, &editor),
        [numerator, denominator]
    );
}

#[gpui::test]
fn word_structured_fraction_copies_between_operands_and_moves_as_one_object(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run(
                    "insert.equation",
                    &serde_json::json!({ "linear": "(1200+√(300^2))/30", "edit": false }),
                )
                .unwrap();
            session.set_selection(Selection::caret(Pos::body(0, OBJ.len_utf8())));
            session
                .run("text.newParagraph", &serde_json::json!({}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let original = fraction_operands(&mut view, &editor);
    assert!(original[0].iter().any(|node| {
        matches!(node, MNode::Rad { e, .. } if e.iter().any(|child| matches!(child, MNode::Script { .. })))
    }));

    let denominator = equation_position(&mut view, &editor, Some(1));
    double_click(&mut view, denominator);
    view.simulate_keystrokes("shift-tab");
    draw(&mut view);
    view.dispatch_action(Copy);
    view.simulate_keystrokes("tab");
    draw(&mut view);
    view.dispatch_action(Paste);
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), to_linear(&original[0]));
    view.update(|_, cx| {
        let item = cx.read_from_clipboard().unwrap();
        let metadata: serde_json::Value = serde_json::from_str(item.metadata().unwrap()).unwrap();
        assert_eq!(
            metadata["skaf_equation_nodes"],
            serde_json::json!(original[0])
        );
    });
    view.simulate_keystrokes("shift-tab");
    draw(&mut view);
    view.dispatch_action(Undo);
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), "30");
    assert!(view.debug_bounds("word-fraction-editor").is_some());
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(fraction_operands(&mut view, &editor), original);

    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .set_selection(Selection::caret(Pos::body(0, 0)));
            cx.notify();
        });
    });
    draw(&mut view);
    view.simulate_keystrokes("shift-right");
    draw(&mut view);
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).word().unwrap().session().sel.ordered(),
            (Pos::body(0, 0), Pos::body(0, OBJ.len_utf8()))
        );
    });
    view.dispatch_action(Cut);
    draw(&mut view);
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-end"
    } else {
        "ctrl-end"
    });
    draw(&mut view);
    view.dispatch_action(Paste);
    draw(&mut view);
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(doc.para_at(&Pos::body(0, 0)).unwrap().objects.is_empty());
        let Some(InlineObject::Equation {
            math,
            display: true,
            ..
        }) = doc.para_at(&Pos::body(1, 0)).unwrap().object_at(0)
        else {
            panic!("the destination should contain a native display equation");
        };
        let [MNode::Frac { num, den, .. }] = math.nodes.as_slice() else {
            panic!("the moved equation should still be stacked");
        };
        assert_eq!([num, den], [&original[0], &original[1]]);
    });
}

#[gpui::test]
fn word_equation_grip_selects_and_moves_the_structured_object(cx: &mut TestAppContext) {
    use serde_json::json;
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run(
                    "insert.equation",
                    &json!({"linear": "(1200+√(300^2))/30", "edit": false}),
                )
                .unwrap();
            session.set_selection(Selection::caret(Pos::body(0, OBJ.len_utf8())));
            session.run("text.newParagraph", &json!({})).unwrap();
            session
                .run("text.insert", &json!({"text": "Move here"}))
                .unwrap();
            for label in ["Estimate reviewed", "Send estimate"] {
                session.run("text.newParagraph", &json!({})).unwrap();
                session
                    .run("developer.checkBox", &json!({"checklist": true}))
                    .unwrap();
                session.run("text.insert", &json!({"text": label})).unwrap();
            }
            let first = session.doc.control_ranges(StoryRef::Body)[0].content_start();
            session
                .run("developer.toggleCheckBox", &json!({"at": first}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let operands = fraction_operands(&mut view, &editor);
    let denominator = equation_position(&mut view, &editor, Some(1));
    double_click(&mut view, denominator);
    assert!(view.debug_bounds("word-fraction-editor").is_some());
    let grip_hit = view.debug_bounds("word-equation-grip").unwrap();
    let grip_icon = view.debug_bounds("word-equation-grip-icon").unwrap();
    assert_eq!(grip_hit.size, size(px(20.), px(20.)));
    assert_eq!(grip_icon.size, size(px(14.), px(14.)));
    view.simulate_click(
        point(
            (grip_hit.left() + grip_icon.left()) / 2.,
            grip_hit.center().y,
        ),
        Modifiers::default(),
    );
    draw(&mut view);
    assert!(view.debug_bounds("word-fraction-editor").is_none());
    let undo_before = view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (start, _) = skaf_docs::selected_equation(session).unwrap();
        assert_eq!(start, Pos::body(0, 0));
        session.undo_history().len()
    });

    // The same equation can still be opened directly from either operand.
    let numerator = equation_position(&mut view, &editor, Some(0));
    view.simulate_click(numerator, Modifiers::default());
    draw(&mut view);
    assert!(view.debug_bounds("word-fraction-editor").is_some());
    view.simulate_keystrokes("tab");
    draw(&mut view);
    assert_eq!(copy_operand_text(&mut view), "30");

    let grip = view.debug_bounds("word-equation-grip").unwrap().center();
    let mods = Modifiers::default();
    let outside = point(px(1.), px(1.));
    view.simulate_mouse_down(grip, MouseButton::Left, mods);
    view.simulate_mouse_move(outside, MouseButton::Left, mods);
    view.simulate_mouse_up(outside, MouseButton::Left, mods);
    draw(&mut view);
    assert_eq!(fraction_operands(&mut view, &editor), operands);
    assert!(view.debug_bounds("word-equation-drop-caret").is_none());

    let target = Pos::body(1, "Move here".len());
    let paper = view.debug_bounds("word-paper").unwrap();
    let grip = view.debug_bounds("word-equation-grip").unwrap().center();
    let landing = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            let layout = tab.session_mut().layout();
            let caret = layout.caret_on(&target, 0).unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
            point(
                paper.left() + px(caret.x * scale),
                paper.top() + px((caret.top + caret.height / 2.) * scale),
            )
        })
    });
    view.simulate_mouse_down(grip, MouseButton::Left, mods);
    view.simulate_mouse_move(landing, MouseButton::Left, mods);
    draw(&mut view);
    assert!(view.debug_bounds("word-equation-drop-caret").is_some());
    assert!(view.debug_bounds("word-equation-drag-preview").is_some());
    view.simulate_mouse_up(landing, MouseButton::Left, mods);
    draw(&mut view);
    assert!(view.debug_bounds("word-equation-drop-caret").is_none());
    for id in ["word-check-box-0-0", "word-check-box-0-1"] {
        assert!(view.debug_bounds(id).is_some());
    }
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let (start, object) = skaf_docs::selected_equation(session).unwrap();
        assert_eq!(start, target);
        assert!(
            session
                .doc
                .para_at(&Pos::body(0, 0))
                .unwrap()
                .objects
                .is_empty()
        );
        let InlineObject::Equation {
            math,
            display: false,
            ..
        } = object
        else {
            panic!("dropping into text should keep the equation inline");
        };
        let [MNode::Frac { num, den, .. }] = math.nodes.as_slice() else {
            panic!("the moved equation should still be stacked");
        };
        assert_eq!([num, den], [&operands[0], &operands[1]]);
        let controls = session.doc.control_ranges(StoryRef::Body);
        assert!(matches!(
            controls[0].control.kind,
            ControlKind::CheckBox { checked: true, .. }
        ));
        assert!(matches!(
            controls[1].control.kind,
            ControlKind::CheckBox { checked: false, .. }
        ));
        assert_eq!(session.undo_history().len(), undo_before + 1);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("30")
        );
    });

    view.dispatch_action(Undo);
    draw(&mut view);
    assert_eq!(fraction_operands(&mut view, &editor), operands);
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        assert!(session.doc.para_at(&target).unwrap().objects.is_empty());
        assert_eq!(
            skaf_docs::selected_equation(session).unwrap().0,
            Pos::body(0, 0)
        );
    });
}

#[gpui::test]
fn word_equation_drag_moves_on_both_axes_and_keeps_operands_editable(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run(
                    "insert.equation",
                    &serde_json::json!({
                        "linear": "(1200+√(300^2))/30", "edit": false
                    }),
                )
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let original = equation_point(&mut view, &editor);
    let denominator = equation_position(&mut view, &editor, Some(1));
    double_click(&mut view, denominator);
    let mods = Modifiers::default();
    let mut expected = original;
    for delta in [point(px(-121.), px(0.)), point(px(62.), px(133.))] {
        let grip = view.debug_bounds("word-equation-grip").unwrap().center();
        let landing = grip + delta;
        view.simulate_mouse_down(grip, MouseButton::Left, mods);
        view.simulate_mouse_move(landing, MouseButton::Left, mods);
        draw(&mut view);
        let preview = view.debug_bounds("word-equation-drag-preview").unwrap();
        assert!(view.debug_bounds("word-equation-drop-caret").is_none());
        view.simulate_mouse_up(landing, MouseButton::Left, mods);
        draw(&mut view);
        expected += delta;
        let actual = equation_point(&mut view, &editor);
        assert!(
            (actual - expected).magnitude() < 1.,
            "{actual:?} vs {expected:?}"
        );
        assert!(preview.contains(&actual));
    }
    let denominator = equation_position(&mut view, &editor, Some(1));
    double_click(&mut view, denominator);
    assert_eq!(copy_operand_text(&mut view), "30");
    view.simulate_input("45");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(to_linear(&fraction_operands(&mut view, &editor)[1]), "45");
    assert!((equation_point(&mut view, &editor) - expected).magnitude() < 1.);
    for _ in 0..3 {
        view.dispatch_action(Undo);
        draw(&mut view);
    }
    assert_eq!(equation_point(&mut view, &editor), original);
    assert_eq!(to_linear(&fraction_operands(&mut view, &editor)[1]), "30");
}

#[gpui::test]
fn word_equation_drag_scrolls_to_another_page(cx: &mut TestAppContext) {
    drag_to_next_page(cx, true);
}

#[gpui::test]
fn word_equation_drag_turns_a_single_page(cx: &mut TestAppContext) {
    drag_to_next_page(cx, false);
}

fn drag_to_next_page(cx: &mut TestAppContext, continuous: bool) {
    let (editor, mut view) = open(cx);
    let before = view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor.test_word_mut().unwrap();
            tab.viewport_mut().view.continuous = continuous;
            tab.viewport_mut().view.zoom = crate::Zoom::Scale(0.5);
            let session = tab.session_mut();
            skaf_docs::insert_equation(session, "123/45").unwrap();
            session
                .run("insert.pageBreak", &serde_json::json!({}))
                .unwrap();
            session
                .run("text.insert", &serde_json::json!({"text":"Second page"}))
                .unwrap();
            let at = Pos::body(0, 0);
            let end = skaf_docs::equation_end(&at);
            session.set_selection(Selection::new(at, end));
            cx.notify();
            session.doc.clone()
        })
    });
    draw(&mut view);
    let grip = view.debug_bounds("word-equation-grip").unwrap().center();
    let canvas = view.debug_bounds("word-canvas").unwrap();
    let edge = point(canvas.center().x, canvas.bottom() - px(4.));
    let mods = Modifiers::default();
    view.simulate_mouse_down(grip, MouseButton::Left, mods);
    view.simulate_mouse_move(edge, MouseButton::Left, mods);
    draw(&mut view);
    for _ in 0..18 {
        view.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        draw(&mut view);
    }
    let second = view.debug_bounds("word-paper").unwrap();
    view.update(|_, cx| {
        let tab = editor.read(cx).word().unwrap();
        assert_eq!(tab.viewport().view.page, 1);
        assert_eq!(tab.session().doc, before);
    });
    let target = second.center() + point(px(43.), px(20.));
    assert!(canvas.contains(&target));
    view.simulate_mouse_move(target, MouseButton::Left, mods);
    draw(&mut view);
    let preview = view.debug_bounds("word-equation-drag-preview").unwrap();
    assert!(second.contains(&preview.center()));
    view.simulate_mouse_up(target, MouseButton::Left, mods);
    draw(&mut view);
    let moved = view.debug_bounds("word-equation-grip").unwrap().center();
    assert!((moved - target).magnitude() < 2., "{moved:?} vs {target:?}");
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let session = editor.test_word_mut().unwrap().session_mut();
            let (at, _) = skaf_docs::selected_equation(session).unwrap();
            let eq = session.layout().equation_box(&at, 1).unwrap();
            assert_eq!(eq.page, 1);
        });
    });
    view.dispatch_action(Undo);
    draw(&mut view);
    view.update(|_, cx| assert_eq!(editor.read(cx).word().unwrap().session().doc, before));
}

#[gpui::test]
fn word_equation_field_keeps_the_actions_and_error_inside_at_low_zoom(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.test_word_mut().unwrap().viewport_mut().view.zoom = crate::Zoom::Scale(0.12);
            editor.dispatch(Command::Word(Action::ClosePanel), w, cx);
            editor.dispatch(Command::Word(Action::InsertEquation), w, cx);
        });
    });
    draw(&mut view);
    view.simulate_input("x^");
    draw(&mut view);
    click(&mut view, "word-equation-done");
    let frame = view.debug_bounds("word-equation-frame").unwrap();
    let input = view.debug_bounds("word-equation-input").unwrap();
    let cancel = view.debug_bounds("word-equation-cancel").unwrap();
    let apply = view.debug_bounds("word-equation-done").unwrap();
    assert!(input.size.width > frame.size.width * 0.8);
    assert!(input.bottom() <= cancel.top() && cancel.right() <= apply.left());
    for id in [
        "word-equation-input",
        "word-equation-cancel",
        "word-equation-done",
        "word-equation-fraction",
        "word-equation-power",
        "word-equation-root",
        "word-equation-error",
    ] {
        let bounds = view
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(
            frame.contains(&bounds.origin) && frame.contains(&bounds.bottom_right()),
            "{id}"
        );
    }
    click(&mut view, "word-equation-cancel");
    assert!(view.debug_bounds("word-equation-editor").is_none());
}

#[gpui::test]
fn word_equations_edit_on_the_page_and_round_trip(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    click(&mut view, "word-tools-equation");
    for width in [390., 1120.] {
        view.simulate_resize(size(px(width), px(800.)));
        draw(&mut view);
        let canvas = view.debug_bounds("word-canvas").unwrap();
        let panel = view.debug_bounds("word-equation-editor").unwrap();
        let input = view.debug_bounds("word-equation-input").unwrap();
        let done = view.debug_bounds("word-equation-done").unwrap();
        assert!(panel.left() >= canvas.left() && panel.right() <= canvas.right());
        assert!(input.right() < done.left());
        assert!((input.center().y - done.center().y).abs() <= px(1.));
        let frame = view.debug_bounds("word-equation-frame").unwrap();
        for id in [
            "word-equation-fraction",
            "word-equation-power",
            "word-equation-root",
        ] {
            let shortcut = view.debug_bounds(id).unwrap();
            assert!(shortcut.top() >= input.bottom(), "{id}");
            assert!(
                frame.contains(&shortcut.origin) && frame.contains(&shortcut.bottom_right()),
                "{id}"
            );
        }
        if width == 1120. {
            let sidebar = view.debug_bounds("word-inspector-scroll").unwrap();
            let fraction = view.debug_bounds("word-equation-fraction-sidebar").unwrap();
            assert!(sidebar.contains(&fraction.center()));
        }
    }
    click(&mut view, "word-equation-fraction");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-equation-editor").is_none());
    view.update(|_, cx| {
        let session = editor.read(cx).word().unwrap().session();
        let Some(InlineObject::Equation {
            math,
            display: true,
            ..
        }) = session.doc.para_at(&Pos::body(0, 0)).unwrap().object_at(0)
        else {
            panic!("expected a native display equation in its own paragraph");
        };
        assert!(matches!(math.nodes.as_slice(), [MNode::Frac { .. }]));
        assert!(session.math.is_none());
        editor.update(cx, |editor, _| {
            let layout = editor.test_word_mut().unwrap().session_mut().layout();
            let equation = layout.equation_box(&Pos::body(0, 0), 0).unwrap();
            let body = layout.pages[0].body;
            assert!((equation.x - body.x).abs() < 0.1);
        });
    });

    let edit_linear = |view: &mut VisualTestContext| {
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                editor
                    .test_word_mut()
                    .unwrap()
                    .session_mut()
                    .set_selection(Selection::caret(Pos::body(0, 0)));
                editor.dispatch(Command::Word(Action::EditEquation), w, cx);
            });
        });
        draw(view);
    };
    edit_linear(&mut view);
    assert!(view.debug_bounds("word-equation-input").is_some());
    view.simulate_input("x^");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-equation-editor").is_some());
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert!(view.debug_bounds("word-equation-editor").is_none());

    edit_linear(&mut view);
    view.simulate_input("sqrt(x)");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("equation.docx");
        Storage::default().save(&path, doc, true).unwrap();
        let (_, reopened) = Storage::open(&path, std::fs::read(&path).unwrap()).unwrap();
        let Some(InlineObject::Equation {
            math,
            display: true,
            ..
        }) = reopened.para_at(&Pos::body(0, 0)).unwrap().object_at(0)
        else {
            panic!("expected the edited equation after reopening");
        };
        assert!(matches!(math.nodes.as_slice(), [MNode::Rad { .. }]));
    });
}

#[gpui::test]
fn opening_an_equation_reflows_the_checkbox_below_it(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = editor.test_word_mut().unwrap().session_mut();
            session
                .run(
                    "insert.equation",
                    &serde_json::json!({ "linear": "x^2", "display": false, "edit": false }),
                )
                .unwrap();
            session
                .run("text.newParagraph", &serde_json::json!({}))
                .unwrap();
            session
                .run("developer.checkBox", &serde_json::json!({}))
                .unwrap();
            cx.notify();
        });
    });
    draw(&mut view);
    let initial_box = view.debug_bounds("word-check-box-0-0").unwrap();
    let position = equation_point(&mut view, &editor);
    view.simulate_click(position, Modifiers::default());
    draw(&mut view);
    let field = view.debug_bounds("word-equation-editor").unwrap();
    let moved_box = view.debug_bounds("word-check-box-0-0").unwrap();
    assert!(field.top() <= position.y && field.bottom() > position.y);
    assert!(moved_box.top() > initial_box.top());
    assert!(moved_box.top() >= field.bottom());

    view.simulate_input("x/2");
    draw(&mut view);
    click(&mut view, "word-check-box-0-0");
    assert!(view.debug_bounds("word-equation-editor").is_some());
    click(&mut view, "word-equation-cancel");
    assert_eq!(view.debug_bounds("word-check-box-0-0"), Some(initial_box));
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(matches!(doc.para_at(&Pos::body(0, 0)).unwrap().object_at(0), Some(InlineObject::Equation { math, .. }) if matches!(math.nodes.as_slice(), [MNode::Script { .. }])));
        assert!(matches!(doc.control_ranges(StoryRef::Body)[0].control.kind, ControlKind::CheckBox { checked: true, .. }));
    });
}

#[gpui::test]
fn word_check_boxes_toggle_on_the_page_and_preserve_the_label(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.simulate_input("Attach the final estimate");
    let dispatch = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| editor.update(cx, |editor, cx| editor.dispatch(command, w, cx)));
        draw(view);
    };
    dispatch(&mut view, Command::Word(Action::Run("para.bullets")));
    dispatch(&mut view, Command::SelectAll);
    click(&mut view, "word-tools-check-box");
    let mut selected = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            let paragraph = tab.session().doc.body[0].as_para().unwrap();
            assert!(paragraph.text.contains("Attach the final estimate"));
            assert!(paragraph.props.numbering.is_none_or(|list| list.num() == 0));
            let caret = Pos::body(0, paragraph.text.len());
            let selection = Selection::caret(caret);
            tab.session_mut().set_selection(selection.clone());
            selection
        })
    });
    let assert_checked = |view: &mut VisualTestContext, expected, action, selected: &Selection| {
        view.update(|_, cx| {
            let session = editor.read(cx).word().unwrap().session();
            let controls = session.doc.control_ranges(StoryRef::Body);
            assert_eq!(controls.len(), 1);
            assert!(matches!(controls[0].control.kind, ControlKind::CheckBox { checked, .. } if checked == expected), "wrong check state after {action}");
            assert_eq!(&session.sel, selected);
        });
    };
    assert_checked(&mut view, false, "insertion", &selected);
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let (glyph_right, label_point) = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
            let end = tab.session().doc.control_ranges(StoryRef::Body)[0]
                .end
                .clone();
            let paragraph = tab.session().doc.para_at(&end).unwrap();
            let label = Pos::body(0, paragraph.text.find("final").unwrap() + 2);
            let layout = tab.session_mut().layout();
            let glyph_end = layout.caret_on(&end, 0).unwrap();
            let text = layout.caret_on(&label, 0).unwrap();
            (
                origin.x + px(glyph_end.x * scale),
                origin
                    + point(
                        px(text.x * scale),
                        px((text.top + text.height / 2.) * scale),
                    ),
            )
        })
    });
    let target = view.debug_bounds("word-check-box-0-0").unwrap();
    assert!(
        target.right() > glyph_right,
        "box target should extend past the glyph"
    );
    view.simulate_click(
        point((target.right() + glyph_right) / 2., target.center().y),
        Modifiers::default(),
    );
    draw(&mut view);
    assert_checked(&mut view, true, "clicking beside the glyph", &selected);
    view.simulate_keystrokes("space");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    draw(&mut view);
    assert_checked(&mut view, false, "pressing Space", &selected);
    dispatch(&mut view, Command::Undo);
    assert_checked(&mut view, true, "undo", &selected);
    view.simulate_click(label_point, Modifiers::default());
    draw(&mut view);
    let label_selection =
        view.update(|_, cx| editor.read(cx).word().unwrap().session().sel.clone());
    assert_ne!(label_selection, selected);
    assert_checked(&mut view, true, "clicking the label", &label_selection);

    selected = Selection::caret(Pos::body(0, 0));
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            editor
                .test_word_mut()
                .unwrap()
                .session_mut()
                .set_selection(selected.clone())
        });
    });
    click(&mut view, "word-tools-equation");
    view.simulate_input("z^2");
    draw(&mut view);
    click(&mut view, "word-check-box-0-0");
    assert_checked(
        &mut view,
        false,
        "clicking with an equation draft open",
        &selected,
    );
    click(&mut view, "word-equation-done");
    assert!(view.debug_bounds("word-equation-editor").is_none());
    view.update(|_, cx| {
        let doc = &editor.read(cx).word().unwrap().session().doc;
        assert!(doc.body[0].as_para().unwrap().objects.iter().any(|object| {
            matches!(object, InlineObject::Equation { math, display: false, .. } if matches!(math.nodes.as_slice(), [MNode::Script { .. }]))
        }));
    });
}

#[gpui::test]
fn word_check_boxes_expand_at_low_zoom_without_capturing_the_first_label_letter(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    view.simulate_input("  Review");
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let tab = editor.test_word_mut().unwrap();
            tab.viewport_mut().view.zoom = crate::Zoom::Scale(0.22);
            let session = tab.session_mut();
            for before in ["  Review", "Review"] {
                let paragraph = session.doc.body[0].as_para().unwrap();
                let off = paragraph.text.find(before).unwrap();
                session.set_selection(Selection::caret(Pos::body(0, off)));
                session
                    .run(
                        "developer.checkBox",
                        &serde_json::json!({ "checklist": true }),
                    )
                    .unwrap();
            }
            cx.notify();
        });
    });
    draw(&mut view);

    let assert_checked = |view: &mut VisualTestContext, expected| {
        view.update(|_, cx| {
            let doc = &editor.read(cx).word().unwrap().session().doc;
            let states: Vec<_> = doc
                .control_ranges(StoryRef::Body)
                .iter()
                .map(|range| {
                    matches!(
                        range.control.kind,
                        ControlKind::CheckBox { checked: true, .. }
                    )
                })
                .collect();
            assert_eq!(states, expected);
        });
    };
    assert_checked(&mut view, [false, false]);
    let origin = view.debug_bounds("word-paper").unwrap().origin;
    let (before_first, label) = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let tab = editor.test_word_mut().unwrap();
            let scale = tab.viewport().zoom_percent() / 75.;
            let first = tab.session().doc.control_ranges(StoryRef::Body)[0].content_start();
            let paragraph = tab.session().doc.para_at(&first).unwrap();
            let label = paragraph.text.find("Review").unwrap();
            let layout = tab.session_mut().layout();
            let first = layout.caret_on(&first, 0).unwrap();
            let start = layout.caret_on(&Pos::body(0, label), 0).unwrap();
            let end = layout.caret_on(&Pos::body(0, label + 1), 0).unwrap();
            (
                origin
                    + point(
                        px(first.x * scale) - px(6.),
                        px((first.top + first.height / 2.) * scale),
                    ),
                origin
                    + point(
                        px((start.x + end.x) * scale / 2.),
                        px((start.top + start.height / 2.) * scale),
                    ),
            )
        })
    });

    let first = view.debug_bounds("word-check-box-0-0").unwrap();
    let second = view.debug_bounds("word-check-box-0-1").unwrap();
    assert!(first.right() <= second.left());
    assert!(
        first.contains(&before_first),
        "target reaches into the gutter"
    );
    assert!(!second.contains(&label));

    view.simulate_click(before_first, Modifiers::default());
    draw(&mut view);
    assert_checked(&mut view, [true, false]);
    view.simulate_click(label, Modifiers::default());
    draw(&mut view);
    assert_checked(&mut view, [true, false]);
    click(&mut view, "word-check-box-0-1");
    assert_checked(&mut view, [true, true]);
}

#[gpui::test]
fn word_check_box_indicator_frames_the_painted_symbol(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .test_word_mut()
                .unwrap()
                .viewport_mut()
                .set_zoom(crate::Zoom::Scale(1.5));
            editor.dispatch(Command::Word(Action::InsertCheckBox), w, cx);
        });
    });
    draw(&mut view);
    click(&mut view, "word-check-box-0-0");
    for checked in [true, false] {
        if !checked {
            view.simulate_keystrokes("space");
            draw(&mut view);
        }
        let paper = view.debug_bounds("word-paper").unwrap();
        let ring = view.debug_bounds("word-check-box-indicator-0-0").unwrap();
        // This page contains only the checkbox. Compare the indicator with
        // the actual raster, independently of the layout's font metrics.
        let image = view.update(|_, cx| editor.read(cx).word().unwrap().rendered_word_page(0));
        let width = usize::from(image.size(0).width);
        let scale = paper.size.width / width as f32;
        let mut min = paper.bottom_right();
        let mut max = paper.origin;
        for (i, pixel) in image
            .as_bytes(0)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            if pixel[3] > 127 && pixel[0] < 128 {
                let p =
                    paper.origin + point(scale * (i % width) as f32, scale * (i / width) as f32);
                min = min.min(&p);
                max = max.max(&p);
            }
        }
        let ink = gpui::Bounds::from_corners(min, max + point(scale, scale));
        assert!(ring.contains(&ink.origin) && ring.contains(&ink.bottom_right()));
        assert!(
            (ring.center() - ink.center()).magnitude() < 1.5,
            "{ring:?} vs {ink:?}"
        );
    }
}
