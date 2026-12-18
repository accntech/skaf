use super::{Command, Editor, Form, Mode, Pages, Preferences, Root, Setup, Subset, pdf};
use gpui::{
    AppContext as _, Entity, Hsla, Modifiers, MouseButton, Rgba, TestAppContext, VisualTestContext,
    px, size,
};
use std::time::Duration;

fn open(cx: &mut TestAppContext) -> (VisualTestContext, Entity<Editor>) {
    open_with_preferences(cx, Preferences::default())
}

fn open_with_preferences(
    cx: &mut TestAppContext,
    prefs: Preferences,
) -> (VisualTestContext, Entity<Editor>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
        crate::menus::install(cx, Default::default());
    });
    let mut editor = None;
    let window = cx.open_window(size(px(1100.), px(850.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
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

#[gpui::test]
fn letter_print_uses_full_size_with_a_letter_capable_printer(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "cancel");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let bytes = editor.session.create_blank(792., 612., 1).unwrap();
            let id = editor
                .session
                .open("Letter.pdf", None, bytes, None)
                .unwrap();
            editor.switch(Some(id), cx);
            editor.dispatch(Command::Ask(Form::Print), w, cx);
        });
    });
    settle(&mut view);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let a4 = ("A4".into(), (595.2756, 841.8898));
            let letter = ("Letter".into(), (612., 792.));
            let s = editor.print_setup().unwrap();
            assert_eq!(s.selected_paper().size, letter.1);
            assert_eq!(s.options.sizing, super::SizeMode::Actual);

            assert!(s.update_papers(vec![a4.clone()], Some(a4.clone()), Some("A4")));
            assert_eq!(s.selected_paper().size, a4.1);
            assert_eq!(s.options.sizing, super::SizeMode::Fit);

            assert!(s.update_papers(vec![a4.clone(), letter], Some(a4.clone()), Some("A4")));
            assert_eq!(s.options.sizing, super::SizeMode::Actual);
            let prior = super::Options::default().preset(super::Layout::default(), "A4");
            let preset =
                s.printer_preset(super::Layout::Size(s.options.sizing), Some(&prior), 1, cx);
            assert_eq!(preset.paper, "A4");
            assert_eq!(preset.sizing, "fit");
            editor.refresh_print(w, cx);
        });
    });
    settle(&mut view);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        let prepared = s.prepared.as_ref().unwrap();
        let sheet = &prepared.sheets()[0];
        assert_eq!(sheet.size, (792., 612.));
        assert_eq!(sheet.placed[0].matrix.0, [1., 0., 0., 1., 0., 0.]);
        assert_eq!(sheet.placed[0].clip, [0., 0., 792., 612.]);
    });
    view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let s = editor.print_setup().unwrap();
            s.select_sizing(super::SizeMode::Custom(90.));
            s.select_paper(0);
            assert_eq!(s.selected_paper().label, "A4");
            assert_eq!(s.options.sizing, super::SizeMode::Custom(90.));
        });
    });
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

fn button_paint(view: &mut VisualTestContext, id: &'static str) -> (Hsla, Option<Hsla>) {
    draw(view);
    let bounds = view.debug_bounds(id).unwrap();
    view.update(|w, _| {
        let bounds = bounds.scale(w.scale_factor());
        let mut colors = crate::ui::surface::painted(w)
            .filter(|(paint, _)| {
                paint.bounds.contains(&bounds.center())
                    && paint.bounds.size.height == bounds.size.height
            })
            .filter_map(|(paint, _)| paint.color.as_solid());
        (
            colors.next().unwrap_or_else(|| panic!("Missing {id} fill")),
            colors.next(),
        )
    })
}

#[gpui::test]
fn print_choices_keep_their_fill_through_click(cx: &mut TestAppContext) {
    let (mut view, _) = open(cx);
    view.update(|_, cx| cx.set_reduce_motion(false));
    let fill = |view: &mut VisualTestContext, id| button_paint(view, id).0;
    let modifiers = Modifiers::default();
    let mouse = MouseButton::Left;
    let selected = Hsla::from(super::Colors::new(Preferences::default().dark).tint);
    for id in ["Current", "Landscape", "Multiple"] {
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_mouse_move(center, None, modifiers);
        draw(&mut view);
        view.executor().advance_clock(Duration::from_millis(150));
        let hovered = fill(&mut view, id);
        assert_ne!(hovered, selected);

        view.simulate_mouse_down(center, mouse, modifiers);
        assert_eq!(fill(&mut view, id), hovered, "pressed {id}");
        view.simulate_mouse_up(center, mouse, modifiers);
        assert_eq!(fill(&mut view, id), hovered, "released {id}");
        view.executor().advance_clock(Duration::from_millis(150));
        assert_eq!(fill(&mut view, id), selected, "selected {id}");

        view.simulate_mouse_down(center, mouse, modifiers);
        assert_eq!(fill(&mut view, id), selected, "pressed selected {id}");
        view.simulate_mouse_up(center, mouse, modifiers);
        draw(&mut view);
    }
}

#[gpui::test]
fn print_page_choices_fade_the_dark_outline_and_fill_together(cx: &mut TestAppContext) {
    let mut prefs = Preferences {
        dark: true,
        ..Preferences::default()
    };
    prefs.themes.dark.accent = 0xcba6f7;
    prefs.themes.dark.background = 0x1e1e2e;
    prefs.themes.dark.foreground = 0xcdd6f4;
    let colors = prefs.themes.dark.colors(true);
    let (mut view, editor) = open_with_preferences(cx, prefs);
    view.update(|w, cx| {
        let range = setup(editor.read(cx)).fields.range.clone();
        range.update(cx, |field, cx| field.set_value("2", w, cx));
        cx.set_reduce_motion(false);
    });
    settle(&mut view);

    let modifiers = Modifiers::default();
    for id in ["Current", "Range", "All"] {
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_mouse_move(center, None, modifiers);
        draw(&mut view);
        view.executor().advance_clock(Duration::from_millis(150));
        let (hover, outline) = button_paint(&mut view, id);
        view.simulate_click(center, modifiers);
        let (first_fill, first_outline) = button_paint(&mut view, id);
        view.executor().advance_clock(Duration::from_millis(60));
        let (mid, mid_outline) = button_paint(&mut view, id);

        let progress = (mid.a - hover.a) / (1. - hover.a);
        assert!(
            progress > 0. && progress < 1.,
            "{id} has an in-progress fade"
        );
        let visible = colors.bg.blend(Rgba::from(mid));
        let expected = colors
            .bg
            .blend(Rgba::from(hover))
            .blend(colors.tint.alpha(progress));
        for (actual, expected) in [
            (visible.r, expected.r),
            (visible.g, expected.g),
            (visible.b, expected.b),
        ] {
            assert!(
                (actual - expected).abs() < 0.002,
                "{id} changes hue during the fade: {visible:?}"
            );
        }
        assert_eq!((first_fill, first_outline), (hover, outline));
        assert!((mid_outline.unwrap().a - outline.unwrap().a * (1. - progress)).abs() < 0.001);

        settle(&mut view);
        assert_eq!(button_paint(&mut view, id), (colors.tint.into(), None));
        let preview = view.update(|_, cx| setup(editor.read(cx)).image.clone().unwrap());
        click(&mut view, id);
        view.update(|_, cx| {
            let current = setup(editor.read(cx)).image.as_ref().unwrap();
            assert!(
                super::Arc::ptr_eq(&preview, current),
                "reselecting {id} rebuilt the preview"
            );
        });
    }
}

#[gpui::test]
fn print_checkbox_label_and_space_toggle_grayscale(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let bounds = view.debug_bounds("grayscale").unwrap();
    let label = gpui::point(bounds.left() + px(70.), bounds.center().y);
    view.simulate_click(label, Default::default());
    draw(&mut view);
    view.update(|_, cx| {
        let print = setup(editor.read(cx));
        assert!(print.options.grayscale && print.changed);
        assert!(print.prepared.is_none());
    });
    view.simulate_keystrokes("space");
    view.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    draw(&mut view);
    view.update(|w, cx| {
        assert!(!setup(editor.read(cx)).options.grayscale);
        let scale = w.scale_factor();
        let center = gpui::point(bounds.left() + px(12.), bounds.center().y).scale(scale);
        assert!(
            crate::ui::surface::painted(w).any(|(paint, _)| {
                paint.bounds.contains(&center)
                    && paint.bounds.size == size(px(22.), px(22.)).scale(scale)
            }),
            "keyboard focus should surround the 16 px checkbox with a 3 px ring"
        );
    });

    // Grayscale forces image printing without changing the stored as-image choice.
    click(&mut view, "grayscale");
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.scroll_to_bottom();
    click(&mut view, "print-more");
    scroll.scroll_to_bottom();
    click(&mut view, "as-image");
    view.update(|_, cx| {
        let options = &setup(editor.read(cx)).options;
        assert!(options.grayscale && !options.as_image);
    });
}

#[gpui::test]
fn print_settings_fade_only_at_scrollable_edges(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(390.), px(520.)));
    draw(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    let fades = |view: &mut VisualTestContext| {
        draw(view);
        view.update(|w, _| {
            let bounds = area.scale(w.scale_factor());
            [bounds.top(), bounds.bottom()].map(|edge| {
                w.rendered_scene().quads.iter().any(|q| {
                    q.background.as_solid().is_none()
                        && q.bounds.size.width == bounds.size.width
                        && (q.bounds.top() == edge || q.bounds.bottom() == edge)
                })
            })
        })
    };
    assert_eq!(fades(&mut view), [false, true]);
    view.simulate_event(gpui::ScrollEvent {
        position: gpui::point(area.center().x, area.bottom() - px(4.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-64.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    assert_eq!(fades(&mut view), [true, true]);
    scroll.scroll_to_bottom();
    assert_eq!(fades(&mut view), [true, false]);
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
        let cancel = view.debug_bounds("cancel").unwrap();
        assert_eq!(cancel.size, accept.size);
        assert!(cancel.right() < accept.left());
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
            assert_eq!(cancel.size, accept.size);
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
fn print_range_uses_the_previous_page_choice_and_keeps_edits(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            editor.dispatch(Command::Dismiss, w, cx);
            editor.dispatch(Command::Jump(2), w, cx);
            editor.selection = [0, 2, 3].into_iter().collect();
            editor.dispatch(Command::Ask(Form::Print), w, cx);
        });
    });
    settle(&mut view);
    click(&mut view, "Current");
    click(&mut view, "Range");
    let value = |view: &mut VisualTestContext| {
        view.update(|_, cx| setup(editor.read(cx)).fields.range.read(cx).value())
    };
    assert_eq!(value(&mut view).as_ref(), "3");

    view.simulate_input("2, 4");
    click(&mut view, "print-selection");
    click(&mut view, "Range");
    assert_eq!(value(&mut view).as_ref(), "2, 4");

    view.simulate_input("  ");
    click(&mut view, "print-selection");
    click(&mut view, "Range");
    assert_eq!(value(&mut view).as_ref(), "1, 3-4");
    settle(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let setup = setup(editor);
        assert!(setup.action(cx).1);

        // Logical labels and even labels that look like positions can refer to other sheets.
        let mut pages = editor.doc().unwrap().info.pages.clone();
        pages[1].label = "1".into();
        pages[2].label = "(1)".into();
        let seed = setup.range_seed(Pages::Selection, &pages);
        let labels = pages
            .iter()
            .map(|page| page.label.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            pdf::select_pages(pages.len(), Some(&seed), &labels, Subset::All, false).unwrap(),
            [0, 2, 3]
        );
    });
}

#[gpui::test]
fn print_range_is_remembered_for_the_same_pdf(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let original = view.update(|_, cx| editor.read(cx).id().unwrap());
    click(&mut view, "Range");
    view.simulate_input("3, 1-2");
    settle(&mut view);
    let range = view.update(|w, cx| {
        let setup = setup(editor.read(cx));
        assert!(setup.action(cx).1);
        let range = setup.fields.range.clone();
        range.update(cx, |field, cx| field.select_all(w, cx));
        range
    });
    view.simulate_input("99");
    view.update(|_, cx| assert_eq!(range.read(cx).value().as_ref(), "99"));
    click(&mut view, "cancel");

    let reopen = |view: &mut VisualTestContext, switch_to| {
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                if let Some(id) = switch_to {
                    editor.switch(Some(id), cx);
                }
                editor.dispatch(Command::Ask(Form::Print), w, cx);
            });
        });
        settle(view);
        view.update(|_, cx| assert!(setup(editor.read(cx)).pages == Pages::All));
        click(view, "Range");
        settle(view);
        view.update(|_, cx| {
            let setup = setup(editor.read(cx));
            assert!(setup.action(cx).1);
            setup.fields.range.read(cx).value()
        })
    };
    assert_eq!(reopen(&mut view, None).as_ref(), "3, 1-2");
    click(&mut view, "cancel");

    let other = view.update(|_, cx| {
        editor.update(cx, |editor, _| {
            let bytes = editor.session.create_blank(612., 792., 4).unwrap();
            editor.session.open("Other.pdf", None, bytes, None).unwrap()
        })
    });
    assert_eq!(reopen(&mut view, Some(other)).as_ref(), "1-4");
    click(&mut view, "cancel");
    assert_eq!(reopen(&mut view, Some(original)).as_ref(), "3, 1-2");
}

#[gpui::test]
fn print_range_updates_the_preview_and_saves_the_same_output(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "Range");
    settle(&mut view);
    view.update(|_, cx| {
        let editor = editor.read(cx);
        let s = setup(editor);
        assert_eq!(
            s.fields.range.read(cx).value().as_ref(),
            format!("1-{}", editor.count())
        );
        assert!(s.action(cx).1);
    });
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
        assert_eq!(
            view.debug_bounds("cancel").unwrap().size,
            view.debug_bounds("accept").unwrap().size
        );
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
fn print_popups_stay_anchored_and_dismiss_without_clicking_through(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            add_printer(editor.print_setup().unwrap());
            cx.notify();
        })
    });
    for (width, height) in [(1100., 820.), (390., 740.), (320., 660.)] {
        view.simulate_resize(size(px(width), px(height)));
        draw(&mut view);
        for id in ["print-destination", "Sides", "Paper"] {
            let trigger = view.debug_bounds(id).unwrap();
            let settings = view.debug_bounds("print-settings").unwrap();
            let accept = view.debug_bounds("accept").unwrap();
            let preview = view.debug_bounds("print-preview");
            click(&mut view, id);
            let popup = view.debug_bounds("print-popup").unwrap();
            assert_eq!(view.debug_bounds("print-settings"), Some(settings));
            assert_eq!(view.debug_bounds("print-preview"), preview);
            assert_eq!(view.debug_bounds("accept"), Some(accept));
            assert!(view.debug_bounds("print-back").is_none());
            assert_eq!(popup.left(), trigger.left());
            assert_eq!(popup.size.width, trigger.size.width);
            assert!(
                popup.top() >= trigger.bottom() || popup.bottom() <= trigger.top(),
                "{popup:?} {trigger:?}"
            );
            assert!(popup.top() >= px(0.) && popup.bottom() <= px(height));
            assert!(popup.size.height >= px(if width < 760. { 88. } else { 64. }));
            click(&mut view, "cancel");
            assert!(view.debug_bounds("print-popup").is_none());
            assert_eq!(view.debug_bounds("print-settings"), Some(settings));
        }
        click(&mut view, "Sides");
        let popup = view.debug_bounds("print-popup").unwrap();
        view.simulate_click(popup.center(), Default::default());
        settle(&mut view);
        assert!(view.debug_bounds("print-popup").is_none());
        view.update(|w, cx| {
            let s = setup(editor.read(cx));
            assert_eq!(s.options.duplex, super::Duplex::LongEdge);
            assert!(s.trigger("Sides", cx).is_focused(w));
        });
        click(&mut view, "Sides");
        view.simulate_keystrokes("home enter");
        settle(&mut view);
    }
}

#[gpui::test]
fn paper_popup_flips_above_a_low_trigger_and_keeps_settings_scrolled(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    view.simulate_resize(size(px(320.), px(320.)));
    draw(&mut view);
    let area = view.debug_bounds("print-settings").unwrap();
    let paper = view.debug_bounds("Paper").unwrap();
    let scroll = view.update(|_, cx| setup(editor.read(cx)).scroll.clone());
    scroll.set_offset(gpui::point(px(0.), area.bottom() - paper.bottom() - px(2.)));
    draw(&mut view);
    let trigger = view.debug_bounds("Paper").unwrap();
    assert!(area.contains(&trigger.center()));
    click(&mut view, "Paper");
    let popup = view.debug_bounds("print-popup").unwrap();
    assert!(
        popup.top() >= px(0.) && popup.bottom() <= trigger.top(),
        "{popup:?} {trigger:?}"
    );
    view.simulate_keystrokes("end");
    draw(&mut view);
    view.simulate_keystrokes("escape");
    draw(&mut view);
    assert_eq!(view.debug_bounds("Paper"), Some(trigger));
    assert!(view.debug_bounds("print-popup").is_none());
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
            assert!(s.picker.is_none() && s.trigger("Paper", cx).is_focused(w));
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
    view.simulate_keystrokes("backspace");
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
                let mut prefs = Preferences {
                    dark,
                    ..Default::default()
                };
                if name == "checkbox" {
                    prefs.themes.dark.accent = 0xcaa4f5;
                }
                Editor::new(vec![], prefs, w, cx)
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
                        s.printers[0].description = "EPSON L5290 Series-2BC2AC".into();
                        s.printers.push(super::Printer {
                            name: "Office2".into(),
                            description: "EPSON L5290 Series Office".into(),
                            default: false,
                            two_sided: Some(true),
                        });
                    }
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
                assert_eq!(setup(editor.read(cx)).picker.as_ref().unwrap().label, label);
                w.draw(cx).clear(cx)
            })?;
        }
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(format!("baya-print-{name}.png")))?;
    }
    Ok(())
}

#[gpui::test]
fn print_click_remembers_the_queue_and_settings_even_if_spooling_fails(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    let office = view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            let s = e.print_setup().unwrap();
            add_printer(s);
            s.printers[0].default = false;
            cx.notify();
            s.printers[0].clone()
        })
    });
    click(&mut view, "Range");
    view.simulate_input("1-3");
    click(&mut view, "copies-more");
    click(&mut view, "Landscape");
    click(&mut view, "Multiple");
    settle(&mut view);
    click(&mut view, "accept");
    settle(&mut view);
    view.update(|_, cx| {
        let e = editor.read(cx);
        assert!(setup(e).submission_error.is_some());
        assert!(Preferences::load().printing.contains_key("Office"));
    });
    click(&mut view, "Size");
    click(&mut view, "cancel");

    let default = super::Printer {
        name: "System".into(),
        default: true,
        ..office.clone()
    };
    let reopen = |view: &mut VisualTestContext, printers| {
        super::backend::TEST_PRINTERS.set(printers);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| e.dispatch(Command::Ask(Form::Print), w, cx))
        });
        settle(view);
    };
    reopen(&mut view, vec![default.clone(), office.clone()]);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.printer().unwrap().name, "Office");
        assert!(s.options.mode == Mode::Multiple);
        assert_eq!(s.options.orientation, super::Orientation::Landscape);
        assert_eq!(s.copies(cx).unwrap(), 2);
        assert!(s.pages == Pages::Range);
        assert_eq!(s.fields.range.read(cx).value().as_ref(), "1-3");
        assert_eq!(s.prepared.as_ref().unwrap().sheets().len(), 2);
    });
    click(&mut view, "Poster");
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let s = e.print_setup().unwrap();
            s.fields.tile.update(cx, |i, cx| i.set_value("125", w, cx));
            s.fields
                .overlap
                .update(cx, |i, cx| i.set_value("6.5", w, cx));
            s.options.cuts = true;
            e.refresh_print(w, cx);
        })
    });
    settle(&mut view);
    click(&mut view, "accept");
    settle(&mut view);
    click(&mut view, "cancel");
    view.update(|_, cx| editor.update(cx, |e, _| e.prefs = Preferences::load()));
    reopen(&mut view, vec![default.clone(), office]);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.printer().unwrap().name, "Office");
        assert!(s.options.mode == Mode::Poster && s.options.cuts);
        assert_eq!(s.fields.tile.read(cx).value().as_ref(), "125");
        assert_eq!(s.fields.overlap.read(cx).value().as_ref(), "6.5");
        assert!(s.pages == Pages::All);
        assert_eq!(s.copies(cx).unwrap(), 1);
    });
    click(&mut view, "cancel");
    reopen(&mut view, vec![default]);
    view.update(|_, cx| {
        let s = setup(editor.read(cx));
        assert_eq!(s.printer().unwrap().name, "System");
        assert!(s.options.mode == Mode::Size);
    });
}
