//! Selection-specific controls stay available with the properties panel closed.
use super::*;
use skaf_docs::layout::{DocLayout, Placed};

pub(in crate::word) const BAR_HEIGHT: f32 = 40.;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pen {
    Paint,
    Erase,
}

impl Pen {
    fn command(self) -> &'static str {
        match self {
            Self::Paint => "table.paintBorder",
            Self::Erase => "table.eraser",
        }
    }

    fn segment(self, layout: &DocLayout, page: usize, p: Point<f32>) -> Option<[(f32, f32); 2]> {
        match self {
            Self::Paint => skaf_docs::table_border_segment(layout, page, p.x, p.y),
            Self::Erase => {
                table_draw::erase_target(layout, page, p.x, p.y).map(|hit| [hit.from, hit.to])
            }
        }
    }
}

impl Picker {
    pub(in crate::word) fn tabs(&self, c: Colors, cx: &Context<Editor>) -> Div {
        row()
            .flex_none()
            .px(px(10.))
            .border_b_1()
            .border_color(c.line)
            .children(
                [
                    (false, "word-table-appearance-tab", "Appearance"),
                    (true, "word-table-layout-tab", "Layout"),
                ]
                .map(|(layout, id, label)| {
                    let active = layout == self.layout;
                    div()
                        .border_b_2()
                        .border_color(if active { c.fg } else { rgba(0) })
                        .child(
                            action_button(
                                id,
                                label,
                                cx.listener(move |editor, _, w, cx| {
                                    if let Some(tab) = editor.word_mut() {
                                        tab.table.layout = layout;
                                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                                        w.focus(&editor.focus, cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .debug_selector(move || id.into())
                            .h(px(32.))
                            .px(px(10.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if active { c.fg } else { c.muted })
                            .child(label),
                        )
                }),
            )
    }

    pub(in crate::word) fn has_pen(&self) -> bool {
        matches!(self.mode, Mode::Pen(..))
    }
}

impl WordTab {
    pub(in crate::word) fn table_bar(
        &self,
        width: f32,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Option<Div> {
        let focus = &self.session.sel.focus;
        let (path, ..) = focus.path.cell()?;
        let table = self.session.doc.table(focus.story, &path)?;
        if self.panel == DocsPanel::Picture {
            return None;
        }
        let wide = width >= 590.;
        let tool = |id: &'static str,
                    label: &'static str,
                    symbol,
                    command: &'static str,
                    active: bool,
                    pen: Option<Pen>| {
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    if !tab.command_enabled(command) {
                        return;
                    }
                    tab.table.reset();
                    if !active {
                        tab.table.mode = match pen {
                            Some(pen) => Mode::Pen(pen, None),
                            None => Mode::Draw(None),
                        };
                        if ui::compact_workspace(f32::from(w.viewport_size().width)) {
                            tab.inspector = false;
                        }
                    }
                    w.focus(&editor.focus, cx);
                    cx.notify();
                }),
            )
            .debug_selector(move || id.into())
            .selected(active)
            .enabled(self.command_enabled(command))
            .tip(label)
            .h(px(30.))
            .px(px(7.))
            .gap(px(5.))
            .child(icon(symbol, 16.))
            .when(wide, |s| s.child(label))
        };
        let bar = row()
            .debug_selector(|| "word-table-controls".into())
            .h(px(BAR_HEIGHT))
            .flex_none()
            .px(px(8.))
            .gap(px(3.))
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .text_color(c.fg)
            .text_size(px(12.))
            .when(width >= 375., |s| {
                s.child(
                    div()
                        .px(px(5.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("Table  {} × {}", table.cols(), table.rows.len())),
                )
                .child(ui::rule(c))
            })
            .child(ui::btn(
                "word-table-select-all",
                "square-mouse-pointer",
                "Select table",
                Command::Word(Action::Run("table.selectTable")),
                cx,
            ))
            .child(
                ui::btn(
                    "word-table-gridlines",
                    "grid-3x3",
                    "View gridlines",
                    Command::Word(Action::Run("table.viewGridlines")),
                    cx,
                )
                .debug_selector(|| "word-table-gridlines".into())
                .selected(self.session.view.table_gridlines),
            )
            .child(ui::rule(c))
            .child(tool(
                "word-table-pen",
                "Draw",
                "pencil",
                "table.draw",
                self.table.drawing(),
                None,
            ))
            .child(tool(
                "word-table-erase",
                "Eraser",
                "eraser",
                "table.eraser",
                matches!(self.table.mode, Mode::Pen(Pen::Erase, _)),
                Some(Pen::Erase),
            ))
            .child(tool(
                "word-table-paint",
                "Border painter",
                "highlighter",
                "table.paintBorder",
                matches!(self.table.mode, Mode::Pen(Pen::Paint, _)),
                Some(Pen::Paint),
            ))
            .child(ui::spacer())
            .child(
                action_button(
                    "word-table-properties",
                    "Table properties",
                    cx.listener(|editor, _, w, cx| {
                        if let Some(tab) = editor.word_mut() {
                            if tab.inspector && tab.panel == DocsPanel::TableFormat {
                                tab.inspector = false;
                            } else {
                                tab.show_table_panel(ui::compact_workspace(f32::from(
                                    w.viewport_size().width,
                                )));
                            }
                            w.focus(&editor.focus, cx);
                            cx.notify();
                        }
                    }),
                )
                .debug_selector(|| "word-table-properties".into())
                .tip("Table properties")
                .selected(self.inspector && self.panel == DocsPanel::TableFormat)
                .h(px(30.))
                .px(px(7.))
                .gap(px(5.))
                .child(icon("settings-2", 16.))
                .when(width >= 465., |s| s.child("Properties")),
            );
        Some(bar)
    }

    pub(in crate::word) fn table_pen_overlay(
        &self,
        page: usize,
        layout: &DocLayout,
        cx: &Context<Editor>,
    ) -> Div {
        let Mode::Pen(pen, hover) = self.table.mode else {
            return div();
        };
        let segment = hover
            .filter(|(i, _)| *i == page)
            .and_then(|(_, p)| pen.segment(layout, page, p));
        let scale = self.stack.scale;
        div()
            .absolute()
            .inset_0()
            .cursor(CursorStyle::Crosshair)
            .when_some(segment, |s, [(x0, y0), (x1, y1)]| {
                s.child(
                    div()
                        .debug_selector(|| "word-table-pen-preview".into())
                        .absolute()
                        .left(px(x0 * scale - 1.))
                        .top(px(y0 * scale - 1.))
                        .w(px(((x1 - x0) * scale).max(2.)))
                        .h(px(((y1 - y0) * scale).max(2.)))
                        .bg(if pen == Pen::Erase {
                            rgb(0xd73337)
                        } else {
                            rgb(0x2563ce)
                        }),
                )
            })
            .on_mouse_move(cx.listener(move |editor, e: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                let p = tab.table_point(page, e.position);
                if let Mode::Pen(_, hover) = &mut tab.table.mode {
                    *hover = Some((page, p));
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, e: &MouseDownEvent, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation();
                    let Some(tab) = editor.word_mut() else { return };
                    let p = tab.table_point(page, e.position);
                    if !tab.command_enabled(pen.command())
                        || pen.segment(&tab.session.layout(), page, p).is_none()
                    {
                        return;
                    }
                    let mut params = tab.border_params();
                    params["page"] = json!(page);
                    params["x"] = json!(p.x);
                    params["y"] = json!(p.y);
                    editor.run_word(pen.command(), params, w, cx);
                }),
            )
    }

    pub(in crate::word) fn gridlines(&self, page: &skaf_docs::layout::Page) -> Vec<Div> {
        if !self.session.view.table_gridlines {
            return Vec::new();
        }
        let scale = self.stack.scale;
        page.items
            .iter()
            .chain(&page.header)
            .chain(&page.footer)
            .filter_map(|item| {
                let Placed::Cell {
                    rect,
                    covered: false,
                    ..
                } = item
                else {
                    return None;
                };
                Some(
                    div()
                        .absolute()
                        .debug_selector(|| "word-table-gridline".into())
                        .left(px(rect.x * scale))
                        .top(px(rect.y * scale))
                        .w(px(rect.w * scale))
                        .h(px(rect.h * scale))
                        .border_1()
                        .border_color(rgba(0x64748b55)),
                )
            })
            .collect()
    }
}

#[cfg(test)]
impl WordTab {
    pub(crate) fn preview_table_layout(&mut self) {
        self.table.layout = true;
    }
}
