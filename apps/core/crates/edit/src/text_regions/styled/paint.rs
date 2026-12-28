use super::*;
use crate::added::Align;
type Codes = Vec<(String, Vec<u8>)>;
fn encode(doc: &mut Document, fonts: &mut Dict, run: &ShapedRun, encoding: Encoding) -> Result<Codes, EditError> {
    match encoding {
        Encoding::Existing(codes) => Ok(codes),
        Encoding::Outline => crate::added::thai_glyph_resources(doc, fonts, run),
        Encoding::Program(bytes, family) => {
            let count = u16::try_from(run.glyphs.len()).map_err(|_| error("shaped glyph limit"))?;
            let map: Vec<_> = run.glyphs.iter().map(|glyph| (glyph.text.clone(), glyph.id)).collect();
            let name = embedding::embed_mapping(doc, fonts, &bytes, &family, &map).map_err(EditError::Invalid)?;
            Ok((1..=count).map(|n| (name.clone(), n.to_be_bytes().into())).collect())
        }
    }
}
fn flush(out: &mut Vec<Op>, batch: &mut Vec<Object>) {
    if !batch.is_empty() {
        out.push(Op::new("TJ", vec![Object::Array(std::mem::take(batch))]))
    }
}
fn begin(out: &mut Vec<Op>, state: &TextState, matrix: [f64; 6]) {
    out.push(plain("BT"));
    out.extend(state.ops());
    out.push(values("Tm", matrix))
}
struct GlyphLine<'a> {
    codes: Codes,
    run: ShapedRun,
    body: &'a str,
    matrix: [f64; 6],
    pt: f64,
}
impl GlyphLine<'_> {
    fn render(self, metrics: &Faces, state: &mut TextState, out: &mut Vec<Op>) -> Result<f64, EditError> {
        let Self { codes, run, body, matrix, pt } = self;
        let mut font = codes.first().ok_or_else(|| error("shaped run has no glyphs"))?.0.as_str();
        if codes.len() != run.glyphs.len() {
            return Err(error("shaped glyph resource is missing"));
        }
        let factor = 1000. / pt;
        if !factor.is_finite() {
            return Err(error("the shaped text has no size"));
        }
        let attrs = Dict::from_iter([(b"ActualText".to_vec(), Object::String(PdfString::text(body)))]);
        out.push(Op::new("BDC", vec![Object::name("Span"), Object::Dict(attrs)]));
        state.font = Some((font.into(), pt));
        begin(out, state, matrix);
        let clustered = body.chars().any(is_thai);
        let (mut indent, mut pending, mut pen, mut rise) = (0., 0., 0., state.rise);
        let mut group = Vec::new();
        for ((key, code), glyph) in codes.iter().zip(run.glyphs) {
            let height = state.rise + glyph.position[1] * pt;
            if font != key || group.len() >= 4096 || (height - rise).abs() > 1e-9 {
                flush(out, &mut group)
            }
            if key != font {
                out.push(Op::new("Tf", vec![Object::name(key), num(pt)]));
                font = key;
            }
            if (height - rise).abs() > 1e-9 {
                out.push(values("Ts", [height]));
                rise = height
            }
            let padding = state.char_spacing * glyph.text.chars().count() as f64 + state.word_spacing * glyph.text.matches(' ').count() as f64;
            if clustered && !glyph.text.is_empty() {
                indent += std::mem::replace(&mut pending, padding)
            }
            let start = (glyph.position[0] * pt + indent) * factor;
            if (pen - start).abs() > 1e-6 {
                group.push(num(pen - start))
            }
            group.push(Object::String(PdfString::literal(code.clone())));
            pen = start;
            if !code.is_empty() {
                let face = metrics.get(font).ok_or_else(|| error("shaped font is missing"))?;
                let id = code.iter().fold(0u32, |a, &byte| a.saturating_mul(256).saturating_add(u32::from(byte)));
                let extra = if face.is_space(id, code.len()) { state.word_spacing } else { 0. };
                pen += 1000. * face.width(id) + (extra + state.char_spacing) * factor
            }
            if !clustered {
                indent += padding
            }
        }
        let width = run.advance * pt + indent + pending;
        let adjust = pen - width * factor;
        if adjust.abs() > 1e-6 {
            group.push(num(adjust))
        }
        flush(out, &mut group);
        if (rise - state.rise).abs() > 1e-9 {
            out.push(values("Ts", [state.rise]))
        }
        out.extend([plain("ET"), plain("EMC")]);
        Ok(width)
    }
}
pub(super) struct Painter<'a> {
    pub ctx: &'a Styles<'a>,
    pub table: &'a mut Faces,
    pub doc: &'a mut Document,
    pub fonts: &'a mut Dict,
    pub original: &'a TextState,
    pub matrix: [f64; 6],
    pub inverse: Matrix,
    pub back: Matrix,
    pub layout: Matrix,
    pub out: Vec<Op>,
}
impl Painter<'_> {
    fn underline(&mut self, id: usize, start: f64, end: f64, baseline: f64) {
        let ctx = self.ctx;
        let line = ctx.get(id);
        if start >= end || ctx.overrides.get(&id).and_then(|s| s.underline).or(ctx.style.underline) != Some(true) {
            return;
        }
        let em = ctx.size(id) * line.origin.k;
        let point = |x: f64| {
            let (u, v) = self.back.apply(x - self.layout.0[4], baseline - self.layout.0[5] - em * 0.12);
            [u, v]
        };
        let thickness = em * 0.06 / self.matrix[2].hypot(self.matrix[3]).max(1e-6);
        self.out.extend([
            values("RG", ctx.color(id).unwrap_or(line.color)),
            values("w", [thickness]),
            values("m", point(start)),
            values("l", point(end)),
            plain("S"),
        ])
    }
    fn segment(&mut self, part: Segment, row: &Row, x: f64, base: f64) -> Result<f64, EditError> {
        let ctx = self.ctx;
        let id = part.id;
        let line = ctx.get(id);
        let pt = ctx.size(id);
        let origin = &line.origin;
        let mut state = origin.state.clone();
        state.font = Some((part.face.to_string(), pt));
        let (tc, scale) = ctx.spacing(id);
        state.char_spacing = tc;
        state.scale = scale * part.factor;
        if let Some(rgb) = ctx.color(id) {
            state.fill = vec![values("rg", rgb)]
        }
        let mut tm = Matrix(origin.tm).then(&Matrix(origin.ctm)).then(&self.inverse).0;
        let (u, v) = self.back.apply(x - origin.x, base - (origin.baseline - line.rise()));
        tm[4] += u;
        tm[5] += v;
        let out = &mut self.out;
        out.push(plain("q"));
        out.extend(state.paint_ops(self.original, self.matrix));
        let width = if let Some(Shaped { encoding, run }) = part.shaped {
            let codes = encode(self.doc, self.fonts, &run, encoding)?;
            for (name, _) in &codes {
                if !self.table.contains_key(name) {
                    let dict = self.fonts.get(name.as_bytes()).and_then(|v| self.doc.dict(v)).ok_or_else(|| error("shaped font is missing"))?;
                    self.table.insert(name.clone(), Metrics::from_dict(self.doc, &dict));
                }
            }
            let item = GlyphLine { codes, run, pt, matrix: tm, body: &part.body };
            item.render(self.table, &mut state, out)? * state.scale * origin.k
        } else {
            let font = self.table.get(part.face.as_ref()).ok_or_else(|| error("the paragraph font is missing"))?;
            begin(out, &state, tm);
            out.extend(source_show(font, &part.body, pt, part.space, tc, state.word_spacing)?);
            out.push(plain("ET"));
            part.width
        };
        let sum = part.chars.iter().sum::<f64>();
        let ratio = if sum > 1e-6 { width / sum } else { 0. };
        let (mut style, mut left, mut cursor) = (id, x, x);
        for (delta, extent) in part.chars.into_iter().enumerate() {
            let target = row.decoration.get(part.offset + delta).copied().flatten().unwrap_or(id);
            if target != style {
                self.underline(style, left, cursor, base);
                style = target;
                left = cursor
            }
            cursor += extent * ratio;
        }
        self.underline(style, left, cursor, base);
        self.out.push(plain("Q"));
        Ok(x + width)
    }
    pub fn draw(&mut self, rows: &[Row], plan: Vec<Planned>, mut height: Baselines<'_>, bounds: [f64; 4], width: f64) -> Result<(), EditError> {
        let ctx = self.ctx;
        let style = ctx.style;
        let block = height.block;
        let center = is_centred(block, &ctx.lines, (bounds[0] + bounds[2]) * 0.5, ctx.get(ctx.first).size);
        for (index, (row, plan)) in rows.iter().zip(plan).enumerate() {
            let y = height.place(index, row);
            if row.kept || row.items.is_empty() {
                continue;
            }
            if index > 0 {
                break_marker(&mut self.out, row.gap.is_some(), row.gap.unwrap_or(1))
            }
            let align = style.aligns.get(row.paragraph).copied().flatten().or(style.align);
            let (left, available) = if style.width.is_none() && align.is_none() {
                let r = block.rows.get(index).and_then(|ids| row_rect(ids, &ctx.lines)).unwrap_or(block.rect);
                (r[0], r[2] - r[0])
            } else {
                (block.rect[0], width)
            };
            let pad = available - plan.width;
            let mut x = left
                + match align {
                    Some(Align::Right) => pad,
                    Some(Align::Center) => pad / 2.,
                    None if center => pad / 2.,
                    _ => 0.,
                };
            for segment in plan.segments {
                x = self.segment(segment, row, x, y)?
            }
        }
        Ok(())
    }
}
