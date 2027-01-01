use super::*;
use gpui_component::ActiveTheme as _;

// Keep the entire focus band inside the layout gutter, including during
// panel transitions and when the adjacent content scrolls.
pub const FIELD_GUTTER: f32 = 6.;
pub const SEARCH_TEXT_SIZE: Pixels = px(12.);
const BAND: Pixels = px(3.);

pub fn digits_only(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

/// Input::h only applies to multiline editors. Single-line fields need the frame style.
pub fn input_height(input: Input, height: Pixels) -> Input {
    Styled::h(input, height)
}

pub fn numeric_input(input: Input) -> Input {
    // Check raw paste before single-line input strips tabs.
    input.on_paste(|item, _, _| item.text().is_some_and(|text| !digits_only(&text)))
}

pub(super) struct CompoundFieldFrame {
    pub(super) corner: Pixels,
    pub(super) height: Pixels,
    pub(super) focused: bool,
    pub(super) invalid: bool,
    pub(super) hover_group: Option<&'static str>,
}

impl CompoundFieldFrame {
    pub(super) fn render(
        self,
        frame: Stateful<Div>,
        cx: &App,
        contents: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    ) -> Stateful<Div> {
        let c = palette(cx);
        let theme = cx.theme();
        let edge = if self.invalid {
            c.danger
        } else if self.focused {
            c.ring
        } else {
            c.controls.border
        };
        let width = if self.focused && !self.invalid {
            px(2.)
        } else {
            px(1.)
        };
        let radius = self.corner + width - px(1.);
        let ring = if self.invalid {
            theme.danger.opacity(if c.dark { 0.4 } else { 0.2 })
        } else {
            theme.ring.opacity(0.5)
        };
        let frame = frame
            .relative()
            .min_w_0()
            .w_full()
            .h(self.height)
            .rounded(self.corner)
            .border_1()
            .child(
                surface::control_background(self.corner, c.controls, self.hover_group)
                    .inset(px(-1.)),
            );
        contents(frame)
            .child(surface::outline(radius, width, edge))
            .when(self.focused && theme.focus_ring, |s| {
                s.child(surface::outline(radius + BAND, BAND, ring).inset(-width - BAND))
            })
    }
}

pub fn field(
    state: &Entity<InputState>,
    invalid: bool,
    configure: impl FnOnce(Input) -> Input,
) -> Div {
    field_frame(
        state,
        invalid,
        configure(Input::new(state)),
        FieldChrome::Standard,
    )
}

/// An inline field beside row actions uses a single focus outline.
pub fn compact_field(state: &Entity<InputState>, configure: impl FnOnce(Input) -> Input) -> Div {
    field_frame(
        state,
        false,
        configure(Input::new(state)),
        FieldChrome::Compact,
    )
}

/// A spreadsheet cell uses the surrounding grid for its resting outline.
/// Selection uses a single blue edge, leaving validation in the danger color.
pub fn grid_field(
    state: &Entity<InputState>,
    invalid: bool,
    configure: impl FnOnce(Input) -> Input,
) -> Div {
    field_frame(
        state,
        invalid,
        configure(Input::new(state)),
        FieldChrome::Grid,
    )
}

#[derive(PartialEq, Eq)]
enum FieldChrome {
    Standard,
    Compact,
    Grid,
}

fn field_frame(
    state: &Entity<InputState>,
    invalid: bool,
    input: Input,
    chrome: FieldChrome,
) -> Div {
    div()
        .flex_none()
        .min_w_0()
        .p(px(FIELD_GUTTER))
        .child(Field {
            state: state.clone(),
            input,
            invalid,
            chrome,
        })
}

#[derive(IntoElement)]
struct Field {
    state: Entity<InputState>,
    input: Input,
    invalid: bool,
    chrome: FieldChrome,
}

impl RenderOnce for Field {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.state.read(cx).has_selection_focus(w, cx);
        let theme = cx.theme();
        let controls = palette(cx).controls;
        let hover_group =
            (self.chrome != FieldChrome::Grid && !self.input.is_disabled()).then_some("field");
        let grid = self.chrome == FieldChrome::Grid;
        let flat = grid && !focused && !self.invalid;
        let (edge, alpha) = if self.invalid {
            (theme.danger, if theme.is_dark() { 0.4 } else { 0.2 })
        } else if focused && grid {
            let blue = if theme.is_dark() { 0x60a5fa } else { 0x2563eb };
            (rgb(blue).into(), 0.)
        } else if focused {
            (theme.ring, 0.5)
        } else {
            (
                if flat {
                    transparent_black()
                } else {
                    theme.input
                },
                0.,
            )
        };
        let ring = (focused && self.chrome == FieldChrome::Standard && theme.focus_ring)
            .then_some(edge.opacity(alpha));
        let radius = if grid { px(4.) } else { surface::CONTROL };
        let stroke = if grid { px(1.5) } else { px(1.) };
        let motion = theme.motion_tokens();
        let easing = motion.easing_move.clone();
        let timing = gpui_base::Transition::new(motion.duration_fast)
            .ease(move |t| easing.sample(t).clamp(0., 1.));
        let border = w.with_id(("field", self.state.entity_id()), |w| {
            gpui_base::transition("border-color", edge, timing, w, cx)
        });
        div()
            .id(("field", self.state.entity_id()))
            .group("field")
            .relative()
            .w_full()
            .min_w_0()
            .rounded(radius)
            .when(!flat, |s| {
                s.child(surface::control_background(radius, controls, hover_group))
            })
            // Let the original input own its editor, padding, hit area and focus.
            .child(self.input.appearance(false).border_1())
            .child(surface::outline(radius, stroke, border).inset_0())
            .when_some(ring, |s, color| {
                s.child(surface::outline(surface::CONTROL + BAND, BAND, color))
            })
    }
}
