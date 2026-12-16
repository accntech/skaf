use super::changes::classify_changes;
use super::listing::{DigestCache, Field, list, sig_fields, text};
use super::locks::{Locked, locked_fields};
use super::types::{Detail, Fill, Modification, Status, TrustSource, TrustStore, kind};
use super::{
    Certificate, Dict, DigestAlg, Document, HashSet, ObjRef, Object, SignError, SignatureInfo, SignedData, Time, build_chain, build_chain_noted,
};

/// Inputs and output target for validating one signature or document timestamp.
pub(super) struct SignatureValidation<'a> {
    pub(super) doc: &'a Document,
    pub(super) bytes: &'a [u8],
    pub(super) trust: &'a TrustStore,
    pub(super) field: Option<&'a Field>,
    pub(super) stamp_ref: Option<ObjRef>,
    pub(super) info: &'a mut SignatureInfo,
    pub(super) cache: &'a DigestCache,
}

/// Cryptographically verified signature material before chain, trust, and change checks.
struct VerifiedSignature<'a> {
    covered: usize,
    certificate: Certificate,
    embedded: &'a [Certificate],
    cms_time: Option<Time>,
    unverified_time: Option<Time>,
}

/// Most signature fields whose locks are compared for a signature that is not listed under any of
/// the fields ending its signed revision; past it the locks are left undecided. Each costs a walk of
/// the form, and a real revision ends with one signature.
const MAX_UNBOUND_CANDIDATES: usize = 4;

/// Validate one signature dictionary.
pub fn validate(doc: &Document, bytes: &[u8], trust: &TrustStore, field: &str) -> Option<SignatureInfo> {
    list(doc, bytes, trust).into_iter().find(|s| s.field == field)
}

pub(super) fn unhex(source: &[u8]) -> Option<Vec<u8>> {
    let mut result = Vec::new();
    let mut high = None;
    for byte in source.iter().copied().filter(|byte| !byte.is_ascii_whitespace()) {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => return None,
        };
        if let Some(first) = high.take() {
            result.push(first | digit);
        } else {
            high = Some(digit << 4);
        }
    }
    result.extend(high);
    Some(result)
}

fn read_value<T>(doc: &Document, value: &Object, read: impl FnOnce(&Object) -> T) -> T {
    match value {
        Object::Ref(_) => read(&doc.resolve(value)),
        value => read(value),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ByteRange([usize; 4]);

impl ByteRange {
    fn read(doc: &Document, dict: &Dict) -> Option<Self> {
        read_value(doc, dict.get(b"ByteRange")?, |value| {
            let [a, b, c, d] = value.as_array()?.as_slice() else { return None };
            let offset = |object| {
                read_value(doc, object, |value| {
                    match value {
                        Object::Int(integer) => usize::try_from(*integer).ok(),
                        // Preserve writers that serialize integral offsets as reals. The
                        // integer cast must be exact and its upper bound is exclusive.
                        Object::Real(real) if *real >= 0.0 && *real < 2.0f64.powi(usize::BITS as i32) && real.fract() == 0.0 => Some(*real as usize),
                        _ => None,
                    }
                })
            };
            Some(Self([offset(a)?, offset(b)?, offset(c)?, offset(d)?]))
        })
    }

    fn end(self) -> Option<usize> {
        self.0[2].checked_add(self.0[3])
    }

    fn regions(self, bytes: &[u8]) -> Option<(usize, usize, usize)> {
        let [origin, left, right, _] = self.0;
        let end = self.end()?;
        (origin == 0 && end <= bytes.len() && right.checked_sub(left)? >= 2).then_some((left, right, end))
    }
}

#[derive(Clone, Copy)]
enum CoveredError {
    MissingRange,
    MismatchedRange,
    WrongContents,
    NonHex,
}

impl CoveredError {
    fn detail(self, timestamp: bool) -> Detail {
        let prefix = match (self, timestamp) {
            (Self::MissingRange, false) => "The signature has no valid byte range.",
            (Self::MissingRange, true) => "The timestamp has no valid byte range.",
            (Self::MismatchedRange, false) => "The signature's byte range does not match the file.",
            (Self::MismatchedRange, true) => "The timestamp's byte range does not match the file.",
            (Self::WrongContents, false) => "The signature's byte range does not exclude exactly its contents.",
            (Self::WrongContents, true) => "The timestamp's byte range does not exclude exactly its contents.",
            (Self::NonHex, false) => "The signature contents are not hexadecimal.",
            (Self::NonHex, true) => "The timestamp contents are not hexadecimal.",
        };
        Detail::plain(prefix)
    }
}

struct RevisionSignature {
    dict: Dict,
    reference: Option<ObjRef>,
}

struct CoveredRevision {
    doc: Document,
    value: RevisionSignature,
    regions: (usize, usize, usize),
    contents: Vec<u8>,
}

impl CoveredRevision {
    fn read(context: &SignatureValidation<'_>, mut doc: Document, mut value: RevisionSignature) -> Result<Self, CoveredError> {
        let range = ByteRange::read(&doc, &value.dict).ok_or(CoveredError::MissingRange)?;
        let regions @ (left, right, covered) = range.regions(context.bytes).ok_or(CoveredError::MismatchedRange)?;
        let contents = unhex(hex_payload(context.bytes, left, right).ok_or(CoveredError::WrongContents)?).ok_or(CoveredError::NonHex)?;
        if !whole_file(context.bytes, covered) {
            doc = context.cache.revision(context.doc, context.bytes, covered).ok_or(CoveredError::MismatchedRange)?;
            value = find_sig_in_revision(&doc, context.field, context.stamp_ref).ok_or(CoveredError::MismatchedRange)?;
            if ByteRange::read(&doc, &value.dict) != Some(range) {
                return Err(CoveredError::MismatchedRange);
            }
        }
        let encoded = hex_payload(doc.bytes(), left, right).ok_or(CoveredError::WrongContents)?;
        let expected = if encoded == &context.bytes[left + 1..right - 1] { None } else { Some(unhex(encoded).ok_or(CoveredError::WrongContents)?) };
        let expected = expected.as_deref().unwrap_or(&contents);
        if !contents_match(&doc, &value.dict, expected) {
            return Err(CoveredError::WrongContents);
        }
        Ok(Self { doc, value, regions, contents })
    }
}

fn hex_payload(bytes: &[u8], left: usize, right: usize) -> Option<&[u8]> {
    let [b'<', content @ .., b'>'] = bytes.get(left..right)? else { return None };
    Some(content)
}

/// A document timestamp dictionary: `/SubFilter /ETSI.RFC3161`, typed `/DocTimeStamp`
/// (ISO 32000-2 §12.8.5) or, as older writers have it, `/Sig`.
pub(super) fn is_doc_timestamp(d: &Dict) -> bool {
    d.name(b"SubFilter") == Some(b"ETSI.RFC3161") && matches!(d.name(b"Type"), Some(b"DocTimeStamp" | b"Sig"))
}

/// The DocMDP permission level (`/P`, 1 to 3) that signature value `v` asks for in its `/Reference`,
/// or `None` when it asks for none.
fn docmdp_reference(doc: &Document, v: &Dict) -> Option<u8> {
    read_value(doc, v.get(b"Reference")?, |array| {
        array.as_array()?.iter().find_map(|entry| {
            read_value(doc, entry, |value| {
                let transform = value.as_dict()?;
                if transform.name(b"TransformMethod") != Some(b"DocMDP") {
                    return None;
                }
                let level =
                    transform.get(b"TransformParams").and_then(|params| read_value(doc, params, |params| params.as_dict()?.int(b"P"))).unwrap_or(2);
                Some(level.clamp(1, 3) as u8)
            })
        })
    })
}

/// A DocMDP reference names an object in the signed revision, including when that reference
/// resolves through a repaired generation. Inline values are matched only against inline names.
fn names_certification(doc: &Document, signature: &RevisionSignature) -> bool {
    let Some(root) = doc.root().map(|reference| doc.get(reference)) else { return false };
    let Some(perms) = root.as_dict().and_then(|catalog| catalog.get(b"Perms")) else { return false };
    read_value(doc, perms, |perms| {
        let Some(named) = perms.as_dict().and_then(|dict| dict.get(b"DocMDP")) else { return false };
        let same_slot = named.as_ref().map(|r| r.num) == signature.reference.map(|r| r.num);
        same_slot && read_value(doc, named, |object| object.as_dict() == Some(&signature.dict))
    })
}

fn set_certification(doc: &Document, signature: &RevisionSignature, info: &mut SignatureInfo) {
    const NOTE: &str = "This signature carries certification permissions, but the document does not name it as its certification, so it is checked as an approval signature.";
    let asked = docmdp_reference(doc, &signature.dict);
    info.certify = asked.filter(|_| names_certification(doc, signature));
    info.details.retain(|detail| detail.pattern != NOTE);
    if asked.is_some() && info.certify.is_none() {
        info.details.push(Detail::plain(NOTE));
    }
}

/// Whether `covered` spans the entire file (ignoring trailing whitespace and NUL padding).
fn whole_file(bytes: &[u8], covered: usize) -> bool {
    matches!(bytes.get(covered..), Some(tail) if tail.iter().all(|&byte|byte==0||byte.is_ascii_whitespace()))
}

fn contents_match(doc: &Document, dict: &Dict, expected: &[u8]) -> bool {
    dict.get(b"Contents").is_some_and(|content| {
        read_value(doc, content, |content| {
            content
                .as_string()
                .is_some_and(|string| if string.hex { string.bytes == expected } else { unhex(&string.bytes).is_some_and(|bytes| bytes == expected) })
        })
    })
}

/// Locate the signature or standalone timestamp dictionary in an earlier revision `rev`.
fn find_sig_in_revision(rev: &Document, field: Option<&Field>, stamp_ref: Option<ObjRef>) -> Option<RevisionSignature> {
    if let Some(field) = field {
        let mut matches = sig_fields(rev).into_iter().filter(|candidate| same_field(field, candidate));
        let only = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        return Some(RevisionSignature { dict: only.signature(rev)?, reference: only.dict.reference(b"V") });
    }
    let reference = stamp_ref?;
    let value = rev.try_get(reference.num).ok()?;
    let dict = value.as_dict().filter(|dict| is_doc_timestamp(dict))?.clone();
    Some(RevisionSignature { dict, reference: Some(ObjRef::new(reference.num, rev.generation(reference.num))) })
}

fn same_field(field: &Field, candidate: &Field) -> bool {
    field.r == candidate.r && (field.r.is_some() || field.name == candidate.name)
}

/// The earliest historical value that holds signature data. Empty placeholders preceding the
/// signature are skipped, while a present but malformed signature still gets checked.
fn earliest_signed_dict(context: &SignatureValidation<'_>, v: &Dict) -> (Document, RevisionSignature) {
    let mut ends = context.doc.revision_ends();
    ends.pop();
    for end in ends.into_iter().filter(|&end| !whole_file(context.bytes, end) && end < context.bytes.len()) {
        let Some(revision) = context.cache.revision(context.doc, context.bytes, end) else { continue };
        if let Some(signature) = find_sig_in_revision(&revision, context.field, context.stamp_ref)
            && has_signature_bytes(&revision, &signature.dict)
        {
            return (revision, signature);
        }
    }
    let reference = context.field.and_then(|f| f.dict.reference(b"V")).or(context.stamp_ref);
    (context.doc.clone(), RevisionSignature { dict: v.clone(), reference })
}

fn has_signature_bytes(doc: &Document, signature: &Dict) -> bool {
    signature.get(b"Contents").is_some_and(|contents| {
        read_value(doc, contents, |contents| match contents.as_string() {
            Some(string) if string.hex => string.bytes.iter().any(|&byte| byte != 0),
            Some(string) => string.bytes.iter().any(|&byte| !byte.is_ascii_whitespace() && byte != b'0'),
            None => !matches!(contents, Object::Null),
        })
    })
}

/// Validate a signature field's dictionary `v` and record the verdict in `context.info`.
pub(super) fn validate_into(context: SignatureValidation<'_>, v: &Dict) {
    let (sig_doc, sig_v) = earliest_signed_dict(&context, v);
    // A document timestamp can also be the value of a signature field (Documenso writes
    // `Timestamp_1` that way). Its `/Contents` is a bare RFC 3161 token, not a signature over the
    // document, so it must not be read as one.
    if is_doc_timestamp(&sig_v.dict) || is_doc_timestamp(v) {
        context.info.sub_filter = Some("ETSI.RFC3161".to_string());
        context.info.doc_timestamp = true;
        context.info.timestamp = true;
        validate_doc_timestamp(context, v);
        return;
    }
    let fill_metadata = |d_doc: &Document, signature: &RevisionSignature, info: &mut SignatureInfo| {
        let d_v = &signature.dict;
        info.date = text(d_doc, d_v, b"M");
        info.reason = text(d_doc, d_v, b"Reason");
        info.location = text(d_doc, d_v, b"Location");
        info.contact = text(d_doc, d_v, b"ContactInfo");
        info.sub_filter = d_v.name(b"SubFilter").map(|s| String::from_utf8_lossy(s).into_owned());
        info.signer = text(d_doc, d_v, b"Name");
        set_certification(d_doc, signature, info);
    };
    fill_metadata(&sig_doc, &sig_v, context.info);
    let invalid = |info: &mut SignatureInfo, why: Detail| {
        info.status = Status::Invalid;
        info.details.push(why);
    };
    let CoveredRevision { doc: sig_doc, value: sig_v, regions: (l0, o1, covered), contents } = match CoveredRevision::read(&context, sig_doc, sig_v) {
        Ok(revision) => revision,
        Err(error) => return invalid(context.info, error.detail(false)),
    };
    let SignatureValidation { doc, bytes, trust, field, stamp_ref, info, cache } = context;
    fill_metadata(&sig_doc, &sig_v, info);
    info.signed_len = covered;
    // The signed revision's number: its cross-reference sections (1 for a reconstructed file).
    info.revision = cache.revision(doc, bytes, covered).map_or(1, |d| d.revisions().len().max(1));
    // What can't be checked is unknown, not invalid: only data that is wrong or fails its check
    // is "invalid".
    let unsupported = |info: &mut SignatureInfo, why: &str| {
        info.status = Status::Unknown;
        // What is not supported yet is named by the reader, in its own words.
        info.details.push(Detail::of("Baya PDF can't check this signature yet: {}.", Fill::Reason(why.to_owned())));
    };
    if info.sub_filter.as_deref() == Some("adbe.x509.rsa_sha1") {
        return validate_x509_rsa_sha1(
            SignatureValidation { doc, bytes, trust, field, stamp_ref, info, cache },
            &sig_doc,
            &sig_v.dict,
            (l0, o1, covered),
            &contents,
        );
    }
    let sd = match SignedData::parse(&contents) {
        Ok(sd) => sd,
        Err(SignError::Unsupported(e)) => return unsupported(info, &e),
        // What the reader made of it goes in as it stands: it is a developer's detail, not a sentence.
        Err(e) => return invalid(info, Detail::of("The signature could not be read ({}).", Fill::Reason(e.to_string()))),
    };
    let s = &sd.signer;
    // A quirk is a whole sentence the reader words for itself, so it goes on the list in `WORDINGS`.
    info.details.extend(sd.quirks.iter().copied().map(Detail::plain));
    // The /SubFilter names how the signature binds the document (ISO 32000-2 §12.8.3.3). One that
    // names a detached signature rules out encapsulated content: a detached signature digests the
    // byte ranges itself. Only adbe.pkcs7.sha1 signs their SHA-1 digest, carried as encapsulated
    // content; going by the content alone would let a signature marked detached be bound by SHA-1
    // alone (#9108). The rule runs one way: an adbe.pkcs7.sha1 signature without encapsulated
    // content is read by its CMS's shape, as detached, and so is one with no /SubFilter or one not
    // known here; the binding is reported either way.
    //
    // A signature refused for this is invalid whatever else holds, but the rest is still checked
    // and said (signer, algorithm, timestamp, later changes), so the user sees more than the
    // refusal. Every way out below that is not already invalid makes it so.
    let detached = matches!(info.sub_filter.as_deref(), Some("adbe.pkcs7.detached" | "ETSI.CAdES.detached"));
    let refused = detached && sd.content.is_some();
    if refused {
        invalid(
            info,
            Detail::plain(
                "The signature's /SubFilter says it is detached, but it carries signed content of its own, which a detached signature must not.",
            ),
        );
    }
    // The hash that binds the document: SHA-1 when the signature signs the document's SHA-1 digest.
    let binding = if sd.content.is_some() { DigestAlg::Sha1 } else { s.digest };
    info.digest = Some(binding);
    info.timestamp = s.timestamp;
    let unverified_time = s.timestamp_token.as_deref().and_then(|raw| signature_time(raw, &s.signature, trust, info));
    let content_digest = match document_digest(&sd, |algorithm| cache.digest(doc, algorithm, bytes, l0, o1, covered), &mut info.details) {
        Ok(digest) => digest,
        Err(detail) => return invalid(info, detail),
    };
    let Some(cert) = sd.signer_certificate().cloned() else {
        return invalid(info, Detail::plain("The signer's certificate is not in the signature."));
    };
    let signed_with = s.scheme_digest.unwrap_or(s.digest);
    let mut description = format!("{} with {}", cert.public_key.describe(), signed_with.name());
    let format = if sd.content.is_some() {
        description.push_str(", over the document's ");
        description.push_str(binding.name());
        description.push_str(" digest");
        ValueFormat::EncapsulatedDigest
    } else {
        ValueFormat::Detached
    };
    info.algorithm = Some(description);
    info.signer = Some(cert.display_name());
    let Some(cert) = report_signature_value(info, cert, format, refused, |cert, notes| sd.verify_signature_noting(cert, &content_digest, notes))
    else {
        return;
    };
    finish_validation(
        SignatureValidation { doc, bytes, trust, field, stamp_ref, info: &mut *info, cache },
        VerifiedSignature { covered, certificate: cert, embedded: &sd.certificates, cms_time: s.signing_time, unverified_time },
    );
    if refused {
        info.status = Status::Invalid;
    }
}

fn signature_time(raw: &[u8], signature: &[u8], trust: &TrustStore, info: &mut SignatureInfo) -> Option<Time> {
    let (token, evidence) = match crate::timestamp::verify_token(raw) {
        Ok(stamp) => stamp,
        Err(error) => {
            info.details.push(Detail::of("The signature's timestamp token could not be verified ({}).", Fill::Reason(error.to_string())));
            return None;
        }
    };
    if token.digest.digest(&[signature]) != token.imprint {
        info.details.push(Detail::plain("The signature's timestamp token does not cover the signature value."));
        return None;
    }
    let time = token.gen_time;
    let authority = evidence.signer_certificate().filter(|cert| cert.valid_at(time) && trust_timestamp(cert, &evidence, trust, time));
    match authority {
        Some(cert) if cert.may_timestamp() => info.timestamp_time = Some(time),
        Some(_) => info.details.push(Detail::plain("The timestamp authority's certificate is not issued for time stamping.")),
        None => return Some(time),
    }
    None
}

#[derive(Clone, Copy)]
enum ValueFormat {
    Detached,
    EncapsulatedDigest,
    LegacyRsa,
}

fn report_signature_value(
    info: &mut SignatureInfo,
    cert: Certificate,
    format: ValueFormat,
    refused: bool,
    verify: impl FnOnce(&Certificate, &mut Vec<&'static str>) -> Result<bool, SignError>,
) -> Option<Certificate> {
    let legacy = matches!(format, ValueFormat::LegacyRsa);
    let mut notes = Vec::new();
    let (status, failure) = match verify(&cert, &mut notes) {
        Ok(true) => {
            let link_warning = DigestAlg::Sha1.weakness().filter(|warning| legacy || !notes.contains(warning));
            info.details.extend(notes.into_iter().map(Detail::plain));
            let explanation = match format {
                ValueFormat::Detached => return Some(cert),
                ValueFormat::EncapsulatedDigest => {
                    "The signature signs the document's SHA-1 digest (the legacy adbe.pkcs7.sha1 format), so only SHA-1 binds it to the document."
                }
                ValueFormat::LegacyRsa => "The signature uses the legacy adbe.x509.rsa_sha1 format.",
            };
            info.details.push(Detail::plain(explanation));
            info.details.extend(link_warning.map(Detail::plain));
            return Some(cert);
        }
        Ok(false) => {
            let message = if legacy {
                "The document has been altered or corrupted since the signature was applied."
            } else {
                "The signature value does not match the signer's certificate: the signature is corrupt."
            };
            (Status::Invalid, Detail::plain(message))
        }
        Err(SignError::Unsupported(reason)) => (
            if refused { Status::Invalid } else { Status::Unknown },
            Detail::of("Baya PDF can't check this signature yet: {}.", Fill::Reason(reason)),
        ),
        Err(error) => {
            let message = if legacy { "The signature could not be verified ({})." } else { "The signature could not be checked ({})." };
            (Status::Invalid, Detail::of(message, Fill::Reason(error.to_string())))
        }
    };
    info.certificate = Some(cert);
    info.details.push(failure);
    info.status = status;
    None
}

/// The verdict once the signature value has been checked: chain and trust, the signing time
/// against the certificate's validity, and what later revisions changed.
fn finish_validation(context: SignatureValidation<'_>, verified: VerifiedSignature<'_>) {
    let SignatureValidation { doc, bytes, trust, field: named_field, info, cache, .. } = context;
    let VerifiedSignature { covered, certificate: cert, embedded, cms_time, unverified_time } = verified;
    info.signing_time = cms_time.or_else(|| info.date.as_deref().and_then(crate::der::time_from_pdf));
    // The time the chain is judged at: trusted timestamp, else the signer's claimed time.
    let at = info.timestamp_time.or(info.signing_time);
    let (chain, refused) = build_chain_noted(&cert, embedded.iter().chain(trust.anchors()), at);
    let chain: Vec<Certificate> = chain.into_iter().cloned().collect();
    // The first trusted certificate going up the chain, and what makes it trusted.
    let anchor = chain.iter().find_map(|c| trust.source_of(c).map(|s| (c.display_name(), s)));
    let trusted = anchor.is_some();
    info.chain = chain;
    info.certificate = Some(cert.clone());
    if let Some(why) = refused
        && !trusted
    {
        info.details.push(why);
    }
    // Revocation evidence embedded in the document security store, if any. A verified
    // revocation is final: later blocks must not soften the verdict.
    let signer = info.chain.first().cloned();
    let revocation = check_dss_revocation(doc, signer.as_ref(), &at, info);
    let revoked = revocation == DssRevocation::Revoked;
    let (modification, lock) = signed_revision_check(doc, bytes, covered, named_field, info.certify, cache);
    let disallowed = matches!(modification, Modification::Disallowed(_));
    info.details.push(modification_detail(&modification));
    info.modification = modification;
    let mut unchecked = revocation == DssRevocation::Incomplete;
    if lock == Locked::Unchecked && !disallowed {
        unchecked = true;
        info.details.push(Detail::of(
            "The signature could not be checked ({}).",
            Fill::Reason("the fields this signature locks could not all be compared with the signed version".into()),
        ));
    }
    match at {
        Some(time) if !cert.valid_at(time) => {
            unchecked = true;
            info.details.push(Detail::plain("The signer's certificate was not valid at the time of signing."));
        }
        None if info.date.is_some() => {
            unchecked = true;
            info.details.push(Detail::plain("The signing time could not be read, so the signer's certificate could not be checked against it."));
        }
        _ => {}
    }
    if let Some(problem) = cert.signing_problem() {
        unchecked = true;
        info.details.push(problem);
    }
    match anchor {
        Some((root, source)) => {
            info.details.push(Detail::plain("The signer's identity is valid."));
            if let TrustSource::List(list) = source {
                info.details.push(Detail::of("Its certificate chains to {} in the trust list “{}”.", Fill::Names(root, list)));
            }
        }
        None => info.details.push(Detail::plain(
            "The signer's identity is unknown because it has not been included in your list of trusted certificates and none of its parent certificates are trusted certificates.",
        )),
    }
    info.status = match (revoked || disallowed, unchecked || !trusted) {
        (true, _) => Status::Invalid,
        (false, true) => Status::Unknown,
        (false, false) => Status::Valid,
    };
    if info.timestamp {
        info.details.push(Detail::plain("The signature includes an embedded timestamp."));
    } else {
        info.details.push(Detail::plain("Signing time is from the clock on the signer's computer."));
    }
    if let Some(t) = info.timestamp_time {
        info.details
            .push(Detail::of("The embedded timestamp token is valid and its authority is trusted; trusted time is {}.", Fill::Value(t.to_string())));
    } else if let Some(t) = unverified_time {
        info.details.push(Detail::of(
            "The signature carries an unverified timestamp ({}): the timestamp authority is not in your list of trusted certificates, so the signing time claimed by the signer is used instead.",
            Fill::Value(t.to_string()),
        ));
    }
}

fn document_digest(data: &SignedData, digest: impl Fn(DigestAlg) -> Vec<u8>, details: &mut Vec<Detail>) -> Result<Vec<u8>, Detail> {
    let signer = &data.signer;
    let damaged = || Detail::plain("The document has been altered or corrupted since the signature was applied.");
    let claimed = if let Some(content) = &data.content {
        if content != &digest(DigestAlg::Sha1) {
            return Err(damaged());
        }
        signer.digest.digest(&[content])
    } else {
        digest(signer.digest)
    };
    let attribute = signer.message_digest.as_deref();
    if signer.signed_attrs.is_some() {
        if let Some(content_type) = signer.content_type.as_deref() {
            if content_type != crate::cms::DATA {
                return Err(Detail::plain(
                    "The signature's signed attributes name a content type other than data, so it is not a signature of the document.",
                ));
            }
        } else {
            details.push(Detail::plain("The signature's signed attributes have no content type, which CMS requires; it was read anyway."));
        }
        if attribute.is_none() {
            return Err(Detail::plain("The signature's signed attributes have no message digest, so the signature does not cover the document."));
        }
    }
    if data.econtent_type != crate::cms::DATA {
        let error = SignError::Malformed("CMS: the encapsulated content is not data".into());
        return Err(Detail::of("The signature could not be read ({}).", Fill::Reason(error.to_string())));
    }
    if attribute.is_some_and(|value| value != claimed.as_slice()) { Err(damaged()) } else { Ok(claimed) }
}

fn modification_detail(modification: &Modification) -> Detail {
    let (template, kinds) = match modification {
        Modification::None => return Detail::plain("This document has not been modified since this signature was applied."),
        Modification::Allowed(kinds) => {
            ("The document has been modified since this signature was applied, but the changes are permitted ({}).", kinds)
        }
        Modification::Disallowed(kinds) => ("The document has been altered since this signature was applied in ways it does not permit ({}).", kinds),
    };
    Detail::of(template, Fill::Changes(kinds.clone()))
}

fn signed_revision_check(
    current: &Document,
    source: &[u8],
    covered: usize,
    named: Option<&Field>,
    level: Option<u8>,
    cache: &DigestCache,
) -> (Modification, Locked) {
    if whole_file(source, covered) {
        return (Modification::None, Locked::Kept);
    }
    let Some(previous) = cache.revision(current, source, covered) else {
        return (classify_changes(current, None, level), Locked::Kept);
    };
    let mut alternatives = Vec::new();
    let mut overflow = false;
    let mut bound = None;
    for field in sig_fields(&previous) {
        let Some(value) = field.signature(&previous) else { continue };
        if ByteRange::read(&previous, &value).and_then(ByteRange::end) != Some(covered) {
            continue;
        }
        if named.is_some_and(|named| same_field(named, &field)) {
            bound = Some((field, value));
            break;
        }
        if alternatives.len() < MAX_UNBOUND_CANDIDATES {
            alternatives.push((field, value));
        } else {
            overflow = true;
        }
    }
    let candidates_present = bound.is_some() || !alternatives.is_empty();
    let lock = if let Some((field, value)) = bound {
        locked_fields(current, &previous, &field, &value)
    } else if overflow || alternatives.iter().any(|(field, value)| locked_fields(current, &previous, field, value) != Locked::Kept) {
        Locked::Unchecked
    } else {
        Locked::Kept
    };
    let result = classify_changes(current, if candidates_present { Some(previous) } else { None }, level);
    if lock != Locked::Changed {
        return (result, lock);
    }
    let reasons = match result {
        Modification::None => return (Modification::None, lock),
        Modification::Allowed(_) => vec![kind::LOCKED_FIELD],
        Modification::Disallowed(mut reasons) => {
            reasons.push(kind::LOCKED_FIELD);
            reasons
        }
    };
    (Modification::Disallowed(reasons), lock)
}

/// Distinct evidence streams read from one `/DSS` array.
pub(crate) const MAX_DSS_ENTRIES: usize = 1024;
/// Decoded bytes read from one `/DSS` array; real CRLs and OCSP responses are kilobytes each.
pub(crate) const MAX_DSS_BYTES: usize = 64 << 20;

/// The decoded streams of the `/DSS` evidence array `key` (`/CRLs`, `/OCSPs`), one at a time so
/// each is checked before the next decodes: each stream once and within the evidence size cap,
/// at most [`MAX_DSS_ENTRIES`] distinct ones and [`MAX_DSS_BYTES`] together. A stream past a cap
/// sets [`DssEvidence::cut`] and ends the iteration.
pub(crate) struct DssEvidence<'a> {
    doc: &'a Document,
    items: EvidenceArray<'a>,
    index: usize,
    /// Object numbers read: `Document::get` resolves a reference by number, so `5 0 R` and `5 1 R`
    /// are one stream.
    seen: HashSet<u32>,
    /// Full references already tried, resolved or not.
    tried: HashSet<ObjRef>,
    taken: usize,
    left: usize,
    /// A cap stopped the array being read in full.
    pub(crate) cut: bool,
}

enum EvidenceArray<'a> {
    Direct(&'a [Object]),
    Shared(std::sync::Arc<Object>),
}

impl EvidenceArray<'_> {
    fn item(&self, index: usize) -> Option<&Object> {
        match self {
            Self::Direct(items) => items.get(index),
            Self::Shared(object) => object.as_array()?.get(index),
        }
    }
}

impl<'a> DssEvidence<'a> {
    pub(crate) fn new(doc: &'a Document, dss: &'a Dict, key: &[u8]) -> Self {
        let items = match dss.get(key) {
            Some(Object::Ref(r)) => EvidenceArray::Shared(doc.resolve(&Object::Ref(*r))),
            Some(Object::Array(values)) => EvidenceArray::Direct(values),
            _ => EvidenceArray::Direct(&[]),
        };
        Self { doc, items, index: 0, seen: HashSet::new(), tried: HashSet::new(), taken: 0, left: MAX_DSS_BYTES, cut: false }
    }
}

impl Iterator for DssEvidence<'_> {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.cut {
            let item = self.items.item(self.index)?;
            self.index += 1;
            let reference = item.as_ref();
            if reference.is_some_and(|r| self.seen.contains(&r.num) || !self.tried.insert(r)) {
                continue;
            }
            let held = reference.map(|_| self.doc.resolve(item));
            let Object::Stream(stream) = held.as_deref().unwrap_or(item) else { continue };
            if let Some(reference) = reference {
                self.seen.insert(reference.num);
            }
            if self.taken >= MAX_DSS_ENTRIES {
                self.cut = true;
                break;
            }
            self.taken += 1;
            let stream = self.doc.with_direct_parms(stream);
            let Ok(raw) = stream.decoded_within(crate::revocation::MAX_EVIDENCE) else { continue };
            let Some(remaining) = self.left.checked_sub(raw.len()) else {
                self.cut = true;
                break;
            };
            self.left = remaining;
            return Some(raw);
        }
        None
    }
}

/// What the catalog's `/DSS` says about the signer's certificate.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DssRevocation {
    /// Verified evidence revokes it.
    Revoked,
    /// A cap stopped the evidence being read in full, and what was read does not revoke it.
    Incomplete,
    /// All of the evidence was read, and none of it revokes it.
    NotRevoked,
}

/// Check the revocation evidence in the catalog's `/DSS` against the signer's chain at `at`.
/// Only evidence whose signature verifies against the issuer counts; returns whether the
/// certificate is revoked (which invalidates the signature), or whether a cap kept the check from
/// reading all of the evidence.
fn check_dss_revocation(doc: &Document, signer: Option<&Certificate>, at: &Option<Time>, info: &mut SignatureInfo) -> DssRevocation {
    use crate::revocation::{CertificateList, OcspResponse, RevocationStatus};
    let (Some(signer), Some(at), Some(root)) = (signer, *at, doc.root()) else { return DssRevocation::NotRevoked };
    let catalog = doc.get(root);
    let Some(store) = catalog.as_dict().and_then(|catalog| catalog.get(b"DSS")) else { return DssRevocation::NotRevoked };
    read_value(doc, store, |store| {
        let Some(dict) = store.as_dict() else { return DssRevocation::NotRevoked };
        let issuer = info.chain.get(1).unwrap_or(signer);
        let verify_crl = |raw: &[u8]| CertificateList::parse(raw).ok().map(|list| list.check(signer, issuer, at));
        let verify_ocsp = |raw: &[u8]| OcspResponse::parse(raw).ok().map(|response| response.check(signer, issuer, at));
        type Check<'a> = (&'a [u8], &'a str, &'a dyn Fn(&[u8]) -> Option<RevocationStatus>);
        let checks: [Check<'_>; 2] = [(b"CRLs", "CRL", &verify_crl), (b"OCSPs", "OCSP", &verify_ocsp)];
        let mut good = false;
        let mut cut = false;
        let mut sources = Vec::new();
        for (key, label, verify) in checks {
            let mut evidence = DssEvidence::new(doc, dict, key);
            for bytes in evidence.by_ref() {
                let Some(status) = verify(&bytes) else { continue };
                sources.push(label);
                match status {
                    RevocationStatus::Revoked { at } => {
                        info.status = Status::Invalid;
                        let value = format!("{}, {at}", sources.join(", "));
                        info.details.push(Detail::of("The signer's certificate has been revoked ({}).", Fill::Value(value)));
                        return DssRevocation::Revoked;
                    }
                    RevocationStatus::Good => good = true,
                    RevocationStatus::Unknown => {}
                }
            }
            cut |= evidence.cut;
        }
        if cut {
            info.details.push(Detail::of(
                "The signature could not be checked ({}).",
                Fill::Reason("the /DSS holds more revocation evidence than Baya PDF reads".into()),
            ));
            return DssRevocation::Incomplete;
        }
        if good {
            info.details
                .push(Detail::plain("The document's embedded revocation information shows that the signer's certificate has not been revoked."));
        }
        DssRevocation::NotRevoked
    })
}

/// Validate a standalone or field document timestamp dictionary (`/ETSI.RFC3161`): the token must
/// be cryptographically valid and its message imprint must cover the file's signed bytes.
pub(super) fn validate_doc_timestamp(context: SignatureValidation<'_>, v: &Dict) {
    let (sig_doc, sig_v) = earliest_signed_dict(&context, v);
    context.info.date = text(&sig_doc, &sig_v.dict, b"M");
    let invalid = |info: &mut SignatureInfo, why: Detail| {
        info.status = Status::Invalid;
        info.details.push(why);
    };
    let CoveredRevision { doc: sig_doc, value: sig_v, regions: (l0, o1, covered), contents } = match CoveredRevision::read(&context, sig_doc, sig_v) {
        Ok(revision) => revision,
        Err(error) => return invalid(context.info, error.detail(true)),
    };
    let SignatureValidation { doc, bytes, trust, info, cache, .. } = context;
    info.date = text(&sig_doc, &sig_v.dict, b"M");
    info.signed_len = covered;
    info.revision = cache.revision(doc, bytes, covered).map_or(1, |d| d.revisions().len().max(1));
    let (token, evidence) = match crate::timestamp::verify_token(&contents) {
        Ok(verified) => verified,
        Err(e) => return invalid(info, Detail::of("The timestamp token could not be read ({}).", Fill::Reason(e.to_string()))),
    };
    info.digest = Some(token.digest);
    info.timestamp_time = Some(token.gen_time);
    info.algorithm = Some(format!("RFC 3161 timestamp ({})", token.digest.name()));
    if cache.digest(doc, token.digest, bytes, l0, o1, covered) != token.imprint {
        return invalid(info, Detail::plain("The document has been altered or corrupted since the timestamp was applied."));
    }
    let mut authority_can_sign = false;
    let mut authority_is_trusted = false;
    if let Some(authority) = evidence.signer_certificate() {
        info.signer = Some(authority.display_name());
        info.certificate = Some(authority.clone());
        let valid_at_issue = authority.valid_at(token.gen_time);
        let permits_timestamp = authority.may_timestamp();
        for (valid, description) in [
            (valid_at_issue, "The timestamp authority's certificate was not valid at the time of timestamping."),
            (permits_timestamp, "The timestamp authority's certificate is not issued for time stamping."),
        ] {
            if !valid {
                info.details.push(Detail::plain(description));
            }
        }
        authority_can_sign = valid_at_issue && permits_timestamp;
        authority_is_trusted = trust_timestamp(authority, &evidence, trust, token.gen_time);
    }
    info.modification =
        if whole_file(bytes, covered) { Modification::None } else { classify_changes(doc, cache.revision(doc, bytes, covered), None) };
    let update = match &info.modification {
        Modification::None => Detail::plain("This document has not been modified since this timestamp was applied."),
        Modification::Allowed(changes) => Detail::of(
            "The document has been modified since this timestamp was applied, but the changes are permitted ({}).",
            Fill::Changes(changes.clone()),
        ),
        Modification::Disallowed(changes) => {
            info.status = Status::Invalid;
            Detail::of(
                "The document has been altered since this timestamp was applied in ways it does not permit ({}).",
                Fill::Changes(changes.clone()),
            )
        }
    };
    info.details.push(update);
    if info.status == Status::Invalid {
        return;
    }
    info.status = if authority_is_trusted && authority_can_sign { Status::Valid } else { Status::Unknown };
    if info.status == Status::Valid {
        info.details.push(Detail::plain("The timestamp token is valid and its authority is trusted."));
    } else if !authority_is_trusted {
        info.details.push(Detail::plain("The timestamp token is valid, but the timestamp authority is not in your list of trusted certificates."));
    }
}

fn trust_timestamp(cert: &Certificate, evidence: &SignedData, trust: &TrustStore, at: Time) -> bool {
    let pool: Vec<_> = evidence.certificates.iter().chain(&trust.certs).cloned().collect();
    build_chain(cert, &pool, Some(at)).iter().any(|certificate| trust.trusts(certificate))
}

/// The DER `/Contents` of every signature dictionary in the file (field signatures and
/// document timestamps), for `/VRI` keys and evidence selection.
pub(crate) fn signature_contents(doc: &Document) -> Vec<Vec<u8>> {
    let mut fields = Vec::new();
    let mut seen = HashSet::new();
    for field in sig_fields(doc) {
        let Some(value) = field.dict.get(b"V") else { continue };
        let resolved = if let Some(reference) = value.as_ref() {
            if !seen.insert(reference) {
                continue;
            }
            Some(doc.resolve(value))
        } else {
            None
        };
        fields.extend(resolved.as_deref().unwrap_or(value).as_dict().and_then(|dict| extracted_contents(doc, dict)));
    }
    let timestamps = doc.scan_objects().filter_map(|(reference, object)| {
        let candidate = object.as_dict().filter(|dict| is_doc_timestamp(dict))?;
        if !seen.insert(reference) {
            return None;
        }
        extracted_contents(doc, candidate)
    });
    fields.extend(timestamps);
    fields
}

fn extracted_contents(doc: &Document, signature: &Dict) -> Option<Vec<u8>> {
    let object = signature.get(b"Contents")?;
    let resolved = object.as_ref().map(|_| doc.resolve(object));
    let string = resolved.as_deref().unwrap_or(object).as_string()?;
    if string.hex { Some(string.bytes.clone()) } else { unhex(&string.bytes) }
}

/// `adbe.x509.rsa_sha1` (ISO 32000-2 §12.8.3.2, deprecated): `/Contents` is the PKCS #1
/// signature as a DER OCTET STRING over the SHA-1 digest of the byte ranges, and `/Cert` holds the
/// signer's certificate (then any others) as DER byte strings.
fn validate_x509_rsa_sha1(context: SignatureValidation<'_>, sig_doc: &Document, v: &Dict, (l0, o1, covered): (usize, usize, usize), contents: &[u8]) {
    let SignatureValidation { doc, bytes, trust, field, stamp_ref, info, cache } = context;
    let fail = |info: &mut SignatureInfo, why: Detail| {
        info.status = Status::Invalid;
        info.details.push(why);
    };
    let mut certs = Vec::new();
    let mut add_certificate = |value: &Object| {
        if let Some(cert) = value.as_string().and_then(|encoded| Certificate::parse(&encoded.bytes).ok()) {
            certs.push(cert);
        }
    };
    if let Some(value) = v.get(b"Cert").map(|object| sig_doc.resolve(object)) {
        if let Some(values) = value.as_array() {
            for value in values {
                add_certificate(&sig_doc.resolve(value));
            }
        } else {
            add_certificate(&value);
        }
    }
    let Some(cert) = certs.first().cloned() else { return fail(info, Detail::plain("The signer's certificate is not in the signature.")) };
    let signature = match crate::der::Tlv::parse_ber(contents).and_then(|(t, _)| t.octets("signature").map(|o| o.into_owned())) {
        Ok(sig) => sig,
        // What the reader made of it goes in as it stands: it is a developer's detail, not a sentence.
        Err(e) => return fail(info, Detail::of("The signature could not be read ({}).", Fill::Reason(e.to_string()))),
    };
    info.digest = Some(DigestAlg::Sha1);
    info.algorithm = Some(format!("{} with SHA-1", cert.public_key.describe()));
    info.signer = Some(cert.display_name());
    let digest = cache.digest(doc, DigestAlg::Sha1, bytes, l0, o1, covered);
    let Some(cert) = report_signature_value(info, cert, ValueFormat::LegacyRsa, false, |cert, notes| {
        cert.public_key.verify_noting(crate::keys::Scheme::RsaPkcs1, DigestAlg::Sha1, &digest, &signature, notes)
    }) else {
        return;
    };
    finish_validation(
        SignatureValidation { doc, bytes, trust, field, stamp_ref, info, cache },
        VerifiedSignature { covered, certificate: cert, embedded: &certs, cms_time: None, unverified_time: None },
    );
}

#[cfg(test)]
mod range_tests {
    use super::*;

    #[test]
    fn certification_is_bound_to_the_signature_object() {
        let mut doc = Document::new_empty();
        let signature = Dict::from_iter([(b"Type".to_vec(), Object::name("Sig"))]);
        let first = doc.add(Object::Dict(signature.clone()));
        let second = doc.add(Object::Dict(signature.clone()));
        let perms = Dict::from_iter([(b"DocMDP".to_vec(), Object::Ref(first))]);
        let root = doc.add(Object::Dict(Dict::from_iter([(b"Perms".to_vec(), Object::Dict(perms))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(root));
        assert!(names_certification(&doc, &RevisionSignature { dict: signature.clone(), reference: Some(first) }));
        assert!(!names_certification(&doc, &RevisionSignature { dict: signature, reference: Some(second) }));
    }

    #[test]
    fn offsets_are_read_exactly_and_ranges_must_fit() {
        let mut doc = Document::new_empty();
        let end = doc.add(Object::Int(22));
        let dictionary =
            |offset| [(b"ByteRange".to_vec(), Object::Array(vec![Object::Int(0), offset, Object::Ref(end), Object::Int(2)]))].into_iter().collect();
        let valid = dictionary(Object::Real(16.0));
        assert_eq!(ByteRange::read(&doc, &valid).and_then(|r| r.regions(&[0; 24])), Some((16, 22, 24)));
        assert!(ByteRange::read(&doc, &valid).and_then(|r| r.regions(&[0; 23])).is_none());
        for value in [f64::INFINITY, f64::NAN, 16.25, -1.0, f64::MAX] {
            assert!(ByteRange::read(&doc, &dictionary(Object::Real(value))).is_none());
        }
    }
}
