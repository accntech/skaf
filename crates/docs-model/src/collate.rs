//! Case-insensitive index and sort keys with alphabet-specific letter weights.

use std::cmp::Ordering;

#[path = "collate_unicode.rs"]
mod unicode;

/// The language portion of a language tag with ASCII case folded.
pub fn language(lang: Option<&str>) -> String {
    subtag(lang).to_ascii_lowercase()
}

fn subtag(lang: Option<&str>) -> &str {
    lang.unwrap_or_default().split(['-', '_']).next().unwrap_or_default().trim()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Alphabet {
    Default,
    Polish,
    Czech,
    Slovak,
    Hungarian,
    Swedish,
    Danish,
    Spanish,
    Russian,
    Turkish,
    Croatian,
    Romanian,
    Estonian,
    Lithuanian,
    Latvian,
    Icelandic,
}

impl Alphabet {
    fn from_tag(tag: Option<&str>) -> Self {
        let &[a, b] = subtag(tag).as_bytes() else {
            return Self::Default;
        };
        match &[a.to_ascii_lowercase(), b.to_ascii_lowercase()] {
            b"pl" => Self::Polish,
            b"cs" => Self::Czech,
            b"sk" => Self::Slovak,
            b"hu" => Self::Hungarian,
            b"sv" | b"fi" => Self::Swedish,
            b"da" | b"nb" | b"nn" | b"no" => Self::Danish,
            b"es" | b"gl" => Self::Spanish,
            b"ru" => Self::Russian,
            b"tr" | b"az" => Self::Turkish,
            b"hr" | b"bs" | b"sr" => Self::Croatian,
            b"ro" => Self::Romanian,
            b"et" => Self::Estonian,
            b"lt" | b"sl" => Self::Lithuanian,
            b"lv" => Self::Latvian,
            b"is" => Self::Icelandic,
            _ => Self::Default,
        }
    }

    fn contracts(self, initial: char, suffix: &str) -> Option<(char, u32, usize)> {
        let (base, step, tail) = match (self, initial, suffix.as_bytes()) {
            (Self::Czech | Self::Slovak, 'c', [b'h', ..]) => ('h', 1, 1),
            (Self::Hungarian, 'd', [b'z', b's', ..]) => ('d', 2, 2),
            (Self::Hungarian, 'd', [b'z', ..]) => ('d', 1, 1),
            (Self::Hungarian, 'c', [b's', ..]) => ('c', 1, 1),
            (Self::Hungarian, start @ ('g' | 'l' | 'n' | 't'), [b'y', ..]) => (start, 1, 1),
            (Self::Hungarian, 's', [b'z', ..]) => ('s', 1, 1),
            (Self::Hungarian, 'z', [b's', ..]) => ('z', 1, 1),
            (Self::Croatian, start @ ('l' | 'n'), [b'j', ..]) => (start, 1, 1),
            (Self::Croatian, 'd', _) if suffix.starts_with('ž') => ('d', 1, 'ž'.len_utf8()),
            _ => return None,
        };
        Some((base, step, tail))
    }

    fn places(self, initial: char) -> Option<(char, u32, u16)> {
        use Alphabet::*;
        let (base, step, accent) = match (self, initial) {
            (Polish, 'ą') | (Slovak, 'ä') | (Romanian, 'ă') | (Icelandic, 'á') => ('a', 1, 0),
            (Romanian, 'â') => ('a', 2, 0),
            (Polish, 'ć') | (Czech | Slovak | Croatian | Lithuanian | Latvian, 'č') | (Turkish, 'ç') => ('c', 1, 0),
            (Croatian, 'ć') => ('c', 2, 0),
            (Icelandic, 'ð') => ('d', 1, 0),
            (Croatian, 'đ') => ('d', 2, 0),
            (Polish, 'ę') | (Icelandic, 'é') => ('e', 1, 0),
            (Turkish, 'ğ') | (Latvian, 'ģ') => ('g', 1, 0),
            (Turkish, 'ı') => ('h', 1, 0),
            (Romanian, 'î') | (Icelandic, 'í') => ('i', 1, 0),
            (Latvian, 'ķ') => ('k', 1, 0),
            (Polish, 'ł') | (Latvian, 'ļ') => ('l', 1, 0),
            (Polish, 'ń') | (Spanish, 'ñ') | (Latvian, 'ņ') => ('n', 1, 0),
            (Polish | Icelandic, 'ó') | (Slovak, 'ô') | (Hungarian | Turkish, 'ö') => ('o', 1, 0),
            (Hungarian, 'ő') => ('o', 1, 14),
            (Czech, 'ř') => ('r', 1, 0),
            (Polish, 'ś') | (Romanian, 'ș') | (Turkish, 'ş') | (Czech | Slovak | Croatian | Estonian | Lithuanian | Latvian, 'š') => ('s', 1, 0),
            (Romanian, 'ş') => ('s', 1, 8),
            (Estonian, 'z') => ('s', 2, 0),
            (Estonian, 'ž') => ('s', 3, 0),
            (Romanian, 'ț') => ('t', 1, 0),
            (Romanian, 'ţ') => ('t', 1, 8),
            (Hungarian | Turkish, 'ü') | (Icelandic, 'ú') => ('u', 1, 0),
            (Hungarian, 'ű') => ('u', 1, 14),
            (Estonian, 'õ') => ('w', 1, 0),
            (Estonian, 'ä') => ('w', 2, 0),
            (Estonian, 'ö') => ('w', 3, 0),
            (Estonian, 'ü') => ('w', 4, 0),
            (Icelandic, 'ý') => ('y', 1, 0),
            (Polish, 'ź') | (Czech | Slovak | Croatian | Lithuanian | Latvian, 'ž') | (Swedish, 'å') | (Danish, 'æ') | (Icelandic, 'þ') => {
                ('z', 1, 0)
            }
            (Danish, 'ä') => ('z', 1, 4),
            (Polish, 'ż') | (Swedish, 'ä') | (Danish, 'ø') | (Icelandic, 'æ') => ('z', 2, 0),
            (Danish, 'ö') => ('z', 2, 4),
            (Swedish, 'æ') => ('z', 2, 16),
            (Swedish | Icelandic, 'ö') | (Danish, 'å') => ('z', 3, 0),
            (Swedish, 'ø') => ('z', 3, 11),
            (Russian, 'ё') => ('е', 0, 4),
            _ => return None,
        };
        Some((base, step, accent))
    }

    fn ascii_follows_code_points(self) -> bool {
        !matches!(self, Self::Czech | Self::Slovak | Self::Hungarian | Self::Croatian | Self::Estonian)
    }
}

fn combining_rank(ch: char) -> Option<u16> {
    ('\u{300}'..='\u{36f}').contains(&ch).then(|| ch as u16 - 0x300 + 32)
}

fn folded(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let lowered = text.to_lowercase();
    if !lowered.chars().any(|ch| combining_rank(ch).is_some()) {
        return lowered;
    }

    let mut output = String::with_capacity(lowered.len());
    let mut letters = lowered.chars().peekable();
    while let Some(ch) = letters.next() {
        let composition = letters.peek().and_then(|&mark| unicode::compose(ch, mark));
        if let Some(composite) = composition {
            letters.next();
            output.push(composite);
        } else {
            output.push(ch);
        }
    }
    output
}

fn expansion(ch: char) -> Option<(char, char)> {
    match ch {
        'æ' => Some(('a', 'e')),
        'ĳ' => Some(('i', 'j')),
        'œ' => Some(('o', 'e')),
        'ß' => Some(('s', 's')),
        _ => None,
    }
}

/// An owned key for repeated comparisons in the same alphabet.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SortKey {
    primary: Vec<u32>,
    // Absent weights are all zero, so None sorts before any populated
    // secondary sequence when the primary weights agree.
    secondary: Option<Vec<u16>>,
    text: String,
}

impl SortKey {
    fn accent_weights(&mut self) -> &mut Vec<u16> {
        self.secondary.get_or_insert_with(|| {
            let mut weights = Vec::with_capacity(self.primary.capacity());
            weights.resize(self.primary.len(), 0);
            weights
        })
    }

    fn append(&mut self, base: char, step: u32, accent: u16) {
        self.primary.push(16 * u32::from(base) + step);
        if let Some(weights) = &mut self.secondary {
            weights.push(accent);
        } else if accent != 0 {
            let index = self.primary.len() - 1;
            self.accent_weights()[index] = accent;
        }
    }

    fn new(input: &str, alphabet: Alphabet) -> Self {
        let text = folded(input);
        let size = text.chars().count();
        let mut result = Self { primary: Vec::with_capacity(size), ..Self::default() };
        let mut tail = text.as_str();
        while let Some(ch) = tail.chars().next() {
            tail = &tail[ch.len_utf8()..];
            if let Some((base, step, remaining)) = alphabet.contracts(ch, tail) {
                result.append(base, step, 0);
                tail = &tail[remaining..];
            } else if let Some((base, step, accent)) = alphabet.places(ch) {
                result.append(base, step, accent);
            } else if let Some(mark) = combining_rank(ch) {
                if let Some(index) = result.primary.len().checked_sub(1) {
                    let weight = &mut result.accent_weights()[index];
                    *weight = weight.saturating_add(mark);
                }
            } else if let Some((first, second)) = expansion(ch) {
                result.append(first, 0, 16);
                result.append(second, 0, 0);
            } else {
                let (base, accent) = unicode::accent(ch);
                result.append(base, 0, accent);
            }
        }
        result.text = text;
        result
    }
}

/// Build a case-insensitive sort key using the language's alphabet.
pub fn sort_key(s: &str, lang: Option<&str>) -> SortKey {
    SortKey::new(s, Alphabet::from_tag(lang))
}

/// Compare two entries using the language's alphabet.
pub fn collate(a: &str, b: &str, lang: Option<&str>) -> Ordering {
    let alphabet = Alphabet::from_tag(lang);
    if alphabet.ascii_follows_code_points() && a.is_ascii() && b.is_ascii() {
        let lowered = |byte: u8| byte.to_ascii_lowercase();
        a.bytes().map(lowered).cmp(b.bytes().map(lowered))
    } else {
        SortKey::new(a, alphabet).cmp(&SortKey::new(b, alphabet))
    }
}

/// Derive an index heading from the beginning of an entry.
pub fn heading_letter(s: &str, lang: Option<&str>) -> Option<String> {
    let text = folded(s.trim_start());
    let first = text.chars().next()?;
    let tail = &text[first.len_utf8()..];
    let alphabet = Alphabet::from_tag(lang);
    if let Some((_, _, count)) = alphabet.contracts(first, tail) {
        let mut heading: String = first.to_uppercase().collect();
        heading.push_str(&tail[..count]);
        return Some(heading);
    }
    let initial = if alphabet.places(first).is_some() { first } else { expansion(first).map_or_else(|| unicode::accent(first).0, |(base, _)| base) };
    Some(initial.to_uppercase().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_and_decomposed_letters_share_a_key() {
        for (letter, sequence, tag) in [("Ś", "S\u{301}", "pl"), ("Ё", "Е\u{308}", "ru"), ("Ű", "U\u{30b}", "hu")] {
            assert_eq!(sort_key(letter, Some(tag)), sort_key(sequence, Some(tag)));
        }
    }

    #[test]
    fn index_heading_prefers_the_longest_contraction() {
        assert_eq!(heading_letter("  DZSUNGEL", Some("HU_hu")).as_deref(), Some("Dzs"));
        assert_eq!(heading_letter("  DŽep", Some("hr")).as_deref(), Some("Dž"));
        assert_eq!(heading_letter("  örebro", Some("sv")).as_deref(), Some("Ö"));
        assert_eq!(heading_letter("  örebro", None).as_deref(), Some("O"));
    }

    #[test]
    fn alphabet_controls_ascii_comparisons() {
        assert_eq!(collate("Z", "T", Some("et")), Ordering::Less);
        assert_eq!(collate("Z", "T", None), Ordering::Greater);
        assert_eq!(collate("CH", "D", Some("cs")), Ordering::Greater);
    }

    #[test]
    fn combining_weights_saturate() {
        let repeated = "q\u{036f}".to_owned() + &"\u{036f}".repeat(900);
        let key = sort_key(&repeated, None);
        assert_eq!(key.secondary.as_deref(), Some([u16::MAX].as_slice()));
        assert_eq!(heading_letter("\u{036f}", None).as_deref(), Some("\u{036f}"));
    }

    #[test]
    fn accent_storage_is_lazy_and_retains_earlier_zero_weights() {
        let plain = sort_key("ape", None);
        let accented = sort_key("apé", None);
        let early_accent = sort_key("ápe", None);
        assert!(plain.secondary.is_none());
        assert_eq!(accented.secondary.as_ref().unwrap()[..2], [0, 0]);
        assert!(plain < accented && accented < early_accent);
        assert!(sort_key("\u{036f}ape", None).secondary.is_none());
    }
}
