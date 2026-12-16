//! Digital IDs from the macOS Keychain: identities (a certificate with its private key) that
//! sign through the Security framework. The private key never leaves the Keychain; macOS may
//! ask the user to allow Baya PDF to use it.

use std::collections::HashSet;
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;

use security_framework::certificate::SecCertificate;
use security_framework::identity::SecIdentity;
use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};
use security_framework::key::{Algorithm, SecKey};
use security_framework::os::macos::keychain::SecKeychain;
use security_framework::policy::SecPolicy;
use security_framework::trust::SecTrust;

use crate::keys::{DigestAlg, ExternalKey, PrivateKey, StoreKey};
use crate::{Certificate, DigitalId, SignError};

struct KeychainKey {
    key: SecKey,
    algorithms: [Algorithm; 3],
}

impl KeychainKey {
    fn new(key: SecKey, family: StoreKey) -> Self {
        let algorithms = match family {
            StoreKey::Rsa => [
                Algorithm::RSASignatureMessagePKCS1v15SHA256,
                Algorithm::RSASignatureMessagePKCS1v15SHA384,
                Algorithm::RSASignatureMessagePKCS1v15SHA512,
            ],
            StoreKey::Ecdsa(_) => {
                [Algorithm::ECDSASignatureMessageX962SHA256, Algorithm::ECDSASignatureMessageX962SHA384, Algorithm::ECDSASignatureMessageX962SHA512]
            }
        };
        Self { key, algorithms }
    }
}

impl ExternalKey for KeychainKey {
    fn sign(&self, alg: DigestAlg, msg: &[u8]) -> Result<Vec<u8>, SignError> {
        let index = match alg {
            DigestAlg::Sha256 => 0,
            DigestAlg::Sha384 => 1,
            DigestAlg::Sha512 => 2,
            other => return Err(SignError::Unsupported(format!("{} for new signatures", other.name()))),
        };
        self.key.create_signature(self.algorithms[index], msg).map_err(|error| SignError::Crypto(format!("the Keychain didn't sign: {error}")))
    }
}

/// The `keychain:<SHA-256 of the certificate>` reference Baya PDF keeps for an identity.
pub fn reference(c: &Certificate) -> String {
    let mut reference = String::with_capacity(73);
    reference.push_str("keychain:");
    for byte in DigestAlg::Sha256.digest(&[&c.raw]) {
        let _ = write!(reference, "{byte:02x}");
    }
    reference
}

/// The identity a reference (or a certificate common name) names. Its chain is resolved
/// offline from the Keychain.
pub fn find(reference_or_name: &str) -> Result<DigitalId, SignError> {
    let name = reference_or_name.trim_start_matches("keychain:");
    let matched = |cert: &Certificate| cert.subject.common_name() == Some(name) || reference(cert) == reference_or_name;
    let local = search(Store::Local(None))?;
    let found = local
        .into_iter()
        .filter_map(|id| digital_id(id, false, &matched))
        .next()
        .or_else(|| search(Store::Tokens).ok()?.into_iter().find_map(|id| digital_id(id, true, &matched)));
    let mut id = found.ok_or_else(|| SignError::Crypto(format!("no Keychain identity {reference_or_name}")))?;
    id.chain = issuers(&id.certificate);
    Ok(id)
}

fn issuers(certificate: &Certificate) -> Vec<Certificate> {
    fn offline_trust(certificate: &Certificate) -> Option<SecTrust> {
        let leaf = SecCertificate::from_der(&certificate.raw).ok()?;
        let mut trust = SecTrust::create_with_certificates(&[leaf], &[SecPolicy::create_x509()]).ok()?;
        trust.set_network_fetch_allowed(false).ok()?;
        // The framework builds a chain even when it cannot establish trust.
        let _ = trust.evaluate_with_error();
        Some(trust)
    }
    let Some(trust) = offline_trust(certificate) else { return Vec::new() };
    // macOS 11 predates SecTrust::chain.
    #[allow(deprecated)]
    let result = (0..trust.certificate_count())
        .filter_map(|i| trust.certificate_at_index(i))
        .map(|cert| cert.to_der())
        .filter(|der| der != &certificate.raw)
        .filter_map(|der| Certificate::parse(&der).ok())
        .collect();
    result
}

/// The signing identities in the user's keychains, including connected tokens unless a
/// particular Keychain file was requested.
pub fn identities(keychain: Option<&Path>) -> Result<Vec<DigitalId>, SignError> {
    let all = |_: &Certificate| true;
    let mut identities: Vec<_> = search(Store::Local(keychain))?.into_iter().filter_map(|id| digital_id(id, false, &all)).collect();
    if keychain.is_none() {
        let mut seen: HashSet<_> = identities.iter().map(|id| id.certificate.raw.as_slice()).collect();
        let tokens: Vec<_> = search(Store::Tokens).unwrap_or_default().into_iter().filter_map(|id| digital_id(id, true, &all)).collect();
        let unique: Vec<_> = tokens.iter().map(|id| seen.insert(&id.certificate.raw)).collect();
        identities.extend(tokens.into_iter().zip(unique).filter_map(|(id, unique)| unique.then_some(id)));
    }
    Ok(identities)
}

enum Store<'a> {
    Local(Option<&'a Path>),
    Tokens,
}

fn search(store: Store<'_>) -> Result<Vec<SecIdentity>, SignError> {
    let mut search = ItemSearchOptions::new();
    search.class(ItemClass::identity()).load_refs(true).limit(Limit::All);
    let keychain;
    match store {
        Store::Local(Some(path)) => {
            keychain = SecKeychain::open(path).map_err(|e| SignError::Crypto(format!("{}: {e}", path.display())))?;
            search.keychains(std::slice::from_ref(&keychain));
        }
        Store::Local(None) => {}
        Store::Tokens => {
            search.access_group_token();
        }
    }
    match search.search() {
        Ok(results) => Ok(results
            .into_iter()
            .filter_map(|result| match result {
                SearchResult::Ref(Reference::Identity(identity)) => Some(identity),
                _ => None,
            })
            .collect()),
        Err(e) if e.code() == -25300 => Ok(Vec::new()),
        Err(e) => Err(SignError::Crypto(format!("the Keychain couldn't be searched: {e}"))),
    }
}

fn digital_id(identity: SecIdentity, card: bool, matched: &impl Fn(&Certificate) -> bool) -> Option<DigitalId> {
    let der = identity.certificate().ok()?.to_der();
    let certificate = Certificate::parse(&der).ok()?;
    if !matched(&certificate) || (card && certificate.key_usage.is_some_and(|usage| usage & 0b11 == 0)) {
        return None;
    }
    let provider = KeychainKey::new(identity.private_key().ok()?, certificate.public_key.store_signing_key()?);
    let key = PrivateKey::external(certificate.public_key.clone(), Arc::new(provider));
    let mut name = certificate.display_name();
    if card {
        name.push_str(" (smart card)");
    }
    Some(DigitalId { key, certificate, chain: Vec::new(), friendly_name: Some(name) })
}
