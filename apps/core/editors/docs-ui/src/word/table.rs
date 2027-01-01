//! Table size picker and page drawing share the active document's insertion commands.
use super::*;
use ::ui::{NumberControl, action_button, surface, surface::SurfaceExt as _};
use serde_json::json;
use skaf_docs::{MAX_TABLE_ROWS, doc::table::MAX_COLS, table_draw};

pub(crate) mod controls;
pub(crate) mod movement;
pub(crate) mod preview;
pub(super) use movement::RulerColumn;

pub(super) fn track<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    controls::track_stroke(movement::track(body, cx), cx)
}

const COLS: usize = 10;
const ROWS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
struct Dimensions {
    cols: usize,
    rows: usize,
}

const FIRST: Dimensions = Dimensions { cols: 1, rows: 1 };

impl Dimensions {
    fn labels(self) -> (&'static str, &'static str) {
        (
            if self.cols == 1 { "column" } else { "columns" },
            if self.rows == 1 { "row" } else { "rows" },
        )
    }
}

enum Mode {
    Grid,
    Custom([Entity<InputState>; 2]),
    Draw(DrawCapture),
    Pen(controls::Pen, controls::PenState),
}

enum DrawCapture {
    Ready,
    Dragging(Drag),
}

impl DrawCapture {
    fn finish(&mut self) -> Option<Drag> {
        match std::mem::replace(self, Self::Ready) {
            Self::Ready => None,
            Self::Dragging(drag) => Some(drag),
        }
    }
}

pub(super) struct Picker {
    pub(super) focus: FocusHandle,
    size: Dimensions,
    mode: Mode,
    pub(super) layout: bool,
    pub(super) collapsed: std::collections::HashSet<inspector::TableSection>,
    transform: movement::Capture,
}

impl Picker {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            size: FIRST,
            mode: Mode::Grid,
            layout: false,
            collapsed: inspector::TableSection::initially_collapsed(),
            transform: movement::Capture::Idle,
        }
    }

    pub(super) fn reset(&mut self) {
        self.transform = movement::Capture::Idle;
        self.mode = Mode::Grid;
        self.size = FIRST;
    }

    pub(super) fn cancel(&mut self) -> bool {
        if self.transform.finish().is_some() {
            return true;
        }
        if matches!(self.mode, Mode::Grid) {
            return false;
        }
        if self.custom() {
            self.mode = Mode::Grid;
        } else {
            self.reset();
        }
        true
    }

    pub(super) fn drawing(&self) -> bool {
        matches!(self.mode, Mode::Draw(_))
    }

    pub(super) fn custom(&self) -> bool {
        matches!(self.mode, Mode::Custom(_))
    }

    pub(super) fn title(&self) -> &'static str {
        if self.custom() {
            "Custom size"
        } else {
            "Insert table"
        }
    }

    pub(super) fn panel<Editor: crate::Host>(
        &self,
        tab: &WordTab,
        width: f32,
        c: Colors,
        w: &Window,
        cx: &Context<Editor>,
    ) -> Div {
        let enabled = tab.command_enabled("insert.table");
        if let Mode::Custom(fields) = &self.mode {
            return custom_panel(tab, fields, enabled, c, cx);
        }
        // Reserve room for the grid's focus ring and keep its cells square.
        let pitch = ((width - 36.) / COLS as f32).floor().min(22.);
        let blue = FileFormat::Docs.color(c);
        let fill =
            c.bg.blend(rgb(0x367ad5).alpha(if c.dark { 0.5 } else { 0.17 }));
        let line = c.bg.blend(c.muted.alpha(0.74));
        let selected_line = fill.blend(blue.alpha(0.45));
        let Dimensions { cols, rows } = self.size;
        let (columns_label, rows_label) = self.size.labels();
        let rule = px(1. / w.scale_factor());
        let range = || {
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(pitch * cols as f32))
                .h(px(pitch * rows as f32))
        };
        let grid = col()
            .id("word-table-grid")
            .debug_selector(|| "word-table-grid".into())
            .role(Role::Button)
            .aria_label(format!(
                "Insert table, {cols} {columns_label}, {rows} {rows_label}"
            ))
            .flex_none()
            .relative()
            .w(px(pitch * COLS as f32))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .squircle_frame(px(3.), c.bg, line),
            )
            .when(enabled, |s| {
                s.track_focus(&self.focus)
                    .cursor_pointer()
                    .on_key_down(cx.listener(Editor::table_key))
                    .child(range().squircle(px(3.), fill))
                    .when(
                        self.focus.is_focused(w) && w.last_input_was_keyboard(),
                        |s| s.child(surface::outline(px(5.), px(2.), c.ring).inset(px(-4.))),
                    )
            })
            .when(!enabled, |s| s.opacity(0.5))
            .children((1..=ROWS).map(|r| {
                row().flex_none().children((1..=COLS).map(|col| {
                    let size = Dimensions { cols: col, rows: r };
                    let selected = enabled && col <= cols && r <= rows;
                    div()
                        .id(("word-table-cell", (r - 1) * COLS + col))
                        .debug_selector(move || format!("word-table-cell-{col}-{r}"))
                        .size(px(pitch))
                        .flex_none()
                        // Each shared edge is painted once. The range owns its perimeter.
                        .border_color(if selected { selected_line } else { line })
                        .when(col < COLS && !(selected && col == cols), |s| {
                            s.border_r(rule)
                        })
                        .when(r < ROWS && !(selected && r == rows), |s| s.border_b(rule))
                        .when(selected && size == self.size, |s| {
                            s.flex()
                                .items_center()
                                .justify_center()
                                .squircle(px(3.), blue)
                                .child(icon("check", 14.).text_color(c.bg))
                        })
                        .when(enabled, |s| {
                            s.on_mouse_move(cx.listener(move |editor, _, _, cx| {
                                if let Some(tab) = editor.word_mut()
                                    && tab.table.size != size
                                {
                                    tab.table.size = size;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(
                                move |editor, _, w, cx| {
                                    editor.insert_table(size, w, cx);
                                },
                            ))
                        })
                }))
            }))
            .when(enabled, |s| {
                // Paint the outline last so internal rules never interrupt it.
                s.child(
                    range()
                        .debug_selector(|| "word-table-range".into())
                        .child(surface::outline(px(3.), px(1.5), blue).inset_0()),
                )
            });
        let action = |id: &'static str, label, draw| {
            let glyph = if draw {
                svg().data(include_bytes!("../../../../assets/table-draw.svg"))
            } else {
                svg().path("icons/table-minimalistic.svg")
            };
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    editor.table_action(draw, w, cx);
                }),
            )
            .debug_selector(move || id.into())
            .enabled(if draw {
                tab.command_enabled("table.draw")
            } else {
                enabled
            })
            .selected(draw && self.drawing())
            .outline()
            .reveal_on_focus(&tab.inspector_scroll)
            .justify_start()
            .w_full()
            .h(px(32.))
            .px(px(8.))
            .gap(px(8.))
            .child(
                glyph
                    .size(px(16.))
                    .flex_none()
                    .text_color(c.fg.blend(c.muted.alpha(0.55))),
            )
            .child(label)
            .when(!draw, |s| {
                s.child(::ui::spacer())
                    .child(::ui::icon("chevron-right", 13.).text_color(c.muted))
            })
        };
        let count = |n: usize| {
            div()
                .text_size(px(13.))
                .text_color(c.fg)
                .font_weight(FontWeight::SEMIBOLD)
                .child(n.to_string())
        };
        let picker = col()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(6.))
            .child(
                row()
                    .w(px(pitch * COLS as f32))
                    .debug_selector(move || format!("word-table-size-{cols}-{rows}"))
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .h(px(32.))
                    .child(count(cols))
                    .child(columns_label)
                    .child("×")
                    .child(count(rows))
                    .child(rows_label),
            )
            .child(grid);
        let actions = col()
            .gap(px(6.))
            .child(action("word-table-custom", "Custom size", false))
            .child(action("word-table-draw", "Draw table", true))
            .when(self.drawing(), |body| {
                body.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(
                            "Drag to draw a table. To split a cell, draw at least halfway across it, away from existing borders. Press Esc to stop.",
                        ),
                )
            });
        crate::ui::section_list()
            .text_size(px(13.))
            .child(picker)
            .child(tab.property_group("word-insert-table-actions", "Quick actions", actions, cx))
    }
}

fn number(input: &Entity<InputState>, max: usize, cx: &App) -> Option<usize> {
    input
        .read(cx)
        .value()
        .parse()
        .ok()
        .filter(|n| (1..=max).contains(n))
}

fn custom_size([cols, rows]: &[Entity<InputState>; 2], cx: &App) -> Option<Dimensions> {
    Some(Dimensions {
        cols: number(cols, MAX_COLS, cx)?,
        rows: number(rows, MAX_TABLE_ROWS, cx)?,
    })
}

fn count_label(n: usize) -> String {
    if n < 1000 {
        n.to_string()
    } else {
        format!("{},{:03}", n / 1000, n % 1000)
    }
}

fn custom_preview(dimensions: Option<Dimensions>, c: Colors) -> Div {
    let frame = div().relative().w_full().h(px(84.)).flex_none();
    let panel = col()
        .flex_none()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(c.muted);
    let Some(Dimensions { cols, rows }) = dimensions else {
        return panel.child(
            frame
                .debug_selector(|| "word-table-custom-invalid".into())
                .squircle_frame(px(3.), c.bg, c.line)
                .flex()
                .items_center()
                .justify_center()
                .child("Check the dimensions"),
        );
    };

    // Bound the drawing work independently of the dimensions used for insertion.
    let visible_cols = cols.min(24);
    let visible_rows = rows.min(12);
    let partial = visible_cols != cols || visible_rows != rows;
    let blue = FileFormat::Docs.color(c);
    let background =
        c.bg.blend(rgb(0x367ad5).alpha(if c.dark { 0.37 } else { 0.12 }));
    let line = background.blend(blue.alpha(0.52));
    panel
        .child(
            row()
                .justify_between()
                .child(if partial {
                    "Partial view"
                } else {
                    "Table size"
                })
                .child(format!("{cols} × {}", count_label(rows))),
        )
        .child(
            frame
                .debug_selector(move || format!("word-table-custom-preview-{cols}-{rows}"))
                .squircle_frame(px(3.), background, blue)
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let scale = w.scale_factor();
                            let rule = px(1. / scale);
                            let snap = |v: Pixels| (v * scale).round() / scale;
                            let Size { width, height } = bounds.size;
                            for i in 1..visible_cols {
                                let x =
                                    snap(bounds.left() + width * (i as f32 / visible_cols as f32));
                                w.paint_quad(fill(
                                    Bounds::new(point(x, bounds.top()), size(rule, height)),
                                    line,
                                ));
                            }
                            for i in 1..visible_rows {
                                let y =
                                    snap(bounds.top() + height * (i as f32 / visible_rows as f32));
                                w.paint_quad(fill(
                                    Bounds::new(point(bounds.left(), y), size(width, rule)),
                                    line,
                                ));
                            }
                        },
                    )
                    .size_full(),
                ),
        )
}

fn custom_panel<Editor: crate::Host>(
    tab: &WordTab,
    fields: &[Entity<InputState>; 2],
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let size = custom_size(fields, cx);
    let gutter = px(::ui::FIELD_GUTTER);
    let entry = |index: usize, label: &'static str, max| {
        let input = &fields[index];
        let invalid = number(input, max, cx).is_none();
        let limits = format!("1–{}", count_label(max));
        col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .pl(gutter)
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
            .child(
                NumberControl::new(input, label, "")
                    .invalid(invalid)
                    .enabled(enabled)
                    .height(px(32.))
                    .digits_only()
                    .range(1., max as f64, 1.)
                    .fallback(1.)
                    .build()
                    .debug_selector(move || format!("word-table-custom-{}", label.to_lowercase())),
            )
            .child(
                div()
                    .pl(gutter)
                    .text_size(px(11.))
                    .text_color(if invalid { c.danger } else { c.muted })
                    .child(if invalid {
                        format!("Enter {limits}")
                    } else {
                        limits
                    }),
            )
    };
    crate::ui::section_list()
        .text_size(px(13.))
        .child(
            col()
                .px(px(6.))
                .child(
                    div()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Dimensions"),
                )
                .child(
                    row()
                        .mx(-gutter)
                        .items_start()
                        .child(entry(0, "Columns", MAX_COLS))
                        .child(entry(1, "Rows", MAX_TABLE_ROWS)),
                ),
        )
        .child(tab.property_group(
            "word-insert-table-preview",
            "Preview",
            custom_preview(size, c),
            cx,
        ))
}

pub(in crate::word) trait WordTableOps: crate::Host {
    fn word_custom_table_footer(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let Mode::Custom(fields) = &tab.table.mode else {
            return div();
        };
        let enabled = tab.command_enabled("insert.table") && custom_size(fields, cx).is_some();
        row()
            .flex_none()
            .px(px(15.))
            .py(px(10.))
            .gap(px(8.))
            .child(
                action_button(
                    "word-table-cancel",
                    "Cancel",
                    cx.listener(|editor, _, w, cx| {
                        editor.word_escape(w, cx);
                    }),
                )
                .outline()
                .px(px(12.))
                .h(px(32.))
                .child("Cancel"),
            )
            .child(
                action_button(
                    "word-table-insert",
                    "Insert table",
                    cx.listener(|editor, _, w, cx| editor.submit_table(w, cx)),
                )
                .debug_selector(|| "word-table-insert".into())
                .primary()
                .enabled(enabled)
                .flex_1()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .h(px(32.))
                .child("Insert table"),
            )
    }
}
impl<T: crate::Host> WordTableOps for T {}

trait WordTableLocal: crate::Host {
    fn table_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let size = &mut tab.table.size;
        match event.keystroke.key.as_str() {
            "left" => size.cols = (size.cols - 1).max(1),
            "right" => size.cols = (size.cols + 1).min(COLS),
            "up" => size.rows = (size.rows - 1).max(1),
            "down" => size.rows = (size.rows + 1).min(ROWS),
            "enter" | "space" => {
                let selected = *size;
                self.insert_table(selected, w, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn table_action(&mut self, draw: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if draw {
            tab.table.mode = if tab.table.drawing() {
                Mode::Grid
            } else {
                Mode::Draw(DrawCapture::Ready)
            };
            if crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
                tab.inspector = false;
            }
            w.focus(self.focus(), cx);
        } else {
            let fields = [tab.table.size.cols, tab.table.size.rows].map(|n| {
                let input = cx.new(|cx| {
                    InputState::new(w, cx)
                        .default_value(n.to_string())
                        .validate(|text, _| crate::ui::digits_only(text))
                });
                cx.subscribe_in(&input, w, |editor, input, event, w, cx| {
                    if let Some(tab) = editor.word()
                        && let Mode::Custom(fields) = &tab.table.mode
                        && fields.contains(input)
                    {
                        match event {
                            InputEvent::PressEnter { .. } => editor.submit_table(w, cx),
                            InputEvent::Focus => input.update(cx, |i, cx| i.select_all(w, cx)),
                            _ => {}
                        }
                        cx.notify();
                    }
                })
                .detach();
                input
            });
            w.focus(&fields[0].focus_handle(cx), cx);
            tab.table.mode = Mode::Custom(fields);
        }
        cx.notify();
    }

    fn submit_table(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.word()
            && let Mode::Custom(fields) = &tab.table.mode
            && let Some(size) = custom_size(fields, cx)
        {
            self.insert_table(size, w, cx);
        }
    }

    fn insert_table(&mut self, size: Dimensions, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if !tab.command_enabled("insert.table") {
            return;
        }
        tab.table.reset();
        if crate::ui::compact_workspace(f32::from(w.viewport_size().width)) {
            tab.inspector = false;
        }
        self.run_word(
            "insert.table",
            json!({"cols":size.cols,"rows":size.rows}),
            w,
            cx,
        );
    }
}
impl<T: crate::Host> WordTableLocal for T {}

pub trait WordTableExt: crate::Host {
    #[cfg(feature = "test-support")]
    #[expect(
        clippy::unwrap_used,
        clippy::panic,
        reason = "The table test requires custom fields"
    )]
    fn preview_custom_table(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.table_action(false, w, cx);
        let Mode::Custom(fields) = &self.word().unwrap().table.mode else {
            panic!("Expected custom table fields")
        };
        for (field, value) in fields.iter().zip(["12", "5"]) {
            field.update(cx, |input, cx| input.set_value(value, w, cx));
        }
    }
}
impl<T: crate::Host> WordTableExt for T {}

struct Drag {
    page: usize,
    start: Point<f32>,
    end: Point<f32>,
}

impl Drag {
    fn stroke(&self, layout: &skaf_docs::layout::DocLayout) -> Option<table_draw::Stroke> {
        skaf_docs::table_stroke(
            layout,
            self.page,
            self.start.x,
            self.start.y,
            self.end.x,
            self.end.y,
        )
    }
}

impl WordTab {
    #[cfg(feature = "test-support")]
    pub fn preview_table_size(&mut self, cols: usize, rows: usize) {
        self.table.size = Dimensions { cols, rows };
    }

    fn table_point(&self, page: usize, position: Point<Pixels>) -> Point<f32> {
        let p = position - self.bounds.get().origin - self.viewport.stack.sheet(page).origin;
        point(
            f32::from(p.x) / self.viewport.stack.scale,
            f32::from(p.y) / self.viewport.stack.scale,
        )
    }

    pub(super) fn table_overlay<Editor: crate::Host>(
        &self,
        page: usize,
        layout: &skaf_docs::layout::DocLayout,
        cx: &Context<Editor>,
    ) -> Stateful<Div> {
        let stroke = match &self.table.mode {
            Mode::Draw(DrawCapture::Dragging(drag)) if drag.page == page => drag.stroke(layout),
            _ => None,
        };
        div()
            .id(("word-table-canvas", page))
            .absolute()
            .inset_0()
            .cursor(CursorStyle::Arrow)
            .when_some(stroke, |s, stroke| {
                s.child(
                    self.fields
                        .border_pen
                        .preview(stroke, self.viewport.stack.scale),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let start = tab.table_point(page, event.position);
                    tab.table.mode = Mode::Draw(DrawCapture::Dragging(Drag {
                        page,
                        start,
                        end: start,
                    }));
                    w.prevent_default();
                    w.focus(editor.focus(), cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |editor, event: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                let end = tab.table_point(page, event.position);
                if let Mode::Draw(DrawCapture::Dragging(drag)) = &mut tab.table.mode
                    && drag.page == page
                {
                    drag.end = end;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseUpEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    if let Mode::Draw(active) = &mut tab.table.mode
                        && let Some(mut drag) = active.finish()
                        && drag.page == page
                    {
                        cx.notify();
                        drag.end = tab.table_point(page, event.position);
                        if drag.stroke(&tab.session.layout()).is_some() {
                            let mut params = tab.border_params();
                            params["page"] = json!(page);
                            params["x0"] = json!(drag.start.x);
                            params["y0"] = json!(drag.start.y);
                            params["x1"] = json!(drag.end.x);
                            params["y1"] = json!(drag.end.y);
                            editor.run_word("table.draw", params, w, cx);
                        }
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut()
                        && let Mode::Draw(DrawCapture::Dragging(drag)) = &tab.table.mode
                        && drag.page == page
                    {
                        tab.table.mode = Mode::Draw(DrawCapture::Ready);
                        cx.notify();
                    }
                }),
            )
    }
}
