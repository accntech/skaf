use super::*;

impl Setup {
    fn tabs(&self, c: Colors, cx: &Context<Editor>) -> impl IntoElement {
        let views = [
            ("Settings", "sliders-horizontal", false),
            ("Preview", "eye", true),
        ];
        gpui_base::Tabs::new("print-views")
            .debug_selector(|| "print-views".into())
            .aria_label("Print view")
            .flex()
            .flex_none()
            .items_center()
            .p(px(3.))
            .squircle(px(10.), c.footer)
            .children(
                views
                    .into_iter()
                    .enumerate()
                    .map(|(index, (label, glyph, preview))| {
                        let selected = self.show_preview == preview;
                        gpui_base::Tab::new(label)
                            .debug_selector(|| label.into())
                            .accessibility_label(label)
                            .set_position(index + 1, views.len())
                            .selected(selected)
                            .on_click(cx.listener(move |editor, _, _, cx| {
                                if let Some(s) = editor.print_setup() {
                                    s.show_preview = preview;
                                    cx.notify();
                                }
                            }))
                            .relative()
                            .w(px(94.))
                            .h(px(44.))
                            .gap(px(6.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if selected { c.fg } else { c.muted })
                            .rounded(::ui::surface::CONTROL)
                            .border_1()
                            .focus_visible(|style| style.border_color(c.ring))
                            .when(selected, |tab| {
                                tab.squircle(::ui::surface::CONTROL, c.bg).shadow_sm()
                            })
                            .when(!selected, |tab| tab.hover(|style| style.text_color(c.fg)))
                            .child(icon(glyph, 16.))
                            .child(label)
                    }),
            )
    }

    pub(in crate::dialogs) fn header(
        &self,
        name: String,
        c: Colors,
        compact: bool,
        narrow: bool,
        inset: bool,
        cx: &Context<Editor>,
    ) -> Div {
        let title = |name: &'static str| {
            div()
                .flex_none()
                .text_size(px(20.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name)
        };
        if self.expanded {
            return row()
                .flex_none()
                .gap(px(10.))
                .child(
                    ::ui::action_button(
                        "print-back",
                        "Back",
                        cx.listener(|e, _, w, cx| {
                            if let Some(s) = e.print_setup() {
                                s.back(w, cx);
                            }
                        }),
                    )
                    .track_focus(&self.trigger("Back", cx))
                    .size(px(if compact { 44. } else { 32. }))
                    .child(icon("arrow-left", 18.)),
                )
                .child(title("Preview"))
                .child(spacer())
                .child(
                    ::ui::action_button(
                        "print-zoom",
                        "Toggle preview zoom",
                        cx.listener(|e, _, _, cx| {
                            if let Some(s) = e.print_setup() {
                                s.enlarged ^= true;
                                cx.notify();
                            }
                        }),
                    )
                    .min_h(px(if compact { 44. } else { 32. }))
                    .px(px(10.))
                    .gap(px(6.))
                    .outline()
                    .child(icon(
                        if self.enlarged { "zoom-out" } else { "zoom-in" },
                        16.,
                    ))
                    .child(if self.enlarged { "Fit" } else { "Zoom in" }),
                );
        }
        let file = div()
            .id("print-file")
            .min_w_0()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(c.muted)
            .max_h(px(36.))
            .overflow_y_scroll()
            .child(name);
        let mut line = row().flex_none().gap(px(12.)).child(title("Print"));
        if narrow {
            if !self.submitting {
                line = line.gap(px(6.)).justify_between().child(self.tabs(c, cx));
            }
            col()
                .flex_none()
                .gap(px(2.))
                .child(line)
                .when(!inset, |col| col.child(::ui::smooth_scroll(file)))
        } else {
            line.child(::ui::smooth_scroll(file.flex_1()))
                .when(compact && !self.submitting, |r| r.child(self.tabs(c, cx)))
        }
    }
}
