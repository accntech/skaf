//! Check the pixels GPUI will actually paint after applying every ancestor clip.
use super::{Command, Editor, Form, Preferences, Root};
use crate::{FileFormat, preferences::theme::default_palettes};
use gpui::{AppContext as _, Hsla, TestAppContext, VisualTestContext, px, size};
use std::time::Duration;

fn assert_ring(cx: &mut VisualTestContext, name: &str, color: Hsla) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let width = px(3.).scale(window.scale_factor());
        let mut rings = crate::ui::test_support::painted(window).filter(|(paint, curves)| {
            paint.color.as_solid().is_some_and(|c| c.alpha(1.) == color)
                && has_band(paint, curves, width)
        });
        let (ring, _) = rings
            .next()
            .unwrap_or_else(|| panic!("{name}: missing focus ring for {color:?}"));
        assert!(rings.next().is_none(), "{name}: multiple focus rings");
        assert_eq!(
            ring.bounds.intersect(&ring.content_mask.bounds),
            ring.bounds,
            "{name}: clipped input ring"
        );
    });
}

// The band is an even-odd fill. Check both vertical sides of its inner contour.
pub(super) fn has_band(
    paint: &gpui::PathPaint,
    curves: &[gpui::PathCurve],
    width: gpui::ScaledPixels,
) -> bool {
    let inner = paint.bounds.inset(width);
    paint.even_odd.as_bool()
        && [inner.left(), inner.right()].into_iter().all(|x| {
            curves
                .iter()
                .any(|c| c.p0.x == x.as_f32() && c.p1.x == x.as_f32() && c.p0.y < c.p1.y)
        })
}

#[gpui::test]
fn input_rings_fit_in_both_themes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let mut editor = None;
    let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
        let prefs = Preferences {
            startup: crate::preferences::Startup::New,
            ..Default::default()
        };
        let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
        view.update(cx, |editor, cx| editor.accept(w, cx).unwrap());
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    let editor = editor.unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let palettes = default_palettes(Some(FileFormat::Pdf));
    for dark in [false, true] {
        let colors = if dark { palettes.dark } else { palettes.light }.colors(dark);
        let ring = colors.ring.into();
        for (width, height) in [(780., 530.), (1300., 848.)] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.update(|w, cx| {
                editor.update(cx, |s, cx| {
                    s.prefs.follow_system = false;
                    s.prefs.dark = dark;
                    s.apply_appearance(w, cx);
                    s.panel = None;
                    cx.notify();
                });
            });
            cx.update(|w, cx| w.draw(cx).clear(cx));
            let page = cx.debug_bounds("jump").unwrap().center();
            cx.simulate_click(page, Default::default());
            assert_ring(&mut cx, "Page number", ring);
            cx.simulate_keystrokes("0 enter");
            assert_ring(&mut cx, "Invalid page number", colors.danger.into());
            cx.simulate_keystrokes("escape");
            let zoom = cx.debug_bounds("zoom").unwrap().center();
            cx.simulate_click(zoom, Default::default());
            assert_ring(&mut cx, "Zoom percentage", ring);
            cx.simulate_keystrokes("0 enter");
            assert_ring(&mut cx, "Invalid zoom percentage", colors.danger.into());
            cx.simulate_keystrokes("escape");
            cx.update(|w, cx| {
                cx.set_reduce_motion(false);
                editor.update(cx, |s, cx| s.dispatch(Command::Search, w, cx));
            });
            cx.update(|w, cx| w.draw(cx).clear(cx));
            for ms in [16, 40, 80, 80] {
                cx.background_executor
                    .advance_clock(Duration::from_millis(ms));
                assert_ring(&mut cx, "Find during opening", ring);
            }
            cx.update(|w, cx| {
                cx.set_reduce_motion(true);
                editor.update(cx, |s, cx| {
                    s.find_ui
                        .search
                        .update(cx, |field, cx| field.set_value("wind", w, cx));
                    s.find_ui.set_results(
                        vec![(0, 0..4, crate::ui::FindExcerpt::new("wind", 0..4)); 30],
                        false,
                    );
                    s.find_ui.search_scroll.scroll_to_item(24);
                    cx.notify();
                });
            });
            assert_ring(&mut cx, "Find with scrolling results", ring);
            for form in [
                Form::New(Default::default()),
                Form::Bookmark,
                Form::CommentAuthor,
                Form::EditNote(0, 0, "Sample".into()),
                Form::Reply(0, 0),
                Form::Field(0),
                Form::Protect,
                Form::Unlock(format!("{}Protected.pdf", "Long file name ".repeat(12)).into()),
                Form::Commands,
                Form::Documents,
                Form::QrCode,
                Form::Watermark,
                Form::NumberPages,
            ] {
                let name = cx.update(|w, cx| {
                    editor.update(cx, |s, cx| {
                        s.show(form, w, cx);
                        let d = s.dialog.as_mut().unwrap();
                        match d.form {
                            Form::Field(_) => d.detail = "Long form field label ".repeat(50),
                            Form::Commands => d.scroll.scroll_to_item(18),
                            _ => {}
                        }
                        d.title.clone()
                    })
                });
                assert_ring(&mut cx, &name, ring);
                cx.update(|w, cx| {
                    editor.update(cx, |s, cx| {
                        s.error("An example validation message. ".repeat(20), w, cx)
                    })
                });
                assert_ring(&mut cx, &name, colors.danger.into());
                cx.update(|w, cx| editor.update(cx, |s, cx| s.dispatch(Command::Dismiss, w, cx)));
            }
        }
    }
}

#[gpui::test]
fn tab_from_command_search_outlines_a_command_row(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(1000.), px(740.)), |w, cx| {
        let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
        view.update(cx, |editor, cx| editor.show(Form::Commands, w, cx));
        Root::new(view, w, cx)
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.simulate_keystrokes("tab");
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        let scale = w.scale_factor();
        let color = ::ui::Colors::new(false).ring.into();
        assert!(crate::ui::test_support::painted(w).any(|(paint, curves)| {
            paint.bounds.size.height == px(36.).scale(scale)
                && paint.color.as_solid() == Some(color)
                && has_band(&paint, &curves, px(1.).scale(scale))
        }));
    });
}
