//! Style definitions share the formatting property readers used by document stories.
use super::{El, controls, formatting, parts, table, toggle};
use skaf_docs_model::{
    Style, StyleKind, StyleSheet,
    styles::{PartFormat, StyleMetadata, StyleRow, TablePart, TableStyleParts},
};
use skaf_docs_xml::{Canonical, Doctype, Options, Scope};
use std::collections::{HashMap, HashSet};

// Resolve compatibility prefixes by namespace rather than their XML spelling.
fn compatibility_prefixes(element: &str, attr: &str, raw: &str, scope: &Scope<'_>) -> Option<String> {
    if attr != "mc:Ignorable" {
        return None;
    }
    if raw.len() > 1024 {
        return Some("?".into());
    }
    let mut canonical = String::new();
    for token in raw.split_ascii_whitespace() {
        let name = match scope.uri(token) {
            // Some Office prerelease files used this URI for the w15 hint.
            // It is safe to accept the declaration, but any actual markup
            // in the prerelease namespace still needs a supported decoder.
            Some("http://schemas.microsoft.com/office/word/2010/11/wordml") => "w15",
            // Newer Word versions advertise optional extensions. Resolve
            // declarations only. Unsupported elements still fail decoding.
            Some(
                "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing"
                | "http://schemas.microsoft.com/office/word/2020/wordml/sdtdatahash"
                | "http://schemas.microsoft.com/office/word/2024/wordml/sdtformatlock"
                | "http://schemas.microsoft.com/office/word/2015/wordml/symex"
                | "http://schemas.microsoft.com/office/word/2016/wordml/cid"
                | "http://schemas.microsoft.com/office/word/2018/wordml"
                | "http://schemas.microsoft.com/office/word/2018/wordml/cex"
                | "http://schemas.microsoft.com/office/word/2023/wordml/word16du",
            ) if element == "w:styles" => continue,
            Some(uri) => parts::PREFIXES.iter().find(|(_, namespace)| *namespace == uri).map_or("?", |(prefix, _)| *prefix),
            None => "?",
        };
        if !canonical.is_empty() {
            canonical.push(' ');
        }
        canonical.push_str(name);
    }
    Some(canonical)
}

pub(super) fn decode_with_mode(xml: &[u8], review: &mut super::review::Review, _copy_preview: bool) -> Option<(StyleSheet, HashMap<String, String>)> {
    let canon = Canonical { attr_value: Some(&compatibility_prefixes), ..Canonical::new(parts::PREFIXES) };
    let limits = skaf_docs_xml::Limits { max_input: 4 << 20, max_depth: 48, max_attrs: 128, max_nodes: 250_000, ..Default::default() };
    let parse = Options { doctype: Doctype::Reject, ..Options::canonical(&canon).strict().with_limits(limits) };
    let mut root = parse.parse(xml).ok()?;
    if root.name != "w:styles" || !controls::accepts_ignorable(&root) {
        return None;
    }
    review.palette.resolve(&mut root);
    let mut styles = StyleSheet::empty();
    styles.default_para_present = false;
    styles.default_chr.size = Some(10.);
    let mut ids = HashSet::new();
    let reserved: HashSet<&str> = root.children("w:style").filter_map(|node| node.attr("w:styleId")).collect();
    let mut generated = HashSet::new();
    let mut next_id = 1usize;
    let mut by_id = HashMap::new();
    let mut defaults_seen = false;
    let mut gallery_explicit = false;
    for child in root.elements() {
        match child.name.as_str() {
            "w:latentStyles" if styles.latent_styles.is_none() => styles.latent_styles = Some(super::latent_styles(child)?),
            "w:docDefaults" if !defaults_seen => {
                defaults_seen = true;
                defaults(child, &mut styles)?;
            }
            "w:style" if styles.styles.len() < 4096 => {
                let id = if let Some(id) = child.attr("w:styleId").filter(|id| !id.is_empty()) {
                    id.to_owned()
                } else if let Some(name) = child.child_attr("w:name", "w:val").filter(|name| !name.trim().is_empty() && name.len() <= 1024)
                    && !reserved.contains(name)
                    && generated.insert(name.to_owned())
                {
                    name.to_owned()
                } else {
                    loop {
                        let id = format!("SkafStyle{next_id}");
                        next_id += 1;
                        if !reserved.contains(id.as_str()) && generated.insert(id.clone()) {
                            break id;
                        }
                    }
                };
                let (style, has_quick_flag, meta) = style(child, id, review)?;
                if meta == StyleMetadata::default() {
                    styles.metadata.remove(&style.id);
                } else {
                    styles.metadata.insert(style.id.clone(), meta);
                }
                gallery_explicit |= has_quick_flag;
                if let Some(&index) = by_id.get(&style.id) {
                    styles.styles[index] = style;
                } else {
                    by_id.insert(style.id.clone(), styles.styles.len());
                    ids.insert(style.id.clone());
                    styles.styles.push(style);
                }
            }
            _ => return None,
        }
    }
    let mut aliases = HashMap::new();
    if !ids.contains("Normal")
        && let Some(normal) = styles.styles.iter_mut().find(|style| style.kind == StyleKind::Paragraph && style.default)
    {
        let old = std::mem::replace(&mut normal.id, "Normal".into());
        normal.default = false;
        ids.insert(normal.id.clone());
        if let Some(fields) = styles.metadata.remove(&old) {
            styles.metadata.insert(normal.id.clone(), fields);
        }
        aliases.insert(old, normal.id.clone());
    }
    if !gallery_explicit {
        styles.add_default_gallery();
    }
    for s in &mut styles.styles {
        if s.kind != StyleKind::Paragraph || !s.builtin {
            continue;
        }
        let name = s.name.to_ascii_lowercase();
        if let Some(level) =
            name.strip_prefix("heading ").or_else(|| name.strip_prefix("heading")).and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=9).contains(n))
        {
            s.para.outline_level.get_or_insert(level - 1);
            if let Some(change) = s.para_change.as_mut() {
                change.edit.previous.outline_level.get_or_insert(level - 1);
            }
            s.name = format!("Heading {level}");
        }
        let (id, name) = if name == "toc heading" {
            (String::from("TOCHeading"), String::from("TOC Heading"))
        } else if let Some(n) = name.strip_prefix("toc ").and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=9).contains(n)) {
            (format!("TOC{n}"), format!("TOC {n}"))
        } else {
            continue;
        };
        if s.id != id && ids.insert(id.clone()) {
            let original = std::mem::replace(&mut s.id, id);
            if let Some(fields) = styles.metadata.remove(&original) {
                styles.metadata.insert(s.id.clone(), fields);
            }
            aliases.insert(original, s.id.clone());
            s.name = name;
        }
    }
    for s in &mut styles.styles {
        for field in [&mut s.based_on, &mut s.next, &mut s.linked, &mut s.chr.style, &mut s.para.style] {
            remap(field, &aliases);
        }
        if s.based_on.as_deref() == Some(s.id.as_str()) {
            s.based_on = None;
        }
    }
    Some((styles, aliases))
}

pub(super) fn remap(field: &mut Option<String>, aliases: &HashMap<String, String>) {
    if let Some(id) = field.as_ref().and_then(|id| aliases.get(id)) {
        *field = Some(id.clone());
    }
}

pub(super) fn remap_blocks(blocks: &mut skaf_docs_model::Blocks, aliases: &HashMap<String, String>) {
    use skaf_docs_model::Block;
    if aliases.is_empty() {
        return;
    }
    for block in blocks {
        match std::sync::Arc::make_mut(block) {
            Block::Text(para) => {
                remap(&mut para.props.style, aliases);
                remap(&mut para.mark.style, aliases);
                for run in &mut para.runs {
                    remap(&mut run.props.style, aliases);
                }
            }
            Block::Grid(table) => {
                remap(&mut table.props.style, aliases);
                for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                    remap_blocks(&mut cell.blocks, aliases);
                }
            }
        }
    }
}

fn defaults(root: &El, styles: &mut StyleSheet) -> Option<()> {
    if !root.attrs.is_empty() {
        return None;
    }
    for parent in root.elements() {
        if !parent.attrs.is_empty() {
            return None;
        }
        let mut contents = parent.elements();
        let record = contents.next();
        if contents.next().is_some() {
            return None;
        }
        match (parent.name.as_str(), record) {
            ("w:rPrDefault", Some(r)) if r.name == "w:rPr" => {
                styles.default_chr = formatting::character(r)?;
                styles.default_chr.size.get_or_insert(10.);
            }
            ("w:pPrDefault", Some(p)) if p.name == "w:pPr" => {
                styles.default_para_present = true;
                styles.default_para = formatting::paragraph(p, None)?;
                styles.default_para.frame = None;
            }
            ("w:pPrDefault", None) => styles.default_para_present = true,
            ("w:rPrDefault", None) => (),
            _ => return None,
        }
    }
    Some(())
}

fn style(root: &El, id: String, review: &mut super::review::Review) -> Option<(Style, bool, StyleMetadata)> {
    let mut meta = StyleMetadata::default();
    if root.attrs.iter().any(|(k, _)| !matches!(k.as_str(), "w:type" | "w:styleId" | "w:default" | "w:customStyle")) {
        return None;
    }
    if id.is_empty() || id.len() > 1024 {
        return None;
    }
    let kind = match root.attr("w:type").unwrap_or("paragraph") {
        "paragraph" => StyleKind::Paragraph,
        "character" => StyleKind::Character,
        "table" => StyleKind::Table,
        "numbering" => StyleKind::Numbering,
        _ => return None,
    };
    let mut style =
        Style { name: id.clone(), id, kind, builtin: !root.attr("w:customStyle").map_or(Some(false), |s| toggle(Some(s)))?, ..Style::default() };
    style.default = root.attr("w:default").map_or(Some(false), |s| toggle(Some(s)))?;
    if matches!(
        (kind, style.id.as_str()),
        (StyleKind::Paragraph, "Normal") | (StyleKind::Character, "DefaultParagraphFont") | (StyleKind::Table, "TableNormal")
    ) {
        style.default = false;
    }
    let mut quick = false;
    let mut semi_hidden = None;
    let mut regions = HashSet::new();
    let mut whole_table = None;
    for node in root.elements() {
        match node.name.as_str() {
            "w:name" => style.name = formatting::value(node)?.to_owned(),
            "w:aliases" if style.aliases.is_none() => {
                let names = formatting::value(node)?;
                if names.len() > 4096 {
                    return None;
                }
                style.aliases = Some(names.to_owned());
            }
            "w:basedOn" => style.based_on = Some(formatting::value(node)?.to_owned()),
            "w:next" => style.next = Some(formatting::value(node)?.to_owned()),
            "w:link" => style.linked = Some(formatting::value(node)?.to_owned()),
            "w:autoRedefine" => meta.auto_redefine = Some(formatting::flag(node)?),
            "w:uiPriority" => style.priority = Some(formatting::value(node)?.parse().ok()?),
            "w:qFormat" => {
                style.quick = formatting::flag(node)?;
                quick = true;
            }
            "w:semiHidden" => semi_hidden = Some(formatting::flag(node)?),
            "w:hidden" => meta.hidden = Some(formatting::flag(node)?),
            "w:unhideWhenUsed" => meta.unhide_when_used = formatting::flag(node)?,
            "w:rsid" => {
                let id = formatting::value(node)?;
                if id.len() != 8 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                meta.revision_id = Some(u32::from_str_radix(id, 16).ok()?);
            }
            "w:locked" => style.locked = formatting::flag(node)?,
            "w:pPr" => {
                style.para = formatting::reviewed_paragraph(node, None, review)?;
                style.para_change = style.para.fmt_change.take();
            }
            "w:rPr" => {
                style.chr = review.run_properties(node, false)?;
                style.chr_change = style.chr.fmt_change.take();
            }
            "w:trPr" if kind == StyleKind::Table && node.attrs.is_empty() => {
                let table = style.table.get_or_insert_with(TableStyleParts::default);
                if table.row.is_some() {
                    return None;
                }
                table.row = Some(style_row(node)?);
            }
            "w:tblPr" if kind == StyleKind::Table => table_defaults(node, style.table.get_or_insert_with(TableStyleParts::default))?,
            "w:tcPr" if kind == StyleKind::Table && node.attrs.is_empty() => {
                let cell = style.table.get_or_insert_with(TableStyleParts::default);
                for property in node.elements() {
                    match property.name.as_str() {
                        "w:noWrap" | "w:vAlign" => {
                            let mut base = cell.part(TablePart::WholeTable);
                            if property.name == "w:noWrap" {
                                base.no_wrap = Some(formatting::flag(property)?);
                            } else {
                                base.v_align = Some(table::vertical(formatting::value(property)?)?);
                            }
                            cell.set_part(TablePart::WholeTable, base);
                        }
                        "w:shd" => {
                            let mut base = cell.part(TablePart::WholeTable);
                            style_shading(property, &mut base)?;
                            cell.set_part(TablePart::WholeTable, base);
                        }
                        "w:tcBorders" => {
                            let (edges, diagonals) = table::cell_borders(property)?;
                            if edges.is_some_and(|edges| edges != Default::default()) {
                                return None;
                            }
                            let mut base = cell.part(TablePart::WholeTable);
                            base.diagonal_borders = diagonals;
                            cell.set_part(TablePart::WholeTable, base);
                        }
                        _ => return None,
                    }
                }
            }
            "w:tblStylePr" if kind == StyleKind::Table => {
                let Some(part) = node.attr("w:type").and_then(TablePart::from_ooxml) else {
                    if node.elements().next().is_none() {
                        continue;
                    }
                    return None;
                };
                if node.attrs.len() != 1 {
                    return None;
                }
                if !regions.insert(part) {
                    return None;
                }
                let table = style.table.get_or_insert_with(TableStyleParts::default);
                let mut format = table.part(part);
                if let Some(p) = table_region(node, &mut format)? {
                    table.region_paragraphs.insert(part, p);
                }
                if part == TablePart::WholeTable {
                    table.set_part(part, format.clone());
                    whole_table = Some(format);
                } else {
                    table.set_part(part, format);
                }
            }
            _ => return None,
        }
    }
    if let Some(format) = whole_table {
        style.para.align = format.align.or(style.para.align);
        style.chr.overlay(&format.chr);
    }
    style.hidden = semi_hidden.unwrap_or(false) || meta.hidden.unwrap_or(false);
    if meta.hidden.is_some() {
        meta.semi_hidden = semi_hidden;
    }
    Some((style, quick, meta))
}

fn table_defaults(root: &El, table_props: &mut TableStyleParts) -> Option<()> {
    if !root.attrs.is_empty() {
        return None;
    }
    for node in root.elements() {
        match node.name.as_str() {
            "w:tblCellSpacing" if table_props.cell_spacing.is_none() => {
                table_props.cell_spacing = Some(table::dxa(node).filter(|space| *space >= 0.0)?)
            }
            "w:tblStyleRowBandSize" => table_props.band_size = Some(formatting::value(node)?.parse().ok()?),
            "w:tblStyleColBandSize" => table_props.col_band_size = Some(formatting::value(node)?.parse().ok()?),
            "w:tblInd" => table_props.indent = Some(table::dxa(node)?),
            "w:tblBorders" => table_props.borders = Some(formatting::borders(node)?),
            "w:shd" => {
                let mut base = table_props.part(TablePart::WholeTable);
                style_shading(node, &mut base)?;
                table_props.set_part(TablePart::WholeTable, base);
            }
            "w:tblCellMar" => table_props.cell_margins = Some(table::full_margins(node)?),
            _ => return None,
        }
    }
    Some(())
}

fn style_shading(node: &El, format: &mut PartFormat) -> Option<()> {
    let record = table::shading_record(node)?;
    format.fill = record.preview();
    format.shading_record = table::explicit_shading(record);
    Some(())
}

fn style_row(node: &El) -> Option<StyleRow> {
    if !node.attrs.is_empty() {
        return None;
    }
    let mut row = StyleRow::default();
    for prop in node.elements() {
        match prop.name.as_str() {
            "w:cantSplit" if row.cant_split.is_none() => row.cant_split = Some(formatting::flag(prop)?),
            "w:tblHeader" if row.header.is_none() => row.header = Some(formatting::flag(prop)?),
            "w:tblCellSpacing" if row.cell_spacing.is_none() => row.cell_spacing = Some(table::dxa(prop).filter(|space| *space >= 0.0)?),
            _ => return None,
        }
    }
    Some(row)
}

fn table_region(root: &El, format: &mut PartFormat) -> Option<Option<skaf_docs_model::ParaProps>> {
    let mut paragraph = None;
    for child in root.elements() {
        match child.name.as_str() {
            "w:tblPr" if child.attrs.is_empty() && child.elements().next().is_none() => (),
            "w:pPr" if paragraph.is_none() => {
                if !child.attrs.is_empty() || child.elements().any(|node| !matches!(node.name.as_str(), "w:spacing" | "w:jc")) {
                    return None;
                }
                let mut props = formatting::paragraph(child, None)?;
                format.align = props.align.take();
                paragraph = Some(props);
            }
            "w:rPr" => format.chr = formatting::character(child)?,
            "w:trPr" => {
                format.row.get_or_insert_with(Default::default).overlay(style_row(child)?);
            }
            "w:tcPr" => {
                if !child.attrs.is_empty() {
                    return None;
                }
                for p in child.elements() {
                    match p.name.as_str() {
                        "w:tcBorders" => {
                            let (edges, diagonals) = table::cell_borders(p)?;
                            if let Some(edges) = edges {
                                format.borders = Some(edges);
                            }
                            if let Some(diagonals) = diagonals {
                                format.diagonal_borders.get_or_insert_with(Default::default).overlay(*diagonals);
                            }
                        }
                        "w:shd" => style_shading(p, format)?,
                        "w:noWrap" => format.no_wrap = Some(formatting::flag(p)?),
                        "w:vAlign" => format.v_align = Some(table::vertical(formatting::value(p)?)?),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    Some(paragraph.filter(|p| !p.is_empty()))
}

// Resolve level-only declarations after all parts are known. The index is
// shared by all stories and each style chain has a fixed traversal limit.
pub(super) fn resolve_numbers(doc: &mut skaf_docs_model::Document) {
    use formatting::INHERITED_LIST;
    use skaf_docs_model::{ParaProps, walk::each_para_mut};
    let sheet = std::sync::Arc::make_mut(&mut doc.styles);
    let index: HashMap<_, _> = sheet.styles.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut numbers = HashMap::new();
    for style in &sheet.styles {
        let mut next = Some(style);
        for _ in 0..64 {
            let Some(current) = next else { break };
            if let Some(list) = current.para.numbering.filter(|v| v.num() != INHERITED_LIST) {
                numbers.insert(style.id.clone(), list.num());
                break;
            }
            next = current.based_on.as_deref().and_then(|id| index.get(id).copied());
        }
    }
    let resolve = |p: &mut ParaProps, id: Option<&str>| {
        let Some(list) = p.numbering.filter(|v| v.num() == INHERITED_LIST) else { return false };
        p.numbering = numbers.get(id.unwrap_or("Normal")).copied().map(|num| skaf_docs_model::props::NumRef::new(num, list.level()));
        p.numbering.is_some()
    };
    for s in &mut sheet.styles {
        s.numbering_from_base = resolve(&mut s.para, s.based_on.as_deref());
        if let Some(change) = &mut s.para_change {
            s.old_numbering_from_base = resolve(&mut change.edit.previous, s.based_on.as_deref());
        }
    }
    for block in doc.body.iter_mut().chain(doc.parts.values_mut().flat_map(|s| s.blocks.iter_mut())) {
        each_para_mut(std::sync::Arc::make_mut(block), 0, &mut |para| {
            let p = &mut para.props;
            if p.numbering.is_some_and(|v| v.num() == INHERITED_LIST) {
                let id = p.style.take();
                resolve(p, id.as_deref());
                p.style = id;
            }
            if let Some(history) = &mut p.fmt_change {
                let id = history.edit.previous.style.take();
                resolve(&mut history.edit.previous, id.as_deref().or(p.style.as_deref()));
                history.edit.previous.style = id;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::props::ThemeFont;

    #[test]
    fn strict_styles_follow_namespace_aliases_and_keep_editable_visibility() {
        let xml = br#"<x:styles xmlns:x="http://purl.oclc.org/ooxml/wordprocessingml/main"
                xmlns:m="http://schemas.openxmlformats.org/markup-compatibility/2006"
                xmlns:e="http://schemas.microsoft.com/office/word/2010/wordml"
                xmlns:p="http://schemas.microsoft.com/office/word/2010/11/wordml" m:Ignorable="e p">
            <x:docDefaults>
                <x:rPrDefault><x:rPr><x:rFonts x:asciiTheme="minorHAnsi"/><x:sz x:val="22"/></x:rPr></x:rPrDefault>
                <x:pPrDefault><x:pPr><x:spacing x:after="200"/></x:pPr></x:pPrDefault>
            </x:docDefaults>
            <x:style x:type="paragraph" x:styleId="CaptionAlt">
                <x:name x:val="Alternate caption"/>
                <x:hidden/><x:semiHidden x:val="0"/><x:unhideWhenUsed/><x:rsid x:val="0010AB12"/>
            </x:style>
        </x:styles>"#;
        let (styles, _) = decode_with_mode(xml, &mut Default::default(), true).unwrap();
        assert_eq!(styles.default_chr.font_ascii_theme, ThemeFont::parse("minorHAnsi"));
        assert_eq!(styles.default_chr.size, Some(11.));
        assert_eq!(styles.default_para.space_after, Some(10.));
        assert!(styles.get("CaptionAlt").unwrap().hidden);
        let (editable, _) = decode_with_mode(xml, &mut Default::default(), false).unwrap();
        assert_eq!(styles, editable);
        assert_eq!(editable.metadata["CaptionAlt"].visibility_records(true), (Some(true), Some(false)));
    }

    #[test]
    fn preview_style_parser_rejects_foreign_records_and_dtd() {
        let fence = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let unsupported = format!(r#"<w:styles {fence} xmlns:f="urn:foreign"><f:style w:type="paragraph" w:styleId="Normal"/></w:styles>"#);
        assert!(decode_with_mode(unsupported.as_bytes(), &mut Default::default(), true).is_none());
        let declared = format!(r#"<!DOCTYPE w:styles [<!ENTITY name "Imported">]><w:styles {fence}/>"#);
        assert!(decode_with_mode(declared.as_bytes(), &mut Default::default(), true).is_none());
    }
}

#[cfg(test)]
mod editable_table_tests {
    use super::*;
    #[test]
    fn full_and_semihidden_records_round_trip_through_editable_styles() {
        let source = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
        <w:style w:styleId="Revision" w:type="paragraph"><w:hidden/><w:semiHidden w:val="0"/></w:style>
        <w:style w:styleId="TOCLocal" w:type="paragraph"><w:name w:val="TOC 1"/><w:hidden w:val="false"/><w:semiHidden/></w:style>
        <w:style w:styleId="Gallery" w:type="paragraph"><w:semiHidden/></w:style>
        </w:styles>"#;
        let (sheet, aliases) = decode_with_mode(source, &mut Default::default(), false).unwrap();
        assert_eq!(aliases["TOCLocal"], "TOC1");
        let mut model = skaf_docs_model::Document::from_text("some text");
        model.styles = std::sync::Arc::new(sheet);
        let bytes = crate::output::write_as(&model, crate::Flavor::Document).unwrap().unwrap();
        let copy = crate::input::read_with_options(&bytes, &Default::default()).unwrap();
        assert_eq!(copy.styles.metadata["Revision"].visibility_records(true), (Some(true), Some(false)));
        assert_eq!(copy.styles.metadata["TOC1"].visibility_records(true), (Some(false), Some(true)));
        assert!(copy.styles.get("Gallery").unwrap().hidden);
        assert!(!copy.styles.metadata.contains_key("Gallery"));

        let revised = std::sync::Arc::make_mut(&mut model.styles).get_mut("Revision").unwrap();
        revised.hidden = false;
        let bytes = crate::output::write_as(&model, crate::Flavor::Document).unwrap().unwrap();
        let copy = crate::input::read_with_options(&bytes, &Default::default()).unwrap();
        assert!(!copy.styles.get("Revision").unwrap().hidden);
        assert_eq!(copy.styles.metadata["Revision"].visibility_records(false), (Some(false), Some(false)));
    }

    #[test]
    fn gallery_and_row_spacing_survive_native_save() {
        let source = br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
        <w:style w:styleId="Example" w:type="table"><w:semiHidden/><w:unhideWhenUsed/><w:rsid w:val="1122aabb"/>
        <w:tcPr><w:shd w:fill="234678" w:val="clear"/><w:noWrap/><w:vAlign w:val="bottom"/></w:tcPr>
        <w:tblStylePr w:type="firstRow"><w:pPr><w:spacing w:before="60" w:after="80"/><w:jc w:val="center"/></w:pPr><w:tblPr/><w:tcPr><w:noWrap w:val="0"/></w:tcPr></w:tblStylePr>
        </w:style></w:styles>"#;
        let (sheet, _) = decode_with_mode(source, &mut Default::default(), false).unwrap();
        let mut model = skaf_docs_model::Document::from_text("edited");
        model.styles = std::sync::Arc::new(sheet);
        let bytes = crate::output::write_as(&model, crate::Flavor::Document).unwrap().unwrap();
        let copy = crate::input::read_with_options(&bytes, &Default::default()).unwrap();
        let fields = copy.styles.metadata["Example"];
        assert_eq!(fields.revision_id, Some(0x1122aabb));
        assert!(fields.unhide_when_used);
        let table = copy.styles.get("Example").unwrap().table.as_ref().unwrap();
        assert_eq!(table.fill, Some(skaf_docs_model::Rgb(35, 70, 120)));
        let base = table.part(TablePart::WholeTable);
        assert_eq!(base.no_wrap, Some(true));
        assert_eq!(base.v_align, Some(skaf_docs_model::props::VAlign::Bottom));
        assert_eq!(table.part(TablePart::FirstRow).no_wrap, Some(false));
        let top = &table.region_paragraphs[&TablePart::FirstRow];
        assert_eq!((top.space_before, top.space_after), (Some(3.), Some(4.)));
        assert_eq!(table.part(TablePart::FirstRow).align, Some(skaf_docs_model::Align::Center));
    }
}
