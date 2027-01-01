use super::*;

impl Setup {
    fn tabs(&self, c: Colors, cx: &Context<Editor>) -> impl IntoElement {
        let weak = cx.weak_entity();
        desktop_shell::print::tabs(self.show_preview, c, move |preview, _, _, cx| {
            let _ = weak.update(cx, |editor, cx| {
                if let Some(setup) = editor.print_setup() {
                    setup.show_preview = preview;
                    cx.notify();
                }
            });
        })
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
        let title = |name: &'static str| ::ui::dialog::title(name).flex_none();
        if self.preview_expanded() {
            let spec = (!narrow)
                .then(|| self.sheet_spec(true))
                .flatten()
                .map(|text| {
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(c.muted)
                        .truncate()
                        .child(text)
                });
            let mut bar = row()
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
                .child(title("Preview"));
            if let Some(spec) = spec {
                bar = bar.child(spec);
            } else {
                bar = bar.child(spacer());
            }
            return bar;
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
            if !self.submitting() {
                line = line.gap(px(6.)).justify_between().child(self.tabs(c, cx));
            }
            col()
                .flex_none()
                .gap(px(2.))
                .child(line)
                .when(!inset, |col| col.child(::ui::smooth_scroll(file)))
        } else {
            line.child(::ui::smooth_scroll(file.flex_1()))
                .when(compact && !self.submitting(), |r| r.child(self.tabs(c, cx)))
        }
    }
}
