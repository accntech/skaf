use super::*;
use skaf_docs_reader_model::{
    numbering::{AbstractNum, Level, LevelSuffix, Num},
    section::NumFormat,
};

pub(crate) fn list_format(n: i32) -> NumFormat {
    match n {
        1 => NumFormat::UpperRoman,
        2 => NumFormat::LowerRoman,
        3 => NumFormat::UpperLetter,
        4 => NumFormat::LowerLetter,
        5 => NumFormat::Ordinal,
        6 => NumFormat::CardinalText,
        7 => NumFormat::OrdinalText,
        22 => NumFormat::DecimalZero,
        23 => NumFormat::Bullet,
        255 => NumFormat::None,
        _ => NumFormat::Decimal,
    }
}

impl Reader {
    pub(super) fn read_lists(&mut self, root: Group<'_>) {
        let Some(table) = root.get("listtable") else { return };
        let mut seen = HashMap::new();
        let numbering = Arc::make_mut(&mut self.doc.numbering);
        for list in table.groups().filter(|g| g.destination().0 == "list").take(4096) {
            let Some(source) = list.param("listid") else { continue };
            let id = numbering.abstracts.len() as u32;
            let mut levels = Vec::new();
            for group in list.groups().filter(|g| g.destination().0 == "listlevel").take(9) {
                let format = list_format(group.param("levelnfc").or_else(|| group.param("levelnfcn")).unwrap_or(0));
                let start = group.param("levelstartat").unwrap_or(1).max(0) as u32;
                let indent = points(group.param("li").unwrap_or(720));
                let hanging = -points(group.param("fi").unwrap_or(-360));
                let raw = group.get("leveltext").and_then(|text| text.string(1252, 256)).unwrap_or_default();
                let body = raw.trim_end_matches(';').chars().skip(1);
                let mut pattern = String::new();
                for ch in body {
                    if let 0..=8 = ch as u32 {
                        pattern.push('%');
                        pattern.push(char::from(b'1' + ch as u8));
                    } else {
                        pattern.push(ch);
                    }
                }
                if pattern.is_empty() {
                    pattern = if format == NumFormat::Bullet { String::from("•") } else { format!("%{}.", levels.len() + 1) };
                }
                let suffix = match group.param("levelfollow") {
                    Some(1) => LevelSuffix::Space,
                    Some(2) => LevelSuffix::Nothing,
                    _ => LevelSuffix::Tab,
                };
                let align = match group.param("leveljc") {
                    Some(1) => Align::Center,
                    Some(2) => Align::Right,
                    _ => Align::Left,
                };
                levels.push(Level { start, format, text: pattern, align, indent, hanging, suffix, ..Default::default() });
            }
            if !levels.is_empty() {
                seen.insert(source, id);
                numbering.abstracts.push(AbstractNum { id, levels, ..Default::default() });
            }
        }
        if let Some(overrides) = root.get("listoverridetable") {
            for item in overrides.groups().take(4096) {
                let Some(abstract_id) = item.param("listid").and_then(|n| seen.get(&n)).copied() else { continue };
                let Some(ls) = item.param("ls") else { continue };
                let id = numbering.nums.len() as u32 + 1;
                let start_overrides = item
                    .groups()
                    .filter(|g| g.destination().0 == "lfolevel")
                    .take(9)
                    .enumerate()
                    .filter_map(|(i, level)| {
                        let start = u32::try_from(level.param("levelstartat")?).ok()?;
                        Some((i as u8, start))
                    })
                    .collect();
                numbering.nums.push(Num { id, abstract_id, start_overrides, ..Default::default() });
                self.numbers.insert(ls, id);
            }
        }
    }
}
