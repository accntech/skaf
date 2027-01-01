mod inventory;
use super::*;
use crate::ui::{button, inspector, labeled};
use Command::Studio as Run;
use gpui_component::{
    live_region::LiveRegion,
    menu::{DropdownMenu as _, PopupMenuItem},
};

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
                skaf_pdf_engine::form_scripts::Format::Date(_)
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

fn section() -> Div {
    col().flex_none().pt(px(crate::ui::SECTION_GAP)).gap(px(8.))
}

// Match the other inspectors' section layout while keeping inline inputs
// mounted and in their existing tab order.
pub(super) fn property_block(
    title: &'static str,
    symbol: &'static str,
    body: Div,
    c: Colors,
) -> Div {
    col()
        .flex_none()
        .child(
            row()
                .min_h(px(32.))
                .gap(px(6.))
                .px(px(6.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(icon(symbol, 13.).text_color(c.muted))
                .child(title),
        )
        .child(body.px(px(6.)))
}

impl Editor {
    pub(crate) fn studio_has_context(&self) -> bool {
        self.studio.canvas.placing().is_some() || self.studio_target().is_some()
    }

    pub(crate) fn studio_title(&self) -> &'static str {
        if self.studio.reviewing() {
            "Review fields"
        } else if self.studio.canvas.placing().is_some() {
            "Field placement"
        } else if self.studio_target().is_some() {
            "Field properties"
        } else {
            "Form Studio"
        }
    }

    pub(crate) fn studio_compact_prompt(&self, cx: &Context<Self>) -> Option<Div> {
        let c = self.colors();
        let (symbol, title, caption, command) = if let Some(kind) = self.studio.canvas.placing() {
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
            let current = self.studio.review.focused();
            let caption = if self.studio.review.detecting() {
                "Detecting fields…"
            } else if current.is_some_and(|n| self.studio.review.excluded(n)) {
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
        if self.reviewing_fields() || self.studio.canvas.placing().is_some() || short {
            return None;
        }
        Some(
            inspector::panel()
                .flex_none()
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
                    section().child(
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
        if let Some(kind) = self.studio.canvas.placing() {
            let label = if self.studio.selected.is_some() {
                "Add radio option"
            } else {
                kind.label()
            };
            let info = &doc.info.pages[self.page()];
            let [x, y, right, bottom] = kind.centered([info.width.into(), info.height.into()]);
            let context = match kind {
                Kind::Radio if self.studio.selected.is_some() => {
                    Some("Add a choice to the selected group.")
                }
                Kind::Radio => Some("Place the first choice, then add options to its group."),
                Kind::Comb => {
                    Some("Draw one field for the full entry. Each box holds one character.")
                }
                Kind::Signature => Some("Use Fill & sign to draw a handwritten signature."),
                _ => None,
            };
            let field = col()
                .gap(px(5.))
                .child(
                    row()
                        .gap(px(8.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon(kind.icon(), 16.))
                        .child(label),
                )
                .when_some(context, |body, text| body.child(note(text, c)));
            let size = col()
                .gap(px(5.))
                .child(
                    row()
                        .justify_between()
                        .gap(px(8.))
                        .child(note("Default size", c))
                        .child(div().child(format!("{:.0} × {:.0} pt", right - x, bottom - y))),
                )
                .child(note(
                    "Click on the page to use the default size, or drag to draw the field.",
                    c,
                ));
            let actions = col()
                .gap(px(4.))
                .child(
                    labeled(
                        "studio-center",
                        "object-align-center",
                        "Center on page",
                        Run(Action::Center),
                        cx,
                    )
                    .w_full()
                    .justify_center()
                    .reveal_on_focus(&self.studio.scroll)
                    .primary()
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
                    .w_full()
                    .justify_center()
                    .reveal_on_focus(&self.studio.scroll)
                    .tip("Cancel placement  Esc"),
                );
            return inner.child(
                crate::ui::section_list()
                    .id("studio-placement-panel")
                    .debug_selector(|| "studio-placement-panel".into())
                    .text_size(px(13.))
                    .child(property_block("Field type", "list", field, c))
                    .child(property_block("Placement", "scan-line", size, c))
                    .child(property_block("Quick actions", "ellipsis", actions, c)),
            );
        }
        if let Some((field, i)) = self.studio_target() {
            return inner.child(with_fill(
                col()
                    .debug_selector(|| "studio-properties-panel".into())
                    .text_size(px(13.))
                    .child(
                        div()
                            .px(px(6.))
                            .pb(px(4.))
                            .child(self.field_switcher(doc, field, i, cx)),
                    )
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
            let detect = col()
                .gap(px(6.))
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
                .when_some(self.studio.review.notice().cloned(), |p, text| {
                    p.child(
                        LiveRegion::new("studio-status", text)
                            .text_size(px(12.))
                            .text_color(c.muted),
                    )
                });
            let field_types = col()
                .gap(px(2.))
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
                        14.,
                    ))
                    .text_color(c.muted)
                    .child("More field types"),
                )
                .when(open, |p| {
                    p.children(Kind::ALL[4..].iter().copied().map(place))
                });
            panel = panel
                .child(self.pdf_group("pdf-studio-detect-group", "Detect fields", detect, cx))
                .child(self.pdf_group("pdf-studio-add-group", "Add a field", field_types, cx));
        }
        inner.child(with_fill(panel.child(self.field_inventory(doc, cx))))
    }
}
