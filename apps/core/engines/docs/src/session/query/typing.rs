//! Character formatting at a caret or selection, including transient input state.
use document::{Path, Pos, StoryRef, props::CharProps};

use super::super::{Selection, Session};

/// Typing formatting shared by the live editor, undo, rollback, and parked tabs.
#[derive(Clone, Default, PartialEq)]
pub(crate) enum PendingFormatting {
    #[default]
    None,
    Explicit(CharProps),
    BackspaceCarried {
        format: CharProps,
        anchor: Pos,
    },
}

impl PendingFormatting {
    fn props(&self) -> Option<&CharProps> {
        match self {
            Self::None => None,
            Self::Explicit(format) | Self::BackspaceCarried { format, .. } => Some(format),
        }
    }

    fn props_mut(&mut self) -> Option<&mut CharProps> {
        match self {
            Self::None => None,
            Self::Explicit(format) | Self::BackspaceCarried { format, .. } => Some(format),
        }
    }

    pub(crate) fn forget_carried(&mut self) {
        if matches!(self, Self::BackspaceCarried { .. }) {
            *self = Self::None;
        }
    }
}

struct TypingContext<'a> {
    extend_link: bool,
    props: &'a CharProps,
}

impl TypingContext<'_> {
    fn formatting(self) -> CharProps {
        let mut result = if self.extend_link || self.props.link.is_none() { self.props.clone() } else { self.props.unlinked() };
        if matches!(result.style.as_deref(), Some("FootnoteReference" | "EndnoteReference")) {
            result.style = None;
        }
        result
    }
}

impl Session {
    pub fn set_selection(&mut self, selection: Selection) {
        let previous = std::mem::replace(&mut self.sel, selection);
        if previous != self.sel {
            self.review_target.take();
        }
        self.drop_stale_carried();
        self.drop_stale_pronoun();
    }

    pub fn caret_path(&self) -> &Path {
        &self.sel.drag.end.path
    }

    pub fn story(&self) -> StoryRef {
        self.sel.drag.end.story
    }

    pub fn caret_props(&self) -> CharProps {
        if let Some(props) = self.waiting() {
            return props.clone();
        }
        let at = &self.sel.drag.end;
        let Some(paragraph) = self.doc.para_at(at) else { return CharProps::default() };
        let props = paragraph.props_at(at.off);
        let interior = 0 < at.off && at.off < paragraph.len();
        let extend_link = props.link.is_none() || (interior && paragraph.props_of_char(at.off).link == props.link);
        TypingContext { extend_link, props }.formatting().without_symbol()
    }

    pub fn typing_props(&self) -> CharProps {
        let mut props = self.selection_format().map_or_else(|| self.caret_props(), TypingContext::formatting);
        props.rtl = None;
        props
    }

    fn selection_format(&self) -> Option<TypingContext<'_>> {
        if self.sel.is_collapsed() || self.waiting().is_some() {
            return None;
        }
        let at = (&self.sel.drag.start).min(&self.sel.drag.end);
        let paragraph = self.doc.para_at(at)?;
        if at.off >= paragraph.len() {
            return None;
        }
        Some(TypingContext { extend_link: false, props: paragraph.props_of_char(at.off) })
    }

    /// Explicit formatting can outlive the current position. Carried
    /// formatting stays valid only at its collapsed anchor.
    fn carried_is_stale(&self) -> bool {
        matches!(&self.formatting, PendingFormatting::BackspaceCarried { anchor, .. }
            if !self.sel.is_collapsed() || &self.sel.drag.end != anchor)
    }

    pub fn waiting(&self) -> Option<&CharProps> {
        if self.carried_is_stale() { None } else { self.pending_props() }
    }

    /// The saved typing properties before checking their caret anchor.
    pub fn pending_props(&self) -> Option<&CharProps> {
        self.formatting.props()
    }

    pub fn clear_pending_formatting(&mut self) {
        self.formatting = PendingFormatting::None;
    }

    pub(crate) fn pending_props_mut(&mut self) -> Option<&mut CharProps> {
        self.formatting.props_mut()
    }

    /// Replace the properties for the next typed text, preserving an existing caret anchor.
    pub fn set_pending_props(&mut self, properties: CharProps) {
        if let Some(format) = self.pending_props_mut() {
            *format = properties;
        } else {
            self.formatting = PendingFormatting::Explicit(properties);
        }
    }

    pub(crate) fn pending_formatting(&self) -> PendingFormatting {
        self.formatting.clone()
    }

    pub(crate) fn pending_formatting_matches(&self, saved: &PendingFormatting) -> bool {
        &self.formatting == saved
    }

    pub(crate) fn replace_pending_formatting(&mut self, next: PendingFormatting) -> PendingFormatting {
        std::mem::replace(&mut self.formatting, next)
    }

    pub(crate) fn carry_formatting(&mut self, format: Option<CharProps>, anchor: Pos) {
        self.formatting = format.map_or(PendingFormatting::None, |format| PendingFormatting::BackspaceCarried { format, anchor });
    }

    pub(crate) fn move_carried_formatting(&mut self, update: impl FnOnce(&mut Pos)) {
        if let PendingFormatting::BackspaceCarried { anchor, .. } = &mut self.formatting {
            update(anchor);
        }
    }

    pub(in crate::session) fn finish_pending_formatting_edit(&mut self, before: PendingFormatting) {
        if let PendingFormatting::BackspaceCarried { format: prior, anchor: previous } = before
            && let PendingFormatting::BackspaceCarried { format, anchor } = &mut self.formatting
            && *anchor == previous
            && *format != prior
        {
            *anchor = self.sel.drag.end.clone();
        }
        self.drop_stale_carried();
    }

    pub(crate) fn forget_carried(&mut self) {
        self.formatting.forget_carried();
    }

    pub(crate) fn drop_stale_carried(&mut self) {
        if self.carried_is_stale() {
            self.forget_carried();
        }
    }

    pub(crate) fn drop_stale_pronoun(&mut self) {
        let selection = &self.sel;
        self.autocap.take_if(|pending| {
            pending.drop_stale_pronoun(selection);
            pending.is_empty()
        });
    }
}
