use super::{Edit, NewField, tests::studio_window};
use gpui::{Bounds, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size};
fn draw_next_frame(view: &mut VisualTestContext) {
    view.update(|w, cx| {
        w.draw(cx).clear(cx);
        w.simulate_next_frame(cx);
        w.draw(cx).clear(cx);
    });
}

fn short_review(
    cx: &mut TestAppContext,
) -> (
    VisualTestContext,
    gpui::Entity<crate::Editor>,
    gpui::ScrollHandle,
) {
    let (mut view, editor) = studio_window(cx, false);
    view.simulate_resize(size(px(640.), px(320.)));
    view.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.studio.generation = Some(e.doc().unwrap().edit_generation());
            e.studio.suggestions = (0..8)
                .map(|i| Edit::AddField {
                    page: 0,
                    rect: [30., 100. + i as f64 * 20., 46., 116. + i as f64 * 20.],
                    name: Some(format!("Candidate {}", i + 1)),
                    kind: NewField::CheckBox,
                })
                .collect();
            cx.notify();
        });
    });
    draw_next_frame(&mut view);

    let scroll = view.update(|_, cx| editor.read(cx).studio.scroll.clone());
    (view, editor, scroll)
}

#[gpui::test]
fn tab_reveals_review_controls_in_a_short_inspector(cx: &mut TestAppContext) {
    let (mut view, editor, scroll) = short_review(cx);
    let first = scroll.bounds_for_item(0).unwrap();
    let sixth = scroll.bounds_for_item(5).unwrap();
    assert!(first.center().y < scroll.bounds().bottom());
    assert!(sixth.top() > scroll.bounds().bottom());

    // Start on the first checkbox. Each suggestion has a checkbox, a reveal button and a pencil.
    let start = point(first.left() + px(20.), first.center().y);
    view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    view.simulate_mouse_up(start, MouseButton::Left, Modifiers::default());
    view.update(|_, cx| {
        assert!(editor.read(cx).studio.excluded.contains("Candidate 1"));
    });
    let first_focus = view.update(|w, cx| w.focused(cx).unwrap());

    for _ in 0..15 {
        view.simulate_keystrokes("tab");
        draw_next_frame(&mut view);
    }
    let checkbox_center = sixth.center().y + scroll.offset().y;
    assert!(checkbox_center - px(16.) >= scroll.bounds().top());
    assert!(checkbox_center + px(16.) <= scroll.bounds().bottom());
    view.simulate_keystrokes("space");
    view.update(|_, cx| {
        assert!(editor.read(cx).studio.excluded.contains("Candidate 6"));
    });

    for _ in 0..15 {
        view.simulate_keystrokes("shift-tab");
        draw_next_frame(&mut view);
    }
    view.update(|w, _| assert!(first_focus.is_focused(w)));
    assert!(first.center().y + scroll.offset().y - px(16.) >= scroll.bounds().top());

    // Scrolling the viewport while focus stays put should not pull it back.
    let manual_offset = point(px(0.), -scroll.max_offset().y);
    scroll.set_offset(manual_offset);
    draw_next_frame(&mut view);
    assert_eq!(scroll.offset(), manual_offset);
}

#[gpui::test]
fn edit_tip_clears_the_row_after_scrolling(cx: &mut TestAppContext) {
    let (mut view, _editor, scroll) = short_review(cx);
    // Leave room for the tooltip above the final visible row.
    view.simulate_resize(size(px(640.), px(384.)));
    draw_next_frame(&mut view);
    for (index, id) in [(0, "studio-edit-0"), (5, "studio-edit-5")] {
        scroll.scroll_to_item(index);
        draw_next_frame(&mut view);
        let pencil = view.debug_bounds(id).unwrap();
        // Test the same placement inputs used by the native tooltip. Its overlay
        // is painted separately and is not part of the review list's layout.
        let (row, anchor, edge, offset) =
            crate::ui::Button::row_tip_placement(&scroll, index).unwrap();
        let tip =
            Bounds::from_anchor_and_size(anchor, row.corner(edge) + offset, size(px(68.), px(22.)));
        assert_eq!(pencil.size, size(px(32.), px(32.)));
        assert_eq!(row.right() - pencil.right(), px(4.));
        assert!((row.center().y - pencil.center().y).abs() <= px(1.));
        assert!((pencil.left()..=pencil.right() + px(1.)).contains(&tip.right()));
        if index == 0 {
            assert!(tip.top() >= row.bottom());
        } else {
            assert!(scroll.offset().y < px(0.));
            assert!(tip.bottom() <= row.top());
        }
    }
}
