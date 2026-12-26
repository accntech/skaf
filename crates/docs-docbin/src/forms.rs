//! Decode the bounded FFData record attached to a legacy form field.
//! The field is retained as editable form markup. No macros or links are run.
use crate::properties::Modifiers;
use crate::stream::{long, short};

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn number(&mut self) -> Option<u16> {
        let n = short(self.0, 0).ok()?;
        self.0 = &self.0[2..];
        Some(n)
    }

    fn text(&mut self, max: usize, terminated: bool) -> Option<String> {
        let size = usize::from(self.number()?);
        if size > max {
            return None;
        }
        let (data, rest) = self.0.split_at_checked(2 * size)?;
        self.0 = rest;
        if terminated && self.number()? != 0 {
            return None;
        }
        let chars = data.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes);
        char::decode_utf16(chars).map(|ch| ch.ok().filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))).collect()
    }
}

fn value(xml: &mut String, key: &'static str, text: &str) {
    xml.push_str("<w:");
    xml.push_str(key);
    xml.push_str(" w:val=\"");
    for ch in text.chars() {
        match ch {
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '&' => xml.push_str("&amp;"),
            '"' => xml.push_str("&quot;"),
            _ => xml.push(ch),
        }
    }
    xml.push_str("\"/>");
}

pub(super) fn read(properties: &[u8], data: &[u8], instruction: &str) -> Option<String> {
    let mut input = Modifiers::new(properties, false);
    let mut offset = None;
    while let Some((code, bytes)) = input.entry()? {
        if code == 0x6a03 {
            offset = Some(long(bytes, 0).ok()?);
        }
    }
    let start = data.get(offset?..)?;
    let size = long(start, 0).ok()?;
    if !(78..=65536).contains(&size) || short(start, 4).ok()? != 68 {
        return None;
    }
    let mut record = Input(start.get(68..size)?);
    if record.number()? != 65535 || record.number()? != 65535 {
        return None;
    }
    let flags = record.number()?;
    let kind = flags & 3;
    let expected = ["FORMTEXT", "FORMCHECKBOX", "FORMDROPDOWN"].get(usize::from(kind))?;
    if !instruction.eq_ignore_ascii_case(expected) {
        return None;
    }
    let current = (flags >> 2) & 31;
    let limit = record.number()?;
    let height = record.number()?;
    let name = record.text(20, true)?;
    let mut xml = String::from("<w:ffData>");
    value(&mut xml, "name", &name);
    let mut text = String::new();
    let mut default = 0;
    if kind == 0 {
        text = record.text(255, true)?;
    } else {
        default = record.number()?;
    }
    let format = record.text(64, true)?;
    for (tag, cap) in [("helpText", 255), ("statusText", 138), ("entryMacro", 32), ("exitMacro", 32)] {
        let content = record.text(cap, true)?;
        if !content.is_empty() {
            value(&mut xml, tag, &content);
        }
    }
    match kind {
        0 => {
            xml.push_str("<w:textInput>");
            let ty = ["regular", "number", "date", "currentDate", "currentTime", "calculated"].get(usize::from((flags >> 11) & 7))?;
            value(&mut xml, "type", ty);
            if !text.is_empty() {
                value(&mut xml, "default", &text);
            }
            if limit > 0 {
                value(&mut xml, "maxLength", &limit.to_string());
            }
            if !format.is_empty() {
                value(&mut xml, "format", &format);
            }
            xml.push_str("</w:textInput>");
        }
        1 => {
            if default > 1 || !matches!(current, 0 | 1 | 25) {
                return None;
            }
            xml.push_str("<w:checkBox>");
            if flags & 0x400 != 0 && height > 0 {
                value(&mut xml, "size", &height.to_string());
            } else {
                xml.push_str("<w:sizeAuto/>");
            }
            value(&mut xml, "default", &default.to_string());
            value(&mut xml, "checked", if current == 1 { "1" } else { "0" });
            xml.push_str("</w:checkBox>");
        }
        2 => {
            if record.number()? != 65535 {
                return None;
            }
            let count = record.number()?;
            if count > 25 || record.number()? != 0 {
                return None;
            }
            if count == 0 && default == 0 && matches!(current, 0 | 25) {
                xml.push_str("<w:ddList/></w:ffData>");
                return Some(xml);
            }
            if default >= count {
                return None;
            }
            let selected = if current == 25 {
                default
            } else if current < count {
                current
            } else {
                return None;
            };
            xml.push_str("<w:ddList>");
            value(&mut xml, "result", &selected.to_string());
            value(&mut xml, "default", &default.to_string());
            for _ in 0..count {
                value(&mut xml, "listEntry", &record.text(255, false)?);
            }
            xml.push_str("</w:ddList>");
        }
        _ => return None,
    }
    xml.push_str("</w:ffData>");
    (xml.len() <= 65536).then_some(xml)
}

#[cfg(test)]
mod tests {
    use super::read;
    use skaf_docs_model::legacy_form::LegacyForm;

    #[test]
    fn selected_value_is_escaped_and_truncation_fails_closed() {
        let mut record = vec![0u8; 68];
        record[4] = 68;
        let mut words = vec![65535u16, 65535, 0x8006, 0, 0, 1, 65, 0, 0];
        words.extend([0; 10]);
        words.extend([65535, 2, 0, 1, 66, 3, 60, 34, 38]);
        record.extend(words.into_iter().flat_map(u16::to_le_bytes));
        let size = record.len() as u32;
        record[..4].copy_from_slice(&size.to_le_bytes());
        let run = [3, 106, 0, 0, 0, 0];
        for end in 0..record.len() {
            assert!(read(&run, &record[..end], "FORMDROPDOWN").is_none());
        }
        assert!(read(&run, &record, "FORMTEXT").is_none());
        let xml = read(&run, &record, "FORMDROPDOWN").unwrap();
        assert!(xml.contains("&lt;&quot;&amp;"));
        assert_eq!(LegacyForm::parse(&xml).unwrap().shown_text(), Some("<\"&"));
    }
}
