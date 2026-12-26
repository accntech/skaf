use super::*;

impl Setup {
    pub(super) fn expanded_preview(&self, c: Colors) -> Div {
        let mut pane = row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .justify_center()
            .squircle(px(8.), c.canvas);
        if let Some(image) = &self.image {
            if self.enlarged {
                let dimensions = image.size(0);
                let viewport = div()
                    .id("print-pan")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.preview_scroll)
                    .child(
                        img(image.clone())
                            .w(px(dimensions.width.0 as f32))
                            .h(px(dimensions.height.0 as f32))
                            .flex_none(),
                    );
                return pane
                    .relative()
                    .child(::ui::smooth_scroll_with(viewport, &self.preview_scroll))
                    .child(gpui_base::Scrollbar::new(&self.preview_scroll).viewport_from_layout());
            }
            pane = pane.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        }
        pane
    }

    pub(super) fn expand_button(&self, compact: bool, cx: &Context<Editor>) -> ::ui::Button {
        ::ui::action_button(
            "print-expand",
            "Enlarge preview",
            cx.listener(|e, _, w, cx| {
                if let Some(s) = e.print_setup() {
                    s.expanded = true;
                    s.enlarged = false;
                    w.focus(&s.trigger("Back", cx), cx);
                    cx.notify();
                }
            }),
        )
        .track_focus(&self.trigger("Enlarge preview", cx))
        .enabled(self.image.is_some())
        .size(px(if compact { 44. } else { 32. }))
        .when(!compact, |b| b.outline())
        .child(icon("maximize", 16.))
        .tip("Enlarge preview")
    }

    pub(super) fn dimensions(&self, c: Colors) -> Div {
        let Some(job) = &self.prepared else {
            return div();
        };
        let current = &job.sheets()[self.index];
        let (w, h) = current.size;
        let mut scales = current.placed.iter().map(|p| {
            let m = p.matrix.0;
            m[0].hypot(m[1]) * 100.
        });
        let scale = scales
            .next()
            .filter(|first| scales.all(|s| (s - first).abs() < 0.01))
            .map(|s| format!("   ·   Scale {s:.0}%"))
            .unwrap_or_default();
        div()
            .flex_none()
            .text_size(px(12.))
            .text_color(c.muted)
            .text_center()
            .child(format!(
                "{:.1} × {:.1} mm{scale}",
                w * 25.4 / 72.,
                h * 25.4 / 72.
            ))
    }

    pub(super) fn preview(&self, controls: &Controls<'_>, layout: PreviewLayout) -> Div {
        let inset = layout == PreviewLayout::Inset;
        let horizontal = layout == PreviewLayout::Beside;
        let c = controls.c;
        let mut preview = col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .gap(px(6.))
            .when(horizontal, |s| s.flex_row());
        let sheet = row()
            .id("print-preview")
            .debug_selector(|| "print-preview".into())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .justify_center()
            .relative()
            .squircle(px(8.), c.canvas)
            .overflow_hidden()
            .p(px(if inset { 6. } else { 8. }));
        let mut paper = row()
            .flex_1()
            .min_w_0()
            .h_full()
            .justify_center()
            .debug_selector(|| "print-paper".into());
        if let Some(image) = &self.image {
            paper = paper.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        } else if self.problem.is_none() {
            paper = paper.child(LiveRegion::new("print-loading", "Preparing preview…"));
        } else {
            paper = paper.child("Check settings");
        }

        if let Some(job) = &self.prepared {
            let sides = job.sheets().len();
            let arrow = |id, label, glyph, delta: isize, enabled| {
                ::ui::action_button(
                    id,
                    label,
                    controls.cx.listener(move |e, _, w, cx| {
                        if let Some(s) = e.print_setup() {
                            let index = s.index.saturating_add_signed(delta);
                            e.preview_side(index, w, cx);
                        }
                    }),
                )
                .enabled(enabled)
                .size(controls.target())
                .child(icon(glyph, 16.))
            };

            let previous = arrow(
                "print-prev",
                "Previous side",
                "chevron-left",
                -1,
                self.index > 0,
            );
            let next = arrow(
                "print-next",
                "Next side",
                "chevron-right",
                1,
                self.index + 1 < sides,
            );
            if inset {
                return preview.child(sheet.child(previous).child(paper).child(next));
            }
            let navigation = col()
                .flex_none()
                .gap(px(4.))
                .justify_center()
                .items_center()
                .when(horizontal, |s| s.w(px(235.)))
                .child(self.dimensions(c))
                .child(
                    row()
                        .flex_none()
                        .justify_center()
                        .w_full()
                        .max_w(px(320.))
                        .gap(px(6.))
                        .child(previous)
                        .when(!controls.compact && sides > 1, |r| {
                            r.child(div().flex_1().min_w_0().child(
                                Slider::new(&self.slider).accessibility_label("Print preview side"),
                            ))
                        })
                        .child(format!("Side {} of {sides}", self.index + 1))
                        .child(next)
                        .child(self.expand_button(controls.compact, controls.cx)),
                );
            preview = preview.child(sheet.child(paper)).child(navigation);
        } else {
            preview = preview.child(sheet.child(paper));
        }
        preview
    }
}
