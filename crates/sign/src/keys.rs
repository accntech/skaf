//! Digests, public keys (verification everywhere) and private keys (signing).
//!
//! Verification uses RustCrypto. RSA private-key operations use `aws-lc-rs` on native targets
//! (constant-time; ADR-0009: the `rsa` crate is never used for private keys there). ECDSA
//! signing uses RustCrypto with deterministic nonces (RFC 6979).

use std::borrow::Cow;

use p256::ecdsa::signature::hazmat::PrehashSigner;
use zeroize::Zeroizing;

use crate::SignError;
use crate::der::{self, Tlv, tag};

pub mod oid {
    pub const SHA1: &str = "1.3.14.3.2.26";
    pub const SHA224: &str = "2.16.840.1.101.3.4.2.4";
    pub const SHA256: &str = "2.16.840.1.101.3.4.2.1";
    pub const SHA384: &str = "2.16.840.1.101.3.4.2.2";
    pub const SHA512: &str = "2.16.840.1.101.3.4.2.3";
    pub const SHA512_224: &str = "2.16.840.1.101.3.4.2.5";
    pub const SHA512_256: &str = "2.16.840.1.101.3.4.2.6";
    pub const SHA3_224: &str = "2.16.840.1.101.3.4.2.7";
    pub const SHA3_256: &str = "2.16.840.1.101.3.4.2.8";
    pub const SHA3_384: &str = "2.16.840.1.101.3.4.2.9";
    pub const SHA3_512: &str = "2.16.840.1.101.3.4.2.10";
    pub const RIPEMD160: &str = "1.3.36.3.2.1";
    pub const RSA: &str = "1.2.840.113549.1.1.1";
    pub const RSA_PSS: &str = "1.2.840.113549.1.1.10";
    pub const MGF1: &str = "1.2.840.113549.1.1.8";
    pub const EC: &str = "1.2.840.10045.2.1";
    pub const P256: &str = "1.2.840.10045.3.1.7";
    pub const P384: &str = "1.3.132.0.34";
    pub const P521: &str = "1.3.132.0.35";
    pub const BRAINPOOL_P256: &str = "1.3.36.3.3.2.8.1.1.7";
    pub const BRAINPOOL_P384: &str = "1.3.36.3.3.2.8.1.1.11";
    pub const BRAINPOOL_P512: &str = "1.3.36.3.3.2.8.1.1.13";
    pub const ED25519: &str = "1.3.101.112";
}

/// Message digests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DigestAlg {
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Sha512_224,
    Sha512_256,
    Sha3_224,
    Sha3_256,
    Sha3_384,
    Sha3_512,
    Ripemd160,
}

const DIGESTS: [(&str, &str, usize); 12] = [
    (oid::SHA1, "SHA-1", 20),
    (oid::SHA224, "SHA-224", 28),
    (oid::SHA256, "SHA-256", 32),
    (oid::SHA384, "SHA-384", 48),
    (oid::SHA512, "SHA-512", 64),
    (oid::SHA512_224, "SHA-512/224", 28),
    (oid::SHA512_256, "SHA-512/256", 32),
    (oid::SHA3_224, "SHA3-224", 28),
    (oid::SHA3_256, "SHA3-256", 32),
    (oid::SHA3_384, "SHA3-384", 48),
    (oid::SHA3_512, "SHA3-512", 64),
    (oid::RIPEMD160, "RIPEMD-160", 20),
];

impl DigestAlg {
    /// Every digest, for tables.
    pub const ALL: [DigestAlg; 12] = [
        DigestAlg::Sha1,
        DigestAlg::Sha224,
        DigestAlg::Sha256,
        DigestAlg::Sha384,
        DigestAlg::Sha512,
        DigestAlg::Sha512_224,
        DigestAlg::Sha512_256,
        DigestAlg::Sha3_224,
        DigestAlg::Sha3_256,
        DigestAlg::Sha3_384,
        DigestAlg::Sha3_512,
        DigestAlg::Ripemd160,
    ];

    pub fn from_oid(value: &str) -> Option<Self> {
        DIGESTS.iter().position(|digest| digest.0 == value).and_then(|i| Self::ALL.get(i).copied())
    }

    pub fn oid(self) -> &'static str {
        DIGESTS[self as usize].0
    }

    pub fn name(self) -> &'static str {
        DIGESTS[self as usize].1
    }

    /// The digest of the concatenation of `parts`.
    pub fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        shared_digest(self).digest(parts)
    }

    /// What to tell the user when a signature that still validates uses this digest, or `None`
    /// for one that is fine. Old documents carry SHA-1 and RIPEMD-160, so they validate, but a
    /// signature panel that showed them like a SHA-256 one would overstate what they prove.
    pub fn weakness(self) -> Option<&'static str> {
        match self {
            DigestAlg::Sha1 => Some(
                "This signature uses SHA-1, a weak hash algorithm: collisions in it have been demonstrated. It still validates because many documents signed years ago use it, but it should not be relied on.",
            ),
            DigestAlg::Ripemd160 => Some(
                "This signature uses RIPEMD-160, a legacy 160-bit hash algorithm that is no longer recommended for signatures. It still validates, but it should not be relied on.",
            ),
            _ => None,
        }
    }

    /// The digest length in bytes.
    pub fn output_len(self) -> usize {
        DIGESTS[self as usize].2
    }

    /// The `AlgorithmIdentifier` (no parameters, as RFC 5754 recommends).
    pub fn algorithm(self) -> Vec<u8> {
        der::algorithm(self.oid(), None)
    }
}

/// RSASSA-PSS parameters (RFC 4055 §3.1) besides the message digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PssParams {
    /// The MGF1 hash.
    pub mgf: DigestAlg,
    /// The declared salt length; `None` recovers it from the signature.
    pub salt_len: Option<usize>,
}

/// How a signature value is computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    RsaPkcs1,
    RsaPss(PssParams),
    /// ECDSA over a digest, the signature DER or plain `r ‖ s`.
    Ecdsa,
    /// EdDSA over the message itself (RFC 8419), not over a digest.
    Ed25519,
}

/// Signature algorithm OIDs that name both the scheme and the digest.
const SIGNATURE_OIDS: &[(&str, Scheme, DigestAlg)] = &[
    ("1.2.840.113549.1.1.5", Scheme::RsaPkcs1, DigestAlg::Sha1),
    ("1.2.840.113549.1.1.14", Scheme::RsaPkcs1, DigestAlg::Sha224),
    ("1.2.840.113549.1.1.11", Scheme::RsaPkcs1, DigestAlg::Sha256),
    ("1.2.840.113549.1.1.12", Scheme::RsaPkcs1, DigestAlg::Sha384),
    ("1.2.840.113549.1.1.13", Scheme::RsaPkcs1, DigestAlg::Sha512),
    ("1.2.840.113549.1.1.15", Scheme::RsaPkcs1, DigestAlg::Sha512_224),
    ("1.2.840.113549.1.1.16", Scheme::RsaPkcs1, DigestAlg::Sha512_256),
    ("2.16.840.1.101.3.4.3.13", Scheme::RsaPkcs1, DigestAlg::Sha3_224),
    ("2.16.840.1.101.3.4.3.14", Scheme::RsaPkcs1, DigestAlg::Sha3_256),
    ("2.16.840.1.101.3.4.3.15", Scheme::RsaPkcs1, DigestAlg::Sha3_384),
    ("2.16.840.1.101.3.4.3.16", Scheme::RsaPkcs1, DigestAlg::Sha3_512),
    ("1.3.36.3.3.1.2", Scheme::RsaPkcs1, DigestAlg::Ripemd160),
    ("1.2.840.10045.4.1", Scheme::Ecdsa, DigestAlg::Sha1),
    ("1.2.840.10045.4.3.1", Scheme::Ecdsa, DigestAlg::Sha224),
    ("1.2.840.10045.4.3.2", Scheme::Ecdsa, DigestAlg::Sha256),
    ("1.2.840.10045.4.3.3", Scheme::Ecdsa, DigestAlg::Sha384),
    ("1.2.840.10045.4.3.4", Scheme::Ecdsa, DigestAlg::Sha512),
    ("2.16.840.1.101.3.4.3.9", Scheme::Ecdsa, DigestAlg::Sha3_224),
    ("2.16.840.1.101.3.4.3.10", Scheme::Ecdsa, DigestAlg::Sha3_256),
    ("2.16.840.1.101.3.4.3.11", Scheme::Ecdsa, DigestAlg::Sha3_384),
    ("2.16.840.1.101.3.4.3.12", Scheme::Ecdsa, DigestAlg::Sha3_512),
    // BSI TR-03111 "plain" ECDSA (r ‖ s), as German signature cards write it.
    ("0.4.0.127.0.7.1.1.4.1.1", Scheme::Ecdsa, DigestAlg::Sha1),
    ("0.4.0.127.0.7.1.1.4.1.2", Scheme::Ecdsa, DigestAlg::Sha224),
    ("0.4.0.127.0.7.1.1.4.1.3", Scheme::Ecdsa, DigestAlg::Sha256),
    ("0.4.0.127.0.7.1.1.4.1.4", Scheme::Ecdsa, DigestAlg::Sha384),
    ("0.4.0.127.0.7.1.1.4.1.5", Scheme::Ecdsa, DigestAlg::Sha512),
    ("0.4.0.127.0.7.1.1.4.1.6", Scheme::Ecdsa, DigestAlg::Ripemd160),
];

/// A signature `AlgorithmIdentifier`: the scheme and, when the identifier names one, the digest.
pub fn signature_algorithm(alg: &Tlv<'_>) -> Result<(Scheme, Option<DigestAlg>), SignError> {
    let fields = alg.children()?;
    let (identifier, params) = fields.split_first().ok_or_else(|| SignError::Malformed("empty algorithm".into()))?;
    let identifier = identifier.oid()?;
    let scheme = match identifier.as_str() {
        oid::RSA => Scheme::RsaPkcs1,
        oid::EC => Scheme::Ecdsa,
        oid::ED25519 => Scheme::Ed25519,
        oid::RSA_PSS => {
            let (digest, pss) = pss_params(params.first())?;
            return Ok((Scheme::RsaPss(pss), Some(digest)));
        }
        code => {
            let Some(&(_, scheme, digest)) = SIGNATURE_OIDS.iter().find(|entry| entry.0 == code) else {
                return Err(SignError::Unsupported(format!("signature algorithm {code}")));
            };
            return Ok((scheme, Some(digest)));
        }
    };
    Ok((scheme, None))
}

/// `RSASSA-PSS-params` (RFC 4055): `[0]` hash (default SHA-1), `[1]` mask generation function
/// (default MGF1 with SHA-1), `[2]` salt length (default 20). Absent parameters mean the defaults.
fn pss_params(params: Option<&Tlv<'_>>) -> Result<(DigestAlg, PssParams), SignError> {
    let mut digest = DigestAlg::Sha1;
    let mut mask_digest = DigestAlg::Sha1;
    let mut salt_length = 20;
    if let Some(params) = params.filter(|value| value.tag == tag::SEQUENCE) {
        let mut seen = [false; 4];
        for field in params.children()? {
            let index = field.tag.wrapping_sub(tag::ctx(0)) as usize;
            let Some(seen) = seen.get_mut(index) else { continue };
            if std::mem::replace(seen, true) {
                return Err(SignError::Malformed("duplicate PSS parameters".into()));
            }
            let inner = field.inner()?;
            match index {
                0 => digest = pss_hash(&inner)?,
                1 => mask_digest = pss_mask_hash(&inner)?,
                2 => salt_length = usize::try_from(inner.u64()?).map_err(|_| SignError::Malformed("PSS salt length".into()))?,
                _ if inner.u64()? != 1 => return Err(SignError::Unsupported("PSS trailer field other than 1".into())),
                _ => {}
            }
        }
    }
    let params = PssParams { mgf: mask_digest, salt_len: Some(salt_length) };
    Ok((digest, params))
}

fn pss_hash(algorithm: &Tlv<'_>) -> Result<DigestAlg, SignError> {
    let fields = algorithm.children()?;
    let oid = fields.first().ok_or_else(|| SignError::Malformed("PSS hash".into()))?.oid()?;
    DigestAlg::from_oid(&oid).ok_or_else(|| SignError::Unsupported(format!("digest {oid}")))
}

fn pss_mask_hash(algorithm: &Tlv<'_>) -> Result<DigestAlg, SignError> {
    let fields = algorithm.children()?;
    if fields.first().map(Tlv::oid).transpose()?.as_deref() != Some(oid::MGF1) {
        return Err(SignError::Unsupported("PSS mask generation function other than MGF1".into()));
    }
    pss_hash(fields.get(1).ok_or_else(|| SignError::Malformed("MGF1 hash".into()))?)
}

/// The length in bits of the RSA modulus `n` (big-endian; leading zero bytes don't count).
fn rsa_bits(n: &[u8]) -> usize {
    let mut bytes = n.iter();
    let Some(first) = bytes.find(|&&byte| byte != 0) else {
        return 0;
    };
    bytes.len() * 8 + (u8::BITS - first.leading_zeros()) as usize
}

/// A public key from a `SubjectPublicKeyInfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicKey {
    Rsa {
        n: Vec<u8>,
        e: Vec<u8>,
    },
    P256(Vec<u8>),
    P384(Vec<u8>),
    /// Verification only (no signing).
    P521(Vec<u8>),
    BrainpoolP256(Vec<u8>),
    BrainpoolP384(Vec<u8>),
    BrainpoolP512(Vec<u8>),
    /// The 32-byte public key (RFC 8032). Signs the message itself, see [`Scheme::Ed25519`].
    Ed25519(Vec<u8>),
    /// A key algorithm or curve Baya PDF can't check signatures with. The certificate still
    /// parses (so its name and dates show); verifying with it gives [`SignError::Unsupported`].
    Unsupported {
        what: String,
        spki: Vec<u8>,
    },
}

/// The private key a platform key store (the Windows certificate store, through CNG) must
/// hold to sign for a certificate, see [`PublicKey::store_signing_key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreKey {
    Rsa,
    /// ECDSA with a key of this many bits.
    Ecdsa(u32),
}

// Both representations carry the same fields. Maintain one exhaustive mapping for
// moving a parsed key in and copying an owned verification key out.
macro_rules! translate_key {
    ($key:expr, $source:ident, $dest:ident) => {
        match $key {
            $source::Rsa { n, e } => $dest::Rsa { n, e },
            $source::P256(p) => $dest::P256(p),
            $source::P384(p) => $dest::P384(p),
            $source::P521(p) => $dest::P521(p),
            $source::BrainpoolP256(p) => $dest::BrainpoolP256(p),
            $source::BrainpoolP384(p) => $dest::BrainpoolP384(p),
            $source::BrainpoolP512(p) => $dest::BrainpoolP512(p),
            $source::Ed25519(p) => $dest::Ed25519(p),
            $source::Unsupported { what, spki } => $dest::Unsupported { what, spki },
        }
    };
}

impl PublicKey {
    /// The `subjectPublicKey` BIT STRING contents — what OCSP's `issuerKeyHash` covers
    /// (RFC 6960 §4.1.1). RSA keys are re-encoded; EC points are the stored bytes.
    pub fn key_bits(&self) -> Vec<u8> {
        self.key_material().into_owned()
    }

    pub(crate) fn key_material(&self) -> Cow<'_, [u8]> {
        match self {
            Self::Rsa { n, e } => Cow::Owned(der::seq(&[&der::uint(n), &der::uint(e)])),
            Self::P256(bytes)
            | Self::P384(bytes)
            | Self::P521(bytes)
            | Self::BrainpoolP256(bytes)
            | Self::BrainpoolP384(bytes)
            | Self::BrainpoolP512(bytes)
            | Self::Ed25519(bytes) => Cow::Borrowed(bytes),
            Self::Unsupported { spki, .. } => {
                let material = Tlv::parse(spki)
                    .ok()
                    .and_then(|(element, _)| element.children().ok())
                    .and_then(|fields| fields.get(1).copied()?.bits().ok())
                    .unwrap_or_default();
                Cow::Borrowed(material)
            }
        }
    }

    pub fn from_spki(spki: &Tlv<'_>) -> Result<PublicKey, SignError> {
        craft_pkcs7::keys::PublicKey::from_spki(spki).map(Self::from_shared).map_err(crate::der::app_error)
    }

    pub(crate) fn from_shared(key: craft_pkcs7::keys::PublicKey) -> Self {
        use craft_pkcs7::PublicKey as Shared;
        translate_key!(key, Shared, PublicKey)
    }

    /// The `SubjectPublicKeyInfo` encoding.
    pub fn spki(&self) -> Vec<u8> {
        let ec = |curve, point| {
            let algorithm = der::seq(&[&der::oid(oid::EC), &der::oid(curve)]);
            der::seq(&[&algorithm, &der::bit_string(point)])
        };
        match self {
            Self::Rsa { n, e } => {
                let algorithm = der::algorithm(oid::RSA, Some(&der::null()));
                let rsa = der::seq(&[&der::uint(n), &der::uint(e)]);
                der::seq(&[&algorithm, &der::bit_string(&rsa)])
            }
            Self::P256(point) => ec(oid::P256, point),
            Self::P384(point) => ec(oid::P384, point),
            Self::P521(point) => ec(oid::P521, point),
            Self::BrainpoolP256(point) => ec(oid::BRAINPOOL_P256, point),
            Self::BrainpoolP384(point) => ec(oid::BRAINPOOL_P384, point),
            Self::BrainpoolP512(point) => ec(oid::BRAINPOOL_P512, point),
            Self::Ed25519(point) => der::seq(&[&der::algorithm(oid::ED25519, None), &der::bit_string(point)]),
            Self::Unsupported { spki, .. } => spki.clone(),
        }
    }

    /// "RSA 2048-bit", "ECDSA P-256"…
    pub fn describe(&self) -> String {
        let label = match self {
            Self::Rsa { n, .. } => return format!("RSA {}-bit", rsa_bits(n)),
            Self::Unsupported { what, .. } => return format!("unsupported ({what})"),
            Self::P256(_) => "ECDSA P-256",
            Self::P384(_) => "ECDSA P-384",
            Self::P521(_) => "ECDSA P-521",
            Self::BrainpoolP256(_) => "ECDSA brainpoolP256r1",
            Self::BrainpoolP384(_) => "ECDSA brainpoolP384r1",
            Self::BrainpoolP512(_) => "ECDSA brainpoolP512r1",
            Self::Ed25519(_) => "Ed25519",
        };
        label.to_owned()
    }

    // The two decisions below are what `windows.rs` asks of a key. They live here, with every
    // variant named and no `_` arm, so that a new variant fails to compile on every platform
    // rather than only in the Windows-only module (#386 added six and broke the Windows build).

    /// The key a platform key store must hold to sign for this public key, or `None` when
    /// Baya PDF doesn't sign with this kind of key (it only verifies P-521, brainpool and
    /// Ed25519 signatures), so the store's identity is skipped.
    pub fn store_signing_key(&self) -> Option<StoreKey> {
        match self {
            PublicKey::Rsa { .. } => Some(StoreKey::Rsa),
            PublicKey::P256(_) => Some(StoreKey::Ecdsa(256)),
            PublicKey::P384(_) => Some(StoreKey::Ecdsa(384)),
            PublicKey::P521(_)
            | PublicKey::BrainpoolP256(_)
            | PublicKey::BrainpoolP384(_)
            | PublicKey::BrainpoolP512(_)
            | PublicKey::Ed25519(_)
            | PublicKey::Unsupported { .. } => None,
        }
    }

    /// A key store's signature as a CMS signature carries it: RSA unchanged, ECDSA's fixed-size
    /// `r ‖ s` (what CNG returns) as a DER `ECDSA-Sig-Value`. Keys [`Self::store_signing_key`]
    /// rejects give [`SignError::Unsupported`].
    pub fn store_signature_der(&self, raw: &[u8]) -> Result<Vec<u8>, SignError> {
        match self.store_signing_key() {
            Some(StoreKey::Rsa) => Ok(raw.to_vec()),
            Some(StoreKey::Ecdsa(256)) => {
                encode_store_signature(256, p256::ecdsa::Signature::from_slice(raw), |sig| sig.to_der().as_bytes().to_vec())
            }
            Some(StoreKey::Ecdsa(384)) => {
                encode_store_signature(384, p384::ecdsa::Signature::from_slice(raw), |sig| sig.to_der().as_bytes().to_vec())
            }
            _ => Err(SignError::Unsupported(format!("signing with {} keys", self.describe()))),
        }
    }

    /// Check `sig` over a message whose digest (with `alg`) is `digest`. Encodings are read
    /// leniently by the existing shared `craft-pkcs7` verifier; the cryptographic check never is.
    /// `Err(Unsupported)` means "can't tell", as opposed to `Ok(false)`: "doesn't match".
    pub fn verify(&self, scheme: Scheme, alg: DigestAlg, digest: &[u8], sig: &[u8]) -> Result<bool, SignError> {
        self.verify_noting(scheme, alg, digest, sig, &mut Vec::new())
    }

    /// [`PublicKey::verify`], noting in `notes` each encoding irregularity it tolerated, and a key
    /// too small to rely on ([`PublicKey::weakness`]). Only meaningful when it returns `Ok(true)`:
    /// a signature that doesn't verify may leave notes about how far it got.
    pub fn verify_noting(&self, scheme: Scheme, alg: DigestAlg, digest: &[u8], sig: &[u8], notes: &mut Vec<&'static str>) -> Result<bool, SignError> {
        self.shared_key().verify_noting(shared_scheme(scheme), shared_digest(alg), digest, sig, notes).map_err(crate::der::app_error)
    }

    /// What to tell the user when a signature that still validates was made with this key, or
    /// `None` for one that is fine, as [`DigestAlg::weakness`] does for hashes.
    pub fn weakness(&self) -> Option<&'static str> {
        let Self::Rsa { n, .. } = self else {
            return None;
        };
        (rsa_bits(n)<2048).then_some("This signature uses an RSA key shorter than 2048 bits, which is no longer considered strong enough for signatures. It still validates, but it should not be relied on.")
    }

    /// Translate representation only; trust decisions and platform signing stay in Baya PDF.
    fn shared_key(&self) -> craft_pkcs7::PublicKey {
        use craft_pkcs7::PublicKey as Shared;
        translate_key!(self.clone(), PublicKey, Shared)
    }

    /// Check `sig` over `msg` itself, for the schemes that don't sign a digest (Ed25519,
    /// RFC 8419: with signed attributes, the message is their DER encoding).
    pub fn verify_message(&self, scheme: Scheme, msg: &[u8], sig: &[u8]) -> Result<bool, SignError> {
        self.shared_key().verify_message(shared_scheme(scheme), msg, sig).map_err(crate::der::app_error)
    }
}

// Equal variant names carry no promise about the external enum's discriminants.
macro_rules! digest_bridge {
    ($($name:ident),+ $(,)?) => {
        pub(crate) fn shared_digest(algorithm:DigestAlg) -> craft_pkcs7::DigestAlg {
            match algorithm { $(DigestAlg::$name => craft_pkcs7::DigestAlg::$name,)+ }
        }

        impl From<craft_pkcs7::DigestAlg> for DigestAlg {
            fn from(algorithm:craft_pkcs7::DigestAlg) -> Self {
                match algorithm { $(craft_pkcs7::DigestAlg::$name => Self::$name,)+ }
            }
        }
    };
}

digest_bridge!(Sha1, Sha224, Sha256, Sha384, Sha512, Sha512_224, Sha512_256, Sha3_224, Sha3_256, Sha3_384, Sha3_512, Ripemd160);

fn encode_store_signature<S, E: std::fmt::Display>(
    bits: u32,
    signature: Result<S, E>,
    encode: impl FnOnce(S) -> Vec<u8>,
) -> Result<Vec<u8>, SignError> {
    signature.map(encode).map_err(|error| SignError::Crypto(format!("the key store returned an invalid P-{bits} signature: {error}")))
}

fn shared_scheme(scheme: Scheme) -> craft_pkcs7::keys::Scheme {
    use craft_pkcs7::keys::{PssParams as Params, Scheme as Shared};
    match scheme {
        Scheme::RsaPkcs1 => Shared::RsaPkcs1,
        Scheme::RsaPss(params) => Shared::RsaPss(Params { mgf: shared_digest(params.mgf), salt_len: params.salt_len }),
        Scheme::Ecdsa => Shared::Ecdsa,
        Scheme::Ed25519 => Shared::Ed25519,
    }
}

enum Inner {
    #[cfg(not(target_arch = "wasm32"))]
    Rsa(aws_lc_rs::signature::RsaKeyPair),
    #[cfg(target_arch = "wasm32")]
    Rsa,
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
    /// A key held elsewhere (the macOS Keychain, a token) that signs on request.
    External(std::sync::Arc<dyn ExternalKey>),
}

/// A private key Baya PDF can't read, only ask to sign (OS key stores, tokens).
pub trait ExternalKey: Send + Sync {
    /// Sign `msg`, hashing it with `alg` (PKCS #1 v1.5 for RSA, DER-encoded ECDSA).
    fn sign(&self, alg: DigestAlg, msg: &[u8]) -> Result<Vec<u8>, SignError>;
}

/// A private key that can sign.
pub struct PrivateKey {
    inner: Inner,
    public: PublicKey,
    /// The PKCS#8 `PrivateKeyInfo` it came from (to write it back into a PKCS#12 file).
    pub(crate) pkcs8: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PrivateKey({})", self.public.describe())
    }
}

impl PrivateKey {
    /// A key held outside Baya PDF's memory (its public half is `public`). It can't be
    /// exported to a PKCS #12 file.
    pub fn external(public: PublicKey, key: std::sync::Arc<dyn ExternalKey>) -> PrivateKey {
        PrivateKey { inner: Inner::External(key), public, pkcs8: Zeroizing::new(Vec::new()) }
    }

    /// Whether the key lives outside the app (and so can't be exported).
    pub fn is_external(&self) -> bool {
        matches!(self.inner, Inner::External(_))
    }

    /// From a PKCS#8 `PrivateKeyInfo`.
    pub fn from_pkcs8(info: &[u8]) -> Result<PrivateKey, SignError> {
        let components = Tlv::parse_all(info)?.children()?;
        let [_, algorithm, bytes, ..] = components.as_slice() else { return Err(SignError::Malformed("PrivateKeyInfo".into())) };
        let algorithm = algorithm.children()?;
        let code = algorithm.first().ok_or_else(|| SignError::Malformed("key algorithm".into()))?.oid()?;
        let bytes = bytes.expect(tag::OCTET_STRING, "private key")?.value;
        let (inner, public) = match code.as_str() {
            oid::RSA => {
                let components = Tlv::parse_all(bytes)?.children()?;
                let [_, n, e, ..] = components.as_slice() else { return Err(SignError::Malformed("RSAPrivateKey".into())) };
                #[cfg(not(target_arch = "wasm32"))]
                let inner = Inner::Rsa(
                    aws_lc_rs::signature::RsaKeyPair::from_pkcs8(info)
                        .or_else(|_| aws_lc_rs::signature::RsaKeyPair::from_der(bytes))
                        .map_err(|e| SignError::Malformed(format!("RSA private key: {e}")))?,
                );
                #[cfg(target_arch = "wasm32")]
                let inner = Inner::Rsa;
                (inner, PublicKey::Rsa { n: n.uint_bytes().to_vec(), e: e.uint_bytes().to_vec() })
            }
            oid::EC => read_ec_private(bytes, algorithm.get(1))?,
            other => return Err(SignError::Unsupported(format!("private key algorithm {other}"))),
        };
        Ok(Self { inner, public, pkcs8: Zeroizing::new(info.to_vec()) })
    }

    /// A new RSA key (Acrobat's default for a self-signed digital ID is 2048-bit RSA).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn generate_rsa(bits: usize) -> Result<PrivateKey, SignError> {
        use aws_lc_rs::{encoding::AsDer, rsa::KeySize, signature::KeyPair};
        let size = match bits {
            2048 => KeySize::Rsa2048,
            3072 => KeySize::Rsa3072,
            4096 => KeySize::Rsa4096,
            _ => return Err(SignError::Unsupported(format!("{bits}-bit RSA keys"))),
        };
        let key = aws_lc_rs::signature::RsaKeyPair::generate(size).map_err(|_| SignError::Crypto("RSA key generation failed".into()))?;
        let raw = key.as_der().map_err(|_| SignError::Crypto("RSA key encoding failed".into()))?;
        let fields = Tlv::parse_all(key.public_key().as_ref())?.children()?;
        let [n, e] = fields.as_slice() else { return Err(SignError::Crypto("RSA public key encoding failed".into())) };
        let public = PublicKey::Rsa { n: n.uint_bytes().to_vec(), e: e.uint_bytes().to_vec() };
        Ok(Self { inner: Inner::Rsa(key), public, pkcs8: Zeroizing::new(raw.as_ref().to_vec()) })
    }

    /// RSA keys are generated only on native targets (ADR-0009).
    #[cfg(target_arch = "wasm32")]
    pub fn generate_rsa(_bits: usize) -> Result<PrivateKey, SignError> {
        Err(SignError::Unsupported("creating RSA keys in the browser (use a P-256 key)".into()))
    }

    /// A new P-256 key.
    pub fn generate_p256() -> Result<PrivateKey, SignError> {
        let mut secret = Zeroizing::new([0u8; 32]);
        let key = loop {
            getrandom::fill(secret.as_mut()).map_err(|error| SignError::Crypto(format!("no randomness: {error}")))?;
            if let Ok(key) = p256::ecdsa::SigningKey::from_slice(secret.as_ref()) {
                break key;
            }
        };
        let point = key.verifying_key().to_sec1_point(false);
        let bits = point.as_bytes();
        let parameters = der::oid(oid::P256);
        let algorithm = der::algorithm(oid::EC, Some(&parameters));
        let scalar = Zeroizing::new(der::octets(secret.as_ref()));
        let public_key = der::explicit(1, &der::bit_string(bits));
        let inner = Zeroizing::new(der::seq(&[&der::int(1), &scalar, &public_key]));
        let envelope = Zeroizing::new(der::octets(&inner));
        let pkcs8 = Zeroizing::new(der::seq(&[&der::int(0), &algorithm, &envelope]));
        Ok(Self { inner: Inner::P256(key), public: PublicKey::P256(bits.to_vec()), pkcs8 })
    }

    pub fn public_key(&self) -> &PublicKey {
        &self.public
    }

    pub fn pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    /// The signature `AlgorithmIdentifier` this key writes with `alg`.
    pub fn signature_algorithm(&self, alg: DigestAlg) -> Vec<u8> {
        let (scheme, fallback, parameters) = match self.public {
            PublicKey::Rsa { .. } => (Scheme::RsaPkcs1, "1.2.840.113549.1.1.11", Some(der::null())),
            _ => (Scheme::Ecdsa, "1.2.840.10045.4.3.2", None),
        };
        let identifier = SIGNATURE_OIDS.iter().find_map(|&(oid, method, digest)| ((method, digest) == (scheme, alg)).then_some(oid));
        der::algorithm(identifier.unwrap_or(fallback), parameters.as_deref())
    }

    /// The digest a signature with this key should use: SHA-256, or SHA-384 for P-384.
    pub fn preferred_digest(&self) -> DigestAlg {
        match self.public {
            PublicKey::P384(_) => DigestAlg::Sha384,
            _ => DigestAlg::Sha256,
        }
    }

    /// Sign `msg` (hashed with `alg`). New signatures never use SHA-1.
    pub fn sign(&self, alg: DigestAlg, msg: &[u8]) -> Result<Vec<u8>, SignError> {
        let _profile = SigningHash::try_from(alg)?;
        match &self.inner {
            #[cfg(not(target_arch = "wasm32"))]
            Inner::Rsa(key) => _profile.rsa_sign(key, msg),
            #[cfg(target_arch = "wasm32")]
            Inner::Rsa => Err(SignError::Unsupported("RSA signing in the browser".into())),
            Inner::P256(key) => ecdsa_signature(key, &alg.digest(&[msg]), |sig: p256::ecdsa::Signature| sig.to_der().as_bytes().to_vec()),
            Inner::P384(key) => ecdsa_signature(key, &alg.digest(&[msg]), |sig: p384::ecdsa::Signature| sig.to_der().as_bytes().to_vec()),
            Inner::External(key) => key.sign(alg, msg),
        }
    }
}

enum SigningHash {
    Sha256,
    Sha384,
    Sha512,
}

impl TryFrom<DigestAlg> for SigningHash {
    type Error = SignError;

    fn try_from(digest: DigestAlg) -> Result<Self, Self::Error> {
        match digest {
            DigestAlg::Sha256 => Ok(Self::Sha256),
            DigestAlg::Sha384 => Ok(Self::Sha384),
            DigestAlg::Sha512 => Ok(Self::Sha512),
            unsupported => Err(SignError::Unsupported(format!("{} for new signatures", unsupported.name()))),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SigningHash {
    fn rsa_sign(self, key: &aws_lc_rs::signature::RsaKeyPair, message: &[u8]) -> Result<Vec<u8>, SignError> {
        use aws_lc_rs::{rand::SystemRandom, signature};
        let padding = match self {
            Self::Sha256 => &signature::RSA_PKCS1_SHA256,
            Self::Sha384 => &signature::RSA_PKCS1_SHA384,
            Self::Sha512 => &signature::RSA_PKCS1_SHA512,
        };
        let mut signature = vec![0; key.public_modulus_len()];
        key.sign(padding, &SystemRandom::new(), message, &mut signature).map_err(|_| SignError::Crypto("RSA signing failed".into()))?;
        Ok(signature)
    }
}

fn ecdsa_signature<S>(key: &impl PrehashSigner<S>, digest: &[u8], encode: impl FnOnce(S) -> Vec<u8>) -> Result<Vec<u8>, SignError> {
    key.sign_prehash(digest).map(encode).map_err(|error| SignError::Crypto(error.to_string()))
}

fn read_ec_private(bytes: &[u8], curve: Option<&Tlv<'_>>) -> Result<(Inner, PublicKey), SignError> {
    let fields = Tlv::parse_all(bytes)?.children()?;
    let [_, secret, details @ ..] = fields.as_slice() else { return Err(SignError::Malformed("ECPrivateKey".into())) };
    let secret = secret.expect(tag::OCTET_STRING, "EC private key")?.value;
    let curve = match curve {
        Some(curve) => curve.oid()?,
        None => details
            .iter()
            .find(|field| field.tag == tag::ctx(0))
            .and_then(|field| field.inner().ok())
            .and_then(|field| field.oid().ok())
            .ok_or_else(|| SignError::Malformed("EC curve".into()))?,
    };
    match curve.as_str() {
        oid::P256 => {
            let key = p256::ecdsa::SigningKey::from_slice(secret).map_err(|_| SignError::Malformed("P-256 key".into()))?;
            let point = key.verifying_key().to_sec1_point(false);
            Ok((Inner::P256(key), PublicKey::P256(point.as_bytes().to_vec())))
        }
        oid::P384 => {
            let key = p384::ecdsa::SigningKey::from_slice(secret).map_err(|_| SignError::Malformed("P-384 key".into()))?;
            let point = key.verifying_key().to_sec1_point(false);
            Ok((Inner::P384(key), PublicKey::P384(point.as_bytes().to_vec())))
        }
        other => Err(SignError::Unsupported(format!("elliptic curve {other}"))),
    }
}

#[cfg(test)]
mod shared_verification_tests {
    use super::*;

    #[test]
    fn pss_requires_an_unambiguous_parameter_set() {
        let sha256 = der::explicit(0, &DigestAlg::Sha256.algorithm());
        let sha384 = der::explicit(0, &DigestAlg::Sha384.algorithm());
        let salt = der::explicit(2, &der::int(32));
        let trailer = der::explicit(3, &der::int(1));
        let algorithm = |params: &[&[u8]]| der::algorithm(oid::RSA_PSS, Some(&der::seq(params)));
        let good = algorithm(&[&sha256, &salt, &trailer]);
        let (scheme, digest) = signature_algorithm(&Tlv::parse_all(&good).unwrap()).unwrap();
        assert_eq!(scheme, Scheme::RsaPss(PssParams { mgf: DigestAlg::Sha1, salt_len: Some(32) }));
        assert_eq!(digest, Some(DigestAlg::Sha256));

        let duplicate = algorithm(&[&sha256, &sha384]);
        assert!(matches!(signature_algorithm(&Tlv::parse_all(&duplicate).unwrap()), Err(SignError::Malformed(_))));
        let bad_trailer = algorithm(&[&der::explicit(3, &der::int(2))]);
        assert!(matches!(signature_algorithm(&Tlv::parse_all(&bad_trailer).unwrap()), Err(SignError::Unsupported(_))));
    }

    #[test]
    fn adapters_preserve_all_hashes_and_pss_parameters() {
        for alg in DigestAlg::ALL {
            assert_eq!(shared_digest(alg).oid(), alg.oid());
            for salt_len in [None, Some(0), Some(20), Some(usize::MAX)] {
                assert_eq!(
                    shared_scheme(Scheme::RsaPss(PssParams { mgf: alg, salt_len })),
                    craft_pkcs7::keys::Scheme::RsaPss(craft_pkcs7::keys::PssParams { mgf: shared_digest(alg), salt_len }),
                );
            }
        }
    }

    #[test]
    fn adapter_keeps_unsupported_distinct_from_invalid() {
        let key = PublicKey::Unsupported { what: "unknown signature algorithm".into(), spki: vec![] };
        assert!(
            matches!(key.verify(Scheme::Ecdsa, DigestAlg::Sha256, &[], &[]), Err(SignError::Unsupported(s)) if s == "unknown signature algorithm")
        );
        assert!(matches!(PublicKey::P256(vec![]).verify(Scheme::Ecdsa, DigestAlg::Sha256, &[], &[]), Err(SignError::Malformed(_))));
        assert!(matches!(PublicKey::Ed25519(vec![]).verify_message(Scheme::Ed25519, &[], &[]), Err(SignError::Malformed(_))));
        assert!(matches!(PublicKey::P256(vec![]).verify_message(Scheme::Ed25519, &[], &[]), Ok(false)));
    }
}
