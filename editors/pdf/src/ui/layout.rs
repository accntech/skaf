use super::*;
use skaf_ui::chrome::{TITLEBAR_HEIGHT, TOOLBAR_HEIGHT};

impl Editor {
    fn compact_drawer(
        content: impl IntoElement,
        width: f32,
        right: bool,
        progress: f32,
    ) -> Stateful<Div> {
        let id = if right { "right-drawer" } else { "left-drawer" };
        let offset = px(-(width + 16.) * (1. - progress));
        row()
            .id(id)
            .debug_selector(move || id.into())
            .absolute()
            .top_0()
            .bottom_0()
            .when(right, |s| s.right(offset))
            .when(!right, |s| s.left(offset))
            .occlude()
            .items_stretch()
            .shadow_lg()
            .child(content)
    }
}

/// Measurements shared by the canvas and its animated side panels for one frame.
pub(super) struct WorkspaceLayout {
    pub(super) width: f32,
    pub(super) focus: bool,
    inline_organizer: bool,
    show_left: bool,
    nav_width: f32,
    inspector_width: f32,
    left_space: f32,
    right_space: f32,
    final_width: f32,
    canvas_width: f32,
    drawer_open: bool,
    navigation_progress: Option<f32>,
    inspector_progress: Option<f32>,
    header_height: f32,
    body_height: f32,
}

impl Editor {
    pub(super) fn workspace_layout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WorkspaceLayout {
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let compact = compact_workspace(width);
        let focus = self.focus_mode.is_some() && self.active.is_some() && !self.combine_open();
        let inline_organizer = self.grid && !compact_organizer(width);
        let show_left = !focus && self.show_navigation(width);
        let nav_width = if self.bookmarks { 226. } else { 184. };
        let inspector_width = if compact {
            (width - 32.).min(288.)
        } else if width < 1000. {
            224.
        } else {
            248.
        };
        let left = if show_left && !compact { nav_width } else { 0. };
        let right = if !focus
            && !compact
            && self.panel.is_some()
            && (!self.grid || self.organizer.inspector_open)
        {
            inspector_width
        } else {
            0.
        };
        let left_space = motion::tween("page-rail", left, 195, window, cx);
        let right_space = motion::tween("inspector-rail", right, 195, window, cx);
        let (left_space, right_space) = if compact || focus {
            (0., 0.)
        } else {
            (left_space, right_space)
        };
        let organizer_width = if inline_organizer {
            outputs::extract::RAIL_WIDTH
        } else {
            0.
        };
        let final_width = width - left - right - organizer_width;
        let canvas_width = width - left_space - right_space - organizer_width;
        let navigation_open =
            !focus && compact && !inline_organizer && self.compact_navigation_open;
        let inspector_open =
            !focus && compact && self.compact_inspector_open && self.panel.is_some();
        if let Some(panel) = self.panel
            && (right > 0. || inspector_open)
        {
            self.last_panel = panel;
        }
        let navigation_drawer = motion::overlay(
            if self.grid {
                "compact-page-actions"
            } else {
                "compact-navigation"
            },
            navigation_open,
            window,
            cx,
        );
        let inspector_drawer = motion::overlay("compact-inspector", inspector_open, window, cx);
        let navigation_progress =
            (!focus && compact && !inline_organizer && navigation_drawer.should_render())
                .then_some(navigation_drawer.progress);
        let inspector_progress = (!focus && compact && inspector_drawer.should_render())
            .then_some(inspector_drawer.progress);
        let header_height = if focus {
            0.
        } else {
            TITLEBAR_HEIGHT + TOOLBAR_HEIGHT
        };
        let body_height = (height - header_height).max(1.);
        WorkspaceLayout {
            width,
            focus,
            inline_organizer,
            show_left,
            nav_width,
            inspector_width,
            left_space,
            right_space,
            final_width,
            canvas_width,
            drawer_open: navigation_open || inspector_open,
            navigation_progress,
            inspector_progress,
            header_height,
            body_height,
        }
    }

    pub(super) fn workspace_body(
        &mut self,
        mut root: Stateful<Div>,
        layout: WorkspaceLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let WorkspaceLayout {
            width,
            focus,
            inline_organizer,
            show_left,
            nav_width,
            inspector_width,
            left_space,
            right_space,
            final_width,
            canvas_width,
            drawer_open,
            navigation_progress,
            inspector_progress,
            header_height,
            body_height,
        } = layout;
        if self.combine_open() {
            window.set_window_title(&format!("Combine files — {APP_NAME}"));
            root = root.child(self.combine_view(width, window, cx));
        } else if let Some(id) = self.active {
            self.prepare_review_excerpts(cx);
            // Give the compact Studio controls their own strip so they never cover a field.
            let prompt = if !focus && compact_workspace(width) && !drawer_open && self.in_studio() {
                self.studio_compact_prompt(cx)
            } else {
                None
            };
            let studio_strip = prompt.is_some();
            let strip = if studio_strip { 48. } else { 0. };
            let body_height = (body_height - strip).max(1.);
            let header_height = header_height + strip;
            self.update_canvas(
                id,
                (canvas_width, final_width),
                body_height,
                show_left || left_space > 0.,
                window,
                cx,
            );
            let page = self.page();
            let title = self
                .doc()
                .map_or_else(String::new, |doc| doc.display_name());
            window.set_window_title(&format!("{title} — {APP_NAME}"));
            if !focus {
                root = root.child(self.toolbar(width, cx)).children(prompt);
            }
            root = root.child(
                row()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(inline_organizer, |row| {
                        row.child(if self.split_setup.is_some() {
                            self.split_controls(cx).into_any_element()
                        } else {
                            self.organizer_panel(cx).into_any_element()
                        })
                    })
                    .when(left_space > 0., |s| {
                        s.child(
                            row()
                                .items_stretch()
                                .flex_none()
                                .justify_end()
                                .overflow_hidden()
                                .w(px(left_space))
                                .child(self.navigation(nav_width, body_height, window, cx)),
                        )
                    })
                    .child(if self.grid {
                        self.organizer(final_width, body_height, window, cx)
                            .with_animation("organize-in", motion::enter(180), |grid, t| {
                                grid.relative().top(px(8. * (1. - t))).opacity(t)
                            })
                            .into_any_element()
                    } else {
                        let viewport = Bounds::new(
                            point(px(left_space), px(header_height)),
                            gpui::size(px(canvas_width), px(body_height)),
                        );
                        self.paper(page, viewport, studio_strip, cx)
                            .into_any_element()
                    })
                    .when(right_space > 0., |s| {
                        let panel = self.last_panel;
                        let w = inspector_width;
                        s.child(
                            row()
                                .items_stretch()
                                .flex_none()
                                .w(px(right_space))
                                // Find takes focus immediately. Keep its full width anchored
                                // to the window while the canvas gives up space underneath.
                                .when(panel == Panel::Search, |s| {
                                    s.justify_end().opacity((right_space / w).min(1.))
                                })
                                .when(panel != Panel::Search, |s| s.overflow_hidden())
                                .child(self.inspector(w, body_height, panel, cx).with_animation(
                                    ("inspector-in", panel as usize),
                                    motion::enter(165),
                                    move |p, t| {
                                        let direction =
                                            if panel == Panel::Tools { -1. } else { 1. };
                                        p.relative()
                                            .left(px(direction * 9. * (1. - t)))
                                            .opacity(0.3 + 0.7 * t)
                                    },
                                )),
                        )
                    })
                    .when(
                        navigation_progress.is_some() || inspector_progress.is_some(),
                        |s| {
                            let progress = (navigation_progress.unwrap_or(0.)
                                + inspector_progress.unwrap_or(0.))
                            .min(1.);
                            s.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .bg(black().opacity(0.24 * progress))
                                    .when(drawer_open, |s| {
                                        s.occlude().on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, w, cx| {
                                                this.close_compact_drawers(w, cx)
                                            }),
                                        )
                                    }),
                            )
                        },
                    )
                    .when_some(navigation_progress, |s, progress| {
                        let width = if self.grid {
                            outputs::extract::RAIL_WIDTH
                        } else {
                            226.
                        };
                        let content = if !self.grid {
                            self.navigation(width, body_height, window, cx)
                                .into_any_element()
                        } else if self.split_setup.is_some() {
                            self.split_controls(cx).into_any_element()
                        } else {
                            self.organizer_panel(cx).into_any_element()
                        };
                        s.child(Self::compact_drawer(content, width, false, progress))
                    })
                    .when_some(inspector_progress, |s, progress| {
                        s.child(Self::compact_drawer(
                            self.inspector(inspector_width, body_height, self.last_panel, cx),
                            inspector_width,
                            true,
                            progress,
                        ))
                    }),
            );
            if focus {
                root = self.focus_overlay(root, window, cx);
            }
        } else {
            window.set_window_title(APP_NAME);
            root = root.child(self.home(width, cx).with_animation(
                "home-in",
                motion::enter(180),
                |view, t| view.opacity(t).relative().top(px(7. * (1. - t))),
            ));
        }
        root
    }

    pub(super) fn status_overlay(
        &self,
        mut root: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        if self.opening || self.toast.is_some() {
            let message = if self.opening {
                "Opening document…".into()
            } else {
                self.toast.as_ref().map(|t| t.1.clone()).unwrap_or_default()
            };
            root = root.child(
                row()
                    .absolute()
                    .top(px(112.))
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(
                        row()
                            .gap(px(12.))
                            .max_w(relative(0.92))
                            .text_color(c.bg)
                            .squircle(px(9.), c.fg)
                            .px(px(16.))
                            .py(px(9.))
                            .shadow_md()
                            .child(div().min_w_0().child(message))
                            .when_some(
                                self.notice_action.clone().filter(|_| !self.opening),
                                |s, cmd| {
                                    let label = if matches!(cmd, Command::Undo) {
                                        "Undo"
                                    } else {
                                        "Show in Finder"
                                    };
                                    s.child(
                                        button("toast-action", label, cmd, cx)
                                            .text_color(c.bg)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .underline()
                                            .child(label),
                                    )
                                },
                            )
                            .with_animation(
                                ("status-in", self.ticket as usize),
                                motion::enter(180),
                                |msg, t| msg.relative().top(px(-8. * (1. - t))).opacity(t),
                            ),
                    ),
            );
        }
        root
    }
}
