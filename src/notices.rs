use super::*;

impl Editor {
    pub(super) fn clear_notice(&mut self) {
        self.toast = None;
        self.notice_action = None;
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
        self.notice_action = Some(Command::Undo);
    }

    pub(super) fn message(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.ticket += 1;
        self.notice_action = None;
        let ticket = self.ticket;
        self.toast = Some((ticket, msg.into()));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|t| t.0 == ticket) {
                    this.toast = None;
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
        "Check access in Finder or choose another folder."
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
        "Get a fresh copy of the PDF or export it again from the original app."
    } else if matches(&["no selectable text", "no searchable text"]) {
        "For a scan, run OCR on a copy and reopen it in Baya PDF."
    } else {
        return reason;
    };
    format!("{hint}\n{reason}")
}
