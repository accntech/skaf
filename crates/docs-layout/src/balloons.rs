//! Place print comments beside their pages, keeping reply threads together.

use std::collections::{BTreeMap, HashMap, HashSet};

use skaf_docs_geom::Rect;
use skaf_docs_model::{
    Document, Paragraph, Path, Pos, StoryRef,
    para::InlineObject,
    props::{Border, BorderStyle, CharProps, Rgb, TextColor},
};

use super::display::{author_order, revision_color};
use crate::{BoxInput, Ctx, DocLayout, Edges, Page, Placed, fit_box, layout_box, push_para};

pub const MARKUP_AREA: f32 = 216.;
const VIEW_INSET: f32 = 9.;
const BOX_WIDTH: f32 = MARKUP_AREA - VIEW_INSET * 2.;
const PADDING: f32 = 5.;
const CARD_STRIPE: f32 = 3.;
const TEXT_WIDTH: f32 = BOX_WIDTH - PADDING * 2. - CARD_STRIPE;
const STACK_PAD: f32 = 12.;
const CARD_GAP: f32 = 6.;
const SHORTEST: f32 = 18.;
const MAX_BALLOONS: usize = 5000;
const MAX_THREAD_REPLIES: usize = 200;
const MAX_LINKS: usize = 64;
const MAX_CACHED_REPLIES: usize = 8192;

#[cfg(test)]
mod anchor_tests;

fn start_of_thread(doc: &Document, first_id: u32) -> u32 {
    let mut id = first_id;
    for _ in 0..MAX_LINKS {
        crate::work::steps(1);
        let Some(parent) = doc.comments.get(&id).and_then(|comment| comment.parent) else { break };
        if parent == id || !doc.comments.contains_key(&parent) {
            break;
        }
        id = parent;
    }
    id
}

pub fn anchors(doc: &Document) -> Vec<(u32, Pos)> {
    let story = StoryRef::Body;
    let mut emitted = Vec::new();
    let mut included = HashSet::new();
    doc.visit_paragraphs(story, |route, para| {
        if emitted.len() == MAX_BALLOONS {
            return;
        }
        for (off, object) in para.objects_with_offsets() {
            let InlineObject::CommentStart { id } = *object else { continue };
            crate::work::steps(1);
            if !included.contains(&id) && doc.comments.contains_key(&id) && start_of_thread(doc, id) == id {
                included.insert(id);
                emitted.push((id, Pos::new(story, Path(route.to_vec()), off)));
                if emitted.len() == MAX_BALLOONS {
                    break;
                }
            }
        }
    });
    emitted
}

pub fn replies(doc: &Document) -> BTreeMap<u32, Vec<u32>> {
    let mut roots = HashMap::new();
    let mut groups = BTreeMap::new();
    for &id in doc.comments.keys() {
        let root = cached_thread_root(doc, id, &mut roots);
        if root != id {
            let replies: &mut Vec<_> = groups.entry(root).or_default();
            if replies.len() < MAX_THREAD_REPLIES {
                replies.push(id);
            }
        }
    }
    groups
}

/// Remember only completed paths so a cyclic or very long link chain still
/// has the same step limit when visited from a different reply.
fn cached_thread_root(doc: &Document, reply: u32, roots: &mut HashMap<u32, (u32, usize)>) -> u32 {
    let mut traversed = [0; MAX_LINKS];
    let mut depth = 0;
    let mut id = reply;
    while depth < traversed.len() {
        crate::work::steps(1);
        let resolved = roots.get(&id).copied().filter(|&(_, distance)| distance <= MAX_LINKS - depth);
        let (root, distance) = match resolved {
            Some(known) => known,
            None => {
                let next = doc.comments.get(&id).and_then(|comment| comment.parent);
                if let Some(parent) = next.filter(|parent| *parent != id && doc.comments.contains_key(parent)) {
                    traversed[depth] = id;
                    depth += 1;
                    id = parent;
                    continue;
                }
                (id, 0)
            }
        };
        let room = MAX_CACHED_REPLIES.saturating_sub(roots.len());
        for (offset, &child) in traversed[..depth].iter().rev().take(room).enumerate() {
            roots.insert(child, (root, distance + offset + 1));
        }
        return root;
    }
    id
}

struct Card {
    anchor: (f32, f32),
    height: f32,
    ink: Rgb,
    content: Vec<Placed>,
}

fn separator(from: (f32, f32), to: (f32, f32), pattern: BorderStyle, ink: Rgb, weight: f32) -> Placed {
    Placed::Rule {
        x0: from.0,
        y0: from.1,
        x1: to.0,
        y1: to.1,
        border: Border { style: pattern, color: Some(ink), metrics: From::from((weight, 0.)) },
    }
}

fn thread_card(ctx: &mut Ctx, ids: impl Iterator<Item = u32>, anchor: (f32, f32), ink: Rgb) -> Card {
    let doc = ctx.doc;
    let mut content = Vec::new();
    let mut y = PADDING;
    let x = CARD_STRIPE + PADDING;
    for (index, id) in ids.enumerate() {
        let Some(comment) = doc.comments.get(&id) else { continue };
        if index != 0 {
            y += 3.;
            content.push(separator((x, y), (x + TEXT_WIDTH, y), BorderStyle::Single, Rgb(200, 200, 200), 0.25));
            y += 3.;
        }
        let author = if comment.author.trim().is_empty() { "Author" } else { comment.author.as_str() };
        let story = StoryRef::part(comment.part);
        let label =
            Paragraph::with_text(author, CharProps { size: Some(9.), color: Some(TextColor::explicit(ink)), bold: Some(true), ..Default::default() });
        let laid = ctx.para_labelled(&label, TEXT_WIDTH, None, &[], 0., None);
        let bottom = laid.lines.len();
        let author_y = y + laid.lines.first().map(|line| line.top.max(0.)).unwrap_or_default();
        push_para(&mut content, (story, &[u32::MAX]), &laid, (0, bottom), (x, author_y), TEXT_WIDTH, Edges::own(&laid, 0, bottom));
        y += laid.height + 2.;
        if let Some(part) = doc.parts.get(&comment.part) {
            let laid = layout_box(ctx, BoxInput::other(story, &part.blocks, TEXT_WIDTH, 1, None));
            content.extend(laid.items.into_iter().map(|mut placed| {
                placed.translate(x, y);
                placed
            }));
            y += laid.height;
        }
    }
    Card { anchor, content, ink, height: y + PADDING }
}

fn place_cards(page: &mut Page, right_margin: f32, mut cards: Vec<Card>) {
    use BorderStyle::{Dashed, Single};

    cards.sort_by(|a, b| a.anchor.1.total_cmp(&b.anchor.1).then_with(|| a.anchor.0.total_cmp(&b.anchor.0)));
    let ceiling = STACK_PAD;
    let floor = (page.h - STACK_PAD).max(ceiling + SHORTEST);
    let mut space = ceiling;
    let mut desired: Vec<_> = cards
        .iter()
        .map(|card| {
            let top = (card.anchor.1 - 10.).max(space);
            space = top + card.height + CARD_GAP;
            top
        })
        .collect();

    // Correct from the foot of the page first so nearby cards keep their
    // relative positions when the last one would overflow.
    let mut limit = floor;
    for (top, card) in desired.iter_mut().zip(&cards).rev() {
        if *top + card.height > limit {
            *top = limit - card.height;
        }
        limit = *top - CARD_GAP;
    }
    let mut after = ceiling;
    for (mut card, planned) in cards.into_iter().zip(desired) {
        let top = planned.max(after);
        if top + SHORTEST > floor + 0.5 {
            break;
        }
        let available = floor - top;
        if card.height > available {
            card.content = fit_box(card.content, available - PADDING);
            card.height = available;
        }
        let x = right_margin + VIEW_INSET;
        let y = card.anchor.1;
        page.items.push(separator(card.anchor, (right_margin, y), Dashed, card.ink, 0.5));
        page.items.push(separator((right_margin, y), (x, top + 8.), Single, card.ink, 0.5));
        let area = Rect::new(x, top, BOX_WIDTH, card.height);
        let (right, bottom) = (area.right(), area.bottom());
        page.items.extend([
            Placed::Fill { rect: area, color: Rgb::WHITE },
            Placed::Fill { rect: Rect::new(x, top, CARD_STRIPE, card.height), color: card.ink },
            separator((x, top), (right, top), Single, card.ink, 0.5),
            separator((right, top), (right, bottom), Single, card.ink, 0.5),
            separator((x, bottom), (right, bottom), Single, card.ink, 0.5),
            separator((x, top), (x, bottom), Single, card.ink, 0.5),
        ]);
        after = top + card.height + CARD_GAP;
        page.items.extend(card.content.into_iter().map(|mut placed| {
            placed.translate(x, top);
            placed
        }));
    }
}

pub(crate) fn add(ctx: &mut Ctx, layout: &mut DocLayout) {
    let doc = ctx.doc;
    if doc.comments.is_empty() || layout.pages.is_empty() {
        return;
    }
    let starts = anchors(doc);
    if starts.is_empty() {
        return;
    }
    let replies = replies(doc);
    let author_ids = author_order(doc.comments.values().map(|comment| comment.author.as_str()));
    let mut buckets = BTreeMap::<usize, Vec<Card>>::new();
    for (id, pos) in starts {
        let Some(caret) = layout.caret_on(&pos, 0) else { continue };
        let Some(comment) = doc.comments.get(&id) else { continue };
        let author = author_ids.get(comment.author.as_str()).copied().unwrap_or_default();
        let ids = std::iter::once(id).chain(replies.get(&id).into_iter().flatten().copied());
        let card = thread_card(ctx, ids, (caret.x, caret.top + caret.height), revision_color(author));
        buckets.entry(caret.page).or_default().push(card);
    }

    for (number, page) in layout.pages.iter_mut().enumerate() {
        let edge = page.w;
        page.w += MARKUP_AREA;
        page.markup = MARKUP_AREA;
        if let Some(cards) = buckets.remove(&number) {
            place_cards(page, edge, cards);
        }
    }
}
