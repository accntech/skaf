use super::*;

impl Editor {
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
                || self.studio.review.focused().is_some()
                || self.studio.canvas.drag().is_some());
        let mut occupied = Vec::new();
        let field_color = rgb(0x2364ce);
        let suggestion_color = rgb(0x087862);
        let can_edit =
            doc.allows_modification() && !self.studio.reviewing() && self.studio.canvas.placing().is_none();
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
        for edit in self.studio.review.suggestions() {
            let Edit::AddField {
                page: field_page,
                rect,
                name: Some(name),
                kind,
            } = edit
            else {
                continue;
            };
            let selected = self.studio.review.focused() == Some(name.as_str());
            let included = !self.studio.review.excluded(name);
            if *field_page != page || !(included || selected) {
                continue;
            }
            let rect = crate::geometry::user_to_view(info, *rect);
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
        let drag = self.studio.canvas.drag();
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
