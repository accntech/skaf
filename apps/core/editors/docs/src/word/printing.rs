//! Capture print settings from the same revision as the Word document snapshot.
use super::*;
use desktop_shell::print::is_letter;
use skaf_docs::print::{PrintSource, selected_pages};

/// The window supplies its own page metadata for the shared print planner.
pub struct PrintRequest<Page> {
    pub revision: u64,
    pub snapshot: PrintSource,
    pub pages: Vec<Page>,
    pub current: usize,
    pub selection: Vec<usize>,
    pub range: Option<String>,
    pub letter: bool,
    pub autofill_records: Option<usize>,
}

impl WordTab {
    fn print_request<Page>(
        &mut self,
        autofill: Option<(WordDocument, usize)>,
        page_info: impl Fn(usize, f32, f32) -> Page,
    ) -> PrintRequest<Page> {
        let layout = self.session.layout();
        let revision = self.session.rev();
        let letter = !layout.pages.is_empty()
            && layout
                .pages
                .iter()
                .all(|page| is_letter((f64::from(page.w), f64::from(page.h))));
        // A merged document has its own pagination. Its preview determines its pages.
        if let Some((document, records)) = autofill {
            return PrintRequest {
                revision,
                snapshot: PrintSource::from_document(&self.session, document),
                pages: Vec::new(),
                current: 0,
                selection: Vec::new(),
                range: None,
                letter,
                autofill_records: Some(records),
            };
        }
        PrintRequest {
            revision,
            snapshot: PrintSource::capture(&self.session),
            pages: layout
                .pages
                .iter()
                .enumerate()
                .map(|(i, page)| page_info(i, page.w, page.h))
                .collect(),
            current: self
                .viewport
                .view
                .page
                .min(layout.pages.len().saturating_sub(1)),
            selection: selected_pages(&self.session, &layout),
            range: self.print_range.clone(),
            letter,
            autofill_records: None,
        }
    }
}

pub trait WordPrintingExt: crate::Host {
    fn print_request<Page>(
        &mut self,
        id: WordId,
        autofill: Option<(WordDocument, usize)>,
        page_info: impl Fn(usize, f32, f32) -> Page,
    ) -> Option<PrintRequest<Page>> {
        if self.active_word() != Some(id) {
            return None;
        }
        Some(
            self.words_mut()
                .tabs
                .get_mut(&id)?
                .print_request(autofill, page_info),
        )
    }

    /// Preview, page-range changes and submission all refer to the captured revision.
    fn print_tab(&self, id: WordId, revision: u64) -> Result<&WordTab> {
        let tab = self
            .words()
            .get(id)
            .filter(|_| self.active_word() == Some(id))
            .context("The source document was closed.")?;
        ensure!(
            tab.session.rev() == revision,
            "Reopen Print to refresh the document."
        );
        Ok(tab)
    }

    fn remember_print_range(&mut self, id: WordId, revision: u64, range: &str) {
        if let Ok(tab) = self.print_tab(id, revision)
            && tab.print_range.as_deref() != Some(range)
            && let Some(tab) = self.words_mut().tabs.get_mut(&id)
        {
            tab.print_range = Some(range.to_owned());
        }
    }

    fn remember_print_markup(&mut self, choice: Option<(WordId, bool)>) {
        if let Some((id, markup)) = choice
            && let Some(tab) = self.words_mut().tabs.get_mut(&id)
        {
            tab.session.prefs.print_markup = markup;
        }
    }
}

impl<T: crate::Host> WordPrintingExt for T {}
