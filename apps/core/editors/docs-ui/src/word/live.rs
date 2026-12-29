//! A live tab is a separate working copy. The polling task belongs to that
//! tab, including while another document is in front.
use super::*;
use skaf_docs::live::Peer;
use std::time::Duration;

pub(super) struct Live {
    pub folder: PathBuf,
    _worker: Task<()>,
}

pub(in crate::word) trait WordLiveExt: crate::Host {
    fn choose_live(&mut self, create: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word() else { return };
        if tab.live.is_some() || (create && !tab.storage.can_start_live_editing()) {
            return;
        }
        let revision = (tab.session.rev(), tab.session.password_rev());
        let answer = if create {
            let name = Path::new(&tab.name).with_extension("skaflive");
            let root = tab
                .storage
                .path()
                .and_then(Path::parent)
                .map(Path::to_owned)
                .or_else(dirs::document_dir)
                .unwrap_or_default();
            let rx = cx.prompt_for_new_path(&root, name.to_str());
            cx.spawn(async move |_, _| rx.await.unwrap_or(Ok(None)))
        } else {
            let rx = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Join live folder".into()),
            });
            cx.spawn(async move |_, _| {
                rx.await
                    .unwrap_or(Ok(None))
                    .map(|v| v.and_then(|paths| paths.into_iter().next()))
            })
        };
        cx.spawn_in(w, async move |this, cx| {
            let answer = answer.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    if this.active_word() != Some(source) {
                        return;
                    }
                    let Some(tab) = this.word() else { return };
                    if (tab.session.rev(), tab.session.password_rev()) != revision
                        || tab.live.is_some()
                    {
                        this.message("The document changed. Choose the live folder again.", cx);
                        return;
                    }
                    let result = answer.and_then(|path| {
                        let Some(mut path) = path else {
                            return Ok(None);
                        };
                        if create && path.extension().is_none() {
                            path.set_extension("skaflive");
                        }
                        if create {
                            Peer::create(&path, &tab.session.doc).map(Some)
                        } else {
                            Peer::join(&path).map(Some)
                        }
                    });
                    match result {
                        Ok(Some((peer, doc))) => this.open_live(peer, doc, w, cx),
                        Ok(None) => (),
                        Err(err) => this.error(err, w, cx),
                    }
                })
            });
        })
        .detach();
    }
}
impl<T: crate::Host> WordLiveExt for T {}

trait WordLiveLocal: crate::Host {
    fn open_live(
        &mut self,
        mut peer: Peer,
        doc: WordDocument,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = peer.folder().to_owned();
        if let Some(id) = self.words().tabs.iter().find_map(|(id, tab)| {
            tab.live
                .as_ref()
                .filter(|l| l.folder == folder)
                .map(|_| *id)
        }) {
            self.switch_word(id, cx);
            return;
        }
        self.add_word(Storage::default(), doc, w, cx);
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(mut synced_rev) = self.word().map(|tab| tab.session.rev()) else {
            return;
        };
        let worker = cx.spawn_in(w, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                let Ok(Ok(snapshot)) = cx.update(|_, cx| {
                    this.update(cx, |editor, _| {
                        let tab = editor.words().tabs.get(&id)?;
                        if tab.live.is_none()
                            || tab.ime.composition.is_some()
                            || editor.has_dialog()
                        {
                            return None;
                        }
                        let rev = tab.session.rev();
                        let doc = (rev != synced_rev).then(|| tab.session.doc.clone());
                        Some((rev, doc))
                    })
                }) else {
                    break;
                };
                let Some((rev, doc)) = snapshot else { continue };
                let (next, result) = cx
                    .background_spawn(async move {
                        let result = match doc {
                            Some(doc) => peer.sync(&doc),
                            None => peer.poll(),
                        };
                        (peer, result)
                    })
                    .await;
                peer = next;
                if result.as_ref().is_err_and(|e| {
                    e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                }) {
                    continue;
                }
                let Ok(Ok(Some(next_rev))) = cx.update(|w, cx| {
                    this.update(cx, |editor, cx| {
                        let remote = matches!(result, Ok(Some(_)));
                        if !editor.apply_live_result(id, rev, result, w, cx) {
                            return None;
                        }
                        // A read-only poll or a local save acknowledges the
                        // captured revision. Installing a remote copy creates a new one.
                        if remote {
                            editor.words().tabs.get(&id).map(|tab| tab.session.rev())
                        } else {
                            Some(rev)
                        }
                    })
                }) else {
                    break;
                };
                synced_rev = next_rev;
            }
        });
        if let Some(tab) = self.word_mut() {
            tab.name = Self::name(&folder.with_extension("docx"));
            tab.panel = DocsPanel::Live;
            tab.live = Some(Live {
                folder,
                _worker: worker,
            });
        }
        self.message(
            "Live editing started in a new tab. Changes sync to Working.docx.",
            cx,
        );
    }

    // A keystroke or IME composition may have arrived during disk I/O.
    // Never clear or replace edits made after the published snapshot.
    fn apply_live_result(
        &mut self,
        id: WordId,
        rev: u64,
        result: Result<Option<WordDocument>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.words_mut().tabs.get_mut(&id) else {
            return false;
        };
        if tab.live.is_none() {
            return false;
        }
        let current = tab.session.rev() == rev && tab.ime.composition.is_none();
        match result {
            Ok(None) => {
                if current && tab.session.dirty {
                    tab.session.dirty = false;
                    cx.notify();
                }
            }
            Ok(Some(remote)) if current => {
                let sel = tab.session.sel.clone();
                tab.session.set_document(remote);
                let doc = &tab.session.doc;
                let anchor = doc.clamp(&sel.drag.start);
                let focus = doc.clamp(&sel.drag.end);
                if anchor.story == focus.story {
                    tab.session
                        .set_selection(skaf_docs::Selection::new(anchor, focus));
                }
                tab.viewport.view.page = tab
                    .viewport
                    .view
                    .page
                    .min(tab.session.layout().pages.len().saturating_sub(1));
                tab.ime.input_epoch = tab.ime.input_epoch.wrapping_add(1);
                tab.word_count = None;
                tab.rasters.retain(0..0, cx);
                tab.clear_thumbnails(cx);
                if self.active_word() == Some(id) {
                    w.notify_text_input_changed(self.focus());
                }
                self.sync_word_proof(cx);
                cx.notify();
            }
            other => {
                let reason = other
                    .err()
                    .unwrap_or_else(|| anyhow!("An edit arrived while you were typing."));
                tab.live = None;
                tab.session.dirty = true;
                let warning = format!(
                    "Live editing stopped for {}. {reason} Save a copy before rejoining.",
                    tab.name
                );
                self.message(warning, cx);
                return false;
            }
        }
        true
    }
}
impl<T: crate::Host> WordLiveLocal for T {}
