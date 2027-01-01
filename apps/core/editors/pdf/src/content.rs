use super::*;
use crate::geometry::{Rect, dimensions, move_within, normalized, user_to_view, view_to_user};
use crate::ui::raster;
use gpui_component::input::{Textarea, TextareaState};
use skaf_pdf_engine::{
    AddedContent, BlockStyle, FontFamily, ImageEdit, TextAlign, TextBlock, render::PageInfo,
};
use std::{collections::VecDeque, path::Path};
mod adjustment;
mod components;
mod draft;
pub(crate) mod handles;
mod interaction;
mod overlay;
mod panel;
mod placement;
mod targets;
use handles::{BoxFrame, Control};
use overlay::page_preview;
use targets::InventoryState;
mod inventory;
use inventory::{Inventory, page_codes};
mod picture;
mod picture_drag;
mod plan;
mod ranges;
use picture::{ImageSource, PicturePlacement, PictureTarget};
pub(super) use picture_drag::picture_tile;
mod text;
mod typography;
use skaf_pdf_engine::ContentTarget;
mod locks;
use locks::Selection;
use text::{FormatIntent, TextDraft};

#[derive(Default)]
pub struct Content {
    draft: Option<Draft>,
    continuation: DraftContinuation,
    #[cfg(test)]
    effects: Vec<(Command, DocId, usize, usize)>,
    components: components::Selection,
    text_mode: TextMode,
    locked: Option<Selection>,
    image_load: ImageLoad,
    ticket: Arc<AtomicU64>,
    inventory: InventoryState,
    picture_history: Option<PictureHistory>,
    picture_drag: Option<picture_drag::PictureDrag>,
    picture_nudges: VecDeque<[f64; 2]>,
    fonts: InstalledCatalog,
}

#[derive(Default)]
enum InstalledCatalog {
    #[default]
    Unrequested,
    Scanning(Rc<()>),
    Ready(Vec<skaf_pdf_engine::text_fonts::FontFile>),
}

impl InstalledCatalog {
    fn begin(&mut self) -> Option<Rc<()>> {
        if !matches!(self, Self::Unrequested) {
            return None;
        }
        let request = Rc::new(());
        *self = Self::Scanning(request.clone());
        Some(request)
    }

    fn finish(
        &mut self,
        request: &Rc<()>,
        fonts: Vec<skaf_pdf_engine::text_fonts::FontFile>,
    ) -> bool {
        if !matches!(self, Self::Scanning(active) if Rc::ptr_eq(active, request)) {
            return false;
        }
        *self = Self::Ready(fonts);
        true
    }

    fn fonts(&self) -> Option<&[skaf_pdf_engine::text_fonts::FontFile]> {
        match self {
            Self::Ready(fonts) => Some(fonts),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TextMode {
    #[default]
    Edit,
    Drag,
}

#[derive(Default)]
enum ImageLoad {
    #[default]
    Idle,
    Loading {
        ticket: u64,
    },
}

impl ImageLoad {
    fn active(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    fn finish(&mut self, ticket: u64) -> bool {
        if matches!(*self, Self::Loading { ticket: active } if active == ticket) {
            *self = Self::Idle;
            true
        } else {
            false
        }
    }
}

type InventoryKey = (DocId, usize, u64, Tool);

#[derive(Default)]
enum DraftContinuation {
    #[default]
    Idle,
    ApplyText {
        allow_overlap: bool,
    },
    ApplyTextThenClick {
        at: [f64; 2],
        event: MouseDownEvent,
    },
    ResumeCommand(PendingContentCommand),
}

impl DraftContinuation {
    fn command(&self) -> Option<&PendingContentCommand> {
        match self {
            Self::ResumeCommand(command) => Some(command),
            _ => None,
        }
    }

    fn take_command(&mut self) -> Option<PendingContentCommand> {
        match self {
            Self::ResumeCommand(_) => match std::mem::take(self) {
                Self::ResumeCommand(command) => Some(command),
                _ => unreachable!(),
            },
            _ => None,
        }
    }

    fn cancel_text_action(&mut self) {
        if matches!(
            self,
            Self::ApplyText { .. } | Self::ApplyTextThenClick { .. }
        ) {
            *self = Self::Idle;
        }
    }
}

enum FormatProgress {
    Settled,
    WaitingForPreview,
}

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

impl Content {
    pub fn clear(&mut self) {
        self.ticket.fetch_add(1, Ordering::Relaxed);
        self.draft = None;
        self.continuation = DraftContinuation::Idle;
        self.components = Default::default();
        self.locked = None;
        self.image_load = ImageLoad::Idle;
        self.picture_history = None;
        self.picture_nudges.clear();
    }

    pub fn is_editing(&self) -> bool {
        self.image_load.active() || self.draft.is_some()
    }

    pub(super) fn cancel_pending_command(&mut self) {
        if self.continuation.command().is_some() {
            self.continuation = DraftContinuation::Idle;
        }
    }

    fn replace_draft(&mut self, draft: Option<Draft>) {
        self.continuation.cancel_text_action();
        self.draft = draft;
    }
}

enum Draft {
    Text(Box<TextDraft>),
    Image(Box<ImageDraft>),
}

impl PicturePlacement {
    fn draft(self) -> Draft {
        Draft::Image(Box::new(ImageDraft {
            qr_code: self.qr_code,
            source: ImageSource::Existing(self),
            thumbnail: None,
            area: Some(self.area),
            drag: None,
            preview: PicturePreview::Idle,
        }))
    }
}

fn added_image(doc: &Document, page: usize, index: usize) -> Option<&skaf_pdf_engine::AddedImage> {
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
    edit: Edit,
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
    thumbnail: Option<Arc<RenderImage>>,
    qr_code: bool,
    source: ImageSource,
    area: Option<BoxFrame>,
    drag: Option<Drag>,
    preview: PicturePreview,
}

#[derive(Default)]
enum PicturePreview {
    #[default]
    Idle,
    Checking { previous: Option<Arc<RenderImage>> },
    Retained(Arc<RenderImage>),
    Validated { edit: PictureValidation, raster: Arc<RenderImage> },
    ApplyFailed { error: String, edit: PictureValidation, raster: Arc<RenderImage> },
    Failed { error: String, previous: Option<Arc<RenderImage>> },
}

impl PicturePreview {
    fn raster(&self) -> Option<&Arc<RenderImage>> {
        match self {
            Self::Idle => None,
            Self::Checking { previous } | Self::Failed { previous, .. } => previous.as_ref(),
            Self::Retained(raster)
            | Self::Validated { raster, .. }
            | Self::ApplyFailed { raster, .. } => Some(raster),
        }
    }

    fn checking(&self) -> bool {
        matches!(self, Self::Checking { .. })
    }

    fn ready(&self) -> bool {
        matches!(self, Self::Validated { .. } | Self::Retained(_))
    }

    fn error(&self) -> Option<&String> {
        match self {
            Self::Failed { error, .. } | Self::ApplyFailed { error, .. } => Some(error),
            _ => None,
        }
    }

    fn take_raster(&mut self) -> Option<Arc<RenderImage>> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Checking { previous } | Self::Failed { previous, .. } => previous,
            Self::Retained(raster)
            | Self::Validated { raster, .. }
            | Self::ApplyFailed { raster, .. } => Some(raster),
        }
    }

    fn check(&mut self) {
        *self = Self::Checking {
            previous: self.take_raster(),
        };
    }

    fn fail(&mut self, error: String) {
        *self = match std::mem::take(self) {
            Self::Validated { edit, raster } | Self::ApplyFailed { edit, raster, .. } => {
                Self::ApplyFailed {
                    error,
                    edit,
                    raster,
                }
            }
            mut preview => Self::Failed {
                error,
                previous: preview.take_raster(),
            },
        };
    }

    fn invalidate_edit(&mut self) {
        match self {
            Self::Validated { raster, .. } => *self = Self::Retained(raster.clone()),
            Self::ApplyFailed { error, raster, .. } => {
                *self = Self::Failed {
                    error: std::mem::take(error),
                    previous: Some(raster.clone()),
                };
            }
            _ => {}
        }
    }

    fn validation(&self) -> Option<&PictureValidation> {
        match self {
            Self::Validated { edit, .. } | Self::ApplyFailed { edit, .. } => Some(edit),
            _ => None,
        }
    }
}

impl ImageDraft {
    fn committed(&self) -> Option<PicturePlacement> {
        match self.source {
            ImageSource::Existing(placement) => Some(placement),
            ImageSource::New { .. } | ImageSource::QrCode { .. } => None,
        }
    }

    fn rotatable(&self) -> bool {
        !matches!(
            self.source,
            ImageSource::New { .. }
                | ImageSource::Existing(PicturePlacement {
                    target: PictureTarget::Vector(_),
                    ..
                })
        )
    }

    fn pick(&self, at: [f64; 2], zoom: f32, page: [f64; 2]) -> Option<Drag> {
        Drag::pick(self.area?, at, zoom, page, self.rotatable())
    }

    fn clean(&self) -> bool {
        self.drag.is_none()
            && !self.preview.checking()
            && self
                .committed()
                .is_some_and(|placement| self.area == Some(placement.area))
    }
}

#[derive(Clone, Copy)]
enum DragKind {
    Place,
    Move,
    Resize(usize),
    Rotate,
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    kind: DragKind,
    from: [f64; 2],
    initial: BoxFrame,
}

const CORNERS: [[i8; 2]; 4] = [[-1, -1], [1, -1], [-1, 1], [1, 1]];

impl Drag {
    pub(super) fn pick(
        initial: BoxFrame,
        from: [f64; 2],
        zoom: f32,
        page: [f64; 2],
        rotatable: bool,
    ) -> Option<Self> {
        let pt = 1. / f64::from(zoom.max(0.1));
        let local = initial.local(from);
        let knob = initial.rotation_handle(pt, page).1;
        let kind = if rotatable && (from[0] - knob[0]).hypot(from[1] - knob[1]) <= 8. * pt {
            DragKind::Rotate
        } else if let Some(corner) = picture_corner(initial.rect(), local, 9. * pt) {
            DragKind::Resize(corner)
        } else if contains(initial.rect(), local, 0.) {
            DragKind::Move
        } else {
            return None;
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
    ) -> BoxFrame {
        let delta = [at[0] - self.from[0], at[1] - self.from[1]];
        if delta[0].hypot(delta[1]) <= 1. {
            return self.initial;
        }
        match self.kind {
            DragKind::Rotate => self
                .initial
                .drag(Control::Rotate, self.from, at, shift, size),
            DragKind::Move => {
                let movement = snap.movement(self.initial.bounds(), delta, shift);
                self.initial
                    .drag(Control::Move, [0.; 2], movement, false, size)
            }
            DragKind::Place => BoxFrame::from_rect(resized(
                Self {
                    from: snap.point(self.from),
                    ..self
                },
                snap.point(at),
                size,
                shift,
            )),
            DragKind::Resize(corner) => {
                let dir = CORNERS[corner];
                let handle = self.initial.grip(dir);
                let opposite = self.initial.grip(dir.map(|v| -v));
                let freeform = shift && !qr;
                let direction =
                    (!freeform).then(|| [handle[0] - opposite[0], handle[1] - opposite[1]]);
                let snapped = snap.resize_delta(handle, delta, direction);
                let target = [handle[0] + snapped[0], handle[1] + snapped[1]];
                if self.initial.angle == 0. {
                    BoxFrame::from_rect(resized(self, target, size, freeform))
                } else {
                    self.initial.drag_with_minimum(
                        Control::Resize(dir),
                        handle,
                        target,
                        freeform,
                        size,
                        [4.; 2],
                    )
                }
            }
        }
    }

    pub(super) fn moving(self) -> bool {
        matches!(self.kind, DragKind::Move)
    }
}

pub(super) fn picture_controls(
    area: BoxFrame,
    zoom: f32,
    page: [f64; 2],
    accent: Rgba,
    drag: Option<Drag>,
    rotatable: bool,
) -> Vec<AnyElement> {
    let active = drag.map(|drag| drag.kind);
    let mut controls = vec![
        frame(area.bounds(), zoom)
            .when(area.angle == 0., |el| el.border_1().border_color(accent))
            .cursor(if matches!(active, Some(DragKind::Move)) {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .into_any_element(),
    ];
    if rotatable {
        area.draw_rotation(zoom, page, accent, false, area.angle != 0., &mut controls);
    }
    for (i, dir) in CORNERS.into_iter().enumerate() {
        let [x, y] = area.grip(dir);
        let cursor = Control::Resize(dir).cursor(area.angle);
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

fn picture_corner(rect: Rect, at: [f64; 2], tolerance: f64) -> Option<usize> {
    let [width, height] = dimensions(rect);
    let radius = tolerance.min(0.45 * width.min(height));
    corners(rect)
        .iter()
        .position(|corner| (at[0] - corner[0]).hypot(at[1] - corner[1]) < radius)
}

fn resized(drag: Drag, at: [f64; 2], page_size: [f64; 2], freeform: bool) -> Rect {
    match drag.kind {
        DragKind::Move | DragKind::Rotate => drag.initial.rect(),
        DragKind::Place if freeform => normalized(drag.from, at),
        DragKind::Place => {
            let [width, height] = drag.initial.size;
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
            let [x1, y1, x2, y2] = drag.initial.bounds();
            let (opposite, dir) = match corner {
                0 => ([x2, y2], [-1., -1.]),
                1 => ([x1, y2], [1., -1.]),
                2 => ([x2, y1], [-1., 1.]),
                _ => ([x1, y1], [1., 1.]),
            };
            let [w, h] = drag.initial.size;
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

impl Draft {
    fn preview_error(&self) -> Option<&String> {
        match self {
            Self::Text(text) => text.preview.error(),
            Self::Image(image) => image.preview.error(),
        }
    }

    fn preview_ready(&self) -> bool {
        match self {
            Self::Text(text) => text.preview.ready(),
            Self::Image(image) => image.preview.ready(),
        }
    }

    fn fail_preview(&mut self, error: String) {
        match self {
            Self::Text(text) => text.preview.fail(error),
            Self::Image(image) => image.preview.fail(error),
        }
    }
}

#[cfg(test)]
mod tests;
