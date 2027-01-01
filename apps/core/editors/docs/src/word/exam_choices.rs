use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) mod view;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Selection,
    Manual,
    Document,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Auto,
    Columns(u8),
}

#[derive(Deserialize)]
struct Report {
    revision: String,
    #[serde(default)]
    selection: Value,
    items: Vec<ChoiceGroup>,
    #[serde(skip)]
    observed: (u64, u64, u64),
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Status {
    Compact,
    Stacked,
    Skipped,
}

#[derive(Deserialize)]
struct ChoiceGroup {
    id: usize,
    question: String,
    status: Status,
    changed: bool,
    reason: Option<String>,
    columns: Option<usize>,
    #[serde(default)]
    choices: Vec<String>,
    #[serde(default)]
    choice_order: Vec<usize>,
    #[serde(default)]
    marked: bool,
}

impl ChoiceGroup {
    fn column_count(&self) -> usize {
        self.columns
            .unwrap_or(if self.status == Status::Compact { 4 } else { 1 })
            .clamp(1, 4)
    }

    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        if query.bytes().all(|byte| byte.is_ascii_digit()) {
            let number = self
                .question
                .trim_start()
                .split(|ch: char| !ch.is_ascii_digit())
                .next();
            return number == Some(query);
        }
        self.question.to_lowercase().contains(query)
    }
}

struct ItemPreview {
    id: usize,
    layout: Layout,
    report: Result<Report>,
}

enum QuestionReview {
    Unselected,
    Selected(usize),
    Preview(ItemPreview),
}

enum ReviewProgress {
    Reviewing,
    AppliedItem,
}

pub struct ExamChoices {
    tab: WordId,
    has_selection: bool,
    scope: Scope,
    layout: Layout,
    report: Result<Report>,
    excluded: BTreeSet<usize>,
    question: QuestionReview,
    progress: ReviewProgress,
    search: Entity<InputState>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

fn parameters(scope: Scope, layout: Layout, only: Option<usize>) -> Value {
    let mut params = json!({
        "scope": match scope {
            Scope::Selection => "selection",
            Scope::Manual => "manual",
            Scope::Document => "all",
        },
        "layout": match layout {
            Layout::Auto => "auto",
            Layout::Columns(1) => "stacked",
            Layout::Columns(_) => "columns",
        },
    });
    if let Layout::Columns(columns @ 2..=4) = layout {
        params["columns"] = json!(columns);
    }
    if let Some(id) = only {
        params["only"] = json!(id);
    }
    params
}

fn scan(tab: &mut WordTab, scope: Scope, layout: Layout, only: Option<usize>) -> Result<Report> {
    let result = tab
        .session
        .run("para.previewExamChoices", &parameters(scope, layout, only))?;
    let mut report: Report = serde_json::from_value(result)?;
    report.observed = preview_revision(&tab.session);
    Ok(report)
}

fn preview_revision(session: &WordSession) -> (u64, u64, u64) {
    (
        session.document_id(),
        session.rev(),
        session.ime_body_epoch(),
    )
}

fn body_selection(tab: &WordTab) -> bool {
    let (start, end) = tab.session.sel.ordered_refs();
    start != end
        && start.story == skaf_docs::doc::StoryRef::Body
        && end.story == start.story
        && start.path.depth() == 0
        && end.path.depth() == 0
}

impl ExamChoices {
    pub fn changes(&self) -> usize {
        self.groups()
            .iter()
            .filter(|item| item.changed && !self.excluded.contains(&item.id))
            .count()
    }

    pub fn applied_item(&self) -> bool {
        matches!(self.progress, ReviewProgress::AppliedItem)
    }

    fn selected(&self) -> Option<usize> {
        match &self.question {
            QuestionReview::Unselected => None,
            QuestionReview::Selected(id) => Some(*id),
            QuestionReview::Preview(item) => Some(item.id),
        }
    }

    fn select(&mut self, id: Option<usize>) {
        self.question = id.map_or(QuestionReview::Unselected, QuestionReview::Selected);
    }

    fn item(&self) -> Option<&ItemPreview> {
        match &self.question {
            QuestionReview::Preview(item) => Some(item),
            _ => None,
        }
    }

    fn groups(&self) -> &[ChoiceGroup] {
        self.report
            .as_ref()
            .map_or(&[], |report| report.items.as_slice())
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    fn fallback_selection(&self, cx: &App) -> Option<usize> {
        let query = self.query(cx);
        let mut matches = self.groups().iter().filter(|item| item.matches(&query));
        let first = matches.next()?;
        self.selected()
            .filter(|id| *id == first.id || matches.any(|item| item.id == *id))
            .or(Some(first.id))
    }
}

pub(in crate::word) trait WordExamChoicesOps: crate::Host {
    fn open_exam_choices(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_word_equation(w, cx) {
            return;
        }
        self.end_word_input();
        if self
            .word()
            .is_some_and(|t| !t.storage.read_only() && !t.showing_autofill_preview())
        {
            self.show(Form::ExamChoices, w, cx);
        } else {
            self.message(
                "Open an editable Word document to format answer choices.",
                cx,
            );
        }
    }

    fn refresh_exam_choices(
        &mut self,
        scope: Option<Scope>,
        layout: Option<Layout>,
        cx: &mut Context<Self>,
    ) {
        let Some(exam) = self.dialog().and_then(|d| d.exam_choices()) else {
            return;
        };
        if self.active_word() != Some(exam.tab) {
            return;
        }
        let scope = scope.unwrap_or(exam.scope);
        let layout = layout.unwrap_or(exam.layout);
        let Some(tab) = self.word_mut() else { return };
        let has_selection = body_selection(tab);
        let report = scan(tab, scope, layout, None);
        if let Some(dialog) = self.dialog_mut()
            && let Some(exam) = dialog.body.exam_choices_mut()
        {
            let invalidated = scope != exam.scope
                || exam
                    .report
                    .as_ref()
                    .ok()
                    .zip(report.as_ref().ok())
                    .is_none_or(|(old, new)| {
                        old.observed != new.observed || old.selection != new.selection
                    });
            if invalidated {
                exam.excluded.clear();
                exam.select(None);
                exam.list_scroll.set_offset(Point::default());
            }
            *dialog.error = None;
            exam.has_selection = has_selection;
            exam.scope = scope;
            exam.layout = layout;
            exam.report = report;
            exam.select(exam.fallback_selection(cx));
            exam.detail_scroll.set_offset(Point::default());
            if let Some(id) = exam.selected() {
                self.preview_exam_question(id, layout, cx);
            }
            cx.notify();
        }
    }

    fn select_exam_question(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(exam) = self.dialog_mut().and_then(|d| d.body.exam_choices_mut()) {
            exam.select(Some(id));
            exam.detail_scroll.set_offset(Point::default());
            let layout = exam.layout;
            self.preview_exam_question(id, layout, cx);
            cx.notify();
        }
    }

    fn preview_exam_question(&mut self, id: usize, layout: Layout, cx: &mut Context<Self>) {
        let Some(exam) = self.dialog().and_then(|d| d.exam_choices()) else {
            return;
        };
        if self.active_word() != Some(exam.tab)
            || exam.selected() != Some(id)
            || exam.scope == Scope::Manual
        {
            return;
        }
        let scope = exam.scope;
        let Some(tab) = self.word_mut() else { return };
        let report = scan(tab, scope, layout, Some(id));
        if let Some(dialog) = self.dialog_mut()
            && let Some(exam) = dialog.body.exam_choices_mut()
        {
            *dialog.error = None;
            exam.question = QuestionReview::Preview(ItemPreview { id, layout, report });
            cx.notify();
        }
    }

    fn apply_exam_choices(
        &mut self,
        only: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let exam = self
            .dialog()
            .and_then(|d| d.exam_choices())
            .context("Open the formatter first.")?;
        ensure!(
            self.active_word() == Some(exam.tab),
            "Reopen the formatter in this document."
        );
        let scope = exam.scope;
        let (layout, report) = if let Some(id) = only {
            let item = exam
                .item()
                .filter(|item| item.id == id && exam.selected() == Some(id))
                .context("Choose a layout for this question first.")?;
            (item.layout, &item.report)
        } else {
            if exam.changes() == 0 {
                return Ok(());
            }
            (exam.layout, &exam.report)
        };
        let report = report
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        if only.is_some() && !report.items.iter().any(|item| item.changed) {
            return Ok(());
        }
        let session = &self
            .word()
            .context("Open an editable Word document first.")?
            .session;
        let revision = session.rev();
        let selection_changed = scope != Scope::Document && report.selection != json!(session.sel);
        if report.observed != preview_revision(session) || selection_changed {
            self.refresh_exam_choices(None, None, cx);
            anyhow::bail!(
                "The document or selection changed. Review the updated choices before applying."
            );
        }
        let mut params = parameters(scope, layout, only);
        params["revision"] = json!(report.revision);
        params["selection"] = report.selection.clone();
        if only.is_none() {
            params["excluded"] = json!(exam.excluded);
        }
        self.apply_word("para.formatExamChoices", params, false, w, cx);
        if self.word().is_some_and(|tab| tab.session.rev() != revision) {
            if let Some(id) = only {
                self.refresh_after_exam_item(id, cx);
            } else {
                self.close_dialog(w, cx);
                w.focus(self.focus(), cx);
            }
        }
        Ok(())
    }

    fn jump_to_exam_question(&mut self, id: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(exam) = self.dialog().and_then(|d| d.exam_choices()) else {
            return;
        };
        if self.active_word() != Some(exam.tab) {
            return;
        }
        let Ok(report) = &exam.report else { return };
        if self
            .word()
            .is_none_or(|tab| preview_revision(&tab.session) != report.observed)
        {
            self.refresh_exam_choices(None, None, cx);
            return;
        }
        let params = json!({"id": id, "revision": report.revision});
        self.close_dialog(w, cx);
        self.run_word("para.goToExamChoice", params, w, cx);
    }
}
impl<T: crate::Host> WordExamChoicesOps for T {}

pub trait WordExamChoicesExt: crate::Host {
    fn make_exam_choices(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Option<ExamChoices> {
        let id = self.active_word()?;
        let tab = self.word_mut()?;
        let has_selection = body_selection(tab);
        let mut scope = if has_selection {
            Scope::Selection
        } else {
            Scope::Document
        };
        let layout = Layout::Auto;
        let mut report = scan(tab, scope, layout, None);
        if has_selection
            && report.as_ref().is_ok_and(|report| {
                report
                    .items
                    .iter()
                    .all(|item| item.status == Status::Skipped)
            })
        {
            let answers = scan(tab, Scope::Manual, layout, None);
            if answers.as_ref().is_ok_and(|report| {
                report
                    .items
                    .iter()
                    .any(|item| item.status != Status::Skipped)
            }) {
                scope = Scope::Manual;
                report = answers;
            }
        }
        let selected = report
            .as_ref()
            .ok()
            .and_then(|report| report.items.first().map(|group| group.id));
        let item = selected
            .filter(|_| scope != Scope::Manual)
            .map(|id| ItemPreview {
                id,
                layout,
                report: scan(tab, scope, layout, Some(id)),
            });
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("Find question"));
        cx.subscribe_in(&search, w, |editor, source, event: &InputEvent, _, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let Some(exam) = editor
                .dialog_mut()
                .and_then(|d| d.body.exam_choices_mut())
                .filter(|view| view.search == *source)
            else {
                return;
            };
            exam.list_scroll.set_offset(Point::default());
            exam.detail_scroll.set_offset(Point::default());
            let selected = exam.fallback_selection(cx);
            if exam.selected() != selected {
                exam.select(selected);
                if let Some(id) = selected {
                    let layout = exam.layout;
                    editor.preview_exam_question(id, layout, cx);
                }
            }
            cx.notify();
        })
        .detach();
        Some(ExamChoices {
            tab: id,
            has_selection,
            scope,
            layout,
            report,
            question: match item {
                Some(item) => QuestionReview::Preview(item),
                None => selected.map_or(QuestionReview::Unselected, QuestionReview::Selected),
            },
            search,
            excluded: Default::default(),
            progress: ReviewProgress::Reviewing,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
        })
    }

    fn accept_exam_choices(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        self.apply_exam_choices(None, w, cx)
    }
}
impl<T: crate::Host> WordExamChoicesExt for T {}

trait WordExamChoicesLocal: crate::Host {
    fn refresh_after_exam_item(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(exam) = self.dialog().and_then(|d| d.exam_choices()) else {
            return;
        };
        let scope = exam.scope;
        let layout = exam.layout;
        let own_layout = exam.item().map_or(layout, |item| item.layout);
        let Some(tab) = self.word_mut() else { return };
        let report = scan(tab, scope, layout, None);
        if let Some(dialog) = self.dialog_mut()
            && let Some(exam) = dialog.body.exam_choices_mut()
        {
            *dialog.error = None;
            if let Ok(new) = &report {
                // One reviewed answer block changed shape. Question order and stems stay intact.
                let old = exam.groups();
                if old.len() == new.items.len()
                    && old
                        .iter()
                        .zip(&new.items)
                        .all(|(a, b)| a.question == b.question)
                {
                    let selected = old
                        .iter()
                        .zip(&new.items)
                        .find_map(|(a, b)| (a.id == id).then_some(b.id));
                    exam.excluded = old
                        .iter()
                        .zip(&new.items)
                        .filter_map(|(a, b)| {
                            (a.id == id || exam.excluded.contains(&a.id)).then_some(b.id)
                        })
                        .collect();
                    exam.select(selected);
                } else {
                    exam.excluded.clear();
                    exam.select(None);
                }
            }
            exam.report = report;
            exam.select(exam.fallback_selection(cx));
            exam.progress = ReviewProgress::AppliedItem;
            if let Some(id) = exam.selected() {
                self.preview_exam_question(id, own_layout, cx);
            }
            cx.notify();
        }
    }
}
impl<T: crate::Host> WordExamChoicesLocal for T {}
