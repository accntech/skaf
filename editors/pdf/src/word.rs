//! Word tabs share the desktop shell with PDFs, never the PDF editing session.
use super::*;
use skaf_docs::{Session as WordSession, Storage, doc::Document as WordDocument};
use std::{collections::BTreeMap, path::Path};

mod input;
mod inspector;
mod live;
mod page;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Debug)]
pub(crate) struct WordId(pub usize);

#[derive(Clone)]
pub(crate) enum Action {
    Switch(WordId),
    Close(WordId),
    Inspector,
    Pages,
    Export,
    Page(usize),
    Clipboard(&'static str),
    Run(&'static str),
}

#[derive(Default)]
pub(crate) struct Words {
    pub tabs: BTreeMap<WordId, WordTab>,
    pub active: Option<WordId>,
    next: usize,
    pub restored: Vec<PathBuf>,
}

pub(crate) struct WordTab {
    pub session: WordSession,
    pub storage: Storage,
    live: Option<live::Live>,
    pub name: String,
    page: usize,
    zoom: Option<f32>,
    fit_width: bool,
    scale: f32,
    inspector: bool,
    pages: bool,
    inspector_find: Entity<InputState>,
    inspector_comment: Entity<InputState>,
    visible_comments: usize,
    reply_drafts: BTreeMap<(u32, u32), Entity<InputState>>,
    inspector_insert: Entity<InputState>,
    proof: Option<(u64, skaf_docs::Selection, serde_json::Value)>,
    inspector_scroll: ScrollHandle,
    scroll: ScrollHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    caret_on_paper: Bounds<Pixels>,
    input_epoch: u64,
    preedit: String,
    composition: Option<input::WordComposition>,
    image: Option<page::CachedPage>,
    thumbnails: BTreeMap<usize, page::CachedPage>,
    reveal: bool,
}

impl Editor {
    pub(crate) fn word(&self) -> Option<&WordTab> {
        self.words.tabs.get(&self.words.active?)
    }
    fn word_mut(&mut self) -> Option<&mut WordTab> {
        self.words.tabs.get_mut(&self.words.active?)
    }

    pub(crate) fn add_word(
        &mut self,
        storage: Storage,
        doc: WordDocument,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.words.next += 1;
        let id = WordId(self.words.next);
        let mut session = WordSession::new(doc);
        session.author = self.prefs.annotation_author().to_owned();
        let wide = f32::from(w.viewport_size().width) >= 900.;
        let name = storage
            .path()
            .map(document::name)
            .unwrap_or_else(|| format!("Document {}.docx", id.0));
        let inspector_find = cx.new(|cx| InputState::new(w, cx).placeholder("Find in document"));
        cx.subscribe_in(&inspector_find, w, |this, field, event, w, cx| {
            if this.word().is_some_and(|t| &t.inspector_find == field) {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = field.read(cx).value().to_string();
                    if !text.is_empty() {
                        this.run_word("edit.find", serde_json::json!({"text":text}), w, cx);
                    }
                }
                cx.notify();
            }
        })
        .detach();
        self.words.tabs.insert(
            id,
            WordTab {
                name,
                live: None,
                session,
                storage,
                page: 0,
                zoom: None,
                fit_width: true,
                scale: 1.,
                inspector: wide,
                pages: wide,
                inspector_find,
                inspector_comment: cx.new(|cx| InputState::new(w, cx).placeholder("Comment text")),
                visible_comments: 30,
                reply_drafts: BTreeMap::new(),
                inspector_insert: cx
                    .new(|cx| InputState::new(w, cx).placeholder("Note, equation or URL")),
                proof: None,
                inspector_scroll: Default::default(),
                scroll: Default::default(),
                bounds: Default::default(),
                caret_on_paper: Default::default(),
                input_epoch: 0,
                preedit: String::new(),
                composition: None,
                image: None,
                thumbnails: Default::default(),
                reveal: false,
            },
        );
        self.switch_word(id, cx);
        w.focus(&self.focus, cx);
    }

    pub(crate) fn end_word_input(&mut self) {
        if let Some(t) = self.word_mut() {
            t.input_epoch = t.input_epoch.wrapping_add(1);
            t.composition = None;
            t.preedit.clear();
        }
    }

    pub(crate) fn switch_word(&mut self, id: WordId, cx: &mut Context<Self>) {
        if self.words.active != Some(id) && self.words.tabs.contains_key(&id) {
            self.switch(None, cx);
            self.words.active = Some(id);
            cx.notify();
        }
    }

    pub(crate) fn close_word(&mut self, id: WordId, quit: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.words.tabs.remove(&id)
            && quit
            && let Some(path) = tab.storage.path()
        {
            self.words.restored.push(path.into());
        }
        if self.words.active == Some(id) {
            self.words.active = self.words.tabs.keys().next_back().copied();
            if self.words.active.is_none() {
                self.switch(self.session.docs().last().map(|d| d.id), cx);
            }
        }
        cx.notify();
    }

    fn run_word(
        &mut self,
        id: &str,
        params: serde_json::Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.word().is_some_and(|t| t.composition.is_some()) {
            self.end_word_input();
        }
        let Some(t) = self.word_mut() else { return };
        if t.storage.read_only()
            && (t.session.registry.get(id).is_some_and(|s| s.mutates)
                || matches!(id, "edit.undo" | "edit.redo"))
        {
            self.message(
                "This document is read-only. You can save an unchanged copy.",
                cx,
            );
            return;
        }
        let rev = t.session.rev();
        let result = match t.session.run(id, &params) {
            Ok(value) => value,
            Err(e) => {
                self.error(e, w, cx);
                return;
            }
        };
        t.proof =
            (id == "review.spelling").then(|| (t.session.rev(), t.session.sel.clone(), result));
        let layout = t.session.layout();
        if let Some(caret) = layout.caret_on(&t.session.sel.focus, t.page) {
            t.page = caret.page;
            t.reveal = true;
        }
        t.page = t.page.min(layout.pages.len().saturating_sub(1));
        if t.session.rev() != rev {
            w.notify_text_input_changed(&self.focus);
        } else {
            w.notify_text_selection_changed(&self.focus);
        }
        w.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn word_command(
        &mut self,
        cmd: &Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        use Command::*;
        match cmd {
            Word(Action::Switch(id)) => self.switch_word(*id, cx),
            Word(Action::Close(id)) => {
                if self.words.tabs.get(id).is_some_and(|t| t.session.dirty) {
                    self.switch_word(*id, cx);
                    self.ask_close(false, w, cx);
                } else {
                    self.close_word(*id, false, cx);
                }
            }
            _ if self.word().is_none() => return Ok(false),
            Save(new) => self.save_word(*new, false, None, w, cx)?,
            Word(Action::Export) => self.save_word(true, true, None, w, cx)?,
            Undo | Redo | SelectAll | Word(Action::Run(_)) => {
                let id = match cmd {
                    Undo => "edit.undo",
                    Redo => "edit.redo",
                    Word(Action::Run(id)) => *id,
                    _ => "select.all",
                };
                self.run_word(id, serde_json::json!({}), w, cx);
            }
            Word(Action::Clipboard(action)) => self.word_clipboard(action, w, cx),
            Copy => self.word_clipboard("copy", w, cx),
            Search
            | Word(Action::Inspector | Action::Pages | Action::Page(_))
            | Fit
            | Width
            | Actual
            | Zoom(_)
            | Next(_) => {
                let narrow = f32::from(w.viewport_size().width) < 900.;
                let Some(t) = self.word_mut() else {
                    return Ok(true);
                };
                match cmd {
                    Search => {
                        t.inspector = true;
                        if narrow {
                            t.pages = false;
                        }
                        w.focus(&t.inspector_find.focus_handle(cx), cx);
                    }
                    Word(Action::Inspector) => {
                        t.inspector = !t.inspector;
                        if narrow {
                            t.pages = false;
                        }
                    }
                    Word(Action::Pages) => {
                        t.pages = !t.pages;
                        if narrow {
                            t.inspector = false;
                        }
                    }
                    Word(Action::Page(_)) | Next(_) => {
                        let page = match cmd {
                            Word(Action::Page(p)) => *p,
                            Next(d) => t.page.saturating_add_signed(*d as isize),
                            _ => t.page,
                        };
                        t.input_epoch = t.input_epoch.wrapping_add(1);
                        t.composition = None;
                        t.preedit.clear();
                        let l = t.session.layout();
                        t.page = page.min(l.pages.len().saturating_sub(1));
                        if let Some(pos) = l.hit(t.page, 0., 0., skaf_docs::doc::StoryRef::Body) {
                            t.session.set_selection(skaf_docs::Selection::caret(pos));
                            t.session.page_hint = t.page;
                        }
                        t.scroll.set_offset(Point::default());
                        if narrow {
                            t.pages = false;
                        }
                    }
                    Actual => t.zoom = Some(4. / 3.),
                    Zoom(factor) => t.zoom = Some((t.scale * factor).clamp(0.2, 4.)),
                    _ => {
                        t.zoom = None;
                        t.fit_width = matches!(cmd, Width);
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn save_word(
        &mut self,
        as_new: bool,
        export: bool,
        close: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let id = self.words.active.context("No Word document")?;
        let tab = &self.words.tabs[&id];
        if !as_new
            && tab.storage.can_overwrite()
            && let Some(path) = tab.storage.path()
        {
            return self.finish_word_save(id, path.to_owned(), false, close, w, cx);
        }
        let revision = tab.session.rev();
        let dir = tab
            .storage
            .path()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .or_else(dirs::document_dir)
            .unwrap_or_default();
        let name = if export {
            Path::new(&tab.name)
                .with_extension("pdf")
                .to_string_lossy()
                .into_owned()
        } else if tab.storage.path().is_none() {
            tab.name.clone()
        } else {
            tab.storage.suggested_name()
        };
        // An omitted suffix means the format proposed by the save sheet.
        // In particular, an unchanged DOCM/DOTM copy must retain its flavor.
        let suffix = Path::new(&name).extension().map(|ext| ext.to_os_string());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(w, async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            let _ = cx.update(|w, cx| {
                this.update(cx, |this, cx| {
                    let result = answer.and_then(|path| {
                        let Some(mut path) = path else {
                            this.quit_tabs = None;
                            this.words.restored.clear();
                            return Ok(());
                        };
                        ensure!(
                            this.words
                                .tabs
                                .get(&id)
                                .is_some_and(|t| t.session.rev() == revision),
                            "This document changed. Save it again."
                        );
                        if path.extension().is_none()
                            && let Some(suffix) = suffix
                        {
                            path.set_extension(suffix);
                        }
                        this.finish_word_save(id, path, export, close, w, cx)
                    });
                    if let Err(e) = result {
                        this.quit_tabs = None;
                        this.error(e, w, cx);
                    }
                })
            });
        })
        .detach();
        Ok(())
    }

    fn finish_word_save(
        &mut self,
        id: WordId,
        path: PathBuf,
        export: bool,
        close: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let target = path.canonicalize().unwrap_or_else(|_| path.clone());
        ensure!(
            !self
                .words
                .tabs
                .iter()
                .any(|(other, t)| *other != id && t.storage.path() == Some(&target))
                && !self
                    .session
                    .docs()
                    .iter()
                    .any(|d| d.path.as_deref().map(Path::new) == Some(&target)),
            "Choose a different name from the open file."
        );
        let tab = self
            .words
            .tabs
            .get_mut(&id)
            .context("Document was closed")?;
        if export {
            tab.storage.export_pdf(&path, &tab.session.doc)?;
            self.message(format!("Exported {}", document::name(&path)), cx);
        } else {
            tab.storage
                .save(&path, &tab.session.doc, tab.session.dirty)?;
            tab.live = None;
            tab.name = document::name(&path);
            tab.session.dirty = false;
            tab.session.close_typing();
            self.prefs.remember(&path);
            self.message(format!("Saved {}", document::name(&path)), cx);
            if let Some(quit) = close {
                self.close_word(id, quit, cx);
                if quit {
                    self.ask_close(true, w, cx);
                }
            }
        }
        Ok(())
    }
}
