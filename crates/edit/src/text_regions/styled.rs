use super::super::interp::TextState;
use super::grouping::{across, is_centred, row_rect};
use super::{
    BlockStyle, Dict, Document, EditError, EmbeddedFace, HashMap, LineEdit, MAX_TYPE3_GLYPHS, Matrix, Metrics, Object, Op, PdfString, Pieces,
    RangeStyle, TextBlock, TextLine, Type3Glyph, builtin_thai_choice, coincident_ops, content_streams, fallback_face, japanese_glyph_from,
    needs_type3, no_fallback_font, no_glyph_for, page_dict, reveal_ops, rewritten_contents, row_break, source_encodes, source_family, source_program,
    source_show, source_space, source_width, splice, type3_faces, type3_glyph, write_type3_glyphs,
};

use crate::text::rewrite::{base_font, break_marker};
use baya_pdf_fonts::{
    embedding,
    source_shaping::{self as shaping, ShapedGlyph, ShapedRun},
};
use craft_pdf::cos::{DecodeBudget, content::num};
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
    rc::Rc,
};
#[path = "styled/flow.rs"]
mod flow;
#[path = "styled/measure.rs"]
mod measure;
use measure::*;
#[path = "styled/fonts.rs"]
mod fonts;
#[path = "styled/paint.rs"]
mod paint;
#[path = "styled/shape.rs"]
mod shape;
use flow::*;
pub(crate) use flow::{existing_gap, row_sources, source_row_step};
use fonts::*;
use paint::*;
use shape::*;
type Faces = BTreeMap<String, Metrics>;
type StyledChar = (char, usize, Rc<str>);
type Sources = Vec<(Range<usize>, usize)>;
fn error(reason: &str) -> EditError {
    EditError::Invalid(reason.into())
}
fn plain(op: &str) -> Op {
    Op::new(op, vec![])
}
fn values<const N: usize>(op: &str, v: [f64; N]) -> Op {
    Op::new(op, v.into_iter().map(num).collect())
}
fn styled_run_end(items: &[StyledChar], start: usize) -> usize {
    let Some((_, id, font)) = items.get(start) else { return start };
    start + items.iter().skip(start).take_while(|(_, row, face)| id == row && font == face).count()
}
fn line_text(items: &[StyledChar]) -> String {
    items.iter().map(|item| item.0).collect()
}
fn runs(row: &[StyledChar]) -> impl Iterator<Item = &[StyledChar]> {
    row.chunk_by(|l, r| l.1 == r.1 && l.2 == r.2)
}

fn bounds(axes: Matrix, [x, y, r, t]: [f64; 4]) -> [f64; 4] {
    let (l, b) = axes.apply(x, y);
    let (u, v) = axes.apply(r, t);
    [l.min(u), b.min(v), l.max(u), b.max(v)]
}
struct Frame<'a> {
    block: std::borrow::Cow<'a, TextBlock>,
    axes: Matrix,
    crop: [f64; 4],
    offset: (f64, f64),
    width: f64,
}
impl<'a> Frame<'a> {
    fn for_edit(doc: &Document, page: &baya_pdf_model::Page, source: &'a TextBlock, ctx: &mut Styles<'_>) -> Result<Self, EditError> {
        let mut block = std::borrow::Cow::Borrowed(source);
        let mut crop = page.crop(doc);
        let mut axes = Matrix::IDENTITY;
        let style = ctx.style;
        if style.resource.is_some() && source.lines.iter().any(|&id| !ctx.get(id).upright()) {
            axes = Matrix(baya_pdf_model::view_matrix_for((360 - page.rotation(doc)) % 360, [0.; 4]));
            for id in &source.lines {
                let (a, b) = ctx.get(*id).direction();
                let (x, y) = axes.apply(a, b);
                if (x - 1.).abs() >= 0.001 || y.abs() >= 0.001 {
                    return Err(error("choosing a document font requires text that is upright on the displayed page"));
                }
            }
            for row in ctx.lines.to_mut() {
                row.rect = bounds(axes, row.rect);
                (row.origin.x, row.origin.baseline) = axes.apply(row.origin.x, row.origin.baseline);
            }
            crop = bounds(axes, crop);
            block.to_mut().rect = bounds(axes, source.rect)
        }
        let [dx, dy] = style.offset.unwrap_or_default();
        let offset = axes.apply(dx, dy);
        let [left, _, right, _] = block.rect;
        let natural = if block.invisible || block.rows.len() == 1 { (crop[2] - 36. - (left + offset.0)).max(right - left) } else { right - left };
        let width = style.width.unwrap_or(natural).clamp(1., 14400.);
        Ok(Self { block, axes, crop, offset, width })
    }
}
fn tag() -> Op {
    Op::new("BMC", vec![Object::name("P")])
}
fn marker(block: &TextBlock, lines: &[TextLine], ops: &[Op]) -> Option<Range<usize>> {
    let own: HashSet<_> = block.lines.iter().copied().collect();
    let members = || block.lines.iter().filter_map(|id| lines.get(*id));
    let outside = || lines.iter().enumerate().filter(|(id, _)| !own.contains(id)).map(|(_, l)| l);
    let start = members().map(|row| row.origin.bt_op).min()?;
    let first = members().flat_map(|l| &l.ops).copied().min()?;
    let last = members().flat_map(|row| row.ops.iter().copied().chain([row.origin.bt_op])).max()?;
    if let Some(scope) = members().next()?.scope
        && members().all(|s| s.scope == Some(scope))
        && let Some(next) = outside().filter(|l| l.origin.bt_op > last).min_by_key(|l| l.origin.bt_op)
        && next.scope != Some(scope)
    {
        return None;
    }
    let end = ops.iter().enumerate().skip(last + 1).find(|(_, cmd)| cmd.is("ET")).map(|(i, _)| i);
    let past = end.map_or(ops.len(), |at| at + 1);
    let foreign = || outside().flat_map(|row| row.ops.iter().copied());
    if first > start
        && let Some(stop) = foreign().filter(|i| *i > last && *i < past).min()
    {
        return Some(first..stop);
    }
    if foreign().any(|i| i > start && i < first) {
        return end.filter(|at| first > start && first < *at).map(|at| first..at);
    }
    Some(start..past)
}
struct Anchor<'a> {
    lead: &'a TextLine,
    remove: HashSet<usize>,
    at: usize,
    split: bool,
    whole: bool,
}
impl<'a> Anchor<'a> {
    fn select(block: &TextBlock, lines: &'a [TextLine], default: &'a TextLine, rows: &mut [Row], ops: &[Op]) -> Self {
        let protected: HashSet<_> = rows.iter().zip(&block.rows).filter(|(row, _)| row.kept).flat_map(|(_, ids)| ids.iter().copied()).collect();
        let all = || block.lines.iter().filter_map(|&id| lines.get(id));
        let mut changed: Vec<_> = block.lines.iter().filter(|id| !protected.contains(id)).filter_map(|&id| lines.get(id)).collect();
        let whole = protected.is_empty()
            || changed.is_empty()
            || changed.iter().flat_map(|line| &line.ops).filter_map(|id| ops.get(*id)).any(|cmd| cmd.is("'") || cmd.is("\""));
        if whole {
            changed = all().collect();
            for row in rows {
                row.kept = false
            }
        }
        let lead = changed.last().copied().unwrap_or(default);
        let mut remove = coincident_ops(lines, &changed);
        for line in changed {
            remove.extend(&line.ops)
        }
        let open = lead.origin.bt_op;
        let first = lead.ops.first().copied().unwrap_or(open);
        let split = (open..first)
            .any(|idx| !remove.contains(&idx) && ops.get(idx).is_some_and(|item| matches!(item.op.as_slice(), b"'" | b"\"" | b"Tj" | b"TJ")));
        Self { lead, remove, whole, at: if split { first } else { open }, split }
    }
    fn patch(&self, ops: &[Op], data: &Pieces, mut insert: Vec<Op>, span: Option<Range<usize>>, mut moves: HashMap<usize, Op>) -> Vec<Vec<u8>> {
        let mut bytes = splice(data, ops, |at| {
            let mut write = vec![];
            if let Some(tagged) = &span {
                if tagged.start == at {
                    write.push(tag())
                }
                if tagged.end == at {
                    write.push(plain("EMC"))
                }
            }
            if at == self.at {
                write.append(&mut insert)
            }
            let retain = !self.remove.contains(&at);
            write.extend(crate::text::dropped_side_effects(ops, at, retain, self.split.then_some(self.at)));
            write.extend(moves.remove(&at));
            (write, retain)
        });
        if span.is_some_and(|s| s.end >= ops.len())
            && let Some(stream) = bytes.last_mut()
        {
            if stream.last().is_some_and(|b| !b.is_ascii_whitespace()) {
                stream.push(b'\n')
            }
            stream.extend_from_slice(b"EMC\n");
        }
        bytes
    }
}

pub(crate) fn rewrite_styled_block(
    doc: &mut Document,
    page: usize,
    block: &TextBlock,
    lines: &[TextLine],
    text: Option<&str>,
    style: &BlockStyle,
    max_glyphs: usize,
) -> Result<LineEdit, EditError> {
    let first = *block.lines.first().ok_or_else(|| error("the paragraph has no source runs"))?;
    let head = lines.get(first).ok_or_else(|| error("the paragraph's source run is missing"))?;
    let draft = text.filter(|s| *s != block.text).unwrap_or(&block.editor_text);
    if draft.len() > 4_000_000 {
        return Err(error("the replacement text is too large"));
    }
    if draft == block.editor_text && style == &BlockStyle::default() {
        return Ok(LineEdit { substituted: None });
    }
    let mut ctx = Styles::new(block, lines, first, draft, style)?;
    let leaf = page_dict(doc, page)?;
    let frame = Frame::for_edit(doc, &leaf, block, &mut ctx)?;
    let mut resources = leaf.dict.get(b"Resources").and_then(|item| doc.dict(item)).unwrap_or_default();
    let (mut fonts, mut table) = page_fonts(doc, &resources, block, &ctx.lines);
    let input = prepare(doc, &mut fonts, &mut table, &ctx, draft, max_glyphs)?;
    let measure = measure::Measure::new(doc, &fonts, &table, &ctx, &input);
    let mut rows = flow::wrap(&input.items, frame.width, &measure)?;
    match_rows(&mut rows, &ctx, block, draft, &table, lines.len());
    let streams = content_streams(doc, &leaf.dict)?;
    let data = crate::text::joined(&streams);
    let ops = data.parse().ops;
    let anchor = Anchor::select(block, lines, head, &mut rows, &ops);
    let plan = rows.iter().map(|row| measure.plan(row)).collect::<Result<Vec<_>, _>>()?;
    let metrics = Baselines::new(&ctx, &frame.block);
    let widest = plan.iter().map(|r| r.width).fold(frame.width, f64::max);
    let reach = crate::Reach {
        rect: block.rect,
        offset: style.offset.unwrap_or_default(),
        width: widest,
        rows: rows.len(),
        pitch: metrics.pitch,
        upright: ctx.get(first).upright(),
    };
    let lift = crate::revealed_under_paint(doc, page, block.invisible, reach.bounds(), &ops, anchor.at);
    let lead = &anchor.lead.origin;
    let restore = if anchor.split { &lead.state } else { &lead.bt_state };
    let initial = TextState::initial();
    let layout = Matrix(lead.ctm).then(&frame.axes);
    let [a, b, c, d, _, _] = layout.0;
    let back = Matrix([a, b, c, d, 0., 0.]).invert().ok_or_else(|| error("the paragraph is drawn in a space it cannot be edited in"))?;
    let (x, y) = back.apply(frame.offset.0, frame.offset.1);
    let shift = Matrix([1., 0., 0., 1., x, y]);
    let mut out = vec![plain("q")];
    out.extend(reveal_ops(block, lines, style, lead.ctm)?);
    out.push(values("cm", shift.0));
    if anchor.whole {
        out.push(tag())
    }
    let mut painter = Painter {
        ctx: &ctx,
        table: &mut table,
        doc,
        fonts: &mut fonts,
        original: if lift { &initial } else { restore },
        matrix: shift.then(&Matrix(lead.ctm)).0,
        inverse: Matrix(lead.ctm).invert().ok_or_else(|| error("the paragraph has a singular transform"))?,
        back,
        layout,
        out,
    };
    painter.draw(&rows, plan, metrics, frame.crop, frame.width)?;
    let mut drawing = painter.out;
    if anchor.whole {
        drawing.push(plain("EMC"))
    }
    drawing.push(plain("Q"));
    let overlay = crate::lift_on_top(lift, &mut drawing);
    drawing.extend(restore.ops());
    if anchor.split {
        drawing.insert(0, plain("ET"));
        drawing.extend(crate::text::reopen_text_object(lead.tlm, lead.tm, restore.font.as_ref().map(|face| face.1), restore.scale))
    }
    let boundaries = if anchor.whole { None } else { marker(block, lines, &ops) };
    let advances = crate::text::dropped_advances(doc, &ops, &resources, &anchor.remove);
    let bytes = anchor.patch(&ops, &data, drawing, boundaries, advances);
    let contents = rewritten_contents(doc, &streams, bytes)?;
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    doc.update_dict(leaf.obj, |d| {
        d.set(b"Resources".to_vec(), Object::Dict(resources));
        d.set(b"Contents".to_vec(), contents)
    })?;
    crate::draw_on_top(doc, &leaf, lead.ctm, &overlay)?;
    Ok(LineEdit { substituted: input.substitution })
}

#[cfg(test)]
mod tests {
    use super::styled_run_end;

    #[test]
    fn styled_runs_stop_at_style_or_font_changes() {
        let items = vec![('a', 0, "F1".into()), (' ', 0, "F1".into()), ('b', 1, "F1".into()), ('c', 1, "F2".into())];
        assert_eq!(styled_run_end(&items, 0), 2);
        assert_eq!(styled_run_end(&items, 1), 2);
        assert_eq!(styled_run_end(&items, 2), 3);
        assert_eq!(styled_run_end(&items, 3), 4);
        assert_eq!(styled_run_end(&items, 4), 4);
        assert_eq!(styled_run_end(&[], 0), 0);
    }
}
