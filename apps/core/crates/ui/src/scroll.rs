//! Shared scroll motion. Keep the logical offset in bounds so scrollbars, focus
//! navigation and virtual lists never have to account for elastic displacement.
use super::*;
use gpui_base::{ScrollBounce, ScrollBounceMotion, animation::cubic_bezier};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// One axis of discrete scrolling. Precise gestures already carry OS momentum.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScrollMotion(MotionPhase);

#[derive(Clone, Debug, Default, PartialEq)]
enum MotionPhase {
    #[default]
    Idle,
    Animating(Segment),
}

#[derive(Clone, Debug, PartialEq)]
struct Segment {
    from: Pixels,
    target: Pixels,
    last: Pixels,
    started: Instant,
    seconds: f32,
    first_y: f32,
}

impl Segment {
    fn progress(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.started).as_secs_f32() / self.seconds
    }

    fn ease(&self, t: f32) -> f32 {
        cubic_bezier(0.42, self.first_y, 0.58, 1.)(t)
    }

    fn position(&self, now: Instant) -> Pixels {
        self.from + (self.target - self.from) * self.ease(self.progress(now))
    }

    fn velocity(&self, now: Instant) -> f32 {
        let t = self.progress(now);
        if t >= 1. {
            return 0.;
        }
        // Only evaluate the slope on retarget, using the same curve as paint.
        let lo = (t - 0.001).max(0.);
        let hi = (t + 0.001).min(1.);
        let slope = (self.ease(hi) - self.ease(lo)) / (hi - lo);
        slope * (self.target - self.from).as_f32() / self.seconds
    }
}

// Chromium's ScrollOffsetAnimationCurve shortens long wheel movements from
// 200 ms at 120 px to 100 ms at 480 px. Keyboard steps use a fixed 150 ms.
fn wheel_seconds(distance: f32) -> f32 {
    0.2 - (distance.abs() - 120.).clamp(0., 360.) / 3600.
}

impl ScrollMotion {
    pub fn cancel(&mut self) {
        self.0 = MotionPhase::Idle;
    }

    pub fn is_active(&self) -> bool {
        matches!(self.0, MotionPhase::Animating(_))
    }

    pub fn key_step(&mut self, offset: Pixels, limit: Pixels, delta: Pixels, now: Instant) {
        self.step(offset, limit, delta, now, |_| 0.15);
    }

    fn step(
        &mut self,
        offset: Pixels,
        limit: Pixels,
        delta: Pixels,
        now: Instant,
        duration: fn(f32) -> f32,
    ) {
        let prior = match &self.0 {
            MotionPhase::Animating(segment) if segment.last == offset => Some(segment),
            _ => None,
        };
        let base = prior.map_or(offset, |s| s.target);
        let target = (base + delta).clamp(-limit, px(0.));
        if target == offset {
            self.cancel();
            return;
        }
        if target == base {
            return;
        }
        // Events may arrive faster than frames. Include travel since the last draw.
        let from = prior
            .map_or(offset, |s| s.position(now))
            .clamp(-limit, px(0.));
        let distance = (target - from).as_f32();
        // Match the incoming velocity on repeated steps. A reversal starts
        // from rest, and a short remaining distance must never overshoot.
        let speed = prior
            .filter(|_| distance != 0.)
            .map_or(0., |s| s.velocity(now) / distance)
            .max(0.);
        let mut seconds = duration(distance);
        if speed > 0. {
            seconds = seconds.min(2.5 / speed);
        }
        self.0 = MotionPhase::Animating(Segment {
            from,
            target,
            last: offset,
            started: now,
            seconds,
            first_y: (0.42 * speed * seconds).min(1.),
        });
    }

    pub fn sample(&mut self, offset: Pixels, limit: Pixels, now: Instant) -> Pixels {
        let MotionPhase::Animating(segment) = &mut self.0 else {
            return offset;
        };
        // A scrollbar drag, focus reveal or programmatic jump owns the new position.
        if segment.last != offset || limit <= px(0.) {
            self.cancel();
            return offset;
        }
        let next = segment.position(now).clamp(-limit, px(0.));
        segment.last = next;
        if segment.progress(now) >= 1. || next == segment.target.clamp(-limit, px(0.)) {
            let target = segment.target.clamp(-limit, px(0.));
            self.cancel();
            return target;
        }
        next
    }
}

/// Give an untracked viewport its own persistent scroll handle.
#[derive(IntoElement)]
struct Untracked(Stateful<Div>);

impl RenderOnce for Untracked {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(id) = Element::id(&self.0) else {
            return self.0.into_any_element();
        };
        let handle = w.use_keyed_state((id, "handle"), cx, |_, _| ScrollHandle::new());
        let handle = handle.read(cx);
        smooth_scroll_with(self.0.track_scroll(handle), handle).into_any_element()
    }
}

pub fn smooth_scroll(viewport: Stateful<Div>) -> impl IntoElement {
    Untracked(viewport)
}

/// Wrap a viewport already tracking this handle. Keep fixed scrollbars outside.
pub fn smooth_scroll_with(viewport: impl Element, handle: &ScrollHandle) -> ScrollArea {
    ScrollArea {
        id: viewport.id(),
        handle: handle.clone(),
        child: viewport.into_any_element(),
        on_input: None,
        reveal_x: None,
    }
}

type Input = Box<dyn Fn(&ScrollEvent, &mut Window, &mut App)>;
type Motion = Rc<RefCell<Point<ScrollMotion>>>;

#[derive(IntoElement)]
pub struct ScrollArea {
    id: Option<ElementId>,
    handle: ScrollHandle,
    child: AnyElement,
    on_input: Option<Input>,
    reveal_x: Option<(usize, Pixels)>,
}

impl ScrollArea {
    /// Reveal a child on this frame's layout, leaving room for edge fades when possible.
    pub fn reveal_horizontal_item(mut self, index: usize, margin: Pixels) -> Self {
        self.reveal_x = Some((index, margin));
        self
    }

    /// Let a document cancel navigation or call `prevent_default` to consume the gesture.
    pub fn on_input(
        mut self,
        callback: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_input = Some(Box::new(callback));
        self
    }
}

impl RenderOnce for ScrollArea {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(id) = self.id else {
            return self.child;
        };
        let motion = w.use_keyed_state((id.clone(), "motion"), cx, |_, _| Motion::default());
        ScrollBounce::new(
            (id, "gesture"),
            &self.handle,
            WheelView {
                handle: self.handle.clone(),
                motion: motion.read(cx).clone(),
                child: self.child,
                on_input: self.on_input,
                reveal_x: self.reveal_x,
            },
        )
        .enabled(!cx.has_active_drag())
        .motion(
            ScrollBounceMotion::default()
                .with_tracking(0.14)
                .with_max_stretch(32.)
                .with_response(Duration::from_millis(430))
                .without_momentum(),
        )
        .into_any_element()
    }
}

struct WheelView {
    handle: ScrollHandle,
    motion: Motion,
    child: AnyElement,
    on_input: Option<Input>,
    reveal_x: Option<(usize, Pixels)>,
}

impl Element for WheelView {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("wheel".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        {
            let mut axes = self.motion.borrow_mut();
            if cx.reduce_motion() || cx.has_active_drag() {
                *axes = Point::default();
                if let Some((index, _)) = self.reveal_x.take() {
                    self.handle.scroll_to_item(index);
                }
            } else if axes.x.is_active() || axes.y.is_active() {
                let offset = self.handle.offset();
                let limit = self.handle.max_offset();
                let now = cx.background_executor().now();
                let next = point(
                    axes.x.sample(offset.x, limit.x, now),
                    axes.y.sample(offset.y, limit.y, now),
                );
                if next != offset {
                    self.handle.set_offset(next);
                }
                // Virtualized parents read the offset before this child requests layout.
                if next != offset || axes.x.is_active() || axes.y.is_active() {
                    w.request_animation_frame();
                }
            }
        }
        (self.child.request_layout(w, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        w: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hitbox = w.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(w, cx);
        // The child's width can change when selected. Use the freshly measured
        // bounds and the same motion as wheel input so a gesture can take over.
        if let Some((index, margin)) = self.reveal_x
            && let Some(item) = self.handle.bounds_for_item(index)
        {
            let offset = self.handle.offset().x;
            let limit = self.handle.max_offset().x;
            let inset = margin.min(((bounds.size.width - item.size.width) * 0.5).max(px(0.)));
            let target = offset
                .min(bounds.right() - item.right() - inset)
                .max(bounds.left() - item.left() + inset);
            let mut axes = self.motion.borrow_mut();
            axes.x.cancel();
            axes.x.key_step(
                offset,
                limit,
                target - offset,
                cx.background_executor().now(),
            );
            if axes.x.is_active() {
                w.request_animation_frame();
            }
        }
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        w: &mut Window,
        cx: &mut App,
    ) {
        // A click can start a selection or scrollbar drag. Stop the pending
        // wheel travel before the pressed control changes its position.
        let state = &self.motion;
        if state.borrow().x.is_active() || state.borrow().y.is_active() {
            let state = state.clone();
            let view = w.current_view();
            w.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    *state.borrow_mut() = Point::default();
                    cx.notify(view);
                }
            });
        }
        // Register after nested viewports but before ScrollBounce consumes
        // precise events. The innermost scrollable child gets first choice.
        self.child.paint(w, cx);
        let state = state.clone();
        let handle = self.handle.clone();
        let hitbox = hitbox.id;
        let view = w.current_view();
        let on_input = self.on_input.take();
        w.on_mouse_event(move |event: &ScrollEvent, phase, w, cx| {
            if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(w) {
                return;
            }
            let precise = event.delta.precise();
            let animate = !cx.reduce_motion() && !cx.has_active_drag();
            if precise || !animate {
                *state.borrow_mut() = Point::default();
            }
            let delta = event.delta.pixel_delta(w.line_height());
            if delta == Point::default() {
                return;
            }
            if let Some(listener) = &on_input {
                listener(event, w, cx);
                if w.default_prevented() {
                    *state.borrow_mut() = Point::default();
                    cx.stop_propagation();
                    return;
                }
            }
            let limit = handle.max_offset();
            let horizontal =
                limit.x > px(0.) && (limit.y <= px(0.) || delta.x.abs() > delta.y.abs());
            let axis = if horizontal {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            // The native gesture engine owns vertical pixel input, including
            // momentum, direction changes and release at the document edges.
            let amount = if horizontal && delta.x == px(0.) && !precise {
                delta.y
            } else {
                delta.along(axis)
            };
            if precise || !animate {
                let offset = handle.offset();
                if !horizontal || amount == px(0.) {
                    return;
                }
                let x = (offset.x + amount).clamp(-limit.x, px(0.));
                handle.set_offset(point(x, offset.y));
            } else if limit.along(axis) > px(0.) && amount != px(0.) {
                let mut axes = state.borrow_mut();
                let wheel = if horizontal { &mut axes.x } else { &mut axes.y };
                let offset = handle.offset().along(axis);
                let limit = limit.along(axis);
                // At rest against an edge there is no wheel travel to animate.
                // Let the native handler finish any gesture it still owns and
                // hand off further input to the enclosing scroll area.
                if !wheel.is_active() && (offset + amount).clamp(-limit, px(0.)) == offset {
                    return;
                }
                wheel.step(
                    offset,
                    limit,
                    amount,
                    cx.background_executor().now(),
                    wheel_seconds,
                );
            } else {
                return;
            }
            cx.stop_propagation();
            cx.notify(view);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, ScrollMotion, px, wheel_seconds};

    #[test]
    fn discrete_scroll_uses_css_ease_in_out_and_input_specific_timing() {
        let mut motion = ScrollMotion::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let limit = px(1000.);
        motion.step(px(0.), limit, px(-100.), start, wheel_seconds);
        let quarter = motion.sample(px(0.), limit, at(50));
        assert!((quarter - px(-12.916)).abs() < px(0.01));
        let half = motion.sample(quarter, limit, at(100));
        assert_eq!(half, px(-50.));
        assert_eq!(motion.sample(half, limit, at(200)), px(-100.));
        assert!(!motion.is_active());

        for (distance, ms) in [(300., 150), (500., 100)] {
            motion.step(px(0.), limit, px(-distance), start, wheel_seconds);
            assert_eq!(motion.sample(px(0.), limit, at(ms)), px(-distance));
            assert!(!motion.is_active());
        }
        motion.key_step(px(0.), limit, px(-40.), start);
        assert_eq!(motion.sample(px(0.), limit, at(75)), px(-20.));
        assert_eq!(motion.sample(px(-20.), limit, at(150)), px(-40.));
    }

    #[test]
    fn wheel_retargets_between_frames_and_yields_to_external_changes() {
        let mut motion = ScrollMotion::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let limit = px(200.);
        motion.step(px(0.), limit, px(-100.), start, wheel_seconds);
        motion.step(px(0.), limit, px(-100.), at(100), wheel_seconds);
        let midway = motion.sample(px(0.), limit, at(100));
        assert_eq!(midway, px(-50.));
        let next = motion.sample(midway, limit, at(101));
        assert!((next - midway + px(0.862)).abs() < px(0.02));
        // Repeated input at the pending boundary must not prolong travel.
        motion.step(next, limit, px(-100.), at(220), wheel_seconds);
        assert_eq!(motion.sample(next, limit, at(300)), -limit);
        motion.step(-limit, limit, px(100.), at(300), wheel_seconds);
        let middle = motion.sample(-limit, limit, at(400));
        motion.step(middle, limit, px(-100.), at(400), wheel_seconds);
        assert!(motion.sample(middle, limit, at(410)) < middle);
        assert_eq!(motion.sample(px(-10.), limit, at(500)), px(-10.));
        assert!(!motion.is_active());
    }
}
