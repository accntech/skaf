//! Line dimensions depend on the largest run, independent of its alignment.
use super::{Breaker, ClKind, Cluster, LineEnd, LineSpacing, ParaLayout, takes_room};

#[derive(Default)]
struct Extents {
    ascent: f32,
    descent: f32,
    object_ascent: f32,
    object_descent: f32,
    run_height: f32,
    includes_text: bool,
}

pub(super) struct Measure {
    pub(super) height: f32,
    pub(super) baseline: f32,
    pub(super) text_asc: f32,
    pub(super) text_desc: f32,
    pub(super) leading: f32,
}

impl Breaker<'_> {
    fn extents(&self, layout: &ParaLayout, range: (usize, usize)) -> Extents {
        let mut extent = Extents::default();
        let cap = layout.drop_cap.map_or(0, |value| value.0);
        let exact = matches!(self.properties.line_spacing, LineSpacing::Physical { exact: true, .. });
        let mut seen = false;
        for cluster in layout.clusters.get(range.0.max(cap)..range.1).unwrap_or_default() {
            if !takes_room(cluster) || matches!(cluster.kind, ClKind::Space | ClKind::Tab) {
                continue;
            }
            let Some(style) = layout.styles.get(cluster.style as usize) else { continue };
            let (a, d, run) = match cluster.kind {
                ClKind::Object(index) => {
                    let math = layout.maths.iter().any(|(id, _)| *id == index);
                    let checkbox = layout.check_boxes.contains(&index);
                    extent.includes_text |= math || checkbox || layout.text_objects.contains(&index);
                    if checkbox {
                        let (a, d) = style.line_extent();
                        let scale = if style.ascent > 0.0 { cluster.obj_h / style.ascent } else { 1.0 };
                        let up = (a * scale).max(cluster.obj_h);
                        let down = (d * scale).max(cluster.obj_d);
                        (up, down, up + down)
                    } else if cluster.obj_h + cluster.obj_d > 0.0 {
                        if math && !exact {
                            (cluster.obj_h, cluster.obj_d, cluster.obj_h + cluster.obj_d)
                        } else {
                            if !math {
                                extent.object_ascent = extent.object_ascent.max(cluster.obj_h);
                                let depth = if exact { cluster.obj_d.min(cluster.obj_h + cluster.obj_d) } else { cluster.obj_d };
                                extent.object_descent = extent.object_descent.max(depth);
                            }
                            (style.ascent, style.descent, style.ascent + style.descent)
                        }
                    } else {
                        text_extents(cluster, style)
                    }
                }
                _ => {
                    extent.includes_text |= !matches!(cluster.kind, ClKind::LineBreak | ClKind::PageBreak | ClKind::ColumnBreak);
                    text_extents(cluster, style)
                }
            };
            extent.ascent = extent.ascent.max(a);
            extent.descent = extent.descent.max(d);
            extent.run_height = extent.run_height.max(run);
            seen = true;
        }
        if (!seen || (extent.ascent, extent.descent) == (0.0, 0.0))
            && let Some(mark) = layout.styles.get(self.style as usize)
        {
            (extent.ascent, extent.descent) = mark.shifted(mark.ascent, mark.descent);
        }
        extent
    }

    pub(super) fn measure(&self, layout: &ParaLayout, range: (usize, usize)) -> Measure {
        let Extents { mut ascent, descent: font_descent, object_ascent, object_descent, includes_text, run_height } = self.extents(layout, range);
        let spacing = self.properties.line_spacing;
        let multiple = if let LineSpacing::Multiple(m) = spacing { Some(m) } else { None };
        let font = ascent + font_descent;
        let mut text = font;
        let mut descent = font_descent.max(object_descent);
        let (text_asc, text_desc) = (ascent.max(object_ascent), descent);
        let label = if self.label_on(layout, range) { layout.label.as_ref() } else { None };
        let minimum_spacing = matches!(spacing, LineSpacing::Physical { exact: false, .. }) && self.grid.is_none() && label.is_none();
        let pictures_only = !includes_text && object_ascent + object_descent > 0.0 && (multiple.is_some() || minimum_spacing);
        let below = if pictures_only { object_descent } else { descent };
        let needed = if pictures_only {
            object_ascent + object_descent
        } else if object_ascent > ascent || object_descent > font_descent {
            ascent.max(object_ascent) + descent
        } else {
            0.0
        };

        let mut label_dy = 0.0;
        if let Some(label) = label {
            let sizes = || label.runs.iter().filter_map(|run| layout.styles.get(run.style as usize));
            if matches!(spacing, LineSpacing::Physical { exact: true, .. }) {
                (ascent, descent) = sizes().fold((ascent, descent), |(a, d), style| (a.max(style.ascent), d.max(style.descent)));
            } else {
                label_dy = (label.ascent - ascent).max(0.0);
                ascent = ascent.max(label.ascent);
                if pictures_only {
                    let (a, d) = sizes().fold((ascent, font_descent), |(a, d), style| (a.max(style.ascent), d.max(style.descent)));
                    text = a + d;
                    label_dy = 0.0;
                }
            }
        }

        let unscaled = ascent + descent;
        let picture_floor = if object_ascent > ascent { object_ascent + descent } else { 0.0 };
        let (height, centered) = match (spacing, self.grid.as_ref()) {
            (LineSpacing::Physical { length: height, exact: true }, _) => (height, false),
            (LineSpacing::Physical { length: minimum, exact: false }, Some(grid)) => {
                (grid.snap_height(unscaled.max(picture_floor)).max(minimum), true)
            }
            (LineSpacing::Physical { length: minimum, exact: false }, None) => {
                ((if pictures_only { text } else { unscaled }).max(needed).max(minimum), false)
            }
            (LineSpacing::Multiple(factor), Some(grid)) => ((grid.snap_height(unscaled) * factor).max(grid.snap_height(picture_floor)), true),
            (LineSpacing::Multiple(factor), None) => {
                let extra = factor - 1.0;
                let per_run = if !pictures_only && run_height > 0.0 { run_height.min(text) } else { text };
                let per_object = if pictures_only { font } else { per_run };
                ((text + extra * per_run + label_dy).max(needed + extra.max(0.0) * per_object), false)
            }
        };
        let baseline = if centered {
            let top = text_asc.max(ascent);
            self.top + ((height - top - descent) / 2.0).max(0.0) + top
        } else if let Some(factor) = multiple.filter(|_| pictures_only) {
            self.top + (text * factor.min(1.0) - needed).max(0.0) + object_ascent
        } else {
            let natural = baseline_offset(spacing, ascent, height, below);
            self.top + natural.max(object_ascent.min(height - below))
        };
        let leading = (self.top + height - baseline - below).max(0.0);
        Measure { height, baseline, text_asc, text_desc, leading }
    }

    fn label_on(&self, layout: &ParaLayout, (start, end): (usize, usize)) -> bool {
        let page_break = |start, end| {
            let mut found = false;
            for cluster in layout.clusters.get(start..end).unwrap_or_default() {
                match cluster.kind {
                    ClKind::PageBreak => found = true,
                    ClKind::Marker => {}
                    _ => return false,
                }
            }
            found
        };
        match self.lines.as_slice() {
            [] => !page_break(start, end),
            [before] => before.end == LineEnd::PageBreak && page_break(before.c0, before.c1),
            _ => false,
        }
    }
}

fn text_extents(cluster: &Cluster, style: &crate::para::StyleRun) -> (f32, f32, f32) {
    let (a, d) = style.line_extent();
    let a = a.max(cluster.obj_h + style.shift);
    let d = d.max(cluster.obj_d);
    let total = if cluster.run_h > 0.0 { cluster.run_h } else { a + d };
    (a, d, total)
}

pub(super) fn baseline_offset(spacing: LineSpacing, ascent: f32, height: f32, descent: f32) -> f32 {
    if let LineSpacing::Multiple(scale) = spacing { ascent * scale.min(1.0) } else { height - descent }
}
