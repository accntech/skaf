//! Read the editable controls stored in Word's legacy form field XML.

use std::borrow::Cow;

pub const MAX_ENTRIES: usize = 64;

pub type LegacyForm = Form<String>;
pub type FormView<'input> = Form<Cow<'input, str>>;

/// A label and the data needed to render one supported Word form control.
#[derive(Clone, Debug, PartialEq)]
pub struct Form<Text> {
    name: Text,
    pub value: FormValue<Text>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormValue<Text> {
    CheckBox(CheckBox),
    Text { max_len: Option<u32> },
    DropDown { entries: Vec<Text>, selected: usize },
}

/// Resolved toggle state and optional size in typographic points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CheckBox {
    pub checked: bool,
    pub size: Option<f32>,
}

impl<Text: AsRef<str>> Form<Text> {
    pub fn shown_text(&self) -> Option<&str> {
        let FormValue::DropDown { entries, selected } = &self.value else { return None };
        let selected_entry = entries.get(*selected)?;
        Some(selected_entry.as_ref())
    }

    pub fn name(&self) -> &str {
        self.name.as_ref()
    }

    pub fn checkbox(&self) -> Option<CheckBox> {
        match self.value {
            FormValue::CheckBox(value) => Some(value),
            _ => None,
        }
    }
}

struct Markup<'a>(&'a str);

struct Element<'a> {
    key: &'a str,
    properties: &'a str,
    is_empty: bool,
}

impl<'a> Iterator for Markup<'a> {
    type Item = Element<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (_, content) = self.0.split_once('<')?;
            if let Some((delimited, end)) = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")]
                .into_iter()
                .find_map(|(prefix, end)| content.strip_prefix(prefix).map(|body| (body, end)))
            {
                self.0 = delimited.split_once(end)?.1;
                continue;
            }

            let end = element_end(content)?;
            let (raw, tail) = content.split_at(end);
            self.0 = &tail[1..];
            let text = raw.trim_end();
            let is_empty = text.ends_with('/');
            let text = text.trim_end_matches('/');
            let offset = text.find(char::is_whitespace).unwrap_or(text.len());
            return Some(Element { key: &text[..offset], properties: &text[offset..], is_empty });
        }
    }
}

fn element_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut offset = 0;
    while offset < bytes.len() {
        let matches = bytes[offset..].iter().position(|&b| matches!(b, b'>' | b'"' | b'\''))?;
        offset += matches;
        let symbol = bytes[offset];
        if symbol == b'>' {
            return Some(offset);
        }
        offset += bytes[offset + 1..].iter().position(|&b| b == symbol)? + 2;
    }
    None
}

impl<'a> Element<'a> {
    fn raw_value(&self) -> Option<&'a str> {
        let mut attributes = self.properties.trim_start();
        while let Some((name, assignment)) = attributes.split_once('=') {
            let value = assignment.trim_start();
            let quote = match value.as_bytes().first()? {
                b'"' => '"',
                b'\'' => '\'',
                _ => return None,
            };
            let (inside, tail) = value[1..].split_once(quote)?;
            if name.trim() == "w:val" {
                return Some(inside);
            }
            attributes = tail.trim_start();
        }
        None
    }

    fn value(&self) -> Option<Cow<'a, str>> {
        self.raw_value().map(unescape)
    }

    fn number<T: std::str::FromStr>(&self) -> Option<T> {
        self.value()?.trim().parse().ok()
    }
}

fn replacement(reference: &str) -> Option<char> {
    let ch = match reference {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "apos" => '\'',
        "quot" => '"',
        _ => {
            let rest = reference.strip_prefix('#')?;
            let (digits, base) = rest.strip_prefix('x').map_or((rest, 10), |digits| (digits, 16));
            if digits.starts_with('+') {
                return None;
            }
            char::from_u32(u32::from_str_radix(digits, base).ok()?)?
        }
    };
    (ch >= ' ' && ch != '\u{fffe}' && ch != '\u{ffff}' || matches!(ch, '\t' | '\r' | '\n')).then_some(ch)
}

fn unescape(raw: &str) -> Cow<'_, str> {
    let Some(first) = raw.find('&') else { return Cow::Borrowed(raw) };
    let mut decoded = String::with_capacity(raw.len());
    decoded.push_str(&raw[..first]);
    for chunk in raw[first + 1..].split('&') {
        if let Some((ch, remaining)) = chunk.split_once(';').and_then(|(reference, tail)| Some((replacement(reference)?, tail))) {
            decoded.push(ch);
            decoded.push_str(remaining);
        } else {
            decoded.push('&');
            decoded.push_str(chunk);
        }
    }
    Cow::Owned(decoded)
}

fn checked(raw: &str) -> bool {
    !matches!(raw.trim(), "0" | "off" | "false")
}

impl LegacyForm {
    pub fn parse(xml: &str) -> Option<Self> {
        let Form { name, value } = Self::parse_view(xml)?;
        let value = match value {
            FormValue::CheckBox(toggle) => FormValue::CheckBox(toggle),
            FormValue::Text { max_len } => FormValue::Text { max_len },
            FormValue::DropDown { entries, selected } => {
                FormValue::DropDown { entries: entries.into_iter().map(Cow::into_owned).collect(), selected }
            }
        };
        Some(Self { name: name.into_owned(), value })
    }

    /// Unescaped labels borrow the original markup.
    pub fn parse_view(xml: &str) -> Option<FormView<'_>> {
        let mut markup = Markup(xml);
        let mut name = Cow::Borrowed("");
        let group = loop {
            let element = markup.next()?;
            match element.key {
                "w:name" => name = element.value().unwrap_or_default(),
                "w:checkBox" | "w:textInput" | "w:ddList" => break element,
                _ => (),
            }
        };

        let fields = markup.take_while(|element| !group.is_empty && element.key.strip_prefix('/') != Some(group.key));
        let value = match group.key {
            "w:textInput" => {
                let mut limit = None;
                for field in fields.filter(|field| field.key == "w:maxLength") {
                    limit = field.number::<u32>().filter(|&n| n > 0);
                }
                FormValue::Text { max_len: limit }
            }
            "w:checkBox" => {
                let (mut default, mut explicit, mut size) = (false, None, None);
                for field in fields {
                    match field.key {
                        "w:default" => default = field.value().as_deref().is_some_and(checked),
                        "w:checked" => explicit = Some(field.value().as_deref().is_none_or(checked)),
                        "w:size" => {
                            size =
                                field.number::<f32>().filter(|&points| points.is_finite() && points > 0.0).map(|points| (points * 0.5).min(1584.0));
                        }
                        _ => (),
                    }
                }
                FormValue::CheckBox(CheckBox { checked: explicit.unwrap_or(default), size })
            }
            "w:ddList" => {
                let mut entries = Vec::new();
                let mut default = None;
                let mut result = None;
                for field in fields {
                    match field.key {
                        "w:default" => default = field.number::<usize>(),
                        "w:result" => result = field.number::<usize>(),
                        "w:listEntry" if entries.len() < MAX_ENTRIES => {
                            if let Some(text) = field.value() {
                                entries.push(text);
                            }
                        }
                        _ => (),
                    }
                }
                let index = result.or(default).filter(|&position| position < entries.len()).unwrap_or(0);
                FormValue::DropDown { entries, selected: index }
            }
            _ => return None,
        };
        Some(Form { name, value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_box_explicit_state_takes_priority_and_sizes_use_half_points() {
        for (settings, expected_state, points) in [
            ("<w:sizeAuto/><w:default w:val='0'/>", false, None),
            ("<w:sizeAuto/><w:default w:val='1'/>", true, None),
            ("<w:default w:val='1'/><w:checked w:val='0'/>", false, None),
            ("<w:checked/><w:default w:val='0'/>", true, None),
            ("<w:default w:val='0'/><w:size w:val='30'/>", false, Some(15.0)),
            ("<w:size w:val='NaN'/><w:default w:val='off'/>", false, None),
        ] {
            let source = format!("<w:ffData><w:name w:val='Choice'/><w:checkBox>{settings}</w:checkBox></w:ffData>");
            let expected = Form { name: "Choice".into(), value: FormValue::CheckBox(CheckBox { checked: expected_state, size: points }) };
            assert_eq!(LegacyForm::parse(&source), Some(expected));
        }
    }

    #[test]
    fn dropdown_decodes_valid_references_once_and_preserves_malformed_ones() {
        let rows = "<w:listEntry w:val='first'/><w:listEntry w:val='B &amp; C &#x1F600;&#x9;&#13;&#10;&amp;#10;&lt;&gt;&quot;&apos;'/>";
        let document = format!("<w:ffData><w:name w:val='Choic&#x65;s'/><w:ddList>{rows}<w:result w:val='1'/></w:ddList></w:ffData>");
        let form = LegacyForm::parse(&document).unwrap();
        assert_eq!(form.name(), "Choices");
        assert_eq!(form.shown_text(), Some("B & C 😀\t\r\n&#10;<>\"'"));
        let inert = "&#0;&#xD800;&#x110000;&#-1;&#xZZ;&unknown;&amp";
        let xml = format!("<w:ddList><w:listEntry w:val='{inert}'/></w:ddList>");
        assert_eq!(LegacyForm::parse(&xml).unwrap().shown_text(), Some(inert));
    }

    #[test]
    fn only_supported_controls_and_bounded_list_entries_are_exposed() {
        let comment = "<!-- <w:checkBox/> --><![CDATA[<w:checkBox/>]]>";
        let xml = format!("{comment}<w:ddList><w:listEntry w:val = 'a > b'/></w:ddList>");
        assert_eq!(LegacyForm::parse(&xml).unwrap().shown_text(), Some("a > b"));
        let xml = format!("<w:ddList><w:result w:val='65'/>{}</w:ddList>", "<w:listEntry w:val='row'/>".repeat(100));
        assert_eq!(
            LegacyForm::parse(&xml),
            Some(Form { name: String::new(), value: FormValue::DropDown { entries: vec!["row".into(); MAX_ENTRIES], selected: 0 } })
        );
        assert_eq!(LegacyForm::parse(""), None);
        assert_eq!(LegacyForm::parse("<w:ffData><w:name w:val='not a control'/></w:ffData>"), None);
        assert_eq!(
            LegacyForm::parse("<w:name w:val='Notes'/><w:textInput><w:maxLength w:val='40'/></w:textInput>"),
            Some(Form { name: "Notes".into(), value: FormValue::Text { max_len: Some(40) } })
        );
    }
}
