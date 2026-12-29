//! Compact fill, outline and effect controls for the selected shape.
use super::*;
use ::ui::surface::SurfaceExt as _;
use gpui_component::{
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::{Popover, PopoverState},
};
use serde_json::Value;
use skaf_docs::doc::{
    connector::{ArrowKind, ArrowSize, ArrowStyle, LineCap, LineCompound},
    fill::Fill,
    line_dash::LineDash,
    props::Rgb,
};
use std::hash::{DefaultHasher, Hash, Hasher};

const CONTROL_WIDTH: Pixels = px(154.);
const PRESET_WIDTH: Pixels = px(26.);
const RECENT_LIMIT: usize = 6;
const DEFAULT_OUTLINE: Rgb = Rgb(0x0E, 0x40, 0x5A);
const WEIGHT_PRESETS: [f32; 9] = [0.25, 0.5, 0.75, 1., 1.5, 2.25, 3., 4.5, 6.];

#[derive(Clone, Copy)]
struct DashPreset {
    label: &'static str,
    ooxml_dash: &'static str,
    ooxml_cap: &'static str,
    cap: LineCap,
    segments: &'static [f32],
    round: bool,
}

const DASH_PRESETS: [DashPreset; 8] = [
    DashPreset {
        label: "Solid",
        ooxml_dash: "solid",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[],
        round: false,
    },
    DashPreset {
        label: "Round dot",
        ooxml_dash: "sysDot",
        ooxml_cap: "rnd",
        cap: LineCap::Round,
        segments: &[2., 2., 2., 2., 2., 2.],
        round: true,
    },
    DashPreset {
        label: "Square dot",
        ooxml_dash: "sysDot",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[2., 2., 2., 2., 2., 2.],
        round: false,
    },
    DashPreset {
        label: "Dash",
        ooxml_dash: "dash",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[7., 7., 7.],
        round: false,
    },
    DashPreset {
        label: "Dash dot",
        ooxml_dash: "dashDot",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[7., 2., 7., 2.],
        round: false,
    },
    DashPreset {
        label: "Long dash",
        ooxml_dash: "lgDash",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[13., 13.],
        round: false,
    },
    DashPreset {
        label: "Long dash dot",
        ooxml_dash: "lgDashDot",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[11., 2., 11.],
        round: false,
    },
    DashPreset {
        label: "Long dash dot dot",
        ooxml_dash: "lgDashDotDot",
        ooxml_cap: "flat",
        cap: LineCap::Flat,
        segments: &[9., 2., 2., 9.],
        round: false,
    },
];

impl DashPreset {
    fn matches(self, dash: &LineDash, cap: LineCap) -> bool {
        match self.ooxml_dash {
            "solid" => dash.is_solid(),
            "sysDot" if self.cap == LineCap::Round => {
                *dash == LineDash::SystemDot && cap == LineCap::Round
            }
            "sysDot" => *dash == LineDash::SystemDot && cap != LineCap::Round,
            token => dash.ooxml() == Some(token),
        }
    }
}

#[derive(Clone, Copy)]
struct ArrowPreset {
    label: &'static str,
    start: Option<ArrowKind>,
    end: Option<ArrowKind>,
}

const ARROW_PRESETS: [ArrowPreset; 11] = [
    ArrowPreset {
        label: "None",
        start: None,
        end: None,
    },
    ArrowPreset {
        label: "End arrow",
        start: None,
        end: Some(ArrowKind::Triangle),
    },
    ArrowPreset {
        label: "Start arrow",
        start: Some(ArrowKind::Triangle),
        end: None,
    },
    ArrowPreset {
        label: "Both arrows",
        start: Some(ArrowKind::Triangle),
        end: Some(ArrowKind::Triangle),
    },
    ArrowPreset {
        label: "Open end",
        start: None,
        end: Some(ArrowKind::Arrow),
    },
    ArrowPreset {
        label: "Open start",
        start: Some(ArrowKind::Arrow),
        end: None,
    },
    ArrowPreset {
        label: "Open both",
        start: Some(ArrowKind::Arrow),
        end: Some(ArrowKind::Arrow),
    },
    ArrowPreset {
        label: "Stealth end",
        start: None,
        end: Some(ArrowKind::Stealth),
    },
    ArrowPreset {
        label: "Stealth both",
        start: Some(ArrowKind::Stealth),
        end: Some(ArrowKind::Stealth),
    },
    ArrowPreset {
        label: "Oval to arrow",
        start: Some(ArrowKind::Oval),
        end: Some(ArrowKind::Triangle),
    },
    ArrowPreset {
        label: "Diamond both",
        start: Some(ArrowKind::Diamond),
        end: Some(ArrowKind::Diamond),
    },
];

const COMPOUND_PRESETS: [(LineCompound, &str); 5] = [
    (LineCompound::Single, "Single"),
    (LineCompound::Double, "Double"),
    (LineCompound::ThickThin, "Thick thin"),
    (LineCompound::ThinThick, "Thin thick"),
    (LineCompound::Triple, "Triple"),
];

const CAP_PRESETS: [(LineCap, &str); 3] = [
    (LineCap::Flat, "Flat"),
    (LineCap::Round, "Round"),
    (LineCap::Square, "Square"),
];

const ARROW_END_KINDS: [(Option<ArrowKind>, &str); 6] = [
    (None, "None"),
    (Some(ArrowKind::Triangle), "Arrow"),
    (Some(ArrowKind::Arrow), "Open arrow"),
    (Some(ArrowKind::Stealth), "Stealth arrow"),
    (Some(ArrowKind::Diamond), "Diamond"),
    (Some(ArrowKind::Oval), "Oval"),
];

const ARROW_SIZES: [(ArrowSize, ArrowSize, &str); 9] = [
    (ArrowSize::Small, ArrowSize::Small, "Small"),
    (ArrowSize::Small, ArrowSize::Medium, "Narrow · Medium"),
    (ArrowSize::Small, ArrowSize::Large, "Narrow · Long"),
    (ArrowSize::Medium, ArrowSize::Small, "Medium · Short"),
    (ArrowSize::Medium, ArrowSize::Medium, "Medium"),
    (ArrowSize::Medium, ArrowSize::Large, "Medium · Long"),
    (ArrowSize::Large, ArrowSize::Small, "Wide · Short"),
    (ArrowSize::Large, ArrowSize::Medium, "Wide · Medium"),
    (ArrowSize::Large, ArrowSize::Large, "Large"),
];

const COLORS: [(&str, u32); 30] = [
    ("Black", 0x000000),
    ("White", 0xffffff),
    ("Gray", 0x747474),
    ("Teal", 0x156082),
    ("Blue", 0x2476ce),
    ("Green", 0x32764b),
    ("Purple", 0x7343a0),
    ("Red", 0xc13038),
    ("Orange", 0xe97132),
    ("Gold", 0xffc343),
    ("Pale blue", 0xdcebf7),
    ("Pale yellow", 0xfff2cc),
    ("Rose", 0xffa9ab),
    ("Peach", 0xffc18c),
    ("Pale green", 0xbbdf91),
    ("Mint", 0x82dac8),
    ("Sky", 0x93d8f7),
    ("Lilac", 0xc9aefa),
    ("Pink", 0xf4a6ce),
    ("Coral", 0xef5156),
    ("Lime", 0x78b746),
    ("Turquoise", 0x24ac95),
    ("Cyan", 0x27a6df),
    ("Violet", 0x9261df),
    ("Magenta", 0xdb5799),
    ("Burnt orange", 0xc55b22),
    ("Ochre", 0xb58815),
    ("Dark turquoise", 0x14786f),
    ("Navy", 0x2b51ae),
    ("Berry", 0x9a346e),
];

// Keep preset IDs stable while arranging each hue from light to dark.
const PRESET_ROWS: [[usize; 10]; 3] = [
    [1, 12, 13, 11, 14, 15, 16, 10, 17, 18],
    [2, 19, 8, 9, 20, 21, 22, 4, 23, 24],
    [0, 7, 25, 26, 5, 27, 3, 28, 6, 29],
];

#[derive(Clone, Copy)]
enum Paint {
    Fill,
    Outline,
}

impl Paint {
    fn label(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Outline => "Outline",
        }
    }

    fn trigger(self) -> &'static str {
        match self {
            Self::Fill => "word-shape-fill",
            Self::Outline => "word-shape-outline",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Fill => "shape.fill",
            Self::Outline => "shape.outline",
        }
    }
}

/// Bind deferred actions to the frame that opened the picker.
#[derive(Clone, Hash)]
struct Target {
    tab: Option<WordId>,
    pos: Pos,
    also_selected: Vec<Pos>,
    document: u64,
}

impl Target {
    fn matches<Editor: crate::Host>(&self, editor: &Editor, command: &str) -> bool {
        editor.active_word() == self.tab
            && editor.word().is_some_and(|tab| {
                tab.inspector
                    && tab.panel == DocsPanel::Picture
                    && tab.session.document_id() == self.document
                    && tab.session.also_selected == self.also_selected
                    && tab.command_enabled(command)
                    && tab
                        .drawing_frame_selection()
                        .is_some_and(|(pos, _)| pos == self.pos)
            })
    }
}

struct ColorChoice<Editor: crate::Host> {
    paint: Paint,
    target: Target,
    editor: WeakEntity<Editor>,
    popup: WeakEntity<PopoverState>,
}
impl<Editor: crate::Host> Clone for ColorChoice<Editor> {
    fn clone(&self) -> Self {
        Self {
            paint: self.paint,
            target: self.target.clone(),
            editor: self.editor.clone(),
            popup: self.popup.clone(),
        }
    }
}

impl<Editor: crate::Host> ColorChoice<Editor> {
    fn apply(&self, color: Option<Rgb>, w: &mut Window, cx: &mut App) {
        _ = self.popup.update(cx, |popup, cx| popup.dismiss(w, cx));
        let command = self.paint.command();
        _ = self.editor.update(cx, |editor, cx| {
            if !self.target.matches(editor, command) {
                return;
            }
            let revision = editor.word().map(|tab| tab.session.rev());
            editor.run_word(command, json!({"color": color.map(Rgb::hex)}), w, cx);
            if let Some(color) = color
                && let Some(tab) = editor.word_mut()
                && Some(tab.session.rev()) != revision
            {
                tab.remember_shape_color(color);
            }
        });
    }

    fn sample(&self, w: &mut Window, cx: &mut App) {
        _ = self.popup.update(cx, |popup, cx| popup.dismiss(w, cx));
        let command = self.paint.command();
        _ = self.editor.update(cx, |editor, cx| {
            if self.target.matches(editor, command) {
                editor.sample_shape_color(command, w, cx);
            }
        });
    }

    fn apply_hex(&self, field: &Entity<InputState>, w: &mut Window, cx: &mut App) {
        if let Some(color) = font_color::custom_value(field, cx) {
            self.apply(Some(color), w, cx);
        } else {
            _ = self.editor.update(cx, |editor, cx| {
                editor.message("Enter a color like #175AC7.", cx);
            });
        }
    }
}

#[derive(Clone)]
struct PaletteColors {
    theme: [Rgb; 10],
    recent: Vec<Rgb>,
}

fn color_name(color: Rgb) -> String {
    COLORS
        .iter()
        .find(|&&(_, value)| font_color::unpack(value) == color)
        .map_or_else(|| format!("#{}", color.hex()), |&(name, _)| name.into())
}

fn swatch(background: Background) -> Div {
    div()
        .flex_none()
        .size(px(16.))
        .squircle_frame(px(3.), background, rgba(0x80808055))
}

fn color_button(paint: Paint, fill: Option<&Fill>, c: Colors) -> ::ui::Button {
    let (preview, label) = match fill {
        Some(fill @ Fill::Gradient(g)) => {
            let color = |stop: &skaf_docs::doc::wordart::GradStop| font_color::ink(stop.ink.color);
            let main = font_color::ink(fill.main_color());
            let first = g.stops.first().map_or(main, color);
            let last = g.stops.last().map_or(main, color);
            (
                Some(linear_gradient(
                    90.,
                    linear_color_stop(first, 0.),
                    linear_color_stop(last, 1.),
                )),
                "Gradient".into(),
            )
        }
        Some(Fill::Flat(skaf_docs::doc::wordart::ColorOpacity { color, .. })) => {
            (Some(font_color::ink(*color).into()), color_name(*color))
        }
        None => (None, "None".into()),
    };
    let access = format!("{} color, {label}", paint.label());
    ::ui::Button::new(paint.trigger(), access)
        .outline()
        .h(px(32.))
        .px(px(7.))
        .gap(px(6.))
        .justify_between()
        .when_some(preview, |b, color| b.child(swatch(color)))
        .when(preview.is_none(), |b| {
            b.child(icon("ban", 16.).text_color(c.muted))
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12.).text_color(c.muted))
}

fn palette<Editor: crate::Host>(
    choice: ColorChoice<Editor>,
    current: Option<&Fill>,
    colors: &PaletteColors,
    c: Colors,
    w: &mut Window,
    cx: &mut Context<PopoverState>,
) -> Div {
    let paint = choice.paint;
    let mut selected = match current {
        Some(Fill::Flat(skaf_docs::doc::wordart::ColorOpacity { color, .. })) => Some(*color),
        _ => None,
    };
    let start = current.map_or_else(String::new, |fill| format!("#{}", fill.main_color().hex()));
    let state = w.use_keyed_state((ElementId::from(paint.trigger()), "hex"), cx, |w, cx| {
        let field = cx.new(|cx| InputState::new(w, cx).default_value(start));
        let choice = choice.clone();
        cx.subscribe_in(&field, w, move |_, field, event, w, cx| match event {
            InputEvent::PressEnter { .. } => choice.apply_hex(field, w, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        field
    });
    let field = state.read(cx).clone();
    let apply_field = field.clone();
    let apply_choice = choice.clone();
    let none = choice.clone();
    let sample = choice.clone();
    let command = paint.command();
    let none_label = if matches!(paint, Paint::Fill) {
        "No fill"
    } else {
        "No outline"
    };
    let candidate = font_color::custom_value(&field, cx);
    let invalid = candidate.is_none() && !field.read(cx).value().is_empty();
    let width = (w.viewport_size().width - px(48.)).clamp(px(200.), px(320.));
    let cell = width / 10.;
    let mut chip = |group: &'static str, index: usize, name: String, color: Rgb| {
        // A theme color may also be a preset and a recent color.
        let active = selected.take_if(|value| *value == color).is_some();
        let choose = choice.clone();
        let label = if name.starts_with('#') {
            name
        } else {
            format!("{name} · #{}", color.hex())
        };
        action_button(
            format!("{command}-{group}-{index}"),
            format!("{} {label}", paint.label()),
            move |_, w, cx| choose.apply(Some(color), w, cx),
        )
        .debug_selector(move || format!("word-{command}-{group}-{index}"))
        .tip(label)
        .w(cell)
        .h(px(32.))
        .color_option(font_color::ink(color), (cell - px(6.)).min(px(24.)), active)
    };
    let section = |name| {
        col()
            .gap(px(4.))
            .child(font_color::palette_heading(name, c))
    };
    col()
        .w(width)
        .gap(px(12.))
        .text_size(px(13.))
        .text_color(c.fg)
        .child(
            row()
                .justify_between()
                .pl(px(4.))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{} color", paint.label())),
                )
                .child(
                    action_button(format!("{command}-none"), none_label, move |_, w, cx| {
                        none.apply(None, w, cx)
                    })
                    .debug_selector(move || format!("word-{command}-none"))
                    .selected(current.is_none())
                    .labeled("ban", none_label)
                    .px(px(6.)),
                ),
        )
        .child(
            section("Theme colors").child(
                row().children(
                    colors
                        .theme
                        .iter()
                        .copied()
                        .enumerate()
                        .map(|(index, color)| {
                            chip("theme", index, font_color::theme_name(index), color)
                        }),
                ),
            ),
        )
        .child(
            section("Preset colors").child(col().children(PRESET_ROWS.map(|indices| {
                row().children(indices.map(|index| {
                    let (name, value) = COLORS[index];
                    chip("swatch", index, name.into(), font_color::unpack(value))
                }))
            }))),
        )
        .when(!colors.recent.is_empty(), |body| {
            body.child(
                section("Recent colors").child(
                    row().children(
                        colors
                            .recent
                            .iter()
                            .copied()
                            .enumerate()
                            .map(|(i, color)| chip("recent", i, color_name(color), color)),
                    ),
                ),
            )
        })
        .child(
            col()
                .border_t_1()
                .border_color(c.line)
                .pt(px(8.))
                .child(
                    row()
                        .gap(px(4.))
                        .pr(px(4.))
                        .child(
                            ::ui::field(&field, invalid, |input| {
                                ::ui::input_height(
                                    input
                                        .aria_label(format!(
                                            "{} color in hexadecimal",
                                            paint.label()
                                        ))
                                        .prefix(::ui::inspector::hex_prefix(
                                            candidate.map(font_color::ink),
                                            c,
                                        )),
                                    px(34.),
                                )
                            })
                            .debug_selector(move || format!("word-{command}-hex"))
                            .flex_1(),
                        )
                        .child(
                            action_button(
                                (ElementId::from(paint.trigger()), "apply"),
                                "Apply custom color",
                                move |_, w, cx| apply_choice.apply_hex(&apply_field, w, cx),
                            )
                            .debug_selector(move || format!("word-{command}-apply"))
                            .enabled(candidate.is_some())
                            .outline()
                            .h(px(34.))
                            .px(px(16.))
                            .child("Apply"),
                        ),
                )
                .when(invalid, |body| {
                    body.child(
                        div()
                            .pl(px(6.))
                            .text_color(c.danger)
                            .text_size(px(12.))
                            .child("Enter a hex color like #175AC7."),
                    )
                })
                .child(
                    action_button("word-shape-sample", "Sample from page", move |_, w, cx| {
                        sample.sample(w, cx);
                    })
                    .labeled("eyedropper", "Sample from page")
                    .px(px(4.))
                    .justify_start(),
                ),
        )
}

fn picker<Editor: crate::Host>(
    paint: Paint,
    fill: Option<Fill>,
    target: Target,
    colors: PaletteColors,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let trigger = color_button(paint, fill.as_ref(), c).enabled(enabled);
    let weak_editor = cx.weak_entity();
    div().min_w_0().map(|container| {
        if !enabled {
            return container.child(trigger.w_full());
        }
        let mut hash = DefaultHasher::new();
        target.hash(&mut hash);
        container.child(
            Popover::new((paint.trigger(), hash.finish()))
                .anchor(Anchor::TopRight)
                .px(px(15.))
                .py(px(10.))
                .rounded(px(14.))
                .trigger(trigger.w_full())
                .trigger_style(StyleRefinement::default().w_full())
                .content(move |_, w, cx| {
                    let choice = ColorChoice {
                        paint,
                        target: target.clone(),
                        editor: weak_editor.clone(),
                        popup: cx.entity().downgrade(),
                    };
                    div()
                        .id("word-shape-color-picker")
                        .max_h((w.viewport_size().height - px(40.)).max(px(60.)))
                        .overflow_y_scroll()
                        .child(palette(choice, fill.as_ref(), &colors, c, w, cx))
                }),
        )
    })
}

fn outline_params(mut params: Value, restore_color: Option<Rgb>) -> Value {
    if let Some(color) = restore_color {
        params["color"] = json!(color.hex());
    }
    params
}

fn weight_bar(width: f32, ink: Rgba) -> Div {
    row().w(px(36.)).h(px(12.)).items_center().child(
        div()
            .w_full()
            .h(px(width.clamp(1., 6.)))
            .rounded(px(0.5))
            .bg(ink),
    )
}

fn outline_presets<Editor: crate::Host>(
    target: Target,
    current: f32,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let editor = cx.weak_entity();
    ::ui::Button::new("word-shape-outline-presets", "Outline weight presets")
        .debug_selector(|| "word-shape-outline-presets".into())
        .tip("Outline weight presets")
        .w(PRESET_WIDTH)
        .h_full()
        .segment(
            ::ui::surface::SegmentEdge::Right,
            ::ui::surface::CONTROL - px(1.),
        )
        .enabled(enabled)
        .child(icon("chevron-down", 12.).text_color(c.muted))
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label("Outline weight presets");
            for width in WEIGHT_PRESETS {
                let editor = editor.clone();
                let target = target.clone();
                let label: SharedString = format!("{width} pt").into();
                let text = label.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        row()
                            .flex_1()
                            .gap(px(8.))
                            .items_center()
                            .child(weight_bar(width, c.fg))
                            .child(text.clone())
                    })
                    .accessibility_label(label)
                    .checked((width - current).abs() < 0.01)
                    .on_click(move |_, w, cx| {
                        let command = Paint::Outline.command();
                        _ = editor.update(cx, |editor, cx| {
                            if target.matches(editor, command) {
                                editor.run_word(
                                    command,
                                    outline_params(json!({"width": width}), restore_color),
                                    w,
                                    cx,
                                );
                            }
                        });
                    }),
                );
            }
            menu
        })
}

fn compound_label(compound: LineCompound) -> &'static str {
    COMPOUND_PRESETS
        .iter()
        .find(|&&(value, _)| value == compound)
        .map_or("Single", |&(_, label)| label)
}

fn compound_sample(compound: LineCompound, ink: Rgba) -> Div {
    let bands: &[f32] = match compound {
        LineCompound::Single => &[2.],
        LineCompound::Double => &[1.5, 1.5],
        LineCompound::ThickThin => &[3., 1.25],
        LineCompound::ThinThick => &[1.25, 3.],
        LineCompound::Triple => &[1., 2.5, 1.],
    };
    let gap = if bands.len() >= 3 { px(1.5) } else { px(2.) };
    col()
        .flex_none()
        .w(px(30.))
        .h(px(14.))
        .justify_center()
        .gap(gap)
        .children(
            bands
                .iter()
                .map(|&height| div().w_full().h(px(height)).bg(ink)),
        )
}

fn compound_picker<Editor: crate::Host>(
    target: Target,
    current: LineCompound,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let label = compound_label(current);
    let editor = cx.weak_entity();
    ::ui::Button::new("word-shape-compound", format!("Outline compound, {label}"))
        .debug_selector(|| "word-shape-compound".into())
        .outline()
        .tip("Outline compound type")
        .w_full()
        .h(px(32.))
        .px(px(7.))
        .gap(px(6.))
        .justify_between()
        .enabled(enabled)
        .child(compound_sample(current, c.fg))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12.).text_color(c.muted))
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label("Outline compound type");
            for (compound, name) in COMPOUND_PRESETS {
                let editor = editor.clone();
                let target = target.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        row()
                            .flex_1()
                            .gap(px(8.))
                            .items_center()
                            .child(compound_sample(compound, c.fg))
                            .child(name)
                    })
                    .accessibility_label(name)
                    .checked(compound == current)
                    .on_click(move |_, w, cx| {
                        let command = Paint::Outline.command();
                        _ = editor.update(cx, |editor, cx| {
                            if target.matches(editor, command) {
                                editor.run_word(
                                    command,
                                    outline_params(
                                        json!({"compound": compound.ooxml()}),
                                        restore_color,
                                    ),
                                    w,
                                    cx,
                                );
                            }
                        });
                    }),
                );
            }
            menu
        })
}

fn cap_label(cap: LineCap) -> &'static str {
    CAP_PRESETS
        .iter()
        .find(|&&(value, _)| value == cap)
        .map_or("Flat", |&(_, label)| label)
}

fn cap_picker<Editor: crate::Host>(
    target: Target,
    current: LineCap,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let label = cap_label(current);
    let editor = cx.weak_entity();
    ::ui::Button::new("word-shape-cap", format!("Outline cap, {label}"))
        .debug_selector(|| "word-shape-cap".into())
        .outline()
        .tip("Outline cap type")
        .w_full()
        .h(px(32.))
        .px(px(7.))
        .gap(px(6.))
        .justify_between()
        .enabled(enabled)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12.).text_color(c.muted))
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label("Outline cap type");
            for (cap, name) in CAP_PRESETS {
                let editor = editor.clone();
                let target = target.clone();
                menu = menu.item(PopupMenuItem::new(name).checked(cap == current).on_click(
                    move |_, w, cx| {
                        let command = Paint::Outline.command();
                        _ = editor.update(cx, |editor, cx| {
                            if target.matches(editor, command) {
                                editor.run_word(
                                    command,
                                    outline_params(json!({"cap": cap.ooxml()}), restore_color),
                                    w,
                                    cx,
                                );
                            }
                        });
                    },
                ));
            }
            menu
        })
}

fn dash_sample(segments: &'static [f32], round: bool, ink: Rgba) -> Div {
    let sample = row().flex_none().w(px(30.)).h(px(12.)).items_center();
    if segments.is_empty() {
        return sample.child(div().w_full().h(px(1.5)).bg(ink));
    }
    let gap = if segments.len() >= 6 {
        px(3.)
    } else if segments.len() >= 4 {
        px(2.5)
    } else {
        px(3.5)
    };
    sample.gap(gap).children(segments.iter().map(|&length| {
        div()
            .flex_none()
            .w(px(length))
            .h(px(if round { 2. } else { 1.5 }))
            .when(round, |d| d.rounded_full())
            .bg(ink)
    }))
}

fn dash_face(dash: &LineDash, cap: LineCap) -> (&'static str, &'static [f32], bool) {
    if let Some(preset) = DASH_PRESETS.iter().find(|preset| preset.matches(dash, cap)) {
        return (preset.label, preset.segments, preset.round);
    }
    match dash {
        LineDash::Solid => ("Solid", &[], false),
        LineDash::Dot => ("Dot", &[2., 2., 2., 2., 2.], cap == LineCap::Round),
        LineDash::SystemDash => ("Short dash", &[5., 5., 5., 5.], false),
        LineDash::SystemDashDot => ("Short dash dot", &[5., 2., 5., 2.], false),
        LineDash::SystemDashDotDot => ("Short dash dot dot", &[5., 2., 2., 5.], false),
        LineDash::Custom(_) => ("Custom", &[6., 3., 6., 3.], false),
        _ => ("Dash", &[7., 7., 7.], false),
    }
}

fn dash_picker<Editor: crate::Host>(
    target: Target,
    current_dash: LineDash,
    current_cap: LineCap,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let (current_label, current_segments, current_round) = dash_face(&current_dash, current_cap);
    let editor = cx.weak_entity();
    ::ui::Button::new(
        "word-shape-dashes",
        format!("Outline dashes, {current_label}"),
    )
    .debug_selector(|| "word-shape-dashes".into())
    .outline()
    .tip("Outline dashes")
    .w_full()
    .h(px(32.))
    .px(px(7.))
    .gap(px(6.))
    .justify_between()
    .enabled(enabled)
    .child(dash_sample(current_segments, current_round, c.fg))
    .child(div().flex_1().min_w_0().truncate().child(current_label))
    .child(icon("chevron-down", 12.).text_color(c.muted))
    .choice_menu(move |mut menu, _, _| {
        menu = menu.accessibility_label("Outline dashes");
        for preset in DASH_PRESETS {
            let editor = editor.clone();
            let target = target.clone();
            let checked = preset.matches(&current_dash, current_cap);
            menu = menu.item(
                PopupMenuItem::element(move |_, _| {
                    row()
                        .flex_1()
                        .gap(px(8.))
                        .items_center()
                        .child(dash_sample(preset.segments, preset.round, c.fg))
                        .child(preset.label)
                })
                .accessibility_label(preset.label)
                .checked(checked)
                .on_click(move |_, w, cx| {
                    let command = Paint::Outline.command();
                    _ = editor.update(cx, |editor, cx| {
                        if target.matches(editor, command) {
                            editor.run_word(
                                command,
                                outline_params(
                                    json!({
                                        "dash": preset.ooxml_dash,
                                        "cap": preset.ooxml_cap,
                                    }),
                                    restore_color,
                                ),
                                w,
                                cx,
                            );
                        }
                    });
                }),
            );
        }
        menu
    })
}

fn paint_arrow_head(
    window: &mut Window,
    tip_x: Pixels,
    y: Pixels,
    dir: f32,
    kind: ArrowKind,
    color: Rgba,
) {
    let back_x = tip_x - px(dir * 6.5);
    let mid_x = tip_x - px(dir * 3.5);
    let half = px(3.5);
    match kind {
        ArrowKind::Triangle => {
            let mut head = PathBuilder::fill();
            head.move_to(point(tip_x, y));
            head.line_to(point(back_x, y - half));
            head.line_to(point(back_x, y + half));
            head.close();
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        }
        ArrowKind::Stealth => {
            let notch_x = tip_x - px(dir * 4.5);
            let mut head = PathBuilder::fill();
            head.move_to(point(tip_x, y));
            head.line_to(point(back_x, y - half));
            head.line_to(point(notch_x, y));
            head.line_to(point(back_x, y + half));
            head.close();
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        }
        ArrowKind::Diamond => {
            let mut head = PathBuilder::fill();
            head.move_to(point(tip_x, y));
            head.line_to(point(mid_x, y - half));
            head.line_to(point(back_x, y));
            head.line_to(point(mid_x, y + half));
            head.close();
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        }
        ArrowKind::Oval => {
            let mut head = PathBuilder::fill();
            let steps = 16;
            for i in 0..steps {
                let angle = i as f32 * std::f32::consts::TAU / steps as f32;
                let p = point(mid_x + px(3. * angle.cos()), y + px(3. * angle.sin()));
                if i == 0 {
                    head.move_to(p);
                } else {
                    head.line_to(p);
                }
            }
            head.close();
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        }
        ArrowKind::Arrow => {
            let mut head = PathBuilder::stroke(px(1.5));
            head.move_to(point(back_x, y - half));
            head.line_to(point(tip_x, y));
            head.line_to(point(back_x, y + half));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
        }
    }
}

fn arrow_sample(start: Option<ArrowKind>, end: Option<ArrowKind>, color: Rgba) -> Div {
    div().flex_none().w(px(30.)).h(px(14.)).child(
        gpui::canvas(
            |_, _, _| (),
            move |b, _, window, _| {
                let y = b.top() + b.size.height * 0.5;
                let left = b.left() + px(1.5);
                let right = b.right() - px(1.5);
                let inset = |kind: Option<ArrowKind>| match kind {
                    None => px(0.),
                    Some(ArrowKind::Arrow) => px(1.),
                    Some(_) => px(4.),
                };
                let mut shaft = PathBuilder::stroke(px(1.5));
                shaft.move_to(point(left + inset(start), y));
                shaft.line_to(point(right - inset(end), y));
                if let Ok(path) = shaft.build() {
                    window.paint_path(path, color);
                }
                if let Some(kind) = start {
                    paint_arrow_head(window, left, y, -1., kind, color);
                }
                if let Some(kind) = end {
                    paint_arrow_head(window, right, y, 1., kind, color);
                }
            },
        )
        .size_full(),
    )
}

fn arrow_label(start: Option<ArrowKind>, end: Option<ArrowKind>) -> &'static str {
    ARROW_PRESETS
        .iter()
        .find(|preset| preset.start == start && preset.end == end)
        .map_or("Custom", |preset| preset.label)
}

fn arrow_end_label(kind: Option<ArrowKind>) -> &'static str {
    ARROW_END_KINDS
        .iter()
        .find(|&&(value, _)| value == kind)
        .map_or("None", |&(_, label)| label)
}

fn arrow_size_label(style: Option<ArrowStyle>) -> &'static str {
    let Some(style) = style else {
        return "Medium";
    };
    ARROW_SIZES
        .iter()
        .find(|&&(width, length, _)| width == style.width() && length == style.length())
        .map_or("Medium", |&(_, _, label)| label)
}

fn arrow_end_param(kind: Option<ArrowKind>, width: ArrowSize, length: ArrowSize) -> Value {
    match kind {
        None => json!("none"),
        Some(kind) => json!({
            "kind": kind.ooxml(),
            "width": width.ooxml(),
            "length": length.ooxml(),
        }),
    }
}

#[derive(Clone, Copy)]
struct ArrowEnd {
    id: &'static str,
    title: &'static str,
    key: &'static str,
    is_start: bool,
    current: Option<ArrowStyle>,
}

fn arrow_end_picker<Editor: crate::Host>(
    end: ArrowEnd,
    target: Target,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let current_kind = end.current.map(ArrowStyle::kind);
    let current_width = end.current.map_or(ArrowSize::Medium, ArrowStyle::width);
    let current_length = end.current.map_or(ArrowSize::Medium, ArrowStyle::length);
    let label = arrow_end_label(current_kind);
    let fg = c.fg;
    let preview = move |kind| {
        if end.is_start {
            arrow_sample(kind, None, fg)
        } else {
            arrow_sample(None, kind, fg)
        }
    };
    let editor = cx.weak_entity();
    ::ui::Button::new(end.id, format!("{}, {label}", end.title))
        .debug_selector(move || end.id.into())
        .outline()
        .tip(end.title)
        .w_full()
        .h(px(32.))
        .px(px(7.))
        .gap(px(6.))
        .justify_between()
        .enabled(enabled)
        .child(preview(current_kind))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12.).text_color(c.muted))
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label(end.title);
            for (kind, name) in ARROW_END_KINDS {
                let editor = editor.clone();
                let target = target.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        row()
                            .flex_1()
                            .gap(px(8.))
                            .items_center()
                            .child(preview(kind))
                            .child(name)
                    })
                    .accessibility_label(name)
                    .checked(kind == current_kind)
                    .on_click(move |_, w, cx| {
                        let command = Paint::Outline.command();
                        _ = editor.update(cx, |editor, cx| {
                            if target.matches(editor, command) {
                                let params = json!({
                                    (end.key): arrow_end_param(kind, current_width, current_length),
                                });
                                editor.run_word(
                                    command,
                                    outline_params(
                                        params,
                                        kind.is_some().then_some(restore_color).flatten(),
                                    ),
                                    w,
                                    cx,
                                );
                            }
                        });
                    }),
                );
            }
            menu
        })
}

fn arrow_size_picker<Editor: crate::Host>(
    end: ArrowEnd,
    target: Target,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let label = arrow_size_label(end.current);
    let editor = cx.weak_entity();
    let active = enabled && end.current.is_some();
    ::ui::Button::new(end.id, format!("{}, {label}", end.title))
        .debug_selector(move || end.id.into())
        .outline()
        .tip(end.title)
        .w_full()
        .h(px(32.))
        .px(px(7.))
        .gap(px(6.))
        .justify_between()
        .enabled(active)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12.).text_color(c.muted))
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label(end.title);
            let Some(style) = end.current else {
                return menu;
            };
            for (width, length, name) in ARROW_SIZES {
                let editor = editor.clone();
                let target = target.clone();
                let checked = style.width() == width && style.length() == length;
                menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(
                    move |_, w, cx| {
                        let command = Paint::Outline.command();
                        _ = editor.update(cx, |editor, cx| {
                            if target.matches(editor, command) {
                                let params = json!({
                                    (end.key): arrow_end_param(Some(style.kind()), width, length),
                                });
                                editor.run_word(
                                    command,
                                    outline_params(params, restore_color),
                                    w,
                                    cx,
                                );
                            }
                        });
                    },
                ));
            }
            menu
        })
}

fn arrow_picker<Editor: crate::Host>(
    target: Target,
    current_start: Option<ArrowKind>,
    current_end: Option<ArrowKind>,
    restore_color: Option<Rgb>,
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let label = arrow_label(current_start, current_end);
    let editor = cx.weak_entity();
    ::ui::Button::new("word-shape-arrows", format!("Outline arrows, {label}"))
        .debug_selector(|| "word-shape-arrows".into())
        .outline()
        .tip("Outline arrows")
        .w_full()
        .h(px(32.))
        .px(px(7.))
        .gap(px(6.))
        .justify_between()
        .enabled(enabled)
        .child(arrow_sample(current_start, current_end, c.fg))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12.).text_color(c.muted))
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label("Outline arrows");
            for preset in ARROW_PRESETS {
                let editor = editor.clone();
                let target = target.clone();
                let checked = current_start == preset.start && current_end == preset.end;
                let has_head = preset.start.is_some() || preset.end.is_some();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        row()
                            .flex_1()
                            .gap(px(8.))
                            .items_center()
                            .child(arrow_sample(preset.start, preset.end, c.fg))
                            .child(preset.label)
                    })
                    .accessibility_label(preset.label)
                    .checked(checked)
                    .on_click(move |_, w, cx| {
                        let command = Paint::Outline.command();
                        _ = editor.update(cx, |editor, cx| {
                            if target.matches(editor, command) {
                                let params = json!({
                                    "startArrow": preset.start.map_or("none", ArrowKind::ooxml),
                                    "endArrow": preset.end.map_or("none", ArrowKind::ooxml),
                                });
                                editor.run_word(
                                    command,
                                    outline_params(
                                        params,
                                        has_head.then_some(restore_color).flatten(),
                                    ),
                                    w,
                                    cx,
                                );
                            }
                        });
                    }),
                );
            }
            menu
        })
}

impl WordTab {
    pub(in crate::word) fn remember_shape_color(&mut self, color: Rgb) {
        let recent = &mut self.shapes.recent_colors;
        recent.retain(|entry| *entry != color);
        recent.insert(0, color);
        recent.truncate(RECENT_LIMIT);
    }

    fn selection_supports_arrows(&self, primary: &InlineObject) -> bool {
        if skaf_docs::placement::shape_supports_arrows(primary) {
            return true;
        }
        self.session.also_selected.iter().any(|pos| {
            self.session
                .doc
                .para_at(pos)
                .and_then(|para| para.object_at(pos.off))
                .is_some_and(skaf_docs::placement::shape_supports_arrows)
        })
    }

    pub(in crate::word) fn shape_appearance<Editor: crate::Host>(
        &self,
        c: Colors,
        cx: &Context<Editor>,
        weight: ::ui::NumberControl,
        opacity: Option<Div>,
        tab: Option<WordId>,
    ) -> Div {
        let Some((
            pos,
            object @ InlineObject::Shape {
                kind,
                fill,
                stroke,
                stroke_width,
                effects,
                extra,
                story,
                ..
            },
        )) = self.drawing_frame_selection()
        else {
            return div();
        };
        let target = Target {
            tab,
            pos,
            also_selected: self.session.also_selected.clone(),
            document: self.session.document_id(),
        };
        let colors = PaletteColors {
            theme: font_color::theme_row(&self.session.doc.settings.theme_colors, 0),
            recent: self.shapes.recent_colors.clone(),
        };
        let property_label = |label: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(c.muted)
                .child(label)
        };
        let outline_enabled = self.command_enabled(Paint::Outline.command());
        let outline = extra
            .outline_fill
            .clone()
            .or_else(|| stroke.map(Fill::solid));
        let restore_outline = outline.is_none().then_some(if story.is_some() {
            Rgb::BLACK
        } else {
            DEFAULT_OUTLINE
        });
        let has_interior = skaf_docs::placement::shape_has_interior(object);
        let supports_arrows = self.selection_supports_arrows(object);
        let current_start_style = extra.arrow_start.then_some(extra.start_style);
        let current_end_style = extra.arrow_end.then_some(extra.end_style);
        let current_start_arrow = current_start_style.map(ArrowStyle::kind);
        let current_end_arrow = current_end_style.map(ArrowStyle::kind);
        let toggle = |id, label, key: &'static str, active, default_value: serde_json::Value| {
            let target = target.clone();
            ::ui::Checkbox::new(
                id,
                label,
                active,
                cx.listener(move |editor, checked: &bool, w, cx| {
                    let command = "shape.effects";
                    if target.matches(editor, command) {
                        let value = if *checked {
                            default_value.clone()
                        } else {
                            serde_json::Value::Null
                        };
                        editor.run_word(command, json!({(key): value}), w, cx);
                    }
                }),
            )
            .enabled(self.command_enabled("shape.effects"))
            .h(px(29.))
        };
        col()
            .w_full()
            .text_size(px(12.))
            .when(has_interior, |body| {
                body.child(
                    row()
                        .gap(px(6.))
                        .pr(px(6.))
                        .when(opacity.is_none(), |row| row.pb(px(6.)))
                        .child(property_label("Fill"))
                        .child(div().w(CONTROL_WIDTH).min_w_0().child(picker(
                            Paint::Fill,
                            fill.clone(),
                            target.clone(),
                            colors.clone(),
                            self.command_enabled(Paint::Fill.command()),
                            c,
                            cx,
                        ))),
                )
            })
            .when_some(opacity, |body, opacity| {
                body.child(
                    row()
                        .pr(px(6.))
                        .child(property_label("Fill opacity"))
                        .child(opacity.w(CONTROL_WIDTH)),
                )
            })
            .child(
                row()
                    .gap(px(6.))
                    .pr(px(6.))
                    .child(property_label("Outline"))
                    .child(div().w(CONTROL_WIDTH).min_w_0().child(picker(
                        Paint::Outline,
                        outline,
                        target.clone(),
                        colors,
                        outline_enabled,
                        c,
                        cx,
                    ))),
            )
            .child(
                row()
                    .gap(px(6.))
                    .pr(px(6.))
                    .child(property_label("Weight"))
                    .child(
                        div().w(CONTROL_WIDTH).min_w_0().child(
                            weight
                                .trailing(outline_presets(
                                    target.clone(),
                                    *stroke_width,
                                    restore_outline,
                                    outline_enabled,
                                    c,
                                    cx,
                                ))
                                .build()
                                .mx(px(-::ui::FIELD_GUTTER))
                                .debug_selector(|| "word-shape-weight".into()),
                        ),
                    ),
            )
            .child(
                row()
                    .gap(px(6.))
                    .pr(px(6.))
                    .child(property_label("Compound"))
                    .child(div().w(CONTROL_WIDTH).min_w_0().child(compound_picker(
                        target.clone(),
                        extra.compound,
                        restore_outline,
                        outline_enabled,
                        c,
                        cx,
                    ))),
            )
            .child(
                row()
                    .pt(px(6.))
                    .gap(px(6.))
                    .pr(px(6.))
                    .child(property_label("Dashes"))
                    .child(div().w(CONTROL_WIDTH).min_w_0().child(dash_picker(
                        target.clone(),
                        extra.dash.clone(),
                        extra.cap,
                        restore_outline,
                        outline_enabled,
                        c,
                        cx,
                    ))),
            )
            .child(
                row()
                    .pt(px(6.))
                    .gap(px(6.))
                    .pr(px(6.))
                    .child(property_label("Cap"))
                    .child(div().w(CONTROL_WIDTH).min_w_0().child(cap_picker(
                        target.clone(),
                        extra.cap,
                        restore_outline,
                        outline_enabled,
                        c,
                        cx,
                    ))),
            )
            .when(supports_arrows, |body| {
                body.child(
                    row()
                        .pt(px(6.))
                        .gap(px(6.))
                        .pr(px(6.))
                        .child(property_label("Arrows"))
                        .child(div().w(CONTROL_WIDTH).min_w_0().child(arrow_picker(
                            target.clone(),
                            current_start_arrow,
                            current_end_arrow,
                            restore_outline,
                            outline_enabled,
                            c,
                            cx,
                        ))),
                )
                .child(
                    row()
                        .pt(px(6.))
                        .gap(px(6.))
                        .pr(px(6.))
                        .child(property_label("Begin arrow"))
                        .child(div().w(CONTROL_WIDTH).min_w_0().child(arrow_end_picker(
                            ArrowEnd {
                                id: "word-shape-begin-arrow",
                                title: "Begin arrow type",
                                key: "startArrow",
                                is_start: true,
                                current: current_start_style,
                            },
                            target.clone(),
                            restore_outline,
                            outline_enabled,
                            c,
                            cx,
                        ))),
                )
                .child(
                    row()
                        .pt(px(6.))
                        .gap(px(6.))
                        .pr(px(6.))
                        .child(property_label("Begin size"))
                        .child(div().w(CONTROL_WIDTH).min_w_0().child(arrow_size_picker(
                            ArrowEnd {
                                id: "word-shape-begin-arrow-size",
                                title: "Begin arrow size",
                                key: "startArrow",
                                is_start: true,
                                current: current_start_style,
                            },
                            target.clone(),
                            restore_outline,
                            outline_enabled,
                            c,
                            cx,
                        ))),
                )
                .child(
                    row()
                        .pt(px(6.))
                        .gap(px(6.))
                        .pr(px(6.))
                        .child(property_label("End arrow"))
                        .child(div().w(CONTROL_WIDTH).min_w_0().child(arrow_end_picker(
                            ArrowEnd {
                                id: "word-shape-end-arrow",
                                title: "End arrow type",
                                key: "endArrow",
                                is_start: false,
                                current: current_end_style,
                            },
                            target.clone(),
                            restore_outline,
                            outline_enabled,
                            c,
                            cx,
                        ))),
                )
                .child(
                    row()
                        .pt(px(6.))
                        .gap(px(6.))
                        .pr(px(6.))
                        .child(property_label("End size"))
                        .child(div().w(CONTROL_WIDTH).min_w_0().child(arrow_size_picker(
                            ArrowEnd {
                                id: "word-shape-end-arrow-size",
                                title: "End arrow size",
                                key: "endArrow",
                                is_start: false,
                                current: current_end_style,
                            },
                            target.clone(),
                            restore_outline,
                            outline_enabled,
                            c,
                            cx,
                        ))),
                )
            })
            .when(*kind != ShapeKind::Freeform, |body| {
                body.child(
                    col()
                        .pt(px(8.))
                        .pr(px(6.))
                        .gap(px(2.))
                        .child(div().text_color(c.muted).child("Effects"))
                        .child(
                            row()
                                .flex_wrap()
                                .justify_between()
                                .gap(px(8.))
                                .child(toggle(
                                    "word-shape.effects-0",
                                    "Shadow",
                                    "shadow",
                                    effects.shadow.is_some(),
                                    json!("offsetBottomRight"),
                                ))
                                .child(toggle(
                                    "word-shape.effects-1",
                                    "Glow",
                                    "glow",
                                    effects.glow.is_some(),
                                    json!(5),
                                ))
                                .child(toggle(
                                    "word-shape.effects-2",
                                    "Soft edges",
                                    "softEdge",
                                    effects.soft_edge.is_some(),
                                    json!(3),
                                )),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ArrowKind, ArrowSize, ArrowStyle, DEFAULT_OUTLINE, LineCap, LineCompound, LineDash,
        arrow_end_label, arrow_end_param, arrow_label, arrow_size_label, cap_label, compound_label,
        dash_face, outline_params,
    };
    use serde_json::json;

    #[test]
    fn dash_presets_distinguish_round_and_square_dots_and_preserve_fallbacks() {
        assert_eq!(dash_face(&LineDash::Solid, LineCap::Flat).0, "Solid");
        assert_eq!(
            dash_face(&LineDash::SystemDot, LineCap::Round).0,
            "Round dot"
        );
        assert_eq!(
            dash_face(&LineDash::SystemDot, LineCap::Flat).0,
            "Square dot"
        );
        assert_eq!(
            dash_face(&LineDash::LongDashDotDot, LineCap::Flat).0,
            "Long dash dot dot"
        );
        assert_eq!(
            dash_face(&LineDash::Custom(vec![(100_000, 100_000)]), LineCap::Flat).0,
            "Custom"
        );
    }

    #[test]
    fn arrow_labels_and_outline_color_restoration_match_presets() {
        assert_eq!(arrow_label(None, None), "None");
        assert_eq!(arrow_label(None, Some(ArrowKind::Triangle)), "End arrow");
        assert_eq!(
            arrow_label(Some(ArrowKind::Oval), Some(ArrowKind::Triangle)),
            "Oval to arrow"
        );
        assert_eq!(
            arrow_label(Some(ArrowKind::Diamond), Some(ArrowKind::Oval)),
            "Custom"
        );
        assert_eq!(
            outline_params(json!({"width": 2.25}), Some(DEFAULT_OUTLINE)),
            json!({"width": 2.25, "color": "0E405A"})
        );
        assert_eq!(
            outline_params(json!({"width": 2.25}), None),
            json!({"width": 2.25})
        );
    }

    #[test]
    fn compound_cap_and_arrow_end_helpers_match_word_options() {
        assert_eq!(compound_label(LineCompound::Single), "Single");
        assert_eq!(compound_label(LineCompound::ThickThin), "Thick thin");
        assert_eq!(compound_label(LineCompound::Triple), "Triple");
        assert_eq!(cap_label(LineCap::Flat), "Flat");
        assert_eq!(cap_label(LineCap::Round), "Round");
        assert_eq!(cap_label(LineCap::Square), "Square");
        assert_eq!(arrow_end_label(None), "None");
        assert_eq!(arrow_end_label(Some(ArrowKind::Stealth)), "Stealth arrow");
        assert_eq!(arrow_size_label(None), "Medium");
        assert_eq!(
            arrow_size_label(Some(ArrowStyle::new(
                ArrowKind::Triangle,
                ArrowSize::Large,
                ArrowSize::Small
            ))),
            "Wide · Short"
        );
        assert_eq!(
            arrow_end_param(None, ArrowSize::Large, ArrowSize::Large),
            json!("none")
        );
        assert_eq!(
            arrow_end_param(Some(ArrowKind::Oval), ArrowSize::Small, ArrowSize::Large),
            json!({"kind": "oval", "width": "sm", "length": "lg"})
        );
    }
}
