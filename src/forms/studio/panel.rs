mod inventory;
use super::*;
use Command::Studio as Run;
use gpui_component::{
    live_region::LiveRegion,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use ui::{button, inspector, labeled};

impl Kind {
    pub(super) const ALL: [Kind; 8] = [
        Self::Text,
        Self::Check,
        Self::Radio,
        Self::Signature,
        Self::Comb,
        Self::Date,
        Self::Dropdown,
        Self::List,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Text => "Text field",
            Self::Check => "Checkbox",
            Self::Radio => "Radio button",
            Self::Signature => "Digital signature",
            Self::Comb => "Character boxes",
            Self::Date => "Date",
            Self::Dropdown => "Dropdown list",
            Self::List => "List box",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Text => "text-cursor-input",
            Self::Check => "square-check",
            Self::Radio => "circle-dot",
            Self::Signature => "file-pen-line",
            Self::Comb => "columns-3",
            Self::Date => "calendar-days",
            Self::Dropdown => "chevrons-up-down",
            Self::List => "list",
        }
    }
}

pub(super) fn describe(field: &FormField) -> (&'static str, &'static str) {
    let kind = match field.kind {
        FormFieldKind::Text if field.is_comb() => Kind::Comb,
        FormFieldKind::Text
            if matches!(
                field.actions.format,
                baya_pdf_engine::form_scripts::Format::Date(_)
            ) =>
        {
            Kind::Date
        }
        FormFieldKind::Text => Kind::Text,
        FormFieldKind::CheckBox => Kind::Check,
        FormFieldKind::Radio => Kind::Radio,
        FormFieldKind::Signature => Kind::Signature,
        FormFieldKind::Combo => Kind::Dropdown,
        FormFieldKind::List => Kind::List,
        FormFieldKind::PushButton => return ("square-mouse-pointer", "Button"),
    };
    (kind.icon(), kind.label())
}

pub(super) fn heading(label: impl Into<SharedString>, c: Colors) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.muted)
        .child(label.into())
}

pub(super) fn note(text: impl Into<SharedString>, c: Colors) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(c.muted)
        .child(text.into())
}

pub(super) fn section(c: Colors) -> Div {
    col()
        .flex_none()
        .mt(px(4.))
        .pt(px(12.))
        .gap(px(8.))
        .border_t_1()
        .border_color(c.line)
}

impl Editor {
    pub(crate) fn studio_has_context(&self) -> bool {
        self.studio.placing.is_some() || self.studio_target().is_some()
    }

    pub(crate) fn studio_title(&self) -> &'static str {
        if self.studio.reviewing() {
            "Review fields"
        } else if self.studio.placing.is_none() && self.studio_target().is_some() {
            "Field properties"
        } else {
            "Form Studio"
        }
    }

    pub(crate) fn studio_compact_prompt(&self, cx: &Context<Self>) -> Option<Div> {
        let c = self.colors();
        let (symbol, title, caption, command) = if let Some(kind) = self.studio.placing {
            let title = if self.studio.selected.is_some() {
                "Add radio option"
            } else {
                kind.label()
            };
            (
                kind.icon(),
                title.to_owned(),
                "Tap or drag on the page",
                labeled(
                    "studio-compact-cancel",
                    "",
                    "Cancel",
                    Run(Action::Cancel),
                    cx,
                ),
            )
        } else if self.studio.reviewing() {
            let current = self.studio.review_name.as_deref();
            let caption = if self.studio.job.is_some() {
                "Detecting fields…"
            } else if current.is_some_and(|n| self.studio.excluded.contains(n)) {
                "Skipped"
            } else if current.is_some() {
                "Included"
            } else {
                "Review suggestions"
            };
            (
                "scan-line",
                current.unwrap_or("Form Studio").to_owned(),
                caption,
                labeled(
                    "studio-return",
                    "list-checks",
                    "Back to review",
                    Run(Action::ReturnToInspector),
                    cx,
                ),
            )
        } else if let Some((field, i)) = self.studio_target() {
            let (icon, kind) = describe(field);
            let name = if field.kind == FormFieldKind::Radio {
                format!(
                    "{} · {}",
                    field.name,
                    field.export_of(i).unwrap_or("Option")
                )
            } else {
                field.name.clone()
            };
            (
                icon,
                name,
                kind,
                labeled(
                    "studio-return",
                    "sliders-horizontal",
                    "Properties",
                    Run(Action::ReturnToInspector),
                    cx,
                ),
            )
        } else {
            return None;
        };
        Some(
            row()
                .flex_none()
                .w_full()
                .h(px(48.))
                .bg(c.bg)
                .border_b_1()
                .border_color(c.line)
                .px(px(12.))
                .gap(px(8.))
                .child(icon(symbol, 16.))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(title))
                        .child(note(caption, c)),
                )
                .child(command.outline()),
        )
    }

    pub(crate) fn studio_footer(&self, short: bool, cx: &Context<Self>) -> Option<Div> {
        if self.reviewing_fields() || self.studio.placing.is_some() || short {
            return None;
        }
        Some(
            inspector::panel()
                .flex_none()
                .border_t_1()
                .border_color(self.colors().line)
                .px(px(16.))
                .pt(px(12.))
                .child(
                    labeled(
                        "studio-fill",
                        "signature",
                        "Fill & sign",
                        Command::TogglePanel(Panel::Fields),
                        cx,
                    )
                    .outline()
                    .justify_center()
                    .w_full(),
                ),
        )
    }

    pub(crate) fn studio_panel(
        &self,
        inner: Stateful<Div>,
        short: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let Some(doc) = self.doc() else { return inner };
        let inner = inner.track_scroll(&self.studio.scroll);
        let with_fill = |panel: Div| {
            panel.when(short, |s| {
                s.child(
                    section(c).child(
                        labeled(
                            "studio-fill",
                            "signature",
                            "Fill & sign",
                            Command::TogglePanel(Panel::Fields),
                            cx,
                        )
                        .outline()
                        .reveal_on_focus(&self.studio.scroll)
                        .justify_center()
                        .w_full(),
                    ),
                )
            })
        };
        let mut panel = inspector::panel().flex_none().text_size(px(13.));
        if !doc.allows_modification() {
            return inner.child(with_fill(
                panel.child(note("This PDF doesn’t allow form editing.", c)),
            ));
        }
        if self.studio.reviewing() {
            return self.review_rows(inner, cx);
        }
        if let Some(kind) = self.studio.placing {
            let label = if self.studio.selected.is_some() {
                "Add radio option"
            } else {
                kind.label()
            };
            let hint = match kind {
                Kind::Radio if self.studio.selected.is_some() => {
                    "Place another choice in the selected group."
                }
                Kind::Radio => "Place the first choice, then add options to its group.",
                Kind::Comb => "Draw one box for the full entry. Each cell holds one character.",
                Kind::Signature => {
                    "Place a field for a digital signature. Use Fill & sign to draw your own signature."
                }
                _ => "Click for the default size or drag to draw a field.",
            };
            return inner.child(
                panel
                    .child(
                        row()
                            .gap(px(8.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(icon(kind.icon(), 16.))
                            .child(label),
                    )
                    .child(note(hint, c))
                    .child(
                        labeled(
                            "studio-center",
                            "",
                            "Center on page",
                            Run(Action::Center),
                            cx,
                        )
                        .outline()
                        .justify_center()
                        .reveal_on_focus(&self.studio.scroll)
                        .tip("Place at page center  ↵"),
                    )
                    .child(
                        labeled(
                            "studio-stop",
                            "x",
                            "Cancel placement",
                            Run(Action::Cancel),
                            cx,
                        )
                        .justify_center()
                        .reveal_on_focus(&self.studio.scroll)
                        .tip("Cancel placement  Esc"),
                    ),
            );
        }
        if let Some((field, i)) = self.studio_target() {
            return inner.child(with_fill(
                panel
                    .child(self.field_switcher(doc, field, i, cx))
                    .child(self.studio_properties(field, i, cx)),
            ));
        } else {
            let place = |kind: Kind| {
                let hint = match kind {
                    Kind::Comb => "One character per box",
                    Kind::Signature => "Add a field for a digital signature",
                    Kind::Radio => "Start a group of mutually exclusive choices",
                    _ => kind.label(),
                };
                button(
                    ("studio-place", kind as usize),
                    kind.label(),
                    Run(Action::Place(kind)),
                    cx,
                )
                .h(px(32.))
                .w_full()
                .px(px(8.))
                .gap(px(8.))
                .text_size(px(13.))
                .justify_start()
                .reveal_on_focus(&self.studio.scroll)
                .tip(hint)
                .child(icon(kind.icon(), 16.))
                .child(kind.label())
            };
            let open = self.studio.more_fields;
            panel = panel
                .child(
                    labeled(
                        "studio-detect",
                        "scan-line",
                        "Detect fields on page",
                        Run(Action::Detect),
                        cx,
                    )
                    .reveal_on_focus(&self.studio.scroll)
                    .primary()
                    .w_full()
                    .justify_center(),
                )
                .when_some(self.studio.review_notice.clone(), |p, text| {
                    p.child(
                        LiveRegion::new("studio-status", text)
                            .text_size(px(12.))
                            .text_color(c.muted),
                    )
                })
                .child(
                    section(c)
                        .gap(px(4.))
                        .child(heading("Add a field", c))
                        .children(Kind::ALL[..4].iter().copied().map(place))
                        .child(
                            button(
                                "studio-more",
                                "More field types",
                                Run(Action::MoreFields),
                                cx,
                            )
                            .reveal_on_focus(&self.studio.scroll)
                            .expanded(open)
                            .justify_start()
                            .w_full()
                            .h(px(32.))
                            .px(px(8.))
                            .gap(px(8.))
                            .child(icon(
                                if open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                16.,
                            ))
                            .child("More field types"),
                        )
                        .when(open, |p| {
                            p.children(Kind::ALL[4..].iter().copied().map(place))
                        }),
                );
        }
        inner.child(with_fill(panel.child(self.field_inventory(doc, cx))))
    }
}
