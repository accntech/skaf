use gpui::{App, Window};
use gpui_base::{Presence, PresenceSample, Transition};
use std::time::Duration;

pub use skaf_ui::motion::{dialog, ease_out, enter, overlay, tween};

pub fn focus_toolbar(open: bool, window: &mut Window, cx: &mut App) -> PresenceSample {
    let duration = Duration::from_millis(if open { 210 } else { 165 });
    Presence::new("focus-toolbar", open)
        .transition(Transition::new(duration).easing(gpui_base::Easing::EaseInOut))
        .sample(window, cx)
}
