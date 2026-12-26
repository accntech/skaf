//! Decode text spans with a single streaming decoder per source code page.

pub(crate) const SYMBOL_PAGE: u16 = u16::MAX;

#[derive(Default)]
pub struct TextDecoder {
    surrogate: Option<u16>,
    omit: usize,
    decoder: Option<(u16, encoding_rs::Decoder)>,
}

impl TextDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn skip(&mut self) -> bool {
        if self.omit == 0 {
            return false;
        }
        self.omit -= 1;
        true
    }

    pub fn end_fallback(&mut self) {
        self.omit = 0;
    }

    pub fn unicode(&mut self, code: i32, fallback: usize, out: &mut String) {
        self.finish_multibyte(out);
        self.omit = fallback;
        if !(-32768..=65535).contains(&code) {
            return;
        }
        let unit = code as u16;
        let prior = self.surrogate.take();
        match unit {
            0xd800..=0xdbff => self.surrogate = Some(unit),
            0xdc00..=0xdfff => {
                if let Some(high) = prior
                    && let Some(Ok(value)) = char::decode_utf16([high, unit]).next()
                {
                    out.push(value);
                }
            }
            0 => {}
            _ => out.push(char::from_u32(u32::from(unit)).unwrap_or_default()),
        }
    }

    pub fn char(&mut self, value: char, out: &mut String) {
        self.finish_multibyte(out);
        self.surrogate = None;
        out.push(value);
    }

    pub fn byte(&mut self, byte: u8, page: u16, out: &mut String) {
        self.bytes(&[byte], page, out);
    }

    pub fn bytes(&mut self, input: &[u8], page: u16, out: &mut String) {
        let skipped = self.omit.min(input.len());
        self.omit -= skipped;
        let input = &input[skipped..];
        if input.is_empty() {
            return;
        }
        self.surrogate = None;
        if self.decoder.as_ref().is_some_and(|(active, _)| *active != page) {
            self.finish_multibyte(out);
        }
        if self.decoder.is_none() && input.is_ascii() && !input.contains(&0) {
            out.push_str(std::str::from_utf8(input).unwrap_or_default());
            return;
        }
        if page == SYMBOL_PAGE {
            out.extend(
                input
                    .iter()
                    .copied()
                    .filter(|&byte| byte != 0)
                    .map(|byte| char::from_u32(u32::from(byte) + if byte >= 128 { 0xf000 } else { 0 }).unwrap_or_default()),
            );
            return;
        }
        if let Some(encoding) = skaf_code_pages::multibyte_encoding_name(page).and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes())) {
            let (_, decoder) = self.decoder.get_or_insert_with(|| (page, encoding.new_decoder_without_bom_handling()));
            decode(decoder, input, false, out);
        } else {
            out.extend(input.iter().copied().filter(|&byte| byte != 0).map(|byte| skaf_code_pages::code_page_byte(page, byte)));
        }
    }

    pub fn finish_multibyte(&mut self, out: &mut String) {
        if let Some((_, mut decoder)) = self.decoder.take() {
            decode(&mut decoder, &[], true, out);
        }
    }

    pub fn finish(&mut self, out: &mut String) {
        self.finish_multibyte(out);
        self.surrogate = None;
        self.omit = 0;
    }
}

fn decode(decoder: &mut encoding_rs::Decoder, mut input: &[u8], last: bool, out: &mut String) {
    let mut chunk = [0; 1024];
    loop {
        let (state, consumed, written, _) = decoder.decode_to_utf8(input, &mut chunk, last);
        let text = std::str::from_utf8(&chunk[..written]).unwrap_or_default();
        if text.as_bytes().contains(&0) {
            out.extend(text.chars().filter(|&ch| ch != '\0'));
        } else {
            out.push_str(text);
        }
        if state == encoding_rs::CoderResult::InputEmpty {
            return;
        }
        input = &input[consumed..];
    }
}

pub(crate) fn symbol(byte: u8) -> Option<char> {
    Some(match byte {
        b'~' => '\u{a0}',
        b'-' => '\u{ad}',
        b'_' => '\u{2011}',
        b'{' | b'}' | b'\\' => char::from(byte),
        _ => return None,
    })
}

pub(crate) fn special(word: &str) -> Option<char> {
    Some(match word {
        "line" => '\n',
        "tab" => '\t',
        "page" => '\x0c',
        "column" => '\x0e',
        "emdash" => '\u{2014}',
        "endash" => '\u{2013}',
        "emspace" => '\u{2003}',
        "enspace" => '\u{2002}',
        "qmspace" => '\u{2005}',
        "bullet" => '\u{2022}',
        "lquote" => '\u{2018}',
        "rquote" => '\u{2019}',
        "ldblquote" => '\u{201c}',
        "rdblquote" => '\u{201d}',
        "ltrmark" => '\u{200e}',
        "rtlmark" => '\u{200f}',
        "zwj" => '\u{200d}',
        "zwnj" => '\u{200c}',
        _ => return None,
    })
}
