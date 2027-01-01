use super::*;
use skaf_docs::placement::points::{self as geometry, MOVE};

const HANDLE_RADIUS: f32 = 6.;

pub(super) struct Edit {
    pos: Pos,
    page: usize,
    capture: PointCapture,
}

#[derive(Clone, Copy, Default)]
enum PointCapture {
    #[default]
    Ready,
    Dragging(PointDrag),
}

impl PointCapture {
    fn drag(self) -> Option<PointDrag> {
        match self {
            Self::Ready => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    fn drag_mut(&mut self) -> Option<&mut PointDrag> {
        match self {
            Self::Ready => None,
            Self::Dragging(drag) => Some(drag),
        }
    }
}

#[derive(Clone, Copy)]
struct PointDrag {
    path: usize,
    point: usize,
    offset: [f32; 2],
    start: [f32; 2],
    target: [f32; 2],
}

impl PointDrag {
    fn destination(self, at: [f32; 2]) -> [f32; 2] {
        [at[0] + self.offset[0], at[1] + self.offset[1]]
    }
}

impl WordTab {
    pub(super) fn point_overlay<Editor: crate::Host>(
        &self,
        overlay: Stateful<Div>,
        edit: &Edit,
        page: usize,
        layout: &DocLayout,
        cx: &Context<Editor>,
    ) -> Stateful<Div> {
        let Some(selected) = geometry::selected(&self.session) else {
            return overlay;
        };
        if page != edit.page || selected.pos != edit.pos {
            return overlay;
        }
        let Some(hit) = layout
            .object(&edit.pos, edit.page)
            .filter(|hit| hit.page == page)
        else {
            return overlay;
        };
        let scale = self.viewport.stack.scale;
        let mut paths = selected.geometry.placed(0., 0., hit.rect.w, hit.rect.h);
        let sheet = &layout.pages[page];
        let drag = edit.capture.drag();
        if let Some(drag) = drag
            && let Some(point) = paths
                .get_mut(drag.path)
                .and_then(|(path, _)| path.get_mut(drag.point))
        {
            *point =
                geometry::edit_location(&hit, drag.target, [sheet.w, sheet.h], selected.flexible);
        }
        let mut handles = Vec::new();
        for (path_index, (path, _)) in paths.iter_mut().enumerate() {
            let mut previous = None::<[f32; 2]>;
            let len = path.len();
            for (point_index, at) in path.iter_mut().enumerate() {
                *at = geometry::on_page(&hit, *at);
                // Space out visible handles on densely sampled strokes. Zoom exposes finer detail.
                if previous.is_none_or(|p| distance(p, *at) * scale >= HANDLE_RADIUS * 2.)
                    || point_index + 1 == len
                    || drag.is_some_and(|d| d.path == path_index && d.point == point_index)
                {
                    handles.push((path_index, point_index, *at));
                    previous = Some(*at);
                }
            }
        }
        let paint_handles = handles.clone();
        overlay
            .cursor(CursorStyle::Arrow)
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let position =
                            |[x, y]: [f32; 2]| bounds.origin + point(px(x * scale), px(y * scale));
                        for (path, closed) in &paths {
                            if let Some((&first, rest)) = path.split_first()
                                && !rest.is_empty()
                            {
                                let mut outline = PathBuilder::stroke(px(1.25));
                                outline.move_to(position(first));
                                for &at in rest {
                                    outline.line_to(position(at));
                                }
                                if *closed {
                                    outline.close();
                                }
                                if let Ok(outline) = outline.build() {
                                    window.paint_path(outline, rgb(0x1564d2));
                                }
                            }
                        }
                        for &(path, point_index, at) in &paint_handles {
                            let at = position(at);
                            let outer =
                                Bounds::new(at - point(px(4.), px(4.)), size(px(8.), px(8.)));
                            let inner =
                                Bounds::new(at - point(px(3.), px(3.)), size(px(6.), px(6.)));
                            window.paint_quad(gpui::fill(outer, rgb(0x1564d2)));
                            if drag.is_none_or(|d| d.path != path || d.point != point_index) {
                                window.paint_quad(gpui::fill(inner, white()));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let at = tab.drawing_point(page, event.position);
                    let Some(edit) = tab.shapes.point_edit() else {
                        return;
                    };
                    let Some(&(path, point, vertex)) = handles
                        .iter()
                        .filter(|&&(_, _, p)| distance(p, at) * scale <= HANDLE_RADIUS)
                        .min_by(|&&(_, _, a), &&(_, _, b)| {
                            distance(a, at).total_cmp(&distance(b, at))
                        })
                    else {
                        return;
                    };
                    edit.capture = PointCapture::Dragging(PointDrag {
                        path,
                        point,
                        offset: [vertex[0] - at[0], vertex[1] - at[1]],
                        start: at,
                        target: vertex,
                    });
                    w.focus(editor.focus(), cx);
                    w.prevent_default();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |editor, event: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                let at = tab.drawing_point(page, event.position);
                if event.pressed_button == Some(MouseButton::Left)
                    && let Some(drag) = tab.shapes.point_edit().and_then(|e| e.capture.drag_mut())
                {
                    drag.target = drag.destination(at);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseUpEvent, w, cx| {
                    editor.commit_shape_point(page, event.position, w, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(edit) = editor.word_mut().and_then(|t| t.shapes.point_edit()) {
                        edit.capture = PointCapture::Ready;
                        cx.notify();
                    }
                }),
            )
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(in crate::word) trait WordShapesPointsExt: crate::Host {
    fn toggle_shape_points(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .word()
            .is_some_and(|tab| matches!(tab.shapes.mode, Mode::Points(_)))
        {
            self.word_escape(w, cx);
            return;
        }
        if !self.word_command_enabled(MOVE) {
            return;
        }
        self.end_word_input();
        let Some(tab) = self.word_mut() else { return };
        let Some(selection) = geometry::selected(&tab.session) else {
            return;
        };
        let pos = selection.pos;
        let layout = tab.session.layout();
        let Some(hit) = layout.object(&pos, tab.session.page_hint) else {
            return;
        };
        tab.shapes.mode = Mode::Points(Edit {
            pos,
            page: hit.page,
            capture: PointCapture::Ready,
        });
        if crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
            tab.inspector = false;
        }
        w.focus(self.focus(), cx);
        cx.notify();
    }
}
impl<T: crate::Host> WordShapesPointsExt for T {}

trait WordShapesPointsLocal: crate::Host {
    fn commit_shape_point(
        &mut self,
        page: usize,
        mouse: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let Some(mut edit) = tab.shapes.take_point_edit() else {
            return;
        };
        let at = tab.drawing_point(page, mouse);
        if let PointCapture::Dragging(drag) = std::mem::take(&mut edit.capture)
            && distance(drag.start, at) * tab.viewport.stack.scale >= 1.
        {
            self.run_word(
                MOVE,
                json!({"page": page, "path": drag.path, "point": drag.point, "at": drag.destination(at)}),
                w,
                cx,
            );
        }
        if let Some(tab) = self.word_mut()
            && geometry::selected(&tab.session).is_some_and(|target| target.pos == edit.pos)
        {
            tab.shapes.mode = Mode::Points(edit);
        }
        cx.notify();
    }
}
impl<T: crate::Host> WordShapesPointsLocal for T {}
