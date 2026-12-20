//! Table size picker and page drawing share the active document's insertion commands.
use super::*;
use serde_json::json;
use skaf_docs::{MAX_TABLE_ROWS, doc::table::MAX_COLS, table_draw};
use ui::{action_button, field, input_height, numeric_input};

mod controls;
mod movement;
pub(super) use controls::BAR_HEIGHT;
pub(super) use movement::{RulerColumn, track};

const COLS: usize = 10;
const ROWS: usize = 8;

#[derive(Clone, Copy, PartialEq)]
struct Dimensions {
    cols: usize,
    rows: usize,
}

const FIRST: Dimensions = Dimensions { cols: 1, rows: 1 };

enum Mode {
    Grid,
    Custom([Entity<InputState>; 2]),
    Draw(Option<Drag>),
    Pen(controls::Pen, Option<(usize, Point<f32>)>),
}

pub(super) struct Picker {
    pub(super) focus: FocusHandle,
    size: Dimensions,
    mode: Mode,
    pub(super) layout: bool,
    transform: Option<movement::Transform>,
}

impl Picker {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            size: FIRST,
            mode: Mode::Grid,
            layout: false,
            transform: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.transform = None;
        self.mode = Mode::Grid;
        self.size = FIRST;
    }

    pub(super) fn cancel(&mut self) -> bool {
        if self.transform.take().is_some() {
            return true;
        }
        if matches!(self.mode, Mode::Grid) {
            return false;
        }
        self.reset();
        true
    }

    pub(super) fn drawing(&self) -> bool {
        matches!(self.mode, Mode::Draw(_))
    }

    pub(super) fn panel(
        &self,
        tab: &WordTab,
        width: f32,
        c: Colors,
        w: &Window,
        cx: &Context<Editor>,
    ) -> Div {
        let enabled = tab.command_enabled("insert.table");
        if let Mode::Custom(fields) = &self.mode {
            return custom_panel(fields, enabled, c, cx);
        }
        // The inspector already reserves 9 px per side. Include half the 4 px
        // gap in each target so moving between squares never loses the preview.
        let pitch = ((width - 28.) / COLS as f32).floor().min(22.);
        let inset = (width - 19. - pitch * COLS as f32) / 2.;
        let blue = FileFormat::Docs.color(c);
        let Dimensions { cols, rows } = self.size;
        let grid = col()
            .id("word-table-grid")
            .debug_selector(|| "word-table-grid".into())
            .role(Role::Button)
            .aria_label(format!("Insert table, {cols} columns, {rows} rows"))
            .flex_none()
            .when(enabled, |s| {
                s.track_focus(&self.focus)
                    .cursor_pointer()
                    .on_key_down(cx.listener(Editor::table_key))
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
                        .p(px(2.))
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
                        .child(
                            div()
                                .size_full()
                                .border_1()
                                .border_color(c.muted)
                                .when(selected, |s| s.border_color(blue).bg(blue.alpha(0.1)))
                                .when(
                                    self.size == size
                                        && self.focus.is_focused(w)
                                        && w.last_input_was_keyboard(),
                                    |s| s.border_2(),
                                ),
                        )
                }))
            }));
        let action = |id: &'static str, label, draw| {
            let glyph = div()
                .relative()
                .size(px(16.))
                .child(icon("table", 16.))
                .when(draw, |s| {
                    s.child(
                        div()
                            .absolute()
                            .right(px(-2.))
                            .top(px(-2.))
                            .bg(if self.drawing() { c.tint } else { c.bg })
                            .child(icon("pencil", 12.).text_color(blue)),
                    )
                });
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
            .justify_start()
            .w_full()
            .h(px(32.))
            .px(px(inset + 2.))
            .gap(px(8.))
            .child(glyph)
            .child(label)
        };
        col()
            .flex_none()
            .text_size(px(13.))
            .child(
                col()
                    .mx(px(inset))
                    .child(
                        div()
                            .debug_selector(move || format!("word-table-size-{cols}-{rows}"))
                            .pl(px(2.))
                            .pb(px(8.))
                            .child(format!("{cols}x{rows} Table")),
                    )
                    .child(grid)
                    .child(div().mx(px(2.)).mt(px(10.)).mb(px(4.)).h(px(1.)).bg(c.line)),
            )
            .child(action("word-table-custom", "Insert Table…", false))
            .child(action("word-table-draw", "Draw Table", true))
            .when(self.drawing(), |s| {
                s.child(
                    div()
                        .p(px(8.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(
                            "Drag to draw a table. Draw a line to split cells. Press Esc to stop.",
                        ),
                )
            })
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

fn custom_panel(
    fields: &[Entity<InputState>; 2],
    enabled: bool,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let size = custom_size(fields, cx);
    let entry = |index: usize, label: &'static str, max| {
        let input = &fields[index];
        let invalid = number(input, max, cx).is_none();
        col()
            .child(
                div()
                    .pl(px(6.))
                    .text_color(if invalid { c.danger } else { c.fg })
                    .child(format!("{label} (1–{max})")),
            )
            .child(field(input, invalid, |i| {
                input_height(numeric_input(i.aria_label(label)), px(32.))
            }))
    };
    col()
        .flex_none()
        .gap(px(6.))
        .text_size(px(13.))
        .child(entry(0, "Columns", MAX_COLS))
        .child(entry(1, "Rows", MAX_TABLE_ROWS))
        .child(
            row()
                .px(px(6.))
                .gap(px(6.))
                .justify_end()
                .child(
                    action_button(
                        "word-table-cancel",
                        "Cancel",
                        cx.listener(|editor, _, w, cx| {
                            editor.word_escape(w, cx);
                        }),
                    )
                    .outline()
                    .px(px(10.))
                    .h(px(32.))
                    .child("Cancel"),
                )
                .child(
                    action_button(
                        "word-table-insert",
                        "Insert table",
                        cx.listener(|editor, _, w, cx| {
                            editor.submit_table(w, cx);
                        }),
                    )
                    .debug_selector(|| "word-table-insert".into())
                    .primary()
                    .enabled(enabled && size.is_some())
                    .px(px(10.))
                    .h(px(32.))
                    .child("Insert"),
                ),
        )
}

impl Editor {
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
                Mode::Draw(None)
            };
            if ui::compact_workspace(f32::from(w.viewport_size().width)) {
                tab.inspector = false;
            }
            w.focus(&self.focus, cx);
        } else {
            let fields = [tab.table.size.cols, tab.table.size.rows].map(|n| {
                let input = cx.new(|cx| {
                    InputState::new(w, cx)
                        .default_value(n.to_string())
                        .validate(|text, _| ui::digits_only(text))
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
        if ui::compact_workspace(f32::from(w.viewport_size().width)) {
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

struct Drag {
    page: usize,
    start: Point<f32>,
    end: Point<f32>,
}

impl Drag {
    fn stroke(&self, layout: &skaf_docs::layout::DocLayout) -> Option<table_draw::Stroke> {
        table_draw::stroke(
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
    fn table_point(&self, page: usize, position: Point<Pixels>) -> Point<f32> {
        let p = position - self.bounds.get().origin - self.stack.sheet(page).origin;
        point(
            f32::from(p.x) / self.stack.scale,
            f32::from(p.y) / self.stack.scale,
        )
    }

    pub(super) fn table_overlay(
        &self,
        page: usize,
        layout: &skaf_docs::layout::DocLayout,
        cx: &Context<Editor>,
    ) -> Stateful<Div> {
        let stroke = match &self.table.mode {
            Mode::Draw(Some(drag)) if drag.page == page => drag.stroke(layout),
            _ => None,
        };
        div()
            .id(("word-table-canvas", page))
            .absolute()
            .inset_0()
            .cursor(CursorStyle::Crosshair)
            .when_some(stroke, |s, stroke| {
                use table_draw::Stroke::*;
                let (x, y, width, height) = match stroke {
                    Rect(r) => (r.x, r.y, r.w, r.h),
                    Vertical { x, y0, y1 } => (x, y0, 0., y1 - y0),
                    Horizontal { y, x0, x1 } => (x0, y, x1 - x0, 0.),
                };
                let scale = self.stack.scale;
                s.child(
                    div()
                        .absolute()
                        .debug_selector(|| "word-table-preview".into())
                        .left(px(x * scale))
                        .top(px(y * scale))
                        .w(px((width * scale).max(2.)))
                        .h(px((height * scale).max(2.)))
                        .border_1()
                        .border_color(rgb(0x2563ce))
                        .bg(rgba(0x2563ce18)),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let start = tab.table_point(page, event.position);
                    tab.table.mode = Mode::Draw(Some(Drag {
                        page,
                        start,
                        end: start,
                    }));
                    w.prevent_default();
                    w.focus(&editor.focus, cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |editor, event: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                let end = tab.table_point(page, event.position);
                if let Mode::Draw(Some(drag)) = &mut tab.table.mode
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
                        && let Some(mut drag) = active.take()
                        && drag.page == page
                    {
                        cx.notify();
                        drag.end = tab.table_point(page, event.position);
                        if drag.stroke(&tab.session.layout()).is_some() {
                            editor.run_word(
                                "table.draw",
                                json!({
                                    "page":page, "x0":drag.start.x, "y0":drag.start.y,
                                    "x1":drag.end.x, "y1":drag.end.y
                                }),
                                w,
                                cx,
                            );
                        }
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(tab) = editor.word_mut()
                        && let Mode::Draw(Some(drag)) = &tab.table.mode
                        && drag.page == page
                    {
                        tab.table.mode = Mode::Draw(None);
                        cx.notify();
                    }
                }),
            )
    }
}
