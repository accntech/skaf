use super::{Colors, Command, Editor, Preferences, Root, Tool};
use crate::{FileFormat, preferences::theme::default_palettes};
use gpui::{
    AppContext as _, Hsla, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    rgb, size,
};
use std::time::Duration;

// Read the button's rendered fill, including GPUI's style overrides.
fn fill(cx: &mut VisualTestContext, id: &'static str) -> Hsla {
    cx.update(|w, cx| w.draw(cx).clear(cx));
    let bounds = cx.debug_bounds(id).unwrap();
    cx.update(|w, _| {
        // A Home action can sit behind a dialog row at the same height.
        // Match the entire face so the underlying button cannot mask the result.
        let expected = bounds.scale(w.scale_factor());
        crate::ui::test_support::painted(w)
            .find(|(q, _)| q.bounds == expected)
            .and_then(|(q, _)| q.color.as_solid())
            .unwrap_or_else(|| panic!("missing {id} fill"))
    })
}

#[gpui::test]
fn selected_snap_and_fit_share_the_same_fill(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(1100.), px(530.)), |w, cx| {
        let mut prefs = Preferences::default();
        prefs.alignment.snap_grid = true;
        let view = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    assert_eq!(fill(&mut view, "canvas-alignment"), fill(&mut view, "fit"));
}

#[gpui::test]
fn view_choices_keep_their_hover_fill_on_mouse_down(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(640.)), |w, cx| {
        let mut prefs = Preferences {
            follow_system: false,
            ..Preferences::default()
        };
        prefs.reading.show_sidebar = true;
        prefs.reading.show_tools = true;
        let view = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let modifiers = Modifiers::default();
    let colors = default_palettes(Some(FileFormat::Pdf)).light.colors(false);
    for (id, expected) in [
        ("width", colors.hover),
        ("Bookmarks", colors.fg.alpha(0.05)),
    ] {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_mouse_move(center, None, modifiers);
        let hovered = fill(&mut view, id);
        assert_eq!(hovered, expected.into(), "hovered {id}");
        view.simulate_mouse_down(center, MouseButton::Left, modifiers);
        assert_eq!(fill(&mut view, id), hovered, "pressed {id}");
        view.simulate_mouse_up(center, MouseButton::Left, modifiers);
    }
    assert_eq!(fill(&mut view, "width"), colors.tint.into());
    view.update(|_, cx| assert!(editor.read(cx).bookmarks));
}

#[gpui::test]
fn toolbar_tool_fill_stays_continuous_through_click(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(530.)), |w, cx| {
        let prefs = Preferences {
            follow_system: false,
            dark: true,
            ..Preferences::default()
        };
        let view = cx.new(|cx| Editor::with_test_document_and_preferences(prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let tool = "Draw signature · editable ink  S";
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;
    let colors = default_palettes(Some(FileFormat::Pdf)).dark.colors(true);
    let hovered = Hsla::from(colors.hover.opacity(0.5));
    let selected = Hsla::from(colors.tint);

    cx.update(|w, cx| w.draw(cx).clear(cx));
    let center = cx.debug_bounds(tool).unwrap().center();
    cx.simulate_mouse_move(center, None, modifiers);
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.background_executor
        .advance_clock(Duration::from_millis(150));
    assert_eq!(fill(&mut cx, tool), hovered);

    cx.simulate_mouse_down(center, button, modifiers);
    assert_eq!(fill(&mut cx, tool), hovered);
    let release_at = center + point(px(1.), px(0.));
    cx.simulate_mouse_move(release_at, button, modifiers);
    assert_eq!(fill(&mut cx, tool), hovered);
    cx.background_executor
        .advance_clock(Duration::from_millis(75));
    assert_eq!(fill(&mut cx, tool), hovered);

    cx.simulate_mouse_up(release_at, button, modifiers);
    assert_eq!(fill(&mut cx, tool), hovered);
    cx.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Sign));
    cx.background_executor
        .advance_clock(Duration::from_millis(75));
    let mid = fill(&mut cx, tool);
    assert!(mid.a > hovered.a && mid.a < selected.a);
    cx.background_executor
        .advance_clock(Duration::from_millis(75));
    assert_eq!(fill(&mut cx, tool), selected);

    cx.simulate_mouse_down(release_at, button, modifiers);
    assert_eq!(fill(&mut cx, tool), selected);
    cx.simulate_mouse_up(release_at, button, modifiers);
    assert_eq!(fill(&mut cx, tool), selected);
}

#[gpui::test]
fn settings_sidebar_fill_stays_continuous_through_click(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let window = cx.open_window(size(px(1040.), px(740.)), |w, cx| {
        let view = cx.new(|cx| {
            let prefs = Preferences {
                follow_system: false,
                dark: true,
                ..Default::default()
            };
            let mut editor = Editor::new(vec![], prefs, w, cx);
            editor.show(
                crate::dialogs::Form::Settings(crate::SettingsSection::General),
                w,
                cx,
            );
            editor
        });
        Root::new(view, w, cx)
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let id = "section-Appearance";
    let modifiers = Modifiers::default();
    let colors = Colors::new(true);
    let hovered = Hsla::from(colors.hover.opacity(0.5));
    let selected = Hsla::from(colors.tint);
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.background_executor
        .advance_clock(Duration::from_millis(250));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    let center = cx.debug_bounds(id).unwrap().center();
    cx.simulate_mouse_move(center, None, modifiers);
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.background_executor
        .advance_clock(Duration::from_millis(150));
    // Select the row, then press it again while it is already selected.
    for expected in [hovered, selected] {
        assert_eq!(fill(&mut cx, id), expected);
        cx.simulate_mouse_down(center, MouseButton::Left, modifiers);
        assert_eq!(fill(&mut cx, id), expected);
        cx.simulate_mouse_up(center, MouseButton::Left, modifiers);
        assert_eq!(fill(&mut cx, id), expected);
        cx.background_executor
            .advance_clock(Duration::from_millis(150));
        assert_eq!(fill(&mut cx, id), selected);
    }
}

#[gpui::test]
fn dialog_buttons_keep_their_variant_on_hover(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    for dark in [false, true] {
        let c = Colors::new(dark);
        let primary = Hsla::from(rgb(if dark { 0xe5e5e5 } else { 0x000000 }));
        cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
        cx.update(|w, cx| {
            editor.update(cx, |s, cx| {
                s.prefs.follow_system = false;
                s.prefs.dark = dark;
                s.apply_appearance(w, cx);
                s.dispatch(Command::New(crate::FileFormat::Pdf), w, cx);
            });
        });
        assert_eq!(fill(&mut cx, "accept"), primary);
        let cancel_idle = fill(&mut cx, "cancel");
        let create = cx.debug_bounds("accept").unwrap().center();
        let cancel = cx.debug_bounds("cancel").unwrap().center();
        cx.update(|_, cx| cx.set_reduce_motion(false));
        cx.simulate_mouse_move(create, None, Modifiers::default());
        fill(&mut cx, "accept");
        cx.background_executor
            .advance_clock(Duration::from_millis(75));
        let mid = fill(&mut cx, "accept");
        assert!(
            mid.a > 0.8 && mid.a < 0.9,
            "expected an in-progress fade, got {mid:?}"
        );
        cx.background_executor
            .advance_clock(Duration::from_millis(80));
        assert_eq!(fill(&mut cx, "accept"), primary.alpha(0.8));
        cx.simulate_mouse_move(cancel, None, Modifiers::default());
        fill(&mut cx, "accept");
        cx.background_executor
            .advance_clock(Duration::from_millis(155));
        assert_eq!(fill(&mut cx, "accept"), primary);
        let cancel_hover = fill(&mut cx, "cancel");
        assert_ne!(cancel_hover, cancel_idle);
        assert_eq!(cancel_hover, Hsla::from(c.controls.hover));
        cx.simulate_mouse_down(cancel, MouseButton::Left, Modifiers::default());
        let pressed = fill(&mut cx, "cancel");
        assert_eq!(pressed, Hsla::from(c.controls.pressed));
        cx.simulate_mouse_up(
            point(px(1.), px(1.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|_, cx| cx.set_reduce_motion(true));
        cx.simulate_mouse_move(create, None, Modifiers::default());
        assert_eq!(fill(&mut cx, "accept"), primary.alpha(0.8));
        assert_eq!(fill(&mut cx, "cancel"), cancel_idle);
        cx.simulate_keystrokes("escape");
    }
}
