//! Nesting and byte limits for native documents and recovery records.
//! The streaming reader validates each buffer before the parser receives it.
use super::Document;
use serde::Deserialize;

pub(crate) const NATIVE_MAX_DEPTH: usize = 192;

#[derive(Default)]
enum Token {
    #[default]
    Outside,
    Quoted,
    Escape,
}

#[derive(Default)]
struct Nesting {
    token: Token,
    current: usize,
    peak: usize,
}

impl Nesting {
    fn accept(&mut self, input: &[u8], limit: usize) -> Result<(), String> {
        use Token::*;
        for &byte in input {
            match (&self.token, byte) {
                (Outside, b'[' | b'{') => {
                    if self.current == limit {
                        return Err(format!("nested more than {limit} levels deep"));
                    }
                    self.current += 1;
                    self.peak = self.current.max(self.peak);
                }
                (Outside, b']' | b'}') => self.current = self.current.saturating_sub(1),
                (Quoted, b'\\') => self.token = Escape,
                (Quoted, b'"') => self.token = Outside,
                (Outside, b'"') | (Escape, _) => self.token = Quoted,
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn json_depth(bytes: &[u8]) -> usize {
    let mut depth = Nesting::default();
    let _ = depth.accept(bytes, usize::MAX);
    depth.peak
}

pub(super) fn read_native(bytes: &[u8]) -> Result<Document, String> {
    Nesting::default().accept(bytes, NATIVE_MAX_DEPTH)?;
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    // Our explicit bound admits nested tables beyond serde_json's default.
    parser.disable_recursion_limit();
    let doc = Document::deserialize(&mut parser).map_err(|e| e.to_string())?;
    parser.end().map_err(|e| e.to_string())?;
    Ok(doc)
}

#[cfg(not(target_arch = "wasm32"))]
struct Checked<R> {
    input: R,
    depth: Nesting,
    max_depth: usize,
    max_bytes: u64,
    remaining: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl<R: std::io::Read> std::io::Read for Checked<R> {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};
        // Probe one byte past the limit to distinguish exact-length input from truncation.
        let cap = self.remaining.saturating_add(1).min(dst.len() as u64) as usize;
        let n = self.input.read(&mut dst[..cap])?;
        self.remaining = self
            .remaining
            .checked_sub(n as u64)
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, format!("file exceeds {} bytes", self.max_bytes)))?;
        self.depth.accept(&dst[..n], self.max_depth).map_err(|reason| Error::new(ErrorKind::InvalidData, reason))?;
        Ok(n)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_json_file_bounded<T: serde::de::DeserializeOwned>(
    input: impl std::io::Read,
    max_bytes: u64,
    max_depth: usize,
) -> Result<T, String> {
    let source = Checked { input, depth: Nesting::default(), max_depth, max_bytes, remaining: max_bytes };
    let mut parser = serde_json::Deserializer::from_reader(std::io::BufReader::new(source));
    parser.disable_recursion_limit();
    let parsed = T::deserialize(&mut parser).map_err(|e| e.to_string())?;
    parser.end().map_err(|e| e.to_string())?;
    Ok(parsed)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::io::Read;

    #[test]
    fn recovery_limits_apply_even_across_split_escape_sequences() {
        let data = br#"["\"[[[\\",{}]"#;
        for split in 0..=data.len() {
            let (left, right) = data.split_at(split);
            let value = read_json_file_bounded::<Value>(left.chain(right), data.len() as u64, 2).unwrap();
            assert_eq!(value, serde_json::from_slice::<Value>(data).unwrap());
            assert!(read_json_file_bounded::<Value>(left.chain(right), u64::MAX, 1).unwrap_err().contains("nested more than"));
        }
    }

    #[test]
    fn trailing_bytes_count_toward_the_recovery_limit() {
        assert!(read_json_file_bounded::<Value>(&b"{} "[..], 2, 1).unwrap_err().contains("exceeds 2 bytes"));
        assert!(read_json_file_bounded::<Value>(&b"{}{}"[..], 4, 1).is_err());
        assert!(read_json_file_bounded::<Value>(&b"{}"[..], 2, 1).is_ok());
    }
}
