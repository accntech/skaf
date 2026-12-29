use super::plan::{OutputFile, output_name, safe_default_stem};
use anyhow::{Context as _, Result, ensure};
use skaf_pdf_engine::{DocId, Session, SplitBy, split_ranges};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

pub(super) type Bookmarks = Vec<(usize, String)>;

#[derive(Clone)]
pub(super) enum Rule {
    Count(usize),
    Size(usize),
    Bookmarks(Bookmarks),
    Dividers(Vec<usize>),
}

#[derive(Clone)]
pub(super) struct SplitPlan {
    pub(super) source: String,
    pub(super) rule: Rule,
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

    pub(super) fn preview(&self, pattern: &str, pages: usize) -> Result<Vec<OutputFile>> {
        if let Some(rule) = self.rule.known() {
            return self.rule.files(&self.source, pages, &rule, pattern);
        }
        // Size mode requires encoding pages to measure them. Validate the pattern
        // with a representative part without presenting a made-up file count.
        split_file(pattern, &self.source, 1, 1..2, &[])?;
        Ok(Vec::new())
    }

    pub(super) fn parts(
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
                _ => anyhow::bail!("Choose a valid rule for splitting the PDF."),
            },
        };
        let files = rule.files(&doc.name, doc.info.pages.len(), &by, pattern)?;
        Ok((by, files))
    }
}

impl Rule {
    pub(super) fn known(&self) -> Option<SplitBy> {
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

pub(super) const BYTES_PER_MIB: f64 = 1024. * 1024.;

pub(super) fn parse_size(value: &str) -> Result<usize> {
    let bytes = value
        .trim()
        .parse::<f64>()
        .ok()
        .map(|size| (size * BYTES_PER_MIB).round())
        .filter(|bytes| (1. ..=usize::MAX as f64).contains(bytes))
        .context("Enter a file size greater than zero in MiB.")?;
    Ok(bytes as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_requires_measurement_and_bookmark_preview_names_each_part() {
        assert_eq!(parse_size("0.5").unwrap(), 524_288);
        for invalid in ["", "0", "-1", "NaN", "inf"] {
            assert!(parse_size(invalid).is_err());
        }
        let mut plan = SplitPlan::page_count("Example.pdf", 2);
        plan.rule = Rule::Size(1024);
        assert!(plan.preview("Part {part}", 3).unwrap().is_empty());
        plan.rule = Rule::Bookmarks(vec![(0, "Intro".into()), (2, "End".into())]);
        assert!(plan.uses_bookmarks());
        let files = plan.preview("{name} {bookmark}", 3).unwrap();
        assert_eq!(files[0].name, "Example Intro.pdf");
        assert_eq!(files[1].name, "Example End.pdf");
        plan.rule = Rule::Dividers(vec![1]);
        assert!(plan.is_manual());
        assert_eq!(
            plan.preview("{first}-{last}", 3).unwrap()[1].name,
            "2-3.pdf"
        );
    }

    #[test]
    fn measured_parts_use_actual_pages_and_refuse_a_single_output() {
        let mut session = Session::new();
        let bytes = session.create_blank(200., 300., 3).unwrap();
        let id = session.open_new("Measured.pdf", bytes).unwrap();
        let mut plan = SplitPlan::page_count("Measured.pdf", 1);
        plan.rule = Rule::Size(1);
        let (by, files) = plan
            .parts(&session, id, "{name} {first}-{last}", true)
            .unwrap();
        assert_eq!(split_ranges(3, &by), [0..1, 1..2, 2..3]);
        assert_eq!(
            files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["Measured 1-1.pdf", "Measured 2-2.pdf", "Measured 3-3.pdf"]
        );
        plan.rule = Rule::Size(usize::MAX);
        let error = plan
            .parts(&session, id, "Part {part}", true)
            .err()
            .expect("a single file is not a split");
        assert!(error.to_string().contains("fits in one file"));
        plan.rule = Rule::Bookmarks(vec![(0, "A".into()), (1, "B".into())]);
        let (_, files) = plan.parts(&session, id, "{bookmark}", true).unwrap();
        assert_eq!(files[1].name, "B.pdf");
        // Additional documents must use their own bookmarks.
        assert!(plan.parts(&session, id, "{bookmark}", false).is_err());
    }
}
