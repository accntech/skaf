//! Display-space annotation commands for Baya PDF. Convert geometry once at the boundary.
use std::collections::HashMap;

use baya_pdf_engine::{
    BorderShape, Edit, LineEnding, Markup, NewAnnotation, NoteIcon, ReviewState, Rgb, Shape, StampGroup, StampKind, Style, SummarySort,
};
use baya_pdf_render::{Annotation, PageInfo};
use serde_json::{Value, json};

use crate::{Args, Automation, Content, DEFAULT_DPI, MAX_DPI, Result, ToolError, encode_png, failed};

/// Author used when a tool call names none.
pub(crate) const DEFAULT_AUTHOR: &str = "User";
/// The largest side of a stamp's box, in points: the largest page PDF allows (ISO 32000-2 Annex C).
const MAX_STAMP_SIDE: f64 = 14_400.0;

use crate::printing::bad;
use std::collections::HashSet;
type Key = (usize, usize);
type Point = [f64; 2];
pub(crate) fn parse_color(s: &str) -> Result<Rgb> {
    const PALETTE: [(&str, u32); 11] = [
        ("black", 0),
        ("white", 0xffffff),
        ("grey", 0x808080),
        ("gray", 0x808080),
        ("yellow", 0xffef00),
        ("orange", 0xff8a00),
        ("red", 0xe32222),
        ("pink", 0xff5fa2),
        ("purple", 0x8a3fd1),
        ("green", 0x2e9e5c),
        ("blue", 0x0078d6),
    ];
    let rgb = PALETTE
        .iter()
        .find_map(|(name, value)| name.eq_ignore_ascii_case(s).then_some(*value))
        .or_else(|| {
            let code = s.strip_prefix('#').unwrap_or(s);
            (code.len() == 6 && code.as_bytes().iter().all(u8::is_ascii_hexdigit)).then(|| u32::from_str_radix(code, 16).ok()).flatten()
        })
        .ok_or_else(|| bad(format!("{s:?} is not a colour (use #RRGGBB or a name)")))?;
    let [_, r, g, b] = rgb.to_be_bytes();
    Ok([r, g, b].map(|n| f64::from(n) / 255.))
}
fn hex(rgb: [f32; 3]) -> String {
    let [r, g, b] = rgb.map(|x| (x * 255.).round() as u8);
    format!("#{r:02X}{g:02X}{b:02X}")
}
fn point(p: &PageInfo, [x, y]: Point) -> Point {
    p.view_to_user_f64(x, y)
}
fn rounded(x: f32) -> f32 {
    (100. * x).round() / 100.
}
pub(crate) fn rect_to_view(page: &PageInfo, [l, b, r, t]: [f32; 4]) -> [f32; 4] {
    let [x, y] = page.user_to_view(l, b);
    let [u, v] = page.user_to_view(r, t);
    [x.min(u), y.min(v), u.max(x), v.max(y)].map(rounded)
}
pub(crate) fn rect_to_user(page: &PageInfo, [x, y, u, v]: [f64; 4]) -> [f64; 4] {
    let [l, t] = page.view_to_user_f64(x, y);
    let [r, b] = page.view_to_user_f64(u, v);
    [l.min(r), b.min(t), r.max(l), t.max(b)]
}
fn numbers<const N: usize>(raw: &Value) -> Option<[f64; N]> {
    let cells = raw.as_array().filter(|a| a.len() == N)?;
    let mut output = [0.; N];
    for (out, item) in output.iter_mut().zip(cells) {
        *out = item.as_f64().filter(|n| n.is_finite())?
    }
    Some(output)
}
impl Args<'_> {
    pub(crate) fn nums<const N: usize>(&self, key: &str) -> Result<Option<[f64; N]>> {
        self.get(key).map(|v| numbers(v).ok_or_else(|| Self::wrong(key, &format!("an array of {N} numbers")))).transpose()
    }
    fn need<const N: usize>(&self, key: &str, who: &str) -> Result<[f64; N]> {
        self.nums(key)?.ok_or_else(|| bad(format!("{who} needs \x60{key}\x60")))
    }
    fn color(&self, key: &str) -> Result<Option<Rgb>> {
        match self.opt_str(key)? {
            None => Ok(None),
            Some(s) => parse_color(s).map(Some),
        }
    }
    pub(crate) fn author(&self) -> Result<String> {
        Ok(self.opt_str("author")?.filter(|s| !s.trim().is_empty()).unwrap_or(DEFAULT_AUTHOR).into())
    }
    fn opacity(&self) -> Result<Option<f64>> {
        let n = self.opt_num("opacity")?;
        if let Some(v) = n.filter(|v| !(0.0..=1.).contains(v)) {
            return Err(bad(format!("opacity must be between 0 and 1, got {v}")));
        }
        Ok(n)
    }
    fn border(&self) -> Result<Option<BorderShape>> {
        let Some(name) = self.opt_str("border_shape")? else { return Ok(None) };
        BorderShape::parse(name).map(Some).ok_or_else(|| bad(format!("unknown border_shape {name:?}: rectangle, oval or circle")))
    }
    fn endings(&self, kind: &str) -> Result<[LineEnding; 2]> {
        use LineEnding::{None as Blank, OpenArrow};
        let Some(v) = self.get("endings") else { return Ok([Blank, if matches!(kind, "arrow" | "callout") { OpenArrow } else { Blank }]) };
        let list = v.as_array().ok_or_else(|| bad("endings must be an array of line-ending names"))?;
        let parse = |x: &Value| -> Result<LineEnding> {
            let s = x.as_str().ok_or_else(|| bad("endings must be line-ending names"))?;
            LineEnding::parse(s).ok_or_else(|| {
                bad(format!(
                    "unknown line ending {s:?} (None, Square, Circle, Diamond, OpenArrow, ClosedArrow, Butt, ROpenArrow, RClosedArrow, Slash)"
                ))
            })
        };
        match (kind, list.as_slice()) {
            ("callout", [tip]) => Ok([Blank, parse(tip)?]),
            ("line" | "arrow" | "polyline", [x, y]) => Ok([parse(x)?, parse(y)?]),
            (_, []) | (_, [_, _, _, ..]) => Err(bad("endings takes one name for a callout, or two for a line or polyline")),
            ("callout", _) => Err(bad("a callout needs one ending")),
            ("line" | "arrow" | "polyline", _) => Err(bad("a line or polyline needs two endings, the start and the end")),
            _ => Err(bad("endings apply to a line, arrow, polyline or callout")),
        }
    }
}
fn points(page: &PageInfo, data: &Value, snap: bool) -> Option<Vec<Point>> {
    let raw = data.as_array()?;
    let mut coords = Vec::with_capacity(raw.len());
    let mut last = None;
    for item in raw {
        let mut p = numbers(item)?;
        if snap && let Some(prev) = last {
            p = baya_pdf_engine::measure::snap::ortho(prev, p)
        }
        coords.push(point(page, p));
        last = Some(p);
    }
    Some(coords)
}
fn visible(c: &&Annotation) -> bool {
    c.subtype != "Popup"
}
fn key(c: &Annotation) -> Key {
    (c.page, c.index)
}
fn absent(p: usize, i: usize) -> ToolError {
    failed(format!("there is no comment {} on page {} (see comment_list)", i + 1, p + 1))
}
fn ordinal(i: i64) -> Result<usize> {
    usize::try_from(i).ok().and_then(|i| i.checked_sub(1)).ok_or_else(|| bad("page and index start at 1"))
}
impl Automation {
    fn target(&self, a: &Args) -> Result<&Annotation> {
        let mut items = self.doc(a)?.info.annotations.iter().filter(visible);
        if let Some(id) = a.opt_str("id")? {
            let mut found = items.filter(|x| x.name.as_deref() == Some(id));
            return match (found.next(), found.next()) {
                (None, _) => Err(failed(format!("no comment with id {id:?} (see comment_list)"))),
                (Some(c), None) => Ok(c),
                _ => Err(failed(format!("several comments have the id {id:?}: pass page and index instead (see comment_list)"))),
            };
        }
        let (Some(p), Some(i)) = (a.opt_int("page")?, a.opt_int("index")?) else { return Err(bad("pass the comment's id, or page and index")) };
        let at = (ordinal(p)?, ordinal(i)?);
        items.find(|x| key(x) == at).ok_or_else(|| absent(at.0, at.1))
    }
    pub(crate) fn comment_image_preview(&self, a: &Args) -> Result<Vec<Content>> {
        let dpi = a.opt_num("dpi")?.unwrap_or(DEFAULT_DPI);
        if !(1.0..=MAX_DPI).contains(&dpi) {
            return Err(bad(format!("dpi must be between 1 and {MAX_DPI}")));
        }
        let doc = self.doc(a)?;
        let layer = a.opt_str("layer")?.unwrap_or("background");
        match layer {
            "image" => doc.check_copying().map_err(failed)?,
            "background" => (),
            _ => return Err(bad("layer must be background or image")),
        }
        let c = self.target(a)?;
        let page = doc.info.pages.get(c.page).ok_or_else(|| failed("no such page"))?;
        let preview = doc.image_signature_preview(c.page, c.index).map_err(failed)?.ok_or_else(|| failed("choose an image signature or initials"))?;
        let data = if layer == "background" {
            let raster = preview.render_background((dpi / 72.) as f32).map_err(failed)?;
            Content::Png { width: raster.width, height: raster.height, data: encode_png(raster.width, raster.height, &raster.rgba)? }
        } else {
            let [x, y] = preview.image.size();
            Content::Png { width: x as u32, height: y as u32, data: preview.image.bytes().to_vec() }
        };
        let angle = (i64::from(page.rotation) - preview.turn.rem_euclid(360)).rem_euclid(360);
        let header = json!({"layer":layer,"dpi":dpi,"opacity":preview.opacity,"rotation":page.rotation,"image_rotation":angle,"page":c.page+1,"index":c.index+1,"rect":rect_to_view(page,c.rect)});
        Ok(vec![Content::Json(header), data])
    }
    pub(crate) fn comment_list(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let only = a.opt_int("page")?.map(ordinal).transpose()?;
        let entries = &doc.info.annotations;
        let review = baya_pdf_render::ReviewStates::new(entries);
        let roots = baya_pdf_render::thread_tops(entries);
        let mut children: HashMap<Key, Vec<&Annotation>> = HashMap::new();
        let mut groups: HashMap<Key, Vec<Value>> = HashMap::new();
        for (item, leader) in entries.iter().zip(baya_pdf_render::group_primaries(entries)) {
            if item.subtype == "Popup" {
                continue;
            }
            if let Some(i) = leader {
                groups.entry(key(&entries[i])).or_default().push(brief(item));
            } else if item.state.is_none()
                && !item.is_group_member()
                && let Some(&id) = roots.get(&key(item))
            {
                children.entry(id).or_default().push(item)
            }
        }
        let mut view = |c: &Annotation| {
            let page = doc.info.pages.get(c.page);
            let rect = |bounds| crate::view_rect(&doc.info, c.page, bounds);
            let mut data = brief(c);
            data["color"] = json!(c.color.map(hex));
            data["rect"] = json!(rect(c.shown_rect(page.map_or(0, |p| p.rotation))));
            data["group"] = Value::Array(groups.remove(&key(c)).unwrap_or_default());
            data["popup"] = c.popup.map_or(Value::Null, |w| json!({"open":w.open,"rect":rect(w.rect)}));
            data["status"] = json!(review.latest_status(c));
            data["statuses"] = review.statuses(c).iter().map(|(name, state)| json!({"status":state,"author":name})).collect();
            let marked = review.marked(c);
            data["marked"] = json!(!marked.is_empty());
            data["marked_by"] = json!(marked);
            data["contents"] = json!(c.contents);
            data["author"] = json!(c.author);
            data["intent"] = json!(c.intent);
            data["modified"] = json!(c.modified);
            if (!c.is_reply() || c.subtype == "FreeText")
                && let Some(props) = doc.comment_props(c.page, c.index)
            {
                if c.subtype == "FreeText"
                    && let Some(shape) = props.border_shape.filter(|s| *s != BorderShape::Rectangle)
                {
                    data["border_shape"] = json!(shape.name().to_ascii_lowercase())
                }
                if !c.is_reply() {
                    data["opacity"] = json!(props.opacity);
                    if let Some(v) = props.text_opacity {
                        data["text_opacity"] = json!(v)
                    }
                    if let Some(v) = props.fill_opacity {
                        data["fill_opacity"] = json!(v)
                    }
                }
            }
            if let Some(r) = c.text_box {
                data["text_box"] = json!(rect(r))
            }
            if !c.points.is_empty() {
                data["points"] = c.points.iter().map(|q| json!(page.map_or([q[0], q[1]], |p| p.user_to_view(q[0], q[1])).map(rounded))).collect()
            }
            data
        };
        let mut result = vec![];
        for root in entries.iter().filter(visible).filter(|c| c.is_comment() && only.is_none_or(|i| c.page == i)) {
            let mut entry = view(root);
            entry["locked"] = json!(root.locked);
            entry["replies"] = children.remove(&key(root)).unwrap_or_default().into_iter().map(&mut view).collect();
            result.push(entry)
        }
        let mut reply = json!({"count":result.len()});
        reply["comments"] = Value::Array(result);
        Ok(reply)
    }
    fn text_area(&mut self, a: &Args, page: usize, info: &PageInfo) -> Result<Option<Vec<[f64; 8]>>> {
        let mut boxes = vec![];
        if let Some(needle) = a.opt_str("find")? {
            let id = self.doc(a)?.id;
            let text = self.page_texts(id, &[page])?.pop().ok_or_else(|| failed("no text page"))?;
            let all = a.opt_bool("all")?.unwrap_or_default();
            let hits = text.find(needle);
            if hits.is_empty() {
                return Err(failed(format!("{needle:?} was not found on page {}", page + 1)));
            }
            for hit in hits {
                boxes.extend(text.line_rects(hit).into_iter().map(|r| info.view_rect_to_quad(r)));
                if !all {
                    break;
                }
            }
        } else if let Some(raw) = a.get("quads") {
            let err = || bad("quads must be arrays of 8 numbers");
            for item in raw.as_array().ok_or_else(err)? {
                let mut q = numbers::<8>(item).ok_or_else(err)?;
                for xy in q.as_chunks_mut::<2>().0 {
                    *xy = point(info, *xy);
                }
                boxes.push(q)
            }
        } else {
            return Ok(None);
        }
        Ok(Some(boxes))
    }

    fn shape(&mut self, a: &Args, page: usize, kind: &str, info: &PageInfo, author: &str) -> Result<Shape> {
        use baya_pdf_engine::AttachIcon;
        let [start, end] = a.endings(kind)?;
        let orthogonal = a.opt_bool("ortho")?.unwrap_or(false);
        if orthogonal && !matches!(kind, "line" | "arrow" | "polyline" | "polygon" | "cloud") {
            return Err(bad("ortho applies to a line, arrow, polygon, cloud or polyline"));
        }
        let box_for = |label| a.need("rect", label).map(|r| rect_to_user(info, r));
        let at = |label| a.need("at", label).map(|p| point(info, p));
        Ok(match kind {
            "highlight" | "squiggly" | "strikeout" | "replace" | "underline" => {
                let quads =
                    self.text_area(a, page, info)?.ok_or_else(|| bad(format!("{kind} needs \x60find\x60 (text to mark) or \x60quads\x60")))?;
                let kind = match kind {
                    "highlight" => Markup::Highlight,
                    "squiggly" => Markup::Squiggly,
                    "underline" => Markup::Underline,
                    _ => Markup::StrikeOut,
                };
                Shape::TextMarkup { quads, kind }
            }
            "line" | "arrow" => {
                let from = a.need("from", "a line")?;
                let mut to = a.need("to", "a line")?;
                if orthogonal {
                    to = baya_pdf_engine::measure::snap::ortho(from, to)
                }
                Shape::Line { end, start, to: point(info, to), from: point(info, from) }
            }
            "polygon" | "polyline" | "cloud" => {
                let vertices = a
                    .get("points")
                    .and_then(|v| points(info, v, orthogonal))
                    .ok_or_else(|| bad(format!("{kind} needs \x60points\x60: an array of [x, y] points")))?;
                if kind == "polyline" { Shape::PolyLine { vertices, end, start } } else { Shape::Polygon { cloud: kind == "cloud", vertices } }
            }
            "rectangle" => Shape::Rectangle { rect: box_for("a rectangle")? },
            "oval" => Shape::Oval { rect: box_for("an oval")? },
            "textbox" => Shape::TextBox { font_size: a.opt_num("font_size")?.unwrap_or(12.), rect: box_for("a text box")? },
            "note" => {
                let icon = match a.opt_str("icon")? {
                    None => NoteIcon::Comment,
                    Some(s) => NoteIcon::from_name(s).ok_or_else(|| bad(format!("unknown icon {s:?}")))?,
                };
                Shape::Note { icon, at: at("a note")? }
            }
            "attachment" => {
                let icon = match a.opt_str("icon")? {
                    None => AttachIcon::PushPin,
                    Some(s) => AttachIcon::from_name(s).ok_or_else(|| bad(format!("unknown icon {s:?} (PushPin, Paperclip, Graph, Tag)")))?,
                };
                let at = at("an attachment (its icon's top-left)")?;
                let file = self.resolve(a.str("path")?, false)?;
                Shape::Attachment {
                    icon,
                    at,
                    file: file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    data: crate::read_input(&file)?,
                }
            }
            "ink" | "freehand_highlight" => {
                let raw = a.get("strokes").ok_or_else(|| bad("ink needs \x60strokes\x60"))?;
                let strokes = raw
                    .as_array()
                    .and_then(|v| v.iter().map(|s| points(info, s, false)).collect::<Option<Vec<_>>>())
                    .ok_or_else(|| bad("strokes must be an array of arrays of [x, y] points"))?;
                if kind == "ink" { Shape::Ink { strokes } } else { Shape::FreehandHighlight { strokes } }
            }
            "callout" => {
                let rect = box_for("a callout (its text box)")?;
                let tip = point(info, a.need("to", "a callout (the point it points at)")?);
                let knee = a.nums("knee")?.map_or_else(|| baya_pdf_engine::callout_knee(rect, tip), |k| point(info, k));
                Shape::Callout { point: tip, rect, knee, ending: end, font_size: a.opt_num("font_size")?.unwrap_or(10.) }
            }
            "stamp" => {
                let compact =
                    |s: &str| s.bytes().filter(|b| !matches!(b, b' ' | b'-' | b'_')).map(|b| b.to_ascii_lowercase() as char).collect::<String>();
                let label = compact(a.opt_str("stamp")?.unwrap_or("approved"));
                let dynamic = a.opt_bool("dynamic")?.unwrap_or_default();
                let stamp = StampKind::ALL
                    .into_iter()
                    .find(|item| dynamic == (item.group() == StampGroup::Dynamic) && compact(item.label()) == label)
                    .ok_or_else(|| bad(format!("unknown stamp {label:?} (see the tool description)")))?;
                let [x, y] = a.need::<2>("at", "a stamp (its centre)")?;
                let (w, h) = stamp.size();
                Shape::Stamp {
                    stamp,
                    by: dynamic.then(|| self.session.stamp_by_line(author)),
                    rect: rect_to_user(info, [x - w * 0.5, y - h * 0.5, x + w * 0.5, y + h * 0.5]),
                }
            }
            "caret" => {
                let [x, y] = a.need::<2>("at", "a caret (the insertion point on the baseline)")?;
                Shape::Caret { rect: rect_to_user(info, [x - 4., y, x + 4., y + 8.]) }
            }
            _ => return Err(bad(format!("unknown comment type {kind:?}"))),
        })
    }
    pub(crate) fn comment_add(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let info = self.doc(a)?.info.pages[page].clone();
        let kind = a.str("type")?;
        let author = a.author()?;
        let shape = self.shape(a, page, kind, &info, &author)?;
        let style = appearance(a, &shape)?;
        let contents = a.opt_str("contents")?.unwrap_or("").to_owned();
        if kind == "replace" {
            if contents.trim().is_empty() {
                return Err(bad("replace needs \x60contents\x60: the replacement text"));
            }
            let Shape::TextMarkup { quads, .. } = shape else { return Err(bad("replace marks text: give it text to replace")) };
            let caret = Style { color: style.color, ..Style::default_for(&Shape::Caret { rect: [0.; 4] }) };
            let mut result = self.apply(a, Edit::ReplaceText { strike: style, caret, page, text: contents, author, quads })?;
            result["comment"] = json!({"type":kind,"page":page+1});
            return Ok(result);
        }
        let lines = if let Shape::TextMarkup { quads, .. } = &shape { Some(quads.len()) } else { None };
        let known: HashSet<_> = self.doc(a)?.info.annotations.iter().filter(|c| c.page == page).map(|c| c.index).collect();
        let annotation = NewAnnotation { author, contents, page, style, shape };
        let mut out = self.apply(a, Edit::AddAnnotation(annotation))?;
        let entry = self.doc(a)?.info.annotations.iter().filter(visible).find(|c| c.page == page && !known.contains(&c.index));
        out["comment"] = json!({"index":entry.map(|c|c.index+1),"id":entry.and_then(|c|c.name.as_deref()),"page":page+1});
        if let Some(n) = lines {
            out["comment"]["lines"] = json!(n)
        }
        Ok(out)
    }
    pub(crate) fn fill_sign_date_format(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::dates::*;
        let pattern = a.opt_str("format")?;
        if let Some(s) = pattern {
            check_date_format(s).map_err(bad)?;
        }
        if let Some(lang) = a.opt_str("language")? {
            self.session.set_date_language((!lang.trim().eq_ignore_ascii_case("auto")).then_some(lang)).map_err(bad)?
        }
        if let Some(s) = pattern {
            self.session.set_date_format(s).map_err(bad)?
        }
        let date = self.session.today_text(None, None).map_err(failed)?;
        let mut out = json!({"today":date,"presets":DATE_FORMATS,"language":self.session.date_language().unwrap_or("auto"),"format":self.session.date_format(),"unwritable":unwritable(&date)});
        out["languages"] = DATE_LANGUAGES.iter().map(|choice| json!({"name":choice.name,"code":choice.code})).collect();
        Ok(out)
    }
    fn signature_image(&self, a: &Args, file: &str, scan: bool) -> Result<baya_pdf_engine::SignatureImage> {
        use baya_pdf_engine::{
            SignatureImage, SignaturePhoto,
            signature_scan::{DEFAULT_SENSITIVITY, SCAN_MAX_SIDE},
        };
        let sensitivity = a.opt_int("sensitivity")?.unwrap_or(i64::from(DEFAULT_SENSITIVITY));
        if !(0..=100).contains(&sensitivity) {
            return Err(bad(format!("sensitivity must be 0–100, got {sensitivity}")));
        }
        let path = self.resolve(file, false)?;
        let reader = std::fs::File::open(&path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
        if !scan {
            return SignatureImage::read(reader).map_err(|e| bad(e.to_string()));
        }
        let mut raw = SignaturePhoto::read(reader).map_err(|e| bad(e.to_string()))?;
        let frame = raw.auto_frame();
        raw.scan(frame, sensitivity as u8, SCAN_MAX_SIDE).map_err(|e| bad(e.to_string()))
    }
    pub(crate) fn fill_sign_add(&mut self, a: &Args) -> Result<Value> {
        use baya_pdf_engine::{FillMark, annot_text, dates};
        let page = self.page(a)?;
        let info = &self.doc(a)?.info.pages[page];
        let at = point(info, a.need("at", "Fill & Sign")?);
        let rotation = i64::from(info.rotation);
        let kind = a.str("type")?;
        let author = a.author()?;
        let scan = a.opt_bool("scan")?.unwrap_or(false);
        let file = a.opt_str("path")?;
        let has_sensitivity = a.get("sensitivity").is_some();
        if file.is_none() && (scan || has_sensitivity) {
            return Err(bad("scan and sensitivity need path, a photo of a signature on paper"));
        }
        if has_sensitivity && !scan {
            return Err(bad("sensitivity is only for scan: true"));
        }
        if !matches!(kind, "text" | "date") {
            for key in ["color", "font_size", "border", "border_shape"] {
                if a.get(key).is_some() {
                    return Err(bad(format!("{key} is only for type text or date")));
                }
            }
        }
        let border = a.opt_num("border")?.unwrap_or_default();
        let border_color = a.color("border_color")?;
        let border_shape = a.border()?.unwrap_or_default();
        if !(0.0..=12.).contains(&border) {
            return Err(bad("border must be 0–12 pt"));
        }
        if border == 0. {
            if border_color.is_some() {
                return Err(bad("border_color needs a border"));
            }
            if border_shape != BorderShape::Rectangle {
                return Err(bad("border_shape needs a border"));
            }
        }
        if let Some(path) = file {
            if !matches!(kind, "signature" | "initials") || a.get("text").is_some() {
                return Err(bad("path is only for an image signature or initials; pass either path or text"));
            }
            let image = self.signature_image(a, path, scan)?;
            let edit = image.edit(page, info, at, kind == "initials", &author).ok_or_else(|| bad("at must be finite"))?;
            return self.apply(a, edit);
        }
        let mut contents = String::new();
        let shape = match kind {
            "date" | "text" => {
                let font_size = a.opt_num("font_size")?.unwrap_or(10.);
                if !(4.0..=300.).contains(&font_size) {
                    return Err(bad("font_size must be 4–300 pt"));
                }
                contents = if kind == "text" {
                    a.str("text")?.into()
                } else {
                    let lang = a.opt_str("language")?;
                    if let Some(code) = lang.filter(|s| dates::date_language(s).is_none()) {
                        return Err(bad(format!("unknown date language {code:?} (see fill_sign_date_format)")));
                    }
                    self.session.today_text_for_pdf(a.opt_str("format")?, lang).map_err(bad)?
                };
                let minimum = if border_shape == BorderShape::Circle { 0. } else { 20. };
                let width = contents.lines().fold(minimum, |w: f64, row| w.max(8. + annot_text::text_width(row, font_size))).clamp(8., 600.);
                let count = annot_text::wrap(&contents, font_size, width - 4.).len().max(1);
                let height = 6. + count as f64 * font_size * 1.2;
                let [l, b, r, t] = baya_pdf_engine::text_box_at(rotation, at, width, height).ok_or_else(|| bad("at must be finite"))?;
                Shape::Typewriter { font_size, rect: [l - border, b - border, r + border, t + border] }
            }
            "signature" | "initials" => {
                let text = a.str("text")?;
                if let Some(c) = baya_pdf_engine::script_missing(text) {
                    return Err(bad(format!(
                        "the signature script font can't draw \"{}\" (U+{:04X}); type the {kind} in Latin, Cyrillic or Greek letters, or pass \x60path\x60 to a PNG or JPEG image of it instead of \x60text\x60",
                        c.escape_debug(),
                        u32::from(c)
                    )));
                }
                let height = if kind == "signature" { 32. } else { 24. };
                baya_pdf_engine::typed_signature_shape(at, text, height, rotation).ok_or_else(|| bad("text has nothing to draw"))?
            }
            _ => {
                let mark = match kind {
                    "dot" => FillMark::Dot,
                    "line" => FillMark::Line,
                    "cross" => FillMark::Cross,
                    "check" => FillMark::Check,
                    _ => return Err(bad(format!("unknown type {kind:?}"))),
                };
                Shape::Mark { mark, rect: mark.rect_at(at, rotation) }
            }
        };
        let mut style = Style::default_for(&shape);
        if matches!(shape, Shape::Typewriter { .. }) {
            style.width = border;
            style.border_color = border_color;
            style.border_shape = border_shape;
            style.color = a.color("color")?.unwrap_or(style.color)
        }
        self.apply(a, Edit::AddAnnotation(NewAnnotation { author, contents, style, shape, page }))
    }

    fn update(&mut self, a: &Args, build: impl FnOnce(usize, usize) -> Result<Edit>) -> Result<Value> {
        let (p, i) = key(self.target(a)?);
        self.apply(a, build(p, i)?)
    }
    pub(crate) fn comment_reply(&mut self, a: &Args) -> Result<Value> {
        self.update(a, |page, index| Ok(Edit::ReplyToAnnotation { author: a.author()?, text: a.str("text")?.into(), index, page }))
    }
    pub(crate) fn comment_set_status(&mut self, a: &Args) -> Result<Value> {
        self.update(a, |page, index| {
            let label = a.str("status")?;
            let state = ReviewState::from_name(label).ok_or_else(|| bad(format!("unknown status {label:?}")))?;
            Ok(Edit::SetAnnotationStatus { author: a.author()?, state, index, page })
        })
    }
    pub(crate) fn comment_mark(&mut self, a: &Args) -> Result<Value> {
        self.update(a, |page, index| Ok(Edit::MarkAnnotation { author: a.author()?, marked: a.opt_bool("marked")? != Some(false), index, page }))
    }
    pub(crate) fn comment_popup(&mut self, a: &Args) -> Result<Value> {
        let (page, index) = key(self.target(a)?);
        let p = self.doc(a)?.info.pages.get(page).ok_or_else(|| failed("no such page"))?;
        let rect = a.nums("rect")?.map(|r| rect_to_user(p, r));
        let open = a.opt_bool("open")?;
        if matches!((rect, open), (None, None)) {
            return Err(bad("nothing to change: pass open and/or rect"));
        }
        self.apply(a, Edit::SetAnnotationPopup { index, open, page, rect })
    }
    pub(crate) fn comment_lock(&mut self, a: &Args) -> Result<Value> {
        self.update(a, |page, index| Ok(Edit::LockAnnotation { locked: a.opt_bool("locked")? != Some(false), index, page }))
    }
    pub(crate) fn comments_hide(&mut self, a: &Args) -> Result<Value> {
        let hidden = a.opt_bool("hidden")? != Some(false);
        let document = self.doc(a)?.id;
        if self.session.set_hide_comments(document, hidden) {
            self.renderers.remove(&document);
        }
        Ok(json!({"hidden":hidden}))
    }
    pub(crate) fn comments_summarize(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let title = std::path::Path::new(&doc.name).file_stem().unwrap_or_default().to_string_lossy();
        let name = format!("Summary of comments on {title}.pdf");
        let order = if let Some(s) = a.opt_str("sort")? {
            SummarySort::parse(s).ok_or_else(|| bad(format!("unknown sort {s:?}")))?
        } else {
            SummarySort::Page
        };
        let result = self.session.summarize_comments(doc.id, order).map_err(failed)?;
        self.deliver(a, &name, result)
    }
    pub(crate) fn comment_edit(&mut self, a: &Args) -> Result<Value> {
        let item = self.target(a)?;
        let (page, index) = key(item);
        let info = self.doc(a)?.info.pages.get(page).ok_or_else(|| failed("no such page"))?.clone();
        let mut edits = vec![];
        if let Some(text) = a.opt_str("contents")? {
            edits.push(Edit::SetAnnotationContents { text: text.into(), index, page })
        }
        let width = a.opt_num("width")?;
        let opacity = a.opacity()?;
        let color = a.color("color")?;
        if !matches!((width, color, opacity), (None, None, None)) {
            edits.push(Edit::StyleAnnotation { width, opacity, color, index, page, endings: None })
        }
        for (name, none) in [("fill", "none"), ("border_color", "text")] {
            if let Some(input) = a.opt_str(name)? {
                let color = (!input.eq_ignore_ascii_case(none)).then(|| parse_color(input)).transpose()?;
                edits.push(if name == "fill" {
                    Edit::FillAnnotation { fill: color, index, page }
                } else {
                    Edit::BorderColorAnnotation { color, index, page }
                })
            }
        }
        if let Some(shape) = a.border()? {
            edits.push(Edit::BorderShapeAnnotation { shape, index, page })
        }
        let fill = a.opt_num("fill_opacity")?;
        let text = a.opt_num("text_opacity")?;
        if fill.or(text).is_some() {
            if [fill, text].into_iter().flatten().any(|x| !(0.0..=1.).contains(&x)) {
                return Err(bad("fill_opacity and text_opacity are 0–1"));
            }
            edits.push(Edit::PartOpacity { fill, text, index, page })
        }
        if let Some(size) = a.opt_num("font_size")? {
            if !(1.0..=400.).contains(&size) {
                return Err(bad("font_size must be 1–400 pt"));
            }
            edits.push(Edit::FontSizeAnnotation { size, index, page })
        }
        if let Some(bounds) = a.nums("rect")? {
            let rect = item.rect_for_shown(rect_to_user(&info, bounds), info.rotation);
            edits.push(Edit::ResizeAnnotation { rect, index, page })
        }
        if let Some(delta) = a.nums("move")? {
            let [x, y] = point(&info, delta);
            let [left, top] = point(&info, [0.; 2]);
            edits.push(Edit::MoveAnnotation { dx: x - left, dy: y - top, index, page })
        }
        if let Some(quads) = self.text_area(a, page, &info)? {
            edits.push(Edit::SetMarkupRange { quads, index, page })
        }
        if let Some(raw) = a.get("points") {
            let points =
                points(&info, raw, false).ok_or_else(|| bad("points must be an array of [x, y] points (a line's two ends, or every corner)"))?;
            edits.push(Edit::ReshapeAnnotation { points, index, page })
        }
        if edits.len() > 1 {
            return self.apply(a, Edit::Batch { edits, label: "Edit comment".into() });
        }
        let only=edits.pop().ok_or_else(||bad("nothing to change: pass contents, color, opacity, fill_opacity, text_opacity, width, fill, border_color, border_shape, font_size, rect, move, points, find or quads"))?;
        self.apply(a, only)
    }
    pub(crate) fn comment_delete(&mut self, a: &Args) -> Result<Value> {
        self.update(a, |page, index| Ok(Edit::DeleteAnnotation { index, page }))
    }
    pub(crate) fn comments_copy(&self, a: &Args) -> Result<Value> {
        let invalid = || bad("comments: [[page, index], …] (1-based, as comment_list reports)");
        let pairs = a.get("comments").and_then(Value::as_array).ok_or_else(invalid)?;
        let doc = self.doc(a)?;
        let existing: HashSet<_> = doc.info.annotations.iter().filter(visible).map(key).collect();
        let index = |v: &Value| v.as_u64().and_then(|x| x.checked_sub(1)).and_then(|x| usize::try_from(x).ok()).ok_or_else(invalid);
        let mut ids = Vec::with_capacity(pairs.len());
        for pair in pairs {
            let Some([p, i]) = pair.as_array().map(Vec::as_slice) else { return Err(invalid()) };
            let id = (index(p)?, index(i)?);
            if !existing.contains(&id) {
                return Err(absent(id.0, id.1));
            }
            ids.push(id)
        }
        let data = self.session.export_comments(doc.id, &ids).map_err(failed)?;
        Ok(json!({"comments":ids.len(),"xfdf":data}))
    }
    pub(crate) fn comments_paste(&mut self, a: &Args) -> Result<Value> {
        let raw = a.str("xfdf")?;
        if !baya_pdf_engine::is_xfdf_comments(raw) {
            return Err(bad("xfdf: the text comments_copy returned (XFDF with <annots>)"));
        }
        let page = self.page(a)?;
        let doc = self.doc(a)?;
        let offset = if let Some(center) = a.nums("at")? {
            let [l, b, r, t] = baya_pdf_engine::comments_bounds(raw).ok_or_else(|| bad("xfdf: no comment with a rect to place"))?;
            let [x, y] = point(&doc.info.pages[page], center);
            Some([x - l.midpoint(r), y - b.midpoint(t)])
        } else {
            None
        };
        let count = |d: &crate::Document| d.info.annotations.iter().filter(visible).count();
        let old = count(doc);
        let mut result = self.apply(a, Edit::PasteComments { page, offset, xfdf: raw.into() })?;
        result["comments"] = json!(count(self.doc(a)?).saturating_sub(old));
        Ok(result)
    }
    pub(crate) fn stamp_custom(&mut self, a: &Args) -> Result<Value> {
        let page = self.page(a)?;
        let info = &self.doc(a)?.info.pages[page];
        let rect = if let Some(r) = a.nums::<4>("rect")? {
            if a.get("at").is_some() {
                return Err(bad("pass at (a point) or rect (a box), not both"));
            }
            if [r[0] - r[2], r[1] - r[3]].iter().any(|d| !(1.0..=MAX_STAMP_SIDE).contains(&d.abs())) {
                return Err(bad(format!("rect must be [x0, y0, x1, y1] with each side at least 1 pt and at most {MAX_STAMP_SIDE} pt")));
            }
            rect_to_user(info, r)
        } else {
            let [x, y] = point(info, a.need("at", "a stamp (its centre, or pass rect)")?);
            [x, y, x, y]
        };
        let author = a.author()?;
        let line = a.opt_str("line")?.filter(|s| !s.trim().is_empty()).map(|s| self.session.stamp_line(s, &author));
        let path = self.resolve(a.str("path")?, false)?;
        let name = a.opt_str("name")?.map(String::from).unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        let file = baya_pdf_engine::MarkFile {
            page: ordinal(a.opt_int("file_page")?.unwrap_or(1))?,
            name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            bytes: crate::read_input(&path)?.into(),
        };
        self.apply(a, Edit::AddCustomStamp { file, name, page, author, line, rect })
    }
}
fn brief(c: &Annotation) -> Value {
    json!({"type":c.subtype,"index":c.index+1,"page":c.page+1,"id":c.name})
}
fn appearance(a: &Args, shape: &Shape) -> Result<Style> {
    let mut style = Style::default_for(shape);
    style.fill = a.color("fill")?;
    style.opacity = a.opacity()?.unwrap_or(style.opacity);
    style.color = a.color("color")?.unwrap_or(style.color);
    if let Some(w) = a.opt_num("width")? {
        style.width = w.max(0.)
    }
    let text = matches!(shape, Shape::TextBox { .. } | Shape::Typewriter { .. });
    if let Some(s) = a.border()? {
        if !text {
            return Err(bad("border_shape is for a text box or typewriter text"));
        }
        style.border_shape = s
    }
    let writes = text || matches!(shape, Shape::Callout { .. });
    if let Some(n) = a.opt_num("fill_opacity")? {
        if !writes && !matches!(shape, Shape::Polygon { .. } | Shape::Rectangle { .. } | Shape::Oval { .. }) {
            return Err(bad("fill_opacity applies to a rectangle, oval, polygon, cloud, text box, typewriter text or callout"));
        }
        style.fill_opacity = Some(n.clamp(0., 1.))
    }
    if let Some(n) = a.opt_num("text_opacity")? {
        if !writes {
            return Err(bad("text_opacity applies to a text box, typewriter text or callout"));
        }
        style.text_opacity = Some(n.clamp(0., 1.))
    }
    Ok(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_by_hex_and_name() {
        assert_eq!(parse_color("#FF0000").unwrap(), [1.0, 0.0, 0.0]);
        assert_eq!(parse_color("black").unwrap(), [0.0, 0.0, 0.0]);
        assert!(parse_color("#12").is_err() && parse_color("chartreuse").is_err());
        assert_eq!(hex([1.0, 0.5, 0.0]), "#FF8000");
    }
}
