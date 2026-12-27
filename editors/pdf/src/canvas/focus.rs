use super::*;
use gpui_base::{Spring, spring};

const EDGE_FADE: Spring = Spring::new(Duration::from_millis(110)).with_epsilon(0.002);

fn smoothstep(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

/// Reading preferences and toolbar placement are local to this focus session.
pub(crate) struct FocusMode {
    pub(crate) continuous: bool,
}

impl Editor {
    pub(crate) fn toggle_focus_mode(&mut self, window: &mut Window) -> Result<()> {
        if self.focus_mode.is_some() {
            self.leave_focus_mode();
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            return Ok(());
        }
        if self.word().is_none() {
            self.id()?;
            if !self.continuous() || self.grid {
                self.page_stack.jump();
            }
            self.grid = false;
            self.exit_markup();
            self.tool = Tool::Select;
            self.gesture = None;
            self.painted_page.set(None);
            self.wheel = Default::default();
        }
        self.page_toolbar.focus_position = None;
        self.focus_mode = Some(FocusMode { continuous: true });
        Ok(())
    }

    pub(crate) fn leave_focus_mode(&mut self) {
        let Some(mode) = self.focus_mode.take() else {
            return;
        };
        // The stacked scroll offset is document-relative. A single sheet starts at zero.
        if self.word().is_none() && mode.continuous != self.continuous() {
            self.canvas_scroll.set_offset(Point::default());
            if self.continuous() {
                self.page_stack.jump();
            }
            self.wheel = Default::default();
            self.painted_page.set(None);
        }
    }

    pub(crate) fn page_overlays(
        &self,
        mut paper: Div,
        viewport: Bounds<Pixels>,
        transition: motion::FocusTransition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.count() == 0 && self.focus_mode.is_none() {
            return paper;
        }
        if self.focus_mode.is_none() {
            paper = paper.child(self.canvas_scrollbar());
        }
        if transition.chrome < 1. {
            let max_scroll = if self.continuous() {
                self.page_stack.max_scroll(viewport.size)
            } else {
                self.canvas_scroll.max_offset().y
            };
            let top = -self.canvas_scroll.offset().y;
            paper = self.focus_masks(
                paper,
                1. - transition.chrome,
                viewport.size,
                [top, max_scroll - top],
                window,
                cx,
            );
        }
        self.with_page_toolbar(paper, viewport, window, cx, |opacity, cx| {
            self.page_controls(
                viewport,
                transition.focus_controls,
                transition.controls_opacity.min(opacity),
                cx,
            )
        })
    }

    pub(crate) fn focus_masks(
        &self,
        paper: Div,
        opacity: f32,
        viewport: Size<Pixels>,
        [above, below]: [Pixels; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let fade_height = (viewport.height * 0.065).clamp(px(1.), px(60.));
        let mut strength = |id: &'static str, distance: Pixels| {
            let t = (distance / fade_height).clamp(0., 1.);
            spring(id, smoothstep(t), EDGE_FADE, window, cx) * opacity
        };
        let upper = strength("focus-top-fade", above);
        let lower = strength("focus-bottom-fade", below);
        let canvas = self.colors().canvas;
        paper
            .when(upper > 0., |s| {
                s.child(edge_mask(true, fade_height, upper, canvas))
            })
            .when(lower > 0., |s| {
                s.child(edge_mask(false, fade_height, lower, canvas))
            })
    }
}

fn edge_mask(upper: bool, height: Pixels, strength: f32, background: Rgba) -> Div {
    let mask = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // GPUI has two stops per gradient. Join short gradients so the
            // mask meets the clear page with a gentle, nearly flat slope.
            const BANDS: usize = 8;
            let y = |t: f32| bounds.top() + bounds.size.height * t;
            let color = |t: f32| {
                background.opacity(0.78 * strength * smoothstep(if upper { 1. - t } else { t }))
            };
            for i in 0..BANDS {
                let a = i as f32 / BANDS as f32;
                let b = (i + 1) as f32 / BANDS as f32;
                let band =
                    Bounds::from_corners(point(bounds.left(), y(a)), point(bounds.right(), y(b)));
                let gradient = linear_gradient(
                    180.,
                    linear_color_stop(color(a), 0.),
                    linear_color_stop(color(b), 1.),
                );
                window.paint_quad(fill(band, gradient));
            }
        },
    );
    let id = if upper {
        "focus-fade-top"
    } else {
        "focus-fade-bottom"
    };
    div()
        .debug_selector(move || id.into())
        .absolute()
        .left_0()
        .right_0()
        .h(height)
        .when(upper, |s| s.top_0())
        .when(!upper, |s| s.bottom_0())
        .child(mask.size_full())
}
