//! Supported direct-import character and paragraph properties.
use super::{El, toggle};
use document::{
    Align, CharProps, ParaProps, Rgb, TextColor,
    props::{
        Border, BorderStyle, Borders, CombineBrackets, EastAsianLayout, EmphasisMark, Highlight, Kashida, Ligatures, LineSpacing, NumRef,
        NumeralForm, NumeralSpacing, RunShading, Shading, ShadingPattern, ShadingTheme, ShadingThemeColor, TabAlign, TabLeader, TabStop, ThemeFont,
        Underline, VertAlign,
    },
};

pub(super) fn leaf(node: &El, keys: &[&str]) -> Option<()> {
    (node.elements().next().is_none() && node.attrs.iter().all(|(key, _)| keys.contains(&key.as_str()))).then_some(())
}

pub(super) fn value(node: &El) -> Option<&str> {
    leaf(node, &["w:val"])?;
    node.attr("w:val")
}

pub(super) fn flag(node: &El) -> Option<bool> {
    leaf(node, &["w:val"])?;
    toggle(node.attr("w:val"))
}

/// Convert an optional value without discarding invalid values.
pub(super) fn optional<A, B>(input: Option<A>, parse: impl FnOnce(A) -> Option<B>) -> Option<Option<B>> {
    match input {
        Some(value) => Some(Some(parse(value)?)),
        None => Some(None),
    }
}

pub(super) fn measure(value: &str, unit: f32, min: i32, max: i32) -> Option<f32> {
    let n: i32 = value.parse().ok()?;
    (min..=max).contains(&n).then_some(n as f32 / unit)
}

pub(super) fn twips(value: &str) -> Option<f32> {
    measure(value, 20., -31680, 31680)
}

pub(super) fn align(value: &str) -> Option<Align> {
    Some(match value {
        "left" | "start" => Align::Left,
        "right" | "end" => Align::Right,
        "center" => Align::Center,
        "both" | "justify" | "lowKashida" | "mediumKashida" | "highKashida" => Align::Justify,
        "distribute" => Align::Distribute,
        _ => return None,
    })
}

pub(super) fn border(node: &El) -> Option<Border> {
    let style = BorderStyle::try_from_ooxml(node.attr("w:val")?)?;
    let width = measure(node.attr("w:sz").unwrap_or("4"), 8., 0, 768)?;
    border_geometry(node, style, width)
}

pub(super) fn border_geometry(node: &El, style: BorderStyle, width: f32) -> Option<Border> {
    leaf(node, &["w:val", "w:sz", "w:space", "w:color", "w:frame", "w:shadow"])?;
    for key in ["w:frame", "w:shadow"] {
        optional(node.attr(key), |value| toggle(Some(value)))?;
    }
    let color = match node.attr("w:color") {
        None | Some("auto") => None,
        Some(v) if v.len() == 6 => Some(Rgb::parse(v)?),
        _ => return None,
    };
    Some(Border { style, color, metrics: From::from((width, measure(node.attr("w:space").unwrap_or("0"), 1., 0, 31)?)) })
}

pub(super) fn borders(node: &El) -> Option<Borders> {
    if !node.attrs.is_empty() && !(node.name == "w:pgBorders" && node.attrs.len() == 1 && node.attr("w:offsetFrom") == Some("text")) {
        return None;
    }
    let table_edges = matches!(node.name.as_str(), "w:tblBorders" | "w:tcBorders");
    let mut edges = Borders::default();
    for edge in node.elements() {
        let slot = match edge.name.as_str() {
            "w:top" => &mut edges.outer[0],
            "w:left" => &mut edges.outer[3],
            // Transitional left/right and Strict start/end are equivalent
            // table edges, including when bidiVisual reverses their display.
            "w:start" if table_edges => &mut edges.outer[3],
            "w:bottom" => &mut edges.outer[2],
            "w:right" => &mut edges.outer[1],
            "w:end" if table_edges => &mut edges.outer[1],
            "w:between" | "w:insideH" => &mut edges.seams[0],
            "w:insideV" => &mut edges.seams[1],
            _ => return None,
        };
        if slot.replace(border(edge)?).is_some() {
            return None;
        }
    }
    Some(edges)
}

pub(super) fn shading(node: &El) -> Option<Rgb> {
    // Cell styles and direct cell formatting both receive the resolved fill.
    leaf(node, &["w:val", "w:color", "w:fill", "w:themeFill", "w:themeFillTint", "w:themeFillShade"])?;
    let fill = node.attr("w:fill")?;
    if !matches!(node.attr("w:val"), None | Some("clear")) || !matches!(node.attr("w:color"), None | Some("auto")) || fill.len() != 6 {
        return None;
    }
    Rgb::parse(fill)
}

fn paragraph_shading(node: &El, props: &mut ParaProps) -> Option<()> {
    leaf(node, &["w:val", "w:color", "w:fill"])?;
    let detail = parse_shading(node)?;
    props.shading = detail.preview();
    props.shading_detail = needs_shading_detail(&detail).then_some(detail);
    Some(())
}

fn parse_shading(node: &El) -> Option<Shading> {
    let color = |key| match node.attr(key) {
        None | Some("auto") => Some(None),
        Some(rgb) if rgb.len() == 6 => Some(Some(Rgb::parse(rgb)?)),
        _ => None,
    };
    Some(Shading {
        pattern: ShadingPattern::from_ooxml(node.attr("w:val").unwrap_or("clear"))?,
        foreground: color("w:color")?,
        background: color("w:fill")?,
    })
}

fn needs_shading_detail(shading: &Shading) -> bool {
    shading.pattern != ShadingPattern::Clear || shading.foreground.is_some() || shading.background.is_none()
}

fn run_shading(node: &El, props: &mut CharProps) -> Option<()> {
    leaf(node, &["w:val", "w:color", "w:fill", "w:themeColor", "w:themeTint", "w:themeShade", "w:themeFill", "w:themeFillTint", "w:themeFillShade"])?;
    let mask = parse_shading(node)?;
    let theme = |slot, tint, shade| {
        optional(node.attr(slot), |name| {
            let byte = |key| optional(node.attr(key), |text| (text.len() == 2).then(|| u8::from_str_radix(text, 16).ok()).flatten());
            Some(ShadingThemeColor { slot: ShadingTheme::from_ooxml(name)?, tint: byte(tint)?, shade: byte(shade)? })
        })
    };
    let foreground_theme = theme("w:themeColor", "w:themeTint", "w:themeShade")?;
    let background_theme = theme("w:themeFill", "w:themeFillTint", "w:themeFillShade")?;
    props.shading = mask.preview();
    props.shading_detail = (needs_shading_detail(&mask) || foreground_theme.is_some() || background_theme.is_some())
        .then(|| std::sync::Arc::new(RunShading { mask, foreground_theme, background_theme }));
    Some(())
}

fn font_family(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let limit = value.floor_char_boundary(value.len().min(256));
    let bounded = &value[..limit];
    let family = if limit < value.len() { bounded.rsplit_once(';').map_or(bounded, |(families, _)| families.trim_end()) } else { bounded };
    Some(family.to_owned())
}

pub(super) fn character(root: &El) -> Option<CharProps> {
    character_with(root, |_, _| None)
}

pub(super) fn character_with(root: &El, mut extended: impl FnMut(&El, &mut CharProps) -> Option<()>) -> Option<CharProps> {
    if !root.attrs.is_empty() {
        return None;
    }
    let mut p = CharProps::default();
    for node in root.elements() {
        let toggle = match node.name.as_str() {
            "w:b" => &mut p.bold,
            "w:bCs" => &mut p.bold_cs,
            "w:i" => &mut p.italic,
            "w:iCs" => &mut p.italic_cs,
            "w:caps" => &mut p.caps,
            "w:smallCaps" => &mut p.small_caps,
            "w:strike" => &mut p.strike,
            "w:dstrike" => &mut p.double_strike,
            "w:outline" => &mut p.outline,
            "w:shadow" => &mut p.shadow,
            "w:emboss" => &mut p.emboss,
            "w:imprint" => &mut p.engrave,
            "w:noProof" => &mut p.no_proof,
            "w:snapToGrid" => &mut p.snap_to_grid,
            "w:vanish" => &mut p.hidden,
            "w:webHidden" => &mut p.web_hidden,
            "w:specVanish" => &mut p.spec_vanish,
            "w:rtl" => &mut p.rtl,
            "w:cs" => &mut p.cs,
            _ => {
                match node.name.as_str() {
                    "w:rStyle" => p.style = Some(value(node)?.to_owned()),
                    "w:rFonts" => {
                        leaf(
                            node,
                            &["w:hint", "w:ascii", "w:hAnsi", "w:cs", "w:eastAsia", "w:asciiTheme", "w:hAnsiTheme", "w:eastAsiaTheme", "w:cstheme"],
                        )?;
                        let ascii = node.attr("w:ascii");
                        let ansi = node.attr("w:hAnsi");
                        if ascii.zip(ansi).is_some_and(|(a, b)| a != b && node.attr("w:asciiTheme").is_none()) {
                            return None;
                        }
                        p.font = ascii.or(ansi).and_then(font_family);
                        p.font_ea = node.attr("w:eastAsia").and_then(font_family);
                        p.font_cs = node.attr("w:cs").filter(|s| s.len() <= 256).and_then(font_family);
                        p.font_ascii_theme = optional(node.attr("w:asciiTheme"), ThemeFont::parse)?;
                        if ascii.is_none() || p.font_ascii_theme.is_some() {
                            p.font_hansi_theme = optional(node.attr("w:hAnsiTheme"), ThemeFont::parse)?;
                        }
                        p.font_ea_theme = optional(node.attr("w:eastAsiaTheme"), ThemeFont::parse)?;
                        p.font_cs_theme = optional(node.attr("w:cstheme"), ThemeFont::parse)?;
                    }
                    "w:sz" => p.size = measure(value(node)?, 2., 2, 3276),
                    "w:szCs" => p.size_cs = measure(value(node)?, 2., 2, 3276),
                    "w:kern" => p.kern = measure(value(node)?, 2., 0, 3276),
                    "w:position" => p.position = measure(value(node)?, 2., -3168, 3168),
                    "w:spacing" => p.spacing = Some(twips(value(node)?)?),
                    "w:w" => p.scale = value(node)?.parse::<i32>().ok().map(|n| n.clamp(1, 600) as f32),
                    "w:u" => {
                        leaf(node, &["w:val", "w:color"])?;
                        if let Some(wire) = node.attr("w:val") {
                            let u = Underline::from_ooxml(wire);
                            p.underline = (u.ooxml() == wire).then_some(u);
                        }
                        p.underline_color = optional(node.attr("w:color"), Rgb::parse)?;
                    }
                    "w:color" => {
                        let wire = value(node)?;
                        p.color = if wire == "auto" { Some(TextColor::Auto) } else { Rgb::parse(wire).map(TextColor::explicit) };
                    }
                    "w:bdr" => p.border = Some(border(node)?),
                    "w:shd" => run_shading(node, &mut p)?,
                    "w:highlight" => {
                        let wire = value(node)?;
                        let highlight = Highlight::from_ooxml(wire);
                        p.highlight = (highlight.ooxml() == wire).then_some(highlight);
                    }
                    "w:vertAlign" => {
                        p.vert_align = Some(match value(node)? {
                            "baseline" => VertAlign::Baseline,
                            "superscript" => VertAlign::Superscript,
                            "subscript" => VertAlign::Subscript,
                            _ => return None,
                        });
                    }
                    "w:em" => {
                        let value = value(node)?;
                        let kind = EmphasisMark::from_ooxml(value);
                        p.emphasis = Some(kind);
                    }
                    "w:eastAsianLayout" => {
                        leaf(node, &["w:id", "w:combine", "w:combineBrackets", "w:vert", "w:vertCompress"])?;
                        let flag = |key| node.attr(key).and_then(|v| toggle(Some(v)));
                        let layout = EastAsianLayout {
                            id: node.attr("w:id").and_then(|v| v.parse().ok()),
                            combine_form: From::from((flag("w:combine"), node.attr("w:combineBrackets").and_then(CombineBrackets::from_ooxml))),
                            vertical_form: From::from((flag("w:vert"), flag("w:vertCompress"))),
                        };
                        p.east_asian_layout = (layout != EastAsianLayout::default()).then_some(layout);
                    }
                    "w14:textFill" | "w14:textOutline" | "w14:shadow" | "w14:glow" | "w14:reflection" | "w14:props3d" => {
                        crate::text_art::read(node, p.text_effects.get_or_insert_with(Default::default))?;
                    }
                    "w14:ligatures" | "w14:numForm" | "w14:numSpacing" | "w14:cntxtAlts" => {
                        leaf(node, &["w14:val", "mc:Ignorable", "xmlns:w14", "xmlns:mc"])?;
                        if node.attr("xmlns:w14").is_some_and(|v| v != "http://schemas.microsoft.com/office/word/2010/wordml") {
                            return None;
                        }
                        if node.attr("mc:Ignorable").is_some_and(|ns| ns != "w14") {
                            return None;
                        }
                        let value = node.attr("w14:val");
                        match node.name.as_str() {
                            "w14:numForm" => p.numeral_form = Some(NumeralForm::from_ooxml(value?)?),
                            "w14:numSpacing" => p.numeral_spacing = Some(NumeralSpacing::from_ooxml(value?)?),
                            "w14:cntxtAlts" => p.contextual_alternates = Some(toggle(value)?),
                            _ => p.ligatures = value.and_then(Ligatures::from_ooxml),
                        }
                    }
                    "w:lang" => {
                        leaf(node, &["w:val", "w:eastAsia", "w:bidi"])?;
                        p.lang = node.attr("w:val").map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
                        p.lang_ea = node.attr("w:eastAsia").map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
                        p.lang_bidi = node.attr("w:bidi").map(str::trim).filter(|value| !value.is_empty() && value.len() <= 128).map(str::to_owned);
                    }
                    "w:effect" if value(node) == Some("none") => (),
                    _ => extended(node, &mut p)?,
                }
                continue;
            }
        };
        *toggle = if matches!(node.name.as_str(), "w:bidi" | "w:rtl") { flag(node) } else { Some(flag(node)?) };
    }
    Some(p)
}

// Word stores integer paragraph offsets in 16 bits. Measurements with a
// physical unit are already distances and must not wrap at that boundary.
fn paragraph_distance(value: &str, signed: bool) -> Option<f32> {
    if value.len() > 64 {
        return None;
    }
    if let Ok(raw) = value.parse::<i32>() {
        if !signed && raw < 0 {
            return None;
        }
        let units = if signed { (raw as i16) as f32 } else { (raw as u16) as f32 };
        return Some(units / 20.);
    }
    let (number, unit) = value.split_at_checked(value.len().checked_sub(2)?)?;
    let factor = match unit {
        "pt" => 1.,
        "in" => 72.,
        "cm" => 72. / 2.54,
        "mm" => 72. / 25.4,
        "pc" | "pi" => 12.,
        _ => return None,
    };
    let points = number.parse::<f32>().ok()? * factor;
    let range = if signed { -1638.4..=1638.35 } else { 0.0..=3276.75 };
    range.contains(&points).then_some(points)
}

fn indent(node: &El, p: &mut ParaProps) -> Option<()> {
    leaf(
        node,
        &["w:left", "w:right", "w:start", "w:end", "w:firstLine", "w:hanging", "w:leftChars", "w:rightChars", "w:firstLineChars", "w:hangingChars"],
    )?;
    for (key, alternate) in [("w:firstLine", "w:hanging"), ("w:firstLineChars", "w:hangingChars"), ("w:left", "w:start"), ("w:right", "w:end")] {
        if node.attr(key).is_some() && node.attr(alternate).is_some() {
            return None;
        }
    }
    let side = |a, b| optional(node.attr(a).or_else(|| node.attr(b)), |s| paragraph_distance(s, true));
    p.indent_left = side("w:left", "w:start")?;
    p.indent_right = side("w:right", "w:end")?;
    let amount = |key| node.attr(key).and_then(|s| paragraph_distance(s, false));
    p.indent_first = amount("w:firstLine").or_else(|| amount("w:hanging").map(|n| -n));
    let chars = |key| node.attr(key)?.parse::<i32>().ok().map(|v| v.clamp(-158400, 158400) as f32 / 100.);
    p.indent_left_chars = chars("w:leftChars");
    p.indent_right_chars = chars("w:rightChars");
    p.indent_first_chars = chars("w:firstLineChars").or_else(|| chars("w:hangingChars").map(|n| -n));
    Some(())
}

fn spacing(node: &El, p: &mut ParaProps, tolerate_signed: bool) -> Option<()> {
    leaf(node, &["w:before", "w:after", "w:beforeLines", "w:afterLines", "w:beforeAutospacing", "w:afterAutospacing", "w:line", "w:lineRule"])?;
    let space = |key, automatic| {
        optional(node.attr(key), |s| {
            if automatic == Some(true) && s == "-1" || tolerate_signed && s.parse::<i32>().is_ok_and(|n| n < 0) {
                Some(0.)
            } else {
                paragraph_distance(s, false)
            }
        })
    };
    p.space_before = space("w:before", node.attr("w:beforeAutospacing").and_then(|value| toggle(Some(value))))?;
    p.space_after = space("w:after", node.attr("w:afterAutospacing").and_then(|value| toggle(Some(value))))?;
    p.space_before_lines = optional(node.attr("w:beforeLines"), |s| measure(s, 100., 0, 100_000))?;
    p.space_after_lines = optional(node.attr("w:afterLines"), |s| measure(s, 100., 0, 100_000))?;
    p.space_before_auto = optional(node.attr("w:beforeAutospacing"), |s| toggle(Some(s)))?;
    p.space_after_auto = optional(node.attr("w:afterAutospacing"), |s| toggle(Some(s)))?;
    p.line_spacing = node.attr("w:line").and_then(|s| match node.attr("w:lineRule").map(str::to_ascii_lowercase).as_deref() {
        None | Some("auto") => Some(LineSpacing::Multiple(
            measure(s, 240., 1, 31_680)
                .or_else(|| if s.ends_with(|c: char| c.is_ascii_alphabetic()) { Some(paragraph_distance(s, false)? / 12.) } else { None })?,
        )),
        Some("exact") => Some(LineSpacing::fixed(paragraph_distance(s, false)?)),
        Some("atleast") => Some(LineSpacing::minimum(paragraph_distance(s, false)?)),
        _ => None,
    });
    Some(())
}

fn tabs(node: &El) -> Option<Vec<TabStop>> {
    if !node.attrs.is_empty() {
        return None;
    }
    let mut stops = Vec::new();
    for tab in node.elements() {
        if tab.name != "w:tab" || stops.len() == 64 {
            return None;
        }
        leaf(tab, &["w:val", "w:pos", "w:leader"])?;
        let align = TabAlign::from_ooxml(tab.attr("w:val")?)?;
        let leader = match tab.attr("w:leader") {
            None | Some("none") => TabLeader::None,
            Some("dot") => TabLeader::Dot,
            Some("hyphen") => TabLeader::Hyphen,
            Some("underscore") => TabLeader::Underscore,
            Some("middleDot") => TabLeader::MiddleDot,
            _ => return None,
        };
        // Imported binary documents can contain clear stops just outside
        // the printable page. Keep the full signed tab coordinate.
        let pos = measure(tab.attr("w:pos")?, 20., i16::MIN.into(), i16::MAX.into())?;
        stops.push(TabStop { pos, appearance: From::from((align, leader)) });
    }
    Some(stops)
}

fn list_reference(node: &El, allow_inherited: bool) -> Option<Option<NumRef>> {
    if !node.attrs.is_empty() {
        return None;
    }
    enum Definition {
        Absent,
        Invalid,
        Number(u32),
    }

    let mut level = None;
    let mut definition = Definition::Absent;
    let mut has_change = false;
    for child in node.elements() {
        match child.name.as_str() {
            "w:ilvl" if level.is_none() => level = Some(value(child)?.parse::<u8>().ok().filter(|n| *n < 9)?),
            "w:numId" if matches!(definition, Definition::Absent) => {
                definition = match value(child)?.parse::<u32>() {
                    Ok(number) if number != u32::MAX => Definition::Number(number),
                    _ => Definition::Invalid,
                };
            }
            "w:numberingChange" if !has_change => has_change = true,
            _ => return None,
        }
    }
    Some(match definition {
        Definition::Number(number) => Some(NumRef::new(number, level.unwrap_or_default())),
        Definition::Absent if allow_inherited => level.map(NumRef::inherited_definition),
        Definition::Absent | Definition::Invalid => None,
    })
}

pub(super) fn paragraph(root: &El, mark: Option<&mut CharProps>) -> Option<ParaProps> {
    parse_paragraph(root, mark, None, false)
}

pub(super) fn reviewed_paragraph(root: &El, mark: Option<&mut CharProps>, review: &mut super::review::Review) -> Option<ParaProps> {
    let p = parse_paragraph(root, mark, Some(review), true)?;
    let unresolved = |p: &ParaProps| p.numbering.is_some_and(NumRef::awaits_inherited_definition);
    if unresolved(&p) || p.fmt_change.as_ref().is_some_and(|old| unresolved(&old.edit.previous)) {
        review.numbering = super::review::Numbering::NeedsResolution;
    }
    Some(p)
}

fn parse_paragraph(
    root: &El,
    mark: Option<&mut CharProps>,
    mut review: Option<&mut super::review::Review>,
    allow_inherited: bool,
) -> Option<ParaProps> {
    if !root.attrs.is_empty() {
        return None;
    }
    let mut mark = mark;
    let mut p = ParaProps::default();
    for node in root.elements() {
        let toggle = match node.name.as_str() {
            "w:keepNext" => &mut p.keep_next,
            "w:keepLines" => &mut p.keep_lines,
            "w:pageBreakBefore" => &mut p.page_break_before,
            "w:widowControl" => &mut p.widow_control,
            "w:suppressLineNumbers" => &mut p.suppress_line_numbers,
            "w:suppressAutoHyphens" => &mut p.suppress_hyphens,
            "w:kinsoku" => &mut p.kinsoku,
            "w:wordWrap" => &mut p.word_wrap,
            "w:overflowPunct" => &mut p.overflow_punct,
            "w:topLinePunct" => &mut p.top_line_punct,
            "w:autoSpaceDE" => &mut p.auto_space_de,
            "w:autoSpaceDN" => &mut p.auto_space_dn,
            "w:bidi" => &mut p.bidi,
            "w:adjustRightInd" => &mut p.adjust_right_indent,
            "w:snapToGrid" => &mut p.snap_to_grid,
            "w:contextualSpacing" => &mut p.contextual_spacing,
            "w:mirrorIndents" => &mut p.mirror_indents,
            _ => {
                match node.name.as_str() {
                    "w:textDirection" if p.text_direction.is_none() => {
                        p.text_direction = Some(document::props::ParagraphTextDirection::from_ooxml(value(node)?)?);
                    }
                    "w:framePr" => frame(node, &mut p)?,
                    "w:pStyle" => p.style = Some(value(node)?.to_owned()),
                    "w:cnfStyle" if p.table_regions.is_none() => p.table_regions = Some(super::table::conditional_regions(node)?),
                    "w:rPr" => {
                        *mark.take()? = if let Some(history) = review.as_deref_mut() { history.run_properties(node, true)? } else { character(node)? }
                    }
                    "w:pPrChange" if p.fmt_change.is_none() => {
                        let rev = review.as_deref_mut()?.revision(node, document::RevisionKind::Format)?;
                        let old = super::review::single_snapshot(node, "w:pPr")?;
                        p.fmt_change = document::props::PropChange::boxed(rev, parse_paragraph(old, None, None, true)?);
                    }
                    "w:numPr" => {
                        p.numbering = list_reference(node, allow_inherited)?;
                        if let Some(change) = node.child("w:numberingChange") {
                            let revision = review.as_deref_mut()?.revision(change, document::RevisionKind::Format)?;
                            let original = change.attr("w:original").unwrap_or_default();
                            if original.len() > 8192 || change.elements().next().is_some() {
                                return None;
                            }
                            p.num_change = Some(Box::new(document::props::NumChange { edit: From::from((revision, original.to_owned())) }));
                        }
                    }
                    "w:pBdr" => p.borders = Some(borders(node)?),
                    "w:shd" if node.attr("w:val") == Some("nil") => (),
                    "w:shd" => paragraph_shading(node, &mut p)?,
                    "w:tabs" => p.tabs = Some(tabs(node)?),
                    "w:ind" => indent(node, &mut p)?,
                    "w:spacing" => spacing(node, &mut p, review.as_ref().is_some_and(|history| history.strict_namespace))?,
                    "w:jc" => {
                        let wire = value(node)?;
                        p.align = Some(align(wire)?);
                        p.kashida = Kashida::from_jc(wire).filter(|value| *value != Kashida::None);
                    }
                    "w:textAlignment" => p.text_alignment = document::props::TextAlignment::from_ooxml(value(node)?),
                    "w:outlineLvl" => p.outline_level = value(node)?.parse::<i32>().ok().map(|n| n.clamp(0, 9) as u8),
                    "w:divId" if p.html_division.is_none() => p.html_division = Some(value(node)?.parse().ok()?),
                    _ => return None,
                }
                continue;
            }
        };
        *toggle = if matches!(node.name.as_str(), "w:bidi" | "w:rtl") { flag(node) } else { Some(flag(node)?) };
    }
    Some(p)
}

fn frame(node: &El, p: &mut ParaProps) -> Option<()> {
    leaf(
        node,
        &[
            "w:dropCap",
            "w:lines",
            "w:w",
            "w:h",
            "w:hRule",
            "w:hSpace",
            "w:vSpace",
            "w:x",
            "w:y",
            "w:xAlign",
            "w:yAlign",
            "w:hAnchor",
            "w:vAnchor",
            "w:wrap",
            "w:anchorLock",
        ],
    )?;
    let distance = |key| node.attr(key).and_then(twips).filter(|v| *v >= 0.);
    if let Some(mode @ ("drop" | "margin")) = node.attr("w:dropCap") {
        p.drop_cap = Some(node.attr_u32("w:lines").unwrap_or(3).clamp(1, 10) as u8);
        p.drop_cap_margin = (mode == "margin").then_some(true);
        p.drop_cap_distance = distance("w:hSpace");
        return Some(());
    }
    let choice = |key, accepted: &[&str]| node.attr(key).filter(|value| accepted.contains(value)).map(str::to_owned);
    let anchor = |key| choice(key, &["margin", "text", "page"]).unwrap_or_else(|| "page".into());
    p.frame = Some(document::props::TextFrame {
        extent: From::from((distance("w:w"), distance("w:h"), node.attr("w:hRule") == Some("exact"))),
        horizontal: From::from((
            node.attr("w:x").and_then(twips).unwrap_or_default(),
            choice("w:xAlign", &["left", "center", "right", "inside", "outside"]),
            anchor("w:hAnchor"),
            distance("w:hSpace").unwrap_or_default(),
        )),
        vertical: From::from((
            node.attr("w:y").and_then(twips).unwrap_or_default(),
            choice("w:yAlign", &["top", "bottom", "center", "inside", "outside", "inline"]),
            anchor("w:vAnchor"),
            distance("w:vSpace").unwrap_or_default(),
        )),
        wrap: choice("w:wrap", &["around", "auto", "none", "notBeside", "tight", "through"]).unwrap_or_else(|| "auto".into()),
        anchor_lock: node.attr("w:anchorLock").and_then(|s| toggle(Some(s))),
    });
    Some(())
}
