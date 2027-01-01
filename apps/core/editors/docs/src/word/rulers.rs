//! Scales and handles for editing a Word page's margins, indents, tab stops and table columns.
pub(crate) mod cells;
pub(crate) mod tabs;

use super::*;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use serde_json::json;
use skaf_docs::{
    Selection,
    doc::{
        Pos, SectionProps, StoryRef,
        props::{NumRef, TabAlign, TabStop},
        resolve::ResolvedPara,
    },
    layout::{DocLayout, Page},
};

pub(super) use crate::viewport::RULER_GUTTER as GUTTER;
const BASELINE: f32 = 21.;
// Reserve space only through the baseline. The lower grip and default
// tab marks float over the scrollable page with no backing strip.
pub(super) const TOP: f32 = BASELINE + 1.;
const GRIP_HEIGHT: f32 = 7.;
const RULER_GROUP: &str = "docs-ruler";
const INCH: f32 = 72.;
const MIN_TEXT_ROOM: f32 = 36.;

fn snap_step(unit: f32) -> f32 {
    if unit == INCH {
        INCH / 16.
    } else if unit > 12. {
        unit / 10.
    } else {
        unit
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    Left,
    Right,
    Top,
    Bottom,
    CellLeft,
    CellRight,
    FirstIndent,
    LeftIndent,
    RightIndent,
    FirstIndentRtl,
    Hanging { first_at: f32, rtl: bool },
    Tab { stop: TabStop, new: bool, rtl: bool },
}

impl Handle {
    fn horizontal(self) -> bool {
        !matches!(self, Self::Top | Self::Bottom)
    }

    fn margin(self) -> bool {
        matches!(self, Self::Left | Self::Right | Self::Top | Self::Bottom)
    }

    fn cell_margin(self) -> bool {
        matches!(self, Self::CellLeft | Self::CellRight)
    }

    fn selector(self) -> &'static str {
        match self {
            Self::CellLeft => "word-cell-margin-left",
            Self::CellRight => "word-cell-margin-right",
            Self::Left => "word-margin-left",
            Self::Right => "word-margin-right",
            Self::Top => "word-margin-top",
            Self::Bottom => "word-margin-bottom",
            Self::FirstIndent | Self::FirstIndentRtl => "word-indent-first",
            Self::LeftIndent => "word-indent-left",
            Self::RightIndent => "word-indent-right",
            Self::Hanging { .. } => "word-indent-hanging",
            Self::Tab { .. } => "word-tab-stop",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::CellLeft => "Left cell margin",
            Self::CellRight => "Right cell margin",
            Self::Left => "Left margin",
            Self::Right => "Right margin",
            Self::Top => "Top margin",
            Self::Bottom => "Bottom margin",
            Self::FirstIndent | Self::FirstIndentRtl => "First-line indent",
            Self::LeftIndent => "Left indent",
            Self::RightIndent => "Right indent",
            Self::Hanging { .. } => "Hanging indent",
            Self::Tab { stop, .. } => tabs::label(stop.appearance.align),
        }
    }

    fn direction(self) -> f32 {
        match self {
            Self::Right
            | Self::Bottom
            | Self::CellRight
            | Self::RightIndent
            | Self::FirstIndentRtl
            | Self::Hanging { rtl: true, .. }
            | Self::Tab { rtl: true, .. } => -1.,
            _ => 1.,
        }
    }
}

#[derive(Clone, Copy)]
struct Spec {
    handle: Handle,
    command: &'static str,
    param: &'static str,
    coordinate: f32,
    initial: f32,
    min: f32,
    max: f32,
}

impl Spec {
    // Shaded edges and their grips must move together before the edit commits.
    fn position(self, tab: &WordTab, page: usize) -> Pixels {
        px(tab.viewport.stack.scale * self.coordinate_on(tab, page))
    }

    fn coordinate_on(self, tab: &WordTab, page: usize) -> f32 {
        let drag = tab.drags.ruler_drag.drag().filter(|d| d.page == page);
        drag.map_or(self.coordinate, |d| d.coordinate_for(self))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DropIntent {
    Place,
    Remove,
}

pub(super) enum Capture {
    Idle,
    Dragging(RulerDrag),
}

impl Capture {
    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Dragging(_))
    }

    fn drag(&self) -> Option<&RulerDrag> {
        match self {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    fn drag_mut(&mut self) -> Option<&mut RulerDrag> {
        match self {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }

    fn finish(&mut self) -> Option<RulerDrag> {
        match std::mem::replace(self, Self::Idle) {
            Self::Idle => None,
            Self::Dragging(drag) => Some(drag),
        }
    }
}

pub(super) struct RulerDrag {
    spec: Spec,
    page: usize,
    section: usize,
    revision: u64,
    selection: Selection,
    list_marker: Option<(StoryRef, NumRef)>,
    grab: Point<Pixels>,
    scale: f32,
    step: f32,
    value: f32,
    intent: DropIntent,
}

impl RulerDrag {
    fn begin(tab: &mut WordTab, spec: Spec, page: usize, section: usize, grab: Point<Pixels>) {
        if tab.storage.read_only() || tab.ime.composing() {
            return;
        }
        tab.drags.ruler_drag = Capture::Dragging(Self {
            spec,
            page,
            section,
            grab,
            revision: tab.session.rev(),
            selection: tab.session.sel.clone(),
            list_marker: tab.selected_list_marker,
            scale: tab.viewport.stack.scale,
            step: snap_step(tab.session.units().pt_per_unit()),
            value: spec.initial,
            intent: DropIntent::Place,
        });
    }

    fn off_ruler(&self, point: Point<Pixels>) -> bool {
        matches!(self.spec.handle, Handle::Tab { .. }) && (point.y - self.grab.y).abs() > px(22.)
    }

    fn params(&self, point: Point<Pixels>) -> Option<serde_json::Value> {
        let value = self.value_at(point);
        match self.spec.handle {
            Handle::Tab { stop, new, .. } => tabs::change(stop, new, value, self.off_ruler(point)),
            _ if value == self.spec.initial => None,
            Handle::Hanging { first_at, .. } => {
                Some(json!({"left": value, "firstLine": first_at - value}))
            }
            _ => Some(json!({(self.spec.param): value})),
        }
    }

    fn value_at(&self, point: Point<Pixels>) -> f32 {
        let moved = point - self.grab;
        let delta = if self.spec.handle.horizontal() {
            moved.x
        } else {
            moved.y
        };
        if delta.abs() < px(1.) {
            return self.spec.initial;
        }
        let changed = f32::from(delta) / self.scale * self.spec.handle.direction();
        let rounded = ((self.spec.initial + changed) / self.step).round() * self.step;
        rounded.clamp(self.spec.min, self.spec.max.max(self.spec.min))
    }

    // The rectangle carries both triangles. The hanging marker carries
    // the rectangle but leaves the first line at its absolute position.
    fn coordinate_for(&self, spec: Spec) -> f32 {
        if self.spec.handle == spec.handle {
            return self.preview();
        }
        let linked = match self.spec.handle {
            Handle::LeftIndent | Handle::RightIndent if self.spec.param == "left" => {
                matches!(
                    spec.handle,
                    Handle::FirstIndent | Handle::FirstIndentRtl | Handle::Hanging { .. }
                )
            }
            Handle::Hanging { .. } => {
                spec.param == "left"
                    && matches!(spec.handle, Handle::LeftIndent | Handle::RightIndent)
            }
            _ => false,
        };
        if linked {
            spec.coordinate + (self.preview() - self.spec.coordinate)
        } else {
            spec.coordinate
        }
    }

    fn preview(&self) -> f32 {
        self.spec.coordinate + (self.value - self.spec.initial) * self.spec.handle.direction()
    }
}

#[derive(Clone, Copy)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

fn margin_spec(edge: Edge, page: &Page, section: &SectionProps, mirrored: bool) -> Spec {
    // The physical margin on an even page uses the opposite stored edge when mirrored.
    let (param, current, opposite, coordinate) = match edge {
        Edge::Left if mirrored => (
            "right",
            section.margin_right,
            section.margin_left,
            page.body.x,
        ),
        Edge::Right if mirrored => (
            "left",
            section.margin_left,
            section.margin_right,
            page.body.right(),
        ),
        Edge::Left => (
            "left",
            section.margin_left,
            section.margin_right,
            page.body.x,
        ),
        Edge::Right => (
            "right",
            section.margin_right,
            section.margin_left,
            page.body.right(),
        ),
        Edge::Top => (
            "top",
            section.margin_top.abs(),
            section.margin_bottom.abs(),
            page.body.y,
        ),
        Edge::Bottom => (
            "bottom",
            section.margin_bottom.abs(),
            section.margin_top.abs(),
            page.body.bottom(),
        ),
    };
    let edge = match edge {
        Edge::Left => Handle::Left,
        Edge::Right => Handle::Right,
        Edge::Top => Handle::Top,
        Edge::Bottom => Handle::Bottom,
    };
    let max = if edge.horizontal() {
        section.page_w - opposite.max(0.) - section.gutter.max(0.) - MIN_TEXT_ROOM
    } else {
        section.page_h - opposite - MIN_TEXT_ROOM
    };
    Spec {
        handle: edge,
        command: "layout.margins",
        param,
        coordinate,
        initial: current,
        min: 0.,
        max,
    }
}

fn margin(tab: &WordTab, page: &Page, edge: Edge) -> Spec {
    let sections = tab.session.doc.sections();
    let section = sections
        .get(page.section)
        .map_or(&tab.session.doc.last_section, |(_, section)| *section);
    margin_spec(
        edge,
        page,
        section,
        tab.session.doc.settings.mirror_margins && page.number.is_multiple_of(2),
    )
}

fn paragraph<'a>(
    tab: &WordTab,
    layout: &'a DocLayout,
    index: usize,
    margins: Option<[Spec; 2]>,
) -> Option<(&'a ResolvedPara, tabs::Track)> {
    let pos = &tab.session.sel.drag.end;
    if pos.story != StoryRef::Body || (pos.path.depth() != 0 && margins.is_none()) {
        return None;
    }
    let caret = layout.caret_on(pos, tab.session.page_hint)?;
    if caret.page != index {
        return None;
    }
    let p = layout.para_props_at(pos, index)?;
    if let Some(sides) = margins {
        let [left, right] = sides.map(|s| s.coordinate_on(tab, index));
        return Some((
            p,
            tabs::Track {
                left,
                width: (right - left).max(4.),
                rtl: p.bidi,
            },
        ));
    }
    let page = &layout.pages[index];
    let mut track = tabs::Track {
        left: page.body.x,
        width: page.body.w,
        rtl: p.bidi,
    };
    if let Some((_, section)) = tab.session.doc.sections().get(page.section)
        && section.columns.count > 1
        && let Some((offset, width)) = section.column_boxes().into_iter().min_by(|a, b| {
            let distance = |&(left, width): &(f32, f32)| {
                let x = caret.x - page.body.x;
                (x - x.clamp(left, left + width)).abs()
            };
            distance(a).total_cmp(&distance(b))
        })
    {
        track.left += offset;
        track.width = width;
    }
    Some((p, track))
}

fn indent_specs(p: &ResolvedPara, track: tabs::Track) -> [Spec; 4] {
    let left = if p.bidi {
        p.indent_right
    } else {
        p.indent_left
    };
    let right = if p.bidi {
        p.indent_left
    } else {
        p.indent_right
    };
    let (left_param, right_param) = if p.bidi {
        ("right", "left")
    } else {
        ("left", "right")
    };
    let end = track.left + track.width;
    let spec = |handle, param, coordinate, initial, min, max| Spec {
        handle,
        command: "para.indents",
        param,
        coordinate,
        initial,
        min,
        max,
    };
    let first = if p.bidi {
        end - right - p.indent_first
    } else {
        track.left + left + p.indent_first
    };
    // RTL paragraphs use the first-line marker on the right side, so its drag
    // direction is reversed below when setting the initial spec.
    [
        spec(
            if p.bidi {
                Handle::FirstIndentRtl
            } else {
                Handle::FirstIndent
            },
            "firstLine",
            first,
            p.indent_first,
            -(if p.bidi { right } else { left }).max(0.),
            track.width - left - right - MIN_TEXT_ROOM,
        ),
        spec(
            Handle::Hanging {
                first_at: p.indent_left + p.indent_first,
                rtl: p.bidi,
            },
            "left",
            if p.bidi {
                end - right
            } else {
                track.left + left
            },
            p.indent_left,
            0.,
            track.width - p.indent_right - MIN_TEXT_ROOM,
        ),
        spec(
            Handle::LeftIndent,
            left_param,
            track.left + left,
            left,
            if p.bidi {
                0.
            } else {
                (-p.indent_first).max(0.)
            },
            track.width - right - MIN_TEXT_ROOM - if p.bidi { 0. } else { p.indent_first.max(0.) },
        ),
        spec(
            Handle::RightIndent,
            right_param,
            end - right,
            right,
            if p.bidi {
                (-p.indent_first).max(0.)
            } else {
                0.
            },
            track.width - left - MIN_TEXT_ROOM - if p.bidi { p.indent_first.max(0.) } else { 0. },
        ),
    ]
}

enum Axis {
    Horizontal {
        width: Pixels,
        markers: Vec<Range<Pixels>>,
    },
    Vertical {
        page: usize,
    },
}

// Each strip starts at the paper edge. Margins affect label visibility only,
// so adjusting the page layout never shifts the measurement grid.
fn ticks(
    axis: Axis,
    visible: Range<Pixels>,
    text: Range<Pixels>,
    unit_px: f32,
    c: ::ui::Colors,
) -> impl Iterator<Item = Div> {
    let horizontal = matches!(axis, Axis::Horizontal { .. });
    let every = (19. / unit_px).ceil().max(1.) as i32;
    let divisions = if unit_px >= 112. {
        16
    } else if unit_px >= 52. {
        8
    } else if unit_px >= 20. {
        4
    } else if unit_px >= 12. {
        2
    } else {
        1
    };
    let step = unit_px / divisions as f32;
    let first = (f32::from(visible.start) / step).floor() as i32;
    let last = ((f32::from(visible.end) + 0.01) / step).floor() as i32;
    (first..=last).map(move |i| {
        let at = px(i as f32 * step);
        let outside = matches!(axis, Axis::Horizontal { width, .. } if at < px(0.) || at > width);
        // Keep centered labels clear of the shaded bands and their grips.
        let major = !outside && i % (divisions * every) == 0;
        let clearance = px(if i / divisions >= 10 { 8. } else { 5. });
        let show_label = major
            && i != 0
            && at - px(8.) >= text.start
            && at + px(8.) <= text.end
            && !matches!(&axis, Axis::Horizontal { markers, .. }
                if markers.iter().any(|band| at + clearance > band.start && at - clearance < band.end));
        let length = if show_label {
            3.
        } else if (2 * i) % divisions == 0 {
            10.
        } else {
            5.
        };
        let tick = div()
            .absolute()
            .bg(c.muted.opacity(if outside {
                0.22
            } else if major {
                0.6
            } else {
                0.42
            }))
            .when(horizontal, |d| {
                d.left(at)
                    .top(px(BASELINE - length))
                    .w(px(1.))
                    .h(px(length))
            })
            .when(!horizontal, |d| d.top(at).right_0().h(px(1.)).w(px(length)));
        tick.when(major, |d| {
            let label = (i / divisions).to_string();
            let d = d.debug_selector(|| match axis {
                Axis::Vertical { page, .. } => format!("word-ruler-y-{page}-{label}"),
                Axis::Horizontal { .. } => format!("word-ruler-x-{label}"),
            });
            if !show_label {
                return d;
            }
            d.child(
                div()
                    .absolute()
                    .top(px(if horizontal { -15. } else { -6. }))
                    .debug_selector(|| match axis {
                        Axis::Vertical { page } => format!("word-ruler-label-y-{page}-{label}"),
                        Axis::Horizontal { .. } => format!("word-ruler-label-x-{label}"),
                    })
                    .text_size(px(if label.len() > 3 || (!horizontal && label.len() > 2) {
                        8.
                    } else {
                        11.
                    }))
                    .whitespace_nowrap()
                    .line_height(px(12.))
                    .text_color(c.fg.opacity(0.85))
                    .text_center()
                    .when(horizontal, |d| d.left(px(-12.)).w(px(24.)))
                    .when(!horizontal, |d| d.right(px(3.)).w(px(GUTTER - 4.)))
                    .child(label),
            )
        })
    })
}

fn indent_marker(first: bool, fill: Rgba, outline: Rgba) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let (base, tip) = if first {
                (bounds.top() + px(0.5), bounds.bottom() - px(0.5))
            } else {
                (bounds.bottom() - px(0.5), bounds.top() + px(0.5))
            };
            let shoulder = base + (tip - base) * 0.4;
            let left = bounds.left() + px(0.5);
            let right = bounds.right() - px(0.5);
            let center = bounds.center().x;
            let dy = if first { px(1.) } else { px(-1.) };
            for (mut path, color) in [
                (gpui::PathBuilder::fill(), fill),
                (gpui::PathBuilder::stroke(px(1.)), outline),
            ] {
                path.move_to(point(left + px(1.6), base));
                path.line_to(point(right - px(1.6), base));
                path.curve_to(point(right, base + dy * 1.6), point(right, base));
                path.line_to(point(right, shoulder - dy));
                path.curve_to(
                    point(right - px(1.), shoulder + dy * 0.76),
                    point(right, shoulder),
                );
                path.line_to(point(center + px(1.3), tip - dy));
                path.curve_to(point(center - px(1.3), tip - dy), point(center, tip));
                path.line_to(point(left + px(1.), shoulder + dy * 0.76));
                path.curve_to(point(left, shoulder - dy), point(left, shoulder));
                path.line_to(point(left, base + dy * 1.6));
                path.curve_to(point(left + px(1.6), base), point(left, base));
                path.close();
                if let Ok(path) = path.build() {
                    w.paint_path(path, color);
                }
            }
        },
    )
    .w(px(12.))
    .h(px(8.))
}

fn surface(c: ::ui::Colors) -> Rgba {
    if c.dark { c.footer } else { c.soft }
}

fn ruler_handle<Editor: crate::Host>(
    spec: Spec,
    index: usize,
    section: usize,
    tab: &WordTab,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> Stateful<Div> {
    let current = index == tab.viewport.view.page;
    let cell_margin = spec.handle.cell_margin();
    let enabled = !tab.storage.read_only() && (!cell_margin || tab.command_enabled(spec.command));
    let margin = spec.handle.margin() || cell_margin;
    let horizontal = spec.handle.horizontal();
    let handle = spec.handle;
    let at = spec.position(tab, index);
    let drag = tab
        .drags
        .ruler_drag
        .drag()
        .filter(|d| d.page == index && d.spec.handle == handle);
    let outline = if drag.is_some() { c.accent } else { c.muted };
    let fill = if c.dark { c.soft } else { c.bg };
    let measurement = tab.session.format_length(spec.initial);
    let color = match drag {
        Some(d) if d.intent == DropIntent::Remove => c.danger,
        Some(_) => c.accent,
        None => c.fg,
    };
    let first = spec.param == "firstLine";
    let base = matches!(handle, Handle::LeftIndent | Handle::RightIndent) && spec.param == "left";
    let stop = matches!(handle, Handle::Tab { .. });
    // Four separate hit zones when the first line, margin and both
    // paragraph controls share the same x coordinate.
    let (y, h) = if margin {
        (8., 5.)
    } else if first {
        (0., 8.)
    } else if base {
        (TOP, GRIP_HEIGHT)
    } else if stop {
        (12., 11.)
    } else {
        (13., 8.)
    };
    let selector = match handle {
        Handle::Tab { new: true, .. } => "word-tab-preview".to_string(),
        Handle::Tab { stop, .. } => format!("word-tab-stop-{}", stop.pos),
        _ if current => handle.selector().to_string(),
        _ => format!("{}-{index}", handle.selector()),
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .absolute()
        .flex()
        .items_center()
        .justify_center()
        .when(cell_margin, |d| {
            // Extend the hit zone into the cell, away from the dotted divider.
            let left = handle == Handle::CellLeft;
            let gap = px((3. - spec.initial * tab.viewport.stack.scale).max(0.));
            d.left(if left { at + gap } else { at - gap - px(8.) })
                .w(px(8.))
                .top(px(y))
                .h(px(h))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(px(1.))
                        .bg(color)
                        .when(left, |d| d.left(-gap))
                        .when(!left, |d| d.right(-gap)),
                )
        })
        .when(horizontal && !cell_margin, |d| {
            let width = if stop { 16. } else { 12. };
            d.left(at - px(width / 2.)).w(px(width)).top(px(y)).h(px(h))
        })
        .when(!horizontal, |d| {
            d.top(at - px(6.))
                .h(px(12.))
                .left_0()
                .w_full()
                .justify_end()
        })
        .when(drag.is_none(), |d| {
            d.when(margin, |d| {
                d.opacity(0.45)
                    .group_hover(RULER_GROUP, |s| s.opacity(0.75))
            })
            .when(!enabled, |d| d.opacity(0.55))
            .hover(|s| s.opacity(1.).bg(c.muted.opacity(0.14)))
        })
        .when(enabled, |d| {
            d.cursor(if horizontal {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .tooltip(move |_, cx| {
                ::ui::tooltip(
                    format!(
                        "{} · {}{}",
                        handle.label(),
                        measurement,
                        if stop {
                            " · Drag off the ruler to remove"
                        } else {
                            ""
                        }
                    ),
                    cx,
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = this.word_mut() else { return };
                    RulerDrag::begin(tab, spec, index, section, event.position);
                    w.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
        })
        .when(margin && !cell_margin, |s| {
            s.child(
                div()
                    .bg(color)
                    .w(px(if horizontal { 1. } else { 5. }))
                    .h(px(if horizontal { 5. } else { 2. })),
            )
        })
        .when(base, |s| {
            // This grip extends below its parent's hitbox.
            s.block_mouse_except_scroll()
                .on_mouse_move(cx.listener(Editor::move_word_ruler))
                .child(
                    div()
                        .w(px(12.))
                        .h(px(GRIP_HEIGHT))
                        .rounded(px(2.))
                        .border_1()
                        .border_color(outline)
                        .bg(fill),
                )
        })
        .when(stop, |s| {
            let Handle::Tab { stop, rtl, .. } = handle else {
                return s;
            };
            let align = match (stop.appearance.align, rtl) {
                (TabAlign::Left, true) => TabAlign::Right,
                (TabAlign::Right, true) => TabAlign::Left,
                (align, _) => align,
            };
            s.child(tabs::glyph(align, color))
        })
        .when(!margin && !base && !stop, |s| {
            s.child(indent_marker(first, fill, outline))
        })
}

fn guide_color(c: ::ui::Colors) -> Rgba {
    // The paper stays white even when the surrounding workspace is dark.
    // Tone down light accents so the line is visible across both surfaces.
    if c.dark {
        c.accent.blend(c.bg.alpha(0.45))
    } else {
        c.accent
    }
}

fn column_marker<Editor: crate::Host>(
    column: table::RulerColumn,
    index: usize,
    zoom: f32,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> Stateful<Div> {
    let line = column.line;
    let active = column.active;
    let ink = if active { c.accent } else { c.fg.opacity(0.65) };
    let fill = c.bg.blend(ink.opacity(if active { 0.24 } else { 0.15 }));
    let band = column.band.start * zoom..column.band.end * zoom;
    let label = if line == 0 {
        "Table start".to_string()
    } else {
        format!("Resize column {line} · Double-click to fit")
    };
    column
        .target(index, cx)
        .id(("word-ruler-column", line))
        .debug_selector(move || format!("word-ruler-column-{line}"))
        .left(px(column.x * zoom - 6.))
        .top_0()
        .w(px(12.))
        .h(px(BASELINE))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |_, cx| ::ui::tooltip(label.clone(), cx))
        .child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .left(px(6. + band.start - column.x * zoom))
                .w(px(band.end - band.start))
                .bg(fill)
                .border_l_1()
                .border_r_1()
                .border_color(c.fg.opacity(0.10)),
        )
        .child(
            div()
                .w(px(9.))
                .h_full()
                .bg(fill)
                .hover(|s| s.bg(c.bg.blend(c.accent.opacity(0.22))))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(1.))
                .children((0..4).map(|_| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .children((0..4).map(|_| div().size(px(1.)).bg(ink)))
                })),
        )
}

fn horizontal<Editor: crate::Host>(
    width: Pixels,
    mut columns: Vec<table::RulerColumn>,
    tab: &WordTab,
    layout: &DocLayout,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let index = tab.viewport.view.page;
    let page = &layout.pages[index];
    let zoom = tab.viewport.stack.scale;
    let sheet = tab.viewport.stack.sheet(index);
    let at = sheet.left() + tab.viewport.scroll.offset().x;
    let section = page.section;
    let margins = cells::margins(tab, index, &mut columns);
    let active = paragraph(tab, layout, index, margins);
    let unit = tab.session.units().pt_per_unit();
    let step = snap_step(unit);
    let editor = cx.weak_entity();
    let preview = tab.drags.ruler_drag.drag().filter(|d| d.page == index);
    let edges = [Edge::Left, Edge::Right].map(|edge| margin(tab, page, edge));
    let [left, right] = edges.map(|spec| spec.position(tab, index));
    let mut strip = div()
        .id("word-ruler-scale")
        .absolute()
        .top_0()
        .left(at)
        .w(sheet.size.width)
        .h(px(TOP))
        .child(
            div()
                .absolute()
                .left(left)
                .top_0()
                .w((right - left).max(px(0.)))
                .h(px(BASELINE))
                .bg(c.bg)
                .debug_selector(|| "word-ruler-text".into()),
        )
        .children(ticks(
            Axis::Horizontal {
                width: sheet.size.width,
                markers: columns
                    .iter()
                    .map(|col| {
                        px((col.band.start * zoom).min(col.x * zoom - 4.5))
                            ..px((col.band.end * zoom).max(col.x * zoom + 4.5))
                    })
                    .collect(),
            },
            -at..width - at,
            left..right,
            zoom * unit,
            c,
        ));
    // A table edge takes precedence where it coincides with a page margin.
    strip = strip
        .children(edges.map(|spec| ruler_handle(spec, index, section, tab, c, cx)))
        .children(
            columns
                .into_iter()
                .map(|col| column_marker(col, index, zoom, c, cx)),
        );
    if let Some(sides) = margins {
        strip = strip.children(sides.map(|spec| ruler_handle(spec, index, section, tab, c, cx)));
    }
    if let Some((p, mut track)) = active {
        // A full-width paragraph moves with the text area during a margin drag.
        // Section columns retain their individual tracks until the page reflows.
        if preview.is_some_and(|d| matches!(d.spec.handle, Handle::Left | Handle::Right))
            && track.width == page.body.w
            && track.left == page.body.x
        {
            track.left = f32::from(left) / zoom;
            track.width = f32::from(right - left) / zoom;
        }
        if !tab.storage.read_only() {
            strip = strip.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                    let Some(tab) = editor.word_mut() else { return };
                    let x =
                        f32::from(event.position.x - tab.bounds.get().left() - sheet.left()) / zoom;
                    if let Some(spec) = track.place(x, tab.tab_kind, step) {
                        RulerDrag::begin(tab, spec, index, section, event.position);
                        w.prevent_default();
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            );
        }
        strip = strip
            .children(track.defaults(p, tab, c))
            .children(
                p.tabs
                    .iter()
                    .filter(|stop| {
                        stop.appearance.align != TabAlign::Clear
                            && stop.pos >= 0.
                            && stop.pos <= track.width
                    })
                    .map(|stop| {
                        ruler_handle(track.marker(*stop, false, step), index, section, tab, c, cx)
                    }),
            )
            .children(
                indent_specs(p, track).map(|spec| ruler_handle(spec, index, section, tab, c, cx)),
            );
        if let Some(drag) = tab.drags.ruler_drag.drag()
            && matches!(drag.spec.handle, Handle::Tab { new: true, .. })
        {
            strip = strip.child(ruler_handle(drag.spec, index, section, tab, c, cx));
        }
    }
    div()
        .id("word-ruler-horizontal")
        .debug_selector(|| "word-ruler-horizontal".into())
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .h(px(TOP))
        .group(RULER_GROUP)
        .occlude()
        .on_mouse_move(cx.listener(Editor::move_table_transform))
        .on_mouse_move(cx.listener(Editor::move_word_ruler))
        .bg(surface(c))
        .child(
            div()
                .absolute()
                .top_0()
                .w_full()
                .h(px(BASELINE))
                .bg(c.muted.opacity(0.12)),
        )
        .child(
            div()
                .absolute()
                .top(px(BASELINE))
                .left(px(GUTTER))
                .right_0()
                .h(px(1.))
                .bg(c.line)
                .debug_selector(|| "word-ruler-baseline".into()),
        )
        .child(strip)
        .child(tabs::selector(tab, c, cx))
        .context_menu(move |mut menu, _, _| {
            for (name, key, points) in [
                ("Inches", "inches", INCH),
                ("Centimeters", "centimeters", INCH / 2.54),
            ] {
                let editor = editor.clone();
                menu = menu.item(
                    PopupMenuItem::new(name)
                        .checked((unit - points).abs() < 0.001)
                        .on_click(move |_, _, cx| {
                            let _ = editor.update(cx, |editor, cx| {
                                let Some(tab) = editor.word_mut() else { return };
                                if let Err(error) =
                                    tab.session.run("file.options", &json!({"units":key}))
                                {
                                    editor.word_error(error, cx);
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
}

pub(super) fn frame<Editor: crate::Host>(
    body: Div,
    tab: &WordTab,
    layout: &DocLayout,
    viewport: Size<Pixels>,
    columns: Vec<table::RulerColumn>,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> Div {
    let zoom = tab.viewport.stack.scale;
    let offset = tab.viewport.scroll.offset();
    // Keep a single continuous rail, but give each sheet its own zero.
    // The space between sheets does not count toward either page's height.
    let rail = div()
        .id("word-ruler-rail")
        .absolute()
        .top(px(TOP))
        .bottom_0()
        .left_0()
        .w(px(GUTTER))
        .overflow_hidden()
        .block_mouse_except_scroll()
        .on_mouse_move(cx.listener(Editor::move_word_ruler))
        .group(RULER_GROUP)
        .bg(surface(c))
        .children(tab.viewport.stack.visible().map(|index| {
            let page = &layout.pages[index];
            let sheet = tab.viewport.stack.sheet(index);
            let top = sheet.top() + offset.y;
            let visible = (-top).max(px(0.))..(viewport.height - top).min(sheet.size.height);
            let current = index == tab.viewport.view.page;
            let height = sheet.size.height;
            let edges = [Edge::Top, Edge::Bottom].map(|edge| margin(tab, page, edge));
            let [start, end] = edges.map(|spec| spec.position(tab, index).clamp(px(0.), height));
            let band = |name: &'static str, y: Pixels, h: Pixels| {
                div()
                    .absolute()
                    .left_0()
                    .top(y)
                    .w_full()
                    .h(h)
                    .bg(c.muted.opacity(0.12))
                    .debug_selector(move || format!("word-ruler-{name}-{index}"))
            };
            div()
                .id(("word-ruler-vertical", index))
                .debug_selector(move || {
                    if current {
                        "word-ruler-vertical".into()
                    } else {
                        format!("word-ruler-vertical-{index}")
                    }
                })
                .absolute()
                .left_0()
                .top(top)
                .w_full()
                .h(height)
                .child(band("top", px(0.), start))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(start)
                        .w_full()
                        .h((end - start).max(px(0.)))
                        .bg(c.bg),
                )
                .child(band("bottom", end, height - end))
                .children(ticks(
                    Axis::Vertical { page: index },
                    visible,
                    start..end,
                    zoom * tab.session.units().pt_per_unit(),
                    c,
                ))
                .children(edges.map(|spec| ruler_handle(spec, index, page.section, tab, c, cx)))
        }));
    let column_guide = columns.iter().find(|col| col.active).map(|col| {
        tab.viewport.stack.sheet(tab.viewport.view.page).left() + offset.x + px(col.x * zoom)
    });
    body.child(rail)
        .child(horizontal(viewport.width, columns, tab, layout, c, cx))
        .when_some(column_guide, |body, x| {
            body.child(
                div()
                    .absolute()
                    .debug_selector(|| "word-ruler-guide".into())
                    .left(x)
                    .top(px(TOP))
                    .bottom_0()
                    .w(px(1.))
                    .bg(guide_color(c)),
            )
        })
        // The selector covers the corner of the horizontal strip. Draw the
        // vertical rule last so it reaches the baseline through that corner.
        .child(
            div()
                .absolute()
                .left(px(GUTTER - 1.))
                .top(px(BASELINE))
                .bottom_0()
                .w(px(1.))
                .bg(c.line)
                .debug_selector(|| "word-ruler-spine".into()),
        )
        .when_some(
            tab.drags.ruler_drag.drag().filter(|drag| {
                drag.intent == DropIntent::Place
                    && tab.viewport.stack.visible().contains(&drag.page)
            }),
            |body, drag| {
                let origin = tab.viewport.stack.sheet(drag.page).origin + offset;
                let at = px(drag.preview() * zoom);
                let horizontal = drag.spec.handle.horizontal();
                body.child(
                    div()
                        .debug_selector(|| "word-ruler-guide".into())
                        .absolute()
                        .bg(guide_color(c))
                        .when(horizontal, |d| {
                            d.left(origin.x + at)
                                .top(px(TOP + GRIP_HEIGHT - 4.))
                                .bottom_0()
                                .w(px(1.))
                        })
                        .when(!horizontal, |d| {
                            d.top(px(TOP) + origin.y + at)
                                .left(px(GUTTER - 4.))
                                .right_0()
                                .h(px(1.))
                        }),
                )
            },
        )
}

// The rails block hits on the paper, so they track motion directly. The
// body continues the drag when the pointer leaves either rail.
pub(super) fn track<Editor: crate::Host>(body: Div, cx: &Context<Editor>) -> Div {
    body.capture_any_mouse_up(cx.listener(Editor::end_word_ruler))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Editor::end_word_ruler))
        .on_mouse_move(cx.listener(Editor::move_word_ruler))
}

pub(in crate::word) trait WordRulersExt: crate::Host {
    fn cancel_word_ruler(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .word_mut()
            .and_then(|tab| tab.drags.ruler_drag.finish())
            .is_some()
        {
            cx.notify();
            true
        } else {
            false
        }
    }
}
impl<T: crate::Host> WordRulersExt for T {}

trait WordRulersLocal: crate::Host {
    fn move_word_ruler(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self
            .word_mut()
            .and_then(|tab| tab.drags.ruler_drag.drag_mut())
        else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.cancel_word_ruler(cx);
            return;
        }
        let value = drag.value_at(event.position);
        let intent = if drag.off_ruler(event.position) {
            DropIntent::Remove
        } else {
            DropIntent::Place
        };
        if value != drag.value || intent != drag.intent {
            drag.value = value;
            drag.intent = intent;
            cx.notify();
        }
    }

    fn end_word_ruler(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some(tab) = self.word_mut() else { return };
        let Some(drag) = tab.drags.ruler_drag.finish() else {
            return;
        };
        cx.notify();
        cx.stop_propagation();
        let Some(mut params) = drag.params(event.position) else {
            return;
        };
        if tab.session.rev() != drag.revision
            || tab.session.sel != drag.selection
            || tab.selected_list_marker != drag.list_marker
            || tab.storage.read_only()
        {
            return;
        }
        if drag.spec.command == "para.indents"
            && let Some((story, list)) = drag.list_marker
            && story == tab.session.story()
        {
            params["list"] = json!(list);
        }
        let mut restore = None;
        if drag.spec.handle.margin() {
            let belongs = |doc: &WordDocument, pos: &Pos| {
                pos.story == StoryRef::Body
                    && doc.section_index_of(pos.path.0.first().copied().unwrap_or(0) as usize)
                        == drag.section
            };
            // Page margins belong to the grabbed sheet even when scrolling has moved
            // away from the editing caret. Limit the command to that section.
            if !belongs(&tab.session.doc, &drag.selection.drag.start)
                || !belongs(&tab.session.doc, &drag.selection.drag.end)
            {
                let layout = tab.session.layout();
                let target = layout
                    .hit(drag.page, 0., 0., StoryRef::Body)
                    .filter(|pos| belongs(&tab.session.doc, pos))
                    .or_else(|| {
                        tab.session
                            .doc
                            .sections()
                            .get(drag.section)
                            .map(|(end, _)| Pos::body(*end, 0))
                            .filter(|pos| tab.session.doc.para_at(pos).is_some())
                    });
                let Some(target) = target else { return };
                restore = Some((drag.selection, tab.session.page_hint));
                tab.session.set_selection(Selection::caret(target));
                tab.session.page_hint = drag.page;
            }
        }
        let viewport_page = tab.viewport.view.page;
        self.run_word(drag.spec.command, params, w, cx);
        if drag.spec.handle.margin()
            && let Some(tab) = self.word_mut()
        {
            // Reflow can move the insertion point. Keep the sheet being adjusted in view.
            tab.viewport.view.page =
                viewport_page.min(tab.session.layout().pages.len().saturating_sub(1));
            tab.viewport.reveal = None;
        }
        if let Some((selection, page_hint)) = restore
            && let Some(tab) = self.word_mut()
        {
            tab.session.set_selection(selection);
            tab.session.page_hint = page_hint;
            tab.viewport.reveal = None;
            w.notify_text_selection_changed(self.focus());
        }
    }
}
impl<T: crate::Host> WordRulersLocal for T {}

#[cfg(feature = "test-support")]
impl WordTab {
    pub fn preview_margin_drag(&mut self) {
        let layout = self.session.layout();
        let index = self.viewport.view.page;
        let page = &layout.pages[index];
        let spec = margin(self, page, Edge::Left);
        RulerDrag::begin(self, spec, index, page.section, point(px(0.), px(0.)));
        if let Some(drag) = self.drags.ruler_drag.drag_mut() {
            drag.value += 18.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DropIntent, Edge, INCH, Page, RulerDrag, WordDocument, WordSession, json, margin_spec,
        point, px,
    };

    #[test]
    fn guide_follows_theme_and_remains_visible_on_white_paper() {
        let mut light = ::ui::Colors::new(false);
        light.accent = super::rgb(0x5934aa);
        assert_eq!(super::guide_color(light), light.accent);
        let mut dark = ::ui::Colors::new(true);
        let neutral = super::guide_color(dark);
        assert!(neutral.r <= 0.583 && neutral.r > 0.4);
        dark.accent = super::rgb(0x97bcfe);
        let blue = super::guide_color(dark);
        assert!(blue.b > blue.r);
        assert_ne!(blue, neutral);
        let mut theme = ::ui::theme::ThemeValues::base(true);
        theme.accent = theme.background;
        let custom = theme.colors(true);
        assert_ne!(super::guide_color(custom), custom.bg);
    }

    #[test]
    fn ruler_maps_a_physical_margin_on_even_mirrored_pages() {
        let mut session = WordSession::new(WordDocument::new());
        session.doc.settings.mirror_margins = true;
        session.doc.last_section.margin_left = 90.;
        session.doc.last_section.margin_right = 45.;
        let page = layout_page(&mut session);
        let left = margin_spec(Edge::Left, &page, &session.doc.last_section, true);
        let right = margin_spec(Edge::Right, &page, &session.doc.last_section, true);
        assert_eq!(left.param, "right");
        assert_eq!(left.initial, 45.);
        assert_eq!(right.param, "left");
        assert_eq!(right.initial, 90.);
    }

    #[test]
    fn zoomed_ruler_drags_clamp_snap_and_undo() {
        let mut session = WordSession::new(WordDocument::new());
        let page = layout_page(&mut session);
        let bottom = margin_spec(Edge::Bottom, &page, &session.doc.last_section, false);
        let drag = RulerDrag {
            spec: bottom,
            page: 0,
            section: 0,
            revision: session.rev(),
            selection: session.sel.clone(),
            list_marker: None,
            grab: point(px(10.), px(20.)),
            scale: 2.,
            step: INCH / 16.,
            value: bottom.initial,
            intent: DropIntent::Place,
        };
        assert_eq!(drag.value_at(drag.grab), bottom.initial);
        assert_eq!(
            drag.value_at(point(px(12.), px(29.))),
            bottom.initial - drag.step
        );
        assert_eq!(drag.value_at(point(px(12.), px(10_000.))), 0.);
        assert_eq!(drag.value_at(point(px(12.), px(-10_000.))), bottom.max);
        let value = drag.value_at(point(px(12.), px(2.)));
        session
            .run(bottom.command, &json!({(bottom.param): value}))
            .unwrap();
        assert_eq!(session.doc.last_section.margin_bottom, value);
        session.run("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc.last_section.margin_bottom, bottom.initial);
    }

    fn layout_page(session: &mut WordSession) -> Page {
        session.layout().pages[0].clone()
    }
}
