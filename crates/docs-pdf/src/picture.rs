//! Prepare raster resources and render metafile items into a PDF surface.

use std::collections::HashMap;

use kurbo::{Affine, BezPath, Shape as _};
use skaf_docs_geom::{MAX_DECODED_BYTES, picture};
use skaf_docs_metafile::{Cap, Item, Join, LineStyle, Picture, PlacedClip, PlacedItem, Tile};
use skaf_docs_model::picfx::PicFx;

use super::exporter::Exporter;
use super::paint::{append_path, norm};
use super::{
    Arc, Fill, FillRule, Image, LineCap, LineJoin, NormalizedF32, Path, PathBuilder, Rect, Size, Stroke, StrokeDash, Surface, Transform, rgb,
};

const MAX_EMBEDDED_SIDE: u32 = 30_000;
// A zero-width PDF stroke has no bounds and can disappear in an opacity group.
const COSMETIC_WIDTH: f64 = 0.25;

struct TileImage {
    image: Option<Image>,
    color: [u8; 4],
    width: u32,
    height: u32,
}

enum Resource {
    Bitmap(Image),
    Brush(Arc<TileImage>),
}

pub(crate) struct Vector {
    metafile: Picture,
    /// Paths and text have no entry. Image-less vector drawings use no heap
    /// space for raster resources.
    resources: HashMap<usize, Resource>,
}

fn render_tile(tile: &Tile) -> TileImage {
    let width = tile.dimensions[0];
    let height = tile.dimensions[1];
    let color = skaf_docs_layout::metafile_average_color(&tile.rgba);
    let correct_length = skaf_docs_geom::rgba_bytes(width, height).is_some_and(|count| count != 0 && count == tile.rgba.len() as u64);
    let image = correct_length.then(|| Image::from_rgba8(tile.rgba.clone(), width, height));
    TileImage { width, height, color, image }
}

pub(crate) fn build_vector(bytes: &[u8]) -> Option<Vector> {
    let mut metafile = skaf_docs_metafile::parse(bytes).ok()?;
    if !metafile.has_size() {
        return None;
    }

    let mut resources = HashMap::new();
    let mut brushes: HashMap<*const Tile, Arc<TileImage>> = HashMap::new();
    for (index, entry) in metafile.items.iter_mut().enumerate() {
        let resource = match entry {
            Item::Pattern { tile, .. } => {
                let brush = brushes.entry(Arc::as_ptr(tile)).or_insert_with(|| Arc::new(render_tile(tile)));
                Resource::Brush(brush.clone())
            }
            Item::Bitmap { .. } => {
                let Some((w, h, pixels)) = entry.take_pixels() else { continue };
                Resource::Bitmap(Image::from_rgba8(pixels, w, h))
            }
            _ => continue,
        };
        resources.insert(index, resource);
    }
    Some(Vector { metafile, resources })
}

pub(crate) fn paint_of([r, g, b, alpha]: [u8; 4]) -> (rgb::Color, NormalizedF32) {
    let opacity = f32::from(alpha) / f32::from(u8::MAX);
    (rgb::Color::new(r, g, b), norm(opacity))
}

fn rule(even_odd: bool) -> FillRule {
    if even_odd { FillRule::EvenOdd } else { FillRule::NonZero }
}

fn convert(path: &BezPath) -> Option<Path> {
    let mut output = PathBuilder::new();
    append_path(&mut output, path);
    output.finish()
}

fn matrix(coefficients: [f64; 6]) -> Option<Transform> {
    let [a, b, c, d, e, f] = coefficients.map(|value| value as f32);
    [a, b, c, d, e, f].into_iter().all(f32::is_finite).then(|| Transform::from_row(a, b, c, d, e, f))
}

fn bitmap_position(transform: Affine, bounds: kurbo::Rect) -> Option<(Size, Transform)> {
    let coefficients = transform.as_coeffs();
    let [sx, ry, rx, sy, _, _] = coefficients;
    if rx == 0.0 && ry == 0.0 && sx > 0.0 && sy > 0.0 {
        let size = Size::from_wh(bounds.width() as f32, bounds.height() as f32)?;
        let placement = matrix([1.0, 0.0, 0.0, 1.0, bounds.x0, bounds.y0])?;
        Some((size, placement))
    } else {
        Some((Size::from_wh(1.0, 1.0)?, matrix(coefficients)?))
    }
}

fn fill_brush(s: &mut Surface, tile: &TileImage, mapping: Affine, rule: FillRule) -> Fill {
    let transform = matrix(mapping.as_coeffs());
    if let Some(image) = &tile.image
        && let Some((size, transform)) = Size::from_wh(tile.width as f32, tile.height as f32).zip(transform)
    {
        let mut builder = s.stream_builder();
        let painted = crate::surface::paint_surface(builder.surface(), |pattern| pattern.draw_image(image.clone(), size));
        match painted {
            Ok(()) => {
                let brush = krilla::paint::Pattern { stream: builder.finish(), width: tile.width as f32, height: tile.height as f32, transform };
                return Fill { paint: brush.into(), opacity: NormalizedF32::ONE, rule };
            }
            Err(error) => s.fail(error),
        }
    }
    let (paint, opacity) = paint_of(tile.color);
    Fill { paint: paint.into(), opacity, rule }
}

fn draw_pen(color: [u8; 4], width: f64, style: &LineStyle, geometry: &BezPath) -> Stroke {
    let (paint, opacity) = paint_of(color);
    let cap = match style.cap {
        Cap::Flat => LineCap::Butt,
        Cap::Round => LineCap::Round,
        Cap::Square => LineCap::Square,
    };
    let join = match style.corner.kind {
        Join::Bevel => LineJoin::Bevel,
        Join::Miter => LineJoin::Miter,
        Join::Round => LineJoin::Round,
    };
    let dash = (!style.dash.is_empty())
        .then(|| skaf_docs_layout::metafile_dashes(&style.dash, width == 0.0, COSMETIC_WIDTH, geometry.perimeter(1.0)))
        .flatten()
        .map(|lengths| StrokeDash { array: lengths.into_iter().map(|length| length as f32).collect(), offset: 0.0 });
    Stroke {
        paint: paint.into(),
        opacity,
        width: width.max(COSMETIC_WIDTH) as f32,
        line_cap: cap,
        line_join: join,
        dash,
        miter_limit: skaf_docs_layout::metafile_miter_limit(style.corner.miter_limit),
    }
}

/// Cache the paths for the previous item's device clips. Adjacent record
/// groups frequently share a large clipping region.
#[derive(Default)]
struct ClipStack {
    region: Option<(Arc<BezPath>, Option<Path>)>,
    paths: Vec<(Arc<PlacedClip>, Option<Path>)>,
}

impl ClipStack {
    fn enter(&mut self, region: Option<Arc<BezPath>>, paths: Vec<Arc<PlacedClip>>) -> Option<()> {
        self.region = match region {
            Some(region) => match self.region.take() {
                Some(entry) if Arc::ptr_eq(&entry.0, &region) => Some(entry),
                _ => {
                    let converted = convert(&region);
                    Some((region, converted))
                }
            },
            None => None,
        };
        let reused = self.paths.iter().zip(&paths).take_while(|(held, required)| Arc::ptr_eq(&held.0, required)).count();
        self.paths.truncate(reused);
        self.paths.extend(paths.into_iter().skip(reused).map(|path| {
            let converted = convert(path.geometry());
            (path, converted)
        }));
        let valid_region = self.region.as_ref().is_none_or(|(_, p)| p.is_some());
        (valid_region && self.paths.iter().all(|(_, p)| p.is_some())).then_some(())
    }

    fn draw(&self, surface: &mut Surface, paint: impl FnOnce(&mut Surface)) {
        let mut levels = 0;
        if let Some((_, Some(region))) = self.region.as_ref() {
            surface.push_clip_path(region, &FillRule::NonZero);
            levels += 1;
        }
        for (record, resolved) in &self.paths {
            if let Some(path) = resolved {
                surface.push_clip_path(path, &rule(record.even_odd()));
                levels += 1;
            }
        }
        paint(surface);
        for _ in 0..levels {
            surface.pop();
        }
    }
}

pub(crate) fn vector_picture(
    exporter: &mut Exporter,
    surface: &mut Surface,
    vector: &Vector,
    frame: &Rect,
    crop: &[f32; 4],
    clip: &Path,
    alpha: f32,
) {
    let bounds = kurbo::Rect::new(f64::from(frame.x), f64::from(frame.y), f64::from(frame.right()), f64::from(frame.bottom()));
    let placed = vector.metafile.place(bounds, skaf_docs_layout::crop_sides(*crop));
    if placed.is_empty() {
        return;
    }
    let opacity_group = alpha < 0.999;
    if opacity_group {
        surface.push_opacity(norm(alpha));
    }
    surface.push_clip_path(clip, &FillRule::NonZero);
    let mut stack = ClipStack::default();
    for record in placed {
        match record {
            PlacedItem::Bitmap { index, rect, transform, region, clips } => {
                let Some(Resource::Bitmap(bitmap)) = vector.resources.get(&index) else { continue };
                let Some((size, transform)) = bitmap_position(transform, rect) else { continue };
                if stack.enter(region, clips).is_some() {
                    stack.draw(surface, |canvas| {
                        canvas.push_transform(&transform);
                        canvas.draw_image(bitmap.clone(), size);
                        canvas.pop();
                    });
                }
            }
            PlacedItem::Pattern { index, path, even_odd, tile, region, clips } => {
                let Some(Resource::Brush(resource)) = vector.resources.get(&index) else { continue };
                let Some(path) = convert(&path) else { continue };
                if stack.enter(region, clips).is_some() {
                    stack.draw(surface, |canvas| {
                        let fill = fill_brush(canvas, resource, tile, rule(even_odd));
                        canvas.set_fill(Some(fill));
                        canvas.set_stroke(None);
                        canvas.draw_path(&path);
                    });
                }
            }
            PlacedItem::Text { index, transform, clip, region, clips } => {
                let Some(Item::Text(text)) = vector.metafile.items.get(index) else { continue };
                if stack.enter(region, clips).is_some() {
                    stack.draw(surface, |canvas| {
                        let text_clip = clip.and_then(|r| convert(&r.to_path(0.1)));
                        if let Some(path) = &text_clip {
                            canvas.push_clip_path(path, &FillRule::NonZero);
                        }
                        exporter.vector_text(canvas, text, transform);
                        if text_clip.is_some() {
                            canvas.pop();
                        }
                    });
                }
            }
            PlacedItem::Path { path, fill, stroke, line, even_odd, region, clips } => {
                let Some(outline) = convert(&path) else { continue };
                if stack.enter(region, clips).is_some() {
                    stack.draw(surface, |canvas| {
                        canvas.set_fill(fill.map(|color| {
                            let (paint, opacity) = paint_of(color);
                            Fill { paint: paint.into(), opacity, rule: rule(even_odd) }
                        }));
                        canvas.set_stroke(stroke.map(|(color, width)| draw_pen(color, width, &line, &path)));
                        canvas.draw_path(&outline);
                    });
                }
            }
        }
    }

    surface.set_fill(None);
    surface.set_stroke(None);
    surface.pop();
    if opacity_group {
        surface.pop();
    }
}

pub(crate) fn load_image(bytes: &Arc<Vec<u8>>, correction: PicFx) -> Option<Image> {
    load_image_within(bytes, correction, MAX_DECODED_BYTES)
}

pub(crate) fn load_image_within(bytes: &Arc<Vec<u8>>, correction: PicFx, budget: u64) -> Option<Image> {
    let pixels = picture::decode_for_drawing(bytes, budget, MAX_EMBEDDED_SIDE).ok()?;
    // The shared probe and decoder verify the dimensions and working set
    // before deciding whether or not to preserve the original JPEG stream.
    let passthrough = !correction.changes_pixels()
        && matches!(pixels.color(), image::ColorType::L8 | image::ColorType::Rgb8)
        && picture::guess_format(bytes) == Some(image::ImageFormat::Jpeg);
    if passthrough {
        drop(pixels);
        return Image::from_jpeg(bytes.clone().into(), true).ok();
    }
    let (width, height) = (pixels.width(), pixels.height());
    let mut rgba = pixels.into_rgba8().into_raw();
    correction.apply_rgba(&mut rgba);
    Some(Image::from_rgba8(rgba, width, height))
}
