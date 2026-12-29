use super::split_plan::SplitPlan;
use crate::{document, saving::IMAGE_DPI};
use anyhow::{Context as _, Result, ensure};
use skaf_pdf_engine::export::ImageFormat;
use std::{collections::BTreeSet, path::Path};

pub(super) enum Operation {
    Split(SplitPlan, String),
    Extract(Vec<usize>),
    Images(Vec<usize>, f64, ImageFormat),
    Text(Vec<usize>),
    StaticCopy,
}

pub(super) struct OutputFile {
    pub(super) name: String,
    pub(super) detail: String,
}

pub(super) struct Plan {
    pub(super) operation: Operation,
    pub(super) files: Vec<OutputFile>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pages {
    Current,
    All,
    Custom,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Format {
    Image(ImageFormat),
    Text,
}

pub(super) struct ExportRequest<'a> {
    pub(super) current: usize,
    pub(super) pages: Pages,
    pub(super) range: &'a str,
    pub(super) format: Format,
    pub(super) dpi: Option<u32>,
    pub(super) custom_dpi: &'a str,
}

impl ExportRequest<'_> {
    pub(super) fn plan(&self, pattern: &str, count: usize) -> Result<Plan> {
        let pages = match self.pages {
            Pages::Current => {
                ensure!(self.current < count, "There is no current page to export.");
                vec![self.current]
            }
            Pages::All => parse_pages("All", count)?,
            Pages::Custom if matches!(self.format, Format::Image(_)) => {
                image_pages(self.range, count)?
            }
            Pages::Custom => parse_pages(self.range, count)?,
        };
        let Format::Image(format) = self.format else {
            let detail = match pages.as_slice() {
                [page] => format!("Selectable text from page {}", page + 1),
                _ => format!("Selectable text from {} pages", pages.len()),
            };
            return Ok(Plan {
                operation: Operation::Text(pages),
                files: vec![OutputFile {
                    name: output_name(pattern, "txt")?,
                    detail,
                }],
            });
        };
        let dpi = image_dpi(self.dpi, self.custom_dpi)?;
        let ext = format.extension();
        // Replace a typed PDF or image extension when changing formats.
        let pattern = pattern.trim();
        let pattern = pattern
            .rsplit_once('.')
            .filter(|(_, suffix)| {
                ["pdf", "png", "jpeg", "jpg", "tiff", "tif"]
                    .iter()
                    .any(|ext| suffix.eq_ignore_ascii_case(ext))
            })
            .map_or(pattern, |(stem, _)| stem);
        ensure!(!matches!(pattern, "" | "." | ".."), "Enter a filename.");
        let number = pages.len() > 1 && !pattern.contains("{page}");
        let files = pages
            .iter()
            .map(|p| {
                let page = (p + 1).to_string();
                let name = if number {
                    format!("{pattern} {page}")
                } else {
                    pattern.replace("{page}", &page)
                };
                Ok(OutputFile {
                    name: output_name(&name, ext)?,
                    detail: String::new(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Plan {
            operation: Operation::Images(pages, f64::from(dpi), format),
            files,
        })
    }
}

impl Plan {
    pub(super) fn split(split: SplitPlan, pattern: &str, count: usize) -> Result<Self> {
        let files = split.preview(pattern, count)?;
        Ok(Self {
            operation: Operation::Split(split, pattern.into()),
            files,
        })
    }

    pub(super) fn extract(range: &str, pattern: &str, count: usize) -> Result<Self> {
        let pages = document::pages(range, count)?;
        let detail = match pages.as_slice() {
            [page] => format!("Page {}", page + 1),
            _ => format!("{} pages in the requested order", pages.len()),
        };
        Ok(Self {
            operation: Operation::Extract(pages),
            files: vec![OutputFile {
                name: output_name(pattern, "pdf")?,
                detail,
            }],
        })
    }

    pub(super) fn static_copy(pattern: &str, count: usize) -> Result<Self> {
        Ok(Self {
            operation: Operation::StaticCopy,
            files: vec![OutputFile {
                name: output_name(pattern, "pdf")?,
                detail: format!("{count} pages · fields and comments flattened"),
            }],
        })
    }

    pub(super) fn validate(self, in_tab: bool) -> Result<Self> {
        let mut used = BTreeSet::new();
        for file in &self.files {
            ensure!(
                used.insert(file.name.to_lowercase()),
                "The pattern needs a page or part number so each file has a different name."
            );
        }
        if in_tab {
            ensure!(
                matches!(self.operation, Operation::Extract(_)),
                "This output needs a destination folder."
            );
        }
        Ok(self)
    }
}

pub(super) fn parse_pages(value: &str, count: usize) -> Result<Vec<usize>> {
    if value.trim().eq_ignore_ascii_case("all") {
        ensure!(count > 0, "There are no pages to export.");
        Ok((0..count).collect())
    } else {
        document::pages(value, count)
    }
}

pub(super) fn image_pages(value: &str, count: usize) -> Result<Vec<usize>> {
    ensure!(
        !value.trim().is_empty(),
        "Select at least one page or enter a range."
    );
    let normalized = value
        .contains(['–', '—'])
        .then(|| value.replace(['–', '—'], "-"));
    let mut pages = parse_pages(normalized.as_deref().unwrap_or(value), count)?;
    let mut seen = BTreeSet::new();
    pages.retain(|page| seen.insert(*page));
    Ok(pages)
}

pub(super) fn image_dpi(preset: Option<u32>, custom: &str) -> Result<u32> {
    preset
        .or_else(|| custom.trim().parse().ok())
        .filter(|dpi| IMAGE_DPI.contains(dpi))
        .context("Enter a resolution between 18 and 1,200 dpi.")
}

pub(super) fn parse_count(value: &str, pages: usize) -> Result<usize> {
    value
        .trim()
        .parse()
        .ok()
        .filter(|count| (1..pages).contains(count))
        .with_context(|| {
            format!(
                "Enter a pages-per-file count between 1 and {}.",
                pages.saturating_sub(1)
            )
        })
}

pub(super) fn custom_ranges(value: &str, pages: usize) -> Result<Vec<(usize, usize)>> {
    let mut ranges = Vec::new();
    let mut next = 1;
    for group in value.split(',') {
        let (from, to) = group.split_once('-').unwrap_or((group, group));
        let first = from.trim().parse::<usize>().ok();
        let last = to.trim().parse::<usize>().ok();
        let last = last
            .filter(|end| first == Some(next) && (next..=pages).contains(end))
            .with_context(|| {
                format!(
                    "Use consecutive ranges from page 1 through {pages}, without gaps or overlaps."
                )
            })?;
        ranges.push((next, last));
        next = last.saturating_add(1);
    }
    ensure!(
        ranges.len() > 1 && next > pages,
        "Create at least two ranges and include every page through {pages}."
    );
    Ok(ranges)
}

pub(super) fn safe_default_stem(stem: &str) -> String {
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '{' | '}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim().trim_matches('.');
    if stem.is_empty() {
        "Document".into()
    } else {
        stem.into()
    }
}

pub(super) fn output_name(name: &str, ext: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        !matches!(name, "" | "." | "..")
            && !name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '{' | '}')),
        "Enter a filename without slashes, colons or unrecognized patterns."
    );
    let has_extension = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|given| given.eq_ignore_ascii_case(ext));
    let result = if has_extension {
        name.into()
    } else {
        format!("{name}.{ext}")
    };
    ensure!(
        result.len() <= 255,
        "Shorten the filename to 255 bytes or less."
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{ExportRequest, Format, ImageFormat, Operation, Pages, Plan, SplitPlan};

    #[test]
    fn default_stems_sanitize_reserved_characters_and_supply_a_fallback() {
        assert_eq!(
            super::safe_default_stem("Résumé / one:{two}"),
            "Résumé   one  two"
        );
        assert_eq!(super::safe_default_stem("  ...  "), "Document");
        assert_eq!(
            super::safe_default_stem("  Invoice\t2025  "),
            "Invoice 2025"
        );

        let name = "é".repeat(126);
        assert_eq!(
            super::output_name(&name, "pdf").unwrap_err().to_string(),
            "Shorten the filename to 255 bytes or less."
        );
        assert_eq!(
            super::output_name(&format!("x{}", "é".repeat(125)), "pdf")
                .unwrap()
                .len(),
            255
        );
    }

    #[test]
    fn export_validates_active_range_and_resolution() {
        let mut request = ExportRequest {
            current: 2,
            pages: Pages::Current,
            range: "invalid",
            format: Format::Text,
            dpi: None,
            custom_dpi: "invalid",
        };
        let text = request.plan("Selected", 3).unwrap();
        assert!(matches!(text.operation, Operation::Text(pages) if pages == [2]));
        assert!(request.plan("Selected", 2).is_err());

        request.format = Format::Image(ImageFormat::Png);
        request.pages = Pages::All;
        for dpi in [18, 1200] {
            request.dpi = Some(dpi);
            assert!(request.plan("Selected", 3).is_ok());
        }
        for dpi in [17, 1201] {
            request.dpi = Some(dpi);
            assert!(request.plan("Selected", 3).is_err());
        }

        request.dpi = Some(72);
        assert!(request.plan("Selected", 0).is_err());
        let flat = Plan::static_copy("Flattened", 3)
            .unwrap()
            .validate(false)
            .unwrap();
        assert!(matches!(flat.operation, Operation::StaticCopy));
        assert_eq!(flat.files[0].name, "Flattened.pdf");
        assert!(
            flat.files[0]
                .detail
                .contains("fields and comments flattened")
        );
    }

    #[test]
    fn only_extracted_pdfs_can_open_in_tabs_and_batch_names_must_be_distinct() {
        let plan = Plan::extract("3, 1, 3", "Pages", 3)
            .unwrap()
            .validate(true)
            .unwrap();
        assert!(matches!(plan.operation, Operation::Extract(pages) if pages == [2,0,2]));
        assert!(Plan::extract("3-1", "Pages", 3).is_err());
        assert!(
            Plan::static_copy("Flat", 3)
                .unwrap()
                .validate(true)
                .is_err()
        );
        let split = || SplitPlan::page_count("Source.pdf", 1);
        assert!(
            Plan::split(split(), "Same", 2)
                .unwrap()
                .validate(false)
                .is_err()
        );
        assert!(
            Plan::split(split(), "Part {part}", 2)
                .unwrap()
                .validate(false)
                .is_ok()
        );
        assert!(Plan::split(split(), "Part {part}", 1).is_err());
    }

    #[test]
    fn export_plans_keep_text_repetitions_and_number_unique_image_pages() {
        let mut request = ExportRequest {
            current: 0,
            pages: Pages::Custom,
            range: "3, 1, 3",
            format: Format::Text,
            dpi: None,
            custom_dpi: "invalid",
        };
        let text = request.plan("Selected", 3).unwrap();
        assert!(matches!(text.operation, Operation::Text(pages) if pages == [2, 0, 2]));
        assert_eq!(text.files[0].name, "Selected.txt");

        request.format = Format::Image(ImageFormat::Png);
        assert!(request.plan("Selected", 3).is_err());
        request.custom_dpi = "144";
        let images = request.plan("Selected {page}.pdf", 3).unwrap();
        assert!(
            matches!(images.operation, Operation::Images(pages, 144., ImageFormat::Png) if pages == [2, 0])
        );
        assert_eq!(
            images
                .files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            ["Selected 3.png", "Selected 1.png"]
        );
    }
}
