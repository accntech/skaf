//! Custom CMap resources follow Adobe Technical Note 5014.
//! https://adobe-type-tools.github.io/font-tech-notes/pdfs/5014.CIDFont_Spec.pdf
//! The predefined map names and Adobe binary resources come from Hayro.

use hayro_postscript::{Object, Scanner};

pub use adobe_assets::{
    BfString, CMapName, CharacterCollection, Cid, CidFamily, CidRange, Metadata, WritingMode,
    load_embedded,
};

const MAX_BYTES: usize = 32 << 20;
const MAX_DEPTH: usize = 16;
const MAX_ENTRIES: usize = 1_000_000;
const MAX_SKIPS: usize = 1024;

#[derive(Clone, Copy)]
struct Span {
    low: u32,
    high: u32,
}

#[derive(Clone, Copy)]
struct CidEntry {
    input: Span,
    first: Cid,
}

#[derive(Clone)]
struct UnicodeEntry {
    input: Span,
    width: usize,
    units: Vec<u16>,
}

impl UnicodeEntry {
    fn text(&self, code: u32) -> Option<BfString> {
        let offset = u16::try_from(code.checked_sub(self.input.low)?).ok()?;
        let (&last, prefix) = self.units.split_last()?;
        let tail = last.checked_add(offset)?;
        let mut chars = char::decode_utf16(prefix.iter().copied().chain([tail]));
        let first = chars.next()?.ok()?;
        let Some(second) = chars.next() else {
            return Some(BfString::Char(first));
        };
        let mut result = String::from(first);
        result.push(second.ok()?);
        for ch in chars {
            result.push(ch.ok()?);
        }
        Some(BfString::String(result))
    }
}

#[derive(Default, Clone)]
struct TextMap {
    codespaces: [Vec<Span>; 4],
    cids: [Vec<CidEntry>; 4],
    missing: [Vec<CidEntry>; 4],
    unicode: Vec<UnicodeEntry>,
    base: Option<Box<CMap>>,
}

#[derive(Clone)]
struct BinaryMap {
    local: adobe_assets::CMap,
    codespaces: [Vec<Span>; 4],
    base: Option<Box<CMap>>,
}

#[derive(Clone)]
enum Mapping {
    Standard(Box<BinaryMap>),
    Custom(Box<TextMap>),
}

#[derive(Clone)]
pub struct CMap {
    metadata: Metadata,
    mapping: Mapping,
}

impl core::fmt::Debug for CMap {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CMap")
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

fn find<T>(items: &[T], code: u32, span: impl Fn(&T) -> Span) -> Option<&T> {
    let index = items
        .binary_search_by(|item| {
            let entry = span(item);
            if code < entry.low {
                core::cmp::Ordering::Greater
            } else if code > entry.high {
                core::cmp::Ordering::Less
            } else {
                core::cmp::Ordering::Equal
            }
        })
        .ok()?;
    items.get(index)
}

impl CMap {
    pub fn parse<'a>(
        data: &[u8],
        get_cmap: impl Fn(CMapName<'_>) -> Option<&'a [u8]> + Clone + 'a,
    ) -> Option<Self> {
        let mut budget = MAX_BYTES;
        parse_map(
            data,
            &get_cmap,
            &mut Vec::with_capacity(MAX_DEPTH),
            &mut budget,
        )
    }

    pub fn identity_h() -> Self {
        Self::standard(adobe_assets::CMap::identity_h())
    }

    pub fn identity_v() -> Self {
        Self::standard(adobe_assets::CMap::identity_v())
    }

    fn standard(local: adobe_assets::CMap) -> Self {
        Self::binary(local, Default::default(), None)
    }

    fn binary(
        local: adobe_assets::CMap,
        codespaces: [Vec<Span>; 4],
        base: Option<Box<CMap>>,
    ) -> Self {
        Self {
            metadata: local.metadata().clone(),
            mapping: Mapping::Standard(Box::new(BinaryMap {
                local,
                codespaces,
                base,
            })),
        }
    }

    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    pub fn lookup_cid_code(&self, code: u32, byte_len: u8) -> Option<Cid> {
        let idx = usize::from(byte_len.checked_sub(1)?);
        let Mapping::Custom(map) = &self.mapping else {
            return match &self.mapping {
                Mapping::Standard(map) => map
                    .local
                    .lookup_cid_code(code, byte_len)
                    .or_else(|| map.base.as_ref()?.lookup_cid_code(code, byte_len)),
                _ => None,
            };
        };
        if let Some(entry) = find(map.cids.get(idx)?, code, |entry| entry.input) {
            return entry.first.checked_add(code - entry.input.low);
        }
        if let Some(entry) = find(map.missing.get(idx)?, code, |entry| entry.input) {
            return Some(entry.first);
        }
        if let Some(entry) = find(&map.unicode, code, |entry| entry.input)
            && self.codespace(code, idx).unwrap_or(entry.width == idx + 1)
            && let Some(BfString::Char(ch)) = entry.text(code)
        {
            return Some(ch.into());
        }
        map.base.as_ref()?.lookup_cid_code(code, byte_len)
    }

    fn codespace(&self, code: u32, idx: usize) -> Option<bool> {
        let (codespaces, base) = match &self.mapping {
            Mapping::Custom(map) => (&map.codespaces, &map.base),
            Mapping::Standard(map) => (&map.codespaces, &map.base),
        };
        if codespaces.iter().all(Vec::is_empty) {
            return base.as_ref()?.codespace(code, idx);
        }
        let significant = 4 - (idx + 1);
        let bytes = code.to_be_bytes();
        Some(codespaces[idx].iter().any(|range| {
            let (low, high) = (range.low.to_be_bytes(), range.high.to_be_bytes());
            (significant..4).all(|offset| (low[offset]..=high[offset]).contains(&bytes[offset]))
        }))
    }

    pub fn lookup_bf_string(&self, code: u32) -> Option<BfString> {
        match &self.mapping {
            Mapping::Standard(map) => map
                .local
                .lookup_bf_string(code)
                .or_else(|| map.base.as_ref()?.lookup_bf_string(code)),
            Mapping::Custom(map) => {
                if let Some(entry) = find(&map.unicode, code, |entry| entry.input) {
                    entry.text(code)
                } else {
                    map.base.as_ref()?.lookup_bf_string(code)
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Group {
    Space,
    CidChar,
    CidRange,
    NotDefChar,
    NotDefRange,
    BfChar,
    BfRange,
}

impl Group {
    fn from_operator(s: &str) -> Option<Self> {
        match s {
            "begincodespacerange" => Some(Self::Space),
            "begincidchar" => Some(Self::CidChar),
            "begincidrange" => Some(Self::CidRange),
            "beginnotdefchar" => Some(Self::NotDefChar),
            "beginnotdefrange" => Some(Self::NotDefRange),
            "beginbfchar" => Some(Self::BfChar),
            "beginbfrange" => Some(Self::BfRange),
            _ => None,
        }
    }

    fn end(self) -> &'static str {
        match self {
            Self::Space => "endcodespacerange",
            Self::CidChar => "endcidchar",
            Self::CidRange => "endcidrange",
            Self::NotDefChar => "endnotdefchar",
            Self::NotDefRange => "endnotdefrange",
            Self::BfChar => "endbfchar",
            Self::BfRange => "endbfrange",
        }
    }

    fn has_end_code(self) -> bool {
        matches!(
            self,
            Self::Space | Self::CidRange | Self::NotDefRange | Self::BfRange
        )
    }
}

fn code(obj: Object<'_>) -> Option<(u32, usize)> {
    let Object::String(value) = obj else {
        return None;
    };
    let mut buffer = Vec::new();
    value.decode_into(&mut buffer).ok()?;
    if buffer.is_empty() || buffer.len() > 4 {
        return None;
    }
    let n = buffer
        .iter()
        .fold(0_u32, |code, byte| (code << 8) | u32::from(*byte));
    Some((n, buffer.len()))
}

fn units(obj: Object<'_>) -> Option<Vec<u16>> {
    let Object::String(text) = obj else {
        return None;
    };
    let bytes = text.decode().ok()?;
    if bytes.is_empty() {
        return None;
    }
    let split = bytes.len() & 1;
    let mut units = Vec::with_capacity(bytes.len().div_ceil(2));
    if split != 0 {
        units.push(u16::from(bytes[0]));
    }
    units.extend(
        bytes[split..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes),
    );
    Some(units)
}

fn int(obj: Object<'_>) -> Option<i32> {
    if let Object::Number(number) = obj {
        Some(number.as_i32())
    } else {
        None
    }
}

fn text(obj: Object<'_>) -> Option<Vec<u8>> {
    match obj {
        Object::Name(name) => name.decode().ok(),
        Object::String(string) => string.decode().ok(),
        _ => None,
    }
}

fn is_operator(obj: Object<'_>, name: &str) -> bool {
    matches!(obj, Object::Name(token) if !token.is_literal() && token.as_str() == Some(name))
}

struct Parser<'a> {
    scanner: Scanner<'a>,
    slots: usize,
    damaged: bool,
    skipped: usize,
    map: TextMap,
}

impl<'a> Parser<'a> {
    fn next(&mut self) -> Option<Object<'a>> {
        while self.skipped <= MAX_SKIPS && !self.scanner.at_end() {
            match self.scanner.parse_object_or_skip() {
                Ok(object) => return Some(object),
                Err(_) => {
                    self.damaged = true;
                    self.skipped += 1;
                    if self.skipped > MAX_SKIPS {
                        return None;
                    }
                }
            }
        }
        None
    }

    fn allowance(&mut self) -> Option<()> {
        self.slots = self.slots.checked_sub(1)?;
        Some(())
    }

    fn group(&mut self, group: Group) -> Option<()> {
        loop {
            let Some(start) = self.next() else {
                self.damaged = true;
                return Some(());
            };
            if is_operator(start, group.end()) {
                return Some(());
            }
            let end = if group.has_end_code() {
                self.next()
            } else {
                Some(start)
            };
            let destination = if matches!(group, Group::Space) {
                Some(start)
            } else {
                self.next()
            };
            let (Some(end), Some(destination)) = (end, destination) else {
                self.damaged = true;
                return Some(());
            };
            if is_operator(end, group.end()) || is_operator(destination, group.end()) {
                self.damaged = true;
                return Some(());
            }
            let (Some((low, width)), Some((high, end_width))) = (code(start), code(end)) else {
                continue;
            };
            if low > high || width != end_width {
                continue;
            }
            self.allowance()?;
            let input = Span { low, high };
            match group {
                Group::Space => self.map.codespaces[width - 1].push(input),
                Group::CidRange | Group::CidChar | Group::NotDefChar | Group::NotDefRange => {
                    let Some(first) = int(destination).and_then(|n| u32::try_from(n).ok()) else {
                        continue;
                    };
                    let missing = matches!(group, Group::NotDefChar | Group::NotDefRange);
                    let table = if missing {
                        &mut self.map.missing
                    } else {
                        &mut self.map.cids
                    };
                    table[width - 1].push(CidEntry { input, first });
                }
                Group::BfRange | Group::BfChar => match destination {
                    Object::Array(values) if matches!(group, Group::BfRange) => {
                        let mut values = values.objects();
                        for code in low..=high {
                            if values.at_end() {
                                break;
                            }
                            self.allowance()?;
                            if let Some(units) = values.parse_object_or_skip().ok().and_then(units)
                            {
                                self.map.unicode.push(UnicodeEntry {
                                    input: Span {
                                        low: code,
                                        high: code,
                                    },
                                    width,
                                    units,
                                });
                            }
                        }
                    }
                    scalar => {
                        if let Some(units) = units(scalar) {
                            self.map.unicode.push(UnicodeEntry {
                                input,
                                width,
                                units,
                            });
                        }
                    }
                },
            }
        }
    }
}

fn parse_map<'a>(
    data: &[u8],
    resolver: &(impl Fn(CMapName<'_>) -> Option<&'a [u8]> + Clone + 'a),
    trail: &mut Vec<(*const u8, usize)>,
    byte_budget: &mut usize,
) -> Option<CMap> {
    let identity = (data.as_ptr(), data.len());
    if trail.len() == MAX_DEPTH || trail.contains(&identity) {
        return None;
    }
    *byte_budget = byte_budget.checked_sub(data.len())?;
    trail.push(identity);
    let result = if data.starts_with(b"bcmap") {
        parse_binary(data, resolver, trail, byte_budget)
    } else {
        parse_text(data, resolver, trail, byte_budget)
    };
    trail.pop();
    result
}

// Hayro's embedded format prefixes every segment with a tag and a length that includes
// the segment header. Keep map payloads with Hayro. We handle the two metadata segments
// that establish lookup width and inheritance, so a binary base and a textual child use
// the same limits and precedence.
fn parse_binary<'a>(
    data: &[u8],
    resolver: &(impl Fn(CMapName<'_>) -> Option<&'a [u8]> + Clone + 'a),
    trail: &mut Vec<(*const u8, usize)>,
    byte_budget: &mut usize,
) -> Option<CMap> {
    const HEADER: usize = 10;
    const USE_CMAP: u8 = 9;
    const CODE_SPACE: u8 = 12;
    if *data.get(5)? != 1 {
        return None;
    }
    let length = u32::from_be_bytes(data.get(6..HEADER)?.try_into().ok()?) as usize;
    let mut rest = data.get(HEADER..length)?;
    let mut spaces: [Vec<Span>; 4] = Default::default();
    let mut base = None;
    let mut local = None::<Vec<u8>>;
    while !rest.is_empty() {
        let len = u32::from_be_bytes(rest.get(1..5)?.try_into().ok()?) as usize;
        let (segment, tail) = rest.split_at_checked(len)?;
        let payload = segment.get(5..)?;
        if segment[0] == USE_CMAP {
            let nested = resolver(CMapName::from_bytes(payload))?;
            base = Some(Box::new(parse_map(nested, resolver, trail, byte_budget)?));
            local.get_or_insert_with(|| data[..length - rest.len()].to_vec());
        } else {
            if segment[0] == CODE_SPACE {
                let mut payload = payload;
                let (&count, remaining) = payload.split_first()?;
                payload = remaining;
                for _ in 0..count {
                    let (&width, remaining) = payload.split_first()?;
                    let width = usize::from(width);
                    if !(1..=4).contains(&width) {
                        return None;
                    }
                    let (bounds, tail) = remaining.split_at_checked(width * 2)?;
                    let code = |bytes: &[u8]| {
                        bytes
                            .iter()
                            .fold(0_u32, |value, byte| (value << 8) | u32::from(*byte))
                    };
                    spaces[width - 1].push(Span {
                        low: code(&bounds[..width]),
                        high: code(&bounds[width..]),
                    });
                    payload = tail;
                }
            }
            if let Some(local) = local.as_mut() {
                local.extend_from_slice(segment);
            }
        }
        rest = tail;
    }
    if let Some(local) = local.as_mut() {
        let bytes = u32::try_from(local.len()).ok()?.to_be_bytes();
        local[6..HEADER].copy_from_slice(&bytes);
    }
    let payload = local.as_deref().unwrap_or(data);
    let local = adobe_assets::CMap::parse(payload, |_| None)?;
    Some(CMap::binary(local, spaces, base))
}

fn parse_text<'a>(
    data: &[u8],
    resolver: &(impl Fn(CMapName<'_>) -> Option<&'a [u8]> + Clone + 'a),
    trail: &mut Vec<(*const u8, usize)>,
    byte_budget: &mut usize,
) -> Option<CMap> {
    let mut parser = Parser {
        scanner: Scanner::new(data),
        slots: MAX_ENTRIES,
        damaged: false,
        skipped: 0,
        map: TextMap::default(),
    };
    let mut meta = Metadata {
        character_collection: None,
        name: None,
        writing_mode: None,
    };
    let (mut registry, mut ordering, mut supplement, mut last_name) = (None, None, None, None);
    while let Some(token) = parser.next() {
        let Object::Name(name) = token else {
            continue;
        };
        if name.is_literal() {
            match name.as_str() {
                Some("Registry") => registry = parser.next().and_then(text),
                Some("Ordering") => ordering = parser.next().and_then(text),
                Some("Supplement") => supplement = parser.next().and_then(int),
                Some("CMapName") => {
                    meta.name = parser.next().and_then(|obj| match obj {
                        Object::Name(n) => n.decode().ok(),
                        _ => None,
                    });
                }
                Some("WMode") => {
                    meta.writing_mode = match parser.next().and_then(int) {
                        Some(0) => Some(WritingMode::Horizontal),
                        Some(1) => Some(WritingMode::Vertical),
                        _ => None,
                    }
                }
                _ => last_name = name.decode().ok(),
            }
            continue;
        }
        if let Some(group) = name.as_str().and_then(Group::from_operator) {
            parser.group(group)?;
        } else if name.as_str() == Some("usecmap") {
            let base = last_name
                .as_deref()
                .map(CMapName::from_bytes)
                .and_then(resolver)
                .and_then(|bytes| parse_map(bytes, resolver, trail, byte_budget));
            if let Some(base) = base {
                parser.map.base = Some(Box::new(base));
            } else {
                parser.damaged = true;
            }
        }
    }
    let mut map = parser.map;
    let has_values = !map.unicode.is_empty()
        || map
            .cids
            .iter()
            .chain(&map.missing)
            .any(|entries| !entries.is_empty());
    if parser.damaged && !has_values && map.base.is_none() {
        return None;
    }
    if let (Some(registry), Some(ordering), Some(supplement)) = (registry, ordering, supplement) {
        meta.character_collection = Some(CharacterCollection {
            family: CidFamily::from_registry_ordering(&registry, &ordering),
            supplement,
        });
    }
    for entries in map.cids.iter_mut().chain(&mut map.missing) {
        entries.sort_by_key(|entry| entry.input.low);
    }
    map.unicode.sort_by_key(|entry| entry.input.low);
    Some(CMap {
        metadata: meta,
        mapping: Mapping::Custom(Box::new(map)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_sensitive_cid_and_unicode_lookup() {
        let data = b"
            /CIDSystemInfo << /Registry (Adobe) /Ordering /Japan1 /Supplement 5 >> def
            /CMapName /SkafProof def /WMode 1 def
            2 begincodespacerange <00> <7f> <8140> <82fe> endcodespacerange
            1 begincidrange <40> <43> 1400 endcidrange
            1 beginnotdefrange <45> <47> 7 endnotdefrange
            3 beginbfchar <8142> <0042> <8220> <0041> <10> <D83DDE80> endbfchar
            1 beginbfrange <20> <21> [<00660069> <0066>] endbfrange
        ";
        let cmap = CMap::parse(data, |_| None).unwrap();
        assert_eq!(cmap.metadata().writing_mode, Some(WritingMode::Vertical));
        assert_eq!(
            cmap.metadata().character_collection,
            Some(CharacterCollection {
                family: CidFamily::AdobeJapan1,
                supplement: 5
            })
        );
        assert_eq!(cmap.lookup_cid_code(0x42, 1), Some(1402));
        assert_eq!(cmap.lookup_cid_code(0x42, 2), None);
        assert_eq!(cmap.lookup_cid_code(0x47, 1), Some(7));
        assert_eq!(cmap.lookup_cid_code(0x8142, 2), Some(0x42));
        assert_eq!(cmap.lookup_cid_code(0x8220, 2), None);
        assert_eq!(cmap.lookup_bf_string(0x10), Some(BfString::Char('🚀')));
        assert_eq!(
            cmap.lookup_bf_string(0x20),
            Some(BfString::String("fi".into()))
        );
    }

    #[test]
    fn inherited_mappings_survive_cycles_and_bad_rows() {
        const BASE: &[u8] =
            b"/Child usecmap 3 beginbfchar bogus <0061> <0042> <0062> <0043> <0063> endbfchar";
        const CHILD: &[u8] = b"/Base usecmap <bad 1 beginbfchar <0042> <0058> endbfchar";
        let data = b"/Base usecmap 1 beginbfchar <41> <0061> endbfchar";
        let resolved = CMap::parse(data, |name| match name.to_bytes() {
            b"Base" => Some(BASE),
            b"Child" => Some(CHILD),
            _ => None,
        })
        .unwrap();
        assert_eq!(resolved.lookup_bf_string(0x41), Some(BfString::Char('a')));
        assert_eq!(resolved.lookup_bf_string(0x42), Some(BfString::Char('b')));
        assert_eq!(resolved.lookup_cid_code(0x42, 1), None);
        assert_eq!(resolved.lookup_cid_code(0x42, 2), Some(0x62));
        assert_eq!(resolved.lookup_bf_string(0x43), Some(BfString::Char('c')));
        assert!(CMap::parse(b"/Unknown usecmap", |_| None).is_none());
        assert!(CMap::parse(b"<04", |_| None).is_none());
    }

    #[cfg(feature = "embed-cmaps")]
    #[test]
    fn predefined_adobe_resources_still_render_and_map() {
        let cmap = CMap::parse(load_embedded(CMapName::H).unwrap(), load_embedded).unwrap();
        assert_eq!(cmap.lookup_cid_code(0x2121, 2), Some(633));
        let cmap = CMap::parse(
            load_embedded(CMapName::AdobeGb1Ucs2).unwrap(),
            load_embedded,
        )
        .unwrap();
        assert_eq!(cmap.lookup_bf_string(0x22), Some(BfString::Char('A')));
        let child = CMap::parse(
            b"/H usecmap 1 begincidchar <2122> 1000 endcidchar",
            load_embedded,
        )
        .unwrap();
        assert_eq!(child.lookup_cid_code(0x2121, 2), Some(633));
        assert_eq!(child.lookup_cid_code(0x2122, 2), Some(1000));
    }
}
