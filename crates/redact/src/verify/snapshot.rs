//! The snapshot taken before applying (what is about to go) and the proof run on the output.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft_pdf::cos::content::Matrix;
use craft_pdf::cos::{Dict, Document, ObjRef, Object, SaveOptions, write_full};

use super::extract::extract_page;
use super::geometry::{Finding, check_geometry};
use super::sweep::{Acc, Needle, NeedleSet, bytes_hits, capture_needle, sweep_doc, walk_strings};
use super::util::{Ctx, count, latin1, sha256, squash, words};
use super::{Excision, Proof, ProofOptions, SURFACES, Status, Surface};
use crate::interp::{Mode, Removed, Scope, process};
use crate::verify::limits::MIN_NEEDLE;
use crate::{Mark, RedactError, Report, page_streams};

pub(super) struct RegionSnap {
    pub(super) page: usize,
    pub(super) region: [f64; 4],
    pub(super) mark: ObjRef,
    pub(super) runs: Vec<(Vec<u8>, String)>,
    /// The runs of one text operator joined, where it split them: `[(sec) (ret)] TJ` reads as
    /// `secret`, which a copy elsewhere in the file holds whole.
    pub(super) joined: Vec<(Vec<u8>, String)>,
    /// The character codes the runs hold (a composite font's codes are several bytes).
    pub(super) codes: usize,
}

pub(super) struct PageSnap {
    pub(super) sha: Option<String>,
    pub(super) text_ops: Option<usize>,
    pub(super) undecodable_ops: usize,
}

/// What redaction is about to remove, recorded before it does.
pub struct Snapshot {
    regions: Vec<RegionSnap>,
    pages: BTreeMap<usize, PageSnap>,
    needles: Vec<Needle>,
    /// Things that made the "before" side unreadable (reported on the text surface).
    problems: Vec<String>,
    /// The document's page text before redaction (decoded view, code view), for the allowance
    /// of needles added later.
    src: (String, String),
    /// The names of the document (structure redaction never edits), for the name allowance of
    /// needles added later.
    names: BTreeMap<Vec<u8>, usize>,
    /// Digests of the decoded content of the streams this run created to draw the redaction
    /// boxes and labels (see [`Snapshot::set_overlay_streams`]).
    overlay: HashSet<String>,
}

impl std::fmt::Debug for Snapshot {
    // The snapshot holds what is about to be redacted: never print it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot").field("regions", &self.regions.len()).field("needles", &self.needles.len()).finish()
    }
}

impl Snapshot {
    /// Record what redacting the marks on `pages` (0-based; `None` = all) will remove. Call it
    /// before [`apply`](crate::apply); it changes nothing.
    pub fn capture(doc: &Document, pages: Option<&[usize]>) -> Result<Snapshot, RedactError> {
        let requested = pages.map(|pages| pages.iter().copied().collect::<HashSet<_>>());
        let all = crate::marks(doc);
        let chosen: Vec<_> = all.iter().filter(|mark| requested.as_ref().is_none_or(|pages| pages.contains(&mark.page))).collect();
        if chosen.is_empty() {
            return Err(RedactError::NothingToApply);
        }
        Snapshot::capture_marks(doc, &chosen)
    }

    pub(crate) fn capture_marks(doc: &Document, chosen: &[&Mark]) -> Result<Snapshot, RedactError> {
        let mut capture = Capture::default();
        let mut selected = BTreeMap::<usize, Vec<&Mark>>::new();
        for &mark in chosen {
            selected.entry(mark.page).or_default().push(mark);
        }
        let source = baya_pdf_model::pages(doc);
        let ctx = Ctx::new(HashSet::new());
        let mut images = craft_pdf::cos::ImageBudget::new(doc);
        for (index, marks) in selected {
            let page = source.get(index).ok_or(RedactError::Unreadable(index + 1))?;
            capture.prepare_page(doc, page, index, &marks, &mut images)?;
        }
        capture.read_source(doc, &source, &ctx);
        Ok(capture.finish(doc, &ctx))
    }

    /// Tell the proof which streams this run created to draw the redaction boxes and labels
    /// (`created`: references into `doc`, the document after `apply`). Call it before
    /// [`prove`](Snapshot::prove) / [`prove_saved`](Snapshot::prove_saved).
    ///
    /// Those streams paint over the regions on purpose and may show label text, so the proof
    /// leaves them out of the text sweep and the paint check. They are recognised by the digest
    /// of their decoded content (a save renumbers objects, so references would not survive it),
    /// and *only* those: a stream that merely carries a `/PCMark /Redaction` key in the input is
    /// not exempt. Streams that can't be read here are an error; nothing is then exempted.
    pub fn set_overlay_streams(&mut self, doc: &Document, created: &[ObjRef]) -> Result<(), RedactError> {
        self.overlay.clear();
        let ctx = Ctx::new(HashSet::new());
        let mut loaded = HashSet::new();
        let mut digests = HashSet::new();
        for &reference in created.iter().filter(|&&reference| loaded.insert(reference)) {
            if doc.generation(reference.num) != reference.generation {
                return Err(RedactError::OverlayUnreadable);
            }
            let value = doc.try_get(reference.num).map_err(|_| RedactError::OverlayUnreadable)?;
            let Object::Stream(stream) = &*value else { return Err(RedactError::OverlayUnreadable) };
            let data = ctx.decode(doc, stream).map_err(|()| RedactError::OverlayUnreadable)?;
            digests.insert(sha256(&[data]));
        }
        self.overlay = digests;
        Ok(())
    }

    /// Also look for these strings in the output: text that left the document by another route
    /// than a page's glyphs (a removed annotation's `/Contents` or `/RC`, a form field's value).
    /// Each is searched whole, on every surface. A string that also legitimately remains as page
    /// text is counted on the page-content surfaces only (as for the removed glyph runs).
    /// Strings that are blank or shorter than the minimum needle are ignored.
    pub fn add_removed_strings(&mut self, strings: &[String]) {
        let mut added = Vec::new();
        {
            let mut known: HashSet<&str> = self.needles.iter().filter(|needle| !needle.raw_view).map(|needle| needle.key.as_str()).collect();
            let keys: Vec<_> = strings
                .iter()
                .map(|string| {
                    let shown = string.trim();
                    (shown, squash(shown))
                })
                .filter(|(_, key)| key.chars().take(MIN_NEEDLE).count() >= MIN_NEEDLE)
                .collect();
            for (shown, key) in &keys {
                if known.insert(key) {
                    added.push(capture_needle(false, (*shown).to_owned(), key.clone(), None));
                }
            }
        }
        for mut needle in added {
            needle.allowance = count(&self.src.0, &needle.key);
            let ctx = Ctx::new(HashSet::new());
            if let Some(count) = count_name_matches(&self.names, &needle, &ctx) {
                needle.name_allowance = count;
            } else {
                self.problems.push("the name allowances could not be counted in full, so names are swept with none of them allowed".into());
            }
            self.needles.push(needle);
        }
    }

    /// Serialize `doc` the way a save would and sweep the result. The output is re-opened with
    /// `password`, the credentials the caller opened the document with (`None` tries the empty
    /// password): a save of an encrypted document is itself encrypted, and a proof that could
    /// not read its own subject would prove nothing.
    pub fn prove(&self, doc: &Document, password: Option<&str>, opts: &ProofOptions) -> Proof {
        match write_full(doc, &SaveOptions::default()) {
            Ok(bytes) => self.prove_inner(Arc::new(bytes), Some(doc), password, opts),
            Err(e) => {
                let mut p = self.prove_inner(Arc::new(Vec::new()), None, password, opts);
                p.failures.push(format!("the document could not be serialized for the sweep: {e}"));
                p
            }
        }
    }

    /// Sweep an already saved file (for example an incrementally saved one, whose earlier
    /// revision still holds the original content). The file is opened with `password`, the
    /// credentials it is read with.
    pub fn prove_saved(&self, bytes: &[u8], password: Option<&str>, opts: &ProofOptions) -> Proof {
        self.prove_inner(Arc::new(bytes.to_vec()), None, password, opts)
    }

    fn prove_inner(&self, bytes: Arc<Vec<u8>>, live: Option<&Document>, password: Option<&str>, opts: &ProofOptions) -> Proof {
        let mut acc = Acc::new(Ctx::new(self.overlay.clone()));
        let mut failures: Vec<String> = Vec::new();
        for p in &self.problems {
            acc.problem(Surface::ExtractedText, p.clone());
        }
        // Always the caller's credentials, never unconditionally the empty password: a
        // document whose user password is not empty must be provable with that password, and
        // must fail closed (an unswept output, never a false pass) without it.
        let parsed = if bytes.is_empty() { None } else { Document::open_with_password(bytes.clone(), password).ok() };
        match &parsed {
            Some(out) => sweep_doc(&self.needles, out, &bytes, 0, "", &mut acc),
            None => {
                let why = "the output could not be read back".to_string();
                for s in SURFACES {
                    acc.problem(s, why.clone());
                }
                failures.push(why);
            }
        }
        if live.is_some_and(|d| !d.full_save_required()) {
            acc.survivor(Surface::Revisions, "the document would be saved as an incremental update, keeping the original revision".into(), None);
        }

        let mut needle_counts = vec![NeedleCounts::default(); self.regions.len()];
        for (index, needle) in self.needles.iter().enumerate() {
            let survived = usize::from(acc.failed_needles.contains(&index));
            let retained = usize::from(needle.allowance > 0);
            for &owner in &needle.owners {
                if let Some(counts) = needle_counts.get_mut(owner) {
                    counts.survived += survived;
                    counts.retained += retained;
                }
            }
        }
        // Capture visits pages in ascending order. Process that same sequence in
        // place so the indices of needles and marks stay aligned, including on
        // missing pages. Only one page of geometry needs to be live at a time.
        let pages = parsed.as_ref().map(baya_pdf_model::pages).unwrap_or_default();
        let mut entries = Vec::with_capacity(self.regions.len());
        for group in self.regions.chunk_by(|a, b| a.page == b.page) {
            let number = group[0].page;
            let input = self.pages.get(&number);
            let output = parsed.as_ref().zip(pages.get(number)).map(|(doc, page)| (doc, &page.dict));
            let observations = PageEvidence::inspect(output, parsed.is_some(), group, &acc.ctx);
            for (region, problems) in group.iter().zip(&observations.by_region) {
                let counts = needle_counts[entries.len()];
                let report = region.report(input, &observations, problems, counts, opts.include_plaintext);
                if matches!(report.status, Status::Failed | Status::Unverifiable) {
                    failures.push(format!("page {} region {:?}: {}", number.saturating_add(1), region.region, report.detail));
                }
                entries.push(report);
            }
        }
        let surfaces = acc.finish();
        for surface in &surfaces {
            let kind = surface.surface;
            if surface.survivors != 0 {
                failures.push(format!("{kind:?}: {} survivor(s) at {}", surface.survivors, surface.locations.join(", ")));
            }
            failures.extend(surface.problems.iter().map(|issue| format!("{kind:?} could not be swept: {issue}")));
        }
        Proof { failures, entries, surfaces }
    }
}

#[derive(Clone, Copy, Default)]
struct NeedleCounts {
    survived: usize,
    retained: usize,
}

struct PageEvidence {
    digest: Option<String>,
    operators: Option<usize>,
    by_region: Vec<Vec<Finding>>,
}

impl PageEvidence {
    fn inspect(output: Option<(&Document, &Dict)>, readable: bool, group: &[RegionSnap], ctx: &Ctx) -> Self {
        let mut by_region = vec![Vec::new(); group.len()];
        let Some((doc, page)) = output else {
            if readable {
                for observed in &mut by_region {
                    observed.push(Finding::Missing);
                }
            }
            return Self { digest: None, operators: None, by_region };
        };
        let bounds: Vec<_> = group.iter().map(|region| region.region).collect();
        let (digest, operators, glyphs) = page_after(doc, page, ctx, &bounds);
        for (index, observed) in by_region.iter_mut().enumerate() {
            match glyphs.as_ref().and_then(|sizes| sizes.get(index)) {
                Some(0) => {}
                Some(&count) => observed.push(Finding::Text(count)),
                None => observed.push(Finding::Unverifiable("the page text can't be placed, so what still shows under the region can't be checked")),
            }
        }
        for (position, observation) in check_geometry(doc, page, &bounds, ctx) {
            if let Some(observed) = by_region.get_mut(position) {
                observed.push(observation);
            }
        }
        Self { digest, operators, by_region }
    }
}

impl RegionSnap {
    fn report(&self, before: Option<&PageSnap>, after: &PageEvidence, observations: &[Finding], counts: NeedleCounts, plaintext: bool) -> Excision {
        let mut notes = Vec::new();
        let mut failed = counts.survived > 0;
        let mut uncertain = false;
        if failed {
            notes.push(format!("{} removed string(s) still found", counts.survived));
        }
        for problem in observations {
            match problem {
                Finding::Unverifiable(message) => {
                    uncertain = true;
                    notes.push((*message).into());
                    continue;
                }
                Finding::Text(n) => notes.push(format!("{n} glyph(s) still show inside the region (placed independently of the redaction)")),
                Finding::Missing => notes.push("the page is missing from the output".into()),
                Finding::Shading => notes.push("a shading still paints inside the region".into()),
                Finding::Path => notes.push("a path still paints inside the region".into()),
                Finding::Image => notes.push("an image still carries pixels under the region".into()),
            }
            failed = true;
        }

        let empty = self.runs.is_empty();
        let digests = before.and_then(|page| page.sha.as_ref()).zip(after.digest.as_ref());
        let issue = match digests {
            None => Some("the page content can't be read on one side, so it can't be compared"),
            Some((old, new)) if !empty && old == new => Some("glyphs were removed but the page content is unchanged"),
            _ => None,
        };
        if let Some(message) = issue {
            failed = true;
            notes.push(message.into());
        }
        if !failed && empty && before.is_some_and(|page| page.undecodable_ops != 0) {
            uncertain = true;
            notes.push("the page draws text that can't be decoded, so \"no text in the region\" can't be checked".into());
        }
        if counts.retained > 0 {
            notes.push(format!("{} string(s) also remain in retained content; only a surplus over those copies counts", counts.retained));
        }
        let status = match (failed, uncertain, empty) {
            (true, _, _) => Status::Failed,
            (_, true, _) => Status::Unverifiable,
            (_, _, true) => Status::VerifiedNoTextInRegion,
            _ => Status::Verified,
        };
        Excision {
            status,
            detail: notes.join("; "),
            mark: self.mark,
            page: self.page,
            region: self.region,
            text_ops_before: before.and_then(|page| page.text_ops),
            text_ops_after: after.operators,
            page_sha256_after: after.digest.clone(),
            runs_removed: self.runs.len(),
            codes_removed: self.codes,
            removed_text: plaintext.then(|| self.runs.iter().map(|run| run.1.clone()).collect()),
        }
    }
}

/// Every name of the document (the values, wherever an object holds them), with how often
/// each occurs.
#[derive(Default)]
struct Capture {
    regions: Vec<RegionSnap>,
    pages: BTreeMap<usize, PageSnap>,
    source: (String, String),
    removed: (String, String),
    problems: Vec<String>,
}

impl Capture {
    fn prepare_page(
        &mut self,
        doc: &Document,
        page: &baya_pdf_model::Page,
        index: usize,
        marks: &[&Mark],
        images: &mut craft_pdf::cos::ImageBudget,
    ) -> Result<(), RedactError> {
        let offset = self.regions.len();
        let mut rects = Vec::new();
        for mark in marks {
            for &bounds in &mark.rects {
                rects.push(bounds);
                self.regions.push(RegionSnap { page: index, region: bounds, mark: mark.obj, runs: Vec::new(), joined: Vec::new(), codes: 0 });
            }
        }
        let mut budget = craft_pdf::cos::DecodeBudget::page();
        let (_, streams) = crate::page_streams_within(doc, &page.dict, index, &mut budget)?;
        let resources = crate::with_resources(doc, &page.dict, Clone::clone);
        let mut scratch = doc.clone();
        let mut report = Report::default();
        let mut scope = Scope::new(&rects, Mode::Apply, &mut report, budget, images);
        scope.removed = Some(Vec::new());
        process(&mut scratch, &mut scope, &streams, &resources, Matrix::IDENTITY);
        let removed = scope.removed.take().unwrap_or_default();
        let lines = joined(&removed);
        let mut seen = HashSet::new();
        for line in &lines {
            if seen.insert((line.op, line.at, line.raw.as_slice())) {
                self.removed.0.push('\u{1}');
                self.removed.0.push_str(&squash(&line.text));
                self.removed.1.push('\u{1}');
                self.removed.1.push_str(&squash(&latin1(&line.raw)));
            }
        }
        for line in lines {
            if line.pieces > 1
                && let Some(region) = self.regions.get_mut(offset + line.rect)
            {
                region.joined.push((line.raw, line.text));
            }
        }
        for run in removed {
            if let Some(region) = self.regions.get_mut(offset + run.rect) {
                region.codes += run.codes;
                region.runs.push((run.raw, run.text));
            }
        }
        self.pages.insert(index, PageSnap { sha: Some(sha256(&streams)), text_ops: None, undecodable_ops: 0 });
        Ok(())
    }

    fn read_source(&mut self, doc: &Document, pages: &[baya_pdf_model::Page], ctx: &Ctx) {
        for (index, page) in pages.iter().enumerate() {
            match extract_page(doc, &page.dict, ctx, &[]) {
                Ok(extracted) => {
                    if let Some(snapshot) = self.pages.get_mut(&index) {
                        snapshot.text_ops = Some(extracted.glyph_ops);
                        snapshot.undecodable_ops = extracted.undecodable_ops;
                    }
                    self.source.0.push_str(&extracted.text);
                    self.source.1.push_str(&extracted.raw);
                }
                Err(()) => self
                    .problems
                    .push(format!("page {} of the source can't be read, so strings left on it can't be told from removed ones", index + 1)),
            }
        }
    }

    fn finish(mut self, doc: &Document, ctx: &Ctx) -> Snapshot {
        let mut set = NeedleSet::default();
        for (index, region) in self.regions.iter().enumerate() {
            for (raw, text) in region.runs.iter().chain(&region.joined) {
                for (raw_view, whole) in [(false, text.trim().to_owned()), (true, latin1(raw))] {
                    if squash(&whole).is_empty() {
                        continue;
                    }
                    set.add(raw_view, whole.clone(), index);
                    for word in words(&whole).into_iter().filter(|&word| word != whole) {
                        set.add(raw_view, word.to_owned(), index);
                    }
                }
            }
        }

        let mut needles = set.into_vec();
        for (source, removed, raw) in [(&self.source.0, &self.removed.0, false), (&self.source.1, &self.removed.1, true)] {
            let totals = super::sweep::key_counts(&needles, source, raw, ctx);
            let cuts = super::sweep::key_counts(&needles, removed, raw, ctx);
            if let (Some(source), Some(cuts)) = (totals, cuts) {
                let removed: HashMap<_, _> = cuts.into_iter().collect();
                for (index, occurrences) in source {
                    needles[index].allowance = occurrences.saturating_sub(removed.get(&index).copied().unwrap_or_default());
                }
            } else {
                self.problems.push("the source text allowances could not be counted in full".into());
            }
        }
        let names = all_names(doc);
        let mut incomplete_names = false;
        for needle in &mut needles {
            if let Some(allowance) = count_name_matches(&names, needle, ctx) {
                needle.name_allowance = allowance;
            } else {
                incomplete_names = true;
            }
        }
        if incomplete_names {
            self.problems.push("the name allowances could not be counted in full, so names are swept with none of them allowed".into());
        }
        Snapshot { regions: self.regions, pages: self.pages, needles, problems: self.problems, src: self.source, names, overlay: HashSet::new() }
    }
}

fn all_names(doc: &Document) -> BTreeMap<Vec<u8>, usize> {
    let mut names = BTreeMap::<Vec<u8>, usize>::new();
    for (_, object) in doc.scan_objects() {
        walk_strings(&object, 0, &mut |value| {
            if let Object::Name(name) = value {
                if let Some(count) = names.get_mut(name) {
                    *count = count.saturating_add(1);
                } else {
                    names.insert(name.clone(), 1);
                }
            }
        });
    }
    names
}

/// How many of `names` carry `needle`, by the same search the sweep runs on a name. `None`
/// when the search work ran out: an unknown allowance must not read as "none allowed", so the
/// caller reports that (and sweeps names with no allowance).
fn count_name_matches(names: &BTreeMap<Vec<u8>, usize>, needle: &Needle, ctx: &Ctx) -> Option<usize> {
    if needle.short() {
        return Some(0);
    }
    names.iter().try_fold(0usize, |count, (name, occurrences)| {
        let matched = !bytes_hits(std::slice::from_ref(needle), name, MIN_NEEDLE, ctx)?.is_empty();
        Some(if matched { count.saturating_add(*occurrences) } else { count })
    })
}

/// The page's content digest and glyph-operator count in the output, and per region the glyphs
/// still placed inside it (`None` when the page's text can't be placed). The digest covers the
/// page's content as `apply` left it, the overlay streams included.
pub(super) fn page_after(doc: &Document, page: &Dict, ctx: &Ctx, regions: &[[f64; 4]]) -> (Option<String>, Option<usize>, Option<Vec<usize>>) {
    let sha = page_streams(doc, page, 0).ok().map(|(_, d)| sha256(&d));
    let e = extract_page(doc, page, ctx, regions).ok();
    (sha, e.as_ref().map(|e| e.glyph_ops), e.map(|e| e.shown_in))
}

/// One text operator's removed runs under one region, as a reader takes them: joined.
struct Line {
    rect: usize,
    op: usize,
    at: (usize, usize),
    raw: Vec<u8>,
    text: String,
    pieces: usize,
}

/// The runs of `removed` joined by text operator and region, in the order they were shown.
fn joined(removed: &[Removed]) -> Vec<Line> {
    let mut offsets = HashMap::new();
    let mut lines = Vec::<Line>::new();
    for run in removed {
        let index = *offsets.entry((run.op, run.rect)).or_insert_with(|| {
            let next = lines.len();
            lines.push(Line { rect: run.rect, op: run.op, at: run.at, raw: Vec::new(), text: String::new(), pieces: 0 });
            next
        });
        let line = &mut lines[index];
        line.raw.extend_from_slice(&run.raw);
        line.text.push_str(&run.text);
        line.pieces += 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(rect: usize, op: usize, place: usize, text: &str) -> Removed {
        Removed { rect, raw: text.as_bytes().to_vec(), text: text.to_string(), codes: text.len(), op, at: (place, 0) }
    }

    #[test]
    fn a_word_split_across_a_tj_array_is_one_line_for_each_region() {
        let lines = joined(&[run(0, 1, 0, "sec"), run(1, 1, 0, "sec"), run(0, 1, 1, "ret"), run(1, 1, 1, "ret"), run(0, 2, 0, "other")]);
        let shown: Vec<(usize, usize, &str, usize)> = lines.iter().map(|l| (l.rect, l.op, l.text.as_str(), l.pieces)).collect();
        assert_eq!(shown, [(0, 1, "secret", 2), (1, 1, "secret", 2), (0, 2, "other", 1)]);
    }

    #[test]
    fn overlapping_marks_are_one_copy_and_two_copies_stay_two() {
        // Under two marks at once: the same operator, place and bytes, so one copy was cut.
        let both = joined(&[run(0, 1, 0, "word"), run(1, 1, 0, "word")]);
        let mut seen = HashSet::new();
        assert_eq!(both.iter().filter(|l| seen.insert((l.op, l.at, l.raw.clone()))).count(), 1);
        // The same word twice in one array, one under each mark: two copies were cut.
        let apart = joined(&[run(0, 1, 0, "word"), run(1, 1, 2, "word")]);
        let mut seen = HashSet::new();
        assert_eq!(apart.iter().filter(|l| seen.insert((l.op, l.at, l.raw.clone()))).count(), 2);
    }

    #[test]
    fn a_spent_decode_budget_is_told_apart() {
        assert!(!Ctx::new(HashSet::new()).decode_spent());
        assert!(Ctx::with_decode_left(0).decode_spent());
    }
}
