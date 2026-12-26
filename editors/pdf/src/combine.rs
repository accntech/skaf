use super::*;
use skaf_pdf_engine::render::RenderRequest;
mod input;
mod items;
mod merge;
mod overlay;
mod sources;
mod tile;
mod view;
mod workspace;
use canvas::{DRAG_SOURCE_OPACITY, PageDragPreview, ReorderMotion};
use gpui::ObjectFit;
#[cfg(all(test, debug_assertions))]
use merge::MergeFile;
use merge::MergePlan;
use sources::{
    FileLogo, InputFile, Item, Pages, PreviewSource, Source, SourceFailure, SourceStatus,
    folder_files, prepare,
};
use std::{path::Path, sync::atomic::AtomicBool};
use tile::file_extension_icon;

const CARD_WIDTH: f32 = 166.;
const CARD_HEIGHT: f32 = 218.;
const LIST_HEIGHT: f32 = 64.;
const GAP: f32 = 16.;
const INSET: f32 = 24.;
const DROP_AREA: &str = "combine-drop-area";

/// 160 thumbnails at up to 321 × 321 plus four detail previews at up to
/// 1,441 × 1,441 bound cached 32-bit pixels to about 95 MiB.
const MAX_COMBINE_THUMBNAILS: usize = 160;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PreviewSize {
    Thumbnail,
    Detail,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PreviewKey {
    source: usize,
    page: usize,
    size: PreviewSize,
}

impl PreviewKey {
    /// Adjacent targets in navigation order, independent of the currently painted page.
    fn neighbors(self, page_count: usize) -> (Option<Self>, Option<Self>) {
        if self.page >= page_count {
            return (None, None);
        }
        let key = |page| Self { page, ..self };
        let previous = self.page.checked_sub(1).map(key);
        let next = self
            .page
            .checked_add(1)
            .filter(|&page| page < page_count)
            .map(key);
        (previous, next)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Sources,
    OpenFiles,
    Options,
    Preview(PreviewKey),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Options {
    reduce_size: bool,
    skip_unavailable: bool,
}

impl Item {
    fn key(&self) -> SharedString {
        match &self.pages {
            Pages::File(pages) => format!(
                "combine-file-{}-{}",
                self.source,
                pages.first().copied().unwrap_or(0)
            ),
            Pages::Page(page) => format!("combine-page-{}-{page}", self.source),
        }
        .into()
    }

    fn preview(&self) -> Option<PreviewKey> {
        Some(PreviewKey {
            source: self.source,
            page: *self.pages.included().first()?,
            size: PreviewSize::Thumbnail,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DropPosition {
    item: usize,
    after: bool,
}

struct CombineItemDrag {
    workspace: u64,
    index: usize,
    columns: usize,
    preview_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pickup_image: Option<Arc<RenderImage>>,
}

fn item_label(item: &Item, source: &Source) -> String {
    match item.pages {
        Pages::File(_) => source.name.clone(),
        Pages::Page(page) => format!("{} · page {}", source.name, page + 1),
    }
}

#[derive(Clone, Copy)]
struct DragItem {
    workspace: u64,
    index: usize,
}

struct CombineReorder {
    from: usize,
    to: usize,
    columns: usize,
    motion: ReorderMotion,
}

impl CombineReorder {
    fn tile(&self, index: usize, list: bool, t: f32) -> Option<(Point<Pixels>, f32)> {
        let old = if index == self.to {
            self.from
        } else if self.from < self.to && (self.from..self.to).contains(&index) {
            index + 1
        } else if self.to < self.from && (self.to + 1..=self.from).contains(&index) {
            index - 1
        } else {
            return None;
        };
        let pitch = if list {
            Some(point(px(0.), px(LIST_HEIGHT)))
        } else {
            (old / self.columns == index / self.columns)
                .then_some(point(px(CARD_WIDTH + GAP), px(0.)))
        };
        ReorderMotion::tile(old, index, index == self.to, pitch, t)
    }
}

pub(super) struct Workspace {
    id: u64,
    focus: FocusHandle,
    overlay_focus: FocusHandle,
    sources: HashMap<usize, Source>,
    next_source: usize,
    items: Vec<Item>,
    selected: Option<usize>,
    mode: ViewMode,
    scroll: UniformListScrollHandle,
    drop: Option<DropPosition>,
    dragging: Option<usize>,
    reorder: Option<CombineReorder>,
    overlay: Option<Overlay>,
    overlay_return_focus: Option<FocusHandle>,
    open_selection: std::collections::HashSet<DocId>,
    options: Options,
    choosing: bool,
    merging: bool,
    cancelled: Arc<AtomicBool>,
    error: Option<String>,
    images: HashMap<PreviewKey, Option<Arc<RenderImage>>>,
    preview_busy: bool,
    presented_preview: Option<PreviewKey>,
}

fn render_previews(
    requests: Vec<(PreviewKey, PreviewSource)>,
) -> Vec<(PreviewKey, Option<Arc<RenderImage>>)> {
    // Keep one renderer across adjacent requests from the same source. Drop
    // its decoded objects before opening a different source.
    let mut current = None;
    requests
        .into_iter()
        .map(|(key, source)| {
            let (width, height) = source.sizes[key.page];
            let longest = match key.size {
                PreviewSize::Thumbnail => 320,
                PreviewSize::Detail => 1440,
            };
            if !current.as_ref().is_some_and(|(id, _)| *id == key.source) {
                drop(current.take());
                current = Some((key.source, source.renderer().ok()));
            }
            let Some((_, Some(renderer))) = &mut current else {
                return (key, None);
            };
            let result = renderer.render(RenderRequest {
                page: key.page,
                scale: longest as f32 / width.max(height).max(1.),
                preview: key.size == PreviewSize::Thumbnail,
                ..Default::default()
            });
            let image = (result.error.is_none() && result.width.max(result.height) <= longest + 1)
                .then(|| crate::ui::raster(result.width, result.height, result.rgba.to_vec()).ok())
                .flatten();
            (key, image)
        })
        .collect()
}

impl Editor {
    pub(super) fn combine_open(&self) -> bool {
        self.combine.is_some()
    }

    pub(super) fn open_combine(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.combine.get_or_insert_with(|| {
            Workspace::new(cx.focus_handle(), cx.focus_handle(), self.prefs.combine)
        });
        let focus = if workspace.overlay.is_some() {
            &workspace.overlay_focus
        } else {
            &workspace.focus
        };
        w.focus(focus, cx);
        cx.notify();
    }

    pub(super) fn close_combine(&mut self, cx: &mut Context<Self>) {
        if let Some(mut workspace) = self.combine.take() {
            workspace.cancelled.store(true, Ordering::Relaxed);
            workspace.retain_images(|_| false, cx);
            cx.notify();
        }
    }

    fn combine_workspace(&mut self, id: u64) -> Option<&mut Workspace> {
        self.combine.as_mut().filter(|workspace| workspace.id == id)
    }

    fn queue_combine_previews(
        &mut self,
        mut keys: Vec<PreviewKey>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self
            .combine
            .as_mut()
            .filter(|ws| !ws.preview_busy && !ws.merging)
        else {
            return;
        };
        let id = ws.id;
        let detail = ws.detail_preview_keys();
        let presented = ws.presented_preview;
        let mut visible = std::collections::HashSet::new();
        keys.retain(|key| visible.insert(*key));
        // Leave room for a thumbnail shown while the replacement detail loads.
        let reserved = usize::from(presented.is_some_and(|key| key.size == PreviewSize::Thumbnail));
        keys.truncate(MAX_COMBINE_THUMBNAILS - reserved);
        visible.clear();
        visible.extend(keys.iter().copied());
        let mut idle_slots = MAX_COMBINE_THUMBNAILS - keys.len() - reserved;
        ws.retain_images(
            |key| {
                if Some(*key) == presented || detail.contains(key) || visible.contains(key) {
                    true
                } else if key.size == PreviewSize::Thumbnail && idle_slots > 0 {
                    // Use spare slots for previously visible tiles until new requests need them.
                    idle_slots -= 1;
                    true
                } else {
                    false
                }
            },
            cx,
        );
        // Publish the requested page before spending time on adjacent pages or grid thumbnails.
        if let Some(&requested) = detail.first().filter(|key| !ws.images.contains_key(key)) {
            keys = vec![requested];
        } else {
            keys.splice(..0, detail);
        }
        let mut requests = Vec::new();
        let mut added = BTreeSet::new();
        for key in keys.into_iter().filter(|key| !ws.images.contains_key(key)) {
            if let Some(Source {
                status: SourceStatus::Ready(ready),
                ..
            }) = ws.sources.get(&key.source)
                && added.insert((key.source, key.page, key.size == PreviewSize::Detail))
            {
                requests.push((key, ready.render.clone()));
            }
            if requests.len() == 20 {
                break;
            }
        }
        if requests.is_empty() {
            return;
        }
        ws.preview_busy = true;
        let task = cx.background_spawn(async move { render_previews(requests) });
        cx.spawn_in(w, async move |this, cx| {
            let results = task.await;
            let _ = cx.update(|_, cx| {
                this.update(cx, |editor, cx| {
                    let Some(ws) = editor.combine_workspace(id) else {
                        return;
                    };
                    ws.preview_busy = false;
                    ws.images.extend(
                        results
                            .into_iter()
                            .filter(|(key, _)| ws.sources.contains_key(&key.source)),
                    );
                    ws.refresh_presented_preview();
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub(super) fn start_combine(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self
            .combine
            .as_mut()
            .filter(|ws| ws.can_combine() && ws.overlay.is_none())
        else {
            return;
        };
        let plan = ws.merge_plan();
        let id = ws.id;
        let cancelled = ws.cancelled.clone();
        ws.merging = true;
        ws.error = None;
        let task = cx.background_spawn(async move { plan.run(&cancelled) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    let Some(ws) = editor.combine_workspace(id) else {
                        return;
                    };
                    ws.merging = false;
                    let used = |name: &str| {
                        editor
                            .session
                            .docs()
                            .iter()
                            .any(|doc| doc.name.eq_ignore_ascii_case(name))
                    };
                    let name = if used("Combined.pdf") {
                        (2..)
                            .map(|n| format!("Combined {n}.pdf"))
                            .find(|name| !used(name))
                            .expect("finite document tabs")
                    } else {
                        "Combined.pdf".into()
                    };
                    match result.and_then(|(bytes, skipped)| {
                        Ok((editor.session.open_new(name, bytes)?, skipped))
                    }) {
                        Ok((doc, skipped)) => {
                            editor.close_combine(cx);
                            editor.switch(Some(doc), cx);
                            w.focus(&editor.focus, cx);
                            if skipped > 0 {
                                editor.message(
                                    format!(
                                        "Skipped {skipped} unavailable {}",
                                        if skipped == 1 { "file" } else { "files" }
                                    ),
                                    cx,
                                );
                            }
                        }
                        Err(error) => {
                            if let Some(ws) = editor.combine_workspace(id) {
                                ws.error = Some(format!("Couldn’t combine the files. {error:#}"));
                            }
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }

    fn show_combine_overlay(&mut self, overlay: Overlay, w: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.combine.as_mut().filter(|ws| !ws.merging) else {
            return;
        };
        if ws.overlay.is_none() {
            ws.overlay_return_focus = w.focused(cx);
        }
        if overlay == Overlay::OpenFiles {
            ws.open_selection = self
                .session
                .docs()
                .iter()
                .filter(|doc| !ws.has_open_doc(doc))
                .map(|doc| doc.id)
                .collect();
        }
        let turning_page = matches!((ws.overlay, overlay), (Some(Overlay::Preview(current)), Overlay::Preview(next)) if current.source == next.source);
        ws.overlay = Some(overlay);
        ws.refresh_presented_preview();
        if !turning_page {
            w.focus(&ws.overlay_focus, cx);
        }
        cx.notify();
    }

    fn dismiss_combine_overlay(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.combine.as_mut() else {
            return false;
        };
        let Some(overlay) = ws.overlay.take() else {
            return false;
        };
        ws.refresh_presented_preview();
        if overlay == Overlay::Options && self.prefs.combine != ws.options {
            let mut prefs = self.prefs.clone();
            prefs.combine = ws.options;
            match prefs.persist() {
                Ok(()) => self.prefs = prefs,
                Err(error) => ws.error = Some(format!("Couldn’t save Combine options. {error:#}")),
            }
        }
        let focus = ws
            .overlay_return_focus
            .take()
            .unwrap_or_else(|| ws.focus.clone());
        w.focus(&focus, cx);
        cx.notify();
        true
    }

    pub(super) fn combine_escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.dismiss_combine_overlay(w, cx) {
            self.close_combine(cx);
            w.focus(&self.focus, cx);
        }
    }

    pub(super) fn combine_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.combine.as_mut() else {
            return;
        };
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            self.combine_escape(w, cx);
        } else if key == "tab" && ws.overlay.is_none() {
            if ev.keystroke.modifiers.shift {
                w.focus_prev(cx);
            } else {
                w.focus_next(cx);
            }
        } else if ev.keystroke.modifiers.secondary(cx) && key == "o" && ws.overlay.is_none() {
            self.choose_combine_paths(false, w, cx);
        } else {
            if ws.overlay.is_some() || ws.merging {
                return;
            }
            let Some(selected) = ws.selected else { return };
            match key {
                "backspace" | "delete" => ws.remove(selected, cx),
                "up" | "left" if ev.keystroke.modifiers.alt && selected > 0 => {
                    ws.move_item(selected, selected - 1);
                }
                "down" | "right" if ev.keystroke.modifiers.alt && selected + 1 < ws.items.len() => {
                    ws.move_item(selected, selected + 2);
                }
                _ => return,
            }
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

fn combine_button(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    cx: &Context<Editor>,
    callback: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ::ui::Button {
    ::ui::action_button(
        id,
        label,
        cx.listener(move |editor, _, w, cx| {
            cx.stop_propagation();
            callback(editor, w, cx);
            cx.notify();
        }),
    )
    .h(px(32.))
    .px(px(10.))
    .gap(px(6.))
    .font_weight(FontWeight::MEDIUM)
    .when(!glyph.is_empty(), |button| button.child(icon(glyph, 15.)))
    .child(label)
}

fn combine_icon(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    cx: &Context<Editor>,
    callback: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) -> ::ui::Button {
    items::item_action(0, id, label, glyph, cx, callback).size(px(30.))
}

#[cfg(all(test, debug_assertions))]
mod tests;
