use document::{Rgb, math::*, symbol_fonts};
use xml_tree::El;

fn property<'a>(parent: Option<&'a El>, name: &str) -> Option<&'a El> {
    parent?.child(name)
}

fn value<'a>(parent: Option<&'a El>, name: &str) -> Option<&'a str> {
    property(parent, name)?.attr_or_plain("m:val")
}

fn switch(element: &El, att: &str) -> bool {
    element.attr_or_plain(att).is_none_or(|v| {
        let v = v.trim();
        !(v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false"))
    })
}

fn enabled(parent: Option<&El>, name: &str, default: bool) -> bool {
    property(parent, name).map_or(default, |p| switch(p, "m:val"))
}

fn character(parent: Option<&El>, name: &str, default: Option<char>) -> Option<char> {
    match property(parent, name) {
        Some(element) => element.attr_or_plain("m:val").and_then(|v| v.chars().next()),
        None => default,
    }
}

pub fn para_jc(para: &El) -> MathJc {
    match value(para.child("m:oMathParaPr"), "m:jc") {
        Some("center") => MathJc::Center,
        Some("right") => MathJc::Right,
        Some("left") => MathJc::Left,
        _ => MathJc::CenterGroup,
    }
}

fn length(value: &str) -> Option<f32> {
    let text = value.trim();
    if text.len() > 40 {
        return None;
    }
    // Find the suffix by looking from the end so exponent spellings like
    // 1e2pt and 1e-2 are still parsed by the standard numeric parser.
    let suffix_length = text.bytes().rev().take_while(u8::is_ascii_alphabetic).count();
    let (amount, suffix) = text.split_at(text.len() - suffix_length);
    let factor = match suffix.to_ascii_lowercase().as_str() {
        "" => 1.0 / 20.0,
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "pc" | "pi" => 12.0,
        "px" => 0.75,
        "emu" => 1.0 / 12_700.0,
        _ => return None,
    };
    let points = (amount.trim_end().parse::<f64>().ok()? * factor) as f32;
    (points.is_finite() && points >= 0.0).then(|| points.min(1584.0))
}

pub fn read_math_pr(element: &El) -> MathProps {
    let settings = Some(element);
    MathProps::new(
        match value(settings, "m:brkBin") {
            Some("after") => BrkBin::After,
            Some("repeat") => BrkBin::Repeat,
            _ => BrkBin::Before,
        },
        match value(settings, "m:brkBinSub") {
            Some("-+") => BrkBinSub::MinusPlus,
            Some("+-") => BrkBinSub::PlusMinus,
            _ => BrkBinSub::MinusMinus,
        },
        value(settings, "m:wrapIndent").and_then(length).unwrap_or(DEFAULT_WRAP_INDENT),
        enabled(settings, "m:wrapRight", false),
    )
}

pub fn read_omath(root: &El, jc: MathJc) -> Math {
    let mut reader = Decoder { remaining: super::MAX_ELEMENTS };
    let nodes = reader.sequence(root, 0);
    Math { nodes, jc, omml: root.to_xml(), linear: false }
}

pub(super) fn inherited_color(root: &El) -> Option<Rgb> {
    let mut reader = Decoder { remaining: super::MAX_ELEMENTS };
    let mut nodes = reader.sequence(root, 0);
    shared_color(&mut nodes)
}

fn shared_color(nodes: &mut [MNode]) -> Option<Rgb> {
    #[derive(Clone, Copy)]
    enum RunColor {
        Unseen,
        Shared(Rgb),
        KeepIndividual,
    }

    let mut color = RunColor::Unseen;
    on_runs(nodes, 0, &mut |run| {
        color = match (color, run.color) {
            (RunColor::Unseen, Some(color)) => RunColor::Shared(color),
            (RunColor::Shared(shared), Some(color)) if shared == color => RunColor::Shared(shared),
            _ => RunColor::KeepIndividual,
        };
    });
    match color {
        RunColor::Shared(color) => Some(color),
        RunColor::Unseen | RunColor::KeepIndividual => None,
    }
}

pub fn lift_color(math: &mut Math) -> Option<Rgb> {
    let shared = shared_color(&mut math.nodes)?;
    on_runs(&mut math.nodes, 0, &mut |run| run.color = None);
    Some(shared)
}

fn on_runs(nodes: &mut [MNode], depth: usize, apply: &mut impl FnMut(&mut MRun)) {
    if depth > MAX_DEPTH {
        return;
    }
    let next = depth + 1;
    for node in nodes {
        match node {
            MNode::Run(run) => apply(run),
            MNode::Frac { num, den, .. } => [num, den].into_iter().for_each(|a| on_runs(a, next, apply)),
            MNode::Script { base, sub, sup, .. } => [base, sub, sup].into_iter().for_each(|a| on_runs(a, next, apply)),
            MNode::Nary { sub, sup, e, .. } => [sub, sup, e].into_iter().for_each(|a| on_runs(a, next, apply)),
            MNode::Rad { deg, e, .. } => [deg, e].into_iter().for_each(|a| on_runs(a, next, apply)),
            MNode::Func { name, e } => [name, e].into_iter().for_each(|a| on_runs(a, next, apply)),
            MNode::Lim { e, lim, .. } => [e, lim].into_iter().for_each(|a| on_runs(a, next, apply)),
            MNode::EqArr { rows: args } | MNode::Delim { elems: args, .. } => {
                args.iter_mut().for_each(|a| on_runs(a, next, apply));
            }
            MNode::Matrix { rows, .. } => rows.iter_mut().flatten().for_each(|a| on_runs(a, next, apply)),
            MNode::Acc { e, .. }
            | MNode::Bar { e, .. }
            | MNode::BorderBox { e, .. }
            | MNode::Boxed { e }
            | MNode::GroupChr { e, .. }
            | MNode::Phant { e, .. } => on_runs(e, next, apply),
        }
    }
}

struct Decoder {
    remaining: usize,
}

impl Decoder {
    fn sequence(&mut self, root: &El, depth: usize) -> Arg {
        let mut out = Vec::new();
        self.extend(&mut out, root, depth);
        out
    }

    fn extend(&mut self, out: &mut Arg, root: &El, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for child in root.elements() {
            if self.remaining == 0 {
                break;
            }
            self.remaining -= 1;
            match child.name.as_str() {
                "m:r" | "w:r" => {
                    if let Some(run) = read_run(child) {
                        append(out, run);
                    }
                }
                "w:ins" | "w:moveTo" | "w:smartTag" | "w:customXml" | "w:hyperlink" | "w:fldSimple" | "w:dir" | "w:bdo" | "m:oMath" => {
                    self.extend(out, child, depth + 1)
                }
                "mc:AlternateContent" | "w:sdt" => {
                    let payload = if child.name == "w:sdt" {
                        child.child("w:sdtContent")
                    } else {
                        child.child("mc:Choice").or_else(|| child.child("mc:Fallback"))
                    };
                    if let Some(branch) = payload {
                        self.extend(out, branch, depth + 1);
                    }
                }
                _ => {
                    if let Some(term) = self.structure(child, depth + 1) {
                        out.push(term);
                    }
                }
            }
        }
    }

    fn contents(&mut self, root: &El, name: &str, depth: usize) -> Arg {
        root.child(name).map_or_else(Vec::new, |part| self.sequence(part, depth))
    }

    fn structure(&mut self, term: &El, depth: usize) -> Option<MNode> {
        let mut arg = |key| self.contents(term, key, depth);
        let tag = term.name.as_str();
        let node = match tag {
            "m:acc" => MNode::Acc { chr: character(term.child("m:accPr"), "m:chr", None).unwrap_or('\u{302}'), e: arg("m:e") },
            "m:bar" => MNode::Bar { top: value(term.child("m:barPr"), "m:pos") == Some("top"), e: arg("m:e") },
            "m:box" => MNode::Boxed { e: arg("m:e") },
            "m:borderBox" => {
                let flags = term.child("m:borderBoxPr");
                MNode::BorderBox {
                    hide: ["m:hideTop", "m:hideBot", "m:hideLeft", "m:hideRight"].map(|n| enabled(flags, n, false)),
                    strike: ["m:strikeH", "m:strikeV", "m:strikeBLTR", "m:strikeTLBR"].map(|n| enabled(flags, n, false)),
                    e: arg("m:e"),
                }
            }
            "m:d" => {
                let settings = term.child("m:dPr");
                let mut elems: Vec<_> = term.children("m:e").map(|part| self.sequence(part, depth)).collect();
                if elems.is_empty() {
                    elems.push(Vec::new());
                }
                MNode::Delim {
                    beg: character(settings, "m:begChr", Some('(')),
                    end: character(settings, "m:endChr", Some(')')),
                    sep: character(settings, "m:sepChr", Some('|')),
                    grow: enabled(settings, "m:grow", true),
                    shp_match: value(settings, "m:shp") == Some("match"),
                    elems,
                }
            }
            "m:eqArr" => MNode::EqArr { rows: term.children("m:e").map(|row| self.sequence(row, depth)).collect() },
            "m:f" => MNode::Frac {
                kind: match value(term.child("m:fPr"), "m:type") {
                    Some("noBar") => FracKind::NoBar,
                    Some("skw") => FracKind::Skewed,
                    Some("lin") => FracKind::Linear,
                    _ => FracKind::Bar,
                },
                num: arg("m:num"),
                den: arg("m:den"),
            },
            "m:func" => MNode::Func { name: arg("m:fName"), e: arg("m:e") },
            "m:groupChr" => {
                let group = term.child("m:groupChrPr");
                MNode::GroupChr {
                    top: value(group, "m:pos") == Some("top"),
                    chr: character(group, "m:chr", None).unwrap_or('\u{23df}'),
                    e: arg("m:e"),
                }
            }
            "m:limLow" | "m:limUpp" => MNode::Lim { upper: tag == "m:limUpp", e: arg("m:e"), lim: arg("m:lim") },
            "m:m" => self.matrix(term, depth),
            "m:nary" => {
                let ops = term.child("m:naryPr");
                MNode::Nary {
                    chr: character(ops, "m:chr", None).unwrap_or('∫'),
                    lim_loc: match value(ops, "m:limLoc") {
                        Some("subSup") => Some(LimLoc::SubSup),
                        Some("undOvr") => Some(LimLoc::UndOvr),
                        _ => None,
                    },
                    grow: enabled(ops, "m:grow", false),
                    sub_hide: enabled(ops, "m:subHide", false),
                    sup_hide: enabled(ops, "m:supHide", false),
                    sub: arg("m:sub"),
                    sup: arg("m:sup"),
                    e: arg("m:e"),
                }
            }
            "m:phant" => {
                let state = term.child("m:phantPr");
                MNode::Phant {
                    show: enabled(state, "m:show", true),
                    zero_wid: enabled(state, "m:zeroWid", false),
                    zero_asc: enabled(state, "m:zeroAsc", false),
                    zero_desc: enabled(state, "m:zeroDesc", false),
                    e: arg("m:e"),
                }
            }
            "m:rad" => MNode::Rad { deg: arg("m:deg"), deg_hide: enabled(term.child("m:radPr"), "m:degHide", false), e: arg("m:e") },
            "m:sPre" | "m:sSub" | "m:sSubSup" | "m:sSup" => {
                let kind = match tag {
                    "m:sPre" => ScriptKind::Pre,
                    "m:sSub" => ScriptKind::Sub,
                    "m:sSup" => ScriptKind::Sup,
                    _ => ScriptKind::SubSup,
                };
                MNode::Script {
                    kind,
                    base: arg("m:e"),
                    sub: if kind != ScriptKind::Sup { arg("m:sub") } else { Vec::new() },
                    sup: if kind != ScriptKind::Sub { arg("m:sup") } else { Vec::new() },
                }
            }
            _ => return None,
        };
        Some(node)
    }

    fn matrix(&mut self, root: &El, depth: usize) -> MNode {
        let cols = root.child("m:mPr").and_then(|pr| pr.child("m:mcs"));
        let mut col_jc = Vec::new();
        if let Some(cols) = cols {
            for col in cols.children("m:mc") {
                let room = MAX_MATRIX_COLS - col_jc.len();
                if room == 0 {
                    break;
                }
                let settings = col.child("m:mcPr");
                let count = value(settings, "m:count").and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, room);
                let alignment = match value(settings, "m:mcJc") {
                    Some("left") => ColJc::Left,
                    Some("right") => ColJc::Right,
                    _ => ColJc::Center,
                };
                col_jc.resize(col_jc.len() + count, alignment);
            }
        }
        let rows = root
            .children("m:mr")
            .take(MAX_MATRIX_ROWS)
            .map(|row| row.children("m:e").take(MAX_MATRIX_COLS).map(|column| self.sequence(column, depth)).collect())
            .collect();
        MNode::Matrix { rows, col_jc }
    }
}

fn append(nodes: &mut Arg, run: MRun) {
    if let Some(MNode::Run(previous)) = nodes.last_mut()
        && run.brk.is_none()
        && previous.sty == run.sty
        && previous.scr == run.scr
        && previous.nor == run.nor
        && previous.lit == run.lit
        && previous.size == run.size
        && previous.color == run.color
        && previous.font == run.font
    {
        previous.text.push_str(&run.text);
        return;
    }
    nodes.push(MNode::Run(run));
}

fn style_weight(bold: bool, italic: bool) -> MSty {
    match (bold, italic) {
        (true, true) => MSty::BoldItalic,
        (true, false) => MSty::Bold,
        (false, true) => MSty::Italic,
        (false, false) => MSty::Plain,
    }
}

fn word_attr<'a>(props: &'a El, name: &str) -> Option<&'a str> {
    props.child(name)?.attr_or_plain("w:val")
}

fn word_text_font(props: Option<&El>) -> Option<&str> {
    let fonts = props?.child("w:rFonts")?;
    fonts.attr_or_plain("w:ascii").or_else(|| fonts.attr_or_plain("w:hAnsi"))
}

fn character_data(element: &El, family: &str) -> String {
    let symbol_font = symbol_fonts::is_symbol_font(family);
    let mut text = String::new();
    for leaf in element.elements() {
        match leaf.name.as_str() {
            "m:t" | "w:t" => {
                let data = leaf.text();
                if symbol_font {
                    text.extend(data.chars().map(|c| symbol_fonts::symbol_char(family, c).unwrap_or(c)));
                } else {
                    text.push_str(&data);
                }
            }
            "w:sym" => {
                let code =
                    leaf.attr_or_plain("w:char").and_then(|s| u32::from_str_radix(s.trim(), 16).ok()).and_then(char::from_u32).filter(|c| *c >= ' ');
                if let Some(code) = code {
                    let face = leaf.attr_or_plain("w:font").unwrap_or(family);
                    text.push(symbol_fonts::symbol_char(face, code).unwrap_or(code));
                }
            }
            "w:tab" => text.push('\t'),
            "w:noBreakHyphen" => text.push('\u{2011}'),
            _ => {}
        }
    }
    text
}

fn read_run(element: &El) -> Option<MRun> {
    let word = element.child("w:rPr");
    let family = word_text_font(word);
    let text = character_data(element, family.unwrap_or_default());
    if text.is_empty() {
        return None;
    }
    let math = element.child("m:rPr");
    let ordinary = element.name == "w:r";
    let sty = match value(math, "m:sty") {
        Some("p") => Some(MSty::Plain),
        Some("b") => Some(MSty::Bold),
        Some("i") => Some(MSty::Italic),
        Some("bi") => Some(MSty::BoldItalic),
        _ if ordinary => Some(MSty::Plain),
        _ => None,
    };
    let scr = match value(math, "m:scr") {
        Some("script") => MScr::Script,
        Some("fraktur") => MScr::Fraktur,
        Some("double-struck") => MScr::DoubleStruck,
        Some("sans-serif") => MScr::SansSerif,
        Some("monospace") => MScr::Monospace,
        _ => MScr::Roman,
    };
    let mut result = MRun {
        text,
        sty,
        scr,
        nor: ordinary || enabled(math, "m:nor", false),
        lit: enabled(math, "m:lit", false),
        brk: property(math, "m:brk")
            .map(|element| element.attr_or_plain("m:alnAt").and_then(|raw| raw.trim().parse::<u32>().ok()).unwrap_or(0).min(255) as u8),
        ..Default::default()
    };
    if let Some(pr) = word {
        result.size = word_attr(pr, "w:sz").and_then(|n| n.trim().parse::<f32>().ok()).map(|n| n * 0.5).filter(|n| (1.0..=1638.0).contains(n));
        result.color = word_attr(pr, "w:color").and_then(Rgb::parse);
        if result.nor {
            result.font = family.filter(|&face| !symbol_fonts::is_symbol_font(face)).map(str::to_owned);
            let bold = pr.child("w:b").is_some_and(|p| switch(p, "w:val"));
            let italic = pr.child("w:i").is_some_and(|p| switch(p, "w:val"));
            if bold || italic {
                result.sty = Some(style_weight(bold, italic));
            }
        }
    } else if !ordinary && let Some(pr) = element.child("a:rPr") {
        result.size = pr.attr("sz").and_then(xml_tree::value::to_u32).filter(|&sz| (100..=400_000).contains(&sz)).map(|sz| sz as f32 / 100.0);
        result.color = pr.child("a:solidFill").and_then(|fill| fill.child("a:srgbClr")).and_then(|srgb| srgb.attr("val")).and_then(Rgb::parse);
        if result.nor {
            result.font = pr.child("a:latin").and_then(|f| f.attr("typeface")).filter(|f| !f.is_empty()).map(str::to_owned);
            let bold = pr.attr("b").and_then(xml_tree::value::to_bool);
            let italic = pr.attr("i").and_then(xml_tree::value::to_bool);
            if bold.is_some() || italic.is_some() {
                result.sty = Some(style_weight(bold.unwrap_or(false), italic.unwrap_or(false)));
            }
        }
    }
    Some(result)
}
