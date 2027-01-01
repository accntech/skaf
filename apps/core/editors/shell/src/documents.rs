//! Tab strip state and overflow rendering independent of editor type.
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
pub const FADE_WIDTH: f32 = 16.;

#[derive(Clone, Default)]
pub struct Overflow(Rc<Cell<OverflowState>>);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum OverflowState {
    #[default]
    Fits,
    Overflows,
}

impl Overflow {
    pub fn get(&self) -> bool {
        self.0.get() == OverflowState::Overflows
    }

    fn update(&self, needed: bool) -> bool {
        let next = if needed { OverflowState::Overflows } else { OverflowState::Fits };
        self.0.replace(next) != next
    }
}

pub struct DocumentStrip<Id> {
    pub pinned: std::collections::HashSet<Id>,
    pub scroll: ScrollHandle,
    pub pin_scroll: ScrollHandle,
    pub overflow: Overflow,
    pub last_layout: Option<(usize, Pixels, usize)>,
}

impl<Id> Default for DocumentStrip<Id> {
    fn default() -> Self {
        Self {
            pinned: Default::default(),
            scroll: Default::default(),
            pin_scroll: Default::default(),
            overflow: Default::default(),
            last_layout: None,
        }
    }
}

impl<Id> DocumentStrip<Id> {
    pub fn edges(&self, reserved: Pixels, hidden_pins: bool, color: Rgba) -> impl IntoElement + use<Id> {
        let scroll = self.scroll.clone();
        let overflow = self.overflow.clone();
        // Paint after the viewport so both fades track the current scroll position
        // without intercepting pointer events on the tabs beneath them.
        canvas(
            move |_, window, _| {
                let limit = scroll.max_offset().x;
                // Compare with the full strip so the button can't cause its own overflow.
                let needed = hidden_pins || limit > reserved;
                if overflow.update(needed) {
                    window.request_animation_frame();
                }
                (scroll.bounds(), -scroll.offset().x, limit)
            },
            move |_, (bounds, left, limit), window, _| {
                let width = px(FADE_WIDTH).min(bounds.size.width * 0.5);
                for (distance, x, angle) in [(left, bounds.left(), 90.), (limit - left, bounds.right() - width, 270.)] {
                    if distance > px(0.) && width > px(0.) {
                        let strength = (distance / width).min(1.);
                        let fade = linear_gradient(angle, linear_color_stop(color.opacity(strength), 0.), linear_color_stop(color.opacity(0.), 1.));
                        let area = Bounds::new(point(x, bounds.top()), size(width, bounds.size.height));
                        window.paint_quad(fill(area, fade));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }
}
