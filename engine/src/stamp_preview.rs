//! Read-only page and annotation layers for moving comments or resizing stamps.

use std::sync::Arc;

use baya_pdf_render::{PageRenderer, RenderConfig, RenderPool, RenderRequest, RenderedPage};
use craft_pdf::cos::{Dict, Document as CosDocument, Object, SaveOptions, write_incremental};

use crate::{Document, guard};

/// Read-only layers for interactive movement and resizing: the page without the stamp, and the
/// stamp alone on a transparent page. Moving or resizing a stamp only changes its `/Rect`, which
/// its appearance is stretched to fit, so these two show the result before it is applied.
/// Preparing them never changes the working bytes, dirty flag or undo history.
pub struct StampPreview {
    page: usize,
    background: Arc<Vec<u8>>,
    stamp: Arc<Vec<u8>>,
    config: RenderConfig,
}

impl StampPreview {
    /// One worker for the page beneath the stamp.
    pub fn background_renderer(&self) -> RenderPool {
        RenderPool::new(self.background.clone(), 1, self.config.clone())
    }

    /// One worker for the stamp alone: its page has no content, no other annotations and no
    /// background, so only the stamp's own pixels are drawn.
    pub fn stamp_renderer(&self) -> RenderPool {
        RenderPool::new(self.stamp.clone(), 1, self.stamp_config())
    }

    /// The page beneath the stamp, rendered synchronously with the renderer's normal pixel limits.
    pub fn render_background(&self, scale: f32) -> Result<RenderedPage, String> {
        self.render(&self.background, self.config.clone(), scale)
    }

    /// The stamp alone on a transparent page, rendered like [`Self::render_background`].
    pub fn render_stamp(&self, scale: f32) -> Result<RenderedPage, String> {
        self.render(&self.stamp, self.stamp_config(), scale)
    }

    fn stamp_config(&self) -> RenderConfig {
        RenderConfig { transparent: true, ..self.config.clone() }
    }

    fn render(&self, bytes: &Arc<Vec<u8>>, config: RenderConfig, scale: f32) -> Result<RenderedPage, String> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err("preview scale must be finite and positive".into());
        }
        guard(|| {
            let out = PageRenderer::new(bytes.clone(), config).render(RenderRequest { page: self.page, scale, ..Default::default() });
            if let Some(e) = &out.error {
                return Err(e.clone());
            }
            Ok(out)
        })?
    }
}

impl Document {
    /// The layers that show the stamp at `(page, index)` moved or resized as it is dragged.
    /// `None` for an annotation that isn't a stamp, or one without an appearance to draw.
    pub fn stamp_preview(&self, page: usize, index: usize) -> Result<Option<StampPreview>, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            let is_stamp = self.info.annotations.iter().any(|a| a.page == page && a.index == index && a.subtype == "Stamp");
            if !is_stamp {
                return Ok(None);
            }
            let mut stamp = editor.cos.clone();
            if !baya_pdf_annot::isolate_annotation(&mut stamp, page, index).map_err(|e| e.to_string())? {
                return Ok(None);
            }
            let mut background = editor.cos.clone();
            baya_pdf_annot::lift_annotation(&mut background, page, index).map_err(|e| e.to_string())?;
            // The page beneath as it is displayed: comments without an appearance get theirs.
            let background = baya_pdf_annot::with_missing_appearances(&background).unwrap_or(background);
            let write = |cos: &craft_pdf::cos::Document| write_incremental(cos, &SaveOptions::default()).map(Arc::new).map_err(|e| e.to_string());
            Ok(Some(StampPreview { page, background: write(&background)?, stamp: write(&stamp)?, config: self.config.clone() }))
        })?
    }
}

/// Comments alone on a transparent page, for drawing them where they go while they are moved.
/// The page beneath keeps showing them where they were until the move is applied: rendering the page
/// without it would cost a whole page's render at every drag on a heavy plan. Read-only, as
/// [`StampPreview`] is.
pub struct CommentLayer {
    page: usize,
    bytes: Arc<Vec<u8>>,
    config: RenderConfig,
}

impl CommentLayer {
    /// One worker for the comments alone: their page has no content and no other annotations.
    pub fn renderer(&self) -> RenderPool {
        RenderPool::new(self.bytes.clone(), 1, self.transparent())
    }

    /// The comments alone, rendered synchronously with the renderer's normal pixel limits.
    pub fn render(&self, scale: f32) -> Result<RenderedPage, String> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err("preview scale must be finite and positive".into());
        }
        guard(|| {
            let out =
                PageRenderer::new(self.bytes.clone(), self.transparent()).render(RenderRequest { page: self.page, scale, ..Default::default() });
            if let Some(e) = &out.error {
                return Err(e.clone());
            }
            Ok(out)
        })?
    }

    fn transparent(&self) -> RenderConfig {
        RenderConfig { transparent: true, ..self.config.clone() }
    }
}

impl Document {
    /// The comments at `indices` on `page` alone (the ones moved together), drawn as on screen:
    /// one without an appearance of its own gets the one the page view draws. `None` when one
    /// of them doesn't exist or none has anything to draw.
    pub fn comment_layer(&self, page: usize, indices: &[usize]) -> Result<Option<CommentLayer>, String> {
        guard(|| {
            let editor = self.editor.as_ref().ok_or("the document can't be read")?;
            if indices.is_empty() || !indices.iter().all(|&i| self.info.annotations.iter().any(|a| a.page == page && a.index == i)) {
                return Ok(None);
            }
            let mut alone = baya_pdf_annot::with_missing_appearances(&editor.cos).unwrap_or_else(|| editor.cos.clone());
            if !baya_pdf_annot::isolate_annotations(&mut alone, page, indices).map_err(|e| e.to_string())? {
                return Ok(None);
            }
            let bytes = write_incremental(&alone, &SaveOptions::default()).map(Arc::new).map_err(|e| e.to_string())?;
            Ok(Some(CommentLayer { page, bytes, config: self.config.clone() }))
        })?
    }
}

impl Document {
    /// Capture both layers of a dragged annotation from the current document. Run the returned
    /// job on a worker and install both layers together. The caller owns the revision check.
    pub fn annotation_drag_job(
        &self,
        page: usize,
        index: usize,
        scale: f32,
    ) -> Option<impl FnOnce() -> Result<(RenderedPage, RenderedPage), String> + Send + 'static> {
        if !scale.is_finite()
            || scale <= 0.
            || self.config.hide_comments
            || !self
                .info
                .annotations
                .iter()
                .any(|a| a.page == page && a.index == index && !a.locked && a.is_comment() && matches!(a.subtype.as_str(), "Text" | "Ink" | "Square"))
        {
            return None;
        }
        let cos = self.editor.as_ref()?.cos.clone();
        let display = (!Arc::ptr_eq(&self.display, &self.bytes)).then(|| self.display.clone());
        let config = crate::live_scripts::screen_config(self);
        let covered = self.covered_fields().remove(&page);
        let tiled = self.tiled_notes(Some(page));
        Some(move || {
            guard(|| {
                let annotation = annotation_object(&cos, page, index).ok_or("The annotation is no longer available.")?;
                let dict = annotation.as_dict().ok_or("The annotation is unavailable.")?;
                if !visible(&cos, dict) {
                    return Err("The annotation is hidden.".into());
                }
                // Use the same appearances and form values as the viewer. The display copy
                // also contains status layers and any annotation geometry repaired for display.
                let mut prepared = match display {
                    Some(display) => cos.open_with_same_credentials(display).map_err(|e| e.to_string())?,
                    None => cos,
                };
                for reference in tiled {
                    crate::note_icons::appearance(&mut prepared, reference).map_err(|e| e.to_string())?;
                }
                let mut background = prepared.clone();
                let mut overlay = prepared;
                baya_pdf_annot::lift_annotation(&mut background, page, index).map_err(|e| e.to_string())?;
                // Lift by the real annotation index before preparing viewer paint order.
                if let Some(fields) = covered
                    && let Some(p) = baya_pdf_model::page_at(&background, page)
                {
                    crate::viewer::paint_fields_first(&mut background, p.obj, &fields);
                }
                if !baya_pdf_annot::isolate_annotation(&mut overlay, page, index).map_err(|e| e.to_string())? {
                    return Err("The annotation has no appearance to move.".into());
                }
                let bytes = |doc| write_incremental(doc, &SaveOptions::default()).map(Arc::new).map_err(|e| e.to_string());
                let preview = StampPreview { page, background: bytes(&background)?, stamp: bytes(&overlay)?, config };
                Ok((preview.render_background(scale)?, preview.render_stamp(scale)?))
            })?
        })
    }

    /// Render a draft corner radius against the rest of this document revision.
    /// The job accepts the viewer's page or device-pixel tile request and never
    /// changes the document, renderer queue, or undo history.
    pub fn rectangle_preview_job(
        &self,
        request: RenderRequest,
        index: usize,
        radius: f64,
        squircle: bool,
    ) -> Option<impl FnOnce() -> Result<RenderedPage, String> + Send + 'static + use<>> {
        let page = request.page;
        if !request.scale.is_finite()
            || request.scale <= 0.
            || !radius.is_finite()
            || radius < 0.
            || self.config.hide_comments
            || !self.allows_annotation()
            || !self.info.annotations.iter().any(|a| a.page == page && a.index == index && !a.locked && a.is_comment() && a.subtype == "Square")
        {
            return None;
        }
        let cos = self.editor.as_ref()?.cos.clone();
        let display = (!Arc::ptr_eq(&self.display, &self.bytes)).then(|| self.display.clone());
        let config = crate::live_scripts::screen_config(self);
        let covered = self.covered_fields().remove(&page);
        let tiled = self.tiled_notes(Some(page));
        Some(move || {
            guard(|| {
                let annotation = annotation_object(&cos, page, index).ok_or("The rectangle is no longer available.")?;
                let dict = annotation.as_dict().ok_or("The rectangle is unavailable.")?;
                if !visible(&cos, dict) {
                    return Err("The rectangle is hidden.".into());
                }
                let mut draft = match display {
                    Some(display) => cos.open_with_same_credentials(display).map_err(|e| e.to_string())?,
                    None => cos,
                };
                // Update the annotation in place before reordering covered form fields.
                // Keeping the annotation in its original layer preserves overlaps.
                crate::comments::rectangle::set(&mut draft, page, index, radius, squircle, &baya_pdf_annot::Meta::default())
                    .map_err(|e| e.to_string())?;
                for reference in tiled {
                    crate::note_icons::appearance(&mut draft, reference).map_err(|e| e.to_string())?;
                }
                if let Some(fields) = covered
                    && let Some(p) = baya_pdf_model::page_at(&draft, page)
                {
                    crate::viewer::paint_fields_first(&mut draft, p.obj, &fields);
                }
                let bytes = write_incremental(&draft, &SaveOptions::default()).map(Arc::new).map_err(|e| e.to_string())?;
                let rendered = PageRenderer::new(bytes, config).render(request);
                if let Some(error) = &rendered.error {
                    return Err(error.clone());
                }
                Ok(rendered)
            })?
        })
    }

    /// A sidebar selection can outline a locked mark, but never a hidden one or a reply.
    pub fn annotation_visible_on_page(&self, page: usize, index: usize) -> bool {
        if self.config.hide_comments {
            return false;
        }
        let Some(editor) = &self.editor else { return false };
        let cos = &editor.cos;
        annotation_object(cos, page, index).is_some_and(|obj| obj.as_dict().is_some_and(|dict| visible(cos, dict) && !dict.contains(b"IRT")))
    }

    /// Minimum width and height for the resize handles, in the original annotation's user axes.
    /// Ink keeps the margins around its real strokes. A square needs space for both its
    /// inset and border. Locked and hidden comments have no handles.
    pub fn annotation_resize_minimum(&self, page: usize, index: usize) -> Option<[f64; 2]> {
        if self.config.hide_comments {
            return None;
        }
        let cos = &self.editor.as_ref()?.cos;
        let annotation = annotation_object(cos, page, index)?;
        let dict = annotation.as_dict()?;
        const LOCKED: i64 = 1 << 7;
        if !visible(cos, dict) || annotation_flags(cos, dict) & LOCKED != 0 || dict.contains(b"IRT") {
            return None;
        }
        match dict.name(b"Subtype")? {
            b"Text" => Some([1., 1.]),
            b"Square" => {
                let width = stroke_width(cos, dict);
                let [l, t, r, b] = four_numbers(cos, dict.get(b"RD")).filter(|inset| inset.iter().all(|v| *v >= 0.)).unwrap_or([0.; 4]);
                Some([l + r + width + 1., t + b + width + 1.])
            }
            b"Ink" => ink_resize_minimum(cos, dict),
            _ => None,
        }
    }

    /// Drawing coordinates for a constant-width resize preview. Use the isolated
    /// image for complex imported appearances and for very large paths.
    pub fn resize_strokes(&self, page: usize, index: usize) -> Option<Vec<Vec<[f64; 2]>>> {
        let cos = &self.editor.as_ref()?.cos;
        let object = annotation_object(cos, page, index)?;
        let dict = object.as_dict()?;
        if dict.name(b"Subtype") != Some(b"Ink") || dict.contains(b"BE") || annotation_flags(cos, dict) & 16 != 0 {
            return None;
        }
        let strokes = cos.resolve(dict.get(b"InkList")?);
        let mut budget = 20_000usize;
        let mut paths = vec![];
        for stroke in strokes.as_array()? {
            let stroke = cos.resolve(stroke);
            let points = stroke.as_array()?.as_chunks::<2>().0;
            budget = budget.checked_sub(points.len() + 1)?;
            if points.len() < 2 {
                return None;
            }
            let path = points.iter().map(|[x, y]| Some([number(cos, Some(x))?, number(cos, Some(y))?])).collect::<Option<Vec<_>>>()?;
            paths.push(path);
        }
        (!paths.is_empty()).then_some(paths)
    }

    /// Geometry hit testing for a note, an ink annotation, or a square. The point and slop are
    /// in PDF user space, after broad-phase rejection using the annotation's shown rectangle.
    pub fn annotation_drag_hit(&self, page: usize, index: usize, point: [f64; 2], tolerance: f64) -> bool {
        if self.config.hide_comments || !tolerance.is_finite() || !point.iter().all(|n| n.is_finite()) {
            return false;
        }
        let Some(owner) = &self.editor else { return false };
        let cos = &owner.cos;
        let Some(annotation) = annotation_object(cos, page, index) else { return false };
        let Some(dict) = annotation.as_dict().filter(|dict| visible(cos, dict)) else { return false };
        let rotation = self.info.pages.get(page).map_or(0, |page| page.rotation);
        let point = unrotate_point(cos, dict, point, rotation);
        let tolerance = tolerance.max(0.);
        match dict.name(b"Subtype") {
            Some(b"Text") => true,
            Some(b"Square") => rectangle_hit(cos, dict, point, tolerance),
            Some(b"Ink") => ink_hit(cos, dict, (point[0], point[1]), tolerance),
            _ => false,
        }
    }
}

fn ink_resize_minimum(cos: &CosDocument, dict: &Dict) -> Option<[f64; 2]> {
    let [x0, y0, x1, y1] = four_numbers(cos, dict.get(b"Rect"))?;
    let strokes = cos.resolve(dict.get(b"InkList")?);
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    // Like the engine's resize, bound the work even when multiple entries share a stroke.
    let mut budget = 1_000_000usize;
    let strokes = strokes.as_array()?;
    if strokes.len() > budget {
        return None;
    }
    for stroke in strokes {
        let stroke = cos.resolve(stroke);
        let coords = stroke.as_array()?.as_chunks::<2>().0;
        budget = budget.checked_sub(coords.len())?;
        for [x, y] in coords {
            for (axis, point) in [number(cos, Some(x))?, number(cos, Some(y))?].into_iter().enumerate() {
                min[axis] = min[axis].min(point);
                max[axis] = max[axis].max(point);
            }
        }
    }
    let width = (min[0] - x0.min(x1)).max(0.) + (x0.max(x1) - max[0]).max(0.) + 1.;
    let height = (min[1] - y0.min(y1)).max(0.) + (y0.max(y1) - max[1]).max(0.) + 1.;
    (width.is_finite() && height.is_finite()).then_some([width, height])
}

fn annotation_object(cos: &CosDocument, page: usize, index: usize) -> Option<Arc<Object>> {
    let pages = baya_pdf_annot::page_refs(cos).ok()?;
    let page = cos.get(*pages.get(page)?);
    let annots = cos.resolve(page.as_dict()?.get(b"Annots")?);
    Some(cos.resolve(annots.as_array()?.get(index)?))
}

fn annotation_flags(cos: &CosDocument, dict: &Dict) -> i64 {
    dict.get(b"F").and_then(|value| cos.resolve(value).as_int()).unwrap_or_default()
}

fn visible(cos: &CosDocument, dict: &Dict) -> bool {
    const HIDDEN: i64 = 1 << 1;
    const NO_VIEW: i64 = 1 << 5;
    annotation_flags(cos, dict) & (HIDDEN | NO_VIEW) == 0
}

fn unrotate_point(cos: &CosDocument, dict: &Dict, point: [f64; 2], rotation: u16) -> [f64; 2] {
    const NO_ROTATE: i64 = 1 << 4;
    if rotation == 0 || annotation_flags(cos, dict) & NO_ROTATE == 0 {
        return point;
    }
    let Some([x0, y0, x1, y1]) = four_numbers(cos, dict.get(b"Rect")) else { return point };
    // Invert the appearance's counterclockwise turn about the upper-left corner.
    let (x, y) = (x0.min(x1), y0.max(y1));
    let (dx, dy) = (point[0] - x, point[1] - y);
    match rotation {
        90 => [x + dy, y - dx],
        180 => [x - dx, y - dy],
        270 => [x - dy, y + dx],
        _ => point,
    }
}

fn number(cos: &CosDocument, value: Option<&Object>) -> Option<f64> {
    let value = value?;
    let number = match value {
        Object::Ref(_) => cos.resolve(value).as_f64(),
        value => value.as_f64(),
    };
    number.filter(|number| number.is_finite())
}

fn four_numbers(cos: &CosDocument, value: Option<&Object>) -> Option<[f64; 4]> {
    let value = cos.resolve(value?);
    let [x, y, r, b, ..] = value.as_array()?.as_slice() else { return None };
    Some([number(cos, Some(x))?, number(cos, Some(y))?, number(cos, Some(r))?, number(cos, Some(b))?])
}

fn stroke_width(cos: &CosDocument, dict: &Dict) -> f64 {
    let style = dict.get(b"BS").map(|style| cos.resolve(style));
    let border = dict.get(b"Border").map(|border| cos.resolve(border));
    let width = if let Some(style) = style.as_deref().and_then(Object::as_dict) {
        number(cos, style.get(b"W"))
    } else {
        number(cos, border.as_deref().and_then(Object::as_array).and_then(|border| border.get(2)))
    };
    width.filter(|width| *width >= 0.).unwrap_or(1.)
}

pub(crate) fn annotation_bounds(cos: &CosDocument, dict: &Dict) -> Option<[f64; 4]> {
    let [p, q, r, s] = four_numbers(cos, dict.get(b"Rect"))?;
    Some([p.min(r), q.min(s), p.max(r), q.max(s)])
}

fn rectangle_outer_bounds(cos: &CosDocument, dict: &Dict) -> Option<[f64; 4]> {
    let rect = annotation_bounds(cos, dict)?;
    let [mut left, mut bottom, mut right, mut top] = match crate::comments::rectangle::orientation(cos, dict) {
        Some(orientation) if orientation[0] != 0. => crate::comments::rectangle::local_rect(rect, orientation),
        _ => rect,
    };
    if let Some([l, t, r, b]) = four_numbers(cos, dict.get(b"RD"))
        && [l, t, r, b].iter().all(|n| *n >= 0.)
        && right - left - l - r >= 1.
        && top - bottom - t - b >= 1.
    {
        left += l;
        top -= t;
        right -= r;
        bottom += b;
    }

    Some([left, bottom, right, top])
}

pub(crate) fn rectangle_path_bounds(cos: &CosDocument, dict: &Dict) -> Option<[f64; 4]> {
    let [left, bottom, right, top] = rectangle_outer_bounds(cos, dict)?;
    let half = stroke_width(cos, dict) / 2.;
    let bounds = [left + half, bottom + half, right - half, top - half];
    (bounds[2] > bounds[0] && bounds[3] > bounds[1]).then_some(bounds)
}

fn rectangle_hit(cos: &CosDocument, dict: &Dict, [x, y]: [f64; 2], tolerance: f64) -> bool {
    let Some([left, bottom, right, top]) = rectangle_outer_bounds(cos, dict) else { return false };
    let [x, y] = if let Some([angle, _]) = crate::comments::rectangle::orientation(cos, dict)
        && let Some([l, b, r, t]) = annotation_bounds(cos, dict)
    {
        let (cx, cy) = (l.midpoint(r), b.midpoint(t));
        let (dx, dy) = (x - cx, y - cy);
        let (s, c) = angle.to_radians().sin_cos();
        [cx + dx * c - dy * s, cy + dx * s + dy * c]
    } else {
        [x, y]
    };
    let line_opacity = number(cos, dict.get(b"CA")).unwrap_or(1.);
    let fill_opacity = number(cos, dict.get(b"ca")).unwrap_or(line_opacity);
    let fill =
        dict.get(b"IC").is_some_and(|value| cos.resolve(value).as_array().is_some_and(|color| matches!(color.len(), 1 | 3 | 4))) && fill_opacity > 0.;
    let width = stroke_width(cos, dict);
    let border = width > 0. && line_opacity > 0. && !dict.get(b"C").is_some_and(|value| cos.resolve(value).as_array().is_some_and(Vec::is_empty));
    let (radius, squircle) = crate::comments::rectangle::spec(cos, dict);
    if radius > 0.
        && let Some(bounds) = rectangle_path_bounds(cos, dict)
    {
        let radius = crate::comments::rectangle::clamp_radius(radius, bounds);
        let margin = tolerance + if border { width / 2. } else { 0. };
        return (fill || border) && rounded_hit([x, y], bounds, radius, squircle, margin, fill);
    }
    let outside = |inset: f64| (left + inset - x).max(x - right + inset).max(0.).hypot((bottom + inset - y).max(y - top + inset).max(0.));
    let edge = (x - left).min(right - x).min(y - bottom).min(top - y);
    (fill && outside(width / 2.) <= tolerance) || (border && outside(0.) <= tolerance && edge <= width + tolerance)
}

fn rounded_hit([x, y]: [f64; 2], [left, bottom, right, top]: [f64; 4], radius: f64, squircle: bool, margin: f64, fill: bool) -> bool {
    // Reflect into one corner. The central bands have straight edges.
    let dx = (x - left).min(right - x);
    let dy = (y - bottom).min(top - y);
    if dx < -margin || dy < -margin {
        return false;
    }
    if dx >= radius || dy >= radius {
        return fill || dx.min(dy) <= margin;
    }

    let limit = (right - left).min(top - bottom) * 0.5;
    if fill && dx >= 0. && dy >= 0. {
        let power = crate::comments::rectangle::corner_power(squircle, radius, limit);
        if (1. - dx / radius).powf(power) + (1. - dy / radius).powf(power) <= 1. {
            return true;
        }
    }
    let map = |[x, y]: [f64; 2]| (x * radius, y * radius);
    let mut start = (radius, 0.);
    crate::rectangle_corner_profile(squircle, radius, limit).iter().any(|&segment| {
        let [cp1, cp2, end] = segment.map(map);
        let points = [start, cp1, cp2, end];
        start = end;
        cubic_hit((dx, dy), margin, points, 10)
    })
}

type Point = (f64, f64);

fn segment_distance(point: Point, from: Point, to: Point) -> f64 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy);
    if length == 0. {
        return (point.0 - from.0).hypot(point.1 - from.1);
    }
    let (ux, uy) = (dx / length, dy / length);
    let along = ((point.0 - from.0) * ux + (point.1 - from.1) * uy).clamp(0., length);
    (point.0 - from.0 - ux * along).hypot(point.1 - from.1 - uy * along)
}

fn cubic_hit(point: Point, radius: f64, [a, b, c, d]: [Point; 4], depth: u8) -> bool {
    let (x, y) = point;
    if x < a.0.min(b.0).min(c.0).min(d.0) - radius
        || x > a.0.max(b.0).max(c.0).max(d.0) + radius
        || y < a.1.min(b.1).min(c.1).min(d.1) - radius
        || y > a.1.max(b.1).max(c.1).max(d.1) + radius
    {
        return false;
    }
    let flatness = segment_distance(b, a, d).max(segment_distance(c, a, d));
    let distance = segment_distance(point, a, d);
    if distance + flatness <= radius {
        return true;
    }
    if distance > radius + flatness || depth == 0 || flatness <= 0.01 {
        return distance <= radius;
    }
    let half = |(x, y): Point, (u, v): Point| (x / 2. + u / 2., y / 2. + v / 2.);
    let (ab, bc, cd) = (half(a, b), half(b, c), half(c, d));
    let (left, right) = (half(ab, bc), half(bc, cd));
    let mid = half(left, right);
    cubic_hit(point, radius, [a, ab, left, mid], depth - 1) || cubic_hit(point, radius, [mid, right, cd, d], depth - 1)
}

fn ink_hit(cos: &CosDocument, dict: &Dict, point: Point, tolerance: f64) -> bool {
    if number(cos, dict.get(b"CA")).is_some_and(|opacity| opacity <= 0.)
        || dict.get(b"C").is_some_and(|value| cos.resolve(value).as_array().is_some_and(Vec::is_empty))
    {
        return false;
    }
    let Some(strokes) = dict.get(b"InkList").map(|value| cos.resolve(value)) else { return false };
    let Some(strokes) = strokes.as_array() else { return false };
    let radius = stroke_width(cos, dict) / 2. + tolerance;
    const MAX_POINTS: usize = 1_000_000;
    let mut budget = MAX_POINTS;
    for stroke in strokes.iter().take(MAX_POINTS) {
        let stroke = cos.resolve(stroke);
        let Some(coords) = stroke.as_array() else { continue };
        let coords = coords.as_chunks::<2>().0;
        let Some(remaining) = budget.checked_sub(coords.len()) else { break };
        budget = remaining;
        let points: Option<Vec<_>> = coords.iter().map(|[x, y]| Some((number(cos, Some(x))?, number(cos, Some(y))?))).collect();
        let Some(points) = points else { continue };
        if match points.as_slice() {
            [] => false,
            &[p] => segment_distance(point, p, (p.0 + 0.01, p.1)) <= radius,
            &[a, b] => segment_distance(point, a, b) <= radius,
            pts => pts
                .iter()
                .zip(baya_pdf_annot::appearance::smooth_segments(pts))
                .any(|(&from, [a, b, to])| cubic_hit(point, radius, [from, a, b, to], 8)),
        } {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod drag_tests {
    use super::*;
    use crate::{Edit, NewAnnotation, NoteIcon, Session, Shape, Style};

    fn add(session: &mut Session, id: crate::DocId, shape: Shape, width: f64, fill: Option<[f64; 3]>) {
        let style = Style { color: [1., 0., 0.], width, fill, ..Style::default_for(&shape) };
        session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, shape, style, author: "Test".into(), contents: String::new() })).unwrap();
    }

    #[test]
    fn annotation_drag_hit_uses_rectangle_edges_fill_and_the_smoothed_ink_path() {
        let mut session = Session::new();
        let bytes = session.create_blank(200., 300., 1).unwrap();
        let id = session.open("drag.pdf", None, bytes, None).unwrap();
        add(&mut session, id, Shape::Rectangle { rect: [20., 30., 90., 80.] }, 4., None);
        add(&mut session, id, Shape::Rectangle { rect: [100., 30., 170., 80.] }, 0., Some([0., 1., 0.]));
        add(&mut session, id, Shape::Ink { strokes: vec![vec![[20., 120.], [50., 120.], [50., 150.]]] }, 2., None);
        let doc = session.get(id).unwrap();
        assert!(doc.annotation_drag_hit(0, 0, [23., 54.], 0.));
        assert!(!doc.annotation_drag_hit(0, 0, [26., 54.], 1.));
        assert!(doc.annotation_drag_hit(0, 0, [26., 54.], 2.));
        assert!(!doc.annotation_drag_hit(0, 0, [55., 54.], 0.));
        assert!(doc.annotation_drag_hit(0, 1, [135., 54.], 0.));
        // The midpoint of the first cubic is (35, 118.125), below the straight chord.
        assert!(doc.annotation_drag_hit(0, 2, [35., 118.125], 0.));
        assert!(!doc.annotation_drag_hit(0, 2, [35., 116.125], 0.));
        assert!(doc.annotation_drag_hit(0, 2, [35., 116.125], 1.5));
        assert!(!doc.annotation_drag_hit(0, 2, [24., 145.], 2.));
    }

    #[test]
    fn annotation_drag_hit_ignores_hidden_and_no_view_notes() {
        let bytes = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Annots [4 0 R 5 0 R 6 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Text /F 2 /Rect [20 40 40 60] >> endobj
5 0 obj << /Type /Annot /Subtype /Text /F 32 /Rect [45 40 65 60] >> endobj
6 0 obj << /Type /Annot /Subtype /Text /F 16 /Rect [70 40 90 60] >> endobj
trailer << /Root 1 0 R >>
%%EOF";
        let mut session = Session::new();
        let id = session.open("visibility.pdf", None, Arc::new(bytes.to_vec()), None).unwrap();
        let doc = session.get(id).unwrap();
        assert!(!doc.annotation_visible_on_page(0, 0));
        assert!(!doc.annotation_visible_on_page(0, 1));
        assert!(doc.annotation_visible_on_page(0, 2));
        assert!(!doc.annotation_drag_hit(0, 0, [30., 50.], 0.));
        assert!(!doc.annotation_drag_hit(0, 1, [55., 50.], 0.));
        assert!(doc.annotation_drag_hit(0, 2, [80., 50.], 0.));
    }

    #[test]
    fn rectangle_preview_job_preserves_tile_paint_order_and_document_state() {
        let mut session = Session::new();
        let bytes = session.create_blank(200., 300., 1).unwrap();
        let id = session.open("preview.pdf", None, bytes, None).unwrap();
        add(&mut session, id, Shape::Rectangle { rect: [20., 40., 90., 105.] }, 2., Some([0., 1., 0.]));
        add(&mut session, id, Shape::Rectangle { rect: [50., 60., 75., 90.] }, 0., Some([0., 0., 1.]));
        let mut saved = Session::new();
        let id = saved.open("tile.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let doc = saved.get(id).unwrap();
        let target = doc.info.annotations.iter().find(|a| a.rect[0] < 30.).unwrap();
        let index = target.index;
        let rect = target.rect;
        let generation = doc.edit_generation();
        let bytes = doc.bytes.clone();
        let display = doc.display.clone();
        let tile = crate::render::Tile { x: 20, y: 348, w: 260, h: 184 };
        let request = RenderRequest { page: 0, scale: 2., tile: Some(tile), ..Default::default() };
        let original = PageRenderer::new(display.clone(), crate::live_scripts::screen_config(doc)).render(request);
        let preview = doc.rectangle_preview_job(request, index, 25., true).unwrap()().unwrap();
        assert!(original.error.is_none());
        assert_eq!(preview.request, request);
        assert_eq!((preview.width, preview.height), (tile.w, tile.h));
        let pixel = |page: &RenderedPage, x: usize, y: usize| {
            page.rgba.as_chunks::<4>().0[(600 - 2 * y - tile.y as usize) * page.width as usize + (2 * x - tile.x as usize)]
        };
        assert_eq!(pixel(&original, 22, 42), [255, 0, 0, 255], "the original corner shows the stroke");
        assert_eq!(pixel(&preview, 22, 42), [255; 4], "the draft rounds away the original corner");
        assert_eq!(pixel(&preview, 37, 77), [0, 255, 0, 255], "the visible fill is unchanged");
        assert_eq!(pixel(&preview, 65, 75), [0, 0, 255, 255], "the original foreground annotation still covers the target");
        assert!(Arc::ptr_eq(&doc.bytes, &bytes) && Arc::ptr_eq(&doc.display, &display));
        assert_eq!(doc.edit_generation(), generation);
        assert_eq!(doc.rectangle_radius(0, index), Some(0.));
        assert_eq!(doc.info.annotations.iter().find(|a| a.index == index).unwrap().rect, rect);
        assert!(!doc.dirty);
        assert_eq!(doc.can_undo(), None);
        assert_eq!(doc.can_redo(), None);
    }

    #[test]
    fn annotation_drag_job_splits_sticky_note_from_page_without_editing_document() {
        let mut session = Session::new();
        let bytes = session.create_blank(200., 300., 1).unwrap();
        let id = session.open("preview.pdf", None, bytes, None).unwrap();
        add(&mut session, id, Shape::Note { at: [20., 80.], icon: NoteIcon::Note }, 1., None);
        add(&mut session, id, Shape::Rectangle { rect: [100., 40., 150., 80.] }, 0., Some([1., 0., 0.]));
        let doc = session.get(id).unwrap();
        let generation = doc.edit_generation();
        let undo = doc.can_undo();
        let note = doc.info.annotations.iter().find(|a| a.subtype == "Text").unwrap();
        let (background, overlay) = doc.annotation_drag_job(0, note.index, 1.).unwrap()().unwrap();
        assert_eq!((background.width, background.height), (overlay.width, overlay.height));
        let pixel = |page: &RenderedPage, x, y| page.rgba.as_chunks::<4>().0[y * page.width as usize + x];
        assert_eq!(pixel(&background, 26, 226), [255; 4]);
        assert_eq!(pixel(&overlay, 26, 226)[3], 0, "the note interior is transparent");
        assert!(pixel(&overlay, 22, 226)[3] > 0, "the left outline is visible");
        assert_eq!(pixel(&background, 120, 244), [255, 0, 0, 255]);
        assert_eq!(pixel(&overlay, 120, 244), [0; 4]);
        assert_eq!(doc.edit_generation(), generation);
        assert_eq!(doc.can_undo(), undo);
        assert!(doc.dirty);
    }
}
