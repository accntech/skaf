use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hayro::{RenderCache, hayro_interpret as interpreter, hayro_syntax::Pdf};
use interpreter::font::Glyph;
use interpreter::hayro_cmap::BfString;
use interpreter::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache,
    InterpreterSettings, Paint, PathDrawMode, RectExt, SoftMask, interpret_page,
};
use kurbo::{Affine, BezPath, Point, Rect};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary, text_string};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

const MAX_WORDS: usize = 200_000;
const MAX_GLYPHS_PER_PAGE: usize = 300_000;
const MAX_COMPARISON_CELLS: usize = 16_000_000;
const MAX_MARKS: usize = 10_000;

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let other = json!({"type":"integer"});
    let pages = json!({"type":"array","minItems":1,"items":doc});
    [
        ("doc_compare","Compare words and optionally compare rendered pages.",true,
         json!({"doc":doc,"other":other,"pages":pages,"limit":doc,"visual":{"type":"boolean"}}),
         json!(["doc","other"])),
        ("doc_compare_report","Save the differences as a PDF document.",false,
         json!({"doc":doc,"other":other,"pages":pages,"path":{"type":"string"}}),
         json!(["doc","other","path"])),
        ("doc_compare_mark","Mark differences with annotations on the newer PDF.",false,
         json!({"doc":doc,"other":other,"pages":pages}),
         json!(["doc","other"])),
    ].into_iter().map(|(name,description,read_only,properties,required)|json!({
        "name":name,"description":description,"read_only":read_only,"command":"doc.compare",
        "input_schema":{"type":"object","additionalProperties":false,"required":required,"properties":properties},
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareArgs {
    #[serde(rename = "doc")]
    _doc: usize,
    #[serde(rename = "other")]
    _other: usize,
    pages: Option<Vec<u32>>,
    limit: Option<usize>,
    #[serde(default)]
    visual: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    #[serde(rename = "doc")]
    _doc: usize,
    #[serde(rename = "other")]
    _other: usize,
    pages: Option<Vec<u32>>,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkArgs {
    #[serde(rename = "doc")]
    _doc: usize,
    #[serde(rename = "other")]
    _other: usize,
    pages: Option<Vec<u32>>,
}

struct Word {
    text: String,
    page: u32,
    line: usize,
    rect: Rect,
}

#[derive(Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Replaced,
    Inserted,
    Deleted,
}

#[derive(Serialize)]
struct Span {
    text: String,
    page: u32,
    rects: Vec<[f64; 4]>,
}

#[derive(Serialize)]
struct Difference {
    kind: Kind,
    old: Span,
    new: Span,
}

struct Changes {
    replaced: usize,
    deleted: usize,
    inserted: usize,
    details: Vec<Difference>,
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

pub(crate) fn compare(older: &Document, newer: &Document, args: Value) -> Result<Value, String> {
    let args: CompareArgs = decode(args)?;
    let limit = args.limit.unwrap_or(500);
    if limit == 0 {
        return Err("comparison limit must be positive".into());
    }
    let older = as_hayro(older)?;
    let newer = as_hayro(newer)?;
    let pages = selected_pages(&older, &newer, args.pages)?;
    let old = extract(&older, &pages)?;
    let new = extract(&newer, &pages)?;
    let mut changes = diff(&old, &new, limit)?;
    resolve_empty_pages(&mut changes, &pages, &older, &newer, &old, &new);
    let (similarity, visual) = if args.visual {
        compare_visual(&older, &newer, &pages)
    } else {
        (vec![], vec![])
    };
    Ok(
        json!({"old_words":old.len(),"new_words":new.len(),"replaced":changes.replaced,
        "inserted":changes.inserted,"deleted":changes.deleted,"changes":changes.details,
        "identical":changes.replaced+changes.inserted+changes.deleted==0,
        "visual":visual,"similarity":similarity}),
    )
}

pub(crate) fn report(
    older: &Document,
    newer: &Document,
    older_name: &str,
    newer_name: &str,
    args: Value,
) -> Result<(PathBuf, Vec<u8>), String> {
    let args: ReportArgs = decode(args)?;
    let older = as_hayro(older)?;
    let newer = as_hayro(newer)?;
    let pages = selected_pages(&older, &newer, args.pages)?;
    let old = extract(&older, &pages)?;
    let new = extract(&newer, &pages)?;
    let mut changes = diff(&old, &new, MAX_WORDS)?;
    resolve_empty_pages(&mut changes, &pages, &older, &newer, &old, &new);
    let mut summary = format!(
        "Document comparison\nEarlier PDF: {older_name}\nCurrent PDF: {newer_name}\nTotal differences: {} ({} replaced, {} inserted, {} deleted).\n",
        changes.details.len(),
        changes.replaced,
        changes.inserted,
        changes.deleted
    );
    for (index, change) in changes.details.into_iter().enumerate() {
        use std::fmt::Write as _;
        let kind = match change.kind {
            Kind::Deleted => "Deleted",
            Kind::Inserted => "Inserted",
            Kind::Replaced => "Replaced",
        };
        writeln!(
            summary,
            "{}. {kind} (old page {}, new page {})",
            index + 1,
            change.old.page,
            change.new.page
        )
        .unwrap();
        if !change.old.text.is_empty() {
            writeln!(summary, "   Old: {}", change.old.text).unwrap();
        }
        if !change.new.text.is_empty() {
            writeln!(summary, "   New: {}", change.new.text).unwrap();
        }
    }
    let encoding = lopdf::Encoding::SimpleEncoding(b"WinAnsiEncoding");
    let representable = |text: &str| matches!(Document::decode_text(&encoding,&Document::encode_text(&encoding,text)).as_deref(),Ok(v) if v==text);
    if !representable(&summary) {
        summary = summary
            .chars()
            .flat_map(|ch| {
                let value = ch.to_string();
                if representable(&value) {
                    value.chars().collect::<Vec<_>>()
                } else {
                    ch.escape_unicode().collect()
                }
            })
            .collect();
    }
    let (mut doc, _) = crate::automation::document::create::make(
        json!({"from":"text","text":summary,
        "name":args.path.file_name().and_then(|filename|filename.to_str()).unwrap_or("Comparison.pdf")}),
        |_: &Path| Err("comparison report requires no input files".into()),
    )?;
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).map_err(|error| error.to_string())?;
    Ok((args.path, bytes))
}

fn resolve_empty_pages(
    changes: &mut Changes,
    pages: &[u32],
    older: &Pdf,
    newer: &Pdf,
    old: &[Word],
    new: &[Word],
) {
    let selected = pages.first().copied().unwrap_or(1);
    for change in &mut changes.details {
        if old.is_empty() {
            change.old.page = selected.min(older.pages().len() as u32).max(1);
        }
        if new.is_empty() {
            change.new.page = selected.min(newer.pages().len() as u32).max(1);
        }
    }
}

fn as_hayro(pdf: &Document) -> Result<Pdf, String> {
    let mut snapshot = Vec::new();
    pdf.clone()
        .save_to(&mut snapshot)
        .map_err(|error| error.to_string())?;
    Pdf::new(Arc::new(snapshot))
        .map_err(|error| format!("unable to interpret PDF for comparison: {error:?}"))
}

fn selected_pages(
    older: &Pdf,
    newer: &Pdf,
    selection: Option<Vec<u32>>,
) -> Result<Vec<u32>, String> {
    let count = u32::try_from(older.pages().len().max(newer.pages().len()))
        .map_err(|_| "too many pages")?;
    if let Some(selection) = selection {
        if selection.is_empty() || selection.iter().any(|page| *page == 0 || *page > count) {
            return Err("comparison page number is outside both documents".into());
        }
        Ok(selection
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect())
    } else {
        Ok((1..=count).collect())
    }
}

#[derive(Default)]
struct Glyphs {
    buffer: Vec<GlyphPosition>,
    overflow: bool,
}

struct GlyphPosition {
    value: BfString,
    origin: Point,
    advance: Point,
    rect: Rect,
}

impl<'pdf> Device<'pdf> for Glyphs {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'pdf>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'pdf>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'pdf>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'pdf, '_>, _: Affine) {}
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph(
        &mut self,
        glyph: &Glyph<'pdf>,
        transform: Affine,
        glyph_transform: Affine,
        _: &Paint<'pdf>,
        _: &GlyphDrawMode,
    ) {
        if self.buffer.len() >= MAX_GLYPHS_PER_PAGE {
            self.overflow = true;
            return;
        }
        let value = glyph.as_unicode().unwrap_or(BfString::Char('\u{fffd}'));
        let width = match glyph {
            Glyph::Outline(glyph) => glyph.advance_width().unwrap_or(0.0),
            Glyph::Type3(_) => 0.0,
        };
        let transform = transform * glyph_transform;
        let origin = transform * Point::ZERO;
        let advance = transform * Point::new(f64::from(width), 0.0);
        // Use the em band around the baseline to cover the text run and its descenders.
        let rect = transform.transform_rect_bbox(Rect::new(0.0, -200.0, f64::from(width), 800.0));
        if rect.is_finite() {
            self.buffer.push(GlyphPosition {
                value,
                origin,
                advance,
                rect,
            });
        }
    }
}

fn extract(pdf: &Pdf, pages: &[u32]) -> Result<Vec<Word>, String> {
    let cache = InterpreterCache::new();
    let mut words = Vec::new();
    for &number in pages {
        let Some(page) = pdf.pages().get(number as usize - 1) else {
            continue;
        };
        let bbox = page.intersected_crop_box().to_kurbo();
        let mut context = Context::new(
            Affine::IDENTITY,
            bbox,
            &cache,
            page.xref(),
            InterpreterSettings {
                render_annotations: false,
                ..InterpreterSettings::default()
            },
        );
        let mut glyphs = Glyphs::default();
        interpret_page(page, &mut context, &mut glyphs);
        if glyphs.overflow {
            return Err("page exceeds the comparison glyph budget".into());
        }
        words.extend(page_words(glyphs.buffer, number, bbox));
        if words.len() > MAX_WORDS {
            return Err("document exceeds the comparison word budget".into());
        }
    }
    Ok(words)
}

fn page_words(glyphs: Vec<GlyphPosition>, page: u32, bbox: Rect) -> Vec<Word> {
    let mut words = Vec::new();
    let mut line = 0;
    let mut previous: Option<(Point, Point, f64)> = None;
    let mut active: Option<Word> = None;
    for glyph in glyphs {
        if !bbox.contains(glyph.rect.center()) {
            continue;
        }
        if let Some((origin, end, height)) = previous {
            let same_line = (origin.y - glyph.origin.y).abs() <= height * 0.35;
            let gap = glyph.origin.x - end.x;
            if !same_line || gap < -height * 0.75 || gap > height * 0.22 {
                words.extend(active.take());
            }
            if !same_line || gap < -height * 0.75 {
                line += 1;
            }
        }
        previous = Some((
            glyph.origin,
            glyph.advance,
            glyph.rect.height().abs().max(1.0),
        ));
        let text = match glyph.value {
            BfString::Char(c) => c.to_string(),
            BfString::String(s) => s,
        };
        for part in text.split_inclusive(char::is_whitespace) {
            let clean = part.trim_end_matches(char::is_whitespace);
            if !clean.is_empty() {
                let word = active.get_or_insert_with(|| Word {
                    text: String::new(),
                    page,
                    line,
                    rect: glyph.rect,
                });
                word.text.push_str(clean);
                word.rect = word.rect.union(glyph.rect);
            }
            if clean.len() != part.len() {
                words.extend(active.take());
            }
        }
    }
    words.extend(active);
    words
}

fn diff(old: &[Word], new: &[Word], limit: usize) -> Result<Changes, String> {
    let mut prefix = 0;
    while prefix < old.len().min(new.len()) && old[prefix].text == new[prefix].text {
        prefix += 1;
    }
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > prefix && new_end > prefix && old[old_end - 1].text == new[new_end - 1].text {
        old_end -= 1;
        new_end -= 1;
    }
    let mut changes = Changes {
        replaced: 0,
        deleted: 0,
        inserted: 0,
        details: Vec::new(),
    };
    if old_end == prefix || new_end == prefix {
        changes.add(old, new, prefix..old_end, prefix..new_end, limit);
        return Ok(changes);
    }
    let columns = new_end - prefix + 1;
    let cells = (old_end - prefix + 1)
        .checked_mul(columns)
        .filter(|n| *n <= MAX_COMPARISON_CELLS)
        .ok_or(
            "word comparison exceeds the edit complexity limit; compare a narrower page range",
        )?;
    let mut lcs = vec![0u32; cells];
    for i in (prefix..old_end).rev() {
        for j in (prefix..new_end).rev() {
            let k = (i - prefix) * columns + (j - prefix);
            lcs[k] = if old[i].text == new[j].text {
                1 + lcs[k + columns + 1]
            } else {
                lcs[k + columns].max(lcs[k + 1])
            };
        }
    }
    let (mut i, mut j) = (prefix, prefix);
    let (mut start_old, mut start_new) = (i, j);
    while i < old_end && j < new_end {
        let k = (i - prefix) * columns + (j - prefix);
        if old[i].text == new[j].text {
            changes.add(old, new, start_old..i, start_new..j, limit);
            i += 1;
            j += 1;
            start_old = i;
            start_new = j;
        } else if lcs[k + columns] >= lcs[k + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    changes.add(old, new, start_old..old_end, start_new..new_end, limit);
    Ok(changes)
}

impl Changes {
    fn add(
        &mut self,
        old: &[Word],
        new: &[Word],
        old_range: std::ops::Range<usize>,
        new_range: std::ops::Range<usize>,
        limit: usize,
    ) {
        let kind = match (old_range.is_empty(), new_range.is_empty()) {
            (true, true) => return,
            (true, false) => {
                self.inserted += 1;
                Kind::Inserted
            }
            (false, true) => {
                self.deleted += 1;
                Kind::Deleted
            }
            (false, false) => {
                self.replaced += 1;
                Kind::Replaced
            }
        };
        if self.details.len() < limit {
            let old_fallback = new.get(new_range.start).map_or(1, |word| word.page);
            let new_fallback = old.get(old_range.start).map_or(1, |word| word.page);
            self.details.push(Difference {
                kind,
                old: span(old, old_range, old_fallback),
                new: span(new, new_range, new_fallback),
            });
        }
    }
}

fn span(words: &[Word], range: std::ops::Range<usize>, fallback: u32) -> Span {
    let page = words
        .get(range.start)
        .or_else(|| words.last())
        .map_or(fallback, |word| word.page);
    let mut lines: Vec<(usize, Rect)> = Vec::new();
    let mut text = String::new();
    for word in &words[range] {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
        if word.page != page {
            continue;
        }
        if let Some((line, rect)) = lines.last_mut()
            && *line == word.line
        {
            *rect = rect.union(word.rect);
        } else {
            lines.push((word.line, word.rect));
        }
    }
    let round = |number: f64| (number * 100.0).round() / 100.0;
    Span {
        text,
        page,
        rects: lines
            .into_iter()
            .map(|(_, r)| [round(r.x0), round(r.y0), round(r.x1), round(r.y1)])
            .collect(),
    }
}

fn compare_visual(older: &Pdf, newer: &Pdf, pages: &[u32]) -> (Vec<Value>, Vec<Value>) {
    let older_cache = RenderCache::new();
    let newer_cache = RenderCache::new();
    let mut similarity = Vec::new();
    let mut regions = Vec::new();
    for &number in pages {
        let (Some(old_page), Some(new_page)) = (
            older.pages().get(number as usize - 1),
            newer.pages().get(number as usize - 1),
        ) else {
            continue;
        };
        let old = crate::pdf::rasterize(old_page, 72.0, &older_cache);
        let new = crate::pdf::rasterize(new_page, 72.0, &newer_cache);
        let (Ok(old), Ok(new)) = (old, new) else {
            similarity.push(json!({"page":number,"ssim":null}));
            continue;
        };
        let old_dimensions = (usize::from(old.width()), usize::from(old.height()));
        let new_dimensions = (usize::from(new.width()), usize::from(new.height()));
        let width = old_dimensions.0.max(new_dimensions.0);
        let height = old_dimensions.1.max(new_dimensions.1);
        if width.saturating_mul(height) > 24_000_000 {
            similarity.push(json!({"page":number,"ssim":null}));
            continue;
        }
        let old_pixels = old.data_as_u8_slice();
        let new_pixels = new.data_as_u8_slice();
        let pixel = |buffer: &[u8], dim: (usize, usize), x: usize, y: usize| -> [u8; 3] {
            if x >= dim.0 || y >= dim.1 {
                return [255; 3];
            }
            let start = (y * dim.0 + x) * 4;
            [buffer[start], buffer[start + 1], buffer[start + 2]]
        };
        let luminance =
            |[r, g, b]: [u8; 3]| 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
        let mut affected: Option<[usize; 4]> = None;
        let mut score = 0.0;
        let mut tiles = 0;
        for top in (0..height).step_by(8) {
            for left in (0..width).step_by(8) {
                let mut count = 0.;
                let mut sums = [0.; 5];
                for y in top..(top + 8).min(height) {
                    for x in left..(left + 8).min(width) {
                        let a = pixel(old_pixels, old_dimensions, x, y);
                        let b = pixel(new_pixels, new_dimensions, x, y);
                        let a_inc = x < old_dimensions.0 && y < old_dimensions.1;
                        let b_inc = x < new_dimensions.0 && y < new_dimensions.1;
                        if a_inc != b_inc || a.into_iter().zip(b).any(|(a, b)| a.abs_diff(b) > 16) {
                            let [x0, y0, x1, y1] = affected.get_or_insert([x, y, x + 1, y + 1]);
                            *x0 = (*x0).min(x);
                            *y0 = (*y0).min(y);
                            *x1 = (*x1).max(x + 1);
                            *y1 = (*y1).max(y + 1);
                        }
                        let a = luminance(a);
                        let b = luminance(b);
                        sums[0] += a;
                        sums[1] += b;
                        sums[2] += a * a;
                        sums[3] += b * b;
                        sums[4] += a * b;
                        count += 1.;
                    }
                }
                let [a, b, aa, bb, ab] = sums.map(|sum| sum / count);
                let variance_a = (aa - a * a).max(0.);
                let variance_b = (bb - b * b).max(0.);
                let covariance = ab - a * b;
                let (c1, c2) = (6.5025, 58.5225);
                score += ((2. * a * b + c1) * (2. * covariance + c2))
                    / ((a * a + b * b + c1) * (variance_a + variance_b + c2));
                tiles += 1;
            }
        }
        let ssim = (score / (tiles as f64) * 10000.).round() / 10000.;
        similarity.push(json!({"page":number,"ssim":ssim}));
        if let Some([x0, y0, x1, y1]) = affected {
            let round_down = |n: usize| n / 4 * 4;
            let round_up = |n: usize| n.div_ceil(4) * 4;
            regions.push(
                json!({"page":number,"rect":[round_down(x0),round_down(height-y1),
                round_up(x1).min(width),round_up(height-y0).min(height)]}),
            );
        }
    }
    (similarity, regions)
}

pub(crate) struct Change {
    page: ObjectId,
    before: Option<Object>,
    after: Vec<Object>,
    annotations: Vec<(ObjectId, Object)>,
}

impl Change {
    pub(crate) fn label(&self) -> &str {
        "Mark differences"
    }

    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        let page = pdf
            .get_dictionary_mut(self.page)
            .map_err(|error| error.to_string())?;
        if forward {
            page.set("Annots", Object::Array(self.after.clone()));
            for (id, dict) in &self.annotations {
                pdf.objects.insert(*id, dict.clone());
            }
        } else {
            if let Some(before) = &self.before {
                page.set("Annots", before.clone());
            } else {
                page.remove(b"Annots");
            }
            for (id, _) in &self.annotations {
                pdf.objects.remove(id);
            }
        }
        Ok(())
    }
}

pub(crate) fn mark(
    older: &Document,
    newer: &mut Document,
    args: Value,
) -> Result<(Value, Vec<Change>), String> {
    let args: MarkArgs = decode(args)?;
    let old_pdf = as_hayro(older)?;
    let new_pdf = as_hayro(newer)?;
    let pages = selected_pages(&old_pdf, &new_pdf, args.pages)?;
    let mut annotations = BTreeMap::<u32, Vec<Dictionary>>::new();
    let mut comments = 0;
    let pdf_pages = newer.get_pages();
    let last_new = u32::try_from(new_pdf.pages().len()).map_err(|_| "too many pages to mark")?;
    if last_new == 0 {
        return Ok((json!({"comments":0}), Vec::new()));
    }
    for &page in &pages {
        let old = extract(&old_pdf, &[page])?;
        let new = extract(&new_pdf, &[page])?;
        let changes = diff(&old, &new, MAX_WORDS)?;
        let destination = page.min(last_new);
        let page_id = *pdf_pages
            .get(&destination)
            .ok_or("page for compare marker is missing")?;
        for change in changes.details {
            if comments >= MAX_MARKS {
                return Err("too many differences to mark in one operation".into());
            }
            let target = annotations.entry(destination).or_default();
            if change.kind == Kind::Deleted {
                let location = if page > last_new {
                    let crop = new_pdf.pages()[last_new as usize - 1]
                        .intersected_crop_box()
                        .to_kurbo();
                    [crop.x0, crop.y1]
                } else {
                    change
                        .old
                        .rects
                        .first()
                        .map(|rect| [rect[0], rect[3]])
                        .unwrap_or([0., 0.])
                };
                let rect = [
                    location[0],
                    location[1] - 20.,
                    location[0] + 20.,
                    location[1],
                ];
                target.push(dictionary!{
                    "Type"=>"Annot","Subtype"=>"Text","P"=>page_id,
                    "Rect"=>pdf_rect(rect),"Name"=>"Comment","F"=>4,"T"=>text_string("Compare"),
                    "C"=>vec![1.into(),0.25.into(),0.25.into()],"Contents"=>text_string(&format!("Text removed: {}",change.old.text)),
                    "NM"=>text_string(&uuid::Uuid::new_v4().to_string()),
                });
                comments += 1;
            } else if !change.new.rects.is_empty() {
                let rect = change
                    .new
                    .rects
                    .iter()
                    .fold(None, |bound: Option<Rect>, &[x0, y0, x1, y1]| {
                        let part = Rect::new(x0, y0, x1, y1);
                        Some(bound.map_or(part, |bound| bound.union(part)))
                    })
                    .expect("nonempty rectangles");
                let quad = change
                    .new
                    .rects
                    .iter()
                    .flat_map(|&[x0, y0, x1, y1]| [x0, y1, x1, y1, x0, y0, x1, y0])
                    .map(|value| Object::Real(value as f32))
                    .collect::<Vec<_>>();
                let (color, label) = if change.kind == Kind::Replaced {
                    (
                        [0.26_f32, 0.56, 1.0],
                        format!(
                            "Text changed from {} to {}",
                            change.old.text, change.new.text
                        ),
                    )
                } else {
                    (
                        [0.2_f32, 0.8, 0.3],
                        format!("Text added: {}", change.new.text),
                    )
                };
                target.push(dictionary!{"Type"=>"Annot","Subtype"=>"Highlight","P"=>page_id,
                    "Rect"=>pdf_rect([rect.x0,rect.y0,rect.x1,rect.y1]),"F"=>4,
                    "QuadPoints"=>quad,"T"=>text_string("Compare"),"CA"=>0.5,
                    "C"=>color.into_iter().map(Object::Real).collect::<Vec<_>>(),
                    "Contents"=>text_string(&label),"NM"=>text_string(&uuid::Uuid::new_v4().to_string()),
                });
                comments += 1;
            }
        }
    }
    let mut working = newer.clone();
    let mut history = Vec::new();
    for (number, annotations) in annotations {
        if annotations.is_empty() {
            continue;
        }
        let page = pdf_pages[&number];
        let before = working
            .get_dictionary(page)
            .map_err(|error| error.to_string())?
            .get(b"Annots")
            .ok()
            .cloned();
        let mut after = match &before {
            None | Some(Object::Null) => Vec::new(),
            Some(reference) => match reference {
                Object::Reference(id) => {
                    working.get_object(*id).map_err(|error| error.to_string())?
                }
                array => array,
            }
            .as_array()
            .map_err(|error| error.to_string())?
            .clone(),
        };
        let mut objects = Vec::new();
        for mut annotation in annotations {
            if let Some(appearance) = highlight_appearance(&annotation)? {
                let id = working.new_object_id();
                annotation.set("AP", dictionary! {"N"=>id});
                objects.push((id, Object::Stream(appearance)));
            }
            let id = working.new_object_id();
            after.push(Object::Reference(id));
            objects.push((id, Object::Dictionary(annotation)));
        }
        let change = Change {
            page,
            before,
            after,
            annotations: objects,
        };
        change.apply(&mut working, true)?;
        history.push(change);
    }
    *newer = working;
    Ok((json!({"comments":comments}), history))
}

fn pdf_rect(rect: [f64; 4]) -> Vec<Object> {
    rect.into_iter()
        .map(|value| Object::Real(value as f32))
        .collect()
}

fn highlight_appearance(annotation: &Dictionary) -> Result<Option<Stream>, String> {
    use std::fmt::Write as _;
    if annotation.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Highlight") {
        return Ok(None);
    }
    let array = |key| {
        annotation
            .get(key)
            .and_then(Object::as_array)
            .map_err(|error| error.to_string())
    };
    let floats = |key| {
        array(key)?
            .iter()
            .map(|object| object.as_float().map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()
    };
    let rect = floats(b"Rect")?;
    let color = floats(b"C")?;
    let quads = floats(b"QuadPoints")?;
    let [x0, y0, x1, y1] = rect.as_slice() else {
        return Err("invalid comparison highlight rectangle".into());
    };
    let [r, g, b] = color.as_slice() else {
        return Err("invalid comparison highlight color".into());
    };
    let (width, height) = (x1 - x0, y1 - y0);
    if width <= 0.0 || height <= 0.0 {
        return Ok(None);
    }
    let mut drawing = format!("q /Hi gs {r} {g} {b} rg\n");
    for quad in quads.as_chunks::<8>().0 {
        let (left, top) = (quad[0] - x0, quad[1] - y0);
        let (w, h) = (quad[2] - quad[0], quad[1] - quad[5]);
        writeln!(drawing, "{left} {} {w} {h} re f", top - h)
            .expect("writing to a String cannot fail");
    }
    drawing.push_str("Q\n");
    Ok(Some(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form",
        "BBox"=>vec![0.into(),0.into(),width.into(),height.into()],
        "Resources"=>dictionary!{"ExtGState"=>dictionary!{"Hi"=>dictionary!{"Type"=>"ExtGState","BM"=>"Multiply","ca"=>0.45}}}},
        drawing.into_bytes(),
    )))
}

/// PDF-space positions of text runs, shared by comparison and redaction search.
pub(crate) fn line_words(
    pdf: &Document,
    pages: &[u32],
) -> Result<Vec<(u32, usize, String, Rect)>, String> {
    Ok(extract(&as_hayro(pdf)?, pages)?
        .into_iter()
        .map(|w| (w.page, w.line, w.text, w.rect))
        .collect())
}
