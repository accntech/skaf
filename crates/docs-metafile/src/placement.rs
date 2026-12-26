use std::{collections::HashMap, sync::Arc};

use kurbo::{Affine, BezPath, Rect, Shape};

use crate::{ClipPath, Color, Item, LineStyle, Picture, Seg};

pub const MAX_BITMAP_SIDE: u32 = 30_000;
const MAX_TARGET: f64 = 1_000_000.;
const MAX_ELEMENTS: usize = 500_000;

pub fn crop_window([left, top, right, bottom]: [f32; 4]) -> [f64; 4] {
    fn margin(x: f32) -> f64 {
        if x.is_finite() { f64::from(x.clamp(-100., 1.)) } else { 0. }
    }
    fn axis(before: f32, after: f32) -> (f64, f64) {
        let start = margin(before).min(0.995);
        (start, (1. - start - margin(after)).max(0.005))
    }
    let (x, width) = axis(left, right);
    let (y, height) = axis(top, bottom);
    [x, y, width, height]
}

pub type PlacedClip = crate::Clip<BezPath>;

impl PlacedClip {
    pub fn path_bytes(&self) -> usize {
        std::mem::size_of_val(self.geometry().elements())
    }
}

type PlacedRegion = Option<Arc<BezPath>>;
type PlacedClips = Vec<Arc<PlacedClip>>;
type CachedRegion<'a> = Option<(&'a [[f32; 4]], PlacedRegion)>;

pub enum PlacedItem {
    Path {
        path: BezPath,
        fill: Option<Color>,
        stroke: Option<(Color, f64)>,
        line: LineStyle,
        even_odd: bool,
        region: PlacedRegion,
        clips: PlacedClips,
    },
    Bitmap {
        index: usize,
        rect: Rect,
        transform: Affine,
        region: PlacedRegion,
        clips: PlacedClips,
    },
    Pattern {
        index: usize,
        path: BezPath,
        even_odd: bool,
        tile: Affine,
        region: PlacedRegion,
        clips: PlacedClips,
    },
    Text {
        index: usize,
        transform: Affine,
        clip: Option<Rect>,
        region: PlacedRegion,
        clips: PlacedClips,
    },
}

pub fn bez_path(segs: &[Seg]) -> BezPath {
    let Some(start) = segs.iter().position(|command| matches!(command, Seg::Begin(..))) else {
        return BezPath::new();
    };
    let commands = &segs[start..];
    let mut path = BezPath::with_capacity(commands.len());
    for &segment in commands {
        let op = segment.curve();
        // BezPath::close_path ignores an empty or already closed subpath.
        if matches!(op, kurbo::PathEl::ClosePath) {
            path.close_path();
        } else {
            path.push(op);
        }
    }
    path
}

fn valid_rect(rect: Rect) -> bool {
    bounded([rect.x0, rect.y0, rect.x1, rect.y1])
}

fn bounded<const N: usize>(values: [f64; N]) -> bool {
    values.into_iter().all(|value| value.abs() <= MAX_TARGET)
}

struct Placement<'a> {
    transform: Affine,
    frame: Rect,
    remaining: usize,
    clip_paths: HashMap<*const ClipPath, Option<Arc<PlacedClip>>>,
    previous_region: CachedRegion<'a>,
}

impl<'a> Placement<'a> {
    fn new(transform: Affine, frame: Rect) -> Self {
        Self { transform, frame, remaining: MAX_ELEMENTS, clip_paths: HashMap::new(), previous_region: None }
    }

    fn charge(&mut self, elems: usize) -> Option<()> {
        self.remaining = self.remaining.checked_sub(elems)?;
        Some(())
    }

    fn path(&mut self, segs: &[Seg]) -> Option<BezPath> {
        self.charge(segs.len())?;
        let path = self.transform * bez_path(segs);
        let bbox = path.bounding_box();
        (path.is_finite() && valid_rect(bbox)).then_some(path)
    }

    fn rectangle(&self, box_: [f32; 4]) -> Option<Rect> {
        let [x0, y0, x1, y1] = box_.map(f64::from);
        let placed = self.transform.transform_rect_bbox(Rect::new(x0, y0, x1, y1));
        valid_rect(placed).then_some(placed)
    }

    fn region(&mut self, region: Option<&'a [[f32; 4]]>) -> Option<PlacedRegion> {
        let Some(rectangles) = region else { return Some(None) };
        if let Some((prev, clipped)) = &self.previous_region
            && *prev == rectangles
        {
            return clipped.clone().map(Some);
        }
        self.charge(rectangles.len().checked_mul(5)?)?;
        let mut path = BezPath::new();
        for &edges in rectangles {
            if let Some(rect) = self.rectangle(edges) {
                let clipped = rect.intersect(self.frame);
                if clipped.area() > 0. {
                    path.extend(clipped.path_elements(0.));
                }
            }
        }
        let value = (!path.elements().is_empty()).then(|| Arc::new(path));
        self.previous_region = Some((rectangles, value.clone()));
        value.map(Some)
    }

    fn clips(&mut self, original: &[Arc<ClipPath>]) -> Option<PlacedClips> {
        self.charge(original.len())?;
        let mut placed = Vec::new();
        placed.try_reserve_exact(original.len()).ok()?;
        for clip in original {
            let key = Arc::as_ptr(clip);
            let result = if let Some(result) = self.clip_paths.get(&key) {
                result.clone()
            } else {
                let result = clip.placed_with(|segments| self.path(segments)).map(Arc::new);
                self.clip_paths.insert(key, result.clone());
                result
            };
            placed.push(result?);
        }
        Some(placed)
    }

    fn item(&mut self, index: usize, value: &'a Item) -> Option<PlacedItem> {
        match value {
            Item::Path { segs, fill, stroke, line, even_odd, region, clips } => {
                let region = self.region(region.as_deref())?;
                let clips = self.clips(clips)?;
                let path = self.path(segs)?;
                let units = self.transform.as_coeffs();
                let scale = (units[0] + units[3]) * 0.5;
                let extent = self.frame.union(path.bounding_box());
                let diameter = 2. * extent.width().hypot(extent.height());
                let stroke = stroke.map(|(color, width)| (color, (f64::from(width) * scale).clamp(0., diameter)));
                let line = line.scaled(scale, line.corner.miter_limit)?;
                Some(PlacedItem::Path { path, fill: *fill, stroke, line, even_odd: *even_odd, region, clips })
            }
            Item::Bitmap { transform, region, clips, .. } => {
                let transform = self.transform * Affine::new(*transform);
                let rect = transform.transform_rect_bbox(Rect::new(0., 0., 1., 1.));
                if !bounded(transform.as_coeffs()) || !valid_rect(rect) || rect.width() <= 1e-6 || rect.height() <= 1e-6 {
                    return None;
                }
                Some(PlacedItem::Bitmap { index, rect, transform, region: self.region(region.as_deref())?, clips: self.clips(clips)? })
            }
            Item::Pattern { segs, even_odd, tile, region, clips } => {
                let tile = self.transform * tile.transform();
                (bounded(tile.as_coeffs()) && tile.determinant().abs() > 1e-12).then_some(())?;
                let region = self.region(region.as_deref())?;
                let clips = self.clips(clips)?;
                Some(PlacedItem::Pattern { index, path: self.path(segs)?, even_odd: *even_odd, tile, region, clips })
            }
            Item::Text(text) => {
                let transform = self.transform * Affine::new(text.transform);
                bounded(transform.as_coeffs()).then_some(())?;
                let clip = match text.clip {
                    Some(rect) => Some(self.rectangle(rect)?),
                    None => None,
                };
                Some(PlacedItem::Text { index, transform, clip, region: self.region(text.region.as_deref())?, clips: self.clips(&text.clips)? })
            }
        }
    }
}

impl<Records: AsRef<[Item]>> Picture<Records> {
    pub fn has_size(&self) -> bool {
        [self.extent[0], self.extent[1]].into_iter().all(|n| n.is_finite() && n > 0.)
    }

    pub fn fit(&self, frame: Rect, crop: [f32; 4]) -> Option<Affine> {
        if !self.has_size() || !valid_rect(frame) || frame.width() <= 0. || frame.height() <= 0. {
            return None;
        }
        let [x, y, w, h] = crop_window(crop);
        let scale_x = frame.width() / w;
        let scale_y = frame.height() / h;
        let transform =
            [scale_x / f64::from(self.extent[0]), 0., 0., scale_y / f64::from(self.extent[1]), frame.x0 - x * scale_x, frame.y0 - y * scale_y];
        transform.iter().all(|v| v.is_finite()).then(|| Affine::new(transform))
    }

    pub fn place(&self, frame: Rect, crop: [f32; 4]) -> Vec<PlacedItem> {
        self.placements(frame, crop).collect()
    }

    /// Visit the frame's positioned records without retaining every result.
    pub fn placements(&self, frame: Rect, crop: [f32; 4]) -> impl Iterator<Item = PlacedItem> + '_ {
        let state = self.fit(frame, crop).map(|transform| Placement::new(transform, frame));
        let mut source = self.items.as_ref().iter().enumerate().take(MAX_ELEMENTS);
        let mut state = state;
        std::iter::from_fn(move || {
            let active = state.as_mut()?;
            for (index, item) in source.by_ref() {
                if active.remaining == 0 {
                    return None;
                }
                if let Some(positioned) = active.item(index, item) {
                    return Some(positioned);
                }
            }
            None
        })
    }
}

impl Item {
    pub fn take_pixels(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let Self::Bitmap { width, height, rgba, .. } = self else { return None };
        let (width, height) = (*width, *height);
        let bytes = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        ([width, height].into_iter().all(|v| (1..=MAX_BITMAP_SIDE).contains(&v)) && rgba.len() == bytes)
            .then(|| (width, height, std::mem::take(rgba)))
    }
}
