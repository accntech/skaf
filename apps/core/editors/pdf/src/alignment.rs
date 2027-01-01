//! Bind the shared canvas alignment controls to the PDF workspace.
use crate::{Command, Editor, icon};
pub(crate) use desktop_shell::alignment::*;
use gpui::{Anchor, Context, IntoElement, Pixels, prelude::*, px};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use skaf_docs_ui::extensions::WordEditorExt;

impl Editor {
    pub(super) fn alignment_button(
        &self,
        target: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let settings = self.prefs.alignment;
        let pdf = self.word().is_none();
        let editor = cx.weak_entity();
        let snapping = settings.snap_grid || pdf && settings.snap_page;
        let label = if snapping {
            "Canvas alignment, snapping on"
        } else {
            "Canvas alignment, snapping off"
        };
        ::ui::action_button("canvas-alignment", label, |_, _, cx| cx.stop_propagation())
            .size(target)
            .tip("Canvas alignment")
            .child(icon("magnet", 14.))
            .selected(settings.grid || snapping)
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                let item = |name: &'static str, change, selected| {
                    let editor = editor.clone();
                    PopupMenuItem::new(name)
                        .accessibility_label(format!(
                            "{name}, {}",
                            if selected { "selected" } else { "unselected" }
                        ))
                        .checked(selected)
                        .on_click(move |_, window, cx| {
                            _ = editor.update(cx, |editor, cx| {
                                editor.dispatch(Command::Alignment(change), window, cx);
                            });
                        })
                };
                menu = menu.accessibility_label("Canvas alignment").min_w(px(174.));
                for (name, change, selected) in settings.items() {
                    if pdf || !matches!(change, Change::SnapPage) {
                        menu = menu.item(item(name, change, selected));
                    }
                }
                menu = menu.separator().label("Grid spacing");
                for (spacing, name) in Spacing::ALL {
                    menu = menu.item(item(
                        name,
                        Change::Spacing(spacing),
                        settings.spacing == spacing,
                    ));
                }
                menu
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Preferences, Root, Tool};
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, size};

    #[test]
    fn placement_preserves_pdf_coordinates_on_rotated_crops() {
        use crate::geometry::{user_to_view, view_to_user};
        use skaf_pdf_engine::render::PageInfo;
        for (rotation, expected) in [
            (0, [0.25, 264.75, 20.25, 284.75]),
            (90, [10.25, 15.25, 30.25, 35.25]),
            (180, [159.75, 25.25, 179.75, 45.25]),
            (270, [149.75, 274.75, 169.75, 294.75]),
        ] {
            let (width, height) = if rotation % 180 == 0 {
                (400., 600.)
            } else {
                (600., 400.)
            };
            let page = PageInfo {
                width,
                height,
                rotation,
                crop: [-10., 5., 190., 305.],
                label: String::new(),
            };
            let snap = Settings::default().snap([width.into(), height.into()], 1.75);
            let view = snap.place([40.; 2], [20.5, 40.5]);
            let pdf = view_to_user(&page, view);
            for (actual, wanted) in pdf
                .into_iter()
                .zip(expected)
                .chain(user_to_view(&page, pdf).into_iter().zip(view))
            {
                assert!(
                    (actual - wanted).abs() < 1e-10,
                    "rotation {rotation}: {actual} vs {wanted}"
                );
            }
        }
    }

    #[gpui::test]
    fn compact_alignment_menu_snaps_a_rectangle_and_undo_removes_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Settings::default());
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(390.), px(720.)), |window, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), window, cx));
            editor = Some(view.clone());
            Root::new(view, window, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let pdf = editor
                    .workspace
                    .primary
                    .session
                    .create_blank(300., 400., 1)
                    .unwrap();
                let id = editor
                    .workspace
                    .primary
                    .session
                    .open_new("Alignment.pdf", pdf)
                    .unwrap();
                editor.switch(Some(id), cx);
            });
            window.draw(cx).clear(cx);
        });

        let trigger = view.debug_bounds("canvas-alignment").unwrap();
        assert!(trigger.left() >= px(0.) && trigger.right() <= px(390.));
        view.simulate_click(trigger.center(), Modifiers::default());
        view.simulate_keystrokes("down down enter");
        view.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                assert!(editor.prefs.alignment.snap_grid);
                assert!(!editor.prefs.alignment.grid);
                assert_eq!(Preferences::load().alignment, editor.prefs.alignment);
                editor.dispatch(Command::Mode(Tool::Box), window, cx);
            });
            window.draw(cx).clear(cx);
        });

        let [start, end] = view.update(|_, cx| {
            let editor = editor.read(cx);
            let origin = editor.page_bounds.get().origin;
            [[26., 43.], [101., 128.]]
                .map(|[x, y]| origin + point(px(x * editor.scale), px(y * editor.scale)))
        });
        view.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.doc().unwrap().info.annotations.is_empty());
            let gesture = editor
                .gesture
                .as_ref()
                .and_then(crate::Gesture::drawing)
                .unwrap();
            assert_eq!(gesture.start, [24., 48.]);
            assert_eq!(gesture.points.last(), Some(&[96., 120.]));
        });
        view.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        view.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let doc = editor.doc().unwrap();
                let bounds = crate::geometry::user_to_view(
                    &doc.info.pages[0],
                    doc.info.annotations[0].rect.map(f64::from),
                );
                assert_eq!(bounds, [24., 48., 96., 120.]);
                editor.dispatch(Command::Undo, window, cx);
                assert!(editor.doc().unwrap().info.annotations.is_empty());
            });
        });
    }
}
