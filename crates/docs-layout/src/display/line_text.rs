use super::*;

#[derive(Default)]
struct ProofText {
    glyphs: Vec<(u32, f32, f32)>,
    content: String,
    source: Vec<Range<usize>>,
}

#[derive(Clone, Copy)]
enum Review {
    Ordinary,
    Insertion { color: Rgb, mark: InsertMark },
    Deletion { color: Rgb, mark: DeleteMark },
}

impl Review {
    fn for_run(row: &Row<'_, '_, '_, '_>, ins: Option<u32>, del: Option<u32>) -> Self {
        let opts = row.pass.opts;
        let doc = row.pass.doc;
        if !opts.markup || !opts.revisions.insertions_deletions {
            return Self::Ordinary;
        }
        let m = &opts.revisions;
        let author = |id| row.pass.authors.color(id);
        if let Some(id) = del {
            return if doc.move_name(del).is_some() {
                Self::Deletion { color: m.departure.color.unwrap_or_else(|| author(id)), mark: m.departure.mark }
            } else {
                Self::Deletion { color: m.deletion.color.unwrap_or_else(|| author(id)), mark: m.deletion.mark }
            };
        }
        if let Some(id) = ins {
            return if doc.move_name(ins).is_some() {
                Self::Insertion { color: m.arrival.color.unwrap_or_else(|| author(id)), mark: m.arrival.mark }
            } else {
                Self::Insertion { color: m.addition.color.unwrap_or_else(|| author(id)), mark: m.addition.mark }
            };
        }
        Self::Ordinary
    }

    fn marker(row: &Row<'_, '_, '_, '_>, id: Option<u32>) -> Self {
        match Self::for_run(row, None, id) {
            Self::Deletion { mark: DeleteMark::None, .. } if row.pass.doc.move_name(id).is_some() => Self::Ordinary,
            review => review,
        }
    }

    pub(super) fn color(self) -> Option<Rgb> {
        match self {
            Self::Ordinary => None,
            Self::Insertion { color, .. } | Self::Deletion { color, .. } => Some(color),
        }
    }

    fn bold(self) -> bool {
        matches!(self, Self::Insertion { mark: InsertMark::Bold, .. } | Self::Deletion { mark: DeleteMark::Bold, .. })
    }

    fn italic(self) -> bool {
        matches!(self, Self::Insertion { mark: InsertMark::Italic, .. } | Self::Deletion { mark: DeleteMark::Italic, .. })
    }

    fn strike(self) -> Option<Stroke> {
        match self {
            Self::Deletion { mark: DeleteMark::DoubleStrikethrough, .. } => Some(Stroke::Double),
            Self::Deletion { mark: DeleteMark::Strikethrough, .. } | Self::Insertion { mark: InsertMark::Strikethrough, .. } => Some(Stroke::Solid),
            _ => None,
        }
    }

    fn under(self) -> Option<Underline> {
        match self {
            Self::Insertion { mark: InsertMark::Underline, .. } | Self::Deletion { mark: DeleteMark::Underline, .. } => Some(Underline::Single),
            Self::Insertion { mark: InsertMark::DoubleUnderline, .. } | Self::Deletion { mark: DeleteMark::DoubleUnderline, .. } => {
                Some(Underline::Double)
            }
            _ => None,
        }
    }
}

pub(super) fn terminal_color(row: &Row<'_, '_, '_, '_>, p: &Paragraph) -> Option<Rgb> {
    Review::for_run(row, p.mark.ins, p.mark.del).color()
}

struct Ink {
    color: Rgb,
    review: Review,
    background: Option<Rgb>,
    extracted_only: bool,
    link: Option<String>,
    scale: f32,
}

impl Ink {
    fn plain(color: Rgb) -> Self {
        Self { color, review: Review::Ordinary, background: None, extracted_only: false, link: None, scale: 1. }
    }
}

fn emit_text(row: &Row<'_, '_, '_, '_>, style: &StyleRun, run: ProofText, ink: Ink) -> Draw {
    let Ink { color, review, background, extracted_only, link, scale } = ink;
    Draw::Glyphs {
        face: style.face.clone(),
        size: style.size,
        glyphs: run.glyphs,
        text: run.content,
        ranges: run.source,
        link,
        color,
        alpha: if extracted_only { 0. } else { row.pass.alpha },
        synth_bold: style.synth_bold || review.bold(),
        synth_italic: style.synth_italic || review.italic(),
        text_bg: background,
        x_scale: scale,
    }
}

fn source_part<'a>(p: &'a Paragraph, c: &Cluster) -> &'a str {
    p.text.get(c.start..c.end).unwrap_or_default()
}

fn add_extraction(body: &mut ProofText, s: &str, rc: &ResolvedChar, explicit: bool, symbol: bool) {
    if explicit {
        // Field glyph offsets already refer to the displayed text.
        for c in s.chars() {
            let upper = crate::para::caps_char(rc, c);
            body.content.push(if upper.len_utf8() == c.len_utf8() { upper } else { c });
        }
    } else if symbol {
        use skaf_docs_model::symbol_fonts::symbol_char;
        body.content.extend(s.chars().map(|ch| symbol_char(&rc.font, ch).unwrap_or(ch)));
    } else if rc.caps || rc.small_caps {
        for c in s.chars() {
            crate::para::push_caps(rc, c, &mut body.content);
        }
    } else {
        body.content.push_str(s);
    }
}

fn glyph_points(row: &Row<'_, '_, '_, '_>, style: &StyleRun, range: Range<usize>, replacement: Option<u32>) -> ProofText {
    let pl = row.layout();
    let mut run = ProofText::default();
    let mut field_slot = pl.shown.partition_point(|(id, _, _)| *id < range.start);
    let symbol = skaf_docs_model::symbol_fonts::is_symbol_font(&style.rc.font);
    let mut continued = None;
    for slot in range {
        while pl.shown.get(field_slot).is_some_and(|(id, _, _)| *id < slot) {
            field_slot += 1;
        }
        let cluster = &pl.clusters[slot];
        if !matches!(cluster.kind, ClKind::Text | ClKind::Space) {
            continue;
        }
        let field = pl.shown.get(field_slot).filter(|(id, _, _)| *id == slot);
        let before = run.content.len();
        if let Some((_, value, _)) = field {
            add_extraction(&mut run, value, &style.rc, true, false);
            field_slot += 1;
        } else if let Some(para) = row.paragraph {
            add_extraction(&mut run, source_part(para, cluster), &style.rc, false, symbol);
        }
        let after = run.content.len();
        let glyphs = pl.glyphs.get(cluster.g0 as usize..cluster.g1 as usize).unwrap_or_default();
        if glyphs.is_empty() {
            continued = Some(after);
            continue;
        }
        if let Some(last) = continued.take() {
            append_ligature_tail(&mut run.source, last);
        }
        let left = row.left(slot);
        let baseline = row.baseline - style.shift;
        let points = glyphs.iter().map(|glyph| (replacement.unwrap_or(glyph.gid), left + glyph.offset[0], baseline - glyph.offset[1]));
        run.glyphs.extend(points);
        match field {
            Some((_, _, mapping)) if glyphs.len() > 1 && mapping.len() == glyphs.len() => {
                for part in mapping {
                    let a = before.saturating_add(part.start).min(after);
                    let b = before.saturating_add(part.end).clamp(a, after);
                    run.source.push(a..b);
                }
            }
            Some(_) if glyphs.len() > 1 => {
                let mut offsets = run.content.get(before..after).unwrap_or_default().char_indices().map(|(offset, _)| offset + before);
                let mut left = offsets.next().unwrap_or(before);
                for i in 0..glyphs.len() {
                    let end = if i + 1 == glyphs.len() { after } else { offsets.next().unwrap_or(after) };
                    run.source.push(left..end);
                    if end < after {
                        left = end;
                    }
                }
            }
            _ => run.source.extend(std::iter::repeat_n(before..after, glyphs.len())),
        }
    }
    if let Some(last) = continued {
        append_ligature_tail(&mut run.source, last);
    }
    run
}

// A drawing segment with no new glyph can extend the preceding ligature.
// Apply a chain of such extensions once to avoid revisiting its glyph ranges.
fn append_ligature_tail(ranges: &mut [Range<usize>], past: usize) {
    let Some(first) = ranges.last().map(|r| r.start) else { return };
    for range in ranges.iter_mut().rev().take_while(|r| r.start == first) {
        range.end = past;
    }
}

pub(super) fn glyphs(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let pl = row.layout();
    let slots = row.slots();
    let level = |index: usize| row.line.vis.get(index - row.line.c0).map(|c| c.level);
    let mut start = slots.start;
    while start < slots.end {
        let style_id = pl.clusters[start].style;
        let depth = level(start);
        let mut end = start + 1;
        while end < slots.end && pl.clusters[end].style == style_id && level(end) == depth {
            end += 1;
        }
        if let Some(style) = pl.styles.get(style_id as usize).filter(|style| !row.mark_hidden(style.rc.del)) {
            ink_run(row, style, start..end, out);
        }
        start = end;
    }
}

fn ink_run(row: &Row<'_, '_, '_, '_>, style: &StyleRun, slots: Range<usize>, out: &mut Vec<Draw>) {
    let rc = &style.rc;
    let review = Review::for_run(row, rc.ins, rc.del);
    let link_ink = row.pass.opts.link_color.and_then(|f| rc.link.as_deref().and_then(f));
    let background = rc.highlight.or(rc.shading);
    let plain_move = match review {
        Review::Deletion { mark: DeleteMark::None, .. } => row.pass.doc.move_name(rc.del).is_some(),
        Review::Insertion { mark: InsertMark::None, .. } => row.pass.doc.move_name(rc.ins).is_some(),
        _ => false,
    };
    let color = if plain_move {
        text_color(&rc.color, rc.shading.or(rc.highlight))
    } else {
        review.color().or(link_ink).unwrap_or_else(|| row.ink(&rc.color, rc.shading.or(rc.highlight)))
    };
    if matches!(review, Review::Deletion { mark: DeleteMark::Caret, .. }) {
        if let Some(x) = row.line.cl_left(slots.start) {
            deletion_caret(row, x + row.x(), style.size, color, background, out);
        }
        return;
    }
    let hash = matches!(review, Review::Deletion { mark: DeleteMark::Hash, .. }).then(|| style.face.glyph_for('#'));
    let run = glyph_points(row, style, slots.clone(), hash);
    let upright = row.pass.down && run.content.chars().any(upright_in_vertical);
    let art = if upright || run.glyphs.is_empty() || hash.is_some() || style.face.has_color_glyphs() {
        None
    } else {
        crate::wordart::run_effects(rc, color, matches!(review, Review::Ordinary))
    };
    let art_drawn = art.is_some();
    if let Some(mut effects) = art {
        if style.synth_bold || review.bold() {
            crate::wordart::embolden(&mut effects, color, style.size);
        }
        let outline = crate::wordart::glyph_path(&style.face, style.size, &run.glyphs, style.synth_italic || review.italic());
        out.push(Draw::Art { path: outline, fx: Box::new(effects), color, alpha: row.pass.alpha, text_bg: background });
    }
    if !run.glyphs.is_empty() {
        out.push(emit_text(
            row,
            style,
            run,
            Ink { color, review, background, extracted_only: art_drawn, link: rc.link.clone(), scale: rc.scale / 100. },
        ));
    }
    decorations(row, style, slots, review, color, link_ink.is_some(), out);
}

fn deletion_caret(row: &Row<'_, '_, '_, '_>, x: f32, size: f32, color: Rgb, background: Option<Rgb>, out: &mut Vec<Draw>) {
    let y = row.baseline + 1.;
    let rise = size * 0.3;
    let base = rise * 0.6;
    let width = (size / 18.).max(0.6);
    for [(x0, y0), (x1, y1)] in [[(x - base, y), (x, y - rise)], [(x, y - rise), (x + base, y)]] {
        out.push(Draw::Line { x0, y0, x1, y1, width, color, stroke: Stroke::Solid, alpha: row.pass.alpha, text_bg: background });
    }
}

fn decorations(row: &Row<'_, '_, '_, '_>, style: &StyleRun, mut slots: Range<usize>, review: Review, color: Rgb, linked: bool, out: &mut Vec<Draw>) {
    let rc = &style.rc;
    if slots.end == row.line.c1 && matches!(row.layout().clusters[slots.end - 1].kind, ClKind::Space | ClKind::Marker | ClKind::LineBreak) {
        slots.end -= 1;
    }
    let under = review.under().unwrap_or(if linked { Underline::Single } else { rc.underline });
    let strike = if rc.double_strike { Some(Stroke::Double) } else { review.strike().or(rc.strike.then_some(Stroke::Solid)) };
    let base = row.baseline - style.shift;
    let thickness = (style.size / 18.).max(0.5);
    let bg = rc.highlight.or(rc.shading);
    if under != Underline::None || strike.is_some() {
        for (left, right) in row.line.spans(slots.start, slots.end).into_iter().filter(|&(left, right)| right > left) {
            let interval = (row.x() + left, row.x() + right);
            if under != Underline::None {
                let color = if linked { color } else { rc.underline_color.unwrap_or(color) };
                let y = base + style.size * 0.12;
                if under == Underline::Words {
                    words(row, slots.clone(), interval, |word| out.push(row.rule(word, y, thickness, color, Stroke::Solid, bg)));
                } else {
                    let width = if under == Underline::Thick { 2. * thickness } else { thickness };
                    out.push(row.rule(interval, y, width, color, stroke_of(under), bg));
                }
            }
            if let Some(strike) = strike {
                out.push(row.rule(interval, base - style.size * 0.28, thickness, color, strike, bg));
            }
        }
    }
    if rc.emphasis != skaf_docs_model::props::EmphasisMark::None {
        for index in slots {
            if row.layout().clusters[index].kind == ClKind::Text {
                let (left, right) = row.edges(index);
                out.push(emphasis(rc.emphasis, (left + right) / 2., base, style.size, color));
            }
        }
    }
}

fn words(row: &Row<'_, '_, '_, '_>, slots: Range<usize>, (limit_left, limit_right): (f32, f32), mut emit: impl FnMut((f32, f32))) {
    let mut span: Option<(f32, f32)> = None;
    for index in slots {
        let kind = row.layout().clusters[index].kind;
        if kind == ClKind::Marker {
            continue;
        }
        let (left, right) = row.edges(index);
        if kind != ClKind::Text || left < limit_left - 0.01 || right > limit_right + 0.01 {
            if let Some(word) = span.take() {
                emit(word);
            }
            continue;
        }
        if let Some((first, last)) = span.as_mut().filter(|(first, last)| left <= *last + 0.01 && right >= *first - 0.01) {
            *first = first.min(left);
            *last = last.max(right);
        } else if let Some(word) = span.replace((left, right)) {
            emit(word);
        }
    }
    if let Some(word) = span {
        emit(word);
    }
}

fn emphasis(mark: skaf_docs_model::props::EmphasisMark, x: f32, baseline: f32, size: f32, color: Rgb) -> Draw {
    use skaf_docs_model::props::EmphasisMark::{Circle, Comma, UnderDot};
    let em = if size.is_finite() { size.clamp(1., 1638.) } else { 12. };
    let spot = em * 0.07;
    let y = if mark == UnderDot { baseline + em * 0.32 } else { baseline - em * 1.2 };
    if mark == Comma {
        let point = |dx, dy| (x + spot * dx, y + spot * dy);
        let (ax, ay) = point(-0.4, -1.4);
        let (bx, by) = point(1.2, -0.6);
        let (cx, cy) = point(1., 1.);
        let (dx, dy) = point(-0.2, 1.4);
        let (ex, ey) = point(0.2, 0.4);
        let (fx, fy) = point(-0.6, -0.4);
        return Draw::Path {
            segs: vec![PathSeg::Move(ax, ay), PathSeg::Cubic(bx, by, cx, cy, dx, dy), PathSeg::Cubic(ex, ey, fx, fy, ax, ay), PathSeg::Close],
            fill: Some(Paint::Solid(color, 1.)),
            stroke: None,
            stroke_width: 0.,
            dash: vec![],
            cap: Default::default(),
        };
    }
    let ring = mark == Circle;
    let r = if ring { 1.3 * spot } else { spot };
    Draw::Shape {
        rect: Rect::new(x - r, y - r, r * 2., r * 2.),
        kind: ShapeKind::Ellipse,
        fill: (!ring).then_some(Paint::Solid(color, 1.)),
        stroke: ring.then_some(color),
        stroke_width: em * 0.03,
        dash: vec![],
        cap: Default::default(),
        effects: Default::default(),
        corner: None,
    }
}

pub(super) fn marker(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    if let Some(list) = row.layout().label.as_ref().filter(|_| row.number == row.layout().label_line()) {
        let deleted = row
            .paragraph
            .filter(|p| p.mark.del.is_some() && p.runs.iter().all(|run| run.len == 0 || run.props.del.is_some()))
            .and_then(|p| p.mark.del);
        if !row.mark_hidden(deleted) {
            number(row, list, Review::marker(row, deleted), out);
        }
    }
    if let Some((style_index, glyph, width)) = row.line.hyphen
        && let Some(style) = row.layout().styles.get(style_index as usize)
    {
        let run = ProofText {
            glyphs: vec![(glyph, row.x() + row.line.hyphen_x(width), row.baseline - style.shift)],
            content: "-".to_owned(),
            source: Vec::new(),
        };
        out.push(emit_text(row, style, run, Ink { scale: style.rc.scale / 100., ..Ink::plain(row.ink(&style.rc.color, None)) }));
    }
}

fn number(row: &Row<'_, '_, '_, '_>, label: &crate::para::Label, review: Review, out: &mut Vec<Draw>) {
    let x = row.x() + label.x;
    let first_style = label.runs.first().and_then(|r| row.layout().styles.get(r.style as usize));
    if let (Review::Deletion { mark: DeleteMark::Caret, color }, Some(style)) = (review, first_style) {
        deletion_caret(row, x, style.size, color, None, out);
        return;
    }
    let hash = matches!(review, Review::Deletion { mark: DeleteMark::Hash, .. });
    let media = label
        .picture
        .filter(|_| !hash)
        .and_then(|id| row.pass.doc.numbering.bullets.get(&id))
        .and_then(|bullet| bullet.media.as_ref())
        .filter(|key| row.pass.doc.media.contains_key(*key));
    match media {
        Some(media) => out.push(Draw::Image {
            rect: Rect::new(x, row.baseline - label.ascent, label.width, label.ascent),
            media: media.clone(),
            link: None,
            alpha: row.pass.alpha,
            crop: [0.; 4],
            alt: label.text.clone(),
            fx: Default::default(),
            decorative: false,
        }),
        None => {
            for chunk in &label.runs {
                let Some(style) = row.layout().styles.get(chunk.style as usize) else { continue };
                let hash_glyph = hash.then(|| style.face.glyph_for('#'));
                let baseline = row.baseline - style.shift;
                let glyphs = label
                    .glyphs
                    .get(chunk.glyphs.clone())
                    .unwrap_or_default()
                    .iter()
                    .map(|g| (hash_glyph.unwrap_or(g.gid), x + g.offset[0], baseline - g.offset[1]))
                    .collect();
                let run = ProofText { glyphs, content: chunk.text.clone(), source: vec![] };
                let color = review.color().unwrap_or_else(|| row.ink(&style.rc.color, None));
                out.push(emit_text(row, style, run, Ink { review, ..Ink::plain(color) }));
            }
        }
    }
    if let (Some(style), Some(color)) = (first_style, review.color()) {
        let base = row.baseline - style.shift;
        let stroke =
            review.strike().map(|s| (base - style.size * 0.28, s)).or_else(|| review.under().map(|u| (base + style.size * 0.12, stroke_of(u))));
        if let Some((y, stroke)) = stroke {
            out.push(row.rule((x, x + label.width), y, (style.size / 18.).max(0.5), color, stroke, None));
        }
    }
}

pub(super) fn rubies(row: &Row<'_, '_, '_, '_>, out: &mut Vec<Draw>) {
    let pl = row.layout();
    let first = pl.rubies.partition_point(|ruby| ruby.cluster < row.line.c0);
    for ruby in pl.rubies[first..].iter().take_while(|ruby| ruby.cluster < row.line.c1) {
        let Some(body) = pl.clusters.get(ruby.cluster).and_then(|c| row.style(c)) else { continue };
        if !row.pass.opts.markup && body.rc.del.is_some() {
            continue;
        }
        let x = row.left(ruby.cluster);
        let baseline = row.baseline - body.shift - ruby.raise;
        let mut begin = 0;
        for group in ruby.glyphs.chunk_by(|(a, _), (b, _)| a == b) {
            let source = ruby.ranges.get(begin..begin + group.len()).map(<[_]>::to_vec).unwrap_or_default();
            begin += group.len();
            let Some(style) = pl.styles.get(group[0].0 as usize) else { continue };
            let glyphs = group.iter().map(|(_, g)| (g.gid, x + g.offset[0], baseline - g.offset[1])).collect();
            let run = ProofText { glyphs, content: ruby.text.clone(), source };
            let color = row.ink(&style.rc.color, style.rc.shading.or(style.rc.highlight));
            out.push(emit_text(row, style, run, Ink { background: style.rc.highlight.or(style.rc.shading), ..Ink::plain(color) }));
        }
    }
}
