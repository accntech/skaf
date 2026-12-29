use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Surface {
    Pdf(DocId),
    Docs(word::WordId),
    Focus,
}

pub(super) struct AutoHide {
    surface: Surface,
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) controls: FocusHandle,
    hide_timer: Option<Task<()>>,
    hide_at: Instant,
    pointer: Option<Point<Pixels>>,
    hovered: bool,
    menu_open: bool,
}

impl Editor {
    pub(super) fn active_page_input(&self) -> &Entity<InputState> {
        self.word()
            .map_or(&self.page_input, word::WordTab::page_input)
    }

    // Start visible on each document. Dropping the old state cancels its timer
    // and releases any hover or menu state left behind by the previous view.
    pub(crate) fn sync_page_toolbar(&mut self, cx: &mut Context<Self>) {
        let reading = &self.prefs.reading;
        let surface = if self.combine_open() || self.grid {
            None
        } else if self.focus_mode.is_some() {
            (!reading.always_show_focus_toolbar).then_some(Surface::Focus)
        } else if reading.auto_hide_page_toolbar {
            self.active_word()
                .map(Surface::Docs)
                .or_else(|| self.pdf_active().map(Surface::Pdf))
        } else {
            None
        };
        if self
            .page_toolbar
            .auto_hide
            .as_ref()
            .map(|state| state.surface)
            == surface
        {
            return;
        }
        self.page_toolbar.auto_hide = surface.map(|surface| AutoHide {
            surface,
            bounds: Default::default(),
            controls: cx.focus_handle(),
            hide_timer: None,
            hide_at: cx.background_executor().now(),
            pointer: None,
            hovered: false,
            menu_open: false,
        });
        self.reveal_page_toolbar(cx);
    }

    pub(super) fn reveal_page_toolbar(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.page_toolbar.auto_hide else {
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
                    let state = editor.page_toolbar.auto_hide.as_mut()?;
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

    pub(crate) fn page_toolbar_menu_changed(
        &mut self,
        open: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.page_toolbar.auto_hide {
            state.menu_open = *open;
            self.reveal_page_toolbar(cx);
        }
    }

    pub(super) fn hover_page_toolbar(
        &mut self,
        over: &bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.page_toolbar.auto_hide {
            state.hovered = *over;
            self.reveal_page_toolbar(cx);
        }
    }

    pub(crate) fn with_page_toolbar(
        &self,
        paper: Div,
        viewport: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
        render: impl FnOnce(f32, &mut Context<Self>) -> Positioner,
    ) -> Div {
        let Some(state) = &self.page_toolbar.auto_hide else {
            return paper.child(render(1., cx));
        };
        let focused = state.controls.contains_focused(window, cx);
        let show = state.hide_timer.is_some()
            || state.hovered
            || cx.has_active_drag()
            || self.active_page_input().focus_handle(cx).is_focused(window)
            || self.page_toolbar.zoom_input.is_some()
            || state.menu_open
            || (window.last_input_was_keyboard() && focused);
        // A dismissed menu can leave pointer focus on its trigger. Keep the
        // document's keyboard shortcuts reachable when that trigger disappears.
        if !show && focused {
            window.focus(&self.focus, cx);
        }
        let opacity = motion::page_toolbar(show, window, cx);
        paper
            .on_mouse_move(cx.listener(move |editor, event: &MouseMoveEvent, _, cx| {
                let Some(state) = &mut editor.page_toolbar.auto_hide else {
                    return;
                };
                let at = event.position;
                if state.pointer.replace(at) == Some(at)
                    || event.dragging()
                    || editor.dialog.is_some()
                {
                    return;
                }
                // The bottom edge always works, even after moving the toolbar.
                if viewport.contains(&at)
                    && (at.y >= viewport.bottom() - px(90.) || state.bounds.get().contains(&at))
                {
                    editor.reveal_page_toolbar(cx);
                }
            }))
            .when(show || opacity > 0., |s| s.child(render(opacity, cx)))
    }
}
