use gpui::{App, Pixels, Point, Window};
use gpui_base::{Easing, Transition};
use std::time::{Duration, Instant};

pub use skaf_ui::motion::{dialog, ease_out, enter, overlay, tween};

pub(crate) fn page_zoom(
    id: impl Into<gpui_base::TransitionId>,
    destination: f32,
    animate: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    gpui_base::spring(
        id,
        destination,
        gpui_base::Spring::new(Duration::from_millis(175))
            .with_epsilon(0.0002)
            .with_travel(animate),
        window,
        cx,
    )
}

pub(crate) enum PageJump {
    Instant,
    Animated {
        from: Point<Pixels>,
        started: Instant,
    },
}

impl PageJump {
    pub fn animated(from: Point<Pixels>, cx: &App) -> Self {
        Self::Animated {
            from,
            started: cx.background_executor().now(),
        }
    }

    /// Sample against the current layout so a resize can change the destination.
    pub fn offset(&self, target: Point<Pixels>, window: &Window, cx: &App) -> Point<Pixels> {
        const DURATION: Duration = Duration::from_millis(240);
        let Self::Animated { from, started } = *self else {
            return target;
        };
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(started);
        if cx.reduce_motion() || elapsed >= DURATION || from == target {
            return target;
        }
        let t = Easing::EaseInOut.sample(elapsed.as_secs_f32() / DURATION.as_secs_f32());
        window.request_animation_frame();
        from + (target - from) * t
    }
}

pub(crate) struct FocusTransition {
    pub chrome: f32,
    pub focus_controls: bool,
    pub controls_opacity: f32,
}

pub(crate) fn focus_transition(focus: bool, window: &mut Window, cx: &mut App) -> FocusTransition {
    // One reversible clock. Ease the workspace over the whole slide and each
    // set of page controls over its own half, swapping at zero opacity.
    let progress: f32 = gpui_base::transition(
        "focus-progress",
        if focus { 1. } else { 0. },
        Transition::new(Duration::from_millis(210)).easing(Easing::Linear),
        window,
        cx,
    );
    FocusTransition {
        chrome: 1. - Easing::EaseInOut.sample(progress),
        focus_controls: progress >= 0.5,
        controls_opacity: Easing::EaseInOut.sample((2. * progress - 1.).abs()),
    }
}

pub fn page_toolbar(open: bool, window: &mut Window, cx: &mut App) -> f32 {
    // Start visible so entering Focus Mode only animates the workspace transition.
    let duration = Duration::from_millis(if open { 210 } else { 165 });
    gpui_base::transition(
        "page-toolbar-visibility",
        if open { 1. } else { 0. },
        Transition::new(duration).easing(Easing::EaseInOut),
        window,
        cx,
    )
}
