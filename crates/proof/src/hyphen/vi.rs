//! Vietnamese orthographic markers used by automatic proofing.

fn combining(ch: char) -> bool {
    ('\u{0300}'..='\u{036f}').contains(&ch)
}

pub fn is_vietnamese_word(word: &str) -> bool {
    let mut recent_mark = false;
    for ch in word.chars() {
        let mark = combining(ch);
        if (recent_mark && mark) || ('\u{1ea0}'..='\u{1ef9}').contains(&ch) || "ƠơƯưĨĩŨũ\u{0309}\u{031b}\u{0323}".contains(ch) {
            return true;
        }
        recent_mark = mark;
    }
    false
}

pub fn looks_vietnamese(text: &str) -> bool {
    let mut marked = 0usize;
    let mut count = 0usize;
    for word in text.split(|ch: char| !ch.is_alphanumeric() && !combining(ch)).filter(|word| !word.is_empty()) {
        count += 1;
        marked += usize::from(is_vietnamese_word(word));
    }
    marked != 0 && (count <= 3 || marked >= 2) && marked.saturating_mul(6) >= count
}
