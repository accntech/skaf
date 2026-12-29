//! Only the visible review lives in the inspector. Park the whole draft, including an
//! in-flight detection task, so arrivals and edits stay with the page that produced them.
use super::*;

impl Editor {
    pub(crate) fn park_studio_review(&mut self) {
        if self.studio.generation.is_some()
            && let Some(origin) = self.studio.origin
        {
            let draft = std::mem::take(&mut self.studio);
            if self.workspace.primary.session.get(origin.0).is_some() {
                self.studio_drafts.insert(origin, draft);
            }
        }
    }

    pub(crate) fn navigate_studio_review(&mut self, page: usize) {
        let destination = self.pdf_active().map(|id| (id, page));
        if self.studio.origin.is_none() || self.studio.origin != destination {
            self.park_studio_review();
            self.studio.reset_page();
        }
        self.sync_studio_review();
    }

    pub(crate) fn sync_studio_review(&mut self) {
        if !self.in_studio() {
            self.park_studio_review();
            self.studio = Studio::default();
            return;
        }
        let Some(id) = self.pdf_active() else { return };
        let key = (id, self.page());
        if self.studio.origin.is_none()
            && let Some(draft) = self.studio_drafts.remove(&key)
        {
            self.studio = draft;
        }
        if self.studio.origin == Some(key)
            && let Some(revision) = self.studio.generation
            && self.doc().map(Document::edit_generation) != Some(revision)
        {
            self.studio = Studio::outdated(key);
        }
    }

    pub(super) fn finish_studio_detection(
        &mut self,
        id: DocId,
        page: usize,
        revision: u64,
        result: std::result::Result<Vec<Edit>, skaf_pdf_engine::EditError>,
        cx: &mut Context<Self>,
    ) {
        let key = (id, page);
        let Some(current) = self
            .workspace
            .primary
            .session
            .get(id)
            .map(Document::edit_generation)
        else {
            return;
        };
        let draft = if self.studio.origin == Some(key) {
            &mut self.studio
        } else if let Some(parked) = self.studio_drafts.get_mut(&key) {
            parked
        } else {
            return;
        };
        if draft.generation != Some(revision) || draft.job.is_none() {
            return;
        }
        draft.job = None;
        if current != revision {
            *draft = Studio::outdated(key);
        } else {
            match result {
                Ok(edits) if edits.is_empty() => {
                    draft.review_notice = Some("No new fields found on this page.".into());
                }
                Ok(mut edits) => {
                    suggestions::normalize_detected(&mut edits);
                    draft.suggestions = edits;
                }
                Err(error) => draft.review_notice = Some(error.to_string()),
            }
            if draft.suggestions.is_empty() {
                draft.generation = None;
            }
        }
        cx.notify();
    }
}

impl Studio {
    fn outdated(origin: (DocId, usize)) -> Self {
        Self {
            origin: Some(origin),
            review_notice: Some("The PDF changed. Detect fields again to review this page.".into()),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Command, Edit, NewField, Panel};
    use gpui::TestAppContext;

    #[gpui::test]
    fn studio_review_survives_page_and_tab_navigation_until_cancelled(cx: &mut TestAppContext) {
        let (mut view, editor) = super::super::tests::studio_window(cx, false);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let id = e.id().unwrap();
                let revision = e.doc().unwrap().edit_generation();
                e.studio.origin = Some((id, 0));
                e.studio.generation = Some(revision);
                e.studio.suggestions.push(Edit::AddField {
                    page: 0,
                    rect: [20., 40., 120., 60.],
                    kind: NewField::Text { multiline: false },
                    name: Some("Company".into()),
                });
                e.studio.excluded.insert("Company".into());
                e.goto(1, cx);
                assert!(!e.studio.reviewing());
                e.goto(0, cx);
                assert!(e.studio.excluded.contains("Company"));
                let bytes = e
                    .workspace
                    .primary
                    .session
                    .create_blank(300., 400., 1)
                    .unwrap();
                let other = e
                    .workspace
                    .primary
                    .session
                    .open_new("Another.pdf", bytes)
                    .unwrap();
                e.switch(Some(other), cx);
                e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
                assert!(!e.studio.reviewing());
                e.switch(Some(id), cx);
                e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
                assert!(e.studio.excluded.contains("Company"));
                e.dispatch(Command::Studio(Action::Cancel), w, cx);
                e.goto(1, cx);
                e.goto(0, cx);
                assert!(!e.studio.reviewing());
                assert!(e.studio_drafts.is_empty());
            })
        });
    }

    #[gpui::test]
    fn background_detection_finishes_on_its_original_tab(cx: &mut TestAppContext) {
        let (mut view, editor) = super::super::tests::studio_window(cx, true);
        let id = view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let id = e.id().unwrap();
                e.dispatch(Command::Studio(Action::Detect), w, cx);
                let bytes = e
                    .workspace
                    .primary
                    .session
                    .create_blank(300., 400., 1)
                    .unwrap();
                let other = e
                    .workspace
                    .primary
                    .session
                    .open_new("Another.pdf", bytes)
                    .unwrap();
                e.switch(Some(other), cx);
                id
            })
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert!(e.studio.suggestions.is_empty());
                e.switch(Some(id), cx);
                e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
                assert!(!e.studio.suggestions.is_empty());
                assert!(e.studio.job.is_none());
            })
        });
    }

    #[gpui::test]
    fn revisiting_a_review_after_a_document_edit_explains_why_detection_is_needed(
        cx: &mut TestAppContext,
    ) {
        let (mut view, editor) = super::super::tests::studio_window(cx, false);
        view.update(|_, cx| {
            editor.update(cx, |e, cx| {
                let id = e.id().unwrap();
                e.studio.origin = Some((id, 0));
                e.studio.generation = Some(e.doc().unwrap().edit_generation());
                e.goto(1, cx);
                e.workspace
                    .primary
                    .session
                    .apply(
                        id,
                        Edit::RotatePages {
                            pages: vec![1],
                            degrees: 90,
                        },
                    )
                    .unwrap();
                e.goto(0, cx);
                assert!(!e.studio.reviewing());
                assert!(
                    e.studio
                        .review_notice
                        .as_deref()
                        .unwrap()
                        .contains("PDF changed")
                );
            })
        });
    }
}
