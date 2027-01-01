//! Annotation handles use page coordinates for edits and screen pixels for picking.
//! The position of the opposite edge stays fixed at any zoom and rotation.
pub(super) use super::geometry::{Frame, Grip};
use super::*;
use crate::content::handles::resize_handle;
use crate::geometry::dimensions;

type Rect = [f64; 4];

pub(super) fn selection_accent() -> Rgba {
    rgb(0x116cca)
}

impl Frame {
    pub fn outline(self, zoom: f32, active: Option<BoxControl>) -> Div {
        let accent = if self.read_only && self.locked {
            rgb(0x64748b)
        } else {
            selection_accent()
        };
        // Non-resizable marks such as highlights only show a padlock if actually locked.
        let symbol = if self.locked {
            Some(
                self.symbol
                    .unwrap_or_else(|| BoxFrame::from_rect(self.bounds)),
            )
        } else {
            self.symbol.filter(|_| !self.read_only)
        };
        if let Some(shape) = symbol {
            let mut parts = Vec::new();
            shape.draw(zoom, self.page, accent, active, self.read_only, &mut parts);
            if !self.read_only
                && let Some(rect) = self.rectangle
            {
                rect.draw(shape, zoom, active, &mut parts);
            }
            return div().absolute().inset_0().size_full().children(parts);
        }
        let [l, t, r, b] = self.border(zoom);
        let mut selection = div().absolute().inset_0().size_full().child(
            div()
                .absolute()
                .left(px(l))
                .top(px(t))
                .w(px((r - l).max(0.)))
                .h(px((b - t).max(0.)))
                .border_1()
                .border_color(accent),
        );
        if !self.has_handles() {
            return selection;
        }
        for (grip, [x, y]) in self.handles(zoom) {
            let action = BoxControl::Resize(grip.0);
            selection = selection.child(
                resize_handle(point(px(x), px(y)), accent, active == Some(action))
                    .cursor(action.cursor(0.)),
            );
        }
        selection
    }
}

fn number(n: f64) -> String {
    ((n * 100.).round() / 100.).to_string()
}

fn same_size(value: &str, size: f64) -> bool {
    value.trim().parse::<f64>().ok() == Some((size * 100.).round() / 100.)
}

pub(crate) fn measurement(rect: Rect, zoom: f32, page: [f64; 2]) -> Div {
    measure_size(rect, dimensions(rect), zoom, page)
}
pub(super) fn measure_size(rect: Rect, [w, h]: [f64; 2], zoom: f32, page: [f64; 2]) -> Div {
    measure_label(
        rect,
        zoom,
        page,
        format!("W {}   H {} pt", number(w), number(h)),
    )
}

pub(super) fn measure_label(rect: Rect, zoom: f32, page: [f64; 2], label: String) -> Div {
    let [l, t, r, b] = rect.map(|v| v as f32 * zoom);
    let [pw, ph] = page.map(|v| v as f32 * zoom);
    let width = (label.len() as f32 * 6.7 + 14.).min(pw);
    let x = ((l + r - width) * 0.5).clamp(0., (pw - width).max(0.));
    // Leave the rotation handle visible even while measuring a corner.
    let y = if t > 63. {
        t - 62.
    } else {
        (b + 38.).min((ph - 25.).max(0.))
    };
    row()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(width))
        .h(px(24.))
        .justify_center()
        .bg(rgb(0x182233))
        .text_color(white())
        .rounded(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(label)
}

/// Precise dimensions in display points, independent of the line weight.
/// Only changed values are parsed back, preserving sub-point precision on the other axis.
pub(super) struct SizeFields {
    pub frame: Frame,
    pub inputs: Vec<Entity<InputState>>,
}

impl Editor {
    pub(super) fn finish_markup_size(
        &mut self,
        finish: PropertyFinish,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (finish, self.commit_markup_size(w, cx)) {
            (PropertyFinish::Enter, true) => w.focus(&self.focus, cx),
            (PropertyFinish::Blur, false) => {
                if let Some(size) = self.markup.size_fields() {
                    size.sync(w, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn commit_markup_size(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(size) = self.markup.size_fields() else {
            return false;
        };
        if size.requested(cx).is_none() {
            return false;
        }
        if let Err(error) = self.apply_markup(true, w, cx) {
            self.restore_markup_inputs(w, cx);
            self.notice_error(error, cx);
            return false;
        }
        // Normalize equivalent input, such as 18.0 for an unchanged 18-point size.
        if let Some(size) = self.markup.size_fields() {
            size.sync(w, cx);
        }
        true
    }
}

impl SizeFields {
    pub fn new(frame: Frame, w: &mut Window, cx: &mut Context<Editor>) -> Self {
        let mut inputs = vec![];
        for value in frame
            .size()
            .into_iter()
            .take(if frame.uniform { 1 } else { 2 })
        {
            let input = cx.new(|cx| InputState::new(w, cx).default_value(number(value)));
            cx.subscribe_in(&input, w, move |editor, field, ev, w, cx| {
                if !editor
                    .markup
                    .size_fields()
                    .is_some_and(|s| s.inputs.contains(field))
                {
                    return;
                }
                match ev {
                    InputEvent::PressEnter { .. } => editor.finish_markup_size(PropertyFinish::Enter, w, cx),
                    InputEvent::Blur => editor.finish_markup_size(PropertyFinish::Blur, w, cx),
                    _ => (),
                }
                cx.notify();
            })
            .detach();
            inputs.push(input);
        }
        Self { frame, inputs }
    }

    pub fn sync(&self, w: &mut Window, cx: &mut Context<Editor>) {
        for (field, value) in self.inputs.iter().zip(self.frame.size()) {
            let value = number(value);
            if field.read(cx).value().as_str() != value {
                field.update(cx, |f, cx| f.set_value(value, w, cx));
            }
        }
    }

    pub fn changed(&self, cx: &App) -> bool {
        self.inputs
            .iter()
            .zip(self.frame.size())
            .any(|(f, n)| !same_size(&f.read(cx).value(), n))
    }

    fn axis_limit(&self, axis: usize) -> f64 {
        let frame = self.frame;
        if frame.symbol.is_some() {
            frame.page[0].hypot(frame.page[1])
        } else {
            frame.page[axis] - frame.bounds[axis]
        }
    }

    fn axis(&self, axis: usize, cx: &App) -> Option<f64> {
        let frame = self.frame;
        let initial = frame.size()[axis];
        let value = self.inputs[axis].read(cx).value();
        if same_size(&value, initial) {
            return Some(initial);
        }
        let n = value.trim().parse::<f64>().ok()?;
        let max = self.axis_limit(axis);
        (n.is_finite() && n >= frame.minimum[axis] && n <= max).then_some(n)
    }

    pub fn requested_frame(&self, cx: &App) -> Option<BoxFrame> {
        let frame = self.frame.symbol?;
        let width = self.axis(0, cx)?;
        let height = if self.frame.uniform {
            width * frame.size[1] / frame.size[0]
        } else {
            self.axis(1, cx)?
        };
        let next = frame.with_size([width, height]);
        let bounds = next.bounds();
        (height >= self.frame.minimum[1]
            && (0..2).all(|i| bounds[i] >= -0.001 && bounds[i + 2] <= self.frame.page[i] + 0.001))
        .then_some(next)
    }

    pub fn requested(&self, cx: &App) -> Option<Rect> {
        if self.frame.symbol.is_some() {
            if !self.changed(cx) {
                return Some(self.frame.bounds);
            }
            return self.requested_frame(cx).map(BoxFrame::bounds);
        }
        let [x, y, _, _] = self.frame.bounds;
        let width = self.axis(0, cx)?;
        let height = if self.frame.uniform {
            let [w, h] = self.frame.size();
            let value = width * h / w;
            if value < self.frame.minimum[1] || value + y > self.frame.page[1] + 0.001 {
                return None;
            }
            value
        } else {
            self.axis(1, cx)?
        };
        Some([x, y, x + width, y + height])
    }

    pub(super) fn step_icon(&self, delta: f64, w: &mut Window, cx: &mut Context<Editor>) {
        let [width, height] = self.frame.size();
        let aspect = width / height;
        let [x, y, _, _] = self.frame.bounds;
        let min = self.frame.minimum[0].max(self.frame.minimum[1] * aspect);
        let max = if let Some(symbol) = self.frame.symbol {
            // Scale about the upper-left handle, respecting all four paper edges.
            let origin = symbol.world([0., 0.]);
            let mut factor = f64::INFINITY;
            for corner in [[1, -1], [-1, 1], [1, 1]] {
                let point = symbol.grip(corner);
                for i in 0..2 {
                    let d = point[i] - origin[i];
                    if d > 0. {
                        factor = factor.min((self.frame.page[i] - origin[i]) / d);
                    }
                    if d < 0. {
                        factor = factor.min(-origin[i] / d);
                    }
                }
            }
            width * factor
        } else {
            (self.frame.page[0] - x).min((self.frame.page[1] - y) * aspect)
        };
        if min > max {
            return;
        }
        let next = (self.axis(0, cx).unwrap_or(width) + delta).clamp(min, max);
        self.inputs[0].update(cx, |input, cx| input.set_value(number(next), w, cx));
        cx.notify();
    }

    pub fn controls(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let valid = self.requested(cx).is_some();
        let mut fields = row().w_full().gap(px(12.));
        for (axis, input) in self.inputs.iter().enumerate() {
            let label = if axis == 0 { "Width" } else { "Height" };
            let invalid = self.axis(axis, cx).is_none();
            fields = fields.child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                    .child(
                        ::ui::NumberControl::new(input, label, "pt")
                            .invalid(invalid)
                            .range(
                                self.frame.minimum[axis],
                                self.axis_limit(axis).max(self.frame.minimum[axis]),
                                0.1,
                            )
                            .fallback(self.frame.size()[axis])
                            .build()
                            .p_0()
                            .w_full(),
                    ),
            );
        }
        col().gap(px(6.)).child(fields).when(!valid, |e| {
            e.child(
                div()
                    .text_color(c.danger)
                    .text_size(px(12.))
                    .child("Choose a size that fits on the page and leaves room for the stroke."),
            )
        })
    }
}
