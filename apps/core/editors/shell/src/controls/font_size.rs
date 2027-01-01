//! Editable font size field and preset list shared by desktop editors.
use std::rc::Rc;

use gpui::{prelude::*, *};
use gpui_base::Popup;
use gpui_component::{ActiveTheme as _, Sizable as _, input::Input, menu::MenuSurfaces, scroll::Scrollbar};
use ui::{InputState, choice, col, icon, row, surface};

const ROW_HEIGHT: Pixels = px(28.);
const POPUP_WIDTH: Pixels = px(84.);

pub fn format_size(size: f32) -> String {
    let rounded = (size * 100.).round() / 100.;
    rounded.to_string()
}

pub fn valid_draft(text: &str) -> bool {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    ::ui::digits_only(whole) && ::ui::digits_only(fraction)
}

pub fn parse_size(text: &str, max: f32) -> Option<f32> {
    let trimmed = text.trim();
    let trimmed = trimmed.strip_suffix("pt").or_else(|| trimmed.strip_suffix("PT")).unwrap_or(trimmed).trim();
    trimmed.parse::<f32>().ok().filter(|value| value.is_finite() && (1. ..=max).contains(value))
}

pub fn preset_index(sizes: &[f32], size: f32) -> Option<usize> {
    sizes.iter().position(|preset| (*preset - size).abs() < 0.01)
}

#[derive(Default)]
pub struct Presets {
    phase: PresetPhase,
    pub scroll: UniformListScrollHandle,
}

enum PresetPhase {
    Closed(Option<usize>),
    Open(Option<usize>),
}

impl Default for PresetPhase {
    fn default() -> Self {
        Self::Closed(None)
    }
}

impl Presets {
    pub fn is_open(&self) -> bool {
        matches!(self.phase, PresetPhase::Open(_))
    }

    pub fn active(&self) -> Option<usize> {
        match self.phase {
            PresetPhase::Closed(active) | PresetPhase::Open(active) => active,
        }
    }

    pub fn show(&mut self, active: Option<usize>) {
        self.phase = PresetPhase::Open(active);
        self.scroll.scroll_to_item_strict(active.unwrap_or(0), ScrollStrategy::Center);
    }

    pub fn dismiss(&mut self) {
        self.phase = PresetPhase::Closed(None);
    }

    pub fn highlight(&mut self, active: Option<usize>) {
        match &mut self.phase {
            PresetPhase::Closed(current) => *current = active,
            PresetPhase::Open(current) => {
                *current = active;
                if let Some(active) = active {
                    self.scroll.scroll_to_item(active, ScrollStrategy::Nearest);
                }
            }
        }
    }

    pub fn step(&mut self, sizes: &[f32], current: Option<f32>, forward: bool) -> Option<f32> {
        let count = sizes.len();
        let PresetPhase::Open(active) = self.phase else {
            let active =
                current.map(|size| preset_index(sizes, size).unwrap_or_else(|| sizes.partition_point(|preset| *preset < size).min(count - 1)));
            self.show(active);
            return None;
        };
        let next = match active {
            Some(index) => (index + if forward { 1 } else { count - 1 }) % count,
            None if forward => 0,
            None => count - 1,
        };
        self.highlight(Some(next));
        Some(sizes[next])
    }
}

#[cfg(test)]
mod tests {
    use super::Presets;

    #[test]
    fn closed_highlight_is_replaced_when_the_menu_opens() {
        let sizes = [8., 10., 12.];
        let mut presets = Presets::default();
        presets.highlight(Some(2));
        assert!(!presets.is_open());
        assert_eq!(presets.active(), Some(2));

        assert_eq!(presets.step(&sizes, Some(9.), true), None);
        assert!(presets.is_open());
        assert_eq!(presets.active(), Some(1));
        assert_eq!(presets.step(&sizes, Some(9.), true), Some(12.));

        presets.dismiss();
        assert!(!presets.is_open());
        assert_eq!(presets.active(), None);
    }
}

pub enum Action {
    Focus,
    Toggle,
    Commit(bool),
    Cancel,
    Step(bool),
    Choose(f32),
}

pub struct Control<'a> {
    pub id: SharedString,
    pub toggle_suffix: &'static str,
    pub input: &'a Entity<InputState>,
    pub current: Option<f32>,
    pub width: Option<Pixels>,
    pub enabled: bool,
    pub is_open: bool,
    pub active: Option<usize>,
    pub scroll: UniformListScrollHandle,
    pub sizes: &'static [f32],
    pub max_size: f32,
}

impl Control<'_> {
    pub fn render<F: Fn(Action, &mut Window, &mut App) + 'static>(self, w: &Window, cx: &App, action: F) -> impl IntoElement + use<F> {
        let Self { id, toggle_suffix, input: field, current, width, enabled, is_open, active, scroll, sizes, max_size } = self;
        let is_open = enabled && is_open;
        let action = Rc::new(action);
        let c = ::ui::palette(cx);
        let focused = field.read(cx).has_selection_focus(w, cx) || is_open;
        let draft = field.read(cx).value();
        let invalid = focused && !draft.trim().is_empty() && parse_size(&draft, max_size).is_none();
        let edge = if invalid {
            c.danger
        } else if focused {
            c.ring
        } else {
            c.controls.border
        };
        let stroke = if focused && !invalid { px(2.) } else { px(1.) };
        let radius = surface::CONTROL + stroke - px(1.);
        let ring = if invalid { cx.theme().danger.opacity(if c.dark { 0.4 } else { 0.2 }) } else { cx.theme().ring.opacity(0.5) };

        let toggle_id: SharedString = format!("{id}-{toggle_suffix}").into();
        let popover_id: SharedString = format!("{id}-popover").into();
        let control_id = id.clone();
        let toggle_selector = toggle_id.clone();
        let toggle_action = action.clone();
        let key_action = action.clone();
        let focus_action = action.clone();
        let choose_action = action.clone();

        let input = ::ui::input_height(
            Input::new(field)
                .small()
                .appearance(false)
                .disabled(!enabled)
                .aria_label("Font size")
                .pl(choice::TRIGGER_PADDING)
                .pr(px(6.))
                .py_0()
                .text_size(px(13.))
                .on_paste(|item, _, _| item.text().is_some_and(|text| !valid_draft(text.trim()))),
            px(30.),
        );

        let toggle = row()
            .id(toggle_id.clone())
            .group(toggle_id.clone())
            .relative()
            .debug_selector(move || toggle_selector.to_string())
            .role(Role::Button)
            .aria_label("Font size options")
            .aria_expanded(is_open)
            .aria_disabled(!enabled)
            .flex_none()
            .w(px(22.))
            .h_full()
            .justify_center()
            .text_color(if is_open { c.fg } else { c.fg.alpha(0.75) })
            .child(
                surface::segment_face(
                    surface::SegmentEdge::Right,
                    surface::CONTROL - px(1.),
                    if is_open { c.controls.hover.into() } else { transparent_black() },
                    transparent_black(),
                )
                .when(enabled, |face| face.group_active(toggle_id, move |s| s.text_color(c.controls.pressed))),
            )
            .child(icon("chevron-down", 13.))
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .when(!enabled, |s| s.opacity(0.45))
            .when(enabled, |s| {
                s.cursor_pointer().hover(move |s| s.text_color(c.fg)).on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    toggle_action(Action::Toggle, w, cx);
                })
            });

        let escape_field = field.clone();
        let focus_field = field.clone();
        let trigger = row()
            .id(control_id.clone())
            .group("font-size")
            .debug_selector(move || control_id.to_string())
            .role(Role::Group)
            .aria_label("Font size")
            .relative()
            .min_w_0()
            .when_else(width.is_some(), |s| s.w(width.unwrap_or_default()), |s| s.w_full())
            .h(px(32.))
            .rounded(surface::CONTROL)
            .border_1()
            .child(surface::control_background(surface::CONTROL, c.controls, enabled.then_some("font-size")).inset(px(-1.)))
            .when(!enabled, |s| s.opacity(0.5))
            .tooltip(|_, cx| ::ui::tooltip("Font size", cx))
            .capture_key_down(move |event: &KeyDownEvent, w, cx| {
                if !enabled || (!escape_field.focus_handle(cx).is_focused(w) && !is_open) {
                    return;
                }
                let mods = event.keystroke.modifiers;
                if mods.control || mods.alt || mods.shift || mods.platform {
                    return;
                }
                let command = match event.keystroke.key.as_str() {
                    "escape" => Action::Cancel,
                    "enter" => Action::Commit(true),
                    "up" => Action::Step(false),
                    "down" => Action::Step(true),
                    _ => return,
                };
                key_action(command, w, cx);
                w.prevent_default();
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .capture_any_mouse_down(move |event: &MouseDownEvent, w, cx| {
                        if enabled && event.button == MouseButton::Left && !focus_field.focus_handle(cx).is_focused(w) {
                            focus_action(Action::Focus, w, cx);
                            w.prevent_default();
                            cx.stop_propagation();
                        }
                    })
                    .child(input),
            )
            .child(toggle)
            .child(surface::outline(radius, stroke, edge))
            .when(focused && cx.theme().focus_ring, |s| s.child(surface::outline(radius + px(3.), px(3.), ring).inset(-stroke - px(3.))));

        let popup_content = is_open.then(|| {
            let available = (super::font_family::picker_height(w) - choice::INSET * 2.).max(ROW_HEIGHT * 3.);
            let height = (ROW_HEIGHT * sizes.len() as f32).min(available);
            let list_id = id.clone();
            let items = uniform_list(format!("{id}-options-list"), sizes.len(), move |range, _, cx| {
                let c = ::ui::palette(cx);
                range
                    .map(|ix| {
                        let size = sizes[ix];
                        let is_current = current.is_some_and(|current| (size - current).abs() < 0.01);
                        let option = format!("{list_id}-option-{ix}");
                        let active_id = format!("{list_id}-active");
                        let check_id = format!("{list_id}-check");
                        let choose = choose_action.clone();
                        let is_active = active == Some(ix);
                        let label = format_size(size);
                        let fill = if is_active { c.tint.into() } else { transparent_black() };
                        let outline = if is_active && !is_current { c.ring.into() } else { transparent_black() };
                        div().h(ROW_HEIGHT).child(
                            row()
                                .id(SharedString::from(option.clone()))
                                .debug_selector(move || option.clone())
                                .role(Role::ListBoxOption)
                                .aria_label(format!("{label} pt"))
                                .aria_selected(is_active)
                                .when(is_current, |s| s.aria_description("Current font size"))
                                .aria_position_in_set(ix + 1)
                                .aria_size_of_set(sizes.len())
                                .cursor_pointer()
                                .relative()
                                .w_full()
                                .h(ROW_HEIGHT - choice::GAP)
                                .px(choice::TRIGGER_PADDING - choice::INSET)
                                .gap(px(6.))
                                .justify_start()
                                .text_size(px(13.))
                                .text_color(c.fg)
                                .on_mouse_down(MouseButton::Left, |_, w, cx| {
                                    w.prevent_default();
                                    cx.stop_propagation();
                                })
                                .on_click(move |_, w, cx| choose(Action::Choose(size), w, cx))
                                .child(
                                    surface::face(fill, outline)
                                        .inset_0()
                                        .when(is_active, |s| s.debug_selector(move || active_id.clone()))
                                        .when(!is_current, |s| s.hover(move |s| s.text_color(c.hover)))
                                        .active(move |s| s.text_color(c.tint)),
                                )
                                .when(is_current && !is_active, |s| s.child((cx.global::<MenuSurfaces>().current)(cx)))
                                .child(
                                    div()
                                        .flex_none()
                                        .when(is_current, |s| s.debug_selector(move || check_id.clone()))
                                        .child(choice::check(is_current)),
                                )
                                .child(div().min_w_0().flex_1().child(label)),
                        )
                    })
                    .collect()
            })
            .track_scroll(&scroll)
            .size_full();
            let base_scroll = &scroll.0.borrow().base_handle;
            let scrollbar = (cx.global::<MenuSurfaces>().scrollbar)(Scrollbar::vertical(base_scroll), cx);
            choice::panel(cx)
                .id(SharedString::from(format!("{id}-list")))
                .debug_selector(move || format!("{id}-list"))
                .role(Role::ListBox)
                .aria_label("Font size")
                .occlude()
                .min_w(POPUP_WIDTH)
                .on_mouse_down_out(move |_, w, cx| action(Action::Commit(false), w, cx))
                .child(col().relative().overflow_hidden().h(height).child(::ui::smooth_scroll_with(items, base_scroll)).child(scrollbar))
        });

        Popup::new(popover_id, trigger)
            .when(width.is_none(), |s| s.w_full())
            .anchor(Anchor::TopLeft)
            .offset(choice::OFFSET)
            .when_some(popup_content, |popup, content| popup.content(content))
    }
}
