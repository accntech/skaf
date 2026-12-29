//! Convert a wheel or trackpad gesture into at most one page turn.
use gpui::{ScrollEvent, TouchPhase, px};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct PageWheel {
    last: Option<Instant>,
    distance: f32,
    turned: bool,
}

impl PageWheel {
    pub fn vertical(&mut self, event: &ScrollEvent) -> i32 {
        let delta = event.delta.pixel_delta(px(48.));
        if delta.y.abs() <= delta.x.abs() {
            return 0;
        }
        self.turn(
            f32::from(delta.y),
            event.touch_phase == TouchPhase::Started,
            Instant::now(),
        )
    }

    pub fn dominant(&mut self, event: &ScrollEvent) -> i32 {
        let delta = event.delta.pixel_delta(px(48.));
        let travel = if delta.y.abs() >= delta.x.abs() {
            delta.y
        } else {
            delta.x
        };
        self.turn(
            f32::from(travel),
            event.touch_phase == TouchPhase::Started,
            Instant::now(),
        )
    }

    fn turn(&mut self, travel: f32, started: bool, now: Instant) -> i32 {
        if travel == 0. {
            return 0;
        }
        if started
            || self
                .last
                .is_none_or(|last| now.duration_since(last) > Duration::from_millis(170))
            || self.distance.signum() != travel.signum()
        {
            self.distance = 0.;
            self.turned = false;
        }
        self.last = Some(now);
        self.distance += travel;
        if self.turned || self.distance.abs() < 38. {
            return 0;
        }
        self.turned = true;
        if self.distance < 0. { 1 } else { -1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_once_until_a_new_gesture_or_direction() {
        let start = Instant::now();
        let mut wheel = PageWheel::default();
        assert_eq!(wheel.turn(-20., true, start), 0);
        assert_eq!(wheel.turn(-20., false, start), 1);
        assert_eq!(wheel.turn(-50., false, start), 0);
        assert_eq!(wheel.turn(40., false, start), -1);
        assert_eq!(
            wheel.turn(40., false, start + Duration::from_millis(171)),
            -1
        );
    }
}
