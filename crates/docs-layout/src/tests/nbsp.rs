//! Layout uses ordinary space width for NBSP even when the two font metrics differ.

use std::ops::Range;

use crate::{Document, LayoutCache, LayoutOptions, Placed, layout};
use skaf_docs_model::{CharProps, Paragraph, para_block};

const FACE: &str = "NbspX";

fn read16(bytes: &[u8]) -> usize {
    usize::from(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read32(bytes: &[u8]) -> usize {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
}

fn font_table(font: &[u8], name: &[u8]) -> Range<usize> {
    let count = read16(&font[4..]);
    for record in font[12..].as_chunks::<16>().0.iter().take(count) {
        if &record[..4] == name {
            let offset = read32(&record[8..]);
            let size = read32(&record[12..]);
            return offset..offset + size;
        }
    }
    panic!("fixture has no requested table");
}

fn install() {
    crate::test_fonts();
    let face = skaf_docs_fonts::word::resolve("Inter", false, false).face;
    let mut font = face.data().to_vec();
    let space = face.glyph_for(' ') as usize;
    let nbsp = face.glyph_for('\u{a0}') as usize;
    let long_metrics = font_table(&font, b"hhea").start + 34;
    assert_ne!(space, nbsp);
    assert!(space < read16(&font[long_metrics..]) && nbsp < read16(&font[long_metrics..]));
    let metrics = font_table(&font, b"hmtx").start;
    let width = read16(&font[metrics + space * 4..]) as u16;
    let record = metrics + nbsp * 4;
    font[record..record + 2].copy_from_slice(&(width * 3).to_be_bytes());

    let names = font_table(&font, b"name");
    let text16 = |text: &str| text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for (needle, renamed) in [(text16("Inter"), text16(FACE)), (b"Inter".to_vec(), FACE.as_bytes().to_vec())] {
        let table = &mut font[names.clone()];
        let matches = table.windows(needle.len()).enumerate().filter_map(|(i, text)| (text == needle).then_some(i)).collect::<Vec<_>>();
        for i in matches {
            table[i..i + needle.len()].copy_from_slice(&renamed);
        }
    }
    skaf_docs_fonts::FontDb::global().add_font(font);
}

fn width(doc_text: &str) -> f32 {
    let format = CharProps { font: Some(FACE.into()), size: Some(15.0), ..Default::default() };
    let mut doc = Document::new();
    doc.body = vec![para_block(Paragraph::with_text(doc_text, format))];
    let page_layout = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
    let line = page_layout.pages.iter().flat_map(|page| &page.items).find_map(|item| match item {
        Placed::Lines { para, .. } => para.lines.first(),
        _ => None,
    });
    let x = &line.expect("paragraph line").xs;
    x[x.len() - 1] - x[0]
}

#[test]
fn no_break_space_width_ignores_the_fonts_wider_glyph() {
    install();
    let face = skaf_docs_fonts::word::resolve(FACE, false, false).face;
    assert_eq!(face.family, FACE);
    assert!(face.advance(face.glyph_for('\u{a0}')) > face.advance(face.glyph_for(' ')) * 2.5);
    let ordinary = width("x       x");
    let unbreakable = width("x\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}x");
    assert!((ordinary - unbreakable).abs() < 0.01, "{ordinary} versus {unbreakable}");
}
