//! Keep the original page pixels out of a picture drag, including the frame
//! between mouse-up and the first render of the new document revision.
use super::*;

pub(super) struct PictureDrag {
    key: InventoryKey,
    targets: Vec<PictureTarget>,
    from: Rect,
    phase: PictureDragPhase,
    placement: DragPlacement,
}

enum PictureDragPhase {
    Rendering(Arc<()>),
    Ready(Layers),
}

#[derive(Clone, Copy)]
enum DragPlacement {
    Selected,
    HoldingDrop(Rect),
}

struct Layers {
    paper: Arc<RenderImage>,
    pictures: Arc<RenderImage>,
    kind: LayerKind,
}

#[derive(PartialEq, Eq)]
enum LayerKind {
    FullPage,
    InsertionTile,
}

impl PictureDragPhase {
    fn layers(&self) -> Option<&Layers> {
        match self {
            Self::Ready(layers) => Some(layers),
            Self::Rendering(_) => None,
        }
    }

    fn owns_request(&self, request: &std::sync::Weak<()>) -> bool {
        matches!(self, Self::Rendering(owner) if request.ptr_eq(&Arc::downgrade(owner)))
    }
}

impl Editor {
    pub(super) fn discard_picture_drag(&mut self, cx: &mut App) {
        if let Some(drag) = self.content.picture_drag.take()
            && let PictureDragPhase::Ready(layers) = drag.phase
            && layers.kind == LayerKind::FullPage
        {
            cx.defer(move |cx| {
                cx.drop_image(layers.paper, None);
                cx.drop_image(layers.pictures, None);
            });
        }
    }

    pub(crate) fn expire_picture_drag(&mut self, cx: &mut App) {
        if self.content.picture_drag.as_ref().is_some_and(|drag| {
            self.inventory_key() != Some(drag.key)
                || (matches!(drag.placement, DragPlacement::HoldingDrop(_))
                    && (self.preview.main_ready(drag.key.1) || self.preview.error().is_some()))
        }) {
            self.discard_picture_drag(cx);
        }
    }

    pub(super) fn prepare_selected_picture(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.editing_qr_index()
            && let Some(doc) = self.doc()
            && let Some(image) = added_image(doc, self.page(), index)
        {
            let rect = picture::added_frame(&doc.info.pages[self.page()], image).bounds();
            self.prepare_picture_drag(vec![PictureTarget::Added(index)], rect, cx);
        } else if let Some(Draft::Image(draft)) = self.content.draft.as_ref()
            && let Some(placement) = draft.committed()
            && !matches!(placement.target, PictureTarget::Vector(_))
        {
            self.prepare_picture_drag(vec![placement.target], placement.area.bounds(), cx);
        }
    }

    pub(super) fn prepare_picture_drag(
        &mut self,
        targets: Vec<PictureTarget>,
        from: Rect,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.inventory_key() else {
            return;
        };
        if self.content.picture_drag.as_ref().is_some_and(|drag| {
            drag.key == key
                && drag.targets == targets
                && matches!(drag.placement, DragPlacement::Selected)
        }) {
            return;
        }
        self.discard_picture_drag(cx);
        let Some(inventory) = self.inventory() else {
            return;
        };
        let Some(doc) = self.doc() else { return };
        let Some(images) = targets
            .iter()
            .map(|target| match target {
                PictureTarget::Image(i) => inventory.images.get(*i).cloned(),
                PictureTarget::Added(i) if key.3 == Tool::QrCode => {
                    let code = added_image(doc, key.1, *i)?;
                    inventory
                        .images
                        .iter()
                        .find(|image| {
                            image.object == Some(code.image)
                                && user_to_view(&doc.info.pages[key.1], image.rect)
                                    .into_iter()
                                    .zip(from)
                                    .all(|(a, b)| (a - b).abs() < 0.01)
                        })
                        .cloned()
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let info = &doc.info.pages[key.1];
        let cap = (3200. / info.width.max(info.height))
            .min((8_000_000. / (info.width * info.height)).sqrt());
        let Some(job) = doc.image_drag_job(key.1, images, (self.scale * 2.).min(cap)) else {
            return;
        };
        let owner = Arc::new(());
        let token = Arc::downgrade(&owner);
        self.content.picture_drag = Some(PictureDrag {
            key,
            targets,
            from,
            phase: PictureDragPhase::Rendering(owner),
            placement: DragPlacement::Selected,
        });
        let worker = token.clone();
        let work = cx.background_spawn(async move {
            worker.upgrade()?;
            let (paper, pictures) = job().ok()?;
            worker.upgrade()?;
            Some(Layers {
                paper: raster(paper.width, paper.height, paper.rgba.to_vec()).ok()?,
                pictures: raster(pictures.width, pictures.height, pictures.rgba.to_vec()).ok()?,
                kind: LayerKind::FullPage,
            })
        });
        cx.spawn(async move |editor, cx| {
            let layers = work.await;
            let _ = editor.update(cx, |editor, cx| {
                let current = editor.inventory_key();
                if let Some(drag) = editor.content.picture_drag.as_mut()
                    && Some(drag.key) == current
                    && drag.phase.owns_request(&token)
                {
                    if let Some(layers) = layers {
                        drag.phase = PictureDragPhase::Ready(layers);
                    } else {
                        editor.content.picture_drag = None;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // A new placement already has clean paper and a thumbnail. It can be
    // dragged immediately, even while the page inventory is still loading.
    pub(super) fn remember_placement(
        &mut self,
        key: InventoryKey,
        placement: PicturePlacement,
        paper: Arc<RenderImage>,
        pictures: Arc<RenderImage>,
        cx: &mut App,
    ) {
        self.discard_picture_drag(cx);
        self.content.picture_drag = Some(PictureDrag {
            key,
            targets: vec![placement.target],
            from: placement.area.bounds(),
            phase: PictureDragPhase::Ready(Layers {
                paper,
                pictures,
                kind: LayerKind::InsertionTile,
            }),
            placement: DragPlacement::Selected,
        });
    }

    // Repeated moves and resizes of the same insertion can keep using the
    // pre-insertion paper, including on pages without an image inventory.
    pub(super) fn follow_placement(
        &mut self,
        old: InventoryKey,
        new: InventoryKey,
        step: PictureStep,
    ) {
        if let (Some(before), Some(after)) = (step.before, step.after)
            && let Some(drag) = self.content.picture_drag.as_mut()
            && drag.key == old
            && drag.targets == [before.target]
            && drag
                .phase
                .layers()
                .is_some_and(|layers| layers.kind == LayerKind::InsertionTile)
        {
            drag.key = new;
            drag.targets[0] = after.target;
            drag.from = after.area.bounds();
        }
    }

    pub(super) fn hold_picture_drop(&mut self, old: InventoryKey, to: Rect) {
        if let Some(key) = self.inventory_key()
            && let Some(drag) = self.content.picture_drag.as_mut()
            && drag.key == old
        {
            drag.key = key;
            drag.placement = DragPlacement::HoldingDrop(to);
        }
    }

    pub(crate) fn picture_drag_layers(
        &self,
        page: usize,
    ) -> Option<(Arc<RenderImage>, AnyElement)> {
        let drag = self.content.picture_drag.as_ref()?;
        if drag.key.1 != page || self.inventory_key() != Some(drag.key) {
            return None;
        }
        let layers = drag.phase.layers()?;
        // The inline QR editor draws its own live preview on the clean page.
        if let Some(index) = self.editing_qr_index()
            && drag.targets == [PictureTarget::Added(index)]
        {
            return Some((layers.paper.clone(), div().into_any_element()));
        }
        let to = if let DragPlacement::HoldingDrop(to) = drag.placement {
            (!self.preview.main_ready(page)).then_some(to)?
        } else if self.tool == Tool::Move {
            self.moving_component_bounds()?
        } else {
            let Draft::Image(draft) = self.content.draft.as_ref()? else {
                return None;
            };
            let original = draft.committed()?;
            if drag.targets != [original.target]
                || (draft.drag.is_none() && !draft.preview.checking())
            {
                return None;
            }
            let to = draft.area.filter(|area| *area != original.area)?;
            if layers.kind == LayerKind::InsertionTile {
                return Some((
                    layers.paper.clone(),
                    picture_tile(layers.pictures.clone(), to, self.scale),
                ));
            }
            if to.angle != original.area.angle || (to.angle != 0. && to.size != original.area.size)
            {
                let info = self.doc()?.info.pages.get(page)?;
                let sheet = [0., 0., info.width.into(), info.height.into()];
                let tile = transformed_tile(&layers.pictures, sheet, original.area, to, self.scale);
                return Some((layers.paper.clone(), tile));
            }
            to.bounds()
        };
        let image = img(layers.pictures.clone()).object_fit(ObjectFit::Fill);
        let foreground = if layers.kind == LayerKind::FullPage {
            let info = self.doc()?.info.pages.get(page)?;
            let [w, h] = dimensions(drag.from);
            let [dw, dh] = dimensions(to);
            let sx = dw / w.max(0.0001);
            let sy = dh / h.max(0.0001);
            let coord = |v: f64| px(v as f32 * self.scale);
            image
                .absolute()
                .left(coord(to[0] - drag.from[0] * sx))
                .top(coord(to[1] - drag.from[1] * sy))
                .w(coord(f64::from(info.width) * sx))
                .h(coord(f64::from(info.height) * sy))
                .into_any_element()
        } else {
            frame(to, self.scale)
                .child(image.size_full())
                .into_any_element()
        };
        Some((layers.paper.clone(), foreground))
    }
}

// GPUI image sprites are axis-aligned. Only resample the moving tile, never
// the PDF image or the background. The final preview comes from the PDF renderer.
pub(crate) fn picture_tile(image: Arc<RenderImage>, area: BoxFrame, scale: f32) -> AnyElement {
    if area.angle == 0. {
        return frame(area.bounds(), scale)
            .child(img(image).size_full().object_fit(ObjectFit::Fill))
            .into_any_element();
    }
    let source = BoxFrame { angle: 0., ..area };
    transformed_tile(&image, source.bounds(), source, area, scale)
}

fn transformed_tile(
    image: &RenderImage,
    sheet: Rect,
    from: BoxFrame,
    to: BoxFrame,
    scale: f32,
) -> AnyElement {
    let bounds = to.bounds();
    let [width, height] = dimensions(bounds);
    let density = (f64::from(scale) * 2.).min(768. / width.max(height));
    let [w, h] = [width, height].map(|v| (v * density).ceil().max(1.) as u32);
    let size = image.size(0);
    let [sw, sh] = [size.width.0, size.height.0];
    let pixels = image.as_bytes(0).unwrap_or_default();
    let [pw, ph] = dimensions(sheet);
    // Compute the inverse sampling transform once, then step across each scanline.
    let sample = |x: f64, y: f64| {
        let [u, v] = to.local([
            bounds[0] + (x + 0.5) * width / f64::from(w),
            bounds[1] + (y + 0.5) * height / f64::from(h),
        ]);
        let [a, b] = from.world([u * from.size[0] / to.size[0], v * from.size[1] / to.size[1]]);
        [
            (a - sheet[0]) * f64::from(sw) / pw,
            (b - sheet[1]) * f64::from(sh) / ph,
        ]
    };
    let [x0, y0] = sample(0., 0.);
    let [x1, y1] = sample(1., 0.);
    let [x2, y2] = sample(0., 1.);
    let output = image::RgbaImage::from_fn(w, h, |x, y| {
        let (x, y) = (f64::from(x), f64::from(y));
        let u = (x0 + x * (x1 - x0) + y * (x2 - x0)).floor() as i32;
        let v = (y0 + x * (y1 - y0) + y * (y2 - y0)).floor() as i32;
        if !(0..sw).contains(&u) || !(0..sh).contains(&v) {
            return image::Rgba([0; 4]);
        }
        let index = 4 * (v as usize * sw as usize + u as usize);
        image::Rgba(
            pixels
                .get(index..)
                .and_then(|bytes| bytes.first_chunk().copied())
                .unwrap_or([0; 4]),
        )
    });
    let tile = Arc::new(RenderImage::new([image::Frame::new(output)]));
    frame(bounds, scale)
        .child(img(tile).size_full().object_fit(ObjectFit::Fill))
        .into_any_element()
}
