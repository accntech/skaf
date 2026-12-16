//! Annotation handles use page coordinates for edits and screen pixels for picking.
//! The position of the opposite edge stays fixed at any zoom and rotation.
use super::*;
use crate::content::handles::resize_handle;
use crate::content::{dimensions, user_to_view, view_to_user};
use gpui_component::{Sizable as _, Size};

type Rect = [f64; 4];

pub(super) fn selection_accent() -> Rgba {
    rgb(0x116cca)
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub bounds: Rect,
    pub doc: DocId,
    pub generation: u64,
    pub page_number: usize,
    pub page: [f64; 2],
    minimum: [f64; 2],
    pub uniform: bool,
    read_only: bool,
    locked: bool,
    pub rectangle: Option<corners::Rectangle>,
    /// Local axes for note symbols, rectangles and pencil strokes.
    pub symbol: Option<BoxFrame>,
}

impl Frame {
    pub fn for_mark(doc: &Document, page: usize, annotation: &Annotation) -> Option<Self> {
        let minimum = doc.annotation_resize_minimum(page, annotation.index)?;
        Self::new(doc, annotation, Some(minimum))
    }

    pub fn for_comment(doc: &Document, annotation: &Annotation) -> Option<Self> {
        let page = annotation.page;
        if doc.allows_annotation()
            && editable_tool(annotation).is_some()
            && let Some(frame) = Self::for_mark(doc, page, annotation)
        {
            return Some(frame);
        }
        if !doc.annotation_visible_on_page(page, annotation.index) {
            return None;
        }
        Self::new(doc, annotation, None)
    }

    fn new(doc: &Document, annotation: &Annotation, resize: Option<[f64; 2]>) -> Option<Self> {
        let page = annotation.page;
        let info = doc.info.pages.get(page)?;
        let [w, h] = resize.unwrap_or_default();
        let shown = |rect| user_to_view(info, annotation.shown(rect, info.rotation));
        let bounds = shown(annotation.rect.map(f64::from));
        let size = dimensions(bounds);
        if !size.iter().all(|v| v.is_finite() && *v > 0.) {
            return None;
        }
        let mut minimum = dimensions(shown([0., 0., w, h]));
        for axis in 0..2 {
            minimum[axis] = minimum[axis].max(4.).min(size[axis]);
        }
        let pencil = mark_tool(annotation) == Some(Tool::Pen);
        let orientation = match annotation.subtype.as_str() {
            "Text" => doc.note_orientation(page, annotation.index),
            "Square" => doc.rectangle_orientation(page, annotation.index),
            "Ink" if pencil => doc.ink_orientation(page, annotation.index),
            _ => None,
        };
        let mut symbol = orientation.map(|[angle, aspect]| {
            // Unrotated rectangles keep the user's displayed width and height axes
            // even on a page whose PDF /Rotate is 90 or 270 degrees.
            if annotation.subtype == "Square" && angle == 0. {
                return BoxFrame::from_rect(bounds);
            }
            let angle = normalize(
                angle
                    + if annotation.no_rotate {
                        0.
                    } else {
                        f64::from(info.rotation)
                    },
            );
            let (s, c) = angle.to_radians().sin_cos();
            let h = size[0] / (c.abs() * aspect + s.abs());
            BoxFrame {
                angle,
                size: [h * aspect, h],
                ..BoxFrame::from_rect(bounds)
            }
        });
        if pencil {
            // New drawings start upright on the displayed page. Only offer
            // rotation when we can preview and edit the actual stroke points.
            let shape = symbol.unwrap_or_else(|| BoxFrame::from_rect(bounds));
            symbol = ink::Paths::read(doc, page, annotation.index, shape).map(|paths| {
                minimum = paths.minimum();
                shape
            });
        }
        let rectangle = if annotation.subtype == "Square" {
            symbol.and_then(|shape| {
                corners::Rectangle::new(
                    doc,
                    annotation,
                    shape,
                    orientation.is_some_and(|[angle, _]| angle != 0.),
                )
            })
        } else {
            None
        };
        Some(Self {
            bounds,
            symbol,
            rectangle,
            doc: doc.id,
            generation: doc.edit_generation(),
            page_number: page,
            page: [info.width.into(), info.height.into()],
            minimum,
            uniform: annotation.subtype == "Text",
            read_only: resize.is_none(),
            locked: annotation.locked,
        })
    }

    pub fn size(self) -> [f64; 2] {
        self.symbol
            .map_or_else(|| dimensions(self.bounds), |f| f.size)
    }

    pub fn change_symbol(
        self,
        control: BoxControl,
        from: [f64; 2],
        to: [f64; 2],
        shift: bool,
    ) -> Option<BoxFrame> {
        let mut next =
            self.symbol?
                .drag_with_minimum(control, from, to, shift, self.page, self.minimum);
        if control == BoxControl::Rotate {
            let bounds = next.bounds();
            if (0..2).any(|i| bounds[i + 2] - bounds[i] > self.page[i]) {
                return self.symbol;
            }
            let clipped = crate::content::move_within(bounds, [0.; 2], self.page);
            next.center = BoxFrame::from_rect(clipped).center;
        }
        Some(next)
    }

    pub fn current(&self, doc: &Document, page: usize) -> bool {
        self.doc == doc.id
            && self.page_number == page
            && self.generation == doc.edit_generation()
            && (self.read_only || doc.allows_annotation())
            && !doc.comments_hidden()
    }

    pub fn edit(
        self,
        doc: &Document,
        index: usize,
        bounds: Rect,
        symbol: Option<BoxFrame>,
    ) -> Result<Edit> {
        let page = self.page_number;
        let info = doc.info.pages.get(page).context("Page unavailable.")?;
        let annotation = doc
            .info
            .annotations
            .iter()
            .find(|a| a.page == page && a.index == index)
            .context("Select the mark again.")?;
        let rect = annotation.rect_for_shown(view_to_user(info, bounds), info.rotation);
        if let Some(shape) = symbol {
            let angle = normalize(
                shape.angle
                    - if annotation.no_rotate {
                        0.
                    } else {
                        f64::from(info.rotation)
                    },
            );
            if annotation.subtype == "Ink" {
                let from = self.symbol.context("Select the drawing again.")?;
                let paths = ink::Paths::read(doc, page, index, from)
                    .context("Drawing points unavailable.")?;
                return Ok(Edit::TransformInk {
                    page,
                    index,
                    rect,
                    angle,
                    aspect: shape.size[0] / shape.size[1],
                    strokes: paths.map(shape, |[x, y]| info.view_to_user_f64(x, y)),
                });
            }
            if annotation.subtype == "Square" {
                if shape.angle == 0.
                    && doc
                        .rectangle_orientation(page, index)
                        .is_some_and(|o| o[0] == 0.)
                {
                    return Ok(Edit::ResizeAnnotation { page, index, rect });
                }
                return Ok(Edit::TransformRectangle {
                    page,
                    index,
                    rect,
                    angle,
                    aspect: shape.size[0] / shape.size[1],
                });
            }
            return Ok(Edit::TransformNote {
                page,
                index,
                rect,
                angle,
                aspect: shape.size[0] / shape.size[1],
            });
        }
        Ok(Edit::ResizeAnnotation { page, index, rect })
    }

    pub fn resize(self, grip: Grip, delta: [f64; 2], proportional: bool) -> Rect {
        let mut next = self.bounds;
        let size = dimensions(self.bounds);
        let mut wanted = size;
        let mut limit = size;
        for (axis, dir) in grip.0.into_iter().enumerate() {
            let opposite = if dir < 0 {
                self.bounds[axis + 2]
            } else {
                self.bounds[axis]
            };
            limit[axis] = if dir < 0 {
                opposite
            } else {
                self.page[axis] - opposite
            };
            wanted[axis] += delta[axis] * f64::from(dir);
        }
        if grip.corner() && (proportional || self.uniform) {
            let [w, h] = size;
            let factor = ((wanted[0] * w + wanted[1] * h) / (w * w + h * h))
                .max((self.minimum[0] / w).max(self.minimum[1] / h))
                .min((limit[0] / w).min(limit[1] / h).max(0.));
            wanted = [w * factor, h * factor];
        }
        for (axis, dir) in grip.0.into_iter().enumerate() {
            let length = wanted[axis]
                .max(self.minimum[axis])
                .min(limit[axis].max(0.));
            if dir < 0 {
                next[axis] = next[axis + 2] - length;
            }
            if dir > 0 {
                next[axis + 2] = next[axis] + length;
            }
        }
        next
    }

    // Small icons get a little extra space around them. Handles should never
    // cover the central area where the user grabs the mark to move it.
    fn border(self, zoom: f32) -> [f32; 4] {
        let [l, t, r, b] = self.bounds.map(|v| v as f32 * zoom);
        let pad_x = 3.5_f32.max((20. - (r - l)) * 0.5);
        let pad_y = 3.5_f32.max((20. - (b - t)) * 0.5);
        let [w, h] = self.page.map(|v| v as f32 * zoom);
        [
            (l - pad_x).max(4.),
            (t - pad_y).max(4.),
            (r + pad_x).min(w - 4.),
            (b + pad_y).min(h - 4.),
        ]
    }

    fn handles(self, zoom: f32) -> impl Iterator<Item = (Grip, [f32; 2])> {
        let [l, t, r, b] = self.border(zoom);
        let xs = [l, (l + r) * 0.5, r];
        let ys = [t, (t + b) * 0.5, b];
        [
            [-1, -1],
            [1, -1],
            [-1, 1],
            [1, 1],
            [-1, 0],
            [1, 0],
            [0, -1],
            [0, 1],
        ]
        .into_iter()
        .map(Grip)
        .filter(move |g| {
            g.corner()
                || !self.uniform
                    && if g.0[0] == 0 {
                        r - l >= 28.
                    } else {
                        b - t >= 28.
                    }
        })
        .map(move |g| (g, [xs[(g.0[0] + 1) as usize], ys[(g.0[1] + 1) as usize]]))
    }

    pub(super) fn has_handles(self) -> bool {
        !self.read_only
    }

    pub fn pick(self, at: [f64; 2], zoom: f32) -> Option<BoxControl> {
        if !self.has_handles() {
            return None;
        }
        if let Some(shape) = self.symbol {
            let hit = shape.pick(at, 1. / f64::from(zoom), self.page);
            if !matches!(hit, Some(BoxControl::Rotate | BoxControl::Resize(_)))
                && let Some(rect) = self.rectangle
            {
                // Near full radius two targets can overlap. Use the nearest
                // visible center and leave the empty parts of the corners clear.
                return rect
                    .widgets(shape, zoom)
                    .map(|(dir, [x, y])| (dir, (x - at[0]).hypot(y - at[1]) * f64::from(zoom)))
                    .filter(|(_, d)| *d <= 7.)
                    .min_by(|(_, a), (_, b)| a.total_cmp(b))
                    .map(|(dir, _)| BoxControl::Radius(dir));
            }
            return hit;
        }
        let [x, y] = at.map(|v| v as f32 * zoom);
        self.handles(zoom).find_map(|(g, [u, v])| {
            ((u - x).abs() <= 6. && (v - y).abs() <= 6.).then_some(BoxControl::Resize(g.0))
        })
    }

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Grip(pub [i8; 2]);

impl Grip {
    fn corner(self) -> bool {
        !self.0.contains(&0)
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
    pub(super) fn finish_markup_size(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(size) = self.markup.size_fields() else {
            return false;
        };
        if size.requested(cx).is_none() {
            return false;
        }
        if let Err(error) = self.apply_markup(true, w, cx) {
            self.restore_markup_inputs(w, cx);
            self.error(error, w, cx);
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
                    InputEvent::PressEnter { .. } if editor.finish_markup_size(w, cx) => {
                        w.focus(&editor.focus, cx);
                    }
                    InputEvent::Blur if !editor.finish_markup_size(w, cx) => {
                        if let Some(size) = editor.markup.size_fields() {
                            size.sync(w, cx);
                        }
                    }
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

    fn axis(&self, axis: usize, cx: &App) -> Option<f64> {
        let frame = self.frame;
        let initial = frame.size()[axis];
        let value = self.inputs[axis].read(cx).value();
        if same_size(&value, initial) {
            return Some(initial);
        }
        let n = value.trim().parse::<f64>().ok()?;
        let max = frame.page[axis] - frame.bounds[axis];
        let max = if frame.symbol.is_some() {
            frame.page[0].hypot(frame.page[1])
        } else {
            max
        };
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
                        ui::field(input, invalid, |i| {
                            i.with_size(Size::Small)
                                .h(px(31.))
                                .aria_label(label)
                                .suffix(div().text_size(px(11.)).text_color(c.muted).child("pt"))
                        })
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

#[cfg(test)]
mod tests {
    use super::{DocId, Frame, Grip};

    fn frame() -> Frame {
        Frame {
            bounds: [50., 60., 150., 110.],
            page: [300., 400.],
            minimum: [8., 6.],
            uniform: false,
            read_only: false,
            locked: false,
            symbol: None,
            rectangle: None,
            doc: DocId(5),
            generation: 1,
            page_number: 0,
        }
    }

    #[test]
    fn edges_change_one_dimension_and_corners_keep_the_opposite_anchor() {
        let f = frame();
        for zoom in [0.5, 1., 3.75] {
            assert_eq!(f.handles(zoom).count(), 8);
            for (grip, point) in f.handles(zoom) {
                let at = point.map(|v| f64::from(v / zoom));
                assert_eq!(f.pick(at, zoom), Some(super::BoxControl::Resize(grip.0)));
                let result = f.resize(grip, [10., 7.], false);
                for (axis, dir) in grip.0.into_iter().enumerate() {
                    let amount = [10., 7.][axis];
                    assert_eq!(
                        result[axis] - f.bounds[axis],
                        if dir < 0 { amount } else { 0. }
                    );
                    assert_eq!(
                        result[axis + 2] - f.bounds[axis + 2],
                        if dir > 0 { amount } else { 0. }
                    );
                }
            }
        }
        assert_eq!(
            f.resize(Grip([-1, 0]), [200., 50.], false),
            [142., 60., 150., 110.]
        );
        assert_eq!(
            f.resize(Grip([1, 1]), [500., 800.], false),
            [50., 60., 300., 400.]
        );
        assert_eq!(
            f.resize(Grip([1, 1]), [500., 800.], true),
            [50., 60., 300., 185.]
        );
    }

    #[test]
    fn imported_icons_keep_their_native_proportions() {
        let f = Frame {
            uniform: true,
            bounds: [20., 40., 40., 60.],
            ..frame()
        };
        for zoom in [0.25, 1., 4.] {
            assert_eq!(f.handles(zoom).count(), 4);
            assert_eq!(f.pick([30., 50.], zoom), None);
        }
        assert_eq!(
            f.resize(Grip([1, 1]), [20., 0.], false),
            [20., 40., 50., 70.]
        );
        assert_eq!(
            f.resize(Grip([-1, -1]), [-200., -200.], false),
            [0., 20., 40., 60.]
        );
    }
}
