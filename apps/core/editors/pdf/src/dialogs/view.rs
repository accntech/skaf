use super::*;
use ::ui::dialog;
use gpui_component::{FocusTrapElement as _, live_region::LiveRegion};

impl Editor {
    pub fn dialog_view(
        &self,
        d: &Dialog,
        progress: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let viewport = window.viewport_size();
        let c = self.colors();
        let palette = d.form.is_menu();
        let documents = matches!(d.form, Form::Documents);
        let unlocking = d.form.unlock_path().is_some();
        let printing = d.body.print().is_some();
        let page_export = matches!(&d.form, Form::Output(form) if form.has_page_export());
        let protecting = matches!(d.form, Form::Protect);
        let protecting_word = matches!(d.form, Form::ProtectWord(_));
        let removing_password = matches!(
            d.form,
            Form::RemovePdfPassword | Form::RemoveWordPassword(_)
        );
        let password_dialog = unlocking || protecting || protecting_word || removing_password;
        let stamped = d.stamp.is_some();
        let style_dialog = d.body.style().is_some();
        let compressed = match &d.form {
            Form::Compressed(bytes, original) => Some((bytes.len(), *original)),
            _ => None,
        };
        let width = f32::from(viewport.width);
        let compact = if printing {
            crate::ui::compact_workspace(width)
        } else {
            width < 600.
        };
        let suggestion = match d.form {
            Form::Studio(forms::studio::Property::Suggestion { index, kind }) => {
                Some((index, kind))
            }
            _ => None,
        };
        let short = (printing || suggestion.is_some() || d.body.chart().is_some())
            && viewport.height < px(460.);
        let padding = if documents {
            px(10.)
        } else if style_dialog {
            px(14.)
        } else if d.body.chart().is_some() && width < 360. {
            px(8.)
        } else if d.body.chart().is_some() && compact {
            px(12.)
        } else {
            dialog::PADDING
        };
        let body_bottom_padding = if short || (printing && compact) {
            px(8.)
        } else {
            padding
        };
        let has_close_button = palette
            || d.body.settings().is_some()
            || matches!(d.form, Form::Error(_) | Form::MissingRecent(_));
        let narrow = width < 530.;
        let nested = d.body.print().is_some_and(|s| s.nested());
        let preview_layout = if narrow
            && viewport.height < px(500.)
            && d.body
                .print()
                .is_some_and(|s| s.show_preview && !s.submitting())
        {
            print::PreviewLayout::Inset
        } else if short && compact && width >= 490. {
            print::PreviewLayout::Beside
        } else {
            print::PreviewLayout::Below
        };
        let inset = preview_layout == print::PreviewLayout::Inset;
        let title = || dialog::title(d.title.clone());
        let password_header =
            |symbol: &'static str, subtitle: Option<SharedString>, danger: bool| {
                let badge = if danger {
                    row()
                        .size(px(44.))
                        .flex_none()
                        .justify_center()
                        .squircle(px(11.), c.danger.alpha(if c.dark { 0.2 } else { 0.1 }))
                        .child(::ui::icon(symbol, 22.).text_color(c.danger))
                } else {
                    row()
                        .size(px(44.))
                        .flex_none()
                        .justify_center()
                        .squircle_frame(px(11.), c.footer, c.line)
                        .child(::ui::icon(symbol, 22.).text_color(c.accent))
                };
                row().flex_none().gap(px(12.)).child(badge).child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(title())
                        .when_some(subtitle, |s, name| {
                            s.child(document_name(name).text_color(c.muted))
                        }),
                )
            };
        let header = if let Some(s) = d.body.print() {
            s.header(
                self.doc()
                    .map(|doc| doc.name.clone())
                    .or_else(|| self.word().map(|tab| tab.display_name().to_owned()))
                    .unwrap_or_default(),
                c,
                compact,
                narrow,
                inset,
                cx,
            )
        } else if let Some(path) = d.form.unlock_path() {
            password_header("lock", Some(document::name(path).into()), false)
        } else if protecting {
            password_header(
                "lock-keyhole",
                self.doc().map(|doc| doc.name.clone().into()),
                false,
            )
        } else if let Form::ProtectWord(id) = d.form {
            password_header(
                "lock-keyhole",
                self.workspace
                    .secondary
                    .get(id)
                    .map(|tab| tab.display_name().into()),
                false,
            )
        } else if let Form::RemovePdfPassword = d.form {
            password_header(
                "lock-open",
                self.doc().map(|doc| doc.name.clone().into()),
                true,
            )
        } else if let Form::RemoveWordPassword(id) = d.form {
            password_header(
                "lock-open",
                self.workspace
                    .secondary
                    .get(id)
                    .map(|tab| tab.display_name().into()),
                true,
            )
        } else if let Form::Output(form) = &d.form
            && let Some(summary) = self.image_export_summary(form)
        {
            row().flex_none().child(
                col()
                    .min_w_0()
                    .flex_1()
                    .gap(px(2.))
                    .child(title())
                    .child(document_name(summary).text_color(c.muted)),
            )
        } else {
            row()
                .flex_none()
                .child(title().flex_1().min_w_0())
                .when(has_close_button, |s| {
                    s.child(
                        btn("dismiss", "x", "Close", Command::Dismiss, cx)
                            .size(px(28.))
                            .mr(px(-5.))
                            .text_color(c.muted),
                    )
                })
        };
        let mut validation = d.error.as_ref().or_else(|| d.qr.error()).cloned().map(|e| {
            let message = div()
                .id("dialog-validation")
                .max_h(px(95.))
                .overflow_y_scroll()
                .mt(px(10.))
                .when(
                    matches!(
                        d.form,
                        Form::New(_) | Form::NumberPages | Form::Watermark | Form::Output(_)
                    ) || unlocking
                        || protecting
                        || protecting_word
                        || d.form.has_qr_preview(),
                    |s| {
                        s.mt(px(8.))
                            .max_h(px(if unlocking || protecting || protecting_word {
                                48.
                            } else {
                                32.
                            }))
                            .text_size(px(12.))
                            .line_height(px(16.))
                    },
                )
                .text_color(c.danger)
                .child(LiveRegion::new("dialog-error", e).assertive());
            div().child(::ui::smooth_scroll(message)).with_animation(
                "validation",
                motion::enter(140),
                |v, t| v.opacity(t).relative().top(px((1. - t) * 3.)),
            )
        });
        let mut action: SharedString = d.action.into();
        let mut enabled = true;
        let body_scrolls = d.body.chart().is_none()
            && ((compact && !palette && !printing && !page_export)
                || suggestion.is_some()
                || stamped
                || style_dialog
                || d.body.exam_choices().is_some()
                || d.form.has_qr_preview());
        let header = if let Some(chart) = d.body.chart() {
            chart.dialog.handle(
                header
                    .debug_selector(|| "word-chart-worksheet-handle".into())
                    .justify_between()
                    .gap(px(8.))
                    .pb(px(if short { 8. } else { 12. }))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(chart.summary()),
                    ),
            )
        } else {
            header
        };
        let mut body = col()
            .id("dialog-body")
            .when(body_scrolls, |s| s.overflow_y_scroll())
            .min_h_0()
            .px(padding)
            .pt(if short { px(8.) } else { padding })
            .pb(body_bottom_padding)
            .when(!documents, |s| s.child(header))
            .when_some(d.body.chart(), |s, chart| {
                let width = (viewport.width - px(24.)).min(dialog::WIDTH) - padding * 2.;
                let grid = div()
                    .id("chart-grid-scroll")
                    .debug_selector(|| "word-chart-worksheet-body".into())
                    .child(chart.panel(width, c, cx));
                s.debug_selector(|| "word-chart-worksheet".into())
                    .pb(px(if short { 8. } else { 16. }))
                    .child(chart.dialog.body(grid))
                    .when_some(chart.tools(cx), |s, tools| {
                        s.child(tools.flex_none().mt(px(8.)))
                    })
            })
            .when_some(d.body.print(), |s, setup| {
                let (label, valid) = setup.action(cx);
                action = label.into();
                enabled = valid;
                s.flex_1()
                    .child(setup.view(c, compact, preview_layout, window, cx))
            })
            .when_some(d.body.exam_choices(), |s, exam| {
                enabled = exam.changes() > 0;
                s.child(exam.view(c, viewport, cx))
            })
            .when(
                !unlocking
                    && !protecting
                    && !protecting_word
                    && !stamped
                    && compressed.is_none()
                    && !d.detail.is_empty(),
                |s| {
                s.child(::ui::smooth_scroll(
                    div()
                        .id("dialog-detail")
                        .max_h(px(105.))
                        .overflow_y_scroll()
                        .mt(px(8.))
                        .text_color(c.muted)
                        .text_size(px(if style_dialog { 12. } else { 14. }))
                        .line_height(px(if style_dialog { 17. } else { 20. }))
                        .child(d.detail.clone()),
                ))
            })
            .when_some(d.document.clone(), |s, (name, details)| {
                s.child(document_summary(name, details, c).mt(px(20.)))
            })
            .when_some(compressed, |s, (compressed, original)| {
                let saved = original.saturating_sub(compressed);
                let percentage = if original > 0 { 100. * saved as f64 / original as f64 } else { 0. };
                let measure = |label, value: String| {
                    row().h(px(28.)).gap(px(8.))
                        .child(div().flex_1().text_color(c.muted).child(label))
                        .child(div().font_weight(FontWeight::MEDIUM).child(value))
                };
                s.child(col().mt(px(20.)).text_size(px(13.))
                    .child(measure("Original size", document::size_label(original)))
                    .child(measure("Compressed size", document::size_label(compressed)))
                    .child(measure("Space saved", format!("{} ({percentage:.1}%)", document::size_label(saved))))
                    .child(div().mt(px(8.)).text_size(px(12.)).text_color(c.muted)
                        .child("Images may lose detail. Choose a name and location for the copy.")))
            })
            .when_some(d.input.as_ref().filter(|_| !stamped), |s, i| {
                if let Some(style) = d.body.style() {
                    enabled = style.ready(i, cx);
                    return s.child(style.view(i, c, cx));
                }
                if let Some(confirmation) = &d.password_confirmation {
                    let (score, strength_label) = password_strength(&i.read(cx).value());
                    let password_field = |field, label| {
                        col()
                            .gap(px(6.))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(label))
                            .child(
                                ::ui::field(field, d.error.is_some() || d.qr.error().is_some(), |input| {
                                    ::ui::input_height(input.aria_label(label).mask_toggle(), px(32.))
                                })
                                .m(px(-::ui::FIELD_GUTTER)),
                            )
                    };
                    let strength = row()
                        .gap(px(8.))
                        .mt(px(2.))
                        .child(row().flex_1().gap(px(4.)).children((0..4).map(|index| {
                            div()
                                .flex_1()
                                .h(px(3.))
                                .rounded(px(2.))
                                .bg(if index < score { c.accent } else { c.line })
                        })))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(c.muted)
                                .child(strength_label),
                        );
                    let hint = row()
                        .items_start()
                        .gap(px(7.))
                        .mt(px(2.))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(c.muted)
                        .child(::ui::icon("info", 14.).mt(px(1.5)).text_color(c.muted))
                        .child(
                            div().flex_1().min_w_0().child(format!(
                                "Takes effect when you save the {}. Passwords are case-sensitive and cannot be recovered if lost.",
                                if protecting { "PDF" } else { "DOCX" },
                            )),
                        );
                    return s.child(
                        col()
                            .mt(px(16.))
                            .gap(px(12.))
                            .child(password_field(i, "New password").child(strength))
                            .child(
                                password_field(confirmation, "Confirm password")
                                    .debug_selector(|| "word-password-confirmation".into()),
                            )
                            .children(validation.take())
                            .child(hint),
                    );
                }
                if documents {
                    let close = button("dismiss", "Close document search", Command::Dismiss, cx)
                        .tip("Close document search")
                        .size(px(28.))
                        .mr(px(-6.))
                        .text_color(c.muted)
                        .child(icon("x", 15.));
                    return s.child(
                        ::ui::field(i, d.error.is_some() || d.qr.error().is_some(), |input| {
                            input
                                .aria_label("Search documents")
                                .text_size(::ui::SEARCH_TEXT_SIZE)
                                .prefix(icon("search", 15.).text_color(c.muted))
                                .suffix(close)
                        })
                        .debug_selector(|| "document-search-field".into())
                        .mx(px(-::ui::FIELD_GUTTER))
                        .mt(px(-::ui::FIELD_GUTTER)),
                    );
                }
                let field = if let Some(max) = d.form.number_limit() {
                    let label = if matches!(d.form, Form::New(_)) {
                        "Pages"
                    } else {
                        "Starting number"
                    };
                    ::ui::NumberControl::new(i, label, "")
                        .invalid(d.error.is_some() || d.qr.error().is_some())
                        .height(px(if compact { 44. } else { 32. }))
                        .range(1., max as f64, 1.)
                        .fallback(1.)
                        .digits_only()
                        .build()
                } else {
                    ::ui::field(i, d.error.is_some() || d.qr.error().is_some(), |input| {
                        input
                            .when(matches!(d.form, Form::Commands), |input| {
                                input.text_size(::ui::SEARCH_TEXT_SIZE)
                            })
                            .when(unlocking, |input| input.mask_toggle())
                            .when(!d.detail.is_empty(), |input| {
                                input.aria_label(d.detail.clone())
                            })
                    })
                };
                if unlocking {
                    return s.child(
                        col()
                            .flex_none()
                            .mt(px(20.))
                            .gap(px(8.))
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Password")
                            .child(field.m(px(-::ui::FIELD_GUTTER))),
                    );
                }
                if let Form::New(settings) = d.form {
                    // The input emits PressEnter before propagating the action.
                    // Consume it here so Return cannot replace the selected page count.
                    let pages = col()
                        .on_action(|_: &gpui_component::input::Enter, _, cx| cx.stop_propagation())
                        .child(field.m(px(-::ui::FIELD_GUTTER)))
                        .children(validation.take());
                    return s.child(settings.view(pages, c, compact, cx).mt(px(20.)));
                }
                // Use the existing dialog padding for the gutter so the input
                // border still aligns with the title and footer actions.
                let gap = if suggestion.is_some() {
                    px(6.)
                } else if palette {
                    px(14.)
                } else {
                    px(16.)
                };
                s.child(
                    field
                        .m(px(-::ui::FIELD_GUTTER))
                        .mt(gap - px(::ui::FIELD_GUTTER)),
                )
            })
            .when_some(d.word_qr.as_ref(), |s, qr| {
                s.child(
                    div()
                        .mt(px(14.))
                        .debug_selector(|| "word-qr-text".into())
                        .capture_action(cx.listener(|editor, enter: &gpui_component::input::Enter, w, cx| {
                            if !enter.shift || enter.secondary {
                                editor.dispatch(Command::Accept, w, cx);
                                w.prevent_default();
                                cx.stop_propagation();
                            }
                        }))
                        .child(gpui_component::input::Textarea::new(&qr.input).aria_label(d.detail.clone())),
                )
            })
            .when(d.form.has_qr_preview(), |s| {
                enabled = d.qr.preview().is_some();
                s.child(self.qr_preview(d.qr.preview(), d.word_qr.is_some()))
            })
            .when_some(suggestion, |s, (index, kind)| {
                s.children(validation.take())
                    .child(self.suggestion_type_picker(index, kind, compact, cx))
            })
            .children(self.form_extra(d, cx))
            .children(self.stamp_controls(d, compact, cx))
            .when_some(
                if let Form::Output(f) = &d.form {
                    Some(f)
                } else {
                    None
                },
                |s, f| {
                    if let Some((fields, label, valid)) = self.export_fields(f, compact, viewport, cx) {
                        action = label;
                        enabled = valid;
                        s.child(fields)
                    } else {
                        s.child(self.output_fields(f, cx))
                    }
                },
            )
            .when(d.body.settings().is_none(), |s| s.children(validation.take()));

        if let Some(setup) = d.body.settings() {
            body = setup
                .view(c, width, window, cx)
                .children(validation.map(|v| div().mx(px(20.)).mb(px(10.)).flex_none().child(v)));
        }

        if documents {
            body = body
                .on_action(cx.listener(|editor, _: &NewFile, w, cx| {
                    editor.run_command(Command::Ask(Form::NewFile), w, cx);
                }))
                .on_action(cx.listener(|editor, _: &OpenFile, w, cx| {
                    editor.run_command(Command::Pick(Pick::Open), w, cx);
                }))
                .child(self.document_results(d, compact, window, cx));
        } else if palette {
            let query = d
                .input
                .as_ref()
                .map(|i| i.read(cx).value())
                .unwrap_or_default();
            let items = self.editor_menu_items(&d.form, &query, cx);
            let commands =
                col()
                    .id("commands-list")
                    .when(d.form.is_picker(), |s| s.track_focus(&d.submit))
                    .track_scroll(&d.scroll)
                    .min_h_0()
                    .max_h(px(356.))
                    .mt(px(12.))
                    .overflow_y_scroll()
                    .when(items.is_empty(), |s| {
                        s.child(
                            div()
                                .px(px(10.))
                                .py(px(14.))
                                .text_color(c.muted)
                                .child("No matching tools"),
                        )
                    })
                    .children(
                        items
                            .into_iter()
                            .enumerate()
                            .map(|(i, (symbol, title, cmd))| {
                                let unavailable_reason = self.menu_item_unavailable_reason(&cmd, cx);
                                let available = unavailable_reason.is_none();
                                let new_format = match cmd {
                                    Command::New(format) => Some(format),
                                    _ => None,
                                };
                                let checked = match cmd {
                                    Command::ToggleContinuous => self.view_continuous(),
                                    Command::ToggleFocusMode => self.focus_mode().is_some(),
                                    _ => false,
                                };
                                ::ui::control(("run", i), title, c)
                                    .debug_selector(move || format!("run-{i}"))
                                    .min_h(px(if compact { 44. } else { 36. }))
                                    .w_full()
                                    .gap(px(10.))
                                    .px(px(9.))
                                    .aria_disabled(!available)
                                    .when_some(unavailable_reason.clone(), |s, reason| {
                                        s.aria_description(reason)
                                    })
                                    .when(!available, |s| s.text_color(c.muted).cursor_default())
                                    .when(available && i == d.selected, |s| {
                                        s.surface(c.hover, None).aria_selected(true)
                                    })
                                    .child(icon(symbol, 16.).when_some(new_format, |icon, f| {
                                        icon.text_color(f.color(c))
                                    }))
                                    .child(
                                        col().min_w_0().flex_1().py(px(4.)).child(title)
                                            .when_some(unavailable_reason, |s, reason| {
                                                s.child(div().text_xs().child(reason))
                                            }),
                                    )
                                    .when(checked, |s| s.child(icon("check", 16.)))
                                    .when(available, |s| {
                                        s.on_click(cx.listener(move |s, _, w, cx| {
                                            s.run_command(cmd.clone(), w, cx)
                                        }))
                                    })
                            }),
                    );
            body = body.child(::ui::smooth_scroll_with(commands, &d.scroll));
        }

        let card = dialog::card(
            "dialog",
            d.body
                .print()
                .and_then(|s| s.nested_label())
                .unwrap_or(&d.title)
                .to_owned(),
            c,
        )
        .debug_selector(|| "dialog-card".into())
        .top(px((1. - progress) * 12.))
        .w_full()
        .max_w(px(if style_dialog {
            330.
        } else if d.body.exam_choices().is_some() {
            900.
        } else if printing && !compact {
            920.
        } else if suggestion.is_some() || matches!(d.form, Form::NewFile) {
            416.
        } else if password_dialog {
            448.
        } else if d.body.settings().is_some() {
            892.
        } else {
            f32::from(dialog::WIDTH)
        }))
        .when(printing, |s| s.h(px(700.)))
        .when(d.body.settings().is_some(), |s| {
            s.h(px(if width < 700. { 612. } else { 588. }))
        })
        .max_h(relative(if printing && compact { 0.97 } else { 0.9 }))
        .child(if body_scrolls && d.body.settings().is_none() {
            ::ui::smooth_scroll(body).into_any_element()
        } else {
            body.into_any_element()
        })
        .when(!palette && !nested && d.body.settings().is_none(), |s| {
            let footer_button = |id, label: SharedString, cmd| {
                button(id, label.clone(), cmd, cx)
                    .labeled("", label)
                    .when(inset, |b| b.px(px(8.)))
                    .when(printing, |b| b.w(px(if inset { 82. } else { 92. })))
                    .when(printing && compact, |b| b.h(px(44.)))
                    .when(style_dialog, |b| b.h(px(30.)).text_size(px(13.)))
            };
            let mut footer =
                dialog::footer(c, padding, short || style_dialog || (printing && compact))
                    .when(d.body.chart().is_some(), |footer| {
                        footer.debug_selector(|| "word-chart-worksheet-footer".into())
                    });
            if let Form::MissingRecent(path) = &d.form {
                footer = footer.child(
                    labeled(
                        "remove-from-list",
                        "",
                        "Remove from list",
                        Command::RemoveRecent(path.clone()),
                        cx,
                    )
                    .outline(),
                );
            } else if let Form::Close(_) = d.form {
                footer = footer.child(
                    button("discard", "Discard", Command::Discard, cx)
                        .danger()
                        .px(px(10.))
                        .h(px(32.))
                        .child("Discard"),
                );
            }
            s.child(
                footer
                    .when_some(d.body.print(), |s, p| {
                        s.child(p.summary(c, narrow, inset, cx))
                    })
                    .when(!printing || (narrow && !inset), |s| s.child(spacer()))
                    .when(!has_close_button, |s| {
                        let cancel = if d
                            .body
                            .exam_choices()
                            .is_some_and(word::ExamChoices::applied_item)
                        {
                            "Close"
                        } else {
                            "Cancel"
                        };
                        s.child(
                            footer_button("cancel", cancel.into(), Command::Dismiss)
                                .enabled(!d.body.print().is_some_and(|s| s.submitting()))
                                .outline(),
                        )
                    })
                    .child({
                        let accept = footer_button("accept", action, Command::Accept)
                            .enabled(enabled)
                            .track_focus(&d.submit);
                        if removing_password {
                            accept.danger()
                        } else {
                            accept.primary()
                        }
                    }),
            )
        })
        .when_some(d.body.chart(), |card, chart| {
            chart
                .dialog
                .place(card, viewport, px((1. - progress) * 12.))
        })
        .focus_trap("dialog", &d.scope);
        let shade = ::ui::dialog_backdrop(c).when(self.dialog.is_some() && has_close_button, |s| {
            s.on_click(cx.listener(|editor, _, w, cx| {
                editor.dispatch(Command::Dismiss, w, cx);
            }))
        });
        row()
            .id("shade")
            .absolute()
            .inset_0()
            .px(px(12.))
            .occlude()
            .justify_center()
            .opacity(progress)
            .when(documents, |s| {
                s.items_start().pt(px(::ui::chrome::TITLEBAR_HEIGHT))
            })
            .child(shade)
            .child(card)
            .when(self.dialog.is_some(), |s| {
                s.children(
                    d.body
                        .print()
                        .and_then(|p| p.options_popup(viewport, compact, body_bottom_padding, cx)),
                )
            })
            .when(self.dialog.is_none(), |s| {
                s.child(div().absolute().inset_0().occlude())
            })
    }
}

fn password_strength(password: &str) -> (usize, &'static str) {
    if password.is_empty() {
        return (0, "Enter a password");
    }
    let mut score = 0;
    if password.chars().count() >= 6 {
        score += 1;
    }
    if password.chars().count() >= 10 {
        score += 1;
    }
    if password.chars().any(char::is_uppercase) && password.chars().any(char::is_lowercase) {
        score += 1;
    }
    if password.chars().any(char::is_numeric) && password.chars().any(|ch| !ch.is_alphanumeric()) {
        score += 1;
    }
    let label = match score {
        0 => "Too short",
        1 => "Weak",
        2 => "Fair",
        3 => "Good",
        _ => "Strong",
    };
    (score, label)
}

#[cfg(test)]
mod tests {
    use super::password_strength;

    #[test]
    fn password_strength_scores_progressive_complexity() {
        assert_eq!(password_strength(""), (0, "Enter a password"));
        assert_eq!(password_strength("abc"), (0, "Too short"));
        assert_eq!(password_strength("abcdef"), (1, "Weak"));
        assert_eq!(password_strength("abcdefghij"), (2, "Fair"));
        assert_eq!(password_strength("Abcdefghij"), (3, "Good"));
        assert_eq!(password_strength("SkafDocs#2026"), (4, "Strong"));
    }
}
