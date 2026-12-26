//! Fingerprint format persisted in recovery records. These values detect
//! changes and are never used to grant file access.
use super::*;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub(super) struct FileFingerprint {
    pub(super) modified: Option<SystemTime>,
    pub(super) len: u64,
    pub(super) h1: u64,
    pub(super) h2: u64,
}
impl FileFingerprint {
    pub(super) fn encode(self) -> String {
        let Self { len, h1, h2, modified } = self;
        let mut encoded = format!("{len}:{h1:016x}:{h2:016x}:");
        if let Some(time) = modified.and_then(|stamp| stamp.duration_since(UNIX_EPOCH).ok()) {
            use std::fmt::Write;
            let _ = write!(encoded, "{}:{}", time.as_secs(), time.subsec_nanos());
        } else {
            encoded.push_str("none");
        }
        encoded
    }
    pub(super) fn decode(value: &str) -> Option<Self> {
        let mut fields = value.trim().splitn(4, ':');
        let mut next = || fields.next();
        let len = next()?.parse().ok()?;
        let mut digest = || u64::from_str_radix(next()?, 16).ok();
        let (h1, h2) = (digest()?, digest()?);
        let stamp = next()?;
        let modified = if stamp == "none" {
            None
        } else {
            let (seconds, nanos) = stamp.split_once(':')?;
            let ns = nanos.parse::<u32>().ok().filter(|n| *n < 1_000_000_000)?;
            Some(UNIX_EPOCH.checked_add(Duration::new(seconds.parse().ok()?, ns))?)
        };
        Some(Self { modified, len, h1, h2 })
    }
    fn feed(&mut self, data: &[u8]) {
        const STEP: u64 = 0x9e37_79b9_7f4a_7c15;
        for octet in data.iter().copied().map(u64::from) {
            let mixed = self.h2.wrapping_add(octet).wrapping_mul(STEP);
            self.h1 = (octet ^ self.h1).wrapping_mul(0x0100_0000_01b3);
            self.h2 = mixed ^ (mixed >> 30);
        }
    }
}

pub(super) fn read_full_or_eof(stream: &mut File, mut room: &mut [u8]) -> io::Result<usize> {
    let capacity = room.len();
    while !room.is_empty() {
        match stream.read(room) {
            Ok(0) => break,
            Ok(used) => room = &mut room[used..],
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(capacity - room.len())
}

pub(super) fn fingerprint_open_file(file: &mut File) -> io::Result<FileFingerprint> {
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut stamp = FileFingerprint { h1: 0xcbf2_9ce4_8422_2325, h2: 0x9e37_79b9_7f4a_7c15, modified: before.modified().ok(), len: before.len() };
    file.rewind()?;
    // Never chase an appending writer past the original snapshot.
    let mut left = stamp.len;
    let mut buffer = [0u8; 32 * 1024];
    while left > 0 {
        let size = left.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..size])?;
        stamp.feed(&buffer[..size]);
        left -= size as u64;
    }
    let after = file.metadata()?;
    if after.len() != stamp.len || after.modified().ok() != stamp.modified {
        return Err(Error::other("File changed while computing its recovery fingerprint"));
    }
    Ok(stamp)
}

#[cfg(test)]
pub(super) fn fingerprint_file(path: &Path) -> io::Result<FileFingerprint> {
    fingerprint_open_file(&mut open_backup(path)?)
}
#[cfg(test)]
pub(crate) fn backup_file_fingerprint(path: &Path) -> io::Result<String> {
    Ok(fingerprint_file(path)?.encode())
}
pub(crate) fn backup_open_file_fingerprint(file: &mut File) -> io::Result<String> {
    Ok(fingerprint_open_file(file)?.encode())
}
