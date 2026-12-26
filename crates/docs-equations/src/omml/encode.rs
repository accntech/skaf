use skaf_docs_model::{Rgb, math::*};

/// String sink for well-formed XML fragments. Element and attribute names
/// supplied by callers are markup, and values are treated as character data.
#[derive(Default)]
pub struct W {
    pub s: String,
}

impl W {
    fn tag(&mut self, name: &str, attributes: &[(&str, &str)], end: &str) {
        self.s.push('<');
        self.s.push_str(name);
        for (key, value) in attributes {
            self.s.push(' ');
            self.s.push_str(key);
            self.s.push_str("=\"");
            escape(&mut self.s, value, true);
            self.s.push('"');
        }
        self.s.push_str(end);
    }
    pub fn open(&mut self, name: &str, attributes: &[(&str, &str)]) {
        self.tag(name, attributes, ">");
    }
    pub fn empty(&mut self, name: &str, attributes: &[(&str, &str)]) {
        self.tag(name, attributes, "/>");
    }
    pub fn close(&mut self, name: &str) {
        self.s.reserve(name.len() + 3);
        self.s.extend(["</", name, ">"]);
    }
    pub fn text(&mut self, content: &str) {
        escape(&mut self.s, content, false);
    }
    pub fn leaf(&mut self, name: &str, attributes: &[(&str, &str)], value: &str) {
        self.open(name, attributes);
        self.text(value);
        self.close(name);
    }
    pub fn val(&mut self, name: &str, value: &str) {
        self.empty(name, &[("w:val", value)]);
    }
    pub fn raw(&mut self, fragment: &str) {
        self.s.push_str(fragment);
    }
    fn math_value(&mut self, name: &str, value: &str) {
        self.empty(name, &[("m:val", value)]);
    }
    fn flag(&mut self, name: &str, value: bool) {
        self.math_value(name, if value { "1" } else { "0" });
    }
}

fn escape(destination: &mut String, input: &str, attribute: bool) {
    let mut cursor = 0;
    for (offset, ch) in input.char_indices() {
        let code = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            '\r' => "&#13;",
            '\t' if attribute => "&#9;",
            '\n' if attribute => "&#10;",
            '\u{0}'..='\u{8}' | '\u{b}'..='\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => "",
            _ => continue,
        };
        destination.push_str(&input[cursor..offset]);
        destination.push_str(code);
        cursor = offset + ch.len_utf8();
    }
    destination.push_str(&input[cursor..]);
}

pub fn write_equation(w: &mut W, linear: &str, display: bool, equation: &Math, color: Option<Rgb>) {
    if display {
        w.open("m:oMathPara", &[]);
        let align = match equation.jc {
            MathJc::CenterGroup => None,
            MathJc::Center => Some("center"),
            MathJc::Right => Some("right"),
            MathJc::Left => Some("left"),
        };
        if let Some(align) = align {
            w.open("m:oMathParaPr", &[]);
            w.math_value("m:jc", align);
            w.close("m:oMathParaPr");
        }
    }
    let unchanged_color = super::safe_retained(&equation.omml).is_some_and(|root| super::decode::inherited_color(&root) == color);
    if unchanged_color {
        w.raw(&equation.omml);
    } else {
        let fallback;
        let nodes = if equation.nodes.is_empty() {
            fallback = parse_linear(linear);
            &fallback
        } else {
            &equation.nodes
        };
        Encoder { sink: w, host: Host::Word, color }.equation(nodes);
    }
    if display {
        w.close("m:oMathPara");
    }
}

pub fn resolve_numbers(math: &Math, display: bool, counter: &mut u32) -> Option<Math> {
    if !display {
        return None;
    }
    let [MNode::EqArr { rows }] = math.nodes.as_slice() else {
        return None;
    };
    let mut automatic = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let marker = row.iter().enumerate().find_map(|(i, n)| {
            let MNode::Run(run) = n else {
                return None;
            };
            if run.nor || run.lit {
                return None;
            }
            Some((i, run.text.split_once('#')?.1))
        });
        if let Some((part, following)) = marker {
            *counter = counter.saturating_add(1);
            if following.is_empty() && part + 1 == row.len() {
                automatic.push((index, *counter));
            }
        }
    }
    if automatic.is_empty() {
        return None;
    }
    let mut updated = rows.clone();
    for (index, number) in automatic {
        updated[index].push(MNode::Delim {
            beg: Some('('),
            end: Some(')'),
            sep: None,
            grow: true,
            shp_match: false,
            elems: vec![vec![MNode::Run(MRun::new(number.to_string()))]],
        });
    }
    Some(Math { jc: math.jc, linear: math.linear, omml: String::new(), nodes: vec![MNode::EqArr { rows: updated }] })
}

pub fn math_pr(w: &mut W, p: &MathProps) {
    let operator = match p.operators.placement {
        BrkBin::Before => "before",
        BrkBin::After => "after",
        BrkBin::Repeat => "repeat",
    };
    let repeat = match p.operators.repeated_subtraction {
        BrkBinSub::MinusMinus => "--",
        BrkBinSub::MinusPlus => "-+",
        BrkBinSub::PlusMinus => "+-",
    };
    w.open("m:mathPr", &[]);
    w.math_value("m:brkBin", operator);
    w.math_value("m:brkBinSub", repeat);
    if p.continuation.at_right {
        w.empty("m:wrapRight", &[]);
    } else {
        let points = if p.continuation.indent.is_finite() { p.continuation.indent.clamp(0.0, 1584.0) } else { DEFAULT_WRAP_INDENT };
        w.math_value("m:wrapIndent", &((20.0 * points).round() as u32).to_string());
    }
    w.close("m:mathPr");
}

#[derive(Clone, Copy)]
enum Host {
    Word,
    Drawing { size: Option<u32> },
}
struct Encoder<'a> {
    sink: &'a mut W,
    host: Host,
    color: Option<Rgb>,
}
const FACE: &str = "Cambria Math";

fn drawing_size(points: f32) -> Option<u32> {
    points.is_finite().then(|| (points * 100.0).round().clamp(100.0, 400_000.0) as u32)
}

pub(super) fn drawing(nodes: &[MNode], points: f32) -> String {
    let mut xml = W::default();
    Encoder { sink: &mut xml, host: Host::Drawing { size: drawing_size(points) }, color: None }.equation(nodes);
    xml.s
}

impl Encoder<'_> {
    fn equation(&mut self, nodes: &[MNode]) {
        self.argument("m:oMath", nodes, 0);
    }

    fn argument(&mut self, name: &str, nodes: &[MNode], depth: usize) {
        // Keep the explicit empty root form for an empty equation.
        if nodes.is_empty() && depth != 0 {
            self.sink.empty(name, &[]);
            return;
        }
        self.sink.open(name, &[]);
        if depth <= MAX_DEPTH {
            for node in nodes {
                self.term(node, depth + 1);
            }
        }
        self.sink.close(name);
    }

    fn host_props(&mut self, face: &str, bold: bool, italic: bool, size: Option<f32>, color: Option<Rgb>) {
        match self.host {
            Host::Word => {
                let w = &mut self.sink;
                w.open("w:rPr", &[]);
                w.empty("w:rFonts", &[("w:ascii", face), ("w:hAnsi", face)]);
                for (on, flag) in [(bold, "w:b"), (italic, "w:i")] {
                    if on {
                        w.empty(flag, &[]);
                    }
                }
                if let Some(color) = color {
                    w.val("w:color", &color.hex());
                }
                if let Some(points) = size.filter(|pt| pt.is_finite()) {
                    let half_points = ((points * 2.0).round().clamp(2.0, 3276.0) as u32).to_string();
                    w.val("w:sz", &half_points);
                    w.val("w:szCs", &half_points);
                }
                w.close("w:rPr");
            }
            Host::Drawing { size: default } => {
                let w = &mut self.sink;
                let size = size.and_then(drawing_size).or(default).map(|value| value.to_string());
                let mut attrs = [("lang", "en-US"); 4];
                let mut end = 1;
                for (present, name, value) in [(size.is_some(), "sz", size.as_deref().unwrap_or_default()), (bold, "b", "1"), (italic, "i", "1")] {
                    if present {
                        attrs[end] = (name, value);
                        end += 1;
                    }
                }
                w.open("a:rPr", &attrs[..end]);
                if let Some(color) = color {
                    w.open("a:solidFill", &[]);
                    w.empty("a:srgbClr", &[("val", &color.hex())]);
                    w.close("a:solidFill");
                }
                w.empty("a:latin", &[("typeface", face)]);
                w.close("a:rPr");
            }
        }
    }

    fn properties(&mut self, name: &str, write: impl FnOnce(&mut W)) {
        self.sink.open(name, &[]);
        write(self.sink);
        self.end_properties(name);
    }

    fn end_properties(&mut self, name: &str) {
        self.sink.open("m:ctrlPr", &[]);
        self.host_props(FACE, false, true, None, None);
        self.sink.close("m:ctrlPr");
        self.sink.close(name);
    }

    fn run(&mut self, run: &MRun) {
        self.sink.open("m:r", &[]);
        let style = (!run.nor).then_some(run.sty).flatten().map(|sty| match sty {
            MSty::Plain => "p",
            MSty::Bold => "b",
            MSty::Italic => "i",
            MSty::BoldItalic => "bi",
        });
        let alphabet = if run.nor {
            None
        } else {
            match run.scr {
                MScr::Roman => None,
                MScr::Script => Some("script"),
                MScr::Fraktur => Some("fraktur"),
                MScr::DoubleStruck => Some("double-struck"),
                MScr::SansSerif => Some("sans-serif"),
                MScr::Monospace => Some("monospace"),
            }
        };
        if style.is_some() || alphabet.is_some() || run.nor || run.lit || run.brk.is_some() {
            let w = &mut self.sink;
            w.open("m:rPr", &[]);
            for (on, tag) in [(run.lit, "m:lit"), (run.nor, "m:nor")] {
                if on {
                    w.empty(tag, &[]);
                }
            }
            for (tag, value) in [("m:scr", alphabet), ("m:sty", style)] {
                if let Some(value) = value {
                    w.math_value(tag, value);
                }
            }
            if let Some(align) = run.brk {
                if align == 0 {
                    w.empty("m:brk", &[]);
                } else {
                    w.empty("m:brk", &[("m:alnAt", &align.to_string())]);
                }
            }
            w.close("m:rPr");
        }
        let (face, bold, italic) = if run.nor {
            (
                run.font.as_deref().unwrap_or(FACE),
                matches!(run.sty, Some(MSty::Bold | MSty::BoldItalic)),
                matches!(run.sty, Some(MSty::Italic | MSty::BoldItalic)),
            )
        } else {
            (FACE, false, false)
        };
        self.host_props(face, bold, italic, run.size, run.color.or(self.color));
        self.sink.leaf("m:t", &[("xml:space", "preserve")], &run.text);
        self.sink.close("m:r");
    }

    fn layout(&mut self, depth: usize, shape: (&str, &str), attributes: impl FnOnce(&mut W), args: &[(&str, &[MNode])]) {
        let (mark, pr) = shape;
        self.sink.open(mark, &[]);
        self.properties(pr, attributes);
        for (name, value) in args {
            self.argument(name, value, depth);
        }
        self.sink.close(mark);
    }

    fn term(&mut self, node: &MNode, depth: usize) {
        match node {
            MNode::Run(run) => self.run(run),
            MNode::Frac { kind, num, den } => self.layout(
                depth,
                ("m:f", "m:fPr"),
                |w| {
                    let fraction_type = match kind {
                        FracKind::Bar => return,
                        FracKind::Skewed => "skw",
                        FracKind::Linear => "lin",
                        FracKind::NoBar => "noBar",
                    };
                    w.math_value("m:type", fraction_type);
                },
                &[("m:num", num), ("m:den", den)],
            ),
            MNode::Script { kind, base, sub, sup } => match kind {
                ScriptKind::Pre => self.layout(depth, ("m:sPre", "m:sPrePr"), |_| {}, &[("m:sub", sub), ("m:sup", sup), ("m:e", base)]),
                ScriptKind::Sub => self.layout(depth, ("m:sSub", "m:sSubPr"), |_| {}, &[("m:e", base), ("m:sub", sub)]),
                ScriptKind::Sup => self.layout(depth, ("m:sSup", "m:sSupPr"), |_| {}, &[("m:e", base), ("m:sup", sup)]),
                ScriptKind::SubSup => self.layout(depth, ("m:sSubSup", "m:sSubSupPr"), |_| {}, &[("m:e", base), ("m:sub", sub), ("m:sup", sup)]),
            },
            MNode::Rad { deg, deg_hide, e } => self.layout(
                depth,
                ("m:rad", "m:radPr"),
                |w| {
                    positive_flags(w, [("m:degHide", *deg_hide)]);
                },
                &[("m:deg", deg), ("m:e", e)],
            ),
            MNode::Nary { chr, lim_loc, grow, sub_hide, sup_hide, sub, sup, e } => self.layout(
                depth,
                ("m:nary", "m:naryPr"),
                |w| {
                    char_option(w, "m:chr", Some(*chr), '∫');
                    if let Some(location) = lim_loc {
                        w.math_value("m:limLoc", if *location == LimLoc::UndOvr { "undOvr" } else { "subSup" });
                    }
                    positive_flags(w, [("m:grow", *grow), ("m:subHide", *sub_hide), ("m:supHide", *sup_hide)]);
                },
                &[("m:sub", sub), ("m:sup", sup), ("m:e", e)],
            ),
            MNode::Delim { beg, end, sep, grow, shp_match, elems } => {
                self.sink.open("m:d", &[]);
                self.properties("m:dPr", |w| {
                    for (tag, ch, default) in [("m:begChr", *beg, '('), ("m:sepChr", *sep, '|'), ("m:endChr", *end, ')')] {
                        char_option(w, tag, ch, default);
                    }
                    if !grow {
                        w.flag("m:grow", false);
                    }
                    if *shp_match {
                        w.math_value("m:shp", "match");
                    }
                });
                for e in elems {
                    self.argument("m:e", e, depth);
                }
                self.sink.close("m:d");
            }
            MNode::Func { name, e } => self.layout(depth, ("m:func", "m:funcPr"), |_| {}, &[("m:fName", name), ("m:e", e)]),
            MNode::Lim { upper, e, lim } => {
                let kind = if *upper { ("m:limUpp", "m:limUppPr") } else { ("m:limLow", "m:limLowPr") };
                self.layout(depth, kind, |_| {}, &[("m:e", e), ("m:lim", lim)]);
            }
            MNode::Acc { chr, e } => self.layout(depth, ("m:acc", "m:accPr"), |w| put_char(w, "m:chr", Some(*chr)), &[("m:e", e)]),
            MNode::Bar { top, e } => self.layout(depth, ("m:bar", "m:barPr"), |w| put_position(w, *top), &[("m:e", e)]),
            MNode::BorderBox { hide, strike, e } => self.layout(
                depth,
                ("m:borderBox", "m:borderBoxPr"),
                |w| {
                    positive_flags(w, ["m:hideTop", "m:hideBot", "m:hideLeft", "m:hideRight"].into_iter().zip(*hide));
                    positive_flags(w, ["m:strikeH", "m:strikeV", "m:strikeBLTR", "m:strikeTLBR"].into_iter().zip(*strike));
                },
                &[("m:e", e)],
            ),
            MNode::Boxed { e } => self.layout(depth, ("m:box", "m:boxPr"), |_| {}, &[("m:e", e)]),
            MNode::GroupChr { chr, top, e } => self.layout(
                depth,
                ("m:groupChr", "m:groupChrPr"),
                |w| {
                    put_char(w, "m:chr", Some(*chr));
                    put_position(w, *top);
                    w.math_value("m:vertJc", if *top { "bot" } else { "top" });
                },
                &[("m:e", e)],
            ),
            MNode::EqArr { rows } => {
                self.sink.open("m:eqArr", &[]);
                self.properties("m:eqArrPr", |w| {
                    positive_flags(w, [("m:maxDist", rows.iter().any(|r| has_number_mark(r)))]);
                });
                for row in rows {
                    self.argument("m:e", row, depth);
                }
                self.sink.close("m:eqArr");
            }
            MNode::Matrix { rows, col_jc } => self.matrix(rows, col_jc, depth),
            MNode::Phant { show, zero_wid, zero_asc, zero_desc, e } => self.layout(
                depth,
                ("m:phant", "m:phantPr"),
                |w| {
                    w.flag("m:show", *show);
                    positive_flags(w, [("m:zeroWid", *zero_wid), ("m:zeroAsc", *zero_asc), ("m:zeroDesc", *zero_desc)]);
                },
                &[("m:e", e)],
            ),
        }
    }

    fn matrix(&mut self, rows: &[Vec<Arg>], justify: &[ColJc], depth: usize) {
        let rows = &rows[..rows.len().min(MAX_MATRIX_ROWS)];
        let columns = rows.iter().map(Vec::len).max().unwrap_or_default().clamp(1, MAX_MATRIX_COLS);
        self.sink.open("m:m", &[]);
        self.properties("m:mPr", |w| {
            w.open("m:mcs", &[]);
            let mut columns = (0..columns).map(|index| justify.get(index).copied().unwrap_or_default()).peekable();
            while let Some(jc) = columns.next() {
                let mut count = 1_u8;
                while columns.next_if_eq(&jc).is_some() {
                    count += 1;
                }
                w.open("m:mc", &[]);
                w.open("m:mcPr", &[]);
                w.math_value("m:count", &count.to_string());
                w.math_value(
                    "m:mcJc",
                    match jc {
                        ColJc::Left => "left",
                        ColJc::Center => "center",
                        ColJc::Right => "right",
                    },
                );
                w.close("m:mcPr");
                w.close("m:mc");
            }
            w.close("m:mcs");
        });
        for row in rows {
            self.sink.open("m:mr", &[]);
            for index in 0..columns {
                self.argument("m:e", row.get(index).map_or(&[], Vec::as_slice), depth);
            }
            self.sink.close("m:mr");
        }
        self.sink.close("m:m");
    }
}

fn positive_flags<'a>(w: &mut W, flags: impl IntoIterator<Item = (&'a str, bool)>) {
    for (name, value) in flags {
        if value {
            w.flag(name, true);
        }
    }
}
fn put_position(w: &mut W, top: bool) {
    w.math_value("m:pos", if top { "top" } else { "bot" });
}
fn char_option(w: &mut W, name: &str, value: Option<char>, default: char) {
    if value != Some(default) {
        put_char(w, name, value);
    }
}
fn put_char(w: &mut W, name: &str, value: Option<char>) {
    let mut utf8 = [0; 4];
    w.math_value(name, value.map_or("", |ch| ch.encode_utf8(&mut utf8)));
}
