use super::{
    Options,
    sources::{Item, Snapshot, Source, SourceStatus},
};
use crate::document;
use anyhow::{Context as _, Result, anyhow, ensure};
use skaf_pdf_engine::{
    FieldConflicts, GroupedCombineSource, OfficeMerge, SourceKind, combine_source_check, input,
    source_kind,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn page_range(pages: impl Iterator<Item = usize>, total: usize) -> Option<String> {
    let mut pages = document::page_runs(pages).peekable();
    let mut parts = Vec::new();
    while let Some((first, last)) = pages.next() {
        if first == 0 && last + 1 == total && parts.is_empty() && pages.peek().is_none() {
            return None;
        }
        parts.push(if first == last {
            (first + 1).to_string()
        } else {
            format!("{}-{}", first + 1, last + 1)
        });
    }
    Some(parts.join(","))
}

pub(super) enum MergeFile {
    Ready {
        name: String,
        snapshot: Arc<Snapshot>,
        range: Option<String>,
        password: Option<String>,
    },
    Office {
        name: String,
        path: PathBuf,
    },
}

pub(super) struct MergePlan {
    pub(super) inputs: Vec<(u64, MergeFile)>,
    pub(super) skipped: usize,
    pub(super) options: Options,
}

impl MergePlan {
    pub(super) fn build(
        sources: &HashMap<usize, Source>,
        items: &[Item],
        options: Options,
    ) -> Result<Self> {
        let mut plan = Self {
            inputs: Vec::new(),
            skipped: sources
                .values()
                .filter(|s| matches!(s.status, SourceStatus::Failed(_)))
                .count(),
            options,
        };
        let mut index = 0;
        while let Some(item) = items.get(index) {
            let source = sources
                .get(&item.source)
                .context("An input file is missing. Add it again to combine it.")?;
            let start = index;
            index += 1;
            while items
                .get(index)
                .is_some_and(|next| next.source == item.source)
            {
                index += 1;
            }
            let file = match &source.status {
                SourceStatus::Ready(ready) => {
                    let pages = items[start..index]
                        .iter()
                        .flat_map(|item| item.pages.included().iter().copied());
                    let range = page_range(pages, ready.render.sizes.len());
                    MergeFile::Ready {
                        name: source.name.clone(),
                        snapshot: ready.snapshot.clone(),
                        range,
                        password: ready.password.clone(),
                    }
                }
                SourceStatus::QueuedOffice(_) => MergeFile::Office {
                    name: source.name.clone(),
                    path: source.path.clone().with_context(|| {
                        format!("The location of {} is unavailable.", source.name)
                    })?,
                },
                SourceStatus::Loading | SourceStatus::Failed(_) => continue,
            };
            plan.inputs.push((item.source as u64, file));
        }
        Ok(plan)
    }

    pub(super) fn run(self, cancelled: &AtomicBool) -> Result<(Arc<Vec<u8>>, usize)> {
        let mut office = OfficeMerge::default();
        self.run_with_office(cancelled, |name, path| {
            convert_office(&mut office, name, path)
        })
    }

    pub(super) fn run_with_office(
        self,
        cancelled: &AtomicBool,
        mut convert: impl FnMut(&str, &Path) -> Result<Arc<Vec<u8>>>,
    ) -> Result<(Arc<Vec<u8>>, usize)> {
        let mut skipped = self.skipped;
        let mut first_unavailable = None;
        let mut load = |file: &MergeFile| {
            ensure!(!cancelled.load(Ordering::Relaxed), "Combine cancelled.");
            let result = match file {
                MergeFile::Ready { name, snapshot, .. } => snapshot
                    .read()
                    .with_context(|| format!("Couldn’t read the staged copy of {name}.")),
                MergeFile::Office { name, path } => {
                    convert(name, path).with_context(|| format!("Couldn’t convert {name}."))
                }
            };
            match result {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if self.options.skip_unavailable => {
                    skipped += 1;
                    first_unavailable.get_or_insert(error);
                    Ok(None)
                }
                Err(error) => Err(error),
            }
        };
        let mut session = document::session();
        let runs = grouped_runs(&self.inputs);
        let combined = if runs.iter().all(|group| group.len() == 1) {
            let sources = self.inputs.iter().filter_map(|(_, file)| match load(file) {
                Ok(Some(bytes)) => {
                    let (name, range, password) = file.selection();
                    Some(Ok(((name.to_owned(), bytes, range), password)))
                }
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            });
            session
                .combine_each_reporting(sources, FieldConflicts::Rename)?
                .map(|result| result.bytes)
        } else {
            let sources = runs.into_iter().filter_map(|group| {
                let (position, file) = group[0];
                match load(file) {
                    Ok(Some(bytes)) => {
                        let (name, range, password) = file.selection();
                        let runs = std::iter::once((position, range))
                            .chain(
                                group[1..]
                                    .iter()
                                    .map(|&(at, file)| (at, file.selection().1)),
                            )
                            .collect();
                        Some(Ok(GroupedCombineSource {
                            title: name.to_owned(),
                            bytes,
                            password,
                            runs,
                        }))
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            });
            session.combine_grouped_each(sources)?
        };
        ensure!(!cancelled.load(Ordering::Relaxed), "Combine cancelled.");
        let bytes = combined.ok_or_else(|| {
            first_unavailable.unwrap_or_else(|| anyhow!("No files are available to combine."))
        })?;
        if self.options.reduce_size && !cancelled.load(Ordering::Relaxed) {
            let id = session.open_new("Combined.pdf", bytes)?;
            return Ok((session.reduced_bytes(id)?.0, skipped));
        }
        Ok((bytes, skipped))
    }
}

impl MergeFile {
    fn selection(&self) -> (&str, Option<String>, Option<&str>) {
        match self {
            Self::Ready {
                name,
                range,
                password,
                ..
            } => (name, range.clone(), password.as_deref()),
            Self::Office { name, .. } => (name, None, None),
        }
    }
}

fn grouped_runs(inputs: &[(u64, MergeFile)]) -> Vec<Vec<(usize, &MergeFile)>> {
    let mut index = HashMap::new();
    let mut groups: Vec<Vec<_>> = Vec::new();
    for (position, (key, file)) in inputs.iter().enumerate() {
        let at = *index.entry(key).or_insert_with(|| {
            let at = groups.len();
            groups.push(Vec::new());
            at
        });
        groups[at].push((position, file));
    }
    groups
}

fn convert_office(office: &mut OfficeMerge, name: &str, path: &Path) -> Result<Arc<Vec<u8>>> {
    let raw = input::read(path).context("Couldn’t read the file")?;
    ensure!(
        source_kind(name, &raw) == Some(SourceKind::Office),
        "The file is no longer an Office document."
    );
    let bytes = Arc::new(match skaf_pdf_engine::OfficeKind::for_filename(name) {
        Some((skaf_pdf_engine::OfficeKind::Docs, _)) => {
            skaf_docs::Storage::convert_to_pdf(path, &raw)?
        }
        _ => office.convert(name, &raw)?,
    });
    combine_source_check(&bytes, None).map_err(|error| anyhow!("{error}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::page_range;

    #[test]
    fn combine_ranges_keep_page_order_and_omit_a_complete_forward_source() {
        assert_eq!(page_range(0..4, 4), None);
        assert_eq!(
            page_range([2, 0, 1, 2].into_iter(), 4).as_deref(),
            Some("3,1-3")
        );
        assert_eq!(
            page_range([3, 2, 1, 0].into_iter(), 4).as_deref(),
            Some("4,3,2,1")
        );
    }

    #[test]
    fn merge_uses_requested_runs_and_honors_cancellation_and_skip_policy() {
        use super::*;
        use crate::combine::sources::{InputFile, Pages, prepare};
        let mut session = document::session();
        let bytes = session.create_blank(200., 200., 2).unwrap();
        let id = session.open_new("draft.pdf", bytes).unwrap();
        let status = prepare(
            "draft.pdf",
            InputFile::Open(Box::new(move || Ok((session, id)))),
        )
        .unwrap();
        let sources = HashMap::from([
            (
                0,
                Source {
                    name: "draft.pdf".into(),
                    path: None,
                    doc: Some(id),
                    status,
                },
            ),
            (
                1,
                Source {
                    name: "missing.docx".into(),
                    path: Some("missing.docx".into()),
                    doc: None,
                    status: SourceStatus::QueuedOffice(crate::combine::FileLogo::Docs(
                        "DOCX".into(),
                    )),
                },
            ),
        ]);
        let items = [(0, 1), (1, 0), (0, 0)].map(|(source, i)| Item {
            source,
            pages: Pages::Page(i),
        });
        let plan = |skip_unavailable| {
            MergePlan::build(
                &sources,
                &items,
                Options {
                    skip_unavailable,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let active = AtomicBool::new(false);
        assert!(
            plan(false)
                .run_with_office(&AtomicBool::new(true), |_, _| panic!("cancelled"))
                .is_err()
        );
        assert!(
            plan(false)
                .run_with_office(&active, |_, _| Err(anyhow!("missing")))
                .is_err()
        );
        let (bytes, skipped) = plan(true)
            .run_with_office(&active, |_, _| Err(anyhow!("missing")))
            .unwrap();
        assert_eq!(skipped, 1);
        let mut check = document::session();
        let merged = check.open_new("result.pdf", bytes).unwrap();
        assert_eq!(check.get(merged).unwrap().info.pages.len(), 2);
    }

    #[test]
    fn combine_reports_a_queued_office_file_with_no_location() {
        use super::*;
        use crate::combine::{FileLogo, sources::Pages};

        let sources = HashMap::from([(
            0,
            Source {
                name: "missing.docx".into(),
                path: None,
                doc: None,
                status: SourceStatus::QueuedOffice(FileLogo::Docs("DOCX".into())),
            },
        )]);
        let items = [Item {
            source: 0,
            pages: Pages::Page(0),
        }];
        let error = MergePlan::build(&sources, &items, Options::default()).err();
        assert!(error.is_some_and(|error| error.to_string().contains("missing.docx")));
    }
}
