//! Form controls for PDF widgets, including value selection and page navigation.
mod dialog;
use super::*;
use skaf_pdf_engine::{FieldValue, FormField, FormFieldKind, FormWidget, field_flags};
#[cfg(all(test, debug_assertions))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "GPUI's test attribute does not mark its function body as a Rust test for Clippy"
)]
mod choice_tests;
mod choices;
use choices::{ChoiceKind, ChoiceState};
mod fields;
use crate::ui::{bind, control};
use fields::{
    FieldSection, Target, display_values, editable, field_details, field_label, field_pages,
    field_rows_by_page, number_repeated_labels, shared_answer, targets,
};

mod inline;
pub(crate) mod studio;
pub(crate) use inline::ActiveField;

#[derive(Clone)]
pub(crate) struct FieldOptions {
    state: ChoiceState,
    expanded: bool,
    scroll: ScrollHandle,
}

impl FieldOptions {
    pub(crate) fn custom_changed(&mut self) {
        self.state.custom_changed();
    }

    fn move_highlight(&mut self, backwards: bool) {
        self.expanded = true;
        if let Some(row) = self.state.move_highlight(backwards) {
            self.scroll.scroll_to_item(row);
        }
    }

    fn press_space(&mut self) {
        if self.state.kind == ChoiceKind::Combo && !self.expanded {
            self.expanded = true;
        } else {
            self.state.choose(self.state.highlight);
        }
    }
}

impl Editor {
    fn form_entry_at(&self, index: usize) -> Option<(&FormField, Target)> {
        let fields = &self.doc()?.form;
        let target = *targets(fields).get(index)?;
        let field = fields.get(target.field)?;
        Some((field, target))
    }

    pub(super) fn form_field_at(&self, index: usize) -> Option<(&FormField, Option<usize>)> {
        let (field, target) = self.form_entry_at(index)?;
        Some((field, target.widget))
    }

    pub(crate) fn has_form_rows(&self) -> bool {
        self.doc().is_some_and(|doc| fields::has_rows(&doc.form))
    }

    pub(crate) fn form_hit(&self, page: usize, point: [f64; 2]) -> Option<usize> {
        self.form_target_at(page, point).map(|(index, _)| index)
    }

    fn form_target_at(&self, page: usize, point: [f64; 2]) -> Option<(usize, Target)> {
        let fields = &self.doc()?.form;
        targets(fields).into_iter().enumerate().find(|(_, target)| {
            let Some((_, Some(widget))) = target.resolve(fields) else {
                return false;
            };
            let [l, b, r, t] = widget.rect;
            widget.page == Some(page) && (l..=r).contains(&point[0]) && (b..=t).contains(&point[1])
        })
    }

    pub(crate) fn password_field(&self, index: usize) -> bool {
        self.form_field_at(index)
            .is_some_and(|(field, _)| field.has(field_flags::PASSWORD))
    }

    fn linked_field_name(&self, name: &str) -> bool {
        self.doc()
            .is_some_and(|doc| doc.form.iter().filter(|f| f.name == name).take(2).count() > 1)
    }

    pub(crate) fn field_options(&self, index: usize, page: Option<usize>) -> Option<FieldOptions> {
        let (field, widget) = self.form_field_at(index)?;
        Some(FieldOptions {
            state: ChoiceState::new(field, widget, self.linked_field_name(&field.name), page)?,
            expanded: true,
            scroll: ScrollHandle::new(),
        })
    }

    pub(crate) fn open_form_field(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.enter_field(index, true, w, cx)
    }

    fn enter_field(
        &mut self,
        index: usize,
        toggle: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let (field, widget) = self
            .form_field_at(index)
            .context("This field is no longer available.")?;
        let target = widget.and_then(|i| field.widgets.get(i));
        ensure!(editable(field, target), "This field is read only.");
        let page = target.and_then(|widget| widget.page);
        let checkbox = (toggle && field.kind == FormFieldKind::CheckBox).then(|| {
            let value =
                choices::toggle_checkbox(field, widget, self.linked_field_name(&field.name));
            Edit::SetFieldValue {
                name: field.name.clone(),
                value,
            }
        });
        self.close_grid();
        if let Some(page) = page
            && page != self.page()
        {
            self.goto(page, cx);
        }
        if let Some(edit) = checkbox {
            return self.edit(edit, cx);
        }
        if let Some(page) = page {
            self.start_inline_field(index, page, w, cx)?;
        } else {
            self.show(Form::Field(index), w, cx);
        }
        Ok(())
    }

    pub(crate) fn apply_field(
        &mut self,
        index: usize,
        options: Option<&FieldOptions>,
        text: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let (field, widget) = self
            .form_field_at(index)
            .context("This field is no longer available.")?;
        ensure!(
            editable(field, widget.and_then(|i| field.widgets.get(i))),
            "This field is read only."
        );
        let value = match options {
            Some(options) => options.state.value(text)?,
            None if field.value.first().map(String::as_str).unwrap_or_default() == text => None,
            None => {
                ensure!(
                    !field.has(field_flags::REQUIRED) || !text.trim().is_empty(),
                    "Enter an answer before continuing."
                );
                Some(FieldValue::Text(text))
            }
        };
        if let Some(value) = value {
            self.edit(
                Edit::SetFieldValue {
                    name: field.name.clone(),
                    value,
                },
                cx,
            )?;
        }
        Ok(())
    }

    fn form_step(&mut self, index: usize, backwards: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.inline_field.is_some() {
            if self.finish_inline_field(w, cx)
                && let Some(next) = self.next_eligible_field(Some(index), backwards)
                && let Err(error) = self.enter_field(next, false, w, cx)
            {
                self.message(error.to_string(), cx);
            }
            return;
        }
        let Some(d) = self.dialog.as_ref() else {
            return;
        };
        let options = d.field_options.clone();
        let text = d
            .input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        let return_focus = d.return_focus.clone();
        let result = self
            .apply_field(index, options.as_ref(), text, cx)
            .and_then(|_| {
                if let Some(next) = self.next_eligible_field(Some(index), backwards) {
                    self.enter_field(next, false, w, cx)?;
                    if let Some(d) = self.dialog.as_mut() {
                        d.return_focus = return_focus;
                    }
                } else {
                    self.dispatch(Command::Dismiss, w, cx);
                }
                Ok(())
            });
        if let Err(err) = result {
            if let Some(d) = self.dialog.as_mut() {
                d.error = Some(err.to_string());
            }
            cx.notify();
        }
    }

    fn next_eligible_field(&self, index: Option<usize>, backwards: bool) -> Option<usize> {
        let fields = &self.doc()?.form;
        let items = targets(fields);
        let current = index.and_then(|i| items.get(i)).and_then(|target| {
            let (field, widget) = target.resolve(fields)?;
            (field.kind == FormFieldKind::Radio)
                .then_some((field.name.as_str(), widget.and_then(|w| w.page)))
        });
        let eligible = |&(i, target): &(usize, &Target)| {
            let Some((field, widget)) = target.resolve(fields) else {
                return false;
            };
            let page = widget.and_then(|w| w.page);
            (index.is_some() || page == Some(self.page()))
                && editable(field, widget)
                && current != Some((field.name.as_str(), page))
                && (if backwards {
                    i < index.unwrap_or(usize::MAX)
                } else {
                    index.is_none_or(|index| i > index)
                })
        };
        if backwards {
            items
                .iter()
                .enumerate()
                .rev()
                .find(eligible)
                .map(|(i, _)| i)
        } else {
            items.iter().enumerate().find(eligible).map(|(i, _)| i)
        }
    }

    pub(crate) fn install_input_keys(window: &Window, cx: &mut Context<Self>) {
        let editor = cx.weak_entity();
        let owner = window.window_handle().window_id();
        // GPUI resolves its tab traversal binding before ordinary key listeners.
        let keys = cx.intercept_keystrokes(move |ev, w, cx| {
            if w.window_handle().window_id() != owner
                || !matches!(
                    ev.keystroke.key.as_str(),
                    "tab" | "up" | "down" | "space" | "enter" | "escape"
                )
            {
                return;
            }
            let _ = editor.update(cx, |editor, cx| {
                let key = &ev.keystroke;
                let m = key.modifiers;
                // Let the document handle Tab before the window moves focus.
                if key.key == "tab"
                    && !(m.platform || m.alt || m.control || m.function)
                    && editor.dialog.is_none()
                    && !editor.combine_open()
                    && editor.word().is_some()
                    && editor.focus.is_focused(w)
                {
                    editor.word_key(key, w, cx);
                    return;
                }
                // Handle Return once before the field or a default button can
                // consume or propagate it. Keep modified shortcuts untouched.
                // An open popup owns Enter and Escape ahead of drafts on the page.
                if (editor.comment.is_some() || editor.inline_field.is_some())
                    && gpui_base::GlobalState::is_in_deferred_context(cx)
                {
                    return;
                }
                if editor.comment.is_some() {
                    if editor.comment_key(key, w, cx) {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                    return;
                }
                if key.key == "enter"
                    && !(m.platform || m.alt || m.control || m.function)
                    && editor.dialog.is_none()
                    && editor.panel == Some(Panel::Search)
                    && editor
                        .find_ui
                        .search
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(w)
                {
                    editor.next_result(m.shift, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if editor.inline_field.is_some() {
                    if editor.inline_key(key, w, cx) {
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                    return;
                }
                editor.form_key(key, w, cx);
            });
        });
        cx.on_release(move |_, _| drop(keys)).detach();
    }

    fn form_key(&mut self, keystroke: &Keystroke, w: &mut Window, cx: &mut Context<Self>) {
        let modifiers = keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt || modifiers.function {
            return;
        }
        let key = keystroke.key.as_str();
        let backwards = modifiers.shift;
        let Some(d) = self.dialog.as_mut() else {
            if key == "tab"
                && !self.in_studio()
                && self.tool == Tool::Select
                && !self.grid()
                && self.focus.is_focused(w)
                && let Some(index) = self.next_eligible_field(None, backwards)
            {
                if let Err(err) = self.enter_field(index, false, w, cx) {
                    self.notice_error(err, cx);
                }
                w.prevent_default();
                cx.stop_propagation();
                return;
            }
            return;
        };
        let Form::Field(index) = d.form else {
            return;
        };
        if key == "tab" {
            self.form_step(index, backwards, w, cx);
        } else if let Some(options) = d.field_options.as_mut() {
            let typing = d
                .input
                .as_ref()
                .is_some_and(|input| input.focus_handle(cx).is_focused(w));
            match key {
                "up" | "down" if !options.state.is_custom() || !typing => {
                    options.move_highlight(key == "up");
                    d.error = None;
                    cx.notify();
                }
                "space" if !typing => {
                    options.press_space();
                    d.error = None;
                    cx.notify();
                }
                "enter" if d.input.is_none() => self.dispatch(Command::Accept, w, cx),
                _ => return,
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    pub(crate) fn pages_have_fields(&self, pages: &[usize]) -> bool {
        self.doc().is_some_and(|doc| {
            doc.form.iter().any(|field| {
                field
                    .widgets
                    .iter()
                    .any(|w| w.page.is_some_and(|page| pages.contains(&page)))
            })
        })
    }

    pub(crate) fn copy_form_pages(
        &mut self,
        pages: Vec<usize>,
        at: usize,
        independent: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let edit = if independent {
            Edit::DuplicatePagesIndependent {
                pages,
                at: Some(at),
            }
        } else {
            Edit::DuplicatePages {
                pages,
                at: Some(at),
            }
        };
        self.edit(edit, cx)?;
        self.goto(at, cx);
        self.message(
            if independent {
                "Pages duplicated with independent fields."
            } else {
                "Pages duplicated with linked fields."
            },
            cx,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
