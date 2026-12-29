use super::*;

impl Editor {
    pub(super) fn clear_notice(&mut self) {
        self.notices.toast = None;
        self.notices.notice_action = None;
    }

    pub(super) fn warn_draft(&mut self, cx: &mut Context<Self>) {
        let message = if matches!(self.tool, Tool::Text | Tool::EditText) {
            "Finish editing the text on the page first."
        } else if self.tool == Tool::EditImage {
            "Finish the image or artwork adjustment first."
        } else {
            "Finish the current edit first."
        };
        self.message(message, cx);
    }
}

impl Editor {
    pub(super) fn message_with_undo(&mut self, message: &'static str, cx: &mut Context<Self>) {
        self.message(message, cx);
        self.notices.notice_action = Some(Command::Undo);
    }

    pub(super) fn message(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.notices.ticket += 1;
        self.notices.notice_action = None;
        let ticket = self.notices.ticket;
        self.notices.toast = Some((ticket, msg.into()));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.notices.toast.as_ref().is_some_and(|t| t.0 == ticket) {
                    this.clear_notice();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn error(
        &mut self,
        error: impl std::fmt::Display,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let error = recovery(error.to_string());
        if let Some(dialog) = &mut self.dialog {
            dialog.error = Some(error);
            cx.notify();
        } else {
            self.show(Form::Error(error), window, cx);
        }
    }

    pub(super) fn notice_error(&mut self, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        let message = recovery(sentence_case(error.to_string()));
        if let Some(dialog) = &mut self.dialog {
            dialog.error = Some(message);
            cx.notify();
        } else {
            self.message(message, cx);
        }
    }
}

fn sentence_case(mut message: String) -> String {
    if let Some(first) = message.as_bytes().first()
        && first.is_ascii_lowercase()
    {
        message[..1].make_ascii_uppercase();
    }
    message
}

fn recovery(reason: String) -> String {
    let description = reason.to_lowercase();
    let matches = |terms: &[&str]| terms.iter().any(|term| description.contains(term));
    let hint = if matches(&["wrong password", "incorrect password"]) {
        "Check Caps Lock and re-enter the document password."
    } else if matches(&["no such file", "file not found"]) {
        "Use Open to locate the file again, or reconnect the drive."
    } else if matches(&[
        "permission denied",
        "read-only file system",
        "operation not permitted",
    ]) {
        "Check the file permissions or choose another folder."
    } else if matches(&["no space left", "disk full"]) {
        "Free up space or choose another drive."
    } else if matches(&[
        "xref",
        "cross-reference",
        "invalid pdf",
        "trailer",
        "pdf header",
        "malformed",
        "unexpected eof",
        "failed to parse",
    ]) {
        "Get a fresh copy of the file or export it again from the original app."
    } else if matches(&["no selectable text", "no searchable text"]) {
        "For a scan, run OCR on a copy and reopen it in Skaf."
    } else {
        return reason;
    };
    format!("{hint}\n{reason}")
}

#[cfg(test)]
mod tests {
    use crate::{Command, Editor, Form, Preferences, Root, Tool};
    use gpui::{AppContext as _, Context, TestAppContext, Window, px, size};

    #[gpui::test]
    fn blocked_workspace_actions_show_nonmodal_notices(cx: &mut TestAppContext) {
        cx.update(::ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(760.)), |w, cx| {
            let entity = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            editor = Some(entity.clone());
            Root::new(entity, w, cx)
        });
        let editor = editor.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let check =
                    |e: &mut Editor, cmd, text, w: &mut Window, cx: &mut Context<Editor>| {
                        e.dispatch(cmd, w, cx);
                        assert!(e.dialog.is_none());
                        assert_eq!(
                            e.notices
                                .toast
                                .as_ref()
                                .map(|(_, message)| message.as_str()),
                            Some(text)
                        );
                    };
                check(
                    e,
                    Command::Ask(Form::Print),
                    "Open a document to print.",
                    w,
                    cx,
                );

                let pdf = e
                    .workspace
                    .primary
                    .session
                    .create_blank(612., 792., 1)
                    .unwrap();
                let id = e
                    .workspace
                    .primary
                    .session
                    .open("Test.pdf", None, pdf, None)
                    .unwrap();
                e.switch(Some(id), cx);
                for (cmd, text) in [
                    (Command::Delete, "Keep at least one page in the document."),
                    (
                        Command::Split,
                        "Open a document with at least two pages to split.",
                    ),
                    (
                        Command::MarkSelection(Tool::Highlight),
                        "Select text on a page.",
                    ),
                    (Command::CommentSelection, "Select text on a page."),
                ] {
                    check(e, cmd, text, w, cx);
                }
                assert_eq!(e.count(), 1);
                e.notices.last_output = Some(folder.path().join("Removed.pdf"));
                check(
                    e,
                    Command::RevealOutput,
                    "The last output was moved or removed.",
                    w,
                    cx,
                );
            });
        });
    }
}
