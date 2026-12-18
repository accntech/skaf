use super::*;
use baya_pdf_engine::{SplitBy, split_ranges};
use gpui_component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};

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

type Bookmarks = Vec<(usize, String)>;

#[derive(Clone)]
enum Rule {
    Count(usize),
    Size(usize),
    Bookmarks(Bookmarks),
    Dividers(Vec<usize>),
}

#[derive(Clone)]
pub(super) struct SplitPlan {
    source: String,
    rule: Rule,
    pub(super) sources: Vec<PathBuf>,
}

impl SplitPlan {
    #[cfg(test)]
    pub(super) fn page_count(source: &str, count: usize) -> Self {
        Self {
            source: source.into(),
            rule: Rule::Count(count),
            sources: vec![],
        }
    }

    pub(super) fn is_manual(&self) -> bool {
        matches!(self.rule, Rule::Dividers(_))
    }

    pub(super) fn uses_bookmarks(&self) -> bool {
        matches!(self.rule, Rule::Bookmarks(_))
    }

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

    pub(super) fn preview(&self, pattern: &str, pages: usize) -> Result<Vec<OutputFile>> {
        if let Some(rule) = self.rule.known() {
            return self.rule.files(&self.source, pages, &rule, pattern);
        }
        // Size mode requires encoding pages to measure them. Validate the pattern
        // with a representative part without presenting a made-up file count.
        split_file(pattern, &self.source, 1, 1..2, &[])?;
        Ok(Vec::new())
    }

    pub(super) fn run(
        self,
        source: Snapshot,
        destination: &Path,
        pattern: &str,
        mut protected_paths: Vec<PathBuf>,
        check_cancelled: impl Fn() -> Result<()>,
    ) -> Result<CompletedOutput> {
        protected_paths.extend(self.sources.iter().cloned());
        let (session, id) = source.for_editing()?;
        let (rule, files) = self.parts(&session, id, pattern, true)?;
        let mut writer = StagedOutput::new(destination, &files, &protected_paths)?;
        stage_parts(&mut writer, &session, id, &rule, &check_cancelled)?;
        drop(session);

        for path in &self.sources {
            check_cancelled()?;
            (|| {
                let name = document::name(path);
                let bytes = baya_pdf_engine::input::read(path)?;
                let mut session = document::session();
                let id = session.open(&name, None, Arc::new(bytes), None)?;
                let (rule, files) = self.parts(&session, id, pattern, false)?;
                writer.add_files(&files, &protected_paths)?;
                stage_parts(&mut writer, &session, id, &rule, &check_cancelled)
            })()
            .with_context(|| format!("Couldn’t split {}", document::name(path)))?;
        }
        check_cancelled()?;
        writer.finish()
    }

    fn parts(
        &self,
        session: &Session,
        id: DocId,
        pattern: &str,
        primary: bool,
    ) -> Result<(SplitBy, Vec<OutputFile>)> {
        let doc = session.get(id).context("The source PDF was closed.")?;
        let rule = match &self.rule {
            Rule::Bookmarks(_) if !primary => Rule::Bookmarks(session.bookmark_splits(id)),
            other => other.clone(),
        };
        let by = match rule.known() {
            Some(by) => by,
            None => match rule {
                Rule::Size(bytes) => session.split_size_rule(id, bytes)?,
                _ => unreachable!("only size mode requires measuring the PDF"),
            },
        };
        let files = rule.files(&doc.name, doc.info.pages.len(), &by, pattern)?;
        Ok((by, files))
    }
}

impl Rule {
    fn known(&self) -> Option<SplitBy> {
        match self {
            Self::Count(count) => Some(SplitBy::PageCount(*count)),
            Self::Size(_) => None,
            Self::Bookmarks(bookmarks) => Some(SplitBy::Before(
                bookmarks.iter().map(|(page, _)| *page).collect(),
            )),
            Self::Dividers(cuts) => Some(SplitBy::Before(cuts.clone())),
        }
    }

    fn files(
        &self,
        source: &str,
        pages: usize,
        by: &SplitBy,
        pattern: &str,
    ) -> Result<Vec<OutputFile>> {
        let ranges = split_ranges(pages, by);
        ensure!(
            ranges.len() > 1,
            "{}",
            match self {
                Self::Count(_) => "Choose a page count smaller than the document.",
                Self::Size(_) => "The PDF fits in one file. Choose a smaller file size.",
                Self::Bookmarks(_) => "A top-level bookmark must start on a later page.",
                Self::Dividers(_) => "Select at least one divider between pages.",
            }
        );
        let bookmarks = match self {
            Self::Bookmarks(bookmarks) => bookmarks.as_slice(),
            _ => &[],
        };
        ranges
            .into_iter()
            .enumerate()
            .map(|(index, range)| split_file(pattern, source, index + 1, range, bookmarks))
            .collect()
    }
}

fn split_file(
    pattern: &str,
    source: &str,
    part: usize,
    range: Range<usize>,
    bookmarks: &[(usize, String)],
) -> Result<OutputFile> {
    let first = range.start + 1;
    let last = range.end;
    let mut name = pattern
        .replace("{first}", &first.to_string())
        .replace("{last}", &last.to_string())
        .replace("{part}", &part.to_string());
    if !bookmarks.is_empty() {
        let bookmark = bookmarks
            .iter()
            .find(|(page, _)| *page == range.start)
            .map_or_else(
                || format!("Part {part}"),
                |(_, title)| safe_default_stem(title),
            );
        name = name.replace("{bookmark}", &bookmark);
    }
    let stem = Path::new(source)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map_or_else(|| "Document".into(), safe_default_stem);
    Ok(OutputFile {
        name: output_name(&name.replace("{name}", &stem), "pdf")?,
        detail: if first == last {
            format!("Page {first}")
        } else {
            format!("Pages {first}–{last}")
        },
    })
}

fn stage_parts(
    writer: &mut StagedOutput,
    session: &Session,
    id: DocId,
    by: &SplitBy,
    check_cancelled: impl Fn() -> Result<()>,
) -> Result<()> {
    let mut parts = session.split_parts(id, by)?;
    loop {
        check_cancelled()?;
        let Some(part) = parts.next() else { break };
        let (_, _, bytes) = part?;
        writer.stage(&bytes)?;
    }
    Ok(())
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

fn parse_size(value: &str) -> Result<usize> {
    const MIB: f64 = 1024. * 1024.;
    let bytes = value
        .trim()
        .parse::<f64>()
        .ok()
        .map(|size| (size * MIB).round())
        .filter(|bytes| (1. ..=usize::MAX as f64).contains(bytes))
        .context("Enter a file size greater than zero in MiB.")?;
    Ok(bytes as usize)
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
            .child(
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
            )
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
mod tests {
    use super::{OutputKind, Rule, Snapshot, SplitMode, SplitPlan};
    use crate::{Command, Editor, Form, Preferences, Root, document};
    use anyhow::Result;
    use gpui::{AppContext as _, Modifiers, px, size};
    use std::sync::Arc;

    #[gpui::test]
    fn dividers_toggle_and_save_exact_ranges(cx: &mut gpui::TestAppContext) {
        use gpui::VisualTestContext;
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(650.), px(600.)), |w, cx| {
            let entity = cx.new(|cx| {
                let mut editor = Editor::new(vec![], Preferences::default(), w, cx);
                let bytes = editor.session.create_blank(612., 792., 4).unwrap();
                let id = editor.session.open_new("Source.pdf", bytes).unwrap();
                editor.switch(Some(id), cx);
                editor
            });
            editor = Some(entity.clone());
            Root::new(entity, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let folder = tempfile::tempdir().unwrap();
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| editor.dispatch(Command::Grid, w, cx));
        });
        view.update(|w, cx| w.draw(cx).clear(cx));
        let split = view.debug_bounds("g-split").unwrap().center();
        view.simulate_click(split, Modifiers::default());
        let count = view.update(|w, cx| {
            let count = editor.read(cx).split_setup.as_ref().unwrap().count.clone();
            count.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
            w.draw(cx).clear(cx);
            count
        });
        view.simulate_keystrokes("backspace 2 a s d f");
        view.update(|_, cx| {
            assert_eq!(count.read(cx).value().as_ref(), "2");
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("2\t3".into()));
        });
        view.dispatch_action(gpui_component::input::Paste);
        view.update(|_, cx| assert_eq!(count.read(cx).value().as_ref(), "2"));
        view.simulate_keystrokes("backspace");
        view.update(|_, cx| assert!(count.read(cx).value().is_empty()));

        let dropdown = view.debug_bounds("split-rule").unwrap().center();
        view.simulate_click(dropdown, Modifiers::default());
        view.update(|_, cx| assert!(gpui_base::GlobalState::is_in_deferred_context(cx)));
        view.simulate_keystrokes("escape");
        view.update(|_, cx| {
            assert!(!gpui_base::GlobalState::is_in_deferred_context(cx));
            assert!(editor.read(cx).split_setup.as_ref().unwrap().mode(cx) == SplitMode::Count);
        });
        view.simulate_click(dropdown, Modifiers::default());
        view.simulate_keystrokes("down");
        crate::ui::surface::assert_menu_contours(&mut view);
        view.simulate_keystrokes("down down enter");
        view.update(|w, cx| {
            editor.update(cx, |editor, cx| {
                let setup = editor.split_setup.as_mut().unwrap();
                assert!(setup.mode(cx) == SplitMode::Dividers);
                setup.folder = Some(folder.path().to_path_buf());
                cx.notify();
            });
            w.draw(cx).clear(cx);
        });
        let divider = view.debug_bounds("split-divider-2").unwrap().center();
        view.simulate_click(divider, Modifiers::default());
        view.update(|_, cx| {
            let setup = editor.read(cx).split_setup.as_ref().unwrap();
            assert_eq!(setup.ranges.read(cx).value().as_ref(), "1-2, 3-4");
        });
        view.simulate_keystrokes("space backspace");
        view.update(|_, cx| {
            let editor = editor.read(cx);
            let setup = editor.split_setup.as_ref().unwrap();
            assert!(setup.cuts(cx).unwrap().is_empty());
            assert_eq!(editor.count(), 4);
        });
        view.simulate_click(divider, Modifiers::default());
        let next = view.debug_bounds("split-continue").unwrap().center();
        view.simulate_click(next, Modifiers::default());
        view.update(|w, cx| {
            assert!(matches!(
                editor.read(cx).dialog.as_ref().unwrap().form,
                Form::Output(_)
            ));
            w.draw(cx).clear(cx);
        });
        let save = view.debug_bounds("accept").unwrap().center();
        view.simulate_click(save, Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let editor = editor.read(cx);
            assert!(editor.dialog.is_none() && editor.split_setup.is_none());
            assert_eq!(editor.doc().unwrap().name, "Source.pdf");
            assert_eq!(editor.count(), 4);
        });
        for file in ["Source 1–2.pdf", "Source 3–4.pdf"] {
            let bytes = Arc::new(std::fs::read(folder.path().join(file)).unwrap());
            assert_eq!(document::session().page_count_of(file, &bytes).unwrap(), 2);
        }
    }

    #[test]
    fn batch_uses_each_source_name_and_preflights_collisions() -> Result<()> {
        let input = tempfile::tempdir()?;
        let out = tempfile::tempdir()?;
        let second = input.path().join("Second.pdf");
        let mut session = document::session();
        let bytes = session.create_blank(612., 792., 2)?;
        std::fs::write(&second, &*bytes)?;
        let id = session.open_new("First.pdf", bytes)?;
        let snapshot = || Snapshot::capture(&session, session.get(id).unwrap(), OutputKind::Split);
        let plan = SplitPlan {
            source: "First.pdf".into(),
            rule: Rule::Count(1),
            sources: vec![second],
        };
        assert!(
            plan.clone()
                .run(snapshot()?, out.path(), "Part {part}", vec![], || Ok(()))
                .is_err()
        );
        assert_eq!(out.path().read_dir()?.count(), 0);
        plan.run(snapshot()?, out.path(), "{name} {part}", vec![], || Ok(()))?;
        for file in ["First 1.pdf", "First 2.pdf", "Second 1.pdf", "Second 2.pdf"] {
            let bytes = Arc::new(std::fs::read(out.path().join(file))?);
            assert_eq!(session.page_count_of(file, &bytes)?, 1);
        }
        Ok(())
    }
}
