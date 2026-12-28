//! Select fonts, shape drawing runs, and retain their original text positions.
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use font_store::{FontDb, ShapeContext, word};

use super::bidi::{self, Dir};
use super::chars::{
    SegKey, caps_expands, context_digit_dirs, draws_something, is_khmer, is_mark, ligature_features, lookup_family_in, lookup_script_family_in,
    remap_range, reported_font_name, thai_run_face_in, upper_char,
};
use super::grid;
use super::model::{ClKind, Cluster, Enclosed, Glyph, ParaEnv, RubyLayout, StyleRun, SymbolRun};
use super::{Arc, Document, FaceRef, NumeralMode, OBJ, ResolvedChar, RubyAlign, SOFT_HYPHEN};
use crate::substituted::{FontNoticeIndex, FontNotices};

pub(super) struct Builder<'a> {
    pub(super) env: &'a ParaEnv<'a>,
    pub(super) db: &'a FontDb,
    pub(super) formats: StyleCache,
    pub(super) glyphs: Vec<Glyph>,
    pub(super) clusters: Vec<Cluster>,
    pub(super) levels: Vec<u8>,
    pub(super) shown: Vec<(usize, String, Vec<std::ops::Range<usize>>)>,
    pub(super) substituted: Vec<(String, FaceRef)>,
    pub(super) font_notices: FontNoticeIndex,
}

/// A paragraph owns every formatting record referenced by its cluster list.
#[derive(Default)]
pub(super) struct StyleCache {
    pub(super) records: Vec<StyleRun>,
    by_hash: HashMap<u64, VecDeque<(u32, bool, bool)>>,
}

impl StyleCache {
    const CANDIDATES: usize = 64;

    fn remember(bucket: &mut VecDeque<(u32, bool, bool)>, entry: (u32, bool, bool)) {
        if bucket.len() == Self::CANDIDATES {
            bucket.pop_front();
        }
        bucket.push_back(entry);
    }
}

type MetricNotice = Option<(&'static str, FaceRef)>;

#[derive(Clone, Default)]
struct FontProblem<'a> {
    name: Option<&'a str>,
    metric: MetricNotice,
}

impl<'a> FontProblem<'a> {
    fn resolve(db: &FontDb, name: &'a str, lookup: &str, font: &word::Resolved) -> Self {
        if !font.substituted && lookup.eq_ignore_ascii_case(name) {
            return Self::default();
        }
        let core = if name.contains(';') {
            if name == lookup { font.substituted_core } else { word::resolve_in(db, name, false, false).substituted_core }
        } else {
            word::core_metric_font(name)
        };
        let metric = core.filter(|name| !word::metric_compatible(name, &font.face.family)).map(|name| (name, font.face.clone()));
        Self { name: Some(name), metric }
    }
}

struct RequestedFonts<'a> {
    roman: FontProblem<'a>,
    script: FontProblem<'a>,
    cjk: FontProblem<'a>,
    explicit_cjk: bool,
}

impl RequestedFonts<'_> {
    fn classify(&self, source: &str, script: bool, in_cjk: bool) -> [Option<&FontProblem<'_>>; 2] {
        if self.roman.name.is_none() && self.script.name.is_none() && self.cjk.name.is_none() {
            return [None, None];
        }
        let (visible, roman, cjk) = source.chars().fold((false, false, false), |(visible, roman, cjk), ch| {
            let has_ink = draws_something(ch);
            let asian = grid::east_asian(ch);
            (visible || has_ink, roman || has_ink && !asian, cjk || asian)
        });
        if !visible {
            return [None, None];
        }
        if script { [Some(&self.script), None] } else { [(roman || !self.explicit_cjk && !in_cjk).then_some(&self.roman), cjk.then_some(&self.cjk)] }
    }
}

struct SegmentInput<'a> {
    text: &'a str,
    rc: &'a ResolvedChar,
    rc_cs: Option<&'a Arc<ResolvedChar>>,
    primary: &'a FaceRef,
    primary_cs: Option<&'a FaceRef>,
    primary_ea: Option<&'a FaceRef>,
    run_face: Option<FaceRef>,
    ea_face: Option<FaceRef>,
    sym: Option<&'a SymbolRun<'a>>,
    levels: &'a [u8],
    lbase: usize,
    context: &'a [bool],
}

pub(crate) fn draws_all(face: &FaceRef, cluster: &str) -> bool {
    let draw = font_store::shape(face, cluster, &[], std::convert::identity);
    let [first, rest @ ..] = draw.as_slice() else { return false };
    first.gid != 0 && !rest.iter().any(|glyph| glyph.gid == 0)
}

pub(crate) fn cluster_face(cluster: &str, current: FaceRef, run: Option<FaceRef>, primary: FaceRef, bold: bool, italic: bool) -> Option<FaceRef> {
    cluster_face_in(FontDb::global(), cluster, &current, run.as_ref(), &primary, (bold, italic))
}

fn cluster_face_in(
    db: &FontDb,
    cluster: &str,
    current: &FaceRef,
    run: Option<&FaceRef>,
    primary: &FaceRef,
    (bold, italic): (bool, bool),
) -> Option<FaceRef> {
    for alternative in run.into_iter().chain([primary]) {
        if alternative.id() != current.id() && draws_all(alternative, cluster) {
            return Some(alternative.clone());
        }
    }
    let ink = cluster.chars().filter(|&ch| draws_something(ch)).collect::<Vec<_>>();
    db.fallback_for_run(&ink, primary.id(), bold, italic).map(|face| FaceRef::of(&face))
}

impl SegmentInput<'_> {
    fn show(&self, db: &FontDb, ch: char) -> char {
        self.sym.map_or(ch, |symbol| symbol.show(db, ch))
    }

    fn font(&self, complex: bool) -> &FaceRef {
        if complex { self.primary_cs.unwrap_or(self.primary) } else { self.primary }
    }

    fn face_for(&self, db: &FontDb, before: Option<&SegKey>, original: char, drawn: char, script: bool) -> Option<FaceRef> {
        let primary = self.font(script);
        if !script
            && grid::east_asian(original)
            && let Some(cjk) = self.primary_ea.filter(|face| face.covers(original))
        {
            return Some(cjk.clone());
        }
        let control = original.is_control() || original == SOFT_HYPHEN;
        if !control && let Some(preferred) = self.run_face.as_ref().filter(|face| face.covers(drawn)) {
            return Some(preferred.clone());
        }
        if primary.covers(drawn) || original.is_whitespace() || control {
            return None;
        }
        if let Some(previous) = before.and_then(|key| key.face.as_ref()).filter(|face| face.covers(drawn)) {
            return Some(previous.clone());
        }
        if !script
            && crate::kinsoku::is_east_asian(original)
            && let Some(face) = &self.ea_face
        {
            return Some(face.clone());
        }
        let (bold, italic) = self.emphasis(script);
        db.fallback_styled(drawn, primary.id(), bold, italic).map(|face| FaceRef::of(&face))
    }

    fn emphasis(&self, script: bool) -> (bool, bool) {
        if script { (self.rc.bold_cs, self.rc.italic_cs) } else { (self.rc.bold, self.rc.italic) }
    }
}

#[derive(Default)]
struct SegmentBuffer {
    runs: Vec<(usize, usize, SegKey)>,
    active: Option<SegKey>,
    start: usize,
    base: Option<(usize, char)>,
    matched: Option<(usize, bool)>,
}

impl SegmentBuffer {
    fn enter(&mut self, after: usize, next: SegKey) {
        match self.active.take() {
            Some(before) if before.same(&next) => self.active = Some(before),
            Some(before) => {
                self.runs.push((self.start, after, before));
                self.start = after;
                self.active = Some(next);
            }
            None => self.active = Some(next),
        }
    }

    fn update_base_run(&mut self, at: usize, next: SegKey) {
        if at > self.start
            && let Some(previous) = self.active.take()
        {
            self.runs.push((self.start, at, previous));
            self.start = at;
        }
        self.active = Some(next);
    }

    fn try_cluster(&mut self, db: &FontDb, input: &SegmentInput, ch: char, drawn: char, script: bool) -> bool {
        let Some(mut before) = self.active.clone() else { return false };
        let primary = input.font(script);
        let current = before.face.as_ref().unwrap_or(primary);
        let mut stays = !draws_something(ch) || current.covers(drawn);
        if !stays {
            match self.base.filter(|(start, _)| *start >= self.start) {
                Some((start, _)) if self.matched.is_some_and(|(offset, _)| offset == start) => {
                    stays = self.matched.is_some_and(|(_, stays)| stays);
                }
                Some((start, base)) => {
                    let suffix =
                        input.text.get(start..).unwrap_or_default().chars().skip(1).map(|ch| input.show(db, ch)).take_while(|&ch| is_mark(ch));
                    let cluster: String = std::iter::once(base).chain(suffix).inspect(|_| crate::work::steps(1)).collect();
                    if draws_all(current, &cluster) {
                        stays = true;
                    } else if let Some(replacement) = cluster_face_in(db, &cluster, current, input.run_face.as_ref(), primary, input.emphasis(script))
                    {
                        before.face = (replacement.id() != primary.id()).then_some(replacement);
                        before.twin_height = uses_twin_metrics(primary, before.face.as_ref())
                            && cluster.chars().all(|c| !draws_something(c) || super::twin_metrics::keep_height(c));
                        self.update_base_run(start, before);
                        self.matched = Some((start, true));
                        return true;
                    } else {
                        stays = before.complex || before.rtl;
                    }
                    self.matched = Some((start, stays));
                }
                None => stays = before.complex || before.rtl,
            }
        }
        if stays && before.twin_height && draws_something(drawn) && !super::twin_metrics::keep_height(drawn) {
            let start = self.base.map_or(self.start, |(start, _)| start.max(self.start));
            before.twin_height = false;
            self.update_base_run(start, before);
        }
        stays
    }
}

fn uses_twin_metrics(primary: &FaceRef, fallback: Option<&FaceRef>) -> bool {
    fallback.is_some_and(|face| !face.is_east_asian()) && is_times_twin(&primary.family)
}

impl<'a> Builder<'a> {
    fn numeral_char(&self, contextual: &[bool], offset: usize, ch: char, rtl: bool) -> char {
        if !ch.is_ascii_digit() {
            return ch;
        }
        let direction = match (self.env.numeral, contextual) {
            (NumeralMode::Context, [_, ..]) => contextual.get(offset).copied().unwrap_or(false),
            _ => rtl,
        };
        self.env.numeral.map(ch, direction)
    }

    fn segment_keys(&self, input: SegmentInput<'_>) -> Vec<(usize, usize, SegKey)> {
        let mut runs = SegmentBuffer::default();
        for (offset, original) in input.text.char_indices() {
            let rtl = input.levels.get(input.lbase + offset).is_some_and(|level| level % 2 == 1);
            let ch = input.show(self.db, original);
            let drawn = self.numeral_char(input.context, offset, ch, rtl);
            let mark = is_mark(ch);
            let inherited = runs.active.as_ref().filter(|_| mark);
            let script = inherited.map_or_else(|| input.rc_cs.is_some() && input.rc.uses_complex(drawn), |key| key.complex);
            let small = inherited
                .map_or_else(|| input.rc.small_caps && !input.rc.caps && (ch.is_lowercase() || matches!(ch, ' ' | '\u{3000}')), |key| key.small);
            let attachment = mark && runs.try_cluster(self.db, &input, ch, drawn, script);
            let (face, twin_height) = if let Some(key) = runs.active.as_ref().filter(|_| attachment) {
                (key.face.clone(), key.twin_height)
            } else {
                let face = input.face_for(self.db, runs.active.as_ref(), ch, drawn, script);
                let height =
                    uses_twin_metrics(input.font(script), face.as_ref()) && (!draws_something(drawn) || super::twin_metrics::keep_height(drawn));
                (face, height)
            };
            if !mark {
                runs.base = (!ch.is_control() && ch != OBJ).then_some((offset, drawn));
            }
            runs.enter(offset, SegKey { face, small, complex: script, rtl, twin_height });
        }
        if let Some(key) = runs.active {
            runs.runs.push((runs.start, input.text.len(), key));
        }
        runs.runs
    }

    pub(super) fn style(&mut self, rc: &Arc<ResolvedChar>, override_face: Option<FaceRef>, small: bool, twin_height: bool) -> u32 {
        let name = lookup_family_in(self.db, self.env.doc, &rc.font);
        let resolved = word::resolve_in(self.db, name, rc.bold, rc.italic);
        let face = override_face.as_ref().unwrap_or(&resolved.face);
        let twin = twin_height && uses_twin_metrics(&resolved.face, override_face.as_ref());
        let mut key = DefaultHasher::new();
        // Equal format is checked inside each bucket, including formatting omitted from this key.
        (
            face.id(),
            &rc.font,
            rc.size.to_bits(),
            rc.color,
            rc.highlight,
            rc.shading,
            &rc.link,
            [small, twin, rc.bold, rc.italic, rc.strike, rc.double_strike, rc.ins.is_some(), rc.del.is_some(), rc.hidden],
            rc.underline_color,
            rc.ins,
            rc.del,
        )
            .hash(&mut key);
        let bucket = self.formats.by_hash.entry(key.finish()).or_default();
        for &(index, small_caps, twin_metrics) in bucket.iter().rev() {
            if small_caps == small
                && twin_metrics == twin
                && self
                    .formats
                    .records
                    .get(index as usize)
                    .is_some_and(|style| style.face.id() == face.id() && (Arc::ptr_eq(rc, &style.rc) || rc == &style.rc))
            {
                return index;
            }
        }

        let (synth_bold, synth_italic) = match &override_face {
            Some(face) => (rc.bold && face.get().weight < 600.0, rc.italic && !face.get().italic),
            None => (resolved.synth_bold, resolved.synth_italic),
        };
        let point_size = rc.draw_size();
        let size = if small { (point_size * 0.8 * 2.0).round() / 2.0 } else { point_size };
        let units = face.upem;
        let scale = f64::from(point_size) / units.max(1.0);
        let (ascent, descent) = if let Some((a, d)) = word::symbol_line(&rc.font, &resolved) {
            (a * units, d * units)
        } else if twin {
            let (a, d) = word::line_metrics(&resolved.face);
            let ratio = units / resolved.face.upem.max(1.0);
            (a * ratio, d * ratio)
        } else {
            word::line_metrics(face)
        };

        let index = u32::try_from(self.formats.records.len()).unwrap_or(u32::MAX);
        self.formats.records.push(StyleRun {
            face: face.clone(),
            requested_face: resolved.face,
            size,
            synth_bold,
            synth_italic,
            rc: Arc::clone(rc),
            ascent: (ascent * scale) as f32,
            descent: (descent * scale) as f32,
            shift: rc.baseline_shift(),
        });
        StyleCache::remember(bucket, (index, small, twin));
        index
    }

    pub(super) fn merge_font_notices(&mut self, references: impl Iterator<Item = u32>) -> u32 {
        let mut prior = 0;
        let mut combined = FontNotices::default();
        for index in references {
            // Adjacent clusters typically refer to the same notice. Repeating
            // one cannot contribute another substitution or first-seen face.
            if index != 0 && index != prior {
                combined.include(&self.font_notices.sets, index);
                prior = index;
            }
        }
        self.font_notices.insert(combined)
    }

    fn cluster_notices(&mut self, source: &str, script: bool, drawn: &FaceRef, cjk: bool, requested: &RequestedFonts) -> u32 {
        let mut info = FontNotices::default();
        for font in requested.classify(source, script, cjk).into_iter().flatten() {
            if let Some(name) = font.name {
                info.substituted_mask |= self.register_substitution(name, drawn);
            }
            info.add_metric(font.metric.as_ref());
        }
        self.font_notices.insert(info)
    }

    fn register_substitution(&mut self, name: &str, face: &FaceRef) -> u64 {
        if name.trim().is_empty() || document::symbol_fonts::is_symbol_font(name) {
            return 0;
        }
        let name = reported_font_name(name);
        match self.substituted.iter().position(|(previous, chosen)| previous == name && chosen.id() == face.id()) {
            Some(index) => 1 << index,
            None if self.substituted.len() < u64::BITS as usize => {
                let index = self.substituted.len();
                self.substituted.push((name.to_owned(), face.clone()));
                1 << index
            }
            None => 0,
        }
    }

    pub(super) fn shape(&mut self, text: &str, base: usize, rc: &Arc<ResolvedChar>, kind: Option<ClKind>) {
        self.shape_around(text, base, rc, kind, Dir::Para, ShapeContext::default())
    }

    pub(super) fn shape_around(
        &mut self,
        text: &str,
        base: usize,
        rc: &Arc<ResolvedChar>,
        kind: Option<ClKind>,
        direction: Dir<'_>,
        surrounding: ShapeContext<'_>,
    ) {
        if text.is_empty() {
            return;
        }
        let complex = text.chars().any(|ch| rc.uses_complex(ch)).then(|| Arc::new(rc.complex()));
        let roman_family = lookup_family_in(self.db, self.env.doc, &rc.font);
        let roman = word::resolve_in(self.db, roman_family, rc.bold, rc.italic);
        let script = complex.as_ref().map(|rc| {
            let family = lookup_script_family_in(self.db, self.env.doc, &rc.font);
            let matched = word::resolve_in(self.db, family, rc.bold, rc.italic);
            let problem = FontProblem::resolve(self.db, &rc.font, family, &matched);
            (matched.face, problem)
        });
        let requested_cjk =
            super::chars::east_asian_font(self.env.doc, rc).filter(|name| !name.eq_ignore_ascii_case(&rc.font) && text.chars().any(grid::east_asian));
        let cjk = requested_cjk.map(|name| {
            let family = lookup_script_family_in(self.db, self.env.doc, name);
            let matched = word::resolve_in(self.db, family, rc.bold, rc.italic);
            let problem = FontProblem::resolve(self.db, name, family, &matched);
            let face = (!matched.substituted).then_some(matched.face);
            (face, problem)
        });
        let primary_cs = script.as_ref().map(|(face, _)| face);
        let primary_ea = cjk.as_ref().and_then(|(face, _)| face.as_ref());
        let symbol = SymbolRun::of(&rc.font, &roman);
        let (levels, lbase) = match direction {
            Dir::Para => (self.levels.as_slice(), base),
            Dir::Own(levels) => (levels, 0),
            Dir::Guess => (&[][..], 0),
        };
        let fixed_direction = !levels.is_empty();
        let contextual =
            if self.env.numeral == NumeralMode::Context && fixed_direction { context_digit_dirs(text, levels, lbase) } else { Vec::new() };
        let roman_notice = FontProblem::resolve(self.db, &rc.font, roman_family, &roman);
        let thai = if primary_cs.is_none_or(|face| face.id() == roman.face.id()) {
            thai_run_face_in(self.db, &rc.font, roman_notice.name.is_some(), &roman.face, text, rc.bold, rc.italic)
        } else {
            None
        };
        let ea_face = self.cjk_fallback(text, rc, &roman.face);
        let segments = self.segment_keys(SegmentInput {
            text,
            rc,
            rc_cs: complex.as_ref(),
            primary: &roman.face,
            primary_cs,
            primary_ea,
            run_face: thai,
            ea_face,
            sym: symbol.as_ref(),
            levels,
            lbase,
            context: &contextual,
        });
        let requested = RequestedFonts {
            roman: roman_notice,
            script: script.as_ref().map_or_else(FontProblem::default, |(_, problem)| problem.clone()),
            cjk: cjk.as_ref().map_or_else(FontProblem::default, |(_, problem)| problem.clone()),
            explicit_cjk: cjk.is_some(),
        };
        for (start, end, key) in segments {
            let Some(source) = text.get(start..end) else { continue };
            let script = key.complex;
            let rc = if script { complex.as_ref().unwrap_or(rc) } else { rc };
            let preferred = key.face.as_ref().or_else(|| primary_cs.filter(|_| script));
            let index = self.style(rc, preferred.cloned(), key.small, key.twin_height);
            let Some(style) = self.formats.records.get(index as usize).cloned() else { continue };

            let upper = rc.caps || key.small;
            let expansions = symbol.is_none() && upper && source.chars().any(caps_expands);
            let numeral = |at, ch| self.numeral_char(&contextual, start + at, ch, key.rtl);
            let mapped = MappedRun::new(source, expansions, numeral);
            let context = ShapeContext::around(text, start..end).with_outer(surrounding);
            let show = |ch| match symbol.as_ref().map_or(ch, |symbol| symbol.show(self.db, ch)) {
                mapped if mapped != ch => mapped,
                '\u{a0}' => ' ',
                ch if upper => upper_char(ch),
                ch => ch,
            };
            let feature_set = RunFeatures::new(rc, mapped.text());
            let features = feature_set.as_slice();
            let glyphs = if fixed_direction {
                font_store::shape_run_in(&style.face, mapped.text(), features, show, key.rtl, context)
            } else {
                font_store::shape_in(&style.face, mapped.text(), features, show, context)
            };
            let cjk = key.face.as_ref().zip(primary_ea).is_some_and(|(chosen, configured)| chosen == configured);
            let ordinary = matches!(direction, Dir::Para);
            let font = preferred.unwrap_or(&roman.face);
            self.store_run(
                ShapedRun {
                    base: base + start,
                    index,
                    style: &style,
                    kind,
                    requested: &requested,
                    font,
                    script,
                    cjk,
                    detects_kerning: ordinary && rc.kerned() && !key.rtl && kind.is_none_or(|kind| kind == ClKind::Text),
                    splits_ligatures: ordinary,
                    rtl: key.rtl,
                },
                &mapped,
                &glyphs,
            );
        }
    }

    fn cjk_fallback(&self, text: &str, rc: &ResolvedChar, face: &FaceRef) -> Option<FaceRef> {
        let needs_glyph =
            |&ch: &char| crate::kinsoku::is_east_asian(ch) && !ch.is_whitespace() && !ch.is_control() && ch != SOFT_HYPHEN && !face.covers(ch);
        let missing = text.chars().filter(needs_glyph).collect::<Vec<_>>();
        if missing.is_empty() { None } else { self.db.fallback_for_run(&missing, face.id(), rc.bold, rc.italic).map(|matched| FaceRef::of(&matched)) }
    }

    fn store_run(&mut self, run: ShapedRun, mapped: &MappedRun, glyphs: &[font_store::ShapedGlyph]) {
        let first = self.clusters.len();
        let style = run.style;
        let rc = &style.rc;
        let vertical = style.size / style.face.upem.max(1.0) as f32;
        let scale = rc.scale / 100.0;
        let displayed = mapped.text();
        let mut starts = document::cluster::cluster_starts(displayed);
        if mapped.expanded {
            starts.retain(|start| mapped.starts.binary_search(start).is_ok());
        }
        let mut pen = glyphs.iter().peekable();
        let mut metrics = None;
        for (index, start) in starts.iter().copied().enumerate() {
            let stop = starts.get(index + 1).copied().unwrap_or(displayed.len());
            let piece = displayed.get(start..stop).unwrap_or_default();
            let category = run.kind.unwrap_or_else(|| match piece.chars().next().unwrap_or(' ') {
                ' ' | '\u{3000}' => ClKind::Space,
                SOFT_HYPHEN => ClKind::Marker,
                _ => ClKind::Text,
            });
            let begin_glyph = self.glyphs.len() as u32;
            let mut advance = 0.0;
            let mut lone = None;
            let mut glyph_count = 0;
            while let Some(glyph) = pen.next_if(|glyph| glyph.cluster < stop) {
                self.glyphs
                    .push(Glyph { gid: glyph.gid, offset: [advance + glyph.offset[0] as f32 * vertical * scale, glyph.offset[1] as f32 * vertical] });
                advance += glyph.x_advance as f32 * vertical * scale;
                glyph_count += 1;
                lone = Some(glyph);
            }
            let kern = if run.detects_kerning
                && category == ClKind::Text
                && glyph_count == 1
                && let Some(glyph) = lone
            {
                let unit = metrics.get_or_insert_with(|| style.face.unscaled_metrics());
                pair_with_next(glyph, unit.advance(glyph.gid)) * vertical * scale
            } else {
                0.0
            };
            let (a, b) = mapped.original(start, stop);
            let notice = self.cluster_notices(mapped.source.get(a..b).unwrap_or_default(), run.script, run.font, run.cjk, run.requested);
            let visible = category != ClKind::Marker;
            self.clusters.push(Cluster {
                start: run.base + a,
                end: run.base + b,
                adv: if visible { advance + rc.spacing } else { 0.0 },
                kind: category,
                style: run.index,
                g0: begin_glyph,
                g1: if visible { self.glyphs.len() as u32 } else { begin_glyph },
                break_after: false,
                obj_h: 0.0,
                obj_d: 0.0,
                run_h: 0.0,
                dot: matches!(piece, "." | ","),
                kern,
                font_notice: notice,
            });
        }
        if run.splits_ligatures {
            self.split_ligature_advances(first, rc.spacing, run.rtl);
        }
    }

    fn split_ligature_advances(&mut self, from: usize, spacing: f32, rtl: bool) {
        let mut start = from;
        while self.clusters.get(start).is_some() {
            let Some(tail) = self.clusters.get_mut(start..) else { break };
            let Some((head, rest)) = tail.split_first_mut() else { break };
            start += 1;
            if head.kind != ClKind::Text || head.g1 <= head.g0 {
                continue;
            }
            let count = rest.iter().take_while(|c| c.kind == ClKind::Text && c.g1 <= c.g0 && c.adv == spacing).count();
            let Some(next) = rest.get_mut(..count).filter(|next| !next.is_empty()) else { continue };
            let share = (head.adv + spacing * count as f32) / (count + 1) as f32;
            if share.is_finite() {
                head.adv = share;
                for letter in next.iter_mut() {
                    letter.adv = share;
                }
                if rtl && let Some(paint) = self.glyphs.get_mut(head.g0 as usize..head.g1 as usize) {
                    for item in paint {
                        item.offset[0] -= share * count as f32;
                    }
                }
            }
            if let Some(last) = next.last_mut() {
                last.kern = std::mem::take(&mut head.kern);
            }
            start += count;
        }
    }
}

struct ShapedRun<'a> {
    base: usize,
    index: u32,
    style: &'a StyleRun,
    kind: Option<ClKind>,
    requested: &'a RequestedFonts<'a>,
    font: &'a FaceRef,
    script: bool,
    cjk: bool,
    detects_kerning: bool,
    splits_ligatures: bool,
    rtl: bool,
}

struct MappedRun<'a> {
    source: &'a str,
    displayed: Option<String>,
    starts: Vec<usize>,
    original_offsets: Vec<usize>,
    expanded: bool,
}

impl<'a> MappedRun<'a> {
    fn new(source: &'a str, expanded: bool, map: impl Fn(usize, char) -> char) -> Self {
        let mut run = Self { source, displayed: None, starts: Vec::new(), original_offsets: Vec::new(), expanded };
        if !expanded && source.char_indices().all(|(offset, ch)| map(offset, ch) == ch) {
            return run;
        }
        let mut display = String::with_capacity(source.len());
        for (offset, ch) in source.char_indices() {
            run.starts.push(display.len());
            run.original_offsets.push(offset);
            let ch = map(offset, ch);
            if expanded {
                display.extend(ch.to_uppercase());
            } else {
                display.push(ch);
            }
        }
        run.original_offsets.push(source.len());
        run.displayed = Some(display);
        run
    }

    fn text(&self) -> &str {
        self.displayed.as_deref().unwrap_or(self.source)
    }

    fn original(&self, start: usize, end: usize) -> (usize, usize) {
        if self.displayed.is_some() { remap_range(&self.starts, &self.original_offsets, self.source.len(), start, end) } else { (start, end) }
    }
}

struct RunFeatures {
    slots: [font_store::Feature; 8],
    start: usize,
    end: usize,
}

impl RunFeatures {
    fn new(rc: &ResolvedChar, displayed: &str) -> Self {
        use document::props::{NumeralForm, NumeralSpacing};
        let kern_off = font_store::feature_value(b"kern", 0);
        let mut state = Self { slots: [kern_off; 8], start: usize::from(rc.kerned()), end: 1 };
        if let Some(ligatures) = rc.ligatures.filter(|_| !displayed.chars().any(is_khmer)) {
            let features = ligature_features(ligatures);
            for feature in features {
                state.add(feature);
            }
        }
        let form = match rc.numeral_form {
            Some(NumeralForm::OldStyle) => Some(b"onum"),
            Some(NumeralForm::Lining) => Some(b"lnum"),
            _ => None,
        };
        let spacing = match rc.numeral_spacing {
            Some(NumeralSpacing::Tabular) => Some(b"tnum"),
            Some(NumeralSpacing::Proportional) => Some(b"pnum"),
            _ => None,
        };
        for tag in [form, spacing].into_iter().flatten() {
            state.add(font_store::feature_value(tag, 1));
        }
        if let Some(alternate) = rc.contextual_alternates {
            state.add(font_store::feature_value(b"calt", u32::from(alternate)));
        }
        state
    }

    fn add(&mut self, value: font_store::Feature) {
        if let Some(slot) = self.slots.get_mut(self.end) {
            *slot = value;
            self.end += 1;
        }
    }

    fn as_slice(&self) -> &[font_store::Feature] {
        self.slots.get(self.start..self.end).unwrap_or_default()
    }
}

fn pair_with_next(glyph: &font_store::ShapedGlyph, unmoved: f64) -> f32 {
    let adjust = glyph.x_advance as f32 - unmoved as f32;
    if adjust == 0.0 { 0.0 } else { adjust - glyph.offset[0] as f32 }
}

impl Builder<'_> {
    pub(super) fn shape_atomic(&mut self, text: &str, start: usize, end: usize, rc: &Arc<ResolvedChar>) {
        let old_rtl = self.levels.get(start).is_some_and(|&level| level % 2 != 0);
        let rtl = text.chars().find_map(bidi::strong_rtl).unwrap_or(old_rtl);
        let levels = bidi::bidi_levels(text, rtl);
        let direction = if levels.is_empty() { Dir::Guess } else { Dir::Own(&levels) };
        let index = self.clusters.len();
        self.shape_around(text, start, rc, None, direction, ShapeContext::default());
        let parts = self.clusters.get(index..).unwrap_or_default();
        let Some(first) = parts.first() else {
            let style = self.style(rc, None, false, false);
            let g = self.glyphs.len() as u32;
            self.clusters.push(component(start..end, g..g, style, ClKind::Marker, 0.0, 0));
            return;
        };
        let mut value = component(start..end, first.g0..parts.last().map_or(first.g0, |last| last.g1), first.style, ClKind::Text, 0.0, 0);
        let display_width = if levels.is_empty() {
            place_atomic_glyphs(&mut self.glyphs, parts.iter())
        } else {
            let directions: Vec<_> =
                parts.iter().map(|part| levels.get(part.start.saturating_sub(start)).copied().unwrap_or(u8::from(rtl))).collect();
            let order = bidi::visual_order(&directions);
            place_atomic_glyphs(&mut self.glyphs, order.into_iter().filter_map(|part| parts.get(part)))
        };
        let bearing = |part: &&Cluster| !matches!(part.kind, ClKind::Marker | ClKind::Space | ClKind::Tab);
        value.style = parts.iter().find(bearing).unwrap_or(first).style;
        let preferred = self.formats.records.get(value.style as usize);
        let (a0, d0) = preferred.map_or((0.0, 0.0), StyleRun::line_extent);
        let shift = preferred.map_or(0.0, |style| style.shift);
        let mut heights: Option<(f32, f32, f32)> = None;
        for part in parts.iter().filter(bearing) {
            let (a, d) = self.formats.records.get(part.style as usize).map_or((0.0, 0.0), StyleRun::line_extent);
            let a = a.max(part.obj_h + shift);
            let d = d.max(part.obj_d);
            let h = if part.run_h > 0.0 { part.run_h } else { a + d };
            heights = Some(heights.map_or((a, d, h), |(oa, od, oh)| (a.max(oa), d.max(od), h.max(oh))));
        }
        let (ascent, descent, height) = heights.unwrap_or((a0, d0, a0 + d0));
        if ascent > a0 {
            value.obj_h = (ascent - shift).max(0.0);
        }
        if descent > d0 {
            value.obj_d = descent;
        }
        if value.obj_h > 0.0 || value.obj_d > 0.0 {
            value.run_h = height;
        }
        value.adv = display_width;
        let notice = combined_notice(&self.font_notices, parts.iter().map(|part| part.font_notice));
        let ranges = atomic_ranges(parts, start);
        self.clusters.truncate(index);
        value.font_notice = self.font_notices.insert(notice);
        self.clusters.push(value);
        self.shown.push((index, text.to_owned(), ranges));
    }

    pub(super) fn shape_autofill_chip(&mut self, text: &str, start: usize, end: usize, rc: &Arc<ResolvedChar>) {
        const SIDE_PADDING: f32 = 3.0;
        let index = self.clusters.len();
        self.shape_atomic(text, start, end, rc);
        let cluster = &mut self.clusters[index];
        if cluster.adv <= 0.0 {
            return;
        }
        cluster.adv += 2.0 * SIDE_PADDING;
        for glyph in &mut self.glyphs[cluster.g0 as usize..cluster.g1 as usize] {
            glyph.offset[0] += SIDE_PADDING;
        }
    }

    fn shape_overstruck(
        &mut self,
        texts: &[&str],
        range: std::ops::Range<usize>,
        rc: &Arc<ResolvedChar>,
        align: document::eq::OAlign,
        (min_width, dy): (f32, f32),
    ) -> usize {
        let first = self.clusters.len();
        let first_text = self.shown.len();
        for &text in texts {
            self.shape_atomic(text, range.start, range.end, rc);
        }
        let parts = self.clusters.get(first..).unwrap_or_default();
        let width = parts.iter().filter(|part| part.kind == ClKind::Text).map(|part| part.adv).fold(min_width.max(0.0), f32::max);
        let style = parts.iter().find(|part| part.kind == ClKind::Text).map(|part| part.style);
        let notice = combined_notice(&self.font_notices, parts.iter().map(|part| part.font_notice));
        let glyph_index = self.glyphs.len() as u32;
        let (mut left, mut right) = (u32::MAX, 0);
        let mut text = String::new();
        let mut ranges = Vec::new();
        for (index, segment, span) in self.shown.drain(first_text..) {
            let Some(part) = parts.get(index.saturating_sub(first)) else { continue };
            let x = align.offset(width - part.adv);
            if let Some(buffer) = self.glyphs.get_mut(part.g0 as usize..part.g1 as usize) {
                for glyph in buffer {
                    glyph.offset[0] += x;
                    glyph.offset[1] += dy;
                }
            }
            let at = text.len();
            text.push_str(&segment);
            ranges.extend(span.into_iter().map(|range| range.start + at..range.end + at));
            left = left.min(part.g0);
            right = right.max(part.g1);
        }
        self.clusters.truncate(first);
        if left > right {
            (left, right) = (glyph_index, glyph_index);
        }
        let style = style.unwrap_or_else(|| self.style(rc, None, false, false));
        let notice = self.font_notices.insert(notice);
        self.clusters.push(component(range, left..right, style, ClKind::Text, width, notice));
        if !text.is_empty() {
            self.shown.push((first, text, ranges));
        }
        first
    }

    pub(super) fn ruby(
        &mut self,
        base: &str,
        annotation: &str,
        align: RubyAlign,
        raise: f32,
        (start, end): (usize, usize),
        (rc, ruby_rc): (&Arc<ResolvedChar>, &Arc<ResolvedChar>),
    ) -> Option<RubyLayout> {
        let cluster = self.clusters.len();
        self.shape_atomic(base, start, end, rc);
        let first_note_glyph = self.glyphs.len();
        self.shape_around(annotation, 0, ruby_rc, None, Dir::Guess, ShapeContext::default());

        let (base_parts, note_parts) = self.clusters.split_at_mut_checked(cluster + 1)?;
        let anchor = base_parts.last_mut()?;
        let note_width = note_parts.iter().map(|note| note.adv).sum::<f32>();
        let width = anchor.adv.max(note_width);
        let (base_x, mut pen, gap) = ruby_spacing(align, width - anchor.adv, width - note_width, note_parts.len());

        let glyph_count = self.glyphs.len() - first_note_glyph;
        let mut layout = RubyLayout {
            cluster,
            raise,
            text: annotation.to_owned(),
            glyphs: Vec::with_capacity(glyph_count),
            ranges: Vec::with_capacity(glyph_count),
        };
        let mut notice = FontNotices::default();
        notice.include(&self.font_notices.sets, anchor.font_notice);
        let mut top = 0.0_f32;

        let (base_glyphs, note_glyphs) = self.glyphs.split_at_mut(first_note_glyph);
        for note in note_parts {
            notice.include(&self.font_notices.sets, note.font_notice);
            if let Some(style) = self.formats.records.get(note.style as usize) {
                top = top.max(style.ascent);
            }
            let start = (note.g0 as usize).checked_sub(first_note_glyph);
            let end = (note.g1 as usize).checked_sub(first_note_glyph);
            if let Some(glyphs) = start.zip(end).and_then(|(a, b)| note_glyphs.get(a..b)) {
                let source = note.start..note.end;
                layout.glyphs.extend(glyphs.iter().map(|glyph| (note.style, glyph.shifted(pen))));
                layout.ranges.extend(std::iter::repeat_n(source, glyphs.len()));
            }
            pen += note.adv + gap;
        }

        if let Some(glyphs) = base_glyphs.get_mut(anchor.g0 as usize..anchor.g1 as usize) {
            for glyph in glyphs {
                glyph.offset[0] += base_x;
            }
        }
        anchor.font_notice = self.font_notices.insert(notice);
        anchor.adv = width;
        anchor.obj_h = raise + top;
        anchor.run_h = 0.0;
        self.glyphs.truncate(first_note_glyph);
        self.clusters.truncate(cluster + 1);
        Some(layout)
    }
}

// The base is a single editing cluster. The annotation can also distribute
// its extra space between shaped clusters. An empty or unshaped note counts
// as one cluster for spacing so it leaves no division by zero.
fn ruby_spacing(align: RubyAlign, base_room: f32, note_room: f32, parts: usize) -> (f32, f32, f32) {
    let base_x = match align {
        RubyAlign::Left => 0.0,
        RubyAlign::RightVertical | RubyAlign::Right => base_room,
        _ => base_room / 2.0,
    };
    let (note_x, gap) = match align {
        RubyAlign::Left => (0.0, 0.0),
        RubyAlign::RightVertical | RubyAlign::Right => (note_room, 0.0),
        RubyAlign::DistributeLetter if parts > 1 => (0.0, note_room / (parts as f32 - 1.0)),
        RubyAlign::DistributeSpace => {
            let each = note_room / parts.max(1) as f32;
            (each / 2.0, each)
        }
        _ => (note_room / 2.0, 0.0),
    };
    (base_x, note_x, gap)
}

#[cfg(test)]
#[test]
fn ruby_spacing_centers_the_base_and_handles_single_or_empty_annotations() {
    for parts in [0, 1] {
        assert_eq!(ruby_spacing(RubyAlign::DistributeLetter, 6.0, 4.0, parts), (3.0, 2.0, 0.0));
        assert_eq!(ruby_spacing(RubyAlign::DistributeSpace, 6.0, 4.0, parts), (3.0, 2.0, 4.0));
    }
    assert_eq!(ruby_spacing(RubyAlign::DistributeLetter, 0.0, 12.0, 3), (0.0, 0.0, 6.0));
    assert_eq!(ruby_spacing(RubyAlign::DistributeSpace, 0.0, 12.0, 3), (0.0, 2.0, 4.0));
    assert_eq!(ruby_spacing(RubyAlign::RightVertical, 0.0, 12.0, 3), (0.0, 12.0, 0.0));
}

fn combined_notice(index: &FontNoticeIndex, stamps: impl Iterator<Item = u32>) -> FontNotices {
    let mut notices = FontNotices::default();
    for stamp in stamps.filter(|&stamp| stamp != 0) {
        notices.include(&index.sets, stamp);
    }
    notices
}

fn component(text: std::ops::Range<usize>, glyphs: std::ops::Range<u32>, style: u32, kind: ClKind, adv: f32, font_notice: u32) -> Cluster {
    Cluster {
        kind,
        start: text.start,
        end: text.end,
        g0: glyphs.start,
        g1: glyphs.end,
        style,
        font_notice,
        adv,
        kern: 0.0,
        obj_h: 0.0,
        obj_d: 0.0,
        run_h: 0.0,
        break_after: false,
        dot: false,
    }
}

fn place_atomic_glyphs<'a>(paint: &mut [Glyph], parts: impl Iterator<Item = &'a Cluster>) -> f32 {
    let mut x = 0.0;
    for part in parts {
        if let Some(glyphs) = paint.get_mut(part.g0 as usize..part.g1 as usize) {
            for glyph in glyphs {
                glyph.offset[0] += x;
            }
        }
        x += part.adv;
    }
    x
}

fn atomic_ranges(parts: &[Cluster], start: usize) -> Vec<std::ops::Range<usize>> {
    let mut spans: Vec<std::ops::Range<usize>> = Vec::new();
    let mut run_start = 0;
    let mut pending_end = None;
    for part in parts {
        let next = part.start.saturating_sub(start)..part.end.saturating_sub(start);
        let glyphs = part.g1.saturating_sub(part.g0) as usize;
        if glyphs == 0 {
            pending_end = Some(next.end);
            continue;
        }
        if let Some(end) = pending_end.take() {
            for range in spans.get_mut(run_start..).into_iter().flatten() {
                range.end = end;
            }
        }
        if spans.last().is_none_or(|range| range.start != next.start) {
            run_start = spans.len();
        }
        spans.extend(std::iter::repeat_n(next, glyphs));
    }
    if let Some(end) = pending_end {
        for range in spans.get_mut(run_start..).into_iter().flatten() {
            range.end = end;
        }
    }
    spans
}

pub(crate) fn is_times_twin(name: &str) -> bool {
    let reference = "Times New Roman";
    !name.trim().eq_ignore_ascii_case(reference) && word::metric_compatible(reference, name)
}

pub(super) fn overstrike(
    builder: &mut Builder,
    formula: &document::eq::Overstrike,
    instruction: &str,
    start: usize,
    end: usize,
    rc: &Arc<ResolvedChar>,
    output: &mut Vec<(usize, Enclosed)>,
) {
    use document::eq::{EncloseShape, EncloseStyle, Enclosure};
    use document::para::ShapeKind;

    let mut shape = None;
    let drawn: Vec<_> = formula
        .fragments()
        .iter()
        .filter_map(|entry| {
            if let Some(value) = EncloseShape::from_symbol(entry) {
                shape.get_or_insert(value);
                None
            } else {
                (!entry.is_empty()).then_some(entry.as_str())
            }
        })
        .collect();
    let Some(shape) = shape else {
        builder.shape_overstruck(&drawn, start..end, rc, formula.alignment(), (0.0, 0.0));
        return;
    };

    let em = rc.size.clamp(1.0, 1638.0);
    let preserved = (builder.clusters.len(), builder.glyphs.len(), builder.shown.len());
    for &value in &drawn {
        builder.shape_atomic(value, start, end, rc);
    }
    let unscaled = builder.clusters.iter().skip(preserved.0).map(|cluster| cluster.adv).fold(0.0, f32::max);
    builder.clusters.truncate(preserved.0);
    builder.glyphs.truncate(preserved.1);
    builder.shown.truncate(preserved.2);

    let envelope = match shape {
        EncloseShape::Circle => (ShapeKind::Ellipse, 0.62, 0.7, 1.4, 1.4, 0.0),
        EncloseShape::Square => (ShapeKind::Rectangle, 0.68, 0.78, 1.3, 1.3, 0.0),
        EncloseShape::Triangle => (ShapeKind::Triangle, 0.45, 0.5, 1.75, 2.0, 0.13),
        EncloseShape::Diamond => (ShapeKind::Diamond, 0.5, 0.55, 1.7, 1.8, 0.0),
    };
    let mode = Enclosure::parse(instruction).as_ref().map(Enclosure::style).unwrap_or_default();
    let (w, h, text_size) = match mode {
        EncloseStyle::Shrink => {
            let side = em * 1.05;
            let proposed = em * envelope.1;
            let size = if unscaled > 0.0 && unscaled * proposed / em > side * envelope.2 { side * envelope.2 * em / unscaled } else { proposed };
            (side, side, size.max(em * 0.2))
        }
        EncloseStyle::Enlarge => {
            let h = em * envelope.3;
            (h.max(unscaled * envelope.4), h, em)
        }
    };
    let text_style = if (text_size - rc.size).abs() > 0.01 { Arc::new(ResolvedChar { size: text_size, ..(**rc).clone() }) } else { Arc::clone(rc) };
    let axis = em * 0.34;
    let lift = axis - h * envelope.5 - text_size * 0.34;
    let index = builder.shape_overstruck(&drawn, start..end, &text_style, formula.alignment(), (w + 2.0 * (em * 0.05), lift));
    let advance = builder.clusters.get(index).map_or(w, |piece| piece.adv);
    output.push((index, Enclosed { kind: envelope.0, x: (advance - w) / 2.0, top: axis + h / 2.0, w, h, stroke: (em * 0.06).clamp(0.4, 4.0) }));
}

pub(crate) fn left_out(doc: &Document, rc: &ResolvedChar, show_hidden: bool, deletions: crate::HideDeleted) -> bool {
    if !show_hidden && rc.hidden {
        return true;
    }
    deletions.hides(doc, rc.del)
}
