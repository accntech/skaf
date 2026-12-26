//! Resolve the formatting that layout will use. Start with document and
//! table defaults, apply the paragraph and character styles, then apply
//! direct formatting.

mod metrics;

use serde::{Deserialize, Serialize};

use crate::props::{
    Align, Border, Borders, CharProps, Highlight, LineSpacing, NumRef, ParaProps, Rgb, TAB_POS_EPS, TabAlign, TabStop, TextColor, ThemeFont,
    Underline, VertAlign,
};
use crate::styles::{StyleKind, StyleSheet};

/// Point distance for automatic spacing before or after a paragraph.
pub const AUTO_SPACING: f32 = 14.0;
/// Drop caps permit up to 22 inches of text separation.
pub const MAX_DROP_CAP_DISTANCE: f32 = 1584.0;

/// Effective run styling after applying defaults, style inheritance and direct overrides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedChar {
    // Text face and metrics.
    pub font: String,
    pub size: f32,
    pub font_cs: String,
    pub size_cs: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_ea: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_ea_theme: Option<ThemeFont>,
    #[serde(default)]
    pub kern: f32,
    pub spacing: f32,
    pub scale: f32,
    pub position: f32,
    pub vert_align: VertAlign,

    // Character emphasis.
    pub bold: bool,
    pub italic: bool,
    pub bold_cs: bool,
    pub italic_cs: bool,
    pub caps: bool,
    pub small_caps: bool,
    pub underline: Underline,
    pub underline_color: Option<Rgb>,
    pub strike: bool,
    pub double_strike: bool,
    #[serde(default)]
    pub emphasis: crate::props::EmphasisMark,

    // Glyph selection.
    pub rtl: bool,
    pub cs: bool,
    pub cs_off: bool,
    #[serde(default)]
    pub ligatures: Option<crate::props::Ligatures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeral_form: Option<crate::props::NumeralForm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeral_spacing: Option<crate::props::NumeralSpacing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contextual_alternates: Option<bool>,
    pub lang: Option<String>,
    pub no_proof: bool,

    // Visible surface effects.
    pub color: TextColor,
    pub highlight: Option<Rgb>,
    pub shading: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shading_mask: Option<crate::props::Shading>,
    pub border: Option<Border>,
    pub outline: bool,
    pub shadow: bool,
    pub emboss: bool,
    pub engrave: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_effects: Option<Box<crate::wordart::TextEffects>>,
    pub hidden: bool,
    #[serde(default)]
    pub spec_vanish: bool,

    // Annotations and revision references.
    pub link: Option<String>,
    pub ins: Option<u32>,
    pub del: Option<u32>,
    pub fmt: Option<u32>,
}

fn clamp(value: Option<f32>, missing: f32, low: f32, high: f32) -> f32 {
    match value {
        Some(n) if !n.is_nan() => n.clamp(low, high),
        _ => missing,
    }
}

fn finite(value: Option<f32>, missing: f32, low: f32, high: f32) -> f32 {
    clamp(value.filter(|n| n.is_finite()), missing, low, high)
}

/// Typography resolved for one script. Character decorations, revision marks
/// and paragraph styling are shared across script projections.
struct FaceMetrics<'a> {
    family: &'a str,
    size: f32,
    bold: bool,
    italic: bool,
}

impl<'a> FaceMetrics<'a> {
    fn from_props(run: &'a CharProps) -> [Self; 2] {
        use crate::props::DEFAULT_FONT_SIZE;
        use crate::styles::UNNAMED_FONT;

        let ordinary = Self {
            family: run.shown_font().unwrap_or(UNNAMED_FONT),
            size: clamp(run.size, DEFAULT_FONT_SIZE, 1., 1638.),
            bold: run.bold.unwrap_or(false),
            italic: run.italic.unwrap_or(false),
        };
        // When a run explicitly requests complex-script shaping, the
        // ordinary script's emphasis cannot supply missing complex flags.
        let inherit_weight = run.cs != Some(true);
        let complex = Self {
            family: run.font_cs.as_deref().or(run.font.as_deref()).unwrap_or(UNNAMED_FONT),
            size: clamp(run.size_cs, ordinary.size, 1., 1638.),
            bold: run.bold_cs.unwrap_or(inherit_weight && ordinary.bold),
            italic: run.italic_cs.unwrap_or(inherit_weight && ordinary.italic),
        };
        [ordinary, complex]
    }
}

impl From<&CharProps> for ResolvedChar {
    fn from(run: &CharProps) -> Self {
        let [ordinary, complex] = FaceMetrics::from_props(run);
        let decorated = run.text_effects.as_deref().map(|effect| effect.sanitized()).filter(|effect| !effect.is_empty());
        let shading_mask = match run.shading_detail.as_deref() {
            Some(detail) if detail.mask.preview() == run.shading => Some(detail.mask),
            _ => None,
        };
        Self {
            font: ordinary.family.to_owned(),
            size: ordinary.size,
            font_cs: complex.family.to_owned(),
            size_cs: complex.size,
            font_ea: run.font_ea.clone(),
            font_ea_theme: run.font_ea_theme,
            bold: ordinary.bold,
            italic: ordinary.italic,
            bold_cs: complex.bold,
            italic_cs: complex.italic,
            cs: run.cs == Some(true),
            cs_off: run.cs == Some(false),
            rtl: run.rtl == Some(true),
            underline: run.underline.unwrap_or_default(),
            underline_color: run.underline_color,
            strike: run.strike == Some(true),
            double_strike: run.double_strike == Some(true),
            vert_align: run.vert_align.unwrap_or_default(),
            outline: run.outline == Some(true),
            shadow: run.shadow == Some(true),
            emboss: run.emboss == Some(true),
            engrave: run.engrave == Some(true),
            text_effects: decorated.map(Box::new),
            spacing: clamp(run.spacing, 0., -100., 100.),
            scale: clamp(run.scale, 100., 1., 600.),
            position: clamp(run.position, 0., -800., 800.),
            kern: finite(run.kern, 0., 0., 1638.),
            caps: run.caps == Some(true),
            small_caps: run.small_caps == Some(true),
            hidden: run.hidden == Some(true),
            spec_vanish: run.spec_vanish == Some(true),
            color: run.color.unwrap_or_default(),
            highlight: run.highlight.and_then(Highlight::rgb),
            shading: run.shading,
            shading_mask,
            border: run.border.filter(Border::is_visible),
            emphasis: run.emphasis.unwrap_or_default(),
            ligatures: run.ligatures,
            numeral_form: run.numeral_form,
            numeral_spacing: run.numeral_spacing,
            contextual_alternates: run.contextual_alternates,
            ins: run.ins,
            del: run.del,
            fmt: run.fmt_change.as_ref().map(|change| change.edit.revision),
            link: run.link.clone(),
            lang: run.lang.clone(),
            no_proof: run.no_proof == Some(true),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPara {
    // Paragraph identity and leading edge.
    pub style: String,
    pub bidi: bool,
    pub align: Align,
    pub kashida: crate::props::Kashida,
    pub indent_left: f32,
    pub indent_right: f32,
    pub indent_first: f32,
    #[serde(default)]
    pub indent_chars: [f32; 3],
    pub mirror_indents: bool,
    #[serde(default = "default_adjust_right_indent")]
    pub adjust_right_indent: bool,

    // Spacing and tab stops.
    pub space_before: f32,
    pub space_after: f32,
    #[serde(default)]
    pub before_auto: bool,
    #[serde(default)]
    pub after_auto: bool,
    #[serde(default)]
    pub space_lines: [f32; 2],
    pub line_spacing: LineSpacing,
    pub contextual_spacing: bool,
    pub tabs: Vec<TabStop>,

    // Pagination.
    pub keep_next: bool,
    pub keep_lines: bool,
    pub page_break_before: bool,
    pub widow_control: bool,
    pub suppress_line_numbers: bool,

    // Structural and local formatting.
    pub outline_level: Option<u8>,
    pub numbering: Option<NumRef>,
    pub drop_cap: u8,
    #[serde(default)]
    pub drop_cap_margin: bool,
    #[serde(default)]
    pub drop_cap_distance: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_cap_font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<crate::props::TextFrame>,

    // Box decoration.
    pub shading: Option<Rgb>,
    pub borders: Option<Borders>,
    #[serde(default)]
    pub padding: [f32; 4],

    // Line formation.
    pub suppress_hyphens: bool,
    pub kinsoku: bool,
    pub word_wrap: bool,
    pub overflow_punct: bool,
    pub top_line_punct: bool,
    pub auto_space_de: bool,
    pub auto_space_dn: bool,
    pub snap_to_grid: bool,
}

// Older documents omit this flag and use the enabled default.
fn default_adjust_right_indent() -> bool {
    true
}

pub const LINE_UNIT: f32 = 12.;
const MAX_SPACE: f32 = 1584.;
const MAX_INDENT: f32 = 1584.;
const MAX_LINES: f32 = MAX_SPACE / LINE_UNIT;

fn adjust_relative<'a>(unit: f32, limits: std::ops::RangeInclusive<f32>, positions: impl Iterator<Item = (&'a mut f32, f32)>) {
    for (absolute, count) in positions {
        if count.is_finite() && count != 0. {
            *absolute = (unit * count).clamp(*limits.start(), *limits.end());
        }
    }
}

impl ResolvedPara {
    pub fn visual_indents(&self) -> (f32, f32) {
        match self.bidi {
            true => (self.indent_right, self.indent_left),
            false => (self.indent_left, self.indent_right),
        }
    }

    pub fn set_char_unit(&mut self, size: f32) {
        let points = finite(Some(size), 12., 1., 1638.);
        let indents = [&mut self.indent_left, &mut self.indent_right, &mut self.indent_first];
        adjust_relative(points, -MAX_INDENT..=MAX_INDENT, indents.into_iter().zip(self.indent_chars));
    }

    pub fn set_line_unit(&mut self, line: f32) {
        let points = finite(Some(line), LINE_UNIT, 1., MAX_SPACE);
        let spaces = [(&mut self.space_before, self.before_auto), (&mut self.space_after, self.after_auto)];
        let explicit = spaces.into_iter().zip(self.space_lines).filter_map(|((target, auto), count)| (!auto).then_some((target, count)));
        adjust_relative(points, 0.0..=MAX_SPACE, explicit);
    }

    fn from(paragraph: ParaProps, style: &str) -> Self {
        let indentation = |n| clamp(n, 0., -MAX_INDENT, MAX_INDENT);
        let line_spacing = match paragraph.line_spacing.unwrap_or_default() {
            LineSpacing::Multiple(n) => LineSpacing::Multiple(finite(Some(n), 1., 0.06, MAX_LINES)),
            LineSpacing::Physical { length: n, exact: false } => LineSpacing::minimum(finite(Some(n), 0., 0., MAX_SPACE)),
            LineSpacing::Physical { length: n, exact: true } => LineSpacing::fixed(finite(Some(n), LINE_UNIT, 0.7, MAX_SPACE)),
        };
        let spacing = |automatic, points| if automatic { AUTO_SPACING } else { clamp(points, 0., 0., MAX_SPACE) };
        let before_auto = paragraph.space_before_auto == Some(true);
        let after_auto = paragraph.space_after_auto == Some(true);
        let mut tabs = paragraph.tabs.unwrap_or_default();
        tabs.retain(|t| t.pos.is_finite() && !matches!(t.appearance.align, TabAlign::Clear));
        tabs.sort_by(|l, r| l.pos.total_cmp(&r.pos));
        let padding = paragraph.borders.map_or([0.; 4], |border| {
            [border.outer[0], border.outer[3], border.outer[2], border.outer[1]].map(|side| match side {
                Some(side) if !side.is_visible() => finite(Some(side.metrics.space), 0., 0., MAX_SPACE),
                _ => 0.,
            })
        });
        let drop_cap = paragraph.drop_cap.unwrap_or_default().min(10);
        let frame = match paragraph.frame {
            Some(mut frame) if drop_cap == 0 && [frame.extent.w, frame.extent.h] != [Some(0.); 2] => {
                frame.extent.w = frame.extent.w.filter(|n| n.is_finite() && *n != 0.);
                frame.extent.h = frame.extent.h.filter(|n| n.is_finite() && *n != 0.);
                Some(frame)
            }
            _ => None,
        };
        Self {
            style: style.into(),
            indent_left: indentation(paragraph.indent_left),
            indent_right: indentation(paragraph.indent_right),
            indent_first: indentation(paragraph.indent_first),
            bidi: paragraph.bidi == Some(true),
            align: paragraph.align.unwrap_or_default(),
            kashida: paragraph.kashida.unwrap_or_default(),
            mirror_indents: paragraph.mirror_indents == Some(true),
            adjust_right_indent: paragraph.adjust_right_indent != Some(false),
            contextual_spacing: paragraph.contextual_spacing == Some(true),
            line_spacing,
            tabs,
            before_auto,
            after_auto,
            space_before: spacing(before_auto, paragraph.space_before),
            space_after: spacing(after_auto, paragraph.space_after),
            keep_next: paragraph.keep_next == Some(true),
            keep_lines: paragraph.keep_lines == Some(true),
            page_break_before: paragraph.page_break_before == Some(true),
            widow_control: paragraph.widow_control != Some(false),
            numbering: paragraph.numbering.filter(|list| list.num() != 0),
            outline_level: paragraph.outline_level.filter(|&level| level < 9),
            shading: paragraph.shading,
            borders: paragraph.borders.filter(Borders::any_visible),
            padding,
            drop_cap,
            drop_cap_margin: paragraph.drop_cap_margin == Some(true),
            drop_cap_distance: finite(paragraph.drop_cap_distance, 0., 0., MAX_DROP_CAP_DISTANCE),
            drop_cap_font: paragraph.drop_cap_font.filter(|name| !name.trim().is_empty()),
            frame,
            suppress_hyphens: paragraph.suppress_hyphens == Some(true),
            suppress_line_numbers: paragraph.suppress_line_numbers == Some(true),
            kinsoku: paragraph.kinsoku != Some(false),
            word_wrap: paragraph.word_wrap != Some(false),
            overflow_punct: paragraph.overflow_punct != Some(false),
            top_line_punct: paragraph.top_line_punct == Some(true),
            auto_space_de: paragraph.auto_space_de != Some(false),
            auto_space_dn: paragraph.auto_space_dn != Some(false),
            snap_to_grid: paragraph.snap_to_grid != Some(false),
            indent_chars: [paragraph.indent_left_chars, paragraph.indent_right_chars, paragraph.indent_first_chars]
                .map(|value| finite(value, 0., -MAX_INDENT, MAX_INDENT)),
            space_lines: [paragraph.space_before_lines, paragraph.space_after_lines].map(|value| finite(value, 0., 0., MAX_LINES)),
        }
    }
}

/// All paragraph style operations use the same tab tolerance. Large layers
/// sort their tab keys once and use binary searches for displaced stops.
fn apply_para(base: &mut ParaProps, patch: &ParaProps) {
    base.overlay_without_tabs(patch);
    if let Some(replacement) = patch.tabs.as_deref() {
        let tabs = base.tabs.get_or_insert_with(Vec::new);
        if !tabs.is_empty() {
            if replacement.len() <= 8 {
                tabs.retain(|t| replacement.iter().all(|candidate| !adjacent(t.pos, candidate.pos)));
            } else {
                let mut keys: Vec<f32> = replacement.iter().map(|t| t.pos).filter(|p| p.is_finite()).collect();
                keys.sort_unstable_by(f32::total_cmp);
                tabs.retain(|t| {
                    let right = keys.partition_point(|&pos| pos < t.pos);
                    let left = right.checked_sub(1).and_then(|pos| keys.get(pos));
                    left.into_iter().chain(keys.get(right)).all(|&pos| !adjacent(t.pos, pos))
                });
            }
        }
        tabs.extend_from_slice(replacement);
    }
}

fn adjacent(left: f32, right: f32) -> bool {
    (left - right).abs() < TAB_POS_EPS
}

impl StyleSheet {
    fn cascade<'a>(&'a self, starting: Option<&'a crate::styles::Style>, kinds: &[StyleKind], mut apply: impl FnMut(&'a crate::styles::Style)) {
        if let Some(leaf) = starting {
            for style in self.ancestors(leaf).iter().rev() {
                if kinds.contains(&style.kind) {
                    apply(style);
                }
            }
        }
    }

    fn paragraph_layers<'a>(&'a self, id: &str, apply: impl FnMut(&'a crate::styles::Style)) {
        self.cascade(self.get(id).or_else(|| self.get("Normal")), &[StyleKind::Paragraph], apply);
    }

    pub fn para_style_props(&self, id: &str) -> (ParaProps, CharProps) {
        let mut para = self.default_para.clone();
        let mut chars = CharProps::default();
        chars.apply_style(&self.default_chr);
        self.paragraph_layers(id, |style| {
            apply_para(&mut para, &style.para);
            chars.apply_style(&style.chr);
        });
        para.style = None;
        (para, chars)
    }

    fn char_layers<'a>(&'a self, para: Option<&str>, span: Option<&str>, mut apply: impl FnMut(&'a CharProps)) {
        self.paragraph_layers(para.unwrap_or("Normal"), |style| apply(&style.chr));
        if let Some(id) = span {
            self.cascade(self.get(id), &[StyleKind::Paragraph, StyleKind::Character], |style| apply(&style.chr));
        }
    }

    /// Get the effective language without allocating the rest of the resolved formatting.
    pub fn language_of<'a>(&'a self, paragraph: Option<&str>, run: &'a CharProps) -> Option<&'a str> {
        if let Some(direct) = run.lang.as_deref() {
            return Some(direct);
        }
        let mut language = self.default_chr.lang.as_deref();
        self.char_layers(paragraph, run.style.as_deref(), |layer| {
            if let Some(tag) = layer.lang.as_deref() {
                language = Some(tag);
            }
        });
        language
    }

    pub fn table_para_patch(&self, paragraph: &ParaProps, table: &ParaProps) -> ParaProps {
        let mut base = self.default_para.clone();
        let mut applied = base.clone();
        applied.overlay(table);
        self.paragraph_layers(paragraph.style.as_deref().unwrap_or("Normal"), |style| {
            apply_para(&mut base, &style.para);
            apply_para(&mut applied, &style.para);
        });
        applied.style = None;
        base.style = None;
        applied.formatting_difference(&base)
    }

    pub fn table_char_patch(&self, para: Option<&str>, span: Option<&str>, table: &CharProps) -> CharProps {
        let mut base = CharProps::default();
        base.apply_style(&self.default_chr);
        let mut applied = base.clone();
        applied.apply_style(table);
        applied.style.clone_from(&base.style);
        self.char_layers(para, span, |properties| {
            applied.apply_style(properties);
            base.apply_style(properties);
        });
        applied.formatting_difference(&base)
    }

    pub fn resolve_para(&self, paragraph: &ParaProps) -> ResolvedPara {
        self.resolve_para_in(paragraph, None)
    }

    pub fn resolve_para_in(&self, paragraph: &ParaProps, table: Option<&ParaProps>) -> ResolvedPara {
        let mut combined = self.default_para.clone();
        if let Some(table) = table {
            combined.overlay(table);
        }
        let id = paragraph.style.as_deref().unwrap_or("Normal");
        self.paragraph_layers(id, |style| apply_para(&mut combined, &style.para));
        apply_para(&mut combined, paragraph);
        let mut output = ResolvedPara::from(combined, id);
        if output.indent_chars != [0.; 3] {
            output.set_char_unit(self.resolve_char(Some(id), &CharProps::default()).size);
        }
        if output.space_lines != [0.; 2] {
            output.set_line_unit(LINE_UNIT);
        }
        output
    }

    pub fn resolve_char(&self, paragraph: Option<&str>, run: &CharProps) -> ResolvedChar {
        self.resolve_char_layers(paragraph, run, std::iter::once(&self.default_chr))
    }

    pub fn resolve_char_in(&self, paragraph: Option<&str>, table: Option<&CharProps>, run: &CharProps) -> ResolvedChar {
        self.resolve_char_layers(paragraph, run, std::iter::once(&self.default_chr).chain(table))
    }

    fn resolve_char_layers<'a>(&self, paragraph: Option<&str>, run: &CharProps, base: impl IntoIterator<Item = &'a CharProps>) -> ResolvedChar {
        let mut combined = CharProps::default();
        for layer in base {
            combined.apply_style(layer);
        }
        self.char_layers(paragraph, run.style.as_deref(), |style| combined.apply_style(style));
        combined.sym_font = None;
        combined.apply_style(run);
        let mut result = ResolvedChar::from(&combined);
        result.fmt = run.fmt_change.as_ref().map(|change| change.edit.revision);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::styles::{Style, UNNAMED_FONT};

    #[test]
    fn borrowed_language_lookup_uses_character_precedence() {
        let mut styles = StyleSheet::builtin();
        styles.default_chr.lang = Some("de-DE".into());
        let run = CharProps { lang: Some(String::new()), ..CharProps::default() };
        assert_eq!(styles.language_of(Some("Normal"), &run), Some(""));
        assert_eq!(styles.language_of(Some("Normal"), &run), styles.resolve_char(Some("Normal"), &run).lang.as_deref());
        let inherited = CharProps { style: Some("missing-style".into()), ..CharProps::default() };
        for paragraph in [Some("Normal"), Some("missing-style"), None] {
            assert_eq!(styles.language_of(paragraph, &inherited), styles.resolve_char(paragraph, &inherited).lang.as_deref());
        }
    }

    fn numbered_tabs(coords: &[f32]) -> Vec<TabStop> {
        coords.iter().map(|&pos| TabStop { pos, appearance: From::from((TabAlign::Left, Default::default())) }).collect()
    }

    #[test]
    fn superscript_and_subscript_retain_half_point_measurements() {
        let plain = ResolvedChar::from(&CharProps { size: Some(11.), ..Default::default() });
        assert_eq!(plain.draw_size(), 11.);
        let samples =
            [(8., 5.), (9., 6.), (10., 6.5), (11., 7.), (12., 8.), (13., 8.5), (14., 9.), (16., 10.5), (20., 13.), (24., 15.5), (36., 23.5)];
        for alignment in [VertAlign::Superscript, VertAlign::Subscript] {
            for (size, expected) in samples {
                let run = ResolvedChar::from(&CharProps { size: Some(size), vert_align: Some(alignment), ..Default::default() });
                assert_eq!(run.draw_size(), expected, "{alignment:?} at {size}");
            }
        }
    }

    #[test]
    fn normal_fallback_keeps_the_unrecognized_style_identifier() {
        let mut sheet = StyleSheet::builtin();
        sheet.default_para.space_after = Some(10.);
        let normal = sheet.get_mut("Normal").unwrap();
        normal.chr.size = Some(13.);
        normal.para.space_after = Some(2.);
        let mut named = ParaProps { style: Some("Missing".into()), ..Default::default() };
        let unnamed = sheet.resolve_para(&ParaProps::default());
        let inherited = sheet.resolve_para(&named);
        assert_eq!((inherited.style.as_str(), inherited.space_after, inherited.line_spacing), ("Missing", 2., unnamed.line_spacing));
        assert_eq!(sheet.resolve_char(named.style.as_deref(), &CharProps::default()).size, 13.);
        named.space_after = Some(7.);
        assert_eq!(sheet.resolve_para(&named).space_after, 7.);
    }

    #[test]
    fn run_styles_override_paragraph_styles_and_direct_values_win() {
        let sheet = StyleSheet::builtin();
        let heading = ParaProps { style: Some("Heading1".into()), ..Default::default() };
        let para = sheet.resolve_para(&heading);
        assert_eq!((para.keep_next, para.outline_level, para.space_after), (true, Some(0), 4.));
        let run = CharProps::default();
        let base = sheet.resolve_char(heading.style.as_deref(), &run);
        assert_eq!((base.size, base.font.as_str()), (20., crate::styles::HEADING_FONT));
        let direct = CharProps { size: Some(30.), ..run.clone() };
        assert_eq!(sheet.resolve_char(heading.style.as_deref(), &direct).size, 30.);
        let combined = CharProps { italic: Some(true), style: Some("Strong".into()), ..run.clone() };
        let base = sheet.resolve_char(None, &combined);
        assert_eq!((base.bold, base.italic, base.size), (true, true, 12.));
        assert_eq!(sheet.resolve_char(Some("Missing"), &run).size, 12.);
    }

    #[test]
    fn symbols_and_revision_snapshots_apply_only_to_direct_formatting() {
        use crate::props::PropChange;
        let mut sheet = StyleSheet::builtin();
        sheet.get_mut("Normal").unwrap().chr.sym_font = Some("Wingdings".into());
        sheet.get_mut("Heading1").unwrap().chr.fmt_change = PropChange::boxed(3, CharProps::default());
        sheet.get_mut("Strong").unwrap().chr.fmt_change = PropChange::boxed(4, CharProps::default());
        let mut direct = CharProps::default();
        assert_eq!(sheet.resolve_char(Some("Heading1"), &direct).fmt, None);
        assert_eq!(sheet.resolve_char(None, &direct).font, crate::styles::BODY_FONT);
        direct.style = Some("Strong".into());
        assert_eq!(sheet.resolve_char(None, &direct).fmt, None);
        direct.sym_font = Some("Wingdings".into());
        direct.fmt_change = PropChange::boxed(7, CharProps::default());
        let effective = sheet.resolve_char(Some("Heading1"), &direct);
        assert_eq!((effective.font.as_str(), effective.fmt), ("Wingdings", Some(7)));
        assert_eq!(ResolvedChar::from(&CharProps::default()).font, UNNAMED_FONT);
    }

    #[test]
    fn nonfinite_numeric_properties_do_not_enter_layout() {
        let sheet = StyleSheet::builtin();
        let para = ParaProps {
            indent_left: Some(f32::INFINITY),
            indent_right: Some(f32::NAN),
            line_spacing: Some(LineSpacing::Multiple(f32::NAN)),
            ..Default::default()
        };
        let result = sheet.resolve_para(&para);
        assert_eq!((result.indent_left, result.indent_right, result.line_spacing), (MAX_INDENT, 0., LineSpacing::Multiple(1.)));
        let run = CharProps { size: Some(-4.), position: Some(f32::NAN), kern: Some(f32::INFINITY), ..Default::default() };
        let resolved = sheet.resolve_char(None, &run);
        assert_eq!((resolved.size, resolved.position, resolved.kern), (1., 0., 0.));
    }

    #[test]
    fn table_layers_fall_between_defaults_and_named_styles() {
        let mut sheet = StyleSheet::builtin();
        let red = TextColor::explicit(Rgb(193, 0, 0));
        let blue = TextColor::explicit(Rgb(0, 0, 255));
        sheet.upsert(Style {
            id: "Wide".into(),
            based_on: Some("Normal".into()),
            para: ParaProps { space_after: Some(12.), ..Default::default() },
            chr: CharProps { color: Some(blue), ..Default::default() },
            ..Default::default()
        });
        let table_p = ParaProps { space_after: Some(0.), line_spacing: Some(LineSpacing::Multiple(1.)), ..Default::default() };
        let table_c = CharProps { bold: Some(true), color: Some(red), size: Some(9.), ..Default::default() };
        for (id, table, after, spacing) in [("Normal", None, 8., 1.15), ("Normal", Some(&table_p), 0., 1.), ("Wide", Some(&table_p), 12., 1.)] {
            let p = ParaProps { style: Some(id.into()), ..Default::default() };
            let fields = sheet.resolve_para_in(&p, table);
            assert_eq!((fields.space_after, fields.line_spacing), (after, LineSpacing::Multiple(spacing)));
        }
        for (name, expected) in [("Normal", red), ("Wide", blue)] {
            let observed = sheet.resolve_char_in(Some(name), Some(&table_c), &CharProps::default());
            assert_eq!((observed.color, observed.size, observed.bold), (expected, 9., true));
        }
        let mut p = ParaProps { style: Some("Wide".into()), space_after: Some(3.), ..Default::default() };
        assert_eq!(sheet.resolve_para_in(&p, Some(&table_p)).space_after, 3.);
        let run = CharProps { style: Some("Emphasis".into()), bold: Some(false), ..Default::default() };
        let formatted = sheet.resolve_char_in(Some("Wide"), Some(&table_c), &run);
        assert_eq!((formatted.bold, formatted.italic), (false, true));
        let normal = sheet.get_mut("Normal").unwrap();
        normal.para.space_after = Some(10.);
        normal.chr.size = Some(11.);
        p.style = None;
        p.space_after = None;
        assert_eq!(sheet.resolve_para_in(&p, Some(&table_p)).space_after, 10.);
        assert_eq!(sheet.resolve_char_in(None, Some(&table_c), &CharProps::default()).size, 11.);
        assert!(sheet.table_para_patch(&p, &table_p).space_after.is_none());
        let patch = sheet.table_char_patch(Some("Wide"), Some("Emphasis"), &table_c);
        assert_eq!((patch.bold, patch.color, patch.size, patch.italic), (Some(true), None, None, None));
    }

    #[test]
    fn direct_tabs_inherit_and_clear_with_a_strict_tolerance() {
        let sheet = StyleSheet::builtin();
        let properties = ParaProps { style: Some("Header".into()), tabs: Some(numbered_tabs(&[100.])), ..Default::default() };
        let original = sheet.resolve_para(&properties);
        assert_eq!(original.tabs.len(), 3);
        assert_eq!(original.tabs[0].pos, 100.);
        let mut sheet = StyleSheet::empty();
        sheet.default_para.tabs = Some(numbered_tabs(&[100.49, 100.5]));
        let mut positions: Vec<_> = (200..208).rev().map(|n| n as f32).collect();
        positions.push(f32::NAN);
        let mut direct = numbered_tabs(&positions);
        direct.push(TabStop { pos: 100., appearance: From::from((TabAlign::Clear, Default::default())) });
        let result = sheet.resolve_para(&ParaProps { tabs: Some(direct), ..Default::default() });
        assert_eq!(result.tabs.iter().map(|tab| tab.pos).collect::<Vec<_>>(), [100.5, 200., 201., 202., 203., 204., 205., 206., 207.]);
    }

    #[test]
    fn older_resolved_paragraphs_default_to_no_padding() {
        let expected = StyleSheet::empty().resolve_para(&ParaProps::default());
        let mut record = serde_json::to_value(&expected).unwrap();
        record.as_object_mut().unwrap().remove("padding");
        let observed = serde_json::from_value::<ResolvedPara>(record).unwrap();
        assert_eq!(observed.padding, [0.; 4]);
        assert_eq!(observed, expected);
    }
}
