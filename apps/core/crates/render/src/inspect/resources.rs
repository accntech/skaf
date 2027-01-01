#[cfg(test)]
use super::core::inspect;
use super::core::{Inspector, load_options};
use super::model::{Attachment, AttachmentSource, FontInfo, Layer, LayerItem, LayerRow, PageTransition, TransitionStyle};
use super::navigation::{NameTreeSeen, text_string};
use super::{AssertUnwindSafe, Dictionary, DocInfo, Document, HashMap, HashSet, Object, ObjectId, catch_unwind};

/// Decoded bytes read from an XFA form's configuration packet (or a whole-XDP `/XFA` stream) to
/// find `dynamicRender`. Designer's packets are a few kilobytes; a whole XDP can hold the template.
const MAX_XFA_CONFIG_BYTES: usize = 16 << 20;

/// At most this many layers are read from all of `/RBGroups` together.
const MAX_LAYER_GROUP_ENTRIES: usize = 4096;

/// The configuration's auto state (`/AS`): at most this many usage application dictionaries,
/// `/OCGs` entries across them, and `/Category` names in each are read. The renderer's
/// (vendored hayro-interpret patch (103)) have the same values.
const MAX_AUTO_STATE_APPLICATIONS: usize = 256;
const MAX_AUTO_STATE_GROUPS: usize = 4096;
const MAX_AUTO_STATE_CATEGORIES: usize = 16;

/// The Layers panel's rows from `/Order`: at most this many rows, nested at most this deep, and
/// a label keeps at most this many characters.
pub(super) const MAX_LAYER_ORDER_ROWS: usize = 4096;
const MAX_LAYER_ORDER_DEPTH: usize = 32;
pub(super) const MAX_LAYER_LABEL_CHARS: usize = 256;

#[cfg(test)]
thread_local! {
    /// Layer labels decoded by [`Inspector::layer_order`] on this thread.
    pub(super) static LABEL_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a> Inspector<'a> {
    pub(super) fn item(&self, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
        Some(self.resolve(dict.get(key).ok()?))
    }
    fn finite(&self, d: &'a Dictionary, key: &[u8]) -> Option<f32> {
        let n = self.item(d, key)?.as_float().ok()?;
        n.is_finite().then_some(n)
    }
    pub(super) fn transitions(&self, info: &mut DocInfo) {
        info.transitions.extend(self.page_ids.iter().enumerate().filter_map(|(page, &id)| {
            let d = self.doc.get_dictionary(id).ok()?;
            let display = self.finite(d, b"Dur").filter(|&v| v >= 0.);
            let effect = self.child(d, b"Trans");
            if display.is_none() {
                effect?;
            }
            let read = |k: &[u8]| effect.and_then(|t| self.item(t, k));
            let number = |k: &[u8]| effect.and_then(|t| self.finite(t, k));
            let style = effect.map(|t| TransitionStyle::from_name(self.name(t, b"S").as_deref().unwrap_or("R")));
            let direction = match read(b"Di") {
                Some(Object::Name(x)) if x == b"None" => None,
                Some(Object::Integer(v @ (0 | 90 | 180 | 270 | 315))) => u16::try_from(*v).ok(),
                _ => Some(0),
            };
            Some(PageTransition {
                page,
                display,
                style,
                direction,
                horizontal: !matches!(read(b"Dm"),Some(Object::Name(n)) if n==b"V"),
                inward: !matches!(read(b"M"),Some(Object::Name(n)) if n==b"O"),
                opaque: matches!(read(b"B"), Some(Object::Boolean(true))),
                scale: number(b"SS").filter(|n| *n > 0.).unwrap_or(1.),
                duration: number(b"D").filter(|n| *n >= 0.).unwrap_or(1.),
            })
        }));
    }
    pub(super) fn xfa_dynamic_render(&self, xfa: &'a Object) -> Option<String> {
        let stream = match self.resolve(xfa) {
            Object::Array(parts) => parts.as_chunks::<2>().0.iter().find_map(|kv| match self.resolve(&kv[0]) {
                Object::String(n, _) if n == b"config" => self.resolve(&kv[1]).as_stream().ok(),
                _ => None,
            })?,
            v => v.as_stream().ok()?,
        };
        let decoded;
        let data = if stream.dict.has(b"Filter") {
            decoded = stream.decompressed_content_with_limit(MAX_XFA_CONFIG_BYTES).ok()?;
            decoded.as_slice()
        } else {
            stream.content.get(..MAX_XFA_CONFIG_BYTES).unwrap_or(&stream.content)
        };
        xfa_config_dynamic_render(&xfa_packet_text(data))
    }
    fn config(&self, cat: &'a Dictionary) -> Option<&'a Dictionary> {
        self.child(self.child(cat, b"OCProperties")?, b"D")
    }
    fn visibility(&self, cfg: &'a Dictionary) -> HashMap<ObjectId, bool> {
        let mut states = HashMap::new();
        for (k, v) in [(b"ON".as_slice(), true), (b"OFF", false)] {
            for id in self.list(cfg, k).unwrap_or_default().iter().filter_map(|v| v.as_reference().ok()) {
                states.insert(id, v);
            }
        }
        let applications = self
            .list(cfg, b"AS")
            .unwrap_or_default()
            .iter()
            .take(MAX_AUTO_STATE_APPLICATIONS)
            .filter_map(|o| self.dict(o))
            .filter(|d| matches!(self.item(d,b"Event"),Some(Object::Name(n)) if n==b"View"))
            .filter(|d| {
                self.list(d, b"Category")
                    .unwrap_or_default()
                    .iter()
                    .take(MAX_AUTO_STATE_CATEGORIES)
                    .any(|v| matches!(v,Object::Name(n) if n==b"View"))
            });
        let mut visited = HashSet::new();
        for obj in applications.flat_map(|d| self.list(d, b"OCGs").unwrap_or_default()).take(MAX_AUTO_STATE_GROUPS) {
            let Ok(id) = obj.as_reference() else { continue };
            if !visited.insert(id) {
                continue;
            }
            let Some(view) = self.dict(obj).and_then(|d| self.child(d, b"Usage")).and_then(|d| self.child(d, b"View")) else { continue };
            if let Some(Object::Name(n)) = self.item(view, b"ViewState")
                && matches!(n.as_slice(), b"ON" | b"OFF")
            {
                states.insert(id, n == b"ON");
            }
        }
        states
    }
    pub(super) fn layers(&self, catalog: &'a Dictionary, out: &mut Vec<Layer>) {
        let Some(groups) = self.child(catalog, b"OCProperties").and_then(|d| self.list(d, b"OCGs")) else { return };
        let cfg = self.config(catalog);
        let default = !matches!(cfg.and_then(|d|self.item(d,b"BaseState")),Some(Object::Name(n)) if n==b"OFF");
        let map = cfg.map(|d| self.visibility(d)).unwrap_or_default();
        let mut unique = HashSet::new();
        out.extend(groups.iter().filter_map(|obj| {
            let id = obj.as_reference().ok()?;
            if !unique.insert(id) {
                return None;
            }
            let name = self.field_text(self.dict(obj)?, b"Name").unwrap_or_else(|| String::from("Layer"));
            let visible = map.get(&id).copied().unwrap_or(default);
            Some(Layer { id, name, initial: visible, visible })
        }));
    }
    pub(super) fn layer_order(&self, catalog: &'a Dictionary, layers: &[Layer]) -> Vec<LayerRow> {
        let Some(order) = self.config(catalog).and_then(|d| d.get(b"Order").ok()) else { return vec![] };
        let Ok(items) = self.resolve(order).as_array() else { return vec![] };
        let index: HashMap<_, _> = layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
        let mut seen: HashSet<_> = order.as_reference().into_iter().collect();
        let mut labels = HashMap::new();
        let mut rows = vec![];
        let mut stack = vec![items.iter()];
        // Bound malformed arrays as well as rows that are actually displayed.
        for _ in 0..(MAX_LAYER_ORDER_ROWS * 64) {
            if rows.len() == MAX_LAYER_ORDER_ROWS {
                break;
            }
            let Some(depth) = stack.len().checked_sub(1) else { break };
            let Some(v) = stack[depth].next() else {
                stack.pop();
                continue;
            };
            if let Ok(id) = v.as_reference() {
                if let Some(&i) = index.get(&id) {
                    rows.push(LayerRow { depth, item: LayerItem::Layer(i) });
                    continue;
                }
                if !seen.insert(id) {
                    continue;
                }
            }
            let Ok(group) = self.resolve(v).as_array() else { continue };
            let mut children = group.as_slice();
            if let Some((head, rest)) = group.split_first()
                && let Object::String(b, _) = self.resolve(head)
            {
                let decode = || {
                    #[cfg(test)]
                    LABEL_DECODES.with(|n| n.set(n.get() + 1));
                    text_string(&b[..b.len().min(MAX_LAYER_LABEL_CHARS * 4 + 2)]).chars().take(MAX_LAYER_LABEL_CHARS).collect::<String>()
                };
                let label = if let Ok(id) = head.as_reference() { labels.entry(id).or_insert_with(decode).clone() } else { decode() };
                rows.push(LayerRow { depth, item: LayerItem::Label(label) });
                children = rest;
            }
            if depth < MAX_LAYER_ORDER_DEPTH && !children.is_empty() {
                stack.push(children.iter())
            }
        }
        rows
    }
    pub(super) fn layer_groups(&self, catalog: &'a Dictionary) -> Vec<Vec<ObjectId>> {
        let Some(groups) = self.config(catalog).and_then(|d| self.list(d, b"RBGroups")) else { return vec![] };
        let mut budget = MAX_LAYER_GROUP_ENTRIES;
        let mut out = Vec::new();
        for members in groups.iter().filter_map(|v| self.resolve(v).as_array().ok()) {
            let ids: Vec<_> = members.iter().take(budget).filter_map(|x| x.as_reference().ok()).collect();
            budget = budget.saturating_sub(members.len());
            if ids.len() >= 2 {
                out.push(ids)
            }
            if budget == 0 {
                break;
            }
        }
        out
    }
    pub(super) fn fonts(&self, out: &mut Vec<FontInfo>) {
        let mut known = HashSet::new();
        for &id in &self.page_ids {
            let Ok(fonts) = self.doc.get_page_fonts(id) else { continue };
            for f in fonts.into_values() {
                let base = self.name(f, b"BaseFont").unwrap_or_else(|| "(unnamed)".into());
                let kind = self.name(f, b"Subtype").unwrap_or_default();
                let cid = self.list(f, b"DescendantFonts").and_then(|a| a.first()).and_then(|v| self.dict(v));
                let desc = std::iter::once(f).chain(cid).find_map(|d| self.child(d, b"FontDescriptor"));
                let embedded = kind == "Type3" || desc.is_some_and(|d| [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"].iter().any(|k| d.has(k)));
                let cleaned = base.split_once('+').filter(|(p, n)| p.len() == 6 && p.bytes().all(|b| b.is_ascii_uppercase()) && !n.is_empty());
                let subset = cleaned.is_some();
                let name = cleaned.map_or_else(|| base.clone(), |(_, s)| s.to_owned());
                if !known.insert((name.clone(), kind.clone(), embedded)) {
                    continue;
                }
                let encoding = match self.item(f, b"Encoding") {
                    Some(Object::Name(b)) => Some(String::from_utf8_lossy(b).into_owned()),
                    Some(Object::Dictionary(_)) => Some("Custom".into()),
                    Some(Object::Stream(_)) => Some("Embedded CMap".into()),
                    _ => None,
                };
                let flags = desc.and_then(|d| self.item(d, b"Flags")).and_then(|v| u32::try_from(v.as_i64().ok()?).ok()).unwrap_or_default();
                let ordering = cid.and_then(|d| self.child(d, b"CIDSystemInfo")).and_then(|d| self.text(d, b"Ordering"));
                let choice =
                    fonts::fallback::substitute(&fonts::fallback::Request { base_font: &name, flags, embedded, ordering: ordering.as_deref() });
                let substitution = if choice.why.is_faithful() { None } else { Some(choice.why.note().to_string()) };
                out.push(FontInfo { name, kind, encoding, embedded, subset, substitute: choice.face_name(), substitution });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
    }

    fn embedded(&self, d: &'a Dictionary) -> Result<&'a lopdf::Stream, String> {
        let ef = self.child(d, b"EF").ok_or("the file is not embedded (external reference)")?;
        self.item(ef, b"UF").or_else(|| self.item(ef, b"F")).ok_or("no embedded stream")?.as_stream().map_err(|e| e.to_string())
    }
    pub(super) fn attachment(
        &self,
        spec: &'a Object,
        source: AttachmentSource,
        budget: &mut usize,
        fallback: impl FnOnce(&mut usize) -> Option<String>,
    ) -> Attachment {
        let file = self.dict(spec);
        let name = file
            .and_then(|d| [b"UF".as_slice(), b"F"].iter().find_map(|key| self.budgeted_text(d, key, budget)))
            .or_else(|| fallback(budget))
            .unwrap_or_else(|| String::from("attachment"));
        let description = file.and_then(|d| self.budgeted_text(d, b"Desc", budget));
        let has_description = file.is_some_and(|d| d.has(b"Desc"));
        let (size, declared_size) = file
            .and_then(|d| self.embedded(d).ok())
            .map(|s| {
                let n = s.content.len();
                let declared =
                    self.child(&s.dict, b"Params").and_then(|p| self.item(p, b"Size")).and_then(|v| usize::try_from(v.as_i64().ok()?).ok());
                if self.filtered(s) { (Some(declared.unwrap_or(n)), None) } else { (Some(n), declared.filter(|&x| x != n)) }
            })
            .unwrap_or_default();
        Attachment { source, name, description, has_description, size, declared_size }
    }
    fn filtered(&self, s: &'a lopdf::Stream) -> bool {
        match self.item(&s.dict, b"Filter") {
            None | Some(Object::Null) => false,
            Some(Object::Array(a)) => !a.is_empty(),
            _ => true,
        }
    }
    fn locate(&self, attachment: &Attachment) -> Result<&'a lopdf::Stream, String> {
        let spec = match &attachment.source {
            AttachmentSource::Annotation { page, index } => {
                let id = *self.page_ids.get(*page).ok_or("page not found")?;
                let p = self.doc.get_dictionary(id).map_err(|e| e.to_string())?;
                let annot = self.list(p, b"Annots").and_then(|a| a.get(*index)).ok_or("annotation not found")?;
                let dict = self.dict(annot).ok_or("invalid annotation")?;
                let spec = dict.get(b"FS").map_err(|_| "annotation has no file")?;
                // A caller may still hold a selection from before an /Annots edit.
                let mut budget = super::annotations::MAX_LINK_ATTACHMENT_TEXT_BYTES;
                let current = self.attachment(spec, attachment.source.clone(), &mut budget, |budget| self.budgeted_text(dict, b"Contents", budget));
                if current.name != attachment.name || current.size != attachment.size || current.description != attachment.description {
                    return Err("the attachment changed. Select it again before exporting".into());
                }
                spec
            }
            AttachmentSource::Document { key } => {
                let names = self.doc.catalog().ok().and_then(|d| self.child(d, b"Names")).ok_or("no /Names")?;
                let files = self.child(names, b"EmbeddedFiles").ok_or("no /EmbeddedFiles")?;
                self.name_tree_find(files, key, &mut NameTreeSeen::default(), 0).ok_or("attachment not found")?
            }
        };
        self.embedded(self.dict(spec).ok_or("bad file specification")?)
    }
}
pub fn looks_like_pdf(bytes: &[u8]) -> bool {
    bytes.windows(5).take(1020).any(|chunk| chunk == b"%PDF-")
}
pub fn attachment_data(bytes: &[u8], password: Option<&str>, att: &Attachment) -> Result<Vec<u8>, String> {
    const LIMIT: usize = 1 << 30;
    catch_unwind(AssertUnwindSafe(|| {
        if let Ok(reader) = craft_pdf::cos::Document::open_with_password(std::sync::Arc::new(bytes.to_owned()), password)
            && reader.embedded_files_locked()
        {
            return Err(String::from("the attachment is encrypted: open the document with its password to read it"));
        }
        let document = Document::load_mem_with_options(bytes, load_options(password)).map_err(|e| e.to_string())?;
        let i = Inspector::new(&document);
        let s = i.locate(att)?;
        if i.filtered(s) {
            return s.decompressed_content_with_limit(LIMIT).map_err(|e| e.to_string());
        }
        if s.content.len() > LIMIT {
            return Err("attachment exceeds the size limit".into());
        }
        Ok(s.content.to_owned())
    }))
    .map_err(|panic| format!("reading the attachment crashed: {}", crate::raster::panic_message(&panic)))?
}
pub(super) fn xfa_packet_text(input: &[u8]) -> String {
    let (little, payload) = match input {
        [255, 254, p @ ..] => (true, p),
        [254, 255, p @ ..] => (false, p),
        [b'<', 0, ..] => (true, input),
        [0, b'<', ..] => (false, input),
        _ => return String::from_utf8_lossy(input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input)).into_owned(),
    };
    let words = payload.as_chunks::<2>().0.iter().map(|pair| {
        let b = [pair[0], pair[1]];
        if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    });
    char::decode_utf16(words).map(|r| r.unwrap_or('�')).collect()
}
/// Accept text at the exact config path, with an optional XDP envelope.
/// Validate closing tags all the way back to the root before publishing it.
pub(super) fn xfa_config_dynamic_render(packet: &str) -> Option<String> {
    use quick_xml::{Reader, events::Event};
    const PATH: [&str; 5] = ["xdp", "config", "acrobat", "acrobat7", "dynamicRender"];
    let mut reader = Reader::from_str(packet);
    let mut path = vec![Some(0usize)];
    enum DynamicRender {
        Seeking,
        AwaitingText,
        Buffered(String),
        Rejected,
    }
    let mut render = DynamicRender::Seeking;
    loop {
        let event = reader.read_event().ok()?;
        if matches!(render, DynamicRender::AwaitingText) {
            render = DynamicRender::Rejected;
            if let Event::Text(ref text) = event {
                let value = text.as_ref().trim();
                if !value.is_empty() {
                    render = DynamicRender::Buffered(value.to_owned());
                }
                continue;
            }
        }
        if matches!(render, DynamicRender::Buffered(_)) && path.last() == Some(&Some(PATH.len())) && !matches!(event, Event::End(_)) {
            render = DynamicRender::Rejected;
        }
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                if path.len() > 256 {
                    return None;
                }
                let name = e.local_name();
                let matched = path.last().copied().flatten().and_then(|mut index| {
                    if index == 0 && name.as_ref() == "config" {
                        index = 1
                    }
                    (PATH.get(index).copied() == Some(name.as_ref())).then_some(index + 1)
                });
                if matched == Some(PATH.len()) && matches!(render, DynamicRender::Seeking) {
                    render = if matches!(event, Event::Start(_)) { DynamicRender::AwaitingText } else { DynamicRender::Rejected };
                }
                if matches!(event, Event::Start(_)) {
                    path.push(matched)
                }
            }
            Event::End(_) => {
                path.pop()?;
                if path.len() == 1 {
                    return match render {
                        DynamicRender::Buffered(value) => Some(value),
                        _ => None,
                    };
                }
            }
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
}
#[cfg(test)]
mod substitution_tests {
    use std::sync::Arc;

    use super::{FontInfo, inspect};

    /// One page naming four fonts the document does not embed: a Chinese CID font (Adobe-GB1), a
    /// Japanese one (Adobe-Japan1), an unknown serif-flagged simple font, and an aliased
    /// standard-14 name.
    const NOT_EMBEDDED: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R /F2 6 0 R /F3 8 0 R /F4 9 0 R /F5 11 0 R >> >> >> endobj
4 0 obj << /Type /Font /Subtype /Type0 /BaseFont /STSong-Light /Encoding /UniGB-UCS2-H /DescendantFonts [5 0 R] >> endobj
5 0 obj << /Type /Font /Subtype /CIDFontType0 /BaseFont /STSong-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 2 >> >> endobj
6 0 obj << /Type /Font /Subtype /Type0 /BaseFont /KozMinPro-Regular /Encoding /UniJIS-UCS2-H /DescendantFonts [7 0 R] >> endobj
7 0 obj << /Type /Font /Subtype /CIDFontType0 /BaseFont /KozMinPro-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 4 >> >> endobj
8 0 obj << /Type /Font /Subtype /TrueType /BaseFont /SomeHouseSerif /FontDescriptor 10 0 R >> endobj
9 0 obj << /Type /Font /Subtype /TrueType /BaseFont /ArialMT >> endobj
10 0 obj << /Type /FontDescriptor /FontName /SomeHouseSerif /Flags 34 >> endobj
11 0 obj << /Type /Font /Subtype /TrueType /BaseFont /HouseGrotesk /FontDescriptor 12 0 R >> endobj
12 0 obj << /Type /FontDescriptor /FontName /HouseGrotesk /Flags 33 >> endobj
trailer << /Size 13 /Root 1 0 R >>
%%EOF";

    fn font<'a>(fonts: &'a [FontInfo], name: &str) -> &'a FontInfo {
        fonts.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{name} listed; got {:?}", fonts.iter().map(|f| &f.name).collect::<Vec<_>>()))
    }

    #[test]
    fn doc_info_says_which_face_stands_in_and_why() {
        let info = inspect(Arc::new(NOT_EMBEDDED.to_vec()), None).expect("opens");

        // The one that matters most to a user: a Chinese PDF that draws nothing. Before this,
        // doc_info said only `embedded: false` and left them to guess.
        let cjk = font(&info.fonts, "STSong-Light");
        assert!(!cjk.embedded);
        assert_eq!(cjk.substitute, None, "no licensed Chinese face, so nothing stands in");
        let why = cjk.substitution.as_deref().unwrap_or_default();
        assert!(why.contains("no licensed face") && why.contains("rather than the wrong glyphs"), "{why}");

        // An aliased standard-14 name resolves to the real face, whose metrics are exact.
        let arial = font(&info.fonts, "ArialMT");
        assert_eq!(arial.substitute.as_deref(), Some("Helvetica"));
        assert!(arial.substitution.as_deref().unwrap_or_default().contains("standard 14"));

        // A house font whose name merely contains "Serif" gets Times -- reported as the guess it
        // is, not as a standard-14 name, which would be untrue of a font nobody has heard of.
        let serif = font(&info.fonts, "SomeHouseSerif");
        assert_eq!(serif.substitute.as_deref(), Some("Times-Roman"));
        assert!(serif.substitution.as_deref().unwrap_or_default().contains("hints at one"), "{serif:?}");

        // No hint in the name at all, so the descriptor flags decide: 33 = fixed pitch + nonsymbolic.
        let grotesk = font(&info.fonts, "HouseGrotesk");
        assert_eq!(grotesk.substitute.as_deref(), Some("Courier"));
        assert!(grotesk.substitution.as_deref().unwrap_or_default().contains("descriptor flags"), "{grotesk:?}");

        // Japanese depends on the optional craft-fonts build input; either way it is reported,
        // and never as a Latin face.
        let jpan = font(&info.fonts, "KozMinPro-Regular");
        assert!(jpan.substitution.is_some(), "a substitution is always explained");
        match &jpan.substitute {
            Some(face) => {
                assert!(!face.starts_with("Helvetica") && !face.starts_with("Times"), "a Latin face is never a Japanese substitute: {face}")
            }
            None => assert!(jpan.substitution.as_deref().unwrap_or_default().contains("no licensed face")),
        }

        // Nothing claims to be embedded, so every font here carries a reason.
        assert!(info.fonts.iter().all(|f| !f.embedded && f.substitution.is_some()), "{:?}", info.fonts);
    }

    /// An embedded font is reported as faithful: nothing stands in, and there is nothing to explain.
    const EMBEDDED: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> >> endobj
4 0 obj << /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+SomeHouseSans /FontDescriptor 5 0 R >> endobj
5 0 obj << /Type /FontDescriptor /FontName /ABCDEF+SomeHouseSans /Flags 32 /FontFile2 6 0 R >> endobj
6 0 obj << /Length 4 >> stream
test
endstream endobj
trailer << /Size 7 /Root 1 0 R >>
%%EOF";

    #[test]
    fn an_embedded_font_reports_no_substitution_at_all() {
        let info = inspect(Arc::new(EMBEDDED.to_vec()), None).expect("opens");
        let f = font(&info.fonts, "SomeHouseSans");
        assert!(f.embedded && f.subset, "{f:?}");
        assert_eq!((f.substitute.as_deref(), f.substitution.as_deref()), (None, None), "the document's own glyphs are shown");
    }
}
