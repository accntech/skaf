use super::listing::{mk_rotation, sig_fields, text, walk_sig_fields, widget_rect};
use super::{Certificate, Dict, DigestAlg, DigitalId, Document, HashSet, ObjRef, Object, PdfString, SaveOptions, SignError, SignedData, Stream};

// ── signing ─────────────────────────────────────────────────────────────────────────────────

/// What the visible signature shows (Acrobat: Configure Signature Appearance).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub name: bool,
    pub date: bool,
    pub reason: bool,
    pub location: bool,
    pub distinguished_name: bool,
    pub labels: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { name: true, date: true, reason: false, location: false, distinguished_name: false, labels: true }
    }
}

/// The words of the labels of a visible signature.
///
/// They are stamped into the document, so the caller chooses them: an interface that speaks
/// another language passes them in that language. The defaults are the English ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceLabels {
    pub signed_by: String,
    pub distinguished_name: String,
    pub reason: String,
    pub location: String,
    pub date: String,
}

impl Default for AppearanceLabels {
    fn default() -> Self {
        Self {
            signed_by: "Digitally signed by".into(),
            distinguished_name: "DN: ".into(),
            reason: "Reason: ".into(),
            location: "Location: ".into(),
            date: "Date: ".into(),
        }
    }
}

impl AppearanceLabels {
    /// Each label with its field name (`signed_by`, `distinguished_name`, `reason`, `location`,
    /// `date`), in the order the visible signature shows them.
    pub fn fields(&self) -> [(&'static str, &str); 5] {
        [
            ("signed_by", self.signed_by.as_str()),
            ("distinguished_name", self.distinguished_name.as_str()),
            ("reason", self.reason.as_str()),
            ("location", self.location.as_str()),
            ("date", self.date.as_str()),
        ]
    }

    /// The first label, with its field name, that has a character the visible signature's font
    /// can't draw, and that character. Signing refuses such a label when it is shown, so an
    /// interface checks its translated labels here and falls back to [`Default`] if one fails.
    pub fn first_undrawable(&self) -> Option<(&'static str, char)> {
        self.fields().into_iter().find_map(|(field, text)| baya_pdf_fonts::first_undrawable(text).map(|c| (field, c)))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SignOptions {
    /// Sign this existing, unsigned signature field.
    pub field: Option<String>,
    /// Or create a field on this page (0-based) with this rectangle (`None`: invisible).
    pub page: usize,
    pub rect: Option<[f64; 4]>,
    /// Name for a new field (default `Signature1`, `Signature2`…).
    pub new_field_name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact: Option<String>,
    /// The signing time as a PDF date (`/M`), from the caller's clock.
    pub date: String,
    /// Certify with these DocMDP permissions (1 no changes, 2 form fill and signing, 3 also comments).
    pub certify: Option<u8>,
    pub appearance: Appearance,
    /// The words of the labels the visible signature shows.
    pub appearance_labels: AppearanceLabels,
    /// A drawing, typed signature or image shown where the large name would be.
    pub graphic: Option<crate::graphic::Graphic>,
}

/// What an encrypted document's permissions (ISO 32000-2 §7.6.4.2, Table 22) allow when it was
/// opened with the user password (the owner may do anything): signing an existing, empty
/// signature field is filling in a form field (bit 9, or bit 6); creating a new signature
/// field needs bits 6 and 4; certifying sets the catalog's `/Perms`, a document change (bit 4).
/// The signature's `/Contents` stays unencrypted (`craft-pdf` exempts it, §7.6.2), so the
/// placeholder can be patched after hashing exactly as in an unencrypted file.
fn check_signing_permissions(doc: &Document, opts: &SignOptions) -> Result<(), SignError> {
    let Some(permissions) = doc.permissions() else { return Ok(()) };
    let operation = match (opts.field.is_some(), permissions.fill_forms(), permissions.modify(), permissions.annotate()) {
        (true, false, _, _) => {
            return Err(SignError::Pdf(
                "the document's security settings don't allow filling in form fields or signing; open it with the permissions password to sign it"
                    .into(),
            ));
        }
        (false, _, false, _) | (false, _, _, false) => "adding new signature fields",
        (_, _, false, _) if opts.certify.is_some() => "certifying it",
        _ => return Ok(()),
    };
    Err(SignError::Pdf(format!(
        "the document's security settings don't allow {operation}; open it with the permissions password, or sign an existing signature field"
    )))
}

/// Placeholder `/ByteRange` values: fixed width, patched after writing.
const BR_MARK: [i64; 3] = [1_111_111_111, 2_222_222_222, 3_333_333_333];

/// Whether `doc` already holds a signature or a document timestamp: a signature dictionary whose
/// `/Contents` holds a nonzero byte (a field whose `/V` has an empty or zero-filled `/Contents`
/// is not signed yet). A signature field without a name (`/T`) counts too: indirect signature
/// dictionaries and document timestamps are found in one pass over the file (by `/ByteRange`,
/// or as timestamps), not through the field tree.
pub fn has_signatures(doc: &Document) -> bool {
    let holds_signature = |dict: &Dict| {
        let Some(contents) = dict.get(b"Contents") else { return false };
        let held = contents.as_ref().map(|_| doc.resolve(contents));
        let Some(string) = held.as_deref().unwrap_or(contents).as_string() else { return false };
        if string.hex {
            string.bytes.iter().any(|&byte| byte != 0)
        } else {
            super::validate::unhex(&string.bytes).is_some_and(|bytes| bytes.iter().any(|&byte| byte != 0))
        }
    };
    for field in sig_fields(doc) {
        let Some(value) = field.dict.get(b"V") else { continue };
        let held = value.as_ref().map(|_| doc.resolve(value));
        if held.as_deref().unwrap_or(value).as_dict().is_some_and(holds_signature) {
            return true;
        }
    }
    doc.scan_objects().any(|(_, object)| match object.as_dict() {
        Some(dict) if dict.contains(b"ByteRange") || super::validate::is_doc_timestamp(dict) => holds_signature(dict),
        _ => false,
    })
}

/// Sign `doc` with `id`; returns the signed file (an incremental update when possible).
///
/// The document's first signature (no [`has_signatures`]) removes the AcroForm's
/// `/NeedAppearances` flag: Acrobat does not recognise a signature while it is set. Later
/// signatures leave the flag as it is. This function draws no field appearances: once the flag is
/// gone, viewers show each field's stored normal appearance (`/AP /N`), so a filled field whose
/// stored appearance draws no text (an empty placeholder such as `/Tx BMC EMC`, or a look left
/// from an earlier value) shows that instead of its value. A caller that wants the values kept
/// draws the fields first, as `Session::sign` in the engine does.
pub fn sign(doc: &Document, id: &DigitalId, opts: &SignOptions) -> Result<Vec<u8>, SignError> {
    sign_inner(doc, id, opts, None)
}

/// Sign and embed an RFC 3161 signature timestamp from `tsa` (PAdES B-T). The transport is the
/// caller's: this crate never opens a socket, and a rejected or malformed token fails the
/// signing before any file is produced. The form's `/NeedAppearances` flag is handled as in
/// [`sign`].
pub fn sign_with_timestamp(
    doc: &Document,
    id: &DigitalId,
    opts: &SignOptions,
    tsa: &dyn crate::timestamp::TimestampAuthority,
) -> Result<Vec<u8>, SignError> {
    sign_inner(doc, id, opts, Some(tsa))
}

/// Extra `/Contents` headroom for an attached RFC 3161 token (a TSA response with its
/// certificate chain is typically 4–8 KiB; the token is also size-capped on parsing).
const TOKEN_RESERVE: usize = 16 * 1024;

fn build_properties() -> Object {
    let mut app = Dict::new();
    app.set(b"Name".to_vec(), Object::name("User"));
    let mut build = Dict::new();
    build.set(b"App".to_vec(), Object::Dict(app));
    Object::Dict(build)
}

fn attach_signature_to_field(
    doc: &mut Document,
    field: super::listing::Field,
    signature: craft_pdf::cos::ObjRef,
) -> Result<(craft_pdf::cos::ObjRef, [f64; 4], i64), SignError> {
    let refusal = if field.signature(doc).is_some() {
        Some(format!("the field {:?} is already signed", field.name))
    } else if field.read_only() {
        Some(format!("the field {:?} is read-only", field.name))
    } else if field.has_foreign_value(doc) {
        Some(format!("the value of the field {:?} is not a signature", field.name))
    } else {
        None
    };
    if let Some(reason) = refusal {
        return Err(SignError::Pdf(reason));
    }
    let reference = field.r.ok_or_else(|| SignError::Pdf("the field is not an indirect object".into()))?;
    let (widget, dictionary) = field.widgets.first().ok_or_else(|| SignError::Pdf("the field has no widget".into()))?;
    let rect = widget_rect(doc, dictionary).map_or([0.0; 4], |[x0, y0, x1, y1]| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]);
    let rotation = mk_rotation(doc, dictionary);
    doc.update_dict(reference, |field| field.set(b"V".to_vec(), Object::Ref(signature)))?;
    Ok((widget.unwrap_or(reference), rect, rotation))
}

fn new_signature_field(
    doc: &mut Document,
    root: craft_pdf::cos::ObjRef,
    page: craft_pdf::cos::ObjRef,
    signature: craft_pdf::cos::ObjRef,
    opts: &SignOptions,
) -> Result<(craft_pdf::cos::ObjRef, [f64; 4], i64), SignError> {
    let name = match &opts.new_field_name {
        Some(name) => name.clone(),
        None => {
            let occupied: HashSet<_> = sig_fields(doc).into_iter().map(|field| field.name).collect();
            (1..).map(|number| format!("Signature{number}")).find(|name| !occupied.contains(name)).unwrap_or_default()
        }
    };
    let rect = opts.rect.unwrap_or_default();
    let rotation = baya_pdf_model::pages(doc).get(opts.page).map_or(0, |page| page.rotation(doc));
    let mut widget = Dict::from_iter([
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Widget")),
        (b"FT".to_vec(), Object::name("Sig")),
        (b"T".to_vec(), Object::String(PdfString::text(&name))),
    ]);
    if text(doc, &widget, b"T").is_none() {
        return Err(SignError::Pdf("a signature field needs a name that isn't blank".into()));
    }
    widget.set(b"V".to_vec(), Object::Ref(signature));
    widget.set(b"Rect".to_vec(), Object::Array(rect.into_iter().map(Object::Real).collect()));
    widget.set(b"P".to_vec(), Object::Ref(page));
    widget.set(b"F".to_vec(), Object::Int(4 | 128));
    if rotation != 0 {
        widget.set(b"MK".to_vec(), Object::Dict(Dict::from_iter([(b"R".to_vec(), Object::Int(rotation))])));
    }
    let widget = doc.add(Object::Dict(widget));

    let page_object = doc.get(page);
    let annotations = page_object.as_dict().and_then(|page| page.get(b"Annots"));
    let array_ref = annotations.and_then(Object::as_ref);
    let indirect = array_ref.map(|reference| doc.get(reference));
    let mut entries = indirect.as_deref().or(annotations).and_then(Object::as_array).cloned().unwrap_or_default();
    entries.push(Object::Ref(widget));
    let array = Object::Array(entries);
    if let Some(reference) = array_ref {
        doc.set(reference, array);
    } else {
        doc.update_dict(page, |page| page.set(b"Annots".to_vec(), array))?;
    }

    let catalog = doc.get(root);
    let form = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm"));
    let form_ref = form.and_then(Object::as_ref);
    let indirect = form_ref.map(|reference| doc.get(reference));
    let mut form = indirect.as_deref().or(form).and_then(Object::as_dict).cloned().unwrap_or_default();
    let fields = form.get(b"Fields");
    let indirect = fields.and_then(Object::as_ref).map(|reference| doc.get(reference));
    let mut entries = indirect.as_deref().or(fields).and_then(Object::as_array).cloned().unwrap_or_default();
    entries.push(Object::Ref(widget));
    form.set(b"Fields".to_vec(), Object::Array(entries));
    form.set(b"SigFlags".to_vec(), Object::Int(3));
    let form = Object::Dict(form);
    if let Some(reference) = form_ref {
        doc.set(reference, form);
    } else {
        doc.update_dict(root, |catalog| catalog.set(b"AcroForm".to_vec(), form))?;
    }
    if walk_sig_fields(doc).1 {
        Ok((widget, rect, rotation))
    } else {
        Err(SignError::Pdf(
            "this form has too many fields, or a field name too long, for Baya PDF to read them all, so it can't add a signature field".into(),
        ))
    }
}

enum SignatureKind {
    Approval,
    Timestamp,
}

fn signature_placeholder(kind: SignatureKind, reserved: usize, date: &str) -> Dict {
    let (kind, format) = match kind {
        SignatureKind::Approval => ("Sig", "ETSI.CAdES.detached"),
        SignatureKind::Timestamp => ("DocTimeStamp", "ETSI.RFC3161"),
    };
    let range = std::iter::once(0).chain(BR_MARK).map(Object::Int).collect();
    let contents = PdfString { bytes: vec![0; reserved], hex: true };
    Dict::from_iter([
        (b"Type".to_vec(), Object::name(kind)),
        (b"Filter".to_vec(), Object::name("Adobe.PPKLite")),
        (b"SubFilter".to_vec(), Object::name(format)),
        (b"ByteRange".to_vec(), Object::Array(range)),
        (b"Contents".to_vec(), Object::String(contents)),
        (b"M".to_vec(), Object::String(PdfString::literal(date.as_bytes().to_vec()))),
    ])
}

fn certification_reference(permission: u8) -> Object {
    let params = Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("TransformParams")),
        (b"P".to_vec(), Object::Int(i64::from(permission.clamp(1, 3)))),
        (b"V".to_vec(), Object::name("1.2")),
    ]));
    let reference = Dict::from_iter([
        (b"Type".to_vec(), Object::name("SigRef")),
        (b"TransformMethod".to_vec(), Object::name("DocMDP")),
        (b"TransformParams".to_vec(), params),
    ]);
    Object::Array(vec![Object::Dict(reference)])
}

fn prepare_form_for_signing(doc: &mut Document, root: ObjRef, existing_field: bool, first_signature: bool) -> Result<(), SignError> {
    if !existing_field && !first_signature {
        return Ok(());
    }
    // Redrawing fields would change signed content. Preserve NeedAppearances on later revisions.
    let configure = |form: &mut Dict| {
        if existing_field {
            form.set(b"SigFlags".to_vec(), Object::Int(3));
        }
        if first_signature {
            form.remove(b"NeedAppearances");
        }
    };
    let form_ref = doc.get(root).as_dict().and_then(|catalog| catalog.reference(b"AcroForm"));
    doc.update_dict(root, |catalog| {
        if let Some(Object::Dict(form)) = catalog.get_mut(b"AcroForm") {
            configure(form);
        }
    })?;
    if let Some(form_ref) = form_ref {
        doc.update_dict(form_ref, configure)?;
    }
    Ok(())
}

fn sign_inner(
    doc: &Document,
    id: &DigitalId,
    opts: &SignOptions,
    tsa: Option<&dyn crate::timestamp::TimestampAuthority>,
) -> Result<Vec<u8>, SignError> {
    // A pending security change would make the incremental save a full rewrite that applies
    // or removes protection as it signs (and breaks existing signatures): save it first.
    if doc.encryption_changed() {
        return Err(SignError::Pdf("save the document's new security settings before signing it".into()));
    }
    check_signing_permissions(doc, opts)?;
    let mut doc = doc.clone();
    let earlier_signatures = has_signatures(&doc);
    let root = doc.root().ok_or_else(|| SignError::Pdf("the document has no catalog".into()))?;
    let alg = id.key.preferred_digest();
    let reserve =
        8192 + id.certificate.raw.len() + id.chain.iter().map(|c| c.raw.len()).sum::<usize>() + if tsa.is_some() { TOKEN_RESERVE } else { 0 };
    let name = id.certificate.display_name();
    let mut v = signature_placeholder(SignatureKind::Approval, reserve, &opts.date);
    v.set(b"Name".to_vec(), PdfString::text(&name));
    for (k, val) in [(&b"Reason"[..], &opts.reason), (b"Location", &opts.location), (b"ContactInfo", &opts.contact)] {
        if let Some(s) = val.as_deref().filter(|s| !s.trim().is_empty()) {
            v.set(k.to_vec(), PdfString::text(s));
        }
    }
    v.set(b"Prop_Build".to_vec(), build_properties());
    if let Some(permission) = opts.certify {
        v.set(b"Reference".to_vec(), certification_reference(permission));
    }
    let sig = doc.add(Object::Dict(v));
    if opts.certify.is_some() {
        let perms = Dict::from_iter([(b"DocMDP".to_vec(), Object::Ref(sig))]);
        doc.update_dict(root, |catalog| catalog.set(b"Perms".to_vec(), Object::Dict(perms)))?;
    }
    // The field and its widget.
    let pages = baya_pdf_annot::page_refs(&doc).map_err(|e| SignError::Pdf(e.to_string()))?;
    let (widget, rect, turn) = if let Some(name) = opts.field.as_deref() {
        let field = sig_fields(&doc)
            .into_iter()
            .find(|field| field.name == name)
            .ok_or_else(|| SignError::Pdf(format!("there is no signature field {name:?}")))?;
        attach_signature_to_field(&mut doc, field, sig)?
    } else {
        let page = *pages.get(opts.page).ok_or_else(|| SignError::Pdf(format!("page {} does not exist", opts.page + 1)))?;
        new_signature_field(&mut doc, root, page, sig, opts)?
    };
    prepare_form_for_signing(&mut doc, root, opts.field.is_some(), !earlier_signatures)?;
    // The appearance.
    let ap = appearance(&mut doc, rect, turn, &name, &id.certificate, opts)?;
    let ap_ref = doc.add(Object::Stream(ap));
    let mut apd = Dict::new();
    apd.set(b"N".to_vec(), Object::Ref(ap_ref));
    doc.update_dict(widget, |w| w.set(b"AP".to_vec(), Object::Dict(apd)))?;
    // Write with the placeholders, then patch them. What the user removed again before signing
    // (a cleared redaction mark) stays out of the file, as in a save; what signing added is
    // reachable (the signature through the field's `/V`), and the placeholders are found in the
    // written bytes.
    let save = SaveOptions { mod_date: Some(opts.date.clone()), object_streams: false, drop_unlinked: true, ..SaveOptions::default() };
    let mut pending = UnsignedOutput::prepare(craft_pdf::cos::write_incremental(&doc, &save)?, reserve, "sign")?;
    let digest = pending.digest(alg);
    let base = crate::cms::sign_detached(&id.key, &id.certificate, &id.chain, alg, &digest)?;
    let cms = if let Some(tsa) = tsa {
        // An unsigned timestamp binds the CMS signature value (PAdES B-T).
        let value = SignedData::parse(&base)?.signer.signature;
        let imprint = DigestAlg::Sha256.digest(&[&value]);
        crate::cms::attach_timestamp_token(&base, &request_timestamp(tsa, imprint)?)?
    } else {
        base
    };
    pending.apply(&cms, "signature")?;
    Ok(pending.bytes)
}

/// Append a document timestamp (ISO 32000-2 §12.8.2.2): a standalone signature dictionary
/// whose `/Contents` is an RFC 3161 token covering the whole current file (`/ETSI.RFC3161`).
/// The transport is the caller's; a rejected or malformed token produces no file.
pub fn timestamp_document(doc: &Document, tsa: &dyn crate::timestamp::TimestampAuthority, date: &str) -> Result<Vec<u8>, SignError> {
    // A pending security change would make the incremental save a full rewrite that applies
    // or removes protection as it signs (and breaks existing signatures): save it first.
    if doc.encryption_changed() {
        return Err(SignError::Pdf("save the document's new security settings before signing it".into()));
    }
    if doc.permissions().is_some_and(|p| !p.fill_forms()) {
        return Err(SignError::Pdf(
            "the document's security settings don't allow signing; open it with the permissions password to timestamp it".into(),
        ));
    }
    let mut doc = doc.clone();
    // What the user removed again before this (a cleared redaction mark) stays out of the file,
    // as in a save. Nothing refers to the timestamp either, so the leftovers go first and the
    // save keeps everything.
    doc.free_unlinked_additions();
    let mut v = signature_placeholder(SignatureKind::Timestamp, TOKEN_RESERVE, date);
    v.set(b"Prop_Build".to_vec(), build_properties());
    doc.add(Object::Dict(v));
    let save = SaveOptions { mod_date: Some(date.to_string()), object_streams: false, ..SaveOptions::default() };
    let mut pending = UnsignedOutput::prepare(craft_pdf::cos::write_incremental(&doc, &save)?, TOKEN_RESERVE, "timestamp")?;
    let token = request_timestamp(tsa, pending.digest(DigestAlg::Sha256))?;
    pending.apply(&token, "timestamp token")?;
    Ok(pending.bytes)
}

fn request_timestamp(tsa: &dyn crate::timestamp::TimestampAuthority, imprint: Vec<u8>) -> Result<Vec<u8>, SignError> {
    let query = crate::timestamp::TimestampQuery::new(DigestAlg::Sha256, imprint)?;
    let response = tsa.timestamp(&query.encode()?)?;
    Ok(crate::timestamp::parse_response(&response, &query)?.raw)
}

struct UnsignedOutput {
    bytes: Vec<u8>,
    prefix: usize,
    suffix: usize,
}

impl UnsignedOutput {
    fn prepare(mut bytes: Vec<u8>, reserve: usize, operation: &str) -> Result<Self, SignError> {
        let mark = format!("0 {} {} {}", BR_MARK[0], BR_MARK[1], BR_MARK[2]);
        let (at, prefix, suffix) = locate_placeholder(&bytes, mark.as_bytes(), reserve)?;
        let tail = bytes.len() - suffix;
        let range = format!("0 {prefix} {suffix} {tail}");
        let target = &mut bytes[at..at + mark.len()];
        if range.len() > target.len() {
            return Err(SignError::Pdf(format!("the document is too large to {operation}")));
        }
        target.fill(b' ');
        target[..range.len()].copy_from_slice(range.as_bytes());
        Ok(Self { bytes, prefix, suffix })
    }

    fn digest(&self, alg: DigestAlg) -> Vec<u8> {
        alg.digest(&[&self.bytes[..self.prefix], &self.bytes[self.suffix..]])
    }

    fn apply(&mut self, payload: &[u8], what: &str) -> Result<(), SignError> {
        let target = &mut self.bytes[self.prefix + 1..self.suffix - 1];
        if payload.len() > target.len() / 2 {
            return Err(SignError::Pdf(format!("the {what} does not fit its placeholder")));
        }
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        for (dst, &byte) in target.as_chunks_mut::<2>().0.iter_mut().zip(payload) {
            dst[0] = HEX[usize::from(byte >> 4)];
            dst[1] = HEX[usize::from(byte & 0x0f)];
        }
        Ok(())
    }
}

/// Find the byte-range placeholder and a hex reservation in the same serialized object.
fn locate_placeholder(bytes: &[u8], marker: &[u8], reserve: usize) -> Result<(usize, usize, usize), SignError> {
    let mut matches = bytes.windows(marker.len()).enumerate().filter_map(|(offset, part)| (part == marker).then_some(offset));
    let at = matches.next().filter(|_| matches.next().is_none()).ok_or_else(|| SignError::Pdf("ByteRange placeholder not found".into()))?;
    let left = bytes[..at].windows(3).rposition(|part| part == b"obj").ok_or_else(|| SignError::Pdf("signature object not found".into()))?;
    let right = bytes[at..]
        .windows(6)
        .position(|part| part == b"endobj")
        .map(|offset| at + offset)
        .ok_or_else(|| SignError::Pdf("unterminated signature object".into()))?;
    let region = &bytes[left..right];
    let capacity = reserve.saturating_mul(2);
    let open = region.iter().enumerate().filter(|(_, byte)| **byte == b'<').find_map(|(i, _)| {
        let closing = i.checked_add(capacity)?.checked_add(1)?;
        if region.get(closing) != Some(&b'>') {
            return None;
        }
        region.get(i + 1..closing)?.iter().all(|&byte| byte == b'0').then_some((left + i, left + closing + 1))
    });
    let (prefix, suffix) = open.ok_or_else(|| SignError::Pdf("Contents placeholder not found".into()))?;
    Ok((at, prefix, suffix))
}

/// "2026.10.02 14:03:11 +02'00'" from a PDF date.
pub fn display_date(pdf: &str) -> String {
    let date = pdf.strip_prefix("D:").unwrap_or(pdf);
    let mut display = String::with_capacity(date.len().saturating_add(8));
    display.push_str(date.get(..4).unwrap_or("00"));
    for (start, separator) in [(4, '.'), (6, '.'), (8, ' '), (10, ':'), (12, ':')] {
        display.push(separator);
        display.push_str(date.get(start..start + 2).unwrap_or("00"));
    }
    if let Some(zone) = date.get(14..).filter(|zone| !zone.is_empty()) {
        display.push(' ');
        display.push_str(if zone.starts_with('Z') { "Z" } else { zone });
    }
    display
}

/// [`display_date`] of a PDF date, or `None` when the date is not a real one (month 13, hour 25...).
pub fn display_date_checked(pdf: &str) -> Option<String> {
    crate::der::time_from_pdf(pdf).map(|_| display_date(pdf))
}

/// The visible signature: the signer's name large on the left, or the graphic in its place, and
/// the details on the right (Acrobat's standard layout), in Helvetica, or in the bundled Inter
/// font when a detail needs characters beyond Western European. A graphic with no details beside
/// it fills the box. An error, before anything is drawn, when a detail it writes (the signer's
/// name, the certificate's subject, the reason or the location) has a character neither font can
/// draw: signing invisibly, or leaving that part out, still works. A graphic doesn't change this:
/// the name it replaces on the left is still among the details. A label that is drawn
/// ([`AppearanceLabels`], the caller's words) must be drawable in Helvetica, and is refused otherwise.
///
/// `turn` is the widget's `/MK /R` (0, 90, 180 or 270; anything else counts as 0): the layout is
/// drawn upright in the box as turned by it, and a `/Matrix` maps that box onto `rect`.
fn appearance(doc: &mut Document, rect: [f64; 4], turn: i64, name: &str, cert: &Certificate, opts: &SignOptions) -> Result<Stream, SignError> {
    let turn = if matches!(turn, 90 | 180 | 270) { turn } else { 0 };
    let [width, height] = [(rect[2] - rect[0]).max(0.0), (rect[3] - rect[1]).max(0.0)];
    let [w, h] = if turn % 180 == 0 { [width, height] } else { [height, width] };
    let visible = w > 1.0 && h > 1.0;
    let mut content = Vec::new();
    let mut image = None;
    let text = SignatureText::new(name, cert, opts, visible)?;
    let font = SignatureFont::new(doc, text.unicode)?;
    if visible {
        let padding = (h * 0.06).clamp(1.0, 6.0);
        let split = if opts.graphic.is_some() && text.lines.is_empty() {
            w
        } else if opts.graphic.is_some() || opts.appearance.name {
            w / 2.0
        } else {
            0.0
        };
        let left = (split - padding * 2.0).max(0.0);
        let right_x = if split < w { split + padding } else { padding };
        let right = (w - right_x - padding).max(1.0);
        if let Some(graphic) = &opts.graphic {
            let (operators, object) = graphic.draw(doc, [padding, padding, left, (h - padding * 2.0).max(0.0)])?;
            content.extend(operators.bytes());
            image = object;
        }
        content.extend_from_slice(b"BT\n0 g\n");
        if opts.appearance.name && opts.graphic.is_none() {
            let measure = font.measure(name, 1.0).max(0.01);
            let size = (h * 0.4).min(36.0).min(left.max(1.0) / measure).max(4.0);
            let rows = font.wrap(name, size, left.max(1.0));
            let first_baseline = (h + rows.len() as f64 * size * 1.1) * 0.5 - size * 0.85;
            font.write(&mut content, &rows, size, padding, first_baseline, 1.1);
        }
        let mut size = (h / (text.lines.len().max(1) as f64 * 1.15)).min(12.0);
        let available = h - padding * 2.0;
        let rows = loop {
            let rows: Vec<_> = text.lines.iter().flat_map(|line| font.wrap(line, size, right)).collect();
            if size <= 3.0 || rows.len() as f64 * size * 1.15 <= available {
                break rows;
            }
            size *= 0.9;
        };
        font.write(&mut content, &rows, size, right_x, h - padding - size * 0.9, 1.15);
        content.extend_from_slice(b"ET\n");
    }

    let numbers = |values: &[f64]| Object::Array(values.iter().copied().map(Object::Real).collect());
    let mut resources = Dict::new();
    resources.set(b"Font".to_vec(), Object::Dict(font.resources));
    if let Some(image) = image {
        let xobjects = [(b"Im1".to_vec(), Object::Ref(image))].into_iter().collect::<Dict>();
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
    }
    let mut form = [
        (b"Type".as_slice(), Object::name("XObject")),
        (b"Subtype", Object::name("Form")),
        (b"BBox", numbers(&[0.0, 0.0, w, h])),
        (b"Resources", Object::Dict(resources)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_vec(), value))
    .collect::<Dict>();
    if turn != 0 {
        let placed = baya_pdf_model::view_matrix_for(turn, rect);
        let matrix = if placed.iter().all(|value| value.is_finite()) { placed } else { baya_pdf_model::view_matrix_for(turn, [0.0; 4]) };
        form.set(b"Matrix".to_vec(), numbers(&matrix));
    }
    Ok(Stream::flate(form, &content))
}

struct SignatureText {
    lines: Vec<String>,
    unicode: bool,
}

impl SignatureText {
    fn new(name: &str, cert: &Certificate, opts: &SignOptions, visible: bool) -> Result<Self, SignError> {
        use baya_pdf_fonts::{first_undrawable, undrawable_message};
        let a = &opts.appearance;
        let wording = &opts.appearance_labels;
        let distinguished = a.distinguished_name.then(|| cert.subject.display());
        let reason = opts.reason.as_deref().filter(|value| a.reason && !value.is_empty());
        let location = opts.location.as_deref().filter(|value| a.location && !value.is_empty());
        let mut unicode = false;
        if visible {
            let fields = [
                ("the signer's name", a.name.then_some(name)),
                ("the certificate's subject", distinguished.as_deref()),
                ("the reason", reason),
                ("the location", location),
            ];
            for (field, text) in fields {
                let Some(text) = text.filter(|text| first_undrawable(text).is_some()) else { continue };
                if let Some(character) = text.chars().filter(|ch| !matches!(ch, '\n' | '\r')).find(|ch| {
                    let mut bytes = [0u8; 4];
                    !baya_pdf_fonts::embedding::covers(baya_pdf_fonts::INTER_REGULAR, ch.encode_utf8(&mut bytes))
                }) {
                    return Err(SignError::Unsupported(format!(
                        "{}; sign without a visible appearance, or leave {field} out of it",
                        undrawable_message(&format!("{field} of the visible signature"), character),
                    )));
                }
                unicode = true;
            }
            if a.labels {
                let shown = [a.name, distinguished.is_some(), reason.is_some(), location.is_some(), a.date];
                for ((field, label), shown) in wording.fields().into_iter().zip(shown) {
                    if shown && let Some(character) = first_undrawable(label) {
                        return Err(SignError::Unsupported(format!(
                            "{}; pass that label in Western European characters, or leave the labels out of the visible signature",
                            undrawable_message(&format!("the {field} label of the visible signature"), character),
                        )));
                    }
                }
            }
        }
        let mut lines = Vec::new();
        if a.name {
            if a.labels && !wording.signed_by.is_empty() {
                lines.push(wording.signed_by.clone());
            }
            if !name.is_empty() {
                lines.push(name.to_owned());
            }
        }
        let date = a.date.then(|| display_date(&opts.date));
        for (label, value) in [
            (&wording.distinguished_name, distinguished.as_deref()),
            (&wording.reason, reason),
            (&wording.location, location),
            (&wording.date, date.as_deref()),
        ] {
            if let Some(value) = value {
                let line = if a.labels { format!("{label}{value}") } else { value.to_owned() };
                if !line.is_empty() {
                    lines.push(line);
                }
            }
        }
        Ok(Self { lines, unicode })
    }
}

struct SignatureFont {
    tag: String,
    resources: Dict,
    metrics: Option<baya_pdf_fonts::pdf::Metrics>,
}

impl SignatureFont {
    fn new(doc: &mut Document, unicode: bool) -> Result<Self, SignError> {
        let mut resources = Dict::new();
        if unicode {
            let tag = baya_pdf_fonts::embedding::embed(doc, &mut resources, baya_pdf_fonts::INTER_REGULAR, "Inter")
                .map_err(|error| SignError::Pdf(format!("failed to embed signature font: {error}")))?;
            let dict = resources
                .get(tag.as_bytes())
                .and_then(|value| doc.dict(value))
                .ok_or_else(|| SignError::Pdf("embedded signature font dictionary not found".into()))?;
            return Ok(Self { tag, resources, metrics: Some(baya_pdf_fonts::pdf::Metrics::from_dict(doc, &dict)) });
        }
        let font = [(b"Type".as_slice(), "Font"), (b"Subtype", "Type1"), (b"BaseFont", "Helvetica"), (b"Encoding", "WinAnsiEncoding")]
            .into_iter()
            .map(|(name, value)| (name.to_vec(), Object::name(value)))
            .collect();
        resources.set(b"Helv".to_vec(), Object::Dict(font));
        Ok(Self { tag: "Helv".into(), resources, metrics: None })
    }

    fn measure(&self, line: &str, size: f64) -> f64 {
        if self.metrics.is_some() { baya_pdf_fonts::inter_width(line, size) } else { baya_pdf_fonts::helvetica_width(line, size) }
    }

    fn wrap(&self, line: &str, size: f64, width: f64) -> Vec<String> {
        baya_pdf_fonts::wrap_with(line, size, width, |line, size| self.measure(line, size))
    }

    fn write(&self, content: &mut Vec<u8>, lines: &[String], size: f64, x: f64, mut y: f64, spacing: f64) {
        for line in lines {
            let encoded = self.metrics.as_ref().and_then(|metrics| metrics.encode(line)).unwrap_or_else(|| baya_pdf_fonts::win_ansi(line));
            content.extend(format!("/{} {} Tf 1 0 0 1 {} {} Tm ", self.tag, fmt(size), fmt(x), fmt(y)).bytes());
            content.extend(baya_pdf_fonts::literal(&encoded));
            content.extend_from_slice(b" Tj\n");
            y -= size * spacing;
        }
    }
}

pub(crate) fn fmt(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}
