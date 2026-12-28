//! System font catalogs, lazy loading, coverage and cache invalidation.
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{Duration, Instant};

use crate::fontdb::face::FlipPen;
use crate::fontdb::*;

const FAMILY: &str = "Sysfont Sans3";
const REGULAR: &str = "SourceSans3-Regular.ttf";
const BOLD: &str = "SourceSans3-Bold.ttf";
const ITALIC: &str = "SourceSans3-It.ttf";
const SEMIBOLD: &str = "SourceSans3-Semibold.ttf";
const SERIF: &str = "SourceSerif4-Regular.ttf";
const REGULAR_PATH: &str = "Sysfont-Regular.ttf";
const BOLD_PATH: &str = "Sub/Sysfont-Bold.TTF";

struct Fonts(tempfile::TempDir);

impl Fonts {
    fn empty(label: &str) -> Self {
        Self(tempfile::Builder::new().prefix(label).tempdir().unwrap())
    }

    fn sample(label: &str) -> Self {
        let fonts = Self::empty(label);
        std::fs::create_dir(fonts.join("Sub")).unwrap();
        fonts.write(REGULAR_PATH, renamed(REGULAR));
        fonts.write(BOLD_PATH, renamed(BOLD));
        fonts.write("damaged.ttf", b"ttcf\0\x01\0\0\xff\xff\xff\xff");
        fonts.write("readme.txt", FAMILY);
        fonts
    }

    fn join(&self, file: impl AsRef<Path>) -> PathBuf {
        self.0.path().join(file)
    }

    fn write(&self, file: impl AsRef<Path>, bytes: impl AsRef<[u8]>) {
        std::fs::write(self.join(file), bytes).unwrap();
    }

    fn db(&self) -> FontDb {
        FontDb::with_font_dirs(vec![self.0.path().to_owned()])
    }
}

fn asset(file: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").join(file);
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn be16(input: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes(input[offset..][..2].try_into().unwrap())
}

fn be32(input: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(input[offset..][..4].try_into().unwrap())
}

fn set32(input: &mut [u8], offset: usize, value: u32) {
    input[offset..][..4].copy_from_slice(&value.to_be_bytes());
}

fn offset32(value: usize) -> u32 {
    value.try_into().unwrap()
}

fn table_entry(data: &[u8], tag: &[u8; 4]) -> usize {
    (12..12 + usize::from(be16(data, 4)) * 16).step_by(16).find(|&cursor| data[cursor..][..4] == *tag).unwrap()
}

fn table<'a>(data: &'a mut [u8], tag: &[u8; 4]) -> &'a mut [u8] {
    let entry = table_entry(data, tag);
    let offset = be32(data, entry + 8) as usize;
    let size = be32(data, entry + 12) as usize;
    &mut data[offset..][..size]
}

fn utf16be(value: &str) -> Vec<u8> {
    value.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

fn rename_in_table(data: &mut [u8], from: &str, to: &str) {
    let names = table(data, b"name");
    for (needle, replacement) in [(from.as_bytes().to_vec(), to.as_bytes().to_vec()), (utf16be(from), utf16be(to))] {
        assert_eq!(needle.len(), replacement.len());
        let mut first = 0;
        while let Some(at) = names[first..].windows(needle.len()).position(|s| s == needle) {
            let start = first + at;
            first = start + needle.len();
            names[start..first].copy_from_slice(&replacement);
        }
    }
}

fn renamed(file: &str) -> Vec<u8> {
    renamed_to(file, FAMILY)
}

pub(crate) fn renamed_to(file: &str, family: &str) -> Vec<u8> {
    let mut data = asset(file);
    rename_in_table(&mut data, "Source Sans 3", family);
    data
}

pub(crate) fn collection(faces: &[Vec<u8>]) -> Vec<u8> {
    // A TTC index stores absolute addresses for each directory and its table records.
    let index_end = 12 + 4 * faces.len();
    let total = index_end + faces.iter().map(|f| f.len().next_multiple_of(4)).sum::<usize>();
    let mut ttc = vec![0; total];
    ttc[..8].copy_from_slice(b"ttcf\0\x01\0\0");
    set32(&mut ttc, 8, offset32(faces.len()));
    let mut start = index_end;
    for (slot, face) in (12..index_end).step_by(4).zip(faces) {
        let address = offset32(start);
        set32(&mut ttc, slot, address);
        let member = &mut ttc[start..][..face.len()];
        member.copy_from_slice(face);
        for offset in (20..20 + usize::from(be16(face, 4)) * 16).step_by(16) {
            let new_offset = address.checked_add(be32(face, offset)).unwrap();
            set32(member, offset, new_offset);
        }
        start += face.len().next_multiple_of(4);
    }
    ttc
}

fn has(list: &[String], family: &str) -> bool {
    list.iter().map(String::as_str).any(|label| label == family)
}

#[test]
fn font_tables_reject_invalid_extents_before_reading_and_allow_a_retry() {
    let fonts = Fonts::sample("table-limits");
    let mut reader = names::TableReader::open(&fonts.join(REGULAR_PATH)).unwrap();
    let table = reader.locate(0, b"name").unwrap();
    assert!(table.1 > 0);
    assert!(reader.read(table, table.1 - 1).is_none());
    assert!(reader.read((u32::MAX, 32), 32).is_none());
    assert!(reader.read((4, u32::MAX), u32::MAX).is_none());
    let bytes = reader.read(table, table.1).unwrap();
    assert_eq!(bytes.len(), table.1 as usize);
    assert_eq!(bytes, table_bytes(&fonts.join(REGULAR_PATH), table));
}
fn table_bytes(path: &Path, (start, size): (u32, u32)) -> Vec<u8> {
    let file = std::fs::read(path).unwrap();
    file[start as usize..(start + size) as usize].to_vec()
}
#[test]
fn every_lookup_by_name_finds_installed_fonts_in_a_fresh_database() {
    let fonts = Fonts::sample("separate-entry-points");
    let fresh = || FontDb::with_font_dirs(vec![fonts.0.path().to_owned(), fonts.join("Sub/..")]);
    for (style, query) in [("Bold", "sysfont sans3"), ("Regular", FAMILY)] {
        let face = fresh().face(query, style);
        assert_eq!((face.family.as_str(), face.style.as_str()), (FAMILY, style));
    }
    let expected = [FAMILY];
    let list: Vec<_> = fresh().families().into_iter().filter(|f| f == FAMILY).collect();
    assert_eq!(list, expected);
    assert_eq!(fresh().styles(FAMILY), ["Regular", "Bold"]);
    assert!(fresh().has_family(FAMILY));
    assert_eq!(fresh().load_system_fonts(), 2);
    let db = fresh();
    assert!(!db.has_family("Absent Family"));
    assert_eq!(db.face("Absent Family", "Regular").family, FALLBACK_FAMILY);
}

#[test]
fn the_scan_reads_collections_and_loads_fonts_only_when_used() {
    let fonts = Fonts::empty("collection");
    fonts.write("styles.ttc", collection(&[renamed(REGULAR), renamed(BOLD)]));
    let db = fonts.db();
    let before = db.read_faces().len();
    assert_eq!(db.styles(FAMILY), ["Regular", "Bold"]);
    assert!(!db.is_loaded(FAMILY));
    assert_eq!(db.read_faces().len(), before);
    for (style, index) in [("Bold", 1), ("Regular", 0)] {
        let face = db.face(FAMILY, style);
        assert_eq!((face.style.as_str(), face.index()), (style, index));
        assert_eq!(db.read_faces().len(), before + 2);
    }
}

#[test]
fn concurrent_first_lookups_all_find_the_installed_font() {
    let fonts = Fonts::sample("race");
    for _ in 0..20 {
        let db = fonts.db();
        let start = Barrier::new(8);
        assert!(db.has_family(FAMILY));
        for face in std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        db.face(FAMILY, "Regular")
                    })
                })
                .collect();
            workers.into_iter().map(|task| task.join().unwrap()).collect::<Vec<_>>()
        }) {
            assert_eq!((face.family.as_str(), face.style.as_str()), (FAMILY, "Regular"));
        }
        assert_eq!(db.read_faces().iter().filter(|f| f.family == FAMILY).count(), 2);
    }
}

#[test]
fn rescanning_finds_fonts_installed_since() {
    let fixture = Fonts::empty("catalog-created-later");
    let folder = fixture.join("new");
    let db = FontDb::with_font_dirs(vec![folder.clone()]);
    let contains = || db.has_family(FAMILY);
    assert!(!contains());
    std::fs::create_dir(&folder).unwrap();
    fixture.write("new/added.ttf", renamed(REGULAR));
    assert!(!contains());
    assert_eq!(db.load_system_fonts(), 1);
    assert!(contains());
    assert!(has(&db.families(), FAMILY));
}

#[test]
fn a_background_scan_serves_the_first_lookup() {
    let fonts = Fonts::sample("background");
    let db = Arc::new(fonts.db());
    let worker = super::super::catalog::start_background_catalog(Arc::clone(&db)).unwrap().unwrap();
    assert!(super::super::catalog::start_background_catalog(Arc::clone(&db)).unwrap().is_none());
    assert!(db.families().iter().any(|family| family == FAMILY));
    worker.join().unwrap();
    assert_eq!(db.load_system_fonts(), 2);
}

#[cfg(unix)]
#[test]
fn catalog_traversal_handles_self_and_ancestor_links() {
    let root = Fonts::sample("recursive-directory");
    for (from, to) in [("Sub/up", "."), ("Sub/self", "Sub")] {
        std::os::unix::fs::symlink(root.join(to), root.join(from)).unwrap();
    }
    let fonts = root.db();
    assert_eq!(fonts.load_system_fonts(), 2);
    assert_eq!(fonts.styles(FAMILY), ["Regular", "Bold"]);
    assert_eq!(fonts.face(FAMILY, "Bold").style, "Bold");
}

#[test]
fn fallback_lookups_are_remembered_until_fonts_load() {
    verify_fallback_generation(false);
}

fn verify_fallback_generation(legacy: bool) {
    let fonts = Fonts::sample("fallback-generation");
    let alias = format!("{FAMILY} Semibold");
    if legacy {
        fonts.write("Semibold.ttf", renamed(SEMIBOLD));
    }
    let db = fonts.db();
    db.set_system_fallback(false);
    let initial = db.face(FALLBACK_FAMILY, "Regular").id();
    let key = ('\u{F0001}', initial);
    assert!(db.fallback_for(key.0, initial).is_none());
    if crate::CRAFT_FONTS.iter().any(|font| font.scripts.contains(&"Thai")) {
        assert!(db.fallback_for('ก', initial).is_some());
    }
    let answer = db.fallback_for('A', initial).unwrap().id();
    assert_eq!(db.fallback_for('A', initial).unwrap().id(), answer);
    let count = db.read_faces().len();
    {
        let cache = db.fallbacks.read().unwrap();
        assert_eq!(cache.faces, count);
        assert!(cache.map.contains_key(&('A', initial)));
        assert!(cache.map.contains_key(&key));
    }
    let loaded = db.face(if legacy { &alias } else { FAMILY }, "Regular");
    assert_eq!((loaded.family.as_str(), loaded.style.as_str()), (FAMILY, if legacy { "Semibold" } else { "Regular" }));
    if legacy {
        assert_eq!(loaded.legacy_family, alias);
        assert_ne!(db.fallback_for('A', loaded.id()).unwrap().id(), loaded.id());
    }
    assert!(db.read_faces().len() > count);
    assert_eq!(db.fallback_for('A', initial).unwrap().id(), answer);
    let cache = db.fallbacks.read().unwrap();
    assert_eq!(cache.faces, db.read_faces().len());
    assert!(!cache.map.contains_key(&key));
}

/// Compare public catalog results to independently enumerated bytes without
/// keeping decoded fonts alive across cases.
fn compare_directory_and_memory(path: &Path) -> usize {
    let scanned = file_face_names(path);
    let bytes = std::fs::read(path).unwrap();
    let decoded = enumerate_faces(&bytes, MAX_FILE_FACES);
    assert_eq!(scanned.len(), decoded.len(), "{}", path.display());
    for (entry, face) in scanned.iter().zip(&decoded) {
        assert_eq!(entry.family, face.family);
        assert_eq!(entry.style, face.style);
        assert_eq!(entry.legacy, face.legacy);
        assert_eq!(entry.index, face.index);
    }
    if decoded.len() > 1 {
        assert!(decoded.iter().any(|face| face.family != face.legacy));
    }
    decoded.len()
}

#[test]
fn metadata_discovery_leaves_the_face_registry_cold() {
    let files = Fonts::sample("metadata-only");
    let fonts = files.db();
    let footprint = || (fonts.read_faces().len(), fonts.loaded_font_bytes());
    let initial = footprint();
    for (file, weight) in [(BOLD_PATH, "Bold"), (REGULAR_PATH, "Regular")] {
        let location = files.join(file);
        let entries = file_face_names(&location);
        let [single] = entries.as_slice() else { panic!("one face expected in {file}") };
        assert_eq!((single.family.as_str(), single.style.as_str()), (FAMILY, weight));
        if weight == "Regular" {
            assert_eq!(single.legacy, FAMILY)
        }
        assert_eq!(compare_directory_and_memory(&location), 1);
    }
    assert!(fonts.has_family(FAMILY));
    assert!(!fonts.is_loaded(FAMILY));
    assert_eq!(footprint(), initial);
}

#[test]
fn invalid_metadata_produces_no_catalog_rows() {
    let folder = Fonts::sample("unreadable-entries");
    folder.write("empty.otf", []);
    for entry in ["empty.otf", "missing.ttf", "readme.txt", "damaged.ttf"] {
        let path = folder.join(entry);
        assert!(file_face_names(&path).is_empty(), "{}", path.display());
    }
}

#[test]
fn variable_styles_match_on_supported_hosts() {
    // Always check a local face as well, so hosts without these optional fonts
    // still exercise the two enumeration paths.
    let files = Fonts::empty("compare-sources");
    files.write("control.ttf", renamed(SEMIBOLD));
    assert_eq!(compare_directory_and_memory(&files.join("control.ttf")), 1);
    for file in [
        r"C:\Windows\Fonts\bahnschrift.ttf",
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        "/usr/share/fonts/cantarell/Cantarell-VF.otf",
        "/System/Library/Fonts/NewYork.ttf",
        "/System/Library/Fonts/Supplemental/Skia.ttf",
    ] {
        let path = Path::new(file);
        if path.is_file() {
            compare_directory_and_memory(path);
        }
    }
}

#[test]
fn style_specific_family_alias_resolves_before_and_after_loading() {
    let folder = Fonts::sample("alias-stability");
    let legacy = format!("{FAMILY} Semibold");
    folder.write("medium.ttf", renamed(SEMIBOLD));
    let entry = file_face_names(&folder.join("medium.ttf"));
    let [row] = entry.as_slice() else { panic!("expected one semibold face") };
    assert_eq!(row.family, FAMILY);
    assert_eq!(row.style, "Semibold");
    assert_eq!(row.legacy, legacy);
    let fonts = folder.db();
    let menus = || {
        let names = fonts.families();
        assert!(has(&names, FAMILY) && has(&names, &legacy));
        assert!(fonts.has_family(&legacy.to_uppercase()));
        assert_eq!(fonts.styles(FAMILY), ["Regular", "Semibold", "Bold"]);
        assert_eq!(fonts.styles(&legacy), ["Semibold"]);
    };
    menus();
    assert!(!fonts.is_loaded(FAMILY));
    let selected = fonts.face(&legacy, "Regular");
    assert_eq!(selected.legacy_family, legacy);
    assert_eq!(selected.style, "Semibold");
    assert_eq!(fonts.face(FAMILY, "Semibold").id(), selected.id());
    for style in ["Bold", "Regular"] {
        assert_eq!(fonts.face(FAMILY, style).style, style);
    }
    menus();
    verify_fallback_generation(true);
}

fn substitute_outline_table(source: &str, replacement: [u8; 4]) -> Vec<u8> {
    let mut face = renamed(source);
    let offset = table_entry(&face, b"glyf");
    face[offset..offset + 4].copy_from_slice(&replacement);
    let probe = skrifa::FontRef::new(&face).unwrap();
    let letter = probe.charmap().map('A').unwrap();
    assert!(probe.outline_glyphs().get(letter).is_none());
    face
}

#[test]
fn catalog_accepts_bitmap_strikes_with_no_outline_table() {
    let folder = Fonts::sample("strike-formats");
    for (path, file, tag) in [(REGULAR_PATH, REGULAR, *b"CBDT"), (BOLD_PATH, BOLD, *b"sbix")] {
        folder.write(path, substitute_outline_table(file, tag));
        assert_eq!(file_face_names(&folder.join(path)).len(), 1);
    }
    assert_eq!(folder.db().styles(FAMILY), ["Regular", "Bold"]);
}

#[test]
fn catalog_filters_outline_free_members_independently() {
    for invalid_first in [true, false] {
        let files = Fonts::sample("member-filter");
        let mut pair = [substitute_outline_table(BOLD, *b"hvgl"), renamed(SEMIBOLD)];
        files.write(BOLD_PATH, &pair[0]);
        if !invalid_first {
            pair.reverse()
        }
        files.write("styles.ttc", collection(&pair));
        assert!(file_face_names(&files.join(BOLD_PATH)).is_empty());
        let faces = file_face_names(&files.join("styles.ttc"));
        let [row] = faces.as_slice() else { panic!("only the semibold member is usable") };
        assert_eq!(row.index, u32::from(invalid_first));
        assert_eq!(row.family, FAMILY);
        assert_eq!(row.style, "Semibold");
        assert_eq!(row.legacy, format!("{FAMILY} Semibold"));
        let db = files.db();
        assert_eq!(db.styles(FAMILY), ["Regular", "Semibold"]);
        assert_eq!(db.load_system_fonts(), 2);
    }
}

// The final group is safe to move forward without invalidating range order.
fn mapping(file: &str, family: &str, first: u32, last: u32) -> Vec<u8> {
    assert!(first <= last && last <= 0x10FFFF);
    let mut face = renamed_to(file, family);
    let end = '🤖' as u32;
    set_cmap_range(&mut face, (end, end), (first, last));
    face
}

fn mapping_u30000(family: &str) -> Vec<u8> {
    const EXTENSION_G: u32 = 0x30000;
    mapping(REGULAR, family, EXTENSION_G, EXTENSION_G)
}

#[test]
fn cold_and_warm_fallback_misses_keep_one_index_per_file() {
    let files = Fonts::sample("coverage-cost");
    files.write(REGULAR_PATH, mapping_u30000(FAMILY));
    let db = files.db();
    let base = db.face(FALLBACK_FAMILY, "Regular").id();
    let resolve = |c| db.fallback_for(c, base);
    let first = resolve('\u{30000}').unwrap();
    assert_eq!(first.family, FAMILY);
    assert_eq!(first.style, "Regular");
    for chunk in 0..8 {
        let start = 0xF0100 + chunk * 256;
        for code in (start..start + 256).rev() {
            assert!(resolve(char::from_u32(code).unwrap()).is_none(), "U+{code:04X}");
        }
        assert_eq!(resolve('\u{30000}').unwrap().id(), first.id());
        let coverage = db.coverage.lock().unwrap();
        assert_eq!((coverage.files.len(), coverage.reads), (2, 2));
    }
}

fn set_cmap_range(data: &mut [u8], old: (u32, u32), new: (u32, u32)) {
    let cmap = table(data, b"cmap");
    let mut addresses: Vec<_> = (0..usize::from(be16(cmap, 2))).map(|i| be32(cmap, 8 + 8 * i) as usize).collect();
    addresses.sort_unstable();
    addresses.dedup();
    let mut changed = false;
    for address in addresses {
        let subtable = &mut cmap[address..];
        if be16(subtable, 0) != 12 {
            continue;
        }
        let size = be32(subtable, 4) as usize;
        let count = be32(subtable, 12) as usize;
        let (groups, remainder) = subtable[16..size].as_chunks_mut::<12>();
        assert!(remainder.is_empty());
        assert_eq!(groups.len(), count);
        if let Some(group) = groups.iter_mut().find(|g| (be32(g.as_slice(), 0), be32(g.as_slice(), 4)) == old) {
            set32(group, 0, new.0);
            set32(group, 4, new.1);
            groups.sort_unstable_by_key(|g| be32(g, 0));
            assert!(groups.windows(2).all(|pair| be32(&pair[0], 4) < be32(&pair[1], 0)));
            changed = true;
        }
    }
    assert!(changed, "fixture lacks cmap group {old:?}");
}

#[test]
fn a_run_no_preferred_face_covers_whole_loads_an_installed_font_that_does() {
    let fonts = Fonts::empty("partial-then-joint");
    let start = 0xF_0010;
    let both = "Sysfont Whole";
    let partial = ["Sysfont Left1", "Sysfont Rght2"];
    for (path, font, family, first, last) in [
        ("10-left.ttf", REGULAR, partial[0], start, start),
        ("20-right.ttf", REGULAR, partial[1], start + 1, start + 1),
        ("30-bold.ttf", BOLD, both, start, start + 1),
        ("40-regular.ttf", REGULAR, both, start, start + 1),
    ] {
        fonts.write(path, mapping(font, family, first, last));
    }
    let db = fonts.db();
    let primary = db.face(FALLBACK_FAMILY, "Regular").id();
    let run = [start, start + 1].map(|cp| char::from_u32(cp).unwrap());
    for (glyph, family) in run.into_iter().zip(partial) {
        assert_eq!(db.fallback_for(glyph, primary).unwrap().family, family);
    }
    let family_len = || db.read_faces().iter().filter(|face| face.family == both).count();
    for (bold, style) in [(false, "Regular"), (true, "Bold")] {
        let face = db.fallback_for_run(&run, primary, bold, false).unwrap();
        assert_eq!((face.family.as_str(), face.style.as_str()), (both, style));
        assert!(run.iter().all(|c| face.covers(*c)));
        assert_eq!(family_len(), 2);
    }
    let absent = [run[0], char::from_u32(start + 2).unwrap()];
    let miss = || db.fallback_for_run(&absent, primary, false, false);
    assert!(miss().is_none());
    let reads = db.coverage.lock().unwrap().reads;
    assert!(miss().is_none());
    assert_eq!(db.coverage.lock().unwrap().reads, reads);
    assert_eq!(family_len(), 2);
}

#[test]
fn a_collection_whose_faces_only_together_map_a_run_does_not_end_the_search() {
    let fonts = Fonts::empty("joint-collection-coverage");
    let pair = ['\u{F0110}', '\u{F0111}'];
    let make = |family, first, last| mapping(REGULAR, family, first as u32, last as u32);
    let left = make("Sample Left 1", pair[0], pair[0]);
    let right = make("Sample Rght 2", pair[1], pair[1]);
    fonts.write("10-left.ttf", &left);
    fonts.write("20-right.ttf", &right);
    fonts.write("30-collection.ttc", collection(&[left, right]));
    fonts.write("40-together.ttf", make("Sample Both 3", pair[0], pair[1]));
    let db = fonts.db();
    let primary = db.face(FALLBACK_FAMILY, "Regular").id();
    let split = file_coverage(&fonts.join("30-collection.ttc"));
    assert!(pair.iter().all(|&c| ranges_hold(&split, c as u32)));
    assert_eq!(db.fallback_for_run(&pair, primary, false, false).unwrap().family, "Sample Both 3");
}

#[test]
fn a_family_partly_loaded_by_a_character_fallback_is_loaded_whole_for_a_run() {
    let fonts = Fonts::empty("partial-family");
    let family = "Fixture Faces";
    let [a, b, c] = ['\u{F0120}', '\u{F0121}', '\u{F0122}'];
    for (path, source, name, first, last) in [
        ("10-italic.ttf", ITALIC, family, a, b),
        ("20-other.ttf", REGULAR, "Fixture Other", c, c),
        ("30-bold.ttf", BOLD, family, b, c),
        ("40-regular.ttf", REGULAR, family, b, c),
    ] {
        fonts.write(path, mapping(source, name, first as u32, last as u32));
    }
    let db = fonts.db();
    let primary = db.face(FALLBACK_FAMILY, "Regular").id();
    let loaded = || db.read_faces().iter().filter(|f| f.family == family).count();
    assert_eq!(db.fallback_for(a, primary).unwrap().style, "Italic");
    assert_eq!(loaded(), 1);
    let full = db.fallback_for_run(&[b, c], primary, false, false).unwrap();
    assert_eq!((full.family.as_str(), full.style.as_str(), loaded()), (family, "Regular", 3));
}

#[test]
fn regular_style_wins_independently_of_directory_order() {
    let ch = '\u{F0124}';
    let family = "Fixture Style";
    let files = [BOLD, ITALIC, SEMIBOLD, REGULAR];
    for shift in 0..files.len() {
        let sandbox = Fonts::empty("style-rotation");
        for (i, source) in files.iter().enumerate() {
            let order = (i + shift) % files.len();
            sandbox.write(format!("weight-{order}.ttf"), mapping(source, family, ch.into(), ch.into()));
        }
        let db = sandbox.db();
        let base = db.face(FALLBACK_FAMILY, "Regular");
        assert!(!db.is_loaded(family));
        let regular = db.fallback_for(ch, base.id()).unwrap();
        assert_eq!(regular.family, family);
        assert_eq!(regular.style, "Regular");
        assert_eq!(db.read_faces().iter().filter(|face| face.family == family).count(), 1);
    }
}

#[test]
fn fallback_preferences_require_actual_coverage() {
    for (preferred, expected, unused) in [
        (renamed_to(REGULAR, "Malgun Gothic"), "Apple Symbols", "Malgun Gothic"),
        (mapping_u30000("Malgun Gothic"), "Malgun Gothic", "Apple Symbols"),
    ] {
        let fixtures = Fonts::empty("priority-lazy");
        fixtures.write("first.ttf", preferred);
        fixtures.write("second.ttf", mapping_u30000("Apple Symbols"));
        let db = fixtures.db();
        let regular = db.face(FALLBACK_FAMILY, "Regular");
        let choose = || db.fallback_for('\u{30000}', regular.id()).unwrap();
        let face = choose();
        assert_eq!(face.family, expected);
        let reads = || db.coverage.lock().unwrap().reads;
        let cost = reads();
        if unused == "Malgun Gothic" {
            assert_eq!(cost, 2)
        }
        assert_eq!(choose().id(), face.id());
        assert!(!db.is_loaded(unused));
        assert_eq!(reads(), cost);
    }
}

#[test]
fn a_preferred_fallback_family_in_a_very_large_file_is_still_found() {
    use std::io::Write as _;

    let dir = Fonts::empty("large");
    let data = mapping_u30000("Apple Symbols");
    let mut file = std::fs::File::create(dir.join("Symbols.ttf")).unwrap();
    file.write_all(&data).unwrap();
    file.set_len(data.len() as u64 + SYS_FALLBACK_MAX_FILE).unwrap();
    drop(file);
    let db = dir.db();
    let base = db.face(FALLBACK_FAMILY, "Regular");
    let hit = db.fallback_for('\u{30000}', base.id()).unwrap();
    assert_eq!(hit.family, "Apple Symbols");
    assert!(hit.covers('\u{30000}'));
}

#[test]
fn screen_hinting_runs_a_tricky_fonts_instructions_with_the_monochrome_target() {
    let fonts = Fonts::empty("hinting-target");
    let tricky = "Sysfont cpop1";
    fonts.write("tricky.ttf", renamed_to(REGULAR, tricky));
    let db = fonts.db();
    let face = db.face(tricky, "Regular");
    assert_eq!(face.family, tricky);
    let font = face.skrifa().unwrap();
    let glyphs = font.outline_glyphs();
    assert!(glyphs.require_interpreter());
    let normal = db.face(FALLBACK_FAMILY, "Regular");
    for pixels in [12.0, 11.0 * 96.0 / 72.0 * 1.45] {
        assert!(matches!(face.screen_hinter(pixels).unwrap().target(), Target::Mono));
        let ordinary = normal.screen_hinter(pixels).unwrap();
        assert!(matches!(ordinary.target(), Target::Smooth { mode: SmoothMode::Light, preserve_linear_metrics: true, .. }));
        let interpreter =
            HintingInstance::new(&glyphs, Size::new(pixels), face.location(), HintingOptions { engine: Engine::Interpreter, target: Target::Mono })
                .unwrap();
        for ch in "EveryThursday".chars() {
            let id = face.glyph_for(ch);
            let mut pen = FlipPen { path: BezPath::new(), room: usize::MAX, over: false, hinted: true };
            glyphs.get(GlyphId::new(id)).unwrap().draw(DrawSettings::hinted(&interpreter, false), &mut pen).unwrap();
            assert_eq!(db.hinted_outline(&face, id, pixels).unwrap().as_ref(), &pen.path, "{ch} at {pixels}");
        }
    }
}

#[test]
fn coverage_holds_exactly_the_mapped_characters() {
    let dir = Fonts::sample("exact-coverage");
    let sample = renamed(REGULAR);
    let parsed = skrifa::FontRef::new(&sample).unwrap();
    let cmap = parsed.charmap();
    let golden: Vec<_> = cmap.mappings().map(|(code, _)| code).collect();
    let collection_bytes = collection(&[sample.clone(), mapping_u30000(FAMILY)]);
    dir.write("pair.ttc", collection_bytes);
    dir.write("short.ttf", &sample[..100]);
    for (file, combined) in [(REGULAR_PATH, false), ("pair.ttc", true)] {
        let indexed = file_coverage(&dir.join(file));
        assert!(indexed.windows(2).all(|pair| pair[0].1 + 1 < pair[1].0));
        assert!(indexed.len() < golden.len() / 4);
        assert!(golden.iter().all(|&glyph| ranges_hold(&indexed, glyph)));
        for code in [0x0, 0x9, 0xE01, 0x17000, 0x30000, 0x10FFFF] {
            let expected = cmap.map(code).is_some() || combined && code == 0x30000;
            assert_eq!(ranges_hold(&indexed, code), expected, "{file}: {code:X}");
        }
    }
    for file in ["short.ttf", "readme.txt", "damaged.ttf", "missing.ttf"] {
        assert!(file_coverage(&dir.join(file)).is_empty(), "{file}");
    }
}

#[test]
fn coverage_stops_when_a_compaction_frees_too_little() {
    let limit = u32::try_from(Coverage::MAX_RANGES).unwrap();
    for stride in [2, 3] {
        let enough = stride == 2;
        let mut coverage = Coverage::default();
        let spans = if enough { limit / 2 } else { limit - 1 };
        for i in 0..spans {
            assert!(coverage.push(i * stride));
        }
        if enough {
            for point in (1..limit).step_by(2) {
                assert!(coverage.push(point));
            }
            assert!(coverage.push(limit + 1));
            assert_eq!(coverage.finish().as_ref(), &[(0, limit - 1), (limit + 1, limit + 1)]);
        } else {
            assert!(coverage.push(1));
            assert!(!coverage.push(stride + 1));
        }
    }
}

#[test]
fn coverage_refreshes_only_the_modified_member() {
    let files = Fonts::sample("invalidated-cmap");
    let fonts = files.db();
    let available = || fonts.family_maps(FAMILY, '\u{30000}');
    let reads = || fonts.coverage.lock().unwrap().reads;
    let mut update = mapping_u30000(FAMILY);
    update.resize(update.len() + 8, 0);
    assert!(!available());
    assert_eq!(reads(), 2);
    files.write(REGULAR_PATH, update);
    assert!(!available());
    for _ in 0..2 {
        assert_eq!(fonts.load_system_fonts(), 2);
        assert!(available());
        assert_eq!(reads(), 3);
    }
}

#[test]
fn a_rescan_keeps_the_character_maps_a_fallback_search_read() {
    let fixture = Fonts::sample("coverage-retention");
    fixture.write(REGULAR_PATH, mapping_u30000(FAMILY));
    let db = fixture.db();
    let primary = db.face(FALLBACK_FAMILY, "Regular").id();
    let request = |text| db.fallback_for(text, primary);
    assert_eq!(request('\u{30000}').unwrap().family, FAMILY);
    let count = || db.coverage.lock().unwrap().reads;
    let indexed_before = count();
    assert_eq!(indexed_before, 2);
    assert_eq!(db.load_system_fonts(), 2);
    assert!(request('\u{F0001}').is_none());
    assert_eq!(count(), indexed_before);
}

#[test]
fn coverage_of_installed_fonts_is_what_their_loaded_faces_map() {
    let fonts = Fonts::empty("host-fonts");
    fonts.write("probe.ttc", collection(&[renamed(REGULAR), mapping_u30000(FAMILY)]));
    let probe = fonts.join("probe.ttc");
    let hosts = [
        probe.as_path(),
        Path::new("/System/Library/Fonts/Helvetica.ttc"),
        Path::new("/System/Library/Fonts/Hiragino Sans GB.ttc"),
        Path::new("/System/Library/Fonts/Supplemental/Arial Unicode.ttf"),
        Path::new(r"C:\Windows\Fonts\arial.ttf"),
        Path::new(r"C:\Windows\Fonts\msyh.ttc"),
        Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
        Path::new("/usr/share/fonts/noto/NotoSans-Regular.ttf"),
    ];
    for host in hosts.into_iter().filter(|path| path.is_file()) {
        let bytes = std::fs::read(host).unwrap();
        let count = if let FileRef::Collection(ttc) = FileRef::new(&bytes).unwrap() { ttc.len() } else { 1 };
        let mapped = (0..count)
            .flat_map(|i| {
                let font = skrifa::FontRef::from_index(&bytes, i).unwrap();
                font.charmap().mappings().map(|(cp, _)| cp)
            })
            .collect::<std::collections::BTreeSet<_>>();
        let mut expected: Vec<(u32, u32)> = Vec::new();
        for cp in mapped {
            match expected.last_mut() {
                Some((_, end)) if *end + 1 == cp => *end = cp,
                _ => expected.push((cp, cp)),
            }
        }
        assert_eq!(file_coverage(host).as_ref(), &expected, "{}", host.display());
    }
}

/// Build a family-only name table. Put US English (0x0409) first, followed by each localized family
/// under its Windows language ID.
fn with_family_names(file: &str, names: &[(u16, &str)]) -> Vec<u8> {
    let mut records: Vec<_> = names.iter().map(|&(language, text)| (language, 1, text)).collect();
    records.push((0x0409, 2, "Regular"));
    custom_names(file, records)
}

fn custom_names(file: &str, mut records: Vec<(u16, u16, &str)>) -> Vec<u8> {
    records.sort_unstable_by_key(|r| (r.0, r.1));
    let head_size = 6 + 12 * records.len();
    let short = |value: usize| u16::try_from(value).unwrap().to_be_bytes();
    let mut name = vec![0; head_size];
    name[2..4].copy_from_slice(&short(records.len()));
    name[4..6].copy_from_slice(&short(head_size));
    for (offset, (language, id, text)) in (6..head_size).step_by(12).zip(records) {
        let text = utf16be(text);
        let fields =
            [3u16.to_be_bytes(), 1u16.to_be_bytes(), language.to_be_bytes(), id.to_be_bytes(), short(text.len()), short(name.len() - head_size)];
        for (field, value) in name[offset..][..12].as_chunks_mut::<2>().0.iter_mut().zip(fields) {
            field.copy_from_slice(&value);
        }
        name.extend_from_slice(&text);
    }
    let mut data = asset(file);
    let entry = table_entry(&data, b"name");
    let start = data.len().next_multiple_of(4);
    data.resize(start, 0);
    set32(&mut data, entry + 8, offset32(start));
    set32(&mut data, entry + 12, offset32(name.len()));
    data.extend_from_slice(&name);
    data
}

#[test]
fn chinese_fonts_are_listed_by_their_chinese_names_in_a_chinese_interface() {
    let folder = Fonts::sample("localized-collection");
    let english = "Sample Ming";
    let simplified = "示例明体";
    let traditional = "示例明體";
    folder.write(
        "localized.ttc",
        collection(&[renamed(SEMIBOLD), with_family_names(REGULAR, &[(0x0409, english), (0x0804, simplified), (0x0404, traditional)])]),
    );
    let db = folder.db();
    assert!(!has(&db.families(), simplified));
    assert!(has(&db.families(), english));
    for (locale, name) in [("en", english), ("zh-hans", simplified), ("zh-hant", traditional)] {
        let menu = db.families_in(locale);
        assert!(has(&menu, FAMILY));
        assert!(has(&menu, name));
        assert_eq!(has(&menu, english), locale == "en");
    }
    assert_eq!(db.localized_names("zh-hans"), [(english.to_owned(), simplified.to_owned())]);
    for name in [traditional, simplified] {
        assert!(db.has_family(name));
        assert_eq!(db.styles(name), ["Regular"]);
        assert_eq!(db.english_family(name).as_deref(), Some(english));
    }
    let regular = db.face(simplified, "Regular");
    assert_eq!((regular.family.as_str(), regular.index()), (english, 1));
    assert!(db.has_family(simplified));
    assert_eq!(db.face(traditional, "Bold").id(), regular.id());
}
#[test]
fn interface_language_preferences_respect_script_and_region() {
    let accepted = [("zh-hans", "zh-Hans"), ("zh-hans", "zh-SG"), ("zh-hant", "zh-HK"), ("ja", "ja-JP")];
    let rejected = [("zh-hans", "zh-TW"), ("zh-hant", "zh-Hans"), ("ja", "ko-KR"), ("en", "zh-Hans")];
    for (cases, expected) in [(accepted, true), (rejected, false)] {
        for (interface, tag) in cases {
            assert_eq!(name_language_matches(interface, tag), expected, "{interface} {tag}");
        }
    }
}

/// Patch the first 32 code page flags in a copy of the OS/2 table.
fn with_code_pages(data: &[u8], pages: u32) -> Vec<u8> {
    let mut font = data.to_vec();
    set32(table(&mut font, b"OS/2"), 78, pages);
    font
}

#[test]
fn east_asian_fonts_are_listed_for_the_asian_text_font_box() {
    let fonts = Fonts::sample("east-asian-menu");
    let han = "Sample Song";
    let localized = with_family_names(REGULAR, &[(0x409, han), (0x804, "示例宋体")]);
    fonts.write("han.ttf", with_code_pages(&localized, 1 << 18));
    let db = fonts.db();
    let names = || {
        let menu = db.east_asian_families();
        assert!(!has(&menu, FAMILY));
        menu.into_iter().filter(|entry| entry == han).count()
    };
    assert_eq!(names(), 1);
    assert!(!db.is_loaded(han));
    let installed = db.face(han, "Regular");
    assert!(installed.is_east_asian());
    assert_eq!(names(), 1);
}

#[test]
fn an_east_asian_faces_average_character_width_is_its_half_width_cell() {
    let fixture = Fonts::empty("east-asian-metrics");
    let ordinary = "Sample Latin";
    let han = "Sample Asian";
    fixture.write("ascii.ttf", with_family_names(REGULAR, &[(0x409, ordinary)]));
    fixture.write("han.ttf", with_code_pages(&with_family_names(REGULAR, &[(0x409, han)]), 1 << 18));
    let db = fixture.db();
    let latin = db.face(ordinary, "Regular");
    let asian = db.face(han, "Regular");
    assert_eq!(latin.upem, asian.upem);
    assert!(latin.upem > 0.0);
    assert!(!latin.is_east_asian());
    assert!(asian.is_east_asian());
    let width = asian.upem * 0.5;
    assert!(latin.avg_char_width > width);
    assert_eq!(asian.avg_char_width, width);
}

/// Scrolling the font menu must not populate the document font database. Check both retained byte
/// counts and weak references after each temporary preview is released.
#[test]
fn scrolling_releases_the_entire_visible_page() {
    let assets = Fonts::empty("visible-rows");
    let labels: Vec<_> = (0..48).map(|row| format!("View Face {row:03}")).collect();
    for name in &labels {
        for font in [BOLD, REGULAR] {
            assets.write(format!("{name}-{font}"), renamed_to(font, name));
        }
    }
    let db = assets.db();
    let resident = || (db.read_faces().len(), db.loaded_font_bytes());
    let empty = resident();
    let scroll = |rows: &[String]| {
        let before = resident();
        let active: Vec<_> = rows.iter().map(|name| db.preview_face(name).unwrap()).collect();
        for (face, label) in active.iter().zip(rows) {
            assert_eq!(&face.family, label);
            assert_eq!(face.style, "Regular");
            assert!(face.covers('P'));
            assert_eq!(Arc::strong_count(face), 1);
        }
        let refs: Vec<_> = active.iter().map(Arc::downgrade).collect();
        drop(active);
        assert!(refs.iter().all(|weak| weak.upgrade().is_none()));
        assert_eq!(resident(), before);
    };
    labels.windows(6).for_each(scroll);
    assert!(db.preview_face("Absent Family").is_none());
    let used = db.face(&labels[0], "Regular");
    assert!(resident().1 > empty.1);
    labels[1..].windows(6).rev().for_each(scroll);
    assert!(Arc::ptr_eq(&db.preview_face(&labels[0]).unwrap(), &used));
}

fn check_bold_alias(db: &FontDb, alias: &str) {
    assert!(db.has_family(alias));
    assert!(!db.is_loaded(alias));
    let menu = db.families();
    assert!(!has(&menu, alias));
    assert_eq!(db.styles(FAMILY), ["Regular", "Bold"]);
    let expected = db.face(alias, "Regular");
    for requested in ["Italic", "Regular", "Bold"] {
        let actual = db.face(&alias.to_ascii_lowercase(), requested);
        assert!(Arc::ptr_eq(&expected, &actual));
        assert_eq!(actual.family, FAMILY);
        assert_eq!(actual.style, "Bold");
    }
    assert!(db.is_loaded(alias));
    assert!(!has(&db.families(), alias));
    assert_eq!(db.face(FAMILY, "Regular").style, "Regular");
}

#[test]
fn full_face_alias_preserves_the_family_menu() {
    let dir = Fonts::sample("full-name-alias");
    check_bold_alias(&dir.db(), &format!("{FAMILY} Bold"));
}

/// Generate name records in memory from a bundled OFL face to test lookup without shipping another
/// binary.
fn named_face(file: &str, family: &str) -> Vec<u8> {
    let style = if file == BOLD { "Bold" } else { "Regular" };
    let full = format!("{family} {style}");
    let postscript = format!("{}-{style}", family.replace(' ', ""));
    custom_names(file, vec![(0x409, 1, family), (0x409, 2, style), (0x409, 4, &full), (0x409, 6, &postscript)])
}

fn list_marker(db: &FontDb, expected: &str) -> Arc<FontFace> {
    let text = db.face("Source Serif 4", "Regular");
    assert!(!text.covers('●'));
    let pick = || db.fallback_for('●', text.id()).unwrap();
    let result = pick();
    assert_ne!(text.id(), result.id());
    assert_eq!(result.family, expected);
    assert!(result.covers('●'));
    assert_eq!(result.id(), pick().id());
    result
}

#[test]
fn switching_system_access_reselects_list_markers() {
    let catalog = Fonts::empty("marker-style");
    let family = "Times New Roman";
    for source in [BOLD, REGULAR] {
        catalog.write(source, named_face(source, family));
    }
    let db = catalog.db();
    db.set_system_fallback(false);
    assert!(!db.is_loaded(family));
    list_marker(&db, FALLBACK_FAMILY);
    assert!(!db.is_loaded(family));
    db.set_system_fallback(true);
    let normal = list_marker(&db, family);
    assert_ne!(db.fallback_for('●', normal.id()).unwrap().id(), normal.id());
    let base = db.face("Source Serif 4", "Regular").id();
    let heavy = db.fallback_styled('●', base, true, false).unwrap();
    assert_eq!(heavy.family, family);
    assert!(heavy.weight >= 600.0 && heavy.covers('●'));
    assert_eq!(db.fallback_for('A', base).unwrap().family, FALLBACK_FAMILY);
}

#[test]
fn bundled_marker_needs_no_installed_fonts() {
    let db = FontDb::with_font_dirs(Vec::new());
    db.set_system_fallback(false);
    list_marker(&db, FALLBACK_FAMILY);
}

#[test]
fn family_name_alone_cannot_supply_a_missing_marker() {
    let family = "Times New Roman";
    let db = FontDb::with_font_dirs(Vec::new());
    db.set_system_fallback(false);
    let before = list_marker(&db, FALLBACK_FAMILY);
    db.add_document_fonts(vec![(named_face(SERIF, family), family.into())]);
    let incomplete = db.face(family, "Regular");
    assert!(!incomplete.covers('●'));
    let after = list_marker(&db, FALLBACK_FAMILY);
    assert_ne!(after.id(), incomplete.id());
    assert_eq!(after.id(), before.id());
}

/// Extend the face's U+2610–U+2611 range to include the crossed ballot box at U+2612. The next range
/// begins at U+2615.
fn with_every_ballot_box(family: &str) -> Vec<u8> {
    let mut data = named_face(REGULAR, family);
    set_cmap_range(&mut data, (0x2610, 0x2611), (0x2610, 0x2612));
    data
}

#[test]
fn a_check_box_draws_every_state_in_one_face() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    let base = db.face("Inter", "Regular");
    let boxes = ['☐', '☑', '☒'];
    assert!(!base.covers(boxes[0]));
    let id = base.id();
    let mixed = ['☐', 'A'];
    let mixed_face = db.fallback_for_diagram(&mixed, id, false).unwrap();
    db.add_document_fonts(vec![
        (named_face(SERIF, "Apple Symbols"), "Apple Symbols".into()),
        (with_every_ballot_box("DejaVu Sans"), "DejaVu Sans".into()),
    ]);
    let by_run = db.fallback_for_run(&boxes[..2], id, false, false).unwrap();
    for glyph in boxes {
        assert_eq!(db.fallback_for(glyph, id).unwrap().id(), by_run.id());
        for serif in [false, true] {
            assert_eq!(db.fallback_for_diagram(&[glyph], id, serif).unwrap().id(), by_run.id());
            assert_eq!(db.fallback_for_diagram(&['☐', '☑', '☐'], id, serif).unwrap().id(), by_run.id());
        }
    }
    assert_eq!(db.fallback_for_diagram(&mixed, id, false).unwrap().id(), mixed_face.id());
    assert_ne!(db.fallback_for_diagram(&boxes[..1], by_run.id(), false).unwrap().id(), by_run.id());
}

#[test]
fn a_bold_check_box_draws_every_state_in_one_face() {
    let family = "DejaVu Sans";
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    let id = db.face("Inter", "Regular").id();
    db.add_document_fonts(vec![(with_every_ballot_box(family), family.into()), (named_face(BOLD, family), family.into())]);
    let glyphs = ['☐', '☑', '☒'];
    let run = db.fallback_for_run(&glyphs[..2], id, true, false).unwrap();
    for glyph in glyphs {
        let styled = db.fallback_styled(glyph, id, true, false).unwrap();
        assert_eq!(styled.id(), run.id());
    }
    let diagram = db.fallback_for_diagram(&glyphs[..1], id, false).unwrap();
    let bold = db.face(&diagram.family, "Bold");
    assert!(bold.covers('☐'));
    assert!(!bold.covers('☒'));
    for (label, enabled) in [('☐', false), ('A', true)] {
        assert_eq!(bold.can_style_fallback(&diagram, &[label]), enabled);
    }
}

#[test]
fn ballot_boxes_load_an_installed_symbol_face() {
    let fonts = Fonts::empty("symbol-coverage");
    let partial = "Apple Symbols";
    let complete = "DejaVu Sans";
    fonts.write("1-partial.ttf", named_face(SERIF, partial));
    fonts.write("2-complete.ttf", with_every_ballot_box(complete));
    let db = fonts.db();
    let primary = db.face("Inter", "Regular").id();
    let resolve = |glyph| db.fallback_for(glyph, primary).unwrap();
    db.set_system_fallback(false);
    assert_ne!(resolve('☐').family, complete);
    assert!(!db.is_loaded(complete));
    db.set_system_fallback(true);
    let box_face = resolve('☐');
    assert_eq!(box_face.family, complete);
    for glyph in ['☑', '☒'] {
        assert_eq!(resolve(glyph).id(), box_face.id());
    }
    assert!(!db.is_loaded(partial));
}

#[test]
fn a_check_box_keeps_one_face_when_a_symbol_face_loads_during_its_search() {
    let fonts = Fonts::empty("symbol-load-race");
    fonts.write("catalog.ttf", with_every_ballot_box("Segoe UI Symbol"));
    let prioritized = "Apple Symbols";
    let new_face = with_every_ballot_box(prioritized);
    let db = fonts.db();
    let base = db.face("Inter", "Regular").id();
    let reads = || db.coverage.lock().unwrap().reads;
    let initial = reads();
    std::thread::scope(|scope| {
        // Hold loading until the lookup has read the cmap of the cataloged face.
        let loading = db.loading.lock().unwrap();
        let inflight = scope.spawn(|| db.fallback_for('☐', base));
        let timeout = Instant::now() + Duration::from_secs(5);
        let waiting = loop {
            if inflight.is_finished() || Instant::now() >= timeout {
                break false;
            }
            if reads() > initial {
                break true;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        db.add_fonts(vec![(new_face, None)]);
        drop(loading);
        assert!(inflight.join().unwrap().is_some());
        assert!(waiting, "the first fallback never reached the installed font");
    });
    let first = db.fallback_for('☐', base).unwrap();
    assert_eq!(first.family, prioritized);
    for glyph in ['☑', '☒'] {
        assert_eq!(db.fallback_for(glyph, base).unwrap().id(), first.id());
    }
}

#[test]
fn a_bold_run_of_check_boxes_keeps_one_face_when_a_symbol_face_loads_during_its_style_lookup() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    let id = db.face("Inter", "Regular").id();
    let priority = "Apple Symbols";
    let initial = "DejaVu Sans";
    db.add_document_fonts(vec![(with_every_ballot_box(initial), initial.into())]);
    let bytes = with_every_ballot_box(priority);
    let generation = db.generation();
    *db.run_style_hook.lock().unwrap() = Some(Box::new(move |fonts| {
        fonts.add_fonts(vec![(bytes, None)]);
    }));
    let state = ['☐', '☑', '☒'];
    let resolve = || db.fallback_for_run(&state, id, true, false).unwrap();
    let _first = resolve();
    assert!(db.run_style_hook.lock().unwrap().is_none());
    assert_eq!(db.generation(), generation);
    let after_insert = resolve();
    assert_eq!(after_insert.family, priority);
    for glyph in state {
        assert_eq!(db.fallback_styled(glyph, id, true, false).unwrap().id(), after_insert.id());
    }
}

#[test]
fn catalog_postscript_names() {
    let fonts = Fonts::empty("postscript");
    for (filename, source) in [("one.ttf", REGULAR), ("two.ttf", BOLD)] {
        let mut bytes = renamed(source);
        rename_in_table(&mut bytes, "SourceSans3", "SysfontSans");
        fonts.write(filename, bytes);
    }
    check_bold_alias(&fonts.db(), "SysfontSans-Bold");
}

#[test]
fn generic_fallback_uses_verified_catalog_paths_without_family_bias() {
    let folder = Fonts::empty("priority-index");
    let other = "hELVETICA nEUE";
    let covers_target = |family| {
        let mut face = named_face(REGULAR, family);
        set_cmap_range(&mut face, (0x1F916, 0x1F916), (0x30000, 0x30000));
        face
    };
    folder.write("00-first.ttf", covers_target("Arial"));
    folder.write("99-last.ttf", covers_target(other));
    let db = folder.db();
    let base = db.face(FALLBACK_FAMILY, "Regular").id();
    let selected = db.fallback_for('\u{30000}', base).unwrap();
    assert_eq!(selected.family, "Arial");
    assert!(!db.is_loaded(other));
}

#[test]
fn refresh_rechecks_changed_font_coverage_and_discards_negative_results() {
    let names = [("body.ttf", "Times New Roman"), ("symbol.ttf", "Arial")];
    let folder = Fonts::empty("coverage-refresh");
    for (path, family) in names {
        folder.write(path, named_face(SERIF, family));
    }
    let catalog = folder.db();
    let keep = "Source Serif 4";
    catalog.faces.write().unwrap().retain(|item| item.family == keep);
    let base = catalog.face(keep, "Regular").id();
    let choose = || catalog.fallback_for('\u{25cf}', base);
    for _ in 0..2 {
        assert!(choose().is_none());
        assert!(names.iter().all(|(_, name)| !catalog.is_loaded(name)));
    }
    let (path, family) = names[1];
    catalog.sys.lock().unwrap().tried.insert(family);
    folder.write(path, named_face(REGULAR, family));
    catalog.load_system_fonts();
    assert_eq!(catalog.sys.lock().unwrap().tried.len(), 0);
    assert_eq!(choose().as_ref().map(|item| item.family.as_str()), Some(family));
}

/// Finish a pending search after refreshing the font list. Discard negative results from the
/// previous generation in both caches.
#[test]
fn rescan_between_system_search_and_cache_publication_retries_the_missing_glyph() {
    let dir = Fonts::empty("rescan-at-publication");
    let db = dir.db();
    let base = db.face(FALLBACK_FAMILY, "Regular").id();
    let before = db.read_faces().len();
    let requested = '\u{F0070}';
    let alias = "Fresh Catalog";
    let path = dir.join("late-face.ttf");
    assert_eq!(db.load_system_fonts(), 0);
    *db.system_miss_hook.lock().unwrap() = Some(Box::new(move |db| {
        let cp = requested as u32;
        std::fs::write(path, mapping(REGULAR, alias, cp, cp)).unwrap();
        assert_eq!(db.load_system_fonts(), 1);
        assert!(db.has_family(alias));
        assert_eq!(db.read_faces().len(), before);
    }));
    let fetch = || db.fallback_for(requested, base);
    assert!(fetch().is_none());
    assert!(!db.sys.lock().unwrap().misses.contains(&requested));
    assert_eq!(fetch().unwrap().family, alias);
}

/// Diagram labels favor matching serif style. Body runs use registration order. A change in user
/// fonts must invalidate both cached decisions.
#[test]
fn fallback_order_matches_primary_font_serif_nature() {
    use crate::fontdb::fallback_data::fallback_order;

    let fonts = Fonts::empty("serif-preference");
    let pair = ['\u{F0010}', '\u{F0011}'];
    let families = ["Test Gothic 1", "Test Mincho 1"];
    for (i, family) in families.into_iter().enumerate() {
        fonts.write(format!("{i}.ttf"), mapping(REGULAR, family, pair[0] as u32, pair[1] as u32));
    }
    let db = fonts.db();
    db.set_system_fallback(false);
    let mut orders = Vec::new();
    for (serif, (query, expected)) in ["Source Sans 3", "Source Serif 4"].into_iter().zip(families).enumerate() {
        let primary = db.face(query, "Regular");
        assert_eq!(primary.is_serif(), serif == 1);
        assert_eq!(db.face(expected, "Regular").is_serif(), serif == 1);
        for family in families {
            db.face(family, "Regular");
        }
        assert_eq!(db.fallback_for_diagram(&pair, primary.id(), primary.is_serif()).unwrap().family, expected);
        let available = db.read_faces();
        let ordinary: Vec<_> = fallback_order(&available, primary.id(), false, None)
            .into_iter()
            .filter(|f| families.contains(&f.family.as_str()))
            .map(|f| f.id())
            .collect();
        assert_eq!(ordinary.len(), 2);
        orders.push(ordinary);
    }
    assert_eq!(orders[0], orders[1]);

    let primary = db.face("Source Serif 4", "Regular").id();
    let user_pair = ['\u{F0001}', '\u{F0002}'];
    let users = ["User1 Gothic1", "User2 Mincho2"];
    for (index, family) in users.into_iter().enumerate() {
        let count = db.read_faces().len();
        if index > 0 {
            db.remove_user_font(users[index - 1]).unwrap();
        }
        db.install_font("installed.ttf", &mapping(REGULAR, family, user_pair[0] as u32, user_pair[1] as u32)).unwrap();
        assert_eq!(db.read_faces().len(), count + usize::from(index == 0));
        assert_eq!(db.fallback_for(user_pair[0], primary).unwrap().family, family);
        assert_eq!(db.fallbacks.read().unwrap().generation, db.generation());
        assert_eq!(db.fallback_for_run(&user_pair, primary, false, false).unwrap().family, family);
    }
}

#[test]
fn diagram_fallback_checks_system_fonts_when_loaded_face_mismatches_serif() {
    let dir = Fonts::empty("matching-diagram-face");
    let full = ['\u{F0020}', '\u{F0021}'];
    let covered = |family| mapping(REGULAR, family, full[0] as u32, full[1] as u32);
    let ignored = "AA Sys Mincho";
    let expected = "Sys Gothic 11";
    let initial = "Load Mincho 1";
    dir.write("00-priority.ttf", renamed_to(REGULAR, "Malgun Gothic"));
    dir.write("10-wrong.ttf", covered(ignored));
    dir.write("20-right.ttf", covered(expected));
    let db = dir.db();
    db.add_document_fonts(vec![(covered(initial), initial.into())]);
    assert!(db.face(initial, "Regular").is_serif());
    for run in [&full[..1], &full] {
        let hit = db.fallback_for_diagram(run, 0, false).unwrap();
        assert_eq!(hit.family, expected);
        assert!(!hit.is_serif());
        assert!(!db.is_loaded("Malgun Gothic"));
    }
    let excluded = db.face(expected, "Regular").id();
    assert_eq!(db.fallback_for_diagram(&full[..1], excluded, false).unwrap().family, initial);
}

#[test]
fn diagram_fallback_caches_a_mismatched_loaded_face_after_system_search() {
    let fonts = Fonts::empty("diagram-lookup-cache");
    let pair = ['\u{F0130}', '\u{F0131}'];
    let face = |family| mapping(REGULAR, family, pair[0] as u32, pair[1] as u32);
    fonts.write("catalog.ttf", face("Cache Gothic1"));
    let db = fonts.db();
    db.add_document_fonts(vec![(face("Loaded Gothic"), "Loaded Gothic".into())]);
    let primary = db.face("Source Serif 4", "Regular").id();
    let look = || db.fallback_for_diagram(&pair, primary, true).unwrap();
    let search_count = || db.diagram_searches.load(std::sync::atomic::Ordering::Relaxed);
    let map_reads = || db.coverage.lock().unwrap().reads;
    let initial = look();
    assert_eq!((initial.family.as_str(), search_count()), ("Loaded Gothic", 1));
    let indexed = map_reads();
    assert!(indexed > 0);
    assert_eq!(look().id(), initial.id());
    assert_eq!((search_count(), map_reads()), (1, indexed));

    let family = ["User Mincho 1", "User Mincho 2"];
    for (index, name) in family.into_iter().enumerate() {
        let before = db.read_faces().len();
        if index == 1 {
            db.remove_user_font(family[0]).unwrap();
        }
        db.install_font("Fixture.ttf", &face(name)).unwrap();
        assert_eq!(db.read_faces().len(), before + usize::from(index == 0));
        assert_eq!((look().family.as_str(), search_count()), (name, index as u64 + 2));
    }
}

#[test]
fn diagram_fallback_skips_stale_cache_publish_when_add_font_arrives_between_selection_and_publication() {
    let cases = [
        (0xF_0040, REGULAR, "Load Mincho A", "New Gothic AA", false),
        (0xF_0060, ITALIC, "Load Gothic C", "New Gothic CC", false),
        (0xF_0050, REGULAR, "Load Mincho B", "New Gothic BB", true),
    ];
    for (start, source, initial, arriving, during_publish) in cases {
        let db = FontDb::with_font_dirs(vec![]);
        let primary = db.face("Source Sans 3", "Regular");
        assert!(!primary.is_serif());
        assert!(db.add_font(mapping(source, initial, start, start + 1)) > 0);
        let newer = mapping(REGULAR, arriving, start, start + 1);
        let slot = if during_publish { &db.diagram_publish_hook } else { &db.diagram_search_hook };
        *slot.lock().unwrap() = Some(Box::new(move |db| assert!(db.add_font(newer) > 0)));
        let original_generation = db.generation();
        let run = [start, start + 1].map(|cp| char::from_u32(cp).unwrap());
        let resolve = || db.fallback_for_diagram(&run, primary.id(), false).unwrap();

        assert_eq!(resolve().family, initial);
        assert_eq!(db.generation(), original_generation);
        assert_ne!(db.diagram_fallbacks.read().unwrap().faces, db.read_faces().len(), "{initial}");
        let second = resolve();
        assert_eq!(second.family, arriving);
        assert_eq!(db.diagram_fallbacks.read().unwrap().faces, db.read_faces().len());
        let reads = || db.diagram_searches.load(std::sync::atomic::Ordering::Relaxed);
        let before = reads();
        assert_eq!(resolve().id(), second.id());
        assert_eq!(reads(), before);
    }
}
