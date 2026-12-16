//! PKCS #12 digital ID files (RFC 7292): `.p12` / `.pfx`, as Acrobat, OpenSSL, macOS Keychain
//! and Windows export them.
//!
//! Reading supports PBES2 (PBKDF2 with HMAC-SHA-1/256/384/512; AES-128/192/256-CBC or
//! 3DES-CBC) and the legacy PKCS #12 PBE schemes (SHA-1 with 3DES or RC2), and checks the MAC.
//! Files that aren't clean DER still open: trailing whitespace, PEM armour or a bare
//! base64 body (#159).
//! Writing uses PBES2 AES-256-CBC with PBKDF2-HMAC-SHA-256 and an HMAC-SHA-256 MAC, OpenSSL 3's
//! algorithms, at [`WRITE_ROUNDS`] rather than OpenSSL's 2048. Opening stops at a fixed amount
//! of key-derivation work, whatever the file asks for.
//!
//! The envelope is read as BER, not DER: Windows writes `.p12` files with indefinite lengths and
//! the AuthenticatedSafe split into OCTET STRING segments, and nothing in the envelope is signed
//! over its own bytes. The certificates inside it are still read as strict DER, which is how they
//! were signed.

use std::borrow::Cow;

use base64::Engine as _;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, InnerIvInit, KeyIvInit};
use hmac::Mac;
use zeroize::{Zeroize, Zeroizing};

use crate::SignError;
use crate::der::{self, Tlv, tag};
use crate::keys::{DigestAlg, PrivateKey};
use crate::x509::Certificate;

const DATA: &str = "1.2.840.113549.1.7.1";
const ENCRYPTED_DATA: &str = "1.2.840.113549.1.7.6";
const KEY_BAG: &str = "1.2.840.113549.1.12.10.1.1";
const SHROUDED_KEY_BAG: &str = "1.2.840.113549.1.12.10.1.2";
const CERT_BAG: &str = "1.2.840.113549.1.12.10.1.3";
const X509_CERT: &str = "1.2.840.113549.1.9.22.1";
const FRIENDLY_NAME: &str = "1.2.840.113549.1.9.20";
const LOCAL_KEY_ID: &str = "1.2.840.113549.1.9.21";
const PBES2: &str = "1.2.840.113549.1.5.13";
const PBKDF2: &str = "1.2.840.113549.1.5.12";
const HMAC_SHA1: &str = "1.2.840.113549.2.7";
const HMAC_SHA256: &str = "1.2.840.113549.2.9";
const HMAC_SHA384: &str = "1.2.840.113549.2.10";
const HMAC_SHA512: &str = "1.2.840.113549.2.11";
const AES128_CBC: &str = "2.16.840.1.101.3.4.1.2";
const AES192_CBC: &str = "2.16.840.1.101.3.4.1.22";
const AES256_CBC: &str = "2.16.840.1.101.3.4.1.42";
const DES_EDE3_CBC: &str = "1.2.840.113549.3.7";
const PBE_SHA_3DES: &str = "1.2.840.113549.1.12.1.3";
const PBE_SHA_2DES: &str = "1.2.840.113549.1.12.1.4";
const PBE_SHA_RC2_128: &str = "1.2.840.113549.1.12.1.5";
const PBE_SHA_RC2_40: &str = "1.2.840.113549.1.12.1.6";

/// Key-derivation rounds for new files: OWASP's figure for PBKDF2-HMAC-SHA-256. The MAC uses the
/// same count, because checking it alone tells whether a guessed password is right (#1847).
pub const WRITE_ROUNDS: u32 = 600_000;

/// The shortest password a new digital ID may have (NIST SP 800-63B). Opening an existing file
/// takes any password, so nobody is locked out of an ID made before this minimum.
pub const MIN_PASSWORD_CHARS: usize = 8;

/// The most key-derivation work one [`open`] does, in hash blocks summed over every derivation
/// in the file. The file names its own iteration counts, so without a budget a crafted file
/// hangs the caller on the password check (#1847). A file written by [`write`] needs about
/// 2 million; real files from other tools need far less.
const OPEN_BUDGET: u64 = 10_000_000;

/// What is left of [`OPEN_BUDGET`] while one file is opened.
struct Budget(u64);

impl Budget {
    /// Spend `rounds` iterations to derive `len` bytes with `alg`, and return them as the `u32`
    /// the derivation takes, or refuse the file if the budget runs out.
    fn spend(&mut self, alg: DigestAlg, rounds: u64, len: usize) -> Result<u32, SignError> {
        // Every derivation hashes at least once, and repeats the rounds for each output block.
        let blocks = len.div_ceil(alg.output_len()).max(1) as u64;
        let cost = rounds.max(1).saturating_mul(blocks);
        match (self.0.checked_sub(cost), u32::try_from(rounds)) {
            (Some(left), Ok(rounds)) => {
                self.0 = left;
                Ok(rounds)
            }
            _ => {
                Err(SignError::Unsupported(format!("PKCS #12 files that need more than {OPEN_BUDGET} rounds of key derivation ({rounds} asked for)")))
            }
        }
    }
}

/// What a digital ID file holds: the signing key, its certificate and any others (issuers).
#[derive(Debug)]
pub struct DigitalId {
    pub key: PrivateKey,
    pub certificate: Certificate,
    /// The other certificates in the file (the chain), without the signer's.
    pub chain: Vec<Certificate>,
    pub friendly_name: Option<String>,
}

fn bad(what: &str) -> SignError {
    SignError::Malformed(format!("PKCS #12: {what}"))
}

/// The password as a BMPString with its terminating NUL (RFC 7292 Appendix B.1).
fn bmp(password: &str) -> Zeroizing<Vec<u8>> {
    // Reserve once so the allocator never has to move a partially encoded password.
    let mut encoded = Zeroizing::new(Vec::with_capacity((password.len() + 1) * 2));
    for unit in password.encode_utf16().chain([0]) {
        encoded.extend_from_slice(&unit.to_be_bytes());
    }
    encoded
}

/// The PKCS #12 key derivation function (RFC 7292 Appendix B.2).
fn pkcs12_kdf(alg: DigestAlg, password: &[u8], salt: &[u8], id: u8, iterations: u32, n: usize) -> Zeroizing<Vec<u8>> {
    match alg {
        DigestAlg::Sha1 => derive::<sha1::Sha1, 64>(password, salt, id, iterations, n),
        DigestAlg::Sha224 => derive::<sha2::Sha224, 64>(password, salt, id, iterations, n),
        DigestAlg::Sha256 => derive::<sha2::Sha256, 64>(password, salt, id, iterations, n),
        DigestAlg::Sha384 => derive::<sha2::Sha384, 128>(password, salt, id, iterations, n),
        DigestAlg::Sha512 => derive::<sha2::Sha512, 128>(password, salt, id, iterations, n),
        _ => Zeroizing::new(Vec::new()),
    }
}

fn derive<D: sha2::Digest, const BLOCK: usize>(password: &[u8], salt: &[u8], id: u8, iterations: u32, count: usize) -> Zeroizing<Vec<u8>> {
    let mut input = Zeroizing::new(Vec::new());
    for data in [salt, password] {
        input.extend(data.iter().cycle().take(data.len().div_ceil(BLOCK) * BLOCK).copied());
    }
    let diversify = [id; BLOCK];
    let mut out = Zeroizing::new(Vec::with_capacity(count));
    while out.len() != count {
        let mut hash = D::new();
        hash.update(diversify);
        hash.update(input.as_slice());
        let mut digest = hash.finalize();
        for _ in 1..iterations {
            let next = D::digest(digest.as_slice());
            digest.as_mut_slice().zeroize();
            digest = next;
        }
        let take = (count - out.len()).min(digest.len());
        out.extend_from_slice(&digest[..take]);
        if out.len() != count {
            for block in input.as_chunks_mut::<BLOCK>().0 {
                let mut carry = 1u16;
                for (i, byte) in block.iter_mut().enumerate().rev() {
                    let sum = u16::from(*byte) + u16::from(digest[i % digest.len()]) + carry;
                    *byte = sum as u8;
                    carry = sum >> 8;
                }
            }
        }
        digest.as_mut_slice().zeroize();
    }
    out
}

#[derive(Clone, Copy)]
enum Cipher {
    Aes128,
    Aes192,
    Aes256,
    TripleDes,
    Rc2(usize),
}

impl Cipher {
    fn key_len(self) -> usize {
        match self {
            Cipher::Aes128 => 16,
            Cipher::Aes192 => 24,
            Cipher::Aes256 => 32,
            Cipher::TripleDes => 24,
            Cipher::Rc2(bits) => bits / 8,
        }
    }

    fn decrypt(self, key: &[u8], iv: &[u8], ct: &[u8]) -> Result<Zeroizing<Vec<u8>>, SignError> {
        let mut plaintext = Zeroizing::new(ct.to_vec());
        let input = plaintext.as_mut_slice();
        let wrong = |_| SignError::WrongPassword;
        let unpadded = match self {
            Self::Aes128 => decrypt_cbc::<cbc::Decryptor<aes::Aes128>>(key, iv, input)?,
            Self::Aes192 => decrypt_cbc::<cbc::Decryptor<aes::Aes192>>(key, iv, input)?,
            Self::Aes256 => decrypt_cbc::<cbc::Decryptor<aes::Aes256>>(key, iv, input)?,
            Self::TripleDes => decrypt_cbc::<cbc::Decryptor<des::TdesEde3>>(key, iv, input)?,
            Self::Rc2(bits) => {
                let rc2 = rc2::Rc2::new_with_eff_key_len(key, bits);
                let decryptor = cbc::Decryptor::inner_iv_slice_init(rc2, iv).map_err(wrong)?;
                decryptor.decrypt_padded::<Pkcs7>(input).map_err(|_| SignError::WrongPassword)?
            }
        };
        let size = unpadded.len();
        plaintext.truncate(size);
        Ok(plaintext)
    }
}

fn decrypt_cbc<'a, C: KeyIvInit + BlockModeDecrypt>(key: &[u8], iv: &[u8], data: &'a mut [u8]) -> Result<&'a [u8], SignError> {
    let decryptor = C::new_from_slices(key, iv).map_err(|_| SignError::WrongPassword)?;
    decryptor.decrypt_padded::<Pkcs7>(data).map_err(|_| SignError::WrongPassword)
}

fn hmac(alg: DigestAlg, key: &[u8], data: &[u8], expected: Option<&[u8]>) -> Result<Vec<u8>, SignError> {
    fn run<D: hmac::EagerHash>(key: &[u8], data: &[u8], expected: Option<&[u8]>) -> Result<Vec<u8>, SignError>
    where
        hmac::Hmac<D>: hmac::KeyInit + Mac,
    {
        let mut state = <hmac::Hmac<D> as hmac::KeyInit>::new_from_slice(key).map_err(|_| bad("MAC key"))?;
        state.update(data);
        if let Some(expected) = expected {
            state.verify_slice(expected).map_err(|_| SignError::WrongPassword)?;
            Ok(Vec::new())
        } else {
            Ok(state.finalize().into_bytes().to_vec())
        }
    }
    match alg {
        DigestAlg::Sha1 => run::<sha1::Sha1>(key, data, expected),
        DigestAlg::Sha224 => run::<sha2::Sha224>(key, data, expected),
        DigestAlg::Sha256 => run::<sha2::Sha256>(key, data, expected),
        DigestAlg::Sha384 => run::<sha2::Sha384>(key, data, expected),
        DigestAlg::Sha512 => run::<sha2::Sha512>(key, data, expected),
        other => Err(SignError::Unsupported(format!("{} in a PKCS #12 MAC", other.name()))),
    }
}

fn pbkdf2(prf: DigestAlg, password: &[u8], salt: &[u8], rounds: u32, output: &mut [u8]) -> Result<(), SignError> {
    match prf {
        DigestAlg::Sha1 => pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, salt, rounds, output),
        DigestAlg::Sha224 => pbkdf2::pbkdf2_hmac::<sha2::Sha224>(password, salt, rounds, output),
        DigestAlg::Sha256 => pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password, salt, rounds, output),
        DigestAlg::Sha384 => pbkdf2::pbkdf2_hmac::<sha2::Sha384>(password, salt, rounds, output),
        DigestAlg::Sha512 => pbkdf2::pbkdf2_hmac::<sha2::Sha512>(password, salt, rounds, output),
        other => return Err(SignError::Unsupported(format!("PBKDF2 with {}", other.name()))),
    }
    Ok(())
}

/// Decrypt `ct` with the password-based scheme `alg` (an AlgorithmIdentifier).
fn pbe_decrypt(alg: &Tlv<'_>, password: &str, ct: &[u8], budget: &mut Budget) -> Result<Zeroizing<Vec<u8>>, SignError> {
    let fields = alg.children()?;
    let id = fields.first().ok_or_else(|| bad("algorithm"))?.oid()?;
    let params = fields.get(1).ok_or_else(|| bad("algorithm parameters"))?.children()?;
    if id == PBES2 {
        let [kdf, scheme] = params.as_slice() else { return Err(bad("PBES2 parameters")) };
        let scheme = scheme.children()?;
        let algorithm = scheme.first().map(Tlv::oid).transpose()?;
        let cipher = match algorithm.as_deref() {
            Some(AES128_CBC) => Cipher::Aes128,
            Some(AES192_CBC) => Cipher::Aes192,
            Some(AES256_CBC) => Cipher::Aes256,
            Some(DES_EDE3_CBC) => Cipher::TripleDes,
            other => return Err(SignError::Unsupported(format!("PBES2 cipher {}", other.unwrap_or("?")))),
        };
        let iv = scheme.get(1).ok_or_else(|| bad("IV"))?.octets("IV")?;
        let parts = kdf.children()?;
        if parts.first().map(Tlv::oid).transpose()?.as_deref() != Some(PBKDF2) {
            return Err(SignError::Unsupported("PBES2 key derivation other than PBKDF2".into()));
        }
        let fields = parts.get(1).ok_or_else(|| bad("PBKDF2 parameters"))?.children()?;
        let (salt, iterations) = salt_and_rounds(&fields)?;
        let prf = fields
            .iter()
            .skip(2)
            .find(|entry| entry.tag == tag::SEQUENCE)
            .map(|entry| {
                let prf = entry.children()?;
                match prf.first().ok_or_else(|| bad("PBKDF2 PRF"))?.oid()?.as_str() {
                    HMAC_SHA1 => Ok(DigestAlg::Sha1),
                    HMAC_SHA256 => Ok(DigestAlg::Sha256),
                    HMAC_SHA384 => Ok(DigestAlg::Sha384),
                    HMAC_SHA512 => Ok(DigestAlg::Sha512),
                    other => Err(SignError::Unsupported(format!("PBKDF2 PRF {other}"))),
                }
            })
            .transpose()?
            .unwrap_or(DigestAlg::Sha1);
        let length = cipher.key_len();
        let rounds = budget.spend(prf, iterations, length)?;
        let mut secret = Zeroizing::new([0; 32]);
        let key = secret.get_mut(..length).ok_or_else(|| bad("PBES2 key length"))?;
        pbkdf2(prf, password.as_bytes(), &salt, rounds, key)?;
        return cipher.decrypt(key, &iv, ct);
    }
    let (cipher, key_size) = match id.as_str() {
        PBE_SHA_3DES => (Cipher::TripleDes, 24),
        PBE_SHA_2DES => (Cipher::TripleDes, 16),
        PBE_SHA_RC2_128 => (Cipher::Rc2(128), 16),
        PBE_SHA_RC2_40 => (Cipher::Rc2(40), 5),
        _ => return Err(SignError::Unsupported(format!("PKCS #12 encryption {id}"))),
    };
    let (salt, iterations) = salt_and_rounds(&params)?;
    let sha1 = DigestAlg::Sha1;
    let iterations = budget.spend(sha1, iterations, key_size)?;
    budget.spend(sha1, iterations.into(), 8)?;
    let password = bmp(password);
    let mut key = pkcs12_kdf(sha1, &password, &salt, 1, iterations, key_size);
    if id == PBE_SHA_2DES {
        key.extend_from_within(..8);
    }
    let iv = pkcs12_kdf(sha1, &password, &salt, 2, iterations, 8);
    cipher.decrypt(&key, &iv, ct)
}

fn salt_and_rounds<'a>(fields: &[Tlv<'a>]) -> Result<(Cow<'a, [u8]>, u64), SignError> {
    let salt = fields.first().ok_or_else(|| bad("salt"))?.octets("salt")?;
    let count = fields.get(1).ok_or_else(|| bad("iterations"))?.u64()?;
    Ok((salt, count))
}

#[derive(Default)]
struct BagAttributes {
    local_key_id: Option<Vec<u8>>,
    friendly_name: Option<String>,
}

impl BagAttributes {
    fn read(encoded: Option<&Tlv<'_>>) -> Result<Self, SignError> {
        let mut attributes = Self::default();
        if let Some(encoded) = encoded {
            for attribute in encoded.children()? {
                let fields = attribute.children()?;
                let [id, values, ..] = fields.as_slice() else { continue };
                let Some(value) = values.children().ok().and_then(|values| values.into_iter().next()) else { continue };
                match id.oid().ok().as_deref() {
                    Some(LOCAL_KEY_ID) => attributes.local_key_id = value.octets("local key id").ok().map(Cow::into_owned),
                    Some(FRIENDLY_NAME) => attributes.friendly_name = value.text(),
                    _ => {}
                }
            }
        }
        Ok(attributes)
    }
}

#[derive(Default)]
struct SafeBags {
    first_key: Option<(Zeroizing<Vec<u8>>, BagAttributes)>,
    certificates: Vec<(Certificate, BagAttributes)>,
}

impl SafeBags {
    fn read(&mut self, encoded: &[u8], password: &str, budget: &mut Budget) -> Result<(), SignError> {
        for bag in Tlv::parse_all_ber(encoded)?.children()? {
            let fields = bag.children()?;
            let [id, body, remaining @ ..] = fields.as_slice() else { continue };
            let Some(id) = id.oid().ok() else { continue };
            let Some(value) = (body.tag == tag::ctx(0)).then(|| body.inner().ok()).flatten() else { continue };
            match id.as_str() {
                KEY_BAG | SHROUDED_KEY_BAG => {
                    let secret = if id == KEY_BAG {
                        Zeroizing::new(value.raw.to_vec())
                    } else {
                        let info = value.children()?;
                        let [alg, data] = info.as_slice() else { return Err(bad("EncryptedPrivateKeyInfo")) };
                        pbe_decrypt(alg, password, &data.octets("encrypted private key")?, budget)?
                    };
                    let attrs = BagAttributes::read(remaining.first())?;
                    if self.first_key.is_none() {
                        self.first_key = Some((secret, attrs));
                    }
                }
                CERT_BAG => {
                    let fields = value.children()?;
                    let Some(cert) = read_certificate(&fields) else { continue };
                    let attrs = BagAttributes::read(remaining.first())?;
                    if let Ok(cert) = Certificate::parse(cert.as_ref()) {
                        self.certificates.push((cert, attrs));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn into_identity(mut self) -> Result<DigitalId, SignError> {
        let (pkcs8, attrs) = self.first_key.ok_or_else(|| bad("no private key"))?;
        let key = PrivateKey::from_pkcs8(&pkcs8)?;
        let mut matching_id = None;
        let mut matching_key = None;
        for (index, (cert, cert_attrs)) in self.certificates.iter().enumerate() {
            if matching_id.is_none() && attrs.local_key_id.is_some() && cert_attrs.local_key_id == attrs.local_key_id {
                matching_id = Some(index);
            }
            if matching_key.is_none() && &cert.public_key == key.public_key() {
                matching_key = Some(index);
            }
            if matching_id.is_some() {
                break;
            }
        }
        let index = matching_id.or(matching_key).ok_or_else(|| bad("no certificate for the private key"))?;
        let (certificate, cert_attrs) = self.certificates.remove(index);
        if &certificate.public_key != key.public_key() {
            return Err(bad("the certificate does not match the private key"));
        }
        let chain = self.certificates.into_iter().map(|(cert, _)| cert).collect();
        let friendly_name = attrs.friendly_name.or(cert_attrs.friendly_name);
        Ok(DigitalId { key, certificate, chain, friendly_name })
    }
}

fn read_certificate<'a>(fields: &[Tlv<'a>]) -> Option<Cow<'a, [u8]>> {
    let [kind, contents, ..] = fields else { return None };
    if kind.oid().ok().as_deref() == Some(X509_CERT) { contents.inner().ok()?.octets("certificate").ok() } else { None }
}

fn normalize(bytes: &[u8]) -> Result<Cow<'_, [u8]>, SignError> {
    let input = bytes.trim_ascii_start();
    if input.first() == Some(&tag::SEQUENCE)
        && let Ok((_, trailer)) = Tlv::parse_ber(input)
        && trailer.iter().all(u8::is_ascii_whitespace)
    {
        // A valid last content byte can be whitespace. Use the envelope's length to
        // distinguish it from padding added by a text transport.
        return Ok(Cow::Borrowed(&input[..input.len() - trailer.len()]));
    }
    let body = if input.starts_with(b"-----BEGIN") {
        pem_body(input)?
    } else if input.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=') || b.is_ascii_whitespace()) {
        input
    } else {
        return Ok(Cow::Borrowed(input));
    };
    decode_base64(body).map(Cow::Owned)
}

fn decode_base64(input: &[u8]) -> Result<Vec<u8>, SignError> {
    let compact = if input.iter().any(u8::is_ascii_whitespace) {
        Cow::Owned(input.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect::<Vec<_>>())
    } else {
        Cow::Borrowed(input)
    };
    base64::engine::general_purpose::STANDARD.decode(compact.as_ref()).map_err(|e| SignError::Malformed(format!("PKCS #12: base64: {e}")))
}

/// The base64 lines between the PEM markers.
fn pem_body(pem: &[u8]) -> Result<&[u8], SignError> {
    let text = std::str::from_utf8(pem).map_err(|_| bad("PEM file is not valid text"))?;
    let (_, envelope) = text.split_once("-----BEGIN ").ok_or_else(|| bad("PEM file has no BEGIN marker"))?;
    let (_, payload) = envelope.split_once('\n').ok_or_else(|| bad("PEM file has no END marker"))?;
    let (body, _) = payload.split_once("-----END ").ok_or_else(|| bad("PEM file has no END marker"))?;
    let body = body.as_bytes().trim_ascii();
    if body.is_empty() {
        return Err(bad("PEM file has an empty body"));
    }
    Ok(body)
}

/// Open a `.p12` / `.pfx` file. A wrong password is [`SignError::WrongPassword`].
pub fn open(bytes: &[u8], password: &str) -> Result<DigitalId, SignError> {
    let der = normalize(bytes)?;
    let pfx = Tlv::parse_all_ber(&der)
        .map_err(|e| match e {
            // Keep "not a PKCS #12 file" but carry the exact reason through.
            SignError::Malformed(why) => bad(&format!("not a PKCS #12 file: {why}")),
            e => e,
        })?
        .children()?;
    let auth_safe = pfx.get(1).ok_or_else(|| bad("authSafe"))?.children()?;
    if auth_safe.first().map(|o| o.oid()).transpose()?.as_deref() != Some(DATA) {
        return Err(SignError::Unsupported("public-key protected PKCS #12 files".into()));
    }
    let content = auth_safe.get(1).ok_or_else(|| bad("authSafe content"))?.inner()?.octets("authSafe")?;
    let mut budget = Budget(OPEN_BUDGET);
    if let Some(mac) = pfx.get(2) {
        check_mac(mac, &content, password, &mut budget)?;
    }
    let mut bags = SafeBags::default();
    for entry in Tlv::parse_all_ber(&content)?.children()? {
        let fields = entry.children()?;
        let kind = fields.first().ok_or_else(|| bad("ContentInfo"))?.oid()?;
        let body = fields.get(1).ok_or_else(|| bad("ContentInfo content"))?.inner()?;
        let contents = match kind.as_str() {
            DATA => body.octets("SafeContents")?,
            ENCRYPTED_DATA => {
                let plain = decrypt_safe(&body, password, &mut budget)?;
                bags.read(&plain, password, &mut budget)?;
                continue;
            }
            _ => continue,
        };
        bags.read(&contents, password, &mut budget)?;
    }
    bags.into_identity()
}

// Authenticate the joined OCTET STRING payload before processing any safe bags.
fn check_mac(mac: &Tlv<'_>, content: &[u8], password: &str, budget: &mut Budget) -> Result<(), SignError> {
    let fields = mac.children()?;
    let digest = fields.first().ok_or_else(|| bad("MacData"))?.children()?;
    let algorithm = digest.first().ok_or_else(|| bad("MAC algorithm"))?.children()?;
    let oid = algorithm.first().ok_or_else(|| bad("MAC algorithm"))?.oid()?;
    let alg = match DigestAlg::from_oid(&oid) {
        Some(alg @ (DigestAlg::Sha1 | DigestAlg::Sha224 | DigestAlg::Sha256 | DigestAlg::Sha384 | DigestAlg::Sha512)) => alg,
        _ => return Err(SignError::Unsupported(format!("MAC digest {oid}"))),
    };
    let expected = digest.get(1).ok_or_else(|| bad("MAC"))?.octets("MAC")?;
    let salt = fields.get(1).ok_or_else(|| bad("MAC salt"))?.octets("MAC salt")?;
    let rounds = if let Some(rounds) = fields.get(2) { rounds.u64()? } else { 1 };
    let size = alg.output_len();
    let rounds = budget.spend(alg, rounds, size)?;
    let key = pkcs12_kdf(alg, &bmp(password), &salt, 3, rounds, size);
    hmac(alg, &key, content, Some(&expected))?;
    Ok(())
}

fn decrypt_safe(body: &Tlv<'_>, password: &str, budget: &mut Budget) -> Result<Zeroizing<Vec<u8>>, SignError> {
    let fields = body.children()?;
    let info = fields.get(1).ok_or_else(|| bad("EncryptedContentInfo"))?.children()?;
    let algorithm = info.get(1).ok_or_else(|| bad("content encryption algorithm"))?;
    let content = info.get(2).ok_or_else(|| bad("encryptedContent"))?;
    if content.tag == tag::ctx_prim(0) {
        return pbe_decrypt(algorithm, password, content.value, budget);
    }
    if content.tag != tag::ctx(0) {
        return Err(bad("encryptedContent"));
    }
    let mut ciphertext = Vec::with_capacity(content.value.len());
    for segment in content.children()? {
        ciphertext.extend_from_slice(&segment.octets("encryptedContent")?);
    }
    pbe_decrypt(algorithm, password, &ciphertext, budget)
}

fn random(n: usize) -> Result<Vec<u8>, SignError> {
    let mut v = vec![0u8; n];
    getrandom::fill(&mut v).map_err(|e| SignError::Crypto(format!("no randomness: {e}")))?;
    Ok(v)
}

/// Write a digital ID as a `.p12` protected by `password`.
pub fn write(id: &DigitalId, password: &str) -> Result<Vec<u8>, SignError> {
    let attributes = identity_attributes(id);
    let mut certificates = Vec::with_capacity(id.chain.len() + 1);
    certificates.push(certificate_bag(&id.certificate, Some(&attributes)));
    certificates.extend(id.chain.iter().map(|cert| certificate_bag(cert, None)));
    let cert_contents = der_sequence(&certificates);
    let cert_data = EncryptedSafe::encrypt(&cert_contents, password)?;
    let ciphertext = der::tlv(tag::ctx_prim(0), &cert_data.ciphertext);
    let cert_info = der::seq(&[&der::oid(DATA), &cert_data.algorithm, &ciphertext]);
    let encrypted = der::seq(&[&der::int(0), &cert_info]);

    let key = EncryptedSafe::encrypt(id.key.pkcs8(), password)?;
    let encrypted_key = der::seq(&[&key.algorithm, &der::octets(&key.ciphertext)]);
    let key_bag = safe_bag(SHROUDED_KEY_BAG, &encrypted_key, Some(&attributes));
    let keys = der::seq(&[&key_bag]);
    let contents = der::seq(&[&pfx_content(ENCRYPTED_DATA, &encrypted), &pfx_content(DATA, &der::octets(&keys))]);
    let salt = random(16)?;
    let digest = DigestAlg::Sha256;
    let mac_key = pkcs12_kdf(digest, &bmp(password), &salt, 3, WRITE_ROUNDS, digest.output_len());
    let mac = hmac(digest, &mac_key, &contents, None)?;
    let mac_info = der::seq(&[&digest.algorithm(), &der::octets(&mac)]);
    let mac_data = der::seq(&[&mac_info, &der::octets(&salt), &der::int(u64::from(WRITE_ROUNDS))]);
    Ok(der::seq(&[&der::int(3), &pfx_content(DATA, &der::octets(&contents)), &mac_data]))
}

struct EncryptedSafe {
    algorithm: Vec<u8>,
    ciphertext: Vec<u8>,
}

impl EncryptedSafe {
    fn encrypt(plain: &[u8], password: &str) -> Result<Self, SignError> {
        let salt = random(16)?;
        let iv = random(16)?;
        let mut key = Zeroizing::new([0; 32]);
        pbkdf2(DigestAlg::Sha256, password.as_bytes(), &salt, WRITE_ROUNDS, key.as_mut())?;
        let cipher = cbc::Encryptor::<aes::Aes256>::new_from_slices(key.as_ref(), &iv).map_err(|_| SignError::Crypto("AES".into()))?;
        let ciphertext = cipher.encrypt_padded_vec::<Pkcs7>(plain);
        let prf = der::algorithm(HMAC_SHA256, Some(&der::null()));
        let key_parameters = der::seq(&[&der::octets(&salt), &der::int(u64::from(WRITE_ROUNDS)), &prf]);
        let derivation = der::algorithm(PBKDF2, Some(&key_parameters));
        let encryption = der::algorithm(AES256_CBC, Some(&der::octets(&iv)));
        let algorithm = der::algorithm(PBES2, Some(&der::seq(&[&derivation, &encryption])));
        Ok(Self { algorithm, ciphertext })
    }
}

fn pfx_content(oid: &str, value: &[u8]) -> Vec<u8> {
    der::seq(&[&der::oid(oid), &der::explicit(0, value)])
}

fn der_sequence(encoded: &[Vec<u8>]) -> Vec<u8> {
    der::seq(&encoded.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

fn safe_bag(oid: &str, value: &[u8], attributes: Option<&[u8]>) -> Vec<u8> {
    let oid = der::oid(oid);
    let value = der::explicit(0, value);
    match attributes {
        Some(attributes) => der::seq(&[&oid, &value, attributes]),
        None => der::seq(&[&oid, &value]),
    }
}

fn certificate_bag(cert: &Certificate, attributes: Option<&[u8]>) -> Vec<u8> {
    let value = pfx_content(X509_CERT, &der::octets(&cert.raw));
    safe_bag(CERT_BAG, &value, attributes)
}

fn identity_attributes(id: &DigitalId) -> Vec<u8> {
    fn attribute(oid: &str, value: &[u8]) -> Vec<u8> {
        der::seq(&[&der::oid(oid), &der::set_of(&[value])])
    }
    let local = DigestAlg::Sha1.digest(&[&id.certificate.raw]);
    let key_id = attribute(LOCAL_KEY_ID, &der::octets(&local));
    if let Some(name) = &id.friendly_name {
        let utf16: Vec<_> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        der::set_of(&[&key_id, &attribute(FRIENDLY_NAME, &der::tlv(tag::BMP_STRING, &utf16))])
    } else {
        der::set_of(&[&key_id])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pfx_round_trip_keeps_the_identity_and_attributes() {
        let mut identity = open(include_bytes!("../tests/data/ec-p256.p12"), "test").unwrap();
        identity.friendly_name = Some("Signature 名".into());
        let encoded = write(&identity, "rewritten test identity").unwrap();
        let decoded = open(&encoded, "rewritten test identity").unwrap();
        assert_eq!(decoded.certificate.raw, identity.certificate.raw);
        assert_eq!(decoded.key.public_key(), identity.key.public_key());
        assert_eq!(decoded.friendly_name, identity.friendly_name);
        assert_eq!(decoded.chain.len(), identity.chain.len());
    }

    #[test]
    fn transport_whitespace_preserves_whitespace_inside_the_envelope() {
        let envelope = b"\x30\x03\x02\x01\t";
        assert_eq!(normalize(envelope).unwrap().as_ref(), envelope);
        let mut padded = b" \r\n".to_vec();
        padded.extend_from_slice(envelope);
        padded.extend_from_slice(b"\r\n\t");
        assert_eq!(normalize(&padded).unwrap().as_ref(), envelope);
        let armoured = format!("-----BEGIN PKCS12-----\r\n{}\r\n-----END PKCS12-----", base64::engine::general_purpose::STANDARD.encode(envelope));
        assert_eq!(normalize(armoured.as_bytes()).unwrap().as_ref(), envelope);
    }

    #[test]
    fn legacy_multi_block_derivation_matches_independent_vector() {
        let salt = [0, 1, 2, 3, 4, 5, 6, 7];
        let key = pkcs12_kdf(DigestAlg::Sha256, &bmp("🐈rust"), &salt, 3, 11, 65);
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "da823c226f24c47ffb22a5ba5ed186e4057fa95e67c8f27631f5c6469d4808e41369d1d491e0bcea7a339a3be92d96492d842db1ada8a24b515c79128e12d670d9"
        );
    }

    #[test]
    fn one_budget_covers_every_derivation_in_a_file() {
        let mut budget = Budget(OPEN_BUDGET);
        // What a file from `write` needs: the MAC and two PBKDF2 derivations.
        for _ in 0..3 {
            assert_eq!(budget.spend(DigestAlg::Sha256, WRITE_ROUNDS.into(), 32).ok(), Some(WRITE_ROUNDS));
        }
        // Six million rounds fit once, but not twice.
        assert!(budget.spend(DigestAlg::Sha256, 6_000_000, 32).is_ok());
        assert!(budget.spend(DigestAlg::Sha256, 6_000_000, 32).is_err());
        // Each output block repeats the rounds: 24 bytes of SHA-1 are two blocks.
        let mut budget = Budget(OPEN_BUDGET);
        assert!(budget.spend(DigestAlg::Sha1, 6_000_000, 24).is_err());
        // Zero rounds still hashes once.
        assert_eq!(budget.spend(DigestAlg::Sha1, 0, 20).ok(), Some(0));
        assert_eq!(budget.0, OPEN_BUDGET - 1);
    }

    #[test]
    fn key_and_kdf_buffers_are_zeroizing() {
        let key = PrivateKey::generate_p256().unwrap();
        let _: &Zeroizing<Vec<u8>> = &key.pkcs8;
        let pw: Zeroizing<Vec<u8>> = bmp("secret12");
        assert_eq!(&*pw, &[0, b's', 0, b'e', 0, b'c', 0, b'r', 0, b'e', 0, b't', 0, b'1', 0, b'2', 0, 0]);
        let kdf: Zeroizing<Vec<u8>> = pkcs12_kdf(DigestAlg::Sha256, &pw, &[1, 2, 3, 4], 1, 1, 32);
        assert_eq!(kdf.len(), 32);
        let mut derived: Zeroizing<[u8; 32]> = Zeroizing::new([0; 32]);
        pbkdf2(DigestAlg::Sha256, b"secret12", &[1, 2, 3, 4], 1, derived.as_mut()).unwrap();
        assert_eq!(derived.len(), 32);
    }
}
