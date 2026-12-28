use super::error::{Result, ToolError, failed};
use super::json::{Args, nest_rows, security, summary};
use super::paths::{read_input, write_atomic};
use super::{Arc, Automation, BlockKey, DocId, Document, Edit, Path, TextBlock, Value, comments, json};

/// How far a watermark may be moved from the page centre, in points (a page is at most 14,400).
const WATERMARK_MAX_OFFSET: f64 = 20_000.0;

/// `doc_optimize` with `target_bytes`: (max target ppi, max JPEG quality) per extra attempt, mildest first.
/// The quality applies only to images the caller left on JPEG; zip and retain keep their encoding.
const TARGET_LADDER: [(f64, u8); 5] = [(110.0, 45), (96.0, 35), (72.0, 28), (54.0, 20), (36.0, 12)];

/// Bookmarks in one page of the bookmark list, by default and at most.
const BOOKMARK_PAGE: usize = 100;

const MAX_BOOKMARK_PAGE: usize = 1000;

use super::printing::bad;
use skaf_pdf_engine::{HeaderFooter, HeaderFooterMark};
use std::collections::{HashMap, hash_map::RandomState};
use std::hash::BuildHasher;
use std::sync::Weak;
#[derive(Default)]
pub(crate) struct HeaderFooterIds {
    revision: Weak<Vec<u8>>,
    key: RandomState,
    tokens: HashMap<u64, u64>,
}
impl HeaderFooterIds {
    fn digest(&self, s: &HeaderFooter) -> u64 {
        let norm = |n: f64| if n == 0. { 0 } else { n.to_bits() };
        self.key.hash_one((&s.text, s.font.label(), norm(s.font_size), s.color.map(norm), s.underline, s.margins.map(norm), s.start_number, s.shrink))
    }
    // Only retain identities for marks still present in this revision. Never pin old PDF buffers.
    fn refresh(&mut self, doc: &Document, last: &mut u64) -> Result<Vec<(HeaderFooterMark, String)>> {
        let entries = doc.header_footers();
        let mut next = HashMap::with_capacity(entries.len());
        let mut rows = Vec::with_capacity(entries.len());
        for item in entries {
            let fingerprint = self.digest(&item.settings);
            let token = if let Some(&old) = self.tokens.get(&fingerprint).or_else(|| next.get(&fingerprint)) {
                old
            } else {
                *last = last.checked_add(1).ok_or_else(|| failed("header and footer identifiers exhausted"))?;
                self.key.hash_one((*last, fingerprint))
            };
            next.insert(fingerprint, token);
            rows.push((item, format!("{token:016x}")))
        }
        self.tokens = next;
        self.revision = Arc::downgrade(&doc.bytes);
        Ok(rows)
    }
}
fn ordinal(k: i64) -> Option<usize> {
    usize::try_from(k).ok()?.checked_sub(1)
}
impl Automation {
    fn header_footers_with_ids(&mut self, id: DocId) -> Result<Vec<(HeaderFooterMark, String)>> {
        let document = self.session.get(id).ok_or_else(|| failed("no such document"))?;
        self.header_footer_ids.entry(id).or_default().refresh(document, &mut self.last_header_footer)
    }
    pub(crate) fn forget_removed_header_footers(&mut self) {
        self.header_footer_ids.retain(|id, state| {
            let Some(doc) = self.session.get(*id) else { return false };
            Weak::ptr_eq(&state.revision, &Arc::downgrade(&doc.bytes)) || state.refresh(doc, &mut self.last_header_footer).is_ok()
        })
    }
    pub(crate) fn bookmark_listing(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let offset = usize::try_from(a.opt_int("offset")?.unwrap_or_default()).map_err(|_| bad("offset must be 0 or more"))?;
        let n = a.opt_int("limit")?.unwrap_or(BOOKMARK_PAGE as i64);
        if !(1..=MAX_BOOKMARK_PAGE as i64).contains(&n) {
            return Err(bad(format!("limit must be from 1 to {MAX_BOOKMARK_PAGE}")));
        }
        let result = self
            .session
            .bookmark_page(doc.id, offset, n as usize)
            .ok_or_else(|| failed(format!("no open document with id {} (see doc_list)", doc.id.0)))?;
        let rows = nest_rows(&result.rows, &doc.info.pages);
        Ok(json!({"truncated":result.truncated,"next":result.next,"bookmarks":rows}))
    }
    pub(crate) fn doc(&self, a: &Args) -> Result<&Document> {
        let number = DocId(a.int("doc")?.try_into().map_err(|_| bad("doc must be positive"))?);
        self.session.get(number).ok_or_else(|| failed(format!("no open document with id {} (see doc_list)", number.0)))
    }
    pub(crate) fn doc_to_copy(&self, a: &Args) -> Result<&Document> {
        let source = self.doc(a)?;
        source.check_copying().map(|()| source).map_err(failed)
    }
    const MAX_LISTINGS: usize = 256;
    pub(crate) fn record_listing(&mut self, doc: DocId, page: usize, blocks: &[TextBlock]) {
        let slot = (doc, page);
        if self.listed.len() == Self::MAX_LISTINGS && !self.listed.contains_key(&slot) {
            for ((old, _), _) in self.listed.drain() {
                self.evicted.insert(old);
            }
        }
        let keys = self.listed.entry(slot).or_default();
        keys.clear();
        keys.extend(blocks.iter().map(BlockKey::of));
    }
    pub(crate) fn paragraph_index(&self, id: DocId, page: usize, k: i64, blocks: &[TextBlock]) -> Result<usize> {
        let saved = self.listed.get(&(id, page));
        let display = page + 1;
        if saved.is_none() && self.evicted.contains(&id) {
            return Err(bad(format!(
                "page {display} has no paragraph listing any more: too many pages were listed and the oldest listings were dropped. List the page again with text_paragraphs"
            )));
        }
        let len = saved.map_or_else(|| blocks.len(), Vec::len);
        let Some(index) = ordinal(k).filter(|&i| i < len) else {
            return Err(bad(format!("paragraph {k} is out of range: page {display} has {len} paragraphs")));
        };
        match saved{
None=>Ok(index),
Some(keys)=>keys[index].find(blocks,index).ok_or_else(||bad(format!("paragraph {k} of page {display} is no longer a paragraph of its own: an edit changed it or how the page is grouped. List the page again with text_paragraphs")))
}
    }
    pub(crate) fn follow_edit(&mut self, doc: DocId, page: usize, k: i64, edited: Option<&TextBlock>, after: &[TextBlock]) -> Vec<usize> {
        let mut lost = vec![];
        if let Some(keys) = self.listed.get_mut(&(doc, page)) {
            let changed = ordinal(k);
            for (i, key) in keys.iter_mut().enumerate() {
                if changed == Some(i)
                    && let Some(block) = edited
                {
                    *key = BlockKey::of(block)
                }
                if key.find(after, i).is_none() {
                    lost.push(i + 1)
                }
            }
        }
        lost
    }
    pub(crate) fn doc_open(&mut self, a: &Args) -> Result<Value> {
        let input = a.str("path")?;
        let password = a.opt_str("password")?;
        let parameters = skaf_pdf_engine::open_parameters::split(input, |name| self.resolve(name, false).is_ok_and(|path| path.is_file()));
        let path = self.resolve(parameters.as_ref().map_or(input, |pair| pair.0.as_str()), false)?;
        let bytes = read_input(&path)?;
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        let handle = self.session.open(filename.as_ref(), Some(path.to_string_lossy().into_owned()), bytes.into(), password).map_err(failed)?;
        let notices = self.session.take_js_errors(handle);
        let doc = self.session.get(handle).ok_or_else(|| failed("the document vanished"))?;
        let mut out = crate::a11y::with_warnings(summary(doc), notices);
        if let Some((_, target)) = parameters {
            let (ok, details, message) = crate::links::destination_report(doc, target);
            out["destination"] = details;
            out["destination_applied"] = Value::Bool(ok);
            out["warning"] = json!(message)
        }
        Ok(out)
    }
    pub(crate) fn doc_close(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let allow = a.opt_bool("discard_changes")? == Some(true);
        if !allow && doc.dirty {
            return Err(failed("the document has unsaved changes: save it with doc_save, or pass discard_changes: true"));
        }
        let id = doc.id;
        self.ocr_reviews.remove(&id);
        self.header_footer_ids.remove(&id);
        self.listed.retain(|key, _| key.0 != id);
        self.evicted.remove(&id);
        self.texts.remove(&id);
        self.renderers.remove(&id);
        self.session.close(id);
        Ok(json!({"closed":id.0}))
    }
    pub(crate) fn doc_save(&mut self, a: &Args) -> Result<Value> {
        self.doc_save_with(a, write_atomic)
    }

    pub(crate) fn doc_save_with(&mut self, a: &Args, write: impl FnOnce(&Path, &[u8]) -> Result<()>) -> Result<Value> {
        use skaf_pdf_engine::js::DocumentScriptEvent::WillSave;
        let doc = self.doc(a)?;
        let id = doc.id;
        let explicit = a.opt_str("path")?;
        let current = doc.path.as_deref();
        let name = explicit.or(current).ok_or_else(|| failed("the document has never been saved: pass a path"))?;
        let file = self.resolve(name, true)?;
        // Reject known conflicts before flattening or running WillSave actions.
        self.session.check_save_destination(id, &file).map_err(failed)?;
        let same = explicit.is_none() || current.map(Path::new) == Some(file.as_path());
        let full = a.opt_bool("full")?.unwrap_or(!same);
        if a.opt_bool("flatten_fill_sign")? == Some(true) {
            self.apply(a, Edit::FlattenFillSign)?;
        }
        let actions = self.session.run_document_actions(id, WillSave);
        let pdf = match full {
            true => self.session.save_full_bytes(id),
            false => self.session.save_bytes(id),
        }
        .map_err(failed)?;
        let incremental = !full && pdf.starts_with(&self.doc(a)?.saved_bytes());
        let mut reply = self.publish_save(id, &file, pdf, incremental, |path, data| {
            write(path, data).map_err(|why| match why {
                ToolError::Failed(msg) if same => failed(format!("{msg}; save a copy with Save As (doc_save with a new path)")),
                other => other,
            })
        })?;
        if !actions.is_empty() {
            reply["will_save"] = crate::a11y::form_tools::js_output_json(&actions)
        }
        Ok(reply)
    }
    pub(crate) fn publish_save(
        &mut self,
        id: DocId,
        target: &Path,
        bytes: Arc<Vec<u8>>,
        incremental: bool,
        write: impl FnOnce(&Path, &[u8]) -> Result<()>,
    ) -> Result<Value> {
        let size = bytes.len();
        let path = target.to_string_lossy();
        self.session.check_save(id, &bytes).map_err(failed)?;
        self.session.check_save_destination(id, target).map_err(failed)?;
        write(target, &bytes)?;
        self.session.mark_saved(id, bytes, Some(path.to_string())).map_err(failed)?;
        let current = self.session.get(id).ok_or_else(|| failed("the saved document is no longer open"))?;
        let mut response = json!({"bytes":size,"incremental":incremental,"path":path});
        response["document"] = summary(current);
        Ok(response)
    }
    pub(crate) fn doc_rename(&mut self, a: &Args) -> Result<Value> {
        let source = self.doc(a)?;
        let id = source.id;
        let name = a.str("name")?;
        let old = source.path.as_deref().ok_or_else(|| failed("the document has no file yet: save it with doc_save and a path first"))?;
        self.resolve(old, true)?;
        if let Some(new) = skaf_pdf_engine::rename_target(Path::new(old), name).map_err(failed)? {
            self.resolve(new.to_str().ok_or_else(|| failed("invalid path encoding"))?, true)?;
        }
        let folder = self.roots.as_ref().and_then(|grants| grants.write_root());
        let allowed = self.root.as_deref().filter(|dir| folder.is_none_or(|f| dir.starts_with(f))).or(folder);
        let path = self.session.rename_file_in(id, name, allowed).map_err(failed)?;
        let doc = self.session.get(id).ok_or_else(|| failed("the renamed document is no longer open"))?;
        Ok(json!({"document":summary(doc),"name":doc.name,"path":path}))
    }
    pub(crate) fn doc_revisions(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let ends = doc.revision_ends();
        let mut names = vec![vec![]; ends.len()];
        for sig in doc.signatures.iter().filter(|s| s.signed && s.signed_len != 0) {
            let slot = ends.partition_point(|&end| end < sig.signed_len);
            if let Some(fields) = names.get_mut(slot) {
                fields.push(sig.field.as_str())
            }
        }
        let mut rows = Vec::with_capacity(ends.len());
        let mut start = 0;
        for (i, (end, fields)) in ends.into_iter().zip(names).enumerate() {
            rows.push(json!({"end":end,"bytes":end.saturating_sub(start),"signed_by":fields,"revision":i+1}));
            start = end;
        }
        Ok(json!({"unsaved_changes":doc.dirty,"revisions":rows}))
    }
    pub(crate) fn doc_initial_view(&mut self, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::{InitialLayout as L, Magnification as M, Navigation as N};
        let prior = self.doc(a)?.initial_view();
        let mut view = prior.clone();
        view.navigation = match a.opt_str("navigation")? {
            None => view.navigation,
            Some("layers") => N::Layers,
            Some("bookmarks") => N::Bookmarks,
            Some("pages") => N::Pages,
            Some("page") => N::PageOnly,
            Some("attachments") => N::Attachments,
            Some(tag) => return Err(bad(format!("unknown navigation {tag:?}"))),
        };
        view.layout = match a.opt_str("layout")? {
            None => view.layout,
            Some("default") => L::Default,
            Some("continuous") => L::SinglePageContinuous,
            Some("single") => L::SinglePage,
            Some("two_up") => L::TwoUp,
            Some("two_up_cover") => L::TwoUpCoverPage,
            Some("two_up_continuous") => L::TwoUpContinuous,
            Some("two_up_continuous_cover") => L::TwoUpContinuousCoverPage,
            Some(tag) => return Err(bad(format!("unknown layout {tag:?}"))),
        };
        if let Some(value) = a.get("magnification") {
            view.magnification = match value.as_str() {
                None => M::Percent(value.as_f64().ok_or_else(|| bad("magnification is a name or a percentage"))?.clamp(1., 6400.)),
                Some("default") => M::Default,
                Some("fit_height") => M::FitHeight,
                Some("fit_width") => M::FitWidth,
                Some("fit_page") => M::FitPage,
                Some("fit_visible") => M::FitVisible,
                Some("actual") => M::ActualSize,
                Some(other) => return Err(bad(format!("unknown magnification {other:?}"))),
            }
        }
        if let Some(n) = a.opt_int("page")? {
            view.page = ordinal(n).unwrap_or(0)
        }
        if let Some(language) = a.opt_str("language")? {
            view.language = Some(language.trim()).filter(|s| !s.is_empty()).map(str::to_owned)
        }
        view.right_to_left = match a.opt_str("binding")? {
            None => view.right_to_left,
            Some("left") => false,
            Some("right") => true,
            Some(tag) => return Err(bad(format!("binding is left or right, not {tag:?}"))),
        };
        let mut state = json!({"page":view.page+1,"binding":if view.right_to_left{"right"}else{"left"},"language":view.language,"navigation":format!("{:?}",view.navigation),"layout":format!("{:?}",view.layout),"magnification":format!("{:?}",view.magnification)});
        macro_rules! flags{($($field:ident),*)=>{$(
view.$field=a.opt_bool(stringify!($field))?.unwrap_or(view.$field);
state[stringify!($field)]=Value::Bool(view.$field);
)*}}
        flags!(fit_window, center_window, full_screen, display_title, hide_menubar, hide_toolbar, hide_window_ui);
        let mut out = if view == prior { json!({}) } else { self.apply(a, Edit::SetInitialView(Box::new(view)))? };
        out["initial_view"] = state;
        Ok(out)
    }

    pub(crate) fn doc_optimize(&mut self, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::optimize::{Compatibility, Compression};
        let doc = self.doc(a)?;
        let file = self.resolve(a.str("path")?, true)?;
        let target = a
            .opt_int("target_bytes")?
            .map(|n| {
                if n < 1 {
                    return Err(bad(format!("target_bytes must be at least 1, not {n}")));
                }
                usize::try_from(n).map_err(|_| bad(format!("target_bytes {n} is too large")))
            })
            .transpose()?;
        let mut discard = vec![];
        if let Some(items) = a.get("discard") {
            for entry in items.as_array().ok_or_else(|| bad("discard must be an array"))? {
                discard
                    .push(entry.as_str().and_then(skaf_pdf_engine::Hidden::from_id).ok_or_else(|| bad(format!("unknown discard category {entry}")))?)
            }
        }
        if !discard.is_empty() && doc.permissions().is_some_and(|p| !p.modify()) {
            return Err(failed(skaf_pdf_engine::EditError::NotPermitted("changes to the document")));
        }
        let mut options = optimization(a)?;
        let optimize = |config: &skaf_pdf_engine::optimize::Settings| self.session.optimized_bytes(doc.id, config, &discard).map_err(failed);
        let (mut data, mut stats) = optimize(&options)?;
        let mut attempts = 1;
        let mut chosen = None;
        // Each rung only lowers a ceiling. Tracking the previous image settings is enough to avoid repeats.
        if let Some(max) = target {
            for (i, (ppi, q)) in TARGET_LADDER.into_iter().enumerate() {
                if data.len() <= max {
                    break;
                }
                let previous = (options.color, options.gray);
                for image in [&mut options.gray, &mut options.color] {
                    image.downsample = true;
                    image.target_ppi = ppi.min(image.target_ppi);
                    image.above_ppi = image.above_ppi.min(1.5 * ppi).max(image.target_ppi);
                    if let Compression::Jpeg(quality) = &mut image.compression {
                        *quality = (*quality).min(q)
                    }
                }
                if previous == (options.color, options.gray) {
                    continue;
                }
                let (trial, report) = optimize(&options)?;
                attempts += 1;
                if trial.len() < data.len() {
                    chosen = Some(i);
                    data = trial;
                    stats = report
                }
            }
        }
        write_atomic(&file, &data)?;
        let version = pdf_version(&data, options.compatibility == Compatibility::Retain, doc.password.as_deref());
        let mut response = json!({"path":file.to_string_lossy(),"pdf_version":version,"object_streams":options.effective_object_streams(),"bytes_before":doc.bytes.len(),"bytes_after":data.len(),"merged_objects":stats.merged});
        let metrics = stats.optimize;
        macro_rules! metrics{($($name:ident),*)=>{$(response[stringify!($name)]=json!(metrics.$name);)*}}
        metrics!(
            images,
            merged_images,
            fragments_merged,
            images_resampled,
            images_recompressed,
            images_refused,
            image_bytes_before,
            image_bytes_after,
            images_predicted,
            thumbnails,
            alternate_images,
            search_indexes,
            tags_removed,
            print_settings,
            form_actions,
            streams_compressed,
            lzw_streams,
            invalid_links,
            invalid_bookmarks,
            unreferenced_dests,
            external_links,
            external_bookmarks,
            unused_xobjects
        );
        response["discarded"] = Value::Array(stats.discarded.iter().map(|(kind, n)| json!({"count":n,"category":kind.id()})).collect());
        if let Some(max) = target {
            let lossy = [options.color, options.gray].iter().any(|s| matches!(s.compression, Compression::Jpeg(_)));
            let (ppi, q) = chosen.map(|i| TARGET_LADDER[i]).unzip();
            response["target_bytes"] = json!(max);
            response["target_reached"] = json!(data.len() <= max);
            response["attempts"] = json!(attempts);
            response["target_settings"] = json!({"max_ppi":ppi,"max_jpeg_quality":q.filter(|_|lossy),"step":chosen.map_or(0,|i|i+1)})
        }
        Ok(response)
    }
    pub(crate) fn apply(&mut self, a: &Args, edit: Edit) -> Result<Value> {
        let id = self.doc(a)?.id;
        self.session.apply(id, edit).map_err(failed)?;
        self.edit_summary(id)
    }
    fn edit_summary(&mut self, id: DocId) -> Result<Value> {
        let errors = self.session.take_js_errors(id);
        let doc = self.session.get(id).ok_or_else(|| failed("the document vanished"))?;
        let notes = doc.edit_notices.iter().map(ToString::to_string).chain(errors).collect();
        Ok(crate::a11y::with_warnings(summary(doc), notes))
    }
    pub(crate) fn prepare_text(&mut self, a: &Args, page: usize) -> Result<Value> {
        let id = self.doc(a)?.id;
        let plan = self.session.prepare_text(id, page).map_err(failed)?;
        let mut result = self.edit_summary(id)?;
        result["refused_groups"] = json!(plan.refused);
        result["repaired_fonts"] = json!(plan.repaired_fonts);
        result["prepared_groups"] = json!(plan.expanded);
        Ok(result)
    }
    fn mark_file(&self, a: &Args) -> Result<Option<skaf_pdf_engine::MarkFile>> {
        a.opt_str("file")?
            .map(|name| {
                let file = self.resolve(name, false)?;
                let page = ordinal(a.opt_int("file_page")?.unwrap_or(1)).unwrap_or_default();
                let label = file.file_name().unwrap_or_default().to_string_lossy();
                Ok(skaf_pdf_engine::MarkFile { page, name: label.into_owned(), bytes: read_input(&file)?.into() })
            })
            .transpose()
    }
    pub(crate) fn header_footers(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let copying = doc.check_copying().is_ok();
        let mut entries = vec![];
        for (item, token) in self.header_footers_with_ids(doc.id)? {
            let mut row = json!({"id":token});
            row["pages"] = Value::Array(item.pages.into_iter().map(|n| json!(n + 1)).collect());
            if copying {
                row["text"] = Value::Object(
                    BOXES
                        .into_iter()
                        .zip(item.settings.text)
                        .filter_map(|(key, value)| (!value.is_empty()).then(|| (key.to_owned(), Value::String(value))))
                        .collect(),
                );
            }
            entries.push(row)
        }
        let mut out = json!({});
        out["header_footers"] = Value::Array(entries);
        if !copying {
            out["text_withheld"] = json!("the document does not allow copying its text")
        }
        Ok(out)
    }
    pub(crate) fn backdrops(&mut self, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::Backdrop;
        let doc = self.doc(a)?;
        let pages = self.selection(a, doc.info.pages.len())?;
        let mut rows = vec![];
        for (item, index) in doc.page_backdrops(&pages).into_iter().zip(pages) {
            let label = match item {
                Some(Backdrop::Image) => "image",
                Some(Backdrop::Fill) => "fill",
                None => continue,
            };
            rows.push(json!({"backdrop":label,"page":index+1}))
        }
        Ok(json!({"pages":rows}))
    }

    pub(crate) fn marks(&mut self, tool: &str, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::{Background, MarkKind, PrinterMarks, Watermark};
        let doc = self.doc(a)?;
        let (id, count) = (doc.id, doc.info.pages.len());
        let replace = a.opt_bool("replace")?;
        let update = match a.opt_str("update")? {
            None => None,
            Some(_) if tool != "doc_header_footer" => return Err(bad("update is only for doc_header_footer")),
            Some(_) if replace.is_some() => return Err(bad("give update or replace, not both")),
            Some(key) => Some(self.header_footers_with_ids(id)?.into_iter().find_map(|(entry, k)| (k == key).then_some(entry)).ok_or_else(|| {
                bad(format!(
                    "no header and footer has the id {key:?}: it was changed or removed since doc_header_footers listed it, so list them again"
                ))
            })?),
        };
        let changed = update.is_some();
        let pages = match update.as_ref() {
            Some(item) if a.get("pages").is_none() => item.pages.clone(),
            _ => self.selection(a, count)?,
        };
        let replace = replace.unwrap_or(tool == "doc_printer_marks");
        let ink = |default| -> Result<_> { a.opt_str("color")?.map_or(Ok(default), comments::parse_color) };
        let opacity = |base| -> Result<f64> {
            let o = a.opt_num("opacity")?.unwrap_or(base);
            (0.0..=1.0).contains(&o).then_some(o).ok_or_else(|| bad(format!("opacity must be between 0 and 1, got {o}")))
        };
        let scale = |base| -> Result<f64> { Ok(a.opt_num("scale")?.unwrap_or(base).clamp(0.01, 1.0)) };
        let edit = match tool {
            "doc_header_footer" => {
                let settings = header(a)?;
                if let Some(old) = update {
                    Edit::UpdateHeaderFooter { pages, old: old.settings, settings }
                } else {
                    Edit::AddHeaderFooter { pages, replace, settings }
                }
            }
            "doc_background" => {
                let mut settings = Background { color: ink([1.; 3])?, ..Default::default() };
                settings.opacity = opacity(1.)?;
                settings.scale = scale(1.)?;
                settings.replace_backdrop = a.opt_bool("replace_backdrop")?.unwrap_or(true);
                Edit::AddBackground { replace, pages, file: self.mark_file(a)?, settings }
            }
            "doc_watermark" => {
                let offset = |key| -> Result<_> { Ok(a.opt_num(key)?.unwrap_or_default().clamp(-WATERMARK_MAX_OFFSET, WATERMARK_MAX_OFFSET)) };
                let defaults = Watermark::default();
                let text = if a.get("file").is_none() { a.str("text")? } else { a.opt_str("text")?.unwrap_or("") };
                let settings = Watermark {
                    source: None,
                    text: text.into(),
                    behind: a.opt_bool("behind")?.unwrap_or_default(),
                    offset: [offset("offset_x")?, offset("offset_y")?],
                    rotation: a.opt_num("rotation")?.unwrap_or(defaults.rotation),
                    font_size: a.opt_num("font_size")?.unwrap_or_default(),
                    opacity: opacity(defaults.opacity)?,
                    scale: scale(defaults.scale)?,
                    color: ink(defaults.color)?,
                };
                Edit::AddWatermark { file: self.mark_file(a)?, replace, pages, settings }
            }
            "doc_printer_marks" => {
                let flag = |k| a.opt_bool(k).map(|v| v.unwrap_or(true));
                let settings = PrinterMarks {
                    date: a.opt_str("date")?.map(str::to_owned).unwrap_or_else(|| {
                        let (y, m, d) = self.session.today();
                        format!("{y:04}-{m:02}-{d:02}")
                    }),
                    label: a.opt_str("label")?.unwrap_or(&self.doc(a)?.name).into(),
                    make_room: Some(a.opt_num("make_room")?.unwrap_or(36.)).filter(|r| *r >= 0.),
                    line_weight: a.opt_num("line_weight")?.unwrap_or(0.25),
                    page_info: flag("page_info")?,
                    color_bars: flag("color_bars")?,
                    trim: flag("trim")?,
                    bleed: flag("bleed")?,
                    registration: flag("registration")?,
                };
                Edit::AddPrinterMarks { replace, settings, pages }
            }
            _ => match a.str("kind")? {
                "bates" => Edit::RemoveBates,
                kind => Edit::RemoveMarks {
                    kind: match kind {
                        "watermark" => MarkKind::Watermark,
                        "background" => MarkKind::Background,
                        "printer_marks" => MarkKind::PrinterMarks,
                        "header_footer" => MarkKind::HeaderFooter,
                        _ => return Err(bad(format!("unknown kind {kind:?}"))),
                    },
                },
            },
        };
        let mut reply = self.apply(a, edit)?;
        if changed {
            reply["header_footers"] = self.header_footers(a)?["header_footers"].take()
        }
        Ok(reply)
    }
    pub(crate) fn export(&mut self, tool: &str, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::export::{self, Exporter, ImageFormat};
        let doc = self.doc_to_copy(a)?;
        let total = doc.info.pages.len();
        let pages = self.selection(a, total)?;
        let name = &doc.name;
        let base = name.get(..name.len().saturating_sub(4)).filter(|_| name.to_ascii_lowercase().ends_with(".pdf")).unwrap_or(name);
        if tool == "doc_export_text" {
            let target = self.resolve(a.str("path")?, true)?;
            let bytes = Exporter::new(doc).text_of(&pages).map_err(failed)?.into_bytes();
            write_atomic(&target, &bytes)?;
            return Ok(json!({"bytes":bytes.len(),"pages":pages.len(),"path":target.to_string_lossy()}));
        }
        let dir = self.destination_dir(a.str("folder")?)?;
        let publish = |filename: &str, data: &[u8]| -> Result<Value> {
            let target = self.output_child(&dir, filename)?;
            write_atomic(&target, data)?;
            Ok(Value::String(target.to_string_lossy().into_owned()))
        };
        let mut reply = json!({});
        let mut files = vec![];
        if tool == "doc_export_all_images" {
            let min = a.opt_int("min_size")?.unwrap_or_default().clamp(0, i64::from(u32::MAX)) as u32;
            let found = export::extract_images(&doc.export_source(), &pages, min).map_err(failed)?;
            files.reserve(found.images.len());
            for image in found.images {
                let filename = export::image_file_name(base, &image, files.len() + 1, total);
                let path = publish(&filename, &image.data)?;
                files.push(json!({"page":image.page+1,"height":image.height,"width":image.width,"path":path}))
            }
            reply["skipped"] = Value::Array(found.skipped.into_iter().map(|(i, id, msg)| json!({"page":i+1,"object":id.num,"reason":msg})).collect())
        } else {
            let dpi = a.opt_num("dpi")?.unwrap_or(150.);
            let format = match a.opt_str("format")? {
                None | Some("png") => ImageFormat::Png,
                Some("jpg" | "jpeg") => ImageFormat::Jpeg { quality: a.opt_int("quality")?.unwrap_or(85).clamp(1, 100) as u8 },
                Some("tif" | "tiff") => ImageFormat::Tiff,
                Some(f) => return Err(bad(format!("unknown format {f:?} (png, jpeg, tiff)"))),
            };
            let mut exporter = Exporter::new(doc);
            files.reserve(pages.len());
            let mut failure = None;
            let status = exporter.images(&pages, dpi, format, |page, bytes| {
                let filename = format!("{base}_page_{}.{}", page + 1, format.extension());
                match publish(&filename, &bytes) {
                    Ok(path) => {
                        files.push(path);
                        Ok(())
                    }
                    Err(error) => {
                        let msg = error.to_string();
                        failure = Some(error);
                        Err(msg)
                    }
                }
            });
            status.map_err(|msg| failure.unwrap_or_else(|| failed(msg)))?;
            let mut reduced = vec![];
            for page in pages {
                let actual = exporter.dpi_used(page, dpi);
                if actual + 0.5 < dpi.clamp(18., 1200.) {
                    reduced.push(json!({"dpi":actual.floor(),"page":page+1}))
                }
            }
            if !reduced.is_empty() {
                reply["lower_dpi"] = Value::Array(reduced)
            }
        }
        reply["count"] = json!(files.len());
        reply["files"] = Value::Array(files);
        Ok(reply)
    }
    pub(crate) fn doc_protect(&mut self, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::{Algorithm, Changes, Printing, Protection};
        let mut rules = Protection { permissions_password: a.opt_str("permissions_password")?.map(String::from), ..Default::default() };
        if rules.permissions_password.is_none() {
            for key in ["printing", "changes", "copy", "accessibility"] {
                if a.get(key).is_some() {
                    return Err(bad(format!(
                        "\x60{key}\x60 needs \x60permissions_password\x60: with open_password alone the document is encrypted but nothing is restricted"
                    )));
                }
            }
        }
        rules.open_password = a.opt_str("open_password")?.map(String::from);
        rules.copy = a.opt_bool("copy")?.unwrap_or(rules.copy);
        rules.accessibility = a.opt_bool("accessibility")?.unwrap_or(rules.accessibility);
        rules.encrypt_metadata = a.opt_bool("encrypt_metadata")?.unwrap_or(rules.encrypt_metadata);
        macro_rules! pick{($field:ident,$key:literal,$($name:literal=>$value:expr),+)=>{if let Some(choice)=a.opt_str($key)?{
rules.$field=match choice{$($name=>$value,)+_=>return Err(bad(format!("unknown {} {choice:?}",$key)))}
}}}
        pick!(printing,"printing","low"=>Printing::Low,"high"=>Printing::High,"none"=>Printing::None);
        pick!(changes,"changes","none"=>Changes::None,"fill-sign"=>Changes::FillSign,"pages"=>Changes::Pages,"comment-fill-sign"=>Changes::CommentFillSign,"any-except-extract"=>Changes::AnyExceptExtract);
        pick!(algorithm,"compatibility","aes-256"=>Algorithm::Aes256,"aes-128"=>Algorithm::Aes128,"rc4-40"=>Algorithm::Rc4_40,"rc4-128"=>Algorithm::Rc4_128);
        let mut result = self.apply(a, Edit::Protect(rules))?;
        result["security"] = security(self.doc(a)?);
        Ok(result)
    }
}
const BOXES: [&str; 6] = ["header_left", "header_center", "header_right", "footer_left", "footer_center", "footer_right"];
fn header(a: &Args) -> Result<HeaderFooter> {
    use skaf_pdf_engine::FontFamily;
    let mut value = HeaderFooter::default();
    for (slot, key) in value.text.iter_mut().zip(BOXES) {
        if let Some(s) = a.opt_str(key)? {
            slot.push_str(s)
        }
    }
    value.font = match a.opt_str("font")?.unwrap_or("Helvetica") {
        "Helvetica" => FontFamily::Helvetica,
        "Courier" => FontFamily::Courier,
        "Times" => FontFamily::Times,
        s => return Err(bad(format!("font must be \"Helvetica\", \"Times\" or \"Courier\", not {s:?}"))),
    };
    value.font_size = a.opt_num("font_size")?.unwrap_or(value.font_size);
    value.margins = a.nums("margins")?.unwrap_or(value.margins);
    value.shrink = a.opt_bool("shrink")?.unwrap_or_default();
    if let Some(n) = a.opt_int("start_number")? {
        value.start_number = n.clamp(1, i64::from(u32::MAX)) as u32
    }
    if let Some(text) = a.opt_str("color")? {
        value.color = comments::parse_color(text)?
    }
    Ok(value)
}

fn pdf_version(bytes: &Arc<Vec<u8>>, retain: bool, password: Option<&str>) -> Option<String> {
    fn parse(s: &[u8]) -> Option<String> {
        match *s {
            [a @ b'1'..=b'9', b'.', b @ b'0'..=b'9'] => Some(format!("{}.{}", char::from(a), char::from(b))),
            _ => None,
        }
    }
    let header = bytes.strip_prefix(b"%PDF-").and_then(|s| s.get(..3)).and_then(parse);
    if !retain {
        return header;
    }
    let read = || {
        let doc = craft_pdf::cos::Document::open_with_password(Arc::clone(bytes), password).ok()?;
        let catalog = doc.get(doc.root()?);
        let version = catalog.as_dict()?.get(b"Version")?;
        parse(doc.resolve(version).as_name()?)
    };
    header.max(read())
}

fn optimization(a: &Args) -> Result<skaf_pdf_engine::optimize::Settings> {
    use skaf_pdf_engine::optimize::{Compatibility, Compression, FlatePredictor, MonoCompression, Preset};
    let preset = a.opt_str("preset")?.unwrap_or("standard");
    let mut cfg = Preset::from_name(preset).ok_or_else(|| bad(format!("unknown preset {preset:?} (standard, mobile)")))?.settings();
    if let Some(ver) = a.opt_str("compatibility")? {
        cfg.compatibility =
            Compatibility::from_name(ver).ok_or_else(|| bad(format!("unknown compatibility {ver:?} (retain, 1.4, 1.5, 1.6, 1.7, 2.0)")))?
    }
    if let Some(mode) = a.opt_str("flate_predictor")? {
        cfg.flate_predictor = FlatePredictor::from_name(mode).ok_or_else(|| bad(format!("unknown flate_predictor {mode:?} (off, png, auto)")))?
    }
    for channel in ["color", "gray", "mono"] {
        let Some(raw) = a.get(channel) else { continue };
        let obj = raw.as_object().ok_or_else(|| bad(format!("{channel} must be an object")))?;
        let parameters = Args(raw);
        let (enabled, res, threshold) = match channel {
            "color" => (&mut cfg.color.downsample, &mut cfg.color.target_ppi, &mut cfg.color.above_ppi),
            "gray" => (&mut cfg.gray.downsample, &mut cfg.gray.target_ppi, &mut cfg.gray.above_ppi),
            _ => {
                for key in obj.keys() {
                    if !matches!(key.as_str(), "ppi" | "downsample" | "above_ppi" | "compression") {
                        return Err(bad(format!("unknown mono key {key:?} (downsample, ppi, above_ppi, compression)")));
                    }
                }
                (&mut cfg.mono.downsample, &mut cfg.mono.target_ppi, &mut cfg.mono.above_ppi)
            }
        };
        if let Some(x) = obj.get("downsample") {
            *enabled = x.as_bool().ok_or_else(|| bad(format!("{channel} downsample must be true or false, not {x}")))?
        }
        for (key, slot) in [("ppi", &mut *res), ("above_ppi", &mut *threshold)] {
            if let Some(x) = obj.get(key) {
                *slot =
                    x.as_f64().filter(|p| p.is_finite()).ok_or_else(|| bad(format!("{channel} {key} must be a number, not {x}")))?.clamp(9., 2400.)
            }
        }
        *threshold = threshold.max(*res);
        let Some(code) = obj.get("compression") else { continue };
        if channel == "mono" {
            cfg.mono.compression = match code.as_str() {
                Some("retain") => MonoCompression::Retain,
                Some("jbig2") => MonoCompression::Jbig2,
                Some("ccitt" | "ccitt_g4" | "g4") => MonoCompression::CcittG4,
                _ => return Err(bad(format!("unknown mono compression {code} (ccitt_g4, jbig2, retain)"))),
            };
        } else {
            let target = if channel == "color" { &mut cfg.color } else { &mut cfg.gray };
            target.compression = match parameters.str("compression")? {
                "flate" | "zip" => Compression::Flate,
                "retain" => Compression::Retain,
                "jpeg" => Compression::Jpeg(parameters.opt_int("quality")?.unwrap_or(60).clamp(1, 100) as u8),
                s => return Err(bad(format!("unknown compression {s:?} (jpeg, zip, retain)"))),
            };
        }
    }
    macro_rules! flags{($($field:ident),*)=>{$(cfg.$field=a.opt_bool(stringify!($field))?.unwrap_or(cfg.$field);)*}}
    flags!(
        merge_fragments,
        discard_thumbnails,
        discard_alternate_images,
        discard_tags,
        discard_search_index,
        discard_print_settings,
        discard_form_actions,
        flate_unencoded,
        object_streams,
        lzw_to_flate,
        remove_invalid_links,
        remove_unreferenced_dests,
        discard_external_refs
    );
    Ok(cfg)
}
