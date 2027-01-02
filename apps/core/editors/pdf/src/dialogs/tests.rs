use super::{Command, Editor, Form, Preferences, Root};
use crate::ui::Colors;
use gpui::{
    AppContext as _, ClipboardItem, Hsla, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::input::Paste;

#[gpui::test]
fn workbook_plus_and_minus_shortcuts_edit_cells_instead_of_zooming(cx: &mut TestAppContext) {
    use crate::FileFormat;
    cx.update(|cx| {
        crate::menus::install(cx, Default::default());
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1000.), px(680.)), |w, cx| {
        let prefs = Preferences { startup: crate::preferences::Startup::Home, ..Default::default() };
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| editor.update(cx, |editor, cx| {
        editor.dispatch(Command::New(FileFormat::Sheets), w, cx);
    }));
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    draw(&mut view);
    let before = view.debug_bounds("sheet-cell-A1").unwrap();
    view.simulate_click(before.center(), gpui::Modifiers::default());
    draw(&mut view);
    let keys: &[&str] = if cfg!(target_os = "macos") {
        &["cmd-+", "cmd--", "cmd-="]
    } else {
        &["ctrl-+", "ctrl--"]
    };
    for key in keys {
        view.simulate_keystrokes(key);
        draw(&mut view);
        assert!(view.debug_bounds("sheets-shift-cells").is_some(), "{key}");
        assert_eq!(view.debug_bounds("sheet-cell-A1"), Some(before), "{key}");
        view.simulate_keystrokes("escape");
        draw(&mut view);
    }
    view.dispatch_action(crate::ZoomIn);
    draw(&mut view);
    assert!(view.debug_bounds("sheet-cell-A1").unwrap().size.width > before.size.width);
}

#[test]
fn tool_menus_preserve_order_labels_icons_and_commands() {
    use crate::{Panel, Pick, Tool, panels, review::RECTANGLE_TOOLTIP};
    // Capture command identity independently of menu construction. A picker
    // and a mode switch may have similar labels but different side effects.
    let describe = |(icon, label, cmd): panels::Item| {
        let action = match cmd {
            Command::Mode(tool) => {
                assert_eq!(icon, tool.icon());
                format!("{tool:?}")
            }
            Command::Ask(Form::Print) => "Print".into(),
            Command::Pick(Pick::Image) => "PickImage".into(),
            Command::TogglePanel(Panel::Studio) => "Studio".into(),
            Command::TogglePanel(Panel::Tools) => "Tools".into(),
            Command::TogglePanel(Panel::Comments) => "Comments".into(),
            Command::Grid => "Grid".into(),
            Command::Undo => "Undo".into(),
            Command::Redo => "Redo".into(),
            _ => panic!("Unexpected action for {label}"),
        };
        (icon, label, action)
    };
    let check = |form, expected: &[(&str, &str, &str)]| {
        let rows = super::menu_items(&form, true, false, "");
        assert_eq!(rows.len(), expected.len());
        for ((icon, label, action), &expected) in rows.into_iter().map(describe).zip(expected) {
            assert_eq!((icon, label, action.as_str()), expected);
        }
    };
    check(
        Form::CompactTools,
        &[
            ("mouse-pointer-2", "Select", "Select"),
            ("hand", "Pan", "Pan"),
            ("printer", "Print", "Print"),
            ("move", "Move components  G", "Move"),
            ("type", "Add text", "Text"),
            ("highlighter", "Highlight", "Highlight"),
            ("underline", "Underline", "Underline"),
            ("pencil", "Draw", "Pen"),
            ("rectangle-tool", RECTANGLE_TOOLTIP, "Box"),
            ("sticky-note", "Add note", "Note"),
            ("signature", "Draw signature", "Sign"),
            ("file-pen-line", "Edit existing text", "EditText"),
            ("image-plus", "Add image", "PickImage"),
            ("qr-code", "QR code", "QrCode"),
            ("maximize-2", "Move or resize artwork", "EditImage"),
            ("clipboard-list", "Form Studio", "Studio"),
            ("layout-grid", "Organize pages", "Grid"),
            ("undo-2", "Undo", "Undo"),
            ("redo-2", "Redo", "Redo"),
            ("message-square", "Comments", "Comments"),
            ("wrench", "All tools", "Tools"),
        ],
    );
    check(
        Form::More,
        &[
            ("underline", "Underline    U", "Underline"),
            ("rectangle-tool", RECTANGLE_TOOLTIP, "Box"),
            ("signature", "Draw signature    S", "Sign"),
            ("file-pen-line", "Edit existing text", "EditText"),
            ("image-plus", "Add image", "PickImage"),
            ("qr-code", "QR code", "QrCode"),
            ("maximize-2", "Move or resize artwork", "EditImage"),
            ("clipboard-list", "Form Studio", "Studio"),
            ("layout-grid", "Organize pages", "Grid"),
            ("printer", "Print", "Print"),
        ],
    );
    let modes = panels::commands(true)
        .into_iter()
        .filter_map(|(icon, label, cmd)| {
            let Command::Mode(tool) = cmd else {
                return None;
            };
            assert_eq!(icon, tool.icon());
            Some((tool, label))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        modes,
        [
            (Tool::Text, "Add text"),
            (Tool::Highlight, "Highlight"),
            (Tool::Underline, "Underline"),
            (Tool::Pen, "Draw"),
            (Tool::Box, RECTANGLE_TOOLTIP),
            (Tool::Sign, "Draw signature · ink only"),
            (Tool::Note, "Add sticky note"),
            (Tool::EditText, "Edit existing text"),
            (Tool::EditImage, "Move or resize artwork"),
            (Tool::Move, "Move components"),
            (Tool::QrCode, "QR code")
        ]
    );
}

#[test]
fn convert_offers_both_exports_directly_in_tools_and_search() {
    let groups = crate::panels::tools();
    let (_, _, convert) = groups.iter().find(|(name, ..)| *name == "Convert").unwrap();
    assert!(matches!(
        convert.as_slice(),
        [
            (_, "Pages as images", Command::Images),
            (_, "Plain text", Command::Text)
        ]
    ));
    for query in ["convert", "export pdf"] {
        let results = super::matching_tools(true, false, query);
        assert!(matches!(
            results.as_slice(),
            [(_, _, Command::Images), (_, _, Command::Text)]
        ));
    }
}

#[test]
fn common_tool_names_find_the_intended_command() {
    use crate::Pick;
    let first = |query| super::matching_tools(true, false, query).remove(0).2;
    assert!(matches!(first("add image"), Command::Pick(Pick::Image)));
    assert!(matches!(
        first("insert picture"),
        Command::Pick(Pick::Image)
    ));
    assert!(matches!(
        first("edit qr"),
        Command::Mode(crate::Tool::QrCode)
    ));
    assert!(matches!(first("MERGE"), Command::Pick(Pick::Combine)));
    assert!(matches!(first("reorder pages"), Command::Grid));
    assert!(matches!(first("pencil"), Command::Mode(crate::Tool::Pen)));
    assert!(matches!(
        first("marker"),
        Command::Mode(crate::Tool::Highlight)
    ));
    assert!(matches!(first("search document"), Command::Search));
    assert!(matches!(first("ocr"), Command::RecognizePage));
    assert!(matches!(first("redaction audit"), Command::AuditRedactions));
    assert!(matches!(
        super::matching_tools(false, true, "combine word revisions")
            .remove(0)
            .2,
        Command::CompareWord { combine: true }
    ));
    assert!(super::matching_tools(false, false, "marker").is_empty());
    assert!(matches!(
        super::matching_tools(false, true, "math formula")
            .remove(0)
            .2,
        Command::Word(crate::word::Action::InsertEquation)
    ));
    assert!(matches!(
        super::matching_tools(false, true, "checkbox").remove(0).2,
        Command::Word(crate::word::Action::InsertCheckBox)
    ));
    assert!(matches!(
        super::matching_tools(false, true, "table").remove(0).2,
        Command::Word(crate::word::Action::Panel(crate::word::DocsPanel::Table))
    ));
}

#[gpui::test]
fn command_palette_runs_tools_for_the_active_editor(cx: &mut TestAppContext) {
    use crate::{FileFormat, commands::Command::Ask};
    use gpui::Modifiers;
    use skaf_sheets::{OfficeCommand, SheetTool};

    cx.update(|cx| {
        ::ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1200.), px(780.)), |w, cx| {
        let prefs = Preferences {
            startup: crate::preferences::Startup::Home,
            ..Default::default()
        };
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| {
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
    };
    let send = |view: &mut VisualTestContext, command| {
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(command, w, cx)));
        draw(view);
    };
    let click = |view: &mut VisualTestContext, id| {
        let bounds = view.debug_bounds(id).unwrap();
        view.simulate_click(bounds.center(), Modifiers::default());
        draw(view);
    };
    let lookup = |view: &mut VisualTestContext, query: &str| {
        send(view, Ask(Form::Commands));
        view.update(|w, cx| {
            let dialog = editor.read(cx).dialog.as_ref().unwrap();
            let input = dialog.input.clone().unwrap();
            input.update(cx, |input, cx| input.set_value(query, w, cx));
        });
        draw(view);
    };

    send(&mut view, Command::New(FileFormat::Sheets));
    lookup(&mut view, "autosum");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(editor.menu_item_unavailable_reason(&Command::Sheet(SheetTool::AutoSum), cx).is_some());
    });
    send(&mut view, Command::Dismiss);
    click(&mut view, "sheet-cell-A1");
    view.simulate_keystrokes("4 2 enter");
    draw(&mut view);
    click(&mut view, "sheet-cell-A2");
    lookup(&mut view, "auto sum");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(matches!(
            editor.editor_menu_items(&Form::Commands, "auto sum", cx).as_slice(),
            [(_, "AutoSum", Command::Sheet(SheetTool::AutoSum))]
        ));
        assert!(editor.menu_item_enabled(&Command::Sheet(SheetTool::AutoSum), cx));
    });
    view.simulate_keystrokes("enter");
    draw(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| editor.office_command(OfficeCommand::Copy, w, cx));
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("42")
        );
    });

    click(&mut view, "sheet-cell-A1");
    view.simulate_keystrokes("shift-right");
    draw(&mut view);
    lookup(&mut view, "merge and center");
    click(&mut view, "run-0");
    view.update(|_, cx| {
        let editor = editor.read(cx);
        assert!(matches!(
            editor.editor_menu_items(&Form::Commands, "unmerge", cx).as_slice(),
            [(_, "Unmerge Cells", Command::Sheet(SheetTool::UnmergeCells))]
        ));
    });

    send(&mut view, Command::New(FileFormat::Docs));
    view.update(|_, cx| {
        assert!(
            editor.read(cx).editor_menu_items(&Form::Commands, "autosum", cx).is_empty()
        );
    });
    lookup(&mut view, "table");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert!(view.debug_bounds("word-table-size-1-1").is_some());
}

fn backdrop_opacity(w: &gpui::Window) -> f32 {
    w.rendered_scene()
        .quads
        .iter()
        .filter(|q| q.bounds.size == w.viewport_size().scale(w.scale_factor()))
        .filter_map(|q| q.background.as_solid())
        .find(|color| color.l == 0. && color.a < 1.)
        .map_or(0., |color| color.a)
}

#[gpui::test]
fn dialog_fade_is_continuous_when_interrupted(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(false);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
        let prefs = Preferences {
            startup: crate::preferences::Startup::Home,
            ..Default::default()
        };
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let mut frame = |ms, command: Option<Command>| {
        view.executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        view.update(|w, cx| {
            if let Some(command) = command {
                editor.update(cx, |e, cx| {
                    if e.dialog.as_ref().is_some_and(|d| d.form.is_menu()) {
                        e.run_command(command, w, cx);
                    } else {
                        e.dispatch(command, w, cx);
                    }
                });
            }
            w.draw(cx).clear(cx);
            backdrop_opacity(w)
        })
    };
    assert_eq!(frame(0, Some(Command::New(crate::FileFormat::Pdf))), 0.);
    let entering = frame(48, None);
    assert!(entering > 0.);
    assert_eq!(frame(0, Some(Command::Dismiss)), entering);
    let exiting = frame(36, None);
    assert!(exiting > 0. && exiting < entering);
    assert_eq!(frame(0, Some(Command::Ask(Form::Commands))), exiting);
    let open = frame(195, None);
    assert!(open > entering);
    assert_eq!(frame(0, Some(Command::Home)), open);
    let closing = frame(60, None);
    assert!(closing > 0. && closing < open);
    assert_eq!(frame(65, None), 0.);
}

#[test]
fn dialogs_dim_the_workspace_without_a_snapshot() -> anyhow::Result<()> {
    let capture = std::env::var("SKAF_TEST_GPU").as_deref() == Ok("1");
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        std::sync::Arc::new(::ui::SolarIcons),
        move || {
            if capture {
                gpui_platform::current_headless_renderer()
            } else {
                Ok(None)
            }
        },
    );
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
        let prefs = Preferences {
            startup: crate::preferences::Startup::New,
            ..Default::default()
        };
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        editor = Some(view.clone());
        cx.new(|cx| Root::new(view, w, cx))
    })?;
    let editor = editor.unwrap();
    let draw = |cx: &mut gpui::HeadlessAppContext, command: Option<Command>| {
        cx.update_window(window.into(), |_, w, cx| {
            if let Some(command) = command {
                editor.update(cx, |e, cx| {
                    if e.dialog.as_ref().is_some_and(|d| d.form.is_menu()) {
                        e.run_command(command, w, cx);
                    } else {
                        e.dispatch(command, w, cx);
                    }
                });
            }
            w.draw(cx).clear(cx);
            let viewport = w.viewport_size().scale(w.scale_factor());
            assert!(
                !w.rendered_scene()
                    .polychrome_sprites
                    .iter()
                    .any(|sprite| sprite.bounds.size == viewport)
            );
            editor.read(cx).dialog.is_some()
        })
    };
    assert!(draw(&mut cx, None)?);
    assert!(!draw(&mut cx, Some(Command::Dismiss))?);
    assert!(draw(&mut cx, Some(Command::Ask(Form::Commands)))?);
    let settings = Form::Settings(super::SettingsSection::General);
    assert!(draw(&mut cx, Some(Command::Ask(settings)))?);

    let focus = cx.update_window(window.into(), |_, w, cx| w.focused(cx))?;
    for resized in [size(px(650.), px(850.)), size(px(1100.), px(600.))] {
        cx.update_window(window.into(), |_, w, _| {
            w.set_bounds(gpui::Bounds::new(w.bounds().origin, resized), None);
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| {
            assert_eq!(w.viewport_size(), resized);
            w.simulate_next_frame(cx);
        })?;
        assert!(draw(&mut cx, None)?);
        cx.update_window(window.into(), |_, w, cx| {
            assert_eq!(w.focused(cx), focus);
        })?;
    }

    assert!(!draw(&mut cx, Some(Command::Dismiss))?);
    cx.update(|cx| cx.set_reduce_motion(false));
    assert!(draw(&mut cx, Some(Command::Ask(Form::Commands)))?);
    // Inspect the scene on every platform. Also check actual composited pixels
    // when running with a graphics device.
    let sample = |cx: &mut gpui::HeadlessAppContext| -> anyhow::Result<_> {
        let opacity = cx.update_window(window.into(), |_, w, _| backdrop_opacity(w))?;
        let brightness = capture
            .then(|| {
                cx.capture_screenshot(window.into())
                    .map(|image| image.get_pixel(16, 300)[0])
            })
            .transpose()?;
        Ok((opacity, brightness))
    };
    let (start, first) = sample(&mut cx)?;
    cx.advance_clock(std::time::Duration::from_millis(48));
    assert!(draw(&mut cx, None)?);
    let (middle, second) = sample(&mut cx)?;
    cx.advance_clock(std::time::Duration::from_millis(147));
    assert!(draw(&mut cx, None)?);
    let (end, third) = sample(&mut cx)?;
    assert!(start < middle && middle < end, "{start} → {middle} → {end}");
    if let (Some(a), Some(b), Some(c)) = (first, second, third) {
        assert!(a > b && b > c, "{a} → {b} → {c}");
    }
    Ok(())
}

#[gpui::test]
fn backdrop_click_dismisses_only_dialogs_with_a_close_button(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(400.), px(850.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let outside = point(px(6.), px(120.));
    for form in [
        Form::Commands,
        Form::Documents,
        Form::More,
        Form::CompactTools,
        Form::Error("Failed".into()),
        Form::MissingRecent("missing.pdf".into()),
        Form::Settings(super::SettingsSection::General),
    ] {
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.show(form, w, cx));
            w.draw(cx).clear(cx);
        });
        assert!(
            view.debug_bounds("dismiss").is_some() || view.debug_bounds("close-settings").is_some()
        );
        let backdrop = view.debug_bounds("dialog-backdrop").unwrap();
        assert_eq!(backdrop.size, size(px(400.), px(850.)));
        let card = view.debug_bounds("dialog-card").unwrap();
        view.simulate_click(card.origin + point(px(8.), px(28.)), Default::default());
        view.update(|_, cx| assert!(editor.read(cx).dialog.is_some()));

        view.simulate_click(outside, Default::default());
        view.update(|w, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none());
            assert!(editor.focus.is_focused(w));
        });
    }

    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::New(crate::FileFormat::Pdf), w, cx)
        });
        w.draw(cx).clear(cx);
    });
    assert!(view.debug_bounds("dialog-backdrop").is_some());
    assert!(view.debug_bounds("dismiss").is_none());
    view.simulate_click(outside, Default::default());
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().map(|d| &d.form),
            Some(Form::New(_))
        ))
    });
}

#[gpui::test]
fn search_advances_exactly_one_result_per_return(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let entity = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.update(cx, |e, cx| {
            e.dispatch(Command::Search, w, cx);
            e.find_ui.set_results(
                vec![(0, 0..2, crate::ui::FindExcerpt::new("ab", 0..2)); 5],
                false,
            );
            cx.notify();
        });
        w.draw(cx).clear(cx);
    });
    view.simulate_keystrokes("enter");
    view.update(|_, cx| assert_eq!(entity.read(cx).find_ui.result(), Some(1)));
    view.simulate_keystrokes("shift-enter");
    view.update(|_, cx| assert_eq!(entity.read(cx).find_ui.result(), Some(0)));
}

#[gpui::test]
fn compact_menus_keep_selection_and_respond_to_keyboard(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut entity = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let editor = cx.new(|cx| Editor::with_test_document(w, cx));
        entity = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    let entity = entity.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| {
        entity.update(cx, |editor, cx| {
            editor.dispatch(Command::Grid, w, cx);
            editor.selection = [0, 2].into();
            editor.dispatch(Command::TogglePanel(crate::Panel::Comments), w, cx);
            assert!(editor.grid());
            assert!(editor.organizer.inspector_open);
            assert_eq!(editor.panel, Some(crate::Panel::Comments));
            assert_eq!(editor.selection, [0, 2].into());
            editor.show(Form::More, w, cx);
        });
        w.draw(cx).clear(cx);
    });
    view.simulate_keystrokes("down enter");
    view.update(|_, cx| {
        let editor = entity.read(cx);
        assert!(editor.dialog.is_none());
        assert_eq!(editor.tool, crate::Tool::Box);
    });
}

#[test]
fn save_dialog_groups_page_count_and_file_size() {
    assert_eq!(super::document_details(1, 512), "1 page · 0.5 KB");
    assert_eq!(super::document_details(33, 819), "33 pages · 0.8 KB");
    assert_eq!(super::document_details(2, 1024 * 1024), "2 pages · 1.0 MB");
}

#[test]
fn page_count_requires_digits_and_an_inclusive_range() {
    let parse = |text| Form::New(Default::default()).parse_number(text);
    for text in [
        "",
        "0",
        "1001",
        "5asdf",
        "+1",
        "-2",
        "1.5",
        "1e2",
        "9 2",
        "18446744073709551616",
    ] {
        assert_eq!(
            format!("{:#}", parse(text).unwrap_err()),
            "Enter a whole number from 1 to 1,000."
        );
    }
    assert_eq!(parse("1").unwrap(), 1);
    assert_eq!(parse("1000").unwrap(), 1000);
    assert!(!Form::CommentAuthor.requires_number());
}

#[gpui::test]
fn new_pdf_rejects_mixed_edits_and_shows_errors_only_until_corrected(cx: &mut TestAppContext) {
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
    let input = cx.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::New(crate::FileFormat::Pdf), w, cx);
            editor.dialog.as_ref().unwrap().input.clone().unwrap()
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.simulate_keystrokes("5 a s d f");
    for text in ["1.5", "-8", "2\t3", "5asdf"] {
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
        cx.dispatch_action(Paste);
        assert_eq!(cx.update(|_, cx| input.read(cx).value().to_string()), "5");
    }

    cx.simulate_keystrokes("backspace 0");
    cx.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            w.focus(&editor.dialog.as_ref().unwrap().submit, cx);
            editor.dispatch(Command::Accept, w, cx);
            assert!(editor.dialog.as_ref().unwrap().error.is_some());
        })
    });
    let check = |cx: &mut VisualTestContext, border: bool, ring: bool| {
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            let danger: Hsla = Colors::new(false).danger.into();
            let painted = |width, color| {
                crate::ui::test_support::painted(w).any(|(paint, curves)| {
                    paint.color.as_solid() == Some(color)
                        && super::focus_tests::has_band(
                            &paint,
                            &curves,
                            px(width).scale(w.scale_factor()),
                        )
                })
            };
            assert_eq!(painted(1., danger), border);
            assert_eq!(painted(3., danger.opacity(0.2)), ring);
        })
    };
    check(&mut cx, true, true);
    cx.simulate_keystrokes("tab");
    check(&mut cx, true, false);
    cx.simulate_keystrokes("shift-tab backspace");
    check(&mut cx, true, true);
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("3".into())));
    cx.dispatch_action(Paste);
    check(&mut cx, false, false);
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        assert!(editor.read(cx).dialog.is_none());
        assert_eq!(editor.read(cx).count(), 3);
    });
}
