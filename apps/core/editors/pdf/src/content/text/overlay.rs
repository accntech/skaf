use super::*;

impl Editor {
    fn pending_deletion_overlay(
        &self,
        draft: &TextDraft,
        info: &PageInfo,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !draft.preview.checking() || draft.transform().is_some() || draft.preview.reflowed() {
            return None;
        }
        let page = self.page();
        let main = self
            .preview
            .main_ready(page)
            .then(|| self.preview.image(page, true))
            .flatten();
        let before = draft.preview.image().or(main.as_ref())?;
        let backdrop = if draft.index.is_some() {
            draft.backdrop.as_ref()?
        } else {
            main.as_ref()?
        };
        let preview = draft.deletion_preview(info, before, backdrop, cx)?;
        let backdrop = backdrop.clone();
        let suffix = preview.suffix.map(|suffix| (suffix, before.clone()));
        Some(
            div()
                .debug_selector(|| "pending-text-deletion".into())
                .absolute()
                .inset_0()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |paper, _, w, _| {
                            let [l, t, r, b] = preview.clear;
                            let clip = Bounds::new(
                                paper.origin + point(paper.size.width * l, paper.size.height * t),
                                size(paper.size.width * (r - l), paper.size.height * (b - t)),
                            );
                            let _ = w.paint_image(
                                clip,
                                paper,
                                Corners::default(),
                                backdrop.clone(),
                                0,
                                false,
                            );
                            if let Some((suffix, image)) = &suffix {
                                let offset = point(paper.size.width * suffix.offset, px(0.));
                                let shifted_page = Bounds::new(paper.origin - offset, paper.size);
                                let shifted_clip = Bounds::new(
                                    paper.origin
                                        + point(
                                            paper.size.width * suffix.left,
                                            paper.size.height * t,
                                        )
                                        - offset,
                                    size(
                                        paper.size.width * (r - suffix.left),
                                        paper.size.height * (b - t),
                                    ),
                                );
                                let _ = w.paint_image(
                                    shifted_clip,
                                    shifted_page,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                );
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
                .into_any_element(),
        )
    }

    pub(in crate::content) fn text_overlay(
        &self,
        d: &TextDraft,
        info: &PageInfo,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut result = Vec::new();
        let z = self.scale;
        let pt = 1. / f64::from(z.max(0.1));
        let area = d.visible_area();
        let rect = area.rect();
        let drag_mode = self.text_drag_mode();
        let accent = if (d.show_validation || d.format == FormatIntent::ApplyAfterPreview || drag_mode)
            && (d.preview.error().is_some() || self.text_overlaps(d))
        {
            rgb(0xb93829)
        } else {
            rgb(0x116cca)
        };
        let deletion = (!drag_mode)
            .then(|| self.pending_deletion_overlay(d, info, cx))
            .flatten();
        if let Some(img) = d.preview.image() {
            result.push(page_preview(img.clone()));
        }
        let draw_handles = |result: &mut Vec<AnyElement>| {
            area.draw(
                z,
                [info.width.into(), info.height.into()],
                accent,
                d.transform(),
                false,
                result,
            );
        };
        if drag_mode {
            draw_handles(&mut result);
            return result;
        }
        result.extend(deletion);
        let move_box = d.transform().is_some();
        let band_element = move |band: Rect, color: Rgba| {
            gpui::canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let pos = |p| {
                        let [x, y] = area.world(p);
                        b.origin + point(px(x as f32 * z), px(y as f32 * z))
                    };
                    let [a, b, c, d] = corners(band);
                    let mut path = PathBuilder::fill();
                    path.move_to(pos(a));
                    for p in [b, d, c] {
                        path.line_to(pos(p));
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        w.paint_path(path, color);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element()
        };
        let input = d.input.read(cx);
        let selection = input.selected_range();
        let value = input.value();
        let size = d.style.size.unwrap_or(d.source.size).max(4.);
        let mut cursor = caret(&d.glyphs, &value, input.cursor(), rect, size);
        if !move_box && !selection.is_empty() {
            // Coalesce adjacent character boxes into one translucent band per visual row.
            let mut bands: Vec<Rect> = vec![];
            for cell in d
                .glyphs
                .iter()
                .filter(|cell| cell.bytes.start < selection.end && cell.bytes.end > selection.start)
            {
                let [x, y, right, bottom] = cell.rect;
                if let Some(row) = bands.last_mut()
                    && (row[1] + row[3] - y - bottom).abs() < size * 0.8
                    && x <= row[2] + size
                {
                    *row = [
                        row[0].min(x),
                        row[1].min(y),
                        row[2].max(right),
                        row[3].max(bottom),
                    ];
                } else {
                    bands.push(cell.rect);
                }
            }
            for band in bands {
                result.push(band_element(band, rgba(0x207ddd50)))
            }
        } else if !move_box {
            cursor[2] = cursor[0] + pt * 1.7;
            result.push(band_element(cursor, rgb(0x0669cc)));
        }
        draw_handles(&mut result);
        let cursor = area.world([cursor[0], cursor[1]]);
        // Place the native input target at the insertion point for text services.
        // Its keyboard events update the rendered PDF rather than painting a second box.
        result.push(
            div()
                .id("pdf-text-editor")
                .absolute()
                .left(px((cursor[0] as f32) * z))
                .top(px((cursor[1] as f32) * z))
                .w(px(1.))
                .h(px(1.))
                .opacity(0.)
                .overflow_hidden()
                .when(
                    !self.doc().is_some_and(|doc| doc.allows_copying()),
                    |node| {
                        node.capture_action(|_: &gpui_component::input::Copy, _, cx| {
                            cx.stop_propagation()
                        })
                        .capture_action(
                            |_: &gpui_component::input::Cut, _, cx| cx.stop_propagation(),
                        )
                    },
                )
                .capture_key_down(cx.listener(|editor, ev: &KeyDownEvent, w, cx| {
                    if ev.keystroke.key == "escape"
                        || (ev.keystroke.key == "enter" && ev.keystroke.modifiers.secondary(cx))
                    {
                        editor.content_key(ev, w, cx);
                        w.prevent_default();
                    }
                }))
                .child(
                    Textarea::new(&d.input)
                        .aria_label("Text on page")
                        .tab_index(0)
                        .w(px((area.size[0] as f32 * z).max(60.)))
                        .text_size(px((size as f32 * z).max(6.)))
                        .h(px(44.)),
                )
                .into_any_element(),
        );
        result
    }
}
