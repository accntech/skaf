//! List definitions, their independent instances, and ordered traversal.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::{
    DocError, free_id,
    props::{Align, CharProps},
    section::NumFormat,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LevelSuffix {
    Space,
    Nothing,
    #[default]
    Tab,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Level {
    // Label rendering
    pub text: String,
    pub format: NumFormat,
    pub chr: CharProps,
    pub suffix: LevelSuffix,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_format: Option<Box<CustomNumberFormat>>,

    // Layout in points
    pub align: Align,
    pub indent: f32,
    pub hanging: f32,
    /// Retain binary Word list metrics across reader and editor conversion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy: Option<LegacyLevel>,

    // Counter rules
    pub start: u32,
    pub legal: bool,
    pub restart: bool,
    /// When set, restart after this ancestor level (1-based).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restart_after: Option<u8>,

    // Office gallery metadata
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_code: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tentative: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LegacyLevel {
    pub active: bool,
    /// Original measurements in twentieths of a point.
    pub space: Option<u32>,
    pub indent: Option<i32>,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            text: String::from("%1."),
            format: NumFormat::Decimal,
            chr: CharProps::default(),
            suffix: LevelSuffix::default(),
            tab: None,
            picture: None,
            custom_format: None,
            align: Align::Left,
            indent: 36.,
            hanging: 18.,
            legacy: None,
            start: 1,
            legal: false,
            restart: true,
            restart_after: None,
            style: None,
            template_code: None,
            tentative: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomNumberFormat {
    pub pattern: Box<str>,
    #[serde(default)]
    pub has_fallback: bool,
}

impl CustomNumberFormat {
    pub const MAX_PATTERN_BYTES: usize = 1024;

    pub fn valid_pattern(value: &str) -> bool {
        value.len() <= Self::MAX_PATTERN_BYTES && value.chars().any(|c| !c.is_whitespace()) && value.chars().all(|c| !c.is_control())
    }

    fn append_label(&self, mut value: u32, output: &mut String) -> bool {
        let uppercase = match &*self.pattern {
            "α, β, γ, ..." => false,
            "Α, Β, Γ, ..." => true,
            _ => return false,
        };
        if value == 0 {
            return false;
        }
        let mut digits = [0; 8];
        let mut used = 0;
        while value != 0 {
            value -= 1;
            digits[used] = value % 24;
            used += 1;
            value /= 24;
        }
        let first = if uppercase { 'Α' } else { 'α' } as u32;
        for &index in digits[..used].iter().rev() {
            // Both alphabets skip one code point between rho and sigma.
            let scalar = first + index + u32::from(index > 16);
            if let Some(letter) = char::from_u32(scalar) {
                output.push(letter);
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AbstractNum {
    pub id: u32,
    pub levels: Vec<Level>,
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style_link: Option<String>,
    /// Stable list identity used by Office when matching definitions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nsid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmpl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multi_level_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explicit_levels: Option<[bool; 9]>,
    /// A section mark resets the sequence while preserving used overrides.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub restart_after_section_break: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Num {
    pub id: u32,
    pub abstract_id: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub level_overrides: Vec<(u8, Level)>,
    pub start_overrides: Vec<(u8, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Numbering {
    pub abstracts: Vec<AbstractNum>,
    pub nums: Vec<Num>,
    #[serde(rename = "durableIds", skip_serializing_if = "BTreeMap::is_empty")]
    pub durable_ids: BTreeMap<u32, u32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bullets: BTreeMap<u32, PictureBullet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_id: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PictureBullet {
    pub size: [f32; 2],
    pub media: Option<String>,
}

// A traversal can resolve both records through one lookup. Keep the first
// entry for duplicate IDs to agree with document lookups.
pub struct NumberingIndex<'a> {
    by_id: HashMap<u32, Instance<'a>>,
}

#[derive(Clone, Copy)]
struct Instance<'a> {
    record: &'a Num,
    template: Option<&'a AbstractNum>,
}

impl<'a> Instance<'a> {
    fn level(self, depth: u8) -> Option<&'a Level> {
        self.record.level(self.template, depth)
    }

    fn shows(self, depth: u8) -> bool {
        self.template.is_some() && self.level(level_index(depth) as u8).is_some()
    }
}

impl<'a> NumberingIndex<'a> {
    pub fn new(numbering: &'a Numbering) -> Self {
        let mut templates = HashMap::with_capacity(numbering.abstracts.len());
        for definition in &numbering.abstracts {
            templates.entry(definition.id).or_insert(definition);
        }
        let mut by_id = HashMap::with_capacity(numbering.nums.len());
        for (id, record) in numbering.original_definitions() {
            // Keep the first duplicate ID in both indexing paths.
            by_id.entry(id).or_insert_with(|| Instance { record, template: templates.get(&record.abstract_id).copied() });
        }
        Self { by_id }
    }

    fn instance(&self, id: u32) -> Option<Instance<'a>> {
        self.by_id.get(&id).copied()
    }

    pub fn num(&self, id: u32) -> Option<&'a Num> {
        let indexed = self.by_id.get(&id)?;
        Some(indexed.record)
    }

    pub fn abstract_of(&self, num: u32) -> Option<&'a AbstractNum> {
        self.instance(num)?.template
    }

    pub fn level(&self, num: u32, level: u8) -> Option<&'a Level> {
        self.instance(num)?.level(level)
    }

    pub fn shows_label(&self, num: u32, depth: u8) -> bool {
        self.instance(num).is_some_and(|found| found.shows(depth))
    }
}

impl Num {
    fn level<'a>(&'a self, template: Option<&'a AbstractNum>, depth: u8) -> Option<&'a Level> {
        let override_ = self.level_overrides.iter().find_map(|(index, format)| (*index == depth).then_some(format));
        override_.or_else(|| template?.levels.get(usize::from(depth)))
    }
}

/// Describe the selectable numbered lists and their label rules together.
macro_rules! list_presets {
    ($($kind:ident => $name:literal $(| $alias:literal)*, $suffix:literal, [$($format:ident),+];)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum NumberingPreset { $($kind,)+ }

        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(from = "SavedLabel", into = "SavedLabel")]
        pub enum ListKind {
            Marker(Option<char>),
            Ordered(NumberingPreset),
            Legal,
        }

        #[derive(Serialize, Deserialize)]
        #[serde(rename = "ListKind")]
        enum SavedLabel {
            #[serde(rename = "bullet")]
            Automatic,
            #[serde(rename = "bulletChar")]
            Symbol(char),
            $(#[serde(rename = $name)] $kind,)+
            #[serde(rename = "legal")]
            Hierarchical,
        }

        impl From<ListKind> for SavedLabel {
            fn from(kind: ListKind) -> Self {
                match kind {
                    ListKind::Marker(None) => Self::Automatic,
                    ListKind::Marker(Some(c)) => Self::Symbol(c),
                    ListKind::Legal => Self::Hierarchical,
                    ListKind::Ordered(style) => match style {
                        $(NumberingPreset::$kind => Self::$kind,)+
                    },
                }
            }
        }
        impl From<SavedLabel> for ListKind {
            fn from(label: SavedLabel) -> Self {
                match label {
                    SavedLabel::Automatic => Self::Bullet,
                    SavedLabel::Symbol(c) => Self::marker(c),
                    SavedLabel::Hierarchical => Self::Legal,
                    $(SavedLabel::$kind => Self::$kind,)+
                }
            }
        }

        #[allow(non_upper_case_globals)]
        impl ListKind {
            pub const Bullet: Self = Self::Marker(None);
            pub const fn marker(c: char) -> Self { Self::Marker(Some(c)) }
            $(pub const $kind: Self = Self::Ordered(NumberingPreset::$kind);)+
            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    "bullet" => Some(Self::Bullet),
                    "legal" | "multilevel" => Some(Self::Legal),
                    $($name $(| $alias)* => Some(Self::$kind),)+
                    token => {
                        let mut input = token.chars();
                        let symbol = input.next()?;
                        input.as_str().is_empty().then_some(Self::marker(symbol))
                    }
                }
            }

            pub fn is_bullet(self) -> bool {
                matches!(self, Self::Marker(_))
            }

            fn label_rule(self) -> Option<(&'static [NumFormat], char)> {
                match self {
                    $(Self::$kind => Some((&[$(NumFormat::$format),+], $suffix)),)+
                    Self::Marker(_) | Self::Legal => None,
                }
            }
        }
    };
}

list_presets! {
    Numbered => "numbered" | "number", '.', [Decimal, LowerLetter, LowerRoman];
    NumberedParen => "numberedParen", ')', [Decimal, LowerLetter, LowerRoman];
    Outline => "outline", '.', [UpperRoman, UpperLetter, Decimal, LowerLetter, LowerRoman, Decimal, Decimal, Decimal, Decimal];
    UpperLetter => "upperLetter", '.', [UpperLetter, LowerLetter, LowerRoman];
    LowerLetter => "lowerLetter", ')', [LowerLetter, LowerRoman, Decimal];
    LowerLetterDot => "lowerLetterDot", '.', [LowerLetter, LowerRoman, Decimal];
    LowerRoman => "lowerRoman", '.', [LowerRoman, LowerLetter, Decimal];
}

pub fn default_bullet(level: usize) -> char {
    const MARKS: [char; 3] = ['•', '○', '▪'];
    MARKS[level % MARKS.len()]
}

enum GalleryLabels {
    Bullet(Option<char>),
    Legal,
    Numbered { formats: &'static [NumFormat], suffix: char },
}

impl GalleryLabels {
    fn for_kind(kind: ListKind) -> Self {
        match kind {
            ListKind::Marker(glyph) => Self::Bullet(glyph),
            ListKind::Legal => Self::Legal,
            numbered => {
                let (formats, suffix) = numbered.label_rule().unwrap_or((&[NumFormat::Decimal], '.'));
                Self::Numbered { formats, suffix }
            }
        }
    }

    fn level(&self, index: usize) -> Level {
        let level = index + 1;
        let mut output = Level { indent: 36. * level as f32, ..Level::default() };
        output.text.clear();
        match *self {
            Self::Bullet(root) => {
                let mark = match (index, root) {
                    (0, Some(character)) => character,
                    _ => default_bullet(index),
                };
                output.format = NumFormat::Bullet;
                output.text.push(mark);
                let family = match mark {
                    '•' | '○' | '▪' => Some("Arial"),
                    '–' => None,
                    value if value.is_ascii() => None,
                    _ => Some("Segoe UI Symbol"),
                };
                output.chr.font = family.map(str::to_owned);
            }
            Self::Legal => {
                const LABELS: &str = "%1.%2.%3.%4.%5.%6.%7.%8.%9.";
                output.text.push_str(&LABELS[..3 * level]);
                output.indent = 18. + 25. * index as f32;
                output.hanging = 18. + 7. * index as f32;
            }
            Self::Numbered { formats, suffix } => {
                output.format = formats[index % formats.len()];
                output.text.extend(['%', char::from(b'0' + level as u8), suffix]);
            }
        }
        output
    }
}

pub fn levels_for(kind: ListKind) -> Vec<Level> {
    let labels = GalleryLabels::for_kind(kind);
    (0..DEPTH).map(|index| labels.level(index)).collect()
}

impl Numbering {
    pub fn num(&self, id: u32) -> Option<&Num> {
        self.original_definitions().find_map(|(key, record)| if key == id { Some(record) } else { None })
    }

    fn original_definitions(&self) -> impl Iterator<Item = (u32, &Num)> {
        self.nums.iter().map(|record| (record.id, record))
    }

    fn instance(&self, id: u32) -> Option<Instance<'_>> {
        self.num(id).map(|record| Instance { record, template: self.abstracts.iter().find(|entry| entry.id == record.abstract_id) })
    }

    pub fn abstract_of(&self, num: u32) -> Option<&AbstractNum> {
        self.instance(num)?.template
    }

    pub fn shows_label(&self, num: u32, level: u8) -> bool {
        self.instance(num).is_some_and(|found| found.shows(level))
    }

    pub fn level(&self, num: u32, level: u8) -> Option<&Level> {
        self.instance(num)?.level(level)
    }

    pub fn add_list(&mut self, kind: ListKind) -> u32 {
        match self.try_add_list(kind) {
            Ok(id) => id,
            Err(problem) => {
                log::error!("add_list: {problem}");
                0
            }
        }
    }

    pub fn try_add_list(&mut self, kind: ListKind) -> crate::Result<u32> {
        let reserved = self.definition_ids()?;
        Ok(self.install_definition(reserved, None, levels_for(kind)))
    }

    pub fn try_add_levels(&mut self, name: Option<String>, levels: Vec<Level>) -> crate::Result<u32> {
        let reserved = self.definition_ids()?;
        Ok(self.install_definition(reserved, name, levels))
    }

    fn definition_ids(&self) -> crate::Result<(u32, u32)> {
        let occupied = self.abstracts.iter().map(|entry| entry.id);
        free_id(occupied.clone().max(), occupied, 0).zip(self.free_num_id()).ok_or_else(|| DocError::Invalid("no free list id".into()))
    }

    fn install_definition(&mut self, (template, instance): (u32, u32), name: Option<String>, levels: Vec<Level>) -> u32 {
        self.abstracts.push(AbstractNum { id: template, levels, name, ..AbstractNum::default() });
        self.nums.push(Num { id: instance, abstract_id: template, ..Num::default() });
        instance
    }

    fn free_num_id(&self) -> Option<u32> {
        let ids = self.nums.iter().map(|entry| entry.id);
        free_id(ids.clone().max(), ids, 1)
    }

    pub fn restart(&mut self, num: u32) -> Option<u32> {
        let id = self.free_num_id()?;
        let source = self.instance(num)?;
        // Restart from the effective level starts. The prior instance's
        // start overrides are superseded and need no copy.
        let mut next =
            Num { id, abstract_id: source.record.abstract_id, level_overrides: source.record.level_overrides.clone(), start_overrides: Vec::new() };
        if source.template.is_some() {
            for index in 0..DEPTH as u8 {
                if let Some(rule) = source.level(index) {
                    next.start_overrides.push((index, rule.start));
                }
            }
        }
        self.nums.push(next);
        Some(id)
    }

    pub fn find_kind(&self, kind: ListKind) -> Option<u32> {
        let sample = GalleryLabels::for_kind(kind).level(0);
        let lookup = NumberingIndex::new(self);
        self.nums.iter().map(|entry| entry.id).find(|&id| {
            let first = lookup.abstract_of(id).and_then(|list| list.levels.first());
            first.is_some_and(|first| first.custom_format.is_none() && first.format == sample.format && first.text == sample.text)
        })
    }
}

/// List traversal scoped to one story. Each concrete list can apply its first
/// start override to the sequence it shares with other uses of its template.
#[derive(Clone, Debug, Default)]
pub struct Counters {
    sequences: HashMap<u32, Sequence>,
    consumed: HashMap<u32, StartClaims>,
}

const DEPTH: usize = 9;

#[derive(Clone, Debug, Default)]
struct Sequence {
    slots: [Slot; DEPTH],
    displayed: Vec<(usize, Displayed)>,
}

#[derive(Clone, Debug, Default, Copy)]
enum Slot {
    #[default]
    Empty,
    Restart(u32),
    At(u32),
}

enum LevelTransition {
    Keep,
    Count(u32),
    Restart(Option<u32>),
}

#[derive(Clone, Copy, Debug, Default)]
struct StartClaims(u16);

impl StartClaims {
    fn take(&mut self, num: &Num, index: usize) -> Option<u32> {
        if claim(&mut self.0, index) { num.start_at(index) } else { None }
    }
}

impl Slot {
    fn value(self) -> Option<u32> {
        if let Self::At(value) = self { Some(value) } else { None }
    }

    fn next(self) -> Option<u32> {
        match self {
            Self::At(value) => Some(value.saturating_add(1)),
            Self::Restart(value) => Some(value),
            Self::Empty => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Displayed {
    number: Option<String>,
    references: References,
}

impl Sequence {
    fn display(&self, index: usize) -> Option<&Displayed> {
        self.displayed.iter().find_map(|(key, value)| (*key == index).then_some(value))
    }

    fn update(&mut self, index: usize, new: Displayed) {
        if let Some((_, old)) = self.displayed.iter_mut().find(|(key, _)| *key == index) {
            *old = new;
        } else {
            self.displayed.push((index, new));
        }
    }
}

impl Num {
    fn start_at(&self, level: usize) -> Option<u32> {
        self.start_overrides.iter().find_map(|&(index, start)| (usize::from(index) == level).then_some(start))
    }
}

fn level_index(level: u8) -> usize {
    usize::from(level).min(DEPTH - 1)
}

fn claim(mask: &mut u16, index: usize) -> bool {
    let bit = 1u16 << index;
    let first = *mask & bit == 0;
    *mask |= bit;
    first
}

impl Counters {
    fn read(&self, id: u32) -> [Option<u32>; DEPTH] {
        self.sequences.get(&id).map(|sequence| sequence.slots.map(Slot::value)).unwrap_or_default()
    }

    pub fn values(&self, numbering: &Numbering, num: u32) -> Option<[u32; DEPTH]> {
        Some(self.read(numbering.abstract_of(num)?.id).map(Option::unwrap_or_default))
    }

    pub fn values_indexed(&self, numbering: &NumberingIndex<'_>, num: u32) -> Option<[u32; DEPTH]> {
        Some(self.read(numbering.abstract_of(num)?.id).map(Option::unwrap_or_default))
    }

    pub fn counted_values_indexed(&self, numbering: &NumberingIndex<'_>, num: u32) -> [Option<u32>; DEPTH] {
        numbering.abstract_of(num).map(|list| self.read(list.id)).unwrap_or_default()
    }

    pub fn next_label(&mut self, numbering: &Numbering, num: u32, level: u8) -> Option<(String, Level)> {
        let found = numbering.instance(num)?;
        self.advance(found.record, found.template?, level_index(level))
    }

    pub fn next_label_indexed(&mut self, numbering: &NumberingIndex<'_>, num: u32, level: u8) -> Option<(String, Level)> {
        let found = numbering.instance(num)?;
        self.advance(found.record, found.template?, level_index(level))
    }

    pub fn section_break(&mut self, numbering: &Numbering) {
        for list in &numbering.abstracts {
            if list.restart_after_section_break {
                self.sequences.remove(&list.id);
            }
        }
    }

    fn advance(&mut self, num: &Num, list: &AbstractNum, active: usize) -> Option<(String, Level)> {
        let definition = |index: usize| num.level(Some(list), index as u8);
        let selected = definition(active)?;
        let seq = self.sequences.entry(list.id).or_default();
        let consumed = self.consumed.entry(num.id).or_default();
        let mut discard = 0u16;
        for (index, slot) in seq.slots.iter_mut().enumerate() {
            use std::cmp::Ordering::{Equal, Greater, Less};
            let transition = match index.cmp(&active) {
                Less if matches!(slot, Slot::At(_)) => LevelTransition::Keep,
                Less | Equal => {
                    let value = consumed
                        .take(num, index)
                        .or_else(|| slot.next())
                        .unwrap_or_else(|| list.levels.get(index).or_else(|| definition(index)).map_or(1, |level| level.start));
                    LevelTransition::Count(value)
                }
                Greater => match definition(index) {
                    Some(rule) if !rule.restart || rule.restart_after.is_some_and(|parent| usize::from(parent) <= active) => LevelTransition::Keep,
                    child => LevelTransition::Restart(num.start_at(index).or_else(|| child.map(|rule| rule.start))),
                },
            };
            match transition {
                LevelTransition::Keep => {}
                LevelTransition::Count(value) => *slot = Slot::At(value),
                LevelTransition::Restart(start) => {
                    *slot = start.map_or(Slot::Empty, Slot::Restart);
                    discard |= 1 << index;
                }
            }
        }
        seq.displayed.retain(|(index, _)| discard & (1 << index) == 0);
        let bullet = selected.format == NumFormat::Bullet;
        let text = if bullet { selected.text.clone() } else { render_label(definition, selected, &seq.slots) };
        let display = if selected.format == NumFormat::None {
            Displayed::default()
        } else {
            Displayed { number: (!bullet).then(|| text.clone()), references: References::scan(&selected.text) }
        };
        seq.update(active, display);
        Some((text, selected.clone()))
    }

    pub fn started(&self, numbering: &Numbering, num: u32) -> Option<[bool; DEPTH]> {
        let mut flags = [false; DEPTH];
        if let Some(seq) = self.sequences.get(&numbering.abstract_of(num)?.id) {
            for (index, display) in &seq.displayed {
                flags[*index] = display.number.is_some();
            }
        }
        Some(flags)
    }

    pub fn current_label(&self, numbering: &Numbering, num: u32, level: u8) -> Option<String> {
        let found = numbering.instance(num)?;
        let (instance, list) = (found.record, found.template?);
        let index = level_index(level);
        let sequence = self.sequences.get(&list.id);
        if let Some(display) = sequence.and_then(|seq| seq.display(index)) {
            return display.number.clone();
        }
        let definition = |index: usize| instance.level(Some(list), index as u8);
        let selected = definition(index)?;
        let slots = sequence.map(|seq| &seq.slots).unwrap_or(&[Slot::Empty; DEPTH]);
        (!matches!(selected.format, NumFormat::None | NumFormat::Bullet)).then(|| render_label(definition, selected, slots))
    }

    pub fn current_template_levels(&self, numbering: &Numbering, num: u32, level: u8) -> Vec<usize> {
        let index = level_index(level);
        let previous = numbering.abstract_of(num).and_then(|list| self.sequences.get(&list.id)).and_then(|seq| seq.display(index));
        if let Some(previous) = previous {
            return previous.references.levels().collect();
        }
        numbering.level(num, index as u8).map_or_else(Vec::new, |definition| template_levels(&definition.text))
    }

    pub fn subset(&self, numbering: &NumberingIndex<'_>, nums: &[u32]) -> Self {
        let mut output = Self::default();
        for &num in nums {
            let Some(definition) = numbering.abstract_of(num) else { continue };
            if let std::collections::hash_map::Entry::Vacant(entry) = output.sequences.entry(definition.id)
                && let Some(source) = self.sequences.get(&definition.id)
            {
                entry.insert(source.clone());
            }
            if let Some(consumed) = self.consumed.get(&num) {
                output.consumed.insert(num, *consumed);
            }
        }
        output
    }
}

enum Fragment {
    Text(char),
    Number(usize),
}

fn fragments(template: &str) -> impl Iterator<Item = Fragment> + '_ {
    let mut input = template.chars().take(64).peekable();
    std::iter::from_fn(move || {
        let first = input.next()?;
        if first == '%'
            && let Some(digit) = input.next_if(|c| ('1'..='9').contains(c))
        {
            return Some(Fragment::Number(usize::from(digit as u8 - b'1')));
        }
        Some(Fragment::Text(first))
    })
}

pub fn template_levels(text: &str) -> Vec<usize> {
    References::scan(text).levels().collect()
}

#[derive(Clone, Copy, Debug, Default)]
struct References {
    order: [u8; DEPTH],
    len: u8,
}

impl References {
    fn scan(template: &str) -> Self {
        let mut result = Self::default();
        let mut seen = 0;
        for fragment in fragments(template) {
            if let Fragment::Number(index) = fragment
                && claim(&mut seen, index)
            {
                result.order[usize::from(result.len)] = index as u8;
                result.len += 1;
            }
        }
        result
    }

    fn levels(&self) -> impl Iterator<Item = usize> + '_ {
        self.order[..usize::from(self.len)].iter().copied().map(usize::from)
    }
}

fn render_label<'a>(lookup: impl Fn(usize) -> Option<&'a Level>, active: &Level, slots: &[Slot; DEPTH]) -> String {
    let mut result = String::with_capacity(active.text.len().min(32));
    let mut numbers: [Option<String>; DEPTH] = Default::default();
    for fragment in fragments(&active.text) {
        match fragment {
            Fragment::Text(c) => result.push(c),
            Fragment::Number(index) => {
                result.push_str(numbers[index].get_or_insert_with(|| {
                    let definition = lookup(index);
                    let value = slots[index].value().unwrap_or_else(|| definition.map_or(1, |level| level.start));
                    let original = definition.map_or(NumFormat::Decimal, |level| level.format);
                    let mut buffer = String::new();
                    if !active.legal
                        && let Some(custom) = definition.and_then(|level| level.custom_format.as_deref())
                        && custom.append_label(value, &mut buffer)
                    {
                        return buffer;
                    }
                    let format =
                        if active.legal && !matches!(original, NumFormat::DecimalZero | NumFormat::None) { NumFormat::Decimal } else { original };
                    if value > 999_999 && matches!(format, NumFormat::CardinalText | NumFormat::OrdinalText) { buffer } else { format.format(value) }
                }));
                if result.len() > 256 {
                    break;
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(kind: ListKind) -> (Numbering, u32) {
        let mut definitions = Numbering::default();
        let id = definitions.try_add_list(kind).unwrap();
        (definitions, id)
    }

    fn format(kind: NumFormat, text: &str, start: u32) -> Level {
        Level { format: kind, text: text.to_owned(), start, ..Level::default() }
    }

    fn next(cursor: &mut Counters, list: &Numbering, id: u32, depth: u8) -> String {
        cursor.next_label(list, id, depth).unwrap().0
    }

    fn expect(list: &Numbering, steps: &[(u32, u8, &str)]) -> Counters {
        let mut cursor = Counters::default();
        for &(id, depth, expected) in steps {
            assert_eq!(next(&mut cursor, list, id, depth), expected, "step {id}/{depth}");
        }
        cursor
    }

    #[test]
    fn numbering_styles_and_restart_use_expected_text() {
        let (mut lists, base) = list(ListKind::Numbered);
        let restart = lists.restart(base).unwrap();
        let bullets = lists.try_add_list(ListKind::Bullet).unwrap();
        assert_eq!(lists.find_kind(ListKind::Bullet), Some(bullets));
        let mut cursor = expect(
            &lists,
            &[
                (base, 0, "1."),
                (base, 0, "2."),
                (base, 1, "a."),
                (base, 1, "b."),
                (base, 0, "3."),
                (base, 1, "a."),
                (restart, 0, "1."),
                (bullets, 0, "•"),
            ],
        );
        assert!(cursor.next_label(&lists, 999, 0).is_none());
        let (lists, legal) = list(ListKind::Legal);
        expect(&lists, &[(legal, 0, "1."), (legal, 1, "1.1."), (legal, 2, "1.1.1."), (legal, 1, "1.2.")]);
    }

    #[test]
    fn zero_starts_are_values_and_inherit_into_deeper_levels() {
        for (default, override_, expected) in [(0, None, 0), (5, Some(0), 0), (5, Some(1), 1), (1, Some(0), 0)] {
            let (mut lists, id) = list(ListKind::Numbered);
            lists.abstracts[0].levels[0] = format(NumFormat::Decimal, "Item %1.", default);
            lists.nums[0].start_overrides = override_.into_iter().map(|value| (0, value)).collect();
            let mut cursor = Counters::default();
            for step in 0..4 {
                assert_eq!(next(&mut cursor, &lists, id, 0), format!("Item {}.", step + expected));
            }
        }
        let (mut lists, id) = list(ListKind::Legal);
        lists.abstracts[0].levels[0].start = 7;
        lists.nums[0].start_overrides = vec![(0, 0)];
        let index = NumberingIndex::new(&lists);
        let mut cursor = Counters::default();
        assert_eq!(cursor.counted_values_indexed(&index, id)[0], None);
        assert_eq!(cursor.current_label(&lists, id, 1).as_deref(), Some("7.1."));
        assert_eq!(cursor.next_label_indexed(&index, id, 1).unwrap().0, "0.1.");
        assert_eq!(cursor.counted_values_indexed(&index, id)[0], Some(0));
    }

    #[test]
    fn label_expansion_obeys_character_and_spelling_budgets() {
        let cases = [
            (NumFormat::CardinalText, false, "%1", "Nine Hundred Ninety-Nine Thousand Nine Hundred Ninety-Nine", ""),
            (NumFormat::OrdinalText, false, "%1", "Nine Hundred Ninety-Nine Thousand Nine Hundred Ninety-Ninth", ""),
            (NumFormat::Decimal, false, "%1", "999999", "1000000"),
            (NumFormat::CardinalText, true, "%1", "999999", "1000000"),
            (NumFormat::OrdinalText, false, "[%1]", "[Nine Hundred Ninety-Nine Thousand Nine Hundred Ninety-Ninth]", "[]"),
        ];
        for (kind, use_decimal, pattern, at_limit, over_limit) in cases {
            let (mut lists, id) = list(ListKind::Numbered);
            let level = &mut lists.abstracts[0].levels[0];
            *level = format(kind, pattern, 999_999);
            level.legal = use_decimal;
            let cursor = expect(&lists, &[(id, 0, at_limit), (id, 0, over_limit)]);
            assert_eq!(cursor.current_label(&lists, id, 0).as_deref(), Some(over_limit));
            assert_eq!(cursor.values(&lists, id).unwrap()[0], 1_000_000);
        }
        let (mut lists, id) = list(ListKind::Numbered);
        for kind in [NumFormat::UpperRoman, NumFormat::Decimal] {
            lists.nums[0].level_overrides = vec![(0, format(kind, &"%1".repeat(30_000), u32::MAX))];
            lists.nums[0].start_overrides = vec![(0, u32::MAX)];
            let mut cursor = Counters::default();
            let label = next(&mut cursor, &lists, id, 0);
            assert!(label.len() <= 512);
            assert!(label.starts_with(if kind == NumFormat::UpperRoman { "MMMM" } else { "4294967295" }));
            let before = cursor.values(&lists, id);
            assert!(cursor.started(&lists, id).unwrap()[0]);
            assert_eq!(cursor.current_label(&lists, id, 0).as_deref(), Some(label.as_str()));
            assert_eq!(cursor.values(&lists, id), before);
        }
        assert_eq!(template_levels(&"%1%9".repeat(30_000)), [0, 8]);
        assert_eq!(template_levels("%0 %2. %9 %2"), [1, 8]);
        lists.nums[0].level_overrides.clear();
        lists.nums[0].start_overrides.clear();
        lists.abstracts[0].levels[0].text = "%0 %1.".into();
        expect(&lists, &[(id, 0, "%0 1.")]);
    }

    #[test]
    fn visible_labels_distinguish_literals_and_last_rendered_instances() {
        let (mut lists, id) = list(ListKind::Numbered);
        lists.nums[0].level_overrides = [(0, NumFormat::None, "RESPONSE:"), (1, NumFormat::None, "[%2]"), (2, NumFormat::Decimal, "%2.%3")]
            .into_iter()
            .map(|(i, kind, text)| (i, format(kind, text, 1)))
            .collect();
        lists.nums[0].level_overrides[2].1.legal = true;
        assert!(lists.shows_label(id, 0));
        expect(&lists, &[(id, 0, "RESPONSE:"), (id, 1, "[]"), (id, 2, ".1"), (id, 2, ".2"), (id, 1, "[]"), (id, 2, ".1")]);

        lists.nums[0].level_overrides = vec![(1, format(NumFormat::Decimal, "", 1)), (2, format(NumFormat::DecimalZero, "%2.%3", 1))];
        expect(&lists, &[(id, 1, ""), (id, 2, "1.01"), (id, 2, "1.02"), (id, 1, ""), (id, 2, "2.01"), (id, 0, "2.")]);
        assert_eq!(lists.level(id, 2).unwrap().format, NumFormat::DecimalZero);

        lists.nums[0].level_overrides.clear();
        lists.abstracts[0].levels[0].text = "Clause %1.".into();
        let alternative = lists.restart(id).unwrap();
        lists.nums[1].level_overrides = vec![(0, format(NumFormat::Decimal, "Part %1.%2.", 1)), (1, format(NumFormat::LowerLetter, "(%2)", 1))];
        let cursor = expect(&lists, &[(id, 0, "Clause 1."), (alternative, 1, "(a)")]);
        assert_eq!(cursor.current_label(&lists, alternative, 0).as_deref(), Some("Clause 1."));
        assert_eq!(cursor.current_template_levels(&lists, alternative, 0), [0]);
        assert_eq!(cursor.started(&lists, alternative).unwrap()[..2], [true, true]);
    }

    #[test]
    fn abstract_and_instance_start_values_obey_the_triggering_level() {
        let (mut lists, shared) = list(ListKind::Numbered);
        lists.abstracts[0].levels[0].start = 5;
        let variant = lists.restart(shared).unwrap();
        lists.nums[1].level_overrides = vec![(0, format(NumFormat::UpperLetter, "%1.", 3))];
        for (override_, labels) in [(None, ["5.", "F.", "G.", "8.", "I."]), (Some(3), ["5.", "C.", "D.", "5.", "F."])] {
            lists.nums[1].start_overrides = override_.into_iter().map(|value| (0, value)).collect();
            let steps: Vec<_> = [shared, variant, variant, shared, variant].into_iter().zip(labels).map(|(id, text)| (id, 0, text)).collect();
            expect(&lists, &steps);
        }
        lists.nums[1].start_overrides.clear();
        expect(&lists, &[(variant, 0, "E."), (variant, 0, "F."), (shared, 0, "7."), (variant, 0, "H.")]);

        lists.abstracts[0].levels[0].start = 1;
        lists.abstracts[0].levels[1] = format(NumFormat::UpperLetter, "%2)", 5);
        for (an_override, own_level, itinerary, labels) in [
            (None, true, [1, 3, 3, 1, 3], ["1.", "C)", "D)", "2.", "C)"]),
            (Some(3), true, [1, 3, 3, 1, 3], ["1.", "C)", "D)", "2.", "C)"]),
            (Some(7), false, [1, 3, 3, 1, 3], ["1.", "G)", "H)", "2.", "G)"]),
            (None, true, [3, 3, 1, 3, 9], ["E)", "F)", "2.", "C)", ""]),
            (None, true, [0, 3, 3, 0, 3], ["1.", "E)", "F)", "2.", "E)"]),
            (None, true, [1, 2, 3, 1, 2], ["1.", "C)", "D)", "2.", "C)"]),
        ] {
            lists.nums[1].level_overrides = own_level.then(|| (1, format(NumFormat::UpperLetter, "%2)", 3))).into_iter().collect();
            lists.nums[1].start_overrides = an_override.into_iter().map(|value| (1, value)).collect();
            let steps: Vec<_> = itinerary
                .into_iter()
                .zip(labels)
                .filter_map(|(code, label)| (code < 4).then_some((if code % 2 == 1 { variant } else { shared }, code / 2, label)))
                .collect();
            expect(&lists, &steps);
        }
    }

    #[test]
    fn first_deep_item_initializes_unseen_ancestor_values() {
        let (mut lists, id) = list(ListKind::Legal);
        let usual = ["%1.", "%1.%2.", "%1.%2.%3."];
        let examples: &[(_, _, _, &[u8], &[&str])] = &[
            ([1, 1, 1], usual, None, &[1, 1, 0, 0], &["1.1.", "1.2.", "2.", "3."]),
            ([10, 1, 1], usual, None, &[1, 1, 1, 1, 0, 0], &["10.1.", "10.2.", "10.3.", "10.4.", "11.", "12."]),
            ([1, 1, 1], ["%1.", "(%2)", usual[2]], None, &[1, 1, 0, 0], &["(1)", "(2)", "2.", "3."]),
            ([1, 1, 1], usual, None, &[2, 1, 0, 1], &["1.1.1.", "1.2.", "2.", "2.1."]),
            ([1, 1, 1], [usual[0], usual[1], "(%3)"], None, &[2, 1, 0], &["(1)", "1.2.", "2."]),
            ([1, 1, 1], usual, None, &[0, 2, 1, 0], &["1.", "1.1.1.", "1.2.", "2."]),
            ([1, 1, 1], usual, Some(10), &[1, 1, 0], &["10.1.", "10.2.", "11."]),
            ([1, 1, 1], usual, Some(5), &[1, 0, 1], &["5.1.", "6.", "6.1."]),
            ([1, 1, 1], usual, None, &[1, 1, 0, 1, 1, 0, 2], &["1.1.", "1.2.", "2.", "2.1.", "2.2.", "3.", "3.1.1."]),
        ];
        for &(start, template, override_, depths, labels) in examples {
            lists.abstracts[0].levels = start.into_iter().zip(template).map(|(value, text)| format(NumFormat::Decimal, text, value)).collect();
            lists.nums[0].start_overrides = override_.into_iter().map(|value| (0, value)).collect();
            let steps: Vec<_> = depths.iter().zip(labels).map(|(&depth, &label)| (id, depth, label)).collect();
            expect(&lists, &steps);
        }
    }

    #[test]
    fn ancestor_reset_can_keep_some_descendants_and_restart_others() {
        let (mut lists, chapter) = list(ListKind::Legal);
        let variant = lists.restart(chapter).unwrap();
        expect(
            &lists,
            &[
                (chapter, 0, "1."),
                (chapter, 0, "2."),
                (chapter, 1, "2.1."),
                (chapter, 2, "2.1.1."),
                (chapter, 3, "2.1.1.1."),
                (variant, 4, "2.1.1.1.1."),
                (variant, 4, "2.1.1.1.2."),
                (chapter, 0, "3."),
                (chapter, 1, "3.1."),
            ],
        );
        let levels = &mut lists.abstracts[0].levels;
        levels[1].restart = false;
        levels[2].restart_after = Some(1);
        levels[2].text = "(%3)".into();
        let steps = [0, 1, 2, 1, 2, 0, 1, 2].into_iter().zip(["1.", "1.1.", "(1)", "1.2.", "(2)", "2.", "2.3.", "(1)"]);
        expect(&lists, &steps.map(|(level, label)| (chapter, level, label)).collect::<Vec<_>>());
    }

    #[test]
    fn east_asian_formats_and_legal_decimal_spans_can_coexist() {
        let (mut lists, id) = list(ListKind::Numbered);
        for (index, text) in ["第%1章", "%2、", "%1.%2.%3", "（%4）"].into_iter().enumerate() {
            lists.abstracts[0].levels[index] = format(NumFormat::ChineseCounting, text, 1);
        }
        lists.abstracts[0].levels[2].legal = true;
        let mut cursor = expect(&lists, &[(id, 0, "第一章"), (id, 1, "一、"), (id, 1, "二、"), (id, 1, "三、"), (id, 2, "1.3.1"), (id, 3, "（一）")]);
        for _ in 2..=10 {
            next(&mut cursor, &lists, id, 3);
        }
        assert_eq!(next(&mut cursor, &lists, id, 3), "（十一）");
        assert_eq!(next(&mut cursor, &lists, id, 0), "第二章");
    }

    #[test]
    fn section_restart_preserves_consumed_overrides_and_unflagged_lists() {
        let (mut lists, reset) = list(ListKind::Numbered);
        lists.abstracts[0].restart_after_section_break = true;
        let always = lists.try_add_levels(None, vec![format(NumFormat::Decimal, "(%1)", 1)]).unwrap();
        let five = lists.restart(reset).unwrap();
        lists.nums.last_mut().unwrap().start_overrides = vec![(0, 5)];
        let mut cursor = expect(&lists, &[(reset, 0, "1."), (reset, 0, "2."), (always, 0, "(1)"), (reset, 1, "a.")]);
        cursor.section_break(&lists);
        assert_eq!(cursor.values(&lists, reset), Some([0; 9]));
        assert_eq!(next(&mut cursor, &lists, always, 0), "(2)");
        assert_eq!(next(&mut cursor, &lists, reset, 1), "a.");
        assert_eq!(cursor.values(&lists, reset).unwrap()[..2], [1, 1]);
        assert_eq!(next(&mut cursor, &lists, reset, 0), "2.");
        assert_eq!(next(&mut cursor, &lists, five, 0), "5.");
        cursor.section_break(&lists);
        assert_eq!(next(&mut cursor, &lists, five, 0), "1.");
    }

    #[test]
    fn restart_retains_local_templates_and_replay_uses_only_requested_state() {
        let (mut lists, roman) = list(ListKind::Numbered);
        let local = Level { indent: 90., hanging: 40., ..format(NumFormat::UpperRoman, "Part %1", 5) };
        lists.nums[0].level_overrides.push((0, local.clone()));
        let copy = lists.restart(roman).unwrap();
        assert_eq!(lists.num(copy).unwrap().level_overrides, [(0, local.clone())]);
        assert_eq!(lists.level(copy, 0), Some(&local));
        expect(&lists, &[(copy, 0, "Part V")]);

        let unrelated: Vec<_> = (0..25).map(|_| lists.add_list(ListKind::Numbered)).collect();
        let target = lists.add_list(ListKind::Numbered);
        let restart = lists.restart(target).unwrap();
        let mut cursor = expect(&lists, &[(target, 0, "1."), (target, 0, "2.")]);
        for id in unrelated {
            next(&mut cursor, &lists, id, 0);
        }
        let index = NumberingIndex::new(&lists);
        for (requested, seen, expected) in [(target, 1, "3."), (restart, 0, "1.")] {
            let mut subset = cursor.subset(&index, &[requested]);
            assert_eq!((subset.sequences.len(), subset.consumed.len()), (1, seen));
            assert_eq!(subset.next_label_indexed(&index, requested, 0).unwrap().0, expected);
            if requested == target {
                assert_eq!(next(&mut subset, &lists, requested, 0), "4.");
            }
        }
        let blank = cursor.subset(&index, &[]);
        assert!(blank.sequences.is_empty() && blank.consumed.is_empty());
    }

    #[test]
    fn indexed_lookup_uses_first_entries_and_requires_an_abstract_for_counting() {
        let (mut lists, assigned) = list(ListKind::Numbered);
        let original = lists.abstracts[0].id;
        lists.abstracts.push(AbstractNum { id: original, levels: levels_for(ListKind::Bullet), ..Default::default() });
        lists.abstracts.push(AbstractNum { id: 8, ..Default::default() });
        let own = format(NumFormat::Decimal, "own %1", 0);
        for (id, abstract_id, parts) in
            [(0, original, vec![]), (assigned, 8, vec![]), (2, 99, vec![(0, own.clone())]), (3, 8, vec![(0, own), (0, Level::default())])]
        {
            lists.nums.push(Num { id, abstract_id, level_overrides: parts, ..Default::default() });
        }
        let index = NumberingIndex::new(&lists);
        for id in [0, assigned, 2, 3, 7, 99, u32::MAX] {
            assert_eq!(index.num(id), lists.num(id));
            assert_eq!(index.abstract_of(id), lists.abstract_of(id));
            for depth in [0, 1, 2, 8, 9, u8::MAX] {
                assert_eq!(index.level(id, depth), lists.level(id, depth));
                assert_eq!(index.shows_label(id, depth), lists.shows_label(id, depth));
            }
        }
        assert_eq!(index.level(3, 0).unwrap().start, 0);
        assert!(index.level(2, 0).is_some());
        assert!(!index.shows_label(2, 0));
    }

    #[test]
    fn indexed_and_linear_traversal_agree_over_mixed_levels_and_restarts() {
        let (mut lists, primary) = list(ListKind::Legal);
        let restart = lists.restart(primary).unwrap();
        let bullets = lists.add_list(ListKind::Bullet);
        let literal = lists.add_list(ListKind::Numbered);
        lists.nums[0].start_overrides = vec![(1, 5), (1, 99)];
        lists.nums[1].start_overrides = vec![(0, 9), (2, 0)];
        let mut legal = format(NumFormat::UpperRoman, "%1.%2.%3.", 1);
        legal.legal = true;
        lists.nums[1].level_overrides = vec![(2, legal), (2, format(NumFormat::None, "ignored duplicate", 1))];
        let levels = &mut lists.abstracts[0].levels;
        levels[0].start = 0;
        levels[1].restart_after = Some(1);
        levels[2].restart = false;
        levels[3].format = NumFormat::DecimalZero;
        let end = &mut lists.abstracts.last_mut().unwrap().levels[0];
        *end = format(NumFormat::None, "RESPONSE: %1", 1);
        end.legal = true;
        let events = [
            (primary, 2),
            (primary, 0),
            (primary, 1),
            (primary, 2),
            (primary, 1),
            (restart, 2),
            (restart, 0),
            (primary, 2),
            (primary, 3),
            (bullets, 0),
            (literal, 0),
            (primary, 255),
            (999, 0),
        ];
        let index = NumberingIndex::new(&lists);
        let mut indexed = Counters::default();
        let mut linear = Counters::default();
        for (id, depth) in events.into_iter().cycle().take(120) {
            assert_eq!(indexed.next_label_indexed(&index, id, depth), linear.next_label(&lists, id, depth), "{id}/{depth}");
            for list in [primary, restart, bullets, literal, 999] {
                assert_eq!(indexed.values_indexed(&index, list), linear.values(&lists, list));
            }
        }
        assert!(index.shows_label(literal, 0));
        let last = indexed.next_label_indexed(&index, literal, 0).unwrap();
        assert_eq!(last.0, "RESPONSE: ");
        assert_eq!(indexed.current_label(&lists, literal, 0), None);
        assert_eq!(indexed.current_label(&lists, primary, 0), linear.current_label(&lists, primary, 0));
    }
}
