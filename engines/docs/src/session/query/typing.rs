//! Character formatting at a caret or selection, including transient input state.
use skaf_docs_model::{Path, StoryRef, props::CharProps};

use super::super::{Selection, Session};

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
        self.pending_at.as_ref().is_some_and(|anchor| !self.sel.is_collapsed() || &self.sel.drag.end != anchor)
    }

    pub fn waiting(&self) -> Option<&CharProps> {
        if self.carried_is_stale() {
            return None;
        }
        self.pending.as_ref()
    }

    pub(crate) fn forget_carried(&mut self) {
        // No anchor means the user explicitly chose the formatting.
        if self.pending_at.is_none() {
            return;
        }
        (self.pending_at, self.pending) = (None, None);
    }

    pub(crate) fn drop_stale_carried(&mut self) {
        if self.carried_is_stale() || self.pending.is_none() {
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
