use baya_pdf_engine::PrinterMarks;
use baya_pdf_engine::print::{self, Binding, BookletSubset, Layout, Orientation, PAPERS, PageOrder, SizeMode, Subset, spool};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, ToolError, failed, write_atomic};

pub(super) fn bad(msg: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs(msg.into())
}
fn duplex(value: &str, cut_stack: bool) -> Result<Option<spool::Duplex>> {
    use spool::Duplex::*;
    let side = match value {
        "off" => Off,
        "printer" => return Ok(cut_stack.then_some(Off)),
        "long-edge" => LongEdge,
        "short-edge" => ShortEdge,
        _ => return Err(bad(format!("unknown duplex {value:?}"))),
    };
    if cut_stack && side != Off {
        return Err(bad("cut-and-stack printing needs duplex off (single-sided sheets)"));
    }
    Ok(Some(side))
}
fn job_duplex(value: &str, layout: &Layout, two_sided: impl FnOnce() -> Option<bool>) -> Result<Option<spool::Duplex>> {
    let requested = duplex(value, matches!(layout, Layout::Multiple { order: PageOrder::CutStack, .. }))?;
    let Layout::Booklet { subset, .. } = layout else { return Ok(requested) };
    let capability = matches!(subset, BookletSubset::BothSides).then(two_sided).flatten();
    Ok(print::booklet_job_duplex(*subset, capability))
}
fn printer_in(list: Vec<spool::Printer>, key: &str) -> Option<spool::Printer> {
    match key {
        "default" => list.into_iter().find(|p| p.default),
        name => list.into_iter().find(|p| p.name == name),
    }
}
const MARK_NAMES: &str = "marks must be a list of all, trim, bleed, registration, color_bars and page_info";

fn printer_marks(a: &Args, layout: &Layout, name: &str, (year, month, day): (i64, u32, u32)) -> Result<Option<PrinterMarks>> {
    if a.get("marks").is_none() {
        if a.get("marks_weight").is_some() {
            return Err(bad("marks_weight needs marks"));
        }
        return Ok(None);
    }
    let flags = a.strs("marks").map_err(|_| bad(MARK_NAMES))?;
    let kinds = ["trim", "bleed", "registration", "color_bars", "page_info"];
    let mut active = [false; 5];
    if flags.is_empty() {
        return Err(bad(MARK_NAMES));
    }
    for flag in flags {
        if flag == "all" {
            active.fill(true)
        } else {
            active[kinds.iter().position(|&x| x == flag).ok_or_else(|| bad(MARK_NAMES))?] = true;
        }
    }
    let line_weight = a.opt_num("marks_weight")?.unwrap_or(0.25);
    let weights = PrinterMarks::WEIGHTS;
    if !weights.contains(&line_weight) {
        return Err(bad(format!("marks_weight must be from {} to {} points", weights.start(), weights.end())));
    }
    if !matches!(layout, Layout::Size(_)) {
        return Err(bad("printer marks print one page a sheet: use layout fit, actual, shrink or custom"));
    }
    let [trim, bleed, registration, color_bars, page_info] = active;
    Ok(Some(PrinterMarks {
        trim,
        bleed,
        registration,
        color_bars,
        page_info,
        line_weight,
        label: name.into(),
        date: format!("{year:04}-{month:02}-{day:02}"),
        ..Default::default()
    }))
}
type Dimensions = (f64, f64);
fn known(name: &str) -> Option<(usize, Dimensions)> {
    PAPERS.iter().enumerate().find_map(|(i, &(label, size))| {
        let alias = label.strip_prefix("US ").unwrap_or(label);
        let short = label.split_once(" (").map_or(label, |x| x.0);
        [label, alias, short].iter().any(|s| s.eq_ignore_ascii_case(name)).then_some((i, size))
    })
}
fn choices() -> String {
    PAPERS.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")
}
pub(crate) fn paper_named(name: Option<&str>) -> Result<(usize, Dimensions)> {
    let Some(key) = name else { return Ok((0, PAPERS[0].1)) };
    known(key).ok_or_else(|| bad(format!("unknown paper {key:?}; choose one of {}", choices())))
}
fn points(field: &str, factor: f64) -> Option<f64> {
    let length = field.trim().parse::<f64>().ok()? * factor;
    (72.0..=14_400.0).contains(&length).then_some(length)
}
fn paper_size(spec: &str) -> Option<Dimensions> {
    let normalized = spec.trim().to_ascii_lowercase();
    let (numbers, unit) = normalized.split_at_checked(normalized.len().checked_sub(2)?)?;
    let scale = match unit {
        "mm" => 72. / 25.4,
        "cm" => 72. / 2.54,
        "in" => 72.,
        "pt" => 1.,
        _ => return None,
    };
    let (first, last) = numbers.split_once('x')?;
    let (x, y) = (points(first, scale)?, points(last, scale)?);
    Some((x.min(y), x.max(y)))
}
fn parse_custom_dimensions(s: &str) -> Option<Dimensions> {
    let trimmed = s.trim();
    let raw = trimmed.strip_prefix("Custom.").or_else(|| trimmed.strip_prefix("custom.")).unwrap_or(trimmed);
    let (w, h) = raw.split_once(['x', 'X', '*'])?;
    let dimension = |x: &str| points(x.trim().trim_end_matches("points").trim_end_matches("pt"), 1.);
    Some((dimension(w)?, dimension(h)?))
}
fn resolve_paper(name: Option<&str>, printer: Option<&str>) -> Result<(Dimensions, Option<String>)> {
    let media = |label: Option<&str>, size| Ok((size, Some(print::paper_media(label, size))));
    let Some(key) = name else {
        if let Some((label, size)) = printer.and_then(spool::printer_default_paper) {
            return media(Some(&label), size);
        }
        return media(Some(PAPERS[0].0), PAPERS[0].1);
    };
    if let Some((i, size)) = known(key) {
        return Ok((size, print::cups_media(i).map(str::to_owned)));
    }
    if let Some(queue) = printer
        && let Some((label, size)) = spool::printer_papers(queue).into_iter().find(|(s, _)| s.eq_ignore_ascii_case(key))
    {
        return media(Some(&label), size);
    }
    let size = parse_custom_dimensions(key).or_else(|| paper_size(key)).ok_or_else(|| {
        bad(format!(
            "unknown paper {key:?}; choose one of {}, a paper from printer_papers, or a size such as 8.5x14in or 210x297mm (1 to 200 inches a side)",
            choices()
        ))
    })?;
    media(None, size)
}
fn spool_job(
    a: &Args,
    printer: &str,
    duplex: Option<spool::Duplex>,
    media: Option<&str>,
    raster: Option<&print::Raster>,
    sheets: &[print::Sheet],
) -> Result<spool::Job> {
    let mut options = vec![];
    if let Some(v) = a.get("options") {
        let fields = v.as_object().ok_or_else(|| bad("options must be an object of option keys and choices from printer_options"))?;
        for (key, choice) in fields {
            let label = choice.as_str().ok_or_else(|| bad(format!("options.{key} must be a string (a choice from printer_options)")))?;
            if !key.eq_ignore_ascii_case("media") {
                options.push((key.clone(), label.to_owned()))
            }
        }
    }
    if let Some(medium) = media {
        options.push(("media".into(), medium.into()))
    }
    print::add_cups_orientation(&mut options, sheets);
    let grayscale = print::driver_needs_grayscale(a.opt_bool("grayscale")? == Some(true), raster);
    let copies = a.opt_int("copies")?.unwrap_or(1).clamp(1, 999) as u32;
    Ok(spool::Job {
        options,
        duplex,
        grayscale,
        copies,
        collate: a.opt_bool("collate")? != Some(false),
        printer: (printer != "default").then(|| printer.into()),
        ..spool::Job::default()
    })
}
fn sheet_layout(a: &Args) -> Result<Layout> {
    let kind = a.opt_str("layout")?.unwrap_or("fit");
    let grid = (a.opt_int("cols")?, a.opt_int("rows")?);
    let order = a.opt_str("order")?.unwrap_or("horizontal");
    if kind != "multiple" {
        if grid != (None, None) {
            return Err(bad("cols and rows need layout multiple"));
        }
        if order == "cut-stack" {
            return Err(bad("cut-stack order needs layout multiple"));
        }
    }
    match kind {
        "multiple" => {
            let per = a.opt_int("per_sheet")?;
            let mut layout = match grid {
                (None, None) => Layout::multiple(per.unwrap_or(2).clamp(1, 256) as usize),
                (Some(_), Some(_)) if per.is_some() => return Err(bad("give per_sheet, or cols and rows, not both")),
                (Some(c), Some(r)) => Layout::grid(usize::try_from(c).unwrap_or_default(), usize::try_from(r).unwrap_or_default())
                    .ok_or_else(|| bad(format!("cols and rows must each be 1 to {}", print::MAX_GRID)))?,
                _ => return Err(bad("a custom grid needs both cols and rows")),
            };
            if let Layout::Multiple { order: direction, border, auto_rotate, .. } = &mut layout {
                *direction = match order {
                    "vertical" => PageOrder::Vertical,
                    "vertical-reversed" => PageOrder::VerticalReversed,
                    "horizontal" => PageOrder::Horizontal,
                    "horizontal-reversed" => PageOrder::HorizontalReversed,
                    "cut-stack" => PageOrder::CutStack,
                    _ => return Err(bad(format!("unknown order {order:?}"))),
                };
                *border = a.opt_bool("border")? == Some(true);
                *auto_rotate = a.opt_bool("auto_rotate")? != Some(false);
            }
            Ok(layout)
        }
        "booklet" => {
            let subset = match a.opt_str("booklet_subset")? {
                None | Some("both") => BookletSubset::BothSides,
                Some("back") => BookletSubset::BackOnly,
                Some("front") => BookletSubset::FrontOnly,
                Some(s) => return Err(bad(format!("unknown booklet_subset {s:?}"))),
            };
            let binding = if a.opt_str("binding")? == Some("right") { Binding::Right } else { Binding::Left };
            Ok(Layout::Booklet { subset, binding, creep: a.opt_num("creep")?.unwrap_or_default() })
        }
        "poster" => Ok(Layout::Poster {
            cut_marks: a.opt_bool("cut_marks")? != Some(false),
            overlap: a.opt_num("overlap")?.unwrap_or(18.),
            scale: a.opt_num("scale")?.unwrap_or(200.),
        }),
        "custom" => a.opt_num("scale")?.map(|x| Layout::Size(SizeMode::Custom(x))).ok_or_else(|| bad("custom needs scale (percent)")),
        _ => print::names::parse_size_mode(kind, 100.).map(Layout::Size).ok_or_else(|| bad(format!("unknown layout {kind:?}"))),
    }
}

impl Automation {
    pub(crate) fn printers(&self) -> Result<Value> {
        let mut queues = vec![];
        for item in spool::printers() {
            let mut queue = json!({"default":item.default,"name":item.name});
            if let Some(driver) = item.two_sided {
                queue["two_sided"] = Value::Bool(driver)
            }
            queues.push(queue);
        }
        Ok(json!({"printers":queues,"count":queues.len()}))
    }
    pub(crate) fn printer_options(&self, a: &Args) -> Result<Value> {
        let name = a.str("printer")?;
        let mut rows = vec![];
        for opt in spool::printer_options(name) {
            let choices: Vec<_> = opt.choices.into_iter().map(|(k, title)| json!({"label":title,"value":k})).collect();
            rows.push(json!({"label":opt.label,"group":opt.group,"key":opt.key,"choices":choices,"default":opt.default}));
        }
        Ok(json!({"options":rows,"count":rows.len(),"printer":name}))
    }
    pub(crate) fn printer_papers(&self, a: &Args) -> Result<Value> {
        let requested = a.str("printer")?;
        let queue = (requested == "default").then(|| printer_in(spool::printers(), requested)).flatten();
        let (all, default) = spool::printer_paper_info(queue.as_ref().map_or(requested, |p| p.name.as_str()));
        let entry = |(title, (x, y))| json!({"width":x,"height":y,"name":title});
        let papers: Vec<_> = all.into_iter().map(entry).collect();
        Ok(json!({"printer":requested,"default":default.map(entry),"papers":papers,"count":papers.len()}))
    }
    pub(crate) fn convert_colours(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::{ColourTarget, ConvertColours, Edit};
        let doc = self.doc(a)?;
        let pages = self.selection(a, doc.info.pages.len())?;
        let target = match a.opt_str("to")? {
            Some("rgb") => ColourTarget::Rgb,
            Some("cmyk") => ColourTarget::Cmyk,
            Some("gray" | "grayscale") | None => ColourTarget::Gray,
            Some(s) => return Err(bad(format!("unknown target {s:?} (gray, rgb, cmyk)"))),
        };
        let settings = ConvertColours {
            images: a.opt_bool("images")? != Some(false),
            preserve_black: a.opt_bool("preserve_black")? != Some(false),
            annotations: a.opt_bool("annotations")? == Some(true),
            target,
        };
        let tally = self.session.count_colours(doc.id, &pages, &settings);
        let mut report = json!({"images_left":tally.images_left,"images":tally.images,"colours":tally.colours,"pages":0,"loses_conformance":[]});
        if tally.colours != 0 || tally.images != 0 {
            let tags = self.doc(a)?.standards();
            let mut removed = vec![];
            if let Some((part, level)) = tags.pdfa {
                removed.push(format!("PDF/A-{part}{}", level.to_lowercase()))
            }
            removed.extend(tags.output_intents.iter().map(|i| format!("output intent {i}")));
            report["loses_conformance"] = json!(removed);
            report["pages"] = json!(tally.pages);
            report["undo"] = self.apply(a, Edit::ConvertColours { settings, pages })?["undo"].take();
        }
        Ok(report)
    }
    fn print_raster(&self, a: &Args) -> Result<Option<print::Raster>> {
        let black_only = a.opt_bool("black_only")? == Some(true);
        let colour = self.managed_colour(a)?;
        if black_only && colour.is_some() {
            return Err(bad("black_only prints black and white pictures: leave out color_management app"));
        }
        let explicit = a.opt_bool("as_image")?;
        let source = if black_only {
            "black_only"
        } else if colour.is_some() {
            "color_management app"
        } else {
            ""
        };
        if explicit != Some(true) && source.is_empty() {
            return Ok(None);
        }
        if explicit == Some(false) {
            return Err(bad(format!("{source} prints the pages as images: leave out as_image false")));
        }
        let dpi = a.opt_num("dpi")?.unwrap_or(300.);
        if !(72.0..=600.0).contains(&dpi) {
            return Err(bad("dpi must be between 72 and 600"));
        }
        Ok(Some(print::Raster { colour, black_only, dpi, grayscale: a.opt_bool("grayscale")? == Some(true) }))
    }
    fn printed_sheets(
        &self,
        id: baya_pdf_engine::DocId,
        sizes: &[(f64, f64)],
        settings: &print::Settings,
        marks: Option<&PrinterMarks>,
    ) -> Result<Vec<print::Sheet>> {
        let adjusted = marks.map(|m| self.session.check_printer_marks(id, &settings.pages, m).map_err(failed)).transpose()?;
        let pages = adjusted.as_deref().unwrap_or(sizes);
        print::layout(pages, settings).map_err(|why| bad(why.to_string()))
    }

    pub(crate) fn doc_print(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let id = doc.id;
        let allows = doc.allows_printing();
        let printer = a.opt_str("printer")?;
        let file = match (printer, a.opt_str("path")?) {
            (None, Some(p)) => Some(self.resolve(p, true)?),
            (Some(_), None) => None,
            _ => return Err(bad("pass either path (save the print-ready PDF) or printer (a name from printers, or \"default\")")),
        };
        let subset = match a.opt_str("subset")? {
            None | Some("all") => Subset::All,
            Some("even") => Subset::Even,
            Some("odd") => Subset::Odd,
            Some(s) => return Err(bad(format!("unknown subset {s:?}"))),
        };
        let labels: Vec<_> = doc.info.pages.iter().map(|page| page.label.clone()).collect();
        let pages = print::select_pages(labels.len(), a.opt_str("pages")?, &labels, subset, a.opt_bool("reverse")? == Some(true))
            .map_err(|why| bad(why.to_string()))?;
        drop(labels);
        let layout = sheet_layout(a)?;
        let marks = printer_marks(a, &layout, &doc.name, self.session.today())?;
        let raster = self.print_raster(a)?;
        if marks.is_some() {
            if raster.is_some() {
                return Err(bad("printer marks print with the pages as they are: leave out as_image and color_management app"));
            }
            if allows && doc.permissions().is_some_and(|access| !access.print_high_quality()) {
                return Err(bad(
                    "printer marks print with the pages as they are, not as pictures: a document that allows only low-resolution printing always prints as pictures",
                ));
            }
        }
        let orientation = match a.opt_str("orientation")? {
            Some("landscape") => Orientation::Landscape,
            Some("portrait") => Orientation::Portrait,
            None | Some("auto") => Orientation::Auto,
            Some(s) => return Err(bad(format!("unknown orientation {s:?}"))),
        };
        let mode = a.opt_str("comments_forms")?.unwrap_or("document-and-markups");
        let content = print::names::parse_content(mode).ok_or_else(|| bad(format!("unknown comments_forms {mode:?}")))?;
        let area = if let Some([x, y, u, v]) = crate::content::rect_arg(a, "area")? {
            if marks.is_some() {
                return Err(bad("area prints part of a page, without printer marks: leave out one or the other"));
            }
            let [page] = pages.as_slice() else { return Err(bad("area prints one page: give pages as a single page")) };
            let h = doc.info.pages.get(*page).ok_or_else(|| bad("area's page is not in the document"))?.height as f64;
            Some([x.min(u), h - y.max(v), x.max(u), h - y.min(v)])
        } else {
            None
        };
        let query = printer == Some("default") || matches!(layout, Layout::Booklet { subset: BookletSubset::BothSides, .. });
        let queue = printer.filter(|_| query).and_then(|p| printer_in(spool::printer_queues(), p));
        let queue_name = queue.as_ref().map(|p| p.name.as_str());
        let duplex = job_duplex(a.opt_str("duplex")?.unwrap_or("off"), &layout, || queue_name.and_then(spool::two_sided))?;
        let destination = queue_name.or(printer);
        let (paper, media) = resolve_paper(a.opt_str("paper")?, destination)?;
        let settings = print::Settings { pages, orientation, layout, area, content, raster, paper, crops: vec![] };
        let sizes: Vec<_> = doc.info.pages.iter().map(|p| (p.width as f64, p.height as f64)).collect();
        let sheets = self.printed_sheets(id, &sizes, &settings, marks.as_ref().filter(|_| allows))?;
        let job = destination.map(|queue| spool_job(a, queue, duplex, media.as_deref(), settings.raster.as_ref(), &sheets)).transpose()?;
        let mut response = json!({"pages":settings.pages.len(),"sheets":sheets.len()});
        drop(sheets);
        if allows {
            let effects = self.session.run_document_actions(id, baya_pdf_engine::js::DocumentScriptEvent::WillPrint);
            if !effects.is_empty() {
                response["will_print"] = crate::a11y::form_tools::js_output_json(&effects)
            }
        }
        let output = self.session.print_pdf_marked(id, &settings, marks.as_ref()).map_err(failed)?;
        response["bytes"] = json!(output.len());
        if let Some(color) = settings.raster.as_ref().and_then(|r| r.colour.as_ref()) {
            response["color_management"] =
                json!({"rendering_intent":color.intent.id(),"black_point_compensation":color.black_point,"profile":color.profile.name()})
        }
        if let Some(path) = file {
            write_atomic(&path, &output)?;
            response["path"] = json!(path.to_string_lossy())
        } else if let Some(mut job) = job {
            let gdi = job.printer.as_deref().is_some_and(spool::gdi_driver);
            let payload = baya_pdf_engine::spooler::spooler_copy(output, &mut job, gdi);
            let receipt = spool::submit(&payload, &job).map_err(|why| failed(why.to_string()))?;
            response["job"] = json!(receipt)
        }
        Ok(response)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// #2707: a booklet sets two-sided itself whatever `duplex` asks; a bad name is still an error.
    /// #5772: its both sides leave two-sided to a driver that doesn't take the setting, and only
    /// they look the printer up.
    #[test]
    fn a_booklet_decides_two_sided_itself() {
        let booklet = |subset| Layout::Booklet { subset, binding: Binding::Left, creep: 0.0 };
        let unread = || -> Option<bool> { panic!("the printer's two-sided support is read for nothing") };
        for asked in ["printer", "off", "long-edge", "short-edge"] {
            assert_eq!(job_duplex(asked, &booklet(BookletSubset::BothSides), || Some(true)).ok(), Some(Some(spool::Duplex::ShortEdge)), "{asked}");
            assert_eq!(job_duplex(asked, &booklet(BookletSubset::BothSides), || None).ok(), Some(Some(spool::Duplex::ShortEdge)), "{asked}");
            assert_eq!(job_duplex(asked, &booklet(BookletSubset::BothSides), || Some(false)).ok(), Some(None), "{asked}");
            assert_eq!(job_duplex(asked, &booklet(BookletSubset::FrontOnly), unread).ok(), Some(Some(spool::Duplex::Off)), "{asked}");
            assert_eq!(job_duplex(asked, &booklet(BookletSubset::BackOnly), unread).ok(), Some(Some(spool::Duplex::Off)), "{asked}");
        }
        assert!(job_duplex("sideways", &booklet(BookletSubset::BothSides), || None).is_err());
        assert_eq!(job_duplex("long-edge", &Layout::Size(SizeMode::Fit), unread).ok(), Some(Some(spool::Duplex::LongEdge)), "other layouts keep it");
    }

    /// #5772: a booklet's printer is found by name, or as the default for "default", and only
    /// what the list says about it counts. "default" is found by its name, which the job is sent
    /// to.
    #[test]
    fn a_booklets_printer_comes_from_the_list() {
        let printer = |name: &str, default, two_sided| spool::Printer { name: name.into(), default, two_sided, description: String::new() };
        let list = [printer("Epson", false, Some(false)), printer("Laser", true, Some(true)), printer("Network", false, None)];
        let found = |list: &[spool::Printer], name| printer_in(list.to_vec(), name).map(|p| (p.name, p.two_sided));
        assert_eq!(found(&list, "Epson"), Some(("Epson".into(), Some(false))));
        assert_eq!(found(&list, "Laser"), Some(("Laser".into(), Some(true))));
        assert_eq!(found(&list, "default"), Some(("Laser".into(), Some(true))), "the default printer");
        assert_eq!(found(&list, "Network"), Some(("Network".into(), None)), "the list doesn't say");
        assert_eq!(found(&list, "Gone"), None, "no such printer");
        assert_eq!(found(&list, "epson"), None, "names are exact");
        let default_one_sided = [printer("Epson", true, Some(false)), printer("Laser", false, Some(true))];
        assert_eq!(found(&default_one_sided, "default"), Some(("Epson".into(), Some(false))), "the default printer");
        let without_default = [printer("Epson", false, Some(false))];
        assert_eq!(found(&without_default, "default"), None);
    }

    /// `printer` leaves two-sided to the printer's own default (#2422); cut and stack still asks
    /// for single-sided sheets, and refuses an explicit edge.
    #[test]
    fn duplex_printer_leaves_two_sided_to_the_printer() {
        assert_eq!(duplex("printer", false).ok(), Some(None));
        assert_eq!(duplex("printer", true).ok(), Some(Some(spool::Duplex::Off)));
        assert_eq!(duplex("off", false).ok(), Some(Some(spool::Duplex::Off)));
        assert_eq!(duplex("long-edge", false).ok(), Some(Some(spool::Duplex::LongEdge)));
        assert_eq!(duplex("short-edge", false).ok(), Some(Some(spool::Duplex::ShortEdge)));
        assert!(duplex("long-edge", true).is_err());
        assert!(duplex("sideways", false).is_err());
    }

    /// #2713, #3739: `doc_print` to a printer tells CUPS when every sheet runs landscape, after
    /// the paper, so a landscape sheet is turned onto the portrait paper rather than printed
    /// unrotated and cut off. Portrait and mixed jobs say nothing, and an orientation passed in
    /// `options` stands and isn't sent twice.
    #[test]
    fn printing_landscape_sheets_to_a_printer_asks_cups_to_turn_them() {
        let sheets = |sizes: &[(f64, f64)]| sizes.iter().map(|&size| print::Sheet { size, ..Default::default() }).collect::<Vec<_>>();
        let job = |args: Value, s: &[print::Sheet]| spool_job(&Args(&args), "Office", None, Some("Letter"), None, s).unwrap().options;
        let media = ("media".to_string(), "Letter".to_string());
        let landscape = sheets(&[(792.0, 612.0), (792.0, 612.0)]);
        let turned = if cfg!(windows) { vec![media.clone()] } else { vec![media.clone(), ("orientation-requested".to_string(), "4".to_string())] };
        assert_eq!(job(json!({}), &landscape), turned);
        assert_eq!(job(json!({}), &sheets(&[(612.0, 792.0)])), vec![media.clone()], "portrait sheets");
        assert_eq!(job(json!({}), &sheets(&[(792.0, 612.0), (612.0, 792.0)])), vec![media.clone()], "a job that mixes them");
        let chosen = ("orientation-requested".to_string(), "5".to_string());
        assert_eq!(job(json!({ "options": { "orientation-requested": "5" } }), &landscape), [chosen, media], "the caller's own choice, once");
    }

    /// #7158: a page shown portrait (crop box 400 x 600) inside a landscape media box. The
    /// marks need room above and below it, so the print copy's page grows to the media box's
    /// width and 72 points taller: 800 x 672, landscape. The job to a printer follows the marked
    /// sheet, not the page as the document shows it.
    #[test]
    fn marks_that_turn_a_page_landscape_turn_its_printer_job_too() {
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 800 600] /CropBox [200 0 600 600] >>",
        ];
        let mut pdf = String::from("%PDF-1.7\n");
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
        }
        let xref = pdf.len();
        pdf.push_str("xref\n0 4\n0000000000 65535 f \n");
        for o in offsets {
            pdf.push_str(&format!("{o:010} 00000 n \n"));
        }
        pdf.push_str(&format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"));
        let mut a = Automation::new();
        let id = a.session.open("tall.pdf", None, std::sync::Arc::new(pdf.into_bytes()), None).unwrap();
        let sizes = [(400.0, 600.0)];
        let settings = print::Settings { pages: vec![0], ..Default::default() };
        let marks = PrinterMarks { color_bars: false, page_info: false, bleed: false, ..PrinterMarks::default() };
        let unmarked = a.printed_sheets(id, &sizes, &settings, None).unwrap();
        assert_eq!(print::cups_orientation(&unmarked), None, "the page itself prints portrait");
        let marked = a.printed_sheets(id, &sizes, &settings, Some(&marks)).unwrap();
        let landscape = ("orientation-requested".to_string(), "4".to_string());
        assert_eq!(
            print::cups_orientation(&marked),
            Some(landscape.clone()),
            "the marked sheet runs landscape: {:?}",
            marked.first().map(|s| s.size)
        );
        let job = spool_job(&Args(&json!({})), "Office", None, Some("Letter"), None, &marked).unwrap();
        let media = ("media".to_string(), "Letter".to_string());
        assert_eq!(job.options, if cfg!(windows) { vec![media] } else { vec![media, landscape] });
    }

    /// #3752: `doc_print` to a printer sent no paper, so the queue's default paper stood in for
    /// the one the sheets were laid out on (A4 under Letter sheets on the report's queue).
    #[test]
    fn printing_to_a_printer_feeds_the_laid_out_paper() {
        let job = |args: Value, paper_name: Option<&str>| {
            let (_, media) = resolve_paper(paper_name, None).unwrap();
            spool_job(&Args(&args), "Office", None, media.as_deref(), None, &[]).unwrap()
        };
        let media = |m: &str| ("media".to_string(), m.to_string());
        // US Letter when no paper is asked for, after the driver's own options.
        let letter = job(json!({ "options": { "InputSlot": "Tray3" } }), None);
        assert_eq!(letter.options, [("InputSlot".to_string(), "Tray3".to_string()), media("Letter")]);
        assert_eq!((letter.printer.as_deref(), letter.title.as_str()), (Some("Office"), "User"));
        // Every paper, by its full name, goes out as its own media name.
        for (i, (name, size)) in PAPERS.iter().enumerate() {
            assert_eq!(resolve_paper(Some(name), None).ok(), Some((*size, Some(print::cups_media(i).unwrap().to_string()))), "{name}");
            assert_eq!(job(json!({}), Some(name)).options, print::media_option(i).into_iter().collect::<Vec<_>>(), "{name}");
        }
        // Short forms find the same paper.
        assert_eq!(job(json!({}), Some("letter")).options, [media("Letter")]);
        assert_eq!(job(json!({}), Some("ARCH D")).options, [media("na_arch-d_24x36in")]);
        // Non-preset dimensions and driver papers carry their media selection.
        assert_eq!(job(json!({}), Some("300x500")).options, [media("Custom.300x500")]);
        assert_eq!(job(json!({}), Some("300 x 500 pt")).options, [media("Custom.300x500")]);
        assert_eq!(job(json!({}), Some("300pt x 500pt")).options, [media("Custom.300x500")]);
        assert_eq!(job(json!({}), Some("300 pt x 500 pt")).options, [media("Custom.300x500")]);
        assert_eq!(job(json!({}), Some("Custom.300x500")).options, [media("Custom.300x500")]);
        assert_eq!(job(json!({}), Some("Custom.300x500pt")).options, [media("Custom.300x500")]);

        assert!(matches!(resolve_paper(Some("Quarto"), None), Err(ToolError::InvalidArgs(m)) if m.contains("US Letter")));
        // Every accepted dimension syntax requests the same stock from the queue.
        for (input, size) in [
            ("8.5x14in", (612.0, 1008.0)),
            ("210x297mm", (210.0 * 72.0 / 25.4, 297.0 * 72.0 / 25.4)),
            ("10x15cm", (10.0 * 72.0 / 2.54, 15.0 * 72.0 / 2.54)),
            ("300x500pt", (300.0, 500.0)),
        ] {
            let expected = print::paper_media(None, size);
            let (resolved_size, resolved_media) = resolve_paper(Some(input), None).unwrap();
            assert!((resolved_size.0 - size.0).abs() < 0.01 && (resolved_size.1 - size.1).abs() < 0.01, "{input}");
            assert_eq!(resolved_media.as_deref(), Some(expected.as_str()), "{input}");
            assert_eq!(job(json!({}), Some(input)).options, [media(&expected)], "{input}");
        }
        assert_eq!(spool_job(&Args(&json!({})), "default", None, Some("Letter"), None, &[]).ok().map(|j| j.printer), Some(None));
        assert!(spool_job(&Args(&json!({ "options": { "InputSlot": 3 } })), "Office", None, Some("Letter"), None, &[]).is_err());
    }

    /// #5806: grayscale with Print as image sends grey pictures, so the driver isn't asked for
    /// grayscale, which Microsoft Print to PDF keeps no setting for and the job was refused.
    #[test]
    fn grey_pictures_dont_ask_the_driver_for_grayscale() {
        let grey = print::Raster { dpi: 300.0, grayscale: true, black_only: false, colour: None };
        let colour = print::Raster { dpi: 300.0, grayscale: false, black_only: false, colour: None };
        let job = |args: Value, raster: Option<print::Raster>| {
            spool_job(&Args(&args), "Office", None, Some("Letter"), raster.as_ref(), &[]).unwrap().grayscale
        };
        assert!(job(json!({ "grayscale": true }), None), "vector pages: the driver makes them grey");
        assert!(!job(json!({ "grayscale": true }), Some(grey)), "grey pictures: nothing for the driver to do");
        assert!(job(json!({ "grayscale": true }), Some(colour)), "colour pictures still need the driver");
        assert!(!job(json!({}), None));
    }

    #[test]
    fn a_paper_size_reads_its_numbers_and_needs_a_unit() {
        assert_eq!(paper_size("8.5 x 14 in"), Some((612.0, 1008.0)));
        assert_eq!(paper_size("1e3x1e3pt"), Some((1000.0, 1000.0)));
        for spec in ["0x0mm", "-5x10cm", "5x-10cm", "10x15"] {
            assert_eq!(paper_size(spec), None, "{spec}");
        }
    }

    /// A user-supplied `media` option must not reach the spooler alongside the
    /// laid-out paper's own `media` option: the job carries exactly one `media`
    /// entry, and it is the paper the sheets were laid out on.
    #[test]
    fn spool_job_does_not_duplicate_media_option() {
        let index = 0; // US Letter
        let media_name = print::cups_media(index).unwrap();
        let job =
            spool_job(&Args(&json!({ "options": { "InputSlot": "Tray3", "media": "A4" } })), "Office", None, Some(media_name), None, &[]).unwrap();
        assert_eq!(job.title, "User");
        let media: Vec<&(String, String)> = job.options.iter().filter(|(k, _)| k == "media").collect();
        assert_eq!(media, [print::media_option(index).as_ref().unwrap()]);
        assert!(job.options.contains(&("InputSlot".to_string(), "Tray3".to_string())));
    }
}
