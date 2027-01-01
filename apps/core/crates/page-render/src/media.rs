//! Raster decoding, media lifetime, and metafile drawing.
use std::{
    borrow::Borrow,
    cell::RefCell,
    collections::{HashMap, HashSet, hash_map::Entry as MapEntry},
    hash::Hash,
    mem::{size_of, size_of_val},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use document::{Document, picfx::PicFx};
use image::DynamicImage;
use layout::{Page, display::Draw};
use metafile::{ClipPath, Item, Picture, PlacedClip, PlacedItem, Seg, Tile};
use units::{
    MAX_DECODED_BYTES,
    picture::{self, Refusal},
};
use vello_cpu::{
    Image, ImageSource, Pixmap, RenderContext,
    color::PremulRgba8,
    kurbo::{self, Affine, Rect, Shape},
    peniko::{self, Extend, Fill, ImageQuality, ImageSampler},
};

pub(crate) const CACHE_BYTES: usize = 128 << 20;
const CACHE_ENTRIES: usize = 256;
const CHANNELS: usize = 4;
const HEADER: usize = size_of::<usize>() * 2;

pub(crate) fn lock<T: Default>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(cache) => cache,
        Err(interrupted) => {
            // A panic may leave a queue and its charges out of step. These
            // caches can be rebuilt from the immutable document or glyph data.
            let mut cache = interrupted.into_inner();
            *cache = T::default();
            mutex.clear_poison();
            cache
        }
    }
}

/// Each cache entry borrows its encoded source allocation. A new allocation
/// at a media name cannot inherit the previous decoded pixels.
pub(crate) struct MediaCache<T, K = String> {
    map: HashMap<K, Entry<T>>,
    pub(crate) bytes: usize,
    time: u64,
}

struct Entry<T> {
    source: Weak<Vec<u8>>,
    value: T,
    bytes: usize,
    used_at: u64,
}

impl<T, K> Default for MediaCache<T, K> {
    fn default() -> Self {
        let map = HashMap::default();
        Self { bytes: 0, time: 0, map }
    }
}

impl<T, K: Hash + Eq> MediaCache<T, K> {
    fn renumber(&mut self) {
        let mut order: Vec<_> = self.map.values_mut().collect();
        order.sort_unstable_by_key(|entry| entry.used_at);
        self.time = order.len() as u64;
        for (index, entry) in order.into_iter().enumerate() {
            entry.used_at = index as u64 + 1;
        }
    }

    fn remove<Q: Hash + Eq + ?Sized>(&mut self, key: &Q)
    where
        K: Borrow<Q>,
    {
        if let Some(entry) = self.map.remove(key) {
            self.bytes -= entry.bytes;
        }
    }

    fn lookup<Q: Hash + Eq + ?Sized>(&mut self, key: &Q, source: &Arc<Vec<u8>>) -> Option<T>
    where
        K: Borrow<Q>,
        T: Clone,
    {
        if self.time == u64::MAX {
            self.renumber();
        }
        let entry = self.map.get_mut(key)?;
        if entry.source.as_ptr() == Arc::as_ptr(source) {
            self.time += 1;
            entry.used_at = self.time;
            return Some(entry.value.clone());
        }
        if entry.source.strong_count() == 0 {
            self.remove(key);
        }
        None
    }

    fn clean(&mut self) {
        self.map.retain(|_, entry| {
            if entry.source.strong_count() > 0 {
                true
            } else {
                self.bytes -= entry.bytes;
                false
            }
        });
    }

    fn insert_value(&mut self, key: K, source: &Arc<Vec<u8>>, value: T, size: usize, shed: impl Fn(&T) -> Option<usize>) {
        if size > CACHE_BYTES {
            return;
        }
        self.remove(&key);
        let available = CACHE_BYTES - size;
        if self.bytes > available || self.map.len() >= CACHE_ENTRIES {
            self.clean();
        }
        if self.bytes > available || self.map.len() >= CACHE_ENTRIES {
            self.make_room(available, shed);
        }
        if self.time == u64::MAX {
            self.renumber();
        }
        self.time += 1;
        self.bytes += size;
        self.map.insert(key, Entry { source: Arc::downgrade(source), value, bytes: size, used_at: self.time });
    }

    fn make_room(&mut self, available: usize, shed: impl Fn(&T) -> Option<usize>) {
        // Rank the entries themselves. Nothing copies the media names or
        // rehashes those keys while applying pressure to the cache.
        let mut ordered: Vec<_> = self.map.values_mut().collect();
        ordered.sort_unstable_by_key(|entry| entry.used_at);
        for entry in &mut ordered {
            if self.bytes <= available {
                break;
            }
            if let Some(retained) = shed(&entry.value).filter(|&retained| retained < entry.bytes) {
                self.bytes -= entry.bytes - retained;
                entry.bytes = retained;
            }
        }
        let mut remaining = ordered.len();
        let mut through = None;
        for entry in ordered {
            if self.bytes <= available && remaining < CACHE_ENTRIES {
                break;
            }
            self.bytes -= entry.bytes;
            remaining -= 1;
            through = Some(entry.used_at);
        }
        if let Some(cutoff) = through {
            self.map.retain(|_, entry| entry.used_at > cutoff);
        }
    }
}

impl<T: Clone> MediaCache<T> {
    pub(crate) fn get(&mut self, key: &str, source: &Arc<Vec<u8>>) -> Option<T> {
        self.lookup(key, source)
    }

    #[cfg(test)]
    pub(crate) fn insert(&mut self, key: &str, source: &Arc<Vec<u8>>, value: T, bytes: usize) {
        if bytes <= CACHE_BYTES {
            self.insert_value(key.to_owned(), source, value, bytes, |_| None);
        }
    }
}

const MAX_SIDE: u32 = u16::MAX as u32;
pub(crate) type Decoded = Result<RasterLevel, Refusal>;
pub(crate) type VectorCache = Mutex<MediaCache<Option<Arc<Vector>>>>;

pub(crate) fn vectors() -> &'static VectorCache {
    static STORE: OnceLock<VectorCache> = OnceLock::new();
    STORE.get_or_init(VectorCache::default)
}

pub fn decode_pixmap(data: &[u8]) -> Option<Pixmap> {
    decode_pixmap_within(data, PicFx::default(), MAX_DECODED_BYTES).ok()
}

pub fn decode_pixmap_fx(data: &[u8], effects: PicFx) -> Option<Pixmap> {
    if data.is_empty() {
        return None;
    }
    decode_pixmap_within(data, effects, MAX_DECODED_BYTES).ok()
}

pub(crate) fn decode_pixmap_within(data: &[u8], effects: PicFx, budget: u64) -> Result<Pixmap, Refusal> {
    match picture::decode_for_drawing(data, budget, MAX_SIDE) {
        Ok(pixels) => premul_image(pixels, effects).ok_or_else(|| Refusal::Broken("missing or oversized pixel rows".into())),
        Err(reason) => {
            if let Refusal::TooLarge { width, height } = &reason {
                log::warn!("picture {width}×{height} exceeds its {budget}-byte decode limit");
            }
            Err(reason)
        }
    }
}

fn bitmap_size(width: u32, height: u32) -> Option<(u16, u16, usize)> {
    let (width, height) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
    (width != 0 && height != 0).then_some((width, height, usize::from(width) * usize::from(height)))
}

fn pack([r, g, b, a]: [u8; 4]) -> PremulRgba8 {
    let apply = |sample| ((u16::from(sample) * u16::from(a) + 127) / 255) as u8;
    PremulRgba8 { r: apply(r), g: apply(g), b: apply(b), a }
}

pub(crate) fn premul_image(image: DynamicImage, effects: PicFx) -> Option<Pixmap> {
    let (width, height, count) = bitmap_size(image.width(), image.height())?;
    let tone = effects.table();
    let read = |sample: u8| tone[usize::from(sample)];
    let pixel = |r, g, b, opacity| pack([read(r), read(g), read(b), opacity]);
    let data = match image {
        DynamicImage::ImageLuma8(gray) => gray.as_raw().iter().take(count).map(|&g| pixel(g, g, g, u8::MAX)).collect::<Vec<_>>(),
        DynamicImage::ImageLumaA8(gray_alpha) => gray_alpha.as_raw().as_chunks::<2>().0.iter().take(count).map(|&[g, a]| pixel(g, g, g, a)).collect(),
        DynamicImage::ImageRgb8(rgb) => rgb.as_raw().as_chunks::<3>().0.iter().take(count).map(|&[r, g, b]| pixel(r, g, b, u8::MAX)).collect(),
        other => other.into_rgba8().as_raw().as_chunks::<4>().0.iter().take(count).map(|&[r, g, b, a]| pixel(r, g, b, a)).collect(),
    };
    (data.len() == count).then(|| Pixmap::from_parts(data, width, height))
}

pub(crate) fn premul_pixmap(width: u32, height: u32, rgba: &[u8]) -> Option<Pixmap> {
    let (width, height, count) = bitmap_size(width, height)?;
    let (pixels, tail) = rgba.as_chunks::<4>();
    if pixels.len() != count || !tail.is_empty() {
        return None;
    }
    Some(Pixmap::from_parts(pixels.iter().copied().map(pack).collect(), width, height))
}

pub fn image_size(data: &[u8]) -> Option<(u32, u32)> {
    picture::dimensions(data)
}

pub fn metafile_size(data: &[u8]) -> Option<(f32, f32, &'static str)> {
    if !metafile::is_metafile(data) {
        return None;
    }
    let (width, height) = metafile::size(data).ok()?;
    if [width, height].into_iter().any(|n| !n.is_finite() || n <= 0.0) {
        return None;
    }
    let scale = 1584.0 / width.max(height).max(1584.0);
    Some((width * scale, height * scale, if data.starts_with(&1_u32.to_le_bytes()) { "emf" } else { "wmf" }))
}

type Placement = ([u64; 4], [u32; 4], Arc<Vec<PlacedItem>>);

pub(crate) struct Vector {
    picture: Picture,
    rasters: Vec<Option<Arc<Pixmap>>>,
    pattern_colors: Vec<[u8; 4]>,
    placement: Mutex<Option<Placement>>,
    memory: usize,
}

impl Vector {
    pub(crate) fn bytes(&self) -> usize {
        self.memory
    }

    fn discard_placement(&self) -> Option<usize> {
        let mut cached = match self.placement.try_lock() {
            Ok(slot) => slot,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        cached.take().map(|_| self.memory)
    }

    fn layout(&self, target: Rect, crop: [f32; 4], keep: impl FnOnce(usize) -> bool) -> Arc<Vec<PlacedItem>> {
        let frame_key = [target.x0, target.y0, target.x1, target.y1].map(f64::to_bits);
        let crop_key = crop.map(f32::to_bits);
        let find = |slot: &Option<Placement>| {
            slot.as_ref().and_then(|(rect, saved_crop, items)| (*rect == frame_key && *saved_crop == crop_key).then(|| Arc::clone(items)))
        };
        if let Some(items) = find(&lock(&self.placement)) {
            return items;
        }

        let placed_items = self.picture.place(target, layout::crop_sides(crop));
        let cost = placement_bytes(&placed_items);
        let output = Arc::new(placed_items);
        let mut slot = lock(&self.placement);
        if let Some(result) = find(&slot) {
            return result;
        }
        *slot = keep(cost).then(|| (frame_key, crop_key, Arc::clone(&output)));
        output
    }

    fn raster(&self, index: usize) -> Option<&Arc<Pixmap>> {
        self.rasters.get(index)?.as_ref()
    }
}

fn placement_bytes(items: &Vec<PlacedItem>) -> usize {
    let fixed = size_of::<Vec<PlacedItem>>() + HEADER + items.capacity() * size_of::<PlacedItem>();
    let mut counted_paths = HashSet::new();
    let mut counted_clips = HashSet::new();
    items.iter().fold(fixed, |mut memory, item| {
        let (region, clips) = match item {
            PlacedItem::Path { region, clips, path, line, .. } => {
                memory = memory.saturating_add(size_of_val(path.elements()) + line.dash.capacity() * size_of::<f32>());
                (region, clips)
            }
            PlacedItem::Pattern { region, clips, path, .. } => {
                memory = memory.saturating_add(size_of_val(path.elements()));
                (region, clips)
            }
            PlacedItem::Bitmap { region, clips, .. } | PlacedItem::Text { region, clips, .. } => (region, clips),
        };
        if let Some(region) = region
            && counted_paths.insert(Arc::as_ptr(region))
        {
            memory = memory.saturating_add(HEADER + size_of::<kurbo::BezPath>() + size_of_val(region.elements()));
        }
        memory = memory.saturating_add(clips.capacity() * size_of::<Arc<PlacedClip>>());
        for clip in clips {
            if counted_clips.insert(Arc::as_ptr(clip)) {
                memory = memory.saturating_add(HEADER + size_of::<PlacedClip>() + clip.path_bytes());
            }
        }
        memory
    })
}

fn pixel_count(pixmap: &Pixmap) -> usize {
    usize::from(pixmap.width()) * usize::from(pixmap.height())
}

const PIXMAP_OVERHEAD: usize = size_of::<Pixmap>() + HEADER;

fn pixmap_memory(pixmap: &Pixmap) -> usize {
    (pixel_count(pixmap).saturating_mul(CHANNELS)).saturating_add(PIXMAP_OVERHEAD)
}

#[cfg(test)]
pub(crate) fn geometry_bytes(picture: &Picture) -> usize {
    geometry_memory(picture)
}

fn geometry_memory(picture: &Picture) -> usize {
    let mut seen_tiles = HashSet::new();
    let mut seen_clips = HashSet::new();
    let initial = picture.items.capacity() * size_of::<Item>();
    let segment_cost = |segments: &Vec<Seg>| segments.capacity() * size_of::<Seg>();
    let mut count_clip = |clip: &Arc<ClipPath>| {
        if seen_clips.insert(Arc::as_ptr(clip)) { HEADER + size_of::<ClipPath>() + segment_cost(clip.geometry()) } else { 0 }
    };
    picture.items.iter().fold(initial, |total, item| {
        let (own, region, clips) = match item {
            Item::Bitmap { region, clips, .. } => (0, region, clips),
            Item::Path { segs, line, region, clips, .. } => (segment_cost(segs) + line.dash.capacity() * size_of::<f32>(), region, clips),
            Item::Pattern { segs, tile, region, clips, .. } => {
                let tile_memory = if seen_tiles.insert(Arc::as_ptr(tile)) { HEADER + size_of::<Tile>() + tile.rgba.capacity() } else { 0 };
                (segment_cost(segs) + tile_memory, region, clips)
            }
            Item::Text(t) => {
                let bytes = size_of_val(t.as_ref()) + t.text.capacity() + t.dx.capacity() * size_of::<f32>() + t.font.family.capacity();
                (bytes, &t.region, &t.clips)
            }
        };
        let mut total = total
            .saturating_add(own)
            .saturating_add(region.as_ref().map_or(0, |r| r.capacity() * size_of::<[f32; 4]>()))
            .saturating_add(clips.capacity() * size_of::<Arc<ClipPath>>());
        for clip in clips {
            total = total.saturating_add(count_clip(clip));
        }
        total
    })
}

impl MediaCache<Option<Arc<Vector>>> {
    fn publish_vector(&mut self, key: &str, data: &Arc<Vec<u8>>, parsed: Option<Arc<Vector>>) -> Option<Arc<Vector>> {
        // A concurrent request may have published either success or failure.
        if let Some(ready) = self.lookup(key, data) {
            return ready;
        }
        let bytes = parsed.as_deref().map_or(0, Vector::bytes);
        if bytes <= CACHE_BYTES {
            self.insert_value(key.into(), data, parsed.clone(), bytes, |entry| entry.as_ref()?.discard_placement());
        }
        parsed
    }
}

pub(crate) fn vector_for(cache: &VectorCache, doc: &Document, name: &str) -> Option<Arc<Vector>> {
    let data = doc.media.get(name).filter(|raw| metafile::is_metafile(raw))?;
    let cached = lock(cache).lookup(name, data);
    cached.unwrap_or_else(|| {
        let parsed = build_vector(data).map(Arc::new);
        if parsed.is_none() {
            // Bound diagnostic output for document-provided media paths.
            log::warn!("unreadable metafile {:?}", name.chars().take(192).collect::<String>());
        }
        lock(cache).publish_vector(name, data, parsed)
    })
}

pub(crate) fn placed_for(
    cache: &VectorCache,
    doc: &Document,
    key: &str,
    vector: &Arc<Vector>,
    target: &Rect,
    crop: &[f32; 4],
) -> Arc<Vec<PlacedItem>> {
    vector.layout(*target, *crop, |additional| {
        let Some(source) = doc.media.get(key) else { return false };
        let mut cache = lock(cache);
        if !cache.get(key, source).flatten().is_some_and(|retained| Arc::ptr_eq(&retained, vector)) {
            return false;
        }
        let expanded = vector.memory.saturating_add(additional);
        let others = cache.bytes - cache.map[key].bytes;
        if expanded > CACHE_BYTES.saturating_sub(others) {
            cache.clean();
        }
        let total = cache.bytes;
        let Some(entry) = cache.map.get_mut(key) else { return false };
        let available = CACHE_BYTES.saturating_sub(total - entry.bytes);
        let fits = expanded <= available;
        let cost = if fits { expanded } else { vector.memory };
        cache.bytes = total - entry.bytes + cost;
        if let Some(entry) = cache.map.get_mut(key) {
            entry.bytes = cost;
        }
        fits
    })
}

pub(crate) fn build_vector(source: &[u8]) -> Option<Vector> {
    let mut picture = metafile::parse(source).ok()?;
    if !picture.has_size() {
        return None;
    }

    let count = picture.items.len();
    let mut rasters = vec![None; count];
    let mut pattern_colors = vec![[0; 4]; count];
    let mut tiles = HashMap::<*const Tile, (Option<Arc<Pixmap>>, [u8; 4])>::new();
    let base_cost = geometry_memory(&picture)
        .saturating_add(size_of::<Vector>() + HEADER)
        .saturating_add(count * (size_of::<Option<Arc<Pixmap>>>() + size_of::<[u8; 4]>()));
    let mut fixed = base_cost;

    let (mut total_pixels, mut bitmap_count) = (0usize, 0usize);
    for (index, item) in picture.items.iter().enumerate() {
        match item {
            Item::Pattern { tile, .. } => {
                let (bitmap, average) = tiles.entry(Arc::as_ptr(tile)).or_insert_with(|| {
                    let bitmap = premul_pixmap(tile.dimensions[0], tile.dimensions[1], &tile.rgba).map(Arc::new);
                    fixed = fixed.saturating_add(bitmap.as_deref().map_or(0, pixmap_memory));
                    (bitmap, layout::metafile_average_color(&tile.rgba))
                });
                rasters[index] = bitmap.clone();
                pattern_colors[index] = *average;
            }
            Item::Bitmap { width, height, rgba, .. } => {
                if let Some((_, _, pixels)) = bitmap_size(*width, *height)
                    && rgba.len() == pixels.saturating_mul(CHANNELS)
                {
                    total_pixels = total_pixels.saturating_add(pixels);
                    bitmap_count += 1;
                }
            }
            _ => {}
        }
    }

    // Size raster samples before allocating them. Large metafiles otherwise
    // retain both straight RGBA and premultiplied copies at peak memory use.
    let allowance = vector_pixel_allowance(total_pixels, bitmap_count, fixed);
    let mut memory = fixed;
    for (index, item) in picture.items.iter_mut().enumerate() {
        let Some((width, height, data)) = item.take_pixels() else { continue };
        let Some((width, height, count)) = bitmap_size(width, height) else { continue };
        let (pixels, tail) = data.as_chunks::<4>();
        if pixels.len() != count || !tail.is_empty() {
            continue;
        }
        let mut samples = pixels.iter().copied().map(pack);
        let (w, h) = (usize::from(width), usize::from(height));
        let factor = fit_factor(w, h, proportional(allowance, count, total_pixels));
        let bitmap = if factor == 1 {
            Pixmap::from_parts(samples.collect(), width, height)
        } else {
            reduce_blocks(w, h, factor, (w, h), 1, |_, _| samples.next().unwrap_or(PremulRgba8 { r: 0, g: 0, b: 0, a: 0 }))
        };
        memory = memory.saturating_add(pixmap_memory(&bitmap));
        rasters[index] = Some(Arc::new(bitmap));
    }

    Some(Vector { picture, rasters, pattern_colors, placement: Mutex::new(None), memory })
}

fn vector_pixel_allowance(pixels: usize, bitmaps: usize, geometry: usize) -> usize {
    let fixed = bitmaps.saturating_mul(PIXMAP_OVERHEAD);
    if pixels.saturating_mul(CHANNELS).saturating_add(fixed).saturating_add(geometry) <= CACHE_BYTES {
        return pixels;
    }
    let working = CACHE_BYTES / 8;
    let preferred = working.saturating_sub(geometry).max(working / 2);
    let maximum = CACHE_BYTES.saturating_sub(geometry);
    preferred.min(maximum).saturating_sub(fixed) / CHANNELS
}

fn proportional(allowance: usize, part: usize, total: usize) -> usize {
    (allowance as u128 * part as u128 / total.max(1) as u128) as usize
}

#[cfg(test)]
pub(crate) fn fit_cache(mut pixmaps: Vec<Option<Pixmap>>, geometry: usize) -> Vec<Option<Pixmap>> {
    let mut count = 0;
    let pixels = pixmaps.iter().flatten().fold(0usize, |total, raster| {
        count += 1;
        total.saturating_add(pixel_count(raster))
    });
    let allowance = vector_pixel_allowance(pixels, count, geometry);
    for raster in pixmaps.iter_mut().flatten() {
        if let Some(reduced) = shrink(raster, proportional(allowance, pixel_count(raster), pixels) as u64) {
            *raster = reduced;
        }
    }
    pixmaps
}

fn rgba([r, g, b, a]: [u8; 4]) -> peniko::Color {
    peniko::Color::from_rgba8(r, g, b, a)
}

fn winding(even_odd: bool) -> Fill {
    if even_odd { Fill::EvenOdd } else { Fill::NonZero }
}

fn image_paint(pixmap: &Arc<Pixmap>, sampler: ImageSampler) -> Image {
    Image { image: ImageSource::Pixmap(Arc::clone(pixmap)), sampler }
}

/// Play the metafile display list in page coordinates. Its brush coordinates
/// can differ from the geometry transform, which matters for stretched DIBs
/// and rotated tile fills.
pub(crate) fn draw_vector(ctx: &mut RenderContext, vector: &Vector, bounds: &Rect, items: &[PlacedItem], alpha: f32, viewport: Affine) {
    let opacity = if alpha.is_finite() { alpha.clamp(0., 1.) } else { 1. };
    if opacity == 0. {
        return;
    }
    ctx.set_transform(viewport);
    ctx.set_fill_rule(Fill::NonZero);
    if opacity < 1. {
        ctx.push_opacity_layer(opacity);
    }
    ctx.push_clip_layer(&bounds.to_path(0.1));
    let (sx, sy) = axis_scales(viewport);
    let mean_scale = (sx + sy) * 0.5;
    let device_pixel = if mean_scale.is_finite() && mean_scale > 1.0e-9 { mean_scale.recip() } else { 1. };

    for instruction in items {
        let (region, clips) = match instruction {
            PlacedItem::Bitmap { region, clips, .. }
            | PlacedItem::Path { region, clips, .. }
            | PlacedItem::Pattern { region, clips, .. }
            | PlacedItem::Text { region, clips, .. } => (region, clips),
        };
        ctx.set_fill_rule(Fill::NonZero);
        if let Some(region) = region {
            ctx.push_clip_layer(region);
        }
        for clip in clips {
            ctx.set_fill_rule(winding(clip.even_odd()));
            ctx.push_clip_layer(clip.geometry());
        }

        match instruction {
            PlacedItem::Path { path, fill, stroke, line, even_odd, .. } if crate::path_extent_ok(viewport, path) => {
                if let Some(color) = fill {
                    ctx.set_fill_rule(winding(*even_odd));
                    ctx.set_paint(rgba(*color));
                    ctx.fill_path(path);
                }
                if let Some((color, thickness)) = stroke {
                    ctx.set_paint(rgba(*color));
                    ctx.set_stroke(metafile_pen(line, *thickness, device_pixel, path));
                    ctx.stroke_path(path);
                }
            }
            PlacedItem::Bitmap { index, rect, transform, .. } => {
                if let Some(bitmap) = vector.raster(*index) {
                    let sampler = ImageSampler::default().with_quality(ImageQuality::Medium);
                    ctx.set_fill_rule(Fill::NonZero);
                    ctx.set_paint(image_paint(bitmap, sampler));
                    let axes = transform.as_coeffs();
                    let pw = f64::from(bitmap.width().max(1));
                    let ph = f64::from(bitmap.height().max(1));
                    if axes[0] > 0. && axes[3] > 0. && axes[1] == 0. && axes[2] == 0. {
                        let image_map = Affine::translate(rect.origin().to_vec2()) * Affine::scale_non_uniform(rect.width() / pw, rect.height() / ph);
                        ctx.set_paint_transform(image_map);
                        ctx.fill_rect(rect);
                    } else {
                        ctx.set_paint_transform(*transform * Affine::scale_non_uniform(pw.recip(), ph.recip()));
                        let patch = *transform * Rect::new(0., 0., 1., 1.).to_path(0.1);
                        if crate::path_extent_ok(viewport, &patch) {
                            ctx.fill_path(&patch);
                        }
                    }
                    ctx.reset_paint_transform();
                }
            }
            PlacedItem::Pattern { index, path, even_odd, tile: mapping, .. } if crate::path_extent_ok(viewport, path) => {
                if let Some(Item::Pattern { tile, .. }) = vector.picture.items.get(*index) {
                    ctx.set_fill_rule(winding(*even_odd));
                    let (sx, sy) = axis_scales(viewport * *mapping);
                    let extent = (sx * f64::from(tile.dimensions[0])).max(sy * f64::from(tile.dimensions[1]));
                    if let Some(bitmap) = vector.raster(*index).filter(|_| extent >= 1.5) {
                        let sampler = ImageSampler::default().with_quality(ImageQuality::Low).with_extend(Extend::Repeat);
                        ctx.set_paint(image_paint(bitmap, sampler));
                        ctx.set_paint_transform(*mapping);
                    } else {
                        let color = vector.pattern_colors.get(*index).copied().unwrap_or_default();
                        ctx.set_paint(rgba(color));
                    }
                    ctx.fill_path(path);
                    ctx.reset_paint_transform();
                }
            }
            PlacedItem::Text { index, transform, clip, .. } => {
                if let Some(Item::Text(record)) = vector.picture.items.get(*index) {
                    ctx.set_fill_rule(Fill::NonZero);
                    if let Some(clip) = clip {
                        ctx.push_clip_layer(&clip.to_path(0.1));
                    }
                    paint_metafile_text(ctx, record, viewport * *transform);
                    ctx.set_transform(viewport);
                    if clip.is_some() {
                        ctx.pop_layer();
                    }
                }
            }
            _ => {}
        }
        for _ in 0..clips.len() + usize::from(region.is_some()) {
            ctx.pop_layer();
        }
    }
    ctx.pop_layer();
    if opacity < 1. {
        ctx.pop_layer();
    }
    ctx.set_fill_rule(Fill::NonZero);
}

fn metafile_pen(line: &metafile::LineStyle, width: f64, scale: f64, path: &kurbo::BezPath) -> kurbo::Stroke {
    use metafile::{Cap, Join};
    let cap = match line.cap {
        Cap::Flat => kurbo::Cap::Butt,
        Cap::Square => kurbo::Cap::Square,
        Cap::Round => kurbo::Cap::Round,
    };
    let join = match line.corner.kind {
        Join::Bevel => kurbo::Join::Bevel,
        Join::Miter => kurbo::Join::Miter,
        Join::Round => kurbo::Join::Round,
    };
    let mut style = kurbo::Stroke::new(scale.max(width))
        .with_join(join)
        .with_caps(cap)
        .with_miter_limit(f64::from(layout::metafile_miter_limit(line.corner.miter_limit)));
    if !line.dash.is_empty() {
        let upper_bound = crate::path_len_bound(path);
        if let Some(segments) = layout::metafile_dashes(&line.dash, width == 0., scale, upper_bound) {
            style = style.with_dashes(0., segments);
        }
    }
    style
}

const MAX_GLYPH_EXTENT: f64 = 65_536.;
pub(crate) static OVERSIZED_GLYPHS_NOTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn note_oversized_glyphs(flag: &AtomicBool, count: usize) -> bool {
    if count == 0 || flag.load(Ordering::Relaxed) {
        return false;
    }
    match flag.compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed) {
        Err(_) => false,
        Ok(_) => {
            log::warn!("metafile text omitted {count} glyphs exceeding the {MAX_GLYPH_EXTENT}-pixel drawing limit");
            true
        }
    }
}

fn paint_metafile_text(ctx: &mut RenderContext, text: &metafile::Text, matrix: Affine) {
    let run = layout::metafile_text_run(text);
    let Some(positions) = run.layout(text) else { return };
    let viewport = Rect::new(0., 0., f64::from(ctx.width()), f64::from(ctx.height()));
    if let Some(background) = text.background {
        let [left, top, right, bottom] = positions.cell;
        let bounds = Rect::new(left, top, right, bottom);
        let pixels = matrix.transform_rect_bbox(bounds);
        let bounded = pixels.is_finite() && [pixels.x0, pixels.x1, pixels.y0, pixels.y1].iter().all(|v| v.abs() <= 16.0 * MAX_GLYPH_EXTENT);
        if right > left && bounded && pixels.overlaps(viewport) {
            ctx.set_transform(matrix);
            ctx.set_paint(rgba(background));
            ctx.fill_rect(&bounds);
        }
    }
    let mut dropped = 0;
    let fonts = font_store::FontDb::global();
    ctx.set_paint(rgba(text.color));
    for ((face, glyph), (x, y)) in run.glyphs().zip(positions.positions()) {
        let pixels = positions.vertical.em / face.upem.max(1.);
        let transform = matrix * Affine::translate((x, y)) * Affine::scale(pixels);
        let outline = fonts.outline(&face, glyph.gid);
        let frame = transform.transform_rect_bbox(outline.bounding_box());
        if !frame.is_finite() || frame.width().max(frame.height()) > MAX_GLYPH_EXTENT {
            dropped += 1;
        } else if viewport.overlaps(frame) {
            ctx.set_transform(transform);
            ctx.fill_path(&outline);
        }
    }
    note_oversized_glyphs(&OVERSIZED_GLYPHS_NOTED, dropped);
}

fn axis_scales(matrix: Affine) -> (f64, f64) {
    let [ax, ay, bx, by, _, _] = matrix.as_coeffs();
    (ax.hypot(ay), bx.hypot(by))
}

pub(crate) fn draw_page_picture(ctx: &mut RenderContext, doc: &Document, page: &Page, view: Affine) {
    let Some(setting) = &doc.settings.page_picture else { return };
    let Some(data) = doc.media.get(&setting.image.media) else { return };
    let Some((width, height)) = picture::background_size(data) else { return };

    let (pw, ph) = (f64::from(page.w), f64::from(page.h).min(1.0e6));
    if !pw.is_finite() || !ph.is_finite() || pw <= 0. || ph <= 0. {
        return;
    }
    let page_rect = Rect::new(0., 0., pw, ph);
    let tiled = setting.fill_type.eq_ignore_ascii_case("tile");
    let centered = setting.fill_type.eq_ignore_ascii_case("center");
    let natural = (f64::from(width) * 0.75, f64::from(height) * 0.75);
    let (iw, ih) = if tiled || centered { natural } else { (pw, ph) };
    let (zoom_x, zoom_y) = axis_scales(view);
    let Ok(raster) = pixmap_for(doc, &setting.image.media, PicFx::default(), (iw * zoom_x, ih * zoom_y)) else { return };
    let (sw, sh) = if tiled {
        // The period includes the final partial sample.
        (f64::from(raster.width().max(1)), f64::from(raster.height().max(1)))
    } else {
        raster.extent()
    };
    let frame = if centered { Rect::from_origin_size(((pw - iw) * 0.5, (ph - ih) * 0.5), (iw, ih)) } else { page_rect };
    let extension = if tiled { Extend::Repeat } else { Extend::Pad };
    ctx.set_transform(view);
    ctx.set_paint(image_paint(&raster.pixmap, ImageSampler::default().with_quality(ImageQuality::Medium).with_extend(extension)));
    ctx.set_paint_transform(Affine::translate(frame.origin().to_vec2()) * Affine::scale_non_uniform(iw / sw, ih / sh));
    ctx.fill_rect(&frame.intersect(page_rect));
    ctx.reset_paint_transform();
}

fn src_id(bytes: &Arc<Vec<u8>>) -> usize {
    Arc::as_ptr(bytes) as usize
}

/// Dimensions and alpha do not change decoded pixels. The source allocation
/// and the two tone adjustments identify a decode across names and zooms.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct RasterId {
    allocation: usize,
    brightness: i32,
    contrast: i32,
}

impl RasterId {
    fn new(source: &Arc<Vec<u8>>, fx: PicFx) -> Self {
        let tone = fx.clamped();
        Self { allocation: src_id(source), brightness: tone.bright, contrast: tone.contrast }
    }

    fn effect(self) -> PicFx {
        PicFx::new(self.brightness, self.contrast, 0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct RasterKey {
    source: RasterId,
    level: u32,
}

impl RasterKey {
    fn at(self, level: u32) -> Self {
        Self { level, ..self }
    }
}

pub(crate) fn picture_need(frame: &Rect, crop: [f32; 4], view: Affine) -> (f64, f64) {
    let [_, _, width_fraction, height_fraction] = layout::crop_window(crop);
    let (sx, sy) = axis_scales(view);
    (frame.width() * sx / width_fraction, frame.height() * sy / height_fraction)
}

const MAX_LEVEL: u32 = 15;

pub(crate) fn level_for(natural: Option<(u32, u32)>, (need_w, need_h): (f64, f64)) -> u32 {
    let Some((width, height)) = natural else { return 0 };
    if !need_w.is_finite() || !need_h.is_finite() {
        return 0;
    }
    // ceil(n / factor) >= requested is equivalent to
    // factor <= (n - 1) / (ceil(requested) - 1) when requested exceeds 1.
    let maximum = |total: u32, need: f64| -> u32 {
        if need <= 1. {
            1 << MAX_LEVEL
        } else if need > f64::from(total) {
            1
        } else {
            (total - 1) / (need.ceil() as u32 - 1)
        }
    };
    maximum(width, need_w).min(maximum(height, need_h)).max(1).ilog2().min(MAX_LEVEL)
}

fn raster_request(source: &Arc<Vec<u8>>, effect: PicFx, need: (f64, f64)) -> RasterKey {
    let natural = if need.0.is_finite() && need.1.is_finite() { picture::dimensions(source) } else { None };
    RasterKey { source: RasterId::new(source, effect), level: level_for(natural, need) }
}

#[derive(Clone, Debug)]
pub(crate) struct RasterLevel {
    pub(crate) pixmap: Arc<Pixmap>,
    original: (usize, usize),
    sample_step: usize,
}

impl std::ops::Deref for RasterLevel {
    type Target = Pixmap;
    fn deref(&self) -> &Self::Target {
        &self.pixmap
    }
}

impl RasterLevel {
    fn native(pixmap: Arc<Pixmap>) -> Self {
        let original = (usize::from(pixmap.width()), usize::from(pixmap.height()));
        Self { pixmap, original, sample_step: 1 }
    }

    pub(crate) fn extent(&self) -> (f64, f64) {
        let sample_size = self.sample_step as f64;
        let points = |axis| (axis as f64 / sample_size).max(1.);
        (points(self.original.0), points(self.original.1))
    }

    fn resample(self, step: usize) -> Self {
        if step < 2 {
            return self;
        }
        let next = average_blocks(&self.pixmap, step, self.original, self.sample_step);
        Self { pixmap: Arc::new(next), sample_step: step * self.sample_step, ..self }
    }

    fn scaled(self, level: u32) -> Self {
        let wanted = 1usize << level;
        let scale_factor = if wanted.is_multiple_of(self.sample_step) {
            wanted / self.sample_step
        } else {
            let [width, height] = [self.original.0, self.original.1].map(|dimension| dimension.div_ceil(wanted));
            let limit = |source: u16, target: usize| {
                if target <= 1 { usize::MAX } else { usize::from(source).saturating_sub(1) / (target - 1) }
            };
            let (w, h) = (self.width(), self.height());
            limit(w, width).min(limit(h, height)).clamp(1, usize::from(w.max(h)).max(1))
        };
        self.resample(scale_factor)
    }

    fn budgeted(self) -> Self {
        if pixmap_memory(&self.pixmap) <= CACHE_BYTES {
            return self;
        }
        let factor = fit_factor(self.width().into(), self.height().into(), CACHE_BYTES / 8);
        self.resample(factor)
    }
}

#[cfg(test)]
pub(crate) fn cacheable(image: Arc<Pixmap>) -> Arc<Pixmap> {
    let stored = RasterLevel::native(image).budgeted();
    assert!(pixmap_memory(&stored.pixmap) <= CACHE_BYTES);
    stored.pixmap
}

fn fit_factor(width: usize, height: usize, capacity: usize) -> usize {
    if capacity == 0 || width.saturating_mul(height) <= capacity {
        return 1;
    }
    // The output pixel count decreases monotonically as the block increases.
    let (mut low, mut high) = (2, width.max(height));
    while low < high {
        let mid = low + (high - low) / 2;
        if width.div_ceil(mid).saturating_mul(height.div_ceil(mid)) > capacity {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

#[cfg(test)]
pub(crate) fn shrink(raster: &Pixmap, max_pixels: u64) -> Option<Pixmap> {
    let (w, h) = (usize::from(raster.width()), usize::from(raster.height()));
    let scale = fit_factor(w, h, usize::try_from(max_pixels).unwrap_or(usize::MAX));
    (scale > 1).then(|| average_blocks(raster, scale, (w, h), 1))
}

fn average_blocks(raster: &Pixmap, factor: usize, source: (usize, usize), step: usize) -> Pixmap {
    let (width, height) = (usize::from(raster.width()), usize::from(raster.height()));
    reduce_blocks(width, height, factor, source, step, |x, y| raster.data()[y * width + x])
}

/// Accumulate output columns while streaming rows. The last row or column of
/// a reduced source can cover fewer original samples than the other rows.
/// Weighting by represented source area preserves those edges when zooming.
fn reduce_blocks(
    width: usize,
    height: usize,
    factor: usize,
    (original_w, original_h): (usize, usize),
    step: usize,
    mut read: impl FnMut(usize, usize) -> PremulRgba8,
) -> Pixmap {
    let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
    let mut output = Vec::with_capacity(w * h);
    let mut sums = vec![[0_u64; 4]; w];
    let tail_x = original_w.saturating_sub((width - 1) * step);
    let tail_y = original_h.saturating_sub((height - 1) * step);
    for band in (0..height).step_by(factor) {
        sums.fill([0; 4]);
        let bottom = (band + factor).min(height);
        for y in band..bottom {
            let vertical = if y + 1 == height { tail_y } else { step };
            for (col, channels) in sums.iter_mut().enumerate() {
                let start = col * factor;
                let stop = (start + factor).min(width);
                let mut row = [0_u64; 4];
                let regular_end = if stop == width && tail_x != step { stop - 1 } else { stop };
                for x in start..regular_end {
                    let PremulRgba8 { r, g, b, a } = read(x, y);
                    for (sum, sample) in row.iter_mut().zip([r, g, b, a]) {
                        *sum += u64::from(sample);
                    }
                }
                for (sum, channel) in channels.iter_mut().zip(row) {
                    *sum += channel * (step * vertical) as u64;
                }
                if regular_end < stop {
                    let PremulRgba8 { r, g, b, a } = read(regular_end, y);
                    for (sum, sample) in channels.iter_mut().zip([r, g, b, a]) {
                        *sum += u64::from(sample) * (tail_x * vertical) as u64;
                    }
                }
            }
        }
        let source_h = (bottom * step).min(original_h) - band * step;
        for (index, &channels) in sums.iter().enumerate() {
            let begin = index * factor * step;
            let end = (begin + factor * step).min(original_w);
            let area = (end - begin) as u64 * source_h as u64;
            let [r, g, b, a] = channels.map(|sum| ((sum + area / 2) / area) as u8);
            output.push(PremulRgba8 { r, g, b, a });
        }
    }
    Pixmap::from_parts(output, w as u16, h as u16)
}

#[derive(Default)]
enum DecodeState {
    #[default]
    Reserved,
    Complete(Decoded),
}

impl DecodeState {
    fn resolve(&mut self, decode: impl FnOnce() -> Decoded) -> &Decoded {
        if matches!(self, Self::Reserved) {
            *self = Self::Complete(decode());
        }
        match self {
            Self::Complete(result) => result,
            Self::Reserved => unreachable!("resolution publishes its result under the slot lock"),
        }
    }
}

type DecodeSlot = Mutex<DecodeState>;
type Prepared = HashMap<RasterKey, Decoded>;

#[derive(Default)]
struct RasterStore {
    frames: MediaCache<Decoded, RasterKey>,
    running: HashMap<RasterId, Weak<DecodeSlot>>,
}

fn rasters() -> &'static Mutex<RasterStore> {
    static CACHE: OnceLock<Mutex<RasterStore>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(RasterStore::default()))
}

impl RasterStore {
    fn get(&mut self, source: &Arc<Vec<u8>>, key: RasterKey) -> Option<(RasterKey, Decoded)> {
        (0..=key.level).rev().find_map(|level| {
            let key = key.at(level);
            self.frames.lookup(&key, source).map(|found| (key, found))
        })
    }

    fn acquire(&mut self, id: RasterId) -> Arc<DecodeSlot> {
        match self.running.entry(id) {
            MapEntry::Occupied(mut pending) => {
                if let Some(shared) = pending.get().upgrade() {
                    return shared;
                }
                let shared = Arc::new(Mutex::new(DecodeState::Reserved));
                pending.insert(Arc::downgrade(&shared));
                shared
            }
            MapEntry::Vacant(pending) => {
                let shared = Arc::new(Mutex::new(DecodeState::Reserved));
                pending.insert(Arc::downgrade(&shared));
                shared
            }
        }
    }
}

/// Associates an in-progress decode with a key until the last user leaves,
/// including when a decoder unwinds.
struct Ticket {
    id: RasterId,
    pending: Option<Arc<DecodeSlot>>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        drop(self.pending.take());
        let mut cache = lock(rasters());
        if cache.running.get(&self.id).is_some_and(|pending| pending.strong_count() == 0) {
            cache.running.remove(&self.id);
        }
    }
}

pub(crate) fn pixmap_for(doc: &Document, key: &str, effects: PicFx, desired: (f64, f64)) -> Decoded {
    let source = doc.media.get(key).ok_or(Refusal::MissingMedia)?;
    let key = raster_request(source, effects, desired);
    if let Some(output) = PREFETCHED.with_borrow(|items| items.get(&key).cloned()) {
        return output;
    }
    decode_level(source, key)
}

fn remember(source: &Arc<Vec<u8>>, key: RasterKey, level: RasterLevel) -> RasterLevel {
    let bounded = level.budgeted();
    let size = pixmap_memory(&bounded.pixmap);
    lock(rasters()).frames.insert_value(key, source, Ok(bounded.clone()), size, |_| None);
    bounded
}

fn scale_cached(source: &Arc<Vec<u8>>, key: RasterKey, (stored, raster): (RasterKey, Decoded)) -> Decoded {
    let raster = raster?;
    if stored.level == key.level {
        return Ok(raster);
    }
    let old_step = raster.sample_step;
    let derived = raster.scaled(key.level);
    Ok(if old_step == derived.sample_step { derived } else { remember(source, key, derived) })
}

fn decode_level(source: &Arc<Vec<u8>>, key: RasterKey) -> Decoded {
    let ticket = {
        let mut store = lock(rasters());
        if let Some(hit) = store.get(source, key) {
            drop(store);
            return scale_cached(source, key, hit);
        }
        #[cfg(test)]
        if let Some(check) = ON_RASTER_MISS.with_borrow_mut(Option::take)
            && let Err(cause) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
        {
            // Fault injection occurs between lookup and publication. No
            // cache mutation was interrupted, so don't poison shared state.
            drop(store);
            std::panic::resume_unwind(cause);
        }
        Ticket { id: key.source, pending: Some(store.acquire(key.source)) }
    };
    let Some(slot) = ticket.pending.as_ref() else { return Err(Refusal::MissingMedia) };
    let mut decoded = lock(slot);
    // A waiter can find an already stored level without reducing it again.
    let existing = lock(rasters()).get(source, key);
    if let Some(hit) = existing {
        return scale_cached(source, key, hit);
    }
    let result = decoded.resolve(|| {
        #[cfg(test)]
        DecodeTrace::record(key.source.allocation);
        decode_pixmap_within(source, key.source.effect(), MAX_DECODED_BYTES).map(|p| RasterLevel::native(Arc::new(p)))
    });
    match result {
        Ok(full) => Ok(remember(source, key, full.clone().scaled(key.level))),
        Err(reason) => {
            lock(rasters()).frames.insert_value(key.at(0), source, Err(reason.clone()), 0, |_| None);
            Err(reason.clone())
        }
    }
}

#[cfg(test)]
mod decode_trace {
    use super::{Arc, HashMap, Mutex, lock, src_id};
    use std::thread::{ThreadId, current};

    // Track just the allocations under test. A baseline of zero needs no
    // history from earlier documents or from addresses that got reused.
    type Counts = HashMap<ThreadId, usize>;
    static WATCHED: std::sync::LazyLock<Mutex<HashMap<usize, Counts>>> = std::sync::LazyLock::new(Default::default);

    pub(crate) struct DecodeTrace<'a>(&'a Arc<Vec<u8>>);

    impl<'a> DecodeTrace<'a> {
        pub(crate) fn watch(source: &'a Arc<Vec<u8>>) -> Self {
            assert!(lock(&WATCHED).insert(src_id(source), Counts::new()).is_none(), "source already tracked");
            Self(source)
        }

        pub(super) fn record(allocation: usize) {
            if let Some(counts) = lock(&WATCHED).get_mut(&allocation) {
                *counts.entry(current().id()).or_default() += 1;
            }
        }

        pub(crate) fn total(&self) -> usize {
            lock(&WATCHED)[&src_id(self.0)].values().sum()
        }

        pub(crate) fn here(&self) -> usize {
            lock(&WATCHED)[&src_id(self.0)].get(&current().id()).copied().unwrap_or_default()
        }
    }

    impl Drop for DecodeTrace<'_> {
        fn drop(&mut self) {
            lock(&WATCHED).remove(&src_id(self.0));
        }
    }
}

#[cfg(test)]
pub(crate) use decode_trace::DecodeTrace;

thread_local! {
    static PREFETCHED: RefCell<Prepared> = RefCell::new(Prepared::new());
    #[cfg(test)]
    static ON_RASTER_MISS: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    #[cfg(test)]
    static FAIL_PREFETCH_SPAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) struct Prefetched {
    outer: Prepared,
}

impl Drop for Prefetched {
    fn drop(&mut self) {
        PREFETCHED.with_borrow_mut(|current| *current = std::mem::take(&mut self.outer));
    }
}

struct Job {
    bytes: Arc<Vec<u8>>,
    key: RasterKey,
}

pub(crate) fn prefetch(doc: &Document, layers: &[(f32, Vec<Draw>)], view: Affine, visible: &Rect) -> Prefetched {
    prefetch_with_threads(doc, layers, view, visible, usize::from(crate::default_threads()) + 1, MAX_DECODED_BYTES)
}

fn prefetch_with_threads(
    doc: &Document,
    layers: &[(f32, Vec<Draw>)],
    view: Affine,
    visible: &Rect,
    threads: usize,
    mut allowance: u64,
) -> Prefetched {
    let outer = PREFETCHED.with_borrow_mut(std::mem::take);
    let guard = Prefetched { outer };
    if threads < 2 {
        return guard;
    }
    let mut tasks = Gather { doc, jobs: Vec::new(), seen: HashSet::new() };
    for (_, layer) in layers {
        tasks.scan(layer, view, *visible);
    }

    // Keep warm levels alive before derived levels compete for cache space.
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    for job in tasks.jobs {
        let hit = lock(rasters()).get(&job.bytes, job.key);
        if let Some(hit) = hit {
            warm.push((job, hit));
        } else if let Ok(probe) = picture::probe(&job.bytes)
            && let Some(left) = allowance.checked_sub(probe.peak_bytes())
        {
            allowance = left;
            cold.push(job);
        }
    }
    for (job, level) in warm {
        let prepared = scale_cached(&job.bytes, job.key, level);
        PREFETCHED.with_borrow_mut(|entries| entries.insert(job.key, prepared));
    }
    if cold.len() < 2 {
        return guard;
    }

    // Each decoder claims an index and writes to its own result slot. The
    // renderer participates if worker creation fails. Outstanding jobs
    // stay available without rebuilding the queue.
    let next = AtomicUsize::new(0);
    let done: Vec<_> = cold.iter().map(|_| OnceLock::new()).collect();
    let work = || loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(job) = cold.get(index) else { break };
        let value = decode_level(&job.bytes, job.key);
        let _ = done[index].set((job.key, value));
    };
    let workers = cold.len().min(threads);
    std::thread::scope(|pool| {
        for _ in 0..workers {
            if spawn_worker(pool, work).is_err() {
                work();
                break;
            }
        }
    });
    PREFETCHED.with_borrow_mut(|entries| entries.extend(done.into_iter().filter_map(OnceLock::into_inner)));
    guard
}

fn spawn_worker<'a, 'b>(scope: &'a std::thread::Scope<'a, 'b>, run: impl FnOnce() + Send + 'a) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_PREFETCH_SPAWN.with(|flag| flag.replace(false)) {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    std::thread::Builder::new().spawn_scoped(scope, run).map(|_| ())
}

struct Gather<'a> {
    doc: &'a Document,
    jobs: Vec<Job>,
    seen: HashSet<RasterKey>,
}

impl Gather<'_> {
    fn scan(&mut self, source: &[Draw], parent: Affine, visible: Rect) {
        let mut stack = vec![(source.iter(), parent, visible)];
        while let Some((cursor, view, clip)) = stack.last_mut() {
            let Some(item) = cursor.next() else {
                stack.pop();
                continue;
            };
            let (view, clip) = (*view, *clip);
            let child = match item {
                Draw::Image { media, rect, fx, crop, .. } => {
                    let rect = crate::kurbo_rect(rect);
                    if rect.is_finite()
                        && rect.overlaps(clip)
                        && let Some(bytes) = self.doc.media.get(media).filter(|bytes| !metafile::is_metafile(bytes))
                    {
                        let key = raster_request(bytes, *fx, picture_need(&rect, *crop, view));
                        if self.seen.insert(key) {
                            self.jobs.push(Job { bytes: Arc::clone(bytes), key });
                        }
                    }
                    None
                }
                group => group.children().and_then(|group| {
                    let bounded = if let Some(rect) = group.clip {
                        let rect = crate::kurbo_rect(&rect);
                        (rect.is_finite() && clip.overlaps(rect)).then(|| clip.intersect(rect))?
                    } else {
                        clip
                    };
                    let basis = group.to_parent;
                    Some((group.items.iter(), view * basis, basis.inverse().transform_rect_bbox(bounded)))
                }),
            };
            if let Some((items, transform, visible)) = child
                && visible.is_finite()
            {
                stack.push((items, transform, visible));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(doc: &mut Document, name: &str, raster: image::RgbImage) -> Arc<Vec<u8>> {
        let png = picture::encode_png(&raster.into()).expect("PNG fixture");
        let bytes = Arc::new(png);
        doc.media.insert(name.to_owned(), Arc::clone(&bytes));
        bytes
    }

    fn layer(key: &str, side: f32) -> Draw {
        Draw::Image {
            rect: units::Rect::new(0., 0., side, side),
            media: key.to_owned(),
            alt: String::new(),
            alpha: 1.,
            crop: [0.; 4],
            fx: PicFx::default(),
            link: None,
            decorative: false,
        }
    }

    fn images(names: &[&str]) -> (Document, Vec<(f32, Vec<Draw>)>, Rect) {
        let mut doc = Document::new();
        let mut layer_sources = Vec::new();
        for name in names {
            source(&mut doc, name, image::RgbImage::new(8, 8));
            layer_sources.push(layer(name, 8.));
        }
        (doc, vec![(1., layer_sources)], Rect::new(0., 0., 8., 8.))
    }

    fn request(source: &Arc<Vec<u8>>, level: u32) -> RasterKey {
        RasterKey { source: RasterId::new(source, PicFx::default()), level }
    }

    #[test]
    fn rebuilding_an_interrupted_cache_clears_charges_and_poison() {
        let cache = Mutex::new(MediaCache::<u8>::default());
        let bytes = Arc::new(vec![1]);
        let aborted = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let mut state = lock(&cache);
                    state.insert("old", &bytes, 1, 32);
                    // Simulate a panic after an accounting update but before
                    // the entry publication has completed.
                    state.bytes += 32;
                    panic!("interrupted cache publication");
                })
                .join()
        });
        assert!(aborted.is_err() && cache.is_poisoned());
        let mut rebuilt = lock(&cache);
        assert_eq!(rebuilt.bytes, 0);
        assert!(!cache.is_poisoned());
        assert_eq!(rebuilt.get("old", &bytes), None);
        rebuilt.insert("new", &bytes, 2, 11);
        assert_eq!(rebuilt.bytes, 11);
        assert_eq!(rebuilt.get("new", &bytes), Some(2));
    }

    #[test]
    fn renumbering_keeps_the_most_recent_media_under_pressure() {
        let source = Arc::new(vec![1]);
        let mut cache = MediaCache::default();
        cache.insert("first", &source, 1, CACHE_BYTES / 2);
        cache.insert("second", &source, 2, CACHE_BYTES / 2);
        cache.time = u64::MAX;
        assert_eq!(cache.get("first", &source), Some(1));
        cache.insert("third", &source, 3, CACHE_BYTES / 2);
        assert_eq!(cache.get("second", &source), None);
        assert_eq!(cache.get("first", &source), Some(1));
        assert_eq!(cache.get("third", &source), Some(3));
        assert_eq!(cache.bytes, CACHE_BYTES);
    }

    #[test]
    fn cold_prefetch_reserves_each_pictures_peak() {
        let names = ["decode-alpha.png", "decode-beta.png", "decode-gamma.png"];
        let (doc, plane, clip) = images(&names);
        let predicted = picture::probe(&doc.media[names[0]]).unwrap().peak_bytes();
        let _lease = prefetch_with_threads(&doc, &plane, Affine::IDENTITY, &clip, 3, predicted * 2);
        assert_eq!(PREFETCHED.with_borrow(Prepared::len), 2);
        for name in &names[..2] {
            let planned = request(&doc.media[*name], 0);
            assert!(PREFETCHED.with_borrow(|m| m.get(&planned).is_some_and(Decoded::is_ok)));
        }
        let remaining = pixmap_for(&doc, names[2], PicFx::default(), (8., 8.)).unwrap();
        assert_eq!(remaining.width(), 8);
    }

    #[test]
    fn unavailable_workers_use_the_render_thread() {
        let names = ["serial-a.png", "serial-b.png"];
        let (doc, plane, clip) = images(&names);
        let traces = names.map(|n| DecodeTrace::watch(&doc.media[n]));
        FAIL_PREFETCH_SPAWN.with(|v| v.set(true));
        {
            let _page = prefetch_with_threads(&doc, &plane, Affine::IDENTITY, &clip, 2, MAX_DECODED_BYTES);
            assert_eq!(PREFETCHED.with_borrow(Prepared::len), 2);
        }
        assert!(traces.iter().all(|trace| trace.here() == 1));
        assert!(PREFETCHED.with_borrow(Prepared::is_empty));
    }

    #[test]
    fn an_unwinding_render_releases_prefetched_frames() {
        let (doc, plane, clip) = images(&["hot.png", "cold-a.png", "cold-b.png"]);
        pixmap_for(&doc, "hot.png", PicFx::default(), (8., 8.)).unwrap();
        FAIL_PREFETCH_SPAWN.with(|v| v.set(true));
        ON_RASTER_MISS.with_borrow_mut(|h| {
            *h = Some(Box::new(|| {
                assert_eq!(PREFETCHED.with_borrow(Prepared::len), 1);
                panic!("decode interrupted");
            }));
        });
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(prefetch_with_threads(&doc, &plane, Affine::IDENTITY, &clip, 2, MAX_DECODED_BYTES))
        }));
        assert_eq!(failure.unwrap_err().downcast_ref::<&str>(), Some(&"decode interrupted"));
        assert!(PREFETCHED.with_borrow(Prepared::is_empty));
    }

    #[test]
    fn first_decode_uses_square_power_of_two_samples() {
        let name = "block-edge.png";
        let mut doc = Document::new();
        let raster = image::RgbImage::from_fn(255, 255, |x, _| image::Rgb([u8::from(x >= 128) * 255; 3]));
        source(&mut doc, name, raster);
        let reduced = pixmap_for(&doc, name, PicFx::default(), (2., 2.)).unwrap();
        assert_eq!((reduced.width(), reduced.height()), (2, 2));
        assert_eq!(reduced.data().iter().map(|pixel| pixel.r).collect::<Vec<_>>(), [0, 255, 0, 255]);
    }

    #[test]
    fn second_reduction_counts_its_partial_source_blocks() {
        let mut doc = Document::new();
        let edge = image::RgbImage::from_fn(7, 7, |x, y| image::Rgb([u8::from(x == 6 || y == 6) * 255; 3]));
        source(&mut doc, "one-pass.png", edge.clone());
        source(&mut doc, "two-pass.png", edge);
        let decode = |key, size| pixmap_for(&doc, key, PicFx::default(), (size, size)).unwrap();
        let initial = decode("two-pass.png", 4.);
        assert_eq!(initial.width(), 4);
        let one = decode("one-pass.png", 2.);
        let two = decode("two-pass.png", 2.);
        for frame in [&one, &two] {
            assert_eq!((frame.width(), frame.height()), (2, 2));
        }
        for (left, right) in one.data().iter().zip(two.data()) {
            assert!(left.r.abs_diff(right.r) <= 1);
        }
    }

    #[test]
    fn single_wide_row_can_reduce_to_one_sample() {
        let mut doc = Document::new();
        let image = image::RgbImage::from_fn(32768, 1, |x, _| image::Rgb([u8::from(x % 2 != 0) * 255; 3]));
        source(&mut doc, "scanline.png", image);
        let thumb = pixmap_for(&doc, "scanline.png", PicFx::default(), (1., 1.)).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (1, 1));
        assert_eq!(thumb.data()[0].r, 128);
    }

    #[test]
    fn in_use_frames_survive_eviction() {
        let mut doc = Document::new();
        let name = "still-on-page.png";
        let bytes = source(&mut doc, name, image::RgbImage::new(32, 32));
        let trace = DecodeTrace::watch(&bytes);
        pixmap_for(&doc, name, PicFx::default(), (16., 16.)).unwrap();
        let clip = Rect::new(0., 0., 8., 8.);
        let _lease = prefetch_with_threads(&doc, &[(1., vec![layer(name, 8.)])], Affine::IDENTITY, &clip, 2, MAX_DECODED_BYTES);
        {
            let mut store = lock(rasters());
            for level in 0..=2 {
                store.frames.remove(&request(&bytes, level));
            }
        }
        let result = pixmap_for(&doc, name, PicFx::default(), (8., 8.)).unwrap();
        assert_eq!((result.width(), result.height()), (8, 8));
        assert_eq!(trace.total(), 1);
    }

    #[test]
    fn an_overlapping_request_reuses_the_full_decode() {
        let mut doc = Document::new();
        let name = "different-zoom.png";
        let bytes = source(&mut doc, name, image::RgbImage::new(32, 32));
        let coarse = request(&bytes, 2);
        let trace = DecodeTrace::watch(&bytes);
        let ticket = lock(rasters()).acquire(coarse.source);
        assert_eq!(decode_level(&bytes, coarse).unwrap().width(), 8);

        std::thread::scope(|scope| {
            let (at_miss, notified) = std::sync::mpsc::channel();
            let (proceed, resume) = std::sync::mpsc::channel();
            let decode = scope.spawn(|| {
                ON_RASTER_MISS.with_borrow_mut(|h| {
                    *h = Some(Box::new(move || {
                        at_miss.send(()).unwrap();
                        resume.recv().unwrap();
                    }));
                });
                pixmap_for(&doc, name, PicFx::default(), (32., 32.)).unwrap()
            });
            notified.recv().unwrap();
            assert!(rasters().try_lock().is_err(), "lookup and acquisition hold the same lock");
            // Another renderer waiting on this slot can still use it.
            proceed.send(()).unwrap();
            assert_eq!(decode.join().unwrap().width(), 32);
        });
        drop(ticket);
        assert_eq!(trace.total(), 1);
    }

    #[test]
    fn allocation_and_tone_are_independent_of_media_names() {
        let mut doc = Document::new();
        let bytes = source(&mut doc, "photo", image::RgbImage::from_pixel(16, 16, image::Rgb([28, 59, 191])));
        doc.media.insert("photo@2#fx100000,0".into(), Arc::clone(&bytes));
        let decode = |key, fx| pixmap_for(&doc, key, fx, (4., 4.)).unwrap();
        let normal = decode("photo", PicFx::default());
        let alias = decode("photo@2#fx100000,0", PicFx::new(0, 0, 50_000));
        let bright = decode("photo", PicFx::new(100_000, 0, 0));
        assert!(Arc::ptr_eq(&normal.pixmap, &alias.pixmap));
        assert_ne!(normal.data()[0], bright.data()[0]);
    }
}
