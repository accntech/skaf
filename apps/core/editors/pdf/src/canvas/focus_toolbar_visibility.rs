use super::*;

pub(super) struct FocusToolbarVisibility {
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) controls: FocusHandle,
    hide_timer: Option<Task<()>>,
    hide_at: Instant,
    pointer: Option<Point<Pixels>>,
    hovered: bool,
    pub(super) menu_open: bool,
}

impl Editor {
    pub(crate) fn sync_focus_toolbar_visibility(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let fullscreen = window.is_fullscreen();
        if self.toolbar_fullscreen != fullscreen {
            self.toolbar_fullscreen = fullscreen;
            self.toolbar_fullscreen_started = Some(cx.background_executor().now());
            self.reveal_focus_toolbar(cx);
        }
        if let Some(mode) = &mut self.focus_mode
            && mode.toolbar.is_none()
        {
            mode.toolbar = Some(FocusToolbarVisibility {
                bounds: Default::default(),
                controls: cx.focus_handle(),
                hide_timer: None,
                hide_at: cx.background_executor().now(),
                pointer: None,
                hovered: false,
                menu_open: false,
            });
            self.reveal_focus_toolbar(cx);
        }
    }

    pub(super) fn fullscreen_toolbar_progress(&self, window: &mut Window, cx: &App) -> f32 {
        let Some(start) = self.toolbar_fullscreen_started else {
            return 1.;
        };
        let duration = Duration::from_millis(180);
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(start);
        if cx.reduce_motion() || elapsed >= duration {
            return 1.;
        }
        window.request_animation_frame();
        motion::ease_out(elapsed.as_secs_f32() / duration.as_secs_f32())
    }

    fn focus_toolbar_visibility_mut(&mut self) -> Option<&mut FocusToolbarVisibility> {
        self.focus_mode.as_mut()?.toolbar.as_mut()
    }

    pub(super) fn reveal_focus_toolbar(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.focus_toolbar_visibility_mut() else {
            return;
        };
        // Pointer movement extends a single timer, including while dragging the grip.
        state.hide_at = cx.background_executor().now() + Duration::from_millis(2200);
        if state.hide_timer.is_some() {
            return;
        }
        cx.notify();
        let mut deadline = state.hide_at;
        state.hide_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let executor = cx.background_executor();
                executor
                    .timer(deadline.saturating_duration_since(executor.now()))
                    .await;
                let Ok(Some(next)) = this.update(cx, |editor, cx| {
                    let state = editor.focus_toolbar_visibility_mut()?;
                    if state.hide_at > cx.background_executor().now() {
                        return Some(state.hide_at);
                    }
                    state.hide_timer = None;
                    cx.notify();
                    None
                }) else {
                    break;
                };
                deadline = next;
            }
        }));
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
            .focus_mode
            .as_ref()
            .and_then(|mode| mode.toolbar.as_ref())
            .is_some_and(|state| {
                let focused = state.controls.contains_focused(window, cx);
                let show = state.hide_timer.is_some()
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
