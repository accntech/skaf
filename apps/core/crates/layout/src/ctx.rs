//! Context shared by layout passes and the paragraph cache.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

use document::{
    Block, CharProps, Document, InlineObject, Paragraph, SectionProps, StoryRef, StyleKind,
    numbering::{Counters, Level, NumberingIndex},
    para::{Anchor, Float, Wrap},
    props::{NumRef, ParaProps},
    resolve::{LINE_UNIT, ResolvedPara},
};

use super::{
    DocLayout, FieldCtx, HideDeleted, LayoutOptions, ParaLayout, Rect, ViewMode,
    cache::{Dependencies, Key, LayoutCache, Totals, format_hash},
    contour,
    floats::{EarlyFloats, WrapArea},
    headers::HfLinks,
    para::{self, CellText, Exclusion, Grid, ParaEnv},
    placed::Placed,
    textbox,
};

/// A pass either yields a document or hands the driver the data needed
/// for exactly one retry. Only the driver owns retry budgets.
pub(crate) type Pass = std::ops::ControlFlow<DocLayout, Retry>;

pub(crate) enum Retry {
    PageCounts(Totals),
    FloatPositions(EarlyFloats),
}

type TextBoxSizeKey = (u32, u32, crate::fields::PageState);

pub(crate) struct Ctx<'a> {
    pub(crate) doc: &'a Document,
    pub(crate) cache: &'a mut LayoutCache,
    pub(crate) opts: &'a LayoutOptions,
    pub(crate) hf: Arc<HfLinks<'a>>,
    pub(crate) fields: FieldCtx,
    pub(crate) notes_hash: u64,
    pub(crate) numbering: NumberingIndex<'a>,
    pub(crate) counters: Counters,
    pub(crate) num_log: Option<Vec<u32>>,
    pub(crate) eq_count: u32,
    pub(crate) grid: Grid,
    pub(crate) hide_deleted: HideDeleted,
    pub(crate) uses_totals: bool,
    pub(crate) track_totals: bool,
    pub(crate) joined: Option<Joining>,
    pub(crate) quiet_marks: Vec<usize>,
    pub(crate) stacked_marks: Vec<usize>,
    pub(crate) mirror: bool,
    pub(crate) pct_base: Option<f32>,
    pub(crate) table_keys: Vec<(CellText, u64)>,
    pub(crate) header_repeats: usize,
    pub(crate) boxes: document::BoxBudget,
    pub(crate) chains: textbox::Chains,
    pub(crate) alphas: contour::Alphas,
    pub(crate) pin: Option<Pin>,
    pub(crate) numbers: HashMap<u32, Arc<ParaLayout>>,
    pub(crate) fitted: HashMap<TextBoxSizeKey, Option<f32>>,
    pub(crate) floats_above: HashMap<(usize, usize), Option<(usize, WrapArea)>>,
    pub(crate) header_tables: HashMap<(usize, u32, bool), Vec<Rect>>,
    pub(crate) footer_wraps: HashMap<(usize, u32, bool), Vec<WrapArea>>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Joining {
    pub(crate) rev: u64,
    shares: bool,
    before: f32,
}

impl Joining {
    pub(crate) fn prepare(paragraph: &mut Paragraph, before: f32) -> Self {
        let spacing = &mut paragraph.props;
        spacing.space_before = Some(before);
        spacing.space_before_lines = Some(0.);
        spacing.space_before_auto = Some(false);
        Self { rev: paragraph.rev, before, shares: true }
    }
    pub(crate) fn separate(&mut self, revision: u64) {
        if revision == self.rev {
            self.shares = false;
        }
    }

    // Preserve signed zero and every floating-point bit pattern. Keep the
    // sharing flag outside the 32-bit width field.
    fn cache_key(&self) -> Option<std::num::NonZeroU64> {
        let bits = u64::from(self.before.to_bits()) | (u64::from(self.shares) << 32);
        std::num::NonZeroU64::new(bits + 1)
    }
}

#[derive(Default)]
struct Shaping<'a> {
    width: f32,
    label: Option<(String, Level)>,
    table: Option<&'a CellText>,
    exclusions: &'a [Exclusion],
    space_before: f32,
    eq_number: u32,
    typing_word: Option<(usize, usize)>,
    fitted: &'a [(usize, f32)],
    joined: bool,
}

pub(crate) struct Pin {
    pub(crate) sect: SectionProps,
    pub(crate) story: StoryRef,
    /// Override the vertical margin anchor with the rendered body bounds.
    pub(crate) margin_area: Option<(f32, f32)>,
    pub(crate) number: u32,
    pub(crate) mirror: bool,
    pub(crate) seen: HashSet<(Vec<u32>, usize)>,
    pub(crate) behind: Vec<Placed>,
    pub(crate) front: Vec<Placed>,
}

pub(crate) fn page_anchored(float: &Float) -> bool {
    let horizontal = matches!(
        float.h_rel,
        Anchor::Page | Anchor::Margin | Anchor::LeftMargin | Anchor::RightMargin | Anchor::InsideMargin | Anchor::OutsideMargin
    );
    horizontal
        && matches!(
            float.v_rel,
            Anchor::Page | Anchor::Margin | Anchor::TopMargin | Anchor::BottomMargin | Anchor::InsideMargin | Anchor::OutsideMargin
        )
}

pub(crate) fn with_pin<T>(
    ctx: &mut Ctx,
    id: u32,
    sect: &SectionProps,
    number: u32,
    margin_area: Option<(f32, f32)>,
    draw: impl FnOnce(&mut Ctx) -> T,
) -> (T, Vec<Placed>, Vec<Placed>) {
    let before = if ctx.doc.parts.get(&id).is_some_and(|p| p.blocks.iter().any(|b| matches!(b.as_ref(), Block::Grid(_)))) {
        ctx.pin.replace(Pin {
            sect: sect.clone(),
            story: StoryRef::part(id),
            number,
            margin_area,
            mirror: ctx.mirror,
            seen: HashSet::default(),
            behind: vec![],
            front: vec![],
        })
    } else {
        return (draw(ctx), vec![], vec![]);
    };
    let outcome = draw(ctx);
    let placed = std::mem::replace(&mut ctx.pin, before);
    let (back, front) = placed.map_or_else(Default::default, |drawing| (drawing.behind, drawing.front));
    (outcome, back, front)
}

pub(crate) type Outlines = HashMap<(String, usize, usize, [u32; 4]), (Weak<Vec<u8>>, Option<Arc<Vec<(f32, f32)>>>, u64)>;
const MAX_OUTLINES: usize = 256;
const MAX_NUMBER_LAYOUTS: usize = 1024;
const MAX_BOX_MEASUREMENTS: usize = 4096;

pub(crate) fn picture_outline(
    cached: &mut Outlines,
    meter: &mut contour::Alphas,
    media: (String, usize, usize, [u32; 4]),
    bytes: &Arc<Vec<u8>>,
    crop: [f32; 4],
) -> Option<Arc<Vec<(f32, f32)>>> {
    if let Some((owner, outline, charged)) = cached.get(&media)
        && std::ptr::eq(owner.as_ptr(), Arc::as_ptr(bytes))
    {
        // Charge the same decode budget whether or not the cache is warm.
        meter.charge(bytes, *charged).ok()?;
        return outline.clone();
    }
    let outline = meter.outline(bytes, crop).ok()?.map(Arc::new);
    if cached.len() >= MAX_OUTLINES {
        cached.retain(|_, (owner, ..)| owner.strong_count() != 0);
        if cached.len() >= MAX_OUTLINES {
            cached.clear();
        }
    }
    cached.insert(media, (Arc::downgrade(bytes), outline.clone(), meter.cost(bytes)));
    outline
}

impl<'layout> Ctx<'layout> {
    pub(crate) fn new(
        doc: &'layout Document,
        cache: &'layout mut LayoutCache,
        opts: &'layout LayoutOptions,
        fields: FieldCtx,
        notes_hash: u64,
    ) -> Self {
        Self {
            doc,
            cache,
            opts,
            fields,
            notes_hash,
            hf: Arc::new(HfLinks::new(doc, opts.view.sheets() == crate::settings::SheetMode::Print)),
            numbering: NumberingIndex::new(&doc.numbering),
            counters: Counters::default(),
            num_log: None,
            eq_count: 0,
            grid: Grid::default(),
            hide_deleted: opts.hides_deleted(StoryRef::Body),
            uses_totals: false,
            track_totals: true,
            joined: None,
            quiet_marks: vec![],
            stacked_marks: vec![],
            mirror: false,
            pct_base: None,
            table_keys: vec![],
            header_repeats: 0,
            boxes: document::BoxBudget::default(),
            chains: textbox::Chains::default(),
            alphas: contour::Alphas::default(),
            pin: None,
            numbers: HashMap::new(),
            fitted: HashMap::new(),
            floats_above: HashMap::new(),
            header_tables: HashMap::new(),
            footer_wraps: HashMap::new(),
        }
    }

    pub(crate) fn resolve_spaced(&self, properties: &ParaProps) -> ResolvedPara {
        let mut resolved = self.doc.styles.resolve_para(properties);
        if resolved.space_lines != [0.; 2] {
            resolved.set_line_unit(self.grid.baseline_pitch().unwrap_or(LINE_UNIT));
        }
        resolved
    }

    pub(crate) fn wrap_outline(&mut self, image: &InlineObject, size: (f32, f32)) -> Option<Arc<Vec<(f32, f32)>>> {
        contour::wrap_outline(image, size, |key, crop| {
            let bytes = self.doc.media.get(key)?;
            let identity = (key.to_owned(), Arc::as_ptr(bytes).addr(), bytes.len(), crop.map(f32::to_bits));
            picture_outline(&mut self.cache.outlines, &mut self.alphas, identity, bytes, crop)
        })
    }

    pub(crate) fn number_para(&mut self, value: u32) -> Arc<ParaLayout> {
        if let Some(line) = self.numbers.get(&value) {
            return Arc::clone(line);
        }
        // A localized built-in style may have a non-English ID.
        let sheet = &self.doc.styles;
        let style = sheet
            .get("LineNumber")
            .or_else(|| sheet.find("line number").filter(|candidate| candidate.kind == StyleKind::Character))
            .map(|style| style.id.clone());
        let mut label = Paragraph::with_text(&value.to_string(), CharProps { style, ..CharProps::default() });
        label.props.space_before = Some(0.);
        label.props.space_after = Some(0.);
        label.props.space_before_lines = Some(0.);
        label.props.space_after_lines = Some(0.);
        let mut env = self.environment(Shaping { width: 60., ..Shaping::default() });
        env.show_hidden = false;
        env.field_codes = false;
        env.hide_deleted = HideDeleted::default();
        env.proofing = None;
        env.grid = Grid::default();
        env.fit_objects = false;
        env.read_line_spacing = None;
        let layout = Arc::new(para::layout_para(&label, &env));
        if self.numbers.len() >= MAX_NUMBER_LAYOUTS {
            self.numbers.clear();
        }
        self.numbers.insert(value, Arc::clone(&layout));
        layout
    }

    pub(crate) fn mark_hidden(&self, paragraph: &Paragraph, cell: Option<&CharProps>) -> bool {
        if paragraph.section.is_some() {
            return false;
        }
        let parent = paragraph.props.style.as_deref();
        let mark = self.doc.styles.resolve_char_in(parent, cell, &paragraph.mark);
        mark.hidden && (!self.opts.show_hidden || mark.spec_vanish)
    }

    pub(crate) fn text_hidden(&self, paragraph: &Paragraph, cell: Option<&CharProps>) -> bool {
        if paragraph.text.is_empty() {
            return true;
        }
        if self.opts.show_hidden {
            return false;
        }
        let style = paragraph.props.style.as_deref();
        !paragraph.runs.iter().any(|run| run.len != 0 && !self.doc.styles.resolve_char_in(style, cell, &run.props).hidden)
    }

    fn list_reference(&self, p: &Paragraph) -> Option<NumRef> {
        p.props.numbering.or_else(|| self.doc.styles.resolve_para(&p.props).numbering).filter(|reference| reference.num() != 0)
    }

    pub(crate) fn has_label(&self, p: &Paragraph) -> bool {
        self.list_reference(p).is_some_and(|num| self.numbering.shows_label(num.num(), num.level()))
    }

    pub(crate) fn next_label(&mut self, p: &Paragraph) -> Option<(String, Level)> {
        let list = self.list_reference(p)?;
        if let Some(used) = &mut self.num_log
            && !used.contains(&list.num())
        {
            used.push(list.num());
        }
        self.counters.next_label_indexed(&self.numbering, list.num(), list.level())
    }

    fn cached_layout(&mut self, paragraph: &Paragraph, key: Key, plan: Shaping<'_>) -> Arc<ParaLayout> {
        self.cache.used.insert(key.clone());
        if let Some(old) = self.cache.paras.get(&key) {
            self.cache.hits += 1;
            return Arc::clone(old);
        }
        self.cache.misses += 1;
        let made = Arc::new(para::layout_para(paragraph, &self.environment(plan)));
        self.cache.paras.insert(key, Arc::clone(&made));
        made
    }

    pub(crate) fn para_labelled(
        &mut self,
        paragraph: &Paragraph,
        width: f32,
        table: Option<&CellText>,
        exclusions: &[Exclusion],
        space_before: f32,
        label: Option<(String, Level)>,
    ) -> Arc<ParaLayout> {
        let fit = self.fitted_boxes(paragraph);
        let mut plan = Shaping { width, table, exclusions, space_before, label, fitted: &fit, ..Shaping::default() };
        let key = self.prepare(paragraph, &mut plan);
        self.cached_layout(paragraph, key, plan)
    }

    pub(crate) fn reflow_plain_paragraph(&self, paragraph: &Paragraph, width: f32) -> ParaLayout {
        let plan = Shaping {
            width,
            space_before: self.resolve_spaced(&paragraph.props).space_before,
            typing_word: self.typing_word(paragraph),
            ..Shaping::default()
        };
        para::layout_para(paragraph, &self.environment(plan))
    }

    pub(crate) fn para_ahead(&mut self, lookahead: &Paragraph, width: f32, label: Option<(String, Level)>) -> Option<Arc<ParaLayout>> {
        if self.boxes.inside()
            || self.hide_deleted != self.opts.hides_deleted(StoryRef::Body)
            || self.typing_word(lookahead).is_some()
            || lookahead.objects.iter().any(|object| inline_box(object).is_some())
        {
            return None;
        }
        let mut plan = Shaping { width, label, ..Shaping::default() };
        let saved = (self.eq_count, self.uses_totals);
        let key = self.prepare(lookahead, &mut plan);
        (self.eq_count, self.uses_totals) = saved;
        Some(self.cached_layout(lookahead, key, plan))
    }

    /// Lookahead that cannot use the shared paragraph cache. Keep the body visibility and
    /// current equation numbering, but skip proofing and fitting inline boxes during this probe.
    pub(crate) fn para_ahead_uncached(&self, paragraph: &Paragraph, width: f32, label: Option<(String, Level)>) -> Arc<ParaLayout> {
        let mut env = self.environment(Shaping { width, label, eq_number: self.eq_count, ..Shaping::default() });
        env.hide_deleted = self.opts.hides_deleted(StoryRef::Body);
        env.proofing = None;
        env.fit_objects = false;
        Arc::new(para::layout_para(paragraph, &env))
    }

    pub(crate) fn para_measured(
        &mut self,
        paragraph: &Paragraph,
        width: f32,
        table: Option<&CellText>,
        label: Option<(String, Level)>,
        measure: impl FnOnce(&ParaLayout) -> (f32, f32),
    ) -> (f32, f32) {
        let fit = self.fitted_boxes(paragraph);
        let mut plan = Shaping { width, table, label, fitted: &fit, ..Shaping::default() };
        let key = self.prepare(paragraph, &mut plan);
        self.cache.used.insert(key.clone());
        if let Some(&size) = self.cache.measures.get(&key) {
            self.cache.hits += 1;
            return size;
        }
        self.cache.misses += 1;
        let result = measure(&para::layout_para(paragraph, &self.environment(plan)));
        self.cache.measures.insert(key, result);
        result
    }

    fn fitted_boxes(&mut self, paragraph: &Paragraph) -> Vec<(usize, f32)> {
        paragraph
            .objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| {
                let (id, width) = inline_box(object)?;
                self.fitted_height(id, width).map(|height| (index, height))
            })
            .collect()
    }

    fn fitted_height(&mut self, id: u32, width: f32) -> Option<f32> {
        // A nested box may get a different result because the recursion
        // allowance depends on the path by which it was reached.
        if self.boxes.inside() {
            return textbox::fitted_height(self, id, width);
        }
        let key = (id, width.to_bits(), self.fields.page_state());
        if let Some(&answer) = self.fitted.get(&key) {
            return answer;
        }
        let found = textbox::fitted_height(self, id, width);
        if self.fitted.len() >= MAX_BOX_MEASUREMENTS {
            self.fitted.clear();
        }
        self.fitted.insert(key, found);
        found
    }

    pub(crate) fn float_height(&mut self, object: &InlineObject, width: f32, nominal: f32) -> f32 {
        let InlineObject::Shape { story: Some(id), .. } = object else { return nominal };
        self.fitted_height(*id, width).unwrap_or(nominal)
    }

    fn typing_word(&self, p: &Paragraph) -> Option<(usize, usize)> {
        self.opts.typing_word.and_then(|word| word.pending(p))
    }

    fn prepare(&mut self, paragraph: &Paragraph, plan: &mut Shaping<'_>) -> Key {
        let deps = Dependencies::of(paragraph);
        let page = deps.pagination.then(|| self.fields.page_state());
        self.uses_totals |= self.track_totals && deps.totals;
        plan.eq_number = self.eq_count;
        self.eq_count = self.eq_count.saturating_add(deps.equations);
        let joined = self.joined.filter(|join| join.rev == paragraph.rev);
        plan.joined = joined.is_some_and(|join| join.shares);
        plan.typing_word = self.typing_word(paragraph);
        Key {
            rev: paragraph.rev,
            width: plan.width.to_bits(),
            label: plan.label.as_ref().map(|(text, level)| {
                format!("{text}|{}|{}|{:?}|{:?}|{:?}|{:?}", level.indent, level.hanging, level.suffix, level.align, level.tab, level.chr).into()
            }),
            page,
            sref: if deps.styleref && self.fields.styleref.is_some() { self.fields.styleref_key(paragraph) } else { 0 },
            notes: if deps.notes { self.notes_hash } else { 0 },
            eq: if deps.equations > 0 { plan.eq_number } else { 0 },
            table: plan.table.map_or(0, |style| self.table_fingerprint(style)),
            fitted: if plan.fitted.is_empty() { 0 } else { format_hash(plan.fitted) },
            excl: if plan.exclusions.is_empty() { 0 } else { format_hash(plan.exclusions) },
            space_before: plan.space_before.to_bits(),
            grid: self.grid.key(),
            read_spacing: self.read_spacing().map(f32::to_bits),
            joined: joined.as_ref().and_then(Joining::cache_key),
            fit: self.boxes.inside(),
            typing: plan.typing_word,
            hide_deleted: self.hide_deleted,
            section_end: paragraph.section.is_some(),
        }
    }

    fn table_fingerprint(&mut self, style: &CellText) -> u64 {
        if let Some((_, value)) = self.table_keys.iter().rev().find(|(cached, _)| cached == style) {
            return *value;
        }
        let computed = format_hash(style);
        if self.table_keys.len() >= 64 {
            self.table_keys.clear();
        }
        self.table_keys.push((style.clone(), computed));
        computed
    }

    fn read_spacing(&self) -> Option<f32> {
        if self.opts.view == ViewMode::Read { self.opts.read_line_spacing } else { None }
    }

    fn environment<'p>(&'p self, plan: Shaping<'p>) -> ParaEnv<'p> {
        ParaEnv {
            doc: self.doc,
            width: plan.width,
            label: plan.label,
            fields: &self.fields,
            show_hidden: self.opts.show_hidden,
            field_codes: self.opts.field_codes,
            hide_deleted: self.hide_deleted,
            table: plan.table,
            proofing: self.opts.proofing.then_some(self.opts.proof),
            typing_word: plan.typing_word,
            numeral: self.opts.numeral,
            exclusions: plan.exclusions,
            space_before: plan.space_before,
            eq_number: plan.eq_number,
            read_line_spacing: self.read_spacing(),
            grid: self.grid,
            fit_objects: self.boxes.inside(),
            fitted: plan.fitted,
            joined: plan.joined,
        }
    }
}

fn inline_box(object: &InlineObject) -> Option<(u32, f32)> {
    let InlineObject::Shape { story: Some(id), w, float, .. } = object else { return None };
    (float.wrap == Wrap::Inline && float.rot == 0.).then_some((*id, *w))
}

struct WidthScope<'pass, 'doc> {
    ctx: &'pass mut Ctx<'doc>,
    saved: Option<f32>,
}
impl Drop for WidthScope<'_, '_> {
    fn drop(&mut self) {
        self.ctx.pct_base = self.saved
    }
}

pub(crate) fn with_pct_base<T>(ctx: &mut Ctx, width: Option<f32>, layout: impl FnOnce(&mut Ctx) -> T) -> T {
    let scope = WidthScope { saved: ctx.pct_base, ctx };
    scope.ctx.pct_base = width;
    layout(scope.ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{PartKind, TextBody, para::ShapeKind, para_block, section::NumFormat};

    #[test]
    fn interrupted_nested_measurements_restore_the_outer_width() {
        let doc = Document::new();
        let opts = LayoutOptions::default();
        let mut cache = LayoutCache::new();
        let mut ctx = Ctx::new(&doc, &mut cache, &opts, FieldCtx::default(), 0);
        ctx.pct_base = Some(312.);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_pct_base(&mut ctx, Some(40.), |inner| {
                with_pct_base(inner, None, |width| assert_eq!(width.pct_base, None));
                assert_eq!(inner.pct_base, Some(40.));
                panic!("interrupted measurement")
            })
        }));
        assert!(result.is_err());
        assert_eq!(ctx.pct_base, Some(312.));
    }

    #[test]
    fn fitted_text_box_cache_separates_page_field_contexts() {
        let mut doc = Document::from_text("Parent");
        let mut body = Paragraph::new();
        let field = InlineObject::Field { instr: "PAGE".into(), result: "1".into(), locked: false, dirty: false, code: false, form: String::new() };
        body.insert_object(0, field, &CharProps::default()).unwrap();
        let id = doc.add_part(PartKind::TextBox, vec![para_block(body)]);
        doc.parts.get_mut(&id).unwrap().body = TextBody { auto_fit: true, ..TextBody::default() };
        let mut host = Paragraph::new();
        let inline = InlineObject::Shape {
            kind: ShapeKind::TextBox,
            w: 100.,
            h: 20.,
            float: Float { wrap: Wrap::Inline, ..Float::default() },
            story: Some(id),
            fill: None,
            stroke: None,
            stroke_width: 0.,
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        };
        host.insert_object(0, inline, &CharProps::default()).unwrap();
        let opts = LayoutOptions::default();
        let mut cache = LayoutCache::new();
        let mut context = Ctx::new(&doc, &mut cache, &opts, FieldCtx::default(), 0);
        for (format, entries) in [(NumFormat::Decimal, 1), (NumFormat::CardinalText, 2), (NumFormat::CardinalText, 2)] {
            context.fields.page_format = format;
            assert_eq!(context.fitted_boxes(&host).len(), 1);
            assert_eq!(context.fitted.len(), entries);
        }
    }
}
