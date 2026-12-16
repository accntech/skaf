use super::blocks::{BlockStyle, TextBlock, paragraph_separator, row_break, wrap};
use super::fallback::{
    MAX_TYPE3_GLYPHS, Type3Fallback, Type3Run, drop_unused_fallback_fonts, is_variation_selector, needs_type3, no_japanese_font,
    source_character_advance, source_encodes, source_fallback_runs, source_family, source_program_completes, source_runs, source_show, source_space,
    source_width, type3_encode, type3_font,
};
use super::interp::{Carry, TextState, interpret};
use super::lines::{
    content_streams, dropped_advances, dropped_side_effects, first_op_after_damage, joined, page_dict, reopen_text_object, rewritten_contents,
    show_side_effects, splice, text_lines,
};
use super::{
    Dict, Document, EditError, HashMap, HashSet, Matrix, Metrics, Object, Op, PdfString, TextLine, TextSession, alignment_frame, existing_gap,
    group_blocks, is_centred, parse, rewrite_changed_words, rewrite_styled_block, row_sources, source_row_step,
};

/// What replacing a line did.
#[derive(Clone, Debug, PartialEq)]
pub struct LineEdit {
    /// `Some(font)` when the line's font couldn't show the new text and a substitute was used.
    pub substituted: Option<String>,
}

use super::lines::ContentStream;
use crate::added::{Align, Family};
use craft_pdf::cos::content::num;
use std::collections::BTreeSet;
fn invalid(reason: &str) -> EditError {
    EditError::Invalid(reason.to_owned())
}
fn simple(name: &str) -> Op {
    Op::new(name, vec![])
}
fn values<const N: usize>(name: &str, args: [f64; N]) -> Op {
    Op::new(name, args.into_iter().map(num).collect())
}
fn switch(face: &str, size: f64) -> Op {
    Op::new("Tf", vec![Object::name(face), num(size)])
}
fn show(bytes: Vec<u8>) -> Op {
    Op::new("Tj", vec![Object::String(PdfString::literal(bytes))])
}
fn typeset(out: &mut Vec<Op>, run: Type3Run, spacing: f64) {
    if let Some(tc) = run.spacing {
        out.push(values("Tc", [tc]))
    }
    out.push(show(run.bytes));
    if run.spacing.is_some() {
        out.push(values("Tc", [spacing]))
    }
}
pub(super) fn base_font(fonts: &mut Dict, base: &str) -> String {
    let record = Dict::from_iter([
        (b"Type".to_vec(), Object::name("Font")),
        (b"Subtype".to_vec(), Object::name("Type1")),
        (b"Encoding".to_vec(), Object::name("WinAnsiEncoding")),
        (b"BaseFont".to_vec(), Object::name(base)),
    ]);
    let prefix = format!("PCEd{}", base.replace('-', ""));
    let mut key = prefix.clone();
    let mut serial = 0;
    while let Some(existing) = fonts.get(key.as_bytes()) {
        if existing.as_dict() == Some(&record) {
            return key;
        }
        serial += 1;
        key = format!("{prefix}{serial}");
    }
    fonts.set(key.as_bytes().to_vec(), Object::Dict(record));
    key
}
fn latin(draft: &str, old: &str, base: &str) -> Result<Vec<u8>, EditError> {
    let bytes = baya_pdf_fonts::win_ansi(draft);
    if draft.chars().zip(&bytes).any(|(ch, &b)| ch != '?' && b == b'?') {
        return Err(EditError::Invalid(format!("\"{draft}\" has characters neither {old} nor {base} can show")));
    }
    Ok(bytes)
}
fn metrics(doc: &Document, fonts: &Dict, id: &str) -> Option<Metrics> {
    let mut owner = None;
    let d = super::resource_dict(doc, fonts, id.as_bytes(), &mut owner)?;
    Some(Metrics::from_dict(doc, d))
}
fn dict(doc: &Document, parent: &Dict, key: &[u8]) -> Dict {
    parent.get(key).and_then(|object| doc.dict(object)).unwrap_or_default()
}
struct PageEdit {
    page: baya_pdf_model::Page,
    resources: Dict,
    fonts: Dict,
    streams: Vec<ContentStream>,
    data: super::Pieces,
    ops: Vec<Op>,
}
impl PageEdit {
    fn open(doc: &Document, page: baya_pdf_model::Page) -> Result<Self, EditError> {
        let resources = dict(doc, &page.dict, b"Resources");
        let fonts = dict(doc, &resources, b"Font");
        let streams = content_streams(doc, &page.dict)?;
        let data = joined(&streams);
        let ops = data.parse().ops;
        Ok(Self { page, resources, fonts, streams, data, ops })
    }
    fn apply(mut self, doc: &mut Document, bytes: Vec<Vec<u8>>, update_fonts: bool) -> Result<(), EditError> {
        let contents = rewritten_contents(doc, &self.streams, bytes)?;
        if update_fonts {
            self.resources.set(b"Font".to_vec(), Object::Dict(self.fonts))
        }
        doc.update_dict(self.page.obj, |d| {
            d.set(b"Contents".to_vec(), contents);
            if update_fonts {
                d.set(b"Resources".to_vec(), Object::Dict(self.resources))
            }
        })?;
        Ok(())
    }
}
fn stage(doc: &mut Document, action: impl FnOnce(&mut Document) -> Result<LineEdit, EditError>) -> Result<LineEdit, EditError> {
    let mut staged = doc.clone();
    let result = action(&mut staged)?;
    *doc = staged;
    Ok(result)
}
pub fn replace_line(doc: &mut Document, page: usize, line: usize, text: &str) -> Result<LineEdit, EditError> {
    replace_line_with_limit(doc, page, line, text, MAX_TYPE3_GLYPHS).inspect(|_| drop_unused_fallback_fonts(doc, page))
}
fn targets(lines: &[TextLine], chosen: &[&TextLine]) -> Result<HashSet<usize>, EditError> {
    let mut remove = coincident_ops(lines, chosen);
    for item in chosen {
        item.ensure_editable()?;
        remove.extend(&item.ops)
    }
    for mask in lines.iter().filter(|l| l.clips) {
        if mask.ops.iter().any(|id| remove.contains(id)) {
            return Err(invalid("text used as a clipping path cannot be edited: its glyphs mask the artwork behind them"));
        }
    }
    Ok(remove)
}
fn source_commands(doc: &Document, fonts: &Dict, m: &Metrics, line: &TextLine, body: &str) -> Result<Vec<Op>, EditError> {
    let t = &line.origin.state;
    let pt = t.font.as_ref().map_or(line.size, |face| face.1);
    source_show(m, body, pt, source_space(doc, fonts, m), t.char_spacing, t.word_spacing)
}
fn replacement(
    doc: &mut Document,
    fonts: &mut Dict,
    line: &TextLine,
    text: &str,
    size: f64,
    cap: usize,
    out: &mut Vec<Op>,
) -> Result<Option<String>, EditError> {
    let font = metrics(doc, fonts, &line.font);
    let indic = line.visual_order || font.as_ref().is_some_and(|m| m.visual_order);
    let display = indic.then(|| crate::indic::to_visual(text));
    let visual = crate::bidi::to_visual(display.as_deref().unwrap_or(text));
    if let Some(face) = font.as_ref().filter(|m| source_encodes(m, &visual)) {
        out.extend(source_commands(doc, fonts, face, line, &visual)?);
        return Ok(None);
    }
    let visual = if indic { crate::bidi::to_visual(text) } else { visual };
    let family = source_family(&line.base_font);
    let name = if needs_type3(text) {
        let generated = type3_font(doc, fonts, text, family, line.bold, cap)?;
        let runs = type3_encode(&generated, &visual)
            .ok_or_else(|| EditError::Invalid(format!("\"{text}\" can't be shown by the {} fallback", generated.family)))?;
        for run in runs {
            out.push(switch(&run.name, size));
            typeset(out, run, line.origin.state.char_spacing)
        }
        format!("{} Type3", generated.family)
    } else {
        let base = family.base_font(line.bold, line.italic);
        let key = base_font(fonts, base);
        let parts = font
            .as_ref()
            .filter(|_| !indic && visual == text)
            .map(|m| (m, source_runs(m, text)))
            .filter(|(_, parts)| parts.iter().any(|(source, _)| *source));
        if let Some((face, segments)) = parts {
            out.push(Op::new("BMC", vec![Object::name("PCEdLine")]));
            for (preserve, body) in segments {
                out.push(switch(if preserve { &line.font } else { &key }, size));
                if preserve {
                    out.extend(source_commands(doc, fonts, face, line, &body)?)
                } else {
                    out.push(show(latin(&body, &line.base_font, base)?))
                }
            }
            out.push(simple("EMC"))
        } else {
            out.extend([switch(&key, size), show(latin(&visual, &line.base_font, base)?)])
        }
        base.to_owned()
    };
    out.push(switch(&line.font, size));
    Ok(Some(name))
}
fn close_mark(ops: &[Op], from: usize) -> Option<usize> {
    let mut depth = 0;
    for (idx, item) in ops.iter().enumerate().skip(from + 1) {
        match item.op.as_slice() {
            b"BMC" | b"BDC" => depth += 1,
            b"EMC" if depth == 0 => return Some(idx),
            b"EMC" => depth -= 1,
            _ => {}
        }
    }
    None
}
fn clean_previous(line: &TextLine, lines: &[TextLine], ops: &[Op], size: f64, drop: &mut HashSet<usize>, out: &mut Vec<Op>) {
    let Some(open) = line.edited else { return };
    let Some(end) = close_mark(ops, open) else { return };
    out.insert(0, switch(&line.font, size));
    if lines.iter().flat_map(|s| &s.ops).any(|at| (open..=end).contains(at) && !drop.contains(at)) {
        return;
    }
    for (i, op) in ops.iter().enumerate().take(end + 1).skip(open) {
        if matches!(op.op.as_slice(), b"Tf" | b"BMC" | b"BDC" | b"EMC" | b"Tj" | b"TJ") {
            drop.insert(i);
        }
    }
    for idx in open.checked_sub(1).into_iter().chain([end + 1]) {
        if let Some(op) = ops.get(idx)
            && op.is("Tf")
            && op.name(0) == Some(line.font.as_bytes())
            && op.num(1) == Some(size)
        {
            drop.insert(idx);
        }
    }
}
pub(crate) fn replace_line_with_limit(doc: &mut Document, page: usize, line: usize, text: &str, max_glyphs: usize) -> Result<LineEdit, EditError> {
    let lines = text_lines(doc, page)?;
    let row = lines.get(line).ok_or_else(|| EditError::Invalid(format!("page {} has no line {}", page.saturating_add(1), line.saturating_add(1))))?;
    let mut removed = targets(&lines, &[row])?;
    let mut edit = PageEdit::open(doc, page_dict(doc, page)?)?;
    let Some((&at, current)) = row.ops.first().and_then(|id| Some((id, edit.ops.get(*id)?))) else {
        return Err(invalid("the page's content changed"));
    };
    let size = edit.ops.iter().take(at).rev().find(|op| op.is("Tf")).and_then(|op| op.num(1)).unwrap_or(row.size);
    let mut replacement_ops = show_side_effects(current);
    stage(doc, |doc| {
        let ops = &edit.ops;
        let substituted = replacement(doc, &mut edit.fonts, row, &text.replace(row_break, " "), size, max_glyphs, &mut replacement_ops)?;
        clean_previous(row, &lines, ops, size, &mut removed, &mut replacement_ops);
        let mut shifts = dropped_advances(doc, ops, &edit.resources, &removed);
        for id in &row.ops {
            shifts.remove(id);
        }
        let content = splice(&edit.data, ops, |i| {
            if i == at {
                return (std::mem::take(&mut replacement_ops), false);
            }
            let keep = !removed.contains(&i);
            let mut commands = dropped_side_effects(ops, i, keep, None);
            commands.extend(shifts.remove(&i));
            (commands, keep)
        });
        edit.apply(doc, content, substituted.is_some())?;
        Ok(LineEdit { substituted })
    })
}

fn coincident(a: &TextLine, b: &TextLine) -> bool {
    let [l, y, r, t] = a.rect;
    let [x, v, z, w] = b.rect;
    let width = r.min(z) - l.max(x);
    let height = t.min(w) - y.max(v);
    if width <= 0. || height <= 0. {
        return false;
    }
    let area = ((r - l) * (t - y)).min((z - x) * (w - v));
    if area <= 0. || width * height <= area * 0.5 {
        return false;
    }
    if (a.origin.state.render_mode == 3) == (b.origin.state.render_mode == 3) && a.text.trim() != b.text.trim() {
        return false;
    }
    let em = a.size.min(b.size);
    if em < a.size.max(b.size) * 0.8 {
        return false;
    }
    let (u, v) = b.direction();
    let (dx, dy) = a.direction();
    let distance = (a.origin.baseline - b.origin.baseline) * u - (a.origin.x - b.origin.x) * v;
    (u - dx).abs() < 0.001 && (v - dy).abs() < 0.001 && distance.abs() < 0.3 * em.max(1.)
}
pub(crate) fn coincident_ops(lines: &[TextLine], chosen: &[&TextLine]) -> HashSet<usize> {
    lines.iter().filter(|line| chosen.iter().any(|other| coincident(line, other))).flat_map(|row| row.ops.iter().copied()).collect()
}
pub fn rewrite_block(doc: &mut Document, page: usize, block: usize, text: Option<&str>, style: &BlockStyle) -> Result<LineEdit, EditError> {
    rewrite_block_with_limit(doc, page, block, text, style, MAX_TYPE3_GLYPHS).inspect(|_| drop_unused_fallback_fonts(doc, page))
}
pub(crate) fn rewrite_block_with_limit(
    doc: &mut Document,
    page: usize,
    block: usize,
    text: Option<&str>,
    style: &BlockStyle,
    max_glyphs: usize,
) -> Result<LineEdit, EditError> {
    let session = TextSession::open(doc, page, block)?;
    session.commit_with_limit(doc, text, style, max_glyphs)
}
struct Paragraph<'a> {
    source: &'a TextBlock,
    lines: &'a [TextLine],
    members: Vec<&'a TextLine>,
    first: &'a TextLine,
    last: &'a TextLine,
    upright: bool,
    style: &'a BlockStyle,
}
impl Paragraph<'_> {
    fn styled(&self, doc: &Document, fonts: &Dict, draft: Option<&str>) -> Result<bool, EditError> {
        let block = self.source;
        let style = self.style;
        let hebrew = draft.unwrap_or(&block.text).chars().any(crate::bidi::is_hebrew);
        let ranges = !style.ranges.is_empty();
        let face = style.resource.is_some();
        let indic = self.members.iter().any(|line| line.visual_order);
        if hebrew && (face || ranges) {
            return Err(invalid("formatting part of right-to-left (Hebrew) text, or choosing a document font for it, isn't supported yet"));
        }
        if !self.upright && (ranges || (indic && face)) {
            return Err(invalid("the requested formatting of turned text is not supported"));
        }
        if hebrew || indic || (!self.upright && !face) {
            return Ok(false);
        }
        if face || ranges {
            return Ok(true);
        }
        if style.family.is_some() || style.bold.is_some() {
            return Ok(false);
        }
        let first = self.first;
        Ok(block.rows.iter().any(|row| row.len() > 1)
            || self.members.iter().any(|item| item.font != first.font || item.size != first.size || item.color != first.color)
            || fonts.iter().any(|(id, _)| id.starts_with(b"PCFull"))
            || draft.is_some_and(|body| {
                body.contains(row_break)
                    || baya_pdf_fonts::source_shaping::required(body)
                    || !baya_pdf_fonts::embedding::matching_faces(&block.base_font).is_empty()
                    || source_program_completes(doc, fonts, first, body)
            }))
    }
    fn lead(&self, pt: f64, k: f64, old: f64) -> f64 {
        if let Some(factor) = self.style.line_spacing {
            return factor.clamp(0.5, 5.) * pt;
        }
        let height = |ids: &Vec<usize>| Some(self.lines.get(*ids.first()?)?.frame_origin().1);
        if let [top, next, ..] = self.source.rows.as_slice()
            && let (Some(a), Some(b)) = (height(top), height(next))
        {
            return (a - b) / k * pt / old;
        }
        let default = self.first.origin.state.leading;
        if default > 0. { default } else { 1.2 * pt }
    }
    fn gaps(&self, text: &str, pt: f64, k: f64) -> Result<Vec<f64>, EditError> {
        if let Some(spacing) = self.style.paragraph_spacing {
            if !spacing.is_finite() {
                return Err(invalid("the paragraph spacing must be a number"));
            }
            let mut gaps = vec![(spacing / k).clamp(0., 14400.); text.matches('\n').count() + 1];
            if let Some(first) = gaps.first_mut() {
                *first = 0.
            }
            return Ok(gaps);
        }
        if !text.contains('\n') {
            return Ok(vec![0.]);
        }
        let ranges: Vec<_> = text
            .split('\n')
            .scan(0, |pos, body| {
                let start = *pos;
                *pos += body.chars().count() + 1;
                Some(start..*pos - 1)
            })
            .collect();
        let explicit: Vec<_> = (0..ranges.len()).map(|idx| idx != 0).collect();
        let previous = row_sources(self.source, text, &ranges, &explicit);
        let pitch = source_row_step(self.source, self.lines, pt * k * 1.5);
        Ok(previous
            .into_iter()
            .enumerate()
            .map(|(at, id)| if at == 0 { 0. } else { id.map_or(pt / 2., |row| existing_gap(self.source, self.lines, pitch, row) / k) })
            .collect())
    }
}
struct Lettering {
    primary: String,
    metrics: Option<Metrics>,
    reuse: bool,
    kept: HashSet<char>,
    advances: HashMap<char, f64>,
    fallback: Option<Type3Fallback>,
    family: Family,
    bold: bool,
    italic: bool,
    show: String,
    substituted: Option<String>,
    state: TextState,
    k: f64,
    pt: f64,
    space: f64,
    lead: f64,
}
fn visual_indic(text: &str, enabled: bool) -> std::borrow::Cow<'_, str> {
    if enabled { crate::indic::to_visual(text).into() } else { text.into() }
}
impl Lettering {
    fn new(doc: &mut Document, p: &Paragraph<'_>, fonts: &mut Dict, text: &str, max: usize) -> Result<Self, EditError> {
        let mut state = p.first.origin.state.clone();
        let (primary, old) = state.font.clone().ok_or_else(|| invalid("the paragraph has no font"))?;
        let k = p.first.origin.k.max(0.000001);
        let style = p.style;
        let phrase = p.source.phrase_size();
        let pt = style.size.or(phrase).map_or(old, |size| (size / k).max(0.1));
        if let Some(distance) = style.char_spacing {
            state.char_spacing = distance / k
        }
        if let Some(percent) = style.scale {
            state.scale = (percent / 100.).clamp(0.1, 10.)
        } else if phrase.is_some() && style.size.is_none() {
            state.scale = (state.scale * old / pt).clamp(0.1, 10.)
        }
        let (family, weight, italic) = style.family.unwrap_or_else(|| (source_family(&p.source.base_font), p.source.bold, p.source.italic));
        let bold = style.bold.unwrap_or(weight);
        let metrics = metrics(doc, fonts, &primary);
        let space = metrics.as_ref().map_or(0.33, |m| source_space(doc, fonts, m));
        let automatic = style.bold.is_none() && style.family.is_none();
        let indic = p.first.visual_order || metrics.as_ref().is_some_and(|m| m.visual_order);
        let reuse = automatic && metrics.as_ref().is_some_and(|m| source_encodes(m, &visual_indic(text, indic)));
        let mut kept = HashSet::new();
        let mut advances = HashMap::new();
        let mut fallback = None;
        let (show, substituted) = if reuse {
            (primary.clone(), None)
        } else if needs_type3(text) {
            if automatic
                && p.upright
                && !indic
                && !text.chars().any(crate::bidi::is_hebrew)
                && let Some(m) = &metrics
            {
                let mut visited = HashSet::new();
                for c in text.chars().filter(|c| visited.insert(*c)) {
                    if let Some(w) = source_character_advance(m, c, pt, state.char_spacing) {
                        advances.insert(c, w);
                        kept.insert(c);
                    }
                }
                if visited.difference(&kept).copied().all(is_variation_selector) {
                    advances.clear();
                    kept.clear()
                }
            }
            let missing: String = text.chars().filter(|ch| !kept.contains(ch)).collect();
            let subset = type3_font(doc, fonts, &missing, family, bold, max)?;
            let resource = subset.names.first().cloned().ok_or_else(no_japanese_font)?;
            let name = format!("{} Type3", subset.family);
            for &(c, w) in &subset.widths {
                advances.entry(c).or_insert(w * pt + state.char_spacing);
            }
            fallback = Some(subset);
            (resource, Some(name))
        } else {
            let base = family.base_font(bold, italic);
            latin(text, &p.source.base_font, base)?;
            (base_font(fonts, base), style.family.is_none().then(|| base.to_owned()))
        };
        Ok(Self {
            primary,
            metrics,
            reuse,
            kept,
            advances,
            fallback,
            family,
            bold,
            italic,
            show,
            substituted,
            state,
            k,
            pt,
            space,
            lead: p.lead(pt, k, old),
        })
    }
    fn width(&self, text: &str) -> f64 {
        let state = &self.state;
        let w = if self.reuse
            && let Some(m) = &self.metrics
        {
            source_width(m, &visual_indic(text, m.visual_order), self.pt, self.space, state.char_spacing, state.word_spacing)
        } else if self.fallback.is_some() {
            text.chars().filter(|ch| !is_variation_selector(*ch)).filter_map(|ch| self.advances.get(&ch)).sum::<f64>()
        } else {
            let extra =
                if state.char_spacing == 0. { 0. } else { state.char_spacing * text.chars().filter(|c| !is_variation_selector(*c)).count() as f64 };
            self.family.std14(self.bold, self.italic).text_width(text, self.pt) + extra
        };
        w * state.scale * self.k
    }
    fn spaces(&self) -> bool {
        if !self.reuse {
            return self.fallback.is_none();
        }
        self.metrics.as_ref().is_some_and(|m| m.encode(" ").is_some_and(|b| m.codes(&b).iter().all(|&(ch, n)| m.is_space(ch, n))))
    }
}

struct Layout {
    align: Option<Align>,
    anchored: Option<f64>,
    width: f64,
    rtl: bool,
}
impl Layout {
    fn new(p: &Paragraph<'_>, letters: &Lettering, crop: [f64; 4], text: &str, offset: [f64; 2]) -> Result<Self, EditError> {
        let style = p.style;
        let rtl = crate::bidi::rtl_base(text);
        let single = p.members.len() == 1;
        let [left, _, right, _] = p.source.rect;
        let centre = p.upright
            && !rtl
            && style.width.is_none()
            && style.align.is_none()
            && is_centred(p.source, p.lines, (crop[0] + crop[2]) / 2., p.first.size);
        let anchored = (single && rtl && p.upright && style.width.is_none()).then_some((right - left).max(0.));
        let align = if centre { Some(Align::Center) } else { style.align.or(rtl.then_some(Align::Right)) };
        let em = letters.pt * letters.k;
        let natural = (right - left).max(em);
        let width = if let Some(requested) = style.width {
            if !requested.is_finite() {
                return Err(invalid("the paragraph's width must be a number"));
            }
            requested.clamp(em.min(14400.), 14400.)
        } else if !p.upright {
            let frame = p.members.iter().map(|l| l.frame_rect()).reduce(super::interp::union).unwrap_or(p.source.rect);
            let minimum = (frame[2] - frame[0]).max(em);
            if single {
                let margin = |start: f64, axis: f64, low: f64, high: f64| {
                    if axis.abs() <= 0.000001 {
                        f64::INFINITY
                    } else {
                        let end = if axis > 0. { high - 36. } else { low + 36. };
                        (end - start) / axis
                    }
                };
                let (x, y) = p.first.direction();
                let horizontal = margin(p.first.origin.x + offset[0], x, crop[0], crop[2]);
                let vertical = margin(p.first.origin.baseline + offset[1], y, crop[1], crop[3]);
                let available = horizontal.min(vertical).max(minimum).min(14400.);
                text.split('\n').map(|line| letters.width(line)).fold(minimum, f64::max).min(available)
            } else {
                minimum
            }
        } else if anchored.is_some() {
            natural.max(right + offset[0] - crop[0] - 36.)
        } else if single && !centre {
            natural.max(crop[2] - 36. - left - offset[0])
        } else {
            natural
        };
        if !width.is_finite() {
            return Err(invalid("the paragraph's width must be a number"));
        }
        Ok(Self { align, anchored, width, rtl })
    }
    fn shift(&self, width: f64) -> f64 {
        let free = (self.width - width).max(0.);
        match self.align {
            Some(Align::Right) => self.anchored.map_or(free, |side| side - width),
            Some(Align::Center) => 0.5 * free,
            Some(Align::Justify) if self.rtl => free,
            _ => 0.,
        }
    }
}
pub(super) fn break_marker(out: &mut Vec<Op>, soft: bool, gap: usize) {
    let tag = if soft {
        let count = Object::Int(i64::try_from(gap).unwrap_or(i64::MAX));
        let attrs = Dict::from_iter([(b"N".to_vec(), count)]);
        Op::new("BDC", vec![Object::name("PCSoft"), Object::Dict(attrs)])
    } else {
        Op::new("BMC", vec![Object::name("PCHard")])
    };
    out.extend([tag, simple("EMC")])
}
struct Compose<'a> {
    out: Vec<Op>,
    letters: &'a Lettering,
    current: String,
    tw: f64,
}
impl Compose<'_> {
    fn select(&mut self, name: &str) {
        if self.current != name {
            self.out.push(switch(name, self.letters.pt));
            self.current.clear();
            self.current.push_str(name)
        }
    }
    fn piece(&mut self, part: &str, tw: f64) -> Result<(), EditError> {
        let font = self.letters;
        let allowed = (!font.kept.is_empty()).then_some(&font.kept);
        for (local, s) in source_fallback_runs(part, allowed) {
            if (local || font.reuse)
                && let Some(m) = &font.metrics
            {
                self.select(&font.primary);
                self.out.extend(source_show(m, &visual_indic(s, m.visual_order), font.pt, font.space, font.state.char_spacing, tw)?)
            } else if let Some(subset) = &font.fallback {
                let runs = type3_encode(subset, s).ok_or_else(|| EditError::Invalid(format!("\"{s}\" can't be shown")))?;
                for run in runs {
                    self.select(&run.name);
                    typeset(&mut self.out, run, font.state.char_spacing)
                }
            } else {
                self.out.push(show(baya_pdf_fonts::win_ansi(s)))
            }
        }
        Ok(())
    }
    fn line(&mut self, body: &str, stretch: f64, native_space: bool) -> Result<(), EditError> {
        let active = if native_space { stretch } else { 0. };
        if self.tw != active {
            self.out.push(values("Tw", [active]));
            self.tw = active
        }
        let visual = crate::bidi::to_visual(body);
        let char_gap = stretch - active;
        if char_gap <= 0. || self.letters.reuse && self.letters.metrics.as_ref().is_some_and(|m| m.encode(" ").is_none()) {
            return self.piece(&visual, stretch);
        }
        for part in visual.split_inclusive(' ') {
            self.piece(part, active)?;
            if part.ends_with(' ') {
                self.out.push(Op::new("TJ", vec![Object::Array(vec![num(-1000. * char_gap / self.letters.pt)])]))
            }
        }
        Ok(())
    }
    fn rows(&mut self, layout: &Layout, rows: &[(String, bool, usize)], gaps: &[f64], underline: bool) -> Result<Vec<Op>, EditError> {
        let font = self.letters;
        let mut strokes = vec![];
        let (mut x, mut y, mut hard) = (0., 0., 0usize);
        let native_space = font.spaces();
        for (index, (line, soft, n)) in rows.iter().enumerate() {
            let mut step = 0.;
            if index != 0 {
                break_marker(&mut self.out, *soft, *n);
                step = font.lead;
                if !*soft {
                    hard += 1;
                    step += gaps.get(hard).copied().unwrap_or_default()
                }
            }
            let body = line.trim_matches(' ');
            let mut width = None;
            let mut stretch = 0.;
            let mut blanks = 0;
            if layout.align == Some(Align::Justify) && index + 1 < rows.len() && font.state.scale.abs() > 0.000001 {
                blanks = body.matches(' ').count();
                if blanks != 0 {
                    let extent = font.width(body);
                    let extra = (layout.width - extent).max(0.) / font.k / font.state.scale / blanks as f64;
                    if extra.is_finite() {
                        stretch = extra;
                        if stretch > 0. {
                            width = Some(extent)
                        }
                    }
                }
            }
            let visible = width.unwrap_or_else(|| font.width(if crate::bidi::rtl_base(line) { line } else { line.trim_end_matches(' ') }));
            let origin = if stretch > 0. { 0. } else { layout.shift(visible) / font.k };
            if index != 0 || origin != 0. {
                self.out.push(values("Td", [origin - x, -step]))
            }
            x = origin;
            y -= step;
            self.line(if stretch > 0. { body } else { line }, stretch, native_space)?;
            if underline {
                let bottom = y - font.pt * 0.12;
                let end = x + visible / font.k + stretch * blanks as f64 * font.state.scale;
                strokes.extend([values("m", [x, bottom]), values("l", [end, bottom])])
            }
        }
        Ok(strokes)
    }
}
fn vector(matrix: Matrix, [x, y]: [f64; 2]) -> Option<(f64, f64)> {
    let [a, b, c, d, _, _] = matrix.0;
    Some(Matrix([a, b, c, d, 0., 0.]).invert()?.apply(x, y))
}
fn show_command(item: &Op) -> bool {
    matches!(item.op.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"")
}
fn draw(
    doc: &mut Document,
    index: usize,
    p: &Paragraph<'_>,
    text: &str,
    mut edit: PageEdit,
    remove: HashSet<usize>,
    max: usize,
) -> Result<LineEdit, EditError> {
    let first = &p.first.origin;
    let target = &p.last.origin;
    let mut matrix = Matrix(target.ctm);
    let tm = if first.ctm == target.ctm {
        first.tm
    } else {
        let reverse = matrix.invert().ok_or_else(|| invalid("the paragraph has a singular transform"))?;
        Matrix(first.tm).then(&Matrix(first.ctm)).then(&reverse).0
    };
    let offset = p.style.offset.unwrap_or_default();
    if offset.iter().any(|v| !v.is_finite()) {
        return Err(invalid("the paragraph can't be moved that far"));
    }
    let mut out = vec![simple("q")];
    out.extend(reveal_ops(p.source, p.lines, p.style, target.ctm)?);
    if offset != [0., 0.] {
        let (x, y) = vector(matrix, offset).ok_or_else(|| invalid("the paragraph is drawn in a space it can't be moved in"))?;
        let shift = Matrix([1., 0., 0., 1., x, y]);
        out.push(values("cm", shift.0));
        matrix = shift.then(&matrix)
    }
    let body: String = text
        .replace("\r\n", "\n")
        .chars()
        .map(|c| {
            if row_break(c) {
                '\n'
            } else if paragraph_separator(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let font = Lettering::new(doc, p, &mut edit.fonts, &body.replace('\n', " "), max)?;
    let layout = Layout::new(p, &font, edit.page.crop(doc), &body, offset)?;
    let rows = wrap(&body, layout.width + 0.5, |s| font.width(s));
    let gaps = p.gaps(&body, font.pt, font.k)?;
    let start = p.last.ops.first().copied().unwrap_or(target.bt_op);
    let split = (target.bt_op..start).any(|i| edit.ops.get(i).is_some_and(show_command) && !remove.contains(&i));
    let (at, restore) = if split { (start, &target.state) } else { (target.bt_op, &target.bt_state) };
    let widest = rows.iter().map(|(line, _, _)| font.width(line)).fold(layout.width, f64::max);
    let reach = crate::Reach { rect: p.source.rect, offset, width: widest, rows: rows.len(), pitch: font.lead * font.k, upright: p.upright };
    let lift = crate::revealed_under_paint(doc, index, p.source.invisible, reach.bounds(), &edit.ops, at);
    let blank = TextState::initial();
    out.extend(font.state.paint_ops(if lift { &blank } else { restore }, matrix.0));
    let mut state = font.state.clone();
    state.font = Some((font.show.clone(), font.pt));
    state.word_spacing = 0.;
    if let Some(rgb) = p.style.color {
        state.fill = vec![values("rg", rgb)]
    }
    out.push(simple("BT"));
    out.extend(state.ops());
    out.push(values("Tm", tm));
    let mut writer = Compose { out, letters: &font, current: font.show.clone(), tw: 0. };
    let strokes = writer.rows(&layout, &rows, &gaps, p.style.underline == Some(true))?;
    let mut commands = writer.out;
    commands.push(simple("ET"));
    if !strokes.is_empty() {
        commands.extend([simple("q"), values("cm", tm)]);
        for fill in &state.fill {
            let stroke = String::from_utf8_lossy(&fill.op).to_ascii_uppercase();
            commands.push(Op::new(&stroke, fill.operands.clone()))
        }
        commands.push(values("w", [font.pt * 0.06]));
        commands.extend(strokes);
        commands.extend([simple("S"), simple("Q")])
    }
    commands.push(simple("Q"));
    let overlay = crate::lift_on_top(lift, &mut commands);
    commands.extend(restore.ops());
    if split {
        commands.insert(0, simple("ET"));
        commands.extend(reopen_text_object(target.tlm, target.tm, restore.font.as_ref().map(|font| font.1), restore.scale))
    }
    let mut advances = dropped_advances(doc, &edit.ops, &edit.resources, &remove);
    let bytes = splice(&edit.data, &edit.ops, |i| {
        let keep = !remove.contains(&i);
        let mut patch = if i == at { std::mem::take(&mut commands) } else { vec![] };
        patch.extend(dropped_side_effects(&edit.ops, i, keep, split.then_some(start)));
        patch.extend(advances.remove(&i));
        (patch, keep)
    });
    let page = edit.page.clone();
    edit.apply(doc, bytes, !font.reuse)?;
    crate::draw_on_top(doc, &page, target.ctm, &overlay)?;
    Ok(LineEdit { substituted: font.substituted })
}

pub(crate) fn rewrite_block_from(
    doc: &mut Document,
    session: &TextSession,
    text: Option<&str>,
    style: &BlockStyle,
    max_glyphs: usize,
) -> Result<LineEdit, EditError> {
    if style.aligns.iter().any(Option::is_some) {
        return Err(invalid("selected-row alignment of existing paragraphs is not supported until it can be preserved across editing sessions"));
    }
    let source = session.source();
    let lines = &session.rows;
    let framed = alignment_frame(lines, &session.blocks, source, style, text.unwrap_or(&source.editor_text)).map(|[l, r]| BlockStyle {
        width: Some(r - l),
        offset: Some([l - source.rect[0], 0.]),
        ..style.clone()
    });
    let style = framed.as_ref().unwrap_or(style);
    let members: Vec<_> =
        source.lines.iter().map(|id| lines.get(*id).ok_or_else(|| invalid("a selected text line no longer exists"))).collect::<Result<_, _>>()?;
    let first = *members.first().ok_or_else(|| invalid("the paragraph has no source runs"))?;
    let last = members.last().copied().unwrap_or(first);
    let remove = targets(lines, &members)?;
    let upright = members.iter().all(|line| line.upright());
    let paragraph = Paragraph { source, lines, members, first, last, upright, style };
    let page = session.page();
    let leaf = page_dict(doc, page)?;
    if source.invisible {
        crate::check_on_top(doc, &leaf)?
    }
    stage(doc, |doc| {
        if let Some(body) = text
            && let Some(result) = rewrite_changed_words(doc, page, source, lines, body, style, max_glyphs)
        {
            return Ok(result);
        }
        let mut held = None;
        let mut owner = None;
        let empty = Dict::new();
        let faces = super::resource_dict(doc, &leaf.dict, b"Resources", &mut held)
            .and_then(|res| super::resource_dict(doc, res, b"Font", &mut owner))
            .unwrap_or(&empty);
        if paragraph.styled(doc, faces, text)? {
            if style.align == Some(Align::Justify) {
                return Err(invalid("justification of mixed-style existing paragraphs is not supported"));
            }
            return rewrite_styled_block(doc, page, source, lines, text, style, max_glyphs);
        }
        let edit = PageEdit::open(doc, leaf)?;
        draw(doc, page, &paragraph, text.unwrap_or(&source.text), edit, remove, max_glyphs)
    })
}
pub(crate) fn cover_box([l, b, r, t]: [f64; 4], between: Option<[f64; 2]>) -> [f64; 4] {
    let inset = ((t - b).abs() / 10.).clamp(0.5, 2.);
    let mut area = [l - inset, b - inset, r + inset, t + inset];
    if let Some([start, end]) = between {
        area[0] = area[0].max(start).min(l);
        area[2] = area[2].min(end).max(r)
    }
    area
}
pub(crate) fn reveal_ops(block: &TextBlock, lines: &[TextLine], style: &BlockStyle, ctm: [f64; 6]) -> Result<Vec<Op>, EditError> {
    let mut commands = vec![];
    if !block.invisible {
        return Ok(commands);
    }
    if let Some(rgb) = style.cover {
        if !rgb.into_iter().all(|n| (0.0..=1.0).contains(&n)) {
            return Err(invalid("the cover colour must be RGB values from 0 to 1"));
        }
        let inverse = Matrix(ctm).invert().ok_or_else(|| invalid("the paragraph is drawn in a space it can't be covered in"))?;
        commands.extend([simple("q"), values("rg", rgb)]);
        for row in block.lines.iter().filter_map(|i| lines.get(*i)) {
            let [l, b, r, t] = cover_box(row.rect, style.cover_between);
            for (name, x, y) in [("m", l, b), ("l", r, b), ("l", r, t), ("l", l, t)] {
                let (a, b) = inverse.apply(x, y);
                if !a.is_finite() || !b.is_finite() {
                    return Err(invalid("the paragraph's area can't be covered"));
                }
                commands.push(values(name, [a, b]))
            }
            commands.push(simple("h"))
        }
        commands.extend([simple("f"), simple("Q")])
    }
    commands.push(Op::new("Tr", vec![Object::Int(0)]));
    Ok(commands)
}
pub(crate) fn selectable_blocks(
    doc: &Document,
    page: usize,
    excluded: &BTreeSet<craft_pdf::cos::ObjRef>,
) -> Result<Vec<(usize, TextBlock)>, EditError> {
    let lines = text_lines(doc, page)?;
    let blocked: HashSet<_> = content_streams(doc, &page_dict(doc, page)?.dict)?
        .into_iter()
        .enumerate()
        .filter_map(|(idx, input)| excluded.contains(&input.entry.as_ref()?).then_some(idx))
        .collect();
    Ok(group_blocks(&lines)
        .into_iter()
        .enumerate()
        .filter(|(_, block)| block.lines.iter().filter_map(|i| lines.get(*i)).all(|line| !blocked.contains(&line.stream)))
        .collect())
}
fn vertical_encoding(doc: &Document, font: &Dict) -> Result<bool, EditError> {
    if font.name(b"Subtype") != Some(b"Type0") {
        return Ok(false);
    }
    let mut cursor = font.get(b"Encoding").cloned();
    let mut path = HashSet::new();
    let mut allowance = 8usize << 20;
    let bad_mode = || invalid("the text writing mode is invalid");
    for _ in 0..8 {
        let Some(item) = cursor.take() else { return Ok(false) };
        if let Object::Ref(id) = &item
            && !path.insert(*id)
        {
            return Err(invalid("the text encoding is cyclic"));
        }
        let resolved = doc.resolve(&item);
        let stream = match resolved.as_ref() {
            Object::Name(name) => return Ok(name.ends_with(b"-V")),
            Object::Stream(stream) => stream,
            _ => return Err(invalid("the text encoding is invalid")),
        };
        if let Some(mode) = stream.dict.get(b"WMode") {
            match doc.resolve(mode).as_int() {
                Some(1) => return Ok(true),
                Some(0) => {}
                _ => return Err(bad_mode()),
            }
        }
        let bytes = stream.decoded_within(allowance).map_err(|_| invalid("the text encoding cannot be decoded within its size limit"))?;
        allowance = allowance.saturating_sub(bytes.len());
        cursor = stream.dict.get(b"UseCMap").cloned();
        for op in parse(&bytes).ops.into_iter().rev() {
            if op.is("def") && op.name(0) == Some(b"WMode") {
                return match op.num(1) {
                    Some(1.) => Ok(true),
                    Some(0.) => Ok(false),
                    _ => Err(bad_mode()),
                };
            }
            if cursor.is_none() && op.is("usecmap") {
                cursor = op.operands.into_iter().next()
            }
        }
    }
    Err(invalid("the text encoding is nested too deeply"))
}
pub(super) fn vertical_advance(doc: &Document, font: &Dict) -> Result<Option<f64>, EditError> {
    if !vertical_encoding(doc, font)? {
        return Ok(None);
    }
    let advance = || {
        let children = doc.resolve(font.get(b"DescendantFonts")?);
        let child = doc.resolve(children.as_array()?.first()?);
        let metrics = doc.resolve(child.as_dict()?.get(b"DW2")?);
        doc.resolve(metrics.as_array()?.get(1)?).as_f64()
    };
    Ok(Some(advance().filter(|x| x.is_finite()).unwrap_or(-1000.) / 1000.))
}
pub(crate) fn paragraph_ops(doc: &Document, page: usize, indexes: &[usize], editable: bool) -> Result<BTreeSet<usize>, EditError> {
    let mut ids = BTreeSet::new();
    if !indexes.is_empty() {
        let lines = text_lines(doc, page)?;
        let groups = group_blocks(&lines);
        for index in indexes.iter().copied().collect::<BTreeSet<_>>() {
            let block = groups.get(index).ok_or_else(|| invalid("a selected paragraph no longer exists"))?;
            for &id in &block.lines {
                let row = lines.get(id).ok_or_else(|| invalid("a selected text line no longer exists"))?;
                if editable {
                    row.ensure_editable()?
                }
                ids.extend(&row.ops)
            }
        }
    }
    Ok(ids)
}
pub(crate) fn show_starts(doc: &Document, ops: &[Op], resources: &Dict) -> Result<HashMap<usize, (Matrix, i64)>, EditError> {
    let mut starts = HashMap::new();
    for run in interpret(doc, ops, resources, &mut HashMap::new(), &mut Carry::new(), None, None)? {
        starts.insert(run.op, (run.tm, run.state.render_mode));
    }
    Ok(starts)
}
const IN_OWN_CLIP: [&str; 40] = [
    "BT", "ET", "Tj", "TJ", "'", "\"", "Tf", "Tc", "Tw", "Tz", "TL", "Ts", "Tr", "Td", "TD", "Tm", "T*", "g", "G", "rg", "RG", "k", "K", "cs", "CS",
    "sc", "SC", "scn", "SCN", "gs", "w", "J", "j", "M", "d", "ri", "i", "BMC", "BDC", "EMC",
];

// Recognize only an isolated rectangular clip whose entire painted contents
// are selected. A clip shared with a neighbour must remain fixed.
fn clip_end(ops: &[Op], open: usize, selected: &BTreeSet<usize>) -> Option<usize> {
    let mut it = ops.iter().enumerate().skip(open + 1).skip_while(|(_, op)| op.is("cm"));
    if !it.next()?.1.is("re") || !matches!(it.next()?.1.op.as_slice(), b"W" | b"W*") || !it.next()?.1.is("n") {
        return None;
    }
    let mut levels = 0;
    let mut text = false;
    for (index, cmd) in it {
        match cmd.op.as_slice() {
            b"q" if levels < 64 => levels += 1,
            b"Q" if levels == 0 => return text.then_some(index),
            b"Q" => levels -= 1,
            b"cm" if levels > 0 => {}
            _ if show_command(cmd) => {
                if !selected.contains(&index) {
                    return None;
                }
                text = true
            }
            _ if IN_OWN_CLIP.iter().any(|name| cmd.is(name)) => {}
            _ => return None,
        }
    }
    None
}
fn small(args: &[f64]) -> bool {
    args.iter().all(|x| x.abs() <= 1e12)
}
fn move_clips(edit: &PageEdit, mut selected: BTreeSet<usize>, offset: [f64; 2], patches: &mut HashMap<usize, Vec<Op>>) -> BTreeSet<usize> {
    let mut transform = Matrix::IDENTITY;
    let mut stack = vec![];
    let limit = first_op_after_damage(&edit.streams, &edit.data, &edit.ops);
    let ops = edit.ops.get(..limit).unwrap_or(&edit.ops);
    for (idx, cmd) in ops.iter().enumerate() {
        match cmd.op.as_slice() {
            b"cm" => {
                if let Some(args) = cmd.nums() {
                    transform = Matrix(args).then(&transform)
                }
            }
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    transform = saved
                }
            }
            b"q" => {
                if stack.len() >= 1024 {
                    break;
                }
                stack.push(transform);
                let Some(end) = clip_end(ops, idx, &selected) else { continue };
                let Some((dx, dy)) = vector(transform, offset) else { continue };
                if !small(&[dx, dy]) {
                    continue;
                }
                let translation = |x, y| Op::new("cm", [1., 0., 0., 1., x, y].into_iter().map(Object::Real).collect());
                if let Some([1., 0., 0., 1., x, y]) = ops.get(idx + 1).filter(|op| op.is("cm")).and_then(Op::nums) {
                    patches.insert(idx + 1, vec![translation(x + dx, y + dy)]);
                } else {
                    patches.insert(idx, vec![cmd.clone(), translation(dx, dy)]);
                }
                for id in idx..end {
                    selected.remove(&id);
                }
            }
            _ => {}
        }
    }
    selected
}
fn move_run(run: &super::interp::Shown, original: &Op, offset: [f64; 2]) -> Result<Vec<Op>, EditError> {
    let state = &run.state;
    let (x, y) = vector(run.tm.then(&state.ctm), offset).ok_or_else(|| invalid("a selected paragraph has no area"))?;
    let unit = state.size * state.scale;
    if x != 0. && unit.abs() <= 1e-12 {
        return Err(invalid("a selected paragraph has no horizontal advance"));
    }
    let shift = if x == 0. { 0. } else { -1000. * x / unit };
    let up = state.rise + y;
    if !small(&[x, y, shift, up]) {
        return Err(invalid("the paragraph move is too large"));
    }
    if original.is("\"") && (original.num(0).is_none() || original.num(1).is_none()) {
        return Err(invalid("a text operation has invalid spacing"));
    }
    let mut replacement = show_side_effects(original);
    let glyphs = if replacement.is_empty() {
        original.clone()
    } else {
        let body = original.operands.last().ok_or_else(|| invalid("a text operation has no string"))?;
        Op::new("Tj", vec![body.clone()])
    };
    let lift = |rise| Op::new("Ts", vec![Object::Real(rise)]);
    let adjust = |dx| Op::new("TJ", vec![Object::Array(vec![Object::Real(dx)])]);
    if y != 0. {
        replacement.push(lift(up))
    }
    if shift != 0. {
        replacement.push(adjust(shift))
    }
    replacement.push(glyphs);
    if shift != 0. {
        replacement.push(adjust(-shift))
    }
    if y != 0. {
        replacement.push(lift(state.rise))
    }
    Ok(replacement)
}
pub(crate) fn translate_blocks(doc: &mut Document, page: usize, indexes: &[usize], offset: [f64; 2]) -> Result<(), EditError> {
    if indexes.is_empty() {
        return Ok(());
    }
    let selected = paragraph_ops(doc, page, indexes, true)?;
    let edit = PageEdit::open(doc, page_dict(doc, page)?)?;
    let mut patches = HashMap::new();
    let mut pending = move_clips(&edit, selected.clone(), offset, &mut patches);
    let mut checked = HashSet::new();
    for run in interpret(doc, &edit.ops, &edit.resources, &mut HashMap::new(), &mut Carry::new(), None, None)? {
        if !selected.contains(&run.op) {
            continue;
        }
        if !matches!(run.state.render_mode, 0..=3) {
            return Err(invalid("text used as a clipping path cannot be moved in a group"));
        }
        if checked.insert(run.font.clone()) {
            let mut owner = None;
            let font = super::resource_dict(doc, &edit.fonts, &run.font, &mut owner).ok_or_else(|| invalid("a selected paragraph has no font"))?;
            if vertical_encoding(doc, font)? {
                return Err(invalid("vertical text cannot be moved in a group"));
            }
        }
        if pending.remove(&run.op) {
            let original = edit.ops.get(run.op).ok_or_else(|| invalid("a selected text operation is missing"))?;
            patches.insert(run.op, move_run(&run, original, offset)?);
        }
    }
    if !pending.is_empty() {
        return Err(invalid("a selected text operation cannot be moved"));
    }
    let content = splice(&edit.data, &edit.ops, |idx| match patches.remove(&idx) {
        Some(ops) => (ops, false),
        None => (vec![], true),
    });
    edit.apply(doc, content, false)
}
