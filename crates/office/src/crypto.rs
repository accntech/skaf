//! Dispatch Office cipher suites to RustCrypto. The block mode never adds
//! padding. The file formats store their original lengths separately.
use crate::{Error, invalid};
use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyInit, KeyIvInit, block_padding::NoPadding};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512, digest::FixedOutputReset};
use zeroize::{Zeroize, Zeroizing};

pub type Secret = Zeroizing<Vec<u8>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

macro_rules! select_hash {
    ($kind:expr, $t:ident, $op:expr) => {
        match $kind {
            Hash::Sha1 => {
                type $t = Sha1;
                $op
            }
            Hash::Sha256 => {
                type $t = Sha256;
                $op
            }
            Hash::Sha384 => {
                type $t = Sha384;
                $op
            }
            Hash::Sha512 => {
                type $t = Sha512;
                $op
            }
        }
    };
}
impl Hash {
    pub fn size(self) -> usize {
        select_hash!(self, D, <D as Digest>::output_size())
    }

    pub fn bytes(self, first: &[u8], second: &[u8]) -> Secret {
        select_hash!(self, D, {
            let mut digest = D::new().chain_update(first).chain_update(second).finalize();
            let result = Zeroizing::new(digest.to_vec());
            digest.as_mut_slice().zeroize();
            result
        })
    }

    // A single fixed-size initialization vector per segment, without
    // allocating a digest buffer for each 4 KiB of a large document.
    pub fn vector(self, salt: &[u8], index: &[u8]) -> [u8; 16] {
        select_hash!(self, D, {
            let bytes = D::new().chain_update(salt).chain_update(index).finalize();
            let mut result = [0; 16];
            result.copy_from_slice(&bytes[..16]);
            result
        })
    }

    pub fn password(self, salt: &[u8], password: &str, rounds: u32) -> Secret {
        // One digest output buffer for all iterations. No password-sized
        // UTF-16 copy is needed even when opening a file with a long password.
        fn calculate<D: Digest + FixedOutputReset>(salt: &[u8], password: &str, rounds: u32) -> Secret {
            let mut hash = D::new().chain_update(salt);
            for code in password.encode_utf16() {
                Digest::update(&mut hash, code.to_le_bytes());
            }
            let mut out = hash.finalize_reset();
            for round in 0..rounds {
                Digest::update(&mut hash, round.to_le_bytes());
                Digest::update(&mut hash, &out);
                Digest::finalize_into_reset(&mut hash, &mut out);
            }
            let result = Zeroizing::new(out.to_vec());
            out.as_mut_slice().zeroize();
            result
        }
        select_hash!(self, D, calculate::<D>(salt, password, rounds))
    }

    pub fn mac(self, secret: &[u8], data: &[u8]) -> Result<Secret, Error> {
        select_hash!(self, D, {
            let mut mac = Hmac::<D>::new_from_slice(secret).map_err(|_| invalid("HMAC key"))?;
            mac.update(data);
            let mut digest = mac.finalize().into_bytes();
            let result = Zeroizing::new(digest.to_vec());
            digest.as_mut_slice().zeroize();
            Ok(result)
        })
    }
}

pub fn random(n: usize) -> Result<Secret, Error> {
    let mut data = Zeroizing::new(vec![0; n]);
    getrandom::fill(&mut data).map_err(|_| invalid("system random source is unavailable"))?;
    Ok(data)
}

#[derive(Clone, Copy)]
pub enum Mode {
    Read,
    Write,
}

pub fn transform(key: &[u8], iv: Option<&[u8; 16]>, buffer: &mut [u8], action: Mode) -> Result<(), Error> {
    let len = buffer.len();
    if !len.is_multiple_of(16) {
        return Err(invalid("misaligned AES payload"));
    }
    let wrong_key = |_| invalid("AES key size");
    let bad_block = |_| invalid("AES block");
    macro_rules! run {
        ($aes:ty) => {
            match (iv, action) {
                (Some(iv), Mode::Read) => {
                    cbc::Decryptor::<$aes>::new_from_slices(key, iv).map_err(wrong_key)?.decrypt_padded::<NoPadding>(buffer).map_err(bad_block)?;
                }
                (Some(iv), Mode::Write) => {
                    cbc::Encryptor::<$aes>::new_from_slices(key, iv)
                        .map_err(wrong_key)?
                        .encrypt_padded::<NoPadding>(buffer, len)
                        .map_err(|_| invalid("AES output length"))?;
                }
                (None, Mode::Read) => {
                    ecb::Decryptor::<$aes>::new_from_slice(key).map_err(wrong_key)?.decrypt_padded::<NoPadding>(buffer).map_err(bad_block)?;
                }
                (None, Mode::Write) => {
                    ecb::Encryptor::<$aes>::new_from_slice(key)
                        .map_err(wrong_key)?
                        .encrypt_padded::<NoPadding>(buffer, len)
                        .map_err(|_| invalid("AES output length"))?;
                }
            }
        };
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        _ => return Err(invalid("AES key size")),
    }
    Ok(())
}
