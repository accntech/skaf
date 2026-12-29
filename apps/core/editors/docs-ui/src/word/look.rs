//! Prepare picture appearance off the UI thread and commit it through Word's undo history.
use super::*;
use serde_json::Value;
use skaf_docs::picture_appearance::{Look, LookJob};

struct Request {
    id: String,
    params: Value,
    look: Look,
}

pub(super) struct Pending {
    revision: u64,
    selection: skaf_docs::Selection,
    request: Arc<Request>,
    pub(super) save: Option<(bool, bool, Option<ClosePlan>)>,
    pub(super) crop: bool,
    _task: Task<()>,
}

impl Pending {
    pub(super) fn current(&self, tab: &WordTab) -> bool {
        tab.session.rev() == self.revision
            && tab.session.sel == self.selection
            && tab.session.also_selected.is_empty()
            && tab.session.member.is_none()
            && tab.ime.composition.is_none()
    }
}

impl WordTab {
    pub(super) fn picture_look(&self) -> Option<Look> {
        self.picture
            .look
            .as_ref()
            .filter(|pending| pending.current(self))
            .map(|pending| pending.request.look.clone())
            .or_else(|| skaf_docs::picture_appearance::look(&self.session))
    }

    pub fn needs_save(&self) -> bool {
        self.session.dirty
            || self.storage.password_pending()
            || self
                .equation
                .as_ref()
                .is_some_and(equation::EquationEditor::needs_save)
            || self
                .picture
                .look
                .as_ref()
                .is_some_and(|pending| pending.current(self))
    }
}

pub(in crate::word) trait WordLookExt: crate::Host {
    fn queue_picture_look(
        &mut self,
        command: &str,
        params: &Value,
        focus_document: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            command,
            "picture.appearance"
                | "picture.border"
                | "picture.effects"
                | skaf_docs::picture_appearance::REMOVE_BORDER
        ) {
            return false;
        }
        let Some(id) = self.active_word() else {
            return false;
        };
        let Some(tab) = self.word_mut() else {
            return false;
        };
        let Some((_, skaf_docs::doc::para::InlineObject::Image { .. })) =
            skaf_docs::object_selection(&tab.session)
        else {
            return false;
        };
        if !tab.command_enabled(command)
            || !tab.session.also_selected.is_empty()
            || tab.session.member.is_some()
            || tab.session.column_segments().is_some()
        {
            return false;
        }
        let Some(previous) = tab.picture_look() else {
            return false;
        };
        let mut look = previous.clone();
        if let Err(error) = look.edit(command, params) {
            self.word_error(error, cx);
            return true;
        }
        if look == previous {
            return true;
        }
        let revision = tab.session.rev();
        let selection = tab.session.sel.clone();
        let request = Arc::new(Request {
            id: command.to_owned(),
            params: params.clone(),
            look,
        });
        if let Some(pending) = &mut tab.picture.look {
            pending.revision = revision;
            pending.selection = selection;
            pending.request = request;
        } else {
            let task = cx.spawn_in(w, async move |editor, cx| {
                loop {
                    let Ok(Some((request, job))) = editor.read_with(cx, |editor, _| {
                        let tab = editor.words().tabs.get(&id)?;
                        let pending = tab.picture.look.as_ref()?;
                        let request = pending.request.clone();
                        let job = LookJob::new(&tab.session, request.look.clone());
                        Some((request, job))
                    }) else {
                        break;
                    };
                    let result = cx.background_spawn(async move { job.render() }).await;
                    let Ok(Ok(again)) = cx.update(|w, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.finish_picture_look(id, &request, result, w, cx)
                        })
                    }) else {
                        break;
                    };
                    if !again {
                        break;
                    }
                }
            });
            tab.picture.look = Some(Pending {
                revision,
                selection,
                request,
                save: None,
                crop: false,
                _task: task,
            });
        }
        if focus_document {
            w.focus(self.focus(), cx);
        }
        cx.notify();
        true
    }
}
impl<T: crate::Host> WordLookExt for T {}

trait WordLookLocal: crate::Host {
    fn finish_picture_look(
        &mut self,
        id: WordId,
        rendered: &Arc<Request>,
        result: Result<(WordDocument, Value), skaf_docs::CmdError>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.words_mut().tabs.get_mut(&id) else {
            return false;
        };
        let Some(pending) = tab.picture.look.as_ref() else {
            return false;
        };
        if !pending.current(tab) {
            let save = tab.picture.look.take().and_then(|job| job.save);
            self.message(
                "The picture edit was cancelled because the document or selection changed.",
                cx,
            );
            if let Some((as_new, export, None)) = save
                && let Err(error) = self.save_word_tab(id, as_new, export, None, w, cx)
            {
                self.error(error, w, cx);
            }
            return false;
        }
        // A newer control value arrived while the image was rendering. Only the
        // current settings belong in the document and in undo history.
        if !Arc::ptr_eq(&pending.request, rendered) {
            return true;
        }
        let Some(Pending {
            request,
            save,
            crop,
            ..
        }) = tab.picture.look.take()
        else {
            return false;
        };
        if !tab.command_enabled(&request.id) {
            self.message("The picture can no longer be edited.", cx);
            return false;
        }
        let result = result.and_then(|(doc, value)| {
            let mut edit = Some((doc, value));
            tab.session
                .run_prepared_edit(&request.id, &request.params, |session| {
                    let (mut doc, value) = edit.take().ok_or_else(|| {
                        skaf_docs::CmdError::Failed("The selected picture changed.".into())
                    })?;
                    doc.settings = session.doc.settings.clone();
                    session.doc = doc;
                    Ok(value)
                })
        });
        match result {
            Ok(_) => {
                tab.picture.raster_revision = Some(tab.session.rev());
                if self.active_word() == Some(id) {
                    w.notify_text_input_changed(self.focus());
                    if crop {
                        self.begin_crop(w, cx);
                    }
                }
                cx.notify();
                if let Some((as_new, export, close)) = save
                    && let Err(error) = self.save_word_tab(id, as_new, export, close, w, cx)
                {
                    self.error(error, w, cx);
                }
            }
            Err(error) => self.word_error(error, cx),
        }
        false
    }
}
impl<T: crate::Host> WordLookLocal for T {}
