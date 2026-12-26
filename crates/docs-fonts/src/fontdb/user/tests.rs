//! Registry, storage, and web-font boundary tests using local font assets.
use std::{fs, io, path::PathBuf, sync::Barrier};

use super::{
    BAD_COLLECTION, FONT_FILE_EXTS, FontDb, MAX_DECODED_BYTES, MAX_FONT_FILE_BYTES, TOO_MANY_POINTS, UserFont, UserFontError, UserFonts,
    decode_font_file, is_font_file_name, stored_name, unique_name, write_unique,
};
use crate::fontdb::FALLBACK_FAMILY;

pub(crate) use crate::fontdb::tests::sysfonts::renamed_to as renamed;

const FAMILY: &str = "Registry Sans";
const REGULAR: &str = "SourceSans3-Regular.ttf";
const BOLD: &str = "SourceSans3-Bold.ttf";
const TRUETYPE: [u8; 4] = [0, 1, 0, 0];

fn isolated_db() -> FontDb {
    FontDb::with_font_dirs(Vec::new())
}

fn regular() -> Vec<u8> {
    renamed(REGULAR, FAMILY)
}

struct Sandbox(tempfile::TempDir);

impl Sandbox {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn child(&self, leaf: &str) -> PathBuf {
        self.0.path().join(leaf)
    }
}

struct SfntTable<'a> {
    tag: [u8; 4],
    bytes: &'a [u8],
}

fn sfnt_directory(font: &[u8]) -> impl Iterator<Item = SfntTable<'_>> {
    let count = usize::from(u16::from_be_bytes(font[4..6].try_into().unwrap()));
    font[12..12 + 16 * count].as_chunks::<16>().0.iter().map(|entry| {
        let tag = entry[..4].try_into().unwrap();
        let start = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(entry[12..].try_into().unwrap()) as usize;
        SfntTable { tag, bytes: &font[start..start + length] }
    })
}

pub(crate) fn tables(font: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    sfnt_directory(font).map(|entry| (entry.tag, entry.bytes.to_vec())).collect()
}

fn be16(bytes: &mut [u8], offset: usize, value: usize) {
    bytes[offset..offset + 2].copy_from_slice(&u16::try_from(value).unwrap().to_be_bytes());
}

fn be32(bytes: &mut [u8], offset: usize, value: usize) {
    bytes[offset..offset + 4].copy_from_slice(&u32::try_from(value).unwrap().to_be_bytes());
}

fn unpacked_size(entries: &[SfntTable<'_>]) -> usize {
    12 + 16 * entries.len() + entries.iter().map(|entry| entry.bytes.len().next_multiple_of(4)).sum::<usize>()
}

/// WOFF 1 can store a table at its original size. Emit records directly
/// into their final slots, followed by the aligned font table data.
fn woff(font: &[u8]) -> Vec<u8> {
    let mut entries: Vec<_> = sfnt_directory(font).collect();
    entries.sort_unstable_by_key(|entry| entry.tag);
    let mut data = vec![0; 44 + 20 * entries.len()];
    data[..4].copy_from_slice(b"wOFF");
    data[4..8].copy_from_slice(&font[..4]);
    be16(&mut data, 12, entries.len());
    be32(&mut data, 16, unpacked_size(&entries));
    be16(&mut data, 20, 1);

    for (index, entry) in entries.into_iter().enumerate() {
        let offset = data.len();
        let record = &mut data[44 + 20 * index..64 + 20 * index];
        record[..4].copy_from_slice(&entry.tag);
        be32(record, 4, offset);
        be32(record, 8, entry.bytes.len());
        be32(record, 12, entry.bytes.len());
        let sum = entry.bytes.chunks(4).enumerate().fold(0u32, |sum, (index, chunk)| {
            // The checksum adjustment in 'head' is treated as zero.
            if entry.tag == *b"head" && index == 2 {
                sum
            } else {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                sum.wrapping_add(u32::from_be_bytes(word))
            }
        });
        record[16..].copy_from_slice(&sum.to_be_bytes());
        data.extend_from_slice(entry.bytes);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    let size = data.len();
    be32(&mut data, 8, size);
    data
}

/// Append uncompressed Brotli meta-blocks. The first header includes the
/// one-bit window setting. Each data block begins on the following byte.
fn stored_brotli(dst: &mut Vec<u8>, bytes: &[u8]) {
    for (index, block) in bytes.chunks(65_536).enumerate() {
        let len_shift = if index == 0 { 4 } else { 3 };
        let header = (((block.len() - 1) as u32) | 0x1_0000) << len_shift;
        dst.extend_from_slice(&header.to_le_bytes()[..3]);
        dst.extend_from_slice(block);
    }
    dst.push(if bytes.is_empty() { 0b110 } else { 0b11 });
}

fn uint_base128(value: usize, dst: &mut Vec<u8>) {
    let value = u32::try_from(value).unwrap();
    let mut started = false;
    for shift in [28, 21, 14, 7, 0] {
        let group = ((value >> shift) & 0x7f) as u8;
        if shift == 0 {
            dst.push(group);
        } else if started || group != 0 {
            dst.push(group | 0x80);
            started = true;
        }
    }
}

fn uint_255(value: u16, dst: &mut Vec<u8>) {
    match value {
        0..=252 => dst.push(value as u8),
        253..=505 => dst.extend_from_slice(&[255, (value - 253) as u8]),
        506..=761 => dst.extend_from_slice(&[254, (value - 506) as u8]),
        _ => {
            dst.push(253);
            dst.extend_from_slice(&value.to_be_bytes());
        }
    }
}

fn woff2_envelope(flavor: &[u8], entries: usize, directory: &[u8], raw: &[u8], sfnt_bytes: usize) -> Vec<u8> {
    let mut output = vec![0; 48];
    output[..4].copy_from_slice(b"wOF2");
    output[4..8].copy_from_slice(flavor);
    be16(&mut output, 12, entries);
    be32(&mut output, 16, sfnt_bytes);
    be16(&mut output, 24, 1);

    output.extend_from_slice(directory);
    let compressed_start = output.len();
    stored_brotli(&mut output, raw);
    let compressed_bytes = output.len() - compressed_start;
    let file_bytes = output.len().next_multiple_of(4);
    be32(&mut output, 20, compressed_bytes);
    be32(&mut output, 8, file_bytes);
    output.resize(file_bytes, 0);
    output
}

fn woff2(font: &[u8]) -> Vec<u8> {
    let entries: Vec<_> = sfnt_directory(font).collect();
    let mut directory = Vec::with_capacity(entries.len() * 8);
    let mut raw = Vec::with_capacity(font.len());
    for entry in &entries {
        // Use explicit tags. For the outline and location tables, version
        // three specifies that their source bytes are used without a transform.
        directory.push(if matches!(&entry.tag, b"glyf" | b"loca") { 0xff } else { 0x3f });
        directory.extend_from_slice(&entry.tag);
        uint_base128(entry.bytes.len(), &mut directory);
        raw.extend_from_slice(entry.bytes);
    }
    woff2_envelope(&font[..4], entries.len(), &directory, &raw, unpacked_size(&entries))
}

fn woff_short_stream(declared_table_bytes: u32) -> Vec<u8> {
    const EMPTY_ZLIB: [u8; 8] = [0x78, 0x9c, 3, 0, 0, 0, 0, 1];
    let mut file = vec![0; 72];
    file[..4].copy_from_slice(b"wOFF");
    file[4..8].copy_from_slice(&TRUETYPE);
    be32(&mut file, 8, 72);
    be16(&mut file, 12, 1);
    file[16..20].copy_from_slice(&declared_table_bytes.saturating_add(28).to_be_bytes());
    be16(&mut file, 20, 1);
    file[44..48].copy_from_slice(b"glyf");
    be32(&mut file, 48, 64);
    be32(&mut file, 52, EMPTY_ZLIB.len());
    file[56..60].copy_from_slice(&declared_table_bytes.to_be_bytes());
    file[64..].copy_from_slice(&EMPTY_ZLIB);
    file
}

/// One transformed glyph, with the selected contour declaration. Leave out
/// coordinate data so any fixture accepted by preflight has no usable outline.
fn glyph_fixture(contours: u16, points_per_contour: u16) -> Vec<u8> {
    let simple_contours = if contours == u16::MAX { 0 } else { usize::from(contours) };
    let mut encoded_count = Vec::new();
    uint_255(points_per_contour, &mut encoded_count);
    let count_bytes = encoded_count.repeat(simple_contours);
    let flags = simple_contours * usize::from(points_per_contour);
    let lengths = [2, count_bytes.len(), flags, 0, 0, 4, 0];
    let mut outline = vec![0; 36];
    be16(&mut outline, 4, 1);
    for (index, length) in lengths.into_iter().enumerate() {
        be32(&mut outline, 8 + 4 * index, length);
    }
    outline.extend_from_slice(&contours.to_be_bytes());
    outline.extend(count_bytes);
    outline.resize(outline.len() + flags, 1);
    outline.extend_from_slice(&[0; 4]);

    let mut directory = vec![10];
    uint_base128(4096, &mut directory);
    uint_base128(outline.len(), &mut directory);
    directory.extend_from_slice(&[11, 8, 0]);
    woff2_envelope(&TRUETYPE, 2, &directory, &outline, 12 + 32 + 4096 + 8)
}

fn collection_fixture<'a>(table_count: usize, faces: impl ExactSizeIterator<Item = &'a [u16]>) -> Vec<u8> {
    let mut dir = Vec::with_capacity(table_count * 6);
    for tag in 0..table_count as u32 {
        dir.push(63);
        dir.extend_from_slice(&tag.to_be_bytes());
        dir.push(4);
    }
    dir.extend_from_slice(&TRUETYPE); // TTC version 1
    uint_255(faces.len().try_into().unwrap(), &mut dir);
    for tables in faces {
        uint_255(tables.len().try_into().unwrap(), &mut dir);
        dir.extend_from_slice(&TRUETYPE);
        for &index in tables {
            uint_255(index, &mut dir);
        }
    }
    woff2_envelope(b"ttcf", table_count, &dir, &vec![0; table_count * 4], table_count * 4 + 1024)
}

#[test]
fn woff_budget_uses_the_directory_before_decode() {
    for amount in [MAX_DECODED_BYTES as u32 + 1, u32::MAX] {
        let refusal = decode_font_file(&woff_short_stream(amount)).unwrap_err();
        assert!(matches!(refusal, UserFontError::TooLarge { .. }), "{amount}: {refusal}");
        assert!(refusal.to_string().contains("unpacked limit 128 MB"));
    }
    assert!(matches!(decode_font_file(&woff_short_stream(64)), Err(UserFontError::BadWebFont(_))));
}

#[test]
fn woff2_limits_the_sum_of_points_across_contours() {
    let excessive = glyph_fixture(2, 40_000);
    assert_eq!(decode_font_file(&excessive), Err(UserFontError::BadWebFont(TOO_MANY_POINTS.to_owned())));

    for (contours, points) in [(2, 3), (u16::MAX, 0)] {
        let code = decode_font_file(&glyph_fixture(contours, points));
        assert!(matches!(code, Err(UserFontError::BadWebFont(message)) if message != TOO_MANY_POINTS));
    }
}

#[test]
fn unsigned_contour_counts_contribute_to_the_outline_budget() {
    for contour_count in [0x7fff, 0x8000, 0xfffe] {
        let expected = Err(UserFontError::BadWebFont(TOO_MANY_POINTS.to_owned()));
        assert_eq!(decode_font_file(&glyph_fixture(contour_count, 3)), expected, "{contour_count:#x}");
    }
}

#[test]
fn collection_directory_budget_accounts_for_shared_tables_in_every_face() {
    let references: Vec<u16> = (0..2_000).collect();
    let many_faces = std::iter::repeat_n(references.as_slice(), 600);
    let refusal = Err(UserFontError::BadWebFont(BAD_COLLECTION.to_owned()));
    assert_eq!(decode_font_file(&collection_fixture(references.len(), many_faces)), refusal);
}

#[test]
fn collection_tables_can_be_shared_across_faces_but_not_repeated_within_one() {
    let complete: &[u16] = &[0, 1, 2];
    let duplicate: &[u16] = &[0, 1, 1];
    let refusal = Err(UserFontError::BadWebFont(BAD_COLLECTION.to_owned()));
    assert_eq!(decode_font_file(&collection_fixture(3, [complete, duplicate].into_iter())), refusal);
    assert_ne!(decode_font_file(&collection_fixture(3, [complete, complete].into_iter())), refusal);
}

#[test]
fn registering_a_session_font_changes_resolution_and_advances() {
    let fonts = isolated_db();
    let revision = fonts.generation();
    assert!(!fonts.has_family(FAMILY));
    let installed = fonts.install_font("registry.ttf", &regular()).unwrap();
    assert_eq!(installed.font.file, "registry.ttf");
    assert_eq!(installed.font.families(), [FAMILY]);
    assert_eq!((installed.font.path.as_ref(), installed.warning()), (None, None));
    assert!(fonts.generation() > revision);
    assert!(fonts.families().iter().any(|name| name == FAMILY));
    assert!(fonts.has_family(FAMILY));

    let chosen = fonts.face(FAMILY, "Regular");
    let bundled = fonts.face("Source Sans 3", "Regular");
    assert_eq!(chosen.family, FAMILY);
    for letter in ['W', 'g', 'i'] {
        let glyph = chosen.glyph_for(letter);
        assert_ne!(glyph, 0);
        assert_eq!(chosen.advance(glyph), bundled.advance(bundled.glyph_for(letter)), "{letter}");
    }
    assert_eq!(fonts.user_fonts(), [installed.font]);
}

#[test]
fn registration_and_removal_cannot_replace_a_bundled_face() {
    let fonts = isolated_db();
    let bundled = || fonts.face("Source Sans 3", "Regular").id();
    let original = bundled();
    let untouched = renamed(REGULAR, "Source Sans 3");
    let added = fonts.install_font("copy.ttf", &untouched);
    assert!(matches!(added, Err(UserFontError::AlreadyAvailable(_))));
    let removed = fonts.remove_user_font("Source Sans 3");
    assert!(matches!(removed, Err(UserFontError::NotUserFont(_))));
    assert_eq!(bundled(), original);
    assert!(fonts.has_family("Source Sans 3"));
    assert!(fonts.user_fonts().is_empty());
}

#[test]
fn failed_font_imports_do_not_publish_a_family() {
    let fonts = isolated_db();
    let original_families = fonts.families();
    let original_revision = fonts.generation();
    let file = regular();
    let bad_inputs: &[&[u8]] = &[
        b"",
        b"just a filename.ttf",
        b"\0\x01\0\0",
        b"\0\x01\0\0\xff\xff\0\0\0\0\0\0",
        b"ttcf\0\x01\0\0\xff\xff\xff\xff",
        b"OTTO\0\x01",
        b"wOFF\0\x01\0\0\0\0\0\x08",
        b"wOF2\0\x01\0\0\xff\xff\xff\xff\0\x05",
        &file[..file.len() / 3],
    ];
    for (index, data) in bad_inputs.iter().enumerate() {
        assert!(fonts.install_font("broken.ttf", data).is_err(), "invalid input {index}");
        assert_eq!(fonts.generation(), original_revision);
    }
    assert_eq!(fonts.families(), original_families);
    assert!(fonts.user_fonts().is_empty());

    let mut excessive = vec![0; MAX_FONT_FILE_BYTES + 1];
    excessive[..TRUETYPE.len()].copy_from_slice(&TRUETYPE);
    let error = fonts.install_font("above-input-limit.ttf", &excessive).unwrap_err();
    assert_eq!(error, UserFontError::TooLarge { bytes: excessive.len() });
    assert!(error.to_string().contains("file limit 50 MB"));
    assert_eq!(fonts.generation(), original_revision);
}

#[test]
fn mutations_of_web_font_envelopes_preserve_the_registry_invariants() {
    let font = regular();
    // Reuse a single mutable buffer per envelope. Some mutations affect
    // only font metadata and can still produce a valid font.
    for mut encoded in [woff(&font), woff2(&font)] {
        let fonts = isolated_db();
        let initial_families = fonts.families().len();
        let len = encoded.len();
        for length in [8, 20, 44, 47, 48, 60, 100, 300, len / 2, len - 1] {
            let revision = fonts.generation();
            if fonts.install_font("cutoff.ttf", &encoded[..length]).is_err() {
                assert_eq!(fonts.generation(), revision, "prefix of {length} bytes");
            }
        }
        for offset in 4..200 {
            encoded[offset] ^= 0xa5;
            let revision = fonts.generation();
            if fonts.install_font("altered.ttf", &encoded).is_err() {
                assert_eq!(fonts.generation(), revision, "directory byte {offset}");
            }
            encoded[offset] ^= 0xa5;
        }
        let registered: usize = fonts.user_fonts().iter().map(|font| font.families().len()).sum();
        assert_eq!(fonts.families().len(), initial_families + registered);
    }
}

#[test]
fn both_web_font_formats_install_as_normal_truetype_faces() {
    let source = regular();
    for (extension, bytes) in [("woff", woff(&source)), ("woff2", woff2(&source))] {
        let fonts = isolated_db();
        let name = format!("preview.{extension}");
        assert!(is_font_file_name(&name));
        assert!(FONT_FILE_EXTS.contains(&extension));
        let added = fonts.install_font(&name, &bytes).unwrap_or_else(|error| panic!("{extension}: {error}"));
        assert_eq!(added.font.file, "preview.ttf");
        let face = fonts.face(FAMILY, "Regular");
        assert_eq!(face.family, FAMILY);
        assert_ne!(face.glyph_for('g'), 0);
    }
}

#[test]
fn reopening_the_store_restores_styles_and_removing_the_family_clears_them() {
    let sandbox = Sandbox::new();
    let folder = sandbox.child("fonts");
    let editor = isolated_db();
    assert_eq!(editor.load_user_fonts(&folder), (Vec::new(), Vec::new()));
    let web_bold = woff2(&renamed(BOLD, FAMILY));
    let bold = editor.install_font("../../wrong folder/Registry Bold?.woff2", &web_bold).unwrap();
    assert!(bold.warning().is_none());
    let bold_path = bold.font.path.unwrap();
    assert_eq!(bold_path, folder.join("Registry Bold_.ttf"));
    assert_eq!(bold.font.file, "Registry Bold_.ttf");
    assert!(bold_path.is_file());
    let regular = editor.install_font("Registry Regular.ttf", &regular()).unwrap().font.path.unwrap();
    fs::write(folder.join("broken.ttf"), b"ttcf\0\x01\0\0\xff\xff\xff\xff").unwrap();
    fs::write(folder.join("note.txt"), "leave this file alone").unwrap();

    let reopened = isolated_db();
    let (saved, skipped) = reopened.load_user_fonts(&folder);
    assert_eq!((saved.len(), skipped.len()), (2, 1), "{skipped:?}");
    assert_eq!(reopened.styles(FAMILY), ["Regular", "Bold"]);
    assert_eq!(reopened.face(FAMILY, "Bold").style, "Bold");

    assert_eq!(reopened.remove_user_font(FAMILY).unwrap().len(), 2);
    assert!(!reopened.has_family(FAMILY));
    assert_eq!(reopened.face(FAMILY, "Regular").family, FALLBACK_FAMILY);
    assert!(!bold_path.exists() && !regular.exists());
    assert!(folder.join("broken.ttf").is_file() && folder.join("note.txt").is_file());
    assert!(reopened.user_fonts().is_empty());
}

#[test]
fn removed_faces_release_their_cached_paths_and_keep_existing_face_handles_valid() {
    let fonts = isolated_db();
    fonts.install_font("KeptPath.ttf", &regular()).unwrap();
    let face = fonts.face(FAMILY, "Regular");
    let glyph = face.glyph_for('g');
    let key = (face.id(), glyph);
    let outline = fonts.outline(&face, glyph);
    assert!(!outline.elements().is_empty());
    assert!(fonts.outlines.lock().unwrap().get(&key).is_some());

    fonts.remove_user_font(FAMILY).unwrap();
    assert!(fonts.outlines.lock().unwrap().get(&key).is_none());
    assert_eq!(face.glyph_for('g'), glyph);
    assert!(!outline.elements().is_empty());
}

#[test]
fn partial_store_removal_retains_only_the_faces_that_need_a_retry() {
    let sandbox = Sandbox::new();
    let fonts = isolated_db();
    fonts.load_user_fonts(&sandbox.child("fonts"));
    let source = regular();
    let normal = fonts.install_font("Normal.ttf", &source).unwrap().font;
    let heavy = fonts.install_font("Heavy.ttf", &renamed(BOLD, FAMILY)).unwrap().font;
    let normal_path = normal.path.as_deref().unwrap();
    let heavy_path = heavy.path.as_deref().unwrap();
    let previous_revision = fonts.generation();
    let retained_face = fonts.face(FAMILY, "Bold").id();
    let denied = || io::Error::new(io::ErrorKind::PermissionDenied, "mock denied");

    let denial = fonts.remove_user_font_with(FAMILY, |_| Err(denied())).unwrap_err();
    let UserFontError::RemoveFailed { removed, warning } = denial else { panic!("{denial:?}") };
    assert!(removed.is_empty());
    assert!(warning.contains(&normal.file) && warning.contains(&heavy.file));
    assert_eq!(fonts.generation(), previous_revision);
    assert_eq!(fonts.styles(FAMILY), ["Regular", "Bold"]);
    assert_eq!(fonts.user_fonts(), [normal.clone(), heavy.clone()]);
    assert!(normal_path.is_file() && heavy_path.is_file());

    let denial = fonts.remove_user_font_with(FAMILY, |path| if path == heavy_path { Err(denied()) } else { fs::remove_file(path) }).unwrap_err();
    let UserFontError::RemoveFailed { removed, warning } = denial else { panic!("{denial:?}") };
    assert!(warning.contains(&heavy.file) && !warning.contains(&normal.file));
    assert_eq!(removed.as_slice(), std::slice::from_ref(&normal));
    assert_eq!(fonts.user_fonts().as_slice(), std::slice::from_ref(&heavy));
    assert_eq!(fonts.styles(FAMILY), ["Bold"]);
    assert_eq!(fonts.face(FAMILY, "Bold").id(), retained_face);
    assert_eq!(fonts.generation(), previous_revision + 1);
    assert!(!normal_path.exists() && heavy_path.is_file());

    let second = fonts.install_font("Manual.ttf", &source).unwrap().font;
    fs::remove_file(second.path.as_ref().unwrap()).unwrap();
    assert_eq!(fonts.remove_user_font(FAMILY).unwrap(), [heavy.clone(), second]);
    assert!(!heavy_path.exists());
    assert!(!fonts.has_family(FAMILY));
    assert!(fonts.user_fonts().is_empty());
}

#[test]
fn removing_an_in_memory_face_never_runs_the_disk_callback() {
    let fonts = isolated_db();
    let record = fonts.install_font("in-memory.ttf", &regular()).unwrap().font;
    assert!(record.path.is_none());
    assert_eq!(fonts.remove_user_font_with(FAMILY, |_| panic!("no persisted file")).unwrap(), [record]);
    assert!(fonts.user_fonts().is_empty());
}

#[test]
fn failure_diagnostics_escape_line_breaks_in_file_names() {
    let sandbox = Sandbox::new();
    let inaccessible = sandbox.child("file-instead-of-directory");
    fs::write(&inaccessible, "occupied").unwrap();
    let fonts = isolated_db();
    fonts.load_user_fonts(&inaccessible);
    let name = "sample\nuntrusted-file-name.ttf";
    let mut messages = Vec::new();
    let installed = fonts
        .register_file(name, std::borrow::Cow::Owned(regular()), super::FontSource::Install(name), |warning| messages.push(warning.to_string()))
        .unwrap();
    assert!(installed.warning().is_some());
    assert_eq!(messages.len(), 1);
    assert!(!messages[0].contains('\n'));
    assert!(messages[0].contains("\\n"));
    assert!(installed.font.path.is_none());
}

#[test]
fn safe_names_follow_the_content_extension_and_advance_past_collisions() {
    for (supplied, bytes, expected) in
        [("D:\\fonts\\..\\a.b.TTF", TRUETYPE.as_slice(), "a_b.ttf"), ("", TRUETYPE.as_slice(), "font.ttf"), ("-rf.otf", b"OTTO", "font-rf.otf")]
    {
        assert_eq!(stored_name(supplied, bytes), expected);
    }
    let occupied = ["test.ttf", "test-2.ttf"];
    assert_eq!(unique_name("test.ttf", |candidate| occupied.contains(&candidate)), "test-3.ttf");
}

#[test]
fn abandoned_stages_are_private_and_removed_without_touching_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let first = super::stage_font(dir.path(), b"first").unwrap();
    let second = super::stage_font(dir.path(), b"second").unwrap();
    let path = first.to_path_buf();
    assert_eq!(path.parent(), Some(dir.path()));
    assert_eq!(fs::read(&first).unwrap(), b"first");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&first).unwrap().permissions().mode() & 0o077, 0);
    }
    drop(first);
    assert!(!path.try_exists().unwrap());
    assert_eq!(fs::read(&second).unwrap(), b"second");
    drop(second);
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn an_occupied_temporary_path_never_receives_font_data_through_a_link() {
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new();
    let folder = sandbox.child("store");
    fs::create_dir(&folder).unwrap();
    let outside = sandbox.child("unchanged.txt");
    fs::write(&outside, b"external content").unwrap();

    let blocked = folder.join(".new.ttf.part");
    symlink(&outside, &blocked).unwrap();
    let saved = write_unique(&folder, "new.ttf", b"new content").unwrap();
    assert_eq!(saved, folder.join("new.ttf"));
    assert_eq!(fs::read(&saved).unwrap(), b"new content");
    assert_eq!(fs::read(outside).unwrap(), b"external content");
    assert!(!fs::symlink_metadata(saved).unwrap().is_symlink());
    assert!(fs::symlink_metadata(blocked).is_err());

    fs::write(folder.join(".restart.ttf.part"), b"interrupted").unwrap();
    let restarted = write_unique(&folder, "restart.ttf", b"complete").unwrap();
    assert_eq!(fs::read(restarted).unwrap(), b"complete");
}

#[cfg(unix)]
#[test]
fn a_dangling_destination_link_reserves_its_name() {
    let sandbox = Sandbox::new();
    let folder = sandbox.0.path();
    let target = sandbox.child("absent");
    let destination = sandbox.child("style.ttf");
    std::os::unix::fs::symlink(&target, &destination).unwrap();

    let output = write_unique(folder, "style.ttf", b"owned copy").unwrap();
    assert_eq!(output, sandbox.child("style-2.ttf"));
    assert_eq!(fs::read(output).unwrap(), b"owned copy");
    assert_eq!(fs::read_link(destination).unwrap(), target);
    assert!(!target.exists());
}

#[test]
fn simultaneous_writers_retain_all_of_their_distinct_payloads() {
    let sandbox = Sandbox::new();
    let barrier = Barrier::new(8);
    let root = sandbox.0.path();
    let barrier = &barrier;
    let records = std::thread::scope(|workers| {
        let jobs: Vec<_> = (0..8_u8)
            .map(|serial| {
                workers.spawn(move || {
                    barrier.wait();
                    let content = [serial; 64];
                    (write_unique(root, "same.ttf", &content).unwrap(), content)
                })
            })
            .collect();
        jobs.into_iter().map(|job| job.join().unwrap()).collect::<Vec<_>>()
    });
    let mut destinations = std::collections::HashSet::new();
    for (saved, expected) in &records {
        assert!(destinations.insert(saved));
        assert_eq!(fs::read(saved).unwrap().as_slice(), expected.as_slice());
    }
    assert_eq!(destinations.len(), 8);
}

#[test]
fn filename_reservations_count_case_folded_disk_entries() {
    let mut store = UserFonts::default();
    for file in ["Face.ttf", "face.ttf"] {
        store.publish(UserFont { file: file.into(), faces: Vec::new(), path: None, registered: Box::default() });
    }
    assert!(store.has_filename("FACE.TTF"));
    store.release("Face.ttf");
    assert!(store.has_filename("FACE.ttf"));
    store.release("face.ttf");
    assert!(!store.has_filename("FACE.ttf"));
}
