//! Drawing tools keep their previews outside the document until placement is complete.
use super::*;
use ::ui::action_button;
use serde_json::json;
use skaf_docs::{
    doc::{
        PartKind, StoryRef,
        para::{InlineObject, OBJ, ShapeKind},
    },
    layout::DocLayout,
    placement::drawing_frame,
};

pub(crate) mod appearance;
pub(crate) mod format;
pub(crate) mod freeform;
pub(crate) mod gallery;
pub(crate) mod points;
pub(crate) mod sample;

#[derive(Default)]
pub(super) struct State {
    mode: Mode,
    recent: Vec<Tool>,
    recent_colors: Vec<skaf_docs::doc::props::Rgb>,
}

#[derive(Default)]
enum Mode {
    #[default]
    Idle,
    Figure {
        tool: Tool,
        drag: Option<Drag>,
    },
    Freeform {
        tool: Tool,
        draft: Option<freeform::Draft>,
    },
    Points(points::Edit),
    Sample(sample::Sample),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Tool {
    kind: ShapeKind,
    label: &'static str,
    arrow: &'static str,
    vertical: bool,
    scribble: bool,
}

#[derive(Clone, Copy)]
struct Drag {
    page: usize,
    start: [f32; 2],
    end: [f32; 2],
    constrain: bool,
}

impl Drag {
    fn snap(mut self, alignment: crate::alignment::Settings, page: [f32; 2]) -> Self {
        let snap = alignment.grid_snap(page.map(f64::from));
        let point = |at: [f32; 2]| snap.point(at.map(f64::from)).map(|v| v as f32);
        self.start = point(self.start);
        self.end = point(self.end);
        self
    }
}

impl State {
    pub(super) fn armed(&self) -> bool {
        !matches!(self.mode, Mode::Idle)
    }

    pub(super) fn cancel(&mut self) -> bool {
        !matches!(std::mem::take(&mut self.mode), Mode::Idle)
    }

    fn tool(&self) -> Option<Tool> {
        match self.mode {
            Mode::Figure { tool, .. } | Mode::Freeform { tool, .. } => Some(tool),
            _ => None,
        }
    }

    fn drag(&self) -> Option<Drag> {
        match self.mode {
            Mode::Figure { drag, .. } => drag,
            _ => None,
        }
    }

    fn drag_slot(&mut self) -> Option<&mut Option<Drag>> {
        match &mut self.mode {
            Mode::Figure { drag, .. } => Some(drag),
            _ => None,
        }
    }

    fn point_edit(&mut self) -> Option<&mut points::Edit> {
        match &mut self.mode {
            Mode::Points(edit) => Some(edit),
            _ => None,
        }
    }

    fn take_point_edit(&mut self) -> Option<points::Edit> {
        match std::mem::take(&mut self.mode) {
            Mode::Points(edit) => Some(edit),
            other => {
                self.mode = other;
                None
            }
        }
    }

    fn path_slot(&mut self) -> Option<&mut Option<freeform::Draft>> {
        match &mut self.mode {
            Mode::Freeform { draft, .. } => Some(draft),
            _ => None,
        }
    }
}

pub(super) fn is_box(doc: &WordDocument, story: StoryRef) -> bool {
    matches!(story,StoryRef(Some(id)) if doc.parts.get(&id).is_some_and(|p|p.kind==PartKind::TextBox))
}

impl WordTab {
    pub(super) fn editing_shape_text(&self) -> bool {
        is_box(&self.session.doc, self.session.story())
            && skaf_docs::object_selection(&self.session).is_none()
    }

    pub(super) fn active_shape_anchor(&self) -> Option<Pos> {
        let StoryRef(Some(id)) = self.session.story() else {
            return None;
        };
        if !self.editing_shape_text() {
            return None;
        }
        if let Some(pos) = self.picture.inspector.selected()
            && matches!(self.session.doc.para_at(pos).and_then(|p|p.object_at(pos.off)),Some(InlineObject::Shape{story:Some(s),..}) if *s==id)
        {
            return Some(pos.clone());
        }
        let mut pos = self.session.doc.text_box_anchor(id)?;
        pos.off = pos.off.checked_sub(OBJ.len_utf8())?;
        Some(pos)
    }

    pub(super) fn drawing_host(&self, layout: &DocLayout) -> StoryRef {
        let current = self.session.story();
        if let StoryRef(Some(id)) = current
            && is_box(&self.session.doc, current)
        {
            return layout
                .text_box_story(id, self.session.page_hint)
                .unwrap_or(StoryRef::Body);
        }
        current
    }

    pub(super) fn drawing_frame_selection(&self) -> Option<(Pos, &InlineObject)> {
        skaf_docs::object_selection(&self.session).or_else(|| {
            let pos = self.active_shape_anchor()?;
            let object = self.session.doc.para_at(&pos)?.object_at(pos.off)?;
            matches!(object, InlineObject::Shape { .. }).then_some((pos, object))
        })
    }

    pub(super) fn selected_shape(&self) -> Option<&InlineObject> {
        let (_, object) = self.drawing_frame_selection()?;
        matches!(object, InlineObject::Shape { .. }).then_some(object)
    }

    pub(super) fn only_shape_selected(&self) -> bool {
        self.session.also_selected.is_empty()
            && matches!(
                skaf_docs::object_selection(&self.session),
                Some((_, InlineObject::Shape { .. }))
            )
    }

    pub(super) fn drawing_title(&self) -> &'static str {
        if self.selected_word_chart().is_some() {
            "Chart Design"
        } else if self.selected_shape().is_some() {
            "Shape Format"
        } else {
            "Picture Format"
        }
    }

    fn drawing_point(&self, page: usize, at: Point<Pixels>) -> [f32; 2] {
        let p = at - self.bounds.get().origin - self.viewport.stack.sheet(page).origin;
        [
            f32::from(p.x) / self.viewport.stack.scale,
            f32::from(p.y) / self.viewport.stack.scale,
        ]
    }

    pub(super) fn shape_overlay<Editor: crate::Host>(
        &self,
        page: usize,
        layout: &DocLayout,
        alignment: crate::alignment::Settings,
        cx: &Context<Editor>,
    ) -> Stateful<Div> {
        let scale = self.viewport.stack.scale;
        let sheet = &layout.pages[page];
        let preview = self
            .shapes
            .drag()
            .filter(|d| d.page == page)
            .zip(self.shapes.tool());
        let overlay = div()
            .id(("word-draw", page))
            .absolute()
            .inset_0()
            .cursor(CursorStyle::Crosshair)
            .debug_selector(|| "word-draw-overlay".into());
        if matches!(self.shapes.mode, Mode::Sample(_)) {
            return overlay
                .debug_selector(|| "word-sample-overlay".into())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                        editor.apply_page_sample(page, event.position, w, cx);
                    }),
                );
        }
        if let Mode::Points(edit) = &self.shapes.mode {
            return self.point_overlay(overlay, edit, page, layout, cx);
        }
        if matches!(self.shapes.mode, Mode::Freeform { .. }) {
            return self.freeform_overlay(overlay, page, cx);
        }
        overlay
            .when_some(preview, |layer, (d, tool)| {
                let d = d.snap(alignment, [sheet.w, sheet.h]);
                let [x, y, w, h] = drawing_frame(
                    tool.kind,
                    tool.vertical,
                    d.start,
                    d.end,
                    d.constrain,
                    [sheet.w, sheet.h],
                );
                let reverse = tool.kind.is_open() && d.end[0] < d.start[0];
                let up = tool.kind.is_open() && d.end[1] < d.start[1];
                layer.child(
                    gallery::preview(tool, rgb(0x1564d2), reverse, up)
                        .absolute()
                        .left(px(x * scale))
                        .top(px(y * scale))
                        .w(px((w * scale).max(1.)))
                        .h(px((h * scale).max(1.))),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let start = tab.drawing_point(page, event.position);
                    let Some(drag) = tab.shapes.drag_slot() else {
                        return;
                    };
                    *drag = Some(Drag {
                        page,
                        start,
                        end: start,
                        constrain: event.modifiers.shift,
                    });
                    w.prevent_default();
                    w.focus(editor.focus(), cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |editor, event: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                if tab.shapes.drag().is_some_and(|d| d.page == page) {
                    let end = tab.drawing_point(page, event.position);
                    if let Some(d) = tab.shapes.drag_slot().and_then(Option::as_mut) {
                        d.end = end;
                        d.constrain = event.modifiers.shift;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseUpEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    if let Some(mut d) = tab.shapes.drag_slot().and_then(Option::take)
                        && d.page == page
                    {
                        d.end = tab.drawing_point(page, event.position);
                        d.constrain = event.modifiers.shift;
                        editor.place_shape(d, w, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut()
                        && let Some(drag) = tab.shapes.drag_slot()
                        && drag.is_some_and(|d| d.page == page)
                    {
                        *drag = None;
                        cx.notify();
                    }
                }),
            )
    }

    pub(super) fn shape_prompt<Editor: crate::Host>(
        &self,
        top: f32,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let instruction = match &self.shapes.mode {
            Mode::Sample(_) => "Click a page color to sample it".into(),
            Mode::Points(_) => "Drag a point to reshape".into(),
            Mode::Freeform { tool, .. } if tool.scribble => "Drag to scribble".into(),
            Mode::Freeform { .. } => "Return to finish · Click start to close".into(),
            Mode::Figure { tool, .. } => format!("Drag to draw · {}", tool.label),
            Mode::Idle => String::new(),
        };
        let cancel = if matches!(self.shapes.mode, Mode::Sample(_)) {
            "Cancel color sampling (Esc)"
        } else {
            "Cancel drawing (Esc)"
        };
        row()
            .absolute()
            .top(px(top + 8.))
            .right(px(12.))
            .bg(c.bg)
            .border_1()
            .border_color(c.line)
            .rounded(px(8.))
            .shadow_sm()
            .pl(px(10.))
            .pr(px(2.))
            .gap(px(6.))
            .occlude()
            .text_size(px(12.))
            .text_color(c.fg)
            .child(instruction)
            .child(
                action_button(
                    "word-cancel-shape",
                    cancel,
                    cx.listener(|e, _, w, cx| {
                        e.word_escape(w, cx);
                    }),
                )
                .tool_icon("x", cancel),
            )
    }
}

pub(in crate::word) trait WordShapesExt: crate::Host {
    fn arm_shape(&mut self, tool: Tool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_word_equation(w, cx) || !self.word_command_enabled("insert.drawingAt") {
            return;
        }
        self.end_word_input();
        let Some(tab) = self.word_mut() else { return };
        tab.shapes.mode = if tool.kind == ShapeKind::Freeform {
            Mode::Freeform { tool, draft: None }
        } else {
            Mode::Figure { tool, drag: None }
        };
        if crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
            tab.inspector = false;
        }
        w.focus(self.focus(), cx);
        cx.notify();
    }

    fn commit_shape(
        &mut self,
        page: usize,
        params: serde_json::Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let Some(tool) = tab.shapes.tool() else {
            return;
        };
        tab.shapes.mode = Mode::Idle;
        let revision = tab.session.rev();
        self.run_word("insert.drawingAt", params, w, cx);
        if let Some(tab) = self.word_mut()
            && tab.session.rev() != revision
        {
            tab.shapes.recent.retain(|t| *t != tool);
            tab.shapes.recent.insert(0, tool);
            tab.shapes.recent.truncate(5);
            tab.viewport.view.page = page;
            tab.session.page_hint = page;
            tab.viewport.reveal = None;
            tab.picture.inspector.forget_selection();
        }
        cx.notify();
    }

    fn finish_shape(&mut self, close: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if tab.shapes.take_point_edit().is_some() {
            cx.notify();
            return;
        }
        if matches!(tab.shapes.mode, Mode::Freeform { .. }) {
            self.finish_freeform(close, w, cx);
            return;
        }
        if let Some(caret) = tab
            .session
            .layout()
            .caret_on(&tab.session.sel.drag.end, tab.session.page_hint)
        {
            let start = [caret.x, caret.top];
            self.place_shape(
                Drag {
                    page: caret.page,
                    start,
                    end: start,
                    constrain: false,
                },
                w,
                cx,
            );
        }
    }

    fn finish_shape_text(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.focus().is_focused(w) {
            return false;
        }
        let Some(tab) = self.word_mut() else {
            return false;
        };
        if tab.ime.composing() {
            return false;
        }
        let Some(pos) = tab.active_shape_anchor() else {
            return false;
        };
        tab.select_drawing(pos, false);
        tab.picture.inspector.forget_selection();
        w.notify_text_selection_changed(self.focus());
        cx.notify();
        true
    }
}
impl<T: crate::Host> WordShapesExt for T {}

trait WordShapesLocal: crate::Host {
    fn place_shape(&mut self, d: Drag, w: &mut Window, cx: &mut Context<Self>) {
        let alignment = self.alignment_settings();
        let Some(tab) = self.word_mut() else { return };
        let Some(tool) = tab.shapes.tool() else {
            return;
        };
        let d = if alignment.snap_grid {
            let layout = tab.session.layout();
            let Some(sheet) = layout.pages.get(d.page) else {
                return;
            };
            d.snap(alignment, [sheet.w, sheet.h])
        } else {
            d
        };
        self.commit_shape(
            d.page,
            json!({"kind":tool.kind,"page":d.page,"start":d.start,"end":d.end,
                "arrow":tool.arrow,"vertical":tool.vertical,"constrain":d.constrain}),
            w,
            cx,
        );
    }
}
impl<T: crate::Host> WordShapesLocal for T {}
