//! Floating previews for comment ranges on the document canvas.
use super::*;
use ::ui::surface::SurfaceExt as _;
use gpui_base::{POPUP_PRIORITY, Placement, Positioner, Presence, Transition};
use skaf_docs::{
    comment_anchor_ranges, discussion_root,
    doc::{InlineObject, StoryRef, para::OBJ},
    layout::DocLayout,
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    page: usize,
    index: usize,
    thread: u32,
    anchor: u32,
}

#[derive(Clone, Copy)]
struct Preview {
    key: Key,
    generation: usize,
}

const ENTER_MS: u64 = 195;
const EXIT_MS: u64 = 105;

fn note_pose(progress: f32) -> (f32, f32, Pixels) {
    let lift = ::ui::motion::ease_out(progress);
    let spring = 3. * (progress * std::f32::consts::PI).sin() * lift;
    let gap = 5. + 7. * lift + spring;
    let ink = ((progress - 0.10) / 0.75).clamp(0., 1.);
    (gap, ink, px(3. * (1. - lift)))
}

fn close_delay(pointer: Point<Pixels>, anchor: Bounds<Pixels>, note: Bounds<Pixels>) -> Duration {
    let in_gap = if note.bottom() <= anchor.top() {
        pointer.y >= note.bottom() && pointer.y <= anchor.top()
    } else {
        pointer.y >= anchor.bottom() && pointer.y <= note.top()
    };
    let inset = px(8.);
    let left = anchor.left().max(note.left()) - inset;
    let right = anchor.right().min(note.right()) + inset;
    let crossing = !note.is_empty() && in_gap && pointer.x >= left && pointer.x <= right;
    Duration::from_millis(if crossing { 160 } else { 55 })
}

#[derive(Default)]
pub(super) struct State {
    active: Option<Preview>,
    outgoing: Option<Preview>,
    generation: usize,
    trigger_bounds: Bounds<Pixels>,
    open: bool,
    close: Option<Task<()>>,
    focus: BTreeMap<Key, (FocusHandle, [Subscription; 2])>,
    geometry: Option<Geometry>,
    edit_focus: Option<(FocusHandle, [Subscription; 2])>,
    note_bounds: Rc<Cell<Bounds<Pixels>>>,
}

struct Geometry {
    layout: Arc<DocLayout>,
    revision: u64,
    visible: std::ops::Range<usize>,
    scale: f32,
    anchors: Rc<Anchors>,
}

impl State {
    pub(super) fn anchors(
        &mut self,
        session: &WordSession,
        layout: &Arc<DocLayout>,
        visible: std::ops::Range<usize>,
        scale: f32,
    ) -> Rc<Anchors> {
        let revision = session.rev();
        if let Some(cache) = &self.geometry
            && Arc::ptr_eq(&cache.layout, layout)
            && cache.revision == revision
            && cache.visible == visible
            && cache.scale == scale
        {
            return cache.anchors.clone();
        }
        let anchors = Rc::new(anchors(session, layout, visible.clone(), scale));
        self.geometry = Some(Geometry {
            layout: layout.clone(),
            revision,
            visible,
            scale,
            anchors: anchors.clone(),
        });
        anchors
    }

    fn active_key(&self) -> Option<Key> {
        self.active.map(|preview| preview.key)
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.close = None;
        std::mem::replace(&mut self.open, false)
    }
}

#[derive(Default)]
pub(super) struct Anchors {
    bounds: BTreeMap<Key, Bounds<Pixels>>,
    first: BTreeMap<u32, Key>,
}

fn anchors(
    session: &WordSession,
    layout: &DocLayout,
    visible: std::ops::Range<usize>,
    scale: f32,
) -> Anchors {
    let doc = &session.doc;
    let mut ranges: Vec<_> = comment_anchor_ranges(session).into_iter().collect();
    ranges.sort_unstable_by_key(|(id, _)| *id);
    let mut anchors = Anchors::default();
    for (id, (mut start, end)) in ranges {
        if matches!(
            doc.para(start.story, &start.path).and_then(|p| p.object_at(start.off)),
            Some(InlineObject::CommentStart { id: anchor }) if *anchor == id
        ) {
            start.off += OBJ.len_utf8();
        }
        let thread = discussion_root(doc, id);
        let rects = if start < end && start.story == end.story {
            layout.selection_rects(doc, &start, &end, 0)
        } else {
            Vec::new()
        };
        let mut insert = |index, page, x, y, width, height| {
            if visible.contains(&page) {
                let key = Key {
                    page,
                    index,
                    thread,
                    anchor: id,
                };
                anchors.first.entry(thread).or_insert(key);
                anchors.bounds.insert(
                    key,
                    Bounds::new(
                        point(px(x * scale), px(y * scale)),
                        size(
                            px(width * scale).max(px(3.)),
                            px(height * scale).max(px(8.)),
                        ),
                    ),
                );
            }
        };
        if rects.is_empty() {
            if let Some(caret) = layout.caret_on(&start, 0) {
                insert(
                    0,
                    caret.page,
                    caret.x,
                    caret.top,
                    caret.width.max(3.),
                    caret.height,
                );
            }
        } else {
            for (index, (page, rect)) in rects.into_iter().enumerate() {
                insert(index, page, rect.x, rect.y, rect.w, rect.h);
            }
        }
    }
    anchors
}

fn open(editor: &mut Editor, doc: WordId, key: Key, cx: &mut Context<Editor>) {
    if editor.words.active != Some(doc) {
        return;
    }
    if let Some(tab) = editor.word_mut() {
        let state = &mut tab.comment_preview;
        state.close = None;
        if state.active_key() != Some(key) || !state.open {
            if state.active_key() != Some(key) {
                state.outgoing = state.active;
                state.generation = state.generation.wrapping_add(1);
                state.active = Some(Preview {
                    key,
                    generation: state.generation,
                });
                state.note_bounds = Rc::default();
            }
            state.open = true;
            cx.notify();
        }
    }
}

fn leave(editor: &mut Editor, doc: WordId, key: Key, w: &Window, cx: &mut Context<Editor>) {
    if editor.words.active != Some(doc) {
        return;
    }
    let Some(state) = editor.word_mut().map(|tab| &mut tab.comment_preview) else {
        return;
    };
    if state.active_key() != Some(key) || !state.open || state.close.is_some() {
        return;
    }
    let delay = close_delay(
        w.mouse_position(),
        state.trigger_bounds,
        state.note_bounds.get(),
    );
    state.close = Some(cx.spawn_in(w, async move |editor, cx| {
        cx.background_executor().timer(delay).await;
        let _ = cx.update(|w, cx| {
            let _ = editor.update(cx, |editor, cx| {
                if editor.words.active != Some(doc) {
                    return;
                }
                let Some(tab) = editor.word_mut() else { return };
                let state = &mut tab.comment_preview;
                if state.active_key() != Some(key) {
                    return;
                }
                // Trigger leave and note enter can be delivered in either order.
                // Recheck the painted note before dismissing it.
                let over_note = state.note_bounds.get().contains(&w.mouse_position());
                let editing = state
                    .edit_focus
                    .as_ref()
                    .is_some_and(|(focus, _)| focus.is_focused(w));
                state.close = None;
                if !over_note && !editing {
                    state.dismiss();
                    cx.notify();
                }
            });
        });
    }));
}

fn show_thread(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    if editor.words.active == Some(doc) {
        if let Some(tab) = editor.word_mut() {
            tab.comment_preview.dismiss();
        }
        editor.open_word_comment(key.thread, w, cx);
    }
}

pub(super) fn targets(
    state: &mut State,
    anchors: &Anchors,
    page: usize,
    doc: WordId,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<AnyElement> {
    let mut targets = Vec::new();
    for (&key, &bounds) in anchors.bounds.iter().filter(|(key, _)| key.page == page) {
        let focus = (anchors.first.get(&key.thread) == Some(&key)).then(|| {
            state
                .focus
                .entry(key)
                .or_insert_with(|| {
                    let focus = cx.focus_handle().tab_stop(true);
                    let enter =
                        cx.on_focus(&focus, w, move |editor, _, cx| open(editor, doc, key, cx));
                    let exit = cx.on_focus_out(&focus, w, move |editor, _, w, cx| {
                        leave(editor, doc, key, w, cx)
                    });
                    (focus, [enter, exit])
                })
                .0
                .clone()
        });
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(w));
        targets.push(
            div()
                .id(format!("word-comment-range-{}-{}", key.anchor, key.index))
                .debug_selector(move || format!("word-page-comment-{}", key.thread))
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
                .when(bounds.size.width == px(3.), |target| {
                    target.bg(rgb(0x956cc8))
                })
                .when(focused, |target| {
                    target.border_1().border_color(rgb(0x956cc8))
                })
                .on_hover(cx.listener(move |editor, hovered, w, cx| {
                    if *hovered {
                        open(editor, doc, key, cx);
                    } else if !focused {
                        leave(editor, doc, key, w, cx);
                    }
                }))
                // Keep the focus target separate from the pointer area so clicking
                // highlighted text still places the document caret.
                .children(focus.map(|focus| {
                    div()
                        .id("word-comment-focus")
                        .absolute()
                        .size(px(0.))
                        .track_focus(&focus)
                        .role(gpui::Role::Button)
                        .aria_label("Comment on highlighted text")
                        .on_click(cx.listener(move |editor, _, w, cx| {
                            show_thread(editor, doc, key, w, cx);
                            cx.stop_propagation();
                        }))
                }))
                .into_any_element(),
        );
    }
    targets
}

pub(super) fn note(
    tab: &mut WordTab,
    anchors: &Anchors,
    doc: WordId,
    colors: Colors,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<AnyElement> {
    tab.comment_preview
        .focus
        .retain(|key, _| anchors.first.get(&key.thread) == Some(key));
    let mut notes = Vec::with_capacity(2);
    if let Some(preview) = tab.comment_preview.outgoing {
        if let Some(note) = render_note(tab, anchors, doc, colors, preview, false, w, cx) {
            notes.push(note);
        } else {
            tab.comment_preview.outgoing = None;
        }
    }
    if let Some(preview) = tab.comment_preview.active {
        let open = tab.comment_preview.open;
        if let Some(note) = render_note(tab, anchors, doc, colors, preview, open, w, cx) {
            notes.push(note);
        } else {
            tab.comment_preview.dismiss();
            tab.comment_preview.active = None;
        }
    }
    notes
}

fn render_note(
    tab: &mut WordTab,
    anchors: &Anchors,
    doc: WordId,
    colors: Colors,
    preview: Preview,
    open: bool,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Option<AnyElement> {
    let state = &mut tab.comment_preview;
    let key = preview.key;
    let mut trigger = *anchors.bounds.get(&key)?;
    trigger.origin += tab.bounds.get().origin + tab.stack.sheet(key.page).origin;
    let viewport = tab.scroll.bounds();
    if !viewport.intersects(&trigger) {
        return None;
    }
    if open {
        state.trigger_bounds = trigger;
    }
    let timing = if open { ENTER_MS } else { EXIT_MS };
    let animation_id = (
        "word-comment-note",
        format!("{}-{}", doc.0, preview.generation),
    );
    let sample = Presence::new(animation_id, open)
        .transition(Transition::new(Duration::from_millis(timing)).ease(|progress| progress))
        .sample(w, cx);
    if !sample.should_render() {
        return None;
    }
    let edit = (!tab.storage.read_only()).then(|| {
        let focus = open.then(|| {
            &state
                .edit_focus
                .get_or_insert_with(|| {
                    let handle = cx.focus_handle().tab_stop(true);
                    let enter = cx.on_focus(&handle, w, |editor, _, _| {
                        if let Some(tab) = editor.word_mut() {
                            tab.comment_preview.close = None;
                        }
                    });
                    let exit = cx.on_focus_out(&handle, w, move |editor, _, w, cx| {
                        if let Some(key) = editor
                            .word()
                            .and_then(|tab| tab.comment_preview.active_key())
                        {
                            leave(editor, doc, key, w, cx);
                        }
                    });
                    (handle, [enter, exit])
                })
                .0
        });
        ::ui::action_button(
            ("word-comment-preview-edit", key.thread as usize),
            "Edit comment",
            cx.listener(move |editor, _, w, cx| {
                cx.stop_propagation();
                if editor.words.active == Some(doc) {
                    show_thread(editor, doc, key, w, cx);
                    editor.begin_word_comment_edit(key.thread, w, cx);
                }
            }),
        )
        .when_some(focus, |button, focus| button.track_focus(focus))
        .enabled(open)
        .outline()
        .flex_none()
        .h(px(24.))
        .px(px(7.))
        .gap(px(4.))
        .text_size(px(12.))
        .child(::ui::icon("pencil", 11.))
        .child("Edit")
    });
    let comment = tab.session.doc.comments.get(&key.thread)?;
    let text = tab.session.doc.plain_text(StoryRef::part(comment.part));
    let date = inspector::comment_date(&comment.date);
    let date = date.split_once(',').map_or(date.as_str(), |(day, _)| day);
    let width = px(280.).min(viewport.size.width - px(20.));
    if width <= px(32.) {
        return None;
    }

    let progress = sample.progress;
    // Reversals reuse the same pose at the current progress, so neither
    // the note nor its text can jump when the target changes mid-flight.
    let (distance, ink, tuck) = note_pose(progress);
    let fill = colors.soft.blend(colors.fg.opacity(0.045));
    let edge = colors.line.blend(colors.fg.opacity(0.16));
    let pointer = Rc::new(Cell::new(None));
    let note_bounds = open.then(|| state.note_bounds.clone());
    let card = div()
        .id(("word-comment-preview", preview.generation))
        .debug_selector(move || format!("word-comment-preview-{}", key.thread))
        .relative()
        .w(width)
        .squircle_frame(px(9.), fill, edge)
        .shadow_md()
        .px(px(15.))
        .py(px(12.))
        .text_color(colors.fg)
        .opacity(progress)
        .when(open, |card| {
            card.on_hover(cx.listener(move |editor, hovered, w, cx| {
                if *hovered {
                    if let Some(tab) = editor.word_mut()
                        && tab.comment_preview.active_key() == Some(key)
                    {
                        tab.comment_preview.close = None;
                    }
                } else {
                    leave(editor, doc, key, w, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |editor, _, w, cx| show_thread(editor, doc, key, w, cx)))
            .cursor_pointer()
        })
        .child(
            row()
                .relative()
                .top(tuck)
                .opacity(ink)
                .gap(px(7.))
                .items_center()
                .min_h(px(24.))
                .mb(px(5.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(comment.author.clone()),
                )
                .when(!date.is_empty(), |header| {
                    header.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child(format!("·  {date}")),
                    )
                })
                .child(div().flex_1())
                .children(edit),
        )
        .child(
            div()
                .id("word-comment-body")
                .relative()
                .top(tuck)
                .opacity(ink)
                .max_h((viewport.size.height / 3.).min(px(168.)))
                .overflow_y_scroll()
                .text_size(px(14.))
                .line_height(px(20.))
                .child(text),
        )
        .child(tail(
            pointer.clone(),
            note_bounds,
            px((distance - 1.).min(6. + 3. * (1. - progress))),
            fill,
            edge,
        ));
    Some(
        deferred(
            Positioner::side(trigger)
                .placement(Placement::Top)
                .boundary(viewport)
                .margin(px(8.))
                .offset(px(distance))
                .when(open, |positioner| positioner.occlude())
                .on_position(move |position| {
                    pointer.set(Some((position.placement, trigger.center().x)));
                })
                .child(card),
        )
        .with_priority(if open {
            POPUP_PRIORITY - 1
        } else {
            POPUP_PRIORITY - 2
        })
        .into_any_element(),
    )
}

fn tail(
    pointer: Rc<Cell<Option<(Option<Placement>, Pixels)>>>,
    note_bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    reach: Pixels,
    fill: Rgba,
    edge: Rgba,
) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _, _| {
            if let Some(note_bounds) = &note_bounds {
                note_bounds.set(bounds);
            }
        },
        move |bounds, _, w, _| {
            let Some((placement, target_x)) = pointer.get() else {
                return;
            };
            let above = placement == Some(Placement::Top);
            let x = target_x.clamp(bounds.left() + px(14.), bounds.right() - px(14.));
            let y = if above { bounds.bottom() } else { bounds.top() };
            let dir = if above { 1. } else { -1. };
            let points = [
                point(x - px(7.), y - px(dir)),
                point(x, y + reach * dir),
                point(x + px(7.), y - px(dir)),
            ];
            let mut triangle = PathBuilder::fill();
            triangle.move_to(points[0]);
            triangle.line_to(points[1]);
            triangle.line_to(points[2]);
            triangle.close();
            if let Ok(path) = triangle.build() {
                w.paint_path(path, fill);
            }
            let mut outline = PathBuilder::stroke(px(1.));
            outline.move_to(points[0]);
            outline.line_to(points[1]);
            outline.line_to(points[2]);
            if let Ok(path) = outline.build() {
                w.paint_path(path, edge);
            }
        },
    )
    .absolute()
    .inset(px(-1.))
}
