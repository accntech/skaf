//! The page is a raster. Hit targets and edits use the same Word layout in page points.
use super::*;
use desktop_shell::handles::resize_handle;
use serde_json::Value;
use skaf_docs::{
    Selection,
    doc::StoryRef,
    layout::DocLayout,
    table_mouse,
    table_resize::{self, Edge},
};

#[derive(Clone, Copy)]
enum Grip {
    Move,
    Resize(Edge),
    Ruler(usize),
}

impl Grip {
    fn command(self) -> &'static str {
        match self {
            Self::Move => "table.moveDrag",
            Self::Resize(_) | Self::Ruler(_) => "table.resizeDrag",
        }
    }

    fn cursor(self, rtl: bool) -> CursorStyle {
        match self {
            Self::Move => CursorStyle::OpenHand,
            Self::Resize(Edge::Line(table_resize::Axis::Across, _)) | Self::Ruler(_) => {
                CursorStyle::ResizeLeftRight
            }
            Self::Resize(Edge::Line(table_resize::Axis::Down, _)) => CursorStyle::ResizeUpDown,
            Self::Resize(Edge::Corner) if rtl => CursorStyle::ResizeUpRightDownLeft,
            Self::Resize(Edge::Corner) => CursorStyle::ResizeUpLeftDownRight,
        }
    }
}

pub(super) enum Capture {
    Idle,
    Dragging(Transform),
}

impl Capture {
    fn drag(&self) -> Option<&Transform> {
        match self {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    fn drag_mut(&mut self) -> Option<&mut Transform> {
        match self {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    pub(super) fn finish(&mut self) -> Option<Transform> {
        match std::mem::replace(self, Self::Idle) {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }
}

enum Preview {
    Inactive,
    Pending(Value),
    Ready {
        params: Value,
        frame: Rc<WordPreview>,
    },
}

impl Preview {
    fn params(&self) -> Option<&Value> {
        match self {
            Self::Inactive => None,
            Self::Pending(params) | Self::Ready { params, .. } => Some(params),
        }
    }
}

pub(super) struct Transform {
    grip: Grip,
    page: usize,
    start: Point<f32>,
    grab: Point<Pixels>,
    scale: f32,
    revision: u64,
    selection: Selection,
    preview: Preview,
}

fn reach(scale: f32) -> f32 {
    (3. / scale).clamp(0.75, 3.5)
}

impl Transform {
    fn current(&self, tab: &WordTab) -> bool {
        tab.session.rev() == self.revision
            && tab.session.sel == self.selection
            && tab.command_enabled(self.grip.command())
    }

    fn params(&self, at: Point<Pixels>, mods: Modifiers) -> Option<Value> {
        let mut delta = at - self.grab;
        let ruler = matches!(self.grip, Grip::Ruler(_));
        if ruler {
            delta.y = px(0.);
        }
        if delta.x.abs().max(delta.y.abs()) < px(2.) {
            return None;
        }
        Some(json!({
            "page":self.page, "x":self.start.x, "y":self.start.y, "reach":reach(self.scale),
            "toX":self.start.x + f32::from(delta.x) / self.scale,
            "toY":self.start.y + f32::from(delta.y) / self.scale,
            // A ruler drag changes one column and carries the following columns along.
            "shift":ruler || mods.shift, "ctrl":mods.control,
        }))
    }
}

fn grip_target<Editor: crate::Host>(
    grip: Grip,
    rtl: bool,
    center: Option<Point<f32>>,
    page: usize,
    cx: &Context<Editor>,
) -> Div {
    div().absolute().cursor(grip.cursor(rtl)).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |editor, e: &MouseDownEvent, w, cx| {
            let Some(tab) = editor.word_mut() else { return };
            if !tab.command_enabled(grip.command()) {
                return;
            }
            // Handles have a minimum screen size. Anchor the command at the
            // engine's handle centre even when grabbing its outer padding.
            let scale = tab.viewport.stack.scale;
            let start = center.unwrap_or_else(|| tab.table_point(page, e.position));
            w.prevent_default();
            cx.stop_propagation();
            if let Grip::Resize(Edge::Line(table_resize::Axis::Across, line)) | Grip::Ruler(line) =
                grip
                && line != 0
                && e.click_count == 2
                && tab.command_enabled("table.fitColumn")
            {
                editor.run_word(
                    "table.fitColumn",
                    json!({"page":page,"x":start.x,"y":start.y,"reach":reach(scale)}),
                    w,
                    cx,
                );
                return;
            }
            tab.session.close_typing();
            tab.viewport.reveal = None;
            tab.table.transform = Capture::Dragging(Transform {
                grip,
                page,
                start,
                grab: e.position,
                scale,
                revision: tab.session.rev(),
                selection: tab.session.sel.clone(),
                preview: Preview::Inactive,
            });
            w.focus(editor.focus(), cx);
            cx.notify();
        }),
    )
}

/// Keep the page-space anchor so a ruler drag hits the same border as a canvas drag.
pub(in crate::word) struct RulerColumn {
    pub line: usize,
    pub x: f32,
    pub band: std::ops::Range<f32>,
    pub active: bool,
    y: f32,
}

impl RulerColumn {
    pub(in crate::word) fn target<Editor: crate::Host>(
        &self,
        page: usize,
        cx: &Context<Editor>,
    ) -> Div {
        grip_target(
            Grip::Ruler(self.line),
            false,
            Some(point(self.x, self.y)),
            page,
            cx,
        )
    }
}

impl WordTab {
    pub(in crate::word) fn transforming_table(&self) -> bool {
        matches!(self.table.transform, Capture::Dragging(_))
    }

    pub(in crate::word) fn table_preview(&mut self) -> Option<Rc<WordPreview>> {
        if !self.table.transform.drag()?.current(self) {
            self.table.transform = Capture::Idle;
            return None;
        }
        let drag = self.table.transform.drag_mut()?;
        if let Preview::Pending(params) = &drag.preview {
            let (doc, selection, layout) =
                self.session.preview_layout(drag.grip.command(), params)?;
            drag.preview = Preview::Ready {
                params: params.clone(),
                frame: Rc::new(WordPreview {
                    doc,
                    selection,
                    layout,
                }),
            };
        }
        match &drag.preview {
            Preview::Ready { frame, .. } => Some(frame.clone()),
            _ => None,
        }
    }

    pub(in crate::word) fn table_grips<Editor: crate::Host>(
        &self,
        page: usize,
        doc: &WordDocument,
        layout: &DocLayout,
        columns: &mut Vec<RulerColumn>,
        cx: &Context<Editor>,
    ) -> Vec<Div> {
        if !self.command_enabled("table.resizeDrag") || self.picture.drag.active() {
            return Vec::new();
        }
        let mut grips = Vec::new();
        let scale = self.viewport.stack.scale;
        let story = self.session.story();
        let selected = self.session.sel.drag.end.path.cell();
        let active = self.table.transform.drag().map(|drag| drag.grip);
        let target = |grip, rtl, center| grip_target(grip, rtl, center, page, cx);
        for (area, t) in table_resize::borders(layout, doc, page, reach(scale)) {
            if t.story != story {
                continue;
            }
            let (name, edge) = match t.edge {
                Edge::Line(table_resize::Axis::Across, n) => {
                    let line = t.grid_line(n);
                    // A merged cell may interrupt a border. Only expose the run that
                    // crosses the active row, anchored clear of its horizontal edges.
                    if self.viewport.rulers
                        && page == self.viewport.view.page
                        && let Some((path, row, _)) = &selected
                        && *path == t.table
                        && let Some(row) = t.rows.iter().find(|r| r.row == *row)
                    {
                        let y = (row.top + row.bottom) * 0.5;
                        if (area.y..area.bottom()).contains(&y) {
                            columns.push(RulerColumn {
                                line,
                                x: t.cols[n],
                                band: t.cols[n]..t.cols[n],
                                y,
                                active: matches!(active, Some(Grip::Ruler(i)) if i == line),
                            });
                        }
                    }
                    (
                        format!("word-table-column-{n}"),
                        Edge::Line(table_resize::Axis::Across, line),
                    )
                }
                Edge::Line(table_resize::Axis::Down, n) => (format!("word-table-row-{n}"), t.edge),
                Edge::Corner => continue,
            };
            grips.push(
                target(Grip::Resize(edge), t.rtl, None)
                    .debug_selector(move || name.clone())
                    .left(px(area.x * scale))
                    .top(px(area.y * scale))
                    .w(px(area.w * scale))
                    .h(px(area.h * scale)),
            );
        }
        let Some((path, ..)) = selected else {
            return grips;
        };
        let Some(table) = doc.table(story, &path) else {
            return grips;
        };
        let rtl = table.props.bidi_visual;
        let (handle, corner) = table_mouse::caret_handles(layout, doc, story, &path, page);
        let accent = rgb(0x1564d2);
        if let Some(h) = handle
            && story == StoryRef::Body
            && path.depth() == 0
            && self.command_enabled("table.moveDrag")
        {
            let center = point(h.x + h.w / 2., h.y + h.h / 2.);
            let edge = if rtl { h.x - 2. } else { h.right() + 2. };
            let moving = matches!(active, Some(Grip::Move));
            grips.push(
                target(Grip::Move, rtl, Some(center))
                    .debug_selector(|| "word-table-move".into())
                    .left(px(edge * scale + if rtl { 1. } else { -19. }).max(px(0.)))
                    .top(px((h.bottom() + 2.) * scale - 19.).max(px(0.)))
                    .size(px(18.))
                    .when(moving, |handle| handle.cursor(CursorStyle::ClosedHand))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(::ui::move_handle(moving)),
            );
        }
        if let Some(h) = corner {
            let center = point(h.x + h.w / 2., h.y + h.h / 2.);
            grips.push(
                target(Grip::Resize(Edge::Corner), rtl, Some(center))
                    .debug_selector(|| "word-table-resize".into())
                    .left(px(
                        (if rtl { h.right() } else { h.x }) * scale - if rtl { 12. } else { 2. }
                    ))
                    .top(px(h.y * scale - 2.))
                    .size(px(14.))
                    .child(resize_handle(
                        point(px(7.), px(7.)),
                        accent,
                        matches!(active, Some(Grip::Resize(Edge::Corner))),
                    )),
            );
        }
        grips
    }
}

pub(in crate::word) fn track<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::end_table_transform))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::end_table_transform))
        .on_mouse_move(cx.listener(Editor::move_table_transform))
}

pub(in crate::word) trait WordTableMovementExt: crate::Host {
    fn move_table_transform(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let Some(drag) = tab.table.transform.drag_mut() else {
            return;
        };
        if e.pressed_button != Some(MouseButton::Left) {
            tab.table.transform = Capture::Idle;
            cx.notify();
            return;
        }
        let params = drag.params(e.position, e.modifiers);
        if params.as_ref() != drag.preview.params() {
            drag.preview = params.map_or(Preview::Inactive, Preview::Pending);
            cx.notify();
        }
    }
}
impl<T: crate::Host> WordTableMovementExt for T {}

trait WordTableMovementLocal: crate::Host {
    fn end_table_transform(&mut self, e: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        if e.button != MouseButton::Left {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        let Some(drag) = tab.table.transform.finish() else {
            return;
        };
        cx.notify();
        cx.stop_propagation();
        if !drag.current(tab) {
            return;
        }
        if let Some(params) = drag.params(e.position, e.modifiers) {
            self.run_word(drag.grip.command(), params, w, cx);
        } else if matches!(drag.grip, Grip::Move) {
            self.run_word("table.selectTable", json!({}), w, cx);
        }
    }
}
impl<T: crate::Host> WordTableMovementLocal for T {}
