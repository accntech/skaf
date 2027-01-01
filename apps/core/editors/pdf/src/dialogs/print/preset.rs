use super::*;

impl Setup {
    pub(super) fn select_match_document(&mut self) {
        self.paper_selection =
            PaperSelection::MatchDocument(PrinterPaper::Default(self.paper_index()));
        if !self.sizing_origin.is_explicit() {
            self.options.sizing = SizeMode::Actual;
        }
    }

    pub(super) fn select_paper(&mut self, index: usize) {
        if let Some(paper) = self.papers.get(index) {
            self.paper_selection = PaperSelection::Printer(PrinterPaper::Selected {
                index,
                preferred: paper.clone(),
            });
            self.update_letter_sizing();
        }
    }

    pub(super) fn select_sizing(&mut self, sizing: SizeMode) {
        self.options.sizing = sizing;
        self.sizing_origin = SettingOrigin::Explicit;
    }

    pub(super) fn select_orientation(&mut self, orientation: Orientation) {
        self.options.orientation = orientation;
        self.orientation_origin = SettingOrigin::Explicit;
    }

    pub(super) fn printer_preset(
        &self,
        layout: Layout,
        previous: Option<&Preset>,
        copies: u32,
        cx: &App,
    ) -> Preset {
        let mut preset = self.options.preset(layout, &self.selected_paper().label);
        preset.job = (!matches!(self.source, Source::Autofill(..))).then(|| DocumentJob {
            source: self.source,
            copies,
            pages: self.pages,
            range: self.fields.range.read(cx).value().to_string(),
            sheets: self.fields.sheets.read(cx).value().to_string(),
            subset: self.subset,
        });
        if matches!(layout, Layout::Poster { .. }) {
            // Keep the validated text instead of converting points back to millimeters.
            preset.tile = self.fields.tile.read(cx).value().trim().into();
            preset.overlap_mm = self.fields.overlap.read(cx).value().trim().into();
        }
        preset.reverse = self.reverse;
        preset.more = self.more;
        preset.driver = self
            .driver_choices()
            .iter()
            .filter_map(DriverChoice::setting)
            .collect();
        if self.letter_document || self.match_document() {
            preset.letter_sizing = self.sizing_origin.is_explicit();
            preset.letter_orientation = self.orientation_origin.is_explicit();
            // A document's automatic choices should not become defaults for other page sizes.
            let fallback = Preset::default();
            let previous = previous.unwrap_or(&fallback);
            if matches!(
                self.paper_selection,
                PaperSelection::Printer(PrinterPaper::Selected { .. })
            ) {
                preset.letter_paper = Some(self.selected_paper().clone());
            } else {
                preset.paper.clone_from(&previous.paper);
            }
            if !self.sizing_origin.is_explicit() {
                preset.sizing.clone_from(&previous.sizing);
                preset.scale = previous.scale;
            }
            if !self.orientation_origin.is_explicit() {
                preset.orientation.clone_from(&previous.orientation);
            }
        }
        preset
    }

    pub(super) fn update_letter_sizing(&mut self) {
        if self.match_document() {
            if !self.sizing_origin.is_explicit() {
                self.options.sizing = SizeMode::Actual;
            }
            return;
        }
        if self.letter_document && !self.sizing_origin.is_explicit() {
            self.options.sizing = if is_letter(self.selected_paper().size) {
                SizeMode::Actual
            } else {
                SizeMode::Fit
            };
        }
    }

    pub(super) fn update_papers(
        &mut self,
        reported: Vec<pdf::spool::Paper>,
        default: Option<pdf::spool::Paper>,
        saved: Option<&str>,
    ) -> bool {
        let previous = (self.selected_paper().size, self.options.sizing);
        let preferred = self.paper_selection.printer_paper().preferred().cloned();
        let (papers, index) = paper_choices(
            reported,
            default,
            preferred.as_ref(),
            saved,
            self.letter_document,
        );
        self.paper_selection
            .update_printer_paper(PrinterPaper::resolved(index, &papers[index], preferred));
        self.papers = papers;
        self.update_letter_sizing();
        previous != (self.selected_paper().size, self.options.sizing)
    }

    pub(super) fn restore_preset(
        &mut self,
        preset: &Preset,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.options = Options::from_preset(Some(preset), self.letter_document);
        if self.is_docs() {
            if self.options.mode == Mode::Poster {
                self.options.mode = Mode::Size;
            }
            if self.match_document() && !self.sizing_origin.is_explicit() {
                self.options.sizing = SizeMode::Actual;
            }
            if self.options.mode == Mode::Size {
                self.options.orientation = Orientation::Auto;
            }
        }
        if self.letter_document {
            let index = self.paper_index();
            self.paper_selection
                .update_printer_paper(PrinterPaper::resolved(
                    index,
                    &self.papers[index],
                    preset.letter_paper.clone(),
                ));
            self.sizing_origin = SettingOrigin::from_explicit(preset.letter_sizing);
            self.orientation_origin = SettingOrigin::from_explicit(preset.letter_orientation);
        }
        self.reverse = preset.reverse;
        self.more = preset.more;
        self.fields
            .scale
            .update(cx, |i, cx| i.set_value(preset.scale.to_string(), w, cx));
        self.fields
            .tile
            .update(cx, |i, cx| i.set_value(preset.tile.clone(), w, cx));
        self.fields
            .overlap
            .update(cx, |i, cx| i.set_value(preset.overlap_mm.clone(), w, cx));
        if let Some(job) = preset.job.as_ref().filter(|j| j.source == self.source) {
            self.pages = match job.pages {
                Pages::Selection if self.selection.is_empty() => Pages::All,
                pages => pages,
            };
            self.subset = job.subset;
            self.fields
                .copies
                .update(cx, |i, cx| i.set_value(job.copies.to_string(), w, cx));
            if self.pages == Pages::Range {
                self.fields
                    .range
                    .update(cx, |i, cx| i.set_value(job.range.clone(), w, cx));
            }
            if self.options.mode == Mode::Booklet {
                self.fields
                    .sheets
                    .update(cx, |i, cx| i.set_value(job.sheets.clone(), w, cx));
            }
        }
    }
}
