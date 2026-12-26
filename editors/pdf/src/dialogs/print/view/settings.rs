use super::*;

impl Controls<'_> {
    pub(super) fn settings(&self) -> Div {
        let s = self.setup;
        let o = &s.options;
        let heading = |name: &'static str| {
            div()
                .flex_none()
                .mt(px(2.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name)
        };
        let group = |name, content: Div| {
            col()
                .flex_none()
                .pt(px(6.))
                .gap(px(6.))
                .border_t_1()
                .border_color(self.c.line)
                .child(heading(name))
                .child(content)
        };
        let is_docs = s.is_docs();
        let mode_buttons =
            if is_docs {
                let modes = [
                    (Mode::Size, "Single", "file-text"),
                    (Mode::Multiple, "Multiple", "layout-grid"),
                    (Mode::Booklet, "Booklet", "book-open"),
                ];
                col()
                    .flex_none()
                    .p(px(3.))
                    .gap(px(3.))
                    .squircle_frame(px(9.), self.c.soft, self.c.line)
                    .child(row().gap(px(3.)).children(modes.into_iter().map(
                        |(mode, label, glyph)| {
                            self.button(
                                label,
                                label,
                                move |s| s.options.mode = mode,
                                o.mode != mode,
                            )
                            .flex_1()
                            .gap(px(5.))
                            .when(!self.compact, |b| b.flex_col().h(px(52.)))
                            .text_size(px(12.))
                            .selected(o.mode == mode)
                            .child(icon(glyph, 16.))
                            .child(label)
                        },
                    )))
            } else {
                let modes = [
                    (Mode::Size, "Size", "scan"),
                    (Mode::Poster, "Poster", "grid-2x2"),
                    (Mode::Multiple, "Multiple", "layout-grid"),
                    (Mode::Booklet, "Booklet", "book-open"),
                ];
                col()
                    .flex_none()
                    .p(px(3.))
                    .gap(px(3.))
                    .squircle_frame(px(9.), self.c.soft, self.c.line)
                    .children(modes.chunks(if self.compact { 2 } else { 4 }).map(|group| {
                        row()
                            .gap(px(3.))
                            .children(group.iter().map(|&(mode, label, glyph)| {
                                self.button(
                                    label,
                                    label,
                                    move |s| s.options.mode = mode,
                                    o.mode != mode,
                                )
                                .flex_1()
                                .gap(px(5.))
                                .when(!self.compact, |b| b.flex_col().h(px(52.)))
                                .text_size(px(12.))
                                .selected(o.mode == mode)
                                .child(icon(glyph, 16.))
                                .child(label)
                            }))
                    }))
            };
        let stack = || col().flex_none().gap(px(6.));
        let paper_picker = if is_docs {
            let mut choices = Vec::with_capacity(s.papers.len() + 1);
            choices.push(("Match document", None));
            choices.extend(
                s.papers
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.label.as_str(), Some(i))),
            );
            let selected = if s.match_document {
                None
            } else {
                Some(o.paper)
            };
            self.picker("Paper", &choices, selected, |s, choice| match choice {
                None => s.select_match_document(),
                Some(index) => s.select_paper(index),
            })
        } else {
            self.picker(
                "Paper",
                &s.papers
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.label.as_str(), i))
                    .collect::<Vec<_>>(),
                o.paper,
                Setup::select_paper,
            )
        };
        let destination =
            stack()
                .child(self.destination())
                .child(paper_picker)
                .child(self.checkbox(
                    "grayscale",
                    "Print in grayscale",
                    o.grayscale,
                    |s, checked| s.options.grayscale = checked,
                ));
        let fields = col()
            .id("print-settings")
            .debug_selector(|| "print-settings".into())
            .min_h_0()
            .min_w_0()
            .size_full()
            .track_scroll(&s.scroll)
            .overflow_y_scroll()
            .gap(px(if self.compact { 6. } else { 8. }))
            .pl(px(6.))
            .pr(px(12.))
            .pb(px(6.))
            .child(group("Destination", destination));
        let pages = stack()
            .child(self.choices(
                &[
                    ("All", Pages::All),
                    ("Current", Pages::Current),
                    ("Range", Pages::Range),
                ],
                s.pages,
                |s, v| s.pages = v,
            ))
            .when(!s.selection.is_empty(), |fields| {
                let label = if is_docs {
                    format!(
                        "Selected pages ({}–{})",
                        s.selection[0] + 1,
                        s.selection[s.selection.len() - 1] + 1
                    )
                } else {
                    format!("Selected pages ({})", s.selection.len())
                };
                fields.child(
                    self.button(
                        "print-selection",
                        "Selected pages",
                        |s| s.pages = Pages::Selection,
                        s.pages != Pages::Selection,
                    )
                    .outline()
                    .selected(s.pages == Pages::Selection)
                    .child(label),
                )
            })
            .when(s.pages == Pages::Range, |fields| {
                fields.child(self.field("Pages", &s.fields.range))
            })
            .when_some(
                s.docs.as_ref().filter(|docs| docs.has_markup),
                |fields, docs| {
                    fields.child(self.checkbox(
                        "print-markup",
                        "Print markup",
                        docs.markup,
                        |s, checked| {
                            if let Some(docs) = &mut s.docs {
                                docs.markup = checked;
                            }
                        },
                    ))
                },
            );
        let fields = fields.child(group("Pages to print", pages));
        let layout = stack().child(mode_buttons);
        let mut layout = match o.mode {
            Mode::Size => {
                let custom = matches!(o.sizing, SizeMode::Custom(_));
                let scale_choices = if is_docs {
                    [
                        ("Actual size", SizeMode::Actual),
                        ("Fit to paper", SizeMode::Fit),
                        ("Shrink oversized", SizeMode::Shrink),
                        ("Custom", SizeMode::Custom(100.)),
                    ]
                } else {
                    [
                        ("Fit", SizeMode::Fit),
                        ("Actual size", SizeMode::Actual),
                        ("Shrink oversized", SizeMode::Shrink),
                        ("Custom", SizeMode::Custom(100.)),
                    ]
                };
                layout
                    .child(self.picker(
                        "Scale",
                        &scale_choices,
                        if custom {
                            SizeMode::Custom(100.)
                        } else {
                            o.sizing
                        },
                        Setup::select_sizing,
                    ))
                    .when(custom, |s| s.child(self.number_field(plan::Field::Scale)))
            }
            Mode::Poster => layout
                .child(self.number_field(plan::Field::Tile))
                .child(self.number_field(plan::Field::Overlap))
                .child(
                    self.checkbox("cut-marks", "Cut marks", o.cuts, |s, checked| {
                        s.options.cuts = checked
                    }),
                ),
            Mode::Multiple => layout
                .child(self.picker(
                    "Pages per sheet",
                    &[("2", 2), ("4", 4), ("6", 6), ("9", 9), ("16", 16)],
                    o.per_sheet,
                    |s, v| s.options.per_sheet = v,
                ))
                .child(self.picker(
                    "Order",
                    &[
                        ("Horizontal", PageOrder::Horizontal),
                        ("Horizontal reversed", PageOrder::HorizontalReversed),
                        ("Vertical", PageOrder::Vertical),
                        ("Vertical reversed", PageOrder::VerticalReversed),
                    ],
                    o.order,
                    |s, v| s.options.order = v,
                ))
                .child(
                    self.checkbox("page-border", "Page borders", o.border, |s, checked| {
                        s.options.border = checked
                    }),
                )
                .child(self.checkbox(
                    "page-rotate",
                    "Auto-rotate pages",
                    o.rotate,
                    |s, checked| s.options.rotate = checked,
                )),
            Mode::Booklet => layout
                .child(self.picker(
                    "Print sides",
                    &[
                        ("Both sides", BookletSubset::BothSides),
                        ("Front only", BookletSubset::FrontOnly),
                        ("Back only", BookletSubset::BackOnly),
                    ],
                    o.sides,
                    |s, v| s.options.sides = v,
                ))
                .child(self.picker(
                    "Binding",
                    &[("Left", Binding::Left), ("Right", Binding::Right)],
                    o.binding,
                    |s, v| s.options.binding = v,
                ))
                .child(self.field("Sheets", &s.fields.sheets)),
        };
        let show_orientation = if is_docs {
            o.mode == Mode::Multiple
        } else {
            o.mode != Mode::Booklet
        };
        if show_orientation {
            let label = if is_docs {
                "Sheet orientation"
            } else {
                "Orientation"
            };
            layout = layout.child(heading(label)).child(self.choices(
                &[
                    ("Auto", Orientation::Auto),
                    ("Portrait", Orientation::Portrait),
                    ("Landscape", Orientation::Landscape),
                ],
                o.orientation,
                Setup::select_orientation,
            ));
        }
        let more_toggle = self
            .button(
                "print-more",
                "More options",
                |s| {
                    s.more ^= true;
                    if s.more {
                        s.scroll.scroll_to_bottom();
                    }
                },
                false,
            )
            .expanded(s.more)
            .justify_start()
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(
                if s.more {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                14.,
            ))
            .child("More options");
        let fields = fields
            .child(group("Page layout", layout))
            .child(
                col()
                    .flex_none()
                    .when(is_docs, |c| {
                        c.pt(px(6.)).border_t_1().border_color(self.c.line)
                    })
                    .child(more_toggle),
            )
            .when(s.more, |fields| {
                fields
                    .child(self.picker(
                        "Subset",
                        &[
                            ("All pages", Subset::All),
                            ("Odd only", Subset::Odd),
                            ("Even only", Subset::Even),
                        ],
                        s.subset,
                        |s, v| s.subset = v,
                    ))
                    .child(self.checkbox(
                        "reverse-pages",
                        "Reverse pages",
                        s.reverse,
                        |s, checked| s.reverse = checked,
                    ))
                    .when(!is_docs, |fields| {
                        fields.child(heading("Comments & forms")).child(self.picker(
                            "Print",
                            &[
                                ("Document", Content::Document),
                                ("Document and markups", Content::DocumentAndMarkups),
                                ("Document and stamps", Content::DocumentAndStamps),
                                ("Form fields only", Content::FormFieldsOnly),
                            ],
                            o.content,
                            |s, v| s.options.content = v,
                        ))
                    })
                    .child(
                        self.checkbox(
                            "as-image",
                            "Print as image",
                            o.as_image || o.grayscale,
                            |s, checked| s.options.as_image = checked,
                        )
                        .enabled(!o.grayscale),
                    )
                    .when(o.as_image || o.grayscale, |fields| {
                        fields.child(self.picker(
                            "Resolution",
                            &[("150 dpi", 150), ("300 dpi", 300), ("600 dpi", 600)],
                            o.dpi,
                            |s, v| s.options.dpi = v,
                        ))
                    })
            });
        div()
            .relative()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .ml(px(-6.))
            .mr(px(-12.))
            .when(!self.compact, |v| v.flex_none().w(px(344.)).h_full())
            .child(::ui::smooth_scroll_with(fields, &s.scroll))
            .child(settings_fades(&s.scroll, self.c.bg))
            .child(scrollbar(&s.scroll))
    }
}

fn settings_fades(scroll: &ScrollHandle, bg: Rgba) -> Canvas<()> {
    let scroll = scroll.clone();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Read the current scroll range after the fields have been laid out.
            let above = -scroll.offset().y;
            let below = scroll.max_offset().y - above;
            let height = px(16.).min(bounds.size.height / 4.);
            for (distance, y, angle) in [
                (above, bounds.top(), 180.),
                (below, bounds.bottom() - height, 0.),
            ] {
                if distance <= px(0.) || height <= px(0.) {
                    continue;
                }
                let edge = bg.opacity((distance / height).min(1.));
                let gradient = linear_gradient(
                    angle,
                    linear_color_stop(edge, 0.),
                    linear_color_stop(bg.opacity(0.), 1.),
                );
                let strip = Bounds::new(point(bounds.left(), y), size(bounds.size.width, height));
                window.paint_quad(fill(strip, gradient));
            }
        },
    )
    .absolute()
    .inset_0()
}
