use super::{ACCENT_MARKS, MAX_BYTES, MAX_NODES, NS, UNICODEMATH, take_prefix};
use skaf_docs_model::math::{
    ColJc, FracKind, LimLoc, MAX_DEPTH, MClass, MNode, MRun, MScr, MSty, ScriptKind, is_integral, math_alnum, math_class,
    to_interchange_linear as to_linear,
};
use std::borrow::Cow;
use std::fmt::Write;

pub(super) fn encode(nodes: &[MNode], display: bool, linear: &str) -> String {
    let mut writer = Writer { xml: String::with_capacity(256), remaining: MAX_NODES, bytes: MAX_BYTES, clipped: false };
    let _ = write!(writer.xml, "<math xmlns=\"{NS}\"");
    writer.xml.push_str(if display { " display=\"block\">" } else { ">" });
    writer.xml.push_str("<semantics>");
    writer.group(nodes, 0);
    let source = if linear.is_empty() && !writer.clipped { Cow::Owned(to_linear(nodes)) } else { Cow::Borrowed(linear) };
    if !source.is_empty() {
        let _ = write!(writer.xml, "<annotation encoding=\"{UNICODEMATH}\">");
        let mut bytes = MAX_BYTES;
        writer.text(take_prefix(&source, &mut bytes));
        writer.close("annotation");
    }
    writer.xml.push_str("</semantics></math>");
    writer.xml
}

struct Writer {
    xml: String,
    remaining: usize,
    bytes: usize,
    clipped: bool,
}

impl Writer {
    fn room(&mut self) -> bool {
        if let Some(next) = self.remaining.checked_sub(1) {
            self.remaining = next;
            true
        } else {
            self.clipped = true;
            false
        }
    }

    fn open(&mut self, tag: &str, attrs: &str) {
        self.xml.push('<');
        self.xml.push_str(tag);
        self.xml.push_str(attrs);
        self.xml.push('>');
    }

    fn close(&mut self, tag: &str) {
        self.xml.push_str("</");
        self.xml.push_str(tag);
        self.xml.push('>');
    }

    // All names and attribute fragments come from fixed vocabularies in this
    // module. User text always goes through the XML text encoder.
    fn text(&mut self, text: &str) {
        skaf_docs_xml::push_esc_attr(&mut self.xml, text);
    }

    fn token(&mut self, kind: &str, attrs: &str, text: &str) {
        self.open(kind, attrs);
        self.text(text);
        self.close(kind);
    }

    fn operator(&mut self, symbol: char, attrs: &str) {
        self.token("mo", attrs, symbol.encode_utf8(&mut [0; 4]));
    }

    fn group(&mut self, items: &[MNode], depth: usize) {
        self.open("mrow", "");
        self.sequence(items, depth, false);
        self.close("mrow");
    }

    fn sequence(&mut self, items: &[MNode], depth: usize, aligned: bool) {
        if depth > MAX_DEPTH {
            self.clipped |= !items.is_empty();
            return;
        }
        for item in items {
            if !self.room() {
                break;
            }
            self.node(item, depth + 1, aligned);
        }
    }

    fn run(&mut self, run: &MRun, aligned: bool) {
        let text = take_prefix(&run.text, &mut self.bytes);
        self.clipped |= text.len() < run.text.len();
        if text.is_empty() {
            return;
        }
        let mut color = String::new();
        if let Some(skaf_docs_model::Rgb(r, g, b)) = run.color {
            let _ = write!(color, " mathcolor=\"#{r:02X}{g:02X}{b:02X}\"");
        }
        if run.nor {
            self.token("mtext", &color, text);
            return;
        }

        let bold = matches!(run.sty, Some(MSty::Bold | MSty::BoldItalic));
        let italic = match run.sty {
            None => run.scr == MScr::Roman,
            Some(style) => matches!(style, MSty::Italic | MSty::BoldItalic),
        };
        let mut chars = text.char_indices().peekable();
        while let Some((start, symbol)) = chars.next() {
            if !self.room() {
                break;
            }

            if symbol.is_ascii_digit() || (symbol == '.' && chars.peek().is_some_and(|(_, ch)| ch.is_ascii_digit())) {
                let mut end = start + 1;
                while let Some((idx, ch)) = chars.next_if(|&(idx, ch)| {
                    ch.is_ascii_digit() || ch == '.' || ch == ',' && text.as_bytes().get(idx + 1).is_some_and(u8::is_ascii_digit)
                }) {
                    end = idx + ch.len_utf8();
                }
                let number = &text[start..end];
                if bold {
                    self.open("mn", &color);
                    for digit in number.chars() {
                        self.xml.push(math_alnum(digit, true, false, MScr::Roman));
                    }
                    self.close("mn");
                } else {
                    self.token("mn", &color, number);
                }
                continue;
            }
            if symbol.is_whitespace() || (aligned && symbol == '&') {
                continue;
            }
            if symbol.is_alphabetic() {
                let styled = if bold || run.scr != MScr::Roman { math_alnum(symbol, bold, italic, run.scr) } else { symbol };
                self.xml.push_str("<mi");
                if styled == symbol && !italic {
                    self.xml.push_str(" mathvariant=\"normal\"");
                }
                self.xml.push_str(&color);
                self.xml.push('>');
                self.text(styled.encode_utf8(&mut [0; 4]));
                self.close("mi");
            } else if math_class(symbol) == MClass::Ord && !symbol.is_ascii_punctuation() && symbol != '\u{2061}' {
                self.token("mi", &color, symbol.encode_utf8(&mut [0; 4]));
            } else {
                self.operator(symbol, &color);
            }
        }
    }

    fn function(&mut self, name: &[MNode], depth: usize) {
        if let [MNode::Run(run)] = name
            && !run.nor
            && !run.text.is_empty()
            && run.text.chars().all(char::is_alphabetic)
        {
            let text = take_prefix(&run.text, &mut self.bytes);
            self.clipped |= text.len() < run.text.len();
            self.token("mi", "", text);
        } else {
            self.group(name, depth);
        }
    }

    fn node(&mut self, item: &MNode, depth: usize, aligned: bool) {
        match item {
            MNode::Run(run) => self.run(run, aligned),
            MNode::Frac { kind, num, den } => match kind {
                FracKind::Linear | FracKind::Skewed => {
                    self.open("mrow", "");
                    self.group(num, depth);
                    self.operator(if *kind == FracKind::Linear { '/' } else { '⁄' }, "");
                    self.group(den, depth);
                    self.close("mrow");
                }
                _ => {
                    let thickness = if *kind == FracKind::NoBar { " linethickness=\"0\"" } else { "" };
                    self.open("mfrac", thickness);
                    self.group(num, depth);
                    self.group(den, depth);
                    self.close("mfrac");
                }
            },
            MNode::Script { kind, base, sub, sup } => {
                let tag = match kind {
                    ScriptKind::Sub => "msub",
                    ScriptKind::Sup => "msup",
                    ScriptKind::SubSup => "msubsup",
                    ScriptKind::Pre => "mmultiscripts",
                };
                self.open(tag, "");
                self.group(base, depth);
                if *kind == ScriptKind::Pre {
                    self.xml.push_str("<mprescripts/>");
                    for side in [sub, sup] {
                        if side.is_empty() {
                            self.xml.push_str("<none/>");
                        } else {
                            self.group(side, depth);
                        }
                    }
                } else {
                    if *kind != ScriptKind::Sup {
                        self.group(sub, depth);
                    }
                    if *kind != ScriptKind::Sub {
                        self.group(sup, depth);
                    }
                }
                self.close(tag);
            }
            MNode::Rad { deg, deg_hide, e } => {
                if *deg_hide || deg.is_empty() {
                    self.open("msqrt", "");
                    self.sequence(e, depth, false);
                    self.close("msqrt");
                } else {
                    self.open("mroot", "");
                    self.group(e, depth);
                    self.group(deg, depth);
                    self.close("mroot");
                }
            }
            MNode::Nary { chr, lim_loc, sub_hide, sup_hide, sub, sup, e, .. } => {
                let located = lim_loc.map_or(!is_integral(*chr), |loc| loc == LimLoc::UndOvr);
                let under = !sub_hide && !sub.is_empty();
                let over = !sup_hide && !sup.is_empty();
                let tags = if located { ["mover", "munder", "munderover"] } else { ["msup", "msub", "msubsup"] };
                let tag = (usize::from(under) * 2 + usize::from(over)).checked_sub(1).map(|index| tags[index]);
                self.open("mrow", "");
                if let Some(tag) = tag {
                    self.open(tag, "");
                }
                self.operator(*chr, " largeop=\"true\" movablelimits=\"false\"");
                if under {
                    self.group(sub, depth);
                }
                if over {
                    self.group(sup, depth);
                }
                if let Some(tag) = tag {
                    self.close(tag);
                }
                self.group(e, depth);
                self.close("mrow");
            }
            MNode::Delim { beg, end, sep, grow, elems, .. } => {
                self.open("mrow", "");
                if let Some(begin) = beg {
                    self.fence(*begin, *grow, " fence=\"true\" form=\"prefix\"");
                }
                for (index, elem) in elems.iter().enumerate() {
                    if !self.room() {
                        break;
                    }
                    if index > 0 {
                        self.fence(sep.unwrap_or('|'), *grow, " separator=\"true\"");
                    }
                    self.group(elem, depth);
                }
                if let Some(end) = end {
                    self.fence(*end, *grow, " fence=\"true\" form=\"postfix\"");
                }
                self.close("mrow");
            }
            MNode::Func { name, e } => {
                self.open("mrow", "");
                self.function(name, depth);
                self.operator('\u{2061}', "");
                self.group(e, depth);
                self.close("mrow");
            }
            MNode::Lim { upper, e, lim } => {
                let tag = if *upper { "mover" } else { "munder" };
                self.open(tag, "");
                self.function(e, depth);
                self.group(lim, depth);
                self.close(tag);
            }
            MNode::Acc { chr, e } => {
                let mark = ACCENT_MARKS.iter().find_map(|&(accent, mark)| (*chr == accent).then_some(mark)).unwrap_or(*chr);
                self.mark(true, " accent=\"true\"", e, mark, "", depth);
            }
            MNode::Bar { top, e } => {
                let (attrs, mark) = if *top { (" accent=\"true\"", '‾') } else { (" accentunder=\"true\"", '_') };
                self.mark(*top, attrs, e, mark, "", depth);
            }
            MNode::GroupChr { chr, top, e } => self.mark(*top, "", e, *chr, " stretchy=\"true\"", depth),
            MNode::BorderBox { hide, strike, e } => {
                let mut attrs = String::from(" notation=\"");
                let mut separator = "";
                let mut add = |notation: &str| {
                    attrs.push_str(separator);
                    attrs.push_str(notation);
                    separator = " ";
                };
                if hide == &[false; 4] {
                    add("box");
                } else {
                    for (&hidden, side) in hide.iter().zip(["top", "bottom", "left", "right"]) {
                        if !hidden {
                            add(side);
                        }
                    }
                }
                for (&drawn, kind) in strike.iter().zip(["horizontalstrike", "verticalstrike", "updiagonalstrike", "downdiagonalstrike"]) {
                    if drawn {
                        add(kind);
                    }
                }
                attrs.push('"');
                self.open("menclose", &attrs);
                self.sequence(e, depth, false);
                self.close("menclose");
            }
            MNode::Boxed { e } => self.group(e, depth),
            MNode::EqArr { rows } => self.table(rows.iter().map(std::slice::from_ref), true, &[], depth),
            MNode::Matrix { rows, col_jc } => self.table(rows.iter().map(Vec::as_slice), false, col_jc, depth),
            MNode::Phant { show, zero_wid, zero_asc, zero_desc, e } => {
                let padded = *zero_wid || *zero_asc || *zero_desc;
                if padded {
                    self.xml.push_str("<mpadded");
                    for (flag, field) in [(*zero_wid, "width"), (*zero_asc, "height"), (*zero_desc, "depth")] {
                        if flag {
                            let _ = write!(self.xml, " {field}=\"0\"");
                        }
                    }
                    self.xml.push('>');
                }
                let tag = if *show { "mrow" } else { "mphantom" };
                self.open(tag, "");
                self.sequence(e, depth, false);
                self.close(tag);
                if padded {
                    self.close("mpadded");
                }
            }
        }
    }

    fn fence(&mut self, symbol: char, grow: bool, attrs: &str) {
        self.xml.push_str("<mo");
        self.xml.push_str(attrs);
        if !grow {
            self.xml.push_str(" stretchy=\"false\"");
        }
        self.xml.push('>');
        self.text(symbol.encode_utf8(&mut [0; 4]));
        self.close("mo");
    }

    fn mark(&mut self, over: bool, style: &str, base: &[MNode], symbol: char, operator_attrs: &str, depth: usize) {
        let tag = if over { "mover" } else { "munder" };
        self.open(tag, style);
        self.group(base, depth);
        self.operator(symbol, operator_attrs);
        self.close(tag);
    }

    fn table<'a>(&mut self, rows: impl Iterator<Item = &'a [Vec<MNode>]>, aligned: bool, columns: &[ColJc], depth: usize) {
        self.open("mtable", if aligned { " displaystyle=\"true\"" } else { "" });
        for row in rows {
            if !self.room() {
                break;
            }
            self.open("mtr", "");
            for (column, cell) in row.iter().enumerate() {
                if !self.room() {
                    break;
                }
                let attrs = match columns.get(column) {
                    Some(ColJc::Left) => " columnalign=\"left\"",
                    Some(ColJc::Right) => " columnalign=\"right\"",
                    _ => "",
                };
                self.open("mtd", attrs);
                self.sequence(cell, depth, aligned);
                self.close("mtd");
            }
            self.close("mtr");
        }
        self.close("mtable");
    }
}
