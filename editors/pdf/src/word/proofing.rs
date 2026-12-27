//! Background proofing and review navigation for the active Word tab.
use super::*;
use gpui::{ScrollStrategy, Task, UniformListScrollHandle};
use serde_json::Value;
use skaf_docs::proofing::{ProofIssueId, ProofKey, ProofKind, ProofReport, ProofSnapshot};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const PROOF_ROW_HEIGHT: Pixels = px(32.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ProofFilter {
    #[default]
    All,
    Spelling,
    Grammar,
}

impl ProofFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Spelling, Self::Grammar];

    pub fn matches(self, kind: ProofKind) -> bool {
        match self {
            Self::All => true,
            Self::Spelling => kind == ProofKind::Spelling,
            Self::Grammar => kind == ProofKind::Grammar,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Spelling => "Spelling",
            Self::Grammar => "Grammar",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Spelling => 1,
            Self::Grammar => 2,
        }
    }
}

const DEBOUNCE: Duration = Duration::from_millis(150);
const DICTIONARY_REFRESH: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Request {
    pub tab: WordId,
    pub key: ProofKey,
    sequence: u64,
}

#[derive(Clone)]
pub(super) struct DetailRequest {
    pub report: Request,
    pub issue: ProofIssueId,
    sequence: u64,
}

pub(super) enum CommandTarget {
    Continue(DetailRequest),
    Replace(DetailRequest, String),
    Dictionary(DetailRequest),
}

struct Scan {
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

pub(super) struct DisplayReport {
    pub request: Request,
    pub issues: Vec<ProofIssueId>,
    pub more: bool,
    pub spelling_count: usize,
    pub grammar_count: usize,
    pub groups: Vec<IssueGroup>,
    group_by_issue: Vec<(usize, usize)>,
}

pub(super) struct IssueGroup {
    pub kind: ProofKind,
    label: String,
    indices: Vec<usize>,
}

impl DisplayReport {
    fn new(request: Request, report: ProofReport, doc: &WordDocument) -> Self {
        let mut groups: Vec<IssueGroup> = Vec::new();
        let mut spelling = std::collections::HashMap::new();
        let mut group_by_issue = Vec::new();
        let mut spelling_count = 0;
        let mut grammar_count = 0;
        for (index, issue) in report.issues.iter().enumerate() {
            match issue.kind {
                ProofKind::Spelling => spelling_count += 1,
                ProofKind::Grammar => grammar_count += 1,
            }
            let text = doc
                .para(request.key.story, &issue.path)
                .and_then(|para| para.text.get(issue.start..issue.end))
                .unwrap_or_default();
            let group_index = if issue.kind == ProofKind::Spelling && !text.is_empty() {
                *spelling.entry(text.to_owned()).or_insert(groups.len())
            } else {
                groups.len()
            };
            if group_index == groups.len() {
                let label = if text.trim().is_empty() {
                    if text.len() > 1 && text.chars().all(|ch| ch == ' ') {
                        "Extra space".into()
                    } else {
                        "Whitespace".into()
                    }
                } else {
                    text.chars().take(72).collect()
                };
                groups.push(IssueGroup {
                    kind: issue.kind,
                    label,
                    indices: Vec::new(),
                });
            }
            let group = &mut groups[group_index];
            group_by_issue.push((group_index, group.indices.len()));
            group.indices.push(index);
        }
        Self {
            request,
            issues: report.issues,
            more: report.more,
            spelling_count,
            grammar_count,
            groups,
            group_by_issue,
        }
    }

    pub fn count_for(&self, filter: ProofFilter) -> usize {
        match filter {
            ProofFilter::All => self.issues.len(),
            ProofFilter::Spelling => self.spelling_count,
            ProofFilter::Grammar => self.grammar_count,
        }
    }

    pub fn visible_groups(&self, filter: ProofFilter) -> Vec<usize> {
        self.groups
            .iter()
            .enumerate()
            .filter(|(_, group)| filter.matches(group.kind))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn first_for(&self, filter: ProofFilter) -> Option<usize> {
        if self.more {
            self.issues
                .iter()
                .position(|issue| filter.matches(issue.kind))
        } else {
            self.groups
                .iter()
                .find(|group| filter.matches(group.kind))
                .and_then(|group| group.indices.first().copied())
        }
    }

    fn adjacent(&self, index: usize, next: bool, filter: ProofFilter) -> Option<usize> {
        // A capped report must end at the last source occurrence so F7 can
        // continue past the report boundary without skipping any findings.
        if self.more {
            return if next {
                ((index + 1)..self.issues.len())
                    .find(|&candidate| filter.matches(self.issues[candidate].kind))
            } else {
                (0..index)
                    .rev()
                    .find(|&candidate| filter.matches(self.issues[candidate].kind))
            };
        }
        let &(group, offset) = self.group_by_issue.get(index)?;
        if !filter.matches(self.groups[group].kind) {
            return self.first_for(filter);
        }
        let indices = &self.groups[group].indices;
        if next {
            indices.get(offset + 1).copied().or_else(|| {
                self.groups[group + 1..]
                    .iter()
                    .find(|candidate| filter.matches(candidate.kind))
                    .and_then(|candidate| candidate.indices.first().copied())
            })
        } else if let Some(previous) = offset.checked_sub(1) {
            indices.get(previous).copied()
        } else {
            self.groups[..group]
                .iter()
                .rev()
                .find(|candidate| filter.matches(candidate.kind))
                .and_then(|candidate| candidate.indices.last().copied())
        }
    }

    fn resume_index(&self, previous: &Self, selected: usize, filter: ProofFilter) -> Option<usize> {
        let mut candidate = Some(selected);
        while let Some(index) = candidate {
            if let Some(found) = self
                .issues
                .iter()
                .position(|id| *id == previous.issues[index] && filter.matches(id.kind))
            {
                return Some(found);
            }
            candidate = previous.adjacent(index, true, filter);
        }
        self.first_for(filter)
    }

    pub fn occurrence(&self, issue_index: usize) -> Option<String> {
        let &(group, offset) = self.group_by_issue.get(issue_index)?;
        let count = self.groups[group].indices.len();
        (count > 1).then(|| {
            if self.more {
                format!("{} · {count} listed", offset + 1)
            } else {
                format!("{} of {count}", offset + 1)
            }
        })
    }

    pub fn group_count(&self, issue_index: usize) -> usize {
        self.group_by_issue
            .get(issue_index)
            .map_or(1, |&(group, _)| self.groups[group].indices.len())
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Panel {
    sequence: u64,
    review_open: bool,
    pub request: Option<Request>,
    pending_scan: bool,
    debounce: Option<Task<()>>,
    scan: Option<Scan>,
    observer: Option<Task<()>>,
    pub report: Option<DisplayReport>,
    pub filter: ProofFilter,
    pub selected: Option<DetailRequest>,
    pub detail: Option<Value>,
    pending_detail: bool,
    details: Option<Task<()>>,
    pub scroll: UniformListScrollHandle,
    #[cfg(test)]
    scan_gate: Option<async_channel::Receiver<()>>,
    #[cfg(test)]
    detail_gate: Option<async_channel::Receiver<()>>,
}

impl Panel {
    fn next_sequence(&mut self) -> u64 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    fn cancel_scan(&self) {
        if let Some(scan) = &self.scan {
            scan.cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn reset_review(&mut self) {
        self.filter = ProofFilter::All;
        self.selected = None;
        self.detail = None;
        self.pending_detail = false;
        self.scroll = Default::default();
    }

    fn close(&mut self) {
        self.cancel_scan();
        self.request = None;
        self.pending_scan = false;
        self.debounce = None;
        self.observer = None;
        self.report = None;
        self.review_open = false;
        self.reset_review();
    }

    fn select_report_issue(&mut self, index: Option<usize>) {
        if self.selected.is_none()
            && let Some(report) = &self.report
            && let Some(issue) = index.and_then(|index| report.issues.get(index)).cloned()
        {
            self.selected = Some(DetailRequest {
                report: report.request,
                issue,
                sequence: self.next_sequence(),
            });
            self.pending_detail = true;
        }
        if let Some(row) = self.selected_row() {
            self.reveal_row(row);
        }
    }

    fn reveal_row(&self, row: usize) {
        if let Some(report) = &self.report
            && let Some(&(group, _)) = report.group_by_issue.get(row)
            && let Some(position) = report
                .visible_groups(self.filter)
                .iter()
                .position(|&candidate| candidate == group)
        {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
    }

    pub fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        let report = self.report.as_ref()?;
        if selected.report != report.request {
            return None;
        }
        report
            .issues
            .iter()
            .position(|issue| *issue == selected.issue)
    }

    pub fn adjacent(&self, next: bool) -> Option<usize> {
        let report = self
            .report
            .as_ref()
            .filter(|report| Some(report.request) == self.request)?;
        match self.selected_row() {
            Some(index) => report.adjacent(index, next, self.filter),
            None if next => report.first_for(self.filter),
            None => None,
        }
    }

    pub fn can_continue(&self) -> bool {
        if self.selected.as_ref().map(|selected| selected.report) != self.request {
            return false;
        }
        let Some(report) = &self.report else {
            return self.selected.is_some();
        };
        self.selected.is_some()
            && match self.selected_row() {
                Some(index) => report.more && report.adjacent(index, true, self.filter).is_none(),
                None => true,
            }
    }
}

impl Editor {
    fn proof_target(&self) -> Option<(WordId, ProofKey, bool)> {
        let id = self.words.active?;
        let tab = self.words.tabs.get(&id)?;
        let review_open = tab.proof_open();
        let footer_visible =
            tab.pages && self.focus_mode.is_none() && !tab.showing_autofill_preview();
        (review_open || footer_visible).then(|| (id, ProofKey::current(&tab.session), review_open))
    }

    fn current_proof_scan(&self, request: Request) -> bool {
        self.words.proof.request == Some(request)
            && self
                .proof_target()
                .is_some_and(|(tab, key, _)| (tab, key) == (request.tab, request.key))
    }

    fn current_proof(&self, request: Request) -> bool {
        self.current_proof_scan(request) && self.word().is_some_and(WordTab::proof_open)
    }

    pub(super) fn word_proof_count(&self) -> Option<(usize, bool)> {
        let report = self.words.proof.report.as_ref()?;
        self.current_proof_scan(report.request)
            .then(|| (report.count_for(ProofFilter::All), report.more))
    }

    pub(crate) fn close_word_proof(&mut self) {
        if self.words.proof.request.is_some() {
            self.words.proof.close();
        }
    }

    pub(super) fn sync_word_proof(&mut self, cx: &mut Context<Self>) {
        let Some((tab, key, review_open)) = self.proof_target() else {
            self.close_word_proof();
            return;
        };
        let panel = &mut self.words.proof;
        let opening_review = review_open && !panel.review_open;
        if panel.review_open && !review_open {
            panel.reset_review();
        }
        panel.review_open = review_open;
        if panel
            .request
            .is_some_and(|request| request.tab == tab && request.key == key)
        {
            if opening_review {
                let first = panel
                    .report
                    .as_ref()
                    .filter(|report| Some(report.request) == panel.request)
                    .and_then(|report| report.first_for(panel.filter));
                panel.select_report_issue(first);
                if panel.debounce.take().is_some() {
                    panel.pending_scan = true;
                    self.start_proof_scan(cx);
                }
                self.start_proof_details(cx);
            }
            return;
        }
        let debounce = panel.request.is_some() && !opening_review;
        panel.debounce = None;
        panel.pending_scan = !debounce;
        panel.cancel_scan();
        let same_story = panel
            .request
            .is_some_and(|request| request.tab == tab && request.key.story == key.story);
        panel.request = Some(Request {
            tab,
            key,
            sequence: panel.next_sequence(),
        });
        panel.pending_detail = false;
        if !same_story {
            panel.report = None;
            panel.selected = None;
            panel.detail = None;
            panel.scroll = Default::default();
        }
        if debounce {
            panel.debounce = Some(cx.spawn(async move |editor, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                let _ = editor.update(cx, |editor, cx| {
                    editor.words.proof.debounce = None;
                    editor.words.proof.pending_scan = true;
                    editor.start_proof_scan(cx);
                });
            }));
        }
        if panel.observer.is_none() {
            panel.observer = Some(cx.spawn(async move |editor, cx| {
                loop {
                    cx.background_executor().timer(DICTIONARY_REFRESH).await;
                    if editor
                        .update(cx, |editor, cx| {
                            let previous = editor.words.proof.request;
                            editor.sync_word_proof(cx);
                            if previous != editor.words.proof.request {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        self.start_proof_scan(cx);
    }

    fn start_proof_scan(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.words.proof;
        if panel.scan.is_some() || !panel.pending_scan {
            return;
        }
        let Some(request) = panel.request else {
            return;
        };
        panel.pending_scan = false;
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        #[cfg(test)]
        let gate = panel.scan_gate.take();
        let task = cx.spawn(async move |editor, cx| {
            let snapshot = editor
                .read_with(cx, |editor, _| {
                    if stop.load(Ordering::Relaxed) || !editor.current_proof_scan(request) {
                        return None;
                    }
                    ProofSnapshot::new(&editor.word()?.session, request.key)
                })
                .ok()
                .flatten();
            let report = if let Some(snapshot) = snapshot {
                cx.background_spawn(async move { snapshot.scan(|| stop.load(Ordering::Relaxed)) })
                    .await
            } else {
                None
            };
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            let _ = editor.update(cx, |editor, cx| {
                if editor.current_proof_scan(request) {
                    let report = report
                        .zip(editor.word())
                        .map(|(report, tab)| DisplayReport::new(request, report, &tab.session.doc));
                    let panel = &mut editor.words.proof;
                    let filter = panel.filter;
                    let index = panel
                        .selected_row()
                        .zip(panel.report.as_ref())
                        .zip(report.as_ref())
                        .map_or_else(
                            || {
                                report
                                    .as_ref()
                                    .and_then(|updated| updated.first_for(filter))
                            },
                            |((selected, previous), updated)| {
                                updated.resume_index(previous, selected, filter)
                            },
                        );
                    panel.report = report;
                    if panel
                        .selected
                        .as_ref()
                        .is_some_and(|selected| selected.report != request)
                    {
                        panel.selected = None;
                        panel.detail = None;
                    }
                    if panel.review_open {
                        panel.select_report_issue(index);
                    }
                }
                editor.start_proof_details(cx);
                editor.words.proof.scan = None;
                editor.sync_word_proof(cx);
                editor.start_proof_scan(cx);
                cx.notify();
            });
        });
        panel.scan = Some(Scan {
            cancelled,
            _task: task,
        });
    }

    pub(super) fn current_proof_detail(&self, request: &DetailRequest) -> bool {
        self.current_proof(request.report)
            && self.words.proof.selected.as_ref().is_some_and(|selected| {
                selected.sequence == request.sequence && selected.issue == request.issue
            })
    }

    fn start_proof_details(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.words.proof;
        if panel.details.is_some() || !panel.pending_detail {
            return;
        }
        panel.pending_detail = false;
        let Some(request) = panel.selected.clone() else {
            return;
        };
        if !self.current_proof_detail(&request) {
            return;
        }
        let Some(snapshot) = self.word().and_then(|tab| {
            ProofSnapshot::for_issue(&tab.session, request.report.key, &request.issue)
        }) else {
            return;
        };
        #[cfg(test)]
        let gate = self.words.proof.detail_gate.take();
        let issue = request.issue.clone();
        self.words.proof.details = Some(cx.spawn(async move |editor, cx| {
            let detail = cx
                .background_spawn(async move { snapshot.details(&issue) })
                .await;
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            let _ = editor.update(cx, |editor, cx| {
                if editor.current_proof_detail(&request) {
                    editor.words.proof.detail = detail;
                }
                editor.words.proof.details = None;
                editor.start_proof_details(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn show_proof_f7(
        &mut self,
        issue: Option<ProofIssueId>,
        result: Value,
        cx: &mut Context<Self>,
    ) {
        self.sync_word_proof(cx);
        let panel = &mut self.words.proof;
        let Some(report) = panel.request else { return };
        if let Some(issue) = &issue
            && !panel.filter.matches(issue.kind)
        {
            panel.filter = ProofFilter::All;
        }
        panel.pending_detail = false;
        panel.selected = issue.map(|issue| DetailRequest {
            report,
            issue,
            sequence: panel.next_sequence(),
        });
        panel.detail = panel.selected.as_ref().map(|_| result);
        if let Some(row) = panel.selected_row() {
            panel.reveal_row(row);
        }
    }

    pub(super) fn select_proof_row(
        &mut self,
        request: Request,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.current_proof(request) {
            return;
        }
        let panel = &mut self.words.proof;
        let Some(issue) = panel
            .report
            .as_ref()
            .filter(|report| report.request == request)
            .and_then(|report| report.issues.get(index))
            .cloned()
        else {
            return;
        };
        let selection = issue.selection(request.key.story);
        panel.selected = Some(DetailRequest {
            report: request,
            issue,
            sequence: panel.next_sequence(),
        });
        panel.detail = None;
        panel.pending_detail = true;
        panel.reveal_row(index);
        let focus = self.focus.clone();
        if self.word().is_some_and(|tab| tab.composition.is_some()) {
            self.end_word_input();
        }
        if let Some(tab) = self.word_mut() {
            tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
            tab.session.close_typing();
            tab.session.column = None;
            tab.session.column_mode = false;
            tab.session.also_selected.clear();
            tab.session.set_selection(selection);
            if let Some(caret) = tab
                .session
                .layout()
                .caret_on(&tab.session.sel.drag.end, tab.session.page_hint)
            {
                tab.session.page_hint = caret.page;
                tab.view.page = caret.page;
                tab.reveal = Some(stack::Reveal::Caret);
            }
            w.notify_text_selection_changed(&focus);
        }
        self.start_proof_details(cx);
        cx.notify();
    }

    pub(super) fn set_proof_filter(
        &mut self,
        filter: ProofFilter,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.words.proof.filter == filter {
            return;
        }
        self.words.proof.filter = filter;
        self.words.proof.scroll = Default::default();
        let request = self.words.proof.request;
        let keep_selected = self
            .words
            .proof
            .selected
            .as_ref()
            .is_some_and(|selected| filter.matches(selected.issue.kind));
        if !keep_selected {
            let next = self
                .words
                .proof
                .report
                .as_ref()
                .and_then(|report| report.first_for(filter));
            if let (Some(request), Some(index)) = (request, next) {
                self.select_proof_row(request, index, w, cx);
                return;
            }
            self.words.proof.selected = None;
            self.words.proof.detail = None;
            self.words.proof.pending_detail = false;
        } else if let Some(row) = self.words.proof.selected_row() {
            self.words.proof.reveal_row(row);
        }
        cx.notify();
    }

    pub(super) fn next_proof_row(
        &mut self,
        request: Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.current_proof(request) {
            return;
        }
        let panel = &self.words.proof;
        if panel.can_continue() {
            if let Some(selected) = &panel.selected {
                self.run_proof_action(CommandTarget::Continue(selected.clone()), w, cx);
            }
        } else if let Some(index) = panel.adjacent(true) {
            self.select_proof_row(request, index, w, cx);
        }
    }

    pub(super) fn previous_proof_row(
        &mut self,
        request: Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_proof(request)
            && let Some(previous) = self.words.proof.adjacent(false)
        {
            self.select_proof_row(request, previous, w, cx);
        }
    }

    pub(super) fn ignore_proof(
        &mut self,
        selected: &DetailRequest,
        all: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.current_proof_detail(selected) {
            return;
        }
        let Some(original) = self
            .words
            .proof
            .detail
            .as_ref()
            .and_then(|detail| detail["text"].as_str())
            .map(str::to_owned)
        else {
            return;
        };
        if let Some(tab) = self.word_mut()
            && skaf_docs::proofing::ignore_finding(
                &mut tab.session,
                selected.report.key,
                &selected.issue,
                &original,
                all,
            )
        {
            self.sync_word_proof(cx);
            cx.notify();
        }
    }

    pub(super) fn undo_proof_ignore(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.word_mut()
            && skaf_docs::proofing::undo_ignore(&mut tab.session)
        {
            self.sync_word_proof(cx);
            cx.notify();
        }
    }

    pub(super) fn run_proof_action(
        &mut self,
        action: CommandTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, selected) = match &action {
            CommandTarget::Continue(selected) => ("review.spelling", selected),
            CommandTarget::Replace(selected, _) => ("review.applySuggestion", selected),
            CommandTarget::Dictionary(selected) => ("review.addToDictionary", selected),
        };
        if !self.current_proof_detail(selected) || !self.word_command_enabled(id) {
            self.sync_word_proof(cx);
            return;
        }
        self.apply_word_operation((id, serde_json::json!({})), Some(action), false, w, cx);
    }

    #[cfg(test)]
    pub(crate) fn hold_word_proof_scan(&mut self) -> async_channel::Sender<()> {
        let (release, gate) = async_channel::bounded(1);
        self.words.proof.scan_gate = Some(gate);
        release
    }

    #[cfg(test)]
    pub(crate) fn hold_word_proof_details(&mut self) -> async_channel::Sender<()> {
        let (release, gate) = async_channel::bounded(1);
        self.words.proof.detail_gate = Some(gate);
        release
    }
}

impl Editor {
    pub(super) fn refresh_word_proof(&mut self, cx: &mut Context<Self>) {
        self.close_word_proof();
        self.sync_word_proof(cx);
        cx.notify();
    }

    pub(super) fn proof_issue_rows(
        &self,
        request: Request,
        range: std::ops::Range<usize>,
        show_kind: bool,
        cx: &Context<Self>,
    ) -> Vec<Div> {
        use ::ui::action_button;
        let panel = &self.words.proof;
        let Some(report) = panel
            .report
            .as_ref()
            .filter(|report| report.request == request)
        else {
            return Vec::new();
        };
        let visible = report.visible_groups(panel.filter);
        let enabled = self.current_proof(request);
        let colors = self.colors();
        let grammar_dot = if colors.dark {
            rgb(0x60a5fa)
        } else {
            rgb(0x2563eb)
        };
        range
            .filter_map(|visible_index| {
                let &group_index = visible.get(visible_index)?;
                let group = report.groups.get(group_index)?;
                let index = *group.indices.first()?;
                let issue = report.issues.get(index)?;
                let active = panel
                    .selected_row()
                    .is_some_and(|selected| group.indices.contains(&selected));
                let label = group.label.clone();
                let count = group.indices.len();
                let metadata = match issue.kind {
                    ProofKind::Spelling if report.more => format!("{count} listed"),
                    ProofKind::Spelling if count == 1 => "1 match".to_owned(),
                    ProofKind::Spelling => format!("{count} matches"),
                    ProofKind::Grammar if show_kind => "Grammar".to_owned(),
                    ProofKind::Grammar => String::new(),
                };
                let dot = match issue.kind {
                    ProofKind::Spelling => colors.danger,
                    ProofKind::Grammar => grammar_dot,
                };
                let button = action_button(
                    ("word-proof-issue", index),
                    format!("{label}, {metadata}"),
                    cx.listener(move |editor, _, w, cx| {
                        editor.select_proof_row(request, index, w, cx)
                    }),
                )
                .enabled(enabled)
                .h(PROOF_ROW_HEIGHT - px(2.))
                .w_full()
                .px(px(8.))
                .gap(px(7.))
                .justify_start()
                .selected(active)
                .child(div().flex_none().size(px(6.)).rounded_full().bg(dot))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .when(!metadata.is_empty(), |button| {
                    button.child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(if active { colors.accent } else { colors.muted })
                            .child(metadata),
                    )
                });
                Some(div().h(PROOF_ROW_HEIGHT).pt(px(1.)).child(button))
            })
            .collect()
    }
}
