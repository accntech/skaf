//! Tool preferences outlive a document. A comment draft only belongs to one
//! document generation and never changes the defaults for the next gesture.
mod inspector;
use super::*;
use crate::editing::Settings;
mod appearance;
pub(crate) use appearance::SavedAppearance;
use appearance::{Appearance, Property, preference_key};
mod controls;
mod corners;
pub(crate) use corners::Corners;
mod geometry;
mod ink;
mod movement;
mod note;
mod panel;
pub(crate) use note::{draw_symbol, note_glyph};
mod resize;
use crate::color::{color_channels, color_number, hex_color, hex_value};
use crate::content::handles::{BoxFrame, Control as BoxControl, normalize};
use controls::Number;
pub(crate) use resize::measurement;
use resize::{Frame, SizeFields};
use skaf_pdf_engine::{NoteIcon, Style, render::Annotation};

pub(super) const FORMAT_MARKUP_LABEL: &str = "Format annotation";

const TOOLS: [(Tool, &str); 6] = [
    (Tool::Highlight, "Highlight"),
    (Tool::Underline, "Underline"),
    (Tool::Pen, "Draw"),
    (Tool::Box, "Rectangle"),
    (Tool::Note, "Sticky note"),
    (Tool::Sign, "Draw signature"),
];
impl Tool {
    pub(super) fn is_markup(self) -> bool {
        TOOLS.iter().any(|(tool, _)| *tool == self)
    }

    fn has_stroke(self) -> bool {
        matches!(
            self,
            Self::Underline | Self::Pen | Self::Box | Self::Sign | Self::Note
        )
    }
}

pub(super) fn editable_tool(a: &Annotation) -> Option<Tool> {
    if a.locked {
        return None;
    }
    mark_tool(a)
}

fn mark_tool(a: &Annotation) -> Option<Tool> {
    if a.parent.is_some() || a.is_group_member() {
        return None;
    }
    // Skaf's drawn signatures are editable ink, also tagged as Fill & Sign.
    if review::drawn_signature(a) {
        return Some(Tool::Sign);
    }
    if a.fill_sign {
        return None;
    }
    match a.subtype.as_str() {
        "Highlight" => Some(Tool::Highlight),
        "Underline" => Some(Tool::Underline),
        "Square" => Some(Tool::Box),
        "Text" => Some(Tool::Note),
        "Ink" => Some(Tool::Pen),
        _ => None,
    }
}

struct Target {
    doc: DocId,
    generation: u64,
    page: usize,
    index: usize,
    original: Appearance,
    size: Option<SizeFields>,
}

#[derive(Default)]
pub(super) struct Markup {
    defaults: HashMap<Tool, Appearance>,
    movement: movement::Movement,
    inspector: Option<Inspector>,
}

struct Inspector {
    tool: Tool,
    target: Option<Target>,
    current: Appearance,
    fields: HashMap<Property, Entity<InputState>>,
    open_colors: Option<Property>,
}

impl Markup {
    pub(super) fn from_preferences(settings: &Settings) -> Self {
        Self {
            defaults: Self::saved_defaults(settings),
            ..Self::default()
        }
    }

    fn saved_defaults(settings: &Settings) -> HashMap<Tool, Appearance> {
        if !settings.remember_markup_styles {
            return HashMap::new();
        }
        TOOLS
            .iter()
            .filter_map(|&(tool, _)| {
                let saved = settings.markup_styles.get(preference_key(tool)?)?;
                Some((tool, saved.restore(tool)?))
            })
            .collect()
    }

    pub(super) fn save_preferences(&self, settings: &mut Settings) {
        settings.clear_markup_styles();
        if settings.remember_markup_styles {
            settings
                .markup_styles
                .extend(self.defaults.iter().filter_map(|(&tool, appearance)| {
                    Some((
                        preference_key(tool)?.into(),
                        SavedAppearance::from(appearance),
                    ))
                }));
        }
    }

    pub(super) fn reload_preferences(
        &mut self,
        settings: &Settings,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.defaults = Self::saved_defaults(settings);
        if let Some(tool) = self
            .inspector
            .as_ref()
            .filter(|i| i.target.is_none())
            .map(|i| i.tool)
        {
            self.open(tool, w, cx);
        }
    }
}

impl Editor {
    pub(super) fn exit_markup(&mut self) {
        self.markup.close();
        if self.tool.is_markup() {
            self.tool = Tool::Select;
            self.gesture = None;
            self.selected_text = None;
        }
    }

    /// A list click selects the mark without replacing the thread list with the inspector.
    pub(super) fn select_comment(
        &mut self,
        page: usize,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.markup.draft_changed(cx) {
            self.warn_draft(cx);
            return Ok(());
        }
        let doc = self.doc().context("Open a PDF first.")?;
        let annotation = doc
            .info
            .annotations
            .iter()
            .find(|a| a.page == page && a.index == index)
            .context("This comment is unavailable.")?;
        let frame = Frame::for_comment(doc, annotation);
        if self.page() != page || self.grid {
            self.goto(page, cx);
        }
        self.grid = false;
        self.content.clear();
        self.markup.close();
        self.tool = Tool::Select;
        self.gesture = None;
        self.selected_text = None;
        if let Some(frame) = frame {
            self.markup.movement.selected = Some((index, frame));
            // Navigation can change the scale and paper origin. Wait for the new layout.
            let editor = cx.weak_entity();
            w.on_next_frame(move |_, cx| {
                let _ = editor.update(cx, |e, cx| {
                    if e.markup.selected_comment(e.doc(), e.page()) == Some((page, index))
                        && e.doc().is_some_and(|doc| frame.current(doc, page))
                    {
                        e.reveal_page_rect(frame.bounds, px(36.));
                        cx.notify();
                    }
                });
            });
        }
        Ok(())
    }

    pub(super) fn format_existing(
        &mut self,
        page: usize,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.allows_annotation(),
            "This PDF does not permit annotations."
        );
        let annotation = doc
            .info
            .annotations
            .iter()
            .find(|a| a.page == page && a.index == index)
            .context("This mark is unavailable.")?;
        let (tool, current) = Appearance::existing(doc, annotation)?;
        let frame = Frame::for_mark(doc, page, annotation);
        let target = Target {
            doc: doc.id,
            generation: doc.edit_generation(),
            page,
            index,
            original: current.clone(),
            size: frame.map(|f| SizeFields::new(f, w, cx)),
        };
        self.tool = Tool::Select;
        self.selected_text = None;
        self.gesture = None;
        self.grid = false;
        self.panel = Some(Panel::Comments);
        if self.page() != page {
            self.goto(page, cx);
        }
        self.markup.movement.selected = frame.map(|f| (index, f));
        self.markup.inspect(tool, current, Some(target), w, cx);
        Ok(())
    }

    fn finish_markup_field(
        &mut self,
        property: Property,
        field: &Entity<InputState>,
        blur: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(inspector) = self.markup.inspector.as_ref() else {
            return false;
        };
        let value = field.read(cx).value();
        let mut proposed = inspector.current.clone();
        if property
            .parse(&value, &mut proposed, inspector.tool)
            .is_none()
        {
            if blur {
                let previous = property.value(&inspector.current);
                field.update(cx, |input, cx| input.set_value(previous, w, cx));
            }
            return false;
        }
        if property == Property::Fill
            && inspector.tool == Tool::Box
            && inspector.current.style.fill.is_none()
            && proposed.style.fill.is_some()
        {
            proposed.style.fill_opacity = Some(0.2);
        }
        self.update_markup_appearance(|a| *a = proposed, w, cx);
        true
    }

    // Focus notifications arrive on the next draw. Finish a field before an
    // action can replace its inspector or overwrite its value.
    pub(super) fn finish_pending_markup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(inspector) = self.markup.inspector.as_ref() else {
            return;
        };
        let field = inspector.fields.iter().find_map(|(&property, input)| {
            let pending = if inspector.target.is_some() {
                input.read(cx).value().as_str() != property.value(&inspector.current)
            } else {
                input.read(cx).focus_handle(cx).is_focused(w)
            };
            pending.then(|| (property, input.clone()))
        });
        if let Some((property, field)) = field {
            self.finish_markup_field(property, &field, true, w, cx);
        }
        if self
            .markup
            .size_fields()
            .is_some_and(|size| size.changed(cx))
            && !self.finish_markup_size(w, cx)
            && let Some(size) = self.markup.size_fields()
        {
            size.sync(w, cx);
        }
    }

    fn change_markup(
        &mut self,
        change: impl FnOnce(&mut Appearance),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_pending_markup(w, cx);
        self.update_markup_appearance(change, w, cx);
    }

    fn update_markup_appearance(
        &mut self,
        change: impl FnOnce(&mut Appearance),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.markup.change(change, w, cx);
        self.persist_markup_appearance(cx);
        if self
            .markup
            .inspector
            .as_ref()
            .is_some_and(|i| i.target.is_some())
            && let Err(error) = self.apply_markup(false, w, cx)
        {
            self.restore_markup_inputs(w, cx);
            self.notice_error(error, cx);
        }
    }

    fn persist_markup_appearance(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.editing.remember_markup_styles {
            return;
        }
        let Some(inspector) = self
            .markup
            .inspector
            .as_ref()
            .filter(|i| i.target.is_none())
        else {
            return;
        };
        let Some(key) = preference_key(inspector.tool) else {
            return;
        };
        let saved = SavedAppearance::from(&inspector.current);
        if self.prefs.editing.markup_styles.get(key) == Some(&saved) {
            return;
        }
        let mut updated = self.prefs.clone();
        updated.editing.markup_styles.insert(key.into(), saved);
        match updated.persist() {
            Ok(()) => self.prefs = updated,
            Err(_) => self.message("Couldn't save the markup tool settings.", cx),
        }
    }

    fn restore_markup_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(original) = self
            .markup
            .inspector
            .as_ref()
            .and_then(|i| i.target.as_ref())
            .map(|t| t.original.clone())
        {
            if let Some(size) = self.markup.size_fields() {
                size.sync(w, cx);
            }
            self.markup.change(|a| *a = original, w, cx);
        }
    }

    pub(super) fn cancel_markup_input(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self
            .markup
            .inspector
            .as_ref()
            .is_some_and(|i| i.target.is_some())
            || !self.markup.input_focused(w, cx)
        {
            return false;
        }
        self.restore_markup_inputs(w, cx);
        w.focus(&self.focus, cx);
        true
    }

    fn apply_markup(&mut self, resize: bool, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let inspector = self
            .markup
            .inspector
            .as_ref()
            .context("Select a mark first.")?;
        let target = inspector.target.as_ref().context("Select a mark first.")?;
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.id == target.doc && doc.edit_generation() == target.generation,
            "The document changed. Select the mark again."
        );
        let mut edits = inspector
            .current
            .edits(&target.original, target.page, target.index);
        if resize
            && let Some(size) = &target.size
            && size.changed(cx)
        {
            let bounds = size
                .requested(cx)
                .context("Enter a valid size that fits on the page.")?;
            edits.push(
                size.frame
                    .edit(doc, target.index, bounds, size.requested_frame(cx))?,
            );
        }
        let corners = inspector.current.corners;
        if corners != target.original.corners {
            edits.push(Edit::SetRectangleRadius {
                page: target.page,
                index: target.index,
                radius: corners.radius.min(inspector.radius_limit()),
                squircle: corners.squircle,
            });
        }
        if edits.is_empty() {
            return Ok(());
        }
        let (id, page, index) = (target.doc, target.page, target.index);
        self.workspace.primary.session.apply(
            id,
            Edit::Batch {
                label: FORMAT_MARKUP_LABEL.into(),
                edits,
            },
        )?;
        self.preview.annotated(page, None);
        self.refresh_markup_inspector(id, page, index, resize, w, cx);
        Ok(())
    }

    fn refresh_markup_inspector(
        &mut self,
        id: DocId,
        page: usize,
        index: usize,
        resize: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let updated = self.workspace.primary.session.get(id).and_then(|doc| {
            let annotation = doc
                .info
                .annotations
                .iter()
                .find(|a| a.page == page && a.index == index)?;
            let (_, appearance) = Appearance::existing(doc, annotation).ok()?;
            Some((
                doc.edit_generation(),
                appearance,
                Frame::for_mark(doc, page, annotation),
            ))
        });
        let Some((generation, appearance, frame)) = updated else {
            self.markup.cancel_existing();
            cx.notify();
            return;
        };
        let Some(target) = self
            .markup
            .inspector
            .as_mut()
            .and_then(|i| i.target.as_mut())
        else {
            return;
        };
        target.generation = generation;
        target.original = appearance.clone();
        if let (Some(size), Some(frame)) = (&mut target.size, frame) {
            let sync = resize || !size.changed(cx);
            size.frame = frame;
            if sync {
                size.sync(w, cx);
            }
        }
        self.markup.movement.selected = frame.map(|frame| (index, frame));
        self.markup.change(|a| *a = appearance, w, cx);
    }
}

#[cfg(test)]
mod tests;
