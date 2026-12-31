mod view;

use std::path::Path;
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Result, anyhow};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, TextareaState};
use skaf_slides_engine::{
    DeckCraftPreview, Geometry, PictureFormat, ShapeBounds, SlideCommand, SlideLayout, SlideShape,
};
use ui::InputState;

use crate::{
    OfficeView,
    document::{self, Projection, Target},
    slide_canvas::CanvasAction,
};

const EMU_PER_INCH: f64 = 914_400.;
const MAX_PICTURE_BYTES: u64 = 8 << 20;
const PREVIEW_BYTES: usize = 24 << 20;

enum SlideExport {
    Png(usize),
    Pdf,
}

fn new_object_bounds(layout: &SlideLayout) -> ShapeBounds {
    ShapeBounds {
        x: (layout.size.width_emu / 4) as i64,
        y: (layout.size.height_emu / 4) as i64,
        width: (layout.size.width_emu / 2).max(1),
        height: (layout.size.height_emu / 2).max(1),
    }
}

pub(crate) struct SlidesChrome {
    pub(crate) inline: Option<u32>,
    bounds: [Entity<InputState>; 4],
    previews: BTreeMap<usize, SlideLayout>,
    preview_task: Option<Task<()>>,
    menu_slide: Option<usize>,
    format_menu: Option<&'static str>,
    layout_open: Option<bool>,
    layouts: Vec<skaf_slides_engine::SlideLayoutChoice>,
    notes: Entity<TextareaState>,
    notes_baseline: String,
    notes_ready: bool,
    notes_recovered: Option<String>,
    notes_visible: bool,
    show_sorter: bool,
    pub(crate) show_find: bool,
    show_text_list: bool,
    query: Entity<InputState>,
    playing: bool,
    presentation_fullscreen: bool,
    show_render: Option<Task<()>>,
    show_document: Option<(u64, Arc<DeckCraftPreview>)>,
    show_image: Option<(usize, Arc<Image>)>,
    pub(crate) zoom: f32,
}

impl SlidesChrome {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<OfficeView>) -> Self {
        let bounds = std::array::from_fn(|index| {
            let input = cx.new(|cx| InputState::new(window, cx));
            cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.apply_slide_geometry(index, window, cx);
                }
            })
            .detach();
            input
        });
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find a tool"));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        let notes = cx.new(|cx| TextareaState::new(window, cx).placeholder("Add speaker notes"));
        cx.subscribe_in(&notes, window, |view, _, event, window, cx| match event {
            InputEvent::Blur => view.apply_slide_notes(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        Self {
            inline: None,
            bounds,
            previews: BTreeMap::new(),
            preview_task: None,
            menu_slide: None,
            format_menu: None,
            layout_open: None,
            layouts: Vec::new(),
            notes,
            notes_baseline: String::new(),
            notes_ready: false,
            notes_recovered: None,
            notes_visible: false,
            show_sorter: false,
            show_find: false,
            show_text_list: false,
            query,
            playing: false,
            presentation_fullscreen: false,
            show_render: None,
            show_document: None,
            show_image: None,
            zoom: 1.,
        }
    }

    pub(crate) fn focused_input(&self, window: &Window, cx: &App) -> bool {
        self.query.read(cx).focus_handle(cx).is_focused(window)
            || self.notes.read(cx).focus_handle(cx).is_focused(window)
            || self
                .bounds
                .iter()
                .any(|field| field.read(cx).focus_handle(cx).is_focused(window))
    }
}

impl OfficeView {
    fn export_slides(&mut self, export: SlideExport, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(edits) = self.opened.as_ref().map(|opened| opened.edits.clone()) else {
            return;
        };
        let title = self.tab_name();
        let stem = Path::new(&title)
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("Presentation");
        let (name, format) = match export {
            SlideExport::Png(slide) => (format!("{stem} — slide {}.png", slide + 1), "png"),
            SlideExport::Pdf => (format!("{stem}.pdf"), "pdf"),
        };
        let title = stem.to_owned();
        let directory = self
            .tab_path()
            .and_then(Path::parent)
            .unwrap_or(Path::new("."));
        let destination = desktop_shell::file_picker::save(window, cx, directory, &name);
        self.busy = true;
        self.status = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = destination.await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.busy = false;
                    match result {
                        Ok(Some(path)) => view.run(
                            window,
                            cx,
                            move || {
                                let preview = DeckCraftPreview::open(&edits.encode()?)?;
                                let bytes = match export {
                                    SlideExport::Png(slide) => {
                                        preview.render_png(slide, 1920, 1080)?
                                    }
                                    SlideExport::Pdf => preview.export_pdf(title)?,
                                };
                                document::save_slide_export(path, format, &bytes)
                            },
                            |view, path, _, _| {
                                view.status = Some((false, format!("Exported {}", path.display())))
                            },
                        ),
                        Ok(None) => {}
                        Err(error) => view.status = Some((true, error.to_string())),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn slide_layout(&self) -> Option<&SlideLayout> {
        match &self.opened.as_ref()?.contents {
            document::Contents::Slides { layout } => layout.as_ref(),
            document::Contents::Workbook { .. } => None,
        }
    }

    pub(crate) fn refresh_slide_thumbnails(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.playing {
            self.render_deckcraft_slide(window, cx);
            return;
        }
        let Some(edits) = self.opened.as_ref().map(|opened| &opened.edits) else {
            return;
        };
        let Some(deck) = edits.presentation() else {
            return;
        };
        let total = deck.slides().len();
        let index = self.index;
        let revision = self.history.revision();
        let edits = edits.clone();
        let existing = self.slide_layout().cloned();
        let refresh_notes = self.slides.notes_visible;
        self.slides.previews.clear();
        if let Some(layout) = existing {
            self.slides.previews.insert(index, layout);
        }
        self.slides.preview_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    let mut layouts = BTreeMap::new();
                    let mut bytes = 0usize;
                    for slide in index.saturating_sub(5)..total.min(index.saturating_add(11)) {
                        if slide == index {
                            continue;
                        }
                        if let Ok(Projection::Slide(Some(layout))) = edits.project(slide) {
                            bytes = bytes.saturating_add(
                                layout
                                    .shapes
                                    .iter()
                                    .filter_map(|shape| shape.picture.as_ref())
                                    .map(|picture| picture.data.bytes.len())
                                    .sum::<usize>(),
                            );
                            if bytes > PREVIEW_BYTES {
                                break;
                            }
                            layouts.insert(slide, layout);
                        }
                    }
                    let metadata = edits.recovery_base(&[]);
                    let choices = skaf_slides_engine::slide_layout_choices(metadata, index)
                        .unwrap_or_default();
                    let notes =
                        refresh_notes.then(|| skaf_slides_engine::speaker_notes(metadata, index));
                    (layouts, choices, notes)
                })
                .await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    if view.index == index && view.history.revision() == revision {
                        let (layouts, choices, notes) = result;
                        view.slides.previews.extend(layouts);
                        view.slides.layouts = choices;
                        if let Some(result) = notes {
                            match result {
                                Ok(notes)
                                    if !view.slides.notes_ready
                                        || !view.slide_notes_changed(cx) =>
                                {
                                    view.slides.notes_baseline = notes.clone();
                                    view.slides.notes_ready = true;
                                    let value = view.slides.notes_recovered.take().unwrap_or(notes);
                                    view.slides
                                        .notes
                                        .update(cx, |input, cx| input.set_value(value, window, cx));
                                }
                                Ok(_) => {}
                                Err(error) => view.status = Some((true, error.to_string())),
                            }
                        }
                        cx.notify();
                    }
                })
            });
        }));
    }

    pub(crate) fn clear_slide_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.notes_visible {
            self.slides.notes_ready = false;
            self.slides.notes_baseline.clear();
            self.slides
                .notes
                .update(cx, |notes, cx| notes.set_value("", window, cx));
        }
    }

    fn apply_slide_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.notes_ready
            && !self.busy
            && let Some(notes) = self.pending_slide_notes(cx)
        {
            self.slide_command(
                SlideCommand::SetNotes {
                    slide: self.index,
                    text: notes,
                },
                window,
                cx,
            );
        }
    }

    pub(crate) fn slide_notes_changed(&self, cx: &App) -> bool {
        self.slides.notes_recovered.is_some()
            || (self.slides.notes_ready
                && self.slides.notes_visible
                && self.slides.notes.read(cx).value().as_str() != self.slides.notes_baseline)
    }

    pub(crate) fn pending_slide_notes(&self, cx: &App) -> Option<String> {
        self.slides.notes_recovered.clone().or_else(|| {
            self.slide_notes_changed(cx)
                .then(|| self.slides.notes.read(cx).value().to_string())
        })
    }

    pub(crate) fn restore_slide_notes(
        &mut self,
        notes: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slide_layout().is_some() {
            self.slides.notes_visible = true;
            self.clear_slide_notes(window, cx);
            self.slides.notes_recovered = Some(notes);
        }
    }

    fn slide_command(
        &mut self,
        command: SlideCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let notes = if let SlideCommand::SetNotes { text, .. } = &command {
            Some(text.clone())
        } else {
            None
        };
        let keep_shape = matches!(
            &command,
            SlideCommand::ApplyLayout { .. } | SlideCommand::SetNotes { .. }
        );
        let selected = keep_shape.then_some(self.selected_shape).flatten();
        self.run_slide_command(window, cx, move || Ok(command), notes, selected);
    }

    fn run_slide_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        command: impl FnOnce() -> Result<SlideCommand> + Send + 'static,
        notes: Option<String>,
        selected: Option<u32>,
    ) {
        if notes.is_none() && !self.allow_navigation(cx) {
            return;
        }
        if notes.is_some() && (self.busy || self.draft_changed(cx)) {
            return;
        }
        let Some(edits) = self.opened.as_ref().map(|opened| opened.edits.clone()) else {
            return;
        };
        self.run(
            window,
            cx,
            move || {
                let (edits, result) = edits.apply_slide_command(command()?)?;
                let projection = edits.project(result.slide)?;
                Ok((edits, result.slide, projection, result.shape.or(selected)))
            },
            move |view, (edits, index, projection, selected), window, cx| {
                if let Some(opened) = &mut view.opened {
                    let old = std::mem::replace(&mut opened.edits, edits);
                    let weight = old.snapshot_weight();
                    view.history.apply(old, weight);
                    view.index = index;
                    view.selected_shape = selected;
                    view.clear_selection(window, cx);
                    view.set_projection(projection);
                    if let Some(notes) = notes {
                        view.slides.notes_baseline = notes;
                        view.slides.notes_ready = true;
                    } else {
                        view.clear_slide_notes(window, cx);
                    }
                    view.sync_slide_geometry(window, cx);
                    view.refresh_slide_thumbnails(window, cx);
                }
            },
        );
    }

    fn insert_slide_shape(
        &mut self,
        geometry: Geometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.slide_layout().map(new_object_bounds) else {
            return;
        };
        self.slide_command(
            SlideCommand::InsertShape {
                slide: self.index,
                bounds,
                geometry,
            },
            window,
            cx,
        );
        self.show_all_tools = false;
    }

    fn choose_slide_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(bounds) = self.slide_layout().map(new_object_bounds) else {
            return;
        };
        let files = desktop_shell::file_picker::choose(
            window,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Insert picture".into()),
            },
            Some(("Picture", vec!["png", "jpg", "jpeg"])),
        );
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = files.await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.busy = false;
                    match result {
                        Ok(Some(paths)) => {
                            if let Some(path) = paths.into_iter().next() {
                                let slide = view.index;
                                view.run_slide_command(
                                    window,
                                    cx,
                                    move || {
                                        let data: Arc<[u8]> =
                                            document::read_local(&path, MAX_PICTURE_BYTES)?.into();
                                        let format = if path
                                            .extension()
                                            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                                        {
                                            PictureFormat::Png
                                        } else {
                                            PictureFormat::Jpeg
                                        };
                                        Ok(SlideCommand::InsertPicture {
                                            slide,
                                            bounds,
                                            format,
                                            data,
                                        })
                                    },
                                    None,
                                    None,
                                );
                                view.show_all_tools = false;
                            }
                        }
                        Ok(None) => {}
                        Err(error) => view.status = Some((true, error.to_string())),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub(crate) fn slide_canvas_action(
        &mut self,
        action: CanvasAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            CanvasAction::Select(id) => {
                if self.allow_navigation(cx) {
                    self.clear_selection(window, cx);
                    self.selected_shape = Some(id);
                    self.sync_slide_geometry(window, cx);
                    cx.notify();
                }
            }
            CanvasAction::Edit(id) => self.begin_slide_text(id, window, cx),
            CanvasAction::Bounds(id, bounds) => {
                if self
                    .selected_slide_shape()
                    .is_some_and(|shape| shape.id == id && shape.bounds == bounds)
                {
                    return;
                }
                self.selected_shape = Some(id);
                self.change_shape(id, |_| bounds.into(), window, cx);
            }
        }
    }

    fn begin_slide_text(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.inline == Some(id) || !self.allow_navigation(cx) {
            return;
        }
        let Some(edits) = self.opened.as_ref().map(|opened| opened.edits.clone()) else {
            return;
        };
        let slide = self.index;
        if let Some(target) = edits.inserted_text_target(slide, id) {
            self.open_slide_input(id, target, window, cx);
        } else {
            self.run(
                window,
                cx,
                move || {
                    Ok(edits
                        .slide_editor()
                        .ok_or_else(|| anyhow!("Open a presentation first."))?
                        .shape_paragraph_indices(slide, id)?
                        .into_iter()
                        .next())
                },
                move |view, paragraph, window, cx| {
                    if let Some(paragraph) = paragraph {
                        view.open_slide_input(id, Target::Paragraph(slide, paragraph), window, cx);
                    } else {
                        view.status = Some((
                            false,
                            "This object has no editable text. Insert a text box to add text."
                                .to_owned(),
                        ));
                    }
                },
            );
        }
    }

    pub(crate) fn open_slide_input(
        &mut self,
        id: u32,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(target, window, cx);
        self.selected_shape = Some(id);
        self.slides.inline = Some(id);
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        self.sync_slide_geometry(window, cx);
        cx.notify();
    }

    pub(crate) fn restore_slide_input(
        &mut self,
        target: Target,
        shape: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(target, Target::Paragraph(..) | Target::TextBox(..)) {
            return;
        }
        let shape = shape.or_else(|| match target {
            Target::TextBox(index, id) => self.opened.as_ref()?.edits.inserted_shape_id(index, id),
            _ => None,
        });
        if let Some(id) = shape.filter(|id| {
            self.slide_layout()
                .is_some_and(|layout| layout.shapes.iter().any(|shape| shape.id == *id))
        }) {
            self.selected_shape = Some(id);
            self.slides.inline = Some(id);
            self.sync_slide_geometry(window, cx);
        } else {
            self.slides.show_text_list = true;
            self.show_inspector = true;
            self.show_all_tools = false;
        }
    }

    pub(crate) fn finish_slide_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.draft_changed(cx) {
            self.apply_input(window, cx);
        } else {
            self.cancel_slide_edit(window, cx);
        }
    }

    pub(crate) fn cancel_slide_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.inline.take().is_some() {
            self.revert_draft(window, cx);
            window.focus(&self.focus, cx);
        } else if self.slides.playing {
            self.clear_slide_show();
            if self.take_slide_show_fullscreen() && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.refresh_slide_thumbnails(window, cx);
            cx.notify();
        } else if self.slides.show_find {
            self.slides.show_find = false;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn clear_slide_show(&mut self) {
        self.slides.playing = false;
        self.slides.show_render = None;
        self.slides.show_document = None;
        self.slides.show_image = None;
    }

    pub(crate) fn take_slide_show_fullscreen(&mut self) -> bool {
        std::mem::take(&mut self.slides.presentation_fullscreen)
    }

    fn render_deckcraft_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edits) = self.opened.as_ref().map(|opened| opened.edits.clone()) else {
            return;
        };
        let index = self.index;
        let count = self.tab_count();
        let revision = self.history.revision();
        let cached = self
            .slides
            .show_document
            .as_ref()
            .filter(|(key, _)| *key == revision)
            .map(|(_, preview)| preview.clone());
        self.slides.show_image = None;
        self.slides.show_render = Some(cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    let preview = match cached {
                        Some(preview) => preview,
                        None => Arc::new(DeckCraftPreview::open(&edits.encode()?)?),
                    };
                    if preview.slide_count() != count {
                        return Ok::<_, anyhow::Error>((preview, None));
                    }
                    let png = preview.render_png(index, 1600, 1200).ok();
                    Ok((preview, png))
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.slides.playing
                    && view.index == index
                    && view.history.revision() == revision
                    && let Ok((preview, png)) = result
                {
                    view.slides.show_document = Some((revision, preview));
                    view.slides.show_image =
                        png.map(|png| (index, Arc::new(Image::from_bytes(ImageFormat::Png, png))));
                    cx.notify();
                }
            });
        }));
    }

    fn selected_slide_shape(&self) -> Option<&SlideShape> {
        let id = self.selected_shape?;
        self.slide_layout()?
            .shapes
            .iter()
            .find(|shape| shape.id == id)
    }

    pub(crate) fn sync_slide_geometry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_shape.is_some() && self.selected_slide_shape().is_none() {
            self.selected_shape = None;
        }
        let values = self
            .selected_slide_shape()
            .map(|shape| {
                let bounds = shape.bounds;
                [
                    bounds.x as f64,
                    bounds.y as f64,
                    bounds.width as f64,
                    bounds.height as f64,
                ]
                .map(|value| format!("{:.2}", value / EMU_PER_INCH))
            })
            .unwrap_or_default();
        for (field, value) in self.slides.bounds.iter().zip(values) {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn apply_slide_geometry(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_shape else {
            return;
        };
        let raw = self.slides.bounds[field].read(cx).value();
        let value = raw
            .trim()
            .parse::<f64>()
            .ok()
            .map(|value| (value * EMU_PER_INCH).round())
            .filter(|value| value.is_finite() && value.abs() < 1e12 && (field < 2 || *value > 0.));
        let Some(value) = value else {
            self.status = Some((true, "Enter a valid measurement in inches.".into()));
            cx.notify();
            return;
        };
        self.change_shape(
            id,
            |mut bounds| {
                match field {
                    0 => bounds.x = value as i64,
                    1 => bounds.y = value as i64,
                    2 => bounds.width = value as u64,
                    _ => bounds.height = value as u64,
                }
                bounds
            },
            window,
            cx,
        );
    }

    pub(crate) fn find_slide_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slide_layout().is_none() {
            return;
        }
        self.slides.show_find = !self.slides.show_find;
        if self.slides.show_find {
            self.slides.query.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }
}
