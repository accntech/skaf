//! Form authoring uses native widgets. No changes reach the document during a drag or scan.
use super::*;
use inline::widget_rect;
use skaf_pdf_engine::{FieldProps, NewField};

mod canvas;
#[cfg(test)]
mod capture;
mod drafts;
#[cfg(test)]
mod focus;
mod inputs;
mod panel;
mod placement;
mod properties;
mod review;
mod suggestions;
#[cfg(test)]
mod tests;

pub(crate) use placement::Kind;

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
    pub(crate) scroll: ScrollHandle,
    review: Review,
    canvas: Canvas,
}

#[derive(Clone, Copy, Default)]
enum Canvas {
    #[default]
    Idle,
    Placing(Kind),
    Dragging(placement::Drag),
}

impl Canvas {
    fn placing(self) -> Option<Kind> {
        match self {
            Self::Placing(kind) => Some(kind),
            Self::Dragging(drag) => match drag.operation {
                placement::Operation::Create(kind) => Some(kind),
                _ => None,
            },
            Self::Idle => None,
        }
    }

    fn drag(self) -> Option<placement::Drag> {
        match self {
            Self::Dragging(drag) => Some(drag),
            _ => None,
        }
    }

    fn finish_drag(&mut self) -> Option<placement::Drag> {
        let drag = self.drag()?;
        *self = self.placing().map_or(Self::Idle, Self::Placing);
        Some(drag)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ReviewSource {
    origin: (DocId, usize),
    revision: u64,
}

#[derive(Default)]
struct Proposal {
    edits: Vec<Edit>,
    excluded: BTreeSet<String>,
    focused: Option<String>,
}

#[derive(Default)]
enum Review {
    #[default]
    Idle,
    Detecting { source: ReviewSource, _task: Task<()> },
    Proposed { source: ReviewSource, proposal: Proposal },
    Notice { origin: (DocId, usize), message: String },
}

impl Review {
    fn source(&self) -> Option<ReviewSource> {
        match self {
            Self::Detecting { source, .. } | Self::Proposed { source, .. } => Some(*source),
            _ => None,
        }
    }

    fn origin(&self) -> Option<(DocId, usize)> {
        match self {
            Self::Notice { origin, .. } => Some(*origin),
            _ => self.source().map(|source| source.origin),
        }
    }

    fn proposal(&self) -> Option<&Proposal> {
        match self {
            Self::Proposed { proposal, .. } => Some(proposal),
            _ => None,
        }
    }

    fn proposal_mut(&mut self) -> Option<&mut Proposal> {
        match self {
            Self::Proposed { proposal, .. } => Some(proposal),
            _ => None,
        }
    }

    fn suggestions(&self) -> &[Edit] {
        self.proposal().map_or(&[], |proposal| &proposal.edits)
    }

    fn focused(&self) -> Option<&str> {
        self.proposal()?.focused.as_deref()
    }

    fn excluded(&self, name: &str) -> bool {
        self.proposal().is_some_and(|proposal| proposal.excluded.contains(name))
    }

    fn notice(&self) -> Option<&String> {
        match self {
            Self::Notice { message, .. } => Some(message),
            _ => None,
        }
    }

    fn detecting(&self) -> bool {
        matches!(self, Self::Detecting { .. })
    }
}

impl Studio {
    pub(crate) fn reset_page(&mut self) {
        // Keep a placement tool active across pages, but never carry over a radio group.
        let canvas = self.canvas.placing()
            .filter(|_| self.selected.is_none())
            .map_or(Canvas::Idle, Canvas::Placing);
        *self = Self {
            canvas,
            ..Default::default()
        };
    }

    pub(crate) fn dragging(&self) -> bool {
        self.canvas.drag().is_some()
    }
    fn reviewing(&self) -> bool {
        matches!(self.review, Review::Detecting { .. } | Review::Proposed { .. })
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
            && !self.grid()
            && self.focus_mode().is_none()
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
        self.workspace.primary.session.apply(id, edit)?;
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
            Property::Suggestion { .. } => {
                return (
                    "Field properties",
                    "Select a suggestion first.".into(),
                    "OK",
                    None,
                );
            }
            Property::Measure(measure) => {
                let Some(page) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
                    return (
                        "Field properties",
                        "Select a page first.".into(),
                        "OK",
                        None,
                    );
                };
                let rect = widget_rect(page, &field.widgets[i]);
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
        let doc = self.doc().context("The document was closed.")?;
        let mut props = FieldProps::default();
        match property {
            Property::Suggestion { .. } => return Ok(()),
            Property::Measure(measure) => {
                let page = doc
                    .info
                    .pages
                    .get(self.page())
                    .context("The page is unavailable.")?;
                let rect = widget_rect(page, &field.widgets[i]);
                let next = measure.updated(rect, value, [page.width.into(), page.height.into()])?;
                props.rect = Some((i, crate::geometry::view_to_user(page, next)));
            }
            Property::Name => {
                ensure!(!value.is_empty(), "Enter a field name.");
                if value == field.name {
                    return Ok(());
                }
                ensure!(
                    !doc.form.iter().any(|f| f.name == value),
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
        self.studio.canvas.finish_drag();
        match action {
            Action::ReturnToInspector => {
                self.compact_drawers.set_navigation(false, false);
                self.compact_drawers.set_inspector(true, false);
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
                }) = self.studio.review.suggestions().get(index)
                {
                    self.studio_reveal_suggestion(name.clone(), true);
                    if crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
                        self.close_compact_drawers(w, cx);
                    }
                }
                return Ok(());
            }
            Action::Include(index) => {
                if let Some(proposal) = self.studio.review.proposal_mut()
                    && let Some(Edit::AddField { name: Some(name), .. }) = proposal.edits.get(index)
                    && !proposal.excluded.remove(name)
                {
                    proposal.excluded.insert(name.clone());
                }
                return Ok(());
            }
            Action::Apply => {
                ensure!(
                    self.doc().map(Document::edit_generation)
                        == self.studio.review.source().map(|source| source.revision),
                    "The PDF changed. Run detection again."
                );
                let Some(batch) = self.studio.review.proposal().and_then(|proposal| {
                    suggestions::accepted_batch(&proposal.edits, &proposal.excluded)
                }) else {
                    return Ok(());
                };
                self.studio_apply(batch, cx)?;
                self.studio = Default::default();
                self.message_with_undo("Form fields added", cx);
            }
            Action::Cancel if self.studio.canvas.placing().is_some() && self.studio.selected.is_some() => {
                self.studio.canvas = Canvas::Idle;
                self.studio_panel_top();
            }
            Action::Cancel if self.studio.selected.is_some() || self.studio.canvas.placing().is_some() => {
                self.studio.selected = None;
                self.studio.canvas = Canvas::Idle;
                self.studio_panel_top();
            }
            Action::Cancel => self.studio = Default::default(),
            Action::Select(field, widget) => {
                self.studio.canvas = Canvas::Idle;
                self.studio.selected = Some(Target {
                    field,
                    widget: Some(widget),
                });
                self.studio_panel_top();
                if let Some((f, i)) = self.studio_target()
                    && let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(self.page()))
                {
                    self.reveal_page_rect(widget_rect(info, &f.widgets[i]), px(18.));
                }
            }
            Action::Place(kind) => {
                self.studio = Studio {
                    canvas: if self.studio.canvas.placing() == Some(kind) {
                        Canvas::Idle
                    } else {
                        Canvas::Placing(kind)
                    },
                    more_fields: self.studio.more_fields,
                    expanded: std::mem::take(&mut self.studio.expanded),
                    ..Default::default()
                };
                self.compact_drawers.set_inspector(false, false);
            }
            Action::AddOption => {
                ensure!(
                    self.studio_editable()?.0.kind == FormFieldKind::Radio,
                    "Select a radio group."
                );
                self.studio.canvas = Canvas::Placing(Kind::Radio);
                self.studio_panel_top();
                self.compact_drawers.set_inspector(false, false);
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

    #[cfg(test)]
    fn stage_test_review(&mut self) -> &mut Proposal {
        let doc = self.doc().unwrap();
        self.studio.review = Review::Proposed {
            source: ReviewSource { origin: (doc.id, self.page()), revision: doc.edit_generation() },
            proposal: Proposal::default(),
        };
        self.studio.review.proposal_mut().unwrap()
    }

    fn detect_page(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let id = self.id()?;
        let page = self.page();
        let generation = self
            .doc()
            .context("The document was closed.")?
            .edit_generation();
        let job = self
            .workspace
            .primary
            .session
            .field_detection_job(id, page)?;
        let task = cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |editor, cx| {
                editor.finish_studio_detection(id, page, generation, found, cx);
            });
        });
        self.studio = Studio {
            review: Review::Detecting {
                source: ReviewSource { origin: (id, page), revision: generation },
                _task: task,
            },
            ..Default::default()
        };
        Ok(())
    }
}
