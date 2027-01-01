//! A proposal remains a draft until the user approves its complete batch of PDF edits.
use super::*;
use crate::ui::{button, inspector, labeled, spacer, surface::SurfaceExt as _};
use gpui_component::live_region::LiveRegion;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use panel::note;
use suggestions::{Suggestion, suggestion_rows};

impl Studio {
    pub(super) fn suggestion(&self, index: usize) -> Option<Suggestion<'_>> {
        suggestion_rows(self.review.suggestions())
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
        let picker = ::ui::action_button(
            "studio-type",
            format!("Field type, {}", label(kind)),
            |_, _, cx| cx.stop_propagation(),
        )
        .outline()
        .h(px(if compact { 44. } else { 36. }))
        .w_full()
        .px(px(8.))
        .gap(px(8.))
        .child(icon(kind.icon(), 16.))
        .child(label(kind))
        .child(spacer())
        .child(icon("chevron-down", 14.))
        .choice_menu(move |menu, w, _| {
            let mut menu = menu
                .accessibility_label("Field type")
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
                        .icon(icon(choice.icon(), 16.).mr(px(4.)))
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
                .review
                .suggestions()
                .iter()
                .filter_map(|edit| match edit {
                    Edit::AddField {
                        name: Some(n),
                        rect,
                        ..
                    } if n == &name => Some(crate::geometry::user_to_view(page, *rect)),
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
        if let Some(proposal) = self.studio.review.proposal_mut() {
            proposal.focused = Some(name);
            self.scroll_to_suggestion();
        }
    }

    pub(super) fn scroll_to_suggestion(&self) {
        if self.studio.review.focused().is_none() {
            return;
        }
        if let Some(index) = suggestion_rows(self.studio.review.suggestions())
            .iter()
            .position(|row| Some(row.name) == self.studio.review.focused())
        {
            self.studio.scroll.scroll_to_item(index);
        }
    }

    pub(super) fn edit_suggestion(&mut self, index: usize, value: &str, kind: Kind) -> Result<()> {
        let doc = self
            .workspace
            .primary
            .session
            .get(self.id()?)
            .context("Open a PDF first.")?;
        let proposal = self.studio.review.proposal_mut().context("Select a suggestion first.")?;
        proposal.focused = suggestions::revise(
            &mut proposal.edits,
            &mut proposal.excluded,
            &doc.form,
            index,
            value,
            kind,
        )?;
        self.scroll_to_suggestion();
        Ok(())
    }

    pub(crate) fn studio_review_header(&self, short: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let header = inspector::panel()
            .flex_none()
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
        if self.studio.review.detecting() {
            return header
                .child(
                    row()
                        .gap(px(8.))
                        .child(gpui_component::spinner::Spinner::new())
                        .child(LiveRegion::new("studio-status", "Detecting fields…")),
                )
                .child(cancel.w_full());
        }
        let total = suggestion_rows(self.studio.review.suggestions()).len();
        let count = total.saturating_sub(self.studio.review.proposal().map_or(0, |proposal| proposal.excluded.len()));
        let add = format!("Add {count} field{}", if count == 1 { "" } else { "s" });
        header
            .child(
                row()
                    .justify_between()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Page {}", self.page() + 1)),
                    )
                    .child(
                        LiveRegion::new("studio-status", format!("{count} of {total} included"))
                            .text_color(c.muted),
                    ),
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
            suggestion_rows(self.studio.review.suggestions())
                .into_iter()
                .enumerate()
                .map(|(row_index, suggestion)| {
                    let Suggestion {
                        index,
                        name,
                        kind,
                        options,
                    } = suggestion;
                    let active = self.studio.review.focused() == Some(name);
                    let checked = !self.studio.review.excluded(name);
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
                                    .line_height(px(18.))
                                    .line_clamp(2)
                                    .child(name.to_owned()),
                            )
                            .child(
                                row()
                                    .gap(px(5.))
                                    .min_w_0()
                                    .child(icon(kind.icon(), 13.).text_color(c.muted))
                                    .child(
                                        note(detail, c)
                                            .truncate()
                                            .when(active && !self.colors().dark, |s| {
                                                s.text_color(c.muted.blend(c.fg.alpha(0.1)))
                                            }),
                                    ),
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
                            s.squircle(::ui::surface::CONTROL, c.tint.opacity(0.65))
                        })
                        .child(check)
                        .child(reveal)
                        .child(edit)
                }),
        )
    }
}
