use std::collections::HashSet;
use std::sync::Arc;

use layout::{HfSlot, Page};
use document::section::{HeaderSet, SectionProps};
use document::{Blocks, Document};

use super::{
    Align, Block, Border, Borders, CharProps, CmdError, CmdResult, InlineObject, Paragraph, PartKind, Selection, Session, StoryRef, Table, Value,
    json, p, para_block,
};

#[derive(Clone, Copy)]
enum Side {
    Header,
    Footer,
}

impl Side {
    fn pick(header: bool) -> Self {
        if header { Self::Header } else { Self::Footer }
    }

    fn part_kind(self) -> PartKind {
        match self {
            Self::Header => PartKind::Header,
            Self::Footer => PartKind::Footer,
        }
    }

    fn style(self) -> &'static str {
        match self {
            Self::Header => "Header",
            Self::Footer => "Footer",
        }
    }

    fn references(self, section: &SectionProps) -> &HeaderSet {
        match self {
            Self::Header => &section.headers,
            Self::Footer => &section.footers,
        }
    }

    fn references_mut(self, section: &mut SectionProps) -> &mut HeaderSet {
        match self {
            Self::Header => &mut section.headers,
            Self::Footer => &mut section.footers,
        }
    }

    fn shown_on(self, page: &Page) -> Option<u32> {
        match self {
            Self::Header => page.header_story,
            Self::Footer => page.footer_story,
        }
    }

    fn ensure_kind(self, doc: &Document, id: u32) -> bool {
        doc.parts.get(&id).is_some_and(|part| part.kind == self.part_kind())
    }

    fn create(self, doc: &mut Document) -> Result<u32, CmdError> {
        Ok(doc.try_add_part(self.part_kind(), vec![para_block(Paragraph::new().styled(self.style()))])?)
    }
}

fn part_at(set: &HeaderSet, slot: HfSlot) -> Option<u32> {
    match slot {
        HfSlot::Default => set.default,
        HfSlot::First => set.first,
        HfSlot::Even => set.even,
    }
}

fn write_slot(set: &mut HeaderSet, slot: HfSlot, id: Option<u32>) {
    match slot {
        HfSlot::Default => set.default = id,
        HfSlot::First => set.first = id,
        HfSlot::Even => set.even = id,
    }
}

#[derive(Clone, Copy)]
struct PageTarget {
    index: usize,
    section: usize,
    slot: HfSlot,
    story: Option<u32>,
}

impl PageTarget {
    fn read(s: &mut Session, index: usize, side: Side) -> Result<Self, CmdError> {
        let layout = s.layout();
        let page = layout.pages.get(index).ok_or_else(|| CmdError::Params(format!("no page {index}")))?;
        let story = side.shown_on(page).filter(|&id| side.ensure_kind(&s.doc, id));
        Ok(Self { index, section: page.section, slot: page.hf_slot, story })
    }

    fn remember(self, s: &mut Session) {
        s.page_hint = self.index;
        s.header_footer.position.set_section(Some(self.section.min(s.doc.sections().len().saturating_sub(1))));
    }
}

fn requested_page(params: &Value) -> Option<usize> {
    p::u64(params, "page").map(|page| usize::try_from(page).unwrap_or(usize::MAX))
}

fn focus_page(s: &mut Session) -> Option<usize> {
    let focus = s.sel.drag.end.clone();
    s.layout().page_of(&focus)
}

pub(super) fn focus_slot(s: &mut Session) -> HfSlot {
    let page = if s.sel.drag.end.story == StoryRef::Body { focus_page(s) } else { Some(s.page_hint) };
    page.and_then(|index| s.layout().pages.get(index).map(|page| page.hf_slot)).unwrap_or_default()
}

fn inherited(doc: &Document, side: Side, section: usize, slot: HfSlot) -> Option<u32> {
    let sections = doc.sections();
    sections[..sections.len().min(section.saturating_add(1))]
        .iter()
        .rev()
        .find_map(|(_, section)| part_at(side.references(section), slot))
        .filter(|&id| side.ensure_kind(doc, id))
}

fn assign(doc: &mut Document, section: usize, side: Side, slot: HfSlot, part: Option<u32>) {
    let sections = doc.sections();
    let end = sections.get(section).filter(|_| section + 1 < sections.len()).map(|&(end, _)| end);
    let section = match end {
        Some(end) => doc.section_mut(end),
        None => &mut doc.last_section,
    };
    write_slot(side.references_mut(section), slot, part);
}

fn own_story(doc: &mut Document, section: usize, side: Side, slot: HfSlot) -> Result<(u32, bool), CmdError> {
    let sections = doc.sections();
    let props = sections.get(section).map_or(&doc.last_section, |&(_, props)| props);
    if let Some(id) = part_at(side.references(props), slot).filter(|&id| side.ensure_kind(doc, id)) {
        return Ok((id, false));
    }
    let id = side.create(doc)?;
    assign(doc, section, side, slot, Some(id));
    Ok((id, true))
}

/// The caption or gallery field uses the header/footer variant inherited by the caret's section.
pub(super) fn shown_or_create_hf_part(s: &mut Session, header: bool) -> u32 {
    let section = crate::cmd::page::hf_section_of_focus(s);
    let slot = focus_slot(s);
    let side = Side::pick(header);
    inherited(&s.doc, side, section, slot).or_else(|| own_story(&mut s.doc, section, side, slot).ok().map(|(id, _)| id)).unwrap_or(0)
}

pub(super) fn section_hf_slots(s: &mut Session, params: &Value, header: bool) -> Result<(usize, Vec<(HfSlot, u32)>), CmdError> {
    let side = Side::pick(header);
    let section = if let Some(index) = requested_page(params) {
        PageTarget::read(s, index, side)?.section
    } else {
        let count = s.layout().pages.len();
        let page = (s.sel.drag.end.story == StoryRef::Body)
            .then(|| focus_page(s))
            .flatten()
            .unwrap_or(s.page_hint)
            .min(count.saturating_sub(1));
        PageTarget::read(s, page, side)?.section
    };
    let slots = [HfSlot::Default, HfSlot::First, HfSlot::Even]
        .into_iter()
        .filter_map(|slot| inherited(&s.doc, side, section, slot).map(|id| (slot, id)))
        .collect();
    Ok((section, slots))
}

fn editing_reply(s: &mut Session, id: u32, at_end: bool) -> CmdResult {
    let story = StoryRef::part(id);
    let cursor = if at_end { s.doc.end_of(story) } else { s.doc.start_of(story) };
    s.sel = Selection::caret(cursor);
    Ok(json!({"story": id}))
}

const MAX_HEADER_TEXT_BYTES: usize = 1 << 20;
const MAX_HEADER_PARAGRAPHS: usize = 4096;

fn text_blocks(text: &str, style: &str) -> Result<Blocks, CmdError> {
    if text.len() > MAX_HEADER_TEXT_BYTES || text.bytes().filter(|&byte| byte == b'\n').nth(MAX_HEADER_PARAGRAPHS - 1).is_some() {
        return Err(CmdError::Params("header or footer text exceeds the size limit".into()));
    }
    Ok(text.split('\n').map(|line| para_block(Paragraph::with_text(line, CharProps::default()).styled(style))).collect())
}

fn preset_blocks(s: &Session, section: usize, side: Side, preset: &str) -> Result<Blocks, CmdError> {
    let style = side.style();
    let mut paragraph = Paragraph::new().styled(style);
    match preset {
        "blankThree" => {
            let width = s.doc.sections().get(section).map_or_else(|| s.doc.last_section.text_width(), |(_, props)| props.text_width());
            let mut table = Table::new(1, 3, width);
            table.props.style = Some("TableNormal".into());
            table.props.width = Some(width);
            table.props.fixed = true;
            table.props.borders = Some(Borders::all(Border::default()));
            if let Some(row) = table.rows.first_mut() {
                for (cell, align) in row.cells.iter_mut().zip([Align::Left, Align::Center, Align::Right]) {
                    let mut slot = Paragraph::new().styled(style);
                    slot.props.align = Some(align);
                    cell.blocks = vec![para_block(slot)];
                }
            }
            return Ok(vec![Arc::new(Block::Grid(table)), para_block(paragraph)]);
        }
        "title" => {
            let title = if s.doc.core.title.is_empty() { "[Document title]" } else { &s.doc.core.title };
            if title.len() > MAX_HEADER_TEXT_BYTES {
                return Err(CmdError::Params("header or footer text exceeds the size limit".into()));
            }
            paragraph.insert_text(0, title, &CharProps::default())?;
            paragraph.props.align = Some(Align::Center);
        }
        "pageNumber" => {
            paragraph.insert_object(
                0,
                InlineObject::Field { instr: "PAGE".into(), result: "1".into(), locked: false, dirty: false, code: false, form: String::new() },
                &CharProps::default(),
            )?;
            paragraph.props.align = Some(Align::Center);
        }
        _ => {
            paragraph.insert_text(0, "[Type here]", &CharProps::default())?;
        }
    }
    Ok(vec![para_block(paragraph)])
}

pub(super) fn header_footer(s: &mut Session, params: &Value, header: bool) -> CmdResult {
    let side = Side::pick(header);
    let section = crate::cmd::page::hf_section_of_focus(s);
    let replacement = if let Some(text) = p::str(params, "text") {
        Some(text_blocks(text, side.style())?)
    } else {
        p::str(params, "preset").map(|preset| preset_blocks(s, section, side, preset)).transpose()?
    };
    let slot = focus_slot(s);
    let (id, _) = own_story(&mut s.doc, section, side, slot)?;
    if let Some(blocks) = replacement {
        s.doc.set_story(StoryRef::part(id), blocks)?;
    }
    editing_reply(s, id, false)
}

pub(super) fn edit_hf(s: &mut Session, params: &Value, header: bool) -> CmdResult {
    let side = Side::pick(header);
    let page = requested_page(params).or_else(|| (s.sel.drag.end.story == StoryRef::Body).then(|| focus_page(s)).flatten());
    let target = page.map(|index| PageTarget::read(s, index, side)).transpose()?;
    let id = if let Some(target) = target {
        target.story
    } else {
        let section = crate::cmd::page::hf_section_of_focus(s);
        inherited(&s.doc, side, section, HfSlot::Default)
    };
    if let Some(id) = id {
        if let Some(target) = target {
            target.remember(s);
        }
        s.touch();
        editing_reply(s, id, true)
    } else {
        let command = if header { "insert.createHeader" } else { "insert.createFooter" };
        let params = page.map_or_else(|| json!({}), |page| json!({"page": page}));
        s.run(command, &params)
    }
}

pub(super) fn create_hf(s: &mut Session, params: &Value, header: bool) -> CmdResult {
    let side = Side::pick(header);
    let (id, added) = if let Some(page) = requested_page(params) {
        let target = PageTarget::read(s, page, side)?;
        let pair = match target.story {
            Some(story) => (story, false),
            None => {
                // A previously empty page slot is inherited from the first section.
                let story = side.create(&mut s.doc)?;
                assign(&mut s.doc, 0, side, target.slot, Some(story));
                (story, true)
            }
        };
        target.remember(s);
        pair
    } else {
        let section = crate::cmd::page::hf_section_of_focus(s);
        let slot = focus_slot(s);
        own_story(&mut s.doc, section, side, slot)?
    };
    if added {
        s.header_footer.provisional_parts.push(id);
    }
    editing_reply(s, id, true)
}

pub(super) fn remove_slot_hf(s: &mut Session, section: usize, header: bool, slot: HfSlot, id: u32) -> Result<(), CmdError> {
    let side = Side::pick(header);
    let sections = s.doc.sections();
    let linked_next = sections.get(section + 1).is_some_and(|(_, props)| part_at(side.references(props), slot).is_none());
    // A missing even part falls back to the default. Keep that content on
    // even pages when removing the odd variant, and mask it in the reverse case.
    let default = inherited(&s.doc, side, section, HfSlot::Default);
    let even_fallback = slot != HfSlot::First && s.doc.settings.even_odd_headers && inherited(&s.doc, side, section, HfSlot::Even).is_none();
    // Introducing an even reference here would otherwise override later
    // sections that still use their own default on even pages.
    let mut later_defaults = Vec::new();
    if even_fallback {
        for &(end, props) in sections.iter().skip(section + 1) {
            let set = side.references(props);
            if set.even.is_some() {
                break;
            }
            if let Some(default) = set.default {
                later_defaults.push((end, default));
            }
        }
    }
    let previous = section.checked_sub(1).and_then(|i| inherited(&s.doc, side, i, slot));
    let mask = previous.is_some() || (slot == HfSlot::Even && default.is_some());
    let replacement = if mask { Some(side.create(&mut s.doc)?) } else { None };
    if even_fallback && slot == HfSlot::Default {
        assign(&mut s.doc, section, side, HfSlot::Even, Some(id));
    }
    if linked_next {
        assign(&mut s.doc, section + 1, side, slot, Some(id));
    }
    for (end, default) in later_defaults {
        side.references_mut(s.doc.section_mut(end)).even = Some(default);
    }
    assign(&mut s.doc, section, side, slot, replacement);
    if s.story() == StoryRef::part(id) {
        s.sel = super::BodyReturn::take(s).selection(&s.doc);
    }
    Ok(())
}

/// A page-scoped removal affects just the displayed section and variant.
/// Keep the legacy no-page commands for document cleanup and first-page editing.
pub(super) fn remove_page_hf(s: &mut Session, params: &Value, header: bool) -> Result<bool, CmdError> {
    let side = Side::pick(header);
    let page = if let Some(value) = params.get("page") {
        let index = value.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| CmdError::Params("expected a page index".into()))?;
        PageTarget::read(s, index, side)?
    } else {
        let StoryRef(Some(current)) = s.story() else { return Ok(false) };
        let Ok(page) = PageTarget::read(s, s.page_hint, side) else { return Ok(false) };
        if page.slot != HfSlot::First || page.story != Some(current) {
            return Ok(false);
        }
        page
    };
    let Some(id) = page.story else { return Ok(true) };
    remove_slot_hf(s, page.section, header, page.slot, id)?;
    Ok(true)
}

pub(super) fn new_empty_headers(s: &Session) -> Vec<u32> {
    new_empty_header_ids(s).collect()
}

fn new_empty_header_ids(s: &Session) -> impl Iterator<Item = u32> + '_ {
    s.header_footer.provisional_parts.iter().copied().filter(|id| {
        let Some(part) = s.doc.parts.get(id) else { return false };
        matches!(part.kind, PartKind::Header | PartKind::Footer)
            && matches!(part.blocks.as_slice(), [block] if block.as_para().is_some_and(|p| p.is_empty() && p.objects.is_empty()))
    })
}

pub(crate) fn saved_copy(s: &Session) -> Option<Document> {
    let plan: HashSet<_> = new_empty_header_ids(s).collect();
    (!plan.is_empty()).then(|| {
        let mut copy = s.doc.clone();
        remove_running_parts(&mut copy, plan);
        copy
    })
}

fn matching_slots(section: &SectionProps, removed: &HashSet<u32>) -> bool {
    [section.headers, section.footers].into_iter().any(|set| [set.default, set.first, set.even].into_iter().flatten().any(|id| removed.contains(&id)))
}

pub(super) fn strip_headers(doc: &mut Document, ids: &[u32]) -> bool {
    remove_running_parts(doc, ids.iter().copied().collect())
}

fn remove_running_parts(doc: &mut Document, removed: HashSet<u32>) -> bool {
    if removed.is_empty() {
        return false;
    }
    let clear = |section: &mut SectionProps| {
        for set in [&mut section.headers, &mut section.footers] {
            for slot in [&mut set.default, &mut set.first, &mut set.even] {
                if slot.is_some_and(|id| removed.contains(&id)) {
                    *slot = None;
                }
            }
        }
    };
    clear(&mut doc.last_section);
    let mut sections = Vec::new();
    doc.visit_paragraphs(StoryRef::Body, |path, para| {
        if para.section.as_deref().is_some_and(|section| matching_slots(section, &removed)) {
            sections.push(document::Path(path.into()));
        }
    });
    for path in sections {
        if let Ok(para) = doc.para_mut(StoryRef::Body, &path)
            && let Some(section) = para.section.as_deref_mut()
        {
            clear(section);
        }
    }
    let mut changed = false;
    for id in removed {
        changed |= doc.parts.remove(&id).is_some();
    }
    changed
}
