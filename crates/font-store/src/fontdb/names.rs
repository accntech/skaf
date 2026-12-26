//! Resolve display names and aliases while keeping file scans independent
//! of glyph loading. All strings retained from the font have a character cap.
use super::face::{BUNDLED, FALLBACK_FAMILY, FontBytes, FontFace, NEXT_ID};
use super::{Arc, FileRef, Location, MetadataProvider, Ordering, Size, StringId};
use skrifa::{FontRef, raw::TableProvider};
use std::path::PathBuf;

pub(super) const MAX_FAMILY_NAME: usize = 128;
pub(super) const MAX_NAME_CHARS: usize = 128;
const TRANSLATION_LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct LocalName<Text = String> {
    /// BCP 47 language and script supplied by the font.
    pub localized: Translation<Text>,
    /// Name used to select the corresponding family in the catalog.
    pub english: Text,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Translation<T> {
    pub lang: T,
    pub name: T,
}

impl<T> std::ops::Deref for LocalName<T> {
    type Target = Translation<T>;
    fn deref(&self) -> &Self::Target {
        &self.localized
    }
}

impl LocalName<&str> {
    fn available(self, prior: &[LocalName]) -> bool {
        !self.name.is_empty()
            && !self.name.eq_ignore_ascii_case(self.english)
            && !prior.iter().any(|old| old.name == self.name && old.lang.eq_ignore_ascii_case(self.lang))
    }
}

pub(super) fn east_asian_font(font: &FontRef<'_>) -> bool {
    if let Some(bits) = font.os2().ok().and_then(|os| os.ul_code_page_range_1()).filter(|bits| *bits != 0) {
        return bits & 0x003e_0000 != 0;
    }
    let map = font.charmap();
    "中国日".chars().all(|ch| map.map(ch).is_some())
}

fn typical_width(font: &FontRef<'_>, em: f64) -> f64 {
    if !east_asian_font(font)
        && let Ok(metrics) = font.os2()
    {
        let advance = f64::from(metrics.x_avg_char_width());
        if advance > 0. {
            return advance.min(em);
        }
    }
    em * 0.5
}

pub fn name_language_matches(ui: &str, tag: &str) -> bool {
    fn split(s: &str) -> (&str, &str) {
        s.split_once(['_', '-']).unwrap_or((s, ""))
    }
    fn has(rest: &str, tokens: &[&str]) -> bool {
        rest.split(['_', '-']).any(|value| tokens.iter().any(|token| value.eq_ignore_ascii_case(token)))
    }
    let (primary, requested) = split(ui);
    let (actual, available) = split(tag);
    if primary.is_empty() || !primary.eq_ignore_ascii_case(actual) {
        return false;
    }
    if !primary.eq_ignore_ascii_case("zh") {
        return true;
    }
    const TRADITIONAL: &[&str] = &["TW", "MO", "HK", "Hant"];
    has(available, if has(requested, TRADITIONAL) { TRADITIONAL } else { &["SG", "CN", "Hans"] })
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub(super) struct CatalogEntry {
    pub(super) path: PathBuf,
    pub(super) east_asian: bool,
    pub(super) math: bool,
    pub(super) family: String,
    pub(super) legacy: String,
    pub(super) local: Vec<LocalName>,
    pub(super) style: String,
    pub(super) postscript: Option<String>,
    pub(super) full_name: Option<String>,
}

pub(super) fn name(font: &FontRef<'_>, candidates: &[StringId]) -> Option<String> {
    for &key in candidates {
        let Some(record) = font.localized_strings(key).english_or_first() else { continue };
        let label = record.chars().take(MAX_NAME_CHARS).collect::<String>();
        if !label.is_empty() {
            return Some(label);
        }
    }
    None
}

fn local_names(font: &FontRef<'_>, family: &str, legacy: Option<&str>) -> Vec<LocalName> {
    let mut result = vec![];
    let mut collect = |id, base: &str| {
        for value in font.localized_strings(id) {
            if result.len() == TRANSLATION_LIMIT {
                break;
            }
            let Some(tag) = value.language().filter(|tag| !tag.split('-').next().is_some_and(|primary| primary.eq_ignore_ascii_case("en"))) else {
                continue;
            };
            let name: String = value.chars().take(MAX_NAME_CHARS).collect();
            let alias = name.trim();
            let candidate = LocalName { localized: Translation { lang: tag, name: alias }, english: base };
            if candidate.available(&result) {
                let (lang, english) = (tag.to_ascii_lowercase(), base.to_owned());
                let name = if alias.len() == name.len() { name } else { alias.to_owned() };
                result.push(LocalName { localized: Translation { lang, name }, english });
            }
        }
    };
    let modern = StringId::TYPOGRAPHIC_FAMILY_NAME;
    if font.localized_strings(modern).next().is_none() {
        collect(StringId::FAMILY_NAME, family);
    } else {
        collect(modern, family);
        if let Some(old) = legacy {
            collect(StringId::FAMILY_NAME, old);
        }
    }
    result
}

pub(crate) fn face_names(font: &FontRef<'_>) -> Option<(String, String, Option<String>)> {
    let old = name(font, &[StringId::FAMILY_NAME]);
    let display = name(font, &[StringId::TYPOGRAPHIC_FAMILY_NAME]).or_else(|| old.clone())?;
    let styles = [StringId::TYPOGRAPHIC_SUBFAMILY_NAME, StringId::SUBFAMILY_NAME];
    Some((display, name(font, &styles).unwrap_or_else(|| "Regular".into()), old))
}

pub fn legacy_family(family: &str, style: &str) -> String {
    let part_of_name = |text: &&str| !["Italic", "Bold", "Regular", "Oblique", "Normal"].iter().any(|word| word.eq_ignore_ascii_case(text));
    base_style(style).split_whitespace().filter(part_of_name).fold(family.into(), |mut full, token| {
        full.push(' ');
        full.push_str(token);
        full
    })
}

/// A catalog scan needs names and axes only. Stop at the same face budget
/// used by full file loading, including for collections of variable fonts.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_face_names(path: &std::path::Path) -> Vec<Found> {
    let mut output = Vec::new();
    let Some(mut file) = TableReader::open(path) else { return output };
    for ordinal in 0..file.len() {
        let supported = crate::ui_fallback::OUTLINE_TABLES.iter().copied().chain([b"sbix", b"CBDT"]);
        if !supported.into_iter().any(|id| file.locate(ordinal, id).is_some()) {
            continue;
        }
        let mut load = |id| file.locate(ordinal, id).and_then(|address| file.read(address, 1024 * 1024));
        let Some(data) = load(b"name") else {
            continue;
        };
        let mut subset = Vec::with_capacity(3);
        for id in [b"OS/2", b"fvar"] {
            if let Some(raw) = load(id) {
                subset.push((*id, raw));
            }
        }
        subset.push((*b"name", data));
        let snapshot = mini_font(&subset);
        let Ok(font) = FontRef::new(&snapshot) else {
            continue;
        };
        let math = file.locate(ordinal, b"MATH").is_some();
        output.extend(font_faces(&font, ordinal as u32).into_iter().take(MAX_FILE_FACES - output.len()).map(|mut face| {
            face.math = math;
            face
        }));
        if output.len() == MAX_FILE_FACES {
            break;
        }
    }
    output
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Default)]
struct Directory {
    tables: [Option<(u32, u32)>; DIRECTORY_TAGS.len()],
}

#[cfg(not(target_arch = "wasm32"))]
const DIRECTORY_TAGS: [[u8; 4]; 11] = [*b"name", *b"OS/2", *b"fvar", *b"cmap", *b"glyf", *b"CFF ", *b"CFF2", *b"VARC", *b"sbix", *b"CBDT", *b"MATH"];

/// Only entries used by the catalog and coverage index are retained.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct TableReader {
    file: std::fs::File,
    bytes: u64,
    faces: Vec<Directory>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn open_regular_font(path: &std::path::Path) -> Option<(std::fs::File, u64)> {
    // Reject devices, directories and named pipes before attempting to open them.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    meta.is_file().then_some((file, meta.len()))
}

#[cfg(not(target_arch = "wasm32"))]
impl TableReader {
    pub(super) fn open(path: &std::path::Path) -> Option<Self> {
        const MAX_FACES: usize = 256;
        let (file, bytes) = open_regular_font(path)?;
        let mut reader = Self { file, bytes, faces: Vec::new() };
        let mut header = [0u8; 12];
        reader.fill(0, &mut header)?;
        let mut scratch = Vec::new();
        if header.starts_with(b"ttcf") {
            let count = u32::from_be_bytes(*header.last_chunk::<4>()?) as usize;
            let entries = reader.block(12, count.min(MAX_FACES) * 4).unwrap_or_default();
            let mut seen = std::collections::HashMap::new();
            for &entry in entries.as_chunks::<4>().0 {
                let start = u64::from(u32::from_be_bytes(entry));
                let directory = seen.entry(start).or_insert_with(|| {
                    let mut head = [0; 12];
                    reader.fill(start, &mut head)?;
                    reader.directory(start, &head, &mut scratch)
                });
                reader.faces.extend(*directory);
            }
        } else {
            let directory = reader.directory(0, &header, &mut scratch);
            reader.faces.extend(directory);
        }
        Some(reader)
    }

    pub(super) fn len(&self) -> usize {
        self.faces.len()
    }

    fn directory(&mut self, base: u64, header: &[u8; 12], scratch: &mut Vec<u8>) -> Option<Directory> {
        let count = usize::from(u16::from_be_bytes([header[4], header[5]]));
        let start = base + 12;
        let size = count * 16;
        if !self.available(start, size) {
            return None;
        }
        scratch.resize(size, 0);
        self.fill(start, scratch)?;
        let mut directory = Directory::default();
        for row in scratch.as_chunks::<16>().0 {
            let Some(slot) = DIRECTORY_TAGS.iter().position(|tag| row.starts_with(tag)) else { continue };
            if directory.tables[slot].is_none() {
                let offset = u32::from_be_bytes(row[8..12].try_into().ok()?);
                let length = u32::from_be_bytes(row[12..16].try_into().ok()?);
                directory.tables[slot] = Some((offset, length));
            }
        }
        Some(directory)
    }

    pub(super) fn locate(&self, face: usize, tag: &[u8; 4]) -> Option<(u32, u32)> {
        let slot = DIRECTORY_TAGS.iter().position(|candidate| candidate == tag)?;
        self.faces.get(face)?.tables[slot]
    }

    pub(super) fn read(&mut self, (offset, len): (u32, u32), max_len: u32) -> Option<Vec<u8>> {
        let size = usize::try_from(len).ok()?;
        (len <= max_len).then(|| self.block(offset.into(), size))?
    }

    fn available(&self, offset: u64, len: usize) -> bool {
        offset.checked_add(len as u64).is_some_and(|end| end <= self.bytes)
    }

    fn block(&mut self, offset: u64, len: usize) -> Option<Vec<u8>> {
        if !self.available(offset, len) {
            return None;
        }
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(len).ok()?;
        buffer.resize(len, 0);
        self.fill(offset, &mut buffer)?;
        Some(buffer)
    }

    fn fill(&mut self, offset: u64, dest: &mut [u8]) -> Option<()> {
        use std::io::{Read, Seek, SeekFrom};
        self.file.seek(SeekFrom::Start(offset)).ok()?;
        self.file.read_exact(dest).ok()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn mini_font(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let padding = |length: usize| length.next_multiple_of(4);
    let data_start = 12 + 16 * tables.len();
    let total = data_start + tables.iter().map(|(_, bytes)| padding(bytes.len())).sum::<usize>();
    let mut output = vec![0; total];
    output[..4].copy_from_slice(&[0, 1, 0, 0]);
    output[4..6].copy_from_slice(&(tables.len() as u16).to_be_bytes());
    let (head, payload) = output.split_at_mut(data_start);
    let records = head[12..].as_chunks_mut::<16>().0;
    let mut location = 0;
    for (entry, (tag, data)) in records.iter_mut().zip(tables) {
        entry[..4].copy_from_slice(tag);
        entry[8..12].copy_from_slice(&((data_start + location) as u32).to_be_bytes());
        entry[12..16].copy_from_slice(&(data.len() as u32).to_be_bytes());
        payload[location..location + data.len()].copy_from_slice(data);
        location += padding(data.len());
    }
    output
}

pub fn system_font_dirs() -> Vec<PathBuf> {
    let env_path = |key: &str| std::env::var_os(key).map(PathBuf::from);
    if cfg!(target_arch = "wasm32") {
        return vec![];
    }
    if cfg!(windows) {
        let windows = env_path("WINDIR").unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let local = env_path("LOCALAPPDATA").map(|path| path.join(r"Microsoft\Windows\Fonts"));
        return std::iter::once(windows.join("Fonts")).chain(local).collect();
    }
    let home = env_path("HOME");
    if !cfg!(target_os = "macos") {
        let mut result = vec![PathBuf::from("/usr/share/fonts"), "/usr/local/share/fonts".into()];
        if let Some(root) = home {
            result.extend([".fonts", ".local/share/fonts"].map(|name| root.join(name)));
        }
        let host = std::path::Path::new("/run/host");
        result.extend(["fonts", "local-fonts", "user-fonts", "user-fonts-legacy"].map(|name| host.join(name)));
        return result;
    }
    let mut result = vec!["/System/Library/Fonts".into(), "/Library/Fonts".into()];
    result.extend(home.map(|dir| dir.join("Library/Fonts")));
    let library = std::path::Path::new("/System/Library");
    for directory in ["AssetsV2", "AssetsV2/PreinstalledAssetsV2/InstallWithOs", "Assets"] {
        let Ok(files) = library.join(directory).read_dir() else {
            continue;
        };
        let start = result.len();
        result.extend(
            files.flatten().filter(|item| item.file_name().as_encoded_bytes().starts_with(b"com_apple_MobileAsset_Font")).map(|item| item.path()),
        );
        result[start..].sort_unstable();
    }
    result
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Default)]
pub(super) struct Found {
    pub(super) family: String,
    pub(super) style: String,
    pub(super) index: u32,
    pub(super) coords: Vec<([u8; 4], f32)>,
    pub(super) east_asian: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) math: bool,
    pub(super) local: Vec<LocalName>,
    pub(super) full_name: Option<String>,
    pub(super) legacy: String,
    pub(super) postscript: Option<String>,
}

pub(super) fn font_faces(f: &skrifa::FontRef<'_>, index: u32) -> Vec<Found> {
    let Some((family, style, legacy)) = face_names(f) else { return Vec::new() };
    let translations = local_names(f, &family, legacy.as_deref());
    let east_asian = east_asian_font(f);
    let instances = f.named_instances();
    let mut styles = std::collections::HashSet::new();
    let mut faces = Vec::new();
    let aliases: Vec<_> = translations.iter().filter(|entry| entry.english.eq_ignore_ascii_case(&family)).collect();

    // Leave room for callers to distinguish truncation from exactly MAX_FILE_FACES faces.
    for instance in instances.iter().take(MAX_FILE_FACES + 1) {
        let Some(label) = name(f, &[instance.subfamily_name_id()]) else { continue };
        if !styles.insert(label.to_ascii_lowercase()) {
            continue;
        }
        let variation = f.axes().iter().zip(instance.user_coords()).map(|(axis, value)| (axis.tag().to_be_bytes(), value));
        faces.push(Found {
            index,
            legacy: legacy_family(&family, &label),
            family: family.clone(),
            style: label,
            full_name: None,
            postscript: None,
            local: aliases.iter().map(|&name| name.clone()).collect(),
            east_asian,
            #[cfg(not(target_arch = "wasm32"))]
            math: false,
            coords: variation.collect(),
        });
    }
    if faces.is_empty() {
        faces.push(Found {
            index,
            legacy: match legacy {
                Some(ref name) if !name.eq_ignore_ascii_case(&family) => name.clone(),
                _ => legacy_family(&family, &style),
            },
            family,
            style,
            full_name: name(f, &[StringId::FULL_NAME]),
            postscript: name(f, &[StringId::POSTSCRIPT_NAME]),
            local: translations,
            east_asian,
            #[cfg(not(target_arch = "wasm32"))]
            math: false,
            coords: Vec::new(),
        });
    }
    faces
}

/// One file shares this allowance across collection entries and named variations.
pub(super) const MAX_FILE_FACES: usize = 256;

/// Inspect up to the requested number of collection entries and apply the same cap to the output.
/// Expand named variations and keep the first occurrence of each family and style pair, ignoring
/// ASCII case.
pub(super) fn enumerate_faces(data: &[u8], limit: usize) -> Vec<Found> {
    let Ok(file) = FileRef::new(data) else { return Vec::new() };
    let count = match file {
        FileRef::Font(_) => 1,
        FileRef::Collection(collection) => collection.len() as usize,
    };
    let mut output = Vec::new();
    let mut identities = std::collections::HashSet::new();
    'directory: for index in 0..count.min(limit) {
        let Ok(font) = skrifa::FontRef::from_index(data, index as u32) else { continue };
        for face in font_faces(&font, index as u32) {
            if identities.insert((face.family.to_ascii_lowercase(), face.style.to_ascii_lowercase())) {
                output.push(face);
                if output.len() == limit {
                    break 'directory;
                }
            }
        }
    }
    output
}

/// Supply a shared regular face from the first bundled font even if no system fonts were registered.
pub(crate) fn last_resort_face() -> Arc<FontFace> {
    static REGULAR: std::sync::LazyLock<Arc<FontFace>> = std::sync::LazyLock::new(|| {
        let metadata = Found::regular(FALLBACK_FAMILY);
        let file = FontBytes::Static(BUNDLED[0]);
        #[allow(clippy::expect_used)]
        let resolved = metadata.open(file).expect("invalid bundled fallback face");
        Arc::new(resolved)
    });
    Arc::clone(&REGULAR)
}

impl Found {
    pub(super) fn regular(family: &str) -> Self {
        Self { family: family.to_owned(), legacy: family.to_owned(), style: "Regular".to_owned(), ..Self::default() }
    }

    /// Bind the selected collection member and its variation settings to the
    /// same bytes. Move localized aliases with the selected face.
    pub(super) fn open(self, bytes: FontBytes) -> Option<FontFace> {
        let Self { index, family, style, legacy: legacy_family, coords, local, .. } = self;
        let (data, shared): (&[u8], harfrust::font::Source) = match &bytes {
            FontBytes::Owned(owner) => {
                let reference: Arc<dyn AsRef<[u8]> + Send + Sync> = owner.clone();
                (owner, reference.into())
            }
            FontBytes::Static(slice) => (*slice, (*slice).into()),
        };
        let font = FontRef::from_index(data, index).ok()?;
        let mut hb = harfrust::Font::new(shared, index)?;
        let is_static = coords.is_empty();
        let location = if is_static {
            Location::default()
        } else {
            let parameters = coords.iter().map(|(name, x)| (skrifa::Tag::new(name), *x));
            hb = hb.instance_builder().variations(parameters.clone()).build();
            font.axes().location(parameters)
        };
        let axis = |tag: &[u8; 4]| coords.iter().find_map(|(key, val)| (key == tag).then_some(*val));
        let attrs = font.attributes();
        let italic = match (axis(b"ital"), axis(b"slnt")) {
            (Some(flag), _) => flag >= 0.5,
            (_, Some(angle)) => angle.abs() > 0.1,
            _ => style_italic(&style) || !matches!(attrs.style, skrifa::attribute::Style::Normal),
        };
        let weight =
            axis(b"wght").unwrap_or_else(|| if is_static { static_weight(attrs.weight.value(), &legacy_family) } else { style_weight(&style) });
        let m = font.metrics(Size::unscaled(), &location);
        let upem = f64::from(m.units_per_em.max(1));
        let ascent = f64::from(m.ascent);
        let height = |raw: Option<f32>, fraction: f64| raw.filter(|h| *h > 0.).map_or(ascent * fraction, f64::from);
        let read = |id| if is_static { name(&font, &[id]) } else { None };
        // Prevent wrapping IDs from aliasing a previously cached outline.
        let id = NEXT_ID.try_update(Ordering::Relaxed, Ordering::Relaxed, |counter| counter.checked_add(1)).ok()?;
        Some(FontFace {
            family,
            style,
            legacy_family,
            local_names: local,
            weight,
            italic,
            full_name: read(StringId::FULL_NAME),
            postscript: read(StringId::POSTSCRIPT_NAME),
            upem,
            ascent,
            descent: -f64::from(m.descent),
            x_height: height(m.x_height, 0.5),
            cap_height: height(m.cap_height, 0.72),
            avg_char_width: typical_width(&font, upem),
            id,
            hb,
            index,
            location,
            bytes,
            coords,
            #[cfg(not(target_arch = "wasm32"))]
            hint_strike: super::face::HINT_DRAW_BUDGET,
            #[cfg(not(target_arch = "wasm32"))]
            hint_samples: Default::default(),
            hinting_off: Default::default(),
            retired: Default::default(),
            glyph_styles: Default::default(),
            outline_hinter: Default::default(),
            bmp: Default::default(),
            color_tables: Default::default(),
            line_metrics: Default::default(),
            math_table: Default::default(),
        })
    }
}

pub fn base_style(style: &str) -> &str {
    style.split_once('{').map_or(style, |pair| pair.0).trim()
}
pub(super) fn norm(text: &str) -> String {
    let mut output = String::with_capacity(text.len().min(128));
    for symbol in text.chars().filter(|ch| ch.is_alphanumeric()) {
        output.extend(symbol.to_lowercase());
    }
    output
}

pub(super) fn style_weight(style: &str) -> f32 {
    let folded = norm(style);
    let has = |words: &[&str]| words.iter().any(|word| folded.contains(word));
    match () {
        _ if has(&["extralight", "ultralight"]) => 200.,
        _ if has(&["demibold", "semibold"]) => 600.,
        _ if has(&["ultrabold", "extrabold"]) => 800.,
        _ if has(&["thin", "hairline"]) => 100.,
        _ if folded.contains("light") => 300.,
        _ if folded.contains("medium") => 500.,
        _ if folded.contains("bold") => 700.,
        _ if has(&["heavy", "black"]) => 900.,
        _ => 400.,
    }
}
fn static_weight(declared: f32, legacy: &str) -> f32 {
    let Some(last) = legacy.split_whitespace().next_back().filter(|_| declared < 600.) else { return declared };
    for (suffix, weight) in [("Black", 900.), ("ExtraBold", 800.), ("Heavy", 900.), ("UltraBold", 800.)] {
        if last.eq_ignore_ascii_case(suffix) {
            return weight;
        }
    }
    declared
}
pub(super) fn style_italic(label: &str) -> bool {
    let key = norm(label);
    key == "it" || ["oblique", "italic"].iter().any(|part| key.contains(part))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod directory_tests {
    use super::*;

    #[test]
    fn repeated_collection_offsets_keep_first_table_record_and_check_file_extent() {
        // Two collection members share a directory. The first name entry points
        // outside the file, so a duplicate later entry must not replace it.
        let path = std::env::temp_dir().join(format!("skaf-directory-{}.ttc", std::process::id()));
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"ttcf");
        bytes.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        bytes.extend_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&20u32.to_be_bytes());
        bytes.extend_from_slice(&20u32.to_be_bytes());
        bytes.extend_from_slice(&[0, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0]);
        for (tag, offset, length) in [(b"name", u32::MAX, 8u32), (b"name", 0, 4), (b"cmap", 0, 4)] {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&[0; 4]);
            bytes.extend_from_slice(&offset.to_be_bytes());
            bytes.extend_from_slice(&length.to_be_bytes());
        }
        std::fs::write(&path, bytes).unwrap();
        let mut reader = TableReader::open(&path).unwrap();
        assert_eq!(reader.len(), 2);
        for face in 0..reader.len() {
            let name = reader.locate(face, b"name").unwrap();
            assert_eq!(name, (u32::MAX, 8));
            assert!(reader.read(name, 8).is_none());
            let map = reader.locate(face, b"cmap").unwrap();
            assert_eq!(reader.read(map, 8).as_deref(), Some(b"ttcf".as_slice()));
        }
        drop(reader);
        std::fs::remove_file(path).unwrap();
    }
}
