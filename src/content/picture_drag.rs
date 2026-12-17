//! Keep the original page pixels out of a picture drag, including the frame
//! between mouse-up and the first render of the new document revision.
use super::*;

pub(super) struct PictureDrag {
    key: InventoryKey,
    targets: Vec<PictureTarget>,
    from: Rect,
    token: Arc<()>,
    layers: Option<Layers>,
    dropped: Option<Rect>,
}

struct Layers {
    paper: Arc<RenderImage>,
    pictures: Arc<RenderImage>,
    full_page: bool,
}

impl Editor {
    pub(super) fn discard_picture_drag(&mut self, cx: &mut App) {
        if let Some(drag) = self.content.picture_drag.take()
            && let Some(layers) = drag.layers
            && layers.full_page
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
                || (drag.dropped.is_some()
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
            let rect = view_to_added(&doc.info.pages[self.page()], image.rect);
            self.prepare_picture_drag(vec![PictureTarget::Added(index)], rect, cx);
        } else if let Some(Draft::Image(draft)) = self.content.draft.as_ref()
            && let Some(placement) = draft.committed()
            && !matches!(placement.target, PictureTarget::Vector(_))
        {
            self.prepare_picture_drag(vec![placement.target], placement.rect, cx);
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
            drag.key == key && drag.targets == targets && drag.dropped.is_none()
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
            token: owner,
            layers: None,
            dropped: None,
        });
        let worker = token.clone();
        let work = cx.background_spawn(async move {
            worker.upgrade()?;
            let (paper, pictures) = job().ok()?;
            worker.upgrade()?;
            Some(Layers {
                paper: raster(paper.width, paper.height, paper.rgba.to_vec()).ok()?,
                pictures: raster(pictures.width, pictures.height, pictures.rgba.to_vec()).ok()?,
                full_page: true,
            })
        });
        cx.spawn(async move |editor, cx| {
            let layers = work.await;
            let _ = editor.update(cx, |editor, cx| {
                let current = editor.inventory_key();
                if let Some(drag) = editor.content.picture_drag.as_mut()
                    && Some(drag.key) == current
                    && token.ptr_eq(&Arc::downgrade(&drag.token))
                {
                    drag.layers = layers;
                    if drag.layers.is_none() {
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
            from: placement.rect,
            token: Arc::new(()),
            layers: Some(Layers {
                paper,
                pictures,
                full_page: false,
            }),
            dropped: None,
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
            && drag.layers.as_ref().is_some_and(|layers| !layers.full_page)
        {
            drag.key = new;
            drag.targets[0] = after.target;
            drag.from = after.rect;
        }
    }

    pub(super) fn hold_picture_drop(&mut self, old: InventoryKey, to: Rect) {
        if let Some(key) = self.inventory_key()
            && let Some(drag) = self.content.picture_drag.as_mut()
            && drag.key == old
        {
            drag.key = key;
            drag.dropped = Some(to);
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
        let layers = drag.layers.as_ref()?;
        // The inline QR editor draws its own live preview on the clean page.
        if let Some(index) = self.editing_qr_index()
            && drag.targets == [PictureTarget::Added(index)]
        {
            return Some((layers.paper.clone(), div().into_any_element()));
        }
        let to = if let Some(to) = drag.dropped {
            (!self.preview.main_ready(page)).then_some(to)?
        } else if self.tool == Tool::Move {
            self.moving_component_bounds()?
        } else {
            let Draft::Image(draft) = self.content.draft.as_ref()? else {
                return None;
            };
            let original = draft.committed()?;
            if drag.targets != [original.target]
                || (draft.drag.is_none() && !draft.preview.checking)
            {
                return None;
            }
            draft.rect.filter(|rect| *rect != original.rect)?
        };
        let image = img(layers.pictures.clone()).object_fit(ObjectFit::Fill);
        let foreground = if layers.full_page {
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
