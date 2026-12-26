//! Liang's odd/even break priorities in a shared prefix tree.

use std::collections::HashMap;

pub const DOT: char = '.';
pub const MAX_PATTERN_LEN: usize = 20;
const MAX_NODES: usize = 2_000_000;
const MAX_EXCEPTION_BYTES: usize = 64 << 20;
const NO_SCORE: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub struct Alphabet {
    ascii: [u8; 128],
    letters: Vec<char>,
    wide: HashMap<char, u8>,
}

impl Default for Alphabet {
    fn default() -> Self {
        let mut ascii = [0; 128];
        ascii[DOT as usize] = 1;
        Self { ascii, letters: vec!['\0', DOT], wide: HashMap::new() }
    }
}

impl Alphabet {
    pub fn code(&self, ch: char) -> u8 {
        if ch.is_ascii() { self.ascii[ch as usize] } else { self.wide.get(&ch).copied().unwrap_or(0) }
    }

    pub fn intern(&mut self, ch: char) -> Option<u8> {
        let existing = self.code(ch);
        if existing != 0 {
            return Some(existing);
        }
        if self.letters.len() == 64 {
            return None;
        }
        let code = self.letters.len() as u8;
        self.letters.push(ch);
        if ch.is_ascii() {
            self.ascii[ch as usize] = code;
        } else {
            self.wide.insert(ch, code);
        }
        Some(code)
    }
}

pub type FxHasher = std::collections::hash_map::DefaultHasher;
pub type FxMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<FxHasher>>;

/// Compatibility helper for clients constructing packed pattern tables.
pub fn pack(codes: &[u8]) -> u128 {
    let mut encoded = 0;
    for &code in codes.iter().take(MAX_PATTERN_LEN) {
        encoded = (encoded << 6) | u128::from(code & 63);
    }
    encoded | ((codes.len().min(MAX_PATTERN_LEN) as u128) << 120)
}

/// Raise the boundary scores contributed by windows in a packed pattern table.
pub fn apply(map: &FxMap<u128, Box<[u8]>>, max_len: usize, codes: &[u8], values: &mut [u8]) {
    for start in 0..codes.len() {
        for width in 1..=(codes.len() - start).min(max_len).min(MAX_PATTERN_LEN) {
            if let Some(row) = map.get(&pack(&codes[start..start + width]))
                && let Some(out) = values.get_mut(start..)
            {
                for (out, &score) in out.iter_mut().zip(row.iter()) {
                    *out = (*out).max(score);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    child: u32,
    sibling: u32,
    scores: u32,
    letter: u8,
}

impl Default for Node {
    fn default() -> Self {
        Self { child: 0, sibling: 0, scores: NO_SCORE, letter: 0 }
    }
}

/// Compiled patterns and explicit word exceptions.
#[derive(Clone, Debug)]
pub struct Patterns {
    alphabet: Alphabet,
    roots: [u32; 64],
    nodes: Vec<Node>,
    scores: Vec<u8>,
    exceptions: HashMap<String, Box<[usize]>>,
    exception_bytes: usize,
    count: usize,
    limit_exceeded: bool,
}

impl Default for Patterns {
    fn default() -> Self {
        Self {
            alphabet: Alphabet::default(),
            roots: [0; 64],
            nodes: vec![Node::default()],
            scores: Vec::new(),
            exceptions: HashMap::new(),
            exception_bytes: 0,
            count: 0,
            limit_exceeded: false,
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Section {
    #[default]
    Patterns,
    Exceptions,
    Ignore,
}

impl Patterns {
    /// Accept plain tokens and TeX patterns or exception groups. Ignore comments and other commands.
    pub fn parse(text: &str) -> Self {
        let mut result = Self::default();
        let mut section = Section::Patterns;
        let mut pending = None;
        let mut depth = 0usize;
        for line in text.lines() {
            let line = line.trim_start();
            if line.starts_with('#') {
                continue;
            }
            let line = line.split_once('%').map_or(line, |(content, _)| content);
            let mut start = None;
            for (index, ch) in line.char_indices().chain(std::iter::once((line.len(), ' '))) {
                if !ch.is_whitespace() && !matches!(ch, '{' | '}') {
                    start.get_or_insert(index);
                    continue;
                }
                if let Some(start) = start.take()
                    && !matches!(section, Section::Ignore)
                {
                    let token = &line[start..index];
                    if let Some(command) = token.strip_prefix('\\') {
                        pending = Some(match command {
                            "patterns" => Section::Patterns,
                            "hyphenation" => Section::Exceptions,
                            _ => Section::Ignore,
                        });
                    } else {
                        // The plain-token format also accepts a section directive without braces.
                        if let Some(next @ (Section::Patterns | Section::Exceptions)) = pending.take() {
                            section = next;
                        }
                        if matches!(section, Section::Exceptions) || token.contains('-') {
                            result.insert_exception(token);
                        } else {
                            result.insert(token);
                        }
                    }
                }
                match ch {
                    '{' => {
                        if let Some(next) = pending.take() {
                            section = next;
                        }
                        depth += 1;
                    }
                    '}' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            section = Section::Patterns;
                            pending = None;
                        }
                    }
                    _ => {}
                }
            }
        }
        // An over-budget pack must not silently replace a complete pattern set.
        if result.limit_exceeded { Self::default() } else { result }
    }

    pub fn insert(&mut self, pattern: &str) -> bool {
        let mut weights = [0u8; MAX_PATTERN_LEN + 1];
        let mut letters = [0u8; MAX_PATTERN_LEN];
        let mut width = 0;
        for ch in pattern.chars() {
            if let Some(number) = ch.to_digit(10) {
                weights[width] = number as u8;
            } else {
                if width == MAX_PATTERN_LEN {
                    return false;
                }
                let Some(code) = self.alphabet.intern(ch) else { return false };
                letters[width] = code;
                width += 1;
            }
        }
        if width == 0 {
            return false;
        }
        let first = usize::from(letters[0]);
        let mut node = self.roots[first];
        if node == 0 {
            let Some(root) = self.new_node(letters[0], 0) else { return false };
            self.roots[first] = root;
            node = root;
        }
        for &letter in &letters[1..width] {
            let next = self.find_child(node, letter);
            if next != 0 {
                node = next;
            } else {
                let head = self.nodes[node as usize].child;
                let Some(child) = self.new_node(letter, head) else { return false };
                self.nodes[node as usize].child = child;
                node = child;
            }
        }
        let end = &mut self.nodes[node as usize];
        if end.scores == NO_SCORE {
            end.scores = self.scores.len() as u32;
            self.scores.extend_from_slice(&weights[..=width]);
            self.count += 1;
        } else {
            let start = end.scores as usize;
            self.scores[start..=start + width].copy_from_slice(&weights[..=width]);
        }
        true
    }

    fn new_node(&mut self, letter: u8, sibling: u32) -> Option<u32> {
        if self.nodes.len() == MAX_NODES {
            self.limit_exceeded = true;
            return None;
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(Node { letter, sibling, ..Node::default() });
        Some(id)
    }

    fn find_child(&self, parent: u32, letter: u8) -> u32 {
        let mut child = self.nodes[parent as usize].child;
        while child != 0 {
            let node = self.nodes[child as usize];
            if node.letter == letter {
                return child;
            }
            child = node.sibling;
        }
        0
    }

    pub fn insert_exception(&mut self, written: &str) {
        // Bound the expansion of both the lowercase spelling and dense break markup.
        let markers = written.bytes().filter(|&ch| ch == b'-').count();
        if written.len().saturating_mul(3).saturating_add(markers.saturating_mul(size_of::<usize>())) > MAX_EXCEPTION_BYTES {
            self.limit_exceeded = true;
            return;
        }
        let mut word = String::new();
        let mut offsets = Vec::new();
        let mut length = 0;
        for ch in written.chars() {
            if ch == '-' {
                if length != 0 && offsets.last() != Some(&length) {
                    offsets.push(length);
                }
            } else {
                word.extend(ch.to_lowercase());
                length += 1;
            }
        }
        offsets.retain(|&i| i < length);
        if word.is_empty() {
            return;
        }
        let payload = |name: &String, breaks: &[usize]| name.capacity() + size_of_val(breaks);
        let replaced = self.exceptions.get_key_value(&word);
        let removed = replaced.map_or(0, |(name, breaks)| payload(name, breaks));
        let total = self.exception_bytes.saturating_sub(removed).saturating_add(payload(&word, &offsets));
        let entries = self.exceptions.len() + usize::from(replaced.is_none());
        if total.saturating_add(entries.saturating_mul(size_of::<(String, Box<[usize]>)>())) <= MAX_EXCEPTION_BYTES {
            // Replace the owned key too so the charged capacity matches actual storage.
            self.exceptions.remove(&word);
            self.exceptions.insert(word, offsets.into_boxed_slice());
            self.exception_bytes = total;
        } else {
            self.limit_exceeded = true;
        }
    }

    pub fn exception(&self, word: &str) -> Option<&[usize]> {
        self.exceptions.get(word).map(Box::as_ref)
    }

    pub fn exception_count(&self) -> usize {
        self.exceptions.len()
    }

    pub fn add_letters(&mut self, letters: impl IntoIterator<Item = char>) {
        for ch in letters {
            self.alphabet.intern(ch);
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0 && self.exceptions.is_empty()
    }

    pub(super) fn has_patterns(&self) -> bool {
        self.count != 0
    }

    pub fn estimated_bytes(&self) -> usize {
        size_of::<Self>()
            + self.nodes.capacity() * size_of::<Node>()
            + self.scores.capacity()
            + self.exceptions.capacity() * size_of::<(String, Box<[usize]>)>()
            + self.exception_bytes
    }

    pub fn fits(&self, word: &[char]) -> bool {
        word.iter().all(|&ch| self.alphabet.code(ch) != 0)
    }

    pub fn values(&self, word: &[char]) -> Option<Vec<u8>> {
        let mut codes = Vec::with_capacity(word.len() + 2);
        codes.push(1);
        for &ch in word {
            let code = self.alphabet.code(ch);
            if code == 0 {
                return None;
            }
            codes.push(code);
        }
        codes.push(1);
        let mut values = vec![0; codes.len() + 1];
        for start in 0..codes.len() {
            let mut node = self.roots[codes[start] as usize];
            let mut width = 1;
            while node != 0 {
                let scores = self.nodes[node as usize].scores;
                if scores != NO_SCORE {
                    let scores = scores as usize;
                    for (boundary, &priority) in values[start..=start + width].iter_mut().zip(&self.scores[scores..=scores + width]) {
                        *boundary = (*boundary).max(priority);
                    }
                }
                let Some(&next) = codes.get(start + width) else { break };
                width += 1;
                node = self.find_child(node, next);
            }
        }
        values.truncate(word.len() + 2);
        values.remove(0);
        Some(values)
    }

    pub fn points(&self, word: &[char]) -> Option<Vec<usize>> {
        let scores = self.values(word)?;
        Some((1..word.len()).filter(|&offset| scores[offset] % 2 != 0).collect())
    }

    pub fn breaks(&self, word: &[char]) -> Option<Vec<usize>> {
        self.points(word)
    }

    pub fn to_tex(&self) -> Vec<String> {
        fn walk(tree: &Patterns, node: u32, prefix: &mut Vec<char>, entries: &mut Vec<String>) {
            let n = tree.nodes[node as usize];
            prefix.push(tree.alphabet.letters[n.letter as usize]);
            if n.scores != NO_SCORE {
                let mut token = String::new();
                let start = n.scores as usize;
                for (index, &score) in tree.scores[start..=start + prefix.len()].iter().enumerate() {
                    if score != 0 {
                        token.push(char::from(b'0' + score));
                    }
                    if let Some(&ch) = prefix.get(index) {
                        token.push(ch);
                    }
                }
                entries.push(token);
            }
            let mut child = n.child;
            while child != 0 {
                walk(tree, child, prefix, entries);
                child = tree.nodes[child as usize].sibling;
            }
            prefix.pop();
        }
        let mut entries = Vec::new();
        for root in self.roots.into_iter().filter(|root| *root != 0) {
            walk(self, root, &mut Vec::new(), &mut entries);
        }
        entries.sort_by_cached_key(|entry| entry.chars().filter(|ch| !ch.is_ascii_digit()).collect::<String>());
        entries
    }
}
