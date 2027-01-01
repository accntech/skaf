//! A connected client can present detached copies and navigate only the most
//! recently presented tab. Switching away revokes access while another tab is active.
use super::*;
use desktop_control::{Action, Receiver, Response, Status};

pub(super) fn connect(requests: Receiver, window: &mut Window, cx: &mut Context<Editor>) {
    cx.spawn_in(window, async move |this, cx| {
        let mut presented = None;
        while let Ok(request) = requests.recv().await {
            if cx
                .update(|window, cx| {
                    this.update(cx, |editor, cx| {
                        request.handle(|action| editor.present(&mut presented, action, window, cx));
                    })
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

impl Editor {
    fn present(
        &mut self,
        presented: &mut Option<OpenDocument>,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Response {
        if self.dialog.is_some()
            || self.combine_open()
            || self.files.is_opening()
            || self.organizer.busy()
            || self.content.is_editing()
            || self.comment.is_some()
            || self.inline_field.is_some()
            || self.markup.draft_changed(cx)
            || self.markup.input_focused(window, cx)
            || self.in_studio()
            || self.gesture.is_some()
            || self.word().is_some_and(|tab| tab.has_pending_input())
        {
            return Err("Finish the current interaction in Skaf first.".into());
        }
        match action {
            Action::PresentPdf(pdf) => {
                if self.workspace.primary.session.javascript() {
                    return Err("Disable PDF JavaScript before presenting a document.".into());
                }
                let id = self.workspace.primary.session.commit_open(*pdf);
                self.switch(Some(id), cx);
                *presented = Some(OpenDocument::Pdf(id));
            }
            Action::PresentDocs(doc) => {
                let id = self
                    .present_word(*doc, window, cx)
                    .ok_or("Cannot show the document.")?;
                *presented = Some(OpenDocument::Word(id));
            }
            Action::GoTo(page) => {
                let status = self.presented_status(*presented)?;
                if page >= status.pages {
                    return Err("Choose an existing page.".into());
                }
                let command = match presented {
                    Some(OpenDocument::Pdf(_)) => Command::Jump(page),
                    Some(OpenDocument::Word(_)) => Command::Word(word::Action::Page(page)),
                    None | Some(OpenDocument::Office(_)) => {
                        return Err("Present a document first.".into());
                    }
                };
                self.dispatch(command, window, cx);
                let after = self.presented_status(*presented)?;
                if after.page != page + 1 {
                    return Err("Cannot change pages during the current interaction.".into());
                }
                return Ok(after);
            }
            Action::Status => {}
        }
        cx.notify();
        self.presented_status(*presented)
    }

    fn presented_status(&mut self, presented: Option<OpenDocument>) -> Response {
        match presented {
            Some(OpenDocument::Pdf(id)) if self.pdf_active() == Some(id) => {
                let doc = self.doc().ok_or("Cannot inspect the presented document.")?;
                Ok(Status {
                    kind: "pdf",
                    page: self.page() + 1,
                    pages: doc.info.pages.len(),
                    dirty: doc.dirty,
                })
            }
            Some(OpenDocument::Word(id)) if self.active_word() == Some(id) => {
                let (page, pages, dirty) = self
                    .presented_word_status(id)
                    .ok_or("Cannot inspect the presented document.")?;
                Ok(Status {
                    kind: "docx",
                    page,
                    pages,
                    dirty,
                })
            }
            _ => Err("Activate the copy presented by this connection first.".into()),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "GPUI wraps the test body in a generated helper"
)]
mod tests {
    use super::{Action, Editor, Root};
    use gpui::{AppContext as _, TestAppContext, px, size};
    use skaf_docs_ui::extensions::WordEditorExt;

    #[gpui::test]
    fn only_the_presented_copy_accepts_navigation(cx: &mut TestAppContext) {
        cx.update(::ui::init);
        let _window = cx.open_window(size(px(1040.), px(780.)), |window, cx| {
            let view = cx.new(|cx| Editor::with_test_document(window, cx));
            view.update(cx, |editor, cx| {
                let original = editor.pdf_active();
                let mut tracked = None;
                assert!(
                    editor
                        .present(&mut tracked, Action::Status, window, cx)
                        .is_err()
                );
                let bytes = editor
                    .workspace
                    .primary
                    .session
                    .create_blank(612., 792., 3)
                    .unwrap();
                let prepared = editor
                    .workspace
                    .primary
                    .session
                    .prepare_open("Presented copy.pdf", None, bytes, None)
                    .unwrap();
                let state = editor
                    .present(
                        &mut tracked,
                        Action::PresentPdf(Box::new(prepared)),
                        window,
                        cx,
                    )
                    .unwrap();
                assert_eq!(state.pages, 3);
                assert_eq!(
                    editor
                        .present(&mut tracked, Action::GoTo(2), window, cx)
                        .unwrap()
                        .page,
                    3
                );
                assert!(
                    editor
                        .present(&mut tracked, Action::GoTo(3), window, cx)
                        .is_err()
                );
                editor.switch(original, cx);
                assert!(
                    editor
                        .present(&mut tracked, Action::GoTo(2), window, cx)
                        .is_err()
                );
                assert_eq!(editor.page(), 0);
                let word = skaf_docs::doc::Document::from_text("A detached copy");
                let state = editor
                    .present(
                        &mut tracked,
                        Action::PresentDocs(Box::new(word)),
                        window,
                        cx,
                    )
                    .unwrap();
                assert_eq!(state.kind, "docx");
                assert!(editor.word().unwrap().storage().path().is_none());
                assert_eq!(
                    editor
                        .present(&mut tracked, Action::GoTo(0), window, cx)
                        .unwrap()
                        .page,
                    1
                );
            });
            Root::new(view, window, cx)
        });
    }
}
