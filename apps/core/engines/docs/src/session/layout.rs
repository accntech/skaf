//! Screen pagination, transient previews and print output for one editor.
use super::doc_state::{Selection, TypedWord, typed_range};
use super::locale::system_locale;
use super::snapshot_types::{LayoutEntry, ViewKey};
use super::view::DRAFT_WIDTH;
use super::{DocLayout, Document, LayoutOptions, Session, StoryRef, Value};
use document::Pos;
use layout::{HideDeleted, LayoutCache, ProofOptions, TypingWord, ViewMode};
use std::sync::Arc;

pub(super) struct TextLayoutEdit {
    owner: u64,
    previous: u64,
    current: u64,
    index: usize,
    paragraph: u64,
}

impl TextLayoutEdit {
    fn can_refresh(&self, pages: &LayoutEntry, key: &ViewKey, generation: u64) -> bool {
        pages.revision == (self.previous, generation) && pages.typing.is_none_or(|word| word.rev == self.paragraph) && &pages.view == key
    }
}

enum PaperContent {
    Export { markup: bool },
    Print { markup: bool },
}

impl PaperContent {
    fn flags(self) -> (bool, bool) {
        match self {
            Self::Export { markup } => (markup, false),
            Self::Print { markup } => (markup, !markup),
        }
    }
}

impl Session {
    fn viewport(&self, paper: bool) -> LayoutOptions {
        let view = &self.view;
        let reading = !paper && view.read_mode;
        let mode = if paper {
            ViewMode::Print
        } else if reading {
            ViewMode::Read
        } else {
            view.mode
        };
        LayoutOptions {
            read_height: if reading { view.read_height } else { 0.0 },
            web_width: match mode {
                ViewMode::Web => view.web_width,
                ViewMode::Read => view.read_width,
                _ => DRAFT_WIDTH,
            },
            view: mode,
            autofill_fields: !paper && view.autofill_fields,
            ..Default::default()
        }
    }

    pub(crate) fn view_layout_options(&self) -> LayoutOptions {
        self.viewport(false)
    }

    fn revision_display(&self, options: &mut LayoutOptions) {
        options.hide_marked = self.prefs.markup.hidden_deletions();
        options.hide_deleted = !self.view.show_markup;
        options.deletions_in_balloons = self.revision_balloons_for(options.view);
    }

    pub(crate) fn layout_hides_deleted(&self, story: StoryRef) -> HideDeleted {
        let mut options = self.view_layout_options();
        self.revision_display(&mut options);
        options.hides_deleted(story)
    }

    fn screen_key(&self, paper: bool, options: &LayoutOptions) -> ViewKey {
        let mode = options.view;
        let view = &self.view;
        ViewKey {
            proof: ProofOptions { spelling: self.prefs.spelling(), grammar: self.prefs.mark_grammar },
            proofing: view.proofing,
            shown: (self.prefs.marks.hidden() || view.marks, view.field_codes),
            autofill_fields: options.autofill_fields,
            deleted: (options.hide_deleted, options.hide_marked, options.deletions_in_balloons),
            numeral: view.numeral,
            outline: (mode == ViewMode::Outline).then(|| view.outline.view()),
            spacing: if !paper && view.read_mode { view.read_line_spacing.map(f32::to_bits) } else { None },
            width: (mode != ViewMode::Print).then_some(options.web_width),
            height: options.read_height,
            mode,
        }
    }

    fn resolve_fields(&self, options: &mut LayoutOptions) {
        let (name, path) = self.resolved_filenames();
        options.filename = Some(name.into());
        options.filepath = Some(path.into());
        options.numeral = self.view.numeral.resolve(system_locale());
    }

    /// Return screen pages for the current viewport and spelling state.
    pub fn layout(&mut self) -> Arc<DocLayout> {
        self.update_screen_cache(false)
    }

    /// Resolve page numbers against paper without changing the active view.
    pub(crate) fn page_layout(&mut self) -> Arc<DocLayout> {
        self.update_screen_cache(true)
    }

    pub(crate) fn cached_layout(&self) -> Option<&DocLayout> {
        self.layout.iter().flatten().find_map(|slot| (slot.revision.0 == self.rev).then_some(slot.pages.as_ref()))
    }

    fn update_screen_cache(&mut self, paper: bool) -> Arc<DocLayout> {
        let active_word = self.typing_word();
        self.screen_pages(paper, active_word)
    }

    fn screen_pages(&mut self, paper: bool, typing: Option<TypingWord>) -> Arc<DocLayout> {
        let mut options = self.viewport(paper);
        self.revision_display(&mut options);
        let view = self.screen_key(paper, &options);
        let revision = (self.rev, proof::dictionary_generation());
        for i in 0..self.layout.len() {
            if let Some(entry) = &self.layout[i]
                && entry.matches(&view, revision, typing)
            {
                let result = entry.pages.clone();
                self.layout.swap(i, 0);
                return result;
            }
        }

        self.resolve_fields(&mut options);
        options.proofing = view.proofing;
        options.proof = view.proof;
        options.typing_word = typing;
        options.outline.clone_from(&view.outline);
        options.read_line_spacing = view.spacing.map(f32::from_bits);
        (options.show_hidden, options.field_codes) = view.shown;

        // Retire stale trees before a full build. Only the last matching
        // viewport and one changed paragraph can contribute to the result.
        let refresh = self.text_layout_edit.take().filter(|change| change.owner == self.document_id() && change.current == self.rev);
        let mut alternate = None;
        let mut refreshed = None;
        for mut entry in std::mem::take(&mut self.layout).into_iter().flatten() {
            if entry.revision == revision {
                if alternate.is_none() {
                    alternate = Some(entry);
                }
            } else if refreshed.is_none()
                && let Some(change) = &refresh
                && change.can_refresh(&entry, &view, revision.1)
                && layout::refresh_body_paragraph(&self.doc, &mut self.cache, &options, &mut entry.pages, change.index)
            {
                refreshed = Some(entry.pages);
            }
        }
        let pages = refreshed.unwrap_or_else(|| Arc::new(layout::layout(&self.doc, &mut self.cache, &options)));
        self.layout = [Some(LayoutEntry { view, typing, revision, pages: pages.clone() }), alternate];
        pages
    }

    pub fn relayout(&mut self) {
        self.cache.clear();
        self.text_layout_edit = None;
        self.layout.fill(None);
    }

    fn typing_word(&mut self) -> Option<TypingWord> {
        let word = self.typing.as_ref()?;
        if self.sel.is_collapsed()
            && word.at == self.sel.drag.end
            && let Some(line) = self.doc.para_at(&word.at)
            && typed_range(&line.text, word.at.off).as_ref() == Some(&word.bytes)
        {
            return Some(TypingWord::new(line.rev, word.bytes.clone()));
        }
        self.typing = None;
        None
    }

    pub(super) fn note_typing(&mut self, id: &str, before: Option<&Document>, prior: &Selection) {
        let at = &self.sel.drag.end;
        if id.starts_with("text.")
            && let Some(old) = before
            && old.para_at(at).map(|p| &p.text) != self.doc.para_at(at).map(|p| &p.text)
        {
            self.typing = self.word_being_typed();
        } else if prior != &self.sel {
            self.typing = None;
        }
    }

    fn word_being_typed(&self) -> Option<TypedWord> {
        let cursor = &self.sel.drag.end;
        self.sel.is_collapsed().then_some(())?;
        let bytes = typed_range(&self.doc.para_at(cursor)?.text, cursor.off)?;
        Some(TypedWord { bytes, at: cursor.clone() })
    }

    pub(super) fn note_text_layout_edit(&mut self, before: &Document, rev: u64, prior: &Selection) {
        self.text_layout_edit = None;
        let focus = &self.sel.drag.end;
        if focus.story != StoryRef::Body || focus.path.depth() != 0 || prior.drag.end.story != StoryRef::Body || prior.drag.end.path != focus.path {
            return;
        }
        // Comparing all sibling blocks pays off only if there are reusable pages.
        if !self.layout.iter().flatten().any(|entry| entry.revision.0 == rev && entry.view.mode == ViewMode::Print) {
            return;
        }
        let index = focus.path.last();
        let after = &self.doc;
        if !before.parts.is_empty()
            || !before.endnote_separators.is_empty()
            || !before.footnote_separators.is_empty()
            || !Arc::ptr_eq(&before.numbering, &after.numbering)
            || !Arc::ptr_eq(&before.styles, &after.styles)
            || before.body.len() != after.body.len()
            || before.settings != after.settings
            || before.last_section != after.last_section
        {
            return;
        }
        let pair = before.body.get(index).zip(after.body.get(index));
        let Some((old, new)) = pair.and_then(|(a, b)| a.as_para().zip(b.as_para())) else { return };
        if new.rev == old.rev
            || !new.objects.is_empty()
            || !old.objects.is_empty()
            || new.mark != old.mark
            || new.section != old.section
            || new.props != old.props
        {
            return;
        }
        let unchanged = |range: std::ops::Range<usize>| before.body[range.clone()].iter().zip(&after.body[range]).all(|(a, b)| Arc::ptr_eq(a, b));
        if unchanged(0..index) && unchanged(index + 1..after.body.len()) {
            self.text_layout_edit = Some(TextLayoutEdit { previous: rev, current: self.rev, index, owner: self.document_id(), paragraph: old.rev });
        }
    }

    /// Speculative edits return their own document and caret so paths in the
    /// resulting pages are always interpreted against the correct content.
    pub fn preview_layout(&mut self, id: &str, params: &Value) -> Option<(Document, Selection, Arc<DocLayout>)> {
        let crop = (id == "picture.crop").then(|| (self.picture_looks.clone(), self.originals.clone()));
        self.preview_layout_with(|draft| {
            if let Some((looks, images)) = crop {
                draft.picture_looks = looks;
                draft.originals = images;
            }
            draft.run(id, params)
        })
    }

    pub fn preview_layout_with(&mut self, edit: impl FnOnce(&mut Session) -> crate::CmdResult) -> Option<(Document, Selection, Arc<DocLayout>)> {
        let active = self.typing_word();
        let mut draft = Session::with_registry(self.doc.clone(), Arc::clone(&self.registry));
        draft.view.clone_from(&self.view);
        draft.prefs.clone_from(&self.prefs);
        draft.author.clone_from(&self.author);
        draft.system_region.clone_from(&self.system_region);
        draft.editing_lang.clone_from(&self.editing_lang);
        draft.file_name.clone_from(&self.file_name);
        draft.path.clone_from(&self.path);
        draft.sel.clone_from(&self.sel);
        draft.widened.clone_from(&self.widened);
        draft.column_selection.replace_block(self.column_selection.block().cloned());
        draft.header_footer.position.set_section(self.header_footer.position.section());
        draft.last_highlight = self.last_highlight;
        draft.page_hint = self.page_hint;

        std::mem::swap(&mut draft.cache, &mut self.cache);
        let preview = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            edit(&mut draft).ok()?;
            // A preview can move the caret or split its paragraph. Never apply
            // the old byte range to a partial code point in the new paragraph.
            let word = active.and_then(|mut word| {
                let para = draft.doc.para_at(&self.sel.drag.end)?;
                para.text.get(word.range())?;
                word.rev = para.rev;
                Some(word)
            });
            let pages = draft.screen_pages(false, word);
            Some(pages)
        }));
        self.cache = draft.cache;
        match preview {
            Ok(pages) => Some((draft.doc, draft.sel, pages?)),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    pub fn export_layout(&self) -> Arc<DocLayout> {
        self.export_layout_with(false)
    }

    /// Export keeps tracked text visible unless the markup preferences hide it.
    pub fn export_layout_with(&self, markup: bool) -> Arc<DocLayout> {
        self.render_paper(PaperContent::Export { markup })
    }

    /// Printing without markup uses the accepted view of tracked deletions.
    pub fn print_layout(&self, markup: bool) -> Arc<DocLayout> {
        self.render_paper(PaperContent::Print { markup })
    }

    fn render_paper(&self, content: PaperContent) -> Arc<DocLayout> {
        let (markup, omit_deletions) = content.flags();
        match crate::cmd::references::output_fields(&self.doc) {
            Some(prepared) => self.output_layout_of(&prepared, markup, omit_deletions),
            None => self.output_layout_of(&self.doc, markup, omit_deletions),
        }
    }

    pub(crate) fn output_layout_of(&self, doc: &Document, markup: bool, final_text: bool) -> Arc<DocLayout> {
        let mut options = LayoutOptions {
            output_page_refs: true,
            bookmark_error: crate::locale::bookmark_error(),
            comment_balloons: self.prefs.markup.comments && markup,
            hide_marked: self.prefs.markup.hidden_deletions(),
            hide_deleted: final_text,
            view: ViewMode::Print,
            ..Default::default()
        };
        self.resolve_fields(&mut options);
        let mut scratch = LayoutCache::new();
        layout::layout(doc, &mut scratch, &options).into()
    }

    /// Picture insertion respects both the paper column and the usable line
    /// width after cell padding and indents. Window reflow must not resize it.
    pub(crate) fn room_at(&mut self, pos: &Pos) -> f32 {
        let pages =
            if self.view.mode == ViewMode::Print && !self.view.read_mode { self.layout() } else { self.output_layout_of(&self.doc, false, false) };
        let measured = || {
            let caret = pages.caret_on(pos, self.page_hint)?;
            let page = pages.pages.get(caret.page)?;
            // Section breaks belong to their preceding section. Borrow just
            // the next break instead of building and cloning a section list.
            let section = if let (StoryRef::Body, Some(&block)) = (pos.story, pos.path.0.first()) {
                self.doc.body.get(block as usize..)?.iter().find_map(|b| b.as_para()?.section.as_deref()).unwrap_or(&self.doc.last_section)
            } else {
                self.doc.sections().get(page.section)?.1
            };
            let mut limit = section.text_width();
            if pos.story == StoryRef::Body {
                let relative = caret.x - page.body.x;
                for (left, size) in section.column_boxes() {
                    if (left - 0.5..=left + size + 0.5).contains(&relative) {
                        limit = size;
                        break;
                    }
                }
            }
            let mut span = 0.0_f32;
            for hit in layout::hit::page_lines(page, pos.story) {
                if *hit.source.path == pos.path {
                    let width = hit.right - hit.left;
                    if width.is_finite() {
                        span = span.max(width);
                    }
                }
            }
            if span >= 1.0 {
                limit = limit.min(span);
            }
            (limit.is_finite() && limit >= 1.0).then_some(limit)
        };
        measured().unwrap_or_else(|| crate::io::text_width(&self.doc))
    }

    /// A language change applies to future documents and to a pristine blank
    /// window. It must never add undo history or mark a file as edited.
    pub fn set_editing_language(&mut self, tag: Option<&str>) {
        use proof::lang::normalize_tag;
        let language = self.prefs.default_language.as_deref().and_then(normalize_tag).or_else(|| tag.and_then(normalize_tag));
        if language == self.editing_lang {
            return;
        }
        self.editing_lang = language;
        if self.dirty
            || self.path.is_some()
            || self.can_redo()
            || self.can_undo()
            || self.doc.paragraph_count() > 1
            || !self.doc.plain_text(StoryRef::Body).trim().is_empty()
        {
            return;
        }
        let default = self.editing_lang.as_deref().unwrap_or("en-US");
        Arc::make_mut(&mut self.doc.styles).default_chr.lang = Some(default.to_owned());
        let next = self.rev.wrapping_add(1);
        if self.made_rev == self.rev {
            self.made_rev = next;
        }
        self.rev = next;
        self.relayout();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn validate(s: &mut Session) -> Arc<DocLayout> {
        let observed = s.layout();
        s.relayout();
        let fresh = s.layout();
        assert_eq!(fresh.index, observed.index);
        assert_eq!(format!("{:?}", fresh.pages), format!("{:?}", observed.pages));
        fresh
    }

    #[test]
    fn typing_keeps_page_placement_until_line_geometry_changes() {
        let _guard = crate::custom_dict::dict_test_lock();
        let mut editor = Session::new(Document::from_text(&"Invoice total\n".repeat(86)));
        let first = Arc::as_ptr(&editor.layout());
        let insert = |s: &mut Session, text: &str| {
            s.run("text.insert", &json!({"raw":true,"text":text})).unwrap();
        };
        insert(&mut editor, "42 ");
        assert_eq!(first, Arc::as_ptr(&editor.layout()));
        let small = validate(&mut editor);
        insert(&mut editor, &"This caption now wraps. ".repeat(65));
        assert!(!Arc::ptr_eq(&small, &editor.layout()));
        validate(&mut editor);
    }

    #[test]
    fn layout_drops_stale_revision_slot_but_keeps_same_revision_mode() {
        let _guard = crate::custom_dict::dict_test_lock();
        let mut editor = Session::new(Document::new());
        let paper = Arc::downgrade(&editor.page_layout());
        editor.view.mode = ViewMode::Draft;
        let draft = Arc::downgrade(&editor.layout());
        assert!(paper.ptr_eq(&Arc::downgrade(&editor.page_layout())));
        assert!(draft.ptr_eq(&Arc::downgrade(&editor.layout())));
        assert_eq!(editor.view.mode, ViewMode::Draft);
        editor.run("text.insert", &json!({"text":"New revision"})).unwrap();
        editor.layout();
        for retired in [paper, draft] {
            assert!(retired.upgrade().is_none());
        }
    }

    #[test]
    fn refresh_on_changed_proof_options_and_release_on_reset() {
        let mut editor = Session::new(Document::from_text("Mixed 111words"));
        let saved = editor.layout();
        editor.prefs.ignore_numbers = !editor.prefs.ignore_numbers;
        let changed = editor.layout();
        assert!(!Arc::ptr_eq(&saved, &changed));
        editor.relayout();
        assert_eq!(Arc::strong_count(&saved), 1);
        assert_eq!(Arc::strong_count(&changed), 1);
    }
}
