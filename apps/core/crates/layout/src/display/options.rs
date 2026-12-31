//! Display and review settings shared by page drawing and document layout.

use super::{Document, Rgb, StoryRef, page::MOVE_COLOR};
use crate::Placed;
use document::{Path, Pos};
use serde::{Deserialize, Serialize};
use std::{ops::Range, sync::Arc};

/// Marks the user can leave visible independently of Show/Hide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "SavedMarks", into = "SavedMarks")]
pub struct FormattingMarks(u8);

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename = "FormattingMarks")]
struct SavedMarks {
    #[serde(rename = "tabs")]
    tab: bool,
    #[serde(rename = "spaces")]
    blank: bool,
    #[serde(rename = "paragraphs")]
    boundary: bool,
    #[serde(rename = "hidden")]
    hidden_text: bool,
}

impl From<SavedMarks> for FormattingMarks {
    fn from(saved: SavedMarks) -> Self {
        Self::new(saved.tab, saved.blank, saved.boundary, saved.hidden_text)
    }
}
impl From<FormattingMarks> for SavedMarks {
    fn from(marks: FormattingMarks) -> Self {
        Self { tab: marks.tabs(), blank: marks.spaces(), boundary: marks.paragraphs(), hidden_text: marks.hidden() }
    }
}
impl FormattingMarks {
    pub const ALL: Self = Self(15);

    pub const fn new(tabs: bool, spaces: bool, paragraphs: bool, hidden: bool) -> Self {
        Self(tabs as u8 | (spaces as u8) << 1 | (paragraphs as u8) << 2 | (hidden as u8) << 3)
    }
    pub const fn tabs(self) -> bool {
        self.0 & 1 != 0
    }
    pub const fn spaces(self) -> bool {
        self.0 & 2 != 0
    }
    pub const fn paragraphs(self) -> bool {
        self.0 & 4 != 0
    }
    pub const fn hidden(self) -> bool {
        self.0 & 8 != 0
    }
    pub fn set_hidden(&mut self, show: bool) {
        self.0 = (self.0 & !8) | u8::from(show) << 3;
    }
    pub const fn shown(self, show_all: bool) -> Self {
        match show_all {
            true => Self::ALL,
            false => self,
        }
    }
    pub const fn any(self) -> bool {
        self.0 != 0
    }
}

/// A spelling exception for an entire document or one displayed occurrence.
#[derive(Clone, Debug)]
pub enum SpellingException {
    Word(Arc<str>),
    Occurrence { story: StoryRef, path: Arc<Path>, range: Range<usize> },
}

impl SpellingException {
    pub fn matches(&self, story: StoryRef, path: &Path, text: &str, range: Range<usize>) -> bool {
        match self {
            Self::Word(word) => text.get(range) == Some(word.as_ref()),
            Self::Occurrence { story: recorded, path: paragraph, range: bytes } => {
                *recorded == story && paragraph.as_ref() == path && *bytes == range
            }
        }
    }
}

/// Presentation choices for this drawing. They leave document contents intact.
#[derive(Clone, Debug)]
pub struct DisplayOptions {
    /// A custom color and underline for links the caller recognizes.
    pub link_color: Option<fn(&str) -> Option<Rgb>>,
    /// Show/Hide overrides the user's individually selected marks.
    pub marks: bool,
    pub always: FormattingMarks,
    pub dim_header: bool,
    pub dim_body: bool,
    pub markup: bool,
    /// Accent for on-screen comment highlights with a padded rounded edge.
    pub comment_selector_color: Option<Rgb>,
    /// Highlight merge fields in the editor while Autofill is open.
    pub autofill_fields: bool,
    /// Identifies the mapped field selected in the Autofill inspector.
    pub active_autofill_field: Option<u64>,
    /// On-screen prompts and equation placeholders.
    pub placeholders: bool,
    pub hide_ink: bool,
    pub revisions: MarkupOptions,
    /// Suppress the original item while its drag preview is visible.
    pub hide_object: Option<Pos>,
    /// Suppress these findings when painting live spelling underlines.
    pub spelling_exceptions: Arc<[SpellingException]>,
}

impl Default for DisplayOptions {
    fn default() -> Self {
        Self {
            dim_header: true,
            markup: true,
            comment_selector_color: None,
            autofill_fields: false,
            active_autofill_field: None,
            marks: false,
            dim_body: false,
            placeholders: false,
            hide_ink: false,
            link_color: None,
            hide_object: None,
            spelling_exceptions: Arc::default(),
            always: FormattingMarks::default(),
            revisions: MarkupOptions::default(),
        }
    }
}

impl FormattingMarks {
    /// Determine whether a visible cluster has an editing mark before fetching glyph metrics.
    pub(super) fn shows_cluster(self, kind: crate::para::ClKind) -> bool {
        use crate::para::ClKind;
        match kind {
            ClKind::Space => self.spaces(),
            ClKind::Tab => self.tabs(),
            ClKind::LineBreak | ClKind::PageBreak | ClKind::ColumnBreak => self.paragraphs(),
            ClKind::Text | ClKind::Object(_) | ClKind::Marker => false,
        }
    }
}

pub(super) struct Hidden {
    position: Pos,
    stories: Vec<u32>,
}

impl Hidden {
    pub(super) fn new(doc: &Document, position: &Pos) -> Self {
        let mut stories = doc
            .para(position.story, &position.path)
            .and_then(|para| para.object_at(position.off))
            .map_or_else(Vec::new, document::InlineObject::text_boxes);

        if !stories.is_empty() {
            stories.sort_unstable();
            stories.dedup();
            // A later box in a linked chain draws text from the first story.
            // Allocate a replacement list only when a visible story changes.
            let mut remapped = None;
            let chains = doc.text_box_chains();
            let mut changed = 0;
            for chain in &chains {
                let [head, members @ ..] = chain.as_slice() else { continue };
                for member in members {
                    if let Ok(index) = stories.binary_search(member) {
                        remapped.get_or_insert_with(|| stories.clone())[index] = *head;
                        changed += 1;
                    }
                }
                if changed == stories.len() {
                    break;
                }
            }
            if let Some(mut replacement) = remapped {
                replacement.sort_unstable();
                replacement.dedup();
                stories = replacement;
            }
        }
        Self { position: position.clone(), stories }
    }

    pub(super) fn hides(&self, item: &Placed) -> bool {
        let belongs_to_dragged_object =
            |story, path: &Path, off| story == self.position.story && path == &self.position.path && off == self.position.off;
        match item {
            Placed::Object { story, path, off, .. } | Placed::Image { story, path, off, .. } | Placed::Graphic { story, path, off, .. } => {
                belongs_to_dragged_object(*story, path, *off)
            }
            Placed::Shape { object, .. } => object.as_ref() == Some(&self.position),
            Placed::Lines { story: StoryRef(Some(id)), .. } => self.stories.binary_search(id).is_ok(),
            _ => false,
        }
    }
}

// The displayed names also form the persisted preference values. Keep the menu
// order and every enum value together so the parsing paths share one table.
macro_rules! review_choices {
    ($(#[$meta:meta])* $kind:ident { $($(#[$choice_meta:meta])* $variant:ident => $label:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $kind { $($(#[$choice_meta])* $variant),+ }

        impl $kind {
            pub const ALL: &'static [(Self, &'static str)] = &[$((Self::$variant, $label)),+];

            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $label),+ }
            }

            pub fn parse(text: &str) -> Option<Self> {
                Self::ALL.iter().find_map(|&(choice, label)| (text == label).then_some(choice))
            }
        }
    };
}

review_choices! {
    /// Marks applied to new text and the destination of moved text.
    InsertMark {
        #[default]
        Underline => "underline",
        DoubleUnderline => "doubleUnderline",
        Bold => "bold",
        Italic => "italic",
        Strikethrough => "strikethrough",
        ColorOnly => "colorOnly",
        None => "none",
    }
}

review_choices! {
    /// Marks applied to removed text and the source of moved text.
    DeleteMark {
        #[default]
        Strikethrough => "strikethrough",
        DoubleStrikethrough => "doubleStrikethrough",
        Hidden => "hidden",
        Caret => "caret",
        Hash => "hash",
        Underline => "underline",
        ColorOnly => "colorOnly",
        None => "none",
        Bold => "bold",
        Italic => "italic",
        DoubleUnderline => "doubleUnderline",
    }
}

review_choices! {
    /// Side occupied by the revision bar.
    ChangeBar {
        #[default]
        Outside => "outside",
        Left => "left",
        Right => "right",
        None => "none",
    }
}

review_choices! {
    /// Which changes are shown outside of their text flow.
    BalloonMode {
        Revisions => "revisions",
        Inline => "inline",
        #[default]
        CommentsAndFormatting => "commentsAndFormatting",
    }
}

review_choices! {
    /// Which comments appear in the margin.
    CommentDisplay {
        #[default]
        Margin => "margin",
        Selected => "selected",
    }
}

// Field order is the saved profile order. Every setting has one declared
// default, used by both the explicit default and partial preference reads.
macro_rules! markup_options {
    ($($wire:literal => $setting:ident: $value:ty = $initial:expr),+ $(,)?) => {
        /// User preferences for reviewing changes.
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase", rename = "MarkupOptions")]
        struct SavedMarkup { $(#[serde(rename = $wire)] $setting: $value),+ }

        impl Default for SavedMarkup {
            fn default() -> Self { Self { $($setting: $initial),+ } }
        }
    };
}

markup_options! {
    "comments" => show_notes: bool = true,
    "ink" => show_pen: bool = true,
    "insertionsDeletions" => show_revisions: bool = true,
    "formatting" => show_format_changes: bool = true,
    "balloons" => margin_contents: BalloonMode = BalloonMode::CommentsAndFormatting,
    "commentDisplay" => visible_comments: CommentDisplay = CommentDisplay::Margin,
    "insertMark" => added_mark: InsertMark = InsertMark::Underline,
    "insertColor" => added_tint: Option<Rgb> = None,
    "deleteMark" => removed_mark: DeleteMark = DeleteMark::Strikethrough,
    "deleteColor" => removed_tint: Option<Rgb> = None,
    "changedLines" => bar_side: ChangeBar = ChangeBar::Outside,
    "changedLinesColor" => bar_tint: Option<Rgb> = None,
    "trackFormatting" => record_format_edits: bool = true,
    "moveFromMark" => departure_mark: DeleteMark = DeleteMark::DoubleStrikethrough,
    "moveFromColor" => departure_tint: Option<Rgb> = Some(MOVE_COLOR),
    "moveToMark" => arrival_mark: InsertMark = InsertMark::DoubleUnderline,
    "moveToColor" => arrival_tint: Option<Rgb> = Some(MOVE_COLOR),
}

/// Style applied to one review event, with color inherited from its author if absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReviewStyle<Mark> {
    pub mark: Mark,
    pub color: Option<Rgb>,
}

/// Review styles are paired so a caller applies each event's mark and color together.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(from = "SavedMarkup")]
pub struct MarkupOptions {
    pub comments: bool,
    pub ink: bool,
    pub insertions_deletions: bool,
    pub formatting: bool,
    pub balloons: BalloonMode,
    pub comment_display: CommentDisplay,
    pub changed_lines: ChangeBar,
    pub changed_lines_color: Option<Rgb>,
    pub track_formatting: bool,
    pub addition: ReviewStyle<InsertMark>,
    pub deletion: ReviewStyle<DeleteMark>,
    pub departure: ReviewStyle<DeleteMark>,
    pub arrival: ReviewStyle<InsertMark>,
}

impl From<SavedMarkup> for MarkupOptions {
    fn from(saved: SavedMarkup) -> Self {
        Self {
            comments: saved.show_notes,
            ink: saved.show_pen,
            insertions_deletions: saved.show_revisions,
            formatting: saved.show_format_changes,
            balloons: saved.margin_contents,
            comment_display: saved.visible_comments,
            changed_lines: saved.bar_side,
            changed_lines_color: saved.bar_tint,
            track_formatting: saved.record_format_edits,
            addition: ReviewStyle { mark: saved.added_mark, color: saved.added_tint },
            deletion: ReviewStyle { mark: saved.removed_mark, color: saved.removed_tint },
            departure: ReviewStyle { mark: saved.departure_mark, color: saved.departure_tint },
            arrival: ReviewStyle { mark: saved.arrival_mark, color: saved.arrival_tint },
        }
    }
}

impl From<&MarkupOptions> for SavedMarkup {
    fn from(options: &MarkupOptions) -> Self {
        Self {
            show_notes: options.comments,
            show_pen: options.ink,
            show_revisions: options.insertions_deletions,
            show_format_changes: options.formatting,
            margin_contents: options.balloons,
            visible_comments: options.comment_display,
            bar_side: options.changed_lines,
            bar_tint: options.changed_lines_color,
            record_format_edits: options.track_formatting,
            added_mark: options.addition.mark,
            added_tint: options.addition.color,
            removed_mark: options.deletion.mark,
            removed_tint: options.deletion.color,
            departure_mark: options.departure.mark,
            departure_tint: options.departure.color,
            arrival_mark: options.arrival.mark,
            arrival_tint: options.arrival.color,
        }
    }
}

impl Serialize for MarkupOptions {
    fn serialize<S: serde::Serializer>(&self, target: S) -> Result<S::Ok, S::Error> {
        SavedMarkup::from(self).serialize(target)
    }
}

impl Default for MarkupOptions {
    fn default() -> Self {
        SavedMarkup::default().into()
    }
}

impl MarkupOptions {
    pub fn hides_deletion(&self, moved_from: bool) -> bool {
        self.hidden_deletions().by_move(moved_from)
    }

    pub fn hidden_deletions(&self) -> crate::HideDeleted {
        let show = |mark| self.insertions_deletions && mark != DeleteMark::Hidden;
        crate::HideDeleted::marking(!show(self.deletion.mark), !show(self.departure.mark))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_mark_setting_takes_precedence_over_individual_marks() {
        let selected = FormattingMarks::new(false, true, false, false);
        assert!(selected.any());
        assert!(!FormattingMarks::default().any());
        assert_eq!(selected.shown(false), selected);
        assert_eq!(selected.shown(true), FormattingMarks::ALL);
    }

    #[test]
    fn partial_old_preferences_keep_their_wire_names_and_defaults() {
        let marks: FormattingMarks = serde_json::from_str(r#"{"spaces":true,"hidden":true}"#).unwrap();
        assert!(marks.spaces() && marks.hidden());
        assert_eq!(serde_json::to_value(marks).unwrap(), serde_json::json!({"tabs": false, "spaces": true, "paragraphs": false, "hidden": true}));

        let review: MarkupOptions = serde_json::from_str(r#"{"deleteMark":"hidden","moveToColor":null}"#).unwrap();
        assert_eq!(review.deletion.mark, DeleteMark::Hidden);
        assert_eq!(review.departure.mark, DeleteMark::DoubleStrikethrough);
        assert_eq!(review.arrival.color, None);
        let saved = serde_json::to_value(&review).unwrap();
        assert_eq!(saved["deleteMark"], "hidden");
        assert_eq!(saved["moveToColor"], serde_json::Value::Null);
        assert_eq!(serde_json::from_value::<MarkupOptions>(saved).unwrap(), review);
    }

    #[test]
    fn moved_and_deleted_text_have_independent_visibility() {
        let mut settings = MarkupOptions::default();
        settings.deletion.mark = DeleteMark::Hidden;
        assert!(settings.hides_deletion(false));
        assert!(!settings.hides_deletion(true));
        settings.insertions_deletions = false;
        let hidden = settings.hidden_deletions();
        assert_eq!(hidden, crate::HideDeleted::ALL);
    }
}
