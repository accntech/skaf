//! Resolve runs and shape one paragraph into a single set of editing positions.
#[path = "paragraph_breaks.rs"]
mod breaks;
#[path = "paragraph_label.rs"]
mod label;
#[path = "paragraph_objects.rs"]
mod objects;

use super::{
    ParaLayout,
    bidi::{Dir, bidi_levels},
    builder::{Builder, left_out},
    grid::{auto_space, snap_chars},
    justify::hyphenation_points,
    lines::break_lines,
    model::{ClKind, Cluster, Enclosed, ParaEnv, RubyLayout},
    proof::{ProofRun, layout_issues},
};
use skaf_docs_fonts::{FontDb, ShapeContext};
use skaf_docs_model::{
    CharProps, InlineObject, Paragraph,
    para::{COLUMN_BREAK, LINE_BREAK, OBJ, PAGE_BREAK},
    resolve::{ResolvedChar, ResolvedPara},
};
use std::{ops::Range, sync::Arc};

#[cfg(test)]
pub(crate) use breaks::glue_objects;
pub(crate) use breaks::word_widths;

struct Settings<'a, 'style> {
    p: &'a Paragraph,
    env: &'a ParaEnv<'a>,
    resolved: &'style ResolvedPara,
}

impl Settings<'_, '_> {
    fn run(&self, direct: &CharProps) -> Arc<ResolvedChar> {
        Arc::new(self.env.doc.styles.resolve_char_in(
            self.p.props.style.as_deref(),
            self.env.table.and_then(crate::para::CellText::character),
            direct,
        ))
    }

    fn available(&self, minimum: f32) -> f32 {
        let p = self.resolved;
        (self.env.width - p.indent_left.max(0.) - p.indent_right.max(0.)).max(minimum)
    }

    fn hidden(&self, style: &ResolvedChar) -> bool {
        left_out(self.env.doc, style, self.env.show_hidden, self.env.hide_deleted)
    }

    fn joining_text(&self) -> Option<String> {
        let text = &self.p.text;
        if text.is_ascii() || !text.chars().any(skaf_docs_fonts::joins_cursively) {
            return None;
        }
        let mut result = String::with_capacity(text.len());
        for (range, props) in self.p.run_ranges() {
            if let Some(slice) = text.get(range).filter(|_| !self.hidden(&self.run(props))) {
                result.push_str(slice);
            }
        }
        Some(result)
    }

    fn place_grid_and_spacing(&self, b: &mut Builder) -> Vec<(usize, f32)> {
        let rp = self.resolved;
        let text = &self.p.text;
        if rp.snap_to_grid {
            snap_chars(b, text, &self.env.grid);
            if self.env.grid.all_characters() {
                return Vec::new();
            }
        }
        let mut fonts = Vec::new();
        if (rp.auto_space_de || rp.auto_space_dn) && !text.is_ascii() {
            for (range, direct) in self.p.run_ranges() {
                let style = self.run(direct);
                let face = super::chars::east_asian_font(self.env.doc, &style)
                    .map(|family| skaf_docs_fonts::word::resolve_in(b.db, family, style.bold, style.italic))
                    .filter(|selected| !selected.substituted)
                    .map(|selected| selected.face);
                fonts.push((range.end, face));
            }
        }
        auto_space(b, text, rp.auto_space_de, rp.auto_space_dn, |offset, ch| {
            let run = fonts.partition_point(|&(end, _)| end <= offset);
            fonts.get(run).and_then(|(_, face)| face.as_ref()).is_some_and(|face| !face.covers(ch))
        })
    }
}

fn paragraph_style(p: &Paragraph, env: &ParaEnv) -> ResolvedPara {
    use skaf_docs_model::{COMPAT_MODE_CURRENT, props::LineSpacing, resolve::LINE_UNIT};
    let doc = env.doc;
    let mut style = doc.styles.resolve_para_in(&p.props, env.table.and_then(crate::para::CellText::paragraph));
    if env.table.is_some() && doc.settings.effective_compat_mode() < COMPAT_MODE_CURRENT {
        style.widow_control = false;
    }
    if let Some(factor) = env.read_line_spacing.filter(|s| (1. ..=2.).contains(s)) {
        style.line_spacing = LineSpacing::Multiple(factor);
    }
    if style.indent_chars.iter().any(|&units| units != 0.) {
        let lookup = Settings { p, env, resolved: &style };
        let em = lookup.run(&p.mark).size;
        style.set_char_unit(em);
    }
    if style.space_lines.iter().any(|&units| units != 0.) {
        style.set_line_unit(env.grid.baseline_pitch().unwrap_or(LINE_UNIT));
    }
    let direct = &p.props;
    let explicit = [
        direct.indent_left.is_some() || direct.indent_left_chars.is_some_and(|n| n != 0.),
        direct.indent_first.is_some() || direct.indent_first_chars.is_some_and(|n| n != 0.),
    ];
    if let Some((_, item)) = &env.label {
        let inherited = if direct.numbering.is_none() {
            let (left, first) = doc.styles.indents_over_list(direct.style.as_deref().unwrap_or("Normal"));
            [left, first]
        } else {
            [false, false]
        };
        if !explicit[0] && !inherited[0] {
            style.indent_left = item.indent
        }
        if !explicit[1] && !inherited[1] {
            style.indent_first = -item.hanging
        }
    } else if direct.numbering.is_some_and(|value| value.num() == 0) {
        if !explicit[0] {
            style.indent_left = 0.
        }
        if !explicit[1] {
            style.indent_first = 0.
        }
    }
    if p.text.is_empty() && p.section.is_some() {
        (style.shading, style.borders) = (None, None);
    }
    if doc.settings.odf.is_some() {
        add_padding(&mut style);
    }
    style
}

fn add_padding(style: &mut ResolvedPara) {
    let [top, left, bottom, right] = style.padding;
    let [start, end] = if style.bidi { [right, left] } else { [left, right] };
    style.space_before += top;
    style.space_after += bottom;
    style.indent_left += start;
    style.indent_right += end;
}

#[derive(Clone, Copy)]
struct ObjectSlot {
    start: usize,
    end: usize,
    style: u32,
    glyph: u32,
}

impl ObjectSlot {
    fn cluster(self, kind: ClKind, width: f32, above: f32, below: f32) -> Cluster {
        let Self { start, end, style, glyph } = self;
        Cluster {
            kind,
            start,
            end,
            style,
            g0: glyph,
            g1: glyph,
            adv: width,
            obj_h: above,
            obj_d: below,
            font_notice: 0,
            kern: 0.,
            run_h: 0.,
            break_after: false,
            dot: false,
        }
    }
}

#[derive(Default)]
struct Anchors {
    page_fields: bool,
    notes: Vec<(usize, u32)>,
    maths: Vec<(usize, Arc<crate::math::MathLayout>)>,
    boxes: Vec<usize>,
    text_shapes: Vec<usize>,
    enclosing: Vec<(usize, Enclosed)>,
    reading: Vec<RubyLayout>,
    displays: Vec<(usize, skaf_docs_model::math::MathJc)>,
    tabs: Vec<(usize, skaf_docs_model::para::PTabAlign, skaf_docs_model::para::PTabBase, skaf_docs_model::props::TabLeader)>,
}

struct ParagraphRun<'a> {
    engine: Builder<'a>,
    anchors: Anchors,
    next_object: usize,
    equation_no: u32,
    math_props: skaf_docs_model::math::MathProps,
    proof: Vec<ProofRun>,
    omitted: Vec<Range<usize>>,
    silent: Vec<Range<usize>>,
    drop: Option<(usize, u8, f32)>,
    drop_width: f32,
    before: usize,
    joined_start: usize,
}

impl<'a> ParagraphRun<'a> {
    fn new(settings: &Settings<'a, '_>, db: &'a FontDb) -> Self {
        let env = settings.env;
        let engine = Builder {
            db,
            env,
            formats: Default::default(),
            glyphs: Vec::new(),
            clusters: Vec::new(),
            levels: bidi_levels(&settings.p.text, settings.resolved.bidi),
            shown: Vec::new(),
            substituted: Vec::new(),
            font_notices: Default::default(),
        };
        Self {
            engine,
            anchors: Anchors::default(),
            next_object: 0,
            equation_no: env.eq_number,
            math_props: env.doc.settings.math.clone().unwrap_or_default(),
            proof: Vec::new(),
            omitted: Vec::new(),
            silent: Vec::new(),
            drop: None,
            drop_width: 0.,
            before: 0,
            joined_start: 0,
        }
    }

    fn append(&mut self, settings: &Settings, range: Range<usize>, props: &CharProps, joined: Option<&str>) {
        let rc = settings.run(props);
        self.proof.push(ProofRun::of(range.clone(), &rc));
        let Some(text) = settings.p.text.get(range.clone()) else { return };
        if settings.hidden(&rc) {
            self.store_omitted(settings, &rc, range, text);
        } else {
            self.store_visible(settings, &rc, props, range.start, text, joined);
        }
    }

    fn add(&mut self, slot: ObjectSlot, kind: ClKind) {
        self.engine.clusters.push(slot.cluster(kind, 0., 0., 0.));
    }

    fn store_omitted(&mut self, settings: &Settings, rc: &Arc<ResolvedChar>, range: Range<usize>, text: &str) {
        if let Some(previous) = self.omitted.last_mut().filter(|previous| previous.end == range.start) {
            previous.end = range.end;
        } else {
            self.omitted.push(range.clone());
        }
        let style = self.engine.style(rc, None, false, false);
        let glyph = self.engine.glyphs.len() as u32;
        let show_note = !settings.env.hide_deleted.hides(settings.env.doc, rc.del);
        for (index, ch) in text.char_indices() {
            if ch == OBJ {
                let object = settings.p.objects.get(self.next_object);
                if show_note && let Some(InlineObject::NoteRef { id, .. }) = object {
                    self.anchors.notes.push((self.engine.clusters.len(), *id));
                }
                self.next_object += 1;
            }
            let start = range.start + index;
            self.add(ObjectSlot { start, end: start + ch.len_utf8(), style, glyph }, ClKind::Marker);
        }
    }

    fn store_visible(&mut self, settings: &Settings, rc: &Arc<ResolvedChar>, direct: &CharProps, start: usize, text: &str, joined: Option<&str>) {
        let context_start = self.before;
        if joined.is_some() {
            self.before = self.before.saturating_add(text.len())
        }
        let mut segment = if start == 0 { self.drop_initial(settings, rc, text) } else { 0 };
        if segment != 0 {
            self.joined_start = context_start.saturating_add(segment);
        }
        let mut prior = if segment == 0 {
            joined.and_then(|joined| joined.get(self.joined_start.min(context_start)..context_start)).unwrap_or_default()
        } else {
            ""
        };
        for (i, ch) in text.char_indices().filter(|&(_, ch)| token(ch)) {
            if i < segment {
                continue;
            }
            self.shape(&text[segment..i], start + segment, rc, ShapeContext::new(prior, ""));
            segment = i + ch.len_utf8();
            prior = "";
            let slot = ObjectSlot {
                start: start + i,
                end: start + segment,
                style: self.engine.style(rc, None, false, false),
                glyph: self.engine.glyphs.len() as u32,
            };
            let kind = match ch {
                '\t' => ClKind::Tab,
                LINE_BREAK | '\r' => ClKind::LineBreak,
                PAGE_BREAK if settings.env.table.is_some() => ClKind::Marker,
                PAGE_BREAK => ClKind::PageBreak,
                COLUMN_BREAK => ClKind::ColumnBreak,
                _ => {
                    let id = self.next_object;
                    self.next_object += 1;
                    self.place_object(settings, id, slot, rc, direct);
                    continue;
                }
            };
            self.add(slot, kind);
        }
        let after = joined.and_then(|joining| joining.get(self.before..)).unwrap_or_default();
        self.shape(&text[segment..], start + segment, rc, ShapeContext::new(prior, after));
    }

    fn shape(&mut self, text: &str, at: usize, style: &Arc<ResolvedChar>, join: ShapeContext) {
        self.engine.shape_around(text, at, style, None, Dir::Para, join);
    }

    fn drop_initial(&mut self, settings: &Settings, rc: &Arc<ResolvedChar>, text: &str) -> usize {
        let style = settings.resolved;
        let Some(first) = settings.p.text.chars().next().filter(|&ch| !token(ch) && ch != ' ') else { return 0 };
        let last = first.len_utf8();
        if style.drop_cap == 0 || settings.p.text.len() <= last {
            return 0;
        }
        let Some(letter) = text.get(..last) else { return 0 };
        let mut enlarged = rc.as_ref().clone();
        let line_height = (rc.size * 1.2).max(1.);
        let height = rc.size * 0.7 + (f32::from(style.drop_cap) - 1.) * line_height;
        enlarged.size = (height / 0.7).min(1000.).max(rc.size);
        if let Some(name) = &style.drop_cap_font {
            enlarged.font.clone_from(name);
            enlarged.font_cs.clone_from(name);
            enlarged.font_ea = Some(name.clone());
            enlarged.font_ea_theme = None;
        }
        let begin = self.engine.clusters.len();
        self.engine.shape(letter, 0, &Arc::new(enlarged), None);
        let drawn = &mut self.engine.clusters[begin..];
        let width: f32 = drawn.iter_mut().map(|c| std::mem::take(&mut c.adv)).sum();
        let indent = if style.drop_cap_margin { 0. } else { width + style.drop_cap_distance };
        self.drop = Some((drawn.len(), style.drop_cap, indent));
        self.drop_width = width;
        last
    }
}

fn token(ch: char) -> bool {
    matches!(ch, OBJ | LINE_BREAK | PAGE_BREAK | COLUMN_BREAK | '\t' | '\r')
}

pub fn layout_para(p: &Paragraph, env: &ParaEnv) -> ParaLayout {
    #[cfg(test)]
    let fonts = crate::test_fonts();
    #[cfg(not(test))]
    let fonts = FontDb::global();
    layout_para_in(p, env, fonts)
}

pub(crate) fn layout_para_in(p: &Paragraph, env: &ParaEnv, db: &FontDb) -> ParaLayout {
    let rp = paragraph_style(p, env);
    let settings = Settings { p, env, resolved: &rp };
    let mut staging = ParagraphRun::new(&settings, db);
    let mark = settings.run(&p.mark);
    let marker_style = staging.engine.style(&mark, None, false, false);
    let adjoining = settings.joining_text();
    for (range, properties) in p.run_ranges() {
        staging.append(&settings, range, properties, adjoining.as_deref());
    }
    let auto_space = settings.place_grid_and_spacing(&mut staging.engine);
    let input = breaks::VisibleText::new(&p.text, &staging.omitted, &staging.silent);
    input.mark(&mut staging.engine, &rp, &p.text);
    let label = label::shape(&settings, &mut staging.engine, marker_style);
    let joined = breaks::interior_boundaries(&p.text, &staging.engine.clusters);
    let ParagraphRun { engine, anchors, proof, omitted, drop: cap, drop_width, .. } = staging;
    let issues = layout_issues(p, &proof, env);
    let mut result = ParaLayout {
        rp,
        height: 0.,
        text_len: p.text.len(),
        glyphs: engine.glyphs,
        clusters: engine.clusters,
        styles: engine.formats.records,
        label,
        lines: Vec::new(),
        joined_cluster_starts: joined,
        substituted: engine.substituted,
        font_notices: engine.font_notices.sets,
        notes: anchors.notes,
        has_page_fields: anchors.page_fields,
        issues,
        drop_cap: cap,
        drop_cap_w: drop_width,
        maths: anchors.maths,
        check_boxes: anchors.boxes,
        text_objects: anchors.text_shapes,
        enclosures: anchors.enclosing,
        rubies: anchors.reading,
        displays: anchors.displays,
        ptabs: anchors.tabs,
        bidi_levels: engine.levels,
        shown: engine.shown,
        hyph_after: Vec::new(),
        auto_space,
        left_out: vec![],
        joined: env.joined,
        row_est: 0.,
    };
    let doc = env.doc;
    let auto = doc.settings.auto_hyphenation && !result.rp.suppress_hyphens;
    result.hyph_after = hyphenation_points(input.text(), |offset| input.source_offset(offset), &result, auto, doc.settings.hyphenate_caps, &proof);
    result.left_out = omitted;
    breaks::protect_clusters(&mut result);
    break_lines(&mut result, env, marker_style, env.label.as_ref().map(|item| &item.1), &p.text);
    let invisible_mark = env.hide_deleted.hides(doc, mark.del) || mark.hidden && (mark.spec_vanish || !env.show_hidden);
    if invisible_mark && (p.text.is_empty() || result.left_out.first() == Some(&(0..p.text.len()))) {
        collapse(&mut result);
    }
    result
}

fn collapse(output: &mut ParaLayout) {
    for line in &mut output.lines {
        (line.top, line.baseline, line.height) = (0., 0., 0.);
    }
    output.height = 0.;
    output.label.take();
    let style = &mut output.rp;
    (style.space_before, style.space_after, style.borders, style.shading) = (0., 0., None, None);
    output.substituted.clear();
    output.font_notices.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odf_padding_stays_on_the_requested_physical_side() {
        let doc = skaf_docs_model::Document::new();
        let original = doc.styles.resolve_para(&Default::default());
        for rtl in [false, true] {
            let mut props = original.clone();
            props.bidi = rtl;
            props.padding = [1., 11., 4., 3.];
            add_padding(&mut props);
            let (before, after) = original.visual_indents();
            assert_eq!(props.visual_indents(), (before + 11., after + 3.));
            assert_eq!(props.space_before - original.space_before, 1.);
            assert_eq!(props.space_after - original.space_after, 4.);
        }
    }
}
