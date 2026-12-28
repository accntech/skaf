//! Visible form targets and field presentation rules. Indices refer to the
//! original engine arrays even when a row is hidden or grouped.
use skaf_pdf_engine::{FormField, FormFieldKind, FormWidget, field_flags};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) field: usize,
    pub(super) widget: Option<usize>,
}

// A field without any widgets still belongs in the document section. A field
// whose widgets are all hidden has no visible target.
fn visible_targets(fields: &[FormField]) -> impl Iterator<Item = Target> {
    fields.iter().enumerate().flat_map(|(field, item)| {
        let document = item.widgets.is_empty().then_some(Target {
            field,
            widget: None,
        });
        let widgets = item
            .widgets
            .iter()
            .enumerate()
            .filter(|(_, widget)| !widget.hidden)
            .map(move |(widget, _)| Target {
                field,
                widget: Some(widget),
            });
        document.into_iter().chain(widgets)
    })
}

pub(super) fn has_rows(fields: &[FormField]) -> bool {
    visible_targets(fields).next().is_some()
}

pub(super) fn targets(fields: &[FormField]) -> Vec<Target> {
    let mut out: Vec<_> = visible_targets(fields).collect();
    out.sort_by_key(|target| {
        target.widget.map_or(usize::MAX, |widget| {
            fields[target.field].widgets[widget].tab
        })
    });
    out
}

impl Target {
    pub(super) fn resolve(self, fields: &[FormField]) -> Option<(&FormField, Option<&FormWidget>)> {
        let field = fields.get(self.field)?;
        Some((field, self.widget.and_then(|i| field.widgets.get(i))))
    }
}

pub(super) fn editable(field: &FormField, widget: Option<&FormWidget>) -> bool {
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

pub(super) type FieldPages = HashMap<String, BTreeSet<usize>>;

pub(super) fn field_pages(fields: &[FormField]) -> FieldPages {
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
pub(super) enum FieldSection {
    Page(usize),
    Document,
}

impl FieldSection {
    pub(super) fn for_widget(widget: Option<&FormWidget>) -> Self {
        widget
            .and_then(|w| w.page)
            .map_or(Self::Document, Self::Page)
    }

    pub(super) fn label(self) -> String {
        match self {
            Self::Page(page) => format!("Page {}", page + 1),
            Self::Document => "Document fields".into(),
        }
    }
}

pub(super) fn field_rows_by_page(
    fields: &[FormField],
) -> BTreeMap<FieldSection, Vec<(usize, Target)>> {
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

pub(super) fn field_label(field: &FormField, index: usize) -> String {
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

pub(super) fn number_repeated_labels(labels: &mut [String]) {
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

pub(super) fn shared_answer(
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

pub(super) fn field_details(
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

pub(super) fn option_label((value, label): &(String, String)) -> &str {
    if label.is_empty() { value } else { label }
}

pub(super) fn display_values(field: &FormField, widget: Option<usize>) -> String {
    if field.has(field_flags::PASSWORD) && field.value.iter().any(|s| !s.is_empty()) {
        return "Password entered".into();
    }
    let displayed = match field.kind {
        FormFieldKind::Combo | FormFieldKind::List if !field.selected.is_empty() => field
            .selected
            .iter()
            .filter_map(|&row| field.options.get(row))
            .map(option_label)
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
