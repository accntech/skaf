use super::*;
use ui::surface::{CONTROL, SurfaceExt};

type Rect = [f64; 4];
type Pos = [f64; 2];

const GRIP_RADIUS: f64 = 4.;
const GRIP_HIT_RADIUS: f64 = 9.;

#[derive(Clone, Copy)]
enum Operation {
    Create(Kind),
    Move,
    Resize(usize),
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    start: Pos,
    original: Rect,
    preview: Rect,
    operation: Operation,
}

fn normalized([x, y]: Pos, [u, v]: Pos) -> Rect {
    [x.min(u), y.min(v), x.max(u), y.max(v)]
}

fn corners([x, y, u, v]: Rect) -> [Pos; 4] {
    [[x, y], [u, y], [u, v], [x, v]]
}

fn grip_cursor(index: usize) -> CursorStyle {
    if index.is_multiple_of(2) {
        CursorStyle::ResizeUpLeftDownRight
    } else {
        CursorStyle::ResizeUpRightDownLeft
    }
}

/// Position the same handles for painting and picking. Spread close corners apart so
/// small fields remain movable, and keep every visible knob inside the paper.
fn grip_centers(rect: Rect, page: Pos, zoom: f32) -> [Pos; 4] {
    let rect = rect.map(|value| value * f64::from(zoom));
    let page = page.map(|value| value * f64::from(zoom));
    let ends = |axis: usize| {
        let start = rect[axis];
        let end = rect[axis + 2];
        let extent = page[axis];
        let radius = GRIP_RADIUS.min(extent / 2.);
        let span = (end - start)
            .max(3. * GRIP_HIT_RADIUS)
            .min(extent - 2. * radius);
        let lo = ((start + end - span) / 2.).clamp(radius, (extent - radius - span).max(radius));
        [lo, lo + span]
    };
    let [x, u] = ends(0);
    let [y, v] = ends(1);
    corners([x, y, u, v])
}

fn pick_grip(rect: Rect, page: Pos, zoom: f32, at: Pos) -> Option<usize> {
    let [x, y] = at.map(|value| value * f64::from(zoom));
    grip_centers(rect, page, zoom)
        .into_iter()
        .enumerate()
        .filter_map(|(index, [u, v])| {
            let dx = (x - u).abs();
            let dy = (y - v).abs();
            (dx <= GRIP_HIT_RADIUS && dy <= GRIP_HIT_RADIUS).then_some((index, dx.hypot(dy)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn contains([x, y, u, v]: Rect, [px, py]: Pos) -> bool {
    (x..=u).contains(&px) && (y..=v).contains(&py)
}

fn overlaps(a: Rect, b: Rect) -> bool {
    (0..2).all(|axis| a[axis].max(b[axis]) + 0.5 < a[axis + 2].min(b[axis + 2]))
}

fn translated([x, y, u, v]: Rect, [dx, dy]: Pos, [width, height]: Pos) -> Rect {
    let dx = dx.max(-x).min(width - u);
    let dy = dy.max(-y).min(height - v);
    [x + dx, y + dy, u + dx, v + dy]
}

impl Drag {
    fn update(self, at: Pos, page: Pos, zoom: f32, snap: alignment::Snap) -> Rect {
        let [x, y] = self.start;
        let delta = [at[0] - x, at[1] - y];
        let click = delta[0].abs().max(delta[1].abs()) * f64::from(zoom) < 3.;
        match self.operation {
            Operation::Create(kind) if click => {
                let [w, h] = kind.size();
                let [x, y] = snap.point(self.start);
                translated([0., 0., w.min(page[0]), h.min(page[1])], [x, y], page)
            }
            Operation::Create(_) => normalized(snap.point(self.start), snap.point(at)),
            _ if click => self.original,
            Operation::Move => translated(
                self.original,
                snap.movement(self.original, delta, false),
                page,
            ),
            Operation::Resize(i) => {
                let points = corners(self.original);
                let a = points[i];
                normalized(
                    points[(i + 2) % 4],
                    snap.point([
                        (a[0] + delta[0]).clamp(0., page[0]),
                        (a[1] + delta[1]).clamp(0., page[1]),
                    ]),
                )
            }
        }
    }
}

impl Editor {
    pub(crate) fn studio_cursor(&self) -> CursorStyle {
        match self.studio.drag.map(|d| d.operation) {
            Some(Operation::Move) => CursorStyle::ClosedHand,
            Some(Operation::Resize(i)) => grip_cursor(i),
            _ if self.studio.placing.is_some() => CursorStyle::Crosshair,
            _ => CursorStyle::Arrow,
        }
    }

    pub(crate) fn studio_down(
        &mut self,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        w.prevent_default();
        self.finish_pending_studio_property(w, cx);
        w.focus(&self.focus, cx);
        let start = self.position(ev.position).map(f64::from);
        let page = self.page();
        let Some(doc) = self.doc() else { return };
        let info = &doc.info.pages[page];
        if self.studio.reviewing() {
            if let Some(name) = self.studio.suggestions.iter().rev().find_map(|edit| {
                let Edit::AddField {
                    page: field_page,
                    rect,
                    name: Some(name),
                    ..
                } = edit
                else {
                    return None;
                };
                (*field_page == page
                    && (!self.studio.excluded.contains(name)
                        || self.studio.review_name.as_ref() == Some(name))
                    && contains(content::user_to_view(info, *rect), start))
                .then(|| name.clone())
            }) {
                self.studio_reveal_suggestion(name, false);
                cx.notify();
            }
            return;
        }
        if !doc.allows_modification() {
            return;
        }
        let (operation, original) = if let Some(kind) = self.studio.placing {
            (Operation::Create(kind), [0.; 4])
        } else {
            let grip = self.studio_editable().ok().and_then(|(f, i)| {
                let rect = widget_rect(info, &f.widgets[i]);
                pick_grip(
                    rect,
                    [info.width.into(), info.height.into()],
                    self.scale,
                    start,
                )
                .map(|i| (Operation::Resize(i), rect))
            });
            if let Some(grip) = grip {
                grip
            } else {
                let point = info.view_to_user_f64(start[0], start[1]);
                let selected = self.form_target_at(page, point).map(|(_, target)| target);
                if self.studio.selected != selected {
                    self.studio.selected = selected;
                    self.studio_panel_top();
                }
                cx.notify();
                let Ok((field, index)) = self.studio_editable() else {
                    return;
                };
                if ev.click_count >= 2 {
                    self.focus_studio_name(w, cx);
                    return;
                }
                (
                    Operation::Move,
                    widget_rect(&self.doc().unwrap().info.pages[page], &field.widgets[index]),
                )
            }
        };
        self.studio.drag = Some(Drag {
            start,
            original,
            preview: original,
            operation,
        });
        self.studio_move(ev.position, cx);
    }

    pub(crate) fn studio_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.studio.drag else {
            return;
        };
        let info = &self.doc().unwrap().info.pages[self.page()];
        let page = [f64::from(info.width), f64::from(info.height)];
        let preview = drag.update(
            self.position(position).map(f64::from),
            page,
            self.scale,
            self.prefs.alignment.snap(page, self.scale),
        );
        self.studio.drag = Some(Drag { preview, ..drag });
        cx.notify();
    }

    pub(crate) fn studio_up(&mut self, ev: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.studio_move(ev.position, cx);
        let Some(drag) = self.studio.drag.take() else {
            return;
        };
        if drag.preview == drag.original {
            return;
        }
        let page = self.page();
        let info = &self.doc().unwrap().info.pages[page];
        let rect = content::view_to_user(info, drag.preview);
        if rect[2] - rect[0] < 4. || rect[3] - rect[1] < 4. {
            self.message(
                if matches!(drag.operation, Operation::Create(_)) {
                    "Draw a larger field or click once for the default size."
                } else {
                    "Keep the field at least 4 points wide and high."
                },
                cx,
            );
            return;
        }
        let result = if let Operation::Create(kind) = drag.operation {
            self.place_field(kind, rect, cx)
        } else {
            self.studio_move_widget(rect, cx)
        };
        if let Err(error) = result {
            self.error(error, w, cx);
        }
    }

    pub(super) fn studio_place_center(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let kind = self.studio.placing.context("Choose a field type first.")?;
        let doc = self.doc().context("Open a PDF first.")?;
        let info = &doc.info.pages[self.page()];
        let [width, height] = [f64::from(info.width), f64::from(info.height)];
        let [w, h] = kind.size();
        let (w, h) = (w.min(width), h.min(height));
        let view = [
            (width - w) / 2.,
            (height - h) / 2.,
            (width + w) / 2.,
            (height + h) / 2.,
        ];
        self.place_field(kind, content::view_to_user(info, view), cx)?;
        self.reveal_page_rect(view, px(18.));
        Ok(())
    }

    pub(super) fn studio_overlap_count(&self) -> usize {
        let Some(doc) = self.doc() else { return 0 };
        let page = self.page();
        let info = &doc.info.pages[page];
        let selection = self.studio.selected;
        let (rect, ignore) = if let Some(drag) = self.studio.drag {
            let ignore = if matches!(drag.operation, Operation::Create(_)) {
                None
            } else {
                selection
            };
            (drag.preview, ignore)
        } else if let Some((field, widget)) = self.studio_target() {
            (widget_rect(info, &field.widgets[widget]), selection)
        } else {
            return 0;
        };
        doc.form
            .iter()
            .enumerate()
            .flat_map(|(field, f)| {
                f.widgets.iter().enumerate().filter(move |&(i, w)| {
                    w.page == Some(page)
                        && !w.hidden
                        && ignore
                            != Some(Target {
                                field,
                                widget: Some(i),
                            })
                        && overlaps(rect, widget_rect(info, w))
                })
            })
            .count()
    }

    fn studio_move_widget(&mut self, rect: Rect, cx: &mut Context<Self>) -> Result<()> {
        let (_, index) = self.studio_editable()?;
        self.studio_props(
            FieldProps {
                rect: Some((index, rect)),
                ..Default::default()
            },
            cx,
        )
    }

    fn place_field(&mut self, kind: Kind, rect: Rect, cx: &mut Context<Self>) -> Result<()> {
        let page = self.page();
        let doc = self.doc().context("Open a PDF first.")?;
        let rotation = doc.info.pages[page].rotation;
        let group = self
            .studio_target()
            .map(|(f, _)| f)
            .filter(|f| kind == Kind::Radio && f.kind == FormFieldKind::Radio);
        let index = group.map_or(0, |g| g.widgets.len());
        let name = if let Some(group) = group {
            group.name.clone()
        } else {
            let base = kind.base_name();
            let taken: BTreeSet<_> = doc
                .form
                .iter()
                .map(|f| f.name.split('.').next().unwrap_or_default())
                .collect();
            (1..)
                .map(|i| format!("{base}{i}"))
                .find(|n| !taken.contains(n.as_str()))
                .unwrap()
        };
        let add = Edit::AddField {
            page,
            rect,
            kind: kind.field(group),
            name: Some(name.clone()),
        };
        let edit = if rotation == 0 {
            add
        } else {
            let props = FieldProps {
                rotation: Some((index, rotation.into())),
                rect: Some((index, rect)),
                ..Default::default()
            };
            Edit::Batch {
                label: "Add form field".into(),
                edits: vec![
                    add,
                    Edit::SetFieldProps {
                        name: name.clone(),
                        props: Box::new(props),
                    },
                ],
            }
        };
        self.studio_apply(edit, cx)?;
        self.studio.placing = None;
        self.studio.selected = self
            .doc()
            .unwrap()
            .form
            .iter()
            .position(|f| f.name == name)
            .map(|field| Target {
                field,
                widget: Some(index),
            });
        self.studio_panel_top();
        Ok(())
    }

    pub(crate) fn studio_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            let compact = ui::compact_workspace(f32::from(w.viewport_size().width));
            if compact && (self.compact_inspector_open || self.compact_navigation_open) {
                self.close_compact_drawers(w, cx);
                return true;
            }
            // Only the explicit Cancel action discards detection edits.
            if self.studio.reviewing() {
                if compact {
                    self.dispatch(Command::Studio(Action::ReturnToInspector), w, cx);
                } else if self.studio.review_name.take().is_some() {
                    w.focus(&self.focus, cx);
                    cx.notify();
                } else {
                    self.dispatch(Command::TogglePanel(Panel::Tools), w, cx);
                }
                return true;
            }
            if self.studio.placing.is_some() || self.studio.selected.is_some() {
                self.dispatch(Command::Studio(Action::Cancel), w, cx);
                return true;
            }
        }
        if !self.focus.is_focused(w) || ev.keystroke.modifiers.secondary(cx) {
            return false;
        }
        if matches!(key, "enter" | "return") && self.studio.placing.is_some() {
            if let Err(error) = self.studio_place_center(cx) {
                self.error(error, w, cx);
            }
            w.prevent_default();
            cx.stop_propagation();
            return true;
        }
        if matches!(key, "delete" | "backspace") {
            if self.studio.selected.is_some() && self.studio.placing.is_none() {
                self.dispatch(Command::Studio(Action::Delete), w, cx);
            }
            return true;
        }
        let Some((f, i)) = self.studio_target() else {
            return false;
        };
        let step = if ev.keystroke.modifiers.shift {
            10.
        } else {
            1.
        };
        let delta = match key {
            "left" => [-step, 0.],
            "right" => [step, 0.],
            "up" => [0., -step],
            "down" => [0., step],
            _ => return false,
        };
        let info = &self.doc().unwrap().info.pages[self.page()];
        let original = widget_rect(info, &f.widgets[i]);
        let moved = translated(original, delta, [info.width.into(), info.height.into()]);
        if moved != original
            && let Err(err) = self.studio_move_widget(content::view_to_user(info, moved), cx)
        {
            self.error(err, w, cx);
        }
        w.prevent_default();
        cx.stop_propagation();
        true
    }

    pub(crate) fn studio_overlay(&self, page: usize, zoom: f32, studio_strip: bool) -> Vec<Div> {
        if !self.in_studio() {
            return vec![];
        }
        let Some(doc) = self.doc() else { return vec![] };
        let info = &doc.info.pages[page];
        let colors = self.colors();
        let page_size = [info.width.into(), info.height.into()];
        let active = page == self.page();
        let mut layers = vec![];
        let mut selection = None;
        let show_label = active
            && (self.studio.selected.is_some()
                || self.studio.review_name.is_some()
                || self.studio.drag.is_some());
        let mut occupied = Vec::new();
        let field_color = rgb(0x2364ce);
        let suggestion_color = rgb(0x087862);
        let can_edit =
            doc.allows_modification() && !self.studio.reviewing() && self.studio.placing.is_none();
        let editable_selection = can_edit && self.studio_editable().is_ok();
        for (field, f) in doc.form.iter().enumerate() {
            for (i, widget) in f.widgets.iter().enumerate() {
                if widget.page != Some(page) || widget.hidden {
                    continue;
                }
                let rect = widget_rect(info, widget);
                if active
                    && self.studio.selected
                        == Some(Target {
                            field,
                            widget: Some(i),
                        })
                {
                    let radio = f.kind == FormFieldKind::Radio;
                    let title = if radio {
                        format!("{} · {}", f.name, f.export_of(i).unwrap_or("Option"))
                    } else {
                        f.name.clone()
                    };
                    selection = Some((rect, title, radio));
                    continue;
                }
                if show_label {
                    occupied.push(rect);
                }
                layers.push(
                    frame(rect, zoom, field_color, false)
                        .when(f.kind == FormFieldKind::Radio, |f| f.rounded_full())
                        .when(can_edit && !f.locked(), |f| f.cursor(CursorStyle::OpenHand)),
                );
            }
        }
        if !active {
            return layers;
        }
        let mut suggestion_label = None;
        for edit in &self.studio.suggestions {
            let Edit::AddField {
                page: field_page,
                rect,
                name: Some(name),
                kind,
            } = edit
            else {
                continue;
            };
            let selected = self.studio.review_name.as_ref() == Some(name);
            let included = !self.studio.excluded.contains(name);
            if *field_page != page || !(included || selected) {
                continue;
            }
            let rect = content::user_to_view(info, *rect);
            if show_label {
                occupied.push(rect);
            }
            layers.push(
                frame(
                    rect,
                    zoom,
                    if included {
                        suggestion_color
                    } else {
                        colors.accent
                    },
                    selected,
                )
                .cursor(CursorStyle::PointingHand)
                .when(matches!(kind, NewField::Radio { .. }), |f| f.rounded_full()),
            );
            if selected && !studio_strip && suggestion_label.is_none() {
                let state = if included { "Suggested" } else { "Skipped" };
                suggestion_label = Some((rect, state, name));
            }
        }
        let labels = BadgeLayout {
            page: page_size,
            zoom,
            occupied: &occupied,
            text: self.preview.text(page),
        };
        if let Some((rect, state, name)) = suggestion_label {
            let badge = labels.label(rect, format!("{state} · {name}"), colors, false);
            layers.extend(badge.or_else(|| labels.label(rect, state.to_owned(), colors, false)));
        }
        let drag = self.studio.drag;
        let shown = match drag {
            Some(Drag {
                operation: Operation::Create(kind),
                preview,
                ..
            }) => Some((preview, kind.label().to_owned(), kind == Kind::Radio)),
            Some(drag) => selection.map(|(_, name, radio)| (drag.preview, name, radio)),
            None => selection,
        };
        if let Some((rect, name, radio)) = shown {
            let count = self.studio_overlap_count();
            let accent = if count > 0 {
                colors.danger
            } else {
                field_color
            };
            let moving = drag.is_some_and(|d| matches!(d.operation, Operation::Move));
            layers.push(
                frame(rect, zoom, accent, true)
                    .when(radio, |f| f.rounded_full())
                    .when(editable_selection, |f| {
                        f.cursor(if moving {
                            CursorStyle::ClosedHand
                        } else {
                            CursorStyle::OpenHand
                        })
                    }),
            );
            // The compact strip already identifies this field. Keep the page clear
            // except when a collision needs a warning.
            if !studio_strip || count > 0 {
                let title = if count > 0 {
                    format!(
                        "Overlaps {count} {} · {name}",
                        if count == 1 { "field" } else { "fields" }
                    )
                } else {
                    name
                };
                layers.extend(labels.label(rect, title, colors, count > 0));
            }
            if editable_selection {
                let grips = grip_centers(rect, page_size, zoom);
                if radio {
                    // Small widgets have expanded grips. Connect those corners without
                    // changing the circular field or its document bounds.
                    let [[left, top], _, [right, bottom], _] = grips;
                    layers.push(
                        div()
                            .debug_selector(|| "studio-radio-outline".into())
                            .absolute()
                            .left(px(left as f32))
                            .top(px(top as f32))
                            .w(px((right - left) as f32))
                            .h(px((bottom - top) as f32))
                            .border_1()
                            .border_color(accent),
                    );
                }
                for (index, [x, y]) in grips.into_iter().enumerate() {
                    let hit = px(GRIP_HIT_RADIUS as f32);
                    let pressed = drag
                        .is_some_and(|d| matches!(d.operation, Operation::Resize(i) if i == index));
                    layers.push(
                        div()
                            .absolute()
                            .left(px(x as f32) - hit)
                            .top(px(y as f32) - hit)
                            .size(hit * 2.)
                            .child(content::handles::resize_handle(
                                point(hit, hit),
                                accent,
                                pressed,
                            ))
                            .cursor(grip_cursor(index)),
                    );
                }
            }
        }
        layers
    }
}

fn frame(rect: Rect, zoom: f32, color: Rgba, emphasized: bool) -> Div {
    let [x, y, u, v] = rect.map(|n| n as f32 * zoom);
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(u - x))
        .h(px(v - y))
        .bg(Rgba { a: 0.1, ..color })
        .border_color(color)
        .border_1()
        .when(emphasized, |f| f.border_2())
}

struct BadgeLayout<'a> {
    page: Pos,
    zoom: f32,
    occupied: &'a [Rect],
    text: Option<&'a PageText>,
}

impl BadgeLayout<'_> {
    // Try four positions in screen pixels. Leave the paper clear when none fits.
    fn position(&self, rect: Rect, width: f32) -> Option<[f32; 2]> {
        let [x, y, right, bottom] = rect.map(|n| n as f32 * self.zoom);
        let [w, h] = self.page.map(|n| n as f32 * self.zoom);
        let left = x.min(w - width).max(0.);
        let mid = ((y + bottom) / 2. - 10.).max(0.);
        [
            [left, y - 32.],
            [right + 16., mid],
            [left, bottom + 12.],
            [x - width - 16., mid],
        ]
        .into_iter()
        .find(|&[u, v]| {
            if u < 0. || v < 0. || u + width > w || v + 20. > h {
                return false;
            }
            let region =
                [u - 2., v - 2., u + width + 2., v + 22.].map(|n| f64::from(n / self.zoom));
            !self.occupied.iter().any(|r| overlaps(*r, region))
                && !self.text.is_some_and(|text| {
                    text.glyphs
                        .iter()
                        .any(|g| overlaps(g.rect.map(f64::from), region))
                })
        })
    }

    fn label(&self, rect: Rect, title: String, colors: Colors, warning: bool) -> Option<Div> {
        let width = (title
            .chars()
            .take(38)
            .map(|c| if c.is_ascii() { 6.6 } else { 12. })
            .sum::<f32>()
            + 14.)
            .min(264.);
        let [left, top] = self.position(rect, width)?;
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .max_w(px(width))
                .h(px(20.))
                .px(px(4.))
                .squircle_frame(
                    CONTROL,
                    colors.bg,
                    if warning { colors.danger } else { colors.line },
                )
                .text_color(colors.fg)
                .text_size(px(12.))
                .line_height(px(16.))
                .truncate()
                .child(title),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{BadgeLayout, grip_centers, pick_grip};

    #[test]
    fn label_avoids_neighboring_rows_and_omits_itself_if_space_is_tight() {
        let occupied = [[24., 20., 180., 36.], [24., 70., 180., 86.]];
        let badge = BadgeLayout {
            page: [320., 200.],
            zoom: 1.,
            occupied: &occupied,
            text: None,
        };
        assert_eq!(
            badge.position([24., 44., 180., 60.], 112.),
            Some([196., 42.])
        );
        assert_eq!(badge.position([24., 44., 180., 60.], 140.), None);
    }

    #[test]
    fn small_widgets_keep_their_centers_free_to_move_between_resize_grips() {
        let rect = [25., 25., 33., 33.];
        let page = [100., 100.];
        let zoom = 0.75;
        assert_eq!(pick_grip(rect, page, zoom, [29., 29.]), None);
        for (index, center) in grip_centers(rect, page, zoom).into_iter().enumerate() {
            assert_eq!(
                pick_grip(rect, page, zoom, center.map(|p| p / f64::from(zoom))),
                Some(index)
            );
        }
    }

    #[test]
    fn edge_widgets_keep_resize_grips_inside_the_page() {
        let page = [100., 100.];
        let rect = [80., 78., 100., 100.];
        let grips = grip_centers(rect, page, 1.);
        for [x, y] in grips {
            assert!(x <= 96. && y <= 96.);
        }
        assert_eq!(pick_grip(rect, page, 1., [100., 100.]), Some(2));
    }
}
