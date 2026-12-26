use super::*;
use skaf_docs_model::{
    Align, ParaProps,
    props::{Borders, LineSpacing, TabLeader, VertAlign},
};

pub(super) fn twips(value: f32) -> i32 {
    (value.clamp(-3168., 3168.) * 20.).round() as i32
}

fn unsigned_twips(value: f32) -> u16 {
    (value * 20.).round() as u16
}

pub(super) fn half_points(value: f32) -> i32 {
    (value.clamp(-1638., 1638.) * 2.).round() as i32
}

pub(super) fn eighths(value: f32) -> i32 {
    (value.clamp(0., 96.) * 8.).round() as i32
}

pub(super) fn val(xml: &mut Xml, name: &str, value: impl std::fmt::Display) {
    xml.tag(name).attr("w:val", value).empty();
}

pub(super) fn onoff(xml: &mut Xml, name: &str, setting: bool) {
    if setting {
        xml.empty(name, &[]);
    } else {
        val(xml, name, 0);
    }
}

pub(super) fn align(setting: Align) -> &'static str {
    match setting {
        Align::Left => "left",
        Align::Right => "right",
        Align::Center => "center",
        Align::Justify => "both",
        Align::Distribute => "distribute",
    }
}

pub(super) fn border(xml: &mut Xml, name: &str, border: skaf_docs_model::props::Border) {
    xml.tag(name)
        .attr("w:val", border.style.ooxml())
        .attr("w:sz", eighths(border.metrics.width))
        .attr("w:space", border.metrics.space.clamp(0., 31.).round() as i32)
        .attr("w:color", border.color.map_or_else(|| String::from("auto"), |rgb| rgb.hex()))
        .empty();
}

pub(super) fn borders(xml: &mut Xml, name: &str, record: Borders, table: bool) {
    xml.open(name, &[]);
    for (name, edge) in [
        ("w:top", record.outer[0]),
        ("w:left", record.outer[3]),
        ("w:bottom", record.outer[2]),
        ("w:right", record.outer[1]),
        (if table { "w:insideH" } else { "w:between" }, record.seams[0]),
        ("w:insideV", record.seams[1]),
    ] {
        if let Some(border) = edge {
            self::border(xml, name, border);
        }
    }
    xml.close();
}

pub(super) fn shading(xml: &mut Xml, color: skaf_docs_model::Rgb) {
    xml.tag("w:shd").attr("w:val", "clear").attr("w:color", "auto").attr("w:fill", color.hex()).empty();
}

/// Emit run properties and return false if any source-only fields remain.
pub(super) fn character(xml: &mut Xml, source: &CharProps, link: bool) -> bool {
    character_with(xml, source, link, None)
}

pub(super) fn character_with(xml: &mut Xml, source: &CharProps, link: bool, mut review: Option<&mut super::Body<'_>>) -> bool {
    if (source.ins.is_some() || source.del.is_some()) && (link || review.is_none()) {
        return false;
    }
    let mut p = source.clone();
    // A symbol is a run child and cannot be represented on a paragraph mark.
    p.sym_font = None;
    if link {
        // Semantic annotations wrap the run and do not belong in its properties.
        p.smart_tags = None;
        p.break_clear = None;
        p.link = None;
        p.link_history = None;
        p.link_tooltip = None;
        p.link_location = None;
        p.link_target_frame = None;
    }
    if p.is_empty() {
        return true;
    }
    xml.open("w:rPr", &[]);
    for (index, kind) in [(p.ins.take(), skaf_docs_model::RevisionKind::Insert), (p.del.take(), skaf_docs_model::RevisionKind::Delete)] {
        if let Some(index) = index {
            if !review.as_deref_mut().is_some_and(|body| body.change(xml, index, kind)) {
                return false;
            }
            xml.close();
        }
    }
    if let Some(style) = p.style.take() {
        val(xml, "w:rStyle", style);
    }
    if p.font.is_some()
        || p.font_cs.is_some()
        || p.font_ea.is_some()
        || p.font_ascii_theme.is_some()
        || p.font_hansi_theme.is_some()
        || p.font_ea_theme.is_some()
        || p.font_cs_theme.is_some()
    {
        let font = p.font.take();
        xml.tag("w:rFonts")
            .attr_opt("w:ascii", font.as_deref())
            .attr_opt("w:hAnsi", font.as_deref())
            .attr_opt("w:eastAsia", p.font_ea.take())
            .attr_opt("w:cs", p.font_cs.take())
            .attr_opt("w:asciiTheme", p.font_ascii_theme.take().map(|t| t.as_str()))
            .attr_opt("w:hAnsiTheme", p.font_hansi_theme.take().map(|t| t.as_str()))
            .attr_opt("w:eastAsiaTheme", p.font_ea_theme.take().map(|t| t.as_str()))
            .attr_opt("w:cstheme", p.font_cs_theme.take().map(|t| t.as_str()))
            .empty();
    }
    for (name, property) in [
        ("w:b", &mut p.bold),
        ("w:bCs", &mut p.bold_cs),
        ("w:i", &mut p.italic),
        ("w:iCs", &mut p.italic_cs),
        ("w:caps", &mut p.caps),
        ("w:smallCaps", &mut p.small_caps),
        ("w:strike", &mut p.strike),
        ("w:dstrike", &mut p.double_strike),
        ("w:outline", &mut p.outline),
        ("w:shadow", &mut p.shadow),
        ("w:emboss", &mut p.emboss),
        ("w:imprint", &mut p.engrave),
        ("w:noProof", &mut p.no_proof),
        ("w:snapToGrid", &mut p.snap_to_grid),
        ("w:vanish", &mut p.hidden),
        ("w:webHidden", &mut p.web_hidden),
        ("w:specVanish", &mut p.spec_vanish),
    ] {
        if let Some(value) = property.take() {
            onoff(xml, name, value);
        }
    }
    if let Some(color) = p.color.take() {
        match color {
            TextColor(Some(rgb)) => val(xml, "w:color", rgb.hex()),
            TextColor::Auto => val(xml, "w:color", "auto"),
        }
    }
    if let Some(value) = p.spacing.take().filter(|value| value.is_finite()) {
        val(xml, "w:spacing", twips(value));
    }
    if let Some(value) = p.scale.take() {
        val(xml, "w:w", value.round() as i32);
    }
    for (name, property) in [("w:kern", &mut p.kern), ("w:position", &mut p.position), ("w:sz", &mut p.size), ("w:szCs", &mut p.size_cs)] {
        if let Some(value) = property.take().filter(|value| value.is_finite()) {
            val(xml, name, half_points(value));
        }
    }
    if let Some(value) = p.highlight.take() {
        val(xml, "w:highlight", value.ooxml());
    }
    if p.underline.is_some() || p.underline_color.is_some() {
        xml.tag("w:u")
            .attr_opt("w:val", p.underline.take().map(|v| v.ooxml()))
            .attr_opt("w:color", p.underline_color.take().map(|c| c.hex()))
            .empty();
    }
    if let Some(border) = p.border.take() {
        xml.tag("w:bdr")
            .attr("w:val", border.style.ooxml())
            .attr("w:sz", eighths(border.metrics.width))
            .attr("w:space", border.metrics.space.round() as i32)
            .attr("w:color", border.color.map_or_else(|| String::from("auto"), |r| r.hex()))
            .empty();
    }
    let preview = p.shading.take();
    if let Some(detail) = p.shading_detail.take().filter(|detail| detail.mask.preview() == preview) {
        let automatic = |rgb: Option<skaf_docs_model::Rgb>| rgb.map_or_else(|| String::from("auto"), |value| value.hex());
        let mut shd = xml
            .tag("w:shd")
            .attr("w:val", detail.mask.pattern.ooxml())
            .attr("w:color", automatic(detail.mask.foreground))
            .attr("w:fill", automatic(detail.mask.background));
        for (reference, slot, tint, shade) in [
            (detail.foreground_theme, "w:themeColor", "w:themeTint", "w:themeShade"),
            (detail.background_theme, "w:themeFill", "w:themeFillTint", "w:themeFillShade"),
        ] {
            if let Some(reference) = reference {
                shd = shd.attr(slot, reference.slot.ooxml());
                if let Some(amount) = reference.tint {
                    shd = shd.attr(tint, format_args!("{amount:02X}"));
                }
                if let Some(amount) = reference.shade {
                    shd = shd.attr(shade, format_args!("{amount:02X}"));
                }
            }
        }
        shd.empty();
    } else if let Some(color) = preview {
        shading(xml, color);
    }
    if let Some(value) = p.vert_align.take() {
        val(
            xml,
            "w:vertAlign",
            match value {
                VertAlign::Baseline => "baseline",
                VertAlign::Superscript => "superscript",
                VertAlign::Subscript => "subscript",
            },
        );
    }
    for (name, property) in [("w:rtl", &mut p.rtl), ("w:cs", &mut p.cs)] {
        if let Some(value) = property.take() {
            onoff(xml, name, value);
        }
    }
    if let Some(value) = p.emphasis.take() {
        val(xml, "w:em", value.ooxml());
    }
    if p.lang.is_some() || p.lang_bidi.is_some() || p.lang_ea.is_some() {
        xml.tag("w:lang").attr_opt("w:val", p.lang.take()).attr_opt("w:eastAsia", p.lang_ea.take()).attr_opt("w:bidi", p.lang_bidi.take()).empty();
    }
    if let Some(effects) = p.text_effects.take() {
        crate::text_art::write(xml, &effects);
    }
    if let Some(v) = p.east_asian_layout.take() {
        xml.tag("w:eastAsianLayout")
            .attr_opt("w:id", v.id)
            .attr_opt("w:combine", v.combine_form.combine.map(u8::from))
            .attr_opt("w:combineBrackets", v.combine_form.combine_brackets.map(|b| b.ooxml()))
            .attr_opt("w:vert", v.vertical_form.vert.map(u8::from))
            .attr_opt("w:vertCompress", v.vertical_form.vert_compress.map(u8::from))
            .empty();
    }
    for (name, value) in [
        ("w14:ligatures", p.ligatures.take().map(|choice| std::borrow::Cow::Owned(choice.ooxml()))),
        ("w14:numForm", p.numeral_form.take().map(|choice| std::borrow::Cow::Borrowed(choice.ooxml()))),
        ("w14:numSpacing", p.numeral_spacing.take().map(|choice| std::borrow::Cow::Borrowed(choice.ooxml()))),
        ("w14:cntxtAlts", p.contextual_alternates.take().map(|enabled| std::borrow::Cow::Borrowed(if enabled { "1" } else { "0" }))),
    ] {
        if let Some(value) = value {
            xml.tag(name)
                .attr("xmlns:w14", "http://schemas.microsoft.com/office/word/2010/wordml")
                .attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
                .attr("mc:Ignorable", "w14")
                .attr("w14:val", value)
                .empty();
        }
    }
    if let Some(history) = p.fmt_change.as_deref()
        && !review.is_some_and(|body| body.character_history(xml, history))
    {
        return false;
    }
    p.fmt_change = None;
    xml.close();
    p.is_empty()
}

pub(super) fn conditional_regions(xml: &mut Xml, mask: u16) -> bool {
    if mask >= 1 << 12 {
        return false;
    }
    val(xml, "w:cnfStyle", format_args!("{mask:012b}"));
    true
}

pub(super) fn paragraph(xml: &mut Xml, source: &ParaProps) -> bool {
    source.fmt_change.is_none() && para_record(xml, source, false)
}

pub(super) fn para_record(xml: &mut Xml, source: &ParaProps, inherited: bool) -> bool {
    para_record_with(xml, source, inherited, None)
}

pub(super) fn para_record_with(xml: &mut Xml, source: &ParaProps, inherited: bool, review: Option<&mut super::Body<'_>>) -> bool {
    let mut p = source.clone();
    p.fmt_change = None;
    if let Some(style) = p.style.take() {
        val(xml, "w:pStyle", style);
    }
    if let Some(mask) = p.table_regions.take()
        && !conditional_regions(xml, mask)
    {
        return false;
    }
    for (name, property) in [
        ("w:keepNext", &mut p.keep_next),
        ("w:keepLines", &mut p.keep_lines),
        ("w:pageBreakBefore", &mut p.page_break_before),
        ("w:widowControl", &mut p.widow_control),
        ("w:suppressLineNumbers", &mut p.suppress_line_numbers),
    ] {
        if let Some(value) = property.take() {
            onoff(xml, name, value);
        }
    }
    if let Some(frame) = p.frame.take() {
        xml.tag("w:framePr")
            .attr_opt("w:w", frame.extent.w.map(twips))
            .attr_opt("w:h", frame.extent.h.map(twips))
            .attr_opt("w:hRule", frame.extent.h_exact.then_some("exact"))
            .attr("w:hSpace", twips(frame.horizontal.padding))
            .attr("w:vSpace", twips(frame.vertical.padding))
            .attr("w:wrap", frame.wrap)
            .attr("w:hAnchor", frame.horizontal.anchor)
            .attr("w:vAnchor", frame.vertical.anchor)
            .attr("w:x", twips(frame.horizontal.offset))
            .attr("w:y", twips(frame.vertical.offset))
            .attr_opt("w:xAlign", frame.horizontal.alignment)
            .attr_opt("w:yAlign", frame.vertical.alignment)
            .attr_opt("w:anchorLock", frame.anchor_lock.map(u8::from))
            .empty();
    }
    if p.numbering.is_some() || p.num_change.is_some() {
        xml.open("w:numPr", &[]);
        if let Some(number) = p.numbering.take() {
            val(xml, "w:ilvl", number.level());
            if !inherited {
                val(xml, "w:numId", number.num());
            }
        }
        if let Some(change) = p.num_change.take() {
            let Some(review) = review else { return false };
            if !review.number_history(xml, &change) {
                return false;
            }
        }
        xml.close();
    }
    if let Some(b) = p.borders.take() {
        borders(xml, "w:pBdr", b, false);
    }
    let preview = p.shading.take();
    if let Some(detail) = p.shading_detail.take().filter(|detail| detail.preview() == preview) {
        let color = |rgb: Option<skaf_docs_model::Rgb>| rgb.map_or_else(|| String::from("auto"), |value| value.hex());
        xml.tag("w:shd")
            .attr("w:val", detail.pattern.ooxml())
            .attr("w:color", color(detail.foreground))
            .attr("w:fill", color(detail.background))
            .empty();
    } else if let Some(color) = preview {
        shading(xml, color);
    }
    if let Some(tabs) = p.tabs.take() {
        xml.open("w:tabs", &[]);
        for tab in tabs {
            let align = tab.appearance.align.ooxml();
            let leader = leader_token(tab.appearance.leader);
            xml.tag("w:tab").attr("w:val", align).attr("w:leader", leader).attr("w:pos", twips(tab.pos)).empty();
        }
        xml.close();
    }
    for (name, property) in [
        ("w:suppressAutoHyphens", &mut p.suppress_hyphens),
        ("w:kinsoku", &mut p.kinsoku),
        ("w:wordWrap", &mut p.word_wrap),
        ("w:overflowPunct", &mut p.overflow_punct),
        ("w:topLinePunct", &mut p.top_line_punct),
        ("w:autoSpaceDE", &mut p.auto_space_de),
        ("w:autoSpaceDN", &mut p.auto_space_dn),
        ("w:bidi", &mut p.bidi),
        ("w:adjustRightInd", &mut p.adjust_right_indent),
        ("w:snapToGrid", &mut p.snap_to_grid),
    ] {
        if let Some(value) = property.take() {
            onoff(xml, name, value);
        }
    }
    if p.space_before.is_some()
        || p.space_after.is_some()
        || p.line_spacing.is_some()
        || p.space_before_lines.is_some()
        || p.space_after_lines.is_some()
        || p.space_before_auto.is_some()
        || p.space_after_auto.is_some()
    {
        let line = p.line_spacing.take().map(|value| match value.map_distance(twips) {
            LineSpacing::Physical { length, exact: true } => (length, "exact"),
            LineSpacing::Physical { length, exact: false } => (length, "atLeast"),
            LineSpacing::Multiple(f) => ((f * 240.).round() as i32, "auto"),
        });
        xml.tag("w:spacing")
            .attr_opt("w:before", p.space_before.take().map(unsigned_twips))
            .attr_opt("w:after", p.space_after.take().map(unsigned_twips))
            .attr_opt("w:beforeLines", p.space_before_lines.take().map(|f| (f * 100.).round() as i32))
            .attr_opt("w:afterLines", p.space_after_lines.take().map(|f| (f * 100.).round() as i32))
            .attr_opt("w:beforeAutospacing", p.space_before_auto.take().map(u8::from))
            .attr_opt("w:afterAutospacing", p.space_after_auto.take().map(u8::from))
            .attr_opt("w:line", line.map(|(amount, _)| amount))
            .attr_opt("w:lineRule", line.map(|(_, rule)| rule))
            .empty();
    }
    if [p.indent_left, p.indent_right, p.indent_first, p.indent_left_chars, p.indent_right_chars, p.indent_first_chars]
        .into_iter()
        .any(|n| n.is_some())
    {
        let first = p.indent_first.take();
        let chars = p.indent_first_chars.take().map(|n| (n * 100.).round() as i32);
        xml.tag("w:ind")
            .attr_opt("w:left", p.indent_left.take().map(twips))
            .attr_opt("w:right", p.indent_right.take().map(twips))
            .attr_opt("w:firstLine", first.filter(|n| *n >= 0.).map(unsigned_twips))
            .attr_opt("w:hanging", first.filter(|n| *n < 0.).map(|n| unsigned_twips(-n)))
            .attr_opt("w:leftChars", p.indent_left_chars.take().map(|n| (n * 100.).round() as i32))
            .attr_opt("w:rightChars", p.indent_right_chars.take().map(|n| (n * 100.).round() as i32))
            .attr_opt("w:firstLineChars", chars.filter(|n| *n >= 0))
            .attr_opt("w:hangingChars", chars.filter(|n| *n < 0).map(i32::saturating_abs))
            .empty();
    }
    if let Some(value) = p.contextual_spacing.take() {
        onoff(xml, "w:contextualSpacing", value);
    }
    if let Some(value) = p.mirror_indents.take() {
        onoff(xml, "w:mirrorIndents", value);
    }
    if let Some(setting) = p.align.take() {
        val(xml, "w:jc", if setting == Align::Justify { p.kashida.take().map(|k| k.jc()).unwrap_or("both") } else { align(setting) });
    }
    if let Some(direction) = p.text_direction.take() {
        val(xml, "w:textDirection", direction.ooxml());
    }
    if let Some(setting) = p.text_alignment.take() {
        val(xml, "w:textAlignment", setting.ooxml());
    }
    if let Some(level) = p.outline_level.take() {
        val(xml, "w:outlineLvl", level);
    }
    if let Some(division) = p.html_division.take() {
        val(xml, "w:divId", division);
    }
    p.is_empty()
}

pub(super) fn leader_token(leader: TabLeader) -> &'static str {
    match leader {
        TabLeader::None => "none",
        TabLeader::Dot => "dot",
        TabLeader::Hyphen => "hyphen",
        TabLeader::Underscore => "underscore",
        TabLeader::MiddleDot => "middleDot",
    }
}
