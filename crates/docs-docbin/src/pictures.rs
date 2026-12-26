//! Inline pictures in the binary Word Data stream (MS-DOC 2.9.192).
//! An inline container has a shape followed by an OfficeArt blip store.
//! Read embedded display data and attach its editable appearance. Linked
//! paths remain inert.
use crate::{
    properties::Modifiers,
    stream::{long, short, window},
};
use skaf_docs_compound::CompoundFile;
use skaf_docs_model::{Block, Document, InlineObject, TextBody, para::OBJ, picfx::PicFx};
use std::{
    collections::{BTreeMap, HashMap},
    io::Read,
    sync::Arc,
};

mod bitmap;
mod embedded;
mod floating;
mod vector;
mod word_art;

const MAX_BYTES: usize = 128 << 20;
const MAX_FILE: usize = 64 << 20;
const MAX_REFERENCES: usize = 16384;

#[derive(Default)]
pub(super) struct Pictures<'a> {
    input: &'a [u8],
    legacy_word: Option<&'a [u8]>,
    stream: Option<Vec<u8>>,
    object_file: Option<CompoundFile<'a>>,
    object_bytes: usize,
    object_paths: BTreeMap<i32, String>,
    drawings: BTreeMap<usize, floating::Drawing<'a>>,
    textbox_drawings: BTreeMap<usize, usize>,
    object_boxes: BTreeMap<usize, usize>,
    object_markers: BTreeMap<usize, (Vec<InlineObject>, Vec<InlineObject>)>,
    drawing_media: HashMap<usize, String>,
    by_offset: HashMap<usize, InlineObject>,
    by_data: HashMap<Arc<Vec<u8>>, String>,
    visited: usize,
    label_bytes: usize,
    inspected: usize,
    decoded: usize,
    simplified_word_art: bool,
    word_art_paragraphs: usize,
}
impl<'a> Pictures<'a> {
    pub fn new(bytes: &'a [u8], source: &'a crate::stream::Source) -> Option<Self> {
        if source.legacy() {
            return Some(Self { legacy_word: Some(source.word()), ..Self::default() });
        }
        Some(Self { input: bytes, drawings: floating::read(source)?, ..Self::default() })
    }
    pub fn has_remaining_drawings(&self) -> bool {
        !self.drawings.is_empty()
    }
    pub(super) fn textboxes(&mut self, spans: &crate::textboxes::Textboxes) -> Vec<(usize, crate::textboxes::TextboxRef)> {
        let mut references = Vec::new();
        let standalone = spans.standalone_refs().map(|reference| (reference.shape_id, reference)).collect::<BTreeMap<_, _>>();
        for (&position, drawing) in &self.drawings {
            match drawing {
                floating::Drawing::Vector { textboxes, .. } => {
                    for (&shape_id, textbox) in textboxes {
                        self.textbox_drawings.insert(shape_id, position);
                        references.push((shape_id, textbox.reference));
                    }
                }
                floating::Drawing::Picture(image) => {
                    if let Some((shape_id, header)) = image.object_box
                        && let Some(reference) = standalone.get(&shape_id).filter(|reference| reference.header == header)
                    {
                        self.object_boxes.insert(shape_id, position);
                        references.push((shape_id, *reference));
                    }
                }
                floating::Drawing::TextArt { .. } => (),
            }
        }
        references
    }
    pub(super) fn attach_object_box(&mut self, positions: &[usize], blocks: &[Arc<Block>]) -> Option<bool> {
        let [shape_id] = positions else { return Some(false) };
        let Some(position) = self.object_boxes.remove(shape_id) else { return Some(false) };
        let floating::Drawing::Picture(image) = self.drawings.get_mut(&position)? else { return None };
        let mut preview = None;
        let mut before = Vec::new();
        let mut after = Vec::new();
        for block in blocks {
            let para = block.as_para()?;
            if !para.text.chars().all(|ch| ch == OBJ || ch.is_whitespace()) {
                return None;
            }
            for object in &para.objects {
                match object {
                    InlineObject::Image { ole, .. } => {
                        if preview.replace(ole.as_deref()).is_some() {
                            return None;
                        }
                    }
                    InlineObject::BookmarkStart { .. } | InlineObject::BookmarkEnd { .. } => {
                        let markers = if preview.is_none() { &mut before } else { &mut after };
                        markers.push(object.clone());
                    }
                    _ => return None,
                }
            }
        }
        if let Some(attachment) = preview? {
            image.ole = Some(Arc::new(embedded::with_floating_preview(attachment)?));
        }
        if !before.is_empty() || !after.is_empty() {
            self.object_markers.insert(position, (before, after));
        }
        Some(true)
    }
    pub(super) fn take_object_markers(&mut self, position: usize) -> (Vec<InlineObject>, Vec<InlineObject>) {
        self.object_markers.remove(&position).unwrap_or_default()
    }
    pub(super) fn attach_story(&mut self, shape_id: usize, part: u32) -> Option<TextBody> {
        let position = self.textbox_drawings.remove(&shape_id)?;
        let floating::Drawing::Vector { object, textboxes, .. } = self.drawings.get_mut(&position)? else { return None };
        let text = textboxes.remove(&shape_id)?;
        let target = object_at_path(object, &text.path)?;
        let InlineObject::Shape { story, .. } = target else { return None };
        *story = Some(part);
        Some(text.body)
    }
    pub fn floating_at(&mut self, cp: usize, doc: &mut Document) -> Option<InlineObject> {
        let drawing = self.drawings.remove(&cp)?;
        match drawing {
            floating::Drawing::Picture(image) => self.picture_object(*image),
            floating::Drawing::Vector { mut object, textboxes, images } if textboxes.is_empty() => {
                for (path, image) in images {
                    *object_at_path(&mut object, &path)? = self.picture_object(image)?;
                }
                Some(*object)
            }
            floating::Drawing::Vector { .. } => None,
            floating::Drawing::TextArt { art, size: (width, height), placement } => self.insert_text_art(*art, doc, width, height, *placement),
        }
    }
    fn picture_object(&mut self, image: floating::Image<'_>) -> Option<InlineObject> {
        let media = if let Some(cached) = self.drawing_media.get(&image.image_index) {
            cached.clone()
        } else {
            let quota = MAX_FILE.min(MAX_BYTES.checked_sub(self.decoded)?);
            let (ext, content) = image.blip.decode(quota)?;
            self.decoded += content.len();
            let next = self.by_data.len() + 1;
            let media = self.by_data.entry(Arc::new(content)).or_insert_with(|| format!("image{next}.{ext}")).clone();
            self.drawing_media.insert(image.image_index, media.clone());
            media
        };
        Some(InlineObject::Image {
            media,
            w: image.width,
            h: image.height,
            alt: image.alt,
            crop: image.crop,
            float: image.placement,
            fx: image.fx,
            ole: image.ole,
        })
    }
    pub fn finish(self, doc: &mut Document) {
        if self.simplified_word_art {
            log::warn!("WordArt was imported as editable text. Some three-dimensional or gradient effects were simplified");
        }
        if !self.by_data.is_empty() {
            doc.media = self.by_data.into_iter().map(|(bytes, name)| (name, bytes)).collect::<BTreeMap<_, _>>();
        }
    }
    fn insert_text_art(
        &mut self,
        art: word_art::WordArt,
        doc: &mut Document,
        w: f32,
        h: f32,
        placement: skaf_docs_model::para::Float,
    ) -> Option<InlineObject> {
        self.word_art_paragraphs = self.word_art_paragraphs.checked_add(art.lines())?;
        if self.word_art_paragraphs > 8192 {
            return None;
        }
        let (object, simplified) = art.insert(doc, w, h, placement)?;
        self.simplified_word_art |= simplified;
        Some(object)
    }
    pub fn data(&mut self) -> Option<&[u8]> {
        if self.stream.is_none() {
            let file = CompoundFile::open(self.input).ok()?;
            let id = file.find("Data").ok()?;
            if file.entry(id)?.size > MAX_BYTES as u64 {
                return None;
            }
            self.stream = Some(file.read(id).ok()?);
        }
        self.stream.as_deref()
    }
    pub fn read(&mut self, props: &[u8], doc: &mut Document) -> Option<InlineObject> {
        self.read_content(props, doc, false)
    }

    pub fn read_object_preview(&mut self, props: &[u8], doc: &mut Document) -> Option<InlineObject> {
        self.read_content(props, doc, true)
    }

    pub fn has_uncached_picture_link(&mut self, props: &[u8]) -> bool {
        let mut modifiers = Modifiers::new(props, false);
        let mut start = None;
        loop {
            match modifiers.entry() {
                None => return false,
                Some(Some((0x6a03, location))) => start = long(location, 0).ok(),
                Some(Some((0x0806, &[1]))) => return false, // Field metadata, not an image record.
                Some(Some(_)) => (),
                Some(None) => break,
            }
        }
        (|| {
            let start = start?;
            let data = self.data()?;
            let size = long(data, start).ok()?;
            if size > MAX_FILE {
                return None;
            }
            inspect_uncached_link(window(data, start, size).ok()?)
        })()
        .is_some()
    }

    pub fn retain_embedded(&mut self, preview: &mut InlineObject, id: i32, program: &str, doc: &mut Document) -> Option<()> {
        let InlineObject::Image { float, ole, .. } = preview else { return None };
        let path = self.object_paths.get(&id).cloned().unwrap_or_else(|| format!("word/embeddings/skafDocObject_{id}.bin"));
        let attachment = embedded::object(program, path.clone(), float.wrap != skaf_docs_model::para::Wrap::Inline)?;
        if !self.object_paths.contains_key(&id) {
            if self.object_paths.len() >= embedded::MAX_OBJECTS {
                return None;
            }
            if self.object_file.is_none() {
                self.object_file = Some(CompoundFile::open(self.input).ok()?);
            }
            let quota = embedded::MAX_BYTES.checked_sub(self.object_bytes)?;
            let data = embedded::attachment(self.object_file.as_ref()?, id, quota)?;
            self.object_bytes += data.len();
            doc.passthrough.insert(path.clone(), Arc::new(data));
            self.object_paths.insert(id, path);
        }
        *ole = Some(Arc::new(attachment));
        Some(())
    }

    fn read_content(&mut self, props: &[u8], doc: &mut Document, allow_object_preview: bool) -> Option<InlineObject> {
        self.visited += 1;
        if self.visited > MAX_REFERENCES {
            return None;
        }
        let legacy = self.legacy_word.is_some();
        let mut mods = Modifiers::new(props, legacy);
        let mut offset = None;
        while let Some((id, operand)) = mods.entry()? {
            match id {
                0x6a03 => offset = Some(long(operand, 0).ok()?),
                0x44 if legacy && operand.first() == Some(&4) => offset = Some(long(operand, 1).ok()?),
                0x080a | 0x0856 if !allow_object_preview => return None,
                _ => {}
            }
        }
        let start = offset?;
        if let Some(known) = self.by_offset.get(&start) {
            if let InlineObject::Image { alt, .. } = known {
                self.label_bytes = self.label_bytes.checked_add(alt.len())?;
                if self.label_bytes > 16 << 20 {
                    return None;
                }
            }
            return Some(known.clone());
        }
        let data = self.legacy_word.or_else(|| self.data())?;
        let size = long(data, start).ok()?;
        self.inspected = self.inspected.checked_add(size)?;
        if self.inspected > MAX_BYTES || size > MAX_FILE {
            return None;
        }
        let remaining = MAX_BYTES.checked_sub(self.decoded)?;
        let mut visited = self.visited.checked_sub(1)?;
        let data = self.legacy_word.or_else(|| self.data())?;
        let bytes = window(data, start, size).ok()?;
        if legacy {
            let (w, h, crop, content) = legacy_metafile(bytes, remaining.min(MAX_FILE))?;
            let content = content.to_vec();
            return self.store_image(start, "wmf", content, (w, h), (crop, PicFx::default()), String::new());
        }
        let mut records = picture_content(bytes)?;
        let shape = Record::take(&mut records)?;
        if records.is_empty() {
            let (w, h) = dimensions(bytes, [0.; 4])?;
            if let Some(word_art) = word_art::WordArt::decode(shape) {
                return self.insert_text_art(word_art, doc, w, h, Default::default());
            }
            let (_, preset, _) = vector::parse(shape, &mut visited)?;
            if !preset.textboxes.is_empty() || !preset.images.is_empty() {
                return None;
            }
            self.visited = visited;
            return Some(preset.object(w, h, Default::default()));
        }
        let (alt, crop, w, h, blip, fx) = embedded_picture(bytes, shape, records)?;
        let (ext, content) = blip.decode(remaining.min(MAX_FILE))?;
        self.store_image(start, ext, content, (w, h), (crop, fx), alt)
    }

    fn store_image(
        &mut self,
        start: usize,
        ext: &'static str,
        content: Vec<u8>,
        (w, h): (f32, f32),
        (crop, fx): ([f32; 4], PicFx),
        alt: String,
    ) -> Option<InlineObject> {
        self.label_bytes = self.label_bytes.checked_add(alt.len())?;
        if self.label_bytes > 16 << 20 {
            return None;
        }
        self.decoded += content.len();
        let next = self.by_data.len() + 1;
        let media = self.by_data.entry(Arc::new(content)).or_insert_with(|| format!("image{next}.{ext}")).clone();
        let image = InlineObject::Image { media, w, h, alt, crop, float: Default::default(), fx, ole: None };
        self.by_offset.insert(start, image.clone());
        Some(image)
    }
}

fn legacy_metafile(bytes: &[u8], quota: usize) -> Option<(f32, f32, [f32; 4], &[u8])> {
    // Word 6 uses a 58-byte PICF and stores the WMF directly afterward.
    let header = usize::from(short(bytes, 4).ok()?);
    if header != 58 || !matches!(short(bytes, 6).ok()?, 1..=8) {
        return None;
    }
    let wmf = bytes.get(header..)?;
    if wmf.len() > quota
        || !matches!(short(wmf, 0).ok()?, 1 | 2)
        || short(wmf, 2).ok()? != 9
        || !matches!(short(wmf, 4).ok()?, 0x100 | 0x300)
        || long(wmf, 6).ok()?.checked_mul(2)? != wmf.len()
    {
        return None;
    }
    let mut crop = [0.; 4];
    for (side, value) in crop.iter_mut().enumerate() {
        let edge = short(bytes, 36 + side * 2).ok()? as i16;
        let natural = f32::from(short(bytes, 28 + (side % 2) * 2).ok()?).max(1.);
        *value = f32::from(edge) / natural;
        if !(-1.0..1.).contains(value) {
            return None;
        }
    }
    let (w, h) = dimensions(bytes, crop)?;
    Some((w, h, crop, wmf))
}

fn object_at_path<'a>(mut object: &'a mut InlineObject, path: &[usize]) -> Option<&'a mut InlineObject> {
    for &index in path {
        let InlineObject::Group { children, .. } = object else { return None };
        object = &mut children.get_mut(index)?.obj;
    }
    Some(object)
}

pub(super) fn is_field_data(bytes: &[u8]) -> bool {
    let mut properties = Modifiers::new(bytes, false);
    let mut data = false;
    let mut located = false;
    loop {
        match properties.entry() {
            Some(Some((0x0806, &[0]))) => data = false,
            Some(Some((0x0806, &[1]))) => data = true,
            Some(Some((0x0806, _))) => return false,
            Some(Some((0x6a03, value))) if value.len() == 4 => located = true,
            Some(Some(_)) => (),
            Some(None) => return data && located,
            None => return false,
        }
    }
}

pub(super) fn object_storage_id(bytes: &[u8]) -> Option<i32> {
    let mut properties = Modifiers::new(bytes, false);
    let mut object = false;
    let mut location = None;
    while let Some((code, arg)) = properties.entry()? {
        match (code, arg) {
            (0x080a, &[flag]) => object = flag == 1,
            (0x6a03, value) => location = Some(long(value, 0).ok()? as i32),
            _ => {}
        }
    }
    if object { location } else { None }
}

#[derive(Clone, Copy)]
struct Record<'a> {
    tag: u16,
    instance: usize,
    data: &'a [u8],
}
impl<'a> Record<'a> {
    fn take(bytes: &mut &'a [u8]) -> Option<Self> {
        let head = bytes.first_chunk::<8>()?;
        let len = long(head, 4).ok()?;
        let (data, rest) = bytes[8..].split_at_checked(len)?;
        *bytes = rest;
        Some(Self { tag: short(head, 2).ok()?, instance: usize::from(short(head, 0).ok()? >> 4), data })
    }
    fn decode(self, quota: usize) -> Option<(&'static str, Vec<u8>)> {
        let set = self.data.get(if self.instance & 1 == 0 { 16 } else { 32 }..)?;
        match self.tag {
            0xf01f if matches!(self.instance, 0x7a8 | 0x7a9) => Some(("bmp", bitmap::file(set.get(1..)?, quota)?)),
            0xf029 if matches!(self.instance, 0x6e4 | 0x6e5) => {
                let content = set.get(1..)?;
                if content.len() > quota || !fits_tiff(content).unwrap_or(false) {
                    return None;
                }
                // Keep the original TIFF, including metadata and any additional images.
                Some(("tiff", content.to_vec()))
            }
            0xf01d | 0xf01e | 0xf02a => {
                let content = set.get(1..)?;
                if content.len() > quota {
                    return None;
                }
                match self.tag {
                    0xf01d if content.starts_with(&[0xff, 0xd8, 0xff]) => Some(("jpeg", content.to_vec())),
                    0xf02a if matches!(self.instance, 0x6e2 | 0x6e3) && content.starts_with(&[0xff, 0xd8, 0xff]) => Some(("jpeg", content.to_vec())),
                    0xf01e if content.starts_with(b"\x89PNG\r\n\x1a\n") => Some(("png", content.to_vec())),
                    _ => None,
                }
            }
            0xf01a | 0xf01b => {
                let wanted = long(set, 0).ok()?;
                let size = long(set, 28).ok()?;
                let packed = window(set, 34, size).ok()?;
                if wanted == 0 || wanted > quota || set[33] != 0xfe {
                    return None;
                }
                let content = match set[32] {
                    0 => {
                        let mut bytes = Vec::new();
                        flate2::read::ZlibDecoder::new(packed).take(wanted as u64 + 1).read_to_end(&mut bytes).ok()?;
                        bytes
                    }
                    0xfe if size == wanted => packed.to_vec(),
                    _ => return None,
                };
                if content.len() != wanted {
                    return None;
                }
                Some((if self.tag == 0xf01a { "emf" } else { "wmf" }, content))
            }
            _ => None,
        }
    }
}

fn fits_tiff(bytes: &[u8]) -> Option<bool> {
    use skaf_docs_model::geom::{MAX_DECODED_BYTES, decode_fits};

    // TIFF 6.0: 32-bit offsets, with the byte order set by the file header.
    let little_endian = match bytes.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |wire| if little_endian { u16::from_le_bytes(wire) } else { u16::from_be_bytes(wire) };
    let long = |wire| if little_endian { u32::from_le_bytes(wire) } else { u32::from_be_bytes(wire) };
    let offset = usize::try_from(long(*bytes.get(4..)?.first_chunk()?)).ok()?;
    if offset < 8 || !offset.is_multiple_of(2) {
        return None;
    }
    let directory = bytes.get(offset..)?;
    let count = usize::from(short(*directory.first_chunk()?));
    if count > 1024 || directory.len() < 2 + count * 12 + 4 {
        return None;
    }
    let mut dims = [None; 2];
    for entry in directory[2..2 + count * 12].as_chunks::<12>().0 {
        let tag = short(*entry.first_chunk()?);
        if !matches!(tag, 256 | 257) {
            continue;
        }
        if long(*entry[4..].first_chunk()?) != 1 {
            return None;
        }
        let value = match short(*entry[2..].first_chunk()?) {
            3 => u32::from(short(*entry[8..].first_chunk()?)),
            4 => long(*entry[8..].first_chunk()?),
            _ => return None,
        };
        if dims[usize::from(tag - 256)].replace(value).is_some() {
            return None;
        }
    }
    Some(decode_fits(dims[0]?, dims[1]?, MAX_DECODED_BYTES))
}
type Frame<'a> = (String, [f32; 4], f32, f32, Record<'a>, PicFx);
#[derive(Default)]
struct PictureTone {
    contrast: Option<u32>,
    brightness: i32,
}

impl PictureTone {
    fn effects(&self) -> PicFx {
        let gain = f64::from(self.contrast.unwrap_or(65_536)) / 65_536.;
        let black_level = f64::from(self.brightness) / 65_536.;
        PicFx::from_vml(gain, black_level)
    }

    fn set(&mut self, code: u16, value: usize) -> Option<()> {
        match code {
            264 if value <= i32::MAX as usize => self.contrast = Some(value as u32),
            265 if (-32_768..=32_768).contains(&(value as i32)) => self.brightness = value as i32,
            _ => return None,
        }
        Some(())
    }
}
fn picture_content(bytes: &[u8]) -> Option<&[u8]> {
    if short(bytes, 4).ok()? != 68 {
        return None;
    }
    let body = bytes.get(68..)?;
    match short(bytes, 6).ok()? {
        100 => Some(body),
        // A named picture can still provide its embedded display image.
        // Keep that preview without opening the stored source path.
        102 => {
            let (&length, body) = body.split_first()?;
            body.get(usize::from(length)..)
        }
        _ => None,
    }
}

fn inspect_uncached_link(bytes: &[u8]) -> Option<()> {
    if short(bytes, 6).ok()? != 102 || *bytes.get(68)? == 0 {
        return None;
    }
    let mut records = picture_content(bytes)?;
    let shape = Record::take(&mut records)?;
    if shape.tag != 0xf004 || !records.is_empty() {
        return None;
    }
    let mut children = shape.data;
    let header = Record::take(&mut children)?;
    if header.tag != 0xf00a || header.instance != 75 || header.data.len() != 8 {
        return None;
    }
    let mut has_name = false;
    let mut external_only = false;
    while !children.is_empty() {
        let record = Record::take(&mut children)?;
        if matches!(record.tag, 0xf010 | 0xf011) && record.data.len() == 4 {
            continue;
        }
        if !matches!(record.tag, 0xf00b | 0xf121 | 0xf122) {
            return None;
        }
        let (entries, mut payload) = record.data.split_at_checked(record.instance * 6)?;
        for row in entries.as_chunks::<6>().0 {
            let op = short(row, 0).ok()?;
            let value = long(row, 2).ok()?;
            let complex = if op & 0x8000 != 0 {
                let (complex, remaining) = payload.split_at_checked(value)?;
                payload = remaining;
                complex
            } else {
                &[]
            };
            match op & 0x3fff {
                260 if value != 0 => return None, // A BLIP reference may have local bytes.
                261 => {
                    has_name = picture_name(complex)?;
                }
                262 => external_only = value & 0x0c == 0x0c,
                _ => (),
            }
        }
        if !payload.is_empty() {
            return None;
        }
    }
    dimensions(bytes, [0.; 4])?;
    (has_name && external_only).then_some(())
}

fn picture_name(bytes: &[u8]) -> Option<bool> {
    let (units, []) = bytes.as_chunks::<2>() else { return None };
    if bytes.len() > 8192 {
        return None;
    }
    let (&[0, 0], name) = units.split_last()? else { return None };
    char::decode_utf16(name.iter().copied().map(u16::from_le_bytes)).all(|ch| ch.is_ok_and(|ch| ch != '\0')).then_some(!name.is_empty())
}

fn embedded_picture<'a>(bytes: &[u8], shape: Record<'a>, mut tail: &'a [u8]) -> Option<Frame<'a>> {
    if shape.tag != 0xf004 {
        return None;
    }
    let mut children = shape.data;
    let mut alt = String::new();
    let mut crop = [0.; 4];
    let mut tone = PictureTone::default();
    while !children.is_empty() {
        let record = Record::take(&mut children)?;
        match record.tag {
            0xf00a | 0xf010 | 0xf011 => continue,
            0xf00b | 0xf122 => (),
            _ => return None,
        }
        let (properties, mut strings) = record.data.split_at_checked(6 * record.instance)?;
        for item in properties.as_chunks::<6>().0 {
            let code = short(item, 0).ok()?;
            let val = long(item, 2).ok()?;
            let extra = if code & 0x8000 != 0 {
                let (part, next) = strings.split_at_checked(val)?;
                strings = next;
                part
            } else {
                &[]
            };
            match code & 0x3fff {
                k @ 256..=259 if val <= 65536 => {
                    let index = [1, 3, 0, 2][usize::from(k - 256)];
                    crop[index] = val as f32 / 65536.;
                }
                897 if extra.len() <= 8192 && extra.len().is_multiple_of(2) => {
                    let units = extra.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).take_while(|v| *v != 0);
                    alt = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
                }
                129..=132 if val == 0 => (),
                264..=265 => tone.set(code, val)?,
                899 if !extra.is_empty() => {
                    floating::outline_coordinates(extra)?; // Inline layout does not use the contour.
                }
                385 if val == 0xffffff => (),
                385 if val == 0x1000_0011 => (), // System brush for the picture shape.
                387 if val == 0 => (),
                191 if val & !0x0004_0004 == 0 => (),   // Text geometry on a picture with no associated story.
                831 if val & !0x0010_0010 == 0 => (),   // Relative sizing preference on an inline picture.
                900..=903 if val <= 22 * 914_400 => (), // No wrapping distances for an inline picture.
                911 | 913 if val <= 5 => (),
                912 | 914 if val <= 3 => (),
                1087 if val == 0x0007_0000 => (), // No HTML-specific behavior enabled.
                127 | 260..=262 | 319 | 447 | 511 | 896 | 938 | 959 => (),
                _ => return None,
            }
        }
    }
    let (w, h) = dimensions(bytes, crop)?;
    let mut image = Record::take(&mut tail)?;
    if image.tag == 0xf007 {
        let mut payload = image.data.get(36 + usize::from(*image.data.get(33)?)..)?;
        image = Record::take(&mut payload)?;
        if !payload.is_empty() {
            return None;
        }
    }
    if !tail.is_empty() {
        return None;
    }
    Some((alt, crop, w, h, image, tone.effects()))
}

fn dimensions(bytes: &[u8], crop: [f32; 4]) -> Option<(f32, f32)> {
    let measure = |at, scale, a, b| {
        let original = f32::from(short(bytes, at).ok()?) / 20.;
        let factor = f32::from(short(bytes, scale).ok()?) / 1000.;
        let points = original * factor * (1. - crop[a] - crop[b]);
        (1.0..=3168.).contains(&points).then_some(points)
    };
    let w = measure(28, 32, 0, 2)?;
    let h = measure(30, 34, 1, 3)?;
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn record(tag: u16, body: &[u8]) -> Vec<u8> {
        let mut data = vec![0, 0];
        data.extend_from_slice(&tag.to_le_bytes());
        data.extend_from_slice(&(body.len() as u32).to_le_bytes());
        data.extend_from_slice(body);
        data
    }

    #[test]
    fn named_picture_requires_valid_link_metadata_and_no_local_preview() {
        let mut picf = vec![0; 68];
        picf[4..8].copy_from_slice(&[68, 0, 102, 0]);
        picf[28..36].copy_from_slice(&[200, 0, 100, 0, 232, 3, 232, 3]);
        let path = b"C:\\images\\example.gif";
        picf.push(path.len() as u8);
        picf.extend(path);
        let name = "example.gif\0".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        let mut shape = record(0xf00a, &[0; 8]);
        shape[..2].copy_from_slice(&((75u16 << 4) | 2).to_le_bytes());
        let mut properties = Vec::new();
        properties.extend(0xc105u16.to_le_bytes());
        properties.extend((name.len() as u32).to_le_bytes());
        properties.extend(0x0106u16.to_le_bytes());
        properties.extend(0x0du32.to_le_bytes());
        properties.extend(&name);
        let mut formatting = record(0xf00b, &properties);
        formatting[..2].copy_from_slice(&0x23u16.to_le_bytes());
        shape.extend(formatting);
        picf.extend(record(0xf004, &shape));
        assert!(inspect_uncached_link(&picf).is_some());
        assert!(inspect_uncached_link(&picf[..picf.len() - 1]).is_none());
        picf.extend(record(0xf01e, &[0; 20]));
        assert!(inspect_uncached_link(&picf).is_none());
    }

    fn one_pixel_tiff() -> Vec<u8> {
        let mut tiff = b"II*\0\x08\0\0\0".to_vec();
        let entries: [(u16, u16, u32); 9] = [
            (256, 4, 1), // Width.
            (257, 4, 1), // Height.
            (258, 3, 8), // Bits per sample.
            (259, 3, 1), // Uncompressed.
            (262, 3, 1), // Black at zero.
            (273, 4, 8 + 2 + 9 * 12 + 4),
            (277, 3, 1), // Samples per pixel.
            (278, 4, 1), // Rows per strip.
            (279, 4, 1), // Bytes per strip.
        ];
        tiff.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        tiff.extend([0, 0, 0, 0, 102]);
        tiff
    }

    #[test]
    fn tiff_blip_keeps_placement_and_original_bytes_after_docx_export() {
        let tiff = one_pixel_tiff();
        let mut blip = vec![0; 33];
        blip[32] = 0xff;
        blip.extend(&tiff);
        let mut packet = record(0xf029, &blip);
        packet[..2].copy_from_slice(&(0x6e5u16 << 4).to_le_bytes());
        let mut data = vec![0; 68];
        data[4..8].copy_from_slice(&[68, 0, 100, 0]);
        data[28..36].copy_from_slice(&[200, 0, 100, 0, 232, 3, 232, 3]);
        data.extend(record(0xf004, &record(0xf00a, &[0; 8])));
        data.extend(packet);
        let length = data.len() as u32;
        data[..4].copy_from_slice(&length.to_le_bytes());

        let mut doc = Document::new();
        let mut pictures = Pictures { stream: Some(data), ..Default::default() };
        let mut para = skaf_docs_model::Paragraph::new();
        let image = pictures.read(&[3, 0x6a, 0, 0, 0, 0], &mut doc).unwrap();
        para.push_object(image, &Default::default());
        doc.body = vec![skaf_docs_model::para_block(para)];
        pictures.finish(&mut doc);
        let copy = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
        let [InlineObject::Image { media, w, h, .. }] = copy.body[0].as_para().unwrap().objects.as_slice() else { panic!("missing image") };
        assert_eq!((*w, *h), (10., 5.));
        assert!(media.ends_with(".tiff"));
        let original = &copy.media[media];
        assert_eq!(original.as_slice(), tiff);
    }

    #[test]
    fn tiff_blip_rejects_invalid_headers_and_budget_overruns() {
        let mut payload = [0; 17].to_vec();
        payload.extend(one_pixel_tiff());
        let decode = |bytes: &[u8], quota| Record { tag: 0xf029, instance: 0x6e4, data: bytes }.decode(quota);
        assert_eq!(decode(&payload, payload.len() - 17).unwrap().0, "tiff");
        assert!(decode(&payload, payload.len() - 18).is_none());
        // Huge width is stored inline in the first IFD entry.
        payload[35..39].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&payload, payload.len()).is_none());
        assert!(decode(&payload[..24], payload.len()).is_none());
    }

    #[test]
    fn multiple_references_retain_one_image_and_release_the_data_stream() {
        let mut data = vec![0; 68];
        data[4..8].copy_from_slice(&[68, 0, 100, 0]);
        data[28..36].copy_from_slice(&[200, 0, 100, 0, 232, 3, 232, 3]);
        data.extend(record(0xf004, &record(0xf00a, &[0; 8])));
        let mut image = vec![0; 17];
        image.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        data.extend(record(0xf01e, &image));
        let size = data.len() as u32;
        data[..4].copy_from_slice(&size.to_le_bytes());
        for n in 0..data.len() {
            let bytes = &data[..n];
            let picture = picture_content(bytes).and_then(|mut records| {
                let shape = Record::take(&mut records)?;
                embedded_picture(bytes, shape, records)
            });
            assert!(picture.is_none());
        }
        let mut pictures = Pictures { stream: Some(data), ..Default::default() };
        let location = [3, 0x6a, 0, 0, 0, 0];
        let mut doc = Document::new();
        let first = pictures.read(&location, &mut doc).unwrap();
        assert_eq!(pictures.read(&location, &mut doc), Some(first));
        assert_eq!(pictures.inspected, size as usize);
        pictures.finish(&mut doc);
        assert_eq!(doc.media.len(), 1);
        assert_eq!(doc.media["image1.png"].as_slice(), &image[17..]);
        assert_eq!(Arc::strong_count(&doc.media["image1.png"]), 1);
    }

    #[test]
    fn oversized_or_underdeclared_vector_images_cannot_expand_past_the_budget() {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&[0; 8192]).unwrap();
        let packed = encoder.finish().unwrap();
        let mut bytes = vec![0; 50];
        bytes[44..48].copy_from_slice(&(packed.len() as u32).to_le_bytes());
        bytes[49] = 0xfe;
        bytes.extend(packed);
        let decode = |bytes: &[u8], quota| Record { tag: 0xf01a, instance: 0, data: bytes }.decode(quota).map(|(_, v)| v.len());
        bytes[16..20].copy_from_slice(&8192u32.to_le_bytes());
        assert_eq!(decode(&bytes, 8192), Some(8192));
        assert_eq!(decode(&bytes, 8191), None);
        bytes[16..20].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(decode(&bytes, 8192), None);
        bytes[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode(&bytes, 8192), None);
    }
}
