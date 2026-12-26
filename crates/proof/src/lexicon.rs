//! Dictionary lookup keeps stems and affixes separate. Test only rules whose
//! visible edge matches the query, without expanding an entire dictionary.
use std::collections::HashMap;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

fn plain(s: &str) -> String {
    s.nfd()
        .filter(|c| !is_combining_mark(*c))
        .map(|c| match c {
            'ł' => 'l',
            'đ' => 'd',
            'ø' => 'o',
            other => other,
        })
        .collect()
}

type Flag = u32;
const ABSENT: Flag = u32::MAX;
const MAX_RULES: usize = 100_000;
const MAX_ENTRIES: usize = 2_000_000;

#[derive(Default, Clone, Copy)]
enum Format {
    #[default]
    Single,
    Pair,
    Numbers,
}
impl Format {
    fn flags(self, value: &str) -> Vec<Flag> {
        match self {
            Self::Numbers => value.split(',').filter_map(|s| s.parse().ok()).filter(|&n| n != ABSENT).collect(),
            Self::Single => value.chars().map(u32::from).collect(),
            Self::Pair => value.as_bytes().as_chunks::<2>().0.iter().map(|&v| u32::from(u16::from_be_bytes(v))).collect(),
        }
    }
    fn first(self, s: &str) -> Flag {
        self.flags(s).first().copied().unwrap_or(ABSENT)
    }
}

enum Atom {
    Any,
    One(char),
    Set(String, bool),
}
impl Atom {
    fn matches(&self, c: char) -> bool {
        match self {
            Self::Any => true,
            Self::One(x) => c == *x,
            Self::Set(group, neg) => group.contains(c) != *neg,
        }
    }
}
fn condition(pattern: &str) -> Vec<Atom> {
    let mut tests = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        tests.push(match c {
            '.' => Atom::Any,
            '[' => {
                let neg = chars.next_if_eq(&'^').is_some();
                Atom::Set(chars.by_ref().take_while(|&c| c != ']').collect(), neg)
            }
            '\\' => Atom::One(chars.next().unwrap_or(c)),
            _ => Atom::One(c),
        });
    }
    tests
}

struct Rule {
    mark: Flag,
    prefix: bool,
    cross: bool,
    visible: Box<str>,
    restore: Box<str>,
    tests: Vec<Atom>,
    next: Vec<Flag>,
}
impl Rule {
    fn undo(&self, word: &str) -> Option<String> {
        let candidate = if self.prefix {
            let remainder = word.strip_prefix(self.visible.as_ref())?;
            format!("{}{remainder}", self.restore)
        } else {
            let remainder = word.strip_suffix(self.visible.as_ref())?;
            format!("{remainder}{}", self.restore)
        };
        let mut chars = candidate.chars();
        for test in &self.tests {
            let ch = if self.prefix { chars.next() } else { chars.next_back() }?;
            if !test.matches(ch) {
                return None;
            }
        }
        Some(candidate)
    }
}

type Rules = HashMap<Option<char>, Vec<Rule>>;
#[derive(Default)]
pub(crate) struct Lexicon {
    stems: HashMap<Box<str>, Box<[Flag]>>,
    accents: Vec<(Box<str>, Box<str>)>,
    prefix: Rules,
    suffix: Rules,
    options: HashMap<String, Flag>,
    pub replacements: Vec<(String, String)>,
    pub alphabet: Vec<char>,
    conversions: Vec<(String, String)>,
    output: Vec<(String, String)>,
    ignored: String,
    compound_min: usize,
    compound_patterns: Vec<Vec<(Flag, char)>>,
}

fn part(s: &str) -> &str {
    if s == "0" { "" } else { s }
}
impl Lexicon {
    pub fn size(&self) -> usize {
        self.stems.capacity() * 40
            + self.accents.capacity() * 32
            + self.accents.iter().map(|(a, b)| a.len() + b.len()).sum::<usize>()
            + self.conversions.iter().chain(&self.output).chain(&self.replacements).map(|(a, b)| 48 + a.capacity() + b.capacity()).sum::<usize>()
            + self.stems.iter().map(|(word, flags)| word.len() + flags.len() * 4).sum::<usize>()
            + self
                .prefix
                .values()
                .chain(self.suffix.values())
                .flatten()
                .map(|rule| 128 + rule.visible.len() + rule.restore.len() + rule.tests.len() * 32 + rule.next.len() * 4)
                .sum::<usize>()
    }
    pub fn parse(aff: &str, dic: &str) -> Result<Self, String> {
        if aff.len() > 16 << 20 || dic.len() > 128 << 20 {
            return Err("Dictionary file is too large".into());
        }
        let mut db = Self { compound_min: 3, ..Self::default() };
        let mut mode = Format::Single;
        let mut shared = Vec::new();
        let mut cross = HashMap::new();
        let mut rules = 0;
        let mut conditions = 0usize;
        for raw in aff.trim_start_matches('\u{feff}').lines() {
            if raw.len() > 65_536 {
                return Err("Affix line is too long".into());
            }
            let mut parts = raw.split_whitespace();
            let (Some(op), Some(arg)) = (parts.next(), parts.next()) else { continue };
            let second = parts.next();
            if shared.len() > MAX_ENTRIES || cross.len() > MAX_RULES {
                return Err("Too many affix tables".into());
            }
            match op {
                "FLAG" => {
                    mode = match arg {
                        "num" => Format::Numbers,
                        "long" => Format::Pair,
                        _ => Format::Single,
                    }
                }
                "AF" if !shared.is_empty() || arg.parse::<usize>().is_err() => shared.push(mode.flags(arg)),
                "AF" => shared.push(Vec::new()),
                "TRY" => db.alphabet = arg.chars().take(256).collect(),
                "IGNORE" => db.ignored = arg.chars().take(256).collect(),
                "COMPOUNDMIN" => db.compound_min = arg.parse::<usize>().unwrap_or(3).clamp(1, 64),
                "COMPOUNDRULE" if !arg.chars().all(|c| c.is_ascii_digit()) => {
                    if db.compound_patterns.len() < 1024 {
                        let mut pattern: Vec<(Flag, char)> = Vec::new();
                        let mut chars = arg.chars();
                        while let Some(ch) = chars.next() {
                            match ch {
                                '?' | '*' => {
                                    if let Some(last) = pattern.last_mut() {
                                        last.1 = ch;
                                    }
                                }
                                '(' => {
                                    let id: String = chars.by_ref().take_while(|&c| c != ')').collect();
                                    pattern.push((mode.first(&id), ' '));
                                }
                                _ => pattern.push((ch as u32, ' ')),
                            }
                        }
                        if !pattern.is_empty() && pattern.len() <= 32 {
                            db.compound_patterns.push(pattern);
                        }
                    }
                }
                "FORBIDDENWORD" | "KEEPCASE" | "NEEDAFFIX" | "PSEUDOROOT" | "ONLYINCOMPOUND" | "COMPOUNDFLAG" | "COMPOUNDBEGIN"
                | "COMPOUNDMIDDLE" | "COMPOUNDEND" | "NOSUGGEST" | "CIRCUMFIX" => {
                    db.options.insert(op.into(), mode.first(arg));
                }
                "ICONV" | "OCONV" | "REP" => {
                    if let Some(to) = second {
                        let table = match op {
                            "REP" => &mut db.replacements,
                            "ICONV" => &mut db.conversions,
                            _ => &mut db.output,
                        };
                        if table.len() < 8192 && arg.len() <= 128 && to.len() <= 128 {
                            table.push((arg.replace('_', " "), part(to).replace('_', " ")));
                        }
                    }
                }
                "PFX" | "SFX" => {
                    let at_start = op == "PFX";
                    let flag = mode.first(arg);
                    let (Some(strip), Some(add)) = (second, parts.next()) else { continue };
                    let Some(test) = parts.next().filter(|v| !v.starts_with('#')) else {
                        cross.insert((at_start, flag), strip == "Y");
                        continue;
                    };
                    rules += 1;
                    if rules > MAX_RULES || strip.len() > 256 || add.len() > 1024 || test.len() > 2048 {
                        return Err("Affix rule limit exceeded".into());
                    }
                    let (visible, next) = add.split_once('/').unwrap_or((add, ""));
                    let visible = part(visible);
                    conditions += test.len();
                    if conditions > 2 << 20 {
                        return Err("Affix conditions exceed the memory limit".into());
                    }
                    let mut tests = condition(test);
                    if !at_start {
                        tests.reverse();
                    }
                    let rule = Rule {
                        mark: flag,
                        prefix: at_start,
                        cross: cross.get(&(at_start, flag)).copied().unwrap_or_default(),
                        visible: visible.into(),
                        restore: part(strip).into(),
                        tests,
                        next: mode.flags(next),
                    };
                    let (target, key) =
                        if at_start { (&mut db.prefix, visible.chars().next()) } else { (&mut db.suffix, visible.chars().next_back()) };
                    target.entry(key).or_default().push(rule);
                }
                _ => {}
            }
        }
        let mut flags_total = 0usize;
        let mut merge_work = 0usize;
        let mut seen_header = false;
        for raw in dic.trim_start_matches('\u{feff}').lines() {
            if raw.len() > 65536 {
                return Err("Dictionary line is too long".into());
            }
            let Some(item) = raw.split_whitespace().next() else { continue };
            if !seen_header {
                seen_header = true;
                if item.parse::<usize>().is_ok() {
                    continue;
                }
            }
            if item.starts_with('#') {
                continue;
            }
            let pos = item.match_indices('/').find(|(i, _)| *i > 0 && !item[..*i].ends_with('\\')).map(|(i, _)| i);
            let (stem, flags) = pos.map_or((item, ""), |i| (&item[..i], &item[i + 1..]));
            if stem.len() > 512 {
                continue;
            }
            let key: String = stem.replace("\\/", "/").nfc().collect();
            let mut group = if let Some(list) = flags.parse::<usize>().ok().and_then(|id| shared.get(id)) {
                if list.len() > 4096 || flags_total.saturating_add(list.len()) > 16_000_000 {
                    return Err("Too many dictionary flags".into());
                }
                list.clone()
            } else {
                mode.flags(flags)
            };
            flags_total = flags_total.saturating_add(group.len());
            if group.len() > 4096 || flags_total > 16_000_000 || db.stems.len() >= MAX_ENTRIES {
                return Err("Dictionary entry limit exceeded".into());
            }
            if let Some(previous) = db.stems.remove(key.as_str()) {
                merge_work += previous.len();
                if merge_work > 16_000_000 {
                    return Err("Too many repeated dictionary flags".into());
                }
                group.extend_from_slice(&previous);
                group.sort_unstable();
                group.dedup();
                if group.len() > 4096 {
                    return Err("Too many alternate forms".into());
                }
            }
            db.stems.insert(key.into_boxed_str(), group.into_boxed_slice());
        }
        if db.stems.is_empty() {
            return Err("The dictionary has no words".into());
        }
        // The index contains only accented entries. Keep suggestions deterministic
        // even when several spellings share the same unaccented key.
        let mut index_bytes = 0usize;
        for stem in db.stems.keys().filter(|s| !s.is_ascii() && s.len() <= 192) {
            let key = plain(stem);
            if key != stem.as_ref() {
                index_bytes += 32 + key.len() + stem.len();
                if index_bytes > 48 << 20 {
                    return Err("Accent index limit exceeded".into());
                }
                db.accents.push((key.into_boxed_str(), stem.clone()));
            }
        }
        db.accents.sort_unstable();
        for table in [&mut db.conversions, &mut db.output] {
            // Search longest first. Reversing before the stable sort gives the last
            // declaration precedence when multiple rules have the same key.
            table.reverse();
            table.sort_by_key(|(key, _)| (key.as_bytes()[0], std::cmp::Reverse(key.len())));
        }
        Ok(db)
    }
    fn marked(&self, flags: &[Flag], name: &str) -> bool {
        self.options.get(name).is_some_and(|f| flags.contains(f))
    }
    fn usable(&self, flags: &[Flag], exact: bool, derived: bool, component: bool) -> bool {
        !self.marked(flags, "FORBIDDENWORD")
            && (exact || !self.marked(flags, "KEEPCASE"))
            && (derived || !(self.marked(flags, "NEEDAFFIX") || self.marked(flags, "PSEUDOROOT")))
            && (component || !self.marked(flags, "ONLYINCOMPOUND"))
    }
    fn candidates<'a>(&'a self, s: &str) -> impl Iterator<Item = &'a Rule> {
        let p = s.chars().next();
        let q = s.chars().next_back();
        [self.prefix.get(&p), self.suffix.get(&q), self.prefix.get(&None), self.suffix.get(&None)].into_iter().flatten().flatten()
    }
    fn analysis<'a>(&'a self, word: &str, exact: bool, component: bool, fuel: &mut usize) -> Option<&'a [Flag]> {
        if let Some(flags) = self.stems.get(word) {
            if self.marked(flags, "FORBIDDENWORD") {
                return None;
            }
            if self.usable(flags, exact, false, component) {
                return Some(flags);
            }
        }
        for outer in self.candidates(word) {
            *fuel = fuel.checked_sub(1)?;
            let Some(mid) = outer.undo(word) else { continue };
            if let Some(flags) = self.stems.get(mid.as_str())
                && flags.contains(&outer.mark)
                && self.usable(flags, exact, true, component)
                && !self.marked(&outer.next, "CIRCUMFIX")
            {
                return Some(flags);
            }
            for inner in self.candidates(&mid) {
                *fuel = fuel.checked_sub(1)?;
                let combined = inner.cross && outer.cross && inner.prefix != outer.prefix;
                let chained = inner.next.contains(&outer.mark);
                if !(combined || chained) || self.marked(&inner.next, "CIRCUMFIX") != self.marked(&outer.next, "CIRCUMFIX") {
                    continue;
                }
                if let Some(root) = inner.undo(&mid)
                    && let Some(flags) = self.stems.get(root.as_str())
                    && flags.contains(&inner.mark)
                    && (chained || flags.contains(&outer.mark))
                    && self.usable(flags, exact, true, component)
                {
                    return Some(flags);
                }
            }
        }
        None
    }
    fn compounds(&self, text: &str, fuel: &mut usize) -> bool {
        if !self.options.contains_key("COMPOUNDBEGIN") && !self.options.contains_key("COMPOUNDFLAG") && self.compound_patterns.is_empty() {
            return false;
        }
        let mut stops: Vec<_> = text.char_indices().map(|(i, _)| i).collect();
        stops.push(text.len());
        let mut reachable = vec![false; stops.len()];
        reachable[0] = true;
        for j in 1..stops.len() {
            for i in 0..=j.saturating_sub(self.compound_min) {
                if j - i < self.compound_min || !reachable[i] || i == 0 && j + 1 == stops.len() {
                    continue;
                }
                if *fuel == 0 {
                    return false;
                }
                *fuel -= 1;
                let Some(flags) = self.analysis(&text[stops[i]..stops[j]], true, true, fuel) else { continue };
                let position = if i == 0 {
                    "COMPOUNDBEGIN"
                } else if j + 1 == stops.len() {
                    "COMPOUNDEND"
                } else {
                    "COMPOUNDMIDDLE"
                };
                if self.marked(flags, "COMPOUNDFLAG") || self.marked(flags, position) {
                    reachable[j] = true;
                    break;
                }
            }
        }
        if reachable.last() == Some(&true) {
            return true;
        }
        // Compound patterns are regular expressions over flags. Each state
        // records a reachable text boundary and the next flag to consume.
        for rule in &self.compound_patterns {
            let mut states = vec![0u64; stops.len()];
            states[0] = 1;
            for i in 0..stops.len() {
                if states[i] == 0 {
                    continue;
                }
                for (k, &(flag, repeat)) in rule.iter().enumerate() {
                    if states[i] & (1 << k) == 0 {
                        continue;
                    }
                    if repeat != ' ' {
                        states[i] |= 1 << (k + 1);
                    }
                    for j in i + self.compound_min..stops.len() {
                        if *fuel == 0 {
                            return false;
                        }
                        *fuel -= 1;
                        if self.stems.get(&text[stops[i]..stops[j]]).is_some_and(|f| f.contains(&flag) && !self.marked(f, "FORBIDDENWORD")) {
                            states[j] |= 1 << (k + 1);
                            if repeat == '*' {
                                states[j] |= 1 << k;
                            }
                        }
                    }
                }
            }
            if states.last().is_some_and(|v| v & (1 << rule.len()) != 0) {
                return true;
            }
        }
        false
    }
    pub fn check(&self, word: &str) -> bool {
        self.check_budgeted(word, &mut 32_768)
    }

    fn check_budgeted(&self, word: &str, fuel: &mut usize) -> bool {
        if *fuel == 0 {
            return self.stems.get(word).is_some_and(|flags| self.usable(flags, true, false, false));
        }
        let mut normalized = convert(word, &self.conversions);
        if !self.ignored.is_empty() {
            normalized.retain(|ch| !self.ignored.contains(ch));
        }
        if normalized.is_empty() || normalized.len() > 512 {
            return false;
        }
        let mut form = normalized.as_str();
        if self.stems.get(form).is_some_and(|flags| self.marked(flags, "FORBIDDENWORD")) {
            return false;
        }
        if self.analysis(form, true, false, fuel).is_some() {
            return true;
        }
        let lower;
        if form.chars().next().is_some_and(char::is_uppercase) {
            lower = normalized.to_lowercase();
            form = &lower;
            if self.analysis(form, false, false, fuel).is_some() {
                return true;
            }
        }
        self.compounds(&normalized, fuel)
    }
    pub fn can_suggest(&self, word: &str, fuel: &mut usize) -> bool {
        !self.stems.get(word).is_some_and(|f| self.marked(f, "NOSUGGEST")) && self.check_budgeted(word, fuel)
    }
    pub fn display(&self, word: &str) -> String {
        convert(word, &self.output)
    }
    pub fn accent_matches<'a>(&'a self, input: &'a str) -> impl Iterator<Item = &'a str> {
        let key = plain(input);
        let first = self.accents.partition_point(|(k, _)| k.as_ref() < key.as_str());
        let bare = self.stems.get_key_value(key.as_str()).map(|(k, _)| k.as_ref());
        bare.into_iter()
            .chain(self.accents[first..].iter().take_while(move |(k, _)| k.as_ref() == key).map(|(_, value)| value.as_ref()))
            .take(64)
            .filter(move |&stem| {
                stem != input && self.stems.get(stem).is_some_and(|flags| !self.marked(flags, "NOSUGGEST") && self.usable(flags, true, false, false))
            })
    }
}
fn convert(input: &str, map: &[(String, String)]) -> String {
    if map.is_empty() {
        return input.to_owned();
    }
    const LIMIT: usize = 2048;
    let mut result = String::with_capacity(input.len().min(LIMIT));
    let mut remaining = input;
    // Complete the last replacement even when it takes the output past the limit.
    while result.len() <= LIMIT && !remaining.is_empty() {
        let lead = remaining.as_bytes()[0];
        let first = map.partition_point(|(prefix, _)| prefix.as_bytes()[0] < lead);
        let rule = map[first..]
            .iter()
            .take_while(|(prefix, _)| prefix.as_bytes()[0] == lead)
            .find_map(|(prefix, replacement)| remaining.strip_prefix(prefix).map(|rest| (rest, replacement)));
        if let Some((rest, replacement)) = rule {
            result.push_str(replacement);
            remaining = rest;
        } else if let Some(scalar) = remaining.chars().next() {
            result.push(scalar);
            remaining = &remaining[scalar.len_utf8()..];
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_rules_match_whole_scalars_and_prefer_longest_then_last() {
        let db = Lexicon::parse("OCONV ab old\nOCONV a 1\nOCONV ab new\nOCONV é z\nOCONV x 0", "1\na").unwrap();
        assert_eq!(db.display("abaxé🎨"), "new1z🎨");
        assert_eq!(db.display(&"中".repeat(900)), "中".repeat(683));
    }

    #[test]
    fn accents_are_ranked_stably_and_respect_exceptions() {
        let db = Lexicon::parse("NOSUGGEST X", "5\ncafé\ncafe\ncâfé/X\npočítač\ncafè").unwrap();
        assert_eq!(db.accent_matches("cafe").collect::<Vec<_>>(), ["cafè", "café"]);
        assert_eq!(db.accent_matches("pocitac").next(), Some("počítač"));
        assert_eq!(db.accent_matches("café").next(), Some("cafe"));
    }

    #[test]
    fn cross_product_conditions_and_flags() {
        let lex =
            Lexicon::parse("PFX R Y 1\nPFX R 0 re .\nSFX D Y 1\nSFX D e ed e\nFORBIDDENWORD F\nKEEPCASE K", "4\nuse/RD\nwalk/D\nMiXeD/K\nban/F")
                .unwrap();
        for word in ["use", "reuse", "used", "reused", "MiXeD"] {
            assert!(lex.check(word), "{word}");
        }
        for word in ["walked", "ban", "mixed", "reban"] {
            assert!(!lex.check(word), "{word}");
        }
    }
    #[test]
    fn compounds_and_aliases() {
        let db = Lexicon::parse("FLAG num\nAF 1\nAF 13,15\nCOMPOUNDFLAG 15\nONLYINCOMPOUND 13", "2\nblue/1\nbird/1").unwrap();
        assert!(db.check("bluebird"));
        assert!(!db.check("bird"));
        assert!(!db.check("bluebluez"));
    }
}
