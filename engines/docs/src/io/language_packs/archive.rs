//! Decode one Zstandard frame and copy only known pack resources. No path in
//! the archive is passed to an automatic extraction function.
use super::{Cancel, Pack, Result, error, files};
use ruzstd::decoding::StreamingDecoder;
use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, Read, Write},
    path::Path,
};

const FILE_LIMIT: u64 = 64 << 20;
const TOTAL: u64 = 256 << 20;
const TAR_LIMIT: u64 = TOTAL + (1 << 20);
const FILES: usize = 256;

pub(super) fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    matches!(stem.as_str(), "AUX" | "NUL" | "CON" | "PRN")
        || ["COM", "LPT"]
            .iter()
            .any(|prefix| stem.strip_prefix(prefix).is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit()))
}

pub(super) fn permitted(key: &str, dir: bool) -> bool {
    if dir {
        return matches!(key, "LICENCES" | "LICENCES/");
    }
    if matches!(key, "pack.toml" | "spelling.aff" | "spelling.dic" | "hyphenation.pat") {
        return true;
    }
    key.strip_prefix("LICENCES/").is_some_and(|name| {
        !name.is_empty()
            && !name.starts_with('.')
            && !name.ends_with('.')
            && !reserved(name)
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-+.".contains(&b))
    })
}

fn extract(mut input: impl Read, file: &Path, size: u64, cancel: &Cancel) -> Result<()> {
    let mut handle = File::create_new(file).map_err(error)?;
    let mut buffer = [0; 16384];
    let mut count = 0;
    loop {
        cancel.check()?;
        let n = input.read(&mut buffer).map_err(error)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > size {
            return Err("Invalid archive member size".into());
        }
        handle.write_all(&buffer[..n]).map_err(error)?;
    }
    if count != size {
        return Err("Incomplete language resource".into());
    }
    handle.sync_all().map_err(error)
}

pub(super) fn unpack(file: File, destination: &Path, pack: &Pack, cancel: &Cancel) -> Result<()> {
    let stream = StreamingDecoder::new_with_max_window_size(BufReader::new(file), 128 << 20).map_err(error)?;
    let mut archive = tar::Archive::new(stream.take(TAR_LIMIT + 1));
    let mut remaining = TOTAL;
    let mut members = HashSet::new();
    for entry in archive.entries().map_err(error)?.raw(true) {
        cancel.check()?;
        let entry = entry.map_err(error)?;
        let kind = entry.header().entry_type();
        let dir = kind.is_dir();
        let raw = entry.header().path_bytes();
        let key = std::str::from_utf8(&raw).map_err(error)?;
        if !(dir || kind.is_file()) || !permitted(key, dir) || entry.link_name_bytes().is_some() {
            return Err("Unexpected file or link in language archive".into());
        }
        if members.len() >= FILES || !members.insert(key.trim_end_matches('/').to_ascii_lowercase()) {
            return Err("Too many or duplicate pack files".into());
        }
        let size = entry.size();
        let max = match key {
            "pack.toml" => 1 << 20,
            _ if dir => 0,
            _ => FILE_LIMIT,
        };
        if size > remaining || size > max {
            return Err("Unpacked language pack exceeds the size limit".into());
        }
        remaining -= size;
        let path = destination.join(key);
        if dir {
            files::folder(&path)?;
        } else {
            if key.starts_with("LICENCES/") {
                files::folder(&destination.join("LICENCES"))?;
            }
            extract(entry, &path, size, cancel)?;
        }
    }
    // tar stops at its end marker. Consume and validate padding and verify that
    // the decoder reached the end of the only permitted frame.
    let mut stream = archive.into_inner();
    let mut block = [0; 8192];
    loop {
        cancel.check()?;
        let n = stream.read(&mut block).map_err(error)?;
        if n == 0 {
            break;
        }
        if block[..n].iter().any(|&b| b != 0) {
            return Err("Unexpected data after pack archive".into());
        }
    }
    if stream.limit() == 0 || stream.into_inner().into_inner().read(&mut block[..1]).map_err(error)? != 0 {
        return Err("Extra or oversized compressed data".into());
    }
    let manifest = skaf_docs_proof::packs::validate_directory(destination, &pack.locale)?;
    if manifest.licence != pack.licence {
        return Err("Language pack licence differs from the index".into());
    }
    let aff = members.contains("spelling.aff");
    let dic = members.contains("spelling.dic");
    if aff != dic || (pack.spelling && !dic) || (pack.hyphenation && !members.contains("hyphenation.pat")) {
        return Err("Incomplete archive for the selected language".into());
    }
    Ok(())
}
