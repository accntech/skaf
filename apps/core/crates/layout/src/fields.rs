//! Pagination-dependent Word field values and note labels.
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
};

use document::{Paragraph, para::InlineObject, props::Rgb, section::NumFormat};

use crate::styleref::{At, StyleIndex};

pub type BookmarkPages = HashMap<String, (u32, NumFormat)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteNum {
    pub label: (u32, NumFormat),
    pub location: NoteLocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteLocation {
    /// The section containing the note's reference.
    pub section: usize,
    /// Position among notes of the same kind.
    pub ordinal: u32,
}

impl NoteNum {
    pub(crate) fn mark(self) -> String {
        let (value, format) = self.label;
        format.format(value)
    }
}

/// Values available while shaping text on a particular page.
#[derive(Clone, Debug, Default)]
pub struct FieldCtx {
    pub page: u32,
    pub page_format: NumFormat,
    pub pages: u32,
    pub section_pages: u32,
    pub section: u32,
    pub title: Arc<str>,
    pub author: Arc<str>,
    pub filename: Arc<str>,
    pub filepath: Arc<str>,
    pub styleref: Option<(Arc<StyleIndex>, At)>,
    pub notes: Arc<HashMap<u32, NoteNum>>,
    pub bookmark_pages: Arc<BookmarkPages>,
    pub bookmarks_key: u64,
    /// Final pagination can report missing bookmark targets.
    pub output: bool,
    pub autofill_fields: bool,
    /// Bookmarks in stories without page positions keep their cached results.
    pub bookmarks: Arc<HashSet<String>>,
    pub bookmark_error: Arc<str>,
    /// Text offsets and page numbers for continuations of a split paragraph.
    pub page_from: Vec<(usize, u32)>,
}

/// Public field values in the order expected by layout clients.
pub type PageKey = (u32, u32, u32, u32, u64, NumFormat);

/// A continuation can change page halfway through a paragraph. Both
/// paragraph and text-box caches must include that boundary information.
#[derive(Copy, Clone, Debug, Hash, Eq, PartialEq)]
pub(crate) struct PageState {
    values: PageKey,
    continuations: u64,
    output: bool,
}

impl FieldCtx {
    pub fn note_mark(&self, id: u32, fallback: NumFormat) -> String {
        self.notes.get(&id).map_or_else(|| fallback.format(1), |note| note.mark())
    }

    pub fn page_at(&self, offset: usize) -> u32 {
        let ends = self.page_from.partition_point(|&(begins, _)| begins <= offset);
        ends.checked_sub(1).map_or(self.page, |i| self.page_from[i].1)
    }

    pub const fn page_key(&self) -> PageKey {
        let Self { page, pages, section_pages, section, bookmarks_key, page_format, .. } = *self;
        (page, pages, section_pages, section, bookmarks_key, page_format)
    }

    pub(crate) fn page_state(&self) -> PageState {
        let continuations = if self.page_from.is_empty() { 0 } else { crate::cache::hash_of(&self.page_from) };
        PageState { values: self.page_key(), continuations, output: self.output }
    }

    /// Hash the evaluated header fields so unrelated edits can reuse layout.
    pub fn styleref_key(&self, paragraph: &Paragraph) -> u64 {
        let Some((styles, at)) = &self.styleref else {
            return 0;
        };
        let mut hasher = DefaultHasher::new();
        for item in &paragraph.objects {
            if let InlineObject::Field { instr, .. } = item
                && keyword(instr).eq_ignore_ascii_case("STYLEREF")
            {
                styles.eval(instr, *at).hash(&mut hasher);
            }
        }
        hasher.finish().max(1)
    }
}

pub fn field_name(instruction: &str) -> String {
    keyword(instruction).to_ascii_uppercase()
}

fn command(instruction: &str) -> (&str, &str) {
    let input = instruction.trim_start();
    let end = input.find(char::is_whitespace).unwrap_or(input.len());
    input.split_at(end)
}

pub(crate) fn keyword(instruction: &str) -> &str {
    command(instruction).0.trim_start_matches('=')
}

pub(crate) fn is_autofill_field(instruction: &str) -> bool {
    let keyword = keyword(instruction);
    ["MERGEFIELD", "ADDRESSBLOCK", "GREETINGLINE"].iter().any(|field| keyword.eq_ignore_ascii_case(field))
}

/// The column argument of a Word merge field, including quoted names.
pub(crate) fn autofill_field_name(instruction: &str) -> Option<String> {
    let (keyword, args) = command(instruction);
    if !keyword.eq_ignore_ascii_case("MERGEFIELD") {
        return None;
    }
    let args = args.trim_start();
    let name = if let Some(quoted) = args.strip_prefix('"') {
        let mut name = String::new();
        let mut chars = quoted.chars();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => name.push(chars.next()?),
                ch => name.push(ch),
            }
        }
        name
    } else {
        let end = args.find(|c: char| c.is_whitespace() || c == '\\').unwrap_or(args.len());
        args[..end].to_owned()
    };
    (!name.is_empty()).then_some(name)
}

/// The leading bookmark argument and any switches that follow it.
fn bookmark(instruction: &str) -> Option<(&str, &str)> {
    let args = command(instruction).1.trim_start();
    let (target, tail) = if let Some(quoted) = args.strip_prefix('"') {
        quoted.split_once('"')?
    } else {
        let end = args.find(|c: char| c.is_whitespace() || c == '\\').unwrap_or(args.len());
        args.split_at(end)
    };
    (!target.is_empty()).then_some((target, tail))
}

#[derive(Clone, Copy)]
enum Switch<'a> {
    Flag(char),
    General(&'a str),
}

/// Skip quoted arguments and escaped backslashes. Return slices of the field
/// code instead of copying individual format words.
fn switches(mut input: &str) -> impl Iterator<Item = Switch<'_>> {
    let mut quoted = false;
    std::iter::from_fn(move || {
        while let Some(start) = input.find(['\\', '"']) {
            let (leader, tail) = input[start..].split_at(1);
            input = tail;
            if leader == "\"" {
                quoted = !quoted;
                continue;
            }
            let ch = input.chars().next()?;
            input = &input[ch.len_utf8()..];
            if quoted || ch == '\\' {
                continue;
            }
            if ch == '*' {
                input = input.trim_start();
                let end = input.find(|c: char| c.is_whitespace() || matches!(c, '\\' | '"')).unwrap_or(input.len());
                let (format, rest) = input.split_at(end);
                input = rest;
                return Some(Switch::General(format));
            }
            if !input.chars().next().is_some_and(char::is_alphanumeric) {
                return Some(Switch::Flag(ch));
            }
        }
        None
    })
}

fn has_flag(instruction: &str, letter: char) -> bool {
    switches(instruction).any(|sw| matches!(sw, Switch::Flag(ch) if ch.eq_ignore_ascii_case(&letter)))
}

pub(crate) fn reference_link(instruction: &str) -> Option<String> {
    let name = command(instruction).0;
    if !(name.eq_ignore_ascii_case("REF") || name.eq_ignore_ascii_case("PAGEREF")) {
        return None;
    }
    let (target, tail) = bookmark(instruction)?;
    has_flag(tail, 'h').then(|| format!("#{target}"))
}

fn number_format(word: &str) -> Option<NumFormat> {
    use NumFormat::*;
    Some(match word {
        "roman" => LowerRoman,
        "ROMAN" | "Roman" => UpperRoman,
        "alphabetic" => LowerLetter,
        "ALPHABETIC" | "Alphabetic" => UpperLetter,
        "CardText" | "cardtext" => CardinalText,
        "OrdText" | "ordtext" => OrdinalText,
        "Ordinal" | "ordinal" => Ordinal,
        "Arabic" | "arabic" => Decimal,
        "ArabicDash" | "arabicdash" | "ARABICDASH" => NumberInDash,
        "DollarText" | "dollartext" | "DOLLARTEXT" => DollarText,
        "Hex" | "hex" | "HEX" => Hex,
        _ if word.eq_ignore_ascii_case("ChineseNum1") => ChineseCountingThousand,
        _ if word.eq_ignore_ascii_case("ChineseNum2") => ChineseLegalSimplified,
        _ if word.eq_ignore_ascii_case("ChineseNum3") => IdeographDigital,
        _ => return Option::None,
    })
}

pub fn format_switch(instruction: &str) -> Option<NumFormat> {
    switches(instruction).find_map(|sw| match sw {
        Switch::General(word) => number_format(word),
        Switch::Flag(_) => None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Upper,
    Lower,
    Words,
    First,
}

fn case_of(word: &str) -> Option<Case> {
    [("Upper", Case::Upper), ("Lower", Case::Lower), ("Caps", Case::Words), ("FirstCap", Case::First)]
        .into_iter()
        .find(|(label, _)| word.eq_ignore_ascii_case(label))
        .map(|(_, action)| action)
}

fn capitalize_words(mut text: String, first_only: bool) -> String {
    if text.is_ascii() {
        let mut start = true;
        for i in 0..text.len() {
            let ch = char::from(text.as_bytes()[i]);
            if start && ch.is_ascii_alphanumeric() {
                text[i..i + 1].make_ascii_uppercase();
                if first_only {
                    break;
                }
                start = false;
            } else if ch.is_whitespace() {
                start = true;
            }
        }
        return text;
    }
    let mut output = String::with_capacity(text.len());
    let mut starts = true;
    for (index, ch) in text.char_indices() {
        if starts && ch.is_alphanumeric() {
            output.extend(ch.to_uppercase());
            if first_only {
                output.push_str(&text[index + ch.len_utf8()..]);
                return output;
            }
            starts = false;
        } else {
            if ch.is_whitespace() {
                starts = true;
            }
            output.push(ch);
        }
    }
    output
}

pub fn apply_case_switch(instruction: &str, mut text: String) -> String {
    let mut previous = None;
    for operation in switches(instruction).filter_map(|sw| match sw {
        Switch::General(word) => case_of(word),
        _ => None,
    }) {
        if Some(operation) == previous {
            continue;
        }
        text = match operation {
            Case::Upper if text.is_ascii() => {
                text.make_ascii_uppercase();
                text
            }
            Case::Lower if text.is_ascii() => {
                text.make_ascii_lowercase();
                text
            }
            Case::Upper => text.to_uppercase(),
            Case::Lower => text.to_lowercase(),
            Case::Words => capitalize_words(text, false),
            Case::First => capitalize_words(text, true),
        };
        previous = Some(operation);
    }
    text
}

const MAX_SPELLED: u32 = 999_999;

pub fn field_number(instruction: &str, format: NumFormat, number: u32) -> String {
    use NumFormat::*;
    let printed = match format {
        CardinalText | OrdinalText | DollarText if number > MAX_SPELLED => number.to_string(),
        Hex => format!("{number:X}"),
        DollarText => dollars(number, 0),
        OrdinalText | CardinalText => format.format(number).to_lowercase(),
        _ => format.format(number),
    };
    apply_case_switch(instruction, printed)
}

fn dollars(whole: u32, fraction: u32) -> String {
    let words = NumFormat::CardinalText.format(whole).to_lowercase();
    format!("{words} and {fraction:02}/100")
}

pub fn dollar_text(value: f64) -> Option<String> {
    let cents = (value * 100.).round();
    if !cents.is_finite() || cents < 0. || cents >= f64::from(MAX_SPELLED + 1) * 100. {
        return None;
    }
    let n = cents as u32;
    Some(dollars(n / 100, n % 100))
}

pub const FIELD_SHADING: Rgb = Rgb(217, 217, 217);
pub const BOOKMARK_NOT_DEFINED: &str = "Error! Bookmark not defined.";

pub fn field_code_text(instruction: &str) -> String {
    let code = instruction.trim();
    format!("{{ {code} }}")
}

pub fn field_text(instruction: &str, stored: &str, ctx: &FieldCtx) -> (String, bool) {
    let FieldCtx { page, .. } = ctx;
    field_text_on(instruction, stored, ctx, *page)
}

fn page_reference(instruction: &str, ctx: &FieldCtx) -> Option<(u32, NumFormat)> {
    let (target, tail) = bookmark(instruction)?;
    if !has_flag(tail, 'p') { ctx.bookmark_pages.get(target).copied() } else { None }
}

fn missing_reference(instruction: &str, ctx: &FieldCtx) -> bool {
    ctx.output
        && bookmark(instruction)
            .is_some_and(|(name, tail)| !has_flag(tail, 'p') && !ctx.bookmarks.contains(name) && !ctx.bookmark_pages.contains_key(name))
}

pub fn field_text_on(instruction: &str, stored: &str, ctx: &FieldCtx, page: u32) -> (String, bool) {
    let name = keyword(instruction);
    let called = |word| name.eq_ignore_ascii_case(word);
    let numeric = if called("PAGE") {
        Some((page, ctx.page_format))
    } else if called("NUMPAGES") {
        Some((ctx.pages, NumFormat::Decimal))
    } else if called("SECTIONPAGES") {
        Some((ctx.section_pages, NumFormat::Decimal))
    } else if called("SECTION") {
        Some((ctx.section, NumFormat::Decimal))
    } else if called("PAGEREF") {
        page_reference(instruction, ctx)
    } else {
        None
    };
    if let Some((number, default)) = numeric {
        return (field_number(instruction, format_switch(instruction).unwrap_or(default), number), true);
    }
    if called("PAGEREF") && missing_reference(instruction, ctx) {
        let error = if ctx.bookmark_error.is_empty() { BOOKMARK_NOT_DEFINED } else { ctx.bookmark_error.as_ref() };
        return (error.to_owned(), true);
    }
    if called("ASK") || called("SET") {
        return (String::new(), false);
    }
    if called("STYLEREF")
        && let Some((styles, at)) = &ctx.styleref
    {
        return (apply_case_switch(instruction, styles.eval(instruction, *at)), true);
    }
    if !stored.is_empty() {
        return (stored.to_owned(), false);
    }
    let value = if called("FILENAME") {
        if has_flag(instruction, 'p') && !ctx.filepath.is_empty() {
            &ctx.filepath
        } else if ctx.filename.is_empty() {
            "Document1"
        } else {
            &ctx.filename
        }
    } else if called("TITLE") {
        &ctx.title
    } else if called("AUTHOR") {
        &ctx.author
    } else {
        ""
    };
    (apply_case_switch(instruction, value.to_owned()), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(ctx: &FieldCtx, cases: &[(&str, &str, &str, bool)]) {
        for &(code, stored, expected, dynamic) in cases {
            let (value, changes_with_page) = field_text(code, stored, ctx);
            assert_eq!((value.as_str(), changes_with_page), (expected, dynamic), "{code}");
        }
    }

    #[test]
    fn page_cache_identity_distinguishes_continuations_and_export() {
        let mut page = FieldCtx::default();
        let original = page.page_state();
        page.page_from.push((10, 2));
        let split = page.page_state();
        assert_ne!(original, split);
        page.page_from[0].0 += 1;
        assert_ne!(split, page.page_state());
        page.page_from.clear();
        assert_eq!(original, page.page_state());
        page.output = true;
        assert_ne!(original, page.page_state());
    }

    #[test]
    fn ref_link_switches() {
        let links = [
            (r"REF mark\w\h", Some("#mark")),
            (r#" REF "mark" \h"#, Some("#mark")),
            ("REF\tmark \\H", Some("#mark")),
            (r#"PAGEREF "Main Heading"\h"#, Some("#Main Heading")),
            ("", None),
            ("REF", None),
            (r"REF \h", None),
            (r#"REF "" \h"#, None),
            (r#"REF "mark \h"#, None),
            (r"REF mark \hidden", None),
            (r"NOTEREF mark \h", None),
            (r#"REF mark \d "\h""#, None),
        ];
        for (code, target) in links {
            assert_eq!(reference_link(code).as_deref(), target, "{code}");
        }
    }

    #[test]
    fn filename_field() {
        let ctx = FieldCtx { filename: "report.docx".into(), filepath: "/docs/report.docx".into(), ..FieldCtx::default() };
        results(
            &ctx,
            &[
                ("FILENAME", "", "report.docx", false),
                (r"FILENAME \p", "", "/docs/report.docx", false),
                (r#"FILENAME "\p""#, "", "report.docx", false),
                (r"FILENAME \* MERGEFORMAT", "", "report.docx", false),
                ("FILENAME", "cached.docx", "cached.docx", false),
            ],
        );
        results(&FieldCtx::default(), &[("FILENAME", "", "Document1", false), (r"FILENAME \p", "", "Document1", false)]);
    }

    #[test]
    fn page_fields() {
        let ctx = FieldCtx { page: 4, pages: 12, page_from: vec![(9, 5), (16, 6)], ..FieldCtx::default() };
        results(
            &ctx,
            &[
                ("PAGE", "", "4", true),
                (r" PAGE \* ROMAN ", "", "IV", true),
                (r"PAGE \*roman", "", "iv", true),
                (r"PAGE \*roman\*MERGEFORMAT", "", "iv", true),
                (r#"PAGE "\* ROMAN"\* Arabic"#, "", "4", true),
                (r"NUMPAGES \* CardText", "", "twelve", true),
                (r"NUMPAGES \* CHINESENUM1", "", "十二", true),
                (r"PAGE \* ChineseNum2", "", "肆", true),
                (r#"DATE \@ "M/d/yyyy""#, "1/2/2026", "1/2/2026", false),
            ],
        );
        assert_eq!([0, 8, 9, 15, 16, usize::MAX].map(|i| ctx.page_at(i)), [4, 4, 5, 5, 6, 6]);
        assert_eq!(field_name("=SUM(ABOVE)"), "SUM(ABOVE)");
        for (code, printed) in [(r" PAGE \* ROMAN ", r"{ PAGE \* ROMAN }"), ("", "{  }")] {
            assert_eq!(field_code_text(code), printed);
        }
    }

    #[test]
    fn capitalization_switches() {
        let ctx = FieldCtx {
            page: 21,
            pages: 790,
            title: Arc::from("weekly report on sales"),
            filename: Arc::from("Weekly Sales Report.doc"),
            ..FieldCtx::default()
        };
        results(
            &ctx,
            &[
                (r"NUMPAGES \* CardText", "", "seven hundred ninety", true),
                (r"NUMPAGES \* CardText \* Caps", "", "Seven Hundred Ninety", true),
                (r"PAGE \* OrdText", "", "twenty-first", true),
                (r"PAGE \* OrdText \* FirstCap", "", "Twenty-first", true),
                (r"PAGE \* CardText \* Upper", "", "TWENTY-ONE", true),
                (r"PAGE \* roman \* upper", "", "XXI", true),
                (r"TITLE \* FirstCap \* MERGEFORMAT", "", "Weekly report on sales", false),
                (r"TITLE \*Caps", "", "Weekly Report On Sales", false),
                (r"TITLE \\*Upper", "", "weekly report on sales", false),
                (r"TITLE \\\*Upper", "", "WEEKLY REPORT ON SALES", false),
                (r"FILENAME \* Lower", "", "weekly sales report.doc", false),
                (r"AUTHOR \* Upper", "", "", false),
                (r#"TITLE "x \* Upper""#, "", "weekly report on sales", false),
                (r"REF mark \* Upper", "stored", "stored", false),
            ],
        );
        for (title, caps, first) in [
            ("\"weekly report\"", "\"Weekly Report\"", "\"Weekly report\""),
            ("(weekly) report", "(Weekly) Report", "(Weekly) report"),
            ("  q3 - final", "  Q3 - Final", "  Q3 - final"),
            ("«été déjà»", "«Été Déjà»", "«Été déjà»"),
        ] {
            assert_eq!(apply_case_switch(r"TITLE \* Caps", title.to_owned()), caps);
            assert_eq!(apply_case_switch(r"TITLE \* FirstCap", title.to_owned()), first);
        }
    }

    #[test]
    fn dollar_text_hex_and_arabic_dash_switches() {
        let ctx = FieldCtx { page: 31, pages: 458, section: 790, ..FieldCtx::default() };
        results(
            &ctx,
            &[
                (r"PAGE \* ArabicDash", "", "- 31 -", true),
                (r"PAGE \*arabicdash \* MERGEFORMAT", "", "- 31 -", true),
                (r"NUMPAGES \* ArabicDash", "", "- 458 -", true),
                (r"NUMPAGES \* ArabicDash \* roman", "", "- 458 -", true),
                (r"NUMPAGES \* Hex", "", "1CA", true),
                (r"NUMPAGES \* hex \* Lower", "", "1ca", true),
                (r"PAGE \* Hex", "", "1F", true),
                (r"SECTION \* DollarText", "", "seven hundred ninety and 00/100", true),
                (r"SECTION \* DollarText \* Upper", "", "SEVEN HUNDRED NINETY AND 00/100", true),
                (r"PAGE \* DollarText \* FirstCap", "", "Thirty-one and 00/100", true),
            ],
        );
        for (n, expected) in [
            (9.20 + 5.35, Some("fourteen and 55/100")),
            (0.999, Some("one and 00/100")),
            (999_999.99, Some("nine hundred ninety-nine thousand nine hundred ninety-nine and 99/100")),
            (999_999.995, None),
            (-1., None),
            (-0.004, Some("zero and 00/100")),
            (f64::NAN, None),
        ] {
            assert_eq!(dollar_text(n).as_deref(), expected);
        }
        for fmt in [NumFormat::CardinalText, NumFormat::OrdinalText, NumFormat::DollarText] {
            assert_eq!(field_number(r"SEQ x \* Upper", fmt, 1_000_140), "1000140");
        }
        assert_eq!(field_number("SEQ x", NumFormat::CardinalText, 999_999), "nine hundred ninety-nine thousand nine hundred ninety-nine");
    }

    #[test]
    fn capitalization_switches_apply_in_order() {
        for (code, value) in [
            (r"TITLE \* Lower \* Caps", "Weekly Report"),
            (r"TITLE \* Lower \* FirstCap", "Weekly report"),
            (r"TITLE \* Caps \* Lower", "weekly report"),
            (r"TITLE \* Lower \* MERGEFORMAT \* Upper", "WEEKLY REPORT"),
        ] {
            assert_eq!(apply_case_switch(code, "WEEKLY REPORT".into()), value);
        }
    }

    #[test]
    fn ask_and_set_show_nothing() {
        results(
            &FieldCtx::default(),
            &[
                (r#" ASK Nominativo "Inserire nome" \d "«NOME»" "#, "«NOME» «COGNOME»", "", false),
                (r#"SET Codice "COD""#, "COD", "", false),
                ("set Codice COD", "COD", "", false),
                ("MERGEFIELD NOME", "«NOME»", "«NOME»", false),
            ],
        );
    }

    #[test]
    fn page_references_show_their_bookmarks_page() {
        let mut ctx = FieldCtx {
            bookmark_pages: Arc::new(HashMap::from([
                ("End_1".into(), (3, NumFormat::Decimal)),
                ("Intro".into(), (4, NumFormat::LowerRoman)),
                ("Chapter One".into(), (7, NumFormat::Decimal)),
            ])),
            bookmarks_key: 1,
            ..FieldCtx::default()
        };
        results(
            &ctx,
            &[
                (r"PAGEREF End_1 \* Arabic \* MERGEFORMAT", "9", "3", true),
                (r" PAGEREF End_1 \h ", "9", "3", true),
                (r"PAGEREF End_1\h", "9", "3", true),
                ("PAGEREF Intro", "9", "iv", true),
                (r"PAGEREF Intro \* Arabic", "9", "4", true),
                (r#"PAGEREF "End_1""#, "9", "3", true),
                (r#"PAGEREF "Chapter One" \h"#, "9", "7", true),
                (r#"PAGEREF "Chapter One"\h"#, "9", "7", true),
                ("PAGEREF Missing", "9", "9", false),
                (r"PAGEREF End_1 \p", "above", "above", false),
                (r"PAGEREF End_1 \P", "above", "above", false),
                (r"PAGEREF End_1 \p\h", "above", "above", false),
                (r"PAGEREF End_1\h\p", "above", "above", false),
                (r"PAGEREF End_1 \* MERGEFORMAT", "9", "3", true),
                (r"PAGEREF \h", "9", "9", false),
                ("PAGEREF", "9", "9", false),
            ],
        );
        results(&FieldCtx::default(), &[("PAGEREF End_1", "9", "9", false)]);
        ctx.output = true;
        results(&ctx, &[("PAGEREF Missing", "9", BOOKMARK_NOT_DEFINED, true)]);
    }
}
