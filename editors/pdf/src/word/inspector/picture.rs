//! Contextual properties, adjustments and layers for Word pictures.
use super::*;
use skaf_docs::doc::para::InlineObject;

use gpui_component::slider::{SliderEvent, SliderState};
mod adjust;
mod arrange;

#[derive(Default, Clone, Copy, PartialEq)]
pub(in crate::word) enum PictureView {
    #[default]
    Properties,
    Adjustments,
    Layers,
}

#[derive(Clone, Copy)]
enum Property {
    Width,
    Height,
    Angle,
    Alt,
    Crop(usize),
}

use Property::*;

const PROPERTIES: [Property; 8] = [
    Width,
    Height,
    Angle,
    Alt,
    Crop(0),
    Crop(1),
    Crop(2),
    Crop(3),
];

impl Property {
    fn command(self) -> &'static str {
        match self {
            Width | Height => "picture.size",
            Angle => "arrange.rotation",
            Alt => "object.altText",
            Crop(_) => "picture.crop",
        }
    }

    fn params(self, input: &str, form: &PictureInputs) -> Option<Value> {
        let number = |text: &str| text.trim().parse::<f32>().ok().filter(|x| x.is_finite());
        match self {
            Width | Height => {
                let input = input.trim();
                let (text, factor) = [
                    ("pt", 1.),
                    ("cm", 72. / 2.54),
                    ("mm", 72. / 25.4),
                    ("in", 72.),
                    ("\"", 72.),
                ]
                .into_iter()
                .find_map(|(suffix, factor)| input.strip_suffix(suffix).map(|n| (n, factor)))
                .unwrap_or((input, form.unit));
                let pt = number(text)? * factor;
                let key = if matches!(self, Width) {
                    "width"
                } else {
                    "height"
                };
                (1.0..=4000.)
                    .contains(&pt)
                    .then(|| json!({(key):pt, "lockAspect":form.lock}))
            }
            Angle => Some(json!({"degrees":number(input.trim_end_matches('°'))?.rem_euclid(360.)})),
            Alt => Some(json!({"text":input})),
            Crop(edge) => {
                let mut crop = form.crop;
                crop[edge] = number(input.trim_end_matches('%'))? / 100.;
                (crop[edge] >= 0. && crop[edge] + crop[(edge + 2) % 4] <= 0.95)
                    .then(|| form.crop_params(crop))
            }
        }
    }
}

pub(in crate::word) struct PictureInputs {
    pos: Pos,
    revision: u64,
    fields: [Entity<InputState>; 8],
    original: [String; 8],
    unit: f32,
    crop: [f32; 4],
    full: [f32; 2],
    lock: bool,
    source: Option<String>,
    sliders: [Entity<SliderState>; 3],
    pending: Option<Value>,
    preview: Option<Rc<WordPreview>>,
}

impl PictureInputs {
    // Keep the source scale when trimming a side. Only the visible frame shrinks.
    fn crop_params(&self, [left, top, right, bottom]: [f32; 4]) -> Value {
        json!({"left":left, "top":top, "right":right, "bottom":bottom,
            "width": self.full[0]*(1.-left-right), "height": self.full[1]*(1.-top-bottom)})
    }

    fn ratio(&self, ratio: f32) -> Value {
        let aspect = self.full[0] / self.full[1];
        let x = (1. - ratio / aspect).max(0.) / 2.;
        let y = (1. - aspect / ratio).max(0.) / 2.;
        self.crop_params([x, y, x, y])
    }

    pub(in crate::word) fn sync(tab: &mut WordTab, w: &mut Window, cx: &mut Context<Editor>) {
        let Some((pos, object)) = skaf_docs::object_selection(&tab.session) else {
            return;
        };
        let Some((width, height, float)) = object.frame() else {
            return;
        };
        let revision = tab.session.rev();
        let units = tab.session.units();
        let unit = units.pt_per_unit();
        let old = tab.picture.inputs.as_ref().filter(|form| form.pos == pos);
        if old.is_some_and(|form| form.revision == revision && form.unit == unit) {
            return;
        }
        let lock = old.is_none_or(|form| form.lock);
        let (crop, source) = if let InlineObject::Image { media, crop, .. } = object {
            let pixels = tab
                .session
                .doc
                .media
                .get(media)
                .and_then(|data| skaf_docs::render::image_size(data));
            (
                *crop,
                Some(pixels.map_or_else(|| "Picture".into(), |(x, y)| format!("{x} × {y} px"))),
            )
        } else {
            if tab.picture.view == PictureView::Adjustments {
                tab.picture.view = PictureView::Layers;
            }
            ([0.; 4], None)
        };
        let corrections = match object {
            InlineObject::Image { fx, .. } => [fx.bright, fx.contrast, fx.transparency],
            _ => [0; 3],
        };
        let alt = object.alt_text().to_owned();
        let degrees = float.spin().deg;
        let (width, height) = tab
            .session
            .layout()
            .object(&pos, tab.session.page_hint)
            .map_or((width, height), |hit| (hit.rect.w, hit.rect.h));
        let full = [
            width / (1. - crop[0] - crop[2]).max(0.05),
            height / (1. - crop[1] - crop[3]).max(0.05),
        ];
        let original = PROPERTIES.map(|property| match property {
            Width => units.number(width, '.'),
            Height => units.number(height, '.'),
            Angle => format!("{degrees:.2}"),
            Alt => alt.clone(),
            Crop(i) => format!("{:.2}", crop[i] * 100.),
        });
        let fields = std::array::from_fn(|i| {
            let field = cx.new(|cx| InputState::new(w, cx).default_value(original[i].clone()));
            cx.subscribe_in(&field, w, move |editor, field, event, w, cx| {
                let Some(tab) = editor.word() else { return };
                let Some(form) = &tab.picture.inputs else {
                    return;
                };
                let property = PROPERTIES[i];
                if field != &form.fields[i]
                    || tab.session.rev() != form.revision
                    || skaf_docs::object_selection(&tab.session).is_none_or(|(p, _)| p != form.pos)
                    || !tab.command_enabled(property.command())
                    || !tab.inspector
                    || tab.panel != Picture
                {
                    return;
                }
                match event {
                    InputEvent::Focus => field.update(cx, |input, cx| input.select_all(w, cx)),
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let enter = matches!(event, InputEvent::PressEnter { .. });
                        let text = field.read(cx).value();
                        if text.as_str() == form.original[i] {
                            if enter {
                                w.focus(&editor.focus, cx);
                            }
                            return;
                        }
                        if let Some(params) = property.params(&text, form) {
                            editor.apply_word(property.command(), params, enter, w, cx);
                        } else {
                            field.update(cx, |input, cx| {
                                input.set_value(form.original[i].clone(), w, cx)
                            });
                            editor.message(
                                match property {
                                    Angle => "Enter an angle in degrees.",
                                    Crop(_) => "Keep at least 5% of the picture on each axis.",
                                    _ => "Enter a size between 1 and 4,000 points.",
                                },
                                cx,
                            );
                        }
                    }
                    _ => {}
                }
                cx.notify();
            })
            .detach();
            field
        });
        let sliders = std::array::from_fn(|i| {
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(if i == 2 { 0. } else { -100. })
                    .max(100.)
                    .step(1.)
                    .default_value(corrections[i] as f32 / 1000.)
            });
            cx.subscribe_in(&slider, w, move |editor, slider, event, w, cx| {
                let Some(tab) = editor.word_mut() else { return };
                if tab.picture.view != PictureView::Adjustments
                    || !tab.inspector
                    || tab.panel != Picture
                    || !tab.command_enabled("picture.adjust")
                {
                    return;
                }
                let Some(form) = tab.picture.inputs.as_mut() else {
                    return;
                };
                if &form.sliders[i] != slider
                    || form.revision != tab.session.rev()
                    || skaf_docs::object_selection(&tab.session)
                        .is_none_or(|(pos, _)| pos != form.pos)
                {
                    return;
                }
                form.preview = None;
                match event {
                    SliderEvent::Change(value) => {
                        let key = ["brightness", "contrast", "transparency"][i];
                        form.pending = Some(json!({"field":key, "percent":value.end()}));
                    }
                    SliderEvent::Release(_) => {
                        if let Some(params) = form.pending.take() {
                            editor.apply_word("picture.adjust", params, false, w, cx);
                        }
                    }
                }
                cx.notify();
            })
            .detach();
            slider
        });
        tab.picture.inputs = Some(Self {
            sliders,
            pending: None,
            preview: None,
            pos,
            revision,
            fields,
            original,
            unit,
            crop,
            full,
            lock,
            source,
        });
    }
}

impl WordTab {
    pub(in crate::word) fn adjustment_preview(&mut self) -> Option<Rc<WordPreview>> {
        if self.panel != Picture || !self.inspector || self.picture.view != PictureView::Adjustments
        {
            return None;
        }
        let form = self.picture.inputs.as_mut()?;
        let params = form.pending.as_ref()?;
        if form.preview.is_none() {
            let (doc, selection, layout) = self.session.preview_layout("picture.adjust", params)?;
            form.preview = Some(Rc::new(WordPreview {
                doc,
                selection,
                layout,
            }));
        }
        form.preview.clone()
    }
}

impl Editor {
    pub(super) fn picture_tabs(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        row()
            .border_b_1()
            .border_color(c.line)
            .px(px(8.))
            .flex_none()
            .children(
                [
                    (
                        PictureView::Properties,
                        "word-picture-properties",
                        "Properties",
                    ),
                    (
                        PictureView::Adjustments,
                        "word-picture-adjust",
                        "Adjustments",
                    ),
                    (PictureView::Layers, "word-picture-layers", "Layers"),
                ]
                .into_iter()
                .map(|(view, id, label)| {
                    let active = tab.picture.view == view;
                    div()
                        .border_b_2()
                        .border_color(if active { c.fg } else { rgba(0) })
                        .child(
                            action_button(
                                id,
                                label,
                                cx.listener(move |editor, _, _, cx| {
                                    if let Some(tab) = editor.word_mut() {
                                        tab.picture.view = view;
                                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                                        cx.notify();
                                    }
                                }),
                            )
                            .debug_selector(move || id.into())
                            .enabled(
                                view != PictureView::Adjustments
                                    || tab
                                        .picture
                                        .inputs
                                        .as_ref()
                                        .is_some_and(|form| form.source.is_some()),
                            )
                            .h(px(32.))
                            .px(px(8.))
                            .text_size(px(12.))
                            .text_color(if active { c.fg } else { c.muted })
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                        )
                }),
            )
    }

    pub(super) fn word_picture_controls(
        &self,
        tab: &WordTab,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let Some(form) = &tab.picture.inputs else {
            return div();
        };
        let section = |id: &'static str, title: &'static str, contents: Div| {
            let open = tab.picture.toggled.contains(id) == (id == "word-picture-crop");
            col()
                .flex_none()
                .border_b_1()
                .border_color(c.line)
                .child(
                    action_button(
                        id,
                        title,
                        cx.listener(move |editor, _, _, cx| {
                            if let Some(tab) = editor.word_mut() {
                                if !tab.picture.toggled.remove(id) {
                                    tab.picture.toggled.insert(id);
                                }
                                cx.notify();
                            }
                        }),
                    )
                    .debug_selector(move || id.into())
                    .expanded(open)
                    .h(px(36.))
                    .w_full()
                    .gap(px(6.))
                    .justify_start()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        13.,
                    ))
                    .child(title),
                )
                .when(open, |s| s.child(contents.px(px(6.)).pb(px(12.))))
        };
        let body = col()
            .debug_selector(|| "word-picture-format".into())
            .flex_none()
            .text_size(px(13.));
        match tab.picture.view {
            PictureView::Layers => {
                return body.child(section(
                    "word-picture-selection",
                    "Selection",
                    arrange::layers(self, tab, c, cx),
                ));
            }
            PictureView::Adjustments => {
                return body
                    .child(section(
                        "word-picture-styles",
                        "Styles & border",
                        adjust::styles(self, tab, c, cx),
                    ))
                    .child(section(
                        "word-picture-adjustments",
                        "Image adjustments",
                        adjust::adjustments(self, tab, c, cx),
                    ));
            }
            PictureView::Properties => {}
        }
        let entry = |i: usize, id: &'static str, label: &str| {
            let input = &form.fields[i];
            let property = PROPERTIES[i];
            let text = input.read(cx).value();
            let invalid =
                text.as_str() != form.original[i] && property.params(&text, form).is_none();
            col()
                .min_w_0()
                .when(!matches!(property, Alt), |s| s.flex_1())
                .child(
                    div()
                        .px(px(6.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(label.to_owned()),
                )
                .child(
                    field(input, invalid, |input| {
                        input_height(
                            input
                                .aria_label(label.to_owned())
                                .disabled(!tab.command_enabled(property.command())),
                            px(32.),
                        )
                    })
                    .debug_selector(move || id.into()),
                )
        };
        let lock = action_button(
            "word-picture-lock",
            "Lock aspect ratio",
            cx.listener(|editor, _, _, cx| {
                if let Some(inputs) = editor
                    .word_mut()
                    .and_then(|tab| tab.picture.inputs.as_mut())
                {
                    inputs.lock = !inputs.lock;
                    cx.notify();
                }
            }),
        )
        .enabled(tab.command_enabled("picture.size"))
        .selected(form.lock)
        .debug_selector(|| "word-picture-lock".into())
        .tool_icon(
            if form.lock { "lock" } else { "lock-open" },
            "Lock aspect ratio",
        );
        let turn = |id: &'static str, symbol, label, direction: &'static str| {
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    editor.run_word("arrange.rotate", json!({"direction":direction}), w, cx);
                }),
            )
            .size(px(32.))
            .child(
                icon(symbol, ui::TOOL_ICON_SIZE).when(direction == "flipV", |icon| {
                    icon.rotate(gpui::radians(std::f32::consts::FRAC_PI_2))
                }),
            )
            .tip(label)
            .enabled(tab.command_enabled("arrange.rotate"))
            .debug_selector(move || id.into())
        };
        let unit = match tab.session.units().suffix().trim() {
            "\"" => "in",
            s => s,
        };
        let transform = col()
            .gap(px(4.))
            .child(
                row()
                    .items_end()
                    .child(entry(0, "word-picture-width", &format!("Width ({unit})")))
                    .child(div().pb(px(6.)).child(lock))
                    .child(entry(1, "word-picture-height", &format!("Height ({unit})"))),
            )
            .child(
                row()
                    .items_end()
                    .child(entry(2, "word-picture-angle", "Angle (°)"))
                    .child(
                        row()
                            .pb(px(6.))
                            .child(turn(
                                "word-picture-left",
                                "rotate-ccw",
                                "Rotate left 90°",
                                "left",
                            ))
                            .child(turn(
                                "word-picture-right",
                                "rotate-cw",
                                "Rotate right 90°",
                                "right",
                            ))
                            .child(turn(
                                "word-picture-flip-h",
                                "move-horizontal",
                                "Flip horizontally",
                                "flipH",
                            ))
                            .child(turn(
                                "word-picture-flip-v",
                                "move-horizontal",
                                "Flip vertically",
                                "flipV",
                            )),
                    ),
            );
        body.when_some(form.source.as_ref(), |s, source| {
            s.child(
                row()
                    .h(px(48.))
                    .px(px(6.))
                    .gap(px(6.))
                    .border_b_1()
                    .border_color(c.line)
                    .child(icon("image", 16.).text_color(c.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .child(source.clone()),
                    )
                    .child(
                        action_button(
                            "word-picture-change",
                            "Change picture",
                            cx.listener(|e, _, w, cx| e.pick_word_picture(true, w, cx)),
                        )
                        .enabled(tab.command_enabled("picture.change"))
                        .outline()
                        .h(px(30.))
                        .px(px(8.))
                        .child("Change…"),
                    )
                    .child(
                        action_button(
                            "word-picture-original",
                            "Restore original size",
                            cx.listener(|e, _, w, cx| {
                                e.run_word("picture.size", json!({"original":true}), w, cx)
                            }),
                        )
                        .enabled(tab.command_enabled("picture.size"))
                        .tool_icon("refresh-cw", "Restore original size"),
                    ),
            )
        })
        .child(section("word-picture-transform", "Transform", transform))
        .when(form.source.is_some(), |s| {
            let crop = col()
                .gap(px(4.))
                .child(
                    row()
                        .child(entry(4, "word-picture-crop-left", "Left (%)"))
                        .child(entry(6, "word-picture-crop-right", "Right (%)")),
                )
                .child(
                    row()
                        .child(entry(5, "word-picture-crop-top", "Top (%)"))
                        .child(entry(7, "word-picture-crop-bottom", "Bottom (%)")),
                )
                .child(
                    tool_row().children(
                        [
                            ("1:1", 1.),
                            ("4:3", 4. / 3.),
                            ("16:9", 16. / 9.),
                            ("Reset", 0.),
                        ]
                        .into_iter()
                        .map(|(label, ratio)| {
                            let params = if ratio == 0. {
                                form.crop_params([0.; 4])
                            } else {
                                form.ratio(ratio)
                            };
                            self.word_tool(label, "picture.crop", params, cx)
                                .outline()
                                .debug_selector(move || format!("word-picture-crop-{label}"))
                        }),
                    ),
                );
            s.child(section("word-picture-crop", "Crop", crop))
        })
        .child(section(
            "word-picture-arrange",
            "Arrange",
            arrange::arrange(self, tab, c, cx),
        ))
        .child(section("word-picture-accessibility", "Accessibility", {
            let decorative =
                skaf_docs::object_selection(&tab.session).is_some_and(|(_, o)| o.is_decorative());
            col()
                .gap(px(4.))
                .when(!decorative, |s| {
                    s.child(entry(3, "word-picture-alt", "Alt text"))
                })
                .child(
                    self.word_tool(
                        "Mark as decorative",
                        "object.altText",
                        json!({"decorative":!decorative}),
                        cx,
                    )
                    .selected(decorative)
                    .debug_selector(|| "word-picture-decorative".into()),
                )
        }))
    }
}

#[cfg(test)]
impl WordTab {
    pub(crate) fn preview_adjustments(&mut self) -> Option<[i32; 3]> {
        let frame = self.adjustment_preview()?;
        let pos = frame.selection.ordered().0;
        let InlineObject::Image { fx, .. } = frame.doc.para_at(&pos)?.object_at(pos.off)? else {
            return None;
        };
        Some([fx.bright, fx.contrast, fx.transparency])
    }

    pub(crate) fn preview_picture_view(&mut self, name: &str) {
        self.picture.view = match name {
            "docs-picture-adjust" => PictureView::Adjustments,
            "docs-picture-layers" => PictureView::Layers,
            _ => PictureView::Properties,
        };
    }
}
