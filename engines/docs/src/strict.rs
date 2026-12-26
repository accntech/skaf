//! Missing content diagnostics for print and raster exports.
use crate::io::ExportOptions;
use serde_json::{Value, json};
use skaf_docs_layout::{DocLayout, LayoutCache, StrictOutput, display::DisplayOptions};
use skaf_docs_model::{Document, MAX_MISSING_PICTURES, MissingPicture, MissingPictureReason};
use skaf_docs_pdf::PdfOptions;
use std::{collections::HashSet, fmt::Write, ops::RangeInclusive};

pub const SCHEMA: u32 = 1;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct StrictReport {
    pub glyphs: Vec<(char, u64)>,
    pub total_glyphs: usize,
    pub glyphs_truncated: bool,
    pub pictures: Vec<MissingPicture>,
    pub total_pictures: u64,
    pub pictures_truncated: bool,
}

impl StrictReport {
    pub fn truncated(&self) -> bool {
        self.pictures_truncated || self.glyphs_truncated
    }
    pub fn passed(&self) -> bool {
        !self.truncated() && self.pictures.is_empty() && self.glyphs.is_empty()
    }

    pub fn to_json(&self) -> Value {
        let chars = self.glyphs.iter().map(|&(ch, count)| json!({"count":count,"cp":format!("U+{:04X}",u32::from(ch))}));
        let images = self.pictures.iter().map(|pic| {
            json!({
                "reason":pic.reason.code(), "source_part":pic.story(),"part":pic.part()
            })
        });
        json!({
            "schema":SCHEMA, "strict":if self.passed(){"passed"}else{"failed"},
            "truncated":self.truncated(),
            "total_missing_glyphs":self.total_glyphs, "total_missing_pictures":self.total_pictures,
            "missing_pictures":Value::Array(images.collect()), "pictures_truncated":self.pictures_truncated,
            "missing_glyphs":Value::Array(chars.collect()), "glyphs_truncated":self.glyphs_truncated
        })
    }

    fn append_diagnostics(&self, prefix: &str, mut emit: impl FnMut(String)) {
        Section::Text.append(&mut emit, prefix, &self.glyphs, self.glyphs_truncated, self.total_glyphs as u64, |buf, &(ch, n)| {
            let _ = write!(buf, "U+{:04X} (×{n})", u32::from(ch));
        });
        Section::Media.append(&mut emit, prefix, &self.pictures, self.pictures_truncated, self.total_pictures, |buf, picture_record| {
            picture(buf, picture_record.part(), picture_record.story(), picture_record.reason.label());
        });
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(2);
        self.append_diagnostics("strict: ", |line| lines.push(line));
        lines
    }

    pub fn refusal(&self) -> String {
        let mut diagnostic = String::from("strict: ");
        let mut emitted = false;
        self.append_diagnostics("", |line| {
            if emitted {
                diagnostic.push_str("; ");
            }
            diagnostic.push_str(&line);
            emitted = true;
        });
        diagnostic
    }
}

// Keep one string per diagnostic line. The native and JSON views borrow
// their own records, so formatting never clones an image path or a list.
enum Section {
    Text,
    Media,
}
impl Section {
    fn append<T>(&self, emit: &mut impl FnMut(String), prefix: &str, items: &[T], cut: bool, total: u64, print: impl Fn(&mut String, &T)) {
        if items.is_empty() {
            return;
        }
        let listed = items.len() as u64;
        let count = if cut { total.max(listed) } else { listed };
        let (noun, sep) = match self {
            Self::Media => ("picture(s) left out", "; "),
            Self::Text if count == 1 => ("character cannot be drawn", ", "),
            Self::Text => ("characters cannot be drawn", ", "),
        };
        let mut line = format!("{prefix}{count} {noun}");
        if count > listed {
            let _ = write!(line, " (first {listed} listed)");
        }
        line.push_str(": ");
        for (i, item) in items.iter().enumerate() {
            if i != 0 {
                line.push_str(sep);
            }
            print(&mut line, item);
        }
        if cut {
            line.push_str(sep);
            line.push('…');
        }
        emit(line);
    }
}
fn picture(line: &mut String, part: &str, source: &str, reason: &str) {
    line.push_str(part);
    let story = source.strip_prefix("word/").unwrap_or(source);
    if !story.is_empty() {
        let _ = write!(line, " ({story})");
    }
    line.push_str(": ");
    line.push_str(reason);
}

pub fn lines_from_json(report: &Value) -> Vec<String> {
    fn text<'a>(row: &'a Value, field: &str) -> &'a str {
        row[field].as_str().unwrap_or_default()
    }
    let mut lines = Vec::with_capacity(2);
    let mut emit = |line| lines.push(line);
    let legacy = report.get("pictures_truncated").is_none() && report.get("glyphs_truncated").is_none() && report["truncated"] == true;
    if let Some(items) = report["missing_glyphs"].as_array() {
        Section::Text.append(
            &mut emit,
            "strict: ",
            items,
            legacy || report["glyphs_truncated"] == true,
            report["total_missing_glyphs"].as_u64().unwrap_or_default(),
            |buf, v| {
                let _ = write!(buf, "{} (×{})", text(v, "cp"), v["count"].as_u64().unwrap_or_default());
            },
        );
    }
    if let Some(items) = report["missing_pictures"].as_array() {
        Section::Media.append(
            &mut emit,
            "strict: ",
            items,
            legacy || report["pictures_truncated"] == true,
            report["total_missing_pictures"].as_u64().unwrap_or_default(),
            |buf, v| {
                let code = text(v, "reason");
                let label = MissingPictureReason::from_code(code).map_or(code, |reason| reason.label());
                picture(buf, text(v, "part"), text(v, "source_part"), label);
            },
        );
    }
    lines
}

/// Report missing content on the requested page interval. Imports and
/// decoding can flag the same image, so retain only its first occurrence.
pub fn strict_report(
    doc: &Document,
    lay: &DocLayout,
    display: &DisplayOptions,
    pages: Option<RangeInclusive<usize>>,
    output: StrictOutput,
) -> StrictReport {
    let mut fonts = lay.missing_glyphs(doc, display, pages.clone());
    let includes_page = !lay.pages.is_empty() && pages.as_ref().is_none_or(|span| !span.is_empty() && *span.start() < lay.pages.len());
    if let Some(mark) = doc.settings.watermark.as_ref().filter(|_| includes_page) {
        let cap = if matches!(output, StrictOutput::Pdf) { skaf_docs_pdf::WATERMARK_MAX_CHARS } else { usize::MAX };
        fonts.merge(skaf_docs_layout::missing_watermark_glyphs(mark, cap));
    }
    let (failed, cut, decoded_total) = skaf_docs_layout::undecodable_pictures(doc, lay, pages, display, output);
    let imported = &doc.missing_pictures;
    let mut report = StrictReport {
        glyphs: fonts.chars,
        total_glyphs: fonts.total,
        glyphs_truncated: fonts.truncated,
        total_pictures: imported.total.saturating_add(decoded_total),
        pictures_truncated: cut || imported.truncated,
        pictures: Vec::new(),
    };
    let mut seen = HashSet::new();
    for item in imported.list.iter().chain(&failed) {
        if !seen.insert(item) {
            report.total_pictures = report.total_pictures.saturating_sub(1);
        } else if report.pictures.len() == MAX_MISSING_PICTURES {
            report.pictures_truncated = true;
            break;
        } else {
            report.pictures.push(item.clone());
        }
    }
    report.total_pictures = report.total_pictures.max(report.pictures.len() as u64);
    report
}

pub(crate) fn png_display() -> DisplayOptions {
    DisplayOptions { dim_header: false, ..skaf_docs_render::RenderOptions::default().display }
}
pub(crate) fn pdf_options(settings: &ExportOptions) -> PdfOptions {
    PdfOptions {
        bookmark_error: crate::locale::bookmark_error(),
        numeral: settings.numeral,
        comments: settings.comments && settings.markup,
        revisions: settings.revisions.clone(),
        include_markup: settings.markup,
        ..PdfOptions::default()
    }
}

pub(crate) fn pdf_layout(doc: &Document, options: &PdfOptions) -> DocLayout {
    let layout = options.layout_options();
    skaf_docs_layout::layout(doc, &mut LayoutCache::new(), &layout)
}
fn inspect_pages(doc: &Document, pages: &DocLayout, options: &PdfOptions) -> StrictReport {
    strict_report(doc, pages, &options.display_options(), None, StrictOutput::Pdf)
}
pub(crate) fn pdf_report(doc: &Document, settings: &ExportOptions) -> StrictReport {
    let options = pdf_options(settings);
    inspect_pages(doc, &pdf_layout(doc, &options), &options)
}

pub(crate) fn export_pdf(doc: &Document, settings: &ExportOptions, inspect: impl FnOnce(&DocLayout)) -> Result<Vec<u8>, String> {
    let options = pdf_options(settings);
    if !settings.strict {
        let (data, pages) = skaf_docs_pdf::export_and_layout(doc, &options).map_err(|err| err.to_string())?;
        inspect(&pages);
        return Ok(data);
    }
    let pages = pdf_layout(doc, &options);
    let problems = inspect_pages(doc, &pages, &options);
    if !problems.passed() {
        return Err(problems.refusal());
    }
    let data = skaf_docs_pdf::export_layout(doc, &pages, &options).map_err(|err| err.to_string())?;
    inspect(&pages);
    Ok(data)
}

pub(crate) fn is_strict_output(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("png") || suffix.eq_ignore_ascii_case("pdf"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_and_serialized_reports_preserve_counts_and_legacy_cutoffs() {
        let r = StrictReport { glyphs: vec![('🧭', 2)], glyphs_truncated: true, total_glyphs: 7, ..Default::default() };
        let mut json = r.to_json();
        assert_eq!(r.lines(), lines_from_json(&json));
        assert_eq!(r.refusal(), "strict: 7 characters cannot be drawn (first 1 listed): U+1F9ED (×2), …");
        if let Some(obj) = json.as_object_mut() {
            obj.remove("pictures_truncated");
            obj.remove("glyphs_truncated");
        }
        assert_eq!(r.lines(), lines_from_json(&json));
        assert!(lines_from_json(&Value::Null).is_empty());
    }
}
