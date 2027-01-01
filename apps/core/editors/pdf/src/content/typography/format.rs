use super::*;

impl Editor {
    pub(super) fn format_property(
        &mut self,
        kind: PropertyInput,
        event: &InputEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = matches!(event, InputEvent::Change);
        let enter = matches!(event, InputEvent::PressEnter { .. });
        let blur = matches!(event, InputEvent::Blur);
        if !(live || enter || blur) {
            return;
        }
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let field = kind.field(&draft.inspector);
        let value = field.read(cx).value();
        let selection = draft.input.read(cx).selected_range();
        let actual = effective(draft, &selection);
        let canonical = match kind {
            PropertyInput::Size => size_value(actual.size),
            PropertyInput::Hex => hex_value(actual.color),
        };
        if value.as_str() == canonical {
            *kind.error(&mut draft.inspector) = false;
            if enter {
                draft.input.update(cx, |input, cx| input.focus(w, cx));
            }
            cx.notify();
            return;
        }
        let change = match kind {
            PropertyInput::Size => value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|size| (SIZE_MIN..=SIZE_MAX).contains(size))
                .map(FormatChange::Size),
            PropertyInput::Hex => hex_color(&value).map(FormatChange::Color),
        };
        // Let a user finish a valid prefix (for example “1” or “#12”)
        // without moving the controls below the field as each key is typed.
        let trimmed = value.trim();
        let partial = match kind {
            PropertyInput::Size => matches!(trimmed, "" | "1" | "2" | "3"),
            PropertyInput::Hex => {
                let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
                digits.len() < 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
            }
        };
        *kind.error(&mut draft.inspector) = change.is_none() && !blur && (enter || !partial);
        if let Some(change) = change {
            if !live {
                self.finish_format(change, Some(selection), enter, w, cx);
            }
        } else if blur {
            kind.field(&draft.inspector)
                .update(cx, |field, cx| field.set_value(canonical, w, cx));
        }
        cx.notify();
    }

    pub(super) fn change_format(
        &mut self,
        change: FormatChange,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_format(change, selection, true, w, cx);
    }

    fn finish_format(
        &mut self,
        change: FormatChange,
        selection: Option<Range<usize>>,
        focus_canvas: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let selection = selection.unwrap_or_else(|| draft.input.read(cx).selected_range());
        if draft.format == FormatIntent::ApplyAfterPreview && draft.preview.checking() {
            draft
                .inspector
                .pending
                .push_back((change, selection, focus_canvas));
            return;
        }
        self.update_format(change, selection, focus_canvas, w, cx);
    }

    pub(in crate::content) fn run_queued_text_format(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormatProgress {
        while let Some(Draft::Text(draft)) = self.content.draft.as_mut() {
            let Some((change, selection, focus_canvas)) = draft.inspector.pending.pop_front()
            else {
                break;
            };
            self.update_format(change, selection, focus_canvas, w, cx);
            if matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if d.preview.checking()) {
                return FormatProgress::WaitingForPreview;
            }
        }
        FormatProgress::Settled
    }

    pub(crate) fn text_format_input_focused(&self, w: &Window, cx: &App) -> bool {
        let Some(Draft::Text(draft)) = self.content.draft.as_ref() else {
            return false;
        };
        let inspector = &draft.inspector;
        [&inspector.hex, &inspector.size, &inspector.search]
            .iter()
            .any(|input| input.read(cx).focus_handle(cx).is_focused(w))
    }

    pub(crate) fn text_format_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog.is_some()
            || event.keystroke.key != "z"
            || !event.keystroke.modifiers.secondary(cx)
            || self.text_format_input_focused(w, cx)
        {
            return false;
        }
        let undo = !event.keystroke.modifiers.shift;
        if !self.can_step_text_format(undo, cx) {
            return false;
        }
        self.dispatch(if undo { Command::Undo } else { Command::Redo }, w, cx);
        w.prevent_default();
        cx.stop_propagation();
        true
    }

    fn update_format(
        &mut self,
        change: FormatChange,
        target: Range<usize>,
        focus_canvas: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_format_history();
        let focus_canvas = focus_canvas && !self.text_drag_mode();
        let page = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()).cloned());
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let input = draft.input.read(cx);
        let value = input.value();
        if target.end > value.len()
            || !value.is_char_boundary(target.start)
            || !value.is_char_boundary(target.end)
        {
            return;
        }
        let style_before = draft.style.clone();
        let actual = effective(draft, &target);
        let style = &mut draft.style;
        let original = (
            standard_family(&draft.source.base_font),
            draft.source.bold,
            draft.source.italic,
        );
        let font = match change.clone() {
            FormatChange::OriginalFont => Some((FontChoice::Original, (original.1, original.2))),
            FormatChange::StandardFamily(family) => {
                Some((FontChoice::Standard(family), (actual.face.1, actual.face.2)))
            }
            FormatChange::Resource(name) => Some((FontChoice::Resource(name), (false, false))),
            FormatChange::Bold => Some((
                FontChoice::Standard(actual.face.0),
                (!actual.face.1, actual.face.2),
            )),
            FormatChange::Italic => Some((
                FontChoice::Standard(actual.face.0),
                (actual.face.1, !actual.face.2),
            )),
            _ => None,
        };
        if let Some((font, weight)) = font {
            set_typeface(style, target, value.len(), original, font, weight);
        } else {
            match change {
                FormatChange::Size(_) | FormatChange::Step(_) => {
                    let size = match change {
                        FormatChange::Step(step) => (actual.size + step).clamp(SIZE_MIN, SIZE_MAX),
                        FormatChange::Size(size) => size,
                        _ => return,
                    };
                    if matches!(change, FormatChange::Step(_)) && size == actual.size {
                        return;
                    }
                    if target.is_empty() {
                        style.size = Some(size);
                        style.ranges.iter_mut().for_each(|range| range.size = None);
                    } else {
                        update_ranges(&mut style.ranges, target, |range| range.size = Some(size));
                    }
                }
                FormatChange::Color(color) => {
                    if target.is_empty() {
                        style.color = Some(color);
                        style.ranges.iter_mut().for_each(|range| range.color = None);
                    } else {
                        update_ranges(&mut style.ranges, target, |range| range.color = Some(color));
                    }
                }
                FormatChange::Underline => {
                    if target.is_empty() {
                        style.underline = Some(!actual.underlined);
                        style
                            .ranges
                            .iter_mut()
                            .for_each(|range| range.underline = None);
                    } else {
                        update_ranges(&mut style.ranges, target, |range| {
                            range.underline = Some(!actual.underlined)
                        });
                    }
                }
                FormatChange::Align(align) => style.align = Some(align),
                FormatChange::Wrap => {
                    style.width = if style.width.is_some() {
                        None
                    } else {
                        page.as_ref().map(|page| text_width(page, &draft.source))
                    };
                }
                FormatChange::Reflow => draft.reflow = !draft.reflow,
                _ => return,
            }
            compact(&mut style.ranges);
        }
        if focus_canvas {
            draft.input.update(cx, |input, cx| input.focus(w, cx));
        }
        sync_properties(draft, w, cx);
        if style_before == draft.style && !matches!(change, FormatChange::Reflow) {
            return;
        }
        if draft.changed(cx) && !matches!(change, FormatChange::Reflow) {
            draft.format = FormatIntent::ApplyAfterPreview;
        }
        self.refresh_draft(w, cx);
    }
}
