use super::split_plan::{Bookmarks, Rule, parse_size};
use super::*;
use gpui_component::{
    IndexPath,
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
            col()
                .gap(px(3.))
                .child(div().font_weight(FontWeight::MEDIUM).child("PDFs to split"))
                .children(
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
    picking: bool,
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
            input.validate(|text, _| ui::digits_only(text))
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
        if self.split_setup.is_some() {
            return Ok(());
        }
        let doc = self.doc().context("Open a PDF first.")?;
        let pages = doc.info.pages.len();
        ensure!(
            pages > 1,
            "Open a document with at least two pages to split."
        );
        let document = (doc.id, doc.edit_generation());
        let source = doc.name.clone();
        let path = doc.path.as_deref().map(PathBuf::from);
        let folder = path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf);
        let bookmarks = self.session.bookmark_splits(doc.id);
        let encrypted = doc.info.encrypted;

        self.exit_markup();
        self.organizer.dismiss();
        self.tool = Tool::Select;
        self.grid = true;
        self.grid_scroll.set_offset(Point::default());
        self.dragging_page = None;
        self.grid_reorder = None;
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
        self.split_setup = Some(SplitSetup {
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
            picking: false,
        });
        Ok(())
    }

    pub(crate) fn split_controls(&self, cx: &Context<Self>) -> Div {
        let setup = self.split_setup.as_ref().unwrap();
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
                    .id("split-rule")
                    .accessibility_label("Split by")
                    .w_full()
                    .h(px(32.))
                    .px(px(12.)),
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

        let actions = col()
            .gap(px(8.))
            .when(!manual, |s| {
                s.child(output_button(
                    "split-add-files",
                    if setup.sources.is_empty() {
                        "Split multiple files…".into()
                    } else {
                        format!("Split multiple files ({})…", setup.sources.len() + 1)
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
                            if let Some(setup) = &mut this.split_setup {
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
                ))
            })
            .child(
                ui::action_button(
                    "split-continue",
                    if manual { "Continue" } else { "Split" },
                    cx.listener(move |this, _, w, cx| {
                        this.show_split_options(false, !manual, w, cx)
                    }),
                )
                .enabled(!invalid && !setup.picking)
                .w_full()
                .h(px(32.))
                .px(px(12.))
                .primary()
                .child(if manual { "Continue" } else { "Split" }),
            );

        col()
            .w(px(super::extract::RAIL_WIDTH))
            .flex_none()
            .border_r_1()
            .border_color(c.line)
            .bg(c.bg)
            .child(skaf_ui::smooth_scroll(
                col()
                    .id("split-panel")
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .py(px(10.))
                    .gap(px(12.))
                    .child(
                        row()
                            .gap(px(5.))
                            .child(ui::btn(
                                "close-split",
                                "arrow-left",
                                "Back to Organize Pages",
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
                    .child(
                        col()
                            .gap(px(4.))
                            .child(div().font_weight(FontWeight::MEDIUM).child("Split by"))
                            .child(mode),
                    )
                    .when(selected == SplitMode::Count, |s| {
                        s.child(input_field("Pages per file", &setup.count, c, true))
                    })
                    .when(selected == SplitMode::Size, |s| {
                        s.child(input_field("Size (MiB)", &setup.size, c, false))
                    })
                    .when(manual, |s| {
                        s.child(input_field("Page ranges", &setup.ranges, c, false))
                    })
                    .child(div().text_size(px(12.)).text_color(c.muted).child(status))
                    .child(actions),
            ))
    }

    pub(crate) fn split_marks(&self, cx: &App) -> (bool, BTreeSet<usize>) {
        let setup = self.split_setup.as_ref().unwrap();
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
        let Some(setup) = &self.split_setup else {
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
            let setup = self.split_setup.as_ref().context("Open Split PDF again.")?;
            let plan = setup.plan(cx)?;
            let folder = setup.folder.clone();
            let start = direct && folder.is_some() && !setup.encrypted;
            let form = OutputForm {
                kind: OutputKind::Split,
                document: Some(setup.document),
                page_count: setup.pages,
                encrypted: setup.encrypted,
                range: None,
                export: None,
                split: Some(plan),
                options_only,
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
        let Some(setup) = &mut self.split_setup else {
            return;
        };
        if setup.picking {
            return;
        }
        setup.picking = true;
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
                    let Some(setup) = &mut editor.split_setup else {
                        return;
                    };
                    if setup.document != document || !setup.picking {
                        return;
                    }
                    setup.picking = false;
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
