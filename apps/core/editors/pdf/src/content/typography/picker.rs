use super::*;
use ::ui::choice;

impl Editor {
    fn set_font_picker_open(&mut self, open: bool, w: &mut Window, cx: &mut Context<Self>) {
        let page = self.page();
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let inspector = &mut draft.inspector;
        if !open {
            if inspector.open_panel == InspectorPanel::FontPicker {
                inspector.open_panel = InspectorPanel::Closed;
                cx.notify();
            }
            return;
        }
        inspector.open_panel = InspectorPanel::FontPicker;
        cx.notify();
        inspector
            .search
            .update(cx, |input, cx| input.select_all(w, cx));
        if let Some(request) = self.content.fonts.begin() {
            let work = cx.background_spawn(async {
                text_fonts::discover(&text_fonts::installed_directories())
            });
            cx.spawn(async move |editor, cx| {
                let fonts = work.await;
                let _ = editor.update(cx, |editor, cx| {
                    if editor.content.fonts.finish(&request, fonts) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let id = draft.input.entity_id();
        if matches!(inspector.page_catalog, PageCatalog::Unrequested) {
            inspector.page_catalog = PageCatalog::Scanning(Vec::new());
            if let Some(job) = self
                .doc()
                .and_then(|doc| doc.text_editor_font_choices_job(page))
            {
                let work = cx.background_spawn(async move { job() });
                cx.spawn(async move |editor, cx| {
                    let fonts = work.await;
                    let _ = editor.update(cx, |editor, cx| {
                        editor.receive_page_fonts(id, fonts, cx);
                    });
                })
                .detach();
            } else {
                self.receive_page_fonts(id, Vec::new(), cx);
            }
        }
    }

    pub(super) fn toggle_text_colors(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        draft.inspector.open_panel = if draft.inspector.open_panel == InspectorPanel::Colors {
            InspectorPanel::Closed
        } else {
            InspectorPanel::Colors
        };
        sync_properties(draft, w, cx);
        cx.notify();
    }

    pub(super) fn receive_page_fonts(
        &mut self,
        id: gpui::EntityId,
        fonts: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(Draft::Text(draft)) = self.content.draft.as_mut()
            && draft.input.entity_id() == id
            && draft.inspector.page_catalog.scanning()
        {
            draft.inspector.page_catalog = PageCatalog::Ready(fonts);
            cx.notify();
        }
    }

    fn choose_font(&mut self, choice: FontChoice, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        if draft.inspector.face_load.loading() {
            return;
        }
        if draft.inspector.open_panel == InspectorPanel::FontPicker {
            draft.inspector.open_panel = InspectorPanel::Closed;
        }
        draft.inspector.face_load = FaceLoad::Idle;
        cx.notify();
        let change = match choice {
            FontChoice::Original => FormatChange::OriginalFont,
            FontChoice::Standard(family) => FormatChange::StandardFamily(family),
            FontChoice::Resource(name) => FormatChange::Resource(name),
            FontChoice::Installed(font) => {
                let input = draft.input.read(cx);
                let value = input.value();
                let selection = input.selected_range();
                let id = draft.input.entity_id();
                draft.inspector.face_load = FaceLoad::Loading { draft: id };
                let work = cx.background_spawn(async move {
                    if !std::fs::metadata(&font.path)?.is_file() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "Expected a font file.",
                        ));
                    }
                    let file = File::open(&font.path)?;
                    let mut bytes = Vec::new();
                    file.take(FONT_FILE_LIMIT + 1).read_to_end(&mut bytes)?;
                    if bytes.len() as u64 > FONT_FILE_LIMIT {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "The font exceeds 16 MiB.",
                        ));
                    }
                    Ok((font, bytes))
                });
                cx.spawn_in(w, async move |editor, cx| {
                    let result = work.await;
                    let _ = cx.update(|w, cx| {
                        editor.update(cx, |editor, cx| {
                            let Some(Draft::Text(draft)) = editor.content.draft.as_mut() else {
                                return;
                            };
                            if !matches!(draft.inspector.face_load, FaceLoad::Loading { draft: active } if active == id) {
                                return;
                            }
                            draft.inspector.face_load = FaceLoad::Idle;
                            if draft.input.read(cx).value() != value {
                                draft.inspector.face_load = FaceLoad::Failed(
                                    "Text changed while the font loaded. Choose the font again."
                                        .into(),
                                );
                                cx.notify();
                                return;
                            }
                            match result {
                                Ok((font, bytes)) => {
                                    let name = format!("local-font:{}", draft.imports.len());
                                    draft
                                        .inspector
                                        .page_catalog
                                        .add_resource((name.clone(), font.face));
                                    draft.imports.push((name.clone(), Arc::new(bytes)));
                                    editor.change_format(
                                        FormatChange::Resource(name),
                                        Some(selection),
                                        w,
                                        cx,
                                    );
                                }
                                Err(error) => {
                                    draft.inspector.face_load =
                                        FaceLoad::Failed(format!("Could not load font. {error}"));
                                    cx.notify();
                                }
                            }
                        })
                    });
                })
                .detach();
                return;
            }
        };
        self.change_format(change, None, w, cx);
    }
}

impl Editor {
    pub(super) fn font_picker(
        &self,
        draft: &TextDraft,
        title: String,
        current: &FontChoice,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = self.colors();
        let inspector = &draft.inspector;
        let editor = cx.weak_entity();
        let id = inspector.search.entity_id();
        let width = inspector.picker_width.clone();
        let open = inspector.open_panel == InspectorPanel::FontPicker;
        let popup = Popover::new(("font-picker", id))
            .w_full()
            .anchor(Anchor::TopRight)
            .offset(choice::OFFSET)
            .open(open)
            .track_focus(&inspector.search.read(cx).focus_handle(cx))
            .trigger_with(move |open, _, _| {
                ::ui::control("content-font", format!("Font · {title}"), c)
                    .without_pressed_fill()
                    .debug_selector(|| "content-font".into())
                    .w_full()
                    .h(px(32.))
                    .px(choice::TRIGGER_PADDING)
                    .text_size(px(13.))
                    .gap(px(4.))
                    .justify_between()
                    .aria_expanded(open)
                    .surface(if open { c.hover } else { c.bg }, Some(c.line))
                    .child(
                        div()
                            .debug_selector(|| "content-font-label".into())
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(title),
                    )
                    .child(icon("chevron-down", 14.).text_color(c.muted))
                    .into_any_element()
            })
            .on_open_change(move |open, w, cx| {
                let _ = editor.update(cx, |editor, cx| editor.set_font_picker_open(*open, w, cx));
            })
            .when(open, |picker| {
                let catalog = self.font_catalog(draft, current, cx);
                picker.content(move |_, _, _| catalog)
            });
        div()
            .w_full()
            .on_children_prepainted(move |children, w, _| {
                if let Some(bounds) = children.first()
                    && width.replace(bounds.size.width) != bounds.size.width
                    && open
                {
                    w.refresh();
                }
            })
            .child(popup)
    }

    fn font_catalog(
        &self,
        draft: &TextDraft,
        current: &FontChoice,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = self.colors();
        let state = &draft.inspector;
        let rows = font_catalog::search(
            &state.search.read(cx).value(),
            state.page_catalog.fonts(),
            self.content.fonts.fonts(),
            state.page_catalog.scanning(),
        );
        let group_label = |label: &'static str| {
            div()
                .px(px(5.))
                .py(px(4.))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.muted)
                .child(label)
        };
        let button = |group: &'static str, index: usize, title: String, choice: FontChoice| {
            let selected = match (current, &choice) {
                (FontChoice::Original, FontChoice::Original) => true,
                (FontChoice::Standard(a), FontChoice::Standard(b)) => a == b,
                (FontChoice::Resource(a), FontChoice::Resource(b)) => a == b,
                _ => false,
            };
            panel_control(
                (group, index),
                title.clone(),
                false,
                c,
                cx,
                move |s, w, cx| s.choose_font(choice.clone(), w, cx),
            )
            .debug_selector(move || format!("{group}-{index}"))
            .aria_selected(selected)
            .map(|row| choice::option(row, selected, cx))
            .h(choice::ROW_HEIGHT)
            .child(
                div()
                    .debug_selector(move || format!("{group}-{index}-label"))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(title),
            )
            .child(choice::check(selected))
        };
        let mut items = col()
            .id("font-options")
            .gap(choice::GAP)
            .max_h(px(232.))
            .overflow_y_scroll();
        for row in rows {
            items = match row {
                Row::Label(label) => items.child(group_label(label)),
                Row::Face {
                    index,
                    title,
                    choice,
                } => {
                    let group = match &choice {
                        FontChoice::Original => "font-original",
                        FontChoice::Standard(_) => "font-standard",
                        FontChoice::Resource(_) => "font-embedded",
                        FontChoice::Installed(_) => "font-installed",
                    };
                    items.child(button(group, index, title, choice))
                }
            };
        }
        choice::panel(cx)
            .id("font-catalog")
            .debug_selector(|| "font-catalog".into())
            .w(state.picker_width.get().max(px(224.)))
            .child(::ui::field(&state.search, false, |input| {
                ::ui::input_height(input, px(32.))
                    .aria_label("Search fonts")
                    .text_size(::ui::SEARCH_TEXT_SIZE)
                    .prefix(icon("search", 16.).text_color(c.muted))
                    .cleanable(true)
            }))
            .child(::ui::smooth_scroll(items))
    }
}
