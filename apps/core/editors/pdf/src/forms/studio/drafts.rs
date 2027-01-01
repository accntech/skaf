//! Only the visible review lives in the inspector. Park the whole draft, including an
//! in-flight detection task, so arrivals and edits stay with the page that produced them.
use super::*;

impl Editor {
    pub(crate) fn park_studio_review(&mut self) {
        if let Some(source) = self.studio.review.source() {
            let draft = std::mem::take(&mut self.studio);
            if self.workspace.primary.session.get(source.origin.0).is_some() {
                self.studio_drafts.insert(source.origin, draft);
            }
        }
    }

    pub(crate) fn navigate_studio_review(&mut self, page: usize) {
        let destination = self.pdf_active().map(|id| (id, page));
        if self.studio.review.origin().is_none() || self.studio.review.origin() != destination {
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
        if self.studio.review.origin().is_none()
            && let Some(draft) = self.studio_drafts.remove(&key)
        {
            self.studio = draft;
        }
        if let Some(source) = self.studio.review.source()
            && source.origin == key
            && self.doc().map(Document::edit_generation) != Some(source.revision)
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
        let draft = if self.studio.review.origin() == Some(key) {
            &mut self.studio
        } else if let Some(parked) = self.studio_drafts.get_mut(&key) {
            parked
        } else {
            return;
        };
        let source = ReviewSource { origin: key, revision };
        if !matches!(draft.review, Review::Detecting { source: pending, .. } if pending == source) {
            return;
        }
        if current != revision {
            *draft = Studio::outdated(key);
        } else {
            draft.review = match result {
                Ok(mut edits) if !edits.is_empty() => {
                    suggestions::normalize_detected(&mut edits);
                    Review::Proposed {
                        source,
                        proposal: Proposal { edits, ..Proposal::default() },
                    }
                }
                Ok(_) => Review::Notice {
                    origin: key,
                    message: "No new fields found on this page.".into(),
                },
                Err(error) => Review::Notice { origin: key, message: error.to_string() },
            };
        }
        cx.notify();
    }
}

impl Studio {
    fn outdated(origin: (DocId, usize)) -> Self {
        Self {
            review: Review::Notice {
                origin,
                message: "The PDF changed. Detect fields again to review this page.".into(),
            },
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
                let proposal = e.stage_test_review();
                proposal.edits.push(Edit::AddField {
                    page: 0,
                    rect: [20., 40., 120., 60.],
                    kind: NewField::Text { multiline: false },
                    name: Some("Company".into()),
                });
                proposal.excluded.insert("Company".into());
                e.goto(1, cx);
                assert!(!e.studio.reviewing());
                e.goto(0, cx);
                assert!(e.studio.review.excluded("Company"));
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
                assert!(e.studio.review.excluded("Company"));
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
                assert!(e.studio.review.suggestions().is_empty());
                e.switch(Some(id), cx);
                e.dispatch(Command::TogglePanel(Panel::Studio), w, cx);
                assert!(!e.studio.review.suggestions().is_empty());
                assert!(!e.studio.review.detecting());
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
                e.stage_test_review();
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
                        .review
                        .notice()
                        .unwrap()
                        .contains("PDF changed")
                );
            })
        });
    }
}
