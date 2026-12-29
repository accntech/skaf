//! Word's font, highlight and paragraph colors share a toolbar gesture and one active palette.
use super::*;
use ::ui::{surface::SurfaceExt as _, theme::contrast_ratio};
use gpui_component::{Sizable as _, popover::Popover};
use serde_json::json;
use skaf_docs::doc::{
    THEME_COLORS,
    props::{Highlight, Rgb, TextColor},
    resolve::{ResolvedChar, ResolvedPara},
    wordart::{GradStop, TextFill},
};

const PALETTE_WIDTH: Pixels = px(260.);
const CHIP: Pixels = px(21.);
const RADIUS: Pixels = px(5.);
const COLOR_ICON_SIZE: f32 = 15.;

pub(super) const STANDARD: [(&str, u32); 10] = [
    ("Dark red", 0xc00000),
    ("Red", 0xff0000),
    ("Orange", 0xffc000),
    ("Yellow", 0xffff00),
    ("Light green", 0x92d050),
    ("Green", 0x00b050),
    ("Light blue", 0x00b0f0),
    ("Blue", 0x0070c0),
    ("Dark blue", 0x002060),
    ("Purple", 0x7030a0),
];

pub(super) fn unpack(value: u32) -> Rgb {
    let [_, r, g, b] = value.to_be_bytes();
    Rgb(r, g, b)
}

pub(super) fn ink(Rgb(r, g, b): Rgb) -> Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

pub(super) fn palette_heading(label: &'static str, c: Colors) -> Div {
    div()
        .px(px(4.))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.))
        .text_color(c.muted)
        .child(label)
}

pub(super) fn theme_name(index: usize) -> String {
    match index {
        0 => "Background 1".into(),
        1 => "Text 1".into(),
        2 => "Background 2".into(),
        3 => "Text 2".into(),
        _ => format!("Accent {}", index - 3),
    }
}

// The theme stores dark before light. Word presents the background first.
pub(super) fn theme_row(theme: &[Rgb], row: usize) -> [Rgb; 10] {
    [1, 0, 3, 2, 4, 5, 6, 7, 8, 9].map(|index| {
        let base = theme.get(index).copied().unwrap_or(THEME_COLORS[index]);
        if row == 0 {
            return base;
        }
        base.with_lum(|l| {
            let steps = if l >= 0.98 {
                [-5., -15., -25., -35., -50.]
            } else if l <= 0.02 {
                [50., 35., 25., 15., 5.]
            } else if l > 0.8 {
                [-10., -25., -50., -75., -90.]
            } else if l < 0.2 {
                [90., 75., 50., 25., 10.]
            } else {
                [80., 60., 40., -25., -50.]
            };
            let amount = steps[row - 1] / 100.;
            l + amount * if amount > 0. { 1. - l } else { l }
        })
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Automatic,
    Solid(Rgb),
    Gradient {
        base: Rgb,
        start: Rgb,
        end: Rgb,
        angle: f32,
    },
}

impl Choice {
    fn preview(self, c: Colors) -> Background {
        match self {
            Self::Automatic => c.fg.into(),
            Self::Solid(rgb) => ink(rgb).into(),
            Self::Gradient {
                start: a,
                end: b,
                angle,
                ..
            } => linear_gradient(
                (angle + 90.) % 360.,
                linear_color_stop(ink(a), 0.),
                linear_color_stop(ink(b), 1.),
            ),
        }
    }

    fn params(self) -> serde_json::Value {
        match self {
            Self::Automatic => json!({"color":"auto"}),
            Self::Solid(color) => json!({"color":color.hex()}),
            Self::Gradient {
                base,
                start: a,
                end: b,
                angle,
            } => {
                let stop = |pos, color| GradStop::new(pos, color, 0.);
                let fill = TextFill::Gradient {
                    stops: vec![stop(0., a), stop(100., b)],
                    angle,
                };
                json!({"color":base.hex(),"fill":fill})
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColorTool {
    Font { panel: bool },
    Highlighter { panel: bool },
    Shading { panel: bool },
}

struct Picker {
    tool: ColorTool,
    dragging: bool,
    focus: FocusHandle,
    page: Page,
}

enum Page {
    Palette,
    Highlights,
    Custom(Entity<InputState>),
    Gradients,
}

pub(super) struct State {
    last: Choice,
    last_shading: Option<Rgb>,
    highlight: Highlight,
    highlight_contrast: bool,
    contrast: bool,
    hold: Option<Task<()>>,
    picker: Option<Picker>,
}

impl State {
    pub(super) fn open_tool(&self) -> Option<ColorTool> {
        self.picker.as_ref().map(|picker| picker.tool)
    }

    fn shading_open(&self) -> bool {
        matches!(self.open_tool(), Some(ColorTool::Shading { .. }))
    }

    pub(super) fn dismiss(&mut self) {
        self.hold = None;
        self.picker = None;
    }

    fn allows(&self, color: Rgb, background: Rgb) -> bool {
        !self.contrast || contrast_ratio(ink(color), ink(background)) >= 4.5
    }

    fn can_reapply(&self, background: Rgb) -> bool {
        match self.last {
            Choice::Automatic => true,
            Choice::Solid(color) => self.allows(color, background),
            Choice::Gradient { .. } => !self.contrast,
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            last: Choice::Solid(unpack(0xff0000)),
            last_shading: Some(unpack(0xd9d9d9)),
            highlight: Highlight::Yellow,
            highlight_contrast: false,
            contrast: false,
            hold: None,
            picker: None,
        }
    }
}

pub(in crate::word) trait WordFontColorExt: crate::Host {
    fn show_menu_color_picker(
        &mut self,
        id: WordId,
        tool: ColorTool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_color_picker(id, tool, cx);
        // More is already open, so the popover won't move focus on its own.
        if self.active_word() == Some(id)
            && let Some(picker) = self.word().and_then(|tab| tab.font_color.picker.as_ref())
        {
            w.focus(&picker.focus, cx);
        }
    }
}
impl<T: crate::Host> WordFontColorExt for T {}

trait WordFontColorLocal: crate::Host {
    fn show_color_picker(&mut self, id: WordId, tool: ColorTool, cx: &mut Context<Self>) {
        if self.active_word() == Some(id)
            && let Some(tab) = self.word_mut()
            && !tab.storage.read_only()
            && tab.font_color.open_tool() != Some(tool)
        {
            tab.font_color.hold = None;
            tab.font_color.picker = Some(Picker {
                tool,
                dragging: false,
                focus: cx.focus_handle(),
                page: match tool {
                    ColorTool::Font { .. } | ColorTool::Shading { .. } => Page::Palette,
                    ColorTool::Highlighter { .. } => Page::Highlights,
                },
            });
            cx.notify();
        }
    }

    fn choose_color(&mut self, id: WordId, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if self.word().is_some_and(|tab| tab.font_color.shading_open()) {
            let color = match choice {
                Choice::Automatic => None,
                Choice::Solid(rgb) => Some(rgb),
                Choice::Gradient { .. } => return,
            };
            self.choose_shading(id, color, w, cx);
            return;
        }
        if self.active_word() == Some(id)
            && let Some(tab) = self.word_mut()
            && !tab.storage.read_only()
        {
            tab.font_color.dismiss();
            tab.font_color.last = choice;
            self.run_word("format.fontColor", choice.params(), w, cx);
        }
    }

    fn choose_shading(
        &mut self,
        id: WordId,
        color: Option<Rgb>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_word() == Some(id)
            && let Some(tab) = self.word_mut()
            && !tab.storage.read_only()
        {
            tab.font_color.dismiss();
            tab.font_color.last_shading = color;
            // Even a partial text selection should shade the containing paragraph.
            self.run_word(
                "para.shading",
                json!({"paragraph": true, "color": color.map(|rgb| rgb.hex())}),
                w,
                cx,
            );
        }
    }

    fn choose_highlight(
        &mut self,
        id: WordId,
        color: Highlight,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_word() == Some(id)
            && let Some(tab) = self.word_mut()
            && !tab.storage.read_only()
        {
            tab.font_color.dismiss();
            tab.font_color.highlight = color;
            self.run_word("format.highlight", json!({"color": color.ooxml()}), w, cx);
        }
    }

    fn custom_color(
        &mut self,
        id: WordId,
        color: Rgb,
        background: Rgb,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_word() != Some(id) {
            return;
        }
        let input = cx.new(|cx| InputState::new(w, cx).default_value(format!("#{}", color.hex())));
        input.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
        cx.subscribe_in(&input, w, move |editor, input, event, w, cx| {
            let Some(tab) = editor.word() else {
                return;
            };
            let page = tab.font_color.picker.as_ref().map(|p| &p.page);
            if editor.active_word() != Some(id)
                || !matches!(page, Some(Page::Custom(field)) if field == input)
            {
                return;
            }
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(color) = custom_value(input, cx)
                && (tab.font_color.shading_open() || tab.font_color.allows(color, background))
            {
                editor.choose_color(id, Choice::Solid(color), w, cx);
            }
            cx.notify();
        })
        .detach();
        if let Some(picker) = self
            .word_mut()
            .and_then(|tab| tab.font_color.picker.as_mut())
        {
            picker.page = Page::Custom(input);
            cx.notify();
        }
    }
}
impl<T: crate::Host> WordFontColorLocal for T {}

pub(super) fn custom_value(input: &Entity<InputState>, cx: &App) -> Option<Rgb> {
    color::parse_hex(&input.read(cx).value()).map(unpack)
}

impl<Editor: crate::Host> Palette<'_, '_, Editor> {
    pub(super) fn button(self, kind: ColorTool) -> Div {
        let Self {
            id,
            tab,
            background,
            c,
            cx,
            ..
        } = self;
        let enabled = !tab.storage.read_only();
        let last = tab.font_color.last;
        let shading = tab.font_color.last_shading;
        let highlight = tab.font_color.highlight;
        let (key, label, picker_key, picker_label, tip, can_apply, preview) = match kind {
            ColorTool::Font { panel } => (
                if panel {
                    "word-format-color"
                } else {
                    "word-color"
                },
                "Font color",
                if panel {
                    "word-format-color-picker"
                } else {
                    "word-color-picker"
                },
                "Choose font color",
                "Apply font color · Hold or right-click for colors",
                tab.font_color.can_reapply(background),
                last.preview(c),
            ),
            ColorTool::Shading { panel } => (
                if panel {
                    "word-format-shading"
                } else {
                    "word-shading"
                },
                "Paragraph shading",
                if panel {
                    "word-format-shading-corner"
                } else {
                    "word-shading-corner"
                },
                "Choose paragraph shading",
                "Apply paragraph shading · Hold or right-click for colors",
                true,
                shading.map(ink).unwrap_or(rgba(0)).into(),
            ),
            ColorTool::Highlighter { panel } => (
                if panel {
                    "word-format-highlight"
                } else {
                    "word-highlight"
                },
                "Text highlight color",
                if panel {
                    "word-format-highlight-picker"
                } else {
                    "word-highlight-picker"
                },
                "Choose highlight color",
                "Apply highlight · Hold or right-click for colors",
                self.allows_highlight(highlight),
                highlight.rgb().map(ink).unwrap_or(rgba(0)).into(),
            ),
        };
        let right_click = move |editor: &mut Editor,
                                _: &MouseDownEvent,
                                _: &mut Window,
                                cx: &mut Context<Editor>| {
            cx.stop_propagation();
            editor.show_color_picker(id, kind, cx);
        };
        let main = ::ui::action_button(
            key,
            label,
            cx.listener(move |editor, _, w, cx| {
                // A long press also produces a click when released over the tool.
                if editor
                    .word()
                    .is_some_and(|tab| tab.font_color.picker.is_none())
                {
                    match kind {
                        ColorTool::Font { .. } => editor.choose_color(id, last, w, cx),
                        ColorTool::Highlighter { .. } => {
                            editor.choose_highlight(id, highlight, w, cx)
                        }
                        ColorTool::Shading { .. } => editor.choose_shading(id, shading, w, cx),
                    }
                }
            }),
        )
        .enabled(enabled && can_apply)
        .when(enabled, |b| {
            // Reapply can be disabled while the palette is still available.
            b.capture_any_mouse_down(cx.listener(move |editor, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left
                    && let Some(tab) = editor.words_mut().tabs.get_mut(&id)
                {
                    tab.font_color.hold = Some(crate::ui::flyout::after_hold(cx, move |e, cx| {
                        e.show_color_picker(id, kind, cx);
                        if matches!(kind, ColorTool::Shading { .. })
                            && let Some(picker) = e
                                .words_mut()
                                .tabs
                                .get_mut(&id)
                                .and_then(|t| t.font_color.picker.as_mut())
                            && picker.tool == kind
                        {
                            picker.dragging = true;
                        }
                    }));
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(right_click))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |editor, _, _, _| {
                    if let Some(tab) = editor.words_mut().tabs.get_mut(&id) {
                        tab.font_color.hold = None;
                        if let Some(picker) = &mut tab.font_color.picker {
                            picker.dragging = false;
                        }
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |editor, _, w, cx| {
                    // A canceled press has no click to return focus to the document.
                    if editor.active_word() == Some(id)
                        && let Some(tab) = editor.word_mut()
                        && tab.font_color.hold.take().is_some()
                    {
                        w.focus(editor.focus(), cx);
                    }
                }),
            )
            .on_action(cx.listener(
                move |editor, _: &gpui_component::menu::ShowContextMenu, _, cx| {
                    editor.show_color_picker(id, kind, cx);
                },
            ))
        })
        .when(tab.font_color.picker.is_none(), |b| b.tip(tip))
        .size(px(32.))
        .child(
            col()
                .items_center()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .child(match kind {
                    ColorTool::Font { .. } => div()
                        .line_height(px(COLOR_ICON_SIZE))
                        .child("A")
                        .into_any_element(),
                    ColorTool::Highlighter { .. } => {
                        icon("highlighter", COLOR_ICON_SIZE).into_any_element()
                    }
                    // Center the bucket with the paragraph icons without moving its swatch.
                    ColorTool::Shading { .. } => icon("paragraph-shading", COLOR_ICON_SIZE)
                        .mt(px(::ui::TOOL_ICON_SIZE - COLOR_ICON_SIZE))
                        .top(px(1.5))
                        .into_any_element(),
                })
                .child(div().my(px(1.)).w(px(14.)).h(px(3.)).squircle_frame(
                    px(1.),
                    preview,
                    rgba(0x80808055),
                )),
        );
        let tool = div().relative().flex_none().child(main);
        if !enabled {
            return tool;
        }
        // The corner remains focusable even when contrast rules disable reapply.
        let corner = crate::ui::flyout::corner_button(
            ::ui::Button::new(picker_key, picker_label),
            picker_label,
        )
        .on_mouse_down(MouseButton::Right, cx.listener(right_click));
        tool.child(
            div()
                .absolute()
                .right_0()
                .bottom_0()
                .occlude()
                .child(self.popover(kind, corner)),
        )
    }

    pub(super) fn panel_swatch(self, kind: ColorTool) -> AnyElement {
        let Self {
            tab,
            character,
            shading,
            c,
            ..
        } = self;
        let enabled = !tab.storage.read_only();
        let (picker_key, name, state, swatch) = match kind {
            ColorTool::Font { .. } => {
                let (state, chip) = if self.has_fill() {
                    let bg = match character
                        .text_effects
                        .as_ref()
                        .and_then(|fx| fx.fill.as_ref())
                    {
                        Some(TextFill::Gradient { stops, angle }) if stops.len() >= 2 => {
                            linear_gradient(
                                (*angle + 90.) % 360.,
                                linear_color_stop(ink(stops[0].ink.color), 0.),
                                linear_color_stop(ink(stops[stops.len() - 1].ink.color), 1.),
                            )
                        }
                        _ => c.fg.into(),
                    };
                    (
                        "Gradient".to_string(),
                        div()
                            .size(px(14.))
                            .flex_none()
                            .squircle_frame(px(4.), bg, c.line),
                    )
                } else if let TextColor(Some(color)) = character.color {
                    (
                        color_state_name(color),
                        div()
                            .size(px(14.))
                            .flex_none()
                            .squircle_frame(px(4.), ink(color), c.line),
                    )
                } else {
                    (
                        "Auto".to_string(),
                        div().size(px(14.)).flex_none().squircle_frame(
                            px(4.),
                            rgb(0x141416),
                            c.muted.alpha(0.6),
                        ),
                    )
                };
                ("word-format-color-picker", "Text", state, chip)
            }
            ColorTool::Highlighter { .. } => {
                let (state, chip) = match character.highlight {
                    Some(color) => (
                        highlight_state_name(color),
                        div()
                            .size(px(14.))
                            .flex_none()
                            .squircle_frame(px(4.), ink(color), c.line),
                    ),
                    None => ("None".to_string(), none_swatch(c)),
                };
                ("word-format-highlight-picker", "Highlight", state, chip)
            }
            ColorTool::Shading { .. } => {
                let (state, chip) = match shading {
                    Some(color) => (
                        color_state_name(color),
                        div()
                            .size(px(14.))
                            .flex_none()
                            .squircle_frame(px(4.), ink(color), c.line),
                    ),
                    None => ("None".to_string(), none_swatch(c)),
                };
                ("word-format-shading-corner", "Shading", state, chip)
            }
        };
        let label = format!("{name}, {state}");
        let trigger = ::ui::Button::new(picker_key, label)
            .debug_selector(move || picker_key.into())
            .outline()
            .enabled(enabled)
            .reveal_on_focus(&tab.inspector_scroll)
            .w_full()
            .h(px(36.))
            .px(px(8.))
            .gap(px(7.))
            .justify_between()
            .child(
                row().flex_1().min_w_0().gap(px(7.)).child(swatch).child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(14.))
                                .child(name),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(10.5))
                                .line_height(px(12.))
                                .text_color(c.muted)
                                .child(state),
                        ),
                ),
            )
            .child(icon("chevron-down", 12.).text_color(c.muted));
        if !enabled {
            return trigger.into_any_element();
        }
        div()
            .flex_1()
            .min_w_0()
            .child(self.popover(kind, trigger))
            .into_any_element()
    }

    fn popover(self, kind: ColorTool, trigger: ::ui::Button) -> Popover {
        let key = match kind {
            ColorTool::Font { panel: false } => "word-color-menu",
            ColorTool::Font { panel: true } => "word-format-color-menu",
            ColorTool::Highlighter { panel: false } => "word-highlight-menu",
            ColorTool::Highlighter { panel: true } => "word-format-highlight-menu",
            ColorTool::Shading { panel: false } => "word-shading-menu",
            ColorTool::Shading { panel: true } => "word-format-shading-menu",
        };
        let popup = Popover::new((key, self.id.0))
            .trigger(trigger)
            .p(px(12.))
            .rounded(px(14.));
        self.with_palette(kind, popup, PaletteViewport)
    }

    pub(super) fn in_menu(
        self,
        kind: ColorTool,
        popup: Popover,
        back: ::ui::Button,
        w: &Window,
    ) -> Popover {
        let inset = (toolbar::MORE_WIDTH - PALETTE_WIDTH) * 0.5;
        // Custom colors and gradients already have their own back button.
        let back = self
            .tab
            .font_color
            .picker
            .as_ref()
            .filter(|picker| matches!(picker.page, Page::Palette | Page::Highlights))
            .map(|_| back);
        let header = if back.is_some() {
            toolbar::BACK_HEIGHT
        } else {
            px(0.)
        };
        self.with_palette(kind, popup.appearance(false), |pages| {
            let body = pages
                .max_h((toolbar::more_height(w) - inset * 2. - header).max(px(24.)))
                .overflow_y_scroll();
            toolbar::picker_panel(body, inset, back, self.cx)
        })
    }

    fn with_palette<E: IntoElement>(
        self,
        kind: ColorTool,
        popup: Popover,
        viewport: impl FnOnce(Stateful<Div>) -> E,
    ) -> Popover {
        let Self { id, tab, cx, .. } = self;
        let picker = tab
            .font_color
            .picker
            .as_ref()
            .filter(|_| tab.font_color.open_tool() == Some(kind));
        popup
            .open(picker.is_some())
            .on_open_change(cx.listener(move |editor, open: &bool, w, cx| {
                if *open {
                    editor.show_color_picker(id, kind, cx);
                } else if editor.active_word() == Some(id)
                    && let Some(tab) = editor.word_mut()
                    && tab.font_color.open_tool() == Some(kind)
                {
                    tab.font_color.dismiss();
                    w.focus(editor.focus(), cx);
                    cx.notify();
                }
            }))
            .when_some(picker, |menu, picker| {
                menu.track_focus(&picker.focus).child(viewport(
                    div()
                        .id("word-color-pages")
                        .track_focus(&picker.focus)
                        .child(self.render(&picker.page)),
                ))
            })
    }
}

#[derive(IntoElement)]
struct PaletteViewport(Stateful<Div>);

impl RenderOnce for PaletteViewport {
    fn render(self, w: &mut Window, _: &mut App) -> impl IntoElement {
        self.0
            .max_h((w.viewport_size().height - px(44.)).max(px(80.)))
            .overflow_y_scroll()
    }
}

impl<Editor: crate::Host> Clone for Palette<'_, '_, Editor> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<Editor: crate::Host> Copy for Palette<'_, '_, Editor> {}
pub(super) struct Palette<'a, 'b, Editor: crate::Host> {
    pub id: WordId,
    pub tab: &'a WordTab,
    character: &'a ResolvedChar,
    background: Rgb,
    shading: Option<Rgb>,
    c: Colors,
    pub cx: &'a Context<'b, Editor>,
}

impl<'a, 'b, Editor: crate::Host> Palette<'a, 'b, Editor> {
    pub(super) fn new(
        id: WordId,
        tab: &'a WordTab,
        character: &'a ResolvedChar,
        paragraph: &ResolvedPara,
        c: Colors,
        cx: &'a Context<'b, Editor>,
    ) -> Self {
        let shading = paragraph.shading;
        let background = character
            .highlight
            .or(character.shading)
            .or(shading)
            .or(tab.session.doc.settings.page_color)
            .unwrap_or(Rgb::WHITE);
        Self {
            id,
            tab,
            character,
            background,
            shading,
            c,
            cx,
        }
    }

    fn render(&self, picker: &Page) -> Div {
        let id = self.id;
        let body = col()
            .w(PALETTE_WIDTH)
            .gap(px(6.))
            .text_color(self.c.fg)
            .text_size(px(13.));
        if matches!(picker, Page::Highlights) {
            return self.highlights(body.debug_selector(|| "word-highlight-palette".into()));
        }
        let shading = self.tab.font_color.shading_open();
        let body = body.debug_selector(move || {
            if shading {
                "word-shading-palette"
            } else {
                "word-color-palette"
            }
            .into()
        });
        if matches!(picker, Page::Palette) {
            return self.grid(body);
        }
        let back = ::ui::action_button(
            "word-color-back",
            if shading {
                "Back to paragraph shading"
            } else {
                "Back to font colors"
            },
            self.cx.listener(move |editor, _, w, cx| {
                if editor.active_word() == Some(id)
                    && let Some(picker) = editor
                        .word_mut()
                        .and_then(|tab| tab.font_color.picker.as_mut())
                {
                    picker.page = Page::Palette;
                    w.focus(&picker.focus, cx);
                    cx.notify();
                }
            }),
        )
        .h(px(28.))
        .w_full()
        .justify_start()
        .gap(px(6.))
        .child(icon("chevron-left", 14.));
        match picker {
            Page::Custom(input) => self.custom(body.child(back.child("More colors")), input),
            Page::Gradients => self.gradients(body.child(back.child("Gradient"))),
            Page::Palette | Page::Highlights => body,
        }
    }

    fn choose(
        &self,
        key: impl Into<ElementId>,
        label: impl Into<SharedString>,
        choice: Choice,
    ) -> ::ui::Button {
        let id = self.id;
        ::ui::action_button(
            key,
            label,
            self.cx.listener(move |editor, _, w, cx| {
                editor.choose_color(id, choice, w, cx);
            }),
        )
        .when(self.tab.font_color.shading_open(), |button| {
            // A held toolbar press released over a color has no row click.
            button.on_mouse_up(
                MouseButton::Left,
                self.cx.listener(move |editor, _, w, cx| {
                    if editor.active_word() == Some(id)
                        && editor
                            .word()
                            .and_then(|tab| tab.font_color.picker.as_ref())
                            .is_some_and(|picker| picker.dragging)
                    {
                        cx.stop_propagation();
                        editor.choose_color(id, choice, w, cx);
                    }
                }),
            )
        })
    }

    fn selected_color(&self) -> Option<Rgb> {
        if self.tab.font_color.shading_open() {
            self.shading
        } else if let TextColor(Some(color)) = self.character.color
            && !self.has_fill()
        {
            Some(color)
        } else {
            None
        }
    }

    fn swatch(
        &self,
        index: usize,
        name: String,
        color: Rgb,
        selection: &mut Option<Rgb>,
    ) -> ::ui::Button {
        let shading = self.tab.font_color.shading_open();
        let allowed = shading || self.tab.font_color.allows(color, self.background);
        let selected = selection.take_if(|value| *value == color).is_some();
        let label = format!("{name} · #{}", color.hex());
        let key = if shading {
            "word-shading-swatch"
        } else {
            "word-color-swatch"
        };
        self.choose((key, index), label.clone(), Choice::Solid(color))
            .tip(label)
            .enabled(allowed)
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .color_option(ink(color), CHIP, selected)
    }

    fn shade_grid(
        &self,
        rows: [[Rgb; 10]; 5],
        first: usize,
        name: impl Fn(usize) -> String,
        selection: &mut Option<Rgb>,
    ) -> Div {
        col().children(rows.into_iter().enumerate().map(|(r, colors)| {
            row().children(
                colors
                    .into_iter()
                    .enumerate()
                    .map(|(i, color)| self.swatch(first + r * 10 + i, name(i), color, selection)),
            )
        }))
    }

    fn has_fill(&self) -> bool {
        self.character
            .text_effects
            .as_ref()
            .is_some_and(|fx| fx.fill.is_some())
    }

    fn base(&self) -> Rgb {
        match self.character.color {
            TextColor(Some(rgb)) => rgb,
            TextColor::Auto => match self.tab.font_color.last {
                Choice::Solid(rgb) | Choice::Gradient { base: rgb, .. } => rgb,
                Choice::Automatic => Rgb::BLACK,
            },
        }
    }

    fn contrast_toggle(&self, highlight: bool) -> impl IntoElement + use<Editor> {
        let id = self.id;
        let (key, checked) = if highlight {
            (
                "word-highlight-contrast",
                self.tab.font_color.highlight_contrast,
            )
        } else {
            ("word-color-contrast", self.tab.font_color.contrast)
        };
        ::ui::inspector::checkbox(
            key,
            "High contrast only",
            checked,
            self.c,
            self.cx,
            move |editor, _, cx| {
                if editor.active_word() == Some(id)
                    && let Some(tab) = editor.word_mut()
                {
                    if highlight {
                        tab.font_color.highlight_contrast = !checked;
                    } else {
                        tab.font_color.contrast = !checked;
                    }
                    cx.notify();
                }
            },
        )
        .debug_selector(move || key.into())
    }

    fn allows_highlight(&self, color: Highlight) -> bool {
        let text = match self.character.color {
            TextColor::Auto => Rgb::BLACK,
            TextColor(Some(text)) => text,
        };
        !self.tab.font_color.highlight_contrast
            || color
                .rgb()
                .is_none_or(|background| contrast_ratio(ink(text), ink(background)) >= 4.5)
    }

    fn highlights(&self, body: Div) -> Div {
        use Highlight::*;
        // Pair each bright ink with its darker counterpart in the next row.
        const ROWS: [[Highlight; 8]; 2] = [
            [
                Yellow,
                BrightGreen,
                Turquoise,
                Pink,
                Blue,
                Red,
                Gray25,
                White,
            ],
            [
                DarkYellow, Green, Teal, Violet, DarkBlue, DarkRed, Gray50, Black,
            ],
        ];
        let id = self.id;
        let choose = |key: ElementId, color: Highlight| {
            ::ui::action_button(
                key,
                color.name(),
                self.cx.listener(move |editor, _, w, cx| {
                    editor.choose_highlight(id, color, w, cx);
                }),
            )
        };
        let clear = self.character.highlight.is_none();
        body.child(
            row()
                .justify_between()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .child("Text highlight"),
                )
                .child(
                    choose("word-highlight-none".into(), Highlight::None)
                        .selected(clear)
                        .labeled("ban", "No color")
                        .px(px(6.)),
                ),
        )
        .child(col().children(ROWS.map(|colors| {
            row()
                .justify_between()
                .children(colors.into_iter().filter_map(|color| {
                    let rgb = color.rgb()?;
                    Some(
                        choose(
                            SharedString::from(format!("word-highlight-{}", color.ooxml())).into(),
                            color,
                        )
                        .tip(color.name())
                        .size(px(32.))
                        .enabled(self.allows_highlight(color))
                        .color_option(
                            ink(rgb),
                            px(24.),
                            self.character.highlight == Some(rgb),
                        ),
                    )
                }))
        })))
        .child(div().h(px(1.)).bg(self.c.line))
        .child(self.contrast_toggle(true))
    }

    fn grid(&self, body: Div) -> Div {
        let id = self.id;
        let c = self.c;
        let contrast = self.tab.font_color.contrast;
        let shading = self.tab.font_color.shading_open();
        let base = if shading {
            self.shading.unwrap_or(Rgb::WHITE)
        } else {
            self.base()
        };
        let background = self.background;
        let (key, label, is_auto) = if shading {
            ("word-shading-none", "No color", self.shading.is_none())
        } else {
            (
                "word-color-auto",
                "Automatic",
                self.character.color == TextColor::Auto && !self.has_fill(),
            )
        };
        let title = if shading { "Shading" } else { "Font color" };
        let automatic = self
            .choose(key, label, Choice::Automatic)
            .selected(is_auto)
            .labeled(if shading { "ban" } else { "" }, label)
            .px(px(6.))
            .when(!shading && is_auto, |button| {
                button.child(icon("check", 14.))
            });
        let theme = &self.tab.session.doc.settings.theme_colors;
        let mut selection = self.selected_color();
        let base_colors = row().children(
            theme_row(theme, 0)
                .into_iter()
                .enumerate()
                .map(|(i, color)| self.swatch(i, theme_name(i), color, &mut selection)),
        );
        let shades = std::array::from_fn(|r| theme_row(theme, r + 1));
        let more = ::ui::action_button(
            "word-color-more",
            "More colors…",
            self.cx.listener(move |editor, _, w, cx| {
                editor.custom_color(id, base, background, w, cx);
            }),
        )
        .labeled("palette", "More colors…")
        .justify_start();
        let gradients = ::ui::action_button(
            "word-color-gradient",
            "Gradient",
            self.cx.listener(move |editor, _, w, cx| {
                if editor.active_word() == Some(id)
                    && let Some(picker) = editor
                        .word_mut()
                        .and_then(|tab| tab.font_color.picker.as_mut())
                {
                    picker.page = Page::Gradients;
                    w.focus(&picker.focus, cx);
                    cx.notify();
                }
            }),
        )
        .enabled(!contrast)
        .w_full()
        .h(px(30.))
        .px(px(10.))
        .gap(px(7.))
        .child(div().size(px(16.)).squircle_frame(
            px(4.),
            linear_gradient(
                135.,
                linear_color_stop(rgb(0xffffff), 0.),
                linear_color_stop(rgb(0), 1.),
            ),
            c.line,
        ))
        .child("Gradient")
        .child(::ui::spacer())
        .child(icon("chevron-right", 14.));
        body.child(
            row()
                .justify_between()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .child(title),
                )
                .child(automatic),
        )
        .child(palette_heading("Theme colors", c))
        .child(col().child(base_colors).child(self.shade_grid(
            shades,
            10,
            theme_name,
            &mut selection,
        )))
        .child(palette_heading("Standard colors", c).mt(px(4.)))
        .child(
            row().children(STANDARD.into_iter().enumerate().map(|(i, (name, value))| {
                self.swatch(60 + i, name.to_owned(), unpack(value), &mut selection)
            })),
        )
        .child(div().h(px(1.)).bg(c.line).mt(px(4.)))
        .when(!shading, |body| body.child(self.contrast_toggle(false)))
        .child(more)
        .when(!shading, |body| body.child(gradients))
    }

    fn custom(&self, body: Div, input: &Entity<InputState>) -> Div {
        let color = custom_value(input, self.cx);
        let shading = self.tab.font_color.shading_open();
        let allowed =
            color.is_some_and(|rgb| shading || self.tab.font_color.allows(rgb, self.background));
        let id = self.id;
        let input = input.clone();
        let field = ::ui::field(&input, !allowed, |i| {
            ::ui::input_height(
                i.small()
                    .prefix(::ui::inspector::hex_prefix(color.map(ink), self.c))
                    .aria_label(if shading {
                        "Paragraph shading in hexadecimal"
                    } else {
                        "Font color in hexadecimal"
                    }),
                px(34.),
            )
        });
        body.child(
            row().gap(px(4.)).child(field.flex_1()).child(
                ::ui::action_button(
                    "word-color-apply",
                    if shading {
                        "Apply paragraph shading"
                    } else {
                        "Apply font color"
                    },
                    self.cx.listener(move |editor, _, w, cx| {
                        if let Some(value) = custom_value(&input, cx) {
                            editor.choose_color(id, Choice::Solid(value), w, cx);
                        }
                    }),
                )
                .enabled(allowed)
                .outline()
                .h(px(34.))
                .px(px(16.))
                .child("Apply"),
            ),
        )
        .when(!allowed, |s| {
            s.child(
                div()
                    .text_color(self.c.danger)
                    .text_size(px(12.))
                    .child(if color.is_none() {
                        "Enter a hex color like #175AC7."
                    } else {
                        "Choose a color with at least 4.5:1 contrast."
                    }),
            )
        })
        .child(self.shade_grid(
            std::array::from_fn(|r| {
                std::array::from_fn(|i| {
                    Rgb::from_hsl(i as f64 / 10., 0.82, 0.85 - r as f64 * 0.175)
                })
            }),
            70,
            |_| "Custom color".into(),
            &mut self.selected_color(),
        ))
    }

    fn gradients(&self, body: Div) -> Div {
        let base = self.base();
        let light = base.with_lum(|l| l + (1. - l) * 0.75);
        let dark = base.with_lum(|l| l * 0.35);
        body.child(
            self.choose("word-color-no-gradient", "No gradient", Choice::Solid(base))
                .h(px(28.))
                .child("No gradient"),
        )
        .children(
            [
                ("Light variations", light, base),
                ("Dark variations", base, dark),
            ]
            .into_iter()
            .enumerate()
            .filter(|(_, (_, a, b))| a != b)
            .map(|(r, (title, a, b))| {
                col().gap(px(6.)).child(title).child(
                    row().justify_between().children(
                        [0., 45., 90., 135., 180., 225., 270., 315.]
                            .into_iter()
                            .enumerate()
                            .map(|(i, angle)| {
                                let choice = Choice::Gradient {
                                    base,
                                    start: a,
                                    end: b,
                                    angle,
                                };
                                let label = format!("{title}, {angle}°");
                                self.choose(
                                    ("word-color-gradient", r * 8 + i),
                                    label.clone(),
                                    choice,
                                )
                                .tip(label)
                                .size(px(31.))
                                .child(
                                    div().size(px(27.)).squircle_frame(
                                        RADIUS,
                                        choice.preview(self.c),
                                        rgba(0x80808044),
                                    ),
                                )
                            }),
                    ),
                )
            }),
        )
    }
}

fn none_swatch(c: Colors) -> Div {
    let slash = gpui::canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(point(b.left() + px(2.), b.bottom() - px(2.)));
            path.line_to(point(b.right() - px(2.), b.top() + px(2.)));
            if let Ok(path) = path.build() {
                w.paint_path(path, c.danger);
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .relative()
        .size(px(14.))
        .flex_none()
        .overflow_hidden()
        .squircle_frame(px(4.), c.bg, c.line)
        .child(slash)
}

fn color_state_name(color: Rgb) -> String {
    if color == Rgb::BLACK {
        return "Black".into();
    }
    if color == Rgb::WHITE {
        return "White".into();
    }
    if let Some((name, _)) = STANDARD.iter().find(|&&(_, value)| unpack(value) == color) {
        return (*name).into();
    }
    format!("#{}", color.hex())
}

fn highlight_state_name(color: Rgb) -> String {
    use Highlight::*;
    const ALL: [Highlight; 16] = [
        Yellow,
        BrightGreen,
        Turquoise,
        Pink,
        Blue,
        Red,
        Gray25,
        White,
        DarkYellow,
        Green,
        Teal,
        Violet,
        DarkBlue,
        DarkRed,
        Gray50,
        Black,
    ];
    if let Some(found) = ALL.into_iter().find(|item| item.rgb() == Some(color)) {
        return found.name().into();
    }
    color_state_name(color)
}
