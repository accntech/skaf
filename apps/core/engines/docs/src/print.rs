//! Logical pages, sheet placement and PDF printing. Keep requested ranges
//! compressed until parity, copy count and the output limit have been checked.
use crate::{CmdError, Session, p};
use layout::DocLayout;
pub use pdf_export::imposition::{Imposition, Sheet};
use pdf_export::{PdfOptions, export_layout};
use serde_json::{Value, json};
use std::ops::Range;

pub const MAX_PRINT_PAGES: usize = 5000;
pub const MAX_COPIES: u32 = 999;
pub const MAX_SPEC_CHARS: usize = 500;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PrintPlan<Pages = Vec<usize>> {
    /// Page indices in output order, including all copies.
    pub pages: Pages,
    repeats: std::num::NonZeroU32,
}

impl<Pages: AsRef<[usize]>> PrintPlan<Pages> {
    pub fn copies(&self) -> u32 {
        self.repeats.get()
    }

    pub fn chosen(&self) -> usize {
        self.pages.as_ref().len() / self.repeats.get() as usize
    }
}

fn interval(item: &str, total: usize) -> Result<Range<usize>, String> {
    let invalid = || format!("Expected a page number or range such as 3-7 instead of `{item}`");
    let page = |part: &str| -> Result<usize, String> {
        if part.bytes().any(|b| !b.is_ascii_digit()) {
            return Err(invalid());
        }
        let n = part.parse::<usize>().map_err(|_| invalid())?;
        if !(1..=total).contains(&n) {
            let noun = if total == 1 { "page" } else { "pages" };
            return Err(format!("page {n} doesn't exist; the document has {total} {noun}"));
        }
        Ok(n)
    };
    let Some((left, right)) = item.split_once('-') else {
        let one = page(item)?;
        return Ok(one - 1..one);
    };
    if left.is_empty() && right.is_empty() {
        return Err(invalid());
    }
    let start = if left.is_empty() { 0 } else { page(left)? - 1 };
    let end = if right.is_empty() { total } else { page(right)? };
    if start >= end {
        return Err(format!("`{item}` runs backwards"));
    }
    Ok(start..end)
}

fn intervals(input: &str, total: usize) -> Result<Vec<Range<usize>>, String> {
    if input.chars().nth(MAX_SPEC_CHARS).is_some() {
        return Err("Shorten the page range".into());
    }
    if total == 0 {
        return Err("This document contains no pages".into());
    }
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let mut spans = compact.split([',', ';']).filter(|term| !term.is_empty()).map(|term| interval(term, total)).collect::<Result<Vec<_>, _>>()?;
    if spans.is_empty() {
        return Err("Enter page numbers or ranges such as 2, 4-6".into());
    }
    spans.sort_unstable_by_key(|r| r.start);
    spans.dedup_by(|right, left| {
        if right.start > left.end {
            return false;
        }
        left.end = left.end.max(right.end);
        true
    });
    Ok(spans)
}

fn materialize(mut spans: Vec<Range<usize>>, parity: Option<usize>, copies: u32) -> Result<Vec<usize>, String> {
    let step = if parity.is_some() { 2 } else { 1 };
    let mut chosen = 0;
    for range in &mut spans {
        if range.start < range.end && parity.is_some_and(|side| range.start % 2 != side) {
            range.start += 1
        }
        chosen += range.len().div_ceil(step);
    }
    if chosen == 0 {
        return Err("No pages match the print settings".into());
    }
    if chosen > MAX_PRINT_PAGES / copies as usize {
        return Err(format!("Printing {copies} copies of {chosen} pages exceeds the limit of {MAX_PRINT_PAGES} pages per job"));
    }
    let mut indices = Vec::with_capacity(chosen);
    for span in spans {
        indices.extend(span.step_by(step))
    }
    Ok(indices)
}

/// Translate a one-based range expression into distinct page indices in
/// document order. Open-ended ranges include the specified endpoint.
pub fn parse_page_range(spec: &str, total: usize) -> Result<Vec<usize>, String> {
    materialize(intervals(spec, total)?, None, 1)
}

struct Job {
    indices: Vec<usize>,
    copies: u32,
    collated: bool,
}

impl Job {
    fn select(v: &Value, total: usize, current: (usize, usize), preview: bool) -> Result<Self, CmdError> {
        let custom = p::str(v, "pages").filter(|t| !t.trim().is_empty());
        let mode = p::str(v, "range").unwrap_or(if custom.is_some() { "custom" } else { "all" });
        let first = current.0.min(total.saturating_sub(1));
        let spans = match mode {
            "custom" => intervals(custom.unwrap_or_default(), total).map_err(CmdError::Params)?,
            "selection" | "current" | "all" => {
                let range = match mode {
                    "selection" => first..current.1.max(first).saturating_add(1).min(total),
                    "current" => first..(first + 1).min(total),
                    _ => 0..total,
                };
                std::iter::once(range).collect()
            }
            unknown => return Err(CmdError::Params(format!("unknown range `{unknown}`; use all, current, selection or custom"))),
        };
        let side = match p::str(v, "parity") {
            Some("even") => Some(1),
            Some("odd") => Some(0),
            Some("all") | None => None,
            Some(value) => return Err(CmdError::Params(format!("unknown parity `{value}`; use all, odd or even"))),
        };
        let copies = if preview { 1 } else { p::u64(v, "copies").unwrap_or(1).clamp(1, MAX_COPIES.into()) as u32 };
        let indices = materialize(spans, side, copies).map_err(CmdError::Params)?;
        Ok(Self { indices, copies, collated: p::bool(v, "collate") != Some(false) })
    }

    fn finish(self) -> PrintPlan {
        let repeats = std::num::NonZeroU32::new(self.copies).unwrap_or(std::num::NonZeroU32::MIN);
        let copies = repeats.get();
        let chosen = self.indices.len();
        let pages = if copies == 1 {
            self.indices
        } else if self.collated {
            self.indices.repeat(copies as usize)
        } else {
            let mut output = Vec::with_capacity(chosen * copies as usize);
            for page in self.indices {
                output.extend(std::iter::repeat_n(page, copies as usize))
            }
            output
        };
        PrintPlan { pages, repeats }
    }
}

pub fn plan(v: &Value, total: usize, current: (usize, usize)) -> Result<PrintPlan, CmdError> {
    Job::select(v, total, current, false).map(Job::finish)
}

pub fn paper(v: &Value) -> Result<Option<(&'static str, f32, f32)>, CmdError> {
    let Some(raw) = v.get("paper").filter(|p| !p.is_null()) else { return Ok(None) };
    let name = raw.as_str().ok_or_else(|| CmdError::Params("Use a named paper size or none".into()))?.trim();
    if ["", "document", "none"].iter().any(|s| name.eq_ignore_ascii_case(s)) {
        return Ok(None);
    }
    if let Some(size) = units::paper_by_name(name) {
        return Ok(Some(size));
    }
    let choices = units::PAPER_SIZES.iter().map(|entry| entry.0).collect::<Vec<_>>().join(", ");
    let excerpt: String = name.chars().take(40).collect();
    Err(CmdError::Params(format!("unknown paper `{excerpt}`; use none or one of {choices}")))
}

pub fn imposition(v: &Value) -> Result<Imposition, CmdError> {
    let Some(value) = v.get("pagesPerSheet") else { return Ok(Imposition::Single) };
    match (value.as_str(), value.as_u64()) {
        (_, Some(1)) => Ok(Imposition::Single),
        (_, Some(count @ (2 | 4 | 6 | 9 | 16))) => Ok(Imposition::NUp(count as u8)),
        (Some(label @ ("booklet" | "bookletReverse")), _) => Ok(Imposition::Booklet { reverse: label.ends_with("Reverse") }),
        _ => Err(CmdError::Params("Set pagesPerSheet to 1, 2, 4, 6, 9, 16, booklet or bookletReverse".into())),
    }
}
fn dimensions(v: &Value, mode: Imposition, layout: &DocLayout, job: &Job) -> Result<Option<(f32, f32)>, CmdError> {
    let requested = if let Some(array) = v.get("paper").and_then(Value::as_array) {
        let bad = || CmdError::Params("Set paper to [width, height] with each side between 1 and 14400 points".into());
        let [w, h] = array.as_slice() else { return Err(bad()) };
        let points = |n: &Value| n.as_f64().filter(|size| (1.0..=14400.).contains(size)).map(|size| size as f32).ok_or_else(bad);
        Some((points(w)?, points(h)?))
    } else {
        paper(v)?.map(|(_, w, h)| (w, h))
    };
    if mode == Imposition::Single {
        return Ok(requested);
    }
    let Some((w, h)) = requested.or_else(|| {
        let source = layout.pages.get(*job.indices.first()?)?;
        Some((source.w - source.markup, source.h))
    }) else {
        return Ok(None);
    };
    match p::str(v, "orientation") {
        None | Some("auto") => Ok(requested),
        Some("landscape") => Ok(Some((w.max(h), w.min(h)))),
        Some("portrait") => Ok(Some((w.min(h), w.max(h)))),
        _ => Err(CmdError::Params("Choose auto, portrait or landscape for orientation".into())),
    }
}
fn validate(v: &Value) -> Result<(), CmdError> {
    if v.is_object() { Ok(()) } else { Err(CmdError::Params("Supply print settings as an object".into())) }
}
impl From<pdf_export::PdfError> for CmdError {
    fn from(error: pdf_export::PdfError) -> Self {
        Self::Failed(error.to_string())
    }
}

pub fn sheets(v: &Value, layout: &DocLayout, current: (usize, usize)) -> Result<Vec<Sheet>, CmdError> {
    validate(v)?;
    let job = Job::select(v, layout.pages.len(), current, true)?;
    let mode = imposition(v)?;
    let size = dimensions(v, mode, layout, &job)?;
    mode.sheets(layout, &job.indices, size).map_err(Into::into)
}
impl Session {
    pub fn current_pages(&self, layout: &DocLayout) -> (usize, usize) {
        let (start, end) = self.sel.ordered();
        let page = |p: &document::Pos| layout.caret_on(p, self.page_hint).map(|hit| hit.page);
        let left = page(&start).unwrap_or_default();
        (left, page(&end).unwrap_or(left).max(left))
    }
    pub fn print_pdf(&self, v: &Value) -> Result<(Vec<u8>, PrintPlan), CmdError> {
        self.render_job(v, true, false)
    }
    /// Render for the desktop Save as PDF flow, with Word-compatible selection metrics.
    pub fn print_pdf_with_word_metrics(&self, v: &Value) -> Result<(Vec<u8>, PrintPlan), CmdError> {
        self.render_job(v, true, true)
    }
    pub fn print_job_pdf(&self, v: &Value) -> Result<(Vec<u8>, PrintPlan), CmdError> {
        self.render_job(v, false, false)
    }
    fn render_job(&self, v: &Value, links: bool, word_line_metrics: bool) -> Result<(Vec<u8>, PrintPlan), CmdError> {
        validate(v)?;
        let mode = imposition(v)?;
        let options = crate::cmd::file::export_options(self, v);
        let prepared = crate::cmd::references::output_fields(&self.doc);
        let doc = prepared.as_ref().unwrap_or(&self.doc);
        let layout = self.output_layout_of(doc, options.markup, !options.markup);
        let mut job = Job::select(v, layout.pages.len(), self.current_pages(&layout), false)?;
        let size = dimensions(v, mode, &layout, &job)?;
        let mut config = PdfOptions {
            links,
            word_line_metrics,
            paper: size,
            imposition: mode,
            numeral: options.numeral,
            sheet_collate: job.collated,
            sheet_copies: job.copies,
            pages: Some(std::mem::take(&mut job.indices)),
            comments: options.comments,
            include_markup: options.markup,
            tagged: job.copies == 1,
            revisions: options.revisions,
            compress: p::bool(v, "compress") != Some(false),
            ..PdfOptions::default()
        };
        let pdf = export_layout(&crate::io_ext::pdf_document(doc), &layout, &config)?;
        job.indices = config.pages.take().unwrap_or_default();
        Ok((pdf, job.finish()))
    }
}

pub(crate) fn print_pdf_to_file(s: &mut Session, v: &Value) -> Result<Value, CmdError> {
    let mut target = p::req_str(v, "path")?.to_owned();
    if !target.as_bytes().last_chunk::<4>().is_some_and(|ext| ext.eq_ignore_ascii_case(b".pdf")) {
        target.push_str(".pdf")
    }
    let (file, info) = s.print_pdf(v)?;
    #[cfg(not(target_arch = "wasm32"))]
    crate::io::write_file(&target, &file).map_err(CmdError::Failed)?;
    Ok(json!({"bytes":file.len(),"path":target,"pages":info.pages.len(),"copies":info.copies(),"chosen":info.chosen()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Session {
        Session::new(crate::sample::sample_document())
    }
    fn media(pdf: &[u8]) -> Vec<(i32, i32)> {
        String::from_utf8_lossy(pdf)
            .split("/MediaBox[")
            .skip(1)
            .map(|box_text| {
                let values = box_text.split_once(']').unwrap().0;
                let mut dims = values.split_whitespace().skip(2).map(|n| n.parse::<f32>().unwrap().round() as i32);
                (dims.next().unwrap(), dims.next().unwrap())
            })
            .collect()
    }
    #[test]
    fn range_union_is_sorted_and_unique() {
        for (input, expected) in [
            ("5; 1-2, 2", vec![0, 1, 4]),
            ("4-", vec![3, 4, 5]),
            ("-2", vec![0, 1]),
            ("1-3, 5", vec![0, 1, 2, 4]),
            ("1-3; 2-5,3-", vec![0, 1, 2, 3, 4, 5]),
        ] {
            assert_eq!(parse_page_range(input, 6).unwrap(), expected);
        }
        for bad in ["7", "0", "+2-+4", "+3", "1-+3", "1-2-3", "a", "3-1", "", "-", " , ", "1..3", "99999999999999999999999", &"1,".repeat(400)] {
            assert!(parse_page_range(bad, 6).is_err(), "{bad}");
        }
        assert!(parse_page_range("1", 0).is_err());
    }
    #[test]
    fn sparse_ranges_do_not_allocate_for_skipped_pages() {
        let spec = format!("1,{}", usize::MAX);
        assert_eq!(parse_page_range(&spec, usize::MAX).unwrap(), [0, usize::MAX - 1]);
        assert!(plan(&json!({}), usize::MAX, (0, 0)).is_err());
        assert!(parse_page_range("2-", usize::MAX).is_err());
        let half = plan(&json!({"pages":"1-10000","parity":"even"}), usize::MAX, (0, 0)).unwrap();
        assert_eq!(half.chosen(), 5000);
        assert_eq!(half.pages.last(), Some(&9999));
    }
    #[test]
    fn copy_expansion_runs_after_page_selection() {
        for (args, expected) in [
            (json!({}), (0..6).collect::<Vec<_>>()),
            (json!({"range":"current"}), vec![2]),
            (json!({"range":"selection"}), vec![2, 3]),
            (json!({"parity":"even"}), vec![1, 3, 5]),
            (json!({"copies":2,"pages":"2-4"}), vec![1, 2, 3, 1, 2, 3]),
            (json!({"collate":false,"pages":"2-3","copies":2}), vec![1, 1, 2, 2]),
            (json!({"range":"current","copies":-5}), vec![2]),
            (json!({"range":"current","copies":1e12}), vec![2; MAX_COPIES as usize]),
        ] {
            assert_eq!(plan(&args, 6, (2, 3)).unwrap().pages, expected)
        }
        for args in [json!({"range":"custom"}), json!({"range":"everything"}), json!({"parity":"even","range":"current"}), json!({"copies":999})] {
            assert!(plan(&args, 600, (2, 3)).is_err())
        }
    }

    #[test]
    fn only_selected_pages_are_rendered() {
        let mut session = sample();
        let entire = session.print_pdf(&json!({})).unwrap().0;
        let (current, info) = session.print_pdf(&json!({"copies":2,"range":"current"})).unwrap();
        assert_eq!(info.pages.len(), 2);
        assert_eq!(media(&current).len(), 2);
        assert!([&current, &entire].into_iter().all(|file| file.starts_with(b"%PDF")));
        if session.export_layout().pages.len() > 2 {
            assert!(current.len() < entire.len())
        }
        assert!(session.print_pdf(&json!({"pages":"9999"})).is_err());
        assert!(session.run("file.printPdf", &json!({})).is_err());
    }

    #[test]
    fn printer_output_omits_annotations_and_export_preserves_them() {
        let mut session = Session::new(document::Document::new());
        session.run("insert.link", &json!({"url":"https://example.org/guide","text":"Guide"})).unwrap();
        let check = |pdf: &[u8]| {
            let raw = String::from_utf8_lossy(pdf);
            assert!(raw.contains("/Annots") && raw.contains("/Link"))
        };
        check(&export_layout(&session.doc, &session.export_layout(), &PdfOptions::default()).unwrap());
        for settings in [json!({"markup":true}), json!({"paper":"A4"}), json!({})] {
            let physical = session.print_job_pdf(&settings).unwrap().0;
            assert!(!String::from_utf8_lossy(&physical).contains("/Annots"));
            check(&session.print_pdf(&settings).unwrap().0);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("linked.PDF");
            session.run("file.printPdf", &json!({"path":target})).unwrap();
            check(&std::fs::read(target).unwrap());
        }
    }

    #[test]
    fn scaling_does_not_resize_the_source() {
        let session = sample();
        let initial = || (session.doc.last_section.page_w, session.doc.last_section.page_h, session.rev());
        let saved = initial();
        let original = (saved.0.round() as i32, saved.1.round() as i32);
        let actual = |paper| media(&session.print_pdf(&json!({"paper":paper,"range":"current"})).unwrap().0);
        for choice in [Value::Null, json!("Document"), json!("none"), json!("")] {
            assert_eq!(actual(choice), [original]);
        }
        assert_eq!(media(&session.print_pdf(&json!({"range":"current"})).unwrap().0), [original]);
        for (name, dims) in
            [(json!("letter"), (612, 792)), (json!("Legal"), (612, 1008)), (json!("A4"), (595, 842)), (json!([421.0, 639.0]), (421, 639))]
        {
            assert_eq!(actual(name), [dims]);
        }
        for paper in [json!(5), json!("Quarto"), json!("x".repeat(10000)), json!({"w":1}), json!([421.]), json!([0, 639]), json!([421, 14401])] {
            assert!(session.print_pdf(&json!({"paper":paper})).is_err())
        }
        assert_eq!(initial(), saved)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pdf_output_respects_the_automation_write_scope() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("allowed");
        let adjacent = folder.path().join("allowed-more");
        for path in [&root, &adjacent] {
            std::fs::create_dir(path).unwrap()
        }
        let scope = crate::file_access::AutomationRoots::new(None, Some(&root)).unwrap();
        let mut session = sample();
        let mut save = |folder: &std::path::Path| session.run("file.printPdf", &json!({"path":folder.join("copy")}));
        crate::file_access::confine(scope.as_ref(), || {
            assert!(save(&adjacent).unwrap_err().to_string().contains("outside the write root"));
            save(&root).unwrap();
        });
        assert!(!adjacent.join("copy.pdf").exists());
        assert!(std::fs::read(root.join("copy.pdf")).unwrap().starts_with(b"%PDF"));
        save(&adjacent).unwrap();
        assert!(adjacent.join("copy.pdf").is_file());
    }

    #[test]
    fn previews_show_one_set_of_sheets_and_export_counts_copies() {
        let doc = document::Document::from_text("I\x0cII\x0cIII\x0cIV\x0cV");
        let session = Session::new(doc);
        let snapshot = || (session.dirty, session.rev(), session.sel.clone(), serde_json::to_value(&session.doc).unwrap());
        let initial = snapshot();
        let layout = session.export_layout();
        for (value, n) in
            [(json!(2), 3), (json!(4), 2), (json!(6), 1), (json!(9), 1), (json!(16), 1), (json!("booklet"), 4), (json!("bookletReverse"), 4)]
        {
            let options = json!({"copies":2,"pagesPerSheet":value});
            assert_eq!(sheets(&options, &layout, session.current_pages(&layout)).unwrap().len(), n);
            let (pdf, info) = session.print_pdf(&options).unwrap();
            assert_eq!(info.copies(), 2);
            assert_eq!(media(&pdf).len(), 2 * n);
        }
        for mode in [json!(-1), json!(0), json!(3), json!(1.5), json!(true), Value::Null, json!({}), json!("2"), json!("x".repeat(10000))] {
            assert!(session.print_pdf(&json!({"pagesPerSheet":mode})).is_err())
        }
        for args in [json!(false), json!([]), Value::Null] {
            assert!(session.print_pdf(&args).is_err())
        }
        assert_eq!(snapshot(), initial);
    }
}
