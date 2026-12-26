//! Apply layout drawing commands and project text links through their transforms.

use std::borrow::Cow;

use super::Exporter;
use super::text::GlyphPaint;
use crate::paint::{append_path, fill, grown, norm, ok, paint_fill, pdf_line_cap, rect_path, shape_effects, shape_path};
use crate::picture::vector_picture;
use crate::tags::Role;
use crate::{
    ContentTag, Draw, Fill, FillRule, LineCap, LineJoin, LineStyle, PathBuilder, Rect, Rgb, ShapeKind, Size, SpanTag, Stroke, StrokeDash, Surface,
    Transform, rgb,
};

use skaf_docs_model::picfx::PicFx;

fn text_pattern(canvas: &mut Surface, shade: skaf_docs_model::props::Shading) -> Option<krilla::paint::Paint> {
    use skaf_docs_model::props::Shading;

    let size = Shading::SAMPLE_SIZE;
    let side = Shading::TILE_SIZE;
    let extent = side as f32 * size;
    let mut tile = canvas.stream_builder();
    let painted = crate::surface::paint_surface(tile.surface(), |pattern| {
        for y in 0..side {
            let mut left = 0;
            while left < side {
                let color = shade.color_at(left, y);
                let right = (left + 1..side).find(|&col| shade.color_at(col, y) != color).unwrap_or(side);
                if let Some(color) = color
                    && let Some(band) = rect_path(&Rect::new(left as f32 * size, y as f32 * size, (right - left) as f32 * size, size))
                {
                    draw_painted_path(pattern, &band, Some(fill(color, 1.0)), None);
                }
                left = right;
            }
        }
    });
    if let Err(error) = painted {
        drop(tile);
        canvas.fail(error);
        return None;
    }
    Some(krilla::paint::Pattern { stream: tile.finish(), width: extent, height: extent, transform: Transform::identity() }.into())
}

pub(super) struct TextClip<'a> {
    bounds: kurbo::Rect,
    to_page: kurbo::Affine,
    ancestor: Option<&'a Self>,
}

impl<'a> TextClip<'a> {
    pub(super) fn new(rect: &Rect, to_page: kurbo::Affine, ancestor: Option<&'a Self>) -> Self {
        Self { bounds: kurbo::Rect::new(f64::from(rect.x), f64::from(rect.y), f64::from(rect.right()), f64::from(rect.bottom())), to_page, ancestor }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TextFrame<'a> {
    to_page: kurbo::Affine,
    tag: Option<usize>,
    turned: bool,
    clip: Option<&'a TextClip<'a>>,
}

impl<'a> TextFrame<'a> {
    const ROOT: Self = Self { tag: None, clip: None, turned: false, to_page: kurbo::Affine::IDENTITY };

    fn inside(mut self, next: [f32; 6], turned: bool) -> Self {
        let child = kurbo::Affine::new(next.map(f64::from));
        self.to_page *= child;
        self.turned |= turned;
        self
    }

    /// Keep a diagonal link's clipped quadrilateral, along with its bounding
    /// box. Axis-aligned coordinates suffice for horizontal and upright text.
    pub(super) fn project_link(self, mut visible: kurbo::Rect) -> Option<(kurbo::Rect, Option<krilla::geom::Quadrilateral>)> {
        let determinant = self.to_page.determinant();
        if !determinant.is_finite() || determinant == 0.0 {
            return None;
        }
        let to_local = self.to_page.inverse();
        let clips = std::iter::successors(self.clip, |clip| clip.ancestor);
        for clip in clips {
            let local_bounds = (to_local * clip.to_page).transform_rect_bbox(clip.bounds);
            visible = visible.intersect(local_bounds);
            if visible.is_zero_area() {
                return None;
            }
        }

        let bounds = self.to_page.transform_rect_bbox(visible);
        let [a, b, c, d, ..] = self.to_page.as_coeffs();
        const TURN_EPSILON: f64 = 1e-6;
        if b.abs().max(c.abs()) < TURN_EPSILON || a.abs().max(d.abs()) < TURN_EPSILON {
            return Some((bounds, None));
        }

        let (mut left, mut right) = (visible.x0, visible.x1);
        if determinant < 0.0 {
            std::mem::swap(&mut left, &mut right);
        }
        let points = [(left, visible.y1), (right, visible.y1), (right, visible.y0), (left, visible.y0)];
        let quad = krilla::geom::Quadrilateral(points.map(|(x, y)| {
            let page = self.to_page * kurbo::Point::new(x, y);
            krilla::geom::Point::from_xy(page.x as f32, page.y as f32)
        }));
        Some((bounds, Some(quad)))
    }
}

pub(super) fn has_turned_link(root: &Draw) -> bool {
    let mut pending = Vec::<(std::slice::Iter<'_, Draw>, bool)>::new();
    let mut descendant = std::slice::from_ref(root).iter();
    let mut under_turn = false;
    loop {
        let Some(item) = descendant.next() else {
            let Some((siblings, turned)) = pending.pop() else { return false };
            descendant = siblings;
            under_turn = turned;
            continue;
        };
        let (children, turned) = match item {
            Draw::Glyphs { link: Some(_), .. } if under_turn => return true,
            Draw::Turned { items, .. } => (items, true),
            Draw::Clip { items, .. } | Draw::Rotated { items, .. } => (items, under_turn),
            _ => continue,
        };
        if !descendant.as_slice().is_empty() {
            pending.push((descendant, under_turn));
        }
        descendant = children.iter();
        under_turn = turned;
    }
}

fn draw_painted_path(canvas: &mut Surface, outline: &krilla::geom::Path, fill: Option<Fill>, stroke: Option<Stroke>) {
    let visible = fill.is_some() || stroke.is_some();
    canvas.set_fill(fill);
    canvas.set_stroke(stroke);
    if visible {
        canvas.draw_path(outline);
    }
    canvas.set_fill(None);
    canvas.set_stroke(None);
}

fn capped_pen(Rgb(r, g, b): Rgb, width: f32, dashes: &[f32], line_cap: LineCap) -> Stroke {
    Stroke {
        width,
        paint: rgb::Color::new(r, g, b).into(),
        line_cap,
        dash: if dashes.is_empty() { None } else { Some(StrokeDash { array: dashes.to_vec(), offset: 0.0 }) },
        ..Stroke::default()
    }
}

impl Exporter<'_> {
    fn draw_glyphs_item(&mut self, canvas: &mut Surface, item: &Draw, tag: Option<usize>, frame: Option<TextFrame<'_>>) {
        let Draw::Glyphs { face, size, glyphs, color, alpha, synth_bold, synth_italic, text, link, ranges, x_scale, .. } = item else { return };
        let Some(&(_, origin, _)) = glyphs.first() else { return };
        let style = GlyphPaint::new(*color, *alpha, *synth_bold, *synth_italic);
        let ratio = if x_scale.is_finite() && *x_scale > 0.0 && (x_scale - 1.0).abs() > 1e-4 { *x_scale } else { 1.0 };
        let coordinates = if ratio == 1.0 {
            Cow::Borrowed(glyphs.as_slice())
        } else {
            let adjusted = glyphs.iter().map(|&(id, x, y)| (id, origin + (x - origin) / ratio, y)).collect::<Vec<_>>();
            canvas.push_transform(&Transform::from_row(ratio, 0.0, 0.0, 1.0, origin * (1.0 - ratio), 0.0));
            Cow::Owned(adjusted)
        };
        self.glyphs(canvas, (face, *size), &coordinates, style, (text, ranges), tag);
        if ratio != 1.0 {
            canvas.pop();
        }
        if let Some(target) = link.as_ref().filter(|_| self.opts.links) {
            self.link_rect(face, *size, glyphs, target, frame, ratio);
        }
    }

    pub(super) fn draw_line_glyphs(&mut self, canvas: &mut Surface, item: &Draw, paragraph: usize, frame: Option<TextFrame<'_>>) {
        let tagged_link = self.opts.links && self.opts.tagged_output() && matches!(item, Draw::Glyphs { link: Some(_), .. });
        if !tagged_link {
            self.draw_glyphs_item(canvas, item, Some(paragraph), frame);
        } else {
            self.last_link = None;
            let identifier = canvas.start_tagged(ContentTag::Span(SpanTag::empty()));
            self.draw_glyphs_item(canvas, item, None, frame);
            canvas.end_tagged();
            self.attach_para_link(paragraph, identifier);
        }
    }

    pub(super) fn draw_linked_turn(&mut self, canvas: &mut Surface, item: &Draw, paragraph: usize, clip: Option<&TextClip<'_>>) {
        let mut frame = TextFrame { clip, ..TextFrame::ROOT };
        if self.opts.tagged_output() {
            frame.tag = Some(paragraph);
        }
        self.draw_in_frame(canvas, item, Some(frame));
    }

    pub(super) fn draw(&mut self, canvas: &mut Surface, item: &Draw) {
        match item {
            Draw::Glyphs { .. } => self.draw_glyphs_item(canvas, item, None, None),
            _ => self.draw_in_frame(canvas, item, None),
        }
    }

    fn draw_transformed(&mut self, canvas: &mut Surface, draws: &[Draw], matrix: [f32; 6], turn: bool, frame: Option<TextFrame<'_>>) {
        let [a, b, c, d, e, f] = matrix;
        canvas.push_transform(&Transform::from_row(a, b, c, d, e, f));
        let child = self.opts.links.then(|| frame.unwrap_or(TextFrame::ROOT).inside(matrix, turn));
        for item in draws {
            self.draw_in_frame(canvas, item, child);
        }
        canvas.pop();
    }

    fn draw_in_frame(&mut self, canvas: &mut Surface, item: &Draw, frame: Option<TextFrame<'_>>) {
        let tag = frame.and_then(|frame| frame.tag);
        if let Some(entry) = tag
            && !matches!(item, Draw::Glyphs { .. } | Draw::Clip { .. } | Draw::Turned { .. } | Draw::Rotated { .. })
        {
            self.draw_one(canvas, item, Role::Para(entry), None);
            return;
        }

        match item {
            Draw::Glyphs { .. } => {
                let link_space = frame.filter(|frame| frame.turned);
                if let Some(entry) = tag {
                    self.draw_line_glyphs(canvas, item, entry, link_space);
                } else {
                    self.draw_glyphs_item(canvas, item, None, link_space);
                }
            }
            Draw::Figure { draws, .. } => {
                for piece in draws {
                    self.draw(canvas, piece);
                }
            }
            Draw::Clip { rect, items } => {
                if let Some(outline) = rect_path(rect) {
                    canvas.push_clip_path(&outline, &FillRule::NonZero);
                    let parent = frame.unwrap_or(TextFrame::ROOT);
                    let clip = TextClip::new(rect, parent.to_page, parent.clip);
                    let children = self.opts.links.then_some(TextFrame { clip: Some(&clip), ..parent });
                    for item in items {
                        self.draw_in_frame(canvas, item, children);
                    }
                    canvas.pop();
                }
            }
            Draw::Turned { x, y, turn, items } if ok(*x) && ok(*y) => {
                self.draw_transformed(canvas, items, Draw::turn_matrix(*turn, *x, *y), true, frame);
            }
            Draw::Rotated { cx, cy, spin, items } if ok(*cx) && ok(*cy) => {
                self.draw_transformed(canvas, items, spin.matrix(*cx, *cy), false, frame);
            }
            Draw::Fill { rect, color, alpha, .. } => {
                if let Some(shape) = rect_path(rect) {
                    draw_painted_path(canvas, &shape, Some(fill(*color, *alpha)), None);
                }
            }
            Draw::TextShade { rect, shading, alpha } => {
                let Some(outline) = rect_path(rect) else { return };
                let paint = match self.shading_patterns.get(shading) {
                    Some(paint) => paint.clone(),
                    None => {
                        let Some(paint) = text_pattern(canvas, *shading) else { return };
                        // Each stream belongs to this exporter and its PDF.
                        if self.shading_patterns.len() < 64 {
                            self.shading_patterns.insert(*shading, paint.clone());
                        }
                        paint
                    }
                };
                draw_painted_path(canvas, &outline, Some(Fill { paint, opacity: norm(*alpha), rule: FillRule::NonZero }), None);
            }
            Draw::Image { rect, media, crop, alpha, fx, .. } => {
                if let Some(hits) = self.figure_hits.as_mut()
                    && let Some(&index) = self.picture_link_at.get(&std::ptr::from_ref(item).addr())
                {
                    hits.found(index);
                }
                self.picture(canvas, rect, media, crop, *alpha, *fx);
            }
            Draw::Line { x0, y0, x1, y1, width, color, stroke, alpha, .. } => {
                self.line(canvas, (*x0, *y0, *x1, *y1), *width, *color, *stroke, *alpha)
            }
            Draw::Path { segs, fill, stroke, stroke_width, dash, cap } => {
                let mut builder = PathBuilder::new();
                append_path(&mut builder, &skaf_docs_layout::display::seg_path(segs));
                if let Some(outline) = builder.finish() {
                    let width = skaf_docs_geom::connector_width(*stroke_width);
                    let pen = stroke.map(|color| capped_pen(color, width, dash, pdf_line_cap(*cap)));
                    draw_painted_path(canvas, &outline, fill.as_ref().map(paint_fill), pen);
                }
            }
            Draw::Ink { pts, width, color, alpha } => {
                let mut points = pts.iter().copied().filter(|&(x, y)| ok(x) && ok(y));
                if let Some((left, top)) = points.next() {
                    let mut builder = PathBuilder::new();
                    builder.move_to(left, top);
                    let (next_x, next_y) = points.next().unwrap_or((left, top));
                    builder.line_to(next_x, next_y);
                    for (x, y) in points {
                        builder.line_to(x, y);
                    }
                    if let Some(outline) = builder.finish() {
                        let w = if width.is_finite() { skaf_docs_geom::stroke_width(*width) } else { 1.0 };
                        let mut brush = capped_pen(*color, w, &[], LineCap::Round);
                        brush.line_join = LineJoin::Round;
                        brush.opacity = norm(*alpha);
                        draw_painted_path(canvas, &outline, None, Some(brush));
                    }
                }
            }
            Draw::Shape { rect, kind, fill: color, stroke, stroke_width, effects, corner, dash, cap } => {
                let Some(outline) = shape_path(*kind, rect, *corner) else { return };
                let paint = color.as_ref().filter(|_| *kind != ShapeKind::Line);
                let effects = effects.sanitized();
                if !effects.is_empty() && (paint.is_some() || stroke.is_some()) {
                    shape_effects(canvas, (*kind, *corner), rect, &effects, (paint.is_some(), stroke.is_some(), *stroke_width));
                }
                if let Some((radius, paint)) = effects.soft_edge.zip(paint) {
                    let radius = radius.min(rect.w.min(rect.h) * 0.5).max(0.0);
                    for (margin, ink) in paint.soft_bands(radius) {
                        let region = grown(rect, margin, 0.0, 0.0);
                        if let Some(path) = shape_path(*kind, &region, *corner) {
                            draw_painted_path(canvas, &path, Some(paint_fill(&ink)), None);
                        }
                    }
                } else {
                    let pen = stroke.map(|style| capped_pen(style, skaf_docs_geom::stroke_width(*stroke_width), dash, pdf_line_cap(*cap)));
                    draw_painted_path(canvas, &outline, paint.map(paint_fill), pen);
                }
            }
            Draw::Art { path, fx, color, alpha, .. } => {
                for layer in skaf_docs_layout::wordart::art_layers(path, fx, *color, *alpha) {
                    let mut builder = PathBuilder::new();
                    append_path(&mut builder, &layer.path);
                    let Some(outline) = builder.finish() else { continue };
                    let fill = paint_fill(&layer.paint);
                    if let Some(weight) = layer.stroke {
                        let stroke = Stroke {
                            paint: fill.paint,
                            width: weight.clamp(0.1, 400.0),
                            opacity: fill.opacity,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        };
                        draw_painted_path(canvas, &outline, None, Some(stroke));
                    } else {
                        draw_painted_path(canvas, &outline, Some(fill), None);
                    }
                }
            }
            Draw::Mark { .. } | Draw::MarkText { .. } | Draw::Turned { .. } | Draw::Rotated { .. } => {}
        }
    }

    fn line(&mut self, canvas: &mut Surface, (left, top, right, bottom): (f32, f32, f32, f32), weight: f32, tint: Rgb, style: LineStyle, alpha: f32) {
        if ![left, top, right, bottom].into_iter().all(ok) {
            return;
        }
        let weight = if weight.is_finite() { weight.clamp(0.1, 100.0) } else { 0.5 };
        let (dx, dy) = (right - left, bottom - top);
        let make_pen = |width, line_cap, dash| Stroke {
            width,
            line_cap,
            dash,
            paint: rgb::Color::new(tint.0, tint.1, tint.2).into(),
            opacity: norm(alpha),
            ..Stroke::default()
        };
        let paint_segment = |canvas: &mut Surface, shift_x, shift_y| {
            let mut path = PathBuilder::new();
            path.move_to(left + shift_x, top + shift_y);
            path.line_to(right + shift_x, bottom + shift_y);
            if let Some(path) = path.finish() {
                canvas.draw_path(&path);
            }
        };

        canvas.set_fill(None);
        if style == LineStyle::Wave {
            let length = (dx * dx + dy * dy).sqrt();
            if length >= 0.001 {
                let tangent = (dx / length, dy / length);
                let amplitude = (weight * 1.2).max(0.8);
                let mut path = PathBuilder::new();
                path.move_to(left, top);
                let at = |distance, height| (left + tangent.0 * distance - tangent.1 * height, top + tangent.1 * distance + tangent.0 * height);
                let (mut start, mut height) = (0.0_f32, -amplitude);
                while start < length.min(20_000.0) {
                    let end = (start + amplitude * 2.0).min(length);
                    let control = at((start + end) * 0.5, height);
                    let point = at(end, 0.0);
                    path.quad_to(control.0, control.1, point.0, point.1);
                    height = -height;
                    start = end;
                }
                if let Some(path) = path.finish() {
                    canvas.set_stroke(Some(make_pen(weight * 0.8, LineCap::Round, None)));
                    canvas.draw_path(&path);
                }
            }
        } else if matches!(style, LineStyle::Double | LineStyle::Triple) {
            let length = (dx * dx + dy * dy).sqrt().max(0.001);
            let separation = if style == LineStyle::Double { 0.9 } else { 1.8 };
            let offset = (-dy / length * weight * separation, dx / length * weight * separation);
            canvas.set_stroke(Some(make_pen(weight * 0.6, LineCap::Butt, None)));
            paint_segment(canvas, offset.0, offset.1);
            if style == LineStyle::Triple {
                paint_segment(canvas, 0.0, 0.0);
            }
            paint_segment(canvas, -offset.0, -offset.1);
        } else {
            let dash = style.dash_lengths(weight, dx.hypot(dy)).map(|array| StrokeDash { array, offset: 0.0 });
            canvas.set_stroke(Some(make_pen(weight, LineCap::Butt, dash)));
            paint_segment(canvas, 0.0, 0.0);
        }
        canvas.set_stroke(None);
    }

    /// Fill the sheet with a texture or place a single centered page image.
    pub(super) fn page_picture(&mut self, canvas: &mut Surface, background: &skaf_docs_model::PagePicture, width: f32, height: f32) {
        if [width, height].into_iter().any(|side| !side.is_finite() || side <= 0.0) {
            return;
        }
        // When a page stretches its background, there is no need to read its
        // dimensions before the actual image decoder runs.
        let tile = background.fill_type.eq_ignore_ascii_case("tile");
        let center = background.fill_type.eq_ignore_ascii_case("center");
        let dimensions = if tile || center {
            self.doc.media.get(&background.image.media).and_then(|data| skaf_docs_geom::picture::dimensions(data))
        } else {
            None
        };
        let mut draw = |rect| self.picture(canvas, &rect, &background.image.media, &[0.0; 4], 1.0, PicFx::default());
        if let Some((columns, rows)) = dimensions {
            if center {
                let (w, h) = centred_size(columns, rows, width, height);
                draw(Rect::new((width - w) / 2.0, (height - h) / 2.0, w, h));
                return;
            }
            let (w, h) = (columns as f32 * 0.75, rows as f32 * 0.75);
            if w >= 1.0 && h >= 1.0 && (width / w).ceil() * (height / h).ceil() <= 4096.0 {
                let mut y = 0.0;
                while y < height {
                    let mut x = 0.0;
                    while x < width {
                        draw(Rect::new(x, y, w, h));
                        x += w;
                    }
                    y += h;
                }
                return;
            }
        }
        draw(Rect::new(0.0, 0.0, width, height));
    }

    fn picture(&mut self, canvas: &mut Surface, window: &Rect, media: &str, crop: &[f32; 4], alpha: f32, correction: PicFx) {
        let Some(outline) = rect_path(window) else { return };
        if let Some(metafile) = self.vector(media) {
            vector_picture(self, canvas, &metafile, window, crop, &outline, alpha);
            return;
        }
        let Some(bitmap) = self.image(media, correction) else {
            let placeholder = fill(Rgb(208, 208, 208), 1.0);
            draw_painted_path(canvas, &outline, Some(placeholder), None);
            return;
        };
        let [left, top, horizontal, vertical] = skaf_docs_layout::crop_window(*crop).map(|fraction| fraction as f32);
        let width = window.w / horizontal;
        let height = window.h / vertical;
        let x = window.x - left * width;
        let y = window.y - top * height;
        if ![width, height, x, y].into_iter().all(f32::is_finite) {
            return;
        }
        let Some(draw_size) = Size::from_wh(width.max(0.01), height.max(0.01)) else { return };
        let transform = Transform::from_translate(x, y);
        let mut layers = 2;
        if alpha < 0.999 {
            canvas.push_opacity(norm(alpha));
            layers += 1;
        }
        canvas.push_clip_path(&outline, &FillRule::NonZero);
        canvas.push_transform(&transform);
        canvas.draw_image(bitmap, draw_size);
        for _ in 0..layers {
            canvas.pop();
        }
    }
}

fn centred_size(columns: u32, rows: u32, page_width: f32, page_height: f32) -> (f32, f32) {
    if columns == 0 || rows == 0 {
        return (0.0, 0.0);
    }
    const POINTS_PER_PIXEL: f32 = 72.0 / 96.0;
    let width = columns as f32 * POINTS_PER_PIXEL;
    let height = rows as f32 * POINTS_PER_PIXEL;
    let fit = 1.0_f32.min((page_width * 4.0) / width).min((page_height * 4.0) / height);
    (width * fit, height * fit)
}

#[test]
fn a_centered_background_keeps_its_proportions_and_stops_at_four_pages() {
    let cases = [
        ((160, 320), (612.0, 792.0), (120.0, 240.0)),
        ((20_000, 10_000), (125.0, 80.0), (500.0, 250.0)),
        ((10_000, 20_000), (80.0, 125.0), (250.0, 500.0)),
        ((0, 100), (80.0, 125.0), (0.0, 0.0)),
        ((100, 0), (80.0, 125.0), (0.0, 0.0)),
    ];
    for ((w, h), (paper_w, paper_h), (width, height)) in cases {
        let (actual_w, actual_h) = centred_size(w, h, paper_w, paper_h);
        assert!((actual_w - width).abs() <= 0.001 && (actual_h - height).abs() <= 0.001, "{actual_w} × {actual_h}");
    }
}
