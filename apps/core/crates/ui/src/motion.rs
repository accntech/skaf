//! Motion runs on GPUI's frame clock. Both animation APIs adopt the final
//! state immediately when the system requests reduced motion.
use gpui::{Animation, App, Window};
use gpui_base::{MotionValue, Presence, PresenceSample, Transition, TransitionId};
use std::time::Duration;

pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t).powi(4)
}

pub fn enter(ms: u64) -> Animation {
    Animation::new(Duration::from_millis(ms)).with_easing(ease_out)
}

pub fn tween(
    id: impl Into<TransitionId>,
    value: f32,
    ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    gpui_base::transition(
        id,
        value,
        Transition::new(Duration::from_millis(ms)).ease(ease_out),
        window,
        cx,
    )
}

pub fn overlay(id: &'static str, open: bool, window: &mut Window, cx: &mut App) -> PresenceSample {
    Presence::new(id, open)
        .transition(Transition::new(Duration::from_millis(195)).ease(ease_out))
        .sample(window, cx)
}

pub fn dialog(open: bool, window: &mut Window, cx: &mut App) -> f32 {
    let timing = if open {
        Transition::new(Duration::from_millis(195)).ease(ease_out)
    } else {
        Transition::new(Duration::from_millis(125)).ease(|t| t * t)
    };
    // A value transition samples the previous easing before reversing direction.
    gpui_base::transition(
        "dialog-visibility",
        if open { 1. } else { 0. },
        timing,
        window,
        cx,
    )
}

pub fn collapsible(
    id: impl Into<TransitionId>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) -> MotionValue<f32> {
    let timing =
        Transition::new(Duration::from_millis(if open { 195 } else { 150 })).ease(ease_out);
    gpui_base::transition_with_status(id, if open { 1. } else { 0. }, timing, window, cx)
}
