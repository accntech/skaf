//! The dialog owns the working settings and the exact PDF shown in the preview.
use super::*;
mod preset;
mod printer;
mod submission;
mod validation;
use gpui_component::slider::{SliderEvent, SliderState, SliderValue};
use preset::{is_letter, paper_choices};
use serde::{Deserialize, Serialize};
use skaf_pdf_engine::print::{
    self as pdf, Binding, BookletSubset, Content, Layout, Orientation, PAPERS, PageOrder, SizeMode,
    Subset,
    spool::{Duplex, Printer},
};
use skaf_pdf_engine::render::PageInfo;

mod backend;
mod picker;
mod plan;
mod view;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PreviewLayout {
    Below,
    Beside,
    Inset,
}

// Remember reusable printer settings only. Never carry a range or copy count to another PDF.
pub(crate) type PrintDefaults = HashMap<String, Preset>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preset {
    paper: String,
    duplex: String,
    grayscale: bool,
    content: String,
    sizing: String,
    scale: f64,
    orientation: String,
    mode: Mode,
    per_sheet: usize,
    order: String,
    border: bool,
    rotate: bool,
    binding: String,
    sides: String,
    tile: String,
    overlap_mm: String,
    cuts: bool,
    as_image: bool,
    dpi: usize,
    reverse: bool,
    more: bool,
    driver: Vec<(String, String)>,
    letter_paper: Option<PaperChoice>,
    letter_sizing: bool,
    letter_orientation: bool,
    #[serde(skip)]
    job: Option<DocumentJob>,
}

impl Default for Preset {
    fn default() -> Self {
        Options::from_preset(None, false).preset(Layout::default(), "")
    }
}

// Only the same open document revision can reuse job-specific values.
#[derive(Clone)]
struct DocumentJob {
    source: (DocId, u64),
    copies: u32,
    pages: Pages,
    range: String,
    sheets: String,
    subset: Subset,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Pages {
    #[default]
    All,
    Current,
    Range,
    Selection,
}

#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Poster,
    Multiple,
    Booklet,
    #[default]
    #[serde(other)]
    Size,
}

#[derive(Default)]
struct Options {
    paper: usize,
    orientation: Orientation,
    grayscale: bool,
    duplex: Duplex,
    content: Content,
    sizing: SizeMode,
    mode: Mode,
    order: PageOrder,
    per_sheet: usize,
    border: bool,
    rotate: bool,
    cuts: bool,
    binding: Binding,
    sides: BookletSubset,
    as_image: bool,
    dpi: usize,
}

#[derive(Clone, Serialize, Deserialize)]
struct PaperChoice {
    label: String,
    size: (f64, f64),
}

struct Fields {
    range: Entity<InputState>,
    scale: Entity<InputState>,
    tile: Entity<InputState>,
    overlap: Entity<InputState>,
    sheets: Entity<InputState>,
    copies: Entity<InputState>,
}

impl Fields {
    fn input(&self, field: plan::Field) -> &Entity<InputState> {
        match field {
            plan::Field::Range => &self.range,
            plan::Field::Scale => &self.scale,
            plan::Field::Tile => &self.tile,
            plan::Field::Overlap => &self.overlap,
            plan::Field::Sheets => &self.sheets,
        }
    }
}

pub(super) struct Setup {
    source: (DocId, u64),
    printers: Vec<Printer>,
    printer: Option<usize>,
    discovering: Option<Task<()>>,
    driver_lookup: Option<Task<()>>,
    driver: Vec<DriverChoice>,
    papers: Vec<PaperChoice>,
    explicit_paper: Option<PaperChoice>,
    letter_document: bool,
    explicit_sizing: bool,
    explicit_orientation: bool,
    changed: bool,
    can_save: bool,
    options: Options,
    fields: Fields,
    current: usize,
    selection: Vec<usize>,
    pages: Pages,
    subset: Subset,
    reverse: bool,
    more: bool,
    picker: Option<picker::Picker>,
    triggers: std::cell::RefCell<HashMap<&'static str, picker::Trigger>>,
    expanded: bool,
    enlarged: bool,
    preview_scroll: ScrollHandle,
    invalid: Option<Entity<InputState>>,
    reveal_error: std::rc::Rc<std::cell::Cell<bool>>,
    scroll: ScrollHandle,
    pub(super) show_preview: bool,
    slider: Entity<SliderState>,
    index: usize,
    prepared: Option<backend::Prepared>,
    image: Option<Arc<RenderImage>>,
    problem: Option<String>,
    pub(super) submitting: bool,
    submission_error: Option<String>,
    worker: Option<Task<()>>,
    preview_request: std::rc::Rc<()>,
    #[cfg(test)]
    preview_gate: Option<tests::PreviewGate>,
    #[cfg(test)]
    submission_gate: Option<tests::SubmissionGate>,
}

// Only offer device settings advertised by this print queue.
struct DriverChoice {
    label: &'static str,
    option: pdf::spool::PrinterOption,
    selected: Option<usize>,
}

impl Setup {
    fn next_preview_request(&mut self) -> std::rc::Rc<()> {
        self.preview_request = std::rc::Rc::new(());
        self.preview_request.clone()
    }

    fn printer(&self) -> Option<&Printer> {
        self.printer.and_then(|i| self.printers.get(i))
    }

    fn selected_paper(&self) -> &PaperChoice {
        &self.papers[self.options.paper]
    }

    fn clear_image(&mut self, cx: &mut Context<Editor>) {
        if let Some(image) = self.image.take() {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }
}

impl Editor {
    fn print_setup(&mut self) -> Option<&mut Setup> {
        self.dialog.as_mut()?.print.as_deref_mut()
    }

    fn focus_print_range(&self, previous: Pages, w: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        let Some(setup) = self
            .dialog
            .as_ref()
            .and_then(|dialog| dialog.print.as_deref())
        else {
            return;
        };
        setup.fields.range.update(cx, |field, cx| {
            if field.value().trim().is_empty() {
                field.set_value(setup.range_seed(previous, &doc.info.pages), w, cx);
            }
            setup.reveal_error.set(field.value().trim().is_empty());
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    pub(super) fn start_print(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let doc = self.doc().context("Open a PDF to print.")?;
        let source = (doc.id, doc.edit_generation());
        ensure!(doc.allows_printing(), "This PDF does not allow printing.");
        let can_save = backend::can_save(doc);
        let pages = &doc.info.pages;
        let letter_document = !pages.is_empty()
            && pages
                .iter()
                .all(|page| is_letter((f64::from(page.width), f64::from(page.height))));
        let remembered_range = self
            .tabs
            .get(&doc.id)
            .and_then(|view| view.print_range.as_ref())
            .filter(|range| plan::range_pages(&doc.info.pages, range, Subset::All, false).is_ok())
            .cloned()
            .unwrap_or_default();
        let mut field = |initial: &str, hint: &'static str, copies: bool| {
            let input = cx.new(|cx| {
                let state = InputState::new(w, cx)
                    .default_value(initial.to_owned())
                    .placeholder(hint);
                if copies {
                    state.validate(|text, _| digits_only(text))
                } else {
                    state
                }
            });
            cx.subscribe_in(&input, w, move |editor, _, ev, w, cx| {
                if matches!(ev, InputEvent::Change) {
                    if let Some(s) = editor.print_setup() {
                        s.submission_error = None;
                    }
                    if !copies {
                        if let Some(s) = editor.print_setup() {
                            s.changed = true;
                        }
                        editor.refresh_print(w, cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            input
        };
        let fields = Fields {
            range: field(&remembered_range, "1, 3-5, 8", false),
            scale: field("100", "100", false),
            tile: field("100", "100", false),
            overlap: field("5", "0", false),
            sheets: field("", "All sheets", false),
            copies: field("1", "1", true),
        };
        let slider = cx.new(|_| SliderState::new().max(1.));
        cx.subscribe_in(&slider, w, |editor, _, event, w, cx| {
            if let SliderEvent::Change(SliderValue::Single(value)) = event {
                editor.preview_side(*value as usize, w, cx);
            }
        })
        .detach();
        let search = cx.background_spawn(async { backend::discover() });
        let discovering = cx.spawn_in(w, async move |editor, cx| {
            let printers = search.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |e, cx| {
                    let Some(setup) = e.dialog.as_mut().and_then(|d| d.print.as_deref_mut()) else {
                        return;
                    };
                    let preferred = printers
                        .iter()
                        .position(|p| Some(&p.name) == e.prefs.last_printer.as_ref())
                        .or_else(|| printers.iter().position(|p| p.default));
                    setup.printers = printers;
                    setup.discovering = None;
                    if preferred.is_some() {
                        setup.load_printer(preferred, &e.prefs.printing, w, cx);
                        e.refresh_print(w, cx);
                    }
                    cx.notify();
                })
            });
        });
        let (papers, paper) = paper_choices(Vec::new(), None, None, None, letter_document);
        let options = Options {
            paper,
            ..Options::from_preset(None, letter_document)
        };
        let setup = Setup {
            source,
            printers: vec![],
            printer: None,
            discovering: Some(discovering),
            driver_lookup: None,
            driver: Vec::new(),
            papers,
            explicit_paper: None,
            letter_document,
            explicit_sizing: false,
            explicit_orientation: false,
            changed: false,
            can_save,
            options,
            fields,
            current: self.page(),
            selection: self
                .selection
                .iter()
                .copied()
                .filter(|_| self.grid || self.selection.len() > 1)
                .collect(),
            pages: Pages::All,
            subset: Subset::All,
            reverse: false,
            more: false,
            picker: None,
            triggers: Default::default(),
            expanded: false,
            enlarged: false,
            preview_scroll: Default::default(),
            invalid: None,
            reveal_error: Default::default(),
            scroll: ScrollHandle::new(),
            show_preview: false,
            slider,
            index: 0,
            prepared: None,
            image: None,
            problem: None,
            submitting: false,
            submission_error: None,
            worker: None,
            preview_request: std::rc::Rc::new(()),
            #[cfg(test)]
            preview_gate: None,
            #[cfg(test)]
            submission_gate: None,
        };
        self.dialog.as_mut().context("Print dialog closed.")?.print = Some(Box::new(setup));
        self.refresh_print(w, cx);
        Ok(())
    }

    fn remember_print_range(&mut self, cx: &App) {
        let Some(doc) = self.doc() else { return };
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
            return;
        };
        if setup.pages != Pages::Range || setup.source != (doc.id, doc.edit_generation()) {
            return;
        }
        let range = setup.fields.range.read(cx).value();
        let id = doc.id;
        let previous = self
            .tabs
            .get(&id)
            .and_then(|view| view.print_range.as_ref());
        if !range.trim().is_empty()
            && previous.map(String::as_str) != Some(range.as_ref())
            && plan::range_pages(&doc.info.pages, &range, Subset::All, false).is_ok()
        {
            self.tabs.view_mut(id).print_range = Some(range.to_string());
        }
    }

    fn refresh_print(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.remember_print_range(cx);
        let Some(setup) = self.dialog.as_ref().and_then(|d| d.print.as_deref()) else {
            return;
        };
        let plan = self
            .doc()
            .context("The source PDF was closed.")
            .and_then(|doc| {
                let plan = setup.plan(doc, cx)?;
                Ok((plan, backend::capture(&self.session, doc.id)?))
            });
        let Some(setup) = self.print_setup() else {
            return;
        };
        setup.worker = None;
        let request = setup.next_preview_request();
        setup.clear_image(cx);
        setup.prepared = None;
        setup.problem = None;
        setup.invalid = None;
        setup.submission_error = None;
        cx.notify();
        let (plan, snapshot) = match plan {
            Ok(plan) => plan,
            Err(error) => {
                setup.invalid = error
                    .downcast_ref::<plan::PlanError>()
                    .and_then(plan::PlanError::field)
                    .map(|field| setup.fields.input(field).clone());
                setup.problem = Some(error.to_string());
                return;
            }
        };
        let index = setup.index;
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        // Keeping the task in the dialog cancels obsolete updates and the debounce timer.
        let timer = cx.background_executor().timer(Duration::from_millis(120));
        setup.worker = Some(cx.spawn_in(w, async move |editor, cx| {
            timer.await;
            let result = cx
                .background_spawn(async move {
                    let job = backend::prepare(snapshot, &plan.settings, plan.booklet_range)?;
                    let index = index.min(job.sheets().len().saturating_sub(1));
                    let image = job.preview(index)?;
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.hold(&image).await?;
                    }
                    Ok::<_, anyhow::Error>((job, index, image))
                })
                .await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(setup) = editor
                        .print_setup()
                        .filter(|setup| std::rc::Rc::ptr_eq(&setup.preview_request, &request))
                    else {
                        return;
                    };
                    match result {
                        Ok((job, index, image)) => {
                            setup.index = index;
                            setup.slider.update(cx, |slider, cx| {
                                slider.set_max(
                                    job.sheets().len().saturating_sub(1).max(1) as f32,
                                    w,
                                    cx,
                                );
                                slider.set_value(index as f32, w, cx);
                            });
                            setup.image = Some(image);
                            setup.prepared = Some(job);
                        }
                        Err(err) => setup.problem = Some(err.to_string()),
                    }
                    cx.notify();
                })
            });
        }));
    }

    fn preview_side(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.print_setup() else {
            return;
        };
        let Some(job) = setup.prepared.clone() else {
            return;
        };
        if index >= job.sheets().len() || index == setup.index {
            return;
        }
        setup.index = index;
        setup
            .slider
            .update(cx, |slider, cx| slider.set_value(index as f32, w, cx));
        setup.clear_image(cx);
        setup.problem = None;
        let request = setup.next_preview_request();
        #[cfg(test)]
        let gate = setup.preview_gate.take();
        let timer = cx.background_executor().timer(Duration::from_millis(45));
        setup.worker = Some(cx.spawn(async move |editor, cx| {
            timer.await;
            let result = cx
                .background_spawn(async move {
                    let image = job.preview(index)?;
                    #[cfg(test)]
                    if let Some(gate) = gate {
                        gate.hold(&image).await?;
                    }
                    Ok::<_, anyhow::Error>(image)
                })
                .await;
            let _ = editor.update(cx, |editor, cx| {
                let Some(setup) = editor
                    .print_setup()
                    .filter(|setup| std::rc::Rc::ptr_eq(&setup.preview_request, &request))
                else {
                    return;
                };
                match result {
                    Ok(image) => setup.image = Some(image),
                    Err(err) => setup.problem = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod tests;
