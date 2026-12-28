//! Content controls with nested boundary markers in paragraphs and tables.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::file_choices::file_choices;
use crate::para::OBJ;
use crate::{Block, Blocks, Document, InlineObject, Path, Pos, StoryRef};

const MAX_DEPTH: usize = 16;
const MAX_TABLE_CLOSES: u32 = 10_000;
const MARKER_BYTES: usize = OBJ.len_utf8();
pub const MAX_CONTROL_TEXT: usize = 1024;
pub const MAX_LIST_ITEMS: usize = 1000;
pub const CHECKED: char = '☒';
pub const UNCHECKED: char = '☐';

file_choices! {
    /// Independent edit and delete restrictions as WordprocessingML ST_Lock.
    #[derive(Default, Hash)]
    ControlLock, xml_token, decode_lock {
        #[default]
        Unlocked => "unlocked",
        SdtLocked => "sdtLocked",
        ContentLocked => "contentLocked",
        SdtContentLocked => "sdtContentLocked",
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListItem {
    labels: ChoiceLabels,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ChoiceLabels {
    caption: String,
    key: String,
}

impl ListItem {
    pub fn new(caption: String, key: String) -> Self {
        Self { labels: ChoiceLabels { caption, key } }
    }

    pub fn display(&self) -> &str {
        &self.labels.caption
    }

    pub fn stored_value(&self) -> &str {
        &self.labels.key
    }
}

crate::native_record::native_adapter! {
    ListItem, SavedChoice, "ListItem",
    wire { #[serde(default)] "display" => caption: String, #[serde(default)] "value" => key: String },
    from record => Self::new(record.caption, record.key),
    project item { "display" => item.display(), "value" => item.stored_value() }
}

crate::native_record::native_union! {
    #[derive(Clone, Debug, Default, PartialEq)]
    #[serde(tag = "type")]
    ControlKind {
        #[default]
        RichText = "richText",
        Text {
            #[serde(default)]
            ["multiLine"] multi_line: bool,
        } = "text",
        CheckBox {
            checked: bool,
            ["checkedChar"] checked_char: char,
            ["checkedFont"] checked_font: String,
            ["uncheckedChar"] unchecked_char: char,
            ["uncheckedFont"] unchecked_font: String,
        } = "checkBox",
        ComboBox {
            items: Vec<ListItem>,
            #[serde(default)]
            ["lastValue"] last_value: String,
        } = "comboBox",
        DropDown {
            items: Vec<ListItem>,
            #[serde(default)]
            ["lastValue"] last_value: String,
        } = "dropDown",
        Date {
            /// Full date from the file, including any time and offset.
            #[serde(default)]
            ["fullDate"] full_date: String,
            /// Word display pattern for the selected date.
            #[serde(default)]
            ["format"] format: String,
            /// Locale tag used to interpret the pattern.
            #[serde(default)]
            ["lid"] lid: String,
            /// Identifier of the calendar requested by the document.
            #[serde(default)]
            ["calendar"] calendar: String,
            /// Storage mode for the value in mapped custom XML.
            #[serde(default)]
            ["storeAs"] store_as: String,
        } = "date",
        Picture = "picture",
        Gallery {
            /// A list of entries when true, or a single building block when false.
            #[serde(default)]
            ["list"] list: bool,
            /// Word building-block gallery, such as Table of Contents.
            #[serde(default)]
            ["gallery"] gallery: String,
            /// Optional filter within the gallery.
            #[serde(default)]
            ["category"] category: String,
            /// Request the gallery's unique building block.
            #[serde(default)]
            ["unique"] unique: bool,
        } = "gallery",
        RepeatingSection {
            #[serde(default)]
            title: String,
            #[serde(default)]
            ["noInsertDelete"] no_insert_delete: bool,
        } = "repeatingSection",
        RepeatingSectionItem = "repeatingSectionItem",
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadioState {
    pub group: RadioGroup,
    pub initially_selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadioGroup {
    pub form_id: u32,
    pub name: String,
}

impl RadioState {
    pub fn new(form_id: u32, name: String, initially_selected: bool) -> Self {
        Self { group: RadioGroup { form_id, name }, initially_selected }
    }
}

crate::native_record::native_adapter! {
    RadioState, SavedRadio, "RadioState",
    wire {
        #[serde(default)] "form" => owner: u32,
        #[serde(default)] "group" => name: String,
        #[serde(default)] "defaultSelected" => selected: bool,
    },
    from record => Self::new(record.owner, record.name, record.selected),
    project radio {
        "form" => radio.group.form_id,
        "group" => &radio.group.name,
        "defaultSelected" => radio.initially_selected,
    }
}

crate::native_record::native_record! {
    #[derive(Clone, Debug, Default, PartialEq)]
    #[serde(default)]
    ContentControl {
        /// Whether Word permits formatting changes inside this control.
        "formattingAllowed" => formatting_allowed: Option<bool> => Option::is_none,
        "id" => id: Option<i64> => Option::is_none,
        "tag" => tag: String,
        "title" => title: String,
        "lock" => lock: ControlLock,
        "placeholder" => placeholder: String,
        "showingPlaceholder" => showing_placeholder: bool,
        "temporary" => temporary: bool,
        "kind" => kind: ControlKind,
        "radio" => radio: Option<RadioState> => Option::is_none,
        "placeholderText" => placeholder_text: String,
        "block" => block: bool,
        "rprXml" => rpr_xml: String => String::is_empty,
        "runProps" => run_props: Option<crate::props::CharProps> => Option::is_none,
        "extra" => extra: Vec<String> => Vec::is_empty,
        "endPrXml" => end_pr_xml: String => String::is_empty,
        "formSize" => form_size: Option<[f32; 2]> => Option::is_none,
        "formRaise" => form_raise: Option<f32> => Option::is_none,
        "formXml" => form_xml: String => String::is_empty,
    }
}

crate::native_record::native_record! {
    #[derive(Clone, Debug, Default, PartialEq)]
    #[serde(default)]
    ControlWrap {
        "open" => open: Vec<ContentControl>,
        "close" => end_markers: ControlEnds,
    }
}

/// Unmatched ending markers are counted without allocating one entry per marker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ControlEnds(u32);

impl ControlEnds {
    pub fn raw(self) -> u32 {
        self.0
    }

    pub fn visible(self, limit: u32) -> u32 {
        self.0.min(limit)
    }

    pub fn set(&mut self, count: u32) {
        self.0 = count;
    }

    pub fn checked_add(&mut self) -> Option<()> {
        self.0 = self.0.checked_add(1)?;
        Some(())
    }

    pub fn accumulate(&mut self, count: u32) {
        self.0 = self.0.saturating_add(count);
    }

    pub fn add(&mut self) {
        self.0 = self.0.saturating_add(1);
    }

    pub fn remove(&mut self) -> bool {
        if self.0 == 0 {
            return false;
        }
        self.0 -= 1;
        true
    }
}

impl ControlWrap {
    pub fn new(open: Vec<ContentControl>, count: u32) -> Self {
        Self { open, end_markers: ControlEnds(count) }
    }
}

impl ControlLock {
    pub fn from_ooxml(value: &str) -> Self {
        Self::decode_lock(value).unwrap_or_default()
    }

    pub fn ooxml(self) -> Option<&'static str> {
        (self != Self::Unlocked).then(|| self.xml_token())
    }

    pub fn from_flags(no_delete: bool, no_edit: bool) -> Self {
        const LOCKS: [ControlLock; 4] = [ControlLock::Unlocked, ControlLock::SdtLocked, ControlLock::ContentLocked, ControlLock::SdtContentLocked];
        LOCKS[usize::from(no_delete) | (usize::from(no_edit) << 1)]
    }

    pub fn can_delete(self) -> bool {
        self.permissions()[0]
    }

    pub fn can_edit(self) -> bool {
        self.permissions()[1]
    }

    /// Editing the content and removing its enclosing control are distinct actions.
    fn permissions(self) -> [bool; 2] {
        match self {
            Self::Unlocked => [true, true],
            Self::SdtLocked => [false, true],
            Self::ContentLocked => [true, false],
            Self::SdtContentLocked => [false, false],
        }
    }
}

impl ListItem {
    pub fn value(&self) -> &str {
        match self.stored_value() {
            "" => self.display(),
            value => value,
        }
    }
}

impl ControlKind {
    pub fn check_box() -> Self {
        let [(unchecked_char, unchecked_font), (checked_char, checked_font)] = [UNCHECKED, CHECKED].map(|mark| (mark, String::new()));
        Self::CheckBox { checked: false, checked_char, checked_font, unchecked_char, unchecked_font }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Gallery { .. } => "buildingBlock",
            Self::Text { .. } => "plainText",
            kind => kind.native_name(),
        }
    }

    pub fn items(&self) -> Option<&Vec<ListItem>> {
        let (Self::DropDown { items, .. } | Self::ComboBox { items, .. }) = self else {
            return None;
        };
        Some(items)
    }

    pub fn takes_typing(&self) -> bool {
        self.input_behavior().0
    }

    pub fn default_placeholder(&self) -> &'static str {
        self.input_behavior().1
    }

    fn input_behavior(&self) -> (bool, &'static str) {
        match self {
            Self::Date { .. } => (true, "Pick a date."),
            Self::ComboBox { .. } => (true, "Pick an option."),
            Self::DropDown { .. } => (false, "Pick an option."),
            Self::RichText | Self::Text { .. } | Self::Gallery { .. } => (true, "Type here."),
            Self::Picture | Self::CheckBox { .. } => (false, ""),
            _ => (true, ""),
        }
    }
}

impl ContentControl {
    pub fn new(kind: ControlKind) -> Self {
        Self { placeholder_text: String::from(kind.default_placeholder()), kind, ..Self::default() }
    }

    pub fn radio_state(&self) -> Option<&RadioState> {
        let radio = self.radio.as_ref()?;
        matches!(self.kind, ControlKind::CheckBox { .. }).then_some(radio)
    }

    pub fn placeholder_shown(&self) -> &str {
        match self.placeholder_text.as_str() {
            "" => self.kind.default_placeholder(),
            text => text,
        }
    }
}

impl ControlWrap {
    pub fn is_empty(&self) -> bool {
        self.end_markers.raw() == 0 && self.open.is_empty()
    }
}

/// Location in a single story container. A table marker has no UTF-8 byte offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlBoundary {
    Text { block: usize, offset: usize },
    Table { block: usize },
}

impl ControlBoundary {
    fn address(self) -> (usize, Option<usize>) {
        match self {
            Self::Text { block, offset } => (block, Some(offset)),
            Self::Table { block } => (block, None),
        }
    }

    fn inline(self) -> Option<InlineBoundary> {
        match self {
            Self::Text { block, offset } => Some(InlineBoundary { block, offset }),
            Self::Table { .. } => None,
        }
    }
}

/// The boundary is the same for either direction. Only an opening carries
/// a reference to editable control properties.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlEvent<'a> {
    pub boundary: ControlBoundary,
    opening: Option<&'a ContentControl>,
}

impl<'a> ControlEvent<'a> {
    pub const fn open(boundary: ControlBoundary, control: &'a ContentControl) -> Self {
        Self { boundary, opening: Some(control) }
    }

    pub const fn close(boundary: ControlBoundary) -> Self {
        Self { boundary, opening: None }
    }

    pub const fn control(self) -> Option<&'a ContentControl> {
        self.opening
    }

    pub fn block(self) -> usize {
        self.boundary.address().0
    }

    pub fn off(self) -> Option<usize> {
        self.boundary.address().1
    }

    pub fn text_address(self) -> Option<(usize, usize)> {
        let InlineBoundary { block, offset } = self.boundary.inline()?;
        Some((block, offset))
    }
}

struct OpenPosition {
    boundary: ControlBoundary,
    ordinal: usize,
}

fn is_marker(obj: &InlineObject) -> bool {
    matches!(obj, InlineObject::ControlStart { .. } | InlineObject::ControlEnd)
}

fn visit_events<'a>(blocks: impl IntoIterator<Item = &'a Block>, mut event: impl FnMut(ControlEvent<'a>) -> ControlFlow<()>) -> ControlFlow<()> {
    for (block, item) in blocks.into_iter().enumerate() {
        match item {
            Block::Text(para) if para.objects.iter().any(is_marker) => {
                for (off, obj) in para.objects_with_offsets() {
                    match obj {
                        InlineObject::ControlStart { control } => event(ControlEvent::open(ControlBoundary::Text { block, offset: off }, control))?,
                        InlineObject::ControlEnd => event(ControlEvent::close(ControlBoundary::Text { block, offset: off }))?,
                        _ => {}
                    }
                }
            }
            Block::Grid(table) => {
                for control in &table.boundary.markers().open {
                    event(ControlEvent::open(ControlBoundary::Table { block }, control))?;
                }
                for _ in 0..table.boundary.markers().end_markers.visible(MAX_TABLE_CLOSES) {
                    event(ControlEvent::close(ControlBoundary::Table { block }))?;
                }
            }
            Block::Text(_) => {}
        }
    }
    ControlFlow::Continue(())
}

fn events_from<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<ControlEvent<'a>> {
    let mut events = Vec::new();
    let _ = visit_events(blocks, |event| {
        events.push(event);
        ControlFlow::Continue(())
    });
    events
}

pub fn control_events(bl: &Blocks) -> Vec<ControlEvent<'_>> {
    events_from(bl.iter().map(Arc::as_ref))
}

/// Visit matches in close order. Return unmatched closes and opens in separate ascending lists.
fn match_events(events: &[ControlEvent<'_>], mut pair: impl FnMut(usize, usize, usize)) -> (Vec<usize>, Vec<usize>) {
    let mut pending = Vec::new();
    let mut unmatched_closes = Vec::new();
    for (index, event) in events.iter().enumerate() {
        if event.control().is_some() {
            pending.push(index);
        } else if let Some(open) = pending.pop() {
            pair(open, index, pending.len());
        } else {
            unmatched_closes.push(index);
        }
    }
    (unmatched_closes, pending)
}

pub fn pair_events(events: &[ControlEvent<'_>]) -> (Vec<(usize, usize, usize)>, Vec<usize>) {
    let mut pairs = Vec::new();
    let (mut discarded, pending) = match_events(events, |open, close, depth| pairs.push((open, close, depth)));
    // Every surviving open remains on the stack until the end, so it follows every
    // unmatched close.
    discarded.extend(pending);
    (pairs, discarded)
}

pub type ControlRange = ControlMatch<ContentControl>;

#[derive(Clone, Debug, PartialEq)]
pub struct ControlMatch<Control> {
    pub control: Control,
    pub markers: crate::position::MarkerPositions,
    pub depth: usize,
}

impl<Control> ControlMatch<Control> {
    pub fn new(control: Control, start: Pos, end: Pos, depth: usize) -> Self {
        Self { control, markers: crate::position::MarkerPositions { start, end }, depth }
    }
}

impl<Control> std::ops::Deref for ControlMatch<Control> {
    type Target = crate::position::MarkerPositions;

    fn deref(&self) -> &Self::Target {
        &self.markers
    }
}

impl<Control> ControlMatch<Control> {
    pub fn content_start(&self) -> Pos {
        self.markers.content_start(MARKER_BYTES)
    }

    pub fn contains(&self, p: &Pos) -> bool {
        self.markers.contains_content(p, MARKER_BYTES)
    }

    pub fn is_empty(&self) -> bool {
        self.markers.same_paragraph() && self.end.off == self.start.off.saturating_add(MARKER_BYTES)
    }
}

fn path_index(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

trait BlockList {
    fn block_ref(&self) -> &Block;
}

impl BlockList for Block {
    fn block_ref(&self) -> &Block {
        self
    }
}

impl BlockList for Arc<Block> {
    fn block_ref(&self) -> &Block {
        self
    }
}

fn walk_lists<'a, T: BlockList>(
    blocks: &'a [T],
    prefix: &mut Vec<u32>,
    level: usize,
    visit: &mut impl FnMut(&[u32], &mut dyn Iterator<Item = &'a Block>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    if level > MAX_DEPTH {
        return ControlFlow::Continue(());
    }
    visit(prefix, &mut blocks.iter().map(BlockList::block_ref))?;
    for (index, block) in blocks.iter().enumerate() {
        let Block::Grid(table) = block.block_ref() else {
            continue;
        };
        let parent_len = prefix.len();
        for (row, contents) in table.rows.iter().enumerate() {
            for (cell, contents) in contents.cells.iter().enumerate() {
                prefix.extend([path_index(index), path_index(row), path_index(cell)]);
                let flow = walk_lists(&contents.blocks, prefix, level + 1, visit);
                prefix.truncate(parent_len);
                flow?;
            }
        }
    }
    ControlFlow::Continue(())
}

#[derive(Clone, Copy)]
struct InlineBoundary {
    block: usize,
    offset: usize,
}

impl InlineBoundary {
    fn locate(self, story: StoryRef, container: &[u32]) -> Pos {
        Pos::new(story, Path::at(container, path_index(self.block)), self.offset)
    }

    fn key(self) -> (usize, usize) {
        (self.block, self.offset)
    }

    /// Compare a point below this container with the boundary. If the point
    /// descends into a cell, lexicographic block order precedes byte offsets.
    fn compare_point(self, point: &[u32], offset: usize) -> std::cmp::Ordering {
        match point {
            [block] => (*block as usize, offset).cmp(&self.key()),
            [table, ..] => (*table as usize).cmp(&self.block).then(std::cmp::Ordering::Greater),
            [] => std::cmp::Ordering::Less,
        }
    }
}

#[derive(Clone, Copy)]
struct InlineRange<'a> {
    control: &'a ContentControl,
    open: InlineBoundary,
    close: InlineBoundary,
    depth: usize,
}

impl<'a> InlineRange<'a> {
    fn owns(self, point: &[u32], offset: usize) -> bool {
        let inside = InlineBoundary { offset: self.open.offset.saturating_add(MARKER_BYTES), ..self.open };
        !inside.compare_point(point, offset).is_lt() && !self.close.compare_point(point, offset).is_gt()
    }

    fn at(self, story: StoryRef, container: &[u32]) -> ControlMatch<&'a ContentControl> {
        ControlMatch::new(self.control, self.open.locate(story, container), self.close.locate(story, container), self.depth)
    }
}

impl<Control> ControlMatch<Control> {
    fn map_control<T>(self, project: impl FnOnce(Control) -> T) -> ControlMatch<T> {
        let Self { control, markers, depth } = self;
        ControlMatch { control: project(control), markers, depth }
    }
}

type PendingControl<'a> = (Option<InlineBoundary>, &'a ContentControl);

fn pair_inline<'a>(blocks: impl IntoIterator<Item = &'a Block>, pending: &mut Vec<PendingControl<'a>>, mut visit: impl FnMut(InlineRange<'a>)) {
    pending.clear();
    let _ = visit_events(blocks, |event| {
        let boundary = event.boundary.inline();
        if let Some(control) = event.control() {
            pending.push((boundary, control));
        } else if let Some((Some(open), control)) = pending.pop()
            && let Some(close) = boundary
        {
            visit(InlineRange { control, open, close, depth: pending.len() });
        }
        ControlFlow::Continue(())
    });
}

fn each_range<'a>(blocks: &'a Blocks, mut visit: impl FnMut(&[u32], InlineRange<'a>)) {
    let mut pending = Vec::new();
    let _ = walk_lists(blocks, &mut Vec::new(), 0, &mut |container, blocks| {
        pair_inline(blocks, &mut pending, |range| visit(container, range));
        ControlFlow::Continue(())
    });
}

/// Keep only the opens that could still be matched by a later close. A table
/// open retains its index in that table's open markers, even when an earlier
/// marker from the same table has been matched.
fn unmatched<'a>(prefix: &[u32], blocks: impl IntoIterator<Item = &'a Block>, paras: &mut Vec<(Path, usize)>, tables: &mut Vec<(Path, usize, bool)>) {
    let mut pending = Vec::<OpenPosition>::new();
    let mut current = None;
    let mut open_index = 0usize;
    let _ = visit_events(blocks, |event| {
        let (block, offset) = event.boundary.address();
        if current != Some(block) {
            current = Some(block);
            open_index = 0;
        }
        if event.control().is_some() {
            pending.push(OpenPosition { boundary: event.boundary, ordinal: open_index });
            open_index += 1;
        } else if pending.pop().is_none() {
            let path = Path::at(prefix, path_index(block));
            if let Some(at) = offset {
                paras.push((path, at));
            } else {
                tables.push((path, 0, false));
            }
        }
        ControlFlow::Continue(())
    });
    for OpenPosition { boundary, ordinal } in pending {
        let (block, off) = boundary.address();
        let path = Path::at(prefix, path_index(block));
        if let Some(at) = off {
            paras.push((path, at));
        } else {
            tables.push((path, ordinal, true));
        }
    }
}

pub(crate) fn orphans(bl: &Blocks, prefix: &mut Vec<u32>, depth: usize, out: &mut Vec<(Path, usize)>, tables: &mut Vec<(Path, usize, bool)>) {
    let _ = walk_lists(bl, prefix, depth, &mut |path, blocks| {
        unmatched(path, blocks, out, tables);
        ControlFlow::Continue(())
    });
}

pub fn balance_blocks(blocks: &mut [Block]) {
    let mut paras = Vec::new();
    let mut tables = Vec::new();
    let _ = walk_lists(blocks, &mut Vec::new(), 0, &mut |path, blocks| {
        unmatched(path, blocks, &mut paras, &mut tables);
        ControlFlow::Continue(())
    });
    if paras.is_empty() && tables.is_empty() {
        return;
    }
    let mut fragment = Document {
        body: blocks.iter_mut().map(|block| Arc::new(std::mem::replace(block, Block::Text(Default::default())))).collect(),
        ..Document::new()
    };
    fragment.remove_orphans(StoryRef::Body, paras, tables);
    for (slot, block) in blocks.iter_mut().zip(fragment.body) {
        *slot = Arc::unwrap_or_clone(block);
    }
}

impl Document {
    fn control_stories(&self) -> impl Iterator<Item = StoryRef> + '_ {
        std::iter::once(StoryRef::Body).chain(self.parts.keys().copied().map(StoryRef::part))
    }

    pub fn has_radio_controls(&self) -> bool {
        let stories = self.control_stories().filter_map(|story| self.story(story));
        let building_blocks = self.glossary.iter().map(|entry| &entry.blocks);
        stories.chain(building_blocks).any(|blocks| {
            visit_controls(blocks, 0, &mut |control| {
                if control.radio_state().is_some() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            })
            .is_break()
        })
    }

    pub fn control_ranges(&self, story: StoryRef) -> Vec<ControlRange> {
        self.collect_controls(story, ContentControl::clone)
    }

    pub fn borrowed_control_ranges(&self, story: StoryRef) -> Vec<ControlMatch<&ContentControl>> {
        self.collect_controls(story, std::convert::identity)
    }

    fn collect_controls<'doc, Control>(
        &'doc self,
        story: StoryRef,
        mut project: impl FnMut(&'doc ContentControl) -> Control,
    ) -> Vec<ControlMatch<Control>> {
        let mut ranges = Vec::new();
        if let Some(blocks) = self.story(story) {
            each_range(blocks, |container, range| ranges.push(range.at(story, container).map_control(&mut project)));
        }
        ranges
    }

    pub fn fillable_controls(&self) -> usize {
        let mut count = 0;
        for story in self.control_stories() {
            if let Some(blocks) = self.story(story) {
                each_range(blocks, |_, range| count += usize::from(range.control.lock.can_edit()));
            }
        }
        count
    }

    pub fn control_at(&self, point: &Pos) -> Option<ControlRange> {
        self.para_at(point)?;
        let mut blocks = self.story(point.story)?;
        let address = &point.path.0;
        let mut pending = Vec::new();
        let mut best: Option<(usize, InlineRange<'_>)> = None;
        for level in 0..=MAX_DEPTH {
            let prefix_len = 3 * level;
            let tail = &address[prefix_len..];
            pair_inline(blocks.iter().map(Arc::as_ref), &mut pending, |range| {
                if range.owns(tail, point.off)
                    && best.is_none_or(|(parent_len, parent)| parent_len < prefix_len || parent.open.key() <= range.open.key())
                {
                    best = Some((prefix_len, range));
                }
            });

            // A range stays in its own container. A sibling cell cannot
            // contain this point, although an ancestor can span its table.
            let [table, row, cell, ..] = tail else { break };
            let Some(next) = blocks
                .get(*table as usize)
                .and_then(|block| block.as_table())
                .and_then(|table| table.rows.get(*row as usize))
                .and_then(|row| row.cells.get(*cell as usize))
            else {
                break;
            };
            blocks = &next.blocks;
        }
        best.map(|(prefix_len, range)| range.at(point.story, &address[..prefix_len]).map_control(ContentControl::clone))
    }

    pub fn control_mut(&mut self, start: &Pos) -> Option<&mut ContentControl> {
        let para = self.para_mut(start.story, &start.path).ok()?;
        para.touch();
        let InlineObject::ControlStart { control } = para.object_at_mut(start.off)? else {
            return None;
        };
        Some(control)
    }

    pub fn control_text(&self, r: &ControlRange) -> String {
        let start = r.content_start();
        let mut result = String::new();
        for path in self.paths_between(&start, &r.end) {
            let Some(paragraph) = self.para(start.story, &path) else {
                continue;
            };
            let from = if path == start.path { start.off } else { 0 };
            let to = if path == r.end.path { from.max(r.end.off) } else { paragraph.len().max(from) };
            if !result.is_empty() {
                result.push('\n');
            }
            let Some(text) = paragraph.text.get(from..to) else {
                continue;
            };
            let before = paragraph.text.get(..from).unwrap_or_default().matches(OBJ).count();
            let mut pieces = text.split(OBJ);
            result.push_str(pieces.next().unwrap_or_default());
            let mut objects = paragraph.objects.iter().skip(before);
            for after_marker in pieces {
                if let Some(object) = objects.next() {
                    result.push_str(object.plain_text());
                }
                result.push_str(after_marker);
            }
        }
        result
    }

    pub fn has_unbalanced_controls(&self) -> bool {
        self.control_stories().filter_map(|story| self.story(story)).any(|blocks| {
            walk_lists(blocks, &mut Vec::new(), 0, &mut |_, blocks| {
                let mut depth = 0usize;
                visit_events(blocks, |event| {
                    if event.control().is_some() {
                        depth += 1;
                    } else {
                        let Some(next) = depth.checked_sub(1) else { return ControlFlow::Break(()) };
                        depth = next;
                    }
                    ControlFlow::Continue(())
                })?;
                if depth == 0 { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
            })
            .is_break()
        })
    }

    pub fn balance_controls(&mut self) -> usize {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut removed = self.balance_story_controls(StoryRef::Body);
        // Balance changes paragraphs and table wrappers, so the next part
        // key can be read between repairs without retaining every story key.
        let mut next = self.parts.first_key_value().map(|(&id, _)| id);
        while let Some(id) = next {
            removed += self.balance_story_controls(StoryRef::part(id));
            next = self.parts.range((Excluded(id), Unbounded)).next().map(|(&key, _)| key);
        }
        removed
    }

    fn balance_story_controls(&mut self, story: StoryRef) -> usize {
        let Some(blocks) = self.story(story) else { return 0 };
        let (mut markers, mut wraps) = (Vec::new(), Vec::new());
        orphans(blocks, &mut Vec::new(), 0, &mut markers, &mut wraps);
        self.remove_orphans(story, markers, wraps)
    }

    fn remove_orphans(&mut self, story: StoryRef, mut markers: Vec<(Path, usize)>, mut wraps: Vec<(Path, usize, bool)>) -> usize {
        // Work from the highest offsets and open indexes downwards.
        markers.sort_unstable();
        wraps.sort_by(|(a, n, _), (b, m, _)| a.cmp(b).then(m.cmp(n)));
        let mut removed = 0;
        for (path, byte) in markers.into_iter().rev() {
            if let Ok(para) = self.para_mut(story, &path) {
                removed += usize::from(para.delete(byte, byte.saturating_add(MARKER_BYTES)).is_ok());
            }
        }
        for (path, index, opens) in wraps {
            let Ok(table) = self.table_mut(story, &path) else {
                continue;
            };
            match opens {
                true if index < table.boundary.markers().open.len() => {
                    table.boundary.edit().open.remove(index);
                    removed += 1;
                }
                false if table.boundary.edit().end_markers.remove() => {
                    removed += 1;
                }
                _ => {}
            }
        }
        removed
    }

    pub(crate) fn kept_control_markers(&self, a: &Pos, b: &Pos) -> Vec<(Path, usize)> {
        let mut parents = BTreeMap::new();
        let mut kept = BTreeSet::new();
        let inside = |p: &Path, offset: usize| (p, offset) >= (&a.path, a.off) && (p, offset.saturating_add(MARKER_BYTES)) <= (&b.path, b.off);
        let _: Option<()> = self.find_paragraph_between(a, b, |route, para| {
            if !para.objects.iter().any(is_marker) {
                return None;
            }
            let path = Path(route.into());
            let pairs = parents.entry(path.parent().to_vec()).or_insert_with(|| {
                let mut pairs = BTreeMap::new();
                if let Some(blocks) = self.container(a.story, &path) {
                    let events = control_events(blocks);
                    match_events(&events, |first, second, _| {
                        let open = &events[first];
                        let close = &events[second];
                        let start = open.off().map(|offset| (open.block(), offset));
                        let end = close.off().map(|offset| (close.block(), offset));
                        if let Some(start) = start {
                            pairs.insert(start, end);
                        }
                        if let Some(end) = end {
                            pairs.insert(end, start);
                        }
                    });
                }
                pairs
            });
            for (off, marker) in para.objects_with_offsets() {
                if is_marker(marker)
                    && inside(&path, off)
                    && let Some(peer) = pairs.get(&(path.last(), off))
                {
                    if let Some((block, offset)) = *peer
                        && inside(&Path::at(path.parent(), path_index(block)), offset)
                    {
                        continue;
                    }
                    kept.insert((path.clone(), off));
                }
            }
            None
        });
        kept.into_iter().collect()
    }

    pub fn typing_pos(&self, p: &Pos) -> Pos {
        let Some(para) = self.para_at(p) else {
            return p.clone();
        };
        if !para.objects.iter().any(is_marker) {
            return p.clone();
        }
        let mut after_start = 0;
        let mut trailing_ends = Vec::new();
        for (byte, object) in para.objects_with_offsets() {
            if byte == after_start && matches!(object, InlineObject::ControlStart { control } if control.block) {
                after_start += MARKER_BYTES;
            }
            if p.off == para.len() && matches!(object, InlineObject::ControlEnd) {
                if trailing_ends.last().is_some_and(|&prev| prev + MARKER_BYTES != byte) {
                    trailing_ends.clear();
                }
                trailing_ends.push(byte);
            }
        }
        let mut typing = p.clone();
        if p.off < after_start && p.off.is_multiple_of(MARKER_BYTES) {
            typing.off = after_start;
            return typing;
        }
        if trailing_ends.last().is_some_and(|&end| end + MARKER_BYTES == p.off)
            && let Some(blocks) = self.story(p.story)
        {
            let mut block_ends = BTreeSet::new();
            each_range(blocks, |container, range| {
                if range.control.block && container == p.path.parent() && range.close.block == p.path.last() {
                    block_ends.insert(range.close.offset);
                }
            });
            for byte in trailing_ends.into_iter().rev() {
                if !block_ends.contains(&byte) {
                    break;
                }
                typing.off = byte;
            }
        }
        typing
    }
}

fn visit_controls(bl: &Blocks, level: usize, f: &mut impl FnMut(&ContentControl) -> ControlFlow<()>) -> ControlFlow<()> {
    if level > MAX_DEPTH {
        return ControlFlow::Continue(());
    }
    for block in bl {
        match block.as_ref() {
            Block::Text(para) => {
                for object in &para.objects {
                    if let InlineObject::ControlStart { control } = object {
                        f(control)?;
                    }
                }
            }
            Block::Grid(table) => {
                table.boundary.markers().open.iter().try_for_each(&mut *f)?;
                for row in &table.rows {
                    row.boundary.markers().open.iter().try_for_each(&mut *f)?;
                    for cell in &row.cells {
                        cell.boundary.markers().open.iter().try_for_each(&mut *f)?;
                        visit_controls(&cell.blocks, level + 1, f)?;
                    }
                }
            }
        }
    }
    ControlFlow::Continue(())
}

pub fn walk_controls(bl: &Blocks, f: &mut dyn FnMut(&ContentControl)) {
    let _ = visit_controls(bl, 0, &mut |control| {
        f(control);
        ControlFlow::Continue(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmatched_boundaries_remain_in_document_order() {
        let props = ContentControl::default();
        let open = |block| ControlEvent::open(ControlBoundary::Table { block }, &props);
        let close = |block| ControlEvent::close(ControlBoundary::Table { block });
        let events = [close(0), open(0), open(1), close(1), open(2)];
        assert_eq!(pair_events(&events), (vec![(2, 3, 1)], vec![0, 1, 4]));
    }

    #[test]
    fn serde_keeps_current_form_control_fields() {
        let props: ContentControl = serde_json::from_str(r#"{"tag":"radio","radio":{"form":7},"kind":{"type":"checkBox","checked":false,"checkedChar":"☒","checkedFont":"","uncheckedChar":"☐","uncheckedFont":""}}"#).unwrap();
        assert_eq!(props.radio_state().map(|state| state.group.form_id), Some(7));
        assert!(serde_json::to_value(&props).unwrap().get("formRaise").is_none());
        assert_eq!(ControlLock::from_flags(true, true).ooxml(), Some("sdtContentLocked"));
    }
}
