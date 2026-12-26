use super::{ACCENT_MARKS, El, MAX_BYTES, MAX_NODES, MathTag};
use skaf_docs_model::math::{
    Arg, ColJc, FUNCTION_NAMES, FracKind, LimLoc, MAX_DEPTH, MNode, MRun, MSty, ScriptKind, is_integral, is_nary_char, merge_runs,
};

pub(super) fn decode(math: &El) -> Arg {
    let mut reader = Reader { elements: MAX_NODES, bytes: MAX_BYTES };
    merge_runs(reader.sequence(math, 0))
}

struct Reader {
    elements: usize,
    bytes: usize,
}

impl Reader {
    fn sequence(&mut self, parent: &El, depth: usize) -> Arg {
        if depth > MAX_DEPTH {
            return Arg::new();
        }
        let mut items = parent.elements().peekable();
        let mut result = Arg::new();
        while self.elements != 0 {
            let Some(el) = items.next() else { break };
            let mut part = self.element(el, depth);
            let next_is_argument = items.peek().is_some_and(|child| child.tag() != "mo");

            // Some producers omit the invisible function application sign.
            // The next MathML element then supplies the function argument.
            if el.tag() == "mi"
                && next_is_argument
                && let [MNode::Run(name)] = part.as_mut_slice()
                && FUNCTION_NAMES.contains(&name.text.as_str())
                && let Some(operand) = items.next()
            {
                name.sty = Some(MSty::Plain);
                result.push(MNode::Func { name: part, e: self.element(operand, depth + 1) });
                continue;
            }
            if let [MNode::Nary { e, .. }] = part.as_mut_slice()
                && e.is_empty()
                && let Some(operand) = items.next()
            {
                *e = self.element(operand, depth);
            }
            result.extend(part);
        }
        result
    }

    fn element(&mut self, el: &El, depth: usize) -> Arg {
        if depth > MAX_DEPTH || self.elements == 0 {
            return Arg::new();
        }
        self.elements -= 1;
        let depth = depth + 1;
        let mut children = el.elements();
        let node = match el.tag() {
            "mi" | "mn" | "mo" | "ms" | "mtext" => {
                let mut text = String::new();
                super::collect_text(&el.children, &mut self.bytes, &mut text);
                if text.trim().is_empty() {
                    return Arg::new();
                }
                let normal = el.tag() == "mtext";
                if !normal && text.trim().len() != text.len() {
                    text = text.trim().to_owned();
                }
                let plain = el.tag() == "mi" && el.attr("mathvariant") == Some("normal") && text.chars().nth(1).is_none();
                MNode::Run(MRun { text, nor: normal, sty: plain.then_some(MSty::Plain), ..Default::default() })
            }
            "mfrac" => {
                let thickness = el.attr("linethickness").unwrap_or("").trim();
                let scalar = thickness.trim_end_matches(|ch: char| ch.is_alphabetic() || ch == '%').trim_end();
                let kind = if yes(el, "bevelled") {
                    FracKind::Skewed
                } else if thickness.eq_ignore_ascii_case("none") || scalar == "0" {
                    FracKind::NoBar
                } else {
                    FracKind::Bar
                };
                let num = self.argument(children.next(), depth);
                let den = self.argument(children.next(), depth);
                MNode::Frac { kind, num, den }
            }
            "msqrt" => MNode::Rad { e: self.sequence(el, depth), deg: Arg::new(), deg_hide: true },
            "mroot" => {
                let radicand = children.next();
                let deg = self.argument(children.next(), depth);
                MNode::Rad { e: self.argument(radicand, depth), deg, deg_hide: false }
            }
            "msub" => self.script(el, Some(ScriptKind::Sub), false, depth),
            "msup" => self.script(el, Some(ScriptKind::Sup), true, depth),
            "msubsup" => self.script(el, Some(ScriptKind::SubSup), true, depth),
            "munder" => self.script(el, None, false, depth),
            "mover" => self.script(el, None, true, depth),
            "munderover" => self.script(el, None, true, depth),
            "mmultiscripts" => return self.multiscripts(el, depth),
            "mfenced" => {
                let beg = fence(el, "open", '(');
                let end = fence(el, "close", ')');
                let sep = fence(el, "separators", ',');
                let mut elems = Vec::new();
                while self.elements != 0 {
                    let Some(child) = children.next() else { break };
                    elems.push(self.element(child, depth));
                }
                MNode::Delim { beg, end, sep, elems, grow: true, shp_match: false }
            }
            "mtable" => return self.table(el, depth),
            "mphantom" => MNode::Phant { e: self.sequence(el, depth), show: false, zero_wid: false, zero_asc: false, zero_desc: false },
            "mpadded" => return self.padded(el, depth),
            "menclose" => return self.enclosure(el, depth),
            "semantics" => return self.argument(children.next(), depth),
            "annotation" | "annotation-xml" | "none" | "mspace" | "mprescripts" | "maligngroup" | "malignmark" => return Arg::new(),
            _ => return self.sequence(el, depth),
        };
        vec![node]
    }

    fn argument(&mut self, child: Option<&El>, depth: usize) -> Arg {
        child.map(|el| self.element(el, depth)).unwrap_or_default()
    }

    fn script(&mut self, el: &El, raised: Option<ScriptKind>, upper: bool, depth: usize) -> MNode {
        let mut args = el.elements();
        let base = self.argument(args.next(), depth);
        let first = args.next();
        let both = matches!(el.tag(), "msubsup" | "munderover");
        let (lower, higher) = if both {
            (first, args.next())
        } else if upper {
            (None, first)
        } else {
            (first, None)
        };
        let sub = self.argument(lower, depth);
        let sup = self.argument(higher, depth);
        if let Some(chr) = token_char(&base).filter(|&ch| is_nary_char(ch)) {
            let actual = if raised.is_some() { LimLoc::SubSup } else { LimLoc::UndOvr };
            let default = if is_integral(chr) { LimLoc::SubSup } else { LimLoc::UndOvr };
            return MNode::Nary {
                chr,
                lim_loc: (actual != default).then_some(actual),
                grow: false,
                sub_hide: sub.is_empty(),
                sup_hide: sup.is_empty(),
                sub,
                sup,
                e: Arg::new(),
            };
        }
        if let Some(kind) = raised {
            return MNode::Script { kind, base, sub, sup };
        }
        if both {
            return MNode::Lim { upper: true, e: vec![MNode::Lim { upper: false, e: base, lim: sub }], lim: sup };
        }

        let limit = if upper { sup } else { sub };
        if let Some(mark) = token_char(&limit) {
            if matches!(mark, '‾' | '¯') || (!upper && mark == '_') {
                return MNode::Bar { top: upper, e: base };
            }
            let plain_word = matches!(&base[..], [MNode::Run(r)] if r.text.chars().nth(1).is_some() && r.text.chars().all(char::is_alphabetic));
            let stretchy = matches!(mark, '⏞' | '⏟' | '⏜' | '⏝' | '⎴' | '⎵' | '←' | '→' | '↔' | '⇐' | '⇒' | '⇔');
            if stretchy && !plain_word {
                return MNode::GroupChr { chr: mark, top: upper, e: base };
            }
            if upper && let Some(chr) = combining(mark) {
                return MNode::Acc { chr, e: base };
            }
        }
        MNode::Lim { upper, e: base, lim: limit }
    }

    fn multiscripts(&mut self, el: &El, depth: usize) -> Arg {
        let mut args = el.elements();
        let base = self.argument(args.next(), depth);
        let mut slots = [None, None];
        let mut post_count = 0;
        let mut prescripts = None;
        for (index, part) in args.by_ref().take(MAX_NODES).enumerate() {
            if part.tag() == "mprescripts" {
                prescripts = Some((args.next(), args.next()));
                break;
            }
            if index < slots.len() {
                slots[index] = Some(part);
                post_count += 1;
            }
        }
        let base = if let Some((sub, sup)) = prescripts {
            vec![MNode::Script { kind: ScriptKind::Pre, base, sub: self.argument(sub, depth), sup: self.argument(sup, depth) }]
        } else {
            base
        };
        if post_count == 0 {
            return base;
        }
        let sub = self.argument(slots[0], depth);
        let sup = self.argument(slots[1], depth);
        let kind = match (sub.is_empty(), sup.is_empty()) {
            (true, true) => return base,
            (true, false) => ScriptKind::Sup,
            (false, true) => ScriptKind::Sub,
            (false, false) => ScriptKind::SubSup,
        };
        vec![MNode::Script { kind, base, sub, sup }]
    }

    fn table(&mut self, table: &El, depth: usize) -> Arg {
        const ROW_LIMIT: usize = 256;
        const COLUMN_LIMIT: usize = 256;
        let align = |value: &str| match value {
            "left" => ColJc::Left,
            "right" => ColJc::Right,
            _ => ColJc::Center,
        };
        let mut rows = Vec::new();
        let mut alignment_budget = self.elements;
        let mut marked = table.attr("displaystyle").is_some_and(|v| v.trim() == "true");
        let mut col_jc: Vec<_> = table.attr("columnalign").unwrap_or_default().split_whitespace().take(COLUMN_LIMIT).map(align).collect();
        // Cells and rows also spend budget, including empty cells.
        for row in table.elements().filter(|row| matches!(row.tag(), "mtr" | "mlabeledtr")).take(ROW_LIMIT) {
            if self.elements == 0 {
                break;
            }
            self.elements -= 1;
            marked |= row.tag() == "mlabeledtr";
            let get_alignment = rows.is_empty() && col_jc.is_empty();
            let mut cells = Vec::new();
            for cell in row.elements().filter(|cell| cell.tag() == "mtd").take(COLUMN_LIMIT) {
                if self.elements == 0 {
                    break;
                }
                self.elements -= 1;
                if get_alignment {
                    col_jc.push(align(cell.attr("columnalign").unwrap_or_default()));
                }
                if !marked {
                    marked = alignment_mark(cell, 2, &mut alignment_budget);
                }
                cells.push(self.sequence(cell, depth));
            }
            if get_alignment && col_jc.iter().all(|&position| position == ColJc::Center) {
                col_jc.clear();
            }
            rows.push(cells);
        }
        if rows.is_empty() {
            return Arg::new();
        }
        if marked && rows.iter().all(|row| row.len() <= 1) {
            vec![MNode::EqArr { rows: rows.into_iter().map(|mut row| row.pop().unwrap_or_default()).collect() }]
        } else {
            vec![MNode::Matrix { rows, col_jc }]
        }
    }

    fn padded(&mut self, el: &El, depth: usize) -> Arg {
        let [zero_wid, zero_asc, zero_desc] = ["width", "height", "depth"].map(|key| el.attr(key).is_some_and(|s| s.trim() == "0"));
        let mut e = self.sequence(el, depth);
        if !(zero_wid || zero_asc || zero_desc) {
            return e;
        }
        let mut show = true;
        if e.len() == 1
            && matches!(e.first(), Some(MNode::Phant { .. }))
            && let Some(MNode::Phant { e: inner, show: visible, .. }) = e.pop()
        {
            e = inner;
            show = visible;
        }
        vec![MNode::Phant { show, zero_wid, zero_asc, zero_desc, e }]
    }

    fn enclosure(&mut self, el: &El, depth: usize) -> Arg {
        let e = self.sequence(el, depth);
        let mut hide = [true; 4];
        let mut strike = [false; 4];
        for notation in el.attr("notation").unwrap_or_default().split_ascii_whitespace() {
            let names = ["top", "bottom", "left", "right"];
            if let Some(index) = names.iter().position(|key| notation.eq_ignore_ascii_case(key)) {
                hide[index] = false;
                continue;
            }
            let names = ["horizontalstrike", "verticalstrike", "updiagonalstrike", "downdiagonalstrike"];
            if let Some(index) = names.iter().position(|key| notation.eq_ignore_ascii_case(key)) {
                strike[index] = true;
                continue;
            }
            if notation.eq_ignore_ascii_case("radical") {
                return vec![MNode::Rad { deg: Arg::new(), deg_hide: true, e }];
            }
            if notation.eq_ignore_ascii_case("cross") {
                strike[2..].fill(true);
            }
            if notation.eq_ignore_ascii_case("actuarial") {
                hide[0] = false;
                hide[3] = false;
            }
            if ["box", "roundedbox", "circle"].iter().any(|key| notation.eq_ignore_ascii_case(key)) {
                hide.fill(false);
            }
        }
        if hide != [true; 4] || strike != [false; 4] { vec![MNode::BorderBox { hide, strike, e }] } else { e }
    }
}

fn yes(el: &El, key: &str) -> bool {
    el.attr(key).is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

fn fence(el: &El, key: &str, default: char) -> Option<char> {
    match el.attr(key) {
        Some(value) => value.trim().chars().next(),
        None => Some(default),
    }
}

fn token_char(arg: &[MNode]) -> Option<char> {
    let [MNode::Run(run)] = arg else { return None };
    let mut chars = run.text.trim().chars();
    let symbol = chars.next()?;
    chars.next().is_none().then_some(symbol)
}

fn alignment_mark(el: &El, tiers: usize, allowance: &mut usize) -> bool {
    for child in el.elements() {
        if *allowance == 0 {
            break;
        }
        *allowance -= 1;
        if matches!(child.tag(), "maligngroup" | "malignmark") || tiers != 0 && alignment_mark(child, tiers - 1, allowance) {
            return true;
        }
    }
    false
}

fn combining(mark: char) -> Option<char> {
    let mark = match mark {
        'ˆ' => '^',
        '˜' => '~',
        other => other,
    };
    ACCENT_MARKS.iter().find_map(|&(accent, shown)| (mark == shown || mark == accent).then_some(accent))
}
