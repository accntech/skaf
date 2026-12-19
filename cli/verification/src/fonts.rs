//! Regenerate the two test fonts with one empty glyph and one triangle.

use anyhow::{Context, Result};
use std::{fs, path::Path};

const FAMILY: &str = "Skaf Geometry Fixture";
const TRIANGLE: u16 = 0x25b2;
const ADVANCE: u16 = 600;
const ASCENT: u16 = 800;
const DESCENT: i16 = -200;
const CREATED: u32 = 3_500_000_000;
const BOUNDS: [u16; 4] = [40, 0, 560, 700];

pub fn generate(output: &Path) -> Result<()> {
    let fixtures = [
        ("triangle.ttf", "MIT License"),
        ("unsupported.ttf", "CC0 1.0 Universal"),
    ];
    for (file, license) in fixtures {
        let path = output.join(file);
        fs::write(&path, font(license)).with_context(|| format!("write {}", path.display()))?;
    }
    Ok(())
}

fn words(fields: &[u16]) -> Vec<u8> {
    fields
        .iter()
        .flat_map(|field| field.to_be_bytes())
        .collect()
}

fn head() -> Vec<u8> {
    // TrueType 1.0, revision 1.0, zeroed checksum adjustment, and the magic number.
    let mut data = words(&[1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 3, 1000]);
    for timestamp in [CREATED; 2] {
        data.extend(u64::from(timestamp).to_be_bytes());
    }
    data.extend(words(&BOUNDS));
    // Regular style, minimum 3 ppem, directional hints, and short 'loca' offsets.
    data.extend(words(&[0, 3, 2, 0, 0]));
    data
}

fn horizontal_header() -> Vec<u8> {
    let [left, _, right, _] = BOUNDS;
    words(&[
        1,
        0,
        ASCENT,
        DESCENT as u16,
        0,
        ADVANCE,
        left,
        ADVANCE - right,
        right,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        1,
    ])
}

fn os2() -> Vec<u8> {
    let mut fields = [0; 48];
    fields[..4].copy_from_slice(&[3, ADVANCE, 400, 5]); // Version, average width, and regular weight/width.
    fields[24] = 0x2000; // Unicode-range bit 45 covers geometric shapes.
    fields[29..31].fill(u16::from_be_bytes(*b"??"));
    fields[32..39].copy_from_slice(&[TRIANGLE, TRIANGLE, ASCENT, DESCENT as u16, 0, ASCENT, 200]);
    fields[46] = 32; // Default word-break character.
    words(&fields)
}

fn character_map() -> Vec<u8> {
    let mut data = words(&[0, 2]); // Both encoding records point to the same format 4 subtable.
    for (platform, encoding) in [(0, 3), (3, 1)] {
        data.extend(words(&[platform, encoding, 0, 20]));
    }
    data.extend(words(&[
        4,
        32,
        0,
        4,
        4,
        1,
        0,
        TRIANGLE,
        0xffff,
        0,
        TRIANGLE,
        0xffff,
        1u16.wrapping_sub(TRIANGLE),
        1,
        0,
        0,
    ]));
    data
}

fn glyph() -> Vec<u8> {
    let [left, _, right, top] = BOUNDS;
    let half_width = (right - left) / 2;
    let mut data = words(&[1, BOUNDS[0], BOUNDS[1], BOUNDS[2], BOUNDS[3], 2, 0]);
    // Three on-curve points. The first x delta is a byte, and its y delta is zero.
    data.extend([0x33, 0x01, 0x01, left as u8]);
    data.extend(words(&[
        half_width,
        half_width,
        top,
        0u16.wrapping_sub(top),
    ]));
    data
}

fn naming(license: &str) -> Vec<u8> {
    let full_name = format!("{FAMILY} Regular");
    let names = [
        (1, FAMILY),
        (2, "Regular"),
        (4, &full_name),
        (6, "SkafGeometryFixture-Regular"),
        (13, license),
    ];
    let count = 2 * names.len() as u16;
    let mut data = words(&[0, count, 6 + count * 12]);
    let mut strings = Vec::new();
    for (platform, encoding, language) in [(1, 0, 0), (3, 1, 0x0409)] {
        for (id, name) in names {
            let bytes = if platform == 1 {
                name.as_bytes().to_vec()
            } else {
                name.encode_utf16().flat_map(u16::to_be_bytes).collect()
            };
            data.extend(words(&[
                platform,
                encoding,
                language,
                id,
                bytes.len() as u16,
                strings.len() as u16,
            ]));
            strings.extend(bytes);
        }
    }
    data.extend(strings);
    data
}

fn postscript() -> Vec<u8> {
    let mut data = words(&[2, 0]); // Format 2.0, which names the glyphs.
    data.resize(32, 0);
    data.extend(words(&[2, 0, 258])); // Two glyph names, .notdef and the first custom name.
    data.extend(b"\x08triangle");
    data
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

fn font(license: &str) -> Vec<u8> {
    let glyph = glyph();
    let loca = words(&[0, 0, (glyph.len() / 2) as u16]);
    // Keep the original fixture's physical table order. The directory is sorted by tag.
    let tables = [
        (b"head", head()),
        (b"hhea", horizontal_header()),
        (
            b"maxp",
            words(&[1, 0, 2, 3, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]),
        ),
        (b"OS/2", os2()),
        (b"hmtx", words(&[ADVANCE, 0, BOUNDS[0]])),
        (b"cmap", character_map()),
        (b"loca", loca),
        (b"glyf", glyph),
        (b"name", naming(license)),
        (b"post", postscript()),
    ];
    let count = tables.len() as u16;
    let search_range = 8 * 16; // Eight is the largest power of two no greater than count.
    let mut bytes = words(&[1, 0, count, search_range, 3, count * 16 - search_range]);
    let data_offset = bytes.len() + tables.len() * 16;
    bytes.resize(data_offset, 0);
    let mut directory = Vec::with_capacity(tables.len());
    for (tag, table) in tables {
        let offset = bytes.len();
        directory.push((tag, checksum(&table), offset as u32, table.len() as u32));
        bytes.extend(table);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    directory.sort_unstable_by_key(|record| record.0);
    for (entry, (tag, sum, offset, length)) in bytes[12..data_offset]
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .zip(directory)
    {
        entry[..4].copy_from_slice(tag);
        entry[4..8].copy_from_slice(&sum.to_be_bytes());
        entry[8..12].copy_from_slice(&offset.to_be_bytes());
        entry[12..16].copy_from_slice(&length.to_be_bytes());
    }
    let adjustment = 0xb1b0_afbau32.wrapping_sub(checksum(&bytes));
    bytes[data_offset + 8..data_offset + 12].copy_from_slice(&adjustment.to_be_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_fonts_match_the_embedding_fixtures() -> Result<()> {
        let output = tempfile::tempdir()?;
        generate(output.path())?;
        let fixture_dir = crate::root().join("tests/support");
        for name in ["triangle.ttf", "unsupported.ttf"] {
            assert_eq!(
                fs::read(output.path().join(name))?,
                fs::read(fixture_dir.join(name))?,
                "{name}"
            );
        }
        Ok(())
    }
}
