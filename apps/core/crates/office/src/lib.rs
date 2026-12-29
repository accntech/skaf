//! Password-protected Office packages, per [MS-OFFCRYPTO] sections 2.3 and 2.4.
//! The package reader validates its descriptor before requesting any payload.
//! Default saves use Agile. The Standard encoder is for interoperability tests.
#![forbid(unsafe_code)]

mod agile;
mod container;
mod crypto;
mod envelope;
pub mod protection;
pub mod rc4;
mod standard;

use compound::CompoundFile;
use crypto::Hash;
use std::borrow::Cow;
use zeroize::Zeroizing;

pub const MAX_PASSWORD_CHARS: usize = 255;
pub const DEFAULT_SPIN_COUNT: u32 = 100_000;
const MAX_SPIN_COUNT: u32 = 10_000_000;
const MAX_METADATA: usize = 1 << 20;
const PACKAGE: &str = "EncryptedPackage";
const INFO: &str = "EncryptionInfo";

#[derive(Debug, Clone, thiserror::Error, Eq, PartialEq)]
#[non_exhaustive]
pub enum Error {
    #[error("the encrypted file is damaged ({0})")]
    Malformed(String),
    #[error("the encrypted file is too large ({0})")]
    TooLarge(String),
    #[error("a password is required")]
    PasswordRequired,
    #[error("the password is incorrect")]
    WrongPassword,
    #[error("{0}")]
    BadPassword(String),
    #[error("{0} encryption isn't supported")]
    Unsupported(String),
}
fn invalid(reason: &str) -> Error {
    Error::Malformed(reason.to_owned())
}

pub fn check_password(password: &str) -> Result<(), Error> {
    if password.is_empty() {
        return Err(Error::BadPassword("enter a nonempty password".into()));
    }
    if password.chars().nth(MAX_PASSWORD_CHARS).is_some() {
        return Err(Error::BadPassword(format!("passwords can contain at most {MAX_PASSWORD_CHARS} characters")));
    }
    Ok(())
}

enum Method<'a> {
    Modern(agile::Descriptor),
    Classic(standard::Header<'a>),
}

impl<'a> Method<'a> {
    fn parse(info: &'a [u8]) -> Result<Self, Error> {
        if info.len() > MAX_METADATA {
            return Err(Error::TooLarge(INFO.into()));
        }
        let [a, b, c, d, _, _, _, _, ..] = *info else {
            return Err(invalid("incomplete EncryptionInfo"));
        };
        match (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])) {
            (4, 4) => agile::parse(info).map(Self::Modern),
            (2..=4, 2) => standard::Header::read(info).map(Self::Classic),
            (3 | 4, 3) => Err(Error::Unsupported("Extensible".into())),
            (major, minor) => Err(Error::Unsupported(format!("version {major}.{minor}"))),
        }
    }

    fn open<'s>(self, password: Option<&str>, load: impl FnOnce() -> Result<Cow<'s, [u8]>, Error>) -> Result<Vec<u8>, Error> {
        let password = password.ok_or(Error::PasswordRequired)?;
        let (secret, descriptor) = match self {
            Self::Modern(ref desc) => (envelope::unlock(desc, password)?, Some(desc)),
            Self::Classic(header) => (header.unlock(password)?, None),
        };
        let bytes = load()?;
        if let Some(desc) = descriptor {
            envelope::authenticate(desc, &secret, &bytes)?;
        }
        let (prefix, payload) = bytes.split_first_chunk::<8>().ok_or_else(|| invalid("missing package length"))?;
        let size = usize::try_from(u64::from_le_bytes(*prefix)).map_err(|_| Error::TooLarge(PACKAGE.into()))?;
        let padded = size.checked_next_multiple_of(16).filter(|&n| n <= payload.len()).ok_or_else(|| invalid("incomplete encrypted payload"))?;
        // Borrowed stream callers allocate only after password, integrity
        // and length checks. File callers already own the ciphertext.
        let mut output = match bytes {
            Cow::Borrowed(slice) => slice[8..8 + padded].to_vec(),
            Cow::Owned(mut buf) => {
                buf.copy_within(8..8 + padded, 0);
                buf.truncate(padded);
                buf
            }
        };
        match descriptor {
            Some(d) => envelope::segments(&d.data, &secret, &mut output, crypto::Mode::Read)?,
            None => crypto::transform(&secret, None, &mut output, crypto::Mode::Read)?,
        }
        output[size..].fill(0);
        output.truncate(size);
        Ok(output)
    }
}

fn metadata(file: &CompoundFile<'_>) -> Result<Vec<u8>, Error> {
    if !file.has_stream(PACKAGE) {
        return Err(invalid("no encrypted package"));
    }
    if !file.has_stream(INFO) {
        return Err(Error::Unsupported("rights-management".into()));
    }
    Ok(file.read_path_capped(INFO, MAX_METADATA as u64)?)
}

pub fn is_encrypted(bytes: &[u8]) -> bool {
    CompoundFile::open(bytes).is_ok_and(|file| file.has_stream(PACKAGE))
}

pub fn check(bytes: &[u8]) -> Result<(), Error> {
    let file = CompoundFile::open(bytes)?;
    Method::parse(&metadata(&file)?)?;
    Ok(())
}

pub fn decrypt(bytes: &[u8], password: Option<&str>) -> Result<Vec<u8>, Error> {
    let file = CompoundFile::open(bytes)?;
    decrypt_file(&file, password)
}

/// Reuse the guarded compound reader for detection and decryption.
pub fn decrypt_if_encrypted(bytes: &[u8], password: Option<&str>) -> Result<Option<Vec<u8>>, Error> {
    if !compound::sniff(bytes) {
        return Ok(None);
    }
    let file = CompoundFile::open(bytes)?;
    file.has_stream(PACKAGE).then(|| decrypt_file(&file, password)).transpose()
}

fn decrypt_file(file: &CompoundFile<'_>, password: Option<&str>) -> Result<Vec<u8>, Error> {
    let info = metadata(file)?;
    Method::parse(&info)?.open(password, || Ok(Cow::Owned(file.read_path(PACKAGE)?)))
}

pub fn decrypt_streams(info: &[u8], package: &[u8], password: Option<&str>) -> Result<Vec<u8>, Error> {
    Method::parse(info)?.open(password, || Ok(Cow::Borrowed(package)))
}

pub fn encrypt(package: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    encrypt_with_spin_count(package, password, DEFAULT_SPIN_COUNT)
}

fn pack(data: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let length = data
        .len()
        .checked_next_multiple_of(16)
        .and_then(|v| v.checked_add(8))
        .filter(|n| *n <= 1 << 30)
        .ok_or_else(|| Error::TooLarge(PACKAGE.into()))?;
    let mut buf = Zeroizing::new(Vec::with_capacity(length));
    buf.extend_from_slice(&(data.len() as u64).to_le_bytes());
    buf.extend_from_slice(data);
    buf.resize(length, 0);
    Ok(buf)
}

pub fn encrypt_with_spin_count(package: &[u8], password: &str, spin_count: u32) -> Result<Vec<u8>, Error> {
    check_password(password)?;
    if spin_count > MAX_SPIN_COUNT {
        return Err(invalid("spin count exceeds limit"));
    }
    let mut body = pack(package)?;
    let descriptor = envelope::seal(&mut body, password, spin_count)?;
    container::save(&agile::encode(&descriptor)?, &body, true)
}

#[doc(hidden)]
pub fn encrypt_standard(package: &[u8], password: &str, key_bits: u32) -> Result<Vec<u8>, Error> {
    check_password(password)?;
    let mut body = pack(package)?;
    let info = standard::seal(&mut body[8..], password, key_bits)?;
    container::save(&info, &body, false)
}

#[cfg(test)]
mod tests;
