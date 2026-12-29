//! Drop Cap inspector controls backed by the document's `insert.dropCap` command.
use super::*;
use ::ui::surface::SurfaceExt as _;
use ::ui::{NumberControl, action_button};
use gpui_component::popover::Popover;
use serde_json::json;
use skaf_docs::{DropCapState, doc::resolve::MAX_DROP_CAP_DISTANCE, drop_cap_state};

pub(crate) mod frame;
pub(in crate::word) use frame::{DropCapDrag, track};

const DROP_CAP: &str = "insert.dropCap";

#[derive(Default)]
pub(super) struct State {
    form: Option<Form>,
}

struct Form {
    picker: Option<fonts::Picker>,
    revision: u64,
    selection: skaf_docs::Selection,
    lines: Entity<InputState>,
    distance: Entity<InputState>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    None,
    Dropped,
    Margin,
}

impl Position {
    const ALL: [Self; 3] = [Self::None, Self::Dropped, Self::Margin];

    fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Dropped => "dropped",
            Self::Margin => "margin",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Dropped => "Dropped",
            Self::Margin => "In margin",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::None => "word-drop-cap-none",
            Self::Dropped => "word-drop-cap-dropped",
            Self::Margin => "word-drop-cap-margin",
        }
    }
}

fn format_distance(pt: f32) -> String {
    let rounded = (pt * 100.).round() / 100.;
    if rounded.fract().abs() < 0.005 {
        format!("{}", rounded.round() as i32)
    } else {
        format!("{rounded:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn friendly_reason(reason: &'static str) -> &'static str {
    if reason == "the paragraph is empty" {
        "Type text in the paragraph before adding a drop cap."
    } else {
        reason
    }
}

pub(in crate::word) trait WordDropCapExt: crate::Host {
    fn sync_drop_cap_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if tab.panel != DocsPanel::DropCap {
            if let Some(form) = &mut tab.drop_cap.form {
                form.picker = None;
            }
            return;
        }
        let revision = tab.session.rev();
        let selection = tab.session.sel.clone();
        if tab
            .drop_cap
            .form
            .as_ref()
            .is_some_and(|form| form.revision == revision && form.selection == selection)
        {
            return;
        }
        let state = drop_cap_state(&tab.session);
        let lines_value = state.lines.to_string();
        let distance_value = format_distance(state.distance);

        if let Some(form) = &mut tab.drop_cap.form {
            form.revision = revision;
            form.selection = selection;
            form.lines.update(cx, |input, cx| {
                input.set_value(lines_value, w, cx);
            });
            form.distance.update(cx, |input, cx| {
                input.set_value(distance_value, w, cx);
            });
            return;
        }

        let lines = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(lines_value)
                .validate(|text, _| crate::ui::digits_only(text))
        });
        cx.subscribe_in(
            &lines,
            w,
            |editor, _, event: &InputEvent, w, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    editor.commit_drop_cap_lines(w, cx);
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();

        let distance = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(distance_value)
                .validate(|text, _| {
                    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
                    crate::ui::digits_only(whole) && crate::ui::digits_only(fraction)
                })
        });
        cx.subscribe_in(
            &distance,
            w,
            |editor, _, event: &InputEvent, w, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    editor.commit_drop_cap_distance(w, cx);
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();

        tab.drop_cap.form = Some(Form {
            picker: None,
            revision,
            selection,
            lines,
            distance,
        });
    }

    fn word_drop_cap_panel(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let Some(form) = &tab.drop_cap.form else {
            return div();
        };
        let c = self.colors();
        let accent = FileFormat::Docs.color(c);
        let state = drop_cap_state(&tab.session);
        let read_only = tab.storage.read_only();
        let reason = tab
            .session
            .registry
            .get(DROP_CAP)
            .and_then(|spec| (spec.enabled)(&tab.session));
        let can_apply = !read_only && reason.is_none();
        let active = state.position != "none";
        let options_enabled = can_apply && active;

        let positions = col()
            .gap(px(8.))
            .child(row().gap(px(6.)).children(Position::ALL.map(|position| {
                let selected = state.position == position.key();
                let enabled = match position {
                    Position::None => !read_only && (can_apply || active),
                    Position::Dropped | Position::Margin => can_apply,
                };
                action_button(
                    position.id(),
                    position.label(),
                    cx.listener(move |editor, _, w, cx| {
                        editor.apply_drop_cap_position(position, w, cx);
                    }),
                )
                .debug_selector(move || position.id().into())
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .enabled(enabled)
                .selected(selected)
                .when(selected, |button| {
                    button.child(::ui::surface::outline(
                        ::ui::surface::CONTROL,
                        px(1.),
                        accent,
                    ))
                })
                .flex_1()
                .min_w_0()
                .py(px(8.))
                .px(px(4.))
                .child(
                    col()
                        .w_full()
                        .items_center()
                        .gap(px(5.))
                        .child(drop_cap_thumbnail(position, selected, c, accent))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(14.))
                                .truncate()
                                .child(position.label()),
                        ),
                )
            })))
            .when_some(reason.filter(|_| !read_only && !active), |body, msg| {
                body.child(
                    div()
                        .debug_selector(|| "word-drop-cap-hint".into())
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c.muted)
                        .child(friendly_reason(msg)),
                )
            });

        let lines_invalid = active && parse_lines(&form.lines.read(cx).value()).is_none();
        let distance_invalid = active && parse_distance(&form.distance.read(cx).value()).is_none();
        let lines_step = cx.listener(|editor, delta: &f64, w, cx| {
            editor.step_drop_cap_lines(*delta, w, cx);
        });
        let distance_step = cx.listener(|editor, delta: &f64, w, cx| {
            editor.step_drop_cap_distance(*delta, w, cx);
        });
        let custom_font = state.font.is_some();

        let options = col()
            .gap(px(8.))
            .child(
                col()
                    .gap(px(4.))
                    .child(
                        row()
                            .justify_between()
                            .items_center()
                            .child(caption("Font", c))
                            .when(options_enabled && custom_font, |header| {
                                header.child(
                                    action_button(
                                        "word-drop-cap-font-reset",
                                        "Match text font",
                                        cx.listener(|editor, _, w, cx| {
                                            editor.apply_drop_cap_font("", w, cx);
                                        }),
                                    )
                                    .debug_selector(|| "word-drop-cap-font-reset".into())
                                    .h(px(20.))
                                    .px(px(4.))
                                    .text_size(px(11.))
                                    .text_color(accent)
                                    .child("Match text"),
                                )
                            }),
                    )
                    .child(self.drop_cap_fonts(form, &state, options_enabled, c, cx)),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(caption("Lines to drop", c).flex_1().min_w_0())
                    .child(
                        div()
                            .w(px(108.))
                            .debug_selector(|| "word-drop-cap-lines".into())
                            .child(
                                NumberControl::new(&form.lines, "Lines to drop", "")
                                    .enabled(options_enabled)
                                    .invalid(lines_invalid)
                                    .height(px(32.))
                                    .range(1., 10., 1.)
                                    .fallback(3.)
                                    .step_enabled(state.lines < 10, state.lines > 1)
                                    .selectors("word-drop-cap-lines-up", "word-drop-cap-lines-down")
                                    .on_step(lines_step)
                                    .build()
                                    .m(px(-::ui::FIELD_GUTTER)),
                            ),
                    ),
            )
            .child(
                row()
                    .gap(px(6.))
                    .child(caption("Distance", c).flex_1().min_w_0())
                    .child(
                        div()
                            .w(px(108.))
                            .debug_selector(|| "word-drop-cap-distance".into())
                            .child(
                                NumberControl::new(&form.distance, "Distance from text", "pt")
                                    .enabled(options_enabled)
                                    .invalid(distance_invalid)
                                    .height(px(32.))
                                    .range(0., MAX_DROP_CAP_DISTANCE as f64, 1.)
                                    .fallback(0.)
                                    .step_enabled(
                                        state.distance < MAX_DROP_CAP_DISTANCE,
                                        state.distance > 0.,
                                    )
                                    .selectors(
                                        "word-drop-cap-distance-up",
                                        "word-drop-cap-distance-down",
                                    )
                                    .on_step(distance_step)
                                    .build()
                                    .m(px(-::ui::FIELD_GUTTER)),
                            ),
                    ),
            );

        crate::ui::section_list()
            .text_size(px(13.))
            .child(tab.property_group("word-drop-cap-position", "Position", positions, cx))
            .child(tab.property_group("word-drop-cap-options", "Options", options, cx))
    }
}
impl<T: crate::Host> WordDropCapExt for T {}

trait WordDropCapLocal: crate::Host {
    fn drop_cap_fonts(
        &self,
        form: &Form,
        state: &DropCapState,
        enabled: bool,
        c: Colors,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let inherited = state.font.is_none();
        let current = state
            .font
            .clone()
            .unwrap_or_else(|| state.text_font.clone());
        let trigger = ::ui::Button::new("word-drop-cap-font", format!("Font, {current}"))
            .debug_selector(|| "word-drop-cap-font".into())
            .outline()
            .enabled(enabled)
            .w_full()
            .h(px(32.))
            .px(px(8.))
            .gap(px(8.))
            .justify_between()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(inherited, |label| label.text_color(c.muted))
                    .child(current.clone()),
            )
            .child(::ui::icon("chevron-down", 13.).flex_none());
        Popover::new("word-drop-cap-font-picker")
            .anchor(gpui::Anchor::TopRight)
            .trigger(trigger)
            .appearance(false)
            .open(form.picker.is_some())
            .on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
                let Some(form) = editor.drop_cap_form() else {
                    return;
                };
                if *open {
                    let picker = fonts::new_picker(current.clone(), true, w, cx);
                    picker.focus_handle(cx).focus(w, cx);
                    cx.subscribe_in(&picker, w, |editor, list, name: &SharedString, w, cx| {
                        if let Some(form) = editor.drop_cap_form()
                            && form.picker.as_ref() == Some(list)
                        {
                            form.picker = None;
                            editor.apply_drop_cap_font(name.as_str(), w, cx);
                            w.focus(editor.focus(), cx);
                            cx.notify();
                        }
                    })
                    .detach();
                    form.picker = Some(picker);
                } else {
                    form.picker = None;
                }
                cx.notify();
            }))
            .when_some(form.picker.as_ref(), |popup, picker| {
                popup
                    .track_focus(&picker.focus_handle(cx))
                    .child(fonts::panel(picker, None, cx))
            })
    }

    fn drop_cap_form(&mut self) -> Option<&mut Form> {
        let tab = self.word_mut()?;
        (tab.panel == DocsPanel::DropCap)
            .then_some(tab.drop_cap.form.as_mut())
            .flatten()
    }

    fn apply_drop_cap_position(
        &mut self,
        position: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        if tab.panel != DocsPanel::DropCap || tab.storage.read_only() {
            return;
        }
        let params = match position {
            Position::None => json!({"position": "none"}),
            Position::Dropped => json!({"position": "dropped", "keep": true}),
            Position::Margin => json!({"position": "margin", "keep": true}),
        };
        self.run_word(DROP_CAP, params, w, cx);
    }

    fn apply_drop_cap_font(&mut self, family: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.panel != DocsPanel::DropCap || !tab.command_enabled(DROP_CAP) {
            return;
        }
        let state = drop_cap_state(&tab.session);
        if state.position == "none" {
            return;
        }
        let trimmed = family.trim();
        let current = state.font.as_deref().unwrap_or("");
        if trimmed == current {
            return;
        }
        self.run_word(
            DROP_CAP,
            json!({"position": state.position, "keep": true, "font": trimmed}),
            w,
            cx,
        );
    }

    fn commit_drop_cap_lines(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.panel != DocsPanel::DropCap || !tab.command_enabled(DROP_CAP) {
            return;
        }
        let state = drop_cap_state(&tab.session);
        if state.position == "none" {
            return;
        }
        let Some(form) = &tab.drop_cap.form else {
            return;
        };
        let raw = form.lines.read(cx).value().to_string();
        let lines_field = form.lines.clone();
        if let Some(lines) = parse_lines(&raw) {
            if lines != state.lines {
                self.run_word(
                    DROP_CAP,
                    json!({"position": state.position, "keep": true, "lines": lines}),
                    w,
                    cx,
                );
            }
        } else {
            lines_field.update(cx, |input, cx| {
                input.set_value(state.lines.to_string(), w, cx);
            });
        }
    }

    fn step_drop_cap_lines(&mut self, delta: f64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.panel != DocsPanel::DropCap || !tab.command_enabled(DROP_CAP) {
            return;
        }
        let state = drop_cap_state(&tab.session);
        if state.position == "none" {
            return;
        }
        let next = (state.lines as i32 + delta.round() as i32).clamp(1, 10) as u8;
        if next != state.lines {
            self.run_word(
                DROP_CAP,
                json!({"position": state.position, "keep": true, "lines": next}),
                w,
                cx,
            );
        }
    }

    fn commit_drop_cap_distance(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.panel != DocsPanel::DropCap || !tab.command_enabled(DROP_CAP) {
            return;
        }
        let state = drop_cap_state(&tab.session);
        if state.position == "none" {
            return;
        }
        let Some(form) = &tab.drop_cap.form else {
            return;
        };
        let raw = form.distance.read(cx).value().to_string();
        let distance_field = form.distance.clone();
        if let Some(distance) = parse_distance(&raw) {
            if (distance - state.distance).abs() > 0.005 {
                self.run_word(
                    DROP_CAP,
                    json!({"position": state.position, "keep": true, "distance": distance}),
                    w,
                    cx,
                );
            }
        } else {
            distance_field.update(cx, |input, cx| {
                input.set_value(format_distance(state.distance), w, cx);
            });
        }
    }

    fn step_drop_cap_distance(&mut self, delta: f64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.panel != DocsPanel::DropCap || !tab.command_enabled(DROP_CAP) {
            return;
        }
        let state = drop_cap_state(&tab.session);
        if state.position == "none" {
            return;
        }
        let next = (state.distance + delta as f32)
            .round()
            .clamp(0., MAX_DROP_CAP_DISTANCE);
        if (next - state.distance).abs() > 0.005 {
            self.run_word(
                DROP_CAP,
                json!({"position": state.position, "keep": true, "distance": next}),
                w,
                cx,
            );
        }
    }
}
impl<T: crate::Host> WordDropCapLocal for T {}

fn parse_lines(raw: &str) -> Option<u8> {
    let n = raw.trim().parse::<u8>().ok()?;
    (1..=10).contains(&n).then_some(n)
}

fn parse_distance(raw: &str) -> Option<f32> {
    let n = raw.trim().parse::<f32>().ok()?;
    (n.is_finite() && (0.0..=MAX_DROP_CAP_DISTANCE).contains(&n)).then_some(n)
}

fn caption(label: &'static str, c: Colors) -> Div {
    div().text_size(px(12.)).text_color(c.muted).child(label)
}

fn drop_cap_thumbnail(position: Position, selected: bool, c: Colors, accent: Rgba) -> Div {
    let bar_color = c.muted.alpha(if selected { 0.55 } else { 0.4 });
    let bar = || div().h(px(2.)).rounded(px(1.)).bg(bar_color);
    let letter = || {
        div()
            .flex_none()
            .font_weight(FontWeight::BOLD)
            .text_size(px(13.))
            .line_height(px(12.))
            .text_color(accent)
            .child("A")
    };
    let box_frame = div()
        .flex_none()
        .w(px(36.))
        .h(px(30.))
        .p(px(4.))
        .squircle_frame(px(4.), c.bg, c.line);
    match position {
        Position::None => box_frame.child(
            col()
                .size_full()
                .gap(px(3.))
                .children((0..5).map(|_| bar().w_full())),
        ),
        Position::Dropped => box_frame.child(
            col()
                .size_full()
                .gap(px(3.))
                .child(
                    row()
                        .w_full()
                        .h(px(12.))
                        .gap(px(3.))
                        .items_center()
                        .child(letter())
                        .child(
                            col()
                                .flex_1()
                                .gap(px(3.))
                                .children((0..3).map(|_| bar().w_full())),
                        ),
                )
                .child(bar().w_full())
                .child(bar().w_full()),
        ),
        Position::Margin => box_frame.child(
            row()
                .size_full()
                .gap(px(3.))
                .items_start()
                .child(letter())
                .child(
                    col()
                        .flex_1()
                        .gap(px(3.))
                        .children((0..5).map(|_| bar().w_full())),
                ),
        ),
    }
}
