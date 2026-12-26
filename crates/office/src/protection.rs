//! Password verifiers for Office editing restrictions.
//!
//! The ISO write-protection method uses a salted UTF-16LE password and an
//! iteration counter appended to the previous digest. Word's legacy attribute
//! set first converts the password to a four-byte key and formats the key as
//! UTF-16LE uppercase hex. See MS-OFFCRYPTO §2.4.2.4 and MS-OE376 §2.1.410.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha1::digest::{Digest, FixedOutputReset, Output};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

use crate::Error;

const SPIN_LIMIT: u32 = 10_000_000;
const PASSWORD_LIMIT: usize = 255;
const STORED_SALT_LIMIT: usize = 1_024;
const NEW_SALT_BYTES: usize = 16;
const MAX_DIGEST_BYTES: usize = 64;

/// The write-protection digest and its salt travel together. Only encoded
/// values leave the calculation callback.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordHash {
    pub algorithm_name: &'static str,
    pub spin_count: u32,
    encoded: [String; 2],
}
impl std::fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordHash").field("algorithm_name", &self.algorithm_name).field("spin_count", &self.spin_count).finish_non_exhaustive()
    }
}
impl PasswordHash {
    pub fn hash_value(&self) -> &str {
        &self.encoded[0]
    }
    pub fn salt_value(&self) -> &str {
        &self.encoded[1]
    }
    pub fn into_attributes(self) -> [String; 4] {
        let [hash, salt] = self.encoded;
        [self.algorithm_name.into(), hash, salt, self.spin_count.to_string()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordCheck {
    Correct,
    Incorrect,
    Unsupported,
}

#[derive(Clone, Copy)]
enum Algorithm {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Algorithm {
    fn from_name(name: &str) -> Option<Self> {
        [("SHA1", Self::Sha1), ("SHA256", Self::Sha256), ("SHA384", Self::Sha384), ("SHA512", Self::Sha512)].into_iter().find_map(
            |(canonical, algorithm)| {
                canonical.bytes().eq(name.trim().bytes().filter(|&byte| byte != b'-').map(|byte| byte.to_ascii_uppercase())).then_some(algorithm)
            },
        )
    }

    fn from_sid(sid: u32) -> Option<Self> {
        Some(match sid {
            4 => Self::Sha1,
            12 => Self::Sha256,
            13 => Self::Sha384,
            14 => Self::Sha512,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
}

/// Generate a new salted SHA-512 verifier with at most ten million rounds.
pub fn hash_password(password: &str, spin_count: u32) -> Result<PasswordHash, Error> {
    if password.is_empty() {
        return Err(Error::BadPassword("the password is empty".into()));
    }
    if password.chars().nth(PASSWORD_LIMIT).is_some() {
        return Err(Error::BadPassword(format!("passwords are at most {PASSWORD_LIMIT} characters")));
    }
    let mut salt = [0; NEW_SALT_BYTES];
    getrandom::fill(&mut salt).map_err(|err| Error::Malformed(format!("no secure random numbers available ({err})")))?;
    let spin_count = spin_count.min(SPIN_LIMIT);
    Ok(digest_password::<sha2::Sha512, _>(&salt, spin_count, password.encode_utf16(), |digest| PasswordHash {
        algorithm_name: "SHA-512",
        spin_count,
        encoded: [STANDARD.encode(digest), STANDARD.encode(salt)],
    }))
}

/// Validate a password against the ISO verifier attributes stored by Office.
pub fn check_password_hash(
    algorithm_name: &str,
    hash_value: &str,
    salt_value: Option<&str>,
    spin_count: Option<&str>,
    password: &str,
) -> PasswordCheck {
    let Some(algorithm) = Algorithm::from_name(algorithm_name) else {
        return PasswordCheck::Unsupported;
    };
    check(algorithm, hash_value, salt_value, spin_count, || password.encode_utf16())
}

/// Validate a password against the older Word verifier attributes.
pub fn check_legacy_password_hash(algorithm_sid: u32, hash: &str, salt: Option<&str>, spin_count: Option<&str>, password: &str) -> PasswordCheck {
    let Some(algorithm) = Algorithm::from_sid(algorithm_sid) else {
        return PasswordCheck::Unsupported;
    };
    let words = legacy_hex_password(password);
    check(algorithm, hash, salt, spin_count, || words.iter().copied())
}

const fn encoded_len(decoded: usize) -> usize {
    decoded.div_ceil(3) * 4
}

fn check<P: IntoIterator<Item = u16>>(
    algorithm: Algorithm,
    expected: &str,
    salt: Option<&str>,
    spin_count: Option<&str>,
    password: impl FnOnce() -> P,
) -> PasswordCheck {
    let rounds = match spin_count.map(|text| text.trim().parse::<u32>()).transpose() {
        Ok(rounds) => rounds.unwrap_or(0),
        Err(_) => return PasswordCheck::Unsupported,
    };
    let expected = expected.trim();
    let salt = salt.unwrap_or_default().trim();
    let size = algorithm.size();
    if rounds > SPIN_LIMIT || expected.len() != encoded_len(size) || salt.len() > encoded_len(STORED_SALT_LIMIT) {
        return PasswordCheck::Unsupported;
    }

    // Allow two bytes of space for the decoder's estimate before padding is read.
    let mut digest_buffer = [0u8; MAX_DIGEST_BYTES + 2];
    let mut salt_buffer = [0u8; STORED_SALT_LIMIT + 2];
    if STANDARD.decode_slice(expected, &mut digest_buffer) != Ok(size) {
        return PasswordCheck::Unsupported;
    }
    let Ok(salt_len) = STANDARD.decode_slice(salt, &mut salt_buffer) else {
        return PasswordCheck::Unsupported;
    };
    if salt_len > STORED_SALT_LIMIT {
        return PasswordCheck::Unsupported;
    }

    let compare = |actual: &[u8]| {
        if actual.ct_eq(&digest_buffer[..size]).into() { PasswordCheck::Correct } else { PasswordCheck::Incorrect }
    };
    let salt = &salt_buffer[..salt_len];
    let password = password();
    match algorithm {
        Algorithm::Sha1 => digest_password::<sha1::Sha1, _>(salt, rounds, password, compare),
        Algorithm::Sha256 => digest_password::<sha2::Sha256, _>(salt, rounds, password, compare),
        Algorithm::Sha384 => digest_password::<sha2::Sha384, _>(salt, rounds, password, compare),
        Algorithm::Sha512 => digest_password::<sha2::Sha512, _>(salt, rounds, password, compare),
    }
}

fn digest_password<D: Digest + FixedOutputReset, T>(
    salt: &[u8],
    rounds: u32,
    password: impl IntoIterator<Item = u16>,
    use_digest: impl FnOnce(&[u8]) -> T,
) -> T {
    let mut hash = D::new();
    Digest::update(&mut hash, salt);
    {
        // Stream the input in bounded chunks and erase temporary password bytes at scope exit.
        let mut input = Zeroizing::new([0u8; 128]);
        let mut filled = 0;
        for code in password {
            input[filled..filled + 2].copy_from_slice(&code.to_le_bytes());
            filled += 2;
            if filled == input.len() {
                Digest::update(&mut hash, &input[..]);
                filled = 0;
            }
        }
        Digest::update(&mut hash, &input[..filled]);
    }

    let mut output = Output::<D>::default();
    Digest::finalize_into_reset(&mut hash, &mut output);
    for index in 0..rounds {
        Digest::update(&mut hash, &output);
        Digest::update(&mut hash, index.to_le_bytes());
        Digest::finalize_into_reset(&mut hash, &mut output);
    }
    let result = use_digest(output.as_slice());
    output.as_mut_slice().zeroize();
    result
}

// ECMA-376 Part 4 §14.8.1 constants. The seed index is the encoded length,
// including the zero-length case. Position rows are listed from the last byte
// toward the first so they line up with the low word's reverse scan.
const LENGTH_SEED: [u16; 16] =
    [0, 0xe1f0, 0x1d0f, 0xcc9c, 0x84c0, 0x110c, 0x0e10, 0xf1ce, 0x313e, 0x1872, 0xe139, 0xd40f, 0x84f9, 0x280c, 0xa96a, 0x4ec3];
const POSITION_WORDS: [[u16; 7]; 15] = [
    [0x1021, 0x2042, 0x4084, 0x8108, 0x1231, 0x2462, 0x48c4],
    [0x3331, 0x6662, 0xccc4, 0x89a9, 0x0373, 0x06e6, 0x0dcc],
    [0x3730, 0x6e60, 0xdcc0, 0xa9a1, 0x4363, 0x86c6, 0x1dad],
    [0x76b4, 0xed68, 0xcaf1, 0x85c3, 0x1ba7, 0x374e, 0x6e9c],
    [0xaa51, 0x4483, 0x8906, 0x022d, 0x045a, 0x08b4, 0x1168],
    [0x45a0, 0x8b40, 0x06a1, 0x0d42, 0x1a84, 0x3508, 0x6a10],
    [0xb861, 0x60e3, 0xc1c6, 0x93ad, 0x377b, 0x6ef6, 0xddec],
    [0x47d3, 0x8fa6, 0x0f6d, 0x1eda, 0x3db4, 0x7b68, 0xf6d0],
    [0xeb23, 0xc667, 0x9cef, 0x29ff, 0x53fe, 0xa7fc, 0x5fd9],
    [0x6f45, 0xde8a, 0xad35, 0x4a4b, 0x9496, 0x390d, 0x721a],
    [0xd849, 0xa0b3, 0x5147, 0xa28e, 0x553d, 0xaa7a, 0x44d5],
    [0x0375, 0x06ea, 0x0dd4, 0x1ba8, 0x3750, 0x6ea0, 0xdd40],
    [0x4563, 0x8ac6, 0x05ad, 0x0b5a, 0x16b4, 0x2d68, 0x5ad0],
    [0x7b61, 0xf6c2, 0xfda5, 0xeb6b, 0xc6f7, 0x9dcf, 0x2bbf],
    [0xaefc, 0x4dd9, 0x9bb2, 0x2745, 0x4e8a, 0x9d14, 0x2a09],
];

fn rotate_word(value: u16) -> u16 {
    let shifted = value << 1;
    (shifted & 0x7fff) | (value >> 14)
}

/// Produce the Word legacy verifier input for the password supplied by the caller.
pub fn legacy_key(password: &str) -> u32 {
    let password = password.strip_prefix('\u{feff}').unwrap_or(password);
    let mut reduced = Zeroizing::new([0u8; POSITION_WORDS.len()]);
    let mut len = 0;
    for (slot, code) in reduced.iter_mut().zip(password.encode_utf16()) {
        let [low, high] = code.to_le_bytes();
        *slot = if low == 0 { high } else { low };
        len += 1;
    }
    if len == 0 {
        return 0;
    }
    let mut high = LENGTH_SEED[len];
    let mut low = 0;
    for (&byte, contributions) in reduced[..len].iter().rev().zip(POSITION_WORDS) {
        for (bit, contribution) in contributions.into_iter().enumerate() {
            let mask = 0u16.wrapping_sub(u16::from((byte >> bit) & 1));
            high ^= contribution & mask;
        }
        low = rotate_word(low) ^ u16::from(byte);
    }
    low = rotate_word(low) ^ len as u16 ^ 0xce4b;
    (u32::from(high) << 16) | u32::from(low)
}

fn legacy_hex_password(password: &str) -> Zeroizing<[u16; 8]> {
    let key = Zeroizing::new(legacy_key(password).to_le_bytes());
    let digits = b"0123456789ABCDEF";
    let mut words = Zeroizing::new([0; 8]);
    for (&byte, pair) in key.iter().zip(words.as_chunks_mut::<2>().0) {
        pair[0] = u16::from(digits[usize::from(byte >> 4)]);
        pair[1] = u16::from(digits[usize::from(byte & 0x0f)]);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::PasswordCheck::{Correct, Incorrect, Unsupported};
    use super::*;

    // Reference vectors computed with Python hashlib using the published
    // UTF-16LE, salt-first and appended little-endian round-counter rules.
    const SALT: &str = "ABEiM0RVZneImaq7zN3u/w==";
    const MODERN: [(&str, &str); 4] = [
        ("sHa1", "9nTl7YrqcXcn7vzj/Rw79M/1n3U="),
        ("SHA-256", "9nMIbe8/gjkAPQjcQ4PGV0hV5ji8JvTbIWPCivA/4uU="),
        (" sha384 ", "OvVdFX/uWxAuDj99ZEoi2beQAxd++fK1w7OBWc3a8MLUtjrOq6HLhiYERTwyJDK1"),
        ("SHA-512", "4ULnh6Vm5B4+d8XIeyYxtr+89nOzic4KE7pkqJ2nj2C5r8YdXOOgWA5J1alvUAXsIfu8jD8CBu4D1kp4MLSKkw=="),
    ];

    #[test]
    fn iso_verifiers_handle_all_supported_digests_and_utf16_surrogates() {
        for (algorithm, value) in MODERN {
            let check = |input| check_password_hash(algorithm, &format!(" {value}\n"), Some(SALT), Some(" 17 "), input);
            assert_eq!(check("Café 🗝"), Correct, "{algorithm}");
            assert_eq!(check("CafÉ 🗝"), Incorrect, "{algorithm}");
        }
        assert_eq!(check_password_hash("SHA-1", "2jmj7l5rSw0yVb/vlWAYkK/YBwk=", None, None, ""), Correct);
        assert_eq!(check_password_hash("sha-1", MODERN[0].1, None, None, "Café 🗝"), Incorrect);
    }

    #[test]
    fn malformed_fields_and_over_budget_parameters_are_refused() {
        let (_, digest) = MODERN[0];
        let oversized_salt = STANDARD.encode([0u8; STORED_SALT_LIMIT + 1]);
        let cases = [
            ("MD5", digest, SALT, "17"),
            ("SHA-1", "not base64", SALT, "17"),
            ("SHA-256", digest, SALT, "17"),
            ("SHA-1", digest, "@@@", "17"),
            ("SHA-1", digest, &oversized_salt, "17"),
            ("SHA-1", digest, SALT, "-1"),
            ("SHA-1", digest, SALT, "10000001"),
            ("SHA-1", digest, SALT, "4294967296"),
        ];
        for (algorithm, stored, salt, rounds) in cases {
            assert_eq!(check_password_hash(algorithm, stored, Some(salt), Some(rounds), "Café 🗝"), Unsupported);
        }
        let long_value = "A".repeat(1_000_000);
        assert_eq!(check_password_hash("SHA-1", &long_value, Some(SALT), Some("17"), "Café 🗝"), Unsupported);
    }

    #[test]
    fn new_passwords_generate_a_salted_sha512_verifier() {
        let password = "変換🧭".repeat(85);
        let record = hash_password(&password, 71).unwrap();
        let details = format!("{record:?}");
        assert!(!details.contains(record.hash_value()) && !details.contains(record.salt_value()));
        assert_eq!(record.algorithm_name, "SHA-512");
        assert_eq!(record.spin_count, 71);
        assert_eq!(STANDARD.decode(record.salt_value()).unwrap().len(), 16);
        let check = |password| check_password_hash(record.algorithm_name, record.hash_value(), Some(record.salt_value()), Some("71"), password);
        assert_eq!(check(&password), Correct);
        assert_eq!(check("変換🧩"), Incorrect);
        assert!(matches!(hash_password(&format!("{password}x"), 71), Err(Error::BadPassword(_))));
        assert!(matches!(hash_password("", 0), Err(Error::BadPassword(_))));
    }

    #[test]
    fn legacy_office_attributes_verify_the_documented_example() {
        assert_eq!(legacy_key("Example"), 0x64ce_ed7e);
        assert_eq!(legacy_key("\u{feff}Example"), legacy_key("Example"));
        assert_eq!(legacy_key(""), 0);
        assert_eq!(legacy_key("0123456789abcde"), legacy_key("0123456789abcdef"));
        let digest = "qEFRbUdsvRGKmSfpC+bEgXQ2LSQ=";
        assert_eq!(check_legacy_password_hash(4, digest, Some(SALT), Some("31"), "Example"), Correct);
        assert_eq!(check_legacy_password_hash(4, digest, Some(SALT), Some("31"), "example"), Incorrect);
        assert_eq!(check_legacy_password_hash(4, digest, Some(SALT), Some("31"), ""), Incorrect);
        assert_eq!(check_legacy_password_hash(3, digest, Some(SALT), Some("31"), "Example"), Unsupported);
        assert_eq!(check_legacy_password_hash(4, digest, Some(SALT), Some("4294967295"), "Example"), Unsupported);
    }
}
