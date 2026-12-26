//! Picture placement from the Word drawing anchor table and OfficeArt content.
//! Only complete, independently placed pictures can be assembled here.
use super::{MAX_REFERENCES, PictureTone, Record, vector, word_art::WordArt};
use crate::{
    stream::{Source, long, short},
    textboxes::TextboxRef,
};
use skaf_docs_model::{
    InlineObject, TextBody,
    para::{Anchor, Float, FloatAlign, Wrap, WrapText},
    wrap::{MAX_WRAP_POINTS, WRAP_SPACE, WrapPolygon},
};
use std::{collections::BTreeMap, sync::Arc};

pub(super) enum Drawing<'a> {
    // Keep the B-tree compact for documents with many vector anchors.
    Picture(Box<Image<'a>>),
    Vector { object: Box<InlineObject>, textboxes: BTreeMap<usize, Textbox>, images: Vec<(Vec<usize>, Image<'a>)> },
    TextArt { art: Box<WordArt>, size: (f32, f32), placement: Box<Float> },
}

pub(super) struct Textbox {
    pub reference: TextboxRef,
    pub body: TextBody,
    pub path: Vec<usize>,
}

pub(super) struct Image<'a> {
    pub image_index: usize,
    pub blip: Record<'a>,
    pub width: f32,
    pub height: f32,
    pub crop: [f32; 4],
    pub alt: String,
    pub placement: Float,
    pub fx: skaf_docs_model::picfx::PicFx,
    pub object_box: Option<(usize, bool)>,
    pub ole: Option<Arc<skaf_docs_model::graphic::Embedded>>,
}

pub(super) fn read(source: &Source) -> Option<BTreeMap<usize, Drawing<'_>>> {
    if source.legacy() {
        return Some(BTreeMap::new());
    }
    let main = source.record(40).ok()?;
    let headers = source.record(41).ok()?;
    if main.len() <= 4 && headers.len() <= 4 {
        return Some(BTreeMap::new());
    }
    let mut office = source.record(50).ok()?;
    let drawing_group = Record::take(&mut office)?;
    if drawing_group.tag != 0xf000 {
        return None;
    }
    let mut group = drawing_group.data;
    let mut store = None;
    while !group.is_empty() {
        let record = Record::take(&mut group)?;
        match record.tag {
            0xf001 if store.is_none() => store = Some(blips(record, source.word())?),
            0xf00b if empty_drawing_defaults(record) => (),
            0xf006 | 0xf11e => (),
            _ => return None,
        }
    }
    let store = store.unwrap_or_default();
    let mut output = BTreeMap::new();
    let mut seen = [false; 2];
    while !office.is_empty() {
        let (kind, tail) = office.split_first()?;
        let slot = usize::from(*kind);
        if std::mem::replace(seen.get_mut(slot)?, true) {
            return None;
        }
        office = tail;
        let drawing = Record::take(&mut office)?;
        if drawing.tag != 0xf002 {
            return None;
        }
        let (anchors, base, units) =
            if slot == 0 { (main, 0, source.lengths[0]) } else { (headers, source.lengths[0] + source.lengths[1], source.lengths[2]) };
        if anchors.len() > 4 {
            anchored(drawing, &store, anchors, base..base + units, slot != 0, &mut output)?;
        }
    }
    if (!seen[0] && main.len() > 4) || (!seen[1] && headers.len() > 4) {
        return None;
    }
    Some(output)
}

fn anchored<'a>(
    drawing: Record<'a>,
    store: &[Option<Record<'a>>],
    anchors: &[u8],
    story: std::ops::Range<usize>,
    header: bool,
    output: &mut BTreeMap<usize, Drawing<'a>>,
) -> Option<()> {
    let size = anchors.len().checked_sub(4)?;
    if !size.is_multiple_of(30) || size / 30 + output.len() > MAX_REFERENCES {
        return None;
    }
    let count = size / 30;
    let (positions, placements) = anchors.split_at(4 * (count + 1));
    let mut by_id = BTreeMap::new();
    let mut vectors = BTreeMap::new();
    let mut word_art = BTreeMap::new();
    let mut children = drawing.data;
    let mut group_seen = false;
    while !children.is_empty() {
        let record = Record::take(&mut children)?;
        match record.tag {
            0xf008 => (),
            0xf003 if !group_seen => {
                group_seen = true;
                shapes(record.data, &mut by_id, &mut vectors, &mut word_art)?;
            }
            0xf004 if default_background(record.data) => (),
            0xf005 if record.data.is_empty() => (), // No connector rules.
            _ => return None,
        }
    }
    let mut previous = None;
    for (index, placement) in placements.as_chunks::<26>().0.iter().enumerate() {
        let cp = long(positions, index * 4).ok()?;
        if cp >= story.len() || previous.is_some_and(|last| last >= cp) {
            return None;
        }
        previous = Some(cp);
        let cp = story.start + cp;
        let id = long(placement, 0).ok()?;
        // The sentinel describes an inline shape. Its content comes from PICF.
        if id == u32::MAX as usize {
            continue;
        }
        if let Some(art) = word_art.remove(&id) {
            let (width, height, placement) = art.position.place(placement)?;
            output.insert(cp, Drawing::TextArt { art, size: (width, height), placement: Box::new(placement) });
            continue;
        }
        if let Some((mut shape, position)) = vectors.remove(&id) {
            let (w, h, placement) = position.place_with(placement, 9., shape.is_line())?;
            let mut textboxes = BTreeMap::new();
            for slot in std::mem::take(&mut shape.textboxes) {
                let reference = TextboxRef { header, index: slot.index, ordinal: slot.ordinal, shape_id: slot.shape_id, next_shape: slot.next_shape };
                if textboxes.insert(slot.shape_id, Textbox { reference, body: slot.body, path: slot.path }).is_some() {
                    return None;
                }
            }
            let images = std::mem::take(&mut shape.images)
                .into_iter()
                .map(|image| Some((image.path, image.shape.image(store, image.size, Float::default())?)))
                .collect::<Option<_>>()?;
            output.insert(cp, Drawing::Vector { object: Box::new(shape.object(w, h, placement)), textboxes, images });
            continue;
        }
        let shape = by_id.remove(&id)?;
        let (width, height, placement) = shape.position.place_with(placement, 0., false)?;
        let object_box = shape.ole_shape.then_some((id, header));
        let mut image = shape.image(store, (width, height), placement)?;
        image.object_box = object_box;
        output.insert(cp, Drawing::Picture(Box::new(image)));
    }
    if !by_id.is_empty() || !vectors.is_empty() || !word_art.is_empty() {
        return None;
    }
    Some(())
}

fn blips<'a>(mut group: Record<'a>, word: &'a [u8]) -> Option<Vec<Option<Record<'a>>>> {
    let mut output = Vec::new();
    while !group.data.is_empty() && output.len() < MAX_REFERENCES {
        let record = Record::take(&mut group.data)?;
        if record.tag != 0xf007 {
            return None;
        }
        let named_length = usize::from(*record.data.get(33)?);
        let rest = record.data.get(36 + named_length..)?;
        let offset = long(record.data, 28).ok()?;
        // Word leaves stale offsets in unused slots after a fast save.
        // Validate media only when the slot contains a live reference.
        if long(record.data, 24).ok()? == 0 || offset == u32::MAX as usize && rest.is_empty() {
            output.push(None);
            continue;
        }
        let mut source = if rest.is_empty() { word.get(offset..)? } else { rest };
        let image = Record::take(&mut source)?;
        if !rest.is_empty() && !source.is_empty() {
            return None;
        }
        output.push(Some(image));
    }
    group.data.is_empty().then_some(output)
}

#[derive(Default)]
pub(super) struct PictureShape {
    picture: usize,
    crop: [f32; 4],
    rotation: f32,
    flip_h: bool,
    flip_v: bool,
    ole_shape: bool,
    alt: String,
    position: Position,
    tone: PictureTone,
}

impl PictureShape {
    pub fn with_flags(flags: usize) -> Self {
        Self { flip_h: flags & 0x40 != 0, flip_v: flags & 0x80 != 0, ole_shape: flags & 0x10 != 0, ..Self::default() }
    }

    pub fn has_blip(&self) -> bool {
        self.picture != 0
    }

    fn image<'a>(self, store: &[Option<Record<'a>>], (width, height): (f32, f32), mut placement: Float) -> Option<Image<'a>> {
        let image_index = self.picture.checked_sub(1)?;
        let blip = *store.get(image_index)?.as_ref()?;
        (placement.rot, placement.flip_h, placement.flip_v) = (self.rotation, self.flip_h, self.flip_v);
        Some(Image {
            image_index,
            blip,
            width,
            height,
            crop: self.crop,
            alt: self.alt,
            placement,
            fx: self.tone.effects(),
            object_box: None,
            ole: None,
        })
    }
}

fn shapes(
    mut children: &[u8],
    output: &mut BTreeMap<usize, PictureShape>,
    vectors: &mut BTreeMap<usize, (vector::Vector, Position)>,
    word_art: &mut BTreeMap<usize, Box<WordArt>>,
) -> Option<()> {
    // The first shape represents the root group. Nested groups are separate
    // objects with a different coordinate system.
    let root = Record::take(&mut children)?;
    let mut root_data = root.data;
    let coordinate_space = Record::take(&mut root_data)?;
    let root_shape = Record::take(&mut root_data)?;
    if root.tag != 0xf004 || coordinate_space.tag != 0xf009 || root_shape.tag != 0xf00a || !root_data.is_empty() {
        return None;
    }
    let mut label_bytes = 0usize;
    let mut vector_count = 0usize;
    while !children.is_empty() {
        let container = Record::take(&mut children)?;
        if output.len() + word_art.len() + vector_count >= MAX_REFERENCES {
            return None;
        }
        let mut data = container.data;
        let record = Record::take(&mut data)?;
        if container.tag == 0xf004 && record.tag == 0xf00a && WordArt::is_preset(record.instance) {
            let id = long(record.data, 0).ok()?;
            if output.contains_key(&id) || vectors.contains_key(&id) || word_art.insert(id, Box::new(WordArt::decode(container)?)).is_some() {
                return None;
            }
            continue;
        }
        if container.tag == 0xf003 || (container.tag == 0xf004 && record.tag == 0xf00a && record.instance != 75) {
            let (id, shape, position) = vector::parse(container, &mut vector_count)?;
            for picture in &shape.images {
                label_bytes = label_bytes.checked_add(picture.shape.alt.len())?;
            }
            if label_bytes > (16 << 20) {
                return None;
            }
            if output.contains_key(&id) || word_art.contains_key(&id) || vectors.insert(id, (shape, position)).is_some() {
                return None;
            }
            continue;
        }
        if container.tag != 0xf004 {
            return None;
        }
        let flags = long(record.data, 4).ok()?;
        if record.tag != 0xf00a || record.instance != 75 || flags & !0x0ad0 != 0 {
            return None;
        }
        let id = long(record.data, 0).ok()?;
        let mut shape = PictureShape::with_flags(flags);
        while !data.is_empty() {
            let record = Record::take(&mut data)?;
            match record.tag {
                0xf00b | 0xf122 => shape.properties(record)?,
                0xf010 | 0xf011 if record.data.len() == 4 => (),
                _ => return None,
            }
        }
        label_bytes = label_bytes.checked_add(shape.alt.len())?;
        if label_bytes > (16 << 20)
            || shape.picture == 0
            || vectors.contains_key(&id)
            || word_art.contains_key(&id)
            || output.insert(id, shape).is_some()
        {
            return None;
        }
    }
    Some(())
}

fn default_background(mut data: &[u8]) -> bool {
    // The Office default page background carries no visible drawing.
    let Some(shape) = Record::take(&mut data) else { return false };
    let Some(properties) = Record::take(&mut data) else { return false };
    let Some(end) = Record::take(&mut data) else { return false };
    shape.tag == 0xf00a
        && (matches!(long(shape.data, 4), Ok(0xe00)) || libreoffice_background(shape, properties))
        && properties.tag == 0xf00b
        && properties.data.len() == properties.instance * 6
        && properties.data.as_chunks::<6>().0.iter().all(|item| {
            matches!(
                (short(item, 0), long(item, 2)),
                // System page color, default shadow color, no explicit border,
                // default background wrapping and non-printing page geometry.
                (Ok(448), Ok(0x08000001))
                    | (Ok(385), Ok(0x00ffffff))
                    | (Ok(447), Ok(0x100000 | 0x100010))
                    | (Ok(387), Ok(0 | 0x10000))
                    | (Ok(459), Ok(0))
                    | (Ok(511), Ok(0x80008 | 0x80000))
                    | (Ok(513), Ok(0 | 0x08000002))
                    | (Ok(772), Ok(9))
                    | (Ok(831), Ok(0x10001))
            )
        })
        && end.tag == 0xf011
        && data.is_empty()
}

fn empty_drawing_defaults(record: Record<'_>) -> bool {
    let length = record.data.len();
    // Some fast-saved files use the property payload length here.
    // Accept that variant only for complete, recognized defaults.
    length.is_multiple_of(6)
        && (record.instance == length / 6 || record.instance == length)
        && record.data.as_chunks::<6>().0.iter().all(|row| {
            // Default text insets and flow, standard colors in monochrome,
            // opaque white fill, and missing background and outline BLIPs.
            matches!(
                (short(row, 0), long(row, 2)),
                (Ok(0x81 | 0x83), Ok(91_440))
                    | (Ok(0x82 | 0x84), Ok(45_720))
                    | (Ok(0x85 | 0x87..=0x89 | 0x180 | 0x4186 | 0x41c5), Ok(0))
                    | (Ok(0xbf), Ok(0x000f_0000))
                    | (Ok(0x10c), Ok(0x1000_00f4))
                | (Ok(0x10d | 0x10e | 0x185 | 0x1c3 | 0x203), Ok(0x2000_0000))
                | (Ok(0x181 | 0x183 | 0x1c2), Ok(0x00ff_ffff))
                | (Ok(0x182 | 0x184 | 0x1c1 | 0x204 | 0x209 | 0x20c), Ok(0x10000))
                | (Ok(0x188..=0x196 | 0x198..=0x19b | 0xc187 | 0xc197), Ok(0))
                | (Ok(0x19c), Ok(0x4000_0003))
                | (Ok(0x1bf), Ok(0x001e_000c))
                | (Ok(0x1c0 | 0x1c4 | 0x1c7..=0x1ca | 0x1cd..=0x1ce | 0xc1c6 | 0xc1cf), Ok(0))
                | (Ok(0x1cb), Ok(0x2535))
                | (Ok(0x1cc), Ok(0x80000))
                | (Ok(0x1d7), Ok(2))
                | (Ok(0x1ff), Ok(0x000e_0006))
                | (Ok(0x200 | 0x207..=0x208 | 0x20a..=0x20b | 0x20d..=0x20e | 0x210..=0x211), Ok(0))
                | (Ok(0x201), Ok(0x808080))
                | (Ok(0x202), Ok(0xcbcbcb))
                | (Ok(0x205 | 0x206), Ok(0x6338))
                | (Ok(0x20f), Ok(0x100))
                | (Ok(0x23f), Ok(0x0003_0000))
                | (Ok(0x304), Ok(1))
                | (Ok(0x341), Ok(0x129a8))
                | (Ok(0x342 | 0x345 | 0x385 | 0x387), Ok(0))
                | (Ok(0x343), Ok(3))
                | (Ok(0x344 | 0x384 | 0x386), Ok(0x1be7c))
                | (Ok(0x37f), Ok(0x000f_0000))
            )
        })
}

fn libreoffice_background(shape: Record<'_>, props: Record<'_>) -> bool {
    shape.instance == 1
        && matches!(long(shape.data, 4), Ok(0x0a00))
        && props.data.as_chunks::<6>().0.iter().any(|item| matches!((short(item, 0), long(item, 2)), (Ok(448), Ok(0x08000001))))
}

impl PictureShape {
    pub fn properties(&mut self, record: Record<'_>) -> Option<()> {
        let shape = self;
        let (items, mut payload) = record.data.split_at_checked(record.instance * 6)?;
        for item in items.as_chunks::<6>().0 {
            let opcode = short(item, 0).ok()?;
            let value = long(item, 2).ok()?;
            let extra = if opcode & 0x8000 != 0 {
                let (next, rest) = payload.split_at_checked(value)?;
                payload = rest;
                next
            } else {
                &[]
            };
            match opcode & 0x3fff {
                4 if extra.is_empty() => shape.rotation = (value as i32) as f32 / 65_536.,
                // Preserve the picture when Word sets edit-only aspect ratio locking.
                127 if value & (value >> 16) & 0x37b == 0 => (),
                260 if opcode & 0xc000 == 0x4000 => shape.picture = value,
                // Name and hyperlink policy do not replace the embedded BLIP.
                261 => {
                    super::picture_name(extra)?;
                }
                262 if value & !0x1f == 0 => (),
                264..=265 => shape.tone.set(opcode, value)?,
                267 => (),                              // OLE ownership belongs to the enclosing Word field.
                138 if value != 0 => (),                // No textbox story belongs to a picture shape.
                191 if value & !0x0004_0004 == 0 => (), // No text geometry to lay out in a picture.
                kind @ 256..=259 if value <= 65536 => shape.crop[[1, 3, 0, 2][usize::from(kind - 256)]] = value as f32 / 65536.,
                896 | 897 if extra.len() <= 8192 && extra.len().is_multiple_of(2) => {
                    let units = extra.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).take_while(|n| *n != 0);
                    let text = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
                    if opcode & 0x3fff == 897 || shape.alt.is_empty() {
                        shape.alt = text;
                    }
                }
                320..=323 | 900..=903 | 911..=914 => shape.position.property(opcode, value)?,
                899 if !extra.is_empty() => shape.position.outline(extra)?,
                319 if value & (value >> 16) & 0x06 == 0 => (), // No monochrome conversion.
                344 if value == 0 => (),                        // No custom connection sites.
                383 => (),                                      // Picture rendering comes from the embedded BLIP.
                129..=132 | 899 if value == 0 => (),
                387 if matches!(value, 0 | 0x10000) => (),
                385 if matches!(value, 0xffffff | 0x1000_0011) => (),
                447 if matches!(value, 0x10_0000 | 0x10_0010 | 0x11_0000 | 0x11_0001 | 0x1f_000c | 0x60_0000) => (),
                511 if value == 0x80000 => (),
                831 if value & (value >> 16) & 0x301 == 0 => {
                    (shape.flip_h, shape.flip_v) = shape_flips(value, shape.flip_h, shape.flip_v);
                }
                959 => shape.position.group_flags = value as u32,
                1343 if value & !0x0001_0000 == 0 => (), // No diagram formatting or pseudo-inline placement.
                _ => return None,
            }
        }
        payload.is_empty().then_some(())
    }
}

pub(super) fn shape_flips(value: usize, horizontal: bool, vertical: bool) -> (bool, bool) {
    let override_flag = |mask: usize, original| if value & (mask << 16) != 0 { value & mask != 0 } else { original };
    (override_flag(0x80, horizontal), override_flag(0x40, vertical))
}

#[derive(Default)]
pub(super) struct Position {
    x: Option<FloatAlign>,
    y: Option<FloatAlign>,
    x_from: Option<Anchor>,
    y_from: Option<Anchor>,
    distances: [Option<f32>; 4],
    geometry: [Option<i32>; 4],
    outline: Option<Vec<[i32; 2]>>,
    group_flags: u32,
}

impl Position {
    pub fn property(&mut self, opcode: u16, value: usize) -> Option<()> {
        match opcode {
            320..=323 => self.geometry[usize::from(opcode - 320)] = Some(value as i32),
            900..=903 if value <= 22 * 914_400 => self.distances[usize::from(opcode - 900)] = Some(value as f32 / 12_700.),
            911 => self.x = align(value)?,
            912 => self.x_from = Some(relative(value, false)?),
            913 => self.y = align(value)?,
            914 => self.y_from = Some(relative(value, true)?),
            _ => return None,
        }
        Some(())
    }

    pub fn outline(&mut self, bytes: &[u8]) -> Option<()> {
        self.outline = Some(
            outline_coordinates(bytes)?
                .iter()
                .map(|entry| {
                    let [a, b, c, d, e, f, g, h] = *entry;
                    [i32::from_le_bytes([a, b, c, d]), i32::from_le_bytes([e, f, g, h])]
                })
                .collect(),
        );
        Some(())
    }

    fn place(&self, bytes: &[u8]) -> Option<(f32, f32, Float)> {
        self.place_with(bytes, 9., false)
    }

    fn place_with(&self, bytes: &[u8], default_distance: f32, line: bool) -> Option<(f32, f32, Float)> {
        let (w, h, mut float) = positioned(bytes, self.x, self.y, self.x_from, self.y_from, line)?;
        let [left, top, right, bottom] = self.distances;
        let (left, right) = (left.unwrap_or(default_distance), right.unwrap_or(default_distance));
        if left != right {
            return None;
        }
        float.dist = left;
        float.dist_top = top.unwrap_or(0.);
        float.dist_bottom = bottom.unwrap_or(0.);
        let flags = self.group_flags;
        let enabled = |bit: u32| (flags >> (16 + bit) & 1 != 0).then_some(flags >> bit & 1 != 0);
        float.hidden = enabled(1).unwrap_or(false);
        float.avoid_overlap = !enabled(9).unwrap_or(true);
        float.outside_cell = !enabled(15).unwrap_or(true);
        // Word retains the old contour after switching to square wrap.
        // Only the tight and through modes can use or emit this geometry.
        if let Some(points) = &self.outline
            && matches!(float.wrap, Wrap::Tight | Wrap::Through)
        {
            let [left, top, right, bottom] = self.geometry;
            let (left, top) = (i64::from(left.unwrap_or(0)), i64::from(top.unwrap_or(0)));
            let width = i64::from(right.unwrap_or(WRAP_SPACE)) - left;
            let height = i64::from(bottom.unwrap_or(WRAP_SPACE)) - top;
            if width <= 0 || height <= 0 {
                return None;
            }
            let scaled = points
                .iter()
                .map(|&[x, y]| ((i64::from(x) - left) * i64::from(WRAP_SPACE) / width, (i64::from(y) - top) * i64::from(WRAP_SPACE) / height));
            float.wrap_polygon = Some(Arc::new(WrapPolygon::new(enabled(6).unwrap_or(false), scaled)?));
        }
        Some((w, h, float))
    }
}

pub(super) fn outline_coordinates(bytes: &[u8]) -> Option<&[[u8; 8]]> {
    let count = usize::from(short(bytes, 0).ok()?);
    let allocated = usize::from(short(bytes, 2).ok()?);
    let size = short(bytes, 4).ok()?;
    let bytes = bytes.get(6..)?;
    if size != 8 || !(3..=MAX_WRAP_POINTS).contains(&count) || count > allocated || bytes.len() != count * 8 {
        return None;
    }
    Some(bytes.as_chunks().0)
}

fn align(value: usize) -> Option<Option<FloatAlign>> {
    Some(match value {
        0 => None,
        1 => Some(FloatAlign::Start),
        2 => Some(FloatAlign::Center),
        3 => Some(FloatAlign::End),
        4 => Some(FloatAlign::Inside),
        5 => Some(FloatAlign::Outside),
        _ => return None,
    })
}

fn relative(value: usize, vertical: bool) -> Option<Anchor> {
    Some(match (value, vertical) {
        (0, _) => Anchor::Margin,
        (1, _) => Anchor::Page,
        (2, false) => Anchor::Column,
        (2, true) => Anchor::Paragraph,
        (3, false) => Anchor::Character,
        (3, true) => Anchor::Line,
        _ => return None,
    })
}

fn positioned(
    bytes: &[u8],
    h_align: Option<FloatAlign>,
    v_align: Option<FloatAlign>,
    h_rel: Option<Anchor>,
    v_rel: Option<Anchor>,
    line: bool,
) -> Option<(f32, f32, Float)> {
    let point = |offset| Some(i64::from(long(bytes, offset).ok()? as i32));
    let (left, top, right, bottom) = (point(4)?, point(8)?, point(12)?, point(16)?);
    let (x, y) = (left as f32 / 20., top as f32 / 20.);
    let (width, height) = ((right - left) as f32 / 20., (bottom - top) as f32 / 20.);
    let minimum = if line { 0. } else { 1. };
    if !(minimum..=3168.).contains(&width) || !(minimum..=3168.).contains(&height) || width.max(height) < 1. || x.abs().max(y.abs()) > 3168. {
        return None;
    }
    let flags = short(bytes, 20).ok()?;
    let wrap = match (flags >> 5) & 15 {
        0 | 2 => Wrap::Square,
        1 => Wrap::TopAndBottom,
        3 if flags & 0x4000 == 0 => Wrap::InFrontOfText,
        3 => Wrap::BehindText,
        4 => Wrap::Tight,
        5 => Wrap::Through,
        _ => return None,
    };
    let wrap_text = match (wrap, (flags >> 9) & 15) {
        (Wrap::TopAndBottom | Wrap::InFrontOfText | Wrap::BehindText, _) | (_, 0) => WrapText::BothSides,
        (_, 1) => WrapText::Left,
        (_, 2) => WrapText::Right,
        (_, 3) => WrapText::Largest,
        _ => return None,
    };
    let relative_x = match (flags >> 1) & 3 {
        0 => Anchor::Margin,
        1 => Anchor::Page,
        2 => Anchor::Column,
        _ => return None,
    };
    let relative_y = match (flags >> 3) & 3 {
        0 => Anchor::Margin,
        1 => Anchor::Page,
        2 => Anchor::Paragraph,
        _ => return None,
    };
    Some((
        width,
        height,
        Float { wrap, wrap_text, h_rel: h_rel.unwrap_or(relative_x), v_rel: v_rel.unwrap_or(relative_y), x, y, h_align, v_align, ..Float::default() },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_picture_uses_twips_for_size_and_signed_placement() {
        let mut spa = [0; 26];
        for (offset, value) in [(4, -40i32), (8, 200), (12, 960), (16, 1600)] {
            spa[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let flags = (2u16 << 1) | (2 << 3) | (2 << 5);
        spa[20..22].copy_from_slice(&flags.to_le_bytes());
        let (width, height, placement) = positioned(&spa, Some(FloatAlign::Center), None, None, None, false).unwrap();
        assert_eq!((width, height), (50., 70.));
        assert_eq!((placement.x, placement.y), (-2., 10.));
        assert_eq!((placement.h_rel, placement.v_rel, placement.wrap), (Anchor::Column, Anchor::Paragraph, Wrap::Square));
        assert_eq!(placement.h_align, Some(FloatAlign::Center));
        assert!(positioned(&spa[..20], None, None, None, None, false).is_none());

        spa[12..16].copy_from_slice(&(-50i32).to_le_bytes());
        assert!(positioned(&spa, None, None, None, None, false).is_none());
    }

    #[test]
    fn placement_preserves_contour_wrapping_and_side() {
        let mut spa = [0; 26];
        spa[12..16].copy_from_slice(&1200i32.to_le_bytes());
        spa[16..20].copy_from_slice(&2000i32.to_le_bytes());
        for (wr, wrk, wrap, side) in
            [(4u16, 1u16, Wrap::Tight, WrapText::Left), (5, 3, Wrap::Through, WrapText::Largest), (1, 15, Wrap::TopAndBottom, WrapText::BothSides)]
        {
            spa[20..22].copy_from_slice(&((wr << 5) | (wrk << 9)).to_le_bytes());
            let (_, _, float) = positioned(&spa, None, None, None, None, false).unwrap();
            assert_eq!((float.wrap, float.wrap_text), (wrap, side));
        }
    }

    #[test]
    fn horizontal_line_keeps_its_zero_height() {
        let mut spa = [0; 26];
        spa[12..16].copy_from_slice(&200i32.to_le_bytes());
        let (width, height, _) = positioned(&spa, None, None, None, None, true).unwrap();
        assert_eq!((width, height), (10., 0.));
        assert!(positioned(&spa, None, None, None, None, false).is_none());
    }

    #[test]
    fn contour_uses_shape_coordinates_and_rejects_truncated_arrays() {
        let mut bytes = [3u16, 8, 8].into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        for coordinate in [100i32, 200, 300, 200, 150, 600] {
            bytes.extend(coordinate.to_le_bytes());
        }
        let mut position = Position { geometry: [Some(100), Some(200), Some(300), Some(600)], ..Default::default() };
        assert!(position.outline(&bytes[..bytes.len() - 1]).is_none());
        position.outline(&bytes).unwrap();
        let mut spa = [0; 26];
        spa[12..16].copy_from_slice(&1200i32.to_le_bytes());
        spa[16..20].copy_from_slice(&2000i32.to_le_bytes());
        assert!(position.place(&spa).unwrap().2.wrap_polygon.is_none());
        spa[20..22].copy_from_slice(&(4u16 << 5).to_le_bytes());
        let (_, _, float) = position.place(&spa).unwrap();
        assert_eq!(float.wrap_polygon.unwrap().points, [[0, 0], [WRAP_SPACE, 0], [WRAP_SPACE / 4, WRAP_SPACE]]);
    }
}
