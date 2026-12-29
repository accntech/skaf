//! File admission shared by the editor and the CLI. Inspect the open handle again
//! after opening and bound the actual reads, even if the path or size changes.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;

use crate::{EditError, Session};

/// Maximum encoded size of an individual PDF, conversion source, image or attachment.
pub const MAX_INPUT_BYTES: u64 = 512 * 1024 * 1024;

fn regular_file(path: &Path) -> io::Result<(File, u64)> {
    // Refuse special files before opening. The Unix open stays nonblocking
    // even if the path changes between this check and the open itself.
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file"));
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        File::from(open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).map_err(io::Error::from)?)
    };
    #[cfg(not(unix))]
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file"));
    }
    Ok((file, metadata.len()))
}

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    read_limited(path, MAX_INPUT_BYTES)
}

/// Specialized formats can impose a smaller limit, never a larger one.
pub fn read_limited(path: impl AsRef<Path>, max_bytes: u64) -> io::Result<Vec<u8>> {
    let (file, size) = regular_file(path.as_ref())?;
    if size > max_bytes && max_bytes < MAX_INPUT_BYTES {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("input exceeds {max_bytes} bytes")));
    }
    read_sized(file, size)
}

fn read_sized(mut reader: impl Read, size: u64) -> io::Result<Vec<u8>> {
    if size > MAX_INPUT_BYTES {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "input exceeds 512 MiB"));
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size as usize).map_err(io::Error::other)?;
    reader.by_ref().take(size).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != size || reader.read(&mut [0])? != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the file changed size while it was being read"));
    }
    Ok(bytes)
}

/// Compare the current file to the last save without allocating another PDF.
pub fn matches_file(path: &Path, expected: &[u8]) -> io::Result<bool> {
    let (mut file, size) = regular_file(path)?;
    if size != expected.len() as u64 {
        return Ok(false);
    }
    let mut buffer = [0; 64 * 1024];
    for chunk in expected.chunks(buffer.len()) {
        let part = &mut buffer[..chunk.len()];
        file.read_exact(part)?;
        if part != chunk {
            return Ok(false);
        }
    }
    Ok(file.read(&mut [0])? == 0)
}

impl Session {
    /// Read, authorize and import one source at a time. Only its imported objects
    /// need to survive while reading the next file.
    pub fn combine_files<P: AsRef<Path>>(&self, sources: impl IntoIterator<Item = (String, P)>) -> Result<Arc<Vec<u8>>, EditError> {
        let files = sources.into_iter().map(|(title, path)| {
            let data = read(&path).map_err(|e| EditError::Source(format!("{}: {e}", path.as_ref().display())))?;
            Ok::<_, EditError>((title, Arc::new(data), None))
        });
        self.combine_each(files)?.ok_or_else(|| EditError::Invalid("select files to combine".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_growth_and_truncation_and_limit_the_actual_read() {
        let mut infinite = io::repeat(1).take(100);
        assert!(read_sized(&mut infinite, 16).is_err());
        assert_eq!(infinite.limit(), 83);
        assert!(read_sized(&b"abc"[..], 4).is_err());
        assert_eq!(read_sized(&b"abc"[..], 3).unwrap(), b"abc");
    }

    #[test]
    fn reject_sparse_oversize_files_before_allocating() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_INPUT_BYTES + 1).unwrap();
        assert_eq!(read(file.path()).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
    }

    #[test]
    fn smaller_input_limits_reject_large_files_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test");
        fs::write(&file, b"abc").unwrap();
        assert_eq!(read_limited(&file, 3).unwrap(), b"abc");
        assert_eq!(read_limited(&file, 2).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        assert_eq!(read(dir.path()).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn compare_length_and_each_chunk_including_the_final_byte() {
        let mut bytes = vec![42; 128 * 1024 + 1];
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), &bytes).unwrap();
        assert!(matches_file(file.path(), &bytes).unwrap());
        *bytes.last_mut().unwrap() = 0;
        assert!(!matches_file(file.path(), &bytes).unwrap());
        assert!(!matches_file(file.path(), &bytes[1..]).unwrap());
    }
}
