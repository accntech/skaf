//! Selection-specific controls stay available with the properties panel closed.
use super::*;
use crate::cursor::TableTool;
use crate::ui::flyout;
use gpui_component::Side;
use skaf_docs::layout::{DocLayout, Placed};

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

    fn segment(
        self,
        layout: &DocLayout,
        page: usize,
        p: Point<f32>,
        horizontal: Option<bool>,
    ) -> Option<BorderSegment> {
        match self {
            Self::Paint => {
                skaf_docs::table_border_segment_on_axis(layout, page, p.x, p.y, horizontal)
            }
            Self::Erase => {
                table_draw::erase_target(layout, page, p.x, p.y).map(|hit| [hit.from, hit.to])
            }
        }
    }
}

type BorderSegment = [(f32, f32); 2];

#[derive(Default)]
pub(super) struct PenState {
    hover: Option<(usize, Point<f32>)>,
    contact: PenContact,
}

#[derive(Default)]
enum PenContact {
    #[default]
    Ready,
    Drawing(BorderStroke),
}

impl PenContact {
    fn stroke(&self) -> Option<&BorderStroke> {
        match self {
            Self::Ready => None,
            Self::Drawing(stroke) => Some(stroke),
        }
    }

    fn finish(&mut self) -> Option<BorderStroke> {
        match std::mem::take(self) {
            Self::Ready => None,
            Self::Drawing(stroke) => Some(stroke),
        }
    }
}

#[derive(Clone, Copy)]
enum StrokeAxis {
    Undecided,
    Horizontal,
    Vertical,
}

impl StrokeAxis {
    fn horizontal(self) -> Option<bool> {
        match self {
            Self::Undecided => None,
            Self::Horizontal => Some(true),
            Self::Vertical => Some(false),
        }
    }
}

struct BorderStroke {
    revision: u64,
    last: (usize, Point<f32>),
    axis: StrokeAxis,
    edges: BTreeMap<usize, Vec<(Point<f32>, BorderSegment)>>,
}

impl BorderStroke {
    fn new(revision: u64, page: usize, start: Point<f32>) -> Self {
        Self {
            revision,
            last: (page, start),
            axis: StrokeAxis::Undecided,
            edges: BTreeMap::new(),
        }
    }

    fn extend(
        &mut self,
        pen: Pen,
        layout: &DocLayout,
        page: usize,
        end: Point<f32>,
        release: bool,
    ) {
        let (previous_page, previous) = self.last;
        let start = if page == previous_page { previous } else { end };
        let delta = end - start;
        let dx = delta.x.abs();
        let dy = delta.y.abs();
        let distance = dx.max(dy);
        if pen == Pen::Paint {
            if distance >= 2. {
                // Keep the previous axis through diagonal jitter, but follow a clear turn.
                self.axis = if dx >= dy * 1.5 {
                    StrokeAxis::Horizontal
                } else if dy >= dx * 1.5 {
                    StrokeAxis::Vertical
                } else {
                    match self.axis {
                        StrokeAxis::Undecided if dx >= dy => StrokeAxis::Horizontal,
                        StrokeAxis::Undecided => StrokeAxis::Vertical,
                        axis => axis,
                    }
                };
            } else if !release {
                if previous_page != page {
                    self.last = (page, end);
                }
                return;
            }
        }
        self.last = (page, end);
        let delta = if pen == Pen::Paint && matches!(self.axis, StrokeAxis::Undecided) {
            // A click with slight pointer movement still paints just the pressed edge.
            point(0., 0.)
        } else {
            delta
        };
        // Sample between events so a fast drag still catches intervening edges.
        let steps = (distance / 2.).ceil().max(1.) as usize;
        let edges = self.edges.entry(page).or_default();
        for step in 0..=steps {
            let p = start + delta * (step as f32 / steps as f32);
            if let Some(segment) = pen.segment(layout, page, p, self.axis.horizontal())
                && !edges.iter().any(|(_, edge)| *edge == segment)
            {
                edges.push((p, segment));
            }
        }
    }
}

pub(super) fn track_stroke<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::finish_border_stroke))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::finish_border_stroke))
}

trait WordTableControlsExt: crate::Host {
    fn finish_border_stroke(
        &mut self,
        event: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        let Mode::Pen(pen, state) = &mut tab.table.mode else {
            return;
        };
        let pen = *pen;
        let Some(mut stroke) = state.contact.finish() else {
            return;
        };
        state.hover = None;
        cx.notify();
        if stroke.revision != tab.session.rev() || !tab.command_enabled(pen.command()) {
            return;
        }
        if tab.viewport.scroll.bounds().contains(&event.position) {
            let local = event.position - tab.bounds.get().origin;
            if let Some(page) = tab
                .viewport
                .stack
                .visible()
                .find(|&page| tab.viewport.stack.sheet(page).contains(&local))
            {
                let end = tab.table_point(page, event.position);
                stroke.extend(pen, &tab.session.layout(), page, end, true);
            }
        }
        let points: Vec<_> = stroke
            .edges
            .into_iter()
            .flat_map(|(page, edges)| {
                edges.into_iter().map(move |(p, [(x0, _), (x1, _)])| {
                    (page, p.x, p.y, (pen == Pen::Paint).then_some(x0 != x1))
                })
            })
            .collect();
        if !points.is_empty() {
            let mut params = tab.border_params();
            params["points"] = json!(points);
            self.run_word(pen.command(), params, w, cx);
        }
    }
}
impl<T: crate::Host> WordTableControlsExt for T {}

impl Picker {
    pub(in crate::word) fn tabs<Editor: crate::Host>(
        &self,
        document: usize,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Stateful<Div> {
        let triggers = [
            (false, "word-table-appearance-tab", "Appearance"),
            (true, "word-table-layout-tab", "Layout"),
        ]
        .map(|(layout, id, label)| {
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    if let Some(tab) = editor.word_mut() {
                        tab.table.layout = layout;
                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                        w.focus(editor.focus(), cx);
                        cx.notify();
                    }
                }),
            )
            .child(label)
        });
        ::ui::tabs::segmented(
            ("word-table-properties-tabs", document),
            "Table Format",
            usize::from(self.layout),
            triggers,
            c,
            w,
            cx,
        )
        .mx(px(14.))
        .mb(px(6.))
    }
}

impl WordTab {
    pub fn table_tool(&self) -> Option<TableTool> {
        if self.crop_active() {
            return None;
        }
        match self.table.mode {
            Mode::Draw(_) => Some(TableTool::Draw),
            Mode::Pen(Pen::Erase, _) => Some(TableTool::Erase),
            Mode::Pen(Pen::Paint, _) => Some(TableTool::Paint),
            Mode::Grid | Mode::Custom(_) => None,
        }
    }

    fn focused_table_size(&self) -> Option<Dimensions> {
        if self.panel == DocsPanel::Picture {
            return None;
        }
        let focus = &self.session.sel.drag.end;
        let (path, ..) = focus.path.cell()?;
        let table = self.session.doc.table(focus.story, &path)?;
        Some(Dimensions {
            cols: table.cols(),
            rows: table.rows.len(),
        })
    }

    fn toggle_table_tool(&mut self, tool: TableTool, compact: bool) {
        let mode = match tool {
            TableTool::Draw => Mode::Draw(DrawCapture::Ready),
            TableTool::Erase => Mode::Pen(Pen::Erase, PenState::default()),
            TableTool::Paint => Mode::Pen(Pen::Paint, PenState::default()),
            TableTool::FormatPainter => return,
        };
        let selected = self.table_tool() == Some(tool);
        self.table.reset();
        if !selected {
            self.table.mode = mode;
            if compact {
                self.inspector = false;
            }
        }
    }

    pub(in crate::word) fn table_tools<Editor: crate::Host>(
        &self,
        target: toolbar::MenuTarget<Editor>,
    ) -> Option<flyout::Picker> {
        let Dimensions { cols, rows } = self.focused_table_size()?;
        let active = self.table_tool();
        let properties = self.inspector && self.panel == DocsPanel::TableFormat;
        let gridlines = self.session.view.table_gridlines;
        let tools = [
            ("Draw", TableTool::Draw, "table.draw"),
            ("Eraser", TableTool::Erase, "table.eraser"),
            ("Border painter", TableTool::Paint, "table.paintBorder"),
        ]
        .map(|(label, tool, command)| (label, tool, command, self.command_enabled(command)));

        Some(flyout::Picker {
            id: "word-table-tools",
            trigger: flyout::Trigger::Tool {
                title: "Table tools",
                tip: format!("Table tools · {cols} × {rows}"),
                action: None,
                style: Box::new(move |button| {
                    button
                        .size(px(32.))
                        .selected(active.is_some() || properties)
                        .child(icon(
                            active.map_or("table", TableTool::icon),
                            ::ui::TOOL_ICON_SIZE,
                        ))
                }),
            },
            menu: Box::new(move |menu, state, _, _| {
                let item = |label: &'static str, symbol: &'static str, apply: flyout::Action| {
                    flyout::item(
                        state,
                        label,
                        move || row().gap(px(8.)).child(icon(symbol, 16.)).child(label),
                        apply,
                    )
                };
                let run = |command| -> flyout::Action {
                    Box::new(target.apply(move |editor, w, cx| {
                        if editor
                            .word()
                            .is_some_and(|tab| tab.focused_table_size().is_some())
                        {
                            editor.dispatch(Command::Word(Action::Run(command)), w, cx);
                        }
                    }))
                };
                let mut menu = menu
                    .accessibility_label("Table tools")
                    .check_side(Side::Right)
                    .min_w(px(210.))
                    .label(format!("Table  {cols} × {rows}"))
                    .item(item(
                        "Select table",
                        "square-mouse-pointer",
                        run("table.selectTable"),
                    ))
                    .item(
                        item("View gridlines", "grid-3x3", run("table.viewGridlines"))
                            .checked(gridlines),
                    )
                    .separator();
                for (label, tool, command, enabled) in tools {
                    let choose = target.apply(move |editor, w, cx| {
                        let Some(tab) = editor.word_mut() else { return };
                        if tab.focused_table_size().is_none() || !tab.command_enabled(command) {
                            return;
                        }
                        tab.toggle_table_tool(
                            tool,
                            crate::ui::compact_workspace(f32::from(w.viewport_size().width)),
                        );
                        w.focus(editor.focus(), cx);
                        cx.notify();
                    });
                    menu = menu.item(
                        item(label, tool.icon(), Box::new(choose))
                            .checked(active == Some(tool))
                            .disabled(!enabled),
                    );
                }
                let toggle = target.apply(|editor, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    if tab.focused_table_size().is_none() {
                        return;
                    }
                    if tab.inspector && tab.panel == DocsPanel::TableFormat {
                        tab.inspector = false;
                    } else {
                        tab.show_table_panel(crate::ui::compact_workspace(f32::from(
                            w.viewport_size().width,
                        )));
                    }
                    w.focus(editor.focus(), cx);
                    cx.notify();
                });
                menu.separator()
                    .item(item("Table Format", "settings-2", Box::new(toggle)).checked(properties))
            }),
        })
    }

    pub(in crate::word) fn table_pen_overlay<Editor: crate::Host>(
        &self,
        page: usize,
        layout: &DocLayout,
        cx: &Context<Editor>,
    ) -> Div {
        let Mode::Pen(pen, state) = &self.table.mode else {
            return div();
        };
        let pen = *pen;
        let touched = state
            .contact
            .stroke()
            .and_then(|stroke| stroke.edges.get(&page));
        let segment = state
            .hover
            .filter(|(i, _)| *i == page)
            .filter(|_| {
                state
                    .contact
                    .stroke()
                    .is_none_or(|stroke| matches!(stroke.axis, StrokeAxis::Undecided))
            })
            .and_then(|(_, p)| pen.segment(layout, page, p, None));
        let scale = self.viewport.stack.scale;
        let preview = |segment @ [(x0, y0), (x1, y1)]: BorderSegment| match pen {
            Pen::Paint => self.fields.border_pen.border_preview(segment, scale),
            Pen::Erase => div()
                .absolute()
                .left(px(x0 * scale - 1.))
                .top(px(y0 * scale - 1.))
                .w(px(((x1 - x0) * scale).max(2.)))
                .h(px(((y1 - y0) * scale).max(2.)))
                .bg(rgb(0xd73337)),
        };
        div()
            .absolute()
            .inset_0()
            .cursor(CursorStyle::Arrow)
            .children(touched.into_iter().flatten().map(|(_, segment)| {
                preview(*segment).debug_selector(|| "word-table-stroke-edge".into())
            }))
            .when_some(
                segment.filter(|segment| {
                    !touched.is_some_and(|edges| edges.iter().any(|(_, edge)| edge == segment))
                }),
                |s, segment| {
                    s.child(preview(segment).debug_selector(|| "word-table-pen-preview".into()))
                },
            )
            .on_mouse_move(cx.listener(move |editor, e: &MouseMoveEvent, _, cx| {
                let Some(tab) = editor.word_mut() else { return };
                let p = tab.table_point(page, e.position);
                if let Mode::Pen(pen, state) = &mut tab.table.mode {
                    state.hover = Some((page, p));
                    if let PenContact::Drawing(stroke) = &mut state.contact {
                        if e.pressed_button == Some(MouseButton::Left)
                            && stroke.revision == tab.session.rev()
                        {
                            stroke.extend(*pen, &tab.session.layout(), page, p, false);
                        } else {
                            state.contact = PenContact::Ready;
                        }
                    }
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
                    if !tab.command_enabled(pen.command()) {
                        return;
                    }
                    if let Mode::Pen(current, state) = &mut tab.table.mode
                        && *current == pen
                    {
                        let mut stroke = BorderStroke::new(tab.session.rev(), page, p);
                        if pen == Pen::Erase {
                            stroke.extend(pen, &tab.session.layout(), page, p, false);
                        }
                        state.hover = Some((page, p));
                        state.contact = PenContact::Drawing(stroke);
                        w.focus(editor.focus(), cx);
                        cx.notify();
                    }
                }),
            )
    }

    pub(in crate::word) fn gridlines(&self, page: &skaf_docs::layout::Page) -> Option<Div> {
        if !self.session.view.table_gridlines {
            return None;
        }
        let screen = |value| px(value * self.viewport.stack.scale);
        let mut edges = Vec::new();
        for item in page.items.iter().chain(&page.header).chain(&page.footer) {
            let Placed::Cell {
                rect,
                covered: false,
                ..
            } = item
            else {
                continue;
            };
            let (left, right) = (screen(rect.x), screen(rect.x + rect.w));
            let (top, bottom) = (screen(rect.y), screen(rect.y + rect.h));
            edges.extend([
                (false, top, left, right),
                (false, bottom, left, right),
                (true, left, top, bottom),
                (true, right, top, bottom),
            ]);
        }
        if edges.is_empty() {
            return None;
        }
        // Join shared edges so dashes continue across cells without doubling the stroke.
        edges.sort_unstable();
        edges.dedup_by(
            |(axis, fixed, start, end), (prev_axis, prev_fixed, _, prev_end)| {
                if axis == prev_axis && fixed == prev_fixed && start <= prev_end {
                    *prev_end = (*prev_end).max(*end);
                    true
                } else {
                    false
                }
            },
        );
        Some(
            div()
                .absolute()
                .inset_0()
                .debug_selector(|| "word-table-gridline".into())
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let mut path =
                                PathBuilder::stroke(px(0.5)).dash_array(&[px(6.), px(3.)]);
                            for (vertical, fixed, start, end) in edges {
                                let at = |along| {
                                    bounds.origin
                                        + if vertical {
                                            point(fixed, along)
                                        } else {
                                            point(along, fixed)
                                        }
                                };
                                path.move_to(at(start));
                                path.line_to(at(end));
                            }
                            if let Ok(path) = path.build() {
                                w.paint_path(path, rgba(0x80808099));
                            }
                        },
                    )
                    .size_full(),
                ),
        )
    }
}

#[cfg(feature = "test-support")]
impl WordTab {
    pub fn preview_table_layout(&mut self) {
        self.table.layout = true;
    }
}
