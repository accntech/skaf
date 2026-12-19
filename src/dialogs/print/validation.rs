use super::*;

impl Setup {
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
            let spaces = (0..).find(|spaces| !occupied.contains(spaces)).unwrap();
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

    pub(super) fn plan(&self, doc: &Document, cx: &App) -> Result<plan::Plan> {
        ensure!(
            self.source == (doc.id, doc.edit_generation()),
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
                paper: self.selected_paper().size,
                orientation: options.orientation,
                content: options.content,
                as_image: options.as_image,
                grayscale: options.grayscale,
                dpi: options.dpi,
            },
            &doc.info.pages,
        )?)
    }

    pub(super) fn destination_problem(&self) -> Option<&'static str> {
        if self.discovering.is_some() || self.printer.is_some() || self.can_save {
            None
        } else if self.printers.is_empty() {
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
        self.submission_error = None;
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
        if let Some(problem) = &self.problem {
            return Some(problem.clone());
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
        let label = if self.printer.is_some() || !self.can_save || self.discovering.is_some() {
            "Print"
        } else {
            "Save PDF"
        };
        (
            label,
            !self.submitting
                && !self.nested()
                && self.discovering.is_none()
                && self.driver_lookup.is_none()
                && self.image.is_some()
                && self.prepared.is_some()
                && self.validation(cx).is_none(),
        )
    }
}
