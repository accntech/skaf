//! Integration tests for system color fonts and the page rasterizer.
#![cfg(not(target_arch = "wasm32"))]

use skaf_docs_fonts::FontDb;
use skaf_docs_layout::display::{DisplayOptions, Draw, page_display};
use skaf_docs_layout::{LayoutCache, LayoutOptions, Page, layout};
use skaf_docs_model::{CharProps, Document, Paragraph, para_block};

use crate::{RenderOptions, Rendered, render_page};

const SCALE: f32 = 2.0;
const KNOWN_FONTS: [&str; 3] = ["Apple Color Emoji", "Noto Color Emoji", "Segoe UI Emoji"];

struct Example {
    doc: Document,
    page: Page,
    ranges: Vec<[u32; 4]>,
}

impl Example {
    fn new(format: CharProps) -> Option<Self> {
        let glyphs = ['🧠', '✅'];
        let is_color = |family: &str| KNOWN_FONTS.contains(&family);
        if glyphs.iter().any(|&ch| !FontDb::global().fallback_for(ch, u32::MAX).is_some_and(|face| is_color(&face.family))) {
            eprintln!("color font fixture unavailable");
            return None;
        }
        let mut doc = Document::new();
        doc.body = vec![para_block(Paragraph::with_text("status 🧠 / ✅ complete", format))];
        let mut laid_out = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
        let page = laid_out.pages.remove(0);
        let mut ranges = Vec::new();
        for command in page_display(&doc, &page, &DisplayOptions::default()) {
            if let Draw::Glyphs { face, size, glyphs, .. } = command
                && is_color(&face.family)
            {
                ranges.extend(glyphs.into_iter().map(|(_, x, y)| [x, y - size, x + size, y].map(|p| (p * SCALE) as u32)));
            }
        }
        assert_eq!(ranges.len(), 2, "both symbols must select color glyphs");
        Some(Self { doc, page, ranges })
    }

    fn render(&self, dark: bool) -> Rendered {
        render_page(
            &self.doc,
            &self.page,
            SCALE,
            &RenderOptions { appearance: crate::PaperAppearance { dark, ..Default::default() }, ..Default::default() },
        )
    }
}

fn has_saturation([r, g, b, _]: [u8; 4]) -> bool {
    let components = [r, g, b];
    components.into_iter().max().unwrap_or_default().abs_diff(components.into_iter().min().unwrap_or_default()) > 60
}

fn assert_colors(example: &Example) {
    let page = example.render(false);
    for &[left, top, right, bottom] in &example.ranges {
        let count: usize = (top..bottom).map(|y| (left..right).filter(|&x| has_saturation(page.pixel(x, y))).count()).sum();
        assert!(count > 20, "glyph at ({left}, {top}) drew only {count} colored pixels");
    }
}

#[test]
fn system_emoji_use_palette_colors() {
    if let Some(example) = Example::new(CharProps::default()) {
        assert_colors(&example);
    }
}

#[test]
fn emoji_without_outlines_render_with_shadow_and_outline_styling() {
    if let Some(example) = Example::new(CharProps { outline: Some(true), shadow: Some(true), ..Default::default() }) {
        assert_colors(&example);
    }
}

#[test]
fn dark_mode_preserves_the_palette_inside_emoji() {
    let Some(example) = Example::new(CharProps::default()) else { return };
    let (light, dark) = (example.render(false), example.render(true));
    for [left, top, right, bottom] in example.ranges {
        let mut sampled = 0;
        for y in top + 1..bottom.saturating_sub(1) {
            for x in left + 1..right.saturating_sub(1) {
                let interior = (y - 1..=y + 1).all(|row| (x - 1..=x + 1).all(|col| has_saturation(light.pixel(col, row))));
                if interior {
                    sampled += 1;
                    let (before, after) = (light.pixel(x, y), dark.pixel(x, y));
                    assert!(before.into_iter().zip(after).all(|(a, b)| a.abs_diff(b) <= 2), "color changed at ({x}, {y})");
                }
            }
        }
        assert!(sampled > 10);
    }
}
