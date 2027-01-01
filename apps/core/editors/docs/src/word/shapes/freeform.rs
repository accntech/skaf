use super::*;
use skaf_docs::doc::freeform::MAX_POINTS;

const SAMPLE_PIXELS: f32 = 1.5;
const CLOSE_PIXELS: f32 = 8.;

pub(super) struct Draft {
    page: usize,
    points: Vec<[f32; 2]>,
    stroke: Stroke,
    tip: Option<[f32; 2]>,
}

#[derive(Default)]
enum Stroke {
    #[default]
    Idle,
    Recording(Vec<[f32; 2]>),
}

impl Draft {
    fn new(page: usize) -> Self {
        Self {
            page,
            points: Vec::new(),
            stroke: Stroke::Idle,
            tip: None,
        }
    }

    fn begin(&mut self, at: [f32; 2]) {
        self.tip = Some(at);
        self.stroke = Stroke::Recording(vec![at]);
    }

    fn sample(&mut self, at: [f32; 2], scale: f32, pressed: bool) {
        self.tip = Some(at);
        if let Stroke::Recording(stroke) = &mut self.stroke
            && pressed
            && stroke
                .last()
                .is_some_and(|&previous| distance(previous, at) * scale >= SAMPLE_PIXELS)
        {
            append_point(stroke, at);
        }
    }

    fn end(&mut self, at: [f32; 2], scale: f32, scribble: bool) -> Option<bool> {
        let Stroke::Recording(stroke) = std::mem::take(&mut self.stroke) else {
            return None;
        };
        self.tip = Some(at);
        let start = stroke[0];
        if stroke.len() == 1 && distance(start, at) * scale < SAMPLE_PIXELS {
            if scribble {
                return None;
            }
            // A click near the first vertex closes an existing polygon.
            if self.closes_at(at, scale) {
                return Some(true);
            }
            append_point(&mut self.points, at);
            return Some(false);
        }
        for sample in stroke {
            append_point(&mut self.points, sample);
        }
        if self.closes_at(at, scale) {
            // Snap the end of a dragged loop to its start. Drop trailing samples close to the
            // start so they do not become extra vertices at the join.
            while self.points.len() > 3
                && self
                    .points
                    .last()
                    .is_some_and(|point| distance(*point, self.points[0]) * scale <= CLOSE_PIXELS)
            {
                self.points.pop();
            }
            return Some(true);
        }
        append_point(&mut self.points, at);
        Some(false)
    }

    fn closes_at(&self, at: [f32; 2], scale: f32) -> bool {
        self.points.first().is_some_and(|&start| {
            distance(start, at) * scale <= CLOSE_PIXELS && usable_path(&self.points, true)
        })
    }

    fn preview_points(&self, scale: f32) -> Vec<[f32; 2]> {
        let mut points = self.points.clone();
        if let Stroke::Recording(stroke) = &self.stroke {
            for &sample in stroke {
                append_point(&mut points, sample);
            }
        }
        if !points.is_empty()
            && let Some(tip) = self.tip
        {
            let tip = if self.closes_at(tip, scale) {
                points[0]
            } else {
                tip
            };
            append_point(&mut points, tip);
        }
        points
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn append_point(points: &mut Vec<[f32; 2]>, at: [f32; 2]) {
    let previous = points.last_mut();
    if previous.as_ref().is_some_and(|p| **p == at) {
        return;
    }
    if points.len() < MAX_POINTS {
        points.push(at);
    } else if let Some(last) = points.last_mut() {
        // Keep the newest endpoint when a long stroke reaches the path size limit.
        *last = at;
    }
}

fn usable_path(points: &[[f32; 2]], closed: bool) -> bool {
    points
        .first()
        .zip(points.get(1))
        .is_some_and(|(first, second)| {
            first != second && (!closed || points.iter().skip(2).any(|p| p != first && p != second))
        })
}

impl WordTab {
    pub(super) fn freeform_overlay<Editor: crate::Host>(
        &self,
        overlay: Stateful<Div>,
        page: usize,
        cx: &Context<Editor>,
    ) -> Stateful<Div> {
        let scale = self.viewport.stack.scale;
        let draft = match &self.shapes.mode {
            Mode::Freeform { draft, .. } => draft.as_ref().filter(|d| d.page == page),
            _ => None,
        };
        let preview = draft.map(|draft| draft.preview_points(scale));
        let start = draft.and_then(|d| d.points.first().copied());
        overlay
            .when_some(preview, |layer, points| {
                layer.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let at = |[x, y]: [f32; 2]| {
                                bounds.origin + point(px(x * scale), px(y * scale))
                            };
                            if let Some((&first, rest)) = points.split_first()
                                && !rest.is_empty()
                            {
                                let mut line = PathBuilder::stroke(px(1.5));
                                line.move_to(at(first));
                                for &p in rest {
                                    line.line_to(at(p));
                                }
                                if let Ok(line) = line.build() {
                                    window.paint_path(line, rgb(0x1564d2));
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .when_some(start, |layer, [x, y]| {
                layer.child(
                    div()
                        .absolute()
                        .left(px(x * scale - 4.))
                        .top(px(y * scale - 4.))
                        .size(px(8.))
                        .rounded_full()
                        .bg(white())
                        .border_1()
                        .border_color(rgb(0x1564d2)),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let at = tab.drawing_point(page, event.position);
                    let Some(slot) = tab.shapes.path_slot() else {
                        return;
                    };
                    let draft = slot.get_or_insert_with(|| Draft::new(page));
                    if draft.points.is_empty() {
                        draft.page = page;
                    }
                    if draft.page == page {
                        draft.begin(at);
                        w.prevent_default();
                        w.focus(editor.focus(), cx);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |editor, event: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                let at = tab.drawing_point(page, event.position);
                let scale = tab.viewport.stack.scale;
                if let Some(draft) = tab.shapes.path_slot().and_then(Option::as_mut)
                    && draft.page == page
                {
                    draft.sample(at, scale, event.pressed_button == Some(MouseButton::Left));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseUpEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let Some(tool) = tab.shapes.tool() else {
                        return;
                    };
                    let at = tab.drawing_point(page, event.position);
                    let scale = tab.viewport.stack.scale;
                    if let Some(draft) = tab.shapes.path_slot().and_then(Option::as_mut)
                        && draft.page == page
                        && let Some(close) = draft.end(at, scale, tool.scribble)
                        && (close || tool.scribble || event.click_count > 1)
                    {
                        editor.finish_freeform(close, w, cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(draft) = editor
                        .word_mut()
                        .and_then(|tab| tab.shapes.path_slot().and_then(Option::as_mut))
                        && draft.page == page
                    {
                        draft.stroke = Stroke::Idle;
                        draft.tip = None;
                        cx.notify();
                    }
                }),
            )
    }
}

pub(in crate::word) trait WordShapesFreeformExt: crate::Host {
    fn finish_freeform(&mut self, closed: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self
            .word_mut()
            .and_then(|tab| tab.shapes.path_slot().and_then(Option::as_mut))
        else {
            return;
        };
        if matches!(draft.stroke, Stroke::Recording(_)) || !usable_path(&draft.points, closed) {
            return;
        }
        let page = draft.page;
        let path = std::mem::take(&mut draft.points);
        self.commit_shape(
            page,
            json!({"kind": ShapeKind::Freeform, "page": page, "path": path, "closed": closed}),
            w,
            cx,
        );
    }
}
impl<T: crate::Host> WordShapesFreeformExt for T {}
