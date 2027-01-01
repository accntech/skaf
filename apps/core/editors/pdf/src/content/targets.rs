use super::*;

#[derive(Default)]
pub(super) enum InventoryState {
    #[default]
    Empty,
    Scanning {
        key: InventoryKey,
        request: Rc<()>,
        previous: Option<Inventory>,
    },
    Ready(Inventory),
}

impl InventoryState {
    pub(super) fn cached(&self) -> Option<&Inventory> {
        match self {
            Self::Empty => None,
            Self::Scanning { previous, .. } => previous.as_ref(),
            Self::Ready(inventory) => Some(inventory),
        }
    }

    pub(super) fn cached_mut(&mut self) -> Option<&mut Inventory> {
        match self {
            Self::Empty => None,
            Self::Scanning { previous, .. } => previous.as_mut(),
            Self::Ready(inventory) => Some(inventory),
        }
    }

    fn waiting_for(&self, key: InventoryKey) -> bool {
        matches!(self, Self::Scanning { key: pending, .. } if *pending == key)
    }

    fn start(&mut self, key: InventoryKey) -> Rc<()> {
        let previous = match std::mem::take(self) {
            Self::Empty => None,
            Self::Ready(inventory) => Some(inventory),
            Self::Scanning { previous, .. } => previous,
        };
        let request = Rc::new(());
        *self = Self::Scanning {
            key,
            request: request.clone(),
            previous,
        };
        request
    }

    fn finish(&mut self, request: &Rc<()>, inventory: Option<Inventory>) -> bool {
        let Self::Scanning {
            request: active,
            previous,
            ..
        } = self
        else {
            return false;
        };
        if !Rc::ptr_eq(active, request) {
            return false;
        }
        *self = inventory
            .or_else(|| previous.take())
            .map_or(Self::Empty, Self::Ready);
        true
    }
}

impl Editor {
    pub(super) fn inventory_key(&self) -> Option<InventoryKey> {
        let doc = self.doc()?;
        matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
        )
        .then_some((doc.id, self.page(), doc.edit_generation(), self.tool))
    }

    pub(super) fn inventory(&self) -> Option<&Inventory> {
        let key = self.inventory_key()?;
        self.content
            .inventory
            .cached()
            .filter(|inventory| inventory.key == key)
    }

    pub(crate) fn qr_at(&self, at: [f64; 2]) -> Option<(usize, BoxFrame, String)> {
        inventory::qr_at(self.doc()?, self.page(), at)
    }

    pub fn prepare_content_targets(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.inventory_key() else {
            return;
        };
        if self.content.inventory.waiting_for(key) || self.inventory().is_some() {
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
        if text.is_none() && pictures.is_none() {
            self.content.inventory = InventoryState::Ready(Inventory {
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
        let request = self.content.inventory.start(key);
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
                let current = editor.inventory_key() == Some(key);
                let inventory = current.then_some(Inventory {
                    key,
                    blocks,
                    frames,
                    images,
                    qr_images,
                    vectors,
                });
                if editor.content.inventory.finish(&request, inventory) {
                    if current {
                        editor.finish_component_clicks(cx);
                        editor.prepare_selected_picture(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
