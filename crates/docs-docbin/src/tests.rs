//! Small independent Word 97 fixtures. Keep cfb as a separate producer so
//! importer tests do not rely on our own compound-file writer.
use super::{DocbinError, is_encrypted, read, read_with_password};
use std::io::Read;
use std::io::{Cursor, Write};

const TEXT: usize = 1536;

#[derive(Default)]
struct Fixture {
    source: Vec<u8>,
    // Offset into source, character count, single-byte text.
    pieces: Vec<(usize, u32, bool)>,
    note_start: Option<u32>,
    fields: Vec<u8>,
    textboxes: Option<u32>,
    tables: Vec<(usize, Vec<u8>)>,
    character_runs: Vec<(usize, Vec<u8>)>,
    section: Vec<u8>,
}

impl Fixture {
    fn chars(&self) -> u32 {
        self.pieces.iter().map(|p| p.1).sum()
    }
    fn latin(&mut self, value: &str) {
        self.pieces.push((self.source.len(), value.chars().count() as u32, true));
        self.source.extend(value.chars().map(|ch| u8::try_from(ch).unwrap()));
    }
    fn unicode(&mut self, value: &str) {
        let from = self.source.len();
        self.source.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
        self.pieces.push((from, ((self.source.len() - from) / 2) as u32, false));
    }
    fn repeated(body: usize, note: usize) -> Self {
        let mut f = Self { source: b"0123456789END\r".to_vec(), ..Default::default() };
        for count in [body, note] {
            if count == 0 {
                continue;
            }
            if !f.pieces.is_empty() {
                f.note_start = Some(f.chars());
            }
            f.pieces.extend(std::iter::repeat_n((0, 10, true), count));
            f.pieces.push((10, 4, true));
        }
        f
    }
    // CLX holds character boundaries followed by 8-byte piece descriptors.
    fn clx(&self) -> Vec<u8> {
        let n = self.pieces.len();
        let size = 4 + 12 * n;
        let mut clx = vec![0; size + 5];
        clx[0] = 2;
        put(&mut clx, 1, size as u32);
        let mut limit = 0;
        for (i, &(pos, len, single)) in self.pieces.iter().enumerate() {
            limit += len;
            put(&mut clx, 9 + 4 * i, limit);
            let offset = (TEXT + pos) as u32;
            let encoded = if single { (offset << 1) | (1 << 30) } else { offset };
            put(&mut clx, 11 + 4 * n + 8 * i, encoded);
        }
        clx
    }
    fn package(&self) -> Vec<u8> {
        self.package_with_clx(&self.clx())
    }

    fn package_with_clx(&self, clx: &[u8]) -> Vec<u8> {
        let mut main = vec![0; TEXT];
        main.extend_from_slice(&self.source);
        // FibBase, short and long word counts, then the offset/length directory.
        for (offset, value) in [(0, 0xa5ecu16), (2, 193), (10, 4096), (12, 191), (32, 14), (62, 22), (152, 93)] {
            main[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        let count = self.chars();
        let textboxes = self.textboxes.unwrap_or_default();
        let body = self.note_start.unwrap_or(count - textboxes);
        let notes = count - body - textboxes;
        put(&mut main, 64, 4096);
        put(&mut main, 76, body);
        put(&mut main, 80, notes);
        put(&mut main, 100, textboxes);
        let section_at = main.len() as u32;
        if !self.section.is_empty() {
            main.extend_from_slice(&u16::try_from(self.section.len()).unwrap().to_le_bytes());
            main.extend_from_slice(&self.section);
        }
        let mut table = vec![0; 64];
        let mut append = |index: usize, bytes: &[u8]| {
            let record = 154 + index * 8;
            put(&mut main, record, table.len() as u32);
            put(&mut main, record + 4, bytes.len() as u32);
            table.extend_from_slice(bytes);
        };
        append(33, clx);
        if !self.fields.is_empty() {
            append(16, &self.fields);
        }
        if !self.section.is_empty() {
            let mut directory = [0; 20];
            put(&mut directory, 4, body);
            put(&mut directory, 10, section_at);
            put(&mut directory, 16, u32::MAX);
            append(6, &directory);
        }
        if notes != 0 {
            append(2, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
            append(3, &[0, notes, notes].map(u32::to_le_bytes).concat());
        }
        for (index, bytes) in &self.tables {
            append(*index, bytes);
        }
        if let Some((end, _)) = self.character_runs.last() {
            const PAGE: u32 = 2;
            let bins = [TEXT as u32, (TEXT + end) as u32, PAGE].map(u32::to_le_bytes).concat();
            append(12, &bins);
            let start = PAGE as usize * 512;
            let page = &mut main[start..start + 512];
            let count = self.character_runs.len();
            page[511] = u8::try_from(count).unwrap();
            put(page, 0, TEXT as u32);
            let mut pointer = 510;
            for (i, (end, modifiers)) in self.character_runs.iter().enumerate() {
                put(page, 4 * (i + 1), (TEXT + end) as u32);
                if !modifiers.is_empty() {
                    pointer = (pointer - modifiers.len() - 1) & !1;
                    assert!(pointer >= 4 * (count + 1) + count);
                    page[4 * (count + 1) + i] = u8::try_from(pointer / 2).unwrap();
                    page[pointer] = u8::try_from(modifiers.len()).unwrap();
                    page[pointer + 1..pointer + 1 + modifiers.len()].copy_from_slice(modifiers);
                }
            }
        }
        let mut storage = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        storage.create_stream("/0Table").unwrap().write_all(&table).unwrap();
        storage.create_stream("/WordDocument").unwrap().write_all(&main).unwrap();
        storage.into_inner().into_inner()
    }
}
fn put(buf: &mut [u8], offset: usize, n: u32) {
    buf[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
}
fn paragraphs(doc: &skaf_docs_model::Document) -> Vec<&str> {
    doc.body.iter().filter_map(|b| Some(b.as_para()?.text.as_str())).collect()
}
#[test]
fn non_storage_bytes_report_a_container_error() {
    for input in [&[0; 64][..], b"plain text".as_slice()] {
        assert!(!is_encrypted(input));
        assert!(matches!(read(input), Err(DocbinError::Container(_))));
    }
}
#[test]
fn password_is_inert_for_plain_stories() {
    for (latin, wide, expected) in [
        ("Hello\rworld", "", vec!["Hello", "world"]),
        ("Résumé", "", vec!["Résumé"]),
        ("", "日本語", vec!["日本語"]),
        ("Résumé\r", "東京", vec!["Résumé", "東京"]),
    ] {
        let mut sample = Fixture::default();
        if !latin.is_empty() {
            sample.latin(latin);
        }
        if !wide.is_empty() {
            sample.unicode(wide);
        }
        let bytes = sample.package();
        assert!(!is_encrypted(&bytes));
        for doc in [read(&bytes), read_with_password(&bytes, Some("unused"))] {
            assert_eq!(paragraphs(&doc.unwrap()), expected);
        }
    }
}
#[test]
fn repeated_pieces_return_complete_text_or_an_error() {
    let allowed = read(&Fixture::repeated(300, 0).package()).unwrap();
    let expected = "0123456789".repeat(300) + "END";
    assert_eq!(paragraphs(&allowed), [expected.as_str()]);
    check_budget(1000, 0);
}
fn check_budget(body: usize, note: usize) {
    let blob = Fixture::repeated(body, note).package();
    for result in [read(&blob), read_with_password(&blob, Some("unused"))] {
        assert!(matches!(result,Err(DocbinError::Limit(reason)) if reason.contains("repeats")));
    }
}
#[test]
fn moving_references_between_stories_cannot_extend_the_limit() {
    let doc = read(&Fixture::repeated(200, 100).package()).unwrap();
    assert_eq!(doc.parts.len(), 1);
    assert!(paragraphs(&doc)[0].ends_with("END"));
    for (main, notes) in [(200, 110), (210, 100)] {
        check_budget(main, notes);
    }
}

#[test]
fn mixed_story_text_controls_and_cached_fields() {
    use skaf_docs_model::InlineObject;
    let mut fixture = Fixture::default();
    fixture.latin("Résumé\r");
    fixture.unicode("A\r\rB\rΑ🙂𐐀\ra\tb\u{b}c\u{e}d\u{1f}e\u{1e}\r\x13DATE\x14cached\x15\r");
    let model = read(&fixture.package()).unwrap();
    assert_eq!(paragraphs(&model), ["Résumé", "A", "", "B", "Α🙂𐐀", "a\tb\nc\u{e}d\u{ad}e\u{2011}", "\u{fffc}"]);
    assert!(
        matches!(model.body[6].as_para().unwrap().objects.as_slice(),[InlineObject::Field{instr,result,..}] if instr=="DATE" && result=="cached")
    );
    assert_eq!(model.settings.compat_mode, Some(11));
    assert!(model.styles.styles.is_empty(), "the fixture supplies no style table");
}

#[test]
fn utf16_surrogates_cross_piece_boundaries() {
    let mut f = Fixture::default();
    f.unicode("😀");
    f.pieces = vec![(0, 1, false), (2, 1, false)];
    let decoded = super::story::decode(&f.package(), None).unwrap().unwrap();
    assert_eq!(paragraphs(&decoded), ["😀"]);
}

#[test]
fn word97_character_effects_survive_native_read_and_docx_save() {
    use skaf_docs_model::props::EmphasisMark;

    let mut fixture = Fixture::default();
    fixture.unicode("甲乙丙丁戊己\r");
    fixture.character_runs = vec![
        (2, vec![0x34, 0x2a, 1, 0x38, 0x08, 1, 0x39, 0x08, 1]),
        (4, vec![0x34, 0x2a, 2, 0x54, 0x08, 1]),
        (6, vec![0x34, 0x2a, 3, 0x58, 0x08, 1]),
        (8, vec![0x34, 0x2a, 4, 0x53, 0x2a, 1]),
        (10, vec![0x34, 0x2a, 0]),
        (12, vec![]),
    ];
    let bytes = fixture.package();
    let mut doc = super::story::decode(&bytes, None).unwrap().unwrap();
    doc.body.push(skaf_docs_model::para_block(skaf_docs_model::Paragraph::with_text("Editable", Default::default())));
    let saved = skaf_docs_docx::write(&doc).unwrap();
    let loaded = skaf_docs_docx::read(&saved).unwrap();
    for doc in [&doc, &loaded] {
        assert_eq!(paragraphs(doc), ["甲乙丙丁戊己", "Editable"]);
        let runs = &doc.body[0].as_para().unwrap().runs;
        assert!(runs.iter().all(|run| run.len == 3));
        assert_eq!(
            runs.iter().map(|run| run.props.emphasis).collect::<Vec<_>>(),
            [
                Some(EmphasisMark::Dot),
                Some(EmphasisMark::Comma),
                Some(EmphasisMark::Circle),
                Some(EmphasisMark::UnderDot),
                Some(EmphasisMark::None),
                None
            ],
        );
        assert_eq!(runs[0].props.outline, Some(true));
        assert_eq!(runs[0].props.shadow, Some(true));
        assert_eq!(runs[1].props.engrave, Some(true));
        assert_eq!(runs[2].props.emboss, Some(true));
        assert_eq!(runs[3].props.double_strike, Some(true));
        assert!(runs[5].props.is_empty());
    }
}

#[test]
fn malformed_word97_character_effects_do_not_decode_natively() {
    for effect in [vec![0x34, 0x2a, 5], vec![0x38, 0x08, 2], vec![0x34, 0x2a]] {
        let mut fixture = Fixture::default();
        fixture.latin("A\r");
        fixture.character_runs = vec![(1, effect)];
        assert!(super::story::decode(&fixture.package(), None).unwrap().is_none());
    }
}

#[test]
fn word97_right_to_left_character_formatting_survives_docx_save() {
    let mut fixture = Fixture::default();
    fixture.unicode("مرحبا\r");
    fixture.character_runs = vec![(10, vec![0x5a, 0x08, 1])];
    let doc = super::story::decode(&fixture.package(), None).unwrap().unwrap();
    let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    for doc in [doc, reopened] {
        assert_eq!(paragraphs(&doc), ["مرحبا"]);
        let props = &doc.body[0].as_para().unwrap().runs[0].props;
        assert_eq!(props.rtl, Some(true));
    }
}

#[test]
fn word97_section_borders_and_unequal_columns_survive_native_docx_roundtrip() {
    use skaf_docs_model::{Rgb, props::BorderStyle};
    let mut fixture = Fixture::default();
    fixture.latin("First column\x0eSecond column\x0eThird column\r");
    fixture.section.extend_from_slice(&[
        0x05, 0x30, 0, // Explicit widths.
        0x0b, 0x50, 2, 0, // Three columns.
        0x19, 0x30, 1, // Draw column separators.
        0x03, 0xf2, 2, 0xb0, 0x0e, // 188 pt, specified out of order.
        0x03, 0xf2, 0, 0xa0, 0x0f, // 200 pt.
        0x03, 0xf2, 1, 0xc0, 0x03, // 48 pt.
        0x04, 0xf2, 0, 0xf0, 0, // 12 pt.
        0x04, 0xf2, 1, 0x90, 0x01, // 20 pt.
        0x2b, 0x70, 8, 3, 6, 3, // Legacy red double top border.
        0x2e, 0x70, 12, 6, 1, 4, // Legacy right border preview.
        0x37, 0xd2, 8, 0, 0, 0, 0, 12, 6, 4, 0, // Modern explicit black right border.
        0x2f, 0x52, 0, 0, // All pages, front, offset from text.
    ]);
    let bytes = fixture.package();
    let doc = super::story::decode(&bytes, None).unwrap().unwrap();
    let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    assert_eq!(doc.body, reopened.body);
    assert_eq!(doc.last_section, reopened.last_section);
    let section = &reopened.last_section;
    assert_eq!(section.columns.widths, [(200., 12.), (48., 20.), (188., 0.)]);
    assert!(section.columns.separator);
    assert_eq!(section.column_boxes(), [(0., 200.), (212., 48.), (280., 188.)]);
    let borders = section.page_borders.unwrap();
    let top = borders.outer[0].unwrap();
    assert_eq!((top.style, top.color, top.metrics.width, top.metrics.space), (BorderStyle::Double, Some(Rgb(255, 0, 0)), 1., 3.));
    let right = borders.outer[1].unwrap();
    assert_eq!((right.style, right.color, right.metrics.width, right.metrics.space), (BorderStyle::Dotted, Some(Rgb(0, 0, 0)), 1.5, 4.));
    assert_eq!(paragraphs(&doc), ["First column\x0eSecond column\x0eThird column"]);
}

#[test]
fn malformed_or_unrepresentable_section_layout_is_rejected() {
    for section in [
        vec![0x05, 0x30, 0, 0x0b, 0x50, 1, 0, 0x03, 0xf2, 0, 0xa0, 0x0f], // Missing second width.
        vec![0x03, 0xf2, 44, 0xa0, 0x0f],                                 // Out-of-range column index.
        vec![0x04, 0xf2, 0, 0xff, 0xff],                                  // Out-of-range gap.
        vec![0x34, 0xd2, 8, 0, 0, 0, 0, 8, 1, 10],                        // Truncated RGB border.
        vec![0x2b, 0x70, 8, 1, 0, 10, 0x2f, 0x52, 0x40, 0],               // Unknown offset origin.
        vec![0x2b, 0x70, 8, 1, 0, 10, 0x2f, 0x52, 3, 0],                  // Unknown page selection.
        vec![0x2b, 0x70, 8, 1, 0, 10, 0x2f, 0x52, 0x10, 0],               // Unknown depth.
    ] {
        let mut fixture = Fixture { section, ..Default::default() };
        fixture.latin("Body\r");
        assert!(super::story::decode(&fixture.package(), None).unwrap().is_none());
    }
}

#[test]
fn page_edge_border_keeps_its_visibility_depth_and_edge_effects() {
    use skaf_docs_model::section::{PageBorderEffect, PageBorderPages};
    for (flag, pages) in [(0x29, PageBorderPages::First), (0x2a, PageBorderPages::AfterFirst)] {
        let mut fixture = Fixture::default();
        fixture.latin("Edited body\r");
        fixture.section.extend_from_slice(&[
            0x2e, 0x70, 8, 1, 0, 0x64, // Four points, shadow and frame on the right edge.
            0x2f, 0x52, flag, 0, // Offset from paper, behind text, and selected page(s).
        ]);
        let doc = super::story::decode(&fixture.package(), None).unwrap().unwrap();
        let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
        assert_eq!(doc.last_section, reopened.last_section);
        let settings = reopened.last_section.page_border_settings;
        assert_eq!(settings.pages, pages);
        assert!(settings.behind);
        assert!(settings.from_page);
        assert_eq!(settings.effects[3], PageBorderEffect { frame: true, shadow: true, ..Default::default() });
        assert_eq!(reopened.last_section.page_borders.unwrap().outer[1].unwrap().metrics.space, 4.);
        assert_eq!(paragraphs(&reopened), ["Edited body"]);
    }
}

#[test]
fn word97_equal_columns_keep_the_written_gap_and_reading_order() {
    let mut fixture = Fixture { section: vec![0x0b, 0x50, 1, 0, 0x0c, 0x90, 0x90, 0x01, 0x28, 0x32, 1], ..Default::default() };
    fixture.latin("Two columns\r");
    let doc = super::story::decode(&fixture.package(), None).unwrap().unwrap();
    let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    let section = &reopened.last_section;
    assert_eq!(doc.last_section, *section);
    assert_eq!(section.columns.count, 2);
    assert_eq!(section.columns.space, 20.);
    assert!(section.columns.widths.is_empty());
    assert_eq!(section.column_boxes(), [(244., 224.), (0., 224.)]);
}

#[test]
fn piece_properties_apply_to_each_visit_of_shared_bytes() {
    let mut sample = Fixture::default();
    sample.latin("Shared\r");
    sample.pieces.push(sample.pieces[0]);
    let mut pieces = sample.clx();
    let first_prm = 5 + 4 * 3 + 6;
    pieces[first_prm..first_prm + 2].copy_from_slice(&1u16.to_le_bytes());
    let italic = 0x0100u16 | (0x56 << 1);
    pieces[first_prm + 8..first_prm + 10].copy_from_slice(&italic.to_le_bytes());
    // Prc 0 combines a character override with paragraph alignment.
    let mut clx = vec![1, 6, 0, 0x35, 0x08, 1, 0x61, 0x24, 1];
    clx.extend(pieces);
    let input = sample.package_with_clx(&clx);
    let local = super::story::decode(&input, None).unwrap().unwrap();
    assert_eq!(paragraphs(&local), ["Shared", "Shared"]);
    let a = local.body[0].as_para().unwrap();
    let b = local.body[1].as_para().unwrap();
    assert_eq!(a.runs[0].props.bold, Some(true));
    assert_eq!(a.props.align, Some(skaf_docs_model::props::Align::Center));
    assert_eq!(b.runs[0].props.italic, Some(true));
    assert_eq!(b.runs[0].props.bold, None);
    let saved = skaf_docs_docx::write(&local).unwrap();
    assert_eq!(skaf_docs_docx::read(&saved).unwrap().body, local.body);
}

#[test]
fn fast_saved_word_95_uses_unscaled_byte_offsets() {
    let mut main = vec![0; TEXT];
    for (at, value) in [(0, 0xa5dcu16), (2, 101), (10, 4)] {
        main[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    main.extend_from_slice(b"B\rA\r");
    put(&mut main, 0x18, TEXT as u32);
    put(&mut main, 0x1c, (TEXT + 4) as u32);
    put(&mut main, 0x34, 4);
    let at = 0x58 + 33 * 8;
    put(&mut main, at, (TEXT + 4) as u32);
    let mut clx = vec![0; 33];
    clx[0] = 2;
    put(&mut clx, 1, 28);
    put(&mut clx, 9, 2);
    put(&mut clx, 13, 4);
    put(&mut clx, 19, (TEXT + 2) as u32);
    put(&mut clx, 27, TEXT as u32);
    put(&mut main, at + 4, clx.len() as u32);
    main.extend(clx);
    let mut storage = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    storage.create_stream("/WordDocument").unwrap().write_all(&main).unwrap();
    let bytes = storage.into_inner().into_inner();
    let local = super::story::decode(&bytes, None).unwrap().unwrap();
    assert_eq!(paragraphs(&local), ["A", "B"]);
}

fn word95_with_east_asian_default_font(text: &[u8]) -> Vec<u8> {
    let mut main = vec![0; TEXT];
    for (at, value) in [(0, 0xa5dcu16), (2, 101), (6, 0x0409), (12, 101)] {
        main[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let end = (TEXT + text.len()) as u32;
    put(&mut main, 0x18, TEXT as u32);
    put(&mut main, 0x1c, end);
    put(&mut main, 0x34, text.len() as u32);
    let page = &mut main[1024..1536];
    put(page, 0, TEXT as u32);
    put(page, 4, end);
    page[8] = 254;
    page[508..512].copy_from_slice(&[2, 0x55, 1, 1]);
    main.extend_from_slice(text);

    let mut add = |id: usize, values: &[u8]| {
        let at = 0x58 + 8 * id;
        let offset = main.len() as u32;
        put(&mut main, at, offset);
        put(&mut main, at + 4, values.len() as u32);
        main.extend_from_slice(values);
    };
    // STSHI and a paragraph STD with two property groups. The second
    // group sets font index 0. The FFN records that font's charset as 128.
    let mut style = vec![0, 0, 0xf1, 0xff, 2, 0, 0, 0, 6];
    style.extend_from_slice(b"Normal\0");
    style.extend_from_slice(&[2, 0, 0, 0, 3, 0, 0x5d, 0, 0, 0]);
    let mut sheet = vec![4, 0, 1, 0, 8, 0];
    sheet.extend_from_slice(&(style.len() as u16).to_le_bytes());
    sheet.extend(style);
    add(1, &sheet);
    let bins = [TEXT as u32, end].map(u32::to_le_bytes).concat();
    add(12, &[bins.as_slice(), &[2, 0]].concat());
    let mut font = vec![0, 0x16, 0x90, 1, 128, 0];
    font.extend_from_slice(b"Example Gothic\0");
    font[0] = (font.len() - 1) as u8;
    add(15, &[&((font.len() + 2) as u16).to_le_bytes()[..], &font].concat());
    let mut storage = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    storage.create_stream("/WordDocument").unwrap().write_all(&main).unwrap();
    storage.into_inner().into_inner()
}

#[test]
fn ascii_word95_with_east_asian_default_font_can_be_edited() {
    let ascii = word95_with_east_asian_default_font(b"Window \\ path\rMessage 2\r");
    let mut decoded = super::story::decode(&ascii, None).unwrap().unwrap();
    assert_eq!(paragraphs(&decoded), ["Window \\ path", "Message 2"]);
    assert_eq!(decoded.styles.get("Normal").unwrap().chr.font.as_deref(), Some("Example Gothic"));
    assert_eq!(decoded.body[0].as_para().unwrap().runs[0].props.bold, Some(true));
    decoded.body.push(skaf_docs_model::para_block(skaf_docs_model::Paragraph::with_text("New text", Default::default())));
    let saved = skaf_docs_docx::write(&decoded).unwrap();
    let reopened = skaf_docs_docx::read(&saved).unwrap();
    assert_eq!(paragraphs(&reopened), ["Window \\ path", "Message 2", "New text"]);
    assert_eq!(reopened.body[0].as_para().unwrap().runs[0].props.bold, Some(true));

    let non_ascii = word95_with_east_asian_default_font(b"\x82\xa0\r");
    assert!(super::story::decode(&non_ascii, None).unwrap().is_none());
}

fn check_legacy_ascii_story(bytes: &[u8], document: &skaf_docs_model::Document) {
    // Read the contiguous span using the independent compound-file backend.
    // For a single ASCII span the bytes can be compared directly.
    let mut cfb = cfb::CompoundFile::open(Cursor::new(bytes)).unwrap();
    let mut word = Vec::new();
    cfb.open_stream("/WordDocument").unwrap().read_to_end(&mut word).unwrap();
    let u32_at = |at| u32::from_le_bytes(word[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&word[..2], &[0xdc, 0xa5]);
    assert_eq!(u16::from_le_bytes([word[10], word[11]]) & 0x1104, 0);
    let text = &word[u32_at(24)..u32_at(24) + u32_at(52)];
    assert!(text.iter().all(|byte| matches!(byte, b'\r' | b'\t' | 0x20..=0x7e)));
    let text = std::str::from_utf8(text).unwrap();
    assert!(paragraphs(document).into_iter().eq(text.strip_suffix('\r').unwrap_or(text).split('\r')));
}

fn assert_table_layout(doc: &skaf_docs_model::Document) {
    use skaf_docs_model::{
        Rgb,
        para::{Anchor, FloatAlign},
        props::{TableFloat, VAlign},
    };
    for i in [0, 1, 3, 4, 5, 6, 7] {
        let props = &doc.body[i].as_para().unwrap().props;
        assert_eq!((props.space_before_auto, props.space_after_auto), (Some(true), Some(true)));
    }
    let body = doc.body[2].as_table().unwrap();
    assert_eq!((body.props.width, body.props.indent, body.props.cell_margins), (Some(180.), Some(0.), Some([0.; 4])));
    assert_eq!(
        body.props.float,
        Some(TableFloat {
            h_rel: Anchor::Column,
            v_rel: Anchor::Paragraph,
            h_align: Some(FloatAlign::End),
            v_align: Some(FloatAlign::Center),
            dist: [2.25, 0., 2.25, 0.],
            overlap: true,
            ..Default::default()
        })
    );
    let header = doc.parts[&2].blocks[0].as_table().unwrap();
    let footer = doc.parts[&4].blocks[0].as_table().unwrap();
    for table in [body, header, footer] {
        assert_eq!(table.props.indent, Some(0.));
        assert_eq!(table.rows[0].props.w_before, Some(0.));
    }
    assert!(body.rows[0].cells[0].props.hide_mark);
    assert_eq!(body.rows[0].cells[0].props.valign, Some(VAlign::Center));
    assert_eq!(header.props.cell_margins, Some([0., 5.4, 0., 5.4]));
    assert!(header.rows[0].cells[..2].iter().all(|cell| cell.props.valign == Some(VAlign::Center)));
    assert_eq!(header.rows[0].cells[1].props.width, Some(39.6));
    assert_eq!(footer.props.width_pct, Some(100.));
    assert_eq!(footer.props.cell_margins, Some([2.9, 5.75, 2.9, 5.75]));
    assert_eq!(footer.props.borders.unwrap().seams[1].unwrap().color, Some(Rgb(79, 129, 189)));
    assert_eq!(footer.rows[0].cells[0].props.width_pct, Some(15.));
    assert_eq!(footer.rows[0].cells[1].props.width_pct, Some(85.));
}

fn assert_test_pictures_word_art(doc: &skaf_docs_model::Document) -> u32 {
    use skaf_docs_model::{InlineObject, Rgb, para::ShapeKind, wordart::TextFill};
    let para = doc.body[21].as_para().unwrap();
    let [InlineObject::Shape { kind: ShapeKind::TextBox, w, h, story: Some(part), extra, .. }] = para.objects.as_slice() else {
        panic!("expected an editable WordArt shape");
    };
    assert_eq!(extra.id, 1028);
    let warp = extra.warp.as_ref().unwrap();
    assert_eq!(warp.preset, "textDeflateBottom");
    assert_eq!(warp.guides.len(), 1);
    assert_eq!(warp.adj_value("adj"), Some(76472));
    assert!((*w - 295.5264).abs() < 0.001 && (*h - 76.4928).abs() < 0.001);
    let caption = doc.parts[part].blocks[0].as_para().unwrap();
    assert_eq!(caption.text, "Caption");
    let props = &caption.runs[0].props;
    assert_eq!(props.font.as_deref(), Some("Impact"));
    let Some(TextFill::Gradient { stops, angle }) = props.text_effects.as_ref().and_then(|fx| fx.fill.as_ref()) else {
        panic!("expected the original glyph gradient colours");
    };
    assert_eq!(*angle, 135.);
    assert_eq!(
        stops.iter().map(|stop| (stop.pos, stop.ink.color)).collect::<Vec<_>>(),
        [(0., Rgb(112, 112, 112)), (50., Rgb(255, 255, 255)), (100., Rgb(112, 112, 112))]
    );
    *part
}

fn assert_contents_page(doc: &skaf_docs_model::Document) {
    use skaf_docs_model::{InlineObject, Rgb};
    let expected = [
        ("1. Общие положения", "3"),
        ("2. Цель написания курсовой работы", "3"),
        ("3. Выбор темы курсовой работы и назначение научного руководителя", "3"),
        ("4. Структура и оформление курсовой работы", "4"),
        ("5. Сроки написания и представления работы", "4"),
        ("Приложение. П1. Образец титульного листа", "5"),
    ];
    assert_eq!(doc.body.len(), 96);
    assert!(
        matches!(doc.body[18].as_para().unwrap().objects.first(),Some(InlineObject::FieldStart {instr, dirty:true,..}) if instr.starts_with("TOC "))
    );
    assert!(matches!(doc.body[24].as_para().unwrap().objects.as_slice(), [InlineObject::FieldEnd]));
    for (i, (label, number)) in expected.into_iter().enumerate() {
        let para = doc.body[18 + i].as_para().unwrap();
        assert_eq!(para.text.replace('\u{fffc}', "").trim_end(), label);
        assert!(
            matches!(para.objects.iter().find(|obj|matches!(obj, InlineObject::Field{..})),Some(InlineObject::Field{instr,result,..}) if instr.starts_with("PAGEREF ") && result==number)
        );
        assert_eq!(para.mark.font.as_deref(), Some("PragmaticaWINCTT"));
        assert_eq!(para.mark.no_proof, Some(true));
    }
    let shaded: Vec<_> = doc.body.iter().enumerate().filter_map(|(i, block)| Some((i, block.as_para()?.props.shading?))).collect();
    assert_eq!(shaded, [26, 31, 33, 39, 58, 64].map(|i| (i, Rgb(204, 204, 204))));
    // A relative depth of -1 cancels the absolute depth of 1 in the PAPX.
    assert!(doc.body[65..94].iter().all(|b| b.as_para().is_some()));
    assert_eq!(doc.body[93].as_para().unwrap().text, "Москва,\n2003 год");
    assert_eq!(doc.body[95].as_para().unwrap().props.style.as_deref(), Some("Normal"));
}

fn check_source_features(name: &str, doc: &skaf_docs_model::Document) {
    use skaf_docs_model::{InlineObject, PartKind, Rgb};
    match name {
        "test-fields.doc" => {
            let mut fields = std::iter::once(&doc.body)
                .chain(doc.parts.values().map(|p| &p.blocks))
                .flatten()
                .filter_map(|b| b.as_para())
                .flat_map(|p| &p.objects)
                .filter_map(|o| if let InlineObject::Field { instr, code: true, .. } = o { instr.split_whitespace().next() } else { None })
                .collect::<Vec<_>>();
            fields.sort_unstable();
            assert_eq!(fields, ["CREATEDATE", "EDITTIME", "FILENAME", "PAGE", "TIME"]);
            let exported = skaf_docs_docx::write(doc).unwrap();
            let copy = skaf_docs_docx::read(&exported).unwrap();
            let mut commands = std::iter::once(&copy.body)
                .chain(copy.parts.values().map(|p| &p.blocks))
                .flatten()
                .filter_map(|b| b.as_para())
                .flat_map(|p| &p.objects)
                .filter_map(|o| match o {
                    InlineObject::Field { code: true, instr, .. } => instr.split_whitespace().next(),
                    _ => None,
                })
                .collect::<Vec<_>>();
            commands.sort_unstable();
            assert_eq!(commands, fields);
        }
        "testCroppedPictures.doc" => {
            let map = doc.styles.get("Document Map").unwrap();
            assert_eq!((map.chr.font.as_deref(), map.chr.font_cs.as_deref(), map.chr.size), (Some("Tahoma"), Some("Tahoma"), Some(10.)));
            assert_eq!(map.para.shading, Some(Rgb(0, 0, 128)));
        }
        "header_image.doc" => assert_table_layout(doc),
        "Bug46817.doc" => {
            assert_eq!(doc.body[0].as_table().unwrap().props.cell_margins, Some([7.5; 4]));
            assert_eq!(doc.parts.len(), 2);
            for part in doc.parts.values() {
                assert_eq!(part.kind, PartKind::TextBox);
                assert_eq!(part.blocks[0].as_table().unwrap().props.cell_margins, Some([0.75; 4]));
            }
        }
        "testPictures.doc" => {
            assert_test_pictures_word_art(doc);
            assert!(matches!(doc.body[5].as_para().unwrap().objects[1], InlineObject::Field { locked: true, dirty: true, .. }));
            assert_eq!(doc.styles.get("Document Map").unwrap().para.shading, Some(Rgb(0, 0, 128)));
        }
        "o_kurs.doc" => {
            assert_contents_page(doc);
            for (i, style) in doc.styles.styles.iter().enumerate() {
                if !matches!(i, 8 | 27) {
                    assert_eq!(style.chr.snap_to_grid, Some(matches!(i, 13 | 28)));
                }
                if matches!(i, 13 | 16) {
                    assert_eq!(style.chr.no_proof, Some(false));
                }
                if (16..25).contains(&i) {
                    assert_eq!(style.name, format!("Оглавление {}", i - 15));
                }
            }
        }
        _ => (),
    }
}

#[test]
fn early_exit_stops_before_the_remaining_pieces() {
    let bytes = Fixture::repeated(300, 0).package();
    let file = super::stream::Source::open(&bytes, None).unwrap().unwrap();
    let pieces = file.pieces().unwrap().unwrap();
    let mut visited = 0;
    pieces
        .visit(0..file.lengths[0], |_, _, _, _| {
            visited += 1;
            Ok(visited < 3)
        })
        .unwrap();
    assert_eq!(visited, 3);
}

#[test]
fn lock_and_dirty_flags_survive_a_simple_field() {
    let mut fixture = Fixture::default();
    fixture.latin("\x13PAGE\x147\x15\r");
    fixture.fields = [0u32, 5, 7, 9].iter().flat_map(|value| value.to_le_bytes()).chain([0x13, 33, 0x14, 0xff, 0x15, 0x94]).collect();
    let loaded = super::story::decode(&fixture.package(), None).unwrap().unwrap();
    assert!(matches!(
        loaded.body[0].as_para().unwrap().objects.as_slice(),
        [skaf_docs_model::InlineObject::Field { instr, result, locked:true, dirty:true, .. }] if instr == "PAGE" && result == "7"
    ));
}

#[test]
fn linked_paragraph_properties_keep_following_values() {
    use super::properties::Modifiers;
    let data = [3, 0, 0x05, 0x24, 1];
    let properties = [0x46, 0x66, 0, 0, 0, 0, 0x06, 0x24, 1];
    let mut modifier = Modifiers::new(&properties, false).with_data(Some(&data));
    assert_eq!(modifier.entry(), Some(Some((0x2405, &[1][..]))));
    assert_eq!(modifier.entry(), Some(Some((0x2406, &[1][..]))));
    assert_eq!(modifier.entry(), Some(None));
}
#[test]
fn circular_paragraph_properties_do_not_revisit_the_data_stream() {
    use super::properties::Modifiers;
    let nested = [6, 0, 0x46, 0x66, 0, 0, 0, 0];
    let mut modifier = Modifiers::new(&nested[2..], false).with_data(Some(&nested));
    assert!(modifier.entry().is_none());
}

fn art_record(tag: u16, options: u16, body: &[u8]) -> Vec<u8> {
    let mut result = options.to_le_bytes().to_vec();
    result.extend(tag.to_le_bytes());
    result.extend((body.len() as u32).to_le_bytes());
    result.extend(body);
    result
}

#[test]
fn native_word_textbox_is_editable() {
    use skaf_docs_model::{InlineObject, PartKind, para::ShapeKind};

    let mut fixture = Fixture::default();
    fixture.latin("\x08\rCaption\r\r");
    fixture.textboxes = Some(9);

    let child_id = 1026u32;
    let root_shape = art_record(0xf00a, 2, &[1024u32, 5].map(u32::to_le_bytes).concat());
    let root_group = art_record(0xf004, 15, &[art_record(0xf009, 1, &[0; 16]), root_shape].concat());
    let mut textbox = art_record(0xf00a, (202 << 4) | 2, &[child_id, 0x0a00].map(u32::to_le_bytes).concat());
    textbox.extend(art_record(0xf00d, 0, &(1u32 << 16).to_le_bytes()));
    let group = art_record(0xf003, 15, &[root_group, art_record(0xf004, 15, &textbox)].concat());
    let mut drawings = art_record(0xf000, 15, &[]);
    drawings.push(0); // Main-story OfficeArtWordDrawing.
    drawings.extend(art_record(0xf002, 15, &group));
    fixture.tables.push((50, drawings));

    let mut anchor = [0; 26];
    put(&mut anchor, 0, child_id);
    put(&mut anchor, 12, 1000);
    put(&mut anchor, 16, 600);
    anchor[20..22].copy_from_slice(&0x74u16.to_le_bytes());
    let positions = [0u32, 2].map(u32::to_le_bytes).concat();
    fixture.tables.push((40, [positions, anchor.to_vec()].concat()));

    let mut ranges = [0u32, 8, 9].map(u32::to_le_bytes).concat();
    let mut record = [0; 22];
    put(&mut record, 0, 1);
    put(&mut record, 14, child_id);
    ranges.extend(record);
    ranges.extend([0; 22]); // Final reusable FTXBXS guard.
    fixture.tables.push((56, ranges));

    let document = super::story::decode(&fixture.package(), None).unwrap().unwrap();
    let shape = &document.body[0].as_para().unwrap().objects[0];
    let InlineObject::Shape { kind: ShapeKind::TextBox, w, h, story: Some(part), .. } = shape else { panic!("expected an editable text box") };
    assert_eq!((*w, *h), (50., 30.));
    let story = document.parts.get(part).unwrap();
    assert_eq!(story.kind, PartKind::TextBox);
    assert_eq!(story.blocks[0].as_para().unwrap().text, "Caption");
}

#[test]
fn simple_hyperlink_retains_its_label_and_target() {
    let mut fixture = Fixture::default();
    fixture.latin("Before \x13HYPERLINK \"https://example.org/guide\"\x14Guide\x15 after\r");
    let document = super::story::decode(&fixture.package(), None).unwrap().unwrap();
    let paragraph = document.body[0].as_para().unwrap();
    assert_eq!(paragraph.text, "Before Guide after");
    assert_eq!(paragraph.runs.len(), 3);
    assert_eq!(paragraph.runs[1].props.link.as_deref(), Some("https://example.org/guide"));
    assert!(paragraph.runs[2].props.link.is_none());
}

#[test]
fn table_of_contents_keeps_nested_fields_across_paragraphs() {
    use skaf_docs_model::InlineObject;

    let text = "\x13TOC \x14First\t\x13PAGEREF bookmark \x145\x15\rSecond\x15\r";
    let markers = text
        .bytes()
        .enumerate()
        .filter_map(|(position, byte)| {
            let flags = match (position, byte) {
                (0, 0x13) => 13,
                (_, 0x13) => 37,
                (_, 0x14) => 0xff,
                (_, 0x15) if position < text.len() - 2 => 0xc0,
                (_, 0x15) => 0x80,
                _ => return None,
            };
            Some((position as u32, [byte, flags]))
        })
        .collect::<Vec<_>>();
    let mut fixture = Fixture::default();
    fixture.latin(text);
    fixture.fields.extend(markers.iter().map(|(cp, _)| *cp).chain([text.len() as u32]).flat_map(u32::to_le_bytes));
    fixture.fields.extend(markers.into_iter().flat_map(|(_, record)| record));

    let document = super::story::decode(&fixture.package(), None).unwrap().unwrap();
    assert_eq!(document.body.len(), 2);
    let first = document.body[0].as_para().unwrap();
    let second = document.body[1].as_para().unwrap();
    assert!(matches!(
        first.objects.as_slice(),
        [InlineObject::FieldStart { instr, .. }, InlineObject::Field { instr: page, result, .. }]
            if instr == "TOC" && page == "PAGEREF bookmark" && result == "5"
    ));
    assert_eq!(second.objects, [InlineObject::FieldEnd]);
    assert!(second.text.starts_with("Second"));
}

/// Check the original Apache POI corpus against document-specific expectations.
#[test]
#[ignore = "requires the binary Word test corpus"]
fn native_build_opens_the_supported_poi_corpus() {
    let root = std::env::var_os("SKAF_DOCBIN_CORPUS").expect("point SKAF_DOCBIN_CORPUS at the document corpus");
    let mut loaded = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("doc")) {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        match path.file_name().and_then(|name| name.to_str()) {
            Some("PasswordProtected.doc") => {
                assert!(is_encrypted(&bytes));
                assert!(matches!(read(&bytes), Err(DocbinError::PasswordRequired)));
                assert!(matches!(read_with_password(&bytes, Some("deliberately incorrect")), Err(DocbinError::WrongPassword)));
            }
            _ => {
                let doc = read(&bytes).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                let name = path.file_name().unwrap().to_str().unwrap();
                check_source_features(name, &doc);
                if matches!(name, "Word6.doc" | "Word95.doc") {
                    check_legacy_ascii_story(&bytes, &doc);
                }
                let shared = skaf_docs_docx::to_shared_model(&doc).unwrap();
                let copied = super::from_shared_model(shared).unwrap();
                assert_eq!(doc, copied, "model transfer changed {name}");
                loaded += 1;
            }
        }
    }
    assert_eq!(loaded, 21);
}

#[test]
fn only_a_complete_word_property_can_reference_the_data_stream() {
    let paragraph_color = [0x27, 0x64, 0x46, 0x66, 0, 0];
    assert!(!super::properties::references_data_stream(&paragraph_color));
    assert!(!super::properties::references_data_stream(&[0x46, 0x66]));
    assert!(super::properties::references_data_stream(&[0x46, 0x66, 0, 0, 0, 0]));
}

fn linked_textbox_fixture(count: u32, tail_target: Option<u32>, second_ordinal: u32) -> Fixture {
    let mut fixture = Fixture::default();
    fixture.latin("\x08\x08\rPart one. Part two.\r\r");
    fixture.textboxes = Some(21);

    let head = 1026u32;
    let tail = 1027u32;
    let root = art_record(0xf00a, 2, &[1024u32, 5].map(u32::to_le_bytes).concat());
    let mut group = art_record(0xf004, 15, &[art_record(0xf009, 1, &[0; 16]), root].concat());
    let mut anchors = [0, 1, 3u32].map(u32::to_le_bytes).concat();
    for (shape, ordinal, next) in [(head, 0, Some(tail)), (tail, second_ordinal, tail_target)] {
        let id = (1u32 << 16) | ordinal;
        let mut drawing = art_record(0xf00a, (202 << 4) | 2, &[shape, 0x0a00].map(u32::to_le_bytes).concat());
        let mut properties = 0x80u16.to_le_bytes().to_vec();
        properties.extend(id.to_le_bytes());
        if let Some(target) = next {
            properties.extend(0x8au16.to_le_bytes());
            properties.extend(target.to_le_bytes());
        }
        drawing.extend(art_record(0xf00b, ((properties.len() / 6) as u16) << 4 | 3, &properties));
        drawing.extend(art_record(0xf00d, 0, &id.to_le_bytes()));
        group.extend(art_record(0xf004, 15, &drawing));

        let mut anchor = [0; 26];
        put(&mut anchor, 0, shape);
        put(&mut anchor, 12, 1000);
        put(&mut anchor, 16, 600);
        anchor[20..22].copy_from_slice(&0x74u16.to_le_bytes());
        anchors.extend(anchor);
    }
    let mut drawings = art_record(0xf000, 15, &[]);
    drawings.push(0);
    drawings.extend(art_record(0xf002, 15, &art_record(0xf003, 15, &group)));
    fixture.tables.extend([(50, drawings), (40, anchors)]);

    let mut directory = [0, 20, 21u32].map(u32::to_le_bytes).concat();
    let mut first = [0; 22];
    put(&mut first, 0, count);
    put(&mut first, 14, head);
    directory.extend(first);
    directory.extend([0; 22]);
    fixture.tables.push((56, directory));

    let mut breaks = if count == 1 { [0, 20, 21u32].map(u32::to_le_bytes).concat() } else { [0, 10, 20, 21u32].map(u32::to_le_bytes).concat() };
    breaks.extend(std::iter::repeat_n(0, 6 * (count.min(2) as usize + 1)));
    fixture.tables.push((75, breaks));
    fixture
}

#[test]
fn binary_textbox_links_survive_editable_docx_roundtrip() {
    use skaf_docs_model::{PartKind, StoryRef};

    for count in [1, 2] {
        let bytes = linked_textbox_fixture(count, None, 1).package();
        let original = super::story::decode(&bytes, None).unwrap().unwrap();
        let saved = skaf_docs_docx::write(&original).unwrap();
        let reopened = skaf_docs_docx::read(&saved).unwrap();
        for doc in [original, reopened] {
            let chains = doc.text_box_chains();
            let [head, follower] = chains[0][..] else { panic!("expected exactly two linked text boxes") };
            assert_eq!(chains.len(), 1);
            assert_eq!(doc.parts[&head].kind, PartKind::TextBox);
            assert_eq!(doc.parts[&follower].kind, PartKind::TextBox);
            assert_eq!(doc.plain_text(StoryRef::part(head)), "Part one. Part two.");
            assert_eq!(doc.plain_text(StoryRef::part(follower)), "");
        }
    }
}

#[test]
fn invalid_linked_textboxes_do_not_return_a_partial_document() {
    for (count, target, ordinal) in [(2, Some(1026), 1), (2, Some(4000), 1), (2, None, 2), (3, None, 1)] {
        let bytes = linked_textbox_fixture(count, target, ordinal).package();
        assert!(super::story::decode(&bytes, None).unwrap().is_none());
    }
}

#[test]
fn legacy_link_label_and_page_field_share_the_internal_target() {
    use skaf_docs_model::InlineObject;
    let mut doc = Fixture::default();
    let source = "\x13HYPERLINK \\l \"chap2\"\x14Title\t\x13PAGEREF chap2\x1419\x15\x15\r";
    doc.latin(source);
    let mut records = Vec::new();
    for (cp, unit) in source.bytes().enumerate() {
        let kind = match unit {
            19 if cp == 0 => 88,
            19 => 37,
            20 => 255,
            21 if source.as_bytes()[cp + 1] == 21 => 0xc0,
            21 => 0x80,
            _ => continue,
        };
        doc.fields.extend((cp as u32).to_le_bytes());
        records.extend([unit, kind]);
    }
    doc.fields.extend((source.len() as u32).to_le_bytes());
    doc.fields.extend(records);
    let model = read(&doc.package()).unwrap();
    let line = model.body[0].as_para().unwrap();
    assert!(line.text.starts_with("Title\t"));
    assert!(matches!(line.objects.as_slice(),[InlineObject::Field{instr,result,..}] if instr=="PAGEREF chap2" && result=="19"));
    assert!(!line.runs.is_empty());
    for style in &line.runs {
        assert_eq!(style.props.link.as_deref(), Some("#chap2"));
    }
}

#[test]
fn private_field_results_do_not_become_display_text() {
    let mut fixture = Fixture::default();
    fixture.latin("\x13REF A\x14hidden\x15\r");
    fixture.fields.extend([0u32, 6, 13, 15].into_iter().flat_map(u32::to_le_bytes));
    fixture.fields.extend([19, 3, 20, 255, 21, 0xa0]);
    let model = read(&fixture.package()).unwrap();
    let line = model.body[0].as_para().unwrap();
    assert!(matches!(line.objects.as_slice(),[skaf_docs_model::InlineObject::Field{result,..}] if result.is_empty()));
    assert!(!line.text.contains("hidden"));
}

#[test]
fn outline_sections_share_parent_labels_and_keep_child_colors_after_save() {
    use skaf_docs_model::{Rgb, TextColor, numbering::Counters};
    let mut sample = Fixture::default();
    sample.latin("Report\r");
    sample.latin("Notes\r");
    let mut list = [0u8; 212];
    list[144] = 1;
    for index in 0..9 {
        list[index * 16 + 10] = 1;
    }
    list[2] = 1;
    list[18] = 1;
    list[19] = 4;
    list[148..152].copy_from_slice(&[b'.', 0, b')', 0]);
    sample.section.extend([0x02, 0xd2, 212]);
    sample.section.extend(list);
    sample.section.extend([0x38, 0xd2, 36]);
    sample.section.extend([0, 0, 0, 255, 100, 80, 60, 0]);
    sample.section.extend([0; 28]);

    let mut runs = sample.clx();
    let mut packet = Vec::new();
    for (index, depth) in [0u8, 1].into_iter().enumerate() {
        let ptr = 5 + 12 + 6 + index * 8;
        runs[ptr] = 1 + 2 * depth;
        packet.extend([1, 7, 0, 0x0a, 0x26, depth, 0x0b, 0x46, 0xff, 7]);
    }
    packet.extend(runs);
    let imported = read(&sample.package_with_clx(&packet)).unwrap();
    let saved = skaf_docs_docx::write(&imported).unwrap();
    let again = skaf_docs_docx::read(&saved).unwrap();
    for doc in [&imported, &again] {
        let first = doc.body[0].as_para().unwrap().props.numbering.unwrap();
        let second = doc.body[1].as_para().unwrap().props.numbering.unwrap();
        assert_eq!(first.num(), second.num());
        assert_eq!((first.level(), second.level()), (0, 1));
        let mut counters = Counters::default();
        assert_eq!(counters.next_label(&doc.numbering, first.num(), 0).unwrap().0, "1.");
        let (label, level) = counters.next_label(&doc.numbering, second.num(), 1).unwrap();
        assert_eq!(label, "1.1)");
        assert_eq!(level.chr.color, Some(TextColor::explicit(Rgb(100, 80, 60))));
    }
    // The last level cannot consume more UTF-16 units than the shared pool.
    sample.section[3 + 8 * 16 + 1] = 31;
    assert!(read(&sample.package_with_clx(&packet)).is_err());
}

#[test]
fn across_row_legacy_list_can_number_only_the_first_paragraph_in_each_cell() {
    fn input(single: u8) -> Vec<u8> {
        let mut doc = Fixture::default();
        for piece in ["first\r", "second\x07", "third\x07"] {
            doc.latin(piece)
        }
        let mut runs = doc.clx();
        let mut modifiers = Vec::new();
        for i in 0..3 {
            runs[5 + 16 + 8 * i + 6] = 1 + 2 * i as u8;
            let mut data = vec![0x16, 0x24, 1, 0x0b, 0x46, 0xff, 7, 0x3e, 0xc6, 84];
            let mut descriptor = [0; 84];
            descriptor[10] = 1;
            descriptor[16] = single;
            descriptor[17] = 1;
            descriptor[2] = 1;
            descriptor[20] = b'.';
            data.extend(descriptor);
            if i == 2 {
                data.extend([0x17, 0x24, 1])
            }
            modifiers.extend([1, data.len() as u8, 0]);
            modifiers.extend(data);
        }
        modifiers.extend(runs);
        doc.package_with_clx(&modifiers)
    }
    for flag in [0, 1] {
        let document = read(&input(flag)).unwrap();
        let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&document).unwrap()).unwrap();
        for doc in [&document, &reopened] {
            let cells = &doc.body[0].as_table().unwrap().rows[0].cells;
            let number = |cell: usize, line: usize| cells[cell].blocks[line].as_para().unwrap().props.numbering.map_or(0, |n| n.num());
            assert_ne!(number(0, 0), 0);
            assert_eq!(number(1, 0), number(0, 0));
            assert_eq!(number(0, 1), if flag == 1 { 0 } else { number(0, 0) });
        }
    }
    assert!(read(&input(2)).is_err());
}

#[test]
fn word97_down_column_labels_are_editable_and_remain_ordered_on_reopen() {
    use skaf_docs_model::numbering::Counters;
    let mut sample = Fixture::default();
    for word in ["a\x07", "b\x07", "c\x07", "d\x07"] {
        sample.latin(word)
    }
    let mut pieces = sample.clx();
    let mut clx = Vec::new();
    for i in 0..4 {
        pieces[5 + 5 * 4 + i * 8 + 6] = 1 + 2 * i as u8;
        let mut props = vec![0x16, 0x24, 1, 0x0b, 0x46, 0xff, 7, 0x3e, 0xc6, 84];
        let mut raw = [0u8; 84];
        raw[10] = 7;
        raw[16] = 1;
        raw[2] = 1;
        raw[20] = b')';
        props.extend(raw);
        if i % 2 == 1 {
            props.extend([0x17, 0x24, 1])
        }
        clx.extend([1, props.len() as u8, 0]);
        clx.extend(props);
    }
    clx.extend(pieces);
    let doc = read(&sample.package_with_clx(&clx)).unwrap();
    let copy = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
    for input in [&doc, &copy] {
        let rows = &input.body[0].as_table().unwrap().rows;
        let mut counters = Counters::default();
        let mut labels = Vec::new();
        for cell in rows.iter().flat_map(|r| &r.cells) {
            let list = cell.blocks[0].as_para().unwrap().props.numbering.unwrap();
            labels.push(counters.next_label(&input.numbering, list.num(), list.level()).unwrap().0);
        }
        assert_eq!(labels, ["7)", "9)", "8)", "10)"]);
    }
}
