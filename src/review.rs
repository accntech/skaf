//! Thread identity comes from the PDF object links. Annotation names can repeat on different pages.
use super::*;
use baya_pdf_engine::render::{Annotation, PageInfo, PageRenderer, RenderRequest, RequestKind};
use baya_pdf_engine::{Markup, Shape};
use gpui_component::{
    button::{Button as MenuButton, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::AtomicBool,
};
use ui::{action_button, bind, btn, button, surface::SurfaceExt as _};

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
    cancel: Arc<AtomicBool>,
    by_annotation: HashMap<Key, String>,
}

impl Drop for Excerpts {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

type Key = (usize, usize);

/// A popup may outlive the revision whose annotation indices it displays.
#[derive(Clone, Copy)]
pub struct CommentTarget {
    doc: DocId,
    generation: u64,
    key: Key,
    locked: bool,
}

impl CommentTarget {
    fn for_row(doc: &Document, a: &Annotation) -> Self {
        Self {
            doc: doc.id,
            generation: doc.edit_generation(),
            key: key(a),
            locked: a.locked,
        }
    }

    fn lock_command(self) -> Command {
        Command::SetCommentLock(self)
    }

    // Page content and annotation formatting can change without reordering annotations.
    pub(super) fn follow_page_edit(&mut self, before: (DocId, u64), doc: &Document) {
        if (self.doc, self.generation) == before && self.doc == doc.id {
            self.generation = doc.edit_generation();
        }
    }

    fn resolve(self, doc: &Document) -> Result<&Annotation> {
        ensure!(
            self.doc == doc.id && self.generation == doc.edit_generation(),
            "The document changed. Select the comment again."
        );
        doc.info
            .annotations
            .iter()
            .find(|a| key(a) == self.key && visible(a))
            .context("This comment is unavailable.")
    }
}

fn key(a: &Annotation) -> Key {
    (a.page, a.index)
}

fn visible(a: &Annotation) -> bool {
    a.state.is_none()
        && !a.is_group_member()
        && !matches!(a.subtype.as_str(), "Link" | "Popup" | "Widget")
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
            canvas::Mark::text(tool, rects.into(), self.markup.style(tool)),
        ))
    }

    pub(super) fn selection_toolbar(&self, page: usize, cx: &Context<Self>) -> Option<AnyElement> {
        if page != self.page()
            || self.tool != Tool::Select
            || self.grid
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
        ensure!(
            doc.allows_annotation(),
            "This PDF does not permit annotation changes."
        );
        let annotation = change.resolve(doc)?;
        if annotation.locked != change.locked {
            return Ok(());
        }
        if self.markup.draft_changed(cx) {
            self.warn_draft(cx);
            return Ok(());
        }
        let (page, index) = change.key;
        let select = page == self.page() && !self.grid && annotation.is_comment();
        self.session.apply(
            change.doc,
            Edit::LockAnnotation {
                page,
                index,
                locked: !change.locked,
            },
        )?;
        // The flag changes interaction only. Keep the raster, zoom and current page.
        if select {
            self.select_comment(page, index, w, cx)?;
        } else if let Some(doc) = self.session.get(change.doc) {
            self.markup.after_save(doc, change.generation);
        }
        Ok(())
    }

    pub(super) fn delete_comment(
        &mut self,
        target: CommentTarget,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let annotation = target.resolve(self.doc().context("Open a PDF first.")?)?;
        ensure!(!annotation.locked, "This comment is locked.");
        let (page, index) = target.key;
        self.apply_canvas_deletion(
            Edit::DeleteAnnotation { page, index },
            "Comment deleted",
            cx,
        )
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
        let Some(config) = self.session.render_config(id) else {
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
            cancel: cancel.clone(),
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
                        .filter(|cache| Arc::ptr_eq(&cache.cancel, &cancel))
                    else {
                        return false;
                    };
                    cache.by_annotation.extend(excerpts);
                    cx.notify();
                    true
                });
                if !matches!(accepted, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn review_controls(&self, can_annotate: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let author = self.prefs.annotation_author();
        let editor = cx.weak_entity();
        let selected = self.review.kind;
        let scope = row()
            .flex_1()
            .p(px(3.))
            .squircle(px(9.), c.footer)
            .children(
                ["All pages", "This page"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        let current = i == 1;
                        let on = self.review.current == current;
                        action_button(
                            ("scope", i),
                            label,
                            cx.listener(move |s, _, _, cx| {
                                s.review.current = current;
                                cx.notify();
                            }),
                        )
                        .flex_1()
                        .h(px(28.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.muted)
                        .selected(on)
                        .when(on, |b| b.outline().text_color(c.fg))
                        .child(label)
                    }),
            );
        let filter = menu_button("comment-filter", "list-filter", "Filter by type", 32.)
            .accessibility_label(format!("Filter by type, {}", TYPES[selected]))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                menu = menu.accessibility_label("Comment type").min_w(px(160.));
                for (i, label) in TYPES.into_iter().enumerate() {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(selected == i).on_click(
                        move |_, _, cx| {
                            _ = editor.update(cx, |s, cx| {
                                s.review.kind = i;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });
        col()
            .flex_none()
            .mx(px(14.))
            .pb(px(12.))
            .gap(px(10.))
            .border_b_1()
            .border_color(c.line)
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        button(
                            "comment-author",
                            format!("Set comment author, currently {author}"),
                            Command::Ask(Form::CommentAuthor),
                            cx,
                        )
                        .tip("Change comment author")
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .h(px(32.))
                        .gap(px(6.))
                        .px(px(4.))
                        .text_color(c.muted)
                        .child(icon("user-round", 15.))
                        .child(
                            div()
                                .min_w_0()
                                .line_height(px(19.))
                                .truncate()
                                .child(author.to_owned()),
                        ),
                    )
                    .child(
                        ui::labeled(
                            "add-note",
                            "plus",
                            "Add note",
                            Command::Mode(Tool::Note),
                            cx,
                        )
                        .primary()
                        .enabled(can_annotate)
                        .tip("Add sticky note  N"),
                    ),
            )
            .child(row().gap(px(6.)).child(scope).child(filter))
            .when(selected != 0, |s| {
                s.child(
                    action_button(
                        "clear-comment-type",
                        "Clear type filter",
                        cx.listener(|s, _, _, cx| {
                            s.review.kind = 0;
                            cx.notify();
                        }),
                    )
                    .self_start()
                    .outline()
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(TYPES[selected])
                    .child(icon("x", 13.)),
                )
            })
    }

    pub(super) fn review_panel(&self, cx: &Context<Self>) -> (Div, usize) {
        let c = self.colors();
        let Some(doc) = self.doc() else {
            return (div(), 0);
        };
        let structure = Threads::new(&doc.info.annotations);
        let mut panel = col().flex_none();
        let mut seen = HashSet::new();
        let mut shown = 0_usize;
        let note_icons = doc.note_icons();
        // A reply whose parent is missing is still reachable.
        for &root in structure
            .items
            .iter()
            .filter(|a| a.is_comment())
            .chain(&structure.items)
        {
            if seen.contains(&key(root)) {
                continue;
            }
            let lines = structure.branch(root, &mut seen);
            if self.review.kind != 0 && kind(root) != self.review.kind {
                continue;
            }
            if self.review.current && !lines.iter().any(|(a, _)| a.page == self.page()) {
                continue;
            }
            let mut thread = col().flex_none().py(px(5.));
            for (a, depth) in lines {
                shown += 1;
                thread = thread.child(self.comment_row(
                    a,
                    depth,
                    key(root),
                    doc,
                    note_icons.get(&key(a)).copied(),
                    cx,
                ));
            }
            panel = panel
                .child(thread)
                .child(div().mx(px(5.)).h(px(1.)).bg(c.line));
        }
        if shown == 0 {
            let (title, hint) = if structure.items.is_empty() {
                (
                    "No comments yet",
                    if doc.allows_annotation() {
                        "Choose Add note, then click on the page."
                    } else {
                        "This PDF doesn’t allow comments."
                    },
                )
            } else {
                (
                    "No matching comments",
                    "Try a different page or comment type.",
                )
            };
            panel = panel.child(
                col()
                    .items_center()
                    .text_center()
                    .px(px(16.))
                    .pt(px(32.))
                    .gap(px(6.))
                    .text_color(c.muted)
                    .child(icon("message-square", 22.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.fg)
                            .child(title),
                    )
                    .child(div().text_size(px(12.)).child(hint)),
            );
        }
        (panel, shown)
    }

    fn comment_row(
        &self,
        a: &Annotation,
        depth: usize,
        root: Key,
        doc: &Document,
        note_icon: Option<baya_pdf_engine::NoteIcon>,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let can_annotate = doc.allows_annotation();
        let (label, symbol) = comment_title(a, depth > 0);
        let symbol = note_icon
            .filter(|_| depth == 0)
            .map_or(symbol, markup::note_glyph);
        let row_key = key(a);
        let page = a.page + 1;
        let author = a.author.as_deref().filter(|name| !name.trim().is_empty());
        let content = a
            .contents
            .as_deref()
            .filter(|t| !t.trim().is_empty() && !drawn_signature(a));
        let excerpt = self.excerpt(a);
        let mut description = format!("{label} on page {page}");
        for detail in [author, content, excerpt.as_deref()].into_iter().flatten() {
            description.push_str(", ");
            description.push_str(detail);
        }
        if a.locked {
            description.push_str(", locked");
        }
        let color = a
            .color
            .map(|rgb| gpui::rgb(ui::color::color_number(rgb.map(f64::from))))
            .unwrap_or(c.muted);
        let mut title = row()
            .gap(px(6.))
            .h(px(28.))
            .child(
                row()
                    .flex_none()
                    .size(px(26.))
                    .justify_center()
                    .squircle(
                        ui::surface::CONTROL,
                        c.bg.blend(color.alpha(if self.prefs.dark { 0.24 } else { 0.14 })),
                    )
                    .child(icon(symbol, 15.).text_color(
                        color.blend(c.fg.alpha(if self.prefs.dark { 0.5 } else { 0.38 })),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(format!("p. {page}")),
            );
        let change = CommentTarget::for_row(doc, a);
        if a.locked {
            title = title.child(
                button("unlock-comment", "Unlock", change.lock_command(), cx)
                    .size(px(28.))
                    .text_color(c.muted)
                    .enabled(can_annotate)
                    .tip(if can_annotate { "Unlock" } else { "Locked" })
                    .child(icon("lock", 14.)),
            );
        }
        if can_annotate {
            title = title.child(comment_menu(a, change, cx));
        }
        let body = col()
            .pl(px(32.))
            .pr(px(2.))
            .gap(px(2.))
            .when_some(content, |s, text| {
                s.child(div().w_full().child(text.to_owned()))
            })
            .when_some(excerpt, |s, text| {
                s.child(
                    div()
                        .w_full()
                        .when(content.is_some(), |s| {
                            s.text_size(px(12.)).text_color(c.muted)
                        })
                        .child(text),
                )
            })
            .when(author.is_some() || (can_annotate && !a.fill_sign), |s| {
                s.child(
                    row()
                        .h(px(28.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .gap(px(4.))
                        .child(div().flex_1().min_w_0().when_some(author, |s, name| {
                            let name = SharedString::from(name.to_owned());
                            s.child(
                                div()
                                    .id("byline")
                                    .truncate()
                                    .child(name.clone())
                                    .tooltip(move |_, cx| ui::tooltip(name.clone(), cx)),
                            )
                        }))
                        .when(can_annotate && !a.fill_sign, |r| {
                            r.child(
                                button(
                                    "reply",
                                    "Reply",
                                    Command::Ask(Form::Reply(a.page, a.index)),
                                    cx,
                                )
                                .h(px(28.))
                                .px(px(5.))
                                .gap(px(5.))
                                .text_color(c.muted)
                                .child(icon("reply", 13.))
                                .child("Reply"),
                            )
                        }),
                )
            });
        div()
            .ml(px(depth.min(3) as f32 * 12.))
            .when(depth > 0, |s| {
                s.border_l_2().border_color(c.line).pl(px(4.))
            })
            .child(
                ui::active(
                    bind(
                        format!("comment-{}-{}", a.page, a.index),
                        description,
                        Command::SelectComment(root.0, root.1),
                        cx,
                    ),
                    self.markup.selected_comment(self.doc(), self.page()) == Some(row_key),
                    c,
                )
                .debug_selector(move || format!("comment-{}-{}", row_key.0, row_key.1))
                .w_full()
                .px(px(5.))
                .py(px(4.))
                .child(col().w_full().gap(px(3.)).child(title).child(body)),
            )
    }
}

const TYPES: [&str; 5] = [
    "All types",
    "Notes",
    "Text marks",
    "Drawings",
    "Fill & sign",
];

fn comment_title(a: &Annotation, reply: bool) -> (&str, &'static str) {
    if reply {
        return ("Reply", "corner-down-right");
    }
    if drawn_signature(a) {
        return ("Signature", Tool::Sign.icon());
    }
    if a.fill_sign {
        return ("Fill & sign", Tool::Sign.icon());
    }
    let label = match baya_pdf_engine::comment_kind(a) {
        "Sticky Note" => "Sticky note",
        "Text Box" => "Text box",
        other => other,
    };
    let symbol = match a.subtype.as_str() {
        "Text" => Tool::Note.icon(),
        "FreeText" => Tool::Text.icon(),
        "Highlight" => Tool::Highlight.icon(),
        "Underline" => Tool::Underline.icon(),
        "StrikeOut" => "strikethrough",
        "Squiggly" => "spline",
        "Square" => Tool::Box.icon(),
        "Circle" => "circle",
        "Ink" => Tool::Pen.icon(),
        "Stamp" => "stamp",
        "FileAttachment" => "paperclip",
        _ => "message-square",
    };
    (label, symbol)
}

fn menu_button(id: &'static str, symbol: &'static str, tip: &'static str, size: f32) -> MenuButton {
    MenuButton::new(id)
        .debug_selector(|| id.to_owned())
        .ghost()
        .size(px(size))
        .p_0()
        .tooltip(tip)
        .child(icon(symbol, 16.))
        // DropdownMenu opens on mouse-down. Expose a press action to accessibility
        // clients and keep the click from also jumping to the annotation's page.
        .on_click(|_, _, cx| cx.stop_propagation())
}

fn comment_menu(
    a: &Annotation,
    change: CommentTarget,
    cx: &Context<Editor>,
) -> impl IntoElement + use<> {
    let editor = cx.weak_entity();
    let (page, index) = key(a);
    let edit = !a.fill_sign && !a.locked;
    let format = markup::editable_tool(a).is_some();
    menu_button("comment-actions", "ellipsis", "More actions", 28.).dropdown_menu_with_anchor(
        Anchor::TopRight,
        move |menu, _, _| {
            let item = |label, symbol, command: Command| {
                let editor = editor.clone();
                PopupMenuItem::new(label)
                    .icon(icon(symbol, 15.))
                    .on_click(move |_, w, cx| {
                        _ = editor.update(cx, |s, cx| s.dispatch(command.clone(), w, cx));
                    })
            };
            let menu = menu.accessibility_label("Comment actions").min_w(px(172.));
            if change.locked {
                return menu.item(item("Unlock", "lock-open", change.lock_command()));
            }
            menu.when(edit, |m| {
                m.item(item("Edit comment", "pencil", Command::EditComment(change)))
            })
            .when(format, |m| {
                m.item(item(
                    "Format annotation",
                    "sliders-horizontal",
                    Command::FormatMark(page, index),
                ))
            })
            .item(item("Lock", "lock", change.lock_command()))
            .separator()
            .item(item("Delete comment", "trash", Command::RemoveNote(change)).danger())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{CommentTarget, toolbar_origin};
    use crate::{Command, Edit, Editor, Form, Preferences, Root};
    use baya_pdf_engine::Shape;
    use baya_pdf_engine::render::{PageRenderer, RenderRequest, RequestKind};
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, point, px, size};

    #[test]
    fn selection_toolbar_stays_on_the_page_near_top_and_side_edges() {
        let page = size(px(400.), px(600.));
        assert_eq!(
            toolbar_origin([365., 6., 397., 24.], 1., page, 150., 42.),
            point(px(250.), px(30.)),
        );
        assert_eq!(
            toolbar_origin([5., 50., 15., 75.], 2., page, 150., 42.),
            point(px(0.), px(52.)),
        );
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn sidebar_filter_stays_on_page_and_edit_reveals_the_note(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(780.), px(530.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |s, cx| {
                let bytes = s.session.create_blank(612., 792., 2).unwrap();
                let id = s.session.open_new("Review.pdf", bytes).unwrap();
                s.switch(Some(id), cx);
                s.goto(1, cx);
                s.annotate(
                    Shape::Note {
                        at: [80., 300.],
                        icon: Default::default(),
                    },
                    "Check the date".into(),
                    None,
                    cx,
                )
                .unwrap();
                s.goto(0, cx);
                s.dispatch(Command::TogglePanel(crate::Panel::Comments), w, cx);
            });
        });
        view.run_until_parked();
        let click = |view: &mut VisualTestContext, id| {
            let bounds = view
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            view.simulate_click(bounds.center(), Default::default());
            view.run_until_parked();
        };
        click(&mut view, "comment-filter");
        view.simulate_keystrokes("down down enter");
        view.update(|_, cx| {
            let s = editor.read(cx);
            assert_eq!(s.review.kind, 1);
            assert_eq!(s.page(), 0);
        });
        click(&mut view, "clear-comment-type");
        click(&mut view, "comment-actions");
        view.simulate_keystrokes("down enter");
        view.run_until_parked();
        view.update(|w, cx| {
            let s = editor.read(cx);
            assert_eq!(s.page(), 1);
            assert_eq!(s.review.kind, 0);
            assert!(s.dialog.is_none());
            let field = &s.comment.as_ref().unwrap().input;
            assert_eq!(field.read(cx).value().as_str(), "Check the date");
            assert!(field.read(cx).has_selection_focus(w, cx));
        });
        view.simulate_keystrokes("n e w enter");
        view.update(|_, cx| {
            let s = editor.read(cx);
            assert!(s.comment.is_none());
            assert_eq!(
                s.doc().unwrap().info.annotations[0].contents.as_deref(),
                Some("new")
            );
        });
    }

    #[gpui::test]
    fn selected_text_comment_has_quads_author_and_unloaded_page_excerpt(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1000.), px(730.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let entity = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            entity.update(cx, |editor, cx| {
                let bytes = editor.session.create_blank(612., 792., 2).unwrap();
                let id = editor.session.open_new("Comments.pdf", bytes).unwrap();
                editor.switch(Some(id), cx);
                editor
                    .edit(
                        Edit::AddText {
                            page: 1,
                            text: baya_pdf_engine::AddedText {
                                rect: [72., 72., 156., 90.],
                                text: "Read this".into(),
                                size: 14.,
                                ..Default::default()
                            },
                        },
                        cx,
                    )
                    .unwrap();
                editor.goto(1, cx);
                let doc = editor.doc().unwrap();
                let mut renderer = PageRenderer::new(
                    doc.display.clone(),
                    editor.session.render_config(id).unwrap(),
                );
                let text = renderer
                    .render(RenderRequest {
                        page: 1,
                        kind: RequestKind::Text,
                        ..Default::default()
                    })
                    .text
                    .unwrap();
                assert_eq!(text.text_of(0..text.glyphs.len()), "Read this");
                editor.selected_text = Some(0..text.glyphs.len());
                editor.preview.text = Some((1, text));
                assert!(editor.selection_toolbar(1, cx).is_some());
                editor.prefs.comment_author = "Jordan Rivera".into();
                editor.dispatch(Command::CommentSelection, w, cx);
                assert!(editor.dialog.is_none());
                assert!(editor.selection_toolbar(1, cx).is_none());
                let input = editor.comment.as_ref().unwrap().input.clone();
                input.update(cx, |s, cx| s.set_value("Check this wording", w, cx));
                editor.dispatch(Command::Accept, w, cx);
                let a = &editor.doc().unwrap().info.annotations[0];
                assert_eq!(a.page, 1);
                assert_eq!(a.quads.len(), 1);
                assert_eq!(a.contents.as_deref(), Some("Check this wording"));
                assert_eq!(a.author.as_deref(), Some("Jordan Rivera"));
                let a_index = a.index;
                editor.dispatch(Command::Ask(Form::Reply(1, a_index)), w, cx);
                let input = editor.dialog.as_ref().unwrap().input.clone().unwrap();
                input.update(cx, |s, cx| s.set_value("Confirmed", w, cx));
                editor.dispatch(Command::Accept, w, cx);
                assert!(editor.doc().unwrap().info.annotations.iter().any(|a| {
                    a.parent == Some((1, a_index)) && a.author.as_deref() == Some("Jordan Rivera")
                }));
                editor.goto(0, cx);
                editor.preview.text = None;
                assert!(editor.preview.text(1).is_none());
                editor.prepare_review_excerpts(cx);
            });
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let editor = entity.read(cx);
            assert!(editor.preview.text(1).is_none());
            let a = &editor.doc().unwrap().info.annotations[0];
            assert_eq!(editor.excerpt(a).as_deref(), Some("“Read this”"));
        });
        view.update(|_, cx| {
            entity.update(cx, |editor, cx| {
                let id = editor.id().unwrap();
                editor
                    .edit(
                        Edit::Protect(baya_pdf_engine::Protection {
                            open_password: Some("fixture-reader".into()),
                            permissions_password: Some("fixture-owner".into()),
                            copy: false,
                            ..Default::default()
                        }),
                        cx,
                    )
                    .unwrap();
                let bytes = editor.session.save_bytes(id).unwrap();
                let restricted = editor
                    .session
                    .open("Restricted.pdf", None, bytes, Some("fixture-reader"))
                    .unwrap();
                editor.switch(Some(restricted), cx);
                editor.panel = Some(crate::Panel::Comments);
                editor.prepare_review_excerpts(cx);
                assert!(editor.review.excerpts.is_none());
                let doc = editor.doc().unwrap();
                assert!(!doc.allows_copying());
                assert!(editor.excerpt(&doc.info.annotations[0]).is_none());
            });
        });
    }

    #[gpui::test]
    fn comment_deletion_is_immediate_and_undoable_with_or_without_replies(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1000.), px(730.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            entity.unwrap().update(cx, |editor, cx| {
                let bytes = editor.session.create_blank(612., 792., 1).unwrap();
                let id = editor.session.open_new("Comments.pdf", bytes).unwrap();
                editor.switch(Some(id), cx);
                editor
                    .annotate(
                        Shape::Note {
                            at: [80., 300.],
                            icon: Default::default(),
                        },
                        "Question".into(),
                        None,
                        cx,
                    )
                    .unwrap();
                let delete_and_undo =
                    |editor: &mut Editor, w: &mut gpui::Window, cx: &mut gpui::Context<Editor>| {
                        let doc = editor.doc().unwrap();
                        let target = CommentTarget::for_row(doc, &doc.info.annotations[0]);
                        editor.dispatch(Command::RemoveNote(target), w, cx);
                        assert!(editor.dialog.is_none());
                        assert!(editor.doc().unwrap().info.annotations.is_empty());
                        assert!(matches!(&editor.notice_action, Some(Command::Undo)));
                        editor.dispatch(Command::Undo, w, cx);
                        assert_eq!(
                            editor.doc().unwrap().info.annotations[0]
                                .contents
                                .as_deref(),
                            Some("Question")
                        );
                        assert!(editor.toast.is_none() && editor.notice_action.is_none());
                    };
                delete_and_undo(editor, w, cx);
                let index = editor.doc().unwrap().info.annotations[0].index;
                for reply in ["First", "Second"] {
                    editor
                        .edit(
                            Edit::ReplyToAnnotation {
                                page: 0,
                                index,
                                text: reply.into(),
                                author: "User".into(),
                            },
                            cx,
                        )
                        .unwrap();
                }
                delete_and_undo(editor, w, cx);
                assert_eq!(
                    editor
                        .doc()
                        .unwrap()
                        .info
                        .annotations
                        .iter()
                        .filter(|a| a.parent.is_some())
                        .count(),
                    2
                );
            })
        });
    }
}
