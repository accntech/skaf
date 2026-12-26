//! Font substitutions must keep Times metrics only for glyphs Times covers.

use std::collections::BTreeSet;

use skaf_docs_fonts::FontDb;
use skaf_docs_model::{CharProps, Document, Paragraph, para::InlineObject, para_block, props::LineSpacing};

use super::{Placed, lay};
use crate::{
    fields::FieldCtx,
    para::{Grid, ParaEnv, ParaLayout, is_times_twin, layout_para_in},
};

const TWIN: &str = "Tinos";
const UNMAP: [usize; 3] = [0x1dcd, 0x2012, 0x20bd];

fn be16(data: &[u8], offset: usize) -> usize {
    usize::from(u16::from_be_bytes(data[offset..offset + 2].try_into().unwrap()))
}

fn be32(data: &[u8], offset: usize) -> usize {
    u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap()) as usize
}

fn locate(data: &[u8], lookup: &[u8; 4]) -> (usize, usize) {
    for header in data[12..].as_chunks::<16>().0.iter().take(be16(data, 4)) {
        if &header[..4] == lookup {
            return (be32(header, 8), be32(header, 12));
        }
    }
    panic!("missing font table {lookup:?}");
}

fn unmap_format_four(data: &mut [u8], offset: usize) {
    let entries = be16(data, offset + 6) / 2;
    let end_code = offset + 14;
    let start_code = end_code + entries * 2 + 2;
    for entry in 0..entries {
        let start = be16(data, start_code + 2 * entry);
        let stop = be16(data, end_code + 2 * entry);
        let address = start_code + 4 * entries + entry * 2;
        let relative = be16(data, address);
        if relative > 0 {
            for code in UNMAP.into_iter().filter(|&code| (start..=stop).contains(&code)) {
                let pos = address + relative + 2 * (code - start);
                data[pos..pos + 2].fill(0);
            }
        }
    }
}

fn unmap_format_twelve(data: &mut [u8], table: usize) {
    let groups = be32(data, table + 12);
    let first = table + 16;
    let mut out = first;
    for row in (first..first + groups * 12).step_by(12) {
        let low = be32(data, row);
        let high = be32(data, row + 4);
        if low == high && UNMAP.contains(&low) {
            continue;
        }
        data.copy_within(row..row + 12, out);
        if (low..=high).contains(&0x1dcd) {
            data[out + 4..out + 8].copy_from_slice(&0x1dccu32.to_be_bytes());
        }
        out += 12;
    }
    let retained = ((out - first) / 12) as u32;
    data[table + 12..table + 16].copy_from_slice(&retained.to_be_bytes());
}

fn private_twin() -> FontDb {
    crate::test_fonts();
    let db = FontDb::test_fonts();
    let original = skaf_docs_fonts::word::resolve_in(&db, "Inter", false, false).face;
    assert!(!original.covers('☐') && !original.covers('Ϸ'));
    let mut font = original.data().to_vec();
    let (address, length) = locate(&font, b"name");
    let names = &mut font[address..address + length];
    let units = |word: &str| word.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for (source, replacement) in [(units("Inter"), units(TWIN)), (b"Inter".to_vec(), TWIN.as_bytes().to_vec())] {
        for at in 0..=names.len() - source.len() {
            let target = &mut names[at..at + source.len()];
            if target == source.as_slice() {
                target.copy_from_slice(&replacement);
            }
        }
    }
    let (table, _) = locate(&font, b"cmap");
    let offsets: BTreeSet<_> = (0..be16(&font, table + 2)).map(|i| table + be32(&font, table + 8 + 8 * i)).collect();
    for position in offsets {
        match be16(&font, position) {
            4 => unmap_format_four(&mut font, position),
            12 => unmap_format_twelve(&mut font, position),
            _ => {}
        }
    }
    db.add_font(font);
    assert!(!FontDb::global().has_family(TWIN));
    db
}

fn private_layout(db: &FontDb, paragraph: &Paragraph) -> ParaLayout {
    let mut document = Document::new();
    document.body = vec![para_block(paragraph.clone())];
    let fields = FieldCtx::default();
    layout_para_in(
        paragraph,
        &ParaEnv {
            width: 468.,
            fields: &fields,
            doc: &document,
            eq_number: 0,
            space_before: 0.,
            numeral: Default::default(),
            show_hidden: false,
            hide_deleted: Default::default(),
            field_codes: false,
            typing_word: None,
            label: None,
            proofing: None,
            joined: false,
            fit_objects: false,
            fitted: &[],
            grid: Grid::default(),
            read_line_spacing: None,
            table: None,
            exclusions: &[],
        },
        db,
    )
}

fn field(text: &str, chr: &CharProps) -> Paragraph {
    let mut paragraph = Paragraph::new();
    paragraph.push_object(
        InlineObject::Field {
            result: text.to_owned(),
            instr: "MERGEFIELD name".to_owned(),
            form: String::new(),
            code: false,
            dirty: false,
            locked: false,
        },
        chr,
    );
    paragraph
}

fn measure(db: &FontDb, text: &str, family: &str) -> ParaLayout {
    let chr = CharProps { font: Some(family.to_owned()), size: Some(14.), ..Default::default() };
    private_layout(db, &Paragraph::with_text(text, chr))
}

fn same_height(observed: f32, expected: f32) {
    assert!((observed - expected).abs() < 0.01, "{observed} vs {expected}");
}

#[test]
fn absent_glyphs_preserve_metrics_only_when_times_covers_them() {
    let db = private_twin();
    for name in [TWIN, "Times New Roman"] {
        let face = skaf_docs_fonts::word::resolve_in(&db, name, false, false).face;
        assert_eq!(face.family, TWIN);
        for ch in ['₽', '‒', 'Ϸ', '☐', '\u{1dcd}', '\u{0305}'] {
            assert!(!face.covers(ch), "unexpected glyph for {ch:?}");
        }
    }
    let height = |sample: &str, font| measure(&db, sample, font).lines[0].height;
    let twin = height("Aa", TWIN);
    for same in ["A₽a", "A‒a", "AϷa", "AϷ\u{0305}a"] {
        same_height(height(same, TWIN), twin);
    }
    let box_height = height("A☐a", TWIN);
    assert!(box_height > twin + 1.);
    same_height(height("A☐a", "Times New Roman"), box_height);
    assert!(height("A₽☐a", TWIN) > twin + 1.);
    for (sample, expected) in [("A₽\nA☐\nA₽", vec![false, true, false]), ("A☐\nA₽", vec![true, false])] {
        let paragraph = measure(&db, sample, TWIN);
        for (line, taller) in paragraph.lines.iter().zip(expected) {
            if taller {
                assert!(line.height > twin + 1.);
            } else {
                same_height(line.height, twin);
            }
        }
    }
    let combined = measure(&db, "AϷ\u{1dcd}a", TWIN);
    assert!(combined.lines[0].height > twin + 1.);
    assert_eq!(combined.clusters.iter().filter(|c| (c.start, c.end) == (1, "AϷ\u{1dcd}".len())).count(), 1);
    let face = CharProps { font: Some(TWIN.to_owned()), size: Some(14.), ..Default::default() };
    same_height(private_layout(&db, &field("₽", &face)).lines[0].height, twin);
    assert!(private_layout(&db, &field("₽☐", &face)).lines[0].height > twin + 1.);
    assert!(!is_times_twin("Times New Roman") && is_times_twin(TWIN) && is_times_twin("Liberation Serif"));
    for sample in ["AϷa", "A☐a"] {
        assert!(height(sample, "Inter") > height("Aa", "Inter") + 1.);
    }
}

#[test]
fn east_asian_spacing_consults_the_private_database() {
    let db = private_twin();
    let props = CharProps { font_ea: Some(TWIN.to_owned()), size: Some(16.), ..Default::default() };
    let space = |enabled| {
        let mut text = Paragraph::with_text("日9", props.clone());
        text.props.auto_space_dn = Some(enabled);
        private_layout(&db, &text).clusters[0].adv
    };
    assert_eq!(space(true), space(false));
}

fn first_line(para: Paragraph) -> f32 {
    let mut document = Document::new();
    document.body = vec![para_block(para)];
    let laid = lay(&document);
    laid.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(para.lines[0].height),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_field_uses_the_same_tallest_glyph_height_as_plain_text() {
    crate::test_fonts();
    let props = CharProps { size: Some(10.), font: Some("JetBrains Mono".into()), ..Default::default() };
    let double = |mut paragraph: Paragraph| {
        paragraph.props.line_spacing = Some(LineSpacing::Multiple(1.5));
        first_line(paragraph)
    };
    same_height(double(field("Aƀ", &props)), double(Paragraph::with_text("Aƀ", props)));
}

#[test]
fn spaces_do_not_raise_small_complex_script_field_lines() {
    crate::test_fonts();
    let props = CharProps { size: Some(24.), size_cs: Some(8.), font: Some("Inter".into()), font_cs: Some("Inter".into()), ..Default::default() };
    let western = first_line(Paragraph::with_text("A", props.clone()));
    for sample in ["שלום ", " שלום"] {
        let plain = first_line(Paragraph::with_text(sample, props.clone()));
        assert!(plain + 1. < western);
        same_height(first_line(field(sample, &props)), plain);
    }
}

#[test]
fn contextual_arabic_shapes_keep_twin_height_and_stay_together() {
    let db = private_twin();
    let expected = measure(&db, "Aa", TWIN).lines[0].height;
    for glyph in ['ﷺ', '﷼'] {
        same_height(measure(&db, &format!("A{glyph}a"), TWIN).lines[0].height, expected);
    }
    let joined = measure(&db, "ل\u{08f0}ا", TWIN);
    same_height(joined.lines[0].height, expected);
    assert_eq!(joined.clusters[0].style, joined.clusters[1].style);
}
