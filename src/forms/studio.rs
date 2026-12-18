//! Form authoring uses native widgets. No changes reach the document during a drag or scan.
use super::*;
use baya_pdf_engine::{FieldProps, NewField};
use inline::widget_rect;

mod canvas;
#[cfg(test)]
mod capture;
mod drafts;
#[cfg(test)]
mod focus;
mod inputs;
mod panel;
mod properties;
mod review;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Check,
    Radio,
    Signature,
    Comb,
    Date,
    Dropdown,
    List,
}

impl Kind {
    fn size(self) -> [f64; 2] {
        match self {
            Self::Check | Self::Radio => [16., 16.],
            Self::Signature => [164., 42.],
            Self::List => [134., 72.],
            Self::Date => [94., 22.],
            _ => [134., 22.],
        }
    }

    fn field(self, group: Option<&FormField>) -> NewField {
        let options = || vec!["Option 1".into(), "Option 2".into()];
        match self {
            Self::Text => NewField::Text { multiline: false },
            Self::Check => NewField::CheckBox,
            Self::Radio => {
                let mut used = BTreeSet::new();
                if let Some(field) = group {
                    for (i, widget) in field.widgets.iter().enumerate() {
                        used.extend(field.export_of(i));
                        used.extend(widget.on_state.as_deref());
                    }
                }
                let export = (1..)
                    .map(|i| format!("Option {i}"))
                    .find(|s| !used.contains(s.as_str()))
                    .unwrap();
                NewField::Radio {
                    group: group.map(|f| f.name.clone()),
                    export,
                }
            }
            Self::Signature => NewField::Signature,
            Self::Comb => NewField::Comb { cells: 8 },
            Self::Date => NewField::Date,
            Self::Dropdown => NewField::Combo {
                options: options(),
                editable: false,
            },
            Self::List => NewField::List {
                options: options(),
                multi: false,
            },
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Measure {
    Left,
    Top,
    Width,
    Height,
}

#[derive(Clone, Copy)]
pub(crate) enum Property {
    Measure(Measure),
    Suggestion { index: usize, kind: Kind },
    Name,
    Cells,
    Export,
    Options,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Place(Kind),
    Center,
    Reveal(usize),
    ReturnToInspector,
    DeleteGroup,
    MoreFields,
    ToggleGroup(usize),
    ToggleBorder,
    ToggleFill,
    AddOption,
    Select(usize, usize),
    Delete,
    Required,
    Multiline,
    Detect,
    Include(usize),
    Apply,
    Cancel,
}

#[derive(Default)]
pub(crate) struct Studio {
    selected: Option<Target>,
    inputs: Option<inputs::PropertyInputs>,
    expanded: BTreeSet<usize>,
    more_fields: bool,
    scroll: ScrollHandle,
    review_name: Option<String>,
    review_notice: Option<String>,
    origin: Option<(DocId, usize)>,
    placing: Option<Kind>,
    drag: Option<canvas::Drag>,
    job: Option<Task<()>>,
    suggestions: Vec<Edit>,
    generation: Option<u64>,
    excluded: BTreeSet<String>,
}

impl Studio {
    pub(crate) fn reset_page(&mut self) {
        // Keep a placement tool active across pages, but never carry over a radio group.
        let placing = self.placing.filter(|_| self.selected.is_none());
        *self = Self {
            placing,
            ..Default::default()
        };
    }

    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }
    fn reviewing(&self) -> bool {
        self.job.is_some() || !self.suggestions.is_empty()
    }
}

impl Editor {
    fn studio_panel_top(&mut self) {
        if let Some(target) = self.studio.selected
            && self
                .studio_target()
                .is_some_and(|(f, _)| f.kind == FormFieldKind::Radio)
        {
            self.studio.expanded.insert(target.field);
        }
        self.studio.scroll.set_offset(Point::default());
    }

    pub(crate) fn in_studio(&self) -> bool {
        self.panel == Some(Panel::Studio)
            && self.tool == Tool::Select
            && !self.grid
            && self.focus_mode.is_none()
    }

    fn studio_target(&self) -> Option<(&FormField, usize)> {
        let doc = self.doc()?;
        let target = self.studio.selected?;
        let (field, widget) = target.resolve(&doc.form)?;
        if widget?.page != Some(self.page()) {
            return None;
        }
        Some((field, target.widget?))
    }

    fn studio_editable(&self) -> Result<(&FormField, usize)> {
        let (field, i) = self.studio_target().context("Select a form field first.")?;
        ensure!(!field.locked(), "This field is locked.");
        ensure!(
            !self.linked_field_name(&field.name),
            "Several fields share this name. Editing them individually is unavailable."
        );
        Ok((field, i))
    }

    fn studio_apply(&mut self, edit: Edit, cx: &mut Context<Self>) -> Result<()> {
        let id = self.id()?;
        self.session.apply(id, edit)?;
        self.preview.invalidate();
        self.refresh_after_change(cx);
        cx.notify();
        Ok(())
    }

    fn studio_props(&mut self, props: FieldProps, cx: &mut Context<Self>) -> Result<()> {
        let (field, i) = self.studio_editable()?;
        let name = field.name.clone();
        let widget = field.widgets[i].obj;
        self.studio_apply(
            Edit::SetFieldProps {
                name,
                props: Box::new(props),
            },
            cx,
        )?;
        self.studio.selected = self.doc().and_then(|doc| {
            doc.form.iter().enumerate().find_map(|(field, f)| {
                f.widgets
                    .iter()
                    .position(|w| w.obj == widget)
                    .map(|index| Target {
                        field,
                        widget: Some(index),
                    })
            })
        });
        Ok(())
    }

    pub(crate) fn studio_dialog(
        &self,
        property: Property,
    ) -> (&'static str, String, &'static str, Option<String>) {
        if let Property::Suggestion { index, .. } = property {
            let row = self.studio.suggestion(index);
            return (
                "Edit suggested field",
                if row.as_ref().is_some_and(|r| r.options.len() > 1) {
                    "Group name"
                } else {
                    "Field name"
                }
                .into(),
                "Apply",
                row.map(|row| row.name.to_owned()),
            );
        }
        let Some((field, i)) = self.studio_target() else {
            return (
                "Field properties",
                "Select a field first.".into(),
                "OK",
                None,
            );
        };
        let (title, detail, value) = match property {
            Property::Suggestion { .. } => unreachable!(),
            Property::Measure(measure) => {
                let rect = widget_rect(
                    &self.doc().unwrap().info.pages[self.page()],
                    &field.widgets[i],
                );
                (
                    measure.title(),
                    match measure {
                        Measure::Left | Measure::Top => "In points from the top left of the page.",
                        _ => "Size in points.",
                    },
                    measure.display(rect),
                )
            }
            Property::Name if field.kind == FormFieldKind::Radio => {
                ("Rename radio group", "Group name", field.name.clone())
            }
            Property::Name => ("Rename field", "Field name", field.name.clone()),
            Property::Cells => (
                "Character boxes",
                "Number of character cells",
                field.max_len.unwrap_or(8).to_string(),
            ),
            Property::Export => (
                "Radio option",
                "Value submitted for this option",
                field.export_of(i).unwrap_or_default().to_owned(),
            ),
            Property::Options => (
                "Edit choices",
                "Separate each choice with a comma.",
                field
                    .options
                    .iter()
                    .map(|(_, label)| label.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        };
        (title, detail.into(), "Apply", Some(value))
    }

    pub(crate) fn studio_set_property(
        &mut self,
        property: Property,
        value: &str,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let value = value.trim();
        if let Property::Suggestion { index, kind } = property {
            return self.edit_suggestion(index, value, kind);
        }
        let (field, i) = self.studio_editable()?;
        let mut props = FieldProps::default();
        match property {
            Property::Suggestion { .. } => unreachable!(),
            Property::Measure(measure) => {
                let page = &self.doc().unwrap().info.pages[self.page()];
                let rect = widget_rect(page, &field.widgets[i]);
                let next = measure.updated(rect, value, [page.width.into(), page.height.into()])?;
                props.rect = Some((i, content::view_to_user(page, next)));
            }
            Property::Name => {
                ensure!(!value.is_empty(), "Enter a field name.");
                if value == field.name {
                    return Ok(());
                }
                ensure!(
                    !self.doc().unwrap().form.iter().any(|f| f.name == value),
                    "This field name is already in use."
                );
                props.name = Some(value.to_string());
            }
            Property::Cells => {
                let n = value
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=1000).contains(n))
                    .context("Enter a whole number from 1 to 1,000.")?;
                ensure!(
                    field.value.iter().all(|v| v.chars().count() <= n),
                    "The current value needs more cells."
                );
                props.max_len = Some(Some(n));
            }
            Property::Export => {
                ensure!(
                    !value.is_empty()
                        && value != "Off"
                        && !(0..field.widgets.len())
                            .any(|j| j != i && field.export_of(j) == Some(value)),
                    "Enter a unique option value other than Off."
                );
                props.export_value = Some((i, value.to_string()));
            }
            Property::Options => {
                let choices: Vec<_> = value.split(',').map(|s| s.trim().to_owned()).collect();
                ensure!(
                    choices.iter().all(|v| !v.is_empty())
                        && choices.iter().collect::<BTreeSet<_>>().len() == choices.len(),
                    "Enter distinct choices separated by commas."
                );
                props.options = Some(choices);
            }
        }
        self.studio_props(props, cx)
    }

    pub(crate) fn studio_action(
        &mut self,
        action: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.in_studio() {
            return Ok(());
        }
        ensure!(
            self.doc().is_some_and(Document::allows_modification),
            "This PDF doesn’t allow form editing."
        );
        self.studio.drag = None;
        match action {
            Action::ReturnToInspector => {
                self.compact_navigation_open = false;
                self.compact_inspector_open = true;
                w.focus(&self.focus, cx);
                self.scroll_to_suggestion();
                return Ok(());
            }
            Action::Detect => self.detect_page(cx)?,
            Action::Center => self.studio_place_center(cx)?,
            Action::MoreFields => {
                self.studio.more_fields = !self.studio.more_fields;
                return Ok(());
            }
            Action::ToggleGroup(index) => {
                if !self.studio.expanded.remove(&index) {
                    self.studio.expanded.insert(index);
                }
                return Ok(());
            }
            Action::ToggleBorder | Action::ToggleFill => {
                self.toggle_appearance(matches!(action, Action::ToggleBorder), cx)?;
                return Ok(());
            }
            Action::Reveal(index) => {
                if let Some(Edit::AddField {
                    name: Some(name), ..
                }) = self.studio.suggestions.get(index)
                {
                    self.studio_reveal_suggestion(name.clone(), true);
                    if ui::compact_workspace(f32::from(w.viewport_size().width)) {
                        self.close_compact_drawers(w, cx);
                    }
                }
                return Ok(());
            }
            Action::Include(index) => {
                if let Some(Edit::AddField {
                    name: Some(name), ..
                }) = self.studio.suggestions.get(index)
                    && !self.studio.excluded.remove(name)
                {
                    self.studio.excluded.insert(name.clone());
                }
                return Ok(());
            }
            Action::Apply => {
                ensure!(
                    self.doc().map(Document::edit_generation) == self.studio.generation,
                    "The PDF changed. Run detection again."
                );
                let edits: Vec<_> = self
                    .studio
                    .suggestions
                    .iter()
                    .filter(|edit| match edit {
                        Edit::AddField {
                            name: Some(name), ..
                        }
                        | Edit::SetFieldProps { name, .. } => !self.studio.excluded.contains(name),
                        _ => true,
                    })
                    .cloned()
                    .collect();
                if edits.is_empty() {
                    return Ok(());
                }
                self.studio_apply(
                    Edit::Batch {
                        label: "Detect form fields".into(),
                        edits,
                    },
                    cx,
                )?;
                self.studio = Default::default();
                self.message_with_undo("Form fields added", cx);
            }
            Action::Cancel if self.studio.placing.is_some() && self.studio.selected.is_some() => {
                self.studio.placing = None;
                self.studio_panel_top();
            }
            Action::Cancel if self.studio.selected.is_some() || self.studio.placing.is_some() => {
                self.studio.selected = None;
                self.studio.placing = None;
                self.studio_panel_top();
            }
            Action::Cancel => self.studio = Default::default(),
            Action::Select(field, widget) => {
                self.studio.placing = None;
                self.studio.selected = Some(Target {
                    field,
                    widget: Some(widget),
                });
                self.studio_panel_top();
                if let Some((f, i)) = self.studio_target() {
                    let info = &self.doc().unwrap().info.pages[self.page()];
                    self.reveal_page_rect(widget_rect(info, &f.widgets[i]), px(18.));
                }
            }
            Action::Place(kind) => {
                self.studio = Studio {
                    placing: (self.studio.placing != Some(kind)).then_some(kind),
                    more_fields: self.studio.more_fields,
                    expanded: std::mem::take(&mut self.studio.expanded),
                    ..Default::default()
                };
                self.compact_inspector_open = false;
            }
            Action::AddOption => {
                ensure!(
                    self.studio_editable()?.0.kind == FormFieldKind::Radio,
                    "Select a radio group."
                );
                self.studio.placing = Some(Kind::Radio);
                self.studio_panel_top();
                self.compact_inspector_open = false;
            }
            Action::Delete | Action::DeleteGroup => {
                let (field, widget) = self.studio_editable()?;
                let name = field.name.clone();
                let radio = field.kind == FormFieldKind::Radio;
                let (edit, message) = if matches!(action, Action::DeleteGroup) {
                    ensure!(radio, "Select a radio group first.");
                    (Edit::DeleteField { name }, "Radio group deleted")
                } else {
                    let message = match (radio, field.widgets.len() > 1) {
                        (true, true) => "Option removed",
                        (true, false) => "Radio group deleted",
                        (false, true) => "Field instance removed",
                        (false, false) => "Field deleted",
                    };
                    (Edit::DeleteWidget { name, widget }, message)
                };
                self.studio_apply(edit, cx)?;
                self.studio = Default::default();
                self.message_with_undo(message, cx);
            }
            Action::Required => self.studio_props(
                FieldProps {
                    required: Some(!self.studio_editable()?.0.has(field_flags::REQUIRED)),
                    ..Default::default()
                },
                cx,
            )?,
            Action::Multiline => self.studio_props(
                FieldProps {
                    multiline: Some(!self.studio_editable()?.0.has(field_flags::MULTILINE)),
                    ..Default::default()
                },
                cx,
            )?,
        }
        if !matches!(action, Action::Required | Action::Multiline) {
            w.focus(&self.focus, cx);
        }
        Ok(())
    }

    fn detect_page(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let id = self.id()?;
        let page = self.page();
        let generation = self.doc().unwrap().edit_generation();
        let job = self.session.field_detection_job(id, page)?;
        let task = cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |editor, cx| {
                editor.finish_studio_detection(id, page, generation, found, cx);
            });
        });
        self.studio = Studio {
            origin: Some((id, page)),
            job: Some(task),
            generation: Some(generation),
            ..Default::default()
        };
        Ok(())
    }
}
