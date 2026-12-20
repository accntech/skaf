use super::*;
use gpui_base::{Spring, spring};

const EDGE_FADE: Spring = Spring::new(Duration::from_millis(110)).with_epsilon(0.002);

fn smoothstep(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

/// Reading preferences and toolbar placement are local to this focus session.
pub(crate) struct FocusMode {
    pub(crate) continuous: bool,
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) controls: FocusHandle,
    hide_timer: Option<Task<()>>,
    hide_at: Instant,
    pointer: Option<Point<Pixels>>,
    hovered: bool,
    pub(super) menu_open: bool,
}

impl Editor {
    pub(crate) fn toggle_focus_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.id()?;
        if self.focus_mode.is_some() {
            self.leave_focus_mode();
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            return Ok(());
        }
        if !self.continuous() || self.grid {
            self.page_stack.jump();
        }
        self.grid = false;
        self.exit_markup();
        self.tool = Tool::Select;
        self.gesture = None;
        self.painted_page.set(None);
        self.wheel = Default::default();
        self.page_toolbar.focus_position = None;
        self.focus_mode = Some(FocusMode {
            continuous: true,
            bounds: Default::default(),
            controls: cx.focus_handle(),
            hide_timer: None,
            hide_at: cx.background_executor().now(),
            pointer: None,
            hovered: false,
            menu_open: false,
        });
        self.reveal_focus_toolbar(cx);
        Ok(())
    }

    pub(crate) fn leave_focus_mode(&mut self) {
        let Some(mode) = self.focus_mode.take() else {
            return;
        };
        // The stacked scroll offset is document-relative. A single sheet starts at zero.
        if mode.continuous != self.continuous() {
            self.canvas_scroll.set_offset(Point::default());
            if self.continuous() {
                self.page_stack.jump();
            }
            self.wheel = Default::default();
            self.painted_page.set(None);
        }
    }

    pub(super) fn reveal_focus_toolbar(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.focus_mode else {
            return;
        };
        // Pointer movement extends a single timer, including while dragging the grip.
        mode.hide_at = cx.background_executor().now() + Duration::from_millis(2200);
        if mode.hide_timer.is_some() {
            return;
        }
        cx.notify();
        let mut deadline = mode.hide_at;
        mode.hide_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let executor = cx.background_executor();
                executor
                    .timer(deadline.saturating_duration_since(executor.now()))
                    .await;
                let Ok(Some(next)) = this.update(cx, |editor, cx| {
                    let mode = editor.focus_mode.as_mut()?;
                    if mode.hide_at > cx.background_executor().now() {
                        return Some(mode.hide_at);
                    }
                    mode.hide_timer = None;
                    cx.notify();
                    None
                }) else {
                    break;
                };
                deadline = next;
            }
        }));
    }

    pub(super) fn hover_focus_toolbar(
        &mut self,
        over: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mode) = &mut self.focus_mode {
            mode.hovered = *over;
            self.reveal_focus_toolbar(cx);
        }
    }

    fn track_focus_pointer(
        &mut self,
        event: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mode) = &mut self.focus_mode else {
            return;
        };
        let at = event.position;
        if mode.pointer.replace(at) == Some(at) || event.dragging() || self.dialog.is_some() {
            return;
        }
        // The bottom edge always works, even when the dock was moved and faded away.
        if at.y >= w.viewport_size().height - px(90.) || mode.bounds.get().contains(&at) {
            self.reveal_focus_toolbar(cx);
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
        let show = self.focus_mode.as_ref().is_some_and(|mode| {
            self.prefs.reading.always_show_focus_toolbar
                || mode.hide_timer.is_some()
                || mode.hovered
                || cx.has_active_drag()
                || self.page_input.focus_handle(cx).is_focused(window)
                || self.page_toolbar.zoom_input.is_some()
                || mode.menu_open
                || (window.last_input_was_keyboard() && mode.controls.contains_focused(window, cx))
        });
        let toolbar = motion::focus_toolbar(show, window, cx);
        if self.focus_mode.is_some() {
            paper = paper.on_mouse_move(cx.listener(Self::track_focus_pointer));
        } else {
            paper = paper.child(self.canvas_scrollbar(self.colors()));
        }
        if transition.chrome < 1. {
            paper = self.focus_masks(paper, 1. - transition.chrome, viewport.size, window, cx);
        }
        let focus = transition.focus_controls;
        let opacity = transition.controls_opacity;
        paper.when(!focus || toolbar.should_render(), |s| {
            let opacity = if focus {
                opacity.min(toolbar.progress)
            } else {
                opacity
            };
            s.child(self.page_controls(viewport, focus, opacity, cx))
        })
    }

    fn focus_masks(
        &self,
        paper: Div,
        opacity: f32,
        viewport: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let max_scroll = if self.continuous() {
            self.page_stack.max_scroll(viewport)
        } else {
            self.canvas_scroll.max_offset().y
        };
        let top = -self.canvas_scroll.offset().y;
        let fade_height = (viewport.height * 0.065).clamp(px(1.), px(60.));
        let mut strength = |id: &'static str, distance: Pixels| {
            let t = (distance / fade_height).clamp(0., 1.);
            spring(id, smoothstep(t), EDGE_FADE, window, cx) * opacity
        };
        let upper = strength("focus-top-fade", top);
        let lower = strength("focus-bottom-fade", max_scroll - top);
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
