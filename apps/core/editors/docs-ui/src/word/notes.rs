//! Note navigation uses the same marker text and positions as the painted document.
use super::*;
use skaf_docs::{
    Selection,
    doc::{PartKind, StoryRef, para::NoteKind},
    layout::{DocLayout, Page, Placed, turn_point, unturn_point},
};
use std::collections::HashSet;

pub(super) struct Entry {
    pub id: u32,
    pub kind: NoteKind,
    pub number: String,
    pub page: usize,
    pub excerpt: String,
}

pub(super) struct Origin {
    id: u32,
    pos: Pos,
}

struct Marker<'a> {
    id: u32,
    kind: NoteKind,
    number: &'a str,
    start: Pos,
    end: usize,
    bounds: Bounds<Pixels>,
}

pub(super) fn is_insert(command: &str) -> bool {
    matches!(command, "references.footnote" | "references.endnote")
}

fn kind(doc: &WordDocument, id: u32) -> Option<NoteKind> {
    match doc.parts.get(&id)?.kind {
        PartKind::Footnote => Some(NoteKind::Footnote),
        PartKind::Endnote => Some(NoteKind::Endnote),
        _ => None,
    }
}

pub(super) fn note_story(doc: &WordDocument, story: StoryRef) -> Option<u32> {
    let StoryRef(Some(id)) = story else {
        return None;
    };
    kind(doc, id).map(|_| id)
}

pub(super) fn active(tab: &WordTab) -> Option<u32> {
    note_story(&tab.session.doc, tab.session.story())
}

pub(super) fn story_at(doc: &WordDocument, page: &Page, x: f32, y: f32) -> Option<StoryRef> {
    page.items.iter().find_map(|item| match item {
        Placed::Lines {
            story,
            para,
            l0,
            l1,
            x: lx,
            y: ly,
            turn,
            ..
        } if note_story(doc, *story).is_some() => {
            let lines = &para.lines[*l0..*l1];
            let first = lines.first()?;
            let (u, v) = unturn_point(*turn, *lx, *ly, x, y);
            // Wrapped lines can have different widths. Use the line under the pointer.
            lines
                .iter()
                .any(|line| {
                    let top = line.top - first.top;
                    (top - 2.0..=top + line.height + 2.0).contains(&v)
                        && (line.left - 8.0..=line.right + 8.0).contains(&u)
                })
                .then_some(*story)
        }
        Placed::Cell { story, rect, .. } if note_story(doc, *story).is_some() => {
            ((rect.x..=rect.x + rect.w).contains(&x) && (rect.y..=rect.y + rect.h).contains(&y))
                .then_some(*story)
        }
        _ => None,
    })
}

fn markers<'a>(doc: &WordDocument, page: &'a Page) -> Vec<Marker<'a>> {
    let mut markers = Vec::new();
    // Follow the layout's reading order, including references anchored in text boxes.
    for (index, item) in page.items.iter().enumerate() {
        let Placed::Lines {
            story,
            path,
            para,
            l0,
            l1,
            x,
            y,
            turn,
            ..
        } = item
        else {
            continue;
        };
        if para.notes.is_empty() || note_story(doc, *story).is_some() {
            continue;
        }
        let lines = &para.lines[*l0..*l1];
        let Some(first) = lines.first() else { continue };
        for &(cluster, id) in &para.notes {
            let Some(kind) = kind(doc, id) else { continue };
            let Some(line) = lines
                .iter()
                .find(|line| (line.c0..line.c1).contains(&cluster))
            else {
                continue;
            };
            let (Some(left), Some(right)) = (line.cl_left(cluster), line.cl_right(cluster)) else {
                continue;
            };
            let glyph = &para.clusters[cluster];
            let number = para
                .shown
                .binary_search_by_key(&cluster, |(index, ..)| *index)
                .map_or("", |index| para.shown[index].1.as_str());
            let top = line.top - first.top;
            let (x0, y0) = turn_point(*turn, *x, *y, left, top);
            let (x1, y1) = turn_point(*turn, *x, *y, right, top + line.height);
            markers.push((
                page.reading.get(index).copied().unwrap_or(index),
                Marker {
                    id,
                    kind,
                    number,
                    start: Pos::new(*story, path.clone(), glyph.start),
                    end: glyph.end,
                    bounds: Bounds::new(
                        point(px(x0.min(x1)), px(y0.min(y1))),
                        size(px((x1 - x0).abs()), px((y1 - y0).abs())),
                    ),
                },
            ));
        }
    }
    markers.sort_by_key(|(order, _)| *order);
    markers.into_iter().map(|(_, marker)| marker).collect()
}

fn references<'a>(
    doc: &'a WordDocument,
    layout: &'a DocLayout,
) -> impl Iterator<Item = (usize, Marker<'a>)> {
    layout.pages.iter().enumerate().flat_map(|(page, sheet)| {
        markers(doc, sheet)
            .into_iter()
            .map(move |marker| (page, marker))
    })
}

pub(super) fn entries(tab: &WordTab, layout: &DocLayout) -> Vec<Entry> {
    let doc = &tab.session.doc;
    if !doc
        .parts
        .values()
        .any(|part| matches!(part.kind, PartKind::Footnote | PartKind::Endnote))
    {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    references(doc, layout)
        .filter(|(_, marker)| seen.insert(marker.id))
        .map(|(page, marker)| {
            let text = doc.shown_text(StoryRef::part(marker.id));
            let preview: String = text.trim().chars().take(160).collect();
            Entry {
                id: marker.id,
                kind: marker.kind,
                number: marker.number.into(),
                page,
                excerpt: preview.split_whitespace().collect::<Vec<_>>().join(" "),
            }
        })
        .collect()
}

pub(super) fn targets<Editor: crate::Host>(
    page: &Page,
    page_index: usize,
    scale: f32,
    tab_id: WordId,
    tab: &WordTab,
    cx: &Context<Editor>,
) -> Vec<AnyElement> {
    let active = active(tab);
    let rev = tab.session.rev();
    markers(&tab.session.doc, page)
        .into_iter()
        .filter(|marker| marker.bounds.size.width > px(0.) && marker.bounds.size.height > px(0.))
        .enumerate()
        .map(|(index, marker)| {
            let id = marker.id;
            let start = marker.start;
            let selected = active == Some(id)
                && tab
                    .note_origin
                    .as_ref()
                    .is_none_or(|origin| origin.id != id || origin.pos == start);
            let label = match marker.kind {
                NoteKind::Footnote => "Go to footnote",
                NoteKind::Endnote => "Go to endnote",
            };
            let label: SharedString = if marker.number.is_empty() {
                label.into()
            } else {
                format!("{label} {}", marker.number).into()
            };
            let rect = marker.bounds;
            div()
                .id((
                    SharedString::from(format!("word-note-markers-{page_index}")),
                    index,
                ))
                .debug_selector(move || format!("word-note-marker-{id}"))
                .role(Role::Link)
                .aria_label(label.clone())
                .absolute()
                .left(rect.left() * scale - px(1.))
                .top(rect.top() * scale)
                .w(rect.size.width * scale + px(2.))
                .h(rect.size.height * scale)
                .rounded(px(2.))
                .cursor_pointer()
                .when(selected, |marker| marker.bg(rgba(0x4094ff44)))
                .hover(|marker| marker.bg(rgba(0x4094ff33)))
                .tooltip(move |_, cx| ::ui::tooltip(label.clone(), cx))
                .on_click(cx.listener(move |editor, event: &ClickEvent, w, cx| {
                    if let ClickEvent::Mouse(click) = event
                        && (click.down.click_count != 1
                            || click.down.modifiers.shift
                            || click.up.modifiers.shift
                            || (click.up.position - click.down.position).magnitude() > 4.)
                    {
                        return;
                    }
                    if editor.active_word() == Some(tab_id)
                        && !editor.has_dialog()
                        && let Some(tab) = editor.word_mut().filter(|tab| tab.session.rev() == rev)
                    {
                        tab.note_origin = Some(Origin {
                            id,
                            pos: start.clone(),
                        });
                        editor.go_to_word_note(id, w, cx);
                        cx.stop_propagation();
                    }
                }))
                .into_any_element()
        })
        .collect()
}

pub(in crate::word) trait WordNotesExt: crate::Host {
    fn word_note_insert_enabled(&self, command: &str) -> bool {
        self.word().is_some_and(|tab| {
            tab.session.story() == StoryRef::Body && tab.command_enabled(command)
        })
    }

    fn go_to_word_note(&mut self, id: u32, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        let doc = &tab.session.doc;
        if kind(doc, id).is_none() {
            return;
        }
        let mut pos = doc.start_of(StoryRef::part(id));
        if let Some(para) = doc.para_at(&pos)
            && matches!(para.object_at(pos.off), Some(skaf_docs::doc::para::InlineObject::NoteRef { id: mark, .. }) if *mark == id)
        {
            pos.off = para.next_boundary(pos.off);
            if para
                .text
                .get(pos.off..)
                .is_some_and(|text| text.starts_with(' '))
            {
                pos.off += 1;
            }
        }
        self.reveal_word_note_position(pos, tab.session.page_hint, w, cx);
    }

    fn back_to_word_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.word().and_then(active) {
            self.back_to_word_reference_for(id, w, cx);
        }
    }

    fn back_to_word_reference_for(&mut self, id: u32, w: &mut Window, cx: &mut Context<Self>) {
        let (page, pos) = {
            let Some(tab) = self.word_mut() else { return };
            let origin = tab.note_origin.as_ref().filter(|origin| origin.id == id);
            let layout = tab.session.layout();
            let mut references =
                references(&tab.session.doc, &layout).filter(|(_, marker)| marker.id == id);
            let Some(first) = references.next() else {
                return;
            };
            let (page, marker) = origin
                .filter(|origin| origin.pos != first.1.start)
                .and_then(|origin| references.find(|(_, marker)| marker.start == origin.pos))
                .unwrap_or(first);
            let mut pos = marker.start;
            pos.off = marker.end;
            (page, pos)
        };
        self.reveal_word_note_position(pos, page, w, cx);
    }
}
impl<T: crate::Host> WordNotesExt for T {}

trait WordNotesLocal: crate::Host {
    fn reveal_word_note_position(
        &mut self,
        pos: Pos,
        page_hint: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let Some(caret) = tab.session.layout().caret_on(&pos, page_hint) else {
            return;
        };
        self.end_word_input();
        let Some(tab) = self.word_mut() else { return };
        tab.session.close_typing();
        tab.session.column = None;
        tab.session.column_mode = false;
        tab.session.also_selected.clear();
        tab.session.set_selection(Selection::caret(pos));
        tab.session.page_hint = caret.page;
        tab.viewport.view.page = caret.page;
        tab.viewport.reveal = Some(stack::Reveal::Caret);
        if tab.panel == DocsPanel::Notes
            && crate::ui::compact_workspace(f32::from(w.viewport_size().width))
        {
            tab.inspector = false;
        }
        w.focus(self.focus(), cx);
        w.notify_text_selection_changed(self.focus());
        cx.notify();
    }
}
impl<T: crate::Host> WordNotesLocal for T {}
