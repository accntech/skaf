//! Reassemble adjacent image fragments into a lossless page XObject.

use std::collections::HashMap;
use std::ops::Range;

use craft_pdf::cos::content::{Matrix, Op, parse, serialize_ops};
use craft_pdf::cos::{DecodeBudget, Dict, Document, ImageBudget, ObjRef, Object, Stream};

use crate::images::{MAX_PIXELS, components, content_bytes, decodable, page_resources, pixels, resample};
use crate::{OptimizeError, Report, Stage};

pub const MIN_FRAGMENTS: usize = 4;

#[cfg(test)]
thread_local! {
    static GROUP_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static OP_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy)]
struct Fragment {
    image: ObjRef,
    rect: [f64; 4],
    width: u32,
    height: u32,
}

impl Fragment {
    fn horizontal(&self) -> [f64; 2] {
        [self.rect[0], self.rect[2]]
    }

    fn vertical(&self) -> [f64; 2] {
        [self.rect[1], self.rect[3]]
    }
}

struct Raster {
    dimensions: [u32; 2],
    color: Object,
    channels: usize,
}

struct Group {
    operators: Range<usize>,
    fragment: Fragment,
    raster: ObjRef,
}

fn new_raster(doc: &Document, reference: ObjRef) -> Option<Raster> {
    let object = doc.get(reference);
    let Object::Stream(stream) = &*object else { return None };
    let dictionary = &stream.dict;
    if dictionary.name(b"Subtype") != Some(b"Image")
        || dictionary.int(b"BitsPerComponent") != Some(8)
        || dictionary.contains(b"Mask")
        || dictionary.contains(b"SMask")
        || dictionary.get(b"ImageMask") == Some(&Object::Bool(true))
        || !decodable(doc, stream)?
    {
        return None;
    }
    let dimensions: [u32; 2] = [dictionary.int(b"Width")?.try_into().ok()?, dictionary.int(b"Height")?.try_into().ok()?];
    if dimensions.contains(&0) {
        return None;
    }
    let color = dictionary.get(b"ColorSpace")?.clone();
    Some(Raster { dimensions, channels: components(doc, &color)?, color })
}

fn placement(ops: &[Op], begin: usize) -> Option<(usize, &[u8], [f64; 4])> {
    #[cfg(test)]
    GROUP_READS.with(|count| count.set(count.get() + 1));
    let mut index = begin + 1;
    let mut map = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    while let Some(transform) = ops.get(index).filter(|operation| operation.is("cm")) {
        map = Matrix::from_operands(&transform.operands)?.then(&map);
        index += 1;
    }
    #[cfg(test)]
    OP_READS.with(|count| count.set(count.get() + index - begin + 2));
    if index == begin + 1 || !ops.get(index)?.is("Do") || !ops.get(index + 1)?.is("Q") {
        return None;
    }
    let [width, b, c, height, x, y] = map.0;
    let rect = [x, y, x + width, y + height];
    if b.abs() > 1e-9 || c.abs() > 1e-9 || width <= 0.0 || height <= 0.0 || !map.0.iter().chain(&rect).all(|coord| coord.is_finite()) {
        return None;
    }
    Some((index + 2, ops[index].name(0)?, rect))
}

fn groups(doc: &Document, ops: &[Op], xobjects: &Dict, rasters: &mut HashMap<ObjRef, Option<Raster>>) -> Vec<Group> {
    let mut found = Vec::new();
    let mut index = 0;
    while let Some(op) = ops.get(index) {
        if op.is("q")
            && let Some((end, name, rect)) = placement(ops, index)
        {
            if let Some(reference) = xobjects.reference(name)
                && let Some(raster) = rasters.entry(reference).or_insert_with(|| new_raster(doc, reference))
            {
                let [width, height] = raster.dimensions;
                let fragment = Fragment { image: reference, rect, width, height };
                found.push(Group { operators: index..end, fragment, raster: reference });
            }
            index = end;
        } else {
            index += 1;
        }
    }
    found
}

fn span([low, high]: [f64; 2]) -> f64 {
    high - low
}

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

fn aligned(a: [f64; 2], b: [f64; 2], tolerance: f64) -> bool {
    close(a[0], b[0], tolerance) && close(a[1], b[1], tolerance)
}

fn row_match(a: [f64; 2], b: [f64; 2]) -> bool {
    aligned(a, b, 0.001 * span(a).min(span(b)))
}

fn adjacent(a: [f64; 2], b: [f64; 2], right: Option<bool>) -> Option<bool> {
    let tolerance = 0.01 * span(a).min(span(b));
    if right != Some(false) && close(a[1], b[0], tolerance) {
        Some(true)
    } else if right != Some(true) && close(a[0], b[1], tolerance) {
        Some(false)
    } else {
        None
    }
}

fn stacked(fragments: &mut [Fragment]) -> Option<Vec<Range<usize>>> {
    let first_fragment = fragments.first()?;
    if !span(first_fragment.horizontal()).is_finite() {
        return None;
    }
    fragments.sort_by(|a, b| b.rect[3].total_cmp(&a.rect[3]));
    let mut bands = Vec::new();
    let mut first_x = None;
    let mut previous_y = None;

    let mut start = 0;
    while start < fragments.len() {
        let anchor = fragments[start].vertical();
        let count = 1 + fragments[start + 1..].iter().take_while(|part| row_match(anchor, part.vertical())).count();
        let end = start + count;
        let row = &mut fragments[start..end];
        row.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
        if row.windows(2).any(|pair| adjacent(pair[0].horizontal(), pair[1].horizontal(), Some(true)).is_none()) {
            return None;
        }
        let horizontal = [row[0].rect[0], row[count - 1].rect[2]];
        let vertical = row[0].vertical();
        let expected = *first_x.get_or_insert(horizontal);
        if !aligned(expected, horizontal, 0.001 * span(expected).max(1.0)) {
            return None;
        }
        if let Some(above) = previous_y
            && adjacent(above, vertical, Some(false)).is_none()
        {
            return None;
        }
        previous_y = Some(vertical);
        bands.push(start..end);
        start = end;
    }
    let width = span(first_x?);
    let height = fragments.first()?.rect[3] - fragments.last()?.rect[1];
    (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0).then_some(bands)
}

struct DrawnRows {
    extent: [f64; 2],
    row_x: [f64; 2],
    row_y: [f64; 2],
    across: Option<bool>,
    up: Option<bool>,
    first: bool,
}

impl DrawnRows {
    fn begin(fragment: &Fragment) -> Self {
        let extent = fragment.horizontal();
        Self { extent, row_x: extent, row_y: fragment.vertical(), across: None, up: None, first: true }
    }

    fn add(&mut self, previous: &Fragment, next: &Fragment) -> Option<bool> {
        let x = next.horizontal();
        let y = next.vertical();
        let tolerance = 0.001 * span(self.extent).max(1.0);
        if row_match(self.row_y, y) {
            let toward_end = adjacent(previous.horizontal(), x, self.across)?;
            self.across = Some(toward_end);
            let edge = usize::from(toward_end);
            self.row_x[edge] = x[edge];
            if self.first {
                self.extent = self.row_x;
                return Some(true);
            }
            if self.row_x[0] < self.extent[0] - tolerance || self.row_x[1] > self.extent[1] + tolerance {
                return None;
            }
        } else {
            if !aligned(self.row_x, self.extent, tolerance) {
                return None;
            }
            self.up = Some(adjacent(self.row_y, y, self.up)?);
            let left = close(x[0], self.extent[0], tolerance) && x[1] <= self.extent[1] + tolerance;
            let right = close(x[1], self.extent[1], tolerance) && x[0] >= self.extent[0] - tolerance;
            self.across = match (left, right) {
                (true, true) => None,
                (true, false) => Some(true),
                (false, true) => Some(false),
                (false, false) => return None,
            };
            self.first = false;
            self.row_x = x;
            self.row_y = y;
        }
        Some(aligned(self.row_x, self.extent, tolerance))
    }
}

fn sequence_prefix(groups: &[Group]) -> usize {
    let Some(first) = groups.first() else { return 0 };
    let mut state = DrawnRows::begin(&first.fragment);
    let mut complete = 1;
    for (index, pair) in groups.windows(2).enumerate() {
        match state.add(&pair[0].fragment, &pair[1].fragment) {
            Some(true) => complete = index + 2,
            Some(false) => {}
            None => break,
        }
    }
    complete
}

struct Sampling {
    left: f64,
    top: f64,
    horizontal: f64,
    vertical: f64,
    width: u32,
    height: u32,
}

impl Sampling {
    fn new(run: &[Fragment], band_count: usize) -> Option<Self> {
        let first = run.first()?;
        let last = run.last()?;
        let (left, top) = (first.rect[0], first.rect[3]);
        let mut scales = [0.0f64; 2];
        let mut largest = [0u32; 2];
        for tile in run {
            scales[0] = scales[0].max(f64::from(tile.width) / span(tile.horizontal()));
            scales[1] = scales[1].max(f64::from(tile.height) / span(tile.vertical()));
            largest[0] = largest[0].max(tile.width);
            largest[1] = largest[1].max(tile.height);
        }
        let [horizontal, vertical] = scales;
        let width = if band_count == run.len() { f64::from(largest[0]) } else { ((last.rect[2] - left) * horizontal).round() };
        let height = if band_count == 1 { f64::from(largest[1]) } else { ((top - last.rect[1]) * vertical).round() };
        if ![width, height].into_iter().all(|axis| (1.0..=f64::from(u32::MAX)).contains(&axis)) {
            return None;
        }
        let (width, height) = (width as u32, height as u32);
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return None;
        }
        Some(Self { left, top, horizontal, vertical, width, height })
    }

    fn column(&self, edge: f64) -> usize {
        ((((edge - self.left) * self.horizontal).round() as u32).min(self.width)) as usize
    }

    fn row(&self, edge: f64) -> usize {
        ((((self.top - edge) * self.vertical).round() as u32).min(self.height)) as usize
    }
}

struct Tile<'a> {
    source: &'a Fragment,
    x: Range<usize>,
    y: Range<usize>,
}

fn merge(doc: &Document, fragments: &[Fragment], bands: &[Range<usize>], channels: usize, budget: &mut ImageBudget) -> Option<(Vec<u8>, u32, u32)> {
    let target = Sampling::new(fragments, bands.len())?;
    let stride = usize::try_from(target.width).ok()?.checked_mul(channels)?;
    let total = stride.checked_mul(target.height.try_into().ok()?)?;
    let mut tiles = Vec::with_capacity(fragments.len());
    let mut previous_y = 0;
    for (index, band) in bands.iter().enumerate() {
        let row = fragments.get(band.clone())?;
        let y = if index + 1 == bands.len() { target.height as usize } else { target.row(row.first()?.rect[1]) };
        if y <= previous_y {
            return None;
        }
        let mut previous_x = 0;
        for (column, fragment) in row.iter().enumerate() {
            let x = if column + 1 == row.len() { target.width as usize } else { target.column(fragment.rect[2]) };
            if x <= previous_x {
                return None;
            }
            tiles.push(Tile { source: fragment, x: previous_x..x, y: previous_y..y });
            previous_x = x;
        }
        previous_y = y;
    }
    if !budget.pay_pixels(total.try_into().ok()?) {
        return None;
    }
    let mut output = vec![255; total];
    for tile in tiles {
        let Object::Stream(stream) = &*doc.get(tile.source.image) else { return None };
        let source = pixels(doc, stream, channels, budget)?;
        let width = tile.x.len();
        let height = tile.y.len();
        let resized = if (width as u32, height as u32) == (tile.source.width, tile.source.height) {
            source
        } else {
            resample(&source, channels, tile.source.width, tile.source.height, width as u32, height as u32)?
        };
        let bytes_per_row = width.checked_mul(channels)?;
        let offset = tile.x.start * channels;
        for (line, data) in tile.y.zip(resized.chunks_exact(bytes_per_row)) {
            let start = line * stride + offset;
            output[start..start + bytes_per_row].copy_from_slice(data);
        }
    }
    Some((output, target.width, target.height))
}

fn reserve_name(objects: &Dict, suffix: &mut usize) -> Vec<u8> {
    loop {
        *suffix += 1;
        let name = format!("PCMerged{suffix}").into_bytes();
        if !objects.contains(&name) {
            return name;
        }
    }
}

fn image_stream(pixels: &[u8], width: u32, height: u32, color: Object) -> Stream {
    let mut dictionary = Dict::new();
    for (key, value) in [
        (b"Type".as_slice(), Object::name("XObject")),
        (b"Subtype", Object::name("Image")),
        (b"Width", Object::Int(width.into())),
        (b"Height", Object::Int(height.into())),
        (b"ColorSpace", color),
        (b"BitsPerComponent", Object::Int(8)),
    ] {
        dictionary.set(key.to_vec(), value);
    }
    Stream::flate(dictionary, pixels)
}

fn replacement(fragment_list: &[Fragment], image: Vec<u8>) -> Option<[Op; 4]> {
    let [x, _, _, top] = fragment_list.first()?.rect;
    let [_, y, right, _] = fragment_list.last()?.rect;
    let matrix = [right - x, 0.0, 0.0, top - y, x, y];
    Some([
        Op::new("q", Vec::new()),
        Op::new(
            "cm",
            matrix
                .into_iter()
                .enumerate()
                .map(|(index, value)| if index == 1 || index == 2 { Object::Int(0) } else { Object::Real(value) })
                .collect(),
        ),
        Op::new("Do", vec![Object::Name(image)]),
        Op::new("Q", Vec::new()),
    ])
}

fn merge_page(
    doc: &mut Document,
    page: ObjRef,
    report: &mut Report,
    progress: &mut dyn FnMut(Stage) -> bool,
    budget: &mut ImageBudget,
) -> Result<usize, OptimizeError> {
    let object = doc.get(page);
    let Some(contents) = object.as_dict().and_then(|dict| dict.get(b"Contents")) else { return Ok(0) };
    let mut resources = page_resources(doc, page).unwrap_or_default();
    let mut xobjects = resources.get(b"XObject").map(|value| doc.resolve(value)).as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
    let mut rasters = HashMap::new();
    let candidate_exists = xobjects
        .iter()
        .filter_map(|(_, value)| value.as_ref())
        .any(|reference| rasters.entry(reference).or_insert_with(|| new_raster(doc, reference)).is_some());
    if !candidate_exists {
        return Ok(0);
    }
    let Some(data) = content_bytes(doc, contents, &mut DecodeBudget::page()) else { return Ok(0) };
    if data.windows(2).filter(|&bytes| bytes == b"Do").take(MIN_FRAGMENTS).count() < MIN_FRAGMENTS {
        return Ok(0);
    }
    let parsed = parse(&data);
    if parsed.skipped != 0 {
        return Ok(0);
    }
    let ops = parsed.ops;
    let candidates = groups(doc, &ops, &xobjects, &mut rasters);
    let mut geometry_work = ops.len().saturating_mul(64).max(1 << 16);
    let (mut start, mut copied, mut suffix, mut merged) = (0, 0, 0, 0);
    let mut out = None::<Vec<Op>>;
    let mut pending = Vec::new();
    while start + MIN_FRAGMENTS <= candidates.len() {
        let first = &candidates[start];
        let Some(expected) = rasters.get(&first.raster).and_then(Option::as_ref) else { break };
        let mut limit = start + 1;
        while let Some(part) = candidates.get(limit) {
            if candidates[limit - 1].operators.end != part.operators.start {
                break;
            }
            if part.raster != first.raster
                && !rasters
                    .get(&part.raster)
                    .and_then(Option::as_ref)
                    .is_some_and(|next| next.channels == expected.channels && next.color == expected.color)
            {
                break;
            }
            limit += 1;
        }
        while start + MIN_FRAGMENTS <= limit {
            let batch = &candidates[start..limit];
            let cost = batch.len().saturating_mul((batch.len().ilog2() as usize + 1).max(2));
            let Some(remaining) = geometry_work.checked_sub(cost) else {
                start = candidates.len();
                break;
            };
            geometry_work = remaining;
            let mut parts: Vec<_> = batch.iter().map(|group| group.fragment).collect();
            let mut bands = stacked(&mut parts);
            if bands.is_none() {
                let count = sequence_prefix(batch);
                if count < MIN_FRAGMENTS {
                    start += 1;
                    continue;
                }
                parts.clear();
                parts.extend(batch[..count].iter().map(|group| group.fragment));
                bands = stacked(&mut parts);
            }
            let Some(bands) = bands else {
                start += 1;
                continue;
            };
            if !progress(Stage::Fragments) {
                return Err(OptimizeError::Cancelled);
            }
            let operator_start = batch[0].operators.start;
            let operator_end = batch[parts.len() - 1].operators.end;
            start += parts.len();
            let Some((pixels, width, height)) = merge(doc, &parts, &bands, expected.channels, budget) else { continue };
            let name = reserve_name(&xobjects, &mut suffix);
            let Some(inline) = replacement(&parts, name.clone()) else { continue };
            xobjects.set(name.clone(), Object::Null);
            pending.push((name, image_stream(&pixels, width, height, expected.color.clone())));

            let rewritten = out.get_or_insert_with(|| Vec::with_capacity(ops.len()));
            rewritten.extend_from_slice(&ops[copied..operator_start]);
            rewritten.extend(inline);
            copied = operator_end;
            merged += parts.len();
        }
        start = start.max(limit);
    }

    if let Some(mut operators) = out {
        operators.extend_from_slice(&ops[copied..]);
        let stream = doc.add(Object::Stream(Stream::flate(Dict::new(), &serialize_ops(&operators))));
        let added = pending.len();
        for (name, image) in pending {
            xobjects.set(name, Object::Ref(doc.add(Object::Stream(image))));
        }
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        doc.update_dict(page, |page| {
            page.set(b"Resources".to_vec(), Object::Dict(resources));
            page.set(b"Contents".to_vec(), Object::Ref(stream));
        })?;
        report.merged_images += added;
    }
    Ok(merged)
}

pub(crate) fn run(
    doc: &mut Document,
    pages: &[ObjRef],
    report: &mut Report,
    progress: &mut dyn FnMut(Stage) -> bool,
    budget: &mut ImageBudget,
) -> Result<(), OptimizeError> {
    // Fragment assembly precedes the measured page walk. Poll cancellation
    // here without crediting pages the resolution scanner has yet to read.
    let pending = Stage::Reading { done: 0, total: pages.len() };
    for &page in pages {
        if !progress(pending) {
            return Err(OptimizeError::Cancelled);
        }
        report.fragments_merged += merge_page(doc, page, report, progress, budget)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{Dict, Document, Object, Stream};

    use super::*;

    /// Merged dimensions exceeding `u32::MAX` are rejected before allocating pixel buffers.
    #[test]
    fn a_merged_height_beyond_u32_is_refused_before_allocating() {
        // Two fragments, one pixel row each, the top one 2^-48 high: the merged image would be
        // 2^16 × 2^48 pixels, whose product wraps to 0 in u64.
        let image = ObjRef { num: 1, generation: 0 };
        let edge = 1.0 - (-48f64).exp2();
        let vertical = [
            Fragment { image, rect: [0.0, edge, 1.0, 1.0], width: 1 << 16, height: 1 },
            Fragment { image, rect: [0.0, 0.0, 1.0, edge], width: 1 << 16, height: 1 },
        ];
        assert!(merge(&Document::new_empty(), &vertical, &[0..1, 1..2], 3, &mut ImageBudget::with_work(u64::MAX)).is_none());
        let horizontal = [
            Fragment { image, rect: [0.0, 0.0, edge, 1.0], width: 1, height: 1 << 16 },
            Fragment { image, rect: [edge, 0.0, 1.0, 1.0], width: 1, height: 1 << 16 },
        ];
        assert!(merge(&Document::new_empty(), &horizontal, std::slice::from_ref(&(0..2)), 3, &mut ImageBudget::with_work(u64::MAX)).is_none());
    }

    /// Even an inconsistent partition must not silently omit a row or tile from its report.
    #[test]
    fn assembly_refuses_collapsed_output_rows_and_tiles() {
        let mut doc = Document::new_empty();
        let mut dict = Dict::new();
        dict.set(b"Width".to_vec(), Object::Int(10));
        dict.set(b"Height".to_vec(), Object::Int(10));
        dict.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let image = doc.add(Object::Stream(Stream::flate(dict, &[80; 100])));
        let mut run: Vec<_> = (0..4)
            .map(|col| Fragment { image, rect: [10.0 * f64::from(col), 0.0, 10.0 * f64::from(col + 1), 10.0], width: 10, height: 10 })
            .collect();
        // The first supposed row consumes the entire height; the second cannot be discarded.
        assert!(merge(&doc, &run, &[0..2, 2..4], 1, &mut ImageBudget::with_work(u64::MAX)).is_none());
        // Likewise, a tile whose right edge does not advance cannot simply vanish.
        if let Some(tile) = run.get_mut(1) {
            tile.rect = [0.0, 0.0, 10.0, 10.0];
        }
        assert!(merge(&doc, &run, std::slice::from_ref(&(0..4)), 1, &mut ImageBudget::with_work(u64::MAX)).is_none());
    }

    /// Merging reads the images the pass after it reads, from the same allowance: with nothing
    /// left the strips stay as they are, and the budget shows the read it refused.
    #[test]
    fn merging_spends_the_runs_allowance() {
        let mut doc = Document::new_empty();
        let mut image = Dict::new();
        for (k, v) in
            [("Subtype", Object::name("Image")), ("Width", Object::Int(8)), ("Height", Object::Int(1)), ("BitsPerComponent", Object::Int(8))]
        {
            image.set(k.as_bytes().to_vec(), v);
        }
        image.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let (mut xobjects, mut drawn, mut raw) = (Dict::new(), String::new(), 0);
        for row in 0..8 {
            let strip = Stream::flate(image.clone(), &[row * 30; 8]);
            raw += strip.raw.len() as u64;
            let r = doc.add(Object::Stream(strip));
            xobjects.set(format!("I{row}").into_bytes(), Object::Ref(r));
            drawn.push_str(&format!("q 80 0 0 10 0 {} cm /I{row} Do Q\n", 70 - 10 * i32::from(row)));
        }
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), drawn.as_bytes())));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        page.set(b"Contents".to_vec(), Object::Ref(content));
        let page = doc.add(Object::Dict(page));
        let mut budget = ImageBudget::with_work(0);
        assert_eq!(merge_page(&mut doc.clone(), page, &mut Report::default(), &mut |_| true, &mut budget).unwrap(), 0);
        assert_eq!(budget.refused(), 1);
        // Reading each strip, inflating it, and building the picture of 8 rows of 8 they make.
        let cost = (1 + craft_pdf::filters::FLATE_READ_WORK) * raw + 8 * (8 + 8) + 8 * 8;
        let mut budget = ImageBudget::with_work(u64::MAX);
        assert_eq!(merge_page(&mut doc.clone(), page, &mut Report::default(), &mut |_| true, &mut budget).unwrap(), 8);
        assert_eq!(u64::MAX - budget.work_left(), cost);
        // Enough for the strips and not for the picture: nothing is built.
        let mut budget = ImageBudget::with_work(cost - 1);
        assert_eq!(merge_page(&mut doc, page, &mut Report::default(), &mut |_| true, &mut budget).unwrap(), 0);
        assert_eq!(budget.refused(), 1);
    }

    /// A page drawing too few things for a run isn't parsed for one, even with a picture that could
    /// be a fragment.
    #[test]
    fn too_few_draws_for_a_run_read_no_groups() {
        let mut doc = Document::new_empty();
        let mut image = Dict::new();
        for (k, v) in
            [("Subtype", Object::name("Image")), ("Width", Object::Int(1)), ("Height", Object::Int(1)), ("BitsPerComponent", Object::Int(8))]
        {
            image.set(k.as_bytes().to_vec(), v);
        }
        image.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let image = doc.add(Object::Stream(Stream::from_raw(image, vec![0])));
        let drawn = "q 10 0 0 10 0 0 cm /Im Do Q\n".repeat(MIN_FRAGMENTS - 1);
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), drawn.as_bytes())));
        let mut xobjects = Dict::new();
        xobjects.set(b"Im".to_vec(), Object::Ref(image));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let mut page = Dict::new();
        page.set(b"Contents".to_vec(), Object::Ref(content));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        let page = doc.add(Object::Dict(page));
        GROUP_READS.with(|c| c.set(0));
        let merged = merge_page(&mut doc, page, &mut Report::default(), &mut |_| true, &mut ImageBudget::with_work(u64::MAX));
        assert_eq!(merged.ok(), Some(0));
        assert_eq!(GROUP_READS.with(|c| c.get()), 0);
    }

    /// Many images drawn on top of each other are not one picture; looking for runs among them reads
    /// a bounded number of groups per operator, not the rest of the page from every group.
    #[test]
    fn rejected_runs_read_a_bounded_number_of_groups() {
        let mut doc = Document::new_empty();
        let mut image = Dict::new();
        for (k, v) in
            [("Subtype", Object::name("Image")), ("Width", Object::Int(1)), ("Height", Object::Int(1)), ("BitsPerComponent", Object::Int(8))]
        {
            image.set(k.as_bytes().to_vec(), v);
        }
        image.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let image = doc.add(Object::Stream(Stream::from_raw(image, vec![0])));
        let groups = 4000;
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), "q 10 0 0 10 0 0 cm /Im Do Q\n".repeat(groups).as_bytes())));
        let mut xobjects = Dict::new();
        xobjects.set(b"Im".to_vec(), Object::Ref(image));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let mut page = Dict::new();
        page.set(b"Contents".to_vec(), Object::Ref(content));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        let page = doc.add(Object::Dict(page));
        GROUP_READS.with(|c| c.set(0));
        let merged = merge_page(&mut doc, page, &mut Report::default(), &mut |_| true, &mut ImageBudget::with_work(u64::MAX));
        assert_eq!(merged.ok(), Some(0));
        let reads = GROUP_READS.with(|c| c.get());
        assert!(reads <= 40 * 4 * groups, "{reads} group reads");
    }

    /// Side-by-side vertical strips and 2D tile grids merge into one image XObject while invalid
    /// or separated runs are handled per run.
    #[test]
    fn side_by_side_and_grid_fragments_merge_into_one_image() {
        let tile = |doc: &mut Document, w: u32, h: u32, px: Vec<u8>| {
            let mut d = Dict::new();
            d.set(b"Type".to_vec(), Object::name("XObject"));
            d.set(b"Subtype".to_vec(), Object::name("Image"));
            d.set(b"Width".to_vec(), Object::Int(i64::from(w)));
            d.set(b"Height".to_vec(), Object::Int(i64::from(h)));
            d.set(b"BitsPerComponent".to_vec(), Object::Int(8));
            d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
            doc.add(Object::Stream(Stream::flate(d, &px)))
        };
        let build_page = |doc: &mut Document, xobjects: Dict, ops: &str| {
            let content = doc.add(Object::Stream(Stream::flate(Dict::new(), ops.as_bytes())));
            let mut resources = Dict::new();
            resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
            let mut page = Dict::new();
            page.set(b"Contents".to_vec(), Object::Ref(content));
            page.set(b"Resources".to_vec(), Object::Dict(resources));
            doc.add(Object::Dict(page))
        };

        // Four vertical strips placed side by side (drawn out of order), alternating 1×3 and 2×3
        // pixels so the merged image keeps the finest horizontal resolution (8×3).
        let mut doc = Document::new_empty();
        let mut xobjects = Dict::new();
        for c in 0..4u8 {
            let w = if c % 2 == 0 { 1 } else { 2 };
            let im = tile(&mut doc, w, 3, vec![c * 50; (w * 3) as usize]);
            xobjects.set(format!("C{c}").into_bytes(), Object::Ref(im));
        }
        let ops = [2usize, 0, 3, 1].into_iter().map(|c| format!("q 10 0 0 30 {} 100 cm /C{c} Do Q\n", 15.0 + c as f64 * 10.0)).collect::<String>();
        let page = build_page(&mut doc, xobjects, &ops);
        let mut report = Report::default();
        let merged = merge_page(&mut doc, page, &mut report, &mut |_| true, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        assert_eq!((merged, report.merged_images), (4, 1));
        let xo = doc
            .get(page)
            .as_dict()
            .and_then(|d| d.get(b"Resources"))
            .and_then(Object::as_dict)
            .and_then(|d| d.get(b"XObject"))
            .and_then(Object::as_dict)
            .cloned()
            .unwrap();
        let merged_ref = xo.get(b"PCMerged1").and_then(Object::as_ref).unwrap();
        let Object::Stream(s) = &*doc.get(merged_ref) else { panic!("expected stream") };
        assert_eq!((s.dict.int(b"Width"), s.dict.int(b"Height")), (Some(8), Some(3)));
        assert_eq!(s.decoded().unwrap(), [0, 0, 50, 50, 100, 100, 150, 150].repeat(3));
        let c_ref = doc.get(page).as_dict().and_then(|d| d.reference(b"Contents")).unwrap();
        let Object::Stream(cs) = &*doc.get(c_ref) else { panic!("expected contents") };
        let parsed = parse(&cs.decoded().unwrap());
        let cm = parsed.ops.iter().find(|o| o.is("cm")).and_then(|o| Matrix::from_operands(&o.operands)).unwrap();
        assert_eq!(cm.0, [40.0, 0.0, 0.0, 30.0, 15.0, 100.0]);

        // A 2×3 grid of tiles (2 rows, 3 columns), each 2×2 pixels, drawn in mixed order.
        let mut doc = Document::new_empty();
        let mut xobjects = Dict::new();
        for r in 0..2u8 {
            for c in 0..3u8 {
                let v = r * 100 + c * 20;
                let im = tile(&mut doc, 2, 2, vec![v; 4]);
                xobjects.set(format!("T{r}{c}").into_bytes(), Object::Ref(im));
            }
        }
        let ops = [(1u8, 2u8), (0, 1), (1, 0), (0, 2), (0, 0), (1, 1)]
            .into_iter()
            .map(|(r, c)| {
                let x = 5.0 + f64::from(c) * 10.0;
                let y = 50.0 + f64::from(1 - r) * 10.0;
                format!("q 10 0 0 10 {x} {y} cm /T{r}{c} Do Q\n")
            })
            .collect::<String>();
        let page = build_page(&mut doc, xobjects, &ops);
        let mut report = Report::default();
        let merged = merge_page(&mut doc, page, &mut report, &mut |_| true, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        assert_eq!((merged, report.merged_images), (6, 1));
        let xo = doc
            .get(page)
            .as_dict()
            .and_then(|d| d.get(b"Resources"))
            .and_then(Object::as_dict)
            .and_then(|d| d.get(b"XObject"))
            .and_then(Object::as_dict)
            .cloned()
            .unwrap();
        let Object::Stream(s) = &*doc.get(xo.get(b"PCMerged1").and_then(Object::as_ref).unwrap()) else { panic!("expected stream") };
        assert_eq!((s.dict.int(b"Width"), s.dict.int(b"Height")), (Some(6), Some(4)));
        let mut expected = Vec::new();
        expected.extend([0, 0, 20, 20, 40, 40].repeat(2));
        expected.extend([100, 100, 120, 120, 140, 140].repeat(2));
        assert_eq!(s.decoded().unwrap(), expected);

        // Two side-by-side runs of 4 strips separated by a horizontal gap merge into 2 images,
        // whether drawn left to right or right to left.
        for right_to_left in [false, true] {
            let mut doc = Document::new_empty();
            let mut xobjects = Dict::new();
            let im = tile(&mut doc, 2, 2, vec![80; 4]);
            xobjects.set(b"S".to_vec(), Object::Ref(im));
            let xs: Vec<f64> = if right_to_left {
                vec![110.0, 100.0, 90.0, 80.0, 30.0, 20.0, 10.0, 0.0]
            } else {
                vec![0.0, 10.0, 20.0, 30.0, 80.0, 90.0, 100.0, 110.0]
            };
            let ops = xs.into_iter().map(|x| format!("q 10 0 0 20 {x} 0 cm /S Do Q\n")).collect::<String>();
            let page = build_page(&mut doc, xobjects, &ops);
            let mut report = Report::default();
            let merged = merge_page(&mut doc, page, &mut report, &mut |_| true, &mut ImageBudget::with_work(u64::MAX)).unwrap();
            assert_eq!((merged, report.merged_images), (8, 2), "right_to_left={right_to_left}");
        }

        // A 2×2 grid followed immediately by a lone fifth tile below only the first column merges
        // the 4 grid tiles and leaves the fifth tile alone.
        let mut doc = Document::new_empty();
        let mut xobjects = Dict::new();
        let im = tile(&mut doc, 2, 2, vec![90; 4]);
        xobjects.set(b"G".to_vec(), Object::Ref(im));
        let ops = [(0.0, 20.0), (10.0, 20.0), (0.0, 10.0), (10.0, 10.0), (0.0, 0.0)]
            .into_iter()
            .map(|(x, y)| format!("q 10 0 0 10 {x} {y} cm /G Do Q\n"))
            .collect::<String>();
        let page = build_page(&mut doc, xobjects, &ops);
        let mut report = Report::default();
        let merged = merge_page(&mut doc, page, &mut report, &mut |_| true, &mut ImageBudget::with_work(u64::MAX)).unwrap();
        assert_eq!((merged, report.merged_images), (4, 1));

        // Overlapping side-by-side strips or rows of different widths are left alone.
        for bad_ops in [
            "q 10 0 0 20 0 0 cm /G Do Q\nq 10 0 0 20 5 0 cm /G Do Q\nq 10 0 0 20 15 0 cm /G Do Q\nq 10 0 0 20 25 0 cm /G Do Q\n",
            "q 10 0 0 10 0 10 cm /G Do Q\nq 10 0 0 10 10 10 cm /G Do Q\nq 10 0 0 10 0 0 cm /G Do Q\nq 15 0 0 10 10 0 cm /G Do Q\n",
        ] {
            let mut doc = Document::new_empty();
            let mut xobjects = Dict::new();
            let im = tile(&mut doc, 2, 2, vec![90; 4]);
            xobjects.set(b"G".to_vec(), Object::Ref(im));
            let page = build_page(&mut doc, xobjects, bad_ops);
            let mut report = Report::default();
            let merged = merge_page(&mut doc, page, &mut report, &mut |_| true, &mut ImageBudget::with_work(u64::MAX)).unwrap();
            assert_eq!((merged, report.merged_images), (0, 0));
        }
    }

    /// The same with many `cm` operators in each group: the search reads a bounded number of operators
    /// for each one of the page, however the matrices are spread over the groups.
    #[test]
    fn groups_with_many_matrices_are_charged_for_each_operator() {
        let mut doc = Document::new_empty();
        let mut image = Dict::new();
        for (k, v) in
            [("Subtype", Object::name("Image")), ("Width", Object::Int(1)), ("Height", Object::Int(1)), ("BitsPerComponent", Object::Int(8))]
        {
            image.set(k.as_bytes().to_vec(), v);
        }
        image.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        let image = doc.add(Object::Stream(Stream::from_raw(image, vec![0])));
        let groups = 400;
        let content = doc.add(Object::Stream(Stream::flate(
            Dict::new(),
            format!("q 10 0 0 10 0 0 cm {}/Im Do Q\n", "1 0 0 1 0 0 cm ".repeat(49)).repeat(groups).as_bytes(),
        )));
        let mut xobjects = Dict::new();
        xobjects.set(b"Im".to_vec(), Object::Ref(image));
        let mut resources = Dict::new();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        let mut page = Dict::new();
        page.set(b"Contents".to_vec(), Object::Ref(content));
        page.set(b"Resources".to_vec(), Object::Dict(resources));
        let page = doc.add(Object::Dict(page));
        OP_READS.with(|c| c.set(0));
        let merged = merge_page(&mut doc, page, &mut Report::default(), &mut |_| true, &mut ImageBudget::with_work(u64::MAX));
        assert_eq!(merged.ok(), Some(0));
        let reads = OP_READS.with(|c| c.get());
        assert!(reads <= 80 * 53 * groups, "{reads} operator reads");
    }
}
