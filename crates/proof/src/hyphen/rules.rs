//! Fallback syllable boundaries and orthographic rules.

use super::ProofLang;

fn vowel_nuclei<'a>(word: &'a [char], predicate: impl Fn(char) -> bool + 'a) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut previous = None;
    word.iter().enumerate().filter_map(move |(index, &letter)| predicate(letter).then(|| previous.replace(index).map(|left| (left, index))).flatten())
}

pub(super) fn is_turkish(ch: char) -> bool {
    ch.is_ascii_lowercase() && !matches!(ch, 'w' | 'q' | 'x') || "çğışöüâîû".contains(ch)
}

pub(super) fn turkish(word: &[char]) -> Vec<usize> {
    let mut offset = 0;
    let mut result = Vec::new();
    for part in word.split(|&ch| ch == '\'') {
        result.extend(vowel_nuclei(part, |ch| "aeıioöuüâîû".contains(ch)).map(|(left, right)| offset + right.saturating_sub(1).max(left + 1)));
        offset += part.len() + 1;
    }
    result
}

pub(super) fn is_bulgarian(ch: char) -> bool {
    matches!(ch, 'а'..='я') && !matches!(ch, 'ы' | 'э' | 'ё')
}

pub(super) fn is_cyrillic(ch: char) -> bool {
    matches!(ch, '\u{0400}'..='\u{052f}') && ch.is_alphabetic()
}

pub(super) fn slavic(word: &[char], bulgarian: bool) -> Vec<usize> {
    let vowels = if bulgarian { "аъоуиеюя" } else { "аеёиоуыэюя" };
    vowel_nuclei(word, |c| vowels.contains(c))
        .filter_map(|(left, right)| {
            let gap = &word[left + 1..right];
            let mut head = match gap {
                [] => right,
                [_] => left + 1,
                [_, 'ь'] if !bulgarian => left + 1,
                [a, b, ..]
                    if bulgarian && (matches!(b, 'л' | 'р') && "бвгджзкпстфхцчш".contains(*a) || matches!((a, b), ('д', 'ж' | 'з') | (_, 'ь'))) =>
                {
                    left + 1
                }
                _ => left + 2,
            };
            if !bulgarian && let Some(hard_sign) = gap.iter().rposition(|&ch| ch == 'ъ') {
                head = left + 2 + hard_sign;
            } else {
                while head < right && "йьъ".contains(word[head]) {
                    head += 1;
                }
            }
            if bulgarian && matches!(word.get(head - 1..head + 1), Some(['д', 'ж' | 'з'])) {
                head += 1;
            }
            (bulgarian || (head >= 2 && word.len() - head >= 2)).then_some(head)
        })
        .collect()
}

fn latin_vowel(ch: char) -> bool {
    use unicode_normalization::char::decompose_canonical;
    if ch.is_ascii() {
        return "aeiouy".contains(ch);
    }
    if matches!(ch, 'ł' | 'đ' | 'ß' | 'ŋ' | 'ð' | 'þ') {
        return false;
    }
    let mut base = None;
    decompose_canonical(ch, |part| {
        base.get_or_insert(part);
    });
    base.is_none_or(|part| !part.is_ascii() || "aeiouy".contains(part))
}

fn onset(a: char, b: char) -> bool {
    matches!(
        (a, b),
        ('p' | 'b' | 'c' | 'd' | 'f' | 'g' | 'k' | 't', 'r')
            | ('b' | 'c' | 'f' | 'g' | 'k' | 'p' | 's', 'l')
            | ('c' | 'p' | 's' | 't' | 'w', 'h')
            | ('s', 'c' | 'k' | 'm' | 'n' | 'p' | 't' | 'w')
            | ('q', 'u')
    )
}

pub(super) fn generic(word: &[char]) -> Vec<usize> {
    if word.len() < 4 || !word.iter().all(|ch| ch.is_alphabetic()) {
        return Vec::new();
    }
    let spelling_end = if word.ends_with(&['e', 'd']) || word.ends_with(&['e', 's']) {
        word.len() - 2
    } else if word.ends_with(&['e']) {
        word.len() - 1
    } else {
        word.len()
    };
    let Some(last_vowel) = word[..spelling_end].iter().rposition(|&ch| latin_vowel(ch)) else { return Vec::new() };
    let mut result = Vec::new();
    let mut before = false;
    let mut vowels = word.iter().copied().map(latin_vowel);
    let mut prev2 = false;
    let mut prev = vowels.next().unwrap_or(false);
    let mut current = vowels.next().unwrap_or(false);
    let mut following = vowels.next().unwrap_or(false);
    let mut next = vowels.next().unwrap_or(false);
    for at in 1..word.len() {
        before |= prev;
        let c = word[at];
        let remaining = word.get(at..spelling_end).unwrap_or_default();
        if remaining.len() > 1 || remaining.first().is_some_and(|ch| ch.len_utf8() > 1) {
            let start = if prev {
                following || next && word.get(at + 1).is_some_and(|&b| onset(c, b))
            } else {
                prev2 && (word[at - 1] == c || following && !onset(word[at - 1], c))
            };
            if before && !current && at <= last_vowel && start {
                result.push(at);
            }
        }
        (prev2, prev, current, following, next) = (prev, current, following, next, vowels.next().unwrap_or(false));
    }
    result
}

pub(super) fn polish(word: &[char]) -> Vec<usize> {
    if word.len() < 4 || !word.iter().all(|ch| ch.is_alphabetic()) {
        return Vec::new();
    }
    let vowel = |index: usize, ch: char| {
        latin_vowel(ch) && !(ch == 'i' && index > 0 && !latin_vowel(word[index - 1]) && word.get(index + 1).is_some_and(|&next| latin_vowel(next)))
    };
    let mut previous = None;
    let mut result = Vec::new();
    for (right, _) in word.iter().enumerate().filter(|&(index, &ch)| vowel(index, ch)) {
        let Some(left) = previous.replace(right) else { continue };
        let at = left + 1;
        let move_break = if let [first, second, ..] = &word[at..right] {
            // The Polish Language Council lists rz among the single-sound
            // spellings. It is the digraph whose lead letter can move our
            // break. No digraph contains a doubled consonant.
            first == second || ("łlrńnmj".contains(*first) && (*first, *second) != ('r', 'z'))
        } else {
            false
        };
        result.push(at + usize::from(move_break));
    }
    result
}

#[derive(Clone, Copy)]
pub(super) struct Indic {
    block: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sign {
    Consonant,
    Vowel,
    Mark,
    Dead,
    Virama,
    Joiner,
    Other,
}

pub(super) fn joiner(ch: char) -> bool {
    matches!(ch, '\u{200c}' | '\u{200d}')
}

impl Indic {
    pub(super) fn for_language(lang: ProofLang) -> Option<Self> {
        let block = match lang {
            ProofLang::Gu => 0x0a80,
            ProofLang::Hi => 0x0900,
            ProofLang::Pack(locale) => match locale.primary() {
                "mr" => 0x0900,
                "bn" | "as" => 0x0980,
                "pa" if !locale.as_str().split('-').any(|piece| piece.eq_ignore_ascii_case("arab")) => 0x0a00,
                "or" => 0x0b00,
                "ta" => 0x0b80,
                "te" => 0x0c00,
                "kn" => 0x0c80,
                "ml" => 0x0d00,
                _ => return None,
            },
            _ => return None,
        };
        Some(Self { block })
    }

    pub(super) fn accepts(self, word: &[char]) -> bool {
        word.iter().all(|&ch| self.sign(ch) != Sign::Other)
    }

    fn sign(self, ch: char) -> Sign {
        if joiner(ch) {
            return Sign::Joiner;
        }
        let scalar = u32::from(ch);
        let relative = scalar.saturating_sub(self.block);
        match scalar {
            0x09ce | 0x0c5d | 0x0cdd | 0x0d54..=0x0d56 | 0x0d7a..=0x0d7f if relative < 0x80 => return Sign::Dead,
            _ => {}
        }
        match relative {
            0x4d if scalar >= self.block => Sign::Virama,
            0x04..=0x14 | 0x60..=0x61 if ch.is_alphabetic() => Sign::Vowel,
            0x15..=0x39 | 0x58..=0x5f | 0x72..=0x75 if ch.is_alphabetic() && scalar >= self.block => Sign::Consonant,
            0x00..=0x03 | 0x3c..=0x4c | 0x51..=0x57 | 0x62..=0x63 | 0x70..=0x71
                if scalar >= self.block && (ch.is_alphabetic() || unicode_normalization::char::is_combining_mark(ch)) =>
            {
                Sign::Mark
            }
            _ => Sign::Other,
        }
    }

    fn virama_after(self, word: &[char], index: usize) -> Option<usize> {
        let next = index + 1 + usize::from(word.get(index + 1).is_some_and(|&ch| u32::from(ch) == self.block + 0x3c));
        word.get(next).filter(|&&ch| self.sign(ch) == Sign::Virama).map(|_| next)
    }

    fn legacy_dead(self, word: &[char], index: usize, marker: usize) -> bool {
        let base = u32::from(word[index]);
        word.get(marker + 1) == Some(&'\u{200d}') && matches!(base, 0x09a4 | 0x0d23 | 0x0d28 | 0x0d30 | 0x0d32 | 0x0d33)
    }

    fn tamil_joint(self, left: char, right: char) -> bool {
        self.block != 0x0b80 || matches!((left, right), ('க', 'ஷ') | ('ஶ' | 'ஸ', 'ர'))
    }

    pub(super) fn points(self, word: &[char]) -> Vec<usize> {
        let mut result = Vec::new();
        for (index, &ch) in word.iter().enumerate() {
            let sign = self.sign(ch);
            if !matches!(sign, Sign::Consonant | Sign::Vowel) {
                continue;
            }
            let dead = sign == Sign::Consonant
                && self.virama_after(word, index).is_some_and(|marker| {
                    let legacy_dead = self.legacy_dead(word, index, marker);
                    let after = marker + 1 + usize::from(word.get(marker + 1).is_some_and(|&next| joiner(next)));
                    legacy_dead || !word.get(after).is_some_and(|&next| self.sign(next) == Sign::Consonant && self.tamil_joint(ch, next))
                });
            if index != 0 && !dead && !self.preceding_join(word, index) {
                result.push(index);
            }
        }
        result
    }

    fn preceding_join(self, word: &[char], index: usize) -> bool {
        let mut marker = index - 1;
        if joiner(word[marker]) && marker > 0 {
            marker -= 1;
        }
        if self.sign(word[marker]) != Sign::Virama {
            return false;
        }
        let Some(mut base) = marker.checked_sub(1) else { return false };
        if u32::from(word[base]) == self.block + 0x3c {
            let Some(earlier) = base.checked_sub(1) else { return false };
            base = earlier;
        }
        !self.legacy_dead(word, base, marker) && self.sign(word[index]) == Sign::Consonant && self.tamil_joint(word[base], word[index])
    }
}
