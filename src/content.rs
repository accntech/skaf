use super::*;
use baya_pdf_engine::{
    BlockStyle, FontFamily, ImageEdit, PageImage, TextAlign, TextBlock, render::PageInfo,
};
use gpui_component::input::{Textarea, TextareaState};
use std::{collections::VecDeque, path::Path};
mod components;
pub(crate) mod handles;
mod text;
mod typography;
use baya_pdf_engine::{ContentTarget, VectorArtwork};
mod locks;
use locks::Selection;
use text::{TextApply, TextDraft};

type Rect = [f64; 4];

#[derive(Default)]
pub struct Content {
    draft: Option<Draft>,
    pending_command: Option<PendingContentCommand>,
    components: components::Selection,
    text_mode: TextMode,
    locked: Option<Selection>,
    loading: bool,
    ticket: Arc<AtomicU64>,
    inventory: Option<Inventory>,
    inventory_pending: Option<InventoryKey>,
    picture_history: Option<PictureHistory>,
    picture_nudges: VecDeque<[f64; 2]>,
    fonts: Option<Vec<baya_pdf_engine::text_fonts::FontFile>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TextMode {
    #[default]
    Edit,
    Drag,
}

type InventoryKey = (DocId, usize, u64, Tool);

struct PendingContentCommand {
    command: Command,
    document: (DocId, u64),
    page: usize,
}

impl PendingContentCommand {
    fn resume(mut self, editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>) {
        let Some(doc) = editor.doc().filter(|doc| doc.id == self.document.0) else {
            return;
        };
        if editor.page() == self.page {
            self.command.follow_page_edit(self.document, doc);
            editor.dispatch(self.command, w, cx);
        }
    }
}

struct Inventory {
    key: InventoryKey,
    blocks: Vec<TextBlock>,
    frames: Vec<Option<baya_pdf_engine::TextFrame>>,
    images: Vec<PageImage>,
    vectors: Vec<VectorArtwork>,
}

impl Content {
    pub fn clear(&mut self) {
        self.ticket.fetch_add(1, Ordering::Relaxed);
        self.draft = None;
        self.pending_command = None;
        self.components = Default::default();
        self.locked = None;
        self.loading = false;
        self.picture_history = None;
        self.picture_nudges.clear();
    }

    pub fn is_editing(&self) -> bool {
        self.loading || self.draft.is_some()
    }

    pub(super) fn cancel_pending_command(&mut self) {
        self.pending_command = None;
    }
}

enum Draft {
    Text(Box<TextDraft>),
    Image(Box<ImageDraft>),
}

enum ImageSource {
    New {
        name: String,
        bytes: Arc<Vec<u8>>,
        thumbnail: Arc<RenderImage>,
        shape: [f64; 2],
    },
    Existing {
        index: usize,
        original: Rect,
        vector: bool,
    },
}

#[derive(Clone, Copy)]
struct PicturePlacement {
    index: usize,
    rect: Rect,
    vector: bool,
}

impl PicturePlacement {
    fn from_target(target: ContentTarget, rect: Rect) -> Option<Self> {
        let (index, vector) = match target {
            ContentTarget::Image(index) => (index, false),
            ContentTarget::Vector(index) => (index, true),
            ContentTarget::Text(_) => return None,
        };
        Some(Self {
            index,
            rect,
            vector,
        })
    }

    fn draft(self) -> Draft {
        Draft::Image(Box::new(ImageDraft {
            source: ImageSource::Existing {
                index: self.index,
                original: self.rect,
                vector: self.vector,
            },
            rect: Some(self.rect),
            drag: None,
            preview: DraftPreview::default(),
            validated: None,
        }))
    }
}

struct PictureValidation {
    key: InventoryKey,
    placement: Option<PicturePlacement>,
}

#[derive(Clone, Copy)]
struct PictureStep {
    before: Option<PicturePlacement>,
    after: Option<PicturePlacement>,
}

struct PictureHistory {
    key: InventoryKey,
    undo: Vec<PictureStep>,
    redo: Vec<PictureStep>,
}

struct ImageDraft {
    source: ImageSource,
    rect: Option<Rect>,
    drag: Option<Drag>,
    preview: DraftPreview,
    validated: Option<PictureValidation>,
}

impl ImageDraft {
    fn committed(&self) -> Option<PicturePlacement> {
        let ImageSource::Existing {
            index,
            original,
            vector,
        } = self.source
        else {
            return None;
        };
        Some(PicturePlacement {
            index,
            rect: original,
            vector,
        })
    }

    fn clean(&self) -> bool {
        self.drag.is_none()
            && !self.preview.checking
            && self
                .committed()
                .is_some_and(|placement| self.rect == Some(placement.rect))
    }
}

#[derive(Default)]
struct DraftPreview {
    image: Option<Arc<RenderImage>>,
    bounds: Option<Rect>,
    checking: bool,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum DragKind {
    Place,
    Move,
    Resize(usize),
}

#[derive(Clone, Copy)]
struct Drag {
    kind: DragKind,
    from: [f64; 2],
    initial: Rect,
}

const SIZE_MIN: f64 = 4.;
const SIZE_MAX: f64 = 300.;

pub(crate) fn user_to_view(page: &PageInfo, rect: Rect) -> Rect {
    let [x1, y1] = page.user_to_view_f64(rect[0], rect[1]);
    let [x2, y2] = page.user_to_view_f64(rect[2], rect[3]);
    normalized([x1, y1], [x2, y2])
}

pub(crate) fn view_to_user(page: &PageInfo, rect: Rect) -> Rect {
    let [x1, y1] = page.view_to_user_f64(rect[0], rect[1]);
    let [x2, y2] = page.view_to_user_f64(rect[2], rect[3]);
    normalized([x1, y1], [x2, y2])
}

// The engine's added-content coordinates start at the displayed page's bottom-left.
fn view_to_added(page: &PageInfo, [left, top, right, bottom]: Rect) -> Rect {
    let height = f64::from(page.height);
    [left, height - bottom, right, height - top]
}

fn normalized(a: [f64; 2], b: [f64; 2]) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ]
}

fn contains(rect: Rect, point: [f64; 2], margin: f64) -> bool {
    let [x, y] = point;
    x >= rect[0] - margin && y >= rect[1] - margin && x <= rect[2] + margin && y <= rect[3] + margin
}

fn intersects(a: Rect, b: Rect) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

// Ignore touching edges and small differences in font metrics on a rewritten line.
fn grows_into(source: Rect, draft: Rect, neighbor: Rect) -> bool {
    let overlap = |rect: Rect, i: usize| {
        (rect[i + 2].min(neighbor[i + 2]) - rect[i].max(neighbor[i])).max(0.)
    };
    (0..2).all(|i| overlap(draft, i) > 1.)
        && (0..2).any(|i| overlap(draft, i) > overlap(source, i) + 1.)
}

pub(crate) fn dimensions(rect: Rect) -> [f64; 2] {
    [rect[2] - rect[0], rect[3] - rect[1]]
}

pub(crate) fn move_within(rect: Rect, delta: [f64; 2], page_size: [f64; 2]) -> Rect {
    let [w, h] = dimensions(rect);
    let x = (rect[0] + delta[0]).clamp(0., (page_size[0] - w).max(0.));
    let y = (rect[1] + delta[1]).clamp(0., (page_size[1] - h).max(0.));
    [x, y, x + w.min(page_size[0]), y + h.min(page_size[1])]
}

fn picture_corner(rect: Rect, at: [f64; 2], tolerance: f64) -> Option<usize> {
    corners(rect)
        .iter()
        .position(|corner| (at[0] - corner[0]).hypot(at[1] - corner[1]) < tolerance)
}

fn resized(drag: Drag, at: [f64; 2], page_size: [f64; 2], freeform: bool) -> Rect {
    match drag.kind {
        DragKind::Move => move_within(
            drag.initial,
            [at[0] - drag.from[0], at[1] - drag.from[1]],
            page_size,
        ),
        DragKind::Place if freeform => normalized(drag.from, at),
        DragKind::Place => {
            let [width, height] = dimensions(drag.initial);
            let delta = [at[0] - drag.from[0], at[1] - drag.from[1]];
            let available = |axis: usize| {
                if delta[axis] < 0. {
                    drag.from[axis]
                } else {
                    page_size[axis] - drag.from[axis]
                }
            };
            let scale = (delta[0].abs() / width)
                .max(delta[1].abs() / height)
                .min(available(0) / width)
                .min(available(1) / height);
            normalized(
                drag.from,
                [
                    drag.from[0] + width * scale * if delta[0] < 0. { -1. } else { 1. },
                    drag.from[1] + height * scale * if delta[1] < 0. { -1. } else { 1. },
                ],
            )
        }
        DragKind::Resize(corner) => {
            let [x1, y1, x2, y2] = drag.initial;
            let (opposite, dir) = match corner {
                0 => ([x2, y2], [-1., -1.]),
                1 => ([x1, y2], [1., -1.]),
                2 => ([x2, y1], [-1., 1.]),
                _ => ([x1, y1], [1., 1.]),
            };
            let [w, h] = dimensions(drag.initial);
            let max_width = if dir[0] < 0. {
                opposite[0]
            } else {
                page_size[0] - opposite[0]
            };
            let max_height = if dir[1] < 0. {
                opposite[1]
            } else {
                page_size[1] - opposite[1]
            };
            let want = [
                (at[0] - opposite[0]) * dir[0],
                (at[1] - opposite[1]) * dir[1],
            ];
            let [width, height] = if freeform {
                [
                    want[0].max(4.).min(max_width.max(0.)),
                    want[1].max(4.).min(max_height.max(0.)),
                ]
            } else {
                let limit = (max_width / w).min(max_height / h).max(0.);
                let dx = (want[0] / w - 1.).abs();
                let dy = (want[1] / h - 1.).abs();
                let scale = (if dx > dy { want[0] / w } else { want[1] / h })
                    .max(4. / w.min(h))
                    .min(limit);
                [scale * w, scale * h]
            };
            normalized(
                opposite,
                [opposite[0] + dir[0] * width, opposite[1] + dir[1] * height],
            )
        }
    }
}

fn corners([left, top, right, bottom]: Rect) -> [[f64; 2]; 4] {
    [[left, top], [right, top], [left, bottom], [right, bottom]]
}

fn image_box(place: [f64; 2], natural: [f64; 2], page_size: [f64; 2]) -> Rect {
    let scale = (page_size[0] * 0.40 / natural[0])
        .min(page_size[1] * 0.40 / natural[1])
        .min(1.);
    let size = natural.map(|v| v * scale);
    move_within([0., 0., size[0], size[1]], place, page_size)
}

fn frame(rect: Rect, scale: f32) -> Div {
    let p = |v| px((v * f64::from(scale)) as f32);
    let [w, h] = dimensions(rect);
    div()
        .absolute()
        .left(p(rect[0]))
        .top(p(rect[1]))
        .w(p(w.max(0.)))
        .h(p(h.max(0.)))
}

pub(crate) fn raster(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Arc<RenderImage>> {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .context("The preview image could not be displayed.")?;
    Ok(Arc::new(RenderImage::new([image::Frame::new(image)])))
}

fn text_width(page: &PageInfo, block: &TextBlock) -> f64 {
    let crop = page.crop.map(f64::from);
    let [x1, y1, x2, y2] = block.rect;
    let angle = block.rotation.to_radians();
    let (sine, cosine) = angle.sin_cos();
    let available = |dir: f64, positive: f64, negative: f64| {
        if dir > 0.001 {
            positive / dir
        } else if dir < -0.001 {
            negative / -dir
        } else {
            f64::INFINITY
        }
    };
    let x = available(cosine, crop[2] - x1, x2 - crop[0]);
    let y = available(sine, crop[3] - y1, y2 - crop[1]);
    (x.min(y) - 6.).max(1.)
}

impl Editor {
    fn inventory_key(&self) -> Option<InventoryKey> {
        let doc = self.doc()?;
        matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::Move
        )
        .then_some((doc.id, self.page(), doc.edit_generation(), self.tool))
    }

    fn inventory(&self) -> Option<&Inventory> {
        let key = self.inventory_key()?;
        self.content
            .inventory
            .as_ref()
            .filter(|inventory| inventory.key == key)
    }

    fn picture_at(&self, at: [f64; 2], info: &PageInfo) -> Option<(usize, Rect, bool)> {
        let inventory = self.inventory()?;
        let user = info.view_to_user_f64(at[0], at[1]);
        let pictures = inventory
            .images
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, image)| image.contains(user))
            .map(|(index, image)| (index, user_to_view(info, image.rect), false));
        let paths = inventory
            .vectors
            .iter()
            .rev()
            .filter(|path| path.contains(user, 2. / f64::from(self.scale).max(0.1)))
            .map(|path| (path.index, user_to_view(info, path.rect), true));
        pictures.chain(paths).min_by(|a, b| {
            let area = |rect| dimensions(rect).into_iter().product::<f64>();
            area(a.1).total_cmp(&area(b.1))
        })
    }

    pub fn prepare_content_targets(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.inventory_key() else {
            return;
        };
        if self.content.inventory_pending == Some(key) || self.inventory().is_some() {
            return;
        }
        let (_, page, _, tool) = key;
        let text = self
            .doc()
            .filter(|_| tool != Tool::EditImage)
            .and_then(|doc| doc.canvas_targets_job(page, false));
        let pictures = self
            .doc()
            .filter(|_| matches!(tool, Tool::EditImage | Tool::Move))
            .and_then(|doc| doc.canvas_targets_job(page, true));
        let vectors = self
            .doc()
            .filter(|_| matches!(tool, Tool::EditImage | Tool::Move))
            .and_then(|doc| doc.canvas_vectors_job(page));
        self.content.inventory_pending = Some(key);
        if text.is_none() && pictures.is_none() {
            self.content.inventory_pending = None;
            self.content.inventory = Some(Inventory {
                key,
                blocks: vec![],
                frames: vec![],
                images: vec![],
                vectors: vec![],
            });
            return;
        }
        let work = cx.background_spawn(async move {
            let (blocks, _, frames) = text.map(|job| job()).unwrap_or_default();
            let (_, images, _) = pictures.map(|job| job()).unwrap_or_default();
            let vectors = vectors.map(|job| job()).unwrap_or_default();
            (blocks, frames, images, vectors)
        });
        cx.spawn(async move |editor, cx| {
            let (blocks, frames, images, vectors) = work.await;
            let _ = editor.update(cx, |editor, cx| {
                if editor.content.inventory_pending == Some(key) {
                    editor.content.inventory_pending = None;
                    if editor.inventory_key() == Some(key) {
                        editor.content.inventory = Some(Inventory {
                            key,
                            blocks,
                            frames,
                            images,
                            vectors,
                        });
                        editor.finish_component_clicks();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn draft_edit(&self, _cx: &App) -> Option<Edit> {
        let page = self.page();
        let info = self.doc()?.info.pages.get(page)?;
        match self.content.draft.as_ref()? {
            Draft::Text(draft) => draft.edit.clone(),
            Draft::Image(draft) => {
                let rect = draft.rect?;
                let [w, h] = dimensions(rect);
                if w < 1. || h < 1. {
                    return None;
                }
                Some(match &draft.source {
                    ImageSource::New { name, bytes, .. } => Edit::AddImage {
                        page,
                        rect: Some(view_to_added(info, rect)),
                        name: name.clone(),
                        bytes: bytes.clone(),
                    },
                    ImageSource::Existing {
                        index,
                        original,
                        vector,
                    } => {
                        if *original == rect {
                            return None;
                        }
                        if *vector {
                            return Some(Edit::MoveVectorArtwork {
                                page,
                                index: *index,
                                rect: view_to_user(info, rect),
                            });
                        }
                        Edit::EditPageImage {
                            page,
                            index: *index,
                            change: ImageEdit::Move(view_to_user(info, rect)),
                        }
                    }
                })
            }
        }
    }

    fn refresh_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.content.draft, Some(Draft::Text(_))) {
            self.refresh_paragraph(window, cx);
            return;
        }
        let Some(key) = self.inventory_key() else {
            return;
        };
        let page = key.1;
        let resolution = window.scale_factor().max(1.5);
        let job = self.draft_edit(cx).and_then(|edit| {
            let doc = self.doc()?;
            let info = doc.info.pages.get(page)?;
            let cap = (3200. / info.width.max(info.height))
                .min((8_000_000. / (info.width * info.height)).sqrt());
            Some(doc.canvas_picture_draft_job(page, edit, (self.scale * resolution).min(cap)))
        });
        let version = self.content.ticket.clone();
        let ticket = version.fetch_add(1, Ordering::Relaxed) + 1;
        let Some(Draft::Image(draft)) = self.content.draft.as_mut() else {
            return;
        };
        draft.validated = None;
        let preview = &mut draft.preview;
        preview.error = None;
        let Some(job) = job else {
            *preview = DraftPreview::default();
            if let Some(pending) = self.content.pending_command.take()
                && self.clean_picture_selection()
            {
                pending.resume(self, window, cx);
            }
            cx.notify();
            return;
        };
        let job = match job {
            Ok(job) => job,
            Err(error) => {
                *preview = DraftPreview {
                    error: Some(error),
                    ..Default::default()
                };
                self.content.cancel_pending_command();
                cx.notify();
                return;
            }
        };
        preview.checking = true;
        let running = cx.background_spawn(async move {
            if version.load(Ordering::Relaxed) != ticket {
                return None;
            }
            Some(job().and_then(|(rendered, placement)| {
                let image = raster(rendered.width, rendered.height, rendered.rgba.to_vec())
                    .map_err(|error| error.to_string())?;
                Ok((image, placement))
            }))
        });
        cx.spawn_in(window, async move |editor, cx| {
            let Some(result) = running.await else { return };
            let _ = cx.update(|window, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) != ticket {
                        return;
                    }
                    if editor.inventory_key() != Some(key) {
                        editor.content.clear();
                        cx.notify();
                        return;
                    }
                    let Some(info) = editor
                        .doc()
                        .and_then(|doc| doc.info.pages.get(page))
                        .cloned()
                    else {
                        return;
                    };
                    let Some(Draft::Image(draft)) = editor.content.draft.as_mut() else {
                        return;
                    };
                    match result {
                        Ok((image, placement)) => {
                            draft.preview = DraftPreview {
                                image: Some(image),
                                ..Default::default()
                            };
                            draft.validated = Some(PictureValidation {
                                key,
                                placement: placement.and_then(|(target, rect)| {
                                    PicturePlacement::from_target(target, user_to_view(&info, rect))
                                }),
                            });
                            editor.apply_picture_adjustment(false, cx);
                            editor.apply_queued_picture_nudges(window, cx);
                            if !matches!(editor.content.draft.as_ref(), Some(Draft::Image(d)) if d.preview.checking)
                                && let Some(pending) = editor.content.pending_command.take()
                                && (!editor.content.is_editing() || editor.clean_picture_selection())
                            {
                                pending.resume(editor, window, cx);
                            }
                            editor.open_next(window, cx);
                        }
                        Err(error) => {
                            draft.preview = DraftPreview {
                                error: Some(error),
                                ..Default::default()
                            };
                            editor.content.picture_nudges.clear();
                            editor.content.cancel_pending_command();
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub fn stage_image(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            !self.content.is_editing() || self.clean_picture_selection(),
            "Finish the current edit before adding another image."
        );
        self.content.clear();
        let path = path.to_owned();
        let name = document::name(&path);
        let ticket = self.content.ticket.fetch_add(1, Ordering::Relaxed) + 1;
        self.clear_notice();
        self.content.locked = None;
        self.content.loading = true;
        self.tool = Tool::EditImage;
        self.panel = Some(Panel::Edit);
        self.grid = false;
        self.selected_text = None;
        let open = cx.background_spawn(async move {
            let bytes = baya_pdf_engine::input::read(&path)?;
            let (width, height, rgba) = baya_pdf_engine::Document::canvas_image_thumbnail(&bytes)
                .map_err(|e| anyhow!(e))?;
            let thumbnail = raster(width, height, rgba)?;
            Ok::<_, anyhow::Error>(ImageSource::New {
                name,
                bytes: Arc::new(bytes),
                thumbnail,
                shape: [f64::from(width), f64::from(height)],
            })
        });
        cx.spawn_in(window, async move |editor, cx| {
            let result = open.await;
            let _ = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) != ticket {
                        return;
                    }
                    editor.content.loading = false;
                    match result {
                        Ok(source) => {
                            editor.content.draft = Some(Draft::Image(Box::new(ImageDraft {
                                source,
                                rect: None,
                                drag: None,
                                preview: Default::default(),
                                validated: None,
                            })))
                        }
                        Err(error) => editor.error(error, window, cx),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn overlapping_fields(&self, rect: Rect) -> usize {
        let page = self.page();
        let Some(doc) = self.doc() else { return 0 };
        let Some(info) = doc.info.pages.get(page) else {
            return 0;
        };
        doc.form
            .iter()
            .flat_map(|field| field.widgets.iter())
            .filter(|widget| {
                !widget.hidden
                    && widget.page == Some(page)
                    && intersects(rect, user_to_view(info, widget.rect))
            })
            .count()
    }

    fn picture_overlaps(&self, draft: &ImageDraft) -> usize {
        if draft
            .committed()
            .is_some_and(|placement| draft.rect == Some(placement.rect))
        {
            return 0;
        }
        draft
            .validated
            .as_ref()
            .and_then(|validated| validated.placement)
            .map(|placement| placement.rect)
            .or(draft.rect)
            .map_or(0, |rect| self.overlapping_fields(rect))
    }

    pub(super) fn clean_picture_selection(&self) -> bool {
        matches!(self.content.draft.as_ref(), Some(Draft::Image(draft)) if draft.clean())
    }

    fn apply_picture_adjustment(&mut self, allow_overlap: bool, cx: &mut Context<Self>) {
        let Some(Draft::Image(draft)) = self.content.draft.as_ref() else {
            return;
        };
        let Some(validated) = &draft.validated else {
            return;
        };
        let key = validated.key;
        if !draft.preview.ready()
            || draft.drag.is_some()
            || self.inventory_key() != Some(key)
            || (!allow_overlap && self.picture_overlaps(draft) > 0)
        {
            return;
        }
        let Some(edit) = self.draft_edit(cx) else {
            return;
        };
        let step = PictureStep {
            before: draft.committed(),
            after: validated.placement,
        };
        let image = draft.preview.image.clone();
        let (id, page, _, _) = key;
        if let Err(error) = self.session.apply(id, edit) {
            if let Some(Draft::Image(draft)) = self.content.draft.as_mut() {
                draft.preview.error = Some(error.to_string());
            }
            self.content.picture_nudges.clear();
            cx.notify();
            return;
        }

        if let Some(next_key) = self.inventory_key() {
            let mut history = self
                .content
                .picture_history
                .take()
                .filter(|history| history.key == key)
                .unwrap_or(PictureHistory {
                    key,
                    undo: Vec::new(),
                    redo: Vec::new(),
                });
            history.key = next_key;
            self.content.draft = step.after.map(PicturePlacement::draft);
            history.undo.push(step);
            if self
                .doc()
                .is_some_and(|doc| history.undo.len() > doc.undo_depth())
            {
                history.undo.remove(0);
            }
            history.redo.clear();
            self.content.picture_history = Some(history);
        }
        self.preview.invalidate();
        if let Some(image) = image {
            self.preview.show_applied_raster(page, image, cx);
        }
        self.prepare_content_targets(cx);
        self.refresh_after_change(cx);
        cx.notify();
    }

    pub(super) fn step_picture_history(
        &mut self,
        undo: bool,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let Some(key) = self.inventory_key() else {
            return Ok(false);
        };
        let Some(history) = self
            .content
            .picture_history
            .as_mut()
            .filter(|history| history.key == key)
        else {
            return Ok(false);
        };
        let (from, to) = if undo {
            (&mut history.undo, &mut history.redo)
        } else {
            (&mut history.redo, &mut history.undo)
        };
        let Some(step) = from.last().copied() else {
            return Ok(false);
        };
        if undo {
            self.session.undo(key.0)?;
        } else {
            self.session.redo(key.0)?;
        }
        from.pop();
        self.content.draft =
            (if undo { step.before } else { step.after }).map(PicturePlacement::draft);
        self.content.locked = None;
        self.content.picture_nudges.clear();
        to.push(step);
        if let Some(generation) = self.session.get(key.0).map(Document::edit_generation) {
            history.key.2 = generation;
        }
        self.preview.invalidate();
        self.prepare_content_targets(cx);
        self.refresh_after_change(cx);
        cx.notify();
        Ok(true)
    }

    pub(super) fn finish_content_for_command(
        &mut self,
        command: &mut Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let document = self.doc().map(|doc| (doc.id, doc.edit_generation()));
        let page = self.page();
        let waiting = match self.content.draft.as_mut() {
            Some(Draft::Text(draft)) if draft.preview.checking => {
                draft.show_validation = true;
                draft.apply_when_ready = None;
                true
            }
            Some(Draft::Image(draft)) => draft.preview.checking || draft.drag.is_some(),
            _ => false,
        };
        if waiting {
            if let Some(document) = document {
                self.content.pending_command = Some(PendingContentCommand {
                    command: command.clone(),
                    document,
                    page,
                });
                cx.notify();
            }
            return false;
        }
        if self.content.loading
            || matches!(self.content.draft.as_ref(), Some(Draft::Image(d)) if d.rect.is_none())
        {
            self.content.clear();
        } else {
            self.apply_content_draft(w, cx, false);
        }
        if let (Some(before), Some(doc)) = (document, self.doc()) {
            command.follow_page_edit(before, doc);
        }
        !self.content.is_editing() || self.clean_picture_selection()
    }

    fn apply_draft(&mut self, window: &mut Window, cx: &mut Context<Self>, allow_overlap: bool) {
        self.content.cancel_pending_command();
        self.apply_content_draft(window, cx, allow_overlap);
        self.open_next(window, cx);
    }

    fn apply_content_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        allow_overlap: bool,
    ) {
        if matches!(self.content.draft, Some(Draft::Image(_))) {
            self.apply_picture_adjustment(allow_overlap, cx);
            return;
        }
        if let Some(Draft::Text(text)) = self.content.draft.as_mut() {
            text.show_validation = true;
            cx.notify();
            if text.preview.checking {
                text.apply_when_ready = Some(TextApply::Apply(allow_overlap));
                return;
            }
            if !text.changed(cx) {
                self.close_draft(window, cx);
                return;
            }
        }
        if !self
            .content
            .draft
            .as_ref()
            .is_some_and(|d| d.status().ready())
        {
            return;
        }
        if !allow_overlap
            && self
                .content
                .draft
                .as_ref()
                .is_some_and(|draft| match draft {
                    Draft::Text(text) => self.text_overlaps(text),
                    Draft::Image(_) => false,
                })
        {
            return;
        }
        if matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if d.has_format_source()) {
            if self.apply_text_format(allow_overlap, window, cx) {
                self.close_draft(window, cx);
            }
            return;
        }
        let Some(edit) = self.draft_edit(cx) else {
            return;
        };
        let offset = self.canvas_scroll.offset();
        // The preview was rendered from this exact edit, including any reordered
        // text blocks. Keep it for the next click while the main raster reloads.
        let target = (self.active, self.page());
        let (after, applied_image) = match self.content.draft.as_mut() {
            Some(Draft::Text(text)) => (text.after.take(), text.preview.image.clone()),
            _ => (None, None),
        };
        match self.edit(edit, cx) {
            Ok(()) => {
                self.content.clear();
                if target == (self.active, self.page()) {
                    self.install_text_preview(target.1, after, applied_image, cx);
                }
                self.canvas_scroll.set_offset(offset);
                window.focus(&self.focus, cx);
            }
            Err(error) => {
                if let Some(draft) = self.content.draft.as_mut() {
                    draft.preview().error = Some(error.to_string());
                }
            }
        }
        cx.notify();
    }

    fn nudge_image(&mut self, movement: [f64; 2], w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(size) = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .map(|page| [f64::from(page.width), f64::from(page.height)])
        else {
            return false;
        };
        let Some(Draft::Image(draft)) = self.content.draft.as_mut() else {
            return false;
        };
        let Some(rect) = draft.rect.filter(|_| draft.drag.is_none()) else {
            return false;
        };
        if draft.preview.checking {
            self.content.picture_nudges.push_back(movement);
        } else {
            let moved = move_within(rect, movement, size);
            if moved != rect {
                draft.rect = Some(moved);
                self.refresh_draft(w, cx);
            }
        }
        true
    }

    fn apply_queued_picture_nudges(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        while let Some(movement) = self.content.picture_nudges.pop_front() {
            if !self.nudge_image(movement, w, cx) {
                self.content.picture_nudges.clear();
                return;
            }
            if matches!(self.content.draft.as_ref(), Some(Draft::Image(draft)) if draft.preview.checking)
            {
                return;
            }
        }
    }

    fn center_image(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(size) = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .map(|page| [f64::from(page.width), f64::from(page.height)])
        else {
            return;
        };
        let Some(Draft::Image(draft)) = self.content.draft.as_mut() else {
            return;
        };
        let ImageSource::New { shape, .. } = &draft.source else {
            return;
        };
        let [width, height] = dimensions(image_box([0., 0.], *shape, size));
        draft.rect = Some(move_within(
            [0., 0., width, height],
            [(size[0] - width) / 2., (size[1] - height) / 2.],
            size,
        ));
        self.refresh_draft(w, cx);
    }

    fn install_text_preview(
        &mut self,
        page: usize,
        after: Option<text::PageAfterEdit>,
        image: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(image) = image {
            self.preview.show_applied_raster(page, image, cx);
        }
        if let Some(after) = after
            && let Some(key) = self.inventory_key()
        {
            self.content.inventory_pending = None;
            self.content.inventory = Some(Inventory {
                key,
                blocks: after.blocks,
                frames: after.frames,
                images: vec![],
                vectors: vec![],
            });
            self.preview.text = after.layer.map(|layer| (key.1, layer));
        }
    }

    fn cancel_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_draft(window, cx);
        self.open_next(window, cx);
    }

    fn close_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.content.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn delete_selected_content(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let page = self.page();
        let (edit, message) = match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) if self.text_drag_mode() => {
                let Some((block, _)) = draft.committed_target() else {
                    return false;
                };
                (
                    Edit::EditTextBlock {
                        page,
                        block,
                        text: String::new(),
                        style: BlockStyle::default(),
                    },
                    "Text deleted",
                )
            }
            Some(Draft::Image(draft)) => {
                let ImageSource::Existing { index, vector, .. } = draft.source else {
                    return false;
                };
                let edit = if vector {
                    Edit::DeleteVectorArtwork { page, index }
                } else {
                    Edit::EditPageImage {
                        page,
                        index,
                        change: ImageEdit::Delete,
                    }
                };
                (edit, "Object deleted")
            }
            _ => return false,
        };
        match self.apply_canvas_deletion(edit, message, cx) {
            Ok(()) => self.open_next(w, cx),
            Err(error) => self.error(error, w, cx),
        }
        true
    }

    pub fn content_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog.is_some() || !self.content.is_editing() {
            return false;
        }
        let key = ev.keystroke.key.as_str();
        let canvas_focused = self.focus.is_focused(w);
        let mut consumed = true;
        if key == "escape" {
            self.content.cancel_pending_command();
            if let Some(Draft::Image(draft)) = self.content.draft.as_mut()
                && !draft.clean()
                && let Some(placement) = draft.committed()
            {
                self.content.ticket.fetch_add(1, Ordering::Relaxed);
                self.content.picture_nudges.clear();
                self.content.draft = Some(placement.draft());
                cx.notify();
            } else {
                self.cancel_draft(w, cx);
            }
        } else if matches!(key, "backspace" | "delete")
            && canvas_focused
            && !ev.keystroke.modifiers.secondary(cx)
            && self.delete_selected_content(w, cx)
        {
            w.prevent_default();
        } else if key == "enter"
            && (ev.keystroke.modifiers.secondary(cx)
                || (self.text_drag_mode() && canvas_focused)
                || matches!(self.content.draft, Some(Draft::Image(_))))
        {
            self.apply_draft(w, cx, false);
        } else {
            let step = if ev.keystroke.modifiers.shift {
                10.
            } else {
                1.
            };
            let delta = match key {
                "left" => Some([-step, 0.]),
                "right" => Some([step, 0.]),
                "up" => Some([0., -step]),
                "down" => Some([0., step]),
                _ => None,
            };
            consumed = delta.is_some_and(|movement| self.nudge_image(movement, w, cx));
        }
        if consumed {
            cx.stop_propagation();
            return true;
        }
        self.text_input_focused(w, cx)
    }

    pub(super) fn text_input_focused(&self, w: &Window, cx: &App) -> bool {
        matches!(self.content.draft.as_ref(), Some(Draft::Text(draft)) if draft.input.read(cx).focus_handle(cx).is_focused(w))
    }

    pub fn content_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.tool, Tool::Text | Tool::EditText | Tool::EditImage) {
            return false;
        }
        w.prevent_default();
        self.selected_text = None;
        self.gesture = None;
        let at = self.position(ev.position).map(f64::from);
        let Some(info) = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()).cloned())
        else {
            return true;
        };
        let size = [f64::from(info.width), f64::from(info.height)];
        let snap = self.prefs.alignment.snap(size, self.scale);
        if self.content.loading {
            return true;
        }
        if self.content.locked.take().is_some() {
            cx.notify();
        }
        if matches!(self.tool, Tool::Text | Tool::EditText) {
            self.text_down(at, &info, ev, w, cx);
            return true;
        }
        w.focus(&self.focus, cx);
        if let Some(Draft::Image(draft)) = self.content.draft.as_ref() {
            if draft.preview.checking {
                return true;
            }
            let tolerance = 9. / f64::from(self.scale).max(0.1);
            if draft.clean()
                && self.inventory().is_some()
                && draft.rect.is_some_and(|rect| {
                    !contains(rect, at, 0.) && picture_corner(rect, at, tolerance).is_none()
                })
            {
                self.content.draft = None;
            }
        }
        if self.content.draft.is_none()
            && let Some((index, original, vector)) = self.picture_at(at, &info)
        {
            self.select_picture(index, original, vector, w, cx);
        }
        if let Some(Draft::Image(draft)) = self.content.draft.as_mut() {
            let drag = match draft.rect {
                None => {
                    let ImageSource::New { shape, .. } = &draft.source else {
                        return true;
                    };
                    let initial = image_box(snap.point(at), *shape, size);
                    draft.preview = DraftPreview::default();
                    draft.validated = None;
                    draft.rect = Some(initial);
                    Some(Drag {
                        kind: DragKind::Place,
                        from: at,
                        initial,
                    })
                }
                Some(initial) => {
                    let tolerance = 9. / f64::from(self.scale).max(0.1);
                    let handle = picture_corner(initial, at, tolerance);
                    let kind = if let Some(corner) = handle {
                        Some(DragKind::Resize(corner))
                    } else {
                        contains(initial, at, 0.).then_some(DragKind::Move)
                    };
                    kind.map(|kind| Drag {
                        kind,
                        from: at,
                        initial,
                    })
                }
            };
            draft.drag = drag;
        }
        cx.notify();
        true
    }

    pub fn content_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.tool, Tool::Text | Tool::EditText | Tool::EditImage) {
            return false;
        }
        let at = self.position(ev.position).map(f64::from);
        if matches!(self.tool, Tool::Text | Tool::EditText) {
            self.text_move(at, ev.modifiers.shift, w, cx);
            return true;
        }
        self.update_picture_drag(at, ev.modifiers.shift, cx);
        true
    }

    fn update_picture_drag(&mut self, at: [f64; 2], freeform: bool, cx: &mut Context<Self>) {
        let size = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .map(|page| [f64::from(page.width), f64::from(page.height)]);
        if let Some(Draft::Image(draft)) = self.content.draft.as_mut()
            && let Some(drag) = draft.drag
            && let Some(size) = size
        {
            let rect = if (at[0] - drag.from[0]).hypot(at[1] - drag.from[1]) > 1. {
                let snap = self.prefs.alignment.snap(size, self.scale);
                let delta = [at[0] - drag.from[0], at[1] - drag.from[1]];
                match drag.kind {
                    DragKind::Move => move_within(
                        drag.initial,
                        snap.movement(drag.initial, delta, false),
                        size,
                    ),
                    DragKind::Place => resized(
                        Drag {
                            from: snap.point(drag.from),
                            ..drag
                        },
                        snap.point(at),
                        size,
                        freeform,
                    ),
                    DragKind::Resize(corner) if snap.enabled() => {
                        let points = corners(drag.initial);
                        let handle = points[corner];
                        let opposite = points[3 - corner];
                        let direction =
                            (!freeform).then(|| [handle[0] - opposite[0], handle[1] - opposite[1]]);
                        let snapped = snap.resize_delta(handle, delta, direction);
                        resized(
                            drag,
                            [handle[0] + snapped[0], handle[1] + snapped[1]],
                            size,
                            freeform,
                        )
                    }
                    DragKind::Resize(_) => resized(drag, at, size, freeform),
                }
            } else {
                drag.initial
            };
            if draft.rect != Some(rect) {
                draft.rect = Some(rect);
                draft.validated = None;
                cx.notify();
            }
        }
    }

    pub(super) fn moving_content_bounds(&self) -> Option<Rect> {
        match self.content.draft.as_ref()? {
            Draft::Image(draft) => {
                let drag = draft
                    .drag
                    .filter(|drag| matches!(drag.kind, DragKind::Move))?;
                draft.rect.filter(|&rect| rect != drag.initial)
            }
            Draft::Text(draft) => draft.moving_bounds(),
        }
    }

    pub fn content_mouse_up(
        &mut self,
        ev: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.tool, Tool::Text | Tool::EditText | Tool::EditImage) {
            return false;
        }
        if matches!(self.tool, Tool::Text | Tool::EditText) {
            self.text_move(
                self.position(ev.position).map(f64::from),
                ev.modifiers.shift,
                w,
                cx,
            );
            self.text_up(w, cx);
            return true;
        }
        self.update_picture_drag(
            self.position(ev.position).map(f64::from),
            ev.modifiers.shift,
            cx,
        );
        if let Some(Draft::Image(draft)) = self.content.draft.as_mut()
            && let Some(drag) = draft.drag.take()
        {
            if draft
                .rect
                .is_some_and(|r| dimensions(r).into_iter().any(|length| length < 2.))
            {
                draft.rect = Some(drag.initial);
            }
            self.refresh_draft(w, cx);
        }
        true
    }
}

impl DraftPreview {
    fn ready(&self) -> bool {
        self.image.is_some() && !self.checking && self.error.is_none()
    }
}

impl Draft {
    fn status(&self) -> &DraftPreview {
        match self {
            Self::Text(text) => &text.preview,
            Self::Image(image) => &image.preview,
        }
    }

    fn preview(&mut self) -> &mut DraftPreview {
        match self {
            Self::Text(text) => &mut text.preview,
            Self::Image(image) => &mut image.preview,
        }
    }
}

impl Editor {
    pub fn content_overlay(&self, page: usize, cx: &Context<Self>) -> Vec<AnyElement> {
        if self.tool == Tool::Move && page == self.page() {
            return self.component_overlays();
        }
        if page != self.page()
            || !matches!(self.tool, Tool::Text | Tool::EditText | Tool::EditImage)
        {
            return vec![];
        }
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(page)) else {
            return vec![];
        };
        let scale = self.scale;
        let blue = rgb(0x1d73bc);
        let mut overlay = Vec::new();
        if let Some(selection) = self.content.locked {
            selection.area.draw(
                scale,
                [info.width.into(), info.height.into()],
                rgb(0x64748b),
                None,
                true,
                &mut overlay,
            );
            return overlay;
        }
        match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) => return self.text_overlay(draft, info, cx),
            Some(Draft::Image(draft)) => {
                if let Some(image) = draft
                    .preview
                    .image
                    .as_ref()
                    .filter(|_| draft.drag.is_none() && !draft.preview.checking)
                {
                    overlay.push(page_preview(image.clone()));
                }
                if let Some(rect) = draft.rect {
                    let needs_thumbnail = draft.drag.is_some()
                        || draft.preview.checking
                        || draft.preview.image.is_none();
                    if needs_thumbnail && let ImageSource::New { thumbnail, .. } = &draft.source {
                        overlay.push(
                            frame(rect, scale)
                                .overflow_hidden()
                                .child(
                                    img(thumbnail.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::Fill),
                                )
                                .into_any_element(),
                        );
                    }
                    // Clip the current page to the original image for an immediate drag ghost.
                    // The final preview is rendered by the PDF engine after release.
                    if needs_thumbnail
                        && let ImageSource::Existing { original, .. } = draft.source
                        && rect != original
                        && let Some(page_image) = self.preview.image(page, true)
                    {
                        let [ow, oh] = dimensions(original);
                        let [dw, dh] = dimensions(rect);
                        let sx = scale * (dw / ow.max(0.01)) as f32;
                        let sy = scale * (dh / oh.max(0.01)) as f32;
                        overlay.push(
                            frame(rect, scale)
                                .overflow_hidden()
                                .opacity(0.82)
                                .child(
                                    img(page_image)
                                        .absolute()
                                        .left(px(-(original[0] as f32) * sx))
                                        .top(px(-(original[1] as f32) * sy))
                                        .w(px(info.width * sx))
                                        .h(px(info.height * sy))
                                        .object_fit(ObjectFit::Fill),
                                )
                                .into_any_element(),
                        );
                    }
                    let border = if self.picture_overlaps(draft) > 0 {
                        rgb(0xb45309)
                    } else {
                        blue
                    };
                    overlay.push(
                        frame(rect, scale)
                            .border_1()
                            .border_color(border)
                            .cursor(CursorStyle::OpenHand)
                            .into_any_element(),
                    );
                    for (index, [x, y]) in corners(rect).into_iter().enumerate() {
                        let radius = 4. / f64::from(scale).max(0.01);
                        let cursor = if index == 0 || index == 3 {
                            CursorStyle::ResizeUpLeftDownRight
                        } else {
                            CursorStyle::ResizeUpRightDownLeft
                        };
                        overlay.push(
                            frame([x - radius, y - radius, x + radius, y + radius], scale)
                                .bg(white())
                                .border_1()
                                .border_color(border)
                                .cursor(cursor)
                                .into_any_element(),
                        );
                    }
                }
            }
            None => {
                // Outline the editable items to make the click targets discoverable.
                if let Some(items) = self.inventory() {
                    let page_box = [0., 0., f64::from(info.width), f64::from(info.height)];
                    let bounds = items.blocks.iter().map(|block| block.rect).chain(
                        items
                            .images
                            .iter()
                            .map(|image| image.rect)
                            .chain(items.vectors.iter().map(|v| v.rect)),
                    );
                    let cursor = if matches!(self.tool, Tool::Text | Tool::EditText)
                        && !self.text_drag_mode()
                    {
                        CursorStyle::IBeam
                    } else {
                        CursorStyle::OpenHand
                    };
                    overlay.extend(
                        bounds
                            .map(|rect| user_to_view(info, rect))
                            .filter(|rect| intersects(*rect, page_box))
                            .take(400)
                            .map(|rect| {
                                frame(rect, scale)
                                    .border_1()
                                    .border_dashed()
                                    .border_color(rgba(0x1d73bc55))
                                    .cursor(cursor)
                                    .into_any_element()
                            }),
                    );
                }
            }
        }
        overlay
    }

    pub fn content_panel(&self, cx: &Context<Self>) -> Div {
        if self.tool == Tool::Move {
            return self.component_panel(cx);
        }
        let color = self.colors();
        let title = |label: &str| {
            div()
                .pb(px(3.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.to_owned())
        };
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
             selected,
             press: fn(&mut Editor, &mut Window, &mut Context<Editor>)| {
                ui::inspector::panel_control(id, label, selected, color, cx, press)
                    .w_full()
                    .h(px(31.))
                    .aria_selected(selected)
                    .surface(
                        if selected { color.tint } else { color.bg },
                        Some(color.line),
                    )
                    .child(label)
            };
        let text_tool = matches!(self.tool, Tool::Text | Tool::EditText);
        let mut side = ui::inspector::panel();
        if let Some(selection) = self.content.locked {
            let heading = match selection.target {
                ContentTarget::Text(_) => "Locked text",
                ContentTarget::Image(_) => "Locked image",
                ContentTarget::Vector(_) => "Locked artwork",
            };
            return side
                .when(text_tool, |p| p.child(self.text_mode_controls(cx)))
                .child(title(heading))
                .child(line("This lock applies in Baya PDF.".into()))
                .child(
                    ui::labeled(
                        "unlock-content",
                        "lock-open",
                        "Unlock",
                        Command::SetContentLock(false),
                        cx,
                    )
                    .outline()
                    .enabled(self.doc().is_some_and(Document::allows_modification)),
                );
        }
        if self.content.loading {
            return side
                .child(title("Add image"))
                .child(line("Loading the image preview…".into()))
                .child(action(
                    "cancel-image-load",
                    "Cancel",
                    false,
                    Self::cancel_draft,
                ));
        }
        match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) => {
                side = side.child(self.text_mode_controls(cx));
                if !self.text_drag_mode() {
                    return self.text_panel(side, draft, cx);
                }
                side = side
                    .child(line(if draft.index.is_some() {
                        "Drag the text box to move it. Press Delete to remove it.".into()
                    } else {
                        "Drag the text box to move it.".into()
                    }))
                    .children(self.text_draft_validation(draft, cx));
            }
            Some(Draft::Image(draft)) => {
                let label = if matches!(draft.source, ImageSource::New { .. }) {
                    "Place image"
                } else {
                    "Adjust image or artwork"
                };
                side = side.child(title(label));
                if draft.rect.is_none() {
                    side = side
                        .child(line("Click or drag on the page to place the image.".into()))
                        .child(action(
                            "place-image-center",
                            "Center on page",
                            false,
                            Self::center_image,
                        ));
                } else if let Some(rect) = draft.rect {
                    let [width, height] = dimensions(rect);
                    side = side
                        .child(line(format!("{width:.1} × {height:.1} pt")))
                        .child(line(
                            "Drag or use arrow keys to move. Drag a corner to resize. \
                             Hold Shift to change proportions."
                                .into(),
                        ))
                        .when(matches!(draft.source, ImageSource::Existing { .. }), |p| {
                            p.child(line("Press Delete to remove the selected object.".into()))
                        });
                }
                let fields = self.picture_overlaps(draft);
                if fields > 0 {
                    let message = if fields == 1 {
                        "One form field overlaps this placement.".to_owned()
                    } else {
                        format!("{fields} form fields overlap this placement.")
                    };
                    side = side.child(
                        div()
                            .text_size(px(12.))
                            .text_color(color.danger)
                            .child(message),
                    );
                }
                side = side
                    .when(draft.preview.checking, |p| {
                        p.child(line("Updating preview…".into()))
                    })
                    .when_some(draft.preview.error.clone(), |p, error| {
                        p.child(line(error).text_color(color.danger))
                    })
                    .when(
                        fields > 0 && draft.preview.ready() && draft.drag.is_none(),
                        |p| {
                            p.child(ui::inspector::overlap_action(
                                "apply-overlapping-picture",
                                cx.listener(|editor, _, w, cx| {
                                    cx.stop_propagation();
                                    editor.apply_picture_adjustment(true, cx);
                                    editor.apply_queued_picture_nudges(w, cx);
                                }),
                            ))
                        },
                    );
            }
            None => {
                side = side
                    .child(title("Edit page content"))
                    .when_else(
                        text_tool,
                        |p| p.child(self.text_mode_controls(cx)),
                        |p| {
                            p.child(action(
                                "select-content-text",
                                "Edit existing text",
                                false,
                                |editor, w, cx| {
                                    editor.dispatch(Command::Mode(Tool::EditText), w, cx)
                                },
                            ))
                        },
                    )
                    .child(action(
                        "select-content-images",
                        "Edit images and artwork",
                        self.tool == Tool::EditImage,
                        |editor, w, cx| editor.dispatch(Command::Mode(Tool::EditImage), w, cx),
                    ))
                    .child(action(
                        "add-content-image",
                        "Add image…",
                        false,
                        |editor, w, cx| editor.dispatch(Command::Pick(Pick::Image), w, cx),
                    ));
                if text_tool {
                    let message = if self.inventory().is_none() {
                        "Finding editable text…"
                    } else if self
                        .inventory()
                        .is_some_and(|inventory| inventory.blocks.is_empty())
                    {
                        if self.text_drag_mode() {
                            "No existing text here. Switch to Edit text to add some."
                        } else {
                            "No existing text here. Click the page to start typing."
                        }
                    } else if self.text_drag_mode() {
                        "Click text to select it, or drag it to move it."
                    } else {
                        "Click text to edit or blank space to type. Drag across words to select them. Click away to finish editing."
                    };
                    side = side.child(line(message.into()));
                } else if self.tool == Tool::EditImage {
                    let message = match self.inventory() {
                        None => "Finding artwork…",
                        Some(inventory)
                            if inventory.images.is_empty() && inventory.vectors.is_empty() =>
                        {
                            "No editable artwork here. You can add an image."
                        }
                        Some(_) => "Click an image, group or path to move or resize it.",
                    };
                    side = side.child(line(message.into()));
                }
            }
        }
        if self.content.draft.is_some() {
            side = side
                .when(self.tool != Tool::EditImage, |side| {
                    side.child(action(
                        "select-content-images",
                        "Edit images and artwork",
                        false,
                        |editor, w, cx| editor.dispatch(Command::Mode(Tool::EditImage), w, cx),
                    ))
                })
                .child(action(
                    "add-content-image",
                    "Add image…",
                    false,
                    |editor, w, cx| editor.dispatch(Command::Pick(Pick::Image), w, cx),
                ));
        }
        side
    }

    fn text_mode_controls(&self, cx: &Context<Self>) -> Div {
        let color = self.colors();
        ui::inspector::strip(color).children(
            [
                ("text-mode-edit", "Edit text", TextMode::Edit),
                ("text-mode-drag", "Drag text", TextMode::Drag),
            ]
            .map(|(id, label, mode)| {
                let selected = self.content.text_mode == mode;
                ui::inspector::panel_control(id, label, selected, color, cx, move |e, w, cx| {
                    e.set_text_mode(mode, w, cx);
                })
                .debug_selector(move || id.into())
                .aria_toggled(selected.into())
                .flex_1()
                .justify_center()
                .child(label)
            }),
        )
    }

    fn text_draft_validation(&self, draft: &TextDraft, cx: &Context<Self>) -> Option<Div> {
        if !draft.show_validation && !draft.format_pending && !self.text_drag_mode() {
            return None;
        }
        let preview = &draft.preview;
        let overlap = draft.transform().is_none() && self.text_overlaps(draft);
        if !overlap && !preview.checking && preview.error.is_none() {
            return None;
        }
        let color = self.colors();
        Some(col()
            .w_full()
            .gap(px(8.))
            .when(preview.checking, |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color.muted)
                        .child("Updating preview…"),
                )
            })
            .when_some(preview.error.clone(), |el, error| {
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
                .child(ui::inspector::overlap_action(
                    "apply-overlapping-text-draft",
                    cx.listener(|editor, _, w, cx| {
                        cx.stop_propagation();
                        if matches!(editor.content.draft.as_ref(), Some(Draft::Text(d)) if d.format_pending) {
                            editor.apply_text_format(true, w, cx);
                        } else {
                            editor.apply_draft(w, cx, true);
                        }
                    }),
                ))
            }))
    }
}

fn page_preview(image: Arc<RenderImage>) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(img(image).size_full().object_fit(ObjectFit::Fill))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Draft, Drag, DragKind, ImageSource, dimensions, image_box, intersects, resized};
    use crate::{Command, Edit, Editor, Preferences, Root, Tool};
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, point, px, size};
    use std::sync::Arc;

    use baya_pdf_engine::ContentTarget;
    use gpui::{Entity, MouseButton, Pixels, Point};

    fn vector_fixture() -> Arc<Vec<u8>> {
        use std::io::Write as _;
        let path = "0 0 1 rg 240 200 100 80 re f";
        let stream = format!("<< /Length {} >>\nstream\n{path}\nendstream", path.len());
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 580] /Contents 4 0 R >>",
            &stream,
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = [0; 4];
        for (index, object) in objects.into_iter().enumerate() {
            offsets[index] = pdf.len();
            write!(pdf, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
        }
        let xref = pdf.len();
        write!(pdf, "xref\n0 5\n0000000000 65535 f \n").unwrap();
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        write!(
            pdf,
            "trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .unwrap();
        Arc::new(pdf)
    }

    fn picture_view(cx: &mut TestAppContext, overlap: bool) -> (Entity<Editor>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1060.), px(780.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            w.activate_window();
            editor.update(cx, |e, cx| {
                let id = e
                    .session
                    .open_new("Picture edits.pdf", vector_fixture())
                    .unwrap();
                let mut png = std::io::Cursor::new(Vec::new());
                image::RgbImage::new(40, 30)
                    .write_to(&mut png, image::ImageFormat::Png)
                    .unwrap();
                e.session
                    .apply(
                        id,
                        Edit::AddImage {
                            page: 0,
                            rect: Some([60., 340., 160., 420.]),
                            name: "Image.png".into(),
                            bytes: Arc::new(png.into_inner()),
                        },
                    )
                    .unwrap();
                if overlap {
                    e.session
                        .apply(
                            id,
                            Edit::AddField {
                                page: 0,
                                rect: [173., 350., 226., 398.],
                                kind: baya_pdf_engine::NewField::Text { multiline: false },
                                name: Some("Form field".into()),
                            },
                        )
                        .unwrap();
                }
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::EditImage), w, cx);
                e.prepare_content_targets(cx);
            });
        });
        view.run_until_parked();
        (editor, view)
    }

    fn screen_at(
        view: &mut VisualTestContext,
        editor: &Entity<Editor>,
        [x, y]: [f64; 2],
    ) -> Point<Pixels> {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let pos = e.doc().unwrap().info.pages[0].user_to_view_f64(x, y);
            e.page_bounds.get().origin
                + point(px(pos[0] as f32 * e.scale), px(pos[1] as f32 * e.scale))
        })
    }

    fn selected_picture(editor: &Editor) -> (ContentTarget, [f64; 4]) {
        let Some(Draft::Image(draft)) = editor.content.draft.as_ref() else {
            panic!("The picture inspector lost the selection");
        };
        assert!(draft.clean());
        let placement = draft.committed().unwrap();
        let target = if placement.vector {
            ContentTarget::Vector(placement.index)
        } else {
            ContentTarget::Image(placement.index)
        };
        let info = &editor.doc().unwrap().info.pages[0];
        (target, super::view_to_user(info, placement.rect))
    }

    fn check_rect(actual: [f64; 4], expected: [f64; 4]) {
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.1),
            "{actual:?} != {expected:?}"
        );
    }

    #[gpui::test]
    fn inspector_opens_after_pending_picture_adjustment(cx: &mut TestAppContext) {
        let (editor, mut view) = picture_view(cx, false);
        let position = screen_at(&mut view, &editor, [110., 380.]);
        view.simulate_click(position, Default::default());
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert!(e.nudge_image([15., 0.], w, cx));
                e.dispatch(Command::TogglePanel(crate::Panel::Comments), w, cx);
                assert_eq!(e.panel, Some(crate::Panel::Edit));
            });
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            check_rect(
                e.doc().unwrap().page_images(0)[0].rect,
                [75., 340., 175., 420.],
            );
            assert_eq!(e.panel, Some(crate::Panel::Comments));
            assert!(!e.content.is_editing());
        });
    }

    #[gpui::test]
    fn releasing_image_and_artwork_gestures_applies_separate_undo_steps(cx: &mut TestAppContext) {
        let (editor, mut view) = picture_view(cx, false);
        let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
        let start = screen_at(&mut view, &editor, [110., 380.]);
        let intermediate = screen_at(&mut view, &editor, [120., 380.]);
        let release = screen_at(&mut view, &editor, [150., 380.]);
        view.simulate_mouse_down(start, MouseButton::Left, Default::default());
        view.simulate_mouse_move(intermediate, MouseButton::Left, Default::default());
        view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth));
        view.simulate_mouse_up(release, MouseButton::Left, Default::default());
        view.run_until_parked();
        let moved = [100., 340., 200., 420.];
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
            check_rect(e.doc().unwrap().page_images(0)[0].rect, moved);
            let (target, rect) = selected_picture(e);
            assert_eq!(target, ContentTarget::Image(0));
            check_rect(rect, moved);
        });

        let start = screen_at(&mut view, &editor, [200., 340.]);
        let release = screen_at(&mut view, &editor, [230., 320.]);
        let freeform = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        view.simulate_mouse_down(start, MouseButton::Left, freeform);
        view.simulate_mouse_up(release, MouseButton::Left, freeform);
        view.run_until_parked();
        let resized = [100., 320., 230., 420.];
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
            check_rect(selected_picture(e).1, resized);
        });
        view.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        });
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                check_rect(e.doc().unwrap().page_images(0)[0].rect, moved);
                check_rect(selected_picture(e).1, moved);
                e.dispatch(Command::Redo, w, cx);
                check_rect(selected_picture(e).1, resized);
            });
        });
        view.run_until_parked();

        // Select the vector directly, even though the raster image is still selected.
        let start = screen_at(&mut view, &editor, [290., 240.]);
        let release = screen_at(&mut view, &editor, [320., 230.]);
        view.simulate_mouse_down(start, MouseButton::Left, Default::default());
        view.simulate_mouse_move(release, MouseButton::Left, Default::default());
        view.simulate_mouse_up(release, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 3);
                let (target, rect) = selected_picture(e);
                assert_eq!(target, ContentTarget::Vector(0));
                check_rect(rect, [270., 190., 370., 270.]);
                check_rect(e.doc().unwrap().page_images(0)[0].rect, resized);
                e.dispatch(Command::Undo, w, cx);
                check_rect(selected_picture(e).1, [240., 200., 340., 280.]);
            });
        });
    }

    #[gpui::test]
    fn placing_an_imported_image_applies_once_and_redo_reselects_it(cx: &mut TestAppContext) {
        let (editor, mut view) = picture_view(cx, false);
        let mut file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
        image::RgbImage::new(40, 30)
            .write_to(file.as_file_mut(), image::ImageFormat::Png)
            .unwrap();
        let depth = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.stage_image(file.path(), w, cx).unwrap();
                e.doc().unwrap().undo_depth()
            })
        });
        view.run_until_parked();
        let position = screen_at(&mut view, &editor, [65., 160.]);
        view.simulate_click(position, Default::default());
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let before = e.doc().unwrap().page_images(0);
                assert_eq!(before.len(), 2);
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
                let (target, rect) = selected_picture(e);
                assert_eq!(target, ContentTarget::Image(1));
                check_rect(rect, before[1].rect);
                e.dispatch(Command::Undo, w, cx);
                assert_eq!(e.doc().unwrap().page_images(0).len(), 1);
                assert!(e.content.draft.is_none());
                assert_eq!(e.tool, Tool::EditImage);
                e.dispatch(Command::Redo, w, cx);
                let (target, rect) = selected_picture(e);
                assert_eq!(target, ContentTarget::Image(1));
                check_rect(rect, before[1].rect);
            })
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn overlapping_picture_moves_wait_for_confirmation_and_escape_can_discard(
        cx: &mut TestAppContext,
    ) {
        let (editor, mut view) = picture_view(cx, true);
        let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
        let start = screen_at(&mut view, &editor, [110., 380.]);
        let release = screen_at(&mut view, &editor, [150., 380.]);
        for confirm in [false, true] {
            view.simulate_mouse_down(start, MouseButton::Left, Default::default());
            view.simulate_mouse_move(release, MouseButton::Left, Default::default());
            view.simulate_mouse_up(release, MouseButton::Left, Default::default());
            view.run_until_parked();
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                assert_eq!(e.doc().unwrap().undo_depth(), depth);
                check_rect(
                    e.doc().unwrap().page_images(0)[0].rect,
                    [60., 340., 160., 420.],
                );
            });
            let button = view
                .debug_bounds("apply-overlapping-picture")
                .expect("Apply with overlap");
            assert_eq!(button.size.height, px(32.));
            assert!(view.debug_bounds("apply-content-draft").is_none());
            assert!(view.debug_bounds("cancel-content-draft").is_none());
            if confirm {
                view.simulate_click(button.center(), Default::default());
                view.update(|_, cx| {
                    let e = editor.read(cx);
                    assert_eq!(e.doc().unwrap().undo_depth(), depth + 1);
                    check_rect(selected_picture(e).1, [100., 340., 200., 420.]);
                });
            } else {
                view.simulate_keystrokes("escape");
                view.update(|_, cx| {
                    check_rect(selected_picture(editor.read(cx)).1, [60., 340., 160., 420.])
                });
            }
        }
    }

    #[gpui::test]
    fn delete_key_removes_only_the_selected_image_and_undo_restores_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(960.), px(740.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let selected = [60., 340., 160., 420.];
        let neighbor = [240., 200., 340., 280.];
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let blank = e.session.create_blank(500., 580., 1).unwrap();
                let id = e.session.open_new("Images.pdf", blank).unwrap();
                e.switch(Some(id), cx);
                let mut png = std::io::Cursor::new(Vec::new());
                image::RgbImage::new(40, 30)
                    .write_to(&mut png, image::ImageFormat::Png)
                    .unwrap();
                let bytes = Arc::new(png.into_inner());
                for rect in [selected, neighbor] {
                    e.edit(
                        Edit::AddImage {
                            page: 0,
                            rect: Some(rect),
                            name: "Image.png".into(),
                            bytes: bytes.clone(),
                        },
                        cx,
                    )
                    .unwrap();
                }
                e.dispatch(Command::Mode(Tool::EditImage), w, cx);
                e.prepare_content_targets(cx);
            });
        });
        view.run_until_parked();
        let hit = view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let [x, y] = e.doc().unwrap().info.pages[0].user_to_view_f64(110., 380.);
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        });
        view.simulate_click(hit, Default::default());
        view.update(|_, cx| {
            let Some(Draft::Image(draft)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Expected a selected image");
            };
            assert!(matches!(
                draft.source,
                ImageSource::Existing {
                    index: 0,
                    vector: false,
                    ..
                }
            ));
        });
        view.simulate_keystrokes("delete");
        view.update(|_, cx| {
            let e = editor.read(cx);
            let images = e.doc().unwrap().page_images(0);
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].rect, neighbor);
            assert!(e.dialog.is_none() && e.content.draft.is_none());
            assert!(matches!(e.notice_action, Some(Command::Undo)));
        });

        let undo = if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        };
        view.simulate_keystrokes(undo);
        view.update(|_, cx| {
            let images = editor.read(cx).doc().unwrap().page_images(0);
            assert_eq!(images.len(), 2);
            assert_eq!(images[0].rect, selected);
            assert_eq!(images[1].rect, neighbor);
        });
    }

    #[test]
    fn image_drag_uses_the_source_proportions_and_stays_in_bounds() {
        let drag = Drag {
            kind: DragKind::Place,
            from: [550., 70.],
            initial: [360., 70., 600., 190.],
        };
        assert_eq!(
            resized(drag, [596., 140.], [600., 800.], false),
            [550., 70., 600., 95.]
        );
        assert_eq!(
            resized(drag, [596., 140.], [600., 800.], true),
            [550., 70., 596., 140.]
        );
    }

    #[test]
    fn default_image_placement_keeps_aspect_ratio_and_stays_on_page() {
        let rect = image_box([599., 797.], [300., 150.], [600., 800.]);
        assert_eq!(rect, [360., 680., 600., 800.]);
        assert_eq!(dimensions(rect), [240., 120.]);
    }

    #[test]
    fn corner_resize_keeps_opposite_corner_and_aspect_ratio() {
        let drag = Drag {
            kind: DragKind::Resize(0),
            from: [35., 60.],
            initial: [35., 60., 155., 120.],
        };
        let rect = resized(drag, [15., 20.], [400., 400.], false);
        assert_eq!(rect[2..], [155., 120.]);
        assert_eq!(dimensions(rect)[0] / dimensions(rect)[1], 2.);
        assert_eq!(rect[0], 0.);
    }

    #[test]
    fn wrapping_warns_about_new_text_collisions_but_ignores_touching_lines() {
        let old = [4., 10., 24., 21.];
        let neighbor = [4., 21., 36., 35.];
        assert!(!super::grows_into(old, old, neighbor));
        assert!(!super::grows_into(old, [4., 10., 42., 21.5], neighbor));
        assert!(super::grows_into(old, [4., 10., 42., 32.], neighbor));
        assert!(!super::grows_into(old, [40., 12., 67., 30.], neighbor));
    }

    #[test]
    fn field_overlap_requires_area_and_not_just_a_touching_edge() {
        assert!(intersects([0., 0., 10., 10.], [9., 9., 20., 20.]));
        assert!(!intersects([0., 0., 10., 10.], [10., 0., 20., 10.]));
    }
}
