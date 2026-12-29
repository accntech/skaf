use super::*;

impl Editor {
    pub(super) fn toggle_navigation(&mut self, page: usize, window: &mut Window) {
        self.leave_focus_mode();
        let width = f32::from(window.viewport_size().width);
        self.left = !self.show_navigation(width);
        self.grid = false;
        self.reveal_page(page);
    }

    pub(super) fn toggle_inspector(&mut self, p: Panel, compact: bool, window: &Window) {
        self.leave_focus_mode();
        self.exit_markup();
        let visible = if compact {
            self.compact_inspector_open
        } else {
            !self.grid || self.organizer.inspector_open
        };
        self.panel = (!visible || self.panel != Some(p)).then_some(p);
        if self.panel != Some(Panel::Properties) {
            self.metadata_input = None;
        }
        if self.grid || !desktop_shell::sidebar::below_page(window) {
            self.compact_navigation_open = false;
        }
        self.compact_inspector_open = self.panel.is_some();
        self.organizer.inspector_open = self.grid && self.panel.is_some();
        if self.panel == Some(Panel::Studio) {
            self.grid = false;
            self.tool = Tool::Select;
            self.selected_text = None;
            self.gesture = None;
        } else if self.panel == Some(Panel::Edit) {
            self.grid = false;
            self.tool = Tool::EditText;
            self.selected_text = None;
            self.gesture = None;
        } else if matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
        ) {
            self.tool = Tool::Select;
        }
        self.content.clear();
    }

    pub(super) fn toggle_continuous(&mut self, page: usize, cx: &mut Context<Self>) -> Result<()> {
        let id = self.id()?;
        let continuous = !self.continuous();
        if let Some(mode) = &mut self.focus_mode {
            mode.continuous = continuous;
        } else {
            self.workspace.primary.tabs.view_mut(id).continuous = continuous;
        }
        self.grid = false;
        self.painted_page.set(None);
        self.wheel = Default::default();
        self.goto(page, cx);

        Ok(())
    }

    pub(crate) fn select_editor_tool(
        &mut self,
        tool: Tool,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(tool, Tool::Select | Tool::Pan) {
            self.leave_focus_mode();
        }
        #[cfg(target_os = "macos")]
        {
            self.paper_cursor
                .note_glyph(markup::note_glyph(self.markup.note_icon()));
            self.paper_cursor.tool_changed(tool, window.capslock().on);
        }
        self.content.clear();
        if self.panel == Some(Panel::Studio) {
            self.panel = Some(Panel::Tools);
        }
        self.tool = tool;
        self.markup.close();
        if tool.is_markup() {
            self.markup.open(tool, window, cx);
        }
        if tool.is_markup()
            || matches!(
                tool,
                Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
            )
        {
            self.panel = Some(Panel::Edit);
        }
        if compact {
            self.compact_inspector_open = false;
            self.compact_navigation_open = false;
        }
        self.grid = false;
        self.gesture = None;
        self.selected_text = None;
    }

    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_focus_mode();
        self.exit_markup();
        if matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode | Tool::Move
        ) {
            self.tool = Tool::Select;
            self.content.clear();
        }
        self.panel = Some(Panel::Search);
        if !desktop_shell::sidebar::below_page(window) {
            self.compact_navigation_open = false;
        }
        self.compact_inspector_open = true;
        self.grid = false;
        self.find_ui.search.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        if self.find_ui.query.is_empty() {
            self.find(self.find_ui.search.read(cx).value().to_string(), true, cx);
        }
    }
}

impl Editor {
    pub(crate) fn reset_search(&mut self) {
        self.find_ui.search_version.fetch_add(1, Ordering::Relaxed);
        self.find_ui.query.clear();
        self.find_ui.searching = false;
        self.find_ui.no_text = false;
        self.find_ui.results.clear();
        self.find_ui.search_scroll.set_offset(Point::default());
        self.find_ui.result = 0;
    }

    pub fn find(&mut self, query: String, jump_to_first: bool, cx: &mut Context<Self>) {
        self.reset_search();
        self.find_ui.query = query.trim().into();
        cx.notify();
        if self.find_ui.query.is_empty() {
            return;
        }
        let Some(doc) = self.doc() else { return };
        let id = doc.id;
        let Some(config) = self.workspace.primary.session.render_config(id) else {
            return;
        };
        let data = doc.display.clone();
        let query = self.find_ui.query.clone();
        let needle = query.clone();
        let fuzzy = self
            .find_ui
            .fuzzy_search
            .then(|| skaf_search::FuzzyQuery::new(&needle, false))
            .flatten();
        self.find_ui.searching = true;
        let version = self.find_ui.search_version.clone();
        let token = version.load(Ordering::Relaxed);
        let timer = cx.background_executor().timer(Duration::from_millis(130));
        let job = cx.background_spawn(async move {
            timer.await;
            if version.load(Ordering::Relaxed) != token {
                return (vec![], false);
            }
            let mut renderer = PageRenderer::new(data, config);
            let mut hits = vec![];
            let mut any_text = false;
            for n in 0..renderer.page_count() {
                if version.load(Ordering::Relaxed) != token {
                    break;
                }
                let r = renderer.render(RenderRequest {
                    page: n,
                    kind: RequestKind::Text,
                    ..Default::default()
                });
                if let Some(text) = r.text {
                    any_text |= !text.glyphs.is_empty();
                    let limit = 1000 - hits.len();
                    let ranges = if let Some(fuzzy) = &fuzzy {
                        text.find_with(|chars| fuzzy.find(chars, limit))
                    } else {
                        text.find_opts_limited(&needle, false, false, limit)
                    };
                    for range in ranges {
                        let start = range.start.saturating_sub(18);
                        let matched_len = text.text_of(range.clone()).len();
                        let end = text.text_of(start..range.end).len();
                        let context = text.text_of(start..(range.end + 30).min(text.glyphs.len()));
                        let snippet = crate::ui::FindExcerpt::new(&context, end - matched_len..end);
                        hits.push((n, range, snippet));
                    }
                }
                if hits.len() >= 1000 {
                    break;
                }
            }
            (hits, !any_text)
        });
        cx.spawn(async move |this, cx| {
            let (hits, no_text) = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.pdf_active() == Some(id)
                    && this.find_ui.query == query
                    && this.find_ui.search_version.load(Ordering::Relaxed) == token
                {
                    this.find_ui.searching = false;
                    this.find_ui.results = hits;
                    this.find_ui.no_text = no_text;
                    if !jump_to_first {
                        let page = this.page();
                        if let Some(index) =
                            this.find_ui.results.iter().position(|hit| hit.0 == page)
                        {
                            this.find_ui.result = index;
                            this.find_ui.search_scroll.scroll_to_item(index);
                        }
                    } else if this.panel == Some(Panel::Search)
                        && !this.grid
                        && this.dialog.is_none()
                        && let Some((page, _, _)) = this.find_ui.results.first()
                    {
                        this.goto(*page, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn next_result(&mut self, back: bool, cx: &mut Context<Self>) {
        let len = self.find_ui.results.len();
        if len > 0 {
            self.find_ui.result = (self.find_ui.result + if back { len - 1 } else { 1 }) % len;
            self.find_ui
                .search_scroll
                .scroll_to_item(self.find_ui.result);
            self.goto(self.find_ui.results[self.find_ui.result].0, cx);
        }
    }
}
