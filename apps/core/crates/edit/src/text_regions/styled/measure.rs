use super::*;
pub(super) struct Measure<'a> {
    pub doc: &'a Document,
    pub fonts: &'a Dict,
    pub thai: &'a Thai,
    pub ctx: &'a Styles<'a>,
    pub table: &'a Faces,
    pub spaces: HashMap<String, f64>,
    pub factors: HashMap<usize, f64>,
}
fn nominal(source: &TextLine, chosen: &str, table: &Faces, space: &HashMap<String, f64>) -> Option<f64> {
    let t = &source.origin.state;
    let size = t.font.as_ref().map_or(1., |pair| pair.1);
    let width = |name: &str, body: &str| Some(source_width(table.get(name)?, body, size, *space.get(name)?, t.char_spacing, t.word_spacing));
    if source.runs.first().is_some_and(|run| run.3 == source.font) && source.runs.iter().any(|run| run.3 != source.font) {
        let mut total = 0.;
        for (body, _, spaced, name) in &source.runs {
            if *spaced {
                total += width(&source.font, " ")?
            }
            total += width(name, body)?
        }
        return Some(total);
    }
    for name in [source.font.as_str(), chosen] {
        if table.get(name).is_some_and(|m| source_encodes(m, &source.text)) {
            return width(name, &source.text);
        }
    }
    if source.face.is_none() || shaping::required(&source.text) {
        return None;
    }
    let group = embedding::face_key(&source.base_font);
    let mut sum = 0.;
    for ch in source.text.chars() {
        let mut buf = [0; 4];
        let s = ch.encode_utf8(&mut buf);
        let (name, _) = table
            .get_key_value(&source.font)
            .filter(|(_, m)| source_encodes(m, s))
            .or_else(|| table.iter().find(|(_, m)| embedding::face_key(&m.base_font) == group && source_encodes(m, s)))?;
        sum += width(name, s)?
    }
    Some(sum)
}
impl<'a> Measure<'a> {
    pub fn new(doc: &'a Document, fonts: &'a Dict, table: &'a Faces, ctx: &'a Styles<'a>, prepared: &'a Prepared) -> Self {
        let mut first = HashMap::new();
        for (ch, idx, face) in &prepared.items {
            if *ch != '\n' {
                first.entry(*idx).or_insert(face.as_ref());
            }
        }
        let spaces = table.iter().map(|(name, m)| (name.clone(), source_space(doc, fonts, m))).collect();
        let mut factors = HashMap::new();
        for (idx, name) in first {
            let s = ctx.get(idx);
            let Some(w) = nominal(s, name, table, &spaces) else { continue };
            let measured = w * s.origin.state.scale * across(s);
            let change = ctx.style.resource.is_some() || ctx.overrides.get(&idx).is_some_and(|p| p.resource.is_some() || p.family.is_some());
            let mut factor = if !change && measured > 0. { ((s.rect[2] - s.rect[0]) / measured).clamp(0.5, 2.) } else { 1. };
            if let Some(size) = ctx.phrase
                && let Some((_, pt)) = &s.origin.state.font
            {
                let fit = factor * (*pt * s.origin.k) / size;
                if fit.is_finite() && fit > 0. {
                    factor = fit
                }
            }
            factors.insert(idx, factor);
        }
        Self { doc, fonts, thai: &prepared.thai, ctx, table, spaces, factors }
    }
    fn advance(&self, (ch, id, key): &StyledChar) -> f64 {
        let name = key.as_ref();
        let Some(m) = self.table.get(name) else { return 0. };
        let line = self.ctx.get(*id);
        let (tc, scale) = self.ctx.spacing(*id);
        let space = self.spaces.get(name).copied().unwrap_or(0.33);
        source_width(m, ch.encode_utf8(&mut [0; 4]), self.ctx.size(*id), space, tc, line.origin.state.word_spacing)
            * scale
            * across(line)
            * self.factors.get(id).copied().unwrap_or(1.)
    }
    fn shaped_width(&self, id: usize, run: &ShapedRun, text: &str) -> f64 {
        let line = self.ctx.get(id);
        let (tc, scale) = self.ctx.spacing(id);
        (run.advance * self.ctx.size(id) + tc * text.chars().count() as f64 + line.origin.state.word_spacing * text.matches(' ').count() as f64)
            * scale
            * line.origin.k
    }
    pub fn width(&self, chars: &[StyledChar]) -> Result<f64, EditError> {
        let mut sum = 0.;
        for segment in runs(chars) {
            let (_, id, key) = &segment[0];
            let body = line_text(segment);
            sum += match self.thai.shape(self.doc, self.fonts, key, &body)? {
                Some(shaped) => self.shaped_width(*id, &shaped.run, &body),
                None => segment.iter().map(|item| self.advance(item)).sum(),
            }
        }
        Ok(sum)
    }
    pub fn plan(&self, row: &Row) -> Result<Planned, EditError> {
        if row.kept {
            return Ok(Planned { segments: vec![], width: self.width(&row.items)? });
        }
        if styled_run_end(&row.items, 0) < row.items.len() && shaping::required(&line_text(&row.items)) {
            return Err(error(
                "contextual/bidi text across font or style boundaries needs a uniform full-face row; mixed contextual runs are not yet supported",
            ));
        }
        let mut segments = vec![];
        let mut cursor = 0;
        let mut total = 0.;
        for cells in runs(&row.items) {
            let (_, id, face) = &cells[0];
            let body = line_text(cells);
            let chars: Vec<_> = cells.iter().map(|cell| self.advance(cell)).collect();
            let shaped = self.thai.shape(self.doc, self.fonts, face, &body)?;
            let width = if let Some(item) = &shaped { self.shaped_width(*id, &item.run, &body) } else { chars.iter().sum() };
            total += width;
            let factor = if shaped.is_some() { 1. } else { self.factors.get(id).copied().unwrap_or(1.) };
            let space = self.spaces.get(face.as_ref()).copied().unwrap_or(0.33);
            segments.push(Segment { body, face: face.clone(), id: *id, offset: cursor, width, chars, factor, space, shaped });
            cursor += cells.len()
        }
        Ok(Planned { segments, width: total })
    }
}
pub(super) struct Planned {
    pub segments: Vec<Segment>,
    pub width: f64,
}
pub(super) struct Segment {
    pub body: String,
    pub face: Rc<str>,
    pub id: usize,
    pub offset: usize,
    pub width: f64,
    pub chars: Vec<f64>,
    pub factor: f64,
    pub space: f64,
    pub shaped: Option<Shaped>,
}
