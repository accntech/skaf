use super::{Args, Automation, Result, Value, child, failed, json, with_warnings, write_atomic};
use crate::printing::bad;
use baya_pdf_engine::{
    DocId,
    ocr::{self, ConfidenceBand, MergeStrategy, OcrPage, OcrSettings, OutputMode, PlacedWord},
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

fn shared_file_names(paths: &[PathBuf]) -> Vec<String> {
    let mut once = HashSet::new();
    let mut duplicates = BTreeSet::new();
    let mut groups = std::collections::BTreeMap::new();
    for file in paths {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let canonical = if cfg!(windows) {
            name.trim_end_matches(['.', ' ']).to_lowercase()
        } else if cfg!(target_os = "macos") {
            name.to_lowercase()
        } else {
            name.to_string()
        };
        if !once.insert(canonical.clone()) {
            duplicates.insert(canonical.clone());
        }
        let spellings = groups.entry(canonical).or_insert_with(BTreeSet::new);
        spellings.insert(name.into_owned());
    }
    duplicates.into_iter().flat_map(|k| groups.remove(&k).unwrap_or_default()).collect()
}
fn pages_json(pages: &[OcrPage], allow_copy: bool) -> Value {
    let mut total = 0;
    let mut results = Vec::with_capacity(pages.len());
    for item in pages {
        let mut row = json!({"page":item.page+1});
        total += item.words.len();
        if let Some(note) = &item.skipped {
            row["skipped"] = json!(note)
        } else {
            row["words"] = json!(item.words.len());
            row["already_on_page"] = json!(item.already_on_page);
            if allow_copy {
                row["text"] = Value::String(item.text())
            }
            if !item.notes.is_empty() {
                row["notes"] = json!(item.notes)
            }
        }
        results.push(row)
    }
    let mut data = json!({"words":total});
    data["pages"] = Value::Array(results);
    data
}
fn word_box(word: &PlacedWord, page: &baya_pdf_render::PageInfo) -> [f32; 4] {
    let view = |[x, y]: [f64; 2]| page.user_to_view(x as f32, y as f32);
    let sum = |a: [f64; 2], b: [f64; 2]| [a[0] + b[0], a[1] + b[1]];
    let [mut x, mut y] = view(word.origin);
    let (mut right, mut bottom) = (x, y);
    let end = sum(word.origin, word.across);
    for corner in [end, sum(word.origin, word.up), sum(end, word.up)] {
        let [u, v] = view(corner);
        right = right.max(u);
        bottom = bottom.max(v);
        x = x.min(u);
        y = y.min(v)
    }
    [x, y, right - x, bottom - y]
}
fn review_json(found: &[OcrPage], info: &[baya_pdf_render::PageInfo]) -> Result<Value> {
    let mut output = Vec::with_capacity(found.len());
    let (mut total, mut suspects) = (0usize, 0usize);
    let tenths = |n: f32| (10. * n).round() / 10.;
    for scan in found {
        let page = info.get(scan.page).ok_or_else(|| failed("OCR page is outside the document"))?;
        let mut words = Vec::with_capacity(scan.words.len());
        for word in &scan.words {
            let suspect = ocr::is_suspect(word.confidence);
            suspects += usize::from(suspect);
            let band = word.confidence.map(|n| match ocr::band_for(n) {
                ConfidenceBand::Low => "low",
                ConfidenceBand::High => "high",
                ConfidenceBand::Medium => "medium",
            });
            words.push(json!({"box":word_box(word,page),"text":word.text,"suspect":suspect,"confidence":word.confidence.map(tenths),"source":word.source,"band":band}))
        }
        total += words.len();
        let mut row = json!({"already_on_page":scan.already_on_page,"page":scan.page+1,"mean_confidence":scan.mean_confidence().map(tenths)});
        row["words"] = Value::Array(words);
        if let Some(reason) = &scan.skipped {
            row["skipped"] = json!(reason)
        }
        output.push(row)
    }
    let mut response = json!({"suspects":suspects,"words":total});
    response["pages"] = Value::Array(output);
    Ok(response)
}
impl Automation {
    pub(crate) fn ocr_settings(&self, a: &Args) -> Result<OcrSettings> {
        let mut config = OcrSettings::default();
        self.ocr_engine_args(a, &mut config)?;
        if let Some(dpi) = a.opt_num("dpi")? {
            config.dpi = dpi.clamp(72., 600.) as f32
        }
        let normalize = |k| a.opt_str(k).map(|s| s.map(|v| v.trim().to_ascii_lowercase().replace('_', "-")));
        config.strategy = match normalize("strategy")?.as_deref() {
            None => config.engine.default_strategy(),
            Some("rover" | "rover-vote" | "vote") => MergeStrategy::RoverVote,
            Some("confidence" | "confidence-weighted") => MergeStrategy::ConfidenceWeighted,
            Some("primary" | "primary-only") => MergeStrategy::PrimaryOnly,
            Some(raw) => return Err(bad(format!("unsupported strategy {raw:?} (primary, confidence or rover)"))),
        };
        config.output_mode = match normalize("output_mode")?.as_deref() {
            Some("editable" | "editable-text") => OutputMode::EditableText,
            Some("searchable" | "searchable-image") => OutputMode::Searchable,
            None => config.output_mode,
            Some(raw) => return Err(bad(format!("unsupported output mode {raw:?} (searchable or editable)"))),
        };
        let flag = |key, default| a.opt_bool(key).map(|v| v.unwrap_or(default));
        config.deskew = flag("deskew", config.deskew)?;
        config.auto_rotate = flag("auto_rotate", config.auto_rotate)?;
        config.denoise = flag("denoise", config.denoise)?;
        config.binarize = flag("binarize", config.binarize)?;
        config.skip_text_pages = flag("skip_text_pages", config.skip_text_pages)?;
        config.skip_text_files = flag("skip_text_files", config.skip_text_files)?;
        config.force_ocr = flag("force_ocr", config.force_ocr)?;
        Ok(config)
    }
    fn readers(&self, settings: &OcrSettings) -> Result<ocr::Recognizers> {
        let (roots, _) = self.addon_roots();
        ocr::recognizers_within(settings, Some(&roots), &|p| self.readable(p)).map_err(failed)
    }
    fn read_plan(&self, a: &Args, id: DocId) -> Result<(OcrSettings, Vec<usize>)> {
        let mut settings = self.ocr_settings(a)?;
        let selection = if a.get("pages").is_some() { self.pages(a, "pages")? } else { vec![] };
        let invalid = || bad("region must be [x0, y0, x1, y1] in points");
        if let Some(region) = a.nums::<4>("region").map_err(|_| invalid())? {
            let [page] = selection.as_slice() else { return Err(bad("region reads one page: name it in pages")) };
            let job = self.session.ocr_job(id, &selection, settings.clone()).ok_or_else(|| failed("the document could not be read"))?;
            let factor = f64::from(job.render_scale(*page));
            let pixels = region.map(|n| (n * factor) as f32);
            if pixels.iter().any(|v| !v.is_finite()) {
                return Err(invalid());
            }
            settings.region = Some(pixels);
        }
        Ok((settings, selection))
    }
    fn editable_path(&self, a: &Args, review: bool) -> Result<PathBuf> {
        let source = self.doc_to_copy(a)?.path.as_deref();
        let target = self.resolve(a.str("out")?, true)?;
        if target.symlink_metadata().is_ok() {
            if let Some(other) = source.and_then(|s| Path::new(s).canonicalize().ok())
                && target.canonicalize().is_ok_and(|p| p == other)
            {
                return Err(failed(if review {
                    "out is the source document; choose a new file"
                } else {
                    "out is the source document; the editable output is a new file, so choose another path"
                }));
            }
            let extra = if review { "" } else { "the editable output is a new file, so " };
            return Err(failed(format!("out already exists ({}); {extra}choose a path that does not exist yet", target.display())));
        }
        Ok(target)
    }

    pub(crate) fn ocr_recognize_files(&mut self, a: &Args) -> Result<Value> {
        let settings = self.ocr_settings(a)?;
        let paths = a.strs("paths")?;
        let dir = self.resolve(a.str("folder")?, true)?;
        let mut targets = Vec::with_capacity(paths.len());
        for name in &paths {
            self.resolve_for(name, crate::file_access::Access::Read, true)?;
            let filename = Path::new(name).file_name().and_then(|n| n.to_str()).unwrap_or("document.pdf");
            targets.push(child(&dir, filename))
        }
        let conflicts = shared_file_names(&targets);
        if !conflicts.is_empty() {
            return Err(bad(format!(
                "several paths share a file name, so their outputs in folder would overwrite each other (rename or run them separately): {}",
                conflicts.join(", ")
            )));
        }
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let existing: BTreeSet<_> = targets.iter().filter(|p| p.symlink_metadata().is_ok()).filter_map(|p| p.file_name()?.to_str()).collect();
        if !existing.is_empty() {
            let count = existing.len();
            let mut list = existing.into_iter().take(5).collect::<Vec<_>>().join(", ");
            if count > 5 {
                list.push_str(&format!(", and {} more", count - 5))
            }
            let label = if count == 1 { "a file of that name" } else { "files of those names" };
            return Err(failed(format!("the output folder already holds {label} (delete or move them, or choose another folder): {list}")));
        }
        let readers = self.readers(&settings)?;
        let mut rows = Vec::with_capacity(paths.len());
        let (mut written, mut skipped, mut words) = (0, 0, 0usize);
        for (source, target) in paths.into_iter().zip(targets) {
            let mut row = json!({"path":source});
            let run = || -> Result<_> {
                let resolved = self.resolve(source, false)?;
                let payload = crate::read_input(&resolved)?;
                let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("document.pdf");
                ocr::recognize_file(name, payload.into(), None, settings.clone(), &readers, self.session.javascript(), |_, _| true).map_err(failed)
            };
            match run() {
                Err(error) => row["error"] = json!(error.to_string()),
                Ok(result) => {
                    row["skipped_pages"] = Value::Array(result.pages.iter().filter(|p| p.skipped.is_some()).map(|p| json!(p.page + 1)).collect());
                    if result.skipped() {
                        skipped += 1;
                        row["skipped"] = json!(result.file_skipped)
                    } else {
                        let path = self.resolve(target.to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?;
                        crate::bates::publish_new(&path, &result.bytes)?;
                        written += 1;
                        let total = result.words();
                        words += total;
                        row["words"] = json!(total);
                        row["output"] = json!(path.to_string_lossy());
                        let threshold = settings.low_confidence_threshold;
                        if let Some((count, pages)) = ocr::low_confidence_pages(&result.pages, threshold) {
                            row["low_confidence"] = json!({"threshold":threshold,"pages":pages,"count":count})
                        }
                    }
                }
            }
            rows.push(row)
        }
        let mut out = json!({"recognized":written,"skipped_files":skipped,"words":words});
        out["files"] = Value::Array(rows);
        Ok(out)
    }
    pub(crate) fn ocr_recognize(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let copy = doc.allows_copying();
        let id = doc.id;
        let (settings, pages) = self.read_plan(a, id)?;
        let out = match settings.output_mode {
            OutputMode::EditableText => Some(self.editable_path(a, false)?),
            OutputMode::Searchable if a.get("out").is_some() => {
                return Err(bad("out is only used with output_mode editable; remove it, or choose editable"));
            }
            OutputMode::Searchable => None,
        };
        let engines = self.readers(&settings)?;
        if let Some(dest) = out {
            let job = self.session.ocr_job(id, &pages, settings).ok_or_else(|| failed("the document could not be read"))?;
            let scans = job.run(&engines, |_, _| true);
            let data = self.session.editable_ocr_bytes(id, &scans).map_err(failed)?;
            if let Some(parent) = dest.parent() {
                self.destination_dir(parent.to_str().ok_or_else(|| failed("output path is not UTF-8"))?)?;
            }
            crate::bates::publish_new(&dest, &data)?;
            let mut report = pages_json(&scans, copy);
            report["out"] = json!(dest.to_string_lossy());
            return Ok(report);
        }
        let (scans, events) = self.session.with_own_js_output(id, |s| s.recognize_text_with(id, &pages, settings, &engines)).map_err(failed)?;
        Ok(with_warnings(pages_json(&scans, copy), events.errors))
    }
    pub(crate) fn ocr_words(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc_to_copy(a)?;
        let id = doc.id;
        let retain = a.opt_bool("retain_review")? == Some(true);
        if retain && self.ocr_reviews.len() >= 8 && !self.ocr_reviews.contains_key(&id) {
            return Err(failed("at most 8 OCR reviews may be retained; discard one first"));
        }
        let (setup, selection) = self.read_plan(a, id)?;
        let engines = self.readers(&setup)?;
        let job = self.session.ocr_job(id, &selection, setup).ok_or_else(|| failed("the document could not be read"))?;
        let saved = retain.then(|| job.guard.clone());
        let pages = job.run(&engines, |_, _| true);
        if pages.len() > 65536 {
            return Err(failed("at most 65536 OCR review pages are allowed"));
        }
        ocr::validate_ocr_words(pages.iter().flat_map(|scan| &scan.words)).map_err(failed)?;
        let mut out = review_json(&pages, &doc.info.pages)?;
        if let Some(guard) = saved {
            let handle =
                self.next_ocr_review.checked_add(1).filter(|n| i64::try_from(*n).is_ok()).ok_or_else(|| failed("OCR review handles exhausted"))?;
            self.next_ocr_review = handle;
            self.ocr_reviews.insert(id, crate::OcrReview { pages, guard, handle });
            out["review"] = json!(handle)
        }
        Ok(out)
    }
    pub(crate) fn ocr_review_apply(&mut self, a: &Args) -> Result<Value> {
        let id = self.doc(a)?.id;
        let handle = a.int("review")?;
        let retained = self
            .ocr_reviews
            .get(&id)
            .filter(|r| Some(r.handle) == u64::try_from(handle).ok())
            .ok_or_else(|| failed("unknown OCR review for this document; call ocr_words with retain_review"))?;
        if a.opt_bool("discard")? == Some(true) {
            if a.get("corrections").is_some() {
                return Err(bad("discard cannot include corrections"));
            }
            self.ocr_reviews.remove(&id);
            return Ok(json!({"discarded":handle}));
        }
        if let Some(reason) = self.session.stale_reason(&retained.guard) {
            return Err(failed(reason));
        }
        let dest = match a.opt_str("output_mode")? {
            None | Some("searchable") => {
                if a.get("out").is_some() {
                    return Err(bad("out is only for editable output"));
                }
                None
            }
            Some("editable") => Some(self.editable_path(a, true)?),
            _ => return Err(bad("output_mode must be searchable or editable")),
        };
        let reviewed = corrected(&retained.pages, a)?;
        let mut result = json!({"review":handle});
        if let Some(path) = dest {
            let bytes = self.session.editable_ocr_bytes(id, &reviewed).map_err(failed)?;
            crate::bates::publish_new(&path, &bytes)?;
            result["out"] = json!(path.to_string_lossy());
            result["words"] = json!(reviewed.iter().map(|p| p.words.len()).sum::<usize>())
        } else {
            result["applied"] = json!(self.session.apply_ocr_checked(id, &reviewed, &retained.guard).map_err(failed)?)
        }
        self.ocr_reviews.remove(&id);
        Ok(result)
    }

    pub(crate) fn ocr_dictionary(&mut self, a: &Args) -> Result<Value> {
        use ocr::dictionary;
        let items = |key: &str| -> Result<Vec<&str>> {
            let Some(raw) = a.get(key) else { return Ok(vec![]) };
            if raw.as_array().is_some_and(|v| v.len() > 65536) {
                return Err(failed("at most 65536 dictionary words are allowed"));
            }
            a.strs(key)
        };
        let additions = items("add")?;
        let removals = items("remove")?;
        let writing = a.get("add").is_some() || a.get("remove").is_some();
        let name = a.str("path")?;
        let leaf = Path::new(name).file_name().and_then(|s| s.to_str()).unwrap_or_default();
        if !leaf.starts_with("ocr-dictionary")
            || !leaf.ends_with(".txt")
            || leaf.len() > 64
            || leaf.bytes().any(|b| !b.is_ascii_alphanumeric() && !b"-._".contains(&b))
        {
            return Err(failed("path must name a dictionary file: ocr-dictionary-<language>.txt (letters, digits, '-', '_' and '.' only)"));
        }
        let path = self.resolve(name, writing)?;
        let exists = path.try_exists().map_err(failed)?;
        let input = if !exists && writing {
            String::new()
        } else {
            let file = self.resolve(name, false)?;
            let bytes =
                baya_pdf_engine::input::read_limited(&file, dictionary::MAX_BYTES as u64).map_err(|e| failed(format!("OCR dictionary: {e}")))?;
            String::from_utf8(bytes).map_err(|e| failed(format!("OCR dictionary: {e}")))?
        };
        let text = dictionary::update(&input, &additions, &removals).map_err(failed)?;
        let words = dictionary::words(&text).map_err(failed)?;
        if writing {
            if exists { write_atomic(&path, text.as_bytes())? } else { crate::bates::publish_new(&path, text.as_bytes())? }
        }
        Ok(json!({"count":words.len(),"words":words,"path":path.to_string_lossy()}))
    }
    pub(crate) fn ocr_status(&self) -> Result<Value> {
        let mut engines = vec![];
        for entry in ocr::engines_status().iter() {
            let mut row = json!({"available":entry.available,"id":entry.id});
            if let Some(program) = &entry.program {
                row["path"] = json!(program)
            }
            if let Some(problem) = &entry.why_not {
                row["unavailable"] = json!(problem)
            }
            if let Some(release) = &entry.version {
                row["version"] = json!(release)
            }
            engines.push(row)
        }
        let dirs = ocr::Models::search_dirs();
        let roots: Vec<_> = dirs.iter().map(|path| path.to_string_lossy()).collect();
        let languages: Vec<_> = ocr::LANGUAGES.iter().map(|(code, label)| json!({"name":label,"code":code})).collect();
        Ok(json!({"engines":engines,"languages":languages,"search_dirs":roots,"available":ocr::available()}))
    }
}
fn corrected<'a>(original: &'a [OcrPage], a: &Args) -> Result<std::borrow::Cow<'a, [OcrPage]>> {
    let entries = match a.get("corrections") {
        None => &[][..],
        Some(v) => v.as_array().ok_or_else(|| Args::wrong("corrections", "an array"))?.as_slice(),
    };
    if entries.len() > 65536 {
        return Err(failed("at most 65536 OCR corrections are allowed"));
    }
    let mut pages = std::borrow::Cow::Borrowed(original);
    if !entries.is_empty() {
        let indices: HashMap<_, _> = original.iter().enumerate().map(|(i, p)| (p.page, i)).collect();
        let mut used = HashSet::with_capacity(entries.len());
        let mut remaining = 4usize << 20;
        for item in entries {
            if item.as_object().is_none_or(|fields| fields.keys().any(|k| !["page", "word", "text"].contains(&k.as_str()))) {
                return Err(bad("corrections accept only page, word and text"));
            }
            let entry = Args(item);
            let offset =
                |k: &str| usize::try_from(entry.int(k)?).ok().and_then(|n| n.checked_sub(1)).ok_or_else(|| Args::wrong(k, "a 1-based position"));
            let (page, word) = (offset("page")?, offset("word")?);
            let new = entry.str("text")?;
            remaining = remaining.checked_sub(new.len()).ok_or_else(|| failed("OCR corrections exceed 4 MiB"))?;
            if !used.insert((page, word)) {
                return Err(failed("duplicate OCR word correction"));
            }
            let slot = *indices.get(&page).ok_or_else(|| failed("page is not in this OCR review"))?;
            if word >= original[slot].words.len() {
                return Err(failed("word is not in this OCR review"));
            }
            new.clone_into(&mut pages.to_mut()[slot].words[word].text);
        }
    }
    ocr::validate_ocr_words(pages.iter().flat_map(|p| p.words.iter())).map_err(failed)?;
    if pages.iter().flat_map(|p| &p.words).any(|w| w.text.trim().is_empty()) {
        for p in pages.to_mut() {
            p.words.retain(|w| !w.text.trim().is_empty())
        }
    }
    if pages.iter().all(|p| p.words.is_empty()) {
        return Err(failed("the OCR review has no words to apply"));
    }
    Ok(pages)
}
#[cfg(test)]
mod shared_output_name_tests {
    use super::*;

    #[test]
    fn shared_output_names_follow_the_default_filesystem() {
        let targets = |names: &[&str]| -> Vec<std::path::PathBuf> { names.iter().map(|n| std::path::Path::new("out").join(n)).collect() };
        // A spelling that repeats is one shared name, listed once.
        assert_eq!(shared_file_names(&targets(&["a.pdf", "b.pdf", "a.pdf"])), vec!["a.pdf".to_string()]);
        assert!(shared_file_names(&targets(&["a.pdf", "b.pdf"])).is_empty());
        // Case is ignored on Windows and macOS only; a trailing dot is ignored on Windows only.
        let case = shared_file_names(&targets(&["scan.pdf", "Scan.PDF"]));
        let dot = shared_file_names(&targets(&["scan.pdf", "scan.pdf."]));
        assert_eq!(case.len(), if cfg!(any(windows, target_os = "macos")) { 2 } else { 0 }, "{case:?}");
        assert_eq!(dot.len(), if cfg!(windows) { 2 } else { 0 }, "{dot:?}");
    }
}
