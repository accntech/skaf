use super::*;

impl Editor {
    pub fn content_overlay(&self, page: usize, cx: &Context<Self>) -> Vec<AnyElement> {
        if self.tool == Tool::Move && page == self.page() {
            return self.component_overlays();
        }
        if page != self.page()
            || !matches!(
                self.tool,
                Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
            )
        {
            return vec![];
        }
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(page)) else {
            return vec![];
        };
        let scale = self.scale;
        if let Some(selection) = self.content.locked {
            return overlay::locked(selection.area, info, scale);
        }
        match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) => self.text_overlay(draft, info, cx),
            Some(Draft::Image(draft)) => {
                let preview = draft
                    .preview
                    .raster()
                    .filter(|_| draft.drag.is_none() && !draft.preview.checking());
                let vector = match (preview, draft.area, draft.committed()) {
                    (
                        None,
                        Some(area),
                        Some(PicturePlacement {
                            area: original,
                            target: PictureTarget::Vector(_),
                            ..
                        }),
                    ) if area != original => self
                        .preview
                        .image(page, true)
                        .map(|image| (original.bounds(), image)),
                    _ => None,
                };
                overlay::Picture {
                    area: draft.area,
                    rotatable: draft.rotatable(),
                    drag: draft.drag,
                    preview: preview.cloned(),
                    thumbnail: draft
                        .thumbnail
                        .as_ref()
                        .filter(|_| preview.is_none() || draft.area.is_none())
                        .cloned(),
                    vector,
                    overlaps: draft.area.is_some() && self.picture_overlaps(draft) > 0,
                    show_cursor: matches!(draft.source, ImageSource::New { .. })
                        && self.dialog.is_none()
                        && self.comment.is_none(),
                }
                .render(info, scale)
            }
            None => {
                let Some(items) = self.inventory().filter(|_| self.tool != Tool::QrCode) else {
                    return vec![];
                };
                let cursor =
                    if matches!(self.tool, Tool::Text | Tool::EditText) && !self.text_drag_mode() {
                        CursorStyle::IBeam
                    } else {
                        CursorStyle::OpenHand
                    };
                overlay::outlines(items.visible_bounds(info), scale, cursor)
            }
        }
    }

    pub fn content_panel(&self, cx: &Context<Self>) -> Div {
        if self.tool == Tool::Move {
            return self.component_panel(cx);
        }
        let color = self.colors();
        let line = |label: String| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(color.muted)
                .child(label)
        };
        let action =
            |id: &'static str,
             label: &'static str,
             press: fn(&mut Editor, &mut Window, &mut Context<Editor>)| {
                ::ui::inspector::panel_control(id, label, false, color, cx, press)
                    .w_full()
                    .h(px(32.))
                    .surface(color.bg, Some(color.line))
                    .child(label)
            };
        let text_tool = matches!(self.tool, Tool::Text | Tool::EditText);
        let mut side = crate::ui::section_list().text_size(px(13.));
        if let Some(selection) = self.content.locked {
            let heading = match selection.target {
                ContentTarget::Text(_) => "Locked text",
                ContentTarget::Image(_) => "Locked image",
                ContentTarget::Vector(_) => "Locked artwork",
            };
            return side
                .when(text_tool, |p| {
                    p.child(div().px(px(6.)).child(self.text_mode_controls(cx)))
                })
                .child(
                    self.pdf_group(
                        "pdf-content-locked",
                        heading,
                        col()
                            .gap(px(6.))
                            .child(line("This lock applies in Skaf.".into()))
                            .child(
                                crate::ui::labeled(
                                    "unlock-content",
                                    "lock-open",
                                    "Unlock",
                                    Command::SetContentLock(false),
                                    cx,
                                )
                                .outline()
                                .enabled(self.doc().is_some_and(Document::allows_modification)),
                            ),
                        cx,
                    ),
                );
        }
        if self.content.image_load.active() {
            return side.child(
                self.pdf_group(
                    "pdf-image-loading",
                    "Add image",
                    col()
                        .gap(px(6.))
                        .child(line("Loading the image preview…".into()))
                        .child(action("cancel-image-load", "Cancel", Self::cancel_draft)),
                    cx,
                ),
            );
        }
        match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) => {
                side = side.child(
                    div()
                        .px(px(6.))
                        .pb(px(6.))
                        .child(self.text_mode_controls(cx)),
                );
                if !self.text_drag_mode() {
                    return self.text_panel(side, draft, cx);
                }
                side = side.child(
                    col()
                        .px(px(6.))
                        .children(self.text_draft_validation(draft, cx)),
                );
            }
            Some(Draft::Image(draft)) => {
                let (section, heading) = match draft.source {
                    ImageSource::New { .. } => ("pdf-image-placement", "Place image"),
                    _ if draft.qr_code => ("pdf-qr-transform", "Transform"),
                    ImageSource::Existing(PicturePlacement {
                        target: PictureTarget::Vector(_),
                        ..
                    }) => ("pdf-artwork-transform", "Artwork transform"),
                    _ => ("pdf-image-transform", "Image transform"),
                };
                let property = |label, value: String| {
                    row()
                        .justify_between()
                        .h(px(26.))
                        .text_size(px(12.))
                        .child(div().text_color(color.muted).child(label))
                        .child(value)
                };
                let transform = if let Some(area) = draft.area {
                    let [width, height] = area.size;
                    col()
                        .child(property("Width", format!("{width:.1} pt")))
                        .child(property("Height", format!("{height:.1} pt")))
                        .when(draft.rotatable(), |group| {
                            group.child(property("Rotation", format!("{:.1}°", area.angle)))
                        })
                        .child(line(if draft.rotatable() {
                            "Drag the handles to resize or rotate.".into()
                        } else {
                            "Drag the corner handles to resize.".into()
                        }))
                } else {
                    col()
                        .gap(px(6.))
                        .child(line("Click to place or drag to set the size.".into()))
                        .child(action(
                            "place-image-center",
                            "Center on page",
                            Self::center_image,
                        ))
                };
                side = side.child(self.pdf_group(section, heading, transform, cx));
                let mut status = col().gap(px(6.)).px(px(6.)).text_size(px(12.));
                let fields = self.picture_overlaps(draft);
                if fields > 0 {
                    let message = if fields == 1 {
                        "One form field overlaps this placement.".to_owned()
                    } else {
                        format!("{fields} form fields overlap this placement.")
                    };
                    status = status.child(
                        div()
                            .text_size(px(12.))
                            .text_color(color.danger)
                            .child(message),
                    );
                }
                status = status
                    .when(draft.preview.checking(), |p| {
                        p.child(line("Updating preview…".into()))
                    })
                    .when_some(draft.preview.error().cloned(), |p, error| {
                        p.child(line(error).text_color(color.danger))
                    })
                    .when(
                        fields > 0 && draft.preview.ready() && draft.drag.is_none(),
                        |p| {
                            p.child(crate::ui::overlap_action(
                                "apply-overlapping-picture",
                                cx.listener(|editor, _, w, cx| {
                                    cx.stop_propagation();
                                    editor.apply_picture_adjustment(true, cx);
                                    editor.apply_queued_picture_nudges(w, cx);
                                }),
                            ))
                        },
                    );
                side = side.child(status);
            }
            None => {
                let mut content = col().gap(px(6.)).when_else(
                    text_tool,
                    |p| p.child(self.text_mode_controls(cx)),
                    |p| {
                        p.child(action(
                            "select-content-text",
                            "Edit existing text",
                            |editor, w, cx| editor.dispatch(Command::Mode(Tool::EditText), w, cx),
                        ))
                    },
                );
                // Page-specific hints would shift the tools below on every scroll
                // across a page boundary and again when target discovery finishes.
                let continuous = self.continuous();
                if text_tool {
                    let message = match self.inventory() {
                        None if !continuous => "Finding editable text…",
                        Some(items) if !continuous && items.blocks.is_empty() => {
                            if self.text_drag_mode() {
                                "No existing text here. Switch to Edit text to add some."
                            } else {
                                "No existing text here. Click the page to start typing."
                            }
                        }
                        _ if self.text_drag_mode() => {
                            "Click text to select it, or drag it to move it."
                        }
                        _ => {
                            "Click text to edit or blank space to type. Drag across words to select them. Click away to finish editing."
                        }
                    };
                    content = content.child(line(message.into()));
                } else if self.tool == Tool::EditImage {
                    let message = match self.inventory() {
                        None if !continuous => "Finding artwork…",
                        Some(inventory)
                            if !continuous
                                && inventory.images.len() == inventory.qr_images.len()
                                && inventory.vectors.is_empty() =>
                        {
                            "No editable artwork here. You can add an image."
                        }
                        _ => "Click an image, group or path to move or resize it.",
                    };
                    content = content.child(line(message.into()));
                }
                side = side.child(self.pdf_group(
                    "pdf-content-selection",
                    "Page content",
                    content,
                    cx,
                ));
            }
        }
        side
    }

    fn text_mode_controls(&self, cx: &Context<Self>) -> Div {
        let color = self.colors();
        ::ui::inspector::strip(color).children(
            [
                ("text-mode-edit", "Edit text", TextMode::Edit),
                ("text-mode-drag", "Drag text", TextMode::Drag),
            ]
            .map(|(id, label, mode)| {
                let selected = self.content.text_mode == mode;
                ::ui::inspector::panel_control(id, label, selected, color, cx, move |e, w, cx| {
                    e.set_text_mode(mode, w, cx);
                })
                .without_pressed_fill()
                .debug_selector(move || id.into())
                .aria_toggled(selected.into())
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .justify_center()
                .child(label)
            }),
        )
    }

    pub(super) fn text_draft_validation(
        &self,
        draft: &TextDraft,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !draft.show_validation && draft.format == FormatIntent::KeepDraft && !self.text_drag_mode() {
            return None;
        }
        let preview = &draft.preview;
        let overlap = draft.transform().is_none() && self.text_overlaps(draft);
        if !overlap && !preview.checking() && preview.error().is_none() {
            return None;
        }
        let color = self.colors();
        Some(col()
            .w_full()
            .gap(px(8.))
            .when(preview.checking(), |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color.muted)
                        .child("Updating preview…"),
                )
            })
            .when_some(preview.error().cloned(), |el, error| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color.danger)
                        .child(error),
                )
            })
            .when(overlap, |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color.danger)
                        .child("This edit may cover nearby content. Shorten the text, resize the box, or move it."),
                )
                .child(crate::ui::overlap_action(
                    "apply-overlapping-text-draft",
                    cx.listener(|editor, _, w, cx| {
                        cx.stop_propagation();
                        if matches!(editor.content.draft.as_ref(), Some(Draft::Text(d)) if d.format == FormatIntent::ApplyAfterPreview) {
                            editor.apply_text_format(true, w, cx);
                        } else {
                            editor.apply_draft(w, cx, true);
                        }
                    }),
                ))
            }))
    }
}
