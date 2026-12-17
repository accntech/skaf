//! Tool preferences outlive a document. A comment draft only belongs to one
//! document generation and never changes the defaults for the next gesture.
use super::*;
use crate::editing::Settings;
use serde::{Deserialize, Serialize};
mod controls;
mod corners;
pub(crate) use corners::Corners;
mod ink;
mod movement;
mod note;
mod panel;
pub(crate) use note::{draw_symbol, note_glyph};
mod resize;
use crate::content::handles::{BoxFrame, Control as BoxControl, normalize};
use baya_pdf_engine::{NoteIcon, Style, render::Annotation};
use controls::Number;
pub(crate) use resize::measurement;
use resize::{Frame, SizeFields};
use ui::color::{color_channels, color_number, hex_color, hex_value};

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
    // Baya PDF's drawn signatures are editable ink, also tagged as Fill & Sign.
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

#[derive(Clone, Debug, PartialEq)]
struct Appearance {
    style: Style,
    corners: Corners,
    icon: NoteIcon,
    print_icon: bool,
    original_background: bool,
}

/// The subset of annotation appearance that can be reused for a new mark.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct SavedAppearance {
    color: [f64; 3],
    opacity: f64,
    width: f64,
    fill: Option<[f64; 3]>,
    fill_opacity: Option<f64>,
    radius: f64,
    squircle: bool,
    note_icon: String,
    print_icon: bool,
}

fn preference_key(tool: Tool) -> Option<&'static str> {
    Some(match tool {
        Tool::Highlight => "highlight",
        Tool::Underline => "underline",
        Tool::Pen => "pen",
        Tool::Box => "rectangle",
        Tool::Note => "note",
        Tool::Sign => "signature",
        _ => return None,
    })
}

impl From<&Appearance> for SavedAppearance {
    fn from(appearance: &Appearance) -> Self {
        Self {
            color: appearance.style.color,
            opacity: appearance.style.opacity,
            width: appearance.style.width,
            fill: appearance.style.fill,
            fill_opacity: appearance.style.fill_opacity,
            radius: appearance.corners.radius,
            squircle: appearance.corners.squircle,
            note_icon: appearance.icon.name().into(),
            print_icon: appearance.print_icon,
        }
    }
}

impl SavedAppearance {
    fn restore(&self, tool: Tool) -> Option<Appearance> {
        let valid_channel = |value: &f64| (0. ..=1.).contains(value);
        let (min_width, max_width, _) = Property::Width.bounds(tool);
        if !self
            .color
            .iter()
            .chain(self.fill.iter().flatten())
            .all(valid_channel)
            || !(0.01..=1.).contains(&self.opacity)
            || !(min_width..=max_width).contains(&self.width)
            || !self.fill_opacity.iter().all(valid_channel)
            || !(0. ..=f64::from(f32::MAX)).contains(&self.radius)
        {
            return None;
        }
        let mut appearance = Appearance::initial(tool);
        appearance.style.color = self.color;
        appearance.style.opacity = self.opacity;
        appearance.style.width = self.width;
        appearance.style.fill = self.fill;
        appearance.style.fill_opacity = self.fill_opacity;
        appearance.corners = Corners {
            radius: self.radius,
            squircle: self.squircle,
        };
        appearance.icon = NoteIcon::from_name(&self.note_icon).unwrap_or_default();
        appearance.print_icon = self.print_icon;
        Some(appearance)
    }
}

impl Appearance {
    fn initial(tool: Tool) -> Self {
        let color = match tool {
            Tool::Highlight => [1., 0.94, 0.],
            Tool::Note => color_channels(0x171717),
            Tool::Underline => [0., 0.47, 0.84],
            _ => [0.1, 0.25, 0.8],
        };
        Self {
            style: Style {
                color,
                width: match tool {
                    Tool::Pen | Tool::Box | Tool::Sign => 2.,
                    Tool::Note => baya_pdf_engine::DEFAULT_NOTE_STROKE_WIDTH,
                    _ => 1.,
                },
                ..Default::default()
            },
            corners: Corners::default(),
            icon: NoteIcon::Comment,
            print_icon: false,
            original_background: false,
        }
    }

    fn set_fill(&mut self, tool: Tool, fill: Option<[f64; 3]>) {
        if tool == Tool::Box && self.style.fill.is_some() != fill.is_some() {
            self.style.fill_opacity = fill.map(|_| 0.2);
        }
        self.style.fill = fill;
        self.original_background = false;
    }

    fn existing(doc: &Document, annotation: &Annotation) -> Result<(Tool, Self)> {
        let (page, index) = (annotation.page, annotation.index);
        let tool = editable_tool(annotation).context("This mark cannot be formatted.")?;
        let props = doc
            .comment_props(page, index)
            .context("This mark is unavailable.")?;
        ensure!(
            props.restylable && !props.locked,
            "This mark cannot be formatted."
        );
        let mut current = Appearance::initial(tool);
        let style = &mut current.style;
        style.color = props.color.unwrap_or(style.color);
        style.opacity = props.opacity;
        if let Some(width) = props.width {
            style.width = width;
        } else if tool == Tool::Underline
            && let Some(q) = annotation.quads.first()
        {
            // Older underlines scale with text height. Show the first line's
            // weight without overriding the others until the width is edited.
            let height = (q[0] - q[4]).hypot(q[1] - q[5]);
            style.width = (f64::from(height) * 0.07).clamp(0.5, 3.);
        }
        style.fill = props.fill;
        style.fill_opacity = props.fill_opacity;
        if tool == Tool::Box {
            current.corners = Corners::read(doc, page, index);
        }
        current.icon = props.icon.unwrap_or_default();
        if tool == Tool::Note {
            current.original_background = doc.note_has_original_background(page, index);
            current.print_icon = doc.note_printable(page, index).unwrap_or(false);
        }
        Ok((tool, current))
    }

    fn edits(&self, original: &Self, page: usize, index: usize) -> Vec<Edit> {
        let mut edits = Vec::new();
        let (a, b) = (&original.style, &self.style);
        if original.icon != self.icon {
            edits.push(Edit::SetAnnotationInfo {
                page,
                index,
                author: None,
                subject: None,
                icon: Some(self.icon),
            });
        }
        if a.color != b.color || a.opacity != b.opacity || a.width != b.width {
            edits.push(Edit::StyleAnnotation {
                page,
                index,
                color: (a.color != b.color).then_some(b.color),
                opacity: (a.opacity != b.opacity).then_some(b.opacity),
                width: (a.width != b.width).then_some(b.width),
                endings: None,
            });
        }
        if a.fill != b.fill || self.original_background != original.original_background {
            edits.push(Edit::FillAnnotation {
                page,
                index,
                fill: b.fill,
            });
        }
        // Changing overall opacity clears a PDF's separate interior opacity.
        if b.fill.is_some()
            && b.fill_opacity.is_some()
            && (a.fill_opacity != b.fill_opacity || a.opacity != b.opacity || a.fill != b.fill)
        {
            edits.push(Edit::PartOpacity {
                page,
                index,
                fill: b.fill_opacity,
                text: None,
            });
        }
        if self.print_icon != original.print_icon {
            edits.push(Edit::SetNotePrintable {
                page,
                index,
                printable: self.print_icon,
            });
        }
        edits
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

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Property {
    Color,
    Fill,
    Opacity,
    Width,
    FillOpacity,
    Radius,
}

impl Property {
    fn number(self, appearance: &Appearance) -> f64 {
        let style = &appearance.style;
        match self {
            Self::Opacity => style.opacity * 100.,
            Self::FillOpacity => style.fill_opacity.unwrap_or(style.opacity) * 100.,
            Self::Width => style.width,
            Self::Radius => appearance.corners.radius,
            _ => unreachable!(),
        }
    }
    fn value(self, appearance: &Appearance) -> String {
        let style = &appearance.style;
        match self {
            Self::Color => hex_value(style.color),
            Self::Fill => style.fill.map(hex_value).unwrap_or_default(),
            _ => ((self.number(appearance) * 100.).round() / 100.).to_string(),
        }
    }
    fn bounds(self, tool: Tool) -> (f64, f64, f64) {
        match self {
            Self::Width if tool == Tool::Note => (0.5, baya_pdf_engine::MAX_NOTE_STROKE_WIDTH, 0.5),
            Self::Width => (0.5, 24., 0.5),
            Self::Radius => (0., f64::from(f32::MAX), 1.),
            Self::FillOpacity => (0., 100., 5.),
            _ => (1., 100., 5.),
        }
    }
    fn parse(self, value: &str, appearance: &mut Appearance, tool: Tool) -> Option<()> {
        if value == self.value(appearance) {
            return Some(());
        }
        let style = &mut appearance.style;
        match self {
            Self::Color => style.color = hex_color(value)?,
            Self::Fill => style.fill = Some(hex_color(value)?),
            _ => {
                let (min, max, _) = self.bounds(tool);
                let number = value.trim().parse::<f64>().ok()?;
                if !(min..=max).contains(&number) {
                    return None;
                }
                match self {
                    Self::Width => style.width = number,
                    Self::Radius => appearance.corners.radius = number,
                    Self::FillOpacity => style.fill_opacity = Some(number / 100.),
                    _ => style.opacity = number / 100.,
                }
            }
        }
        Some(())
    }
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

    pub(super) fn inspected_comment(&self, doc: &Document) -> Option<(usize, usize)> {
        let target = self.inspector.as_ref()?.target.as_ref()?;
        (target.doc == doc.id && target.generation == doc.edit_generation())
            .then_some((target.page, target.index))
    }

    pub(super) fn comment_target(&self, doc: &Document, page: usize) -> Option<(usize, usize)> {
        if let Some(target) = self.inspector.as_ref().and_then(|i| i.target.as_ref()) {
            return (target.doc == doc.id && target.generation == doc.edit_generation())
                .then_some((target.page, target.index));
        }
        self.selected_comment(Some(doc), page)
    }

    pub(super) fn selected_comment(
        &self,
        doc: Option<&Document>,
        page: usize,
    ) -> Option<(usize, usize)> {
        let (index, frame) = self.movement.selected?;
        frame.current(doc?, page).then_some((page, index))
    }

    pub(super) fn selected_component(&self, doc: Option<&Document>, page: usize) -> Option<usize> {
        let (index, frame) = self.movement.selected?;
        (!self.moving() && frame.has_handles() && frame.current(doc?, page)).then_some(index)
    }

    pub(super) fn style(&self, tool: Tool) -> Style {
        self.defaults
            .get(&tool)
            .map(|a| a.style.clone())
            .unwrap_or_else(|| Appearance::initial(tool).style)
    }
    pub(super) fn rectangle_corners(&self) -> Corners {
        self.defaults
            .get(&Tool::Box)
            .map(|a| a.corners)
            .unwrap_or_default()
    }

    pub(super) fn print_note_icon(&self) -> bool {
        self.defaults.get(&Tool::Note).is_some_and(|a| a.print_icon)
    }

    pub(super) fn note_icon(&self) -> NoteIcon {
        self.defaults
            .get(&Tool::Note)
            .map_or(NoteIcon::Comment, |a| a.icon)
    }
    pub(super) fn visible(&self, p: Panel, tool: Tool) -> bool {
        self.inspector.as_ref().is_some_and(|i| match i.target {
            Some(_) => p == Panel::Comments,
            None => p == Panel::Edit && i.tool == tool,
        })
    }
    fn size_fields(&self) -> Option<&SizeFields> {
        self.inspector.as_ref()?.target.as_ref()?.size.as_ref()
    }

    pub(super) fn draft_changed(&self, cx: &App) -> bool {
        self.inspector.as_ref().is_some_and(|i| {
            i.target.as_ref().is_some_and(|t| {
                i.current != t.original || t.size.as_ref().is_some_and(|s| s.changed(cx))
            })
        })
    }
    pub(super) fn input_focused(&self, w: &Window, cx: &App) -> bool {
        self.size_fields().is_some_and(|s| {
            s.inputs
                .iter()
                .any(|f| f.read(cx).focus_handle(cx).is_focused(w))
        }) || self.inspector.as_ref().is_some_and(|i| {
            i.fields
                .values()
                .any(|f| f.read(cx).focus_handle(cx).is_focused(w))
        })
    }
    pub(super) fn close(&mut self) {
        self.movement.selected = None;
        self.inspector = None;
    }
    pub(super) fn cancel_existing(&mut self) {
        self.movement.selected = None;
        if self.inspector.as_ref().is_some_and(|i| i.target.is_some()) {
            self.close();
        }
    }
    pub(super) fn open(&mut self, tool: Tool, w: &mut Window, cx: &mut Context<Editor>) {
        let current = self
            .defaults
            .entry(tool)
            .or_insert_with(|| Appearance::initial(tool))
            .clone();
        self.inspect(tool, current, None, w, cx);
    }
    fn inspect(
        &mut self,
        tool: Tool,
        current: Appearance,
        target: Option<Target>,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        use Property::*;
        let mut fields = HashMap::new();
        for property in [Color, Opacity, Width, Fill, FillOpacity, Radius] {
            if property == Fill && !matches!(tool, Tool::Box | Tool::Note)
                || matches!(property, FillOpacity | Radius) && tool != Tool::Box
                || property == Width && !tool.has_stroke()
            {
                continue;
            }
            let input = cx.new(|cx| InputState::new(w, cx).default_value(property.value(&current)));
            cx.subscribe_in(&input, w, move |editor, field, event, w, cx| {
                let Some(inspector) = editor
                    .markup
                    .inspector
                    .as_ref()
                    .filter(|i| i.fields.get(&property) == Some(field))
                else {
                    return;
                };
                match event {
                    InputEvent::Change if inspector.target.is_none() => {
                        // Keep the insertion point stable until the user finishes typing.
                        let value = field.read(cx).value();
                        let hex = matches!(property, Property::Color | Property::Fill);
                        if property == Fill
                            && inspector.tool == Tool::Box
                            && inspector.current.style.fill.is_none()
                            && value.trim().trim_start_matches('#').len() == 6
                            && let Some(color) = hex_color(&value)
                        {
                            editor
                                .markup
                                .change(|a| a.set_fill(Tool::Box, Some(color)), w, cx);
                        } else if (!hex || value.trim().trim_start_matches('#').len() == 6)
                            && let Some(i) = editor.markup.inspector.as_mut()
                            && property.parse(&value, &mut i.current, i.tool).is_some()
                            && i.target.is_none()
                        {
                            editor.markup.defaults.insert(i.tool, i.current.clone());
                        }
                        cx.notify();
                    }
                    InputEvent::Change => cx.notify(),
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        let blur = matches!(event, InputEvent::Blur);
                        if editor.finish_markup_field(property, field, blur, w, cx) && !blur {
                            w.focus(&editor.focus, cx);
                        }
                        cx.notify();
                    }
                    _ => (),
                }
            })
            .detach();
            fields.insert(property, input);
        }
        self.inspector = Some(Inspector {
            tool,
            target,
            current,
            fields,
            open_colors: None,
        });
    }

    fn change(
        &mut self,
        change: impl FnOnce(&mut Appearance),
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        let Some(i) = self.inspector.as_mut() else {
            return;
        };
        change(&mut i.current);
        if i.tool == Tool::Box {
            i.current.corners.radius = i.current.corners.radius.min(i.radius_limit());
        }
        if i.target.is_none() {
            self.defaults.insert(i.tool, i.current.clone());
        }
        for (&prop, input) in &i.fields {
            let value = prop.value(&i.current);
            if input.read(cx).value().as_str() != value {
                input.update(cx, |field, cx| field.set_value(value, w, cx));
            }
        }
        cx.notify();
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
            self.error(error, w, cx);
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
        self.session.apply(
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
        let updated = self.session.get(id).and_then(|doc| {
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
