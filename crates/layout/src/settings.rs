//! View, revision and field settings used while paginating.
use crate::{Document, StoryRef, outline::OutlineView};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Sheet geometry used by a view even when the host changes its name.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum SheetMode {
    Print,
    Read,
    Continuous,
}

#[derive(Default, Debug, Hash, Eq, PartialEq, Clone, Copy, Serialize, Deserialize)]
#[serde(from = "SavedView", into = "SavedView")]
pub enum ViewMode {
    #[default]
    Sheets,
    Reflow(ReflowView),
    Reader,
}

#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy)]
pub enum ReflowView {
    Compose,
    Draft,
    Outline,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename = "ViewMode")]
enum SavedView {
    #[serde(rename = "print")]
    PagedDocument,
    #[serde(rename = "web")]
    FlowCompose,
    #[serde(rename = "draft")]
    NarrowCompose,
    #[serde(rename = "read")]
    Reader,
    #[serde(rename = "outline")]
    HeadingTree,
}

impl From<SavedView> for ViewMode {
    fn from(saved: SavedView) -> Self {
        match saved {
            SavedView::PagedDocument => Self::Sheets,
            SavedView::FlowCompose => Self::Reflow(ReflowView::Compose),
            SavedView::NarrowCompose => Self::Reflow(ReflowView::Draft),
            SavedView::Reader => Self::Reader,
            SavedView::HeadingTree => Self::Reflow(ReflowView::Outline),
        }
    }
}

impl From<ViewMode> for SavedView {
    fn from(view: ViewMode) -> Self {
        match view {
            ViewMode::Sheets => Self::PagedDocument,
            ViewMode::Reflow(ReflowView::Compose) => Self::FlowCompose,
            ViewMode::Reflow(ReflowView::Draft) => Self::NarrowCompose,
            ViewMode::Reader => Self::Reader,
            ViewMode::Reflow(ReflowView::Outline) => Self::HeadingTree,
        }
    }
}

#[allow(non_upper_case_globals)]
impl ViewMode {
    pub const Print: Self = Self::Sheets;
    pub const Web: Self = Self::Reflow(ReflowView::Compose);
    pub const Draft: Self = Self::Reflow(ReflowView::Draft);
    pub const Read: Self = Self::Reader;
    pub const Outline: Self = Self::Reflow(ReflowView::Outline);
    pub const ALL: &'static [Self] = &[Self::Print, Self::Web, Self::Draft, Self::Read, Self::Outline];

    pub(crate) const fn sheets(self) -> SheetMode {
        match self {
            Self::Sheets => SheetMode::Print,
            Self::Reader => SheetMode::Read,
            Self::Reflow(_) => SheetMode::Continuous,
        }
    }

    pub(crate) const fn uses_pages(self) -> bool {
        matches!(self, Self::Sheets)
    }
}

/// Controls the environments that substitute Arabic-Indic digits.
#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy, Serialize, Deserialize)]
#[serde(from = "SavedNumerals", into = "SavedNumerals")]
pub enum NumeralMode {
    Fixed(DigitSet),
    FollowDirection,
    FollowLocale,
}

#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy)]
pub enum DigitSet {
    Western,
    ArabicIndic,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename = "NumeralMode")]
enum SavedNumerals {
    #[serde(rename = "arabic")]
    Western,
    #[serde(rename = "hindi")]
    ArabicIndic,
    #[serde(rename = "context")]
    Directional,
    #[serde(rename = "system")]
    LocaleDriven,
}

impl From<SavedNumerals> for NumeralMode {
    fn from(saved: SavedNumerals) -> Self {
        match saved {
            SavedNumerals::Western => Self::Arabic,
            SavedNumerals::ArabicIndic => Self::Hindi,
            SavedNumerals::Directional => Self::Context,
            SavedNumerals::LocaleDriven => Self::System,
        }
    }
}

impl From<NumeralMode> for SavedNumerals {
    fn from(mode: NumeralMode) -> Self {
        match mode {
            NumeralMode::Fixed(DigitSet::Western) => Self::Western,
            NumeralMode::Fixed(DigitSet::ArabicIndic) => Self::ArabicIndic,
            NumeralMode::FollowDirection => Self::Directional,
            NumeralMode::FollowLocale => Self::LocaleDriven,
        }
    }
}

impl Default for NumeralMode {
    fn default() -> Self {
        Self::Arabic
    }
}

#[allow(non_upper_case_globals)]
impl NumeralMode {
    pub const Arabic: Self = Self::Fixed(DigitSet::Western);
    pub const Hindi: Self = Self::Fixed(DigitSet::ArabicIndic);
    pub const Context: Self = Self::FollowDirection;
    pub const System: Self = Self::FollowLocale;
    const VALUES: [Self; 4] = [Self::Arabic, Self::Hindi, Self::Context, Self::System];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fixed(DigitSet::Western) => "Arabic",
            Self::Fixed(DigitSet::ArabicIndic) => "Hindi",
            Self::FollowDirection => "Context",
            Self::FollowLocale => "System",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        Self::VALUES.iter().copied().find(|option| label.eq_ignore_ascii_case(option.label()))
    }

    pub fn resolve(self, locale: Option<&str>) -> Self {
        if self != Self::System {
            return self;
        }
        let language = locale.unwrap_or_default().split(['-', '_', '@', '.']).next().unwrap_or_default();
        if ["ar", "fa", "ur", "ps", "sd", "ku", "ckb"].iter().any(|code| code.eq_ignore_ascii_case(language)) { Self::Hindi } else { Self::Arabic }
    }
    pub fn map(self, ch: char, rtl: bool) -> char {
        const ARABIC_INDIC: [char; 10] = ['٠', '١', '٢', '٣', '٤', '٥', '٦', '٧', '٨', '٩'];
        let substitute = matches!(self, Self::Hindi) || matches!(self, Self::Context) && rtl;
        if !substitute {
            return ch;
        }
        ch.to_digit(10).map_or(ch, |index| ARABIC_INDIC[index as usize])
    }
}

#[test]
fn view_and_numeral_modes_round_trip_using_saved_values() {
    for (label, &view) in ["print", "web", "draft", "read", "outline"].into_iter().zip(ViewMode::ALL) {
        let saved = serde_json::json!(label);
        assert_eq!(serde_json::from_value::<ViewMode>(saved.clone()).unwrap(), view);
        assert_eq!(serde_json::to_value(view).unwrap(), saved);
    }
    for (label, mode) in ["arabic", "hindi", "context", "system"].into_iter().zip(NumeralMode::VALUES) {
        let saved = serde_json::json!(label);
        assert_eq!(serde_json::from_value::<NumeralMode>(saved.clone()).unwrap(), mode);
        assert_eq!(serde_json::to_value(mode).unwrap(), saved);
    }
}

/// Visibility of revision markers during layout and drawing.
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct HideDeleted(u8);

impl HideDeleted {
    const ORDINARY: u8 = 1;
    const MOVE_SOURCE: u8 = 2;

    pub const ALL: Self = Self(Self::ORDINARY | Self::MOVE_SOURCE);

    pub const fn marking(plain: bool, moved_from: bool) -> Self {
        Self(if plain { Self::ORDINARY } else { 0 } | if moved_from { Self::MOVE_SOURCE } else { 0 })
    }

    pub const fn any(self) -> bool {
        self.0 != 0
    }

    pub(crate) const fn by_move(self, moved_from: bool) -> bool {
        let marker = if moved_from { Self::MOVE_SOURCE } else { Self::ORDINARY };
        self.0 & marker != 0
    }
}

impl HideDeleted {
    pub fn hides(self, doc: &Document, revision: Option<u32>) -> bool {
        if revision.is_none() || !self.any() {
            return false;
        }
        if self == Self::ALL {
            return true;
        }
        self.by_move(doc.move_name(revision).is_some())
    }
}

/// Revision-bound byte range omitted from proofing while a word is in progress.
pub type TypingWord = TypingSpan<u64>;

#[derive(Hash, Debug, Copy, Clone, Eq, PartialEq)]
pub struct TypingSpan<Source> {
    pub rev: Source,
    offsets: [usize; 2],
}

impl TypingWord {
    pub fn new(rev: u64, range: std::ops::Range<usize>) -> Self {
        Self { rev, offsets: [range.start, range.end] }
    }

    pub fn range(self) -> std::ops::Range<usize> {
        let [start, end] = self.offsets;
        start..end
    }

    pub(crate) fn pending(self, paragraph: &document::Paragraph) -> Option<(usize, usize)> {
        if self.rev != paragraph.rev {
            return None;
        }
        self.range_in(&paragraph.text).map(|range| (range.start, range.end))
    }
}

impl<S> TypingSpan<S> {
    fn range_in(self, text: &str) -> Option<std::ops::Range<usize>> {
        let [start, end] = self.offsets;
        text.get(start..end).map(|_| start..end)
    }
}

#[test]
fn typing_ranges_observe_utf8_boundaries() {
    assert_eq!(TypingWord::new(17, 0..6).range_in("école"), Some(0..6));
    assert_eq!(TypingWord::new(17, 1..6).range_in("école"), None);
    assert_eq!(TypingWord::new(17, 0..usize::MAX).range_in("école"), None);
}

#[derive(Hash, Debug, Copy, Clone, Eq, PartialEq)]
pub struct ProofOptions {
    pub spelling: proof::Options,
    pub grammar: bool,
}
impl Default for ProofOptions {
    fn default() -> Self {
        Self { spelling: Default::default(), grammar: true }
    }
}

#[derive(Default, Debug, Clone)]
pub struct LayoutOptions {
    pub view: ViewMode,
    pub outline: Option<OutlineView>,
    /// Web and reading frame dimensions in points.
    pub web_width: f32,
    pub read_height: f32,
    pub read_line_spacing: Option<f32>,
    pub numeral: NumeralMode,
    pub show_hidden: bool,
    /// Omitting every deletion overrides individual revision filters.
    pub hide_deleted: bool,
    pub hide_marked: HideDeleted,
    pub deletions_in_balloons: bool,
    pub comment_balloons: bool,
    pub proofing: bool,
    pub proof: ProofOptions,
    pub typing_word: Option<TypingWord>,
    /// Display field instructions in place of their computed values.
    pub field_codes: bool,
    /// Use readable Autofill labels when editing a merge template.
    pub autofill_fields: bool,
    pub filepath: Option<Arc<str>>,
    pub filename: Option<Arc<str>>,
    /// Recalculate references from the pages assigned during output.
    pub output_page_refs: bool,
    pub bookmark_error: Option<Arc<str>>,
}
impl LayoutOptions {
    pub fn hides_deleted(&self, scope: StoryRef) -> HideDeleted {
        match (self.hide_deleted, self.deletions_in_balloons, scope) {
            (true, _, _) | (_, true, StoryRef::Body) => HideDeleted::ALL,
            _ => self.hide_marked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeral_choices_round_trip_and_only_convert_ascii_digits() {
        for option in [NumeralMode::Arabic, NumeralMode::Hindi, NumeralMode::System, NumeralMode::Context] {
            assert_eq!(NumeralMode::parse(&option.label().to_uppercase()), Some(option));
            assert_eq!(option.map('۴', true), '۴');
            assert_eq!(option.map('!', false), '!');
        }
        for locale in ["AR-SA", "ckb_IQ.UTF-8", "ur@native", "Fa"] {
            assert_eq!(NumeralMode::System.resolve(Some(locale)).map('7', false), '٧');
        }
        assert_eq!(NumeralMode::System.resolve(Some("fr-CA")).map('7', true), '7');
        assert_eq!(NumeralMode::Context.map('7', true), '٧');
        assert_eq!(NumeralMode::Context.map('7', false), '7');
    }
}
