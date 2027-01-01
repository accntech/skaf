mod overlay;
use super::*;
use ::ui::surface::{CONTROL, SurfaceExt};

use super::placement::{
    self, Drag, GRIP_HIT_RADIUS, Operation, Pos, Rect, contains, grip_centers, overlaps, pick_grip,
    translated,
};

fn grip_cursor(index: usize) -> CursorStyle {
    if index.is_multiple_of(2) {
        CursorStyle::ResizeUpLeftDownRight
    } else {
        CursorStyle::ResizeUpRightDownLeft
    }
}

impl Editor {
    pub(crate) fn studio_cursor(&self) -> CursorStyle {
        match self.studio.canvas.drag().map(|d| d.operation) {
            Some(Operation::Move) => CursorStyle::ClosedHand,
            Some(Operation::Resize(i)) => grip_cursor(i),
            _ if self.studio.canvas.placing().is_some() => CursorStyle::Crosshair,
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
        let Some(info) = doc.info.pages.get(page) else {
            return;
        };
        if self.studio.reviewing() {
            if let Some(name) = self.studio.review.suggestions().iter().rev().find_map(|edit| {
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
                    && (!self.studio.review.excluded(name)
                        || self.studio.review.focused() == Some(name.as_str()))
                    && contains(crate::geometry::user_to_view(info, *rect), start))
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
        let (operation, original) = if let Some(kind) = self.studio.canvas.placing() {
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
                let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(page)) else {
                    return;
                };
                (Operation::Move, widget_rect(info, &field.widgets[index]))
            }
        };
        self.studio.canvas = Canvas::Dragging(Drag {
            start,
            original,
            preview: original,
            operation,
        });
        self.studio_move(ev.position, cx);
    }

    pub(crate) fn studio_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.studio.canvas.drag() else {
            return;
        };
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return;
        };
        let page = [f64::from(info.width), f64::from(info.height)];
        let preview = drag.update(
            self.position(position).map(f64::from),
            page,
            self.scale,
            self.prefs.alignment.snap(page, self.scale),
        );
        self.studio.canvas = Canvas::Dragging(Drag { preview, ..drag });
        cx.notify();
    }

    pub(crate) fn studio_up(&mut self, ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.studio_move(ev.position, cx);
        let Some(drag) = self.studio.canvas.finish_drag() else {
            return;
        };
        if drag.preview == drag.original {
            return;
        }
        let page = self.page();
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(page)) else {
            return;
        };
        let rect = crate::geometry::view_to_user(info, drag.preview);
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
            self.notice_error(error, cx);
        }
    }

    pub(super) fn studio_place_center(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let kind = self.studio.canvas.placing().context("Choose a field type first.")?;
        let doc = self.doc().context("Open a PDF first.")?;
        let info = &doc.info.pages[self.page()];
        let view = kind.centered([info.width.into(), info.height.into()]);
        self.place_field(kind, crate::geometry::view_to_user(info, view), cx)?;
        self.reveal_page_rect(view, px(18.));
        Ok(())
    }

    pub(super) fn studio_overlap_count(&self) -> usize {
        let Some(doc) = self.doc() else { return 0 };
        let page = self.page();
        let info = &doc.info.pages[page];
        let selection = self.studio.selected;
        let (rect, ignore) = if let Some(drag) = self.studio.canvas.drag() {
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
        let rotation = doc
            .info
            .pages
            .get(page)
            .context("The page is unavailable.")?
            .rotation;
        let group = self
            .studio_target()
            .map(|(f, _)| f)
            .filter(|f| kind == Kind::Radio && f.kind == FormFieldKind::Radio);
        let placement::Placement { edit, name, index } =
            placement::place(kind, page, rotation, rect, &doc.form, group);
        self.studio_apply(edit, cx)?;
        self.studio.canvas = Canvas::Idle;
        self.studio.selected = self
            .doc()
            .context("The document was closed.")?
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
            let compact = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
            if compact && self.compact_drawers.open() {
                self.close_compact_drawers(w, cx);
                return true;
            }
            // Only the explicit Cancel action discards detection edits.
            if self.studio.reviewing() {
                if compact {
                    self.dispatch(Command::Studio(Action::ReturnToInspector), w, cx);
                } else if self.studio.review.proposal_mut().is_some_and(|proposal| proposal.focused.take().is_some()) {
                    w.focus(&self.focus, cx);
                    cx.notify();
                } else {
                    self.dispatch(Command::TogglePanel(Panel::Tools), w, cx);
                }
                return true;
            }
            if self.studio.canvas.placing().is_some() || self.studio.selected.is_some() {
                self.dispatch(Command::Studio(Action::Cancel), w, cx);
                return true;
            }
        }
        if !self.focus.is_focused(w) || ev.keystroke.modifiers.secondary(cx) {
            return false;
        }
        if matches!(key, "enter" | "return") && self.studio.canvas.placing().is_some() {
            if let Err(error) = self.studio_place_center(cx) {
                self.notice_error(error, cx);
            }
            w.prevent_default();
            cx.stop_propagation();
            return true;
        }
        if matches!(key, "delete" | "backspace") {
            if self.studio.selected.is_some() && self.studio.canvas.placing().is_none() {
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
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return false;
        };
        let original = widget_rect(info, &f.widgets[i]);
        let moved = translated(original, delta, [info.width.into(), info.height.into()]);
        if moved != original
            && let Err(err) =
                self.studio_move_widget(crate::geometry::view_to_user(info, moved), cx)
        {
            self.notice_error(err, cx);
        }
        w.prevent_default();
        cx.stop_propagation();
        true
    }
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
