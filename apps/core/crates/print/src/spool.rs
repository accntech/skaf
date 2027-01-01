//! Skaf's native print submission, driver discovery, and CUPS option handling.

use std::borrow::Cow;
#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
use std::collections::{HashMap, HashSet};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::path::Path;
#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
use std::{
    io,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use super::PrintError;

mod cups;
pub use cups::HANDLED_OPTIONS;

pub use craft_print::{
    AUTO_SELECT, Duplex, HAS_PRINTER_PREFERENCES, Printer, PrinterOption, Scaling, apply_queue_defaults, lpstat_command, parse_lpoptions,
    parse_lpstat, parse_lpstat_e, parse_ppd, parse_windows_printers, ppd_text, printers_parsed,
};

/// A queue request. Keep the document path and the OS login out of the default title.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub title: String,
    pub printer: Option<String>,
    pub copies: u32,
    pub collate: bool,
    pub duplex: Option<Duplex>,
    pub scaling: Scaling,
    pub grayscale: bool,
    pub grey_pages: bool,
    pub options: Vec<(String, String)>,
    pub driver_settings: Option<craft_print::DriverSettings>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            title: "User".into(),
            printer: None,
            copies: 1,
            collate: true,
            duplex: None,
            scaling: Scaling::Exact,
            grayscale: false,
            grey_pages: false,
            options: Vec::new(),
            driver_settings: None,
        }
    }
}

impl From<&Job> for craft_print::Job {
    fn from(request: &Job) -> Self {
        Self {
            title: if request.title.trim().is_empty() { "User".into() } else { request.title.clone() },
            printer: request.printer.clone(),
            copies: request.copies,
            collate: request.collate,
            duplex: request.duplex,
            scaling: request.scaling,
            grayscale: request.grayscale,
            grey_pages: request.grey_pages,
            options: request.options.clone(),
            driver_settings: request.driver_settings.clone(),
            windows_route: craft_print::WindowsRoute::default(),
        }
    }
}

pub fn lp_args(job: &Job) -> Vec<String> {
    cups::args(job)
}

#[cfg(any(windows, test))]
mod windows_duplex;

#[cfg(windows)]
pub(crate) const PRINT_DLLS: [&str; 2] = ["windows.data.pdf.dll", "prntvpt.dll"];

#[cfg(all(windows, test))]
thread_local! {
    pub(crate) static SYSTEM32_FOR_TEST: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
    pub(crate) static PRINTER_BACKEND_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(windows)]
pub(crate) fn missing_print_dll_in(system: &std::path::Path) -> Option<&'static str> {
    PRINT_DLLS.into_iter().find(|name| !system.join(name).is_file())
}

fn required_libraries() -> Result<(), PrintError> {
    #[cfg(windows)]
    {
        fn directory() -> Option<std::path::PathBuf> {
            #[cfg(test)]
            if let Some(test) = SYSTEM32_FOR_TEST.with(|directory| directory.borrow().clone()) {
                return Some(test);
            }
            let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir"))?;
            Some(std::path::PathBuf::from(root).join("System32"))
        }
        if let Some(missing) = directory().as_deref().and_then(missing_print_dll_in) {
            return Err(PrintError::Spool(format!("printing needs {missing}, which this Windows installation lacks; use Save as PDF instead")));
        }
    }
    Ok(())
}

/// Serialize calls into the Windows PrintTicket provider, including first use.
#[cfg(windows)]
pub(crate) fn print_ticket_provider() -> std::sync::MutexGuard<'static, ()> {
    static PROVIDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    PROVIDER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn discovery<T: Default>(task: impl FnOnce() -> T) -> T {
    if required_libraries().is_err() {
        return T::default();
    }
    #[cfg(all(windows, test))]
    PRINTER_BACKEND_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
    #[cfg(windows)]
    let _lock = print_ticket_provider();
    task()
}

pub fn printers() -> Vec<Printer> {
    discovery(craft_print::printers)
}

pub fn printer_queues() -> Vec<Printer> {
    if required_libraries().is_err() {
        return Vec::new();
    }
    #[cfg(all(windows, test))]
    PRINTER_BACKEND_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
    craft_print::printer_queues()
}

pub fn xps_driver(printer: &str) -> Option<bool> {
    discovery(|| craft_print::xps_driver(printer))
}

pub fn gdi_driver(printer: &str) -> bool {
    matches!(xps_driver(printer), Some(false))
}

pub fn two_sided(printer: &str) -> Option<bool> {
    discovery(|| craft_print::two_sided(printer))
}

pub fn printer_options(printer: &str) -> Vec<PrinterOption> {
    printer_options_in(printer, "en")
}

pub fn printer_options_in(printer: &str, language: &str) -> Vec<PrinterOption> {
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    {
        printer_options_via_within(printer, Path::new(CUPS_PPD), Command::new("lpoptions"), Duration::from_secs(10), language)
    }
    #[cfg(not(all(unix, not(target_arch = "wasm32"))))]
    {
        let _ = language;
        discovery(|| craft_print::printer_options(printer))
    }
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
const OUTPUT_CAP: usize = 4 << 20;

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
struct Running(Child);

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
fn timed_out(limit: Duration) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, format!("the command did not answer within {limit:?}"))
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn output_within(command: &mut Command, limit: Duration) -> io::Result<Vec<u8>> {
    use std::{
        io::Read,
        os::{fd::OwnedFd, unix::net::UnixStream},
    };
    let (mut read, write) = UnixStream::pair()?;
    read.set_nonblocking(true)?;
    let write = OwnedFd::from(write);
    let mut child = Running(command.stdin(Stdio::null()).stdout(write).stderr(Stdio::null()).spawn()?);
    // Command retains its stdio configuration for future launches.
    command.stdout(Stdio::null());
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    enum OutputPhase {
        Draining,
        WaitingForExit,
    }
    let mut phase = OutputPhase::Draining;
    loop {
        if matches!(phase, OutputPhase::WaitingForExit) && child.0.try_wait()?.is_some() {
            return Ok(bytes);
        }
        let remaining = limit.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(timed_out(limit));
        }
        let poll = remaining.min(Duration::from_millis(10));
        match phase {
            OutputPhase::WaitingForExit => std::thread::sleep(poll),
            OutputPhase::Draining => match read.read(&mut buffer) {
                Ok(0) => phase = OutputPhase::WaitingForExit,
                Ok(count) => bytes.extend_from_slice(&buffer[..count.min(OUTPUT_CAP - bytes.len())]),
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {
                    std::thread::sleep(poll);
                }
                Err(error) => return Err(error),
            },
        }
    }
}

#[cfg(all(not(unix), test))]
pub(crate) fn output_within(command: &mut Command, limit: Duration) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut child = Running(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let mut output = child.0.stdout.take().ok_or_else(|| io::Error::other("command output could not be read"))?;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new().name("skaf-printer-output".into()).spawn(move || {
        let mut bytes = Vec::new();
        let result = (&mut output).take(OUTPUT_CAP as u64).read_to_end(&mut bytes).and_then(|_| io::copy(&mut output, &mut io::sink()));
        let _ = sender.send(result.map(|_| bytes));
    })?;
    let start = Instant::now();
    loop {
        let remaining = limit.saturating_sub(start.elapsed());
        if child.0.try_wait()?.is_some() {
            return receiver.recv_timeout(remaining).map_err(|_| timed_out(limit))?;
        }
        if remaining.is_zero() {
            return Err(timed_out(limit));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
const CUPS_PPD: &str = "/etc/cups/ppd";

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
fn keyword(text: &str, forbidden: &[u8]) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|byte| byte.is_ascii_graphic() && !forbidden.contains(&byte))
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
fn split_label(text: &str) -> (&str, &str) {
    let (key, label) = text.split_once('/').unwrap_or((text, ""));
    let key = key.trim();
    let label = label.trim();
    (key, if label.is_empty() { key } else { label })
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn queue(printer: &str) -> Option<&str> {
    let mut parts = printer.split('/');
    let headline = parts.next()?;
    let allowed = |value: &str| !value.starts_with('-') && !matches!(value, "." | "..") && keyword(value, b"/\\:=\"");
    if !allowed(headline) || parts.next().is_some_and(|name| !allowed(name)) || parts.next().is_some() {
        return None;
    }
    Some(headline)
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn read_ppd(folder: &Path, printer: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    const LIMIT: u64 = 16 << 20;
    let queue = queue(printer)?;
    let path = folder.join(format!("{queue}.ppd"));
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let handle = std::fs::File::open(path).ok()?;
    if !handle.metadata().ok()?.is_file() {
        return None;
    }
    let mut contents = Vec::new();
    handle.take(LIMIT + 1).read_to_end(&mut contents).ok()?;
    (contents.len() as u64 <= LIMIT).then_some(contents)
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn printer_options_via_within(printer: &str, folder: &Path, mut command: Command, limit: Duration, language: &str) -> Vec<PrinterOption> {
    if queue(printer).is_none() {
        return Vec::new();
    }
    let ppd = read_ppd(folder, printer);
    let mut options = ppd.as_ref().map_or_else(Vec::new, |raw| parse_ppd(&ppd_text(raw)));
    if let Ok(answer) = output_within(command.args(["-p", printer, "-l"]), limit) {
        let listing = String::from_utf8_lossy(&answer);
        if options.is_empty() {
            options = choices_from_listing(&listing);
        }
        apply_queue_defaults(&mut options, &parse_lpoptions(&listing));
    } else {
        apply_queue_defaults(&mut options, &parse_lpoptions(""));
    }
    if let Some(ppd) = ppd {
        localize(&mut options, &ppd, language);
    }
    options
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn choices_from_listing(listing: &str) -> Vec<PrinterOption> {
    listing
        .lines()
        .filter_map(|entry| {
            let (title, tokens) = entry.rsplit_once(':')?;
            let (key, label) = split_label(title);
            if !keyword(key, b"/:=\"") || HANDLED_OPTIONS.contains(&key) {
                return None;
            }
            let mut seen = HashSet::new();
            let mut default = None;
            let mut choices = Vec::new();
            for item in tokens.split_whitespace() {
                let selected = item.starts_with('*');
                let (code, title) = split_label(item.trim_start_matches('*'));
                let custom = code.split('.').next().is_some_and(|prefix| prefix.eq_ignore_ascii_case("Custom"));
                if selected {
                    default = Some(if custom || !keyword(code, b"/:=\"") { "" } else { code });
                }
                if !custom && choices.len() < 400 && keyword(code, b"/:=\"") && seen.insert(code) {
                    choices.push((code.to_owned(), title.chars().take(256).collect()));
                }
            }
            let first = choices.first()?.0.as_str();
            Some(PrinterOption {
                key: key.to_owned(),
                label: label.chars().take(256).collect(),
                group: String::new(),
                default: default.unwrap_or(first).to_owned(),
                choices,
            })
        })
        .take(400)
        .collect()
}

#[cfg(any(test, target_os = "macos"))]
pub(crate) fn with_job_info(original: &Job, owner: Option<&str>) -> Job {
    fn sanitized(input: &str) -> String {
        let mut retained = false;
        let mut value: String = input
            .chars()
            .take(64)
            .map(|ch| {
                let valid = ch.is_ascii_graphic() && !matches!(ch, '/' | ':' | '=' | '"' | '\'' | '\\' | '{');
                retained |= valid;
                if valid { ch } else { '_' }
            })
            .collect();
        if !retained || ["true", "false"].iter().any(|boolean| value.eq_ignore_ascii_case(boolean)) {
            value.clear();
            value.push_str("User");
        }
        value
    }
    let mut job = original.clone();
    for (name, value) in
        [("com.apple.print.JobInfo.PMJobName", original.title.as_str()), ("com.apple.print.JobInfo.PMJobOwner", owner.unwrap_or_default())]
    {
        if !job.options.iter().any(|(key, _)| key.eq_ignore_ascii_case(name)) {
            job.options.push((name.to_owned(), sanitized(value)));
        }
    }
    job
}

pub fn submit(pdf: &[u8], job: &Job) -> Result<String, PrintError> {
    submit_with_progress(pdf, job, &mut |_, _| {})
}

pub fn submit_with_progress(pdf: &[u8], job: &Job, notify: &mut dyn FnMut(usize, usize)) -> Result<String, PrintError> {
    required_libraries()?;
    let pdf = spooled_pdf(pdf, super::font_names::RENAME_FOR_SPOOLER);

    #[cfg(windows)]
    let _lock = print_ticket_provider();
    #[cfg(windows)]
    let resolved = windows_duplex::job(job);
    #[cfg(windows)]
    let job = resolved.as_ref();

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    let remapped = with_ppd_media(job, |printer| cups_papers(printer, Path::new(CUPS_PPD)));
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    let job = &remapped;
    #[cfg(target_os = "macos")]
    let named = with_job_info(job, std::env::var("USER").ok().as_deref());
    #[cfg(target_os = "macos")]
    let job = &named;

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    {
        let _ = notify;
        cups::submit(&pdf, job).inspect_err(|error| log::warn!("Print job failed: {error}")).map_err(spool_error)
    }
    #[cfg(not(all(unix, not(target_arch = "wasm32"))))]
    {
        craft_print::submit_with_progress(&pdf, &job.into(), notify).map_err(spool_error)
    }
}

fn spool_error(error: impl std::fmt::Display) -> PrintError {
    PrintError::Spool(error.to_string())
}

pub(crate) fn spooled_pdf(pdf: &[u8], distinct: bool) -> Cow<'_, [u8]> {
    distinct.then(|| super::font_names::distinct(pdf).ok().flatten()).flatten().map_or(Cow::Borrowed(pdf), Cow::Owned)
}

pub fn open_printer_preferences(printer: &str) -> Result<(), PrintError> {
    required_libraries()?;
    craft_print::open_printer_preferences(printer).map_err(spool_error)
}

pub type Paper = (String, (f64, f64));

#[cfg(windows)]
fn device_papers(printer: &str) -> Vec<Paper> {
    use winprint::ticket::{FeatureOptionPack as _, FeatureOptionPackWithPredefined as _};
    let Some(device) = winprint::printer::PrinterDevice::all().ok().and_then(|list| list.into_iter().find(|device| device.name() == printer)) else {
        return Vec::new();
    };
    let Ok(caps) = winprint::ticket::PrintCapabilities::fetch(&device) else { return Vec::new() };
    let mut choices = Vec::<Paper>::new();
    for media in caps.page_media_sizes() {
        let size = media.size();
        let width = size.width_in_micron() as f64 * 72.0 / 25_400.0;
        let height = size.height_in_micron() as f64 * 72.0 / 25_400.0;
        if !(72.0..=14_400.0).contains(&width) || !(72.0..=14_400.0).contains(&height) {
            continue;
        }
        let name = media
            .display_name()
            .map(str::to_owned)
            .or_else(|| media.as_predefined_name().map(|predefined| format!("{predefined:?}")))
            .unwrap_or_else(|| format!("{width:.1} x {height:.1} pt"));
        let dimensions = reported_points((width, height));
        if !choices.iter().any(|(key, size)| *key == name && distance(*size, dimensions, 0.1).is_some()) {
            choices.push((name, dimensions));
        }
    }
    choices
}

#[cfg(windows)]
fn reported_points((width, height): (f64, f64)) -> (f64, f64) {
    ((width * 100.0).round() / 100.0, (height * 100.0).round() / 100.0)
}

#[cfg(windows)]
fn report_paper(papers: &[Paper], size: (f64, f64)) -> Paper {
    let dimensions = reported_points(size);
    let title = papers
        .iter()
        .find_map(|(name, candidate)| {
            (distance(*candidate, dimensions, 1.0).is_some() || distance(*candidate, (dimensions.1, dimensions.0), 1.0).is_some())
                .then(|| name.clone())
        })
        .or_else(|| super::matching_paper(size).map(|index| super::PAPERS[index].0.to_owned()))
        .unwrap_or_default();
    (title, dimensions)
}

pub fn printer_papers(printer: &str) -> Vec<Paper> {
    #[cfg(windows)]
    {
        discovery(|| device_papers(printer))
    }
    #[cfg(not(windows))]
    {
        printer_paper_info(printer).0
    }
}

pub fn printer_default_paper(printer: &str) -> Option<Paper> {
    printer_paper_info(printer).1
}

pub fn printer_paper_info(printer: &str) -> (Vec<Paper>, Option<Paper>) {
    #[cfg(windows)]
    {
        discovery(|| {
            let papers = device_papers(printer);
            let default = craft_print::rgb::default_settings(printer)
                .ok()
                .and_then(|settings| craft_print::rgb::page(printer, Some(&settings)).ok())
                .map(|page| report_paper(&papers, page.paper));
            (papers, default)
        })
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    {
        cups_paper_info_in(printer, Path::new(CUPS_PPD))
    }
    #[cfg(not(any(windows, all(unix, not(target_arch = "wasm32")))))]
    {
        let _ = printer;
        (Vec::new(), None)
    }
}

pub fn show_printer_properties(printer: &str, parent: Option<isize>) -> Result<Option<Paper>, PrintError> {
    required_libraries()?;
    #[cfg(windows)]
    {
        let chosen = craft_print::rgb::settings_dialog(printer, None, parent);
        match chosen {
            Ok(Some(settings)) => {
                let page = craft_print::rgb::page(printer, Some(&settings)).map_err(spool_error)?;
                Ok(Some(report_paper(&printer_papers(printer), page.paper)))
            }
            Ok(None) => Ok(None),
            Err(_) => open_printer_preferences(printer).map(|_| None),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (printer, parent);
        Ok(None)
    }
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PpdPaper {
    pub key: String,
    pub label: String,
    pub size: (f64, f64),
    pub default: bool,
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn cups_papers(printer: &str, folder: &Path) -> Vec<PpdPaper> {
    read_ppd(folder, printer).map_or_else(Vec::new, |raw| parse_ppd_papers(&ppd_text(&raw)))
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn cups_paper_info_in(printer: &str, folder: &Path) -> (Vec<Paper>, Option<Paper>) {
    let incoming = cups_papers(printer, folder);
    let mut papers = Vec::with_capacity(incoming.len());
    let mut default = None;
    for paper in incoming {
        let record = (paper.label, paper.size);
        if paper.default && default.is_none() {
            default = Some(record.clone());
        }
        papers.push(record);
    }
    (papers, default)
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
pub(crate) fn parse_ppd_papers(ppd: &str) -> Vec<PpdPaper> {
    let filter = |name| keyword(name, b"/:=\"'\\,");
    let mut names = HashMap::new();
    let mut dimensions = Vec::new();
    let mut unique = HashSet::new();
    let mut default = None;
    for line in ppd.lines() {
        let Some((prefix, value)) = line.split_once(':') else { continue };
        if prefix == "*DefaultPageSize" {
            if default.is_none() && filter(value.trim()) {
                default = Some(value.trim());
            }
            continue;
        }
        let Some((kind, name)) = prefix.split_once(' ') else { continue };
        let (key, label) = split_label(name);
        if !filter(key) {
            continue;
        }
        match kind {
            "*PageSize" if key != label => {
                names.entry(key).or_insert(label);
            }
            "*PaperDimension" if dimensions.len() < 400 && !key.starts_with("Custom") => {
                let mut tokens = value.trim().trim_matches('"').split_whitespace();
                let parse = |part: Option<&str>| part.and_then(|word| word.parse::<f64>().ok());
                if let (Some(w), Some(h)) = (parse(tokens.next()), parse(tokens.next()))
                    && [w, h].into_iter().all(|side| (1.0..=14_400.0).contains(&side))
                    && unique.insert(key)
                {
                    dimensions.push((key, label, (w, h)));
                }
            }
            _ => {}
        }
    }
    dimensions
        .into_iter()
        .map(|(key, label, size)| {
            let label = if label == key {
                names.get(key).map(|&name| name.to_owned()).unwrap_or_else(|| format_ppd_label(key, size))
            } else {
                label.to_owned()
            };
            PpdPaper { key: key.to_owned(), label, size, default: default == Some(key) }
        })
        .collect()
}

/// Turn an untranslated CUPS/AirPrint PPD media keyword into a readable label.
pub fn format_ppd_label(key: &str, size: (f64, f64)) -> String {
    let (base, variant) = match key.rsplit_once('.') {
        Some((prefix, suffix)) if !prefix.is_empty() => match suffix.to_ascii_lowercase().as_str() {
            "fullbleed" | "borderless" | "fb" => (prefix, Some("Borderless")),
            "transverse" => (prefix, Some("Transverse")),
            "smallmargins" => (prefix, Some("Small margins")),
            "extra" => (prefix, Some("Extra")),
            "duplex" => (prefix, Some("Duplex")),
            _ => (key, None),
        },
        _ => (key, None),
    };
    let name = format_ppd_base(base, size);
    match variant {
        Some(variant) => format!("{name} ({variant})"),
        None => name,
    }
}

fn format_ppd_base(base: &str, size: (f64, f64)) -> String {
    let known = match base.to_ascii_lowercase().as_str() {
        "letter" => Some("US Letter"),
        "legal" => Some("US Legal"),
        "tabloid" => Some("Tabloid"),
        "ledger" => Some("Ledger"),
        "executive" => Some("Executive"),
        "statement" => Some("Statement"),
        "folio" => Some("Folio"),
        "fanfoldgermanlegal" => Some("Folio (8.5 × 13 in)"),
        "fanfoldus" => Some("US Fanfold"),
        "superb" => Some("Super B"),
        "postcard" => Some("Postcard"),
        "doublepostcard" | "doublepostcardrotated" => Some("Double Postcard"),
        "env10" | "comm10" | "com10" => Some("Envelope #10"),
        "env9" => Some("Envelope #9"),
        "envmonarch" | "monarch" => Some("Envelope Monarch"),
        "envdl" | "dl" => Some("Envelope DL"),
        "envc5" | "c5" => Some("Envelope C5"),
        "envc6" | "c6" => Some("Envelope C6"),
        "envb5" => Some("Envelope B5"),
        "envpersonal" => Some("Envelope Personal"),
        "envchou3" => Some("Envelope Chou 3"),
        "envchou4" => Some("Envelope Chou 4"),
        "envyou4" => Some("Envelope You 4"),
        "isob4" => Some("ISO B4"),
        "isob5" => Some("ISO B5"),
        "isob6" => Some("ISO B6"),
        "jisb4" => Some("JIS B4"),
        "jisb5" => Some("JIS B5"),
        "jisb6" => Some("JIS B6"),
        "archa" => Some("ARCH A"),
        "archb" => Some("ARCH B"),
        "archc" => Some("ARCH C"),
        "archd" => Some("ARCH D"),
        "arche" => Some("ARCH E"),
        "arche1" => Some("ARCH E1"),
        _ => None,
    };
    if let Some(known) = known {
        return known.to_owned();
    }
    if let Some(formatted) = format_dimension_keyword(base, size) {
        return formatted;
    }
    if let Some((_, dims)) = base.rsplit_once('_')
        && base.matches('_').count() >= 2
        && let Some(formatted) = format_dimension_keyword(dims, size)
    {
        return formatted;
    }
    base.to_owned()
}

fn format_dimension_keyword(text: &str, size: (f64, f64)) -> Option<String> {
    let (body, unit) = if let Some(body) = text.strip_suffix("mm").or_else(|| text.strip_suffix("MM")) {
        (body, Some("mm"))
    } else if let Some(body) = text.strip_suffix("in").or_else(|| text.strip_suffix("IN")) {
        (body, Some("in"))
    } else {
        (text, None)
    };
    let (raw_w, raw_h) = body.split_once(['x', 'X'])?;
    let w = raw_w.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0)?;
    let h = raw_h.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0)?;
    let unit = unit.or_else(|| {
        let matches_unit = |factor: f64| {
            let candidate = (w * factor, h * factor);
            distance(candidate, size, 2.0).is_some() || distance((candidate.1, candidate.0), size, 2.0).is_some()
        };
        if matches_unit(72.0) {
            Some("in")
        } else if matches_unit(72.0 / 25.4) {
            Some("mm")
        } else {
            None
        }
    });
    match unit {
        Some(unit) => Some(format!("{raw_w} × {raw_h} {unit}")),
        None => Some(format!("{raw_w} × {raw_h}")),
    }
}

fn distance(a: (f64, f64), b: (f64, f64), threshold: f64) -> Option<f64> {
    let (x, y) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
    (x <= threshold && y <= threshold).then_some(x + y)
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
pub(crate) fn ppd_paper_of_size(papers: &[PpdPaper], (w, h): (f64, f64)) -> Option<&PpdPaper> {
    for target in [(w, h), (h, w)] {
        if let Some(paper) = papers.iter().find(|paper| distance(paper.size, target, 0.5).is_some()) {
            return Some(paper);
        }
    }
    None
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
pub(crate) fn ppd_paper_near_size(papers: &[PpdPaper], (w, h): (f64, f64)) -> Option<&PpdPaper> {
    let mut best: Option<(f64, &PpdPaper)> = None;
    for target in [(w, h), (h, w)] {
        for paper in papers {
            if let Some(score) = distance(paper.size, target, 5.0)
                && best.is_none_or(|(current, _)| score < current)
            {
                best = Some((score, paper));
            }
        }
    }
    best.map(|(_, paper)| paper)
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
fn read_size(text: &str, separator: char, units: f64) -> Option<(f64, f64)> {
    let (w, h) = text.split_once(separator)?;
    let parse = |side: &str| side.parse::<f64>().ok().map(|number| number * units).filter(|number| number.is_finite() && *number > 0.0);
    Some((parse(w)?, parse(h)?))
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
pub(crate) fn nominal_media_size(name: &str) -> Option<(f64, f64)> {
    if let Some((_, (_, size))) =
        super::PAPERS.iter().enumerate().find(|(index, _)| super::cups_media(*index).is_some_and(|media| media.eq_ignore_ascii_case(name)))
    {
        return Some(*size);
    }
    if let Some(points) = name.strip_prefix('w').and_then(|dims| read_size(dims, 'h', 1.0)) {
        return Some(points);
    }
    let (standard, dims) = name.rsplit_once('_')?;
    if !standard.contains('_') {
        return None;
    }
    if let Some(inches) = dims.strip_suffix("in") { read_size(inches, 'x', 72.0) } else { read_size(dims.strip_suffix("mm")?, 'x', 72.0 / 25.4) }
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
pub(crate) fn with_ppd_media(original: &Job, list: impl FnOnce(&str) -> Vec<PpdPaper>) -> Job {
    let mut job = original.clone();
    let Some(printer) = original.printer.as_deref() else { return job };
    let Some((_, media)) = job.options.iter_mut().rfind(|(key, _)| key.eq_ignore_ascii_case("media")) else { return job };
    let candidates = list(printer);
    if candidates.iter().any(|item| item.key == *media) {
        return job;
    }
    let matched = candidates.iter().find(|paper| paper.label == *media).or_else(|| {
        let custom = media.strip_prefix("Custom.").and_then(|dims| read_size(dims, 'x', 1.0));
        custom
            .and_then(|size| ppd_paper_of_size(&candidates, size))
            .or_else(|| nominal_media_size(media).and_then(|size| ppd_paper_near_size(&candidates, size)))
    });
    if let Some(paper) = matched {
        media.clone_from(&paper.key);
    }
    job
}

#[cfg(any(test, all(unix, not(target_arch = "wasm32"))))]
pub(crate) fn localize(options: &mut [PrinterOption], ppd: &[u8], language: &str) {
    let lower = language.to_ascii_lowercase();
    let mut parts = lower.split(['_', '-']).filter(|fragment| !fragment.is_empty());
    let Some(language) = parts.next() else { return };
    let region = match (language, parts.next()) {
        ("zh", Some("hans")) => Some("CN".into()),
        ("zh", Some("hant")) => Some("TW".into()),
        (_, Some(region)) if region.len() == 2 => Some(region.to_ascii_uppercase()),
        _ => None,
    };
    let qualified = region.map(|region| format!("{language}_{region}"));
    let mut groups = HashMap::new();
    let mut translations = HashMap::new();
    let mut known = HashSet::new();
    for line in ppd.split(|&byte| byte == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else { continue };
        if let Some(group) = line.strip_prefix("*OpenGroup:")
            && let Some((key, label)) = group.split_once('/')
        {
            groups.insert(label.trim(), key.trim());
        }
        let Some((locale, specification)) = line.strip_prefix('*').and_then(|line| line.split_once('.')) else { continue };
        if locale != language && qualified.as_deref() != Some(locale) {
            continue;
        }
        known.insert(locale);
        if let Some((main, value)) = specification.split_once(' ')
            && let Some((key, text)) = value.split_once(':').and_then(|(title, _)| title.split_once('/'))
            && !text.trim().is_empty()
        {
            translations.insert((locale, main, key.trim()), text.trim());
        }
    }
    let locale = qualified.as_deref().filter(|locale| known.contains(locale)).unwrap_or(language);
    if locale == "en" {
        return;
    }
    for option in options {
        if let Some(&label) = translations.get(&(locale, "Translation", option.key.as_str())) {
            option.label = label.to_owned();
        }
        if let Some(label) = groups.get(option.group.as_str()).and_then(|&key| translations.get(&(locale, "Translation", key))) {
            option.group = (*label).to_owned();
        }
        for (key, label) in &mut option.choices {
            if let Some(&translation) = translations.get(&(locale, option.key.as_str(), key.as_str())) {
                *label = translation.to_owned();
            }
        }
    }
}
