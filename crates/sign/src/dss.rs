//! The Document Security Store (ISO 32000-2 §12.8.2.3, formerly A.6.5): a `/DSS` dictionary in
//! the catalog holds certificates and revocation evidence (OCSP responses, CRLs) so signatures
//! stay verifiable offline (PAdES B-LT), and `/VRI` indexes the evidence per signature.
//!
//! Evidence is caller-supplied DER for now: validating OCSP responses and CRLs themselves is
//! the remaining piece of the LTV plan. Embedding never rewrites signed bytes — it appends an
//! incremental update, which the change classifier treats as a permitted "document security
//! store" change.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, SaveOptions, Stream};

use crate::SignError;

/// Revocation evidence to embed, as DER blobs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub certs: Vec<Vec<u8>>,
    pub ocsps: Vec<Vec<u8>>,
    pub crls: Vec<Vec<u8>>,
}

/// Uppercase-hex SHA-1 of a signature's contents, as required by the VRI key convention.
fn vri_key(contents: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    crate::keys::DigestAlg::Sha1.digest(&[contents]).into_iter().flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)]]).collect()
}

const EVIDENCE_KEYS: [(&[u8], &[u8]); 3] = [(b"Certs", b"Cert"), (b"OCSPs", b"OCSP"), (b"CRLs", b"CRL")];

fn read_value<T>(doc: &Document, value: &Object, read: impl FnOnce(&Object) -> T) -> T {
    match value {
        Object::Ref(_) => read(&doc.resolve(value)),
        value => read(value),
    }
}

/// Merge the evidence into the catalog and write an incremental update.
pub fn embed(doc: &Document, evidence: &Evidence) -> Result<Vec<u8>, SignError> {
    let root = doc.root().ok_or_else(|| SignError::Pdf("the document has no catalog".into()))?;
    let catalog = doc.get(root);
    let existing = catalog.as_dict().and_then(|d| d.get(b"DSS"));
    let mut state = EvidenceReader { budget: MAX_EXISTING_EVIDENCE, decoded: HashMap::new() };
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    let mut vri = Dict::new();
    if let Some(existing) = existing {
        read_value(doc, existing, |value| {
            let Some(dss) = value.as_dict() else { return Ok::<_, SignError>(()) };
            for ((key, _), group) in EVIDENCE_KEYS.iter().zip(&mut groups) {
                *group = state.read(doc, dss, key)?;
            }
            vri = dss.get(b"VRI").and_then(|vri| read_value(doc, vri, |vri| vri.as_dict().cloned())).unwrap_or_default();
            Ok(())
        })?;
    }
    let supplied = [&evidence.certs, &evidence.ocsps, &evidence.crls];
    if groups.iter().all(Vec::is_empty) && supplied.iter().all(|group| group.is_empty()) {
        return Err(SignError::Pdf("no evidence to embed".into()));
    }

    let mut output = doc.clone();
    let mut dss = Dict::new();
    dss.set(b"Type".to_vec(), Object::name("DSS"));
    dss.set(b"Filter".to_vec(), Object::name("Adobe.PPKLite"));
    let mut entry = Dict::new();
    entry.set(b"Type".to_vec(), Object::name("VRI"));
    for (i, ((plural, singular), supplied)) in EVIDENCE_KEYS.into_iter().zip(supplied).enumerate() {
        let group = &groups[i];
        let mut unique = HashSet::<&[u8]>::new();
        let mut references = Vec::new();
        for item in group {
            if unique.insert(&item.bytes) {
                let reference = item.reference.unwrap_or_else(|| embed_stream(&mut output, &item.bytes));
                references.push(Object::Ref(reference));
            }
        }
        for blob in supplied {
            if unique.insert(blob) {
                references.push(Object::Ref(embed_stream(&mut output, blob)));
            }
        }
        if i == 0 || !references.is_empty() {
            let shared = Object::Ref(output.add(Object::Array(references)));
            dss.set(plural.to_vec(), shared.clone());
            entry.set(singular.to_vec(), shared);
        }
    }
    for contents in crate::pdf::signature_contents(doc) {
        vri.set(vri_key(&contents), Object::Dict(entry.clone()));
    }
    if !vri.is_empty() {
        dss.set(b"VRI".to_vec(), Object::Dict(vri));
    }
    let store = output.add(Object::Dict(dss));
    output.update_dict(root, |catalog| catalog.set(b"DSS".to_vec(), Object::Ref(store)))?;
    Ok(craft_pdf::cos::write_incremental(&output, &SaveOptions { drop_unlinked: true, ..SaveOptions::default() })?)
}

fn embed_stream(doc: &mut Document, blob: &[u8]) -> ObjRef {
    let d = [(b"Type".to_vec(), Object::name("Embed"))].into_iter().collect();
    doc.add(Object::Stream(Stream::from_raw(d, blob.to_vec())))
}

const MAX_EXISTING_EVIDENCE: usize = 256 << 20;

struct EvidenceItem {
    reference: Option<ObjRef>,
    bytes: Arc<Vec<u8>>,
}

struct EvidenceReader {
    budget: usize,
    decoded: HashMap<ObjRef, Arc<Vec<u8>>>,
}

impl EvidenceReader {
    fn read(&mut self, doc: &Document, dss: &Dict, key: &[u8]) -> Result<Vec<EvidenceItem>, SignError> {
        let Some(items) = dss.get(key) else { return Ok(Vec::new()) };
        read_value(doc, items, |value| {
            let Some(items) = value.as_array() else { return Ok(Vec::new()) };
            let mut seen = HashSet::new();
            let mut result = Vec::new();
            for item in items {
                let reference = item.as_ref();
                if reference.is_some_and(|reference| !seen.insert(reference)) {
                    continue;
                }
                let bytes = match reference.and_then(|r| self.decoded.get(&r)).cloned() {
                    Some(bytes) => Some(bytes),
                    None => read_value(doc, item, |item| self.decode(doc, item))?,
                };
                if let Some(bytes) = bytes {
                    if let Some(reference) = reference {
                        self.decoded.entry(reference).or_insert_with(|| bytes.clone());
                    }
                    result.push(EvidenceItem { reference, bytes });
                }
            }
            Ok(result)
        })
    }

    fn decode(&mut self, doc: &Document, value: &Object) -> Result<Option<Arc<Vec<u8>>>, SignError> {
        let Object::Stream(stream) = value else { return Ok(None) };
        let too_big = || SignError::Pdf("the document's existing validation data is too large to extend".into());
        match doc.with_direct_parms(stream).decoded_within(self.budget) {
            Ok(decoded) => {
                self.budget = self.budget.checked_sub(decoded.len()).ok_or_else(too_big)?;
                Ok(Some(Arc::new(decoded)))
            }
            Err(error) if error.to_string().contains("exceeds the limit") => Err(too_big()),
            Err(_) => Ok(None),
        }
    }
}

#[cfg(test)]
fn pull(
    doc: &Document,
    dss: &Dict,
    key: &[u8],
    out: &mut Vec<Vec<u8>>,
    budget: &mut usize,
    decoded: &mut HashMap<ObjRef, Arc<Vec<u8>>>,
) -> Result<(), SignError> {
    let mut reader = EvidenceReader { budget: *budget, decoded: std::mem::take(decoded) };
    let result = reader.read(doc, dss, key);
    *budget = reader.budget;
    *decoded = reader.decoded;
    let result = result?;
    let mut seen = HashSet::new();
    out.extend(result.iter().filter(|item| seen.insert(item.bytes.as_slice())).map(|item| (*item.bytes).clone()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(blobs: &[&[u8]], listed: &[usize]) -> (Document, Dict) {
        let mut doc = Document::new_empty();
        let refs: Vec<_> = blobs.iter().map(|b| doc.add(Object::Stream(Stream::from_raw(Dict::new(), b.to_vec())))).collect();
        let mut dss = Dict::new();
        dss.set(b"Certs".to_vec(), Object::Array(listed.iter().map(|i| Object::Ref(refs[*i])).collect()));
        (doc, dss)
    }

    #[test]
    fn a_stream_listed_many_times_is_read_once_and_the_decoded_size_is_spent() {
        let (doc, dss) = store(&[&[1; 100], &[1; 100], &[2; 50]], &[0, 0, 0, 1, 2, 2]);
        let mut out = Vec::new();
        let mut budget = 1000;
        pull(&doc, &dss, b"Certs", &mut out, &mut budget, &mut std::collections::HashMap::new()).unwrap();
        // Two distinct streams are listed with the same bytes: one copy; the repeats were not read.
        assert_eq!(out, [vec![1; 100], vec![2; 50]]);
        assert_eq!(budget, 1000 - 100 - 100 - 50);
        // Past the allowance the store is refused, not trimmed.
        let mut budget = 120;
        assert!(pull(&doc, &dss, b"Certs", &mut Vec::new(), &mut budget, &mut std::collections::HashMap::new()).is_err());
    }
}
