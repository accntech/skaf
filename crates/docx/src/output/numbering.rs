use super::formatting::{align, character, twips, val};
use super::{Document, WORD, Xml};
use document::{
    numbering::{CustomNumberFormat, Level, LevelSuffix},
    section::NumFormat,
};
use std::collections::{BTreeMap, HashSet};

pub(crate) fn numbering(document: &Document) -> Option<Option<Vec<u8>>> {
    let lists = &document.numbering;
    if lists.nums.is_empty() && lists.abstracts.is_empty() && lists.bullets.is_empty() && lists.cleanup_id.is_none() {
        return Some(None);
    }
    if lists.nums.len() > 8192 || lists.abstracts.len() > 8192 {
        return None;
    }
    let mut xml = Xml::document();
    let custom_fallbacks = lists
        .abstracts
        .iter()
        .flat_map(|list| &list.levels)
        .chain(lists.nums.iter().flat_map(|list| list.level_overrides.iter().map(|(_, level)| level)))
        .any(|level| level.custom_format.as_ref().is_some_and(|custom| custom.has_fallback));
    let durable_ids = !lists.durable_ids.is_empty();
    xml.tag("w:numbering")
        .attr("xmlns:w", WORD)
        .attr("xmlns:w15", "http://schemas.microsoft.com/office/word/2012/wordml")
        .attr("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006")
        .attr_opt("xmlns:w14", custom_fallbacks.then_some("http://schemas.microsoft.com/office/word/2010/wordml"))
        .attr_opt("xmlns:w16cid", durable_ids.then_some("http://schemas.microsoft.com/office/word/2016/wordml/cid"))
        .attr("mc:Ignorable", if durable_ids { "w15 w16cid" } else { "w15" })
        .open();
    if lists.bullets.len() > 512 {
        return None;
    }
    let mut number = 0;
    for (id, marker) in &lists.bullets {
        let [w, h] = marker.size;
        if ![w, h].into_iter().all(|d| (0.01..=1584.).contains(&d)) {
            return None;
        }
        xml.tag("w:numPicBullet").attr("w:numPicBulletId", id).open();
        xml.open("w:pict", &[]);
        xml.tag("v:shape")
            .attr("xmlns:v", "urn:schemas-microsoft-com:vml")
            .attr("xmlns:o", "urn:schemas-microsoft-com:office:office")
            .attr("id", format_args!("_x0000_i{}", u64::from(*id) + 1025))
            .attr("type", "#_x0000_t75")
            .attr("style", format_args!("width:{w}pt;height:{h}pt"))
            .attr("o:bullet", "t")
            .open();
        if marker.media.is_some() {
            number += 1;
            xml.tag("v:imagedata").attr("xmlns:r", super::RELS).attr("r:id", format_args!("rId{number}")).empty();
        }
        xml.close();
        xml.close();
        xml.close();
    }
    let mut definitions = HashSet::new();
    let mut identities = HashSet::new();
    for list in &lists.abstracts {
        if list.levels.len() > 9 || !definitions.insert(list.id) {
            return None;
        }
        xml.tag("w:abstractNum")
            .attr("w:abstractNumId", list.id)
            .attr_opt("w15:restartNumberingAfterBreak", list.restart_after_section_break.then_some("1"))
            .open();
        if let Some(value) = &list.nsid
            && identities.insert(value.to_ascii_uppercase())
        {
            val(&mut xml, "w:nsid", value);
        }
        let list_type = list.multi_level_type.as_deref().unwrap_or(if list.levels.len() <= 1 { "singleLevel" } else { "multilevel" });
        val(&mut xml, "w:multiLevelType", list_type);
        if let Some(value) = &list.tmpl {
            val(&mut xml, "w:tmpl", value);
        }
        if let Some(name) = &list.name {
            val(&mut xml, "w:name", name);
        }
        if let Some(style) = &list.style_link {
            val(&mut xml, "w:styleLink", style);
        }
        for (index, setting) in list.levels.iter().enumerate() {
            if list.explicit_levels.is_none_or(|levels| levels[index]) && !level(&mut xml, index as u8, setting) {
                return None;
            }
        }
        xml.close();
    }
    let mut instances = HashSet::new();
    for list in &lists.nums {
        let durable_id = lists.durable_ids.get(&list.id).copied();
        if !instances.insert(list.id)
            || !definitions.contains(&list.abstract_id)
            || list.id == 0
            || durable_id.is_some_and(|id| !crate::valid_numbering_identity(id))
        {
            return None;
        }
        xml.tag("w:num").attr("w:numId", list.id).attr_opt("w16cid:durableId", durable_id).open();
        val(&mut xml, "w:abstractNumId", list.abstract_id);
        let mut entries = BTreeMap::<u8, (Option<u32>, Option<&Level>)>::new();
        for (index, number) in &list.start_overrides {
            if *index >= 9 || entries.entry(*index).or_default().0.replace(*number).is_some() {
                return None;
            }
        }
        for (index, setting) in &list.level_overrides {
            if *index >= 9 || entries.entry(*index).or_default().1.replace(setting).is_some() {
                return None;
            }
        }
        for (index, (start, override_level)) in entries {
            xml.tag("w:lvlOverride").attr("w:ilvl", index).open();
            if let Some(number) = start {
                val(&mut xml, "w:startOverride", number);
            }
            if let Some(setting) = override_level
                && !level(&mut xml, index, setting)
            {
                return None;
            }
            xml.close();
        }
        xml.close();
    }
    if let Some(id) = lists.cleanup_id {
        val(&mut xml, "w:numIdMacAtCleanup", id);
    }
    xml.close();
    Some(Some(xml.into_bytes()))
}

fn level(xml: &mut Xml, index: u8, level: &Level) -> bool {
    xml.tag("w:lvl")
        .attr("w:ilvl", index)
        .attr_opt("w:tplc", level.template_code.map(|v| format!("{v:08X}")))
        .attr_opt("w:tentative", level.tentative.map(u8::from))
        .open();
    val(xml, "w:start", level.start);
    if !write_format(xml, level) {
        return false;
    }
    if !level.restart {
        val(xml, "w:lvlRestart", 0);
    } else if let Some(after) = level.restart_after {
        val(xml, "w:lvlRestart", after);
    }
    if let Some(style) = &level.style {
        val(xml, "w:pStyle", style);
    }
    if level.legal {
        xml.empty("w:isLgl", &[]);
    }
    val(
        xml,
        "w:suff",
        match level.suffix {
            LevelSuffix::Tab => "tab",
            LevelSuffix::Space => "space",
            LevelSuffix::Nothing => "nothing",
        },
    );
    val(xml, "w:lvlText", &level.text);
    if let Some(id) = level.picture {
        val(xml, "w:lvlPicBulletId", id);
    }
    if let Some(old) = level.legacy {
        xml.tag("w:legacy")
            .attr("w:legacy", u8::from(old.active))
            .attr_opt("w:legacySpace", old.space)
            .attr_opt("w:legacyIndent", old.indent)
            .empty();
    }
    val(xml, "w:lvlJc", align(level.align));
    xml.open("w:pPr", &[]);
    if let Some(tab) = level.tab {
        xml.open("w:tabs", &[]);
        xml.tag("w:tab").attr("w:val", "num").attr("w:pos", twips(tab)).empty();
        xml.close();
    }
    let hanging = twips(level.hanging);
    let indent = xml.tag("w:ind").attr("w:left", twips(level.indent));
    if hanging >= 0 {
        indent.attr("w:hanging", hanging).empty();
    } else {
        indent.attr("w:firstLine", hanging.saturating_abs()).empty();
    }
    xml.close();
    if !character(xml, &level.chr, false) {
        return false;
    }
    xml.close();
    true
}

fn write_format(xml: &mut Xml, level: &Level) -> bool {
    let Some(custom) = &level.custom_format else {
        val(xml, "w:numFmt", level.format.ooxml());
        return true;
    };
    if !CustomNumberFormat::valid_pattern(&custom.pattern)
        || matches!(level.format, NumFormat::None | NumFormat::Bullet)
        || !custom.has_fallback && level.format != NumFormat::Decimal
    {
        return false;
    }
    if custom.has_fallback {
        xml.open("mc:AlternateContent", &[]);
        xml.open("mc:Choice", &[("Requires", "w14")]);
    }
    xml.empty("w:numFmt", &[("w:val", "custom"), ("w:format", &custom.pattern)]);
    if custom.has_fallback {
        xml.close();
        xml.open("mc:Fallback", &[]);
        val(xml, "w:numFmt", level.format.ooxml());
        xml.close();
        xml.close();
    }
    true
}
