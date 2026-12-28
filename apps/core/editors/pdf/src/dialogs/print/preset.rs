use super::*;

impl Options {
    pub(super) fn from_preset(preset: Option<&Preset>, letter_document: bool) -> Self {
        let mut options = Self {
            per_sheet: 2,
            rotate: true,
            dpi: 300,
            collate: true,
            ..Default::default()
        };
        if let Some(p) = preset {
            options.orientation = match p.orientation.as_str() {
                "portrait" => Orientation::Portrait,
                "landscape" => Orientation::Landscape,
                _ => Orientation::Auto,
            };
            options.grayscale = p.grayscale;
            options.collate = p.collate;
            options.duplex = pdf::names::parse_duplex(&p.duplex)
                .flatten()
                .unwrap_or_default();
            options.content = pdf::names::parse_content(&p.content).unwrap_or_default();
            options.sizing = pdf::names::parse_size_mode(&p.sizing, p.scale).unwrap_or_default();
            options.mode = p.mode;
            if matches!(p.per_sheet, 2 | 4 | 6 | 9 | 16) {
                options.per_sheet = p.per_sheet;
            }
            options.order = match p.order.as_str() {
                "horizontal-reversed" => PageOrder::HorizontalReversed,
                "vertical" => PageOrder::Vertical,
                "vertical-reversed" => PageOrder::VerticalReversed,
                _ => PageOrder::Horizontal,
            };
            options.border = p.border;
            options.rotate = p.rotate;
            options.cuts = p.cuts;
            options.binding = pdf::names::parse_binding(&p.binding).unwrap_or_default();
            options.sides = match p.sides.as_str() {
                "front" => BookletSubset::FrontOnly,
                "back" => BookletSubset::BackOnly,
                _ => BookletSubset::BothSides,
            };
            options.as_image = p.as_image;
            if matches!(p.dpi, 150 | 300 | 600) {
                options.dpi = p.dpi;
            }
        }
        if letter_document && !preset.is_some_and(|p| p.letter_orientation) {
            options.orientation = Orientation::Auto;
        }
        if letter_document && !preset.is_some_and(|p| p.letter_sizing) {
            options.sizing = SizeMode::Actual;
        }
        options
    }

    pub(super) fn preset(&self, layout: Layout, paper: &str) -> Preset {
        let sizing = match layout {
            Layout::Size(mode) => mode,
            _ => self.sizing,
        };
        Preset {
            paper: paper.into(),
            orientation: match self.orientation {
                Orientation::Auto => "auto",
                Orientation::Portrait => "portrait",
                Orientation::Landscape => "landscape",
            }
            .into(),
            grayscale: self.grayscale,
            collate: self.collate,
            duplex: pdf::names::duplex(Some(self.duplex)).into(),
            content: pdf::names::content(self.content).into(),
            sizing: pdf::names::size_mode(sizing).into(),
            scale: if let SizeMode::Custom(scale) = sizing {
                scale
            } else {
                100.
            },
            mode: self.mode,
            per_sheet: self.per_sheet,
            order: match self.order {
                PageOrder::HorizontalReversed => "horizontal-reversed",
                PageOrder::Vertical => "vertical",
                PageOrder::VerticalReversed => "vertical-reversed",
                _ => "horizontal",
            }
            .into(),
            border: self.border,
            rotate: self.rotate,
            binding: pdf::names::binding(self.binding).into(),
            sides: match self.sides {
                BookletSubset::FrontOnly => "front",
                BookletSubset::BackOnly => "back",
                BookletSubset::BothSides => "both",
            }
            .into(),
            tile: "100".into(),
            overlap_mm: "5".into(),
            cuts: self.cuts,
            as_image: self.as_image,
            dpi: self.dpi,
            reverse: false,
            more: false,
            driver: Vec::new(),
            letter_paper: None,
            letter_sizing: false,
            letter_orientation: false,
            job: None,
        }
    }
}

impl From<pdf::spool::Paper> for PaperChoice {
    fn from((label, size): pdf::spool::Paper) -> Self {
        let label = if label.trim().is_empty() {
            format!("{:.1} × {:.1} mm", size.0 * 25.4 / 72., size.1 * 25.4 / 72.)
        } else {
            label
        };
        Self { label, size }
    }
}

pub(super) fn is_letter(size: (f64, f64)) -> bool {
    pdf::matching_paper(size).is_some_and(|index| pdf::cups_media(index) == Some("Letter"))
}

fn same_paper_size((aw, ah): (f64, f64), (bw, bh): (f64, f64)) -> bool {
    ((aw - bw).abs() <= 1. && (ah - bh).abs() <= 1.)
        || ((aw - bh).abs() <= 1. && (ah - bw).abs() <= 1.)
}

pub(super) fn paper_choices(
    reported: Vec<pdf::spool::Paper>,
    default: Option<pdf::spool::Paper>,
    explicit: Option<&PaperChoice>,
    saved: Option<&str>,
    letter_document: bool,
) -> (Vec<PaperChoice>, usize) {
    let mut papers: Vec<PaperChoice> = reported.into_iter().map(PaperChoice::from).collect();
    let find_paper = |papers: &[PaperChoice], choice: &PaperChoice| {
        papers
            .iter()
            .position(|paper| {
                paper.label == choice.label && same_paper_size(paper.size, choice.size)
            })
            .or_else(|| {
                papers
                    .iter()
                    .position(|paper| same_paper_size(paper.size, choice.size))
            })
    };
    let default_choice = default.map(PaperChoice::from);
    let no_reported_papers = papers.is_empty();
    if no_reported_papers {
        papers.extend(PAPERS.iter().map(|&(label, size)| PaperChoice {
            label: label.into(),
            size,
        }));
    } else {
        papers.sort_by_key(|paper| paper_order_key(paper, default_choice.as_ref()));
    }
    let add_if_missing = |papers: &mut Vec<PaperChoice>, choice: PaperChoice| {
        find_paper(papers, &choice).unwrap_or_else(|| {
            let index = papers.len();
            papers.push(choice);
            index
        })
    };
    let default = default_choice.map(|paper| add_if_missing(&mut papers, paper));
    let explicit = explicit.and_then(|paper| {
        if no_reported_papers {
            Some(add_if_missing(&mut papers, paper.clone()))
        } else {
            find_paper(&papers, paper)
        }
    });
    let letter = letter_document
        .then(|| papers.iter().position(|paper| is_letter(paper.size)))
        .flatten();
    let saved = saved.and_then(|label| {
        papers
            .iter()
            .position(|paper| paper.label == label)
            .or_else(|| {
                papers.iter().position(|paper| {
                    pdf::spool::format_ppd_label(label, paper.size) == paper.label
                })
            })
            .or_else(|| {
                let &(_, size) = PAPERS.iter().find(|&&(name, _)| name == label)?;
                papers
                    .iter()
                    .position(|paper| same_paper_size(paper.size, size))
            })
    });
    (
        papers,
        explicit.or(letter).or(saved).or(default).unwrap_or(0),
    )
}

fn paper_order_key(
    paper: &PaperChoice,
    default: Option<&PaperChoice>,
) -> (u8, usize, u32, u32, bool) {
    if default.is_some_and(|choice| {
        paper.label == choice.label && same_paper_size(paper.size, choice.size)
    }) {
        return (0, 0, 0, 0, false);
    }
    const COMMON: &[&str] = &[
        "US Letter",
        "Letter",
        "A4",
        "US Legal",
        "Legal",
        "Folio",
        "Long Bond",
        "F4",
        "A3",
        "A5",
        "A6",
        "Tabloid",
        "Ledger",
        "Executive",
        "Statement",
        "B4",
        "ISO B4",
        "JIS B4",
        "B5",
        "ISO B5",
        "JIS B5",
        "B6",
        "ISO B6",
        "JIS B6",
        "Postcard",
        "Double Postcard",
    ];
    let label = paper.label.trim();
    let (base, is_variant) = match label.strip_suffix(" (Borderless)") {
        Some(base) => (base, true),
        None => (label, false),
    };
    let head = base.split(" (").next().unwrap_or(base);
    if let Some(rank) = COMMON
        .iter()
        .position(|&name| name.eq_ignore_ascii_case(head))
    {
        return (1, rank, 0, 0, is_variant);
    }
    if base.starts_with("Envelope") || base.contains("Envelope") {
        return (4, 0, 0, 0, false);
    }
    let dims = (
        (paper.size.0.min(paper.size.1) * 10.).round().max(0.) as u32,
        (paper.size.0.max(paper.size.1) * 10.).round().max(0.) as u32,
    );
    if base.ends_with(" in") && base.contains('×') {
        return (3, 0, dims.0, dims.1, is_variant);
    }
    if base.ends_with(" mm") && base.contains('×') {
        return (5, 0, dims.0, dims.1, is_variant);
    }
    (2, 0, 0, 0, false)
}

impl Setup {
    pub(super) fn select_match_document(&mut self) {
        self.match_document = true;
        self.explicit_paper = None;
        if !self.explicit_sizing {
            self.options.sizing = SizeMode::Actual;
        }
    }

    pub(super) fn select_paper(&mut self, index: usize) {
        if let Some(paper) = self.papers.get(index) {
            self.match_document = false;
            self.options.paper = index;
            self.explicit_paper = Some(paper.clone());
            self.update_letter_sizing();
        }
    }

    pub(super) fn select_sizing(&mut self, sizing: SizeMode) {
        self.options.sizing = sizing;
        self.explicit_sizing = true;
    }

    pub(super) fn select_orientation(&mut self, orientation: Orientation) {
        self.options.orientation = orientation;
        self.explicit_orientation = true;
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
            .driver
            .iter()
            .filter_map(DriverChoice::setting)
            .collect();
        if self.letter_document || self.match_document {
            preset.letter_sizing = self.explicit_sizing;
            preset.letter_orientation = self.explicit_orientation;
            // A document's automatic choices should not become defaults for other page sizes.
            let fallback = Preset::default();
            let previous = previous.unwrap_or(&fallback);
            if self.match_document
                || self
                    .explicit_paper
                    .as_ref()
                    .is_none_or(|paper| !same_paper_size(paper.size, self.selected_paper().size))
            {
                preset.paper.clone_from(&previous.paper);
            } else {
                preset.letter_paper = Some(self.selected_paper().clone());
            }
            if !self.explicit_sizing {
                preset.sizing.clone_from(&previous.sizing);
                preset.scale = previous.scale;
            }
            if !self.explicit_orientation {
                preset.orientation.clone_from(&previous.orientation);
            }
        }
        preset
    }

    pub(super) fn update_letter_sizing(&mut self) {
        if self.match_document {
            if !self.explicit_sizing {
                self.options.sizing = SizeMode::Actual;
            }
            return;
        }
        if self.letter_document && !self.explicit_sizing {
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
        (self.papers, self.options.paper) = paper_choices(
            reported,
            default,
            self.explicit_paper.as_ref(),
            saved,
            self.letter_document,
        );
        self.update_letter_sizing();
        previous != (self.selected_paper().size, self.options.sizing)
    }

    pub(super) fn restore_preset(
        &mut self,
        preset: &Preset,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        let paper = self.options.paper;
        self.options = Options::from_preset(Some(preset), self.letter_document);
        self.options.paper = paper;
        if self.is_docs() {
            if self.options.mode == Mode::Poster {
                self.options.mode = Mode::Size;
            }
            if self.match_document && !self.explicit_sizing {
                self.options.sizing = SizeMode::Actual;
            }
            if self.options.mode == Mode::Size {
                self.options.orientation = Orientation::Auto;
            }
        }
        if self.letter_document {
            self.explicit_paper.clone_from(&preset.letter_paper);
            self.explicit_sizing = preset.letter_sizing;
            self.explicit_orientation = preset.letter_orientation;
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
