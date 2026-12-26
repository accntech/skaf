//! A document has one edit history, but each window owns its own cursor,
//! selection and input state. Switching windows moves that state without
//! cloning a document or its undo history.
use super::{ColumnBlock, MathEdit, Selection, Session, TypedWord, ViewState, Widened, next_math_session};
use skaf_docs_model::{Document, Pos, StoryRef, props::CharProps};
use std::mem;

#[derive(Default)]
struct InputGroup {
    word: Option<TypedWord>,
    join: super::UndoJoin,
    typing: bool,
}

#[derive(Default, Clone)]
struct Highlights {
    objects: Vec<Pos>,
    block: Option<ColumnBlock>,
    expanded: Option<Widened>,
}

struct ReturnPoint {
    body: Option<Selection>,
    section: Option<usize>,
    boundaries: Vec<usize>,
    was_margin: bool,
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
            section,
            was_margin: session.in_header_footer(),
            boundaries: match section {
                None => Vec::new(),
                Some(_) => boundaries(&session.doc).collect(),
            },
        }
    }

    fn reconcile(&mut self, doc: &Document, same_file: bool, active: &mut Selection) {
        if let Some(back) = &mut self.body {
            back.drag.start = doc.clamp(&back.drag.start);
            back.drag.end = doc.clamp(&back.drag.end);
        }
        if !same_file {
            self.section = None;
            return;
        }
        if self.was_margin && doc.story(active.drag.end.story).is_none() {
            self.section = None;
            if let Some(back) = self.body.take() {
                *active = back
            }
        } else if self.section.is_some() && !boundaries(doc).eq(self.boundaries.iter().copied()) {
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
    rectangular: bool,
    formatting: Option<CharProps>,
    origin: Option<Pos>,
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

    fn rebase(&mut self, session: &Session) {
        self.margin.reconcile(&session.doc, self.file == session.document_id, &mut self.cursor);
        self.marks = Highlights::default();
        self.group = InputGroup::default();
        self.horizontal = None;
        // An explicit formatting choice survives. Inherited formatting from
        // a deletion is valid only at that exact revision and cursor.
        if self.origin.take().is_some() {
            self.formatting = None
        }
    }
}

impl Session {
    /// Park a view, leaving the body caret at the start and no pending input.
    pub fn take_view(&mut self) -> WindowView {
        let back = self.hf_return.take();
        let section = self.hf_section.take();
        let margin = ReturnPoint::capture(self, back, section);
        let home = Selection::caret(self.doc.start_of(StoryRef::Body));
        let group = InputGroup { word: self.typing.take(), typing: mem::take(&mut self.edits.typing), join: mem::take(&mut self.undo_join) };
        let marks = Highlights { objects: mem::take(&mut self.also_selected), block: self.column.take(), expanded: self.widened.take() };
        WindowView {
            file: self.document_id,
            revision: self.rev,
            margin,
            marks,
            group,
            display: mem::take(&mut self.view),
            cursor: mem::replace(&mut self.sel, home),
            page: mem::take(&mut self.page_hint),
            rectangular: mem::take(&mut self.column_mode),
            horizontal: self.goal_x.take(),
            origin: self.pending_at.take(),
            formatting: self.pending.take(),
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
            rectangular: self.column_mode,
            margin: ReturnPoint::capture(self, self.hf_return.clone(), self.hf_section),
            marks: Highlights { objects: self.also_selected.clone(), expanded: self.widened.clone(), block: self.column.clone() },
            formatting: self.pending.clone(),
            origin: self.pending_at.clone(),
            formula,
            group: InputGroup::default(),
        }
    }
    /// Install a window, repairing stale text positions after intervening edits.
    pub fn put_view(&mut self, mut saved: WindowView) {
        let stale = (saved.file, saved.revision) != (self.document_id, self.rev);
        if stale {
            saved.rebase(self)
        }
        saved.display.follow_prefs(&self.prefs);
        self.view = saved.display;
        self.sel = saved.cursor;
        self.math = saved.formula;
        self.page_hint = saved.page;
        self.column_mode = saved.rectangular;
        self.goal_x = saved.horizontal;
        self.hf_section = saved.margin.section;
        self.hf_return = saved.margin.body;
        self.pending_at = saved.origin;
        self.pending = saved.formatting;
        self.member = None;
        self.column = saved.marks.block;
        self.also_selected = saved.marks.objects;
        self.widened = saved.marks.expanded;
        self.undo_join = saved.group.join;
        self.typing = saved.group.word;
        self.edits.typing = saved.group.typing;
        if stale {
            self.clamp_selection()
        }
    }
}
