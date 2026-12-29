//! The shared dictionary stores each word once, in lexical order. Offsets
//! point into the decompressed text rather than allocating one String per word.
use super::ProofLang;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use std::sync::LazyLock;

struct Index {
    body: String,
    ends: Vec<u32>,
}
static BASE: LazyLock<Option<Index>> = LazyLock::new(|| {
    let raw = decompress_to_vec_zlib_with_limit(include_bytes!("../../data/english.z"), 4 << 20).ok()?;
    let body = String::from_utf8(raw).ok()?;
    let mut ends: Vec<_> = body.match_indices('\n').map(|(at, _)| at as u32).collect();
    ends.push(body.len() as u32);
    Some(Index { body, ends })
});

impl Index {
    fn word(&self, n: usize) -> &str {
        let start = if n == 0 { 0 } else { self.ends[n - 1] as usize + 1 };
        &self.body[start..self.ends[n] as usize]
    }
    fn find(&self, word: &str) -> Option<usize> {
        let mut left = 0;
        let mut right = self.ends.len();
        while left < right {
            let n = left + (right - left) / 2;
            match self.word(n).cmp(word) {
                std::cmp::Ordering::Equal => return Some(n),
                std::cmp::Ordering::Less => left = n + 1,
                std::cmp::Ordering::Greater => right = n,
            }
        }
        None
    }
}

pub(crate) fn break_mask(word: &str) -> Option<u64> {
    static MASKS: LazyLock<Option<Vec<u8>>> =
        LazyLock::new(|| decompress_to_vec_zlib_with_limit(include_bytes!("../../data/breaks.z"), 2 << 20).ok());
    let start = BASE.as_ref()?.find(word)? * 8;
    Some(u64::from_le_bytes(MASKS.as_ref()?.get(start..start + 8)?.try_into().ok()?))
}

pub(super) fn supplement(word: &str) -> bool {
    matches!(
        word,
        "a" | "i"
            | "an"
            | "and"
            | "any"
            | "are"
            | "as"
            | "at"
            | "be"
            | "been"
            | "but"
            | "by"
            | "can"
            | "could"
            | "did"
            | "do"
            | "does"
            | "for"
            | "from"
            | "had"
            | "has"
            | "have"
            | "he"
            | "her"
            | "him"
            | "his"
            | "if"
            | "in"
            | "into"
            | "is"
            | "it"
            | "its"
            | "me"
            | "my"
            | "no"
            | "not"
            | "of"
            | "on"
            | "one"
            | "or"
            | "our"
            | "out"
            | "she"
            | "so"
            | "than"
            | "that"
            | "the"
            | "their"
            | "there"
            | "these"
            | "they"
            | "this"
            | "those"
            | "to"
            | "up"
            | "us"
            | "was"
            | "we"
            | "were"
            | "what"
            | "when"
            | "where"
            | "which"
            | "who"
            | "will"
            | "with"
            | "would"
            | "you"
            | "your"
            | "i'm"
            | "i've"
            | "i'll"
            | "i'd"
            | "it's"
            | "don't"
            | "doesn't"
            | "isn't"
            | "won't"
            | "can't"
            | "didn't"
            | "wouldn't"
            | "couldn't"
            | "mustn't"
            | "we're"
            | "we've"
            | "we'll"
            | "aren't"
            | "you've"
            | "you're"
            | "you'll"
            | "they're"
            | "they've"
            | "they'll"
            | "let's"
            | "that's"
            | "what's"
            | "there's"
            | "wasn't"
            | "weren't"
            | "hasn't"
            | "haven't"
            | "hadn't"
            | "shouldn't"
            | "she's"
            | "he's"
            | "she'll"
            | "he'll"
            | "skaf"
            | "docs"
            | "wordprocessor"
            | "wordcount"
            | "datacenter"
            | "ui"
            | "app"
            | "online"
            | "offline"
            | "file"
            | "folder"
            | "email"
            | "internet"
            | "website"
            | "webpage"
            | "workbook"
            | "workflow"
            | "workplace"
            | "wifi"
            | "template"
            | "hyperlink"
            | "spreadsheet"
            | "worksheet"
            | "workstation"
            | "desktop"
            | "tooltip"
            | "sidebar"
            | "download"
            | "upload"
            | "database"
            | "browser"
            | "cursor"
            | "click"
            | "clipboard"
            | "paste"
            | "formatting"
            | "editor"
            | "editable"
            | "metadata"
            | "pdf"
            | "docx"
            | "png"
            | "jpeg"
            | "utf"
            | "zip"
            | "url"
            | "http"
            | "https"
            | "xml"
            | "html"
            | "svg"
            | "csv"
            | "json"
            | "unicode"
            | "spellcheck"
            | "spellchecker"
            | "proofing"
            | "autocorrect"
            | "autosave"
            | "software"
            | "hardware"
            | "server"
            | "username"
            | "login"
            | "logout"
            | "smartphone"
            | "laptop"
            | "keyboard"
            | "dropdown"
            | "toolbar"
            | "checkbox"
            | "screenshot"
            | "dataset"
            | "filename"
            | "backup"
            | "plugin"
            | "integration"
            | "feedback"
            | "workspace"
            | "collaboration"
            | "accessibility"
            | "analytics"
            | "dashboard"
            | "homepage"
            | "copyright"
            | "codebase"
            | "developer"
            | "programming"
            | "debug"
            | "preview"
            | "footnote"
            | "endnote"
            | "font"
            | "fontset"
            | "pixel"
            | "multilingual"
            | "multimedia"
            | "macos"
            | "linux"
            | "windows"
            | "touchscreen"
            | "version"
            | "collaborate"
            | "dialog"
            | "layout"
            | "textbox"
            | "fontface"
            | "watermark"
            | "chart"
            | "citation"
            | "diagram"
            | "thesaurus"
            | "equation"
            | "markdown"
            | "emoji"
            | "scanner"
            | "geolocation"
            | "intranet"
            | "encryption"
            | "interface"
            | "processor"
            | "newsletter"
            | "sync"
            | "meeting"
            | "transcript"
            | "video"
            | "photo"
            | "link"
            | "internet's"
            | "color"
            | "centre"
            | "colour"
            | "organization"
            | "organisation"
            | "analyze"
            | "analyse"
            | "organize"
            | "organise"
    )
}
pub(super) fn in_core(s: &str) -> bool {
    BASE.as_ref().is_some_and(|base| base.find(s).is_some())
}
pub(super) fn root(s: &str) -> bool {
    supplement(s) || in_core(s) || en_variants::recognized(s) || ordinal(s)
}

fn ordinal(word: &str) -> bool {
    let digits = word.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    let (number, ending) = word.split_at(digits);
    let tail = &number[number.len().saturating_sub(2)..];
    let suffix = match tail {
        "11" | "12" | "13" => "th",
        _ if number.ends_with('1') => "st",
        _ if number.ends_with('2') => "nd",
        _ if number.ends_with('3') => "rd",
        _ => "th",
    };
    ending == suffix
}

pub(super) fn inflected(word: &str, known: impl Fn(&str) -> bool) -> bool {
    if known(word) {
        return true;
    }
    for (end, restore) in [
        ("'s", ""),
        ("ies", "y"),
        ("ied", "y"),
        ("ily", "y"),
        ("ically", "ic"),
        ("s", ""),
        ("es", ""),
        ("ed", ""),
        ("ing", ""),
        ("ly", ""),
        ("ly", "le"),
        ("er", ""),
        ("est", ""),
        ("ness", ""),
    ] {
        if let Some(base) = word.strip_suffix(end).filter(|s| s.len() >= 2) {
            if !restore.is_empty() {
                if known(&format!("{base}{restore}")) {
                    return true;
                }
            } else if known(base) {
                return true;
            }
            if matches!(end, "ed" | "ing" | "er" | "est") {
                if known(&format!("{base}e")) {
                    return true;
                }
                let mut rev = base.chars().rev();
                if let Some(tail) = rev.next()
                    && rev.next() == Some(tail)
                    && base.len() >= 3
                    && known(&base[..base.len() - tail.len_utf8()])
                {
                    return true;
                }
            }
        }
    }
    ["co", "mis", "non", "over", "pre", "re", "un", "under"].iter().any(|s| word.strip_prefix(s).is_some_and(|base| base.len() >= 3 && known(base)))
}

pub mod en_variants {
    use super::ProofLang;
    // Regional preferences belong to the editor. No dictionary-supplied rewrite list.
    const PAIRS: &[(&str, &str)] = &[
        ("color", "colour"),
        ("favor", "favour"),
        ("behavior", "behaviour"),
        ("labor", "labour"),
        ("neighbor", "neighbour"),
        ("honor", "honour"),
        ("rumor", "rumour"),
        ("humor", "humour"),
        ("flavor", "flavour"),
        ("harbor", "harbour"),
        ("armor", "armour"),
        ("center", "centre"),
        ("theater", "theatre"),
        ("meter", "metre"),
        ("fiber", "fibre"),
        ("liter", "litre"),
        ("defense", "defence"),
        ("offense", "offence"),
        ("gray", "grey"),
        ("catalog", "catalogue"),
        ("dialog", "dialogue"),
        ("traveling", "travelling"),
        ("traveled", "travelled"),
        ("canceled", "cancelled"),
        ("analyze", "analyse"),
        ("paralyze", "paralyse"),
        ("organize", "organise"),
        ("organization", "organisation"),
        ("recognize", "recognise"),
        ("realize", "realise"),
        ("customize", "customise"),
        ("initialize", "initialise"),
        ("optimize", "optimise"),
        ("optimization", "optimisation"),
        ("authorize", "authorise"),
        ("specialize", "specialise"),
        ("standardize", "standardise"),
        ("normalize", "normalise"),
    ];
    pub(super) fn recognized(word: &str) -> bool {
        matches!(word, "programme" | "judgement" | "licence") || PAIRS.iter().any(|&(us, uk)| word == us || word == uk)
    }

    pub fn preferred(lower: &str, lang: ProofLang) -> Option<String> {
        if !lang.is_english() {
            return None;
        }
        for &(us, uk) in PAIRS {
            let z_variant = us.contains("iz");
            if z_variant && lang == ProofLang::EnGb {
                continue;
            }
            let american = lang == ProofLang::En || lang == ProofLang::EnCa && (z_variant || us.ends_with("yze"));
            let (foreign, wanted) = if american { (uk, us) } else { (us, uk) };
            if let Some(suffix) = lower.strip_prefix(foreign)
                && matches!(suffix, "" | "s" | "'s" | "ed" | "ing" | "d" | "ful" | "less" | "able" | "al" | "ally" | "ly")
            {
                return Some(format!("{wanted}{suffix}"));
            }
            if let (Some(base), Some(result)) = (foreign.strip_suffix('e'), wanted.strip_suffix('e'))
                && let Some(ending) = lower.strip_prefix(base)
                && matches!(ending, "ing" | "ation" | "ations")
            {
                return Some(format!("{result}{ending}"));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sorted_vocabulary_and_inflection() {
        let base = BASE.as_ref().expect("valid built-in vocabulary");
        assert!(base.ends.len() > 150_000);
        assert!((1..base.ends.len()).all(|i| base.word(i - 1) < base.word(i)));
        for w in ["hello", "world", "documents", "workflows", "calling", "reopened", "accessible", "stopped"] {
            assert!(inflected(w, root), "{w}");
        }
        assert!(!root("helo"));
        assert_eq!(break_mask("computer"), Some((1 << 3) | (1 << 6)));
        assert_eq!(break_mask("hyphenation"), Some((1 << 2) | (1 << 6) | (1 << 7)));
        assert!(break_mask(base.word(base.ends.len() - 1)).is_some());
    }
}
