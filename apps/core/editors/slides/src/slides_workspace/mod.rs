mod view;

use std::path::Path;
use std::{collections::BTreeMap, rc::Rc, sync::Arc};

use anyhow::{Result, anyhow};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, TextareaState};
use skaf_slides_engine::{
    DeckCraftPreview, Geometry, PictureFormat, ShapeBounds, SlideCommand, SlideLayout, SlideShape,
};
use ui::InputState;

use crate::{
    Activity, OfficeView,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayoutPicker {
    Closed,
    AddSlide,
    ChangeLayout,
}

impl LayoutPicker {
    fn set_open(&mut self, picker: Self, open: bool) {
        if open {
            *self = picker;
        } else if *self == picker {
            *self = Self::Closed;
        }
    }
}

#[cfg(test)]
mod layout_picker_tests {
    use super::LayoutPicker;

    #[test]
    fn closing_an_inactive_layout_picker_preserves_the_active_picker() {
        let mut picker = LayoutPicker::Closed;
        picker.set_open(LayoutPicker::AddSlide, true);
        picker.set_open(LayoutPicker::ChangeLayout, true);
        picker.set_open(LayoutPicker::AddSlide, false);
        assert!(picker == LayoutPicker::ChangeLayout);
        picker.set_open(LayoutPicker::ChangeLayout, false);
        assert!(picker == LayoutPicker::Closed);
    }
}

pub(crate) struct SlidesChrome {
    pub(crate) inline: Option<u32>,
    bounds: [Entity<InputState>; 4],
    thumbnails: Thumbnails,
    menu_slide: Option<usize>,
    format_menu: Option<&'static str>,
    layout_picker: LayoutPicker,
    layouts: Vec<skaf_slides_engine::SlideLayoutChoice>,
    notes: SpeakerNotes,
    show_sorter: bool,
    pub(crate) show_find: bool,
    show_text_list: bool,
    query: Entity<InputState>,
    playback: Playback,
    presentation_fullscreen: FullscreenOrigin,
    pub(crate) zoom: f32,
}

#[derive(Clone)]
struct ThumbnailRequest {
    index: usize,
    revision: u64,
    identity: Rc<()>,
}

enum Thumbnails {
    Empty,
    Loading {
        request: ThumbnailRequest,
        layouts: BTreeMap<usize, SlideLayout>,
        _task: Task<()>,
    },
    Loaded(BTreeMap<usize, SlideLayout>),
}

impl Thumbnails {
    fn layout(&self, index: usize) -> Option<&SlideLayout> {
        match self {
            Self::Empty => None,
            Self::Loading { layouts, .. } | Self::Loaded(layouts) => layouts.get(&index),
        }
    }

    fn finish(
        &mut self,
        expected: &ThumbnailRequest,
        index: usize,
        revision: u64,
        rendered: BTreeMap<usize, SlideLayout>,
    ) -> bool {
        let Self::Loading {
            request, layouts, ..
        } = self
        else {
            return false;
        };
        if !Rc::ptr_eq(&request.identity, &expected.identity) {
            return false;
        }
        let current = expected.index == index && expected.revision == revision;
        let mut layouts = std::mem::take(layouts);
        if current {
            layouts.extend(rendered);
        }
        *self = Self::Loaded(layouts);
        current
    }
}

#[cfg(test)]
mod thumbnail_tests {
    use super::{ThumbnailRequest, Thumbnails};
    use gpui::Task;
    use skaf_slides_engine::{SlideLayout, SlideSize};
    use std::{collections::BTreeMap, rc::Rc};

    #[test]
    fn replaced_or_outdated_thumbnail_requests_cannot_publish() {
        let old = ThumbnailRequest {
            index: 0,
            revision: 1,
            identity: Rc::new(()),
        };
        let current = ThumbnailRequest {
            identity: Rc::new(()),
            ..old.clone()
        };
        let layout = SlideLayout {
            size: SlideSize {
                width_emu: 1000,
                height_emu: 1000,
            },
            background: 0,
            shapes: vec![],
            approximate: false,
        };
        let mut thumbnails = Thumbnails::Loading {
            request: current.clone(),
            layouts: BTreeMap::from([(0, layout.clone())]),
            _task: Task::ready(()),
        };
        assert!(!thumbnails.finish(&old, 0, 1, BTreeMap::from([(1, layout.clone())])));
        assert!(matches!(thumbnails, Thumbnails::Loading { .. }));
        assert!(thumbnails.layout(0).is_some());
        assert!(thumbnails.layout(1).is_none());

        assert!(!thumbnails.finish(&current, 0, 2, BTreeMap::from([(1, layout)])));
        assert!(matches!(thumbnails, Thumbnails::Loaded(_)));
        assert!(thumbnails.layout(0).is_some());
        assert!(thumbnails.layout(1).is_none());
    }
}

struct SpeakerNotes {
    input: Entity<TextareaState>,
    visibility: NotesVisibility,
    content: NotesContent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NotesVisibility {
    Hidden,
    Visible,
}

enum NotesContent {
    AwaitingDocument,
    Restoring(String),
    Ready { baseline: String },
}

impl SpeakerNotes {
    fn visible(&self) -> bool {
        self.visibility == NotesVisibility::Visible
    }

    fn ready(&self) -> bool {
        matches!(self.content, NotesContent::Ready { .. })
    }

    fn pending<'a>(&'a self, value: &'a str) -> Option<&'a str> {
        match &self.content {
            NotesContent::Restoring(text) => Some(text),
            NotesContent::Ready { baseline } if self.visible() && value != baseline => Some(value),
            _ => None,
        }
    }

    fn clear_document(&mut self) {
        if self.ready() {
            self.content = NotesContent::AwaitingDocument;
        }
    }

    fn load(&mut self, baseline: String) -> String {
        let value = match std::mem::replace(&mut self.content, NotesContent::AwaitingDocument) {
            NotesContent::Restoring(recovered) => recovered,
            _ => baseline.clone(),
        };
        self.mark_committed(baseline);
        value
    }

    fn mark_committed(&mut self, baseline: String) {
        self.content = NotesContent::Ready { baseline };
    }
}

enum Playback {
    Stopped,
    Playing {
        document: Option<(u64, Arc<DeckCraftPreview>)>,
        frame: PlaybackFrame,
    },
}

enum PlaybackFrame {
    Fallback,
    Rendering { index: usize, revision: u64, _task: Task<()> },
    Displayed { index: usize, image: Arc<Image> },
}

impl Playback {
    fn start(&mut self) {
        if matches!(self, Self::Stopped) {
            *self = Self::Playing { document: None, frame: PlaybackFrame::Fallback };
        }
    }

    fn playing(&self) -> bool {
        matches!(self, Self::Playing { .. })
    }

    fn image(&self, current: usize) -> Option<&Arc<Image>> {
        match self {
            Self::Playing { frame: PlaybackFrame::Displayed { index, image }, .. }
                if *index == current => Some(image),
            _ => None,
        }
    }
}

enum FullscreenOrigin {
    Unchanged,
    EnteredForPlayback,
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
            thumbnails: Thumbnails::Empty,
            menu_slide: None,
            format_menu: None,
            layout_picker: LayoutPicker::Closed,
            layouts: Vec::new(),
            notes: SpeakerNotes {
                input: notes,
                visibility: NotesVisibility::Hidden,
                content: NotesContent::AwaitingDocument,
            },
            show_sorter: false,
            show_find: false,
            show_text_list: false,
            query,
            playback: Playback::Stopped,
            presentation_fullscreen: FullscreenOrigin::Unchanged,
            zoom: 1.,
        }
    }

    pub(crate) fn focused_input(&self, window: &Window, cx: &App) -> bool {
        self.query.read(cx).focus_handle(cx).is_focused(window)
            || self.notes.input.read(cx).focus_handle(cx).is_focused(window)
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
        self.activity = Activity::ChoosingExportPath;
        self.status = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = destination.await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.activity = Activity::Idle;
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
        if self.slides.playback.playing() {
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
        let refresh_notes = self.slides.notes.visible();
        let request = ThumbnailRequest {
            index,
            revision,
            identity: Rc::new(()),
        };
        let expected = request.clone();
        let layouts = existing.into_iter().map(|layout| (index, layout)).collect();
        let task = cx.spawn_in(window, async move |view, cx| {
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
                    let (layouts, choices, notes) = result;
                    if view.slides.thumbnails.finish(
                        &expected,
                        view.index,
                        view.history.revision(),
                        layouts,
                    ) {
                        view.slides.layouts = choices;
                        if let Some(result) = notes {
                            match result {
                                Ok(notes)
                                    if !view.slides.notes.ready()
                                        || !view.slide_notes_changed(cx) =>
                                {
                                    let value = view.slides.notes.load(notes);
                                    view.slides
                                        .notes
                                        .input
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
        });
        self.slides.thumbnails = Thumbnails::Loading {
            request,
            layouts,
            _task: task,
        };
    }

    pub(crate) fn clear_slide_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.notes.visible() {
            self.slides.notes.clear_document();
            self.slides
                .notes
                .input
                .update(cx, |notes, cx| notes.set_value("", window, cx));
        }
    }

    fn apply_slide_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slides.notes.ready()
            && !self.busy()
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
        let notes = &self.slides.notes;
        notes
            .pending(notes.input.read(cx).value().as_str())
            .is_some()
    }

    pub(crate) fn pending_slide_notes(&self, cx: &App) -> Option<String> {
        let notes = &self.slides.notes;
        notes
            .pending(notes.input.read(cx).value().as_str())
            .map(str::to_owned)
    }

    pub(crate) fn restore_slide_notes(
        &mut self,
        notes: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slide_layout().is_some() {
            self.slides.notes.visibility = NotesVisibility::Visible;
            self.clear_slide_notes(window, cx);
            self.slides.notes.content = NotesContent::Restoring(notes);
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
        if notes.is_some() && (self.busy() || self.draft_changed(cx)) {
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
                        view.slides.notes.mark_committed(notes);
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
        self.activity = Activity::ChoosingPicture;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = files.await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.activity = Activity::Idle;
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
        if self.busy() {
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
        } else if self.slides.playback.playing() {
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
        self.slides.playback = Playback::Stopped;
    }

    pub(crate) fn take_slide_show_fullscreen(&mut self) -> bool {
        matches!(
            std::mem::replace(&mut self.slides.presentation_fullscreen, FullscreenOrigin::Unchanged),
            FullscreenOrigin::EnteredForPlayback
        )
    }

    fn render_deckcraft_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edits) = self.opened.as_ref().map(|opened| opened.edits.clone()) else {
            return;
        };
        let index = self.index;
        let count = self.tab_count();
        let revision = self.history.revision();
        let Playback::Playing { document, frame } = &mut self.slides.playback else {
            return;
        };
        let cached = document
            .as_ref()
            .filter(|(key, _)| *key == revision)
            .map(|(_, preview)| preview.clone());
        let task = cx.spawn_in(window, async move |view, cx| {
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
                if view.index != index || view.history.revision() != revision {
                    return;
                }
                let Playback::Playing { document, frame } = &mut view.slides.playback else {
                    return;
                };
                if !matches!(frame, PlaybackFrame::Rendering { index: active, revision: stamp, .. } if *active == index && *stamp == revision) {
                    return;
                }
                *frame = PlaybackFrame::Fallback;
                if let Ok((preview, png)) = result {
                    *document = Some((revision, preview));
                    if let Some(png) = png {
                        *frame = PlaybackFrame::Displayed {
                            index,
                            image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                        };
                    }
                    cx.notify();
                }
            });
        });
        *frame = PlaybackFrame::Rendering { index, revision, _task: task };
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
