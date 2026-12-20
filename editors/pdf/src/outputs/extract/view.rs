use super::*;

impl Editor {
    pub(crate) fn organizer_panel(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let c = self.colors();
        let busy = self.organizer.busy;
        let presets = self.page_range_presets(cx);
        let range = &self.organizer.range;
        let invalid = self.organizer.range_error.is_some();
        let page_actions = [
            ("g-dupe", "copy", "Duplicate pages", Command::Duplicate),
            ("g-blank", "file-plus", "Insert blank page", Command::Blank),
            (
                "g-import",
                "file-input",
                "Insert from file",
                Command::Pick(Pick::Insert),
            ),
            ("g-prev", "arrow-left", "Move earlier", Command::Move(-1)),
            ("g-next", "arrow-right", "Move later", Command::Move(1)),
        ];
        let controls = col()
            .id("organizer-controls")
            .w(px(RAIL_WIDTH))
            .flex_none()
            .min_h_0()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(c.line)
            .bg(c.bg)
            .px(px(14.))
            .pt(px(10.))
            .gap(px(12.))
            .child(
                row()
                    .gap(px(5.))
                    .child(
                        btn(
                            "g-close",
                            "arrow-left",
                            "Close Organize pages",
                            Command::Grid,
                            cx,
                        )
                        .enabled(!busy),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Organize pages"),
                    ),
            )
            .child(
                col()
                    .flex_none()
                    .gap(px(3.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Pages selected"),
                    )
                    .child(
                        InputGroup::new("page-selection-group")
                            .with_size(gpui_component::Size::Medium)
                            .invalid(invalid)
                            .disabled(busy)
                            .input(InputGroupInput::new(range).aria_label("Pages selected"))
                            .addon(
                                InputGroupAddon::new("page-selection-addon")
                                    .align(InputGroupAddonAlignment::InlineEnd)
                                    .h_full()
                                    .p(px(0.))
                                    .w(px(32.))
                                    .border_s(px(1.), cx)
                                    .border_color(c.line)
                                    .child(presets),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(if invalid { c.danger } else { c.muted })
                            .child(self.organizer.range_error.clone().unwrap_or_else(|| {
                                format!("{} of {} selected", self.selection.len(), self.count())
                            })),
                    ),
            )
            .child(
                col()
                    .flex_none()
                    .gap(px(4.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Page actions"))
                    .child(
                        row()
                            .gap(px(2.))
                            .child(
                                btn(
                                    "g-left",
                                    "rotate-ccw",
                                    "Rotate left",
                                    Command::Rotate(-90),
                                    cx,
                                )
                                .enabled(!busy && !invalid),
                            )
                            .child(
                                btn(
                                    "g-right",
                                    "rotate-cw",
                                    "Rotate right",
                                    Command::Rotate(90),
                                    cx,
                                )
                                .enabled(!busy && !invalid),
                            )
                            .child(
                                btn("g-delete", "trash", "Delete pages", Command::Delete, cx)
                                    .enabled(
                                        !busy && !invalid && self.selection.len() < self.count(),
                                    ),
                            )
                            .child(spacer())
                            .child(self.extract_popover(cx)),
                    )
                    .child(div().h(px(1.)).w_full().bg(c.line).my(px(2.)))
                    .child(
                        labeled("g-split", "scissors", "Split", Command::Split, cx)
                            .w_full()
                            .justify_start()
                            .enabled(!busy && self.count() > 1),
                    )
                    .children(
                        page_actions
                            .into_iter()
                            .map(|(id, symbol, label, command)| {
                                labeled(id, symbol, label, command, cx)
                                    .w_full()
                                    .justify_start()
                                    .enabled(
                                        !busy && (!invalid || matches!(id, "g-blank" | "g-import")),
                                    )
                            }),
                    ),
            );
        skaf_ui::smooth_scroll(controls)
    }

    fn page_range_presets(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        use gpui_component::menu::DropdownMenu as _;
        let editor = cx.weak_entity();
        let busy = self.organizer.busy;
        let c = self.colors();
        MenuButton::new("page-range-presets")
            .debug_selector(|| "page-range-presets".into())
            .accessibility_label("Page selection presets")
            .tooltip("Page selection presets")
            .custom(
                ButtonCustomVariant::new(cx)
                    .hover(c.hover.into())
                    .active(c.hover.into()),
            )
            .disabled(busy)
            .w(px(31.))
            .h(px(30.))
            .p_0()
            .rounded(ButtonRounded::None)
            .rounded_e(ui::surface::CONTROL - px(1.), cx)
            .child(icon("chevron-down", 15.))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (label, parity) in [
                    ("All pages", None),
                    ("Odd pages", Some(0)),
                    ("Even pages", Some(1)),
                ] {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            let pages: BTreeSet<_> = (0..editor.count())
                                .filter(|page| parity.is_none_or(|parity| page % 2 == parity))
                                .collect();
                            if !pages.is_empty() {
                                editor.selection = pages;
                                editor.sync_organizer_range(window, cx);
                                if let Some(&page) = editor.selection.first() {
                                    if let Some(id) = editor.active {
                                        editor.tabs.view_mut(id).page = page;
                                    }
                                    editor.reveal_grid_page(page);
                                }
                                cx.notify();
                            }
                        });
                    }));
                }
                menu
            })
    }

    fn extract_popover(&self, cx: &Context<Self>) -> Popover {
        let c = self.colors();
        let state = &self.organizer;
        let busy = state.busy;
        let allowed = !self.selection.is_empty() && state.range_error.is_none();
        let can_delete = self.selection.len() < self.count();
        let confirm = if busy { "Extracting…" } else { "Extract" };
        let trigger = action_button(
            "g-export",
            "Extract pages",
            cx.listener(|editor, event: &ClickEvent, window, cx| {
                if matches!(event, ClickEvent::Keyboard(_)) {
                    editor.dispatch(Command::Extract, window, cx);
                }
            }),
        )
        .h(px(32.))
        .px(px(7.))
        .gap(px(5.))
        .outline()
        .selected(state.extract_open)
        .enabled(allowed && !busy)
        .tip("Extract pages")
        .child(icon("file-output", 15.))
        .child("Extract");
        let content = col()
            .id("extract-options")
            .debug_selector(|| "extract-options".into())
            .w(px(254.))
            .gap(px(5.))
            .p(px(12.))
            .squircle_frame(px(10.), c.bg, c.line)
            .shadow_lg()
            .child(
                Checkbox::new("extract-delete")
                    .debug_selector(|| "extract-delete".into())
                    .w_full()
                    .h(px(28.))
                    .label("Delete pages after extracting")
                    .checked(state.delete && can_delete)
                    .disabled(busy || !can_delete)
                    .on_change(cx.listener(|editor, value: &bool, _, cx| {
                        editor.organizer.delete = *value;
                        editor.organizer.extract_error = None;
                        cx.notify();
                    })),
            )
            .child(
                Checkbox::new("extract-separate")
                    .debug_selector(|| "extract-separate".into())
                    .w_full()
                    .h(px(28.))
                    .label("Extract pages as separate files")
                    .checked(state.separate)
                    .disabled(busy)
                    .on_change(cx.listener(|editor, value: &bool, _, cx| {
                        editor.organizer.separate = *value;
                        editor.organizer.extract_error = None;
                        cx.notify();
                    })),
            )
            .when(!can_delete, |card| {
                card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Keep at least one page in the source PDF."),
                )
            })
            .when(self.doc().is_some_and(|doc| doc.info.encrypted), |card| {
                card.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Extracted PDFs open without the source password."),
                )
            })
            .when_some(state.extract_error.clone(), |card, error| {
                card.child(div().text_size(px(12.)).text_color(c.danger).child(error))
            })
            .child(
                row().justify_end().mt(px(4.)).child(
                    action_button(
                        "confirm-extract",
                        confirm,
                        cx.listener(|editor, _, window, cx| {
                            if let Err(error) = editor.start_extraction(window, cx) {
                                editor.organizer.extract_error = Some(format!("{error:#}"));
                                cx.notify();
                            }
                        }),
                    )
                    .h(px(32.))
                    .px(px(12.))
                    .primary()
                    .enabled(allowed && !busy)
                    .child(confirm),
                ),
            );
        let editor = cx.weak_entity();
        Popover::new("extract-popover")
            .anchor(Anchor::LeftCenter)
            .offset(px(8.))
            .open(state.extract_open)
            .overlay_closable(!busy)
            .trigger_with(move |_, _, _| trigger.into_any_element())
            .on_open_change(move |open, _, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if !editor.organizer.busy {
                        if *open && allowed {
                            editor.organizer.extract_open = true;
                        } else {
                            editor.organizer.dismiss();
                        }
                        cx.notify();
                    }
                });
            })
            .content(move |_, _, _| content)
    }
}
