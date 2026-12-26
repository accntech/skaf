//! Compact exception lists, including existing front-coded dictionaries.

const MAGIC: &[u8] = b"DCHYPH1\n";
const MAX_BYTES: usize = 64 << 20;
const MAX_ENTRIES: usize = 4_000_000;

#[derive(Clone, Debug, Default)]
pub struct Dictionary {
    text: String,
    entries: Vec<(usize, u64)>,
}

impl Dictionary {
    pub fn from_entries(mut words: Vec<(String, u64)>) -> Self {
        words.sort_by(|a, b| a.0.cmp(&b.0));
        words.dedup_by(|later, before| later.0 == before.0);
        let mut output = Self::default();
        for (word, mask) in words.into_iter().take(MAX_ENTRIES) {
            if output.text.len().saturating_add(word.len()) > MAX_BYTES {
                break;
            }
            output.entries.push((output.text.len(), mask));
            output.text.push_str(&word);
        }
        output
    }

    fn entry(&self, index: usize) -> (&str, u64) {
        let (start, mask) = self.entries[index];
        let end = self.entries.get(index + 1).map_or(self.text.len(), |&(end, _)| end);
        (&self.text[start..end], mask)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, word: &str) -> Option<u64> {
        let mut range = 0..self.len();
        while range.start < range.end {
            let middle = range.start + (range.end - range.start) / 2;
            let (item, mask) = self.entry(middle);
            match item.cmp(word) {
                std::cmp::Ordering::Equal => return Some(mask),
                std::cmp::Ordering::Less => range.start = middle + 1,
                std::cmp::Ordering::Greater => range.end = middle,
            }
        }
        None
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, u64)> + '_ {
        (0..self.len()).map(|index| self.entry(index))
    }

    /// Encode the dictionary as raw-deflate front-coded records.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut data = MAGIC.to_vec();
        let mut previous = String::new();
        for (word, mask) in self.iter() {
            let current = hyphenated(word, mask);
            let prefix = previous.bytes().zip(current.bytes()).take(255).take_while(|(a, b)| a == b).count();
            data.push(prefix as u8);
            data.extend_from_slice(&current.as_bytes()[prefix..]);
            data.push(b'\n');
            previous = current;
        }
        miniz_oxide::deflate::compress_to_vec(&data, 6)
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, String> {
        let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(data, MAX_BYTES)
            .map_err(|_| "invalid compressed hyphenation dictionary".to_string())?;
        let mut payload = raw.strip_prefix(MAGIC).ok_or_else(|| "unrecognized hyphenation dictionary".to_string())?;
        let mut previous = Vec::new();
        let mut dictionary = Self::default();
        while let Some((&prefix, rest)) = payload.split_first() {
            let prefix = usize::from(prefix);
            if prefix > previous.len() {
                return Err("invalid hyphenation dictionary prefix".into());
            }
            let line_end = rest.iter().position(|&byte| byte == b'\n').ok_or_else(|| "truncated hyphenation dictionary entry".to_string())?;
            previous.truncate(prefix);
            previous.extend_from_slice(&rest[..line_end]);
            let record = std::str::from_utf8(&previous).map_err(|_| "invalid dictionary spelling".to_string())?;
            let (word, mask) = parse_hyphenated(record);
            if dictionary.len() == MAX_ENTRIES || dictionary.text.len().saturating_add(word.len()) > MAX_BYTES {
                return Err("hyphenation dictionary: too large".into());
            }
            dictionary.entries.push((dictionary.text.len(), mask));
            dictionary.text.push_str(&word);
            payload = &rest[line_end + 1..];
        }
        Ok(dictionary)
    }

    /// Public-domain Moby lists use line-separated words with middle-dot or bullet breaks.
    pub(crate) fn from_text(data: &[u8]) -> Self {
        if data.len() > MAX_BYTES {
            return Self::default();
        }
        let mut words = Vec::new();
        let mut stored = 0usize;
        for row in data.split(|byte| matches!(byte, b'\n' | b'\r')) {
            if words.len() == MAX_ENTRIES {
                break;
            }
            if row.is_empty() || row.len() > 256 {
                continue;
            }
            let spelling = String::from_utf8_lossy(row);
            let line = spelling.trim();
            if line.starts_with('#') || line.starts_with('%') {
                continue;
            }
            let converted = if line.contains('\u{fffd}') {
                row.iter().map(|&byte| if matches!(byte, 0xa5 | 0xb7 | 0xad) { '-' } else { char::from(byte) }).collect()
            } else {
                line.replace(['·', '•', '\u{ad}'], "-")
            };
            if converted.chars().all(|ch| ch.is_alphabetic() || matches!(ch, '-' | '\'' | '’')) {
                let entry = parse_hyphenated(&converted.to_lowercase());
                stored = stored.saturating_add(entry.0.len());
                if stored > MAX_BYTES {
                    break;
                }
                words.push(entry);
            }
        }
        Self::from_entries(words)
    }
}

pub fn hyphenated(word: &str, mask: u64) -> String {
    let mut output = String::new();
    for (index, ch) in word.chars().enumerate() {
        if mask.checked_shr(index as u32).is_some_and(|value| value & 1 == 1) {
            output.push('-');
        }
        output.push(ch);
    }
    output
}

pub fn parse_hyphenated(word: &str) -> (String, u64) {
    let mut plain = String::new();
    let mut mask = 0;
    let mut position = 0;
    for ch in word.chars() {
        if ch == '-' {
            mask |= 1u64.checked_shl(position).unwrap_or_default();
        } else {
            plain.push(ch);
            position += 1;
        }
    }
    (plain, mask)
}
