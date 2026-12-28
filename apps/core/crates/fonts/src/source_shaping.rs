//! OpenType shaping for document fonts and user-selected source faces.

use harfrust::{Buffer, ClusterLevel, Direction, Font, ShapeOptions, ShaperFont};
use skrifa::{FontRef, GlyphId, Tag, raw::TableProvider};
use unicode_bidi::{Level, ParagraphBidiInfo};

use super::shaping::{ClusterEnds, MAX_ROW_BYTES, MAX_ROW_GLYPHS};

#[derive(Clone, Debug)]
pub struct ShapedGlyph {
    pub id: GlyphId,
    pub position: [f64; 2],
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct ShapedRun {
    pub glyphs: Vec<ShapedGlyph>,
    pub advance: f64,
}

pub fn required(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(ch, '\u{0300}'..='\u{036f}' | '\u{0590}'..='\u{0fff}' | '\u{1780}'..='\u{17ff}')
            || matches!(ch, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

pub fn has_thai_layout(bytes: &[u8]) -> bool {
    FontRef::new(bytes).is_ok_and(|face| thai_positioning(&face))
}

fn thai_positioning<'a>(font: &impl TableProvider<'a>) -> bool {
    let positioning = || {
        let gpos = font.gpos().ok()?;
        let catalog = gpos.script_list().ok()?;
        let features = gpos.feature_list().ok()?;
        let script = catalog.get(catalog.select(&[Tag::new(b"thai")])?.index).ok()?;
        let language = if let Some(explicit) = script.lang_sys_index_for_tag(Tag::new(b"dflt")) {
            script.lang_sys(explicit).ok()?.element
        } else {
            script.default_lang_sys()?.ok()?
        };
        let candidates = language.feature_indices().iter().map(|index| index.get()).chain(std::iter::once(language.required_feature_index()));
        Some(candidates.into_iter().any(|index| {
            features
                .feature_records()
                .get(usize::from(index))
                .is_some_and(|entry| [Tag::new(b"mark"), Tag::new(b"mkmk")].contains(&entry.feature_tag()))
        }))
    };
    positioning().unwrap_or(false)
}

pub fn shape(bytes: &[u8], text: &str) -> Result<ShapedRun, String> {
    check_row(text)?;
    if text.is_empty() {
        return Ok(ShapedRun { glyphs: Vec::new(), advance: 0.0 });
    }
    let font = source_font(bytes)?;
    shape_line(&font, text, false)
}

pub(crate) fn source_font(bytes: &[u8]) -> Result<Font, String> {
    FontRef::new(bytes).map_err(|error| error.to_string())?;
    // HarfRust's font owns its data. Build it once when shaping multiple words.
    Font::new(bytes.to_vec(), 0).ok_or_else(|| "could not open the source font for shaping".to_owned())
}

fn check_row(text: &str) -> Result<(), String> {
    if text.len() > MAX_ROW_BYTES || text.contains(['\r', '\n']) {
        return Err("shape one bounded text row at a time".into());
    }
    Ok(())
}

pub(crate) fn shape_line(font: &Font, text: &str, accept_legacy: bool) -> Result<ShapedRun, String> {
    check_row(text)?;
    let mut result = ShapedRun { glyphs: Vec::new(), advance: 0.0 };
    let tables = font.tables();
    let (mut thai_marks, mut contextual) = (false, false);
    for ch in text.chars().map(u32::from) {
        thai_marks |= matches!(ch, 0x0e31 | 0x0e33..=0x0e3a | 0x0e47..=0x0e4e);
        contextual |= matches!(ch, 0x0600..=0x06ff | 0x0750..=0x077f | 0x08a0..=0x0dff | 0x0e80..=0x0fff | 0x1780..=0x17ff);
    }
    if thai_marks && !accept_legacy && !thai_positioning(&tables) {
        return Err("the source subset has no Thai mark positioning (GPOS mark/mkmk); select its full font".into());
    }
    if contextual && tables.gsub().is_err() {
        return Err("the source subset has no contextual substitution tables; select its full font".into());
    }

    let bidi = ParagraphBidiInfo::new(
        text,
        Some(match unicode_bidi::get_base_direction(text) {
            unicode_bidi::Direction::Rtl => Level::rtl(),
            _ => Level::ltr(),
        }),
    );
    let (levels, ordered) = bidi.visual_runs(0..text.len());
    let shaper = ShaperFont::new(font);
    let em = f64::from(font.units_per_em().max(1));
    let mut buffer = Buffer::new();
    for range in ordered {
        let Some(run) = text.get(range.clone()) else { continue };
        buffer.set_cluster_level(ClusterLevel::MonotoneGraphemes);
        buffer.set_direction(if levels.get(range.start).is_some_and(Level::is_rtl) { Direction::RightToLeft } else { Direction::LeftToRight });
        buffer.push_str(run);
        buffer.guess_segment_properties();
        harfrust::shape(&shaper, &mut buffer, ShapeOptions::new()).map_err(|error| error.to_string())?;
        if buffer.glyph_infos().len() > MAX_ROW_GLYPHS - result.glyphs.len() {
            return Err("shaped row exceeds its geometry budget".into());
        }
        let ranges = ClusterEnds::new(run.len(), buffer.glyph_infos().iter().map(|glyph| glyph.cluster));
        let mut previous = None;
        for (glyph, location) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
            if glyph.glyph_id == 0 {
                let missing = run.get(glyph.cluster as usize..).and_then(|suffix| suffix.chars().next()).unwrap_or('\u{fffd}');
                return Err(format!(
                    "the full font lacks a required contextual glyph for {missing} (U+{:04X}); choose the complete source face",
                    u32::from(missing)
                ));
            }
            let contents = if previous == Some(glyph.cluster) { String::new() } else { ranges.text(run, glyph.cluster).to_owned() };
            previous = Some(glyph.cluster);
            result.glyphs.push(ShapedGlyph {
                id: GlyphId::new(glyph.glyph_id),
                position: [result.advance + f64::from(location.x_offset) / em, f64::from(location.y_offset) / em],
                text: contents,
            });
            result.advance += f64::from(location.x_advance) / em;
        }
        buffer.clear();
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Where the GPOS table starts in an sfnt.
    fn gpos(bytes: &[u8]) -> usize {
        let count = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
        let record = (0..count).map(|i| 12 + i * 16).find(|&r| &bytes[r..r + 4] == b"GPOS").unwrap();
        u32::from_be_bytes(bytes[record + 8..record + 12].try_into().unwrap()) as usize
    }

    fn u16_at(bytes: &[u8], at: usize) -> usize {
        u16::from_be_bytes([bytes[at], bytes[at + 1]]) as usize
    }

    /// Where the GPOS ScriptList starts.
    fn script_list(bytes: &[u8]) -> usize {
        gpos(bytes) + u16_at(bytes, gpos(bytes) + 4)
    }

    /// Where script `tag`'s table starts.
    fn script(bytes: &[u8], tag: &[u8; 4]) -> usize {
        let list = script_list(bytes);
        let record = (0..u16_at(bytes, list)).map(|i| list + 2 + i * 6).find(|&r| &bytes[r..r + 4] == tag).unwrap();
        list + u16_at(bytes, record + 4)
    }

    /// Retag script `from` as `to`, keeping the records sorted by tag as the shaper's binary
    /// search needs.
    fn retag_script(bytes: &mut [u8], from: &[u8; 4], to: &[u8; 4]) {
        let list = script_list(bytes);
        let count = u16_at(bytes, list);
        let mut records: Vec<[u8; 6]> = (0..count).map(|i| bytes[list + 2 + i * 6..list + 8 + i * 6].try_into().unwrap()).collect();
        records.iter_mut().find(|r| &r[..4] == from).unwrap()[..4].copy_from_slice(to);
        records.sort_by(|a, b| a[..4].cmp(&b[..4]));
        for (i, record) in records.iter().enumerate() {
            bytes[list + 2 + i * 6..list + 8 + i * 6].copy_from_slice(record);
        }
    }

    /// A shaper uses a font's `thai` script when it has one: marks the font registers only for
    /// Latin don't position Thai.
    #[test]
    fn thai_layout_counts_only_the_script_the_shaper_selects() {
        let mut bytes = crate::script::INTER_REGULAR.to_vec();
        // Inter's DFLT becomes a `thai` script whose default language system has no features;
        // its latn script keeps `mark` and `mkmk`.
        retag_script(&mut bytes, b"DFLT", b"thai");
        let thai = script(&bytes, b"thai");
        let language = thai + u16_at(&bytes, thai);
        assert_ne!(language, thai, "a default language system");
        bytes[language + 2..language + 6].copy_from_slice(&[0xFF, 0xFF, 0, 0]);
        assert!(!has_thai_layout(&bytes), "the latn script's marks are not the thai script's");
    }

    /// Given no language, the shaper takes a language system tagged `dflt` before the script's
    /// default one, in both directions.
    #[test]
    fn thai_layout_follows_a_language_system_tagged_dflt() {
        // Without DFLT the shaper falls back to latn, whose default language system has marks and
        // is shared by its CAT, MOL and ROM records. Cyrillic's default one has only `kern`.
        let mut base = crate::script::INTER_REGULAR.to_vec();
        retag_script(&mut base, b"DFLT", b"zzzz");
        assert!(has_thai_layout(&base));
        let latn = script(&base, b"latn");
        let kern_only = script(&base, b"cyrl") + u16_at(&base, script(&base, b"cyrl"));
        let kern_only = u16::try_from(kern_only - latn).unwrap().to_be_bytes();
        let rom = (0..u16_at(&base, latn + 2)).map(|j| latn + 4 + j * 6).find(|&r| &base[r..r + 4] == b"ROM ").unwrap();
        // ROM becomes `dflt` (still sorted last) and has only kerning: it wins over the default.
        let mut named_without = base.clone();
        named_without[rom..rom + 4].copy_from_slice(b"dflt");
        named_without[rom + 4..rom + 6].copy_from_slice(&kern_only);
        assert!(!has_thai_layout(&named_without), "the dflt language system has no marks");
        // The default has only kerning and the `dflt` one keeps the marks: it wins again.
        let mut default_without = base.clone();
        default_without[rom..rom + 4].copy_from_slice(b"dflt");
        default_without[latn..latn + 2].copy_from_slice(&kern_only);
        assert!(has_thai_layout(&default_without), "the dflt language system has the marks");
    }

    /// A GPOS table alone is not mark positioning: with its `mark` and `mkmk` features renamed,
    /// as in a kerning-only subset, a face can't stack Thai vowels and tones.
    #[test]
    fn thai_layout_needs_mark_positioning_features() {
        let inter = crate::script::INTER_REGULAR;
        assert!(has_thai_layout(inter), "Inter positions marks under its default script");
        let mut bytes = inter.to_vec();
        let table = gpos(&bytes);
        let features = table + u16_at(&bytes, table + 6);
        let mut renamed = 0;
        for i in 0..u16_at(&bytes, features) {
            let tag = features + 2 + i * 6;
            if matches!(&bytes[tag..tag + 4], b"mark" | b"mkmk") {
                bytes[tag..tag + 4].copy_from_slice(b"kern");
                renamed += 1;
            }
        }
        assert!(renamed > 0);
        assert!(FontRef::new(&bytes).unwrap().gpos().is_ok(), "the GPOS table still parses");
        assert!(!has_thai_layout(&bytes));
        let error = shape(&bytes, "กิ่").unwrap_err();
        assert!(error.contains("mark positioning"), "{error}");
    }

    #[test]
    fn thai_positioning_does_not_require_optional_gsub() {
        let Some(face) = crate::document_thai_font() else {
            eprintln!("skipping thai_positioning_does_not_require_optional_gsub: built without craft-fonts (set CRAFT_FONTS_DIR to run it)");
            return;
        };
        let mut bytes = face.bytes.to_vec();
        // Keep the actual GPOS anchors and outlines while removing optional substitutions.
        // Table payloads stay at their original offsets; no font fixture is committed.
        let count = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
        let tables: Vec<_> = bytes[12..12 + count * 16].as_chunks::<16>().0.iter().filter(|t| &t[..4] != b"GSUB").map(|t| t.to_vec()).collect();
        bytes[4..6].copy_from_slice(&(tables.len() as u16).to_be_bytes());
        for (i, table) in tables.iter().enumerate() {
            bytes[12 + i * 16..28 + i * 16].copy_from_slice(table);
        }
        assert!(FontRef::new(&bytes).unwrap().gsub().is_err());
        assert!(has_thai_layout(&bytes));
        let shaped = shape(&bytes, "กิ่ น้ำ").unwrap();
        assert!(shaped.advance > 0.0);
        assert!(shaped.glyphs.iter().all(|g| g.position.iter().all(|p| p.is_finite())));
    }
}
