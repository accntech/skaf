use super::*;

pub(super) struct FocusToolbarVisibility {
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) controls: FocusHandle,
    reveal: ToolbarReveal,
    pointer: Option<Point<Pixels>>,
    hovered: bool,
    pub(super) menu_open: bool,
}

enum ToolbarReveal {
    Inactive,
    Until { deadline: Instant, _timer: Task<()> },
}

impl ToolbarReveal {
    fn active(&self) -> bool {
        matches!(self, Self::Until { .. })
    }

    fn on_timer(&mut self, now: Instant) -> Option<Instant> {
        match self {
            Self::Until { deadline, .. } if *deadline > now => Some(*deadline),
            Self::Until { .. } | Self::Inactive => {
                *self = Self::Inactive;
                None
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FullscreenToolbarMotion {
    Settled { fullscreen: bool },
    Transitioning { fullscreen: bool, started: Instant },
}

impl FullscreenToolbarMotion {
    const DURATION: Duration = Duration::from_millis(180);

    fn observe(self, fullscreen: bool, now: Instant) -> Option<Self> {
        let previous = match self {
            Self::Settled { fullscreen } | Self::Transitioning { fullscreen, .. } => fullscreen,
        };
        (previous != fullscreen).then_some(Self::Transitioning { fullscreen, started: now })
    }

    fn sample(self, now: Instant) -> (Self, Option<f32>) {
        let Self::Transitioning { fullscreen, started } = self else {
            return (self, None);
        };
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= Self::DURATION {
            (Self::Settled { fullscreen }, None)
        } else {
            (self, Some(elapsed.as_secs_f32() / Self::DURATION.as_secs_f32()))
        }
    }
}

impl Editor {
    pub(crate) fn sync_focus_toolbar_visibility(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(next) = self.toolbar_fullscreen_motion.get().observe(
            window.is_fullscreen(),
            cx.background_executor().now(),
        ) {
            self.toolbar_fullscreen_motion.set(next);
            self.reveal_focus_toolbar(cx);
        }
        if let Some(mode) = self.focus_mode_mut()
            && mode.toolbar.is_none()
        {
            mode.toolbar = Some(FocusToolbarVisibility {
                bounds: Default::default(),
                controls: cx.focus_handle(),
                reveal: ToolbarReveal::Inactive,
                pointer: None,
                hovered: false,
                menu_open: false,
            });
            self.reveal_focus_toolbar(cx);
        }
    }

    pub(super) fn fullscreen_toolbar_progress(&self, window: &mut Window, cx: &App) -> f32 {
        let (motion, progress) = self.toolbar_fullscreen_motion.get().sample(cx.background_executor().now());
        self.toolbar_fullscreen_motion.set(motion);
        if let Some(progress) = progress.filter(|_| !cx.reduce_motion()) {
            window.request_animation_frame();
            motion::ease_out(progress)
        } else {
            1.
        }
    }

    fn focus_toolbar_visibility_mut(&mut self) -> Option<&mut FocusToolbarVisibility> {
        self.focus_mode_mut()?.toolbar.as_mut()
    }

    pub(super) fn reveal_focus_toolbar(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.focus_toolbar_visibility_mut() else {
            return;
        };
        // Pointer movement extends a single timer, including while dragging the grip.
        let deadline = cx.background_executor().now() + Duration::from_millis(2200);
        if let ToolbarReveal::Until {
            deadline: current, ..
        } = &mut state.reveal
        {
            *current = deadline;
            return;
        }
        cx.notify();
        let timer = cx.spawn(async move |this, cx| {
            let mut deadline = deadline;
            loop {
                let executor = cx.background_executor();
                executor
                    .timer(deadline.saturating_duration_since(executor.now()))
                    .await;
                let Ok(Some(next)) = this.update(cx, |editor, cx| {
                    let state = editor.focus_toolbar_visibility_mut()?;
                    let next = state.reveal.on_timer(cx.background_executor().now());
                    if next.is_none() {
                        cx.notify();
                    }
                    next
                }) else {
                    break;
                };
                deadline = next;
            }
        });
        state.reveal = ToolbarReveal::Until {
            deadline,
            _timer: timer,
        };
    }

    pub(crate) fn focus_toolbar_pointer_moved(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.dragging() || self.dialog.is_some() {
            return;
        }
        let Some(state) = self.focus_toolbar_visibility_mut() else {
            return;
        };
        let at = event.position;
        let viewport = Bounds::new(Point::default(), window.viewport_size());
        if state.pointer.replace(at) != Some(at)
            && viewport.contains(&at)
            && (at.y >= viewport.bottom() - px(90.) || state.bounds.get().contains(&at))
        {
            self.reveal_focus_toolbar(cx);
        }
    }

    pub(super) fn hover_focus_toolbar(
        &mut self,
        hovered: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.focus_toolbar_visibility_mut() {
            state.hovered = *hovered;
            self.reveal_focus_toolbar(cx);
        }
    }

    pub(super) fn focus_toolbar_menu_changed(
        &mut self,
        open: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.focus_toolbar_visibility_mut() {
            state.menu_open = *open;
            self.reveal_focus_toolbar(cx);
        }
    }

    pub(super) fn focus_toolbar_opacity(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<f32> {
        let show = self
            .focus_mode()
            .and_then(|mode| mode.toolbar.as_ref())
            .is_some_and(|state| {
                let focused = state.controls.contains_focused(window, cx);
                let show = state.reveal.active()
                    || state.hovered
                    || cx.has_active_drag()
                    || state.menu_open
                    || self.zoom_input.is_some()
                    || self.active_page_input().focus_handle(cx).is_focused(window)
                    || (focused && window.last_input_was_keyboard());
                if !show && focused && self.dialog.is_none() {
                    window.focus(&self.focus, cx);
                }
                show
            });
        let opacity = motion::tween(
            "focus-toolbar-visibility",
            if show { 1. } else { 0. },
            180,
            window,
            cx,
        );
        (show || opacity > 0.).then_some(opacity)
    }
}
