use super::formatting::{align, borders, character, onoff, paragraph, shading, twips, val};
use super::*;
use document::{
    Settings,
    props::{Borders, CellDiagonalBorders, CellProps, HeightRule, RowProps, TableProps, VAlign, VMerge},
    section::PageVAlign,
    styles::{StyleRow, TablePart, TableStyleParts},
};

pub(super) fn settings(document: &Document, links: &mut RelsOut) -> Option<Vec<u8>> {
    let mut p = document.settings.clone();
    let reference = Settings::default();
    // The document background and theme part are emitted separately.
    p.page_color = None;
    p.page_picture = None;
    p.watermark = None;
    if document.passthrough.keys().any(|k| k.eq_ignore_ascii_case("word/fontTable.xml")) {
        p.roman_fonts.clear();
    }
    // The original settings carry the precise locale. Check the derived
    // script against that record while merging, without reparsing it here.
    if document.passthrough.contains_key(document::interop::SETTINGS_ORIG) {
        p.theme_ea_script = None;
    }
    p.theme_colors.clone_from(&reference.theme_colors);
    p.theme_name.clone_from(&reference.theme_name);
    p.major_font.clone_from(&reference.major_font);
    p.minor_font.clone_from(&reference.minor_font);
    p.bib_style = None; // Stored on the bibliography root.
    // ODF import has already converted tab offsets into document coordinates.
    p.odf = None;
    let mut xml = Xml::document();
    xml.tag("w:settings")
        .attr("xmlns:w", WORD)
        .attr_opt("xmlns:r", (p.attached_template.is_some() || crate::mail_merge::edited(document)).then_some(RELS))
        .open();
    let zoom = p.zoom.take().unwrap_or(document::Zoom::Fixed(100));
    let fit = zoom.fit().map(|mode| match mode {
        document::ZoomFit::OnePage => "fullPage",
        document::ZoomFit::PageWidth => "bestFit",
        document::ZoomFit::TextWidth => "textFit",
    });
    xml.tag("w:zoom").attr_opt("w:val", fit).attr("w:percent", zoom.percent().clamp(10, 500)).empty();
    if document.settings.page_color.is_some() || document.settings.page_picture.is_some() {
        xml.empty("w:displayBackgroundShape", &[]);
    }
    for (name, field, default) in [
        ("w:removePersonalInformation", &mut p.remove_personal_info, false),
        ("w:removeDateAndTime", &mut p.remove_date_time, false),
        ("w:mirrorMargins", &mut p.mirror_margins, reference.mirror_margins),
        ("w:gutterAtTop", &mut p.gutter_at_top, reference.gutter_at_top),
        ("w:hideSpellingErrors", &mut p.hide_spelling_errors, reference.hide_spelling_errors),
        ("w:hideGrammaticalErrors", &mut p.hide_grammar_errors, reference.hide_grammar_errors),
    ] {
        if *field != default {
            onoff(&mut xml, name, *field);
            *field = default;
        }
    }
    if let Some(url) = p.attached_template.take() {
        if !crate::setting_parts::valid_target(&url) {
            return None;
        }
        xml.tag("w:attachedTemplate").attr("r:id", links.add("attachedTemplate", &url, true)).empty();
    }
    if std::mem::take(&mut p.link_styles) {
        xml.empty("w:linkStyles", &[]);
    }
    if crate::mail_merge::edited(document)
        && let Some(merge) = crate::mail_merge::settings(document, links)
    {
        xml.raw(&merge.to_xml());
    }
    if std::mem::take(&mut p.track_changes) {
        xml.empty("w:trackRevisions", &[]);
    }
    if !p.track_moves {
        xml.empty("w:doNotTrackMoves", &[]);
        p.track_moves = true;
    }
    if let Some(mode) = p.protection.take() {
        let editing_lock = matches!(mode.as_str(), "readOnly" | "comments" | "trackedChanges" | "forms");
        let formatting_only = mode == "none" && p.protect_formatting;
        if !(editing_lock || formatting_only) || p.protect_hash.len() > 20 {
            return None;
        }
        let mut protection = xml
            .tag("w:documentProtection")
            .attr("w:edit", mode)
            .attr("w:enforcement", 1)
            .attr_opt("w:formatting", std::mem::take(&mut p.protect_formatting).then_some(1));
        let mut used = HashSet::new();
        for (key, value) in &p.protect_hash {
            if !crate::setting_parts::verifier_field(key, value) || !used.insert(key) {
                return None;
            }
            protection = protection.attr(key, value);
        }
        protection.empty();
        p.protect_hash.clear();
    }
    val(&mut xml, "w:defaultTabStop", twips(p.default_tab));
    p.default_tab = reference.default_tab;
    if std::mem::take(&mut p.auto_hyphenation) {
        xml.empty("w:autoHyphenation", &[]);
    }
    if p.consecutive_hyphen_limit != 0 {
        val(&mut xml, "w:consecutiveHyphenLimit", std::mem::take(&mut p.consecutive_hyphen_limit));
    }
    if p.hyphenation_zone != reference.hyphenation_zone {
        val(&mut xml, "w:hyphenationZone", twips(std::mem::replace(&mut p.hyphenation_zone, reference.hyphenation_zone)));
    }
    if !p.hyphenate_caps {
        xml.empty("w:doNotHyphenateCaps", &[]);
        p.hyphenate_caps = true;
    }
    if std::mem::take(&mut p.even_odd_headers) {
        xml.empty("w:evenAndOddHeaders", &[]);
    }
    for (name, amount, default) in
        [("w:drawingGridHorizontalSpacing", &mut p.grid_h, reference.grid_h), ("w:drawingGridVerticalSpacing", &mut p.grid_v, reference.grid_v)]
    {
        if *amount != default {
            val(&mut xml, name, twips(std::mem::replace(amount, default)));
        }
    }
    for (foot, format, default, properties, separators) in [
        (true, &mut p.footnote_format, reference.footnote_format, &mut p.footnote_pr, &document.footnote_separators),
        (false, &mut p.endnote_format, reference.endnote_format, &mut p.endnote_pr, &document.endnote_separators),
    ] {
        if *format != default || !properties.is_empty() || !separators.is_empty() {
            let mut opts = std::mem::take(properties);
            opts.num_fmt = Some(std::mem::replace(format, default));
            note_options(&mut xml, foot, opts, if separators.is_empty() { None } else { Some(separators.continuation_notice.is_some()) });
        }
    }
    let switches = [
        ("w:doNotExpandShiftReturn", std::mem::take(&mut p.do_not_expand_shift_return)),
        ("w:doNotUseHTMLParagraphAutoSpacing", std::mem::take(&mut p.sum_paragraph_spacing)),
        ("w:doNotSuppressIndentation", std::mem::take(&mut p.do_not_suppress_indentation)),
        ("w:allowSpaceOfSameStyleInTable", std::mem::take(&mut p.allow_space_of_same_style_in_table)),
    ];
    if p.compat_mode.is_some() || switches.iter().any(|(_, enabled)| *enabled) {
        xml.open("w:compat", &[]);
        for (name, enabled) in switches {
            if enabled {
                xml.empty(name, &[]);
            }
        }
        if let Some(mode) = p.compat_mode {
            xml.tag("w:compatSetting")
                .attr("w:name", "compatibilityMode")
                .attr("w:uri", "http://schemas.microsoft.com/office/word")
                .attr("w:val", mode)
                .empty();
        }
        xml.close();
    }
    p.compat_mode = reference.compat_mode;
    if let Some(math) = p.math.take() {
        use document::math::{BrkBin, BrkBinSub};
        xml.open("m:mathPr", &[("xmlns:m", MATH)]);
        let op = match math.operators.placement {
            BrkBin::Before => "before",
            BrkBin::After => "after",
            BrkBin::Repeat => "repeat",
        };
        let sub = match math.operators.repeated_subtraction {
            BrkBinSub::MinusMinus => "--",
            BrkBinSub::MinusPlus => "-+",
            BrkBinSub::PlusMinus => "+-",
        };
        xml.empty("m:brkBin", &[("m:val", op)]);
        xml.empty("m:brkBinSub", &[("m:val", sub)]);
        if math.continuation.at_right {
            xml.empty("m:wrapRight", &[]);
        } else {
            xml.tag("m:wrapIndent").attr("m:val", twips(math.continuation.indent)).empty();
        }
        xml.close();
    }
    xml.close();
    if p != reference {
        return None;
    }
    crate::setting_parts::merge(document, xml.into_bytes(), links)
}

pub(super) fn styles(render: &mut Body<'_>) -> Option<Vec<u8>> {
    let document = render.document;
    let source = &document.styles;
    let mut xml = Xml::document();
    xml.open("w:styles", &[("xmlns:w", WORD)]);
    xml.open("w:docDefaults", &[]);
    {
        let mut defaults = source.default_chr.clone();
        defaults.size.get_or_insert(document::props::DEFAULT_FONT_SIZE);
        xml.open("w:rPrDefault", &[]);
        if !character(&mut xml, &defaults, false) {
            return None;
        }
        xml.close();
    }
    if source.default_para_present || !source.default_para.is_empty() {
        xml.open("w:pPrDefault", &[]);
        xml.open("w:pPr", &[]);
        if !paragraph(&mut xml, &source.default_para) {
            return None;
        }
        xml.close();
        xml.close();
    }
    xml.close();
    if let Some(fragment) = source.latent_styles.as_deref() {
        if fragment.len() > 512 << 10 {
            return None;
        }
        let tree =
            xml_tree::Options { doctype: xml_tree::Doctype::Reject, ..xml_tree::Options::default().strict() }.parse(fragment.as_bytes()).ok()?;
        xml.raw(&crate::input::latent_styles(&tree)?);
    }
    for style in &source.styles {
        if (style.para_change.is_some() && style.para.fmt_change.is_some()) || (style.chr_change.is_some() && style.chr.fmt_change.is_some()) {
            return None;
        }
        let name = match style.kind {
            StyleKind::Paragraph => "paragraph",
            StyleKind::Character => "character",
            StyleKind::Table => "table",
            StyleKind::Numbering => "numbering",
        };
        let automatic_default = matches!(
            (style.kind, style.id.as_str()),
            (StyleKind::Paragraph, "Normal") | (StyleKind::Character, "DefaultParagraphFont") | (StyleKind::Table, "TableNormal")
        );
        xml.tag("w:style")
            .attr("w:type", name)
            .attr("w:styleId", &style.id)
            .attr_opt("w:default", (automatic_default || style.default).then_some(1))
            .attr_opt("w:customStyle", (!style.builtin).then_some(1))
            .open();
        val(&mut xml, "w:name", &style.name);
        if let Some(aliases) = &style.aliases {
            if aliases.len() > 4096 {
                return None;
            }
            val(&mut xml, "w:aliases", aliases);
        }
        for (name, value) in [("w:basedOn", style.based_on.as_ref()), ("w:next", style.next.as_ref()), ("w:link", style.linked.as_ref())] {
            if let Some(value) = value {
                val(&mut xml, name, value);
            }
        }
        let details = source.metadata.get(&style.id).copied().unwrap_or_default();
        if let Some(auto) = details.auto_redefine {
            val(&mut xml, "w:autoRedefine", u8::from(auto));
        }
        let (hidden, semi_hidden) = details.visibility_records(style.hidden);
        if let Some(value) = hidden {
            if value {
                xml.empty("w:hidden", &[]);
            } else {
                val(&mut xml, "w:hidden", 0);
            }
        }
        if let Some(priority) = style.priority {
            val(&mut xml, "w:uiPriority", priority);
        }
        if let Some(value) = semi_hidden {
            if value {
                xml.empty("w:semiHidden", &[]);
            } else {
                val(&mut xml, "w:semiHidden", 0);
            }
        }
        if details.unhide_when_used {
            xml.empty("w:unhideWhenUsed", &[]);
        }
        if style.quick {
            xml.empty("w:qFormat", &[]);
        }
        if style.locked {
            xml.empty("w:locked", &[]);
        }
        if let Some(id) = details.revision_id {
            val(&mut xml, "w:rsid", format!("{id:08X}"));
        }
        if !style.para.is_empty() || style.para_change.is_some() {
            xml.open("w:pPr", &[]);
            let history = style.para_change.as_deref().or(style.para.fmt_change.as_deref());
            if !formatting::para_record(&mut xml, &style.para, style.numbering_from_base)
                || !render.paragraph_history(&mut xml, history, style.old_numbering_from_base)
            {
                return None;
            }
            xml.close();
        }
        if let Some(history) = &style.chr_change {
            let mut record = style.chr.clone();
            record.fmt_change = Some(history.clone());
            if !render.reviewed_run(&mut xml, &record, false) {
                return None;
            }
        } else if !render.reviewed_run(&mut xml, &style.chr, false) {
            return None;
        }
        if let Some(table) = style.table.as_ref()
            && !conditional(&mut xml, table)
        {
            return None;
        }
        xml.close();
    }
    xml.close();
    Some(xml.into_bytes())
}

fn conditional(xml: &mut Xml, table: &TableStyleParts) -> bool {
    xml.open("w:tblPr", &[]);
    if let Some(value) = table.band_size {
        val(xml, "w:tblStyleRowBandSize", value);
    }
    if let Some(value) = table.col_band_size {
        val(xml, "w:tblStyleColBandSize", value);
    }
    if !cell_spacing(xml, table.cell_spacing) {
        return false;
    }
    if let Some(value) = table.indent {
        width(xml, "w:tblInd", Some(value), None);
    }
    if let Some(edges) = table.borders {
        borders(xml, "w:tblBorders", edges, true);
    }
    style_shading(xml, table.fill, table.part(TablePart::WholeTable).shading_record);
    if let Some(values) = table.cell_margins {
        margins(xml, "w:tblCellMar", values.map(Some));
    }
    xml.close();
    if let Some(row) = table.row
        && !style_row(xml, row)
    {
        return false;
    }
    for part in TablePart::ALL {
        let shape = table.part(part);
        let paragraph = table.region_paragraphs.get(&part);
        if paragraph.is_none()
            && (shape.is_empty()
                || part == TablePart::WholeTable
                    && shape.v_align.is_none()
                    && shape.no_wrap.is_none()
                    && shape.diagonal_borders.is_none()
                    && shape.row.is_none())
        {
            continue;
        }
        xml.tag("w:tblStylePr").attr("w:type", part.ooxml()).open();
        if paragraph.is_some() || shape.align.is_some() {
            xml.open("w:pPr", &[]);
            if let Some(props) = paragraph
                && (props.align.is_some() || !formatting::para_record(xml, props, false))
            {
                return false;
            }
            if let Some(setting) = shape.align {
                val(xml, "w:jc", align(setting));
            }
            xml.close();
        }
        if !character(xml, &shape.chr, false) {
            return false;
        }
        if let Some(row) = shape.row
            && !style_row(xml, row)
        {
            return false;
        }
        if shape.v_align.is_some()
            || shape.no_wrap.is_some()
            || shape.diagonal_borders.is_some()
            || part != TablePart::WholeTable && (shape.borders.is_some() || shape.fill.is_some() || shape.shading_record.is_some())
        {
            xml.open("w:tcPr", &[]);
            let perimeter = if part == TablePart::WholeTable { None } else { shape.borders };
            cell_borders(xml, perimeter, shape.diagonal_borders.as_deref());
            if part != TablePart::WholeTable {
                style_shading(xml, shape.fill, shape.shading_record);
            }
            if let Some(keep) = shape.no_wrap {
                onoff(xml, "w:noWrap", keep);
            }
            if let Some(setting) = shape.v_align {
                val(xml, "w:vAlign", vertical(setting));
            }
            xml.close();
        }
        xml.close();
    }
    true
}

fn style_shading(xml: &mut Xml, fill: Option<document::Rgb>, record: Option<document::props::Shading>) {
    if let Some(source) = record.filter(|record| record.preview() == fill) {
        let color = |rgb: Option<document::Rgb>| rgb.map_or_else(|| String::from("auto"), |value| value.hex());
        xml.tag("w:shd")
            .attr("w:val", source.pattern.ooxml())
            .attr("w:color", color(source.foreground))
            .attr("w:fill", color(source.background))
            .empty();
    } else if let Some(color) = fill {
        shading(xml, color);
    }
}

fn style_row(xml: &mut Xml, row: StyleRow) -> bool {
    xml.open("w:trPr", &[]);
    if let Some(value) = row.cant_split {
        onoff(xml, "w:cantSplit", value);
    }
    if let Some(value) = row.header {
        onoff(xml, "w:tblHeader", value);
    }
    let valid = cell_spacing(xml, row.cell_spacing);
    xml.close();
    valid
}

fn width(xml: &mut Xml, name: &str, points: Option<f32>, percent: Option<f32>) {
    let (count, form) = if let Some(value) = percent {
        ((value.clamp(0., 500.) * 50.).round() as i32, "pct")
    } else if let Some(value) = points {
        (twips(value), "dxa")
    } else {
        (0, "auto")
    };
    xml.tag(name).attr("w:w", count).attr("w:type", form).empty();
}

fn margins(xml: &mut Xml, name: &str, values: [Option<f32>; 4]) {
    xml.open(name, &[]);
    for (edge, size) in ["w:top", "w:left", "w:bottom", "w:right"].into_iter().zip(values) {
        if size.is_some() {
            width(xml, edge, size, None);
        }
    }
    xml.close();
}

fn vertical(value: VAlign) -> &'static str {
    match value {
        VAlign::Top => "top",
        VAlign::Center => "center",
        VAlign::Bottom => "bottom",
    }
}

pub(super) fn table_props(xml: &mut Xml, props: &TableProps, render: &mut Body) -> bool {
    table_properties(xml, "w:tblPr", props, false, Some(render))
}

pub(super) fn row_exceptions(xml: &mut Xml, props: &TableProps, render: &mut Body) -> bool {
    table_properties(xml, "w:tblPrEx", props, true, Some(render))
}

fn table_properties(xml: &mut Xml, tag: &str, props: &TableProps, exception: bool, render: Option<&mut Body>) -> bool {
    if props.space_before.is_some() || props.space_after.is_some() {
        return false;
    }
    xml.open(tag, &[]);
    if let Some(style) = &props.style {
        val(xml, "w:tblStyle", style);
    }
    if let Some(placement) = props.float
        && !table_position(xml, placement)
    {
        return false;
    }
    if props.bidi_visual {
        xml.empty("w:bidiVisual", &[]);
    }
    if !exception || props.width.is_some() || props.width_pct.is_some() {
        width(xml, "w:tblW", props.width, props.width_pct);
    }
    if let Some(setting) = props.align {
        val(xml, "w:jc", align(setting));
    }
    if !cell_spacing(xml, props.cell_spacing) {
        return false;
    }
    if let Some(detail) = props.indent_detail.filter(|detail| detail.points() == props.indent) {
        xml.tag("w:tblInd").attr_opt("w:w", detail.value).attr_opt("w:type", detail.kind.ooxml()).empty();
    } else if let Some(indent) = props.indent {
        width(xml, "w:tblInd", Some(indent), None);
    }
    if let Some(edges) = props.borders {
        borders(xml, "w:tblBorders", edges, true);
    }
    if let Some(color) = props.shading {
        shading(xml, color);
    }
    if props.fixed {
        xml.empty("w:tblLayout", &[("w:type", "fixed")]);
    } else if exception && props.explicit_autofit {
        xml.empty("w:tblLayout", &[("w:type", "autofit")]);
    }
    if let Some(values) = props.cell_margins {
        margins(xml, "w:tblCellMar", values.map(Some));
    }
    if !exception || props.look != Default::default() {
        let mut look = xml.tag("w:tblLook");
        for (condition, attribute, inverted) in document::props::TableLookOption::WORD_ATTRIBUTES {
            look = look.attr(attribute, u8::from(props.look.includes(condition) ^ inverted));
        }
        look.empty();
    }
    if let Some(caption) = &props.caption {
        val(xml, "w:tblCaption", caption);
    }
    if let Some(description) = &props.description {
        val(xml, "w:tblDescription", description);
    }
    if let Some(history) = &props.fmt_change {
        let Some(render) = render else { return false };
        let revision = if exception { "w:tblPrExChange" } else { "w:tblPrChange" };
        if !render.open_revision(xml, history.edit.revision, document::RevisionKind::Format, revision)
            || !table_properties(xml, tag, &history.edit.previous, exception, None)
        {
            return false;
        }
        xml.close();
    }
    xml.close();
    true
}

fn table_position(xml: &mut Xml, props: document::props::TableFloat) -> bool {
    use document::para::{Anchor, FloatAlign};
    let anchor = |position, vertical| {
        Some(match position {
            Anchor::Column => {
                if vertical {
                    None
                } else {
                    Some("text")
                }
            }
            Anchor::Paragraph if vertical => Some("text"),
            Anchor::Page => Some("page"),
            Anchor::Margin => Some("margin"),
            _ => return None,
        })
    };
    let Some(h) = anchor(props.h_rel, false) else { return false };
    let Some(v) = anchor(props.v_rel, true) else { return false };
    if ![props.x, props.y].into_iter().all(|p| (-1584. ..=1584.).contains(&p)) || !props.dist.into_iter().all(|p| (0. ..=1584.).contains(&p)) {
        return false;
    }
    let positioning = |value, start, end| match value {
        FloatAlign::Start => start,
        FloatAlign::Center => "center",
        FloatAlign::End => end,
        FloatAlign::Inside => "inside",
        FloatAlign::Outside => "outside",
    };
    xml.tag("w:tblpPr")
        .attr_opt("w:horzAnchor", h)
        .attr_opt("w:vertAnchor", v)
        .attr("w:tblpX", twips(props.x))
        .attr("w:tblpY", twips(props.y))
        .attr_opt("w:tblpXSpec", props.h_align.map(|align| positioning(align, "left", "right")))
        .attr_opt("w:tblpYSpec", props.v_align.map(|align| positioning(align, "top", "bottom")))
        .attr("w:leftFromText", twips(props.dist[0]))
        .attr("w:topFromText", twips(props.dist[1]))
        .attr("w:rightFromText", twips(props.dist[2]))
        .attr("w:bottomFromText", twips(props.dist[3]))
        .empty();
    val(xml, "w:tblOverlap", if props.overlap { "overlap" } else { "never" });
    true
}

pub(super) fn row(xml: &mut Xml, row: &RowProps, review: Option<&mut super::Body<'_>>) -> bool {
    if row.ins.is_some() || row.del.is_some() {
        return false;
    }
    xml.open("w:trPr", &[]);
    if let Some(mask) = row.table_regions
        && !formatting::conditional_regions(xml, mask)
    {
        return false;
    }
    for (name, n) in [("w:gridBefore", row.grid_before), ("w:gridAfter", row.grid_after)] {
        if n != 0 {
            val(xml, name, n);
        }
    }
    for (name, points, percent) in [("w:wBefore", row.w_before, row.w_before_pct), ("w:wAfter", row.w_after, row.w_after_pct)] {
        if points.is_some() || percent.is_some() {
            width(xml, name, points, percent);
        }
    }
    if row.cant_split || row.allow_split_override {
        onoff(xml, "w:cantSplit", row.cant_split);
    }
    if let Some(height) = row.height {
        let rule = match row.height_rule {
            HeightRule::Auto => "auto",
            HeightRule::AtLeast => "atLeast",
            HeightRule::Exact => "exact",
        };
        xml.tag("w:trHeight").attr("w:val", twips(height)).attr("w:hRule", rule).empty();
    }
    if row.header {
        xml.empty("w:tblHeader", &[]);
    }
    if !cell_spacing(xml, row.cell_spacing) {
        return false;
    }
    if let Some(alignment) = row.align {
        val(xml, "w:jc", align(alignment));
    }
    if let Some(change) = row.fmt_change.as_deref() {
        let Some(review) = review else { return false };
        if change.edit.previous.fmt_change.is_some()
            || !review.open_revision(xml, change.edit.revision, document::RevisionKind::Format, "w:trPrChange")
        {
            return false;
        }
        if !self::row(xml, &change.edit.previous, None) {
            return false;
        }
        xml.close();
    }

    xml.close();
    true
}

fn cell_spacing(xml: &mut Xml, spacing: Option<f32>) -> bool {
    if let Some(value) = spacing {
        if !(0. ..=1584.).contains(&value) {
            return false;
        }
        width(xml, "w:tblCellSpacing", Some(value), None);
    }
    true
}

fn cell_borders(xml: &mut Xml, perimeter: Option<Borders>, diagonals: Option<&CellDiagonalBorders>) {
    let Some(diagonals) = diagonals else {
        if let Some(edges) = perimeter {
            borders(xml, "w:tcBorders", edges, true);
        }
        return;
    };
    let p = perimeter.unwrap_or_default();
    xml.open("w:tcBorders", &[]);
    for (name, border) in [
        ("w:top", p.outer[0]),
        ("w:left", p.outer[3]),
        ("w:bottom", p.outer[2]),
        ("w:right", p.outer[1]),
        ("w:insideH", p.seams[0]),
        ("w:insideV", p.seams[1]),
        ("w:tl2br", diagonals.top_left_to_bottom_right),
        ("w:tr2bl", diagonals.top_right_to_bottom_left),
    ] {
        if let Some(value) = border {
            formatting::border(xml, name, value);
        }
    }
    xml.close();
}

pub(super) fn cell(xml: &mut Xml, cell: &CellProps, review: Option<&mut super::Body<'_>>) -> bool {
    if cell.picture.is_some() || cell.ins.is_some() || cell.del.is_some() || cell.merge_change.is_some() {
        return false;
    }
    xml.open("w:tcPr", &[]);
    if let Some(mask) = cell.table_regions
        && !formatting::conditional_regions(xml, mask)
    {
        return false;
    }
    if cell.width.is_some() || cell.width_pct.is_some() {
        width(xml, "w:tcW", cell.width, cell.width_pct);
    }
    if cell.span > 1 {
        val(xml, "w:gridSpan", cell.span);
    }
    match cell.vmerge {
        VMerge::Restart => val(xml, "w:vMerge", "restart"),
        VMerge::Continue => xml.empty("w:vMerge", &[]),
        _ => {}
    }
    cell_borders(xml, cell.borders, cell.diagonal_borders.as_deref());
    let record = cell.shading_record.filter(|source| source.preview() == cell.shading);
    if let Some(theme) = cell.theme_fill.filter(|source| Some(source.resolved) == cell.shading)
        && let Some(slot) = document::props::CellThemeFill::SLOTS.get(usize::from(theme.slot))
    {
        let color = |rgb: Option<document::Rgb>| rgb.map_or_else(|| String::from("auto"), |value| value.hex());
        let mut tag = xml
            .tag("w:shd")
            .attr("w:val", record.map_or("clear", |source| source.pattern.ooxml()))
            .attr("w:color", color(record.and_then(|source| source.foreground)))
            .attr("w:fill", color(record.map_or(cell.shading, |source| source.background)))
            .attr("w:themeFill", slot);
        if let Some(tint) = theme.tint {
            tag = tag.attr("w:themeFillTint", format_args!("{tint:02X}"));
        }
        if let Some(shade) = theme.shade {
            tag = tag.attr("w:themeFillShade", format_args!("{shade:02X}"));
        }
        tag.empty();
    } else {
        style_shading(xml, cell.shading, record);
    }
    if cell.no_wrap || cell.no_wrap_set {
        onoff(xml, "w:noWrap", cell.no_wrap);
    }
    if let Some(values) = cell.margins.map(|v| v.map(Some)).or(cell.partial_margins) {
        margins(xml, "w:tcMar", values);
    }
    if cell.text_direction_set || cell.text_direction != Default::default() {
        val(xml, "w:textDirection", cell.text_direction.ooxml());
    }
    if let Some(setting) = cell.valign {
        val(xml, "w:vAlign", vertical(setting));
    }
    if cell.hide_mark {
        xml.empty("w:hideMark", &[]);
    }
    if let Some(change) = cell.fmt_change.as_deref() {
        let Some(review) = review else { return false };
        if change.edit.previous.fmt_change.is_some()
            || !review.open_revision(xml, change.edit.revision, document::RevisionKind::Format, "w:tcPrChange")
        {
            return false;
        }
        if !self::cell(xml, &change.edit.previous, None) {
            return false;
        }
        xml.close();
    }

    xml.close();
    true
}

pub(super) fn section(xml: &mut Xml, source: &SectionProps, links: &[(&str, &str, String)], review: Option<&mut super::Body<'_>>) -> bool {
    if source.header_gap != 0. || source.footer_gap != 0. || source.balance_columns.is_some() {
        return false;
    }
    xml.open("w:sectPr", &[]);
    for (element, kind, id) in links {
        xml.tag(element).attr("w:type", kind).attr("r:id", id).empty();
    }
    note_options(xml, true, source.footnote_pr, None);
    note_options(xml, false, source.endnote_pr, None);
    val(
        xml,
        "w:type",
        match source.start {
            SectionStart::NextPage => "nextPage",
            SectionStart::Continuous => "continuous",
            SectionStart::NextColumn => "nextColumn",
            SectionStart::EvenPage => "evenPage",
            SectionStart::OddPage => "oddPage",
        },
    );
    xml.tag("w:pgSz")
        .attr("w:w", twips(source.page_w))
        .attr("w:h", twips(source.page_h))
        .attr_opt("w:code", source.paper_code)
        .attr_opt("w:orient", source.landscape.then_some("landscape"))
        .empty();
    xml.tag("w:pgMar")
        .attr("w:top", twips(source.margin_top))
        .attr("w:right", twips(source.margin_right))
        .attr("w:bottom", twips(source.margin_bottom))
        .attr("w:left", twips(source.margin_left))
        .attr("w:header", twips(source.header))
        .attr("w:footer", twips(source.footer))
        .attr("w:gutter", twips(source.gutter))
        .empty();
    if source.paper_src_first.is_some() || source.paper_src_other.is_some() {
        xml.tag("w:paperSrc").attr_opt("w:first", source.paper_src_first).attr_opt("w:other", source.paper_src_other).empty();
    }
    if let Some(lines) = source.page_borders {
        page_borders(xml, lines, source.page_border_settings);
    }
    if let Some(lines) = source.line_numbers.as_ref().filter(|n| n.count_by > 0) {
        use document::section::LineNumberRestart;
        let restart = match lines.restart {
            LineNumberRestart::Continuous => "continuous",
            LineNumberRestart::Section => "newSection",
            LineNumberRestart::Page => "newPage",
        };
        xml.tag("w:lnNumType")
            .attr("w:countBy", lines.count_by)
            .attr("w:start", lines.start.saturating_sub(1))
            .attr("w:distance", twips(lines.distance))
            .attr("w:restart", restart)
            .empty();
    }
    if source.page_num_start.is_some()
        || source.page_num_format != Default::default()
        || source.page_num_set
        || source.chapter_style.is_some()
        || source.chapter_sep.is_some()
    {
        xml.tag("w:pgNumType")
            .attr_opt("w:start", source.page_num_start)
            .attr("w:fmt", source.page_num_format.ooxml())
            .attr_opt("w:chapStyle", source.chapter_style)
            .attr_opt("w:chapSep", source.chapter_sep.map(|v| v.ooxml()))
            .empty();
    }
    let columns = xml
        .tag("w:cols")
        .attr("w:space", twips(source.columns.space))
        .attr("w:num", source.columns.count)
        .attr_opt("w:sep", source.columns.separator.then_some(1));
    if source.columns.widths.is_empty() {
        columns.empty();
    } else {
        columns.attr("w:equalWidth", 0).open();
        for (width, space) in &source.columns.widths {
            xml.tag("w:col").attr("w:w", twips(*width)).attr("w:space", twips(*space)).empty();
        }
        xml.close();
    }
    if let Some(protect) = source.form_prot {
        onoff(xml, "w:formProt", protect);
    }
    if source.valign != PageVAlign::Top {
        val(
            xml,
            "w:vAlign",
            match source.valign {
                PageVAlign::Top => "top",
                PageVAlign::Center => "center",
                PageVAlign::Justify => "both",
                PageVAlign::Bottom => "bottom",
            },
        );
    }
    if let Some(skip) = source.no_endnote {
        onoff(xml, "w:noEndnote", skip);
    }
    if source.title_page {
        xml.empty("w:titlePg", &[]);
    }
    if source.text_direction_set || source.text_direction != Default::default() {
        val(xml, "w:textDirection", source.text_direction.ooxml());
    }
    if source.rtl {
        xml.empty("w:bidi", &[]);
    }
    if let Some(grid) = &source.doc_grid {
        xml.tag("w:docGrid")
            .attr("w:type", grid.kind.ooxml())
            .attr("w:linePitch", twips(grid.line_pitch))
            .attr("w:charSpace", grid.char_space)
            .empty();
    }
    if let Some(columns) = source.footnote_columns.filter(|v| (1..=12).contains(v)) {
        val(xml, "w15:footnoteColumns", columns);
    }
    if let Some(change) = source.fmt_change.as_deref() {
        let Some(review) = review else { return false };
        if change.edit.previous.fmt_change.is_some()
            || !review.open_revision(xml, change.edit.revision, document::RevisionKind::Format, "w:sectPrChange")
        {
            return false;
        }
        if !section(xml, &change.edit.previous, &[], None) {
            return false;
        }
        xml.close();
    }

    xml.close();
    true
}

fn note_options(xml: &mut Xml, foot: bool, props: document::section::NoteProps, separators: Option<bool>) {
    if props.is_empty() && separators.is_none() {
        return;
    }
    let (parent, child) = if foot { ("w:footnotePr", "w:footnote") } else { ("w:endnotePr", "w:endnote") };
    xml.open(parent, &[]);
    if let Some(pos) = props.pos {
        val(xml, "w:pos", pos.ooxml());
    }
    if let Some(format) = props.num_fmt {
        val(xml, "w:numFmt", format.ooxml());
    }
    if let Some(start) = props.num_start {
        val(xml, "w:numStart", start.clamp(1, document::section::MAX_NOTE_START));
    }
    if let Some(restart) = props.num_restart {
        val(xml, "w:numRestart", restart.ooxml());
    }
    if let Some(notice) = separators {
        for id in -1..=i32::from(notice) {
            xml.tag(child).attr("w:id", id).empty();
        }
    }
    xml.close();
}

fn page_borders(xml: &mut Xml, edges: document::props::Borders, options: document::section::PageBorderSettings) {
    use document::section::PageBorderPages;
    let display = match options.pages {
        PageBorderPages::All => "allPages",
        PageBorderPages::First => "firstPage",
        PageBorderPages::AfterFirst => "notFirstPage",
    };
    xml.tag("w:pgBorders")
        .attr("w:offsetFrom", if options.from_page { "page" } else { "text" })
        .attr("w:zOrder", if options.behind { "back" } else { "front" })
        .attr("w:display", display)
        .open();
    for ((name, border), effect) in [("w:top", edges.outer[0]), ("w:left", edges.outer[3]), ("w:bottom", edges.outer[2]), ("w:right", edges.outer[1])]
        .into_iter()
        .zip(options.effects)
    {
        if let Some(border) = border {
            let art = effect.art.and_then(|art| art.ooxml());
            let size =
                if art.is_some() { border.metrics.width.clamp(1., 31.).round() as i32 } else { super::formatting::eighths(border.metrics.width) };
            let tag = xml
                .tag(name)
                .attr("w:val", art.unwrap_or_else(|| border.style.ooxml()))
                .attr("w:sz", size)
                .attr("w:space", border.metrics.space.clamp(0., 31.).round() as i32)
                .attr("w:color", border.color.map_or_else(|| String::from("auto"), |rgb| rgb.hex()))
                .attr_opt("w:shadow", effect.shadow.then_some(1))
                .attr_opt("w:frame", effect.frame.then_some(1));
            tag.empty();
        }
    }
    xml.close();
}
