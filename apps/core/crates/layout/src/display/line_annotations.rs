use super::*;
use document::props::{Shading, ShadingPattern};

pub(super) fn comments(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let line = row.line;
    let path = row.pass.path;
    let ranges = row.pass.comments;
    let first = ranges.partition_point(|range| (&range.end.path, range.end.off) <= (path, line.start));
    for range in ranges[first..].iter().take_while(|range| (&range.start.path, range.start.off) < (path, line.stop)) {
        let start = if &range.start.path == path { range.start.off.max(line.start) } else { line.start };
        let end = if &range.end.path == path { range.end.off.min(line.stop) } else { line.stop };
        if start >= end {
            continue;
        }
        for (left, right) in row.layout().x_spans(row.number, start, end) {
            if right > left {
                let rect = row.rect((row.x() + left, row.x() + right));
                if let Some(color) = row.pass.opts.comment_selector_color {
                    comment_selector(rect, color, row.pass.alpha, out);
                } else {
                    out.push(Draw::Fill { rect, color: Rgb(239, 227, 247), alpha: row.pass.alpha, text_bg: false });
                }
            }
        }
    }
}

fn comment_selector(rect: Rect, color: Rgb, alpha: f32, out: &mut Vec<Draw>) {
    const SIDE_PADDING: f32 = 2.0;
    const ACCENT_HEIGHT: f32 = 1.4;
    let bounds = Rect::new(rect.x - SIDE_PADDING, rect.y, rect.w + 2.0 * SIDE_PADDING, rect.h);
    let (x0, x1, y0, y1) = (bounds.x, bounds.right(), bounds.y, bounds.bottom());
    let r = 3.0_f32.min(bounds.w * 0.5).min(bounds.h * 0.5);
    // Long control handles keep the corners tangent to the straight sides
    // and give the shape a squarer profile than a circular radius.
    let d = r * 0.2;
    let outline = vec![
        PathSeg::Move(x0 + r, y0),
        PathSeg::Line(x1 - r, y0),
        PathSeg::Cubic(x1 - d, y0, x1, y0 + d, x1, y0 + r),
        PathSeg::Line(x1, y1 - r),
        PathSeg::Cubic(x1, y1 - d, x1 - d, y1, x1 - r, y1),
        PathSeg::Line(x0 + r, y1),
        PathSeg::Cubic(x0 + d, y1, x0, y1 - d, x0, y1 - r),
        PathSeg::Line(x0, y0 + r),
        PathSeg::Cubic(x0, y0 + d, x0 + d, y0, x0 + r, y0),
        PathSeg::Close,
    ];
    let path = |segs, color, opacity| Draw::Path {
        segs,
        fill: Some(Paint::Solid(color, opacity * alpha)),
        stroke: None,
        stroke_width: 0.0,
        cap: Default::default(),
        dash: Vec::new(),
    };
    out.push(path(outline.clone(), color, 0.2));
    let height = ACCENT_HEIGHT.min(bounds.h);
    out.push(Draw::Clip { rect: Rect::new(x0, y1 - height, bounds.w, height), items: vec![path(outline, color, 1.0)] });
}

/// Return the display key for a merge field's unchanged column name.
pub fn autofill_field_key(name: &str) -> u64 {
    crate::cache::hash_of(&name)
}

pub(super) fn autofill_fields(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    if !row.pass.opts.autofill_fields {
        return;
    }
    let Some(para) = row.paragraph else { return };
    let clusters = row.slots();
    let layout = row.layout();
    let first = layout.shown.partition_point(|(slot, _, _)| *slot < clusters.start);
    for (slot, _, _) in layout.shown[first..].iter().take_while(|(slot, _, _)| *slot < clusters.end) {
        let Some(document::InlineObject::Field { instr, .. }) = para.object_at(layout.clusters[*slot].start) else { continue };
        if !crate::fields::is_autofill_field(instr) {
            continue;
        }
        let (left, right) = row.edges(*slot);
        if right > left {
            let active = row
                .pass
                .opts
                .active_autofill_field
                .is_some_and(|key| crate::fields::autofill_field_name(instr).is_some_and(|name| autofill_field_key(&name) == key));
            let rect = row.rect((left, right));
            let (x0, x1, y0, y1) = (rect.x, rect.right(), rect.y, rect.bottom());
            let r = 2.5_f32.min(rect.w * 0.5).min(rect.h * 0.5);
            let mid = r * 0.552;
            let segs = vec![
                PathSeg::Move(x0 + r, y0),
                PathSeg::Line(x1 - r, y0),
                PathSeg::Cubic(x1 - r + mid, y0, x1, y0 + r - mid, x1, y0 + r),
                PathSeg::Line(x1, y1 - r),
                PathSeg::Cubic(x1, y1 - r + mid, x1 - r + mid, y1, x1 - r, y1),
                PathSeg::Line(x0 + r, y1),
                PathSeg::Cubic(x0 + r - mid, y1, x0, y1 - r + mid, x0, y1 - r),
                PathSeg::Line(x0, y0 + r),
                PathSeg::Cubic(x0, y0 + r - mid, x0 + r - mid, y0, x0 + r, y0),
                PathSeg::Close,
            ];
            let authored_surface =
                row.style(&layout.clusters[*slot]).is_some_and(|style| Fill::choose(style.rc.as_ref()).is_some() || style.rc.border.is_some());
            let alpha = row.pass.alpha;
            let fill = if active { Rgb(218, 232, 251) } else { Rgb(234, 240, 248) };
            out.push(Draw::Path {
                segs,
                fill: (!authored_surface).then_some(Paint::Solid(fill, alpha)),
                stroke: if active {
                    Some(Rgb(144, 174, 221))
                } else if authored_surface {
                    Some(Rgb(194, 209, 230))
                } else {
                    None
                },
                stroke_width: 0.65,
                cap: Default::default(),
                dash: Vec::new(),
            });
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Fill {
    Flat(Rgb),
    Pattern(Shading),
}

impl Fill {
    fn choose(rc: &ResolvedChar) -> Option<Self> {
        if let Some(color) = rc.highlight {
            return Some(Self::Flat(color));
        }
        match rc.shading_mask {
            Some(mask) if !matches!(mask.pattern, ShadingPattern::None | ShadingPattern::Clear | ShadingPattern::Solid) => Some(Self::Pattern(mask)),
            _ => rc.shading.map(Self::Flat),
        }
    }
}

struct Run<A> {
    style: A,
    left: f32,
    right: f32,
}

fn fill_row(row: &Row<'_, '_, '_, '_>, run: Run<Fill>, out: &mut Vec<Draw>) {
    let rect = row.rect((run.left, run.right));
    let alpha = row.pass.alpha;
    out.push(match run.style {
        Fill::Flat(color) => Draw::Fill { rect, color, alpha, text_bg: true },
        Fill::Pattern(shading) => Draw::TextShade { rect, shading, alpha },
    });
}

fn merge_fill_runs(row: &Row<'_, '_, '_, '_>, spans: impl Iterator<Item = Run<Fill>>, out: &mut Vec<Draw>) {
    let mut group: Option<Run<Fill>> = None;
    for part in spans {
        match group.as_mut() {
            Some(running) if running.style == part.style && part.left <= running.right + 0.01 => {
                running.right = running.right.max(part.right);
            }
            _ => {
                if let Some(previous) = group.replace(part) {
                    fill_row(row, previous, out);
                }
            }
        }
    }
    if let Some(last) = group {
        fill_row(row, last, out);
    }
}

pub(super) fn backgrounds(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let painted = || {
        row.slots().filter_map(|index| {
            let cluster = &row.layout().clusters[index];
            if cluster.kind == ClKind::Marker {
                return None;
            }
            let style = row.style(cluster)?;
            Some((row.line.cl_left(index)?, row.line.cl_right(index)?, style.rc.as_ref()))
        })
    };
    let fills = || {
        painted().filter_map(|(left, right, rc)| {
            if right <= left || !left.is_finite() || !right.is_finite() {
                return None;
            }
            Some(Run { style: Fill::choose(rc)?, left: row.x() + left, right: row.x() + right })
        })
    };
    if row.line.vis.is_empty() && row.line.xs.is_sorted_by(|a, b| a <= b) {
        merge_fill_runs(row, fills(), out);
    } else {
        let mut spans: Vec<_> = fills().collect();
        if !spans.is_sorted_by(|a, b| a.left <= b.left) {
            spans.sort_by(|a, b| a.left.total_cmp(&b.left));
        }
        merge_fill_runs(row, spans.into_iter(), out);
    }
    let mut current: Option<Run<Border>> = None;
    let emit = |run: Run<Border>, out: &mut Vec<Draw>| {
        char_box(&run.style, run.left, run.right, row.top, row.top + row.line.height, row.pass.alpha, out);
    };
    for (left, right, rc) in painted() {
        let (left, right) = (row.x() + left, row.x() + right);
        match current.as_mut().filter(|run| Some(run.style) == rc.border) {
            Some(run) => {
                run.left = run.left.min(left);
                run.right = run.right.max(right);
            }
            None => {
                if let Some(previous) = current.take() {
                    emit(previous, out);
                }
                current = rc.border.map(|style| Run { style, left, right });
            }
        }
    }
    if let Some(last) = current {
        emit(last, out);
    }
}

pub(super) fn proof(row: &Row<'_, '_, '_, '_>, issue_max_end: &[usize], out: &mut Vec<Draw>) {
    let line = row.line;
    let all = &row.layout().issues;
    if all.is_empty() {
        return;
    }
    let limit = row.layout().caret_limit(row.number).unwrap_or(f32::INFINITY);
    let first = issue_max_end.partition_point(|&end| end <= line.start);
    for &(start, end, grammar) in all[first..].iter().take_while(|&&(start, _, _)| start < line.stop) {
        if end <= line.start {
            continue;
        }
        if !grammar
            && let Some(para) = row.paragraph
            && row.pass.opts.spelling_exceptions.iter().any(|rule| rule.matches(row.pass.story, row.pass.path, &para.text, start..end))
        {
            continue;
        }
        for (left, right) in row.layout().x_spans(row.number, start.max(line.start), end.min(line.stop)) {
            let (left, right) = (left.min(limit), right.min(limit));
            if right - left >= 1. {
                let (color, line_type) = if grammar { (Rgb(43, 87, 192), Stroke::Double) } else { (Rgb(224, 36, 36), Stroke::Wave) };
                out.push(row.rule((row.x() + left, row.x() + right), row.baseline + 2.5, 0.8, color, line_type, None));
            }
        }
    }
}

pub(crate) fn leader_pitch(units: f32, upem: f32, size: f32) -> f32 {
    let pixel_size = (size * 600. / 72.).round();
    let pixel_advance = (pixel_size * units / upem.max(1.)).round();
    (pixel_advance * 72. / 600.).max(1.)
}

fn leader_positions(left: f32, right: f32, pitch: f32) -> impl Iterator<Item = f32> {
    let valid = pitch.is_finite() && pitch > 0. && left.is_finite() && right.is_finite();
    let start = (left / pitch - 0.001).ceil() as i64;
    let stop = if valid { start.saturating_add(2000) } else { start };
    (start..stop).map(move |cell| cell as f32 * pitch).take_while(move |&origin| origin + pitch <= right + 0.001)
}

#[cfg(test)]
pub(crate) fn leader_xs(left: f32, right: f32, pitch: f32) -> Vec<f32> {
    leader_positions(left, right, pitch).collect()
}

pub(super) fn leaders(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let layout = row.layout();
    for &(index, leader) in &row.line.leaders {
        let Some(ch) = leader.char() else { continue };
        let (Some(left), Some(right)) = (row.line.cl_left(index), row.line.cl_right(index)) else { continue };
        let Some(style) = layout.clusters.get(index).and_then(|cluster| row.style(cluster)) else { continue };
        let id = style.face.glyph_for(ch);
        let pitch = leader_pitch(style.face.advance(id) as f32, style.face.upem as f32, style.size);
        let glyphs = leader_positions(row.x() + left, row.x() + right, pitch).map(|x| (id, x, row.baseline)).collect();
        let ink = StandaloneText { face: style.face.clone(), size: style.size, color: row.ink(&style.rc.color, None), simulation: (false, false) };
        out.push(ink.draw(glyphs, String::new(), Vec::new(), row.pass.alpha));
    }
}

pub(super) fn enclosures(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let pl = row.layout();
    let first = pl.enclosures.partition_point(|&(id, _)| id < row.line.c0);
    for (slot, bounds) in pl.enclosures[first..].iter().take_while(|(slot, _)| *slot < row.line.c1) {
        let (Some(x), Some(style)) = (row.line.cl_left(*slot), pl.clusters.get(*slot).and_then(|cluster| row.style(cluster))) else { continue };
        out.push(Draw::Shape {
            rect: Rect::new(row.x() + x + bounds.x, row.baseline - style.shift - bounds.top, bounds.w, bounds.h),
            kind: bounds.kind,
            fill: None,
            stroke: Some(row.ink(&style.rc.color, None)),
            stroke_width: bounds.stroke,
            effects: Default::default(),
            corner: None,
            cap: Default::default(),
            dash: vec![],
        });
    }
}

pub(super) fn formatting(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let flags = row.pass.opts.always.shown(row.pass.opts.marks);
    if !flags.any() {
        return;
    }
    let base = row.baseline;
    let layout = row.layout();
    let default_size = layout.styles.first().map_or(11., |style| style.size);
    let arrow = if row.line.rtl { '←' } else { '→' };
    for slot in row.slots() {
        let cluster = &layout.clusters[slot];
        if !flags.shows_cluster(cluster.kind) {
            continue;
        }
        let size = row.style(cluster).map_or(default_size, |style| style.size);
        let (x, right) = row.edges(slot);
        let (ch, x, baseline) = match cluster.kind {
            ClKind::Space => ('·', (x + right) / 2. - size * 0.12, base - size * 0.08),
            ClKind::Tab => (arrow, x + ((right - x) / 2. - size * 0.3).max(0.), base),
            ClKind::LineBreak => ('↵', x + 1., base),
            k @ (ClKind::PageBreak | ClKind::ColumnBreak) => {
                out.push(row.rule((x + 2., row.x() + row.line.right), base - size * 0.3, 0.5, Rgb(96, 96, 96), Stroke::Dotted, None));
                (if k == ClKind::PageBreak { '⤓' } else { '⇥' }, x + 1., base)
            }
            _ => continue,
        };
        out.push(Draw::Mark { ch, x, baseline, size, color: None, font: None });
    }
    let deleted = row.paragraph.and_then(|p| p.mark.del);
    if !flags.paragraphs() || row.line.end != LineEnd::Para || row.mark_hidden(deleted) {
        return;
    }
    let end = row.x() + row.line.visual_end_x();
    if let Some(kind) = section_break(row) {
        let bounds = if row.line.rtl { (row.x() + row.line.left, end - 2.) } else { (end + 2., row.x() + row.line.right) };
        draw_section_break(row, kind, bounds, default_size, out);
        return;
    }
    let x = if row.line.rtl { end - 1. - default_size * 0.6 } else { end + 1. };
    let font = layout.styles.first().and_then(|style| MarkFont::available(style, '¶'));
    let color = row.paragraph.and_then(|p| super::text::terminal_color(row, p));
    out.push(Draw::Mark { ch: '¶', x, baseline: base, size: default_size, color, font });
}

fn section_break(row: &Row<'_, '_, '_, '_>) -> Option<SectionStart> {
    let [index] = row.pass.path.0.as_slice() else { return None };
    if row.pass.story != StoryRef::Body || row.paragraph?.section.is_none() {
        return None;
    }
    let doc = row.pass.doc;
    let following = doc.body.get(*index as usize + 1..)?;
    let next = following.iter().find_map(|block| block.as_para()?.section.as_deref());
    Some(next.unwrap_or(&doc.last_section).start)
}

pub fn section_break_label(start: SectionStart) -> &'static str {
    match start {
        SectionStart::Continuous => "Section Break (Continuous)",
        SectionStart::NextColumn => "Section Break (Next Column)",
        SectionStart::NextPage => "Section Break (Next Page)",
        SectionStart::OddPage => "Section Break (Odd Page)",
        SectionStart::EvenPage => "Section Break (Even Page)",
    }
}

pub fn mark_text_width(text: &str, size: f32) -> f32 {
    #[cfg(test)]
    crate::test_fonts();
    let face = font_store::word::resolve("Source Sans 3", false, false).face;
    let at_size = size / face.upem.max(1.) as f32;
    text.chars().map(|ch| at_size * face.advance(face.glyph_for(ch)) as f32).sum()
}

fn draw_section_break(row: &Row<'_, '_, '_, '_>, start: SectionStart, (left, right): (f32, f32), size: f32, out: &mut Vec<Draw>) {
    let text = section_break_label(start);
    let font = (size * 0.8).clamp(6., 11.);
    let width = mark_text_width(text, font);
    let space = font * 0.4;
    let (x, baseline) = if right - left > width + 4. * space {
        let center = row.baseline - size * 0.3;
        let x = (right + left - width) * 0.5;
        for span in [(left, x - space), (x + width + space, right)] {
            for y in [center - 1.2, center + 1.2] {
                out.push(row.rule(span, y, 0.5, Rgb(96, 96, 96), Stroke::Dotted, None));
            }
        }
        (x, center + font * 0.33)
    } else {
        (left, row.baseline)
    };
    out.push(Draw::MarkText { x, baseline, size: font, text: text.into() });
}
