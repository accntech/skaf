use super::*;

/// Maps worksheet offsets into the fixed and scrollable portions of one axis.
pub(super) struct PaneAxis<'a> {
    pub metrics: &'a AxisMetrics,
    pub fixed: u32,
    pub scroll: f64,
    pub scale: f64,
    pub span: Pixels,
}

impl PaneAxis<'_> {
    pub fn divider(&self) -> Pixels {
        px((self.metrics.offset_of(self.fixed) * self.scale) as f32).min(self.span)
    }

    pub fn offset_for(&self, index: u32) -> f64 {
        if index < self.fixed { 0. } else { self.scroll }
    }

    pub fn worksheet_offset_at(&self, position: Pixels) -> f64 {
        let offset = f64::from(f32::from(position)) / self.scale;
        if position < self.divider() {
            offset
        } else {
            offset + self.scroll
        }
    }

    pub fn visible(&self, padding: Pixels) -> Vec<VisibleSlot> {
        if self.fixed == 0 {
            return self
                .metrics
                .visible(self.scroll, self.scale, self.span, padding);
        }

        let divider = self.divider();
        let mut fixed = self.metrics.visible(0., self.scale, divider, px(0.));
        fixed.retain(|slot| slot.index < self.fixed);
        if divider >= self.span {
            return fixed;
        }

        fixed.extend(
            self.metrics
                .visible(self.scroll, self.scale, self.span, padding)
                .into_iter()
                .filter(|slot| slot.index >= self.fixed && slot.pos + slot.size > divider)
                .map(|mut slot| {
                    let start = slot.pos.max(divider);
                    slot.size -= start - slot.pos;
                    slot.pos = start;
                    slot
                }),
        );
        fixed
    }

    pub fn range(&self, first: u32, end: u32) -> (Pixels, Pixels) {
        let start = (self.metrics.offset_of(first) - self.offset_for(first)) * self.scale;
        let finish = (self.metrics.offset_of(end) - self.offset_for(end - 1)) * self.scale;
        let start = px(start as f32);
        let finish = px(finish as f32);
        if self.fixed == 0 || end <= self.fixed {
            return (start, finish);
        }
        let divider = self.divider();
        let start = if first >= self.fixed {
            start.max(divider)
        } else {
            start
        };
        (start, finish.max(divider))
    }

    pub fn clip(&self, fixed: bool) -> (Pixels, Pixels) {
        if fixed {
            (px(0.), self.divider())
        } else {
            (self.divider(), self.span)
        }
    }
}

pub(super) fn pane_text(clip: Bounds<Pixels>, text: Vec<AnyElement>) -> impl IntoElement {
    div()
        .absolute()
        .left(clip.left())
        .top(clip.top())
        .w(clip.size.width)
        .h(clip.size.height)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left(-clip.left())
                .top(-clip.top())
                .w(clip.right())
                .h(clip.bottom())
                .children(text),
        )
}

impl OfficeView {
    pub(in crate::render) fn freeze_sheet_at_selection(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Target::Cell(sheet, row, column)) = self.selection
            && sheet == self.index
            && (row > 0 || column > 0)
        {
            self.freeze_sheet_panes(row, column, w, cx);
        }
    }

    pub(in crate::render) fn freeze_sheet_panes(
        &mut self,
        rows: u32,
        columns: u32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let sheet = self.index;
        self.run(
            w,
            cx,
            move || Ok(book.set_frozen_panes(sheet, rows, columns)?.then_some(book)),
            move |view, result, w, cx| {
                if let (Some(book), Some(opened)) = (result, &mut view.opened) {
                    let previous = std::mem::replace(
                        &mut opened.edits,
                        crate::document::Edits::Workbook(book),
                    );
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.sheets.grid.scroll.x.set(0.);
                    view.sheets.grid.scroll.y.set(0.);
                    view.refresh_sheet_results(w, cx);
                    cx.notify();
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{AxisMetrics, OfficeView, PaneAxis, Target};
    use gpui::{
        AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, ScrollDelta, ScrollEvent,
        TestAppContext, VisualTestContext, point, px, size,
    };
    use std::{path::PathBuf, sync::Arc};

    #[test]
    fn pane_projection_clips_a_partial_body_cell_and_preserves_the_frozen_cell() {
        let metrics = AxisMetrics::uniform(20., 12);
        let axis = PaneAxis {
            metrics: &metrics,
            fixed: 1,
            scroll: 35.,
            scale: 2.,
            span: px(140.),
        };
        assert_eq!(axis.divider(), px(40.));
        assert_eq!(axis.worksheet_offset_at(px(39.)), 19.5);
        assert_eq!(axis.worksheet_offset_at(px(40.)), 55.);
        assert_eq!(axis.range(0, 1), (px(0.), px(40.)));
        assert_eq!(axis.range(2, 3), (px(40.), px(50.)));
        assert_eq!(axis.range(0, 3), (px(0.), px(50.)));
        let slots = axis.visible(px(0.));
        assert_eq!(
            slots.iter().map(|slot| slot.index).collect::<Vec<_>>(),
            [0, 2, 3, 4, 5]
        );
        assert_eq!((slots[1].pos, slots[1].size), (px(40.), px(10.)));
    }

    #[test]
    fn worksheet_frozen_panes_remain_visible_and_selectable_as_both_axes_scroll()
    -> anyhow::Result<()> {
        let output = std::env::var_os("SKAF_SHEET_FROZEN_CAPTURE").map(PathBuf::from);
        if let Some(directory) = &output {
            std::fs::create_dir_all(directory)?;
        }
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        app.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = app
            .open_window(size(px(1040.), px(680.)), |w, cx| {
                let workbook = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
                editor = Some(workbook.clone());
                cx.new(|cx| crate::Root::new(workbook, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut test = TestAppContext::single();
        test.app = app.app.clone();
        let mut view = VisualTestContext::from_window(window, &test);
        let frame = |app: &mut HeadlessAppContext, file: &str| -> anyhow::Result<()> {
            app.run_until_parked();
            app.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            if let Some(directory) = &output {
                app.capture_screenshot(window)?.save(directory.join(file))?;
            }
            Ok(())
        };

        frame(&mut app, "00-before-freeze.png")?;
        app.update_window(window, |_, w, cx| {
            editor.update(cx, |book, cx| {
                book.select(Target::Cell(0, 1, 1), w, cx);
                book.freeze_sheet_at_selection(w, cx);
            })
        })?;
        frame(&mut app, "01-frozen.png")?;
        let first = view.debug_bounds("sheet-cell-A1").unwrap();
        let body = view.debug_bounds("sheet-cell-B2").unwrap();
        assert_eq!(
            app.update(|cx| editor.read(cx).sheets.grid.scroll.frozen.get()),
            (1, 1)
        );
        let scroll_center = view.debug_bounds("office-grid-scroll").unwrap().center();
        view.simulate_event(ScrollEvent {
            position: scroll_center,
            delta: ScrollDelta::Pixels(point(px(-160.), px(-65.))),
            ..Default::default()
        });
        frame(&mut app, "02-scrolled.png")?;
        assert_eq!(view.debug_bounds("sheet-cell-A1"), Some(first));
        assert!(view.debug_bounds("sheet-cell-B2").is_none());
        let fourth = view.debug_bounds("sheet-cell-D5").unwrap();
        assert_eq!(fourth.left(), body.left());
        assert_eq!(fourth.top(), body.top());

        view.simulate_click(first.center(), Modifiers::default());
        frame(&mut app, "03-selected-frozen.png")?;
        assert_eq!(
            app.update(|cx| editor.read(cx).selection),
            Some(Target::Cell(0, 0, 0))
        );
        view.simulate_click(fourth.center(), Modifiers::default());
        frame(&mut app, "04-selected-body.png")?;
        assert_eq!(
            app.update(|cx| editor.read(cx).selection),
            Some(Target::Cell(0, 4, 3))
        );

        app.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.freeze_sheet_panes(0, 0, w, cx))
        })?;
        frame(&mut app, "05-unfrozen.png")?;
        assert_eq!(
            app.update(|cx| editor.read(cx).sheets.grid.scroll.frozen.get()),
            (0, 0)
        );
        assert!(view.debug_bounds("sheet-cell-B2").is_some());
        Ok(())
    }
}
