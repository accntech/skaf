use super::*;

impl Markup {
    pub(crate) fn inspected_comment(&self, doc: &Document) -> Option<(usize, usize)> {
        let target = self.inspector.as_ref()?.target.as_ref()?;
        (target.doc == doc.id && target.generation == doc.edit_generation())
            .then_some((target.page, target.index))
    }

    pub(crate) fn comment_target(&self, doc: &Document, page: usize) -> Option<(usize, usize)> {
        if let Some(target) = self.inspector.as_ref().and_then(|i| i.target.as_ref()) {
            return (target.doc == doc.id && target.generation == doc.edit_generation())
                .then_some((target.page, target.index));
        }
        self.selected_comment(Some(doc), page)
    }

    pub(crate) fn selected_comment(
        &self,
        doc: Option<&Document>,
        page: usize,
    ) -> Option<(usize, usize)> {
        let (index, frame) = self.movement.selected?;
        frame.current(doc?, page).then_some((page, index))
    }

    pub(crate) fn selected_component(&self, doc: Option<&Document>, page: usize) -> Option<usize> {
        let (index, frame) = self.movement.selected?;
        (!self.moving() && frame.has_handles() && frame.current(doc?, page)).then_some(index)
    }

    pub(crate) fn style(&self, tool: Tool) -> Style {
        self.defaults
            .get(&tool)
            .map(|a| a.style.clone())
            .unwrap_or_else(|| Appearance::initial(tool).style)
    }
    pub(crate) fn underline_style(&self) -> skaf_pdf_engine::UnderlineStyle {
        self.defaults
            .get(&Tool::Underline)
            .map(|a| a.underline)
            .unwrap_or_default()
    }

    pub(crate) fn rectangle_corners(&self) -> Corners {
        self.defaults
            .get(&Tool::Box)
            .map(|a| a.corners)
            .unwrap_or_default()
    }

    pub(crate) fn print_note_icon(&self) -> bool {
        self.defaults.get(&Tool::Note).is_some_and(|a| a.print_icon)
    }

    pub(crate) fn note_icon(&self) -> NoteIcon {
        self.defaults
            .get(&Tool::Note)
            .map_or(NoteIcon::Comment, |a| a.icon)
    }
    pub(crate) fn visible(&self, p: Panel, tool: Tool) -> bool {
        self.inspector.as_ref().is_some_and(|i| match i.target {
            Some(_) => p == Panel::Comments,
            None => p == Panel::Edit && i.tool == tool,
        })
    }
    pub(super) fn size_fields(&self) -> Option<&SizeFields> {
        self.inspector.as_ref()?.target.as_ref()?.size.as_ref()
    }

    pub(crate) fn draft_changed(&self, cx: &App) -> bool {
        self.inspector.as_ref().is_some_and(|i| {
            i.target.as_ref().is_some_and(|t| {
                i.current != t.original || t.size.as_ref().is_some_and(|s| s.changed(cx))
            })
        })
    }
    pub(crate) fn input_focused(&self, w: &Window, cx: &App) -> bool {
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
    pub(crate) fn close(&mut self) {
        self.movement.selected = None;
        self.inspector = None;
    }
    pub(crate) fn cancel_existing(&mut self) {
        self.movement.selected = None;
        if self.inspector.as_ref().is_some_and(|i| i.target.is_some()) {
            self.close();
        }
    }
    pub(crate) fn open(&mut self, tool: Tool, w: &mut Window, cx: &mut Context<Editor>) {
        let current = self
            .defaults
            .entry(tool)
            .or_insert_with(|| Appearance::initial(tool))
            .clone();
        self.inspect(tool, current, None, w, cx);
    }
    pub(super) fn inspect(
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

    pub(super) fn change(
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
