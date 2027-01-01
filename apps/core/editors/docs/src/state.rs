//! Editable drafts, search and native text input for a single Docs tab.
use gpui::{Entity, FocusHandle, Task, UniformListScrollHandle};
use gpui_component::input::TextareaState;
use skaf_docs::Selection;
use std::{collections::HashSet, ops::Range};
use ui::InputState;
pub struct ReviewState {
    pub inspector_comment: Entity<TextareaState>,
    pub visible_comments: usize,
    pub requested_comment: Option<(u32, FocusHandle)>,
    pub review_filter: CommentFilter,
    pub(crate) composer: CommentComposer,
    pub expanded_comments: HashSet<u32>,
    pub confirm_bulk_changes: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentDraft {
    Reply((u32, u32)),
    Edit((u32, u32)),
}

#[derive(Default)]
pub(crate) enum CommentComposer {
    #[default]
    Closed,
    Open {
        draft: CommentDraft,
        input: Entity<InputState>,
    },
}

impl CommentComposer {
    pub(crate) fn input(&self, target: CommentDraft) -> Option<&Entity<InputState>> {
        match self {
            Self::Open { draft, input } if *draft == target => Some(input),
            _ => None,
        }
    }

    pub(crate) fn open(
        &mut self,
        draft: CommentDraft,
        create: impl FnOnce() -> Entity<InputState>,
    ) -> Entity<InputState> {
        if let Some(input) = self.input(draft) {
            return input.clone();
        }
        let input = create();
        *self = Self::Open {
            draft,
            input: input.clone(),
        };
        input
    }

    pub(crate) fn close(&mut self, target: CommentDraft) {
        if self.input(target).is_some() {
            *self = Self::Closed;
        }
    }

    pub(crate) fn retain(&mut self, valid: impl FnOnce(CommentDraft) -> bool) {
        if let Self::Open { draft, .. } = self
            && !valid(*draft)
        {
            *self = Self::Closed;
        }
    }
}

pub struct FindState {
    pub inspector_find: Entity<InputState>,
    pub replacement: Entity<InputState>,
    mode: FindMode,
    work: FindWork,
    pub find_results_scroll: UniformListScrollHandle,
}

enum FindMode {
    Find,
    Replace { prior_fuzzy: bool },
}

enum FindWork {
    Idle,
    Debouncing { _task: Task<()> },
}

impl FindState {
    pub fn new(inspector_find: Entity<InputState>, replacement: Entity<InputState>) -> Self {
        Self {
            inspector_find,
            replacement,
            mode: FindMode::Find,
            work: FindWork::Idle,
            find_results_scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn replacing(&self) -> bool {
        matches!(self.mode, FindMode::Replace { .. })
    }

    pub fn enter_replace(&mut self, fuzzy: &mut bool) {
        if matches!(self.mode, FindMode::Find) {
            self.mode = FindMode::Replace {
                prior_fuzzy: *fuzzy,
            };
        }
        *fuzzy = false;
    }

    pub fn enter_find(&mut self, fuzzy: &mut bool) {
        if let FindMode::Replace { prior_fuzzy } = std::mem::replace(&mut self.mode, FindMode::Find)
        {
            *fuzzy = prior_fuzzy;
        }
    }

    pub fn searching(&self) -> bool {
        matches!(self.work, FindWork::Debouncing { .. })
    }

    pub fn debounce_search(&mut self, task: Task<()>) {
        self.work = FindWork::Debouncing { _task: task };
    }

    pub fn cancel_search(&mut self) {
        self.work = FindWork::Idle;
    }
}

#[derive(Default)]
pub struct ImeState {
    pub input_epoch: u64,
    phase: ImePhase,
}

#[derive(Default)]
enum ImePhase {
    #[default]
    Idle,
    Marked(WordComposition),
}

impl ImeState {
    pub fn composition(&self) -> Option<&WordComposition> {
        match &self.phase {
            ImePhase::Idle => None,
            ImePhase::Marked(composition) => Some(composition),
        }
    }

    pub fn composition_mut(&mut self) -> Option<&mut WordComposition> {
        match &mut self.phase {
            ImePhase::Idle => None,
            ImePhase::Marked(composition) => Some(composition),
        }
    }

    pub fn composing(&self) -> bool {
        matches!(self.phase, ImePhase::Marked(_))
    }

    pub fn mark(&mut self, composition: WordComposition) {
        self.phase = ImePhase::Marked(composition);
    }

    pub fn unmark(&mut self) {
        self.phase = ImePhase::Idle;
    }

    pub fn reset(&mut self) {
        self.unmark();
        self.input_epoch = self.input_epoch.wrapping_add(1);
    }
}

pub struct WordComposition {
    pub source: Selection,
    pub replacement: Selection,
    pub revision: u64,
    pub selected: Range<usize>,
    pub preedit: String,
}

impl WordComposition {
    pub fn origin(&self) -> skaf_docs::doc::Pos {
        self.replacement.ordered().0
    }

    pub fn is_current(&self, session: &skaf_docs::Session) -> bool {
        self.revision == session.rev() && self.source == session.sel
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommentFilter {
    #[default]
    Open,
    Resolved,
}
