use super::*;
use crate::ui::color::{color_channels, color_number, hex_color, hex_value};
use crate::ui::surface::SurfaceExt as _;
use crate::ui::{
    NumberControl, NumberStyle,
    inspector::{checkbox, color_swatch, panel_control},
};
use baya_pdf_engine::{RangeStyle, text_fonts};
use gpui_base::Popover;
use gpui_component::{Sizable as _, Size};
use std::{collections::VecDeque, fs::File, io::Read as _, ops::Range};

const FONT_FILE_LIMIT: u64 = 16 << 20;
const PRESETS: [(u32, &str); 5] = [
    (0x000000, "Black"),
    (0x373a45, "Slate"),
    (0x1654a8, "Blue"),
    (0xa62736, "Red"),
    (0x267150, "Green"),
];

pub(super) struct Inspector {
    search: Entity<InputState>,
    hex: Entity<InputState>,
    size: Entity<InputState>,
    picker_open: bool,
    colors_open: bool,
    page_fonts: Option<Vec<(String, String)>>,
    scanning_page: bool,
    loading_face: bool,
    hex_error: bool,
    size_error: bool,
    font_error: Option<String>,
    pending: VecDeque<(FormatChange, Range<usize>, bool)>,
    _selection: Subscription,
}

pub(super) fn inspector(
    canvas_input: &Entity<TextareaState>,
    source: &TextBlock,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Inspector {
    let search = cx.new(|cx| InputState::new(w, cx).placeholder("Search fonts"));
    let hex = cx.new(|cx| InputState::new(w, cx).default_value(hex_value(source.color)));
    let size = cx.new(|cx| InputState::new(w, cx).default_value(size_value(source.size)));
    cx.subscribe_in(&search, w, |_, _, event, _, cx| {
        if matches!(event, InputEvent::Change) {
            cx.notify();
        }
    })
    .detach();
    for (kind, input) in [(PropertyInput::Hex, &hex), (PropertyInput::Size, &size)] {
        cx.subscribe_in(input, w, move |editor, input, event, w, cx| {
            if let Some(Draft::Text(draft)) = editor.content.draft.as_ref()
                && kind.field(&draft.inspector) == input
            {
                editor.format_property(kind, event, w, cx);
            }
        })
        .detach();
    }
    let selection = cx.observe_in(canvas_input, w, |editor, input, w, cx| {
        if let Some(Draft::Text(draft)) = editor.content.draft.as_ref()
            && draft.input == input
        {
            sync_properties(draft, w, cx);
        }
    });
    Inspector {
        search,
        hex,
        size,
        picker_open: false,
        colors_open: false,
        page_fonts: None,
        scanning_page: false,
        loading_face: false,
        hex_error: false,
        size_error: false,
        font_error: None,
        pending: VecDeque::new(),
        _selection: selection,
    }
}

#[derive(Clone, Copy)]
enum PropertyInput {
    Size,
    Hex,
}

impl PropertyInput {
    fn field(self, inspector: &Inspector) -> &Entity<InputState> {
        match self {
            Self::Size => &inspector.size,
            Self::Hex => &inspector.hex,
        }
    }

    fn error(self, inspector: &mut Inspector) -> &mut bool {
        match self {
            Self::Size => &mut inspector.size_error,
            Self::Hex => &mut inspector.hex_error,
        }
    }
}

fn size_value(size: f64) -> String {
    ((size * 100.).round() / 100.).to_string()
}

pub(super) fn sync_properties(draft: &TextDraft, w: &mut Window, cx: &mut App) {
    let actual = effective(draft, &draft.input.read(cx).selected_range());
    for (input, value) in [
        (&draft.inspector.size, size_value(actual.size)),
        (&draft.inspector.hex, hex_value(actual.color)),
    ] {
        let field = input.read(cx);
        if !field.has_selection_focus(w, cx) && field.value().as_str() != value {
            input.update(cx, |field, cx| field.set_value(value, w, cx));
        }
    }
}

fn plain_range(range: Range<usize>) -> RangeStyle {
    RangeStyle {
        range,
        family: None,
        resource: None,
        size: None,
        color: None,
        underline: None,
        char_spacing: None,
        scale: None,
    }
}

fn segment(style: &RangeStyle, range: Range<usize>) -> RangeStyle {
    RangeStyle {
        range,
        ..style.clone()
    }
}

fn same_properties(a: &RangeStyle, b: &RangeStyle) -> bool {
    *a == segment(b, a.range.clone())
}

fn compact(ranges: &mut Vec<RangeStyle>) {
    ranges.retain(|style| !style.range.is_empty() && *style != plain_range(style.range.clone()));
    ranges.sort_by_key(|style| style.range.start);
    let compacted = std::mem::take(ranges);
    for style in compacted {
        if let Some(last) = ranges.last_mut()
            && last.range.end == style.range.start
            && same_properties(last, &style)
        {
            last.range.end = style.range.end;
        } else {
            ranges.push(style);
        }
    }
}

/// Apply one property inside the selection, preserving other properties on both sides and in the selection.
fn update_ranges(
    ranges: &mut Vec<RangeStyle>,
    selection: Range<usize>,
    mut change: impl FnMut(&mut RangeStyle),
) {
    if selection.is_empty() {
        return;
    }
    let mut position = selection.start;
    let previous = std::mem::take(ranges);
    for style in previous {
        let start = style.range.start.max(selection.start);
        let end = style.range.end.min(selection.end);
        if start >= end {
            ranges.push(style);
            continue;
        }
        if style.range.start < start {
            ranges.push(segment(&style, style.range.start..start));
        }
        if position < start {
            let mut gap = plain_range(position..start);
            change(&mut gap);
            ranges.push(gap);
        }
        let mut middle = segment(&style, start..end);
        change(&mut middle);
        ranges.push(middle);
        if style.range.end > end {
            ranges.push(segment(&style, end..style.range.end));
        }
        position = end;
    }
    if position < selection.end {
        let mut gap = plain_range(position..selection.end);
        change(&mut gap);
        ranges.push(gap);
    }
    compact(ranges);
}

/// Rebase UTF-8 ranges after one insertion, deletion, or replacement.
pub(super) fn realign(ranges: &mut Vec<RangeStyle>, before: &str, after: &str) {
    if ranges.is_empty() || before == after {
        return;
    }
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let old_end = before.len() - suffix;
    let new_end = after.len() - suffix;
    align_edit(ranges, prefix..old_end, new_end - prefix);
}

fn align_edit(ranges: &mut Vec<RangeStyle>, replaced: Range<usize>, insertion_len: usize) {
    let start = replaced.start;
    let old_end = replaced.end;
    let new_end = start + insertion_len;
    let previous = std::mem::take(ranges);
    // Replaced characters inherit the style of the first character they replace.
    // An insertion at a boundary keeps the style preceding the caret.
    let inherited = if !replaced.is_empty() || start == 0 {
        previous.iter().find(|style| style.range.contains(&start))
    } else {
        previous
            .iter()
            .find(|style| style.range.contains(&(start - 1)))
    };
    if let Some(style) = inherited {
        ranges.push(segment(style, start..new_end));
    }
    for style in previous {
        if style.range.start < start {
            ranges.push(segment(
                &style,
                style.range.start..style.range.end.min(start),
            ));
        }
        if style.range.end > old_end {
            let a = style.range.start.max(old_end) - old_end + new_end;
            let b = style.range.end - old_end + new_end;
            ranges.push(segment(&style, a..b));
        }
    }
    compact(ranges);
}

#[derive(Clone)]
enum FontChoice {
    Original,
    Standard(FontFamily),
    Resource(String),
    Installed(text_fonts::FontFile),
}

#[derive(Clone)]
enum FormatChange {
    OriginalFont,
    StandardFamily(FontFamily),
    Resource(String),
    Bold,
    Italic,
    Underline,
    Step(f64),
    Size(f64),
    Color([f64; 3]),
    Align(TextAlign),
    Wrap,
    Reflow,
}

struct EffectiveStyle {
    face: (FontFamily, bool, bool),
    resource: Option<String>,
    size: f64,
    color: [f64; 3],
    underlined: bool,
}

fn standard_family(name: &str) -> FontFamily {
    if name.contains("Times") || name.contains("Serif") {
        FontFamily::Times
    } else if name.contains("Courier") || name.contains("Mono") {
        FontFamily::Courier
    } else {
        FontFamily::Helvetica
    }
}

fn effective(draft: &TextDraft, selection: &Range<usize>) -> EffectiveStyle {
    let block = &draft.style;
    let current = if selection.is_empty() {
        None
    } else {
        block
            .ranges
            .iter()
            .find(|style| style.range.contains(&selection.start))
    };
    EffectiveStyle {
        face: current
            .and_then(|style| style.family)
            .or(block.family)
            .unwrap_or((
                standard_family(&draft.source.base_font),
                block.bold.unwrap_or(draft.source.bold),
                draft.source.italic,
            )),
        resource: current
            .and_then(|style| style.resource.clone())
            .or_else(|| block.resource.clone()),
        size: current
            .and_then(|style| style.size)
            .or(block.size)
            .unwrap_or(draft.source.size),
        color: current
            .and_then(|style| style.color)
            .or(block.color)
            .unwrap_or(draft.source.color),
        underlined: current
            .and_then(|style| style.underline)
            .or(block.underline)
            .unwrap_or(false),
    }
}

fn set_typeface(
    style: &mut BlockStyle,
    target: Range<usize>,
    text_len: usize,
    original: (FontFamily, bool, bool),
    update: FontChoice,
    weight: (bool, bool),
) {
    let set = |family: &mut Option<(FontFamily, bool, bool)>, resource: &mut Option<String>| {
        match &update {
            FontChoice::Original => {
                *family = None;
                *resource = None;
            }
            FontChoice::Standard(new) => {
                *family = Some((*new, weight.0, weight.1));
                *resource = None;
            }
            FontChoice::Resource(name) => {
                *family = None;
                *resource = Some(name.clone());
            }
            FontChoice::Installed(_) => {
                unreachable!("the file must be loaded before applying its face")
            }
        }
    };
    if target.is_empty() {
        set(&mut style.family, &mut style.resource);
        style.bold = None;
        for existing in &mut style.ranges {
            existing.family = None;
            existing.resource = None;
        }
    } else {
        // Inline styles inherit paragraph options. Move a paragraph-wide
        // font choice into spans first so it does not override a chosen word.
        let family = style
            .family
            .take()
            .or_else(|| style.bold.take().map(|b| (original.0, b, original.2)));
        style.bold = None;
        if family.is_some() || style.resource.is_some() {
            let resource = style.resource.take();
            update_ranges(&mut style.ranges, 0..text_len, |range| {
                if range.family.is_none() && range.resource.is_none() {
                    range.family = family;
                    range.resource.clone_from(&resource);
                }
            });
        }
        update_ranges(&mut style.ranges, target, |range| {
            set(&mut range.family, &mut range.resource)
        });
    }
    compact(&mut style.ranges);
}

impl Editor {
    fn format_property(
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

    fn change_format(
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
        if draft.format_pending && draft.preview.checking {
            draft
                .inspector
                .pending
                .push_back((change, selection, focus_canvas));
            return;
        }
        self.update_format(change, selection, focus_canvas, w, cx);
    }

    pub(super) fn run_queued_text_format(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        while let Some(Draft::Text(draft)) = self.content.draft.as_mut() {
            let Some((change, selection, focus_canvas)) = draft.inspector.pending.pop_front()
            else {
                break;
            };
            self.update_format(change, selection, focus_canvas, w, cx);
            if matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if d.preview.checking) {
                return true;
            }
        }
        false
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
                        _ => unreachable!(),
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
                _ => unreachable!(),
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
            draft.format_pending = true;
        }
        self.refresh_draft(w, cx);
    }

    fn set_font_picker_open(&mut self, open: bool, w: &mut Window, cx: &mut Context<Self>) {
        let page = self.page();
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let inspector = &mut draft.inspector;
        inspector.picker_open = open;
        cx.notify();
        if !open {
            return;
        }
        inspector.colors_open = false;
        inspector
            .search
            .update(cx, |input, cx| input.select_all(w, cx));
        if self.content.fonts.is_none() {
            let work = cx.background_spawn(async {
                text_fonts::discover(&text_fonts::installed_directories())
            });
            cx.spawn(async move |editor, cx| {
                let fonts = work.await;
                let _ = editor.update(cx, |editor, cx| {
                    editor.content.fonts = Some(fonts);
                    cx.notify();
                });
            })
            .detach();
        }
        let id = draft.input.entity_id();
        if inspector.page_fonts.is_none() && !inspector.scanning_page {
            inspector.scanning_page = true;
            if let Some(job) = self
                .doc()
                .and_then(|doc| doc.text_editor_font_choices_job(page))
            {
                let work = cx.background_spawn(async move { job() });
                cx.spawn(async move |editor, cx| {
                    let fonts = work.await;
                    let _ = editor.update(cx, |editor, cx| {
                        if let Some(Draft::Text(draft)) = editor.content.draft.as_mut()
                            && draft.input.entity_id() == id
                        {
                            draft.inspector.page_fonts = Some(fonts);
                            draft.inspector.scanning_page = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn toggle_text_colors(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        draft.inspector.colors_open = !draft.inspector.colors_open;
        draft.inspector.picker_open = false;
        sync_properties(draft, w, cx);
        cx.notify();
    }

    fn choose_font(&mut self, choice: FontChoice, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        if draft.inspector.loading_face {
            return;
        }
        draft.inspector.picker_open = false;
        draft.inspector.font_error = None;
        cx.notify();
        let change = match choice {
            FontChoice::Original => FormatChange::OriginalFont,
            FontChoice::Standard(family) => FormatChange::StandardFamily(family),
            FontChoice::Resource(name) => FormatChange::Resource(name),
            FontChoice::Installed(font) => {
                let input = draft.input.read(cx);
                let value = input.value();
                let selection = input.selected_range();
                let id = draft.input.entity_id();
                draft.inspector.loading_face = true;
                let work = cx.background_spawn(async move {
                    if !std::fs::metadata(&font.path)?.is_file() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "Expected a font file.",
                        ));
                    }
                    let file = File::open(&font.path)?;
                    let mut bytes = Vec::new();
                    file.take(FONT_FILE_LIMIT + 1).read_to_end(&mut bytes)?;
                    if bytes.len() as u64 > FONT_FILE_LIMIT {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "The font exceeds 16 MiB.",
                        ));
                    }
                    Ok((font, bytes))
                });
                cx.spawn_in(w, async move |editor, cx| {
                    let result = work.await;
                    let _ = cx.update(|w, cx| {
                        editor.update(cx, |editor, cx| {
                            let Some(Draft::Text(draft)) = editor.content.draft.as_mut() else {
                                return;
                            };
                            if draft.input.entity_id() != id {
                                return;
                            }
                            draft.inspector.loading_face = false;
                            if draft.input.read(cx).value() != value {
                                draft.inspector.font_error = Some(
                                    "Text changed while the font loaded. Choose the font again."
                                        .into(),
                                );
                                cx.notify();
                                return;
                            }
                            match result {
                                Ok((font, bytes)) => {
                                    let name = format!("local-font:{}", draft.imports.len());
                                    draft
                                        .inspector
                                        .page_fonts
                                        .get_or_insert_with(Vec::new)
                                        .push((name.clone(), font.face));
                                    draft.imports.push((name.clone(), Arc::new(bytes)));
                                    editor.change_format(
                                        FormatChange::Resource(name),
                                        Some(selection),
                                        w,
                                        cx,
                                    );
                                }
                                Err(error) => {
                                    draft.inspector.font_error =
                                        Some(format!("Could not load font. {error}"));
                                    cx.notify();
                                }
                            }
                        })
                    });
                })
                .detach();
                return;
            }
        };
        self.change_format(change, None, w, cx);
    }

    pub(super) fn text_panel(&self, panel: Div, draft: &TextDraft, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let selection = draft.input.read(cx).selected_range();
        let actual = effective(draft, &selection);
        let inspector = &draft.inspector;
        let style = &draft.style;
        let active_face = actual.resource.as_ref().and_then(|font| {
            inspector
                .page_fonts
                .as_ref()?
                .iter()
                .find(|(name, _)| name == font)
                .map(|(_, display)| display.clone())
        });
        let title = active_face
            .or_else(|| {
                (style.family.is_some()
                    || style.ranges.iter().any(|range| {
                        range.range.contains(&selection.start) && range.family.is_some()
                    }))
                .then(|| actual.face.0.label().to_owned())
            })
            .unwrap_or_else(|| {
                baya_pdf_engine::strip_subset_tag(&draft.source.base_font).to_owned()
            });
        let inset = px(3.);
        let icon_group = || row().flex_1().min_w_0().gap(inset);
        let formatting_icon = |id, label, symbol: &'static str, pressed, change: FormatChange| {
            panel_control(id, label, pressed, c, cx, move |s, w, cx| {
                s.change_format(change.clone(), None, w, cx)
            })
            .without_pressed_fill()
            .aria_toggled(pressed.into())
            .flex_1()
            .min_w_0()
            .px_0()
            .h(px(30.))
            .justify_center()
            .child(icon(symbol, 16.))
        };
        let stepper = |id, label, symbol, delta| {
            panel_control(id, label, false, c, cx, move |s, w, cx| {
                s.change_format(FormatChange::Step(delta), None, w, cx);
            })
            .capture_key_down(|event: &KeyDownEvent, w, cx| {
                if event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            })
            .w(px(22.))
            .px_0()
            .justify_center()
            .child(icon(symbol, 12.))
        };
        let hints = |value: String| div().text_size(px(12.)).text_color(c.muted).child(value);
        let warning = |value: String| div().text_size(px(12.)).text_color(c.danger).child(value);
        let number = color_number(actual.color);
        let color_label = format!("Text color {}", hex_value(actual.color));
        panel
            .child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .pb(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Format text"),
                    )
                    .child(hints(if selection.is_empty() {
                        if draft.angle().abs() < 0.05 {
                            "Text box".into()
                        } else {
                            format!("Text box · {:.1}°", draft.angle())
                        }
                    } else {
                        "Selected text".into()
                    })),
            )
            .child(self.font_picker(draft, title, cx))
            .when(inspector.loading_face, |p| {
                p.child(hints("Loading font…".into()))
            })
            .when_some(inspector.font_error.clone(), |p, error| {
                p.child(warning(error))
            })
            .child(
                row()
                    .id("text-size-and-color")
                    .debug_selector(|| "text-size-and-color".into())
                    .gap(px(8.))
                    .child(NumberControl {
                        label: "Font size in points",
                        style: NumberStyle::Measurement("pt"),
                        field: inspector.size.clone(),
                        invalid: inspector.size_error,
                        colors: c,
                        decrease: stepper(
                            "content-size-down",
                            "Decrease font size by 1 point",
                            "minus",
                            -1.,
                        ),
                        increase: stepper(
                            "content-size-up",
                            "Increase font size by 1 point",
                            "plus",
                            1.,
                        ),
                    })
                    .child(ui::inspector::color_picker(
                        "text-color-picker",
                        color_label,
                        number,
                        inspector.colors_open,
                        c,
                        cx,
                        Self::toggle_text_colors,
                    )),
            )
            .when(inspector.size_error, |p| {
                p.child(warning(format!(
                    "Enter a size from {SIZE_MIN:.0} to {SIZE_MAX:.0} pt."
                )))
            })
            .when(inspector.colors_open, |p| {
                p.child(self.text_colors(draft, number, cx))
            })
            .child(
                ui::inspector::strip(c)
                    .gap(px(7.))
                    .child(
                        icon_group()
                            .child(formatting_icon(
                                "content-bold",
                                "Bold",
                                "bold",
                                actual.face.1,
                                FormatChange::Bold,
                            ))
                            .child(formatting_icon(
                                "content-italic",
                                "Italic",
                                "italic",
                                actual.face.2,
                                FormatChange::Italic,
                            ))
                            .child(formatting_icon(
                                "content-underline",
                                "Underline",
                                "underline",
                                actual.underlined,
                                FormatChange::Underline,
                            )),
                    )
                    .child(div().flex_none().w(px(1.)).h(px(18.)).bg(c.line))
                    .child(
                        icon_group().children(
                            [
                                (
                                    "align-left",
                                    "Align left",
                                    "text-align-start",
                                    TextAlign::Left,
                                ),
                                (
                                    "align-center",
                                    "Align center",
                                    "text-align-center",
                                    TextAlign::Center,
                                ),
                                (
                                    "align-right",
                                    "Align right",
                                    "text-align-end",
                                    TextAlign::Right,
                                ),
                            ]
                            .map(|(id, label, symbol, align)| {
                                formatting_icon(
                                    id,
                                    label,
                                    symbol,
                                    style.align.unwrap_or(TextAlign::Left) == align,
                                    FormatChange::Align(align),
                                )
                            }),
                        ),
                    ),
            )
            .child(
                col()
                    .pt(px(2.))
                    .child(layout_option(
                        "wrap-to-margin",
                        "Wrap to page margin",
                        style.width.is_some(),
                        FormatChange::Wrap,
                        c,
                        cx,
                    ))
                    .when(draft.index.is_some(), |p| {
                        p.child(layout_option(
                            "auto-reflow",
                            "Automatic reflow",
                            draft.reflow,
                            FormatChange::Reflow,
                            c,
                            cx,
                        ))
                    }),
            )
            .child(hints(
                "Drag the border to move, a circle to resize, or the arrow above to rotate.".into(),
            ))
            .when(draft.show_validation && !draft.moved.is_empty(), |p| {
                let count = draft.moved.len();
                p.child(hints(if count == 1 {
                    "Reflows 1 following text block.".into()
                } else {
                    format!("Reflows {count} following text blocks.")
                }))
            })
            .children(self.text_draft_validation(draft, cx))
    }

    fn text_colors(&self, draft: &TextDraft, current: u32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let inspector = &draft.inspector;
        col()
            .w_full()
            .gap(px(6.))
            .p(px(6.))
            .border_1()
            .border_color(c.line)
            .rounded(ui::surface::CONTROL)
            .child(
                row()
                    .justify_between()
                    .children(PRESETS.map(|(color, name)| {
                        let selected = current == color;
                        panel_control(
                            ("content-swatch", color as usize),
                            name,
                            selected,
                            c,
                            cx,
                            move |s, w, cx| {
                                s.change_format(
                                    FormatChange::Color(color_channels(color)),
                                    None,
                                    w,
                                    cx,
                                );
                            },
                        )
                        .without_pressed_fill()
                        .aria_toggled(selected.into())
                        .px_0()
                        .size(px(29.))
                        .justify_center()
                        .child(color_swatch(color, c))
                    })),
            )
            .child(
                ui::field(&inspector.hex, inspector.hex_error, |input| {
                    input
                        .with_size(Size::Small)
                        .aria_label("Text color in hexadecimal")
                        .prefix(div().text_size(px(11.)).text_color(c.muted).child("Hex"))
                })
                .p_0(),
            )
            .when(inspector.hex_error, |p| {
                p.child(
                    div()
                        .text_size(px(11.))
                        .text_color(c.danger)
                        .child("Enter a color like #175AC7."),
                )
            })
    }

    fn font_picker(&self, draft: &TextDraft, title: String, cx: &Context<Self>) -> Popover {
        let c = self.colors();
        let inspector = &draft.inspector;
        let editor = cx.weak_entity();
        let id = inspector.search.entity_id();
        Popover::new(("font-picker", id))
            .w_full()
            .anchor(Anchor::TopRight)
            .offset(px(6.))
            .open(inspector.picker_open)
            .track_focus(&inspector.search.read(cx).focus_handle(cx))
            .trigger_with(move |open, _, _| {
                ui::control("content-font", format!("Font · {title}"), c)
                    .without_pressed_fill()
                    .debug_selector(|| "content-font".into())
                    .w_full()
                    .h(px(30.))
                    .px(px(8.))
                    .text_size(px(12.))
                    .gap(px(7.))
                    .justify_between()
                    .aria_expanded(open)
                    .surface(if open { c.hover } else { c.bg }, Some(c.line))
                    .child(div().min_w_0().truncate().child(title))
                    .child(icon("chevron-down", 14.).text_color(c.muted))
                    .into_any_element()
            })
            .on_open_change(move |open, w, cx| {
                let _ = editor.update(cx, |editor, cx| editor.set_font_picker_open(*open, w, cx));
            })
            .when(inspector.picker_open, |picker| {
                let catalog = self.font_catalog(draft, cx);
                picker.content(move |_, _, _| catalog)
            })
    }

    fn font_catalog(&self, draft: &TextDraft, cx: &Context<Self>) -> impl IntoElement + use<> {
        let c = self.colors();
        let state = &draft.inspector;
        let query = state.search.read(cx).value().to_lowercase();
        let matches = |name: &str| {
            query
                .split_whitespace()
                .all(|word| name.to_lowercase().contains(word))
        };
        let group_label = |label: &'static str| {
            div()
                .px(px(8.))
                .py(px(4.))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.muted)
                .child(label)
        };
        let button = |group: &'static str, index: usize, title: String, choice: FontChoice| {
            panel_control(
                (group, index),
                title.clone(),
                false,
                c,
                cx,
                move |s, w, cx| s.choose_font(choice.clone(), w, cx),
            )
            .debug_selector(move || format!("{group}-{index}"))
            .w_full()
            .surface(c.bg, None)
            .child(div().min_w_0().truncate().child(title))
        };
        let base = [
            FontFamily::Helvetica,
            FontFamily::Times,
            FontFamily::Courier,
        ];
        let page_fonts = state.page_fonts.as_deref().unwrap_or_default();
        let installed = self.content.fonts.as_deref().unwrap_or_default();
        let mut items = col().id("font-options").max_h(px(232.)).overflow_y_scroll();
        if matches("Original font") {
            items = items.child(button(
                "font-original",
                0,
                "Original font".into(),
                FontChoice::Original,
            ));
        }
        let add_base = base.iter().any(|family| matches(family.label()));
        if add_base {
            items = items.child(group_label("Standard")).children(
                base.into_iter()
                    .enumerate()
                    .filter(|(_, family)| matches(family.label()))
                    .map(|(i, family)| {
                        button(
                            "font-standard",
                            i,
                            family.label().into(),
                            FontChoice::Standard(family),
                        )
                    }),
            );
        }
        let add_page = page_fonts.iter().any(|(_, face)| matches(face));
        if add_page {
            items = items.child(group_label("Document")).children(
                page_fonts
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, face))| matches(face))
                    .map(|(i, (name, face))| {
                        button(
                            "font-embedded",
                            i,
                            face.clone(),
                            FontChoice::Resource(name.clone()),
                        )
                    }),
            );
        }
        let add_local = installed
            .iter()
            .any(|font| matches(&font.face) || matches(&font.family));
        if add_local {
            items = items
                .child(group_label("Installed and embeddable"))
                .children(
                    installed
                        .iter()
                        .enumerate()
                        .filter(|(_, font)| matches(&font.face) || matches(&font.family))
                        .map(|(i, font)| {
                            button(
                                "font-installed",
                                i,
                                font.face.clone(),
                                FontChoice::Installed(font.clone()),
                            )
                        }),
                );
        }
        let loading = state.scanning_page || self.content.fonts.is_none();
        if loading {
            items = items.child(group_label("Finding fonts…"));
        } else if !query.is_empty()
            && !matches("Original font")
            && !add_base
            && !add_page
            && !add_local
        {
            items = items.child(group_label("No matching fonts"));
        }
        col()
            .id("font-catalog")
            .debug_selector(|| "font-catalog".into())
            .w(px(224.))
            .squircle_frame(ui::surface::CONTROL, c.bg, c.line)
            .shadow_lg()
            .child(ui::field(&state.search, false, |input| {
                input.aria_label("Search fonts")
            }))
            .child(items)
    }
}

fn layout_option(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    change: FormatChange,
    c: Colors,
    cx: &Context<Editor>,
) -> ui::Control {
    checkbox(id, label, enabled, c, cx, move |s, w, cx| {
        s.change_format(change.clone(), None, w, cx);
    })
}

#[cfg(test)]
mod tests {
    use super::{
        FontChoice, color_number, hex_color, plain_range, realign, set_typeface, update_ranges,
    };
    use baya_pdf_engine::{BlockStyle, FontFamily, RangeStyle};

    use super::{Draft, FormatChange};
    use crate::{Command, Editor, Preferences, Root, Tool};
    use baya_pdf_engine::{AddedText, Edit};
    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, point, px, size};

    fn formatting_view(
        cx: &mut TestAppContext,
        obstacle: bool,
    ) -> (Entity<Editor>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1000.), px(740.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            w.activate_window();
            editor.update(cx, |e, cx| {
                let bytes = e.session.create_blank(500., 600., 1).unwrap();
                let id = e.session.open_new("Formatting.pdf", bytes).unwrap();
                e.session
                    .apply(
                        id,
                        Edit::AddText {
                            page: 0,
                            text: AddedText {
                                rect: [40., 450., 390., 500.],
                                text: "ALPHA BRAVO".into(),
                                size: 14.,
                                ..Default::default()
                            },
                        },
                    )
                    .unwrap();
                if obstacle {
                    e.session
                        .apply(
                            id,
                            Edit::AddField {
                                page: 0,
                                rect: [170., 430., 220., 495.],
                                kind: baya_pdf_engine::NewField::Text { multiline: false },
                                name: Some("Obstacle".into()),
                            },
                        )
                        .unwrap();
                }
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::EditText), w, cx);
                e.prepare_content_targets(cx);
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let doc = e.doc().unwrap();
                let page = doc.info.pages[0].clone();
                let block = doc.text_blocks(0).into_iter().next().unwrap();
                e.make_draft(Some(0), block, &page, w, cx);
            });
            w.draw(cx).clear(cx);
        });
        (editor, view)
    }

    fn count_ink(editor: &Editor) -> usize {
        use baya_pdf_engine::render::{PageRenderer, RenderRequest};
        let doc = editor.doc().unwrap();
        let mut renderer = PageRenderer::new(
            doc.display.clone(),
            editor.session.render_config(doc.id).unwrap(),
        );
        renderer
            .render(RenderRequest {
                scale: 2.,
                ..Default::default()
            })
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[1] < 180 && px[2] < 180)
            .count()
    }

    #[gpui::test]
    fn text_formatting_commits_in_order_and_undo_keeps_the_selection(cx: &mut TestAppContext) {
        let (editor, mut view) = formatting_view(cx, false);
        let depth = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                    panic!("Formatting inspector missing")
                };
                let depth = e.doc().unwrap().undo_depth();
                draft.input.update(cx, |input, cx| {
                    input.set_selected_range_with_direction(0..5, false, cx)
                });
                e.change_format(FormatChange::Underline, None, w, cx);
                e.change_format(FormatChange::Color([0.8, 0., 0.]), None, w, cx);
                depth
            })
        });
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Formatting inspector closed")
            };
            assert_eq!(draft.input.read(cx).selected_range(), 0..5);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
            assert_eq!(draft.style.ranges[0].underline, Some(true));
            assert_eq!(draft.style.ranges[0].color, Some([0.8, 0., 0.]));
        });
        view.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        });
        let underlined = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                    panic!("Undo closed the inspector")
                };
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
                assert_eq!(draft.style.ranges[0].underline, Some(true));
                assert_eq!(draft.style.ranges[0].color, None);
                e.dispatch(Command::Redo, w, cx);
                let ink = count_ink(e);
                e.change_format(FormatChange::Underline, None, w, cx);
                ink
            })
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 3);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Formatting inspector closed")
            };
            assert_eq!(draft.style.ranges[0].underline, Some(false));
            assert_eq!(draft.style.ranges[0].color, Some([0.8, 0., 0.]));
            assert!(
                count_ink(e) < underlined,
                "the PDF underline stroke was removed"
            );
        });
    }

    #[gpui::test]
    fn font_picker_overlays_the_inspector_and_preserves_shortcuts(cx: &mut TestAppContext) {
        let (editor, mut view) = formatting_view(cx, false);
        let trigger = view.debug_bounds("content-font").unwrap();
        let formatting = view
            .debug_bounds("text-size-and-color")
            .expect("Formatting controls");
        view.simulate_click(trigger.center(), Default::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        let popup = view.debug_bounds("font-catalog").expect("Font popup");
        assert!(popup.top() >= trigger.bottom());
        assert_eq!(popup.right(), trigger.right());
        assert_eq!(view.debug_bounds("text-size-and-color"), Some(formatting));

        view.simulate_keystrokes("t i m e s");
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tool, Tool::EditText);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Missing text draft");
            };
            let search = draft.inspector.search.read(cx);
            assert!(search.has_selection_focus(w, cx));
            assert_eq!(search.value().as_str(), "times");
        });

        view.simulate_keystrokes("escape");
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("font-catalog").is_none());
        view.update(|_, cx| {
            let Some(Draft::Text(draft)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Escape canceled the text draft");
            };
            assert!(!draft.inspector.picker_open);
        });

        view.simulate_click(trigger.center(), Default::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("font-catalog").is_some());
        view.simulate_click(
            point(trigger.center().x, trigger.top() - px(3.)),
            Default::default(),
        );
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("font-catalog").is_none());

        view.simulate_click(trigger.center(), Default::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("font-standard-0").is_none());
        let times = view.debug_bounds("font-standard-1").expect("Times option");
        view.simulate_click(times.center(), Default::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("font-catalog").is_none());
        view.update(|w, cx| {
            let e = editor.read(cx);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Choosing a font closed the text draft");
            };
            assert_eq!(
                draft.style.family.map(|family| family.0),
                Some(FontFamily::Times)
            );
            let canvas = e.focus.clone();
            w.focus(&canvas, cx);
            w.draw(cx).clear(cx);
        });

        view.simulate_keystrokes("h");
        view.update(|_, cx| assert_eq!(editor.read(cx).tool, Tool::Pan));
    }

    #[gpui::test]
    fn typing_a_format_value_creates_one_history_step_on_return(cx: &mut TestAppContext) {
        let (editor, mut view) = formatting_view(cx, false);
        let depth = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                    panic!("Missing paragraph")
                };
                let size = draft.inspector.size.clone();
                size.update(cx, |value, cx| {
                    value.focus(w, cx);
                    value.replace_all("1", w, cx);
                    value.replace_all("18", w, cx);
                });
                e.doc().unwrap().undo_depth()
            })
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.run_until_parked();
        view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth));
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            assert_eq!(e.doc().unwrap().text_blocks(0)[0].size, 18.);
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn overlapping_formatting_waits_for_explicit_apply(cx: &mut TestAppContext) {
        let (editor, mut view) = formatting_view(cx, true);
        let depth = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let depth = e.doc().unwrap().undo_depth();
                e.change_format(FormatChange::Size(42.), None, w, cx);
                e.dispatch(Command::Mode(Tool::Pan), w, cx);
                depth
            })
        });
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Blocked draft vanished")
            };
            assert_eq!(e.tool, Tool::EditText);
            assert!(e.toast.is_none());
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
            assert!(e.text_overlaps(draft), "{:?}", draft.preview.error);
        });
        assert!(view.debug_bounds("apply-content-draft").is_none());
        let apply = view
            .debug_bounds("apply-overlapping-text-draft")
            .expect("Apply with overlap");
        assert_eq!(apply.size.height, px(32.));
        view.simulate_click(apply.center(), Default::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            assert!(matches!(e.content.draft, Some(Draft::Text(_))));
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn overlapping_text_drag_waits_for_confirmation_and_keeps_the_selection(
        cx: &mut TestAppContext,
    ) {
        use gpui::{MouseButton, point};

        let (editor, mut view) = formatting_view(cx, true);
        let (start, end, depth) = view.update(|w, cx| {
            editor.update(cx, |e, cx| e.set_text_mode(super::TextMode::Drag, w, cx));
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Missing text selection");
            };
            let [x, y] = draft.area.center;
            let start =
                e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale));
            let end = start + point(px(135. * e.scale), px(0.));
            (start, end, e.doc().unwrap().undo_depth())
        });
        let modifiers = Default::default();
        view.simulate_mouse_down(start, MouseButton::Left, modifiers);
        view.simulate_mouse_move(end, MouseButton::Left, modifiers);
        view.simulate_mouse_up(end, MouseButton::Left, modifiers);
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth);
        });
        let apply = view.debug_bounds("apply-overlapping-text-draft").unwrap();
        assert_eq!(apply.size.height, px(32.));
        assert!(view.debug_bounds("apply-content-draft").is_none());
        assert!(view.debug_bounds("cancel-content-draft").is_none());
        view.simulate_click(apply.center(), modifiers);
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            assert!(e.clean_text_format(cx));
        });
    }

    #[test]
    fn formats_only_the_selection_and_keeps_disjoint_properties() {
        let mut spans = vec![RangeStyle {
            size: Some(18.),
            ..plain_range(0..4)
        }];
        update_ranges(&mut spans, 2..7, |style| style.underline = Some(true));
        assert_eq!(
            spans
                .iter()
                .map(|style| (style.range.clone(), style.size, style.underline))
                .collect::<Vec<_>>(),
            vec![
                (0..2, Some(18.), None),
                (2..4, Some(18.), Some(true)),
                (4..7, None, Some(true))
            ]
        );
        update_ranges(&mut spans, 2..7, |style| style.underline = None);
        assert_eq!(
            spans,
            vec![RangeStyle {
                size: Some(18.),
                ..plain_range(0..4)
            }]
        );
    }

    #[test]
    fn edits_rebase_multibyte_styles_and_leave_untouched_words_intact() {
        let mut spans = vec![RangeStyle {
            size: Some(18.),
            ..plain_range(2..7)
        }];
        let first = "a café tail";
        let second = "a Xcafé tail";
        realign(&mut spans, first, second);
        assert_eq!(spans[0].range, 3..8);
        realign(&mut spans, second, "a X猫é tail");
        assert_eq!(spans[0].range, 3..8);
        let mut spans = vec![RangeStyle {
            underline: Some(true),
            ..plain_range(1..5)
        }];
        realign(&mut spans, "a猫b", "a猫!b");
        assert_eq!(spans[0].range, 1..6);
    }

    #[test]
    fn an_original_font_selection_can_carve_out_a_global_override() {
        let mut style = BlockStyle {
            resource: Some("F3".into()),
            ..Default::default()
        };
        set_typeface(
            &mut style,
            4..7,
            9,
            (FontFamily::Helvetica, false, false),
            FontChoice::Original,
            (false, false),
        );
        assert_eq!(style.resource, None);
        assert_eq!(
            style
                .ranges
                .iter()
                .map(|s| (s.range.clone(), s.resource.as_deref()))
                .collect::<Vec<_>>(),
            vec![(0..4, Some("F3")), (7..9, Some("F3"))],
        );
        assert_eq!(color_number(hex_color("#369").unwrap()), 0x336699);
        assert_eq!(color_number(hex_color(" 14AE52 ").unwrap()), 0x14ae52);
        assert_eq!(hex_color("#FFFF"), None);
    }
}
