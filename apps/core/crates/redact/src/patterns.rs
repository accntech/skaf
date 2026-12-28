//! Search & Redact patterns (Acrobat's Find Text ▸ Patterns): phone numbers, email addresses,
//! credit card numbers, US Social Security numbers, dates and IBANs. Each matcher works on a page's
//! text as characters and returns character ranges; callers map them to glyphs and areas.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pattern {
    Phone,
    Email,
    CreditCard,
    Ssn,
    Date,
    Iban,
}

pub const PATTERNS: [Pattern; 6] = [Pattern::Phone, Pattern::Email, Pattern::CreditCard, Pattern::Ssn, Pattern::Date, Pattern::Iban];

impl Pattern {
    pub fn label(self) -> &'static str {
        match self {
            Pattern::Phone => "Phone Numbers",
            Pattern::Email => "Email Addresses",
            Pattern::CreditCard => "Credit Cards",
            Pattern::Ssn => "Social Security Numbers",
            Pattern::Date => "Dates",
            Pattern::Iban => "IBAN Numbers",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Pattern::Phone => "phone",
            Pattern::Email => "email",
            Pattern::CreditCard => "credit-card",
            Pattern::Ssn => "ssn",
            Pattern::Date => "date",
            Pattern::Iban => "iban",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        PATTERNS.into_iter().find(|p| p.id() == id)
    }
}

fn digit(c: Option<&char>) -> bool {
    c.is_some_and(char::is_ascii_digit)
}

fn word(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric())
}

/// Digits and the separators allowed between them, from `start`: (end, digit count).
fn digit_run(s: &[char], start: usize, seps: &[char], max_len: usize) -> (usize, usize) {
    let mut count = 0;
    let mut end = start;
    for (offset, &character) in s[start..].iter().take(max_len).enumerate() {
        let index = start + offset;
        if character.is_ascii_digit() {
            count += 1;
            end = index + 1;
            continue;
        }
        if !seps.contains(&character) {
            break;
        }
        let next = s.get(index + 1);
        match character {
            '(' | ')' => {}
            '/' if digit(next) && digit(index.checked_sub(1).and_then(|previous| s.get(previous))) => {}
            '/' => break,
            _ if digit(next) || next == Some(&'(') => {}
            _ => break,
        }
    }
    (end, count)
}

/// Whether the first non-separator on either side of a digit group is another digit.
fn run_continues(s: &[char], k: usize, step: isize, seps: &[char]) -> bool {
    let is_value = |character: &&char| !seps.contains(character);
    let next = if step < 0 { s[..k].iter().rev().find(is_value) } else { s[k + 1..].iter().find(is_value) };
    digit(next)
}

/// Words that label the number after them as a phone number, lowercased ("Tel.", "cell.", "Fax:").
const PHONE_LABELS: [&str; 24] = [
    "tel",
    "tél",
    "tele",
    "telefon",
    "telefono",
    "teléfono",
    "telephone",
    "téléphone",
    "phone",
    "ph",
    "cell",
    "cel",
    "cellulare",
    "cellphone",
    "mobile",
    "mob",
    "mobil",
    "móvil",
    "movil",
    "handy",
    "fax",
    "tlf",
    "telf",
    "gsm",
];

/// Whether the text before `i` is a phone label, with one to four spaces, colons or dots between.
fn labelled(s: &[char], i: usize) -> bool {
    let Some(prefix) = s.get(..i) else { return false };
    let spaces = prefix.iter().rev().take(4).take_while(|&&c| matches!(c, ' ' | ':' | '.' | '\u{a0}')).count();
    if spaces == 0 {
        return false;
    }
    let letters = &prefix[..prefix.len() - spaces];
    let length = letters.iter().rev().take(12).take_while(|&&c| c.is_alphabetic()).count();
    let start = letters.len() - length;
    if start != 0 && letters[start - 1].is_alphanumeric() {
        return false;
    }
    // The longest label is at most 12 alphabetic characters. Lowercase into a small
    // stack buffer rather than allocating a string for every number in the page.
    let mut encoded = [0; 48];
    let mut written = 0;
    for character in letters[start..].iter().flat_map(|character| character.to_lowercase()) {
        let end = written + character.len_utf8();
        let Some(bytes) = encoded.get_mut(written..end) else { return false };
        character.encode_utf8(bytes);
        written = end;
    }
    PHONE_LABELS.iter().any(|label| label.as_bytes() == &encoded[..written])
}

fn phone(s: &[char], i: usize) -> Option<usize> {
    const SEPS: [char; 5] = [' ', '-', '.', '(', ')'];
    const RUN_SEPS: [char; 6] = [' ', '-', '.', '(', ')', '/'];
    let international = s[i] == '+';
    let first = match s[i] {
        '+' if digit(s.get(i + 1)) => i + 1,
        '(' if digit(s.get(i + 1)) => i,
        value if value.is_ascii_digit() => i,
        _ => return None,
    };
    let previous = i.checked_sub(1).and_then(|p| s.get(p));
    if word(previous) || previous == Some(&'+') || run_continues(s, i, -1, &SEPS) {
        return None;
    }
    let (end, count) = digit_run(s, first, &RUN_SEPS, 28);
    let run = s.get(first..end)?;
    let has_groups = run.len() != count;
    if digit(s.get(end)) || run_continues(s, end.checked_sub(1)?, 1, &SEPS) || (!has_groups && !labelled(s, i)) {
        return None;
    }
    let slash = run.contains(&'/');
    if slash && !phone_area_code(s, i, run, international, count) {
        return None;
    }
    let accepted = if international {
        (8..=15).contains(&count)
    } else {
        (!slash && (10..=11).contains(&count)) || {
            let mut national = run.iter().skip_while(|c| !c.is_ascii_digit());
            national.next() == Some(&'0') && digit(national.next()) && (7..=15).contains(&count) && date(s, i).is_none()
        }
    };
    accepted.then_some(end - i)
}

/// A slash separates a national area code starting with zero. For international notation it
/// follows the Italian country code and the number must be labeled.
fn phone_area_code(s: &[char], at: usize, run: &[char], international: bool, count: usize) -> bool {
    let mut national = run;
    if international {
        if !labelled(s, at) || !(8..=13).contains(&count) {
            return false;
        }
        let Some(after_country) = run.strip_prefix(&['3', '9']) else { return false };
        national = after_country.strip_prefix(&[' ']).unwrap_or(after_country);
    }
    let Some(separator) = national.iter().position(|&value| value == '/') else { return false };
    let (area, rest) = national.split_at(separator);
    area.len() >= 2 && area.first() == Some(&'0') && area.iter().all(char::is_ascii_digit) && !rest[1..].contains(&'/')
}

/// Scripts written without spaces between words (Chinese, Japanese, Korean, Thai, …): text in
/// them often runs straight into an address, so their letters never count as part of one.
fn spaceless(c: char) -> bool {
    matches!(
        u32::from(c),
        0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1100..=0x11FF | 0x1780..=0x17FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF
    )
}

/// A letter or digit of an address: ASCII, or of any script written with spaces, so
/// internationalized addresses (RFC 6531, IDN) such as "ayşe@örnek.com.tr" match.
fn address_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c.is_alphanumeric() && !spaceless(c)
}

fn email(s: &[char], i: usize) -> Option<usize> {
    let local = |character: char| address_char(character) || "._%+-".contains(character);
    let before = |distance| i.checked_sub(distance).and_then(|index| s.get(index)).copied();
    if !local(s[i]) || before(1).is_some_and(local) || (before(1) == Some('\'') && before(2).is_some_and(|c| c == '\'' || local(c))) {
        return None;
    }
    let mut mailbox = false;
    let mut address = i;
    while let Some(character) = s.get(address).copied().filter(|&c| c == '\'' || local(c)) {
        mailbox |= address_char(character);
        address += 1;
    }
    if !mailbox || s.get(address) != Some(&'@') {
        return None;
    }
    let mut domain = address + 1;
    let mut tld = None;
    while let Some(&character) = s.get(domain) {
        match character {
            '.' if s.get(domain + 1).is_some_and(|&c| address_char(c)) => tld = Some(domain + 1),
            c if address_char(c) || c == '-' => {}
            _ => break,
        }
        domain += 1;
    }
    let suffix = &s[tld?..domain];
    (suffix.len() >= 2 && suffix.iter().all(|c| c.is_alphabetic())).then_some(domain - i)
}

fn credit_card(s: &[char], i: usize) -> Option<usize> {
    const SEPARATORS: &[char] = &[' ', '-'];
    const DOUBLED: [u32; 10] = [0, 2, 4, 6, 8, 1, 3, 5, 7, 9];
    if !s[i].is_ascii_digit() || digit(i.checked_sub(1).and_then(|p| s.get(p))) {
        return None;
    }
    let (end, total) = digit_run(s, i, SEPARATORS, 29);
    if end == i || run_continues(s, end - 1, 1, SEPARATORS) {
        return None;
    }
    let mut sums = [0; 2];
    let mut count = 0;
    let mut longest = None;
    for (offset, character) in s[i..end].iter().enumerate() {
        let Some(digit) = character.to_digit(10) else { continue };
        sums[count & 1] += digit;
        sums[1 - (count & 1)] += DOUBLED[digit as usize];
        count += 1;
        if (13..=19).contains(&count) && total - count <= 4 && sums[1 - (count & 1)] % 10 == 0 {
            let boundary = i + offset + 1;
            if (boundary == end && !s.get(end).is_some_and(char::is_ascii_digit))
                || (boundary < end && s.get(boundary).is_some_and(|c| SEPARATORS.contains(c)))
            {
                longest = Some(offset + 1);
            }
        }
    }
    longest
}

fn ssn(s: &[char], i: usize) -> Option<usize> {
    if digit(i.checked_sub(1).and_then(|p| s.get(p))) || digit(s.get(i + 11)) {
        return None;
    }
    let [a, b, c, sep1, d, e, sep2, f, g, h, j] = s.get(i..i + 11)? else { return None };
    if !matches!(sep1, '-' | ' ') || !matches!(sep2, '-' | ' ') || ![a, b, c, d, e, f, g, h, j].into_iter().all(char::is_ascii_digit) {
        return None;
    }
    (!matches!([*a, *b, *c], ['0', '0', '0'] | ['6', '6', '6'] | ['9', ..])).then_some(11)
}

/// Month names the date pattern knows: English, then the languages whose dates are written
/// "5 Ekim 2024" / "5. Oktober 2024" (day, month name, year).
const MONTHS: [[&str; 12]; 5] = [
    ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"],
    ["ocak", "şubat", "mart", "nisan", "mayıs", "haziran", "temmuz", "ağustos", "eylül", "ekim", "kasım", "aralık"],
    ["januar", "februar", "märz", "april", "mai", "juni", "juli", "august", "september", "oktober", "november", "dezember"],
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"],
    ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"],
];

/// Abbreviations that may end in a full stop: English and Turkish ("Oca.", "Şub", "Ağu").
const MONTH_ABBREVIATIONS: [[&str; 12]; 2] = [
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"],
    ["oca", "şub", "mar", "nis", "may", "haz", "tem", "ağu", "eyl", "eki", "kas", "ara"],
];

/// One lowercase character for `c`, with Turkish dotted and dotless i the same as i, so
/// "MAYIS", "Mayıs" and "EKİM" match and every character stays one character.
fn fold(c: char) -> char {
    match c {
        'I' | '\u{130}' | '\u{131}' => 'i',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

/// A month name or its abbreviation at a word boundary.
fn month(s: &[char], i: usize) -> Option<usize> {
    if word(i.checked_sub(1).and_then(|p| s.get(p))) {
        return None;
    }
    let word = s.get(i..)?;
    let end = word.iter().take_while(|character| character.is_alphabetic()).count();
    if end == 0 {
        return None;
    }
    let equals = |name: &&str| word[..end].iter().copied().map(fold).eq(name.chars().map(fold));
    if MONTHS.iter().flatten().any(equals) {
        return Some(end);
    }
    MONTH_ABBREVIATIONS.iter().flatten().any(equals).then(|| end + usize::from(word.get(end) == Some(&'.')))
}

fn number(s: &[char], i: usize, min: usize, max: usize) -> Option<usize> {
    let n = s[i.min(s.len())..].iter().take(max + 1).take_while(|c| c.is_ascii_digit()).count();
    (n >= min && n <= max).then_some(n)
}

fn date(s: &[char], i: usize) -> Option<usize> {
    if word(i.checked_sub(1).and_then(|previous| s.get(previous))) {
        return None;
    }
    let mut cursor = DateCursor { source: s, position: i };
    if digit(s.get(i)) {
        let first = cursor.number(1, 4)?;
        if let Some(end) = cursor.numerical(first) {
            return Some(end - i);
        }
        if first > 2 {
            return None;
        }
        cursor.take('.');
        if cursor.skip_spaces() == 0 {
            return None;
        }
        cursor.month()?;
    } else {
        cursor.month()?;
        cursor.skip_spaces();
        cursor.number(1, 2)?;
        cursor.take(',');
    }
    cursor.skip_spaces();
    cursor.number(4, 4)?;
    Some(cursor.position - i)
}

#[derive(Clone, Copy)]
struct DateCursor<'a> {
    source: &'a [char],
    position: usize,
}

impl DateCursor<'_> {
    fn number(&mut self, min: usize, max: usize) -> Option<usize> {
        let count = number(self.source, self.position, min, max)?;
        self.position += count;
        Some(count)
    }

    fn month(&mut self) -> Option<()> {
        self.position += month(self.source, self.position)?;
        Some(())
    }

    fn take(&mut self, wanted: char) -> bool {
        let matches = self.source.get(self.position) == Some(&wanted);
        self.position += usize::from(matches);
        matches
    }

    fn skip_spaces(&mut self) -> usize {
        let blank = self.source[self.position..].iter().take_while(|&&character| character == ' ').count();
        self.position += blank;
        blank
    }

    fn numerical(mut self, first: usize) -> Option<usize> {
        if first != 4 && first > 2 {
            return None;
        }
        let separator = *self.source.get(self.position)?;
        if !matches!(separator, '-' | '.' | '/') {
            return None;
        }
        self.position += 1;
        self.number(1, 2)?;
        if !self.take(separator) {
            return None;
        }
        if first == 4 {
            self.number(1, 2)?;
        } else {
            self.number(2, 4)?;
        }
        Some(self.position)
    }
}

/// An IBAN (ISO 13616): a two-letter country code, two check digits and the rest
/// of the country's exact length in letters and digits, either compact or in the
/// printed groups of four. A space is accepted only after a full group, so an
/// ordinary word after a code ("BA37 leaves at noon") ends the run. Valid iff the
/// number is one modulo 97 after moving the first four characters to the end. The
/// country code must be in the registry, and an alphanumeric character glued to
/// the end rejects the match.
fn iban(s: &[char], i: usize) -> Option<usize> {
    let [a, b, first, second] = *s.get(i..i + 4)? else { return None };
    if !a.is_ascii_alphabetic() || !b.is_ascii_alphabetic() || !first.is_ascii_digit() || !second.is_ascii_digit() {
        return None;
    }
    if word(i.checked_sub(1).and_then(|previous| s.get(previous))) {
        return None;
    }
    let country = [a.to_ascii_uppercase() as u8, b.to_ascii_uppercase() as u8];
    let length = iban_length(country)?;
    let mut actual = 4;
    let mut cursor = i + 4;
    let mut separated = false;
    let mut remainder = 0;
    while actual < length {
        match *s.get(cursor)? {
            ' ' if actual % 4 == 0 && !separated => separated = true,
            value if value.is_ascii_alphanumeric() => {
                remainder = iban_digit(remainder, value);
                actual += 1;
                separated = false;
            }
            _ => return None,
        }
        cursor += 1;
    }
    if word(s.get(cursor)) {
        return None;
    }
    ([a, b, first, second].into_iter().fold(remainder, iban_digit) == 1).then_some(cursor - i)
}

fn iban_digit(remainder: u32, symbol: char) -> u32 {
    match symbol {
        '0'..='9' => (remainder * 10 + (symbol as u32 - '0' as u32)) % 97,
        _ => (remainder * 100 + (10 + symbol.to_ascii_uppercase() as u32 - 'A' as u32)) % 97,
    }
}

/// The exact length of an IBAN for each country code of the SWIFT IBAN registry
/// (release 99, December 2024), counting letters and digits only. A country code
/// that is not listed has no IBANs, so nothing starting with it is matched.
const IBAN_LENGTHS: [(&str, usize); 89] = [
    ("AD", 24),
    ("AE", 23),
    ("AL", 28),
    ("AT", 20),
    ("AZ", 28),
    ("BA", 20),
    ("BE", 16),
    ("BG", 22),
    ("BH", 22),
    ("BI", 27),
    ("BR", 29),
    ("BY", 28),
    ("CH", 21),
    ("CR", 22),
    ("CY", 28),
    ("CZ", 24),
    ("DE", 22),
    ("DJ", 27),
    ("DK", 18),
    ("DO", 28),
    ("EE", 20),
    ("EG", 29),
    ("ES", 24),
    ("FI", 18),
    ("FK", 18),
    ("FO", 18),
    ("FR", 27),
    ("GB", 22),
    ("GE", 22),
    ("GI", 23),
    ("GL", 18),
    ("GR", 27),
    ("GT", 28),
    ("HN", 28),
    ("HR", 21),
    ("HU", 28),
    ("IE", 22),
    ("IL", 23),
    ("IQ", 23),
    ("IS", 26),
    ("IT", 27),
    ("JO", 30),
    ("KW", 30),
    ("KZ", 20),
    ("LB", 28),
    ("LC", 32),
    ("LI", 21),
    ("LT", 20),
    ("LU", 20),
    ("LV", 21),
    ("LY", 25),
    ("MC", 27),
    ("MD", 24),
    ("ME", 22),
    ("MK", 19),
    ("MN", 20),
    ("MR", 27),
    ("MT", 31),
    ("MU", 30),
    ("NI", 28),
    ("NL", 18),
    ("NO", 15),
    ("OM", 23),
    ("PK", 24),
    ("PL", 28),
    ("PS", 29),
    ("PT", 25),
    ("QA", 29),
    ("RO", 24),
    ("RS", 22),
    ("RU", 33),
    ("SA", 24),
    ("SC", 31),
    ("SD", 18),
    ("SE", 24),
    ("SI", 19),
    ("SK", 24),
    ("SM", 27),
    ("SO", 23),
    ("ST", 25),
    ("SV", 28),
    ("TL", 23),
    ("TN", 24),
    ("TR", 26),
    ("UA", 29),
    ("VA", 22),
    ("VG", 24),
    ("XK", 20),
    ("YE", 30),
];

/// The length of an IBAN of `country`, if the registry lists it.
fn iban_length(country: [u8; 2]) -> Option<usize> {
    let index = IBAN_LENGTHS.binary_search_by(|(code, _)| code.as_bytes().cmp(&country)).ok()?;
    Some(IBAN_LENGTHS[index].1)
}

/// Character ranges of `text` matching `pattern`.
pub fn find(pattern: Pattern, text: &[char]) -> Vec<Range<usize>> {
    let mut hits = Vec::new();
    let mut remaining = text.iter().copied().enumerate().peekable();
    while let Some((i, first)) = remaining.next() {
        let length = match pattern {
            Pattern::Phone if first.is_ascii_digit() || matches!(first, '+' | '(') => phone(text, i),
            Pattern::Email => email(text, i),
            Pattern::CreditCard if first.is_ascii_digit() => credit_card(text, i),
            Pattern::Ssn if first.is_ascii_digit() => ssn(text, i),
            Pattern::Date if first.is_alphabetic() || first.is_ascii_digit() => date(text, i),
            Pattern::Iban if first.is_ascii_alphabetic() => iban(text, i),
            _ => None,
        };
        if let Some(length) = length {
            let after = i + length;
            hits.push(i..after);
            while remaining.peek().is_some_and(|(index, _)| *index < after) {
                remaining.next();
            }
        }
    }
    hits
}

/// The most entries a word list keeps (Find Text ▸ Multiple words or phrases).
pub const MAX_WORDS: usize = 1000;
/// The most characters an entry keeps.
pub const MAX_WORD_CHARS: usize = 256;

/// A word list from text with one word or phrase per line: trimmed, without empty lines or
/// repeats, in order, at most [`MAX_WORDS`] entries of at most [`MAX_WORD_CHARS`] characters.
pub fn word_list(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.char_indices().nth(MAX_WORD_CHARS) {
            Some((end, _)) => &line[..end],
            None => line,
        })
        .filter(|line| seen.insert(*line))
        .take(MAX_WORDS)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_lists_are_trimmed_unique_and_bounded() {
        assert_eq!(word_list("  John Smith \n\n\tACME\r\nJohn Smith\n  \nő ű"), ["John Smith", "ACME", "ő ű"]);
        let long = "é".repeat(MAX_WORD_CHARS + 10);
        assert_eq!(word_list(&long)[0].chars().count(), MAX_WORD_CHARS);
        let many: String = (0..MAX_WORDS + 50).map(|i| format!("w{i}\n")).collect();
        let list = word_list(&many);
        assert_eq!((list.len(), list.last().map(String::as_str)), (MAX_WORDS, Some("w999")));
        assert!(word_list("").is_empty());
    }

    fn found(p: Pattern, s: &str) -> Vec<String> {
        let c: Vec<char> = s.chars().collect();
        find(p, &c).into_iter().map(|r| c[r].iter().collect()).collect()
    }

    #[test]
    fn email_local_part_may_contain_an_apostrophe() {
        assert_eq!(found(Pattern::Email, "Mail o'brien@example.com today"), ["o'brien@example.com"]);
        assert_eq!(found(Pattern::Email, "Mail 'john@example.com' today"), ["john@example.com"]);
        // Only the leading quote stays outside; the whole local part is matched.
        assert_eq!(found(Pattern::Email, "Mail 'john'@example.com today"), ["john'@example.com"]);
    }

    #[test]
    fn phone_numbers() {
        assert_eq!(
            found(Pattern::Phone, "Call (555) 123-4567 or 555.987.6543, +1 555 222 3333; not 12345 or 5551234567890"),
            ["(555) 123-4567", "555.987.6543", "+1 555 222 3333"]
        );
        // #525: international numbers match whole; "+49" used to stay visible.
        assert_eq!(found(Pattern::Phone, "Tel. +49 2151 123456."), ["+49 2151 123456"]);
        assert_eq!(
            found(Pattern::Phone, "+44 20 7946 0018, +33 1 23 45 67 89, +49 (0) 2151 123456, (0211) 123456, 030 12345678, 01 23 45 67 89"),
            ["+44 20 7946 0018", "+33 1 23 45 67 89", "+49 (0) 2151 123456", "(0211) 123456", "030 12345678", "01 23 45 67 89"]
        );
        // Not phone numbers: day-first dates, decimals, unseparated, too short or too long.
        assert_eq!(
            found(
                Pattern::Phone,
                "on 01.10.2026 or 09-10-2026, ratio 0.1234567, id 0211123456, +4921511234567, +1 234 567, 0211 12, +49 1234 5678 9012 3456"
            ),
            Vec::<String>::new()
        );
    }

    /// #3205: Italian numbers written with a slash, and, after a phone label, without separators.
    #[test]
    fn slashed_and_labelled_unseparated_phone_numbers() {
        let lines = [
            "A tel. 0426 123456",
            "B tel. +39 0426 123456",
            "C cell. 345 1234567",
            "D cell. 3451234567",
            "E tel. 0426/123456",
            "F cell. 345.123.4567",
            "G tel. 0426.123456",
            "H cell. +393451234567",
            "Fax: 0211123456",
            "Telefono 0426/123456",
        ];
        assert_eq!(
            found(Pattern::Phone, &lines.join("\n")),
            [
                "0426 123456",
                "+39 0426 123456",
                "345 1234567",
                "3451234567",
                "0426/123456",
                "345.123.4567",
                "0426.123456",
                "+393451234567",
                "0211123456",
                "0426/123456"
            ]
        );
        // Without a label, or after a word that only ends like one, unseparated numbers stay
        // unmarked; a slash needs a trunk 0 and digits on both sides, and dates stay dates.
        assert_eq!(
            found(
                Pattern::Phone,
                "id 0211123456, +4921511234567, hotel 3451234567, prot. 2024/123456, on 01/10/2026, \
                 tel. 12345, tel 0426/ 123456, +39 0426/123456, tel 0426/12/3456, tel 0426 12/3456"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    /// Labelled Italian geographic numbers match completely while dates and other digit runs stay unmarked.
    fn labelled_italian_international_slash_numbers_match_whole() {
        for (text, number) in [
            ("tel. +39 0426/123456", "+39 0426/123456"),
            ("Fax: +390426/123456", "+390426/123456"),
            ("Telefono +39 02/12345678", "+39 02/12345678"),
            ("tel. +39 02/1234", "+39 02/1234"),
            ("tel. +39 0426/1234567", "+39 0426/1234567"),
        ] {
            assert_eq!(found(Pattern::Phone, text), [number], "{text}");
        }
        for text in [
            "+39 0426/123456",
            "tel. +39 2024/123456",
            "tel. +39 0/123456789",
            "tel. +39 0426/12/3456",
            "tel. +39 0426 12/3456",
            "tel. +39 0426/ 123456",
            "tel. +39 02/123",
            "tel. +39 0426/12345678",
            "tel. +39 0426/1234567890",
            "tel. +39  0426/123456",
            "tel. +39-0426/123456",
            "tel. +39 -0426/123456",
            "tel. +40 0426/123456",
            "protocol 2024/123456",
            "on 01/10/2026",
        ] {
            assert!(found(Pattern::Phone, text).is_empty(), "{text}");
        }
    }

    #[test]
    fn the_tail_of_a_longer_number_is_not_a_phone_number() {
        // #1884: the last groups of a French social security number, an IBAN and a SIRET used
        // to be marked as phone numbers (and the start left visible). Example numbers.
        for s in ["NIR 1 85 05 78 006 084 36 end", "IBAN FR76 3000 6000 0112 3456 7890 189", "SIRET 123 456 782 00010"] {
            assert_eq!(found(Pattern::Phone, s), Vec::<String>::new(), "{s}");
        }
        assert_eq!(found(Pattern::Phone, "tel 01 23 45 67 89 / +33 1 23 45 67 89"), ["01 23 45 67 89", "+33 1 23 45 67 89"]);
        // Nor the head of a run too long to be one: 28 characters in, this one still goes on.
        assert_eq!(found(Pattern::Phone, "01 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7"), Vec::<String>::new());
    }

    #[test]
    fn emails() {
        assert_eq!(
            found(Pattern::Email, "Write to ada.lovelace+pdf@example.co.uk, or bob@host (no TLD) or x@y.z."),
            ["ada.lovelace+pdf@example.co.uk"]
        );
    }

    #[test]
    fn emails_with_a_leading_punctuation_character() {
        for lead in ["_", "-", ".", "%", "+"] {
            let address = format!("{lead}john@example.com");
            assert_eq!(found(Pattern::Email, &format!("Write to {address} now")), [address.as_str()], "lead {lead:?}");
        }
        // A run of local characters is still matched whole, never from its middle.
        assert_eq!(found(Pattern::Email, "a.b@x.com, foo_john@example.com"), ["a.b@x.com", "foo_john@example.com"]);
        // Punctuation alone is no local part.
        assert_eq!(found(Pattern::Email, "Write to ..@example.com or -@example.com"), Vec::<String>::new());
    }

    #[test]
    fn internationalized_emails() {
        assert_eq!(
            found(Pattern::Email, "Yazın: ayşe.yılmaz@örnek.com.tr, ÇAĞLAR@ŞİRKET.COM.TR; müller@bücher.de, иван@пример.рф, josé@correo.es."),
            ["ayşe.yılmaz@örnek.com.tr", "ÇAĞLAR@ŞİRKET.COM.TR", "müller@bücher.de", "иван@пример.рф", "josé@correo.es"]
        );
        // Text in scripts without spaces stays out of the address around it.
        assert_eq!(found(Pattern::Email, "メールはtaro@example.jpまで、联系support@example.cn谢谢"), ["taro@example.jp", "support@example.cn"]);
        // Still no address without a dot in the domain or with a one-letter or numeric TLD.
        assert_eq!(found(Pattern::Email, "ayşe@örnek, ş@ğ.ü, kişi@alan.123, a@b.c"), Vec::<String>::new());
    }

    #[test]
    fn credit_cards_need_a_valid_checksum() {
        assert_eq!(
            found(Pattern::CreditCard, "Visa 4111 1111 1111 1111, bad 4111 1111 1111 1112, amex 3782-822463-10005"),
            ["4111 1111 1111 1111", "3782-822463-10005"]
        );
    }

    #[test]
    fn credit_card_followed_by_another_number() {
        for tail in ["12/26", "2026", "123", "12 26"] {
            assert_eq!(found(Pattern::CreditCard, &format!("Card 4111 1111 1111 1111 {tail}")), ["4111 1111 1111 1111"], "tail {tail}");
        }
        assert_eq!(found(Pattern::CreditCard, "Card 3782-822463-10005 123"), ["3782-822463-10005"]);
        // A run that is not a card at any group boundary still matches nothing.
        assert_eq!(found(Pattern::CreditCard, "Card 4111 1111 1111 1112 12/26"), Vec::<String>::new());
        // A longer grouped number doesn't match on a card-shaped prefix.
        assert_eq!(found(Pattern::CreditCard, "IBAN 4111 1111 1111 1111 0000 0000"), Vec::<String>::new());
    }

    #[test]
    fn social_security_numbers() {
        assert_eq!(
            found(Pattern::Ssn, "SSN 123-45-6789 and 123 45 6789; invalid 000-12-3456, 666-12-3456, 912-12-3456, 1234-56-7890"),
            ["123-45-6789", "123 45 6789"]
        );
    }

    #[test]
    fn dates() {
        assert_eq!(
            found(Pattern::Date, "Due 10/01/2026, 2026-10-01, 1.10.26, March 5, 2024, Jan. 7 2025 and 5 June 2023; not 10/2026 or Mayday 12"),
            ["10/01/2026", "2026-10-01", "1.10.26", "March 5, 2024", "Jan. 7 2025", "5 June 2023"]
        );
    }

    #[test]
    fn dates_with_turkish_month_names_in_any_case() {
        assert_eq!(
            found(Pattern::Date, "Tarih: 10 Ekim 2026, 3 Mayıs 2025, 5 Şubat 2024, 5 ŞUBAT 2024, 3 MAYIS 2025, 1 EKİM 2026 ve 9 kasım 2023."),
            ["10 Ekim 2026", "3 Mayıs 2025", "5 Şubat 2024", "5 ŞUBAT 2024", "3 MAYIS 2025", "1 EKİM 2026", "9 kasım 2023"]
        );
        assert_eq!(
            found(Pattern::Date, "12 Oca 2024, 7 Şub. 2025, 30 Ağu 2023, 1 ARA. 2022, 2 Haz 2021"),
            ["12 Oca 2024", "7 Şub. 2025", "30 Ağu 2023", "1 ARA. 2022", "2 Haz 2021"]
        );
        // Words that only start like a month, or a month without a day and year, stay.
        assert_eq!(
            found(Pattern::Date, "5 Martı 2024, Ekimde 2026, 3 Mayısta 2025, ara 2024, Kasım ayında, 12 Aralık, Aralık 2024"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn dates_with_german_french_and_italian_month_names() {
        assert_eq!(
            found(Pattern::Date, "am 10. Oktober 2026, 3 März 2025, le 14 juillet 2024, 1 août 2023, il 25 dicembre 2022"),
            ["10. Oktober 2026", "3 März 2025", "14 juillet 2024", "1 août 2023", "25 dicembre 2022"]
        );
        // "Mai" alone, a dotted day without a month and an unknown word are not dates.
        assert_eq!(found(Pattern::Date, "Mai 2024, Kapitel 5. Absatz 2024, 5 Oktoberfest 2024"), Vec::<String>::new());
    }

    #[test]
    fn case_folding_keeps_one_character_per_character() {
        let s: Vec<char> = "\u{130}\u{131}I\u{15E}".chars().collect();
        assert_eq!(s.iter().copied().map(fold).collect::<String>(), "iii\u{15F}");
    }

    #[test]
    fn iban_matches_compact_spaced_and_rejects_near_matches() {
        assert_eq!(Pattern::from_id("iban").map(Pattern::id), Some("iban"));

        // Spaced and compact IBANs match, a wrong check digit is rejected ("DE89
        // 3704 0044 0532 0130 00" and "DE89370400440532013000" match, "...01"
        // does not).
        if let Some(iban_pattern) = Pattern::from_id("iban") {
            // Spaced IBAN (valid German IBAN: DE89 3704 0044 0532 0130 00)
            assert_eq!(found(iban_pattern, "DE89 3704 0044 0532 0130 00"), vec!["DE89 3704 0044 0532 0130 00"]);
            // Compact IBAN (same number, no spaces)
            assert_eq!(found(iban_pattern, "DE89370400440532013000"), vec!["DE89370400440532013000"]);
            // Wrong check digit should not match (DE89...01 instead of DE89...00)
            assert_eq!(found(iban_pattern, "DE89 3704 0044 0532 0130 01"), Vec::<String>::new());
            // Near match: IBAN followed by extra digits should match only the IBAN
            assert_eq!(found(iban_pattern, "DE89 3704 0044 0532 0130 00 123"), vec!["DE89 3704 0044 0532 0130 00"]);
        }
    }

    #[test]
    fn iban_rejects_unknown_country_code_wrong_length_and_glued_tail() {
        if let Some(iban_pattern) = Pattern::from_id("iban") {
            // Unknown country code: the check digits pass mod-97, but ISO 13616 defines no length for XX.
            assert_eq!(found(iban_pattern, "XX65000000000000000000"), Vec::<String>::new());
            // DE is 22 characters long. This 15-character number passes mod-97 but has
            // the wrong national length, so it must be rejected.
            assert_eq!(found(iban_pattern, "DE8300000000000"), Vec::<String>::new());
            // A valid IBAN glued directly to trailing alphanumerics is not an IBAN.
            assert_eq!(found(iban_pattern, "DE89370400440532013000ABC"), Vec::<String>::new());
            assert_eq!(found(iban_pattern, "ABCDE89370400440532013000"), Vec::<String>::new());
            // Letters in place of the two check digits.
            assert_eq!(found(iban_pattern, "DEAB 3704 0044 0532 0130 00"), Vec::<String>::new());
            // A space-separated suffix does not glue to the IBAN.
            assert_eq!(found(iban_pattern, "DE89 3704 0044 0532 0130 00 123"), vec!["DE89 3704 0044 0532 0130 00"]);
        }
    }

    #[test]
    fn iban_accepts_spaces_only_between_groups_of_four() {
        // A code followed by ordinary words: the words end the run, so nothing is marked.
        for s in [
            "Flight BA37 leaves at noon from gate four",
            "Flight BA30 leaves at noon",
            "Gate BA45 leaves at noon",
            "BA72 have water are word",
            "GB00 their an her make that",
            "SI30 write can all more",
        ] {
            assert_eq!(found(Pattern::Iban, s), Vec::<String>::new(), "{s}");
        }
        // A valid IBAN with a space in the wrong place, or two spaces, is not marked.
        for s in ["DE89 3704 0044 0532 013 000", "DE89 3704 0044 0532 0 13000", "DE8 9370 4004 4053 2013 000", "DE89  3704 0044 0532 0130 00"] {
            assert_eq!(found(Pattern::Iban, s), Vec::<String>::new(), "{s}");
        }
        // Any group boundary may be a space or not, and the IBAN inside a sentence is marked alone.
        assert_eq!(found(Pattern::Iban, "DE893704 0044 0532013000"), vec!["DE893704 0044 0532013000"]);
        assert_eq!(found(Pattern::Iban, "Pay to DE89 3704 0044 0532 0130 00 today"), vec!["DE89 3704 0044 0532 0130 00"]);
    }

    /// One example IBAN per country of the SWIFT IBAN registry (release 99).
    const IBAN_REGISTRY_EXAMPLES: [&str; IBAN_LENGTHS.len()] = [
        "AD1200012030200359100100",
        "AE070331234567890123456",
        "AL47212110090000000235698741",
        "AT611904300234573201",
        "AZ21NABZ00000000137010001944",
        "BA391290079401028494",
        "BE68539007547034",
        "BG80BNBG96611020345678",
        "BH67BMAG00001299123456",
        "BI4210000100010000332045181",
        "BR1800360305000010009795493C1",
        "BY13NBRB3600900000002Z00AB00",
        "CH9300762011623852957",
        "CR05015202001026284066",
        "CY17002001280000001200527600",
        "CZ6508000000192000145399",
        "DE89370400440532013000",
        "DJ2100010000000154000100186",
        "DK5000400440116243",
        "DO28BAGR00000001212453611324",
        "EE382200221020145685",
        "EG380019000500000000263180002",
        "ES9121000418450200051332",
        "FI2112345600000785",
        "FK88SC123456789012",
        "FO6264600001631634",
        "FR1420041010050500013M02606",
        "GB29NWBK60161331926819",
        "GE29NB0000000101904917",
        "GI75NWBK000000007099453",
        "GL8964710001000206",
        "GR1601101250000000012300695",
        "GT82TRAJ01020000001210029690",
        "HN88CABF00000000000250005469",
        "HR1210010051863000160",
        "HU42117730161111101800000000",
        "IE29AIBK93115212345678",
        "IL620108000000099999999",
        "IQ98NBIQ850123456789012",
        "IS140159260076545510730339",
        "IT60X0542811101000000123456",
        "JO94CBJO0010000000000131000302",
        "KW81CBKU0000000000001234560101",
        "KZ86125KZT5004100100",
        "LB62099900000001001901229114",
        "LC55HEMM000100010012001200023015",
        "LI21088100002324013AA",
        "LT121000011101001000",
        "LU280019400644750000",
        "LV80BANK0000435195001",
        "LY83002048000020100120361",
        "MC5811222000010123456789030",
        "MD24AG000225100013104168",
        "ME25505000012345678951",
        "MK07250120000058984",
        "MN121234123456789123",
        "MR1300020001010000123456753",
        "MT84MALT011000012345MTLCAST001S",
        "MU17BOMM0101101030300200000MUR",
        "NI45BAPR00000013000003558124",
        "NL91ABNA0417164300",
        "NO9386011117947",
        "OM810180000001299123456",
        "PK36SCBL0000001123456702",
        "PL61109010140000071219812874",
        "PS92PALS000000000400123456702",
        "PT50000201231234567890154",
        "QA58DOHB00001234567890ABCDEFG",
        "RO49AAAA1B31007593840000",
        "RS35260005601001611379",
        "RU0304452522540817810538091310419",
        "SA0380000000608010167519",
        "SC18SSCB11010000000000001497USD",
        "SD2129010501234001",
        "SE4550000000058398257466",
        "SI56263300012039086",
        "SK3112000000198742637541",
        "SM86U0322509800000000270100",
        "SO211000001001000100141",
        "ST68000100010051845310112",
        "SV62CENR00000000000000700025",
        "TL380080012345678910157",
        "TN5910006035183598478831",
        "TR330006100519786457841326",
        "UA213223130000026007233566001",
        "VA59001123000012345678",
        "VG96VPVG0000012345678901",
        "XK051212012345678906",
        "YE15CBYE0001018861234567891234",
    ];

    /// `iban` in the printed form: groups of four separated by single spaces.
    fn printed(iban: &str) -> String {
        iban.chars().collect::<Vec<_>>().chunks(4).map(|group| group.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn iban_registry_examples_cover_every_country_and_length() {
        let from_examples: Vec<(&str, usize)> = IBAN_REGISTRY_EXAMPLES.iter().map(|e| (&e[..2], e.len())).collect();
        assert_eq!(from_examples.as_slice(), IBAN_LENGTHS.as_slice());
    }

    #[test]
    fn iban_matches_the_registry_example_of_every_country() {
        for example in IBAN_REGISTRY_EXAMPLES {
            assert_eq!(found(Pattern::Iban, example), vec![example], "compact {example}");
            let spaced = printed(example);
            assert_eq!(found(Pattern::Iban, &spaced), vec![spaced.clone()], "printed {spaced}");
        }
    }

    #[test]
    fn iban_rejects_a_registry_example_with_one_digit_changed() {
        for example in IBAN_REGISTRY_EXAMPLES {
            // The last digit becomes the next digit, so the country, the length and the layout stay the same.
            let Some(at) = example.rfind(|c: char| c.is_ascii_digit()) else { continue };
            let digit = example[at..=at].parse::<u32>().unwrap_or(0);
            let changed = format!("{}{}{}", &example[..at], (digit + 1) % 10, &example[at + 1..]);
            assert_eq!(found(Pattern::Iban, &changed), Vec::<String>::new(), "{changed}");
        }
    }
}
