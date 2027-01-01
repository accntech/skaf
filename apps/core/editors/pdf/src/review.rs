//! Thread identity comes from the PDF object links. Annotation names can repeat on different pages.
mod comments;
use super::*;
use crate::ui::{action_button, bind, btn, button, surface::SurfaceExt as _};
use gpui_component::{
    button::{Button as MenuButton, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use skaf_pdf_engine::render::{Annotation, PageInfo, PageRenderer, RenderRequest, RequestKind};
use skaf_pdf_engine::{Markup, Shape};
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::AtomicBool,
};

mod composer;
pub(crate) use composer::CommentDraft;

pub(super) const RECTANGLE_TOOLTIP: &str =
    "Rectangle  R · Adds a mark. Underlying text stays readable.";

#[derive(Default)]
pub(super) struct Review {
    current: bool,
    kind: usize,
    excerpts: Option<Excerpts>,
}

struct Excerpts {
    id: DocId,
    revision: u64,
    phase: ExcerptPhase,
    by_annotation: HashMap<Key, String>,
}

enum ExcerptPhase {
    Loading(ExcerptJob),
    Ready,
}

struct ExcerptJob(Arc<AtomicBool>);

impl Drop for ExcerptJob {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Excerpts {
    fn loading(&self, token: &Arc<AtomicBool>) -> bool {
        matches!(&self.phase, ExcerptPhase::Loading(job) if Arc::ptr_eq(&job.0, token))
    }
}

mod plan;
pub use plan::CommentTarget;
use plan::{Key, key, visible};

impl CommentTarget {
    fn lock_command(self) -> Command {
        Command::SetCommentLock(self)
    }
}

pub(super) fn drawn_signature(a: &Annotation) -> bool {
    a.subtype == "Ink" && a.contents.as_deref() == Some("Drawn signature (editable ink)")
}

fn is_text_mark(a: &Annotation) -> bool {
    matches!(
        a.subtype.as_str(),
        "Highlight" | "Underline" | "Squiggly" | "StrikeOut"
    )
}

fn kind(a: &Annotation) -> usize {
    if a.fill_sign || drawn_signature(a) {
        return 4;
    }
    match a.subtype.as_str() {
        "Text" | "FreeText" => 1,
        _ if is_text_mark(a) => 2,
        _ => 3,
    }
}

struct Threads<'a> {
    items: Vec<&'a Annotation>,
    children: HashMap<Key, Vec<&'a Annotation>>,
}

impl<'a> Threads<'a> {
    fn new(all: &'a [Annotation]) -> Self {
        let items: Vec<_> = all.iter().filter(|a| visible(a)).collect();
        let mut children = HashMap::<_, Vec<_>>::new();
        for &a in &items {
            if let Some(parent) = a.parent {
                children.entry(parent).or_default().push(a);
            }
        }
        Self { items, children }
    }

    // Use a stack for deeply nested discussions and break cycles in malformed PDFs.
    fn branch(
        &self,
        root: &'a Annotation,
        seen: &mut HashSet<Key>,
    ) -> Vec<(&'a Annotation, usize)> {
        let mut stack = vec![(root, 0)];
        let mut lines = Vec::new();
        while let Some((node, depth)) = stack.pop() {
            if !seen.insert(key(node)) {
                continue;
            }
            lines.push((node, depth));
            if let Some(children) = self.children.get(&key(node)) {
                stack.extend(children.iter().rev().map(|&a| (a, depth + 1)));
            }
        }
        lines
    }
}

fn excerpt_from(layer: &PageText, page: &PageInfo, quads: &[[f32; 8]]) -> Option<String> {
    let mut lines = Vec::new();
    for quad in quads.iter().take(3) {
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for pair in quad.as_chunks::<2>().0 {
            let [x, y] = page.user_to_view(pair[0], pair[1]);
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x),
                bounds[3].max(y),
            ];
        }
        let line = layer.column_text(&layer.glyphs_in(bounds));
        if !line.trim().is_empty() {
            lines.push(line);
        }
    }
    (!lines.is_empty()).then(|| {
        format!(
            "“{}”",
            lines.join(" ").chars().take(160).collect::<String>()
        )
    })
}

fn toolbar_origin(
    rect: [f32; 4],
    scale: f32,
    page: Size<Pixels>,
    width: f32,
    height: f32,
) -> Point<Pixels> {
    let [left, top, right, bottom] = rect.map(|v| v * scale);
    let max_x = (f32::from(page.width) - width).max(0.);
    let max_y = (f32::from(page.height) - height).max(0.);
    let x = ((left + right - width) / 2.).clamp(0., max_x);
    let above = top - height - 6.;
    let y = if above >= 0. { above } else { bottom + 6. }.clamp(0., max_y);
    point(px(x), px(y))
}

impl Editor {
    pub(super) fn selection_markup(&self, tool: Tool) -> Result<(Shape, canvas::Mark)> {
        let doc = self.doc().context("Open a PDF first.")?;
        ensure!(
            doc.allows_annotation(),
            "This PDF does not permit annotations."
        );
        let page = self.page();
        let info = doc.info.pages.get(page).context("Select text on a page.")?;
        let text = self.preview.text(page).context("Select text on a page.")?;
        let range = self
            .selected_text
            .clone()
            .context("Select text on a page.")?;
        let rects = text.line_rects(range);
        ensure!(!rects.is_empty(), "Select text on a page.");
        let user = |x, y| info.view_to_user(x, y).map(f64::from);
        let quads = rects
            .iter()
            .map(|&[x, y, r, b]| {
                let [x1, y1] = user(x, y);
                let [x2, y2] = user(r, y);
                let [x3, y3] = user(x, b);
                let [x4, y4] = user(r, b);
                [x1, y1, x2, y2, x3, y3, x4, y4]
            })
            .collect();
        Ok((
            Shape::TextMarkup {
                kind: if tool == Tool::Underline {
                    Markup::Underline
                } else {
                    Markup::Highlight
                },
                quads,
            },
            canvas::Mark::text(tool, rects.into(), &self.markup),
        ))
    }

    pub(super) fn selection_toolbar(&self, page: usize, cx: &Context<Self>) -> Option<AnyElement> {
        if page != self.page()
            || self.tool != Tool::Select
            || self.grid()
            || self.dialog.is_some()
            || self.comment.is_some()
            || self.gesture.is_some()
        {
            return None;
        }
        let doc = self.doc()?;
        let text = self.preview.text(page)?;
        let range = self.selected_text.as_ref()?.clone();
        let anchor = text.line_rects(range).first().copied()?;
        let info = doc.info.pages.get(page)?;
        let colors = self.colors();
        let page_size = size(px(info.width * self.scale), px(info.height * self.scale));
        let allow_marks = doc.allows_annotation();
        let allow_copy = doc.allows_copying();
        let count = usize::from(allow_marks) * 3 + usize::from(allow_copy);
        if count == 0 || page_size.width < px(42.) {
            return None;
        }
        let columns = (((f32::from(page_size.width) - 6.) / 36.).floor() as usize).clamp(1, count);
        let width = (columns * 36 + 6) as f32;
        let height = (count.div_ceil(columns) * 36 + 6) as f32;
        let origin = toolbar_origin(anchor, self.scale, page_size, width, height);
        let toolbar = row()
            .id("text-selection-actions")
            .role(Role::Toolbar)
            .aria_label("Selected text actions")
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(width))
            .h(px(height))
            .flex_wrap()
            .gap(px(4.))
            .p(px(4.))
            .cursor(CursorStyle::Arrow)
            .rounded_md()
            .shadow_md()
            .bg(colors.bg)
            .border_1()
            .border_color(colors.line)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(allow_marks, |el| {
                el.child(btn(
                    "selection-highlight",
                    "highlighter",
                    "Highlight selection",
                    Command::MarkSelection(Tool::Highlight),
                    cx,
                ))
                .child(btn(
                    "selection-underline",
                    "underline",
                    "Underline selection",
                    Command::MarkSelection(Tool::Underline),
                    cx,
                ))
                .child(btn(
                    "selection-comment",
                    "message-square",
                    "Comment on selection",
                    Command::CommentSelection,
                    cx,
                ))
            })
            .when(allow_copy, |el| {
                el.child(btn(
                    "selection-copy",
                    "copy",
                    "Copy selected text",
                    Command::Copy,
                    cx,
                ))
            });
        Some(toolbar.into_any_element())
    }

    pub(super) fn selected_comment_lock(&self, cx: &App) -> Option<(Command, bool, bool)> {
        let doc = self.doc().filter(|d| d.allows_annotation())?;
        let target = self.markup.comment_target(doc, self.page())?;
        let a = doc.info.annotations.iter().find(|a| key(a) == target)?;
        Some((
            CommentTarget::for_row(doc, a).lock_command(),
            a.locked,
            !self.markup.draft_changed(cx),
        ))
    }

    pub(super) fn set_comment_lock(
        &mut self,
        change: CommentTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let doc = self.doc().context("Open a PDF first.")?;
        let Some((edit, is_comment)) = change.lock_edit(doc)? else {
            return Ok(());
        };
        if self.markup.draft_changed(cx) {
            self.warn_draft(cx);
            return Ok(());
        }
        let (page, index) = change.key;
        let select = page == self.page() && !self.grid() && is_comment;
        self.workspace.primary.session.apply(change.doc, edit)?;
        // The flag changes interaction only. Keep the raster, zoom and current page.
        if select {
            self.select_comment(page, index, w, cx)?;
        } else if let Some(doc) = self.workspace.primary.session.get(change.doc) {
            self.markup.after_save(doc, change.generation);
        }
        Ok(())
    }

    pub(super) fn delete_comment(
        &mut self,
        target: CommentTarget,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let edit = target.delete_edit(self.doc().context("Open a PDF first.")?)?;
        self.apply_canvas_deletion(edit, "Comment deleted", cx)
    }

    fn excerpt(&self, a: &Annotation) -> Option<String> {
        let doc = self.doc()?;
        if a.quads.is_empty() || !doc.allows_copying() {
            return None;
        }
        let page = doc.info.pages.get(a.page)?;
        if let Some(layer) = self.preview.text(a.page) {
            return excerpt_from(layer, page, &a.quads);
        }
        self.review
            .excerpts
            .as_ref()
            .filter(|cache| cache.id == doc.id && cache.revision == doc.edit_generation())?
            .by_annotation
            .get(&key(a))
            .cloned()
    }

    pub(super) fn prepare_review_excerpts(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self
            .doc()
            .filter(|d| d.allows_copying() && self.panel == Some(Panel::Comments))
        else {
            self.review.excerpts = None;
            return;
        };
        let (id, revision) = (doc.id, doc.edit_generation());
        if self
            .review
            .excerpts
            .as_ref()
            .is_some_and(|cache| cache.id == id && cache.revision == revision)
        {
            return;
        }
        let Some(config) = self.workspace.primary.session.render_config(id) else {
            return;
        };
        let data = doc.display.clone();
        let mut by_page = BTreeMap::<_, Vec<_>>::new();
        for a in doc
            .info
            .annotations
            .iter()
            .filter(|a| visible(a) && !a.quads.is_empty())
        {
            by_page
                .entry(a.page)
                .or_default()
                .push((a.index, a.quads.iter().take(3).copied().collect::<Vec<_>>()));
        }
        let pages = by_page
            .into_iter()
            .filter_map(|(page, items)| Some((page, doc.info.pages.get(page)?.clone(), items)))
            .collect::<Vec<_>>();
        let cancel = Arc::new(AtomicBool::new(false));
        self.review.excerpts = Some(Excerpts {
            id,
            revision,
            phase: if pages.is_empty() {
                ExcerptPhase::Ready
            } else {
                ExcerptPhase::Loading(ExcerptJob(cancel.clone()))
            },
            by_annotation: HashMap::new(),
        });
        if pages.is_empty() {
            return;
        }
        let (send, recv) = async_channel::bounded(4);
        let worker_token = cancel.clone();
        cx.background_spawn(async move {
            if worker_token.load(Ordering::Relaxed) {
                return;
            }
            let mut renderer = PageRenderer::new(data, config);
            for (page, info, items) in pages {
                if worker_token.load(Ordering::Relaxed) {
                    break;
                }
                let result = renderer.render(RenderRequest {
                    page,
                    kind: RequestKind::Text,
                    ..Default::default()
                });
                let Some(text) = result.text else { continue };
                let excerpts = items
                    .into_iter()
                    .filter_map(|(index, quads)| {
                        Some(((page, index), excerpt_from(&text, &info, &quads)?))
                    })
                    .collect::<Vec<_>>();
                if !excerpts.is_empty() && send.send(excerpts).await.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |editor, cx| {
            while let Ok(excerpts) = recv.recv().await {
                let accepted = editor.update(cx, |editor, cx| {
                    let Some(cache) = editor
                        .review
                        .excerpts
                        .as_mut()
                        .filter(|cache| cache.loading(&cancel))
                    else {
                        return false;
                    };
                    cache.by_annotation.extend(excerpts);
                    cx.notify();
                    true
                });
                if !matches!(accepted, Ok(true)) {
                    return;
                }
            }
            let _ = editor.update(cx, |editor, _| {
                if let Some(cache) = &mut editor.review.excerpts
                    && cache.loading(&cancel)
                {
                    cache.phase = ExcerptPhase::Ready;
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
