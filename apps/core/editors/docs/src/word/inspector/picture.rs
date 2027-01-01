//! Contextual properties, adjustments and layers for Word pictures.
use super::*;
use skaf_docs::doc::{fill::Fill, para::InlineObject, props::Rgb};

use gpui_component::slider::{Slider, SliderEvent, SliderState};
pub(crate) mod adjust;
pub(crate) mod appearance;
pub(crate) mod arrange;
pub(crate) mod cropping;

fn picture_choice(
    id: &'static str,
    label: impl Into<SharedString>,
    symbol: &str,
    text: &'static str,
) -> Button {
    Button::new(id, label)
        .outline()
        .h(px(32.))
        .px(px(8.))
        .gap(px(7.))
        .child(icon(symbol, 18.))
        .child(div().min_w_0().flex_1().truncate().child(text))
        .child(icon("chevron-down", 13.))
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(in crate::word) enum PictureView {
    #[default]
    Properties,
    Adjustments,
    Layers,
}

impl PictureView {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Properties => "Properties",
            Self::Adjustments => "Adjustments",
            Self::Layers => "Layers",
        }
    }
}

#[derive(Clone, Copy)]
enum Property {
    Width,
    Height,
    Angle,
    Alt,
    Crop(usize),
    X,
    Y,
    Weight,
    FillOpacity,
    Adjustment(usize),
}

use Property::*;

enum PictureEdit {
    Command(Value),
    Offset(usize, f32),
}

// Pictures and shapes share frame fields and append their own appearance fields.
const FRAME_X: usize = 8;
const FRAME_Y: usize = 9;
const ADJUST_START: usize = FRAME_PROPERTIES.len();
const SHAPE_WEIGHT: usize = FRAME_PROPERTIES.len();
const SHAPE_OPACITY: usize = SHAPE_WEIGHT + 1;
const FRAME_PROPERTIES: [Property; 10] = [
    Width,
    Height,
    Angle,
    Alt,
    Crop(0),
    Crop(1),
    Crop(2),
    Crop(3),
    X,
    Y,
];
const ADJUST_KEYS: [&str; 3] = ["brightness", "contrast", "transparency"];

fn adjustment_min(i: usize) -> f32 {
    if i == 2 { 0. } else { -100. }
}

struct PictureField {
    property: Property,
    original: String,
    input: Entity<InputState>,
}

impl Property {
    fn command(self, chart: bool) -> &'static str {
        match self {
            Width | Height if chart => "arrange.bounds",
            Width | Height => "picture.size",
            Angle => "arrange.rotation",
            Alt => "object.altText",
            Crop(_) => "picture.crop",
            X | Y => "arrange.bounds",
            Weight => "shape.outline",
            FillOpacity => "shape.fill",
            Adjustment(_) => "picture.adjust",
        }
    }

    fn step(
        self,
        input: &str,
        original: &str,
        form: &PictureInputs,
        direction: f32,
    ) -> Option<PictureEdit> {
        let current = || {
            self.parse(input, form)
                .or_else(|| self.parse(original, form))
        };
        match self {
            Width | Height => {
                let key = if matches!(self, Width) {
                    "width"
                } else {
                    "height"
                };
                let value = match current() {
                    Some(PictureEdit::Command(params)) => params[key].as_f64()? as f32,
                    _ => 1.,
                };
                let increment = if form.unit >= 12. { 0.1 } else { 1. };
                let points = (value + direction * increment * form.unit).clamp(1., 4000.);
                Some(PictureEdit::Command(
                    json!({(key):points,"lockAspect":form.lock}),
                ))
            }
            X | Y => {
                let PictureEdit::Command(params) = current()? else {
                    return None;
                };
                let key = if matches!(self, X) { "x" } else { "y" };
                let next = (params[key].as_f64()? as f32 + direction).clamp(-4000., 4000.);
                self.position(next, form)
            }
            Weight | FillOpacity => {
                let PictureEdit::Command(params) = current()? else {
                    return None;
                };
                if matches!(self, Weight) {
                    let width =
                        (params["width"].as_f64()? + f64::from(direction) * 0.25).clamp(0., 72.);
                    let mut next = json!({"width":width});
                    if width > 0.
                        && let Some(color) = form.restore_outline
                    {
                        next["color"] = json!(color.hex());
                    }
                    Some(PictureEdit::Command(next))
                } else {
                    let value =
                        (params["transparency"].as_f64()? - f64::from(direction)).clamp(0., 100.);
                    Some(PictureEdit::Command(
                        json!({"color":form.solid?.hex(),"transparency":value}),
                    ))
                }
            }
            Angle => {
                let PictureEdit::Command(params) = current()? else {
                    return None;
                };
                let degrees = (params["degrees"].as_f64()? + f64::from(direction)).rem_euclid(360.);
                Some(PictureEdit::Command(json!({"degrees":degrees})))
            }
            Crop(edge) => {
                let value = match current() {
                    Some(PictureEdit::Offset(_, value)) => value,
                    _ => form.crop[edge],
                };
                let max = (0.95 - form.crop[(edge + 2) % 4]).max(0.);
                let next = (value + direction * 0.01).clamp(0., max);
                Some(PictureEdit::Offset(edge, next))
            }
            Adjustment(i) => {
                let PictureEdit::Command(params) = current()? else {
                    return None;
                };
                let percent =
                    (params["percent"].as_f64()? as f32 + direction).clamp(adjustment_min(i), 100.);
                Some(PictureEdit::Command(
                    json!({"field": ADJUST_KEYS[i], "percent": percent}),
                ))
            }
            Alt => None,
        }
    }

    // The move command takes a pair. Keep the other axis at full layout precision.
    fn position(self, points: f32, form: &PictureInputs) -> Option<PictureEdit> {
        let mut xy = form.position?;
        xy[usize::from(matches!(self, Y))] = points;
        Some(PictureEdit::Command(json!({"x":xy[0], "y":xy[1]})))
    }

    fn parse(self, input: &str, form: &PictureInputs) -> Option<PictureEdit> {
        let number = |text: &str| text.trim().parse::<f32>().ok().filter(|x| x.is_finite());
        let params = match self {
            Width | Height | X | Y => {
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
                if matches!(self, X | Y) {
                    return (-4000.0..=4000.)
                        .contains(&pt)
                        .then(|| self.position(pt, form))
                        .flatten();
                }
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
            Adjustment(i) => {
                let percent = number(input.trim().trim_end_matches('%'))?;
                (adjustment_min(i)..=100.)
                    .contains(&percent)
                    .then(|| json!({"field": ADJUST_KEYS[i], "percent": percent}))
            }
            Weight => {
                let width = number(input.trim().trim_end_matches("pt"))?;
                (0.0..=72.).contains(&width).then(|| {
                    let mut next = json!({"width":width});
                    if width > 0.
                        && let Some(color) = form.restore_outline
                    {
                        next["color"] = json!(color.hex());
                    }
                    next
                })
            }
            FillOpacity => {
                let opacity = number(input.trim().trim_end_matches('%'))?;
                let color = form.solid?.hex();
                (0.0..=100.)
                    .contains(&opacity)
                    .then(|| json!({"color":color, "transparency":100.-opacity}))
            }
            Crop(edge) => {
                let value = number(input.trim().trim_end_matches('%'))? / 100.;
                return (value >= 0. && value + form.crop[(edge + 2) % 4] <= 0.95)
                    .then_some(PictureEdit::Offset(edge, value));
            }
        }?;
        Some(PictureEdit::Command(params))
    }
}

#[derive(Clone, Copy)]
struct AdjustmentDraft {
    field: &'static str,
    percent: f32,
}

impl AdjustmentDraft {
    fn params(self) -> Value {
        json!({"field": self.field, "percent": self.percent})
    }
}

enum Adjustment {
    Idle,
    Draft(AdjustmentDraft),
    Previewed {
        draft: AdjustmentDraft,
        frame: Rc<WordPreview>,
    },
}

impl Adjustment {
    fn finish(&mut self) -> Option<AdjustmentDraft> {
        match std::mem::replace(self, Self::Idle) {
            Self::Idle => None,
            Self::Draft(draft) | Self::Previewed { draft, .. } => Some(draft),
        }
    }
}

pub(in crate::word) struct PictureInputs {
    pub(in crate::word) pos: Pos,
    revision: u64,
    fields: Vec<PictureField>,
    position: Option<[f32; 2]>,
    solid: Option<Rgb>,
    restore_outline: Option<Rgb>,
    opacity_slider: Option<Entity<SliderState>>,
    unit: f32,
    crop: [f32; 4],
    pub(in crate::word) lock: bool,
    chart: bool,
    source: Option<String>,
    sliders: [Entity<SliderState>; 3],
    adjustment: Adjustment,
    appearance: Option<appearance::Inputs>,
}

impl PictureInputs {
    // Keep the numeric editor in sync without replacing a partially typed value.
    fn sync_offsets<Editor: crate::Host>(
        &mut self,
        offsets: [f32; 4],
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        for (edge, value) in offsets.into_iter().enumerate() {
            if self.crop[edge] != value {
                let i = edge + 4;
                self.crop[edge] = value;
                let state = &mut self.fields[i];
                state.original = format!("{:.2}", value * 100.);
                state.input.update(cx, |field, cx| {
                    field.set_value(state.original.clone(), w, cx)
                });
            }
        }
    }

    pub(in crate::word) fn sync<Editor: crate::Host>(
        tab: &mut WordTab,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        let Some((pos, object)) = tab.drawing_frame_selection() else {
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
            if let InlineObject::Image { crop, .. } = object {
                let offsets = tab.crop_offsets().unwrap_or(*crop);
                let look = tab.picture_look();
                if let Some(form) = &mut tab.picture.inputs {
                    form.sync_offsets(offsets, w, cx);
                    if let (Some(fields), Some(look)) = (&mut form.appearance, look) {
                        fields.sync(look.appearance(), w, cx);
                    }
                }
            }
            return;
        }
        let focused = old.and_then(|form| {
            form.fields
                .iter()
                .position(|field| field.input.focus_handle(cx).is_focused(w))
        });
        let appearance_focus = old
            .and_then(|form| form.appearance.as_ref())
            .and_then(|inputs| inputs.focused_field(w, cx));
        let lock = old.is_none_or(|form| form.lock);
        let chart = tab.selected_word_chart().is_some();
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
            ([0.; 4], None)
        };
        let corrections = match object {
            InlineObject::Image { fx, .. } => [fx.bright, fx.contrast, fx.transparency],
            _ => [0; 3],
        };
        let alt = object.alt_text().to_owned();
        let degrees = float.spin().deg;
        let is_shape = matches!(object, InlineObject::Shape { .. });
        let floating = (is_shape || source.is_some() || chart) && object.is_floating();
        let (solid, opacity, weight, restore_outline) = match object {
            InlineObject::Shape {
                fill,
                stroke,
                stroke_width,
                extra,
                story,
                ..
            } => {
                let (color, opacity) = match fill {
                    Some(Fill::Flat(skaf_docs::doc::wordart::ColorOpacity {
                        color,
                        transparency,
                    })) => (Some(*color), 100. - transparency),
                    _ => (None, 0.),
                };
                let restore = (stroke.is_none() && extra.outline_fill.is_none()).then_some(
                    if story.is_some() {
                        Rgb::BLACK
                    } else {
                        Rgb(0x0E, 0x40, 0x5A)
                    },
                );
                (color, opacity, *stroke_width, restore)
            }
            _ => (None, 0., 0., None),
        };
        let hit = tab.session.layout().object(&pos, tab.session.page_hint);
        let position = hit
            .as_ref()
            .filter(|_| {
                floating
                    && (skaf_docs::drawing::can_move(&tab.session, std::slice::from_ref(&pos))
                        || skaf_docs::drawing::is_locked(&tab.session, &pos))
            })
            .map(|hit| [hit.rect.x, hit.rect.y]);
        let (width, height) = hit.map_or((width, height), |hit| (hit.rect.w, hit.rect.h));
        let initial = |property| match property {
            Width => units.number(width, '.'),
            Height => units.number(height, '.'),
            Angle => format!("{degrees:.2}"),
            Alt => alt.clone(),
            X => position.map_or_else(String::new, |xy| units.number(xy[0], '.')),
            Y => position.map_or_else(String::new, |xy| units.number(xy[1], '.')),
            Weight => weight.to_string(),
            FillOpacity => ((opacity * 100.).round() / 100.).to_string(),
            Crop(i) => format!("{:.2}", crop[i] * 100.),
            Adjustment(i) => (corrections[i] as f32 / 1000.).to_string(),
        };
        let mut properties = FRAME_PROPERTIES.to_vec();
        if is_shape {
            properties.extend([Weight, FillOpacity]);
        } else if source.is_some() {
            properties.extend((0..ADJUST_KEYS.len()).map(Adjustment));
        } else if !chart {
            properties.truncate(FRAME_X);
        }
        if source.is_none() && tab.picture.view == PictureView::Adjustments {
            tab.picture.view = PictureView::Layers;
        }
        let fields = properties
            .into_iter()
            .enumerate()
            .map(|(i, property)| {
                let original = initial(property);
                let field = cx.new(|cx| InputState::new(w, cx).default_value(original.clone()));
                cx.subscribe_in(&field, w, move |editor, field, event, w, cx| {
                    let Some(tab) = editor.word() else { return };
                    let Some(form) = &tab.picture.inputs else {
                        return;
                    };
                    if form.fields.get(i).is_none_or(|state| &state.input != field)
                        || (matches!(property, Adjustment(_))
                            && tab.picture.view != PictureView::Adjustments)
                        || tab.session.rev() != form.revision
                        || tab
                            .drawing_frame_selection()
                            .is_none_or(|(p, _)| p != form.pos)
                        || (matches!(property, X | Y | FillOpacity | Adjustment(_))
                            && !tab.session.also_selected.is_empty())
                        || !tab.command_enabled(property.command(form.chart))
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
                            if text.as_str() == form.fields[i].original {
                                if enter {
                                    w.focus(editor.focus(), cx);
                                }
                                return;
                            }
                            match property.parse(&text, form) {
                                Some(edit) => editor.apply_picture_field(
                                    property.command(form.chart),
                                    edit,
                                    enter,
                                    w,
                                    cx,
                                ),
                                None => {
                                    field.update(cx, |input, cx| {
                                        input.set_value(form.fields[i].original.clone(), w, cx)
                                    });
                                    editor.message(
                                        match property {
                                            Angle => "Enter an angle in degrees.",
                                            X | Y => {
                                                "Enter a position between −4,000 and 4,000 points."
                                            }
                                            Weight => {
                                                "Enter an outline width between 0 and 72 points."
                                            }
                                            FillOpacity => "Enter a fill opacity from 0% to 100%.",
                                            Adjustment(2) => "Enter transparency from 0% to 100%.",
                                            Adjustment(_) => "Enter a value from −100% to 100%.",
                                            Crop(_) => {
                                                "Keep at least 5% of the picture on each axis."
                                            }
                                            _ => "Enter a size between 1 and 4,000 points.",
                                        },
                                        cx,
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                    cx.notify();
                })
                .detach();
                PictureField {
                    property,
                    original,
                    input: field,
                }
            })
            .collect();
        let opacity_slider = solid.map(|color| {
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(0.)
                    .max(100.)
                    .step(1.)
                    .default_value(opacity)
            });
            cx.subscribe_in(&slider, w, move |editor, slider, event, w, cx| {
                let Some(tab) = editor.word() else { return };
                let Some(form) = &tab.picture.inputs else {
                    return;
                };
                if form.opacity_slider.as_ref() != Some(slider)
                    || !tab.inspector
                    || tab.panel != Picture
                    || tab.picture.view != PictureView::Properties
                    || !tab.session.also_selected.is_empty()
                    || !tab.command_enabled("shape.fill")
                    || tab.session.rev() != form.revision
                    || tab
                        .drawing_frame_selection()
                        .is_none_or(|(pos, _)| pos != form.pos)
                {
                    return;
                }
                match event {
                    SliderEvent::Change(value) => {
                        form.fields[SHAPE_OPACITY].input.update(cx, |input, cx| {
                            input.set_value(value.end().to_string(), w, cx)
                        });
                    }
                    SliderEvent::Release(value) => {
                        editor.apply_word(
                            "shape.fill",
                            json!({"color":color.hex(), "transparency":100. - value.end()}),
                            false,
                            w,
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .detach();
            slider
        });
        let sliders = std::array::from_fn(|i| {
            let slider = cx.new(|_| {
                SliderState::new()
                    .min(adjustment_min(i))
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
                match event {
                    SliderEvent::Change(value) => {
                        let key = ADJUST_KEYS[i];
                        form.fields[ADJUST_START + i].input.update(cx, |input, cx| {
                            input.set_value(value.end().to_string(), w, cx)
                        });
                        form.adjustment = Adjustment::Draft(AdjustmentDraft {
                            field: key,
                            percent: value.end(),
                        });
                    }
                    SliderEvent::Release(_) => {
                        if let Some(draft) = form.adjustment.finish() {
                            editor.apply_word("picture.adjust", draft.params(), false, w, cx);
                        }
                    }
                }
                cx.notify();
            })
            .detach();
            slider
        });
        let appearance = tab
            .picture_look()
            .map(|look| appearance::Inputs::new(look.appearance(), w, cx));
        tab.picture.inputs = Some(Self {
            appearance,
            sliders,
            adjustment: Adjustment::Idle,
            pos,
            revision,
            fields,
            position,
            solid,
            restore_outline,
            opacity_slider,
            unit,
            crop,
            lock,
            chart,
            source,
        });
        // A step commits immediately and can rebuild the inputs for the same
        // picture. Keep the new field focused for successive arrow presses.
        if let Some(form) = &tab.picture.inputs {
            if let Some(field) = focused.and_then(|index| form.fields.get(index)) {
                w.focus(&field.input.focus_handle(cx), cx);
            } else if let (Some(fields), Some(index)) = (&form.appearance, appearance_focus) {
                fields.focus_field(index, w, cx);
            }
        }
    }
}

impl WordTab {
    pub(in crate::word) fn adjustment_preview(&mut self) -> Option<Rc<WordPreview>> {
        if self.panel != Picture || !self.inspector || self.picture.view != PictureView::Adjustments
        {
            return None;
        }
        let form = self.picture.inputs.as_mut()?;
        if let Adjustment::Draft(draft) = form.adjustment {
            let (doc, selection, layout) =
                self.session.preview_layout("picture.adjust", &draft.params())?;
            form.adjustment = Adjustment::Previewed {
                draft,
                frame: Rc::new(WordPreview {
                    doc,
                    selection,
                    layout,
                }),
            };
        }
        match &form.adjustment {
            Adjustment::Previewed { frame, .. } => Some(frame.clone()),
            _ => None,
        }
    }
}

pub(in crate::word) trait WordInspectorPictureExt: crate::Host {
    fn show_word_drawing_format(&mut self, alt_text: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let compact = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        tab.sync_picture(compact, w, cx);
        tab.panel = DocsPanel::Picture;
        tab.inspector = true;
        tab.picture.view = PictureView::Properties;
        if compact {
            tab.pages = false;
        }
        if alt_text {
            let chart = tab.selected_word_chart().is_some();
            let section = if chart {
                "word-chart-accessibility"
            } else if tab.selected_shape().is_some() {
                "word-shape-accessibility"
            } else {
                "word-picture-accessibility"
            };
            tab.picture.toggled.insert(section);
            PictureInputs::sync(tab, w, cx);
            let visible_field = chart
                || !skaf_docs::object_selection(&tab.session)
                    .is_some_and(|(_, object)| object.is_decorative());
            let focus = tab.picture.inputs.as_ref().and_then(|inputs| {
                visible_field
                    .then(|| {
                        inputs
                            .fields
                            .iter()
                            .find(|field| matches!(field.property, Alt))
                    })
                    .flatten()
                    .map(|field| field.input.focus_handle(cx))
            });
            tab.inspector_scroll.scroll_to_bottom();
            if let Some(focus) = focus {
                w.on_next_frame(move |w, cx| w.focus(&focus, cx));
            }
        } else {
            tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
            PictureInputs::sync(tab, w, cx);
        }
        cx.notify();
    }

    fn picture_tabs(
        &self,
        document: usize,
        tab: &WordTab,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let can_adjust = tab
            .picture
            .inputs
            .as_ref()
            .is_some_and(|form| form.source.is_some());
        let drawing = tab.selected_shape().is_some() || tab.selected_word_chart().is_some();
        let triggers = [
            (PictureView::Properties, "word-picture-properties", 1.),
            (PictureView::Adjustments, "word-picture-adjust", 1.18),
            (PictureView::Layers, "word-picture-layers", 0.82),
        ]
        .map(|(view, id, weight)| {
            let trigger = action_button(
                id,
                view.label(),
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut() {
                        tab.picture.view = view;
                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }
                }),
            )
            .enabled(view != PictureView::Adjustments || can_adjust)
            .child(view.label());
            (trigger, weight)
        });
        if drawing {
            let [properties, _, layers] = triggers;
            return ::ui::tabs::weighted_segmented(
                ("word-drawing-tabs", document),
                tab.drawing_title(),
                usize::from(tab.picture.view == PictureView::Layers),
                [properties, layers],
                c,
                w,
                cx,
            )
            .mx(px(14.))
            .mb(px(6.));
        }
        ::ui::tabs::weighted_segmented(
            ("word-picture-tabs", document),
            tab.drawing_title(),
            tab.picture.view as usize,
            triggers,
            c,
            w,
            cx,
        )
        .mx(px(14.))
        .mb(px(6.))
    }

    fn word_picture_controls(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let Some(form) = &tab.picture.inputs else {
            return div();
        };
        let single = tab.session.also_selected.is_empty();
        let shape = single && tab.selected_shape().is_some();
        let picture = single && form.source.is_some();
        let chart = single && form.chart;
        let transform_controls = shape || picture || chart;
        let position_lock = |id: &'static str| {
            let position_locked = skaf_docs::drawing::is_locked(&tab.session, &form.pos);
            let label = if position_locked {
                "Unlock position"
            } else {
                "Lock position"
            };
            let symbol = if position_locked { "lock" } else { "lock-open" };
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    if let Some(tab) = editor.word_mut()
                        && let Some(pos) = tab.active_shape_anchor()
                    {
                        tab.select_drawing(pos, false);
                    }
                    editor.run_word(
                        skaf_docs::drawing::LOCK_POSITION,
                        json!({"locked": !position_locked}),
                        w,
                        cx,
                    );
                }),
            )
            .debug_selector(move || id.into())
            .selected(position_locked)
            .enabled(tab.command_enabled(skaf_docs::drawing::LOCK_POSITION))
            .tool_icon(symbol, label)
        };
        let section = |id: &'static str, title: &'static str, contents: Div| {
            let collapsed = matches!(
                id,
                "word-picture-offsets"
                    | "word-picture-wrapping"
                    | "word-picture-arrange"
                    | "word-picture-accessibility"
                    | "word-chart-wrapping"
                    | "word-chart-accessibility"
                    | "word-shape-wrap"
                    | "word-shape-arrange"
                    | "word-shape-accessibility"
            );
            let open = tab.picture.toggled.contains(id) == collapsed;
            let has_lock = transform_controls && id == "word-picture-transform";
            col()
                .flex_none()
                .child(
                    row()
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
                            .disclosure(open, title),
                        )
                        .when(has_lock, |header| {
                            header.pr(px(6.)).child(position_lock(if shape {
                                "word-shape-position-lock"
                            } else if chart {
                                "word-chart-position-lock"
                            } else {
                                "word-picture-position-lock"
                            }))
                        }),
                )
                .child(::ui::collapsible(
                    id,
                    open,
                    div().pt(px(4.)).child(contents.px(px(
                        if matches!(
                            id,
                            "word-picture-transform"
                                | "word-picture-offsets"
                                | "word-chart-accessibility"
                                | "word-picture-accessibility"
                                | "word-picture-styles"
                                | "word-shape-accessibility"
                        ) {
                            0.
                        } else {
                            6.
                        },
                    ))),
                ))
        };
        let body = crate::ui::section_list()
            .debug_selector(|| "word-picture-format".into())
            .text_size(px(13.));
        if tab.picture.view == PictureView::Layers {
            return body.child(section(
                "word-picture-selection",
                "Selection",
                arrange::layers(self, tab, c, cx),
            ));
        }
        let body = body.when(
            skaf_docs::selected_qr_text(&tab.session).is_some(),
            |body| {
                body.child(
                    crate::ui::labeled(
                        "word-edit-qr-code",
                        "qr-code",
                        "Edit QR code",
                        Command::Word(Action::EditQrCode),
                        cx,
                    )
                    .justify_start()
                    .reveal_on_focus(&tab.inspector_scroll)
                    .enabled(tab.command_enabled("qrCode.edit")),
                )
            },
        );
        let unit = match tab.session.units().suffix().trim() {
            "\"" => "in",
            suffix => suffix,
        };
        let entry = |i: usize, id: &'static str, label: &'static str| {
            let input = &form.fields[i].input;
            let property = form.fields[i].property;
            let text = input.read(cx).value();
            let invalid =
                text.as_str() != form.fields[i].original && property.parse(&text, form).is_none();
            let enabled = tab.command_enabled(property.command(form.chart));
            let field = match property {
                Alt => field(input, invalid, |input| {
                    input_height(input.aria_label(label).disabled(!enabled), px(32.))
                }),
                _ => {
                    let unit = match property {
                        Width | Height | X | Y => unit,
                        Weight => "pt",
                        FillOpacity | Adjustment(_) => "%",
                        Angle => "°",
                        Crop(_) => "%",
                        Alt => "",
                    };
                    let input_state = input.clone();
                    ::ui::NumberControl::new(input, label, unit)
                        .invalid(invalid)
                        .enabled(enabled)
                        .height(px(32.))
                        .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
                            editor.step_picture_field(i, &input_state, *direction, w, cx);
                        }))
                        .build()
                }
            };
            if matches!(property, Weight | FillOpacity | Adjustment(_)) {
                return field.debug_selector(move || id.into());
            }
            col()
                .min_w_0()
                .when(!matches!(property, Alt), |s| s.flex_1())
                .child(
                    div()
                        .px(px(6.))
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(label),
                )
                .child(field.debug_selector(move || id.into()))
        };
        if tab.picture.view == PictureView::Adjustments && form.source.is_some() {
            let percentages = [
                ("word-picture-brightness", "Brightness"),
                ("word-picture-contrast", "Contrast"),
                ("word-picture-transparency", "Transparency"),
            ];
            let controls = std::array::from_fn(|i| {
                let (id, label) = percentages[i];
                (label, entry(ADJUST_START + i, id, label))
            });
            return body
                .child(section(
                    "word-picture-adjustments",
                    "Image adjustments",
                    adjust::adjustments(self, tab, controls, c, cx),
                ))
                .child(section(
                    "word-picture-styles",
                    "Appearance",
                    appearance::controls(self, tab, c, cx),
                ))
                .child(
                    div().p(px(6.)).child(
                        self.word_tool("Reset picture", "picture.reset", json!({}), cx)
                            .debug_selector(|| "word-picture-reset".into())
                            .outline()
                            .w_full()
                            .tip("Restore original picture appearance and clear the crop"),
                    ),
                );
        }
        if let Some(draft) = tab.picture.crop.draft() {
            let offsets = col()
                .child(
                    row()
                        .child(entry(4, "word-picture-crop-left", "Left"))
                        .child(entry(6, "word-picture-crop-right", "Right")),
                )
                .child(
                    row()
                        .child(entry(5, "word-picture-crop-top", "Top"))
                        .child(entry(7, "word-picture-crop-bottom", "Bottom")),
                );
            return body
                .child(cropping::ratio(self, draft, c, cx))
                .child(section("word-picture-offsets", "Crop offsets", offsets));
        }
        let ratio_label = if form.lock {
            "Unlock aspect ratio"
        } else {
            "Lock aspect ratio"
        };
        let lock = action_button(
            "word-picture-lock",
            ratio_label,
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
        .enabled(tab.command_enabled(Width.command(form.chart)))
        .selected(form.lock)
        .debug_selector(|| "word-picture-lock".into())
        .tool_icon(
            if form.lock { "link-2" } else { "link-broken" },
            ratio_label,
        );
        let turn = |id: &'static str, symbol, label, direction: &'static str| {
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    editor.run_word("arrange.rotate", json!({"direction":direction}), w, cx);
                }),
            )
            .tool_icon(symbol, label)
            .enabled(tab.command_enabled("arrange.rotate"))
            .debug_selector(move || id.into())
        };
        let dimensions = col()
            .when(picture, |panel| {
                panel.child(
                    row()
                        .px(px(6.))
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(icon("image", 16.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(form.source.clone().unwrap_or_default()),
                        )
                        .child(
                            action_button(
                                "word-picture-original",
                                "Restore original size",
                                cx.listener(|e, _, w, cx| {
                                    e.run_word("picture.size", json!({"original":true}), w, cx)
                                }),
                            )
                            .debug_selector(|| "word-picture-original".into())
                            .enabled(tab.command_enabled("picture.size"))
                            .tool_icon("actual-size", "Restore original size"),
                        ),
                )
            })
            .when(transform_controls && form.position.is_some(), |panel| {
                panel.child(
                    row()
                        .child(entry(
                            FRAME_X,
                            if shape {
                                "word-shape-x"
                            } else if chart {
                                "word-chart-x"
                            } else {
                                "word-picture-x"
                            },
                            "X",
                        ))
                        .child(div().w(px(32.)).flex_none())
                        .child(entry(
                            FRAME_Y,
                            if shape {
                                "word-shape-y"
                            } else if chart {
                                "word-chart-y"
                            } else {
                                "word-picture-y"
                            },
                            "Y",
                        )),
                )
            })
            .child(
                row()
                    .items_end()
                    .child(entry(0, "word-picture-width", "Width"))
                    .child(div().pb(px(6.)).child(lock))
                    .child(entry(1, "word-picture-height", "Height")),
            );
        if chart {
            return body
                .child(section(
                    "word-chart-data",
                    "Chart data",
                    self.word_chart_data(tab, cx),
                ))
                .child(section("word-picture-transform", "Transform", dimensions))
                .when_some(self.word_chart_style(tab, cx), |body, style| {
                    body.child(section("word-chart-style", "Appearance", style))
                })
                .when_some(
                    skaf_docs::object_selection(&tab.session)
                        .and_then(|(_, object)| object.frame()),
                    |body, (_, _, float)| {
                        body.child(section(
                            "word-chart-wrapping",
                            "Text wrapping",
                            col().child(arrange::wrap_choice(self, float.wrap, c, cx)),
                        ))
                    },
                )
                .child(section(
                    "word-chart-accessibility",
                    "Accessibility",
                    col().child(entry(3, "word-picture-alt", "Alt text")),
                ));
        }
        let transform = dimensions.child(
            row()
                .items_end()
                .child(entry(2, "word-picture-angle", "Angle"))
                .child(
                    row()
                        .pb(px(6.))
                        .pr(px(6.))
                        .gap(px(2.))
                        .child(turn(
                            "word-picture-left",
                            "picture-rotate-left",
                            "Rotate left 90°",
                            "left",
                        ))
                        .child(turn(
                            "word-picture-right",
                            "picture-rotate-right",
                            "Rotate right 90°",
                            "right",
                        ))
                        .child(div().mx(px(3.)).w(px(1.)).h(px(18.)).bg(c.line))
                        .child(turn(
                            "word-picture-flip-h",
                            "flip-horizontal",
                            "Flip horizontally",
                            "flipH",
                        ))
                        .child(turn(
                            "word-picture-flip-v",
                            "flip-vertical",
                            "Flip vertically",
                            "flipV",
                        )),
                ),
        );
        let text = || {
            tab.shape_text_controls(self, c, cx).map(|contents| {
                if tab.editing_shape_text() {
                    section("word-shape-editing-text", "Text", contents)
                } else {
                    section("word-shape-text", "Text", contents)
                }
            })
        };
        let body = body
            .when(shape && tab.editing_shape_text(), |body| {
                body.children(text())
            })
            .child(section(
                "word-picture-transform",
                "Transform",
                transform.when(shape, |panel| {
                    panel.when_some(tab.shape_points_action(cx), |panel, button| {
                        panel.child(div().px(px(6.)).child(button))
                    })
                }),
            ))
            .when(shape, |body| {
                let weight_input = &form.fields[SHAPE_WEIGHT].input;
                let weight_text = weight_input.read(cx).value();
                let weight_invalid = weight_text.as_str() != form.fields[SHAPE_WEIGHT].original
                    && form.fields[SHAPE_WEIGHT]
                        .property
                        .parse(&weight_text, form)
                        .is_none();
                let weight_enabled =
                    tab.command_enabled(form.fields[SHAPE_WEIGHT].property.command(form.chart));
                let weight_state = weight_input.clone();
                let weight = ::ui::NumberControl::new(weight_input, "Outline width", "pt")
                    .invalid(weight_invalid)
                    .enabled(weight_enabled)
                    .height(px(32.))
                    .on_step(cx.listener(move |editor, direction: &f64, w, cx| {
                        editor.step_picture_field(SHAPE_WEIGHT, &weight_state, *direction, w, cx);
                    }));
                let opacity = form.opacity_slider.as_ref().map(|slider| {
                    row()
                        .gap(px(4.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .mx(px(6.))
                                .debug_selector(|| "word-shape-opacity-slider".into())
                                .child(
                                    Slider::new(slider)
                                        .accessibility_label("Fill opacity")
                                        .bg(c.muted)
                                        .disabled(!tab.command_enabled("shape.fill")),
                                ),
                        )
                        .child(
                            entry(SHAPE_OPACITY, "word-shape-opacity", "Fill opacity").w(px(90.)),
                        )
                });
                body.child(section(
                    "word-shape-appearance",
                    "Appearance",
                    tab.shape_appearance(c, cx, weight, opacity, self.active_word()),
                ))
                .when(!tab.editing_shape_text(), |body| body.children(text()))
            });
        if tab.editing_shape_text() {
            return body;
        }
        body.when(picture, |body| {
            body.child(section(
                "word-picture-tools",
                "Quick actions",
                adjust::quick_actions(self, cx),
            ))
        })
        .when(single, |body| {
            body.child(section(
                if shape {
                    "word-shape-wrap"
                } else {
                    "word-picture-wrapping"
                },
                "Text wrapping",
                arrange::wrapping(self, tab, c, cx),
            ))
        })
        .child(section(
            if shape {
                "word-shape-arrange"
            } else if single {
                "word-picture-arrange"
            } else {
                "word-selection-arrange"
            },
            if shape {
                "Arrange"
            } else if single {
                "Align and position"
            } else {
                "Align and distribute"
            },
            arrange::arrange(self, tab, c, cx, !single),
        ))
        .child(section(
            if shape {
                "word-shape-accessibility"
            } else {
                "word-picture-accessibility"
            },
            "Accessibility",
            {
                let decorative = skaf_docs::object_selection(&tab.session)
                    .is_some_and(|(_, o)| o.is_decorative());
                col()
                    .gap(px(4.))
                    .when(!decorative, |s| {
                        s.child(entry(3, "word-picture-alt", "Alt text"))
                    })
                    .child(
                        div().px(px(6.)).child(
                            ::ui::Checkbox::new(
                                "word-picture-decorative",
                                "Mark as decorative",
                                decorative,
                                cx.listener(|editor, value: &bool, w, cx| {
                                    editor.run_word(
                                        "object.altText",
                                        json!({"decorative":value}),
                                        w,
                                        cx,
                                    );
                                }),
                            )
                            .enabled(tab.command_enabled("object.altText"))
                            .h(px(32.))
                            .w_full(),
                        ),
                    )
            },
        ))
    }
}
impl<T: crate::Host> WordInspectorPictureExt for T {}

trait WordInspectorPictureLocal: crate::Host {
    fn apply_picture_field(
        &mut self,
        command: &'static str,
        edit: PictureEdit,
        focus_document: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match edit {
            PictureEdit::Offset(edge, value) => {
                if let Some(draft) = self.word_mut().and_then(|tab| tab.picture.crop.draft_mut()) {
                    draft.set_edge(edge, value);
                }
                if focus_document {
                    w.focus(self.focus(), cx);
                }
                cx.notify();
            }
            PictureEdit::Command(params) => {
                // Resizing a box with a text range selected must target the frame.
                if let Some(tab) = self.word_mut()
                    && tab.editing_shape_text()
                    && !tab.session.sel.is_collapsed()
                    && let Some(pos) = tab.active_shape_anchor()
                {
                    tab.select_drawing(pos, false);
                }
                self.apply_word(command, params, focus_document, w, cx);
            }
        }
    }

    fn step_picture_field(
        &mut self,
        index: usize,
        field: &Entity<InputState>,
        direction: f64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        let Some(form) = tab.picture.inputs.as_ref() else {
            return;
        };
        let Some(state) = form.fields.get(index) else {
            return;
        };
        let property = state.property;
        let command = property.command(form.chart);
        if &state.input != field
            || (matches!(property, Adjustment(_)) && tab.picture.view != PictureView::Adjustments)
            || (matches!(property, X | Y | FillOpacity | Adjustment(_))
                && !tab.session.also_selected.is_empty())
            || tab.session.rev() != form.revision
            || !tab.inspector
            || tab.panel != Picture
            || !tab.command_enabled(command)
            || tab
                .drawing_frame_selection()
                .is_none_or(|(pos, _)| pos != form.pos)
        {
            return;
        }
        if let Some(next) = property.step(
            &field.read(cx).value(),
            &state.original,
            form,
            direction as f32,
        ) {
            self.apply_picture_field(command, next, false, w, cx);
        }
    }
}
impl<T: crate::Host> WordInspectorPictureLocal for T {}

#[cfg(feature = "test-support")]
impl WordTab {
    pub fn preview_adjustments(&mut self) -> Option<[i32; 3]> {
        let frame = self.adjustment_preview()?;
        let pos = frame.selection.ordered().0;
        let InlineObject::Image { fx, .. } = frame.doc.para_at(&pos)?.object_at(pos.off)? else {
            return None;
        };
        Some([fx.bright, fx.contrast, fx.transparency])
    }

    pub fn preview_picture_view(&mut self, name: &str) {
        self.picture.view = match name {
            "docs-picture-adjust" => PictureView::Adjustments,
            "docs-picture-layers" => PictureView::Layers,
            _ => PictureView::Properties,
        };
    }
}
