use super::options::{
    COMBINE_OPTIONS, EXTRACT_OPTIONS, INFO_OPTIONS, RENDER_OPTIONS, SPLIT_OPTIONS, TEXT_OPTIONS,
    can_be_path_value, needs_value, positional, validate_options, value_of_flag,
};
use super::{
    Arc, CliError, ImageFormat, Path, PathBuf, RenderRequest, RequestKind, Write, stdout_line,
};

use baya_pdf_engine::{PreparedDocument, Session, input};

pub(crate) fn read(path: &str) -> Result<Arc<Vec<u8>>, String> {
    input::read(path)
        .map(Arc::new)
        .map_err(|e| format!("{path}: {e}"))
}

pub(crate) fn prepare(path: &str, password: Option<&str>) -> Result<PreparedDocument, String> {
    Session::new()
        .prepare_open(path, None, read(path)?, password)
        .map_err(|e| format!("{path}: {e}"))
}

/// `info FILE`: a JSON summary of the document as the app opens it (pages, fields, metadata, the
/// standards it declares, and the notes about damage repaired while opening it), with none of
/// its scripts run.
pub(crate) fn info(args: &[String]) -> Result<(), CliError> {
    validate_options("info", args, INFO_OPTIONS)?;
    let path = *positional(args, INFO_OPTIONS)
        .first()
        .ok_or("info: missing file")?;
    let password = value_of_flag("info", args, INFO_OPTIONS, "--password")?;
    let prepared = prepare(path, password)?;
    let doc = prepared.document();
    let info = &doc.info;
    let xfa_layout = doc
        .xfa
        .as_ref()
        .filter(|_| info.xfa == Some(baya_pdf_engine::render::Xfa::Dynamic))
        .map(
            |x| serde_json::json!({ "pages": x.pages, "fields": x.fields, "warnings": x.warnings }),
        );
    let declared = doc.standards();
    let repairs = doc.repair_log();
    let json = serde_json::json!({
        "file": path,
        "pdf_version": info.pdf_version,
        "file_size": prepared.file_size,
        "pages": info.pages.len(),
        "pdf_pages": prepared.pdf_pages, "acroform_fields": prepared.acroform_fields,
        "first_page_pt": info.pages.first().map(|p| [p.width, p.height]),
        "title": info.title, "author": info.author, "producer": info.producer, "creator": info.creator,
        "encrypted": info.encrypted, "tagged": info.tagged, "javascript": info.has_javascript,
        "pdfa": declared.pdfa.as_ref().map(|(part, conformance)| format!("PDF/A-{part}{}", conformance.to_lowercase())),
        "pdfua": declared.pdfua,
        "output_intents": declared.output_intents,
        "xfa": info.xfa.map(|x| match x { baya_pdf_engine::render::Xfa::Static => "static", baya_pdf_engine::render::Xfa::Dynamic => "dynamic" }),
        "xfa_layout": xfa_layout,
        "bookmarks": info.outline.len(), "annotations": info.annotations.len(), "fields": info.fields.len(),
        "links": info.links.len(), "layers": info.layers.len(), "attachments": info.attachments.len(),
        "transitions": info.transitions.len(),
        "custom_properties": info.custom.len(),
        "page_labels": info.pages.iter().take(8).map(|p| p.label.clone()).collect::<Vec<_>>(),
        "warnings": info.warnings,
        "repairs": repairs,
    });
    stdout_line(format_args!(
        "{}",
        serde_json::to_string_pretty(&json).unwrap_or_default()
    ))?;
    Ok(())
}

pub(crate) fn text(args: &[String]) -> Result<(), CliError> {
    validate_options("text", args, TEXT_OPTIONS)?;
    let path = *positional(args, TEXT_OPTIONS)
        .first()
        .ok_or("text: missing file")?;
    let mut selected_page = None;
    // Validate every supplied value before reading, retaining the first valid selection.
    let mut options = args.iter();
    while let Some(option) = options.next() {
        if option == "--page" {
            let page = options
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|page| *page > 0)
                .ok_or("bad --page: expected a positive page number")?;
            selected_page.get_or_insert(page - 1);
        } else if option.starts_with("--") {
            // Match positional(): an option's operand is not itself another option.
            options.next();
        }
    }
    let password = value_of_flag("text", args, TEXT_OPTIONS, "--password")?;
    // The session must authorize copying. Never retry a failed open with a raw renderer.
    let mut r = prepare(path, password)?.document().export_renderer()
        .map_err(|_| "text: the document's permissions don't allow copying its text; pass the owner password with --password to extract it")?;
    if r.page_count() == 0 {
        return Err("text: the document could not be parsed".into());
    }
    let pages = match selected_page {
        Some(page) => page..page + 1,
        None => 0..r.page_count(),
    };
    let mut failed: Vec<usize> = Vec::new();
    for (n, p) in pages.enumerate() {
        let out = r.render(RenderRequest {
            page: p,
            kind: RequestKind::Text,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        if let Some(e) = out.error {
            let _ = writeln!(std::io::stderr().lock(), "page {}: {e}", p + 1);
            failed.push(p + 1);
            continue;
        }
        if n > 0 {
            stdout_line(format_args!("\u{c}"))?;
        }
        stdout_line(format_args!(
            "{}",
            out.text.map(|t| t.plain_text()).unwrap_or_default()
        ))?;
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "text: page(s) {} could not be read",
            failed
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
        .into())
    }
}

/// Shared budget for the complete selection, including repeated ranges and edit flags.
const MAX_RANGE: usize = 1_000_000;

/// 1-based pages ("1,3,5-8": single pages and inclusive ranges, in the order given) → 0-based
/// indices (#1923).
fn page_list(s: &str) -> Result<Vec<usize>, String> {
    let mut remaining = MAX_RANGE;
    bounded_pages(s, &mut remaining)
}

fn bounded_pages(s: &str, remaining: &mut usize) -> Result<Vec<usize>, String> {
    let number = |t: &str, item: &str| {
        t.trim()
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("bad page number {item:?}"))
    };
    let mut out = Vec::new();
    for item in s.split(',').map(str::trim) {
        let (start, end) = match item.split_once('-') {
            Some((from, to)) => (number(from, item)?, number(to, item)?),
            None => {
                let n = number(item, item)?;
                (n, n)
            }
        };
        if end < start {
            return Err(format!("bad page range {item:?}: it ends before it starts"));
        }
        // One-based, nonzero endpoints keep this calculation in range, even for usize::MAX.
        let count = end - (start - 1);
        *remaining = remaining
            .checked_sub(count)
            .ok_or_else(|| format!("bad page range {item:?}: more than {MAX_RANGE} pages"))?;
        out.extend(start - 1..end);
    }
    Ok(out)
}

/// The options `edit` understands, for its "unknown option" message.
const EDIT_OPTIONS: &str =
    "--out, --password, --full, --rotate, --delete, --move, --insert-blank, --title, --author";

/// Apply page and metadata edits through the engine and save (incrementally unless `--full`).
///
/// Every argument is parsed before the file is opened: an option this command does not know
/// (a typo like `--rotat`) is an error, not something to skip — skipping it would write an
/// unchanged copy and exit 0, which looks like a successful edit (#133).
pub(crate) fn edit(args: &[String]) -> Result<(), CliError> {
    use baya_pdf_engine::Edit;
    let mut path: Option<&str> = None;
    let mut out: Option<&str> = None;
    let mut password: Option<&str> = None;
    let mut full = false;
    let mut edits = Vec::new();
    let mut remaining_pages = MAX_RANGE;
    let mut i = 0;
    while let Some(arg) = args.get(i).map(String::as_str) {
        // Options that take no value, and the input file.
        match arg {
            "--full" => {
                full = true;
                i += 1;
                continue;
            }
            a if a.starts_with("--") => {}
            a => {
                if path.is_some() {
                    return Err(format!(
                        "edit: unexpected argument {a:?} (one input file, then options)"
                    )
                    .into());
                }
                path = Some(a);
                i += 1;
                continue;
            }
        }
        // `edit` parses its own options (they run in order), so `--out` is checked here in the
        // same way: it wrote a PDF to a file called `--full`.
        let value = args.get(i + 1).map(String::as_str);
        if !can_be_path_value(arg, value) {
            return Err(needs_value("edit", arg, value).into());
        }
        let value = value.ok_or_else(|| format!("edit: {arg} needs a value"))?;
        match arg {
            "--out" => out = Some(value),
            "--password" => password = Some(value),
            "--rotate" => {
                let (pages, deg) = value.split_once(':').ok_or("--rotate PAGES:DEGREES")?;
                let degrees: i64 = deg.parse().map_err(|_| {
                    format!("bad --rotate degrees: expected a whole number of degrees, got {deg:?}")
                })?;
                // The same rule `rotate_pages` enforces, checked here so a bad angle is named
                // with its option before any file is opened.
                if degrees % 90 != 0 {
                    return Err(format!("bad --rotate degrees: expected a multiple of 90 (such as 90, -90 or 180), got {degrees}").into());
                }
                edits.push(Edit::RotatePages {
                    pages: bounded_pages(pages, &mut remaining_pages)?,
                    degrees,
                });
            }
            "--delete" => edits.push(Edit::DeletePages {
                pages: bounded_pages(value, &mut remaining_pages)?,
            }),
            "--move" => {
                let (pages, to) = value.split_once(':').ok_or("--move PAGES:TO")?;
                let target: usize = to.parse().ok().filter(|target| *target > 0).ok_or_else(
                    || {
                        format!(
                            "bad --move target: expected a page number of at least 1, got {to:?}"
                        )
                    },
                )?;
                edits.push(Edit::MovePages {
                    pages: bounded_pages(pages, &mut remaining_pages)?,
                    to: target - 1,
                });
            }
            "--insert-blank" => {
                let position: usize = value
                    .parse()
                    .ok()
                    .filter(|position| *position > 0)
                    .ok_or_else(|| format!("bad --insert-blank position: expected a page position of at least 1, got {value:?}"))?;
                edits.push(Edit::InsertBlankPage {
                    at: position - 1,
                    width: 612.0,
                    height: 792.0,
                });
            }
            "--title" => edits.push(Edit::SetInfo {
                key: "Title".into(),
                value: value.into(),
            }),
            "--author" => edits.push(Edit::SetInfo {
                key: "Author".into(),
                value: value.into(),
            }),
            other => {
                return Err(format!(
                    "edit: unknown option {other:?} (expected one of: {EDIT_OPTIONS})"
                )
                .into());
            }
        }
        i += 2;
    }
    let path = path.ok_or("edit: missing file")?;
    let out = out.ok_or("edit: missing --out")?;
    let mut session = Session::new();
    let id = session
        .open(path, Some(path.to_string()), read(path)?, password)
        .map_err(|e| e.to_string())?;
    for e in edits {
        // A destination past the end must fail like `page_move` / `page_insert_blank` do, not
        // silently become an append (#1330). Checked per edit: earlier edits change the count.
        let n = session.get(id).map_or(0, |d| d.info.pages.len());
        let destination = match &e {
            Edit::MovePages { to, .. } => Some(("--move target", *to)),
            Edit::InsertBlankPage { at, .. } => Some(("--insert-blank", *at)),
            _ => None,
        };
        if let Some((option, at)) = destination.filter(|(_, at)| *at > n) {
            return Err(format!("{option} {} is past the end: it must be between 1 and {} (the document has {n} pages)", at + 1, n + 1).into());
        }
        // Pages count from the document as the earlier options left it, so a page past the end is
        // reported with its own option and the current page count (#1550).
        let listed = match &e {
            Edit::RotatePages { pages, .. } => Some(("--rotate", pages)),
            Edit::DeletePages { pages } => Some(("--delete", pages)),
            Edit::MovePages { pages, .. } => Some(("--move", pages)),
            _ => None,
        };
        if let Some((option, bad)) =
            listed.and_then(|(option, pages)| pages.iter().find(|p| **p >= n).map(|p| (option, *p)))
        {
            return Err(format!("{option}: page {} does not exist; after the earlier options the document has {n} pages", bad + 1).into());
        }
        session.apply(id, e).map_err(|e| e.to_string())?;
    }
    let bytes = if full {
        session.save_full_bytes(id)
    } else {
        session.save_bytes(id)
    }
    .map_err(|e| e.to_string())?;
    // As the app's Save: the file must reopen with its pages before it replaces anything (#1698).
    session.check_save(id, &bytes).map_err(|e| e.to_string())?;
    write_pdf(Path::new(out), &bytes)
}

/// Write a PDF a command produced, through a staging file beside the target (#2166): a write
/// that fails, or `--out` naming the input, never leaves a truncated file where a good one was.
fn write_pdf(out: &Path, bytes: &[u8]) -> Result<(), CliError> {
    craft::atomic::atomic_write(out, bytes).map_err(|e| format!("{}: {e}", out.display()).into())
}

fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

pub(crate) fn combine(args: &[String]) -> Result<(), CliError> {
    validate_options("combine", args, COMBINE_OPTIONS)?;
    let out = value_of_flag("combine", args, COMBINE_OPTIONS, "--out")?
        .ok_or("combine: missing --out")?;
    let inputs = positional(args, COMBINE_OPTIONS);
    if inputs.len() < 2 {
        return Err("combine: give at least two input files".into());
    }
    let sources = inputs.iter().map(|p| (file_stem(p), p));
    let bytes = Session::new()
        .combine_files(sources)
        .map_err(|e| e.to_string())?;
    write_pdf(Path::new(out), &bytes)
}

pub(crate) fn extract(args: &[String]) -> Result<(), CliError> {
    validate_options("extract", args, EXTRACT_OPTIONS)?;
    let path = *positional(args, EXTRACT_OPTIONS)
        .first()
        .ok_or("extract: missing file")?;
    let out = value_of_flag("extract", args, EXTRACT_OPTIONS, "--out")?
        .ok_or("extract: missing --out")?;
    let pages = page_list(
        value_of_flag("extract", args, EXTRACT_OPTIONS, "--pages")?
            .ok_or("extract: missing --pages")?,
    )?;
    let mut session = Session::new();
    let id = session
        .open(
            path,
            None,
            read(path)?,
            value_of_flag("extract", args, EXTRACT_OPTIONS, "--password")?,
        )
        .map_err(|e| e.to_string())?;
    let bytes = session.extract(id, &pages).map_err(|e| e.to_string())?;
    write_pdf(Path::new(out), &bytes)
}

pub(crate) fn split(args: &[String]) -> Result<(), CliError> {
    validate_options("split", args, SPLIT_OPTIONS)?;
    use baya_pdf_engine::SplitBy;
    let path = *positional(args, SPLIT_OPTIONS)
        .first()
        .ok_or("split: missing file")?;
    let by = match (
        value_of_flag("split", args, SPLIT_OPTIONS, "--every")?,
        value_of_flag("split", args, SPLIT_OPTIONS, "--before")?,
    ) {
        (Some(n), None) => {
            // A count the splitter cannot hold is refused here, before the file is opened,
            // rather than silently clamped to 1 further down.
            let count = n
                .parse::<usize>()
                .ok()
                .filter(|count| *count > 0)
                .ok_or_else(|| {
                    format!("bad --every: expected a positive whole number of pages, got {n:?}")
                })?;
            SplitBy::PageCount(count)
        }
        (None, Some(list)) => SplitBy::Before(page_list(list)?),
        _ => return Err("split: give either --every N or --before PAGES".into()),
    };
    let dir =
        PathBuf::from(value_of_flag("split", args, SPLIT_OPTIONS, "--out-dir")?.unwrap_or("."));
    let mut session = Session::new();
    let id = session
        .open(
            path,
            None,
            read(path)?,
            value_of_flag("split", args, SPLIT_OPTIONS, "--password")?,
        )
        .map_err(|e| e.to_string())?;
    let stem = file_stem(path);
    let parts = session.split_parts(id, &by).map_err(|e| e.to_string())?;
    // An output folder that does not exist yet is created (#249); one that can't be is reported
    // as the folder's problem, not as the first part's.
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("split: --out-dir {}: {e}", dir.display()))?;
    // A failed extraction or stage discards every pending file, including earlier parts.
    let files = parts.map(|part| {
        let (a, b, bytes) = part.map_err(|e| e.to_string())?;
        let name = if a == b {
            format!("{stem}-p{a}.pdf")
        } else {
            format!("{stem}-p{a}-{b}.pdf")
        };
        Ok((dir.join(name), bytes))
    });
    for name in super::all_or_none::write_all_or_none(files)? {
        stdout_line(format_args!("{}", name.display()))?;
    }
    Ok(())
}

/// A `--dpi` the renderer can be asked for: a positive, finite number. `0`, a negative value
/// or `NaN` parse as an `f32` but reach the renderer as a scale it refuses with its own
/// internal message (and in `check`, passed on as text, they would turn every file into a
/// child that printed nothing), so the CLI names the option and the value instead.
pub(crate) fn parse_dpi(value: &str) -> Result<f32, String> {
    value
        .parse::<f32>()
        .ok()
        .filter(|dpi| dpi.is_finite() && *dpi > 0.0)
        .ok_or_else(|| {
            format!("bad --dpi: expected a positive number of dots per inch, got {value:?}")
        })
}

pub(crate) fn render(args: &[String]) -> Result<(), CliError> {
    validate_options("render", args, RENDER_OPTIONS)?;
    let path = *positional(args, RENDER_OPTIONS)
        .first()
        .ok_or("render: missing file")?;
    let page: usize = value_of_flag("render", args, RENDER_OPTIONS, "--page")?
        .unwrap_or("1")
        .parse()
        .ok()
        .filter(|page| *page > 0)
        .ok_or("bad --page: expected a positive page number")?;
    let page_index = page - 1;
    let dpi = parse_dpi(value_of_flag("render", args, RENDER_OPTIONS, "--dpi")?.unwrap_or("96"))?;
    let out = value_of_flag("render", args, RENDER_OPTIONS, "--out")?
        .ok_or("render: missing --out (.png, .jpg, .tif or .pam)")?;
    // The file is what its name says (#248): a `.png` used to get a netpbm PAM stream.
    let format = match Path::new(out)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some(ImageFormat::Png),
        Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg { quality: 90 }),
        Some("tif" | "tiff") => Some(ImageFormat::Tiff),
        Some("pam") => None,
        _ => {
            return Err(format!("render: --out {out}: use a .png, .jpg, .tif or .pam name").into());
        }
    };
    let password = value_of_flag("render", args, RENDER_OPTIONS, "--password")?;
    let mut r = prepare(path, password)?.document().export_renderer().map_err(
        |_| "render: the document's permissions don't allow copying its pages as images; pass the owner password with --password to render it",
    )?;
    let p = r.render(RenderRequest {
        page: page_index,
        kind: RequestKind::Pixels,
        tile: None,
        scale: dpi / 72.0,
        tag: 0,
        preview: false,
    });
    if let Some(e) = p.error {
        return Err(e.into());
    }
    match format {
        Some(f) => {
            let bytes = baya_pdf_engine::export::encode_image(
                p.width,
                p.height,
                &p.rgba,
                f,
                f64::from(dpi),
            )?;
            craft::atomic::atomic_write(Path::new(out), &bytes)
        }
        // Write raw pixels directly to the staging file instead of duplicating the raster.
        None => craft::atomic::atomic_write_with(Path::new(out), |file| {
            writeln!(
                file,
                "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR",
                p.width, p.height
            )?;
            file.write_all(&p.rgba)
        }),
    }
    .map_err(|e| format!("{out}: {e}"))?;
    let _ = writeln!(
        std::io::stderr().lock(),
        "rendered page {page} at {dpi} dpi: {}×{} px in {} ms",
        p.width,
        p.height,
        p.millis
    );
    for warning in &p.warnings {
        match warning {
            baya_pdf_engine::render::RenderWarning::ContentTruncated => {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "warning: page {page}: content past the page's safety budget, or a picture whose JBIG2 mask is past a decoder limit, was skipped"
                );
            }
            baya_pdf_engine::render::RenderWarning::ColourFallback => {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "warning: page {page}: a colour that could not be computed was painted in a fallback colour"
                );
            }
            baya_pdf_engine::render::RenderWarning::MalformedIndexedImage => {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "warning: page {page}: an image with a malformed Indexed colour table may be drawn wrongly or not at all"
                );
            }
            baya_pdf_engine::render::RenderWarning::Type3WidthsMissing => {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "warning: page {page}: a Type 3 font has no /Widths; its glyphs were spaced by the widths their glyph procedures give"
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ranges_and_edit_flags_share_the_expansion_budget() {
        let mut remaining = 6;
        assert_eq!(
            bounded_pages("1-3,5,5", &mut remaining).unwrap(),
            [0, 1, 2, 4, 4]
        );
        assert!(bounded_pages("3-4", &mut remaining).is_err());
        assert!(page_list(&format!("1-{}", usize::MAX)).is_err());
    }
}
