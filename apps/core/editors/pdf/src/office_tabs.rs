//! Workbooks and presentations share the document window and retain separate edit sessions.
use super::*;
use skaf_sheets::{OfficeCommand, OfficeView, PreparedOffice};
use std::path::Path;

pub(super) struct OfficeTab {
    pub(super) view: Entity<OfficeView>,
    pub(super) format: FileFormat,
    pub(super) name: String,
    pub(super) path: Option<PathBuf>,
    pub(super) dirty: bool,
    pub(super) busy: bool,
    opened_from: Option<PathBuf>,
}

impl Editor {
    pub(super) fn add_office(
        &mut self,
        format: FileFormat,
        prepared: Option<PreparedOffice>,
        opened_from: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = cx.weak_entity();
        let id = self.next_office;
        self.next_office += 1;
        let view = cx.new(|cx| match format {
            FileFormat::Slides => OfficeView::presentation_tab(prepared, w, cx),
            _ => {
                let mut workbook = OfficeView::workbook_tab(prepared, w, cx);
                let activate_host = host.clone();
                workbook.on_activate_workbook_tab(move |w, cx| {
                    let _ = activate_host.update(cx, |editor, cx| {
                        editor.switch_office(id, cx);
                        if let Some(tab) = editor.office_tabs.get(&id) {
                            tab.view.update(cx, |book, cx| book.focus_tab(w, cx));
                        }
                    });
                });
                workbook.on_open_workbook_tab(move |book, w, cx| {
                    host.update(cx, |editor, cx| {
                        editor.add_office(FileFormat::Sheets, Some(book), None, w, cx);
                        if let Some(tab) = editor
                            .active_office()
                            .and_then(|id| editor.office_tabs.get(&id))
                        {
                            tab.view.update(cx, |book, cx| book.focus_tab(w, cx));
                        }
                    })
                });
                workbook
            }
        });
        let book = view.read(cx);
        self.office_tabs.insert(
            id,
            OfficeTab {
                format,
                name: book.tab_name(),
                path: book.tab_path().map(Path::to_owned),
                dirty: book.tab_dirty(cx),
                busy: book.tab_busy(),
                view: view.clone(),
                opened_from,
            },
        );
        cx.observe(&view, move |editor, book, cx| {
            let book = book.read(cx);
            let Some(tab) = editor.office_tabs.get_mut(&id) else {
                return;
            };
            let path = book.tab_path().map(Path::to_owned);
            let previous = std::mem::replace(&mut tab.path, path.clone());
            tab.name = book.tab_name();
            tab.dirty = book.tab_dirty(cx);
            tab.busy = book.tab_busy();
            if previous != path
                && let Some(path) = path
            {
                tab.opened_from = None;
                editor.remember_saved_tab(OpenDocument::Office(id), previous, &path);
            }
            cx.notify();
        })
        .detach();
        self.restore_tab_pin(OpenDocument::Office(id));
        self.switch_office(id, cx);
    }

    pub(super) fn active_office(&self) -> Option<usize> {
        match self.active_document() {
            Some(OpenDocument::Office(id)) => Some(id),
            _ => None,
        }
    }

    pub(super) fn office_for_path(&self, path: &Path) -> Option<usize> {
        self.office_tabs.iter().find_map(|(&id, tab)| {
            (tab.path.as_deref() == Some(path) || tab.opened_from.as_deref() == Some(path))
                .then_some(id)
        })
    }

    pub(super) fn switch_office(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.active_office() != Some(id) && self.office_tabs.contains_key(&id) {
            self.switch(None, cx);
            self.workspace.select(Some(OpenDocument::Office(id)));
            cx.notify();
        }
    }

    pub(super) fn office_body(
        &mut self,
        id: usize,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<OfficeView>> {
        let view = self.office_tabs.get(&id)?.view.clone();
        let strip = self.document_strip(view.read(cx).document_strip_width(width), cx);
        let focus = self.dialog.is_none()
            && self.focus.is_focused(window)
            && self.office_tabs[&id].format == FileFormat::Slides;
        view.update(cx, |office, cx| {
            office.set_document_strip(strip);
            if focus {
                office.focus_tab(window, cx);
            }
        });
        Some(view)
    }

    pub(super) fn presenting(&self, cx: &App) -> bool {
        self.active_office()
            .and_then(|id| self.office_tabs.get(&id))
            .is_some_and(|tab| tab.view.read(cx).tab_presenting())
    }

    pub(super) fn leave_office_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .active_office()
            .and_then(|id| self.office_tabs.get(&id))
            && tab.view.read(cx).tab_presenting()
        {
            self.exit_slideshow_fullscreen |=
                tab.view.update(cx, |office, cx| office.leave_tab(cx));
        }
    }

    pub(super) fn office_command(
        &mut self,
        command: OfficeCommand,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self
            .active_office()
            .and_then(|id| self.office_tabs.get(&id))
        {
            tab.view
                .update(cx, |book, cx| book.workspace_command(command, w, cx));
        }
    }

    pub(super) fn save_office(
        &mut self,
        id: usize,
        plan: Option<ClosePlan>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.office_tabs.get(&id).map(|tab| tab.view.clone()) else {
            return;
        };
        let parent = cx.weak_entity();
        view.update(cx, |book, cx| {
            book.save_tab(w, cx, move |path, w, cx| {
                let Some(plan) = plan else { return };
                w.defer(cx, move |w, cx| {
                    let _ = parent.update(cx, |editor, cx| {
                        if let Some(path) = path {
                            editor.close_office(
                                id,
                                matches!(plan, ClosePlan::Quit),
                                Some(path),
                                cx,
                            );
                            editor.continue_close(plan, w, cx);
                        } else if matches!(plan, ClosePlan::Quit) {
                            editor.workspace.cancel_quit();
                        }
                    });
                });
            })
        });
    }

    pub(super) fn close_office(
        &mut self,
        id: usize,
        quit: bool,
        saved: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let tab = OpenDocument::Office(id);
        if let Some(path) = &saved
            && let Some(sheet) = self.office_tabs.get_mut(&id)
            && sheet.path.as_ref() != Some(path)
        {
            let previous = sheet.path.replace(path.clone());
            self.remember_saved_tab(tab, previous, path);
        }
        self.remove_tab_pin(tab, quit, cx);
        if self.active_office() == Some(id) {
            self.leave_office_tab(cx);
        }
        if let Some(sheet) = self.office_tabs.remove(&id) {
            if quit {
                self.workspace.remember_closed(tab, saved.or(sheet.path));
            }
            if self.active_office() == Some(id) {
                self.resume_open_document(cx);
            }
        }
    }

    pub(super) fn resume_open_document(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.open_document_ids().last() {
            self.activate_document(tab, cx);
        } else {
            self.switch(None, cx);
        }
    }
}
