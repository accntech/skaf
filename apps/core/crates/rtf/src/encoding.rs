//! Decode text spans with a single streaming decoder per source code page.

use std::num::NonZeroUsize;

pub(crate) const SYMBOL_PAGE: u16 = u16::MAX;

#[derive(Default)]
pub struct TextDecoder {
    input: InputState,
    fallback: Fallback,
}

#[derive(Default)]
enum InputState {
    #[default]
    Ready,
    HighSurrogate(u16),
    Multibyte {
        page: u16,
        decoder: encoding_rs::Decoder,
    },
}

#[derive(Default)]
enum Fallback {
    #[default]
    None,
    Skip(NonZeroUsize),
}

impl Fallback {
    fn for_bytes(count: usize) -> Self {
        NonZeroUsize::new(count).map_or(Self::None, Self::Skip)
    }

    fn consume(&mut self, available: usize) -> usize {
        match *self {
            Self::None => 0,
            Self::Skip(remaining) => {
                let count = remaining.get().min(available);
                *self = Self::for_bytes(remaining.get() - count);
                count
            }
        }
    }
}

impl TextDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn skip(&mut self) -> bool {
        self.fallback.consume(1) != 0
    }

    pub fn end_fallback(&mut self) {
        self.fallback = Fallback::None;
    }

    pub fn unicode(&mut self, code: i32, fallback: usize, out: &mut String) {
        self.finish_multibyte(out);
        self.fallback = Fallback::for_bytes(fallback);
        if !(-32768..=65535).contains(&code) {
            return;
        }
        let unit = code as u16;
        let prior = std::mem::take(&mut self.input);
        match unit {
            0xd800..=0xdbff => self.input = InputState::HighSurrogate(unit),
            0xdc00..=0xdfff => {
                if let InputState::HighSurrogate(high) = prior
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
        self.input = InputState::Ready;
        out.push(value);
    }

    pub fn byte(&mut self, byte: u8, page: u16, out: &mut String) {
        self.bytes(&[byte], page, out);
    }

    pub fn bytes(&mut self, input: &[u8], page: u16, out: &mut String) {
        let skipped = self.fallback.consume(input.len());
        let input = &input[skipped..];
        if input.is_empty() {
            return;
        }
        match self.input {
            InputState::HighSurrogate(_) => self.input = InputState::Ready,
            InputState::Multibyte { page: active, .. } if active != page => {
                self.finish_multibyte(out)
            }
            InputState::Ready | InputState::Multibyte { .. } => {}
        }
        if matches!(self.input, InputState::Ready) && input.is_ascii() && !input.contains(&0) {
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
        if let InputState::Multibyte { decoder, .. } = &mut self.input {
            decode(decoder, input, false, out);
            return;
        }
        let Some(encoding) = code_pages::multibyte_encoding_name(page)
            .and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes()))
        else {
            out.extend(input.iter().copied().filter(|&byte| byte != 0).map(|byte| code_pages::code_page_byte(page, byte)));
            return;
        };
        let mut decoder = encoding.new_decoder_without_bom_handling();
        decode(&mut decoder, input, false, out);
        self.input = InputState::Multibyte { page, decoder };
    }

    pub fn finish_multibyte(&mut self, out: &mut String) {
        if let InputState::Multibyte { decoder, .. } = &mut self.input {
            decode(decoder, &[], true, out);
            self.input = InputState::Ready;
        }
    }

    pub fn finish(&mut self, out: &mut String) {
        self.finish_multibyte(out);
        self.input = InputState::Ready;
        self.end_fallback();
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
