use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, TestAppContext,
    VisualTestContext, px, size,
};
use skaf_sheets_engine::WorkbookSession;

use crate::{OfficeView, PreparedOffice, Root, Target};

#[test]
fn worksheet_comment_card_follows_the_cell_and_saves_replies() -> anyhow::Result<()> {
    let output = std::env::var_os("SKAF_SHEET_COMMENT_CAPTURE").map(PathBuf::from);
    if let Some(path) = &output {
        std::fs::create_dir_all(path)?;
    }
    let fixture = tempfile::tempdir()?;
    let path = fixture.path().join("Sales Review.xlsx");
    let bytes = include_bytes!("../../../../../engines/sheets/testdata/cell-comments.xlsx");
    std::fs::write(&path, bytes)?;
    let prepared = PreparedOffice::open(path)?;
    let dark = std::env::var_os("SKAF_SHEETS_DARK").is_some();
    let colors = match std::env::var("SKAF_SHEETS_THEME") {
        Ok(theme) => ui::theme::ThemeValues::import(&theme, dark)?.colors(dark),
        Err(std::env::VarError::NotPresent) => ui::Colors::new(dark),
        Err(error) => return Err(error.into()),
    };

    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() {
            gpui_platform::current_headless_renderer
        } else {
            || Ok(None)
        },
    );
    cx.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(925.), px(485.)), |w, cx| {
            ui::theme::set_theme(colors, ui::theme::DEFAULT_FONT_FAMILY.into(), w, cx);
            let view = cx.new(|cx| {
                let mut view = OfficeView::workbook_tab(Some(prepared), w, cx);
                view.show_navigation = false;
                view.show_inspector = false;
                view
            });
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?
        .into();
    let editor = editor.unwrap();
    let mut selector_app = TestAppContext::single();
    selector_app.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &selector_app);
    let frame = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
        cx.advance_clock(Duration::from_millis(32));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
        if let Some(output) = &output {
            cx.capture_screenshot(window)?
                .save(output.join(format!("{name}.png")))?;
        }
        Ok(())
    };
    let comment_card = "sheet-comment-card";
    let original = Target::Cell(0, 1, 0);
    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(original, w, cx);
            view.sheets.grid.focus(w, cx);
        });
    })?;
    frame(&mut cx, "01-grid")?;
    let cell = view.debug_bounds("sheet-cell-D6").unwrap();
    let marker = cell.top_right() + gpui::point(px(-4.), px(4.));
    let outside = view.debug_bounds("sheet-cell-A2").unwrap().center();

    view.simulate_mouse_move(cell.center(), None, Modifiers::default());
    cx.advance_clock(Duration::from_millis(650));
    frame(&mut cx, "02-hover")?;
    let hover = view
        .debug_bounds(comment_card)
        .expect("Hover reveals the comment");
    cx.update_window(window, |_, w, cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.selection, Some(original));
        assert!(editor.sheets.grid.is_focused(w));
        assert!(editor.sheet_comment.as_ref().unwrap().is_preview());
    })?;
    assert!(hover.left() >= cell.right());

    let gap = gpui::point(cell.right() + px(2.), cell.center().y);
    view.simulate_mouse_move(gap, None, Modifiers::default());
    frame(&mut cx, "03-crossing")?;
    assert!(view.debug_bounds(comment_card).is_some());
    view.simulate_mouse_move(hover.center(), None, Modifiers::default());
    cx.advance_clock(super::COMMENT_HOVER_GRACE);
    frame(&mut cx, "04-on-card")?;
    assert!(view.debug_bounds(comment_card).is_some());

    view.simulate_mouse_move(outside, None, Modifiers::default());
    cx.advance_clock(super::COMMENT_HOVER_GRACE);
    frame(&mut cx, "05-hover-dismissed")?;
    assert!(view.debug_bounds(comment_card).is_none());

    view.simulate_mouse_move(marker, None, Modifiers::default());
    frame(&mut cx, "06-marker-hover")?;
    view.simulate_click(marker, Modifiers::default());
    view.simulate_mouse_move(outside, None, Modifiers::default());
    cx.advance_clock(super::COMMENT_HOVER_GRACE);
    frame(&mut cx, "07-card")?;
    let card = view
        .debug_bounds(comment_card)
        .expect("Comment should open next to D6");
    assert!(card.left() >= cell.right());
    assert_eq!(card.top(), cell.top());
    assert!(view.debug_bounds("sheet-comment-edit").is_some());
    cx.update(|cx| {
        let editor = editor.read(cx);
        assert_eq!(editor.selection, Some(Target::Cell(0, 5, 3)));
        assert!(!editor.sheet_comment.as_ref().unwrap().is_preview());
    });

    let options = view.debug_bounds("sheet-comment-options").unwrap().center();
    view.simulate_click(options, Modifiers::default());
    frame(&mut cx, "08-menu")?;
    view.simulate_keystrokes("down enter");
    frame(&mut cx, "09-copied")?;
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("Why are desk sales higher in the west region?")
        );
    });

    let reply = view.debug_bounds("sheet-comment-input").unwrap().center();
    view.simulate_click(reply, Modifiers::default());
    let type_reply = |cx: &mut HeadlessAppContext, text: &str| {
        cx.update_window(window, |_, w, cx| {
            for ch in text.chars() {
                w.dispatch_keystroke(
                    gpui::Keystroke {
                        key: if ch == ' ' {
                            "space".into()
                        } else {
                            ch.to_string()
                        },
                        key_char: Some(ch.to_string()),
                        ..Default::default()
                    },
                    cx,
                );
            }
        })?;
        Ok::<_, anyhow::Error>(())
    };
    type_reply(&mut cx, "Two bulk orders.")?;
    frame(&mut cx, "10-draft")?;
    let submit = view.debug_bounds("sheet-comment-submit").unwrap().center();
    view.simulate_click(submit, Modifiers::default());
    frame(&mut cx, "11-reply")?;
    let messages = view.debug_bounds("sheet-comment-messages").unwrap();
    let posted = view.debug_bounds("sheet-comment-reply-0").unwrap();
    assert!(posted.top() >= messages.top() && posted.bottom() <= messages.bottom());
    cx.update(|cx| {
        let editor = editor.read(cx);
        let book = editor.workbook_session().unwrap();
        let reopened = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
        assert_eq!(
            reopened.cell_comment_thread(0, 5, 3).unwrap().replies[0].text,
            "Two bulk orders."
        );
        assert!(editor.history.dirty());
    });

    let edit = view.debug_bounds("sheet-comment-edit").unwrap().center();
    view.simulate_click(edit, Modifiers::default());
    frame(&mut cx, "12-edit")?;
    cx.update(|cx| assert!(editor.read(cx).sheet_comment.as_ref().unwrap().is_editing()));
    let cancel = view.debug_bounds("sheet-comment-cancel").unwrap().center();
    view.simulate_click(cancel, Modifiers::default());
    frame(&mut cx, "13-cancel")?;

    view.simulate_keystrokes("escape");
    frame(&mut cx, "14-dismiss")?;
    assert!(view.debug_bounds(comment_card).is_none());

    let far_cell = view.debug_bounds("sheet-cell-K8").unwrap();
    view.simulate_mouse_move(
        far_cell.top_right() + gpui::point(px(-4.), px(4.)),
        None,
        Modifiers::default(),
    );
    frame(&mut cx, "15-left")?;
    let card = view.debug_bounds(comment_card).unwrap();
    assert!(card.right() <= far_cell.left());
    assert!(view.debug_bounds("sheet-comment-input").is_none());

    view.simulate_mouse_move(far_cell.center(), None, Modifiers::default());
    cx.advance_clock(super::COMMENT_HOVER_GRACE);
    frame(&mut cx, "16-cross-left-cell")?;
    assert!(view.debug_bounds(comment_card).is_some());
    view.simulate_mouse_move(card.center(), None, Modifiers::default());
    frame(&mut cx, "17-on-left-card")?;
    view.simulate_click(card.center(), Modifiers::default());
    view.simulate_mouse_move(outside, None, Modifiers::default());
    cx.advance_clock(super::COMMENT_HOVER_GRACE);
    frame(&mut cx, "18-card-pinned")?;
    assert!(view.debug_bounds(comment_card).is_some());

    view.simulate_click(outside, Modifiers::default());
    frame(&mut cx, "19-outside")?;
    assert!(view.debug_bounds(comment_card).is_none());

    cx.update_window(window, |_, w, cx| {
        editor.update(cx, |view, cx| {
            view.select(Target::Cell(0, 3, 2), w, cx);
            view.sheets.grid.focus(w, cx);
        });
    })?;
    view.simulate_keystrokes("shift-f10");
    frame(&mut cx, "20-cell-menu")?;
    let sort = view.debug_bounds("submenu-Sort").unwrap().center();
    view.simulate_mouse_move(sort, None, Modifiers::default());
    frame(&mut cx, "20-sort-highlighted")?;
    view.simulate_keystrokes("down enter"); // Show Comment follows the Sort submenu.
    frame(&mut cx, "20-note")?;
    assert!(view.debug_bounds(comment_card).is_some());
    let reply = view.debug_bounds("sheet-comment-input").unwrap().center();
    view.simulate_click(reply, Modifiers::default());
    type_reply(&mut cx, "Confirmed against the report.")?;
    frame(&mut cx, "21-note-draft")?;
    view.simulate_keystrokes("enter");
    frame(&mut cx, "22-note-reply")?;
    assert!(view.debug_bounds("sheet-comment-reply-0").is_some());
    cx.update(|cx| {
        let book = editor.read(cx).workbook_session().unwrap();
        let reopened = WorkbookSession::open(book.save_bytes().unwrap().into()).unwrap();
        let converted = reopened.cell_comment_thread(0, 3, 2).unwrap();
        assert_eq!(converted.root.author.as_deref(), Some("Alex Rivera"));
        assert_eq!(converted.root.text, "Source verified.");
        assert_eq!(converted.replies[0].text, "Confirmed against the report.");
    });
    Ok(())
}
