//! Preserve Mark-of-the-Web when extracting a file from a PDF.

use std::io;
use std::path::Path;

pub const INTERNET_ZONE: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

pub fn mark_from(target: &Path, source: Option<&Path>) -> io::Result<()> {
    if let Some(zone) = zone_from(source) {
        mark_with(target, &zone)?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn zone_from(source: Option<&Path>) -> Option<Vec<u8>> {
    Some(match source.and_then(read_zone) {
        Some(zone) => zone,
        None => INTERNET_ZONE.as_bytes().to_owned(),
    })
}

#[cfg(not(windows))]
pub fn zone_from(_: Option<&Path>) -> Option<Vec<u8>> {
    None
}

#[cfg(windows)]
pub fn mark_with(target: &Path, zone: &[u8]) -> io::Result<()> {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;

    // Hold the original file without FILE_SHARE_DELETE until the alternate
    // stream closes. The stream open must not create a missing base file.
    const SHARE_READ: u32 = 1;
    const SHARE_WRITE: u32 = 2;
    let base = OpenOptions::new().share_mode(SHARE_READ | SHARE_WRITE).read(true).open(target)?;
    if !base.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "expected a regular file for Zone.Identifier"));
    }
    {
        let mut stream = OpenOptions::new().write(true).create(true).truncate(true).open(zone_stream(target))?;
        stream.write_all(zone)?;
    }
    drop(base);
    Ok(())
}

#[cfg(not(windows))]
pub fn mark_with(_: &Path, _: &[u8]) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
pub fn read_zone(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;

    const MAXIMUM: usize = 64 * 1024;
    let source = std::fs::File::open(zone_stream(path)).ok()?;
    if source.metadata().ok()?.len() > MAXIMUM as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    source.take((MAXIMUM + 1) as u64).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAXIMUM && contains_zone_id(&bytes)).then_some(bytes)
}

#[cfg(any(windows, test))]
fn contains_zone_id(bytes: &[u8]) -> bool {
    let mut active = false;
    for raw in bytes.split(|&byte| byte == b'\n') {
        let entry = raw.trim_ascii();
        match entry.first() {
            Some(b'[') => active = entry.eq_ignore_ascii_case(b"[ZoneTransfer]"),
            Some(b'z' | b'Z') if active => {
                let mut fields = entry.splitn(2, |&c| c == b'=');
                let pair = fields.next().zip(fields.next());
                if let Some((name, id)) = pair
                    && name.trim_ascii_end().eq_ignore_ascii_case(b"ZoneId")
                {
                    let digits = id.trim_ascii();
                    if !digits.is_empty() && digits.len() <= 10 && digits.iter().all(u8::is_ascii_digit) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(windows)]
fn zone_stream(path: &Path) -> std::path::PathBuf {
    let suffix = std::ffi::OsStr::new(":Zone.Identifier");
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

#[test]
fn zone_entry_requires_its_own_section_and_value() {
    assert!(contains_zone_id(b"[zonetransfer]\r\n  zoneid = 3\r\n"));
    assert!(!contains_zone_id(b"[ZoneTransfer]\r\nHostURL=https://example.test/?ZoneId=3\r\n"));
    assert!(!contains_zone_id(b"[Another]\r\nZoneId=3\r\n[ZoneTransfer]\r\nZoneId = \r\n"));
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;

    /// A fresh folder in the temp directory, removed on drop.
    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!("baya-pdf-zone-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Dir(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_from_a_document_without_a_zone_gets_the_internet_zone() {
        let dir = Dir::new("none");
        let target = dir.0.join("invoice.exe");
        std::fs::write(&target, b"MZ").unwrap();
        mark_from(&target, None).unwrap();
        assert_eq!(read_zone(&target).unwrap(), INTERNET_ZONE.as_bytes());
        let source = dir.0.join("local.pdf");
        std::fs::write(&source, b"%PDF").unwrap();
        mark_from(&target, Some(&source)).unwrap();
        assert_eq!(read_zone(&target).unwrap(), INTERNET_ZONE.as_bytes());
        assert_eq!(std::fs::read(&target).unwrap(), b"MZ", "the file's own bytes are untouched");
    }

    #[test]
    fn a_missing_target_is_not_created() {
        let dir = Dir::new("missing");
        let target = dir.0.join("never saved.bin");
        assert_eq!(mark_from(&target, None).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert!(!target.exists(), "marking a file that was never written must not create it");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
        let folder = dir.0.join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(mark_from(&folder, None).is_err(), "a folder is not given a zone");
        assert!(read_zone(&folder).is_none());
    }

    #[test]
    fn a_file_from_a_document_gets_that_documents_zone() {
        let dir = Dir::new("copy");
        let source = dir.0.join("from mail.pdf");
        std::fs::write(&source, b"%PDF").unwrap();
        let zone = "[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=https://mail.example/\r\nHostUrl=https://mail.example/a.pdf\r\n";
        std::fs::write(zone_stream(&source), zone).unwrap();
        let target = dir.0.join("macro.docm");
        std::fs::write(&target, b"PK").unwrap();
        mark_from(&target, Some(&source)).unwrap();
        assert_eq!(read_zone(&target).unwrap(), zone.as_bytes());
    }

    #[test]
    fn a_stream_that_isnt_a_zone_is_not_copied() {
        let dir = Dir::new("junk");
        let source = dir.0.join("odd.pdf");
        std::fs::write(&source, b"%PDF").unwrap();
        std::fs::write(zone_stream(&source), b"not a zone").unwrap();
        let target = dir.0.join("notes.txt");
        std::fs::write(&target, b"hello").unwrap();
        mark_from(&target, Some(&source)).unwrap();
        assert_eq!(read_zone(&target).unwrap(), INTERNET_ZONE.as_bytes());
        for odd in [
            "[ZoneTransfer]\r\nHostUrl=https://example.test/?ZoneId=3\r\n",
            "[Other]\r\nZoneId=3\r\n[ZoneTransfer]\r\nReferrerUrl=x\r\n",
            "[ZoneTransfer]\r\nZoneId=\r\n",
            "[ZoneTransfer]\r\nZoneId=three\r\n",
        ] {
            std::fs::write(zone_stream(&source), odd).unwrap();
            mark_from(&target, Some(&source)).unwrap();
            assert_eq!(read_zone(&target).unwrap(), INTERNET_ZONE.as_bytes(), "{odd:?}");
        }
        let huge = [INTERNET_ZONE.as_bytes(), &vec![b'x'; 70 * 1024]].concat();
        std::fs::write(zone_stream(&source), huge).unwrap();
        mark_from(&target, Some(&source)).unwrap();
        assert_eq!(read_zone(&target).unwrap(), INTERNET_ZONE.as_bytes());
    }
}
