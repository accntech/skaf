use super::*;
use gpui_component::{scroll::ScrollableElement as _, slider::Slider};

pub(super) fn scrollbar(scroll: &ScrollHandle) -> Div {
    use gpui_component::scroll::{Scrollbar, ScrollbarMode};
    div().absolute().inset_0().child(
        Scrollbar::vertical(scroll)
            .mode(ScrollbarMode::Always)
            .viewport_from_layout(),
    )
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

fn printer_name(p: &Printer) -> String {
    if p.description.is_empty() {
        p.name.clone()
    } else {
        p.description.clone()
    }
}

struct Controls<'a> {
    setup: &'a Setup,
    cx: &'a Context<'a, Editor>,
    c: Colors,
    compact: bool,
}

impl Controls<'_> {
    fn target(&self) -> Pixels {
        px(if self.compact { 44. } else { 32. })
    }

    fn label(&self, label: &'static str) -> Div {
        div()
            .flex_none()
            .min_w(px(if self.compact { 74. } else { 94. }))
            .child(label)
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        change: impl Fn(&mut Setup) + 'static,
        refresh: bool,
    ) -> ui::Button {
        ui::action_button(
            id,
            label,
            self.cx.listener(move |editor, _, w, cx| {
                if let Some(s) = editor.print_setup() {
                    let pages = s.pages;
                    change(s);
                    let entering_range = s.pages == Pages::Range && s.pages != pages;
                    if refresh {
                        s.changed = true;
                    }
                    if entering_range {
                        editor.focus_print_range(pages, w, cx);
                    }
                    if refresh {
                        editor.refresh_print(w, cx);
                    }
                    cx.notify();
                }
            }),
        )
        .h(self.target())
        .min_w_0()
        .gap(px(6.))
        .justify_center()
    }

    fn checkbox(
        &self,
        id: &'static str,
        title: &'static str,
        value: bool,
        change: fn(&mut Setup, bool),
    ) -> ui::Checkbox {
        ui::Checkbox::new(
            id,
            title,
            value,
            self.cx.listener(move |editor, checked: &bool, w, cx| {
                if let Some(s) = editor.print_setup() {
                    change(s, *checked);
                    s.changed = true;
                    editor.refresh_print(w, cx);
                }
            }),
        )
        .w_full()
        .h(self.target())
        .px(px(4.))
    }

    fn choices<T: Copy + PartialEq + 'static>(
        &self,
        items: &[(&'static str, T)],
        current: T,
        change: fn(&mut Setup, T),
    ) -> Div {
        row()
            .flex_none()
            .gap(px(4.))
            .children(items.iter().map(|&(title, value)| {
                self.button(title, title, move |s| change(s, value), current != value)
                    .flex_1()
                    .outline()
                    .when(self.compact, |b| b.text_size(px(12.)))
                    .selected(current == value)
                    .child(title)
            }))
    }

    fn picker<T: Copy + PartialEq + 'static>(
        &self,
        label: &'static str,
        options: &[(&str, T)],
        selected: T,
        change: fn(&mut Setup, T),
    ) -> Div {
        let value = options.iter().position(|(_, v)| *v == selected);
        let names = options
            .iter()
            .map(|(s, _)| s.to_string())
            .collect::<Vec<_>>();
        let values = options.iter().map(|(_, v)| *v).collect::<Vec<_>>();
        self.selector(label, names, value, move |i, e, w, cx| {
            if let Some(s) = e.print_setup() {
                s.changed = true;
                change(s, values[i]);
                e.refresh_print(w, cx);
            }
        })
    }

    fn selector(
        &self,
        label: &'static str,
        names: Vec<String>,
        selected: Option<usize>,
        select: impl Fn(usize, &mut Editor, &mut Window, &mut Context<Editor>) + 'static,
    ) -> Div {
        let printer = label == "Printer";
        let loading = label == "Paper"
            && (self.setup.driver_lookup.is_some() || self.setup.discovering.is_some());
        let value = if loading {
            "Loading sizes".to_string()
        } else {
            selected
                .and_then(|i| names.get(i))
                .cloned()
                .unwrap_or_else(|| "Choose a printer".into())
        };
        let enabled = !loading && !names.is_empty();
        let trigger = self.setup.trigger_info(label, self.cx);
        let open = self.setup.picker.as_ref().is_some_and(|p| p.label == label);
        let select = std::rc::Rc::new(select);
        let button = ui::action_button(
            if printer { "print-destination" } else { label },
            format!("{label}, {value}"),
            self.cx.listener(move |e, _, w, cx| {
                if let Some(s) = e.print_setup() {
                    s.open_choices(label, names.clone(), selected, select.clone(), w, cx);
                }
            }),
        )
        .track_focus(&trigger.focus)
        .enabled(enabled)
        .expanded(open)
        .outline()
        .flex_1()
        .min_w_0()
        .min_h(self.target())
        .px(px(10.))
        .py(px(5.))
        .gap(px(6.))
        .when(printer, |b| {
            b.child(icon(
                if self.setup.printer.is_some() {
                    "printer"
                } else {
                    "file-output"
                },
                16.,
            ))
        })
        .child(
            div()
                .min_w_0()
                .flex_1()
                .line_height(px(18.))
                .whitespace_normal()
                .child(value),
        )
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14.));
        row()
            .on_children_prepainted(move |children, w, _| {
                if let Some(bounds) = children.last()
                    && trigger.bounds.replace(*bounds) != *bounds
                    && open
                {
                    w.refresh();
                }
            })
            .gap(px(8.))
            .flex_none()
            .when(!printer, |r| r.child(self.label(label)))
            .child(button)
    }

    fn error(&self, error: String) -> Div {
        div()
            .flex_none()
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(self.c.danger)
            .debug_selector(|| "print-field-error".into())
            .child(LiveRegion::new("print-field-error", error).assertive())
            .on_children_prepainted({
                let reveal = self.setup.reveal_error.clone();
                let scroll = self.setup.scroll.clone();
                move |bounds, w, _| {
                    if !reveal.replace(false) {
                        return;
                    }
                    if let Some(error) = bounds.first() {
                        let mut offset = scroll.offset();
                        offset.y += scroll.bounds().center().y - error.center().y;
                        scroll.set_offset(offset);
                        w.refresh();
                    }
                }
            })
    }

    fn field(&self, label: &'static str, field: &Entity<InputState>) -> Div {
        let invalid = self.setup.invalid.as_ref() == Some(field);
        col()
            .flex_none()
            .gap(px(5.))
            .child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(self.label(label))
                    .child(
                        ui::field(field, invalid, |input| {
                            ui::input_height(input.aria_label(label), self.target())
                        })
                        .flex_1()
                        .m(px(-ui::FIELD_GUTTER)),
                    ),
            )
            .when(invalid, |s| {
                s.child(self.error(self.setup.problem.clone().unwrap_or_default()))
            })
    }

    fn destination(&self) -> Div {
        let s = self.setup;
        let mut block = col()
            .flex_none()
            .gap(px(if self.compact { 6. } else { 8. }));
        if s.discovering.is_some() {
            return block.child(
                row()
                    .h(self.target())
                    .text_color(self.c.muted)
                    .child("Finding printers…"),
            );
        }
        let names = s
            .printers
            .iter()
            .map(printer_name)
            .chain(s.can_save.then(|| "Save as PDF".into()))
            .collect();
        let selected = s.printer.or_else(|| s.can_save.then_some(s.printers.len()));
        block = block
            .child(self.selector("Printer", names, selected, |i, e, w, cx| {
                if let Some(s) = e.dialog.as_mut().and_then(|d| d.print.as_deref_mut()) {
                    let index = (i < s.printers.len()).then_some(i);
                    if s.printer != index {
                        s.load_printer(index, &e.prefs.printing, w, cx);
                        e.refresh_print(w, cx);
                    }
                }
            }))
            .when_some(s.destination_problem(), |b, msg| {
                b.child(self.error(msg.into()))
            });
        if let Some(printer) = s.printer() {
            let copies = s.copies(self.cx);
            let step = |id, label, symbol, delta: i32| {
                ui::action_button(
                    id,
                    label,
                    self.cx.listener(move |editor, _, w, cx| {
                        if let Some(s) = editor.print_setup() {
                            s.step_copies(delta, w, cx);
                        }
                    }),
                )
                .enabled(
                    copies.as_ref().is_err()
                        || copies
                            .as_ref()
                            .is_ok_and(|n| if delta < 0 { *n > 1 } else { *n < 999 }),
                )
                .size(self.target())
                .child(icon(symbol, 15.))
            };
            block = block.child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(self.label("Copies"))
                    .child(ui::NumberControl {
                        label: "Copies",
                        style: ui::NumberStyle::Count(self.target()),
                        field: s.fields.copies.clone(),
                        invalid: copies.is_err(),
                        colors: self.c,
                        decrease: step("copies-less", "Fewer copies", "minus", -1),
                        increase: step("copies-more", "More copies", "plus", 1),
                    }),
            );
            if let Err(err) = copies {
                block = block.child(self.error(err.to_string()));
            }
            for (i, driver) in s.driver.iter().enumerate() {
                let choices = std::iter::once(("Printer default", (i, None)))
                    .chain(
                        driver
                            .option
                            .choices
                            .iter()
                            .enumerate()
                            .map(|(j, (_, label))| (label.as_str(), (i, Some(j)))),
                    )
                    .collect::<Vec<_>>();
                block = block.child(self.picker(
                    driver.label,
                    &choices,
                    (i, driver.selected),
                    |s, (i, selected)| {
                        if let Some(choice) = s.driver.get_mut(i) {
                            choice.selected = selected;
                        }
                    },
                ));
            }
            if pdf::spool::HAS_PRINTER_PREFERENCES {
                let name = printer.name.clone();
                block = block.child(
                    ui::action_button(
                        "printer-properties",
                        "Printer properties",
                        self.cx.listener(move |e, _, _, cx| {
                            if let Err(err) = pdf::open_printer_preferences(&name)
                                && let Some(s) = e.print_setup()
                            {
                                s.submission_error = Some(err.to_string());
                                cx.notify();
                            }
                        }),
                    )
                    .outline()
                    .h(self.target())
                    .child("Printer properties"),
                );
            }
            if printer.two_sided != Some(false) && s.options.mode != Mode::Booklet {
                block = block.child(self.picker(
                    "Sides",
                    &[
                        ("One-sided", Duplex::Off),
                        ("Flip on long edge", Duplex::LongEdge),
                        ("Flip on short edge", Duplex::ShortEdge),
                    ],
                    s.options.duplex,
                    |s, v| s.options.duplex = v,
                ));
            }
        }
        block
    }

    fn settings(&self) -> Div {
        let s = self.setup;
        let o = &s.options;
        let heading = |name: &'static str| {
            div()
                .flex_none()
                .mt(px(4.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name)
        };
        let modes = [
            (Mode::Size, "Size", "scan"),
            (Mode::Poster, "Poster", "grid-2x2"),
            (Mode::Multiple, "Multiple", "layout-grid"),
            (Mode::Booklet, "Booklet", "book-open"),
        ];
        let mode_buttons = col()
            .flex_none()
            .p(px(3.))
            .gap(px(3.))
            .squircle_frame(px(9.), self.c.soft, self.c.line)
            .children(modes.chunks(if self.compact { 2 } else { 4 }).map(|group| {
                row()
                    .gap(px(3.))
                    .children(group.iter().map(|&(mode, label, glyph)| {
                        self.button(label, label, move |s| s.options.mode = mode, o.mode != mode)
                            .flex_1()
                            .gap(px(5.))
                            .when(!self.compact, |b| b.flex_col().h(px(48.)))
                            .text_size(px(12.))
                            .selected(o.mode == mode)
                            .child(icon(glyph, 16.))
                            .child(label)
                    }))
            }));
        let mut fields = col()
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
            .child(heading("Destination"))
            .child(self.destination())
            .child(
                self.picker(
                    "Paper",
                    &s.papers
                        .iter()
                        .enumerate()
                        .map(|(i, p)| (p.label.as_str(), i))
                        .collect::<Vec<_>>(),
                    o.paper,
                    Setup::select_paper,
                ),
            )
            .child(self.checkbox(
                "grayscale",
                "Print in grayscale",
                o.grayscale,
                |s, checked| s.options.grayscale = checked,
            ))
            .child(heading("Pages to print"))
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
                fields.child(
                    self.button(
                        "print-selection",
                        "Selected pages",
                        |s| s.pages = Pages::Selection,
                        s.pages != Pages::Selection,
                    )
                    .outline()
                    .selected(s.pages == Pages::Selection)
                    .child(format!("Selected pages ({})", s.selection.len())),
                )
            })
            .when(s.pages == Pages::Range, |fields| {
                fields.child(self.field("Pages", &s.fields.range))
            })
            .child(heading("Page layout"))
            .child(mode_buttons);
        fields = match o.mode {
            Mode::Size => {
                let custom = matches!(o.sizing, SizeMode::Custom(_));
                fields
                    .child(self.picker(
                        "Scale",
                        &[
                            ("Fit", SizeMode::Fit),
                            ("Actual size", SizeMode::Actual),
                            ("Shrink oversized", SizeMode::Shrink),
                            ("Custom", SizeMode::Custom(100.)),
                        ],
                        if custom {
                            SizeMode::Custom(100.)
                        } else {
                            o.sizing
                        },
                        Setup::select_sizing,
                    ))
                    .when(custom, |s| {
                        s.child(self.field("Scale (%)", &self.setup.fields.scale))
                    })
            }
            Mode::Poster => fields
                .child(self.field("Tile scale (%)", &s.fields.tile))
                .child(self.field("Overlap (mm)", &s.fields.overlap))
                .child(
                    self.checkbox("cut-marks", "Cut marks", o.cuts, |s, checked| {
                        s.options.cuts = checked
                    }),
                ),
            Mode::Multiple => fields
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
            Mode::Booklet => fields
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
        if o.mode != Mode::Booklet {
            fields = fields.child(heading("Orientation")).child(self.choices(
                &[
                    ("Auto", Orientation::Auto),
                    ("Portrait", Orientation::Portrait),
                    ("Landscape", Orientation::Landscape),
                ],
                o.orientation,
                Setup::select_orientation,
            ));
        }
        let fields = fields
            .child(
                self.button(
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
                .child(icon(
                    if s.more { "chevron-up" } else { "chevron-down" },
                    14.,
                ))
                .child("More options"),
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
                    .child(heading("Comments & forms"))
                    .child(self.picker(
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
            .child(fields)
            .child(settings_fades(&s.scroll, self.c.bg))
            .child(scrollbar(&s.scroll))
    }
}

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
                            .rounded(ui::surface::CONTROL)
                            .border_1()
                            .focus_visible(|style| style.border_color(c.ring))
                            .when(selected, |tab| {
                                tab.squircle(ui::surface::CONTROL, c.bg).shadow_sm()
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
                    ui::action_button(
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
                    ui::action_button(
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
                .when(!inset, |col| col.child(file))
        } else {
            line.child(file.flex_1())
                .when(compact && !self.submitting, |r| r.child(self.tabs(c, cx)))
        }
    }

    fn expanded_preview(&self, c: Colors) -> Div {
        let mut pane = row()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .justify_center()
            .squircle(px(8.), c.canvas);
        if let Some(image) = &self.image {
            if self.enlarged {
                let dimensions = image.size(0);
                return pane.child(
                    div()
                        .id("print-pan")
                        .size_full()
                        .overflow_scrollbar()
                        .child(
                            img(image.clone())
                                .w(px(dimensions.width.0 as f32))
                                .h(px(dimensions.height.0 as f32))
                                .flex_none(),
                        ),
                );
            }
            pane = pane.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        }
        pane
    }

    fn expand_button(&self, compact: bool, cx: &Context<Editor>) -> ui::Button {
        ui::action_button(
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

    fn dimensions(&self, c: Colors) -> Div {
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

    fn preview(&self, controls: &Controls<'_>, layout: PreviewLayout) -> Div {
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
                ui::action_button(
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

    pub(super) fn job_summary(&self, cx: &App) -> (String, String) {
        let destination = self.printer().map(printer_name).unwrap_or_else(|| {
            if self.can_save {
                "Save as PDF".into()
            } else {
                "Choose a printer".into()
            }
        });
        if self.discovering.is_some() || self.driver_lookup.is_some() {
            return (destination, "Checking printer settings…".into());
        }
        let paper = &self.selected_paper().label;
        let Some(job) = &self.prepared else {
            return (destination, paper.clone());
        };
        let sides = job.sheets().len();
        let Ok(copies) = self.copies(cx) else {
            return (destination, paper.clone());
        };
        if self.printer.is_none() {
            return (
                destination,
                format!(
                    "{paper}  ·  {sides} {}",
                    if sides == 1 { "page" } else { "pages" }
                ),
            );
        }
        let sheets = if self.duplex() == Duplex::Off {
            sides
        } else {
            sides.div_ceil(2)
        } * copies as usize;
        let duplex = match self.duplex() {
            Duplex::Off => "One-sided",
            Duplex::LongEdge => "Two-sided, long edge",
            Duplex::ShortEdge => "Two-sided, short edge",
        };
        let count = if sheets == 1 {
            "1 sheet".into()
        } else {
            format!("{sheets} sheets")
        };
        let copies = if copies == 1 {
            "1 copy".into()
        } else {
            format!("{copies} copies")
        };
        (
            format!("{destination}  ·  {count}"),
            format!("{paper}  ·  {copies}  ·  {duplex}"),
        )
    }

    pub(in crate::dialogs) fn summary(
        &self,
        c: Colors,
        narrow: bool,
        inset: bool,
        cx: &Context<Editor>,
    ) -> Div {
        if inset {
            return row()
                .flex_1()
                .min_w_0()
                .debug_selector(|| "print-count".into())
                .gap(px(2.))
                .text_size(px(12.))
                .when_some(self.prepared.as_ref(), |row, job| {
                    let sides = job.sheets().len();
                    let current = self.index + 1;
                    let count = if sides < 100 {
                        format!("{current} of {sides}")
                    } else {
                        format!("{current} / {sides}")
                    };
                    row.child(self.expand_button(true, cx))
                        .child(div().min_w_0().child(count))
                });
        }
        let (destination, details) = self.job_summary(cx);
        col()
            .min_w_0()
            .when(narrow, |s| s.w_full().flex_none())
            .when(!narrow, |s| s.flex_1())
            .debug_selector(|| "print-count".into())
            .text_size(px(12.))
            .line_height(px(17.))
            .child(
                col()
                    .id("print-summary")
                    .max_h(px(51.))
                    .overflow_y_scroll()
                    .child(div().font_weight(FontWeight::MEDIUM).child(destination))
                    .child(div().text_color(c.muted).child(details)),
            )
    }

    pub(in crate::dialogs) fn view(
        &self,
        c: Colors,
        compact: bool,
        layout: PreviewLayout,
        cx: &Context<Editor>,
    ) -> Div {
        let controls = Controls {
            setup: self,
            cx,
            c,
            compact,
        };
        let mut content = col()
            .min_h_0()
            .flex_1()
            .mt(px(if compact { 8. } else { 16. }))
            .gap(px(8.));
        if self.expanded {
            return content
                .child(self.expanded_preview(c))
                .when(layout == PreviewLayout::Inset, |s| {
                    s.child(self.dimensions(c))
                });
        }
        if self.submitting {
            return content
                .items_center()
                .justify_center()
                .child(LiveRegion::new(
                    "print-submitting",
                    if self.printer.is_some() {
                        "Sending to printer…"
                    } else {
                        "Saving PDF…"
                    },
                ));
        }
        if compact {
            content = content.child(if self.show_preview {
                self.preview(&controls, layout)
            } else {
                controls.settings()
            });
        } else {
            content = content.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(24.))
                    .child(controls.settings())
                    .child(self.preview(&controls, layout)),
            );
        }
        let validation = self.validation(cx);
        let inline = self.invalid.is_some()
            || self.copies(cx).is_err()
            || self.destination_problem().is_some();
        let preview_error = compact && self.show_preview && validation.is_some();
        if let Some(error) = validation
            .filter(|_| !inline || preview_error)
            .or_else(|| self.submission_error.clone())
        {
            content = content.child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("print-error")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(60.))
                            .overflow_y_scroll()
                            .text_color(c.danger)
                            .child(LiveRegion::new("print-validation", error).assertive()),
                    )
                    .when(preview_error, |r| {
                        r.child(
                            ui::action_button(
                                "print-fix",
                                "Edit settings",
                                cx.listener(|e, _, w, cx| {
                                    if let Some(s) = e.print_setup() {
                                        s.show_preview = false;
                                        s.reveal_error.set(true);
                                        let field = s.invalid.clone().or_else(|| {
                                            s.copies(cx).is_err().then(|| s.fields.copies.clone())
                                        });
                                        if let Some(field) = field {
                                            field.update(cx, |f, cx| {
                                                f.focus(w, cx);
                                                f.select_all(w, cx);
                                            });
                                        } else {
                                            s.scroll.set_offset(Point::default());
                                            w.focus(&s.trigger("Printer", cx), cx);
                                        }
                                        cx.notify();
                                    }
                                }),
                            )
                            .h(px(44.))
                            .px(px(10.))
                            .outline()
                            .child("Edit"),
                        )
                    }),
            );
        } else if let Some(job) = &self.prepared {
            let crop = self.options.mode == Mode::Size
                && job.sheets().iter().any(|sheet| {
                    sheet.placed.iter().any(|p| {
                        let [left, bottom, right, top] = p.matrix.bbox(p.clip);
                        left < -0.01
                            || bottom < -0.01
                            || right > sheet.size.0 + 0.01
                            || top > sheet.size.1 + 0.01
                    })
                });
            if crop {
                content = content.child(
                    div()
                        .flex_none()
                        .text_color(c.danger)
                        .child("Content will be cropped."),
                );
            }
        }
        content
    }
}
