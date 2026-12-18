//! A proposal remains a draft until the user approves its complete batch of PDF edits.
use super::*;
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use panel::{Suggestion, note, suggestion_rows};
use ui::{button, inspector, labeled, spacer, surface::SurfaceExt as _};

impl Studio {
    pub(super) fn suggestion(&self, index: usize) -> Option<Suggestion<'_>> {
        suggestion_rows(&self.suggestions)
            .into_iter()
            .find(|row| row.index == index)
    }
}

impl Editor {
    pub(crate) fn suggestion_type_picker(
        &self,
        index: usize,
        kind: Kind,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let Some(row) = self.studio.suggestion(index) else {
            return div();
        };
        let grouped = row.options.len() > 1;
        let label = move |choice: Kind| match (grouped, choice) {
            (true, Kind::Radio) => "Radio group",
            (true, Kind::Check) => "Split into checkboxes",
            _ => choice.label(),
        };
        let editor = cx.weak_entity();
        let picker = ui::action_button(
            "studio-type",
            format!("Field type, {}", label(kind)),
            |_, _, cx| cx.stop_propagation(),
        )
        .outline()
        .h(px(if compact { 44. } else { 36. }))
        .w_full()
        .px(px(10.))
        .gap(px(8.))
        .child(icon(kind.icon(), 16.))
        .child(label(kind))
        .child(spacer())
        .child(icon("chevron-down", 14.))
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, w, _| {
            let mut menu = menu
                .accessibility_label("Field type")
                .min_w(px(208.))
                .scrollable(true)
                .max_h((w.viewport_size().height - px(96.)).clamp(px(100.), px(320.)));
            let choices: &[Kind] = if grouped {
                &[Kind::Radio, Kind::Check]
            } else {
                &Kind::ALL
            };
            for &choice in choices {
                let editor = editor.clone();
                menu = menu.item(
                    PopupMenuItem::new(label(choice))
                        .checked(kind == choice)
                        .on_click(move |_, _, cx| {
                            let _ = editor.update(cx, |e, cx| {
                                // Keep the choice in the dialog until Apply commits both edits.
                                if let Some(Form::Studio(Property::Suggestion {
                                    index: target,
                                    kind,
                                })) = e.dialog.as_mut().map(|d| &mut d.form)
                                    && *target == index
                                {
                                    *kind = choice;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        });
        col()
            .flex_none()
            .mt(px(16.))
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(c.muted)
                    .child("Field type"),
            )
            .child(picker)
            .when(grouped, |s| s.child(note(row.options.join("  /  "), c)))
    }
}

fn conflicting_names(a: &str, b: &str) -> bool {
    let parent = |a: &str, b: &str| b.strip_prefix(a).is_some_and(|rest| rest.starts_with('.'));
    a == b || parent(a, b) || parent(b, a)
}

impl Editor {
    pub(crate) fn reviewing_fields(&self) -> bool {
        self.studio.reviewing()
    }

    pub(super) fn studio_reveal_suggestion(&mut self, name: String, from_row: bool) {
        if from_row {
            let Some(doc) = self.doc() else { return };
            let page = &doc.info.pages[self.page()];
            let bounds = self
                .studio
                .suggestions
                .iter()
                .filter_map(|edit| match edit {
                    Edit::AddField {
                        name: Some(n),
                        rect,
                        ..
                    } if n == &name => Some(content::user_to_view(page, *rect)),
                    _ => None,
                })
                .reduce(|a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                });
            if let Some(bounds) = bounds {
                self.reveal_page_rect(bounds, px(18.));
            }
        }
        self.studio.review_name = Some(name);
        self.scroll_to_suggestion();
    }

    pub(super) fn scroll_to_suggestion(&self) {
        if self.studio.review_name.is_none() {
            return;
        }
        if let Some(index) = suggestion_rows(&self.studio.suggestions)
            .iter()
            .position(|row| Some(row.name) == self.studio.review_name.as_deref())
        {
            self.studio.scroll.scroll_to_item(index);
        }
    }

    pub(super) fn edit_suggestion(&mut self, index: usize, value: &str, kind: Kind) -> Result<()> {
        let row = self
            .studio
            .suggestion(index)
            .context("This suggestion is no longer available.")?;
        let split = row.options.len() > 1 && kind != row.kind;
        ensure!(
            !split || kind == Kind::Check,
            "Split this group into checkboxes before changing individual types."
        );
        let change_type = kind != row.kind;
        let old = row.name.to_owned();
        if old != value {
            self.rename_suggestion(&old, value)?;
        }
        if split {
            self.split_radio_group(value);
        } else {
            // Preserve detector-specific settings whenever the type stays the same.
            if change_type
                && let Edit::AddField { kind: field, .. } = &mut self.studio.suggestions[index]
            {
                *field = kind.field(None);
            }
            self.studio.review_name = Some(value.into());
        }
        self.scroll_to_suggestion();
        Ok(())
    }

    fn rename_suggestion(&mut self, old: &str, value: &str) -> Result<()> {
        ensure!(
            value.split('.').all(|part| !part.trim().is_empty()),
            "Enter a name without empty sections."
        );
        let conflicts = |other: &str| conflicting_names(value, other);
        ensure!(
            !self.doc().unwrap().form.iter().any(|f| conflicts(&f.name))
                && !self
                    .studio
                    .suggestions
                    .iter()
                    .any(|e| matches!(e, Edit::AddField { name: Some(n), .. } if n != old && conflicts(n))),
            "Choose a name that isn’t already in use."
        );
        for edit in &mut self.studio.suggestions {
            match edit {
                Edit::AddField {
                    name: Some(name),
                    kind,
                    ..
                } if name == old => {
                    *name = value.into();
                    if let NewField::Radio { group, .. } = kind {
                        *group = Some(value.into());
                    }
                }
                Edit::SetFieldProps { name, .. } if name == old => *name = value.into(),
                _ => {}
            }
        }
        if self.studio.excluded.remove(old) {
            self.studio.excluded.insert(value.into());
        }
        Ok(())
    }

    fn split_radio_group(&mut self, group: &str) {
        let mut taken: Vec<_> = self
            .doc()
            .unwrap()
            .form
            .iter()
            .map(|f| f.name.clone())
            .chain(
                suggestion_rows(&self.studio.suggestions)
                    .into_iter()
                    .map(|r| r.name.to_owned()),
            )
            .collect();
        let skipped = self.studio.excluded.remove(group);
        let mut previous = None;
        self.studio.review_name = None;
        // Detection emits each widget followed by its appearance and page rotation.
        for edit in &mut self.studio.suggestions {
            match edit {
                Edit::AddField {
                    name: Some(name),
                    kind,
                    ..
                } if name == group => {
                    let NewField::Radio { export, .. } = kind else {
                        continue;
                    };
                    let base = format!("{group} {export}").replace('.', " ");
                    let unique = (1..)
                        .map(|i| {
                            if i == 1 {
                                base.clone()
                            } else {
                                format!("{base} {i}")
                            }
                        })
                        .find(|candidate| !taken.iter().any(|n| conflicting_names(candidate, n)))
                        .unwrap();
                    taken.push(unique.clone());
                    if skipped {
                        self.studio.excluded.insert(unique.clone());
                    }
                    self.studio
                        .review_name
                        .get_or_insert_with(|| unique.clone());
                    *name = unique.clone();
                    *kind = NewField::CheckBox;
                    previous = Some(unique);
                }
                Edit::SetFieldProps { name, props } if name == group => {
                    if let Some(next) = previous.take() {
                        *name = next;
                        if let Some((i, _)) = &mut props.rotation {
                            *i = 0;
                        }
                        if let Some((i, _)) = &mut props.rect {
                            *i = 0;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn studio_review_header(&self, short: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let header = inspector::panel()
            .flex_none()
            .border_b_1()
            .border_color(c.line)
            .when(short, |s| s.pb(px(4.)).gap(px(4.)));
        let cancel = labeled(
            "studio-cancel",
            "",
            "Cancel",
            Command::Studio(Action::Cancel),
            cx,
        )
        .outline()
        .justify_center();
        if self.studio.job.is_some() {
            return header
                .child(
                    row()
                        .gap(px(8.))
                        .child(gpui_component::spinner::Spinner::new())
                        .child(LiveRegion::new("studio-status", "Detecting fields…")),
                )
                .child(cancel.w_full());
        }
        let total = suggestion_rows(&self.studio.suggestions).len();
        let count = total.saturating_sub(self.studio.excluded.len());
        let add = format!("Add {count} field{}", if count == 1 { "" } else { "s" });
        header
            .child(
                LiveRegion::new(
                    "studio-status",
                    format!("Page {} · {count} of {total} included", self.page() + 1),
                )
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.muted),
            )
            .when(!short, |s| {
                s.child(note(
                    "Select a name to locate the field. Uncheck it to skip.",
                    c,
                ))
            })
            .child(
                row().gap(px(8.)).child(cancel).child(
                    button(
                        "studio-apply",
                        add.clone(),
                        Command::Studio(Action::Apply),
                        cx,
                    )
                    .primary()
                    .enabled(count > 0)
                    .h(px(32.))
                    .flex_1()
                    .justify_center()
                    .child(add),
                ),
            )
    }

    pub(super) fn review_rows(&self, inner: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        inner.pt(px(8.)).gap(px(4.)).children(
            suggestion_rows(&self.studio.suggestions)
                .into_iter()
                .enumerate()
                .map(|(row_index, suggestion)| {
                    let Suggestion {
                        index,
                        name,
                        kind,
                        options,
                    } = suggestion;
                    let active = self.studio.review_name.as_deref() == Some(name);
                    let checked = !self.studio.excluded.contains(name);
                    let detail = if options.is_empty() {
                        kind.label().to_owned()
                    } else {
                        format!("Radio group · {}", options.join(" / "))
                    };
                    let check = inspector::panel_control(
                        ("studio-include", index),
                        format!("Include {name}"),
                        false,
                        c,
                        cx,
                        move |e, w, cx| e.dispatch(Command::Studio(Action::Include(index)), w, cx),
                    )
                    .without_pressed_fill()
                    .reveal_on_focus(&self.studio.scroll)
                    .role(Role::CheckBox)
                    .aria_toggled(checked.into())
                    .size(px(32.))
                    .justify_center()
                    .px_0()
                    .child(inspector::toggle_mark(checked, c));
                    let reveal = inspector::panel_control(
                        ("studio-suggestion", index),
                        format!("Show {name} on page · {detail}"),
                        false,
                        c,
                        cx,
                        move |e, w, cx| e.dispatch(Command::Studio(Action::Reveal(index)), w, cx),
                    )
                    .without_pressed_fill()
                    .reveal_on_focus(&self.studio.scroll)
                    .aria_selected(active)
                    .min_w_0()
                    .flex_1()
                    .h_auto()
                    .min_h(px(44.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(px(17.))
                                    .line_clamp(2)
                                    .child(name.to_owned()),
                            )
                            .child(
                                note(detail, c)
                                    .truncate()
                                    .when(active && !self.prefs.dark, |s| {
                                        s.text_color(c.muted.blend(c.fg.alpha(0.1)))
                                    }),
                            ),
                    );
                    let edit = button(
                        SharedString::from(format!("studio-edit-{index}")),
                        format!("Edit {name}"),
                        Command::Ask(Form::Studio(Property::Suggestion { index, kind })),
                        cx,
                    )
                    .row_action("Edit field", &self.studio.scroll, row_index)
                    .size(px(32.))
                    .items_center()
                    .justify_center()
                    .text_color(c.muted)
                    .child(icon("pencil", 13.));
                    row()
                        .w_full()
                        .flex_none()
                        .px(px(4.))
                        .when(active, |s| {
                            s.squircle(ui::surface::CONTROL, c.tint.opacity(0.65))
                        })
                        .child(check)
                        .child(reveal)
                        .child(edit)
                }),
        )
    }
}
