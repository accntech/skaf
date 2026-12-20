//! Word's font, highlight and paragraph colors share a toolbar gesture and one active palette.
use super::*;
use gpui_component::{Sizable as _, popover::Popover};
use serde_json::json;
use skaf_docs::doc::{
    THEME_COLORS,
    props::{Highlight, Rgb, TextColor},
    resolve::{ResolvedChar, ResolvedPara},
    wordart::{GradStop, TextFill},
};
use skaf_ui::{
    surface::{self, SurfaceExt as _},
    theme::contrast_ratio,
};

const CELL: Pixels = px(26.);
const PALETTE_WIDTH: Pixels = px(260.);
const CHIP: Pixels = px(22.);
const RADIUS: Pixels = px(5.);
const COLOR_ICON_SIZE: f32 = 15.;

const STANDARD: [(&str, u32); 10] = [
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

fn unpack(value: u32) -> Rgb {
    let [_, r, g, b] = value.to_be_bytes();
    Rgb(r, g, b)
}

fn ink(Rgb(r, g, b): Rgb) -> Rgba {
    rgb(u32::from_be_bytes([0, r, g, b]))
}

// The theme stores dark before light. Word presents the background first.
fn theme_row(theme: &[Rgb], row: usize) -> [Rgb; 10] {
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
                let stop = |pos, color| GradStop {
                    pos,
                    color,
                    transparency: 0.,
                };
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
    Font,
    Highlighter,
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

impl Editor {
    pub(super) fn show_menu_color_picker(
        &mut self,
        id: WordId,
        tool: ColorTool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_color_picker(id, tool, cx);
        // More is already open, so the popover won't move focus on its own.
        if self.words.active == Some(id)
            && let Some(picker) = self.word().and_then(|tab| tab.font_color.picker.as_ref())
        {
            w.focus(&picker.focus, cx);
        }
    }

    fn show_color_picker(&mut self, id: WordId, tool: ColorTool, cx: &mut Context<Self>) {
        if self.words.active == Some(id)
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
                    ColorTool::Font | ColorTool::Shading { .. } => Page::Palette,
                    ColorTool::Highlighter => Page::Highlights,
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
        if self.words.active == Some(id)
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
        if self.words.active == Some(id)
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
        if self.words.active == Some(id)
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
        if self.words.active != Some(id) {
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
            if editor.words.active != Some(id)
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

fn custom_value(input: &Entity<InputState>, cx: &App) -> Option<Rgb> {
    color::parse_hex(&input.read(cx).value()).map(unpack)
}

impl Palette<'_, '_> {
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
            ColorTool::Font => (
                "word-color",
                "Font color",
                "word-color-picker",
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
            ColorTool::Highlighter => (
                "word-highlight",
                "Text highlight color",
                "word-highlight-picker",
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
        let main = ui::action_button(
            key,
            label,
            cx.listener(move |editor, _, w, cx| {
                // A long press also produces a click when released over the tool.
                if editor
                    .word()
                    .is_some_and(|tab| tab.font_color.picker.is_none())
                {
                    match kind {
                        ColorTool::Font => editor.choose_color(id, last, w, cx),
                        ColorTool::Highlighter => editor.choose_highlight(id, highlight, w, cx),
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
                    && let Some(tab) = editor.words.tabs.get_mut(&id)
                {
                    tab.font_color.hold = Some(ui::flyout::after_hold(cx, move |e, cx| {
                        e.show_color_picker(id, kind, cx);
                        if matches!(kind, ColorTool::Shading { .. })
                            && let Some(picker) = e
                                .words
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
                    if let Some(tab) = editor.words.tabs.get_mut(&id) {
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
                    if editor.words.active == Some(id)
                        && let Some(tab) = editor.word_mut()
                        && tab.font_color.hold.take().is_some()
                    {
                        w.focus(&editor.focus, cx);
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
                    ColorTool::Font => div()
                        .line_height(px(COLOR_ICON_SIZE))
                        .child("A")
                        .into_any_element(),
                    ColorTool::Highlighter => {
                        icon("highlighter", COLOR_ICON_SIZE).into_any_element()
                    }
                    // Center the bucket with the paragraph icons without moving its swatch.
                    ColorTool::Shading { .. } => icon("paragraph-shading", COLOR_ICON_SIZE)
                        .mt(px(ui::TOOL_ICON_SIZE - COLOR_ICON_SIZE))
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
        let corner =
            ui::flyout::corner_button(ui::Button::new(picker_key, picker_label), picker_label)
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

    fn popover(self, kind: ColorTool, trigger: ui::Button) -> Popover {
        let key = match kind {
            ColorTool::Font => "word-color-menu",
            ColorTool::Highlighter => "word-highlight-menu",
            ColorTool::Shading { panel: false } => "word-shading-menu",
            ColorTool::Shading { panel: true } => "word-format-shading-menu",
        };
        let popup = Popover::new((key, self.id.0)).trigger(trigger).p(px(10.));
        self.with_palette(kind, popup, PaletteViewport)
    }

    pub(super) fn in_menu(
        self,
        kind: ColorTool,
        popup: Popover,
        back: ui::Button,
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
                } else if editor.words.active == Some(id)
                    && let Some(tab) = editor.word_mut()
                    && tab.font_color.open_tool() == Some(kind)
                {
                    tab.font_color.dismiss();
                    w.focus(&editor.focus, cx);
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

#[derive(Clone, Copy)]
pub(super) struct Palette<'a, 'b> {
    pub id: WordId,
    pub tab: &'a WordTab,
    character: &'a ResolvedChar,
    background: Rgb,
    shading: Option<Rgb>,
    c: Colors,
    pub cx: &'a Context<'b, Editor>,
}

impl<'a, 'b> Palette<'a, 'b> {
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
        let back = ui::action_button(
            "word-color-back",
            if shading {
                "Back to paragraph shading"
            } else {
                "Back to font colors"
            },
            self.cx.listener(move |editor, _, w, cx| {
                if editor.words.active == Some(id)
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
            Page::Custom(input) => self.custom(body.child(back.child("More Colors")), input),
            Page::Gradients => self.gradients(body.child(back.child("Gradient"))),
            Page::Palette | Page::Highlights => body,
        }
    }

    fn choose(
        &self,
        key: impl Into<ElementId>,
        label: impl Into<SharedString>,
        choice: Choice,
    ) -> ui::Button {
        let id = self.id;
        ui::action_button(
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
                    if editor.words.active == Some(id)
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

    fn swatch(&self, index: usize, name: String, color: Rgb, sample: Div) -> Div {
        let shading = self.tab.font_color.shading_open();
        let allowed = shading || self.tab.font_color.allows(color, self.background);
        let selected = if shading {
            self.shading == Some(color)
        } else {
            self.character.color == TextColor::Rgb(color) && !self.has_fill()
        };
        let label = format!("{name} · #{}", color.hex());
        let button = self
            .choose(
                (
                    if shading {
                        "word-shading-swatch"
                    } else {
                        "word-color-swatch"
                    },
                    index,
                ),
                label.clone(),
                Choice::Solid(color),
            )
            .tip(label)
            .size(CELL);
        Self::paint_swatch(button, sample, color, selected, allowed)
    }

    fn paint_swatch(
        button: ui::Button,
        sample: Div,
        color: Rgb,
        selected: bool,
        allowed: bool,
    ) -> Div {
        let mark = if contrast_ratio(ink(color), rgb(0)) >= 4.5 {
            rgb(0)
        } else {
            rgb(0xffffff)
        };
        div().child(
            button.enabled(allowed).selected(selected).child(
                sample
                    // The disabled button already halves opacity. Fade the ink to 16%.
                    .when(!allowed, |s| s.opacity(0.32))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(selected, |s| s.child(icon("check", 15.).text_color(mark))),
            ),
        )
    }

    fn single(&self, index: usize, name: String, color: Rgb) -> Div {
        self.swatch(
            index,
            name,
            color,
            div()
                .size(CHIP)
                .squircle_frame(RADIUS, ink(color), rgba(0x80808044)),
        )
    }

    fn shade_grid(
        &self,
        rows: [[Rgb; 10]; 5],
        first: usize,
        name: impl Fn(usize) -> String,
    ) -> Div {
        row().children((0..10).map(|i| {
            // Each button shows its own band of the same contour. The column
            // owns the only border, so the five shades meet without seams.
            col()
                .relative()
                .w(CELL)
                .children(rows.iter().enumerate().map(|(r, colors)| {
                    let color = colors[i];
                    let sample = div().relative().overflow_hidden().w(CHIP).h(CELL).child(
                        div()
                            .absolute()
                            .w_full()
                            .h(CELL * rows.len() as f32)
                            .top(-CELL * r as f32)
                            .squircle(RADIUS, ink(color)),
                    );
                    self.swatch(first + r * 10 + i, name(i), color, sample)
                }))
                .child(
                    surface::outline(RADIUS, px(1.), rgba(0x80808055))
                        .left((CELL - CHIP) * 0.5)
                        .right((CELL - CHIP) * 0.5)
                        .top_0()
                        .bottom_0(),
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
            TextColor::Rgb(rgb) => rgb,
            TextColor::Auto => match self.tab.font_color.last {
                Choice::Solid(rgb) | Choice::Gradient { base: rgb, .. } => rgb,
                Choice::Automatic => Rgb::BLACK,
            },
        }
    }

    fn contrast_toggle(&self, highlight: bool) -> impl IntoElement + use<> {
        let id = self.id;
        let (key, checked) = if highlight {
            (
                "word-highlight-contrast",
                self.tab.font_color.highlight_contrast,
            )
        } else {
            ("word-color-contrast", self.tab.font_color.contrast)
        };
        ui::inspector::checkbox(
            key,
            "High Contrast Only",
            checked,
            self.c,
            self.cx,
            move |editor, _, cx| {
                if editor.words.active == Some(id)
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
            TextColor::Rgb(text) => text,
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
            ui::action_button(
                key,
                color.name(),
                self.cx.listener(move |editor, _, w, cx| {
                    editor.choose_highlight(id, color, w, cx);
                }),
            )
        };
        let clear = self.character.highlight.is_none();
        body.child(self.contrast_toggle(true))
            .child("Text Highlight Color")
            .children(ROWS.map(|colors| {
                row()
                    .justify_between()
                    .children(colors.into_iter().map(|color| {
                        let rgb = color.rgb().expect("highlight swatch has a color");
                        let button = choose(
                            SharedString::from(format!("word-highlight-{}", color.ooxml())).into(),
                            color,
                        )
                        .tip(color.name())
                        .size(px(32.));
                        let sample =
                            div()
                                .size(px(28.))
                                .squircle_frame(RADIUS, ink(rgb), rgba(0x80808055));
                        Self::paint_swatch(
                            button,
                            sample,
                            rgb,
                            self.character.highlight == Some(rgb),
                            self.allows_highlight(color),
                        )
                    }))
            }))
            .child(
                choose("word-highlight-none".into(), Highlight::None)
                    .outline()
                    .selected(clear)
                    .when(clear, |b| {
                        b.child(surface::outline(surface::CONTROL, px(1.), self.c.accent))
                    })
                    .w_full()
                    .h(px(28.))
                    .child(Highlight::None.name()),
            )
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
            ("word-shading-none", "No Color", self.shading.is_none())
        } else {
            (
                "word-color-auto",
                "Automatic",
                self.character.color == TextColor::Auto && !self.has_fill(),
            )
        };
        let automatic = self
            .choose(key, label, Choice::Automatic)
            .outline()
            .selected(is_auto)
            .when(is_auto, |button| {
                button.child(surface::outline(surface::CONTROL, px(1.), c.accent))
            })
            .w_full()
            .h(px(28.))
            .child(label);
        let theme = &self.tab.session.doc.settings.theme_colors;
        let theme_name = |i| match i {
            0 => "Background 1".to_owned(),
            1 => "Text 1".to_owned(),
            2 => "Background 2".to_owned(),
            3 => "Text 2".to_owned(),
            _ => format!("Accent {}", i - 3),
        };
        let base_colors = row().children(
            theme_row(theme, 0)
                .into_iter()
                .enumerate()
                .map(|(i, color)| self.single(i, theme_name(i), color)),
        );
        let shades = std::array::from_fn(|r| theme_row(theme, r + 1));
        let more = ui::action_button(
            "word-color-more",
            "More Colors…",
            self.cx.listener(move |editor, _, w, cx| {
                editor.custom_color(id, base, background, w, cx);
            }),
        )
        .labeled("palette", "More Colors…")
        .justify_start();
        let gradients = ui::action_button(
            "word-color-gradient",
            "Gradient",
            self.cx.listener(move |editor, _, w, cx| {
                if editor.words.active == Some(id)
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
        .child(ui::spacer())
        .child(icon("chevron-right", 14.));
        body.when(!shading, |body| body.child(self.contrast_toggle(false)))
            .child(automatic)
            .child("Theme Colors")
            .child(base_colors)
            .child(self.shade_grid(shades, 10, theme_name))
            .child("Standard Colors")
            .child(
                row().children(
                    STANDARD.into_iter().enumerate().map(|(i, (name, value))| {
                        self.single(60 + i, name.to_owned(), unpack(value))
                    }),
                ),
            )
            .child(div().h(px(1.)).bg(c.line).mt(px(4.)))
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
        let field = ui::field(&input, !allowed, |i| {
            i.small().aria_label(if shading {
                "Paragraph shading in hexadecimal"
            } else {
                "Font color in hexadecimal"
            })
        });
        body.child(
            row()
                .child(div().size(CELL).squircle_frame(
                    surface::CONTROL,
                    color.map(ink).unwrap_or(rgba(0)),
                    self.c.line,
                ))
                .child(field.flex_1())
                .child(
                    ui::action_button(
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
                    .primary()
                    .h(px(30.))
                    .px(px(9.))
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
        ))
    }

    fn gradients(&self, body: Div) -> Div {
        let base = self.base();
        let light = base.with_lum(|l| l + (1. - l) * 0.75);
        let dark = base.with_lum(|l| l * 0.35);
        body.child(
            self.choose("word-color-no-gradient", "No Gradient", Choice::Solid(base))
                .h(px(28.))
                .child("No Gradient"),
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
