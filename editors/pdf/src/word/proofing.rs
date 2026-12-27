//! Panel-scoped proofing jobs and navigation for the active Word tab.
use super::*;
use gpui::{ScrollStrategy, Task, UniformListScrollHandle};
use serde_json::Value;
use skaf_docs::proofing::{ProofIssueId, ProofKey, ProofKind, ProofReport, ProofSnapshot};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(super) const PROOF_ROW_HEIGHT: Pixels = px(42.);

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
    Dictionary(DetailRequest, bool),
}

struct Scan {
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Panel {
    sequence: u64,
    pub request: Option<Request>,
    pending_scan: Option<Duration>,
    scan: Option<Scan>,
    observer: Option<Task<()>>,
    pub report: Option<ProofReport>,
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

    pub fn close(&mut self) {
        self.cancel_scan();
        self.request = None;
        self.pending_scan = None;
        self.observer = None;
        self.report = None;
        self.selected = None;
        self.detail = None;
        self.pending_detail = false;
        self.scroll = Default::default();
    }

    pub fn selected_row(&self) -> Option<usize> {
        let selected = &self.selected.as_ref()?.issue;
        self.report
            .as_ref()?
            .issues
            .iter()
            .position(|issue| issue == selected)
    }

    pub fn can_continue(&self) -> bool {
        let Some(report) = &self.report else {
            return self.selected.is_some();
        };
        self.selected.is_some()
            && match self.selected_row() {
                Some(index) => report.more && index + 1 == report.issues.len(),
                None => true,
            }
    }
}

impl Editor {
    fn visible_proof(&self) -> Option<(WordId, ProofKey)> {
        let id = self.words.active?;
        let tab = self.words.tabs.get(&id)?;
        (tab.inspector && tab.panel == DocsPanel::Proof)
            .then(|| (id, ProofKey::current(&tab.session)))
    }

    fn current_proof(&self, request: Request) -> bool {
        self.words.proof.request == Some(request)
            && self.visible_proof() == Some((request.tab, request.key))
    }

    pub(crate) fn close_word_proof(&mut self) {
        if self.words.proof.request.is_some() {
            self.words.proof.close();
        }
    }

    pub(super) fn sync_word_proof(&mut self, cx: &mut Context<Self>) {
        let Some((tab, key)) = self.visible_proof() else {
            if self.words.proof.request.is_some() {
                self.close_word_proof();
            }
            return;
        };
        let panel = &mut self.words.proof;
        if panel
            .request
            .is_some_and(|request| request.tab == tab && request.key == key)
        {
            return;
        }
        panel.pending_scan = Some(if panel.request.is_some() {
            DEBOUNCE
        } else {
            Duration::ZERO
        });
        panel.cancel_scan();
        panel.request = Some(Request {
            tab,
            key,
            sequence: panel.next_sequence(),
        });
        panel.report = None;
        panel.selected = None;
        panel.detail = None;
        panel.pending_detail = false;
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
        if panel.scan.is_some() {
            return;
        }
        let Some((request, delay)) = panel.request.zip(panel.pending_scan.take()) else {
            return;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        #[cfg(test)]
        let gate = panel.scan_gate.take();
        let task = cx.spawn(async move |editor, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let snapshot = editor
                .read_with(cx, |editor, _| {
                    if stop.load(Ordering::Relaxed) || !editor.current_proof(request) {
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
                if editor.current_proof(request) {
                    let panel = &mut editor.words.proof;
                    panel.report = report;
                    if let Some(row) = panel.selected_row() {
                        panel.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                    }
                }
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

    fn current_proof_detail(&self, request: &DetailRequest) -> bool {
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
        panel.pending_detail = false;
        panel.selected = issue.map(|issue| DetailRequest {
            report,
            issue,
            sequence: panel.next_sequence(),
        });
        panel.detail = panel.selected.as_ref().map(|_| result);
        if let Some(row) = panel.selected_row() {
            panel.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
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
        panel.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        let focus = self.focus.clone();
        if self.word().is_some_and(|tab| tab.composition.is_some()) {
            self.end_word_input();
        }
        if let Some(tab) = self.word_mut() {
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
        } else if let Some(count) = panel
            .report
            .as_ref()
            .map(|report| report.issues.len())
            .filter(|&count| count != 0)
        {
            let index = panel.selected_row().map_or(0, |index| (index + 1) % count);
            self.select_proof_row(request, index, w, cx);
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
            CommandTarget::Dictionary(selected, true) => ("review.addToDictionary", selected),
            CommandTarget::Dictionary(selected, false) => ("review.ignoreAll", selected),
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
        let (Some(tab), Some(report)) = (self.word(), panel.report.as_ref()) else {
            return Vec::new();
        };
        if !self.current_proof(request) {
            return Vec::new();
        }
        let colors = self.colors();
        range
            .filter_map(|index| {
                let issue = report.issues.get(index)?;
                let para = tab.session.doc.para(request.key.story, &issue.path)?;
                let word = para.text.get(issue.start..issue.end)?;
                let text: String = if word.trim().is_empty() {
                    "Whitespace".into()
                } else {
                    word.chars().take(72).collect()
                };
                let kind = match issue.kind {
                    ProofKind::Spelling => "Spelling",
                    ProofKind::Grammar => "Grammar",
                };
                let active = panel
                    .selected
                    .as_ref()
                    .is_some_and(|selected| selected.issue == *issue);
                let context = proof_row_context(&para.text, issue.start, issue.end);
                let button = action_button(
                    ("word-proof-issue", index),
                    format!("{kind} issue {}: {text}", index + 1),
                    cx.listener(move |editor, _, w, cx| {
                        editor.select_proof_row(request, index, w, cx)
                    }),
                )
                .h(PROOF_ROW_HEIGHT - px(2.))
                .w_full()
                .px(px(6.))
                .gap(px(7.))
                .justify_start()
                .selected(active)
                .child(
                    div()
                        .flex_none()
                        .w(px(2.))
                        .h(px(18.))
                        .rounded_full()
                        .when(active, |bar| bar.bg(colors.primary)),
                )
                .child(
                    col()
                        .items_start()
                        .flex_1()
                        .min_w_0()
                        .line_height(relative(1.25))
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(text),
                        )
                        .when_some(context, |row, context| {
                            row.child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(colors.muted)
                                    .child(context),
                            )
                        }),
                )
                .when(show_kind, |button| {
                    button.child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(colors.muted)
                            .child(kind),
                    )
                });
                Some(div().h(PROOF_ROW_HEIGHT).pt(px(1.)).child(button))
            })
            .collect()
    }
}

fn proof_row_context(text: &str, start: usize, end: usize) -> Option<String> {
    let before = text.get(..start)?;
    let after = text.get(end..)?;
    let mut left = before
        .char_indices()
        .rev()
        .nth(19)
        .map_or(0, |(offset, _)| offset);
    let mut right = after
        .char_indices()
        .nth(32)
        .map_or(after.len(), |(offset, _)| offset);
    if before[left..].trim().is_empty() && after[..right].trim().is_empty() {
        return None;
    }
    let prefix = if left > 0 { "…" } else { "" };
    let suffix = if right < after.len() { "…" } else { "" };
    if left > 0
        && let Some(space) = before[left..].find(char::is_whitespace)
    {
        left += space;
    }
    if right < after.len()
        && let Some(space) = after[..right].rfind(char::is_whitespace)
    {
        right = space;
    }
    let snippet = text
        .get(left..end + right)?
        .replace(['\n', '\r', '\t', '\u{fffc}'], " ");
    Some(format!("{prefix}{}{suffix}", snippet.trim()))
}
