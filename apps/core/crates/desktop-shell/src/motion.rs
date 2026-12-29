use gpui::{App, Pixels, Point, Window};
use gpui_base::{Easing, Transition};
use std::time::{Duration, Instant};

pub use ::ui::motion::{dialog, ease_out, enter, overlay, tween};

pub fn page_zoom(id: impl Into<gpui_base::TransitionId>, destination: f32, animate: bool, window: &mut Window, cx: &mut App) -> f32 {
    gpui_base::spring(id, destination, gpui_base::Spring::new(Duration::from_millis(175)).with_epsilon(0.0002).with_travel(animate), window, cx)
}

pub enum PageJump {
    Instant,
    Animated { from: Point<Pixels>, started: Instant },
}

impl PageJump {
    pub fn animated(from: Point<Pixels>, cx: &App) -> Self {
        Self::Animated { from, started: cx.background_executor().now() }
    }

    /// Sample against the current layout so a resize can change the destination.
    pub fn offset(&self, target: Point<Pixels>, window: &Window, cx: &App) -> Point<Pixels> {
        const DURATION: Duration = Duration::from_millis(240);
        let Self::Animated { from, started } = *self else {
            return target;
        };
        let elapsed = cx.background_executor().now().saturating_duration_since(started);
        if cx.reduce_motion() || elapsed >= DURATION || from == target {
            return target;
        }
        let t = Easing::EaseInOut.sample(elapsed.as_secs_f32() / DURATION.as_secs_f32());
        window.request_animation_frame();
        from + (target - from) * t
    }
}

pub struct FocusTransition {
    pub chrome: f32,
    pub focus_controls: bool,
    pub toolbar_reveal: f32,
}

impl FocusTransition {
    pub fn dock_height(&self) -> f32 {
        if self.focus_controls { 0. } else { crate::controls::PAGE_TOOLBAR_HEIGHT * self.toolbar_reveal }
    }
}

pub fn focus_transition(focus: bool, window: &mut Window, cx: &mut App) -> FocusTransition {
    // Swap the controls at the midpoint, when both presentations are hidden.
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
        toolbar_reveal: Easing::EaseInOut.sample((2. * progress - 1.).abs()),
    }
}
