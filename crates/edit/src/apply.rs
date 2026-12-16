use baya_pdf_fonts::shaped_text::{is_thai, thai_refusal, thai_width};

use super::marks::{
    Background, Context, HeaderFooter, HeaderFooterMark, MarkKind, MarkText, SETTINGS_KEY, Watermark, add_picture_resource, bates_start, expand,
    matrix_number, n, picture, read, rgb, shrink_matrix,
};
use super::place::{
    END, Isolation, add_page_resources, begin, check, check_on_top, content_list, contents, first_wrapper, free_font_name, insert_at, isolation,
    page_fonts, page_list, place, place_at, place_inside_wrapper, stream_tag, undrawable, wrapper_role,
};
use super::{Document, EditError, ObjRef, Object, added, backdrop, helvetica_width};

use MarkKind::{Background as Back, HeaderFooter as Header, Watermark as Water};
use baya_pdf_model::Page;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;
type Result<T> = std::result::Result<T, EditError>;
const BATES_KEY: &[u8] = b"PCBates";

/// The document's COS overlay is copy-on-write. Commit only after all page edits succeed.
fn transaction<T>(doc: &mut Document, change: impl FnOnce(&mut Document) -> Result<T>) -> Result<T> {
    let mut work = doc.clone();
    let report = change(&mut work)?;
    *doc = work;
    Ok(report)
}
fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}
fn header(doc: &Document, item: &Object) -> bool {
    stream_tag(doc, item).as_deref() == Some(Header.tag())
}
fn recorded(doc: &Document, item: &Object) -> Option<HeaderFooter> {
    if !header(doc, item) {
        return None;
    }
    read(doc, item, |raw| {
        let entry = raw.as_dict()?.get(SETTINGS_KEY)?;
        HeaderFooter::from_object(doc, entry)
    })
}
pub(crate) fn is_bates(doc: &Document, item: &Object) -> bool {
    read(doc, item, |v| Some(matches!(v.as_dict()?.get(BATES_KEY), Some(Object::Bool(true))))).unwrap_or_default()
}
#[derive(Clone, Copy)]
enum Kind {
    Other,
    Legacy,
    Skipped,
    Known(usize),
}
#[derive(Default)]
struct Inventory {
    streams: HashMap<ObjRef, Kind>,
    values: HashMap<ObjRef, Kind>,
    entries: Vec<HeaderFooterMark>,
    legacy: Vec<usize>,
    remaining: usize,
    partial: bool,
}
impl Inventory {
    fn load(doc: &Document) -> Self {
        let mut inventory = Self { remaining: 16 << 20, ..Default::default() };
        for (i, page) in page_list(doc).iter().enumerate() {
            let mut legacy = false;
            for item in content_list(doc, page) {
                match inventory.classify(doc, &item) {
                    Kind::Known(n) => {
                        let pages = &mut inventory.entries[n].pages;
                        if pages.last() != Some(&i) {
                            pages.push(i)
                        }
                    }
                    Kind::Legacy => legacy = true,
                    _ => (),
                }
            }
            if legacy {
                inventory.legacy.push(i)
            }
        }
        inventory
    }
    fn classify(&mut self, doc: &Document, item: &Object) -> Kind {
        if let Some(cached) = item.as_ref().and_then(|r| self.streams.get(&r)) {
            return *cached;
        }
        let kind = if header(doc, item) {
            read(doc, item, |stream| Some(self.intern(doc, stream.as_dict()?.get(SETTINGS_KEY)?))).unwrap_or(Kind::Legacy)
        } else {
            Kind::Other
        };
        if let Some(r) = item.as_ref() {
            self.streams.insert(r, kind);
        }
        kind
    }
    fn intern(&mut self, doc: &Document, raw: &Object) -> Kind {
        if let Some(cached) = raw.as_ref().and_then(|r| self.values.get(&r)) {
            return *cached;
        }
        let item = match HeaderFooter::from_object_within(doc, raw, &mut self.remaining) {
            None if self.remaining == 0 => {
                self.partial = true;
                Kind::Skipped
            }
            None => Kind::Legacy,
            Some(settings) => match self.entries.iter().position(|e| e.settings == settings) {
                Some(i) => Kind::Known(i),
                None if self.entries.len() == 256 => Kind::Skipped,
                None => {
                    let slot = self.entries.len();
                    self.entries.push(HeaderFooterMark { settings, pages: vec![] });
                    Kind::Known(slot)
                }
            },
        };
        if let Some(r) = raw.as_ref() {
            self.values.insert(r, item);
        }
        item
    }
}
pub fn header_footers(doc: &Document) -> Vec<HeaderFooterMark> {
    Inventory::load(doc).entries
}
pub fn unrecorded_header_footer_pages(doc: &Document) -> Vec<usize> {
    Inventory::load(doc).legacy
}
pub fn newest_header_footer(doc: &Document, page: usize) -> Option<Option<HeaderFooter>> {
    let pages = page_list(doc);
    for entry in content_list(doc, pages.get(page)?).into_iter().rev() {
        if header(doc, &entry) {
            return Some(recorded(doc, &entry));
        }
    }
    None
}
fn slot(doc: &Document, list: &[Object], old: &HeaderFooter) -> Option<usize> {
    let skip = first_wrapper(doc, list).map(|open| {
        let start = open + 1;
        let len = list[start..].iter().take_while(|o| header(doc, o)).count();
        start..start + len
    });
    (0..list.len()).rev().find(|i| !skip.as_ref().is_some_and(|r| r.contains(i)) && recorded(doc, &list[*i]).as_ref() == Some(old))
}
fn sync(doc: &Document, page: &mut Page) {
    let latest = doc.get(page.obj);
    if let Some(d) = latest.as_dict() {
        for k in [b"Resources".as_slice(), b"Contents"] {
            if let Some(v) = d.get(k) {
                page.dict.set(k.to_vec(), v.clone())
            } else if k == b"Contents" {
                page.dict.remove(k);
            }
        }
    }
}
fn set_contents(doc: &mut Document, page: &Page, list: Vec<Object>) -> Result<()> {
    doc.update_dict(page.obj, |d| d.set(b"Contents".to_vec(), Object::Array(list)))?;
    Ok(())
}
fn stamp_settings(doc: &mut Document, id: ObjRef, settings: &Object, bates: bool) -> Result<()> {
    doc.update_dict(id, |dict| {
        if bates {
            dict.set(BATES_KEY.to_vec(), Object::Bool(true))
        }
        dict.set(SETTINGS_KEY.to_vec(), settings.clone())
    })?;
    Ok(())
}
/// Render each of the six slots once. Keep the Bates and ordinary streams independent.
struct Typeset<'a> {
    spec: &'a HeaderFooter,
    font: &'a str,
    thai: &'a MarkText,
    context: &'a Context,
    page_size: (f64, f64),
    number: u32,
    total: usize,
    serial: u64,
}
impl Typeset<'_> {
    fn draw(&self, serial: bool, matrix: [f64; 6]) -> Option<Vec<u8>> {
        let spec = self.spec;
        let [top, bottom, left, right] = spec.margins;
        let (width, height) = self.page_size;
        let size = spec.font_size;
        let measure = |s: &str, pts: f64| spec.font.width(s, pts, false, false);
        let mut state = None;
        let mut bytes = vec![];
        let mut rules = vec![];
        for (slot, template) in spec.text.iter().enumerate() {
            if template.trim().is_empty() || bates_start(template).is_some() != serial {
                continue;
            }
            if bytes.is_empty() {
                bytes = begin(Header, "Header", matrix).into_bytes();
                let _ = writeln!(&mut bytes, "BT\n/{} {} Tf\n{}", self.font, n(size), rgb(spec.color));
            }
            let rendered = expand(template, self.number, self.total, self.serial, self.context);
            let pitch = size * 1.2;
            let first = if slot < 3 { height - top - size * 0.8 } else { bottom + rendered.lines().count().saturating_sub(1) as f64 * pitch };
            for (i, text) in rendered.lines().enumerate() {
                let extent = thai_width(text, size, measure);
                let x = match slot % 3 {
                    2 => width - right - extent,
                    1 => (width - extent) * 0.5,
                    _ => left,
                };
                let y = first - pitch * i as f64;
                self.thai.show(&mut bytes, text, x, y, size, self.font, |s| measure(s, size), &mut state);
                if spec.underline {
                    let _ = writeln!(&mut rules, "{} {} {} {} re f", n(x), n(y - 0.15 * size), n(extent), n((0.06 * size).max(0.4)));
                }
            }
        }
        if bytes.is_empty() {
            return None;
        }
        bytes.extend_from_slice(b"ET\n");
        if !rules.is_empty() {
            let _ = writeln!(&mut bytes, "{}", rgb(spec.color));
            bytes.append(&mut rules)
        }
        bytes.extend_from_slice(END.as_bytes());
        Some(bytes)
    }
}
#[derive(Clone, Copy)]
enum Mode<'a> {
    Append,
    Replace,
    Update(&'a HeaderFooter),
}
pub fn add_header_footer(doc: &mut Document, pages: &[usize], spec: &HeaderFooter, replace: bool, cx: &Context) -> Result<()> {
    headers(doc, pages, spec, cx, if replace { Mode::Replace } else { Mode::Append })
}
pub fn update_header_footer(doc: &mut Document, old: &HeaderFooter, pages: &[usize], spec: &HeaderFooter, cx: &Context) -> Result<()> {
    headers(doc, pages, spec, cx, Mode::Update(old))
}
fn headers(doc: &mut Document, pages: &[usize], spec: &HeaderFooter, cx: &Context, mode: Mode) -> Result<()> {
    let mut all = page_list(doc);
    let total = all.len();
    check(pages, total)?;
    for label in &spec.text {
        if let Some(msg) = thai_refusal(label) {
            return Err(invalid(msg));
        }
    }
    spec.check()?;
    let last = pages.len().saturating_sub(1) as u64;
    if last > u64::from(u32::MAX - spec.start_number) {
        return Err(invalid(format!(
            "the header start number {} leaves no room for {} pages (page numbers stop at {})",
            spec.start_number,
            pages.len(),
            u32::MAX
        )));
    }
    let bates = spec.text.iter().find_map(|s| bates_start(s));
    let first = bates.unwrap_or(1);
    if last > u64::MAX - first {
        return Err(invalid(format!("the Bates start number {first} leaves no room for {} pages (Bates numbers stop at {})", pages.len(), u64::MAX)));
    }
    let mut shrink = Vec::with_capacity(pages.len());
    for &id in pages {
        let page = &all[id];
        check_on_top(doc, page)?;
        shrink.push(if spec.shrink { Some(shrink_matrix(spec, page.display_size(doc), page.view_matrix(doc))?) } else { None })
    }
    let number = |i: usize| spec.start_number + i as u32;
    let serial = |i: usize| first + i as u64;
    let mut shaped = BTreeSet::new();
    for pattern in spec.text.iter().filter(|p| p.chars().any(is_thai)) {
        for i in 0..pages.len() {
            let expanded = expand(pattern, number(i), total, serial(i), cx);
            shaped.extend(expanded.lines().filter(|s| s.chars().any(is_thai)).map(String::from));
            if !pattern.contains("<<") {
                break;
            }
        }
    }
    let preferred = match spec.font {
        added::Family::Courier => "PCCour",
        added::Family::Helvetica => "PCHelv",
        added::Family::Times => "PCTimes",
    };
    let base = spec.font.base_font(false, false);
    let settings = spec.to_object();
    transaction(doc, |doc| {
        match mode {
            Mode::Replace => {
                strip(doc, pages, Header, Filter::All)?;
            }
            Mode::Update(old) => {
                remove_one(doc, old, pages)?;
            }
            Mode::Append => (),
        }
        let thai = MarkText::new(doc, &all, pages, shaped.iter().map(String::as_str))?;
        for (i, &id) in pages.iter().enumerate() {
            let page = &mut all[id];
            sync(doc, page);
            let fonts = page_fonts(doc, page);
            let font = free_font_name(doc, &fonts, preferred, base);
            let pos = match mode {
                Mode::Update(old) => slot(doc, &content_list(doc, page), old),
                _ => None,
            };
            if !fonts.contains(font.as_bytes()) {
                add_page_resources(doc, page, None, &[(font.as_bytes().to_vec(), base)])?;
                sync(doc, page)
            }
            thai.add_to(doc, page)?;
            let render = Typeset {
                font: &font,
                spec,
                context: cx,
                number: number(i),
                serial: serial(i),
                total,
                page_size: page.display_size(doc),
                thai: &thai,
            };
            let mut prior = None;
            for numbered in [false, true] {
                let Some(data) = render.draw(numbered, page.view_matrix(doc)) else { continue };
                let id = if let Some(above) = prior {
                    let insert = content_list(doc, page)
                        .iter()
                        .position(|obj| obj.as_ref() == Some(above))
                        .ok_or_else(|| invalid("header placement changed"))?;
                    insert_at(doc, page, insert + 1, Header, data)?
                } else if let Some(index) = pos {
                    place_at(doc, page, index, Header, data)?
                } else {
                    place(doc, page, Header, data, false)?
                };
                stamp_settings(doc, id, &settings, numbered)?;
                prior = Some(id)
            }
            if let Some(matrix) = shrink[i] {
                let command = format!("{} cm\n", matrix.map(matrix_number).join(" "));
                if let Some(wrapper) = place_inside_wrapper(doc, page, Header.tag(), command.into_bytes())? {
                    stamp_settings(doc, wrapper, &settings, bates.is_some())?
                }
            }
        }
        Ok(())
    })
}

fn start(page: &Page, doc: &Document, kind: MarkKind, label: &str, opacity: f64) -> Vec<u8> {
    let mut out = begin(kind, label, page.view_matrix(doc)).into_bytes();
    let _ = writeln!(&mut out, "/PCGS{} gs", (100. * opacity).round() as i64);
    out
}
pub fn add_watermark(doc: &mut Document, pages: &[usize], wm: &Watermark, replace: bool) -> Result<()> {
    let mut all = page_list(doc);
    check(pages, all.len())?;
    let text = wm.text.trim();
    if wm.source.is_none() {
        if text.is_empty() {
            return Err(invalid("type the watermark text first"));
        }
        if let Some(why) = thai_refusal(text) {
            return Err(invalid(why));
        }
    }
    if let Some(ch) = wm.first_undrawable() {
        return Err(undrawable(ch));
    }
    let [x, y] = wm.offset;
    if wm.font_size < 0. || ![wm.opacity, x, y, wm.rotation, wm.font_size].into_iter().all(f64::is_finite) {
        return Err(invalid("invalid watermark settings"));
    }
    if !wm.behind {
        for &i in pages {
            check_on_top(doc, &all[i])?
        }
    }
    let opacity = wm.opacity.clamp(0., 1.);
    let (sin, cos) = wm.rotation.to_radians().sin_cos();
    let rows = if wm.source.is_some() { vec![] } else { text.lines().collect::<Vec<_>>() };
    let extent = rows.iter().map(|s| thai_width(s, 1., helvetica_width)).fold(0.01, f64::max);
    transaction(doc, |doc| {
        if replace {
            strip(doc, pages, Water, Filter::All)?;
        }
        let thai = MarkText::new(doc, &all, pages, rows.iter().copied())?;
        for &i in pages {
            let page = &mut all[i];
            sync(doc, page);
            let (w, h) = page.display_size(doc);
            let mut out = start(page, doc, Water, "Watermark", opacity);
            if let Some(src) = &wm.source {
                add_page_resources(doc, page, Some(opacity), &[])?;
                add_picture_resource(doc, page, src)?;
                out.extend_from_slice(picture(src, (w, h), wm.scale, wm.rotation, wm.offset).as_bytes());
            } else {
                let size = if wm.font_size == 0. { (w.hypot(h) * 0.5 / extent).clamp(6., 300.) } else { wm.font_size };
                let name = free_font_name(doc, &page_fonts(doc, page), "PCHelv", "Helvetica");
                add_page_resources(doc, page, Some(opacity), &[(name.as_bytes().to_vec(), "Helvetica")])?;
                sync(doc, page);
                thai.add_to(doc, page)?;
                let transform = [cos, sin, -sin, cos, w * 0.5 + x, h * 0.5 + y].map(n).join(" ");
                let _ = writeln!(&mut out, "{transform} cm\nBT\n/{name} {} Tf\n{}", n(size), rgb(wm.color));
                let mut state = None;
                let middle = rows.len().saturating_sub(1) as f64 * 0.5;
                for (index, label) in rows.iter().enumerate() {
                    let dx = thai_width(label, size, helvetica_width) * -0.5;
                    let dy = (middle - index as f64) * (size * 1.15) - 0.35 * size;
                    thai.show(&mut out, label, dx, dy, size, &name, |s| helvetica_width(s, size), &mut state)
                }
                out.extend_from_slice(b"ET\n");
            }
            out.extend_from_slice(END.as_bytes());
            place(doc, page, Water, out, wm.behind)?;
        }
        Ok(())
    })
}
pub fn add_background(doc: &mut Document, pages: &[usize], bg: &Background, replace: bool) -> Result<()> {
    let mut all = page_list(doc);
    check(pages, all.len())?;
    let alpha = if !bg.opacity.is_finite() { 1. } else { bg.opacity.clamp(0., 1.) };
    transaction(doc, |doc| {
        if replace {
            strip(doc, pages, Back, Filter::All)?;
        }
        for &i in pages {
            let page = &mut all[i];
            sync(doc, page);
            if bg.replace_backdrop && backdrop::replace(doc, page)? {
                sync(doc, page)
            }
            let size = page.display_size(doc);
            let mut data = start(page, doc, Back, "Background", alpha);
            add_page_resources(doc, page, Some(alpha), &[])?;
            if let Some(src) = &bg.source {
                add_picture_resource(doc, page, src)?;
                data.extend_from_slice(picture(src, size, bg.scale, 0., [0., 0.]).as_bytes())
            } else {
                let _ = writeln!(&mut data, "{}\n0 0 {} {} re f", rgb(bg.color), n(size.0), n(size.1));
            }
            data.extend_from_slice(END.as_bytes());
            sync(doc, page);
            place(doc, page, Back, data, true)?;
        }
        Ok(())
    })
}

enum Filter<'a> {
    All,
    Numbered,
    Specific(&'a HeaderFooter, HashSet<usize>),
}
fn unmask(doc: &Document, items: &mut Vec<Object>) {
    let mut mate = vec![None; items.len()];
    if let Isolation::Clean { wrappers, .. } = isolation(doc, items) {
        for (open, close) in wrappers {
            mate[close] = Some(open)
        }
    } else {
        let mut stack = vec![];
        for (i, o) in items.iter().enumerate() {
            match wrapper_role(doc, o) {
                Some(true) => stack.push(i),
                Some(false) => mate[i] = stack.pop(),
                None => (),
            }
        }
    }
    let mut remove = vec![false; items.len()];
    for i in (0..items.len()).rev() {
        if remove[i] {
            continue;
        }
        let Some(open) = mate[i] else { break };
        remove[i] = true;
        remove[open] = true
    }
    let mut flags = remove.into_iter();
    items.retain(|_| !flags.next().unwrap_or_default())
}
fn strip(doc: &mut Document, pages: &[usize], kind: MarkKind, filter: Filter) -> Result<usize> {
    let all = page_list(doc);
    check(pages, all.len())?;
    let mut count = 0;
    let mut done = HashSet::new();
    for &i in pages {
        if !done.insert(i) {
            continue;
        }
        let page = &all[i];
        if kind == Back {
            backdrop::restore(doc, page)?;
        }
        let mut items = contents(doc, page)?;
        let exclude = match &filter {
            Filter::Specific(old, kept) if kept.contains(&i) => slot(doc, &items, old),
            _ => None,
        };
        let total = items.len();
        let mut index = 0;
        items.retain(|item| {
            let current = index;
            index += 1;
            if Some(current) == exclude || stream_tag(doc, item).as_deref() != Some(kind.tag()) {
                return true;
            }
            match &filter {
                Filter::All => false,
                Filter::Numbered => !is_bates(doc, item),
                Filter::Specific(old, _) => recorded(doc, item).as_ref() != Some(*old),
            }
        });
        if total > items.len() {
            count += total - items.len();
            unmask(doc, &mut items);
            set_contents(doc, page, items)?
        }
    }
    Ok(count)
}
pub fn remove_marks(doc: &mut Document, pages: &[usize], kind: MarkKind) -> Result<usize> {
    transaction(doc, |work| strip(work, pages, kind, Filter::All))
}
fn remove_one(doc: &mut Document, old: &HeaderFooter, keep: &[usize]) -> Result<usize> {
    let inventory = Inventory::load(doc);
    if inventory.partial {
        return Err(invalid(
            "this document records too much header and footer text to find every page one is on: replace the headers and footers on the pages instead",
        ));
    }
    let target =
        inventory.entries.iter().find(|m| m.settings == *old).ok_or_else(|| invalid("that header and footer is no longer in the document"))?;
    strip(doc, &target.pages, Header, Filter::Specific(old, keep.iter().copied().collect()))
}
pub fn remove_header_footer(doc: &mut Document, old: &HeaderFooter) -> Result<usize> {
    transaction(doc, |d| remove_one(d, old, &[]))
}
pub fn under_header_footer(doc: &mut Document, old: &HeaderFooter) -> Result<usize> {
    transaction(doc, |work| {
        for p in page_list(work) {
            let list = content_list(work, &p);
            if let Some(index) = slot(work, &list, old)
                && index + 1 < list.len()
            {
                let mut prefix = contents(work, &p)?;
                prefix.truncate(index + 1);
                set_contents(work, &p, prefix)?
            }
        }
        remove_one(work, old, &[])
    })
}
pub fn over_header_footer(doc: &mut Document, old: &HeaderFooter) -> Result<usize> {
    transaction(doc, |work| {
        let mut count = 0;
        for p in page_list(work) {
            let mut items = content_list(work, &p);
            let over = match slot(work, &items, old) {
                None => vec![],
                Some(i) => items.split_off(i + 1),
            };
            if !over.is_empty() {
                count += 1
            }
            work.update_dict(p.obj, |d| {
                d.remove(b"Annots");
                d.set(b"Contents".to_vec(), Object::Array(over))
            })?;
        }
        Ok(count)
    })
}
/// Index streams by owner once, then change only the ordinary siblings of removed Bates marks.
/// A shared sibling is copied once when another page still needs the original settings.
pub fn remove_bates(doc: &mut Document, pages: &[usize]) -> Result<usize> {
    let all = page_list(doc);
    check(pages, all.len())?;
    let requested: HashSet<_> = pages.iter().copied().collect();
    let mut active: HashMap<usize, Vec<HeaderFooter>> = HashMap::new();
    for &i in &requested {
        for item in content_list(doc, &all[i]) {
            if is_bates(doc, &item)
                && let Some(spec) = recorded(doc, &item)
            {
                let marks = active.entry(i).or_default();
                if !marks.contains(&spec) {
                    marks.push(spec)
                }
            }
        }
    }
    transaction(doc, |work| {
        let removed = strip(work, pages, Header, Filter::Numbered)?;
        if active.is_empty() {
            return Ok(removed);
        }
        let mut outside = HashSet::new();
        let mut touched = HashMap::new();
        let mut replacements = HashMap::new();
        for (i, p) in all.iter().enumerate() {
            let list = content_list(work, p);
            let mut needs = false;
            for object in &list {
                let Some(id) = object.as_ref() else { continue };
                let Some(set) = active.get(&i) else {
                    outside.insert(id);
                    continue;
                };
                let Some(mut spec) = recorded(work, object).filter(|s| set.contains(s)) else {
                    outside.insert(id);
                    continue;
                };
                needs = true;
                replacements.entry(id).or_insert_with(|| {
                    for s in &mut spec.text {
                        if bates_start(s).is_some() {
                            s.clear()
                        }
                    }
                    spec.shrink = false;
                    spec.to_object()
                });
            }
            if needs {
                touched.insert(i, list);
            }
        }
        let mut copy = HashMap::new();
        for (original, settings) in replacements {
            let target = if outside.contains(&original) {
                let fresh = work.add((*work.get(original)).clone());
                copy.insert(original, fresh);
                fresh
            } else {
                original
            };
            work.update_dict(target, |d| d.set(SETTINGS_KEY.to_vec(), settings))?;
        }
        for (i, mut list) in touched {
            let mut dirty = false;
            for item in &mut list {
                if let Some(id) = item.as_ref().and_then(|r| copy.get(&r))
                    && let Some(set) = active.get(&i)
                    && recorded(work, item).is_some_and(|s| set.contains(&s))
                {
                    *item = Object::Ref(*id);
                    dirty = true
                }
            }
            if dirty {
                set_contents(work, &all[i], list)?
            }
        }
        Ok(removed)
    })
}
pub fn marks_present(doc: &Document) -> Vec<MarkKind> {
    added::scan_markers(doc).marks
}
