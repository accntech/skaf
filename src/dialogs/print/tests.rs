use super::{Command, Editor, Form, Mode, Preferences, Root, Setup, pdf};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};
use std::time::Duration;

fn open(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
        crate::menus::install(cx, Default::default());
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(850.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-p"
    } else {
        "ctrl-p"
    });
    settle(&mut view);
    (view, editor.unwrap())
}

fn setup(editor: &Editor) -> &Setup {
    editor.dialog.as_ref().unwrap().print.as_deref().unwrap()
}

fn draw(view: &mut VisualTestContext) {
    view.update(|w, cx| w.draw(cx).clear(cx));
}

fn settle(view: &mut VisualTestContext) {
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(180));
    view.run_until_parked();
    draw(view);
}

fn click(view: &mut VisualTestContext, id: &'static str) {
    draw(view);
    let center = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("Missing {id}"))
        .center();
    view.simulate_click(center, Default::default());
    draw(view);
}

#[gpui::test]
fn compact_print_scrolls_all_modes_and_keeps_actions_visible(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let settings = view.debug_bounds("print-settings").unwrap();
    let preview = view.debug_bounds("print-preview").unwrap();
    assert!(preview.left() > settings.right());
    for (width, height) in [
        (320., 660.),
        (390., 720.),
        (640., 320.),
        (320., 320.),
        (375., 360.),
        (520., 320.),
    ] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        let card = view.debug_bounds("dialog-card").unwrap();
        let settings = view.debug_bounds("print-settings").unwrap();
        let count = view.debug_bounds("print-count").unwrap();
        let accept = view.debug_bounds("accept").unwrap();
        assert!(
            settings.bottom() <= count.top()
                && (count.bottom() <= accept.top() || count.right() <= accept.left())
        );
        assert!(card.contains(&accept.center()) && accept.bottom() <= px(height));
        assert!(view.debug_bounds("cancel").unwrap().right() < accept.left());
        for label in ["Settings", "Preview", "cancel", "accept"] {
            assert!(view.debug_bounds(label).unwrap().size.height >= px(44.));
        }
        let track = view.debug_bounds("print-views").unwrap();
        let left = view.debug_bounds("Settings").unwrap();
        let right = view.debug_bounds("Preview").unwrap();
        assert_eq!(left.size, right.size);
        assert_eq!(left.right(), right.left());
        assert!(track.left() < left.left() && track.right() > right.right());
        assert!(
            track.right() <= card.right() - px(15.),
            "track {track:?} card {card:?} at {width}"
        );
        click(&mut view, "Preview");
        let preview = view.debug_bounds("print-preview").unwrap();
        assert!(
            preview.size.height > px(36.) && preview.size.width > px(80.),
            "{preview:?}"
        );
        let count = view.debug_bounds("print-count").unwrap();
        let next = view.debug_bounds("print-next").unwrap();
        assert!(next.bottom() <= count.top());
        let paper = view.debug_bounds("print-paper").unwrap();
        assert!(
            paper.size.height >= px(150.) && paper.size.width >= px(150.),
            "{paper:?}"
        );
        if width < 530. && height < 500. {
            let previous = view.debug_bounds("print-prev").unwrap();
            let expand = view.debug_bounds("print-expand").unwrap();
            let cancel = view.debug_bounds("cancel").unwrap();
            let accept = view.debug_bounds("accept").unwrap();
            assert!(previous.right() <= paper.left() && paper.right() <= next.left());
            for button in [previous, next, expand] {
                assert!(button.size.width >= px(44.) && button.size.height >= px(44.));
            }
            assert!(preview.bottom() <= count.top() && count.right() <= cancel.left());
            assert!(expand.right() <= cancel.left() && accept.bottom() <= card.bottom());
            click(&mut view, "print-next");
            settle(&mut view);
            view.update(|_, cx| assert_eq!(setup(editor.read(cx)).index, 1));
            click(&mut view, "print-expand");
            view.update(|_, cx| assert!(setup(editor.read(cx)).expanded));
            view.simulate_keystrokes("escape");
            click(&mut view, "print-prev");
            settle(&mut view);
        }
        click(&mut view, "Settings");
    }
    view.simulate_resize(size(px(320.), px(660.)));
    for (mode, label) in [
        (Mode::Poster, "Poster"),
        (Mode::Multiple, "Multiple"),
        (Mode::Booklet, "Booklet"),
        (Mode::Size, "Size"),
    ] {
        draw(&mut view);
        let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
        let area = view.debug_bounds("print-settings").unwrap();
        let button = view.debug_bounds(label).unwrap();
        scroll.set_offset(gpui::point(
            px(0.),
            scroll.offset().y + area.center().y - button.center().y,
        ));
        draw(&mut view);
        let button = view.debug_bounds(label).unwrap();
        assert!(
            area.contains(&button.center())
                && button.left() >= area.left()
                && button.right() <= area.right()
        );
        click(&mut view, label);
        settle(&mut view);
        view.update(|_, cx| {
            let s = setup(editor.read(cx));
            assert!(s.options.mode == mode);
            assert!(s.image.is_some(), "{:?}", s.problem);
        });
    }
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.scroll_to_bottom();
    click(&mut view, "print-more");
    scroll.scroll_to_bottom();
    draw(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    assert!(area.contains(&view.debug_bounds("as-image").unwrap().center()));
    view.simulate_keystrokes("escape");
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
}

#[gpui::test]
fn compact_print_tabs_support_keyboard_navigation(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(320.), px(660.)));
    click(&mut view, "Settings");
    view.simulate_keystrokes("right enter");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    draw(&mut view);
    view.update(|_, cx| assert!(setup(editor.read(cx)).show_preview));
    view.simulate_keystrokes("left space");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    draw(&mut view);
    view.update(|_, cx| assert!(!setup(editor.read(cx)).show_preview));
}

#[gpui::test]
fn print_range_updates_the_preview_and_saves_the_same_output(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "Range");
    view.update(|_, cx| assert!(!setup(editor.read(cx)).action(cx).1));
    let range = view.update(|_, cx| setup(editor.read(cx)).fields.range.clone());
    for value in ["99", "3, 1-2"] {
        view.update(|w, cx| range.update(cx, |field, cx| field.select_all(w, cx)));
        view.simulate_input(value);
        settle(&mut view);
        view.update(|_, cx| assert_eq!(setup(editor.read(cx)).action(cx).1, value != "99"));
    }
    click(&mut view, "Multiple");
    settle(&mut view);
    click(&mut view, "print-next");
    view.update(|_, cx| assert!(!setup(editor.read(cx)).action(cx).1));
    settle(&mut view);
    let bytes = view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 1);
        let job = s.prepared.as_ref().unwrap();
        assert_eq!(pdf::sheet_pages(job.sheets()), vec![vec![2, 0], vec![1]]);
        job.pdf().unwrap()
    });
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("printed.pdf");
    cx.simulate_new_path_selection(|_| Some(output.clone()));
    view.run_until_parked();
    assert_eq!(std::fs::read(output).unwrap(), *bytes);
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
}

#[gpui::test]
fn compact_tools_open_print_and_cancel_pending_work(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_keystrokes("escape");
    view.simulate_resize(size(px(375.), px(600.)));
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(Command::Ask(Form::CompactTools), w, cx)
        })
    });
    view.simulate_keystrokes("down down enter");
    view.update(|_, cx| {
        assert!(matches!(
            editor.read(cx).dialog.as_ref().unwrap().form,
            Form::Print
        ))
    });
    click(&mut view, "cancel");
    settle(&mut view);
    view.update(|w, cx| {
        assert!(editor.read(cx).dialog.is_none());
        assert!(editor.read(cx).focus.is_focused(w));
    });
}

#[gpui::test]
fn cancelled_and_failed_print_exports_keep_the_dialog(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(s.submitting);
        assert!(!s.action(cx).1);
    });
    cx.simulate_new_path_selection(|_| None);
    view.run_until_parked();
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.submitting);
        assert!(s.submission_error.is_none());
        assert!(s.action(cx).1);
    });

    let dir = tempfile::tempdir().unwrap();
    let missing_parent = dir.path().join("missing").join("print.pdf");
    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(missing_parent));
    view.run_until_parked();
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert!(!s.submitting);
        assert!(s.submission_error.is_some());
        assert!(s.action(cx).1);
    });

    let output = dir.path().join("print.pdf");
    click(&mut view, "accept");
    cx.simulate_new_path_selection(|_| Some(output.clone()));
    view.run_until_parked();
    view.update(|_, cx| assert!(editor.read(cx).dialog.is_none()));
    assert!(output.is_file());
}

fn add_printer(s: &mut Setup) {
    s.printers = vec![super::Printer {
        name: "Office".into(),
        description: "Office LaserJet".into(),
        default: true,
        two_sided: Some(true),
    }];
    s.printer = Some(0);
    s.discovering = None;
}

#[gpui::test]
fn copies_change_totals_and_validate_across_layouts(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            add_printer(e.print_setup().unwrap());
            cx.notify();
        })
    });
    for width in [1100., 320.] {
        view.simulate_resize(size(px(width), px(740.)));
        draw(&mut view);
        let group = view.debug_bounds("number-Copies").unwrap();
        let field = view.debug_bounds("number-input-Copies").unwrap();
        let less = view.debug_bounds("copies-less").unwrap();
        let more = view.debug_bounds("copies-more").unwrap();
        assert_eq!(group.left(), less.left());
        assert_eq!(less.right(), field.left());
        assert_eq!(field.right(), more.left());
        assert_eq!(more.right(), group.right());
        assert_eq!(field.center(), group.center());
        for step in [less, more] {
            assert_eq!(step.top(), group.top());
            assert_eq!(step.bottom(), group.bottom());
            assert_eq!(step.size.height, px(if width < 760. { 44. } else { 32. }));
        }
        click(&mut view, "copies-less");
        click(&mut view, "copies-more");
        view.update(|_, cx| {
            let s = setup(editor.read(cx));
            assert_eq!(s.copies(cx).unwrap(), 2);
            assert!(s.job_summary(cx).0.contains("12 sheets"));
        });
        click(&mut view, "number-input-Copies");
        view.simulate_keystrokes("up up down");
        view.update(|_, cx| assert_eq!(setup(editor.read(cx)).copies(cx).unwrap(), 3));
        for value in ["0", "999", "1"] {
            view.update(|w, cx| {
                let field = setup(editor.read(cx)).fields.copies.clone();
                field.update(cx, |f, cx| {
                    f.focus(w, cx);
                    f.select_all(w, cx);
                });
            });
            view.simulate_input(value);
            draw(&mut view);
            if value == "999" {
                click(&mut view, "copies-more");
            }
            view.update(|_, cx| {
                let s = setup(editor.read(cx));
                assert_eq!(s.action(cx).1, value != "0");
                if value != "0" {
                    assert_eq!(s.copies(cx).unwrap().to_string(), value);
                }
            });
        }
    }
}

#[gpui::test]
fn print_picker_and_preview_return_to_trigger(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    for width in [1100., 320.] {
        view.simulate_resize(size(px(width), px(720.)));
        click(&mut view, "Paper");
        view.simulate_keystrokes("end escape");
        draw(&mut view);
        view.update(|w, cx| {
            let s = setup(editor.read(cx));
            assert!(!s.nested() && s.trigger("Paper", cx).is_focused(w));
        });
        click(&mut view, "Paper");
        view.simulate_keystrokes("home down enter");
        settle(&mut view);
        view.update(|_, cx| {
            let s = setup(editor.read(cx));
            assert_eq!(s.options.paper, 1);
            assert!(s.action(cx).1);
        });
        if width < 760. {
            click(&mut view, "Preview");
        }
        click(&mut view, "print-expand");
        click(&mut view, "print-zoom");
        view.simulate_keystrokes("escape");
        draw(&mut view);
        view.update(|w, cx| {
            let s = setup(editor.read(cx));
            assert!(!s.nested() && s.trigger("Enlarge preview", cx).is_focused(w));
        });
    }
}

#[gpui::test]
fn preview_returns_to_invalid_input_on_mobile(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(320.), px(560.)));
    click(&mut view, "Range");
    settle(&mut view);
    click(&mut view, "Preview");
    click(&mut view, "print-fix");
    settle(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    assert!(area.contains(&view.debug_bounds("print-field-error").unwrap().center()));
    view.simulate_input("1-3");
    settle(&mut view);
    view.update(|_, cx| assert!(setup(editor.read(cx)).action(cx).1));
}

#[test]
fn capture_print() -> anyhow::Result<()> {
    use super::Arc;
    let Some(dir) = std::env::var_os("BAYA_PRINT_SCREENSHOTS") else {
        return Ok(());
    };
    for (name, width, height, dark, preview) in [
        ("desktop", 1100., 820., false, false),
        ("phone", 320., 660., true, false),
        ("regular", 390., 820., false, false),
        ("invalid", 375., 760., false, false),
        ("poster", 375., 760., true, false),
        ("land", 640., 320., false, true),
        ("phone-preview", 390., 745., false, true),
        ("modes", 375., 770., false, false),
        ("picker", 320., 660., false, false),
        ("zoom", 640., 320., false, true),
        ("long", 320., 660., false, false),
        ("small", 320., 320., false, true),
        ("small-dark", 375., 360., true, true),
        ("small-zoom", 320., 320., false, true),
        ("tablet", 760., 600., false, false),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(gpui_kit_assets::AllAssets),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(width), px(height)), |w, cx| {
            let view = cx.new(|cx| {
                Editor::new(
                    vec![],
                    Preferences {
                        dark,
                        ..Default::default()
                    },
                    w,
                    cx,
                )
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?;
        let editor = editor.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Ask(Form::Print), w, cx);
                let s = e.print_setup().unwrap();
                s.show_preview = preview;
                if matches!(
                    name,
                    "desktop"
                        | "phone"
                        | "long"
                        | "tablet"
                        | "modes"
                        | "phone-preview"
                        | "small-dark"
                        | "regular"
                        | "invalid"
                        | "poster"
                ) {
                    add_printer(s);
                    if name == "long" {
                        s.printers[0].description =
                            "Finance Department LaserJet Pro MFP 4101fdw".into();
                    }
                    if name == "regular" {
                        s.fields.copies.update(cx, |f, cx| f.set_value("2", w, cx));
                    }
                    if name == "invalid" {
                        s.fields.copies.update(cx, |f, cx| f.set_value("0", w, cx));
                    }
                    if name == "poster" {
                        s.options.mode = Mode::Poster;
                        s.scroll.scroll_to_bottom();
                        e.refresh_print(w, cx);
                    } else if name == "modes" {
                        s.options.mode = Mode::Multiple;
                        s.scroll.scroll_to_bottom();
                        e.refresh_print(w, cx);
                    }
                } else if matches!(name, "zoom" | "small-zoom") {
                    s.expanded = true;
                } else if name == "picker" {
                    s.open_choices(
                        "Paper",
                        s.papers.iter().map(|p| p.label.clone()).collect(),
                        Some(0),
                        std::rc::Rc::new(|_, _, _, _| {}),
                        w,
                        cx,
                    );
                }
            });
        })?;
        cx.run_until_parked();
        cx.advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("baya-print-{name}.png")))?;
    }
    Ok(())
}
