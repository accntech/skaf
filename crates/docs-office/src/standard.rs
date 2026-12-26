//! Standard (Office 2007) interoperability under MS-OFFCRYPTO 2.3.4.5–9.
//! This format predates Agile integrity protection. Use Agile for new saves.
use crate::{
    Error,
    crypto::{Hash, Mode, Secret, random, transform},
    invalid,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub struct Header<'a> {
    width: usize,
    salt: &'a [u8],
    verifier: &'a [u8],
    proof: &'a [u8],
}

fn word(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let raw = bytes.get(at..).and_then(|s| s.first_chunk::<4>()).ok_or_else(|| invalid("short Standard header"))?;
    Ok(u32::from_le_bytes(*raw))
}

fn algorithm(bits: u32) -> Result<u32, Error> {
    match bits {
        128 => Ok(0x660e),
        192 => Ok(0x660f),
        256 => Ok(0x6610),
        _ => Err(invalid("unsupported Standard key width")),
    }
}

impl<'a> Header<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self, Error> {
        let flags = word(bytes, 4)?;
        if flags & 0x10 != 0 {
            return Err(Error::Unsupported("external".into()));
        }
        if flags & 0x20 == 0 {
            return Err(Error::Unsupported("RC4".into()));
        }
        if flags & 4 == 0 {
            return Err(invalid("missing CryptoAPI flag"));
        }
        let len = word(bytes, 8)? as usize;
        let (header, tail) =
            bytes[12..].split_at_checked(len).filter(|(h, t)| h.len() >= 32 && t.len() >= 72).ok_or_else(|| invalid("truncated Standard fields"))?;
        let bits = word(header, 16)?;
        let id = word(header, 8)?;
        if id == 0x6801 {
            return Err(Error::Unsupported("RC4".into()));
        }
        if id != algorithm(bits)? || !matches!(word(header, 12)?, 0 | 0x8004) {
            return Err(invalid("inconsistent Standard encryption parameters"));
        }
        if word(tail, 0)? != 16 || word(tail, 36)? != 20 {
            return Err(invalid("Standard verifier size"));
        }
        Ok(Self { width: bits as usize / 8, salt: &tail[4..20], verifier: &tail[20..36], proof: &tail[40..72] })
    }

    pub fn unlock(self, password: &str) -> Result<Secret, Error> {
        let key = derive(password, self.salt, self.width);
        let mut pair = Zeroizing::new([0u8; 48]);
        pair[..16].copy_from_slice(self.verifier);
        pair[16..].copy_from_slice(self.proof);
        transform(&key, None, &mut pair[..], Mode::Read)?;
        let actual = Hash::Sha1.bytes(&pair[..16], &[]);
        if !bool::from(actual.ct_eq(&pair[16..36])) {
            return Err(Error::WrongPassword);
        }
        Ok(key)
    }
}

fn derive(password: &str, salt: &[u8], width: usize) -> Secret {
    let hash = Hash::Sha1;
    let seed = hash.password(salt, password, 50_000);
    let h = hash.bytes(&seed, &[0; 4]);
    let mut key = Zeroizing::new(Vec::with_capacity(width));
    for pad in [0x36, 0x5c] {
        let mut block = Zeroizing::new([pad; 64]);
        for (dst, byte) in block.iter_mut().zip(h.iter()) {
            *dst ^= byte;
        }
        let part = hash.bytes(&block[..], &[]);
        let count = part.len().min(width - key.len());
        key.extend_from_slice(&part[..count]);
        if key.len() == width {
            break;
        }
    }
    key
}

pub fn seal(body: &mut [u8], password: &str, bits: u32) -> Result<Vec<u8>, Error> {
    let cipher = algorithm(bits)?;
    let salt = random(16)?;
    let challenge = random(16)?;
    let key = derive(password, &salt, (bits / 8) as usize);
    let mut info = Vec::with_capacity(118);
    for field in [0x0002_0003, 0x24, 34, 0x24, 0, cipher, 0x8004, bits, 24, 0, 0] {
        info.extend_from_slice(&field.to_le_bytes());
    }
    info.extend_from_slice(&0u16.to_le_bytes());
    info.extend_from_slice(&16u32.to_le_bytes());
    info.extend_from_slice(&salt);
    let mut verifier = Zeroizing::new([0u8; 48]);
    verifier[..16].copy_from_slice(&challenge);
    verifier[16..36].copy_from_slice(&Hash::Sha1.bytes(&challenge, &[]));
    transform(&key, None, &mut verifier[..], Mode::Write)?;
    info.extend_from_slice(&verifier[..16]);
    info.extend_from_slice(&20u32.to_le_bytes());
    info.extend_from_slice(&verifier[16..]);
    transform(&key, None, body, Mode::Write)?;
    Ok(info)
}
