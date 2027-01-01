use super::{FontChoice, color_number, hex_color, set_typeface};
use skaf_pdf_engine::{BlockStyle, FontFamily};

use super::{Draft, FormatChange, InspectorPanel, InstalledCatalog, PageCatalog};
use crate::{Command, Editor, Preferences, Root, Tool};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, point, px, size};
use skaf_pdf_engine::{AddedText, Edit};

fn formatting_view(cx: &mut TestAppContext, obstacle: bool) -> (Entity<Editor>, VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::menus::install(cx, Default::default());
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(740.)), |w, cx| {
        let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let editor = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        w.activate_window();
        editor.update(cx, |e, cx| {
            let bytes = e
                .workspace
                .primary
                .session
                .create_blank(500., 600., 1)
                .unwrap();
            let id = e
                .workspace
                .primary
                .session
                .open_new("Formatting.pdf", bytes)
                .unwrap();
            e.workspace
                .primary
                .session
                .apply(
                    id,
                    Edit::AddText {
                        page: 0,
                        text: AddedText {
                            rect: [40., 450., 390., 500.],
                            text: "ALPHA BRAVO".into(),
                            size: 14.,
                            ..Default::default()
                        },
                    },
                )
                .unwrap();
            if obstacle {
                e.workspace
                    .primary
                    .session
                    .apply(
                        id,
                        Edit::AddField {
                            page: 0,
                            rect: [170., 430., 220., 495.],
                            kind: skaf_pdf_engine::NewField::Text { multiline: false },
                            name: Some("Obstacle".into()),
                        },
                    )
                    .unwrap();
            }
            e.switch(Some(id), cx);
            e.dispatch(Command::Mode(Tool::EditText), w, cx);
            e.prepare_content_targets(cx);
        });
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let doc = e.doc().unwrap();
            let page = doc.info.pages[0].clone();
            let block = doc.text_blocks(0).into_iter().next().unwrap();
            e.make_draft(Some(0), block, &page, w, cx);
        });
        w.draw(cx).clear(cx);
    });
    (editor, view)
}

fn count_ink(editor: &Editor) -> usize {
    use skaf_pdf_engine::render::{PageRenderer, RenderRequest};
    let doc = editor.doc().unwrap();
    let mut renderer = PageRenderer::new(
        doc.display.clone(),
        editor
            .workspace
            .primary
            .session
            .render_config(doc.id)
            .unwrap(),
    );
    renderer
        .render(RenderRequest {
            scale: 2.,
            ..Default::default()
        })
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[1] < 180 && px[2] < 180)
        .count()
}

#[gpui::test]
fn panel_waits_for_both_format_edits(cx: &mut TestAppContext) {
    use crate::Panel;
    use std::{cell::Cell, rc::Rc};
    let (editor, mut view) = formatting_view(cx, false);
    let intermediate = Rc::new(Cell::new(false));
    let (id, depth) = view.update(|w, cx| {
        let before = editor.update(cx, |e, cx| {
            e.content.effects.clear();
            let before = (e.id().unwrap(), e.doc().unwrap().undo_depth());
            e.change_format(FormatChange::Underline, Some(0..5), w, cx);
            e.change_format(FormatChange::Color([0.8,0.,0.]), Some(0..5), w, cx);
            assert!(matches!(&e.content.draft, Some(Draft::Text(d)) if d.preview.checking() && d.inspector.pending.len() == 1));
            e.dispatch(Command::TogglePanel(Panel::Comments),w,cx);
            assert!(e.content.continuation.command().is_some() && e.content.effects.is_empty());
            before
        });
        let seen = intermediate.clone();
        cx.observe(&editor,move |editor,cx| {
            let e = editor.read(cx);
            if e.doc().unwrap().undo_depth() == before.1 + 1
                && matches!(&e.content.draft, Some(Draft::Text(d)) if d.preview.checking() && d.inspector.pending.is_empty()) {
                assert!(matches!(e.content.continuation.command().map(|p| &p.command), Some(Command::TogglePanel(Panel::Comments))));
                assert!(e.content.effects.is_empty());
                assert_ne!(e.panel,Some(Panel::Comments));
                seen.set(true);
            }
        }).detach();
        before
    });
    view.run_until_parked();
    assert!(intermediate.get(), "second validation was never observed");
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.pdf_active(),Some(id));
        assert_eq!(e.page(),0);
        assert_eq!(e.panel,Some(Panel::Comments));
        assert_eq!(e.doc().unwrap().undo_depth(),depth+2);
        assert!(e.content.continuation.command().is_none());
        assert!(matches!(e.content.effects.as_slice(),
            [(Command::TogglePanel(Panel::Comments), target, 0, at)] if *target == id && *at == depth + 2));
    });
}

#[gpui::test]
fn text_formatting_commits_in_order_and_undo_keeps_the_selection(cx: &mut TestAppContext) {
    let (editor, mut view) = formatting_view(cx, false);
    let depth = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Formatting inspector missing")
            };
            let depth = e.doc().unwrap().undo_depth();
            draft.input.update(cx, |input, cx| {
                input.set_selected_range_with_direction(0..5, false, cx)
            });
            e.change_format(FormatChange::Underline, None, w, cx);
            e.change_format(FormatChange::Color([0.8, 0., 0.]), None, w, cx);
            depth
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Formatting inspector closed")
        };
        assert_eq!(draft.input.read(cx).selected_range(), 0..5);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
        assert_eq!(draft.style.ranges[0].underline, Some(true));
        assert_eq!(draft.style.ranges[0].color, Some([0.8, 0., 0.]));
    });
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    let underlined = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Undo closed the inspector")
            };
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            assert_eq!(draft.style.ranges[0].underline, Some(true));
            assert_eq!(draft.style.ranges[0].color, None);
            e.dispatch(Command::Redo, w, cx);
            let ink = count_ink(e);
            e.change_format(FormatChange::Underline, None, w, cx);
            ink
        })
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 3);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Formatting inspector closed")
        };
        assert_eq!(draft.style.ranges[0].underline, Some(false));
        assert_eq!(draft.style.ranges[0].color, Some([0.8, 0., 0.]));
        assert!(
            count_ink(e) < underlined,
            "the PDF underline stroke was removed"
        );
    });
}

#[gpui::test]
fn font_picker_overlays_the_inspector_and_preserves_shortcuts(cx: &mut TestAppContext) {
    let (editor, mut view) = formatting_view(cx, false);
    let trigger = view.debug_bounds("content-font").unwrap();
    let formatting = view
        .debug_bounds("text-size-and-color")
        .expect("Formatting controls");
    view.simulate_click(trigger.center(), Default::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    let popup = view.debug_bounds("font-catalog").expect("Font popup");
    assert!(popup.top() >= trigger.bottom());
    assert_eq!(popup.right(), trigger.right());
    assert!(popup.size.width >= trigger.size.width);
    assert_eq!(view.debug_bounds("menu-panel"), Some(popup));
    let first = view.debug_bounds("font-original-0").unwrap();
    assert_eq!(first.left(), popup.left() + px(4.));
    assert_eq!(first.size.height, px(26.));
    assert_eq!(
        view.debug_bounds("font-original-0-label").unwrap().left(),
        popup.left() + px(9.)
    );
    assert_eq!(
        view.debug_bounds("content-font-label").unwrap().left(),
        trigger.left() + px(9.)
    );
    assert_eq!(view.debug_bounds("text-size-and-color"), Some(formatting));

    view.simulate_keystrokes("t i m e s");
    view.update(|w, cx| {
        let e = editor.read(cx);
        assert_eq!(e.tool, Tool::EditText);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Missing text draft");
        };
        let search = draft.inspector.search.read(cx);
        assert!(search.has_selection_focus(w, cx));
        assert_eq!(search.value().as_str(), "times");
    });

    view.simulate_keystrokes("escape");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("font-catalog").is_none());
    view.update(|_, cx| {
        let Some(Draft::Text(draft)) = editor.read(cx).content.draft.as_ref() else {
            panic!("Escape canceled the text draft");
        };
        assert!(draft.inspector.open_panel != InspectorPanel::FontPicker);
    });

    view.simulate_click(trigger.center(), Default::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("font-catalog").is_some());
    view.simulate_click(
        point(trigger.center().x, trigger.top() - px(3.)),
        Default::default(),
    );
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("font-catalog").is_none());

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.toggle_text_colors(w, cx);
            assert!(matches!(&e.content.draft, Some(Draft::Text(d)) if d.inspector.open_panel == InspectorPanel::Colors));
        });
        w.draw(cx).clear(cx);
    });
    let trigger = view.debug_bounds("content-font").unwrap();
    view.simulate_click(trigger.center(), Default::default());
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert!(matches!(&e.content.draft, Some(Draft::Text(d)) if d.inspector.open_panel == InspectorPanel::FontPicker));
    });
    assert!(view.debug_bounds("font-standard-0").is_none());
    let times = view.debug_bounds("font-standard-1").expect("Times option");
    view.simulate_click(times.center(), Default::default());
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("font-catalog").is_none());
    view.update(|w, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Choosing a font closed the text draft");
        };
        assert_eq!(
            draft.style.family.map(|family| family.0),
            Some(FontFamily::Times)
        );
        let canvas = e.focus.clone();
        w.focus(&canvas, cx);
        w.draw(cx).clear(cx);
    });

    view.simulate_keystrokes("h");
    view.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Pan));
}

#[gpui::test]
fn filtered_font_preserves_focus_selection_and_one_undo(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let (editor, mut view) = formatting_view(cx, false);
    let depth = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.content.fonts = InstalledCatalog::Ready(vec![]);
            let Some(Draft::Text(draft)) = e.content.draft.as_mut() else {
                panic!()
            };
            draft.inspector.page_catalog = PageCatalog::Ready(vec![]);
            draft.input.update(cx, |input, cx| {
                input.set_selected_range_with_direction(0..5, false, cx)
            });
            e.doc().unwrap().undo_depth()
        })
    });
    let trigger = view.debug_bounds("content-font").unwrap();
    view.simulate_click(trigger.center(), Default::default());
    view.simulate_keystrokes("t i m e s");
    view.update(|w, cx| w.draw(cx).clear(cx));
    assert!(view.debug_bounds("font-standard-0").is_none());
    let option = view.debug_bounds("font-standard-1").unwrap();
    view.simulate_click(option.center(), Default::default());
    view.run_until_parked();
    view.update(|w, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!()
        };
        assert!(draft.inspector.open_panel != InspectorPanel::FontPicker);
        assert!(draft.input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(draft.input.read(cx).selected_range(), 0..5);
        assert_eq!(draft.style.ranges[0].family.unwrap().0, FontFamily::Times);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
    });
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!()
        };
        assert_eq!(draft.input.read(cx).selected_range(), 0..5);
        assert!(draft.style.ranges.is_empty());
        assert_eq!(e.doc().unwrap().undo_depth(), depth);
    });
}

#[gpui::test]
fn late_page_fonts_cannot_replace_the_current_draft_catalog(cx: &mut TestAppContext) {
    let (editor, mut view) = formatting_view(cx, false);
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let Some(Draft::Text(old)) = e.content.draft.as_mut() else {
                panic!()
            };
            old.inspector.page_catalog = PageCatalog::Scanning(Vec::new());
            let previous = old.input.entity_id();
            let block = old.source.clone();
            let page = e.doc().unwrap().info.pages[0].clone();
            let depth = e.doc().unwrap().undo_depth();
            e.content.clear();
            e.make_draft(Some(0), block, &page, w, cx);
            let Some(Draft::Text(current)) = e.content.draft.as_mut() else {
                panic!()
            };
            let id = current.input.entity_id();
            assert_ne!(id, previous);
            current.inspector.page_catalog = PageCatalog::Scanning(Vec::new());
            let style = current.style.clone();
            let text = current.input.read(cx).value().to_string();
            let selection = current.input.read(cx).selected_range();
            let stale = || vec![("F1".into(), "Old".into())];
            e.receive_page_fonts(previous, stale(), cx);
            let Some(Draft::Text(current)) = e.content.draft.as_ref() else {
                panic!()
            };
            assert!(current.inspector.page_catalog.scanning() && current.inspector.page_catalog.fonts().is_empty());
            let fresh = vec![("F2".into(), "Current".into())];
            e.receive_page_fonts(id, fresh.clone(), cx);
            e.receive_page_fonts(previous, stale(), cx);
            let Some(Draft::Text(current)) = e.content.draft.as_ref() else {
                panic!()
            };
            assert_eq!(current.input.entity_id(), id);
            assert!(!current.inspector.page_catalog.scanning());
            assert_eq!(current.inspector.page_catalog.fonts(), fresh.as_slice());
            assert_eq!(current.style, style);
            assert_eq!(current.input.read(cx).value().as_str(), text);
            assert_eq!(current.input.read(cx).selected_range(), selection);
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
        });
    });
}

#[gpui::test]
fn typing_a_format_value_creates_one_history_step_on_return(cx: &mut TestAppContext) {
    let (editor, mut view) = formatting_view(cx, false);
    let depth = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Missing paragraph")
            };
            let size = draft.inspector.size.clone();
            size.update(cx, |value, cx| {
                value.focus(w, cx);
                value.replace_all("1", w, cx);
                value.replace_all("18", w, cx);
            });
            e.doc().unwrap().undo_depth()
        })
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    view.run_until_parked();
    view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth));
    for (key, expected) in [("up", "19"), ("up", "20"), ("down", "19")] {
        view.simulate_keystrokes(key);
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Missing paragraph")
            };
            assert_eq!(draft.inspector.size.read(cx).value().as_str(), expected);
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
        });
    }
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        assert_eq!(e.doc().unwrap().text_blocks(0)[0].size, 19.);
    });
}

#[cfg(debug_assertions)]
#[gpui::test]
fn overlapping_formatting_waits_for_explicit_apply(cx: &mut TestAppContext) {
    let (editor, mut view) = formatting_view(cx, true);
    let depth = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let depth = e.doc().unwrap().undo_depth();
            e.change_format(FormatChange::Size(42.), None, w, cx);
            e.dispatch(Command::Mode(Tool::Pan), w, cx);
            depth
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Blocked draft vanished")
        };
        assert_eq!(e.tool, Tool::EditText);
        assert!(e.notices.toast().is_none());
        assert_eq!(e.doc().unwrap().undo_depth(), depth);
        assert!(e.text_overlaps(draft), "{:?}", draft.preview.error());
    });
    assert!(view.debug_bounds("apply-content-draft").is_none());
    let apply = view
        .debug_bounds("apply-overlapping-text-draft")
        .expect("Apply with overlap");
    assert_eq!(apply.size.height, px(32.));
    view.simulate_click(apply.center(), Default::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        assert!(matches!(e.content.draft, Some(Draft::Text(_))));
    });
}

#[gpui::test]
fn save_resumes_after_confirming_overlapping_text(cx: &mut TestAppContext) {
    use crate::{Form, document};

    let (editor, mut view) = formatting_view(cx, true);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Overlapping text.pdf");
    view.simulate_resize(size(px(580.), px(740.)));
    let original_bytes = view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let id = e.id().unwrap();
            document::save(&mut e.workspace.primary.session, id, &path).unwrap();
            assert!(!e.compact_drawers.inspector());
            e.change_format(FormatChange::Size(42.), None, w, cx);
            e.dispatch(Command::Save(false), w, cx);
            assert!(e.dialog.is_none());
            assert!(e.content.continuation.command().is_some());
            std::fs::read(&path).unwrap()
        })
    });
    view.run_until_parked();
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::SaveOverlap { .. })
            ));
            e.dispatch(Command::Dismiss, w, cx);
            assert!(e.dialog.is_none());
            assert!(e.content.is_editing());
            assert_eq!(e.doc().unwrap().text_blocks(0)[0].size, 14.);
        })
    });
    assert_eq!(std::fs::read(&path).unwrap(), original_bytes);

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Save(false), w, cx);
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::SaveOverlap { .. })
            ));
            e.dispatch(Command::Accept, w, cx);
            assert!(e.dialog.is_none());
            assert!(!e.doc().unwrap().dirty);
        })
    });
    let mut saved = document::session();
    let bytes = std::sync::Arc::new(std::fs::read(&path).unwrap());
    let id = saved
        .open("Overlapping text.pdf", None, bytes, None)
        .unwrap();
    assert_eq!(saved.get(id).unwrap().text_blocks(0)[0].size, 42.);
}

#[cfg(debug_assertions)]
#[gpui::test]
fn overlapping_text_drag_waits_for_confirmation_and_keeps_the_selection(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point};

    let (editor, mut view) = formatting_view(cx, true);
    let (start, end, depth) = view.update(|w, cx| {
        editor.update(cx, |e, cx| e.set_text_mode(super::TextMode::Drag, w, cx));
        w.draw(cx).clear(cx);
        let e = editor.read(cx);
        let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
            panic!("Missing text selection");
        };
        let [x, y] = draft.area.center;
        let start =
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale));
        let end = start + point(px(135. * e.scale), px(0.));
        (start, end, e.doc().unwrap().undo_depth())
    });
    let modifiers = Default::default();
    view.simulate_mouse_down(start, MouseButton::Left, modifiers);
    view.simulate_mouse_move(end, MouseButton::Left, modifiers);
    view.simulate_mouse_up(end, MouseButton::Left, modifiers);
    view.run_until_parked();
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth);
    });
    let apply = view.debug_bounds("apply-overlapping-text-draft").unwrap();
    assert_eq!(apply.size.height, px(32.));
    assert!(view.debug_bounds("apply-content-draft").is_none());
    assert!(view.debug_bounds("cancel-content-draft").is_none());
    view.simulate_click(apply.center(), modifiers);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
        assert!(e.clean_text_format(cx));
    });
}

#[test]
fn an_original_font_selection_can_carve_out_a_global_override() {
    let mut style = BlockStyle {
        resource: Some("F3".into()),
        ..Default::default()
    };
    set_typeface(
        &mut style,
        4..7,
        9,
        (FontFamily::Helvetica, false, false),
        FontChoice::Original,
        (false, false),
    );
    assert_eq!(style.resource, None);
    assert_eq!(
        style
            .ranges
            .iter()
            .map(|s| (s.range.clone(), s.resource.as_deref()))
            .collect::<Vec<_>>(),
        vec![(0..4, Some("F3")), (7..9, Some("F3"))],
    );
    assert_eq!(color_number(hex_color("#369").unwrap()), 0x336699);
    assert_eq!(color_number(hex_color(" 14AE52 ").unwrap()), 0x14ae52);
    assert_eq!(hex_color("#FFFF"), None);
}

#[test]
fn installed_font_discovery_runs_once_and_accepts_only_the_active_scan() {
    let mut catalog = InstalledCatalog::default();
    let request = catalog.begin().unwrap();
    assert!(catalog.begin().is_none());
    assert!(catalog.fonts().is_none());

    let mut replacement = InstalledCatalog::default();
    let active = replacement.begin().unwrap();
    assert!(!replacement.finish(&request, Vec::new()));
    assert!(replacement.fonts().is_none());
    assert!(replacement.finish(&active, Vec::new()));
    assert_eq!(replacement.fonts().unwrap().len(), 0);
    assert!(!replacement.finish(&active, Vec::new()));
    assert!(replacement.begin().is_none());
}
