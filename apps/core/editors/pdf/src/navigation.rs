use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum OpenDocument {
    Pdf(DocId),
    Word(word::WordId),
    Office(usize),
}

impl OpenDocument {
    pub(super) fn format(self, editor: &Editor) -> FileFormat {
        match self {
            Self::Pdf(_) => FileFormat::Pdf,
            Self::Word(_) => FileFormat::Docs,
            Self::Office(id) => editor
                .office_tabs
                .get(&id)
                .map_or(FileFormat::Sheets, |tab| tab.format),
        }
    }

    pub(super) fn active(self, editor: &Editor) -> bool {
        editor.active_document() == Some(self)
    }

    pub(super) fn switch_command(self) -> Command {
        match self {
            Self::Pdf(id) => Command::Switch(id),
            Self::Word(id) => Command::Word(word::Action::Switch(id)),
            Self::Office(id) => Command::SwitchOffice(id),
        }
    }

    pub(super) fn path(self, editor: &Editor) -> Option<&std::path::Path> {
        match self {
            Self::Pdf(id) => editor
                .workspace
                .primary
                .session
                .get(id)?
                .path
                .as_deref()
                .map(std::path::Path::new),
            Self::Word(id) => editor.workspace.secondary.get(id)?.path(),
            Self::Office(id) => editor.office_tabs.get(&id)?.path.as_deref(),
        }
    }
}

pub(crate) type TabInfo = desktop_shell::workspace::TabInfo<OpenDocument>;

impl Editor {
    pub(super) fn active_document(&self) -> Option<OpenDocument> {
        self.workspace.active()
    }

    pub(super) fn pdf_active(&self) -> Option<DocId> {
        if let Some(OpenDocument::Pdf(id)) = self.active_document() {
            Some(id)
        } else {
            None
        }
    }

    pub(super) fn active_word(&self) -> Option<word::WordId> {
        if let Some(OpenDocument::Word(id)) = self.active_document() {
            Some(id)
        } else {
            None
        }
    }

    pub(super) fn open_document_ids(&self) -> impl Iterator<Item = OpenDocument> + '_ {
        self.workspace
            .primary
            .session
            .docs()
            .iter()
            .map(|doc| OpenDocument::Pdf(doc.id))
            .chain(self.workspace.secondary.ids().map(OpenDocument::Word))
            .chain(self.office_tabs.keys().copied().map(OpenDocument::Office))
    }

    pub(super) fn tab_dirty(&self, tab: OpenDocument) -> Option<bool> {
        match tab {
            OpenDocument::Pdf(id) => self.workspace.primary.session.get(id).map(|doc| doc.dirty),
            OpenDocument::Word(id) => self
                .workspace
                .secondary
                .get(id)
                .map(word::WordTab::needs_save),
            OpenDocument::Office(id) => self.office_tabs.get(&id).map(|tab| tab.dirty),
        }
    }

    pub(super) fn activate_document(&mut self, tab: OpenDocument, cx: &mut Context<Self>) {
        match tab {
            OpenDocument::Pdf(id) => self.switch(Some(id), cx),
            OpenDocument::Word(id) => self.switch_word(id, cx),
            OpenDocument::Office(id) => self.switch_office(id, cx),
        }
    }

    pub(super) fn ordered_tabs(&self) -> Vec<TabInfo> {
        let pdfs = self
            .workspace
            .primary
            .session
            .docs()
            .iter()
            .map(|doc| TabInfo {
                id: OpenDocument::Pdf(doc.id),
                name: doc.display_name(),
                dirty: doc.dirty,
                pinned: false,
            });
        let words = self.workspace.secondary.iter().map(|(id, tab)| TabInfo {
            id: OpenDocument::Word(id),
            name: tab.display_name().to_owned(),
            dirty: tab.needs_save(),
            pinned: false,
        });
        let sheets = self.office_tabs.iter().map(|(&id, tab)| TabInfo {
            id: OpenDocument::Office(id),
            name: tab.name.clone(),
            dirty: tab.dirty,
            pinned: false,
        });
        self.workspace.order_tabs(pdfs.chain(words).chain(sheets))
    }

    pub(super) fn go_home(&mut self, cx: &mut Context<Self>) {
        self.workspace.leave_for_home();
        self.switch(None, cx);
    }

    pub(super) fn home_back_command(&self) -> Option<Command> {
        self.workspace
            .return_from_home(
                |tab| self.tab_dirty(tab).is_some(),
                || {
                    self.workspace
                        .primary
                        .session
                        .docs()
                        .last()
                        .map(|doc| OpenDocument::Pdf(doc.id))
                        .or_else(|| {
                            self.workspace
                                .secondary
                                .ids()
                                .next_back()
                                .map(OpenDocument::Word)
                        })
                        .or_else(|| {
                            self.office_tabs
                                .keys()
                                .next_back()
                                .copied()
                                .map(OpenDocument::Office)
                        })
                },
            )
            .map(OpenDocument::switch_command)
    }

    pub(super) fn switch(&mut self, id: Option<DocId>, cx: &mut Context<Self>) {
        if id.is_some() && id == self.pdf_active() {
            return;
        }
        self.leave_focus_mode();
        self.leave_office_tab(cx);
        self.deactivate_word(cx);
        self.switch_preview(id, cx);
        self.page_stack = Default::default();
        self.animate_zoom = false;
        self.zoom_input = None;
        self.compact_navigation_open = false;
        self.compact_inspector_open = false;
        self.park_studio_review();
        self.studio = Default::default();
        self.metadata_input = None;
        self.inline_field = None;
        self.comment = None;
        if let Some(old) = self.pdf_active() {
            self.workspace.primary.session.suspend_view(old);
        }
        self.workspace.select(id.map(OpenDocument::Pdf));
        if id.is_none() {
            self.refresh_recents(cx);
        }
        self.content.clear();
        self.review = Default::default();
        self.markup.close();
        self.notices.notice_action = None;
        self.grid = false;
        self.organizer.inspector_open = false;
        self.organizer.dismiss();
        self.split_setup = None;
        self.dragging_page = None;
        self.grid_reorder = None;
        self.tool = Tool::Select;
        self.painted_page.set(None);
        self.gesture = None;
        self.reset_search();
        self.wheel = Default::default();
        self.notices.toast = None;
        self.grid_scroll.set_offset(Point::default());
        self.nav_scroll.set_offset(Point::default());
        self.bookmark_scroll.set_offset(Point::default());
        self.notices.ticket += 1;
        if let Some(id) = id {
            self.workspace.primary.tabs.open(id, || {
                self.prefs
                    .initial_reading_view(self.workspace.primary.session.get(id))
            });
            if self.panel.is_some() {
                self.panel = Some(Panel::Tools);
            }
        }
        self.goto(self.page(), cx);
    }

    pub(super) fn goto(&mut self, page: usize, cx: &mut Context<Self>) {
        self.goto_with_motion(page, false, cx);
    }

    pub(super) fn goto_with_motion(&mut self, page: usize, animate: bool, cx: &mut Context<Self>) {
        if self.content.is_editing() || self.comment.is_some() {
            self.warn_draft(cx);
            return;
        }
        let animate = animate && self.continuous() && !self.grid;
        let Some(page) = self.workspace.primary.tabs.destination(
            self.pdf_active(),
            page,
            self.count(),
            animate && self.page_stack.animating_jump(),
        ) else {
            return;
        };
        if let Some(id) = self.pdf_active()
            && self.workspace.primary.tabs.view_mut(id).select(page)
        {
            self.record_reading_position(cx);
        }
        self.reset_page_selection(page, cx);
        if animate {
            self.page_stack.animate_jump(
                self.canvas_scroll.offset(),
                self.nav_scroll.offset().y,
                cx,
            );
        } else if self.continuous() {
            self.page_stack.jump();
        } else {
            self.canvas_scroll.set_offset(Point::default());
        }
        if !animate {
            self.reveal_page(page);
        }
        cx.notify();
    }

    pub(super) fn reset_page_selection(&mut self, page: usize, cx: &mut Context<Self>) {
        self.navigate_studio_review(page);
        self.content.clear();
        self.markup.cancel_move(cx);
        self.markup.clear_move_preview(cx);
        self.markup.cancel_existing();
        self.selection = BTreeSet::from([page]);
        self.selected_text = None;
        self.gesture = None;
    }

    pub(super) fn show_navigation(&self, width: f32) -> bool {
        if crate::ui::compact_workspace(width) {
            self.compact_navigation_open && !self.grid
        } else {
            self.left && !self.grid
        }
    }

    pub(super) fn thumbnail_offset(&self, page: usize) -> Pixels {
        let height = f32::from(self.nav_scroll.bounds().size.height).max(canvas::THUMB);
        let offset = -f32::from(self.nav_scroll.offset().y);
        let top = page as f32 * canvas::THUMB;
        px(-offset.clamp((top + canvas::THUMB - height).max(0.), top))
    }

    pub(super) fn reveal_page(&self, page: usize) {
        self.nav_scroll
            .set_offset(point(px(0.), self.thumbnail_offset(page)));
    }
}
