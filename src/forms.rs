//! Form controls for PDF widgets, including value selection and page navigation.
use super::*;
use baya_pdf_engine::{FieldValue, FormField, FormFieldKind, FormWidget, field_flags};
use std::collections::BTreeMap;
use ui::{bind, control};

mod inline;
pub(crate) mod studio;
pub(crate) use inline::ActiveField;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    field: usize,
    widget: Option<usize>,
}

fn targets(fields: &[FormField]) -> Vec<Target> {
    let mut out = Vec::new();
    for (field, item) in fields.iter().enumerate() {
        if item.widgets.is_empty() {
            out.push(Target {
                field,
                widget: None,
            });
        }
        out.extend(
            item.widgets
                .iter()
                .enumerate()
                .filter(|(_, widget)| !widget.hidden)
                .map(|(widget, _)| Target {
                    field,
                    widget: Some(widget),
                }),
        );
    }
    out.sort_by_key(|target| {
        target.widget.map_or(usize::MAX, |widget| {
            fields[target.field].widgets[widget].tab
        })
    });
    out
}

impl Target {
    fn resolve(self, fields: &[FormField]) -> Option<(&FormField, Option<&FormWidget>)> {
        let field = fields.get(self.field)?;
        Some((field, self.widget.and_then(|i| field.widgets.get(i))))
    }
}

fn editable(field: &FormField, widget: Option<&FormWidget>) -> bool {
    !field.read_only()
        && widget.is_none_or(|w| !w.read_only)
        && matches!(
            field.kind,
            FormFieldKind::Text
                | FormFieldKind::Combo
                | FormFieldKind::List
                | FormFieldKind::Radio
                | FormFieldKind::CheckBox
        )
}

type FieldPages = HashMap<String, BTreeSet<usize>>;

fn field_pages(fields: &[FormField]) -> FieldPages {
    let mut pages = HashMap::<_, BTreeSet<_>>::new();
    for field in fields {
        pages
            .entry(field.name.clone())
            .or_default()
            .extend(field.widgets.iter().filter_map(|widget| widget.page));
    }
    pages
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FieldSection {
    Page(usize),
    Document,
}

impl FieldSection {
    fn for_widget(widget: Option<&FormWidget>) -> Self {
        widget
            .and_then(|w| w.page)
            .map_or(Self::Document, Self::Page)
    }

    fn label(self) -> String {
        match self {
            Self::Page(page) => format!("Page {}", page + 1),
            Self::Document => "Document fields".into(),
        }
    }
}

fn field_rows_by_page(fields: &[FormField]) -> BTreeMap<FieldSection, Vec<(usize, Target)>> {
    let mut sections = BTreeMap::<_, Vec<_>>::new();
    let mut radio_groups = BTreeSet::new();
    for (index, target) in targets(fields).into_iter().enumerate() {
        let Some((field, widget)) = target.resolve(fields) else {
            continue;
        };
        let section = FieldSection::for_widget(widget);
        if field.kind == FormFieldKind::Radio && !radio_groups.insert((&field.name, section)) {
            continue;
        }
        sections.entry(section).or_default().push((index, target));
    }
    sections
}

fn field_label(field: &FormField, index: usize) -> String {
    if let Some(tooltip) = field
        .tooltip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return tooltip.into();
    }
    let name = field.name.trim();
    let leaf = name.rsplit('.').next().unwrap_or(name).trim();
    let stem = leaf
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .trim_end_matches([' ', '_', '-'])
        .to_ascii_lowercase();
    let generic = stem.len() < leaf.len()
        && matches!(
            stem.as_str(),
            "field"
                | "text"
                | "textfield"
                | "text field"
                | "textbox"
                | "text box"
                | "group"
                | "radio"
                | "radio button"
                | "checkbox"
                | "check box"
                | "button"
                | "combo"
                | "combobox"
                | "combo box"
                | "dropdown"
                | "listbox"
                | "list box"
                | "signature"
        );
    if !generic && leaf.chars().any(char::is_alphabetic) {
        return name.into();
    }
    let kind = match field.kind {
        FormFieldKind::Text => "text field",
        FormFieldKind::CheckBox => "checkbox",
        FormFieldKind::Radio => "option group",
        FormFieldKind::PushButton => "button",
        FormFieldKind::Combo => "dropdown",
        FormFieldKind::List => "list",
        FormFieldKind::Signature => "signature field",
    };
    format!("Unnamed {kind} {}", index + 1)
}

fn number_repeated_labels(labels: &mut [String]) {
    let mut counts = HashMap::<String, usize>::new();
    for label in labels.iter() {
        *counts.entry(label.clone()).or_default() += 1;
    }
    let mut occurrences = HashMap::<String, usize>::new();
    for label in labels {
        let count = counts[label];
        if count > 1 {
            let occurrence = occurrences.entry(label.clone()).or_default();
            *occurrence += 1;
            *label = format!("{label} ({occurrence} of {count})");
        }
    }
}

fn shared_answer(
    field: &FormField,
    widget: Option<&FormWidget>,
    pages: &FieldPages,
) -> Option<String> {
    let page = widget.and_then(|w| w.page);
    let linked = pages
        .get(&field.name)
        .into_iter()
        .flatten()
        .copied()
        .filter(|other| Some(*other) != page);
    let shown: Vec<_> = linked
        .clone()
        .take(4)
        .map(|other| (other + 1).to_string())
        .collect();
    (!shown.is_empty()).then(|| {
        let extra = linked.count() - shown.len();
        let suffix = if extra > 0 {
            format!(" +{extra} more")
        } else {
            String::new()
        };
        let label = if shown.len() + extra == 1 {
            "page"
        } else {
            "pages"
        };
        format!(
            "Shares its answer with {label} {}{suffix}",
            shown.join(", ")
        )
    })
}

fn field_details(
    field: &FormField,
    widget: Option<&FormWidget>,
    pages: &FieldPages,
) -> Vec<String> {
    let mut details = Vec::new();
    if field.has(field_flags::REQUIRED) {
        details.push("Required".into());
    }
    if !editable(field, widget) {
        details.push("Read only".into());
    }
    details.extend(shared_answer(field, widget, pages));
    details
}

fn display_values(field: &FormField, widget: Option<usize>) -> String {
    if field.has(field_flags::PASSWORD) && field.value.iter().any(|s| !s.is_empty()) {
        return "Password entered".into();
    }
    let displayed = match field.kind {
        FormFieldKind::Combo | FormFieldKind::List if !field.selected.is_empty() => field
            .selected
            .iter()
            .filter_map(|&row| field.options.get(row))
            .map(|(value, label)| if label.is_empty() { value } else { label }.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        FormFieldKind::CheckBox => {
            let is_on = widget.map_or_else(|| !field.value.is_empty(), |i| field.widget_on(i));
            return if is_on { "Checked" } else { "Unchecked" }.into();
        }
        FormFieldKind::Radio => field.value.first().map_or_else(String::new, |state| {
            field.export_for_state(state).to_owned()
        }),
        _ => field.value.join(", "),
    };
    if displayed.is_empty() {
        match field.kind {
            FormFieldKind::Combo | FormFieldKind::List | FormFieldKind::Radio => {
                "No option selected"
            }
            _ => "Blank",
        }
        .into()
    } else {
        displayed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    Combo,
    List,
    Multiple,
    Radio,
    Checkbox,
}

#[derive(Clone)]
struct OptionRow {
    index: usize,
    label: String,
    selectable: bool,
    on_state: Option<String>,
}

#[derive(Clone)]
pub(crate) struct FieldOptions {
    kind: ChoiceKind,
    items: Vec<OptionRow>,
    selected: BTreeSet<usize>,
    highlight: usize,
    required: bool,
    editable_combo: bool,
    custom: bool,
    modified: bool,
    expanded: bool,
    linked_name: bool,
    scroll: ScrollHandle,
}

impl FieldOptions {
    fn new(field: &FormField, widget: Option<usize>, linked_name: bool) -> Option<Self> {
        let kind = match field.kind {
            FormFieldKind::Combo => ChoiceKind::Combo,
            FormFieldKind::List if field.has(field_flags::MULTI_SELECT) => ChoiceKind::Multiple,
            FormFieldKind::List => ChoiceKind::List,
            FormFieldKind::Radio => ChoiceKind::Radio,
            FormFieldKind::CheckBox => ChoiceKind::Checkbox,
            _ => return None,
        };
        let radio = kind == ChoiceKind::Radio;
        let checkbox = kind == ChoiceKind::Checkbox;
        let editable_combo = kind == ChoiceKind::Combo && field.has(field_flags::EDIT);
        let items: Vec<_> = if radio {
            field
                .widgets
                .iter()
                .enumerate()
                .filter_map(|(index, widget)| {
                    let label = field.export_of(index)?;
                    (!widget.hidden).then(|| OptionRow {
                        index,
                        label: label.to_owned(),
                        selectable: !widget.read_only,
                        on_state: widget.on_state.clone(),
                    })
                })
                .collect()
        } else if checkbox {
            vec![OptionRow {
                index: widget.unwrap_or(0),
                label: "Checked".into(),
                selectable: true,
                on_state: None,
            }]
        } else {
            field
                .options
                .iter()
                .enumerate()
                .map(|(index, (export, label))| OptionRow {
                    index,
                    label: if label.is_empty() {
                        export.clone()
                    } else {
                        label.clone()
                    },
                    selectable: true,
                    on_state: None,
                })
                .collect()
        };
        let selected: BTreeSet<_> = if radio || checkbox {
            items
                .iter()
                .filter(|row| field.widget_on(row.index))
                .map(|row| row.index)
                .collect()
        } else {
            field.selected.iter().copied().collect()
        };
        let highlight = items
            .iter()
            .position(|row| row.selectable && selected.contains(&row.index))
            .or_else(|| items.iter().position(|row| row.selectable))
            .unwrap_or(0);
        Some(Self {
            kind,
            items,
            highlight,
            custom: editable_combo && selected.is_empty() && !field.value.is_empty(),
            selected,
            required: field.has(field_flags::REQUIRED)
                || (radio && field.has(field_flags::NO_TOGGLE_TO_OFF)),
            editable_combo,
            modified: false,
            expanded: true,
            linked_name,
            scroll: ScrollHandle::new(),
        })
    }

    pub(crate) fn custom_changed(&mut self) {
        if self.editable_combo {
            self.custom = true;
            self.selected.clear();
            self.modified = true;
        }
    }

    fn choose(&mut self, row: usize) {
        let Some(item) = self.items.get(row).filter(|item| item.selectable) else {
            return;
        };
        if matches!(self.kind, ChoiceKind::Multiple | ChoiceKind::Checkbox) {
            if !self.selected.remove(&item.index) {
                self.selected.insert(item.index);
            }
        } else {
            self.selected = BTreeSet::from([item.index]);
        }
        self.highlight = row;
        self.custom = false;
        self.modified = true;
    }

    fn move_highlight(&mut self, backwards: bool) {
        self.expanded = true;
        let next = if backwards {
            (0..self.highlight)
                .rev()
                .find(|&row| self.items[row].selectable)
        } else {
            (self.highlight.saturating_add(1)..self.items.len())
                .find(|&row| self.items[row].selectable)
        };
        if let Some(next) = next {
            self.highlight = next;
            self.scroll.scroll_to_item(next);
            if matches!(
                self.kind,
                ChoiceKind::Radio | ChoiceKind::List | ChoiceKind::Combo
            ) {
                self.choose(next);
            }
        }
    }

    fn value(&self, text: String) -> Result<Option<FieldValue>> {
        if !self.modified {
            return Ok(None);
        }
        let entered = if self.custom {
            !text.trim().is_empty()
        } else {
            !self.selected.is_empty()
        };
        ensure!(
            !self.required || entered,
            "Select an answer before continuing."
        );
        let value = match self.kind {
            ChoiceKind::Radio => {
                let selected = self.selected.first().copied();
                if self.linked_name {
                    FieldValue::Radio(
                        selected
                            .and_then(|index| self.items.iter().find(|row| row.index == index))
                            .and_then(|row| row.on_state.clone()),
                    )
                } else {
                    selected.map_or(FieldValue::Radio(None), FieldValue::Widget)
                }
            }
            ChoiceKind::Checkbox if self.linked_name => {
                FieldValue::Check(!self.selected.is_empty())
            }
            ChoiceKind::Checkbox => self
                .selected
                .first()
                .copied()
                .map_or(FieldValue::Check(false), FieldValue::Widget),
            _ if self.custom => FieldValue::Text(text),
            _ => FieldValue::ChoiceIndices(self.selected.iter().copied().collect()),
        };
        Ok(Some(value))
    }
}

impl Editor {
    fn form_entry_at(&self, index: usize) -> Option<(&FormField, Target)> {
        let fields = &self.doc()?.form;
        let target = *targets(fields).get(index)?;
        let field = fields.get(target.field)?;
        Some((field, target))
    }

    fn form_field_at(&self, index: usize) -> Option<(&FormField, Option<usize>)> {
        let (field, target) = self.form_entry_at(index)?;
        Some((field, target.widget))
    }

    pub(crate) fn has_form_rows(&self) -> bool {
        self.doc().is_some_and(|doc| {
            doc.form
                .iter()
                .any(|f| f.widgets.is_empty() || f.widgets.iter().any(|w| !w.hidden))
        })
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

    pub(crate) fn form_rows(&self, cx: &Context<Self>) -> Div {
        let mut list = col().gap(px(10.));
        let Some(doc) = self.doc() else { return list };
        let fields = &doc.form;
        let pages = field_pages(fields);
        let c = self.colors();
        for (section, targets) in field_rows_by_page(fields) {
            let heading = section.label();
            let id: ElementId = match section {
                FieldSection::Page(page) => ("form-page", page).into(),
                FieldSection::Document => "form-document".into(),
            };
            let mut group = col()
                .id(id)
                .role(Role::Group)
                .aria_label(heading.clone())
                .gap(px(3.))
                .child(
                    div()
                        .px(px(10.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(heading.clone()),
                );
            let rows: Vec<_> = targets
                .into_iter()
                .filter_map(|(index, target)| {
                    let (field, widget) = target.resolve(fields)?;
                    Some((index, target, field, widget))
                })
                .collect();
            let mut labels: Vec<_> = rows
                .iter()
                .map(|(_, target, field, _)| field_label(field, target.field))
                .collect();
            number_repeated_labels(&mut labels);
            for ((index, target, field, widget), label) in rows.into_iter().zip(labels) {
                let value = display_values(field, target.widget);
                let details = field_details(field, widget, &pages);
                let aria_label = [label.clone(), value.clone(), heading.clone()]
                    .into_iter()
                    .chain(details.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let contents = col()
                    .w_full()
                    .min_w_0()
                    .gap(px(3.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(label))
                    .child(div().text_color(c.muted).child(value))
                    .when(!details.is_empty(), |s| {
                        s.child(
                            div()
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(details.join(" · ")),
                        )
                    });
                group = if editable(field, widget) {
                    group.child(
                        bind(("field", index), aria_label, Command::Field(index), cx)
                            .p(px(10.))
                            .w_full()
                            .child(contents),
                    )
                } else {
                    group.child(div().p(px(10.)).child(contents))
                };
            }
            list = list.child(group);
        }
        list
    }

    pub(crate) fn form_dialog(
        &self,
        index: usize,
    ) -> (&'static str, String, &'static str, Option<String>) {
        let Some((field, target)) = self.form_entry_at(index) else {
            return (
                "Fill field",
                "This field is no longer available.".into(),
                "Apply",
                Some(String::new()),
            );
        };
        let widget = target.widget.and_then(|i| field.widgets.get(i));
        let section = FieldSection::for_widget(widget).label();
        let mut location = vec![section];
        if let Some(doc) = self.doc() {
            location.extend(field_details(field, widget, &field_pages(&doc.form)));
        }
        let initial = match field.kind {
            FormFieldKind::Text => Some(field.value.first().cloned().unwrap_or_default()),
            FormFieldKind::Combo if field.has(field_flags::EDIT) => Some(
                field
                    .value
                    .first()
                    .filter(|_| field.selected.is_empty())
                    .cloned()
                    .unwrap_or_default(),
            ),
            _ => None,
        };
        (
            "Fill field",
            format!(
                "{}\n{}",
                field_label(field, target.field),
                location.join(" · ")
            ),
            "Apply",
            initial,
        )
    }

    pub(crate) fn password_field(&self, index: usize) -> bool {
        self.form_field_at(index)
            .is_some_and(|(field, _)| field.has(field_flags::PASSWORD))
    }

    fn linked_field_name(&self, name: &str) -> bool {
        self.doc()
            .is_some_and(|doc| doc.form.iter().filter(|f| f.name == name).take(2).count() > 1)
    }

    pub(crate) fn field_options(&self, index: usize) -> Option<FieldOptions> {
        self.form_field_at(index).and_then(|(field, widget)| {
            FieldOptions::new(field, widget, self.linked_field_name(&field.name))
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
            let on = widget.is_none_or(|i| !field.widget_on(i));
            let value = match widget {
                Some(i)
                    if on
                        && !self.linked_field_name(&field.name)
                        && field.widgets[i].on_state.is_some() =>
                {
                    FieldValue::Widget(i)
                }
                _ => FieldValue::Check(on),
            };
            Edit::SetFieldValue {
                name: field.name.clone(),
                value,
            }
        });
        self.grid = false;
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
            Some(options) => options.value(text)?,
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
                // Handle Return once before the field or a default button can
                // consume or propagate it. Keep modified shortcuts untouched.
                let key = &ev.keystroke;
                let m = key.modifiers;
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
                    && editor.search.read(cx).focus_handle(cx).is_focused(w)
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
                && !self.grid
                && self.focus.is_focused(w)
                && let Some(index) = self.next_eligible_field(None, backwards)
            {
                if let Err(err) = self.enter_field(index, false, w, cx) {
                    self.error(err, w, cx);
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
                "up" | "down" if !options.custom || !typing => {
                    options.move_highlight(key == "up");
                    d.error = None;
                    cx.notify();
                }
                "space" if !typing => {
                    if options.kind == ChoiceKind::Combo && !options.expanded {
                        options.expanded = true;
                    } else {
                        options.choose(options.highlight);
                    }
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

    pub(crate) fn form_extra(&self, d: &Dialog, cx: &Context<Self>) -> Option<Div> {
        let c = self.colors();
        if let Form::DuplicateFields(pages, at) = &d.form {
            let (pages, at) = (pages.clone(), *at);
            let has_actions = self
                .doc()
                .is_some_and(|doc| doc.info.fields.iter().any(|f| f.has_actions));
            return Some(
                col()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(div().child("Independent copies keep their current answers and give the copied fields separate names."))
                    .when(has_actions, |s| {
                        s.child(div().text_color(c.muted).child("Existing scripts keep their original field references."))
                    })
                    .child(
                        control("duplicate-linked", "Keep fields linked", c)
                            .gap(px(8.))
                            .p(px(8.))
                            .child(icon("link-2", 16.))
                            .child("Keep fields linked")
                            .on_click(cx.listener(move |s, _, w, cx| {
                                match s.copy_form_pages(pages.clone(), at, false, cx) {
                                    Ok(()) => s.dispatch(Command::Dismiss, w, cx),
                                    Err(err) => {
                                        if let Some(d) = s.dialog.as_mut() {
                                            d.error = Some(err.to_string());
                                        }
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .child(div().text_color(c.muted).child("Linked fields share answers across the original and copied pages.")),
            );
        }
        let Form::Field(index) = d.form else {
            return None;
        };
        let mut body = col().mt(px(16.)).gap(px(8.)).min_h_0();
        if let Some(options) = &d.field_options {
            let label = match options.kind {
                ChoiceKind::Multiple => "Select one or more answers",
                ChoiceKind::Checkbox => "Set checkbox value",
                ChoiceKind::Combo if options.editable_combo => {
                    "Choose an answer or type a custom value above"
                }
                _ => "Choose an answer",
            };
            let group_role = match options.kind {
                ChoiceKind::Radio => Role::RadioGroup,
                ChoiceKind::Checkbox => Role::Group,
                _ => Role::ListBox,
            };
            let mut list = col()
                .id("field-options")
                .role(group_role)
                .aria_label(label)
                .track_scroll(&options.scroll)
                .min_h_0()
                .max_h(px(170.))
                .overflow_y_scroll()
                .gap(px(2.));
            if options.items.is_empty() {
                list = list.child(
                    div()
                        .text_color(c.muted)
                        .child("The PDF contains no choices for this field."),
                );
            }
            for (row_i, item) in options.items.iter().enumerate() {
                let on = options.selected.contains(&item.index);
                let check = matches!(options.kind, ChoiceKind::Multiple | ChoiceKind::Checkbox);
                let symbol = match (check, on) {
                    (true, true) => "square-check",
                    (true, false) => "square",
                    (false, true) => "circle-dot",
                    (false, false) => "circle",
                };
                let choice_role = match options.kind {
                    ChoiceKind::Radio => Role::RadioButton,
                    ChoiceKind::Checkbox => Role::CheckBox,
                    _ => Role::ListBoxOption,
                };
                let choice = control(("field-option", row_i), item.label.clone(), c)
                    .without_pressed_fill()
                    .role(choice_role)
                    .aria_selected(on)
                    .when(
                        matches!(options.kind, ChoiceKind::Radio | ChoiceKind::Checkbox),
                        |s| s.aria_toggled(if on { Toggled::True } else { Toggled::False }),
                    )
                    .when(!item.selectable, |s| s.tab_stop(false))
                    .when(options.highlight == row_i && !options.custom, |s| {
                        s.surface(c.hover, Some(c.line))
                    })
                    .w_full()
                    .min_h(px(30.))
                    .gap(px(9.))
                    .px(px(8.))
                    .py(px(4.))
                    .child(icon(symbol, 16.).text_color(if on { c.accent } else { c.muted }))
                    .child(div().flex_1().min_w_0().child(item.label.clone()));
                list = if item.selectable {
                    list.child(choice.on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(d) = s.dialog.as_mut()
                            && let Some(options) = d.field_options.as_mut()
                        {
                            options.choose(row_i);
                            if options.kind == ChoiceKind::Combo {
                                options.expanded = false;
                            }
                            d.error = None;
                        }
                        cx.notify();
                    })))
                } else {
                    list.child(choice.aria_description("Read only").opacity(0.55))
                };
            }
            body = body.child(div().text_color(c.muted).child(label));
            if options.kind == ChoiceKind::Combo {
                let summary = options
                    .items
                    .iter()
                    .find(|row| options.selected.contains(&row.index))
                    .map_or("Show choices", |row| row.label.as_str())
                    .to_owned();
                body = body.child(
                    control("field-combo", label, c)
                        .without_pressed_fill()
                        .role(Role::ComboBox)
                        .aria_value(summary.clone())
                        .aria_expanded(options.expanded)
                        .surface(c.bg, Some(c.line))
                        .min_h(px(34.))
                        .px(px(8.))
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(summary))
                        .child(icon(
                            if options.expanded {
                                "chevron-up"
                            } else {
                                "chevron-down"
                            },
                            16.,
                        ))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(options) =
                                s.dialog.as_mut().and_then(|d| d.field_options.as_mut())
                            {
                                options.expanded = !options.expanded;
                            }
                            cx.notify();
                        })),
                );
            }
            if options.kind != ChoiceKind::Combo || options.expanded {
                body = body.child(list);
            }
        }
        let previous = self.next_eligible_field(Some(index), true).is_some();
        let next = self.next_eligible_field(Some(index), false).is_some();
        Some(
            body.child(
                row()
                    .gap(px(8.))
                    .when(previous, |row| {
                        row.child(
                            control("previous-field", "Previous field", c)
                                .px(px(7.))
                                .py(px(3.))
                                .gap(px(5.))
                                .child(icon("chevron-left", 14.))
                                .child("Previous field")
                                .on_click(
                                    cx.listener(move |s, _, w, cx| s.form_step(index, true, w, cx)),
                                ),
                        )
                    })
                    .when(next, |row| {
                        row.child(
                            control("next-field", "Next field", c)
                                .px(px(7.))
                                .py(px(3.))
                                .gap(px(5.))
                                .child("Next field")
                                .child(icon("chevron-right", 14.))
                                .on_click(
                                    cx.listener(move |s, _, w, cx| {
                                        s.form_step(index, false, w, cx)
                                    }),
                                ),
                        )
                    })
                    .when(previous || next, |row| {
                        row.child(
                            div()
                                .text_color(c.muted)
                                .text_size(px(11.))
                                .child("Tab moves between fields"),
                        )
                    }),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Command, Edit, Editor, FieldSection, FieldValue, Panel, Root, display_values,
        field_details, field_label, field_pages, field_rows_by_page, number_repeated_labels,
        targets,
    };
    use crate::document::Preferences;
    use baya_pdf_engine::{Changes, FieldProps, NewField, Protection, Session};
    use gpui::{
        AppContext as _, ClipboardItem, Modifiers, TestAppContext, VisualTestContext, point, px,
        size,
    };
    use gpui_component::input::{Copy, Cut};

    #[test]
    fn repeated_field_labels_are_numbered_in_page_order() {
        let mut labels = ["Phone".into(), "Address".into(), "Phone".into()];
        number_repeated_labels(&mut labels);
        assert_eq!(labels, ["Phone (1 of 2)", "Address", "Phone (2 of 2)"]);
    }

    #[test]
    fn fill_and_sign_labels_and_groups_keep_original_field_targets() {
        let mut session = Session::new();
        let bytes = session.create_blank(400., 500., 2).unwrap();
        let id = session.open_new("Field names.pdf", bytes).unwrap();
        let text = NewField::Text { multiline: false };
        for (page, name, rect, kind) in [
            (1, "Text1", [20., 60., 200., 82.], text.clone()),
            (
                0,
                "14 Telephone Number",
                [20., 130., 200., 152.],
                text.clone(),
            ),
            (0, "2026", [20., 100., 200., 122.], text),
            (
                1,
                "Group1",
                [20., 105., 40., 125.],
                NewField::Radio {
                    group: Some("Group1".into()),
                    export: "Yes".into(),
                },
            ),
            (
                1,
                "Group1",
                [70., 105., 90., 125.],
                NewField::Radio {
                    group: Some("Group1".into()),
                    export: "No".into(),
                },
            ),
        ] {
            session
                .apply(
                    id,
                    Edit::AddField {
                        page,
                        rect,
                        kind,
                        name: Some(name.into()),
                    },
                )
                .unwrap();
        }
        session
            .apply(
                id,
                Edit::SetFieldProps {
                    name: "Text1".into(),
                    props: Box::new(FieldProps {
                        tooltip: Some("Taxpayer name".into()),
                        required: Some(true),
                        ..Default::default()
                    }),
                },
            )
            .unwrap();

        let mut fields = session.get(id).unwrap().form.to_vec();
        let mut document_field = fields[0].clone();
        document_field.widgets.clear();
        fields.push(document_field);
        let ordered = targets(&fields);
        let sections = field_rows_by_page(&fields);
        assert!(sections.keys().copied().eq([
            FieldSection::Page(0),
            FieldSection::Page(1),
            FieldSection::Document
        ]));
        assert_eq!(sections[&FieldSection::Page(1)].len(), 2);
        assert_eq!(sections[&FieldSection::Document].len(), 1);
        for (&section, rows) in &sections {
            for &(index, target) in rows {
                assert!(ordered[index] == target);
                let (field, widget) = target.resolve(&fields).unwrap();
                assert!(FieldSection::for_widget(widget) == section);
                let label = field_label(field, target.field);
                match field.name.as_str() {
                    "Text1" => {
                        assert_eq!(label, "Taxpayer name");
                        assert_eq!(display_values(field, target.widget), "Blank");
                        assert!(
                            field_details(field, widget, &field_pages(&fields))
                                .iter()
                                .any(|s| s == "Required")
                        );
                    }
                    "14 Telephone Number" => assert_eq!(label, field.name),
                    "2026" => assert_eq!(label, format!("Unnamed text field {}", target.field + 1)),
                    "Group1" => {
                        assert_eq!(label, format!("Unnamed option group {}", target.field + 1));
                        assert_eq!(display_values(field, target.widget), "No option selected");
                    }
                    _ => panic!("Unexpected field {}", field.name),
                }
            }
        }
    }

    #[gpui::test]
    fn reset_and_flatten_apply_immediately_and_offer_undo(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1060.), px(760.)), |w, cx| {
            let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(entity.clone());
            Root::new(entity, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let name = e.doc().unwrap().info.fields[0].name.clone();
                e.edit(
                    Edit::SetFieldValue {
                        name,
                        value: FieldValue::Text("Fresh snow".into()),
                    },
                    cx,
                )
                .unwrap();
                e.annotate(
                    baya_pdf_engine::Shape::Note {
                        at: [80., 300.],
                        icon: Default::default(),
                    },
                    "Check forecast".into(),
                    None,
                    cx,
                )
                .unwrap();
            });
        });
        for (command, message) in [
            (Command::ResetForm, "Fields reset"),
            (Command::Flatten, "PDF flattened"),
        ] {
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    let flatten = matches!(command, Command::Flatten);
                    e.dispatch(command, w, cx);
                    assert!(e.dialog.is_none());
                    assert_eq!(e.toast.as_ref().unwrap().1, message);
                    assert!(matches!(e.notice_action, Some(Command::Undo)));
                    let info = &e.doc().unwrap().info;
                    if flatten {
                        assert!(info.fields.is_empty());
                        assert!(
                            !info
                                .annotations
                                .iter()
                                .any(|a| a.contents.as_deref() == Some("Check forecast"))
                        );
                    } else {
                        assert_ne!(info.fields[0].value.as_deref(), Some("Fresh snow"));
                    }
                });
                w.draw(cx).clear(cx);
            });
            let undo = view.debug_bounds("toast-action").unwrap();
            view.simulate_click(undo.center(), Modifiers::default());
            view.update(|_, cx| {
                let e = editor.read(cx);
                let info = &e.doc().unwrap().info;
                assert_eq!(info.fields[0].value.as_deref(), Some("Fresh snow"));
                assert!(
                    info.annotations
                        .iter()
                        .any(|a| a.contents.as_deref() == Some("Check forecast"))
                );
                assert!(e.toast.is_none() && e.notice_action.is_none());
            });
        }
    }

    #[gpui::test]
    fn form_choices_and_tab_navigation_work_without_a_mouse(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(940.), px(720.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                let bytes = editor.session.create_blank(400., 500., 2).unwrap();
                let id = editor.session.open_new("Choices.pdf", bytes).unwrap();
                editor.switch(Some(id), cx);
                editor.panel = Some(Panel::Fields);
                let options = vec!["First".into(), "Second".into(), "Third".into()];
                for (page, kind) in [
                    (
                        0,
                        NewField::Combo {
                            options: options.clone(),
                            editable: false,
                        },
                    ),
                    (
                        1,
                        NewField::List {
                            options,
                            multi: true,
                        },
                    ),
                ] {
                    editor
                        .edit(
                            Edit::AddField {
                                page,
                                rect: [32., 64., 192., 108.],
                                kind,
                                name: Some(format!("choice{}", page + 1)),
                            },
                            cx,
                        )
                        .unwrap();
                }
                for (x, export) in [(32., "North"), (64., "South")] {
                    editor
                        .edit(
                            Edit::AddField {
                                page: 1,
                                rect: [x, 135., x + 18., 153.],
                                kind: NewField::Radio {
                                    group: Some("direction".into()),
                                    export: export.into(),
                                },
                                name: Some("direction".into()),
                            },
                            cx,
                        )
                        .unwrap();
                }
                editor
                    .edit(
                        Edit::SetFieldValue {
                            name: "choice1".into(),
                            value: FieldValue::ChoiceIndices(vec![0]),
                        },
                        cx,
                    )
                    .unwrap();
                w.focus(&editor.focus, cx);
            });
            w.draw(cx).clear(cx);
        });
        view.simulate_keystrokes("tab");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let current = editor.read(cx);
            assert!(current.dialog.is_none());
            assert_eq!(current.inline_field.as_ref().unwrap().index, 0);
        });
        view.simulate_keystrokes("down tab");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let current = editor.read(cx);
            assert_eq!(current.page(), 1);
            assert_eq!(current.doc().unwrap().form[0].value, ["Second"]);
            assert!(current.dialog.is_none());
            assert_eq!(current.inline_field.as_ref().unwrap().index, 1);
        });
        view.simulate_keystrokes("space down space enter");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let current = editor.read(cx);
            assert!(current.dialog.is_none());
            assert_eq!(current.doc().unwrap().form[1].value, ["First", "Second"]);
            editor.update(cx, |editor, cx| {
                editor.panel = None;
                let target = editor.form_hit(1, [36., 140.]).expect("radio widget");
                editor.open_form_field(target, w, cx).unwrap();
            });
        });
        view.simulate_keystrokes("down enter");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let current = editor.read(cx);
            assert!(current.dialog.is_none());
            assert!(current.inline_field.is_none());
            let field = current
                .doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "direction")
                .unwrap();
            assert_eq!(field.export_values(), ["South"]);
            editor.update(cx, |editor, cx| {
                let target = editor.form_hit(0, [40., 72.]).expect("dropdown widget");
                editor.open_form_field(target, w, cx).unwrap();
            });
        });
        view.simulate_keystrokes("tab");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let current = editor.read(cx);
            assert_eq!(current.panel, None);
            assert_eq!(current.page(), 1);
            assert!(current.dialog.is_none());
            assert_eq!(current.inline_field.as_ref().unwrap().index, 1);
        });
    }
    #[gpui::test]
    fn page_widgets_accept_typing_and_pointer_choices_without_dialogs(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(960.), px(760.)), |w, cx| {
            let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(entity.clone());
            Root::new(entity, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                let bytes = editor.session.create_blank(420., 530., 1).unwrap();
                let id = editor
                    .session
                    .open_new("Inline widgets.pdf", bytes)
                    .unwrap();
                editor.switch(Some(id), cx);
                for (name, rect, kind) in [
                    (
                        "Name",
                        [36., 355., 265., 380.],
                        NewField::Text { multiline: false },
                    ),
                    (
                        "Team",
                        [36., 292., 225., 317.],
                        NewField::Combo {
                            options: vec!["Blue".into(), "Green".into()],
                            editable: false,
                        },
                    ),
                    (
                        "Route",
                        [36., 215., 55., 234.],
                        NewField::Radio {
                            group: Some("Route".into()),
                            export: "North".into(),
                        },
                    ),
                    (
                        "Route",
                        [72., 215., 91., 234.],
                        NewField::Radio {
                            group: Some("Route".into()),
                            export: "South".into(),
                        },
                    ),
                    ("Confirm", [36., 175., 55., 194.], NewField::CheckBox),
                    (
                        "Equipment",
                        [36., 96., 240., 132.],
                        NewField::List {
                            options: vec![
                                "Gloves".into(),
                                "Harness".into(),
                                "Helmet".into(),
                                "Goggles".into(),
                            ],
                            multi: false,
                        },
                    ),
                ] {
                    editor
                        .edit(
                            Edit::AddField {
                                page: 0,
                                rect,
                                kind,
                                name: Some(name.into()),
                            },
                            cx,
                        )
                        .unwrap();
                }
                editor
                    .edit(
                        Edit::SetFieldProps {
                            name: "Name".into(),
                            props: Box::new(FieldProps {
                                required: Some(true),
                                ..Default::default()
                            }),
                        },
                        cx,
                    )
                    .unwrap();
                editor
                    .edit(
                        Edit::SetFieldValue {
                            name: "Team".into(),
                            value: FieldValue::ChoiceIndices(vec![0]),
                        },
                        cx,
                    )
                    .unwrap();
                // Only two rows fit, so the appearance scrolls to Helmet and Goggles.
                editor
                    .edit(
                        Edit::SetFieldValue {
                            name: "Equipment".into(),
                            value: FieldValue::ChoiceIndices(vec![3]),
                        },
                        cx,
                    )
                    .unwrap();
            });
            w.draw(cx).clear(cx);
        });

        let at = |view: &mut VisualTestContext, x: f64, y: f64| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                let page = e.page_bounds.get();
                let [x, y] = e.doc().unwrap().info.pages[0].user_to_view_f64(x, y);
                page.origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
            })
        };
        let text = at(&mut view, 64., 366.);
        view.simulate_click(text, Modifiers::default());
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            assert!(e.inline_field.is_some());
        });
        view.simulate_keystrokes("s a m enter");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert!(e.inline_field.is_none());
            assert_eq!(
                e.doc()
                    .unwrap()
                    .form
                    .iter()
                    .find(|field| field.name == "Name")
                    .unwrap()
                    .value,
                ["sam"]
            );
        });

        view.simulate_click(text, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_keystrokes("backspace tab");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert_eq!(editor.read(cx).inline_field.as_ref().unwrap().index, 0);
        });
        view.simulate_keystrokes("escape");

        let combo = at(&mut view, 200., 300.);
        view.simulate_click(combo, Modifiers::default());
        let choice = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            assert!(e.inline_field.is_some());
            let below = e.doc().unwrap().info.pages[0].user_to_view_f64(45., 292.);
            let below = e.page_bounds.get().origin
                + point(px(below[0] as f32 * e.scale), px(below[1] as f32 * e.scale));
            below + point(px(18.), px(41.))
        });
        view.simulate_click(choice, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.inline_field.is_none());
            assert_eq!(
                e.doc()
                    .unwrap()
                    .form
                    .iter()
                    .find(|field| field.name == "Team")
                    .unwrap()
                    .value,
                ["Green"]
            );
        });

        let south = at(&mut view, 81., 225.);
        view.simulate_click(south, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            assert_eq!(
                e.doc()
                    .unwrap()
                    .form
                    .iter()
                    .find(|field| field.name == "Route")
                    .unwrap()
                    .export_values(),
                ["South"]
            );
        });

        let checkbox = at(&mut view, 46., 184.);
        view.simulate_click(checkbox, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            assert!(e.inline_field.is_none());
            assert!(
                e.doc()
                    .unwrap()
                    .form
                    .iter()
                    .find(|field| field.name == "Confirm")
                    .unwrap()
                    .widget_on(0)
            );
            assert_eq!(
                e.doc()
                    .unwrap()
                    .form
                    .iter()
                    .find(|field| field.name == "Name")
                    .unwrap()
                    .value,
                ["sam"]
            );
        });

        let helmet = at(&mut view, 60., 122.);
        view.update(|_, cx| {
            let e = editor.read(cx);
            let equipment = e
                .doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Equipment")
                .unwrap();
            assert_eq!(equipment.widgets[0].list.unwrap().top, 2);
            assert_eq!(equipment.value, ["Goggles"]);
        });
        view.simulate_click(helmet, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            let equipment = e
                .doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Equipment")
                .unwrap();
            assert_eq!(equipment.value, ["Helmet"]);
        });

        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                let id = editor.id().unwrap();
                editor
                    .edit(
                        Edit::Protect(Protection {
                            open_password: Some("fixture-reader".into()),
                            permissions_password: Some("fixture-owner".into()),
                            changes: Changes::FillSign,
                            copy: false,
                            ..Default::default()
                        }),
                        cx,
                    )
                    .unwrap();
                let bytes = editor.session.save_bytes(id).unwrap();
                let restricted = editor
                    .session
                    .open("Restricted.pdf", None, bytes, Some("fixture-reader"))
                    .unwrap();
                editor.switch(Some(restricted), cx);
                assert!(!editor.doc().unwrap().allows_copying());
                assert!(editor.doc().unwrap().allows_form_filling());
            });
            cx.write_to_clipboard(ClipboardItem::new_string("clipboard sentinel".into()));
            w.draw(cx).clear(cx);
        });
        let text = at(&mut view, 64., 366.);
        view.simulate_click(text, Modifiers::default());
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert!(editor.read(cx).inline_field.is_some());
        });
        view.dispatch_action(Copy);
        view.dispatch_action(Cut);
        view.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("clipboard sentinel")
            );
        });
        view.simulate_keystrokes("enter");
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.inline_field.is_none());
            let name = e
                .doc()
                .unwrap()
                .form
                .iter()
                .find(|field| field.name == "Name")
                .unwrap();
            assert_eq!(name.value, ["sam"]);
        });
    }
}
