use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum OpenDocument {
    Pdf(DocId),
    Word(word::WordId),
}

impl OpenDocument {
    pub(super) fn active(self, editor: &Editor) -> bool {
        match self {
            Self::Pdf(id) => editor.active == Some(id),
            Self::Word(id) => editor.words.active == Some(id),
        }
    }

    pub(super) fn switch_command(self) -> Command {
        match self {
            Self::Pdf(id) => Command::Switch(id),
            Self::Word(id) => Command::Word(word::Action::Switch(id)),
        }
    }

    pub(super) fn path(self, editor: &Editor) -> Option<&std::path::Path> {
        match self {
            Self::Pdf(id) => editor
                .session
                .get(id)?
                .path
                .as_deref()
                .map(std::path::Path::new),
            Self::Word(id) => editor.words.tabs.get(&id)?.storage.path(),
        }
    }
}

pub(crate) struct TabInfo {
    pub id: OpenDocument,
    pub name: String,
    pub dirty: bool,
    pub pinned: bool,
    pub zoom: Option<f32>,
}

impl Editor {
    pub(super) fn ordered_tabs(&self) -> Vec<TabInfo> {
        let pdfs = self.session.docs().iter().map(|doc| TabInfo {
            id: OpenDocument::Pdf(doc.id),
            name: doc.display_name(),
            dirty: doc.dirty,
            pinned: self
                .document_strip
                .pinned
                .contains(&OpenDocument::Pdf(doc.id)),
            zoom: (self.active == Some(doc.id)).then_some(self.scale * 100.),
        });
        let words = self.words.tabs.iter().map(|(&id, tab)| TabInfo {
            id: OpenDocument::Word(id),
            name: tab.name.clone(),
            dirty: tab.needs_save(),
            pinned: self.document_strip.pinned.contains(&OpenDocument::Word(id)),
            zoom: Some(tab.zoom_percent()).filter(|z| *z > 0.),
        });
        let mut tabs = pdfs.chain(words).collect::<Vec<_>>();
        if !self.document_strip.pinned.is_empty() {
            tabs.sort_by_key(|tab| !tab.pinned);
        }
        tabs
    }

    pub(super) fn go_home(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active {
            self.home_return = Some(OpenDocument::Pdf(id));
        } else if let Some(id) = self.words.active {
            self.home_return = Some(OpenDocument::Word(id));
        }
        self.switch(None, cx);
    }

    pub(super) fn home_back_command(&self) -> Option<Command> {
        match self.home_return {
            Some(OpenDocument::Pdf(id)) if self.session.get(id).is_some() => {
                Some(Command::Switch(id))
            }
            Some(OpenDocument::Word(id)) if self.words.tabs.contains_key(&id) => {
                Some(Command::Word(word::Action::Switch(id)))
            }
            _ => self
                .session
                .docs()
                .last()
                .map(|doc| Command::Switch(doc.id))
                .or_else(|| {
                    self.words
                        .tabs
                        .keys()
                        .next_back()
                        .map(|&id| Command::Word(word::Action::Switch(id)))
                }),
        }
    }

    pub(super) fn switch(&mut self, id: Option<DocId>, cx: &mut Context<Self>) {
        if id.is_some() && id == self.active {
            return;
        }
        self.leave_focus_mode();
        self.end_word_input();
        self.close_word_proof();
        self.words.park_pages(cx);
        self.words.active = None;
        self.switch_preview(id, cx);
        self.page_stack = Default::default();
        self.animate_zoom = false;
        self.page_toolbar.zoom_input = None;
        self.compact_navigation_open = false;
        self.compact_inspector_open = false;
        self.park_studio_review();
        self.studio = Default::default();
        self.metadata_input = None;
        self.inline_field = None;
        self.comment = None;
        if let Some(old) = self.active {
            self.session.suspend_view(old);
        }
        self.active = id;
        if id.is_none() {
            self.refresh_recents(cx);
        }
        self.content.clear();
        self.review = Default::default();
        self.markup.close();
        self.notice_action = None;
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
        self.toast = None;
        self.grid_scroll.set_offset(Point::default());
        self.nav_scroll.set_offset(Point::default());
        self.bookmark_scroll.set_offset(Point::default());
        self.ticket += 1;
        if let Some(id) = id {
            self.tabs
                .open(id, || self.prefs.initial_reading_view(self.session.get(id)));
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
        let Some(page) = self.tabs.destination(
            self.active,
            page,
            self.count(),
            animate && self.page_stack.animating_jump(),
        ) else {
            return;
        };
        if let Some(id) = self.active
            && self.tabs.view_mut(id).select(page)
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
            self.left && !self.grid && (width >= 945. || self.panel.is_none())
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
