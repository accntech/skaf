use std::fmt::Write;

pub fn esc(input: &str) -> String {
    let mut escaped = String::new();
    push_esc(&mut escaped, input);
    escaped
}

pub fn esc_font(name: &str) -> String {
    esc(&name.chars().filter(|ch| !ch.is_control()).collect::<String>()).replace(';', r"\'3b")
}

pub fn push_esc(output: &mut String, input: &str) {
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                output.push_str(r"\line ");
            }
            '\n' | '\u{b}' | '\u{2028}' => output.push_str(r"\line "),
            '\t' => output.push_str(r"\tab "),
            '\x0c' => output.push_str(r"\page "),
            '\x0e' => output.push_str(r"\column "),
            '\\' | '{' | '}' => {
                output.push('\\');
                output.push(ch);
            }
            '\u{a0}' => output.push_str(r"\~"),
            '\u{ad}' => output.push_str(r"\-"),
            '\u{2011}' => output.push_str(r"\_"),
            ch if ch.is_control() => {}
            ' '..='~' => output.push(ch),
            _ => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    let _ = write!(output, "\\u{}?", *unit as i16);
                }
            }
        }
    }
}

pub struct OutlineWriter(String);

impl OutlineWriter {
    pub fn new(default_font: &str) -> Self {
        let mut stream = format!(r"{{\rtf1\ansi\ansicpg1252\deff0\uc1{{\fonttbl{{\f0\fswiss {};}}}}{{\stylesheet", esc_font(default_font));
        for level in 1..=9 {
            let _ = write!(stream, r"{{\s{level}\li{}\fi-360\level{level} heading {level};}}", level * 360);
        }
        stream.push_str("}\n");
        Self(stream)
    }

    pub fn begin_title(&mut self) {
        self.0.push_str(r"\pard\s1\outlinelevel0\sb240\b\fs32 ");
    }

    pub fn end_title(&mut self) {
        self.0.push_str("\\b0\\par\n");
    }

    pub fn begin_body(&mut self, level: u8) {
        let indent = u32::from(level.min(8)) + 1;
        let _ = write!(self.0, r"\pard\s{}\outlinelevel{indent}\li{}\fs24 ", (indent + 1).min(9), indent * 360);
    }

    pub fn end_body(&mut self) {
        self.0.push_str("\\par\n");
    }

    pub fn line_break(&mut self) {
        self.0.push_str(r"\line ");
    }

    pub fn run(&mut self, text: &str, bold: bool, italic: bool, underline: bool) {
        if !bold && !italic && !underline {
            push_esc(&mut self.0, text);
        } else {
            self.0.push('{');
            for (active, word) in [(bold, r"\b"), (italic, r"\i"), (underline, r"\ul")] {
                if active {
                    self.0.push_str(word);
                }
            }
            self.0.push(' ');
            push_esc(&mut self.0, text);
            self.0.push('}');
        }
    }

    pub fn finish(mut self) -> String {
        self.0.push_str("}\n");
        self.0
    }
}
