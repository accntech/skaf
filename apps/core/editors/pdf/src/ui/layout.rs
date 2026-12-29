use super::*;
use crate::sidebar::Sidebar;
use ::ui::chrome::{TITLEBAR_HEIGHT, TOOLBAR_HEIGHT};

const MIN_CANVAS_WIDTH: f32 = 260.;
const MIN_NAV_WIDTH: f32 = 160.;
const MAX_NAV_WIDTH: f32 = 400.;
const MIN_INSPECTOR_WIDTH: f32 = 224.;
const MAX_INSPECTOR_WIDTH: f32 = 480.;

fn inspector_content(
    content: Div,
    id: DocId,
    panel: Panel,
    chrome: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // A document switch mounts a fresh inspector. Animate only navigation
    // within it, including the return to All tools after visiting a subpanel.
    let initial =
        window.use_keyed_state(("initial-inspector", id.0 as usize), cx, |_, _| Some(panel));
    if let Some(first) = *initial.read(cx) {
        if first == panel {
            return content.into_any_element();
        }
        initial.update(cx, |first, _| *first = None);
    }
    content
        .with_animation(
            ("inspector-in", panel as usize),
            motion::enter(165),
            move |p, t| {
                if chrome < 1. {
                    return p;
                }
                let direction = if panel == Panel::Tools { -1. } else { 1. };
                p.relative()
                    .left(px(direction * 9. * (1. - t)))
                    .opacity(0.3 + 0.7 * t)
            },
        )
        .into_any_element()
}

/// Measurements shared by the canvas and its animated side panels for one frame.
pub(super) struct WorkspaceLayout {
    width: f32,
    transition: motion::FocusTransition,
    inline_organizer: bool,
    show_left: bool,
    nav_width: f32,
    inspector_width: f32,
    left_space: f32,
    right_space: f32,
    resize_navigation: bool,
    resize_inspector: bool,
    sidebar_space: f32,
    final_width: f32,
    canvas_width: f32,
    drawer_open: bool,
    navigation_progress: Option<f32>,
    inspector_progress: Option<f32>,
    height: f32,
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
        let focus =
            self.focus_mode.is_some() && self.pdf_active().is_some() && !self.combine_open();
        let transition = motion::focus_transition(focus, window, cx);
        let chrome = transition.chrome;
        let inline_organizer = self.grid && !compact_organizer(width);
        // Preserve ordinary panel transitions underneath the workspace fade.
        let show_left = self.show_navigation(width);
        let left_open = !compact && show_left;
        let right_open =
            !compact && self.panel.is_some() && (!self.grid || self.organizer.inspector_open);
        let left_target = if left_open { 1. } else { 0. };
        let right_target = if right_open { 1. } else { 0. };
        let left_progress = motion::tween("page-rail", left_target, 195, window, cx);
        let right_progress = motion::tween("inspector-rail", right_target, 195, window, cx);
        let organizer_width = if inline_organizer {
            outputs::extract::RAIL_WIDTH
        } else {
            0.
        };
        let sidebar_space = width - organizer_width - MIN_CANVAS_WIDTH;
        let default_inspector_width = inspector_width(width);
        let panel_widths = |left: f32, right: f32| {
            let nav = self
                .prefs
                .panel_widths
                .navigation
                .unwrap_or(PAGES_WIDTH)
                .min(sidebar_space - MIN_INSPECTOR_WIDTH * right);
            let inspector = self
                .prefs
                .panel_widths
                .inspector
                .unwrap_or(default_inspector_width)
                .min(sidebar_space - nav * left);
            (nav, inspector)
        };
        let (nav_width, inspector_width, left_space, right_space, final_width) = if compact {
            (
                226.,
                default_inspector_width,
                0.,
                0.,
                width - organizer_width,
            )
        } else {
            let (nav, inspector) = panel_widths(left_progress, right_progress);
            let (target_nav, target_inspector) = panel_widths(left_target, right_target);
            let target_space = target_nav * left_target + target_inspector * right_target;
            (
                nav,
                inspector,
                nav * left_progress * chrome,
                inspector * right_progress * chrome,
                width - organizer_width - if focus { 0. } else { target_space },
            )
        };
        let canvas_width = width - left_space - right_space - organizer_width;
        let inspector_open = compact && self.compact_inspector_open && self.panel.is_some();
        let navigation_open = compact
            && !inline_organizer
            && self.compact_navigation_open
            && (!inspector_open || desktop_shell::sidebar::below_page(window));
        if self.panel != Some(Panel::Properties) || focus || (!right_open && !inspector_open) {
            self.metadata_input = None;
        }
        if let Some(panel) = self.panel
            && (right_open || inspector_open)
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
            (chrome > 0. && compact && !inline_organizer && navigation_drawer.should_render())
                .then_some(navigation_drawer.progress * chrome);
        let inspector_progress = (chrome > 0. && compact && inspector_drawer.should_render())
            .then_some(inspector_drawer.progress * chrome);
        WorkspaceLayout {
            width,
            transition,
            inline_organizer,
            show_left: !focus && show_left,
            nav_width,
            inspector_width,
            left_space,
            right_space,
            resize_navigation: chrome == 1. && !focus && left_open && left_progress == 1.,
            resize_inspector: chrome == 1. && !focus && right_open && right_progress == 1.,
            sidebar_space,
            final_width,
            canvas_width,
            drawer_open: !focus && (navigation_open || inspector_open),
            navigation_progress,
            inspector_progress,
            height,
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
            transition,
            inline_organizer,
            show_left,
            nav_width,
            inspector_width,
            left_space,
            right_space,
            resize_navigation,
            resize_inspector,
            sidebar_space,
            final_width,
            canvas_width,
            drawer_open,
            navigation_progress,
            inspector_progress,
            height,
        } = layout;
        if self.combine_open() {
            window.set_window_title(&format!("Combine files — {APP_NAME}"));
            root = root.child(self.combine_view(width, window, cx));
        } else if let Some(id) = self.pdf_active() {
            self.prepare_review_excerpts(cx);
            let colors = self.colors();
            let chrome = transition.chrome;
            // Keep the Studio strip in the sliding header until it clears the window.
            let closing_studio =
                chrome > 0. && self.focus_mode.is_some() && self.panel == Some(Panel::Studio);
            let prompt = if compact_workspace(width)
                && !self.compact_navigation_open
                && !self.compact_inspector_open
                && (self.in_studio() || closing_studio)
            {
                self.studio_compact_prompt(cx)
            } else {
                None
            };
            let studio_strip = prompt.is_some();
            let strip = if studio_strip { 48. } else { 0. };
            let full_header = TITLEBAR_HEIGHT + TOOLBAR_HEIGHT + strip;
            let header_height = full_header * chrome;
            let tabs_height = documents::HEIGHT * chrome;
            let show_bar = !self.grid && (self.count() > 0 || self.focus_mode.is_some());
            let bar_height = if show_bar {
                transition.dock_height()
            } else {
                0.
            };
            let panels = (!self.grid && desktop_shell::sidebar::below_page(window)).then(|| {
                desktop_shell::sidebar::PanelRow::new(
                    width,
                    navigation_progress.unwrap_or(0.),
                    inspector_progress.unwrap_or(0.),
                )
            });
            let panel_height = panels.as_ref().map_or(0., |row| row.height);
            let body_height =
                (height - header_height - tabs_height - bar_height - panel_height).max(1.);
            let final_height = if self.focus_mode.is_some() {
                height
            } else {
                let dock_height = if show_bar {
                    desktop_shell::controls::PAGE_TOOLBAR_HEIGHT
                } else {
                    0.
                };
                height - full_header - documents::HEIGHT - dock_height - panel_height
            }
            .max(1.);
            let viewport = Bounds::new(
                point(px(left_space), px(header_height + tabs_height)),
                gpui::size(px(canvas_width), px(body_height)),
            );
            self.update_canvas(
                id,
                canvas::CanvasLayout {
                    viewport: viewport.size,
                    target: gpui::size(px(final_width), px(final_height)),
                },
                show_left || left_space > 0.,
                window,
                cx,
            );
            let page = self.page();
            let title = self
                .doc()
                .map_or_else(String::new, |doc| doc.display_name());
            window.set_window_title(&format!("{title} — {APP_NAME}"));
            if chrome > 0. {
                root = root.child(
                    col()
                        .flex_none()
                        .h(px(header_height))
                        .opacity(chrome)
                        .justify_end()
                        .overflow_hidden()
                        .child(self.titlebar(width, window, cx))
                        .child(self.toolbar(width, cx))
                        .children(prompt),
                );
            }
            let tabs = (chrome > 0.).then(|| {
                self.document_strip(px(canvas_width), cx)
                    .h(px(tabs_height))
                    .opacity(chrome)
                    .overflow_hidden()
            });
            let workspace_height = body_height + tabs_height;
            let navigation_progress = navigation_progress.filter(|_| panels.is_none());
            let inspector_progress = inspector_progress.filter(|_| panels.is_none());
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
                                .opacity(chrome)
                                .child(self.navigation(nav_width, workspace_height, window, cx)),
                        )
                    })
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .children(tabs)
                            .child(if self.grid {
                                self.organizer(final_width, body_height, window, cx)
                                    .with_animation("organize-in", motion::enter(180), |grid, t| {
                                        grid.relative().top(px(8. * (1. - t))).opacity(t)
                                    })
                                    .into_any_element()
                            } else {
                                let paper = self.paper(page, viewport, studio_strip, cx);
                                self.page_overlays(paper, viewport, chrome, window, cx)
                                    .into_any_element()
                            }),
                    )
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
                                .when(panel != Panel::Search, |s| {
                                    s.overflow_hidden().opacity(chrome)
                                })
                                .child(inspector_content(
                                    self.inspector(w, workspace_height, panel, window, cx),
                                    id,
                                    panel,
                                    chrome,
                                    window,
                                    cx,
                                )),
                        )
                    })
                    .when(resize_navigation, |s| {
                        s.child(Sidebar::Navigation.divider(
                            "pdf-navigation-divider",
                            left_space,
                            MIN_NAV_WIDTH..=MAX_NAV_WIDTH.min(sidebar_space - right_space),
                            colors,
                            cx,
                            |editor, width, cx| editor.resize_panel(Sidebar::Navigation, width, cx),
                        ))
                    })
                    .when(resize_inspector, |s| {
                        s.child(Sidebar::Inspector.divider(
                            "pdf-inspector-divider",
                            right_space,
                            MIN_INSPECTOR_WIDTH
                                ..=MAX_INSPECTOR_WIDTH.min(sidebar_space - left_space),
                            colors,
                            cx,
                            |editor, width, cx| editor.resize_panel(Sidebar::Inspector, width, cx),
                        ))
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
                            self.navigation(width, workspace_height, window, cx)
                                .into_any_element()
                        } else if self.split_setup.is_some() {
                            self.split_controls(cx).into_any_element()
                        } else {
                            self.organizer_panel(cx).into_any_element()
                        };
                        s.child(
                            Sidebar::Navigation
                                .drawer(content, width, progress)
                                .opacity(chrome),
                        )
                    })
                    .when_some(inspector_progress, |s, progress| {
                        s.child(
                            Sidebar::Inspector
                                .drawer(
                                    self.inspector(
                                        inspector_width,
                                        workspace_height,
                                        self.last_panel,
                                        window,
                                        cx,
                                    ),
                                    inspector_width,
                                    progress,
                                )
                                .opacity(chrome),
                        )
                    }),
            );
            if let Some(row) = panels.filter(|p| p.height > 0.) {
                let controls = row
                    .render(colors)
                    .when(row.navigation > 0., |s| {
                        s.child(self.navigation(row.navigation, row.height, window, cx))
                    })
                    .when(row.inspector > 0., |s| {
                        s.child(self.inspector(
                            row.inspector,
                            row.height,
                            self.last_panel,
                            window,
                            cx,
                        ))
                    });
                root = root.child(controls);
            }
            if show_bar {
                root = root.child(self.page_toolbar(
                    self.pdf_page_controls(transition.focus_controls, cx),
                    width,
                    &transition,
                    window,
                    cx,
                ));
            }
        } else {
            window.set_window_title(APP_NAME);
            root = root.child(self.home(width, window, cx).with_animation(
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
        if self.files.opening || self.notices.toast.is_some() {
            let message = if self.files.opening {
                "Opening document…".into()
            } else {
                self.notices
                    .toast
                    .as_ref()
                    .map(|t| t.1.clone())
                    .unwrap_or_default()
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
                            .block_mouse_except_scroll()
                            .gap(px(12.))
                            .max_w(relative(0.92))
                            .text_color(c.bg)
                            .squircle(px(9.), c.fg)
                            .px(px(16.))
                            .py(px(9.))
                            .shadow_md()
                            .child(div().min_w_0().child(message))
                            .when_some(
                                self.notices
                                    .notice_action
                                    .clone()
                                    .filter(|_| !self.files.opening),
                                |s, cmd| {
                                    let label = if matches!(cmd, Command::Undo) {
                                        "Undo"
                                    } else if cfg!(target_os = "macos") {
                                        "Show in Finder"
                                    } else {
                                        "Show in folder"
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
                            .when_some(
                                self.notices
                                    .toast
                                    .as_ref()
                                    .filter(|_| !self.files.opening)
                                    .map(|t| t.0),
                                |s, ticket| {
                                    s.child(
                                        action_button(
                                            "toast-close",
                                            "Close notification",
                                            cx.listener(move |editor, _, _, cx| {
                                                cx.stop_propagation();
                                                if editor
                                                    .notices
                                                    .toast
                                                    .as_ref()
                                                    .is_some_and(|t| t.0 == ticket)
                                                {
                                                    editor.clear_notice();
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .size(px(24.))
                                        .text_color(c.bg)
                                        .child(icon("x", 14.))
                                        .tip("Close notification"),
                                    )
                                },
                            )
                            .with_animation(
                                ("status-in", self.notices.ticket as usize),
                                motion::enter(180),
                                |msg, t| msg.relative().top(px(-8. * (1. - t))).opacity(t),
                            ),
                    ),
            );
        }
        root
    }
}
