//! Password-protected Office binary streams, as specified in [MS-OFFCRYPTO] sections 2.3.5 and 2.3.6.
//!
//! [MS-OFFCRYPTO]: https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-offcrypto/

use md5::Md5;
use rc4::{KeyInit, StreamCipher};
use sha1::{Digest, Sha1};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::Error;

/// Byte interval at which a Word document starts a new cipher.
pub const BLOCK: usize = 512;

const PASSWORD_UNITS: usize = 255;
const FLAG_CRYPTO_API: u32 = 0x04;
const FLAG_EXTERNAL: u32 = 0x10;
const FLAG_AES: u32 = 0x20;
const ALG_RC4: u32 = 0x6801;
const ALG_SHA1: u32 = 0x8004;
const SALT_BYTES: u32 = 16;
const SHA1_BYTES: u32 = 20;
const CRYPTO_HEADER_MIN: usize = 32;

pub fn md5(data: &[u8]) -> [u8; 16] {
    Md5::digest(data).into()
}

/// RC4 adapter for legacy document interoperability. Its underlying state zeroizes on drop.
pub struct Rc4(rc4::Rc4);

impl Rc4 {
    pub fn new(key: &[u8]) -> Result<Self, Error> {
        // For compatibility, an empty key behaves like one zero byte, and excess bytes are ignored.
        let bounded = if key.is_empty() { &[0] } else { &key[..key.len().min(256)] };
        rc4::Rc4::new_from_slice(bounded).map(Self).map_err(|_| Error::Unsupported("legacy Word RC4 key length".into()))
    }

    pub fn apply(&mut self, data: &mut [u8]) {
        self.0.apply_keystream(data);
    }

    fn skip_prefix(&mut self, count: usize) {
        let mut scratch = Zeroizing::new([0; BLOCK]);
        self.0.write_keystream(&mut scratch[..count]);
    }
}

#[derive(Clone, Copy)]
enum Profile {
    Binary,
    CryptoApi { key_bytes: usize },
}

struct Header<'a> {
    profile: Profile,
    salt: &'a [u8],
    verifier: &'a [u8],
    hash: &'a [u8],
    consumed: usize,
}

impl<'a> Header<'a> {
    fn read(info: &'a [u8]) -> Result<Self, Error> {
        let [major_lo, major_hi, minor_lo, minor_hi] = fixed(info, 0)?;
        let major = u16::from_le_bytes([major_lo, major_hi]);
        let minor = u16::from_le_bytes([minor_lo, minor_hi]);
        match (major, minor) {
            (1, 1) => Ok(Self {
                profile: Profile::Binary,
                salt: bytes_at(info, 4, 16)?,
                verifier: bytes_at(info, 20, 16)?,
                hash: bytes_at(info, 36, 16)?,
                consumed: 52,
            }),
            (2..=4, 2) => Self::crypto_api(info),
            _ => Err(Error::Unsupported(format!("version {major}.{minor}"))),
        }
    }

    fn crypto_api(info: &'a [u8]) -> Result<Self, Error> {
        let flags = number(info, 4)?;
        if flags & FLAG_EXTERNAL != 0 {
            return Err(Error::Unsupported("external".into()));
        }
        if flags & FLAG_AES != 0 {
            return Err(Error::Unsupported("AES".into()));
        }
        if flags & FLAG_CRYPTO_API == 0 {
            return Err(Error::Unsupported("version x.2 without CryptoAPI".into()));
        }

        let size = usize::try_from(number(info, 8)?).map_err(|_| bad_size())?;
        if !(CRYPTO_HEADER_MIN..=info.len()).contains(&size) {
            return Err(bad_size());
        }
        let algorithm = number(info, 20)?;
        if algorithm != 0 && algorithm != ALG_RC4 {
            return Err(Error::Unsupported(format!("cipher 0x{algorithm:X}")));
        }
        let hash_id = number(info, 24)?;
        if hash_id != 0 && hash_id != ALG_SHA1 {
            return Err(Error::Unsupported(format!("hash 0x{hash_id:X}")));
        }
        let size_bits = match number(info, 28)? {
            0 => 40,
            count => count,
        };
        if !(40..=128).contains(&size_bits) || !size_bits.is_multiple_of(8) {
            return Err(Error::Unsupported(format!("{size_bits}-bit RC4")));
        }

        let verifier_at = 12usize.checked_add(size).ok_or_else(bad_size)?;
        let fields = info.get(verifier_at..).unwrap_or_default();
        if number(fields, 0).ok() != Some(SALT_BYTES) {
            return Err(Error::Malformed("the encryption salt has a bad size".into()));
        }
        let salt = bytes_at(fields, 4, 16)?;
        let verifier = bytes_at(fields, 20, 16)?;
        if number(fields, 36).ok() != Some(SHA1_BYTES) {
            return Err(Error::Unsupported("verifier hash other than SHA-1".into()));
        }
        let hash = bytes_at(fields, 40, 20)?;
        Ok(Self { profile: Profile::CryptoApi { key_bytes: (size_bits / 8) as usize }, salt, verifier, hash, consumed: verifier_at + 60 })
    }
}

const INCOMPLETE_HEADER: &str = "the encryption header is truncated";

fn fixed<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N], Error> {
    data.get(offset..).and_then(<[u8]>::first_chunk).copied().ok_or_else(|| Error::Malformed(INCOMPLETE_HEADER.into()))
}

fn bad_size() -> Error {
    Error::Malformed("the encryption header has a bad size".into())
}

fn bytes_at(data: &[u8], begin: usize, size: usize) -> Result<&[u8], Error> {
    data.get(begin..).and_then(|tail| tail.get(..size)).ok_or_else(|| Error::Malformed(INCOMPLETE_HEADER.into()))
}

fn number(data: &[u8], offset: usize) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(fixed(data, offset)?))
}

fn password_hash(parts: &[&[u8]]) -> Zeroizing<[u8; 20]> {
    let mut hasher = Sha1::new();
    for part in parts {
        hasher.update(part);
    }
    Zeroizing::new(hasher.finalize().into())
}

enum Material {
    Binary(Zeroizing<[u8; 5]>),
    CryptoApi { seed: Zeroizing<[u8; 20]>, key_bytes: usize },
}

impl Material {
    fn derive(profile: Profile, salt: &[u8], password: &str) -> Self {
        let mut wide = Zeroizing::new([0; PASSWORD_UNITS * 2]);
        let units = password.encode_utf16().zip(wide.as_mut_slice().as_chunks_mut::<2>().0).fold(0, |len, (unit, output)| {
            *output = unit.to_le_bytes();
            len + 2
        });
        let encoded = &wide[..units];
        match profile {
            Profile::Binary => {
                let prefix = Zeroizing::new(md5(encoded));
                let mut hasher = Md5::new();
                for _ in 0..16 {
                    hasher.update(&prefix[..5]);
                    hasher.update(salt);
                }
                let intermediate = Zeroizing::new(<[u8; 16]>::from(hasher.finalize()));
                let mut seed = Zeroizing::new([0; 5]);
                seed.copy_from_slice(&intermediate[..5]);
                Self::Binary(seed)
            }
            Profile::CryptoApi { key_bytes } => Self::CryptoApi { seed: password_hash(&[salt, encoded]), key_bytes },
        }
    }
}

/// A binary Office stream key for a verified password.
pub struct Key(Material);

impl Key {
    pub fn open(info: &[u8], password: &str) -> Result<(Self, usize), Error> {
        let header = Header::read(info)?;
        let key = Self(Material::derive(header.profile, header.salt, password));
        let mut stream = key.cipher(0)?;
        let mut verifier = Zeroizing::new([0; 16]);
        verifier.copy_from_slice(header.verifier);
        stream.apply(verifier.as_mut());

        let mut stored = Zeroizing::new([0; 20]);
        let expected = &mut stored[..header.hash.len()];
        expected.copy_from_slice(header.hash);
        stream.apply(expected);
        let valid = match header.profile {
            Profile::Binary => Zeroizing::new(md5(verifier.as_ref())).as_slice().ct_eq(expected),
            Profile::CryptoApi { .. } => password_hash(&[verifier.as_ref()]).as_slice().ct_eq(expected),
        };
        if bool::from(valid) { Ok((key, header.consumed)) } else { Err(Error::WrongPassword) }
    }

    pub fn is_crypto_api(&self) -> bool {
        matches!(&self.0, Material::CryptoApi { .. })
    }

    fn block_material(&self, block: u32) -> (Zeroizing<[u8; 16]>, usize) {
        let block = block.to_le_bytes();
        match &self.0 {
            Material::Binary(seed) => {
                let digest: [u8; 16] = Md5::new().chain_update(seed.as_ref()).chain_update(block).finalize().into();
                (Zeroizing::new(digest), 16)
            }
            Material::CryptoApi { seed, key_bytes } => {
                let hash = password_hash(&[seed.as_ref(), &block]);
                let mut key = Zeroizing::new([0; 16]);
                key[..*key_bytes].copy_from_slice(&hash[..*key_bytes]);
                (key, if *key_bytes == 5 { 16 } else { *key_bytes })
            }
        }
    }

    pub fn block_key(&self, block: u32) -> Zeroizing<Vec<u8>> {
        let (key, count) = self.block_material(block);
        Zeroizing::new(key[..count].to_vec())
    }

    pub fn cipher(&self, block: u32) -> Result<Rc4, Error> {
        let (key, count) = self.block_material(block);
        Rc4::new(&key[..count])
    }

    /// Transform a Word stream, keeping the unencrypted prefix in place.
    pub fn decrypt_blocks(&self, data: &mut [u8], skip: usize) -> Result<(), Error> {
        if skip >= data.len() {
            return Ok(());
        }
        let first_block = skip / BLOCK;
        let prefix = skip % BLOCK;
        for (index, segment) in data.chunks_mut(BLOCK).enumerate().skip(first_block) {
            let number = u32::try_from(index).map_err(|_| Error::TooLarge("legacy Word RC4 stream".into()))?;
            let mut cipher = self.cipher(number)?;
            let clear = if index == first_block { prefix } else { 0 };
            if clear != 0 {
                cipher.skip_prefix(clear);
            }
            cipher.apply(&mut segment[clear..]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic documents generated using OpenSSL RC4 and standard digest implementations.
    const PASSWORD: &str = "Holiday café 📘";
    const CLASSIC: [u8; 52] = [
        0x01, 0x00, 0x01, 0x00, 0x2e, 0x17, 0x59, 0xbe, 0x17, 0x0b, 0x38, 0x5a, 0xaa, 0xa7, 0x7d, 0x08, 0x0e, 0x41, 0xd7, 0xfb, 0x4f, 0xa1, 0xab,
        0xb0, 0xd0, 0xd8, 0xb0, 0xc1, 0x55, 0x83, 0xaa, 0x7e, 0x45, 0x6a, 0x8f, 0xe3, 0xf3, 0xba, 0x76, 0x27, 0x2c, 0x7a, 0x1d, 0x78, 0x79, 0x7c,
        0x26, 0x98, 0xb5, 0xec, 0x7b, 0x48,
    ];
    const CRYPTO_API: [u8; 128] = [
        0x04, 0x00, 0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x38, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x68, 0x00,
        0x00, 0x04, 0x80, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x45, 0x00,
        0x78, 0x00, 0x61, 0x00, 0x6d, 0x00, 0x70, 0x00, 0x6c, 0x00, 0x65, 0x00, 0x20, 0x00, 0x43, 0x00, 0x53, 0x00, 0x50, 0x00, 0x00, 0x00, 0x10,
        0x00, 0x00, 0x00, 0x2e, 0x17, 0x59, 0xbe, 0x17, 0x0b, 0x38, 0x5a, 0xaa, 0xa7, 0x7d, 0x08, 0x0e, 0x41, 0xd7, 0xfb, 0x0e, 0xc4, 0x50, 0xe2,
        0x38, 0xa7, 0x15, 0x9c, 0xf4, 0x20, 0xa4, 0x6b, 0xd6, 0xbd, 0x60, 0x55, 0x14, 0x00, 0x00, 0x00, 0xae, 0xfc, 0xa5, 0xb0, 0x14, 0xa4, 0xb8,
        0xe5, 0xa6, 0x7c, 0xd4, 0xc5, 0x84, 0x15, 0x2e, 0xf8, 0x46, 0x6d, 0xca, 0x1b,
    ];

    #[test]
    fn office_profiles_open_known_streams() {
        let variants = [
            (&CLASSIC[..], false, [0x68, 0x6e, 0xc2, 0x51, 0xbf, 0x9a, 0xa0, 0x22, 0xe7, 0xc0, 0x95, 0x95, 0xe4, 0x4e, 0xb3, 0xe6]),
            (&CRYPTO_API[..], true, [0x21, 0x3a, 0x83, 0x7d, 0x31, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        ];
        for (header, uses_api, expected) in variants {
            let mut stream = header.to_vec();
            stream.extend([1, 3, 8, 5, 9]);
            let (key, consumed) = Key::open(&stream, PASSWORD).expect("known fixture");
            assert_eq!(consumed, header.len());
            assert_eq!(key.is_crypto_api(), uses_api);
            assert_eq!(key.block_key(7).as_slice(), expected);
            assert!(matches!(Key::open(&stream, "incorrect password"), Err(Error::WrongPassword)));
        }
    }

    #[test]
    fn word_prefix_preserves_clear_bytes_and_resumes_the_same_block_stream() {
        let (key, _) = Key::open(&CLASSIC, PASSWORD).expect("binary fixture");
        let plain = (0..1280).map(|i| i as u8).collect::<Vec<_>>();
        let mut data = plain.clone();
        key.decrypt_blocks(&mut data, 534).expect("decrypt fixture");
        assert_eq!(data[..534], plain[..534]);
        assert_eq!(data[534..546], [0xaa, 0xdc, 0x22, 0xb3, 0xed, 0xea, 0xd4, 0xb5, 0x85, 0xdc, 0xad, 0x2f]);
        assert_eq!(data[1020..1032], [0xde, 0x7c, 0x58, 0x9b, 0x0c, 0x5d, 0x18, 0x1a, 0x26, 0xb5, 0xf7, 0x64]);
        key.decrypt_blocks(&mut data, 534).expect("restore fixture");
        assert_eq!(data, plain);

        for clear in [0, BLOCK, data.len() - 1, data.len(), usize::MAX] {
            key.decrypt_blocks(&mut data, clear).expect("decrypt fixture");
            assert_eq!(data[..clear.min(plain.len())], plain[..clear.min(plain.len())]);
            key.decrypt_blocks(&mut data, clear).expect("restore fixture");
            assert_eq!(data, plain);
        }
    }

    #[test]
    fn cipher_headers_reject_bad_field_sizes_and_unsupported_algorithms() {
        for info in [&CLASSIC[..], &CRYPTO_API[..]] {
            for end in 0..info.len() {
                assert!(Key::open(&info[..end], PASSWORD).is_err(), "length {end}");
            }
        }
        for (offset, value, supported) in [
            (4, FLAG_AES, false),
            (4, FLAG_EXTERNAL, false),
            (4, 0, false),
            (20, 0, true),
            (24, 0, true),
            (28, 0, true),
            (28, 41, false),
            (28, 136, false),
        ] {
            let mut info = CRYPTO_API;
            info[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(Key::open(&info, PASSWORD).is_ok(), supported);
        }
        for size in [0u32, 31, u32::MAX] {
            let mut info = CRYPTO_API;
            info[8..12].copy_from_slice(&size.to_le_bytes());
            assert!(matches!(Key::open(&info, PASSWORD), Err(Error::Malformed(_))));
        }
    }
}
