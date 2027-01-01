use super::{OutputKind, Rule, Snapshot, SplitMode, SplitPlan};
use crate::{Command, Editor, Form, Preferences, Root, document};
use anyhow::Result;
use gpui::{AppContext as _, Modifiers, px, size};
use std::sync::Arc;

#[gpui::test]
fn dividers_toggle_and_save_exact_ranges(cx: &mut gpui::TestAppContext) {
    use gpui::VisualTestContext;
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut prefs = Preferences {
        follow_system: false,
        ..Preferences::default()
    };
    let format = Some(crate::FileFormat::Pdf);
    let mut palettes = prefs.palettes(format);
    palettes.light.accent = 0x7b3bb5;
    prefs.set_palettes(format, palettes);
    let divider_color = palettes.light.colors(false).primary.into();
    let mut editor = None;
    let window = cx.open_window(size(px(650.), px(600.)), |w, cx| {
        let entity = cx.new(|cx| {
            let mut editor = Editor::new(vec![], prefs, w, cx);
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 4)
                .unwrap();
            let id = editor
                .workspace
                .primary
                .session
                .open_new("Source.pdf", bytes)
                .unwrap();
            editor.switch(Some(id), cx);
            editor
        });
        editor = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let folder = tempfile::tempdir().unwrap();
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| editor.dispatch(Command::Grid, w, cx));
    });
    view.update(|w, cx| w.draw(cx).clear(cx));
    let split = view.debug_bounds("g-split").unwrap().center();
    view.simulate_click(split, Modifiers::default());
    let count = view.update(|w, cx| {
        let editor = editor.read(cx);
        assert!(matches!(editor.canvas_mode, crate::CanvasMode::Splitting(_)));
        let count = editor.split_setup().unwrap().count.clone();
        count.update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        w.draw(cx).clear(cx);
        count
    });
    view.simulate_keystrokes("backspace 2 a s d f");
    view.update(|_, cx| {
        assert_eq!(count.read(cx).value().as_ref(), "2");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("2\t3".into()));
    });
    view.dispatch_action(gpui_component::input::Paste);
    view.update(|_, cx| assert_eq!(count.read(cx).value().as_ref(), "2"));
    view.simulate_keystrokes("backspace");
    view.update(|_, cx| assert!(count.read(cx).value().is_empty()));

    let dropdown = view.debug_bounds("split-rule").unwrap().center();
    view.simulate_click(dropdown, Modifiers::default());
    view.update(|_, cx| assert!(gpui_base::GlobalState::is_in_deferred_context(cx)));
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        assert!(!gpui_base::GlobalState::is_in_deferred_context(cx));
        assert!(editor.read(cx).split_setup().unwrap().mode(cx) == SplitMode::Count);
    });
    view.simulate_click(dropdown, Modifiers::default());
    view.simulate_keystrokes("down");
    // Measure the popup after the opening animation has settled.
    view.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    crate::ui::test_support::assert_menu_contours(&mut view);
    let row = view.debug_bounds("menu-highlight").unwrap();
    assert_eq!(row.size.height, ::ui::choice::ROW_HEIGHT);
    let menu = view.debug_bounds("menu-panel").unwrap();
    let trigger = view.debug_bounds("split-rule").unwrap();
    assert_eq!(menu.left(), trigger.left());
    assert_eq!(menu.right(), trigger.right());
    let gap = (menu.top() - trigger.bottom()).max(trigger.top() - menu.bottom());
    assert_eq!(gap, ::ui::choice::OFFSET);
    view.simulate_keystrokes("down down enter");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let setup = editor.split_setup_mut().unwrap();
            assert!(setup.mode(cx) == SplitMode::Dividers);
            setup.folder = Some(folder.path().to_path_buf());
            cx.notify();
        });
        w.draw(cx).clear(cx);
    });
    let divider = view.debug_bounds("split-divider-2").unwrap().center();
    view.simulate_click(divider, Modifiers::default());
    view.update(|w, cx| {
        let setup = editor.read(cx).split_setup().unwrap();
        assert_eq!(setup.ranges.read(cx).value().as_ref(), "1-2, 3-4");
        w.draw(cx).clear(cx);
        let scale = w.scale_factor();
        assert!(w.rendered_scene().quads.iter().any(|quad| {
            quad.bounds.contains(&divider.scale(scale))
                && quad.bounds.size == size(px(2.), px(112.)).scale(scale)
                && quad.background.as_solid() == Some(divider_color)
        }));
    });
    view.simulate_keystrokes("space backspace");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let setup = editor.split_setup().unwrap();
        assert!(setup.cuts(cx).unwrap().is_empty());
        assert_eq!(editor.count(), 4);
    });
    view.simulate_click(divider, Modifiers::default());
    let next = view.debug_bounds("split-continue").unwrap().center();
    view.simulate_click(next, Modifiers::default());
    view.update(|w, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().unwrap().form,
            Form::Output(_)
        ));
        w.draw(cx).clear(cx);
    });
    let save = view.debug_bounds("accept").unwrap().center();
    view.simulate_click(save, Modifiers::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.dialog.is_none() && editor.split_setup().is_none());
        assert!(matches!(editor.canvas_mode, crate::CanvasMode::Organizing));
        assert_eq!(editor.doc().unwrap().name, "Source.pdf");
        assert_eq!(editor.count(), 4);
    });
    for file in ["Source 1–2.pdf", "Source 3–4.pdf"] {
        let bytes = Arc::new(std::fs::read(folder.path().join(file)).unwrap());
        assert_eq!(document::session().page_count_of(file, &bytes).unwrap(), 2);
    }
}

#[test]
fn batch_uses_each_source_name_and_preflights_collisions() -> Result<()> {
    let input = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let second = input.path().join("Second.pdf");
    let mut session = document::session();
    let bytes = session.create_blank(612., 792., 2)?;
    std::fs::write(&second, &*bytes)?;
    let id = session.open_new("First.pdf", bytes)?;
    let snapshot = || Snapshot::capture(&session, session.get(id).unwrap(), OutputKind::Split);
    let plan = SplitPlan {
        source: "First.pdf".into(),
        rule: Rule::Count(1),
        sources: vec![second],
    };
    assert!(
        plan.clone()
            .run(snapshot()?, out.path(), "Part {part}", vec![], || Ok(()))
            .is_err()
    );
    assert_eq!(out.path().read_dir()?.count(), 0);
    plan.run(snapshot()?, out.path(), "{name} {part}", vec![], || Ok(()))?;
    for file in ["First 1.pdf", "First 2.pdf", "Second 1.pdf", "Second 2.pdf"] {
        let bytes = Arc::new(std::fs::read(out.path().join(file))?);
        assert_eq!(session.page_count_of(file, &bytes)?, 1);
    }
    Ok(())
}

#[test]
fn split_sources_picker_rejects_a_completion_from_an_older_prompt() {
    let mut picker = super::SourcesPicker::Idle;
    let first = picker.begin().unwrap();
    assert!(picker.begin().is_none());
    assert!(picker.finish(&first));
    let second = picker.begin().unwrap();
    assert!(!picker.finish(&first));
    assert!(picker.begin().is_none());
    assert!(picker.finish(&second));
    assert!(!picker.finish(&second));
}
