//! Compact fill, outline and effect controls for the selected shape.
use super::*;
use ::ui::surface::SurfaceExt as _;
use gpui_component::{
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::{Popover, PopoverState},
};
use skaf_docs::doc::{fill::Fill, props::Rgb};
use std::hash::{DefaultHasher, Hash, Hasher};

const CONTROL_WIDTH: Pixels = px(180.);
const NUMBER_WIDTH: Pixels = px(102.);
const PRESET_WIDTH: Pixels = px(24.);
const CONTROL_GAP: Pixels = px(2.);
const RECENT_LIMIT: usize = 6;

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
    fn matches(&self, editor: &Editor, command: &str) -> bool {
        editor.words.active == self.tab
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

#[derive(Clone)]
struct ColorChoice {
    paint: Paint,
    target: Target,
    editor: WeakEntity<Editor>,
    popup: WeakEntity<PopoverState>,
}

impl ColorChoice {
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
        .when(matches!(paint, Paint::Fill), |b| {
            b.child(div().flex_1().min_w_0().truncate().child(label))
        })
        .child(icon("chevron-down", 12.).text_color(c.muted))
}

fn palette(
    choice: ColorChoice,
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

fn picker(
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
            return container.child(trigger);
        }
        let expanded = matches!(paint, Paint::Fill);
        let mut hash = DefaultHasher::new();
        target.hash(&mut hash);
        container.child(
            Popover::new((paint.trigger(), hash.finish()))
                .anchor(Anchor::TopRight)
                .px(px(15.))
                .py(px(10.))
                .rounded(px(14.))
                .trigger(trigger.when(expanded, |b| b.w_full()))
                .when(expanded, |popover| {
                    popover.trigger_style(StyleRefinement::default().w_full())
                })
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

fn outline_presets(
    target: Target,
    current: f32,
    enabled: bool,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let editor = cx.weak_entity();
    ::ui::Button::new("word-shape-outline-presets", "Outline weight presets")
        .tool_icon("chevron-down", "Outline weight presets")
        .size(PRESET_WIDTH)
        .enabled(enabled)
        .choice_menu(move |mut menu, _, _| {
            menu = menu.accessibility_label("Outline weight presets");
            for width in [0.5_f32, 1., 2., 3., 5.] {
                let editor = editor.clone();
                let target = target.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{width} pt"))
                        .checked((width - current).abs() < 0.01)
                        .on_click(move |_, w, cx| {
                            let command = Paint::Outline.command();
                            _ = editor.update(cx, |editor, cx| {
                                if target.matches(editor, command) {
                                    editor.run_word(command, json!({"width": width}), w, cx);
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

    pub(in crate::word) fn shape_appearance(
        &self,
        c: Colors,
        cx: &Context<Editor>,
        weight: Div,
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
            .when(skaf_docs::placement::shape_has_interior(object), |body| {
                body.child(
                    row()
                        .gap(px(6.))
                        .pr(px(6.))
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
            .child(
                row()
                    .gap(px(6.))
                    .pr(px(6.))
                    .child(property_label("Outline"))
                    .child(
                        row()
                            .w(CONTROL_WIDTH)
                            .gap(CONTROL_GAP)
                            .justify_end()
                            .child(picker(
                                Paint::Outline,
                                outline,
                                target.clone(),
                                colors,
                                outline_enabled,
                                c,
                                cx,
                            ))
                            .child(weight.w(NUMBER_WIDTH))
                            .child(outline_presets(
                                target.clone(),
                                *stroke_width,
                                outline_enabled,
                                cx,
                            )),
                    ),
            )
            .when_some(opacity, |body, opacity| {
                body.child(
                    row()
                        .pr(px(6.))
                        .child(property_label("Fill opacity"))
                        .child(opacity.w(CONTROL_WIDTH)),
                )
            })
            .when(*kind != ShapeKind::Freeform, |body| {
                body.child(
                    col()
                        .pt(px(4.))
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
