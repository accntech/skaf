//! The print standard a document declares (PDF/X, ISO 15930), carried into the new documents
//! Extract, Split and Combine make from its pages (#263). Apart from its pages, a PDF/X file is
//! the catalog's `/OutputIntents` (the printing condition and its ICC profile) and the version
//! it declares, in the document information (`GTS_PDFXVersion`, `GTS_PDFXConformance`,
//! `Trapped`) and in its XMP metadata (`pdfxid:`).
//!
//! The new document gets an XMP packet of its own, holding that identification and the title.
//! The source's packet is not copied: it can also claim standards the new document no longer
//! meets, such as PDF/UA, whose structure tree is not copied.

use std::collections::HashMap;
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, Stream};

use crate::OrganizeError;

/// Decoding limit for an output profile or an XMP packet (ICC profiles are a few MB at most).
const MAX_DECODED: usize = 64 << 20;

/// What a document declares about the print standard it meets.
#[derive(Debug, Default)]
pub(crate) struct PrintStandard {
    /// The catalog's `/OutputIntents`, as written.
    intents: Option<Object>,
    identity: PrintIdentity,
    /// Whether the document has XMP metadata (a PDF/X-1a:2001 file, PDF 1.3, has none).
    xmp: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PrintIdentity {
    /// Each output intent's type (`/S`), printing condition and decoded profile, to compare.
    conditions: Vec<PrintingCondition>,
    /// `GTS_PDFXVersion` ("PDF/X-4"), from the document information or else the XMP metadata.
    version: Option<String>,
    /// `GTS_PDFXConformance` ("PDF/X-1a:2001"), which PDF/X-1a and PDF/X-3 add.
    conformance: Option<String>,
    /// `Trapped`.
    trapped: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
struct PrintingCondition {
    kind: Vec<u8>,
    identifier: Vec<u8>,
    profile: Arc<[u8]>,
}

impl PrintStandard {
    /// What `doc` declares.
    pub(crate) fn of(doc: &Document) -> Self {
        let catalog = doc.root().map(|root| doc.get(root));
        let catalog = catalog.as_deref().and_then(Object::as_dict);
        let intents = catalog.and_then(|catalog| catalog.get(b"OutputIntents")).cloned();
        let resolved = intents.as_ref().map(|value| doc.resolve(value));
        let mut profiles = HashMap::<ObjRef, Arc<[u8]>>::new();
        let conditions = resolved
            .as_deref()
            .and_then(Object::as_array)
            .into_iter()
            .flatten()
            .map(|intent| {
                let object = doc.resolve(intent);
                let dict = object.as_dict();
                let kind = dict.and_then(|dict| dict.name(b"S")).unwrap_or_default().to_vec();
                let identifier = dict
                    .and_then(|dict| dict.get(b"OutputConditionIdentifier"))
                    .and_then(|value| doc.resolve(value).as_string().map(|text| text.bytes.clone()))
                    .unwrap_or_default();
                let profile = dict
                    .and_then(|dict| dict.get(b"DestOutputProfile"))
                    .map(|value| {
                        let decode = || match &*doc.resolve(value) {
                            Object::Stream(stream) => {
                                stream.decoded_within(MAX_DECODED).map(Arc::from).unwrap_or_else(|_| Arc::from(&stream.raw[..]))
                            }
                            _ => Arc::default(),
                        };
                        match value.as_ref() {
                            Some(reference) => profiles.entry(reference).or_insert_with(decode).clone(),
                            None => decode(),
                        }
                    })
                    .unwrap_or_default();
                PrintingCondition { kind, identifier, profile }
            })
            .collect();
        let xmp = catalog.and_then(|catalog| metadata(doc, catalog));
        let declared = |info_key: &str, xmp_key: &str| {
            crate::info(doc, info_key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .or_else(|| xmp.as_deref().and_then(|x| crate::xmp::print_property(x, xmp_key)))
        };
        let trapped = info_trapped(doc)
            .or_else(|| xmp.as_deref().and_then(|x| crate::xmp::print_property(x, "pdf:Trapped")).and_then(|t| trapped(t.as_bytes())));
        Self {
            intents,
            identity: PrintIdentity {
                conditions,
                version: declared("GTS_PDFXVersion", "pdfxid:GTS_PDFXVersion"),
                conformance: declared("GTS_PDFXConformance", "pdfxid:GTS_PDFXConformance"),
                trapped,
            },
            xmp: xmp.is_some(),
        }
    }

    /// Whether the document declares output intents (its printing condition and profile).
    pub(crate) fn declares_output_intents(&self) -> bool {
        self.intents.is_some()
    }

    /// Whether `other` declares the same standard: the same version and trapping, and the same
    /// output intents (type, printing condition and profile).
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

/// Give `dst` the print standard `src` declares: its output intents, copied with their profiles
/// (through `map`, what the pages already brought along), and, for PDF/X, the document
/// information entries and the XMP metadata that identify it. The output intents are copied from
/// `src`, so a standard that declares them needs the source document (`None` otherwise).
pub(crate) fn carry(dst: &mut Document, src: Option<&Document>, standard: &PrintStandard, map: HashMap<ObjRef, ObjRef>) -> Result<(), OrganizeError> {
    let root = dst.root().ok_or(OrganizeError::NoPageTree)?;
    if let Some(intents) = &standard.intents {
        let src = src.ok_or_else(|| OrganizeError::Invalid("the output intents' source document was not kept".into()))?;
        let copied = crate::import::copy_object(dst, src, intents, map)?;
        dst.update_dict(root, |c| c.set(b"OutputIntents".to_vec(), copied))?;
    }
    let Some(version) = &standard.identity.version else { return Ok(()) };
    let entries = [
        (b"GTS_PDFXVersion".as_slice(), Some(Object::String(PdfString::text(version)))),
        (b"GTS_PDFXConformance", standard.identity.conformance.as_deref().map(|value| Object::String(PdfString::text(value)))),
        (b"Trapped", standard.identity.trapped.map(Object::name)),
    ];
    for (key, value) in entries {
        if value.is_some() {
            crate::set_info_entry(dst, key, value)?;
        }
    }
    if standard.xmp {
        let mut md = Dict::new();
        md.set(b"Type".to_vec(), Object::name("Metadata"));
        md.set(b"Subtype".to_vec(), Object::name("XML"));
        // Uncompressed, so other tools can find it.
        let m = dst.add(Object::Stream(Stream::from_raw(md, packet(dst, standard, version).into_bytes())));
        dst.update_dict(root, |c| c.set(b"Metadata".to_vec(), Object::Ref(m)))?;
    }
    Ok(())
}

/// The XMP packet identifying `doc` as `version`, with its title and trapping.
fn packet(doc: &Document, standard: &PrintStandard, version: &str) -> String {
    let mut props = String::new();
    let title = crate::info(doc, "Title").filter(|title| !title.trim().is_empty());
    if let Some(title) = title {
        props.push_str("   <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">");
        props.push_str(&esc(&title));
        props.push_str("</rdf:li></rdf:Alt></dc:title>\n");
    }
    for (key, value) in [
        ("pdf:Trapped", standard.identity.trapped),
        ("pdfxid:GTS_PDFXVersion", Some(version)),
        ("pdfxid:GTS_PDFXConformance", standard.identity.conformance.as_deref()),
    ] {
        if let Some(value) = value {
            props.push_str("   <");
            props.push_str(key);
            props.push('>');
            props.push_str(&esc(value));
            props.push_str("</");
            props.push_str(key);
            props.push_str(">\n");
        }
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\"\n\
    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
    xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n\
    xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\">\n\
{props}  </rdf:Description>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>"
    )
}

/// The document information's `/Trapped` (a name, or a string in older files).
fn info_trapped(doc: &Document) -> Option<&'static str> {
    let info = crate::document_info(doc)?;
    let entry = doc.resolve(info.as_dict()?.get(b"Trapped")?);
    let bytes = entry.as_name().or_else(|| entry.as_string().map(|text| text.bytes.as_slice()));
    trapped(bytes?)
}

const TRAPPED_VALUES: [&str; 3] = ["True", "False", "Unknown"];

fn trapped(value: &[u8]) -> Option<&'static str> {
    TRAPPED_VALUES.into_iter().find(|candidate| candidate.as_bytes() == value)
}

/// The catalog's XMP metadata, as text.
fn metadata(doc: &Document, catalog: &Dict) -> Option<String> {
    let packet = doc.resolve(catalog.get(b"Metadata")?);
    let Object::Stream(stream) = packet.as_ref() else { return None };
    let bytes = stream.decoded_within(MAX_DECODED).ok()?;
    Some(String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

/// `s` as XML text: markup escaped, and characters XML 1.0 does not allow left out.
pub(crate) fn esc(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for character in s.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\u{FFFE}' | '\u{FFFF}' => {}
            '\t' | '\n' | '\r' => escaped.push(character),
            c if c.is_control() => {}
            c => escaped.push(c),
        }
    }
    escaped
}
