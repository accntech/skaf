use super::*;

pub(super) struct DocsPlanInput {
    pages: Pages,
    current: usize,
    selection: Vec<usize>,
    range: String,
    subset: Subset,
    reverse: bool,
    mode: Mode,
    sizing: SizeMode,
    scale: String,
    per_sheet: usize,
    order: PageOrder,
    border: bool,
    rotate: bool,
    sheets: String,
    binding: Binding,
    sides: BookletSubset,
    orientation: Orientation,
    as_image: bool,
    grayscale: bool,
    dpi: usize,
    match_document: bool,
    fallback_paper: (f64, f64),
}

impl DocsPlanInput {
    pub(super) fn resolve(
        &self,
        metadata: &[PageInfo],
    ) -> std::result::Result<plan::Plan, plan::PlanError> {
        let current = self.current.min(metadata.len().saturating_sub(1));
        let listed: Vec<usize> = self
            .selection
            .iter()
            .copied()
            .filter(|&p| p < metadata.len())
            .collect();
        let selection = match self.pages {
            Pages::All => plan::PageSelection::All,
            Pages::Current => plan::PageSelection::Listed(std::slice::from_ref(&current)),
            Pages::Selection => plan::PageSelection::Listed(&listed),
            Pages::Range => plan::PageSelection::Range(&self.range),
        };
        let layout = match self.mode {
            Mode::Size | Mode::Poster if matches!(self.sizing, SizeMode::Custom(_)) => {
                plan::LayoutInput::CustomScale(&self.scale)
            }
            Mode::Size | Mode::Poster => plan::LayoutInput::Size(self.sizing),
            Mode::Multiple => plan::LayoutInput::Multiple {
                per_sheet: self.per_sheet,
                order: self.order,
                border: self.border,
                auto_rotate: self.rotate,
            },
            Mode::Booklet => plan::LayoutInput::Booklet {
                sheets: &self.sheets,
                binding: self.binding,
                subset: self.sides,
            },
        };
        let paper = if self.match_document
            && let Some(first) = metadata.first()
        {
            let (w, h) = (f64::from(first.width), f64::from(first.height));
            if w.is_finite() && h.is_finite() && w >= 72. && h >= 72. {
                (w.min(h), w.max(h))
            } else {
                self.fallback_paper
            }
        } else {
            self.fallback_paper
        };
        let orientation = if self.mode == Mode::Multiple {
            self.orientation
        } else {
            Orientation::Auto
        };
        plan::plan(
            plan::Request {
                selection,
                subset: self.subset,
                reverse: self.reverse,
                layout,
                paper,
                orientation,
                content: Content::Document,
                as_image: self.as_image,
                grayscale: self.grayscale,
                dpi: self.dpi,
            },
            metadata,
        )
    }
}

impl Setup {
    pub(super) fn docs_plan_input(&self, cx: &App) -> DocsPlanInput {
        let options = &self.options;
        DocsPlanInput {
            pages: self.pages,
            current: self.current,
            selection: self.selection.clone(),
            range: self.fields.range.read(cx).value().to_string(),
            subset: self.subset,
            reverse: self.reverse,
            mode: options.mode,
            sizing: options.sizing,
            scale: self.fields.scale.read(cx).value().to_string(),
            per_sheet: options.per_sheet,
            order: options.order,
            border: options.border,
            rotate: options.rotate,
            sheets: self.fields.sheets.read(cx).value().to_string(),
            binding: options.binding,
            sides: options.sides,
            orientation: options.orientation,
            as_image: options.as_image,
            grayscale: options.grayscale,
            dpi: options.dpi,
            match_document: self.match_document(),
            fallback_paper: self.selected_paper().size,
        }
    }

    pub(super) fn range_seed(&self, previous: Pages, pages: &[PageInfo]) -> String {
        let custom_labels = pages.iter().enumerate().any(|(index, page)| {
            !page.label.is_empty() && page.label.parse::<usize>().ok() != Some(index + 1)
        });
        let position_prefix = custom_labels.then(|| {
            // The parser gives exact labels priority even over `(n)`. Pick an
            // equivalent position spelling with a prefix no label uses.
            let occupied: BTreeSet<_> = pages
                .iter()
                .filter_map(|page| page.label.strip_prefix('('))
                .map(|label| label.len() - label.trim_start_matches(' ').len())
                .collect();
            let spaces = (0..occupied.len())
                .find(|spaces| !occupied.contains(spaces))
                .unwrap_or(occupied.len());
            format!("({:spaces$}", "")
        });
        let number = |page: usize| match &position_prefix {
            Some(prefix) => format!("{prefix}{page})"),
            None => page.to_string(),
        };
        match previous {
            Pages::All => document::range_text(0..pages.len(), number),
            Pages::Current => number(self.current + 1),
            Pages::Selection => document::range_text(self.selection.iter().copied(), number),
            Pages::Range => String::new(),
        }
    }

    pub(super) fn plan_pdf(&self, doc: &Document, cx: &App) -> Result<plan::Plan> {
        ensure!(
            self.source == Source::Pdf(doc.id, doc.edit_generation()),
            "Reopen Print to refresh the document."
        );
        let range;
        let selection = match self.pages {
            Pages::All => plan::PageSelection::All,
            Pages::Current => plan::PageSelection::Listed(std::slice::from_ref(&self.current)),
            Pages::Selection => plan::PageSelection::Listed(&self.selection),
            Pages::Range => {
                range = self.fields.range.read(cx).value();
                plan::PageSelection::Range(&range)
            }
        };
        let options = &self.options;
        let scale;
        let overlap;
        let sheets;
        let layout = match options.mode {
            Mode::Size if matches!(options.sizing, SizeMode::Custom(_)) => {
                scale = self.fields.scale.read(cx).value();
                plan::LayoutInput::CustomScale(&scale)
            }
            Mode::Size => plan::LayoutInput::Size(options.sizing),
            Mode::Poster => {
                scale = self.fields.tile.read(cx).value();
                overlap = self.fields.overlap.read(cx).value();
                plan::LayoutInput::Poster {
                    scale: &scale,
                    overlap: &overlap,
                    cut_marks: options.cuts,
                }
            }
            Mode::Multiple => plan::LayoutInput::Multiple {
                per_sheet: options.per_sheet,
                order: options.order,
                border: options.border,
                auto_rotate: options.rotate,
            },
            Mode::Booklet => {
                sheets = self.fields.sheets.read(cx).value();
                plan::LayoutInput::Booklet {
                    sheets: &sheets,
                    binding: options.binding,
                    subset: options.sides,
                }
            }
        };
        Ok(plan::plan(
            plan::Request {
                selection,
                subset: self.subset,
                reverse: self.reverse,
                layout,
                paper: self.effective_paper(&doc.info.pages),
                orientation: options.orientation,
                content: options.content,
                as_image: options.as_image,
                grayscale: options.grayscale,
                dpi: options.dpi,
            },
            &doc.info.pages,
        )?)
    }

    pub(super) fn plan_docs(&self, pages: &[PageInfo], cx: &App) -> Result<plan::Plan> {
        Ok(self.docs_plan_input(cx).resolve(pages)?)
    }

    pub(super) fn destination_problem(&self) -> Option<&'static str> {
        if self.discovering_printers() || self.printer.is_some() || self.can_save {
            None
        } else if self.printers().is_empty() {
            Some("No printer found. This PDF does not allow saving a print copy.")
        } else {
            Some("Choose a printer to continue.")
        }
    }

    pub(super) fn step_copies(&mut self, delta: i32, w: &mut Window, cx: &mut Context<Editor>) {
        let n = self
            .copies(cx)
            .map_or(1, |n| (n as i32 + delta).clamp(1, 999));
        self.fields.copies.update(cx, |f, cx| {
            f.set_value(n.to_string(), w, cx);
            if f.has_selection_focus(w, cx) {
                f.select_all(w, cx);
            }
        });
        self.set_submission_error(None);
        cx.notify();
    }

    pub(super) fn copies(&self, cx: &App) -> Result<u32> {
        if self.printer.is_none() {
            return Ok(1);
        }
        self.fields
            .copies
            .read(cx)
            .value()
            .parse::<u32>()
            .ok()
            .filter(|v| (1..=999).contains(v))
            .context("Enter 1 to 999 copies.")
    }

    pub(super) fn duplex(&self) -> Duplex {
        if self.options.mode == Mode::Booklet {
            pdf::booklet_duplex(self.options.sides)
        } else if self.printer().is_some_and(|p| p.two_sided != Some(false)) {
            self.options.duplex
        } else {
            Duplex::Off
        }
    }

    pub(super) fn validation(&self, cx: &App) -> Option<String> {
        if let Some(problem) = self.problem() {
            return Some(problem.to_owned());
        }
        if let Some(problem) = self.destination_problem() {
            return Some(problem.into());
        }
        if self.printer().is_some_and(|p| p.two_sided == Some(false))
            && self.duplex() != Duplex::Off
        {
            return Some("Print front and back separately on this single-sided printer.".into());
        }
        self.copies(cx).err().map(|e| e.to_string())
    }

    pub(in crate::dialogs) fn action(&self, cx: &App) -> (&'static str, bool) {
        let label = if self.printer.is_some() || !self.can_save || self.discovering_printers() {
            "Print"
        } else {
            "Save PDF"
        };
        (
            label,
            !self.submitting()
                && !self.nested()
                && !self.discovering_printers()
                && !self.loading_driver()
                && self.current_image().is_some()
                && self.prepared.is_some()
                && self.validation(cx).is_none(),
        )
    }
}
