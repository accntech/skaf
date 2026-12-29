//! Opt-in native screenshots for comparing Studio across window sizes and themes.
use super::{Action, Kind, Measure, Property};
use crate::{Command, Editor, Form, Panel, Preferences, Root};
use gpui::{
    AppContext as _, InputEvent as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    point, px, size,
};

#[test]
fn capture_form_studio() -> anyhow::Result<()> {
    use Action::*;
    use Command::Studio as Act;
    let Some(dir) = std::env::var_os("SKAF_STUDIO_SCREENSHOTS") else {
        return Ok(());
    };
    for (prefix, width, height, dark) in [
        ("", 1120., 820., false),
        ("dark-", 1050., 780., true),
        ("violet-", 1080., 820., true),
        ("compact-", 390., 740., false),
        ("short-", 640., 320., false),
    ] {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(::ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let duplicates = prefix == "violet-";
        let mut editor = None;
        let window = cx.open_window(size(px(width), px(height)), |w, cx| {
            let mut prefs = Preferences {
                follow_system: false,
                dark,
                ..Preferences::default()
            };
            if duplicates {
                prefs.themes.dark.background = 0x1e1e2e;
                prefs.themes.dark.foreground = 0xcdd6f4;
                prefs.themes.dark.accent = 0xcba6f7;
            }
            let view = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
            editor = Some(view.clone());
            cx.new(|cx| Root::new(view, w, cx))
        })?;
        let editor = editor.unwrap();
        cx.update_window(window.into(), |_, w, cx| {
            editor.update(cx, |e, cx| {
                let sample = concat!(
                    "Full name: ____________________________________\n\nEmail address: _________________________________\n\n",
                    "Phone number: ________________________________\n\nFull Payment: _________________________________\n\n",
                    "Emergency contact name: _______________________\n\nEmergency contact phone: ______________________\n\n\n\n",
                    "Attendance\n\n\n           In person                      Online\n\n\nApplicant signature: ___________________________\n\nDate: __________________________");
                let sample = if duplicates {
                    sample.replace("Phone number:", "Compromise:").replace("Full Payment:", "Compromise:")
                } else { sample.to_owned() };
                let bytes = e.workspace.primary.session.create_from_text("Registration", &sample).unwrap();
                let id = e.workspace.primary.session.open_new("Registration.pdf", bytes).unwrap();
                e.switch(Some(id), cx);
                e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
            });
        })?;
        for (name, actions) in [
            ("add", vec![]),
            ("detect", vec![Act(Detect)]),
            ("reveal", vec![Act(Reveal(8))]),
            ("review", vec![Act(ReturnToInspector)]),
            ("payment", vec![Act(Reveal(6)), Act(ReturnToInspector)]),
            ("edit-hover", vec![]),
            (
                "edit-suggestion",
                vec![Command::Ask(Form::Studio(Property::Suggestion {
                    index: 6,
                    kind: Kind::Text,
                }))],
            ),
            (
                "skip",
                vec![
                    Command::Dismiss,
                    Act(Reveal(8)),
                    Act(ReturnToInspector),
                    Act(Include(8)),
                ],
            ),
            (
                "properties",
                vec![Act(Include(8)), Act(Apply), Act(Select(0, 0))],
            ),
            ("long", vec![Act(Select(4, 0))]),
            ("placement", vec![Act(Cancel), Act(Place(Kind::Radio))]),
            ("placed", vec![Act(Center)]),
            (
                "options",
                vec![Act(AddOption), Act(Center), Act(ReturnToInspector)],
            ),
            ("fill", vec![Command::TogglePanel(Panel::Fields)]),
            (
                "switcher",
                vec![Command::TogglePanel(Panel::Studio), Act(Select(0, 0))],
            ),
        ] {
            cx.update_window(window.into(), |_, w, cx| {
                editor.update(cx, |e, cx| {
                    for action in actions {
                        e.dispatch(action, w, cx);
                    }
                    if name == "properties" {
                        e.clear_notice();
                    }
                    if matches!(name, "options" | "placed") {
                        let first = name == "placed";
                        if first {
                            e.studio_set_property(Property::Name, "Attendance", cx)
                                .unwrap();
                        }
                        e.studio_set_property(
                            Property::Export,
                            if first { "In person" } else { "Online" },
                            cx,
                        )
                        .unwrap();
                        e.studio_set_property(
                            Property::Measure(Measure::Left),
                            if first { "72" } else { "184" },
                            cx,
                        )
                        .unwrap();
                        e.studio_set_property(Property::Measure(Measure::Top), "306", cx)
                            .unwrap();
                    }
                });
            })?;
            cx.run_until_parked();
            cx.advance_clock(std::time::Duration::from_millis(300));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
            if name == "edit-hover" {
                cx.update_window(window.into(), |_, w, cx| {
                    let scroll = &editor.read(cx).studio.scroll;
                    let row = scroll.bounds_for_item(3).unwrap();
                    let position = point(row.right() - px(20.), row.center().y) + scroll.offset();
                    w.dispatch_event(
                        MouseMoveEvent {
                            position,
                            ..Default::default()
                        }
                        .to_platform_input(),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                })?;
                cx.run_until_parked();
                cx.advance_clock(std::time::Duration::from_millis(900));
                cx.run_until_parked();
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
            }
            if name == "switcher" && width >= 760. {
                cx.update_window(window.into(), |_, w, cx| {
                    let position = point(px(width - 120.), px(168.));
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
                cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
            }
            let screenshot = cx.capture_screenshot(window.into())?;
            let path = std::path::Path::new(&dir);
            screenshot.save(path.join(format!("{prefix}{name}.png")))?;
            if duplicates && matches!(name, "payment" | "edit-hover") {
                // Export the same frame at native scale around the selected suggestion.
                let row = cx.update_window(window.into(), |_, _, cx| {
                    let scroll = &editor.read(cx).studio.scroll;
                    let mut row = scroll.bounds_for_item(3).unwrap();
                    row.origin += scroll.offset();
                    row
                })?;
                let scale = screenshot.width() as f32 / width;
                let pixels = |n: gpui::Pixels| (f32::from(n) * scale).round() as u32;
                let top = row.top() - px(40.);
                image::imageops::crop_imm(
                    &screenshot,
                    pixels(row.left() - px(9.)),
                    pixels(top),
                    pixels(row.size.width + px(18.)),
                    pixels(row.size.height + px(80.)),
                )
                .to_image()
                .save(path.join(format!("row-{name}.png")))?;
            }
        }
    }
    Ok(())
}
