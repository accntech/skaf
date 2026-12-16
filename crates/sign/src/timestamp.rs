//! RFC 3161 timestamp queries and tokens.
//!
//! Transport-free by design: callers encode a request, send it through an explicitly
//! configured authority at the application boundary, and validate the returned DER response
//! before the token is attached to a CMS signature. [`respond`] is the TSA-side signer, used
//! by the deterministic test authority and by a locally configured stamping identity.

use crate::cms::SignedData;
use crate::der::{self, Tlv, tag};
use crate::keys::{DigestAlg, PrivateKey};
use crate::x509::Certificate;
use crate::{SignError, Time};

const TST_INFO: &str = "1.2.840.113549.1.9.16.1.4";
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_TOKEN: usize = 2 * 1024 * 1024;
#[cfg(test)]
const MAX_REQUEST: usize = 1024 * 1024;

/// RFC 3161 request data. `nonce` is optional but recommended for online requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampQuery {
    pub digest: DigestAlg,
    pub imprint: Vec<u8>,
    pub policy: Option<String>,
    pub nonce: Option<u64>,
    pub certificate_request: bool,
}

/// Identity and digest algorithm used by a timestamp authority to sign tokens.
pub struct TimestampSigner<'a> {
    pub key: &'a PrivateKey,
    pub certificate: &'a Certificate,
    pub chain: &'a [Certificate],
    pub digest: DigestAlg,
}

/// Issuance details for one timestamp response.
pub struct TimestampIssuance<'a> {
    pub query: &'a TimestampQuery,
    pub policy: &'a str,
    pub generation_time: Time,
    pub serial: u64,
}

impl TimestampQuery {
    pub fn new(digest: DigestAlg, imprint: Vec<u8>) -> Result<Self, SignError> {
        if imprint.len() != digest.output_len() {
            return Err(SignError::Malformed("RFC 3161 imprint length does not match its digest algorithm".into()));
        }
        Ok(Self { digest, imprint, policy: None, nonce: None, certificate_request: true })
    }

    /// Encode a DER `TimeStampReq` (RFC 3161 §2.4.1).
    pub fn encode(&self) -> Result<Vec<u8>, SignError> {
        validate_imprint(self.digest, &self.imprint)?;
        let algorithm = self.digest.algorithm();
        let imprint = der::seq(&[&algorithm, &der::octets(&self.imprint)]);
        let version = der::int(1);
        let policy = self.policy.as_deref().map(der::try_oid).transpose()?;
        let nonce = self.nonce.map(der::int);
        let include_cert = self.certificate_request.then(|| der::boolean(true));
        let mut fields = Vec::with_capacity(5);
        fields.extend([version.as_slice(), imprint.as_slice()]);
        fields.extend([policy.as_deref(), nonce.as_deref(), include_cert.as_deref()].into_iter().flatten());
        Ok(der::seq(&fields))
    }
}

/// A validated RFC 3161 time-stamp token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimestampToken {
    pub raw: Vec<u8>,
    pub digest: DigestAlg,
    pub imprint: Vec<u8>,
    pub policy: String,
    pub serial: Vec<u8>,
    pub gen_time: Time,
    /// The TSTInfo nonce, when it has one that fits a `u64` (the size requests use).
    pub nonce: Option<u64>,
}

impl TimestampToken {
    /// The TSA's certificate, from the token's embedded certificates.
    pub fn signer_certificate(&self) -> Option<Certificate> {
        let token = SignedData::parse(&self.raw).ok()?;
        token.signer_certificate().cloned()
    }
}

/// A caller-supplied transport. The sign crate never creates sockets.
pub trait TimestampAuthority {
    fn timestamp(&self, request: &[u8]) -> Result<Vec<u8>, SignError>;
}

/// The certificates carried inside a token's CMS (for trust anchoring at validation time).
pub fn token_certs(raw: &[u8]) -> Vec<Certificate> {
    SignedData::parse(raw).map(|sd| sd.certificates).unwrap_or_default()
}

fn bad(message: impl Into<String>) -> SignError {
    SignError::Malformed(format!("RFC 3161: {}", message.into()))
}

/// Decode a `TimeStampReq` as [`TimestampQuery::encode`] wrote it.
pub fn parse_request(bytes: &[u8]) -> Result<TimestampQuery, SignError> {
    let query = craft_pkcs7::timestamp::parse_request(bytes).map_err(der::app_error)?;
    Ok(TimestampQuery {
        digest: query.digest.into(),
        imprint: query.imprint,
        policy: query.policy,
        nonce: query.nonce,
        certificate_request: query.certificate_request,
    })
}

/// Parse and validate a token (a bare CMS `ContentInfo`): TSTInfo content, bounded size, the
/// TSA's CMS signature and its message digest — but not the imprint, which callers compare
/// against the signed data they hold.
pub fn parse_token(raw: &[u8]) -> Result<TimestampToken, SignError> {
    Ok(verify_token(raw)?.0)
}

fn validate_imprint(digest: DigestAlg, bytes: &[u8]) -> Result<(), SignError> {
    if bytes.len() != digest.output_len() {
        return Err(SignError::Malformed("RFC 3161 imprint length does not match its digest algorithm".into()));
    }
    Ok(())
}

pub(crate) fn verify_token(raw: &[u8]) -> Result<(TimestampToken, SignedData), SignError> {
    if raw.is_empty() || raw.len() > MAX_TOKEN {
        return Err(bad("token is empty or exceeds the 2 MiB limit"));
    }
    let signed = SignedData::parse(raw)?;
    if signed.signer.content_type.as_deref() != Some(TST_INFO) {
        return Err(bad("token content is not TSTInfo"));
    }
    let info = signed.content.as_deref().ok_or_else(|| bad("token has no TSTInfo content"))?;
    let fields = Tlv::parse_all(info)?.expect(tag::SEQUENCE, "TSTInfo")?.children()?;
    let [version, policy, message, serial, generated, tail @ ..] = fields.as_slice() else {
        return Err(bad("TSTInfo is missing a required field"));
    };
    if version.u64()? != 1 {
        return Err(bad("unsupported TSTInfo version"));
    }
    let imprint_fields = message.expect(tag::SEQUENCE, "message imprint")?.children()?;
    let [algorithm, digest_bytes] = imprint_fields.as_slice() else {
        return Err(bad("message imprint must have an algorithm and digest"));
    };
    let algorithm = algorithm.expect(tag::SEQUENCE, "digest algorithm")?.children()?;
    let oid = algorithm.first().ok_or_else(|| bad("message imprint has no digest algorithm"))?.oid()?;
    let digest = DigestAlg::from_oid(&oid).ok_or_else(|| bad("unsupported imprint digest algorithm"))?;
    let imprint = digest_bytes.expect(tag::OCTET_STRING, "message imprint digest")?.value;
    validate_imprint(digest, imprint)?;
    let serial = serial.expect(tag::INTEGER, "serial number")?.uint_bytes();
    let gen_time = generated.time()?;
    let nonce = tail.iter().find(|field| field.tag == tag::INTEGER).and_then(|field| field.u64().ok());
    let content_digest = signed.signer.digest.digest(&[info]);
    if signed.signer.message_digest.as_deref() != Some(content_digest.as_slice()) {
        return Err(bad("token signed message digest does not match TSTInfo"));
    }
    let cert = signed.signer_certificate().ok_or_else(|| bad("TSA certificate is missing"))?;
    if !signed.verify_signature(cert, &content_digest)? {
        return Err(bad("TSA signature is invalid"));
    }
    let token =
        TimestampToken { raw: raw.to_vec(), digest, imprint: imprint.to_vec(), policy: policy.oid()?, serial: serial.to_vec(), gen_time, nonce };
    Ok((token, signed))
}

/// Parse and validate a `TimeStampResp`, including the CMS signature and message imprint.
pub fn parse_response(bytes: &[u8], query: &TimestampQuery) -> Result<TimestampToken, SignError> {
    if bytes.is_empty() || bytes.len() > MAX_RESPONSE {
        return Err(bad("response is empty or exceeds the 4 MiB limit"));
    }
    let response = Tlv::parse_all(bytes)?.expect(tag::SEQUENCE, "TimeStampResp")?;
    if response.value.is_empty() {
        return Err(bad("missing status"));
    }
    let (status_info, remaining) = Tlv::parse(response.value)?;
    let status_info = status_info.children()?;
    let status = status_info.first().ok_or_else(|| bad("missing status value"))?.u64()?;
    match status {
        0 | 1 => {}
        other => return Err(bad(format!("TSA rejected the request (status {other})"))),
    }
    if remaining.is_empty() {
        return Err(bad("granted response has no time-stamp token"));
    }
    let (signed, mut remaining) = Tlv::parse(remaining)?;
    while !remaining.is_empty() {
        (_, remaining) = Tlv::parse(remaining)?;
    }
    let token = parse_token(signed.raw)?;
    match query_mismatch(query, &token) {
        Some(reason) => Err(bad(reason)),
        None => Ok(token),
    }
}

fn query_mismatch(query: &TimestampQuery, token: &TimestampToken) -> Option<&'static str> {
    if (token.digest, token.imprint.as_slice()) != (query.digest, query.imprint.as_slice()) {
        Some("message imprint does not match the requested digest")
    } else if query.nonce.is_some_and(|expected| token.nonce != Some(expected)) {
        Some("time-stamp token does not carry the requested nonce")
    } else if query.policy.as_ref().is_some_and(|policy| policy != &token.policy) {
        Some("time-stamp token was issued under another policy than the one requested")
    } else {
        None
    }
}

/// The TSA side: sign a `TimeStampResp` for `query` at `gen_time`. Used by deterministic test
/// authorities and a locally configured stamping identity, never implied to be a remote TSA.
pub fn respond(signer: TimestampSigner<'_>, issuance: TimestampIssuance<'_>) -> Result<Vec<u8>, SignError> {
    let TimestampSigner { key, certificate: cert, chain, digest: alg } = signer;
    let TimestampIssuance { query, policy, generation_time: gen_time, serial } = issuance;
    validate_imprint(query.digest, &query.imprint)?;
    let mut info = vec![
        der::int(1),
        der::try_oid(policy)?,
        der::seq(&[&query.digest.algorithm(), &der::octets(&query.imprint)]),
        der::int(serial),
        gen_time.encode(),
    ];
    if let Some(nonce) = query.nonce {
        info.push(der::int(nonce));
    }
    let refs: Vec<&[u8]> = info.iter().map(Vec::as_slice).collect();
    let tst_info = der::seq(&refs);
    let token = crate::cms::sign_encapsulated(key, cert, chain, alg, TST_INFO, &tst_info)?;
    let status = der::seq(&[&der::int(0)]);
    Ok(der::seq(&[&status, &token]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips_with_options() {
        let imprint = DigestAlg::Sha256.digest(&[b"document"]);
        let mut q = TimestampQuery::new(DigestAlg::Sha256, imprint.clone()).unwrap();
        q.policy = Some("1.2.3.4".into());
        q.nonce = Some(42);
        let encoded = q.encode().unwrap();
        let parsed = parse_request(&encoded).unwrap();
        assert_eq!(parsed, q);
        // The encoded fields themselves.
        let fields = Tlv::parse_all(&encoded).unwrap().children().unwrap();
        assert_eq!(fields[0].u64().unwrap(), 1);
        assert_eq!(fields[1].children().unwrap()[1].value, imprint.as_slice());
        assert_eq!(fields[2].oid().unwrap(), "1.2.3.4");
        assert_eq!(fields[3].u64().unwrap(), 42);
        assert_eq!(fields[4].value, &[0xff]);
    }

    #[test]
    fn rejects_oversized_response_before_parsing() {
        let q = TimestampQuery::new(DigestAlg::Sha256, vec![0; 32]).unwrap();
        assert!(parse_response(&vec![0; MAX_RESPONSE + 1], &q).is_err());
        assert!(parse_request(&vec![0; MAX_REQUEST + 1]).is_err());
    }
}

#[cfg(test)]
mod request_parity {
    use super::*;
    // Original request reader: Justin John; algorithm support: Thorsten Hirsch.
    // Retained as an independent higher-level parser oracle (MIT OR Apache-2.0).
    fn legacy_request(bytes: &[u8]) -> Result<TimestampQuery, SignError> {
        if bytes.is_empty() || bytes.len() > MAX_REQUEST {
            return Err(bad("request is empty or exceeds the 1 MiB limit"));
        }
        let fields = Tlv::parse_all(bytes)?.expect(tag::SEQUENCE, "TimeStampReq")?.children()?;
        let mut it = fields.into_iter();
        let _version = it.next().ok_or_else(|| bad("missing version"))?.u64()?;
        let imprint = it.next().ok_or_else(|| bad("missing message imprint"))?.children()?;
        let alg_oid = imprint
            .first()
            .ok_or_else(|| bad("missing imprint algorithm"))?
            .children()?
            .first()
            .ok_or_else(|| bad("missing algorithm OID"))?
            .oid()?;
        let digest = DigestAlg::from_oid(&alg_oid).ok_or_else(|| bad("unsupported imprint digest algorithm"))?;
        let hash = imprint.get(1).ok_or_else(|| bad("missing imprint digest"))?.expect(tag::OCTET_STRING, "imprint digest")?.value.to_vec();
        let mut q = TimestampQuery::new(digest, hash)?;
        for f in it {
            match f.tag {
                tag::OID => q.policy = Some(f.oid()?),
                tag::INTEGER => q.nonce = Some(f.u64()?),
                tag::BOOLEAN => q.certificate_request = f.value.first() == Some(&0xFF),
                _ => {}
            }
        }
        Ok(q)
    }

    fn compare(bytes: &[u8]) {
        match (legacy_request(bytes), parse_request(bytes)) {
            (Ok(a), Ok(b)) => assert_eq!(a, b),
            (Err(a), Err(b)) => assert_eq!(format!("{a:?}"), format!("{b:?}")),
            other => panic!("request parity mismatch: {other:?}"),
        }
    }
    #[test]
    fn shared_request_preserves_algorithms_fields_errors_and_limits() {
        for digest in DigestAlg::ALL {
            let mut query = TimestampQuery::new(digest, digest.digest(&[b"fixture"])).unwrap();
            query.policy = Some("1.2.3.4".into());
            query.nonce = Some(u64::MAX);
            for cert in [false, true] {
                query.certificate_request = cert;
                let bytes = query.encode().unwrap();
                compare(&bytes);
                for len in 0..bytes.len() {
                    compare(&bytes[..len]);
                }
                for pos in 0..bytes.len() {
                    let mut changed = bytes.clone();
                    changed[pos] ^= 255;
                    compare(&changed);
                }
            }
        }
        compare(&vec![0; MAX_REQUEST]);
        compare(&vec![0; MAX_REQUEST + 1]);
    }
}
