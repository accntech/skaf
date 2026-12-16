//! Image resampling and recompression.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_pdf::cos::content::{Matrix, Pieces};
use std::sync::atomic::{AtomicU64, Ordering};

use craft_pdf::cos::{DecodeBudget, Dict, Document, ImageBudget, ObjRef, Object, Stream};

use crate::predict::{self, FlatePredictor, Layout};
use crate::{Compression, ImageSettings, MonoCompression, MonoSettings, OptimizeError, Report, Settings, Stage};

pub(crate) const MAX_PIXELS: u64 = 80_000_000;

fn one_bit_bytes(width: u64, height: u64) -> u64 {
    width.div_ceil(8).saturating_mul(height)
}

const MAX_PAGE_ANCESTORS: usize = 64;
const MAX_FORM_DEPTH: usize = 12;
const MAX_REWALKS: usize = 100_000;
const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

pub(crate) fn page_resources(doc: &Document, page: ObjRef) -> Option<Dict> {
    resource_owner(doc, page).map(|(node, resources)| resources.resolve(doc, node).0)
}

fn resource_owner(doc: &Document, page: ObjRef) -> Option<(ObjRef, Resource)> {
    let mut current = page;
    for _ in 0..MAX_PAGE_ANCESTORS {
        let object = doc.get(current);
        let dictionary = object.as_dict()?;
        if let Some(value) = dictionary.get(b"Resources") {
            return Some((current, Resource::of(value)));
        }
        current = dictionary.reference(b"Parent")?;
    }
    None
}

/// Join the segments of a content stream using the parser's segment boundary rules.
pub(crate) fn content_bytes(doc: &Document, contents: &Object, budget: &mut DecodeBudget) -> Option<Vec<u8>> {
    let mut pieces = Vec::new();
    for decoded in budget.decode_contents_with_damage(doc, contents) {
        let (bytes, false) = decoded.ok()? else { return None };
        pieces.push(bytes);
    }
    if pieces.len() == 1 {
        let mut only = pieces.pop()?;
        only.push(b' ');
        return Some(only);
    }
    Some(Pieces::join(&pieces).data().to_vec())
}

enum Resource {
    Direct(Dict),
    Indirect(ObjRef),
}

impl Resource {
    fn of(value: &Object) -> Self {
        match value {
            Object::Ref(reference) => Self::Indirect(*reference),
            _ => Self::Direct(value.as_dict().cloned().unwrap_or_default()),
        }
    }

    fn resolve(self, doc: &Document, owner: ObjRef) -> (Dict, ObjRef) {
        match self {
            Self::Direct(dictionary) => (dictionary, owner),
            Self::Indirect(reference) => (doc.resolve(&Object::Ref(reference)).as_dict().cloned().unwrap_or_default(), reference),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ImageMeasurement {
    /// Minimum pixels per inch across placements, NaN for invalid placements, or infinity if the walk was incomplete.
    pub ppi: f64,
    /// Each pixel dimension, or zero when it falls outside the supported range.
    pub pixels: [u32; 2],
    /// Displayed axis lengths in physical points.
    pub size_pt: [f64; 2],
    /// Whether the selected placement is inside a Form XObject.
    pub in_form: bool,
    /// Number of additional Form placements whose geometry could not be measured.
    pub unmeasurable: usize,
}

#[derive(Default)]
struct Read {
    roots: HashSet<u32>,
    // Count each distinct dictionary key exactly once, even if its resource context recurs.
    links: HashMap<(u32, u32), HashSet<ResourceKey>>,
}

#[derive(Hash, PartialEq, Eq)]
enum ResourceKey {
    Resources,
    XObject,
    Name(Vec<u8>),
}

impl Read {
    fn link(&mut self, holder: ObjRef, target: ObjRef, key: ResourceKey) {
        self.links.entry((holder.num, target.num)).or_default().insert(key);
    }
}

#[derive(Clone)]
struct DrawingResources {
    xobjects: Arc<Dict>,
    defaults: bool,
}

struct PageWalk<'a> {
    doc: &'a Document,
    report_invalid: bool,
    complete: bool,
    measurement: HashMap<ObjRef, ImageMeasurement>,
    remapped: HashSet<u32>,
    read: Read,
    resources: HashMap<ObjRef, DrawingResources>,
    active: Vec<ObjRef>,
    scales: HashSet<(ObjRef, [u64; 4], bool)>,
    forms: HashSet<ObjRef>,
    repeat_count: usize,
}

impl PageWalk<'_> {
    fn scope(&mut self, owner: ObjRef, resource: Resource) -> DrawingResources {
        let holder = match &resource {
            Resource::Indirect(target) => {
                self.read.link(owner, *target, ResourceKey::Resources);
                *target
            }
            Resource::Direct(_) => owner,
        };
        if let Some(scope) = self.resources.get(&holder) {
            return scope.clone();
        }
        let (dictionary, _) = resource.resolve(self.doc, owner);
        let defaults = dictionary
            .get(b"ColorSpace")
            .map(|object| self.doc.resolve(object))
            .as_deref()
            .and_then(Object::as_dict)
            .is_some_and(|spaces| spaces.contains(b"DefaultGray") || spaces.contains(b"DefaultRGB"));
        let (xobjects, xholder) = dictionary.get(b"XObject").map_or_else(
            || (Dict::new(), holder),
            |value| {
                if let Some(target) = value.as_ref() {
                    self.read.link(holder, target, ResourceKey::XObject);
                }
                Resource::of(value).resolve(self.doc, holder)
            },
        );
        let scope = DrawingResources { xobjects: Arc::new(xobjects), defaults };
        self.register_images(&scope, xholder);
        self.resources.insert(holder, scope.clone());
        scope
    }

    fn register_images(&mut self, scope: &DrawingResources, xholder: ObjRef) {
        for (name, value) in scope.xobjects.iter() {
            if let Some(target) = value.as_ref() {
                self.read.link(xholder, target, ResourceKey::Name(name.to_vec()));
                if scope.defaults {
                    self.remapped.insert(target.num);
                }
            }
        }
    }

    fn ancestors(&mut self, mut node: ObjRef) {
        for _ in 0..MAX_PAGE_ANCESTORS {
            if !self.read.roots.insert(node.num) {
                break;
            }
            let object = self.doc.get(node);
            let Some(dictionary) = object.as_dict() else { break };
            if let Some(value) = dictionary.get(b"Resources") {
                self.scope(node, Resource::of(value));
            }
            let Some(parent) = dictionary.reference(b"Parent") else { break };
            node = parent;
        }
    }

    fn measure(&mut self, image: ObjRef, stream: &Stream, transform: Matrix) {
        let [a, b, c, d, ..] = transform.0;
        let size_pt = [a.hypot(b), c.hypot(d)];
        let dimensions = [stream.dict.int(b"Width").unwrap_or_default(), stream.dict.int(b"Height").unwrap_or_default()];
        let measurable = dimensions.iter().all(|&value| value > 0) && size_pt.iter().all(|&size| size > 1e-6);
        let ppi = (dimensions[0] as f64 / (size_pt[0] / 72.0)).min(dimensions[1] as f64 / (size_pt[1] / 72.0));
        let in_form = !self.active.is_empty();
        let current =
            ImageMeasurement { ppi, pixels: dimensions.map(|value| value.try_into().unwrap_or_default()), size_pt, in_form, unmeasurable: 0 };

        if self.report_invalid && (!measurable || !ppi.is_finite() || size_pt.iter().any(|size| !size.is_finite())) {
            let prior = self.measurement.entry(image).or_insert(ImageMeasurement { ppi: f64::NAN, ..current });
            prior.unmeasurable = prior.unmeasurable.saturating_add(usize::from(in_form));
        } else if measurable {
            let prior = self.measurement.entry(image).or_insert(current);
            if current.ppi < prior.ppi || (self.report_invalid && !prior.ppi.is_finite()) {
                *prior = ImageMeasurement { unmeasurable: prior.unmeasurable, ..current };
            }
        }
    }

    fn content(&mut self, data: &[u8], scope: &DrawingResources, mut transform: Matrix, inherited_default: bool, budget: &mut DecodeBudget) {
        let defaults = scope.defaults || inherited_default;
        if defaults && !scope.defaults {
            self.remapped.extend(scope.xobjects.iter().filter_map(|(_, value)| value.as_ref().map(|target| target.num)));
        }
        let mut saved = Vec::new();
        for operation in craft_pdf::cos::content::parse(data).ops {
            match operation.op.as_slice() {
                b"q" => saved.push(transform),
                b"Q" => {
                    if let Some(previous) = saved.pop() {
                        transform = previous;
                    }
                }
                b"cm" => {
                    if let Some(matrix) = Matrix::from_operands(&operation.operands) {
                        transform = matrix.then(&transform);
                    }
                }
                b"Do" => {
                    let Some(reference) = operation.name(0).and_then(|name| scope.xobjects.reference(name)) else { continue };
                    let object = self.doc.get(reference);
                    let Object::Stream(stream) = &*object else { continue };
                    match stream.dict.name(b"Subtype") {
                        Some(b"Image") => self.measure(reference, stream, transform),
                        Some(b"Form") => self.form(reference, stream, scope, transform, defaults, budget),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn form(
        &mut self,
        reference: ObjRef,
        stream: &Stream,
        inherited: &DrawingResources,
        placement: Matrix,
        defaults: bool,
        budget: &mut DecodeBudget,
    ) {
        if self.active.contains(&reference) {
            return;
        }
        if self.active.len() == MAX_FORM_DEPTH {
            self.complete = false;
            return;
        }
        let transform = stream
            .dict
            .get(b"Matrix")
            .map(|value| self.doc.resolve(value))
            .as_deref()
            .and_then(Object::as_array)
            .and_then(|entries| Matrix::from_operands(entries))
            .unwrap_or(IDENTITY)
            .then(&placement);
        let own = stream.dict.get(b"Resources").filter(|value| self.doc.resolve(value).as_dict().is_some());
        if own.is_some() {
            let [a, b, c, d, ..] = transform.0;
            let basis = [a, b, c, d].map(f64::to_bits);
            if !self.scales.insert((reference, basis, defaults)) {
                return;
            }
        }
        if !self.forms.insert(reference) {
            self.repeat_count += 1;
            if self.repeat_count > MAX_REWALKS {
                self.complete = false;
                return;
            }
        }
        if !budget.enter_form() {
            self.complete = false;
            return;
        }
        let Ok((data, false)) = budget.decode_with_damage(self.doc, stream, usize::MAX) else {
            self.complete = false;
            return;
        };
        self.active.push(reference);
        if let Some(value) = own {
            let scope = self.scope(reference, Resource::of(value));
            self.content(&data, &scope, transform, defaults, budget);
        } else {
            self.content(&data, inherited, transform, defaults, budget);
        }
        self.active.pop();
    }
}

pub fn effective_resolutions(doc: &Document, pages: &[ObjRef]) -> HashMap<ObjRef, f64> {
    match walk_pages(doc, pages, false, &mut |_| true) {
        Ok((placements, _, _)) => placements.into_iter().map(|(reference, value)| (reference, value.ppi)).collect(),
        Err(_) => HashMap::new(),
    }
}

pub fn image_measurements(doc: &Document, pages: &[ObjRef]) -> HashMap<ObjRef, ImageMeasurement> {
    walk_pages(doc, pages, true, &mut |_| true).map(|(placements, _, _)| placements).unwrap_or_default()
}

type PagesWalked = (HashMap<ObjRef, ImageMeasurement>, HashSet<u32>, Read);

fn walk_pages(doc: &Document, pages: &[ObjRef], reporting: bool, tick: &mut dyn FnMut(usize) -> bool) -> Result<PagesWalked, OptimizeError> {
    let mut walk = PageWalk {
        doc,
        report_invalid: reporting,
        complete: true,
        measurement: HashMap::new(),
        remapped: HashSet::new(),
        read: Read::default(),
        resources: HashMap::new(),
        active: Vec::new(),
        scales: HashSet::new(),
        forms: HashSet::new(),
        repeat_count: 0,
    };
    for (index, &reference) in pages.iter().enumerate() {
        if !tick(index) {
            return Err(OptimizeError::Cancelled);
        }
        let object = doc.get(reference);
        let Some(dictionary) = object.as_dict() else { continue };
        walk.ancestors(reference);
        let Some(contents) = dictionary.get(b"Contents") else { continue };
        let mut budget = DecodeBudget::page();
        let Some(data) = content_bytes(doc, contents, &mut budget) else {
            walk.complete = false;
            continue;
        };
        let scope = resource_owner(doc, reference)
            .map(|(owner, resources)| walk.scope(owner, resources))
            .unwrap_or_else(|| DrawingResources { xobjects: Arc::new(Dict::new()), defaults: false });
        let page = baya_pdf_model::Page { obj: reference, dict: dictionary.clone() };
        let unit = page.user_unit(doc);
        walk.content(&data, &scope, Matrix([unit, 0.0, 0.0, unit, 0.0, 0.0]), false, &mut budget);
    }
    if !walk.complete {
        for (&reference, value) in &mut walk.measurement {
            value.ppi = f64::INFINITY;
            walk.remapped.insert(reference.num);
        }
    }
    Ok((walk.measurement, walk.remapped, walk.read))
}

fn device_rgb(doc: &Document, reference: ObjRef) -> bool {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return false };
    if stream.dict.int(b"BitsPerComponent") != Some(8) {
        return false;
    }
    let Some(space) = stream.dict.get(b"ColorSpace").map(|value| doc.resolve(value)) else { return false };
    if !matches!(space.as_name(), Some(b"DeviceRGB" | b"RGB")) {
        return false;
    }
    use craft_pdf::filters::Filter;
    stream.filters().iter().all(|(filter, _)| !matches!(filter, Filter::Dct | Filter::Jpx | Filter::Jbig2))
}

fn indexed(doc: &Document, reference: ObjRef) -> bool {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return false };
    stream
        .dict
        .get(b"ColorSpace")
        .map(|value| doc.resolve(value))
        .as_deref()
        .and_then(Object::as_array)
        .and_then(|items| family(doc, items))
        .is_some_and(|value| value.as_name() == Some(b"Indexed"))
}

fn family(doc: &Document, items: &[Object]) -> Option<Arc<Object>> {
    Some(doc.resolve(items.first()?))
}

fn each_ref(object: &Object, mut visit: impl FnMut(ObjRef)) {
    let mut children = vec![object];
    while let Some(value) = children.pop() {
        if let Some(reference) = value.as_ref() {
            visit(reference);
        } else if let Some(dictionary) = value.as_dict() {
            children.extend(dictionary.iter().map(|(_, value)| value));
        } else if let Some(items) = value.as_array() {
            children.extend(items);
        }
    }
}

/// Compare the resource graph traversed during placement measurement against the reachable references.
/// A mismatch taints the target and all measured descendants outside the rooted page tree.
fn used_elsewhere(doc: &Document, images: &HashSet<u32>, read: &Read) -> HashSet<u32> {
    if images.is_empty() {
        return HashSet::new();
    }
    let targets: HashSet<_> = read.links.keys().map(|&(_, target)| target).collect();
    let mut references = HashMap::<(u32, u32), usize>::new();
    let mut seen = HashSet::new();
    let mut pending = Vec::new();
    for (_, value) in doc.trailer().iter() {
        each_ref(value, |reference| {
            if seen.insert(reference.num) {
                pending.push(reference.num);
            }
        });
    }
    while let Some(holder) = pending.pop() {
        let object = doc.get(ObjRef::new(holder, doc.generation(holder)));
        each_ref(&object, |reference| {
            if targets.contains(&reference.num) {
                *references.entry((holder, reference.num)).or_default() += 1;
            }
            if seen.insert(reference.num) {
                pending.push(reference.num);
            }
        });
    }

    let reached: HashSet<_> = references.keys().map(|&(_, target)| target).collect();
    let mut tainted: HashSet<_> = targets.difference(&reached).copied().collect();
    let mut outgoing = HashMap::<u32, Vec<u32>>::new();
    for ((holder, target), count) in references {
        if read.links.get(&(holder, target)).map(HashSet::len) != Some(count) || (!read.roots.contains(&holder) && !reached.contains(&holder)) {
            tainted.insert(target);
        }
        if !read.roots.contains(&holder) {
            outgoing.entry(holder).or_default().push(target);
        }
    }
    pending.extend(tainted.iter().copied());
    while let Some(holder) = pending.pop() {
        for &target in outgoing.get(&holder).into_iter().flatten() {
            if tainted.insert(target) {
                pending.push(target);
            }
        }
    }
    images.iter().copied().filter(|image| !reached.contains(image) || tainted.contains(image)).collect()
}

pub(crate) fn components(doc: &Document, space: &Object) -> Option<usize> {
    let value = doc.resolve(space);
    if let Some(name) = value.as_name() {
        return match name {
            b"DeviceGray" | b"G" => Some(1),
            b"DeviceRGB" | b"RGB" => Some(3),
            _ => None,
        };
    }
    let array = value.as_array()?;
    match array.first()?.as_name()? {
        b"CalGray" => Some(1),
        b"CalRGB" => Some(3),
        b"ICCBased" => match &*doc.resolve(array.get(1)?) {
            Object::Stream(stream) => match stream.dict.int(b"N") {
                Some(count @ (1 | 3)) => Some(count as usize),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn sample_filter(name: &[u8]) -> bool {
    matches!(
        name,
        b"FlateDecode" | b"Fl" | b"LZWDecode" | b"LZW" | b"RunLengthDecode" | b"RL" | b"ASCII85Decode" | b"A85" | b"ASCIIHexDecode" | b"AHx"
    )
}

pub(crate) fn is_dct(stream: &Stream) -> Option<bool> {
    let filter = stream.dict.get(b"Filter");
    let filters = match filter {
        None => return Some(false),
        Some(Object::Array(filters)) => filters.as_slice(),
        Some(filter) => std::slice::from_ref(filter),
    };
    if matches!(filters, [filter] if matches!(filter.as_name(), Some(b"DCTDecode" | b"DCT"))) {
        return Some(true);
    }
    filters.iter().all(|filter| filter.as_name().is_some_and(sample_filter)).then_some(false)
}

#[cfg(test)]
thread_local! {
    /// Pixels decoded, for the tests that keep an image from being decoded for nothing.
    static DECODED_PIXELS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `n` decoded pixels (tests only).
#[inline]
fn count_decoded(_n: u64) {
    #[cfg(test)]
    DECODED_PIXELS.with(|c| c.set(c.get().saturating_add(_n)));
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    width: u32,
    height: u32,
}

impl Size {
    fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    fn from_dict(dict: &Dict) -> Option<Self> {
        Some(Self::new(dict.int(b"Width")?.try_into().ok()?, dict.int(b"Height")?.try_into().ok()?))
    }

    fn pixels(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    fn bytes(self, channels: usize) -> Option<usize> {
        let area = self.pixels();
        (area > 0 && area <= MAX_PIXELS).then_some(())?;
        usize::try_from(area).ok()?.checked_mul(channels)
    }

    fn scale(self, factor: f64) -> Self {
        let axis = |extent| (f64::from(extent) * factor).round().max(1.0) as u32;
        Self::new(axis(self.width), axis(self.height))
    }
}

pub(crate) fn pixels(doc: &Document, stream: &Stream, channels: usize, budget: &mut ImageBudget) -> Option<Vec<u8>> {
    let size = Size::from_dict(&stream.dict)?;
    let expected = size.bytes(channels)?;
    if !is_dct(stream)? {
        let mut data = budget.decode_filters(doc, stream, allowance(expected, size.height)?).ok()?;
        if data.len() < expected {
            return None;
        }
        data.truncate(expected);
        return Some(data);
    }

    let header = JpegHeader::read(&stream.raw)?;
    if header.frame != Some((size, channels)) {
        return None;
    }
    let convert = if channels == 3 {
        let convert = ycc_mode(color_transform(doc, stream)?, header.adobe)?;
        if convert && header.rgb_ids {
            return None;
        }
        convert
    } else {
        false
    };
    if !budget.pay_jpeg(expected.try_into().ok()?, &stream.raw) {
        return None;
    }
    let mut limits = craft_jpeg::Limits::default();
    limits.max_pixels = size.pixels();
    let decoded = craft_jpeg::decode(&stream.raw, &limits, Some(u8::from(convert))).ok()?;
    if Size::new(decoded.width, decoded.height) != size || usize::from(decoded.components) != channels {
        return None;
    }
    let craft_jpeg::Samples::U8(data) = decoded.samples else { return None };
    count_decoded(size.pixels());
    (data.len() == expected).then_some(data)
}

pub(crate) fn allowance(bytes: usize, rows: u32) -> Option<usize> {
    bytes.checked_add(rows.try_into().ok()?)?.checked_mul(3)?.checked_add(4096)
}

fn ycc_mode(pdf: Option<i64>, adobe: Option<u8>) -> Option<bool> {
    let flag = adobe.map_or_else(|| pdf.unwrap_or(1), i64::from);
    if adobe.is_some() && pdf.is_some_and(|transform| transform != flag) {
        return None;
    }
    match flag {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

pub(crate) fn ycc_encoded(doc: &Document, stream: &Stream) -> Option<bool> {
    ycc_mode(color_transform(doc, stream)?, JpegHeader::read(&stream.raw)?.adobe)
}

fn color_transform(doc: &Document, stream: &Stream) -> Option<Option<i64>> {
    let Some(value) = stream.dict.get(b"DecodeParms") else { return Some(None) };
    let resolved = doc.resolve(value);
    let parameters = match (stream.dict.get(b"Filter"), &*resolved) {
        (_, Object::Null) => return Some(None),
        (Some(Object::Name(_)), _) => resolved,
        (Some(Object::Array(_)), Object::Array(items)) if items.len() == 1 => doc.resolve(&items[0]),
        _ => return None,
    };
    if matches!(&*parameters, Object::Null) {
        return Some(None);
    }
    let Object::Dict(dictionary) = &*parameters else { return None };
    match dictionary.get(b"ColorTransform") {
        None => Some(None),
        Some(value) => match &*doc.resolve(value) {
            Object::Int(flag) => Some(Some(*flag)),
            _ => None,
        },
    }
}

const MAX_HEADER_STEPS: usize = 4096;

#[derive(Default)]
struct JpegHeader {
    adobe: Option<u8>,
    rgb_ids: bool,
    frame: Option<(Size, usize)>,
}

impl JpegHeader {
    fn read(data: &[u8]) -> Option<Self> {
        let mut rest = data.strip_prefix(&[0xff, 0xd8])?;
        let mut header = Self::default();
        for _ in 0..MAX_HEADER_STEPS {
            let payload = rest.strip_prefix(&[0xff])?;
            let (&marker, after_marker) = payload.split_first()?;
            rest = match marker {
                0xff => payload,
                0xda | 0xd9 => return Some(header),
                0x01 | 0xd0..=0xd8 => after_marker,
                _ => {
                    let [high, low, ..] = *after_marker else { return None };
                    let length = usize::from(u16::from_be_bytes([high, low]));
                    let full_segment = after_marker.get(..length)?;
                    let fields = full_segment.get(2..)?;
                    header.inspect(marker, fields)?;
                    after_marker.get(length..)?
                }
            };
        }
        None
    }

    fn inspect(&mut self, marker: u8, fields: &[u8]) -> Option<()> {
        if marker == 0xee {
            if let Some(adobe) = fields.strip_prefix(b"Adobe") {
                self.adobe = Some(*adobe.get(6)?);
            }
        } else if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let [_, h1, h2, w1, w2, channels, ..] = *fields else { return None };
            let size = Size::new(u16::from_be_bytes([w1, w2]).into(), u16::from_be_bytes([h1, h2]).into());
            let frame = (size, usize::from(channels));
            if self.frame.is_some_and(|prior| prior != frame) {
                return None;
            }
            self.frame = Some(frame);
            if channels == 3 {
                self.rgb_ids = [(6, b'R'), (9, b'G'), (12, b'B')].into_iter().all(|(offset, name)| fields.get(offset) == Some(&name));
            }
        }
        Some(())
    }
}

pub(crate) fn resample(samples: &[u8], channels: usize, width: u32, height: u32, columns: u32, rows: u32) -> Option<Vec<u8>> {
    resize_samples(samples.to_vec(), channels, Size::new(width, height), Size::new(columns, rows))
}

fn resize_samples(samples: Vec<u8>, channels: usize, source: Size, target: Size) -> Option<Vec<u8>> {
    let required = source.bytes(channels)?;
    target.bytes(channels)?;
    if required != samples.len() {
        return None;
    }
    if source == target {
        return Some(samples);
    }
    match channels {
        1 => Some(resize_image(image::GrayImage::from_raw(source.width, source.height, samples)?, target).into_raw()),
        3 => Some(resize_image(image::RgbImage::from_raw(source.width, source.height, samples)?, target).into_raw()),
        _ => None,
    }
}

fn resize_image<P: image::Pixel<Subpixel = u8> + 'static>(source: image::ImageBuffer<P, Vec<u8>>, target: Size) -> image::ImageBuffer<P, Vec<u8>> {
    use image::imageops::{FilterType::CatmullRom, resize};
    let largest_endpoint = Size::new(source.width(), source.height()).pixels().max(target.pixels());
    let vertical_workspace = Size::new(source.width(), target.height).pixels();
    if vertical_workspace.saturating_mul(4) <= largest_endpoint.saturating_mul(5) {
        return resize(&source, target.width, target.height, CatmullRom);
    }
    let width_first = resize(&source, target.width, source.height(), CatmullRom);
    resize(&width_first, target.width, target.height, CatmullRom)
}

pub(crate) fn jpeg(samples: &[u8], channels: usize, width: u32, height: u32, quality: u8) -> Option<Vec<u8>> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, JpegFormat, encode};
    let layout = match channels {
        1 => ChannelLayout::Gray,
        3 => ChannelLayout::Rgb,
        _ => return None,
    };
    let image = Image::from_u8(width, height, layout, samples.to_vec()).ok()?;
    let encoder = EncodeOptions {
        jpeg_quality: quality.clamp(1, 100),
        jpeg_format: JpegFormat::Optimized,
        embed_icc: false,
        embed_metadata: false,
        ..EncodeOptions::default()
    };
    encode(&image, Format::Jpeg, &encoder).ok()
}

pub(crate) fn decodable(doc: &Document, stream: &Stream) -> Option<bool> {
    let count = components(doc, stream.dict.get(b"ColorSpace")?)?;
    let Some(dct) = is_dct(stream) else { return Some(false) };
    if stream.dict.get(b"Decode").is_some_and(|value| !is_identity_decode(doc, value, count)) {
        return Some(false);
    }
    Some(!dct || count != 3 || ycc_encoded(doc, stream).is_some())
}

pub(crate) fn is_identity_decode(doc: &Document, decode: &Object, count: usize) -> bool {
    let value = doc.resolve(decode);
    value.as_array().is_some_and(|items| {
        items.len() == count.saturating_mul(2) && items.iter().enumerate().all(|(index, item)| doc.resolve(item).as_f64() == Some((index % 2) as f64))
    })
}

fn image_stream(
    old: &Dict,
    samples: &[u8],
    channels: usize,
    (width, height): (u32, u32),
    compression: Compression,
    was_dct: bool,
    predictor: FlatePredictor,
) -> Option<Stream> {
    let mut dictionary = old.clone();
    for key in [b"Filter".as_slice(), b"DecodeParms", b"Decode", b"Length", b"DL"] {
        dictionary.remove(key);
    }
    dictionary.set(b"Width".to_vec(), Object::Int(i64::from(width)));
    dictionary.set(b"Height".to_vec(), Object::Int(i64::from(height)));
    dictionary.set(b"BitsPerComponent".to_vec(), Object::Int(8));

    let quality = match compression {
        Compression::Jpeg(quality) => Some(quality),
        Compression::Retain if was_dct => Some(80),
        _ => None,
    };
    if let Some(quality) = quality {
        dictionary.set(b"Filter".to_vec(), Object::name("DCTDecode"));
        Some(Stream::from_raw(dictionary, jpeg(samples, channels, width, height, quality)?))
    } else {
        let layout = Layout { colors: channels.try_into().ok()?, bpc: 8, columns: width, rows: height };
        Some(predict::flate_image(dictionary, samples, layout, predictor))
    }
}

fn is_stencil(doc: &Document, mask: &Object) -> bool {
    let value = doc.resolve(mask);
    matches!(&*value, Object::Stream(image) if matches!(image.dict.get(b"ImageMask"), Some(Object::Bool(true))))
}

fn process(
    doc: &Document,
    stream: &Stream,
    ppi: f64,
    (settings, predictor): (&ImageSettings, FlatePredictor),
    channels: usize,
    keeps_mask: bool,
    budget: &mut ImageBudget,
) -> Option<(Stream, Option<(ObjRef, Stream)>)> {
    let dictionary = &stream.dict;
    if dictionary.int(b"BitsPerComponent") != Some(8)
        || dictionary.get(b"Decode").is_some_and(|value| !is_identity_decode(doc, value, channels))
        || dictionary.get(b"Mask").is_some_and(|mask| !is_stencil(doc, mask))
        || matches!(dictionary.get(b"ImageMask"), Some(Object::Name(_) | Object::Bool(true)))
    {
        return None;
    }
    let was_dct = is_dct(stream)?;
    let source = Size::from_dict(dictionary)?;
    source.bytes(channels)?;
    let target = if settings.downsample && ppi.is_finite() && ppi > settings.above_ppi && settings.target_ppi.is_finite() && settings.target_ppi > 0.0
    {
        source.scale((settings.target_ppi / ppi).min(1.0))
    } else {
        source
    };
    let recompress = match settings.compression {
        Compression::Jpeg(_) => true,
        Compression::Flate => was_dct || predictor != FlatePredictor::Off,
        Compression::Retain => false,
    };
    if source == target && (!recompress || source.pixels() < 4_096) {
        return None;
    }
    let pixels = resize_samples(pixels(doc, stream, channels, budget)?, channels, source, target)?;
    let mask = resampled_mask(doc, dictionary, source, target, budget)?;
    let shape = (target.width, target.height);
    let encode = |predictor| {
        let colour = image_stream(dictionary, &pixels, channels, shape, settings.compression, was_dct, predictor)?;
        let alpha = match &mask {
            Some((reference, dictionary, samples)) => {
                Some((*reference, image_stream(dictionary, samples, 1, shape, Compression::Flate, false, predictor)?))
            }
            None => None,
        };
        Some((colour, alpha))
    };
    let replacement = encode(predictor)?;
    if smaller(doc, stream, &replacement, keeps_mask)? {
        return Some(replacement);
    }
    if predictor == FlatePredictor::Png
        && (predict::is_predicted(&replacement.0) || replacement.1.as_ref().is_some_and(|(_, alpha)| predict::is_predicted(alpha)))
    {
        let replacement = encode(FlatePredictor::Auto)?;
        smaller(doc, stream, &replacement, keeps_mask)?.then_some(replacement)
    } else {
        None
    }
}

fn resampled_mask(
    doc: &Document,
    dictionary: &Dict,
    source: Size,
    target: Size,
    budget: &mut ImageBudget,
) -> Option<Option<(ObjRef, Dict, Vec<u8>)>> {
    let Some(reference) = dictionary.reference(b"SMask") else { return Some(None) };
    let object = doc.get(reference);
    let Object::Stream(mask) = &*object else { return None };
    if target == source {
        return Some(None);
    }
    let dict = &mask.dict;
    if dict.int(b"BitsPerComponent") != Some(8) || dict.contains(b"Matte") || dict.contains(b"Decode") {
        return None;
    }
    let dimensions = Size::from_dict(dict)?;
    let alpha = resize_samples(pixels(doc, mask, 1, budget)?, 1, dimensions, target)?;
    Some(Some((reference, dict.clone(), alpha)))
}

fn smaller(doc: &Document, source: &Stream, replacement: &(Stream, Option<(ObjRef, Stream)>), keeps_mask: bool) -> Option<bool> {
    let mut before = crate::stored_len(source)?;
    let mut after = crate::stored_len(&replacement.0)?;
    if let Some((reference, mask)) = &replacement.1 {
        after = after.checked_add(crate::stored_len(mask)?)?;
        if !keeps_mask && let Object::Stream(previous) = &*doc.get(*reference) {
            before = before.checked_add(crate::stored_len(previous)?)?;
        }
    }
    Some(after < before)
}

fn one_component(doc: &Document, space: &Object) -> bool {
    let value = doc.resolve(space);
    if matches!(value.as_name(), Some(b"DeviceGray" | b"G")) {
        return true;
    }
    let Some(array) = value.as_array() else { return false };
    let name = family(doc, array);
    let argument = || array.get(1).map(|item| doc.resolve(item));
    match name.as_deref().and_then(Object::as_name) {
        Some(b"CalGray" | b"Separation" | b"Indexed" | b"I") => true,
        Some(b"ICCBased") => matches!(argument().as_deref(), Some(Object::Stream(profile)) if profile.dict.int(b"N") == Some(1)),
        Some(b"DeviceN") => argument().as_deref().and_then(Object::as_array).is_some_and(|inks| inks.len() == 1),
        _ => false,
    }
}

fn fax_code_allowance(width: usize, height: usize) -> Option<usize> {
    let codes = width.checked_mul(height)?.min(MAX_PIXELS.try_into().ok()?);
    codes.checked_add(height.checked_mul(4)?)?.checked_add(4096)
}

fn stencil(dictionary: &Dict) -> bool {
    matches!(dictionary.get(b"ImageMask"), Some(Object::Bool(true)))
}

fn one_bit_as_stored(doc: &Document, dictionary: &Dict) -> bool {
    let depth = dictionary.int(b"BitsPerComponent");
    if stencil(dictionary) && depth.is_none_or(|bits| bits == 1) {
        return true;
    }
    depth == Some(1) && dictionary.get(b"ColorSpace").is_some_and(|space| one_component(doc, space))
}

type Pixel = fn(&[u8]) -> Option<bool>;

struct Packing {
    channels: usize,
    bits: usize,
    sample: Pixel,
    dictionary: Dict,
}

fn decode_array(doc: &Document, dict: &Dict, maximum: usize) -> Option<Option<Vec<f64>>> {
    let Some(raw) = dict.get(b"Decode") else { return Some(None) };
    let array = doc.resolve(raw);
    let entries = array.as_array()?;
    if entries.len() > maximum {
        return None;
    }
    Some(Some(entries.iter().map(|entry| doc.resolve(entry).as_f64()).collect::<Option<_>>()?))
}

fn packing(doc: &Document, original: &Dict, color_remapped: bool) -> Option<Packing> {
    let color_space = original.get(b"ColorSpace")?;
    let space = doc.resolve(color_space);
    let supplied = original.int(b"BitsPerComponent")?;
    let decode = decode_array(doc, original, 6)?;
    let mut dictionary = original.clone();
    dictionary.set(b"BitsPerComponent".to_vec(), Object::Int(1));
    let (channels, bits, sample): (usize, usize, Pixel) =
        if space.as_array().and_then(|entries| family(doc, entries)).is_some_and(|family| matches!(family.as_name(), Some(b"Indexed" | b"I"))) {
            if !matches!(supplied, 2 | 4 | 8) {
                return None;
            }
            if let Some(values) = decode {
                if values != [0.0, f64::from((1u32 << supplied) - 1)] {
                    return None;
                }
                dictionary.remove(b"Decode");
            }
            (1, supplied.try_into().ok()?, |values| match values {
                [0] => Some(false),
                [1] => Some(true),
                _ => None,
            })
        } else if matches!(space.as_name(), Some(b"DeviceRGB" | b"RGB")) && supplied == 8 {
            if color_remapped
                || original.get(b"SMask").is_some_and(|value| matches!(&*doc.resolve(value), Object::Stream(mask) if mask.dict.contains(b"Matte")))
            {
                return None;
            }
            if let Some(values) = decode {
                let &[low, high, a, b, c, d] = values.as_slice() else { return None };
                if [low, high] != [a, b] || [low, high] != [c, d] {
                    return None;
                }
                let number = |value: f64| if value.fract() == 0.0 { Object::Int(value as i64) } else { Object::Real(value) };
                dictionary.set(b"Decode".to_vec(), Object::Array(vec![number(low), number(high)]));
            }
            dictionary.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            (3, 8, |values| match values {
                [0, 0, 0] => Some(false),
                [255, 255, 255] => Some(true),
                _ => None,
            })
        } else if supplied == 8 && one_component(doc, color_space) {
            (1, 8, |values| match values {
                [0] => Some(false),
                [255] => Some(true),
                _ => None,
            })
        } else {
            return None;
        };
    Some(Packing { channels, bits, sample, dictionary })
}

fn one_bit(doc: &Document, stream: &Stream, pack: bool, defaults: bool, budget: &mut ImageBudget) -> Option<(Vec<u8>, u32, u32, Option<Dict>)> {
    let dictionary = &stream.dict;
    let Size { width, height } = Size::from_dict(dictionary)?;
    let (columns, rows) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    let area = Size::new(width, height).pixels();
    if width == 0 || height == 0 {
        return None;
    }
    if one_bit_as_stored(doc, dictionary) {
        let len = one_bit_bytes(width.into(), height.into());
        if len > MAX_PIXELS {
            return None;
        }
        let len = usize::try_from(len).ok()?;
        let limit = if matches!(stream.filters().last(), Some((craft_pdf::filters::Filter::CcittFax, _))) {
            fax_code_allowance(columns, rows)?
        } else {
            allowance(len, height)?
        };
        count_decoded(area);
        let mut data = budget.decode(doc, stream, limit).ok()?;
        if data.len() < len {
            return None;
        }
        data.truncate(len);
        return Some((data, width, height, None));
    }
    if !pack || area > MAX_PIXELS || stencil(dictionary) || has_colour_key(doc, dictionary) {
        return None;
    }
    let method = packing(doc, dictionary, defaults)?;
    let stride = columns.checked_mul(method.channels)?.checked_mul(method.bits)?.div_ceil(8);
    let limit = allowance(stride.checked_mul(rows)?, height)?;
    count_decoded(area);
    let input = budget.decode_filters(doc, stream, limit).ok()?;
    let packed = packed_rows(&input, stride, columns, rows, (method.channels, method.bits, method.sample))?;
    Some((packed, width, height, Some(method.dictionary)))
}

fn packed_rows(
    data: &[u8],
    source_stride: usize,
    width: usize,
    height: usize,
    (channels, bits, predicate): (usize, usize, Pixel),
) -> Option<Vec<u8>> {
    if width == 0 || !(matches!(bits, 8) && channels > 0 || matches!(bits, 1 | 2 | 4) && channels == 1) {
        return None;
    }
    let needed = width.checked_mul(channels)?.checked_mul(bits)?.div_ceil(8);
    if source_stride < needed {
        return None;
    }
    let input = data.get(..source_stride.checked_mul(height)?)?;
    let packed_stride = width.div_ceil(8);
    let mut packed = Vec::with_capacity(packed_stride.checked_mul(height)?);
    for row in input.chunks_exact(source_stride) {
        let mut byte = 0;
        for column in 0..width {
            let state = if bits == 8 {
                let start = column * channels;
                predicate(&row[start..start + channels])?
            } else {
                let bit = column * bits;
                let number = row[bit / 8] >> (8 - (bit % 8 + bits));
                predicate(&[number & ((1 << bits) - 1)])?
            };
            byte |= u8::from(state) << (7 - column % 8);
            if column % 8 == 7 || column + 1 == width {
                packed.push(byte);
                byte = 0;
            }
        }
    }
    Some(packed)
}

fn has_colour_key(doc: &Document, dictionary: &Dict) -> bool {
    dictionary.get(b"Mask").is_some_and(|mask| doc.resolve(mask).as_array().is_some())
}

fn dark_is_one(doc: &Document, dictionary: &Dict) -> Option<bool> {
    let values = decode_array(doc, dictionary, 2)?;
    let mapping = match values.as_deref() {
        None => [0.0, 1.0],
        Some(&[low, high]) if low.is_finite() && high.is_finite() && low != high => [low, high],
        _ => return None,
    };
    if stencil(dictionary) {
        return Some(mapping[1] < mapping[0]);
    }
    if has_colour_key(doc, dictionary) {
        return None;
    }
    let space = doc.resolve(dictionary.get(b"ColorSpace")?);
    if matches!(space.as_name(), Some(b"DeviceGray" | b"G")) {
        return Some(mapping[1] < mapping[0]);
    }
    let entries = space.as_array()?;
    if family(doc, entries)?.as_name() != Some(b"Indexed") {
        return None;
    }
    let maximum = match &*doc.resolve(entries.get(2)?) {
        Object::Int(value @ 0..=255) => *value as f64,
        _ => return None,
    };
    let index = |value: f64| value.round().clamp(0.0, maximum) as usize;
    let [zero, one] = palette_levels(doc, entries, mapping.map(index))?;
    (zero != one).then_some(one < zero)
}

const MAX_PALETTE: usize = 4096;

fn palette_levels(doc: &Document, space: &[Object], indices: [usize; 2]) -> Option<[u32; 2]> {
    let base = doc.resolve(space.get(1)?);
    let color = match &*base {
        Object::Array(names) if names.len() == 1 => doc.resolve(&names[0]),
        _ => base,
    };
    let count = match color.as_name()? {
        b"DeviceGray" => 1,
        b"DeviceRGB" => 3,
        _ => return None,
    };
    let table = doc.resolve(space.get(3)?);
    let unpacked;
    let data = match &*table {
        Object::String(string) if string.bytes.len() <= MAX_PALETTE => string.bytes.as_slice(),
        Object::Stream(stream) if stream.raw.len() <= 4 * MAX_PALETTE => {
            unpacked = doc.with_direct_parms(stream).decoded_within(MAX_PALETTE).ok()?;
            &unpacked
        }
        _ => return None,
    };
    let level = |index: usize| {
        let start = index.checked_mul(count)?;
        match data.get(start..start + count)? {
            [gray] => Some(u32::from(*gray) * 1_000),
            [r, g, b] => Some(u32::from(*r) * 299 + u32::from(*g) * 587 + u32::from(*b) * 114),
            _ => None,
        }
    };
    Some([level(indices[0])?, level(indices[1])?])
}

#[cfg(test)]
pub(crate) fn downsample_bits(data: &[u8], width: u32, height: u32, columns: u32, rows: u32, dark: bool) -> Option<(Vec<u8>, u64)> {
    downsample_bits_checked(data, width, height, columns, rows, dark).map(|(data, mixed, _)| (data, mixed))
}

fn downsample_bits_checked(data: &[u8], width: u32, height: u32, columns: u32, rows: u32, dark: bool) -> Option<(Vec<u8>, u64, bool)> {
    if columns == 0 || rows == 0 || columns > width || rows > height || width > craft_pdf::filters::MAX_CCITT_COLUMNS {
        return None;
    }
    let (w, h, nw, nh) = (u64::from(width), u64::from(height), u64::from(columns), u64::from(rows));
    let source_stride = usize::try_from(w.div_ceil(8)).ok()?;
    let dest_stride = usize::try_from(nw.div_ceil(8)).ok()?;
    let data = data.get(..source_stride.checked_mul(height.try_into().ok()?)?)?;
    let mut result = vec![0; dest_stride.checked_mul(rows.try_into().ok()?)?];
    let mut coverage = vec![0; width as usize];
    let mut mixed_above = vec![false; columns as usize];
    let mut mixed = 0;
    let mut dense = false;
    let area = w * h;
    let overlap = |start: u64, end: u64, cell: u64, span: u64| end.min((cell + 1) * span) - start.max(cell * span);
    for (line, destination) in result.chunks_exact_mut(dest_stride).enumerate() {
        coverage.fill(0);
        let top = line as u64 * h;
        let bottom = top + h;
        for sy in top / nh..bottom.div_ceil(nh) {
            let weight = overlap(top, bottom, sy, nh);
            let row = &data[sy as usize * source_stride..][..source_stride];
            for (output, &source) in coverage.chunks_mut(8).zip(row) {
                let mut source = source;
                while source != 0 {
                    let index = source.leading_zeros() as usize;
                    if let Some(value) = output.get_mut(index) {
                        *value += weight;
                    }
                    source &= !(0x80 >> index);
                }
            }
        }
        let (mut left, mut diagonal) = (false, false);
        for (col, above) in mixed_above.iter_mut().enumerate() {
            let start = col as u64 * w;
            let end = start + w;
            let ones = (start / nw..end.div_ceil(nw)).map(|sx| overlap(start, end, sx, nw) * coverage[sx as usize]).sum::<u64>();
            let zeros = area - ones;
            let current = ones != 0 && zeros != 0;
            mixed += u64::from(current);
            dense |= current && left && *above && diagonal;
            (left, diagonal, *above) = (current, *above, current);
            if ones > zeros || (ones == zeros && dark) {
                destination[col / 8] |= 0x80 >> (col % 8);
            }
        }
    }
    Some((result, mixed, dense))
}

fn mono(
    doc: &Document,
    stream: &Stream,
    ppi: f64,
    defaults: bool,
    (settings, predictor): (&MonoSettings, FlatePredictor),
    budget: &mut ImageBudget,
) -> Option<(Stream, bool, Option<Vec<u8>>)> {
    use craft_pdf::filters::{Filter, MAX_CCITT_COLUMNS, encode_g4, encode_jbig2};
    let original = &stream.dict;
    let input = Size::from_dict(original)?;
    let filters = stream.filters();
    let fax = doc.fax_params(stream);
    let was_jbig = matches!(filters.last(), Some((Filter::Jbig2, _)));
    let retain = settings.compression == MonoCompression::Retain;
    let fax_target = settings.compression == MonoCompression::CcittG4;
    let only_resize = retain || (fax_target && filters.len() == 1 && (was_jbig || fax.is_some_and(|params| params.k < 0)));
    let multiplier = settings.target_ppi / ppi;
    let can_resize = settings.downsample
        && ppi.is_finite()
        && ppi > settings.above_ppi
        && (0.0..1.0).contains(&multiplier)
        && multiplier > 0.0
        && !original.contains(b"SMask")
        && !defaults
        && input.width <= MAX_CCITT_COLUMNS;
    let intended_size = if can_resize { input.scale(multiplier) } else { input };
    if only_resize && (!can_resize || was_jbig && dark_is_one(doc, original).is_none()) {
        return None;
    }

    let (mut data, _, _, packed) = one_bit(doc, stream, !retain, defaults, budget)?;
    let mut size = input;
    if intended_size != input
        && let Some(polarity) = dark_is_one(doc, packed.as_ref().unwrap_or(original))
    {
        let (reduced, mixed, dense) = downsample_bits_checked(&data, input.width, input.height, intended_size.width, intended_size.height, polarity)?;
        if !dense && mixed.saturating_mul(2) <= intended_size.pixels() {
            size = intended_size;
            data = reduced;
        }
    }
    let resized = size != input;
    if only_resize && !resized {
        return None;
    }
    let allow_flate = (resized || packed.is_some()) && !(retain && (fax.is_some() || was_jbig));
    let mut dictionary = packed.unwrap_or_else(|| original.clone());
    for key in [b"Filter".as_slice(), b"DecodeParms", b"Length", b"DL"] {
        dictionary.remove(key);
    }
    dictionary.set(b"Width".to_vec(), Object::Int(i64::from(size.width)));
    dictionary.set(b"Height".to_vec(), Object::Int(i64::from(size.height)));

    let old_bytes = crate::stored_len(stream)?;
    let mut best = None;
    let mut best_bytes = old_bytes;
    let mut consider = |stream| {
        if let Some(bytes) = crate::stored_len(&stream)
            && bytes < best_bytes
        {
            best_bytes = bytes;
            best = Some(stream);
        }
    };
    if (fax_target || retain && fax.is_some())
        && let Ok(encoded) = encode_g4(&data, size.width, size.height)
    {
        let mut candidate = dictionary.clone();
        let mut params = Dict::new();
        for (key, value) in [(b"K".as_slice(), -1), (b"Columns", size.width.into()), (b"Rows", size.height.into())] {
            params.set(key.to_vec(), Object::Int(value));
        }
        candidate.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
        candidate.set(b"DecodeParms".to_vec(), Object::Dict(params));
        consider(Stream::from_raw(candidate, encoded));
    } else if (settings.compression == MonoCompression::Jbig2 || retain && was_jbig)
        && let Ok(encoded) = encode_jbig2(&data, size.width, size.height)
    {
        let mut candidate = dictionary.clone();
        candidate.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
        consider(Stream::from_raw(candidate, encoded));
    }
    if allow_flate {
        consider(predict::flate_one_bit(dictionary, &data, (size.width, size.height), predictor, Some(old_bytes)));
    }
    let stream = best?;
    let shareable = settings.compression == MonoCompression::Jbig2 && stream.dict.name(b"Filter") == Some(b"JBIG2Decode");
    Some((stream, resized, shareable.then_some(data)))
}

const SHARED_IMAGES: usize = 16;
const SHARED_BYTES: usize = 64 << 20;
const NEW_OBJECT: usize = 96;
const SHARED_PIXELS: u64 = craft_pdf::cos::MAX_REDACTED_IMAGE_PIXELS;
const MIN_FOR_THREADS: usize = 16;
const PICTURES_AT_ONCE: usize = 32;
const PICTURE_MEMORY: u64 = 1 << 30;
const PICTURE_BYTES_PER_PIXEL: u64 = 8;

struct Held {
    image: ObjRef,
    bits: Vec<u8>,
    width: u32,
    height: u32,
}

fn shares(dictionary: &Dict) -> bool {
    (stencil(dictionary) || dictionary.name(b"ColorSpace") == Some(b"DeviceGray"))
        && Size::from_dict(dictionary).is_some_and(|shape| shape.pixels() <= SHARED_PIXELS)
}

fn hold_in(group: &mut Vec<Held>, image: Held, cap: usize, mut flush: impl FnMut(&mut Vec<Held>)) {
    let queued: usize = group.iter().map(|entry| entry.bits.len()).sum();
    if queued.saturating_add(image.bits.len()) > cap {
        flush(group);
    }
    group.push(image);
    if group.len() >= SHARED_IMAGES {
        flush(group);
    }
}

fn globals_params(globals: ObjRef) -> Object {
    let mut params = Dict::new();
    params.set(b"JBIG2Globals".to_vec(), Object::Ref(globals));
    Object::Dict(params)
}

fn share(doc: &mut Document, group: &mut Vec<Held>, report: &mut Report) {
    let images = std::mem::take(group);
    if images.len() < 2 {
        return;
    }
    let planes: Vec<_> = images.iter().map(|image| (image.bits.as_slice(), image.width, image.height)).collect();
    let Ok(Some(encoded)) = craft_pdf::filters::encode_jbig2_shared(&planes) else { return };
    let globals = Stream::from_raw(Dict::new(), encoded.globals);
    let Some(overhead) = crate::stored_len(&globals).and_then(|bytes| bytes.checked_add(NEW_OBJECT)) else { return };
    let placeholder = ObjRef::new(u32::MAX, u16::MAX);
    let mut saved = 0usize;
    let mut selected = Vec::new();
    for (input, data) in images.iter().zip(encoded.images) {
        let Some(data) = data else { continue };
        let object = doc.get(input.image);
        let Object::Stream(old) = &*object else { continue };
        let mut dictionary = old.dict.clone();
        dictionary.set(b"DecodeParms".to_vec(), globals_params(placeholder));
        let candidate = Stream::from_raw(dictionary, data);
        if let Some((old_bytes, new_bytes)) = crate::stored_len(old).zip(crate::stored_len(&candidate))
            && old_bytes > new_bytes
        {
            saved = saved.saturating_add(old_bytes - new_bytes);
            selected.push((input.image, old.raw.len(), candidate));
        }
    }
    if saved <= overhead {
        return;
    }
    report.image_bytes_after = report.image_bytes_after.saturating_add(globals.raw.len());
    let global_ref = doc.add(Object::Stream(globals));
    for (reference, previous, mut stream) in selected {
        stream.dict.set(b"DecodeParms".to_vec(), globals_params(global_ref));
        report.image_bytes_after = report.image_bytes_after.saturating_sub(previous).saturating_add(stream.raw.len());
        doc.set(reference, Object::Stream(stream));
    }
}

type Placement = (ObjRef, f64);

pub(crate) fn run(
    doc: &mut Document,
    pages: &[ObjRef],
    settings: &Settings,
    report: &mut Report,
    progress: &mut dyn FnMut(Stage) -> bool,
    budget: &mut ImageBudget,
) -> Result<(), OptimizeError> {
    let (placements, mut defaults, read) = walk_pages(doc, pages, false, &mut |done| progress(Stage::Reading { done, total: pages.len() }))?;
    let packs = settings.mono.compression != MonoCompression::Retain;
    let sensitive: HashSet<_> = placements
        .keys()
        .copied()
        .filter(|&reference| (packs && device_rgb(doc, reference)) || (settings.mono.downsample && indexed(doc, reference)))
        .map(|reference| reference.num)
        .collect();
    defaults.extend(used_elsewhere(doc, &sensitive, &read));

    let excluded: HashSet<_> = placements.keys().filter_map(|&reference| smask_of(doc, reference)).collect();
    let mut pictures: Vec<_> =
        placements.into_iter().filter(|(reference, _)| !excluded.contains(reference)).map(|(r, measure)| (r, measure.ppi)).collect();
    sort_placements(&mut pictures);
    let masks = picture_masks(doc, &pictures);
    let mut associations = HashMap::<u32, usize>::new();
    for &(reference, _) in &pictures {
        if let Some(mask) = smask_of(doc, reference) {
            *associations.entry(mask.num).or_default() += 1;
        }
    }
    let total = pictures.len() + masks.len();
    let mut pass = ImagePass { doc, report, budget, globals: Vec::new(), jbig2: false };
    let keep_bits = settings.mono.compression == MonoCompression::Jbig2;
    pass.process(
        BatchPlan {
            input: &pictures,
            offset: 0,
            total,
            workers: threads_for_items(pass.doc, &pictures, settings),
            boundary: &|doc, remaining| batch_len(doc, remaining, &associations, keep_bits),
            evaluate: &|doc, reference, ppi, budget| decide(doc, reference, ppi, defaults.contains(&reference.num), settings, &associations, budget),
        },
        progress,
    )?;
    share(pass.doc, &mut pass.globals, pass.report);

    pass.process(
        BatchPlan {
            input: &masks,
            offset: pictures.len(),
            total,
            workers: threads_for_items(pass.doc, &masks, settings),
            boundary: &|_, remaining| remaining.len().min(PICTURES_AT_ONCE),
            evaluate: &|doc, reference, _, budget| decide_mask(doc, reference, settings, budget),
        },
        progress,
    )?;
    if !progress(Stage::Images { done: total, total }) {
        return Err(OptimizeError::Cancelled);
    }
    if pass.jbig2 {
        at_least_pdf_1_4(pass.doc)?;
    }
    Ok(())
}

fn threads_for_items(doc: &Document, items: &[Placement], settings: &Settings) -> usize {
    if items.len() < MIN_FOR_THREADS {
        1
    } else {
        let worst_case = items.iter().filter_map(|&(reference, _)| picture_pixels(doc, reference)).max().unwrap_or(0);
        threads_for(crate::pool::workers(settings.workers), worst_case)
    }
}

fn sort_placements(items: &mut [Placement]) {
    items.sort_unstable_by_key(|(r, _)| (r.num, r.generation));
}

type Evaluate<'a> = dyn Fn(&Document, ObjRef, f64, &mut ImageBudget) -> Decision + Sync + 'a;
type BatchBoundary<'a> = dyn Fn(&Document, &[Placement]) -> usize + 'a;

struct BatchPlan<'a> {
    input: &'a [Placement],
    offset: usize,
    total: usize,
    workers: usize,
    boundary: &'a BatchBoundary<'a>,
    evaluate: &'a Evaluate<'a>,
}

struct ImagePass<'a> {
    doc: &'a mut Document,
    report: &'a mut Report,
    budget: &'a mut ImageBudget,
    globals: Vec<Held>,
    jbig2: bool,
}

impl ImagePass<'_> {
    fn process(&mut self, plan: BatchPlan<'_>, progress: &mut dyn FnMut(Stage) -> bool) -> Result<(), OptimizeError> {
        let mut items = plan.input;
        let mut done = plan.offset;
        while !items.is_empty() {
            let count = if plan.workers == 1 { 1 } else { (plan.boundary)(self.doc, items).max(1) };
            let (batch, tail) = items.split_at(count);
            let mut notify = |delta| progress(Stage::Images { done: done + delta, total: plan.total });
            if count == 1 {
                if !notify(0) {
                    return Err(OptimizeError::Cancelled);
                }
                let (reference, ppi) = batch[0];
                let selected = (plan.evaluate)(self.doc, reference, ppi, self.budget);
                self.apply(selected);
            } else {
                self.parallel(batch, plan.workers, plan.evaluate, &mut notify)?;
            }
            items = tail;
            done += count;
        }
        Ok(())
    }

    fn parallel(
        &mut self,
        batch: &[Placement],
        workers: usize,
        evaluator: &Evaluate<'_>,
        progress: &mut dyn FnMut(usize) -> bool,
    ) -> Result<(), OptimizeError> {
        let allowance = self.budget.work_left();
        let attempted = AtomicU64::new(0);
        let document = &*self.doc;
        let results = crate::pool::map(
            batch,
            workers,
            |&(reference, ppi)| {
                if attempted.load(Ordering::Relaxed) >= allowance {
                    return None;
                }
                let mut local = ImageBudget::with_work(allowance);
                let outcome = evaluator(document, reference, ppi, &mut local);
                let cost = allowance - local.work_left();
                let _ = attempted.try_update(Ordering::Relaxed, Ordering::Relaxed, |used| Some(used.saturating_add(cost)));
                (local.refused() == 0).then_some((outcome, cost))
            },
            progress,
        )?;
        for (&(reference, ppi), result) in batch.iter().zip(results) {
            let outcome = if let Some((outcome, cost)) = result.flatten().filter(|(_, cost)| *cost <= self.budget.work_left()) {
                self.budget.charge(cost);
                outcome
            } else {
                evaluator(self.doc, reference, ppi, self.budget)
            };
            self.apply(outcome);
        }
        Ok(())
    }

    fn apply(&mut self, decision: Decision) {
        match decision {
            Decision::NotAnImage => {}
            Decision::Stays { refused } => {
                self.report.images += 1;
                self.report.images_refused += usize::from(refused);
            }
            Decision::Replace { image, before, mut new, resampled, smask, bits } => {
                let report = &mut *self.report;
                let predicted_mask = smask.as_ref().is_some_and(|(_, mask)| predict::is_predicted(mask));
                report.images += 1;
                report.image_bytes_before = report.image_bytes_before.saturating_add(before);
                report.image_bytes_after = report.image_bytes_after.saturating_add(new.raw.len());
                report.images_predicted += usize::from(predict::is_predicted(&new)) + usize::from(predicted_mask);
                report.images_resampled += usize::from(resampled);
                report.images_recompressed += usize::from(!resampled);
                self.jbig2 |= new.dict.name(b"Filter") == Some(b"JBIG2Decode");

                if let Some((_, mask)) = smask {
                    let reference = self.doc.add(Object::Stream(mask));
                    new.dict.set(b"SMask".to_vec(), Object::Ref(reference));
                }
                let held = bits.zip(Size::from_dict(&new.dict));
                self.doc.set(image, Object::Stream(new));
                if let Some((bits, size)) = held {
                    let held = Held { image, bits, width: size.width, height: size.height };
                    hold_in(&mut self.globals, held, SHARED_BYTES, |group| share(self.doc, group, report));
                }
            }
        }
    }
}

fn picture_masks(doc: &Document, pictures: &[Placement]) -> Vec<Placement> {
    let mut seen: HashSet<_> = pictures.iter().map(|(reference, _)| reference.num).collect();
    let mut masks = Vec::new();
    for &(reference, _) in pictures {
        let object = doc.get(reference);
        let Object::Stream(stream) = &*object else { continue };
        for key in [b"SMask".as_slice(), b"Mask"] {
            if let Some(mask) = stream.dict.reference(key)
                && seen.insert(mask.num)
            {
                masks.push((mask, f64::NAN));
            }
        }
    }
    sort_placements(&mut masks);
    masks
}

fn decide_mask(doc: &Document, reference: ObjRef, settings: &Settings, budget: &mut ImageBudget) -> Decision {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return Decision::NotAnImage };
    if !stencil(&stream.dict) && stream.dict.int(b"BitsPerComponent") != Some(1) {
        return Decision::NotAnImage;
    }
    let before = budget.refused();
    if let Some((new, _, _)) = mono(doc, stream, f64::NAN, true, (&settings.mono, settings.flate_predictor), budget) {
        Decision::Replace { image: reference, before: stream.raw.len(), new, resampled: false, smask: None, bits: None }
    } else {
        Decision::Stays { refused: budget.refused() > before }
    }
}

fn smask_of(doc: &Document, reference: ObjRef) -> Option<ObjRef> {
    let value = doc.get(reference);
    match &*value {
        Object::Stream(stream) => stream.dict.reference(b"SMask"),
        _ => None,
    }
}

fn batch_len(doc: &Document, items: &[Placement], masks: &HashMap<u32, usize>, keeps_samples: bool) -> usize {
    let mut seen = HashSet::new();
    let mut bytes = 0usize;
    for (index, &(reference, _)) in items.iter().take(PICTURES_AT_ONCE).enumerate() {
        if keeps_samples {
            bytes = bytes.saturating_add(held_samples(doc, reference));
        }
        if bytes > SHARED_BYTES
            || masks.contains_key(&reference.num)
            || !seen.insert(reference.num)
            || smask_of(doc, reference).is_some_and(|mask| masks.get(&mask.num) != Some(&1))
        {
            return index;
        }
    }
    items.len().min(PICTURES_AT_ONCE)
}

fn held_samples(doc: &Document, reference: ObjRef) -> usize {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return 0 };
    let Some(size) = Size::from_dict(&stream.dict) else { return 0 };
    if size.pixels() > SHARED_PIXELS { 0 } else { one_bit_bytes(size.width.into(), size.height.into()).try_into().unwrap_or(usize::MAX) }
}

fn picture_pixels(doc: &Document, reference: ObjRef) -> Option<u64> {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return None };
    let width: u64 = stream.dict.int(b"Width")?.try_into().ok()?;
    let height: u64 = stream.dict.int(b"Height")?.try_into().ok()?;
    if one_bit_as_stored(doc, &stream.dict) {
        let bytes = one_bit_bytes(width, height);
        (bytes <= MAX_PIXELS).then(|| bytes.saturating_add(height))
    } else {
        let pixels = width.checked_mul(height)?;
        (pixels <= MAX_PIXELS).then_some(pixels)
    }
}

fn threads_for(requested: usize, maximum: u64) -> usize {
    let memory_per_worker = maximum.saturating_mul(PICTURE_BYTES_PER_PIXEL).max(1);
    requested.clamp(1, usize::try_from(PICTURE_MEMORY / memory_per_worker).unwrap_or(usize::MAX).max(1))
}

enum Decision {
    NotAnImage,
    Stays { refused: bool },
    Replace { image: ObjRef, before: usize, new: Stream, resampled: bool, smask: Option<(ObjRef, Stream)>, bits: Option<Vec<u8>> },
}

fn decide(
    doc: &Document,
    reference: ObjRef,
    ppi: f64,
    defaults: bool,
    settings: &Settings,
    masks: &HashMap<u32, usize>,
    budget: &mut ImageBudget,
) -> Decision {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return Decision::NotAnImage };
    let refused_before = budget.refused();
    let dictionary = &stream.dict;
    let before = stream.raw.len();
    let mono = mono(doc, stream, ppi, defaults, (&settings.mono, settings.flate_predictor), budget);
    let finish_mono = |(new, resampled, bits): (Stream, bool, Option<Vec<u8>>)| {
        let bits = bits.filter(|_| shares(&new.dict));
        Decision::Replace { image: reference, before, new, resampled, smask: None, bits }
    };
    if dictionary.int(b"BitsPerComponent").is_none_or(|depth| depth <= 1)
        && let Some(mono) = mono
    {
        return finish_mono(mono);
    }
    let mask = smask_of(doc, reference);
    let keeps_mask = mask.and_then(|mask| masks.get(&mask.num)).is_some_and(|&uses| uses > 1);
    let picture = dictionary.get(b"ColorSpace").and_then(|space| components(doc, space)).and_then(|channels| {
        let color_settings = if channels == 1 { &settings.gray } else { &settings.color };
        process(doc, stream, ppi, (color_settings, settings.flate_predictor), channels, keeps_mask, budget)
    });
    if let Some(mono) = mono {
        let old_alpha = mask
            .map(|reference| doc.get(reference))
            .as_deref()
            .and_then(|value| match value {
                Object::Stream(stream) => crate::stored_len(stream),
                _ => None,
            })
            .unwrap_or_default();
        let mono_size = crate::stored_len(&mono.0).map(|length| length.saturating_add(old_alpha));
        let mono_wins = picture.as_ref().is_none_or(|(new, alpha)| {
            let alpha_bytes = alpha
                .as_ref()
                .map_or(old_alpha, |(_, mask)| crate::stored_len(mask).unwrap_or_default().saturating_add(if keeps_mask { old_alpha } else { 0 }));
            let picture_size = crate::stored_len(new).map(|length| length.saturating_add(alpha_bytes));
            mono_size.zip(picture_size).is_some_and(|(mono, picture)| mono <= picture)
        });
        if mono_wins {
            return finish_mono(mono);
        }
    }
    if let Some((new, smask)) = picture {
        let resampled = Size::from_dict(&new.dict) != Size::from_dict(dictionary);
        Decision::Replace { image: reference, before, new, resampled, smask, bits: None }
    } else {
        Decision::Stays { refused: budget.refused() > refused_before }
    }
}

fn at_least_pdf_1_4(doc: &mut Document) -> Result<(), OptimizeError> {
    let Some(root) = doc.root() else { return Ok(()) };
    if doc.version().as_bytes() >= b"1.4" && doc.version().len() >= 3 {
        return Ok(());
    }
    let catalog = doc.get(root);
    let declared = catalog.as_dict().and_then(|dict| dict.get(b"Version")).map(|value| doc.resolve(value));
    if declared.as_deref().and_then(Object::as_name).is_some_and(|version| version.len() >= 3 && version >= b"1.4") {
        return Ok(());
    }
    doc.update_dict(root, |catalog| catalog.set(b"Version".to_vec(), Object::name("1.4")))?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageTarget {
    Gray,
    Rgb,
    Cmyk,
}

impl ImageTarget {
    fn layout(self) -> (usize, &'static str) {
        match self {
            Self::Gray => (1, "DeviceGray"),
            Self::Rgb => (3, "DeviceRGB"),
            Self::Cmyk => (4, "DeviceCMYK"),
        }
    }
}

pub fn recolour_image(doc: &Document, stream: &Stream, target: ImageTarget) -> Option<Stream> {
    let dictionary = &stream.dict;
    if dictionary.contains(b"Mask") || stencil(dictionary) || dictionary.int(b"BitsPerComponent") != Some(8) {
        return None;
    }
    if dictionary.get(b"SMask").is_some_and(|value| matches!(&*doc.resolve(value), Object::Stream(mask) if mask.dict.contains(b"Matte"))) {
        return None;
    }
    if dictionary.get(b"Decode").is_some_and(|value| !is_identity_decode(doc, value, 1) && !is_identity_decode(doc, value, 3)) {
        return None;
    }
    let channels = components(doc, dictionary.get(b"ColorSpace")?)?;
    let (count, color_space) = target.layout();
    if count == channels {
        return None;
    }
    let size = Size::from_dict(dictionary)?;
    let samples = pixels(doc, stream, channels, &mut ImageBudget::with_work(u64::MAX))?;
    let mut changed = Vec::with_capacity(size.bytes(count)?);
    for pixel in samples.chunks_exact(channels) {
        match (pixel, target) {
            ([r, g, b], ImageTarget::Gray) => changed.push(((299 * u32::from(*r) + 587 * u32::from(*g) + 114 * u32::from(*b)) / 1_000) as u8),
            ([gray], ImageTarget::Rgb) => changed.extend_from_slice(&[*gray; 3]),
            ([gray], ImageTarget::Cmyk) => changed.extend_from_slice(&[0, 0, 0, 255 - gray]),
            ([r, g, b], ImageTarget::Cmyk) => {
                let brightest = u32::from(*r.max(g).max(b));
                let ink = |component: u8| ((brightest - u32::from(component)) * 255).checked_div(brightest).unwrap_or(0) as u8;
                changed.extend_from_slice(&[ink(*r), ink(*g), ink(*b), (255 - brightest) as u8]);
            }
            _ => return None,
        }
    }
    let mut updated = dictionary.clone();
    updated.set(b"ColorSpace".to_vec(), Object::name(color_space));
    let compression = if target == ImageTarget::Cmyk { Compression::Flate } else { Compression::Retain };
    image_stream(&updated, &changed, count, (size.width, size.height), compression, is_dct(stream)?, FlatePredictor::Off)
}

#[cfg(test)]
mod dimension_tests {
    use super::*;

    /// A group is coded before an image's samples would take it past its limit, and once it has
    /// [`SHARED_IMAGES`]: with room for 10 bytes, images of 4 go two to a group, never three, and
    /// with room for 8, two of 4 fill one exactly; one of exactly the limit joins a group with
    /// nothing in it.
    #[test]
    fn a_group_is_coded_before_its_samples_would_pass_the_limit() {
        let held = |bytes: usize| Held { image: ObjRef { num: 1, generation: 0 }, bits: vec![0; bytes], width: 8, height: 8 };
        let mut coded: Vec<Vec<usize>> = Vec::new();
        let mut group = Vec::new();
        let mut code = |g: &mut Vec<Held>| coded.push(std::mem::take(g).iter().map(|h| h.bits.len()).collect());
        for _ in 0..5 {
            hold_in(&mut group, held(4), 10, &mut code);
        }
        hold_in(&mut group, held(10), 10, &mut code);
        assert_eq!(coded, [vec![4, 4], vec![4, 4], vec![4]]);
        assert_eq!(group.iter().map(|h| h.bits.len()).collect::<Vec<_>>(), [10]);
        // Exactly the limit is within it: with room for 8, two images of 4 stay together.
        let (mut count, mut group) = (0, Vec::new());
        let mut code = |g: &mut Vec<Held>| count += std::mem::take(g).len();
        hold_in(&mut group, held(4), 8, &mut code);
        hold_in(&mut group, held(4), 8, &mut code);
        assert_eq!((count, group.len()), (0, 2));
        let (mut count, mut group) = (0, Vec::new());
        for _ in 0..SHARED_IMAGES {
            hold_in(&mut group, held(1), usize::MAX, |g| count += std::mem::take(g).len());
        }
        assert_eq!((count, group.len()), (SHARED_IMAGES, 0), "coded on the 16th");
    }

    #[test]
    fn a_batch_holds_no_more_samples_than_a_group_may() {
        let mut doc = Document::new_empty();
        let mut add = |width: i64, height: i64| {
            let mut d = Dict::new();
            d.set(b"Width".to_vec(), Object::Int(width));
            d.set(b"Height".to_vec(), Object::Int(height));
            (doc.add(Object::Stream(Stream::from_raw(d, Vec::new()))), 72.0)
        };
        // Eight megabytes of samples each, and one byte a pixel when one pixel wide.
        let large: Vec<_> = (0..12).map(|_| add(8192, 8192)).collect();
        let thin: Vec<_> = (0..8).map(|_| add(1, 32 << 20)).collect();
        let small: Vec<_> = (0..40).map(|_| add(100, 100)).collect();
        // Past what may share a dictionary, so never held.
        let huge: Vec<_> = (0..12).map(|_| add(16384, 16384)).collect();
        let none = HashMap::new();
        assert_eq!(batch_len(&doc, &large, &none, true), 8);
        assert_eq!(batch_len(&doc, &thin, &none, true), 2);
        assert_eq!(batch_len(&doc, &small, &none, true), PICTURES_AT_ONCE);
        assert_eq!(batch_len(&doc, &huge, &none, true), huge.len());
        assert_eq!(batch_len(&doc, &large, &none, false), large.len(), "nothing is held but for JBIG2");
    }

    #[test]
    fn threads_are_limited_by_the_memory_of_the_largest_picture() {
        assert_eq!(threads_for(8, 1_000_000), 8);
        assert_eq!(threads_for(8, 40_000_000), 3);
        assert_eq!(threads_for(8, MAX_PIXELS), 1);
        assert_eq!(threads_for(8, 0), 8);
    }

    /// A one-bit image counts as the bytes its rows hold and one more a row when planning how many
    /// pictures run at once, while those it holds are up to `MAX_PIXELS`: about an eighth of its
    /// pixels when wide, two bytes a row when a few samples wide. One of eight bits counts whole,
    /// up to `MAX_PIXELS`.
    #[test]
    fn a_one_bit_picture_counts_as_the_bytes_of_its_rows() {
        let mut doc = Document::new_empty();
        let mut add = |w: i64, h: i64, bits: i64| {
            let mut dict = Dict::new();
            dict.set(b"Width".to_vec(), Object::Int(w));
            dict.set(b"Height".to_vec(), Object::Int(h));
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(bits));
            dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            doc.add(Object::Stream(Stream::from_raw(dict, Vec::new())))
        };
        let (one_bit, past_one_bit, eight_bit) = (add(20_000, 32_000, 1), add(20_000, 32_001, 1), add(10_000, 8_001, 8));
        let (strip, past_strip, narrow) = (add(1, 80_000_000, 1), add(1, 80_000_001, 1), add(8, 10_000_000, 1));
        assert_eq!(picture_pixels(&doc, one_bit), Some(80_000_000 + 32_000));
        assert_eq!(picture_pixels(&doc, past_one_bit), None);
        assert_eq!(picture_pixels(&doc, strip), Some(160_000_000), "a byte a row, and one more");
        assert_eq!(picture_pixels(&doc, past_strip), None);
        assert_eq!(picture_pixels(&doc, narrow), Some(20_000_000));
        assert_eq!(threads_for(8, 20_000_000), 6);
        assert_eq!(threads_for(8, 160_000_000), 1);
        assert_eq!(picture_pixels(&doc, eight_bit), None);
        assert_eq!(threads_for(8, 80_000_000), 1);
    }

    /// A fax image's code may take about a byte a pixel and its rows' ends, but no more than
    /// `MAX_PIXELS` bytes for its pixels however large the page, and four a row.
    #[test]
    fn a_fax_images_code_is_allowed_80_million_bytes_and_four_a_row() {
        assert_eq!(fax_code_allowance(1_000, 1_000), Some(1_000_000 + 4_000 + 4_096));
        assert_eq!(fax_code_allowance(20_000, 32_000), Some(80_000_000 + 128_000 + 4_096));
        assert_eq!(fax_code_allowance(1, 80_000_000), Some(80_000_000 + 320_000_000 + 4_096));
    }

    /// The monochrome step decodes an image already of one bit a pixel while its rows hold no more
    /// than `MAX_PIXELS` bytes, and one it would pack from eight bits up to `MAX_PIXELS` pixels.
    /// Past those, nothing is decoded.
    #[test]
    fn one_bit_images_are_decoded_up_to_their_own_limit() {
        let image = |w: i64, h: i64, bits: i64| {
            let mut dict = Dict::new();
            dict.set(b"Width".to_vec(), Object::Int(w));
            dict.set(b"Height".to_vec(), Object::Int(h));
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(bits));
            dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            Stream::from_raw(dict, Vec::new())
        };
        let decoded = |s: &Stream| {
            DECODED_PIXELS.with(|c| c.set(0));
            one_bit(&Document::new_empty(), s, true, false, &mut ImageBudget::with_work(u64::MAX));
            DECODED_PIXELS.with(|c| c.get())
        };
        assert_eq!(decoded(&image(20_000, 32_000, 1)), 640_000_000, "one bit, at the limit");
        assert_eq!(decoded(&image(20_000, 32_001, 1)), 0, "one bit, past it");
        assert_eq!(decoded(&image(1, 80_000_000, 1)), 80_000_000, "one bit a sample wide, a byte a row, at the limit");
        assert_eq!(decoded(&image(1, 80_000_001, 1)), 0, "one bit a sample wide, past it");
        assert_eq!(decoded(&image(10_000, 8_000, 8)), 80_000_000, "eight bits, at theirs");
        assert_eq!(decoded(&image(10_000, 8_001, 8)), 0, "eight bits, past theirs");
    }

    /// A zero-wide image isn't decoded: its rows hold no bytes, but its filters would be allowed
    /// three a row.
    #[test]
    fn a_zero_wide_image_is_not_decoded() {
        let mut dict = Dict::new();
        dict.set(b"Width".to_vec(), Object::Int(0));
        dict.set(b"Height".to_vec(), Object::Int(1_000_000));
        dict.set(b"ImageMask".to_vec(), Object::Bool(true));
        let s = Stream::flate(dict, &vec![0u8; 1 << 20]);
        let mut budget = ImageBudget::with_work(1 << 40);
        assert!(one_bit(&Document::new_empty(), &s, true, false, &mut budget).is_none());
        assert_eq!(budget.work_left(), 1 << 40);
    }

    /// Only what redaction can store again without the dictionary shares one: an image mask, or
    /// DeviceGray named directly, of at most 2^26 pixels.
    #[test]
    fn only_what_redaction_can_store_again_shares_a_dictionary() {
        let dict = |entries: Vec<(&str, Object)>| {
            let mut d = Dict::new();
            for (k, v) in entries {
                d.set(k.as_bytes().to_vec(), v);
            }
            d
        };
        let sized = |w: i64, h: i64, cs: Object| dict(vec![("Width", Object::Int(w)), ("Height", Object::Int(h)), ("ColorSpace", cs)]);
        assert!(shares(&sized(8192, 8192, Object::name("DeviceGray"))));
        assert!(!shares(&sized(8192, 8193, Object::name("DeviceGray"))), "a row past 2^26 pixels");
        assert!(shares(&dict(vec![("Width", Object::Int(8)), ("Height", Object::Int(8)), ("ImageMask", Object::Bool(true))])));
        let device_n =
            Object::Array(vec![Object::name("DeviceN"), Object::Array(vec![Object::name("Black")]), Object::name("DeviceGray"), Object::Null]);
        assert!(!shares(&sized(8, 8, device_n)));
        assert!(!shares(&sized(8, 8, Object::name("CalGray"))));
        assert!(!shares(&sized(8, 8, Object::Ref(ObjRef { num: 3, generation: 0 }))), "a colour space by reference");
        assert!(!shares(&dict(vec![("ColorSpace", Object::name("DeviceGray"))])), "no size");
    }

    #[test]
    fn pixel_reader_rejects_hostile_dimensions_before_decoding() {
        for (width, height, channels) in [(-1, 1, 1), (0, 1, 1), (i64::from(u32::MAX) + 101, 1, 1), (80_000_001, 1, 1), (2, 2, usize::MAX)] {
            let mut dict = Dict::new();
            dict.set(b"Width".to_vec(), Object::Int(width));
            dict.set(b"Height".to_vec(), Object::Int(height));
            let stream = Stream::from_raw(dict, vec![0; 4]);
            assert!(
                pixels(&Document::new_empty(), &stream, channels, &mut ImageBudget::with_work(u64::MAX)).is_none(),
                "{width} x {height} x {channels}"
            );
        }
        let mut dict = Dict::new();
        dict.set(b"Width".to_vec(), Object::Int(2));
        dict.set(b"Height".to_vec(), Object::Int(2));
        let stream = Stream::from_raw(dict, vec![1, 2, 3, 4, 5]);
        assert_eq!(pixels(&Document::new_empty(), &stream, 1, &mut ImageBudget::with_work(u64::MAX)), Some(vec![1, 2, 3, 4]));
    }

    /// JBIG2 alone, with Group 4 asked for, is decoded only to be resampled. A cost guard: dropped,
    /// no output changes, and an ordinary scan pays a quarter of a second a page for nothing. Behind
    /// another filter it can still be stored again, as Group 4 can.
    #[test]
    fn a_jbig2_image_alone_is_not_decoded_for_group_4_unless_it_is_resampled() {
        let coded = craft_pdf::filters::encode_jbig2_generic(&[0xFF; 4], 16, 2).unwrap();
        let hex: Vec<u8> = coded.iter().flat_map(|b| format!("{b:02x}").into_bytes()).chain(*b">").collect();
        let image = |filter: Object, data: Vec<u8>| {
            let mut dict = Dict::new();
            dict.set(b"Width".to_vec(), Object::Int(16));
            dict.set(b"Height".to_vec(), Object::Int(2));
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(1));
            dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            dict.set(b"Filter".to_vec(), filter);
            Stream::from_raw(dict, data)
        };
        let settings = MonoSettings { compression: MonoCompression::CcittG4, ..MonoSettings::REDUCE };
        let decoded = |s: &Stream, settings: &MonoSettings| {
            DECODED_PIXELS.with(|c| c.set(0));
            mono(&Document::new_empty(), s, 300.0, false, (settings, FlatePredictor::Off), &mut ImageBudget::with_work(u64::MAX));
            DECODED_PIXELS.with(|c| c.get())
        };
        let alone = image(Object::name("JBIG2Decode"), coded.clone());
        assert_eq!(decoded(&alone, &settings), 0, "alone, for Group 4, below the threshold");
        let behind = image(Object::Array(vec![Object::name("ASCIIHexDecode"), Object::name("JBIG2Decode")]), hex);
        assert!(decoded(&behind, &settings) > 0, "behind another filter it can be stored again");
        let jbig2 = MonoSettings { compression: MonoCompression::Jbig2, ..MonoSettings::REDUCE };
        assert!(decoded(&alone, &jbig2) > 0, "stored as JBIG2 its symbols may come out smaller");
    }

    /// A run has one allowance for all its JBIG2 images. Those past it stay as they are, and the
    /// report says how many: a file of thousands of them can't hold a run for hours.
    #[test]
    fn jbig2_images_past_the_runs_allowance_stay_as_they_are() {
        let coded = craft_pdf::filters::encode_jbig2_generic(&[0xF0; 4], 16, 2).unwrap();
        let mut dict = Dict::new();
        dict.set(b"Type".to_vec(), Object::name("XObject"));
        dict.set(b"Subtype".to_vec(), Object::name("Image"));
        dict.set(b"Width".to_vec(), Object::Int(16));
        dict.set(b"Height".to_vec(), Object::Int(2));
        dict.set(b"BitsPerComponent".to_vec(), Object::Int(1));
        dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        dict.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
        let image = Stream::from_raw(dict, coded);
        let mut cost = ImageBudget::with_work(u64::MAX);
        cost.decode(&Document::new_empty(), &image, 1 << 20).unwrap();
        let cost = u64::MAX - cost.work_left();

        let mut doc = Document::new_empty();
        let refs = [doc.add(Object::Stream(image.clone())), doc.add(Object::Stream(image.clone())), doc.add(Object::Stream(image.clone()))];
        let mut xobjects = Dict::new();
        for (i, r) in refs.iter().enumerate() {
            xobjects.set(format!("I{i}").into_bytes(), Object::Ref(*r));
        }
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        // Drawn small enough, at 720 ppi, for the settings to resample all three.
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), b"q 1.6 0 0 .2 0 0 cm /I0 Do /I1 Do /I2 Do Q")));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        page.set(b"Contents".to_vec(), Object::Ref(content));
        let page = doc.add(Object::Dict(page));

        let settings = Settings { mono: MonoSettings { compression: MonoCompression::CcittG4, ..MonoSettings::REDUCE }, ..Settings::default() };
        let mut report = Report::default();
        let mut budget = ImageBudget::with_work(2 * cost);
        run(&mut doc, &[page], &settings, &mut report, &mut |_| true, &mut budget).unwrap();
        assert_eq!(report.images_refused, 1);
        assert_eq!(budget.work_left(), 0, "two decoded and the third refused");
        assert_eq!(report.images_resampled, 2);
        let changed = refs.iter().filter(|r| matches!(&*doc.get(**r), Object::Stream(s) if *s != image)).count();
        assert_eq!(changed, 2, "the third is as it was");
    }

    /// An allowance that runs out refuses the same pictures with any number of threads as it does
    /// one after another.
    #[test]
    fn the_allowance_refuses_the_same_pictures_with_any_number_of_threads() {
        let picture = |shade: u32| {
            let mut dict = Dict::new();
            dict.set(b"Type".to_vec(), Object::name("XObject"));
            dict.set(b"Subtype".to_vec(), Object::name("Image"));
            dict.set(b"Width".to_vec(), Object::Int(400));
            dict.set(b"Height".to_vec(), Object::Int(400));
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
            dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            let samples: Vec<u8> = (0..400u32 * 400).map(|i| (i.wrapping_mul(shade + 3) % 251) as u8).collect();
            Stream::flate(dict, &samples)
        };
        let build = || {
            let mut doc = Document::new_empty();
            // A few of different sizes, so what's left when the allowance ends depends on the order.
            let refs: Vec<ObjRef> = (0..40u32).map(|i| doc.add(Object::Stream(picture(i)))).collect();
            let mut xobjects = Dict::new();
            let mut content = String::from("q 72 0 0 72 0 0 cm ");
            for (i, r) in refs.iter().enumerate() {
                xobjects.set(format!("I{i}").into_bytes(), Object::Ref(*r));
                content.push_str(&format!("/I{i} Do "));
            }
            content.push('Q');
            let mut resources = Dict::new();
            resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
            let content = doc.add(Object::Stream(Stream::flate(Dict::new(), content.as_bytes())));
            let mut page = Dict::new();
            page.set(b"Type".to_vec(), Object::name("Page"));
            page.set(b"Resources".to_vec(), Object::Dict(resources));
            page.set(b"Contents".to_vec(), Object::Ref(content));
            let page = doc.add(Object::Dict(page));
            (doc, refs, page)
        };
        let run_with = |work: u64, workers: usize| {
            let (mut doc, refs, page) = build();
            let settings = Settings { workers: Some(workers), ..Settings::default() };
            let (mut report, mut budget) = (Report::default(), ImageBudget::with_work(work));
            run(&mut doc, &[page], &settings, &mut report, &mut |_| true, &mut budget).unwrap();
            let raws: Vec<Vec<u8>> = refs.iter().map(|r| if let Object::Stream(s) = &*doc.get(*r) { s.raw.to_vec() } else { Vec::new() }).collect();
            (format!("{report:?}"), budget.work_left(), raws)
        };
        let all = u64::MAX - run_with(u64::MAX, 1).1;
        // Past one batch of what threads run together, and part of the way through a picture.
        let work = all / 40 * 37 + all / 80;
        let one = run_with(work, 1);
        assert!(one.0.contains("images_refused: 3"), "{}", one.0);
        for workers in [2, 4, 8] {
            let many = run_with(work, workers);
            assert_eq!(many.0, one.0, "{workers} threads count the same");
            assert_eq!(many.1, one.1, "{workers} threads leave the same allowance");
            assert!(many.2 == one.2, "{workers} threads store the same pictures");
        }
    }

    /// Images that aren't JBIG2 share the run's allowance too, both on the way to being resampled
    /// and on the way to being packed to a bit a sample: a file of filter bombs would hold a run
    /// as long as one of JBIG2, and those past it stay as they are.
    #[test]
    fn flate_images_past_the_runs_allowance_stay_as_they_are() {
        // Noise, resampled, or black and white, packed.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let noise: Vec<u8> = (0..256 * 256)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        let black_and_white: Vec<u8> = noise.iter().map(|v| if v & 1 == 0 { 0 } else { 255 }).collect();
        for (name, samples, settings) in [
            ("resampled", &noise, Settings::default()),
            (
                "packed",
                &black_and_white,
                Settings { mono: MonoSettings { compression: MonoCompression::CcittG4, ..MonoSettings::REDUCE }, ..Settings::default() },
            ),
        ] {
            let page_of = |images: usize| {
                let mut doc = Document::new_empty();
                let mut dict = Dict::new();
                dict.set(b"Subtype".to_vec(), Object::name("Image"));
                dict.set(b"Width".to_vec(), Object::Int(256));
                dict.set(b"Height".to_vec(), Object::Int(256));
                dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
                dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
                let image = Stream::flate(dict, samples);
                let refs: Vec<ObjRef> = (0..images).map(|_| doc.add(Object::Stream(image.clone()))).collect();
                let mut xobjects = Dict::new();
                let mut drawn = String::from("q 10 0 0 10 0 0 cm ");
                for (i, r) in refs.iter().enumerate() {
                    xobjects.set(format!("I{i}").into_bytes(), Object::Ref(*r));
                    drawn.push_str(&format!("/I{i} Do "));
                }
                drawn.push('Q');
                let mut resources = Dict::new();
                resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
                let content = doc.add(Object::Stream(Stream::flate(Dict::new(), drawn.as_bytes())));
                let mut page = Dict::new();
                page.set(b"Type".to_vec(), Object::name("Page"));
                page.set(b"Resources".to_vec(), Object::Dict(resources));
                page.set(b"Contents".to_vec(), Object::Ref(content));
                let page = doc.add(Object::Dict(page));
                (doc, page, refs, image)
            };
            let (mut doc, page, ..) = page_of(1);
            let mut budget = ImageBudget::with_work(u64::MAX);
            let mut report = Report::default();
            run(&mut doc, &[page], &settings, &mut report, &mut |_| true, &mut budget).unwrap();
            let cost = u64::MAX - budget.work_left();
            assert!(cost > 0, "{name}");
            assert_eq!(report.images_refused, 0, "{name}");

            let (mut doc, page, refs, image) = page_of(3);
            let mut budget = ImageBudget::with_work(2 * cost);
            let mut report = Report::default();
            run(&mut doc, &[page], &settings, &mut report, &mut |_| true, &mut budget).unwrap();
            assert_eq!(report.images_refused, 1, "{name}: {report:?}");
            assert_eq!(budget.work_left(), 0, "{name}");
            let changed = refs.iter().filter(|r| matches!(&*doc.get(**r), Object::Stream(s) if *s != image)).count();
            assert_eq!(changed, 2, "{name}: the third is as it was");
        }
    }

    /// A picture's mask past the run's allowance stays as it is, counted as refused, as an image
    /// is; one the allowance paid for and that stays (its noise is no smaller as Group 4) isn't. The
    /// progress counts the masks with the pictures.
    #[test]
    fn a_mask_past_the_runs_allowance_stays_and_is_counted() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let noise: Vec<u8> = (0..32 * 256)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        let page_of = |pictures: usize, masked: bool| {
            let mut doc = Document::new_empty();
            let mut xobjects = Dict::new();
            let mut drawn = String::from("q 10 0 0 10 0 0 cm ");
            let mut masks = Vec::new();
            for i in 0..pictures {
                let mut dict = Dict::new();
                dict.set(b"Subtype".to_vec(), Object::name("Image"));
                dict.set(b"Width".to_vec(), Object::Int(16));
                dict.set(b"Height".to_vec(), Object::Int(16));
                dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
                dict.set(b"ColorSpace".to_vec(), Object::name("DeviceCMYK"));
                if masked {
                    let mut mask = Dict::new();
                    mask.set(b"Subtype".to_vec(), Object::name("Image"));
                    mask.set(b"ImageMask".to_vec(), Object::Bool(true));
                    mask.set(b"Width".to_vec(), Object::Int(256));
                    mask.set(b"Height".to_vec(), Object::Int(256));
                    let mask = doc.add(Object::Stream(Stream::flate(mask, &noise)));
                    dict.set(b"Mask".to_vec(), Object::Ref(mask));
                    masks.push(mask);
                }
                let picture = doc.add(Object::Stream(Stream::flate(dict, &[0; 16 * 16 * 4])));
                xobjects.set(format!("I{i}").into_bytes(), Object::Ref(picture));
                drawn.push_str(&format!("/I{i} Do "));
            }
            drawn.push('Q');
            let mut resources = Dict::new();
            resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
            let content = doc.add(Object::Stream(Stream::flate(Dict::new(), drawn.as_bytes())));
            let mut page = Dict::new();
            page.set(b"Type".to_vec(), Object::name("Page"));
            page.set(b"Resources".to_vec(), Object::Dict(resources));
            page.set(b"Contents".to_vec(), Object::Ref(content));
            let page = doc.add(Object::Dict(page));
            (doc, page, masks)
        };
        let keep = crate::ImageSettings { downsample: false, compression: crate::Compression::Retain, ..crate::ImageSettings::REDUCE };
        let settings = Settings { color: keep, gray: keep, ..Settings::default() };
        let cost = |pictures: usize, masked: bool| {
            let (mut doc, page, _) = page_of(pictures, masked);
            let mut budget = ImageBudget::with_work(u64::MAX);
            let mut report = Report::default();
            run(&mut doc, &[page], &settings, &mut report, &mut |_| true, &mut budget).unwrap();
            assert_eq!(report.images_refused, 0);
            u64::MAX - budget.work_left()
        };
        let mask = cost(1, true) - cost(1, false);
        assert!(mask > 0);
        let (mut doc, page, masks) = page_of(3, true);
        let before: Vec<_> = masks.iter().map(|m| doc.get(*m)).collect();
        let mut budget = ImageBudget::with_work(cost(3, false) + 2 * mask);
        let mut report = Report::default();
        let mut last = None;
        let mut progress = |stage: Stage| {
            if let Stage::Images { done, total } = stage {
                last = Some((done, total));
            }
            true
        };
        run(&mut doc, &[page], &settings, &mut report, &mut progress, &mut budget).unwrap();
        assert_eq!((report.images, report.images_refused), (6, 1), "{report:?}");
        assert_eq!(last, Some((6, 6)), "three pictures and their three masks");
        assert!(masks.iter().zip(&before).all(|(m, b)| doc.get(*m) == *b), "every mask stays as it was");
    }

    /// An image the allowance ran out on between being packed and being resampled is rewritten,
    /// as the packed one, so it isn't one that stayed as it was.
    #[test]
    fn a_packed_image_isnt_counted_as_refused() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let samples: Vec<u8> = (0..256 * 256)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                if seed & 1 == 0 { 0 } else { 255 }
            })
            .collect();
        let mut doc = Document::new_empty();
        let mut dict = Dict::new();
        dict.set(b"Subtype".to_vec(), Object::name("Image"));
        dict.set(b"Width".to_vec(), Object::Int(256));
        dict.set(b"Height".to_vec(), Object::Int(256));
        dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let image = Stream::flate(dict, &samples);
        let read = (image.raw.len() + samples.len()) as u64 + craft_pdf::filters::FLATE_READ_WORK * image.raw.len() as u64 + 256 * 256;
        let original = doc.add(Object::Stream(image.clone()));
        let mut xobjects = Dict::new();
        xobjects.set(b"I0".to_vec(), Object::Ref(original));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), b"q 10 0 0 10 0 0 cm /I0 Do Q")));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        page.set(b"Contents".to_vec(), Object::Ref(content));
        let page = doc.add(Object::Dict(page));
        let settings = Settings { mono: MonoSettings { compression: MonoCompression::CcittG4, ..MonoSettings::REDUCE }, ..Settings::default() };
        let mut report = Report::default();
        let mut budget = ImageBudget::with_work(read);
        run(&mut doc, &[page], &settings, &mut report, &mut |_| true, &mut budget).unwrap();
        assert_eq!(budget.refused(), 1, "its second read was refused");
        assert_eq!(report.images_refused, 0, "{report:?}");
        assert_eq!(report.images_recompressed + report.images_resampled, 1, "{report:?}");
        assert!(matches!(&*doc.get(original), Object::Stream(s) if *s != image));
    }

    /// An image the run has no use for stayed as it was too, but nothing refused it: this one is
    /// too small to compress and drawn at no more than its size.
    #[test]
    fn an_image_left_alone_isnt_counted_as_refused() {
        let mut doc = Document::new_empty();
        let mut dict = Dict::new();
        dict.set(b"Subtype".to_vec(), Object::name("Image"));
        dict.set(b"Width".to_vec(), Object::Int(8));
        dict.set(b"Height".to_vec(), Object::Int(8));
        dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let image = doc.add(Object::Stream(Stream::flate(dict, &[0x80; 64])));
        let mut xobjects = Dict::new();
        xobjects.set(b"I0".to_vec(), Object::Ref(image));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), b"q 72 0 0 72 0 0 cm /I0 Do Q")));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        page.set(b"Contents".to_vec(), Object::Ref(content));
        let page = doc.add(Object::Dict(page));
        let mut report = Report::default();
        run(&mut doc, &[page], &Settings::default(), &mut report, &mut |_| true, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        assert_eq!((report.images, report.images_refused), (1, 0), "{report:?}");
    }

    /// A JPEG pays for its samples before it is decoded, however few bytes it takes: past what is
    /// left it isn't, and counts as refused.
    #[test]
    fn a_jpeg_pays_for_its_samples() {
        let mut dict = Dict::new();
        dict.set(b"Width".to_vec(), Object::Int(16));
        dict.set(b"Height".to_vec(), Object::Int(8));
        dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        dict.set(b"ColorSpace".to_vec(), Object::name("DeviceRGB"));
        let jpeg = image_stream(&dict, &[120; 16 * 8 * 3], 3, (16, 8), Compression::Jpeg(60), false, FlatePredictor::Off).expect("a JPEG");
        let doc = Document::new_empty();
        let cost = 2 * 16 * 8 * 3 + 4 * jpeg.raw.len() as u64;
        let mut budget = ImageBudget::with_work(cost);
        assert_eq!(pixels(&doc, &jpeg, 3, &mut budget).map(|p| p.len()), Some(16 * 8 * 3));
        assert_eq!((budget.work_left(), budget.refused()), (0, 0), "exactly that");
        let mut budget = ImageBudget::with_work(cost - 1);
        assert!(pixels(&doc, &jpeg, 3, &mut budget).is_none());
        assert_eq!((budget.work_left(), budget.refused()), (0, 1));
    }

    /// A soft mask resampled with its image is read from the same allowance as the image.
    #[test]
    fn a_soft_mask_resampled_with_its_image_spends_the_allowance() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let noise: Vec<u8> = (0..256 * 256)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        let image = |space: &str| {
            let mut dict = Dict::new();
            dict.set(b"Subtype".to_vec(), Object::name("Image"));
            dict.set(b"Width".to_vec(), Object::Int(256));
            dict.set(b"Height".to_vec(), Object::Int(256));
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
            dict.set(b"ColorSpace".to_vec(), Object::name(space));
            Stream::flate(dict, &noise)
        };
        let mut doc = Document::new_empty();
        let mask = image("DeviceGray");
        let cost = (mask.raw.len() + noise.len()) as u64 + craft_pdf::filters::FLATE_READ_WORK * mask.raw.len() as u64 + 256 * 256;
        let masked = doc.add(Object::Stream(mask));
        let mut with_mask = image("DeviceGray");
        with_mask.dict.set(b"SMask".to_vec(), Object::Ref(masked));
        let spent = |s: &Stream| {
            let mut budget = ImageBudget::with_work(u64::MAX);
            process(&doc, s, 720.0, (&Settings::default().gray, FlatePredictor::Off), 1, false, &mut budget).expect("resampled, and smaller");
            u64::MAX - budget.work_left()
        };
        assert_eq!(spent(&with_mask), spent(&image("DeviceGray")) + cost);
    }

    /// Decoded only to be resampled, what can't be averaged whatever it holds isn't decoded, so it
    /// takes nothing from the images that can be, and isn't counted as refused past the allowance.
    #[test]
    fn a_jbig2_image_that_cant_be_averaged_spends_nothing() {
        let image = |edit: &dyn Fn(&mut Dict)| {
            let mut dict = Dict::new();
            dict.set(b"Subtype".to_vec(), Object::name("Image"));
            dict.set(b"Width".to_vec(), Object::Int(16));
            dict.set(b"Height".to_vec(), Object::Int(2));
            dict.set(b"BitsPerComponent".to_vec(), Object::Int(1));
            dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            dict.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
            edit(&mut dict);
            Stream::from_raw(dict, craft_pdf::filters::encode_jbig2_generic(&[0xF0; 4], 16, 2).unwrap())
        };
        let spent_at = |target_ppi: f64, s: &Stream, defaults: bool| {
            let settings = MonoSettings { compression: MonoCompression::Retain, above_ppi: 100.0, target_ppi, ..MonoSettings::REDUCE };
            let mut budget = ImageBudget::with_work(u64::MAX);
            let _ = mono(&Document::new_empty(), s, 720.0, defaults, (&settings, FlatePredictor::Off), &mut budget);
            u64::MAX - budget.work_left()
        };
        let spent = |s: &Stream, defaults: bool| spent_at(300.0, s, defaults);
        let plain = image(&|_| {});
        assert_eq!(spent_at(720.0, &plain, false), 0, "already at the target");
        assert!(spent_at(719.0, &plain, false) > 0, "just above it");
        assert!(spent(&plain, false) > 0, "one that can be averaged is decoded");
        assert_eq!(spent(&plain, true), 0, "drawn where a device colour space is remapped");
        let width = |w: i64| image(&move |d| d.set(b"Width".to_vec(), Object::Int(w)));
        let widest = i64::from(craft_pdf::filters::MAX_CCITT_COLUMNS);
        assert!(spent(&width(widest), false) > 0, "the widest that can be averaged is decoded");
        assert_eq!(spent(&width(widest + 1), false), 0, "too wide to average");
        let tinted = image(&|d| d.set(b"ColorSpace".to_vec(), Object::Array(vec![Object::name("CalGray"), Object::Dict(Dict::new())])));
        assert_eq!(spent(&tinted, false), 0, "no way to tell which sample is dark");
    }

    /// A JPEG larger than its dictionary says is refused from its header, before its pixels are decoded.
    #[test]
    fn a_jpeg_of_another_size_than_its_dictionary_is_not_decoded() {
        let data = jpeg(&vec![128; 1000 * 1000], 1, 1000, 1000, 50).unwrap_or_default();
        let stream = |w: i64, h: i64| {
            let mut dict = Dict::new();
            dict.set(b"Width".to_vec(), Object::Int(w));
            dict.set(b"Height".to_vec(), Object::Int(h));
            dict.set(b"Filter".to_vec(), Object::name("DCTDecode"));
            Stream::from_raw(dict, data.clone())
        };
        DECODED_PIXELS.with(|c| c.set(0));
        assert!(pixels(&Document::new_empty(), &stream(10, 10), 1, &mut ImageBudget::with_work(u64::MAX)).is_none());
        assert_eq!(DECODED_PIXELS.with(|c| c.get()), 0, "pixels decoded");
        assert_eq!(pixels(&Document::new_empty(), &stream(1000, 1000), 1, &mut ImageBudget::with_work(u64::MAX)).map(|p| p.len()), Some(1000 * 1000));
    }

    /// Resampling goes through no more than one of the two sizes holds, whatever their proportions:
    /// the first three shapes asked for 160 GB and more on the way, and that aborted the process.
    /// The last two would ask for 10 GB and 30 GB if they went across first, which is why the way
    /// round depends on the shapes. A flat picture stays flat, and pictures of ordinary proportions
    /// resample as they always did.
    #[test]
    fn resampling_across_proportions_takes_the_memory_of_neither_product() {
        let shapes = [
            (100_000u32, 1u32, 1u32, 100_000u32, 1usize),
            (1_000_000, 1, 4, 100_000, 1),
            (100_000, 1, 1, 100_000, 3),
            (1, 100_000, 100_000, 1, 1),
            (1, 100_000, 100_000, 1, 3),
        ];
        for (w, h, nw, nh, n) in shapes {
            let px = vec![0x60; (w * h) as usize * n];
            let out = resample(&px, n, w, h, nw, nh).unwrap();
            assert_eq!(out.len(), (nw * nh) as usize * n);
            assert!(out.iter().all(|v| v.abs_diff(0x60) <= 1), "{w} × {h} to {nw} × {nh}");
        }
        let (w, h, nw, nh) = (40u32, 30u32, 20u32, 15u32);
        let px: Vec<u8> = (0..w * h).map(|i| (i * 7 % 251) as u8).collect();
        let image = image::GrayImage::from_raw(w, h, px.clone()).unwrap();
        let direct = image::imageops::resize(&image, nw, nh, image::imageops::FilterType::CatmullRom).into_raw();
        assert_eq!(resample(&px, 1, w, h, nw, nh).unwrap(), direct, "as it was");
    }

    /// The long way round is for proportions far apart: up to a quarter over the larger picture the
    /// buffer is no danger, and that scales as it always did, to the byte. Noise, as a flat picture comes
    /// out the same either way.
    #[test]
    fn proportions_up_to_the_limit_resample_as_they_did() {
        let noise = |w: u32, h: u32| -> Vec<u8> {
            let mut seed = 0x2545_F491_4F6C_DD1Du64;
            (0..w * h)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed as u8
                })
                .collect()
        };
        let direct = |px: &[u8], w, h, nw, nh| {
            let image = image::GrayImage::from_raw(w, h, px.to_vec()).unwrap();
            image::imageops::resize(&image, nw, nh, image::imageops::FilterType::CatmullRom).into_raw()
        };
        // Each exactly a quarter over the larger: the source's size, then the target's.
        for (w, h, nw, nh) in [(25, 16, 10, 20), (20, 5, 16, 25)] {
            let px = noise(w, h);
            assert_eq!(resample(&px, 1, w, h, nw, nh).unwrap(), direct(&px, w, h, nw, nh), "{w} × {h} to {nw} × {nh}");
        }
        // A step past it goes the long way, which is how to tell.
        let px = noise(25, 15);
        assert_ne!(resample(&px, 1, 25, 15, 10, 20).unwrap(), direct(&px, 25, 15, 10, 20));
        // A picture of the size asked for comes through as it is.
        let px = noise(20, 10);
        assert_eq!(resample(&px, 1, 20, 10, 20, 10).unwrap(), px);
    }
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{DecodeBudget, Dict, Document, MAX_PAGE_DECODED, Object, Stream};

    #[test]
    fn repeated_content_references_share_one_decode_budget() {
        let mut doc = Document::new_empty();
        let stream = doc.add(Stream::flate(Dict::new(), &vec![b' '; 1 << 20]));
        let contents = Object::Array(vec![Object::Ref(stream); 300]);
        let data = super::content_bytes(&doc, &contents, &mut DecodeBudget::page());
        assert!(data.is_none_or(|d| d.len() <= MAX_PAGE_DECODED + 300));
    }
}

#[cfg(test)]
mod downsample_tests {
    use super::{dark_is_one, downsample_bits};
    use craft_pdf::cos::{Dict, Document, Object};

    /// [`downsample_bits`] the slow way: each new pixel's area against every source pixel's.
    fn naive(data: &[u8], w: u32, h: u32, nw: u32, nh: u32, dark_one: bool) -> Vec<u8> {
        let (stride, nstride) = ((w as usize).div_ceil(8), (nw as usize).div_ceil(8));
        let (w, h, nw, nh) = (u64::from(w), u64::from(h), u64::from(nw), u64::from(nh));
        let mut out = vec![0u8; nstride * nh as usize];
        for j in 0..nh {
            for i in 0..nw {
                let mut ones = 0;
                for y in 0..h {
                    for x in 0..w {
                        let across = ((i + 1) * w).min((x + 1) * nw).saturating_sub((i * w).max(x * nw));
                        let down = ((j + 1) * h).min((y + 1) * nh).saturating_sub((j * h).max(y * nh));
                        if data[y as usize * stride + x as usize / 8] & (0x80 >> (x % 8)) != 0 {
                            ones += across * down;
                        }
                    }
                }
                if 2 * ones > w * h || (dark_one && 2 * ones == w * h) {
                    out[j as usize * nstride + i as usize / 8] |= 0x80 >> (i % 8);
                }
            }
        }
        out
    }

    #[test]
    fn each_new_pixel_takes_the_sample_covering_more_of_it() {
        // 4 × 2 to 2 × 1: three 1s of four on the left, none on the right.
        assert_eq!(downsample_bits(&[0b1100_0000, 0b1000_0000], 4, 2, 2, 1, false).map(|(out, _)| out), Some(vec![0b1000_0000]));
        // A tie gives the dark sample: 0, black in grey, so a black line half a new pixel wide
        // stays (the second of four white columns is black); a white one that thin on black doesn't.
        assert_eq!(downsample_bits(&[0b1011_0000, 0b1011_0000], 4, 2, 2, 1, false).map(|(out, _)| out), Some(vec![0b0100_0000]));
        assert_eq!(downsample_bits(&[0b0100_0000, 0b0100_0000], 4, 2, 2, 1, false).map(|(out, _)| out), Some(vec![0]));
        // With 1 the dark sample (an inverting decode array, a separation), that line is a 1.
        assert_eq!(downsample_bits(&[0b0100_0000, 0b0100_0000], 4, 2, 2, 1, true).map(|(out, _)| out), Some(vec![0b1000_0000]));
        assert_eq!(downsample_bits(&[0b1011_0000, 0b1011_0000], 4, 2, 2, 1, true).map(|(out, _)| out), Some(vec![0b1100_0000]));
        // The same size gives the same bits; padding bits are 0.
        assert_eq!(downsample_bits(&[0b1010_1111], 3, 1, 3, 1, false).map(|(out, _)| out), Some(vec![0b1010_0000]));
        // 3 to 2 across: the middle column counts half to each new one.
        assert_eq!(downsample_bits(&[0b1100_0000], 3, 1, 2, 1, false).map(|(out, _)| out), Some(vec![0b1000_0000]));
    }

    /// The dark sample: 0 in grey and of an image mask, the other way round with an inverting decode
    /// array; none known for a separation, nor for an indexed image without a palette (see the next
    /// test), nor with a decode array that isn't two numbers.
    #[test]
    fn the_dark_sample_follows_the_colour_space_and_decode_array() {
        let doc = Document::new_empty();
        let image = |entries: &[(&str, Object)]| {
            let mut d = Dict::new();
            for (k, v) in entries {
                d.set(k.as_bytes().to_vec(), v.clone());
            }
            d
        };
        let inverted = ("Decode", Object::Array(vec![1.into(), 0.into()]));
        let grey = ("ColorSpace", Object::name("DeviceGray"));
        let mask = ("ImageMask", Object::Bool(true));
        let separation =
            ("ColorSpace", Object::Array(vec![Object::name("Separation"), Object::name("Spot"), Object::name("DeviceCMYK"), Object::Null]));
        let indexed = ("ColorSpace", Object::Array(vec![Object::name("Indexed"), Object::name("DeviceGray"), 1.into(), Object::Null]));
        for (entries, dark_one) in [
            (vec![grey.clone()], Some(false)),
            (vec![grey, inverted.clone()], Some(true)),
            (vec![mask.clone()], Some(false)),
            (vec![mask, inverted.clone()], Some(true)),
            (vec![separation.clone()], None),
            (vec![separation, inverted.clone()], None),
            // A palette that isn't there says nothing.
            (vec![indexed.clone()], None),
            (vec![indexed, inverted], None),
            (vec![("ColorSpace", Object::name("DeviceGray")), ("Decode", Object::Array(vec![Object::name("x"), 0.into()]))], None),
        ] {
            assert_eq!(dark_is_one(&doc, &image(&entries)), dark_one, "{entries:?}");
        }
    }

    /// An indexed image's dark sample is the one picking the darker palette entry, after its decode
    /// array: over DeviceGray and DeviceRGB (by luma, each weight checked), with the table a string
    /// or a stream, directly or by reference. Another base (CMYK, calibrated, an ICC profile, a
    /// resource name), two entries alike, an entry the table doesn't hold, and a `hival` past 255
    /// say nothing.
    #[test]
    fn an_indexed_images_palette_says_which_sample_is_dark() {
        let mut doc = Document::new_empty();
        let string = |bytes: &[u8]| Object::String(craft_pdf::cos::PdfString::literal(bytes.to_vec()));
        let referenced = doc.add(string(&[255, 0]));
        let stream = doc.add(Object::Stream(craft_pdf::cos::Stream::flate(Dict::new(), &[0, 0, 0, 255, 255, 255])));
        let cal = |name: &str| Object::Array(vec![Object::name(name), Object::Dict(Dict::new())]);
        let indexed = |base: Object, hival: i64, table: Object| {
            let mut d = Dict::new();
            d.set(b"ColorSpace".to_vec(), Object::Array(vec![Object::name("Indexed"), base, hival.into(), table]));
            d
        };
        let inverted = |mut d: Dict| {
            d.set(b"Decode".to_vec(), Object::Array(vec![1.into(), 0.into()]));
            d
        };
        for (d, dark_one, what) in [
            (indexed(Object::name("DeviceGray"), 1, string(&[0, 255])), Some(false), "grey, black first"),
            (indexed(Object::name("DeviceGray"), 1, string(&[255, 0])), Some(true), "grey, white first"),
            (indexed(Object::name("DeviceGray"), 1, string(&[90, 89])), Some(true), "two greys a step apart"),
            (inverted(indexed(Object::name("DeviceGray"), 1, string(&[255, 0]))), Some(false), "white first, inverted"),
            (indexed(Object::name("DeviceGray"), 1, Object::Ref(referenced)), Some(true), "the table by reference"),
            (indexed(Object::name("DeviceRGB"), 1, Object::Ref(stream)), Some(false), "RGB in a stream"),
            (indexed(Object::name("DeviceRGB"), 1, string(&[255, 255, 0, 0, 0, 255])), Some(true), "yellow, then blue"),
            // Pure red (76,245) is lighter than pure blue (29,070), and darker than green (149,685).
            (indexed(Object::name("DeviceRGB"), 1, string(&[255, 0, 0, 0, 0, 255])), Some(true), "red, then blue"),
            (indexed(Object::name("DeviceRGB"), 1, string(&[255, 0, 0, 0, 255, 0])), Some(false), "red, then green"),
            (indexed(Object::name("DeviceRGB"), 1, string(&[0, 0, 255, 0, 255, 0])), Some(false), "blue, then green"),
            // Blue (29,070) is lighter than grey 20 (20,000): the blue weight decides it.
            (indexed(Object::name("DeviceRGB"), 1, string(&[0, 0, 255, 20, 20, 20])), Some(true), "blue, then dark grey"),
            (indexed(Object::name("DeviceCMYK"), 1, string(&[0, 0, 0, 0, 0, 0, 0, 255])), None, "CMYK"),
            (indexed(cal("CalGray"), 1, string(&[200, 20])), None, "calibrated grey"),
            (indexed(cal("ICCBased"), 1, string(&[0, 255])), None, "an ICC profile"),
            (indexed(Object::name("CS0"), 1, string(&[0, 255])), None, "a resource name"),
            (indexed(Object::name("DeviceGray"), 1, string(&[7, 7])), None, "two entries alike"),
            (indexed(Object::name("DeviceGray"), 1, string(&[0])), None, "a table of one entry"),
            (indexed(Object::name("DeviceGray"), 0, string(&[0, 255])), None, "hival 0: both samples pick entry 0"),
            (indexed(Object::name("DeviceGray"), 256, string(&[0, 255])), None, "hival past 255"),
        ] {
            assert_eq!(dark_is_one(&doc, &d), dark_one, "{what}");
        }
    }

    #[test]
    fn what_it_cannot_resample_is_none() {
        assert_eq!(downsample_bits(&[0; 2], 4, 2, 5, 1, false).map(|(out, _)| out), None, "wider");
        assert_eq!(downsample_bits(&[0; 2], 4, 2, 2, 3, false).map(|(out, _)| out), None, "taller");
        assert_eq!(downsample_bits(&[0; 2], 4, 2, 0, 1, false).map(|(out, _)| out), None);
        assert_eq!(downsample_bits(&[0; 1], 4, 2, 2, 1, false).map(|(out, _)| out), None, "short rows");
        assert_eq!(downsample_bits(&[], u32::MAX, u32::MAX, 1, 1, true).map(|(out, _)| out), None);
    }

    proptest::proptest! {
        /// Any bitmap, to any size no larger, with either sample the dark one, gives what the slow
        /// way gives; all 1s stay all 1s.
        #[test]
        fn it_matches_the_slow_way(
            w in 1u32..40,
            h in 1u32..16,
            nw_part in 0.0f64..1.0,
            nh_part in 0.0f64..1.0,
            seed in proptest::collection::vec(0u8..=255, 1..64),
            dark_one: bool,
        ) {
            let (nw, nh) = (1 + (f64::from(w - 1) * nw_part) as u32, 1 + (f64::from(h - 1) * nh_part) as u32);
            let len = (w as usize).div_ceil(8) * h as usize;
            let data: Vec<u8> = seed.iter().cycle().take(len).copied().collect();
            proptest::prop_assert_eq!(downsample_bits(&data, w, h, nw, nh, dark_one).map(|(out, _)| out), Some(naive(&data, w, h, nw, nh, dark_one)));
            let white = downsample_bits(&vec![0xFF; len], w, h, nw, nh, dark_one).map(|(out, _)| out).unwrap();
            proptest::prop_assert_eq!(white, naive(&vec![0xFF; len], w, h, nw, nh, dark_one));
            proptest::prop_assert!(naive(&vec![0xFF; len], w, h, nw, nh, dark_one).iter().any(|b| *b != 0));
        }
    }
}

#[cfg(test)]
mod pack_tests {
    use super::{Pixel, packed_rows};

    /// Rows of one pixel of one bit, 1 white: each packed as it is.
    const WHITE_IS_1: Pixel = |v| Some(v == [1]);

    /// [`packed_rows`] packs rows it can read whole, and refuses any other shape, without reading
    /// past a row or allocating more than its samples: no pixels in a row, no components, samples
    /// of 3 bits, several components under 8 bits, rows shorter than their pixels, and a width far
    /// past the samples.
    #[test]
    fn packed_rows_refuses_rows_it_cannot_read_whole() {
        let samples = [0x80, 0x00, 0x80, 0x00];
        assert_eq!(packed_rows(&samples, 1, 1, 4, (1, 1, WHITE_IS_1)), Some(vec![0x80, 0x00, 0x80, 0x00]));
        for (row_len, w, n, bpc) in [(1, 0, 1, 1), (1, 1, 0, 8), (1, 1, 1, 3), (1, 1, 2, 4), (1, 9, 1, 1), (1, usize::MAX / 8, 1, 1)] {
            assert_eq!(packed_rows(&samples, row_len, w, 4, (n, bpc, WHITE_IS_1)), None, "row of {row_len} for {w} × {n} × {bpc}");
        }
    }
}
