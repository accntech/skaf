use super::*;

#[gpui::test]
fn letter_print_uses_full_size_with_a_letter_capable_printer(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "cancel");
    view.update(|w, cx| {
        editor.update(cx, |editor, cx| {
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(792., 612., 1)
                .unwrap();
            let id = editor
                .workspace
                .primary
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
            assert_eq!(s.options.sizing, super::super::SizeMode::Actual);

            assert!(s.update_papers(vec![a4.clone()], Some(a4.clone()), Some("A4")));
            assert_eq!(s.selected_paper().size, a4.1);
            assert_eq!(s.options.sizing, super::super::SizeMode::Fit);

            assert!(s.update_papers(vec![a4.clone(), letter], Some(a4.clone()), Some("A4")));
            assert_eq!(s.options.sizing, super::super::SizeMode::Actual);
            let prior =
                super::super::Options::default().preset(super::super::Layout::default(), "A4");
            let preset = s.printer_preset(
                super::super::Layout::Size(s.options.sizing),
                Some(&prior),
                1,
                cx,
            );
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
            s.select_sizing(super::super::SizeMode::Custom(90.));
            s.select_paper(0);
            assert_eq!(s.selected_paper().label, "A4");
            assert_eq!(s.options.sizing, super::super::SizeMode::Custom(90.));

            let letter = ("Letter".into(), (612., 792.));
            assert!(s.update_papers(vec![letter.clone()], Some(letter.clone()), None));
            assert!(matches!(
                &s.paper_selection,
                super::super::PaperSelection::Printer(super::super::PrinterPaper::Fallback { preferred, .. })
                    if preferred.label == "A4"
            ));
            assert_eq!(s.selected_paper().label, "Letter");
            assert_eq!(s.options.sizing, super::super::SizeMode::Custom(90.));

            let a4 = ("A4".into(), (595.2756, 841.8898));
            assert!(s.update_papers(vec![letter, a4.clone()], Some(a4), None));
            assert_eq!(s.selected_paper().label, "A4");
        });
    });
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
            view.update(|_, cx| assert!(setup(editor.read(cx)).preview_expanded()));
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
            assert!(s.current_image().is_some(), "{:?}", s.problem());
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
            let bytes = editor
                .workspace
                .primary
                .session
                .create_blank(612., 792., 4)
                .unwrap();
            editor
                .workspace
                .primary
                .session
                .open("Other.pdf", None, bytes, None)
                .unwrap()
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
fn invalid_booklet_range_blocks_print_and_focuses_the_sheets_field(cx: &mut TestAppContext) {
    let (mut view, editor) = open(cx);
    click(&mut view, "Booklet");
    settle(&mut view);
    let sheets = view.update(|_, cx| setup(editor.read(cx)).fields.sheets.clone());
    view.update(|w, cx| {
        sheets.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    });
    view.simulate_input("999");
    settle(&mut view);
    view.update(|_, cx| {
        let setup = setup(editor.read(cx));
        assert_eq!(setup.invalid_field(), Some(&sheets));
        assert!(!setup.action(cx).1);
    });

    view.simulate_resize(size(px(320.), px(560.)));
    settle(&mut view);
    click(&mut view, "Preview");
    click(&mut view, "print-fix");
    settle(&mut view);
    view.simulate_input("1");
    settle(&mut view);
    view.update(|_, cx| {
        assert_eq!(sheets.read(cx).value().as_ref(), "1");
        assert!(setup(editor.read(cx)).action(cx).1);
    });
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
        assert!((field.left() - group.left()).abs() <= px(1.));
        assert!(field.right() <= more.left());
        assert_eq!(more.left(), less.left());
        assert_eq!(more.right(), less.right());
        assert!((more.right() - group.right()).abs() <= px(1.));
        assert!((more.top() - group.top()).abs() <= px(1.));
        assert_eq!(more.bottom(), less.top());
        assert!((less.bottom() - group.bottom()).abs() <= px(1.));
        assert!((more.size.height - less.size.height).abs() <= px(1.));
        assert_eq!(group.size.height, px(if width < 760. { 44. } else { 32. }));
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
