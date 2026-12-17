use super::carry::{Mark, add_outline, collect_attachments, set_attachments, source_outline, write_outline_level};
use super::{Dict, Document, FieldConflicts, HashMap, HashSet, ObjRef, Object, OrganizeError, import_from_page_index, import_pages_mapped, rebuild};

/// A new document containing copies of `pages` from `src` (Extract Pages / Split).
/// Document information (title, author…) is carried over, and so is the print standard the
/// source declares (PDF/X: its output intents and identification, #263), and the bookmarks that
/// go to the copied pages.
pub fn extract_pages(src: &Document, pages: &[usize]) -> Result<Document, OrganizeError> {
    let source = crate::walk(src)?;
    extract_indexed(src, &source, pages, &crate::pdfx::PrintStandard::of(src))
}

fn extract_indexed(
    src: &Document,
    source: &[(ObjRef, Dict)],
    pages: &[usize],
    standard: &crate::pdfx::PrintStandard,
) -> Result<Document, OrganizeError> {
    let mut out = Document::new_empty();
    let mut labels = Vec::new();
    let mut has_labels = false;
    crate::labels::collect_page_labels(src, pages, 0, &mut labels, &mut has_labels)?;
    // One source: nothing to deduplicate. Its fields keep their names (a source with two
    // same-named field roots stays one field, as it was), so Extract and Split never rename.
    let imported = import_from_page_index(&mut out, src, source, pages, 0, FieldConflicts::Merge)?;
    crate::labels::finish_page_labels(&mut out, &labels, has_labels)?;
    // The bookmarks of these pages come along, mapped to the copies (#4020).
    let outline = source_outline(src, imported.page_map, false);
    if !outline.is_empty() {
        let root = crate::outline::container(&mut out, &[])?;
        if let Some((first, last, _)) = write_outline_level(&mut out, root, &outline)? {
            out.update_dict(root, |d| {
                d.set(b"First".to_vec(), Object::Ref(first));
                d.set(b"Last".to_vec(), Object::Ref(last));
            })?;
            let top = crate::outline::children(&out, root);
            crate::outline::relink_and_recount(&mut out, root, &top)?;
        }
    }
    for key in crate::INFO_KEYS {
        if let Some(v) = crate::info(src, key) {
            crate::set_info(&mut out, key, &v)?;
        }
    }
    // After the title: the XMP packet repeats it.
    crate::pdfx::carry(&mut out, Some(src), standard, imported.objects)?;
    // The pages share their source's resource dictionary, so the part would otherwise carry every
    // XObject the source lists — images and all (#204). Keep only what these pages draw.
    crate::prune::prune_unused_xobjects(&mut out)?;
    Ok(out)
}

/// How to split a document.
#[derive(Clone, Debug, PartialEq)]
pub enum SplitBy {
    /// Every `n` pages.
    PageCount(usize),
    /// Before each of these 0-based page indices (e.g. `[3, 7]` → 0–2, 3–6, 7–end).
    Before(Vec<usize>),
}

/// The page ranges (0-based, end-exclusive) a split produces.
pub fn split_ranges(page_count: usize, by: &SplitBy) -> Vec<std::ops::Range<usize>> {
    match by {
        SplitBy::PageCount(step) => {
            let advance = |start: &usize| {
                let next = start.saturating_add((*step).max(1));
                (next < page_count).then_some(next)
            };
            std::iter::successors((page_count != 0).then_some(0), advance).map(|start| start..advance(&start).unwrap_or(page_count)).collect()
        }
        SplitBy::Before(cuts) => {
            let mut boundaries = Vec::with_capacity(cuts.len().saturating_add(2));
            boundaries.push(0);
            boundaries.extend(cuts.iter().copied().filter(|&point| point < page_count));
            boundaries.push(page_count);
            boundaries.sort_unstable();
            boundaries.dedup();
            boundaries.windows(2).map(|pair| pair[0]..pair[1]).collect()
        }
    }
}

#[cfg(test)]
#[test]
fn page_count_splits_handle_extreme_steps_without_wrapping() {
    assert_eq!(split_ranges(3, &SplitBy::PageCount(0)), [0..1, 1..2, 2..3]);
    assert!(split_ranges(0, &SplitBy::PageCount(1)).is_empty());
    let step = usize::MAX - 1;
    assert_eq!(split_ranges(usize::MAX, &SplitBy::PageCount(step)), [0..step, step..usize::MAX]);
}

/// Split a document into several new documents.
pub fn split(src: &Document, by: &SplitBy) -> Result<Vec<Document>, OrganizeError> {
    let source = crate::walk(src)?;
    let standard = crate::pdfx::PrintStandard::of(src);
    split_ranges(source.len(), by).into_iter().map(|r| extract_indexed(src, &source, &r.collect::<Vec<_>>(), &standard)).collect()
}

/// What combining produced, beyond the document: the fields renamed to keep colliding names
/// separate (old fully-qualified name → new one), in order across all sources.
pub struct CombineOutcome {
    /// The combined document.
    pub doc: Document,
    /// Every field renamed while combining.
    pub renamed_fields: Vec<(String, String)>,
}

/// Combine whole documents, in order, into a new document. Each source gets a top-level
/// bookmark (its `title`) pointing to its first page, like Acrobat's Combine Files.
/// The source's own bookmarks are nested (collapsed) under its entry, and its document-level
/// attachments are carried over. When every source declares the same print standard (PDF/X
/// with the same output intent), so does the result.
pub fn combine(sources: &[(&str, &Document)]) -> Result<Document, OrganizeError> {
    combine_with(sources, FieldConflicts::Rename).map(|o| o.doc)
}

/// [`combine`] reporting what the conflict resolution renamed.
pub fn combine_with(sources: &[(&str, &Document)], conflicts: FieldConflicts) -> Result<CombineOutcome, OrganizeError> {
    combine_inputs(sources.iter().map(|&(title, document)| (title, document, None)), conflicts)
}

/// Combine Files with chosen pages: each source contributes `pages` (0-based, in that order;
/// `None` for all of them). A source whose pages are not all used brings only the bookmarks that
/// lead to its copied pages (and those above them), and none of its attachments.
pub fn combine_selected(sources: &[(&str, &Document, Option<&[usize]>)]) -> Result<Document, OrganizeError> {
    combine_selected_with(sources, FieldConflicts::Rename).map(|o| o.doc)
}

/// [`combine_selected`] reporting what the conflict resolution renamed.
pub fn combine_selected_with(sources: &[(&str, &Document, Option<&[usize]>)], conflicts: FieldConflicts) -> Result<CombineOutcome, OrganizeError> {
    combine_inputs(sources.iter().copied(), conflicts)
}

fn combine_inputs<'a>(
    sources: impl IntoIterator<Item = (&'a str, &'a Document, Option<&'a [usize]>)>,
    conflicts: FieldConflicts,
) -> Result<CombineOutcome, OrganizeError> {
    let mut result = Combiner::with_field_conflicts(conflicts);
    for (title, source, pages) in sources {
        result.add(title, source, pages)?;
    }
    result.finish_with_renames()
}

/// Combine Files one source at a time, with the same result as [`combine_selected`]. [`Combiner::add`]
/// copies a source's pages into the result and keeps only what the rest of the combine needs: its
/// bookmarks (read and mapped to the copied pages), its attachments (copied), and its document only
/// when it declares output intents. So each source can be dropped as soon as it is added, and a long
/// list holds one source at a time rather than all of them.
pub struct Combiner {
    out: Document,
    marks: Vec<Mark>,
    attachments: Vec<(Vec<u8>, Object)>,
    labels: Vec<crate::LabelRange>,
    has_labels: bool,
    print_agreement: Agreement,
    next_page: usize,
    /// How colliding field names are resolved as each source is added.
    field_conflicts: FieldConflicts,
    /// What adding sources renamed (old → new fully-qualified field name), in order.
    renamed_fields: Vec<(String, String)>,
}

enum Agreement {
    Empty,
    Shared(Box<Standard>),
    Different,
}

/// The first source's print standard (see [`Combiner`]).
struct Standard {
    declared: crate::pdfx::PrintStandard,
    /// The source objects the copied pages brought along, and their copies.
    objects: HashMap<ObjRef, ObjRef>,
    /// The source itself, kept only for its output intents, which are copied from it.
    source: Option<Document>,
}

impl Default for Combiner {
    fn default() -> Self {
        Self::new()
    }
}

impl Combiner {
    /// A combine with no sources yet, renaming colliding field names as sources are added.
    pub fn new() -> Self {
        Self::with_field_conflicts(FieldConflicts::Rename)
    }

    /// [`Combiner::new`] resolving colliding field names as `conflicts` says.
    pub fn with_field_conflicts(field_conflicts: FieldConflicts) -> Self {
        Self {
            out: Document::new_empty(),
            marks: Vec::new(),
            attachments: Vec::new(),
            labels: Vec::new(),
            has_labels: false,
            print_agreement: Agreement::Empty,
            next_page: 0,
            field_conflicts,
            renamed_fields: Vec::new(),
        }
    }

    /// What adding sources has renamed so far (old → new fully-qualified field name).
    pub fn renamed_fields(&self) -> &[(String, String)] {
        &self.renamed_fields
    }

    /// Add `src`'s `pages` (0-based, in that order; `None` for all of them) after the pages added so far,
    /// under a bookmark titled `title`. `src` need not outlive the call.
    pub fn add(&mut self, title: &str, src: &Document, pages: Option<&[usize]>) -> Result<(), OrganizeError> {
        let source = crate::walk(src)?;
        let count = source.len();
        let owned;
        let selected = if let Some(indices) = pages {
            if let Some(&bad) = indices.iter().find(|&&index| index >= count) {
                return Err(OrganizeError::NoSuchPage(bad));
            }
            indices
        } else {
            owned = (0..count).collect::<Vec<_>>();
            &owned
        };
        let mut labels = self.labels.clone();
        let mut has_labels = self.has_labels;
        crate::labels::collect_page_labels(src, selected, self.next_page, &mut labels, &mut has_labels)?;
        let imported = import_from_page_index(&mut self.out, src, &source, selected, self.next_page, self.field_conflicts)?;
        self.next_page += imported.pages.len();
        self.labels = labels;
        self.has_labels = has_labels;
        self.renamed_fields.extend(imported.renamed_fields);
        if let Some(first) = imported.pages.first() {
            let outline = source_outline(src, imported.page_map, true);
            self.marks.push(Mark { title: title.to_string(), page: *first, outline });
        }
        // Attachments belong to the whole file: they come along with all of its pages, not with a
        // selection of them.
        if selected.len() >= count && (selected.iter().copied().eq(0..count) || selected.iter().collect::<HashSet<_>>().len() == count) {
            collect_attachments(&mut self.out, src, &mut self.attachments)?;
        }
        match &mut self.print_agreement {
            Agreement::Empty => {
                let declared = crate::pdfx::PrintStandard::of(src);
                let source = declared.declares_output_intents().then(|| src.clone());
                self.print_agreement = Agreement::Shared(Box::new(Standard { declared, objects: imported.objects, source }));
            }
            Agreement::Shared(first) if !first.declared.same_as(&crate::pdfx::PrintStandard::of(src)) => {
                self.print_agreement = Agreement::Different;
            }
            Agreement::Shared(_) | Agreement::Different => {}
        }
        Ok(())
    }

    /// The combined document: the pages as added, the print standard of the first source when every
    /// source declares the same one, shared resources stored once, then the bookmarks and attachments.
    pub fn finish(self) -> Result<Document, OrganizeError> {
        self.finish_with_renames().map(|o| o.doc)
    }

    /// [`Combiner::finish`] reporting what the combine renamed.
    pub fn finish_with_renames(self) -> Result<CombineOutcome, OrganizeError> {
        let Combiner { mut out, marks, attachments, labels, has_labels, print_agreement, renamed_fields, .. } = self;
        if let Agreement::Shared(first) = print_agreement {
            crate::pdfx::carry(&mut out, first.source.as_ref(), &first.declared, first.objects)?;
        }
        // Sources often share fonts, images and profiles (or are the same file): store them once.
        let all: Vec<ObjRef> = out.object_numbers().into_iter().map(|n| ObjRef::new(n, out.generation(n))).collect();
        crate::dedupe::dedupe_resources(&mut out, &all, false);
        crate::labels::finish_page_labels(&mut out, &labels, has_labels)?;
        add_outline(&mut out, &marks)?;
        set_attachments(&mut out, attachments)?;
        Ok(CombineOutcome { doc: out, renamed_fields })
    }
}

/// One run of pages for [`combine_grouped`]: the file it comes from (`group`: runs with the same
/// group are one file split around, and give the same document), its title, the document, and
/// its pages (0-based, in that order; `None` for all of them).
pub type Run<'a> = (usize, &'a str, &'a Document, Option<&'a [usize]>);

/// Combine Files where a file's pages may be split into several runs with other files' pages
/// between them. Each file (group) is copied once, all its pages together, then the pages are put
/// in the runs' order: its links between its own pages and its form fields stay whole across its
/// runs, its attachments come along when its runs use all of its pages, and it gets one top-level
/// bookmark (the title of its first run) at its first page, its own bookmarks nested. Otherwise as [`combine_selected`] (print standard, shared resources).
pub fn combine_grouped(runs: &[Run<'_>]) -> Result<Document, OrganizeError> {
    combine_grouped_with(runs, FieldConflicts::Rename).map(|o| o.doc)
}

/// [`combine_grouped`] reporting what the conflict resolution renamed.
pub fn combine_grouped_with(runs: &[Run<'_>], conflicts: FieldConflicts) -> Result<CombineOutcome, OrganizeError> {
    let mut group_index = HashMap::new();
    let mut files: Vec<CombineGroup<&Document>> = Vec::new();
    for (position, &(group, title, document, chosen)) in runs.iter().enumerate() {
        let at = *group_index.entry(group).or_insert_with(|| {
            let at = files.len();
            files.push(CombineGroup { title: title.to_owned(), document, runs: Vec::new() });
            at
        });
        files[at].runs.push((position, chosen.map(<[usize]>::to_vec)));
    }
    combine_ordered_groups(files.into_iter().map(Ok), conflicts)
}

/// One document's selected runs. Each run holds its position in the final order
/// and its page selection. Supply documents in first-run order for bookmark and
/// field-conflict ordering.
pub struct CombineGroup<D> {
    pub title: String,
    pub document: D,
    pub runs: Vec<(usize, Option<Vec<usize>>)>,
}

/// Import each document once, retaining only copied pages and the metadata needed
/// for final ordering. The first source can remain alive for its output intents.
pub fn combine_ordered_groups<D, E>(
    files: impl IntoIterator<Item = Result<CombineGroup<D>, E>>,
    conflicts: FieldConflicts,
) -> Result<CombineOutcome, E>
where
    D: std::borrow::Borrow<Document>,
    E: From<OrganizeError>,
{
    struct ImportedFile {
        copies: Vec<ObjRef>,
        selection: Vec<usize>,
        labels: crate::labels::SourceLabels,
    }

    let mut out = Document::new_empty();
    let mut marks = Vec::new();
    let mut attachments = Vec::new();
    let mut imported_files = Vec::new();
    let mut renamed_fields = Vec::new();
    let mut agreement = Agreement::Empty;
    let mut slices = Vec::new();
    let mut at = 0;
    for file in files {
        let CombineGroup { title, document, runs } = file?;
        let src = document.borrow();
        let count = crate::page_count(src)?;
        let mut selection = Vec::new();
        let file_index = imported_files.len();
        for (ordinal, chosen) in runs {
            let start = selection.len();
            if let Some(chosen) = chosen {
                if let Some(&bad) = chosen.iter().find(|&&index| index >= count) {
                    return Err(OrganizeError::NoSuchPage(bad).into());
                }
                selection.extend(chosen);
            } else {
                selection.extend(0..count);
            }
            slices.push((ordinal, file_index, start..selection.len()));
        }
        let imported = import_pages_mapped(&mut out, src, &selection, at, conflicts)?;
        at += imported.pages.len();
        renamed_fields.extend(imported.renamed_fields);
        if let Some(&first) = imported.pages.first() {
            marks.push(Mark { title, page: first, outline: source_outline(src, imported.page_map, true) });
        }
        if selection.iter().copied().collect::<HashSet<_>>().len() == count {
            collect_attachments(&mut out, src, &mut attachments)?;
        }
        imported_files.push(ImportedFile { copies: imported.pages, selection, labels: crate::labels::SourceLabels::read(src) });
        match &agreement {
            Agreement::Empty => {
                let declared = crate::pdfx::PrintStandard::of(src);
                let source = declared.declares_output_intents().then(|| src.clone());
                agreement = Agreement::Shared(Box::new(Standard { declared, objects: imported.objects, source }));
            }
            Agreement::Shared(first) if !first.declared.same_as(&crate::pdfx::PrintStandard::of(src)) => {
                agreement = Agreement::Different;
            }
            Agreement::Shared(_) | Agreement::Different => {}
        }
    }
    // A file's first run comes before its others, and its pages were copied in
    // run order, so its top-level bookmark targets its first page shown.
    slices.sort_unstable_by_key(|(ordinal, _, _)| *ordinal);
    let mut order: Vec<(ObjRef, Dict)> = Vec::with_capacity(at);
    let mut labels = Vec::new();
    let mut has_labels = false;
    for (_, file, slice) in slices {
        let at = order.len();
        let imported = &imported_files[file];
        order.extend(imported.copies[slice.clone()].iter().map(|&page| (page, Dict::new())));
        imported.labels.collect(&imported.selection[slice], at, &mut labels, &mut has_labels)?;
    }
    rebuild(&mut out, &order)?;
    if let Agreement::Shared(first) = agreement {
        crate::pdfx::carry(&mut out, first.source.as_ref(), &first.declared, first.objects)?;
    }
    let all: Vec<ObjRef> = out.object_numbers().into_iter().map(|n| ObjRef::new(n, out.generation(n))).collect();
    crate::dedupe::dedupe_resources(&mut out, &all, false);
    crate::labels::finish_page_labels(&mut out, &labels, has_labels)?;
    add_outline(&mut out, &marks)?;
    set_attachments(&mut out, attachments)?;
    Ok(CombineOutcome { doc: out, renamed_fields })
}
