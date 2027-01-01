mod font_catalog;
mod format;
mod panel;
mod picker;
use super::ranges::{compact, update_ranges};
use super::*;
use crate::color::{color_channels, color_number, hex_color, hex_value};
use crate::ui::{
    NumberControl,
    inspector::{checkbox, hex_prefix, palette_swatch, panel_control},
};
use font_catalog::{FontChoice, Row};
use gpui_base::Popover;
use gpui_component::{Sizable as _, Size};
use skaf_pdf_engine::text_fonts;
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
    open_panel: InspectorPanel,
    picker_width: std::rc::Rc<std::cell::Cell<Pixels>>,
    page_catalog: PageCatalog,
    face_load: FaceLoad,
    hex_error: bool,
    size_error: bool,
    pending: VecDeque<(FormatChange, Range<usize>, bool)>,
    _selection: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InspectorPanel {
    Closed,
    FontPicker,
    Colors,
}

type PageFonts = Vec<(String, String)>;

enum PageCatalog {
    Unrequested,
    Scanning(PageFonts),
    Ready(PageFonts),
}

impl PageCatalog {
    fn fonts(&self) -> &[(String, String)] {
        match self {
            Self::Unrequested => &[],
            Self::Scanning(fonts) | Self::Ready(fonts) => fonts,
        }
    }

    fn scanning(&self) -> bool {
        matches!(self, Self::Scanning(_))
    }

    fn add_resource(&mut self, resource: (String, String)) {
        match self {
            Self::Unrequested => *self = Self::Ready(vec![resource]),
            Self::Scanning(fonts) | Self::Ready(fonts) => fonts.push(resource),
        }
    }
}

enum FaceLoad {
    Idle,
    Loading { draft: gpui::EntityId },
    Failed(String),
}

impl FaceLoad {
    fn loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    fn error(&self) -> Option<&String> {
        match self {
            Self::Failed(error) => Some(error),
            _ => None,
        }
    }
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
        open_panel: InspectorPanel::Closed,
        picker_width: Default::default(),
        page_catalog: PageCatalog::Unrequested,
        face_load: FaceLoad::Idle,
        hex_error: false,
        size_error: false,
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
    // Installed fonts are loaded asynchronously and returned as resources.
    let (face, selected) = match update {
        FontChoice::Original => (None, None),
        FontChoice::Standard(new) => (Some((new, weight.0, weight.1)), None),
        FontChoice::Resource(name) => (None, Some(name)),
        FontChoice::Installed(_) => return,
    };
    let set = |family: &mut Option<(FontFamily, bool, bool)>, resource: &mut Option<String>| {
        *family = face;
        resource.clone_from(&selected);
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

#[cfg(test)]
mod tests;
