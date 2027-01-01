use super::core::{limited_pdf_string, pretty_date, spend};
use super::model::{
    Annotation, AttachmentSource, DestView, Field, FieldKind, LayerOp, Link, LinkTarget, Popup, RemoteDestination, fill_group_text, link_replies,
    state_or_default,
};
use super::navigation::text_string;
use super::{Dictionary, DocInfo, HashMap, HashSet, Inspector, Object, ObjectId, OnceCell};

/// Negative cache of failed script-stream decompressions during one structure inspection.
/// Callers must supply stream addresses that stay stable for that inspection; these are
/// opaque identities, never dereferenced here. Do not reuse the cache across documents,
/// edits or inspections, where an address may identify a different stream.
/// FIFO eviction bounds it to 4096 identities and allows an evicted failure to be retried;
/// a cache hit does not refresh its position. This bounds retained failures; streams that
/// decode are remembered in [`LinkScripts`] instead.
#[derive(Default)]
pub(super) struct RejectedJavaScript {
    identities: HashSet<*const lopdf::Stream>,
    order: std::collections::VecDeque<*const lopdf::Stream>,
}

impl RejectedJavaScript {
    pub(super) const CAPACITY: usize = 4096;

    pub(super) fn contains(&self, key: *const lopdf::Stream) -> bool {
        self.identities.contains(&key)
    }
    pub(super) fn insert(&mut self, key: *const lopdf::Stream) {
        if self.identities.insert(key) {
            self.order.push_back(key);
            if self.order.len() > Self::CAPACITY
                && let Some(stale) = self.order.pop_front()
            {
                self.identities.remove(&stale);
            }
        }
    }
}
pub(super) struct LinkScripts {
    remaining: usize,
    rejected: RejectedJavaScript,
    /// Each stream's source once decoded, by its address (see [`RejectedJavaScript`]): many links
    /// can share one stream, whose decoding costs its encoded length however short the source
    /// (review on #7144). Every link keeping a source still spends its length from `remaining`,
    /// so what is kept here stays within the budget, plus at most one source.
    decoded: HashMap<*const lopdf::Stream, String>,
    /// Whether the warning that the budget ran out has been given.
    limit_reported: bool,
}

impl Default for LinkScripts {
    fn default() -> Self {
        Self { limit_reported: false, decoded: Default::default(), rejected: Default::default(), remaining: 4 * 1024 * 1024 }
    }
}
/// Most bytes of one link's script string or decompressed stream.
const MAX_LINK_SCRIPT: usize = 256 << 10;

/// At most this many `/State` entries of a set-layer-visibility action are read.
const MAX_LAYER_STATE: usize = 1024;

/// File specifications retained from a remote-Go-To action are deliberately small.
pub(super) const MAX_REMOTE_FILE_SPEC_BYTES: usize = 4096;

const MAX_REMOTE_DESTINATION_NAME_BYTES: usize = 1024;

/// Text and geometry `DocInfo::annotations` keeps, as counted by [`retained`]. Past it the rest
/// are not listed: real comments stay far below, many small ones sharing one long string do not.
pub(super) const MAX_ANNOTATION_BYTES: usize = 64 << 20;

/// Web-address text and `/QuadPoints` geometry the bookmark and link listings, and name,
/// description and embedded-file key text the attachment listing, keep together. Many bookmarks,
/// links or attachments can share one long string or array, which each would otherwise copy. Past
/// it, a bookmark or link to a web address lists as a URI action without its address (or a link
/// keeps a relative address unresolved against the document's base), a link is active over its
/// whole `/Rect`, an attachment is listed under its generic name without a description, and an
/// embedded file whose key does not fit is not listed.
pub(super) const MAX_LINK_ATTACHMENT_TEXT_BYTES: usize = 16 << 20;

/// `/NM` bytes, with a slot per entry, that the per-page annotation-name indexes for GoToE targets
/// hash in all. One `/Annots` array or one long name many pages share would otherwise be hashed
/// again for each page; past it a page is scanned for each name instead.
pub(super) const MAX_ANNOTATION_NAME_INDEX_BYTES: usize = 16 << 20;

/// A longer `/NM` is not indexed: it is scanned for. Real names are short identifiers.
const MAX_INDEXED_ANNOTATION_NAME_BYTES: usize = 1024;

impl LinkScripts {
    fn read(&mut self, o: &Object) -> Option<String> {
        if self.remaining == 0 {
            return None;
        }
        let value = match o {
            Object::String(b, _) if b.len() <= MAX_LINK_SCRIPT => craft_pdf::cos::PdfString::literal(b.to_owned()).to_text(),
            Object::Stream(s) => {
                let id = std::ptr::from_ref(s);
                if self.rejected.contains(id) {
                    return None;
                }
                if let Some(original) = self.decoded.get(&id) {
                    original.clone()
                } else {
                    #[cfg(test)]
                    JS_DECODE_COUNT.with(|v| v.set(v.get() + 1));
                    let Ok(b) = s.get_plain_content_with_limit(MAX_LINK_SCRIPT) else {
                        self.rejected.insert(id);
                        return None;
                    };
                    let result = craft_pdf::cos::PdfString::literal(b).to_text();
                    if self.decoded.len() < RejectedJavaScript::CAPACITY {
                        self.decoded.insert(id, result.clone());
                    }
                    result
                }
            }
            _ => return None,
        };
        let ok = value.len() <= self.remaining;
        self.remaining = self.remaining.saturating_sub(value.len());
        ok.then_some(value)
    }
}

fn drawn_color(parts: &[Object]) -> Option<[f32; 3]> {
    let rgb = match parts {
        [x] => [x.as_float().ok()?; 3],
        [r, g, b] => [r.as_float().ok()?, g.as_float().ok()?, b.as_float().ok()?],
        [c, m, y, k] if !parts.iter().any(|v| v.as_reference().is_ok()) => {
            let inv = |v: &Object| 1. - v.as_float().unwrap_or_default();
            let factor = inv(k);
            [c, m, y].map(|v| inv(v) * factor)
        }
        _ => return None,
    };
    if rgb.iter().any(|n| !n.is_finite() || n.abs() >= 1e7) {
        return None;
    }
    Some(rgb.map(|n| n.clamp(0., 1.)))
}
pub(super) fn retained(a: &Annotation) -> usize {
    let mut size =
        size_of::<Annotation>().saturating_add(a.subtype.len()).saturating_add(size_of_val(&a.points[..])).saturating_add(size_of_val(&a.quads[..]));
    for s in [&a.state, &a.intent, &a.author, &a.name, &a.in_reply_to, &a.contents, &a.modified_pdf, &a.modified].into_iter().flatten() {
        size = size.saturating_add(s.len());
    }
    size
}
fn draw_flags(o: &Object) -> u32 {
    if let Ok(i) = o.as_i64() {
        return i.try_into().unwrap_or_default();
    }
    o.as_float().ok().and_then(|v| u32::try_from(v as i64).ok()).unwrap_or_default()
}
fn bounds([x, y, u, v]: [f32; 4]) -> [f32; 4] {
    [x.min(u), y.min(v), x.max(u), y.max(v)]
}
fn rect4(o: &Object) -> [f32; 4] {
    let Ok(v) = o.as_array() else { return [0.; 4] };
    let Ok(c) = <&[Object; 4]>::try_from(v.as_slice()) else { return [0.; 4] };
    bounds(c.each_ref().map(|v| v.as_float().unwrap_or_default()))
}
type Location = (usize, usize);
#[derive(Default)]
struct Panel {
    slots: HashMap<ObjectId, Location>,
    ignored: HashSet<ObjectId>,
    scripts: LinkScripts,
    bytes: usize,
}
impl<'a> Inspector<'a> {
    fn is_fill_sign(&self, d: &'a Dictionary, kind: &str) -> bool {
        let marked = |key: &[u8]| matches!(self.item(d, key), Some(Object::Boolean(true)));
        marked(b"PCFillSign")
            || match kind {
                "Ink" => self.text(d, b"Subj").as_deref() == Some("Signature"),
                "FreeText" => self.name(d, b"IT").as_deref() == Some("FreeTextTypeWriter"),
                "Stamp" => self.name(d, b"Name").is_some_and(|n| {
                    matches!(n.as_str(), "PCTypedSignature" | "PCLine" | "PCDot" | "PCCross" | "PCCheck")
                        || (matches!(n.as_str(), "PCCustomInitials" | "PCCustomSignature") && marked(b"PCPictureImage"))
                }),
                _ => false,
            }
    }
    pub(super) fn annotations(&self, info: &mut DocInfo, budget: &mut usize) {
        let mut visited = HashSet::new();
        let mut panel = Panel { bytes: MAX_ANNOTATION_BYTES, ..Panel::default() };
        // Store one slice per distinct page array. Index forward references before reading any replies.
        let mut pages = Vec::new();
        for (page, &id) in self.page_ids.iter().enumerate() {
            let Ok(p) = self.doc.get_dictionary(id) else { continue };
            let Ok(list) = p.get(b"Annots") else { continue };
            if self.resolved_id(list).is_some_and(|id| !visited.insert(id)) {
                continue;
            }
            let Ok(items) = self.resolve(list).as_array() else { continue };
            for (index, obj) in items.iter().enumerate() {
                if let Some(key) = self.resolved_id(obj) {
                    panel.slots.entry(key).or_insert((page, index));
                }
            }
            pages.push((page, items));
        }
        for (page, items) in pages {
            for (index, obj) in items.iter().enumerate() {
                let at = (page, index);
                let id = self.resolved_id(obj);
                if id.is_some_and(|k| panel.slots.get(&k) != Some(&at)) {
                    continue;
                }
                let Some(d) = self.dict(obj) else { continue };
                match self.item(d, b"Type") {
                    None | Some(Object::Null | Object::Reference(_)) => {}
                    Some(Object::Name(n)) if n == b"Annot" => {}
                    _ => continue,
                }
                let Some(kind) = self.name(d, b"Subtype") else { continue };
                match kind.as_str() {
                    "Link" => {
                        self.append_link(info, at, d, budget, &mut panel);
                        continue;
                    }
                    "Widget" | "Popup" | "Screen" | "Movie" | "RichMedia" | "3D" | "PrinterMark" | "TrapNet" | "Watermark" => continue,
                    "FileAttachment" if d.has(b"FS") => {
                        if let Ok(file) = d.get(b"FS") {
                            info.attachments.push(
                                self.attachment(file, AttachmentSource::Annotation { page, index }, budget, |b| {
                                    self.budgeted_text(d, b"Contents", b)
                                }),
                            );
                        }
                    }
                    _ => {}
                }
                if panel.bytes == 0 {
                    continue;
                }
                let raw = [b"T".as_slice(), b"Contents", b"M", b"NM", b"State", b"DA"]
                    .into_iter()
                    .filter_map(|k| match self.item(d, k) {
                        Some(Object::String(b, _) | Object::Name(b)) => Some(b.len()),
                        _ => None,
                    })
                    .fold(0usize, usize::saturating_add);
                if raw > panel.bytes {
                    panel.bytes = 0;
                    continue;
                }
                let comment = self.comment(d, kind, at, id, &panel);
                let cost = raw.max(retained(&comment));
                if cost <= panel.bytes {
                    info.annotations.push(comment)
                }
                panel.bytes = panel.bytes.saturating_sub(cost);
            }
        }
        let items = &mut info.annotations;
        items.sort_by(|l, r| l.page.cmp(&r.page).then_with(|| r.rect[3].total_cmp(&l.rect[3])));
        link_replies(items);
        fill_group_text(items)
    }
    fn comment(&self, d: &'a Dictionary, subtype: String, (page, index): Location, id: Option<ObjectId>, panel: &Panel) -> Annotation {
        let rect = self.item(d, b"Rect").map_or([0.; 4], rect4);
        let flags = self.item(d, b"F");
        let modified_pdf = self.text(d, b"M");
        let parent = d.get(b"IRT").ok().and_then(|v| self.resolved_id(v)).and_then(|k| panel.slots.get(&k).copied());
        let is_text = subtype == "FreeText";
        let (points, text_box) = if is_text {
            self.callout(d, rect).map(|(p, b)| (p, Some(b))).unwrap_or_default()
        } else {
            let vertices = match subtype.as_str() {
                "Line" => self.list(d, b"L").filter(|v| v.len() / 2 == 2),
                "PolyLine" | "Polygon" => self.list(d, b"Vertices"),
                _ => None,
            };
            let coords = vertices.unwrap_or_default().as_chunks::<2>().0;
            let limit = panel.bytes / size_of::<[f32; 2]>();
            let points = coords.iter().take(limit + 1).map(|xy| xy.each_ref().map(|x| x.as_float().unwrap_or_default())).collect();
            (points, None)
        };
        let values =
            self.list(d, b"QuadPoints").unwrap_or_default().iter().take(panel.bytes / 4 + 8).map(|v| self.resolve(v).as_float().ok().map(f64::from));
        let quads = geom::quad_points::usable_quads(values).into_iter().map(|q| q.map(|x| x as f32)).collect();
        Annotation {
            index,
            page,
            rect,
            quads,
            points,
            text_box,
            parent,
            modified: modified_pdf.as_deref().map(pretty_date),
            modified_pdf,
            grouped: self.name(d, b"RT").as_deref() == Some("Group"),
            in_reply_to: self.child(d, b"IRT").and_then(|p| self.text(p, b"NM")),
            author: self.text(d, b"T"),
            name: self.text(d, b"NM"),
            intent: self.name(d, b"IT"),
            contents: self.text(d, b"Contents").map(|s| if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s }),
            state: state_or_default(self.text(d, b"State"), self.text(d, b"StateModel").as_deref()),
            locked: flags.and_then(|v| v.as_i64().ok()).is_some_and(|v| v & 128 != 0),
            no_rotate: flags.is_some_and(|v| draw_flags(v) & 16 != 0),
            popup: self.popup(d, id),
            color: self.comment_color(d, is_text),
            fill_sign: self.is_fill_sign(d, &subtype),
            subtype,
        }
    }
    fn comment_color(&self, d: &'a Dictionary, text: bool) -> Option<[f32; 3]> {
        if text && let Some(da) = self.text(d, b"DA") {
            let mut rgb = [0.; 3];
            for (i, s) in da.split_whitespace().enumerate() {
                if s == "rg" {
                    if i >= 3 {
                        return Some(rgb);
                    }
                    break;
                }
                rgb.rotate_left(1);
                rgb[2] = s.parse().unwrap_or_default();
            }
        }
        let c = self.list(d, b"C")?;
        if !text && let Some(rgb) = drawn_color(c) {
            return Some(rgb);
        }
        let triplet = <&[Object; 3]>::try_from(c).ok()?;
        Some(triplet.each_ref().map(|v| self.resolve(v).as_float().unwrap_or_default()))
    }
    fn coordinates<const N: usize>(&self, v: &'a [Object]) -> Option<[f32; N]> {
        if v.len() != N {
            return None;
        }
        let mut result = [0.; N];
        for (dest, value) in result.iter_mut().zip(v) {
            *dest = self.resolve(value).as_float().ok()?;
            if !dest.is_finite() {
                return None;
            }
        }
        Some(result)
    }
    fn popup(&self, d: &'a Dictionary, owner: Option<ObjectId>) -> Option<Popup> {
        let p = self.child(d, b"Popup")?;
        if self.name(p, b"Subtype")? != "Popup" {
            return None;
        }
        if let Ok(v) = p.get(b"Parent")
            && (owner.is_none() || self.resolved_id(v) != owner)
        {
            return None;
        }
        let rect = bounds(self.coordinates(self.list(p, b"Rect")?)?);
        Some(Popup { rect, open: matches!(self.item(p, b"Open"), Some(Object::Boolean(true))) })
    }
    fn callout(&self, d: &'a Dictionary, [x, y, u, v]: [f32; 4]) -> Option<(Vec<[f32; 2]>, [f32; 4])> {
        let [l, b, r, t] = self.coordinates(self.list(d, b"RD")?)?;
        if [l, b, r, t].into_iter().any(|n| n < 0.) || u - r - (x + l) < 1. || v - t - (y + b) < 1. {
            return None;
        }
        let path = self.list(d, b"CL")?;
        let points = match path.len() {
            4 => {
                let [a, b, _, _] = self.coordinates(path)?;
                vec![[a, b]]
            }
            6 => {
                let [a, b, c, e, _, _] = self.coordinates(path)?;
                vec![[a, b], [c, e]]
            }
            _ => return None,
        };
        Some((points, [x + l, y + b, u - r, v - t]))
    }

    fn append_link(&self, info: &mut DocInfo, (page, index): Location, d: &'a Dictionary, budget: &mut usize, panel: &mut Panel) {
        let action = self.child(d, b"A");
        let js = action.is_some_and(|a| matches!(self.item(a,b"S"),Some(Object::Name(n)) if n==b"JavaScript"));
        info.has_javascript |= js;
        let Some(rect) = self.item(d, b"Rect").map(rect4) else { return };
        let target = if let Ok(to) = d.get(b"Dest") {
            let Some((p, v)) = self.dest(to, 0) else { return };
            LinkTarget::Page(p, v)
        } else if js {
            let scripts = &mut panel.scripts;
            let source = action.and_then(|a| self.item(a, b"JS")).and_then(|v| scripts.read(v));
            if source.is_none() && scripts.remaining == 0 && !std::mem::replace(&mut scripts.limit_reported, true) {
                info.warnings.push(
                    "Link JavaScript sources reached the 4 MiB document inspection limit; remaining JavaScript actions are unavailable.".into(),
                );
            }
            source.map(LinkTarget::JavaScript).unwrap_or_else(|| LinkTarget::Other("JavaScript".into()))
        } else {
            let Some(mut target) = action.and_then(|a| self.action_target(a, budget)) else { return };
            if let LinkTarget::Uri(uri) = &mut target
                && let Some(s) = crate::resolve_uri(info.uri_base.as_deref(), uri)
                && let Some(rest) = budget.checked_sub(s.len().saturating_sub(uri.len()))
            {
                *uri = s;
                *budget = rest
            }
            target
        };
        let mut quads = Vec::new();
        if *budget >= size_of::<[f32; 8]>()
            && let Ok(v) = d.get(b"QuadPoints")
            && v.as_reference().map_or(true, |id| !panel.ignored.contains(&id))
            && let Ok(points) = self.resolve(v).as_array()
            && points.len() <= crate::MAX_LINK_QUADS * 8
        {
            #[cfg(test)]
            QUAD_ARRAYS_READ.with(|n| n.set(n.get() + 1));
            let numbers: Vec<_> = points.iter().map(|x| self.resolve(x).as_float().ok()).collect();
            let q = crate::link_quads(&numbers, rect);
            if let Some(rest) = budget.checked_sub(size_of_val(&q[..])) {
                *budget = rest;
                quads = q
            } else if let Ok(id) = v.as_reference() {
                panel.ignored.insert(id);
            }
        }
        info.links.push(Link { page, index, rect, target, quads });
    }
    pub(super) fn action_target(&self, a: &Dictionary, budget: &mut usize) -> Option<LinkTarget> {
        let key = self.name(a, b"S")?;
        let lossy = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
        let new_window = self.item(a, b"NewWindow").and_then(|v| v.as_bool().ok());
        let result = match key.as_str() {
            "GoTo" => {
                let (p, v) = self.dest(a.get(b"D").ok()?, 0)?;
                Some(LinkTarget::Page(p, v))
            }
            "URI" => spend(self.item(a, b"URI")?.as_str().ok()?, budget, lossy).map(LinkTarget::Uri),
            "SetOCGState" => {
                let mut current = None;
                let changes = self
                    .list(a, b"State")
                    .unwrap_or_default()
                    .iter()
                    .take(MAX_LAYER_STATE)
                    .filter_map(|v| {
                        match v {
                            Object::Name(n) => {
                                current = match n.as_slice() {
                                    b"ON" => Some(LayerOp::On),
                                    b"OFF" => Some(LayerOp::Off),
                                    b"Toggle" => Some(LayerOp::Toggle),
                                    _ => None,
                                }
                            }
                            Object::Reference(id) => return Some((current?, *id)),
                            _ => {}
                        }
                        None
                    })
                    .collect();
                let preserve_rb = !matches!(self.item(a, b"PreserveRB"), Some(Object::Boolean(false)));
                Some(LinkTarget::SetLayers { changes, preserve_rb })
            }
            "Launch" | "GoToR" => {
                let launch = key == "Launch";
                self.action_file(a, launch).and_then(|file| {
                    let destination = if launch { RemoteDestination::Default } else { self.remote_destination(a)? };
                    Some(LinkTarget::RemoteGoTo { file, destination, launch, new_window })
                })
            }
            "GoToE" => self
                .embedded_source(a, budget)
                .and_then(|source| Some(LinkTarget::EmbeddedGoTo { source, destination: self.remote_destination(a)?, new_window })),
            _ => Some(LinkTarget::Other(spend(key.as_bytes(), budget, lossy).unwrap_or_default())),
        };
        Some(result.unwrap_or(LinkTarget::Other(key)))
    }
    fn action_file(&self, a: &Dictionary, launch: bool) -> Option<String> {
        let url = |d: &Dictionary| self.name(d, b"FS").as_deref() == Some("URL");
        if url(a) || (launch && a.has(b"Win")) {
            return None;
        }
        let read = |s: &[u8]| limited_pdf_string(s, MAX_REMOTE_FILE_SPEC_BYTES);
        let mut path = match self.item(a, b"F")? {
            Object::String(b, _) => read(b)?,
            Object::Dictionary(d) if !url(d) => [b"UF".as_slice(), b"F"].iter().find_map(|k| read(self.item(d, k)?.as_str().ok()?))?,
            _ => return None,
        };
        if path.is_empty() {
            return None;
        }
        if launch {
            if !path.contains('/') {
                path = path.replace('\\', "/")
            }
            let name = path.rsplit('/').next()?.as_bytes();
            if name.len() <= 4 || !name[name.len() - 4..].eq_ignore_ascii_case(b".pdf") {
                return None;
            }
        }
        Some(path)
    }
    fn remote_destination(&self, a: &Dictionary) -> Option<RemoteDestination> {
        let Some(obj) = self.item(a, b"D") else { return Some(RemoteDestination::Default) };
        let max = MAX_REMOTE_DESTINATION_NAME_BYTES;
        let label = match obj {
            Object::Array(arr) => {
                let get = |i: usize| arr.get(i).map(|v| self.resolve(v));
                let page = usize::try_from(get(0)?.as_i64().ok()?).ok()?;
                let view =
                    DestView::from_operands(get(1).and_then(|v| v.as_name().ok()), &std::array::from_fn::<_, 4, _>(|i| get(i + 2)?.as_float().ok()));
                return Some(RemoteDestination::Page { page, view });
            }
            Object::Name(b) if b.len() <= max => String::from_utf8_lossy(b).into_owned(),
            Object::String(b, _) if b.len() <= max => text_string(b),
            _ => return None,
        };
        (1..=max).contains(&label.len()).then_some(RemoteDestination::Named(label))
    }
    fn embedded_source(&self, a: &Dictionary, budget: &mut usize) -> Option<AttachmentSource> {
        let t = self.child(a, b"T")?;
        if a.has(b"F") || t.has(b"T") || self.name(t, b"R")? != "C" {
            return None;
        }
        if let Some(n) = self.item(t, b"N") {
            return Some(AttachmentSource::Document { key: spend(n.as_str().ok()?, budget, text_string)? });
        }
        let number = |v: i64| usize::try_from(v).ok();
        let page = match self.item(t, b"P")? {
            Object::Integer(i) => number(*i)?,
            name @ Object::String(..) => self.dest(name, 0)?.0,
            _ => return None,
        };
        let index = match self.item(t, b"A")? {
            Object::Integer(i) => number(*i)?,
            Object::String(s, _) => self.annotation_named(page, s)?,
            _ => return None,
        };
        Some(AttachmentSource::Annotation { page, index })
    }
    fn page_annots(&self, page: usize) -> Option<&'a [Object]> {
        self.list(self.doc.get_dictionary(*self.page_ids.get(page)?).ok()?, b"Annots")
    }
    fn annotation_named(&self, page: usize, key: &[u8]) -> Option<usize> {
        let objects = self.page_annots(page)?;
        let name = |o: &'a Object| self.item(self.dict(o)?, b"NM")?.as_str().ok();
        if key.len() <= MAX_INDEXED_ANNOTATION_NAME_BYTES {
            let cache = self.annotation_names.get_or_init(|| (0..self.page_ids.len()).map(|_| OnceCell::new()).collect());
            let index = cache.get(page)?.get_or_init(|| {
                let mut map = HashMap::new();
                for (pos, obj) in objects.iter().enumerate() {
                    let Some(n) = name(obj) else { continue };
                    if n.len() > MAX_INDEXED_ANNOTATION_NAME_BYTES || map.contains_key(n) {
                        continue;
                    }
                    let cost = size_of::<(Vec<u8>, usize)>() + n.len();
                    self.annotation_name_budget.set(self.annotation_name_budget.get().checked_sub(cost)?);
                    map.insert(n.to_vec(), pos);
                }
                Some(map)
            });
            if let Some(map) = index {
                return map.get(key).copied();
            }
        }
        objects.iter().position(|o| name(o) == Some(key))
    }
    pub(super) fn has_action(&self, o: &Object, depth: u32) -> bool {
        if depth > 32 {
            return false;
        }
        let mut seen = HashSet::new();
        let mut level = vec![o];
        for i in depth..=32 {
            let mut next = Vec::new();
            for obj in level {
                if obj.as_reference().is_ok_and(|id| !seen.insert(id)) {
                    continue;
                }
                let Some(d) = self.dict(obj) else { continue };
                if self.carries_action(d) {
                    return true;
                }
                if i < 32
                    && let Some(kids) = self.list(d, b"Kids")
                {
                    next.extend(kids)
                }
            }
            if next.is_empty() {
                break;
            }
            level = next;
        }
        false
    }
    fn carries_action(&self, d: &Dictionary) -> bool {
        let action = |o: &Object| matches!(self.resolve(o),Object::Dictionary(item) if item.has(b"S"));
        [b"AA".as_slice(), b"A"].iter().filter_map(|k| self.item(d, k)).any(|v| match v {
            Object::Dictionary(a) => a.has(b"S") || a.iter().any(|(_, value)| action(value)),
            Object::Array(values) => values.iter().any(action),
            _ => false,
        })
    }

    fn field_value(&self, d: &'a Dictionary, signed: bool) -> Option<String> {
        let decode = |o: &Object| match o {
            Object::Name(b) => self.field_spend(b, |b| String::from_utf8_lossy(b).into_owned()),
            Object::String(b, _) => self.field_spend(b, text_string),
            _ => None,
        };
        match self.item(d, b"V")? {
            Object::Dictionary(_) if signed => Some("signed".into()),
            Object::Array(values) => {
                let mut out = String::new();
                let mut omitted = false;
                let mut first = true;
                for v in values {
                    let o = self.resolve(v);
                    if !matches!(o, Object::String(..) | Object::Name(_)) {
                        continue;
                    }
                    if let Some(s) = decode(o)
                        && (first || self.field_charge(2))
                    {
                        if !first {
                            out.push_str(", ")
                        }
                        first = false;
                        out.push_str(&s);
                    } else {
                        omitted = true
                    }
                }
                if omitted {
                    self.field_charge(5);
                    if !out.is_empty() {
                        out.push_str(", ")
                    }
                    out.push('…')
                }
                Some(out)
            }
            v => decode(v),
        }
    }
    fn parents(&self, start: ObjectId) -> impl Iterator<Item = (ObjectId, &'a Dictionary)> + '_ {
        let mut id = Some(start);
        std::iter::from_fn(move || {
            let here = id.take()?;
            let d = self.doc.get_dictionary(here).ok()?;
            id = parent_ref(d);
            Some((here, d))
        })
    }
    fn qualified_name(&self, start: ObjectId) -> String {
        let mut seen = HashSet::new();
        let mut parts = std::collections::VecDeque::new();
        for (id, d) in self.parents(start).take(65) {
            if !seen.insert(id) {
                break;
            }
            if let Some(name) = self.field_text(d, b"T") {
                parts.push_front(name)
            }
        }
        parts.make_contiguous().join(".")
    }
    pub(super) fn unlisted_field(&self, id: ObjectId, seen: &HashSet<ObjectId>) -> Option<ObjectId> {
        let mut visited = HashSet::new();
        let mut last = None;
        for (node, _) in self.parents(id).take(65) {
            if seen.contains(&node) || !visited.insert(node) || visited.len() > 64 {
                return None;
            }
            last = Some(node)
        }
        last
    }
    fn index_annots<T>(&self, mut f: impl FnMut(usize, ObjectId) -> Option<(ObjectId, T)>) -> HashMap<ObjectId, T> {
        let mut map = HashMap::new();
        let mut arrays = HashSet::new();
        for (page, &pid) in self.page_ids.iter().enumerate() {
            let Ok(p) = self.doc.get_dictionary(pid) else { continue };
            let Ok(raw) = p.get(b"Annots") else { continue };
            if raw.as_reference().is_ok_and(|k| !arrays.insert(k)) {
                continue;
            }
            for id in self.list(p, b"Annots").unwrap_or_default().iter().filter_map(|o| o.as_reference().ok()) {
                if let Some((key, value)) = f(page, id) {
                    map.entry(key).or_insert(value);
                }
            }
        }
        map
    }
    fn backing_widget(&self, id: ObjectId) -> Option<ObjectId> {
        self.parent_widgets
            .get_or_init(|| {
                self.index_annots(|_, key| {
                    let d = self.doc.get_dictionary(key).ok()?;
                    if d.has(b"T") || self.name(d, b"Subtype")? != "Widget" {
                        return None;
                    }
                    Some((parent_ref(d)?, key))
                })
            })
            .get(&id)
            .copied()
    }
    pub(super) fn field(
        &self,
        obj: &'a Object,
        inherited: Option<(&str, Option<String>, Option<i64>)>,
        out: &mut Vec<Field>,
        walk: &mut FieldWalk,
        depth: u32,
    ) {
        let here = obj.as_reference().ok();
        if depth > 32 || here.is_some_and(|id| !walk.seen.insert(id)) {
            return;
        }
        let Some(d) = self.dict(obj) else { return };
        let (prefix, ft, ff) = inherited.unwrap_or_default();
        let omit = || {
            if !self.field_actions.get() && self.has_action(obj, 0) {
                self.field_actions.set(true)
            }
        };
        let Ok(title) = self.field_text_within(d, b"T") else {
            omit();
            return;
        };
        let name = match title {
            None => prefix.to_owned(),
            Some(s) if prefix.is_empty() => s,
            Some(s) => format!("{prefix}.{s}"),
        };
        if !self.field_charge(name.len()) {
            omit();
            return;
        }
        let ft = self.name(d, b"FT").or(ft);
        let ff = d.get(b"Ff").ok().and_then(|v| v.as_i64().ok()).or(ff);
        let kids = self.list(d, b"Kids").unwrap_or_default();
        enum WidgetCandidate<'a> {
            Missing,
            Fallback(&'a Dictionary),
            Explicit(&'a Dictionary),
        }

        enum Children<'a> {
            Terminal(WidgetCandidate<'a>),
            Branch(WidgetCandidate<'a>),
        }

        impl<'a> Children<'a> {
            fn candidate(&mut self) -> &mut WidgetCandidate<'a> {
                match self {
                    Self::Terminal(widget) | Self::Branch(widget) => widget,
                }
            }
        }

        let mut children = Children::Terminal(WidgetCandidate::Missing);
        if let Some(id) = here {
            walk.path.push(id)
        }
        for kid in kids {
            let Some(k) = self.dict(kid) else { continue };
            if !k.has(b"T") {
                let candidate = children.candidate();
                if !matches!(candidate, WidgetCandidate::Explicit(_)) && self.name(k, b"Subtype").as_deref() == Some("Widget") {
                    *candidate = WidgetCandidate::Explicit(k);
                } else if matches!(candidate, WidgetCandidate::Missing) {
                    *candidate = WidgetCandidate::Fallback(k);
                }
                continue;
            }
            let actual = parent_ref(k);
            if kid.as_reference().is_ok_and(|id| walk.path.contains(&id) || (walk.roots.contains(&id) && (here.is_none() || here != actual))) {
                continue;
            }
            children = match children {
                Children::Terminal(candidate) | Children::Branch(candidate) => Children::Branch(candidate),
            };
            let own;
            let parent = if actual == here {
                &name
            } else {
                own = actual.map(|id| self.qualified_name(id)).unwrap_or_default();
                &own
            };
            self.field(kid, Some((parent, ft.clone(), ff)), out, walk, depth + 1);
        }
        if here.is_some() {
            walk.path.pop();
        }
        let (has_named_children, candidate) = match children {
            Children::Terminal(candidate) => (false, candidate),
            Children::Branch(candidate @ WidgetCandidate::Explicit(_)) => (true, candidate),
            Children::Branch(_) => return,
        };
        let kind = field_kind(ft.as_deref().unwrap_or_default(), ff.unwrap_or_default());
        let value = self.field_value(d, kind == FieldKind::Signature);
        let named = if matches!(candidate, WidgetCandidate::Missing) && !d.has(b"Rect") { here.and_then(|id| self.backing_widget(id)) } else { None };
        let w = match candidate {
            WidgetCandidate::Explicit(widget) => Some(widget),
            _ if d.has(b"Rect") => Some(d),
            WidgetCandidate::Fallback(first) => Some(first),
            WidgetCandidate::Missing => named.and_then(|named| self.doc.get_dictionary(named).ok()),
        };
        let relevant = || {
            kids.iter().filter(|k| {
                !has_named_children || self.dict(k).is_some_and(|a| !a.has(b"T") && self.name(a, b"Subtype").as_deref() == Some("Widget"))
            })
        };
        let page = w.and_then(|a| self.page_of(a.get(b"P").ok()?)).or_else(|| {
            let places = self.annotation_pages.get_or_init(|| self.index_annots(|page, id| Some((id, page))));
            here.into_iter()
                .chain(relevant().filter_map(|o| o.as_reference().ok()))
                .filter_map(|k| places.get(&k).copied())
                .min()
                .or_else(|| places.get(&named?).copied())
        });
        let has_actions = self.carries_action(d)
            || w.is_some_and(|a| self.carries_action(a))
            || relevant().any(|k| self.dict(k).is_some_and(|a| self.carries_action(a)));
        let rect = w.and_then(|a| self.item(a, b"Rect")).map(rect4);
        let tooltip = self.field_text(d, b"TU");
        out.push(Field { name, page, rect, has_actions, kind, value, tooltip })
    }
}
fn parent_ref(d: &Dictionary) -> Option<ObjectId> {
    d.get(b"Parent").ok()?.as_reference().ok()
}
fn field_kind(code: &str, bits: i64) -> FieldKind {
    use FieldKind::*;
    match code {
        "Tx" => Text,
        "Sig" => Signature,
        "Ch" => {
            if bits & 0x2_0000 == 0 {
                List
            } else {
                Combo
            }
        }
        "Btn" => match bits & 0x1_8000 {
            0 => CheckBox,
            0x8000 => Radio,
            _ => PushButton,
        },
        _ => Unknown,
    }
}
#[derive(Default)]
pub(super) struct FieldWalk {
    pub(super) seen: HashSet<ObjectId>,
    pub(super) roots: HashSet<ObjectId>,
    path: Vec<ObjectId>,
}
#[cfg(test)]
thread_local! {
    /// `/QuadPoints` arrays whose values were read.
    pub(super) static QUAD_ARRAYS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! { static JS_DECODE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod remediation_probes {
    use super::*;
    use crate::inspect::{Arc, inspect};
    use lopdf::{Document, dictionary};
    #[test]
    fn remediation_rejected_stream_cache_has_a_fixed_bound() {
        let streams: Vec<_> = (0..8192).map(|_| lopdf::Stream::new(dictionary! {}, vec![])).collect();
        let mut cache = RejectedJavaScript::default();
        for stream in &streams {
            cache.insert(std::ptr::from_ref(stream));
            assert!(cache.identities.len() <= 4096);
            assert!(cache.order.len() <= 4096);
        }
        assert!(!cache.contains(std::ptr::from_ref(streams.first().unwrap())));
        assert!(cache.contains(std::ptr::from_ref(streams.last().unwrap())));
    }
    fn shared_bad_stream(n: usize, repeated_annotation: bool) -> Vec<u8> {
        let mut d = Document::with_version("1.7");
        let pages = d.new_object_id();
        let mut stream = lopdf::Stream::new(dictionary! {}, vec![b'x'; 300 << 10]);
        stream.compress().unwrap();
        let stream_id = d.add_object(stream);
        let action = d.add_object(dictionary! {"S"=>"JavaScript","JS"=>stream_id});
        let mut annots = Vec::new();
        let mut first = None;
        for _ in 0..n {
            let annotation_action = if n == 33 {
                let alias = d.add_object(Object::Reference(stream_id));
                d.add_object(dictionary! {"S"=>"JavaScript","JS"=>alias})
            } else {
                action
            };
            let id = if let Some(id) = first.filter(|_| repeated_annotation) {
                id
            } else {
                let id = d.add_object(
                    dictionary! {"Type"=>"Annot","Subtype"=>"Link","Rect"=>vec![0.into(),0.into(),50.into(),50.into()],"A"=>annotation_action},
                );
                first = Some(id);
                id
            };
            annots.push(Object::Reference(id));
        }
        let good=d.add_object(dictionary!{"Subtype"=>"Link","Rect"=>vec![0.into(),0.into(),50.into(),50.into()],"A"=>dictionary!{"S"=>"JavaScript","JS"=>Object::string_literal("console.println('valid');")}});
        annots.push(good.into());
        let page = d.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Annots"=>annots});
        d.objects.insert(
            pages,
            dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1,"MediaBox"=>vec![0.into(),0.into(),200.into(),200.into()]}.into(),
        );
        let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        d.trailer.set("Root", root);
        let mut bytes = Vec::new();
        d.save_to(&mut bytes).unwrap();
        bytes
    }
    #[test]
    fn remediation_rejected_stream_decode_is_cached_and_preserves_budget() {
        for (n, repeated) in [(1, false), (33, false), (256, false), (1024, false), (1024, true)] {
            let bytes = shared_bad_stream(n, repeated);
            let len = bytes.len();

            let mut times = Vec::new();
            let mut calls = 0;
            for _ in 0..3 {
                JS_DECODE_COUNT.with(|n| n.set(0));
                let now = std::time::Instant::now();
                let info = inspect(Arc::new(bytes.clone()), None).unwrap();
                times.push(now.elapsed().as_micros());
                calls = JS_DECODE_COUNT.with(|n| n.get());
                assert_eq!(calls, 1);
                assert_eq!(info.links.len(), if repeated { 2 } else { n + 1 });
                assert!(matches!(&info.links.last().unwrap().target,LinkTarget::JavaScript(s) if s=="console.println('valid');"));
                assert!(!info.warnings.iter().any(|w| w.contains("4 MiB")));
            }
            println!("REJECT n={n} repeated_annotation={repeated} bytes={len} decode_calls={calls} micros={times:?}");
        }
    }

    /// Links sharing a stream that decodes decode it once, even when its source is empty and
    /// spends none of the budget; a stream whose `/Filter` is an empty array is its own source
    /// (review on #7144).
    #[test]
    fn a_shared_script_stream_is_decoded_once() {
        let mut d = Document::with_version("1.7");
        let pages = d.new_object_id();
        // Whitespace decodes to nothing, at the cost of reading all of it.
        let blank = d.add_object(lopdf::Stream::new(dictionary! {"Filter"=>"ASCIIHexDecode"}, [vec![b' '; 64 << 10], b">".to_vec()].concat()));
        let raw = d.add_object(lopdf::Stream::new(dictionary! {"Filter"=>Vec::<Object>::new()}, b"app.alert(1);".to_vec()));
        let rect = || vec![0.into(), 0.into(), 50.into(), 50.into()];
        let annots: Vec<Object> = std::iter::repeat_n(blank, 100)
            .chain([raw])
            .map(|js| {
                d.add_object(dictionary! {"Type"=>"Annot","Subtype"=>"Link","Rect"=>rect(),"A"=>dictionary! {"S"=>"JavaScript","JS"=>js}}).into()
            })
            .collect();
        let page = d.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Annots"=>annots});
        d.objects.insert(pages, dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1,"MediaBox"=>rect()}.into());
        let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        d.trailer.set("Root", root);
        let mut bytes = Vec::new();
        d.save_to(&mut bytes).unwrap();
        JS_DECODE_COUNT.with(|n| n.set(0));
        let info = inspect(Arc::new(bytes), None).unwrap();
        assert_eq!(JS_DECODE_COUNT.with(std::cell::Cell::get), 2, "one decode per stream");
        assert_eq!(info.links.len(), 101);
        assert!(info.links[..100].iter().all(|l| matches!(&l.target, LinkTarget::JavaScript(s) if s.is_empty())));
        assert!(matches!(&info.links[100].target, LinkTarget::JavaScript(s) if s == "app.alert(1);"), "{:?}", info.links[100].target);
    }
}
