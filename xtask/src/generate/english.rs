use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use flate2::{Compression, write::ZlibEncoder};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

const SIZE: u64 = 2_602_250;
const DIGEST: &str = "eeb30474c86b8af3469035ec1a0913e35905325ca885290db9dfed9881e230ac";

fn indexes(source: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut words = BTreeMap::new();
    for line in source.split(|&b| b == b'\n' || b == b'\r') {
        let mut word = Vec::new();
        let mut breaks = 0_u64;
        for &byte in line.trim_ascii() {
            if byte == 0xa5 && word.len() < 64 {
                breaks |= 1 << word.len();
            } else {
                word.push(byte.to_ascii_lowercase());
            }
        }
        if word.len() <= 64
            && word.iter().any(u8::is_ascii_alphabetic)
            && word.iter().all(|b| b.is_ascii_alphabetic() || *b == b'\'')
        {
            // Only keep breaks common to all spellings of a homograph.
            *words.entry(word).or_insert(breaks) &= breaks;
        }
    }
    let mut text = Vec::new();
    let mut masks = Vec::with_capacity(words.len() * 8);
    for (word, breaks) in words {
        if !text.is_empty() {
            text.push(b'\n');
        }
        text.extend(word);
        masks.extend(breaks.to_le_bytes());
    }
    (text, masks)
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

pub(super) fn generate(root: &Path, archive: &Path, check: bool) -> Result<()> {
    let file = File::open(archive).with_context(|| format!("Cannot open {}", archive.display()))?;
    let mut zip = ZipArchive::new(file)?;
    let entry = zip.by_name("mhyph.txt")?;
    ensure!(entry.size() == SIZE, "Unexpected mhyph.txt size");
    let mut data = Vec::new();
    entry.take(SIZE + 1).read_to_end(&mut data)?;
    ensure!(
        format!("{:x}", Sha256::digest(&data)) == DIGEST,
        "Unexpected Moby Hyphenator II revision"
    );
    let (words, masks) = indexes(&data);
    let dir = root.join("crates/docs-proof/data");
    super::write(&dir.join("english.z"), &compress(&words)?, check)?;
    super::write(&dir.join("breaks.z"), &compress(&masks)?, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_words_and_common_breaks_stay_aligned() {
        let (words, masks) = indexes(b"Pre\xa5sen\xa5t\r\npre\xa5sent\nI'm\n42\n'\nfoo-bar");
        assert_eq!(words, b"i'm\npresent");
        assert_eq!(masks, [0_u64.to_le_bytes(), 8_u64.to_le_bytes()].concat());
    }
}
