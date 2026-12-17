use super::dispatch::Content;
use super::error::{Result, ToolError, failed};
use super::json::{Args, one_based, summary};
use super::{Arc, Automation, DocId, HashMap, PageRenderer, PageText, RenderConfig, RenderRequest, RequestKind, Value, commands, json, tools};

/// Default and maximum resolution for `page_render`.
pub(crate) const DEFAULT_DPI: f64 = 96.0;

pub(crate) const MAX_DPI: f64 = 600.0;

/// `text_find` extracts this many pages first, doubling each batch up to [`FIND_MAX_BATCH`], so a
/// match near the start returns without touching the rest of a long document (#971).
pub(crate) const FIND_FIRST_BATCH: usize = 8;

const FIND_MAX_BATCH: usize = 128;

type PageTexts = Vec<(usize, std::result::Result<Arc<PageText>, String>)>;

pub(crate) const FIND_MAX_WARNINGS: usize = 100;

pub(crate) const FIND_MAX_WARNING_BYTES: usize = 1024;

/// Longest text one `text_find` match returns. A match is normally about the query's length, but
/// one glyph can stand for a large `/ActualText`, and many matches can name that one glyph.
pub(crate) const FIND_MAX_MATCH_TEXT_BYTES: usize = 64 << 10;

/// Text bytes one `text_find` response holds in all; the search continues from `next` past it.
pub(crate) const FIND_MAX_RESPONSE_TEXT_BYTES: usize = 8 << 20;

const MAX_EXTRACT_HTML_BYTES: usize = 32 << 20;
const MAX_EXTRACT_RESPONSE_BYTES: usize = 64 << 20;

// Reserve space for the outer object and for per-row JSON values, even for empty pages.
const EXTRACT_HEADER_BYTES: usize = 64;
const EXTRACT_ROW_OVERHEAD: usize = 256;

struct JsonByteBudget(usize);

impl std::io::Write for JsonByteBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::FileTooLarge))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn invalid(s: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs(s.into())
}
fn clip(mut value: String, limit: usize) -> (String, bool) {
    let trimmed = value.len() > limit;
    if trimmed {
        value.truncate(value.floor_char_boundary(limit))
    }
    (value, trimmed)
}
pub(crate) fn clip_match_text(text: String) -> (String, bool) {
    clip(text, FIND_MAX_MATCH_TEXT_BYTES)
}
fn index(n: i64) -> Option<usize> {
    usize::try_from(n).ok()?.checked_sub(1)
}
fn request(page: usize, kind: RequestKind, scale: f32) -> RenderRequest {
    RenderRequest { page, kind, scale, tag: 0, preview: false, tile: None }
}
fn checked(out: baya_pdf_render::RenderedPage, page: usize) -> Result<baya_pdf_render::RenderedPage> {
    match &out.error {
        Some(err) => Err(failed(format!("page {} could not be rendered: {err}", page + 1))),
        None => Ok(out),
    }
}
impl Automation {
    pub(crate) fn pages(&self, a: &Args, key: &str) -> Result<Vec<usize>> {
        let total = self.doc(a)?.info.pages.len();
        let chosen = one_based(&a.ints(key)?)?;
        if chosen.is_empty() {
            return Err(invalid(format!("{key} must list at least one page")));
        }
        for &i in &chosen {
            if i >= total {
                return Err(invalid(format!("page {} is out of range: the document has {total} pages", i + 1)));
            }
        }
        Ok(chosen)
    }
    pub(crate) fn selection(&self, a: &Args, total: usize) -> Result<Vec<usize>> {
        if a.get("pages").is_none() { Ok((0..total).collect()) } else { self.pages(a, "pages") }
    }
    pub(crate) fn page(&self, a: &Args) -> Result<usize> {
        let n = self.doc(a)?.info.pages.len();
        let p = a.int("page")?;
        index(p).filter(|&i| i < n).ok_or_else(|| invalid(format!("page {p} is out of range: the document has {n} pages")))
    }
    pub(crate) fn position(&self, a: &Args, k: &str) -> Result<usize> {
        match self.opt_position(a, k)? {
            Some(i) => Ok(i),
            None => Err(Args::missing(k)),
        }
    }
    pub(crate) fn opt_position(&self, a: &Args, k: &str) -> Result<Option<usize>> {
        a.opt_int(k)?
            .map(|p| {
                let n = self.doc(a)?.info.pages.len();
                index(p)
                    .filter(|&i| i <= n)
                    .ok_or_else(|| invalid(format!("{k} must be between 1 and {} (the document has {n} pages)", n.saturating_add(1))))
            })
            .transpose()
    }
    pub(crate) fn renderer(&mut self, id: DocId) -> Result<&mut PageRenderer> {
        let d = self.session.get(id).ok_or_else(|| failed("no such document"))?;
        if !self.renderers.get(&id).is_some_and(|(bytes, _)| Arc::ptr_eq(bytes, &d.display)) {
            let config = self
                .session
                .render_config(id)
                .unwrap_or_else(|| RenderConfig { password: d.password.as_deref().map(Arc::from), ..Default::default() });
            let renderer = PageRenderer::new(Arc::clone(&d.display), config);
            self.renderers.insert(id, (Arc::clone(&d.display), renderer));
        }
        self.renderers.get_mut(&id).map(|(_, r)| r).ok_or_else(|| failed("no such document"))
    }
    pub(crate) fn page_render(&mut self, a: &Args) -> Result<Vec<Content>> {
        let d = self.doc_to_copy(a)?;
        let p = self.page(a)?;
        let dpi = a.opt_num("dpi")?.unwrap_or(DEFAULT_DPI);
        if !(1.0..=MAX_DPI).contains(&dpi) {
            return Err(invalid(format!("dpi must be between 1 and {MAX_DPI}")));
        }
        let scale = (dpi / 72.) as f32;
        let out = match (a.opt_int("hide_text_block")?, a.opt_int("hide_added_text")?) {
            (None, None) => self.renderer(d.id)?.render(request(p, RequestKind::Pixels, scale)),
            (Some(_), Some(_)) => return Err(invalid("choose only one of hide_text_block and hide_added_text")),
            (Some(n), None) => {
                if n <= 0 {
                    return Err(invalid("hide_text_block must be a positive paragraph index from text_paragraphs"));
                }
                let block = self.paragraph_index(d.id, p, n, &d.text_blocks(p))?;
                d.text_edit_preview(p, block).map_err(failed)?.render_background(scale).map_err(failed)?
            }
            (None, Some(n)) => {
                let i = index(n).ok_or_else(|| invalid("hide_added_text must be a positive added text index from object_list"))?;
                d.added_text_preview(p, i).map_err(failed)?.render_background(scale).map_err(failed)?
            }
        };
        rendered_content(&checked(out, p)?, p)
    }
    pub fn render_pixels(&mut self, doc: u64, page: usize, scale: f32) -> Result<(u32, u32, baya_pdf_render::Pixels)> {
        let max = MAX_DPI / 72.;
        if !(0. < scale && scale <= max as f32) {
            return Err(invalid(format!("scale must be between 0 and {max}")));
        }
        let id = DocId(doc);
        let Some(d) = self.session.get(id) else { return Err(failed(format!("no open document with id {doc} (see doc_list)"))) };
        d.check_copying().map_err(failed)?;
        let n = d.info.pages.len();
        let at = page.checked_sub(1).filter(|&v| v < n).ok_or_else(|| invalid(format!("page {page} is out of range: the document has {n} pages")))?;
        let image = checked(self.renderer(id)?.render(request(at, RequestKind::Pixels, scale)), at)?;
        Ok((image.width, image.height, image.rgba))
    }
    pub(crate) fn page_text_results(
        &mut self,
        id: DocId,
        pages: &[usize],
        extract: &mut impl FnMut(&Arc<Vec<u8>>, Option<Arc<str>>, &[usize]) -> PageTexts,
    ) -> Result<PageTexts> {
        let d = self.session.get(id).ok_or_else(|| failed("no such document"))?;
        self.texts.prepare(id, &d.bytes);
        let mut unique = pages.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut results = HashMap::with_capacity(unique.len());
        unique.retain(|&p| {
            let item = if p >= d.info.pages.len() {
                Err("page is out of range".into())
            } else if let Some(v) = self.texts.get(id, p) {
                Ok(v)
            } else {
                return true;
            };
            results.insert(p, item);
            false
        });
        if !unique.is_empty() {
            let secret = d.password.as_deref().map(Arc::from);
            for (p, value) in extract(&d.bytes, secret, &unique) {
                if let Ok(t) = &value {
                    self.texts.insert(id, p, &d.bytes, Arc::clone(t))
                }
                results.insert(p, value);
            }
        }
        let mut out = Vec::with_capacity(pages.len());
        for &n in pages {
            out.push((n, results.get(&n).cloned().unwrap_or_else(|| Err("text extraction returned no result".to_owned()))))
        }
        Ok(out)
    }
    pub(crate) fn page_texts(&mut self, id: DocId, pages: &[usize]) -> Result<Vec<Arc<PageText>>> {
        let mut output = Vec::with_capacity(pages.len());
        for (n, item) in self.page_text_results(id, pages, &mut extract_parallel)? {
            output.push(item.map_err(|e| failed(format!("page {}: {e}", n + 1)))?)
        }
        Ok(output)
    }
    pub(crate) fn text_word_count(&self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::word_count::{Counts, Options, count};
        let d = self.doc_to_copy(a)?;
        let select = self.selection(a, d.info.pages.len())?;
        let enabled = |k| a.opt_bool(k).map(Option::unwrap_or_default);
        let opts = Options {
            exclude_tables: enabled("exclude_tables")?,
            exclude_code: enabled("exclude_code")?,
            exclude_images: enabled("exclude_images")?,
        };
        let report = count(d.export_source(), &select, opts, |_| true).map_err(failed)?;
        let show = |v: Counts| json!({"characters":v.characters,"characters_without_spaces":v.characters_without_spaces,"words":v.words});
        let rows: Value = report.pages.into_iter().map(|(i, v)| json!({"counts":show(v),"page":i+1})).collect();
        let mut out =
            json!({"unclassified_structure":report.unclassified_structure,"pages_without_text":report.pages_without_text,"total":show(report.total)});
        out["pages"] = rows;
        Ok(out)
    }
    pub(crate) fn text_extract(&mut self, a: &Args) -> Result<Value> {
        self.text_extract_within(a, MAX_EXTRACT_HTML_BYTES)
    }
    pub(crate) fn text_extract_within(&mut self, a: &Args, html_budget: usize) -> Result<Value> {
        self.text_extract_bounded(a, html_budget, MAX_EXTRACT_RESPONSE_BYTES)
    }
    pub(crate) fn text_extract_bounded(&mut self, a: &Args, html_budget: usize, response_budget: usize) -> Result<Value> {
        let html = match a.opt_str("format")? {
            None | Some("text") => false,
            Some("html") => true,
            Some(v) => return Err(invalid(format!("format must be \"text\" or \"html\", not {v:?}"))),
        };
        let d = self.doc_to_copy(a)?;
        let id = d.id;
        let ids = self.selection(a, d.info.pages.len())?;
        let too_large = || invalid("text extraction exceeds the response budget; request fewer pages per call");
        let overhead = ids.len().saturating_mul(EXTRACT_ROW_OVERHEAD).saturating_add(EXTRACT_HEADER_BYTES);
        let mut budget = JsonByteBudget(response_budget.checked_sub(overhead).ok_or_else(too_large)?);
        let area = a.nums::<4>("rect")?.map(|r| r.map(|x| x as f32));
        let mut left = Some(html_budget);
        let mut truncated = false;
        let mut output = Vec::new();
        for batch in ids.chunks(FIND_MAX_BATCH) {
            let batch_text = self.page_texts(id, batch)?;
            let d = self.doc(a)?;
            for (&n, page) in batch.iter().zip(batch_text) {
                let indices = area.map(|r| page.glyphs_in(r));
                let raw = indices.as_ref().map_or_else(|| page.plain_text(), |ids| page.column_text(ids));
                let mut row = json!({"page":n+1});
                row["text"] = Value::String(raw);
                if page.truncated {
                    row["truncated"] = true.into()
                }
                if html {
                    let mut copy = baya_pdf_engine::RichCopy::default();
                    if let Some(remaining) = left {
                        let glyphs = indices.unwrap_or_else(|| (0..page.glyphs.len()).collect());
                        let rich = d.rich_copy(n, &page, &glyphs).map_err(failed)?;
                        left = remaining.checked_sub(rich.html.len());
                        if left.is_some() {
                            copy = rich
                        }
                    }
                    truncated |= left.is_none() || copy.truncated;
                    row["html"] = Value::String(copy.html);
                    row["styles_incomplete"] = (copy.styles_incomplete || left.is_none()).into()
                }
                serde_json::to_writer(&mut budget, &row).map_err(|_| too_large())?;
                output.push(row)
            }
        }
        let mut answer = json!({});
        answer["pages"] = Value::Array(output);
        if html {
            answer["html_truncated"] = truncated.into()
        }
        Ok(answer)
    }

    pub(crate) fn text_find(&mut self, a: &Args) -> Result<Value> {
        self.text_find_with(a, &mut extract_parallel)
    }
    pub(crate) fn text_find_with(
        &mut self,
        a: &Args,
        extract: &mut impl FnMut(&Arc<Vec<u8>>, Option<Arc<str>>, &[usize]) -> PageTexts,
    ) -> Result<Value> {
        let d = self.doc(a)?;
        let (id, n) = (d.id, d.info.pages.len());
        let query = a.str("query")?;
        let amount = |k, default, min| a.opt_int(k).map(|v| usize::try_from(v.unwrap_or(default).max(min)).unwrap_or(usize::MAX));
        let limit = amount("limit", 500, 1)?;
        let start = match a.opt_int("start_page")? {
            None => 0,
            Some(p) => index(p).filter(|&v| v < n).ok_or_else(|| invalid(format!("start_page {p} is out of range: the document has {n} pages")))?,
        };
        let skip = amount("skip", 0, 0)?;
        let stop = a.opt_bool("stop_at_limit")? == Some(true);
        let mut hits = HitList { remaining: FIND_MAX_RESPONSE_TEXT_BYTES, ..Default::default() };
        'fetch: for span in batches(start, n, if stop { 1 } else { FIND_FIRST_BATCH }) {
            let pages = span.collect::<Vec<_>>();
            for (page, result) in self.page_text_results(id, &pages, extract)? {
                let t = match result {
                    Ok(v) => v,
                    Err(err) => {
                        hits.warn(page, err);
                        continue;
                    }
                };
                let omit = if page == start { skip } else { 0 };
                let take = (limit - hits.items.len()).saturating_add(omit).saturating_add(usize::from(!stop));
                for (k, r) in t.find_opts_limited(query, false, false, take).into_iter().enumerate().skip(omit) {
                    if hits.items.len() == limit {
                        hits.cursor = Some((page, k));
                        break 'fetch;
                    }
                    let (s, cut) = clip_match_text(t.text_of(r.clone()));
                    if let Some(left) = hits.remaining.checked_sub(s.len()) {
                        hits.remaining = left
                    } else {
                        hits.cursor = Some((page, k));
                        break 'fetch;
                    }
                    let mut row = json!({"page":page+1,"rects":t.line_rects(r)});
                    row["text"] = Value::String(s);
                    if cut {
                        row["text_truncated"] = true.into()
                    }
                    hits.items.push(row);
                    if stop && hits.items.len() == limit {
                        hits.cursor = Some((page, k.saturating_add(1)));
                        hits.stopped = true;
                        break 'fetch;
                    }
                }
            }
        }
        Ok(hits.output(query, stop))
    }
    pub(crate) fn text_replace(&mut self, a: &Args) -> Result<Value> {
        self.text_replace_with(a, &mut extract_parallel)
    }
    pub(crate) fn text_replace_with(
        &mut self,
        a: &Args,
        extract: &mut impl FnMut(&Arc<Vec<u8>>, Option<Arc<str>>, &[usize]) -> PageTexts,
    ) -> Result<Value> {
        use baya_pdf_engine::find_replace::{Found, Replace, Which, match_ends};
        let d = self.doc(a)?;
        let id = d.id;
        let mut pages = self.selection(a, d.info.pages.len())?;
        let query = Replace {
            find: a.str("find")?.into(),
            with: a.str("replace")?.into(),
            case_sensitive: a.opt_bool("case_sensitive")? == Some(true),
            whole_words: a.opt_bool("whole_words")? == Some(true),
        };
        let all = a.opt_bool("all")? != Some(false);
        pages.sort_unstable();
        pages.dedup();
        let mut errors = vec![];
        let mut found = Found::new();
        let mut chosen = all.then_some(Which::All);
        'read: for range in batches(0, pages.len(), if all { FIND_MAX_BATCH } else { FIND_FIRST_BATCH }) {
            for (i, row) in self.page_text_results(id, &pages[range], extract)? {
                match row {
                    Err(reason) => {
                        errors.push((i, reason));
                        if !all {
                            break 'read;
                        }
                    }
                    Ok(t) if all => {
                        let ends = t.find_opts(&query.find, query.case_sensitive, query.whole_words).iter().map(|m| match_ends(&t, m)).collect();
                        found.insert(i, ends);
                    }
                    Ok(t) => {
                        chosen = Which::first_in(std::iter::once((i, t.as_ref())), &query);
                        if chosen.is_some() {
                            break 'read;
                        }
                    }
                }
            }
        }
        let selected = if chosen.is_some() { pages.as_slice() } else { &[] };
        let mut plan = self.doc(a)?.plan_replace(selected, &query, chosen.unwrap_or(Which::All), all.then_some(&found)).map_err(failed)?;
        for (p, err) in errors {
            plan.unreadable_page(p, &err)
        }
        let changed = plan.edit.is_some();
        let mut out = if let Some(edit) = plan.edit.take() { self.apply(a, edit)? } else { summary(self.doc(a)?) };
        out["changed"] = changed.into();
        out["replaced"] = json!(plan.replaced);
        out["pages"] = plan.pages.iter().map(|&p| Value::from(p + 1)).collect();
        out["skipped"] = json!(plan.skipped_total());
        out["skipped_by"] = Value::Object(plan.skipped.iter().map(|(kind, n)| (kind.key().to_string(), json!(n))).collect());
        if !plan.refusals.is_empty() {
            out["refusals"] = json!(plan.refusals)
        }
        Ok(out)
    }
    pub(crate) fn command_list(&self, a: &Args) -> Result<Value> {
        let current = a.opt_int("doc")?.map(|_| self.doc(a).map(|d| d.id)).transpose()?;
        let pattern = a.opt_str("filter")?.unwrap_or_default().to_lowercase();
        let only = a.opt_bool("enabled_only")? == Some(true);
        let mac = cfg!(target_os = "macos");
        let mut items = Vec::new();
        for c in commands::COMMANDS {
            let enabled = commands::is_enabled(c, &self.session, current);
            if only && !enabled {
                continue;
            }
            let label = commands::current_label(c, &self.session, current);
            let mut row = json!({"id":c.id,"label":label,"menu":c.menu,"enabled":enabled});
            if !pattern.is_empty() && !["id", "label", "menu"].iter().any(|&k| row[k].to_string().to_lowercase().contains(&pattern)) {
                continue;
            }
            let tool = tools::tool_for_command(c.id);
            row["tool"] = json!(tool);
            row["params"] = tool.and_then(tools::find).map(|d| d.input_schema.clone()).unwrap_or_default();
            row["shortcut"] = json!(c.shortcut_for(mac).map(|s| s.label(mac)));
            items.push(row);
        }
        let mut result = json!({});
        result["commands"] = Value::Array(items);
        Ok(result)
    }
}
fn batches(mut first: usize, end: usize, mut size: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    std::iter::from_fn(move || {
        if first >= end {
            return None;
        }
        let start = first;
        first = first.saturating_add(size).min(end);
        size = (size * 2).min(FIND_MAX_BATCH);
        Some(start..first)
    })
}
#[derive(Default)]
struct HitList {
    items: Vec<Value>,
    warnings: Vec<Value>,
    seen: usize,
    remaining: usize,
    cursor: Option<(usize, usize)>,
    stopped: bool,
}
impl HitList {
    fn warn(&mut self, page: usize, err: String) {
        self.seen += 1;
        if self.warnings.len() < FIND_MAX_WARNINGS {
            let (error, truncated) = clip(err, FIND_MAX_WARNING_BYTES);
            self.warnings.push(json!({"error":error,"error_truncated":truncated,"page":page+1}))
        }
    }
    fn output(self, query: &str, stop: bool) -> Value {
        let mut reply = json!({"query":query,"complete":self.cursor.is_none()&&self.seen==0,"count":self.items.len(),"warning_count":self.seen,"warnings_truncated":self.seen>self.warnings.len()});
        if stop {
            reply["stopped_at_limit"] = self.stopped.into()
        }
        if let Some((page, k)) = self.cursor {
            reply["next"] = json!({"start_page":page+1,"skip":k})
        }
        reply["matches"] = Value::Array(self.items);
        reply["warnings"] = Value::Array(self.warnings);
        reply
    }
}
pub(crate) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let encoded = baya_pdf_engine::export::encode_png(width, height, rgba);
    encoded.map_err(failed)
}
pub(crate) fn rendered_content(page: &baya_pdf_render::RenderedPage, index: usize) -> Result<Vec<Content>> {
    let (width, height) = (page.width, page.height);
    let data = encode_png(width, height, &page.rgba)?;
    let mut result = vec![Content::Png { width, height, data }];
    if !page.warnings.is_empty() {
        let warnings: Value = page.warnings.iter().copied().map(|w| Value::from(render_warning_text(w))).collect();
        result.push(Content::Json(json!({"warnings":warnings,"page":index.saturating_add(1)})))
    }
    Ok(result)
}
fn render_warning_text(warning: baya_pdf_render::RenderWarning) -> &'static str {
    use baya_pdf_render::RenderWarning::*;
    match warning {
        ContentTruncated => "content past the page's safety budget, or a picture whose JBIG2 mask is past a decoder limit, was skipped",
        ColourFallback => "a colour that could not be computed was painted in a fallback colour",
        MalformedIndexedImage => "an image with a malformed Indexed colour table may be drawn wrongly or not at all",
        Type3WidthsMissing => "a Type 3 font has no /Widths; its glyphs were spaced by the widths their glyph procedures give",
    }
}

pub(crate) fn extract_parallel(bytes: &Arc<Vec<u8>>, password: Option<Arc<str>>, pages: &[usize]) -> PageTexts {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let workers =
        if pages.len() < 8 || cfg!(target_arch = "wasm32") { 1 } else { std::thread::available_parallelism().map_or(1, usize::from).min(8) };
    let next = AtomicUsize::new(0);
    let run = || {
        let mut renderer = PageRenderer::new(Arc::clone(bytes), RenderConfig { password: password.clone(), ..Default::default() });
        let mut rows = Vec::new();
        while let Some(&i) = pages.get(next.fetch_add(1, Ordering::Relaxed)) {
            let result = renderer.render(request(i, RequestKind::Text, 1.));
            rows.push((
                i,
                match result.error {
                    Some(reason) => Err(reason),
                    None => Ok(result.text.unwrap_or_default()),
                },
            ))
        }
        rows
    };
    if workers == 1 {
        return run();
    }
    let mut combined = std::thread::scope(|scope| {
        let pool: Vec<_> = (1..workers).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, run).ok()).collect();
        let mut data = run();
        for worker in pool {
            if let Ok(mut batch) = worker.join() {
                data.append(&mut batch)
            }
        }
        data
    });
    combined.sort_unstable_by_key(|entry| entry.0);
    combined
}
