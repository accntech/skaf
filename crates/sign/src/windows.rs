//! Signing identities in the Windows Current User Personal ("My") certificate store.
//! Private keys remain in CNG; Windows may ask permission to use a key.
//!
//! Certificates that can't sign through Baya PDF (no usable private key, a key type it doesn't
//! sign with, a key usage or extended key usage that doesn't allow signing documents) are reported in [`Listing::unusable`] with the reason rather than left out
//! silently, so a missing identity can be explained (issue #179).

use std::fmt::Write;
use std::sync::Arc;

use rustls_cng::cert::CertContext;
use rustls_cng::error::CngError;
use rustls_cng::key::{AlgorithmGroup, NCryptKey, SignaturePadding};
use rustls_cng::store::{CertStore, CertStoreType};

use crate::keys::{DigestAlg, ExternalKey, PrivateKey, PublicKey, StoreKey};
use crate::{Certificate, DigitalId, SignError, x509};

struct WindowsKey {
    context: CertContext,
    public: PublicKey,
    padding: SignaturePadding,
}

impl WindowsKey {
    fn new(context: CertContext, public: PublicKey) -> Self {
        let padding = if matches!(public, PublicKey::Rsa { .. }) { SignaturePadding::Pkcs1 } else { SignaturePadding::None };
        Self { context, public, padding }
    }
}

impl ExternalKey for WindowsKey {
    fn sign(&self, alg: DigestAlg, message: &[u8]) -> Result<Vec<u8>, SignError> {
        // Use a prompt-capable handle for the signing operation; the silent enumeration handle
        // will not prompt a cardholder for a PIN.
        let key = self.context.acquire_key(false).map_err(|error| {
            signing_error("the Windows certificate store key couldn't be opened for signing (is the smart card or token connected?)", &error)
        })?;
        let raw = key
            .sign(&alg.digest(&[message]), self.padding)
            .map_err(|error| signing_error("the Windows certificate store didn't sign (key use may have been cancelled)", &error))?;
        self.public.store_signature_der(&raw)
    }
}

fn signing_error(operation: &str, error: &CngError) -> SignError {
    SignError::Crypto(format!("{operation}: {}", describe(error)))
}

/// A Personal store certificate Baya PDF can't sign with, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unusable {
    /// The subject's common name (else organization, else the DN), or a placeholder when
    /// the certificate couldn't be read at all.
    pub subject: String,
    /// SHA-256 of the certificate as upper-case hex pairs (`Certificate::fingerprint`).
    pub fingerprint: String,
    /// Why it can't sign, as a clause that follows the name ("its private key is …").
    pub reason: String,
    /// The store holds no private key for it: a certificate someone else issued, filed under
    /// Personal. Not a problem with an identity, so the Sign dialog doesn't show these.
    pub no_private_key: bool,
}

/// The Personal store's signing identities and the certificates that can't sign.
#[derive(Default)]
pub struct Listing {
    pub ids: Vec<DigitalId>,
    pub unusable: Vec<Unusable>,
}

/// The `windows:<SHA-256 of the certificate DER>` reference kept for an identity.
pub fn reference(certificate: &Certificate) -> String {
    let mut name = String::with_capacity(72);
    name.push_str("windows:");
    for b in DigestAlg::Sha256.digest(&[&certificate.raw]) {
        let _ = write!(name, "{b:02x}");
    }
    name
}

/// Find an identity by its reference or subject common name and load its chain.
pub fn find(reference_or_name: &str) -> Result<DigitalId, SignError> {
    let name = reference_or_name.strip_prefix("windows:").unwrap_or(reference_or_name);
    for context in personal_store()? {
        let Ok(certificate) = Certificate::parse(context.as_der()) else { continue };
        if certificate.subject.common_name() != Some(name) && reference(&certificate) != reference_or_name {
            continue;
        }
        if check_signing_key(&context, &certificate).is_err() {
            continue;
        }
        let chain = issuers(&context, &certificate);
        let mut identity = identity(context, certificate);
        identity.chain = chain;
        return Ok(identity);
    }
    Err(SignError::Crypto(format!("no Windows certificate store identity {reference_or_name}")))
}

/// The certificates Windows chains `certificate` to, excluding the leaf.
fn issuers(context: &CertContext, certificate: &Certificate) -> Vec<Certificate> {
    context
        .as_chain_der()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|der| (der != certificate.raw).then(|| Certificate::parse(&der).ok()).flatten())
        .collect()
}

pub fn identities() -> Result<Vec<DigitalId>, SignError> {
    Ok(personal_store()?
        .into_iter()
        .filter_map(|context| {
            let certificate = Certificate::parse(context.as_der()).ok()?;
            check_signing_key(&context, &certificate).ok()?;
            Some(identity(context, certificate))
        })
        .collect())
}

/// List Current User > Personal, including individual failures to open or classify a key.
pub fn list() -> Result<Listing, SignError> {
    let mut listing = Listing::default();
    for context in personal_store()? {
        let raw = context.as_der();
        match Certificate::parse(raw) {
            Ok(certificate) => match check_signing_key(&context, &certificate) {
                Ok(()) => listing.ids.push(identity(context, certificate)),
                Err(problem) => listing.unusable.push(Unusable {
                    subject: certificate.display_name(),
                    fingerprint: certificate.fingerprint(),
                    reason: problem.reason,
                    no_private_key: problem.no_private_key,
                }),
            },
            Err(error) => {
                let subject = x509::subject_of(raw).map_or_else(|| "(unreadable certificate)".to_owned(), |n| n.display_name());
                listing.unusable.push(Unusable {
                    subject,
                    fingerprint: certificate_fingerprint(raw),
                    reason: format!("the certificate can't be read: {error}"),
                    no_private_key: false,
                });
            }
        }
    }
    Ok(listing)
}

fn certificate_fingerprint(raw: &[u8]) -> String {
    let mut fingerprint = String::with_capacity(95);
    for (i, byte) in DigestAlg::Sha256.digest(&[raw]).into_iter().enumerate() {
        if i != 0 {
            fingerprint.push(' ');
        }
        let _ = write!(fingerprint, "{byte:02X}");
    }
    fingerprint
}

fn personal_store() -> Result<Vec<CertContext>, SignError> {
    let store = CertStore::open(CertStoreType::CurrentUser, "My")
        .map_err(|e| SignError::Crypto(format!("the Windows Current User Personal store couldn't be opened: {}", describe(&e))))?;
    store.find_all().map_err(|e| SignError::Crypto(format!("the Windows certificate store couldn't be searched: {}", describe(&e))))
}

fn identity(context: CertContext, certificate: Certificate) -> DigitalId {
    let public = certificate.public_key.clone();
    let key = PrivateKey::external(public.clone(), Arc::new(WindowsKey::new(context, public)));
    let friendly_name = Some(certificate.display_name());
    DigitalId { key, certificate, chain: Vec::new(), friendly_name }
}

struct KeyProblem {
    reason: String,
    no_private_key: bool,
}

fn check_signing_key(context: &CertContext, certificate: &Certificate) -> Result<(), KeyProblem> {
    let reason = |reason| KeyProblem { reason, no_private_key: false };
    let want = certificate.public_key.store_signing_key().ok_or_else(|| {
        reason(format!("its {} key can't sign through Baya PDF yet (RSA, P-256 and P-384 only)", certificate.public_key.describe()))
    })?;
    // Probe silently. A key that requires a prompt is usable, and the actual sign call
    // reacquires a handle that permits the provider to show its prompt.
    match context.acquire_key(true) {
        Ok(key) => matches_key(&key, want).map_err(reason)?,
        Err(CngError::WindowsError(NTE_SILENT_CONTEXT | NTE_UI_REQUIRED)) => {}
        Err(CngError::WindowsError(CRYPT_E_NO_KEY_PROPERTY)) => {
            return Err(KeyProblem { reason: "it has no private key in the store".into(), no_private_key: true });
        }
        Err(error) => return Err(reason(format!("its private key can't be opened: {}", describe(&error)))),
    }
    certificate.signing_problem_clause().map_or(Ok(()), |failure| Err(reason(failure)))
}

/// Compare the platform key to the certificate while tolerating providers that fail to
/// report an algorithm group. A readable ECDSA key size must match the certificate's curve.
fn matches_key(key: &NCryptKey, want: StoreKey) -> Result<(), String> {
    let group = key.algorithm_group().ok();
    let (expected, curve_bits) = match want {
        StoreKey::Rsa => (AlgorithmGroup::Rsa, None),
        StoreKey::Ecdsa(bits) => (AlgorithmGroup::Ecdsa, Some(bits)),
    };
    if let Some(actual) = group.as_ref().filter(|actual| **actual != expected) {
        let name = |group: &AlgorithmGroup| match group {
            AlgorithmGroup::Rsa => "an RSA".to_string(),
            AlgorithmGroup::Ecdsa => "an ECDSA".to_string(),
            other => format!("a {other:?}"),
        };
        return Err(format!("its certificate holds {} key but the store's private key is {} key", name(&expected), name(actual)));
    }
    let Some(bits) = curve_bits else { return Ok(()) };
    match key.bits() {
        Ok(actual) if actual != bits => Err(format!("its certificate holds a P-{bits} key but the store's private key has {actual} bits")),
        Err(e) if group.is_some() => Err(format!("its private key's size couldn't be read: {}", describe(&e))),
        _ => Ok(()),
    }
}

// Error codes (winerror.h) that explain why a key can't be opened.
const NTE_NO_KEY: u32 = 0x8009_000D;
const NTE_PERM: u32 = 0x8009_0010;
const NTE_NOT_FOUND: u32 = 0x8009_0011;
const NTE_BAD_PROVIDER: u32 = 0x8009_0013;
const NTE_BAD_PROV_TYPE: u32 = 0x8009_0014;
const NTE_BAD_KEYSET: u32 = 0x8009_0016;
const NTE_PROVIDER_DLL_FAIL: u32 = 0x8009_001D;
const NTE_PROV_DLL_NOT_FOUND: u32 = 0x8009_001E;
const NTE_SILENT_CONTEXT: u32 = 0x8009_0022;
const NTE_NOT_SUPPORTED: u32 = 0x8009_0029;
const NTE_UI_REQUIRED: u32 = 0x8009_002E;
const NTE_DEVICE_NOT_READY: u32 = 0x8009_0030;
const NTE_DEVICE_NOT_FOUND: u32 = 0x8009_0035;
const NTE_USER_CANCELLED: u32 = 0x8009_0036;
const CRYPT_E_NO_KEY_PROPERTY: u32 = 0x8009_200B;
// An NTSTATUS (ntstatus.h) that some key providers pass through unchanged.
const STATUS_NOT_FOUND: u32 = 0xC000_0225;

/// A CNG error with the Windows code and, for the usual ones, what it means.
fn describe(error: &CngError) -> String {
    const EXPLANATIONS: &[(&[u32], &str)] = &[
        (&[NTE_NO_KEY, NTE_BAD_KEYSET, NTE_NOT_FOUND], "the key is missing from its key store (deleted, or imported under another Windows account)"),
        (&[NTE_PERM], "access to the key was denied"),
        (
            &[NTE_BAD_PROVIDER, NTE_BAD_PROV_TYPE, NTE_PROV_DLL_NOT_FOUND],
            "its key provider isn't available to CNG (a legacy CryptoAPI-only provider, or its driver isn't installed)",
        ),
        (
            &[NTE_PROVIDER_DLL_FAIL],
            "its key provider's software failed to load (a smart card or token driver that is missing or broken, or a 32-bit-only provider)",
        ),
        (
            &[STATUS_NOT_FOUND],
            "its key provider can't find the key (the smart card or token holding it isn't connected, or its driver doesn't see the key)",
        ),
        (&[NTE_NOT_SUPPORTED], "its key provider doesn't support the operation"),
        (&[NTE_DEVICE_NOT_READY, NTE_DEVICE_NOT_FOUND], "the smart card or token isn't available"),
        (&[NTE_USER_CANCELLED], "the request was cancelled"),
        (&[NTE_SILENT_CONTEXT, NTE_UI_REQUIRED], "the key needs a prompt to open"),
        (&[CRYPT_E_NO_KEY_PROPERTY], "the certificate has no private key"),
    ];
    let CngError::WindowsError(code) = error else { return error.to_string() };
    let exact = EXPLANATIONS.iter().find(|(codes, _)| codes.contains(code)).map(|(_, reason)| *reason);
    let reason = exact.or_else(|| (0x8010_0000..=0x8010_FFFF).contains(code).then_some("the smart card isn't available"));
    match reason {
        Some(reason) => format!("{reason} (Windows error 0x{code:08X})"),
        None => format!("Windows error 0x{code:08X}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_explained_with_their_code() {
        assert_eq!(
            describe(&CngError::WindowsError(NTE_BAD_KEYSET)),
            "the key is missing from its key store (deleted, or imported under another Windows account) (Windows error 0x80090016)"
        );
        assert_eq!(describe(&CngError::WindowsError(0x8010_000C)), "the smart card isn't available (Windows error 0x8010000C)");
        assert_eq!(
            describe(&CngError::WindowsError(0x8009_001D)),
            "its key provider's software failed to load (a smart card or token driver that is missing or broken, or a 32-bit-only provider) (Windows error 0x8009001D)",
            "#2207"
        );
        assert_eq!(
            describe(&CngError::WindowsError(0xC000_0225)),
            "its key provider can't find the key (the smart card or token holding it isn't connected, or its driver doesn't see the key) (Windows error 0xC0000225)",
            "#1535"
        );
        assert_eq!(describe(&CngError::WindowsError(0x57)), "Windows error 0x00000057");
        assert_eq!(describe(&CngError::InvalidHashLength), "Invalid hash length");
    }

    #[test]
    fn key_group_matches_trusts_when_group_unreadable() {
        // Certisign's desktopID KSP reports the algorithm-group property as a character
        // count (3 for "RSA") instead of a byte count (8), so `algorithm_group` fails. An
        // unreadable group must not make a usable key look unusable.
        let key = NCryptKey::new_owned(0);
        assert_eq!(matches_key(&key, StoreKey::Rsa), Ok(()));
    }
}
