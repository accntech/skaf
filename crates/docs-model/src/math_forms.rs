//! Whole-expression constructors for editable equation starters.
//! Only complete, bounded forms are recognized. No expansion, recursion,
//! environment lookup or reinterpretation of the supplied text is allowed.
use super::{Arg, FracKind, MNode, MRun, ScriptKind, is_nary_char};

fn text(word: &str) -> Arg {
    if word == "?" { Vec::new() } else { vec![MNode::plain_text_node(word)] }
}

fn one(value: &str) -> Option<char> {
    let mut chars = value.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

fn size(value: &str) -> Option<usize> {
    value.parse().ok().filter(|n| (1..=12).contains(n))
}

fn frame(pair: &str, args: Vec<Arg>) -> Option<MNode> {
    let mut it = pair.chars();
    let glyph = |c| (c != '.').then_some(c);
    let ends = [glyph(it.next()?), glyph(it.next()?)];
    if it.next().is_some() {
        return None;
    }
    let divider = (args.len() > 1).then_some('|');
    Some(MNode::fence(ends, args, divider))
}

fn grid(style: &str, height: usize, width: usize) -> Option<MNode> {
    let outside = match style {
        "empty" | "diagonal" => "?",
        "unit" => "0",
        _ => return None,
    };
    let mut rows = Vec::with_capacity(height);
    for row in 0..height {
        rows.push((0..width).map(|col| text(if style != "empty" && row == col { "1" } else { outside })).collect());
    }
    Some(MNode::Matrix { rows, col_jc: Vec::new() })
}

fn scripts(style: &str, base: Arg, lower: &str, upper: &str) -> Option<MNode> {
    let kind = match style {
        "below" => ScriptKind::Sub,
        "above" => ScriptKind::Sup,
        "both" => ScriptKind::SubSup,
        "left" => ScriptKind::Pre,
        _ => return None,
    };
    Some(MNode::Script { kind, base, sub: text(lower), sup: text(upper) })
}

fn call(name: &str, style: &str, value: &str) -> Option<MNode> {
    super::function_word(name)?;
    let base = MNode::Run(MRun::plain(name));
    let operator = match style {
        "direct" => base,
        "inverse" => scripts("above", vec![base], "?", "−1")?,
        "base" => scripts("below", vec![base], "?", "?")?,
        "condition" => MNode::Lim { upper: false, e: vec![base], lim: Vec::new() },
        _ => return None,
    };
    Some(MNode::Func { name: vec![operator], e: text(value) })
}

fn build(words: &[&str]) -> Option<MNode> {
    Some(match words {
        ["fraction", shape, top, bottom] => {
            let kind = match *shape {
                "stack" => FracKind::Bar,
                "slash" => FracKind::Linear,
                "slant" => FracKind::Skewed,
                "atop" => FracKind::NoBar,
                _ => return None,
            };
            MNode::Frac { kind, num: text(top), den: text(bottom) }
        }
        ["scripts", style, base, sub, sup] => scripts(style, text(base), sub, sup)?,
        ["root", degree] => {
            MNode::Rad { deg_hide: *degree == "hidden", deg: if *degree == "hidden" { Vec::new() } else { text(degree) }, e: Vec::new() }
        }
        ["aggregate", operator, bounds] => {
            let chr = one(operator)?;
            if !is_nary_char(chr) {
                return None;
            }
            let (sub_hide, sup_hide) = match *bounds {
                "none" => (true, true),
                "lower" => (false, true),
                "range" => (false, false),
                _ => return None,
            };
            MNode::Nary { chr, lim_loc: None, grow: false, sub_hide, sup_hide, sub: Vec::new(), sup: Vec::new(), e: Vec::new() }
        }
        ["differential", var] => MNode::plain_text_node(format!("d{}", one(var)?)),
        ["fence", pair, fields] => frame(pair, vec![vec![]; size(fields)?])?,
        ["choose", pair, n, k] => frame(pair, vec![vec![MNode::Frac { kind: FracKind::NoBar, num: text(n), den: text(k) }]])?,
        ["lines", pattern, rows] => {
            let lines = MNode::EqArr { rows: vec![Vec::new(); size(rows)?] };
            match *pattern {
                "stack" => lines,
                "cases" => frame("{.", vec![vec![lines]])?,
                _ => return None,
            }
        }
        ["function", name, style, value] => call(name, style, value)?,
        ["accent", accent, base] => MNode::Acc { chr: one(accent)?, e: text(base) },
        ["rule", side, content] => MNode::Bar { top: placement(side)?, e: text(content) },
        ["box"] => MNode::BorderBox { hide: [false; 4], strike: [false; 4], e: Vec::new() },
        ["brace", side, mode] => {
            let top = placement(side)?;
            let brace = MNode::GroupChr { chr: if top { '⏞' } else { '⏟' }, top, e: Vec::new() };
            match *mode {
                "plain" => brace,
                "caption" => MNode::Lim { upper: top, e: vec![brace], lim: Vec::new() },
                _ => return None,
            }
        }
        ["label", side, symbol, caption] => MNode::Lim { upper: placement(side)?, e: text(symbol), lim: text(caption) },
        ["matrix", pattern, h, w, fences] => {
            let matrix = grid(pattern, size(h)?, size(w)?)?;
            if *fences == "bare" { matrix } else { frame(fences, vec![vec![matrix]])? }
        }
        ["symbol", name] => MNode::plain_text_node(match *name {
            "define" => "≔",
            "compare" => "==",
            "add-assign" => "+=",
            "subtract-assign" => "−=",
            "definition" => "≝",
            "measure" => "≞",
            "delta" => "≜",
            "center-dots" => "⋯",
            "low-dots" => "…",
            "vertical-dots" => "⋮",
            "falling-dots" => "⋱",
            "rising-dots" => "⋰",
            _ => return None,
        }),
        _ => return None,
    })
}
fn placement(side: &str) -> Option<bool> {
    match side {
        "over" => Some(true),
        "under" => Some(false),
        _ => None,
    }
}

pub(super) fn parse(source: &str) -> Option<Arg> {
    if source.len() > 192 {
        return None;
    }
    let body = source.strip_prefix(r"\form{")?.strip_suffix('}')?;
    let mut words = [""; 5];
    let mut count = 0;
    for token in body.split_ascii_whitespace() {
        *words.get_mut(count)? = token;
        count += 1;
    }
    Some(vec![build(&words[..count])?])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn constructor_budget_and_fallback() {
        for bad in [
            r"\form{matrix unit 0 2 bare}",
            r"\form{matrix empty 12 13 bare}",
            r"\form{unknown q}",
            r"\form{function sin direct a b c}",
            r"\form{root 4}+",
        ] {
            assert!(parse(bad).is_none());
        }
        assert!(parse(&format!(r"\form{{label over = {}}}", "a".repeat(200))).is_none());
        assert!(
            matches!(parse(r"\form{matrix empty 12 12 bare}").as_deref(),Some([MNode::Matrix{rows,..}]) if rows.len()==12 && rows.iter().all(|r|r.len()==12))
        );
    }
}
