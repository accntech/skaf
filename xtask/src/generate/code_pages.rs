use std::path::Path;

use anyhow::{Context, Result};
use encoding_rs::{Encoding, MACINTOSH};
use oem_cp::code_table::DECODING_TABLE_CP_MAP;

// The importer and keyboard tables in skaf-code-pages address rows by position.
const PAGES: [u16; 26] = [
    874, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258, 10000, 437, 737, 850, 852, 857, 866,
    720, 775, 855, 860, 861, 863, 864, 865, 869,
];

fn table() -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(PAGES.len() * 256);
    for page in PAGES {
        let oem = DECODING_TABLE_CP_MAP.get(&page);
        let encoding = match page {
            10000 => Some(MACINTOSH),
            1250..=1258 => Encoding::for_label(format!("windows-{page}").as_bytes()),
            _ => None,
        };
        for byte in 128..=255 {
            let ch = if let Some(table) = oem {
                table
                    .decode_char_checked(byte)
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
            } else {
                let codec = encoding.with_context(|| format!("Unknown code page {page}"))?;
                codec
                    .decode_without_bom_handling(&[byte])
                    .0
                    .chars()
                    .next()
                    .context("Empty character")?
            };
            let scalar = match (page, byte, ch) {
                // Preserve unassigned C1 controls only in Western European text.
                (1252, _, _) => ch,
                (_, _, '\u{80}'..='\u{9f}') => char::REPLACEMENT_CHARACTER,
                (1255, 0xca, _) => '\u{05ba}', // Hebrew holam haser for vav
                _ => ch,
            };
            bytes.extend(u16::try_from(scalar as u32)?.to_le_bytes());
        }
    }
    Ok(bytes)
}

pub(super) fn generate(root: &Path, check: bool) -> Result<()> {
    super::write(
        &root.join("crates/code-pages/src/encoding.bin"),
        &table()?,
        check,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_upper_halves_match_the_importer() -> Result<()> {
        let expected = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/code-pages/src/encoding.bin"),
        )?;
        let actual = table()?;
        assert_eq!(actual.len(), expected.len());
        for (i, (value, stored)) in actual
            .as_chunks::<2>()
            .0
            .iter()
            .zip(expected.as_chunks::<2>().0)
            .enumerate()
        {
            assert_eq!(
                value,
                stored,
                "CP{} byte {:#x}",
                PAGES[i / 128],
                128 + i % 128
            );
        }
        Ok(())
    }
}
