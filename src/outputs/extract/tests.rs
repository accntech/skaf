use super::{Command, DocId, Editor, Preferences, Root, document, range_text};
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use std::{collections::BTreeSet, sync::Arc};

fn open_organizer(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Editor>, DocId) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let mut source = None;
    let window = cx.open_window(size(px(780.), px(530.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut editor = Editor::new(vec![], Preferences::default(), window, cx);
            if let Some(guide) = editor.active {
                editor.session.close(guide);
                editor.tabs.remove(&guide);
            }
            let bytes = editor.session.create_blank(612., 792., 4).unwrap();
            let id = editor
                .session
                .open("Original.pdf", None, bytes, None)
                .unwrap();
            editor.switch(Some(id), cx);
            editor.dispatch(Command::Grid, window, cx);
            source = Some(id);
            editor
        });
        editor = Some(view.clone());
        Root::new(view, window, cx)
    });
    (
        VisualTestContext::from_window(window.into(), cx),
        editor.unwrap(),
        source.unwrap(),
    )
}

fn click(view: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    view.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = view
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("Missing {selector}"));
    view.simulate_click(bounds.center(), modifiers);
    view.update(|window, cx| window.draw(cx).clear(cx));
}

fn enter_range(view: &mut VisualTestContext, editor: &Entity<Editor>, value: &str) {
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.organizer.range.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        });
    });
    view.simulate_input(value);
    view.run_until_parked();
}

#[gpui::test]
fn organizer_extract_uses_live_selection_and_an_anchored_popover(cx: &mut TestAppContext) {
    let (mut view, editor, source) = open_organizer(cx);
    view.update(|window, cx| window.draw(cx).clear(cx));
    let trigger = view.debug_bounds("page-range-presets").unwrap();
    assert_eq!(trigger.size, size(px(31.), px(30.)));
    click(&mut view, "page-range-presets", Modifiers::default());
    view.simulate_keystrokes("down enter");
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).selection, BTreeSet::from([0, 1, 2, 3]));
    });
    click(&mut view, "grid-page-0", Modifiers::default());
    click(
        &mut view,
        "grid-page-2",
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    view.update(|_, cx| {
        assert_eq!(
            editor.read(cx).organizer.range.read(cx).value().as_str(),
            "1-3"
        );
    });

    let modifiers = if cfg!(target_os = "macos") {
        Modifiers {
            platform: true,
            ..Default::default()
        }
    } else {
        Modifiers {
            control: true,
            ..Default::default()
        }
    };
    click(&mut view, "grid-page-1", modifiers);
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).selection, BTreeSet::from([0, 2]));
    });

    enter_range(&mut view, &editor, "99");
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Delete, window, cx)
        })
    });
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).count(), 4);
        assert!(!editor.read(cx).organizer.selection_valid());
    });
    enter_range(&mut view, &editor, "4, 2");
    click(&mut view, "g-export", Modifiers::default());
    let popover = view
        .debug_bounds("extract-options")
        .expect("options popover");
    assert!(popover.left() >= view.debug_bounds("g-export").unwrap().right());
    assert!(popover.right() <= px(780.));
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.grid);
        assert!(editor.dialog.is_none());
        assert_eq!(editor.selection, BTreeSet::from([1, 3]));
        assert!(!editor.organizer.delete && !editor.organizer.separate);
    });
    view.simulate_keystrokes("escape");
    view.update(|_, cx| {
        assert!(editor.read(cx).grid);
        assert!(!editor.read(cx).organizer.extract_open);
    });
    click(&mut view, "g-export", Modifiers::default());
    click(&mut view, "confirm-extract", Modifiers::default());
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let result = editor.doc().unwrap();
        assert_ne!(result.id, source);
        assert_eq!(result.name, "Original extracted.pdf");
        assert_eq!(result.info.pages.len(), 2);
        assert!(result.dirty && result.path.is_none());
        assert_eq!(editor.session.get(source).unwrap().info.pages.len(), 4);
    });
}

#[gpui::test]
fn separate_extraction_cancels_cleanly_and_removes_pages_only_after_writing(
    cx: &mut TestAppContext,
) {
    let (mut view, editor, source) = open_organizer(cx);
    enter_range(&mut view, &editor, "1, 3");
    for selector in [
        "g-export",
        "extract-delete",
        "extract-separate",
        "confirm-extract",
    ] {
        click(&mut view, selector, Modifiers::default());
    }
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        None
    });
    view.run_until_parked();
    view.update(|_, cx| {
        assert_eq!(editor.read(cx).count(), 4);
        assert!(editor.read(cx).organizer.extract_open);
        assert!(!editor.read(cx).organizer.busy());
    });

    let folder = tempfile::tempdir().unwrap();
    click(&mut view, "confirm-extract", Modifiers::default());
    cx.simulate_path_prompt_response(|_| Some(vec![folder.path().to_path_buf()]));
    view.run_until_parked();
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.active, Some(source));
        assert_eq!(editor.count(), 2);
        assert_eq!(editor.session.docs().len(), 1);
        assert!(editor.doc().unwrap().dirty);
        assert!(editor.doc().unwrap().can_undo().is_some());
        assert!(!editor.organizer.extract_open);
    });
    let mut files = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(files.len(), 2);
    let mut session = document::session();
    for (page, path) in [1, 3].into_iter().zip(files) {
        let name = format!("Original page {page}.pdf");
        assert_eq!(path.file_name().unwrap().to_str(), Some(name.as_str()));
        let bytes = Arc::new(std::fs::read(path).unwrap());
        let id = session.open(name, None, bytes, None).unwrap();
        assert_eq!(session.get(id).unwrap().info.pages.len(), 1);
    }
    view.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.dispatch(Command::Undo, window, cx))
    });
    view.update(|_, cx| assert_eq!(editor.read(cx).count(), 4));
}

#[test]
fn range_text_preserves_gaps_and_compacts_adjacent_pages() {
    assert_eq!(
        range_text([0, 2, 3, 4, 7, 9, 10], |page| page.to_string()),
        "1, 3-5, 8, 10-11"
    );
}
