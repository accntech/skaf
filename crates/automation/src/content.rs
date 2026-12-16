use baya_pdf_engine::{ADDED_CHAR_SPACING_LIMIT, AddedContent, AddedText, Edit, FontFamily, TextAlign, TextInk};
use serde_json::{Value, json};

use crate::comments::parse_color;
use crate::{Args, Automation, Result, failed};

const INK_ARGS: &str = "give one of color (#RRGGBB or a name), gray (0 black to 1 white) and cmyk ([c, m, y, k], each 0 to 1)";

use super::printing::bad;
use baya_pdf_engine::{MAX_MOVE_OBJECTS, ObjectKind, ObjectTarget, paragraph_align};
type Rect = [f64; 4];
fn flip([l, t, r, b]: Rect, h: f64) -> Rect {
    [l.min(r), h - t.max(b), l.max(r), h - t.min(b)]
}
fn hundredth(x: f64) -> f64 {
    (100. * x).round() / 100.
}
pub(crate) fn rect_arg(a: &Args, key: &str) -> Result<Option<Rect>> {
    a.nums(key).map_err(|_| bad(format!("{key} must be 4 numbers")))
}
fn point(a: &Args) -> Result<Option<[f64; 2]>> {
    a.nums("at").map_err(|_| bad("at must be [x, y]"))
}
pub(crate) fn parse_align(name: &str) -> Result<TextAlign> {
    match name {
        "centre" | "center" => Ok(TextAlign::Center),
        "justify" => Ok(TextAlign::Justify),
        "left" => Ok(TextAlign::Left),
        "right" => Ok(TextAlign::Right),
        _ => Err(bad(format!("unknown align {name:?}"))),
    }
}
const MAX_ALIGNS: usize = 4096;
pub(crate) fn opt_aligns(a: &Args) -> Result<Option<Vec<Option<TextAlign>>>> {
    let Some(raw) = a.get("aligns") else { return Ok(None) };
    let list = raw.as_array().ok_or_else(|| bad("aligns must be an array of left, center, right, justify, inherit or null"))?;
    if list.len() > MAX_ALIGNS {
        return Err(bad(format!("aligns takes at most {MAX_ALIGNS} entries")));
    }
    let mut rows = Vec::with_capacity(list.len());
    for v in list {
        let value = if v.is_null() || v == "inherit" {
            None
        } else {
            Some(parse_align(v.as_str().ok_or_else(|| bad("each entry of aligns is left, center, right, justify, inherit or null"))?)?)
        };
        rows.push(value)
    }
    Ok(Some(rows))
}
fn format_text(a: &Args, text: &mut AddedText) -> Result<()> {
    if let Some(name) = a.opt_str("font")? {
        text.family = match name.to_ascii_lowercase().as_str() {
            "courier" | "mono" | "monospace" => FontFamily::Courier,
            "helvetica" | "sans" | "arial" => FontFamily::Helvetica,
            "times" | "serif" => FontFamily::Times,
            k => return Err(bad(format!("unknown font {k:?} (helvetica, times, courier)"))),
        }
    }
    text.bold = a.opt_bool("bold")?.unwrap_or(text.bold);
    text.italic = a.opt_bool("italic")?.unwrap_or(text.italic);
    text.size = a.opt_num("size")?.unwrap_or(text.size);
    if let Some(space) = a.opt_num("char_spacing")? {
        if space.abs() > ADDED_CHAR_SPACING_LIMIT {
            return Err(bad(format!("char_spacing must be between -{ADDED_CHAR_SPACING_LIMIT} and {ADDED_CHAR_SPACING_LIMIT} points")));
        }
        text.char_spacing = space;
    }
    match (a.get("color"), a.get("gray"), a.get("cmyk")) {
        (None, None, None) => {}
        (Some(_), None, None) => {
            let rgb = parse_color(a.str("color")?)?;
            text.set_ink(None);
            text.set_color(rgb)
        }
        (None, Some(g), None) => {
            let gray = g.as_f64().filter(|v| (0.0..=1.0).contains(v)).ok_or_else(|| bad("gray takes numbers from 0 to 1"))?;
            text.set_ink(Some(TextInk::Gray(gray)))
        }
        (None, None, Some(parts)) => {
            if parts.as_array().is_none_or(|p| p.len() != 4) {
                return Err(bad("cmyk must be [c, m, y, k]"));
            }
            let components = a
                .nums::<4>("cmyk")
                .ok()
                .flatten()
                .filter(|vals| vals.iter().all(|v| (0.0..=1.0).contains(v)))
                .ok_or_else(|| bad("cmyk takes numbers from 0 to 1"))?;
            text.set_ink(Some(TextInk::Cmyk(components)))
        }
        _ => return Err(bad(INK_ARGS)),
    }
    if let Some(side) = a.opt_str("align")? {
        text.align = parse_align(side)?;
        text.aligns.clear()
    }
    if let Some(mut rows) = opt_aligns(a)? {
        rows.truncate(paragraph_align::count(&text.text));
        text.aligns = paragraph_align::tidy(rows, text.align)
    }
    Ok(())
}
fn patch_image(a: &Args, photo: &mut baya_pdf_engine::AddedImage) -> Result<()> {
    if a.get("text").is_some() {
        return Err(bad("images have no text"));
    }
    for key in ["font", "size", "bold", "italic", "color", "gray", "cmyk", "align", "aligns", "char_spacing"] {
        if a.get(key).is_some() {
            return Err(bad("font, size, bold, italic, color, gray, cmyk, align, aligns and char_spacing apply to text"));
        }
    }
    let angle = a.opt_int("rotate")?.unwrap_or_default().rem_euclid(360);
    if angle % 90 != 0 {
        return Err(bad("rotate must be a multiple of 90"));
    }
    photo.rotation = (photo.rotation + (angle / 90) as u8) % 4;
    photo.flip_h ^= a.opt_bool("flip_h")? == Some(true);
    photo.flip_v ^= a.opt_bool("flip_v")? == Some(true);
    if let Some(trim) = rect_arg(a, "crop")? {
        if !baya_pdf_engine::AddedImage::crop_valid(trim) {
            return Err(bad(
                "crop takes fractions from 0 to under 1 (left, bottom, right, top); left and right together, and bottom and top together, trim at most 0.95",
            ));
        }
        photo.crop = trim
    }
    Ok(())
}
fn item_json(content: &AddedContent, allow: bool) -> Value {
    let AddedContent::Text(run) = content else { return json!({"type":"image"}) };
    let mut row =
        json!({"type":"text","font":run.family.label(),"size":run.size,"italic":run.italic,"bold":run.bold,"char_spacing":run.char_spacing});
    if allow {
        row["text"] = json!(run.text)
    }
    match run.painted_ink() {
        None => {}
        Some(TextInk::Gray(g)) => row["gray"] = json!(g),
        Some(TextInk::Cmyk(c)) => row["cmyk"] = json!(c),
    }
    row
}
struct Item<'d> {
    page: usize,
    index: usize,
    data: &'d AddedContent,
    height: f64,
}
impl Automation {
    pub(crate) fn content_list(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let mut serials = std::collections::HashMap::new();
        let mut rows = vec![];
        for it in doc.added().iter() {
            let position = serials.entry(it.page).or_insert(0usize);
            *position += 1;
            let mut row = item_json(&it.content, doc.allows_copying());
            let mut rect = it.content.rect();
            if let Some(sheet) = doc.info.pages.get(it.page) {
                rect = flip(rect, sheet.height as f64)
            }
            row["page"] = json!(it.page + 1);
            row["index"] = json!(position);
            row["rect"] = json!(rect.map(hundredth));
            rows.push(row)
        }
        let mut out = json!({"count":rows.len()});
        out["items"] = Value::Array(rows);
        Ok(out)
    }
    fn add_item(&mut self, a: &Args, page: usize, edit: Edit, with_rect: bool) -> Result<Value> {
        let mut result = self.apply(a, edit)?;
        let doc = self.doc(a)?;
        let (mut count, mut last) = (0, None);
        for item in doc.added().iter().filter(|entry| entry.page == page) {
            count += 1;
            last = Some(&item.content)
        }
        result["index"] = json!(count);
        if with_rect {
            let h = doc.info.pages[page].height as f64;
            result["rect"] = json!(last.map(|item| flip(item.rect(), h)))
        }
        Ok(result)
    }
    pub(crate) fn page_add_text(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let h = self.doc(a)?.info.pages[page].height as f64;
        let rect = if let Some(r) = rect_arg(a, "rect")? {
            flip(r, h)
        } else {
            let [x, y] = point(a)?.ok_or_else(|| bad("pass at [x, y] (the text's top-left) or rect"))?;
            let top = h - y;
            [x, top - 20., x + a.opt_num("width")?.unwrap_or(200.), top]
        };
        let mut text = AddedText { text: a.str("text")?.into(), rect, ..Default::default() };
        format_text(a, &mut text)?;
        self.add_item(a, page, Edit::AddText { page, text }, false)
    }
    fn picture(&self, raw: &str) -> Result<(String, std::sync::Arc<Vec<u8>>)> {
        let resolved = self.resolve(raw, false)?;
        let label = resolved.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok((label, crate::read_input(&resolved)?.into()))
    }
    pub(crate) fn page_add_image(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let h = self.doc(a)?.info.pages[page].height as f64;
        let rect = rect_arg(a, "rect")?.map(|region| flip(region, h));
        let (name, bytes) = self.picture(a.str("path")?)?;
        self.add_item(a, page, Edit::AddImage { page, name, bytes, rect }, true)
    }

    fn item(&self, a: &Args) -> Result<Item<'_>> {
        let doc = self.doc(a)?;
        let page = self.page(a)?;
        let ordinal = a.int("index")?;
        let missing = || failed(format!("page {} has no added item {ordinal} (see content_list)", page + 1));
        let index = usize::try_from(ordinal).ok().and_then(|n| n.checked_sub(1)).ok_or_else(missing)?;
        let entry = doc.added().iter().filter(|it| it.page == page).nth(index).ok_or_else(missing)?;
        Ok(Item { page, index, data: &entry.content, height: doc.info.pages[page].height as f64 })
    }
    pub(crate) fn content_delete(&mut self, a: &Args) -> Result<Value> {
        let item = self.item(a)?;
        self.apply(a, Edit::DeleteContent { page: item.page, index: item.index })
    }
    pub(crate) fn content_update(&mut self, a: &Args) -> Result<Value> {
        let Item { page, index, data, height } = self.item(a)?;
        let mut content = if let Some(region) = rect_arg(a, "rect")? { data.with_rect(flip(region, height)) } else { data.clone() };
        let replace = match &mut content {
            AddedContent::Text(run) => {
                if ["rotate", "flip_v", "flip_h", "crop", "image"].iter().any(|k| a.get(k).is_some()) {
                    return Err(bad("rotate, flip, crop and image apply to images"));
                }
                if let Some(new_text) = a.opt_str("text")? {
                    run.aligns = paragraph_align::remap(&run.text, new_text, &run.aligns);
                    new_text.clone_into(&mut run.text);
                }
                format_text(a, run)?;
                None
            }
            AddedContent::Image(photo) => {
                patch_image(a, photo)?;
                a.opt_str("image")?.map(|raw| self.picture(raw)).transpose()?
            }
        };
        let update = Edit::UpdateContent { page, index, content };
        let edit = if let Some((name, bytes)) = replace {
            Edit::Batch { label: "Replace image".into(), edits: vec![update, Edit::ReplaceImage { page, index, name, bytes }] }
        } else {
            update
        };
        self.apply(a, edit)
    }
    pub(crate) fn content_copy(&mut self, a: &Args) -> Result<Value> {
        let source = self.doc_to_copy(a)?;
        let item = self.item(a)?;
        let dest = if let Some(id) = a.opt_int("to_doc")? {
            let id = u64::try_from(id).map_err(|_| bad("to_doc must be positive"))?;
            self.session.get(baya_pdf_engine::DocId(id)).ok_or_else(|| failed(format!("no open document with id {id} (see doc_list)")))?
        } else {
            source
        };
        let count = dest.info.pages.len();
        let page = if let Some(number) = a.opt_int("to_page")? {
            usize::try_from(number)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .filter(|p| *p < count)
                .ok_or_else(|| bad(format!("to_page {number} is out of range: the document has {count} pages")))?
        } else if item.page < count {
            item.page
        } else {
            return Err(bad(format!("page {} is out of range in the target: it has {count} pages; pass to_page", item.page + 1)));
        };
        let sheet = &dest.info.pages[page];
        let size = [sheet.width as f64, sheet.height as f64];
        let others = dest.added().iter().filter(|it| it.page == page);
        let index = others.clone().count() + 1;
        let rect = if let Some([x, y]) = point(a)? {
            baya_pdf_engine::added_paste_rect(item.data.rect(), size, 0, Some([x, size[1] - y]))
        } else {
            baya_pdf_engine::added_paste_place(others.map(|it| &it.content), item.data, size)
        };
        let file = if matches!(item.data, AddedContent::Image(_)) {
            let (ext, data) = source.added_image_file(item.page, item.index).map_err(failed)?;
            Some((format!("Pasted image.{ext}"), data.into()))
        } else {
            None
        };
        let command = Edit::PasteContent { file, page, content: item.data.with_rect(rect) };
        let arg = json!({"doc":dest.id.0});
        let mut result = self.apply(&Args(&arg), command)?;
        result["rect"] = json!(flip(rect, size[1]).map(hundredth));
        result["index"] = json!(index);
        result["page"] = json!(page + 1);
        Ok(result)
    }
    pub(crate) fn object_list(&self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let doc = self.doc(a)?;
        let entries = doc.editable_objects(page).map_err(failed)?;
        let mut objects = Vec::with_capacity(entries.len());
        for entry in entries {
            let area = crate::comments::rect_to_view(&doc.info.pages[page], entry.rect.map(|v| v as f32));
            let mut row = json!({"index":entry.target.index.saturating_add(1),"kind":entry.target.kind.as_str(),"rect":area.map(|v|hundredth(v as f64)),"type":entry.content_type});
            if doc.allows_copying() {
                row["text"] = json!(entry.text)
            }
            objects.push(row)
        }
        let mut result = json!({"generation":doc.edit_generation(),"page":page+1,"count":objects.len()});
        result["objects"] = Value::Array(objects);
        Ok(result)
    }
    fn object_targets(&self, a: &Args, page: usize) -> Result<Vec<ObjectTarget>> {
        let doc = self.doc(a)?;
        if let Some(raw) = a.get("generation") {
            let stamp = raw.as_u64().ok_or_else(|| bad("generation must be a non-negative integer from object_list"))?;
            if stamp != doc.edit_generation() {
                return Err(failed("the document changed; call object_list again"));
            }
        }
        if a.opt_bool("all")? == Some(true) {
            if a.get("objects").is_some() {
                return Err(bad("give objects or all, not both"));
            }
            let items = doc.editable_objects(page).map_err(failed)?;
            if !(1..=MAX_MOVE_OBJECTS).contains(&items.len()) {
                return Err(failed(format!("page {} has {} objects; select 1–1000", page + 1, items.len())));
            }
            return Ok(items.into_iter().map(|item| item.target).collect());
        }
        let refs = a.0["objects"]
            .as_array()
            .filter(|list| (1..=MAX_MOVE_OBJECTS).contains(&list.len()))
            .ok_or_else(|| bad("objects must contain 1–1000 references from object_list (or pass all: true)"))?;
        refs.iter().map(object_ref).collect()
    }
    pub(crate) fn object_move(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let objects = self.object_targets(a, page)?;
        let pair = a
            .nums::<2>("offset")
            .ok()
            .flatten()
            .filter(|p| p.iter().all(|n| n.abs() <= 1e9))
            .ok_or_else(|| bad("offset must contain two finite numbers [dx, dy] in displayed points"))?;
        let offset = self.doc(a)?.object_move_offset(page, pair).map_err(failed)?;
        let moved = json!(objects.len());
        let mut out = self.apply(a, Edit::MoveObjects { objects, offset, page })?;
        out["moved"] = moved;
        Ok(out)
    }
    pub(crate) fn object_copy(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let doc = self.doc(a)?;
        let cut = a.opt_bool("cut")? == Some(true);
        if cut && !doc.allows_modification() {
            return Err(failed(baya_pdf_engine::EditError::NotPermitted("changes")));
        }
        let ids = self.object_targets(a, page)?;
        let copied = doc.copy_objects(page, &ids).map_err(failed)?;
        let mut response = if cut { self.apply(a, Edit::delete_objects(page, ids).ok_or_else(|| failed("nothing to cut"))?)? } else { json!({}) };
        response["text"] = json!(copied.text());
        response["copied"] = json!(copied.objects().len());
        self.objects_clipboard = Some(baya_pdf_engine::ObjectClipboard::new(copied));
        Ok(response)
    }
    pub(crate) fn object_paste(&mut self, a: &Args) -> Result<Value> {
        let id = self.doc(a)?.id;
        let page = self.page(a)?;
        let clipboard = self.objects_clipboard.as_mut().ok_or_else(|| failed("copy objects first (object_copy)"))?;
        let total = clipboard.clip().objects().len();
        let doc = self.session.get(id).ok_or_else(|| failed("the document is no longer open"))?;
        let edit = clipboard.paste(doc, page).map_err(failed)?;
        let mut out = self.apply(a, edit)?;
        out["pasted"] = json!(total);
        Ok(out)
    }
}
fn object_ref(entry: &Value) -> Result<ObjectTarget> {
    let obj = entry.as_object().ok_or_else(|| bad("each object must contain kind and index"))?;
    if obj.keys().any(|s| !matches!(s.as_str(), "kind" | "index")) {
        return Err(bad("an object reference accepts only kind and index"));
    }
    let kind = match entry["kind"].as_str() {
        Some("text") => ObjectKind::Text,
        Some("image") => ObjectKind::Image,
        Some("added") => ObjectKind::Added,
        _ => return Err(bad("object kind must be added, text or image (see object_list)")),
    };
    let index = entry["index"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(|| bad("object index must be a positive integer from object_list"))?;
    Ok(ObjectTarget { index, kind })
}
