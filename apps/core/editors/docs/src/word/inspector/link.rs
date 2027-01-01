use super::*;

pub(in crate::word) struct LinkInputs {
    label: Entity<InputState>,
    url: Entity<InputState>,
    selection: skaf_docs::Selection,
    revision: u64,
    editable_label: bool,
    editing: bool,
}

fn selection_label(session: &WordSession) -> Option<String> {
    skaf_docs::selection_is_one_line(session).then(|| session.selected_text())
}

impl LinkInputs {
    pub(in crate::word) const SECTION: &'static str = "word-link-details";

    pub(in crate::word) fn new<Editor: crate::Host>(
        session: &WordSession,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let selected = selection_label(session);
        let label = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Text to display")
                .default_value(selected.as_deref().unwrap_or("Selected text").to_owned())
        });
        let url = cx.new(|cx| InputState::new(w, cx).placeholder("https://example.com"));
        for field in [&label, &url] {
            cx.subscribe_in(field, w, |editor, input, event, w, cx| {
                let Some(form) = editor.word().and_then(|t| t.fields.link_inputs.as_ref()) else {
                    return;
                };
                if input != &form.label && input != &form.url {
                    return;
                }
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if input == &form.label {
                        w.focus(&form.url.focus_handle(cx), cx);
                    } else {
                        editor.apply_word_link(w, cx);
                    }
                }
                cx.notify();
            })
            .detach();
        }
        Self {
            label,
            url,
            selection: session.sel.clone(),
            revision: session.rev(),
            editable_label: selected.is_some(),
            editing: false,
        }
    }

    pub(in crate::word) fn edit(&mut self, url: SharedString, w: &mut Window, cx: &mut App) {
        self.editing = true;
        self.url.update(cx, |state, cx| {
            state.set_value(url, w, cx);
            state.select_all(w, cx);
        });
    }

    pub(in crate::word) fn focus(&self, w: &mut Window, cx: &mut App) {
        let first = if self.selection.is_collapsed() {
            &self.label
        } else {
            &self.url
        };
        w.focus(&first.focus_handle(cx), cx);
    }

    // The inspector stays open while the user selects a different passage on the page.
    pub(super) fn sync_selection(&mut self, session: &WordSession, w: &mut Window, cx: &mut App) {
        if self.selection == session.sel && self.revision == session.rev() {
            return;
        }
        if self.editing {
            self.editing = false;
            self.url.update(cx, |state, cx| state.set_value("", w, cx));
        }
        if !self.selection.is_collapsed() || !session.sel.is_collapsed() {
            let selected = selection_label(session);
            self.editable_label = selected.is_some();
            self.label.update(cx, |state, cx| {
                state.set_value(selected.unwrap_or_else(|| "Selected text".into()), w, cx)
            });
        }
        self.selection = session.sel.clone();
        self.revision = session.rev();
    }

    fn address(&self, cx: &App) -> Result<String, &'static str> {
        links::web_address(&self.url.read(cx).value())
    }

    pub(super) fn panel<Editor: crate::Host>(
        &self,
        tab: &WordTab,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let enabled = tab.command_enabled("insert.link");
        let address = self.address(cx);
        let error = address
            .as_ref()
            .err()
            .filter(|_| !self.url.read(cx).value().is_empty());
        let entry = |id: &'static str,
                     title: &'static str,
                     input: &Entity<InputState>,
                     editable: bool,
                     invalid| {
            col()
                .min_w_0()
                .child(div().text_size(px(12.)).text_color(c.muted).child(title))
                .child(
                    field(input, invalid, |i| {
                        input_height(
                            i.aria_label(title)
                                .disabled(!enabled || !editable)
                                .cleanable(editable)
                                .text_size(px(13.)),
                            px(32.),
                        )
                    })
                    .mx(px(-::ui::FIELD_GUTTER))
                    .debug_selector(move || id.into()),
                )
        };
        let mut details = col()
            .gap(px(2.))
            .child(entry(
                "word-link-label",
                "Text to display",
                &self.label,
                self.editable_label,
                false,
            ))
            .child(entry(
                "word-link-url",
                "Web address",
                &self.url,
                true,
                error.is_some(),
            ));
        let hint = div()
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(c.muted);
        if let Some(error) = error {
            details = details.child(
                hint.debug_selector(|| "word-link-error".into())
                    .text_color(c.danger)
                    .child(*error),
            );
        } else if let Some(host) = address
            .as_deref()
            .ok()
            .and_then(platform::document_links::host)
        {
            details = details.child(
                row()
                    .gap(px(6.))
                    .text_color(c.muted)
                    .child(::ui::icon("link-2", 14.))
                    .child(hint.flex_1().min_w_0().truncate().child(host.to_owned())),
            );
        } else if self.selection.is_collapsed() && self.label.read(cx).value().is_empty() {
            details = details.child(hint.child("Leave the text blank to display the web address."));
        }
        tab.property_group(Self::SECTION, "Link details", details, cx)
    }

    pub(super) fn footer<Editor: crate::Host>(&self, enabled: bool, cx: &Context<Editor>) -> Div {
        let (button, action) = if self.editing {
            ("word-link-update", "Update link")
        } else {
            ("word-link-insert", "Insert link")
        };
        col().flex_none().gap(px(6.)).px(px(15.)).py(px(10.)).child(
            action_button(
                button,
                action,
                cx.listener(|editor, _, w, cx| editor.apply_word_link(w, cx)),
            )
            .enabled(enabled && self.address(cx).is_ok())
            .primary()
            .w_full()
            .labeled("link-2", action),
        )
    }
}

trait WordInspectorLinkExt: crate::Host {
    fn apply_word_link(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        let Some(inputs) = &tab.fields.link_inputs else {
            return;
        };
        if !tab.inspector
            || tab.panel != Link
            || !tab.command_enabled("insert.link")
            || inputs.selection != tab.session.sel
            || inputs.revision != tab.session.rev()
        {
            return;
        }
        let Ok(url) = inputs.address(cx) else { return };
        let mut params = json!({"url": url});
        let label = inputs.label.read(cx).value();
        // Omitting text preserves the selection or uses the URL at a caret.
        if inputs.editable_label && !label.trim().is_empty() {
            params["text"] = json!(label.as_str());
        }
        let rev = tab.session.rev();
        self.run_word("insert.link", params, w, cx);
        if self.word().is_some_and(|t| t.session.rev() != rev) {
            let action = if crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
                Action::ClosePanel
            } else {
                Action::Panel(Tools)
            };
            self.dispatch(Command::Word(action), w, cx);
        }
    }
}
impl<T: crate::Host> WordInspectorLinkExt for T {}
