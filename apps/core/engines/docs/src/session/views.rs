//! A document has one edit history, but each window owns its own cursor,
//! selection and input state. Switching windows moves that state without
//! cloning a document or its undo history.
use super::PendingFormatting;
use super::{ColumnSelectionState, MathEdit, Selection, Session, TypedWord, ViewState, Widened, next_math_session};
use document::{Document, Pos, StoryRef};
use std::mem;

#[derive(Default)]
struct InputGroup {
    word: Option<TypedWord>,
    join: super::UndoJoin,
    typing: super::history::TypingGroup,
}

#[derive(Default, Clone)]
struct Highlights {
    objects: Vec<Pos>,
    expanded: Option<Widened>,
}

struct ReturnPoint {
    body: Option<Selection>,
    section: Option<SectionReturn>,
    story: ReturnStory,
}

struct SectionReturn {
    index: usize,
    boundaries: Vec<usize>,
}

#[derive(PartialEq, Eq)]
enum ReturnStory {
    Body,
    Margin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreScope {
    Current,
    Edited,
    OtherDocument,
}

// Most views have no section-specific return point. They need no body scan.
// Include the implicit last section even if the last block ends a section.
fn boundaries(doc: &Document) -> impl Iterator<Item = usize> + '_ {
    doc.body.iter().enumerate().filter_map(|(n, b)| b.as_para()?.section.as_ref().map(|_| n)).chain(std::iter::once(doc.body.len().saturating_sub(1)))
}

impl ReturnPoint {
    fn capture(session: &Session, body: Option<Selection>, section: Option<usize>) -> Self {
        Self {
            body,
            section: section.map(|index| SectionReturn { index, boundaries: boundaries(&session.doc).collect() }),
            story: if session.in_header_footer() { ReturnStory::Margin } else { ReturnStory::Body },
        }
    }

    fn reconcile(&mut self, doc: &Document, scope: RestoreScope, active: &mut Selection) {
        if let Some(back) = &mut self.body {
            back.drag.start = doc.clamp(&back.drag.start);
            back.drag.end = doc.clamp(&back.drag.end);
        }
        if scope == RestoreScope::OtherDocument {
            self.section = None;
            return;
        }
        if self.story == ReturnStory::Margin && doc.story(active.drag.end.story).is_none() {
            self.section = None;
            if let Some(back) = self.body.take() {
                *active = back
            }
        } else if self.section.as_ref().is_some_and(|section| !boundaries(doc).eq(section.boundaries.iter().copied())) {
            self.section = None;
        }
    }
}

/// A saved window. Its revision identifies positions that can be restored verbatim.
pub struct WindowView {
    file: u64,
    revision: u64,
    cursor: Selection,
    display: ViewState,
    margin: ReturnPoint,
    horizontal: Option<f32>,
    page: usize,
    column_selection: ColumnSelectionState,
    formatting: PendingFormatting,
    formula: Option<MathEdit>,
    marks: Highlights,
    group: InputGroup,
}
impl WindowView {
    pub fn document_id(&self) -> u64 {
        self.file
    }
    pub fn selection(&self) -> &Selection {
        &self.cursor
    }
    pub fn view(&self) -> &ViewState {
        &self.display
    }

    fn scope_for(&self, session: &Session) -> RestoreScope {
        if self.file != session.document_id {
            RestoreScope::OtherDocument
        } else if self.revision != session.rev {
            RestoreScope::Edited
        } else {
            RestoreScope::Current
        }
    }

    fn rebase(&mut self, session: &Session, scope: RestoreScope) {
        self.margin.reconcile(&session.doc, scope, &mut self.cursor);
        self.marks = Highlights::default();
        self.column_selection.replace_block(None);
        self.group = InputGroup::default();
        self.horizontal = None;
        // An explicit formatting choice survives. Inherited formatting from
        // a deletion is valid only at that exact revision and cursor.
        self.formatting.forget_carried();
    }
}

impl Session {
    /// Park a view, leaving the body caret at the start and no pending input.
    pub fn take_view(&mut self) -> WindowView {
        let back = self.header_footer.position.take_return();
        let section = self.header_footer.position.section();
        self.header_footer.position.set_section(None);
        let margin = ReturnPoint::capture(self, back, section);
        let home = Selection::caret(self.doc.start_of(StoryRef::Body));
        let group = InputGroup { word: self.typing.take(), typing: mem::take(&mut self.edits.typing), join: mem::take(&mut self.undo_join) };
        let marks = Highlights { objects: mem::take(&mut self.also_selected), expanded: self.widened.take() };
        WindowView {
            file: self.document_id,
            revision: self.rev,
            margin,
            marks,
            group,
            display: mem::take(&mut self.view),
            cursor: mem::replace(&mut self.sel, home),
            page: mem::take(&mut self.page_hint),
            column_selection: mem::take(&mut self.column_selection),
            horizontal: self.goal_x.take(),
            formatting: self.replace_pending_formatting(PendingFormatting::None),
            formula: self.math.take(),
        }
    }
    /// Start another window with a separate input owner and undo group.
    pub fn copy_view(&self) -> WindowView {
        let formula = self.math.as_ref().and_then(|source| {
            let session = next_math_session()?;
            Some(MathEdit { session, ..source.clone() })
        });
        WindowView {
            file: self.document_id,
            revision: self.rev,
            cursor: self.sel.clone(),
            display: self.view.clone(),
            page: self.page_hint,
            horizontal: self.goal_x,
            column_selection: self.column_selection.clone(),
            margin: ReturnPoint::capture(self, self.header_footer.position.return_to().cloned(), self.header_footer.position.section()),
            marks: Highlights { objects: self.also_selected.clone(), expanded: self.widened.clone() },
            formatting: self.pending_formatting(),
            formula,
            group: InputGroup::default(),
        }
    }
    /// Install a window, repairing stale text positions after intervening edits.
    pub fn put_view(&mut self, mut saved: WindowView) {
        let scope = saved.scope_for(self);
        if scope != RestoreScope::Current {
            saved.rebase(self, scope)
        }
        saved.display.follow_prefs(&self.prefs);
        self.view = saved.display;
        self.sel = saved.cursor;
        self.math = saved.formula;
        self.page_hint = saved.page;
        self.column_selection = saved.column_selection;
        self.goal_x = saved.horizontal;
        self.header_footer.position = super::BandPosition::from_parts(saved.margin.section.map(|section| section.index), saved.margin.body);
        self.replace_pending_formatting(saved.formatting);
        self.member = None;
        self.also_selected = saved.marks.objects;
        self.widened = saved.marks.expanded;
        self.undo_join = saved.group.join;
        self.typing = saved.group.word;
        self.edits.typing = saved.group.typing;
        if scope != RestoreScope::Current {
            self.clamp_selection()
        }
    }
}
