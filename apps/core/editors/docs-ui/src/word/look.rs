//! Prepare picture appearance off the UI thread and commit it through Word's undo history.
use super::*;
use serde_json::Value;
use skaf_docs::picture_appearance::{Look, LookJob};

struct Request {
    id: String,
    params: Value,
    look: Look,
}

#[derive(Default)]
pub(super) enum Work {
    #[default]
    Idle,
    Rendering(Pending),
}

impl Work {
    pub(super) fn pending(&self) -> Option<&Pending> {
        match self {
            Self::Idle => None,
            Self::Rendering(pending) => Some(pending),
        }
    }

    pub(super) fn pending_mut(&mut self) -> Option<&mut Pending> {
        match self {
            Self::Idle => None,
            Self::Rendering(pending) => Some(pending),
        }
    }

    pub(super) fn take(&mut self) -> Option<Pending> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Rendering(pending) => Some(pending),
        }
    }
}

pub(super) struct DeferredSave {
    pub(super) as_new: bool,
    pub(super) export: bool,
    pub(super) close: Option<ClosePlan>,
}

#[derive(Default)]
enum AfterRender {
    #[default]
    None,
    Crop,
    Save(DeferredSave),
    CropThenSave(DeferredSave),
}

impl AfterRender {
    fn with_save(self, save: DeferredSave) -> Self {
        if self.opens_crop() {
            Self::CropThenSave(save)
        } else {
            Self::Save(save)
        }
    }

    fn with_crop(self) -> Self {
        match self.into_save() {
            Some(save) => Self::CropThenSave(save),
            None => Self::Crop,
        }
    }

    fn opens_crop(&self) -> bool {
        matches!(self, Self::Crop | Self::CropThenSave(_))
    }

    fn into_save(self) -> Option<DeferredSave> {
        match self {
            Self::Save(save) | Self::CropThenSave(save) => Some(save),
            Self::None | Self::Crop => None,
        }
    }
}

enum RenderStep {
    Stop,
    RenderLatest,
}

pub(super) struct Pending {
    revision: u64,
    selection: skaf_docs::Selection,
    request: Arc<Request>,
    after: AfterRender,
    _task: Task<()>,
}

impl Pending {
    pub(super) fn into_save(self) -> Option<DeferredSave> {
        self.after.into_save()
    }

    pub(super) fn defer_save(&mut self, as_new: bool, export: bool, close: Option<ClosePlan>) {
        let save = DeferredSave {
            as_new,
            export,
            close,
        };
        self.after = std::mem::take(&mut self.after).with_save(save);
    }

    pub(super) fn defer_crop(&mut self) {
        self.after = std::mem::take(&mut self.after).with_crop();
    }

    pub(super) fn current(&self, tab: &WordTab) -> bool {
        tab.session.rev() == self.revision
            && tab.session.sel == self.selection
            && tab.session.also_selected.is_empty()
            && tab.session.member.is_none()
            && !tab.ime.composing()
    }
}

impl WordTab {
    pub(super) fn picture_look(&self) -> Option<Look> {
        self.picture
            .look
            .pending()
            .filter(|pending| pending.current(self))
            .map(|pending| pending.request.look.clone())
            .or_else(|| skaf_docs::picture_appearance::look(&self.session))
    }

    pub fn needs_save(&self) -> bool {
        self.session.dirty
            || self.storage.password_pending()
            || self
                .equation
                .draft()
                .is_some_and(equation::EquationEditor::needs_save)
            || self
                .picture
                .look
                .pending()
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
        if let Some(pending) = tab.picture.look.pending_mut() {
            pending.revision = revision;
            pending.selection = selection;
            pending.request = request;
        } else {
            let task = cx.spawn_in(w, async move |editor, cx| {
                loop {
                    let Ok(Some((request, job))) = editor.read_with(cx, |editor, _| {
                        let tab = editor.words().tabs.get(&id)?;
                        let pending = tab.picture.look.pending()?;
                        let request = pending.request.clone();
                        let job = LookJob::new(&tab.session, request.look.clone());
                        Some((request, job))
                    }) else {
                        break;
                    };
                    let result = cx.background_spawn(async move { job.render() }).await;
                    let Ok(Ok(RenderStep::RenderLatest)) = cx.update(|w, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.finish_picture_look(id, &request, result, w, cx)
                        })
                    }) else {
                        break;
                    };
                }
            });
            tab.picture.look = Work::Rendering(Pending {
                revision,
                selection,
                request,
                after: AfterRender::None,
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
    ) -> RenderStep {
        let Some(tab) = self.words_mut().tabs.get_mut(&id) else {
            return RenderStep::Stop;
        };
        let Some(pending) = tab.picture.look.pending() else {
            return RenderStep::Stop;
        };
        if !pending.current(tab) {
            let save = tab.picture.look.take().and_then(Pending::into_save);
            self.message(
                "The picture edit was cancelled because the document or selection changed.",
                cx,
            );
            if let Some(DeferredSave {
                as_new,
                export,
                close: None,
            }) = save
                && let Err(error) = self.save_word_tab(id, as_new, export, None, w, cx)
            {
                self.error(error, w, cx);
            }
            return RenderStep::Stop;
        }
        // A newer control value arrived while the image was rendering. Only the
        // current settings belong in the document and in undo history.
        if !Arc::ptr_eq(&pending.request, rendered) {
            return RenderStep::RenderLatest;
        }
        let Some(Pending { request, after, .. }) = tab.picture.look.take() else {
            return RenderStep::Stop;
        };
        if !tab.command_enabled(&request.id) {
            self.message("The picture can no longer be edited.", cx);
            return RenderStep::Stop;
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
                tab.rasters.refresh_appearance(tab.session.rev());
                if self.active_word() == Some(id) {
                    w.notify_text_input_changed(self.focus());
                    if after.opens_crop() {
                        self.begin_crop(w, cx);
                    }
                }
                cx.notify();
                if let Some(DeferredSave {
                    as_new,
                    export,
                    close,
                }) = after.into_save()
                    && let Err(error) = self.save_word_tab(id, as_new, export, close, w, cx)
                {
                    self.error(error, w, cx);
                }
            }
            Err(error) => self.word_error(error, cx),
        }
        RenderStep::Stop
    }
}
impl<T: crate::Host> WordLookLocal for T {}

#[cfg(test)]
mod tests {
    use super::{AfterRender, DeferredSave};

    #[test]
    fn picture_render_preserves_crop_and_uses_the_latest_save() {
        let save = |as_new| DeferredSave {
            as_new,
            export: false,
            close: None,
        };
        let crop_first = AfterRender::None.with_crop().with_save(save(false));
        let save_first = AfterRender::None.with_save(save(false)).with_crop();
        for after in [crop_first, save_first] {
            let updated = after.with_save(save(true));
            assert!(updated.opens_crop());
            assert!(updated.into_save().is_some_and(|save| save.as_new));
        }
    }
}
