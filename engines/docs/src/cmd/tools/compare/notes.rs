//! Match note content and reference locations without replacing old note IDs by position.
use super::*;
use skaf_docs_model::{PartKind, para::NoteKind};
use std::collections::{HashMap, HashSet, VecDeque};

const REQUIRED_SCORE: u32 = 400;
const TOKEN_LIMIT: usize = 200;
const CONTEXT_LENGTH: usize = 128;
pub(super) const MAX_NOTE_ALIGN_BUDGET: u64 = 200_000;
pub(in crate::cmd::tools) const MAX_NOTE_ALIGN_RUN: usize = 200;

type Positions = (usize, usize);
type Alignment = (Vec<(u32, u32)>, Vec<u32>, Vec<u32>);

fn note_kind(kind: PartKind) -> Option<NoteKind> {
    match kind {
        PartKind::Footnote => Some(NoteKind::Footnote),
        PartKind::Endnote => Some(NoteKind::Endnote),
        _ => None,
    }
}

pub(super) fn document_note_ids(doc: &Document, kind: PartKind) -> Vec<u32> {
    let Some(tag) = note_kind(kind) else { return Vec::new() };
    let mut remaining: HashSet<_> = doc.parts.iter().filter(|(_, part)| part.kind == kind).map(|(&key, _)| key).collect();
    let mut sequence = Vec::with_capacity(remaining.len());
    doc.objects_in_reading_order(&mut |object| {
        if let InlineObject::NoteRef { id, kind, .. } = object
            && *kind == tag
            && remaining.remove(id)
        {
            sequence.push(*id);
        }
    });
    let begin = sequence.len();
    sequence.extend(remaining);
    sequence[begin..].sort_unstable();
    sequence
}

struct Location {
    block: usize,
    paragraph: Arc<str>,
    leading: String,
    trailing: String,
}

fn before(s: &str) -> &str {
    s.char_indices().rev().nth(CONTEXT_LENGTH - 1).map_or(s, |(off, _)| &s[off..])
}

fn after(s: &str) -> &str {
    s.char_indices().nth(CONTEXT_LENGTH).map_or(s, |(off, _)| &s[..off])
}

fn locations(doc: &Document, kind: PartKind, opts: &CompareOptions) -> HashMap<u32, Location> {
    let Some(tag) = note_kind(kind) else { return HashMap::new() };
    let mut result = HashMap::new();
    doc.objects_in_reading_order_by_block(&mut |block, para, slot| {
        if !matches!(para.objects.get(slot), Some(InlineObject::NoteRef { id, kind, .. }) if *kind == tag && !result.contains_key(id)) {
            return true;
        }

        let mut shown = String::with_capacity(para.text.len());
        let mut nearby = Vec::new();
        let mut next = 0;
        let mut objects = para.objects.iter();
        for (offset, mark) in para.text.match_indices(OBJ) {
            shown.push_str(&para.text[next..offset]);
            if let Some(object) = objects.next() {
                if let InlineObject::NoteRef { id, kind, .. } = object
                    && *kind == tag
                    && !result.contains_key(id)
                {
                    nearby.push((*id, shown.len()));
                }
                shown.push_str(object.plain_text());
            }
            next = offset + mark.len();
        }
        shown.push_str(&para.text[next..]);
        let key = Arc::<str>::from(opts.key(&shown));
        for (id, offset) in nearby {
            result.entry(id).or_insert_with(|| Location {
                block,
                paragraph: Arc::clone(&key),
                leading: opts.key(before(&shown[..offset])),
                trailing: opts.key(after(&shown[offset..])),
            });
        }
        true
    });
    result
}

struct Summary {
    id: u32,
    key: String,
    location: Option<Location>,
}

struct Note<'a> {
    content: &'a Summary,
    words: Vec<&'a str>,
}

impl Note<'_> {
    fn id(&self) -> u32 {
        self.content.id
    }
    fn key(&self) -> &str {
        &self.content.key
    }
    fn location(&self) -> Option<&Location> {
        self.content.location.as_ref()
    }
}

fn summarize(doc: &Document, ids: &[u32], kind: PartKind, opts: &CompareOptions) -> Vec<Summary> {
    let mut positions = locations(doc, kind, opts);
    ids.iter()
        .map(|id| {
            let text = doc.parts.get(id).map(part_text).unwrap_or_default();
            Summary { id: *id, key: opts.key(&text), location: positions.remove(id) }
        })
        .collect()
}

fn tokenize(all: &[Summary], characters: bool) -> Vec<Note<'_>> {
    all.iter()
        .map(|content| {
            let key = &content.key;
            let words = if characters {
                key.char_indices()
                    .filter_map(|(offset, c)| (!c.is_whitespace()).then_some(&key[offset..offset + c.len_utf8()]))
                    .take(TOKEN_LIMIT)
                    .collect()
            } else {
                key.split_whitespace().take(TOKEN_LIMIT).collect()
            };
            Note { content, words }
        })
        .collect()
}

// The iterator direction selects a common prefix or suffix. Only retain
// boundaries which finish a word on both sides and include alphanumeric text.
fn shared_words(mut left: impl Iterator<Item = char>, mut right: impl Iterator<Item = char>) -> usize {
    let mut prev = None;
    let mut good = 0;
    let mut count = 0;
    let mut letters = false;
    loop {
        let a = left.next();
        let b = right.next();
        if letters
            && (prev.is_some_and(|ch: char| !ch.is_alphanumeric())
                || (a.is_none_or(|ch| !ch.is_alphanumeric()) && b.is_none_or(|ch| !ch.is_alphanumeric())))
        {
            good = count;
        }
        let (Some(a), Some(b)) = (a, b) else { return good };
        if a != b {
            return good;
        }
        count += 1;
        letters |= a.is_alphanumeric();
        prev = Some(a);
    }
}

fn position_score(a: Option<&Location>, b: Option<&Location>) -> usize {
    match (a, b) {
        (Some(a), Some(b)) => shared_words(a.leading.chars().rev(), b.leading.chars().rev()) + shared_words(a.trailing.chars(), b.trailing.chars()),
        _ => 0,
    }
}

fn similarity(a: &Note<'_>, b: &Note<'_>, budget: &mut u64) -> u32 {
    if !a.key().is_empty() && a.key() == b.key() {
        return 1000;
    }
    let (same_para, same_block) = match (a.location(), b.location()) {
        (Some(a), Some(b)) => (!a.paragraph.is_empty() && a.paragraph == b.paragraph, a.block == b.block),
        _ => (false, false),
    };
    let length = a.words.len() + b.words.len();
    let score = if length == 0 {
        1000
    } else if !same_para && !same_block && a.words.len().min(b.words.len()) * 2000 < REQUIRED_SCORE as usize * length {
        0
    } else {
        (lcs_len(&a.words, &b.words, budget) * 2000 / length) as u32
    };
    if same_para || (same_block && score >= 300) {
        let context = position_score(a.location(), b.location()).min(99) as u32;
        let augmented = if same_para { score.max(500) + 200 } else { score + 100 };
        (augmented + context).min(999)
    } else {
        score
    }
}

#[derive(Default, Clone, Copy)]
struct Best {
    score: usize,
    single: Option<usize>,
}

impl Best {
    fn record(&mut self, score: usize, index: usize) {
        if score > self.score {
            *self = Self { score, single: Some(index) };
        } else if score == self.score {
            self.single = None;
        }
    }
}

fn unique<K: Eq + std::hash::Hash>(entries: impl IntoIterator<Item = (K, usize)>) -> HashMap<K, Option<usize>> {
    let mut keys = HashMap::new();
    for (label, index) in entries {
        keys.entry(label).and_modify(|slot| *slot = None).or_insert(Some(index));
    }
    keys
}

type Context<'a> = (&'a str, &'a str);

fn context_index<'a>(notes: &'a [Note<'_>], indices: &[usize]) -> HashMap<Context<'a>, Option<usize>> {
    unique(indices.iter().filter_map(|&i| {
        let point = notes[i].location()?;
        if point.leading.is_empty() && point.trailing.is_empty() {
            return None;
        }
        Some(((point.leading.as_str(), point.trailing.as_str()), i))
    }))
}

fn repeated_content(old: &[Note<'_>], new: &[Note<'_>]) -> Vec<Positions> {
    let mut repeated = HashMap::<&str, (Vec<usize>, Vec<usize>)>::new();
    for (is_old, notes) in [(true, old), (false, new)] {
        for (index, note) in notes.iter().enumerate().filter(|(_, n)| !n.key().is_empty()) {
            let (left, right) = repeated.entry(note.key()).or_default();
            if is_old {
                left.push(index);
            } else {
                right.push(index);
            }
        }
    }
    let mut found = Vec::new();
    for (left, right) in repeated.into_values() {
        if left.is_empty() || right.is_empty() || (left.len() == 1 && right.len() == 1) {
            continue;
        }
        let on_left = context_index(old, &left);
        let on_right = context_index(new, &right);
        let mut paired = HashSet::new();
        let mut matched = HashSet::new();
        for (pos, index) in on_left {
            if let Some(i) = index
                && let Some(&Some(j)) = on_right.get(&pos)
            {
                found.push((i, j));
                paired.insert(i);
                matched.insert(j);
            }
        }
        let a: Vec<_> = left.into_iter().filter(|i| !paired.contains(i)).collect();
        let b: Vec<_> = right.into_iter().filter(|i| !matched.contains(i)).collect();
        if a.is_empty() || b.is_empty() || (a.len().max(b.len()) > MAX_NOTE_ALIGN_RUN) {
            continue;
        }
        let mut outgoing = vec![Best::default(); a.len()];
        let mut incoming = vec![Best::default(); b.len()];
        for (&i, best) in a.iter().zip(&mut outgoing) {
            for (local, (&j, back)) in b.iter().zip(&mut incoming).enumerate() {
                let score = position_score(old[i].location(), new[j].location());
                if score != 0 {
                    best.record(score, local);
                    back.record(score, i);
                }
            }
        }
        for (i, result) in a.into_iter().zip(outgoing) {
            if let Some(j) = result.single
                && incoming[j].single == Some(i)
            {
                found.push((i, b[j]));
            }
        }
    }
    found.sort_unstable();
    found
}

fn increasing(anchors: &[Positions]) -> Vec<Positions> {
    let mut trail = vec![None; anchors.len()];
    let mut frontiers: Vec<usize> = Vec::new();
    for (index, &(_, current)) in anchors.iter().enumerate() {
        let step = frontiers.partition_point(|&position| anchors[position].1 < current);
        trail[index] = step.checked_sub(1).map(|prev| frontiers[prev]);
        if let Some(mark) = frontiers.get_mut(step) {
            *mark = index;
        } else {
            frontiers.push(index);
        }
    }
    let mut retained = Vec::with_capacity(frontiers.len());
    let mut head = frontiers.last().copied();
    while let Some(index) = head {
        retained.push(anchors[index]);
        head = trail[index];
    }
    retained.reverse();
    retained
}

#[derive(Default)]
struct Identities {
    links: Vec<Positions>,
    left: HashSet<usize>,
    right: HashSet<usize>,
}

impl Identities {
    fn pair(&mut self, (a, b): Positions) {
        self.links.push((a, b));
        self.left.insert(a);
        self.right.insert(b);
    }
}

struct ByParagraph<'a> {
    paragraph: HashMap<&'a str, Option<usize>>,
    block: HashMap<(&'a str, usize), Option<usize>>,
}

fn paragraph_index<'a>(notes: &'a [&Note<'_>], excluded: &HashSet<usize>) -> ByParagraph<'a> {
    let available = || {
        notes.iter().enumerate().filter_map(|(i, &note)| {
            let loc = note.location()?;
            (!loc.paragraph.is_empty() && !excluded.contains(&i)).then_some((i, loc))
        })
    };
    ByParagraph {
        paragraph: unique(available().map(|(i, loc)| (loc.paragraph.as_ref(), i))),
        block: unique(available().map(|(i, loc)| ((loc.paragraph.as_ref(), loc.block), i))),
    }
}

fn identity_only(old: &[&Note<'_>], new: &[&Note<'_>]) -> Alignment {
    let mut links = Identities::default();
    let mut available = HashMap::<&str, VecDeque<usize>>::new();
    for (j, item) in new.iter().enumerate() {
        let key = item.key();
        if !key.is_empty() {
            available.entry(key).or_default().push_back(j);
        }
    }
    let mut limit = 0;
    for (i, item) in old.iter().enumerate() {
        if let Some(options) = available.get_mut(item.key()) {
            while let Some(j) = options.pop_front() {
                if j >= limit {
                    links.pair((i, j));
                    limit = j + 1;
                    break;
                }
            }
        }
    }

    let left = paragraph_index(old, &links.left);
    let right = paragraph_index(new, &links.right);
    let mut angles = Vec::new();
    for (paragraph, loc) in &left.paragraph {
        if let (Some(i), Some(Some(j))) = (loc, right.paragraph.get(paragraph)) {
            angles.push((*i, *j));
        }
    }
    for (key, loc) in left.block {
        if left.paragraph.get(key.0).copied().flatten().is_some() && right.paragraph.get(key.0).copied().flatten().is_some() {
            continue;
        }
        if let (Some(i), Some(Some(j))) = (loc, right.block.get(&key)) {
            angles.push((i, *j));
        }
    }
    angles.retain(|&(a, b)| {
        let at = links.links.partition_point(|p| p.0 < a);
        (at == 0 || links.links[at - 1].1 < b) && links.links.get(at).is_none_or(|other| other.1 > b)
    });
    angles.sort_unstable();
    for pair in increasing(&angles) {
        links.pair(pair);
    }
    links.links.sort_unstable();
    let paired = links.links.into_iter().map(|(a, b)| (old[a].id(), new[b].id())).collect();
    let inserted = new.iter().enumerate().filter_map(|(i, n)| (!links.right.contains(&i)).then_some(n.id())).collect();
    let deleted = old.iter().enumerate().filter_map(|(i, n)| (!links.left.contains(&i)).then_some(n.id())).collect();
    (paired, inserted, deleted)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Pair,
    Retire,
    Add,
}

fn scored_run(old: &[&Note<'_>], new: &[&Note<'_>], budget: &mut u64) -> Alignment {
    if old.is_empty() || new.is_empty() {
        return (Vec::new(), new.iter().map(|n| n.id()).collect(), old.iter().map(|n| n.id()).collect());
    }
    let (n, m) = (old.len(), new.len());
    if n.max(m) > MAX_NOTE_ALIGN_RUN {
        return identity_only(old, new);
    }
    // Each cell retains a one-byte predecessor. A single score row suffices
    // because the next row uses only the current, diagonal, and left scores.
    let mut moves = Vec::with_capacity(n * m);
    let mut row = vec![0; m + 1];
    for origin in old {
        let mut diagonal = 0;
        for (j, revised) in new.iter().enumerate() {
            let above = row[j + 1];
            let left = row[j];
            let reward = similarity(origin, revised, budget);
            let route = if reward >= REQUIRED_SCORE && diagonal + reward >= above.max(left) {
                row[j + 1] = diagonal + reward;
                Route::Pair
            } else if above >= left {
                row[j + 1] = above;
                Route::Retire
            } else {
                row[j + 1] = left;
                Route::Add
            };
            moves.push(route);
            diagonal = above;
        }
    }
    if row[m] == 0 {
        return identity_only(old, new);
    }
    let mut i = n;
    let mut j = m;
    let (mut pair, mut insert, mut delete) = (Vec::new(), Vec::new(), Vec::new());
    while i > 0 && j > 0 {
        match moves[(i - 1) * m + j - 1] {
            Route::Pair => {
                i -= 1;
                j -= 1;
                pair.push((old[i].id(), new[j].id()));
            }
            Route::Retire => {
                i -= 1;
                delete.push(old[i].id());
            }
            Route::Add => {
                j -= 1;
                insert.push(new[j].id());
            }
        }
    }
    delete.extend(old[..i].iter().rev().map(|n| n.id()));
    insert.extend(new[..j].iter().rev().map(|n| n.id()));
    pair.reverse();
    insert.reverse();
    delete.reverse();
    (pair, insert, delete)
}

fn ordered_boundaries(anchors: &[Positions]) -> Vec<Positions> {
    let mut smallest_right = vec![usize::MAX; anchors.len()];
    let mut next = usize::MAX;
    for (&(_, col), slot) in anchors.iter().zip(&mut smallest_right).rev() {
        *slot = next;
        next = next.min(col);
    }
    let mut largest_left = None;
    let mut bounds = Vec::new();
    for (&(i, j), limit) in anchors.iter().zip(smallest_right) {
        if largest_left.is_none_or(|largest| j > largest) && j < limit {
            bounds.push((i, j));
        }
        largest_left = Some(largest_left.map_or(j, |largest: usize| largest.max(j)));
    }
    bounds
}

fn align_between(old: &[&Note<'_>], new: &[&Note<'_>], budget: &mut u64, result: &mut Alignment) {
    if old.is_empty() || new.is_empty() {
        result.1.extend(new.iter().map(|n| n.id()));
        result.2.extend(old.iter().map(|n| n.id()));
        return;
    }
    let first: Vec<_> = old.iter().map(|note| note.key()).collect();
    let second: Vec<_> = new.iter().map(|note| note.key()).collect();
    let ops = lcs_ops(&first, &second, budget);
    let (mut a, mut b) = (0, 0);
    for segment in ops.chunk_by(|x, y| (*x == Op::Same) == (*y == Op::Same)) {
        if segment.first() == Some(&Op::Same) {
            let count = segment.len();
            result.0.extend(old[a..a + count].iter().zip(&new[b..b + count]).map(|(left, right)| (left.id(), right.id())));
            a += count;
            b += count;
        } else {
            let left = segment.iter().filter(|&&op| op == Op::Del).count();
            let right = segment.len() - left;
            let (mut paired, mut inserted, mut deleted) = scored_run(&old[a..a + left], &new[b..b + right], budget);
            result.0.append(&mut paired);
            result.1.append(&mut inserted);
            result.2.append(&mut deleted);
            a += left;
            b += right;
        }
    }
}

pub(super) fn align_notes(
    orig: &Document,
    orig_ids: &[u32],
    revised: &Document,
    rev_ids: &[u32],
    kind: PartKind,
    opts: &CompareOptions,
    budget: &mut u64,
) -> Alignment {
    let origin = summarize(orig, orig_ids, kind, opts);
    let changed = summarize(revised, rev_ids, kind, opts);
    let left = tokenize(&origin, opts.characters);
    let right = tokenize(&changed, opts.characters);
    let preselected = repeated_content(&left, &right);
    let mut used = Identities::default();
    for &index in &preselected {
        used.pair(index);
    }
    let mut result = (preselected.iter().map(|&(i, j)| (left[i].id(), right[j].id())).collect(), Vec::new(), Vec::new());
    let mut previous = (0, 0);
    for (a, b) in ordered_boundaries(&preselected).into_iter().chain([(left.len(), right.len())]) {
        let first: Vec<_> = (previous.0..a).filter(|i| !used.left.contains(i)).map(|index| &left[index]).collect();
        let second: Vec<_> = (previous.1..b).filter(|i| !used.right.contains(i)).map(|index| &right[index]).collect();
        align_between(&first, &second, budget, &mut result);
        previous = (a + 1, b + 1);
    }
    result
}

pub(super) fn remap_note_refs(b: &Block, ids: &HashMap<u32, u32>, depth: usize) -> Block {
    if ids.is_empty() {
        return b.clone();
    }
    rewritten_refs(b, ids, depth).unwrap_or_else(|| b.clone())
}

fn rewritten_refs(b: &Block, ids: &HashMap<u32, u32>, level: usize) -> Option<Block> {
    let referenced = |object: &InlineObject| match object {
        InlineObject::NoteRef { id, .. } => ids.get(id).copied().filter(|next| next != id),
        _ => None,
    };
    match b {
        Block::Text(para) => {
            if !para.objects.iter().any(|o| referenced(o).is_some()) {
                return None;
            }
            let mut output = para.clone();
            for object in &mut output.objects {
                if let Some(next) = referenced(object)
                    && let InlineObject::NoteRef { id, .. } = object
                {
                    *id = next;
                }
            }
            Some(Block::Text(output))
        }
        Block::Grid(table) if level < skaf_docs_model::table::MAX_TABLE_DEPTH => {
            let mut output = None;
            for (row, values) in table.rows.iter().enumerate() {
                for (col, cell) in values.cells.iter().enumerate() {
                    for (index, child) in cell.blocks.iter().enumerate() {
                        if let Some(changed) = rewritten_refs(child, ids, level + 1) {
                            output.get_or_insert_with(|| table.clone()).rows[row].cells[col].blocks[index] = Arc::new(changed);
                        }
                    }
                }
            }
            output.map(Block::Grid)
        }
        Block::Grid(_) => None,
    }
}
