//! CMS SignedData (RFC 5652) as PDF signatures use it: detached (`adbe.pkcs7.detached`,
//! `ETSI.CAdES.detached`) or with the digest encapsulated (`adbe.pkcs7.sha1`).

use crate::SignError;
use crate::der::{self, Time, Tlv, tag};
use crate::keys::{DigestAlg, PrivateKey, Scheme, signature_algorithm};
use crate::x509::Certificate;

pub const SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
pub const DATA: &str = "1.2.840.113549.1.7.1";
const CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const SIGNING_TIME: &str = "1.2.840.113549.1.9.5";
const SIGNING_CERT_V2: &str = "1.2.840.113549.1.9.16.2.47";
const SIGNING_CERT: &str = "1.2.840.113549.1.9.16.2.12";
const TIMESTAMP_TOKEN: &str = "1.2.840.113549.1.9.16.2.14";

/// How a signer names its certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignerId {
    IssuerSerial { issuer: Vec<u8>, serial: Vec<u8> },
    KeyId(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignerInfo {
    pub sid: SignerId,
    pub digest: DigestAlg,
    /// The signed attributes as the SET that was signed (`None`: the signature covers the
    /// content itself).
    pub signed_attrs: Option<Vec<u8>>,
    pub message_digest: Option<Vec<u8>>,
    pub content_type: Option<String>,
    pub signing_time: Option<Time>,
    /// ESS signing-certificate(-v2) present (CAdES).
    pub signing_certificate: bool,
    pub scheme: Scheme,
    /// The digest named by the signature algorithm, when it names one.
    pub scheme_digest: Option<DigestAlg>,
    pub signature: Vec<u8>,
    /// An RFC 3161 timestamp token is attached (unsigned attribute).
    pub timestamp: bool,
    /// The attached token's raw CMS bytes, when present.
    pub timestamp_token: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedData {
    pub certificates: Vec<Certificate>,
    pub signer: SignerInfo,
    /// Encapsulated content (`adbe.pkcs7.sha1` carries the document digest here).
    pub content: Option<Vec<u8>>,
    /// `eContentType`, the type of the encapsulated content: data for a PDF signature, TSTInfo
    /// for an RFC 3161 token. The signature does not cover it.
    pub econtent_type: String,
    /// Encoding irregularities that were tolerated (BER instead of DER, …), for the details.
    pub quirks: Vec<&'static str>,
}

/// The X.509 certificates in a SignedData `certificates` field (`[0] IMPLICIT CertificateSet`).
/// Other certificate formats (attribute certificates) and certificates that don't parse are
/// skipped.
fn carried_certificates(set: &Tlv) -> Result<Vec<Certificate>, SignError> {
    Ok(set.children()?.into_iter().filter_map(|entry| (entry.tag == tag::SEQUENCE).then(|| Certificate::parse(entry.raw).ok()).flatten()).collect())
}

struct Envelope<'a> {
    wrapper_indefinite: bool,
    fields: Vec<Tlv<'a>>,
    trailing: &'a [u8],
}

impl<'a> Envelope<'a> {
    fn read(bytes: &'a [u8]) -> Result<Self, SignError> {
        let (outer, trailing) = Tlv::parse_ber(bytes)?;
        let wrapper_indefinite = outer.is_indefinite();
        let elements = outer.expect(tag::SEQUENCE, "ContentInfo")?.children()?;
        let [code, body] = elements.as_slice() else { return Err(bad("ContentInfo")) };
        if code.oid()? != SIGNED_DATA {
            return Err(bad("not SignedData"));
        }
        let fields = body.expect(tag::ctx(0), "content")?.inner()?.children()?;
        Ok(Self { wrapper_indefinite, fields, trailing })
    }
}

/// The certificates of a PKCS #7 certificate bundle (`.p7b`, `.p7c`): a SignedData with no
/// signers ("degenerate", RFC 5652 §5.2), which is how Windows, Acrobat and certificate
/// authorities hand out a chain or a set of CA certificates. Signers and CRLs, if present, are
/// ignored; only the certificates are read. DER or BER.
pub fn certificate_bundle(bytes: &[u8]) -> Result<Vec<Certificate>, SignError> {
    let envelope = Envelope::read(bytes)?;
    if !envelope.trailing.is_empty() {
        return Err(bad("data after the bundle"));
    }
    let [version, digests, encapsulation, middle @ .., signers] = envelope.fields.as_slice() else { return Err(bad("SignedData")) };
    if version.tag != tag::INTEGER || digests.tag != tag::SET || encapsulation.tag != tag::SEQUENCE || signers.tag != tag::SET {
        return Err(bad("SignedData"));
    }
    if !encapsulation.children()?.first().is_some_and(|first| first.tag == tag::OID) {
        return Err(bad("SignedData"));
    }
    let certificates = match middle {
        [] => None,
        [one] if one.tag == tag::ctx(0) => Some(one),
        [one] if one.tag == tag::ctx(1) => None,
        [first, second] if first.tag == tag::ctx(0) && second.tag == tag::ctx(1) => Some(first),
        _ => return Err(bad("SignedData")),
    };
    let certificates = certificates.map(carried_certificates).transpose()?.unwrap_or_default();
    if certificates.is_empty() {
        return Err(bad("the bundle holds no certificate"));
    }
    Ok(certificates)
}

fn bad(what: &str) -> SignError {
    SignError::Malformed(format!("CMS: {what}"))
}

impl SignedData {
    /// Parse a `ContentInfo` holding SignedData. Bytes after it (a PDF placeholder's zero
    /// padding) are ignored.
    pub fn parse(bytes: &[u8]) -> Result<SignedData, SignError> {
        let envelope = Envelope::read(bytes)?;
        let [_, _, encapsulation, tail @ ..] = envelope.fields.as_slice() else { return Err(bad("encapContentInfo")) };
        let encapsulation = encapsulation.children()?;
        let econtent_type = encapsulation.first().ok_or_else(|| bad("eContentType"))?.oid()?;
        let mut quirks = Vec::new();
        if envelope.wrapper_indefinite {
            quirks.push("The signature is BER-encoded (indefinite lengths) rather than DER; it was read leniently.");
        }
        let content = encapsulation
            .get(1)
            .filter(|element| element.tag == tag::ctx(0))
            .map(|element| {
                let inner = element.inner()?;
                if inner.tag != tag::OCTET_STRING {
                    quirks.push("The signed content is a constructed (segmented) OCTET STRING, as BER allows; it was read anyway.");
                }
                Ok::<_, SignError>(inner.octets("eContent")?.into_owned())
            })
            .transpose()?;
        let mut certificates = Vec::new();
        let mut signer_infos = None;
        for element in tail {
            if element.tag == tag::ctx(0) {
                certificates.extend(carried_certificates(element)?);
            } else if element.tag == tag::SET {
                signer_infos = Some(element);
            }
        }
        let entries = signer_infos.ok_or_else(|| bad("no signerInfos"))?.children()?;
        let signer = parse_signer(entries.first().ok_or_else(|| bad("no signer"))?)?;
        if signer.content_type.as_ref().is_some_and(|signed| signed != &econtent_type) {
            return Err(bad("the signed content type is not the encapsulated content type"));
        }
        Ok(Self { certificates, signer, content, econtent_type, quirks })
    }

    /// The signer's certificate among those carried.
    pub fn signer_certificate(&self) -> Option<&Certificate> {
        match &self.signer.sid {
            SignerId::KeyId(key) => self.certificates.iter().find(|cert| cert.subject_key_id.as_ref() == Some(key)),
            SignerId::IssuerSerial { issuer, serial } => {
                let wanted = strip(serial);
                self.certificates.iter().find(|cert| &cert.issuer.raw == issuer && strip(&cert.serial) == wanted)
            }
        }
    }

    /// Check the signature value with `cert`'s key. `content_digest` is the digest of the
    /// signed content (the document byte ranges) when there are no signed attributes.
    /// `Err(Unsupported)`: the signer's key algorithm can't be checked here.
    pub fn verify_signature(&self, cert: &Certificate, content_digest: &[u8]) -> Result<bool, SignError> {
        self.verify_signature_noting(cert, content_digest, &mut Vec::new())
    }

    /// [`SignedData::verify_signature`], noting in `notes` each encoding irregularity or
    /// disagreement it tolerated. Only meaningful when it returns `Ok(true)`.
    pub fn verify_signature_noting(&self, cert: &Certificate, content_digest: &[u8], notes: &mut Vec<&'static str>) -> Result<bool, SignError> {
        let signer = &self.signer;
        if signer.scheme == Scheme::Ed25519 {
            let attributes =
                signer.signed_attrs.as_ref().ok_or_else(|| SignError::Unsupported("Ed25519 signature without signed attributes".into()))?;
            return cert.public_key.verify_message(signer.scheme, attributes, &signer.signature);
        }

        let algorithm = signer.scheme_digest.unwrap_or(signer.digest);
        let fallback = (algorithm != signer.digest).then_some(signer.digest);
        let mut candidate_notes = Vec::new();
        for digest in std::iter::once(algorithm).chain(fallback) {
            let attributes_digest = signer.signed_attrs.as_ref().map(|attrs| digest.digest(&[attrs]));
            let input = attributes_digest.as_deref().unwrap_or(content_digest);
            if !cert.public_key.verify_noting(signer.scheme, digest, input, &signer.signature, &mut candidate_notes)? {
                candidate_notes.clear();
                continue;
            }
            notes.append(&mut candidate_notes);
            for weakness in [signer.digest.weakness(), digest.weakness()].into_iter().flatten() {
                if !notes.contains(&weakness) {
                    notes.push(weakness);
                }
            }
            if digest != algorithm {
                notes.push("The signature algorithm and the SignerInfo's digest algorithm name different hashes; the signature was made with the SignerInfo's.");
            }
            return Ok(true);
        }
        Ok(false)
    }
}

fn strip(mut b: &[u8]) -> &[u8] {
    while let [0, rest @ ..] = b
        && !rest.is_empty()
    {
        b = rest;
    }
    b
}

fn parse_signer_id(sid: &Tlv<'_>) -> Result<SignerId, SignError> {
    if sid.tag == tag::SEQUENCE {
        let fields = sid.children()?;
        let [issuer, serial] = fields.as_slice() else { return Err(bad("issuerAndSerialNumber")) };
        if issuer.tag != tag::SEQUENCE || serial.tag != tag::INTEGER || serial.value.is_empty() {
            return Err(bad("issuerAndSerialNumber"));
        }
        return Ok(SignerId::IssuerSerial { issuer: issuer.raw.to_vec(), serial: serial.value.to_vec() });
    }
    if sid.tag == tag::ctx_prim(0) {
        return Ok(SignerId::KeyId(sid.value.to_vec()));
    }
    if sid.tag != tag::ctx(0) {
        return Err(bad("sid"));
    }
    let octets = match sid.inner() {
        Ok(inner) if matches!(inner.tag, tag::OCTET_STRING | tag::OCTET_STRING_SEGMENTS) => inner,
        _ => {
            let mut segmented = *sid;
            segmented.tag = tag::OCTET_STRING_SEGMENTS;
            segmented
        }
    };
    Ok(SignerId::KeyId(octets.octets("sid")?.into_owned()))
}

#[derive(Default)]
struct SignedAttrs {
    encoded: Option<Vec<u8>>,
    message_digest: Option<Vec<u8>>,
    content_type: Option<String>,
    signing_time: Option<Time>,
    signing_certificate: bool,
}

fn parse_signed_attrs(attributes: &Tlv<'_>) -> Result<SignedAttrs, SignError> {
    let encoded = if attributes.is_indefinite() {
        der::tlv(tag::SET, attributes.value)
    } else {
        let mut encoded = attributes.raw.to_vec();
        encoded[0] = tag::SET;
        encoded
    };
    let mut result = SignedAttrs { encoded: Some(encoded), ..SignedAttrs::default() };
    for attr in attributes.children()? {
        let components = attr.children()?;
        let Some(oid) = components.first().and_then(|code| code.oid().ok()) else { continue };
        if matches!(oid.as_str(), SIGNING_CERT_V2 | SIGNING_CERT) {
            result.signing_certificate = true;
            continue;
        }
        let values = components.get(1).and_then(|v| v.children().ok()).unwrap_or_default();
        match oid.as_str() {
            CONTENT_TYPE => {
                let [value] = values.as_slice() else {
                    return Err(bad("the signed attributes must hold one content type with one value"));
                };
                if result.content_type.is_some() {
                    return Err(bad("the signed attributes must hold one content type with one value"));
                }
                result.content_type = Some(value.oid()?);
            }
            MESSAGE_DIGEST => {
                let [value] = values.as_slice() else {
                    return Err(bad("the signed attributes must hold one message digest with one value"));
                };
                if result.message_digest.is_some() {
                    return Err(bad("the signed attributes must hold one message digest with one value"));
                }
                result.message_digest = Some(value.octets("signed message digest")?.into_owned());
            }
            SIGNING_TIME => result.signing_time = values.first().and_then(|value| value.time().ok()),
            _ => {}
        }
    }
    Ok(result)
}

fn parse_signer(si: &Tlv<'_>) -> Result<SignerInfo, SignError> {
    let entries = si.children()?;
    let [_, sid, algorithm, rest @ ..] = entries.as_slice() else { return Err(bad("sid")) };
    let sid = parse_signer_id(sid)?;
    let digest_algorithm = algorithm.children()?;
    let code = digest_algorithm.first().ok_or_else(|| bad("digestAlgorithm"))?.oid()?;
    let digest = DigestAlg::from_oid(&code).ok_or_else(|| SignError::Unsupported(format!("digest {code}")))?;
    let (attrs, rest) = match rest {
        [first, tail @ ..] if first.tag == tag::ctx(0) => (parse_signed_attrs(first)?, tail),
        _ => (SignedAttrs::default(), rest),
    };
    let [algorithm, tail @ ..] = rest else { return Err(bad("signatureAlgorithm")) };
    let (scheme, scheme_digest) = signature_algorithm(algorithm)?;
    let [signature, unsigned @ ..] = tail else { return Err(bad("signature")) };
    let signature = signature.octets("signature")?.into_owned();
    let (timestamp, timestamp_token) = parse_timestamp_token(unsigned.iter().copied())?;
    Ok(SignerInfo {
        sid,
        digest,
        signature,
        scheme,
        scheme_digest,
        timestamp,
        timestamp_token,
        signed_attrs: attrs.encoded,
        message_digest: attrs.message_digest,
        content_type: attrs.content_type,
        signing_time: attrs.signing_time,
        signing_certificate: attrs.signing_certificate,
    })
}

fn parse_timestamp_token<'a>(it: impl Iterator<Item = Tlv<'a>>) -> Result<(bool, Option<Vec<u8>>), SignError> {
    let mut seen = false;
    let mut encoding = None;
    for group in it.filter(|element| element.tag == tag::ctx(1)) {
        for attribute in group.children()? {
            let parts = attribute.children()?;
            if parts.first().and_then(|oid| oid.oid().ok()).as_deref() != Some(TIMESTAMP_TOKEN) {
                continue;
            }
            seen = true;
            encoding = parts.get(1).and_then(|set| set.children().ok()).and_then(|values| values.first().map(|token| token.raw));
        }
    }
    Ok((seen, encoding.map(<[u8]>::to_vec)))
}

fn timestamped_signer(signer: Tlv<'_>, token: &[u8]) -> Result<Vec<u8>, SignError> {
    let fields = signer.children()?;
    if fields.len() < 6 {
        return Err(bad("malformed signerInfo"));
    }
    let token_attr = der::seq(&[&der::oid(TIMESTAMP_TOKEN), &der::set_of(&[token])]);
    let mut attrs = vec![token_attr.as_slice()];
    let (unsigned, signed) = match fields.split_last() {
        Some((last, others)) if last.tag == tag::ctx(1) => (Some(last), others),
        _ => (None, fields.as_slice()),
    };
    if let Some(unsigned) = unsigned {
        for attr in unsigned.children()? {
            let is_timestamp = attr.children()?.first().and_then(|o| o.oid().ok()).as_deref() == Some(TIMESTAMP_TOKEN);
            if !is_timestamp {
                attrs.push(attr.raw);
            }
        }
    }
    let mut unsigned = der::set_of(&attrs);
    unsigned[0] = tag::ctx(1);
    let mut parts: Vec<_> = signed.iter().map(|element| element.raw).collect();
    parts.push(&unsigned);
    Ok(der::seq(&parts))
}

/// Attach an RFC 3161 `signatureTimeStampToken` unsigned attribute to the first signer in a
/// detached CMS object. The signed attributes, signature value and other signers are preserved.
pub fn attach_timestamp_token(cms: &[u8], token: &[u8]) -> Result<Vec<u8>, SignError> {
    let (content, _) = Tlv::parse(cms)?;
    let envelope = Envelope::read(content.raw)?;
    let (position, signers) =
        envelope.fields.iter().enumerate().rev().find(|(_, field)| field.tag == tag::SET).ok_or_else(|| bad("no signerInfos"))?;
    let signers = signers.children()?;
    let (signer, others) = signers.split_first().ok_or_else(|| bad("no signer"))?;
    let signer = timestamped_signer(*signer, token)?;
    let mut updated_signers = Vec::with_capacity(signers.len());
    updated_signers.push(signer.as_slice());
    updated_signers.extend(others.iter().map(|t| t.raw));
    let signer_set = der::set_of(&updated_signers);
    let mut fields: Vec<_> = envelope.fields.iter().map(|t| t.raw).collect();
    fields[position] = &signer_set;
    Ok(der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &der::seq(&fields))]))
}
#[cfg(test)]
fn attribute(o: &str, value: &[u8]) -> Vec<u8> {
    der::seq(&[&der::oid(o), &der::set_of(&[value])])
}

/// A detached CAdES signature (PAdES B-B): signed attributes content-type, message-digest and
/// signing-certificate-v2 (no signing-time: PAdES takes the time from the signature
/// dictionary's `/M`). `chain` holds further certificates to embed (issuers).
pub fn sign_detached(
    key: &PrivateKey,
    cert: &Certificate,
    chain: &[Certificate],
    alg: DigestAlg,
    content_digest: &[u8],
) -> Result<Vec<u8>, SignError> {
    SignedDataInput { key, cert, chain, alg, content_type: DATA, content: None, content_digest }.sign()
}

/// A CMS SignedData that encapsulates `content` under `content_type` (an RFC 3161 token wraps
/// its TSTInfo this way).
pub fn sign_encapsulated(
    key: &PrivateKey,
    cert: &Certificate,
    chain: &[Certificate],
    alg: DigestAlg,
    content_type: &str,
    content: &[u8],
) -> Result<Vec<u8>, SignError> {
    let content_digest = alg.digest(&[content]);
    SignedDataInput { key, cert, chain, alg, content_type, content: Some(content), content_digest: &content_digest }.sign()
}

/// The values needed to assemble a CMS SignedData object.
struct SignedDataInput<'a> {
    key: &'a PrivateKey,
    cert: &'a Certificate,
    chain: &'a [Certificate],
    alg: DigestAlg,
    content_type: &'a str,
    content: Option<&'a [u8]>,
    content_digest: &'a [u8],
}

impl SignedDataInput<'_> {
    fn sign(self) -> Result<Vec<u8>, SignError> {
        use craft_pkcs7::cms::{SigningCertificate, SigningInput, sign_with};
        let carried: Vec<_> = self.chain.iter().map(|certificate| certificate.raw.as_slice()).collect();
        let method = self.key.signature_algorithm(self.alg);
        let signer = SigningCertificate { der: &self.cert.raw, issuer_der: &self.cert.issuer.raw, serial: &self.cert.serial };
        let request = SigningInput {
            cert: signer,
            chain: &carried,
            alg: crate::keys::shared_digest(self.alg),
            content_type: self.content_type,
            content: self.content,
            content_digest: self.content_digest,
            signature_algorithm: &method,
        };
        sign_with(request, |message| self.key.sign(self.alg, message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_signer_receives_legacy_attributes_once_and_preserves_error() -> Result<(), Box<dyn std::error::Error>> {
        use crate::keys::ExternalKey;
        use crate::x509::Name;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct Provider {
            expected: Vec<u8>,
            calls: AtomicUsize,
        }
        impl ExternalKey for Provider {
            fn sign(&self, alg: DigestAlg, msg: &[u8]) -> Result<Vec<u8>, SignError> {
                assert_eq!(alg, DigestAlg::Sha256);
                assert_eq!(msg, self.expected);
                self.calls.fetch_add(1, Ordering::SeqCst);
                Err(SignError::Crypto("provider declined".into()))
            }
        }
        let software = PrivateKey::generate_p256()?;
        let name = Name::build("External signer", "", "", "", "");
        let from = Time { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
        let cert = Certificate::self_signed(&name, &software, from, 1, &[1])?;
        let alg = DigestAlg::Sha256;
        let content = b"detached or encapsulated";
        let digest = alg.digest(&[content]);
        // Pin the former app writer's signed-attribute construction independently of the
        // shared helper. Both entry points must send these exact bytes, not a double hash.
        let hash = alg.digest(&[&cert.raw]);
        let names = der::seq(&[&der::explicit(4, &cert.issuer.raw)]);
        let serial = der::tlv(tag::INTEGER, &cert.serial);
        let ess = der::seq(&[&der::seq(&[&der::seq(&[&der::octets(&hash), &der::seq(&[&names, &serial])])])]);
        let expected = der::set_of(&[
            &attribute(CONTENT_TYPE, &der::oid(DATA)),
            &attribute(MESSAGE_DIGEST, &der::octets(&digest)),
            &attribute(SIGNING_CERT_V2, &ess),
        ]);
        let provider = Arc::new(Provider { expected, calls: AtomicUsize::new(0) });
        let external = PrivateKey::external(cert.public_key.clone(), provider.clone());
        for result in [sign_detached(&external, &cert, &[], alg, &digest), sign_encapsulated(&external, &cert, &[], alg, DATA, content)] {
            assert!(matches!(result, Err(SignError::Crypto(message)) if message == "provider declined"));
        }
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2, "exactly once per request, no retries");
        Ok(())
    }

    #[test]
    fn strip_removes_multiple_leading_zero_bytes() {
        assert_eq!(strip(&[0, 0, 0, 0x42]), &[0x42]);
        assert_eq!(strip(&[0, 0, 0]), &[0]);
    }

    #[test]
    fn parse_signer_handles_constructed_key_id_and_rejects_invalid_sid_tags() {
        let alg = DigestAlg::Sha256.algorithm();
        let sig_alg = der::seq(&[&der::oid("1.2.840.113549.1.1.11")]);
        let sig = der::octets(&[1, 2, 3, 4]);

        // Constructed [0] wrapping an OCTET STRING key identifier.
        let sid_explicit = der::explicit(0, &der::octets(&[0xAA, 0xBB, 0xCC]));
        let si_explicit = der::seq(&[&der::int(3), &sid_explicit, &alg, &sig_alg, &sig]);
        let parsed = parse_signer(&Tlv::parse_all(&si_explicit).expect("valid DER")).expect("explicit [0] KeyId should parse");
        assert_eq!(parsed.sid, SignerId::KeyId(vec![0xAA, 0xBB, 0xCC]));

        // Invalid sid tag (OCTET STRING instead of SEQUENCE or [0]).
        let bad_sid = der::octets(&[0xAA]);
        let si_bad = der::seq(&[&der::int(1), &bad_sid, &alg, &sig_alg, &sig]);
        assert!(parse_signer(&Tlv::parse_all(&si_bad).expect("valid DER")).is_err());

        // IssuerAndSerialNumber with non-INTEGER serial.
        let bad_ias = der::seq(&[&der::seq(&[]), &der::octets(&[1])]);
        let si_bad_ias = der::seq(&[&der::int(1), &bad_ias, &alg, &sig_alg, &sig]);
        assert!(parse_signer(&Tlv::parse_all(&si_bad_ias).expect("valid DER")).is_err());
    }

    #[test]
    fn attach_timestamp_token_merges_into_single_unsigned_attrs_set() {
        let issuer = der::seq(&[]);
        let sid = der::seq(&[&issuer, &der::int(1)]);
        let alg = DigestAlg::Sha256.algorithm();
        let sig_alg = der::seq(&[&der::oid("1.2.840.113549.1.1.11")]);
        let signed_attrs = der::tlv(tag::ctx(0), &attribute(CONTENT_TYPE, &der::oid(DATA)));
        let sig = der::octets(&[0x11, 0x22]);
        let other_attr = attribute("1.2.3.4", &der::octets(&[0x99]));
        let existing_unsigned = der::tlv(tag::ctx(1), &other_attr);
        let signer = der::seq(&[&der::int(1), &sid, &alg, &signed_attrs, &sig_alg, &sig, &existing_unsigned]);
        let encap = der::seq(&[&der::oid(DATA)]);
        let sd = der::seq(&[&der::int(1), &der::set_of(&[&alg]), &encap, &der::set_of(&[&signer])]);
        let cms = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &sd)]);

        let tok1 = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &der::seq(&[]))]);
        let tok2 = der::seq(&[&der::oid(SIGNED_DATA), &der::explicit(0, &der::seq(&[&der::int(1)]))]);

        let with_tok1 = attach_timestamp_token(&cms, &tok1).expect("first attach");
        let with_tok2 = attach_timestamp_token(&with_tok1, &tok2).expect("second attach replaces token in single [1]");

        // Inspect raw SignerInfo children: must have exactly one [1] unsignedAttrs element.
        let (ci, _) = Tlv::parse(&with_tok2).expect("valid cms");
        let sd_children = ci.children().expect("ci")[1].inner().expect("sd").children().expect("sd kids");
        let si_tlv = sd_children.last().expect("signerInfos").children().expect("set")[0];
        let si_kids = si_tlv.children().expect("si kids");
        let unsigned_fields: Vec<_> = si_kids.iter().filter(|t| t.tag == tag::ctx(1)).collect();
        assert_eq!(unsigned_fields.len(), 1, "SignerInfo must contain at most one [1] unsignedAttrs field");
        assert_eq!(unsigned_fields[0].children().expect("attrs").len(), 2, "other unsigned attr preserved alongside replaced timestamp token");

        let parsed = SignedData::parse(&with_tok2).expect("parsed SignedData");
        assert!(parsed.signer.timestamp);
        assert_eq!(parsed.signer.timestamp_token.as_deref(), Some(tok2.as_slice()));
    }

    #[test]
    fn build_preserves_high_bit_certificate_serial_verbatim_in_sid_and_ess() -> Result<(), Box<dyn std::error::Error>> {
        use crate::der::Time;
        use crate::x509::Name;

        let key = PrivateKey::generate_p256()?;
        let name = Name::build("High-Bit Serial Signer", "", "", "", "");
        let from = Time { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
        let mut cert = Certificate::self_signed(&name, &key, from, 1, &[1])?;
        let neg_serial = vec![0xEA, 0xE4, 0x80, 0x7F, 0xC7, 0x49, 0x4C, 0x35, 0x8D, 0x58];
        cert.serial = neg_serial.clone();

        let digest = DigestAlg::Sha256.digest(&[b"hello"]);
        let cms_bytes = sign_detached(&key, &cert, &[], DigestAlg::Sha256, &digest)?;
        let parsed = SignedData::parse(&cms_bytes)?;
        assert_eq!(parsed.signer.sid, SignerId::IssuerSerial { issuer: cert.issuer.raw.clone(), serial: neg_serial.clone() });
        assert!(parsed.verify_signature(&cert, &digest)?);

        let expected_tlv = der::tlv(tag::INTEGER, &neg_serial);
        let padded_tlv = der::uint(&neg_serial);
        let signed_attrs = parsed.signer.signed_attrs.as_deref().ok_or("missing signed_attrs")?;
        assert!(
            signed_attrs.windows(expected_tlv.len()).any(|w| w == expected_tlv.as_slice()),
            "ESSCertIDv2 must encode the certificate serial verbatim"
        );
        assert!(
            !signed_attrs.windows(padded_tlv.len()).any(|w| w == padded_tlv.as_slice()),
            "ESSCertIDv2 must not prepend a leading 0x00 to a high-bit certificate serial"
        );
        Ok(())
    }
}
