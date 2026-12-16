//! X.509 certificates (RFC 5280): the fields signing and validation need, signature checks
//! along a chain, and a self-signed certificate builder for new digital IDs.

use crate::SignError;
use crate::der::{self, Time, Tlv, tag};
use crate::keys::{self, DigestAlg, PrivateKey, PublicKey};
use crate::pdf::{Detail, Fill};

const CN: &str = "2.5.4.3";
const C: &str = "2.5.4.6";
const O: &str = "2.5.4.10";
const OU: &str = "2.5.4.11";
const EMAIL: &str = "1.2.840.113549.1.9.1";

/// A distinguished name: (attribute OID, value) in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub attrs: Vec<(String, String)>,
    /// The DER encoding, compared byte for byte when matching issuers to subjects.
    pub raw: Vec<u8>,
}

impl Name {
    fn parse(t: &Tlv<'_>) -> Result<Name, SignError> {
        let names = t.expect(tag::SEQUENCE, "Name")?.children()?;
        let mut attrs = Vec::with_capacity(names.len());
        for name in names {
            for field in name.children()? {
                let values = field.children()?;
                let [key, value] = values.as_slice() else {
                    continue;
                };
                attrs.push((key.oid()?, value.text().unwrap_or_default()));
            }
        }
        Ok(Self { raw: t.raw.to_owned(), attrs })
    }

    fn get(&self, oid: &str) -> Option<&str> {
        self.attrs.iter().find(|(o, _)| o == oid).map(|(_, v)| v.as_str())
    }

    pub fn common_name(&self) -> Option<&str> {
        self.get(CN)
    }

    pub fn organization(&self) -> Option<&str> {
        self.get(O)
    }

    pub fn unit(&self) -> Option<&str> {
        self.get(OU)
    }

    pub fn email(&self) -> Option<&str> {
        self.get(EMAIL)
    }

    pub fn country(&self) -> Option<&str> {
        self.get(C)
    }

    /// The name Acrobat shows: the common name, else the organization, else the DN.
    pub fn display_name(&self) -> String {
        self.common_name().or(self.organization()).map(str::to_string).unwrap_or_else(|| self.display())
    }

    /// "CN=Ada Lovelace, O=Example, E=ada@example.com"
    pub fn display(&self) -> String {
        use std::fmt::Write;
        let mut formatted = String::new();
        for (oid, value) in &self.attrs {
            if !formatted.is_empty() {
                formatted.push_str(", ");
            }
            let name = match oid.as_str() {
                CN => "CN",
                C => "C",
                O => "O",
                OU => "OU",
                EMAIL => "E",
                "2.5.4.7" => "L",
                "2.5.4.8" => "ST",
                other => other,
            };
            let _ = write!(formatted, "{name}={value}");
        }
        formatted
    }

    /// A name from its parts (empty ones left out), in the usual order.
    pub fn build(cn: &str, ou: &str, o: &str, email: &str, country: &str) -> Name {
        let country = country.trim().to_ascii_uppercase();
        let country = if country.len() == 2 { country.as_str() } else { "" };
        let mut encoded_rdns = Vec::new();
        let mut attrs = Vec::new();
        for (oid, text) in [(C, country), (O, o), (OU, ou), (CN, cn), (EMAIL, email)] {
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let value = match oid {
                C => der::printable(text),
                EMAIL => der::ia5(text),
                _ => der::utf8(text),
            };
            let attribute = der::seq(&[&der::oid(oid), &value]);
            encoded_rdns.extend_from_slice(&der::tlv(tag::SET, &attribute));
            attrs.push((oid.to_owned(), text.to_owned()));
        }
        Name { attrs, raw: der::tlv(tag::SEQUENCE, &encoded_rdns) }
    }
}

/// A parsed certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    /// The whole DER encoding.
    pub raw: Vec<u8>,
    tbs: Vec<u8>,
    sig_alg: Vec<u8>,
    signature: Vec<u8>,
    pub serial: Vec<u8>,
    pub issuer: Name,
    pub subject: Name,
    pub not_before: Time,
    pub not_after: Time,
    pub public_key: PublicKey,
    /// Basic constraints: a CA certificate.
    pub is_ca: bool,
    /// Whether the certificate has a basicConstraints extension at all (old v1 roots don't).
    pub has_basic_constraints: bool,
    /// Basic constraints `pathLenConstraint`: how many CA certificates may follow this one
    /// before the end-entity certificate.
    pub path_len: Option<u32>,
    /// Key usage bits (bit 0 = digitalSignature, 1 = nonRepudiation, 5 = keyCertSign), if present.
    pub key_usage: Option<u16>,
    pub subject_key_id: Option<Vec<u8>>,
    /// Authority key identifier (2.5.29.35), when present.
    pub authority_key_id: Option<Vec<u8>>,
    /// Extended key usage OIDs (2.5.29.37), when present.
    pub extended_key_usage: Option<Vec<String>>,
    /// OCSP responder URLs from the Authority Information Access (1.3.6.1.5.5.7.1.1).
    pub ocsp_urls: Vec<String>,
    /// CRL distribution point URLs (2.5.29.31).
    pub crl_urls: Vec<String>,
    /// The `version` field: 0 for v1, 1 for v2, 2 for v3.
    pub version: u64,
    /// OIDs of extensions marked critical that Baya PDF does not process (RFC 5280 §4.2).
    pub unknown_critical: Vec<String>,
}

/// Extensions Baya PDF reads or may safely ignore when they are critical: the ones
/// `Extensions::read` handles, subject/issuer alternative names, and certificate policies
/// (accepted as any policy).
/// qcStatements (1.3.6.1.5.5.7.1.3) is included: RFC 3739 lets qualified (eIDAS and other national)
/// certificates mark it critical, and it declares the certificate's status rather than limiting
/// what the key may sign.
#[cfg(test)]
const PROCESSED_EXTENSIONS: [&str; 11] = [
    "2.5.29.19",
    "2.5.29.15",
    "2.5.29.14",
    "2.5.29.35",
    "2.5.29.37",
    "1.3.6.1.5.5.7.1.1",
    "2.5.29.31",
    "2.5.29.17",
    "2.5.29.18",
    "2.5.29.32",
    "1.3.6.1.5.5.7.1.3",
];

/// id-kp-timeStamping (RFC 5280 §4.2.1.12), required of a timestamp authority (RFC 3161 §2.3).
const EKU_TIME_STAMPING: &str = "1.3.6.1.5.5.7.3.8";

/// Extended key usages that allow signing documents: anyExtendedKeyUsage, emailProtection,
/// codeSigning, documentSigning (RFC 9336), Adobe Authentic Documents and Microsoft document
/// signing.
const DOCUMENT_SIGNING_EKUS: [&str; 6] =
    ["2.5.29.37.0", "1.3.6.1.5.5.7.3.4", "1.3.6.1.5.5.7.3.3", "1.3.6.1.5.5.7.3.36", "1.2.840.113583.1.1.5", "1.3.6.1.4.1.311.10.3.12"];

/// The certificate extensions `Certificate::parse` reads, gathered tolerantly: an
/// extension that does not parse leaves its field at the default instead of failing the
/// certificate (real-world issuers use encodings with edge cases, e.g. a single-URI CRL
/// distribution point whose `fullName [0]` is IMPLICIT over a bare GeneralName).
#[cfg(test)]
#[derive(Default)]
struct Extensions {
    is_ca: bool,
    has_basic_constraints: bool,
    path_len: Option<u32>,
    key_usage: Option<u16>,
    subject_key_id: Option<Vec<u8>>,
    authority_key_id: Option<Vec<u8>>,
    extended_key_usage: Option<Vec<String>>,
    ocsp_urls: Vec<String>,
    crl_urls: Vec<String>,
}

#[cfg(test)]
impl Extensions {
    fn read(&mut self, oid: &str, value: &Tlv<'_>) {
        match oid {
            "2.5.29.19" => {
                // Present at all, even when it doesn't parse: a malformed basicConstraints must
                // not make a certificate look like an old v1 root (which may issue). Unparsed,
                // it stays "not a CA".
                self.has_basic_constraints = true;
                let Ok(bc) = Tlv::parse_all(value.value) else { return };
                let fields = bc.children().unwrap_or_default();
                self.is_ca = fields.first().is_some_and(|b| b.tag == tag::BOOLEAN && b.value != [0]);
                // pathLenConstraint is the INTEGER after the optional cA BOOLEAN. One that is
                // present but unreadable (negative, too long) allows no CA below, not any number.
                self.path_len = fields.iter().find(|t| t.tag == tag::INTEGER).map(|t| t.u64().map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)));
            }
            "2.5.29.15" => {
                // A keyUsage that is present restricts the key even when it doesn't parse: an
                // unreadable one allows no usage at all, never every usage.
                self.key_usage = Some(0);
                let Ok(bits) = Tlv::parse_all(value.value) else { return };
                let Some((_, b)) = bits.value.split_first() else { return };
                // Bit 0 is the most significant bit of the first byte.
                let mut u = 0u16;
                for (i, byte) in b.iter().take(2).enumerate() {
                    for j in 0..8 {
                        if byte & (0x80 >> j) != 0 {
                            u |= 1 << (i * 8 + j);
                        }
                    }
                }
                self.key_usage = Some(u);
            }
            "2.5.29.14" => {
                if let Ok(ski) = Tlv::parse_all(value.value) {
                    self.subject_key_id = Some(ski.value.to_vec());
                }
            }
            // AuthorityKeyIdentifier: the [0] keyIdentifier inside.
            "2.5.29.35" => {
                if let Ok(aki) = Tlv::parse_all(value.value) {
                    self.authority_key_id = aki.children().ok().and_then(|c| c.into_iter().find(|t| t.tag == tag::ctx(0))).map(|t| t.value.to_vec());
                }
            }
            // ExtendedKeyUsage: a SEQUENCE OF OID. Like keyUsage, one that is present restricts
            // the key even when it doesn't parse: an unreadable one allows no purpose at all.
            "2.5.29.37" => {
                let purposes = Tlv::parse_all(value.value)
                    .ok()
                    .filter(|eku| eku.tag == tag::SEQUENCE)
                    .and_then(|eku| eku.children().ok())
                    .and_then(|c| c.iter().map(|t| t.oid().ok()).collect::<Option<Vec<_>>>());
                self.extended_key_usage = Some(purposes.unwrap_or_default());
            }
            // Authority Information Access: OCSP and CA-issuer locations.
            "1.3.6.1.5.5.7.1.1" => {
                let Ok(aia) = Tlv::parse_all(value.value) else { return };
                for access in aia.children().unwrap_or_default() {
                    let Ok(a) = access.children() else { continue };
                    if a.len() >= 2 && a[0].oid().ok().as_deref() == Some("1.3.6.1.5.5.7.48.1") && a[1].tag == tag::ctx_prim(6) {
                        self.ocsp_urls.push(String::from_utf8_lossy(a[1].value).into_owned());
                    }
                }
            }
            // CRL distribution points: full-name URIs.
            "2.5.29.31" => {
                let Ok(dps) = Tlv::parse_all(value.value) else { return };
                for dp in dps.children().unwrap_or_default() {
                    let Ok(fields) = dp.children() else { continue };
                    for field in fields {
                        if field.tag != tag::ctx(0) {
                            continue;
                        }
                        // distributionPoint [0] DistributionPointName, whose fullName choice is
                        // [0] IMPLICIT GeneralNames: the value is a run of GeneralNames, not a
                        // wrapped SEQUENCE (and often a single URI).
                        let Ok(name) = field.inner() else { continue };
                        if name.tag != tag::ctx(0) {
                            continue;
                        }
                        let mut rest = name.value;
                        while !rest.is_empty() {
                            let Ok((n, r)) = Tlv::parse(rest) else { break };
                            rest = r;
                            if n.tag == tag::ctx_prim(6) {
                                self.crl_urls.push(String::from_utf8_lossy(n.value).into_owned());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Certificate {
    pub fn parse(raw: &[u8]) -> Result<Certificate, SignError> {
        craft_pkcs7::x509::Certificate::parse(raw).map(Self::from_shared).map_err(crate::der::app_error)
    }

    pub(crate) fn from_shared(cert: craft_pkcs7::x509::Certificate) -> Self {
        let parsed = cert.into_parts();
        Self {
            raw: parsed.raw,
            tbs: parsed.tbs,
            sig_alg: parsed.sig_alg,
            signature: parsed.signature,
            serial: parsed.serial,
            issuer: Name { attrs: parsed.issuer.attrs, raw: parsed.issuer.raw },
            subject: Name { attrs: parsed.subject.attrs, raw: parsed.subject.raw },
            not_before: parsed.not_before,
            not_after: parsed.not_after,
            public_key: PublicKey::from_shared(parsed.public_key),
            is_ca: parsed.is_ca,
            has_basic_constraints: parsed.has_basic_constraints,
            path_len: parsed.path_len,
            key_usage: parsed.key_usage,
            subject_key_id: parsed.subject_key_id,
            authority_key_id: parsed.authority_key_id,
            extended_key_usage: parsed.extended_key_usage,
            ocsp_urls: parsed.ocsp_urls,
            crl_urls: parsed.crl_urls,
            version: parsed.version,
            unknown_critical: parsed.unknown_critical,
        }
    }

    // Original certificate reader retained as an independent parity oracle; see source history.
    #[cfg(test)]
    pub(crate) fn parse_legacy(raw: &[u8]) -> Result<Certificate, SignError> {
        let cert = Tlv::parse_all(raw)?.expect(tag::SEQUENCE, "Certificate")?;
        let parts = cert.children()?;
        let [tbs, sig_alg, sig] = parts.as_slice() else { return Err(SignError::Malformed("Certificate".into())) };
        let mut f = tbs.children()?.into_iter().peekable();
        // version [0] EXPLICIT INTEGER DEFAULT v1 (0); v3 is 2. Unreadable counts as v3, the
        // stricter reading (no v1-root exception in `may_issue`).
        let mut version = 0u64;
        if f.peek().is_some_and(|t| t.tag == tag::ctx(0)) {
            version = f.next().and_then(|v| v.inner().ok()).and_then(|v| v.u64().ok()).unwrap_or(2);
        }
        let serial = f.next().ok_or_else(|| SignError::Malformed("serial".into()))?.expect(tag::INTEGER, "serial")?.value.to_vec();
        let _inner_alg = f.next();
        let issuer = Name::parse(&f.next().ok_or_else(|| SignError::Malformed("issuer".into()))?)?;
        let validity = f.next().ok_or_else(|| SignError::Malformed("validity".into()))?.children()?;
        let [nb, na] = validity.as_slice() else { return Err(SignError::Malformed("validity".into())) };
        let subject = Name::parse(&f.next().ok_or_else(|| SignError::Malformed("subject".into()))?)?;
        let public_key = PublicKey::from_spki(&f.next().ok_or_else(|| SignError::Malformed("public key".into()))?)?;
        let mut ext = Extensions::default();
        let mut unknown_critical = Vec::new();
        for t in f {
            if t.tag != tag::ctx(3) {
                continue;
            }
            for ext_tlv in t.inner()?.children()? {
                let e = ext_tlv.children()?;
                let Some(o) = e.first().and_then(|o| o.oid().ok()) else { continue };
                let Some(value) = e.last().filter(|v| v.tag == tag::OCTET_STRING) else { continue };
                let critical = e.len() == 3 && e.get(1).is_some_and(|b| b.tag == tag::BOOLEAN && b.value != [0]);
                if critical && !PROCESSED_EXTENSIONS.contains(&o.as_str()) {
                    unknown_critical.push(o.clone());
                }
                // A malformed or unreadable extension must never reject the whole certificate:
                // unreadable ones are skipped and the fields they carry keep their defaults.
                ext.read(o.as_str(), value);
            }
        }
        let Extensions {
            is_ca,
            has_basic_constraints,
            path_len,
            key_usage,
            subject_key_id,
            authority_key_id,
            extended_key_usage,
            ocsp_urls,
            crl_urls,
        } = ext;
        Ok(Certificate {
            raw: raw.to_vec(),
            tbs: tbs.raw.to_vec(),
            sig_alg: sig_alg.raw.to_vec(),
            signature: sig.bits()?.to_vec(),
            serial,
            issuer,
            subject,
            not_before: nb.time()?,
            not_after: na.time()?,
            public_key,
            is_ca,
            has_basic_constraints,
            path_len,
            key_usage,
            subject_key_id,
            authority_key_id,
            extended_key_usage,
            ocsp_urls,
            crl_urls,
            version,
            unknown_critical,
        })
    }

    /// Why this certificate may not sign documents, if it may not (RFC 5280 §4.2.1.3,
    /// §4.2.1.12, §4.2): a key usage without digitalSignature or nonRepudiation, an extended key
    /// usage without a document-signing purpose, or a critical extension Baya PDF doesn't process.
    /// The sentences are wordings of this crate's, listed in [`WORDINGS`](crate::pdf::WORDINGS), so an
    /// interface reading in another language says them in it; only the extensions' own OIDs go in as
    /// they stand.
    pub fn signing_problem(&self) -> Option<Detail> {
        if !self.permits_signatures() {
            return Some(Detail::plain(
                "The signer's certificate does not allow digital signatures (its key usage has neither digital signature nor non-repudiation).",
            ));
        }
        if !self.has_purpose(|purpose| DOCUMENT_SIGNING_EKUS.contains(&purpose), true) {
            return Some(Detail::plain(
                "The signer's certificate is not issued for signing documents (its extended key usage has no document-signing purpose).",
            ));
        }
        (!self.unknown_critical.is_empty()).then(|| {
            Detail::of(
                "The signer's certificate has critical extensions Baya PDF does not recognize ({}).",
                Fill::Value(self.unknown_critical.join(", ")),
            )
        })
    }

    /// A timestamp needs explicit time-stamping usage and a certificate that can sign.
    pub fn may_timestamp(&self) -> bool {
        self.permits_signatures() && self.has_purpose(|purpose| purpose == EKU_TIME_STAMPING, false) && self.unknown_critical.is_empty()
    }

    fn permits_signatures(&self) -> bool {
        self.key_usage.is_none_or(|usage| usage & 0b11 != 0)
    }

    fn has_purpose(&self, matches: impl Fn(&str) -> bool, absent: bool) -> bool {
        self.extended_key_usage.as_ref().map_or(absent, |purposes| purposes.iter().any(|purpose| matches(purpose)))
    }

    /// [`signing_problem`](Self::signing_problem) as a clause that follows the certificate's
    /// name ("it is not issued for signing documents (…)"), for lists of digital IDs.
    pub fn signing_problem_clause(&self) -> Option<String> {
        let issue = self.signing_problem()?.message;
        let Some(clause) = issue.strip_prefix("The signer's certificate ") else {
            return Some(issue);
        };
        Some(format!("it {}", clause.strip_suffix('.').unwrap_or(clause)))
    }

    /// Issued by itself (subject = issuer and its own key verifies it).
    pub fn is_self_signed(&self) -> bool {
        self.issuer.raw == self.subject.raw && self.signed_by(&self.public_key)
    }

    /// Whether `key` verifies this certificate's signature.
    pub fn signed_by(&self, key: &PublicKey) -> bool {
        self.signature_check().is_some_and(|proof| proof.verifies(key))
    }

    fn signature_check(&self) -> Option<CertificateProof<'_>> {
        let algorithm = Tlv::parse_all(&self.sig_alg).ok()?;
        let (scheme, digest) = keys::signature_algorithm(&algorithm).ok()?;
        let data = match scheme {
            keys::Scheme::Ed25519 => CertificateData::Message(&self.tbs),
            _ => {
                let digest = digest?;
                CertificateData::Digest(digest, digest.digest(&[&self.tbs]))
            }
        };
        Some(CertificateProof { scheme, data, signature: &self.signature })
    }

    /// Whether this certificate may issue certificates (RFC 5280 §4.2.1.9, §4.2.1.3): it is a
    /// CA by its basic constraints, and if it has a key usage, that includes `keyCertSign`. A
    /// self-signed v1 or v2 certificate (an old root, which predates extensions) with no basic
    /// constraints counts as a CA; a v3 certificate must say it is one.
    pub fn may_issue(&self) -> bool {
        const SIGN_CERTIFICATES: u16 = 1 << 5;
        if self.key_usage.is_some_and(|usage| usage & SIGN_CERTIFICATES == 0) {
            return false;
        }
        self.is_ca || (self.version < 2 && !self.has_basic_constraints && self.is_self_signed())
    }

    /// Valid at `t`.
    pub fn valid_at(&self, t: Time) -> bool {
        self.not_before <= t && t <= self.not_after
    }

    /// The display name Acrobat uses: the common name, else the organization, else the DN.
    pub fn display_name(&self) -> String {
        self.subject.display_name()
    }

    /// SHA-256 fingerprint as upper-case hex pairs.
    pub fn fingerprint(&self) -> String {
        use std::fmt::Write as _;
        let bytes = DigestAlg::Sha256.digest(&[&self.raw]);
        let mut text = String::with_capacity(bytes.len() * 3);
        for byte in bytes {
            if !text.is_empty() {
                text.push(' ');
            }
            let _ = write!(text, "{byte:02X}");
        }
        text
    }

    pub fn serial_hex(&self) -> String {
        self.serial.iter().map(|b| format!("{b:02X}")).collect()
    }

    /// A self-signed certificate for `key`: what Acrobat's "Create a new digital ID ▸ save to
    /// file" makes. Valid from `from` for `years`; usable for signing (digital signature and
    /// non-repudiation).
    pub fn self_signed(name: &Name, key: &PrivateKey, from: Time, years: u32, serial: &[u8]) -> Result<Certificate, SignError> {
        let end_year = from
            .year
            .checked_add(years)
            .filter(|year| *year <= 9999)
            .ok_or_else(|| SignError::Malformed("certificate validity exceeds the supported calendar range".into()))?;
        let until = Time { year: end_year, ..from };
        let validity = der::seq(&[&from.encode(), &until.encode()]);
        let digest = key.preferred_digest();
        let algorithm = key.signature_algorithm(digest);
        let public_key = key.public_key().spki();
        let extensions = signing_extensions(&public_key);
        let identity = name.raw.as_slice();
        let certificate =
            der::seq(&[&der::explicit(0, &der::int(2)), &der::uint(serial), &algorithm, identity, &validity, identity, &public_key, &extensions]);
        let signature = der::bit_string(&key.sign(digest, &certificate)?);
        Self::parse(&der::seq(&[&certificate, &algorithm, &signature]))
    }
}

struct CertificateProof<'a> {
    scheme: keys::Scheme,
    data: CertificateData<'a>,
    signature: &'a [u8],
}

enum CertificateData<'a> {
    Message(&'a [u8]),
    Digest(DigestAlg, Vec<u8>),
}

impl CertificateProof<'_> {
    fn verifies(&self, key: &PublicKey) -> bool {
        match &self.data {
            CertificateData::Message(message) => key.verify_message(self.scheme, message, self.signature),
            CertificateData::Digest(algorithm, digest) => key.verify(self.scheme, *algorithm, digest, self.signature),
        }
        .unwrap_or(false)
    }
}

fn signing_extensions(subject_key: &[u8]) -> Vec<u8> {
    fn extension(oid: &str, critical: bool, value: &[u8]) -> Vec<u8> {
        let oid = der::oid(oid);
        let value = der::octets(value);
        if critical { der::seq(&[&oid, &der::boolean(true), &value]) } else { der::seq(&[&oid, &value]) }
    }
    // The certificate permits digital signatures and non-repudiation, plus emailProtection
    // and Adobe's document signing extended usage.
    let usage = der::tlv(tag::BIT_STRING, &[6, 0b1100_0000]);
    let key_id = der::octets(&DigestAlg::Sha1.digest(&[subject_key]));
    let extended = der::seq(&[&der::oid("1.3.6.1.5.5.7.3.4"), &der::oid("1.2.840.113583.1.1.5")]);
    der::explicit(
        3,
        &der::seq(&[&extension("2.5.29.15", true, &usage), &extension("2.5.29.14", false, &key_id), &extension("2.5.29.37", false, &extended)]),
    )
}

/// The subject alone, to name a certificate `Certificate::parse` rejects (one with a key type
/// Baya PDF doesn't support, say). `None` when even that can't be read.
pub fn subject_of(raw: &[u8]) -> Option<Name> {
    let certificate = Tlv::parse_all(raw).ok()?.expect(tag::SEQUENCE, "Certificate").ok()?;
    let (signed_data, _) = Tlv::parse(certificate.value).ok()?;
    let (first, remainder) = Tlv::parse(signed_data.value).ok()?;
    let mut fields = if first.tag == tag::ctx(0) { remainder } else { signed_data.value };
    // Serial number, signature algorithm, issuer and validity precede the subject.
    for _ in 0..4 {
        (_, fields) = Tlv::parse(fields).ok()?;
    }
    let (subject, _) = Tlv::parse(fields).ok()?;
    Name::parse(&subject).ok()
}

/// The chain from `leaf` up through `pool`, as far as issuers can be found and may issue: each
/// issuer's key verifies the certificate below it, it is a CA allowed to sign certificates, it
/// has no critical extension Baya PDF doesn't process (unless it is self-signed), its
/// `pathLenConstraint` allows the CA certificates below it, and (when `at` is given) it was valid
/// then. Stops at a self-signed certificate. Certificates embedded in a document are in `pool`
/// too, so an ordinary end-entity certificate must never be accepted as an issuer.
pub fn build_chain<'a>(leaf: &'a Certificate, pool: impl IntoIterator<Item = &'a Certificate> + Clone, at: Option<Time>) -> Vec<&'a Certificate> {
    build_chain_noted(leaf, pool, at).0
}

/// [`build_chain`], and why it stopped where it did if a certificate that matched the issuer by
/// name and signature was refused.
///
/// The reason is a whole sentence of ours, listed in [`WORDINGS`](crate::pdf::WORDINGS), with the two
/// certificates' own names put in afterwards, so an interface reading in another language says it in
/// it.
pub fn build_chain_noted<'a>(
    leaf: &'a Certificate,
    pool: impl IntoIterator<Item = &'a Certificate> + Clone,
    at: Option<Time>,
) -> (Vec<&'a Certificate>, Option<Detail>) {
    let mut by_subject: std::collections::HashMap<&[u8], Vec<&Certificate>> = std::collections::HashMap::new();
    for cert in pool {
        by_subject.entry(&cert.subject.raw).or_default().push(cert);
    }
    let mut chain = vec![leaf];
    let mut current = leaf;
    let mut refused = None;
    while chain.len() < 10 && current.issuer.raw != current.subject.raw {
        let Some(candidates) = by_subject.get(current.issuer.raw.as_slice()) else { break };
        let Some(proof) = current.signature_check() else { break };
        let mut accepted = None;
        for &candidate in candidates {
            if chain.contains(&candidate) || !proof.verifies(&candidate.public_key) {
                continue;
            }
            if let Some(reason) = issuer_problem(candidate, chain.len() - 1, at) {
                refused = Some(Detail::of(reason, Fill::Names(candidate.display_name(), current.display_name())));
            } else {
                accepted = Some(candidate);
                break;
            }
        }
        let Some(candidate) = accepted else { break };
        chain.push(candidate);
        refused = None;
        current = candidate;
    }
    (chain, refused)
}

fn issuer_problem(candidate: &Certificate, below: usize, at: Option<Time>) -> Option<&'static str> {
    if !candidate.may_issue() {
        Some("The certificate of {} is not a CA certificate that may issue certificates, so it is not used to vouch for {}.")
    } else if !candidate.unknown_critical.is_empty() && !candidate.is_self_signed() {
        Some("The certificate of {} has critical extensions Baya PDF does not recognize, so it is not used to vouch for {}.")
    } else if candidate.path_len.is_some_and(|len| below > len as usize) {
        Some("The certificate of {} does not allow this many CA certificates below it (path length), so it is not used to vouch for {}.")
    } else if at.is_some_and(|date| !candidate.valid_at(date)) {
        Some("The certificate of {} was not valid at the time of signing, so it is not used to vouch for {}.")
    } else {
        None
    }
}

/// Whether `bytes` hold PEM. PEM may start with explanatory text, even text that begins with a
/// "0" (0x30), which is also the first byte of every DER certificate.
pub(crate) fn is_pem(bytes: &[u8]) -> bool {
    bytes.windows(10).any(|w| w == b"-----BEGIN")
}

/// Certificates from a file: DER, or PEM with one or more `CERTIFICATE` blocks (`.cer`, `.crt`,
/// `.pem`, Acrobat's `.fdf`-free exports), or a PKCS #7 bundle (`.p7b`, `.p7c`) in DER or as a
/// PEM `PKCS7`/`CMS` block, as Windows, Acrobat and certificate authorities export chains.
pub fn load_certificates(bytes: &[u8]) -> Result<Vec<Certificate>, SignError> {
    if bytes.first() == Some(&0x30) && !is_pem(bytes) {
        return Certificate::parse(bytes).map(|cert| vec![cert]).or_else(|original| crate::cms::certificate_bundle(bytes).map_err(|_| original));
    }
    use base64::Engine;
    let mut certificates = Vec::new();
    let mut active = None;
    let mut encoded = Vec::new();
    for raw in bytes.split(|&byte| byte == b'\n') {
        let line = raw.trim_ascii();
        if let Some(label) = line.strip_prefix(b"-----BEGIN ").and_then(|line| line.strip_suffix(b"-----")) {
            if active.is_some() {
                return Err(SignError::Malformed("a PEM block is not closed".into()));
            }
            if matches!(label, b"CERTIFICATE" | b"PKCS7" | b"CMS") {
                active = Some(label);
                encoded.clear();
            }
        } else if let Some(label) = line.strip_prefix(b"-----END ").and_then(|line| line.strip_suffix(b"-----")) {
            if active != Some(label) {
                continue;
            }
            active = None;
            let der = base64::engine::general_purpose::STANDARD
                .decode(&encoded)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&encoded))
                .map_err(|_| SignError::Malformed("PEM base64".into()))?;
            if label == b"CERTIFICATE" {
                certificates.push(Certificate::parse(&der)?);
            } else {
                certificates.extend(crate::cms::certificate_bundle(&der)?);
            }
        } else if active.is_some() {
            encoded.extend(line.iter().copied().filter(|byte| !byte.is_ascii_whitespace()));
        }
    }
    if active.is_some() {
        return Err(SignError::Malformed("a PEM block is not closed".into()));
    }
    if certificates.is_empty() {
        return Err(SignError::Malformed("no certificate found (expected DER, PEM or a PKCS #7 bundle)".into()));
    }
    Ok(certificates)
}

/// The certificate as PEM text (Export certificate).
pub fn to_pem(cert: &Certificate) -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&cert.raw);
    let mut result = String::with_capacity(encoded.len() + encoded.len().div_ceil(64) + 57);
    result.push_str("-----BEGIN CERTIFICATE-----\n");
    for offset in (0..encoded.len()).step_by(64) {
        result.push_str(&encoded[offset..(offset + 64).min(encoded.len())]);
        result.push('\n');
    }
    if encoded.is_empty() {
        result.push('\n');
    }
    result.push_str("-----END CERTIFICATE-----\n");
    result
}

#[cfg(test)]
mod xfa_ext_tests {
    use super::*;

    #[test]
    fn a_single_uri_crl_distribution_point_is_read() {
        // The real extnValue of the Entrust Class 3 Client CA: DistributionPoints with one
        // full-name URI. `fullName [0]` is IMPLICIT over GeneralNames, so with a single
        // GeneralName there is no inner SEQUENCE — a run of one element.
        let uri = b"http://crl.entrust.net/2048ca.crl";
        let value = der::seq(&[&der::seq(&[&der::tlv(tag::ctx(0), &der::tlv(tag::ctx(0), &der::tlv(tag::ctx_prim(6), uri)))])]);
        let wrapped = der::tlv(tag::OCTET_STRING, &value);
        let extn = Tlv::parse_all(&wrapped).unwrap();
        let mut ext = Extensions::default();
        ext.read("2.5.29.31", &extn);
        assert_eq!(ext.crl_urls, vec!["http://crl.entrust.net/2048ca.crl".to_string()]);
        // Two URIs in one full-name run.
        let names = [der::tlv(tag::ctx_prim(6), uri), der::tlv(tag::ctx_prim(6), b"http://crl2.example/x.crl")].concat();
        let two = der::seq(&[&der::seq(&[&der::tlv(tag::ctx(0), &der::tlv(tag::ctx(0), &names))])]);
        let wrapped = der::tlv(tag::OCTET_STRING, &two);
        let extn = Tlv::parse_all(&wrapped).unwrap();
        let mut ext = Extensions::default();
        ext.read("2.5.29.31", &extn);
        assert_eq!(ext.crl_urls.len(), 2);
    }

    #[test]
    fn a_malformed_extension_is_skipped_not_fatal() {
        for garbage in [b"".as_slice(), &[0xFF, 0xFF, 0xFF], &[0x30, 0x99], b"not der"] {
            let wrapped = der::tlv(tag::OCTET_STRING, garbage);
            let extn = Tlv::parse_all(&wrapped).unwrap();
            for oid in ["2.5.29.19", "2.5.29.15", "2.5.29.14", "2.5.29.35", "2.5.29.37", "1.3.6.1.5.5.7.1.1", "2.5.29.31"] {
                let mut ext = Extensions::default();
                ext.read(oid, &extn); // must not panic and must leave defaults
                assert!(ext.ocsp_urls.is_empty() && ext.crl_urls.is_empty() && !ext.is_ca);
            }
        }
    }
}

#[cfg(test)]
mod shared_certificate_tests {
    use super::*;

    #[test]
    fn shared_certificate_matches_retained_parser_and_error_policy() {
        let compare = |bytes: &[u8]| match (Certificate::parse(bytes), Certificate::parse_legacy(bytes)) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => assert_eq!(format!("{a:?}"), format!("{b:?}")),
            _ => panic!("shared and retained certificate parsers disagree"),
        };
        for fixture in [
            include_bytes!("../tests/data/ec-p256.p12").as_slice(),
            include_bytes!("../tests/data/ec-p384.p12").as_slice(),
            include_bytes!("../tests/data/rsa-aes.p12").as_slice(),
        ] {
            let id = crate::pkcs12::open(fixture, "test").unwrap();
            let raw = &id.certificate.raw;
            compare(raw);
            for end in 0..raw.len() {
                compare(&raw[..end]);
            }
            for i in 0..raw.len() {
                let mut changed = raw.clone();
                changed[i] ^= 0x80;
                compare(&changed);
            }
        }
    }
}
