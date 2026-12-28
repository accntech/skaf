//! The PDF/A and PDF/UA identification of a document XMP packet the metadata check removes
//! (#2539 review).
//!
//! The scrub removes the catalog's XMP packet whole when it holds the removed text, and the
//! packet is where a file says it conforms to PDF/A (ISO 19005, the `pdfaid` schema) or PDF/UA
//! (ISO 14289, `pdfuaid`). Rather than drop that claim silently, the scrub writes back a packet
//! holding only those identification properties, read by namespace (not by prefix), each
//! checked to be the short code it must be (a part number, a conformance letter, a year), and
//! none of them holding the removed text. Nothing else of the old packet is copied. What became
//! of each claim is reported ([`Identification`]).

use craft_pdf::cos::{Dict, Document, Object, Stream};

use crate::metadata::Search;

const PDFA_ID: &str = "http://www.aiim.org/pdfa/ns/id/";
const PDFUA_ID: &str = "http://www.aiim.org/pdfua/ns/id/";
/// Packets with more `=` than this (attributes, roughly) aren't parsed: the parser checks each
/// element's attributes against each other, so a huge attribute list would be slow.
const MAX_EQUALS: usize = 4096;
/// The most XML nodes parsed.
const MAX_NODES: u32 = 100_000;
/// The PDF/A extension schema describing `pdfuaid:part`, fixed text.
const PDFUA_EXTENSION: &str = concat!(
    r#"<rdf:Description rdf:about="" xmlns:pdfaExtension="http://www.aiim.org/pdfa/ns/extension/" xmlns:pdfaSchema="http://www.aiim.org/pdfa/ns/schema#" xmlns:pdfaProperty="http://www.aiim.org/pdfa/ns/property#">"#,
    r#"<pdfaExtension:schemas><rdf:Bag><rdf:li rdf:parseType="Resource">"#,
    r#"<pdfaSchema:schema>PDF/UA identification schema</pdfaSchema:schema><pdfaSchema:namespaceURI>http://www.aiim.org/pdfua/ns/id/</pdfaSchema:namespaceURI><pdfaSchema:prefix>pdfuaid</pdfaSchema:prefix>"#,
    r#"<pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType="Resource">"#,
    r#"<pdfaProperty:name>part</pdfaProperty:name><pdfaProperty:valueType>Integer</pdfaProperty:valueType><pdfaProperty:category>internal</pdfaProperty:category><pdfaProperty:description>The part of ISO 14289 the file conforms to</pdfaProperty:description>"#,
    r#"</rdf:li></rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag></pdfaExtension:schemas></rdf:Description>"#,
);

/// What became of a conformance claim when the packet holding it was removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Claim {
    /// No removed packet made the claim.
    #[default]
    None,
    /// The packet written in its place makes it again.
    Kept,
    /// The removed packet made it (or, when it couldn't be read, seems to have), and it couldn't
    /// be written back: a property wasn't a valid code, held the removed text, or the packet
    /// couldn't be read.
    Lost,
}

/// What became of the document's PDF/A and PDF/UA identification when the metadata check
/// removed the catalog's XMP packet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Identification {
    /// PDF/A (`pdfaid`: part, conformance, and amendment and revision when present).
    pub pdfa: Claim,
    /// PDF/UA (`pdfuaid`: part, and revision when present).
    pub pdfua: Claim,
}

impl Identification {
    /// A claim was lost.
    pub fn lost(&self) -> bool {
        self.pdfa == Claim::Lost || self.pdfua == Claim::Lost
    }
}

/// The identification of the removed catalog packet `xmp`, and the packet to write in its place
/// (`None` when nothing is kept).
pub(crate) fn keep(doc: &Document, xmp: &Object, search: &Search) -> (Identification, Option<Stream>) {
    let found = match crate::metadata::xmp_text(doc, xmp) {
        Some(text) => match read(&text) {
            Some(found) => found,
            None => return (suspected_claims(text.as_bytes()), None),
        },
        None => {
            let resolved = doc.resolve(xmp);
            let claims = match &*resolved {
                Object::Stream(stream) => suspected_claims(&stream.raw),
                _ => Identification::default(),
            };
            return (claims, None);
        }
    };
    let pdfa = &found.pdfa;
    let pdfua = &found.pdfua;
    let a_part = retain(search, pdfa.part.as_deref(), part);
    let a_level = retain(search, pdfa.conformance.as_deref(), |v| matches!(v.as_bytes(), [letter] if letter.is_ascii_alphabetic()));
    let a_valid = a_part.is_some() && (pdfa.conformance.is_none() || a_level.is_some());
    let extension = a_valid && matches!(a_part, Some("1" | "2" | "3"));
    let ua_part = retain(search, pdfua.part.as_deref(), part)
        .filter(|_| !extension || !crate::metadata::xml_values(PDFUA_EXTENSION).iter().any(|value| search.text(value)));
    let disposition = |present, kept| match (present, kept) {
        (_, true) => Claim::Kept,
        (true, false) => Claim::Lost,
        (false, false) => Claim::None,
    };
    let id = Identification { pdfa: disposition(pdfa.any(), a_valid), pdfua: disposition(pdfua.any(), ua_part.is_some()) };
    if id.pdfa != Claim::Kept && id.pdfua != Claim::Kept {
        return (id, None);
    }

    const OPEN: &str = "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">";
    const CLOSE: &str = "</rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>";
    let mut packet = String::with_capacity(OPEN.len() + CLOSE.len() + 256 + usize::from(extension) * PDFUA_EXTENSION.len());
    packet.push_str(OPEN);
    if a_valid {
        write_claim(
            &mut packet,
            "pdfaid",
            PDFA_ID,
            [
                ("part", a_part),
                ("conformance", a_level),
                ("amd", retain(search, pdfa.amd.as_deref(), amendment)),
                ("rev", retain(search, pdfa.rev.as_deref(), year)),
            ],
        );
    }
    if ua_part.is_some() {
        write_claim(&mut packet, "pdfuaid", PDFUA_ID, [("part", ua_part), ("rev", retain(search, pdfua.rev.as_deref(), year))]);
        if extension {
            packet.push_str(PDFUA_EXTENSION);
        }
    }
    packet.push_str(CLOSE);
    let mut dict = Dict::new();
    dict.set(b"Type".to_vec(), Object::name("Metadata"));
    dict.set(b"Subtype".to_vec(), Object::name("XML"));
    (id, Some(Stream::from_raw(dict, packet.into_bytes())))
}

fn retain<'a>(search: &Search, value: Option<&'a str>, valid: fn(&str) -> bool) -> Option<&'a str> {
    value.filter(|v| valid(v) && (v.chars().filter(|c| c.is_alphanumeric()).take(2).count() < 2 || !search.text(v)))
}

fn suspected_claims(raw: &[u8]) -> Identification {
    let claim = |namespace: &str, prefix: &[u8]| {
        if [namespace.as_bytes(), prefix].iter().any(|value| raw.windows(value.len()).any(|bytes| bytes == *value)) {
            Claim::Lost
        } else {
            Claim::None
        }
    };
    Identification { pdfa: claim(PDFA_ID, b"pdfaid:"), pdfua: claim(PDFUA_ID, b"pdfuaid:") }
}

fn write_claim<'a>(out: &mut String, prefix: &str, namespace: &str, properties: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) {
    use std::fmt::Write as _;
    let _ = write!(out, r#"<rdf:Description rdf:about="" xmlns:{prefix}="{namespace}">"#);
    for (key, value) in properties {
        if let Some(value) = value {
            let _ = write!(out, "<{prefix}:{key}>{value}</{prefix}:{key}>");
        }
    }
    out.push_str("</rdf:Description>");
}

/// A part number: one or two digits.
fn part(v: &str) -> bool {
    (1..=2).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit())
}

/// An amendment identifier, such as "2005" or "1:2005".
fn amendment(v: &str) -> bool {
    (1..=16).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit() || b == b':' || b == b'.' || b == b'-')
}

/// A revision year.
fn year(v: &str) -> bool {
    v.len() == 4 && v.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Default)]
struct PdfaId {
    part: Option<String>,
    conformance: Option<String>,
    amd: Option<String>,
    rev: Option<String>,
}

impl PdfaId {
    fn any(&self) -> bool {
        self.part.is_some() || self.conformance.is_some() || self.amd.is_some() || self.rev.is_some()
    }
}

#[derive(Default)]
struct Found {
    pdfa: PdfaId,
    pdfua: PdfaId,
}

/// The identification properties of a packet, by namespace, written as attributes or as
/// elements; the first of each wins. `None` when the packet can't be parsed.
fn read(text: &str) -> Option<Found> {
    if text.bytes().filter(|&byte| byte == b'=').take(MAX_EQUALS + 1).count() > MAX_EQUALS {
        return None;
    }
    const CANON: craft_xml::Canonical<'_> = craft_xml::Canonical::new(&[("pdfaid", PDFA_ID), ("pdfuaid", PDFUA_ID)]);
    let mut options =
        craft_xml::Options::canonical(&CANON).strict().with_limits(craft_xml::Limits { max_nodes: MAX_NODES as usize, ..Default::default() });
    options.doctype = craft_xml::Doctype::Reject;
    let packet = options.parse(text.as_bytes()).ok()?;
    let mut found = Found::default();
    let mut fields = [
        ("pdfaid:part", &mut found.pdfa.part),
        ("pdfaid:conformance", &mut found.pdfa.conformance),
        ("pdfaid:amd", &mut found.pdfa.amd),
        ("pdfaid:rev", &mut found.pdfa.rev),
        ("pdfuaid:part", &mut found.pdfua.part),
        ("pdfuaid:conformance", &mut found.pdfua.conformance),
        ("pdfuaid:amd", &mut found.pdfua.amd),
        ("pdfuaid:rev", &mut found.pdfua.rev),
    ];
    let mut remaining = fields.len();
    for node in std::iter::once(&packet).chain(packet.descendants()) {
        for (qualified, slot) in fields.iter_mut().filter(|(_, slot)| slot.is_none()) {
            if let Some(attribute) = node.attr(qualified) {
                **slot = Some(attribute.trim().to_owned());
            } else if node.name == *qualified {
                **slot = Some(node.text().trim().to_owned());
            } else {
                continue;
            }
            remaining -= 1;
        }
        if remaining == 0 {
            break;
        }
    }
    Some(found)
}
