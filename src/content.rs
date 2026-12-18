use super::*;
use baya_pdf_engine::{
    AddedContent, BlockStyle, FontFamily, ImageEdit, PageImage, TextAlign, TextBlock,
    render::PageInfo,
};
use gpui_component::input::{Textarea, TextareaState};
use std::{collections::VecDeque, path::Path};
mod components;
pub(crate) mod handles;
mod picture_drag;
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
    picture_drag: Option<picture_drag::PictureDrag>,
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
    // Keep the engine's image indices intact when hiding codes from artwork tools.
    qr_images: BTreeSet<usize>,
    vectors: Vec<VectorArtwork>,
}

impl Inventory {
    fn images_at(&self, user: [f64; 2]) -> impl Iterator<Item = (usize, &PageImage)> {
        self.images
            .iter()
            .enumerate()
            .rev()
            .filter(move |(_, image)| image.contains(user))
    }

    fn vectors_at(&self, user: [f64; 2], scale: f32) -> impl Iterator<Item = &VectorArtwork> {
        let tolerance = 2. / f64::from(scale).max(0.1);
        self.vectors
            .iter()
            .rev()
            .filter(move |path| path.contains(user, tolerance))
    }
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
    QrCode {
        index: Option<usize>,
        text: String,
        bytes: Arc<Vec<u8>>,
        thumbnail: Arc<RenderImage>,
    },
    Existing(PicturePlacement),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PictureTarget {
    Image(usize),
    Vector(usize),
    // Index among the page's added items, independent of the artwork inventory.
    Added(usize),
}

#[derive(Clone, Copy)]
struct PicturePlacement {
    qr_code: bool,
    target: PictureTarget,
    rect: Rect,
}

impl PicturePlacement {
    fn from_target(target: ContentTarget, rect: Rect, qr_code: bool) -> Option<Self> {
        let target = match target {
            ContentTarget::Image(index) => PictureTarget::Image(index),
            ContentTarget::Vector(index) => PictureTarget::Vector(index),
            ContentTarget::Text(_) => return None,
        };
        Some(Self {
            qr_code,
            target,
            rect,
        })
    }

    fn draft(self) -> Draft {
        Draft::Image(Box::new(ImageDraft {
            qr_code: self.qr_code,
            source: ImageSource::Existing(self),
            rect: Some(self.rect),
            drag: None,
            preview: DraftPreview::default(),
            validated: None,
        }))
    }
}

fn page_codes(
    doc: &Document,
    page: usize,
) -> impl Iterator<Item = (usize, &baya_pdf_engine::AddedImage)> {
    doc.added()
        .iter()
        .filter(move |item| item.page == page)
        .enumerate()
        .filter_map(|(index, item)| match &item.content {
            AddedContent::Image(image) if image.qr_text.is_some() => Some((index, image)),
            _ => None,
        })
}

fn added_image(doc: &Document, page: usize, index: usize) -> Option<&baya_pdf_engine::AddedImage> {
    let item = doc
        .added()
        .iter()
        .filter(|item| item.page == page)
        .nth(index)?;
    match &item.content {
        AddedContent::Image(image) => Some(image),
        AddedContent::Text(_) => None,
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
    qr_code: bool,
    source: ImageSource,
    rect: Option<Rect>,
    drag: Option<Drag>,
    preview: DraftPreview,
    validated: Option<PictureValidation>,
}

impl ImageDraft {
    fn committed(&self) -> Option<PicturePlacement> {
        match self.source {
            ImageSource::Existing(placement) => Some(placement),
            ImageSource::New { .. } | ImageSource::QrCode { .. } => None,
        }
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
pub(super) struct Drag {
    kind: DragKind,
    from: [f64; 2],
    initial: Rect,
}

impl Drag {
    pub(super) fn pick(initial: Rect, from: [f64; 2], zoom: f32) -> Option<Self> {
        let kind = match picture_corner(initial, from, 9. / f64::from(zoom.max(0.1))) {
            Some(corner) => DragKind::Resize(corner),
            None if contains(initial, from, 0.) => DragKind::Move,
            None => return None,
        };
        Some(Self {
            kind,
            from,
            initial,
        })
    }

    pub(super) fn update(
        self,
        at: [f64; 2],
        size: [f64; 2],
        snap: alignment::Snap,
        shift: bool,
        qr: bool,
    ) -> Rect {
        let delta = [at[0] - self.from[0], at[1] - self.from[1]];
        if delta[0].hypot(delta[1]) <= 1. {
            return self.initial;
        }
        match self.kind {
            DragKind::Move => move_within(
                self.initial,
                snap.movement(self.initial, delta, shift),
                size,
            ),
            DragKind::Place => resized(
                Self {
                    from: snap.point(self.from),
                    ..self
                },
                snap.point(at),
                size,
                shift,
            ),
            DragKind::Resize(corner) => {
                // Measure from the pointer-down position, even when the grab was off-center.
                let points = corners(self.initial);
                let handle = points[corner];
                let opposite = points[3 - corner];
                let freeform = shift && !qr;
                let direction =
                    (!freeform).then(|| [handle[0] - opposite[0], handle[1] - opposite[1]]);
                let snapped = snap.resize_delta(handle, delta, direction);
                let target = [handle[0] + snapped[0], handle[1] + snapped[1]];
                resized(self, target, size, freeform)
            }
        }
    }

    pub(super) fn moving(self) -> bool {
        matches!(self.kind, DragKind::Move)
    }
}

pub(super) fn picture_controls(
    rect: Rect,
    zoom: f32,
    page: [f64; 2],
    accent: Rgba,
    drag: Option<Drag>,
) -> Vec<AnyElement> {
    let active = drag.map(|drag| drag.kind);
    let mut controls = vec![
        frame(rect, zoom)
            .border_1()
            .border_color(accent)
            .cursor(if matches!(active, Some(DragKind::Move)) {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .into_any_element(),
    ];
    for (i, [x, y]) in corners(rect).into_iter().enumerate() {
        let cursor = if i == 0 || i == 3 {
            CursorStyle::ResizeUpLeftDownRight
        } else {
            CursorStyle::ResizeUpRightDownLeft
        };
        // Keep the whole grip visible even when the image is flush with a page edge.
        let center = |v: f64, limit: f64| {
            let extent = limit as f32 * zoom;
            let radius = 4.0_f32.min(extent / 2.);
            px((v as f32 * zoom).clamp(radius, extent - radius))
        };
        let at = point(center(x, page[0]), center(y, page[1]));
        let pressed = matches!(active, Some(DragKind::Resize(corner)) if corner == i);
        let hit = px(9.);
        controls.push(
            div()
                .absolute()
                .left(at.x - hit)
                .top(at.y - hit)
                .size(hit * 2.)
                .child(handles::resize_handle(point(hit, hit), accent, pressed))
                .cursor(cursor)
                .into_any_element(),
        );
    }
    controls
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

// The same flip converts between top-left view and bottom-left added-content coordinates.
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
    let [width, height] = dimensions(rect);
    let radius = tolerance.min(0.45 * width.min(height));
    corners(rect)
        .iter()
        .position(|corner| (at[0] - corner[0]).hypot(at[1] - corner[1]) < radius)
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

pub(super) fn frame(rect: Rect, scale: f32) -> Div {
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
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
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

    pub(super) fn qr_at(&self, at: [f64; 2]) -> Option<(usize, Rect, String)> {
        let doc = self.doc()?;
        let page = self.page();
        let info = doc.info.pages.get(page)?;
        let (index, image) = page_codes(doc, page)
            .filter(|(_, image)| contains(view_to_added(info, image.rect), at, 0.))
            .last()?;
        Some((
            index,
            view_to_added(info, image.rect),
            image.qr_text.clone()?,
        ))
    }

    fn picture_at(&self, at: [f64; 2], info: &PageInfo) -> Option<(usize, Rect, bool)> {
        let inventory = self.inventory()?;
        let user = info.view_to_user_f64(at[0], at[1]);
        let pictures = inventory
            .images_at(user)
            .filter(|(index, _)| !inventory.qr_images.contains(index))
            .map(|(index, image)| (index, user_to_view(info, image.rect), false));
        let paths = inventory
            .vectors_at(user, self.scale)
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
            .filter(|_| matches!(tool, Tool::Text | Tool::EditText | Tool::Move))
            .and_then(|doc| doc.canvas_targets_job(page, false));
        let pictures = self
            .doc()
            .filter(|_| matches!(tool, Tool::EditImage | Tool::QrCode | Tool::Move))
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
                qr_images: BTreeSet::new(),
                vectors: vec![],
            });
            return;
        }
        let codes: std::collections::HashSet<_> = self
            .doc()
            .into_iter()
            .filter(|_| tool == Tool::EditImage)
            .flat_map(|doc| page_codes(doc, page).map(|(_, code)| code.image))
            .collect();
        let work = cx.background_spawn(async move {
            let (blocks, _, frames) = text.map(|job| job()).unwrap_or_default();
            let (_, images, _) = pictures.map(|job| job()).unwrap_or_default();
            let qr_images = images
                .iter()
                .enumerate()
                .filter(|(_, image)| image.object.is_some_and(|id| codes.contains(&id)))
                .map(|(index, _)| index)
                .collect();
            let vectors = vectors.map(|job| job()).unwrap_or_default();
            (blocks, frames, images, qr_images, vectors)
        });
        cx.spawn(async move |editor, cx| {
            let (blocks, frames, images, qr_images, vectors) = work.await;
            let _ = editor.update(cx, |editor, cx| {
                if editor.content.inventory_pending == Some(key) {
                    editor.content.inventory_pending = None;
                    if editor.inventory_key() == Some(key) {
                        editor.content.inventory = Some(Inventory {
                            key,
                            blocks,
                            frames,
                            images,
                            qr_images,
                            vectors,
                        });
                        editor.finish_component_clicks(cx);
                        editor.prepare_selected_picture(cx);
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
                    ImageSource::QrCode {
                        index, text, bytes, ..
                    } => Edit::SetQrCode {
                        page,
                        index: *index,
                        rect: view_to_added(info, rect),
                        text: text.clone(),
                        png: bytes.clone(),
                    },
                    ImageSource::Existing(original) => {
                        if original.rect == rect {
                            return None;
                        }
                        match original.target {
                            PictureTarget::Vector(index) => Edit::MoveVectorArtwork {
                                page,
                                index,
                                rect: view_to_user(info, rect),
                            },
                            PictureTarget::Image(index) => Edit::EditPageImage {
                                page,
                                index,
                                change: ImageEdit::Move(view_to_user(info, rect)),
                            },
                            PictureTarget::Added(index) => {
                                let mut image = added_image(self.doc()?, page, index)?.clone();
                                image.rect = view_to_added(info, rect);
                                Edit::UpdateContent {
                                    page,
                                    index,
                                    content: AddedContent::Image(image),
                                }
                            }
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
                                    PicturePlacement::from_target(target, user_to_view(&info, rect), draft.qr_code)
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

    fn begin_image_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        ensure!(
            !self.content.is_editing() || self.clean_picture_selection(),
            "Finish the current edit before adding another image."
        );
        self.clear_notice();
        self.select_editor_tool(
            Tool::EditImage,
            ui::compact_workspace(window.viewport_size().width.into()),
            window,
            cx,
        );
        Ok(())
    }

    fn place_new_image(&mut self, source: ImageSource, rect: Option<Rect>) {
        self.content.draft = Some(Draft::Image(Box::new(ImageDraft {
            qr_code: matches!(source, ImageSource::QrCode { .. }),
            source,
            rect,
            drag: None,
            preview: Default::default(),
            validated: None,
        })));
    }

    pub(super) fn stage_qr_code(
        &mut self,
        rect: Rect,
        index: Option<usize>,
        text: String,
        qr: &qr_code::Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            self.doc().is_some_and(Document::allows_modification),
            "This document is read-only."
        );
        if let Some(index) = index {
            let doc = self.doc().context("Open a PDF first.")?;
            let old =
                added_image(doc, self.page(), index).context("The QR code is unavailable.")?;
            if old.qr_text.as_ref() == Some(&text)
                && view_to_added(&doc.info.pages[self.page()], old.rect) == rect
            {
                return Ok(());
            }
        }
        self.place_new_image(
            ImageSource::QrCode {
                index,
                text,
                bytes: qr.png()?,
                thumbnail: qr.image.clone(),
            },
            Some(rect),
        );
        self.refresh_draft(window, cx);
        Ok(())
    }

    pub fn stage_image(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.begin_image_placement(window, cx)?;
        let path = path.to_owned();
        let name = document::name(&path);
        let ticket = self.content.ticket.fetch_add(1, Ordering::Relaxed) + 1;
        self.content.loading = true;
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
                        Ok(source) => editor.place_new_image(source, None),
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

    pub(super) fn begin_qr_edit(&mut self, index: usize, rect: Rect, cx: &mut Context<Self>) {
        self.content.draft = None;
        self.prepare_picture_drag(vec![PictureTarget::Added(index)], rect, cx);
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
        let mut step = PictureStep {
            before: draft.committed(),
            after: validated.placement,
        };
        // QR codes always use the added item so that resizing retains their text.
        // Regular pictures also use it when clipping prevents inventory lookup.
        let (id, page, _, _) = key;
        let Some(doc) = self.doc() else { return };
        let added = if step.after.is_none() {
            match &edit {
                Edit::AddImage { .. } | Edit::SetQrCode { index: None, .. } => {
                    Some(doc.added().iter().filter(|item| item.page == page).count())
                }
                Edit::SetQrCode {
                    index: Some(index), ..
                } => {
                    step.before = added_image(doc, page, *index).map(|image| PicturePlacement {
                        qr_code: true,
                        target: PictureTarget::Added(*index),
                        rect: view_to_added(&doc.info.pages[page], image.rect),
                    });
                    Some(*index)
                }
                Edit::UpdateContent { index, .. } => Some(*index),
                _ => None,
            }
        } else {
            None
        };
        let qr_code = draft.qr_code;
        let image = draft.preview.image.clone();
        let placed = match &draft.source {
            ImageSource::New { thumbnail, .. }
            | ImageSource::QrCode {
                index: None,
                thumbnail,
                ..
            } if self.preview.main_ready(page) => self
                .preview
                .image(page, true)
                .map(|paper| (paper, thumbnail.clone())),
            _ => None,
        };
        let replaces_code = matches!(edit, Edit::SetQrCode { index: Some(_), .. });
        if let Err(error) = self.session.apply(id, edit) {
            if let Some(Draft::Image(draft)) = self.content.draft.as_mut() {
                draft.preview.error = Some(error.to_string());
            }
            self.content.picture_nudges.clear();
            cx.notify();
            return;
        }

        if let Some(index) = added
            && let Some(doc) = self.doc()
            && let Some(image) = added_image(doc, page, index)
        {
            step.after = Some(PicturePlacement {
                qr_code,
                target: PictureTarget::Added(index),
                rect: view_to_added(&doc.info.pages[page], image.rect),
            });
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
            if let (Some(placement), Some((paper, thumbnail))) = (step.after, placed) {
                self.remember_placement(next_key, placement, paper, thumbnail, cx);
            } else if replaces_code {
                self.discard_picture_drag(cx);
            } else {
                self.follow_placement(key, next_key, step);
            }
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
                qr_images: BTreeSet::new(),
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
                let Some(original) = draft.committed() else {
                    return false;
                };
                let edit = match original.target {
                    PictureTarget::Vector(index) => Edit::DeleteVectorArtwork { page, index },
                    PictureTarget::Image(index) => Edit::EditPageImage {
                        page,
                        index,
                        change: ImageEdit::Delete,
                    },
                    PictureTarget::Added(index) => Edit::DeleteContent { page, index },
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
        if !matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
        ) {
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
                && (self.tool == Tool::QrCode || self.inventory().is_some())
                && draft.rect.is_some_and(|rect| {
                    !contains(rect, at, 0.) && picture_corner(rect, at, tolerance).is_none()
                })
            {
                self.content.draft = None;
            }
        }
        if self.tool == Tool::QrCode && self.content.draft.is_none() {
            // Let the canvas open the anchored QR editor instead of picking artwork.
            return false;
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
                Some(initial) => Drag::pick(initial, at, self.scale),
            };
            draft.drag = drag;
        }
        self.prepare_selected_picture(cx);
        cx.notify();
        true
    }

    pub fn content_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
        ) {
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
            let snap = self.prefs.alignment.snap(size, self.scale);
            let rect = drag.update(at, size, snap, freeform, draft.qr_code);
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
        if !matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
        ) {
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
            // A click can land on a corner grip, especially at low zoom.
            if draft.qr_code && draft.clean() && contains(drag.initial, drag.from, 0.) {
                self.start_qr(drag.from.map(|x| x as f32), w, cx);
            } else {
                self.refresh_draft(w, cx);
            }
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
                    if needs_thumbnail
                        && let ImageSource::New { thumbnail, .. }
                        | ImageSource::QrCode { thumbnail, .. } = &draft.source
                    {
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
                    // Vector artwork still uses a clipped page preview.
                    if needs_thumbnail
                        && let Some(PicturePlacement {
                            rect: original,
                            target: PictureTarget::Vector(_),
                            ..
                        }) = draft.committed()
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
                    overlay.extend(picture_controls(
                        rect,
                        scale,
                        [info.width.into(), info.height.into()],
                        border,
                        draft.drag,
                    ));
                } else if let ImageSource::New { thumbnail, .. } = &draft.source
                    && self.dialog.is_none()
                    && self.comment.is_none()
                {
                    overlay.push(cursor::image_preview(thumbnail.clone()).into_any_element());
                }
            }
            None => {
                // Outline the editable items to make the click targets discoverable.
                if self.tool != Tool::QrCode
                    && let Some(items) = self.inventory()
                {
                    let page_box = [0., 0., f64::from(info.width), f64::from(info.height)];
                    let bounds = items.blocks.iter().map(|block| block.rect).chain(
                        items
                            .images
                            .iter()
                            .enumerate()
                            .filter(|(index, _)| !items.qr_images.contains(index))
                            .map(|(_, image)| image.rect)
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
             press: fn(&mut Editor, &mut Window, &mut Context<Editor>)| {
                ui::inspector::panel_control(id, label, false, color, cx, press)
                    .w_full()
                    .h(px(31.))
                    .surface(color.bg, Some(color.line))
                    .child(label)
            };
        let add_image = || Self::add_image_button("add-content-image", cx);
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
                .child(action("cancel-image-load", "Cancel", Self::cancel_draft));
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
                if !draft.qr_code {
                    side = side.child(title(if matches!(draft.source, ImageSource::New { .. }) {
                        "Add image"
                    } else {
                        "Move or resize artwork"
                    }));
                }
                if draft.rect.is_none() {
                    side = side
                        .child(line("Click to place or drag to set the size.".into()))
                        .child(action(
                            "place-image-center",
                            "Center on page",
                            Self::center_image,
                        ));
                } else if let Some(rect) = draft.rect {
                    let [width, height] = dimensions(rect);
                    side = side
                        .child(line(format!("{width:.1} × {height:.1} pt")))
                        .child(line(if draft.qr_code {
                            "Use the arrow keys to move the code.".into()
                        } else {
                            "Drag or use arrow keys to move. Drag a corner to resize. Hold Shift to change proportions.".into()
                        }))
                        .when(draft.committed().is_some(), |p| {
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
                    .child(
                        row()
                            .justify_between()
                            .child(title("Edit page content"))
                            .child(add_image()),
                    )
                    .when_else(
                        text_tool,
                        |p| p.child(self.text_mode_controls(cx)),
                        |p| {
                            p.child(action(
                                "select-content-text",
                                "Edit existing text",
                                |editor, w, cx| {
                                    editor.dispatch(Command::Mode(Tool::EditText), w, cx)
                                },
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
                    side = side.child(line(message.into()));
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
                    side = side.child(line(message.into()));
                }
            }
        }
        side.when(
            self.tool != Tool::QrCode && self.content.draft.is_some(),
            |side| side.child(add_image()),
        )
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
                .without_pressed_fill()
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

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn continuous_scroll_keeps_edit_tools_in_place(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(780.)), |w, cx| {
            let view = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.dispatch_action(crate::ToggleContinuous);
        for tool in [Tool::EditText, Tool::EditImage, Tool::Move] {
            view.update(|w, cx| {
                editor.update(cx, |e, cx| e.dispatch(Command::Mode(tool), w, cx));
                w.draw(cx).clear(cx);
            });
            view.run_until_parked();
            let page = view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                assert!(e.inventory().is_some());
                e.page()
            });
            let before = view.debug_bounds("edit-page-content").unwrap();
            view.update(|w, cx| {
                let scroll = &editor.read(cx).canvas_scroll;
                let y = if page == 0 {
                    -scroll.max_offset().y
                } else {
                    px(0.)
                };
                scroll.set_offset(point(px(0.), y));
                editor.update(cx, |_, cx| cx.notify());
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                assert_ne!(e.page(), page);
                assert!(e.inventory().is_none());
            });
            assert_eq!(view.debug_bounds("edit-page-content").unwrap(), before);
            view.run_until_parked();
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                assert!(editor.read(cx).inventory().is_some());
            });
            assert_eq!(view.debug_bounds("edit-page-content").unwrap(), before);
        }
    }

    fn page_fixture(path: &str) -> Arc<Vec<u8>> {
        use std::io::Write as _;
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
                    .open_new(
                        "Picture edits.pdf",
                        page_fixture("0 0 1 rg 240 200 100 80 re f"),
                    )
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
        let target = match placement.target {
            super::PictureTarget::Image(index) => ContentTarget::Image(index),
            super::PictureTarget::Vector(index) => ContentTarget::Vector(index),
            super::PictureTarget::Added(_) => panic!("expected a page inventory target"),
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
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.doc().unwrap().undo_depth(), depth);
            assert!(e.picture_drag_layers(0).is_some());
        });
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
    fn move_tool_selects_imported_image_and_qr_on_guide_cover(cx: &mut TestAppContext) {
        let (editor, mut view) = picture_view(cx, false);
        let mut file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
        image::RgbImage::new(160, 160)
            .write_to(file.as_file_mut(), image::ImageFormat::Png)
            .unwrap();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Example, w, cx);
                e.stage_image(file.path(), w, cx).unwrap();
            });
        });
        view.run_until_parked();
        let position = screen_at(&mut view, &editor, [100., 452.]);
        view.simulate_click(position, Default::default());
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Mode(Tool::QrCode), w, cx);
            });
        });
        let position = screen_at(&mut view, &editor, [288., 456.]);
        view.simulate_click(position, Default::default());
        view.simulate_input("https://example.com");
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        view.simulate_keystrokes("g");
        view.run_until_parked();
        let images = view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tool, Tool::Move);
            let images = &e.inventory().unwrap().images;
            assert_eq!(images.len(), 2);
            [images[0].rect, images[1].rect]
        });
        for (index, [l, b, r, t]) in images.into_iter().enumerate() {
            let hit = screen_at(&mut view, &editor, [(l + r) / 2., (b + t) / 2.]);
            view.simulate_click(hit, Default::default());
            view.run_until_parked();
            view.update(|_, cx| assert_eq!(editor.read(cx).component_overlays().len(), 2));
            view.simulate_keystrokes("right");
            view.run_until_parked();
            view.update(|_, cx| {
                let e = editor.read(cx);
                check_rect(
                    e.inventory().unwrap().images[index].rect,
                    [l + 1., b, r + 1., t],
                );
            });
        }

        // Reopen the saved cover, then Shift-select and drag both objects together.
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e.session.save_bytes(e.id().unwrap()).unwrap();
                let id = e.session.open("cover.pdf", None, bytes, None).unwrap();
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::Move), w, cx);
            });
        });
        view.run_until_parked();
        let logo = screen_at(&mut view, &editor, [180., 372.]);
        let qr = screen_at(&mut view, &editor, [342., 402.]);
        let end = screen_at(&mut view, &editor, [200., 362.]);
        view.simulate_click(logo, Default::default());
        view.simulate_click(
            qr,
            gpui::Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        view.simulate_mouse_down(logo, MouseButton::Left, Default::default());
        view.simulate_mouse_move(end, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.picture_drag_layers(0).is_some());
            for (image, [l, b, r, t]) in e.doc().unwrap().page_images(0).iter().zip(images) {
                check_rect(image.rect, [l + 1., b, r + 1., t]);
            }
        });
        view.simulate_mouse_up(end, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let moved = editor.read(cx).doc().unwrap().page_images(0);
            assert_eq!(moved.len(), 2);
            for (image, [l, b, r, t]) in moved.iter().zip(images) {
                check_rect(image.rect, [l + 21., b - 10., r + 21., t - 10.]);
            }
        });
    }

    #[gpui::test]
    fn move_tool_picks_qr_over_smaller_page_items(cx: &mut TestAppContext) {
        let (editor, mut view) = picture_view(cx, false);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.edit(
                    Edit::AddText {
                        page: 0,
                        text: baya_pdf_engine::AddedText {
                            rect: [165., 290., 230., 320.],
                            text: "Label".into(),
                            size: 14.,
                            ..Default::default()
                        },
                    },
                    cx,
                )
                .unwrap();
                e.dispatch(Command::Mode(Tool::QrCode), w, cx);
            });
        });
        let position = screen_at(&mut view, &editor, [144., 360.]);
        view.simulate_click(position, Default::default());
        view.simulate_input("https://example.com");
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        let (qr, label) = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.dispatch(Command::Mode(Tool::Move), w, cx);
                let doc = e.doc().unwrap();
                let [l, b, r, t] = doc.text_blocks(0)[0].rect;
                (doc.page_images(0)[1].rect, [(l + r) / 2., (b + t) / 2.])
            })
        });
        view.run_until_parked();
        // The QR covers part of the image and vector, plus the entire label.
        for at in [[150., 350.], [246., 270.], label] {
            let hit = screen_at(&mut view, &editor, at);
            view.simulate_click(hit, Default::default());
            view.simulate_keystrokes("right");
            view.run_until_parked();
            view.update(|_, cx| {
                let doc = editor.read(cx).doc().unwrap();
                check_rect(
                    doc.page_images(0)[1].rect,
                    [qr[0] + 1., qr[1], qr[2] + 1., qr[3]],
                );
            });
            view.dispatch_action(gpui_component::input::Undo);
            view.run_until_parked();
        }

        // Move still treats a reopened QR as a single page component.
        let underlying = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e.session.save_bytes(e.id().unwrap()).unwrap();
                let id = e.session.open("saved.pdf", None, bytes, None).unwrap();
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::Move), w, cx);
                e.doc().unwrap().page_images(0)[0].rect
            })
        });
        view.run_until_parked();
        let start = screen_at(&mut view, &editor, [150., 350.]);
        let end = screen_at(&mut view, &editor, [170., 340.]);
        view.simulate_mouse_down(start, MouseButton::Left, Default::default());
        view.simulate_mouse_move(end, MouseButton::Left, Default::default());
        view.simulate_mouse_up(end, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let images = editor.read(cx).doc().unwrap().page_images(0);
            check_rect(images[0].rect, underlying);
            check_rect(
                images[1].rect,
                [qr[0] + 20., qr[1] - 10., qr[2] + 20., qr[3] - 10.],
            );
        });
    }

    #[gpui::test]
    fn qr_placement_survives_pdf_reopen_and_image_export(cx: &mut TestAppContext) {
        const LINK: &str = "https://example.com/path?q=42";
        let (editor, mut view) = picture_view(cx, false);
        for image_input in [false, true] {
            let depth = view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    if image_input {
                        let mut input = std::io::Cursor::new(Vec::new());
                        image::RgbImage::from_pixel(600, 600, image::Rgb([120, 140, 160]))
                            .write_to(&mut input, image::ImageFormat::Png)
                            .unwrap();
                        let (_, pdf) = e
                            .session
                            .convert_to_pdf("photo.png", &Arc::new(input.into_inner()))
                            .unwrap();
                        let id = e.session.open_new("photo.png.pdf", pdf).unwrap();
                        e.switch(Some(id), cx);
                    }
                    e.dispatch(Command::Mode(Tool::QrCode), w, cx);
                    e.doc().unwrap().undo_depth()
                })
            });
            let position = screen_at(&mut view, &editor, [60., 160.]);
            view.simulate_click(position, Default::default());
            view.simulate_input(LINK);
            view.simulate_keystrokes("enter");
            view.run_until_parked();
            view.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    let doc = e.doc().unwrap();
                    assert_eq!(doc.undo_depth(), depth + 1);
                    let bytes = e.session.save_bytes(doc.id).unwrap();
                    let mut verify = crate::document::session();
                    let id = verify.open("saved.pdf", None, bytes, None).unwrap();
                    let saved = verify.get(id).unwrap();
                    assert_eq!(saved.page_images(0).len(), 2);
                    let rect =
                        super::user_to_view(&saved.info.pages[0], saved.page_images(0)[1].rect);
                    let [width, height] = dimensions(rect);
                    assert!((width - height).abs() < 0.01);
                    let png = baya_pdf_engine::export::Exporter::new(saved)
                        .png(0, 144.)
                        .unwrap();
                    let page = image::load_from_memory(&png).unwrap().into_luma8();
                    let code =
                        qrcodegen::QrCode::encode_text(LINK, qrcodegen::QrCodeEcc::Medium).unwrap();
                    let modules = code.size() + 8;
                    for y in 0..modules {
                        for x in 0..modules {
                            let center = |origin, n| {
                                (2. * (origin + (f64::from(n) + 0.5) * width / f64::from(modules)))
                                    as u32
                            };
                            let pixel = page.get_pixel(center(rect[0], x), center(rect[1], y));
                            assert_eq!(
                                pixel[0] < 128,
                                code.get_module(x - 4, y - 4),
                                "module {x}, {y}"
                            );
                        }
                    }
                    e.dispatch(Command::Undo, w, cx);
                    assert_eq!(e.doc().unwrap().page_images(0).len(), 1);
                });
            });
        }
    }

    #[gpui::test]
    fn placed_image_stays_editable_without_an_artwork_inventory(cx: &mut TestAppContext) {
        let (editor, mut view) = picture_view(cx, false);
        // A valid page that exceeds the image inventory's clip budget.
        let clips = "0 0 500 580 re W n\n".repeat(257);
        let mut file = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
        image::RgbImage::new(40, 30)
            .write_to(file.as_file_mut(), image::ImageFormat::Png)
            .unwrap();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let pdf = page_fixture(&format!("q\n{clips}Q"));
                let id = e.session.open_new("Clipped.pdf", pdf).unwrap();
                e.switch(Some(id), cx);
                e.stage_image(file.path(), w, cx).unwrap();
            });
        });
        view.run_until_parked();
        let start = screen_at(&mut view, &editor, [60., 360.]);
        let end = screen_at(&mut view, &editor, [140., 300.]);
        view.simulate_mouse_down(start, MouseButton::Left, Default::default());
        view.simulate_mouse_up(end, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.doc().unwrap().page_images(0).is_empty());
            assert!(e.clean_picture_selection());
        });
        let resized = screen_at(&mut view, &editor, [180., 270.]);
        view.simulate_mouse_down(end, MouseButton::Left, Default::default());
        view.simulate_mouse_up(resized, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            let doc = e.doc().unwrap();
            assert_eq!(doc.added().len(), 1);
            check_rect(
                super::added_image(doc, 0, 0).unwrap().rect,
                [60., 270., 180., 360.],
            );
            assert!(e.clean_picture_selection());
        });
        view.simulate_keystrokes("delete");
        view.update(|_, cx| assert!(editor.read(cx).doc().unwrap().added().is_empty()));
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
                e.dispatch(Command::Pick(crate::Pick::Image), w, cx);
                e.doc().unwrap().undo_depth()
            })
        });
        cx.simulate_path_prompt_response(|_| Some(vec![file.path().to_owned()]));
        view.run_until_parked();
        let position = screen_at(&mut view, &editor, [65., 160.]);
        let thumbnail = |view: &mut VisualTestContext| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                w.rendered_scene()
                    .polychrome_sprites
                    .iter()
                    .find_map(|sprite| {
                        let bounds = sprite.bounds.map(|v| px(v.0 / w.scale_factor()));
                        (bounds.size == size(px(48.), px(36.))).then_some(bounds)
                    })
            })
        };
        view.simulate_mouse_move(position, None, Default::default());
        let preview = thumbnail(&mut view).expect("thumbnail beside the pointer");
        assert!(preview.left() > position.x && preview.top() > position.y);
        let delta = point(px(20.), px(12.));
        view.simulate_mouse_move(position + delta, None, Default::default());
        assert_eq!(thumbnail(&mut view).unwrap().origin, preview.origin + delta);
        view.simulate_mouse_move(point(px(1.), px(1.)), None, Default::default());
        assert!(thumbnail(&mut view).is_none());
        view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth));
        view.simulate_click(position, Default::default());
        view.run_until_parked();
        assert!(thumbnail(&mut view).is_none());
        let grip = view.update(|w, _| {
            let outlines: Vec<_> = w
                .rendered_scene()
                .quads
                .iter()
                .filter(|q| q.border_color == gpui::Hsla::from(gpui::rgb(0x1d73bc)))
                .map(|q| q.bounds.map(|v| px(v.0 / w.scale_factor())))
                .collect();
            let frame = outlines.iter().find(|b| b.size.width > px(8.)).unwrap();
            assert!((frame.origin - position).magnitude() < 2.);
            // GPUI may split a single border into several masked quads.
            for corner in [
                frame.origin,
                frame.top_right(),
                frame.bottom_left(),
                frame.bottom_right(),
            ] {
                assert!(
                    outlines
                        .iter()
                        .any(|b| b.size == size(px(8.), px(8.)) && b.contains(&corner))
                );
            }
            frame.bottom_right()
        });
        view.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        view.simulate_mouse_up(grip + delta, MouseButton::Left, Default::default());
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert!(dimensions(selected_picture(e).1)[0] > 40.);
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
                e.dispatch(Command::Undo, w, cx);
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
                ImageSource::Existing(super::PicturePlacement {
                    target: super::PictureTarget::Image(0),
                    ..
                })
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
