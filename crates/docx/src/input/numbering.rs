//! Read bounded list definitions and Word's per-instance overrides.
use super::{El, Node, Unsupported, formatting, parts, table_markup, toggle};
use document::{
    numbering::{AbstractNum, CustomNumberFormat, Level, LevelSuffix, Num, Numbering},
    section::NumFormat,
};
use std::collections::HashSet;
use xml_tree::{Canonical, Doctype, Options};

pub(crate) fn decode(xml: &[u8]) -> Option<Numbering> {
    decode_with_images(xml, Default::default(), |_| None)
}

pub(super) fn decode_with_images(xml: &[u8], palette: super::theme::Palette, mut image: impl FnMut(&str) -> Option<String>) -> Option<Numbering> {
    let names = Canonical {
        attr_value: Some(&|element, name, value, scope| {
            if element == "mc:Choice" && name == "Requires" {
                // Keep an unresolved requirement distinguishable from a bound
                // prefix that was canonicalized to the supported namespace.
                Some(table_markup::requirement(element, name, value, scope).unwrap_or_else(|| "?".into()))
            } else {
                None
            }
        }),
        ..Canonical::new(parts::PREFIXES)
    };
    let options = Options { drop_blank_text: true, doctype: Doctype::Reject, ..Options::canonical(&names).strict() };
    let mut numbering = Numbering::default();
    let mut abstract_ids = HashSet::new();
    let mut num_ids = HashSet::new();
    let root = options
        .parse_matching_children(
            xml,
            1,
            "w:numbering",
            |_| true,
            |mut child| {
                palette.resolve(&mut child);
                match child.name.as_str() {
                    "w:numIdMacAtCleanup" if numbering.cleanup_id.is_none() => {
                        numbering.cleanup_id = Some(formatting::value(&child).and_then(|v| v.parse().ok()).ok_or(Unsupported)?);
                    }
                    "w:numPicBullet" if numbering.bullets.len() < 512 => {
                        let id = child.attr_u32("w:numPicBulletId").ok_or(Unsupported)?;
                        let marker = picture(&child, &mut image).ok_or(Unsupported)?;
                        if numbering.bullets.insert(id, marker).is_some() {
                            return Err(Unsupported);
                        }
                    }
                    "w:abstractNum" if numbering.abstracts.len() < 8192 => {
                        let list = definition(&child).ok_or(Unsupported)?;
                        if !abstract_ids.insert(list.id) {
                            return Err(Unsupported);
                        }
                        numbering.abstracts.push(list);
                    }
                    "w:num" if numbering.nums.len() < 8192 => {
                        let list = instance(&child).ok_or(Unsupported)?;
                        if !num_ids.insert(list.id) {
                            return Err(Unsupported);
                        }
                        let identity = formatting::optional(child.attr("w16cid:durableId"), |text| {
                            text.parse().ok().filter(|&id| crate::valid_numbering_identity(id))
                        })
                        .ok_or(Unsupported)?;
                        if let Some(id) = identity {
                            numbering.durable_ids.insert(list.id, id);
                        }
                        numbering.nums.push(list);
                    }
                    _ => return Err(Unsupported),
                }
                Ok(())
            },
        )
        .ok()?;
    if root.name == "numbering" && discarded_unbound_instances(xml) {
        return Some(Numbering::default());
    }
    // Streaming removes the child elements before the XML reader decides
    // whether surrounding whitespace is formatting text.
    if root.name != "w:numbering"
        || root.attrs.iter().any(|(name, _)| name != "mc:Ignorable")
        || root.children.iter().any(|child| !matches!(child, Node::Text(text) if text.bytes().all(|ch| ch.is_ascii_whitespace())))
    {
        return None;
    }
    numbering.nums.retain(|n| {
        let known = abstract_ids.contains(&n.abstract_id);
        if !known {
            numbering.durable_ids.remove(&n.id);
        }
        known
    });
    Some(numbering)
}

fn discarded_unbound_instances(xml: &[u8]) -> bool {
    // A malformed secondary part can contain list instances with no
    // definitions. Preserve the readable story when these would all be
    // discarded, without accepting unbound prefixes in usable definitions.
    let opts = Options { drop_blank_text: true, doctype: Doctype::Reject, ..Options::default().strict() };
    let Ok(root) = opts.parse(xml) else { return false };
    root.name == "w:numbering"
        && root.attrs.is_empty()
        && root.children.iter().all(|child| {
            matches!(child, Node::El(node) if node.name == "w:num" && node.attrs.len() == 1 && node.children.len() == 1 && instance(node).is_some())
        })
}

fn definition(root: &El) -> Option<AbstractNum> {
    if root.attrs.iter().any(|(name, _)| !matches!(name.as_str(), "w:abstractNumId" | "w15:restartNumberingAfterBreak")) {
        return None;
    }
    let mut list = AbstractNum {
        id: root.attr_u32("w:abstractNumId")?,
        restart_after_section_break: root.attr("w15:restartNumberingAfterBreak").map_or(Some(false), |flag| toggle(Some(flag)))?,
        ..Default::default()
    };
    let mut explicit = [false; 9];
    for child in root.elements() {
        match child.name.as_str() {
            "w:nsid" => list.nsid = Some(hex_id(child)?),
            "w:tmpl" => list.tmpl = Some(hex_id(child)?),
            "w:styleLink" if list.style_link.is_none() => list.style_link = Some(formatting::value(child)?.to_owned()),
            "w:multiLevelType" => list.multi_level_type = Some(formatting::value(child)?.to_owned()),
            "w:name" => list.name = Some(formatting::value(child)?.to_owned()),
            "w:lvl" => {
                let index = usize::from(level_index(child)?);
                if std::mem::replace(&mut explicit[index], true) {
                    return None;
                }
                if list.levels.len() <= index {
                    list.levels.resize_with(index + 1, Level::default);
                }
                list.levels[index] = level(child, index as u8)?;
            }
            _ => return None,
        }
    }
    if list.levels.is_empty() {
        return None;
    }
    let standard_kind = if list.levels.len() == 1 { "singleLevel" } else { "multilevel" };
    if list.multi_level_type.as_deref() == Some(standard_kind) {
        list.multi_level_type = None;
    }
    if explicit[..list.levels.len()].contains(&false) {
        list.explicit_levels = Some(explicit);
    }
    Some(list)
}

fn hex_id(node: &El) -> Option<String> {
    let id = formatting::value(node)?;
    (id.len() == 8 && id.bytes().all(|c| c.is_ascii_hexdigit())).then(|| id.to_owned())
}

fn level_index(root: &El) -> Option<u8> {
    if root.attrs.iter().any(|(name, _)| name != "w:ilvl" && !(root.name == "w:lvl" && matches!(name.as_str(), "w:tplc" | "w:tentative"))) {
        return None;
    }
    root.attr("w:ilvl")?.parse::<u8>().ok().filter(|&idx| idx < 9)
}

fn instance(root: &El) -> Option<Num> {
    if root.attrs.iter().any(|(name, _)| !matches!(name.as_str(), "w:numId" | "w16cid:durableId")) {
        return None;
    }
    let id = root.attr_u32("w:numId")?;
    if id == 0 {
        return None;
    }
    let mut children = root.elements();
    let abstract_id = children.next()?;
    if abstract_id.name != "w:abstractNumId" {
        return None;
    }
    let mut list = Num { id, abstract_id: formatting::value(abstract_id)?.parse().ok()?, ..Default::default() };
    let mut overrides = [false; 9];
    for child in children {
        if child.name != "w:lvlOverride" {
            return None;
        }
        let index = level_index(child)?;
        if std::mem::replace(&mut overrides[usize::from(index)], true) {
            return None;
        }
        let mut start = None;
        let mut override_level = None;
        for prop in child.elements() {
            match prop.name.as_str() {
                "w:startOverride" if start.is_none() => start = Some(formatting::value(prop)?.parse().ok()?),
                "w:lvl" if override_level.is_none() && level_index(prop)? == index => override_level = Some(level(prop, index)?),
                _ => return None,
            }
        }
        if let Some(start) = start {
            list.start_overrides.push((index, start));
        }
        if let Some(override_level) = override_level {
            list.level_overrides.push((index, override_level));
        }
    }
    Some(list)
}

fn picture(root: &El, image: &mut impl FnMut(&str) -> Option<String>) -> Option<document::numbering::PictureBullet> {
    let pict = super::review::single_snapshot(root, "w:pict")?;
    let shape = pict.child("v:shape")?;
    if pict.elements().any(|e| !matches!(e.name.as_str(), "v:shape" | "v:shapetype"))
        || pict.children("v:shape").count() != 1
        || shape.elements().any(|n| n.name != "v:imagedata")
        || shape.elements().count() > 1
    {
        return None;
    }
    let size = |axis: &str| {
        let v = shape.attr("style")?.split(';').filter_map(|pair| pair.split_once(':')).find(|(key, _)| key.trim() == axis)?.1.trim();
        let points =
            if let Some(inches) = v.strip_suffix("in") { inches.parse::<f32>().ok()? * 72. } else { v.strip_suffix("pt")?.parse::<f32>().ok()? };
        (0.01..=1584.).contains(&points).then_some(points)
    };
    let media = match shape.child("v:imagedata") {
        Some(child) => Some(image(child.attr("r:id")?)?),
        None => None,
    };
    Some(document::numbering::PictureBullet { media, size: [size("width")?, size("height")?] })
}

fn level(root: &El, index: u8) -> Option<Level> {
    let mut p = Level { indent: 0., hanging: 0., text: format!("%{}.", index + 1), ..Default::default() };
    if let Some(code) = root.attr("w:tplc") {
        if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        p.template_code = Some(u32::from_str_radix(code, 16).ok()?);
    }
    if let Some(value) = root.attr("w:tentative") {
        p.tentative = Some(toggle(Some(value))?)
    }
    let mut format_seen = false;
    for node in root.elements() {
        match node.name.as_str() {
            "w:start" => p.start = formatting::value(node)?.parse().ok()?,
            "w:numFmt" | "mc:AlternateContent" if !std::mem::replace(&mut format_seen, true) => read_format(node, &mut p)?,
            "w:lvlPicBulletId" if p.picture.is_none() => p.picture = Some(formatting::value(node)?.parse().ok()?),
            "w:lvlText" => p.text = formatting::value(node)?.to_owned(),
            "w:lvlJc" => p.align = formatting::align(formatting::value(node)?)?,
            "w:pStyle" => p.style = Some(formatting::value(node)?.to_owned()),
            "w:lvlRestart" => {
                let after = formatting::value(node)?.parse::<u8>().ok()?;
                p.restart = after != 0;
                p.restart_after = (after > 0 && after <= index).then_some(after);
            }
            "w:legacy" if p.legacy.is_none() => {
                formatting::leaf(node, &["w:legacy", "w:legacySpace", "w:legacyIndent"])?;
                p.legacy = Some(document::numbering::LegacyLevel {
                    active: toggle(node.attr("w:legacy"))?,
                    space: node.attr("w:legacySpace").map(str::parse).transpose().ok()?,
                    indent: node.attr("w:legacyIndent").map(str::parse).transpose().ok()?,
                });
            }
            "w:isLgl" => p.legal = formatting::flag(node)?,
            "w:suff" => {
                p.suffix = match formatting::value(node)? {
                    "tab" => LevelSuffix::Tab,
                    "space" => LevelSuffix::Space,
                    "nothing" => LevelSuffix::Nothing,
                    _ => return None,
                };
            }
            "w:pPr" => level_paragraph(node, &mut p)?,
            "w:rPr" => p.chr = formatting::character(node)?,
            _ => return None,
        }
    }
    Some(p)
}

fn read_format(node: &El, level: &mut Level) -> Option<()> {
    let (advanced, fallback) = if node.name == "mc:AlternateContent" {
        if !node.attrs.is_empty() || node.children.len() != 2 {
            return None;
        }
        let mut branches = node.elements();
        let choice = branches.next()?;
        let fallback = branches.next()?;
        if choice.name != "mc:Choice"
            || choice.attr("Requires") != Some("w14")
            || choice.attrs.len() != 1
            || fallback.name != "mc:Fallback"
            || !fallback.attrs.is_empty()
            || choice.children.len() != 1
            || fallback.children.len() != 1
        {
            return None;
        }
        let fallback = fallback.child("w:numFmt")?;
        let standard = formatting::value(fallback)?;
        let format = NumFormat::from_ooxml(standard);
        if format.ooxml() != standard || matches!(format, NumFormat::None | NumFormat::Bullet) {
            return None;
        }
        (choice.child("w:numFmt")?, Some(format))
    } else {
        (node, None)
    };
    formatting::leaf(advanced, &["w:val", "w:format"])?;
    let kind = advanced.attr("w:val")?;
    match advanced.attr("w:format") {
        Some(pattern) if kind == "custom" && CustomNumberFormat::valid_pattern(pattern) => {
            level.custom_format = Some(Box::new(CustomNumberFormat { pattern: pattern.into(), has_fallback: fallback.is_some() }));
            level.format = fallback.unwrap_or_default();
        }
        None if fallback.is_none() => level.format = NumFormat::from_ooxml(kind),
        _ => return None,
    }
    Some(())
}

fn level_paragraph(root: &El, p: &mut Level) -> Option<()> {
    if !root.attrs.is_empty() {
        return None;
    }
    for node in root.elements() {
        match node.name.as_str() {
            "w:tabs" if node.attrs.is_empty() => {
                let mut children = node.elements();
                let tab = children.next()?;
                if children.next().is_some() || tab.name != "w:tab" || !matches!(tab.attr("w:val"), Some("num" | "left")) {
                    return None;
                }
                formatting::leaf(tab, &["w:val", "w:pos"])?;
                p.tab = Some(formatting::twips(tab.attr("w:pos")?)?);
            }
            "w:ind" => {
                formatting::leaf(node, &["w:left", "w:hanging", "w:firstLine"])?;
                p.indent = formatting::optional(node.attr("w:left"), formatting::twips)?.unwrap_or(p.indent);
                p.hanging = match (node.attr("w:hanging"), node.attr("w:firstLine")) {
                    (Some(value), None) => formatting::twips(value)?,
                    (None, Some(value)) => -formatting::twips(value)?,
                    (None, None) => p.hanging,
                    _ => return None,
                };
            }
            _ => return None,
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn word_gallery_identifiers_survive_list_edits() {
        let sample = br#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
           <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0" w:tplc="0809000F" w:tentative="0"><w:start w:val="3"/></w:lvl></w:abstractNum>
           <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;
        let mut document = document::Document::from_text("List");
        document.numbering = decode(sample).unwrap().into();
        let level = &mut std::sync::Arc::make_mut(&mut document.numbering).abstracts[0].levels[0];
        assert_eq!(level.template_code, Some(0x0809000F));
        assert_eq!(level.tentative, Some(false));
        level.start = 7;
        let output = crate::output::write_as(&document, crate::Flavor::Document).unwrap().unwrap();
        let saved = super::super::read(&output).unwrap();
        let after = &saved.numbering.abstracts[0].levels[0];
        assert_eq!((after.start, after.template_code, after.tentative), (7, Some(0x0809000F), Some(false)));
        let text = std::str::from_utf8(sample).unwrap();
        for bad in ["123", "-FFFFFFF", "0809000X"] {
            assert!(decode(text.replace("0809000F", bad).as_bytes()).is_none());
        }
    }

    const COMPATIBLE_LIST: &str = r#"<w:numbering
        xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
        xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
        xmlns:word2010="http://schemas.microsoft.com/office/word/2010/wordml"
        xmlns:listid="http://schemas.microsoft.com/office/word/2016/wordml/cid"
        mc:Ignorable="listid">
        <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0">
            <w:start w:val="1"/>
            <mc:AlternateContent>
                <mc:Choice Requires="word2010"><w:numFmt w:val="custom" w:format="α, β, γ, ..."/></mc:Choice>
                <mc:Fallback><w:numFmt w:val="decimalZero"/></mc:Fallback>
            </mc:AlternateContent>
        </w:lvl></w:abstractNum>
        <w:num w:numId="2" listid:durableId="122503482"><w:abstractNumId w:val="1"/></w:num>
    </w:numbering>"#;

    #[test]
    fn custom_numbering_retains_its_old_word_fallback_and_instance_identity() {
        use document::numbering::Counters;

        let mut doc = document::Document::from_text("A list");
        doc.numbering = decode(COMPATIBLE_LIST.as_bytes()).unwrap().into();
        let read = &doc.numbering;
        assert_eq!(read.durable_ids.get(&2), Some(&122503482));
        assert_eq!(read.level(2, 0).unwrap().format, NumFormat::DecimalZero);
        let mut counters = Counters::default();
        for expected in ["α.", "β.", "γ."] {
            assert_eq!(counters.next_label(read, 2, 0).unwrap().0, expected);
        }
        let numbers = std::sync::Arc::make_mut(&mut doc.numbering);
        let fresh = numbers.restart(2).unwrap();
        assert!(!numbers.durable_ids.contains_key(&fresh));
        numbers.abstracts[0].levels[0].start = 2;

        let output = crate::output::write_as(&doc, crate::Flavor::Document).unwrap().unwrap();
        let saved = super::super::read(&output).unwrap();
        assert_eq!(saved.numbering.as_ref(), doc.numbering.as_ref());
        assert_eq!(Counters::default().next_label(&saved.numbering, 2, 0).unwrap().0, "β.");
        let mut legal = (*saved.numbering).clone();
        legal.abstracts[0].levels[0].legal = true;
        assert_eq!(Counters::default().next_label(&legal, 2, 0).unwrap().0, "02.");
    }

    #[test]
    fn invalid_numbering_extensions_remain_rejected() {
        for (actual, invalid) in [
            ("122503482", "0"),
            ("122503482", "2147483647"),
            ("122503482", "-1"),
            ("122503482", "4294967296"),
            ("http://schemas.microsoft.com/office/word/2016/wordml/cid", "urn:other"),
            ("http://schemas.microsoft.com/office/word/2010/wordml", "urn:other"),
            ("Requires=\"word2010\"", "Requires=\"w14\""),
            ("w:val=\"decimalZero\"", "w:val=\"custom\""),
            ("<w:start w:val=\"1\"/>", "<w:numFmt w:val=\"decimal\"/>"),
            ("</mc:Fallback>", "<w:numFmt w:val=\"decimal\"/></mc:Fallback>"),
        ] {
            assert!(decode(COMPATIBLE_LIST.replace(actual, invalid).as_bytes()).is_none(), "{invalid}");
        }
        let oversize = "α".repeat(1 + CustomNumberFormat::MAX_PATTERN_BYTES / 2);
        assert!(decode(COMPATIBLE_LIST.replace("α, β, γ, ...", &oversize).as_bytes()).is_none());
    }
}
