use super::split_plan::{BYTES_PER_MIB, Bookmarks, Rule, parse_size};
use super::*;
use gpui_component::{
    IndexPath, Sizable as _,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};
use skaf_pdf_engine::{SplitBy, split_ranges};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SplitMode {
    Count,
    Size,
    Bookmarks,
    Dividers,
}

impl SplitMode {
    const ALL: [Self; 4] = [Self::Count, Self::Size, Self::Bookmarks, Self::Dividers];
}

impl SelectItem for SplitMode {
    type Value = Self;

    fn value(&self) -> &Self {
        self
    }

    fn title(&self) -> SharedString {
        match self {
            Self::Count => "Number of pages",
            Self::Size => "File size",
            Self::Bookmarks => "Top-level bookmarks",
            Self::Dividers => "Page dividers",
        }
        .into()
    }
}

impl SplitPlan {
    pub(super) fn source_list(&self, colors: Colors) -> Option<Div> {
        (!self.sources.is_empty()).then(|| {
            col().gap(px(3.)).children(
                std::iter::once(self.source.clone())
                    .chain(self.sources.iter().map(|path| document::name(path)))
                    .map(|name| div().text_color(colors.muted).truncate().child(name)),
            )
        })
    }
}

pub(crate) struct SplitSetup {
    document: (DocId, u64),
    source: String,
    path: Option<PathBuf>,
    pages: usize,
    encrypted: bool,
    rule_select: Entity<SelectState<SearchableVec<SplitMode>>>,
    count: Entity<InputState>,
    size: Entity<InputState>,
    ranges: Entity<InputState>,
    bookmarks: Bookmarks,
    folder: Option<PathBuf>,
    name: SharedString,
    sources: Vec<PathBuf>,
    sources_picker: SourcesPicker,
}

enum SourcesPicker {
    Idle,
    Choosing(Rc<()>),
}

impl SourcesPicker {
    fn begin(&mut self) -> Option<Rc<()>> {
        if !matches!(self, Self::Idle) {
            return None;
        }
        let request = Rc::new(());
        *self = Self::Choosing(request.clone());
        Some(request)
    }

    fn finish(&mut self, request: &Rc<()>) -> bool {
        if !matches!(self, Self::Choosing(active) if Rc::ptr_eq(active, request)) {
            return false;
        }
        *self = Self::Idle;
        true
    }
}

impl SplitSetup {
    pub(super) fn set_output(&mut self, folder: Option<PathBuf>, name: SharedString) {
        self.folder = folder;
        self.name = name;
    }

    pub(crate) fn matches(&self, doc: &Document) -> bool {
        self.document == (doc.id, doc.edit_generation())
    }

    pub(crate) fn input_focused(&self, w: &Window, cx: &App) -> bool {
        [&self.count, &self.size, &self.ranges]
            .iter()
            .any(|input| input.focus_handle(cx).is_focused(w))
    }

    fn cuts(&self, cx: &App) -> Result<Vec<usize>> {
        let ranges = self.ranges.read(cx).value();
        if ranges.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(custom_ranges(&ranges, self.pages)?
            .into_iter()
            .skip(1)
            .map(|(first, _)| first - 1)
            .collect())
    }

    fn mode(&self, cx: &App) -> SplitMode {
        self.rule_select
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(SplitMode::Count)
    }

    fn plan(&self, cx: &App) -> Result<SplitPlan> {
        let rule = match self.mode(cx) {
            SplitMode::Count => Rule::Count(parse_count(&self.count.read(cx).value(), self.pages)?),
            SplitMode::Size => Rule::Size(parse_size(&self.size.read(cx).value())?),
            SplitMode::Bookmarks => Rule::Bookmarks(self.bookmarks.clone()),
            SplitMode::Dividers => Rule::Dividers(self.cuts(cx)?),
        };
        Ok(SplitPlan {
            source: self.source.clone(),
            rule,
            sources: if self.mode(cx) == SplitMode::Dividers {
                vec![]
            } else {
                self.sources.clone()
            },
        })
    }
}

fn range_text(pages: usize, cuts: Vec<usize>) -> String {
    if cuts.is_empty() {
        return String::new();
    }
    split_ranges(pages, &SplitBy::Before(cuts))
        .into_iter()
        .map(|range| {
            let start = range.start + 1;
            if start == range.end {
                start.to_string()
            } else {
                format!("{start}-{}", range.end)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn setup_input(
    value: &'static str,
    digits_only: bool,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        let input = InputState::new(w, cx).default_value(value);
        if digits_only {
            input.validate(|text, _| crate::ui::digits_only(text))
        } else {
            input
        }
    });
    cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify())
        .detach();
    input
}

impl Editor {
    pub(crate) fn open_split(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if self.split_setup().is_some() {
            return Ok(());
        }
        let doc = self.doc().context("Open a PDF first.")?;
        let pages = doc.info.pages.len();
        if pages < 2 {
            self.message("Open a document with at least two pages to split.", cx);
            return Ok(());
        }
        let document = (doc.id, doc.edit_generation());
        let source = doc.name.clone();
        let path = doc.path.as_deref().map(PathBuf::from);
        let folder = path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf);
        let bookmarks = self.workspace.primary.session.bookmark_splits(doc.id);
        let encrypted = doc.info.encrypted;

        self.exit_markup();
        self.organizer.dismiss();
        self.tool = Tool::Select;
        self.leave_focus_mode();
        self.grid_scroll.set_offset(Point::default());
        self.page_reorder = canvas::PageReorder::Idle;
        let rule_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(SplitMode::ALL.to_vec()),
                Some(IndexPath::new(0)),
                w,
                cx,
            )
        });
        cx.subscribe(
            &rule_select,
            |_, _, _: &SelectEvent<SearchableVec<SplitMode>>, cx| cx.notify(),
        )
        .detach();
        self.canvas_mode = CanvasMode::Splitting(Box::new(SplitSetup {
            document,
            source,
            path,
            pages,
            encrypted,
            rule_select,
            count: setup_input("1", true, w, cx),
            size: setup_input("10", false, w, cx),
            ranges: setup_input("", false, w, cx),
            bookmarks,
            folder,
            name: "{name} {first}–{last}".into(),
            sources: Vec::new(),
            sources_picker: SourcesPicker::Idle,
        }));
        Ok(())
    }

    pub(crate) fn split_controls(&self, cx: &Context<Self>) -> Div {
        let Some(setup) = self.split_setup() else {
            return div();
        };
        let c = self.colors();
        let selected = setup.mode(cx);
        let manual = selected == SplitMode::Dividers;
        let mode = div()
            .id("split-rule-frame")
            .debug_selector(|| "split-rule".into())
            .w_full()
            .h(px(32.))
            .child(
                Select::new(&setup.rule_select)
                    .small()
                    .id("split-rule")
                    .accessibility_label("Split by")
                    .w_full()
                    .h(px(32.))
                    .text_size(px(13.)),
            );
        let ranges = setup
            .plan(cx)
            .and_then(|plan| plan.preview("{part}", setup.pages));
        let (status, invalid) = match ranges {
            Ok(ranges) if ranges.is_empty() => (
                "Ranges are calculated when splitting. A page over the limit stays whole.".into(),
                false,
            ),
            Ok(ranges) => (
                format!("{0} files · {1} pages", ranges.len(), setup.pages),
                false,
            ),
            Err(_) if manual && setup.ranges.read(cx).value().trim().is_empty() => (
                "Select the dividers where a new file should start.".into(),
                true,
            ),
            Err(error) => (error.to_string(), true),
        };

        let rule = col()
            .gap(px(8.))
            .child(mode)
            .when(selected == SplitMode::Count, |s| {
                let label = "Pages per file";
                let input = ::ui::NumberControl::new(&setup.count, label, "")
                    .range(1., setup.pages.saturating_sub(1) as f64, 1.)
                    .fallback(1.)
                    .height(px(32.))
                    .digits_only()
                    .build();
                s.child(labeled_input(label, c, input))
            })
            .when(selected == SplitMode::Size, |s| {
                let label = "File size";
                let input = ::ui::NumberControl::new(&setup.size, label, "MiB")
                    .range(0.5 / BYTES_PER_MIB, usize::MAX as f64 / BYTES_PER_MIB, 1.)
                    .fallback(10.)
                    .height(px(32.))
                    .build();
                s.child(labeled_input(label, c, input))
            })
            .when(manual, |s| {
                s.child(input_field("Page ranges", &setup.ranges, c))
            });
        let batch_options = col()
            .gap(px(4.))
            .child(output_button(
                "split-add-files",
                if setup.sources.is_empty() {
                    "Add PDFs…".into()
                } else {
                    format!("Add PDFs ({})…", setup.sources.len() + 1)
                },
                "files",
                c,
                cx,
                |this, w, cx| this.pick_split_sources(w, cx),
            ))
            .when(!setup.sources.is_empty(), |s| {
                s.child(output_button(
                    "split-clear-files",
                    "Clear additional files",
                    "x",
                    c,
                    cx,
                    |this, _, cx| {
                        if let Some(setup) = this.split_setup_mut() {
                            setup.sources.clear();
                        }
                        cx.notify();
                    },
                ))
            })
            .child(output_button(
                "split-output-options",
                "Output options…",
                "settings-2",
                c,
                cx,
                |this, w, cx| this.show_split_options(true, false, w, cx),
            ));

        col()
            .w(px(super::extract::RAIL_WIDTH))
            .flex_none()
            .min_h_0()
            .border_r_1()
            .border_color(c.line)
            .bg(c.bg)
            .child(
                row()
                    .flex_none()
                    .h(px(42.))
                    .px(px(7.))
                    .gap(px(4.))
                    .child(crate::ui::btn(
                        "close-split",
                        "chevron-left",
                        "Back to Organize pages",
                        Command::Dismiss,
                        cx,
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Split PDF"),
                    ),
            )
            .child(::ui::smooth_scroll(
                col()
                    .id("split-panel")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(9.))
                    .pb(px(12.))
                    .gap(px(crate::ui::SECTION_GAP))
                    .child(self.pdf_group("split-method", "Split by", rule, cx))
                    .when(!manual, |s| {
                        s.child(self.pdf_group(
                            "split-setup",
                            "Files and output",
                            batch_options,
                            cx,
                        ))
                    }),
            ))
            .child(
                col()
                    .flex_none()
                    .px(px(15.))
                    .py(px(10.))
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(if invalid && !manual {
                                c.danger
                            } else {
                                c.muted
                            })
                            .child(status),
                    )
                    .child(
                        ::ui::action_button(
                            "split-continue",
                            if manual { "Continue" } else { "Split" },
                            cx.listener(move |this, _, w, cx| {
                                this.show_split_options(false, !manual, w, cx)
                            }),
                        )
                        .enabled(!invalid && matches!(setup.sources_picker, SourcesPicker::Idle))
                        .w_full()
                        .h(px(32.))
                        .px(px(12.))
                        .primary()
                        .child(if manual { "Continue" } else { "Split" }),
                    ),
            )
    }

    pub(crate) fn split_marks(&self, cx: &App) -> (bool, BTreeSet<usize>) {
        let Some(setup) = self.split_setup() else {
            return (false, BTreeSet::new());
        };
        let marks = setup
            .plan(cx)
            .ok()
            .and_then(|plan| plan.rule.known())
            .map(|rule| split_ranges(setup.pages, &rule))
            .into_iter()
            .flatten()
            .skip(1)
            .map(|range| range.start)
            .collect();
        (setup.mode(cx) == SplitMode::Dividers, marks)
    }

    pub(crate) fn toggle_split_mark(
        &mut self,
        after: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = self.split_setup() else {
            return;
        };
        if setup.mode(cx) != SplitMode::Dividers || after == 0 || after >= setup.pages {
            return;
        }
        let mut cuts = setup.cuts(cx).unwrap_or_default();
        match cuts.binary_search(&after) {
            Ok(index) => {
                cuts.remove(index);
            }
            Err(index) => cuts.insert(index, after),
        }
        let ranges = range_text(setup.pages, cuts);
        setup
            .ranges
            .update(cx, |input, cx| input.set_value(ranges, w, cx));
        cx.notify();
    }

    pub(super) fn show_split_options(
        &mut self,
        options_only: bool,
        direct: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let setup = self.split_setup().context("Open Split PDF again.")?;
            let plan = setup.plan(cx)?;
            let folder = setup.folder.clone();
            let start = direct && folder.is_some() && !setup.encrypted;
            let form = OutputForm {
                route: OutputRoute::Split {
                    plan,
                    intent: if options_only { SplitIntent::Configure } else { SplitIntent::Write },
                },
                document: Some(setup.document),
                page_count: setup.pages,
                encrypted: setup.encrypted,
                name: output_input(setup.name.clone(), w, cx),
                state: Rc::new(RefCell::new(OutputSession {
                    folder,
                    ..Default::default()
                })),
            };
            let start = start && form.plan(cx, false).is_ok();
            self.show(Form::Output(form.clone()), w, cx);
            if start {
                self.accept_output(form, w, cx)?;
            }
            Ok::<_, anyhow::Error>(())
        })();
        if let Err(error) = result {
            self.error(error, w, cx);
        }
    }

    fn pick_split_sources(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.split_setup_mut() else {
            return;
        };
        let Some(request) = setup.sources_picker.begin() else {
            return;
        };
        let document = setup.document;
        let answer = crate::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Add PDFs to split".into()),
            },
            Some(crate::file_picker::FileTypes::Pdfs),
        );
        cx.spawn_in(w, async move |editor, cx| {
            let result = answer.await;
            _ = cx.update(|w, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(setup) = editor.split_setup_mut() else {
                        return;
                    };
                    if setup.document != document || !setup.sources_picker.finish(&request) {
                        return;
                    }
                    match result {
                        Ok(Some(paths)) => {
                            for path in paths {
                                if setup.path.as_ref() != Some(&path)
                                    && !setup.sources.contains(&path)
                                {
                                    setup.sources.push(path);
                                }
                            }
                        }
                        Err(error) => editor.error(error, w, cx),
                        Ok(None) => {}
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
