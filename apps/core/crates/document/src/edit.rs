//! Document range editing and clipboard transfer.
mod clipboard;
mod cost;
use cost::object_cost;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    Document,
    block::{Block, Blocks},
    error::{DocError, Result},
    para::{InlineObject, OBJ, Paragraph, Run},
    para_block,
    parts::{Part, PartKind},
    position::{Path, Pos},
    props::{CellProps, CharProps, ParaProps},
    table::{MAX_TABLE_DEPTH, Table},
    text_walk::text_of,
};

type RadioTranslation = BTreeMap<u32, u32>;
type RadioOrigins = BTreeMap<u32, (u64, u32)>;

/// Standalone copied content and the enclosed stories and images it refers to.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Fragment {
    pub blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<u32, Part>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", with = "crate::byte_store")]
    pub media: BTreeMap<String, Arc<Vec<u8>>>,
    /// Session document ID, if the fragment was copied from an open document.
    #[serde(skip)]
    pub source: Option<u64>,
    // The remaining fields manage local transfers and are never sent to
    // other applications through the clipboard.
    #[serde(skip)]
    radio_origins: RadioOrigins,
    #[serde(skip)]
    link_marks: BTreeMap<u32, Vec<u64>>,
    #[serde(skip)]
    link_in: BTreeMap<u32, (u32, Vec<u64>)>,
    #[serde(skip)]
    box_alloc: DeferredBoxAlloc,
}

impl Fragment {
    pub fn new(blocks: Vec<Block>, parts: BTreeMap<u32, Part>, media: BTreeMap<String, Arc<Vec<u8>>>) -> Self {
        Self { blocks, parts, media, ..Self::default() }
    }

    fn radio_forms(&self) -> BTreeSet<u32> {
        radio_form_ids(fragment_blocks(&self.blocks, &self.parts))
    }

    pub fn record_radio_origin(&mut self, document: u64) {
        self.radio_origins.clear();
        for_radio_form(fragment_blocks(&self.blocks, &self.parts), |number| {
            self.radio_origins.insert(number, (document, number));
        });
    }

    pub fn is_foreign_radio_copy(&self, document: u64) -> bool {
        self.radio_origins.values().any(|origin| origin.0 != document)
    }

    pub fn needs_radio_form_remap(&self, document_id: u64) -> bool {
        self.radio_origins.iter().any(|(&stored, &origin)| origin != (document_id, stored))
    }

    pub fn reserve_local_radio_forms(&self, document_id: u64, used: &mut BTreeSet<u32>) {
        for &(_, form) in self.radio_origins.values().filter(|origin| origin.0 == document_id) {
            used.insert(form);
        }
    }

    pub fn remap_pasted_radio_forms(&mut self, document_id: u64, mut used: BTreeSet<u32>) -> Result<()> {
        self.reserve_local_radio_forms(document_id, &mut used);
        for id in self.radio_forms() {
            if !self.radio_origins.contains_key(&id) {
                used.insert(id);
            }
        }
        let mapping = self
            .radio_origins
            .iter()
            .map(
                |(&source, &(document, number))| {
                    if document == document_id { Ok((source, number)) } else { Ok((source, allocate_radio_form_id(&mut used)?)) }
                },
            )
            .collect::<Result<BTreeMap<_, _>>>()?;
        self.apply_radio_form_mapping(&mapping);
        Ok(())
    }

    fn apply_radio_form_mapping(&mut self, mapping: &BTreeMap<u32, u32>) {
        if mapping.iter().all(|(old, new)| old == new) {
            return;
        }
        let mut map_block = |block: &mut Block| {
            each_para_mut(block, 0, &mut |paragraph| {
                let mut changed = false;
                for object in &mut paragraph.objects {
                    let InlineObject::ControlStart { control } = object else {
                        continue;
                    };
                    let Some(form) = control.radio.as_mut().map(|r| &mut r.group.form_id) else {
                        continue;
                    };
                    if let Some(&new) = mapping.get(form).filter(|&&id| id != *form) {
                        *form = new;
                        changed = true;
                    }
                }
                if changed {
                    paragraph.touch();
                }
            })
        };
        self.blocks.iter_mut().for_each(&mut map_block);
        for part in self.parts.values_mut() {
            part.blocks.iter_mut().map(Arc::make_mut).for_each(&mut map_block);
        }
    }

    fn text_box_ids(&self) -> Vec<u32> {
        let usable = |id: &u32| self.parts.get(id).is_some_and(|part| part.kind == PartKind::TextBox);
        let mut ordered = Vec::new();
        for block in &self.blocks {
            each_para(block, 0, &mut |p| ordered.extend(box_ids(p).filter(usable)));
        }
        if ordered.is_empty() {
            ordered.extend(self.parts.iter().filter_map(|(&id, part)| (part.kind == PartKind::TextBox).then_some(id)));
        }
        ordered
    }

    fn rendered(&self, render: fn(&Paragraph) -> String) -> String {
        fn without_mark(output: &mut String) {
            if output.ends_with('\n') {
                output.pop();
            }
        }
        let mut text = String::new();
        let mut cell_text = String::new();
        for block in &self.blocks {
            match block {
                Block::Text(p) => {
                    text.push_str(&render(p));
                    text.push('\n');
                }
                Block::Grid(table) => {
                    for row in &table.rows {
                        for (column, cell) in row.cells.iter().enumerate() {
                            if column > 0 {
                                text.push('\t');
                            }
                            cell_text.clear();
                            text_of(&cell.blocks, &mut cell_text, 1, render);
                            let mut lines = cell_text.trim_end_matches('\n').split('\n');
                            if let Some(first) = lines.next() {
                                text.push_str(first);
                            }
                            for line in lines {
                                text.push(' ');
                                text.push_str(line);
                            }
                        }
                        text.push('\n');
                    }
                }
            }
        }
        without_mark(&mut text);
        if self.parts.is_empty() || text.chars().any(|c| c != OBJ && !c.is_whitespace()) {
            return text;
        }
        let mut boxes = String::new();
        for id in self.text_box_ids() {
            if let Some(part) = self.parts.get(&id) {
                cell_text.clear();
                text_of(&part.blocks, &mut cell_text, 0, render);
                without_mark(&mut cell_text);
                if !cell_text.is_empty() {
                    if !boxes.is_empty() {
                        boxes.push('\n');
                    }
                    boxes.push_str(&cell_text);
                }
            }
        }
        if boxes.is_empty() { text } else { boxes }
    }

    pub fn plain_text(&self) -> String {
        self.rendered(Paragraph::plain_text)
    }

    pub fn clipboard_text(&self) -> String {
        self.rendered(Paragraph::shown_text)
    }

    pub fn to_document(&self) -> Document {
        // A detached fragment owns its top-level blocks. Child blocks and
        // embedded media continue to share their read-only handles.
        let mut document = Document::from_body(self.blocks.iter().cloned().map(Arc::new).collect());
        document.parts.clone_from(&self.parts);
        document.media.clone_from(&self.media);
        document
    }

    pub fn has_equation(&self) -> bool {
        self.blocks.iter().any(|b| {
            let mut equation = false;
            each_para(b, 0, &mut |p| equation |= p.objects.iter().any(|o| matches!(o, InlineObject::Equation { .. })));
            equation
        })
    }

    pub fn sole_equation(&self) -> Option<(&str, bool)> {
        let mut value = None;
        for paragraph in self.blocks.iter().map(Block::as_para) {
            let p = paragraph?;
            let mut visible = p.text.chars().filter(|ch| !ch.is_whitespace());
            if let Some(c) = visible.next() {
                if c != OBJ || visible.next().is_some() || value.is_some() {
                    return None;
                }
                let InlineObject::Equation { linear, display, .. } = p.objects.first()? else {
                    return None;
                };
                value = Some((linear.as_str(), *display));
            }
        }
        value
    }

    /// Add a cut from the Spike command and carry radio form identities across
    /// multiple pieces taken from the same document.
    pub fn append_spike_piece(&mut self, mut piece: Fragment, document_id: u64) -> Result<()> {
        let incoming = piece.radio_forms();
        if !incoming.is_empty() {
            let (translation, retained_origins) = self.spike_radio_mapping(document_id, incoming)?;
            piece.apply_radio_form_mapping(&translation);
            self.radio_origins = retained_origins;
        }
        self.append_piece(piece);
        Ok(())
    }

    fn spike_radio_mapping(&self, document_id: u64, forms: BTreeSet<u32>) -> Result<(RadioTranslation, RadioOrigins)> {
        // Resolve the entire incoming batch before changing either fragment.
        let mut owners: std::collections::HashMap<_, _> = self.radio_origins.iter().map(|(&form, &source)| (source, form)).collect();
        let mut used = self.radio_forms();
        let translation = forms
            .into_iter()
            .map(|form| {
                let source = (document_id, form);
                let local = if let Some(&saved) = owners.get(&source) {
                    saved
                } else {
                    let fresh = if used.insert(form) { form } else { allocate_radio_form_id(&mut used)? };
                    owners.insert(source, fresh);
                    fresh
                };
                Ok((form, local))
            })
            .collect::<Result<_>>()?;
        let mut origins: RadioOrigins = BTreeMap::new();
        for (source, local) in owners {
            // A stale alias can reuse a local form. Keep the greatest source
            // key in the same order used to resolve other origin collisions.
            origins.entry(local).and_modify(|previous| *previous = (*previous).max(source)).or_insert(source);
        }
        Ok((translation, origins))
    }

    pub fn append_piece(&mut self, mut incoming: Fragment) {
        if incoming.blocks.is_empty() || !incoming.prepare_story_ids(&self.parts) {
            return;
        }
        self.attach_piece_media(&mut incoming);
        self.parts.extend(incoming.parts);

        // A trailing blank is a separator only if it follows another block.
        let has_separator = |blocks: &[Block]| blocks.len() > 1 && blocks.last().and_then(Block::as_para).is_some_and(Paragraph::is_empty);
        let needs_break = !has_separator(&incoming.blocks);
        if has_separator(&self.blocks) {
            self.blocks.pop();
        }
        self.blocks.extend(incoming.blocks);
        if needs_break {
            let mut blank = Paragraph::new();
            if let Some(previous) = self.blocks.last().and_then(Block::as_para) {
                blank.props.clone_from(&previous.props);
            }
            self.blocks.push(Block::Text(blank));
        }
    }

    fn prepare_story_ids(&mut self, destination: &BTreeMap<u32, Part>) -> bool {
        if self.parts.is_empty() {
            return true;
        }
        let mut ids = AdoptionIds::new(destination.keys().copied(), 1);
        let mut moves = BTreeMap::new();
        for &source in self.parts.keys() {
            let Some(target) = ids.allocate() else { return false };
            if source != target {
                moves.insert(source, target);
            }
        }
        if moves.is_empty() {
            return true;
        }
        let relink = |block: &mut Block| {
            each_para_mut(block, 0, &mut |para| {
                if !box_ids(para).any(|key| moves.contains_key(&key)) {
                    return;
                }
                for address in para.objects.iter_mut().flat_map(InlineObject::text_box_slots) {
                    if let Some(&replacement) = address.and_then(|key| moves.get(&key)) {
                        *address = Some(replacement);
                    }
                }
                para.touch();
            });
        };
        self.blocks.iter_mut().for_each(relink);
        self.parts = std::mem::take(&mut self.parts)
            .into_iter()
            .map(|(key, mut part)| {
                for block in &mut part.blocks {
                    let mut edit = false;
                    each_para(block, 0, &mut |para| edit = edit || box_ids(para).any(|key| moves.contains_key(&key)));
                    if edit {
                        relink(Arc::make_mut(block));
                    }
                }
                (moves.get(&key).copied().unwrap_or(key), part)
            })
            .collect();
        true
    }

    fn attach_piece_media(&mut self, piece: &mut Fragment) {
        let mut remap = BTreeMap::new();
        let mut index = self.media.len() + 1;
        for (name, data) in std::mem::take(&mut piece.media) {
            match self.media.get(&name) {
                None => {
                    self.media.insert(name, data);
                }
                Some(current) if Arc::ptr_eq(current, &data) || current.as_ref() == data.as_ref() => {}
                Some(_) => {
                    let extension = media_extension(&name);
                    let key = loop {
                        let candidate = format!("image{index}.{extension}");
                        index += 1;
                        if !self.media.contains_key(&candidate) {
                            break candidate;
                        }
                    };
                    self.media.insert(key.clone(), data);
                    remap.insert(name, key);
                }
            }
        }
        remap_media_in(&mut piece.blocks, &mut piece.parts, &remap);
    }

    pub fn from_text(text: &str) -> Self {
        let blocks = text.split('\n').map(|s| Block::Text(Paragraph::with_text(s.trim_end_matches('\r'), CharProps::default()))).collect();
        Self { blocks, ..Self::default() }
    }
}

fn deeper_than_walk(block: &Block, depth: usize) -> bool {
    let Some(table) = block.as_table() else {
        return false;
    };
    let remaining = crate::PARA_WALK_DEPTH.saturating_sub(depth);
    if remaining == 0 {
        return table_cells(table).next().is_some();
    }
    let mut found = false;
    visit_table(table, |node, d| {
        found = d >= remaining && node.as_table().is_some_and(|t| table_cells(t).next().is_some());
        !found
    });
    found
}

fn shared_container(a: &Path, b: &Path) -> usize {
    a.parent().as_chunks::<3>().0.iter().zip(b.parent().as_chunks::<3>().0).take_while(|(left, right)| left == right).count() * 3
}

fn containing_block(path: &Path, len: usize) -> Option<Path> {
    path.0.get(..=len).map(|parts| Path(parts.to_vec()))
}

fn retained_offsets<'a>(markers: &'a BTreeMap<Path, Vec<usize>>, path: &Path) -> &'a [usize] {
    markers.get(path).map(Vec::as_slice).unwrap_or_default()
}

fn table_cells(table: &Table) -> impl DoubleEndedIterator<Item = &crate::Cell> {
    table.rows.iter().flat_map(|row| &row.cells)
}

fn cell_blocks(table: &Table) -> impl DoubleEndedIterator<Item = &Block> {
    table_cells(table).flat_map(|cell| cell.blocks.iter().map(Arc::as_ref))
}

fn visit_table(table: &Table, mut inspect: impl FnMut(&Block, usize) -> bool) {
    let mut levels = vec![cell_blocks(table)];
    while let Some(level) = levels.last_mut() {
        let Some(block) = level.next() else {
            levels.pop();
            continue;
        };
        if !inspect(block, levels.len()) {
            return;
        }
        if let Some(inner) = block.as_table() {
            levels.push(cell_blocks(inner));
        }
    }
}

fn table_height(table: &Table) -> usize {
    let mut depth = 1;
    visit_table(table, |block, level| {
        if block.as_table().is_some() {
            depth = depth.max(level + 1);
        }
        true
    });
    depth
}

fn too_tall(table: &Table, limit: usize) -> bool {
    if limit == 0 {
        return true;
    }
    let mut found = false;
    visit_table(table, |node, depth| {
        found = depth >= limit && node.as_table().is_some();
        !found
    });
    found
}

fn fit_tables(block: Block, room: usize, output: &mut Vec<Block>) {
    let Block::Grid(mut table) = block else {
        output.push(block);
        return;
    };
    if room == 0 {
        visit_table(&table, |node, _| {
            if let Some(p) = node.as_para() {
                output.push(Block::Text(p.clone()));
            }
            true
        });
        return;
    }
    if too_tall(&table, room) {
        for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
            let mut replacement = Vec::new();
            for arc in std::mem::take(&mut cell.blocks) {
                if arc.as_table().is_none_or(|inner| !too_tall(inner, room - 1)) {
                    cell.blocks.push(arc);
                } else {
                    replacement.clear();
                    fit_tables(Arc::unwrap_or_clone(arc), room - 1, &mut replacement);
                    cell.blocks.extend(replacement.drain(..).map(Arc::new));
                }
            }
        }
    }
    output.push(Block::Grid(table));
}

// A paste can duplicate a story for many shapes. Bound recursion, part
// creation, and the amount of data that each paste copies.
const MAX_BOX_DEPTH: usize = 8;
const MAX_PASTED_BOXES: usize = 4096;
const MAX_PASTED_BOX_BYTES: usize = 32 << 20;

#[derive(Debug, Default)]
struct BoxAllocFailures(Option<(usize, DocError)>);

impl BoxAllocFailures {
    fn record(&mut self, err: DocError) {
        match &mut self.0 {
            Some((count, _)) => *count = count.saturating_add(1),
            slot @ None => *slot = Some((1, err)),
        }
    }

    fn warn(&self) {
        let Some((count, reason)) = &self.0 else { return };
        let wording = if *count == 1 { "text box is" } else { "text boxes are" };
        log::warn!("adopt_text_box: {count} {wording} left empty; cannot add a part: {reason}");
    }
}

#[derive(Debug, Default, Clone)]
struct DeferredBoxAlloc(Option<Arc<FailureReport>>);

#[derive(Debug)]
struct FailureReport {
    pending: std::sync::Mutex<BoxAllocFailures>,
}

impl Drop for FailureReport {
    fn drop(&mut self) {
        let pending = self.pending.get_mut().unwrap_or_else(|error| error.into_inner());
        pending.warn();
    }
}

impl DeferredBoxAlloc {
    fn new(failures: BoxAllocFailures) -> Self {
        let report = failures.0.is_some().then(|| Arc::new(FailureReport { pending: failures.into() }));
        Self(report)
    }

    fn take(&self) -> BoxAllocFailures {
        self.0.as_ref().map_or_else(BoxAllocFailures::default, |report| {
            let mut pending = report.pending.lock().unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut *pending)
        })
    }
}

impl PartialEq for DeferredBoxAlloc {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Default)]
struct BoxBudget {
    bytes: usize,
    stories: usize,
    active: Vec<u32>,
    costs: BTreeMap<u32, usize>,
    skipped: usize,
    alloc: BoxAllocFailures,
    local: bool,
    links: Option<KeptLinks>,
}

impl BoxBudget {
    fn new() -> Self {
        Self { bytes: MAX_PASTED_BOX_BYTES, stories: MAX_PASTED_BOXES, local: true, ..Default::default() }
    }

    fn permits(&mut self, source: u32, depth: usize) -> bool {
        if depth >= MAX_BOX_DEPTH || self.active.contains(&source) {
            return false;
        }
        if self.stories != 0 {
            return true;
        }
        self.skipped = self.skipped.saturating_add(1);
        false
    }

    fn spend(&mut self, id: u32, blocks: &Blocks) -> Option<()> {
        let remaining = self.bytes;
        // Estimate only data that will be copied. Once a story no longer fits
        // it can never fit a later, smaller budget in this paste.
        let required = self.costs.entry(id).or_insert_with(|| {
            let mut charge = std::mem::size_of_val(blocks.as_slice());
            for candidate in blocks {
                if charge > remaining {
                    break;
                }
                if contains_boxes(candidate) {
                    charge = charge.saturating_add(block_cost(candidate));
                }
            }
            charge
        });
        if remaining < *required {
            self.skipped = self.skipped.saturating_add(1);
            return None;
        }
        self.stories = self.stories.checked_sub(1)?;
        self.bytes = remaining - *required;
        Some(())
    }

    fn report(&self, label: Option<&'static str>) {
        if self.skipped != 0 {
            let count = self.skipped;
            if let Some(label) = label {
                log::warn!(
                    "{label}: {count} text boxes are left empty; their stories are past what one paste copies ({MAX_PASTED_BOXES} stories, {MAX_PASTED_BOX_BYTES} bytes)"
                );
            } else {
                log::warn!(
                    "{count} text boxes are left empty; their stories are past what one copy brings ({MAX_PASTED_BOXES} stories, {MAX_PASTED_BOX_BYTES} bytes)"
                );
            }
        }
        self.alloc.warn();
    }
}

#[derive(Default)]
struct Keep {
    placement: BoxLink,
    moved: bool,
}

#[derive(Default)]
enum BoxLink {
    #[default]
    Unlinked,
    Existing(u32),
    Copied(u32),
}

// Link eligibility is checked against the destination as it was before the
// paste, while edges between new stories are installed after part allocation.
struct KeptLinks {
    shown: BTreeSet<u32>,
    taken: BTreeSet<u32>,
    source_stamps: BTreeMap<u32, Vec<u64>>,
    external: BTreeMap<u32, (u32, Vec<u64>)>,
    destination: Option<u32>,
    known_source: bool,
    copies: BTreeMap<u32, (u32, bool)>,
    deferred: Vec<(u32, u32)>,
    reserved: BTreeSet<u32>,
}

impl KeptLinks {
    fn new(doc: &Document, fragment: &Fragment, into: crate::StoryRef, same_doc: bool) -> Self {
        let shown = doc.accepted_text_boxes();
        let taken = shown.iter().filter_map(|id| doc.parts.get(id).and_then(|part| part.body.next)).collect();
        Self {
            shown,
            taken,
            source_stamps: fragment.link_marks.clone(),
            external: fragment.link_in.clone(),
            destination: if let crate::StoryRef(Some(id)) = into { Some(id) } else { None },
            known_source: same_doc,
            copies: BTreeMap::new(),
            deferred: Vec::new(),
            reserved: BTreeSet::new(),
        }
    }

    fn moved(&self, doc: &Document, old: u32, carried: bool) -> bool {
        let mark = carried.then(|| self.source_stamps.get(&old)).flatten();
        let same = mark.is_some_and(|stamps| matches_stamps(doc, old, stamps));
        let original_present = self.shown.contains(&old) && (mark.is_none() || same);
        !original_present && (self.known_source || same)
    }

    fn keep(&mut self, doc: &Document, old: u32, next: Option<u32>, parts: &BTreeMap<u32, Part>) -> Keep {
        let carried = parts.contains_key(&old);
        let moved = self.moved(doc, old, carried);
        let mut choice = Keep { moved, ..Keep::default() };
        let Some(target) = next.filter(|id| moved && old != *id) else {
            return choice;
        };
        if !self.known_source && !doc.parts.get(&old).is_some_and(|p| p.body.next == Some(target)) {
            return choice;
        }
        if parts.contains_key(&target) && self.moved(doc, target, true) {
            if self.reserved.insert(target) {
                choice.placement = BoxLink::Copied(target);
            }
            return choice;
        }
        let unchanged = !carried
            || match self.source_stamps.get(&target) {
                Some(stamps) => matches_stamps(doc, target, stamps),
                None => doc.story(crate::StoryRef::part(target)).is_none(),
            };
        if unchanged
            && self.shown.contains(&target)
            && !self.taken.contains(&target)
            && !self.destination.is_some_and(|into| reaches(doc, target, into))
            && doc.story_is_empty(crate::StoryRef::part(target))
        {
            self.taken.insert(target);
            choice.placement = BoxLink::Existing(target);
        }
        choice
    }

    fn made(&mut self, old: u32, fresh: u32, decision: Keep) {
        // Only the first copy claims incoming references. Each new story
        // still needs its own outgoing edge once the destinations exist.
        let Keep { placement, moved } = decision;
        if let std::collections::btree_map::Entry::Vacant(slot) = self.copies.entry(old) {
            slot.insert((fresh, moved));
        }
        if let BoxLink::Copied(next) = placement {
            self.deferred.push((fresh, next));
        }
    }

    fn finish(self, doc: &mut Document) {
        for (from, old) in &self.deferred {
            if let Some(&(to, _)) = self.copies.get(old)
                && !reaches(doc, to, *from)
                && let Some(part) = doc.parts.get_mut(from)
            {
                part.body.next = Some(to);
            }
        }
        if self.external.is_empty() {
            return;
        }
        let still_anchored = doc.shown_text_boxes();
        let mut inbound = BTreeMap::<u32, BTreeSet<u32>>::new();
        if self.destination.is_some() {
            for (&id, part) in &doc.parts {
                if let Some(next) = part.body.next {
                    inbound.entry(next).or_default().insert(id);
                }
            }
        }
        for (&old, (from, stamps)) in &self.external {
            let Some(&(new, true)) = self.copies.get(&old) else {
                continue;
            };
            let Some(part) = doc.parts.get(from) else {
                continue;
            };
            let previous = part.body.next;
            if let Some(next) = previous
                && (next != old || still_anchored.contains(&old) || self.source_stamps.get(&old).is_none_or(|mark| !matches_stamps(doc, old, mark)))
            {
                continue;
            }
            if !self.shown.contains(from) || !matches_stamps(doc, *from, stamps) {
                continue;
            }
            if reaches(doc, new, *from) || self.destination.is_some_and(|target| surrounds(doc, &inbound, *from, target)) {
                continue;
            }
            if let Some(part) = doc.parts.get_mut(from) {
                part.body.next = Some(new);
                if self.destination.is_some() {
                    if let Some(old) = previous.and_then(|id| inbound.get_mut(&id)) {
                        old.remove(from);
                    }
                    inbound.entry(new).or_default().insert(*from);
                }
            }
        }
    }
}

fn forward_chain(doc: &Document, first: u32) -> impl Iterator<Item = u32> + '_ {
    let mut seen = HashSet::new();
    let mut next = Some(first);
    std::iter::from_fn(move || {
        let id = next.filter(|id| seen.insert(*id))?;
        next = doc.parts.get(&id).and_then(|part| part.body.next);
        Some(id)
    })
}

fn reaches(doc: &Document, first: u32, target: u32) -> bool {
    forward_chain(doc, first).any(|id| id == target)
}

fn surrounds(doc: &Document, inbound: &BTreeMap<u32, BTreeSet<u32>>, id: u32, target: u32) -> bool {
    let mut visited = HashSet::new();
    for step in forward_chain(doc, id) {
        if step == target {
            return true;
        }
        visited.insert(step);
    }
    let mut at = id;
    while let Some(before) = inbound.get(&at).and_then(|ids| ids.iter().copied().find(|id| !visited.contains(id))) {
        if before == target {
            return true;
        }
        visited.insert(before);
        at = before;
    }
    false
}

fn link_mark(doc: &Document, id: u32) -> Option<Vec<u64>> {
    Some(top_level_revisions(doc, id)?.collect())
}

fn matches_stamps(doc: &Document, id: u32, expected: &[u64]) -> bool {
    top_level_revisions(doc, id).is_some_and(|current| current.eq(expected.iter().copied()))
}

fn top_level_revisions(doc: &Document, id: u32) -> Option<impl Iterator<Item = u64> + '_> {
    let part = doc.parts.get(&id)?;
    Some(part.blocks.iter().filter_map(|block| block.as_para()).map(|paragraph| paragraph.rev))
}

fn contains_boxes(block: &Block) -> bool {
    let mut found = false;
    each_para(block, 0, &mut |para| {
        if !found && box_ids(para).next().is_some() {
            found = true;
        }
    });
    found
}

fn block_cost(block: &Block) -> usize {
    let mut cost = size_of::<Block>();
    each_para(block, 0, &mut |p| {
        let handles = p.runs.len().saturating_mul(size_of::<Run>()).saturating_add(p.objects.len().saturating_mul(size_of::<InlineObject>()));
        let fixed = [handles, p.text.len(), serialized_len(&p.props), serialized_len(&p.mark), p.section.as_ref().map_or(0, serialized_len)];
        let formats = p.runs.iter().filter(|r| !r.props.is_empty()).map(|r| serialized_len(&r.props));
        let embedded = p.objects.iter().map(object_cost);
        cost = fixed.into_iter().chain(formats).chain(embedded).fold(cost, usize::saturating_add);
    });
    cost
}

fn serialized_len<T: Serialize>(value: &T) -> usize {
    #[derive(Default)]
    struct Counter {
        bytes: usize,
    }
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.bytes = self.bytes.saturating_add(bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Counter::default();
    // Charge every byte emitted, including output from an incomplete serialization.
    let mut serializer = serde_json::Serializer::new(&mut writer);
    let _ = value.serialize(&mut serializer);
    writer.bytes
}

/// Radio form identities can appear in several snapshots of the same
/// document. Visit each shared root block once.
pub fn document_radio_form_ids<'a>(documents: impl Iterator<Item = &'a Document>) -> BTreeSet<u32> {
    let mut addresses = HashSet::new();
    let blocks = documents.flat_map(|doc| {
        doc.body.iter().chain(doc.parts.values().flat_map(|part| part.blocks.iter())).chain(doc.glossary.iter().flat_map(|entry| entry.blocks.iter()))
    });
    radio_form_ids(blocks.filter_map(|block| addresses.insert(Arc::as_ptr(block)).then_some(block.as_ref())))
}

fn allocate_radio_form_id(used: &mut BTreeSet<u32>) -> Result<u32> {
    match crate::free_id(used.last().copied(), used.iter().copied(), 1) {
        Some(id) => {
            used.insert(id);
            Ok(id)
        }
        None => Err(DocError::Invalid("All radio form identifiers are in use".into())),
    }
}

fn fragment_blocks<'a>(body: &'a [Block], parts: &'a BTreeMap<u32, Part>) -> impl Iterator<Item = &'a Block> {
    body.iter().chain(parts.values().flat_map(|part| &part.blocks).map(Arc::as_ref))
}

fn radio_form_ids<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    for_radio_form(blocks, |number| {
        ids.insert(number);
    });
    ids
}

fn for_radio_form<'a>(blocks: impl IntoIterator<Item = &'a Block>, mut found: impl FnMut(u32)) {
    for block in blocks {
        each_para(block, 0, &mut |paragraph| {
            for object in &paragraph.objects {
                if let InlineObject::ControlStart { control } = object
                    && let Some(radio) = control.radio_state()
                {
                    found(radio.group.form_id);
                }
            }
        });
    }
}

pub(crate) use crate::walk::{each_para, each_para_mut};

fn style_names(p: &Paragraph) -> impl Iterator<Item = &str> {
    [p.props.style.as_deref(), p.mark.style.as_deref()].into_iter().flatten().chain(p.runs.iter().filter_map(|run| run.props.style.as_deref()))
}

fn uses_style(block: &Block, id: &str, depth: usize) -> bool {
    if let Some(p) = block.as_para() {
        return style_names(p).any(|s| s == id);
    }
    depth < 16 && block.as_table().is_some_and(|t| cell_blocks(t).any(|b| uses_style(b, id, depth + 1)))
}

fn restyle_block(block: &mut Block, from: &str, to: &Option<String>, depth: usize) -> usize {
    match block {
        Block::Text(p) => {
            let mut changed = false;
            for field in [&mut p.props.style, &mut p.mark.style].into_iter().chain(p.runs.iter_mut().map(|r| &mut r.props.style)) {
                if field.as_deref() == Some(from) {
                    field.clone_from(to);
                    changed = true;
                }
            }
            if changed {
                p.normalize();
                p.touch();
            }
            usize::from(changed)
        }
        Block::Grid(table) if depth < 16 => table
            .rows
            .iter_mut()
            .flat_map(|r| &mut r.cells)
            .flat_map(|c| &mut c.blocks)
            .filter(|b| uses_style(b, from, depth + 1))
            .map(|b| restyle_block(Arc::make_mut(b), from, to, depth + 1))
            .sum(),
        _ => 0,
    }
}

#[derive(Clone, Copy)]
struct Revisions {
    start: u32,
    len: u32,
}
impl Revisions {
    fn id(self, source: u32) -> Option<u32> {
        if source >= self.len { None } else { self.start.checked_add(source) }
    }

    fn change<T>(self, slot: &mut Option<Box<crate::props::PropChange<T>>>, update: impl FnOnce(&mut T)) {
        if let Some(item) = slot.as_mut()
            && let Some(id) = self.id(item.edit.revision)
        {
            item.edit.revision = id;
            update(&mut item.edit.previous);
        } else {
            *slot = None;
        }
    }

    fn cell(self, mut cell: &mut CellProps) {
        loop {
            if let Some(merge) = cell.merge_change {
                cell.merge_change = self.id(merge.rev).map(|rev| merge.with_revision(rev));
            }
            self.change(&mut cell.fmt_change, |_| {});
            let Some(prior) = cell.fmt_change.as_deref_mut() else {
                break;
            };
            cell = &mut prior.edit.previous;
        }
    }

    fn number(self, item: &mut ParaProps) {
        item.num_change = item.num_change.take().and_then(|mut prior| {
            prior.edit.revision = self.id(prior.edit.revision)?;
            Some(prior)
        });
    }
}

// Maps document-local identifiers after the corresponding destination
// records are allocated. The same maps apply to live and tracked arguments.
struct Relink<'a> {
    media: &'a BTreeMap<String, String>,
    nums: &'a BTreeMap<u32, u32>,
    notes: &'a BTreeMap<u32, u32>,
    comments: &'a BTreeMap<u32, u32>,
    boxes: &'a BTreeMap<u32, Part>,
    styles: &'a BTreeMap<String, String>,
    default_style: Option<&'a str>,
    permission_floor: u32,
    revisions: Revisions,
}

impl Relink<'_> {
    fn block(&self, block: &mut Block) {
        let mut unvisited = vec![block];
        while let Some(block) = unvisited.pop() {
            match block {
                Block::Text(p) => self.paragraph(p),
                Block::Grid(table) => {
                    remap_style(&mut table.props.style, self.styles);
                    self.revisions.change(&mut table.props.fmt_change, |prior| remap_style(&mut prior.style, self.styles));
                    for row in &mut table.rows {
                        self.revisions.change(&mut row.props.fmt_change, |_| {});
                        for cell in &mut row.cells {
                            self.revisions.cell(&mut cell.props);
                            unvisited.extend(cell.blocks.iter_mut().map(Arc::make_mut));
                        }
                    }
                }
            }
        }
    }

    fn block_format(&self, format: &mut ParaProps) {
        remap_list(&mut format.numbering, self.nums);
        if format.style.is_none() {
            format.style = self.default_style.map(str::to_owned);
        } else {
            remap_style(&mut format.style, self.styles);
        }
    }

    fn paragraph(&self, p: &mut Paragraph) {
        self.block_format(&mut p.props);
        self.revisions.change(&mut p.props.fmt_change, |old| self.block_format(old));
        self.revisions.number(&mut p.props);
        for item in std::iter::once(&mut p.mark).chain(p.runs.iter_mut().map(|run| &mut run.props)) {
            remap_style(&mut item.style, self.styles);
            item.ins = item.ins.and_then(|r| self.revisions.id(r));
            item.del = item.del.and_then(|r| self.revisions.id(r));
            self.revisions.change(&mut item.fmt_change, |prior| remap_style(&mut prior.style, self.styles));
        }
        if let Some(section) = p.section.as_deref_mut() {
            self.revisions.change(&mut section.fmt_change, |_| {});
        }
        for object in &mut p.objects {
            self.inline(object);
        }
        p.touch();
    }

    fn inline(&self, root: &mut InlineObject) {
        visit_objects_mut(root, |object| {
            patch_picture(object, self.media);
            match object {
                InlineObject::NoteRef { id, .. } => *id = self.notes.get(id).copied().unwrap_or(u32::MAX),
                InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } => *id = self.comments.get(id).copied().unwrap_or(u32::MAX),
                InlineObject::PermStart { id, .. } | InlineObject::PermEnd { id } => *id = id.saturating_add(self.permission_floor),
                _ => {}
            }
            for slot in object.text_box_slots() {
                if slot.is_some_and(|id| !self.boxes.contains_key(&id)) {
                    *slot = None;
                }
            }
        });
    }
}

fn perm_end<'a>(blocks: impl Iterator<Item = &'a Arc<Block>>) -> u32 {
    let mut next = 0;
    for block in blocks {
        each_para(block, 0, &mut |paragraph| {
            let boundaries = paragraph.objects.iter().filter_map(|object| match object {
                InlineObject::PermStart { id, .. } | InlineObject::PermEnd { id } => Some(*id),
                _ => None,
            });
            if let Some(last) = boundaries.max() {
                next = next.max(last.saturating_add(1));
            }
        });
    }
    next
}

fn box_ids(p: &Paragraph) -> impl Iterator<Item = u32> + '_ {
    p.objects.iter().flat_map(|object| object.text_boxes())
}

fn patch_picture(object: &mut InlineObject, media: &BTreeMap<String, String>) {
    match object {
        InlineObject::Image { media: key, .. } => {
            if let Some(fresh) = media.get(key).filter(|&fresh| fresh != key) {
                key.clone_from(fresh);
            }
        }
        InlineObject::Graphic { graphic, .. } => {
            use crate::graphic::GraphicItem;
            let changed =
                graphic.items.iter().any(|item| matches!(item,GraphicItem::Image{media:key,..} if media.get(key).is_some_and(|fresh|fresh!=key)));
            if changed {
                for item in &mut Arc::make_mut(graphic).items {
                    if let GraphicItem::Image { media: key, .. } = item
                        && let Some(fresh) = media.get(key)
                    {
                        key.clone_from(fresh);
                    }
                }
            }
        }
        _ => {}
    }
}

fn visit_objects_mut(root: &mut InlineObject, mut apply: impl FnMut(&mut InlineObject)) {
    fn walk(node: &mut InlineObject, depth: usize, f: &mut impl FnMut(&mut InlineObject)) {
        f(node);
        if depth < MAX_BOX_DEPTH
            && let InlineObject::Group { children, .. } = node
        {
            for child in children {
                walk(&mut child.obj, depth + 1, f);
            }
        }
    }
    walk(root, 0, &mut apply);
}

fn remap_media_in(blocks: &mut [Block], stories: &mut BTreeMap<u32, Part>, map: &BTreeMap<String, String>) {
    if map.is_empty() {
        return;
    }
    let mut rewrite = |block: &mut Block| {
        each_para_mut(block, 0, &mut |paragraph| {
            for drawing in &mut paragraph.objects {
                visit_objects_mut(drawing, |object| patch_picture(object, map));
            }
        })
    };
    blocks.iter_mut().for_each(&mut rewrite);
    for part in stories.values_mut() {
        part.blocks.iter_mut().map(Arc::make_mut).for_each(&mut rewrite);
    }
}

fn edge_para_in_block(block: &Block, prefix: &mut Vec<u32>, depth: usize, last: bool) -> Option<Path> {
    if depth > crate::PARA_WALK_DEPTH {
        return None;
    }
    let Some(table) = block.as_table() else {
        return Some(Path(prefix.clone()));
    };
    fn pick<T>(slice: &[T], reverse: bool) -> impl Iterator<Item = (usize, &T)> {
        choose(slice.iter().enumerate(), reverse)
    }
    fn choose<I: DoubleEndedIterator>(iter: I, reverse: bool) -> impl Iterator<Item = I::Item> {
        enum Either<A: DoubleEndedIterator> {
            Forward(A),
            Backward(std::iter::Rev<A>),
        }
        impl<A: DoubleEndedIterator> Iterator for Either<A> {
            type Item = A::Item;
            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::Forward(a) => a.next(),
                    Self::Backward(a) => a.next(),
                }
            }
        }
        if reverse { Either::Backward(iter.rev()) } else { Either::Forward(iter) }
    }
    let base = prefix.len();
    let mut found = None;
    'rows: for (r, row) in pick(&table.rows, last) {
        for (c, cell) in pick(&row.cells, last) {
            for (i, child) in pick(&cell.blocks, last) {
                prefix.extend([r as u32, c as u32, i as u32]);
                found = edge_para_in_block(child, prefix, depth + 1, last);
                prefix.truncate(base);
                if found.is_some() {
                    break 'rows;
                }
            }
        }
    }
    found
}

fn trim_para(source: &Paragraph, from: usize, to: usize, clear_section: bool) -> Paragraph {
    let mut output = source.clone();
    for (start, end) in [(to, source.len()), (0, from)] {
        let len = output.len();
        let _ = output.delete(start.min(len), end.min(len));
    }
    if clear_section {
        output.section.take();
    }
    output
}

#[derive(Clone, Copy)]
struct Selected<'a> {
    start: &'a Pos,
    end: &'a Pos,
}

impl<'a> Selected<'a> {
    fn sorted(a: &'a Pos, b: &'a Pos) -> Self {
        if a <= b { Self { start: a, end: b } } else { Self { start: b, end: a } }
    }

    fn lengths(self, doc: &Document) -> Result<(usize, usize)> {
        let length_at = |point: &Pos| {
            let p = doc.para_at(point).ok_or_else(|| DocError::BadPath(point.path.to_string()))?;
            if p.clamp(point.off) != point.off { Err(DocError::BadOffset(point.off)) } else { Ok(p.len()) }
        };
        Ok((length_at(self.start)?, length_at(self.end)?))
    }

    fn offsets(self, path: &[u32], len: usize) -> (usize, usize) {
        let start = if self.start.path.0 == path { self.start.off } else { 0 };
        let end = if self.end.path.0 == path { self.end.off } else { len };
        (start, end)
    }
}

fn copy_surviving_markers(source: &Paragraph, offsets: &[usize], target: &mut Paragraph) -> Result<()> {
    let mut offsets = offsets.iter().peekable();
    let mut formats = source.run_ranges().peekable();
    for (at, object) in source.objects_with_offsets() {
        while offsets.peek().is_some_and(|&&o| o < at) {
            offsets.next();
        }
        if offsets.next_if(|&&o| o == at).is_none() {
            continue;
        }
        while formats.peek().is_some_and(|(range, _)| range.end <= at) {
            formats.next();
        }
        let format = formats.peek().filter(|(range, _)| range.contains(&at)).map_or(&source.mark, |(_, p)| p);
        target.insert_object(target.len(), object.clone(), format)?;
    }
    Ok(())
}

fn ensure_paragraph_tail(blocks: &mut Blocks) {
    if !blocks.last().is_some_and(|block| block.as_para().is_some()) {
        blocks.push(para_block(Paragraph::new()));
    }
}

impl Document {
    /// Convert the requested note kinds in one pass. The references keep
    /// their part IDs, so bookmarks and other stored positions remain valid.
    pub fn convert_notes(&mut self, foot: bool, end: bool) -> usize {
        let selected: HashSet<_> = self
            .parts
            .iter()
            .filter_map(|(&id, part)| match part.kind {
                PartKind::Footnote if foot => Some(id),
                PartKind::Endnote if end => Some(id),
                _ => None,
            })
            .collect();
        self.convert_note_parts(&selected)
    }

    /// Convert only the given note, retaining its part ID and references.
    pub fn convert_note(&mut self, id: u32) -> bool {
        if !self.parts.get(&id).is_some_and(|part| matches!(part.kind, PartKind::Footnote | PartKind::Endnote)) {
            return false;
        }
        self.convert_note_parts(&HashSet::from([id])) == 1
    }

    fn convert_note_parts(&mut self, selected: &HashSet<u32>) -> usize {
        if selected.is_empty() {
            return 0;
        }
        patch_note_blocks(&mut self.body, selected, false);
        for (&id, part) in &mut self.parts {
            let self_note = selected.contains(&id);
            if self_note {
                part.kind = if part.kind == PartKind::Footnote { PartKind::Endnote } else { PartKind::Footnote };
            }
            patch_note_blocks(&mut part.blocks, selected, self_note);
        }
        selected.len()
    }

    pub fn restyle(&mut self, from: &str, to: Option<String>) -> usize {
        self.body
            .iter_mut()
            .chain(self.parts.values_mut().flat_map(|part| part.blocks.iter_mut()))
            .fold(0, |sum, block| if uses_style(block, from, 0) { sum + restyle_block(Arc::make_mut(block), from, &to, 0) } else { sum })
    }

    /// Insert ordinary text. A newline becomes a line break within the paragraph.
    pub fn insert_text(&mut self, at: &Pos, text: &str, format: &CharProps) -> Result<Pos> {
        let written = self.para_mut(at.story, &at.path)?.insert_text(at.off, text, format)?;
        Ok(Pos::new(at.story, at.path.clone(), at.off.saturating_add(written)))
    }

    pub fn insert_object(&mut self, at: &Pos, object: InlineObject, format: &CharProps) -> Result<Pos> {
        self.para_mut(at.story, &at.path)?.insert_object(at.off, object, format)?;
        Ok(Pos::new(at.story, at.path.clone(), at.off.saturating_add(OBJ.len_utf8())))
    }

    pub fn split_paragraph(&mut self, at: &Pos) -> Result<Pos> {
        let mut next = self.para_mut(at.story, &at.path)?.split_off(at.off)?;
        if at.off != 0 {
            clear_drop_cap(&mut next.props);
        }
        let container = self.container_mut(at.story, &at.path)?;
        let index = (at.path.last() + 1).min(container.len());
        container.insert(index, para_block(next));
        Ok(Pos::new(at.story, at.path.with_last(index), 0))
    }

    pub fn insert_block(&mut self, story: crate::StoryRef, path: &Path, block: Block) -> Result<()> {
        if block.as_table().is_some_and(|t| table_height(t) > MAX_TABLE_DEPTH.saturating_sub(path.depth())) {
            return Err(DocError::Invalid(format!("Table nesting exceeds the limit of {MAX_TABLE_DEPTH} levels")));
        }
        let container = self.container_mut(story, path)?;
        let index = path.last();
        if index > container.len() {
            return Err(DocError::BadPath(path.to_string()));
        }
        container.insert(index, Arc::new(block));
        Ok(())
    }

    pub fn remove_block(&mut self, story: crate::StoryRef, path: &Path) -> Result<Block> {
        let list = self.container_mut(story, path)?;
        let index = path.last();
        if list.get(index).is_none() {
            return Err(DocError::BadPath(path.to_string()));
        }
        let previous = list.remove(index);
        ensure_paragraph_tail(list);
        Ok(Arc::unwrap_or_clone(previous))
    }

    /// Paragraph paths reached by an inclusive selection in a single story.
    pub fn paths_between(&self, a: &Pos, b: &Pos) -> Vec<Path> {
        let mut paths = Vec::new();
        let _: Option<()> = self.find_paragraph_between(a, b, |route, _| {
            paths.push(Path(route.into()));
            None
        });
        paths
    }

    /// Visit paragraphs in document order, including both selection endpoints.
    /// Returning a value stops traversal without collecting the remaining paths.
    pub fn find_paragraph_between<'doc, T>(&'doc self, a: &Pos, b: &Pos, mut visit: impl FnMut(&[u32], &'doc Paragraph) -> Option<T>) -> Option<T> {
        let Selected { start, end } = Selected::sorted(a, b);
        if start.story != end.story {
            return None;
        }
        let blocks = self.story(start.story)?;
        crate::text_walk::find_between(blocks, &mut Vec::new(), 0, (&start.path.0, &end.path.0), &mut visit)
    }

    /// Delete selected content after validating both endpoints.
    pub fn delete_range(&mut self, a: &Pos, b: &Pos) -> Result<Pos> {
        let selected = Selected::sorted(a, b);
        let Selected { start, end } = selected;
        if start == end {
            return Ok(start.clone());
        }
        if start.story != end.story {
            return Err(DocError::Invalid("range spans stories".into()));
        }
        let (_, last_length) = selected.lengths(self)?;
        let mut markers = BTreeMap::<Path, Vec<usize>>::new();
        for (path, offset) in self.kept_control_markers(start, end) {
            markers.entry(path).or_default().push(offset);
        }
        for offsets in markers.values_mut() {
            offsets.sort_unstable();
            offsets.dedup();
        }
        if start.path == end.path {
            self.para_mut(start.story, &start.path)?.delete_except(start.off, end.off, retained_offsets(&markers, &start.path))?;
            Ok(start.clone())
        } else if start.path.parent() == end.path.parent() {
            self.join_paragraphs(start, end, &markers)?;
            Ok(start.clone())
        } else {
            self.delete_across_cells(start.clone(), end, end.off == last_length, &markers)
        }
    }

    fn join_paragraphs(&mut self, start: &Pos, end: &Pos, markers: &BTreeMap<Path, Vec<usize>>) -> Result<()> {
        let pick = |p: &Pos| self.para_at(p).cloned().ok_or_else(|| DocError::BadPath(p.path.to_string()));
        let mut joined = pick(start)?;
        let mut suffix = pick(end)?;
        if joined.is_empty() {
            joined.props.clone_from(&suffix.props);
            joined.mark.clone_from(&suffix.mark);
        }
        let len = joined.len();
        joined.delete_except(start.off, len, retained_offsets(markers, &start.path))?;
        suffix.delete_except(0, end.off, retained_offsets(markers, &end.path))?;
        use std::ops::Bound::Excluded;
        for (path, offsets) in markers.range((Excluded(&start.path), Excluded(&end.path))) {
            if let Some(p) = self.para(start.story, path) {
                copy_surviving_markers(p, offsets, &mut joined)?;
            }
        }
        let first = start.path.last();
        let last = end.path.last();
        let old_section = joined.section.take();
        joined.append(suffix);
        let affects_sections = start.story == crate::StoryRef::Body && start.path.depth() == 0;
        let mut lost = Vec::new();
        let container = self.container_mut(start.story, &start.path)?;
        if affects_sections {
            lost.extend(container[first + 1..last].iter().rev().filter_map(|block| block.as_para()?.section.clone()));
            lost.extend(old_section);
        }
        container.splice(first..=last, [para_block(joined)]);
        if !lost.is_empty() {
            let destination = self.section_mut(first);
            for section in lost {
                destination.absorb(&section);
            }
        }
        Ok(())
    }

    fn delete_across_cells(&mut self, start: Pos, end: &Pos, end_at_mark: bool, markers: &BTreeMap<Path, Vec<usize>>) -> Result<Pos> {
        let selected = Selected { start: &start, end };
        let parent = shared_container(&start.path, &end.path);
        let left = containing_block(&start.path, parent);
        let right = containing_block(&end.path, parent);
        let remove_left = start.off == 0 && self.reaches_table_boundary(&start, left.as_ref(), false);
        let remove_right = end_at_mark && self.reaches_table_boundary(end, right.as_ref(), true);
        let story = start.story;

        // Keep original paths addressable until the paragraphs have been
        // trimmed. Only fully selected tables at this level are compacted.
        for path in self.paths_between(&start, end).into_iter().rev() {
            let p = self.para_mut(story, &path)?;
            let (from, to) = selected.offsets(&path.0, p.len());
            p.delete_except(from, to, retained_offsets(markers, &path))?;
        }

        let Some((left, right)) = left.zip(right).filter(|(l, r)| l.last() < r.last()) else {
            return Ok(start);
        };
        let first = left.last() + usize::from(!remove_left);
        let after = right.last() + usize::from(remove_right);
        let list = self.container_mut(story, &left)?;
        let initial = list.len();
        let mut scanned = 0;
        list.retain(|block| {
            let drop = first <= scanned && scanned < after && block.as_table().is_some();
            scanned += 1;
            !drop
        });
        let removed = initial - list.len();
        if removed == 0 {
            return Ok(start);
        }
        ensure_paragraph_tail(list);
        let collapsed = if remove_left { Pos::new(story, left, 0) } else { start };
        let next = Pos::new(story, right.with_last(after - removed), 0);
        if self.para_at(&collapsed).is_none() {
            return Ok(self.clamp(&collapsed));
        }
        if collapsed.path.parent() == next.path.parent() && collapsed.path <= next.path && self.para_at(&next).is_some() {
            self.delete_range(&collapsed, &next)
        } else {
            Ok(collapsed)
        }
    }

    fn reaches_table_boundary(&self, position: &Pos, table: Option<&Path>, last: bool) -> bool {
        let Some(address) = table else { return false };
        let Some(block @ Block::Grid(_)) = self.block(position.story, address) else { return false };
        if deeper_than_walk(block, address.depth()) {
            return false;
        }
        let mut prefix = address.0.clone();
        edge_para_in_block(block, &mut prefix, address.depth(), last).as_ref() == Some(&position.path)
    }

    pub fn format_range(&mut self, a: &Pos, b: &Pos, change: &dyn Fn(&mut CharProps)) -> Result<()> {
        let selected = Selected::sorted(a, b);
        let paths = self.paths_between(a, b);
        for endpoint in [selected.start, selected.end] {
            if paths.binary_search(&endpoint.path).is_ok() && self.para_at(endpoint).is_some_and(|p| !p.text.is_char_boundary(endpoint.off)) {
                return Err(DocError::BadOffset(endpoint.off));
            }
        }
        let story = selected.start.story;
        for path in paths {
            let target = self.para_mut(story, &path)?;
            let (start, end) = selected.offsets(&path.0, target.len());
            target.format(start, end, change)?;
            if start == 0 && end == target.len() {
                // Paragraph marks never carry links. Remove the Hyperlink
                // style only when it would have been restored to the mark.
                let style = target.mark.style.clone();
                change(&mut target.mark);
                if target.mark.link.take().is_some() {
                    target.mark.style = style.filter(|name| name != "Hyperlink");
                }
                target.touch();
            }
        }
        Ok(())
    }

    pub fn para_paths_in(&self, a: &Pos, b: &Pos) -> Vec<Path> {
        let end = Selected::sorted(a, b).end;
        let mut selection = Vec::new();
        let _: Option<()> = self.find_paragraph_between(a, b, |path, _| {
            // An ending caret at the next paragraph's beginning does not
            // include that last paragraph unless it is the only one.
            if selection.is_empty() || end.off != 0 || end.path.0 != path {
                selection.push(Path(path.into()));
            }
            None
        });
        selection
    }

    pub fn format_paragraphs(&mut self, a: &Pos, b: &Pos, change: &dyn Fn(&mut ParaProps)) -> Result<()> {
        let selected = self.para_paths_in(a, b);
        selected.iter().try_for_each(|address| {
            self.para_mut(a.story, address).map(|para| {
                change(&mut para.props);
                para.touch();
            })
        })
    }

    pub fn adopt(&mut self, source: Document) -> Fragment {
        self.adopt_with(source, false)
    }

    pub fn adopt_with(&mut self, source: Document, keep_styles: bool) -> Fragment {
        self.adopt_with_allocator(source, keep_styles, &mut new_text_box)
    }

    fn adopt_with_allocator<F>(&mut self, source: Document, keep_styles: bool, allocate: &mut F) -> Fragment
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        let (mut fragment, allocated) = self.prepare_adoption(source, keep_styles, &mut 0, allocate);
        fragment.box_alloc = DeferredBoxAlloc::new(allocated);
        fragment
    }

    /// Stage the annotations and account for their text boxes before the
    /// caller installs the imported body.
    fn prepare_adoption<F>(&mut self, source: Document, keep_styles: bool, permission: &mut u32, allocate: &mut F) -> (Fragment, BoxAllocFailures)
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        let mut budget = BoxBudget::new();
        let fragment = self.adopt_in_with(source, keep_styles, permission, &mut budget, allocate);
        (fragment, budget.alloc)
    }

    fn adopt_in_with<F>(
        &mut self,
        mut source: Document,
        keep_styles: bool,
        next_permission: &mut u32,
        budget: &mut BoxBudget,
        allocate: &mut F,
    ) -> Fragment
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        let names = if keep_styles {
            if source.styles.get("Normal").is_none() {
                Arc::make_mut(&mut source.styles).upsert(crate::styles::Style { id: "Normal".into(), name: "Normal".into(), ..Default::default() });
            }
            new_style_names(&self.styles, &source.styles)
        } else {
            BTreeMap::new()
        };
        let default_style = keep_styles.then(|| names.get("Normal").map_or("Normal", String::as_str));
        let mut pictures = BTreeMap::new();
        for (key, bytes) in std::mem::take(&mut source.media) {
            let extension = media_extension(&key);
            let installed = self.add_media(Arc::unwrap_or_clone(bytes), extension);
            pictures.insert(key, installed);
        }
        let lists = copy_numbering(Arc::make_mut(&mut self.numbering), &source.numbering, &names);
        let rev = Revisions {
            start: u32::try_from(self.revisions.len()).unwrap_or(u32::MAX),
            len: u32::try_from(source.revisions.len()).unwrap_or(u32::MAX),
        };
        copy_styles(self, &source, &names, &lists, rev, keep_styles);
        self.revisions.append(&mut source.revisions);

        let (notes, comments) = self.reserve_annotations(&source);
        let permission_floor = perm_end(story_blocks(self)).max(*next_permission);
        *next_permission = permission_floor.saturating_add(perm_end(story_blocks(&source)));
        let original_boxes = source.parts.iter().filter(|(_, part)| part.kind == PartKind::TextBox).map(|(&id, part)| (id, part.clone())).collect();
        let remap = Relink {
            media: &pictures,
            nums: &lists,
            notes: &notes,
            comments: &comments,
            boxes: &original_boxes,
            styles: &names,
            default_style,
            permission_floor,
            revisions: rev,
        };
        let mut boxes = original_boxes.clone();
        for part in boxes.values_mut() {
            for block in &mut part.blocks {
                remap.block(Arc::make_mut(block));
            }
        }
        for (&old, &new) in &notes {
            let Some(note) = source.parts.remove(&old) else {
                continue;
            };
            let mut content = self.rebased_story(note.blocks, &remap);
            self.adopt_text_boxes_with(&mut content, &boxes, 0, budget, allocate);
            if let Some(part) = self.parts.get_mut(&new) {
                part.blocks = content.into_iter().map(Arc::new).collect();
            }
        }
        for (old, mut comment) in source.comments {
            let Some((&new_id, &story)) = comments.get(&old).zip(remap.notes.get(&comment.part)) else {
                continue;
            };
            comment.part = story;
            comment.parent = comment.parent.and_then(|parent| comments.get(&parent).copied());
            comment.durable_id = None;
            self.comments.insert(new_id, comment);
        }
        let body = self.rebased_story(source.body, &remap);
        Fragment::new(body, boxes, self.media.clone())
    }

    fn rebased_story(&self, body: Blocks, remap: &Relink<'_>) -> Vec<Block> {
        body.into_iter()
            .map(|block| {
                let mut owned = Arc::unwrap_or_clone(block);
                remap.block(&mut owned);
                owned
            })
            .collect()
    }

    fn reserve_annotations(&mut self, source: &Document) -> (BTreeMap<u32, u32>, BTreeMap<u32, u32>) {
        let mut stories = BTreeMap::new();
        let mut comments = BTreeMap::new();
        for (&id, part) in source.parts.iter().filter(|(_, part)| matches!(part.kind, PartKind::Footnote | PartKind::Endnote)) {
            if let Ok(fresh) = self.try_add_part(part.kind, Vec::new()) {
                stories.insert(id, fresh);
            }
        }
        let mut ids = AdoptionIds::new(self.comments.keys().copied(), 0);
        for (&id, comment) in &source.comments {
            if !source.parts.get(&comment.part).is_some_and(|part| part.kind == PartKind::Comment) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(target) = stories.entry(comment.part) {
                let Ok(fresh_story) = self.try_add_part(PartKind::Comment, Vec::new()) else {
                    continue;
                };
                target.insert(fresh_story);
            }
            if let Some(fresh_comment) = ids.allocate() {
                comments.insert(id, fresh_comment);
            }
        }
        (stories, comments)
    }

    pub fn adopt_blocks(&mut self, source: Document, keep_styles: bool, next_permission: &mut u32) -> Vec<Block> {
        self.adopt_blocks_with(source, keep_styles, next_permission, &mut new_text_box)
    }

    fn adopt_blocks_with<F>(&mut self, source: Document, keep_styles: bool, next_permission: &mut u32, allocate: &mut F) -> Vec<Block>
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        let (Fragment { mut blocks, parts, .. }, alloc) = self.prepare_adoption(source, keep_styles, next_permission, allocate);
        let mut body = BoxBudget { alloc, ..BoxBudget::new() };
        self.adopt_text_boxes_with(&mut blocks, &parts, 0, &mut body, allocate);
        body.alloc.warn();
        blocks
    }

    fn text_box_parts(&self, blocks: &[Block]) -> BTreeMap<u32, Part> {
        fn enqueue<'a>(root: impl IntoIterator<Item = &'a Block>, seen: &mut HashSet<u32>, queue: &mut Vec<u32>) {
            for block in root {
                each_para(block, 0, &mut |p| queue.extend(box_ids(p).filter(|id| seen.insert(*id))));
            }
        }
        let mut seen = HashSet::new();
        let mut queue = Vec::new();
        enqueue(blocks, &mut seen, &mut queue);
        let mut reached = BTreeMap::new();
        while let Some(id) = queue.pop() {
            if let Some(p) = self.parts.get(&id).filter(|p| p.kind == PartKind::TextBox) {
                enqueue(p.blocks.iter().map(Arc::as_ref), &mut seen, &mut queue);
                reached.insert(id, p.clone());
            }
        }
        reached
    }

    pub fn media_of_blocks(&self, blocks: &[Block]) -> BTreeMap<String, Arc<Vec<u8>>> {
        self.media_for_fragment(blocks, &self.text_box_parts(blocks))
    }

    fn media_for_fragment<'a>(&self, blocks: &'a [Block], references: &'a BTreeMap<u32, Part>) -> BTreeMap<String, Arc<Vec<u8>>> {
        fn scan<'a>(root: &'a InlineObject, output: &mut BTreeSet<&'a str>, depth: usize) {
            match root {
                InlineObject::Image { media, .. } => {
                    output.insert(media);
                }
                InlineObject::Graphic { graphic, .. } => {
                    output.extend(graphic.items.iter().filter_map(|item| match item {
                        crate::graphic::GraphicItem::Image { media, .. } => Some(media.as_str()),
                        _ => None,
                    }));
                }
                InlineObject::Group { children, .. } if depth < MAX_BOX_DEPTH => {
                    for child in children {
                        scan(&child.obj, output, depth + 1);
                    }
                }
                _ => {}
            }
        }
        let mut keys = BTreeSet::new();
        let box_blocks = references.values().flat_map(|p| p.blocks.iter().map(Arc::as_ref));
        for block in blocks.iter().chain(box_blocks) {
            each_para(block, 0, &mut |p| {
                for object in &p.objects {
                    scan(object, &mut keys, 0);
                }
            });
        }
        keys.into_iter()
            .filter_map(|key| {
                let bytes = self.media.get(key)?;
                Some((key.to_owned(), Arc::clone(bytes)))
            })
            .collect()
    }

    fn copy_para_range(&self, start: &Pos, end: &Pos) -> Vec<Block> {
        let range = Selected::sorted(start, end);
        let mut blocks = Vec::new();
        let _: Option<()> = self.find_paragraph_between(start, end, |path, paragraph| {
            let (from, to) = range.offsets(path, paragraph.len());
            let partial_tail = path == range.end.path.0 && to < paragraph.len();
            blocks.push(Block::Text(trim_para(paragraph, from, to, partial_tail)));
            None
        });
        blocks
    }

    fn copy_blocks(&self, a: &Pos, b: &Pos) -> Vec<Block> {
        let Selected { start, end } = Selected::sorted(a, b);
        let story = start.story;
        if story != end.story {
            return Vec::new();
        }

        if start.path.parent() == end.path.parent() {
            let Some(items) = self.container(story, &start.path) else {
                return Vec::new();
            };
            return items
                .iter()
                .enumerate()
                .take(end.path.last().saturating_add(1))
                .skip(start.path.last())
                .map(|(index, block)| {
                    if let Some(p) = block.as_para() {
                        let from = if index == start.path.last() { start.off } else { 0 };
                        let last = index == end.path.last();
                        let to = if last { end.off } else { p.len() };
                        Block::Text(trim_para(p, from, to, last && to < p.len()))
                    } else {
                        block.as_ref().clone()
                    }
                })
                .collect();
        }

        if let Some(table) = self.whole_table(start, end).and_then(|path| self.block(story, &path)) {
            return vec![table.clone()];
        }

        let level = shared_container(&start.path, &end.path);
        let Some(left) = containing_block(&start.path, level) else { return self.copy_para_range(start, end) };
        let Some(right) = containing_block(&end.path, level) else { return self.copy_para_range(start, end) };
        if left.last() >= right.last() {
            return self.copy_para_range(start, end);
        }
        let Some(items) = self.container(story, &left) else { return self.copy_para_range(start, end) };
        let mut copied = Vec::new();
        for (index, block) in items.iter().enumerate().take(right.last().saturating_add(1)).skip(left.last()) {
            let side = if index == left.last() {
                Some((start, &left, false))
            } else if index == right.last() {
                Some((end, &right, true))
            } else {
                None
            };
            let Some((endpoint, address, closing)) = side else {
                copied.push(block.as_ref().clone());
                continue;
            };
            let at_boundary = if closing { self.para_at(endpoint).is_some_and(|p| endpoint.off == p.len()) } else { endpoint.off == 0 };
            if endpoint.path.0.len() == level + 1 {
                if at_boundary {
                    copied.push(block.as_ref().clone());
                } else if let Some(p) = block.as_para() {
                    let (from, to) = if closing { (0, endpoint.off) } else { (endpoint.off, p.len()) };
                    copied.push(Block::Text(trim_para(p, from, to, closing && to < p.len())));
                }
                continue;
            }
            if block.as_table().is_none() {
                continue;
            }
            let edge = |last| edge_para_in_block(block, &mut address.0.clone(), address.depth(), last);
            let complete = at_boundary && !deeper_than_walk(block, address.depth()) && edge(closing).as_ref() == Some(&endpoint.path);
            if complete {
                copied.push(block.as_ref().clone());
            } else if let Some(path) = edge(!closing) {
                let off = if closing { 0 } else { self.para(story, &path).map_or(0, Paragraph::len) };
                let opposite = Pos::new(story, path, off);
                copied.extend(self.copy_para_range(endpoint, &opposite));
            }
        }
        copied
    }

    fn adopt_text_boxes_with<F>(&mut self, blocks: &mut [Block], sources: &BTreeMap<u32, Part>, depth: usize, budget: &mut BoxBudget, create: &mut F)
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        for block in blocks {
            if !contains_boxes(block) {
                continue;
            }
            each_para_mut(block, 0, &mut |p| {
                let mut assigned = false;
                for address in p.objects.iter_mut().flat_map(InlineObject::text_box_slots) {
                    if let Some(old) = *address {
                        *address = self.adopt_text_box(old, sources, depth, budget, create);
                        assigned = true;
                    }
                }
                if assigned {
                    p.touch();
                }
            });
        }
    }

    fn adopt_text_box<F>(&mut self, old: u32, sources: &BTreeMap<u32, Part>, depth: usize, budget: &mut BoxBudget, create: &mut F) -> Option<u32>
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        if !budget.permits(old, depth) {
            return None;
        }
        let story = sources.get(&old).or_else(|| self.parts.get(&old).filter(|part| budget.local && part.kind == PartKind::TextBox))?;
        budget.spend(old, &story.blocks)?;
        let mut blocks = story.blocks.clone();
        let decision = budget.links.as_mut().map(|links| links.keep(self, old, story.body.next, sources));
        let next = match decision.as_ref().map(|keep| &keep.placement) {
            Some(BoxLink::Existing(id)) => Some(*id),
            _ => None,
        };
        let placement = crate::TextBody { next, ..story.body };
        budget.active.push(old);
        for block in &mut blocks {
            if contains_boxes(block) {
                self.adopt_text_boxes_with(std::slice::from_mut(Arc::make_mut(block)), sources, depth + 1, budget, create);
            }
        }
        budget.active.pop();
        let fresh = match create(self, blocks) {
            Ok(id) => id,
            Err(error) => {
                budget.alloc.record(error);
                return None;
            }
        };
        if let Some(part) = self.parts.get_mut(&fresh) {
            part.body = placement;
        }
        if let Some((links, keep)) = budget.links.as_mut().zip(decision) {
            links.made(old, fresh, keep);
        }
        Some(fresh)
    }

    /// Install the lists referenced by the imported paragraphs. When an
    /// existing instance is reused, each source list claims it at most once.
    pub fn adopt_lists(&mut self, source: &crate::numbering::Numbering, blocks: &mut [Arc<Block>]) {
        let mut referenced = BTreeSet::new();
        let mut interested = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            let mut has_numbering = false;
            each_para(block, 0, &mut |p| {
                // Keep snapshots of numbering changes in the imported style.
                let old = p.props.fmt_change.as_ref().and_then(|tracked| tracked.edit.previous.numbering);
                for entry in p.props.numbering.into_iter().chain(old) {
                    if entry.num() != 0 {
                        referenced.insert(entry.num());
                    }
                }
                has_numbering |= p.props.fmt_change.is_some() || p.props.numbering.is_some_and(|r| r.num() != 0);
            });
            if has_numbering {
                interested.push(index);
            }
        }
        if referenced.is_empty() {
            return;
        }
        let plans = match_lists(source, &self.numbering, referenced);
        if plans.mapping.iter().any(|(a, b)| a != b) {
            for index in interested {
                each_para_mut(Arc::make_mut(&mut blocks[index]), 0, &mut |paragraph| {
                    let patch = |slot: &mut Option<crate::props::NumRef>| {
                        if let Some(current) = slot.as_mut()
                            && let Some(&target) = plans.mapping.get(&current.num())
                        {
                            current.set_definition(target);
                        }
                    };
                    patch(&mut paragraph.props.numbering);
                    if let Some(revision) = paragraph.props.fmt_change.as_mut() {
                        patch(&mut revision.edit.previous.numbering);
                    }
                    paragraph.touch();
                });
            }
        }
        if !plans.definitions.is_empty() || !plans.instances.is_empty() {
            let destination = Arc::make_mut(&mut self.numbering);
            destination.abstracts.extend(plans.definitions);
            destination.nums.extend(plans.instances);
        }
    }

    fn adopt_media(&mut self, media: &BTreeMap<String, Arc<Vec<u8>>>) -> BTreeMap<String, String> {
        let mut alternate = BTreeMap::new();
        for (key, bytes) in media {
            match self.media.get(key) {
                None => {
                    self.media.insert(key.clone(), Arc::clone(bytes));
                }
                Some(current) if Arc::ptr_eq(current, bytes) || current.as_ref() == bytes.as_ref() => {}
                Some(_) => {
                    let replacement = self.add_media(bytes.as_ref().clone(), media_extension(key));
                    alternate.insert(key.clone(), replacement);
                }
            }
        }
        alternate
    }

    fn remap_fragment_media<'a>(&mut self, fragment: &'a Fragment, blocks: &mut [Block]) -> std::borrow::Cow<'a, BTreeMap<u32, Part>> {
        let replacements = self.adopt_media(&fragment.media);
        if replacements.is_empty() {
            return std::borrow::Cow::Borrowed(&fragment.parts);
        }
        let mut copy = fragment.parts.clone();
        remap_media_in(blocks, &mut copy, &replacements);
        std::borrow::Cow::Owned(copy)
    }

    pub fn adopt_fragment(&mut self, fragment: &Fragment) -> Vec<Block> {
        self.adopt_fragment_with(fragment, &mut new_text_box)
    }

    fn adopt_fragment_with<F>(&mut self, fragment: &Fragment, allocate: &mut F) -> Vec<Block>
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        let mut blocks = fragment.blocks.clone();
        let stories = self.remap_fragment_media(fragment, &mut blocks);
        let mut budget = BoxBudget { alloc: fragment.box_alloc.take(), local: false, ..BoxBudget::new() };
        self.adopt_text_boxes_with(&mut blocks, &stories, 0, &mut budget, allocate);
        budget.report(None);
        blocks
    }

    /// Insert copied content. Links can follow a moved text box when its
    /// source story still matches the original content stamps.
    pub fn insert_fragment(&mut self, at: &Pos, fragment: &Fragment) -> Result<Pos> {
        self.insert_fragment_inner(at, fragment, false, &mut new_text_box)
    }

    /// Paste into the known source document, allowing a cut text box to
    /// reconnect after its unreferenced story has already been removed.
    pub fn insert_fragment_linked(&mut self, at: &Pos, fragment: &Fragment) -> Result<Pos> {
        self.insert_fragment_inner(at, fragment, true, &mut new_text_box)
    }

    fn insert_fragment_inner<F>(&mut self, at: &Pos, fragment: &Fragment, same_doc: bool, allocate: &mut F) -> Result<Pos>
    where
        F: FnMut(&mut Self, Blocks) -> Result<u32>,
    {
        let room = MAX_TABLE_DEPTH.saturating_sub(at.path.depth());
        let mut blocks = Vec::with_capacity(fragment.blocks.len());
        for block in &fragment.blocks {
            fit_tables(block.clone(), room, &mut blocks);
        }
        if blocks.is_empty() {
            fragment.box_alloc.take().warn();
            return Ok(at.clone());
        }

        // Validate the insertion before adding media, parts, or links.
        let mut before = self.para_at(at).cloned().ok_or_else(|| DocError::BadPath(at.path.to_string()))?;
        let empty = before.is_empty();
        let mut after = before.split_off(at.off)?;
        let style = table_style_para(self, at);
        let shading = self.styles.resolve_para_in(&before.props, style.as_ref()).shading;
        let stories = self.remap_fragment_media(fragment, &mut blocks);
        let links = (!fragment.link_in.is_empty()
            || stories.values().chain(self.parts.values()).any(|p| p.kind == PartKind::TextBox && p.body.next.is_some()))
        .then(|| KeptLinks::new(self, fragment, at.story, same_doc));
        let mut budget = BoxBudget { alloc: fragment.box_alloc.take(), links, ..BoxBudget::new() };
        self.adopt_text_boxes_with(&mut blocks, &stories, 0, &mut budget, allocate);
        if let Some(links) = budget.links.take() {
            links.finish(self);
        }
        budget.report(Some("paste"));

        let location = at.path.last();
        if blocks.len() == 1 && matches!(blocks.first(), Some(Block::Text(_))) {
            let Some(Block::Text(mut body)) = blocks.pop() else {
                return Ok(at.clone());
            };
            let end = at.off + body.len();
            let pasted_shading = self.styles.resolve_para(&body.props).shading;
            body.section = None;
            before.append(body);
            before.append(after);
            if empty && shading.is_none() {
                before.props.shading = pasted_shading;
            }
            self.container_mut(at.story, &at.path)?[location] = para_block(before);
            return Ok(Pos::new(at.story, at.path.clone(), end));
        }

        if at.off != 0 {
            clear_drop_cap(&mut after.props);
        }
        let mut staged: Blocks = Vec::with_capacity(blocks.len() + 2);
        let mut incoming = blocks.into_iter();
        if let Some(first) = incoming.next() {
            match first {
                Block::Text(mut body) => {
                    let mut initial = if before.props.is_empty() { body.props.clone() } else { before.props.clone() };
                    initial.shading = match shading {
                        Some(color) if before.props.is_empty() && initial.style.is_some() => Some(color),
                        Some(_) => before.props.shading,
                        None if empty && !before.props.is_empty() && initial.shading.is_none() => self.styles.resolve_para(&body.props).shading,
                        _ => initial.shading,
                    };
                    body.section = None;
                    before.append(body);
                    before.props = initial;
                    staged.push(para_block(before));
                }
                table => {
                    staged.push(para_block(before));
                    staged.push(Arc::new(table));
                }
            }
        }

        let tail = incoming.next_back();
        staged.extend(incoming.map(Arc::new));
        let mut end = 0;
        if let Some(tail) = tail {
            match tail {
                Block::Text(mut body) => {
                    end = body.len();
                    body.section = after.section.take();
                    body.append(after);
                    after = body;
                }
                table => staged.push(Arc::new(table)),
            }
        }
        let last = at.path.with_last(location + staged.len());
        staged.push(para_block(after));
        self.container_mut(at.story, &at.path)?.splice(location..=location, staged);
        Ok(Pos::new(at.story, last, end))
    }

    pub fn set_story(&mut self, address: crate::StoryRef, replacement: Blocks) -> Result<()> {
        let story = self.story_mut(address)?;
        if replacement.is_empty() {
            story.clear();
            story.push(para_block(Paragraph::new()));
        } else {
            *story = replacement;
        }
        Ok(())
    }
}

/// Reserve fresh IDs in order, including when the input contains the maximum value.
struct AdoptionIds {
    used: BTreeSet<u32>,
    next: u32,
    minimum: u32,
}

impl AdoptionIds {
    fn new(existing: impl Iterator<Item = u32>, minimum: u32) -> Self {
        let used: BTreeSet<_> = existing.collect();
        let next = used.last().map_or(minimum, |last| last.checked_add(1).unwrap_or(minimum).max(minimum));
        Self { used, next, minimum }
    }

    fn allocate(&mut self) -> Option<u32> {
        let id = self.next;
        let free =
            if self.used.contains(&id) { crate::parts::free_id(self.used.last().copied(), self.used.iter().copied(), self.minimum)? } else { id };
        self.used.insert(free);
        self.next = free.checked_add(1).unwrap_or(self.minimum);
        Some(free)
    }
}

fn remap_style(id: &mut Option<String>, styles: &BTreeMap<String, String>) {
    if let Some(renamed) = id.as_ref().and_then(|id| styles.get(id)) {
        *id = Some(renamed.clone());
    }
}

fn remap_list(reference: &mut Option<crate::props::NumRef>, lists: &BTreeMap<u32, u32>) {
    if let Some(reference) = reference.as_mut().filter(|reference| reference.num() != 0) {
        reference.set_definition(lists.get(&reference.num()).copied().unwrap_or(0));
    }
}

/// Install source definitions under fresh IDs and rewrite the style links inside their levels.
fn copy_numbering(
    output: &mut crate::numbering::Numbering,
    input: &crate::numbering::Numbering,
    styles: &BTreeMap<String, String>,
) -> BTreeMap<u32, u32> {
    let mut abstract_ids = AdoptionIds::new(output.abstracts.iter().map(|definition| definition.id), 0);
    let mut instance_ids = AdoptionIds::new(output.nums.iter().map(|instance| instance.id), 1);
    let mut definitions = BTreeMap::new();
    let mut instances = BTreeMap::new();
    use std::collections::btree_map::Entry::Vacant;
    for definition in &input.abstracts {
        if let Vacant(entry) = definitions.entry(definition.id)
            && let Some(id) = abstract_ids.allocate()
        {
            entry.insert(id);
            let mut copy = definition.clone();
            copy.id = id;
            for level in &mut copy.levels {
                remap_style(&mut level.style, styles);
            }
            output.abstracts.push(copy);
        }
    }
    for instance in &input.nums {
        let Some(&definition) = definitions.get(&instance.abstract_id) else { continue };
        if let Vacant(entry) = instances.entry(instance.id)
            && let Some(id) = instance_ids.allocate()
        {
            entry.insert(id);
            let mut copy = instance.clone();
            copy.id = id;
            copy.abstract_id = definition;
            for (_, level) in &mut copy.level_overrides {
                remap_style(&mut level.style, styles);
            }
            output.nums.push(copy);
        }
    }
    instances
}

fn new_style_names(destination: &crate::styles::StyleSheet, source: &crate::styles::StyleSheet) -> BTreeMap<String, String> {
    let present: HashSet<&str> = destination.styles.iter().map(|style| style.id.as_str()).collect();
    let mut reserved: HashSet<String> = source.styles.iter().chain(&destination.styles).map(|style| style.id.clone()).collect();
    let mut replacements = BTreeMap::new();
    for style in &source.styles {
        if !present.contains(style.id.as_str()) || replacements.contains_key(&style.id) {
            continue;
        }
        // At most `reserved.len()` suffixed candidates can be occupied.
        for suffix in 1..=reserved.len().saturating_add(1) {
            let candidate = format!("{}{suffix}", style.id);
            if reserved.insert(candidate.clone()) {
                replacements.insert(style.id.clone(), candidate);
                break;
            }
        }
    }
    replacements
}

fn patch_note_blocks(blocks: &mut Blocks, changed: &HashSet<u32>, inside_note: bool) {
    let refers = |p: &Paragraph| p.objects.iter().any(|o| matches!(o,InlineObject::NoteRef{id,..} if changed.contains(id)));
    for block in blocks {
        let mut affected = inside_note;
        if !affected {
            each_para(block, 0, &mut |p| affected |= refers(p));
        }
        if !affected {
            continue;
        }
        each_para_mut(Arc::make_mut(block), 0, &mut |p| {
            if !inside_note && !refers(p) {
                return;
            }
            let mut positions = p.text.match_indices(OBJ).map(|(offset, _)| offset);
            let mut moved = Vec::new();
            for object in &mut p.objects {
                let at = positions.next();
                if let InlineObject::NoteRef { id, kind, .. } = object
                    && changed.contains(id)
                {
                    use crate::para::NoteKind::*;
                    *kind = match kind {
                        Footnote => Endnote,
                        Endnote => Footnote,
                    };
                    moved.extend(at);
                }
            }
            if inside_note {
                flip_note_style(&mut p.props.style);
                flip_note_style(&mut p.mark.style);
            }
            let mut markers = moved.into_iter().peekable();
            let mut line = 0usize;
            for run in &mut p.runs {
                crate::work::steps(1);
                let after = line.saturating_add(run.len);
                while markers.next_if(|&at| at < line).is_some() {
                    crate::work::steps(1);
                }
                if markers.peek().is_some_and(|&at| at < after) {
                    flip_note_style(&mut run.props.style);
                }
                line = after;
            }
            p.touch();
        });
    }
}

fn flip_note_style(style: &mut Option<String>) {
    for (foot, end) in [("FootnoteText", "EndnoteText"), ("FootnoteReference", "EndnoteReference")] {
        match style.as_deref() {
            Some(current) if current == foot => {
                *style = Some(end.into());
                break;
            }
            Some(current) if current == end => {
                *style = Some(foot.into());
                break;
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct ListPlan {
    mapping: BTreeMap<u32, u32>,
    definitions: Vec<crate::numbering::AbstractNum>,
    instances: Vec<crate::numbering::Num>,
}

fn same_definition(a: &crate::numbering::AbstractNum, b: &crate::numbering::AbstractNum) -> bool {
    a.levels == b.levels && a.name == b.name && a.nsid == b.nsid && a.tmpl == b.tmpl && a.multi_level_type == b.multi_level_type
}

fn definition_key(a: Option<&crate::numbering::AbstractNum>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut state = std::hash::DefaultHasher::new();
    if let Some(a) = a {
        (a.levels.len(), &a.name, &a.nsid, &a.tmpl, &a.multi_level_type).hash(&mut state);
        for level in &a.levels {
            (&level.text, level.start).hash(&mut state);
        }
    }
    state.finish()
}

fn list_key(item: &crate::numbering::Num, definition: Option<&crate::numbering::AbstractNum>) -> (u64, u64) {
    use std::hash::{Hash, Hasher};
    let mut state = std::hash::DefaultHasher::new();
    item.start_overrides.hash(&mut state);
    for (index, level) in &item.level_overrides {
        (index, &level.text, level.start).hash(&mut state);
    }
    (definition_key(definition), state.finish())
}

fn list_books(numbering: &crate::numbering::Numbering) -> (BTreeMap<u32, &crate::numbering::Num>, BTreeMap<u32, &crate::numbering::AbstractNum>) {
    let mut instances = BTreeMap::new();
    let mut definitions = BTreeMap::new();
    for definition in &numbering.abstracts {
        definitions.entry(definition.id).or_insert(definition);
    }
    for instance in &numbering.nums {
        instances.entry(instance.id).or_insert(instance);
    }
    (instances, definitions)
}

fn match_lists(source: &crate::numbering::Numbering, destination: &crate::numbering::Numbering, used: BTreeSet<u32>) -> ListPlan {
    let (inputs, input_defs) = list_books(source);
    let (outputs, output_defs) = list_books(destination);
    let mut plan = ListPlan::default();
    let mut groups = BTreeMap::<_, BTreeSet<u32>>::new();
    for (&id, &instance) in &outputs {
        let def = output_defs.get(&instance.abstract_id).copied();
        groups.entry(list_key(instance, def)).or_default().insert(id);
    }
    let equal = |a: &crate::numbering::Num, b: &crate::numbering::Num| {
        a.start_overrides == b.start_overrides
            && a.level_overrides == b.level_overrides
            && match (input_defs.get(&a.abstract_id), output_defs.get(&b.abstract_id)) {
                (Some(left), Some(right)) => same_definition(left, right),
                (None, None) => true,
                _ => false,
            }
    };

    // Direct IDs get priority before any remaining equivalents are claimed.
    let mut pending = Vec::new();
    for id in used {
        let Some(&item) = inputs.get(&id) else {
            plan.mapping.insert(id, 0);
            continue;
        };
        let def = input_defs.get(&item.abstract_id).copied();
        let key = list_key(item, def);
        if outputs.get(&id).is_some_and(|same| equal(item, same)) {
            plan.mapping.insert(id, id);
            if let Some(members) = groups.get_mut(&key) {
                members.remove(&id);
            }
        } else {
            pending.push((id, item, def, key));
        }
    }

    let mut instance_ids = AdoptionIds::new(outputs.keys().copied(), 1);
    let mut abstract_ids = AdoptionIds::new(output_defs.keys().copied(), 0);
    let mut copied = BTreeMap::new();
    let mut equivalent = BTreeMap::<u64, Vec<&crate::numbering::AbstractNum>>::new();
    for def in &destination.abstracts {
        equivalent.entry(definition_key(Some(def))).or_default().push(def);
    }
    for (id, item, def, key) in pending {
        let winner = groups.get_mut(&key).and_then(|members| {
            let matching = members.iter().copied().find(|id| outputs.get(id).is_some_and(|output| equal(item, output)))?;
            members.remove(&matching);
            Some(matching)
        });
        if let Some(target) = winner {
            plan.mapping.insert(id, target);
            continue;
        }
        let Some(def) = def else {
            plan.mapping.insert(id, 0);
            continue;
        };
        let template = equivalent
            .get(&key.0)
            .and_then(|entries| entries.iter().find(|entry| same_definition(def, entry)))
            .map(|entry| entry.id)
            .or_else(|| copied.get(&def.id).copied())
            .or_else(|| plan.definitions.iter().find(|entry| same_definition(def, entry)).map(|entry| entry.id))
            .or_else(|| {
                let fresh = abstract_ids.allocate()?;
                plan.definitions.push(crate::numbering::AbstractNum { id: fresh, ..def.clone() });
                copied.insert(def.id, fresh);
                Some(fresh)
            });
        if let Some((list, abstract_id)) = instance_ids.allocate().zip(template) {
            plan.instances.push(crate::numbering::Num { id: list, abstract_id, ..item.clone() });
            plan.mapping.insert(id, list);
        } else {
            plan.mapping.insert(id, 0);
        }
    }
    plan
}

fn new_text_box(doc: &mut Document, blocks: Blocks) -> Result<u32> {
    doc.try_add_part(PartKind::TextBox, blocks)
}

fn story_blocks(doc: &Document) -> impl Iterator<Item = &Arc<Block>> {
    doc.body.iter().chain(doc.parts.values().flat_map(|part| part.blocks.iter()))
}

fn media_extension(key: &str) -> &str {
    key.rsplit_once('.').map_or("png", |(_, ext)| ext)
}

fn copy_styles(
    destination: &mut Document,
    source: &Document,
    names: &BTreeMap<String, String>,
    lists: &BTreeMap<u32, u32>,
    revisions: Revisions,
    keep: bool,
) {
    let mut paragraph_defaults = source.styles.default_para.clone();
    paragraph_defaults.space_before.get_or_insert(0.0);
    paragraph_defaults.space_after.get_or_insert(0.0);
    paragraph_defaults.line_spacing.get_or_insert(crate::props::LineSpacing::Multiple(1.0));
    let update_paragraph = |p: &mut ParaProps| {
        remap_style(&mut p.style, names);
        remap_list(&mut p.numbering, lists);
    };
    let update_character = |p: &mut CharProps| remap_style(&mut p.style, names);
    for template in &source.styles.styles {
        let renamed = names.get(&template.id);
        if destination.styles.get(renamed.unwrap_or(&template.id)).is_some() {
            continue;
        }
        let mut style = template.clone();
        style.default = false;
        if keep {
            if let Some(name) = renamed {
                style.id.clone_from(name);
                style.name = format!("{} ({name})", style.name);
            }
            for edge in [&mut style.based_on, &mut style.next, &mut style.linked] {
                remap_style(edge, names);
            }
            if style.based_on.is_none() && style.kind != crate::styles::StyleKind::Character {
                overlay_adopted_style_defaults(&mut style, &source.styles.default_chr, &paragraph_defaults);
            }
        }
        remap_list(&mut style.para.numbering, lists);
        for change in [&mut style.para_change, &mut style.para.fmt_change] {
            revisions.change(change, update_paragraph);
        }
        for change in [&mut style.chr_change, &mut style.chr.fmt_change] {
            revisions.change(change, update_character);
        }
        revisions.number(&mut style.para);
        Arc::make_mut(&mut destination.styles).upsert(style);
    }
}

fn overlay_adopted_style_defaults(style: &mut crate::styles::Style, base_char: &CharProps, base_paragraph: &ParaProps) {
    fn layered_char(base: &CharProps, branch: &CharProps) -> CharProps {
        let mut value = base.clone();
        value.overlay(branch);
        value
    }
    fn layered_para(base: &ParaProps, branch: &ParaProps) -> ParaProps {
        let mut value = base.clone();
        value.overlay(branch);
        value
    }
    let chars = layered_char(base_char, &style.chr);
    style.chr = chars;
    for change in [&mut style.chr.fmt_change, &mut style.chr_change].into_iter().flatten() {
        change.edit.previous = layered_char(base_char, &change.edit.previous);
    }

    let mut paragraph = layered_para(base_paragraph, &style.para);
    paragraph.fmt_change = style.para.fmt_change.take();
    paragraph.num_change = style.para.num_change.take();
    style.para = paragraph;
    for change in [&mut style.para.fmt_change, &mut style.para_change].into_iter().flatten() {
        change.edit.previous = layered_para(base_paragraph, &change.edit.previous);
    }
}

fn table_style_para(doc: &Document, at: &Pos) -> Option<ParaProps> {
    let (address, _, _) = at.path.cell()?;
    let table = doc.table(at.story, &address)?;
    doc.styles.table_paragraph(table.props.style.as_deref()?)
}

fn clear_drop_cap(props: &mut ParaProps) {
    let ParaProps { drop_cap, drop_cap_margin, drop_cap_distance, drop_cap_font, .. } = props;
    *drop_cap = None;
    *drop_cap_margin = None;
    *drop_cap_distance = None;
    *drop_cap_font = None;
}

#[cfg(test)]
mod tests;
