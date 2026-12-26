//! WMF text fixtures with explicit LOGFONT and EXTTEXTOUT records.

use skaf_docs_fonts::{FaceRef, FontDb, ShapedGlyph, shape, word};
use skaf_docs_layout::display::DisplayOptions;
use skaf_docs_layout::{LayoutCache, LayoutOptions, MetafileTextRun, layout, layout_metafile_text, metafile_text_run};
use skaf_docs_metafile::{HAlign, Item, Text};
use skaf_docs_model::{Document, Paragraph, para::InlineObject, para_block, symbol_fonts::symbol_char};

const ALIAS: &str = "Symbol (PCL6)";
const PINNED_FAMILY: &str = "Source Sans 3";
const UNKNOWN_CODE: char = '\u{F080}';
const PAREN_CODES: [u8; 6] = [0xE6, 0xE7, 0xE8, 0xF6, 0xF7, 0xF8];
const PAREN_GLYPHS: [char; 6] = ['⎛', '⎜', '⎝', '⎞', '⎟', '⎠'];

fn deterministic_fonts() -> &'static FontDb {
    assert!(FontDb::init_test_fonts(), "expected to use the bundled fonts");
    FontDb::global()
}

fn push_words(data: &mut Vec<u8>, words: &[i16]) {
    data.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn append_meta_record(file: &mut Vec<u8>, opcode: u16, record: &[u8]) -> u32 {
    let padding = record.len() % 2;
    let words = 3 + u32::try_from((record.len() + padding) / 2).unwrap();
    file.extend(words.to_le_bytes());
    file.extend(opcode.to_le_bytes());
    file.extend_from_slice(record);
    if padding != 0 {
        file.push(0);
    }
    words
}

fn metafile(family: &str, charset: u8, codes: &[u8], advances: &[i16]) -> Vec<u8> {
    let encode = |items: &[i16]| items.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let mut font = encode(&[-24, 0, 0, 0, 400]);
    font.extend([0, 0, 0, charset, 0, 0, 0, 0]);
    font.extend_from_slice(family.as_bytes());
    font.push(0);

    let mut run = encode(&[26, 12, i16::try_from(codes.len()).unwrap(), 0]);
    run.extend_from_slice(codes);
    if !codes.len().is_multiple_of(2) {
        run.push(0);
    }
    push_words(&mut run, advances);

    const HEADER_BYTES: usize = 18;
    let mut data = vec![0; HEADER_BYTES];
    let mut record_words = 0;
    for (op, args) in [
        (0x0103, encode(&[8])),       // anisotropic mapping
        (0x020C, encode(&[96, 288])), // window extent, y then x
        (0x02FB, font),               // font handle zero
        (0x012D, encode(&[0])),       // select that handle
        (0x0A32, run),                // extended text output
        (0, Vec::new()),
    ] {
        record_words = record_words.max(append_meta_record(&mut data, op, &args));
    }
    let mut header = encode(&[1, 9, 0x300]);
    let file_words = u32::try_from(data.len() / 2).unwrap();
    header.extend(file_words.to_le_bytes());
    push_words(&mut header, &[1]); // one live GDI object
    header.extend(record_words.to_le_bytes());
    push_words(&mut header, &[0]);
    data[..HEADER_BYTES].copy_from_slice(&header);
    data
}

fn parse_text(file: &[u8]) -> Text {
    let scene = skaf_docs_metafile::parse(file).expect("test WMF is valid");
    let texts: Vec<_> = scene.items.into_iter().filter_map(|item| if let Item::Text(text) = item { Some(*text) } else { None }).collect();
    let [record] = texts.try_into().expect("one text record");
    record
}

fn missing_for(doc_bytes: &[u8], placements: usize) -> Vec<(char, u64)> {
    let mut doc = Document::new();
    let media = doc.add_media(doc_bytes.to_vec(), "wmf");
    // Exercise the picture defaults that a saved document uses when
    // it only provides the source, dimensions and description.
    let picture = serde_json::from_value::<InlineObject>(serde_json::json!({
        "type": "image",
        "media": media,
        "w": 144.0,
        "h": 48.0,
        "alt": "Metafile symbol specimen"
    }))
    .expect("media fixture must deserialize");
    let mut fixture = Paragraph::new();
    fixture.insert_object(0, picture, &Default::default()).expect("picture must fit in an empty paragraph");
    doc.body = (0..placements).map(|_| para_block(fixture.clone())).collect();
    let output = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
    output.missing_glyphs(&doc, &DisplayOptions::default(), None).chars
}

fn assert_clusters(record: &Text, glyphs: &[ShapedGlyph]) {
    assert_eq!(glyphs.iter().map(|glyph| glyph.cluster).collect::<Vec<_>>(), record.text.char_indices().map(|(byte, _)| byte).collect::<Vec<_>>(),);
}

fn one_face(record: &Text) -> (FaceRef, Vec<ShapedGlyph>) {
    let shaped = metafile_text_run(record);
    let face = shaped.face.clone();
    for segment in &shaped.spans {
        assert_eq!(segment.face.id(), face.id());
    }
    let glyphs = shaped.glyphs().map(|(_, glyph)| *glyph).collect();
    (face, glyphs)
}

fn x_coordinates(record: &Text, face: &FaceRef, glyphs: &[ShapedGlyph]) -> Vec<f64> {
    let offsets: Vec<_> =
        glyphs.iter().map(|glyph| (glyph.cluster, f64::from(glyph.x_advance), f64::from(glyph.offset[0]), f64::from(glyph.offset[1]))).collect();
    let placed = layout_metafile_text(record, face.upem, face.ascent, face.descent, &offsets).expect("layout WMF record");
    placed.positions.into_iter().map(|point| point.0).collect()
}

fn check_shaping(record: &Text, map: impl Fn(char) -> char + Copy) -> (FaceRef, Vec<ShapedGlyph>) {
    let (face, actual) = one_face(record);
    assert_eq!(actual, shape(&face, &record.text, &[], map));
    assert_clusters(record, &actual);
    (face, actual)
}

fn in_symbol_face(c: char) -> char {
    symbol_char("Symbol", c).unwrap_or(c)
}

#[test]
fn symbol_codes_shape_as_their_unicode_equivalents_without_symbol_installed() {
    deterministic_fonts();
    assert!(word::resolve("Symbol", false, false).substituted);
    let record = parse_text(&metafile("Symbol", 2, &[0xE5, 0xB4, 0x3D, 0x74], &[24, 31, 18, 21]));
    assert_eq!(record.text, "\u{F0E5}\u{F0B4}\u{F03D}\u{F074}");
    let (face, glyphs) = check_shaping(&record, in_symbol_face);
    assert!(glyphs.iter().all(|g| g.gid != 0));
    assert_eq!(x_coordinates(&record, &face, &glyphs), [0.0, 24.0, 55.0, 73.0]);
}

#[test]
fn symbol_parenthesis_pieces_have_standard_unicode_equivalents() {
    let actual = PAREN_CODES.map(|code| {
        let raw = char::from_u32(0xF000 + u32::from(code)).unwrap();
        symbol_char("Symbol", raw)
    });
    assert_eq!(actual, PAREN_GLYPHS.map(Some));
}

#[test]
fn symbol_parenthesis_pieces_choose_a_covering_fallback_face() {
    deterministic_fonts();
    let initial = word::resolve("Symbol", false, false).face;
    assert!(PAREN_GLYPHS.iter().any(|&glyph| !initial.covers(glyph)));
    let record = parse_text(&metafile("Symbol", 2, &PAREN_CODES, &[16; 6]));
    let (actual_face, glyphs) = check_shaping(&record, in_symbol_face);
    assert!(PAREN_GLYPHS.into_iter().all(|glyph| actual_face.covers(glyph)));
    assert!(glyphs.iter().all(|g| g.gid != 0));
}

fn font_directory(font: &[u8], tag: &[u8; 4]) -> usize {
    let count = u16::from_be_bytes(font[4..6].try_into().unwrap());
    (12..).step_by(16).take(usize::from(count)).find(|&start| &font[start..start + 4] == tag).unwrap()
}

fn table_offset(font: &[u8], directory: usize) -> usize {
    u32::from_be_bytes(font[directory + 8..directory + 12].try_into().unwrap()) as usize
}

/// The fixture shares the OFL font's outlines but supplies three distinct cmap entries and different units.
fn named_symbol_font(legacy: u32, mapped: u32) -> Vec<u8> {
    let mut font = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec();

    fn wide(value: &str) -> Vec<u8> {
        value.encode_utf16().flat_map(u16::to_be_bytes).collect()
    }
    let name_entry = font_directory(&font, b"name");
    let name_offset = table_offset(&font, name_entry);
    let name_len = u32::from_be_bytes(font[name_entry + 12..name_entry + 16].try_into().unwrap()) as usize;
    let names = &mut font[name_offset..name_offset + name_len];
    for (old, new) in [(PINNED_FAMILY.as_bytes().to_vec(), ALIAS.as_bytes().to_vec()), (wide(PINNED_FAMILY), wide(ALIAS))] {
        assert_eq!(old.len(), new.len());
        let found: Vec<_> = names.windows(old.len()).enumerate().filter_map(|(at, bytes)| (bytes == old).then_some(at)).collect();
        for at in found {
            names[at..at + new.len()].copy_from_slice(&new);
        }
    }
    let head = table_offset(&font, font_directory(&font, b"head"));
    let unit_size = 3072_u16;
    font[head + 18..head + 20].copy_from_slice(&unit_size.to_be_bytes());

    // OpenType cmap format 12, one group per code, sorted by the Unicode value.
    let groups = [(0x00E5u32, legacy), (u32::from('∑'), mapped), (0xF0E5, legacy)];
    let mut table = [0u16, 1, 3, 10].into_iter().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    table.extend(12u32.to_be_bytes()); // subtable offset
    table.extend([12u16, 0].into_iter().flat_map(u16::to_be_bytes));
    let length = 16 + 12 * groups.len() as u32;
    table.extend([length, 0, groups.len() as u32].into_iter().flat_map(u32::to_be_bytes));
    for (scalar, glyph) in groups {
        table.extend([scalar, scalar, glyph].into_iter().flat_map(u32::to_be_bytes));
    }
    let entry = font_directory(&font, b"cmap");
    let start = font.len().next_multiple_of(4);
    font.resize(start, 0);
    font[entry + 8..entry + 12].copy_from_slice(&u32::try_from(start).unwrap().to_be_bytes());
    font[entry + 12..entry + 16].copy_from_slice(&u32::try_from(table.len()).unwrap().to_be_bytes());
    font.extend(table);
    font
}

fn assert_named_placement(record: &Text, run: &MetafileTextRun, expected: &[f64], advances: &[i16]) {
    let actual = run.layout(record).expect("valid record layout");
    assert_eq!(actual.positions.iter().map(|xy| xy.0).collect::<Vec<_>>(), expected);
    let mut natural = record.clone();
    natural.dx.clear();
    let actual = run.layout(&natural).unwrap();
    let expected_natural = run
        .glyphs()
        .scan(0.0, |x, (face, glyph)| {
            let start = *x;
            *x += f64::from(glyph.x_advance) * actual.vertical.em / face.upem;
            Some(start)
        })
        .collect::<Vec<_>>();
    assert_eq!(actual.positions.iter().map(|xy| xy.0).collect::<Vec<_>>(), expected_natural);
    let mut aligned = record.clone();
    aligned.h_align = HAlign::Right;
    let right = run.layout(&aligned).unwrap();
    let span = advances.iter().copied().map(f64::from).sum::<f64>();
    assert_eq!(right.positions.iter().map(|xy| xy.0 + span).collect::<Vec<_>>(), expected);
    assert_eq!((right.cell[0], right.cell[2]), (-span, 0.0));
}

#[test]
fn a_named_symbol_faces_raw_glyph_survives_uncovered_and_unmapped_codes() {
    let db = deterministic_fonts();
    let exemplar = db.face(PINNED_FAMILY, "Regular");
    let raw_id = exemplar.glyph_for('B');
    let unicode_id = exemplar.glyph_for('∑');
    assert!(raw_id > 0 && unicode_id > 0 && raw_id != unicode_id);
    assert_eq!(db.add_font(named_symbol_font(raw_id, unicode_id)), 1);
    let exact = word::resolve(ALIAS, false, false);
    assert!(!exact.substituted);
    let own = exact.face;
    assert_eq!((own.glyph_for('\u{F0E5}'), own.glyph_for('∑')), (raw_id, unicode_id));
    assert!(!own.covers(UNKNOWN_CODE) && !own.covers('⎛'));

    let other_face = db.fallback_for_run(&['⎛'], own.id(), false, false).expect("a face with the left parenthesis piece");
    let piece_id = other_face.glyph_for('⎛');
    let other = FaceRef::of(&other_face);
    assert_ne!(piece_id, 0);
    assert_ne!(own.upem, other.upem);

    for with_piece in [false, true] {
        let (codes, advances, expected, ids, faces) = if with_piece {
            (vec![0xE5, 0xE6, 0x80], vec![22, 29, 26], vec![0.0, 22.0, 51.0], vec![raw_id, piece_id, 0], vec![own.id(), other.id(), own.id()])
        } else {
            (vec![0xE5, 0x80], vec![22, 26], vec![0.0, 22.0], vec![raw_id, 0], vec![own.id()])
        };
        let source = metafile(ALIAS, 2, &codes, &advances);
        let mut record = parse_text(&source);
        let storage = if with_piece { ["\u{F0E5}\u{F0E6}\u{F080}", "åæ\u{F080}"] } else { ["\u{F0E5}\u{F080}", "å\u{F080}"] };
        for value in storage {
            record.text = value.into();
            let shaped = metafile_text_run(&record);
            assert_eq!(shaped.face.id(), own.id());
            assert_eq!(shaped.spans.iter().map(|span| span.face.id()).collect::<Vec<_>>(), faces);
            let glyphs: Vec<_> = shaped.glyphs().map(|(_, info)| *info).collect();
            assert_eq!(glyphs.iter().map(|g| g.gid).collect::<Vec<_>>(), ids);
            assert_clusters(&record, &glyphs);
            assert_named_placement(&record, &shaped, &expected, &advances);
        }
        for count in [1, 3] {
            assert_eq!(missing_for(&source, count), [(UNKNOWN_CODE, count as u64)]);
        }
    }
}

#[test]
fn an_unmapped_symbol_code_does_not_hide_supported_parenthesis_pieces() {
    deterministic_fonts();
    let advances = [12, 16, 20, 24, 28, 32, 36];
    let mut codes = PAREN_CODES.to_vec();
    codes.insert(3, 0x80);
    let source = metafile("Symbol", 2, &codes, &advances);
    let record = parse_text(&source);
    let (face, glyphs) = one_face(&record);
    assert_clusters(&record, &glyphs);
    let lost = glyphs.iter().filter(|g| g.gid == 0).map(|g| g.cluster).collect::<Vec<_>>();
    let bad_byte = record.text.find(UNKNOWN_CODE).unwrap();
    assert_eq!(lost, [bad_byte]);
    assert_eq!(x_coordinates(&record, &face, &glyphs), [0.0, 12.0, 28.0, 48.0, 72.0, 100.0, 132.0]);
    assert_eq!(missing_for(&source, 1), [(UNKNOWN_CODE, 1)]);
}

#[test]
fn ordinary_wmf_text_keeps_its_decoded_characters_and_shaping() {
    deterministic_fonts();
    let plain = metafile(PINNED_FAMILY, 0, &[b'B', 0xE9], &[]);
    let record = parse_text(&plain);
    assert_eq!(record.text, "Bé");
    let (_, glyphs) = check_shaping(&record, |c| c);
    assert!(glyphs.iter().all(|g| g.gid != 0));
    assert!(missing_for(&plain, 3).is_empty());

    let unknown = metafile(PINNED_FAMILY, 2, &[0x80; 2], &[]);
    assert_eq!(missing_for(&unknown, 3), [(UNKNOWN_CODE, 6)]);
}

#[test]
fn unknown_symbol_families_do_not_borrow_another_fonts_private_glyphs() {
    deterministic_fonts();
    let record = parse_text(&metafile("Uninstalled test symbol", 2, &[0xE5], &[]));
    assert_eq!(record.text, "\u{F0E5}");
    let (_, glyphs) = check_shaping(&record, |c| c);
    assert!(glyphs.iter().all(|g| g.gid == 0));
}

#[test]
fn strict_missing_glyph_detection_checks_wmf_text_that_is_actually_drawn() {
    deterministic_fonts();
    let single = metafile("Symbol", 2, &[0x80], &[]);
    assert_eq!(missing_for(&single, 1), [(UNKNOWN_CODE, 1)]);
}
