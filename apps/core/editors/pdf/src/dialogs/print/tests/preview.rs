use super::*;

#[gpui::test]
fn late_print_preview_cannot_replace_the_current_sheet_or_pdf(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let (
        gate,
        PreviewProbe {
            prepared,
            release,
            finished,
        },
    ) = PreviewGate::new();
    click(&mut view, "Range");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let setup = editor.print_setup().unwrap();
            setup.preview_gate = Some(gate);
            setup
                .fields
                .range
                .update(cx, |field, cx| field.select_all(w, cx));
        })
    });
    view.simulate_input("1");
    settle(&mut view);
    let first_image = prepared
        .try_recv()
        .expect("first render is held after preparation");
    assert!(finished.is_empty());
    // Retain the old task to force a late result through the production completion path.
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            editor
                .print_setup()
                .unwrap()
                .preview_work
                .take_task()
                .unwrap()
                .detach();
        });
    });

    let range = view.update(|_, cx| setup(editor.read(cx)).fields.range.clone());
    view.update(|w, cx| range.update(cx, |field, cx| field.select_all(w, cx)));
    view.simulate_input("2");
    view.update(|_, cx| {
        let setup = setup(editor.read(cx));
        assert!(!setup.action(cx).1);
        assert!(setup.current_image().is_none());
        assert!(setup.prepared.is_none());
    });
    settle(&mut view);
    let (second_image, expected_bytes) = view.update(|_, cx| {
        let setup = setup(editor.read(cx));
        assert!(setup.action(cx).1);
        let job = setup.prepared.as_ref().unwrap();
        assert_eq!(pdf::sheet_pages(job.sheets()), vec![vec![1]]);
        let image = setup.current_image().unwrap();
        assert_ne!(first_image.as_bytes(0), image.as_bytes(0));
        assert_eq!(image.as_bytes(0), job.preview(0).unwrap().as_bytes(0));
        (image.clone(), job.pdf().unwrap())
    });
    assert!(view.debug_bounds("print-paper").is_some());

    release.try_send(()).unwrap();
    settle(&mut view);
    finished
        .try_recv()
        .expect("obsolete background result has returned");
    view.update(|_, cx| {
        let setup = setup(editor.read(cx));
        assert!(std::sync::Arc::ptr_eq(
            setup.current_image().unwrap(),
            &second_image
        ));
        assert_eq!(
            pdf::sheet_pages(setup.prepared.as_ref().unwrap().sheets()),
            vec![vec![1]]
        );
    });
    assert!(view.debug_bounds("print-paper").is_some());
    click(&mut view, "accept");
    assert!(cx.did_prompt_for_new_path());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current.pdf");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    view.run_until_parked();
    assert_eq!(std::fs::read(path).unwrap(), *expected_bytes);
}

#[gpui::test]
fn late_print_sheet_cannot_replace_the_current_image_or_job(cx: &mut TestAppContext) {
    use std::sync::Arc;

    let (mut view, editor) = open(cx);
    let (
        gate,
        PreviewProbe {
            prepared,
            release,
            finished,
        },
    ) = PreviewGate::new();
    let job = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let setup = editor.print_setup().unwrap();
            let job = setup.prepared.clone().unwrap();
            assert_eq!(setup.index, 0);
            assert!(job.sheets().len() >= 2);
            setup.preview_gate = Some(gate);
            job
        })
    });
    let pdf = job.pdf().unwrap();

    click(&mut view, "print-next");
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 1);
        assert!(s.current_image().is_none());
        assert!(Arc::ptr_eq(
            &s.prepared.as_ref().unwrap().pdf().unwrap(),
            &pdf
        ));
        assert!(!s.action(cx).1);
    });
    settle(&mut view);
    let obsolete = prepared.try_recv().expect("sheet 2 is rendered and held");
    assert!(finished.is_empty());
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            // Force the obsolete worker through the production request identity check.
            editor
                .print_setup()
                .unwrap()
                .preview_work
                .take_task()
                .unwrap()
                .detach();
        });
    });
    click(&mut view, "print-prev");
    settle(&mut view);
    let current_image = view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 0);
        assert!(s.action(cx).1);
        let image = s.current_image().unwrap();
        assert_ne!(image.as_bytes(0), obsolete.as_bytes(0));
        assert_eq!(image.as_bytes(0), job.preview(0).unwrap().as_bytes(0));
        image.clone()
    });

    release.try_send(()).unwrap();
    settle(&mut view);
    finished.try_recv().expect("sheet 2 is released last");
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.index, 0);
        assert!(Arc::ptr_eq(s.current_image().unwrap(), &current_image));
        assert!(Arc::ptr_eq(
            &s.prepared.as_ref().unwrap().pdf().unwrap(),
            &pdf
        ));
        assert!(s.problem().is_none());
        assert!(s.action(cx).1);
    });
    assert!(view.debug_bounds("print-paper").is_some());
}

#[test]
fn capture_print() -> anyhow::Result<()> {
    use super::super::Arc;
    let Some(dir) = std::env::var_os("SKAF_PRINT_SCREENSHOTS") else {
        return Ok(());
    };
    for (name, width, height, dark, preview) in [
        ("desktop", 1100., 820., false, false),
        ("checkbox", 1100., 820., true, false),
        ("phone", 320., 660., true, false),
        ("regular", 390., 820., false, false),
        ("invalid", 375., 760., false, false),
        ("poster", 375., 760., true, false),
        ("land", 640., 320., false, true),
        ("phone-preview", 390., 745., false, true),
        ("modes", 375., 770., false, false),
        ("picker", 320., 660., false, false),
        ("destination", 1100., 820., false, false),
        ("destination-mobile", 390., 820., false, false),
        ("sides", 375., 760., true, false),
        ("zoom", 640., 320., false, true),
        ("long", 320., 660., false, false),
        ("small", 320., 320., false, true),
        ("small-dark", 375., 360., true, true),
        ("small-zoom", 320., 320., false, true),
        ("tablet", 760., 600., false, false),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(::ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(width), px(height)), |w, cx| {
            let view = cx.new(|cx| {
                let mut prefs = Preferences {
                    follow_system: false,
                    dark,
                    ..Default::default()
                };
                if name == "checkbox" {
                    prefs.themes.dark.accent = 0xcaa4f5;
                }
                Editor::with_test_document_and_preferences(prefs, w, cx)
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
                if name == "checkbox" {
                    s.options.grayscale = true;
                    s.options.mode = Mode::Multiple;
                    s.options.border = false;
                    s.options.rotate = true;
                    e.refresh_print(w, cx);
                } else if matches!(
                    name,
                    "desktop"
                        | "phone"
                        | "long"
                        | "tablet"
                        | "modes"
                        | "destination"
                        | "destination-mobile"
                        | "sides"
                        | "phone-preview"
                        | "small-dark"
                        | "regular"
                        | "invalid"
                        | "poster"
                ) {
                    add_printer(s);
                    if name.starts_with("destination") {
                        s.printers_mut()[0].description = "EPSON L5290 Series-2BC2AC".into();
                        s.printers_mut().push(super::super::Printer {
                            name: "Office2".into(),
                            description: "EPSON L5290 Series Office".into(),
                            default: false,
                            two_sided: Some(true),
                        });
                    }
                    if name == "long" {
                        s.printers_mut()[0].description =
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
                    s.expand_preview();
                }
            });
        })?;
        cx.run_until_parked();
        cx.advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        let dropdown = match name {
            "picker" => Some("Paper"),
            "destination" | "destination-mobile" => Some("Printer"),
            "sides" => Some("Sides"),
            _ => None,
        };
        if let Some(label) = dropdown {
            use gpui::{InputEvent as _, MouseButton, MouseDownEvent, MouseUpEvent};
            cx.update_window(window.into(), |_, w, cx| {
                let position = setup(editor.read(cx))
                    .trigger_info(label, cx)
                    .bounds
                    .get()
                    .center();
                let button = MouseButton::Left;
                w.dispatch_event(
                    MouseDownEvent {
                        position,
                        button,
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
                w.dispatch_event(
                    MouseUpEvent {
                        position,
                        button,
                        click_count: 1,
                        modifiers: Default::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
            })?;
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| {
                assert_eq!(setup(editor.read(cx)).choices().unwrap().label, label);
                w.draw(cx).clear(cx)
            })?;
        }
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("skaf-print-{name}.png")))?;
    }
    Ok(())
}
